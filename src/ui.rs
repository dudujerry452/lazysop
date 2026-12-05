//! 渲染层（Presentation）：只读 App，不改状态（除了把视口高度回写给 App，用于翻页）。

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Wrap};

use crate::app::{App, Filter, Focus, Mode, ScreenMode};
use crate::keymap::{self, Ctx};
use crate::model::{AuditKind, Panel};
use crate::util;

pub fn draw(f: &mut Frame, app: &mut App) {
    let area = f.area();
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
        ScreenMode::Full => 22u16.min(area.width / 3),
        _ => 34u16.min(area.width.saturating_sub(24)),
    };
    let cols = Layout::horizontal([Constraint::Length(list_w), Constraint::Min(10)]).split(rows[1]);

    app.list_height = cols[0].height.saturating_sub(2) as usize;
    app.main_height = cols[1].height.saturating_sub(2) as usize;
    app.log_height = rows[2].height.saturating_sub(2) as usize;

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

fn draw_status(f: &mut Frame, app: &App, area: Rect) {
    let s = app.summary();
    let file = app.cfg.file_path();
    let wd = app.cfg.workdir();

    let ident = if app.probes.is_empty() {
        "identity: （未探测）".to_string()
    } else {
        let parts: Vec<String> = app
            .probes
            .iter()
            .map(|p| format!("{} {}", p.name, if p.ok { "✓" } else { "✗" }))
            .collect();
        format!("identity: {}", parts.join("  "))
    };

    let line1 = Line::from(vec![
        Span::styled("file: ", Style::default().fg(Color::DarkGray)),
        Span::styled(file.display().to_string(), Style::default().fg(Color::Cyan)),
        Span::raw("   "),
        Span::styled("workdir: ", Style::default().fg(Color::DarkGray)),
        Span::styled(wd.display().to_string(), Style::default().fg(Color::Cyan)),
    ]);

    let mut line2 = vec![
        Span::styled(
            ident,
            Style::default().fg(if app.identity.is_some() {
                Color::Green
            } else {
                Color::Red
            }),
        ),
        Span::raw("   "),
        Span::styled("激活: ", Style::default().fg(Color::DarkGray)),
        Span::styled(s.fresh.to_string(), Style::default().fg(Color::Green)),
        Span::styled("● ", Style::default().fg(Color::Green)),
        Span::styled(s.stale.to_string(), Style::default().fg(Color::Yellow)),
        Span::styled("◐ ", Style::default().fg(Color::Yellow)),
        Span::styled(s.missing.to_string(), Style::default().fg(Color::DarkGray)),
        Span::styled("○", Style::default().fg(Color::DarkGray)),
    ];
    if s.unknown > 0 {
        line2.push(Span::styled(
            format!(" {}?", s.unknown),
            Style::default().fg(Color::Magenta),
        ));
    }
    if s.undeclared > 0 {
        line2.push(Span::styled(
            format!("   !{} 未声明", s.undeclared),
            Style::default().fg(Color::Red),
        ));
    }
    if app.audit.failures() > 0 {
        line2.push(Span::styled(
            format!("   audit ✗{}", app.audit.failures()),
            Style::default().fg(Color::Red),
        ));
    }
    if app.screen != ScreenMode::Normal {
        line2.push(Span::styled(
            format!("   [{}]", app.screen.label()),
            Style::default().fg(Color::DarkGray),
        ));
    }

    let mut line3 = vec![
        Span::styled("git: ", Style::default().fg(Color::DarkGray)),
        Span::styled(
            if app.tools.git {
                if app.git_dirty { "dirty" } else { "clean" }
            } else {
                "n/a"
            },
            Style::default().fg(if app.git_dirty {
                Color::Yellow
            } else {
                Color::DarkGray
            }),
        ),
    ];
    if let Some((t, ok)) = &app.last_activate {
        line3.push(Span::styled(
            "   last activate: ",
            Style::default().fg(Color::DarkGray),
        ));
        line3.push(Span::styled(
            format!("{t} ({})", if *ok { "ok" } else { "fail" }),
            Style::default().fg(if *ok { Color::Green } else { Color::Red }),
        ));
    }
    let missing = app.tools.missing();
    if !missing.is_empty() {
        line3.push(Span::styled(
            format!("   缺外部命令: {}", missing.join(" ")),
            Style::default().fg(Color::Red),
        ));
    }
    if !app.status.is_empty() {
        line3.push(Span::raw("   "));
        line3.push(Span::styled(
            app.status.clone(),
            Style::default().fg(if app.status_bad {
                Color::Red
            } else {
                Color::Gray
            }),
        ));
    }

    f.render_widget(
        Paragraph::new(vec![line1, Line::from(line2), Line::from(line3)]),
        area,
    );
}

