//! Cửa sổ chính: mỗi repo một tab. Bản CPUI chỉ đọc cài đặt của Branchpad (không ghi đè, để chạy
//! song song với bản GPUI); repo đang mở chỉ nhớ trong phiên chạy.

use std::path::PathBuf;

use branchpad_core::Settings;
use cpui::{App, FileDialog, IconName, Rect, Ui};

use crate::repo::RepoTab;
use crate::style::{self, BAR_H, XS};
use crate::widgets::{self, fit, font_xs, icon_v, text_v};
use crate::{t, Command};

/// File cài đặt riêng của bản CPUI (xem `save_state`).
pub const SETTINGS_FILE: &str = "settings-cpui.json";

pub struct Workspace {
    settings: Settings,
    /// Repo chờ mở ở khung hình đầu (cần `Waker`).
    pending: Vec<PathBuf>,
    pub tabs: Vec<RepoTab>,
    /// Tab chờ xác nhận đóng (chỉ số, đã mở hộp hỏi).
    closing: Option<(usize, bool)>,
    /// Repo đang chọn lúc tắt app (chọn lại sau khi mở hết).
    restore_active: Option<PathBuf>,
    /// Lần kiểm tra lưu gần nhất và nội dung đã lưu (chỉ ghi khi đổi).
    saved_at: Option<std::time::Instant>,
    saved_json: String,
    /// Đã phóng to cửa sổ lúc mở app.
    maximized: bool,
    active: usize,
    errors: Vec<String>,
}

impl Workspace {
    pub fn new(settings: Settings, args: Vec<PathBuf>) -> Self {
        let pending = if args.is_empty() { settings.repos.clone() } else { args };
        let restore_active = settings.active_repo.clone();
        Self { settings, pending, tabs: Vec::new(), closing: None, active: 0, errors: Vec::new(), restore_active, saved_at: None, saved_json: String::new(), maximized: false }
    }

    pub fn open(&mut self, ui: &mut Ui<'_>, path: PathBuf) {
        let path = path.canonicalize().unwrap_or(path);
        match RepoTab::open(&path, &self.settings, ui.waker()) {
            Ok(tab) => {
                if let Some(i) = self.tabs.iter().position(|t| t.workdir() == tab.workdir()) {
                    self.active = i;
                } else {
                    self.tabs.push(tab);
                    self.active = self.tabs.len() - 1;
                }
            }
            Err(_) => self.errors.push(t!("workspace.no_repo_found", path = path.display())),
        }
    }

