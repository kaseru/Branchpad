//! Cửa sổ chính: mỗi repo một tab. Bản CPUI chỉ đọc cài đặt của Branchpad (không ghi đè, để chạy
//! song song với bản GPUI); repo đang mở chỉ nhớ trong phiên chạy.

use std::path::PathBuf;

use branchpad_core::Settings;
use cpui::{App, FileDialog, IconName, Rect, Ui};

use crate::repo::RepoTab;
use crate::style::{self, BAR_H, XS};
use crate::widgets::{self, fit, font_xs, icon_v, text_v};
use crate::{t, Command};

pub struct Workspace {
    settings: Settings,
    /// Repo chờ mở ở khung hình đầu (cần `Waker`).
    pending: Vec<PathBuf>,
    tabs: Vec<RepoTab>,
    active: usize,
    errors: Vec<String>,
}

impl Workspace {
    pub fn new(settings: Settings, args: Vec<PathBuf>) -> Self {
        let pending = if args.is_empty() { settings.repos.clone() } else { args };
        Self { settings, pending, tabs: Vec::new(), active: 0, errors: Vec::new() }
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
                self.close(self.active);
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
            self.close(i);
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
        let opening = !self.pending.is_empty();
        for path in std::mem::take(&mut self.pending) {
            self.open(ui, path);
        }
        if opening && std::env::var_os("BRANCHPAD_DEMO").is_some() {
            if let Some(tab) = self.tabs.get_mut(self.active) {
                tab.demo();
            }
        }
        self.handle_actions(ui);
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
        let _ = widgets::DEFAULT_ROW_H;
    }
}
