//! 把解密后的值物化到 tmpfs（系统级 `/run/secrets`，或用户级 `$XDG_RUNTIME_DIR`）。
//!
//! 密码学不在这里：调用方（`sk-refresh`）用 `sops -d` 拿到 `BTreeMap` 后传进来。
//! 这里只负责策略、文件权限、原子替换和清理旧键。

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::CString;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use crate::config::{Config, Materialize};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Invalid(String),
    #[error("写 {path} 失败：{source}")]
    Io {
        path: String,
        source: std::io::Error,
    },
}

fn invalid(msg: impl Into<String>) -> Error {
    Error::Invalid(msg.into())
}

fn io_err(path: &Path, source: std::io::Error) -> Error {
    Error::Io {
        path: path.display().to_string(),
        source,
    }
}

#[derive(Debug, Clone)]
pub struct Item {
    pub key: String,
    pub path: PathBuf,
    pub bytes: u64,
}

#[derive(Debug, Clone)]
pub struct Report {
    pub dir: PathBuf,
    pub items: Vec<Item>,
    pub removed: Vec<String>,
    pub dry_run: bool,
}

impl Report {
    pub fn render(&self) -> String {
        let mut out = String::new();
        for it in &self.items {
            out.push_str(&format!(
                "{} {} ({}B)\n",
                if self.dry_run { "would write" } else { "wrote" },
                it.path.display(),
                it.bytes
            ));
        }
        for key in &self.removed {
            out.push_str(&format!("removed {key}\n"));
        }
        out
    }
}

