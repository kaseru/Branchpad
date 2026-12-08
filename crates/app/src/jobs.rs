//! Việc git chạy lâu (fetch / pull / push / checkout / commit…) ở thread nền: xong thì gửi kết quả về
//! và đánh thức giao diện (`Waker`). Mỗi tab repo chạy một việc một lúc.

use std::sync::mpsc::{self, Receiver, Sender};

use branchpad_core::git::Repo;
use cpui::Waker;

pub struct Done {
    /// Thông báo khi thành công.
    pub ok_text: String,
    pub result: Result<(), String>,
    /// Việc làm đổi lịch sử (commit, pull, checkout…): tải lại danh sách commit.
    pub history_changed: bool,
}

pub struct Jobs {
    tx: Sender<Done>,
    rx: Receiver<Done>,
    waker: Waker,
    /// Việc đang chạy (chữ hiện trên thanh trên).
    pub busy: Option<String>,
}

impl Jobs {
    pub fn new(waker: Waker) -> Self {
        let (tx, rx) = mpsc::channel();
        Self { tx, rx, waker, busy: None }
    }

    /// Chạy `f` ở thread nền với bản sao của `repo`. Đang có việc thì bỏ qua (trả `false`).
    pub fn run(
        &mut self,
        repo: &Repo,
        busy: String,
        ok_text: String,
        history_changed: bool,
        f: impl FnOnce(&Repo) -> Result<(), String> + Send + 'static,
    ) -> bool {
        self.run_text(repo, busy, history_changed, move |r| f(r).map(|()| ok_text))
    }

    /// Như [`Jobs::run`], thông báo khi thành công do việc trả về (vd. tên file vừa tạo).
    pub fn run_text(
        &mut self,
        repo: &Repo,
        busy: String,
        history_changed: bool,
        f: impl FnOnce(&Repo) -> Result<String, String> + Send + 'static,
    ) -> bool {
        if self.busy.is_some() {
            return false;
        }
        self.busy = Some(busy);
        let (repo, tx, waker) = (repo.clone(), self.tx.clone(), self.waker.clone());
        std::thread::spawn(move || {
            let (ok_text, result) = match f(&repo) {
                Ok(text) => (text, Ok(())),
                Err(e) => (String::new(), Err(e)),
            };
            let _ = tx.send(Done { ok_text, result, history_changed });
            waker.wake();
        });
        true
    }

    /// Việc đã xong từ lần trước.
    pub fn finished(&mut self) -> Vec<Done> {
        let done: Vec<Done> = self.rx.try_iter().collect();
        if !done.is_empty() {
            self.busy = None;
        }
        done
    }
}

/// Đọc git ở luồng nền (lịch sử, chi tiết commit, diff…) để giao diện không đứng chờ: mỗi lần gọi một thread,
/// kết quả gửi về kèm thông tin để bên nhận tự bỏ kết quả cũ (người dùng đã chọn cái khác).
pub struct Loader<T> {
    tx: Sender<T>,
    rx: Receiver<T>,
    waker: Option<Waker>,
}

impl<T: Send + 'static> Default for Loader<T> {
    fn default() -> Self {
        let (tx, rx) = mpsc::channel();
        Self { tx, rx, waker: None }
    }
}

impl<T: Send + 'static> Loader<T> {
    /// Đánh thức giao diện khi có kết quả (chưa đặt thì kết quả chờ tới khung hình sau).
    pub fn set_waker(&mut self, waker: Waker) {
        self.waker = Some(waker);
    }

    pub fn spawn(&self, repo: &Repo, f: impl FnOnce(&Repo) -> T + Send + 'static) {
        let (repo, tx, waker) = (repo.clone(), self.tx.clone(), self.waker.clone());
        std::thread::spawn(move || {
            let _ = tx.send(f(&repo));
            if let Some(w) = waker {
                w.wake();
            }
        });
    }

    /// Các kết quả đã về từ lần trước.
    pub fn results(&self) -> Vec<T> {
        self.rx.try_iter().collect()
    }
}
