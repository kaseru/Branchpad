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
        if self.busy.is_some() {
            return false;
        }
        self.busy = Some(busy);
        let (repo, tx, waker) = (repo.clone(), self.tx.clone(), self.waker.clone());
        std::thread::spawn(move || {
            let result = f(&repo);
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