/// 按 manifest 的 `[materialize]` 写文件。
///
/// `root`：只允许写到这个目录（直接子文件）。root 为 `Some` 时，manifest 的
/// `target` 目录必须正好等于它；这是给 root 跑的 `sk-refresh` 用的防越界。
pub fn refresh(
    cfg: &Config,
    values: &BTreeMap<String, String>,
    root: Option<&Path>,
    dry_run: bool,
) -> Result<Report, Error> {
    let m = &cfg.materialize;
    if !m.enable {
        return Err(invalid("manifest 的 [materialize] 没有 enable"));
    }
    let keys = select_keys(m, values)?;
    let (dir, root_canon) = target_dir(m, root)?;

    let mode = parse_mode(&m.mode)?;
    let dir_mode = parse_mode(&m.dir_mode)?;
    let owner = if m.owner.trim().is_empty() {
        None
    } else {
        Some(lookup_owner(m.owner.trim())?)
    };

    let items: Vec<Item> = keys
        .iter()
        .map(|k| Item {
            key: k.clone(),
            path: dir.join(k),
            bytes: values[k].len() as u64,
        })
        .collect();

    if dry_run {
        return Ok(Report {
            dir,
            items,
            removed: Vec::new(),
            dry_run: true,
        });
    }

    if !dir.exists() {
        fs::create_dir_all(&dir).map_err(|e| io_err(&dir, e))?;
        fs::set_permissions(&dir, fs::Permissions::from_mode(dir_mode))
            .map_err(|e| io_err(&dir, e))?;
    }
    if let Some(want) = root_canon {
        let got = fs::canonicalize(&dir).map_err(|e| io_err(&dir, e))?;
        if got != want {
            return Err(invalid(format!(
                "目标目录 {} 解析后不在 --root {} 下",
                dir.display(),
                want.display()
            )));
        }
    }

    for k in &keys {
        let data = values[k].as_bytes();
        let final_path = dir.join(k);
        let tmp = dir.join(format!(".sk-refresh.tmp-{}-{k}", std::process::id()));
        let res = write_one(&tmp, &final_path, data, mode, owner);
        if let Err(e) = res {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
    }

    let removed = if m.cleanup {
        cleanup(&dir, &keys)?
    } else {
        Vec::new()
    };
    write_state(&dir, &keys)?;

    Ok(Report {
        dir,
        items,
        removed,
        dry_run: false,
    })
}

fn select_keys(m: &Materialize, values: &BTreeMap<String, String>) -> Result<Vec<String>, Error> {
    let mut keys: Vec<String> = if !m.allow.is_empty() {
        m.allow.clone()
    } else if m.all {
        values.keys().cloned().collect()
    } else {
        return Err(invalid("[materialize] 的 allow 为空且 all=false"));
    };
    keys.sort();
    keys.dedup();
    if keys.is_empty() {
        return Err(invalid("没有要物化的键"));
    }
    for k in &keys {
        if !valid_key(k) {
            return Err(invalid(format!("键名不合法：`{k}`（只允许 [a-z0-9_]+）")));
        }
        if !values.contains_key(k) {
            return Err(invalid(format!("密文里没有这个键：{k}")));
        }
    }
    Ok(keys)
}

/// 返回 (目标目录, 规范化的 root)
fn target_dir(m: &Materialize, root: Option<&Path>) -> Result<(PathBuf, Option<PathBuf>), Error> {
    if !m.target.contains("{key}") {
        return Err(invalid("manifest 的 [materialize] target 必须含 {key}"));
    }
    let sample = crate::config::expand(&m.target.replace("{key}", "__key__"));
    let dir = sample
        .parent()
        .ok_or_else(|| invalid("target 没有父目录"))?
        .to_path_buf();

    let Some(root) = root else {
        return Ok((dir, None));
    };
    if !root.is_absolute() {
        return Err(invalid(format!(
            "--root 必须是绝对路径：{}",
            root.display()
        )));
    }
    if !dir.is_absolute() {
        return Err(invalid(format!("target 必须是绝对路径：{}", dir.display())));
    }
    // 先做字面检查，避免在错误的位置 create_dir_all
    if dir != root {
        return Err(invalid(format!(
            "target 目录 {} 必须正好等于 --root {}",
            dir.display(),
            root.display()
        )));
    }
    let root_canon = if root.exists() {
        fs::canonicalize(root).map_err(|e| io_err(root, e))?
    } else {
        root.to_path_buf()
    };
    Ok((dir, Some(root_canon)))
}

fn write_one(
    tmp: &Path,
    final_path: &Path,
    data: &[u8],
    mode: u32,
    owner: Option<(u32, u32)>,
) -> Result<(), Error> {
    let _ = fs::remove_file(tmp);
    {
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(tmp)
            .map_err(|e| io_err(tmp, e))?;
        f.write_all(data).map_err(|e| io_err(tmp, e))?;
        f.flush().map_err(|e| io_err(tmp, e))?;
    }
    fs::set_permissions(tmp, fs::Permissions::from_mode(mode)).map_err(|e| io_err(tmp, e))?;
    if let Some((uid, gid)) = owner {
        chown(tmp, uid, gid)?;
    }
    fs::rename(tmp, final_path).map_err(|e| io_err(final_path, e))?;
    Ok(())
}

fn chown(path: &Path, uid: u32, gid: u32) -> Result<(), Error> {
    let c = CString::new(path.as_os_str().as_bytes())
        .map_err(|_| invalid(format!("路径里有 NUL：{}", path.display())))?;
    // SAFETY: c 是合法的 C 字符串；chown 只读它。
    let r = unsafe { libc::chown(c.as_ptr(), uid, gid) };
    if r != 0 {
        return Err(io_err(path, std::io::Error::last_os_error()));
    }
    Ok(())
}

fn lookup_owner(name: &str) -> Result<(u32, u32), Error> {
    let c = CString::new(name).map_err(|_| invalid("owner 里有 NUL"))?;
    // SAFETY: c 是合法的 C 字符串；getpwnam 返回的指针只在下次调用前有效，
    // 这里立刻把 uid/gid 拷出来。
    unsafe {
        let p = libc::getpwnam(c.as_ptr());
        if p.is_null() {
            Err(invalid(format!("找不到用户：{name}")))
        } else {
            Ok(((*p).pw_uid, (*p).pw_gid))
        }
    }
}

fn cleanup(dir: &Path, keys: &[String]) -> Result<Vec<String>, Error> {
    let state = dir.join(".sk-refresh.state");
    let old: Vec<String> = fs::read_to_string(&state)
        .unwrap_or_default()
        .lines()
        .map(str::trim)
        .filter(|s| valid_key(s))
        .map(str::to_string)
        .collect();
    let keep: BTreeSet<&str> = keys.iter().map(String::as_str).collect();
    let mut removed = Vec::new();
    for k in old {
        if keep.contains(k.as_str()) {
            continue;
        }
        let p = dir.join(&k);
        match fs::remove_file(&p) {
            Ok(()) => removed.push(k),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(io_err(&p, e)),
        }
    }
    Ok(removed)
}

fn write_state(dir: &Path, keys: &[String]) -> Result<(), Error> {
    let state = dir.join(".sk-refresh.state");
    let tmp = dir.join(format!(".sk-refresh.state.tmp-{}", std::process::id()));
    let body = format!("{}\n", keys.join("\n"));
    fs::write(&tmp, body).map_err(|e| io_err(&tmp, e))?;
    fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600)).map_err(|e| io_err(&tmp, e))?;
    fs::rename(&tmp, &state).map_err(|e| io_err(&state, e))?;
    Ok(())
}

