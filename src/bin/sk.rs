//! `sk` —— 从 lazysop manifest 按需解密一个键。
//!
//! 为什么是独立二进制而不是 TUI 的子命令：
//! - shell 里要的是 `export X="$(sk KEY)"`，不经过终端初始化；
//! - 但它必须和 TUI 读**同一份** manifest，所以直接复用 `config` / `ident` / `sops`。
//!
//! 安全边界（和 TUI 一致）：
//! - 私钥只经环境变量交给 sops：不进 argv、不落盘、不进日志；
//! - 只把请求的那个值打到 stdout；其余值只在内存里。

use std::path::PathBuf;

use lazysop::config;
use lazysop::{ident, sops};

const HELP: &str = "\
sk —— 从 lazysop manifest 按需解密一个键

用法：
  sk [--config <manifest>] <KEY>
  sk [--config <manifest>] --list

选项：
  -c, --config <path>   指定 manifest（默认顺序：$SECRETS_MANIFEST、
                        $LAZYSOP_CONFIG、$XDG_CONFIG_HOME/lazysop/config.toml、
                        ~/secrets/manifest.toml）
  -l, --list            只列键名（读密文明文头，不解密、不需要身份）
  -h, --help            看这段帮助
  -V, --version         版本

输出是裸值、不带尾随换行。身份按 manifest 里 [[sops.identity]] 的顺序试，
第一个能解密的胜出。";

fn main() {
    let mut cfg_path: Option<PathBuf> = None;
    let mut key: Option<String> = None;
    let mut list = false;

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
            "-c" | "--config" => match args.next() {
                Some(p) => cfg_path = Some(PathBuf::from(p)),
                None => die(2, "`--config` 后面要跟路径"),
            },
            other if key.is_none() => key = Some(other.to_string()),
            other => die(2, &format!("多余的参数：{other}")),
        }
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

    let Some(key) = key else {
        die(2, "缺少 KEY（或者用 --list 只看键名）");
    };

    // 一次解密拿全部值；只打印请求的那个键。
    let mut values = None;
    let got = ident::first_identity(&loaded.cfg, |secret| {
        sops::decrypt_with(&loaded.cfg, secret).map(|v| {
            if values.is_none() {
                values = Some(v);
            }
        })
    });

    let id = match got {
        Ok(id) => id,
        Err(e) => die(1, &format!("没有可用身份：{e}")),
    };
    let Some(all) = values else {
        die(1, &format!("身份 {} 解出了空结果", id.name));
    };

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

fn die(code: i32, msg: &str) -> ! {
    eprintln!("sk: {msg}");
    std::process::exit(code)
}
