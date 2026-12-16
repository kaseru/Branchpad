//! Theo dõi thay đổi file bằng sự kiện hệ điều hành (FSEvents trên macOS),
//! không polling. Sự kiện dồn dập (build, checkout) được gom thành một đợt.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use notify::{RecommendedWatcher, RecursiveMode, Watcher as _};

/// Một đợt thay đổi.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WatchBatch {
    /// File/thư mục trong thư mục làm việc bị đổi (đường dẫn tuyệt đối).
    pub paths: BTreeSet<PathBuf>,
    /// HEAD, index, refs... trong `.git` bị đổi.
    pub git_changed: bool,
}

impl WatchBatch {
    pub fn is_empty(&self) -> bool {
        self.paths.is_empty() && !self.git_changed
    }
}

/// Giữ watcher sống; drop là dừng theo dõi.
pub struct Watcher {
    slot: Arc<Mutex<Slot>>,
}

/// Watcher của hệ điều hành, dựng ở luồng nền.
#[derive(Default)]
struct Slot {
    inner: Option<RecommendedWatcher>,
    /// [`Watcher`] đã drop: luồng nền dựng xong thì bỏ luôn.
    dropped: bool,
}

impl Drop for Watcher {
    fn drop(&mut self) {
        // Drop watcher của hệ điều hành ngoài khoá; kênh sự kiện đóng theo, luồng gom sự kiện tự thoát.
        let inner = self.slot.lock().map(|mut s| {
            s.dropped = true;
            s.inner.take()
        });
        drop(inner);
    }
}

/// Gom sự kiện thành một đợt khi yên lặng đủ khoảng này (debounce cuối): build / checkout bắn hàng loạt sự kiện
/// chỉ tạo một lần làm mới thay vì nhiều lần.
const COALESCE: Duration = Duration::from_millis(300);
/// Nhưng sự kiện liên tục không được giữ đợt này quá lâu.
const MAX_WAIT: Duration = Duration::from_secs(2);

enum Kind {
    Ignore,
    Git,
    Work,
}

/// Sự kiện có đổi file không. inotify (Linux) báo cả lúc file chỉ được mở / đọc: `git status` mở `.git/HEAD`,
/// `.git/index`… nên coi đó là thay đổi thì mỗi lần làm mới (chạy git) lại sinh đợt làm mới mới, git chạy liên
/// tục hàng chục lần mỗi giây và giao diện giật khi gõ. Chỉ giữ `Close(Write)` (đóng sau khi ghi).
fn changes_content(kind: &notify::EventKind) -> bool {
    use notify::event::{AccessKind, AccessMode, EventKind};
    match kind {
        EventKind::Access(AccessKind::Close(AccessMode::Write)) => true,
        EventKind::Access(_) => false,
        _ => true,
    }
}

fn classify(path: &Path, workdir: &Path, git_dir: &Path) -> Kind {
    if let Ok(rel) = path.strip_prefix(git_dir) {
        let first = rel.components().next().map(|c| c.as_os_str().to_string_lossy());
        let noisy = matches!(
            first.as_deref(),
            Some("objects" | "logs" | "branchpad" | "hooks" | "lfs")
        );
        let lock = path.extension().is_some_and(|e| e == "lock");
        return if noisy || lock { Kind::Ignore } else { Kind::Git };
    }
    if let Ok(rel) = path.strip_prefix(workdir) {
        if rel.components().next().is_some_and(|c| c.as_os_str() == ".git") {
            return Kind::Ignore;
        }
        return Kind::Work;
    }
    Kind::Ignore
}

