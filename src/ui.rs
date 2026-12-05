//! 渲染层（Presentation）：只读 App，不改状态（除了把视口高度回写给 App，用于翻页）。
//!
//! 视觉语言跟 lazygit 对齐：细边框、青色标题、反显选中行、底下一行快捷键提示条。
//! 颜色集中在 `theme` 里，一处改全改。

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};

pub use crate::theme::Theme;
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Wrap};

use crate::app::{App, Filter, Focus, InputKind, Mode, ScreenMode, StatusKind};
use crate::keymap::{self, Ctx};
use crate::model::{AuditKind, Panel};
use crate::util;

pub fn draw(f: &mut Frame, app: &mut App) {
    let area = f.area();
    if area.height < 6 || area.width < 20 {
        f.render_widget(
            Paragraph::new("终端太小（至少 20x6）").style(Style::default().fg(Theme::ERR)),
            area,
        );
        return;
    }

    let log_rows = if app.log.visible && !app.log.is_empty() {
        match app.screen {
            ScreenMode::Normal => 7,
            ScreenMode::Half => 5,
            ScreenMode::Full => 3,
        }
    } else {
        0
    };

    let rows = Layout::vertical([
        Constraint::Length(3),
        Constraint::Min(4),
        Constraint::Length(log_rows),
        Constraint::Length(1),
    ])
    .split(area);

    draw_status(f, app, rows[0]);

    let list_w = match app.screen {
        ScreenMode::Full => 24u16.min(area.width / 3),
        _ => 36u16.min(area.width.saturating_sub(24)),
    };
    let cols = Layout::horizontal([Constraint::Length(list_w), Constraint::Min(10)]).split(rows[1]);

    app.list_height = cols[0].height.saturating_sub(2) as usize;
    app.main_height = cols[1].height.saturating_sub(2) as usize;
    app.log_height = rows[2].height.saturating_sub(2) as usize;
    app.main_width = cols[1].width.saturating_sub(2) as usize;

    draw_list(f, app, cols[0]);
    draw_main(f, app, cols[1]);
    if log_rows > 0 {
        draw_log(f, app, rows[2]);
    }
    draw_hints(f, app, rows[3]);

    match &app.mode {
        Mode::Help { scroll } => draw_help(f, app, area, *scroll),
        Mode::Confirm { .. } => draw_confirm(f, app, area),
        Mode::Menu { .. } => draw_menu(f, app, area),
        Mode::Input { .. } => draw_input(f, app, area),
        Mode::Message { .. } => draw_message(f, app, area),
        Mode::Normal => {}
    }
}

// ---------------- 状态区 ----------------

