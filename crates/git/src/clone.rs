//! Clone repo từ URL: báo tiến độ theo dòng `--progress` của git, huỷ được giữa chừng.

use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};

use crate::runner::{base_command, batch_ssh_command, GitError, Result};

/// Số dòng stderr cuối giữ lại để báo lỗi.
const ERROR_LINES: usize = 20;

/// Một mốc tiến độ, vd. `Receiving objects` 45 %.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CloneProgress {
    pub phase: String,
    pub percent: u8,
}

#[derive(Default)]
struct CancelState {
    /// Tiến trình git đang chạy; `None` khi chưa chạy hoặc đã xong (không gửi tín hiệu nhầm pid dùng lại).
    pid: Option<u32>,
    cancelled: bool,
}

/// Tay cầm để dừng một lần clone từ luồng khác.
#[derive(Clone, Default)]
pub struct CloneCancel(Arc<Mutex<CancelState>>);

impl CloneCancel {
    /// Dừng git; git tự xoá thư mục clone dở khi nhận SIGTERM.
    pub fn cancel(&self) {
        let mut s = self.lock();
        s.cancelled = true;
        if let Some(pid) = s.pid {
            terminate(pid);
        }
    }

    pub fn is_cancelled(&self) -> bool {
        self.lock().cancelled
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, CancelState> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// Clone `url` vào `dest` (chưa có, hoặc là thư mục trống). Chặn tới khi xong nên gọi ở luồng nền.
pub fn clone_repo(url: &str, dest: &Path, cancel: &CloneCancel, mut on_progress: impl FnMut(CloneProgress)) -> Result<()> {
    let parent = dest.parent().ok_or_else(|| GitError::Invalid("invalid destination folder".into()))?;
    std::fs::create_dir_all(parent)?;
    // git không tự dọn được khi bị tắt cưỡng bức (Windows): chỉ xoá thư mục do chính lần clone này tạo.
    let existed = dest.exists();
    let mut cmd = base_command(parent);
    if let Some(ssh) = batch_ssh_command(parent) {
        cmd.env("GIT_SSH_COMMAND", ssh);
    }
    // `--`: URL bắt đầu bằng `-` không thành tuỳ chọn của git.
    cmd.args(["clone", "--progress", "--", url]).arg(dest).stdout(Stdio::null()).stderr(Stdio::piped());
    // Nhóm tiến trình riêng để dừng được cả ssh / index-pack.
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let mut child = {
        let mut s = cancel.lock();
        if s.cancelled {
            return Err(GitError::Invalid("cancelled".into()));
        }
        let child = cmd.spawn().map_err(GitError::Spawn)?;
        s.pid = Some(child.id());
        child
    };
    let mut errors: Vec<String> = Vec::new();
    if let Some(mut stderr) = child.stderr.take() {
        let mut take = |line: &[u8]| {
            let line = String::from_utf8_lossy(line);
            let line = line.trim();
            if let Some(p) = parse_progress(line) {
                on_progress(p);
            } else if !line.is_empty() && !line.starts_with("Cloning into") && !line.starts_with("remote: Enumerating") {
                if errors.len() == ERROR_LINES {
                    errors.remove(0);
                }
                errors.push(line.to_string());
            }
        };
        // git ghi đè dòng tiến độ bằng `\r`, chỉ xuống dòng khi xong một bước.
        let (mut buf, mut line) = ([0u8; 4096], Vec::new());
        loop {
            match stderr.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    for &b in &buf[..n] {
                        if b == b'\r' || b == b'\n' {
                            take(&line);
                            line.clear();
                        } else {
                            line.push(b);
                        }
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
        take(&line);
    }
    // Bỏ pid trước khi `wait` thu hồi nó.
    cancel.lock().pid = None;
    let status = child.wait().map_err(GitError::Spawn)?;
    if status.success() {
        return Ok(());
    }
    if cfg!(windows) && cancel.is_cancelled() && !existed {
        let _ = std::fs::remove_dir_all(dest);
    }
    Err(GitError::Failed { command: "clone".into(), code: status.code(), stderr: errors.join("\n") })
}

/// `Receiving objects:  45% (9/20), 1.2 MiB | …` thành (bước, phần trăm).
fn parse_progress(line: &str) -> Option<CloneProgress> {
    let (head, _) = line.split_once("% (")?;
    let (phase, percent) = head.rsplit_once(':')?;
    let percent = percent.trim().parse::<u8>().ok()?.min(100);
    let phase = phase.trim().trim_start_matches("remote:").trim().to_string();
    Some(CloneProgress { phase, percent })
}

/// Tên thư mục git tự đặt khi clone `url` (`git@host:team/app.git` thành `app`).
pub fn clone_dir_name(url: &str) -> Option<String> {
    let url = url.trim().trim_end_matches(['/', '\\']);
    let url = url.strip_suffix("/.git").unwrap_or(url);
    // Chỉ có máy chủ, chưa có đường dẫn repo.
    if url.split_once("://").is_some_and(|(_, rest)| !rest.contains('/')) {
        return None;
    }
    let name = url.rsplit(['/', '\\', ':']).next()?;
    let name = name.strip_suffix(".git").unwrap_or(name);
    (!name.is_empty() && name != "." && name != "..").then(|| name.to_string())
}

/// Chữ trong clipboard có giống URL repo git không (để điền sẵn).
pub fn looks_like_repo_url(text: &str) -> bool {
    let text = text.trim();
    if text.is_empty() || text.len() > 500 || text.contains(char::is_whitespace) {
        return false;
    }
    if text.starts_with("ssh://") || text.starts_with("git://") || (text.starts_with("git@") && text.contains(':')) {
        return true;
    }
    let Some(rest) = text.strip_prefix("https://").or_else(|| text.strip_prefix("http://")) else { return false };
    let mut parts = rest.trim_end_matches('/').split('/');
    let host = parts.next().unwrap_or_default();
    text.ends_with(".git") || (["github.com", "gitlab.com", "bitbucket.org"].contains(&host) && parts.count() == 2)
}

#[cfg(unix)]
fn terminate(pid: u32) {
    let _ = Command::new("/bin/kill").args(["-s", "TERM", "--", &format!("-{pid}")]).stdout(Stdio::null()).stderr(Stdio::null()).status();
}

#[cfg(windows)]
fn terminate(pid: u32) {
    let _ = Command::new("taskkill").args(["/T", "/F", "/PID", &pid.to_string()]).stdout(Stdio::null()).stderr(Stdio::null()).status();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("bp-clone-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn dir_names() {
        for (url, want) in [
            ("https://github.com/team/app.git", Some("app")),
            ("https://github.com/team/app/", Some("app")),
            ("git@github.com:team/app.git", Some("app")),
            ("git@host:app", Some("app")),
            ("/srv/git/app/.git", Some("app")),
            ("https://github.com", None),
            ("https://github.com/", None),
            ("", None),
        ] {
            assert_eq!(clone_dir_name(url).as_deref(), want, "{url}");
        }
    }

    #[test]
    fn repo_urls() {
        for url in ["https://github.com/team/app", "https://git.example.com/a/b/c.git", "git@github.com:a/b.git", "ssh://git@h/x"] {
            assert!(looks_like_repo_url(url), "{url}");
        }
        for text in ["", "hello", "https://example.com/page", "https://github.com/a/b/issues/3", "git@x y:z"] {
            assert!(!looks_like_repo_url(text), "{text}");
        }
    }

    #[test]
    fn progress_lines() {
        let p = parse_progress("Receiving objects:  45% (9/20), 1.20 MiB | 2.00 MiB/s").unwrap();
        assert_eq!((p.phase.as_str(), p.percent), ("Receiving objects", 45));
        let p = parse_progress("remote: Compressing objects: 100% (5/5), done.").unwrap();
        assert_eq!((p.phase.as_str(), p.percent), ("Compressing objects", 100));
        assert_eq!(parse_progress("fatal: repository 'x' not found"), None);
    }

    #[test]
    fn clones_and_reports_errors() {
        let base = temp("run");
        let src = base.join("src");
        std::fs::create_dir_all(&src).unwrap();
        let git = |args: &[&str]| assert!(Command::new("git").arg("-C").arg(&src).args(args).status().unwrap().success());
        git(&["init", "-q"]);
        std::fs::write(src.join("a.txt"), "a\n").unwrap();
        git(&["add", "."]);
        git(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "init"]);
        let url = format!("file://{}", src.display());
        // Thư mục cha chưa có thì tạo.
        let dest = base.join("new/parent/copy");
        let mut seen = Vec::new();
        clone_repo(&url, &dest, &CloneCancel::default(), |p| seen.push(p)).unwrap();
        assert!(dest.join("a.txt").is_file());
        assert!(seen.iter().any(|p| p.percent == 100), "{seen:?}");
        // Thư mục đích có sẵn nội dung: báo lỗi, giữ nguyên nội dung.
        assert!(clone_repo(&url, &dest, &CloneCancel::default(), |_| {}).is_err());
        assert!(dest.join("a.txt").is_file());
        // URL sai: lỗi của git, không để lại thư mục.
        let bad = base.join("bad");
        let e = clone_repo(&format!("{url}-missing"), &bad, &CloneCancel::default(), |_| {}).unwrap_err().to_string();
        assert!(e.contains("src-missing") && !e.contains("Cloning into"), "{e}");
        assert!(!bad.exists());
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Huỷ khi máy chủ không trả lời: dừng ngay và không để lại thư mục dở.
    #[cfg(unix)]
    #[test]
    fn cancel_stops_git() {
        let base = temp("cancel");
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("git://127.0.0.1:{}/x.git", server.local_addr().unwrap().port());
        let (dest, cancel) = (base.join("x"), CloneCancel::default());
        let worker = {
            let (dest, cancel) = (dest.clone(), cancel.clone());
            std::thread::spawn(move || clone_repo(&url, &dest, &cancel, |_| {}))
        };
        // git đã nối tới máy chủ (đang chờ trả lời) mới huỷ.
        let conn = server.accept().unwrap();
        let start = std::time::Instant::now();
        cancel.cancel();
        assert!(worker.join().unwrap().is_err());
        assert!(start.elapsed() < std::time::Duration::from_secs(10));
        assert!(!dest.exists());
        drop(conn);
        let _ = std::fs::remove_dir_all(&base);
    }
}
