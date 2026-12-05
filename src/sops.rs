//! sops 子进程封装（N3：密码学永远交给 sops/age/ssh-to-age）。
//!
//! 依据：
//! - 解密一次拿全部值（F18）
//! - 编辑走 `set --value-stdin`（F2/F3），值只走 stdin（F7）
//! - 子进程 cwd 固定为 `sops.workdir`。实测（3.12/3.13）：
//!   - `set` / `rotate` 与 cwd 无关（只用文件里已有的收件人和 data key）；
//!   - `updatekeys` **只**在 cwd 里找 `.sops.yaml`（cwd 不对 → `config file not found`）；
//!   - git / 审计 / 历史 / activate 这些命令必须站在仓库根。
//!
//! 所以 workdir 必须是仓库根（需求书 F4 说"cwd 不对就会报 creation rules"，
//! 这只对 `updatekeys` 成立）。

use std::collections::BTreeMap;
use std::path::PathBuf;

use crate::config::Config;
use crate::ident::Identity;
use crate::proc::{Cmd, Out};

#[derive(Debug, thiserror::Error)]
pub enum OpError {
    #[error("没有可用身份（只读模式）")]
    NoIdentity,
    #[error("起不来子进程：{0}")]
    Spawn(String),
    #[error("sops 失败（{summary}）：{detail}")]
    Sops { summary: String, detail: String },
    #[error("解密输出不是合法 JSON：{0}")]
    Json(String),
}

pub struct Sops {
    pub file: PathBuf,
    pub workdir: PathBuf,
    pub identity: Option<Identity>,
}

impl Sops {
    pub fn new(cfg: &Config, identity: Option<Identity>) -> Self {
        Sops {
            file: cfg.file_path(),
            workdir: cfg.workdir(),
            identity,
        }
    }

    fn base(&self) -> Cmd {
        let mut c = Cmd::new("sops").cwd(&self.workdir);
        if let Some(id) = &self.identity {
            // F6：SOPS_AGE_KEY 是可用的三条路之一；身份不出内存（INV-6）
            c = c.env("SOPS_AGE_KEY", id.secret());
        }
        c
    }

    /// F18：一次解密拿全部值
    pub fn decrypt_all(&self) -> Result<BTreeMap<String, String>, OpError> {
        if self.identity.is_none() {
            return Err(OpError::NoIdentity);
        }
        let out = self
            .base()
            .args([
                "-d",
                "--output-type",
                "json",
                self.file.to_string_lossy().as_ref(),
            ])
            .run()
            .map_err(|e| OpError::Spawn(e.to_string()))?;
        if !out.ok() {
            return Err(OpError::Sops {
                summary: out.summary(),
                detail: out.stderr_tail(3).join(" / "),
            });
        }
        parse_values(&out.stdout)
    }

    /// FR-10/11：`sops set`，值走 stdin 且必须是 JSON 编码的（F3）
    pub fn set(&self, key: &str, value: &str) -> Result<(Vec<String>, Out), OpError> {
        let json = serde_json::to_string(value).map_err(|e| OpError::Json(e.to_string()))?;
        let path = format!("[\"{key}\"]");
        let cmd = self
            .base()
            .args([
                "set",
                self.file.to_string_lossy().as_ref(),
                &path,
                "--value-stdin",
            ])
            .stdin(json.into_bytes());
        let argv = cmd.argv();
        let out = cmd.run().map_err(|e| OpError::Spawn(e.to_string()))?;
        Ok((argv, out))
    }

    /// FR-12
    pub fn unset(&self, key: &str) -> Result<(Vec<String>, Out), OpError> {
        let path = format!("[\"{key}\"]");
        let cmd = self
            .base()
            .args(["unset", self.file.to_string_lossy().as_ref(), &path]);
        let argv = cmd.argv();
        let out = cmd.run().map_err(|e| OpError::Spawn(e.to_string()))?;
        Ok((argv, out))
    }

