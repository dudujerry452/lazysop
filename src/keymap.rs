//! 键位表：**单一数据源**（FR-07）。
//! 帮助弹窗、快捷键提示条、事件分发三者都从这张表读，不允许手写维护两份。

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Ctx {
    Global,
    Secrets,
    Recipients,
    History,
    Audit,
    Recovery,
    Main,
    CommandLog,
}

impl Ctx {
    pub fn title(self) -> &'static str {
        match self {
            Ctx::Global => "全局",
            Ctx::Secrets => "Secrets 面板",
            Ctx::Recipients => "收件人面板",
            Ctx::History => "历史面板",
            Ctx::Audit => "审计面板",
            Ctx::Recovery => "恢复面板",
            Ctx::Main => "主面板",
            Ctx::CommandLog => "命令日志",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action {
    // 全局
    SwitchPanel(usize),
    PrevTab,
    NextTab,
    Help,
    Quit,
    RefreshAll,
    Shell,
    ToggleCommandLog,
    ScreenMode(bool),
    FocusMain,
    Cancel,
    Suspend,
    Search,
    PageUp,
    PageDown,
    ListTop,
    ListBottom,
    RangeStart,
    RangeUp,
    RangeDown,
    MainScrollUp,
    MainScrollDown,
    NextFocus,
    // 列表通用
    NavUp,
    NavDown,
    // Secrets
    Mark,
    MarkAll,
    CopyValue,
    CopyName,
    Open,
    Edit,
    NewKey,
    Delete,
    RefreshOne,
    Filter,
    RawBlock,
    OpenEditor,
    Snippet,
    Danger,
    Activate,
    ToggleNote,
    // 收件人
    RecipientDetail,
    AddRecipient,
    RemoveRecipient,
    ReloadHeader,
    // 历史
    HistoryDetail,
    CopySha,
    // 审计
    AuditRerun,
    AuditDetail,
    AuditCopy,
    AuditFailuresOnly,
    // 恢复
    RecoveryInput,
    RecoveryVerify,
    RecoveryReplace,
    RecoveryExport,
    // 命令日志
    LogUp,
    LogDown,
    LogCopy,
    LogDetail,
}

#[derive(Clone, Copy)]
pub struct Binding {
    pub keys: &'static [&'static str],
    pub desc: &'static str,
    pub action: Action,
}

const fn b(keys: &'static [&'static str], desc: &'static str, action: Action) -> Binding {
    Binding { keys, desc, action }
}

pub struct Section {
    pub ctx: Ctx,
    pub bindings: &'static [Binding],
}

