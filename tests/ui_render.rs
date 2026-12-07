//! 渲染层测试：用 ratatui 的 `TestBackend` 在内存里画帧，断言屏幕上的字。
//!
//! 这样不需要真终端、不需要密钥，也能验证：
//! - 面板/标题/状态区确实画出了数据
//! - 帮助、过滤、确认、输入框这些弹窗的文案
//! - **明文只有"已显示"时才出现在屏幕上**（INV-8 的屏幕侧）

use std::path::{Path, PathBuf};

use lazysop::app::{App, Bg, Mode, ShellOp};
use lazysop::keymap::Action;
use lazysop::model::Panel;
use lazysop::proc::Out;
use lazysop::ui;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

/// 在 App 上逐字敲键盘（模拟真人输入，不经过终端）
fn typ(app: &mut App, text: &str) {
    for c in text.chars() {
        app.handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
    }
}

const CIPHER: &str = r#"# 测试用密文（不是真的加密数据，只验证解析与渲染）
alpha_key: ENC[AES256_GCM,data:aaaa,iv:bb,tag:cc,type:str]
beta_key: ENC[AES256_GCM,data:dddd,iv:ee,tag:ff,type:str]
sops:
    age:
        - recipient: age1testrecipientxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx
          enc: |
            -----BEGIN AGE ENCRYPTED FILE-----
            dGVzdA==
            -----END AGE ENCRYPTED FILE-----
    lastmodified: "2025-12-05T00:00:00Z"
    mac: ENC[AES256_GCM,data:mm]
    version: 3.12.0
"#;

struct Fixture {
    dir: PathBuf,
}