    /// FR-32：只换 data key，不动收件人
    pub fn rotate(&self) -> Result<(Vec<String>, Out), OpError> {
        let cmd = self
            .base()
            .args(["rotate", "--in-place", self.file.to_string_lossy().as_ref()]);
        let argv = cmd.argv();
        let out = cmd.run().map_err(|e| OpError::Spawn(e.to_string()))?;
        Ok((argv, out))
    }

    /// FR-30：按 .sops.yaml 的规则重算收件人
    pub fn updatekeys(&self) -> Result<(Vec<String>, Out), OpError> {
        let cmd = self
            .base()
            .args(["updatekeys", "--yes", self.file.to_string_lossy().as_ref()]);
        let argv = cmd.argv();
        let out = cmd.run().map_err(|e| OpError::Spawn(e.to_string()))?;
        Ok((argv, out))
    }

    /// 用某个身份试解（FR-40 的"能解 N/M"）
    pub fn try_decrypt_with(&self, secret: &str) -> Result<String, String> {
        let out = Cmd::new("sops")
            .cwd(&self.workdir)
            .args([
                "-d",
                "--output-type",
                "json",
                self.file.to_string_lossy().as_ref(),
            ])
            .env("SOPS_AGE_KEY", secret)
            .timeout(std::time::Duration::from_secs(30))
            .run()
            .map_err(|e| e.to_string())?;
        if out.ok() {
            Ok(out.stdout)
        } else {
            Err(out.stderr_tail(3).join(" / "))
        }
    }
}

/// JSON → 键值文本（状态比对用）
pub fn parse_values(json: &str) -> Result<BTreeMap<String, String>, OpError> {
    let v: serde_json::Value =
        serde_json::from_str(json).map_err(|e| OpError::Json(e.to_string()))?;
    let obj = match v {
        serde_json::Value::Object(m) => m,
        _ => return Err(OpError::Json("顶层不是对象".into())),
    };
    let mut out = BTreeMap::new();
    for (k, v) in obj {
        out.insert(k, value_to_string(&v));
    }
    Ok(out)
}

pub fn value_to_string(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// 用一份临时身份试解（FR-02 的探测），返回解密结果
pub fn decrypt_with(cfg: &Config, secret: &str) -> Result<BTreeMap<String, String>, String> {
    if crate::proc::which("sops").is_none() {
        return Err("找不到 sops 命令（PATH 里没有；先装 sops 或进 dev shell）".into());
    }
    let cmd = Cmd::new("sops")
        .cwd(cfg.workdir())
        .args([
            "-d",
            "--output-type",
            "json",
            cfg.file_path().to_string_lossy().as_ref(),
        ])
        .env("SOPS_AGE_KEY", secret)
        .timeout(std::time::Duration::from_secs(60));
    let out = cmd.run().map_err(|e| e.to_string())?;
    if !out.ok() {
        return Err(out
            .stderr_tail(3)
            .last()
            .cloned()
            .unwrap_or_else(|| out.summary()));
    }
    parse_values(&out.stdout).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_json_values() {
        let m = parse_values(r#"{"a":"x","b":1,"c":true}"#).unwrap();
        assert_eq!(m["a"], "x");
        assert_eq!(m["b"], "1");
        assert_eq!(m["c"], "true");
    }

    #[test]
    fn value_shapes_are_normalised() {
        let m = parse_values(
            r#"{"s":"中文值","empty":"","n":null,"f":1.5,"obj":{"a":1},"arr":[1,2],"b":false}"#,
        )
        .unwrap();
        assert_eq!(m["s"], "中文值");
        assert_eq!(m["empty"], "");
        assert_eq!(m["n"], "null");
        assert_eq!(m["f"], "1.5");
        assert_eq!(m["obj"], r#"{"a":1}"#);
        assert_eq!(m["arr"], "[1,2]");
        assert_eq!(m["b"], "false");
    }

    #[test]
    fn rejects_non_object() {
        assert!(parse_values("[1,2]").is_err());
    }
}
