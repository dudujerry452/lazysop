//! lazysop —— lazygit 的皮，sops 的芯。
//!
//! 面板结构 / 键位 / 弹窗 / 命令日志一比一复刻 lazygit，
//! 面板背后的服务层从 git 换成 sops + age（需求书 §13）。

mod app;
mod audit;
mod bip39;
mod cipher;
mod clip;
mod cmdlog;
mod config;
mod gitx;
mod ident;
mod keymap;
mod mask;
mod model;
mod proc;
mod shm;
mod sops;
mod state;
mod ui;
mod util;

use std::io::{self, Write};
use std::path::PathBuf;
use std::time::Duration;

use anyhow::Result;
use crossterm::{
    event::{self, Event, KeyEventKind},
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use ratatui::{Terminal, backend::CrosstermBackend};

use crate::app::{App, ShellOp};
use crate::proc::Out;

const HELP: &str = "\
lazysop —— lazygit 的皮，sops 的芯

用法：
  lazysop [--config <path>]

选项：
  -c, --config <path>   指定配置文件（默认 $XDG_CONFIG_HOME/lazysop/config.toml）
  -h, --help            看这段帮助
  -V, --version         版本

配置由外部（Nix 侧）生成，TUI 只读（需求书 C2）。
按 ? 在 TUI 里看键位。";

fn main() -> Result<()> {
    // INV-7：先关 core dump，再干别的
    disable_core_dumps();

    let mut cfg: Option<PathBuf> = None;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--config" | "-c" => cfg = args.next().map(PathBuf::from),
            "--help" | "-h" => {
                println!("{HELP}");
                return Ok(());
            }
            "--version" | "-V" => {
                println!("lazysop {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            other => {
                eprintln!("未知参数：{other}\n\n{HELP}");
                std::process::exit(2);
            }
        }
    }

    let mut app = App::boot(cfg);
    install_panic_hook();
    let mut terminal = init_terminal()?;
    let result = run(&mut terminal, &mut app);

    // 收尾（INV-4 / INV-5 / INV-6）：清屏、清剪贴板、销毁 /dev/shm 里我们自己建的东西
    let _ = restore_terminal(&mut terminal);
    clip::clear();
    shm::cleanup(&app.cfg.recovery_workdir());
    result
}

fn run(terminal: &mut Terminal<CrosstermBackend<io::Stdout>>, app: &mut App) -> Result<()> {
    loop {
        terminal.draw(|f| ui::draw(f, app))?;

        if event::poll(Duration::from_millis(120))? {
            match event::read()? {
                Event::Key(k) if k.kind == KeyEventKind::Press => app.handle_key(k),
                _ => {}
            }
        }
        app.poll_background();

        if let Some(op) = app.take_shell_op() {
            let (out, tail) = detached(terminal, &op)?;
            app.after_detached(&op, out, tail);
        }

        if app.quit {
            return Ok(());
        }
    }
}

/// 挂起 TUI、交给子进程用终端（激活 / 外部编辑器 / ctrl-z）
fn detached(
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    op: &ShellOp,
) -> Result<(Option<Out>, Vec<String>)> {
    restore_terminal(terminal)?;
    println!("\x1b[2J\x1b[3J\x1b[H");
    let _ = io::stdout().flush();

    let result = match op {
        ShellOp::Suspend => {
            // SAFETY: raise 只是给本进程发信号
            unsafe {
                libc::raise(libc::SIGTSTP);
            }
            (None, Vec::new())
        }
        ShellOp::OpenEditor(path) => {
            let editor = std::env::var("EDITOR").unwrap_or_else(|_| "vi".into());
            let cmd = format!("{editor} '{}'", path.display());
            let out = proc::Cmd::shell(&cmd).run_interactive()?;
            (Some(out), Vec::new())
        }
        ShellOp::Activate(command) => {
            println!("$ {command}\r");
            let (out, tail) = proc::run_streaming_stream(&proc::Cmd::shell(command), 200)?;
            println!("\r\n[{}] 按回车回到 lazysop…", out.summary());
            let _ = io::stdout().flush();
            let mut buf = String::new();
            let _ = io::stdin().read_line(&mut buf);
            (Some(out), tail)
        }
    };

    *terminal = init_terminal()?;
    Ok(result)
}

fn init_terminal() -> Result<Terminal<CrosstermBackend<io::Stdout>>> {
    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen)?;
    let mut t = Terminal::new(CrosstermBackend::new(stdout))?;
    t.hide_cursor()?;
    Ok(t)
}

fn restore_terminal(terminal: &mut Terminal<CrosstermBackend<io::Stdout>>) -> Result<()> {
    disable_raw_mode()?;
    execute!(terminal.backend_mut(), LeaveAlternateScreen)?;
    terminal.show_cursor()?;
    Ok(())
}

/// INV-4：panic 也要把终端还原并清屏，别把明文留在屏幕上
fn install_panic_hook() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = disable_raw_mode();
        let mut out = io::stdout();
        let _ = execute!(out, LeaveAlternateScreen);
        let _ = write!(out, "\x1b[2J\x1b[3J\x1b[H");
        let _ = out.flush();
        clip::clear();
        default(info);
    }));
}

/// INV-7：尽力取消 core dump（失败不致命，只是少一道防线）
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