    fn handle_actions(&mut self, ui: &mut Ui<'_>) {
        if ui.action(Command::OpenFolder) {
            ui.show_file_dialog("open", FileDialog::open_folder().title(t!("workspace.open_folder.prompt")));
        }
        if let Some(paths) = ui.file_dialog_result("open").map(<[PathBuf]>::to_vec) {
            for p in paths {
                self.open(ui, p);
            }
        }
        // Mở worktree / repo khác từ một tab (menu worktree).
        let requested: Vec<PathBuf> = self.tabs.iter_mut().flat_map(|t| t.open_requests.drain(..)).collect();
        for p in requested {
            self.open(ui, p);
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

    /// Ghi repo đang mở, repo đang chọn và trạng thái từng repo vào `settings-cpui.json` khi có thay đổi
    /// (kiểm tra tối đa 2 lần / giây). File riêng để chạy song song với bản GPUI không ghi đè nhau.
    fn save_state(&mut self) {
        if std::env::var_os("BRANCHPAD_DEMO").is_some() || self.saved_at.is_some_and(|t| t.elapsed() < std::time::Duration::from_millis(500)) {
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
    fn tab_bar(&mut self, ui: &mut Ui<'_>) {
        let p = style::pal(ui);
        let inset = ui.title_bar_insets().left.max(78.0);
        let mut select = None;
        let mut close = None;
        ui.row().w_fill().h(BAR_H).pl(inset).items_center().bg(p.tab_bar).drag_window().children(|ui| {
            for (i, tab) in self.tabs.iter().enumerate() {
                let active = i == self.active;
                let name = tab.name().to_string();
                let unread = tab.unread;
                let w = 24.0 + 12.0 + 8.0 + name.chars().count() as f32 * 7.2 + 30.0;
                let r = ui.key(tab.workdir(), |ui| {
                    ui.canvas(w.min(240.0), BAR_H).paint(|pt| {
                        let (w, h) = pt.size();
                        if active {
                            pt.rect(Rect::new(0.0, 0.0, w, h), p.tab_active);
                        }
                        pt.rect(Rect::new(w - 1.0, 0.0, 1.0, h), p.border);
                        let fg = if active { p.fg } else { p.muted };
                        icon_v(pt, IconName::GitBranch, 12.0, h, 12.0, if active { p.primary } else { p.muted });
                        let f = if active { font_xs().bold() } else { font_xs() };
                        let label = fit(pt, f, &name, w - 62.0);
                        text_v(pt, f, 32.0, h, &label, fg);
                        text_v(pt, font_xs(), w - 22.0, h, "×", p.muted);
                        // Chấm báo AI xong (bản GPUI: 9 px, xanh #2BFF6E / đỏ #FF3B47, viền trắng).
                        if let Some(ok) = unread {
                            let c = cpui::Color::hex(if ok { 0x2bff6e } else { 0xff3b47 });
                            pt.rounded(Rect::new(18.0, 4.0, 10.0, 10.0), 5.0, cpui::Color::hex(0xffffff).alpha(0.85));
                            pt.rounded(Rect::new(19.0, 5.0, 8.0, 8.0), 4.0, c);
                        }
                    })
                });
                let x = ui.input().pointer.map_or(-1.0, |(px, _)| px - r.rect().x);
                if r.clicked() {
                    if x > r.rect().w - 28.0 {
                        close = Some(i);
                    } else {
                        select = Some(i);
                    }
                }
                if r.middle_clicked() {
                    close = Some(i);
                }
            }
            ui.button("").icon(IconName::Plus).small().ghost().tooltip(t!("workspace.open_folder.tooltip")).action(Command::OpenFolder);
            ui.spacer();
        });
        ui.separator();
        if let Some(i) = select {
            self.active = i;
        }
        if let Some(i) = close {
            self.ask_close(i);
        }
    }

    fn welcome(&mut self, ui: &mut Ui<'_>) {
        let p = style::pal(ui);
        ui.column().fill().items_center().justify_center().gap(16).children(|ui| {
            ui.column().size(64, 64).rounded_lg().bg(p.primary).items_center().justify_center().children(|ui| {
                ui.icon(IconName::GitBranch).size(32).text_color(p.on_primary);
            });
            ui.text("Branchpad").text_size(24).font_bold();
            ui.text(t!("workspace.empty.hint")).muted();
            ui.button(t!("workspace.open_folder.label")).icon(IconName::FolderOpen).primary().action(Command::OpenFolder);
            ui.row().gap(8).items_center().children(|ui| {
                ui.kbd("⌘O");
                ui.text(t!("workspace.open_folder.label")).muted().text_size(XS);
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
        for path in std::mem::take(&mut self.pending) {
            self.open(ui, path);
        }
        if opening {
            if let Some(i) = self.restore_active.take().and_then(|a| self.tabs.iter().position(|t| t.workdir() == a)) {
                self.active = i;
            }
        }
        self.save_state();
        if opening && std::env::var_os("BRANCHPAD_DEMO").is_some() {
            if let Some(tab) = self.tabs.get_mut(self.active) {
                tab.demo();
            }
        }
        self.handle_actions(ui);
        self.close_dialog(ui);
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
            match self.tabs.get_mut(self.active) {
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
        let _ = widgets::DEFAULT_ROW_H;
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
        for _ in 0..3 {
            ctx.frame(&mut target, &mut app);
        }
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
        for _ in 0..3 {
            ctx.frame(&mut target, &mut app);
        }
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
