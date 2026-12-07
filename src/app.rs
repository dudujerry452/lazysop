//! 应用状态与按键派发。
//!
//! 结构照搬 lazygit 的三层（需求书 §13）：`Context`（哪个面板有焦点）+
//! `Controller`（该面板的按键处理）+ `Presentation`（ui.rs 怎么画）。
//! 唯一被换掉的是面板背后的服务层：git → sops。

use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};

use crate::audit::{self, AuditReport};
use crate::bip39;
use crate::cipher::CipherFile;
use crate::clip;
use crate::cmdlog::{CommandLog, Entry};
use crate::config::{self, Config, Source};
use crate::gitx;
use crate::ident::{self, Identity, Probe};
use crate::keymap::{self, Action, Ctx};
use crate::mask::Masker;
use crate::model::{AuditKind, KeyState, Panel, RecipientRow, SecretKey, Summary};
use crate::proc::{Cmd, Out};
use crate::shm;
use crate::sops::{self, OpError, Sops};
use crate::state;
use crate::theme::Theme;
use crate::util;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Focus {
    List,
    Main,
    Log,
}

/// 状态栏第三行右边那句提示的语气
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum StatusKind {
    Info,
    Ok,
    Warn,
    Err,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ScreenMode {
    Normal,
    Half,
    Full,
}

impl ScreenMode {
    fn next(self) -> Self {
        match self {
            ScreenMode::Normal => ScreenMode::Half,
            ScreenMode::Half => ScreenMode::Full,
            ScreenMode::Full => ScreenMode::Normal,
        }
    }
    fn prev(self) -> Self {
        match self {
            ScreenMode::Normal => ScreenMode::Full,
            ScreenMode::Half => ScreenMode::Normal,
            ScreenMode::Full => ScreenMode::Half,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            ScreenMode::Normal => "normal",
            ScreenMode::Half => "half",
            ScreenMode::Full => "full",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Filter {
    All,
    Fresh,
    Stale,
    Missing,
}

impl Filter {
    pub fn label(self) -> &'static str {
        match self {
            Filter::All => "全部",
            Filter::Fresh => "已激活",
            Filter::Stale => "过期",
            Filter::Missing => "未激活",
        }
    }
    fn matches(self, k: &SecretKey) -> bool {
        match self {
            Filter::All => true,
            Filter::Fresh => k.state == KeyState::Fresh,
            Filter::Stale => k.state == KeyState::Stale,
            Filter::Missing => k.state == KeyState::Missing,
        }
    }
}

#[derive(Default)]
pub struct MainView {
    pub lines: Vec<Line<'static>>,
    pub scroll: usize,
    pub reveal: bool,
    pub revealed_key: Option<String>,
}

pub enum Mode {
    Normal,
    Help {
        scroll: usize,
    },
    Confirm {
        prompt: String,
        detail: Vec<String>,
        action: ConfirmAction,
    },
    Menu {
        title: String,
        items: Vec<(String, ConfirmAction)>,
        sel: usize,
    },
    Input {
        prompt: String,
        help: String,
        value: String,
        echo: bool,
        kind: InputKind,
    },
    Message {
        title: String,
        body: Vec<String>,
        scroll: usize,
        bad: bool,
    },
}

#[derive(Clone, Debug)]
pub enum ConfirmAction {
    Activate,
    Rotate,
    UpdateKeys,
    DeleteKey(String),
    DeleteKeys(Vec<String>),
    Quit,
    Reveal(String),
    EditValue(String),
    OpenEditor,
    SetFilter(Filter),
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum InputKind {
    KeyValue(String),
    NewKeyName,
    NewKeyValue(String),
    Shell,
    Search,
    Recipient,
}

/// 需要"挂起 TUI、占用终端"的操作，交给 main.rs 做终端的进出
#[derive(Clone, Debug)]
pub enum ShellOp {
    Suspend,
    OpenEditor(PathBuf),
    Activate(String),
}

#[derive(Debug)]
pub enum Bg {
    Audit {
        report: AuditReport,
        dur: std::time::Duration,
        stderr: String,
    },
    AuditFailed(String),
    Shell {
        title: String,
        argv: Vec<String>,
        out: Out,
        masked_stdout: String,
        masked_stderr: String,
    },
}

#[derive(Debug, Default, Clone)]
pub struct Tools {
    pub sops: bool,
    pub ssh_to_age: bool,
    pub age_keygen: bool,
    pub clipboard: Option<&'static str>,
    pub git: bool,
    pub shred: bool,
}

impl Tools {
    pub fn detect() -> Self {
        Tools {
            sops: crate::proc::which("sops").is_some(),
            ssh_to_age: crate::proc::which("ssh-to-age").is_some(),
            age_keygen: crate::proc::which("age-keygen").is_some(),
            clipboard: clip::available(),
            git: crate::proc::which("git").is_some(),
            shred: crate::proc::which("shred").is_some(),
        }
    }

    /// 帮助弹窗里的一行：探测到的外部命令
    pub fn summary(&self) -> String {
        let mark = |b: bool| if b { "✓" } else { "✗" };
        format!(
            "sops {} · ssh-to-age {} · age-keygen {} · git {} · shred {} · 剪贴板 {}",
            mark(self.sops),
            mark(self.ssh_to_age),
            mark(self.age_keygen),
            mark(self.git),
            mark(self.shred),
            self.clipboard.unwrap_or("无")
        )
    }

    /// FR-01 / §10：缺外部命令只在状态区提示 + 降级，不崩
    pub fn missing(&self) -> Vec<&'static str> {
        let mut v = Vec::new();
        if !self.sops {
            v.push("sops");
        }
        if !self.ssh_to_age {
            v.push("ssh-to-age");
        }
        if !self.git {
            v.push("git");
        }
        v
    }
}

/// 面板 4 里正在输入什么（不弹窗，直接在右侧面板里打字）
/// 面板 4 的左侧列表：两项，各自对应一整块右侧面板（没有快捷键，选中后 Enter 编辑）
pub const RECOVERY_ITEMS: [&str; 2] = ["输入 24 词", "用私钥试解"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditKind {
    /// 24 个助记词
    Words,
    /// 一个私钥文件路径
    File,
}

#[derive(Debug, Default)]
pub struct RecoveryState {
    /// 现在正在输入的东西（None = 没在输入）
    pub edit: Option<(EditKind, String)>,
    /// 输入的 24 词（只在内存；用完就丢，不进日志）
    pub words: Option<String>,
    /// 24 词派生出来的身份（只在内存）
    pub derived: Option<String>,
    /// 从私钥文件里读出来的身份（只在内存）
    pub file_loaded: Option<String>,
    /// 上次试解用的文件路径（只用于显示）
    pub last_file: Option<PathBuf>,
    /// 最近一次试解走的是哪条路（给左侧 ✓ 用）
    pub tested_via: Option<EditKind>,
    /// 按过一次 w，等第二次确认覆盖
    pub pending_write: bool,
    pub error: Option<String>,
    pub test: Option<String>,
    pub same_as_current: Option<bool>,
    /// 导出时写的临时文件路径（屏幕上只显示路径）
    pub export_path: Option<PathBuf>,
    /// 导出的是哪份身份（指纹，用于说清"导出的是面板里这份，不是本机那份"）
    pub export_fp: Option<String>,
    pub wrote_identity: Option<PathBuf>,
}

impl RecoveryState {
    /// 面板 4 现在"手上"的身份：24 词派生的，或者从文件读的
    pub fn loaded(&self) -> Option<&String> {
        self.derived.as_ref().or(self.file_loaded.as_ref())
    }
}

pub struct App {
    pub cfg: Config,
    pub source: Source,
    explicit_cfg: Option<PathBuf>,
    identity_pubkey: Option<String>,
    pub problems: Vec<String>,
    pub tools: Tools,

    pub cipher: Option<CipherFile>,
    pub cipher_err: Option<String>,
    pub identity: Option<Identity>,
    pub probes: Vec<Probe>,
    /// 解密出来的明文：只在内存（C4）
    pub values: BTreeMap<String, String>,
    pub keys: Vec<SecretKey>,
    pub recipients: Vec<RecipientRow>,

    pub audit: AuditReport,
    pub audit_only_fail: bool,
    pub recovery: RecoveryState,

    pub panel: Panel,
    pub focus: Focus,
    pub sel: [usize; 5],
    pub marks: HashSet<String>,
    pub anchor: Option<usize>,
    pub filter: Filter,
    pub search: Option<String>,

    pub main: MainView,
    pub log: CommandLog,
    pub masker: Masker,
    pub mode: Mode,
    pub screen: ScreenMode,

    pub status: String,
    pub status_kind: StatusKind,
    pub last_activate: Option<(String, bool)>,
    /// 正在跑的 shell/git 命令：状态栏画一个转圈，避免“按了没反应”。
    pub busy: Option<(String, std::time::Instant)>,
    pub git_dirty: bool,
    pub quit: bool,
    /// 剪贴板还有多久自动清空（INV-5 的可视化）
    pub clipboard_until: Option<std::time::Instant>,

    pub tx: Sender<Bg>,
    pub rx: Receiver<Bg>,
    shell_op: Option<ShellOp>,

    // 渲染时更新的视口尺寸
    pub list_height: usize,
    pub main_height: usize,
    pub log_height: usize,
    /// 主面板可视宽度（ui 每帧回写，用于画分隔线 / 折行）
    pub main_width: usize,
}

impl App {
    pub fn boot(explicit_cfg: Option<PathBuf>) -> App {
        let (tx, rx) = mpsc::channel();
        let loaded = config::load(explicit_cfg.clone());
        let tools = Tools::detect();
        let mut app = App {
            cfg: loaded.cfg,
            source: loaded.source,
            explicit_cfg: explicit_cfg.clone(),
            identity_pubkey: None,
            problems: loaded.problems,
            tools,
            cipher: None,
            cipher_err: None,
            identity: None,
            probes: Vec::new(),
            values: BTreeMap::new(),
            keys: Vec::new(),
            recipients: Vec::new(),
            audit: AuditReport::default(),
            audit_only_fail: false,
            recovery: RecoveryState::default(),
            panel: Panel::Secrets,
            focus: Focus::List,
            sel: [0; 5],
            marks: HashSet::new(),
            anchor: None,
            filter: Filter::All,
            search: None,
            main: MainView::default(),
            log: CommandLog::default(),
            masker: Masker::new(),
            mode: Mode::Normal,
            screen: ScreenMode::Normal,
            status: String::new(),
            status_kind: StatusKind::Info,
            last_activate: None,
            busy: None,
            git_dirty: false,
            quit: false,
            clipboard_until: None,
            tx,
            rx,
            shell_op: None,
            list_height: 10,
            main_height: 10,
            log_height: 6,
            main_width: 80,
        };
        app.log.visible = app.cfg.ui.show_command_log;
        app.reload_all(true);
        app.spawn_audit();
        app.build_main();
        if !app.problems.is_empty() {
            let body = app.problems.clone();
            app.mode = Mode::Message {
                title: "配置有问题".into(),
                body,
                scroll: 0,
                bad: true,
            };
        }
        app
    }

    // ---------------- 刷新 ----------------

    /// 全量刷新：解析 → 解密（一次）→ 判定 → 收件人 → git
    pub fn reload_all(&mut self, probe_identity: bool) {
        let file = self.cfg.file_path();
        if file.as_os_str().is_empty() {
            self.status_err("没有配置 `sops.file`，什么都读不了".to_string());
            return;
        }
        match CipherFile::load(&file) {
            Ok(c) => {
                self.cipher = Some(c);
                self.cipher_err = None;
            }
            Err(e) => {
                self.cipher = None;
                self.cipher_err = Some(e.to_string());
                self.status_err(e.to_string());
            }
        }

        if probe_identity {
            let mut got: Option<BTreeMap<String, String>> = None;
            let cfg = self.cfg.clone();
            let mut last_err = String::new();
            let started = std::time::Instant::now();
            let result = ident::probe(&cfg, |secret| match sops::decrypt_with(&cfg, secret) {
                Ok(v) => {
                    if got.is_none() {
                        got = Some(v);
                    }
                    Ok(())
                }
                Err(e) => {
                    last_err = e.clone();
                    Err(e)
                }
            });
            let dur = started.elapsed();
            let argv = vec![
                "sops".to_string(),
                "-d".to_string(),
                "--output-type".to_string(),
                "json".to_string(),
                file.to_string_lossy().to_string(),
            ];
            let candidates = self.cfg.sops.identity.len();
            let ok = result.identity.is_some();
            let title = format!(
                "sops -d（{}）",
                result
                    .identity
                    .as_ref()
                    .map(|i| format!("身份 {}", i.name))
                    .unwrap_or_else(|| format!("{candidates} 个身份都不可用"))
            );
            self.log_simple(&title, argv, ok, dur, &last_err);
            self.probes = result.probes;
            self.identity = result.identity;
            self.identity_pubkey = self.identity.as_ref().and_then(|i| i.pubkey());
            if let Some(v) = got {
                self.values = v;
            }
        } else if let Some(id) = self.identity.clone()
            && let Ok(v) = Sops::new(&self.cfg, Some(id)).decrypt_all()
        {
            self.values = v
        }

        // 打码表：所有值 + 身份私钥
        for v in self.values.values() {
            self.masker.add(v);
        }
        if let Some(id) = &self.identity {
            let secret = id.secret().to_string();
            self.masker.add(&secret);
        }

        self.recompute_states();
        self.rebuild_recipients();
        self.refresh_git();
        self.sel[0] = self.sel[0].min(self.visible_keys().len().saturating_sub(1));
        self.status = self.status_line();
        self.status_kind = StatusKind::Info;
        self.build_main();
    }

    fn recompute_states(&mut self) {
        let Some(cipher) = &self.cipher else {
            self.keys.clear();
            return;
        };
        let names = cipher.keys.clone();
        self.keys = state::compute(&self.cfg, &names, Some(&self.values));
        if self.values.is_empty() {
            // 没有身份：values 为空，state::compute 会把存在的判成 UNKNOWN
            self.keys = state::compute(&self.cfg, &names, None);
        }
    }

    fn rebuild_recipients(&mut self) {
        let mut rows: BTreeMap<String, RecipientRow> = BTreeMap::new();
        if let Some(c) = &self.cipher {
            for r in &c.recipients {
                rows.entry(r.clone()).or_insert(RecipientRow {
                    pubkey: r.clone(),
                    alias: None,
                    in_header: true,
                    in_config: false,
                });
            }
        }
        for (alias, pubkey) in &self.cfg.recipients {
            let row = rows.entry(pubkey.clone()).or_insert(RecipientRow {
                pubkey: pubkey.clone(),
                alias: None,
                in_header: false,
                in_config: true,
            });
            row.in_config = true;
            if row.alias.is_none() {
                row.alias = Some(alias.clone());
            }
        }
        let mut v: Vec<RecipientRow> = rows.into_values().collect();
        // 头部里的排前面（保持密文里的顺序感）
        v.sort_by_key(|r| (!r.in_header, r.alias.clone().unwrap_or(r.pubkey.clone())));
        self.recipients = v;
    }

    fn refresh_git(&mut self) {
        self.git_dirty = if self.tools.git {
            gitx::dirty(&self.cfg.workdir(), &self.cfg.file_rel())
        } else {
            false
        };
    }

    pub fn refresh_one(&mut self) {
        let Some(key) = self.selected_key().cloned() else {
            return;
        };
        if (!self.values.is_empty() || self.identity.is_some())
            && let Some(id) = self.identity.clone()
            && let Ok(v) = Sops::new(&self.cfg, Some(id)).decrypt_all()
        {
            for val in v.values() {
                self.masker.add(val);
            }
            self.values = v;
        }
        let one = state::compute(
            &self.cfg,
            std::slice::from_ref(&key.name),
            Some(&self.values),
        );
        if let Some(new) = one.into_iter().next()
            && let Some(slot) = self.keys.iter_mut().find(|k| k.name == key.name)
        {
            *slot = new;
        }
        self.status = self.status_line();
        self.build_main();
    }

    /// audit 是慢命令（要跑外部脚本），放后台线程（不阻塞按键）
    pub fn spawn_audit(&mut self) {
        if self.cfg.audit.command.trim().is_empty() {
            self.audit = AuditReport::default();
            return;
        }
        let cmd = self.cfg.audit.command.clone();
        let wd = self.cfg.workdir();
        let timeout = std::time::Duration::from_secs(self.cfg.audit.timeout.max(1));
        let masker = self.masker.clone();
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let out = Cmd::shell(&cmd).cwd(&wd).timeout(timeout).run();
            match out {
                Ok(o) => {
                    // 审计脚本的约定：0 = 一致，1 = 有发现，2 = 环境/求值错误。
                    // 有发现时照样解析输出——"新加的键还没声明"就是退出码 1。
                    let mut report = audit::parse(&o.stdout);
                    let usable = !report.items.is_empty();
                    if o.ok() || (o.code == Some(1) && usable) {
                        report.exit = o.code;
                        let _ = tx.send(Bg::Audit {
                            report,
                            dur: o.dur,
                            stderr: masker.mask(&o.stderr_tail(5).join(" / ")),
                        });
                    } else {
                        let msg = masker.mask(&o.stderr_tail(5).join(" / "));
                        let _ = tx.send(Bg::AuditFailed(format!(
                            "审计命令出错（{}）{msg}",
                            o.summary()
                        )));
                    }
                }
                Err(e) => {
                    let _ = tx.send(Bg::AuditFailed(format!("审计命令起不来：{e}")));
                }
            }
        });
    }

    pub fn poll_background(&mut self) {
        let mut any = false;
        while let Ok(msg) = self.rx.try_recv() {
            any = true;
            match msg {
                Bg::Audit {
                    report,
                    dur,
                    stderr,
                } => {
                    let argv = vec![
                        "sh".to_string(),
                        "-c".to_string(),
                        self.cfg.audit.command.clone(),
                    ];
                    let ok = report.ok;
                    let failures = report.failures();
                    let warnings = report.warnings();
                    self.log_simple("audit", argv, ok, dur, &stderr);
                    self.audit = report;
                    self.recompute_states();
                    let i = self.panel.index();
                    self.sel[i] = self.sel[i].min(
                        self.audit
                            .visible(self.audit_only_fail)
                            .len()
                            .saturating_sub(1),
                    );
                    self.status = self.status_line();
                    self.status_kind = StatusKind::Info;
                    if failures > 0 {
                        self.status_err(format!(
                            "审计发现问题：{failures} 处需要处理（面板 4 看详情）"
                        ));
                    } else if warnings > 0 {
                        self.status_warn(format!("审计有 {warnings} 条提示（面板 4 看详情）"));
                    }
                }
                Bg::AuditFailed(e) => {
                    self.audit = AuditReport::default();
                    self.status_err(e);
                }
                Bg::Shell {
                    title,
                    argv,
                    out,
                    masked_stdout,
                    masked_stderr,
                } => {
                    self.busy = None;
                    self.push_log(
                        &title,
                        &argv,
                        &out,
                        masked_stdout.clone(),
                        masked_stderr.clone(),
                    );
                    // c/p 是日常操作：成功不弹窗，失败也只放到状态栏，
                    // 完整输出仍在命令日志里（`@` 看）。
                    if title == "git commit" || title == "git push" {
                        if title == "git commit" && out.ok() {
                            self.refresh_git();
                        }
                        if out.ok() {
                            self.status_ok(if title == "git commit" {
                                "已提交全部改动"
                            } else {
                                "已推送"
                            });
                        } else {
                            self.status_err(format!(
                                "{title} 失败（{}），@ 看命令日志",
                                out.summary()
                            ));
                        }
                        continue;
                    }
                    let body: Vec<String> = std::iter::once(format!(
                        "$ {}  →  {} · {}",
                        self.masker.mask(&argv.join(" ")),
                        out.summary(),
                        util::human_dur(out.dur)
                    ))
                    .chain(out.stderr_tail(8))
                    .chain(masked_stdout.lines().take(40).map(|s| s.to_string()))
                    .collect();
                    self.mode = Mode::Message {
                        title: format!(": {title}"),
                        body,
                        scroll: 0,
                        bad: !out.ok(),
                    };
                }
            }
        }
        if any {
            self.build_main();
        }
    }

    // ---------------- 选择 / 列表 ----------------

    pub fn visible_keys(&self) -> Vec<usize> {
        let q = self.search.as_deref().unwrap_or("").to_lowercase();
        self.keys
            .iter()
            .enumerate()
            .filter(|(_, k)| self.filter.matches(k))
            .filter(|(_, k)| q.is_empty() || k.name.to_lowercase().contains(&q))
            .map(|(i, _)| i)
            .collect()
    }

    pub fn selected_key(&self) -> Option<&SecretKey> {
        let vis = self.visible_keys();
        vis.get(self.sel[0]).and_then(|i| self.keys.get(*i))
    }

    pub fn summary(&self) -> Summary {
        Summary::from_keys(&self.keys)
    }

    pub fn list_len(&self) -> usize {
        match self.panel {
            Panel::Secrets => self.visible_keys().len(),
            Panel::Recipients => self.recipients.len(),
            Panel::Audit => self.audit.visible(self.audit_only_fail).len(),
            Panel::Recovery => RECOVERY_ITEMS.len(),
        }
    }

    fn move_sel(&mut self, delta: isize) {
        match self.focus {
            Focus::Log => {
                if delta > 0 {
                    self.log.down();
                } else {
                    self.log.up();
                }
                return;
            }
            Focus::Main => {
                let step = delta.unsigned_abs();
                if delta > 0 {
                    let max = self.main.lines.len().saturating_sub(1);
                    self.main.scroll = (self.main.scroll + step).min(max);
                } else {
                    self.main.scroll = self.main.scroll.saturating_sub(step);
                }
                return;
            }
            Focus::List => {}
        }
        let idx = self.panel.index();
        let len = self.list_len();
        if len == 0 {
            return;
        }
        let cur = self.sel[idx] as isize;
        let next = (cur + delta).clamp(0, len as isize - 1);
        self.sel[idx] = next as usize;
        if let Some(a) = self.anchor {
            if a <= next as usize {
                for i in a..=next as usize {
                    if let Some(name) = self.key_name_at(i) {
                        self.marks.insert(name);
                    }
                }
            } else {
                for i in next as usize..=a {
                    if let Some(name) = self.key_name_at(i) {
                        self.marks.insert(name);
                    }
                }
            }
        }
        self.main.scroll = 0;
        self.build_main();
    }

    fn key_name_at(&self, pos: usize) -> Option<String> {
        let vis = self.visible_keys();
        vis.get(pos)
            .and_then(|i| self.keys.get(*i))
            .map(|k| k.name.clone())
    }

    fn marked_or_current(&self) -> Vec<String> {
        if !self.marks.is_empty() {
            let mut v: Vec<String> = self.marks.iter().cloned().collect();
            v.sort();
            v
        } else {
            self.selected_key()
                .map(|k| vec![k.name.clone()])
                .unwrap_or_default()
        }
    }

    // ---------------- 按键 ----------------

    pub fn handle_key(&mut self, ev: KeyEvent) {
        match &self.mode {
            Mode::Normal => self.handle_normal(ev),
            Mode::Help { .. } => self.handle_help(ev),
            Mode::Confirm { .. } => self.handle_confirm(ev),
            Mode::Menu { .. } => self.handle_menu(ev),
            Mode::Input { .. } => self.handle_input(ev),
            Mode::Message { .. } => self.handle_message(ev),
        }
    }

    fn custom_command_for(&self, key: &str) -> Option<&crate::config::CustomCommand> {
        let ctx = match self.ctx() {
            Ctx::Secrets => "secrets",
            Ctx::Recipients => "recipients",
            Ctx::Audit => "audit",
            Ctx::Recovery => "recovery",
            _ => "global",
        };
        self.cfg.custom_commands.iter().find(|c| {
            c.key == key && (c.context.is_empty() || c.context == "global" || c.context == ctx)
        })
    }

    pub fn ctx(&self) -> Ctx {
        match self.focus {
            Focus::Main => Ctx::Main,
            Focus::Log => Ctx::CommandLog,
            Focus::List => match self.panel {
                Panel::Secrets => Ctx::Secrets,
                Panel::Recipients => Ctx::Recipients,
                Panel::Audit => Ctx::Audit,
                Panel::Recovery => Ctx::Recovery,
            },
        }
    }

    fn handle_normal(&mut self, ev: KeyEvent) {
        // 面板 4 里正在输入：键全部进那一栏的输入行（不弹窗，也不走键位表）
        if self.recovery.edit.is_some() {
            self.handle_recovery_edit(ev);
            return;
        }
        let Some(name) = keymap::key_name(&ev) else {
            return;
        };
        // FR-51：配置里的自定义命令优先（和 lazygit 一样，用户键位压过内置的）
        if let Some(cc) = self.custom_command_for(&name) {
            let (cmd, desc) = (cc.command.clone(), cc.description.clone());
            self.status_ok(&format!("自定义命令：{desc}"));
            self.run_shell_command(cmd);
            return;
        }
        let Some((action, _)) = keymap::lookup(self.ctx(), &name) else {
            return;
        };
        self.dispatch(action);
    }

    fn handle_help(&mut self, ev: KeyEvent) {
        match ev.code {
            KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('?') => self.mode = Mode::Normal,
            KeyCode::Char('j') | KeyCode::Down => self.scroll_help(1),
            KeyCode::Char('k') | KeyCode::Up => self.scroll_help(-1),
            KeyCode::PageDown => self.scroll_help(10),
            KeyCode::PageUp => self.scroll_help(-10),
            _ => {}
        }
    }

    fn scroll_help(&mut self, delta: i32) {
        if let Mode::Help { scroll } = &mut self.mode {
            let s = *scroll as i32 + delta;
            *scroll = s.max(0) as usize;
        }
    }

    fn handle_confirm(&mut self, ev: KeyEvent) {
        match ev.code {
            KeyCode::Char('y') | KeyCode::Char('Y') | KeyCode::Enter => {
                if let Mode::Confirm { action, .. } =
                    std::mem::replace(&mut self.mode, Mode::Normal)
                {
                    self.run_confirm(action);
                }
            }
            KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => self.mode = Mode::Normal,
            _ => {}
        }
    }

    fn handle_menu(&mut self, ev: KeyEvent) {
        let len = if let Mode::Menu { items, .. } = &self.mode {
            items.len()
        } else {
            0
        };
        match ev.code {
            KeyCode::Esc | KeyCode::Char('q') => self.mode = Mode::Normal,
            KeyCode::Char('j') | KeyCode::Down => {
                if let Mode::Menu { sel, .. } = &mut self.mode {
                    *sel = (*sel + 1).min(len.saturating_sub(1));
                }
            }
            KeyCode::Char('k') | KeyCode::Up => {
                if let Mode::Menu { sel, .. } = &mut self.mode {
                    *sel = sel.saturating_sub(1);
                }
            }
            KeyCode::Enter => {
                if let Mode::Menu { sel, items, .. } =
                    std::mem::replace(&mut self.mode, Mode::Normal)
                    && let Some((_, action)) = items.get(sel)
                {
                    let a = action.clone();
                    self.run_confirm(a);
                }
            }
            KeyCode::Char(c) if c.is_ascii_digit() => {
                let idx = c.to_digit(10).unwrap_or(0) as usize;
                if idx >= 1
                    && idx <= len
                    && let Mode::Menu { items, .. } =
                        std::mem::replace(&mut self.mode, Mode::Normal)
                {
                    let a = items[idx - 1].1.clone();
                    self.run_confirm(a);
                }
            }
            _ => {}
        }
    }

    fn handle_input(&mut self, ev: KeyEvent) {
        let ctrl = ev.modifiers.contains(KeyModifiers::CONTROL);
        match ev.code {
            KeyCode::Esc => self.mode = Mode::Normal,
            KeyCode::Enter => {
                if let Mode::Input { value, kind, .. } =
                    std::mem::replace(&mut self.mode, Mode::Normal)
                {
                    self.submit_input(kind, value);
                }
            }
            KeyCode::Backspace => {
                if let Mode::Input { value, .. } = &mut self.mode {
                    value.pop();
                }
            }
            KeyCode::Char('u') if ctrl => {
                if let Mode::Input { value, .. } = &mut self.mode {
                    value.clear();
                }
            }
            KeyCode::Char('w') if ctrl => {
                if let Mode::Input { value, .. } = &mut self.mode {
                    while value.ends_with(' ') {
                        value.pop();
                    }
                    while value
                        .chars()
                        .last()
                        .map(|c| !c.is_whitespace())
                        .unwrap_or(false)
                    {
                        value.pop();
                    }
                }
            }
            KeyCode::Char(c) => {
                if let Mode::Input { value, .. } = &mut self.mode
                    && !ctrl
                {
                    value.push(c);
                }
            }
            _ => {}
        }
    }

    fn handle_message(&mut self, ev: KeyEvent) {
        match ev.code {
            KeyCode::Esc | KeyCode::Enter | KeyCode::Char('q') => self.mode = Mode::Normal,
            KeyCode::Char('j') | KeyCode::Down => {
                if let Mode::Message { scroll, body, .. } = &mut self.mode {
                    *scroll = (*scroll + 1).min(body.len().saturating_sub(1));
                }
            }
            KeyCode::Char('k') | KeyCode::Up => {
                if let Mode::Message { scroll, .. } = &mut self.mode {
                    *scroll = scroll.saturating_sub(1);
                }
            }
            KeyCode::Char('y') => {
                let text = if let Mode::Message { body, title, .. } = &self.mode {
                    format!("{title}\n{}", body.join("\n"))
                } else {
                    String::new()
                };
                self.copy(&text, "弹窗内容");
            }
            _ => {}
        }
    }

    pub fn dispatch(&mut self, action: Action) {
        // w 的"举起"状态：按了别的键就等于放弃覆盖
        if action != Action::RecoveryReplace && self.recovery.pending_write {
            self.recovery.pending_write = false;
            if self.panel == Panel::Recovery {
                self.build_main();
            }
        }
        match action {
            Action::SwitchPanel(n) => {
                self.panel = Panel::from_index(n);
                self.focus = Focus::List;
                self.build_main();
            }
            Action::PrevTab => {
                let i = (self.panel.index() + 4) % 5;
                self.panel = Panel::from_index(i);
                self.focus = Focus::List;
                self.build_main();
            }
            Action::NextTab => {
                let i = (self.panel.index() + 1) % 5;
                self.panel = Panel::from_index(i);
                self.focus = Focus::List;
                self.build_main();
            }
            Action::Help => self.mode = Mode::Help { scroll: 0 },
            Action::Quit => self.request_quit(),
            Action::RefreshAll => {
                self.reload_config();
                self.reload_all(false);
                self.spawn_audit();
                self.status_ok("已刷新（配置也重读了）");
            }
            Action::Shell => {
                if self.mode_is_normal() {
                    self.mode = Mode::Input {
                        prompt: ":".into(),
                        help: "shell 命令在 sops.workdir 下执行，输出进命令日志（值自动打码）"
                            .into(),
                        value: String::new(),
                        echo: true,
                        kind: InputKind::Shell,
                    };
                }
            }
            Action::ToggleCommandLog => {
                self.log.visible = !self.log.visible;
                if !self.log.visible && self.focus == Focus::Log {
                    self.focus = Focus::List;
                }
            }
            Action::ScreenMode(fwd) => {
                self.screen = if fwd {
                    self.screen.next()
                } else {
                    self.screen.prev()
                };
            }
            Action::FocusMain => {
                self.focus = Focus::Main;
                self.build_main();
            }
            Action::NextFocus => {
                self.focus = match self.focus {
                    Focus::List => Focus::Main,
                    Focus::Main => {
                        if self.log.visible {
                            Focus::Log
                        } else {
                            Focus::List
                        }
                    }
                    Focus::Log => Focus::List,
                };
            }
            Action::Cancel => {
                if self.focus != Focus::List {
                    self.focus = Focus::List;
                } else if self.search.is_some() {
                    self.search = None;
                } else if self.marks.is_empty() && self.anchor.is_none() {
                    // 什么都不做（避免误清空）
                } else {
                    self.marks.clear();
                    self.anchor = None;
                }
                self.build_main();
            }
            Action::Suspend => self.shell_op = Some(ShellOp::Suspend),
            Action::Search => {
                self.mode = Mode::Input {
                    prompt: "/".into(),
                    help: "输入子串过滤当前面板；回车确认，Esc 取消".into(),
                    value: self.search.clone().unwrap_or_default(),
                    echo: true,
                    kind: InputKind::Search,
                }
            }
            Action::PageUp => self.move_sel(-(self.list_height.max(1) as isize)),
            Action::PageDown => self.move_sel(self.list_height.max(1) as isize),
            Action::ListTop => {
                if self.focus == Focus::Log {
                    self.log.top();
                } else {
                    self.sel[self.panel.index()] = 0;
                    self.main.scroll = 0;
                    self.build_main();
                }
            }
            Action::ListBottom => {
                if self.focus == Focus::Log {
                    self.log.bottom();
                } else {
                    let i = self.panel.index();
                    self.sel[i] = self.list_len().saturating_sub(1);
                    self.main.scroll = 0;
                    self.build_main();
                }
            }
            Action::RangeStart => {
                self.anchor = Some(self.sel[self.panel.index()]);
                if let Some(name) = self.key_name_at(self.sel[0]) {
                    self.marks.insert(name);
                }
            }
            Action::RangeUp => self.move_sel(-1),
            Action::RangeDown => self.move_sel(1),
            Action::MainScrollUp => {
                self.main.scroll = self.main.scroll.saturating_sub(1);
            }
            Action::MainScrollDown => {
                let max = self.main.lines.len().saturating_sub(1);
                self.main.scroll = (self.main.scroll + 1).min(max);
            }
            Action::NavUp => self.move_sel(-1),
            Action::NavDown => self.move_sel(1),
            Action::Mark => self.toggle_mark(),
            Action::MarkAll => self.mark_all(),
            Action::CopyValue => self.copy_value(),
            Action::CopyName => self.copy_name(),
            Action::Open => self.open_or_reveal(),
            Action::Edit => self.request_edit(),
            Action::NewKey => self.request_new_key(),
            Action::Delete => self.request_delete(),
            Action::RefreshOne => {
                self.refresh_one();
                self.status_ok("已刷新选中键");
            }
            Action::Filter => self.mode = self.filter_menu(),
            Action::RawBlock => self.show_raw_block(),
            Action::OpenEditor => self.request_open_editor(),
            Action::Snippet => self.show_snippet(),
            Action::Danger => self.mode = self.danger_menu(),
            Action::Activate => self.request_activate(),
            Action::GitCommit => self.request_git_commit(),
            Action::GitPush => self.request_git_push(),
            Action::ToggleNote => {
                self.main.reveal = !self.main.reveal;
                if !self.main.reveal {
                    self.main.revealed_key = None;
                } else if let Some(k) = self.selected_key() {
                    self.main.revealed_key = Some(k.name.clone());
                }
                self.build_main();
            }
            Action::RecipientDetail => self.focus_main_recipient(),
            Action::AddRecipient => {
                self.mode = Mode::Input {
                    prompt: "新增收件人（age1… 或 ssh 公钥）".into(),
                    help: "只生成片段，不会改 .sops.yaml".into(),
                    value: String::new(),
                    echo: true,
                    kind: InputKind::Recipient,
                }
            }
            Action::RemoveRecipient => self.preview_remove_recipient(),
            Action::ReloadHeader => {
                self.reload_all(false);
                self.status_ok("已重读密文头部");
            }
            Action::AuditRerun => {
                self.spawn_audit();
                self.status_ok("审计在后台跑，完成后自动更新");
            }
            Action::AuditDetail => self.focus_main_audit(),
            Action::AuditCopy => {
                let item = self
                    .audit
                    .visible(self.audit_only_fail)
                    .get(self.sel[Panel::Audit.index()])
                    .map(|i| i.text.clone());
                if let Some(t) = item {
                    self.copy(&t, "审计条目");
                }
            }
            Action::AuditFailuresOnly => {
                self.audit_only_fail = !self.audit_only_fail;
                self.sel[Panel::Audit.index()] = 0;
            }
            // 面板 4 的两项就是"输入 24 词"和"用私钥试解"：Enter 在右侧面板里编辑当前项
            Action::RecoveryEdit => self.begin_recovery_edit(self.recovery_item()),
            Action::RecoveryReplace => self.request_write_identity(),
            Action::RecoveryExport => self.export_identity(),
            Action::LogUp => {
                self.focus = Focus::Log;
                self.log.up();
            }
            Action::LogDown => {
                self.focus = Focus::Log;
                self.log.down();
            }
            Action::LogCopy => {
                if let Some(e) = self.log.selected_entry() {
                    let text = format!("{}\n$ {}\n{}\n{}", e.title, e.argv, e.stdout, e.stderr);
                    self.copy(&text, "命令日志条目");
                }
            }
            Action::LogDetail => self.show_log_detail(),
        }
    }

    /// FR-50：重读配置文件（TUI 只读；缺文件时保持现状并提示）
    fn reload_config(&mut self) {
        let loaded = config::load(self.explicit_cfg.clone());
        if loaded.source != Source::Missing {
            if !loaded.problems.is_empty() {
                let body = loaded.problems.clone();
                self.mode = Mode::Message {
                    title: "配置有问题".into(),
                    body,
                    scroll: 0,
                    bad: true,
                };
            }
            self.cfg = loaded.cfg;
            self.source = loaded.source;
            self.log.visible = self.cfg.ui.show_command_log;
        }
    }

    fn mode_is_normal(&self) -> bool {
        matches!(self.mode, Mode::Normal)
    }

    // ---------------- 具体动作 ----------------

    fn request_quit(&mut self) {
        if self.cfg.ui.confirm_on_quit && self.git_dirty {
            self.confirm(
                "sops 文件有未提交的改动，且可能还没激活",
                vec![
                    format!("{} 有 git 未提交改动", self.cfg.file_rel()),
                    "继续退出不会丢失文件内容，但界面上的状态只是快照".into(),
                ],
                ConfirmAction::Quit,
            );
        } else {
            self.quit = true;
        }
    }

    fn confirm(&mut self, prompt: &str, detail: Vec<String>, action: ConfirmAction) {
        self.mode = Mode::Confirm {
            prompt: prompt.to_string(),
            detail,
            action,
        };
    }

    fn message(&mut self, title: &str, body: Vec<String>, bad: bool) {
        self.mode = Mode::Message {
            title: title.to_string(),
            body,
            scroll: 0,
            bad,
        };
    }

    fn status_ok(&mut self, s: &str) {
        self.status = format!("{} · {}", s, util::local_hms());
        self.status_kind = StatusKind::Ok;
    }

    fn status_warn(&mut self, s: impl Into<String>) {
        self.status = s.into();
        self.status_kind = StatusKind::Warn;
    }

    fn status_err(&mut self, s: impl Into<String>) {
        self.status = s.into();
        self.status_kind = StatusKind::Err;
    }

    /// 状态区第三行右侧的提示（只在有话说时出现）
    fn status_line(&self) -> String {
        if self.source == Source::Missing {
            self.source.hint()
        } else {
            String::new()
        }
    }

    fn copy(&mut self, text: &str, what: &str) {
        let started = std::time::Instant::now();
        let result = clip::copy(text, self.cfg.ui.clipboard_clear_sec);
        let err = result.as_ref().err().cloned().unwrap_or_default();
        self.log_simple(
            &format!("复制{what}（剪贴板）"),
            vec!["wl-copy".to_string()],
            result.is_ok(),
            started.elapsed(),
            &err,
        );
        match result {
            Ok(tool) => {
                let secs = self.cfg.ui.clipboard_clear_sec;
                self.clipboard_until = if secs > 0 {
                    Some(std::time::Instant::now() + std::time::Duration::from_secs(secs))
                } else {
                    None
                };
                std::thread::sleep(std::time::Duration::from_millis(30));
                self.status = format!(
                    "已复制{what}（{tool}{}）",
                    if self.cfg.ui.clipboard_clear_sec > 0 {
                        format!("，{} 秒后自动清空", self.cfg.ui.clipboard_clear_sec)
                    } else {
                        String::new()
                    }
                );
                self.status_kind = StatusKind::Ok;
            }
            Err(e) => self.status_err(e),
        }
    }

    fn copy_value(&mut self) {
        match self.focus {
            Focus::Main => {
                let text: Vec<String> = self.main.lines.iter().map(line_text).collect();
                self.copy(&text.join("\n"), "主面板全文");
            }
            Focus::Log => {
                if let Some(e) = self.log.selected_entry() {
                    let t = format!("{}\n$ {}", e.title, e.argv);
                    self.copy(&t, "命令");
                }
            }
            Focus::List => match self.panel {
                Panel::Secrets => {
                    let names = self.marked_or_current();
                    if names.is_empty() {
                        return;
                    }
                    if names.len() == 1 {
                        let name = names[0].clone();
                        match self.values.get(&name) {
                            Some(v) => {
                                let v = v.clone();
                                self.copy(&v, &format!(" {name} 的明文"));
                            }
                            None => self.status_err(format!("没有 {name} 的明文（只读模式？）")),
                        }
                    } else {
                        // 批量：key=value
                        let mut out = Vec::new();
                        for n in &names {
                            if let Some(v) = self.values.get(n) {
                                out.push(format!("{n}={v}"));
                            }
                        }
                        if out.is_empty() {
                            self.status_err("选中的键都没有明文");
                        } else {
                            let t = out.join("\n");
                            self.copy(&t, &format!(" {} 个键的明文", names.len()));
                        }
                    }
                }
                Panel::Recipients => self.copy_name(),
                Panel::Audit => self.dispatch(Action::AuditCopy),
                Panel::Recovery => {}
            },
        }
    }

    fn copy_name(&mut self) {
        match self.panel {
            Panel::Recipients => {
                if let Some(r) = self.recipients.get(self.sel[1]) {
                    let k = r.pubkey.clone();
                    self.copy(&k, "公钥");
                }
            }
            _ => {
                if let Some(k) = self.selected_key() {
                    let n = k.name.clone();
                    self.copy(&n, "键名");
                }
            }
        }
    }

    fn toggle_mark(&mut self) {
        if self.panel != Panel::Secrets {
            return;
        }
        if let Some(k) = self.selected_key() {
            let name = k.name.clone();
            if !self.marks.remove(&name) {
                self.marks.insert(name);
            }
        }
    }

    fn mark_all(&mut self) {
        if self.panel != Panel::Secrets {
            return;
        }
        let visible: Vec<String> = self
            .visible_keys()
            .into_iter()
            .filter_map(|i| self.keys.get(i).map(|k| k.name.clone()))
            .collect();
        if visible.iter().all(|n| self.marks.contains(n)) {
            self.marks.clear();
        } else {
            self.marks.extend(visible);
        }
    }

    fn open_or_reveal(&mut self) {
        match self.focus {
            Focus::Main => {
                let key = self
                    .main
                    .revealed_key
                    .clone()
                    .or_else(|| self.selected_key().map(|k| k.name.clone()));
                if self.main.reveal {
                    self.main.reveal = false;
                    self.build_main();
                    return;
                }
                let Some(key) = key else { return };
                if !self.values.contains_key(&key) {
                    self.status_err(format!("没有 {key} 的明文（只读模式？）"));
                    return;
                }
                if self.cfg.ui.reveal_requires_confirm {
                    self.confirm(
                        "显示明文？",
                        vec![
                            "值只显示在内存里，不会落盘".to_string(),
                            "屏幕上的明文会被终端回滚缓冲记住；退出时我们清屏，但不保证清掉所有终端的历史".into(),
                        ],
                        ConfirmAction::Reveal(key),
                    );
                } else {
                    self.main.reveal = true;
                    self.main.revealed_key = Some(key);
                    self.build_main();
                }
            }
            _ => {
                self.focus = Focus::Main;
                self.main.reveal = false;
                self.build_main();
            }
        }
    }

    fn request_edit(&mut self) {
        let Some(k) = self.selected_key() else { return };
        let name = k.name.clone();
        if self.identity.is_none() {
            self.status_err("只读模式：没有可用身份，不能编辑");
            return;
        }
        let existing = self.values.get(&name).cloned().unwrap_or_default();
        if self.cfg.ui.reveal_requires_confirm {
            self.confirm(
                &format!("编辑 {name} 的明文？"),
                vec![
                    "会先显示当前值".into(),
                    "只重写这一个键；值不经过命令行参数".into(),
                ],
                ConfirmAction::EditValue(name),
            );
        } else {
            self.open_editor_for(name, existing);
        }
    }

    fn open_editor_for(&mut self, key: String, value: String) {
        self.mode = Mode::Input {
            prompt: format!("{key} ="),
            help: "回车保存（sops set）；Esc 取消。值只走 stdin，不进 argv；多行值会写成单行字符串（Q1）".into(),
            value,
            echo: true,
            kind: InputKind::KeyValue(key),
        };
    }

    fn request_new_key(&mut self) {
        if self.identity.is_none() {
            self.status_err("只读模式：没有可用身份，不能新建");
            return;
        }
        self.mode = Mode::Input {
            prompt: "新键名".into(),
            help: "只允许 ^[a-z0-9_]+$，且不能与现有键重复".into(),
            value: String::new(),
            echo: true,
            kind: InputKind::NewKeyName,
        };
    }

    fn request_delete(&mut self) {
        if self.identity.is_none() {
            self.status_err("只读模式：没有可用身份，不能删除");
            return;
        }
        let names = self.marked_or_current();
        if names.is_empty() {
            return;
        }
        let detail = vec!["删除会立刻写进文件，没有撤销（可用 git 恢复）".to_string()];
        let prompt = if names.len() == 1 {
            format!("删除 {}？", names[0])
        } else {
            format!("删除这 {} 个键？", names.len())
        };
        let action = if names.len() == 1 {
            ConfirmAction::DeleteKey(names[0].clone())
        } else {
            ConfirmAction::DeleteKeys(names)
        };
        self.confirm(&prompt, detail, action);
    }

    fn request_activate(&mut self) {
        if self.cfg.activate.command.trim().is_empty() {
            self.status_err("没有配置 activate.command");
            return;
        }
        if self.cfg.activate.confirm {
            let stale = self.summary().stale + self.summary().missing;
            self.confirm(
                "激活？",
                vec![
                    format!("命令：{}", self.cfg.activate.command),
                    format!(
                        "当前还有 {stale} 个键未激活/过期（{}）",
                        self.summary().render()
                    ),
                    "TUI 会挂起，命令输出直接打到终端；结束后回到 TUI 重新判定状态".into(),
                ],
                ConfirmAction::Activate,
            );
        } else {
            self.shell_op = Some(ShellOp::Activate(self.cfg.activate.command.clone()));
        }
    }

    fn request_git_commit(&mut self) {
        if !self.tools.git {
            self.status_err("找不到 git");
            return;
        }
        if !gitx::has_changes(&self.cfg.workdir()) {
            self.status_ok("没有需要提交的改动");
            return;
        }
        self.run_shell_command_titled(
            "git add -A && git commit -m \"chore(secrets): update $(date -Iseconds)\"".into(),
            "git commit",
        );
    }

    fn request_git_push(&mut self) {
        if !self.tools.git {
            self.status_err("找不到 git");
            return;
        }
        if gitx::has_changes(&self.cfg.workdir()) {
            self.status_warn("有未提交改动；push 只推已有提交（先按 c）");
        }
        self.run_shell_command_titled(
            "if git rev-parse --abbrev-ref --symbolic-full-name '@{u}' >/dev/null 2>&1; then \
                 git push; \
             else \
                 git push -u origin HEAD; \
             fi"
            .into(),
            "git push",
        );
    }

    fn request_open_editor(&mut self) {
        self.confirm(
            "用 $EDITOR 打开 sops 文件？",
            vec![
                "TUI 会挂起；退出编辑器后自动重读文件并重新判定状态".into(),
                "注意：直接编辑密文很容易手滑，日常用 `e` 更好".into(),
            ],
            ConfirmAction::OpenEditor,
        );
    }

    fn run_confirm(&mut self, action: ConfirmAction) {
        match action {
            ConfirmAction::Quit => self.quit = true,
            ConfirmAction::Activate => {
                self.shell_op = Some(ShellOp::Activate(self.cfg.activate.command.clone()))
            }
            ConfirmAction::Rotate => {
                let ops = Sops::new(&self.cfg, self.identity.clone());
                let r = ops.rotate();
                self.after_write("sops rotate", r);
            }
            ConfirmAction::UpdateKeys => {
                let ops = Sops::new(&self.cfg, self.identity.clone());
                let r = ops.updatekeys();
                self.after_write("sops updatekeys", r);
            }
            ConfirmAction::DeleteKey(name) => {
                let ops = Sops::new(&self.cfg, self.identity.clone());
                let r = ops.unset(&name);
                self.after_write(&format!("sops unset {name}"), r);
                self.marks.remove(&name);
            }
            ConfirmAction::DeleteKeys(names) => {
                for n in &names {
                    let ops = Sops::new(&self.cfg, self.identity.clone());
                    let r = ops.unset(n);
                    self.after_write(&format!("sops unset {n}"), r);
                    self.marks.remove(n);
                }
            }
            ConfirmAction::Reveal(key) => {
                self.main.reveal = true;
                self.main.revealed_key = Some(key);
                self.focus = Focus::Main;
                self.build_main();
            }
            ConfirmAction::EditValue(name) => {
                let existing = self.values.get(&name).cloned().unwrap_or_default();
                self.open_editor_for(name, existing);
            }
            ConfirmAction::OpenEditor => {
                self.shell_op = Some(ShellOp::OpenEditor(self.cfg.file_path()));
            }
            ConfirmAction::SetFilter(f) => {
                self.filter = f;
                self.sel[0] = 0;
                self.build_main();
            }
        }
    }

    fn after_write(&mut self, title: &str, r: Result<(Vec<String>, Out), OpError>) {
        match r {
            Ok((argv, out)) => {
                self.push_log_out(title, &argv, &out);
                if out.ok() {
                    self.reload_all(false);
                    self.status_ok(&format!("{title} 成功，状态已重算"));
                } else {
                    let body: Vec<String> =
                        std::iter::once(format!("$ {}  →  {}", argv.join(" "), out.summary()))
                            .chain(out.stderr_tail(20))
                            .collect();
                    self.message(&format!("{title} 失败"), body, true);
                }
            }
            Err(e) => self.message(&format!("{title} 失败"), vec![e.to_string()], true),
        }
    }

    fn after_activate(&mut self, out: Out, tail: Vec<String>) {
        let ok = out.code == Some(0);
        self.last_activate = Some((util::local_hms(), ok));
        self.reload_all(false);
        let s = self.summary();
        if ok {
            let left = s.stale + s.missing;
            if left > 0 {
                self.status_warn(format!(
                    "已激活，但仍有 {left} 个键未激活/过期（@ 看命令日志）"
                ));
            } else {
                self.status_ok("已激活");
            }
            return;
        }
        let mut body = vec![format!(
            "$ {}  →  {} · {}",
            self.cfg.activate.command,
            out.summary(),
            util::human_dur(out.dur)
        )];
        body.extend(tail.iter().take(120).cloned());
        self.message("激活失败", body, true);
    }

    fn log_simple(
        &mut self,
        title: &str,
        argv: Vec<String>,
        ok: bool,
        dur: std::time::Duration,
        stderr: &str,
    ) {
        let argv_masked = self.masker.mask(&argv.join(" "));
        let stderr_masked = self.masker.mask(stderr);
        self.log.push(Entry {
            title: title.to_string(),
            argv: argv_masked,
            code: Some(if ok { 0 } else { 1 }),
            timed_out: false,
            dur,
            stderr_tail: crate::proc::tail_lines(&stderr_masked, 20),
            stdout: String::new(),
            stderr: stderr_masked,
            at: util::local_hms(),
        });
    }

    fn push_log_out(&mut self, title: &str, argv: &[String], out: &Out) {
        let masked_stdout = self.masker.mask(&out.stdout);
        let masked_stderr = self.masker.mask(&out.stderr);
        self.push_log(title, argv, out, masked_stdout, masked_stderr);
    }

    fn push_log(
        &mut self,
        title: &str,
        argv: &[String],
        out: &Out,
        masked_stdout: String,
        masked_stderr: String,
    ) {
        let argv_masked = self.masker.mask(&argv.join(" "));
        let tail: Vec<String> = crate::proc::tail_lines(&masked_stderr, 20);
        self.log.push(Entry {
            title: title.to_string(),
            argv: argv_masked,
            code: out.code,
            timed_out: out.timed_out,
            dur: out.dur,
            stderr_tail: tail,
            stdout: masked_stdout,
            stderr: masked_stderr,
            at: util::local_hms(),
        });
    }

    // ---------------- 输入提交 ----------------

    fn submit_input(&mut self, kind: InputKind, value: String) {
        match kind {
            InputKind::KeyValue(key) => {
                if self.values.get(&key) == Some(&value) {
                    // 值没变就不写文件（避免手滑把文件弄脏，F2 的 diff 也就永远干净）
                    self.status_ok(&format!("{key} 的值没变，没有写文件"));
                    return;
                }
                let ops = Sops::new(&self.cfg, self.identity.clone());
                let r = ops.set(&key, &value);
                self.after_write(&format!("sops set {key}"), r);
            }
            InputKind::NewKeyName => {
                let name = value.trim().to_string();
                if !valid_key_name(&name) {
                    self.message(
                        "键名不合法",
                        vec![
                            format!("`{name}` 不符合 ^[a-z0-9_]+$"),
                            "（顶层键习惯用 snake_case）".into(),
                        ],
                        true,
                    );
                    return;
                }
                if self.keys.iter().any(|k| k.name == name) {
                    self.message("键已存在", vec![format!("`{name}` 已经在文件里了")], true);
                    return;
                }
                self.mode = Mode::Input {
                    prompt: format!("{name} ="),
                    help: "回车写入新键（sops set）。值只走 stdin".into(),
                    value: String::new(),
                    echo: true,
                    kind: InputKind::NewKeyValue(name),
                };
            }
            InputKind::NewKeyValue(name) => {
                let ops = Sops::new(&self.cfg, self.identity.clone());
                let r = ops.set(&name, &value);
                self.after_write(&format!("sops set {name}"), r);
            }
            InputKind::Shell => {
                if value.trim().is_empty() {
                    return;
                }
                self.run_shell_command(value);
            }
            InputKind::Search => {
                let q = value.trim().to_string();
                self.search = if q.is_empty() { None } else { Some(q) };
                self.sel[self.panel.index()] = 0;
                self.build_main();
            }
            InputKind::Recipient => {
                let pk = value.trim().to_string();
                let snippet = format!(
                    "# 加到 .sops.yaml 的 keys: 下（本工具不改这个文件）\n  - &new_recipient {pk}\n\n# 然后重算文件头：\n  sops updatekeys secrets/secrets.yaml"
                );
                self.main = MainView {
                    lines: text_lines(&snippet),
                    scroll: 0,
                    reveal: false,
                    revealed_key: None,
                };
                self.focus = Focus::Main;
            }
        }
    }

    fn run_shell_command(&mut self, cmdline: String) {
        self.run_shell_command_titled(cmdline, "shell");
    }

    fn run_shell_command_titled(&mut self, cmdline: String, title: &str) {
        let wd = self.cfg.workdir();
        let masker = self.masker.clone();
        let tx = self.tx.clone();
        let title = title.to_string();
        self.busy = Some((title.clone(), std::time::Instant::now()));
        // `git push` 走 SSH 时需要 agent；只给用户 shell 命令，不给 sops/身份子进程。
        let ssh_auth = std::env::var("SSH_AUTH_SOCK").ok();
        std::thread::spawn(move || {
            let mut cmd = Cmd::shell(&cmdline)
                .cwd(&wd)
                .timeout(std::time::Duration::from_secs(300));
            if let Some(sock) = ssh_auth {
                cmd = cmd.env("SSH_AUTH_SOCK", sock);
            }
            let out = cmd.run();
            let out = match out {
                Ok(o) => o,
                Err(e) => Out {
                    stderr: format!("起不来：{e}"),
                    code: Some(127),
                    ..Default::default()
                },
            };
            let masked_stdout = masker.mask(&out.stdout);
            let masked_stderr = masker.mask(&out.stderr);
            let _ = tx.send(Bg::Shell {
                title,
                argv: vec![cmdline],
                out,
                masked_stdout,
                masked_stderr,
            });
        });
    }

    // ---------------- 主面板内容 ----------------

    pub fn build_main(&mut self) {
        let lines = match self.focus {
            Focus::Main => self.main.lines.clone(),
            Focus::Log => self.log_detail_lines(),
            Focus::List => match self.panel {
                Panel::Secrets => self.secret_detail_lines(),
                Panel::Recipients => self.recipient_detail_lines(),
                Panel::Audit => self.audit_detail_lines(),
                Panel::Recovery => self.recovery_lines(),
            },
        };
        // 主面板有焦点时保留它自己的内容（可能是刚生成的明文/片段）
        if self.focus != Focus::Main || self.main.lines.is_empty() {
            self.main.lines = lines;
        }
    }

    fn rule(&self) -> Line<'static> {
        rule_of(self.main_width)
    }

    fn identity_probe_lines(&self) -> Vec<Line<'static>> {
        let mut v = Vec::new();
        if self.identity.is_some() {
            return v;
        }
        v.push(Line::from(Span::styled(
            "只读模式：没有可用身份。候选身份：",
            Style::default().fg(Color::Magenta),
        )));
        for p in &self.probes {
            v.push(Line::from(vec![
                Span::styled(
                    format!("  {} {} ", if p.ok { "✓" } else { "✗" }, p.name),
                    Style::default().fg(if p.ok { Color::Green } else { Color::Red }),
                ),
                Span::styled(p.detail.clone(), Style::default().fg(Color::DarkGray)),
            ]));
        }
        if self.probes.is_empty() {
            v.push(Line::from(Span::styled(
                "  （配置里 [[sops.identity]] 是空的）",
                Style::default().fg(Color::DarkGray),
            )));
        }
        v.push(Line::from(""));
        v
    }

    fn secret_detail_lines(&self) -> Vec<Line<'static>> {
        let Some(k) = self.selected_key() else {
            let msg = if self.keys.is_empty() {
                "没有键。检查 `sops.file` / 配置，或按 `?` 看键位。"
            } else {
                "没有符合条件的键（过滤 / 搜索把列表清空了；Esc 清搜索，`f` 改过滤）"
            };
            let mut lines = self.identity_probe_lines();
            lines.extend(text_lines(msg));
            return lines;
        };
        let mut v = self.identity_probe_lines();
        v.push(heading(&k.name));
        v.push(self.rule());
        v.push(Line::from(vec![
            Span::styled("状态      ", Style::default().fg(Color::DarkGray)),
            Span::styled(
                format!("{} {}", k.state.symbol(), k.state.label()),
                Style::default().fg(k.state.color()),
            ),
        ]));
        v.push(kv(
            "副本      ",
            match k.size {
                Some(b) => format!("{}  ({})", config::tildify(&k.path), util::human_bytes(b)),
                None => format!("{}  （不存在）", config::tildify(&k.path)),
            },
        ));
        if let Some(c) = &self.cipher {
            v.push(kv(
                "密文      ",
                format!(
                    "{} · {} stanza · sops {}",
                    c.lastmodified.clone().unwrap_or_else(|| "?".into()),
                    c.stanza_count(),
                    c.version.clone().unwrap_or_else(|| "?".into())
                ),
            ));
            v.push(kv(
                "文件      ",
                format!(
                    "{}  ({})",
                    config::tildify(&c.path),
                    util::human_bytes(c.bytes)
                ),
            ));
        }
        v.push(self.rule());
        let name = k.name.clone();
        let value = self.values.get(&name);
        let revealed = self.main.reveal && self.main.revealed_key.as_deref() == Some(name.as_str());
        match value {
            None => v.push(Line::from(Span::styled(
                "明文：没有可用身份（只读模式）",
                Style::default().fg(Color::Magenta),
            ))),
            Some(vv) if revealed => {
                let lines = vv.split('\n').count();
                v.push(Line::from(Span::styled(
                    format!("明文（{} 字节，{} 行）", vv.len(), lines),
                    Style::default()
                        .fg(Theme::WARN)
                        .add_modifier(ratatui::style::Modifier::BOLD),
                )));
                for line in vv.split('\n') {
                    v.push(Line::from(Span::styled(
                        line.to_string(),
                        Style::default().fg(Theme::STRONG),
                    )));
                }
                v.push(Line::from(Span::styled(
                    "（<enter> 再按一次隐藏；y 复制）",
                    Style::default().fg(Theme::DIM),
                )));
            }
            Some(vv) => {
                v.push(Line::from(vec![
                    Span::styled("明文：", Style::default().fg(Color::DarkGray)),
                    Span::styled(
                        format!("已隐藏（{} 字节）", vv.len()),
                        Style::default().fg(Color::DarkGray),
                    ),
                    Span::styled("   <enter> 显示", Style::default().fg(Color::Cyan)),
                ]));
            }
        }
        v.push(self.rule());
        v.push(Line::from(Span::styled(
            "y 复制明文 · Y 复制键名 · e 编辑 · d 删除 · s 声明片段 · i 原始密文块 · o 外部编辑器",
            Style::default().fg(Theme::DIM),
        )));
        v
    }

    fn recipient_detail_lines(&self) -> Vec<Line<'static>> {
        let Some(r) = self.recipients.get(self.sel[1]) else {
            return text_lines("没有收件人。检查密文头部或用 `n` 生成片段。");
        };
        let mut v = Vec::new();
        v.push(kv(
            "别名      ",
            r.alias
                .clone()
                .unwrap_or_else(|| "（配置里没有别名）".into()),
        ));
        v.push(kv("公钥      ", r.pubkey.clone()));
        v.push(kv("来源      ", r.source().to_string()));
        if r.in_header && !r.in_config {
            v.push(Line::from(Span::styled(
                "注意：它在密文头部，但配置的别名表里没有 → .sops.yaml 里可能也没有它，下次 updatekeys 会把它删掉",
                Style::default().fg(Color::Yellow),
            )));
        }
        if !r.in_header && r.in_config {
            v.push(Line::from(Span::styled(
                "注意：配置里有、密文头部没有 → 它现在解不开这个文件（跑一次 updatekeys 才会加入）",
                Style::default().fg(Color::Yellow),
            )));
        }
        v.push(Line::from(""));
        if let Some(c) = &self.cipher {
            match c.recipient_stanza(&r.pubkey) {
                Some(st) => {
                    v.push(Line::from(Span::styled(
                        "密文头里的 stanza:",
                        Style::default().fg(Color::DarkGray),
                    )));
                    for l in st.lines().take(12) {
                        v.push(Line::from(l.to_string()));
                    }
                    if st.lines().count() > 12 {
                        v.push(Line::from(Span::styled(
                            "…（截断）",
                            Style::default().fg(Color::DarkGray),
                        )));
                    }
                }
                None => v.push(Line::from("密文头里没有它的 stanza")),
            }
        }
        v
    }

    fn audit_detail_lines(&self) -> Vec<Line<'static>> {
        if self.cfg.audit.command.trim().is_empty() {
            return text_lines("没有配置 `audit.command`：审计面板只显示空。");
        }
        if self.audit.items.is_empty() {
            return text_lines("还没有审计结果。按 `r` 在后台跑一次。");
        }
        let visible = self.audit.visible(self.audit_only_fail);
        let mut v = Vec::new();
        v.push(kv(
            "概览      ",
            format!(
                "{} 条 · {} 处问题 · 跑于 {}",
                self.audit.items.len(),
                self.audit.failures(),
                self.audit.ran_at.clone().unwrap_or_else(|| "?".into())
            ),
        ));
        if let Some(code) = self.audit.exit
            && code != 0
        {
            v.push(kv(
                "退出码    ",
                format!("{code}（审计脚本用非零表示「有发现」，不是跑失败）"),
            ));
        }
        v.push(kv(
            "结论      ",
            if self.audit.ok {
                "✓ 全部一致".to_string()
            } else {
                "✗ 有问题（看 ✗ 行）".to_string()
            },
        ));
        v.push(kv(
            "过滤      ",
            if self.audit_only_fail {
                "只看失败（f 切换）"
            } else {
                "全部（f 只看失败）"
            }
            .to_string(),
        ));
        v.push(Line::from(""));
        if let Some(item) = visible.get(self.sel[Panel::Audit.index()]) {
            if let Some(k) = &item.key {
                v.push(kv("涉及键    ", k.clone()));
            }
            v.push(Line::from(vec![
                Span::styled(
                    match item.kind {
                        AuditKind::Ok => "✓ ",
                        AuditKind::Fail => "✗ ",
                        AuditKind::Warn => "! ",
                        AuditKind::Info => "· ",
                    },
                    Style::default().fg(audit_color(item.kind)),
                ),
                Span::styled(item.text.clone(), Style::default()),
            ]));
            v.push(Line::from(""));
        }
        v.push(Line::from(Span::styled(
            "── audit 原始输出（尾部） ──",
            Style::default().fg(Color::DarkGray),
        )));
        let raw: Vec<&str> = self.audit.raw.lines().collect();
        let tail: Vec<&&str> = raw.iter().rev().take(40).collect();
        for l in tail.into_iter().rev() {
            v.push(Line::from(l.to_string()));
        }
        v
    }

    /// 当前选中的是面板 4 的哪一项
    pub fn recovery_item(&self) -> EditKind {
        match self.sel[Panel::Recovery.index()] {
            1 => EditKind::File,
            _ => EditKind::Words,
        }
    }

    /// 右侧面板标题（"恢复 · 输入 24 词"）
    pub fn recovery_item_title(&self) -> &'static str {
        RECOVERY_ITEMS[self.sel[Panel::Recovery.index()].min(RECOVERY_ITEMS.len() - 1)]
    }

    fn recovery_lines(&self) -> Vec<Line<'static>> {
        match self.recovery_item() {
            EditKind::Words => self.recovery_words_lines(),
            EditKind::File => self.recovery_file_lines(),
        }
    }

    /// 面板 4 底部：w / e 这两条面板级快捷键的状态（两项共用，因为作用于同一份身份）
    fn recovery_footer(&self, v: &mut Vec<Line<'static>>) {
        let st = &self.recovery;
        v.push(Line::from(""));
        v.push(rule_of(self.main_width));
        if st.pending_write {
            v.push(rwarn("再按一次 w 确认覆盖，Esc 或别的键取消"));
        }
        if let Some(p) = &st.wrote_identity {
            v.push(rok(&format!("已写入本机身份文件 {}", config::tildify(p))));
        }
        if let Some(p) = &st.export_path {
            let who = match &st.export_fp {
                Some(fp) => format!("（面板里这份身份，指纹 {fp}）"),
                None => String::new(),
            };
            v.push(rok(&format!("24 词已导出到 {}{who}", config::tildify(p))));
            v.push(rnote("抄到纸上后：shred -u 那个文件"));
        }
        let gate = if st.loaded().is_some() {
            "w 存到本机身份 · e 把面板里这份身份导出成 24 词"
        } else {
            "w / e 要先校验一份身份（24 词或私钥试解成功后才可用）"
        };
        v.push(rnote(gate));
    }

    /// 右侧面板①：输入 24 词
    fn recovery_words_lines(&self) -> Vec<Line<'static>> {
        let st = &self.recovery;
        let mut v = vec![
            heading("输入 24 词"),
            rule_of(self.main_width),
            Line::from(Span::styled(
                "24 个英文单词（空格分隔）→ 校验 BIP39 校验和 → 派生出 age 身份。",
                Style::default().fg(Theme::DIM),
            )),
            Line::from(Span::styled(
                "词只在内存里：不落盘、不进日志；屏幕上非空格字符显示成 *。",
                Style::default().fg(Theme::DIM),
            )),
            Line::from(""),
        ];
        match &st.edit {
            Some((EditKind::Words, buf)) => {
                v.push(input_bar(&format!("{}▏", stars(buf))));
                for (ok, text) in words_live(buf) {
                    v.push(if ok { rok(&text) } else { rbad(&text) });
                }
                v.push(rnote("Enter 提交 · Esc 取消 · Ctrl-U 清空 · 空格分隔词语"));
            }
            _ => match (&st.words, &st.derived) {
                (Some(w), Some(id)) => {
                    v.push(input_bar(&stars(w)));
                    v.push(rok(&format!(
                        "校验通过 · 派生身份指纹 {}",
                        id_fingerprint(id)
                    )));
                }
                _ => {
                    v.push(Line::from(Span::styled(
                        "按 Enter 开始输入",
                        Style::default().fg(Theme::TEXT),
                    )));
                }
            },
        }
        if let Some(e) = &st.error {
            v.push(rbad(e));
        }
        if st.tested_via == Some(EditKind::Words)
            && let Some(t) = &st.test
        {
            v.push(result_line(t));
        }
        self.recovery_footer(&mut v);
        v
    }

    /// 右侧面板②：用私钥试解
    fn recovery_file_lines(&self) -> Vec<Line<'static>> {
        let st = &self.recovery;
        let default = config::identity_file_raw(&self.cfg);
        let mut v = vec![
            heading("用私钥试解"),
            rule_of(self.main_width),
            Line::from(Span::styled(
                "读一个私钥文件去解当前密文：age 私钥，或 ssh 私钥（自动经 ssh-to-age 转）。",
                Style::default().fg(Theme::DIM),
            )),
            Line::from(Span::styled(
                "只读这个文件，不会改它、也不会写回任何地方。",
                Style::default().fg(Theme::DIM),
            )),
            Line::from(""),
        ];
        match &st.edit {
            Some((EditKind::File, buf)) => {
                v.push(input_bar(&format!("{buf}▏")));
                v.push(rnote("Enter 提交 · Esc 取消 · Ctrl-U 清空"));
            }
            _ => match &st.file_loaded {
                Some(_) => {
                    if let Some(p) = &st.last_file {
                        v.push(input_bar(&config::tildify(p)));
                    }
                }
                None => {
                    let hint = match &default {
                        Some(d) => format!("按 Enter 输入路径（配置文件里的默认值 {d}）"),
                        None => "按 Enter 输入路径".to_string(),
                    };
                    v.push(Line::from(Span::styled(
                        hint,
                        Style::default().fg(Theme::TEXT),
                    )));
                }
            },
        }
        if st.tested_via == Some(EditKind::File) {
            if let Some(e) = &st.error {
                v.push(rbad(e));
            }
            if let Some(t) = &st.test {
                v.push(result_line(t));
            }
        }
        self.recovery_footer(&mut v);
        v
    }

    fn log_detail_lines(&self) -> Vec<Line<'static>> {
        let Some(e) = self.log.selected_entry() else {
            return text_lines("命令日志是空的。");
        };
        let mut v = Vec::new();
        v.push(kv("命令      ", e.argv.clone()));
        v.push(kv("时间      ", e.at.clone()));
        v.push(kv(
            "结果      ",
            format!("{} · {}", e.status_text(), util::human_dur(e.dur)),
        ));
        v.push(Line::from(""));
        if !e.stdout.is_empty() {
            v.push(Line::from(Span::styled(
                "stdout:",
                Style::default().fg(Color::DarkGray),
            )));
            for l in e.stdout.lines().take(60) {
                v.push(Line::from(l.to_string()));
            }
        }
        if !e.stderr.is_empty() {
            v.push(Line::from(Span::styled(
                format!("stderr（尾 {} 行）:", e.stderr_tail.len()),
                Style::default().fg(Color::DarkGray),
            )));
            for l in e.stderr.lines().take(60) {
                v.push(Line::from(l.to_string()));
            }
        }
        v
    }

    fn show_log_detail(&mut self) {
        if let Some(e) = self.log.selected_entry() {
            let mut body = vec![
                format!("$ {}", e.argv),
                format!("结果：{}", e.status_text()),
            ];
            body.extend(e.stdout.lines().take(80).map(|s| s.to_string()));
            body.extend(e.stderr.lines().take(80).map(|s| s.to_string()));
            let title = format!("命令日志 · {}", e.title);
            self.message(&title, body, !e.ok());
        }
    }

    fn show_raw_block(&mut self) {
        let Some(k) = self.selected_key() else { return };
        let name = k.name.clone();
        let block = self
            .cipher
            .as_ref()
            .and_then(|c| c.key_block(&name))
            .unwrap_or_else(|| "（找不到这个键的密文块）".into());
        self.main = MainView {
            lines: text_lines(&block),
            scroll: 0,
            reveal: false,
            revealed_key: None,
        };
        self.focus = Focus::Main;
    }

    fn show_snippet(&mut self) {
        let names = self.marked_or_current();
        if names.is_empty() {
            return;
        }
        let mut s = String::new();
        s.push_str("# 声明片段（TUI 不写 .nix，自己粘到 ~/nixos 里；N2）\n\n");
        for n in &names {
            s.push_str(&format!("  sops.secrets.{n} = {{ }};\n"));
        }
        s.push_str("\n# 消费方（systemd 里用 /run/secrets/<key>）:\n");
        for n in &names {
            s.push_str(&format!("  /run/secrets/{n}\n"));
        }
        s.push_str("\n# 粘好后记得激活：a（或手动跑 activate.command）\n");
        self.main = MainView {
            lines: text_lines(&s),
            scroll: 0,
            reveal: false,
            revealed_key: None,
        };
        self.focus = Focus::Main;
    }

    fn focus_main_recipient(&mut self) {
        self.main = MainView {
            lines: self.recipient_detail_lines(),
            scroll: 0,
            reveal: false,
            revealed_key: None,
        };
        self.focus = Focus::Main;
    }

    fn focus_main_audit(&mut self) {
        self.main = MainView {
            lines: self.audit_detail_lines(),
            scroll: 0,
            reveal: false,
            revealed_key: None,
        };
        self.focus = Focus::Main;
    }

    fn filter_menu(&self) -> Mode {
        let items = [
            (Filter::All, "全部"),
            (Filter::Fresh, "已激活（●）"),
            (Filter::Stale, "过期（◐）"),
            (Filter::Missing, "未激活（○）"),
        ];
        Mode::Menu {
            title: "过滤".into(),
            items: items
                .iter()
                .map(|(f, label)| (label.to_string(), ConfirmAction::SetFilter(*f)))
                .collect(),
            sel: 0,
        }
    }

    fn danger_menu(&self) -> Mode {
        Mode::Menu {
            title: "危险区".into(),
            items: vec![
                (
                    "rotate：换 data key（不动收件人）".into(),
                    ConfirmAction::Rotate,
                ),
                (
                    "updatekeys：按 .sops.yaml 重算收件人".into(),
                    ConfirmAction::UpdateKeys,
                ),
            ],
            sel: 0,
        }
    }

    fn preview_remove_recipient(&mut self) {
        let Some(pubkey) = self.recipients.get(self.sel[1]).map(|r| r.pubkey.clone()) else {
            return;
        };
        self.show_remove_recipient(&pubkey);
    }

    fn show_remove_recipient(&mut self, pubkey: &str) {
        let alias = self
            .recipients
            .iter()
            .find(|r| r.pubkey == pubkey)
            .and_then(|r| r.alias.clone())
            .unwrap_or_else(|| "（无别名）".into());
        let text = format!(
            "移除收件人 {alias}\n{pubkey}\n\n本工具不会改 .sops.yaml（它带注释和锚点，改错了很难看出来）。\n\n手工两步：\n  1. 从 .sops.yaml 的 keys: 与 creation_rules 里删掉这一行\n  2. 跑：sops updatekeys secrets/secrets.yaml\n\n想现在就跑第 2 步（前提是你已经改完 .sops.yaml），按 D → updatekeys。"
        );
        self.main = MainView {
            lines: text_lines(&text),
            scroll: 0,
            reveal: false,
            revealed_key: None,
        };
        self.focus = Focus::Main;
    }

    // ---------------- 恢复向导 ----------------

    /// 进入面板 4 的某一项输入（不弹窗：值就存在 recovery.edit 里，右侧面板自己画）
    fn begin_recovery_edit(&mut self, kind: EditKind) {
        self.recovery.pending_write = false;
        let value = match kind {
            EditKind::Words => String::new(),
            // 用配置里写的原样字符串（例如 ~/.config/age/master.key），不摆出用户名
            EditKind::File => self
                .recovery
                .last_file
                .as_ref()
                .map(|p| config::tildify(p))
                .or_else(|| config::identity_file_raw(&self.cfg))
                .unwrap_or_default(),
        };
        self.recovery.edit = Some((kind, value));
        self.panel = Panel::Recovery;
        self.build_main();
        match kind {
            EditKind::Words => self.status_ok("在这一栏输入 24 词：Enter 校验，Esc 取消"),
            EditKind::File => self.status_ok("在这一栏输入私钥文件路径：Enter 试解，Esc 取消"),
        }
    }

    /// 面板 4 输入行的按键（Char / Backspace / Ctrl-U / Ctrl-W / Enter / Esc）
    fn handle_recovery_edit(&mut self, ev: KeyEvent) {
        let ctrl = ev.modifiers.contains(KeyModifiers::CONTROL);
        match ev.code {
            KeyCode::Esc => {
                self.recovery.edit = None;
                self.status_ok("已取消");
            }
            KeyCode::Enter => {
                if let Some((kind, value)) = self.recovery.edit.take() {
                    self.submit_recovery_edit(kind, value);
                }
                return;
            }
            KeyCode::Backspace => {
                if let Some((_, v)) = self.recovery.edit.as_mut() {
                    v.pop();
                }
            }
            KeyCode::Char('u') if ctrl => {
                if let Some((_, v)) = self.recovery.edit.as_mut() {
                    v.clear();
                }
            }
            KeyCode::Char('w') if ctrl => {
                if let Some((_, v)) = self.recovery.edit.as_mut() {
                    while v.ends_with(' ') {
                        v.pop();
                    }
                    while v
                        .chars()
                        .last()
                        .map(|c| !c.is_whitespace())
                        .unwrap_or(false)
                    {
                        v.pop();
                    }
                }
            }
            KeyCode::Char(c) if !ctrl => {
                if let Some((_, v)) = self.recovery.edit.as_mut() {
                    v.push(c);
                }
            }
            _ => return,
        }
        self.build_main();
    }

    fn submit_recovery_edit(&mut self, kind: EditKind, value: String) {
        match kind {
            EditKind::Words => self.derive_from_words(&value),
            EditKind::File => self.load_file_identity(&value),
        }
        self.panel = Panel::Recovery;
        self.build_main();
    }

    /// 24 词 → age 身份 → 立刻试解（不给用户留一个"还要再按一次"的步骤）
    fn derive_from_words(&mut self, value: &str) {
        let words = value.trim().to_string();
        if words.split_whitespace().count() != 24 {
            self.recovery.error = Some(format!(
                "要 24 个词，现在是 {} 个",
                words.split_whitespace().count()
            ));
            self.recovery.words = None;
            return;
        }
        self.masker.add_phrase(&words);
        self.recovery.words = Some(words.clone());
        self.recovery.error = None;
        self.recovery.derived = None;
        self.recovery.file_loaded = None;
        self.recovery.test = None;
        self.recovery.same_as_current = None;
        if self.cfg.recovery.mode == "command" && !self.cfg.recovery.command.trim().is_empty() {
            // 外部向导：stdin 传词，stdout 出身份
            let cmd = self.cfg.recovery.command.clone();
            let out = Cmd::shell(&cmd)
                .cwd(self.cfg.recovery_workdir())
                .stdin(words.into_bytes())
                .timeout(std::time::Duration::from_secs(60))
                .run();
            match out {
                Ok(o) if o.ok() => {
                    match o
                        .stdout
                        .split_whitespace()
                        .find(|t| t.starts_with("AGE-SECRET-KEY-1"))
                    {
                        Some(id) => {
                            let id = id.to_string();
                            self.masker.add(&id);
                            self.recovery.derived = Some(id);
                        }
                        None => {
                            self.recovery.error =
                                Some("外部向导的 stdout 里没有 AGE-SECRET-KEY-…".into())
                        }
                    }
                }
                Ok(o) => {
                    self.recovery.error = Some(format!(
                        "外部向导失败（{}）：{}",
                        o.summary(),
                        o.stderr_tail(2).join(" / ")
                    ))
                }
                Err(e) => self.recovery.error = Some(format!("外部向导起不来：{e}")),
            }
        } else {
            match bip39::age_identity_from_mnemonic(&words) {
                Ok(id) => {
                    self.masker.add(&id);
                    self.recovery.derived = Some(id);
                }
                Err(e) => self.recovery.error = Some(e.to_string()),
            }
        }
        if let Some(id) = self.recovery.derived.clone() {
            self.try_identity(&id, "24 词派生的身份", Some(EditKind::Words));
            self.status_ok("24 词校验通过，派生身份只在内存里");
        } else if let Some(e) = self.recovery.error.clone() {
            self.status_err(format!("这组词不成立：{e}"));
        }
    }

    /// 一个私钥文件（age 私钥，或 ssh 私钥经 ssh-to-age 转）→ 试解
    fn load_file_identity(&mut self, value: &str) {
        let path = crate::config::expand(value.trim());
        self.recovery.words = None;
        self.recovery.derived = None;
        self.recovery.file_loaded = None;
        self.recovery.error = None;
        self.recovery.test = None;
        self.recovery.same_as_current = None;
        match ident::identity_from_file(&path) {
            Ok(secret) => {
                self.masker.add(&secret);
                self.recovery.file_loaded = Some(secret.clone());
                self.recovery.last_file = Some(path.clone());
                self.try_identity(
                    &secret,
                    &format!("文件 {}", config::tildify(&path)),
                    Some(EditKind::File),
                );
                self.status_ok("已读取这个文件里的身份并试解");
            }
            Err(e) => {
                self.recovery.error = Some(format!("读不到这个文件里的身份：{e}"));
                self.recovery.same_as_current = Some(false);
                self.status_err(format!("{}：{e}", config::tildify(&path)));
            }
        }
    }

    /// 拿一份身份去试解当前文件，并和本机身份比对（面板 5 的"文件 / 24 词"两条路共用）
    fn try_identity(&mut self, secret: &str, source: &str, via: Option<EditKind>) {
        if let Some(v) = via {
            self.recovery.tested_via = Some(v);
        }
        let ops = Sops::new(&self.cfg, None);
        let text = match ops.try_decrypt_with(secret) {
            Ok(_) => {
                let same = self
                    .identity
                    .as_ref()
                    .map(|cur| cur.same_as(secret))
                    .unwrap_or(false);
                self.recovery.same_as_current = Some(same);
                if same {
                    format!("✓ {source}：能解当前文件，并且与本机身份是同一把 key")
                } else {
                    format!("✓ {source}：能解当前文件，但是另一把 key（不是本机身份）")
                }
            }
            Err(e) => {
                self.recovery.same_as_current = Some(false);
                // sops 的报错很长，屏幕上只留一句人话；完整输出在命令日志里
                let why = if e.contains("no master key was able to decrypt") {
                    "这份文件没有用这把 key 加密（或者 key 不对）".to_string()
                } else {
                    e.lines()
                        .next()
                        .unwrap_or("解不开")
                        .chars()
                        .take(80)
                        .collect()
                };
                format!("✗ {source}：{why}")
            }
        };
        self.recovery.test = Some(text);
        self.build_main();
    }

    /// w：把面板 4 手上的身份写进本机身份文件。第一步只是"举起"，第二次才真写。
    fn request_write_identity(&mut self) {
        let Some(id) = self.recovery.loaded().cloned() else {
            self.status_err("先校验一份身份：Enter 编辑「输入 24 词」或「用私钥试解」");
            return;
        };
        let Some(path) = ident::identity_file_path(&self.cfg) else {
            self.status_err("配置里没有 `sops.identity[].file` 可写");
            return;
        };
        // 文件里已经是这份身份了（比如刚用 f 试解的就是它）→ 不用覆盖
        if ident::identity_from_file(&path).ok().as_deref() == Some(id.as_str()) {
            self.recovery.pending_write = false;
            self.recovery.wrote_identity = Some(path.clone());
            self.status_ok(&format!(
                "{} 里已经是这份身份了，不需要覆盖",
                config::tildify(&path)
            ));
            self.build_main();
            return;
        }
        if self.recovery.pending_write {
            self.recovery.pending_write = false;
            self.write_identity();
            return;
        }
        self.recovery.pending_write = true;
        self.panel = Panel::Recovery;
        self.build_main();
        self.status_ok(&format!(
            "再按一次 w 就覆盖 {}（Esc 取消）",
            config::tildify(&path)
        ));
    }

    fn write_identity(&mut self) {
        let Some(id) = self.recovery.loaded().cloned() else {
            return;
        };
        let Some(path) = ident::identity_file_path(&self.cfg) else {
            return;
        };
        let body = format!("# created: {}\n{id}\n", util::local_hms());
        match write_private_file(&path, body.as_bytes()) {
            Ok(()) => {
                // 回读自检：文件里读回来的必须是刚写进去的这把
                let readback = ident::identity_from_file(&path)
                    .map(|s| s == id)
                    .unwrap_or(false);
                self.recovery.wrote_identity = Some(path.clone());
                self.reload_all(false);
                let now = self
                    .identity
                    .as_ref()
                    .map(|i| i.name.clone())
                    .unwrap_or_else(|| "无".to_string());
                self.status_ok(&format!(
                    "已写入 {}{} · 本机现在用 {} 解密",
                    config::tildify(&path),
                    if readback {
                        "（回读一致）"
                    } else {
                        "（⚠ 回读对不上）"
                    },
                    now
                ));
            }
            Err(e) => self.status_err(format!("写入 {} 失败：{e}", config::tildify(&path))),
        }
        self.build_main();
    }

    /// e：把**面板里这份身份**（刚输入的 24 词 / 刚读的私钥文件）导出成 24 词。
    ///
    /// 注意：导出的不是"本机当前身份"（那是 `self.identity`，可能是 ssh 主机密钥）。
    /// 如果面板里这份是刚输入的 24 词，导出结果应当和输入逐字一致，这里顺手自检。
    fn export_identity(&mut self) {
        let Some(id) = self.recovery.loaded().cloned() else {
            self.status_err("先校验一份身份：Enter 编辑「输入 24 词」或「用私钥试解」");
            return;
        };
        let Some(mnemonic) = bip39::mnemonic_from_identity(&id) else {
            self.status_err("面板里这份身份不是 bech32 的 age 私钥，转不成 24 词");
            return;
        };
        let same_as_input = match &self.recovery.words {
            Some(w) => w == &mnemonic,
            None => true,
        };
        // 词表本身是敏感材料：写临时文件，屏幕只显示路径（FR-41）
        self.masker.add_phrase(&mnemonic);
        let dir = self.cfg.recovery_workdir();
        match shm::write_private(&dir, "mnemonic", mnemonic.as_bytes()) {
            Ok(p) => {
                self.recovery.export_path = Some(p.clone());
                self.recovery.export_fp = Some(id_fingerprint(&id));
                let note = if self.recovery.words.is_some() {
                    if same_as_input {
                        "（和你输入的 24 词逐字一致）"
                    } else {
                        "（⚠ 和你输入的 24 词不一致，说明派生有问题）"
                    }
                } else {
                    ""
                };
                self.status_ok(&format!(
                    "面板里这份身份已导出到 {}{note}（抄写后 shred -u）",
                    config::tildify(&p)
                ));
            }
            Err(e) => self.status_err(format!("导出失败：{e}")),
        }
        self.build_main();
    }

    // ---------------- 挂起操作 ----------------

    /// 剪贴板还剩几秒清空（0 = 已到期/不清）
    pub fn clipboard_left(&self) -> Option<u64> {
        let until = self.clipboard_until?;
        let now = std::time::Instant::now();
        if now >= until {
            return None;
        }
        Some(until.saturating_duration_since(now).as_secs() + 1)
    }

    pub fn take_shell_op(&mut self) -> Option<ShellOp> {
        self.shell_op.take()
    }

    pub fn after_detached(&mut self, op: &ShellOp, out: Option<Out>, tail: Vec<String>) {
        match op {
            ShellOp::Suspend => {}
            ShellOp::OpenEditor(_) => {
                if let Some(o) = out {
                    self.push_log_out("$EDITOR", &["$EDITOR".to_string()], &o);
                }
                self.reload_all(false);
                self.spawn_audit();
                self.status_ok("编辑器退出，已重读文件");
            }
            ShellOp::Activate(cmd) => {
                let argv = vec![cmd.clone()];
                let o = out.unwrap_or_default();
                self.push_log_out("activate", &argv, &o);
                self.after_activate(o, tail);
            }
        }
    }
}

