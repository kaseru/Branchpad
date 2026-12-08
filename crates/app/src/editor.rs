//! Cột phải: các tab file, mỗi tab là một trình soạn code (`code.rs`): tô màu, số dòng, đánh dấu dòng so với
//! git, tìm / thay. Thanh tab và thanh trạng thái như bản GPUI.

use std::path::{Path, PathBuf};

use cpui::{FileDialog, FileDialogOutcome, IconName, Rect, Ui};

use crate::code::CodeView;
use crate::image_view::{self, ImageView};
use crate::style;
use crate::widgets::{fit, font, font_xs, icon_v, text_v};

use crate::repo::RepoTab;
use crate::t;

/// Không mở file lớn hơn (giống bản GPUI).
const MAX_BYTES: u64 = 20 * 1024 * 1024;

pub struct FileTab {
    pub path: PathBuf,
    pub view: CodeView,
    /// Phiên bản nội dung lúc lưu / mở (khác = chưa lưu).
    saved_version: u64,
    /// File đổi trên đĩa trong lúc còn sửa chưa lưu: hiện dải "Reload / Keep mine" (bản GPUI).
    pub conflict: bool,
    /// File ảnh (PNG, JPEG, WebP, GIF, SVG): hiện ảnh thay cho trình soạn, `view` để trống, không lưu.
    pub image: Option<ImageView>,
    /// Tự lưu: phiên bản nội dung lần cuối thấy đổi và lúc đó.
    edited: Option<(u64, std::time::Instant)>,
    /// File mới chưa đặt tên ("Untitled-N", như VSCode): `path` chỉ là chỗ giữ, chưa có trên đĩa;
    /// lưu lần đầu thì hỏi nơi lưu.
    pub untitled: bool,
}

impl FileTab {
    pub fn dirty(&self) -> bool {
        self.view.buf.version != self.saved_version
    }

    pub fn name(&self) -> String {
        self.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
    }
}

#[derive(Default)]
pub struct Editor {
    pub tabs: Vec<FileTab>,
    pub active: usize,
    /// Lỗi mở / lưu chờ báo.
    errors: Vec<String>,
    /// Tab chờ hỏi "lưu không" trước khi đóng.
    /// (tab, đã mở hộp hỏi chưa).
    closing: Option<(usize, bool)>,
    /// Cài đặt "Auto Save": lưu file 1 giây sau khi ngừng gõ.
    pub auto_save: bool,
    /// Tab "Untitled" chờ hộp chọn nơi lưu: (tab, đóng sau khi lưu, đã mở hộp chưa).
    save_as: Option<(usize, bool, bool)>,
}

impl Editor {
    pub fn with_auto_save(auto_save: bool) -> Self {
        Self { auto_save, ..Self::default() }
    }

    /// Mở file; `base` là nội dung trong git (HEAD) để đánh dấu dòng thêm / sửa / xoá.
    pub fn open(&mut self, path: &Path, base: Option<String>) {
        if let Some(i) = self.tabs.iter().position(|t| t.path == path && !t.untitled) {
            self.active = i;
            return;
        }
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        if std::fs::metadata(path).is_ok_and(|m| m.len() > MAX_BYTES) {
            self.errors.push(t!("editor.error.too_large", path = path.display()));
            return;
        }
        let bytes = match std::fs::read(path) {
            Ok(b) => b,
            Err(e) => {
                self.errors.push(format!("{}: {e}", path.display()));
                return;
            }
        };
        if image_view::is_image(path) {
            let view = CodeView::new("", path, None);
            let image = Some(ImageView::load(path));
            self.tabs.push(FileTab { path: path.to_path_buf(), saved_version: view.buf.version, view, conflict: false, image, edited: None, untitled: false });
            self.active = self.tabs.len() - 1;
            return;
        }
        // Có byte 0 hoặc không phải UTF-8 (Latin-1, Shift-JIS…): không mở, vì lưu lại sẽ ghi hỏng file (như bản GPUI).
        let text = match String::from_utf8(bytes) {
            Ok(t) if !t.as_bytes().iter().take(8000).any(|b| *b == 0) => t,
            _ => {
                self.errors.push(t!("editor.error.binary", name = name));
                return;
            }
        };
        let view = CodeView::new(&text, path, base);
        self.tabs.push(FileTab { path: path.to_path_buf(), saved_version: view.buf.version, view, conflict: false, image: None, edited: None, untitled: false });
        self.active = self.tabs.len() - 1;
    }

