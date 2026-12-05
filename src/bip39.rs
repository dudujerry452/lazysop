//! BIP39 + bech32（需求书 N3 明确允许自己实现的唯一密码学部分）。
//!
//! 事实依据 F17：24 词 = 256 bit 熵 + 8 bit 校验；`age-secret-key-*` 是 bech32。
//! 算法与 `~/nixos/scripts/age-mnemonic.py` 完全一致（本机既有约定）。

use std::collections::HashMap;
use std::sync::OnceLock;

use sha2::{Digest, Sha256};

pub const WORDLIST: &str = include_str!("../assets/bip39-english.txt");

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum MnemonicError {
    #[error("词数不对：{0} 个（只接受 12/15/18/21/24）")]
    WrongCount(usize),
    #[error("不在 BIP39 词表里：{0}")]
    UnknownWord(String),
    #[error("校验和不符（抄写错误）")]
    Checksum,
}

fn index() -> &'static HashMap<&'static str, u16> {
    static IDX: OnceLock<HashMap<&'static str, u16>> = OnceLock::new();
    IDX.get_or_init(|| {
        WORDLIST
            .split_whitespace()
            .enumerate()
            .map(|(i, w)| (w, i as u16))
            .collect()
    })
}

/// 这个词在 2048 词表里吗（输入时的实时提示用；不涉及任何密钥材料）
pub fn is_word(w: &str) -> bool {
    index().contains_key(w)
}

/// 24 词是否通过 BIP39 校验和（= 熵的 SHA256 前 8 bit；不泄露任何内容）
pub fn checksum_ok(mnemonic: &str) -> bool {
    to_entropy(mnemonic).is_ok()
}

pub fn wordlist_len() -> usize {
    index().len()
}

/// 24 词（或 12/15/18/21）→ 熵
pub fn to_entropy(mnemonic: &str) -> Result<Vec<u8>, MnemonicError> {
    let words: Vec<&str> = mnemonic.split_whitespace().collect();
    if !matches!(words.len(), 12 | 15 | 18 | 21 | 24) {
        return Err(MnemonicError::WrongCount(words.len()));
    }
    let idx = index();
    let mut bits: Vec<bool> = Vec::with_capacity(words.len() * 11);
    for w in &words {
        let i = *idx
            .get(*w)
            .ok_or_else(|| MnemonicError::UnknownWord((*w).to_string()))?;
        for b in (0..11).rev() {
            bits.push((i >> b) & 1 == 1);
        }
    }
    let cs_bits = bits.len() / 33;
    let ent_bits = bits.len() - cs_bits;

    let mut entropy = vec![0u8; ent_bits / 8];
    for (i, bit) in bits[..ent_bits].iter().enumerate() {
        if *bit {
            entropy[i / 8] |= 1 << (7 - (i % 8));
        }
    }

    let mut given = 0u8;
    for bit in &bits[ent_bits..] {
        given = (given << 1) | u8::from(*bit);
    }

    let digest = Sha256::digest(&entropy);
    let expected = digest[0] >> (8 - cs_bits);
    if given != expected {
        return Err(MnemonicError::Checksum);
    }
    Ok(entropy)
}