pub static SECTIONS: &[Section] = &[
    Section {
        ctx: Ctx::Global,
        bindings: &[
            b(&["1"], "Secrets 面板", Action::SwitchPanel(0)),
            b(&["2"], "收件人面板", Action::SwitchPanel(1)),
            b(&["3"], "历史面板", Action::SwitchPanel(2)),
            b(&["4"], "审计面板", Action::SwitchPanel(3)),
            b(&["5"], "恢复面板", Action::SwitchPanel(4)),
            b(&["["], "上一个面板", Action::PrevTab),
            b(&["]"], "下一个面板", Action::NextTab),
            b(&["?"], "键位帮助", Action::Help),
            b(&["q"], "退出（有未激活改动时二次确认）", Action::Quit),
            b(&["<c-c>"], "退出", Action::Quit),
            b(&["R"], "重新判定全部状态", Action::RefreshAll),
            b(&[":"], "执行 shell 命令", Action::Shell),
            b(&["@"], "显示 / 隐藏命令日志", Action::ToggleCommandLog),
            b(
                &["+"],
                "屏幕模式 normal → half → full",
                Action::ScreenMode(true),
            ),
            b(
                &["_"],
                "屏幕模式 full → half → normal",
                Action::ScreenMode(false),
            ),
            b(&["0"], "聚焦主面板", Action::FocusMain),
            b(
                &["<tab>"],
                "列表 → 主面板 → 命令日志 轮换焦点",
                Action::NextFocus,
            ),
            b(&["<esc>"], "取消 / 返回", Action::Cancel),
            b(&["<c-z>"], "挂起", Action::Suspend),
            b(&["/"], "搜索当前面板", Action::Search),
            b(&[","], "向上翻页", Action::PageUp),
            b(&["."], "向下翻页", Action::PageDown),
            b(&["<"], "跳到顶部", Action::ListTop),
            b(&[">"], "跳到底部", Action::ListBottom),
            b(&["v"], "开始区间选择", Action::RangeStart),
            b(&["<shift+up>"], "区间选择：向上扩展", Action::RangeUp),
            b(&["<shift+down>"], "区间选择：向下扩展", Action::RangeDown),
            b(&["<pgup>"], "主面板向上滚", Action::MainScrollUp),
            b(&["<pgdown>"], "主面板向下滚", Action::MainScrollDown),
            b(&["K"], "主面板向上滚（同 pgup）", Action::MainScrollUp),
            b(&["J"], "主面板向下滚（同 pgdown）", Action::MainScrollDown),
        ],
    },
    Section {
        ctx: Ctx::Secrets,
        bindings: &[
            b(&["j", "<down>"], "下一个键", Action::NavDown),
            b(&["k", "<up>"], "上一个键", Action::NavUp),
            b(&["a"], "激活（跑 activate.command）", Action::Activate),
            b(&["<enter>"], "看明细；再按一次显示明文", Action::Open),
            b(
                &["y"],
                "复制明文（--paste-once + 定时清空）",
                Action::CopyValue,
            ),
            b(&["Y"], "复制键名", Action::CopyName),
            b(&["e"], "编辑值（sops set --value-stdin）", Action::Edit),
            b(&["n"], "新建键", Action::NewKey),
            b(&["d"], "删除键（sops unset）", Action::Delete),
            b(&["<space>"], "标记（批量操作集）", Action::Mark),
            b(&["A"], "全选 / 全不选", Action::MarkAll),
            b(&["r"], "只刷新选中键的状态", Action::RefreshOne),
            b(
                &["f"],
                "过滤：全部 / 已激活 / 过期 / 未激活 / 未声明",
                Action::Filter,
            ),
            b(&["i"], "查看该键的原始密文块（只读）", Action::RawBlock),
            b(&["o"], "用 $EDITOR 打开 sops 文件", Action::OpenEditor),
            b(&["s"], "生成声明片段", Action::Snippet),
            b(&["D"], "危险区：rotate / updatekeys", Action::Danger),
            b(&["g"], "显示 / 隐藏明文", Action::ToggleNote),
        ],
    },
    Section {
        ctx: Ctx::Recipients,
        bindings: &[
            b(&["j"], "下一个", Action::NavDown),
            b(&["k"], "上一个", Action::NavUp),
            b(
                &["<enter>"],
                "主面板看 stanza 与别名来源",
                Action::RecipientDetail,
            ),
            b(&["y"], "复制公钥", Action::CopyName),
            b(
                &["n"],
                "新增收件人（只生成片段，不写 .sops.yaml）",
                Action::AddRecipient,
            ),
            b(
                &["d"],
                "生成「移除该收件人 + updatekeys」预览",
                Action::RemoveRecipient,
            ),
            b(&["r"], "重读密文头部", Action::ReloadHeader),
        ],
    },
    Section {
        ctx: Ctx::History,
        bindings: &[
            b(&["j"], "下一条", Action::NavDown),
            b(&["k"], "上一条", Action::NavUp),
            b(
                &["<enter>"],
                "看该次提交改了哪些键名（不显示值）",
                Action::HistoryDetail,
            ),
            b(&["y"], "复制 commit sha", Action::CopySha),
        ],
    },
    Section {
        ctx: Ctx::Audit,
        bindings: &[
            b(&["j"], "下一条", Action::NavDown),
            b(&["k"], "上一条", Action::NavUp),
            b(&["r"], "重跑 audit.command", Action::AuditRerun),
            b(&["<enter>"], "看条目详情", Action::AuditDetail),
            b(&["y"], "复制条目文本", Action::AuditCopy),
            b(&["f"], "只看失败项", Action::AuditFailuresOnly),
        ],
    },
    Section {
        ctx: Ctx::Recovery,
        bindings: &[
            b(
                &["i"],
                "输入 24 词（不回显、不进历史、不落盘）",
                Action::RecoveryInput,
            ),
            b(
                &["<enter>"],
                "校验并试解（判定是不是另一把 key）",
                Action::RecoveryVerify,
            ),
            b(
                &["w"],
                "把派生身份写成本机身份文件（需确认）",
                Action::RecoveryReplace,
            ),
            b(
                &["E"],
                "把当前身份导出成 24 词（只显示文件路径）",
                Action::RecoveryExport,
            ),
        ],
    },
    Section {
        ctx: Ctx::Main,
        bindings: &[
            b(&["j", "<down>"], "向下滚", Action::MainScrollDown),
            b(&["k", "<up>"], "向上滚", Action::MainScrollUp),
            b(&["<enter>"], "显示 / 隐藏明文", Action::Open),
            b(&["y"], "复制主面板全文", Action::CopyValue),
            b(&["<esc>"], "回到列表", Action::Cancel),
        ],
    },
    Section {
        ctx: Ctx::CommandLog,
        bindings: &[
            b(&["j"], "下一条", Action::LogDown),
            b(&["k"], "上一条", Action::LogUp),
            b(&["y"], "复制命令文本", Action::LogCopy),
            b(
                &["<enter>"],
                "看完整 stdout / stderr（值已打码）",
                Action::LogDetail,
            ),
            b(&["<esc>"], "回到列表", Action::Cancel),
        ],
    },
];

pub fn section(ctx: Ctx) -> &'static [Binding] {
    SECTIONS
        .iter()
        .find(|s| s.ctx == ctx)
        .map(|s| s.bindings)
        .unwrap_or(&[])
}

/// 查找按键对应的动作：先本面板，再全局。
pub fn lookup(ctx: Ctx, key: &str) -> Option<(Action, &'static str)> {
    for sec in [ctx, Ctx::Global] {
        for b in section(sec) {
            if b.keys.contains(&key) {
                return Some((b.action, b.desc));
            }
        }
    }
    None
}

