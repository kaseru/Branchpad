//! [Branchpad] Thanh menu của hệ điều hành (macOS) và file hệ điều hành gửi tới app (Open With, thả lên icon
//! Dock, `open -a`). Bản gốc không có: winit chỉ dựng menu app mặc định và không nhận `application:openURLs:`.

use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use crate::input::Shortcut;

/// Một menu trên thanh menu: tên và các mục.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeMenu {
    /// Tên menu.
    pub title: String,
    /// Các mục, theo thứ tự.
    pub items: Vec<NativeItem>,
}

/// Một mục của [`NativeMenu`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NativeItem {
    /// Chọn mục = bấm phím tắt này trong cửa sổ đang dùng (phím hiện cạnh tên mục).
    Key(String, Shortcut),
    /// Đường kẻ ngăn.
    Separator,
    /// Ẩn app (⌘H).
    Hide(String),
    /// Ẩn các app khác (⌥⌘H).
    HideOthers(String),
    /// Hiện mọi app.
    ShowAll(String),
    /// Thoát (⌘Q): hỏi app như khi đóng cửa sổ ([`App::close_requested`](crate::App::close_requested)).
    Quit(String),
}

static MENUS: Mutex<Vec<NativeMenu>> = Mutex::new(Vec::new());
static OPENED: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
/// Đánh thức vòng sự kiện khi có file mới (đặt trong [`run`](crate::run)).
static WAKE: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();

/// Đặt thanh menu (macOS; nơi khác bỏ qua). Gọi trước [`run`](crate::run).
///
/// Menu đầu là menu app: AppKit tự xử lý phím tắt của nó (⌘Q, ⌘H…). Các menu sau chỉ hiện phím tắt, phím bấm
/// vẫn vào cửa sổ như thường, nên ô nhập chữ vẫn giữ ⌘C / ⌘V / ⌘A… của mình; chọn mục bằng chuột thì như bấm
/// phím tắt của mục trong cửa sổ đang dùng.
pub fn set_menu_bar(menus: Vec<NativeMenu>) {
    if let Ok(mut m) = MENUS.lock() {
        *m = menus;
    }
}

pub(crate) fn take_menu_bar() -> Vec<NativeMenu> {
    MENUS.lock().map(|mut m| std::mem::take(&mut *m)).unwrap_or_default()
}

/// Các file / thư mục macOS gửi tới app từ lần gọi trước: "Open With", thả lên icon Dock, `open -a App path`.
/// App được đánh thức khi có file mới.
pub fn take_opened_files() -> Vec<PathBuf> {
    OPENED.lock().map(|mut o| std::mem::take(&mut *o)).unwrap_or_default()
}

/// Gửi file tới app như hệ điều hành gửi (vd. Linux: tiến trình `branchpad file` thứ hai chuyển file sang
/// tiến trình đang chạy): vào hàng chờ của [`take_opened_files`] rồi đánh thức app. Gọi được từ luồng bất kỳ,
/// cả trước [`run`](crate::run) (khung đầu sẽ nhận).
pub fn open_files(paths: impl IntoIterator<Item = PathBuf>) {
    push_opened_files(paths);
    if let Some(wake) = WAKE.get() {
        wake();
    }
}

/// [Branchpad] Token kích hoạt của lần mở app / mở file gần nhất (Linux: `XDG_ACTIVATION_TOKEN` trên Wayland,
/// `DESKTOP_STARTUP_ID` trên X11) mà launcher (GNOME Shell, trình quản lý file, portal) cấp cho tiến trình mới.
static ACTIVATION: Mutex<Option<String>> = Mutex::new(None);

/// [Branchpad] Giao token kích hoạt của desktop (Linux) cho app: cửa sổ chính tạo sau đó dùng nó để nhận focus,
/// tạo rồi thì lần [`Ui::focus_window`](crate::Ui::focus_window) tới dùng nó. Desktop hiện con trỏ "đang mở" từ
/// lúc cấp token tới khi một cửa sổ dùng nó (hoặc hết giờ chờ, ~15 giây trên GNOME); token không ai dùng thì
/// con trỏ xoay mãi. Tiến trình thứ hai chỉ chuyển file sang tiến trình đang chạy thì gửi kèm token của nó rồi
/// tiến trình đang chạy gọi hàm này. Gọi được từ luồng bất kỳ. Nơi khác Linux bỏ qua.
pub fn set_activation_token(token: String) {
    if let Ok(mut t) = ACTIVATION.lock() {
        *t = Some(token).filter(|t| !t.is_empty());
    }
}

#[cfg_attr(
    not(all(unix, not(any(target_vendor = "apple", target_os = "android")))),
    allow(dead_code)
)]
pub(crate) fn take_activation_token() -> Option<String> {
    ACTIVATION.lock().ok().and_then(|mut t| t.take())
}

pub(crate) fn set_open_files_waker(wake: impl Fn() + Send + Sync + 'static) {
    let _ = WAKE.set(Box::new(wake));
}

pub(crate) fn push_opened_files(paths: impl IntoIterator<Item = PathBuf>) {
    if let Ok(mut o) = OPENED.lock() {
        o.extend(paths);
    }
}
