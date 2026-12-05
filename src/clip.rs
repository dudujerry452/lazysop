//! 剪贴板（INV-5）：复制后按期清空。
//!
//! 本机实测（F16 的修正）：
//! - 系统常驻 `wl-clip-persist --clipboard regular`（缺省的 wl-clipboard 在 Niri 下
//!   不保留内容，所以必须有人 persist）。
//! - 因此 `wl-copy --paste-once` **不可用**：persist 会立刻把空内容重新服务出去，
//!   粘贴到的是空串。→ 我们只用普通 `wl-copy`。
//! - `wl-copy --clear` 之后 persist 会把剪贴板变成 "Nothing is copied"（没有密钥，
//!   但不是真空）。所以清空做两步：先 `--clear`，再 `printf '' | wl-copy`。

use std::time::Duration;

use crate::proc::Cmd;

pub fn available() -> Option<&'static str> {
    if crate::proc::which("wl-copy").is_some() {
        Some("wl-copy")
    } else if crate::proc::which("xclip").is_some() {
        Some("xclip")
    } else {
        None
    }
}

/// 复制文本。返回用了哪个工具（给状态栏看）。
pub fn copy(text: &str, clear_after_secs: u64) -> Result<String, String> {
    let tool = available().ok_or_else(|| "没有 wl-copy / xclip，无法写剪贴板".to_string())?;
    let out = if tool == "wl-copy" {
        Cmd::new("wl-copy")
            .stdin(text.as_bytes().to_vec())
            .timeout(Duration::from_secs(5))
            .run()
    } else {
        Cmd::new("xclip")
            .args(["-selection", "clipboard", "-i"])
            .stdin(text.as_bytes().to_vec())
            .timeout(Duration::from_secs(5))
            .run()
    }
    .map_err(|e| format!("{tool} 起不来：{e}"))?;

    if !out.ok() {
        let detail = out.stderr_tail(3).join(" / ");
        return Err(format!(
            "{tool} 失败：{}{}",
            out.summary(),
            if detail.is_empty() {
                String::new()
            } else {
                format!("（{detail}）")
            }
        ));
    }

    if clear_after_secs > 0 {
        let secs = clear_after_secs;
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(secs));
            clear();
        });
    }
    Ok(tool.to_string())
}

/// 清空剪贴板（退出、panic、定时到期时都调）
pub fn clear() {
    if crate::proc::which("wl-copy").is_some() {
        let _ = Cmd::new("wl-copy")
            .arg("--clear")
            .timeout(Duration::from_secs(3))
            .run();
        // persist 会把 "Nothing is copied" 重新播出去；再写一个空串才是真清空
        let _ = Cmd::new("wl-copy")
            .stdin(Vec::new())
            .timeout(Duration::from_secs(3))
            .run();
    } else if crate::proc::which("xclip").is_some() {
        let _ = Cmd::new("xclip")
            .args(["-selection", "clipboard", "-i"])
            .stdin(Vec::new())
            .timeout(Duration::from_secs(3))
            .run();
    }
}