fn draw_list(f: &mut Frame, app: &App, area: Rect) {
    let title = list_title(app);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(if app.focus == Focus::List {
            Style::default().fg(Color::Cyan)
        } else {
            Style::default().fg(Color::DarkGray)
        })
        .title(Span::styled(title, Style::default().fg(Color::Cyan)));

    let lines = list_lines(app, area.width.saturating_sub(2) as usize);
    let inner_h = area.height.saturating_sub(2) as usize;
    let offset = window_offset(lines.len(), app.sel[app.panel.index()], inner_h);
    let text: Vec<Line> = lines.into_iter().skip(offset).take(inner_h).collect();
    f.render_widget(Paragraph::new(Text::from(text)).block(block), area);
}

fn list_title(app: &App) -> String {
    let n = app.panel.index() + 1;
    let extra = match app.panel {
        Panel::Secrets => {
            let vis = app.visible_keys().len();
            let all = app.keys.len();
            let mut s = if vis == all {
                format!(" {all}")
            } else {
                format!(" {vis}/{all}")
            };
            if app.filter != Filter::All {
                s.push_str(&format!(" [{}]", app.filter.label()));
            }
            if let Some(q) = &app.search {
                s.push_str(&format!(" [/{}]", q));
            }
            if !app.marks.is_empty() {
                s.push_str(&format!(" *{}", app.marks.len()));
            }
            s
        }
        Panel::Recipients => format!(" {}", app.recipients.len()),
        Panel::History => format!(" {}", app.history.len()),
        Panel::Audit => format!(
            " {}{}",
            app.audit.items.len(),
            if app.audit.failures() > 0 {
                format!(" ✗{}", app.audit.failures())
            } else {
                String::new()
            }
        ),
        Panel::Recovery => " 向导".to_string(),
    };
    format!("{n} {}{}", app.panel.title(), extra)
}

fn list_lines(app: &App, width: usize) -> Vec<Line<'static>> {
    let sel = app.sel[app.panel.index()];
    let mut out: Vec<Line<'static>> = Vec::new();
    match app.panel {
        Panel::Secrets => {
            for (pos, idx) in app.visible_keys().iter().enumerate() {
                let k = &app.keys[*idx];
                let marked = app.marks.contains(&k.name);
                let style = row_style(pos == sel, marked);
                out.push(Line::from(vec![
                    Span::styled(
                        format!("{} ", k.state.symbol()),
                        Style::default().fg(k.state.color()),
                    ),
                    Span::styled(
                        util::truncate_display(&k.name, width.saturating_sub(4)),
                        style,
                    ),
                    Span::styled(k.flag().to_string(), Style::default().fg(Color::Red)),
                ]));
            }
        }
        Panel::Recipients => {
            for (pos, r) in app.recipients.iter().enumerate() {
                let style = row_style(pos == sel, false);
                out.push(Line::from(vec![
                    Span::styled(
                        format!("{} ", r.marker()),
                        Style::default().fg(match r.source() {
                            "两边都有" => Color::Green,
                            "仅头部" => Color::Yellow,
                            "仅配置" => Color::DarkGray,
                            _ => Color::Gray,
                        }),
                    ),
                    Span::styled(
                        util::truncate_display(&r.display(), width.saturating_sub(3)),
                        style,
                    ),
                ]));
            }
        }
        Panel::History => {
            for (pos, c) in app.history.iter().enumerate() {
                let style = row_style(pos == sel, false);
                let short = if c.sha.len() > 8 { &c.sha[..8] } else { &c.sha };
                out.push(Line::from(vec![
                    Span::styled(format!("{short} "), Style::default().fg(Color::Cyan)),
                    Span::styled(
                        util::truncate_display(&c.subject, width.saturating_sub(10)),
                        style,
                    ),
                ]));
            }
        }
        Panel::Audit => {
            for (pos, item) in app.audit.visible(app.audit_only_fail).iter().enumerate() {
                let style = row_style(pos == sel, false);
                let (sym, color) = match item.kind {
                    AuditKind::Ok => ("✓", Color::Green),
                    AuditKind::Fail => ("✗", Color::Red),
                    AuditKind::Info => ("-", Color::Gray),
                };
                let text = item.text.trim_start_matches(['✓', '✗', '-']).trim_start();
                out.push(Line::from(vec![
                    Span::styled(format!("{sym} "), Style::default().fg(color)),
                    Span::styled(util::truncate_display(text, width.saturating_sub(3)), style),
                ]));
            }
        }
        Panel::Recovery => {
            let steps = [
                ("1", "按 i 输入 24 词"),
                ("2", "自动校验和（BIP39）"),
                ("3", "<enter> 试解 + 比对本机身份"),
                ("4", "w 写成本机身份文件"),
                ("E", "导出当前身份为 24 词"),
            ];
            for (k, d) in steps {
                out.push(Line::from(vec![
                    Span::styled(format!("{k:>2} "), Style::default().fg(Color::Cyan)),
                    Span::styled(d.to_string(), Style::default().fg(Color::Gray)),
                ]));
            }
        }
    }
    out
}

