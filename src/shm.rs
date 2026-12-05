//! INV-6：临时文件只允许落在 `/dev/shm`，权限 0600，用后 shred -u。

use std::io::Write;
use std::path::{Path, PathBuf};

pub fn default_dir() -> PathBuf {
    PathBuf::from("/dev/shm/lazysop")
}

/// 确保目录存在（0700）并返回它
pub fn ensure_dir(dir: &Path) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    // 目录也收紧权限，别让别人看到文件名
    let _ = std::fs::set_permissions(dir, std::os::unix::fs::PermissionsExt::from_mode(0o700));
    Ok(dir.to_path_buf())
}

/// 目录是否在 /dev/shm 下（INV-6 的机器可验证断言）
pub fn is_shm(path: &Path) -> bool {
    path.canonicalize()
        .map(|p| p.starts_with("/dev/shm"))
        .unwrap_or_else(|_| path.starts_with("/dev/shm"))
}

static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn unique_name(dir: &Path, prefix: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    dir.join(format!("{prefix}-{}-{ts}-{n}", std::process::id()))
}

/// 写一个私有文件（0600），返回路径。拒绝写到 /dev/shm 之外（C4）。
pub fn write_private(dir: &Path, prefix: &str, data: &[u8]) -> std::io::Result<PathBuf> {
    ensure_dir(dir)?;
    if !is_shm(dir) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            format!("拒绝把明文写到 {}：只允许 /dev/shm（C4）", dir.display()),
        ));
    }
    let path = unique_name(dir, prefix);
    let mut f = std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode_0600()
        .open(&path)?;
    f.write_all(data)?;
    f.flush()?;
    Ok(path)
}

/// 用后销毁：先 `shred -u`，不行就覆盖再删。
pub fn shred(path: &Path) {
    if !path.exists() {
        return;
    }
    let ok = crate::proc::Cmd::new("shred")
        .arg("-u")
        .arg("-z")
        .arg(path.to_string_lossy().to_string())
        .run()
        .map(|o| o.ok())
        .unwrap_or(false);
    if !ok || path.exists() {
        if let Ok(meta) = std::fs::metadata(path) {
            let zeros = vec![0u8; meta.len().max(1) as usize];
            let _ = std::fs::write(path, zeros);
        }
        let _ = std::fs::remove_file(path);
    }
}

/// 把目录里我们自己建的东西全销毁（退出/panic 时用）
pub fn cleanup(dir: &Path) {
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            let p = e.path();
            if p.is_file() {
                shred(&p);
            }
        }
    }
}

trait Mode0600 {
    fn mode_0600(&mut self) -> &mut std::fs::OpenOptions;
}

impl Mode0600 for std::fs::OpenOptions {
    fn mode_0600(&mut self) -> &mut std::fs::OpenOptions {
        use std::os::unix::fs::OpenOptionsExt;
        self.mode(0o600)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_0600_in_shm() {
        let dir = PathBuf::from("/dev/shm/lazysop-test");
        let p = write_private(&dir, "t", b"secret").unwrap();
        assert!(p.to_string_lossy().starts_with("/dev/shm"));
        let mode =
            std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(&p).unwrap().permissions());
        assert_eq!(mode & 0o777, 0o600);
        assert_eq!(std::fs::read(&p).unwrap(), b"secret");
        shred(&p);
        assert!(!p.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn refuses_non_shm_paths() {
        let dir = PathBuf::from("/tmp/lazysop-should-fail");
        assert!(write_private(&dir, "t", b"x").is_err());
    }
}
