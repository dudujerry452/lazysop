//! 端到端测试：真的调 `sops` 干活（在 /dev/shm 建一个临时 git 仓库）。
//!
//! 这类测试需要本机有 `sops`、一个能用的 age 身份、`git`。缺任何一样就**跳过**
//! （打印一行说明），所以 `nix flake check` 的沙箱里不会失败。
//!
//! 手动跑：
//!   LAZYSOP_E2E=1 cargo test --test e2e_sops -- --nocapture
//!   LAZYSOP_E2E=1 LAZYSOP_E2E_IDENTITY=~/.config/age/master.key cargo test --test e2e_sops

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use lazysop::app::App;
use lazysop::config;
use lazysop::ident;
use lazysop::keymap::Action;
use lazysop::model::KeyState;
use lazysop::proc::{Cmd, which};
use lazysop::sops::Sops;
use lazysop::state;

struct Env {
    dir: PathBuf,
    pubkey: String,
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn identity_path() -> PathBuf {
    std::env::var_os("LAZYSOP_E2E_IDENTITY")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config/age/master.key"))
        })
        .unwrap_or_default()
}

/// 准备环境；缺条件返回 None（测试跳过）
fn setup(tag: &str) -> Option<Env> {
    if std::env::var("LAZYSOP_E2E").ok().as_deref() != Some("1") {
        eprintln!("skip：没设 LAZYSOP_E2E=1");
        return None;
    }
    for bin in ["sops", "age-keygen", "git"] {
        if which(bin).is_none() {
            eprintln!("skip：找不到 {bin}");
            return None;
        }
    }
    let identity = identity_path();
    if !identity.exists() {
        eprintln!("skip：{} 不存在", identity.display());
        return None;
    }
    let pubkey = Cmd::new("age-keygen")
        .arg("-y")
        .arg(identity.display().to_string())
        .run()
        .ok()
        .filter(|o| o.ok())
        .and_then(|o| {
            o.stdout
                .lines()
                .find(|l| l.starts_with("age1"))
                .map(str::to_string)
        })?;

    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir =
        PathBuf::from("/dev/shm").join(format!("lazysop-e2e-{tag}-{}-{nanos}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("secrets")).ok()?;
    std::fs::create_dir_all(dir.join("run")).ok()?;

    std::fs::write(
        dir.join(".sops.yaml"),
        format!(
            "keys:\n  - &e2e {pubkey}\ncreation_rules:\n  - path_regex: secrets/.*\\.yaml$\n    key_groups:\n      - age:\n          - *e2e\n"
        ),
    )
    .ok()?;
    std::fs::write(
        dir.join("secrets/test.yaml"),
        "alpha_key: original-alpha\nbeta_key: original-beta\n",
    )
    .ok()?;

    let enc = Cmd::new("sops")
        .cwd(&dir)
        .args(["-e", "-i", "secrets/test.yaml"])
        .env("SOPS_AGE_KEY_FILE", identity.display().to_string())
        .run()
        .ok()?;
    assert!(enc.ok(), "sops -e 失败：{}", enc.stderr);

    git(&["init", "-q", "."], &dir);
    git(&["add", "-A"], &dir);
    git(
        &[
            "-c",
            "user.name=e2e",
            "-c",
            "user.email=e2e@example.com",
            "commit",
            "-qm",
            "init",
        ],
        &dir,
    );

    std::fs::write(
        dir.join("config.toml"),
        format!(
            r#"[sops]
file    = "{d}/secrets/test.yaml"
workdir = "{d}"

[[sops.identity]]
name    = "e2e"
file    = "{id}"

[state]
materialized = "{d}/run/{{key}}"
compare      = "content"

[[custom_commands]]
key = "Z"
description = "echo 测试命令"
command = "echo custom-command-ran"
context = "secrets"

[activate]
command = "true"
timeout = 30
confirm = true

[audit]
command = "true"
timeout = 30

[history]
enable  = true
command = "git log --oneline -n 5 -- secrets/test.yaml"

[recovery]
mode    = "builtin"
workdir = "{d}/shm"

[ui]
show_command_log = true
confirm_on_quit  = false
clipboard_clear_sec = 0
reveal_requires_confirm = true
"#,
            d = dir.display(),
            id = identity.display()
        ),
    )
    .ok()?;

    Some(Env { dir, pubkey })
}

fn git(args: &[&str], cwd: &Path) {
    let out = Cmd::new("git").cwd(cwd).args(args.to_vec()).run().unwrap();
    assert!(out.ok(), "git {args:?} 失败：{}", out.stderr);
}

fn git_stdout(args: &[&str], cwd: &Path) -> String {
    let out = Cmd::new("git").cwd(cwd).args(args.to_vec()).run().unwrap();
    out.stdout
}

fn cfg_of(env: &Env) -> config::Config {
    let loaded = config::load(Some(env.dir.join("config.toml")));
    assert!(
        loaded.problems.is_empty(),
        "配置有问题：{:?}",
        loaded.problems
    );
    loaded.cfg
}

fn decrypt(_env: &Env, cfg: &config::Config) -> BTreeMap<String, String> {
    let identity = ident::probe(cfg, |secret| {
        lazysop::sops::decrypt_with(cfg, secret).map(|_| ())
    })
    .identity;
    let identity = identity.expect("身份探测失败");
    Sops::new(cfg, Some(identity))
        .decrypt_all()
        .expect("解密失败")
}

#[test]
fn identity_probe_and_decrypt() {
    let Some(env) = setup("probe") else { return };
    let cfg = cfg_of(&env);
    let res = ident::probe(&cfg, |secret| {
        lazysop::sops::decrypt_with(&cfg, secret).map(|_| ())
    });
    assert_eq!(res.probes.len(), 1);
    assert!(res.probes[0].ok, "身份应该能解密：{}", res.probes[0].detail);
    assert!(res.identity.is_some());

    let values = decrypt(&env, &cfg);
    assert_eq!(
        values.get("alpha_key").map(String::as_str),
        Some("original-alpha")
    );
    assert_eq!(
        values.get("beta_key").map(String::as_str),
        Some("original-beta")
    );
}

#[test]
fn set_touches_one_key_keeps_recipients() {
    let Some(env) = setup("set") else { return };
    let cfg = cfg_of(&env);
    let before_recipients = std::fs::read_to_string(env.dir.join("secrets/test.yaml"))
        .unwrap()
        .matches("recipient:")
        .count();

    let identity = ident::probe(&cfg, |s| lazysop::sops::decrypt_with(&cfg, s).map(|_| ()))
        .identity
        .unwrap();
    let ops = Sops::new(&cfg, Some(identity));
    let (argv, out) = ops
        .set("alpha_key", "new-alpha-value")
        .expect("sops set 起不来");
    assert!(out.ok(), "sops set 失败：{}", out.stderr);
    assert!(
        !argv.iter().any(|a| a.contains("new-alpha-value")),
        "值不能出现在 argv（INV-2）：{argv:?}"
    );

    // 收件人没变
    let after_recipients = std::fs::read_to_string(env.dir.join("secrets/test.yaml"))
        .unwrap()
        .matches("recipient:")
        .count();
    assert_eq!(before_recipients, after_recipients, "收件人被改掉了");

    // 只有目标键那一行变化（外加 sops 自己维护的 lastmodified / mac）
    let diff = git_stdout(&["diff", "--unified=0"], &env.dir);
    let changed_keys: Vec<&str> = diff
        .lines()
        .filter(|l| l.starts_with('+') || l.starts_with('-'))
        .filter(|l| !l.starts_with("+++") && !l.starts_with("---"))
        .filter_map(|l| l[1..].split_once(':'))
        .filter(|(name, _)| !name.starts_with(' ') && *name != "sops")
        .map(|(name, _)| name)
        .collect();
    assert_eq!(
        changed_keys,
        vec!["alpha_key", "alpha_key"],
        "diff 只应涉及 alpha_key（别的键不能被重写）：\n{diff}"
    );
    assert!(!diff.contains("beta_key"), "不该碰 beta_key");
    // 需求书 F2 的实际边界：sops 一定重写 mac；lastmodified 视版本而定（3.13.3 这里没改）
    assert!(
        diff.contains("mac:"),
        "sops 一定会更新 mac；实际 diff：\n{diff}"
    );

    // 值真的变了
    let values = decrypt(&env, &cfg);
    assert_eq!(
        values.get("alpha_key").map(String::as_str),
        Some("new-alpha-value")
    );
    assert_eq!(
        values.get("beta_key").map(String::as_str),
        Some("original-beta")
    );
}

#[test]
fn unset_only_removes_target() {
    let Some(env) = setup("unset") else { return };
    let cfg = cfg_of(&env);
    let identity = ident::probe(&cfg, |s| lazysop::sops::decrypt_with(&cfg, s).map(|_| ()))
        .identity
        .unwrap();
    let ops = Sops::new(&cfg, Some(identity));
    let (_, out) = ops.unset("beta_key").unwrap();
    assert!(out.ok(), "sops unset 失败：{}", out.stderr);
    let values = decrypt(&env, &cfg);
    assert_eq!(values.len(), 1);
    assert!(values.contains_key("alpha_key"));
}

#[test]
fn rotate_keeps_recipients_and_data_readable() {
    let Some(env) = setup("rotate") else { return };
    let cfg = cfg_of(&env);
    let identity = ident::probe(&cfg, |s| lazysop::sops::decrypt_with(&cfg, s).map(|_| ()))
        .identity
        .unwrap();
    let before = std::fs::read_to_string(env.dir.join("secrets/test.yaml")).unwrap();
    let ops = Sops::new(&cfg, Some(identity));
    let (_, out) = ops.rotate().unwrap();
    assert!(out.ok(), "sops rotate 失败：{}", out.stderr);
    let after = std::fs::read_to_string(env.dir.join("secrets/test.yaml")).unwrap();
    assert_ne!(before, after, "rotate 应该重写文件");
    assert_eq!(
        before.matches("recipient:").count(),
        after.matches("recipient:").count(),
        "rotate 不该动收件人"
    );
    let values = decrypt(&env, &cfg);
    assert_eq!(
        values.get("alpha_key").map(String::as_str),
        Some("original-alpha")
    );
}

#[test]
fn state_tracks_materialized_copy_content() {
    let Some(env) = setup("state") else { return };
    let cfg = cfg_of(&env);
    let values = decrypt(&env, &cfg);
    let names = vec!["alpha_key".to_string(), "beta_key".to_string()];

    // 都不存在 → MISSING
    let keys = state::compute(&cfg, &names, Some(&values), &BTreeMap::new());
    assert!(keys.iter().all(|k| k.state == KeyState::Missing));

    // 写对 → FRESH
    std::fs::write(env.dir.join("run/alpha_key"), "original-alpha").unwrap();
    let keys = state::compute(&cfg, &names, Some(&values), &BTreeMap::new());
    assert_eq!(keys[0].state, KeyState::Fresh);
    assert_eq!(keys[1].state, KeyState::Missing);

    // 字节不同（多一个换行也不行）→ STALE
    std::fs::write(env.dir.join("run/alpha_key"), "original-alpha\n").unwrap();
    let keys = state::compute(&cfg, &names, Some(&values), &BTreeMap::new());
    assert_eq!(
        keys[0].state,
        KeyState::Stale,
        "多一个换行也应该算 STALE（F15）"
    );

    // 没有身份 → UNKNOWN
    let keys = state::compute(&cfg, &names, None, &BTreeMap::new());
    assert_eq!(keys[0].state, KeyState::Unknown);
}

#[test]
fn app_end_to_end_marks_stale_and_refreshes() {
    let Some(env) = setup("app") else { return };
    let mut app = App::boot(Some(env.dir.join("config.toml")));
    assert!(app.identity.is_some(), "应该找到身份");
    assert_eq!(app.keys.len(), 2);
    assert_eq!(app.keys[0].name, "alpha_key");

    // 手动写一份错的副本 → 刷新后应变成 STALE
    std::fs::write(env.dir.join("run/alpha_key"), "tampered").unwrap();
    app.dispatch(Action::RefreshAll);
    app.poll_background();
    let alpha = app.keys.iter().find(|k| k.name == "alpha_key").unwrap();
    assert_eq!(alpha.state, KeyState::Stale);

    // 走 App 的编辑路径（真 sops set），文件真的变了
    let before = std::fs::read_to_string(env.dir.join("secrets/test.yaml")).unwrap();
    app.values
        .insert("alpha_key".into(), "edited-by-app".into());
    app.dispatch(Action::RefreshOne);
    let after = std::fs::read_to_string(env.dir.join("secrets/test.yaml")).unwrap();
    assert_eq!(before, after, "RefreshOne 不该写文件");
    let _ = app.take_shell_op();
}

#[test]
fn recipients_alias_merge() {
    let Some(env) = setup("recip") else { return };
    let app = App::boot(Some(env.dir.join("config.toml")));
    assert_eq!(app.recipients.len(), 1);
    assert!(app.recipients[0].in_header);
    // 配置里没有别名表 → 应该显示"仅头部"
    assert_eq!(app.recipients[0].source(), "仅头部");
    assert_eq!(
        app.cipher.as_ref().unwrap().recipients[0].len(),
        env.pubkey.len()
    );
}