    /// Cmd+N / bấm đúp chỗ trống trên thanh tab: mở tab "Untitled-N" trống, chưa cần tên;
    /// lưu lần đầu mới hỏi nơi lưu (như bản GPUI / VSCode).
    pub fn new_untitled(&mut self, root: &Path) {
        let n = (1..).find(|n| !self.tabs.iter().any(|t| t.untitled && t.name() == format!("Untitled-{n}"))).unwrap_or(1);
        let path = root.join(format!("Untitled-{n}"));
        let view = CodeView::new("", &path, None);
        self.tabs.push(FileTab { path, saved_version: view.buf.version, view, conflict: false, image: None, edited: None, untitled: true });
        self.active = self.tabs.len() - 1;
    }

    /// Lưu mọi tab chưa lưu (Cmd+Shift+S), trừ tab chưa đặt tên. Trả về lỗi đầu tiên.
    pub fn save_all(&mut self) -> Result<(), String> {
        let keep = self.active;
        let mut first = Ok(());
        for i in 0..self.tabs.len() {
            if self.tabs[i].dirty() && !self.tabs[i].untitled {
                self.active = i;
                if let Err(e) = self.save_active() {
                    first = first.and(Err(e));
                }
            }
        }
        self.active = keep;
        first
    }

    /// Tab kế / trước (Ctrl+Tab / Ctrl+Shift+Tab).
    pub fn cycle(&mut self, step: isize) {
        let n = self.tabs.len() as isize;
        if n > 0 {
            self.active = ((self.active as isize + step).rem_euclid(n)) as usize;
        }
    }

    /// Đưa con trỏ tới dòng `line` (từ 1) của tab đang chọn.
    pub fn goto_line(&mut self, line: usize) {
        if let Some(tab) = self.tabs.get_mut(self.active) {
            tab.view.goto(line);
        }
    }

    pub fn active_path(&self) -> Option<&Path> {
        self.tabs.get(self.active).map(|t| t.path.as_path())
    }

    pub fn save_active(&mut self) -> Result<(), String> {
        self.save_tab(self.active)
    }

    /// Tự lưu (cài đặt Auto Save): tab chưa lưu, không xung đột với bản trên đĩa, ngừng gõ 1 giây thì lưu.
    /// Trả về `true` khi còn tab chờ lưu (cần vẽ lại sau).
    fn auto_save_tick(&mut self) -> bool {
        if !self.auto_save {
            return false;
        }
        let mut waiting = false;
        for i in 0..self.tabs.len() {
            let tab = &mut self.tabs[i];
            if !tab.dirty() || tab.conflict || tab.image.is_some() || tab.untitled {
                tab.edited = None;
                continue;
            }
            let v = tab.view.buf.version;
            match tab.edited {
                Some((seen, at)) if seen == v && at.elapsed() >= std::time::Duration::from_secs(1) => {
                    tab.edited = None;
                    if let Err(e) = self.save_tab(i) {
                        self.errors.push(e);
                    }
                }
                Some((seen, _)) if seen == v => waiting = true,
                _ => {
                    tab.edited = Some((v, std::time::Instant::now()));
                    waiting = true;
                }
            }
        }
        waiting
    }

    fn save_tab(&mut self, i: usize) -> Result<(), String> {
        let Some(tab) = self.tabs.get_mut(i) else { return Ok(()) };
        if tab.image.is_some() {
            return Ok(());
        }
        if tab.untitled {
            // Chưa có tên: hỏi nơi lưu (hộp lưu file của hệ thống), lưu xong mới ghi.
            self.save_as.get_or_insert((i, false, false));
            return Ok(());
        }
        std::fs::write(&tab.path, tab.view.buf.text_for_disk()).map_err(|e| t!("editor.error.save_failed", name = tab.name(), error = e))?;
        tab.saved_version = tab.view.buf.version;
        Ok(())
    }

