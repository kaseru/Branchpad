//! Cửa sổ chính: mỗi repo một tab. Bản CPUI chỉ đọc cài đặt của Branchpad (không ghi đè, để chạy
//! song song với bản GPUI); repo đang mở chỉ nhớ trong phiên chạy.

use std::path::PathBuf;

use branchpad_core::Settings;
use cpui::{App, FileDialog, IconName, Ui};

use crate::repo::RepoTab;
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
    pub fn new(args: Vec<PathBuf>) -> Self {
        let settings = Settings::load();
        let pending = if args.is_empty() { settings.repos.clone() } else { args };
        Self { settings, pending, tabs: Vec::new(), active: 0, errors: Vec::new() }
    }

    fn open(&mut self, ui: &mut Ui<'_>, path: PathBuf) {
        let path = path.canonicalize().unwrap_or(path);
        match RepoTab::open(&path, &self.settings, ui.waker()) {
            Ok(tab) => {
                // Đã mở thì chỉ chọn tab đó.
                if let Some(i) = self.tabs.iter().position(|t| t.workdir() == tab.workdir()) {
                    self.active = i;
                } else {
                    self.tabs.push(tab);
                    self.active = self.tabs.len() - 1;
                }
            }
            Err(e) => self.errors.push(format!("{}: {e}", path.display())),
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
        self.tabs.remove(i);
        if self.active >= self.tabs.len() {
            self.active = self.tabs.len().saturating_sub(1);
        }
    }

    fn tab_bar(&mut self, ui: &mut Ui<'_>) {
        let mut select = None;
        let mut close = None;
        ui.row().w_fill().px(8).py(4).gap(2).items_center().bg_surface().children(|ui| {
            ui.scroll().flex_row().w_fill().gap(2).children(|ui| {
                for (i, tab) in self.tabs.iter().enumerate() {
                    ui.key(tab.workdir(), |ui| {
                        ui.row().gap(0).items_center().children(|ui| {
                            let b = ui.button(tab.name()).small().icon(IconName::GitBranch);
                            let b = if i == self.active { b.outline() } else { b.ghost() };
                            if b.tooltip(tab.workdir().display()).clicked() {
                                select = Some(i);
                            }
                            if ui.button("").icon(IconName::Close).small().ghost().tooltip(t!("actions.file.close_repo")).clicked() {
                                close = Some(i);
                            }
                        });
                    });
                }
            });
            ui.button("").icon(IconName::FolderOpen).small().ghost().tooltip(t!("workspace.open_folder.tooltip")).action(Command::OpenFolder);
        });
        ui.separator();
        if let Some(i) = select {
            self.active = i;
        }
        if let Some(i) = close {
            self.close(i);
        }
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
        for e in self.errors.drain(..) {
            ui.toast(e);
        }
        ui.column().fill().children(|ui| {
            self.tab_bar(ui);
            match self.tabs.get_mut(self.active) {
                Some(tab) => {
                    ui.set_title(format_args!("{} — Branchpad", tab.name()));
                    tab.show(ui);
                }
                None => {
                    ui.column().fill().items_center().justify_center().children(|ui| {
                        ui.empty(t!("workspace.empty.hint")).icon(IconName::FolderOpen);
                        ui.button(t!("workspace.open_folder.label")).primary().action(Command::OpenFolder);
                    });
                }
            }
        });
        // Các tab không hiện vẫn nhận sự kiện (watcher, việc nền, AI chạy).
        for (i, tab) in self.tabs.iter_mut().enumerate() {
            if i != self.active {
                tab.poll();
            }
        }
    }
}
