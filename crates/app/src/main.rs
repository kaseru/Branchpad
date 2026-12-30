//! Branchpad giao diện CPUI: git như Fork + soạn file, cho macOS. Đang chuyển từ bản GPUI
//! (`crates/app`), xem `plans/CPUI_MIGRATION_PLAN.md`.
//!
//! Dùng: `branchpad [thư mục repo...]`; không có tham số thì mở lại các repo trong cài đặt.

// Chữ trên giao diện dùng chung với bản GPUI (`crates/app/locales`).
pub mod i18n;

mod buffer;
mod chat_hooks;
mod clone_view;
mod code;
mod detail;
mod editor;
mod highlight;
mod hex_view;
mod image_view;
mod history;
mod jobs;
mod ops;
mod repo;
mod search;
mod settings_view;
mod shutdown;
mod sidebar;
#[cfg(target_os = "linux")]
mod single_instance;
mod style;
mod title_buttons;
mod widgets;
mod workspace;

use std::path::PathBuf;

use cpui::{Keymap, NativeItem, NativeMenu, Options, Shortcut};

cpui::actions! {
    /// Lệnh có phím tắt / nút / menu.
    pub enum Command {
        OpenFolder = "open_folder",
        CloneRepo = "clone_repo",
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
        GotoLine = "goto_line",
        ZoomIn = "zoom_in",
        ZoomOut = "zoom_out",
        ZoomReset = "zoom_reset",
    }
}

/// Phím tắt giống bản GPUI (README).
fn keymap() -> Keymap {
    Keymap::new()
        .bind("mod-o", Command::OpenFolder)
        .bind("mod-shift-o", Command::CloneRepo)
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
        .bind("ctrl-g", Command::GotoLine)
        .bind("mod-=", Command::ZoomIn)
        .bind("mod-shift-=", Command::ZoomIn)
        .bind("mod--", Command::ZoomOut)
        .bind("mod-0", Command::ZoomReset)
        // Bỏ thay đổi file đang chọn ở mọi chỗ trong repo (ô nhập chữ giữ ⌘⌫ cho mình), bản GPUI `actions.rs:187`.
        // Ctrl+Shift+D đứng trước: thanh menu hiện và bấm phím đầu, ô nhập chữ không giữ phím này.
        .bind("ctrl-shift-d", Command::DiscardSelected)
        .bind("mod-backspace", Command::DiscardSelected)
}