fn draw_status(f: &mut Frame, app: &App, area: Rect) {
    let width = area.width as usize;
    let s = app.summary();
    let wd = short_path(&app.cfg.workdir());
    let file = short_path(&app.cfg.file_path());

    let l1: Vec<Span> = vec![
        Span::styled(
            format!("[{}] ", app.screen.label()),
            Style::default().fg(Theme::DIM),
        ),
        Span::styled("file ", Theme::label()),
        Span::styled(file, Style::default().fg(Theme::ACCENT)),
        Span::styled("  workdir ", Theme::label()),
        Span::styled(wd, Style::default().fg(Theme::ACCENT)),
    ];

    let ident = if app.probes.is_empty() {
        ("identity （未探测）".to_string(), Theme::DIM)
    } else {
        let parts: Vec<String> = app
            .probes
            .iter()
            .map(|p| format!("{} {}", p.name, if p.ok { "✓" } else { "✗" }))
            .collect();
        (
            format!("identity {}", parts.join("  ")),
            if app.identity.is_some() {
                Theme::OK
            } else {
                Theme::ERR
            },
        )
    };
    let mut l2: Vec<Span> = vec![
        Span::styled(ident.0, Style::default().fg(ident.1)),
        Span::styled("   激活 ", Theme::label()),
    ];
    for (n, sym, color) in [
        (s.fresh, "●", Theme::OK),
        (s.stale, "◐", Theme::WARN),
        (s.missing, "○", Theme::DIM),
    ] {
        l2.push(Span::styled(
            format!("{n}{sym} "),
            Style::default().fg(color),
        ));
    }
    if s.unknown > 0 {
        l2.push(Span::styled(
            format!("{}? ", s.unknown),
            Style::default().fg(Theme::INFO),
        ));
    }
    if s.undeclared > 0 {
        l2.push(Span::styled(
            format!("!{}未声明 ", s.undeclared),
            Style::default().fg(Theme::WARN),
        ));
    }
    if app.audit.failures() > 0 {
        l2.push(Span::styled(
            format!("audit ✗{} ", app.audit.failures()),
            Style::default().fg(Theme::ERR),
        ));
    } else if app.audit.warnings() > 0 {
        l2.push(Span::styled(
            format!("audit ⚠{} ", app.audit.warnings()),
            Style::default().fg(Theme::WARN),
        ));
    }
    right_align(
        &mut l2,
        &format!("{} 个键 · {} 收件人", app.keys.len(), app.recipients.len()),
        width,
    );

    let mut l3: Vec<Span> = vec![
        Span::styled("git ", Theme::label()),
        Span::styled(
            if app.tools.git {
                if app.git_dirty { "dirty" } else { "clean" }
            } else {
                "n/a"
            },
            Style::default().fg(if app.git_dirty {
                Theme::WARN
            } else {
                Theme::DIM
            }),
        ),
    ];
    if let Some((t, ok)) = &app.last_activate {
        l3.push(Span::styled("   activate ", Theme::label()));
        l3.push(Span::styled(
            format!("{t} {}", if *ok { "✓" } else { "✗" }),
            Style::default().fg(if *ok { Theme::OK } else { Theme::ERR }),
        ));
    }
    if let Some(secs) = app.clipboard_left() {
        l3.push(Span::styled("   clipboard ", Theme::label()));
        l3.push(Span::styled(
            format!("{secs}s 后清空"),
            Style::default().fg(Theme::WARN),
        ));
    }
    let missing = app.tools.missing();
    if !missing.is_empty() {
        l3.push(Span::styled("   缺 ", Theme::label()));
        l3.push(Span::styled(
            missing.join(" "),
            Style::default().fg(Theme::ERR),
        ));
    }
    if !app.status.is_empty() {
        l3.push(Span::styled("   ", Theme::label()));
        l3.push(Span::styled(
            app.status.clone(),
            Style::default().fg(match app.status_kind {
                StatusKind::Info => Theme::TEXT,
                StatusKind::Ok => Theme::OK,
                StatusKind::Warn => Theme::WARN,
                StatusKind::Err => Theme::ERR,
            }),
        ));
    }

    let lines = vec![
        Line::from(truncate_spans(l1, width)),
        Line::from(truncate_spans(l2, width)),
        Line::from(truncate_spans(l3, width)),
    ];
    f.render_widget(Paragraph::new(Text::from(lines)), area);
}

/// 把一段右对齐的信息塞进同一行（放不下就不放）
fn right_align(spans: &mut Vec<Span<'static>>, right: &str, width: usize) {
    let left: usize = spans.iter().map(|s| util::width_of(&s.content)).sum();
    let need = util::width_of(right);
    if left + need + 2 <= width {
        spans.push(Span::raw(" ".repeat(width - left - need)));
        spans.push(Span::styled(right.to_string(), Theme::hint()));
    }
}

