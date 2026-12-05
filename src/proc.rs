//! 子进程执行（C3：四个不透明接口都靠它）。
//!
//! 两条不变量在这里落实：
//! - INV-10：子进程环境只白名单传递；
//! - INV-2：值/词只走 stdin，永不进 argv（argv 由调用方保证，这里不提供"值进 argv"的入口）。

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// INV-10：允许从父进程继承的变量。
const ALLOW_ENV: &[&str] = &[
    "PATH",
    "HOME",
    "USER",
    "LOGNAME",
    "SHELL",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "TERM",
    "TZ",
    "TMPDIR",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
    "XDG_CACHE_HOME",
    "XDG_RUNTIME_DIR",
    // 剪贴板（wl-copy / xclip）要的显示相关变量；不含任何密钥
    "WAYLAND_DISPLAY",
    "DISPLAY",
    "XAUTHORITY",
    "NIX_PATH",
    "NIX_REMOTE",
    "NIX_USER_CONF_FILES",
];

#[derive(Clone, Debug, Default)]
pub struct Cmd {
    pub program: String,
    pub args: Vec<String>,
    pub cwd: Option<PathBuf>,
    pub stdin: Option<Vec<u8>>,
    pub env: Vec<(String, String)>,
    pub timeout: Option<Duration>,
}

#[derive(Clone, Debug, Default)]
pub struct Out {
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub dur: Duration,
    pub timed_out: bool,
}

impl Out {
    pub fn ok(&self) -> bool {
        self.code == Some(0) && !self.timed_out
    }

    /// stderr 尾 n 行
    pub fn stderr_tail(&self, n: usize) -> Vec<String> {
        tail_lines(&self.stderr, n)
    }

    pub fn summary(&self) -> String {
        match (self.timed_out, self.code) {
            (true, _) => "超时被杀".to_string(),
            (false, Some(0)) => "ok".to_string(),
            (false, Some(c)) => format!("退出码 {c}"),
            (false, None) => "被信号终止".to_string(),
        }
    }
}

pub fn tail_lines(s: &str, n: usize) -> Vec<String> {
    let mut v: Vec<String> = s.lines().map(|l| l.to_string()).collect();
    if v.len() > n {
        v = v.split_off(v.len() - n);
    }
    v
}

impl Cmd {
    pub fn new(program: impl Into<String>) -> Self {
        Cmd {
            program: program.into(),
            ..Default::default()
        }
    }

    pub fn arg(mut self, a: impl Into<String>) -> Self {
        self.args.push(a.into());
        self
    }

    pub fn args<I, S>(mut self, it: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.args.extend(it.into_iter().map(Into::into));
        self
    }

    /// 用 `sh -c` 跑一段 shell（配置里的不透明命令就是这种）
    pub fn shell(script: &str) -> Self {
        Cmd::new("sh").arg("-c").arg(script)
    }

    pub fn cwd(mut self, p: impl AsRef<Path>) -> Self {
        self.cwd = Some(p.as_ref().to_path_buf());
        self
    }

    pub fn stdin(mut self, data: impl Into<Vec<u8>>) -> Self {
        self.stdin = Some(data.into());
        self
    }

    pub fn env(mut self, k: impl Into<String>, v: impl Into<String>) -> Self {
        self.env.push((k.into(), v.into()));
        self
    }

    pub fn timeout(mut self, d: Duration) -> Self {
        self.timeout = Some(d);
        self
    }

    pub fn argv(&self) -> Vec<String> {
        let mut v = vec![self.program.clone()];
        v.extend(self.args.iter().cloned());
        v
    }

    fn build(&self) -> Command {
        let mut c = Command::new(&self.program);
        c.args(&self.args);
        c.env_clear();
        for k in ALLOW_ENV {
            if let Some(v) = std::env::var_os(k) {
                c.env(k, v);
            }
        }
        for (k, v) in &self.env {
            c.env(k, v);
        }
        if let Some(dir) = &self.cwd {
            c.current_dir(dir);
        }
        c
    }

    pub fn run(&self) -> std::io::Result<Out> {
        let start = Instant::now();
        let mut c = self.build();
        c.stdout(Stdio::piped()).stderr(Stdio::piped());
        c.stdin(if self.stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        });
        let mut child = c.spawn()?;
        if let Some(data) = &self.stdin
            && let Some(mut si) = child.stdin.take()
        {
            // 子进程不读了就忽略 EPIPE
            let _ = si.write_all(data);
        }
        let (out, timed_out) = wait_with_timeout(child, self.timeout);
        let mut o = out;
        o.dur = start.elapsed();
        o.timed_out = timed_out;
        Ok(o)
    }

    /// 让子进程直接占用终端（激活时用：先挂起 TUI）
    pub fn run_interactive(&self) -> std::io::Result<Out> {
        let start = Instant::now();
        let mut c = self.build();
        c.stdin(Stdio::inherit())
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit());
        let mut child = c.spawn()?;
        let status = child.wait()?;
        Ok(Out {
            code: status.code(),
            dur: start.elapsed(),
            ..Default::default()
        })
    }
}