    /// Đóng tab đang chọn; chưa lưu thì hỏi trước.
    pub fn close_active(&mut self) {
        if self.tabs.get(self.active).is_some_and(FileTab::dirty) {
            self.closing = Some((self.active, false));
        } else {
            self.close(self.active);
        }
    }

    /// Hộp chọn nơi lưu đã chọn xong `path`: ghi file, đổi tab "Untitled" thành file thật (tên, tô màu).
    fn finish_save_as(&mut self, i: usize, path: &Path, close_after: bool) -> Result<(), String> {
        let Some(tab) = self.tabs.get_mut(i).filter(|t| t.untitled) else { return Ok(()) };
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        path.parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(path, tab.view.buf.text_for_disk()))
            .map_err(|e| t!("editor.error.save_failed", name = name, error = e))?;
        tab.path = path.to_path_buf();
        tab.untitled = false;
        tab.view.set_path(path);
        tab.saved_version = tab.view.buf.version;
        let mut i = i;
        // File này có thể đang mở ở tab khác (lưu đè file có sẵn): bỏ tab cũ, giữ tab vừa lưu.
        if let Some(j) = (0..self.tabs.len()).find(|&j| j != i && self.tabs[j].path == path && !self.tabs[j].untitled) {
            self.close(j);
            i -= usize::from(j < i);
        }
        if close_after {
            self.close(i);
        }
        Ok(())
    }

    fn close(&mut self, i: usize) {
        if i < self.tabs.len() {
            self.tabs.remove(i);
            // Hộp lưu đang chờ trỏ theo số thứ tự tab: dời theo.
            self.save_as = match self.save_as {
                Some((j, ..)) if j == i => None,
                Some((j, c, o)) if j > i => Some((j - 1, c, o)),
                x => x,
            };
            if self.active >= self.tabs.len() || self.active > i {
                self.active = self.active.saturating_sub(1);
            }
        }
    }

    /// File đổi trên đĩa (app khác / AI sửa): tải lại nếu trong app chưa sửa.
    /// Trả về tên các file đổi trên đĩa trong lúc còn sửa chưa lưu (không tải lại, hiện dải hỏi).
    pub fn reload_changed(&mut self, paths: &[PathBuf]) -> Vec<String> {
        let mut conflicts = Vec::new();
        for tab in self.tabs.iter_mut().filter(|t| !t.untitled && paths.contains(&t.path)) {
            if tab.image.is_some() {
                tab.image = Some(ImageView::load(&tab.path));
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&tab.path) else { continue };
            if text.replace("\r\n", "\n") == tab.view.buf.text() {
                continue;
            }
            if tab.dirty() {
                if !tab.conflict {
                    tab.conflict = true;
                    conflicts.push(tab.name());
                }
            } else {
                tab.view.reload(&text);
                tab.saved_version = tab.view.buf.version;
            }
        }
        conflicts
    }
}

