//! 领域模型（需求书 §2 / §5）。

use std::path::PathBuf;

use ratatui::style::Color;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum KeyState {
    /// 明文副本不存在
    Missing,
    /// 存在且与解密值逐字节相同
    Fresh,
    /// 存在但内容不等
    Stale,
    /// 存在，但没有可用身份，无法比对
    Unknown,
}

impl KeyState {
    pub fn symbol(self) -> &'static str {
        match self {
            KeyState::Missing => "○",
            KeyState::Fresh => "●",
            KeyState::Stale => "◐",
            KeyState::Unknown => "?",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            KeyState::Missing => "未激活",
            KeyState::Fresh => "已激活",
            KeyState::Stale => "过期",
            KeyState::Unknown => "未知",
        }
    }

    pub fn color(self) -> Color {
        match self {
            KeyState::Missing => Color::DarkGray,
            KeyState::Fresh => Color::Green,
            KeyState::Stale => Color::Yellow,
            KeyState::Unknown => Color::Magenta,
        }
    }
}

/// 一个 sops 顶层键 + 它此刻的状态。
#[derive(Clone, Debug)]
pub struct SecretKey {
    pub name: String,
    pub state: KeyState,
    /// 该键对应的明文副本路径（按 `state.materialized` 模板算出来）
    pub path: PathBuf,
    /// 磁盘上那份副本的字节数（存在时）
    pub size: Option<u64>,
    /// 外部声明里有没有它：`Some(true)` 已声明 / `Some(false)` 未声明（audit 报孤儿）/ `None` 未知
    pub declared: Option<bool>,
}

impl SecretKey {
    /// `!` = audit 说"密文里有、没人声明"
    pub fn flag(&self) -> &'static str {
        match self.declared {
            Some(false) => "!",
            _ => " ",
        }
    }
}

/// 面板（对应 lazygit 的 5 个 tab）
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Panel {
    Secrets,
    Recipients,
    History,
    Audit,
    Recovery,
}

impl Panel {
    pub const ALL: [Panel; 5] = [
        Panel::Secrets,
        Panel::Recipients,
        Panel::History,
        Panel::Audit,
        Panel::Recovery,
    ];

    pub fn index(self) -> usize {
        Panel::ALL.iter().position(|p| *p == self).unwrap_or(0)
    }

    pub fn title(self) -> &'static str {
        match self {
            Panel::Secrets => "Secrets",
            Panel::Recipients => "收件人",
            Panel::History => "历史",
            Panel::Audit => "审计",
            Panel::Recovery => "恢复",
        }
    }

    pub fn from_index(i: usize) -> Panel {
        Panel::ALL.get(i).copied().unwrap_or(Panel::Secrets)
    }
}

/// 收件人面板的一行：密文头部 ∪ 配置别名。
#[derive(Clone, Debug)]
pub struct RecipientRow {
    pub pubkey: String,
    pub alias: Option<String>,
    pub in_header: bool,
    pub in_config: bool,
}

impl RecipientRow {
    /// 两边都有 / 仅头部（`.sops.yaml` 里没有 → 下次 updatekeys 会删掉）/ 仅配置
    pub fn source(&self) -> &'static str {
        match (self.in_header, self.in_config) {
            (true, true) => "两边都有",
            (true, false) => "仅头部",
            (false, true) => "仅配置",
            (false, false) => "?",
        }
    }

    pub fn marker(&self) -> &'static str {
        match (self.in_header, self.in_config) {
            (true, true) => "✓",
            (true, false) => "!",
            (false, true) => "-",
            (false, false) => "?",
        }
    }

    pub fn display(&self) -> String {
        match &self.alias {
            Some(a) => format!("{a}  {}", short_key(&self.pubkey)),
            None => short_key(&self.pubkey),
        }
    }
}

pub fn short_key(k: &str) -> String {
    if k.len() <= 24 {
        return k.to_string();
    }
    format!("{}…{}", &k[..10], &k[k.len() - 6..])
}

/// 审计条目
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AuditKind {
    Ok,
    /// 真的有问题（会导致激活失败 / 泄漏）
    Fail,
    /// 只是提示（例如"密文里有、没声明"——不声明也能用，只是没人自动用它）
    Warn,
    Info,
}

#[derive(Clone, Debug)]
pub struct AuditItem {
    pub kind: AuditKind,
    pub text: String,
    /// 该行是否属于"某个键"的结论行（用于反推 declared）
    pub key: Option<String>,
}

/// 历史里的一条 commit
#[derive(Clone, Debug)]
pub struct Commit {
    pub sha: String,
    pub subject: String,
}

/// 每个键的状态统计，用于状态区
#[derive(Clone, Copy, Debug, Default)]
pub struct Summary {
    pub fresh: usize,
    pub stale: usize,
    pub missing: usize,
    pub unknown: usize,
    pub undeclared: usize,
}

impl Summary {
    pub fn from_keys(keys: &[SecretKey]) -> Self {
        let mut s = Summary::default();
        for k in keys {
            match k.state {
                KeyState::Fresh => s.fresh += 1,
                KeyState::Stale => s.stale += 1,
                KeyState::Missing => s.missing += 1,
                KeyState::Unknown => s.unknown += 1,
            }
            if k.declared == Some(false) {
                s.undeclared += 1;
            }
        }
        s
    }

    pub fn render(&self) -> String {
        format!(
            "{}● {}◐ {}○{}",
            self.fresh,
            self.stale,
            self.missing,
            if self.unknown > 0 {
                format!(" {}?", self.unknown)
            } else {
                String::new()
            }
        )
    }
}