fn wait_with_timeout(mut child: Child, timeout: Option<Duration>) -> (Out, bool) {
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let mut o = Out {
                    code: status.code(),
                    ..Default::default()
                };
                if let Some(mut so) = child.stdout.take() {
                    let mut buf = String::new();
                    use std::io::Read;
                    let _ = so.read_to_string(&mut buf);
                    o.stdout = buf;
                }
                if let Some(mut se) = child.stderr.take() {
                    let mut buf = String::new();
                    use std::io::Read;
                    let _ = se.read_to_string(&mut buf);
                    o.stderr = buf;
                }
                return (o, false);
            }
            Ok(None) => {}
            Err(_) => {
                let _ = child.kill();
                return (Out::default(), false);
            }
        }
        if let Some(t) = timeout
            && start.elapsed() > t
        {
            let _ = child.kill();
            let _ = child.wait();
            return (Out::default(), true);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// PATH 里找可执行文件（不引 which crate）
pub fn which(prog: &str) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        let cand = dir.join(prog);
        if let Ok(m) = std::fs::metadata(&cand)
            && m.is_file()
            && m.permissions().mode() & 0o111 != 0
        {
            return Some(cand);
        }
    }
    None
}

/// 挂起 TUI 后跑的长命令：输出同时打到终端、并保留最后 `keep` 行（FR-22）
pub fn run_streaming_stream(cmd: &Cmd, keep: usize) -> std::io::Result<(Out, Vec<String>)> {
    use std::io::{BufRead, BufReader};
    use std::sync::{Arc, Mutex};

    let start = Instant::now();
    let mut c = cmd.build();
    c.stdin(Stdio::inherit())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = c.spawn()?;

    let buf: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let mut readers = Vec::new();
    for (pipe, is_err) in [
        (
            child
                .stdout
                .take()
                .map(|p| Box::new(p) as Box<dyn std::io::Read + Send>),
            false,
        ),
        (
            child
                .stderr
                .take()
                .map(|p| Box::new(p) as Box<dyn std::io::Read + Send>),
            true,
        ),
    ] {
        let Some(pipe) = pipe else { continue };
        let buf = Arc::clone(&buf);
        readers.push(std::thread::spawn(move || {
            let reader = BufReader::new(pipe);
            for line in reader.lines() {
                let Ok(line) = line else { break };
                if is_err {
                    eprintln!("{line}");
                } else {
                    println!("{line}");
                }
                let mut b = buf.lock().unwrap();
                b.push(line);
                if b.len() > 4000 {
                    b.remove(0);
                }
            }
        }));
    }
    let status = child.wait()?;
    for r in readers {
        let _ = r.join();
    }
    let lines = buf.lock().unwrap().clone();
    let tail = if lines.len() > keep {
        lines[lines.len() - keep..].to_vec()
    } else {
        lines
    };
    Ok((
        Out {
            code: status.code(),
            dur: start.elapsed(),
            ..Default::default()
        },
        tail,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_command_captures_stdout() {
        let o = Cmd::shell("printf hi").run().unwrap();
        assert_eq!(o.stdout, "hi");
        assert!(o.ok());
    }

    #[test]
    fn stderr_and_code() {
        let o = Cmd::shell("echo boom >&2; exit 3").run().unwrap();
        assert_eq!(o.code, Some(3));
        assert!(!o.ok());
        assert_eq!(o.stderr_tail(5), vec!["boom"]);
    }

    #[test]
    fn stdin_is_not_in_argv() {
        let c = Cmd::shell("cat").stdin("secret".as_bytes().to_vec());
        assert!(!c.argv().iter().any(|a| a.contains("secret")));
        let o = c.run().unwrap();
        assert_eq!(o.stdout, "secret");
    }

    #[test]
    fn env_is_whitelisted() {
        // 临时塞一个不该泄漏的变量
        unsafe { std::env::set_var("LAZYSOP_TEST_LEAK", "1") };
        let o = Cmd::shell("env").run().unwrap();
        assert!(!o.stdout.contains("LAZYSOP_TEST_LEAK"));
        unsafe { std::env::remove_var("LAZYSOP_TEST_LEAK") };
    }

    #[test]
    fn timeout_kills() {
        let o = Cmd::shell("sleep 5")
            .timeout(Duration::from_millis(120))
            .run()
            .unwrap();
        assert!(o.timed_out);
    }
}
