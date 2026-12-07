//! git：只做"读"。
//!
//! 唯一用途：判断 sops 文件有没有未提交的改动（状态区那个 `git dirty`），
//! 提醒"文件改过了，可能还没激活"。历史面板已经删掉，所以这里只有这一件事。

use std::path::Path;

use crate::proc::Cmd;

/// 工作区有没有任何改动（包括未跟踪文件）。`c` 用它决定要不要提交。
pub fn has_changes(workdir: &Path) -> bool {
    let out = Cmd::new("git")
        .cwd(workdir)
        .args(["status", "--porcelain"])
        .timeout(std::time::Duration::from_secs(15))
        .run();
    match out {
        Ok(o) => o.ok() && !o.stdout.trim().is_empty(),
        Err(_) => false,
    }
}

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

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_repo(tag: &str) -> Option<std::path::PathBuf> {
        crate::proc::which("git")?;
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("lazysop-git-{tag}-{nanos}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).ok()?;
        crate::proc::Cmd::new("git")
            .cwd(&dir)
            .args(["init", "-q", "."])
            .run()
            .ok()?;
        Some(dir)
    }

    fn commit(dir: &std::path::Path) {
        let _ = crate::proc::Cmd::new("git")
            .cwd(dir)
            .args(["add", "-A"])
            .run();
        let _ = crate::proc::Cmd::new("git")
            .cwd(dir)
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "commit",
                "-qm",
                "init",
            ])
            .run();
    }

    #[test]
    fn has_changes_sees_untracked_and_modified() {
        let Some(dir) = temp_repo("changes") else {
            return;
        };
        assert!(!has_changes(&dir), "空仓库应该是 clean");
        std::fs::write(dir.join("new.txt"), "x").unwrap();
        assert!(has_changes(&dir), "未跟踪文件也算改动");
        commit(&dir);
        assert!(!has_changes(&dir), "提交后应该 clean");
        std::fs::write(dir.join("new.txt"), "y").unwrap();
        assert!(has_changes(&dir), "修改也算改动");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dirty_tracks_uncommitted_changes() {
        let Some(dir) = temp_repo("dirty") else {
            return;
        };
        std::fs::write(dir.join("s.yaml"), "a: ENC[x]\n").unwrap();
        commit(&dir);
        assert!(!dirty(&dir, "s.yaml"), "刚提交应该是 clean");

        std::fs::write(dir.join("s.yaml"), "a: ENC[y]\n").unwrap();
        assert!(dirty(&dir, "s.yaml"), "改了文件应该是 dirty");
        assert!(!dirty(&dir, "other.yaml"), "别的文件不受影响");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