fn truncate_spans(spans: Vec<Span<'static>>, width: usize) -> Vec<Span<'static>> {
    let mut out = Vec::new();
    let mut used = 0usize;
    for s in spans {
        let w = util::width_of(&s.content);
        if used + w <= width {
            used += w;
            out.push(s);
        } else {
            let room = width.saturating_sub(used);
            if room > 1 {
                out.push(Span::styled(
                    format!("{}…", util::truncate_display(&s.content, room - 1)),
                    s.style,
                ));
            }
            break;
        }
    }
    out
}

// ---------------- 列表面板 ----------------

fn draw_list(f: &mut Frame, app: &App, area: Rect) {
    let inner_w = area.width.saturating_sub(2) as usize;
    let inner_h = area.height.saturating_sub(2) as usize;
    let sel = app.sel[app.panel.index()];
    let lines = list_lines(app, inner_w);
    let offset = window_offset(lines.len(), sel, inner_h);

    let mut block = Block::default()
        .borders(Borders::ALL)
        .border_style(Theme::border(app.focus == Focus::List))
        .title(Span::styled(
            format!(" {} ", list_title(app)),
            Theme::title(app.focus == Focus::List),
        ));
    if lines.len() > inner_h {
        block = block.title_top(
            Line::from(Span::styled(
                format!(" {}/{} ", sel + 1, lines.len()),
                Theme::hint(),
            ))
            .right_aligned(),
        );
    }

    let visible: Vec<Line> = lines.into_iter().skip(offset).take(inner_h).collect();
    f.render_widget(Paragraph::new(Text::from(visible)).block(block), area);
}

fn list_title(app: &App) -> String {
    let n = app.panel.index() + 1;
    let extra = match app.panel {
        Panel::Secrets => {
            let vis = app.visible_keys().len();
            let all = app.keys.len();
            let mut s = if vis == all {
                format!("{all}")
            } else {
                format!("{vis}/{all}")
            };
            if app.filter != Filter::All {
                s.push_str(&format!(" [{}]", app.filter.label()));
            }
            if let Some(q) = &app.search {
                s.push_str(&format!(" /{q}"));
            }
            if !app.marks.is_empty() {
                s.push_str(&format!(" ✻{}", app.marks.len()));
            }
            s
        }
        Panel::Recipients => format!("{}", app.recipients.len()),
        Panel::History => format!("{}", app.history.len()),
        Panel::Audit => format!(
            "{}{}{}",
            app.audit.items.len(),
            if app.audit.failures() > 0 {
                format!(" ✗{}", app.audit.failures())
            } else {
                String::new()
            },
            if app.audit.warnings() > 0 {
                format!(" ⚠{}", app.audit.warnings())
            } else {
                String::new()
            }
        ),
        Panel::Recovery => "向导".to_string(),
    };
    format!("{n} {} {extra}", app.panel.title())
}

fn list_lines(app: &App, width: usize) -> Vec<Line<'static>> {
    let sel = app.sel[app.panel.index()];
    let mut out: Vec<Line<'static>> = Vec::new();
    // 行首一个 2 格 gutter：标记 / 状态符号
    let gutter = |first: Span<'static>, selected: bool| -> Vec<Span<'static>> {
        if selected {
            vec![first, Span::styled(" ", Theme::selected())]
        } else {
            vec![first, Span::raw(" ")]
        }
    };

    match app.panel {
        Panel::Secrets => {
            for (pos, idx) in app.visible_keys().iter().enumerate() {
                let k = &app.keys[*idx];
                let marked = app.marks.contains(&k.name);
                let selected = pos == sel;
                let sym_style = if selected {
                    Theme::selected()
                } else {
                    Theme::key_state(k.state)
                };
                let mut spans = gutter(
                    Span::styled(if marked { "✻" } else { k.state.symbol() }, sym_style),
                    selected,
                );
                spans.push(Span::styled(
                    pad(&k.name, width.saturating_sub(3)),
                    text_style(selected, marked),
                ));
                if k.flag() == "!" {
                    // 未声明只是提示（不声明也能解密），用黄色
                    spans.push(Span::styled("!", Style::default().fg(Theme::WARN)));
                }
                out.push(Line::from(spans));
            }
        }
        Panel::Recipients => {
            for (pos, r) in app.recipients.iter().enumerate() {
                let selected = pos == sel;
                let color = match r.source() {
                    "两边都有" => Theme::OK,
                    "仅头部" => Theme::WARN,
                    "仅配置" => Theme::DIM,
                    _ => Theme::TEXT,
                };
                let mut spans = gutter(
                    Span::styled(
                        r.marker(),
                        if selected {
                            Theme::selected()
                        } else {
                            Style::default().fg(color)
                        },
                    ),
                    selected,
                );
                spans.push(Span::styled(
                    pad(&r.display(), width.saturating_sub(3)),
                    text_style(selected, false),
                ));
                out.push(Line::from(spans));
            }
        }
        Panel::History => {
            for (pos, c) in app.history.iter().enumerate() {
                let selected = pos == sel;
                let short = if c.sha.len() > 7 { &c.sha[..7] } else { &c.sha };
                let mut spans = gutter(
                    Span::styled(
                        "·",
                        if selected {
                            Theme::selected()
                        } else {
                            Theme::hint()
                        },
                    ),
                    selected,
                );
                spans.push(Span::styled(
                    format!("{short} "),
                    if selected {
                        Theme::selected()
                    } else {
                        Style::default().fg(Theme::ACCENT)
                    },
                ));
                spans.push(Span::styled(
                    pad(&c.subject, width.saturating_sub(11)),
                    text_style(selected, false),
                ));
                out.push(Line::from(spans));
            }
        }
        Panel::Audit => {
            for (pos, item) in app.audit.visible(app.audit_only_fail).iter().enumerate() {
                let selected = pos == sel;
                let (sym, color) = match item.kind {
                    AuditKind::Ok => ("✓", Theme::OK),
                    AuditKind::Fail => ("✗", Theme::ERR),
                    AuditKind::Warn => ("!", Theme::WARN),
                    AuditKind::Info => ("·", Theme::DIM),
                };
                let mut spans = gutter(
                    Span::styled(
                        sym,
                        if selected {
                            Theme::selected()
                        } else {
                            Style::default().fg(color)
                        },
                    ),
                    selected,
                );
                let text = item.text.trim_start_matches(['✓', '✗', '-']).trim_start();
                spans.push(Span::styled(
                    pad(text, width.saturating_sub(3)),
                    text_style(selected, false),
                ));
                out.push(Line::from(spans));
            }
        }
        Panel::Recovery => {
            let done = app.recovery.derived.is_some();
            let steps: [(&str, bool, &str); 5] = [
                ("1", app.recovery.words.is_some(), "按 i 输入 24 词"),
                ("2", done, "BIP39 校验和"),
                ("3", app.recovery.test.is_some(), "<enter> 试解 + 比对"),
                ("4", app.recovery.wrote_identity.is_some(), "w 写成本机身份"),
                ("E", app.recovery.export_path.is_some(), "导出当前身份"),
            ];
            for (k, ok, desc) in steps {
                let mut spans = gutter(
                    Span::styled(
                        if ok { "✓" } else { "·" },
                        if ok {
                            Style::default().fg(Theme::OK)
                        } else {
                            Theme::hint()
                        },
                    ),
                    false,
                );
                spans.push(Span::styled(
                    format!("{k} "),
                    Style::default().fg(Theme::ACCENT),
                ));
                spans.push(Span::styled(desc.to_string(), Theme::value()));
                out.push(Line::from(spans));
            }
        }
    }
    out
}

