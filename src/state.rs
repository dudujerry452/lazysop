//! 状态判定（需求书 §5）：MISSING / FRESH / STALE / UNKNOWN。
//!
//! 判据是 **content 级**：字节严格相等（F15 已证没有尾换行）。
//! 一次解密比完全部键（F18），禁止每键一个进程。

use std::collections::BTreeMap;

use crate::config::Config;
use crate::model::{KeyState, SecretKey};

pub fn compute(
    cfg: &Config,
    keys: &[String],
    values: Option<&BTreeMap<String, String>>,
    declared: &BTreeMap<String, bool>,
) -> Vec<SecretKey> {
    let content_mode = cfg.state.compare != "existence";
    keys.iter()
        .map(|name| {
            let path = cfg.materialized_path(name);
            let meta = std::fs::metadata(&path).ok();
            let size = meta.as_ref().map(|m| m.len());
            let exists = meta.is_some();

            let state = if !exists {
                KeyState::Missing
            } else if !content_mode {
                KeyState::Unknown
            } else {
                match values.and_then(|v| v.get(name)) {
                    Some(value) => match std::fs::read(&path) {
                        Ok(bytes) => {
                            if bytes == value.as_bytes() {
                                KeyState::Fresh
                            } else {
                                KeyState::Stale
                            }
                        }
                        Err(_) => KeyState::Unknown,
                    },
                    None => KeyState::Unknown,
                }
            };

            SecretKey {
                name: name.clone(),
                state,
                path,
                size,
                declared: declared.get(name).copied(),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg_for(dir: &std::path::Path) -> Config {
        let mut c = Config::default();
        c.state.materialized = dir.join("{key}").to_string_lossy().to_string();
        c
    }

    #[test]
    fn four_states() {
        let dir = std::path::PathBuf::from("/dev/shm/lazysop-state-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("fresh"), b"v1").unwrap();
        std::fs::write(dir.join("stale"), b"old").unwrap();
        // "unknown" 存在但没值
        std::fs::write(dir.join("unknown"), b"x").unwrap();

        let cfg = cfg_for(&dir);
        let keys = vec![
            "fresh".to_string(),
            "stale".to_string(),
            "unknown".to_string(),
            "missing".to_string(),
        ];
        let mut values = BTreeMap::new();
        values.insert("fresh".to_string(), "v1".to_string());
        values.insert("stale".to_string(), "v2".to_string());

        let out = compute(&cfg, &keys, Some(&values), &BTreeMap::new());
        assert_eq!(out[0].state, KeyState::Fresh);
        assert_eq!(out[1].state, KeyState::Stale);
        assert_eq!(out[2].state, KeyState::Unknown);
        assert_eq!(out[3].state, KeyState::Missing);

        // 没有身份 → 存在的都是 UNKNOWN
        let out = compute(&cfg, &keys, None, &BTreeMap::new());
        assert_eq!(out[0].state, KeyState::Unknown);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn existence_mode_only_checks_presence() {
        let dir = std::path::PathBuf::from("/dev/shm/lazysop-state-exist");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("there"), b"anything").unwrap();

        let mut cfg = cfg_for(&dir);
        cfg.state.compare = "existence".into();
        let keys = vec!["there".to_string(), "absent".to_string()];
        let out = compute(&cfg, &keys, None, &BTreeMap::new());
        assert_eq!(out[0].state, KeyState::Unknown, "存在但没法比对");
        assert_eq!(out[1].state, KeyState::Missing);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
