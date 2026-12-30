//! Cửa sổ chính: mỗi repo một tab. Bản CPUI chỉ đọc cài đặt của Branchpad (không ghi đè, để chạy
//! song song với bản GPUI); repo đang mở chỉ nhớ trong phiên chạy.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc, Mutex};

use branchpad_core::Settings;
use cpui::{App, FileDialog, IconName, Rect, Ui};

use crate::repo::{Preload, RepoTab};
use crate::style::{self, BAR_H, XS};
use crate::widgets::{fit, font, font_xs, icon_v, tab_close, text_v, CLOSE_HIT};
use crate::{t, Command};

/// File cài đặt riêng của bản CPUI (xem `save_state`).
pub const SETTINGS_FILE: &str = "settings-cpui.json";

/// Số luồng nạp repo cùng lúc (mỗi luồng chạy lần lượt vài lệnh `git`).
const LOAD_WORKERS: usize = 4;

/// Repo được mở ở luồng nền: (thứ tự, đường dẫn đã yêu cầu, các repo tìm thấy và kết quả mở từng cái).
type Loaded = (usize, PathBuf, Vec<(PathBuf, Result<Preload, String>)>);

/// Tab repo đang được kéo (chỉ số) để đổi thứ tự.
struct TabDrag(usize);

pub struct Workspace {
    settings: Settings,
    /// Bề rộng chữ tên tab repo đo ở khung trước (tên, đang chọn) để tab vừa khít tên.
    tab_text_w: HashMap<(String, bool), f32>,
    /// Tab đã cuộn tới lần trước (chọn tab khác / mở thêm repo thì cuộn dải tab tới tab đang chọn).
    revealed_tab: Option<(usize, usize)>,
    /// Màn Cài đặt (⌘,).
    settings_view: crate::settings_view::SettingsView,
    /// Repo chờ mở ở khung hình đầu (cần `Waker`).
    pending: Vec<PathBuf>,
    pub tabs: Vec<RepoTab>,
    /// Tab chờ xác nhận đóng (chỉ số, đã mở hộp hỏi).
    closing: Option<(usize, bool)>,
    /// Đang hỏi trước khi tắt app vì AI còn chạy (đã mở hộp hỏi chưa).
    quitting: Option<bool>,
    /// Đã đồng ý tắt dù AI còn chạy: lần hỏi đóng sau không chặn nữa.
    quit_confirmed: bool,
    /// Repo đang chọn lúc tắt app (chọn lại sau khi mở hết).
    restore_active: Option<PathBuf>,
    /// Lần kiểm tra lưu gần nhất và nội dung đã lưu (chỉ ghi khi đổi).
    saved_at: Option<std::time::Instant>,
    saved_json: String,
    /// Đã phóng to cửa sổ lúc mở app.
    maximized: bool,
    active: usize,
    errors: Vec<String>,
    /// Mở repo ở luồng nền (app thật). Test và `--snapshot` mở ngay trong khung hình đầu.
    pub background: bool,
    /// Repo đang nạp ở luồng nền: thứ tự -> đường dẫn đã yêu cầu.
    loading: HashMap<usize, PathBuf>,
    /// Thứ tự của từng tab (theo `workdir`), để tab nạp xong trước / sau vẫn đứng đúng chỗ như lúc tắt app.
    rank: HashMap<PathBuf, usize>,
    next_rank: usize,
    /// Repo có thứ tự nhỏ hơn số này là repo mở lại lúc khởi động (nạp xong không tự chọn).
    boot_end: usize,
    loaded_tx: mpsc::Sender<Loaded>,
    loaded_rx: mpsc::Receiver<Loaded>,
    /// File thả vào cửa sổ / mở từ Dock chờ repo chứa nó nạp xong để mở trong trình soạn.
    pending_files: Vec<PathBuf>,
    /// Tab repo đang có tab khác kéo qua (vẽ vạch chỗ thả), theo khung trước.
    tab_drop_hint: Option<usize>,
    /// Tab repo có chuột ở nút đóng (vẽ nền nhạt cho nút).
    tab_close_hover: Option<usize>,
    /// Nút cửa sổ (Linux) đang trỏ chuột ở khung trước.
    title_hover: Option<crate::title_buttons::TitleButton>,
    /// Hẹn tắt máy khi AI chạy xong (nút nguồn trên thanh tab repo).
    shutdown: crate::shutdown::AutoShutdown,
    /// Hộp clone repo và các lần clone đang chạy.
    pub clone_view: crate::clone_view::CloneView,
}

impl Workspace {
    pub fn new(settings: Settings, args: Vec<PathBuf>) -> Self {
        let pending = if args.is_empty() { settings.repos.clone() } else { args };
        let restore_active = settings.active_repo.clone();
        let (loaded_tx, loaded_rx) = mpsc::channel();
        Self {
            settings,
            settings_view: Default::default(),
            tab_text_w: HashMap::new(),
            revealed_tab: None,
            pending,
            tabs: Vec::new(),
            closing: None,
            quitting: None,
            quit_confirmed: false,
            active: 0,
            errors: Vec::new(),
            restore_active,
            saved_at: None,
            saved_json: String::new(),
            maximized: false,
            background: !cfg!(test),
            loading: HashMap::new(),
            rank: HashMap::new(),
            next_rank: 0,
            boot_end: 0,
            loaded_tx,
            loaded_rx,
            pending_files: Vec::new(),
            tab_drop_hint: None,
            tab_close_hover: None,
            title_hover: None,
            shutdown: Default::default(),
            clone_view: Default::default(),
        }
    }

    /// Mở các repo: nạp ở luồng nền (repo cần chọn trước tiên), xong thì thành tab ở `poll_loaded`.
    pub fn open_all(&mut self, ui: &mut Ui<'_>, paths: Vec<PathBuf>) {
        let mut jobs: VecDeque<(usize, PathBuf)> = VecDeque::new();
        for path in paths {
            let path = path.canonicalize().unwrap_or(path);
            let rank = self.next_rank;
            self.next_rank += 1;
            if !self.background {
                // Đang chờ chọn lại repo cũ thì các repo khác không tự chọn.
                let select = self.restore_active.is_none();
                for (path, result) in Preload::load_folder(&path, &self.settings.repo_state) {
                    self.install(ui, rank, path, result, select);
                }
                continue;
            }
            // Repo được chọn lúc tắt app nạp trước, để hiện ra sớm nhất.
            if self.restore_active.as_deref() == Some(path.as_path()) {
                jobs.push_front((rank, path.clone()));
            } else {
                jobs.push_back((rank, path.clone()));
            }
            self.loading.insert(rank, path);
        }
        if jobs.is_empty() {
            return;
        }
        let workers = jobs.len().min(LOAD_WORKERS);
        let jobs = Arc::new(Mutex::new(jobs));
        let saved = Arc::new(self.settings.repo_state.clone());
        for _ in 0..workers {
            let (jobs, saved, tx, waker) = (jobs.clone(), saved.clone(), self.loaded_tx.clone(), ui.waker());
            std::thread::spawn(move || loop {
                let Some((rank, path)) = jobs.lock().ok().and_then(|mut j| j.pop_front()) else { break };
                let result = Preload::load_folder(&path, &saved);
                if tx.send((rank, path, result)).is_err() {
                    break;
                }
                waker.wake();
            });
        }
    }

    pub fn open(&mut self, ui: &mut Ui<'_>, path: PathBuf) {
        self.open_all(ui, vec![path]);
    }

    /// Nhận các repo đã nạp xong ở luồng nền.
    fn poll_loaded(&mut self, ui: &mut Ui<'_>) {
        while let Ok((rank, _, results)) = self.loaded_rx.try_recv() {
            self.loading.remove(&rank);
            // Mở lúc khởi động thì chỉ chọn repo đã chọn lúc tắt app; mở thêm sau đó thì chọn luôn.
            let select = rank >= self.boot_end;
            for (path, result) in results {
                self.install(ui, rank, path, result, select);
            }
        }
        if self.restore_active.is_some() && !self.restoring() {
            self.restore_active = None;
        }
    }

    /// Đang mở lại các repo lúc khởi động mà repo cần chọn chưa xong.
    fn restoring(&self) -> bool {
        self.restore_active.as_ref().is_some_and(|a| self.loading.values().any(|p| p == a))
    }

    fn install(&mut self, ui: &mut Ui<'_>, rank: usize, path: PathBuf, result: Result<Preload, String>, select: bool) {
        let pre = match result {
            Ok(pre) => pre,
            // Báo đúng lý do mở không được (bản GPUI `workspace.open_failed`).
            Err(e) => {
                self.errors.push(t!("workspace.open_failed", errors = format!("{}: {e}", path.display())));
                return;
            }
        };
        let tab = RepoTab::from_preload(pre, &self.settings, ui.waker());
        let restore = self.restore_active.as_deref() == Some(path.as_path()) || self.restore_active.as_deref() == Some(tab.workdir());
        if let Some(i) = self.tabs.iter().position(|t| t.workdir() == tab.workdir()) {
            if select || restore {
                self.active = i;
            }
            return;
        }
        // Chèn theo thứ tự đã yêu cầu (các luồng nạp xong không theo thứ tự); các repo của cùng một thư mục
        // đứng theo thứ tự tìm thấy.
        let i = self.tabs.iter().take_while(|t| self.rank.get(t.workdir()).is_some_and(|&r| r <= rank)).count();
        self.rank.insert(tab.workdir().to_path_buf(), rank);
        self.tabs.insert(i, tab);
        if select || restore || self.tabs.len() == 1 {
            self.active = i;
        } else if i <= self.active {
            self.active += 1;
        }
        if restore {
            self.restore_active = None;
        }
    }

    /// Tab repo chứa `path` (repo sâu nhất nếu lồng nhau).
    fn tab_for(&self, path: &Path) -> Option<usize> {
        (self.tabs.iter().enumerate()).filter(|(_, t)| path.starts_with(t.workdir())).max_by_key(|(_, t)| t.workdir().as_os_str().len()).map(|(i, _)| i)
    }

    /// Kéo thả từ Finder / mở từ Dock (bản GPUI `workspace.rs:341`): thư mục mở thành tab repo, file mở trong
    /// trình soạn của repo chứa nó (chưa mở thì mở repo đó trước; không thuộc repo nào thì mở ở repo đang chọn).
    pub fn open_dropped(&mut self, ui: &mut Ui<'_>, paths: &[PathBuf]) {
        self.errors.clear();
        for path in paths {
            let path = path.canonicalize().unwrap_or_else(|_| path.clone());
            if path.is_dir() {
                self.open(ui, path);
                continue;
            }
            if self.tab_for(&path).is_none() {
                let parent = path.parent().map(Path::to_path_buf).unwrap_or_default();
                match branchpad_core::git::Repo::open(&parent) {
                    Ok(repo) => self.open(ui, repo.workdir().to_path_buf()),
                    // Chưa có tab nào để mở file vào: mở thư mục chứa nó như thư mục thường.
                    Err(_) if self.tabs.is_empty() && self.loading.is_empty() => self.open(ui, parent),
                    Err(_) => {}
                }
            }
            self.pending_files.push(path);
        }
        self.place_files();
    }

