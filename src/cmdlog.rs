//! 命令日志（对应 lazygit 的 command log 面板）。

use std::time::Duration;

use crate::util::human_dur;

#[derive(Debug, Clone)]
pub struct Entry {
    /// 这条命令是干嘛的（给人看的标题）
    pub title: String,
    /// 已打码的 argv
    pub argv: String,
    pub code: Option<i32>,
    pub timed_out: bool,
    pub dur: Duration,
    /// 已打码的 stderr 尾 20 行
    pub stderr_tail: Vec<String>,
    /// 已打码的完整 stdout（看详情用）
    pub stdout: String,
    /// 已打码的完整 stderr
    pub stderr: String,
    pub at: String,
}

impl Entry {
    pub fn status_text(&self) -> String {
        match (self.timed_out, self.code) {
            (true, _) => "TIMEOUT".into(),
            (false, Some(0)) => "ok".into(),
            (false, Some(c)) => format!("exit {c}"),
            (false, None) => "signal".into(),
        }
    }

    pub fn ok(&self) -> bool {
        !self.timed_out && self.code == Some(0)
    }

    /// 面板里那一行
    pub fn headline(&self) -> String {
        format!(
            "{} {} {} · {} · {}",
            if self.ok() { "✓" } else { "✗" },
            self.at,
            self.title,
            human_dur(self.dur),
            self.status_text()
        )
    }
}

#[derive(Debug)]
pub struct CommandLog {
    pub entries: Vec<Entry>,
    pub visible: bool,
    pub scroll: usize,
    pub selected: usize,
    /// 面板高度（渲染时更新）
    pub height: usize,
}

impl Default for CommandLog {
    fn default() -> Self {
        CommandLog {
            entries: Vec::new(),
            visible: true,
            scroll: 0,
            selected: 0,
            height: 6,
        }
    }
}

impl CommandLog {
    pub fn push(&mut self, e: Entry) {
        self.entries.push(e);
        self.scroll = self.entries.len().saturating_sub(1);
        self.selected = self.entries.len().saturating_sub(1);
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn selected_entry(&self) -> Option<&Entry> {
        self.entries.get(self.selected)
    }

    pub fn up(&mut self) {
        self.selected = self.selected.saturating_sub(1);
        self.clamp_scroll();
    }

    pub fn down(&mut self) {
        if self.selected + 1 < self.entries.len() {
            self.selected += 1;
        }
        self.clamp_scroll();
    }

    pub fn top(&mut self) {
        self.selected = 0;
        self.scroll = 0;
    }

    pub fn bottom(&mut self) {
        self.selected = self.entries.len().saturating_sub(1);
        self.clamp_scroll();
    }

    fn clamp_scroll(&mut self) {
        let h = self.height.max(1);
        if self.selected < self.scroll {
            self.scroll = self.selected;
        }
        if self.selected >= self.scroll + h {
            self.scroll = self.selected + 1 - h;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(title: &str) -> Entry {
        Entry {
            title: title.into(),
            argv: "cmd".into(),
            code: Some(0),
            timed_out: false,
            dur: Duration::from_millis(12),
            stderr_tail: vec![],
            stdout: String::new(),
            stderr: String::new(),
            at: "12:00:00".into(),
        }
    }

    #[test]
    fn scrolling_stays_inside_window() {
        let mut log = CommandLog {
            height: 3,
            ..Default::default()
        };
        for i in 0..10 {
            log.push(entry(&format!("cmd{i}")));
        }
        // push 之后应该跟着最后一条
        assert_eq!(log.selected, 9);
        log.up();
        log.up();
        assert_eq!(log.selected, 7);
        log.top();
        assert_eq!(log.selected, 0);
        log.bottom();
        assert_eq!(log.selected, 9);
    }

    #[test]
    fn failure_headline_uses_cross() {
        let mut e = entry("sops set");
        e.code = Some(1);
        e.stderr_tail = vec!["no matching creation rules found".into()];
        assert!(!e.ok());
        assert!(e.headline().starts_with('✗'));
        assert_eq!(e.status_text(), "exit 1");
    }

    #[test]
    fn keeps_last_selected() {
        let mut log = CommandLog::default();
        log.push(entry("a"));
        log.push(entry("b"));
        assert_eq!(log.selected, 1);
        assert!(log.selected_entry().unwrap().headline().contains('✓'));
    }
}
