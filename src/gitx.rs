//! git：只做"读"（N4 的边界）。
//! - dirty：判断 sops 文件有没有未提交的改动（FR-14 的"未激活"语义提示）
//! - history：跑 `history.command`（FR-31）
//! - changed_keys：从 `git show` 里**只提取键名**，绝不显示值

use std::path::Path;

use crate::model::Commit;
use crate::proc::Cmd;

pub fn dirty(workdir: &Path, rel: &str) -> bool {
    let out = Cmd::new("git")
        .cwd(workdir)
        .args(["status", "--porcelain", "--", rel])
        .timeout(std::time::Duration::from_secs(15))
        .run();
    match out {
        Ok(o) => o.ok() && !o.stdout.trim().is_empty(),
        Err(_) => false,
    }
}

/// 跑配置里的 history 命令，解析成 commit 列表
pub fn history(workdir: &Path, command: &str) -> Vec<Commit> {
    let out = Cmd::shell(command)
        .cwd(workdir)
        .timeout(std::time::Duration::from_secs(60))
        .run();
    let Ok(out) = out else { return Vec::new() };
    if !out.ok() {
        return Vec::new();
    }
    out.stdout
        .lines()
        .filter_map(|line| {
            let line = line.trim();
            if line.is_empty() {
                return None;
            }
            let (sha, subject) = line.split_once(' ').unwrap_or((line, ""));
            Some(Commit {
                sha: sha.to_string(),
                subject: subject.to_string(),
            })
        })
        .collect()
}

/// 某次提交对 sops 文件的键名影响：(新增, 删除)
pub fn changed_keys(workdir: &Path, rel: &str, sha: &str) -> (Vec<String>, Vec<String>) {
    let out = Cmd::new("git")
        .cwd(workdir)
        .args(["show", "--format=", "--unified=0", sha, "--", rel])
        .timeout(std::time::Duration::from_secs(30))
        .run();
    let Ok(out) = out else {
        return (Vec::new(), Vec::new());
    };
    if !out.ok() {
        return (Vec::new(), Vec::new());
    }
    let mut added = Vec::new();
    let mut removed = Vec::new();
    for line in out.stdout.lines() {
        if line.starts_with("+++") || line.starts_with("---") {
            continue;
        }
        let (target, body) = if let Some(b) = line.strip_prefix('+') {
            (&mut added, b)
        } else if let Some(b) = line.strip_prefix('-') {
            (&mut removed, b)
        } else {
            continue;
        };
        if let Some(name) = key_of_line(body)
            && !target.iter().any(|x: &String| x == &name)
        {
            target.push(name);
        }
    }
    (added, removed)
}

fn key_of_line(line: &str) -> Option<String> {
    if line.starts_with(' ') || line.starts_with('\t') {
        return None;
    }
    let (name, rest) = line.split_once(':')?;
    if name.is_empty() || name == "sops" || !rest.contains("ENC[") {
        return None;
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return None;
    }
    Some(name.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_key_names_only() {
        let line = "deepseek_api_key: ENC[AES256_GCM,data:abc=,type:str]";
        assert_eq!(key_of_line(line).as_deref(), Some("deepseek_api_key"));
        assert_eq!(key_of_line("  nested: ENC[x]"), None);
        assert_eq!(key_of_line("sops: ENC[x]"), None);
        assert_eq!(key_of_line("comment: nothing"), None);
    }
}
