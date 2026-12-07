//! 配置：`$XDG_CONFIG_HOME/lazysop/config.toml`（需求书 §6）。
//!
//! 由外部生成，TUI 只读（C2）。缺失时用内置默认值，并在状态区提示。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::Deserialize;

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
#[derive(Default)]
pub struct Config {
    pub sops: Sops,
    pub state: State,
    pub recipients: BTreeMap<String, String>,
    pub activate: Activate,
    pub audit: Audit,
    pub recovery: Recovery,
    pub ui: Ui,
    /// `sk --export` 用：环境变量名 → 密文里的键名（需求书 §6 的延伸）
    pub shell: Shell,
    /// `sk-refresh` 用：把解密后的值物化到 tmpfs（系统级）
    pub materialize: Materialize,
    /// 对齐 lazygit 的 customCommands（FR-51）
    #[serde(default)]
    pub custom_commands: Vec<CustomCommand>,
}

/// 物化策略：`sk-refresh` 按这一段写 `/run/secrets`。
/// Nix 不解析它，只把 manifest 路径交给 systemd unit。
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct Materialize {
    /// 总开关；不写就 false（防误触发）
    pub enable: bool,
    /// 路径模板，必须含 `{key}`；系统级建议 `/run/secrets/{key}`
    pub target: String,
    /// 物化全部键（`allow` 非空时以 `allow` 为准）
    pub all: bool,
    /// 只物化这些键
    pub allow: Vec<String>,
    /// 用哪个 `[[sops.identity]]`；空 = 按顺序找第一个能解密的
    pub identity: String,
    /// 属主用户名；空 = 保持当前用户（systemd unit 下就是 root）
    pub owner: String,
    /// 文件权限，八进制字符串，如 `0400`
    pub mode: String,
    /// 目录权限（仅在目录由本工具创建时设置）
    pub dir_mode: String,
    /// 删除上次写过、这次不再物化的键
    pub cleanup: bool,
}

impl Default for Materialize {
    fn default() -> Self {
        Materialize {
            enable: false,
            target: "/run/secrets/{key}".into(),
            all: true,
            allow: Vec::new(),
            identity: String::new(),
            owner: String::new(),
            mode: "0400".into(),
            dir_mode: "0755".into(),
            cleanup: true,
        }
    }
}

/// shell 侧的映射：`sk --export` 会按这里的表一次性解出所有变量。
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct Shell {
    /// 环境变量名 → 密文里的键名
    pub exports: BTreeMap<String, String>,
}