/// Thanh menu macOS như bản GPUI (`actions.rs:205`). Chọn một mục = bấm phím tắt của nó: lệnh trong `keymap`
/// lấy phím từ đó, các mục sửa chữ / trình soạn dùng phím mà ô nhập / trình soạn tự xử lý.
fn menu_bar(km: &Keymap) -> Vec<NativeMenu> {
    enum M {
        Cmd(&'static str, Command),
        Key(&'static str, &'static str),
        Sep,
    }
    let menu = |title: &str, items: Vec<M>| NativeMenu {
        title: title.to_string(),
        items: items
            .into_iter()
            .filter_map(|m| match m {
                M::Cmd(t, c) => km.keys(c).next().map(|k| NativeItem::Key(t.into(), k)),
                M::Key(t, k) => Shortcut::parse(k).map(|k| NativeItem::Key(t.into(), k)),
                M::Sep => Some(NativeItem::Separator),
            })
            .collect(),
    };
    use M::*;
    let mut app = menu("Branchpad", vec![Cmd(t!("actions.app.settings"), Command::OpenSettings)]);
    app.items.extend([
        NativeItem::Separator,
        NativeItem::Hide(t!("actions.app.hide").into()),
        NativeItem::HideOthers(t!("actions.app.hide_others").into()),
        NativeItem::ShowAll(t!("actions.app.show_all").into()),
        NativeItem::Separator,
        NativeItem::Quit(t!("actions.app.quit").into()),
    ]);
    vec![
        app,
        menu(
            t!("actions.menu.file"),
            vec![
                Cmd(t!("actions.file.open_folder"), Command::OpenFolder),
                Cmd(t!("actions.file.clone"), Command::CloneRepo),
                Cmd(t!("actions.file.new_file"), Command::NewFile),
                Cmd(t!("actions.file.quick_open"), Command::QuickOpen),
                Sep,
                Cmd(t!("actions.file.save"), Command::Save),
                Cmd(t!("actions.file.save_all"), Command::SaveAll),
                Cmd(t!("actions.file.close_tab"), Command::CloseTab),
                Cmd(t!("actions.file.close_repo"), Command::CloseRepo),
            ],
        ),
        menu(
            t!("actions.menu.edit"),
            vec![
                Key(t!("actions.edit.undo"), "mod-z"),
                Key(t!("actions.edit.redo"), "mod-shift-z"),
                Sep,
                Key(t!("actions.edit.cut"), "mod-x"),
                Key(t!("actions.edit.copy"), "mod-c"),
                Key(t!("actions.edit.paste"), "mod-v"),
                Key(t!("actions.edit.select_all"), "mod-a"),
                Sep,
                Key(t!("actions.edit.find"), "mod-f"),
                Key(t!("actions.edit.toggle_word_wrap"), "alt-z"),
                Cmd(t!("actions.edit.zoom_in"), Command::ZoomIn),
                Cmd(t!("actions.edit.zoom_out"), Command::ZoomOut),
                Cmd(t!("actions.edit.zoom_reset"), Command::ZoomReset),
                Key(t!("actions.edit.duplicate_line"), "mod-shift-d"),
                Key(t!("actions.edit.delete_line"), "mod-shift-k"),
                Key(t!("actions.edit.move_line_up"), "alt-up"),
                Key(t!("actions.edit.move_line_down"), "alt-down"),
                Sep,
                Cmd(t!("actions.edit.find_in_files"), Command::FindInFiles),
                Cmd(t!("actions.edit.goto_line"), Command::GotoLine),
                Key(t!("actions.edit.toggle_comment"), "mod-/"),
            ],
        ),
        menu(
            "Git",
            vec![
                Cmd("Commit", Command::Commit),
                Cmd(t!("actions.git.stage_all"), Command::StageAll),
                Cmd(t!("actions.git.unstage_all"), Command::UnstageAll),
                Cmd(t!("actions.git.discard_selected"), Command::DiscardSelected),
                Key(t!("actions.git.select_all_changes"), "mod-a"),
                Sep,
                Cmd(t!("actions.git.new_branch"), Command::NewBranch),
                Cmd(t!("actions.git.stash"), Command::Stash),
                Sep,
                Cmd("Fetch", Command::Fetch),
                Cmd("Pull", Command::Pull),
                Cmd("Push", Command::Push),
                Sep,
                Cmd(t!("actions.git.refresh"), Command::Refresh),
            ],
        ),
        menu(
            t!("actions.menu.view"),
            vec![
                Cmd(t!("actions.view.toggle_editor"), Command::ToggleEditor),
                Cmd(t!("actions.view.toggle_center"), Command::ToggleCenter),
                Cmd(t!("actions.view.files_tab"), Command::FilesTab),
                Cmd(t!("actions.view.changes_tab"), Command::ChangesTab),
                Cmd(t!("actions.view.git_tab"), Command::GitTab),
                Cmd(t!("actions.view.toggle_agent"), Command::ToggleAgent),
                Cmd(t!("actions.view.next_repo"), Command::NextRepo),
                Cmd(t!("actions.view.previous_repo"), Command::PrevRepo),
            ],
        ),
    ]
}

/// Chạy từ Terminal (`branchpad .`, bản GPUI `main.rs:22`): chạy lại app ở tiến trình riêng tách khỏi terminal
/// để terminal dùng tiếp được và ssh không bao giờ hỏi mật khẩu trên terminal. Trả về `true` khi đã tách.
fn detach_from_terminal(args: &[std::ffi::OsString]) -> bool {
    use std::io::IsTerminal;
    if std::env::var_os("BRANCHPAD_FOREGROUND").is_some() || !std::io::stdin().is_terminal() {
        return false;
    }
    let Ok(exe) = std::env::current_exe() else { return false };
    let mut cmd = std::process::Command::new(exe);
    cmd.args(args)
        .env("BRANCHPAD_FOREGROUND", "1")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    match cmd.spawn() {
        Ok(_) => true,
        Err(e) => {
            eprintln!("branchpad: cannot detach from terminal: {e}");
            false
        }
    }
}

/// Bản release `panic = "abort"` và đã strip: báo cáo crash của macOS chỉ còn địa chỉ trần. Ghi nội dung panic
/// (thông báo + file:dòng) vào `~/Library/Logs/Branchpad/panic.log` để biết app sập ở đâu. Linux ghi vào
/// `$XDG_STATE_HOME/branchpad/panic.log` (mặc định `~/.local/state/branchpad`).
fn panic_log_dir() -> Option<PathBuf> {
    if cfg!(target_os = "macos") {
        return std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library/Logs/Branchpad"));
    }
    let state = std::env::var_os("XDG_STATE_HOME").filter(|s| !s.is_empty()).map(PathBuf::from);
    state.or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state"))).map(|d| d.join("branchpad"))
}

/// Ghi nội dung panic vào `panic_log_dir()/panic.log`.
fn log_panics() {
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if let Some(dir) = panic_log_dir() {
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
    let all: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    let mut args = all.iter().cloned();
    let (mut paths, mut snap, mut dark_snap) = (Vec::new(), None, false);
    while let Some(a) = args.next() {
        match a.to_str() {
            Some("--snapshot") => snap = args.next().map(PathBuf::from),
            Some("--dark") => dark_snap = true,
            _ => paths.push(PathBuf::from(a)),
        }
    }
    // Đường dẫn tuyệt đối: tiến trình nhận (đang chạy hoặc tách khỏi terminal) có thư mục hiện tại khác.
    let paths: Vec<PathBuf> = paths.into_iter().map(|p| std::path::absolute(&p).unwrap_or(p)).collect();
    // Linux: app đang chạy thì gửi đường dẫn (và token kích hoạt của desktop) sang cho nó rồi thoát, không mở cửa
    // sổ thứ hai. Token phải có cửa sổ dùng, không thì GNOME hiện con trỏ "đang mở" tới khi hết giờ chờ.
    #[cfg(target_os = "linux")]
    let activation = single_instance::take_activation_token();
    #[cfg(target_os = "linux")]
    if snap.is_none() && single_instance::forward(&paths, activation.as_deref()) {
        return Ok(());
    }
    if snap.is_none() && detach_from_terminal(&all) {
        return Ok(());
    }
    #[cfg(target_os = "linux")]
    if snap.is_none() {
        single_instance::listen();
        if let Some(token) = activation {
            cpui::set_activation_token(token);
        }
    }
    // Thư mục mở thành tab repo; file mở trong trình soạn (của repo chứa nó, không thì repo đang chọn) như
    // file hệ điều hành gửi tới, để repo của lần trước vẫn được mở lại.
    let (paths, files): (Vec<PathBuf>, Vec<PathBuf>) = paths.into_iter().partition(|p| !p.is_file());
    cpui::open_files(files);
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
    style::set_mono_font(&settings.mono_font);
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
    let keymap = keymap();
    cpui::set_menu_bar(menu_bar(&keymap));
    let mut options = Options::new("Branchpad")
        .size(1440, 900)
        .min_size(900, 560)
        .integrated_title_bar(true)
        // Linux: bỏ thanh tiêu đề của hệ thống; thanh tab repo kéo được cửa sổ, mép cửa sổ kéo để đổi cỡ.
        .decorations(!cfg!(target_os = "linux"))
        .themes(light, dark)
        .keymap(keymap);
    // Các font chữ đều chọn được trong Cài đặt (trình soạn).
    style::add_mono_fonts(&mut options.fonts);
    cpui::run(options, app)
}