impl RepoTab {
    pub fn editor_pane(&mut self, ui: &mut Ui<'_>) {
        let p = style::pal(ui);
        let agent_on = self.show_agent_flag();
        let (ai_busy, ai_wait) = (self.ai_running(), self.ai_waiting());
        let root = self.repo.workdir().to_path_buf();
        let ed = &mut self.editor;
        if ed.auto_save_tick() {
            ui.request_repaint_after(std::time::Duration::from_millis(250));
        }
        for e in ed.errors.drain(..) {
            self.message = Some((e, crate::repo::MsgKind::Error));
        }
        let mut select = None;
        let mut close = None;
        let mut new_file = false;
        // Thanh tab (bản GPUI `editor.rs:1211`): cao 32, nền thanh tab, mỗi tab viền phải, tab chọn nổi nền.
        ui.row().w_fill().h(32).items_center().bg(p.tab_bar).children(|ui| {
            ui.scroll().flex_row().w_fill().h(32).children(|ui| {
                for (i, tab) in ed.tabs.iter().enumerate() {
                    let active = i == ed.active;
                    let name = tab.name();
                    let dirty = tab.dirty();
                    let w = 12.0 + 16.0 + 8.0 + name.chars().count() as f32 * 7.6 + 8.0 + 14.0 + 12.0;
                    let r = ui.key(&tab.path, |ui| {
                        ui.canvas(w.min(260.0), 32).paint(|pt| {
                            let (w, h) = pt.size();
                            if active {
                                pt.rect(Rect::new(0.0, 0.0, w, h), p.tab_active);
                            }
                            pt.rect(Rect::new(w - 1.0, 0.0, 1.0, h), p.border);
                            let (ic, c) = style::file_icon(&name);
                            icon_v(pt, ic, 12.0, h, 16.0, c);
                            let fg = if active { p.fg } else { p.muted };
                            let label = fit(pt, font(), &name, w - 66.0);
                            text_v(pt, font(), 36.0, h, &label, fg);
                            text_v(pt, font_xs(), w - 24.0, h, if dirty { "●" } else { "×" }, p.muted);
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
                // Bấm đúp chỗ trống trên thanh tab: file mới (như bản GPUI / VSCode).
                if ui.canvas(cpui::Sizing::FILL, 32).paint(|_| {}).double_clicked() {
                    new_file = true;
                }
            });
            ui.row().h(32).px(4).gap(2).items_center().children(|ui| {
                // AI đang chạy: vòng xoay động cạnh nút (bản GPUI hiện vòng xoay trên thanh tab trình soạn).
                if ai_busy {
                    ui.spinner().size(14);
                }
                let b = ui.button(if ai_wait { "AI ●" } else { "AI" }).icon(IconName::Sparkle).small().tooltip(if ai_wait { t!("agent.permission.waiting") } else { t!("repo.toolbar.agent_tooltip") });
                let b = if agent_on { b.outline() } else { b.ghost() };
                b.action(crate::Command::ToggleAgent);
                ui.button("").icon(IconName::PanelRight).small().ghost().tooltip(t!("editor.hide_tooltip")).action(crate::Command::ToggleEditor);
            });
        });
        ui.separator();
        if let Some(i) = select {
            ed.active = i;
        }
        if new_file {
            ed.new_untitled(&root);
        }
        if let Some(i) = close {
            ed.active = i;
            ed.close_active();
        }
        if ed.tabs.is_empty() {
            ui.column().fill().items_center().justify_center().gap(6).children(|ui| {
                ui.text(t!("editor.empty.open_hint")).muted().text_size(style::SM);
                ui.text(t!("editor.empty.quick_open_hint")).muted().text_size(style::XS);
            });
            return;
        }
        let mut save = false;
        let theme_id = style::theme_id();
        if let Some(tab) = ed.tabs.get_mut(ed.active) {
            // File đổi trên đĩa khi còn sửa chưa lưu (bản GPUI `editor.rs:1559`).
            if tab.conflict {
                let (mut reload, mut keep) = (false, false);
                ui.row().w_fill().px(12).py(6).gap(8).items_center().bg(p.warning.alpha(0.15)).children(|ui| {
                    ui.text(t!("editor.conflict.message", name = tab.name())).text_size(style::XS).w_fill();
                    reload = ui.button(t!("editor.conflict.reload")).small().clicked();
                    keep = ui.button(t!("editor.conflict.keep")).small().ghost().clicked();
                });
                if reload {
                    if let Ok(text) = std::fs::read_to_string(&tab.path) {
                        tab.view.reload(&text);
                        tab.saved_version = tab.view.buf.version;
                    }
                    tab.conflict = false;
                }
                if keep {
                    tab.conflict = false;
                }
            }
            if let Some(img) = tab.image.as_mut() {
                img.show(ui);
                ui.separator();
                let status = img.status();
                ui.row().w_fill().h(22).px(12).gap(8).items_center().children(|ui| {
                    ui.spacer();
                    ui.text(status).text_size(style::XS).muted();
                });
                return;
            }
            save |= tab.view.show(ui, &theme_id).save;
            // Thanh trạng thái: Ln, Col · số dòng · ngôn ngữ · UTF-8.
            ui.separator();
            let b = &tab.view.buf;
            let col = b.lines[b.cur.line][..b.cur.col].chars().count() + 1;
            let dirty = tab.dirty();
            ui.row().w_fill().h(22).px(12).gap(8).items_center().children(|ui| {
                if dirty {
                    ui.text("●").text_size(style::XS).muted();
                }
                ui.spacer();
                ui.text(format_args!("Ln {}, Col {} · {} lines · {} · UTF-8", b.cur.line + 1, col, b.lines.len(), tab.view.language()))
                    .text_size(style::XS)
                    .muted();
            });
        }
        if save {
            if let Err(e) = ed.save_active() {
                self.message = Some((e, crate::repo::MsgKind::Error));
            }
        }
        if let Some((i, opened)) = ed.closing {
            if !opened {
                ui.open_dialog("close-file");
                ed.closing = Some((i, true));
            }
            let name = ed.tabs.get(i).map(FileTab::name).unwrap_or_default();
            // Cancel / Don't Save / Save như bản GPUI (`editor.rs:994`): Save ghi file rồi đóng.
            let mut answer = None;
            ui.dialog("close-file").children(|ui| {
                ui.column().w(440).gap(12).children(|ui| {
                    ui.text(t!("editor.close.save_title", name = &name)).font_bold();
                    ui.text(t!("editor.close.save_detail")).text_size(style::SM).muted();
                    ui.row().w_fill().gap(8).children(|ui| {
                        if ui.button(t!("editor.close.dont_save")).danger().clicked() {
                            answer = Some(1);
                        }
                        ui.spacer();
                        if ui.button(t!("common.cancel")).clicked() || ui.key_pressed(cpui::Key::Escape) {
                            answer = Some(0);
                        }
                        if ui.button(t!("editor.close.save")).primary().clicked() || ui.key_pressed(cpui::Key::Enter) {
                            answer = Some(2);
                        }
                    });
                });
            });
            match answer {
                Some(0) => {
                    ed.closing = None;
                    ui.close_dialog("close-file");
                }
                Some(1) => {
                    ed.closing = None;
                    ui.close_dialog("close-file");
                    ed.close(i);
                }
                Some(_) => {
                    ed.closing = None;
                    ui.close_dialog("close-file");
                    ed.active = i;
                    if ed.tabs.get(i).is_some_and(|t| t.untitled) {
                        // Chưa có tên: hỏi nơi lưu, lưu xong mới đóng.
                        ed.save_as = Some((i, true, false));
                    } else {
                        match ed.save_active() {
                            Ok(()) => ed.close(i),
                            Err(e) => self.message = Some((e, crate::repo::MsgKind::Error)),
                        }
                    }
                }
                None if opened && !ui.is_dialog_open("close-file") => ed.closing = None,
                None => {}
            }
        }
        // Lưu tab "Untitled": hộp lưu file của hệ thống, mở ở thư mục repo với tên sẵn "Untitled-N".
        if let Some((i, close_after, shown)) = ed.save_as {
            if !shown {
                let name = ed.tabs.get(i).map(FileTab::name).unwrap_or_default();
                ui.show_file_dialog("save-as", FileDialog::save_file().directory(&root).file_name(name));
                ed.save_as = Some((i, close_after, true));
            }
            match ui.file_dialog_outcome("save-as") {
                Some(FileDialogOutcome::Chosen([path, ..])) => {
                    let path = path.clone();
                    ed.save_as = None;
                    if let Err(e) = ed.finish_save_as(i, &path, close_after) {
                        self.message = Some((e, crate::repo::MsgKind::Error));
                    }
                }
                Some(_) => ed.save_as = None,
                None => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn untitled_tab_is_named_on_first_save() {
        let dir = std::env::temp_dir().join(format!("bp-untitled-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut ed = Editor::with_auto_save(true);
        ed.new_untitled(&dir);
        ed.new_untitled(&dir);
        assert_eq!(ed.tabs[1].name(), "Untitled-2");
        assert!(!dir.join("Untitled-2").exists(), "not on disk yet");
        ed.tabs[1].view.buf.insert("fn main() {}");
        // Cmd+S trên tab chưa đặt tên: không ghi, chờ hộp chọn nơi lưu.
        ed.save_active().unwrap();
        assert_eq!(ed.save_as, Some((1, false, false)));
        assert!(ed.save_all().is_ok() && !dir.join("Untitled-2").exists());
        let path = dir.join("src/main.rs");
        ed.save_as = None;
        ed.finish_save_as(1, &path, false).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "fn main() {}");
        let tab = &ed.tabs[1];
        assert!(!tab.untitled && !tab.dirty() && tab.view.language() == "rust");
        std::fs::remove_dir_all(&dir).ok();
    }
}
