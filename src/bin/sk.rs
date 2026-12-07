//! `sk` —— 从 lazysop manifest 按需解密。
//!
//! 三个用途：
//! - `sk KEY`        取一个值（shell 里 `export X="$(sk KEY)"`）
//! - `sk --export`   按 manifest 的 `[shell.exports]` 一次解出多个变量，
//!   输出 `export VAR='...'` 给 `eval "$(sk --export)"`
//! - `sk --list`     只列键名（只读密文明文头，不解密、不需要身份）
//!
//! 为什么是独立二进制：shell 里要的是非交互入口；但它必须和 TUI 读**同一份**
//! manifest，所以直接复用 `config` / `ident` / `sops`。
//!
//! 安全边界（和 TUI 一致）：私钥只经环境变量交给 sops，不进 argv、不落盘、
//! 不进日志；只把请求的值打到 stdout。

use std::collections::BTreeMap;
use std::path::PathBuf;

use lazysop::config::{self, Config};
use lazysop::{ident, sops};

const HELP: &str = "\
sk —— 从 lazysop manifest 按需解密

用法：
  sk [--config <manifest>] <KEY>
  sk [--config <manifest>] --export
  sk [--config <manifest>] --list

选项：
  -c, --config <path>   指定 manifest（默认顺序：$SECRETS_MANIFEST、
                        $LAZYSOP_CONFIG、~/secrets/manifest.toml、
                        $XDG_CONFIG_HOME/lazysop/config.toml）
  -e, --export          按 manifest 的 [shell.exports] 一次解出所有变量，
                        输出 export 语句；给 eval \"$(sk --export)\" 用
  -l, --list            只列键名（读密文明文头，不解密、不需要身份）
  -h, --help            看这段帮助
  -V, --version         版本

输出是裸值、不带尾随换行。身份按 manifest 里 [[sops.identity]] 的顺序试，
第一个能解密的胜出。";

fn main() {
    let mut cfg_path: Option<PathBuf> = None;
    let mut key: Option<String> = None;
    let mut list = false;
    let mut export = false;

    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "-h" | "--help" => {
                println!("{HELP}");
                return;
            }
            "-V" | "--version" => {
                println!("sk {}", lazysop::VERSION);
                return;
            }
            "-l" | "--list" => list = true,
            "-e" | "--export" => export = true,
            "-c" | "--config" => match args.next() {
                Some(p) => cfg_path = Some(PathBuf::from(p)),
                None => die(2, "`--config` 后面要跟路径"),
            },
            other if key.is_none() => key = Some(other.to_string()),
            other => die(2, &format!("多余的参数：{other}")),
        }
    }

    if list && export {
        die(2, "`--list` 和 `--export` 不能一起用");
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

    if list {
        match lazysop::cipher::CipherFile::load(&loaded.cfg.file_path()) {
            Ok(c) => {
                for k in c.keys {
                    println!("{k}");
                }
            }
            Err(e) => die(2, &e.to_string()),
        }
        return;
    }

    if export {
        if key.is_some() {
            die(
                2,
                "`--export` 不接受 KEY（映射写在 manifest 的 [shell.exports]）",
            );
        }
        if loaded.cfg.shell.exports.is_empty() {
            die(2, "manifest 没有 [shell.exports] 映射");
        }
        let all = decrypt(&loaded.cfg);
        let mut out = String::new();
        for (var, name) in &loaded.cfg.shell.exports {
            match all.get(name) {
                Some(v) => {
                    out.push_str("export ");
                    out.push_str(var);
                    out.push('=');
                    out.push_str(&quote(v));
                    out.push('\n');
                }
                None => die(1, &format!("manifest 里 {var} 指向的键不存在：{name}")),
            }
        }
        print!("{out}");
        return;
    }

    let Some(key) = key else {
        die(2, "缺少 KEY（或者用 --list / --export）");
    };

    let all = decrypt(&loaded.cfg);
    match all.get(&key) {
        Some(v) => print!("{v}"),
        None => {
            eprintln!("没有这个键：{key}");
            eprintln!(
                "可用：{}",
                all.keys().cloned().collect::<Vec<_>>().join(", ")
            );
            std::process::exit(1);
        }
    }
}

/// 一次解密拿全部值；失败就带上最后一次身份的错误。
fn decrypt(cfg: &Config) -> BTreeMap<String, String> {
    let mut values = None;
    let got = ident::first_identity(cfg, |secret| {
        sops::decrypt_with(cfg, secret).map(|v| {
            if values.is_none() {
                values = Some(v);
            }
        })
    });
    match got {
        Ok(id) => values.unwrap_or_else(|| die(1, &format!("身份 {} 解出了空结果", id.name))),
        Err(e) => die(1, &format!("没有可用身份：{e}")),
    }
}

/// 单引号包起来；值里有单引号就按 shell 规则断开再拼。
fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

fn die(code: i32, msg: &str) -> ! {
    eprintln!("sk: {msg}");
    std::process::exit(code)
}

#[cfg(test)]
mod tests {
    use super::quote;

    #[test]
    fn quotes_plain_values() {
        assert_eq!(quote("abc123"), "'abc123'");
    }

    #[test]
    fn quotes_single_quotes() {
        assert_eq!(quote("a'b"), "'a'\\''b'");
    }

    #[test]
    fn keeps_newlines_inside_quotes() {
        assert_eq!(quote("a\nb"), "'a\nb'");
    }
}