fn text_style(selected: bool, marked: bool) -> Style {
    if selected {
        Theme::selected()
    } else if marked {
        Style::default().fg(Theme::MARK)
    } else {
        Theme::value()
    }
}

/// 用空格补满宽度，让反显选中行是一整条
fn pad(text: &str, width: usize) -> String {
    let t = util::truncate_display(text, width);
    let used = util::width_of(&t);
    format!("{t}{}", " ".repeat(width.saturating_sub(used)))
}

fn window_offset(len: usize, sel: usize, height: usize) -> usize {
    if height == 0 || len <= height {
        return 0;
    }
    if sel < height {
        0
    } else {
        (sel + 1).saturating_sub(height).min(len - height)
    }
}

// ---------------- 主面板 ----------------

fn draw_main(f: &mut Frame, app: &App, area: Rect) {
    let title = format!(" {} · {} ", app.panel.title(), focus_name(app.focus));
    let mut block = Block::default()
        .borders(Borders::ALL)
        .border_style(Theme::border(app.focus == Focus::Main))
        .title(Span::styled(title, Theme::title(app.focus == Focus::Main)));
    let inner_h = area.height.saturating_sub(2) as usize;
    if app.main.lines.len() > inner_h {
        let pct = if app.main.lines.is_empty() {
            100
        } else {
            (app.main.scroll * 100) / app.main.lines.len().max(1)
        };
        block = block.title_top(
            Line::from(Span::styled(format!(" {pct}% "), Theme::hint())).right_aligned(),
        );
    }

    let mut p = Paragraph::new(Text::from(app.main.lines.clone()))
        .block(block)
        .wrap(Wrap { trim: false });
    if app.main.scroll > 0 {
        p = p.scroll((app.main.scroll.min(u16::MAX as usize) as u16, 0));
    }
    f.render_widget(p, area);
}