/// 快捷键提示条（按宽度挑能放下的；同一动作只出现一次）
pub fn hints(ctx: Ctx, width: usize) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut used = 0usize;
    let mut seen: Vec<Action> = Vec::new();
    let one = |b: &Binding, out: &mut Vec<String>, used: &mut usize, seen: &mut Vec<Action>| {
        if seen.contains(&b.action) {
            return;
        }
        let keys = b.keys.join("/");
        let s = format!("{keys} {}", short_desc(b.desc));
        let w = crate::util::width_of(&s) + 2;
        if *used + w <= width {
            *used += w;
            out.push(s);
            seen.push(b.action);
        }
    };
    for b in section(ctx) {
        one(b, &mut out, &mut used, &mut seen);
    }
    for b in section(Ctx::Global) {
        one(b, &mut out, &mut used, &mut seen);
    }
    out
}

/// 提示条用的一句话：去掉括号里的补充说明，再按显示宽度截断
fn short_desc(d: &'static str) -> String {
    let d = d.split(['（', '：', '；']).next().unwrap_or(d).trim();
    crate::util::truncate_display(d, 14)
}

/// 帮助弹窗的行：(键, 说明)
pub fn help_rows() -> Vec<(Ctx, Vec<(String, String)>)> {
    SECTIONS
        .iter()
        .map(|s| {
            let rows = s
                .bindings
                .iter()
                .map(|b| (b.keys.join(" / "), b.desc.to_string()))
                .collect();
            (s.ctx, rows)
        })
        .collect()
}

/// 按键 → 表里的规范名
pub fn key_name(ev: &KeyEvent) -> Option<String> {
    use KeyCode::*;
    let m = ev.modifiers;
    let ctrl = m.contains(KeyModifiers::CONTROL);
    let shift = m.contains(KeyModifiers::SHIFT);
    let name = match ev.code {
        Char(' ') => "<space>".to_string(),
        Char(c) => {
            if ctrl {
                format!("<c-{}>", c.to_ascii_lowercase())
            } else {
                c.to_string()
            }
        }
        Enter => "<enter>".into(),
        Esc => "<esc>".into(),
        Tab => "<tab>".into(),
        Backspace => "<backspace>".into(),
        Delete => "<delete>".into(),
        Home => "<home>".into(),
        End => "<end>".into(),
        PageUp => "<pgup>".into(),
        PageDown => "<pgdown>".into(),
        Up => if shift { "<shift+up>" } else { "<up>" }.into(),
        Down => if shift { "<shift+down>" } else { "<down>" }.into(),
        Left => "<left>".into(),
        Right => "<right>".into(),
        Insert => "<insert>".into(),
        _ => return None,
    };
    Some(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: KeyCode, m: KeyModifiers) -> KeyEvent {
        KeyEvent::new(code, m)
    }

    #[test]
    fn key_names() {
        assert_eq!(
            key_name(&key(KeyCode::Char('q'), KeyModifiers::NONE)).unwrap(),
            "q"
        );
        assert_eq!(
            key_name(&key(KeyCode::Char('c'), KeyModifiers::CONTROL)).unwrap(),
            "<c-c>"
        );
        assert_eq!(
            key_name(&key(KeyCode::Up, KeyModifiers::SHIFT)).unwrap(),
            "<shift+up>"
        );
        assert_eq!(
            key_name(&key(KeyCode::Enter, KeyModifiers::NONE)).unwrap(),
            "<enter>"
        );
        assert_eq!(
            key_name(&key(KeyCode::Char(' '), KeyModifiers::NONE)).unwrap(),
            "<space>"
        );
    }

    #[test]
    fn no_duplicate_keys_within_a_section() {
        for s in SECTIONS {
            let mut seen: Vec<&'static str> = Vec::new();
            for b in s.bindings {
                assert!(!b.keys.is_empty(), "{} 有空键位", s.ctx.title());
                assert!(!b.desc.is_empty());
                for k in b.keys {
                    assert!(!seen.contains(k), "{} 里 {} 重复绑定", s.ctx.title(), k);
                    seen.push(k);
                }
            }
        }
    }

    #[test]
    fn every_section_has_bindings() {
        for s in SECTIONS {
            assert!(!s.bindings.is_empty(), "{} 没有键位", s.ctx.title());
        }
    }

    #[test]
    fn lookup_prefers_panel_over_global() {
        let (a, _) = lookup(Ctx::Main, "j").unwrap();
        assert_eq!(a, Action::MainScrollDown);
        let (a, _) = lookup(Ctx::Secrets, "a").unwrap();
        assert_eq!(a, Action::Activate);
        // 全局的 R 在面板里也有效
        let (a, _) = lookup(Ctx::Audit, "R").unwrap();
        assert_eq!(a, Action::RefreshAll);
    }

    #[test]
    fn hints_respect_width() {
        let h = hints(Ctx::Secrets, 120);
        assert!(!h.is_empty());
        let total: usize = h.iter().map(|s| crate::util::width_of(s) + 2).sum();
        assert!(total <= 120);
    }
}