// ---------------- 小工具 ----------------

fn line_text(line: &Line<'static>) -> String {
    line.spans
        .iter()
        .map(|s| s.content.as_ref())
        .collect::<String>()
}

fn id_fingerprint(secret: &str) -> String {
    use sha2::{Digest, Sha256};
    let d = Sha256::digest(secret.as_bytes());
    d.iter().take(4).map(|b| format!("{b:02x}")).collect()
}

fn heading(text: impl Into<String>) -> Line<'static> {
    Line::from(Span::styled(
        text.into(),
        Style::default()
            .fg(Theme::ACCENT)
            .add_modifier(ratatui::style::Modifier::BOLD),
    ))
}

fn rule_of(width: usize) -> Line<'static> {
    Line::from(Span::styled(
        "─".repeat(width.saturating_sub(2).max(10)),
        Style::default().fg(Color::Rgb(70, 70, 70)),
    ))
}

fn rnote(text: &str) -> Line<'static> {
    Line::from(Span::styled(
        format!("    {text}"),
        Style::default().fg(Theme::DIM),
    ))
}

fn rok(text: &str) -> Line<'static> {
    Line::from(Span::styled(
        format!("    ✓ {text}"),
        Style::default().fg(Theme::OK),
    ))
}

fn rwarn(text: &str) -> Line<'static> {
    Line::from(Span::styled(
        format!("    ⚠ {text}"),
        Style::default().fg(Theme::WARN),
    ))
}