fn focus_name(f: Focus) -> &'static str {
    match f {
        Focus::List => "列表",
        Focus::Main => "主面板",
        Focus::Log => "日志",
    }
}

// ---------------- 命令日志 ----------------

fn draw_log(f: &mut Frame, app: &App, area: Rect) {
    let inner_w = area.width.saturating_sub(2) as usize;
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Theme::border(app.focus == Focus::Log))
        .title(Span::styled(
            format!(" 命令日志 {} (@ 隐藏) ", app.log.entries.len()),
            Theme::title(app.focus == Focus::Log),
        ));
    let h = area.height.saturating_sub(2) as usize;
    let offset = window_offset(app.log.entries.len(), app.log.selected, h);

    let lines: Vec<Line> = app
        .log
        .entries
        .iter()
        .enumerate()
        .skip(offset)
        .take(h)
        .map(|(i, e)| {
            let selected = i == app.log.selected && app.focus == Focus::Log;
            let mut spans = vec![
                Span::styled(
                    if e.ok() { "✓ " } else { "✗ " },
                    Style::default().fg(if e.ok() { Theme::OK } else { Theme::ERR }),
                ),
                Span::styled(format!("{} ", e.at), Style::default().fg(Theme::DIM)),
                Span::styled(
                    e.title.clone(),
                    Style::default().fg(if e.ok() { Theme::TEXT } else { Theme::ERR }),
                ),
                Span::styled(
                    format!("  {} · {}", e.status_text(), util::human_dur(e.dur)),
                    Style::default().fg(Theme::DIM),
                ),
            ];
            if !e.ok()
                && let Some(first) = e.stderr_tail.first()
            {
                spans.push(Span::styled(
                    format!("   ↳ {}", util::truncate_display(first, 60)),
                    Style::default().fg(Theme::ERR),
                ));
            }
            let line = Line::from(spans);
            if selected {
                Line::from(
                    line.spans
                        .into_iter()
                        .map(|mut s| {
                            s.style = s.style.patch(Theme::selected());
                            s
                        })
                        .collect::<Vec<_>>(),
                )
            } else {
                pad_line(line, inner_w)
            }
        })
        .collect();
    f.render_widget(Paragraph::new(Text::from(lines)).block(block), area);
}

fn pad_line(line: Line<'static>, width: usize) -> Line<'static> {
    let used: usize = line.spans.iter().map(|s| util::width_of(&s.content)).sum();
    if used < width {
        let mut spans = line.spans;
        spans.push(Span::raw(" ".repeat(width - used)));
        Line::from(spans)
    } else {
        line
    }
}

// ---------------- 提示条 ----------------

fn draw_hints(f: &mut Frame, app: &App, area: Rect) {
    let width = area.width.saturating_sub(1) as usize;
    let mut hints = keymap::hints(app.ctx(), width);
    if hints.is_empty() {
        hints = keymap::hints(Ctx::Global, width);
    }
    let text = format!(" {}", hints.join("  "));
    f.render_widget(
        Paragraph::new(Line::from(Span::styled(
            util::truncate_display(&text, area.width as usize),
            Theme::hint(),
        ))),
        area,
    );
}

// ---------------- 弹窗 ----------------

fn centered(area: Rect, w: u16, h: u16) -> Rect {
    let w = w.min(area.width);
    let h = h.min(area.height);
    Rect {
        x: area.x + (area.width.saturating_sub(w)) / 2,
        y: area.y + (area.height.saturating_sub(h)) / 2,
        width: w,
        height: h,
    }
}

fn popup(title: &str, color: Color) -> Block<'static> {
    Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(color))
        .title(Span::styled(
            format!(" {title} "),
            Style::default().fg(color).add_modifier(Modifier::BOLD),
        ))
}