fn row_style(selected: bool, marked: bool) -> Style {
    let mut s = Style::default();
    if marked {
        s = s.fg(Color::Cyan);
    }
    if selected {
        s = s.add_modifier(Modifier::REVERSED);
    }
    s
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

fn draw_main(f: &mut Frame, app: &App, area: Rect) {
    let title = match app.focus {
        Focus::Main => format!(" 主面板 · {} ", app.panel.title()),
        _ => format!(" 主面板 · {} ", app.panel.title()),
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(if app.focus == Focus::Main {
            Style::default().fg(Color::Cyan)
        } else {
            Style::default().fg(Color::DarkGray)
        })
        .title(Span::styled(title, Style::default().fg(Color::Cyan)));

    let mut p = Paragraph::new(Text::from(app.main.lines.clone()))
        .block(block)
        .wrap(Wrap { trim: false });
    if app.main.scroll > 0 {
        p = p.scroll((app.main.scroll as u16, 0));
    }
    f.render_widget(p, area);
}

fn draw_log(f: &mut Frame, app: &App, area: Rect) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(if app.focus == Focus::Log {
            Style::default().fg(Color::Cyan)
        } else {
            Style::default().fg(Color::DarkGray)
        })
        .title(Span::styled(
            format!(" 命令日志 {} (@ 隐藏) ", app.log.entries.len()),
            Style::default().fg(Color::Cyan),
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
            let mut style = Style::default().fg(if e.ok() { Color::Gray } else { Color::Red });
            if i == app.log.selected && app.focus == Focus::Log {
                style = style.add_modifier(Modifier::REVERSED);
            }
            Line::from(Span::styled(e.headline(), style))
        })
        .collect();
    f.render_widget(Paragraph::new(Text::from(lines)).block(block), area);
}

fn draw_hints(f: &mut Frame, app: &App, area: Rect) {
    let ctx = app.ctx();
    let mut hints = keymap::hints(ctx, area.width.saturating_sub(2) as usize);
    if hints.is_empty() {
        hints = keymap::hints(Ctx::Global, area.width as usize);
    }
    f.render_widget(
        Paragraph::new(Line::from(format!(" {}", hints.join("  "))))
            .style(Style::default().fg(Color::DarkGray)),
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

pub fn popup_block(title: &str, color: Color) -> Block<'static> {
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
    lines.push(Line::from(Span::styled(
        format!("当前上下文：{} · j/k 滚动 · Esc 关闭", app.ctx().title()),
        Style::default().fg(Color::DarkGray),
    )));
    lines.push(Line::from(""));
    for (ctx, rows) in keymap::help_rows() {
        lines.push(Line::from(Span::styled(
            format!("── {} ──", ctx.title()),
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        )));
        for (keys, desc) in rows {
            lines.push(Line::from(vec![
                Span::styled(format!("  {keys:<22}"), Style::default().fg(Color::Yellow)),
                Span::styled(desc, Style::default().fg(Color::Gray)),
            ]));
        }
        lines.push(Line::from(""));
    }
    lines.push(Line::from(Span::styled(
        format!("── 自定义命令（{}） ──", app.cfg.custom_commands.len()),
        Style::default()
            .fg(Color::Cyan)
            .add_modifier(Modifier::BOLD),
    )));
    if app.cfg.custom_commands.is_empty() {
        lines.push(Line::from(Span::styled(
            "  没有配置 custom_commands".to_string(),
            Style::default().fg(Color::DarkGray),
        )));
    }
    for c in &app.cfg.custom_commands {
        lines.push(Line::from(vec![
            Span::styled(
                format!("  {:<22}", c.key),
                Style::default().fg(Color::Yellow),
            ),
            Span::styled(
                format!("{}  →  {}", c.description, c.command),
                Style::default().fg(Color::Gray),
            ),
        ]));
    }
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        format!("── 环境 ──\n  {}", app.tools.summary()),
        Style::default().fg(Color::Gray),
    )));
    lines.push(Line::from(Span::styled(
        format!(
            "打码表：{} 个敏感串（命令日志里的值一律 ***）",
            app.masker.len()
        ),
        Style::default().fg(Color::Gray),
    )));
    lines.push(Line::from(Span::styled(
        format!(
            "行 {scroll}/{}　（帮助由 keymap.rs 里的键位表自动生成，不手写第二份）",
            lines.len().saturating_sub(1)
        ),
        Style::default().fg(Color::DarkGray),
    )));
    f.render_widget(
        Paragraph::new(Text::from(lines))
            .block(popup_block("键位帮助", Color::Cyan))
            .scroll((scroll as u16, 0)),
        rect,
    );
}

