//! Cột trái: Files (cây file) · Thay đổi (+ ô commit) · Git (nhánh, remote, tag, stash).

use branchpad_core::git::{EntryKind, RefKind, StatusEntry, WorkingSide};
use cpui::{Color, Font, IconName, Key, Sizing, Theme, Ui};

use crate::detail::Detail;
use crate::repo::{RepoTab, SideTab};
use crate::t;

/// Màu theo chữ trạng thái git (`M`, `A`, `D`, `?`, `U`, `R`).
pub fn mark_color(mark: char, theme: &Theme) -> Color {
    match mark {
        'A' | '?' => theme.success,
        'D' | 'U' => theme.danger,
        'R' | 'C' => theme.accent,
        _ => theme.warning,
    }
}

/// Tên file và thư mục chứa nó.
pub fn split_path(path: &str) -> (&str, &str) {
    match path.rsplit_once('/') {
        Some((dir, name)) => (name, dir),
        None => (path, ""),
    }
}

impl RepoTab {
    pub fn sidebar(&mut self, ui: &mut Ui<'_>) {
        let n = self.status.entries.iter().filter(|e| e.kind != EntryKind::Ignored).count();
        let changes = if n > 0 { t!("sidebar.tab.changes_count", n = n) } else { t!("sidebar.tab.changes").to_string() };
        let tabs = [(SideTab::Files, t!("sidebar.tab.files").to_string()), (SideTab::Changes, changes), (SideTab::Git, "Git".to_string())];
        ui.column().w_fill().px(8).pt(8).children(|ui| {
            ui.tabs(&mut self.side, &tabs);
        });
        match self.side {
            SideTab::Files => self.files_view(ui),
            SideTab::Changes => self.changes_view(ui),
            SideTab::Git => self.git_view(ui),
        }
    }

    // ---- Thay đổi ----

    fn changes_view(&mut self, ui: &mut Ui<'_>) {
        let theme = ui.theme();
        let conflicts: Vec<StatusEntry> = self.status.conflicted().cloned().collect();
        let unstaged: Vec<StatusEntry> =
            self.status.entries.iter().filter(|e| e.is_unstaged() || e.kind == EntryKind::Untracked).cloned().collect();
        let staged: Vec<StatusEntry> = self.status.staged().cloned().collect();
        let mut current = self.detail.working_key();
        let mut stage = Vec::new();
        let mut unstage = Vec::new();
        let mut discard = None;
        let mut open = None;
        ui.scroll().w_fill().h_fill().p(8).gap(2).children(|ui| {
            if conflicts.is_empty() && unstaged.is_empty() && staged.is_empty() {
                ui.empty(t!("sidebar.changes.empty")).icon(IconName::Check);
                return;
            }
            if !conflicts.is_empty() {
                ui.sidebar_label(t!("sidebar.changes.conflicts", n = conflicts.len()));
                for e in &conflicts {
                    file_row(ui, e, 'U', WorkingSide::Unstaged, &mut current, &theme, |_| {});
                }
            }
            ui.row().w_fill().items_center().pt(6).children(|ui| {
                ui.sidebar_label(t!("sidebar.changes.unstaged", n = unstaged.len()));
                ui.spacer();
                if !unstaged.is_empty() && ui.button(t!("sidebar.changes.stage_all")).small().ghost().clicked() {
                    stage.extend(unstaged.iter().map(|e| e.path.clone()));
                }
            });
            for e in &unstaged {
                let untracked = e.kind == EntryKind::Untracked;
                let mark = if untracked { '?' } else { e.worktree };
                let side = if untracked { WorkingSide::Untracked } else { WorkingSide::Unstaged };
                let r = file_row(ui, e, mark, side, &mut current, &theme, |ui| {
                    if ui.button("").icon(IconName::Undo).small().ghost().tooltip(t!("sidebar.tip.discard")).clicked() {
                        discard = Some((e.path.clone(), untracked));
                    }
                    if ui.button("").icon(IconName::Plus).small().ghost().tooltip(t!("sidebar.tip.stage")).clicked() {
                        stage.push(e.path.clone());
                    }
                });
                if r {
                    open = Some(e.path.clone());
                }
            }
            ui.row().w_fill().items_center().pt(10).children(|ui| {
                ui.sidebar_label(t!("sidebar.changes.staged", n = staged.len()));
                ui.spacer();
                if !staged.is_empty() && ui.button(t!("sidebar.changes.unstage_all")).small().ghost().clicked() {
                    unstage.extend(staged.iter().map(|e| e.path.clone()));
                }
            });
            if staged.is_empty() {
                ui.text(t!("sidebar.changes.staged_empty")).muted().text_sm();
            }
            for e in &staged {
                let r = file_row(ui, e, e.index, WorkingSide::Staged, &mut current, &theme, |ui| {
                    if ui.button("").icon(IconName::Minus).small().ghost().tooltip(t!("sidebar.tip.unstage")).clicked() {
                        unstage.push(e.path.clone());
                    }
                });
                if r {
                    open = Some(e.path.clone());
                }
            }
        });
        self.commit_box(ui);
        if current != self.detail.working_key() {
            if let Some((path, side)) = current {
                self.detail = Detail::working(&self.repo, path, side);
            }
        }
        if let Some(p) = open {
            let abs = self.repo.workdir().join(p);
            self.open_in_editor(&abs);
        }
        self.stage(stage);
        self.unstage(unstage);
        if let Some(d) = discard {
            self.pending_discard = Some(d);
            ui.open_dialog("discard");
        }
        self.discard_dialog(ui);
    }