fn rbad(text: &str) -> Line<'static> {
    Line::from(Span::styled(
        format!("    ✗ {text}"),
        Style::default().fg(Theme::ERR),
    ))
}

/// 试解结果：能解是绿色，解不开是红色
fn result_line(text: &str) -> Line<'static> {
    let ok = text.starts_with('✓');
    Line::from(Span::styled(
        format!("    {text}"),
        Style::default().fg(if ok { Theme::OK } else { Theme::ERR }),
    ))
}

/// 24 词输入时的实时状态（每行 = (是否正常, 文字)）
fn words_live(value: &str) -> Vec<(bool, String)> {
    let tokens: Vec<&str> = value.split_whitespace().collect();
    let trailing_space = value
        .chars()
        .last()
        .map(|c| c.is_whitespace())
        .unwrap_or(false);
    // 光标落在第几个词上：词中间就是这个词；刚打完空格就是在下一个词
    let cursor = if trailing_space || value.is_empty() {
        tokens.len() + 1
    } else {
        tokens.len().max(1)
    };
    let mut out = Vec::new();
    if let Some(cur) = tokens.get(cursor - 1) {
        let ok = bip39::is_word(cur);
        out.push((
            ok,
            format!(
                "第 {cursor} 个词{} · 共 {}/24 词",
                if ok {
                    " ✓ 在词表里"
                } else {
                    " ✗ 不在 BIP39 词表里"
                },
                tokens.len()
            ),
        ));
    } else {
        out.push((
            true,
            format!("第 {cursor} 个词（还没打）· 共 {}/24 词", tokens.len()),
        ));
    }
    // 光标所在的词没问题时，顺手提一下前面打错的词（不然要回头找）
    let before = if cursor <= tokens.len() {
        cursor - 1
    } else {
        tokens.len()
    };
    if let Some(i) = tokens[..before].iter().position(|w| !bip39::is_word(w)) {
        out.push((false, format!("第 {} 个词不在 BIP39 词表里", i + 1)));
    }
    if tokens.len() == 24 && !trailing_space {
        if let Some(i) = tokens.iter().position(|w| !bip39::is_word(w)) {
            out.push((false, format!("第 {} 个词不在词表里，先改它", i + 1)));
        } else if bip39::checksum_ok(value) {
            out.push((true, "SHA256 校验和通过，可以按 Enter 派生身份".to_string()));
        } else {
            out.push((
                false,
                "SHA256 校验和不通过（某个词打错了，或结尾校验位不对）".to_string(),
            ));
        }
    }
    out
}