fn draw_confirm(f: &mut Frame, app: &App, area: Rect) {
    let Mode::Confirm { prompt, detail, .. } = &app.mode else {
        return;
    };
    let h = (detail.len() as u16 + 6).max(8);
    let rect = centered(area, (area.width.saturating_sub(10)).min(90), h);
    f.render_widget(Clear, rect);
    let mut lines: Vec<Line> = vec![
        Line::from(Span::styled(
            prompt.clone(),
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        )),
        Line::from(""),
    ];
    for d in detail {
        for wrapped in util::wrap(d, rect.width.saturating_sub(4) as usize) {
            lines.push(Line::from(Span::styled(
                wrapped,
                Style::default().fg(Color::Gray),
            )));
        }
    }
    lines.push(Line::from(""));
    lines.push(Line::from(vec![
        Span::styled("y / Enter", Style::default().fg(Color::Green)),
        Span::styled(" 确认    ", Style::default().fg(Color::DarkGray)),
        Span::styled("n / Esc", Style::default().fg(Color::Red)),
        Span::styled(" 取消", Style::default().fg(Color::DarkGray)),
    ]));
    f.render_widget(
        Paragraph::new(Text::from(lines))
            .block(popup_block("确认", Color::Yellow))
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
    let mut lines = vec![Line::from("")];
    for (i, (label, _)) in items.iter().enumerate() {
        let style = if i == *sel {
            Style::default().fg(Color::Black).bg(Color::Cyan)
        } else {
            Style::default().fg(Color::Gray)
        };
        lines.push(Line::from(Span::styled(
            format!(" {} {label}", i + 1),
            style,
        )));
    }
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        " j/k 选择 · Enter 执行 · Esc 取消",
        Style::default().fg(Color::DarkGray),
    )));
    f.render_widget(
        Paragraph::new(Text::from(lines)).block(popup_block(title, Color::Cyan)),
        rect,
    );
}

fn draw_input(f: &mut Frame, app: &App, area: Rect) {
    let Mode::Input {
        prompt,
        help,
        value,
        echo,
        ..
    } = &app.mode
    else {
        return;
    };
    let rect = centered(area, (area.width.saturating_sub(8)).min(90), 8);
    f.render_widget(Clear, rect);
    let shown: String = if *echo {
        value.clone()
    } else {
        "*".repeat(value.chars().count())
    };
    let max = rect.width.saturating_sub(6) as usize;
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
        Line::from(Span::styled(
            prompt.clone(),
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        )),
        Line::from(""),
        Line::from(vec![
            Span::styled("> ", Style::default().fg(Color::DarkGray)),
            Span::styled(shown, Style::default().fg(Color::White)),
            Span::styled("▏", Style::default().fg(Color::Cyan)),
        ]),
        Line::from(""),
    ];
    for wrapped in util::wrap(help, rect.width.saturating_sub(4) as usize) {
        lines.push(Line::from(Span::styled(
            wrapped,
            Style::default().fg(Color::DarkGray),
        )));
    }
    f.render_widget(
        Paragraph::new(Text::from(lines)).block(popup_block("输入", Color::Cyan)),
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
        Style::default().fg(Color::DarkGray),
    )));
    f.render_widget(
        Paragraph::new(Text::from(lines))
            .block(popup_block(
                title,
                if *bad { Color::Red } else { Color::Green },
            ))
            .scroll((*scroll as u16, 0)),
        rect,
    );
}
