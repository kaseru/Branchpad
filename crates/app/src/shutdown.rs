//! Hẹn tắt máy khi AI chạy xong: bấm nút nguồn trên thanh tab repo lúc AI đang chạy, khi mọi repo hết AI chạy
//! (kể cả chờ cấp quyền) thì đếm ngược [`COUNTDOWN`] rồi tắt máy. Trong lúc đếm có hộp hỏi để huỷ / tắt ngay;
//! AI chạy lại giữa chừng thì thôi đếm và chờ tiếp.
//!
//! Lệnh tắt máy: macOS `osascript` nhờ System Events (lần đầu macOS hỏi quyền Automation), Linux `systemctl
//! poweroff` (logind cho phép người dùng đang ngồi máy). Đặt `BRANCHPAD_SHUTDOWN_CMD` để thay bằng lệnh `sh -c` khác.

use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

/// Thời gian đếm ngược từ lúc AI xong tới lúc tắt máy.
pub const COUNTDOWN: Duration = Duration::from_secs(60);

/// Việc cần làm ở khung hình này.
#[derive(Debug, PartialEq)]
pub enum Step {
    /// Chưa hẹn, hoặc AI còn chạy.
    Wait,
    /// AI đã xong, còn bấy nhiêu giây nữa thì tắt máy.
    Counting(u64),
    /// Hết giờ: tắt máy.
    Fire,
}

#[derive(Default)]
pub struct AutoShutdown {
    /// Đã hẹn tắt máy.
    pub armed: bool,
    /// Lúc AI xong (đang đếm ngược).
    idle_since: Option<Instant>,
    /// Hộp đếm ngược đã mở.
    pub dialog_opened: bool,
    /// Lệnh tắt máy đang chạy ở luồng nền.
    pub pending: Option<Receiver<Result<(), String>>>,
}

impl AutoShutdown {
    /// Bật / tắt hẹn giờ.
    pub fn toggle(&mut self) {
        if self.armed {
            self.cancel();
        } else {
            self.armed = true;
        }
    }

    pub fn cancel(&mut self) {
        self.armed = false;
        self.idle_since = None;
    }

    /// Tiến trạng thái theo việc AI còn chạy không.
    pub fn step(&mut self, ai_running: bool, now: Instant) -> Step {
        if !self.armed || ai_running {
            self.idle_since = None;
            return Step::Wait;
        }
        let since = *self.idle_since.get_or_insert(now);
        match COUNTDOWN.checked_sub(now.saturating_duration_since(since)) {
            Some(left) if !left.is_zero() => Step::Counting(left.as_secs_f64().ceil() as u64),
            _ => {
                self.cancel();
                Step::Fire
            }
        }
    }

    /// Chạy lệnh tắt máy ở luồng nền (lệnh có thể chờ người dùng cấp quyền); kết quả về qua `pending`.
    pub fn fire(&mut self) {
        self.cancel();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(power_off());
        });
        self.pending = Some(rx);
    }
}

fn command() -> std::process::Command {
    if let Some(cmd) = std::env::var_os("BRANCHPAD_SHUTDOWN_CMD") {
        let mut c = std::process::Command::new("sh");
        c.arg("-c").arg(cmd);
        return c;
    }
    if cfg!(target_os = "macos") {
        let mut c = std::process::Command::new("osascript");
        c.args(["-e", "tell application \"System Events\" to shut down"]);
        c
    } else {
        let mut c = std::process::Command::new("systemctl");
        c.arg("poweroff");
        c
    }
}

/// Tắt máy. Test không bao giờ chạy lệnh thật.
fn power_off() -> Result<(), String> {
    if cfg!(test) {
        return Ok(());
    }
    let out = command().stdin(std::process::Stdio::null()).output().map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(())
    } else {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(if err.is_empty() { out.status.to_string() } else { err })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_down_only_after_ai_finishes() {
        let t0 = Instant::now();
        let mut s = AutoShutdown::default();
        assert_eq!(s.step(false, t0), Step::Wait, "chưa hẹn thì không làm gì");
        s.toggle();
        assert_eq!(s.step(true, t0), Step::Wait, "AI còn chạy");
        assert_eq!(s.step(false, t0), Step::Counting(60));
        assert_eq!(s.step(false, t0 + Duration::from_millis(30_500)), Step::Counting(30));
        // AI chạy lại giữa chừng: thôi đếm, xong lần nữa thì đếm lại từ đầu.
        assert_eq!(s.step(true, t0 + Duration::from_secs(40)), Step::Wait);
        let t1 = t0 + Duration::from_secs(50);
        assert_eq!(s.step(false, t1), Step::Counting(60));
        assert_eq!(s.step(false, t1 + COUNTDOWN), Step::Fire);
        assert!(!s.armed, "tắt một lần rồi thôi hẹn");
        assert_eq!(s.step(false, t1 + COUNTDOWN * 2), Step::Wait);
    }

    #[test]
    fn toggle_cancels() {
        let t0 = Instant::now();
        let mut s = AutoShutdown::default();
        s.toggle();
        assert_eq!(s.step(false, t0), Step::Counting(60));
        s.toggle();
        assert!(!s.armed);
        assert_eq!(s.step(false, t0 + COUNTDOWN), Step::Wait);
    }
}