    /// Mở các file chờ trong tab repo chứa chúng; repo chưa nạp xong thì chờ.
    fn place_files(&mut self) {
        let waiting = !self.loading.is_empty();
        for path in std::mem::take(&mut self.pending_files) {
            let fallback = (!waiting && self.active < self.tabs.len()).then_some(self.active);
            match self.tab_for(&path).or(fallback) {
                Some(i) => {
                    self.active = i;
                    self.tabs[i].open_in_editor(&path);
                }
                None if waiting => self.pending_files.push(path),
                None => {}
            }
        }
    }

    /// Kéo tab repo `from` thả vào chỗ tab `to` (bản GPUI `move_tab`); repo đang chọn vẫn là repo cũ.
    fn move_tab(&mut self, from: usize, to: usize) {
        if from == to || from >= self.tabs.len() || to >= self.tabs.len() {
            return;
        }
        let tab = self.tabs.remove(from);
        self.tabs.insert(to, tab);
        self.active = if self.active == from {
            to
        } else if from < self.active && to >= self.active {
            self.active - 1
        } else if from > self.active && to <= self.active {
            self.active + 1
        } else {
            self.active
        };
        // Thứ tự mới là thứ tự nạp lại lần sau.
        for (r, t) in self.tabs.iter().enumerate() {
            self.rank.insert(t.workdir().to_path_buf(), r);
        }
    }

    fn handle_actions(&mut self, ui: &mut Ui<'_>) {
        if ui.action(Command::OpenSettings) {
            self.settings_view.want_open = true;
        }
        if ui.action(Command::OpenFolder) {
            ui.show_file_dialog("open", FileDialog::open_folder().title(t!("workspace.open_folder.prompt")));
        }
        if let Some(paths) = ui.file_dialog_result("open").map(<[PathBuf]>::to_vec) {
            for p in paths {
                self.open(ui, p);
            }
        }
        if ui.action(Command::CloneRepo) {
            let parent = self.clone_parent();
            self.clone_view.open(ui, &parent);
        }
        if let Some(parent) = self.clone_view.dialog(ui) {
            self.settings.clone_dir = Some(parent);
        }
        for path in self.clone_view.poll() {
            self.open(ui, path);
        }
        // Mở worktree / repo khác từ một tab (menu worktree).
        let requested: Vec<PathBuf> = self.tabs.iter_mut().flat_map(|t| t.open_requests.drain(..)).collect();
        for p in requested {
            self.open(ui, p);
        }
        // Cmd+= / Cmd+- / Cmd+0: cỡ chữ trình soạn cho mọi tab của mọi repo, lưu vào Cài đặt (bản GPUI
        // `workspace.rs:774`), bấm ở đâu cũng được.
        let size = self.settings.editor_font_size;
        for (cmd, next) in [(Command::ZoomIn, size + 1.0), (Command::ZoomOut, size - 1.0), (Command::ZoomReset, 14.0)] {
            if ui.action(cmd) {
                self.settings.editor_font_size = next.clamp(9.0, 40.0);
                self.apply_settings(ui, crate::settings_view::Changes { editor_font: true, ..Default::default() });
            }
        }
        let n = self.tabs.len();
        if n > 0 {
            if ui.action(Command::NextRepo) {
                self.active = (self.active + 1) % n;
            }
            if ui.action(Command::PrevRepo) {
                self.active = (self.active + n - 1) % n;
            }
            if ui.action(Command::CloseRepo) {
                self.ask_close(self.active);
            }
        }
    }

    /// Thư mục cha điền sẵn khi clone: của lần clone trước, không thì cạnh repo đang chọn, không thì thư mục nhà.
    fn clone_parent(&self) -> PathBuf {
        let beside = || self.tabs.get(self.active).and_then(|t| t.workdir().parent()).map(Path::to_path_buf);
        self.settings.clone_dir.clone().or_else(beside).or_else(std::env::home_dir).unwrap_or_default()
    }

    /// Đóng tab repo: luôn hỏi trước (như bản GPUI); còn file chưa lưu thì cảnh báo đỏ.
    fn ask_close(&mut self, i: usize) {
        if i < self.tabs.len() {
            self.closing = Some((i, false));
        }
    }

    fn close_dialog(&mut self, ui: &mut Ui<'_>) {
        let Some((i, opened)) = self.closing else { return };
        let Some(tab) = self.tabs.get(i) else {
            self.closing = None;
            return;
        };
        if !opened {
            ui.open_dialog("close-repo");
            self.closing = Some((i, true));
        }
        let name = tab.name().to_string();
        let unsaved = tab.editor.tabs.iter().any(|t| t.dirty());
        let (title, detail) = if unsaved {
            (t!("workspace.close.unsaved_title", name = &name), t!("workspace.close.unsaved_detail").to_string())
        } else {
            (t!("workspace.close.title", name = &name), t!("workspace.close.detail").to_string())
        };
        let dialog = ui.alert_dialog("close-repo", title).description(detail).confirm(t!("common.close"));
        let dialog = if unsaved { dialog.danger() } else { dialog };
        if dialog.confirmed() {
            self.closing = None;
            self.close(i);
        } else if opened && !ui.is_dialog_open("close-repo") {
            self.closing = None;
        }
    }

    /// Tên các repo có AI đang chạy (kể cả đang chờ cho phép dùng công cụ).
    fn running_ai(&self) -> Vec<String> {
        self.tabs.iter().filter(|t| t.ai_running() || t.ai_waiting()).map(|t| t.name().to_string()).collect()
    }

    /// Tắt app (nút đóng cửa sổ, Cmd+Q, Dock) khi AI còn chạy: hỏi trước, đồng ý thì tắt hẳn.
    fn quit_dialog(&mut self, ui: &mut Ui<'_>) {
        let Some(opened) = self.quitting else { return };
        let running = self.running_ai();
        if running.is_empty() {
            // AI chạy xong trong lúc đang hỏi: thôi hỏi, người dùng đóng lại sẽ tắt ngay.
            self.quitting = None;
            ui.close_dialog("quit-ai");
            return;
        }
        if !opened {
            ui.open_dialog("quit-ai");
            self.quitting = Some(true);
        }
        let dialog = ui
            .alert_dialog("quit-ai", t!("workspace.quit_ai.title"))
            .description(t!("workspace.quit_ai.detail", repos = running.join(", ")))
            .confirm(t!("workspace.quit_ai.confirm"))
            .danger();
        if dialog.confirmed() {
            self.quitting = None;
            self.quit_confirmed = true;
            // Lưu ngay (bình thường lưu cách quãng 0,5 giây) để mở lại app còn đủ repo / trạng thái.
            self.saved_at = None;
            self.save_state();
            ui.quit();
        } else if opened && !ui.is_dialog_open("quit-ai") {
            self.quitting = None;
        }
    }

    /// Hẹn tắt máy: AI xong hết thì mở hộp đếm ngược (Huỷ / Tắt ngay), hết giờ thì tắt máy.
    fn shutdown_dialog(&mut self, ui: &mut Ui<'_>) {
        use crate::shutdown::Step;
        const ID: &str = "auto-shutdown";
        if let Some(rx) = &self.shutdown.pending {
            match rx.try_recv() {
                Ok(result) => {
                    self.shutdown.pending = None;
                    if let Err(e) = result {
                        self.quit_confirmed = false;
                        self.errors.push(t!("workspace.shutdown.failed", error = e));
                    }
                }
                Err(mpsc::TryRecvError::Empty) => ui.request_repaint_after(std::time::Duration::from_millis(200)),
                Err(mpsc::TryRecvError::Disconnected) => self.shutdown.pending = None,
            }
        }
        let running = !self.running_ai().is_empty();
        let opened = self.shutdown.dialog_opened;
        let left = match self.shutdown.step(running, std::time::Instant::now()) {
            Step::Counting(left) => left,
            step => {
                if opened {
                    self.shutdown.dialog_opened = false;
                    ui.close_dialog(ID);
                }
                if step == Step::Fire {
                    self.power_off();
                }
                return;
            }
        };
        if !opened {
            ui.open_dialog(ID);
            self.shutdown.dialog_opened = true;
        }
        ui.request_repaint_after(std::time::Duration::from_millis(250));
        let unsaved = self.tabs.iter().flat_map(|t| t.editor.tabs.iter()).filter(|t| t.dirty()).count();
        let mut detail = t!("workspace.shutdown.detail").to_string();
        if unsaved > 0 {
            detail = format!("{detail}\n\n{}", t!("workspace.shutdown.unsaved", count = unsaved));
        }
        let dialog = ui
            .alert_dialog(ID, t!("workspace.shutdown.title", seconds = left))
            .description(detail)
            .cancel(t!("common.cancel"))
            .confirm(t!("workspace.shutdown.confirm"))
            .danger();
        if dialog.confirmed() {
            self.shutdown.dialog_opened = false;
            self.power_off();
        } else if opened && !ui.is_dialog_open(ID) {
            // Bấm Huỷ / Esc: thôi hẹn.
            self.shutdown.dialog_opened = false;
            self.shutdown.cancel();
        }
    }

    /// Lưu trạng thái ngay rồi chạy lệnh tắt máy (lỗi thì báo ở dải lỗi, app vẫn mở).
    fn power_off(&mut self) {
        self.saved_at = None;
        self.save_state();
        // Hệ điều hành xin đóng app lúc tắt máy: không hỏi lại.
        self.quit_confirmed = true;
        self.shutdown.fire();
    }

    /// Ghi repo đang mở, repo đang chọn và trạng thái từng repo vào `settings-cpui.json` khi có thay đổi
    /// (kiểm tra tối đa 2 lần / giây). File riêng để chạy song song với bản GPUI không ghi đè nhau.
    fn save_state(&mut self) {
        // Đang mở lại repo lúc khởi động: chưa lưu, kẻo danh sách repo thiếu các repo chưa nạp xong.
        // Test không được ghi đè cài đặt thật.
        if cfg!(test) || !self.loading.is_empty() || std::env::var_os("BRANCHPAD_DEMO").is_some() || self.saved_at.is_some_and(|t| t.elapsed() < std::time::Duration::from_millis(500)) {
            return;
        }
        self.saved_at = Some(std::time::Instant::now());
        let mut s = self.settings.clone();
        s.repos = self.tabs.iter().map(|t| t.workdir().to_path_buf()).collect();
        s.active = self.active;
        s.active_repo = self.tabs.get(self.active).map(|t| t.workdir().to_path_buf());
        for t in &self.tabs {
            s.repo_state.insert(t.workdir().to_path_buf(), t.saved_state());
        }
        let json = serde_json::to_string(&s).unwrap_or_default();
        if json != self.saved_json {
            match s.save_named(SETTINGS_FILE) {
                Ok(()) => self.saved_json = json,
                Err(e) => eprintln!("branchpad: cannot save settings: {e}"),
            }
        }
    }

