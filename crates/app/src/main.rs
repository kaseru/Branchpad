//! Branchpad giao diện CPUI: git như Fork + soạn file, cho macOS. Đang chuyển từ bản GPUI
//! (`crates/app`), xem `plans/CPUI_MIGRATION_PLAN.md`.
//!
//! Dùng: `branchpad [thư mục repo...]`; không có tham số thì mở lại các repo trong cài đặt.

// Chữ trên giao diện dùng chung với bản GPUI (`crates/app/locales`).
pub mod i18n;

mod buffer;
mod chat_hooks;
mod code;
mod detail;
mod editor;
mod highlight;
mod image_view;
mod history;
mod jobs;
mod ops;
mod repo;
mod search;
mod settings_view;
mod sidebar;
mod style;
mod widgets;
mod workspace;

use std::path::PathBuf;

use cpui::{Keymap, Options};

cpui::actions! {
    /// Lệnh có phím tắt / nút / menu.
    pub enum Command {
        OpenFolder = "open_folder",
        CloseRepo = "close_repo",
        NextRepo = "next_repo",
        PrevRepo = "prev_repo",
        Refresh = "refresh",
        Fetch = "fetch",
        Pull = "pull",
        Push = "push",
        StageAll = "stage_all",
        UnstageAll = "unstage_all",
        Save = "save",
        CloseTab = "close_tab",
        ToggleEditor = "toggle_editor",
        ToggleCenter = "toggle_center",
        ToggleAgent = "toggle_agent",
        FilesTab = "files_tab",
        ChangesTab = "changes_tab",
        GitTab = "git_tab",
        FindInFiles = "find_in_files",
        QuickOpen = "quick_open",
        NewBranch = "new_branch",
        Stash = "stash",
        NewFile = "new_file",
        SaveAll = "save_all",
        Commit = "commit",
        NextTab = "next_tab",
        PrevTab = "prev_tab",
        OpenSettings = "open_settings",
        DiscardSelected = "discard_selected",
    }
}

/// Phím tắt giống bản GPUI (README).
fn keymap() -> Keymap {
    Keymap::new()
        .bind("mod-o", Command::OpenFolder)
        .bind("mod-shift-w", Command::CloseRepo)
        .bind("mod-alt-right", Command::NextRepo)
        .bind("mod-alt-left", Command::PrevRepo)
        .bind("mod-r", Command::Refresh)
        .bind("mod-alt-f", Command::Fetch)
        .bind("mod-shift-p", Command::Pull)
        .bind("mod-shift-u", Command::Push)
        .bind("mod-shift-a", Command::StageAll)
        .bind("mod-shift-z", Command::UnstageAll)
        .bind("mod-s", Command::Save)
        .bind("mod-w", Command::CloseTab)
        .bind("mod-alt-b", Command::ToggleEditor)
        .bind("mod-alt-h", Command::ToggleCenter)
        .bind("mod-4", Command::ToggleAgent)
        .bind("mod-1", Command::FilesTab)
        .bind("mod-2", Command::ChangesTab)
        .bind("mod-3", Command::GitTab)
        .bind("mod-shift-f", Command::FindInFiles)
        .bind("mod-p", Command::QuickOpen)
        .bind("mod-b", Command::NewBranch)
        .bind("mod-alt-s", Command::Stash)
        .bind("mod-n", Command::NewFile)
        .bind("mod-shift-s", Command::SaveAll)
        .bind("mod-enter", Command::Commit)
        .bind("ctrl-tab", Command::NextTab)
        .bind("ctrl-shift-tab", Command::PrevTab)
        .bind("mod-,", Command::OpenSettings)
        // Bỏ thay đổi file đang chọn ở mọi chỗ trong repo (ô nhập chữ giữ ⌘⌫ cho mình), bản GPUI `actions.rs:187`.
        .bind("mod-backspace", Command::DiscardSelected)
        .bind("ctrl-shift-d", Command::DiscardSelected)
}

/// Bản release `panic = "abort"` và đã strip: báo cáo crash của macOS chỉ còn địa chỉ trần. Ghi nội dung panic
/// (thông báo + file:dòng) vào `~/Library/Logs/Branchpad/panic.log` để biết app sập ở đâu.
fn log_panics() {
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if let Some(home) = std::env::var_os("HOME") {
            let dir = PathBuf::from(home).join("Library/Logs/Branchpad");
            let _ = std::fs::create_dir_all(&dir);
            if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("panic.log")) {
                use std::io::Write;
                let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
                let thread = std::thread::current().name().unwrap_or("?").to_string();
                let _ = writeln!(f, "[{secs}] v{} thread '{thread}': {info}", env!("CARGO_PKG_VERSION"));
            }
        }
        prev(info);
    }));
}

fn main() -> Result<(), cpui::Error> {
    log_panics();
    chat_hooks::install();
    // `--snapshot out.png [--dark]`: vẽ cửa sổ 1440×900 không cần màn hình rồi ghi PNG (soát giao diện).
    let mut args = std::env::args_os().skip(1);
    let (mut paths, mut snap, mut dark_snap) = (Vec::new(), None, false);
    while let Some(a) = args.next() {
        match a.to_str() {
            Some("--snapshot") => snap = args.next().map(PathBuf::from),
            Some("--dark") => dark_snap = true,
            _ => paths.push(PathBuf::from(a)),
        }
    }
    // Cài đặt riêng của bản CPUI nếu đã có, không thì đọc của bản GPUI (lần đầu chạy).
    let settings = branchpad_core::Settings::load_named(workspace::SETTINGS_FILE).unwrap_or_else(branchpad_core::Settings::load);
    // Như bản GPUI: "Limit to 60 FPS" (mặc định bật). Màn 120–175 Hz khi cuộn vẽ gấp 2–3 lần mà mắt gần như
    // không thấy khác; vẽ bằng CPU nên tiết kiệm đáng kể.
    if settings.limit_frame_rate {
        cpui::set_max_frame_rate(Some(60.0));
    }
    // Theme như bản GPUI: theme chọn trong Cài đặt, "system" theo sáng / tối của macOS.
    let (light, dark) = style::init(&settings.theme);
    let font = settings.ui_font_size;
    code::set_editor_font(settings.editor_font_size);
    style::set_row_h(settings.row_height);
    let (light, dark) = (style::theme(&light, font), style::theme(&dark, font));
    let mut app = workspace::Workspace::new(settings, paths);
    if let Some(out) = snap {
        // Ảnh chụp chỉ vẽ vài khung: mở repo ngay, không qua luồng nền.
        app.background = false;
        let theme = if dark_snap { dark } else { light };
        return branchpad_chat::snapshot::render_with(&mut app, 1440.0, 900.0, theme, &out, |_| false).map_err(|e| {
            eprintln!("branchpad: {e}");
            std::process::exit(1)
        });
    }
    let options = Options::new("Branchpad")
        .size(1440, 900)
        .min_size(900, 560)
        .integrated_title_bar(true)
        .themes(light, dark)
        .keymap(keymap());
    cpui::run(options, app)
}
