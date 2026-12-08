//! [Branchpad] Thanh menu của hệ điều hành (macOS) và file hệ điều hành gửi tới app (Open With, thả lên icon
//! Dock, `open -a`). Bản gốc không có: winit chỉ dựng menu app mặc định và không nhận `application:openURLs:`.

use std::path::PathBuf;
use std::sync::Mutex;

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

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn push_opened_files(paths: impl IntoIterator<Item = PathBuf>) {
    if let Ok(mut o) = OPENED.lock() {
        o.extend(paths);
    }
}
