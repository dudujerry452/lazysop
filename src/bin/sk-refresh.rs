//! `sk-refresh` —— 把 manifest 里的键物化到 tmpfs。
//!
//! 系统级用法（systemd unit / 手动）：
//!   sudo sk-refresh --root /run/secrets
//!
//! 它只读 manifest，不读 Nix；Nix 只负责把这个二进制和 unit 装上，并把 manifest
//! 路径写进 `ExecStart`。密码学全交给 `sops`。

use std::path::PathBuf;

use lazysop::config;
use lazysop::{ident, materialize, sops};

const HELP: &str = "\
sk-refresh —— 按 manifest 的 [materialize] 把 secret 写到 tmpfs

用法：
  sk-refresh [--config <manifest>] --root <目录> [--dry-run]

选项：
  -c, --config <path>   指定 manifest（默认顺序：$SECRETS_MANIFEST、
                        $LAZYSOP_CONFIG、~/secrets/manifest.toml、
                        $XDG_CONFIG_HOME/lazysop/config.toml）
  -r, --root <dir>      只允许写到这个目录（manifest 的 target 目录必须正好等于它）。
                        以 root 运行时必填，防止用户可写的 manifest 把文件写到别处。
  -n, --dry-run         只打印将要写/删的路径，不改文件
  -h, --help            看这段帮助
  -V, --version         版本

物化策略（target / allow / owner / mode）在 manifest 的 [materialize] 里。
输出只有路径和字节数，永不打印值。";

fn main() {
    let mut cfg_path: Option<PathBuf> = None;
    let mut root: Option<PathBuf> = None;
    let mut dry_run = false;

    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "-h" | "--help" => {
                println!("{HELP}");
                return;
            }
            "-V" | "--version" => {
                println!("sk-refresh {}", lazysop::VERSION);
                return;
            }
            "-n" | "--dry-run" => dry_run = true,
            "-c" | "--config" => match args.next() {
                Some(p) => cfg_path = Some(PathBuf::from(p)),
                None => die(2, "`--config` 后面要跟路径"),
            },
            "-r" | "--root" => match args.next() {
                Some(p) => root = Some(PathBuf::from(p)),
                None => die(2, "`--root` 后面要跟目录"),
            },
            other => die(2, &format!("未知参数：{other}")),
        }
    }

    // SAFETY: geteuid 无参数、无副作用。
    let euid = unsafe { libc::geteuid() };
    if euid == 0 && root.is_none() {
        die(2, "以 root 运行必须给 --root（例如 --root /run/secrets）");
    }

    let loaded = config::load(cfg_path);
    if loaded.cfg.sops.file.trim().is_empty() {
        let why = if loaded.problems.is_empty() {
            "manifest 里 sops.file 是空的".to_string()
        } else {
            loaded.problems.join("；")
        };
        die(2, &why);
    }
    if !loaded.cfg.materialize.enable {
        die(2, "manifest 的 [materialize] 没有 enable = true");
    }

    let m = &loaded.cfg.materialize;
    let mut values = None;
    let got = if m.identity.trim().is_empty() {
        ident::first_identity(&loaded.cfg, |secret| {
            sops::decrypt_with(&loaded.cfg, secret).map(|v| {
                if values.is_none() {
                    values = Some(v);
                }
            })
        })
    } else {
        ident::identity_by_name(&loaded.cfg, m.identity.trim()).and_then(|id| {
            match sops::decrypt_with(&loaded.cfg, id.secret()) {
                Ok(v) => {
                    values = Some(v);
                    Ok(id)
                }
                Err(e) => Err(format!("身份 {}：{e}", id.name)),
            }
        })
    };

    let id = match got {
        Ok(id) => id,
        Err(e) => die(1, &format!("没有可用身份：{e}")),
    };
    let Some(values) = values else {
        die(1, &format!("身份 {} 解出了空结果", id.name));
    };

    match materialize::refresh(&loaded.cfg, &values, root.as_deref(), dry_run) {
        Ok(report) => {
            if let Some(dir) = report.dir.to_str() {
                eprintln!(
                    "sk-refresh: {}（身份 {}，{} 个键）",
                    dir,
                    id.name,
                    report.items.len()
                );
            }
            print!("{}", report.render());
        }
        Err(e) => die(1, &e.to_string()),
    }
}

fn die(code: i32, msg: &str) -> ! {
    eprintln!("sk-refresh: {msg}");
    std::process::exit(code)
}