impl Fixture {
    fn new(tag: &str) -> Self {
        let n = std::sync::atomic::AtomicU32::new(0);
        let _ = n;
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir =
            std::env::temp_dir().join(format!("lazysop-ui-{tag}-{}-{nanos}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("run")).unwrap();
        std::fs::write(dir.join("secrets.yaml"), CIPHER).unwrap();
        std::fs::write(
            dir.join("config.toml"),
            format!(
                r#"
[sops]
file    = "{d}/secrets.yaml"
workdir = "{d}"

[[sops.identity]]
name    = "missing"
file    = "{d}/no-such-key.txt"

[state]
materialized = "{d}/run/{{key}}"
compare      = "content"

[recipients]
testalias = "age1testrecipientxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx"

[activate]
command = "true"
timeout = 10
confirm = true

[audit]
command = "true"
timeout = 10

[recovery]
mode    = "builtin"
workdir = "{d}/shm"

[ui]
show_command_log = true
confirm_on_quit  = false
clipboard_clear_sec = 0
reveal_requires_confirm = true
"#,
                d = dir.display()
            ),
        )
        .unwrap();
        Fixture { dir }
    }

    fn cfg(&self) -> PathBuf {
        self.dir.join("config.toml")
    }

    fn root(&self) -> PathBuf {
        self.dir.clone()
    }

    fn app(&self) -> App {
        App::boot(Some(self.cfg()))
    }

    /// 换一个会返回非零退出码的审计命令（模拟"密文有、没声明"的孤儿）
    fn app_with_failing_audit(&self) -> App {
        let script = self.dir.join("audit.sh");
        std::fs::write(
            &script,
            "echo '== ① 孤儿（密文有、没声明）=='; echo '   ✗ alpha_key'; echo '结论：✗ 有问题'; exit 1\n",
        )
        .unwrap();
        let cfg = std::fs::read_to_string(self.cfg()).unwrap();
        let cfg = cfg.replace(
            "command = \"true\"\ntimeout = 10",
            "command = \"sh audit.sh\"\ntimeout = 10",
        );
        std::fs::write(self.cfg(), cfg).unwrap();
        App::boot(Some(self.cfg()))
    }

    fn materialize(&self, key: &str, value: &str) {
        std::fs::write(self.dir.join("run").join(key), value).unwrap();
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// 去掉所有空白再比：TestBackend 给宽字符的第二个 cell 补空格，
/// 直接 contains 中文会失败。
fn flat(s: &str) -> String {
    s.chars().filter(|c| !c.is_whitespace()).collect()
}

fn has(screen: &str, needle: &str) -> bool {
    flat(screen).contains(&flat(needle))
}

fn render(app: &mut App, w: u16, h: u16) -> String {
    let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
    term.draw(|f| ui::draw(f, app)).unwrap();
    let buf = term.backend().buffer();
    let area = *buf.area();
    let mut out = String::new();
    for y in 0..area.height {
        for x in 0..area.width {
            let sym = buf[(x, y)].symbol();
            // 宽字符的第二个 cell 是空串，跳过它，断言里的中文才连得上
            if !sym.is_empty() {
                out.push_str(sym);
            }
        }
        out.push('\n');
    }
    out
}

#[test]
fn renders_three_states_and_panels() {
    let fx = Fixture::new("main");
    fx.materialize("beta_key", "x"); // 有文件但没身份 → UNKNOWN
    let mut app = fx.app();
    let screen = render(&mut app, 120, 34);

    assert!(has(&screen, "1 Secrets 2"), "列表面板标题缺失：\n{screen}");
    assert!(has(&screen, "alpha_key"), "键名缺失");
    assert!(has(&screen, "beta_key"), "键名缺失");
    assert!(has(&screen, "○"), "missing 符号缺失");
    assert!(has(&screen, "?"), "unknown 符号缺失（有副本但没身份）");
    assert!(has(&screen, "identity"), "状态区身份缺失");
    assert!(has(&screen, "Secrets · 列表"), "主面板标题缺失");
    assert!(has(&screen, "下一个键"), "提示条缺失");
    assert!(has(&screen, "git"), "状态区 git 缺失");
}

#[test]
fn help_popup_lists_every_section() {
    let fx = Fixture::new("help");
    let mut app = fx.app();
    app.dispatch(Action::Help);
    // 帮助很长，用足够高的画布一次全看到
    let screen = render(&mut app, 120, 200);
    assert!(has(&screen, "键位帮助"), "\n{screen}");
    assert!(has(&screen, "全局"));
    assert!(has(&screen, "Secrets 面板"));
    assert!(has(&screen, "命令日志"));
    // 键位帮助是从 keymap.rs 的表里生成的
    for key in ["Secrets 面板", "激活", "删除键", "复制明文"] {
        assert!(has(&screen, key), "帮助缺少「{key}」");
    }
}

#[test]
fn filter_menu_and_switch_panels() {
    let fx = Fixture::new("menu");
    let mut app = fx.app();
    app.dispatch(Action::Filter);
    let screen = render(&mut app, 110, 30);
    assert!(has(&screen, "过滤"), "\n{screen}");
    assert!(has(&screen, "已激活"));
    assert!(has(&screen, "未激活"));

    // Esc 关掉菜单，切到收件人面板
    app.dispatch(Action::Cancel);
    app.panel = Panel::Recipients;
    app.dispatch(Action::NavDown);
    let screen = render(&mut app, 110, 30);
    assert!(has(&screen, "2 收件人"), "\n{screen}");
    assert!(has(&screen, "testalias"), "别名没显示");
    assert!(has(&screen, "两边都有"), "来源标记没显示");
}

#[test]
fn snippet_and_raw_block() {
    let fx = Fixture::new("snippet");
    let mut app = fx.app();

    app.dispatch(Action::Snippet);
    let screen = render(&mut app, 110, 30);
    assert!(has(&screen, "sops.secrets.alpha_key"), "\n{screen}");
    assert!(has(&screen, "/run/secrets/alpha_key") || screen.contains("run/alpha_key"));

    app.dispatch(Action::Cancel);
    app.dispatch(Action::RawBlock);
    let screen = render(&mut app, 110, 30);
    assert!(
        has(&screen, "ENC[AES256_GCM"),
        "原始密文块没显示：\n{screen}"
    );
}

#[test]
fn plaintext_is_hidden_until_revealed() {
    let fx = Fixture::new("reveal");
    let mut app = fx.app();
    // 直接注入一个伪装成"解出来的值"的明文（走的是 App::values 这条真路径）
    let secret = "PLAINTEXT-SHOULD-NOT-LEAK-42";
    app.values.insert("alpha_key".into(), secret.into());
    app.masker.add(secret);
    app.dispatch(Action::RefreshAll); // 让主面板按新数据重画（refresh 不清 values）

    let screen = render(&mut app, 120, 34);
    assert!(
        !has(&screen, secret),
        "没按显示键就把明文画出来了：\n{screen}"
    );
    assert!(has(&screen, "已隐藏"), "应显示「已隐藏」提示");

    app.main.reveal = true;
    app.main.revealed_key = Some("alpha_key".into());
    app.dispatch(Action::RefreshAll); // 重新生成主面板内容（refresh 不会清掉 reveal）
    let screen = render(&mut app, 120, 34);
    assert!(has(&screen, secret), "按了显示却看不到明文：\n{screen}");
}

#[test]
fn confirm_popup_renders_for_activate() {
    let fx = Fixture::new("confirm");
    let mut app = fx.app();
    app.dispatch(Action::Activate);
    let screen = render(&mut app, 120, 34);
    assert!(has(&screen, "确认"), "确认弹窗缺失：\n{screen}");
    assert!(has(&screen, "激活？"));
    assert!(has(&screen, "命令："));
    assert!(has(&screen, "y"), "缺少确认按键提示");
}

#[test]
fn read_only_mode_refuses_writes_instead_of_crashing() {
    // FR-02 的降级路径：没有身份时 e/n/d 一律拒绝，但仍然能浏览
    let fx = Fixture::new("readonly");
    let mut app = fx.app();
    for action in [Action::Edit, Action::NewKey, Action::Delete] {
        app.dispatch(action);
    }
    let screen = render(&mut app, 120, 34);
    assert!(has(&screen, "只读模式"), "应提示只读模式：\n{screen}");
    assert!(has(&screen, "alpha_key"), "只读模式下仍应能浏览");
}

#[test]
fn mnemonic_input_is_a_plain_masked_field() {
    let fx = Fixture::new("input");
    let mut app = fx.app();
    app.dispatch(Action::SwitchPanel(3));
    // 选中第一项后按 Enter 才进入输入（不弹窗）
    app.dispatch(Action::RecoveryEdit);
    assert!(
        !matches!(app.mode, lazysop::app::Mode::Input { .. }),
        "不该弹输入框"
    );
    assert!(app.recovery.edit.is_some(), "Enter 应进入内联输入");
    typ(&mut app, "abandon ability");
    let screen = render(&mut app, 110, 34);
    // 非空格 → *，空格原样
    assert!(has(&screen, "******* *******"), "\n{screen}");
    // 词本身绝不能出现在屏幕上
    assert!(!has(&screen, "abandon"), "词不该回显：\n{screen}");
    // 提交后词数不对要给提示
    app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    let screen = render(&mut app, 110, 34);
    assert!(has(&screen, "要 24 个词"), "\n{screen}");
}

#[test]
fn words_live_feedback_tracks_cursor_and_checksum() {
    let fx = Fixture::new("live");
    let mut app = fx.app();
    app.dispatch(Action::SwitchPanel(3));
    app.dispatch(Action::RecoveryEdit);

    // 正在打第 2 个词，且它不在词表里
    typ(&mut app, "abandon nope");
    let screen = render(&mut app, 118, 34);
    assert!(has(&screen, "第 2 个词 ✗ 不在 BIP39 词表里"), "\n{screen}");
    assert!(has(&screen, "共 2/24 词"), "\n{screen}");

    // 打完空格 → 光标进到第 3 个词
    typ(&mut app, " ");
    let screen = render(&mut app, 118, 34);
    assert!(has(&screen, "第 3 个词（还没打）"), "\n{screen}");

    // 24 个词、校验和不对
    let mut bad = vec!["abandon"; 24].join(" ");
    let screen = {
        app.recovery.edit = Some((lazysop::app::EditKind::Words, std::mem::take(&mut bad)));
        app.build_main();
        render(&mut app, 118, 34)
    };
    assert!(has(&screen, "SHA256 校验和不通过"), "\n{screen}");

    // 24 个词、校验和通过（最后一个词是 art）
    let good = format!("{} art", vec!["abandon"; 23].join(" "));
    app.recovery.edit = Some((lazysop::app::EditKind::Words, good));
    app.build_main();
    let screen = render(&mut app, 118, 34);
    assert!(has(&screen, "SHA256 校验和通过"), "\n{screen}");
}

#[test]
fn e_exports_the_identity_in_the_panel_not_the_machine_one() {
    let fx = Fixture::new("export");
    let mut app = fx.app();
    app.dispatch(Action::SwitchPanel(3));
    // 面板里这份 = 输入的 24 词派生出来的（不是本机身份）
    let words = format!("{} art", vec!["abandon"; 23].join(" "));
    let id = lazysop::bip39::age_identity_from_mnemonic(&words).unwrap();
    app.recovery.words = Some(words.clone());
    app.recovery.derived = Some(id.clone());
    // 导出只允许落在 /dev/shm（C4），测试也照这个来
    let shm = format!("/dev/shm/lazysop-test-{}", std::process::id());
    app.cfg.recovery.workdir = shm.clone();
    app.dispatch(Action::RecoveryExport);
    let p = app.recovery.export_path.clone().expect("e 应该导出成功");
    let got = std::fs::read_to_string(&p).unwrap();
    let _ = std::fs::remove_file(&p);
    let _ = std::fs::remove_dir_all(&shm);
    assert_eq!(got, words, "导出的必须是面板里这份身份的词，逐字一致");
    assert!(
        has(&render(&mut app, 118, 34), "面板里这份身份"),
        "面板要说明导出的是哪份身份"
    );
}

#[test]
fn w_skips_writing_when_the_file_already_holds_that_identity() {
    let fx = Fixture::new("noskip");
    let mut app = fx.app();
    app.dispatch(Action::SwitchPanel(3));
    let path = fx.root().join("no-such-key.txt");
    // 文件里先放一份身份，再让面板"读"到同一份：按 w 不该再覆盖
    let words = format!("{} art", vec!["abandon"; 23].join(" "));
    let id = lazysop::bip39::age_identity_from_mnemonic(&words).unwrap();
    std::fs::write(&path, format!("{id}\n")).unwrap();
    app.recovery.file_loaded = Some(id.clone());
    app.recovery.last_file = Some(path.clone());
    app.dispatch(Action::RecoveryReplace);
    assert!(!app.recovery.pending_write, "内容相同就不该进入覆盖确认");
    assert_eq!(
        std::fs::read_to_string(&path).unwrap().trim(),
        id.trim(),
        "文件不该被动过"
    );
}

#[test]
fn w_and_e_need_a_verified_identity_first() {
    let fx = Fixture::new("gate");
    let mut app = fx.app();
    app.dispatch(Action::SwitchPanel(3));
    app.dispatch(Action::RecoveryExport);
    assert!(app.recovery.export_path.is_none(), "没校验过不该导出");
    app.dispatch(Action::RecoveryReplace);
    assert!(!app.recovery.pending_write, "没校验过不该进入确认");
    let screen = render(&mut app, 110, 34);
    assert!(has(&screen, "先校验一份身份"), "\n{screen}");
}

#[test]
fn recovery_items_switch_the_whole_right_panel() {
    let fx = Fixture::new("items");
    let mut app = fx.app();
    app.dispatch(Action::SwitchPanel(3));
    let first = render(&mut app, 110, 34);
    assert!(has(&first, "恢复 · 输入 24 词"), "\n{first}");
    assert!(has(&first, "BIP39"), "\n{first}");
    app.dispatch(Action::NavDown);
    let second = render(&mut app, 110, 34);
    assert!(has(&second, "恢复 · 用私钥试解"), "\n{second}");
    assert!(has(&second, "ssh-to-age"), "\n{second}");
    assert!(!has(&second, "BIP39"), "两项的面板不能混在一起：\n{second}");
}

#[test]
fn writing_identity_asks_twice_and_stays_inline() {
    let fx = Fixture::new("writeid");
    let mut app = fx.app();
    app.dispatch(Action::SwitchPanel(3));
    app.recovery.derived = Some(format!("AGE-SECRET-KEY-1{}", "Q".repeat(58)));
    app.build_main();
    app.dispatch(Action::RecoveryReplace);
    let screen = render(&mut app, 120, 34);
    assert!(has(&screen, "再按一次 w"), "\n{screen}");
    assert!(
        app.recovery.wrote_identity.is_none(),
        "第一次按 w 只是举起，不该写文件"
    );
    // 按别的键就当放弃
    app.dispatch(Action::Cancel);
    assert!(!app.recovery.pending_write, "Esc 应取消");
    // 再举一次，然后确认
    app.dispatch(Action::RecoveryReplace);
    app.dispatch(Action::RecoveryReplace);
    assert!(
        app.recovery.wrote_identity.is_some(),
        "第二次按 w 应该写进去"
    );
}

#[test]
fn audit_panel_shows_failures_and_detail() {
    let fx = Fixture::new("audit");
    let mut app = fx.app();
    app.cfg.audit.command = "true".into();
    app.audit = lazysop::audit::parse(
        "== ① 孤儿（密文有、没声明）==\n   ✗ orphan_key\n== ③ 引用方 ==\n   ✓ alpha_key  ← x.nix\n结论：✗ 有问题\n",
    );
    app.panel = Panel::Audit;
    app.dispatch(Action::AuditDetail);
    let screen = render(&mut app, 120, 30);
    assert!(has(&screen, "3 审计"), "\n{screen}");
    assert!(has(&screen, "✗"), "失败条目没显示");
    assert!(has(&screen, "orphan_key"));
    assert!(has(&screen, "结论"), "审计详情缺结论行");
}

#[test]
fn recovery_panel_walks_the_wizard_steps() {
    let fx = Fixture::new("recovery");
    let mut app = fx.app();
    app.dispatch(Action::SwitchPanel(3));
    let screen = render(&mut app, 120, 30);
    assert!(has(&screen, "恢复 · 输入 24 词"), "\n{screen}");
    assert!(has(&screen, "输入 24 词"), "\n{screen}");
    assert!(has(&screen, "用私钥试解"), "\n{screen}");
    // w / e 是面板级快捷键（没有校验成功时只提示）
    assert!(has(&screen, "w / e 要先校验一份身份"), "\n{screen}");
}

#[test]
fn screen_modes_and_log_toggle_change_layout() {
    let fx = Fixture::new("screen");
    let mut app = fx.app();
    app.log.push(lazysop::cmdlog::Entry {
        title: "假命令".into(),
        argv: "sops -d file".into(),
        code: Some(0),
        timed_out: false,
        dur: std::time::Duration::from_millis(3),
        stderr_tail: vec![],
        stdout: "ok".into(),
        stderr: String::new(),
        at: "12:00:00".into(),
    });
    let screen = render(&mut app, 120, 34);
    assert!(has(&screen, "命令日志"), "\n{screen}");
    assert!(has(&screen, "假命令"), "日志条目没画出来");

    app.dispatch(Action::ToggleCommandLog);
    let screen = render(&mut app, 120, 34);
    assert!(!has(&screen, "假命令"), "@ 关掉后日志不该出现");

    app.dispatch(Action::ScreenMode(true));
    let screen = render(&mut app, 120, 34);
    assert!(has(&screen, "[half]"));
    app.dispatch(Action::ScreenMode(true));
    let screen = render(&mut app, 120, 34);
    assert!(has(&screen, "[full]"));
}

#[test]
fn audit_exit_code_1_is_findings_not_failure() {
    // 用户的真实场景：加了新键但还没在 sops.secrets 里声明 → audit 脚本退出 1。
    // 这时应该显示"有发现"，而不是"audit 失败"。
    let fx = Fixture::new("audit-exit1");
    let mut app = fx.app_with_failing_audit();
    for _ in 0..100 {
        app.poll_background();
        if !app.audit.items.is_empty() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(
        !app.audit.items.is_empty(),
        "退出码 1 的输出应该被解析；status={:?} raw={:?}",
        app.status,
        app.audit.raw
    );
    // 孤儿（密文有、没声明）只是提示：不声明也能解密，只是不会自动装到 /run/secrets
    assert!(app.audit.ok, "只有提示时不该算失败");
    assert_eq!(app.audit.warnings(), 1);
    assert_eq!(app.audit.failures(), 0);
    assert_eq!(app.audit.exit, Some(1));
    assert!(
        !app.status.contains("失败"),
        "不该说「失败」：{}",
        app.status
    );
    assert!(
        app.status.contains("提示"),
        "状态栏应说清是什么情况：{}",
        app.status
    );
    assert_eq!(
        app.status_kind,
        lazysop::app::StatusKind::Warn,
        "应该按提示（黄）而不是错误（红）显示"
    );
    let screen = render(&mut app, 120, 34);
    assert!(
        has(&screen, "audit ⚠1") || has(&screen, "⚠1"),
        "状态区应显示提示数：\n{}",
        screen.lines().take(2).collect::<Vec<_>>().join("\n")
    );
}

#[test]
fn narrow_terminal_does_not_panic() {
    let fx = Fixture::new("narrow");
    let mut app = fx.app();
    for (w, h) in [(20, 6), (30, 10), (40, 12), (200, 60)] {
        let _ = render(&mut app, w, h);
    }
}

#[test]
fn long_values_and_paths_do_not_overflow_status_bar() {
    let fx = Fixture::new("wide");
    let mut app = fx.app();
    app.values.insert("alpha_key".into(), "v".repeat(500));
    let screen = render(&mut app, 80, 24);
    for line in screen.lines().take(3) {
        assert!(
            line.chars().count() <= 80,
            "状态区行超宽：{} 字符",
            line.chars().count()
        );
    }
}

#[test]
fn short_path_uses_home_prefix() {
    let home = std::env::var("HOME").unwrap();
    let p = Path::new(&home).join("x/y");
    assert_eq!(ui::short_path(&p), "~/x/y");
    assert_eq!(ui::short_path(Path::new("/nope/z")), "/nope/z");
}

#[test]
fn busy_spinner_is_visible_while_a_command_runs() {
    let fx = Fixture::new("busy");
    let mut app = fx.app();
    app.busy = Some(("git push".into(), std::time::Instant::now()));
    let screen = render(&mut app, 120, 34);

    assert!(has(&screen, "git push…"), "状态栏没有命令标签：\n{screen}");
    assert!(
        screen.chars().any(|c| "⠋⠙⠹⠸⠼⠴⠦⠧".contains(c)),
        "状态栏没有转圈：\n{screen}"
    );
}

fn ok_out() -> Out {
    Out {
        code: Some(0),
        ..Default::default()
    }
}

#[test]
fn git_commit_success_returns_without_popup() {
    let fx = Fixture::new("gitquiet");
    let mut app = fx.app();
    app.tx
        .send(Bg::Shell {
            title: "git commit".into(),
            argv: vec!["git".into()],
            out: ok_out(),
            masked_stdout: String::new(),
            masked_stderr: String::new(),
        })
        .unwrap();
    app.poll_background();

    assert!(
        !matches!(app.mode, Mode::Message { .. }),
        "commit 成功不应该弹窗"
    );
}

#[test]
fn activate_success_returns_without_popup() {
    let fx = Fixture::new("actquiet");
    let mut app = fx.app();
    app.after_detached(
        &ShellOp::Activate("true".into()),
        Some(ok_out()),
        Vec::new(),
    );

    assert!(
        !matches!(app.mode, Mode::Message { .. }),
        "激活成功不应该弹窗"
    );
}
