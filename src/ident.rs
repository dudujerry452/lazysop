//! 身份探测（FR-02）：按配置顺序尝试，第一个能解密的胜出。
//!
//! F5：`SOPS_AGE_SSH_PRIVATE_KEY_FILE` 在 sops 3.12 是坏的 → 一律先转成 age 身份，
//! 通过 `SOPS_AGE_KEY` 交给 sops（F6），因此**不需要**任何明文落盘（C4 / INV-6）。

use std::path::{Path, PathBuf};

use crate::config::{Config, IdentityCfg, expand};
use crate::proc::Cmd;

#[derive(Debug, Clone)]
pub struct Identity {
    pub name: String,
    /// `AGE-SECRET-KEY-1…`（只活在内存里，永不进日志、不进 argv）
    secret: String,
    /// 来源描述（给状态区看，不含私钥）
    pub origin: String,
}

impl Identity {
    pub fn secret(&self) -> &str {
        &self.secret
    }

    /// 身份对应的公钥（`age1…`）：用 `age-keygen -y` 算，不自己实现密码学
    pub fn pubkey(&self) -> Option<String> {
        let dir = crate::shm::default_dir();
        let path = crate::shm::write_private(&dir, "pub", self.secret.as_bytes()).ok()?;
        let out = Cmd::new("age-keygen")
            .arg("-y")
            .arg(path.to_string_lossy().to_string())
            .run()
            .ok();
        crate::shm::shred(&path);
        let out = out?;
        if !out.ok() {
            return None;
        }
        out.stdout
            .lines()
            .find(|l| l.starts_with("age1"))
            .map(|l| l.trim().to_string())
    }