    fn discard_dialog(&mut self, ui: &mut Ui<'_>) {
        let Some((path, untracked)) = self.pending_discard.clone() else { return };
        let detail = if untracked { t!("sidebar.discard.detail_untracked") } else { t!("sidebar.discard.detail_unstaged") };
        let confirmed = ui
            .alert_dialog("discard", t!("sidebar.discard.title", what = split_path(&path).0))
            .description(detail)
            .confirm(t!("sidebar.discard.confirm"))
            .danger()
            .confirmed();
        if confirmed {
            if let Err(e) = self.repo.discard(&[path.as_str()], untracked) {
                self.notes.push((e.to_string(), true));
            }
            self.pending_discard = None;
            self.after_index_change();
        } else if !ui.is_dialog_open("discard") {
            self.pending_discard = None;
        }
    }

    fn commit_box(&mut self, ui: &mut Ui<'_>) {
        let mut commit = false;
        ui.separator();
        ui.column().w_fill().p(8).gap(6).children(|ui| {
            let r = ui.textarea(&mut self.commit_msg).multiline(3).placeholder(t!("repo.commit.placeholder")).response();
            // Cmd+Enter: ô nhiều dòng đã chèn dòng mới, commit với chữ đã cắt khoảng trắng.
            if ui.key_pressed_on(&r, Key::Enter) && ui.input().command {
                commit = true;
            }
            ui.row().w_fill().gap(8).items_center().children(|ui| {
                ui.checkbox(&mut self.amend, t!("sidebar.commit.amend"));
                ui.spacer();
                let label = if self.amend { t!("sidebar.commit.amend_button") } else { t!("sidebar.commit.commit") };
                let busy = self.jobs.busy.is_some();
                commit |= ui.button(label).small().primary().disabled(busy || self.commit_msg.trim().is_empty()).clicked();
            });
        });
        if commit {
            self.commit();
        }
    }

    // ---- Files ----