    fn close(&mut self, i: usize) {
        if i < self.tabs.len() {
            self.tabs.remove(i);
        }
        if self.active >= self.tabs.len() {
            self.active = self.tabs.len().saturating_sub(1);
        }
    }

    /// Thanh tab repo (bản GPUI `workspace.rs:819`): cao 38, chừa chỗ nút cửa sổ macOS, phần trống kéo cửa sổ.
    /// Linux không có thanh tiêu đề hệ thống (cửa sổ không viền) nên chỉ chừa lề như mép phải.
    fn tab_bar(&mut self, ui: &mut Ui<'_>) {
        let p = style::pal(ui);
        let left = ui.title_bar_insets().left;
        // Linux: nút cửa sổ tự vẽ như Chrome, đặt theo phía trong cài đặt hệ thống.
        let buttons = crate::title_buttons::layout();
        let inset = if cfg!(target_os = "macos") {
            left.max(78.0)
        } else if buttons.left.is_empty() {
            left.max(12.0)
        } else {
            4.0
        };
        let right_pad = if buttons.right.is_empty() { 12.0 } else { 4.0 };
        let mut hover = self.title_hover;
        let mut pressed = None;
        let mut select = None;
        let mut close = None;
        let mut moved = None;
        let mut drop_hint = None;
        let hint = self.tab_drop_hint;
        let close_hover = self.tab_close_hover;
        let mut x_hover = None;
        // Repo có AI đang chạy: vòng xoay ở chỗ chấm báo, cần vẽ lại liên tục cho nó quay.
        let spin = branchpad_chat::icons::spin_angle();
        if self.tabs.iter().any(|t| t.ai_running()) {
            ui.request_repaint_after(std::time::Duration::from_millis(33));
        }
        // Như VS Code: tab rộng vừa đủ tên (không cắt chữ), nhiều tab thì dải tab cuộn ngang (lăn chuột / vuốt
        // trackpad); tab đang chọn nổi hơn: vạch màu nhấn trên đầu, nền sáng hơn, chữ to và đậm hơn.
        let reveal = self.revealed_tab != Some((self.active, self.tabs.len()));
        let mut measured: Vec<((String, bool), f32)> = Vec::new();
        ui.row().w_fill().h(BAR_H).pl(inset).pr(right_pad).items_center().bg(p.tab_bar).drag_window().children(|ui| {
            if !buttons.left.is_empty() {
                pressed = crate::title_buttons::row(ui, &buttons.left, &mut hover);
                ui.row().w(6).children(|_| {});
            }
            // Nút Cài đặt nằm ngoài dải cuộn nên luôn hiện đủ ở mép phải (không bị góc bo cửa sổ cắt).
            ui.scroll().flex_row().w_fill().h(BAR_H).items_center().drag_window().children(|ui| {
                for (i, tab) in self.tabs.iter().enumerate() {
                    let active = i == self.active;
                    let name = tab.name().to_string();
                    let unread = tab.unread;
                    let icon = if tab.repo.is_git() { IconName::GitBranch } else { IconName::Folder };
                    let running = tab.ai_running().then(|| if tab.ai_waiting() { p.warning } else { p.primary });
                    let f = if active { font().bold() } else { font_xs() };
                    let key = (name.clone(), active);
                    // Lề 12 + icon 14 + 8 + chữ + 12 + nút × 20 + 8. Chưa đo thì ước lượng.
                    let text_w = self.tab_text_w.get(&key).copied().unwrap_or(name.chars().count() as f32 * f.size * 0.6);
                    let w = (text_w + 74.0).ceil().min(420.0);
                    let r = ui.key(tab.workdir(), |ui| {
                        ui.canvas(w, BAR_H).paint(|pt| {
                            let (w, h) = pt.size();
                            let real = pt.measure(f, &name);
                            if (real - text_w).abs() > 0.5 {
                                measured.push((key.clone(), real));
                            }
                            if active {
                                pt.rect(Rect::new(0.0, 0.0, w, h), p.tab_active);
                                pt.rect(Rect::new(0.0, 0.0, w, 2.0), p.primary);
                            }
                            pt.rect(Rect::new(w - 1.0, 0.0, 1.0, h), p.border);
                            // Đang kéo một tab khác qua đây: vạch chỗ thả ở mép trái.
                            if hint == Some(i) {
                                pt.rect(Rect::new(0.0, 0.0, 2.0, h), p.primary);
                            }
                            let fg = if active { p.fg } else { p.muted };
                            icon_v(pt, icon, 12.0, h, 14.0, if active { p.primary } else { p.muted });
                            let label = fit(pt, f, &name, w - 74.0);
                            text_v(pt, f, 34.0, h, &label, fg);
                            tab_close(pt, 6.0, h, close_hover == Some(i), false, p.fg, p.muted);
                            // Chấm báo AI xong (bản GPUI: 9 px, xanh #2BFF6E / đỏ #FF3B47, viền trắng).
                            // AI chưa xong: vòng xoay cùng chỗ chấm (cam khi đang chờ cấp quyền), dễ tìm repo đang chạy.
                            if let Some(c) = running {
                                pt.rounded(Rect::new(17.0, 3.0, 14.0, 14.0), 7.0, if active { p.tab_active } else { p.tab_bar });
                                branchpad_chat::icons::spinner(pt, Rect::new(18.0, 4.0, 12.0, 12.0), spin, c);
                            } else if let Some(ok) = unread {
                                let c = cpui::Color::hex(if ok { 0x2bff6e } else { 0xff3b47 });
                                pt.rounded(Rect::new(19.0, 5.0, 10.0, 10.0), 5.0, cpui::Color::hex(0xffffff).alpha(0.85));
                                pt.rounded(Rect::new(20.0, 6.0, 8.0, 8.0), 4.0, c);
                            }
                        })
                    });
                    if active && reveal {
                        ui.scroll_into_view(&r);
                    }
                    // Kéo tab sang chỗ tab khác để đổi thứ tự (bản GPUI `workspace.rs:393`).
                    ui.drag_source(&r, || TabDrag(i));
                    let mut target = ui.drop_target::<TabDrag>(&r);
                    if target.payload().is_some_and(|d| d.0 != i) {
                        drop_hint = Some(i);
                    }
                    if let Some(TabDrag(from)) = target.drop() {
                        moved = Some((from, i));
                    }
                    let x = ui.input().pointer.map_or(-1.0, |(px, _)| px - r.rect().x);
                    let on_x = x > r.rect().w - CLOSE_HIT;
                    if r.hovered() && on_x {
                        x_hover = Some(i);
                    }
                    if r.clicked() {
                        if on_x {
                            close = Some(i);
                        } else {
                            select = Some(i);
                        }
                    }
                    if r.middle_clicked() {
                        close = Some(i);
                    }
                }
                ui.button("").icon(IconName::Plus).small().ghost().tooltip(t!("workspace.open_folder.tooltip", keys = crate::i18n::keys("mod-o"))).action(Command::OpenFolder);
                ui.button("").icon(IconName::Download).small().ghost().tooltip(t!("clone.tooltip", keys = crate::i18n::keys("mod-shift-o"))).action(Command::CloneRepo);
            });
            ui.row().w(8).children(|_| {});
            // Hẹn tắt máy: chỉ hiện khi có AI đang chạy (hoặc đã hẹn), sáng màu nhấn khi đã hẹn.
            let armed = self.shutdown.armed;
            if armed || self.tabs.iter().any(|t| t.ai_running()) {
                let tip = if armed { t!("workspace.shutdown.armed_tooltip") } else { t!("workspace.shutdown.tooltip") };
                let b = ui.button("").icon(IconName::Power).small().tooltip(tip);
                if (if armed { b.primary() } else { b.ghost() }).clicked() {
                    self.shutdown.toggle();
                }
                ui.row().w(4).children(|_| {});
            }
            ui.button("").icon(IconName::Settings).small().ghost().tooltip(t!("settings.open_tooltip", keys = crate::i18n::keys("mod-,"))).action(Command::OpenSettings);
            if !buttons.right.is_empty() {
                ui.row().w(6).children(|_| {});
                pressed = pressed.or(crate::title_buttons::row(ui, &buttons.right, &mut hover));
            }
        });
        self.title_hover = hover;
        match pressed {
            Some(crate::title_buttons::TitleButton::Close) => {
                // Như nút đóng của hệ thống: AI còn chạy thì hỏi trước (`close_requested`).
                if self.close_requested(cpui::Window::MAIN) {
                    ui.close_window();
                }
            }
            Some(crate::title_buttons::TitleButton::Minimize) => ui.minimize_window(),
            Some(crate::title_buttons::TitleButton::Maximize) => ui.set_window_maximized(!ui.window_maximized()),
            None => {}
        }
        if reveal && !self.tabs.is_empty() {
            self.revealed_tab = Some((self.active, self.tabs.len()));
        }
        if (drop_hint, x_hover) != (self.tab_drop_hint, self.tab_close_hover) {
            (self.tab_drop_hint, self.tab_close_hover) = (drop_hint, x_hover);
            ui.request_repaint();
        }
        if let Some((from, to)) = moved {
            self.move_tab(from, to);
        }
        // Tên vừa đo khác ước lượng: vẽ lại để tab vừa khít chữ.
        if !measured.is_empty() {
            self.tab_text_w.extend(measured);
            ui.request_repaint();
        }
        ui.separator();
        if let Some(i) = select {
            self.active = i;
            // Tự chọn tab trong lúc đang mở lại: thôi chờ repo đã chọn lúc tắt app.
            self.restore_active = None;
        }
        if let Some(i) = close {
            self.ask_close(i);
        }
    }

    /// Áp cài đặt vừa đổi trong màn Cài đặt (lưu file ở `save_state`).
    fn apply_settings(&mut self, ui: &mut Ui<'_>, ch: crate::settings_view::Changes) {
        let s = &self.settings;
        if ch.theme {
            let (light, dark) = style::init(&s.theme);
            ui.set_themes(style::theme(&light, s.ui_font_size), style::theme(&dark, s.ui_font_size));
        }
        if ch.editor_font {
            crate::code::set_editor_font(s.editor_font_size);
            style::set_mono_font(&s.mono_font);
            for tab in &mut self.tabs {
                for f in &mut tab.editor.tabs {
                    f.view.font_size = s.editor_font_size;
                }
            }
        }
        if ch.frame_rate {
            cpui::set_max_frame_rate(s.limit_frame_rate.then_some(60.0));
        }
        if ch.density {
            style::set_row_h(s.row_height);
        }
        for tab in &mut self.tabs {
            if ch.auto_save {
                tab.editor.auto_save = s.auto_save;
            }
            if ch.agent {
                tab.chat.apply_settings(s);
            }
        }
    }

