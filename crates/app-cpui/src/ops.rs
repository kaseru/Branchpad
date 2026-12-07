//! Hộp nhập tên / hộp xác nhận cho các thao tác git và file, và Cmd+P mở file nhanh.

use branchpad_core::file_tree;
use branchpad_core::git::ResetMode;
use cpui::{IconName, Key, Ui};

use crate::repo::{Confirm, Prompt, RepoTab};
use crate::style::{self, SM, XS};
use crate::t;

impl RepoTab {
    pub fn dialogs(&mut self, ui: &mut Ui<'_>) {
        self.prompt_dialog(ui);
        self.confirm_dialog(ui);
    }

    fn prompt_dialog(&mut self, ui: &mut Ui<'_>) {
        let Some((prompt, mut text, opened)) = self.prompt.take() else { return };
        if !opened {
            ui.open_dialog("prompt");
            if let Prompt::RenameBranch { old } = &prompt {
                text = old.clone();
            }
            if let Prompt::RenameFile { path } = &prompt {
                text = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            }
        }
        let title = match &prompt {
            Prompt::NewBranch { .. } => t!("sidebar.prompt.new_branch").to_string(),
            Prompt::NewTag { .. } => t!("sidebar.prompt.new_tag").to_string(),
            Prompt::RenameBranch { .. } => t!("sidebar.menu.rename").trim_end_matches('…').to_string(),
            Prompt::TrackRemote { .. } => t!("sidebar.menu.track").trim_end_matches('…').to_string(),
            Prompt::NewFile { .. } => t!("sidebar.prompt.new_file").to_string(),
            Prompt::NewFolder { .. } => t!("sidebar.prompt.new_folder").to_string(),
            Prompt::RenameFile { .. } => t!("sidebar.menu.rename").trim_end_matches('…').to_string(),
            Prompt::Stash => t!("repo.toolbar.stash_tooltip").to_string(),
        };
        let mut submit = false;
        let mut cancel = false;
        ui.dialog("prompt").title(&title).children(|ui| {
            ui.column().w(440).gap(12).children(|ui| {
                submit |= ui.text_input(&mut text).autofocus().submitted();
                ui.row().w_fill().gap(8).children(|ui| {
                    ui.spacer();
                    cancel = ui.button(t!("common.cancel")).clicked();
                    submit |= ui.button("OK").primary().disabled(text.trim().is_empty() && !matches!(prompt, Prompt::Stash)).clicked();
                });
            });
        });
        if cancel || (!submit && opened && !ui.is_dialog_open("prompt")) {
            ui.close_dialog("prompt");
            return;
        }
        if !submit {
            self.prompt = Some((prompt, text, true));
            return;
        }
        ui.close_dialog("prompt");
        let name = text.trim().to_string();
        match prompt {
            Prompt::NewBranch { start } => {
                let done = name.clone();
                self.git(t!("sidebar.op.checkout").into(), done, move |r| r.create_branch(&name, start.as_deref(), true));
            }
            Prompt::NewTag { rev } => {
                // "tên : lời nhắn" = tag có chú thích.
                let (tag, msg) = match name.split_once(" : ") {
                    Some((a, b)) => (a.trim().to_string(), Some(b.trim().to_string())),
                    None => (name.clone(), None),
                };
                let done = tag.clone();
                self.git(t!("detail.loading").into(), done, move |r| r.create_tag(&tag, &rev, msg.as_deref()));
            }
            Prompt::RenameBranch { old } => {
                let done = name.clone();
                self.git(t!("detail.loading").into(), done, move |r| r.rename_branch(&old, &name));
            }
            Prompt::TrackRemote { remote_branch } => {
                let done = name.clone();
                self.git(t!("sidebar.op.checkout").into(), done, move |r| r.track_remote_branch(&remote_branch, &name));
            }
            Prompt::NewFile { dir } => match file_tree::create_file(&dir, &name) {
                Ok(p) => {
                    self.tree.refresh_all(&self.repo);
                    self.open_in_editor(&p);
                }
                Err(e) => self.note(e.to_string(), true),
            },
            Prompt::NewFolder { dir } => {
                if let Err(e) = file_tree::create_dir(&dir, &name) {
                    self.note(e.to_string(), true);
                }
                self.tree.refresh_all(&self.repo);
            }
            Prompt::RenameFile { path } => {
                if let Err(e) = file_tree::rename(&path, &name) {
                    self.note(e.to_string(), true);
                }
                self.tree.refresh_all(&self.repo);
            }
            Prompt::Stash => {
                self.git(t!("detail.loading").into(), "Stash".into(), move |r| r.stash_push(&name));
            }
        }
    }