fn draw_help(f: &mut Frame, app: &App, area: Rect, scroll: usize) {
    let rect = centered(
        area,
        (area.width.saturating_sub(6)).min(96),
        area.height.saturating_sub(4),
    );
    f.render_widget(Clear, rect);
    let mut lines: Vec<Line> = Vec::new();
    lines.push(Line::from(vec![
        Span::styled("当前上下文 ", Theme::label()),
        Span::styled(
            app.ctx().title().to_string(),
            Style::default().fg(Theme::ACCENT),
        ),
        Span::styled("   j/k 滚动 · Esc 关闭", Theme::hint()),
    ]));
    lines.push(Line::from(""));
    for (ctx, rows) in keymap::help_rows() {
        lines.push(Line::from(Span::styled(
            format!("── {} ──", ctx.title()),
            Style::default()
                .fg(Theme::ACCENT)
                .add_modifier(Modifier::BOLD),
        )));
        for (keys, desc) in rows {
            lines.push(Line::from(vec![
                Span::styled(format!("  {keys:<22}"), Style::default().fg(Theme::WARN)),
                Span::styled(desc, Style::default().fg(Theme::TEXT)),
            ]));
        }
        lines.push(Line::from(""));
    }
    lines.push(Line::from(Span::styled(
        format!("── 自定义命令（{}） ──", app.cfg.custom_commands.len()),
        Style::default()
            .fg(Theme::ACCENT)
            .add_modifier(Modifier::BOLD),
    )));
    if app.cfg.custom_commands.is_empty() {
        lines.push(Line::from(Span::styled(
            "  没有配置 custom_commands".to_string(),
            Theme::hint(),
        )));
    }
    for c in &app.cfg.custom_commands {
        lines.push(Line::from(vec![
            Span::styled(format!("  {:<22}", c.key), Style::default().fg(Theme::WARN)),
            Span::styled(
                format!("{}  →  {}", c.description, c.command),
                Style::default().fg(Theme::TEXT),
            ),
        ]));
    }
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled("── 环境 ──", Theme::label())));
    lines.push(Line::from(Span::styled(
        format!("  {}", app.tools.summary()),
        Style::default().fg(Theme::TEXT),
    )));
    lines.push(Line::from(Span::styled(
        format!(
            "  配置：{}",
            app.source
                .path()
                .map(short_path)
                .unwrap_or_else(|| "（内置默认值）".into())
        ),
        Style::default().fg(Theme::TEXT),
    )));
    if lines.len() > rect.height as usize {
        lines.push(Line::from(Span::styled(
            format!("  行 {scroll}/{}", lines.len().saturating_sub(1)),
            Theme::hint(),
        )));
    }
    f.render_widget(
        Paragraph::new(Text::from(lines))
            .block(popup("键位帮助 · lazysop", Theme::ACCENT))
            .scroll((scroll.min(u16::MAX as usize) as u16, 0)),
        rect,
    );
}

fn draw_confirm(f: &mut Frame, app: &App, area: Rect) {
    let Mode::Confirm { prompt, detail, .. } = &app.mode else {
        return;
    };
    let h = (detail.len() as u16 + 7).max(9);
    let rect = centered(area, (area.width.saturating_sub(10)).min(90), h);
    f.render_widget(Clear, rect);
    let mut lines: Vec<Line> = vec![
        Line::from(Span::styled(
            prompt.clone(),
            Style::default()
                .fg(Theme::WARN)
                .add_modifier(Modifier::BOLD),
        )),
        Line::from(""),
    ];
    for d in detail {
        for wrapped in util::wrap(d, rect.width.saturating_sub(5) as usize) {
            lines.push(Line::from(Span::styled(
                format!(" {wrapped}"),
                Style::default().fg(Theme::TEXT),
            )));
        }
    }
    lines.push(Line::from(""));
    lines.push(Line::from(vec![
        Span::styled(
            "  y",
            Style::default().fg(Theme::OK).add_modifier(Modifier::BOLD),
        ),
        Span::styled(" 确认", Theme::label()),
        Span::styled(
            "     n",
            Style::default().fg(Theme::ERR).add_modifier(Modifier::BOLD),
        ),
        Span::styled(" 取消", Theme::label()),
        Span::styled("     Esc", Theme::hint()),
    ]));
    f.render_widget(
        Paragraph::new(Text::from(lines))
            .block(popup("确认", Theme::WARN))
            .wrap(Wrap { trim: false }),
        rect,
    );
}