/// 自定义命令：按一个键就跑（和 lazygit 的 customCommands 同一个想法）
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct CustomCommand {
    /// 触发的键（单个字符，或 `<c-x>` 这种）
    pub key: String,
    pub description: String,
    /// shell 命令（在 `sops.workdir` 下跑，输出进命令日志并自动打码）
    pub command: String,
    /// `global`（默认）/ `secrets` / `recipients` / `audit` / `recovery`
    pub context: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
#[derive(Default)]
pub struct Sops {
    pub file: String,
    pub workdir: String,
    #[serde(default)]
    pub identity: Vec<IdentityCfg>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
#[derive(Default)]
pub struct IdentityCfg {
    pub name: String,
    /// 产出 age 身份到 stdout 的命令（F5/F6：`ssh-to-age -private-key -i …`）
    pub command: String,
    /// 直接指向身份文件的路径（age 私钥文件，或 ssh 私钥文件）
    pub file: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct State {
    pub materialized: String,
    pub compare: String,
    pub refresh_interval_sec: u64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct Activate {
    pub command: String,
    pub timeout: u64,
    pub confirm: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct Audit {
    pub command: String,
    pub timeout: u64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct Recovery {
    pub mode: String,
    pub command: String,
    pub workdir: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct Ui {
    pub show_command_log: bool,
    pub confirm_on_quit: bool,
    pub clipboard_clear_sec: u64,
    pub reveal_requires_confirm: bool,
}

impl Default for State {
    fn default() -> Self {
        State {
            materialized: "/run/secrets/{key}".into(),
            compare: "content".into(),
            refresh_interval_sec: 0,
        }
    }
}

impl Default for Activate {
    fn default() -> Self {
        Activate {
            command: String::new(),
            timeout: 1800,
            confirm: true,
        }
    }
}

impl Default for Audit {
    fn default() -> Self {
        Audit {
            command: String::new(),
            timeout: 120,
        }
    }
}

impl Default for Recovery {
    fn default() -> Self {
        Recovery {
            mode: "builtin".into(),
            command: String::new(),
            workdir: "/dev/shm/lazysop".into(),
        }
    }
}

impl Default for Ui {
    fn default() -> Self {
        Ui {
            show_command_log: true,
            confirm_on_quit: true,
            clipboard_clear_sec: 30,
            reveal_requires_confirm: true,
        }
    }
}

/// 配置从哪里来
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// 用户给的 `--config`
    Explicit(PathBuf),
    /// `SECRETS_MANIFEST` / `LAZYSOP_CONFIG`
    Env(PathBuf),
    /// XDG 默认位置
    Default(PathBuf),
    /// 哪儿都没有，用内置默认值
    Missing,
}

impl Source {
    pub fn path(&self) -> Option<&Path> {
        match self {
            Source::Explicit(p) | Source::Env(p) | Source::Default(p) => Some(p),
            Source::Missing => None,
        }
    }

    pub fn hint(&self) -> String {
        match self {
            Source::Missing => {
                "没有配置文件（$XDG_CONFIG_HOME/lazysop/config.toml 或 ~/secrets/manifest.toml），\
                 使用内置默认值"
                    .into()
            }
            other => format!("配置：{}", other.path().unwrap_or(Path::new("?")).display()),
        }
    }
}

pub struct Loaded {
    pub cfg: Config,
    pub source: Source,
    /// 校验问题：弹窗展示，不崩、不退出（§6）
    pub problems: Vec<String>,
}

pub fn default_path() -> PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .unwrap_or_else(|| PathBuf::from(".config"));
    base.join("lazysop").join("config.toml")
}

/// 约定：XDG 位置没有配置时，去 `~/secrets/manifest.toml` 找。
/// `SECRETS_MANIFEST` 可以改路径；`-c/--config` 优先级最高。
pub fn manifest_path() -> PathBuf {
    if let Some(p) = std::env::var_os("SECRETS_MANIFEST") {
        return PathBuf::from(p);
    }
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default()
        .join("secrets")
        .join("manifest.toml")
}

pub fn load(explicit: Option<PathBuf>) -> Loaded {
    let (source, text) = if let Some(p) = explicit {
        let t = std::fs::read_to_string(&p).ok();
        (Source::Explicit(p), t)
    } else if let Some(p) = std::env::var_os("SECRETS_MANIFEST").map(PathBuf::from) {
        let t = std::fs::read_to_string(&p).ok();
        (Source::Env(p), t)
    } else if let Some(p) = std::env::var_os("LAZYSOP_CONFIG").map(PathBuf::from) {
        let t = std::fs::read_to_string(&p).ok();
        (Source::Env(p), t)
    } else {
        // 先看独立 secrets 仓库的 manifest（新约定），最后才回退到 XDG（旧位置）
        let m = manifest_path();
        if let Ok(t) = std::fs::read_to_string(&m) {
            (Source::Default(m), Some(t))
        } else {
            let p = default_path();
            let t = std::fs::read_to_string(&p).ok();
            (Source::Default(p), t)
        }
    };

    let mut problems = Vec::new();
    let mut cfg = Config::default();
    let mut source = source;
    match &text {
        Some(t) => match toml::from_str::<Config>(t) {
            Ok(c) => cfg = c,
            Err(e) => problems.push(format!("配置解析失败：{e}")),
        },
        None => {
            if let Some(p) = source.path() {
                problems.push(format!("读不到配置文件：{}", p.display()));
            }
            source = Source::Missing;
        }
    }

    problems.extend(validate(&cfg));
    Loaded {
        cfg,
        source,
        problems,
    }
}

fn validate(cfg: &Config) -> Vec<String> {
    let mut p = Vec::new();
    if cfg.sops.file.trim().is_empty() {
        p.push("`sops.file` 是唯一必填项，现在是空的".to_string());
    }
    if cfg.sops.workdir.trim().is_empty() {
        p.push(
            "`sops.workdir` 为空：`sops set` 需要正确的 cwd 才能找到 creation rules（F4）".into(),
        );
    }
    if cfg.sops.identity.is_empty() {
        p.push("没有配置任何 `[[sops.identity]]`：将以只读模式启动".into());
    }
    for (i, id) in cfg.sops.identity.iter().enumerate() {
        if id.command.trim().is_empty() && id.file.trim().is_empty() {
            p.push(format!("`sops.identity[{i}]` 既没有 command 也没有 file"));
        }
    }
    match cfg.state.compare.as_str() {
        "content" | "existence" => {}
        other => p.push(format!(
            "`state.compare = \"{other}\"` 不认识，只能是 content / existence"
        )),
    }
    if !cfg.state.materialized.contains("{key}") {
        p.push("`state.materialized` 缺少 `{key}` 占位符".into());
    }
    for (i, c) in cfg.custom_commands.iter().enumerate() {
        if c.key.trim().is_empty() {
            p.push(format!("`custom_commands[{i}]` 没有 key"));
        }
        if c.command.trim().is_empty() {
            p.push(format!("`custom_commands[{i}]`（{}）没有 command", c.key));
        }
    }
    if cfg.activate.command.trim().is_empty() {
        p.push("`activate.command` 为空：`a` 会提示没有配置".into());
    }
    p
}

impl Config {
    pub fn file_path(&self) -> PathBuf {
        expand(&self.sops.file)
    }

    pub fn workdir(&self) -> PathBuf {
        if self.sops.workdir.trim().is_empty() {
            self.file_path()
                .parent()
                .map(|p| p.to_path_buf())
                .unwrap_or_else(|| PathBuf::from("."))
        } else {
            expand(&self.sops.workdir)
        }
    }

    pub fn materialized_path(&self, key: &str) -> PathBuf {
        expand(&self.state.materialized.replace("{key}", key))
    }

    /// 该键的 sops 文件相对 workdir 的路径（给 git 用）
    pub fn file_rel(&self) -> String {
        let file = self.file_path();
        let wd = self.workdir();
        file.strip_prefix(&wd)
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_else(|_| file.to_string_lossy().to_string())
    }

    pub fn recovery_workdir(&self) -> PathBuf {
        if self.recovery.workdir.trim().is_empty() {
            PathBuf::from("/dev/shm/lazysop")
        } else {
            expand(&self.recovery.workdir)
        }
    }
}

/// 反过来：把 `$HOME` 前缀换回 `~`（只用于显示，不改变真实路径）
pub fn tildify(p: &Path) -> String {
    let s = p.display().to_string();
    if let Some(home) = std::env::var_os("HOME") {
        let home = home.to_string_lossy().to_string();
        if s == home {
            return "~".to_string();
        }
        if let Some(rest) = s.strip_prefix(&format!("{home}/")) {
            return format!("~/{rest}");
        }
    }
    s
}

/// 配置里写的原始字符串（保留 `~`，不要展开后显示）
pub fn identity_file_raw(cfg: &Config) -> Option<String> {
    cfg.sops
        .identity
        .iter()
        .find(|c| !c.file.trim().is_empty())
        .map(|c| c.file.trim().to_string())
}

/// `~` 展开（配置里的路径惯例）
pub fn expand(p: &str) -> PathBuf {
    let mut s = p.trim().to_string();
    if let Some(rest) = s.strip_prefix("~/")
        && let Some(home) = std::env::var_os("HOME")
    {
        s = PathBuf::from(home).join(rest).to_string_lossy().to_string();
    } else if s == "~"
        && let Some(home) = std::env::var_os("HOME")
    {
        s = home.to_string_lossy().to_string();
    }
    PathBuf::from(expand_env(&s))
}

/// `$VAR` / `${VAR}` 展开；未设置的变量按 shell 习惯变成空串。
fn expand_env(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] != '$' {
            out.push(chars[i]);
            i += 1;
            continue;
        }
        if i + 1 >= chars.len() {
            out.push('$');
            break;
        }
        if chars[i + 1] == '{' {
            if let Some(end) = chars[i + 2..].iter().position(|&c| c == '}') {
                let name: String = chars[i + 2..i + 2 + end].iter().collect();
                if valid_env_name(&name)
                    && let Some(v) = std::env::var_os(&name)
                {
                    out.push_str(&v.to_string_lossy());
                }
                i = i + 2 + end + 1;
                continue;
            }
        } else {
            let start = i + 1;
            let mut end = start;
            while end < chars.len() && (chars[end].is_ascii_alphanumeric() || chars[end] == '_') {
                end += 1;
            }
            if end > start {
                let name: String = chars[start..end].iter().collect();
                if valid_env_name(&name)
                    && let Some(v) = std::env::var_os(&name)
                {
                    out.push_str(&v.to_string_lossy());
                }
                i = end;
                continue;
            }
        }
        out.push('$');
        i += 1;
    }
    out
}

fn valid_env_name(s: &str) -> bool {
    let mut cs = s.chars();
    matches!(cs.next(), Some(c) if c.is_ascii_alphabetic() || c == '_')
        && cs.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tilde_expands() {
        let home = std::env::var("HOME").unwrap();
        assert_eq!(expand("~/x"), PathBuf::from(home).join("x"));
        assert_eq!(expand("/abs/x"), PathBuf::from("/abs/x"));
    }

    #[test]
    fn env_expands() {
        let home = std::env::var("HOME").unwrap();
        assert_eq!(expand("$HOME/x"), PathBuf::from(home.clone()).join("x"));
        assert_eq!(expand("${HOME}/x"), PathBuf::from(home.clone()).join("x"));
        assert_eq!(expand("$LAZYSOP_SHOULD_NOT_EXIST/x"), PathBuf::from("/x"));
    }

    #[test]
    fn materialized_template() {
        let cfg = Config::default();
        assert_eq!(cfg.materialized_path("k"), PathBuf::from("/run/secrets/k"));
    }

    #[test]
    fn parses_custom_commands_and_identities() {
        let toml = r#"
[sops]
file = "/x/secrets.yaml"
workdir = "/x"
[[sops.identity]]
name = "a"
command = "ssh-to-age -private-key -i k"
[[sops.identity]]
name = "b"
file = "~/.config/age/master.key"
[[custom_commands]]
key = "Z"
description = "lint"
command = "echo hi"
context = "secrets"
[activate]
command = "true"
[ui]
clipboard_clear_sec = 5
"#;
        let cfg: Config = toml::from_str(toml).unwrap();
        assert_eq!(cfg.sops.identity.len(), 2);
        assert_eq!(cfg.sops.identity[1].file, "~/.config/age/master.key");
        assert_eq!(cfg.custom_commands.len(), 1);
        assert_eq!(cfg.custom_commands[0].key, "Z");
        assert_eq!(cfg.custom_commands[0].context, "secrets");
        assert_eq!(cfg.ui.clipboard_clear_sec, 5);
        // 没写的字段走默认值
        assert_eq!(cfg.state.compare, "content");
        assert!(
            validate(&cfg).is_empty(),
            "校验不该报错：{:?}",
            validate(&cfg)
        );
    }

    #[test]
    fn validation_catches_common_mistakes() {
        let mut cfg = Config::default();
        cfg.sops.file = "".into();
        cfg.sops.workdir = "".into();
        cfg.state.materialized = "/run/secrets/key".into();
        cfg.state.compare = "hash".into();
        let problems = validate(&cfg);
        assert!(problems.iter().any(|p| p.contains("sops.file")));
        assert!(problems.iter().any(|p| p.contains("workdir")));
        assert!(problems.iter().any(|p| p.contains("{key}")));
        assert!(problems.iter().any(|p| p.contains("hash")));
        assert!(problems.iter().any(|p| p.contains("identity")));
    }

    #[test]
    fn file_rel_is_relative_to_workdir() {
        let mut cfg = Config::default();
        cfg.sops.file = "/repo/secrets/secrets.yaml".into();
        cfg.sops.workdir = "/repo".into();
        assert_eq!(cfg.file_rel(), "secrets/secrets.yaml");

        // 文件不在 workdir 里就退回绝对路径
        cfg.sops.file = "/other/x.yaml".into();
        assert_eq!(cfg.file_rel(), "/other/x.yaml");
    }

    #[test]
    fn defaults_are_valid_enough() {
        let l = load(Some(PathBuf::from("/nonexistent/nope.toml")));
        assert_eq!(l.source, Source::Missing);
        assert!(!l.problems.is_empty());
    }
}
