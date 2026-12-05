//! 读 sops 文件的**密文**结构（不解密就能拿到的部分）：
//! 顶层键名、age 收件人、lastmodified、stanza 数。
//! 需求书 §2：Secret 的键名来自密文顶层键，明文可读。

use std::path::{Path, PathBuf};

#[derive(Debug, thiserror::Error)]
pub enum CipherError {
    #[error("读不到文件：{0}")]
    Io(String),
    #[error("这不是一个 sops 密文文件（找不到 `sops:` 元数据块）")]
    NotEncrypted,
    #[error("文件里一个顶层键都没有")]
    Empty,
}

#[derive(Debug, Clone)]
pub struct CipherFile {
    pub path: PathBuf,
    pub bytes: u64,
    pub keys: Vec<String>,
    pub recipients: Vec<String>,
    pub lastmodified: Option<String>,
    pub version: Option<String>,
    /// 原始文本（`i` 键要看"该键的原始密文块"）
    raw: String,
}

impl CipherFile {
    pub fn load(path: &Path) -> Result<Self, CipherError> {
        let raw = std::fs::read_to_string(path)
            .map_err(|e| CipherError::Io(format!("{}: {e}", path.display())))?;
        Self::parse(path.to_path_buf(), raw)
    }

    pub fn parse(path: PathBuf, raw: String) -> Result<Self, CipherError> {
        let mut keys = Vec::new();
        let mut recipients = Vec::new();
        let mut lastmodified = None;
        let mut version = None;
        let mut in_sops = false;

        for line in raw.lines() {
            if line == "sops:" || line.starts_with("sops:") {
                in_sops = true;
                continue;
            }
            if !in_sops {
                if let Some(k) = top_level_key(line)
                    && k != "sops"
                {
                    keys.push(k);
                }
            } else {
                let t = line.trim_start();
                // sops 3.12 会把 `- recipient:` 写成 `- enc:` 在前、`recipient:` 单独一行，
                // 两种顺序都要认（否则 stanza 数会变成 0）。
                let recipient = t
                    .strip_prefix("- recipient:")
                    .or_else(|| t.strip_prefix("recipient:"));
                if let Some(rest) = recipient {
                    let pk = rest.trim().trim_matches('"').to_string();
                    if !recipients.contains(&pk) {
                        recipients.push(pk);
                    }
                } else if let Some(rest) = t.strip_prefix("lastmodified:") {
                    lastmodified = Some(rest.trim().trim_matches('"').to_string());
                } else if let Some(rest) = t.strip_prefix("version:") {
                    version = Some(rest.trim().to_string());
                }
            }
        }

        if !in_sops {
            return Err(CipherError::NotEncrypted);
        }
        if keys.is_empty() {
            return Err(CipherError::Empty);
        }
        let bytes = raw.len() as u64;
        Ok(CipherFile {
            path,
            bytes,
            keys,
            recipients,
            lastmodified,
            version,
            raw,
        })
    }

    pub fn stanza_count(&self) -> usize {
        self.recipients.len()
    }

    /// 某个键在文件里的原始密文块（只读展示，FR 的 `i`）
    pub fn key_block(&self, key: &str) -> Option<String> {
        let mut out = Vec::new();
        let mut hit = false;
        for line in self.raw.lines() {
            if line.starts_with("sops:") {
                break;
            }
            if hit {
                // 顶层键都是一行 ENC[...]；遇到下一个键就停
                if top_level_key(line).is_some() {
                    break;
                }
                out.push(line.to_string());
                continue;
            }
            if let Some(k) = top_level_key(line)
                && k == key
            {
                hit = true;
                out.push(line.to_string());
            }
        }
        if hit { Some(out.join("\n")) } else { None }
    }
}

fn top_level_key(line: &str) -> Option<String> {
    if line.is_empty() || line.starts_with(' ') || line.starts_with('\t') || line.starts_with('#') {
        return None;
    }
    let (name, _) = line.split_once(':')?;
    if name.is_empty() {
        return None;
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.')
    {
        return None;
    }
    Some(name.to_string())
}

impl CipherFile {
    /// 某个收件人在密文头里的 stanza（`- recipient: …` 起的那几行）
    pub fn recipient_stanza(&self, pubkey: &str) -> Option<String> {
        let mut out: Vec<String> = Vec::new();
        let mut hit = false;
        for line in self.raw.lines() {
            let t = line.trim_start();
            if let Some(rest) = t.strip_prefix("- recipient:") {
                if hit {
                    break;
                }
                if rest.trim().trim_matches('"') == pubkey {
                    hit = true;
                    out.push(line.to_string());
                }
                continue;
            }
            if hit {
                if line.trim() == "mac:" || line.starts_with("    mac:") {
                    break;
                }
                out.push(line.to_string());
                if out.len() > 40 {
                    break;
                }
            }
        }
        if hit { Some(out.join("\n")) } else { None }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"# 生成注释
alpha_key: ENC[AES256_GCM,data:xx,type:str]
beta_key: ENC[AES256_GCM,data:yy,type:str]
sops:
    age:
        - recipient: age1aaa
          enc: |
            -----BEGIN AGE ENCRYPTED FILE-----
        - recipient: age1bbb
          enc: |
            -----BEGIN AGE ENCRYPTED FILE-----
    lastmodified: "2025-12-03T10:21:34Z"
    mac: ENC[AES256_GCM,data:zz]
    version: 3.12.0
"#;

    #[test]
    fn parses_keys_in_order() {
        let f = CipherFile::parse(PathBuf::from("x"), SAMPLE.into()).unwrap();
        assert_eq!(f.keys, vec!["alpha_key", "beta_key"]);
    }

    #[test]
    fn parses_recipients_and_meta() {
        let f = CipherFile::parse(PathBuf::from("x"), SAMPLE.into()).unwrap();
        assert_eq!(f.recipients, vec!["age1aaa", "age1bbb"]);
        assert_eq!(f.lastmodified.as_deref(), Some("2025-12-03T10:21:34Z"));
        assert_eq!(f.version.as_deref(), Some("3.12.0"));
        assert_eq!(f.stanza_count(), 2);
    }

    #[test]
    fn key_block_is_raw_ciphertext() {
        let f = CipherFile::parse(PathBuf::from("x"), SAMPLE.into()).unwrap();
        let block = f.key_block("alpha_key").unwrap();
        assert!(block.starts_with("alpha_key: ENC["));
        assert!(!block.contains("beta_key"));
        assert!(!block.contains("sops:"));
    }

    #[test]
    fn parses_recipient_after_enc_layout() {
        // sops 3.12 `set` 之后写出来的顺序
        let text = "k: ENC[x,type:str]\nsops:\n    age:\n        - enc: |\n            -----BEGIN AGE ENCRYPTED FILE-----\n          recipient: age1zzz\n    version: 3.12.0\n";
        let f = CipherFile::parse(PathBuf::from("x"), text.into()).unwrap();
        assert_eq!(f.recipients, vec!["age1zzz"]);
        assert_eq!(f.stanza_count(), 1);
    }

    #[test]
    fn rejects_plain_yaml() {
        let e = CipherFile::parse(PathBuf::from("x"), "a: 1\n".into()).unwrap_err();
        assert!(matches!(e, CipherError::NotEncrypted));
    }
}