    #[cfg(test)]
    fn apply_settings_for_test(&mut self) {
        crate::style::init(&self.settings.theme);
        crate::code::set_editor_font(self.settings.editor_font_size);
        crate::style::set_mono_font(&self.settings.mono_font);
    }

    /// Màn chờ lúc mở lại repo (bản GPUI cũng có): cửa sổ hiện ngay, repo nạp ở luồng nền.
    fn loading_screen(ui: &mut Ui<'_>, count: usize) {
        ui.column().fill().items_center().justify_center().gap(12).children(|ui| {
            ui.spinner().size(24);
            let label = if count > 1 { t!("workspace.boot.repos", count = count).to_string() } else { t!("workspace.opening").to_string() };
            ui.text(label).muted();
        });
    }

    fn welcome(&mut self, ui: &mut Ui<'_>) {
        let p = style::pal(ui);
        ui.column().fill().items_center().justify_center().gap(16).children(|ui| {
            ui.column().size(64, 64).rounded_lg().bg(p.primary).items_center().justify_center().children(|ui| {
                ui.icon(IconName::GitBranch).size(32).text_color(p.on_primary);
            });
            ui.text("Branchpad").text_size(24).font_bold();
            ui.column().w(520).items_center().children(|ui| {
                ui.text(t!("workspace.empty.hint")).muted().text_align(cpui::Align::Center);
            });
            ui.row().gap(12).items_center().children(|ui| {
                ui.button(t!("workspace.open_folder.label")).icon(IconName::FolderOpen).primary().action(Command::OpenFolder);
                ui.button(t!("clone.open")).icon(IconName::Download).action(Command::CloneRepo);
                ui.button(t!("settings.title")).icon(IconName::Settings).ghost().action(Command::OpenSettings);
            });
            // Gợi ý phím tắt (bản GPUI `workspace.rs:1100`).
            ui.row().p(12).gap(16).items_center().rounded_lg().bg(p.card).border(1, p.border).children(|ui| {
                for (key, label) in [("mod-o", t!("actions.file.open_folder")), ("mod-shift-o", t!("actions.file.clone")), ("mod-p", t!("actions.file.quick_open")), ("mod-,", t!("actions.app.settings"))] {
                    ui.row().gap(6).items_center().children(|ui| {
                        ui.kbd(crate::i18n::keys(key));
                        ui.text(label).muted().text_size(XS);
                    });
                }
            });
        });
    }
}

