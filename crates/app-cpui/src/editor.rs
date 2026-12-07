//! Cột phải: trình soạn tạm (GĐ5a của plan). Xem file bằng chữ đơn cách có số dòng (chỉ dựng dòng đang
//! thấy); bấm Sửa thì sửa bằng ô nhập nhiều dòng của CPUI (chữ thường, chưa tô màu). Bộ soạn thật là GĐ5b.

use std::path::{Path, PathBuf};

use cpui::{Font, IconName, Rect, Sizing, Ui};

use crate::style;
use crate::widgets::{fit, font, font_xs, icon_v, text_v};

use crate::repo::RepoTab;
use crate::t;

/// Không mở file lớn hơn (giống bản GPUI).
const MAX_BYTES: u64 = 20 * 1024 * 1024;
const LINE_H: f32 = 20.0;

pub struct FileTab {
    pub path: PathBuf,
    text: String,
    /// Nội dung trên đĩa (so để biết chưa lưu).
    saved: String,
    lines: Vec<String>,
    editing: bool,
}

impl FileTab {
    pub fn dirty(&self) -> bool {
        self.text != self.saved
    }

    fn set_lines(&mut self) {
        self.lines = self.text.split('\n').map(|l| l.replace('\t', "    ")).collect();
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
}

impl Editor {
    pub fn open(&mut self, path: &Path) {
        if let Some(i) = self.tabs.iter().position(|t| t.path == path) {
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
        if bytes.iter().take(8000).any(|b| *b == 0) {
            self.errors.push(t!("editor.error.binary", name = name));
            return;
        }
        let text = String::from_utf8_lossy(&bytes).into_owned();
        let mut tab = FileTab { path: path.to_path_buf(), saved: text.clone(), text, lines: Vec::new(), editing: false };
        tab.set_lines();
        self.tabs.push(tab);
        self.active = self.tabs.len() - 1;
    }

    pub fn active_path(&self) -> Option<&Path> {
        self.tabs.get(self.active).map(|t| t.path.as_path())
    }

    pub fn save_active(&mut self) -> Result<(), String> {
        let Some(tab) = self.tabs.get_mut(self.active) else { return Ok(()) };
        std::fs::write(&tab.path, &tab.text).map_err(|e| t!("editor.error.save_failed", name = tab.name(), error = e))?;
        tab.saved = tab.text.clone();
        tab.set_lines();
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

    fn close(&mut self, i: usize) {
        if i < self.tabs.len() {
            self.tabs.remove(i);
            if self.active >= self.tabs.len() || self.active > i {
                self.active = self.active.saturating_sub(1);
            }
        }
    }

    /// File đổi trên đĩa (app khác / AI sửa): tải lại nếu trong app chưa sửa.
    pub fn reload_changed(&mut self, paths: &[PathBuf]) {
        for tab in self.tabs.iter_mut().filter(|t| !t.dirty() && paths.contains(&t.path)) {
            if let Ok(text) = std::fs::read_to_string(&tab.path) {
                if text != tab.saved {
                    tab.saved = text.clone();
                    tab.text = text;
                    tab.set_lines();
                }
            }
        }
    }
}

impl RepoTab {
    pub fn editor_pane(&mut self, ui: &mut Ui<'_>) {
        let p = style::pal(ui);
        let agent_on = self.show_agent_flag();
        let ed = &mut self.editor;
        for e in ed.errors.drain(..) {
            self.message = Some((e, crate::repo::MsgKind::Error));
        }
        let mut select = None;
        let mut close = None;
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
            });
            ui.row().h(32).px(4).gap(2).items_center().children(|ui| {
                let b = ui.button("AI").icon(IconName::Sparkle).small().tooltip(t!("repo.toolbar.agent_tooltip"));
                let b = if agent_on { b.outline() } else { b.ghost() };
                b.action(crate::Command::ToggleAgent);
                ui.button("").icon(IconName::PanelRight).small().ghost().tooltip(t!("editor.hide_tooltip")).action(crate::Command::ToggleEditor);
            });
        });
        ui.separator();
        if let Some(i) = select {
            ed.active = i;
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
        let rows = ((ui.window_size().1 - 160.0) / 20.0).max(8.0) as u32;
        if let Some(tab) = ed.tabs.get_mut(ed.active) {
            let rel = tab.path.strip_prefix(self.repo.workdir()).unwrap_or(&tab.path).display().to_string();
            ui.row().w_fill().px(10).py(4).gap(8).items_center().children(|ui| {
                ui.text(&rel).muted().text_sm().truncate().w_fill();
                if tab.editing {
                    save = ui.button(t!("actions.file.save")).icon(IconName::Save).small().ghost().disabled(!tab.dirty()).clicked();
                    if ui.button("Done").small().outline().clicked() {
                        tab.editing = false;
                        tab.set_lines();
                    }
                } else if ui.button("Edit").icon(IconName::Edit).small().outline().clicked() {
                    tab.editing = true;
                }
            });
            ui.separator();
            if tab.editing {
                ui.column().fill().p(6).children(|ui| {
                    ui.textarea(&mut tab.text).multiline(rows).autofocus();
                });
            } else {
                let font = Font::mono(13.0);
                let digits = tab.lines.len().to_string().len() as f32;
                let lines = &tab.lines;
                ui.list(lines.len()).row_height(LINE_H).fill().show(|ui, i| {
                    ui.canvas(Sizing::FILL, LINE_H).paint(|p| {
                        let muted = p.theme().muted_foreground;
                        let fg = p.theme().foreground;
                        p.text(font, (8.0, 2.0), format_args!("{:>w$}", i + 1, w = digits as usize), muted);
                        p.text(font, (16.0 + digits * 8.0 + 8.0, 2.0), &lines[i], fg);
                    });
                });
            }
        }
        if let Some(tab) = ed.tabs.get(ed.active) {
            ui.separator();
            let lang = tab.path.extension().map(|e| e.to_string_lossy().to_uppercase()).unwrap_or_else(|| "Plain Text".into());
            ui.row().w_fill().h(22).px(12).items_center().children(|ui| {
                ui.spacer();
                ui.text(format_args!("{} lines · {} · UTF-8", tab.lines.len(), lang)).text_size(style::XS).muted();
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
            let discard = ui
                .alert_dialog("close-file", t!("editor.close.save_title", name = name))
                .description(t!("editor.close.save_detail"))
                .confirm(t!("editor.close.dont_save"))
                .danger()
                .confirmed();
            if discard {
                ed.closing = None;
                ed.close(i);
            } else if !ui.is_dialog_open("close-file") {
                ed.closing = None;
            }
        }
    }
}