fn draw_menu(f: &mut Frame, app: &App, area: Rect) {
    let Mode::Menu { title, items, sel } = &app.mode else {
        return;
    };
    let h = (items.len() as u16 + 4).max(6);
    let rect = centered(area, (area.width.saturating_sub(10)).min(80), h);
    f.render_widget(Clear, rect);
    let inner = rect.width.saturating_sub(2) as usize;
    let mut lines = vec![Line::from("")];
    for (i, (label, _)) in items.iter().enumerate() {
        let text = format!(" {} {label}", i + 1);
        let style = if i == *sel {
            Theme::selected()
        } else {
            Style::default().fg(Theme::TEXT)
        };
        lines.push(Line::from(Span::styled(pad(&text, inner), style)));
    }
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        " j/k 选择 · Enter 执行 · Esc 取消",
        Theme::hint(),
    )));
    f.render_widget(
        Paragraph::new(Text::from(lines)).block(popup(title, Theme::ACCENT)),
        rect,
    );
}

fn draw_input(f: &mut Frame, app: &App, area: Rect) {
    let Mode::Input {
        prompt,
        help,
        value,
        echo,
        kind,
    } = &app.mode
    else {
        return;
    };
    let words = value.split_whitespace().count();
    let counter = match kind {
        InputKind::Mnemonic => Some(format!(" {words}/24 词")),
        InputKind::NewKeyName | InputKind::Recipient | InputKind::Search => {
            Some(format!(" {} 字符", util::width_of(value)))
        }
        _ => None,
    };
    let rect = centered(area, (area.width.saturating_sub(8)).min(90), 9);
    f.render_widget(Clear, rect);

    let shown: String = if *echo {
        value.clone()
    } else {
        "*".repeat(value.chars().count())
    };
    let max = rect.width.saturating_sub(7) as usize;
    let shown = if util::width_of(&shown) > max {
        let cut: String = shown
            .chars()
            .rev()
            .take(max.saturating_sub(1))
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        format!("…{cut}")
    } else {
        shown
    };

    let mut lines = vec![
        Line::from(vec![
            Span::styled(
                prompt.clone(),
                Style::default()
                    .fg(Theme::ACCENT)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(counter.unwrap_or_default(), Theme::hint()),
        ]),
        Line::from(""),
        Line::from(vec![
            Span::styled("› ", Style::default().fg(Theme::DIM)),
            Span::styled(shown, Style::default().fg(Theme::STRONG)),
            Span::styled("▏", Style::default().fg(Theme::ACCENT)),
        ]),
        Line::from(""),
    ];
    for wrapped in util::wrap(help, rect.width.saturating_sub(5) as usize) {
        lines.push(Line::from(Span::styled(
            format!(" {wrapped}"),
            Theme::hint(),
        )));
    }
    lines.push(Line::from(Span::styled(
        "  Enter 确认 · Esc 取消 · Ctrl-U 清空",
        Theme::hint(),
    )));
    f.render_widget(
        Paragraph::new(Text::from(lines)).block(popup("输入", Theme::ACCENT)),
        rect,
    );
}

fn draw_message(f: &mut Frame, app: &App, area: Rect) {
    let Mode::Message {
        title,
        body,
        scroll,
        bad,
    } = &app.mode
    else {
        return;
    };
    let rect = centered(
        area,
        (area.width.saturating_sub(6)).min(100),
        (area.height.saturating_sub(6)).max(10),
    );
    f.render_widget(Clear, rect);
    let mut lines: Vec<Line> = body
        .iter()
        .flat_map(|l| util::wrap(l, rect.width.saturating_sub(4) as usize))
        .map(Line::from)
        .collect();
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        " j/k 滚动 · y 复制 · Esc 关闭",
        Theme::hint(),
    )));
    f.render_widget(
        Paragraph::new(Text::from(lines))
            .block(popup(title, if *bad { Theme::ERR } else { Theme::OK }))
            .scroll(((*scroll).min(u16::MAX as usize) as u16, 0)),
        rect,
    );
}

// ---------------- 路径缩写 ----------------

/// `/home/dudujerry/x` → `~/x`（状态区窄，能省 4 列）
pub fn short_path(p: &std::path::Path) -> String {
    let s = p.display().to_string();
    if let Some(home) = std::env::var_os("HOME") {
        let home = home.to_string_lossy().to_string();
        if let Some(rest) = s.strip_prefix(&home) {
            return format!("~{rest}");
        }
    }
    s
}
