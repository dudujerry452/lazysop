//! lazysop —— lazygit 的皮，sops 的芯。
//!
//! 目前只有骨架：验证终端后端（crossterm + ratatui）与开发环境可用。
//! M1（只读面板）见 REQUIREMENTS.md §12。

use std::io::{self, Write};

use anyhow::Result;
use crossterm::{
    event::{self, Event, KeyCode, KeyEventKind, KeyModifiers},
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use ratatui::{
    Terminal,
    backend::CrosstermBackend,
    layout::{Alignment, Constraint, Layout},
    style::{Color, Style, Stylize},
    text::Line,
    widgets::{Block, Borders, Paragraph},
};

fn main() -> Result<()> {
    // INV-7：不允许核心转储把明文带出内存。
    disable_core_dumps();

    let mut terminal = init_terminal()?;
    let result = run(&mut terminal);
    restore_terminal(&mut terminal)?;
    result
}

fn run(terminal: &mut Terminal<CrosstermBackend<io::Stdout>>) -> Result<()> {
    loop {
        terminal.draw(ui)?;
        if let Event::Key(key) = event::read()? {
            if key.kind != KeyEventKind::Press {
                continue;
            }
            match key.code {
                KeyCode::Char('q') | KeyCode::Esc => return Ok(()),
                KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    return Ok(());
                }
                _ => {}
            }
        }
    }
}

fn ui(frame: &mut ratatui::Frame) {
    let rows = Layout::vertical([
        Constraint::Length(3),
        Constraint::Min(0),
        Constraint::Length(1),
    ])
    .split(frame.area());

    frame.render_widget(header(), rows[0]);
    frame.render_widget(body(), rows[1]);
    frame.render_widget(
        Paragraph::new("q 退出").style(Style::new().fg(Color::DarkGray)),
        rows[2],
    );
}

fn header() -> Paragraph<'static> {
    Paragraph::new(Line::from(vec![
        "lazysop ".bold().fg(Color::Cyan),
        env!("CARGO_PKG_VERSION").fg(Color::DarkGray),
    ]))
    .block(Block::default().borders(Borders::ALL).title(" 状态区 "))
    .alignment(Alignment::Left)
}

fn body() -> Paragraph<'static> {
    Paragraph::new(vec![
        Line::from("lazygit 的皮，sops 的芯。".fg(Color::White)),
        Line::from(""),
        Line::from("骨架已就位：crossterm + ratatui 渲染正常。".fg(Color::Gray)),
        Line::from("下一步 M1：三态判定 + Secrets 面板 + 命令日志。".fg(Color::Gray)),
        Line::from(""),
        Line::from("REQUIREMENTS.md 是唯一权威文档。".fg(Color::DarkGray)),
    ])
    .block(Block::default().borders(Borders::ALL).title(" 主面板 "))
}

fn init_terminal() -> Result<Terminal<CrosstermBackend<io::Stdout>>> {
    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen)?;
    Ok(Terminal::new(CrosstermBackend::new(stdout))?)
}

fn restore_terminal(terminal: &mut Terminal<CrosstermBackend<io::Stdout>>) -> Result<()> {
    disable_raw_mode()?;
    execute!(terminal.backend_mut(), LeaveAlternateScreen)?;
    terminal.show_cursor()?;
    // INV-4：退出后清屏，避免明文残留在终端回滚缓冲里。
    let mut out = io::stdout();
    let _ = write!(out, "\x1b[2J\x1b[3J\x1b[H");
    let _ = out.flush();
    Ok(())
}

/// INV-7：尽力取消 core dump（失败不致命，只是少一道防线）。
fn disable_core_dumps() {
    // SAFETY: setrlimit 只读写我们传入的合法指针。
    unsafe {
        let limit = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        let _ = libc::setrlimit(libc::RLIMIT_CORE, &limit);
    }
}
