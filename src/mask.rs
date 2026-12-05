//! INV-3：命令日志 / 弹窗里的任何值、任何词都替换成 `***`。

#[derive(Debug, Clone, Default)]
pub struct Masker {
    /// 长的在前，避免短串先替换掉长串的一部分
    secrets: Vec<String>,
}

impl Masker {
    pub fn new() -> Self {
        Self::default()
    }

    /// 登记一个需要打码的串。太短的（<4）会误伤正常文本，跳过。
    pub fn add(&mut self, secret: &str) {
        let s = secret.trim();
        if s.chars().count() < 4 {
            return;
        }
        if !self.secrets.iter().any(|x| x == s) {
            self.secrets.push(s.to_string());
            self.secrets.sort_by_key(|x| std::cmp::Reverse(x.len()));
        }
    }

    /// 助记词的每个词也当敏感串（FR-40：词不进日志）
    pub fn add_phrase(&mut self, phrase: &str) {
        for w in phrase.split_whitespace() {
            self.add(w);
        }
        let joined = phrase.split_whitespace().collect::<Vec<_>>().join(" ");
        self.add(&joined);
    }

    pub fn len(&self) -> usize {
        self.secrets.len()
    }

    pub fn is_empty(&self) -> bool {
        self.secrets.is_empty()
    }

    pub fn mask(&self, text: &str) -> String {
        let mut s = text.to_string();
        for secret in &self.secrets {
            if s.contains(secret.as_str()) {
                s = s.replace(secret.as_str(), "***");
            }
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masks_values() {
        let mut m = Masker::new();
        m.add("sk-abcdef123456");
        let out = m.mask("sops set file [\"k\"] --value-stdin <<< \"sk-abcdef123456\"");
        assert!(!out.contains("sk-abcdef123456"));
        assert!(out.contains("***"));
    }

    #[test]
    fn longest_first() {
        let mut m = Masker::new();
        m.add("abcd");
        m.add("abcdefgh");
        assert_eq!(m.mask("abcdefgh"), "***");
    }

    #[test]
    fn short_strings_are_ignored() {
        let mut m = Masker::new();
        m.add("abc");
        assert_eq!(m.mask("abc"), "abc");
    }

    #[test]
    fn dedupes_and_empty_is_noop() {
        let mut m = Masker::new();
        assert!(m.is_empty());
        assert_eq!(m.mask("什么都没有"), "什么都没有");
        m.add("secret-value");
        m.add("secret-value");
        assert_eq!(m.len(), 1);
    }

    #[test]
    fn phrase_words_are_masked() {
        let mut m = Masker::new();
        m.add_phrase("abandon ability able about");
        let out = m.mask("input: abandon ability able about");
        for w in ["abandon", "ability", "able", "about"] {
            assert!(!out.contains(w), "词 {w} 没被打码：{out}");
        }
    }
}