/// 输入栏：普通单行输入框的样子
fn input_bar(shown: &str) -> Line<'static> {
    Line::from(Span::styled(
        format!("  › {shown}"),
        Style::default().fg(Theme::MARK),
    ))
}

/// 打码：非空格字符 → `*`，空格原样保留（这样能看出词和词的分界）
fn stars(value: &str) -> String {
    value
        .chars()
        .map(|c| if c == ' ' { ' ' } else { '*' })
        .collect()
}

fn kv(label: &str, value: String) -> Line<'static> {
    Line::from(vec![
        Span::styled(label.to_string(), Style::default().fg(Color::DarkGray)),
        Span::styled(value, Style::default()),
    ])
}

fn text_lines(text: &str) -> Vec<Line<'static>> {
    text.lines().map(|l| Line::from(l.to_string())).collect()
}

fn audit_color(k: AuditKind) -> Color {
    match k {
        AuditKind::Ok => Color::Green,
        AuditKind::Fail => Color::Red,
        AuditKind::Warn => Color::Yellow,
        AuditKind::Info => Color::Gray,
    }
}

pub fn valid_key_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

fn write_private_file(path: &std::path::Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(path)?;
    f.write_all(data)?;
    f.flush()?;
    std::fs::set_permissions(path, std::os::unix::fs::PermissionsExt::from_mode(0o600))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_name_validation() {
        assert!(valid_key_name("deepseek_api_key"));
        assert!(valid_key_name("a1"));
        assert!(!valid_key_name("DeepSeek"));
        assert!(!valid_key_name("has space"));
        assert!(!valid_key_name("-x"));
        assert!(!valid_key_name(""));
    }

    #[test]
    fn filters_match_states() {
        let mk = |state| SecretKey {
            name: "k".into(),
            state,
            path: PathBuf::from("/run/secrets/k"),
            size: None,
        };
        assert!(Filter::All.matches(&mk(KeyState::Missing)));
        assert!(Filter::Fresh.matches(&mk(KeyState::Fresh)));
        assert!(!Filter::Stale.matches(&mk(KeyState::Fresh)));
        assert!(Filter::Missing.matches(&mk(KeyState::Missing)));
    }
}
