//! Linux: chỉ một tiến trình Branchpad. Mở file / thư mục khi app đang chạy (Open With của trình quản lý file,
//! `branchpad file` trong terminal, bấm icon lần nữa) thì gửi đường dẫn sang tiến trình đang chạy qua socket
//! Unix rồi thoát, như macOS gửi `application:openURLs:` cho app đang mở. File mở trong trình soạn của repo
//! chứa nó (không thuộc repo nào thì mở ở repo đang chọn), không mở cửa sổ mới.

use std::io::{Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

/// Tiến trình khác vừa gửi tới: đưa cửa sổ lên trước.
static FOCUS: AtomicBool = AtomicBool::new(false);

fn socket_path() -> PathBuf {
    let dir = std::env::var_os("XDG_RUNTIME_DIR").filter(|d| !d.is_empty()).map(PathBuf::from);
    match dir {
        Some(dir) => dir.join("branchpad.sock"),
        None => {
            let user = std::env::var("USER").unwrap_or_default();
            std::env::temp_dir().join(format!("branchpad-{user}.sock"))
        }
    }
}

/// Có tiến trình đang chạy thì gửi `paths` (đường dẫn tuyệt đối, mỗi dòng một cái) cho nó, trả về `true`.
pub fn forward(paths: &[PathBuf]) -> bool {
    forward_to(&socket_path(), paths)
}

fn forward_to(socket: &Path, paths: &[PathBuf]) -> bool {
    let Ok(mut stream) = UnixStream::connect(socket) else { return false };
    let mut msg = String::new();
    for p in paths {
        msg.push_str(&p.to_string_lossy());
        msg.push('\n');
    }
    stream.write_all(msg.as_bytes()).is_ok()
}

/// Nhận đường dẫn từ các tiến trình mở sau: đưa vào [`cpui::open_files`] (workspace mở chúng ở khung sau).
pub fn listen() {
    listen_on(socket_path());
}

fn listen_on(path: PathBuf) {
    // Socket còn sót từ lần chạy trước (app tắt đột ngột): không ai nghe nên `forward` đã thất bại, xoá đi.
    let _ = std::fs::remove_file(&path);
    let listener = match UnixListener::bind(&path) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("branchpad: cannot listen on {}: {e}", path.display());
            return;
        }
    };
    std::thread::Builder::new()
        .name("single-instance".into())
        .spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let mut msg = String::new();
                if stream.read_to_string(&mut msg).is_err() {
                    continue;
                }
                FOCUS.store(true, Ordering::Relaxed);
                cpui::open_files(msg.lines().filter(|l| !l.is_empty()).map(PathBuf::from));
            }
        })
        .ok();
}

/// Có tiến trình khác vừa gửi tới (kể cả không kèm file) thì `true` một lần.
pub fn take_focus_request() -> bool {
    FOCUS.swap(false, Ordering::Relaxed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forwards_paths_to_running_instance() {
        let dir = std::env::temp_dir().join(format!("branchpad-si-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let sock = dir.join("branchpad.sock");
        assert!(!forward_to(&sock, &[PathBuf::from("/a")]), "chưa ai nghe thì không gửi được");
        // Socket sót lại (file còn, không ai nghe) vẫn nghe lại được.
        std::fs::write(&sock, "").unwrap();
        listen_on(sock.clone());
        let sent = [PathBuf::from("/tmp/x y.txt"), PathBuf::from("/home/u/repo")];
        assert!(forward_to(&sock, &sent));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let mut got = Vec::new();
        while got.len() < 2 && std::time::Instant::now() < deadline {
            got.extend(cpui::take_opened_files());
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(got, sent);
        assert!(take_focus_request());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