    fn confirm_dialog(&mut self, ui: &mut Ui<'_>) {
        let Some((c, opened)) = self.confirm.take() else { return };
        if !opened {
            ui.open_dialog("confirm");
        }
        let short = |s: &str| s.chars().take(8).collect::<String>();
        let (title, detail, ok) = match &c {
            Confirm::DeleteBranch(n) | Confirm::DeleteRemoteBranch(n) | Confirm::DeleteTag(n) | Confirm::DropStash(n) => {
                (format!("{} {n}?", t!("sidebar.menu.delete").trim_end_matches('…')), String::new(), t!("sidebar.menu.delete").trim_end_matches('…').to_string())
            }
            Confirm::ResetHard(id) => (t!("history.menu.reset_hard").trim_end_matches('…').to_string(), short(id), "Reset".into()),
            Confirm::Trash(p) => (t!("sidebar.file_menu.delete").trim_end_matches('…').to_string(), p.display().to_string(), t!("sidebar.file_menu.delete").trim_end_matches('…').to_string()),
            Confirm::ForcePush(b) => (t!("sidebar.menu.force_push").trim_end_matches('…').to_string(), b.clone(), "Push".into()),
            Confirm::CheckoutCommit(id) => (t!("history.checkout.confirm_title", short = short(id)), t!("history.checkout.confirm_detail").to_string(), t!("history.checkout.confirm_ok").to_string()),
            Confirm::Discard(path, untracked) => (
                t!("sidebar.discard.title", what = path.rsplit('/').next().unwrap_or(path)),
                if *untracked { t!("sidebar.discard.detail_untracked") } else { t!("sidebar.discard.detail_unstaged") }.to_string(),
                t!("sidebar.discard.confirm").to_string(),
            ),
        };
        let dialog = ui.alert_dialog("confirm", &title);
        let dialog = if detail.is_empty() { dialog } else { dialog.description(&detail) };
        let confirmed = dialog.confirm(&ok).danger().confirmed();
        if !confirmed {
            if !opened || ui.is_dialog_open("confirm") {
                self.confirm = Some((c, true));
            }
            return;
        }
        match c {
            Confirm::DeleteBranch(n) => self.git(t!("detail.loading").into(), n.clone(), move |r| r.delete_branch(&n, true)),
            Confirm::DeleteRemoteBranch(n) => {
                let (remote, branch) = n.split_once('/').map(|(a, b)| (a.to_string(), b.to_string())).unwrap_or_default();
                self.git(t!("detail.loading").into(), n.clone(), move |r| r.delete_remote_branch(&remote, &branch));
            }
            Confirm::DeleteTag(n) => self.git(t!("detail.loading").into(), n.clone(), move |r| r.delete_tag(&n)),
            Confirm::DropStash(n) => self.git(t!("detail.loading").into(), n.clone(), move |r| r.stash_drop(&n)),
            Confirm::ResetHard(id) => self.git(t!("detail.loading").into(), "Reset".into(), move |r| r.reset(&id, ResetMode::Hard)),
            Confirm::Trash(p) => {
                if let Err(e) = file_tree::delete(&p) {
                    self.note(e.to_string(), true);
                }
                self.tree.refresh_all(&self.repo);
            }
            Confirm::ForcePush(b) => self.push_branch(b, true),
            Confirm::CheckoutCommit(id) => self.git(t!("sidebar.op.checkout").into(), short(&id), move |r| r.checkout_detached(&id)),
            Confirm::Discard(path, untracked) => {
                if let Err(e) = self.repo.discard(&[path.as_str()], untracked) {
                    self.note(e.to_string(), true);
                }
                self.after_index_change();
            }
        }
    }