    /// 与另一份身份是否同一把钥匙（比的是 bech32 解出来的 32 字节）
    pub fn same_as(&self, other: &str) -> bool {
        match (
            crate::bip39::bech32_decode_secret(&self.secret),
            crate::bip39::bech32_decode_secret(other),
        ) {
            (Some(a), Some(b)) => a == b,
            _ => false,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Probe {
    pub name: String,
    pub ok: bool,
    /// 失败原因（不含私钥）
    pub detail: String,
}

#[derive(Debug, Default)]
pub struct ProbeResult {
    pub probes: Vec<Probe>,
    pub identity: Option<Identity>,
}

/// 依次试每个候选。`verify` 用来确认"能不能真的解密"。
pub fn probe(cfg: &Config, mut verify: impl FnMut(&str) -> Result<(), String>) -> ProbeResult {
    let mut out = ProbeResult::default();
    for cand in &cfg.sops.identity {
        let name = if cand.name.is_empty() {
            "unnamed".to_string()
        } else {
            cand.name.clone()
        };
        match materialize(cand) {
            Ok((secret, origin)) => match verify(&secret) {
                Ok(()) => {
                    out.probes.push(Probe {
                        name: name.clone(),
                        ok: true,
                        detail: origin.clone(),
                    });
                    if out.identity.is_none() {
                        out.identity = Some(Identity {
                            name,
                            secret,
                            origin,
                        });
                    }
                }
                Err(e) => out.probes.push(Probe {
                    name,
                    ok: false,
                    detail: format!("无法解密：{e}"),
                }),
            },
            Err(e) => out.probes.push(Probe {
                name,
                ok: false,
                detail: e,
            }),
        }
    }
    out
}

/// 第一个能通过 `verify` 的候选：成功即停，不试后面的。
///
/// 给非 TUI 的一次性命令（`sk`）用。`probe` 必须试完全部候选，
/// 因为状态区要把每个身份的 ✓/✗ 都画出来；这里只要一把能用的钥匙。
pub fn first_identity(
    cfg: &Config,
    mut verify: impl FnMut(&str) -> Result<(), String>,
) -> Result<Identity, String> {
    let mut last = "配置里没有任何 [[sops.identity]]".to_string();
    for cand in &cfg.sops.identity {
        let name = if cand.name.is_empty() {
            "unnamed".to_string()
        } else {
            cand.name.clone()
        };
        match materialize(cand) {
            Ok((secret, origin)) => {
                let identity = Identity {
                    name,
                    secret,
                    origin,
                };
                match verify(identity.secret()) {
                    Ok(()) => return Ok(identity),
                    Err(e) => last = format!("{}：{e}", identity.name),
                }
            }
            Err(e) => last = e,
        }
    }
    Err(last)
}

/// 按名字取一个候选（不验证能不能解密；调用方随后试解）。
/// `sk-refresh` 用它强制走 `[materialize] identity = "host"`。
pub fn identity_by_name(cfg: &Config, name: &str) -> Result<Identity, String> {
    let cand = cfg
        .sops
        .identity
        .iter()
        .find(|c| c.name == name)
        .ok_or_else(|| format!("manifest 里没有名为 `{name}` 的 [[sops.identity]]"))?;
    let (secret, origin) = materialize(cand)?;
    Ok(Identity {
        name: name.to_string(),
        secret,
        origin,
    })
}

/// 拿到候选的 age 身份串（内存里，不落盘）
fn materialize(cand: &IdentityCfg) -> Result<(String, String), String> {
    if !cand.command.trim().is_empty() {
        let out = Cmd::shell(&cand.command)
            .timeout(std::time::Duration::from_secs(30))
            .run()
            .map_err(|e| format!("命令跑不起来：{e}"))?;
        if !out.ok() {
            return Err(format!(
                "命令失败（{}）：{}",
                out.summary(),
                out.stderr_tail(2).join(" / ")
            ));
        }
        let secret = find_secret(&out.stdout)
            .ok_or_else(|| "命令 stdout 里没有 AGE-SECRET-KEY-…".to_string())?;
        return Ok((secret, format!("命令：{}", first_word(&cand.command))));
    }

    if !cand.file.trim().is_empty() {
        let path = expand(&cand.file);
        return load_file(&path).map(|s| (s, format!("文件：{}", path.display())));
    }

    Err("候选既没有 command 也没有 file".into())
}

fn load_file(path: &Path) -> Result<String, String> {
    let text =
        std::fs::read_to_string(path).map_err(|e| format!("读不到 {}：{e}", path.display()))?;
    if let Some(s) = find_secret(&text) {
        return Ok(s);
    }
    // 也可能是 ssh 私钥：借 ssh-to-age 转（F5）
    if text.contains("BEGIN OPENSSH PRIVATE KEY") {
        let out = Cmd::new("ssh-to-age")
            .arg("-private-key")
            .arg("-i")
            .arg(path.to_string_lossy().to_string())
            .timeout(std::time::Duration::from_secs(30))
            .run()
            .map_err(|e| format!("ssh-to-age 跑不起来：{e}"))?;
        if !out.ok() {
            return Err(format!("ssh-to-age 失败：{}", out.summary()));
        }
        return find_secret(&out.stdout).ok_or_else(|| "ssh-to-age 没输出身份".into());
    }
    Err(format!(
        "{} 里没有 AGE-SECRET-KEY-…（也不是 ssh 私钥）",
        path.display()
    ))
}

fn find_secret(text: &str) -> Option<String> {
    text.split_whitespace()
        .find(|t| t.starts_with("AGE-SECRET-KEY-1"))
        .map(|t| t.trim_matches('"').to_string())
}

fn first_word(s: &str) -> String {
    s.split_whitespace().next().unwrap_or("命令").to_string()
}

/// 从文件里读一个身份：age 私钥，或 ssh 私钥（借 ssh-to-age 转，F5）。
/// 面板 5 的"用某个私钥文件试解"走这里。
pub fn identity_from_file(path: &Path) -> Result<String, String> {
    load_file(path)
}

/// 身份文件（recovery 替换本机身份时要知道写哪儿）
pub fn identity_file_path(cfg: &Config) -> Option<PathBuf> {
    cfg.sops
        .identity
        .iter()
        .find(|c| !c.file.trim().is_empty())
        .map(|c| expand(&c.file))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_file_path_picks_first_file_candidate() {
        let mut cfg = crate::config::Config::default();
        assert!(identity_file_path(&cfg).is_none());
        cfg.sops.identity.push(IdentityCfg {
            name: "cmd".into(),
            command: "ssh-to-age -private-key -i k".into(),
            file: String::new(),
        });
        assert!(identity_file_path(&cfg).is_none(), "命令型候选没有可写文件");
        cfg.sops.identity.push(IdentityCfg {
            name: "root".into(),
            command: String::new(),
            file: "~/.config/age/master.key".into(),
        });
        let p = identity_file_path(&cfg).unwrap();
        assert!(p.ends_with(".config/age/master.key"));
    }

    #[test]
    fn finds_secret_in_stdout() {
        let text =
            "AGE-SECRET-KEY-1QQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQ\n";
        assert!(find_secret(text).unwrap().starts_with("AGE-SECRET-KEY-1"));
        assert!(find_secret("nothing here").is_none());
    }

    #[test]
    fn first_identity_stops_at_first_success() {
        let mut cfg = crate::config::Config::default();
        cfg.sops.identity.push(IdentityCfg {
            name: "first".into(),
            command: "printf AGE-SECRET-KEY-1AAAA".into(),
            file: String::new(),
        });
        cfg.sops.identity.push(IdentityCfg {
            name: "second".into(),
            command: "printf AGE-SECRET-KEY-1BBBB".into(),
            file: String::new(),
        });

        let mut calls = 0;
        let id = first_identity(&cfg, |secret| {
            calls += 1;
            if secret.ends_with("AAAA") {
                Ok(())
            } else {
                Err("解不开".into())
            }
        })
        .unwrap();
        assert_eq!(id.name, "first");
        assert_eq!(calls, 1, "第一个成功后不该再试第二个");
    }

    #[test]
    fn first_identity_reports_last_failure() {
        let mut cfg = crate::config::Config::default();
        cfg.sops.identity.push(IdentityCfg {
            name: "bad".into(),
            command: "printf AGE-SECRET-KEY-1CCCC".into(),
            file: String::new(),
        });
        let e = first_identity(&cfg, |_| Err("密码不对".into())).unwrap_err();
        assert!(e.contains("bad"));
        assert!(e.contains("密码不对"));
    }
}