impl Watcher {
    /// Bắt đầu theo dõi `workdir` (đệ quy) và `git_dir`. `on_batch` được gọi
    /// trên luồng nền của watcher.
    ///
    /// Đăng ký theo dõi làm ở luồng nền: Linux (inotify) phải đi hết cây thư mục để đặt watch cho từng thư mục
    /// con (cả `target/`, `node_modules/`), repo lớn mất hàng trăm ms, làm ở luồng giao diện thì app treo lúc
    /// khởi động / mở repo. Lỗi đăng ký chỉ ghi ra stderr.
    pub fn start(
        workdir: &Path,
        git_dir: &Path,
        on_batch: impl Fn(WatchBatch) + Send + 'static,
    ) -> notify::Result<Self> {
        let slot = Arc::new(Mutex::new(Slot::default()));
        let (tx, rx) = mpsc::channel::<notify::Result<notify::Event>>();
        let (watch_dir, watch_git, shared) = (workdir.to_path_buf(), git_dir.to_path_buf(), slot.clone());
        let register = move || -> notify::Result<()> {
            let mut inner = notify::recommended_watcher(tx)?;
            inner.watch(&watch_dir, RecursiveMode::Recursive)?;
            if !watch_git.starts_with(&watch_dir) {
                // Worktree phụ: thư mục git nằm ngoài thư mục làm việc.
                inner.watch(&watch_git, RecursiveMode::Recursive)?;
            }
            let mut slot = shared.lock().map_err(|_| notify::Error::generic("watcher lock poisoned"))?;
            if !slot.dropped {
                slot.inner = Some(inner);
            }
            Ok(())
        };

        let workdir = workdir.to_path_buf();
        let git_dir = git_dir.to_path_buf();
        std::thread::Builder::new()
            .name("branchpad-watch".into())
            .spawn(move || {
                // Lỗi thì `tx` đã drop cùng watcher, `rx.recv()` bên dưới kết thúc ngay.
                if let Err(e) = register() {
                    eprintln!("branchpad: cannot watch file changes: {e}");
                }
                let add = |batch: &mut WatchBatch, ev: notify::Result<notify::Event>| match ev {
                    Ok(ev) if !changes_content(&ev.kind) => {}
                    Ok(ev) => {
                        for p in ev.paths {
                            match classify(&p, &workdir, &git_dir) {
                                Kind::Git => batch.git_changed = true,
                                Kind::Work => {
                                    batch.paths.insert(p);
                                }
                                Kind::Ignore => {}
                            }
                        }
                    }
                    Err(e) => eprintln!("branchpad: file watcher error: {e}"),
                };
                // recv() chờ sự kiện; kết thúc khi watcher bị drop.
                while let Ok(first) = rx.recv() {
                    let mut batch = WatchBatch::default();
                    add(&mut batch, first);
                    let deadline = std::time::Instant::now() + MAX_WAIT;
                    loop {
                        let left = deadline.saturating_duration_since(std::time::Instant::now());
                        if left.is_zero() {
                            break;
                        }
                        match rx.recv_timeout(COALESCE.min(left)) {
                            Ok(ev) => add(&mut batch, ev),
                            Err(_) => break,
                        }
                    }
                    if !batch.is_empty() {
                        on_batch(batch);
                    }
                }
            })
            .map_err(|e| notify::Error::generic(&e.to_string()))?;

        Ok(Watcher { slot })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_paths() {
        let w = Path::new("/r");
        let g = Path::new("/r/.git");
        assert!(matches!(classify(Path::new("/r/.git/HEAD"), w, g), Kind::Git));
        assert!(matches!(classify(Path::new("/r/.git/refs/heads/main"), w, g), Kind::Git));
        assert!(matches!(classify(Path::new("/r/.git/objects/ab/cd"), w, g), Kind::Ignore));
        assert!(matches!(classify(Path::new("/r/.git/index.lock"), w, g), Kind::Ignore));
        assert!(matches!(classify(Path::new("/r/src/a.rs"), w, g), Kind::Work));
    }

    #[test]
    fn reading_a_file_is_not_a_change() {
        use notify::event::{AccessKind, AccessMode, CreateKind, EventKind, ModifyKind};
        assert!(!changes_content(&EventKind::Access(AccessKind::Open(AccessMode::Any))));
        assert!(!changes_content(&EventKind::Access(AccessKind::Close(AccessMode::Read))));
        assert!(!changes_content(&EventKind::Access(AccessKind::Read)));
        assert!(changes_content(&EventKind::Access(AccessKind::Close(AccessMode::Write))));
        assert!(changes_content(&EventKind::Modify(ModifyKind::Any)));
        assert!(changes_content(&EventKind::Create(CreateKind::File)));
    }

    /// `git status` chỉ đọc `.git` thì watcher không được báo đợt nào (trước đây báo liên tục, git chạy vòng lặp).
    #[test]
    fn git_status_does_not_trigger_a_batch() {
        let dir = std::env::temp_dir().join(format!("bp-watch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // Như app gọi git (`GIT_OPTIONAL_LOCKS=0`: `git status` không ghi lại `.git/index`).
        let git = |args: &[&str]| {
            std::process::Command::new("git").arg("-C").arg(&dir).args(args).env("GIT_OPTIONAL_LOCKS", "0").output().unwrap()
        };
        git(&["init", "-q"]);
        std::fs::write(dir.join("a.txt"), "a").unwrap();
        git(&["add", "."]);
        git(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "init"]);

        let (tx, rx) = mpsc::channel();
        let _w = Watcher::start(&dir, &dir.join(".git"), move |b| {
            let _ = tx.send(b);
        })
        .unwrap();
        std::thread::sleep(Duration::from_millis(300)); // chờ luồng nền đăng ký xong
        for _ in 0..3 {
            git(&["status", "--porcelain"]);
            git(&["rev-parse", "HEAD"]);
        }
        let got = rx.recv_timeout(Duration::from_millis(800));
        assert!(got.is_err(), "đọc .git không phải thay đổi: {got:?}");

        std::fs::write(dir.join("a.txt"), "b").unwrap();
        let got = rx.recv_timeout(Duration::from_secs(3)).expect("ghi file phải báo");
        assert!(got.paths.contains(&dir.join("a.txt")));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