fn parse_mode(s: &str) -> Result<u32, Error> {
    let s = s.trim().strip_prefix("0o").unwrap_or(s.trim());
    let mode = u32::from_str_radix(s, 8).map_err(|_| invalid(format!("权限不是八进制：`{s}`")))?;
    if mode > 0o777 {
        return Err(invalid(format!("权限超出 0777：`{s}`")));
    }
    Ok(mode)
}

fn valid_key(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn tmpdir(tag: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!(
            "lazysop-mat-{}-{}-{tag}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        p
    }

    fn cfg(dir: &Path, allow: Vec<&str>) -> Config {
        Config {
            materialize: Materialize {
                enable: true,
                target: format!("{}/{{key}}", dir.display()),
                all: allow.is_empty(),
                allow: allow.into_iter().map(str::to_string).collect(),
                identity: String::new(),
                owner: String::new(),
                mode: "0400".into(),
                dir_mode: "0700".into(),
                cleanup: true,
            },
            ..Default::default()
        }
    }

    fn values(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn parses_modes() {
        assert_eq!(parse_mode("0400").unwrap(), 0o400);
        assert_eq!(parse_mode("0o600").unwrap(), 0o600);
        assert_eq!(parse_mode("400").unwrap(), 0o400);
        assert!(parse_mode("0999").is_err());
    }

    #[test]
    fn writes_and_cleans() {
        let dir = tmpdir("write");
        let c = cfg(&dir, vec![]);
        let r = refresh(&c, &values(&[("a", "1"), ("b", "2")]), Some(&dir), false).unwrap();
        assert_eq!(r.items.len(), 2);
        assert_eq!(fs::read_to_string(dir.join("a")).unwrap(), "1");
        assert_eq!(fs::read_to_string(dir.join("b")).unwrap(), "2");
        let mode = fs::metadata(dir.join("a")).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o400);

        let r = refresh(&c, &values(&[("a", "3")]), Some(&dir), false).unwrap();
        assert_eq!(r.removed, vec!["b"]);
        assert_eq!(fs::read_to_string(dir.join("a")).unwrap(), "3");
        assert!(!dir.join("b").exists());
        assert!(!dir.join(".sk-refresh.tmp-0").exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn dry_run_touches_nothing() {
        let dir = tmpdir("dry");
        let c = cfg(&dir, vec![]);
        let r = refresh(&c, &values(&[("a", "1")]), Some(&dir), true).unwrap();
        assert!(r.dry_run);
        assert!(!dir.join("a").exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn rejects_outside_root() {
        let root = tmpdir("root");
        let other = tmpdir("other");
        let c = cfg(&other, vec![]);
        let e = refresh(&c, &values(&[("a", "1")]), Some(&root), false).unwrap_err();
        assert!(e.to_string().contains("--root"));
        fs::remove_dir_all(&root).unwrap();
        fs::remove_dir_all(&other).unwrap();
    }

    #[test]
    fn rejects_bad_key() {
        let dir = tmpdir("badkey");
        let c = cfg(&dir, vec!["../x"]);
        let e = refresh(&c, &values(&[("a", "1")]), Some(&dir), false).unwrap_err();
        assert!(e.to_string().contains("键名不合法"));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn allow_list_filters() {
        let dir = tmpdir("allow");
        let c = cfg(&dir, vec!["b"]);
        let r = refresh(&c, &values(&[("a", "1"), ("b", "2")]), Some(&dir), false).unwrap();
        assert_eq!(r.items.len(), 1);
        assert!(dir.join("b").exists());
        assert!(!dir.join("a").exists());
        fs::remove_dir_all(&dir).unwrap();
    }
}