impl App for Workspace {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        // Như bản GPUI: cửa sổ mở lên là phóng to (một lần, người dùng thu nhỏ sau đó thì giữ).
        if !self.maximized {
            self.maximized = true;
            ui.set_window_maximized(true);
        }
        let opening = !self.pending.is_empty();
        if opening {
            let paths = std::mem::take(&mut self.pending);
            // Repo cần chọn lại không nằm trong danh sách mở (mở bằng tham số dòng lệnh): bỏ qua.
            let wanted = self.restore_active.take().and_then(|a| {
                let a = a.canonicalize().unwrap_or(a);
                paths.iter().any(|p| p.canonicalize().as_ref().unwrap_or(p) == &a).then_some(a)
            });
            self.restore_active = wanted;
            self.open_all(ui, paths);
            self.boot_end = self.next_rank;
        }
        self.poll_loaded(ui);
        if !self.pending_files.is_empty() {
            self.place_files();
        }
        // Mở đồng bộ (test / snapshot) mà repo cần chọn đã có: chọn nó.
        if let Some(i) = self.restore_active.as_ref().and_then(|a| self.tabs.iter().position(|t| t.workdir() == a)) {
            self.active = i;
            self.restore_active = None;
        }
        self.save_state();
        if opening && std::env::var_os("BRANCHPAD_DEMO").is_some() {
            if let Some(tab) = self.tabs.get_mut(self.active) {
                tab.demo();
            }
        }
        self.handle_actions(ui);
        self.close_dialog(ui);
        self.quit_dialog(ui);
        self.shutdown_dialog(ui);
        let changes = self.settings_view.show(ui, &mut self.settings);
        self.apply_settings(ui, changes);
        let mut close_errors = false;
        ui.column().fill().children(|ui| {
            self.tab_bar(ui);
            // Dải lỗi dưới thanh tab, giữ tới khi bấm Đóng.
            if !self.errors.is_empty() {
                let p = style::pal(ui);
                ui.row().w_fill().px(12).py(4).gap(8).items_center().bg(p.danger.alpha(0.12)).children(|ui| {
                    ui.text(self.errors.join("\n")).text_color(p.danger).text_size(style::SM).w_fill();
                    close_errors = ui.button(t!("common.close")).small().ghost().clicked();
                });
            }
            self.clone_view.strips(ui);
            let boot = self.restoring() || (self.tabs.is_empty() && !self.loading.is_empty());
            match self.tabs.get_mut(self.active) {
                _ if boot => Self::loading_screen(ui, self.loading.len()),
                Some(tab) => {
                    ui.set_title(format_args!("{} — Branchpad", tab.name()));
                    tab.show(ui);
                }
                None => self.welcome(ui),
            }
        });
        if close_errors {
            self.errors.clear();
        }
        // Kéo đổi bề rộng panel AI: dùng chung mọi repo và lưu vào cài đặt như bản GPUI.
        if let Some(w) = self.tabs.get(self.active).map(|t| t.agent_w).filter(|w| (w - self.settings.agent_panel_width).abs() >= 0.5) {
            self.settings.agent_panel_width = w;
            for t in &mut self.tabs {
                t.agent_w = w;
            }
        }
        // File / thư mục hệ điều hành gửi tới (macOS: Open With, thả lên icon Dock, `open -a Branchpad path`, bản GPUI
        // `main.rs:95`; Linux: tiến trình `branchpad path` mở sau, xem `single_instance`).
        // Hàng đợi chung cả tiến trình: trong test để yên cho test của `single_instance`.
        #[cfg(target_os = "linux")]
        if !cfg!(test) && crate::single_instance::take_focus_request() {
            ui.focus_window();
        }
        let opened = if cfg!(test) { Vec::new() } else { cpui::take_opened_files() };
        if !opened.is_empty() {
            self.open_dropped(ui, &opened);
        }
        // File / thư mục kéo từ Finder thả vào cửa sổ. Thả lên panel AI thì panel nhận (đính kèm ảnh).
        let dropped = ui.dropped_files().to_vec();
        if !dropped.is_empty() {
            let on_chat = self.tabs.get(self.active).is_some_and(|t| {
                let r = t.chat.panel_rect;
                t.show_agent_flag() && ui.input().pointer.is_none_or(|(x, y)| x >= r.x && y >= r.y && x < r.x + r.w && y < r.y + r.h)
            });
            if !on_chat {
                self.open_dropped(ui, &dropped);
            }
        }
        for (i, tab) in self.tabs.iter_mut().enumerate() {
            if i != self.active {
                tab.poll();
            }
        }
        // Tab đang xem trong cửa sổ đang được chọn: đã đọc. Số tab có chấm hiện trên biểu tượng Dock.
        if ui.window_focused() {
            if let Some(tab) = self.tabs.get_mut(self.active) {
                tab.unread = None;
            }
        }
        let unread = self.tabs.iter().filter(|t| t.unread.is_some()).count();
        if unread > 0 {
            ui.set_badge(unread as u32);
        } else {
            ui.clear_badge();
        }
    }

    /// Đóng cửa sổ / Cmd+Q / Dock khi AI còn chạy: chặn lại và hỏi (`quit_dialog`).
    fn close_requested(&mut self, _window: cpui::Window) -> bool {
        if self.quit_confirmed || self.running_ai().is_empty() {
            return true;
        }
        if self.quitting.is_none() {
            self.quitting = Some(false);
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cpui::{Context, Key, Offscreen, Theme};

    /// Cả app không cửa sổ: mở file, bấm vào trình soạn, gõ chữ, Enter, phải vào file.
    #[test]
    fn typing_into_editor_end_to_end() {
        typing(false);
    }

    /// Như trên, khi panel AI đang mở (ô soạn tin của chat có `autofocus`).
    #[test]
    fn typing_into_editor_with_ai_panel() {
        typing(true);
    }

    /// Như cửa sổ thật: ô trống lúc mở, phím đi kèm shortcut, gõ chữ qua `text`.
    #[test]
    fn quick_open_realistic_keys() {
        let dir = std::env::temp_dir().join(format!("bp-quick2-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::process::Command::new("git").arg("-C").arg(&dir).args(["init", "-q"]).output().unwrap();
        for f in ["a1.rs", "a2.rs", "a3.rs", "b.txt"] {
            std::fs::write(dir.join(f), "x").unwrap();
        }
        let mut app = Workspace::new(Settings::default(), vec![dir.clone()]);
        let mut target = Offscreen::new(1440.0, 900.0, 1.0).unwrap();
        let mut ctx = Context::new(Theme::dark());
        ctx.frame(&mut target, &mut app);
        app.tabs[0].quick = Some((String::new(), false));
        wait_quick_files(&mut ctx, &mut target, &mut app);
        let press = |ctx: &mut Context, k: Key, name: &str| {
            ctx.input.shortcuts.push(cpui::Shortcut::parse(name).unwrap());
            ctx.input.push_key(k);
        };
        // Ô trống: vẫn phải có danh sách và ↓ chọn dòng kế.
        press(&mut ctx, Key::Down, "down");
        ctx.frame(&mut target, &mut app);
        ctx.frame(&mut target, &mut app);
        eprintln!("trống: quick_sel = {}", app.tabs[0].quick_sel);
        assert_eq!(app.tabs[0].quick_sel, 1, "↓ với ô trống");
        ctx.input.text = "a".into();
        ctx.frame(&mut target, &mut app);
        ctx.frame(&mut target, &mut app);
        press(&mut ctx, Key::Down, "down");
        ctx.frame(&mut target, &mut app);
        ctx.frame(&mut target, &mut app);
        assert_eq!(app.tabs[0].quick_sel, 1, "↓ sau khi gõ");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Cmd+P: gõ để lọc, ↓ hai lần, Enter mở đúng file thứ ba.
    #[test]
    fn quick_open_arrow_keys() {
        let dir = std::env::temp_dir().join(format!("bp-quick-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::process::Command::new("git").arg("-C").arg(&dir).args(["init", "-q"]).output().unwrap();
        for f in ["a1.rs", "a2.rs", "a3.rs", "b.txt"] {
            std::fs::write(dir.join(f), "x").unwrap();
        }
        let mut app = Workspace::new(Settings::default(), vec![dir.clone()]);
        let mut target = Offscreen::new(1440.0, 900.0, 1.0).unwrap();
        let mut ctx = Context::new(Theme::dark());
        ctx.frame(&mut target, &mut app);
        app.tabs[0].quick = Some(("a".into(), false));
        wait_quick_files(&mut ctx, &mut target, &mut app);
        for _ in 0..2 {
            ctx.input.push_key(Key::Down);
            ctx.frame(&mut target, &mut app);
            ctx.frame(&mut target, &mut app);
        }
        assert_eq!(app.tabs[0].quick_sel, 2);
        ctx.input.push_key(Key::Enter);
        ctx.frame(&mut target, &mut app);
        ctx.frame(&mut target, &mut app);
        let opened = app.tabs[0].editor.active_path().map(|p| p.file_name().unwrap().to_string_lossy().into_owned());
        assert_eq!(opened.as_deref(), Some("a3.rs"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Chờ Cmd+P nạp xong danh sách file ở luồng nền.
    fn wait_quick_files(ctx: &mut Context, target: &mut Offscreen, app: &mut Workspace) {
        let start = std::time::Instant::now();
        ctx.frame(target, app);
        while app.tabs[0].quick_files.loading() && start.elapsed() < std::time::Duration::from_secs(20) {
            std::thread::sleep(std::time::Duration::from_millis(10));
            ctx.frame(target, app);
        }
        ctx.frame(target, app);
    }

    /// Cmd+P: gõ đường dẫn kèm `:dòng` mở đúng file (kể cả ngoài repo) và mở các thư mục cha ở cây file.
    #[test]
    fn quick_open_typed_path() {
        let base = std::env::temp_dir().join(format!("bp-quick3-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let dir = base.join("repo");
        std::fs::create_dir_all(dir.join("src/deep")).unwrap();
        std::process::Command::new("git").arg("-C").arg(&dir).args(["init", "-q"]).output().unwrap();
        std::fs::write(dir.join("src/deep/a.rs"), "1\n2\n3\n4\n").unwrap();
        std::fs::write(base.join("outside.txt"), "x\n").unwrap();
        let mut app = Workspace::new(Settings::default(), vec![dir.clone()]);
        let mut target = Offscreen::new(1440.0, 900.0, 1.0).unwrap();
        let mut ctx = Context::new(Theme::dark());
        ctx.frame(&mut target, &mut app);
        let dir = app.tabs[0].workdir().to_path_buf();
        for (query, want) in [("src/deep/a.rs:3", dir.join("src/deep/a.rs")), (&*format!("{}", base.canonicalize().unwrap().join("outside.txt").display()), base.canonicalize().unwrap().join("outside.txt"))] {
            app.tabs[0].quick = Some((query.to_string(), false));
            wait_quick_files(&mut ctx, &mut target, &mut app);
            ctx.input.push_key(Key::Enter);
            ctx.frame(&mut target, &mut app);
            ctx.frame(&mut target, &mut app);
            assert_eq!(app.tabs[0].editor.active_path(), Some(want.as_path()), "{query}");
        }
        assert!(app.tabs[0].tree.is_expanded(&dir.join("src/deep")), "thư mục cha mở ra ở cây file");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// ⌘A ở tab Thay đổi chỉ chọn hết nửa đang chọn (bản GPUI `keys.rs:93`): Space không vừa stage vừa bỏ stage.
    #[test]
    fn select_all_changes_stays_in_one_half() {
        let dir = std::env::temp_dir().join(format!("bp-selall-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let git = |args: &[&str]| std::process::Command::new("git").arg("-C").arg(&dir).args(args).output().unwrap();
        git(&["init", "-q"]);
        for f in ["a.txt", "b.txt", "c.txt"] {
            std::fs::write(dir.join(f), "x").unwrap();
        }
        git(&["add", "c.txt"]);
        let mut app = Workspace::new(Settings::default(), vec![dir.clone()]);
        let mut target = Offscreen::new(1440.0, 900.0, 1.0).unwrap();
        let mut ctx = Context::new(Theme::dark());
        ctx.frame(&mut target, &mut app);
        let tab = &mut app.tabs[0];
        tab.switch_side(crate::repo::SideTab::Changes);
        let staged = branchpad_core::git::WorkingSide::Staged as u8;
        let mut press_all = |ctx: &mut Context, app: &mut Workspace| {
            ctx.input.shortcuts.push(cpui::Shortcut::parse("mod-a").unwrap());
            ctx.input.push_key(Key::SelectAll);
            ctx.frame(&mut target, app);
            ctx.frame(&mut target, app);
        };
        // Đang chọn file đã stage: ⌘A chỉ chọn nửa Staged.
        app.tabs[0].change_anchor = Some(("c.txt".into(), staged));
        press_all(&mut ctx, &mut app);
        let sel: Vec<(String, u8)> = app.tabs[0].change_sel.iter().cloned().collect();
        assert_eq!(sel, [("c.txt".to_string(), staged)]);
        // Đang chọn file chưa stage: ⌘A chọn hai file mới, không lấy file đã stage.
        app.tabs[0].change_anchor = Some(("a.txt".into(), branchpad_core::git::WorkingSide::Untracked as u8));
        press_all(&mut ctx, &mut app);
        let names: Vec<&str> = app.tabs[0].change_sel.iter().map(|(p, _)| p.as_str()).collect();
        assert_eq!(names, ["a.txt", "b.txt"]);
        assert!(app.tabs[0].change_sel.iter().all(|(_, s)| *s != staged));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Ảnh cột trái để soát: `BP_SIDEBAR_SNAP=/tmp/sb cargo test -p branchpad sidebar_snapshots` (ra sb-changes,
    /// sb-git, sb-search, sb-prompt .png). Repo thử có nhánh gom thư mục, remote, tag, stash, thay đổi.
    #[test]
    fn sidebar_snapshots() {
        let Ok(out) = std::env::var("BP_SIDEBAR_SNAP") else { return };
        let dir = std::env::temp_dir().join(format!("bp-sbsnap-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        let git = |args: &[&str]| std::process::Command::new("git").arg("-C").arg(&dir).args(args).output().unwrap();
        git(&["init", "-q", "-b", "main"]);
        std::fs::write(dir.join("src/main.rs"), "fn main() {\n    let repo_tab = RepoTab::new();\n    println!(\"{}\", repo_tab.name());\n}\n").unwrap();
        std::fs::write(dir.join("README.md"), "# Demo\nRepoTab và repo_tab ở đây.\n").unwrap();
        git(&["add", "."]);
        git(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "init"]);
        for b in ["feat/login", "feat/ui/sidebar", "fix/crash", "release"] {
            git(&["branch", b]);
        }
        git(&["switch", "-q", "feat/ui/sidebar"]);
        git(&["remote", "add", "origin", dir.to_str().unwrap()]);
        git(&["fetch", "-q", "origin"]);
        git(&["tag", "v1.0"]);
        std::fs::write(dir.join("src/main.rs"), "fn main() {}\n").unwrap();
        git(&["stash", "-q"]);
        std::fs::write(dir.join("src/lib.rs"), "pub fn a() {}\n").unwrap();
        std::fs::write(dir.join("README.md"), "# Demo 2\n").unwrap();
        git(&["add", "README.md"]);
        std::fs::write(dir.join("notes.txt"), "x\n").unwrap();
        let shots: [(&str, fn(&mut RepoTab)); 4] = [
            ("changes", |t| t.switch_side(crate::repo::SideTab::Changes)),
            ("git", |t| {
                t.switch_side(crate::repo::SideTab::Commits);
                t.collapsed.remove("remotes");
                t.collapsed.remove("tags");
            }),
            ("search", |t| {
                t.switch_side(crate::repo::SideTab::Search);
                t.search.query = "repo_tab".into();
                t.search.request();
            }),
            ("prompt", |t| t.prompt = Some((crate::repo::Prompt::NewBranch { start: None }, String::new(), false))),
        ];
        for (name, setup) in shots {
            let mut app = Workspace::new(Settings::default(), vec![dir.clone()]);
            let mut target = Offscreen::new(1200.0, 760.0, 1.0).unwrap();
            let mut ctx = Context::new(Theme::dark());
            ctx.frame(&mut target, &mut app);
            setup(&mut app.tabs[0]);
            branchpad_chat::snapshot::render_with(&mut app, 1200.0, 760.0, Theme::dark(), std::path::Path::new(&format!("{out}-{name}.png")), |_| false).unwrap();
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Mở thư mục chứa nhiều repo: mỗi repo một tab (bản GPUI `resolve_folder`); thả file từ Finder: mở trong
    /// repo chứa nó; mở đường dẫn không có: báo đúng lý do.
    #[test]
    fn folder_of_repos_and_dropped_files() {
        let base = std::env::temp_dir().join(format!("bp-multi-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        for r in ["one", "nested/two"] {
            let d = base.join(r);
            std::fs::create_dir_all(&d).unwrap();
            std::process::Command::new("git").arg("-C").arg(&d).args(["init", "-q"]).output().unwrap();
        }
        std::fs::write(base.join("nested/two/x.txt"), "x\n").unwrap();
        let base = base.canonicalize().unwrap();
        let mut app = Workspace::new(Settings::default(), vec![base.clone()]);
        let mut target = Offscreen::new(1200.0, 760.0, 1.0).unwrap();
        let mut ctx = Context::new(Theme::dark());
        ctx.frame(&mut target, &mut app);
        let mut names: Vec<String> = app.tabs.iter().map(|t| t.name().to_string()).collect();
        names.sort();
        assert_eq!(names, ["one", "two"], "mỗi repo bên trong một tab");
        assert!(app.tabs.iter().all(|t| t.repo.is_git()));
        // Thả file của repo "two" khi đang chọn "one": chọn "two" và mở file.
        app.active = app.tabs.iter().position(|t| t.name() == "one").unwrap();
        ctx.input.dropped = vec![base.join("nested/two/x.txt")];
        ctx.frame(&mut target, &mut app);
        ctx.frame(&mut target, &mut app);
        assert_eq!(app.tabs[app.active].name(), "two");
        assert_eq!(app.tabs[app.active].editor.active_path(), Some(base.join("nested/two/x.txt").as_path()));
        // Đường dẫn không có: lỗi nói rõ lý do, không phải "No git repository found".
        let mut bad = Workspace::new(Settings::default(), vec![base.join("missing")]);
        ctx.frame(&mut target, &mut bad);
        assert_eq!(bad.errors.len(), 1);
        assert!(bad.errors[0].contains("missing") && !bad.errors[0].contains("No git repository"), "{:?}", bad.errors);
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Thư mục thường đang mở mà bên trong có thêm repo (AI clone về): mở lại app vẫn là thư mục đó, không nhảy
    /// sang repo con.
    #[test]
    fn plain_folder_stays_after_repo_appears_inside() {
        let base = std::env::temp_dir().join(format!("bp-stay-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let base = base.canonicalize().unwrap();
        let mut target = Offscreen::new(1200.0, 760.0, 1.0).unwrap();
        let mut ctx = Context::new(Theme::dark());
        let mut app = Workspace::new(Settings::default(), vec![base.clone()]);
        ctx.frame(&mut target, &mut app);
        let mut settings = Settings { repos: vec![base.clone()], active_repo: Some(base.clone()), ..Default::default() };
        settings.repo_state.insert(app.tabs[0].workdir().to_path_buf(), app.tabs[0].saved_state());
        let inner = base.join("inner");
        std::fs::create_dir_all(&inner).unwrap();
        std::process::Command::new("git").arg("-C").arg(&inner).args(["init", "-q"]).output().unwrap();
        let mut app = Workspace::new(settings, Vec::new());
        ctx.frame(&mut target, &mut app);
        assert_eq!(app.tabs.iter().map(|t| t.workdir()).collect::<Vec<_>>(), [base.as_path()]);
        assert!(!app.tabs[0].repo.is_git());
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Kéo tab repo đầu sang chỗ tab thứ ba: đổi thứ tự, repo đang chọn vẫn là repo cũ.
    #[test]
    fn drag_repo_tab_to_reorder() {
        let base = std::env::temp_dir().join(format!("bp-reorder-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let dirs: Vec<PathBuf> = ["a", "b", "c"].iter().map(|n| base.join(n)).collect();
        for d in &dirs {
            std::fs::create_dir_all(d).unwrap();
        }
        let mut app = Workspace::new(Settings::default(), dirs);
        let mut target = Offscreen::new(1200.0, 400.0, 1.0).unwrap();
        let mut ctx = Context::new(Theme::dark());
        for _ in 0..3 {
            ctx.frame(&mut target, &mut app);
        }
        app.active = 1;
        ctx.frame(&mut target, &mut app);
        let names = |app: &Workspace| app.tabs.iter().map(|t| t.name().to_string()).collect::<Vec<_>>();
        assert_eq!(names(&app), ["a", "b", "c"]);
        // Tab rộng ~ chữ + 74; tab đầu bắt đầu sau chỗ nút cửa sổ (78 trên macOS, lề 12 nơi khác).
        let off = if cfg!(target_os = "macos") { 0.0 } else { 12.0 - 78.0 };
        let mut at = |ctx: &mut Context, app: &mut Workspace, x: f32, press: bool, release: bool| {
            ctx.input.pointer = Some((x + off, 19.0));
            ctx.input.pressed = press;
            ctx.input.down = !release;
            ctx.input.released = release;
            ctx.frame(&mut target, app);
            ctx.input.pressed = false;
            ctx.input.released = false;
        };
        at(&mut ctx, &mut app, 100.0, true, false);
        for x in [110.0, 140.0, 200.0, 240.0, 262.0] {
            at(&mut ctx, &mut app, x, false, false);
        }
        at(&mut ctx, &mut app, 262.0, false, true);
        ctx.input.down = false;
        ctx.frame(&mut target, &mut app);
        assert_eq!(names(&app), ["b", "c", "a"]);
        assert_eq!(app.tabs[app.active].name(), "b", "repo đang chọn giữ nguyên");
        let _ = std::fs::remove_dir_all(&base);
    }

    fn ui_frames(ctx: &mut Context, target: &mut Offscreen, app: &mut Workspace) {
        for _ in 0..5 {
            ctx.frame(target, app);
        }
    }

    /// Bấm chuột giữa vào bất kỳ chỗ nào trên tab (tab repo và tab file) là đóng tab đó.
    /// Ảnh để soát nút đóng: `BP_TABS_SNAP=/tmp/t.png cargo test -p branchpad middle_click_closes_tabs`.
    #[test]
    fn middle_click_closes_tabs() {
        let base = std::env::temp_dir().join(format!("bp-middle-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let dirs: Vec<PathBuf> = ["a", "b"].iter().map(|n| base.join(n)).collect();
        for d in &dirs {
            std::fs::create_dir_all(d).unwrap();
            std::fs::write(d.join("x.rs"), "fn main() {}\n").unwrap();
            std::fs::write(d.join("y.rs"), "fn main() {}\n").unwrap();
        }
        let mut app = Workspace::new(Settings::default(), dirs.clone());
        let mut target = Offscreen::new(1200.0, 600.0, 1.0).unwrap();
        let mut ctx = Context::new(Theme::dark());
        for _ in 0..3 {
            ctx.frame(&mut target, &mut app);
        }
        app.active = 0;
        app.tabs[0].open_in_editor(&dirs[0].join("x.rs"));
        app.tabs[0].open_in_editor(&dirs[0].join("y.rs"));
        for t in &mut app.tabs[0].editor.tabs {
            t.transient = false;
        }
        for _ in 0..200 {
            ctx.frame(&mut target, &mut app);
            let ed = &app.tabs[0].editor;
            if ed.tabs[ed.active].view.view_rect.w > 0.0 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let middle = |ctx: &mut Context, target: &mut Offscreen, app: &mut Workspace, at: (f32, f32)| {
            ctx.input.pointer = Some(at);
            ctx.frame(target, app);
            (ctx.input.middle_pressed, ctx.input.middle_down) = (true, true);
            ctx.frame(target, app);
            (ctx.input.middle_pressed, ctx.input.middle_released, ctx.input.middle_down) = (false, true, false);
            ctx.frame(target, app);
            ctx.input.middle_released = false;
            ctx.frame(target, app);
        };
        let n = app.tabs[0].editor.tabs.len();
        assert!(n >= 2, "{n}");
        let ed = &app.tabs[0].editor;
        let r = ed.tabs[ed.active].view.view_rect;
        // Tab file đầu tiên: giữa phần chữ, cách mép trái khung trình soạn 40 px.
        middle(&mut ctx, &mut target, &mut app, (r.x + 40.0, r.y - 18.0));
        assert_eq!(app.tabs[0].editor.tabs.len(), n - 1, "middle click on editor tab");
        // Tab repo đầu tiên, giữa chữ.
        let off = if cfg!(target_os = "macos") { 78.0 } else { 12.0 };
        middle(&mut ctx, &mut target, &mut app, (off + 40.0, 19.0));
        // Đóng repo luôn hỏi lại trước (`ask_close`).
        assert_eq!(app.closing.map(|c| c.0), Some(0), "middle click on repo tab");
        if let Ok(out) = std::env::var("BP_TABS_SNAP") {
            app.closing = None;
            ui_frames(&mut ctx, &mut target, &mut app);
            let snap = target.snapshot();
            branchpad_chat::snapshot::write_png(std::path::Path::new(&out), snap.width, snap.height, &snap.pixels).unwrap();
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Màn chào khi chưa mở repo: nút Cài đặt và gợi ý phím tắt. Ảnh: `BP_WELCOME_SNAP=/tmp/w.png`.
    #[test]
    fn welcome_screen() {
        let Ok(out) = std::env::var("BP_WELCOME_SNAP") else { return };
        let mut app = Workspace::new(Settings::default(), Vec::new());
        branchpad_chat::snapshot::render_with(&mut app, 1200.0, 760.0, Theme::dark(), std::path::Path::new(&out), |_| false).unwrap();
    }

    /// Ảnh popup mở file nhanh (Cmd+P) để soát giao diện: `BP_QUICK_SNAP=/tmp/q.png cargo test -p branchpad quick_open_snapshot`.
    #[test]
    fn quick_open_snapshot() {
        let Ok(out) = std::env::var("BP_QUICK_SNAP") else { return };
        struct Host(Workspace, bool);
        impl cpui::App for Host {
            fn ui(&mut self, ui: &mut cpui::Ui<'_>) {
                if !self.1 && !self.0.tabs.is_empty() {
                    self.0.tabs[0].quick = Some((String::new(), false));
                    self.0.tabs[0].quick_sel = 2;
                    self.1 = true;
                }
                self.0.ui(ui);
            }
        }
        let repo = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap();
        let mut app = Host(Workspace::new(Settings::default(), vec![repo]), false);
        branchpad_chat::snapshot::render_with(&mut app, 1200.0, 760.0, Theme::dark(), std::path::Path::new(&out), |h| !h.1).unwrap();
    }

    /// Cmd+N mở tab "Untitled-N" trống; bấm đúp chỗ trống trên thanh tab cũng vậy (như bản GPUI).
    /// Ảnh để soát: `BP_UNTITLED_SNAP=/tmp/u.png cargo test -p branchpad untitled_tabs`.
    #[test]
    fn untitled_tabs() {
        let dir = std::env::temp_dir().join(format!("bp-untitled-ui-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.rs"), "fn main() {}\n").unwrap();
        let mut app = Workspace::new(Settings::default(), vec![dir.clone()]);
        let mut target = Offscreen::new(1440.0, 900.0, 1.0).unwrap();
        let mut ctx = Context::new(Theme::dark());
        ctx.frame(&mut target, &mut app);
        app.tabs[0].open_in_editor(&dir.join("a.rs"));
        app.tabs[0].editor.new_untitled(&dir);
        for _ in 0..3 {
            ctx.frame(&mut target, &mut app);
        }
        // Chỉ xét tab "Untitled": test khác chạy song song có thể bật BRANCHPAD_DEMO (mở sẵn file).
        let untitled = |app: &Workspace| -> Vec<String> { app.tabs[0].editor.tabs.iter().filter(|t| t.untitled).map(|t| t.name()).collect() };
        assert_eq!(untitled(&app), ["Untitled-1"]);
        // Bấm đúp ở chỗ trống bên phải các tab (trong khung trình soạn, ngay dưới thanh tab repo).
        let ed = &app.tabs[0].editor;
        let r = ed.tabs[ed.active].view.view_rect;
        let at = (r.x + r.w - 300.0, r.y - 20.0);
        for _ in 0..2 {
            ctx.input.pointer = Some(at);
            ctx.input.pressed = true;
            ctx.input.down = true;
            ctx.frame(&mut target, &mut app);
            ctx.input.pressed = false;
            ctx.input.down = false;
            ctx.input.released = true;
            ctx.frame(&mut target, &mut app);
            ctx.input.released = false;
        }
        ctx.frame(&mut target, &mut app);
        assert_eq!(untitled(&app), ["Untitled-1", "Untitled-2"], "double-click on the empty tab bar");
        assert!(!dir.join("Untitled-1").exists());
        assert!(app.tabs[0].saved_state().open_files.iter().all(|p| !p.ends_with("Untitled-1") && !p.ends_with("Untitled-2")));
        if let Ok(out) = std::env::var("BP_UNTITLED_SNAP") {
            let snap = target.snapshot();
            branchpad_chat::snapshot::write_png(std::path::Path::new(&out), snap.width, snap.height, &snap.pixels).unwrap();
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Thư mục không có git vẫn mở được: chỉ Files / Search, không cột lịch sử; tìm chữ và Cmd+P vẫn chạy.
    /// Ảnh để soát: `BP_FOLDER_SNAP=/tmp/f.png cargo test -p branchpad plain_folder_opens`.
    #[test]
    fn plain_folder_opens() {
        let dir = std::env::temp_dir().join(format!("bp-plain-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::create_dir_all(dir.join("node_modules/x")).unwrap();
        std::fs::write(dir.join("notes.md"), "# Ghi chú\nfind me here\n").unwrap();
        std::fs::write(dir.join("src/main.rs"), "fn main() {}\n").unwrap();
        std::fs::write(dir.join("node_modules/x/i.js"), "find me\n").unwrap();
        let mut app = Workspace::new(Settings::default(), vec![dir.clone()]);
        let mut target = Offscreen::new(1200.0, 760.0, 1.0).unwrap();
        let mut ctx = Context::new(Theme::dark());
        ctx.frame(&mut target, &mut app);
        ctx.frame(&mut target, &mut app);
        assert!(app.errors.is_empty(), "no error: {:?}", app.errors);
        assert_eq!(app.tabs.len(), 1);
        let tab = &mut app.tabs[0];
        assert!(!tab.repo.is_git());
        assert!(tab.side == crate::repo::SideTab::Files);
        assert!(!tab.center_visible());
        tab.switch_side(crate::repo::SideTab::Commits);
        assert!(tab.side == crate::repo::SideTab::Files, "All Commits hidden");
        let mut files = tab.repo.list_files().unwrap();
        files.sort();
        assert_eq!(files, vec!["notes.md".to_string(), "src/main.rs".to_string()]);
        let opts = branchpad_core::git::GrepOpts { case_sensitive: false, whole_word: false, regex: false };
        let hits = tab.repo.grep("find me", opts, 100).expect("grep works outside git");
        assert!(hits.iter().any(|m| m.path == "notes.md"), "found in notes.md");
        if let Ok(out) = std::env::var("BP_FOLDER_SNAP") {
            tab.open_in_editor(&dir.join("notes.md"));
            branchpad_chat::snapshot::render_with(&mut app, 1200.0, 760.0, Theme::dark(), std::path::Path::new(&out), |_| false).unwrap();
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Mở file ảnh (PNG, SVG) thì hiện ảnh, không báo "file nhị phân"; Cmd+S không ghi đè file ảnh.
    /// Ảnh để soát: `BP_IMAGE_SNAP=/tmp/img cargo test -p branchpad image_files_open` (ra img-png.png, img-svg.png).
    #[test]
    fn image_files_open() {
        let dir = std::env::temp_dir().join(format!("bp-img-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let png = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/icon/icon.png")).unwrap();
        std::fs::write(dir.join("icon.png"), &png).unwrap();
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24"><circle cx="12" cy="12" r="10" fill="#6366f1"/><path d="M7 12l3 3 7-7" stroke="#fff" stroke-width="2" fill="none"/></svg>"##;
        std::fs::write(dir.join("check.svg"), svg).unwrap();
        let mut app = Workspace::new(Settings::default(), vec![dir.clone()]);
        let mut target = Offscreen::new(1200.0, 760.0, 1.0).unwrap();
        let mut ctx = Context::new(Theme::dark());
        ctx.frame(&mut target, &mut app);
        for name in ["icon.png", "check.svg"] {
            app.tabs[0].open_in_editor(&dir.join(name));
            for _ in 0..3 {
                ctx.frame(&mut target, &mut app);
            }
            let ed = &mut app.tabs[0].editor;
            let tab = ed.tabs.last().unwrap();
            assert!(tab.image.as_ref().is_some_and(|i| i.bitmap.is_some()), "{name} decoded");
            ed.save_active().unwrap();
            if let Ok(out) = std::env::var("BP_IMAGE_SNAP") {
                let ext = name.rsplit('.').next().unwrap();
                branchpad_chat::snapshot::render_with(&mut app, 1200.0, 760.0, Theme::dark(), std::path::Path::new(&format!("{out}-{ext}.png")), |_| false).unwrap();
            }
        }
        assert!(app.errors.is_empty(), "no error: {:?}", app.errors);
        assert_eq!(std::fs::read(dir.join("icon.png")).unwrap(), png, "save does not overwrite the image");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Tab Files (cột giữa ẩn): file nhị phân mở dạng hex; file quá lớn thì thanh báo lỗi hiện dưới trình soạn.
    /// Ảnh để soát: `BP_HEX_SNAP=/tmp/hex cargo test -p branchpad binary_files_open` (ra hex-ok.png, hex-err.png).
    #[test]
    fn binary_files_open() {
        let dir = std::env::temp_dir().join(format!("bp-hex-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let bytes: Vec<u8> = b"\0TFL3 wake word".iter().copied().chain((0..4000u32).map(|i| (i * 7) as u8)).collect();
        std::fs::write(dir.join("wake.bin"), bytes).unwrap();
        std::fs::File::create(dir.join("big.bin")).unwrap().set_len(21 * 1024 * 1024).unwrap();
        let mut app = Workspace::new(Settings::default(), vec![dir.clone()]);
        let mut target = Offscreen::new(1200.0, 760.0, 1.0).unwrap();
        let mut ctx = Context::new(Theme::dark());
        ctx.frame(&mut target, &mut app);
        assert!(!app.tabs[0].center_visible());
        for (name, out) in [("wake.bin", "ok"), ("big.bin", "err")] {
            app.tabs[0].open_in_editor(&dir.join(name));
            for _ in 0..3 {
                ctx.frame(&mut target, &mut app);
            }
            assert_eq!(app.tabs[0].editor.tabs.len(), 1, "only wake.bin opens");
            assert_eq!(app.tabs[0].message.is_some(), out == "err");
            if let Ok(base) = std::env::var("BP_HEX_SNAP") {
                branchpad_chat::snapshot::render_with(&mut app, 1200.0, 760.0, Theme::dark(), std::path::Path::new(&format!("{base}-{out}.png")), |_| false).unwrap();
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Nhiều tab repo trên cửa sổ hẹp: tab hiện đủ tên, dải tab cuộn tới tab đang chọn, nút Cài đặt vẫn trong cửa sổ.
    /// Ảnh để soát: `BP_TABS_SNAP=/tmp/tabs.png cargo test -p branchpad many_tabs_keep_settings_button`.
    #[test]
    fn many_tabs_keep_settings_button() {
        let base = std::env::temp_dir().join(format!("bp-tabs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let dirs: Vec<PathBuf> = (0..8).map(|i| base.join(format!("a-rather-long-repository-name-{i}"))).collect();
        for d in &dirs {
            std::fs::create_dir_all(d).unwrap();
        }
        let mut app = Workspace::new(Settings::default(), dirs);
        let mut target = Offscreen::new(1000.0, 400.0, 1.0).unwrap();
        let mut ctx = Context::new(Theme::dark());
        for _ in 0..4 {
            ctx.frame(&mut target, &mut app);
        }
        assert_eq!(app.active, 7, "repo mở sau cùng được chọn");
        // Lăn chuột trên dải tab về đầu, bấm sát mép trái dải: trúng tab đầu tiên.
        ctx.input.pointer = Some((300.0, 19.0));
        ctx.input.scroll = -10_000.0;
        ctx.frame(&mut target, &mut app);
        for _ in 0..3 {
            ctx.frame(&mut target, &mut app);
        }
        ctx.input.pointer = Some((120.0, 19.0));
        ctx.input.pressed = true;
        ctx.input.down = true;
        ctx.frame(&mut target, &mut app);
        ctx.input.pressed = false;
        ctx.input.down = false;
        ctx.input.released = true;
        ctx.frame(&mut target, &mut app);
        ctx.input.released = false;
        ctx.frame(&mut target, &mut app);
        assert_eq!(app.active, 0, "cuộn tới đầu dải tab rồi bấm được tab đầu");
        if let Ok(out) = std::env::var("BP_TABS_SNAP") {
            branchpad_chat::snapshot::render_with(&mut app, 1000.0, 400.0, Theme::dark(), std::path::Path::new(&out), |_| false).unwrap();
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Màn Cài đặt mở được, đổi theme / cỡ chữ áp ngay.
    /// Ảnh để soát: `BP_SETTINGS_SNAP=/tmp/set cargo test -p branchpad settings_screen` (ra set-0/1/2.png).
    #[test]
    fn settings_screen() {
        let mut app = Workspace::new(Settings::default(), Vec::new());
        let mut target = Offscreen::new(1200.0, 760.0, 1.0).unwrap();
        let mut ctx = Context::new(Theme::dark());
        app.settings_view.want_open = true;
        for _ in 0..3 {
            ctx.frame(&mut target, &mut app);
        }
        app.settings.theme = "nord".into();
        app.settings.editor_font_size = 18.0;
        app.apply_settings_for_test();
        assert_eq!(crate::style::theme_id(), "nord");
        assert_eq!(crate::code::editor_font(), 18.0);
        if let Ok(out) = std::env::var("BP_SETTINGS_SNAP") {
            for (i, tab) in [crate::settings_view::Tab::Appearance, crate::settings_view::Tab::Editor, crate::settings_view::Tab::Agent].into_iter().enumerate() {
                app.settings_view.tab = tab;
                app.settings_view.want_open = true;
                branchpad_chat::snapshot::render_with(&mut app, 1200.0, 760.0, Theme::dark(), std::path::Path::new(&format!("{out}-{i}.png")), |_| false).unwrap();
            }
        }
        crate::style::init("system");
        crate::code::set_editor_font(14.0);
    }

    /// Mở lại repo ở luồng nền: khung đầu hiện màn chờ ngay, nạp xong thì tab đúng thứ tự và chọn lại repo cũ.
    #[test]
    fn background_restore_keeps_order_and_active() {
        let base = std::env::temp_dir().join(format!("bp-boot-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let dirs: Vec<PathBuf> = ["a", "b", "c"].iter().map(|n| base.join(n)).collect();
        for d in &dirs {
            std::fs::create_dir_all(d).unwrap();
            std::process::Command::new("git").arg("-C").arg(d).args(["init", "-q"]).output().unwrap();
        }
        let dirs: Vec<PathBuf> = dirs.iter().map(|d| d.canonicalize().unwrap()).collect();
        let mut settings = Settings::default();
        settings.repos = dirs.clone();
        settings.active_repo = Some(dirs[2].clone());
        let mut app = Workspace::new(settings, Vec::new());
        app.background = true;
        let mut target = Offscreen::new(1200.0, 800.0, 1.0).unwrap();
        let mut ctx = Context::new(Theme::dark());
        ctx.frame(&mut target, &mut app);
        let start = std::time::Instant::now();
        while !app.loading.is_empty() && start.elapsed() < std::time::Duration::from_secs(20) {
            std::thread::sleep(std::time::Duration::from_millis(20));
            ctx.frame(&mut target, &mut app);
        }
        let order: Vec<PathBuf> = app.tabs.iter().map(|t| t.workdir().to_path_buf()).collect();
        assert_eq!(order, dirs);
        assert_eq!(app.active, 2, "repo chọn lúc tắt app được chọn lại");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Đóng tab repo phải hỏi trước, không đóng ngay (bản GPUI `workspace.rs:465`).
    #[test]
    fn closing_repo_asks_first() {
        let dir = std::env::temp_dir().join(format!("bp-close-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::process::Command::new("git").arg("-C").arg(&dir).args(["init", "-q"]).output().unwrap();
        let mut app = Workspace::new(Settings::default(), vec![dir.clone()]);
        let mut target = Offscreen::new(1200.0, 800.0, 1.0).unwrap();
        let mut ctx = Context::new(Theme::dark());
        ctx.frame(&mut target, &mut app);
        app.ask_close(0);
        for _ in 0..3 {
            ctx.frame(&mut target, &mut app);
        }
        assert_eq!(app.tabs.len(), 1, "tab still open while the dialog asks");
        assert!(app.closing.is_some(), "close dialog shown");
        // Enter = xác nhận đóng.
        ctx.input.push_key(Key::Enter);
        ctx.frame(&mut target, &mut app);
        ctx.frame(&mut target, &mut app);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Hẹn tắt máy khi AI không chạy: hộp đếm ngược mở ngay, Esc thì thôi hẹn (không tắt máy).
    /// Ảnh để soát: `BP_SHUTDOWN_SNAP=/tmp/s.png cargo test -p branchpad shutdown_countdown`.
    #[test]
    fn shutdown_countdown_can_be_cancelled() {
        let dir = std::env::temp_dir().join(format!("bp-shutdown-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::process::Command::new("git").arg("-C").arg(&dir).args(["init", "-q"]).output().unwrap();
        let mut app = Workspace::new(Settings::default(), vec![dir.clone()]);
        let mut target = Offscreen::new(1200.0, 800.0, 1.0).unwrap();
        let mut ctx = Context::new(Theme::dark());
        ctx.frame(&mut target, &mut app);
        app.shutdown.toggle();
        ui_frames(&mut ctx, &mut target, &mut app);
        assert!(app.shutdown.dialog_opened, "countdown dialog shown");
        if let Ok(out) = std::env::var("BP_SHUTDOWN_SNAP") {
            let snap = target.snapshot();
            branchpad_chat::snapshot::write_png(std::path::Path::new(&out), snap.width, snap.height, &snap.pixels).unwrap();
        }
        ctx.input.push_key(Key::Escape);
        ui_frames(&mut ctx, &mut target, &mut app);
        assert!(!app.shutdown.armed, "Esc cancels the shutdown");
        assert!(!app.shutdown.dialog_opened);
        assert!(app.shutdown.pending.is_none(), "never powered off");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Cây file: bấm file rồi F2 mở hộp đổi tên (bấm sang trình soạn thì F2 thôi đổi tên); kéo file thả vào trình
    /// soạn thì mở hẳn, thả vào panel AI thì thành chip trên ô soạn.
    #[test]
    fn file_tree_f2_rename_and_drag_out() {
        let dir = std::env::temp_dir().join(format!("bp-treedrag-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("sub/x.txt"), "x").unwrap();
        std::fs::write(dir.join("a.txt"), "a\n").unwrap();
        std::fs::write(dir.join("b.txt"), "b\n").unwrap();
        let dir = dir.canonicalize().unwrap();
        let mut settings = Settings::default();
        settings.repo_state.insert(dir.clone(), branchpad_core::settings::RepoState { show_agent: true, ..Default::default() });
        let mut app = Workspace::new(settings, vec![dir.clone()]);
        let mut target = Offscreen::new(1440.0, 900.0, 1.0).unwrap();
        let mut ctx = Context::new(Theme::dark());
        let mut frames = |ctx: &mut Context, app: &mut Workspace, n: usize| {
            for _ in 0..n {
                ctx.frame(&mut target, app);
            }
        };
        frames(&mut ctx, &mut app, 4);
        // Vị trí dòng theo cây lúc này (bấm thư mục mở nó ra, các dòng dưới dịch xuống).
        let row_at = |app: &Workspace, name: &str| {
            let names: Vec<String> = app.tabs[0].tree.rows().iter().map(|r| r.entry.name.clone()).collect();
            let r = app.tabs[0].tree_rect;
            let i = names.iter().position(|n| n == name).unwrap_or_else(|| panic!("{name} in {names:?}"));
            (r.x + 60.0, r.y + (i as f32 + 0.5) * crate::style::row_h())
        };
        // Nhấn ở `from`, kéo qua các điểm giữa, thả ở `to` (from == to: bấm thường).
        let drag = |ctx: &mut Context, app: &mut Workspace, frames: &mut dyn FnMut(&mut Context, &mut Workspace, usize), from: (f32, f32), to: (f32, f32)| {
            ctx.input.pointer = Some(from);
            (ctx.input.pressed, ctx.input.down) = (true, true);
            frames(ctx, app, 1);
            ctx.input.pressed = false;
            for k in 1..=6 {
                let t = k as f32 / 6.0;
                ctx.input.pointer = Some((from.0 + (to.0 - from.0) * t, from.1 + (to.1 - from.1) * t));
                frames(ctx, app, 1);
            }
            (ctx.input.down, ctx.input.released) = (false, true);
            frames(ctx, app, 1);
            ctx.input.released = false;
            frames(ctx, app, 3);
        };
        assert!(app.tabs[0].tree_rect.h > 0.0, "tree laid out");
        // Bấm a.txt (mở tab xem nhanh, trình soạn lấy focus) rồi F2: hỏi tên mới cho a.txt.
        let a = row_at(&app, "a.txt");
        drag(&mut ctx, &mut app, &mut frames, a, a);
        assert_eq!(app.tabs[0].files_sel, vec![dir.join("a.txt")]);
        ctx.input.push_key(Key::F2);
        frames(&mut ctx, &mut app, 2);
        assert!(matches!(&app.tabs[0].prompt, Some((crate::repo::Prompt::RenameFile { path }, _, _)) if *path == dir.join("a.txt")), "F2 renames the selected file");
        app.tabs[0].prompt = None;
        frames(&mut ctx, &mut app, 2);
        // Bấm thư mục: chọn nó, F2 đổi tên thư mục.
        let sub = row_at(&app, "sub");
        drag(&mut ctx, &mut app, &mut frames, sub, sub);
        ctx.input.push_key(Key::F2);
        frames(&mut ctx, &mut app, 2);
        assert!(matches!(&app.tabs[0].prompt, Some((crate::repo::Prompt::RenameFile { path }, _, _)) if *path == dir.join("sub")), "F2 renames the selected folder");
        app.tabs[0].prompt = None;
        frames(&mut ctx, &mut app, 2);
        // Bấm vào trình soạn: F2 không còn thuộc về cây file.
        let r = app.tabs[0].editor.tabs[0].view.view_rect;
        assert!(r.w > 0.0, "editor laid out");
        let inside = (r.x + 100.0, r.y + 8.0);
        drag(&mut ctx, &mut app, &mut frames, inside, inside);
        ctx.input.push_key(Key::F2);
        frames(&mut ctx, &mut app, 2);
        assert!(app.tabs[0].prompt.is_none(), "F2 in the editor does not rename");
        // Kéo b.txt thả vào giữa trình soạn: mở hẳn (không phải tab xem nhanh).
        let center = (r.x + r.w / 2.0, r.y + r.h / 2.0);
        let b = row_at(&app, "b.txt");
        drag(&mut ctx, &mut app, &mut frames, b, center);
        let ed = &app.tabs[0].editor;
        let b = ed.tabs.iter().find(|t| t.path == dir.join("b.txt")).expect("b.txt opened by drop");
        assert!(!b.transient, "dropped file is pinned");
        assert_eq!(ed.active_path(), Some(dir.join("b.txt").as_path()));
        // Kéo a.txt rồi thư mục sub thả vào panel AI: hai chip trên ô soạn.
        let pr = app.tabs[0].chat.panel_rect;
        assert!(pr.w > 0.0, "AI panel laid out");
        let chat = (pr.x + pr.w / 2.0, pr.y + pr.h / 2.0);
        let (a, sub) = (row_at(&app, "a.txt"), row_at(&app, "sub"));
        drag(&mut ctx, &mut app, &mut frames, a, chat);
        drag(&mut ctx, &mut app, &mut frames, sub, chat);
        assert_eq!(app.tabs[0].chat.files, vec![dir.join("a.txt"), dir.join("sub")], "dropped files become chips");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn typing(agent: bool) {
        let dir = std::env::temp_dir().join(format!("bp-e2e-{}-{agent}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let git = |args: &[&str]| std::process::Command::new("git").arg("-C").arg(&dir).args(args).output().unwrap();
        git(&["init", "-q"]);
        std::fs::write(dir.join("a.rs"), "fn main() {}\n").unwrap();
        std::env::set_var("BRANCHPAD_DEMO", "files");
        std::env::set_var("BRANCHPAD_DEMO_FILE", "a.rs");
        let mut settings = Settings::default();
        let key = dir.canonicalize().unwrap();
        settings.repo_state.insert(key, branchpad_core::settings::RepoState { show_agent: agent, ..Default::default() });
        let mut app = Workspace::new(settings, vec![dir.clone()]);
        let mut target = Offscreen::new(1440.0, 900.0, 1.0).unwrap();
        let mut ctx = Context::new(Theme::dark());
        for _ in 0..4 {
            ctx.frame(&mut target, &mut app);
        }
        let r = app.tabs[0].editor.tabs[0].view.view_rect;
        assert!(r.w > 0.0, "editor laid out: {r:?}");
        // Bấm vào giữa dòng đầu.
        ctx.input.pointer = Some((r.x + 200.0, r.y + 8.0));
        ctx.input.pressed = true;
        ctx.input.down = true;
        ctx.frame(&mut target, &mut app);
        ctx.input.pressed = false;
        ctx.input.down = false;
        ctx.input.released = true;
        ctx.frame(&mut target, &mut app);
        ctx.input.released = false;
        for _ in 0..3 {
            ctx.frame(&mut target, &mut app);
        }
        assert!(app.tabs[0].editor.tabs[0].view.focus, "editor focused after click");
        ctx.input.text = "xin chào".into();
        ctx.frame(&mut target, &mut app);
        ctx.input.text.clear();
        ctx.frame(&mut target, &mut app);
        let text = app.tabs[0].editor.tabs[0].view.buf.text();
        assert!(text.contains("xin chào"), "typed text in buffer: {text:?}");
        ctx.input.push_key(Key::Enter);
        ctx.frame(&mut target, &mut app);
        ctx.frame(&mut target, &mut app);
        assert!(app.tabs[0].editor.tabs[0].view.buf.lines.len() >= 3, "{:?}", app.tabs[0].editor.tabs[0].view.buf.lines);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