/// 熵 → 词（FR-41 导出用）
pub fn from_entropy(entropy: &[u8]) -> String {
    if !matches!(entropy.len(), 16 | 20 | 24 | 28 | 32) {
        return String::new();
    }
    let cs_bits = entropy.len() / 4;
    let digest = Sha256::digest(entropy);

    let mut bits: Vec<bool> = Vec::with_capacity(entropy.len() * 8 + cs_bits);
    for byte in entropy {
        for b in (0..8).rev() {
            bits.push((byte >> b) & 1 == 1);
        }
    }
    let checksum = digest[0] >> (8 - cs_bits);
    for b in (0..cs_bits).rev() {
        bits.push((checksum >> b) & 1 == 1);
    }

    let words: Vec<&str> = WORDLIST.split_whitespace().collect();
    bits.chunks(11)
        .map(|chunk| {
            let mut i = 0usize;
            for bit in chunk {
                i = (i << 1) | usize::from(*bit);
            }
            words[i]
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// 24 词 → age 身份（`AGE-SECRET-KEY-1…`）。
/// age 身份固定 32 字节，所以只接受 24 词（F17：256 bit 熵 + 8 bit 校验）。
pub fn age_identity_from_mnemonic(mnemonic: &str) -> Result<String, MnemonicError> {
    if mnemonic.split_whitespace().count() != 24 {
        return Err(MnemonicError::WrongCount(
            mnemonic.split_whitespace().count(),
        ));
    }
    let entropy = to_entropy(mnemonic)?;
    Ok(bech32_encode("age-secret-key-", &entropy))
}

/// age 身份 → 24 词
pub fn mnemonic_from_identity(secret: &str) -> Option<String> {
    let entropy = bech32_decode_secret(secret)?;
    if entropy.len() != 32 {
        return None;
    }
    Some(from_entropy(&entropy))
}

// ---------- bech32 (BIP173) ----------

const CHARSET: &[u8; 32] = b"qpzry9x8gf2tvdw0s3jn54khce6mua7l";
const GENERATORS: [u32; 5] = [
    0x3b6a_57b2,
    0x2650_8e6d,
    0x1ea1_19fa,
    0x3d42_33dd,
    0x2a14_62b3,
];

fn polymod(values: &[u8]) -> u32 {
    let mut chk: u32 = 1;
    for v in values {
        let top = chk >> 25;
        chk = ((chk & 0x1ff_ffff) << 5) ^ u32::from(*v);
        for (i, g) in GENERATORS.iter().enumerate() {
            if (top >> i) & 1 == 1 {
                chk ^= g;
            }
        }
    }
    chk
}

fn hrp_expand(hrp: &str) -> Vec<u8> {
    let mut v: Vec<u8> = hrp.bytes().map(|b| b >> 5).collect();
    v.push(0);
    v.extend(hrp.bytes().map(|b| b & 31));
    v
}

fn convert_bits(data: &[u8], from: u32, to: u32, pad: bool) -> Option<Vec<u8>> {
    let mut acc: u32 = 0;
    let mut bits: u32 = 0;
    let mut out = Vec::new();
    let maxv = (1u32 << to) - 1;
    for value in data {
        if u32::from(*value) >> from != 0 {
            return None;
        }
        acc = (acc << from) | u32::from(*value);
        bits += from;
        while bits >= to {
            bits -= to;
            out.push(((acc >> bits) & maxv) as u8);
        }
    }
    if pad {
        if bits > 0 {
            out.push(((acc << (to - bits)) & maxv) as u8);
        }
    } else if bits >= from || ((acc << (to - bits)) & maxv) != 0 {
        return None;
    }
    Some(out)
}

/// 编码（输出大写，和 age 的身份文件一致）
pub fn bech32_encode(hrp: &str, data: &[u8]) -> String {
    let data5 = convert_bits(data, 8, 5, true).unwrap_or_default();
    let mut values = hrp_expand(hrp);
    values.extend(&data5);
    values.extend([0u8; 6]);
    let polymod = polymod(&values) ^ 1;
    let checksum: Vec<u8> = (0..6)
        .map(|i| ((polymod >> (5 * (5 - i))) & 31) as u8)
        .collect();
    let mut s = String::with_capacity(hrp.len() + 1 + data5.len() + 6);
    s.push_str(hrp);
    s.push('1');
    for d in data5.iter().chain(checksum.iter()) {
        s.push(CHARSET[*d as usize] as char);
    }
    s.to_uppercase()
}

/// 解码（校验和必须对）
pub fn bech32_decode(s: &str) -> Option<(String, Vec<u8>)> {
    let lower = s.trim().to_lowercase();
    if lower.len() < 8 || lower.len() > 200 {
        return None;
    }
    // 必须整体大小写一致
    if s.trim() != s.trim().to_lowercase() && s.trim() != s.trim().to_uppercase() {
        return None;
    }
    if s.trim()
        .chars()
        .any(|c| (c as u32) < 33 || (c as u32) > 126)
    {
        return None;
    }
    let pos = lower.rfind('1')?;
    let (hrp, data_part) = lower.split_at(pos);
    let data_part = &data_part[1..];
    if hrp.is_empty() || data_part.len() < 6 {
        return None;
    }
    let mut values: Vec<u8> = hrp_expand(hrp);
    let mut data5 = Vec::with_capacity(data_part.len());
    for c in data_part.bytes() {
        let idx = CHARSET.iter().position(|x| *x == c)? as u8;
        data5.push(idx);
    }
    values.extend(&data5);
    if polymod(&values) != 1 {
        return None;
    }
    let payload = &data5[..data5.len() - 6];
    let bytes = convert_bits(payload, 5, 8, false)?;
    Some((hrp.to_string(), bytes))
}

/// `AGE-SECRET-KEY-1…` → 32 字节
pub fn bech32_decode_secret(secret: &str) -> Option<Vec<u8>> {
    let (hrp, data) = bech32_decode(secret)?;
    if hrp == "age-secret-key-" && data.len() == 32 {
        Some(data)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sha256_hex(data: &[u8]) -> String {
        let d = Sha256::digest(data);
        d.iter().map(|b| format!("{b:02x}")).collect()
    }

    #[test]
    fn wordlist_is_the_real_thing() {
        assert_eq!(wordlist_len(), 2048);
        assert_eq!(
            &sha256_hex(WORDLIST.as_bytes())[..16],
            "2f5eed53a4727b4b",
            "词表被改过？"
        );
    }

    #[test]
    fn bip39_known_vector() {
        let m = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
        let e = to_entropy(m).unwrap();
        assert_eq!(e, vec![0u8; 16]);
        assert_eq!(from_entropy(&e), m);
    }

    #[test]
    fn checksum_error_is_reported() {
        // 最后一个词换个合法的词 → 校验和必错
        let m = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon";
        assert_eq!(to_entropy(m), Err(MnemonicError::Checksum));
    }

    #[test]
    fn unknown_word_is_reported() {
        let m = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon zzzz";
        assert_eq!(
            to_entropy(m),
            Err(MnemonicError::UnknownWord("zzzz".into()))
        );
    }

    #[test]
    fn wrong_count_is_reported() {
        assert_eq!(
            to_entropy("abandon abandon"),
            Err(MnemonicError::WrongCount(2))
        );
    }

    #[test]
    fn entropy_32_roundtrips_through_words() {
        let entropy: Vec<u8> = (0..32u8).collect();
        let words = from_entropy(&entropy);
        assert_eq!(words.split_whitespace().count(), 24);
        assert_eq!(to_entropy(&words).unwrap(), entropy);
    }

    #[test]
    fn age_identity_is_uppercase_bech32() {
        let ident = bech32_encode("age-secret-key-", &[0u8; 32]);
        assert!(ident.starts_with("AGE-SECRET-KEY-1"));
        assert_eq!(bech32_decode_secret(&ident).unwrap(), vec![0u8; 32]);
        let m = mnemonic_from_identity(&ident).unwrap();
        assert_eq!(m.split_whitespace().count(), 24);
        assert_eq!(age_identity_from_mnemonic(&m).unwrap(), ident);
    }

    #[test]
    fn matches_the_python_reference() {
        // 交叉验证：~/nixos/scripts/age-mnemonic.py 对 entropy = 00..1f 的输出
        let entropy: Vec<u8> = (0..32u8).collect();
        assert_eq!(
            from_entropy(&entropy),
            "abandon amount liar amount expire adjust cage candy arch gather drum bullet absurd math era live bid rhythm alien crouch range attend journey unaware"
        );
        let ident = age_identity_from_mnemonic(&from_entropy(&entropy)).unwrap();
        assert_eq!(
            ident,
            "AGE-SECRET-KEY-1QQQSYQCYQ5RQWZQFPG9SCRGWPUGPZYSNZS23V9CCRYDPK8QARC0SWRYDWG"
        );
        assert_eq!(bech32_decode_secret(&ident).unwrap(), entropy);
    }

    #[test]
    fn age_identity_requires_24_words() {
        let twelve = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
        assert_eq!(to_entropy(twelve).unwrap(), vec![0u8; 16]);
        assert_eq!(
            age_identity_from_mnemonic(twelve),
            Err(MnemonicError::WrongCount(12))
        );
    }

    #[test]
    fn bech32_rejects_bad_checksum() {
        let mut s = bech32_encode("age-secret-key-", &[7u8; 32]);
        s.pop();
        s.push('q');
        assert!(bech32_decode_secret(&s).is_none());
    }
}