    fn files_view(&mut self, ui: &mut Ui<'_>) {
        let theme = ui.theme();
        let rows = self.tree.rows_shared();
        let selected = self.editor.active_path().map(|p| p.to_path_buf());
        let mut toggle = None;
        let mut open = None;
        ui.list(rows.len()).row_height(26).fill().show(|ui, i| {
            let row = &rows[i];
            let e = &row.entry;
            let mark = if e.is_dir {
                self.index.dir_has_changes(&e.rel).then_some('M')
            } else {
                self.index.mark_of(&e.rel)
            };
            let is_sel = selected.as_deref() == Some(e.path.as_path());
            let r = ui
                .canvas(Sizing::FILL, 26)
                .paint(|p| {
                    let (w, h) = p.size();
                    if is_sel {
                        p.rounded(cpui::Rect::new(0.0, 1.0, w, h - 2.0), 4.0, theme.muted);
                    }
                    let x = 6.0 + row.depth as f32 * 14.0;
                    let fg = mark.map_or(theme.foreground, |m| mark_color(m, &theme));
                    if e.is_dir {
                        let chev = if row.expanded { IconName::ChevronDown } else { IconName::ChevronRight };
                        p.icon(chev, cpui::Rect::new(x, 6.0, 14.0, 14.0), theme.muted_foreground);
                        p.icon(IconName::Folder, cpui::Rect::new(x + 16.0, 5.0, 16.0, 16.0), theme.muted_foreground);
                    } else {
                        p.icon(IconName::File, cpui::Rect::new(x + 16.0, 5.0, 16.0, 16.0), theme.muted_foreground);
                    }
                    p.text(Font::ui(13.0), (x + 38.0, 5.0), &e.name, fg);
                    if let Some(m) = mark.filter(|_| !e.is_dir) {
                        p.text(Font::mono(12.0), (w - 18.0, 6.0), m, mark_color(m, &theme));
                    }
                });
            if r.clicked() {
                if e.is_dir {
                    toggle = Some(e.path.clone());
                } else {
                    open = Some(e.path.clone());
                }
            }
        });
        if let Some(d) = toggle {
            if let Err(e) = self.tree.toggle(&self.repo, &d) {
                self.notes.push((t!("sidebar.error.open_folder", e = e), true));
            }
        }
        if let Some(f) = open {
            self.open_in_editor(&f);
        }
    }

    // ---- Git ----

    fn git_view(&mut self, ui: &mut Ui<'_>) {
        let head = self.status.branch.clone();
        let mut checkout = None;
        let mut sel: Option<String> = head.clone();
        ui.scroll().w_fill().h_fill().p(8).gap(2).children(|ui| {
            ui.sidebar_label(t!("sidebar.section.branches"));
            for r in self.refs.iter().filter(|r| r.kind == RefKind::Local) {
                let mut item = ui.sidebar_item(&mut sel, Some(r.name.clone()), &r.name).icon(IconName::GitBranch);
                if r.ahead > 0 || r.behind > 0 {
                    item = item.badge(format_args!("↑{} ↓{}", r.ahead, r.behind));
                }
                if item.tooltip(t!("sidebar.menu.checkout")).double_clicked() && head.as_deref() != Some(r.name.as_str()) {
                    checkout = Some(r.name.clone());
                }
            }
            let remotes: Vec<_> = self.refs.iter().filter(|r| r.kind == RefKind::Remote).collect();
            if !remotes.is_empty() {
                ui.sidebar_label(t!("sidebar.section.remotes"));
                for r in remotes {
                    ui.sidebar_item(&mut sel, Some(r.name.clone()), &r.name).icon(IconName::Download);
                }
            }
            let tags: Vec<_> = self.refs.iter().filter(|r| r.kind == RefKind::Tag).collect();
            if !tags.is_empty() {
                ui.sidebar_label(t!("sidebar.section.tags"));
                for r in tags {
                    ui.sidebar_item(&mut sel, Some(r.name.clone()), &r.name).icon(IconName::Tag);
                }
            }
            if !self.stashes.is_empty() {
                ui.sidebar_label(t!("sidebar.section.stashes"));
                for s in &self.stashes {
                    ui.sidebar_item(&mut sel, Some(s.name.clone()), &s.message).icon(IconName::Archive);
                }
            }
        });
        if let Some(name) = checkout {
            self.checkout(name);
        }
    }
}

/// Một dòng file trong tab Thay đổi; `actions` vẽ các nút bên phải. Trả về `true` khi bấm đúp (mở file).
fn file_row(
    ui: &mut Ui<'_>,
    e: &StatusEntry,
    mark: char,
    side: WorkingSide,
    current: &mut Option<(String, WorkingSide)>,
    theme: &Theme,
    actions: impl FnOnce(&mut Ui<'_>),
) -> bool {
    let (name, dir) = split_path(&e.path);
    let mut opened = false;
    ui.key((&e.path, side as u8), |ui| {
        ui.row().w_fill().gap(2).items_center().children(|ui| {
            ui.text(mark).mono().text_sm().text_color(mark_color(mark, theme)).w(14);
            let label = if dir.is_empty() { name.to_string() } else { format!("{name}  {dir}") };
            let r = ui.sidebar_item(current, Some((e.path.clone(), side)), label).tooltip(&e.path).response();
            opened = r.double_clicked();
            actions(ui);
        });
    });
    opened
}