    /// Cmd+P: tìm file theo tên (khớp mờ), Enter mở file đầu tiên.
    pub fn quick_open(&mut self, ui: &mut Ui<'_>) {
        let Some((mut query, opened)) = self.quick.take() else { return };
        if !opened {
            ui.open_dialog("quick");
            if self.all_files.is_empty() {
                self.all_files = self.repo.list_files().unwrap_or_default();
            }
        }
        let p = style::pal(ui);
        let hits = branchpad_core::fuzzy_filter(&query, &self.all_files, 60);
        let mut open = None;
        let mut enter = false;
        // ↑ / ↓ chọn dòng: ô nhập một dòng giữ hai phím này, nên đọc phím thô của khung hình.
        let keys = &ui.input().keys;
        let (up, down) = (keys.contains(&Key::Up), keys.contains(&Key::Down));
        let n = hits.len();
        if !opened {
            self.quick_sel = 0;
        }
        if n > 0 {
            if down {
                self.quick_sel = (self.quick_sel + 1) % n;
            }
            if up {
                self.quick_sel = (self.quick_sel + n - 1) % n;
            }
        }
        self.quick_sel = self.quick_sel.min(n.saturating_sub(1));
        let sel = self.quick_sel;
        let moved = up || down;
        ui.dialog("quick").children(|ui| {
            ui.column().w(580).gap(8).children(|ui| {
                ui.text("QUICK OPEN FILE (⌘P)").text_size(XS).font_bold().text_color(p.primary);
                let r = ui.text_input(&mut query).placeholder(t!("sidebar.files.search")).icon(IconName::Search).autofocus().response();
                enter = r.submitted();
                if r.changed() {
                    self.quick_sel = 0;
                }
                ui.scroll().w_fill().max_h(380).gap(1).children(|ui| {
                    for (k, &i) in hits.iter().enumerate() {
                        let path = &self.all_files[i];
                        let (name, dir) = crate::sidebar::split_path(path);
                        let (icon, color) = style::file_icon(name);
                        let picked = k == sel;
                        let r = crate::widgets::row(ui, ("quick", path), style::ROW_H + 3.0, picked, &p, |pt, _| {
                            let h = pt.size().1;
                            let (fg, muted) = crate::widgets::row_colors(&p, picked);
                            crate::widgets::icon_v(pt, icon, 8.0, h, 16.0, color);
                            let f = crate::widgets::font().weight(cpui::FontWeight::MEDIUM);
                            crate::widgets::text_v(pt, f, 32.0, h, name, fg);
                            let nx = 32.0 + pt.measure(f, name) + 10.0;
                            crate::widgets::text_v(pt, crate::widgets::font_xs(), nx, h, dir, muted);
                        });
                        if picked && moved {
                            ui.scroll_into_view(&r.r);
                        }
                        if r.clicked() {
                            open = Some(path.clone());
                        }
                    }
                });
            });
        });
        let _ = SM;
        if enter {
            open = open.or_else(|| hits.get(sel).map(|&i| self.all_files[i].clone()));
        }
        if let Some(path) = open {
            ui.close_dialog("quick");
            let abs = self.repo.workdir().join(path);
            self.open_in_editor(&abs);
            return;
        }
        if ui.key_pressed(Key::Escape) || (opened && !ui.is_dialog_open("quick")) {
            ui.close_dialog("quick");
            return;
        }
        self.quick = Some((query, true));
    }
}
