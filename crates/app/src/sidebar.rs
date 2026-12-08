//! Cột trái (bản GPUI `repo_view/sidebar.rs`): tên repo, danh sách điều hướng (Changes · All Commits · Files ·
//! Search), nội dung từng mục, menu chuột phải.

use std::path::{Path, PathBuf};

use branchpad_core::git::{EntryKind, RefKind, ResetMode, StatusEntry, WorkingSide};
use cpui::{IconName, Key, Rect, Ui};

use crate::detail::Detail;
use crate::repo::{Confirm, Prompt, RepoTab, SideTab};
use crate::style::{self, file_icon, folder_color, status_color, Pal, BAR_H, ROW_H, SM, XS};
use crate::widgets::{self, fit, font, font_xs, icon_v, row, row_button, row_colors, text_v};
use crate::{t, Command};

/// Tên file và thư mục chứa nó.
pub fn split_path(path: &str) -> (&str, &str) {
    match path.rsplit_once('/') {
        Some((dir, name)) => (name, dir),
        None => (path, ""),
    }
}

/// Việc chọn trong menu / nút của một dòng file ở tab Thay đổi.
enum FileAct {
    Select(String, WorkingSide),
    Open(String),
    Stage(String),
    Unstage(String),
    Discard(String, bool),
    Reveal(String),
    CopyPath(String),
}

impl RepoTab {
    pub fn sidebar(&mut self, ui: &mut Ui<'_>) {
        let p = style::pal(ui);
        // Tên repo.
        ui.row().w_fill().h(BAR_H).px(12).gap(8).items_center().children(|ui| {
            ui.column().size(20, 20).rounded_sm().bg(p.primary.alpha(0.15)).items_center().justify_center().children(|ui| {
                ui.icon(if self.repo.is_git() { IconName::GitBranch } else { IconName::Folder }).size(12).text_color(p.primary);
            });
            ui.text(self.name()).text_size(SM).font_bold().truncate();
        });
        ui.separator();
        self.nav(ui, &p);
        match self.side {
            SideTab::Changes => self.changes_view(ui, &p),
            SideTab::Commits => self.git_view(ui, &p),
            SideTab::Files => self.files_view(ui, &p),
            SideTab::Search => self.search_view(ui, &p),
        }
    }

    /// Danh sách điều hướng dọc: dòng cao 27, mục đang chọn nền đậm chữ trắng.
    fn nav(&mut self, ui: &mut Ui<'_>, p: &Pal) {
        let n = self.status.entries.iter().filter(|e| e.kind != EntryKind::Ignored).count();
        let items = [
            (SideTab::Changes, IconName::Edit, t!("sidebar.tab.changes"), n),
            (SideTab::Commits, IconName::GitBranch, "All Commits", 0),
            (SideTab::Files, IconName::Folder, t!("sidebar.tab.files"), 0),
            (SideTab::Search, IconName::Search, t!("sidebar.tab.search"), 0),
        ];
        // Thư mục không có git: ẩn Changes / All Commits.
        let git = self.repo.is_git();
        let mut pick = None;
        ui.column().w_fill().px(8).py(4).gap(1).children(|ui| {
            for (tab, icon, label, count) in items {
                if !git && matches!(tab, SideTab::Changes | SideTab::Commits) {
                    continue;
                }
                let sel = self.side == tab;
                let r = row(ui, ("nav", tab as u8), 27.0, sel, p, |pt, _| {
                    let h = pt.size().1;
                    let (fg, _) = row_colors(p, sel);
                    icon_v(pt, icon, 8.0, h, 16.0, if sel && p.dark { fg } else { p.muted });
                    let f = if sel { font().bold() } else { font() };
                    text_v(pt, f, 32.0, h, label, fg);
                    if count > 0 {
                        let s = count.to_string();
                        let w = pt.measure(font_xs().bold(), &s) + 12.0;
                        let x = pt.size().0 - w - 6.0;
                        let (bg, c) = if sel && p.dark { (p.on_primary.alpha(0.25), p.on_primary) } else { (p.primary.alpha(0.18), p.primary) };
                        pt.rounded(Rect::new(x, (h - 18.0) / 2.0, w, 18.0), 9.0, bg);
                        text_v(pt, font_xs().bold(), x + 6.0, h, &s, c);
                    }
                });
                if r.clicked() {
                    pick = Some(tab);
                }
            }
        });
        ui.separator();
        if let Some(t) = pick {
            self.switch_side(t);
            if t == SideTab::Search {
                self.search.focus = true;
            }
        }
    }

    // ---- Thay đổi ----

    fn changes_view(&mut self, ui: &mut Ui<'_>, p: &Pal) {
        let conflicts: Vec<StatusEntry> = self.status.conflicted().cloned().collect();
        let unstaged: Vec<StatusEntry> =
            self.status.entries.iter().filter(|e| e.is_unstaged() || e.kind == EntryKind::Untracked).cloned().collect();
        let staged: Vec<StatusEntry> = self.status.staged().cloned().collect();
        let current = self.detail.working_key();
        let mut acts: Vec<FileAct> = Vec::new();
        // Thứ tự các dòng (xung đột, chưa stage, đã stage) cho ↑ ↓ và chọn dải bằng ⇧.
        let side_of = |e: &StatusEntry| if e.kind == EntryKind::Untracked { WorkingSide::Untracked } else { WorkingSide::Unstaged };
        let order: Vec<(String, WorkingSide)> = conflicts
            .iter()
            .map(|e| (e.path.clone(), WorkingSide::Unstaged))
            .chain(unstaged.iter().map(|e| (e.path.clone(), side_of(e))))
            .chain(staged.iter().map(|e| (e.path.clone(), WorkingSide::Staged)))
            .collect();
        // Bỏ các file không còn trong danh sách sau khi làm mới.
        self.change_sel.retain(|(p, s)| order.iter().any(|(op, os)| op == p && *os as u8 == *s));
        let sel_set = self.change_sel.clone();
        let mut stage_all = false;
        let mut unstage_all = false;
        // Hai nửa cao bằng nhau: Unstaged trên, Staged dưới.
        ui.column().w_fill().h_fill().children(|ui| {
            section_header(ui, p, &t!("sidebar.changes.unstaged", n = unstaged.len() + conflicts.len()), |ui| {
                if !unstaged.is_empty() {
                    stage_all = ui.button(t!("sidebar.changes.stage_all")).icon(IconName::Plus).small().ghost().clicked();
                }
            });
            ui.scroll().w_fill().h_fill().px(4).py(2).children(|ui| {
                if conflicts.is_empty() && unstaged.is_empty() {
                    ui.column().p(8).children(|ui| { ui.text(t!("sidebar.changes.unstaged_empty")).muted().text_size(SM); });
                }
                if !conflicts.is_empty() {
                    ui.row().w_fill().h(ROW_H).px(8).items_center().bg(p.card.alpha(0.5)).children(|ui| {
                        ui.text(t!("sidebar.changes.conflicts", n = conflicts.len())).text_size(XS).font_bold().muted();
                    });
                    for e in &conflicts {
                        file_row(ui, p, e, 'U', WorkingSide::Unstaged, &current, &sel_set, &[], &mut acts);
                    }
                }
                for e in &unstaged {
                    let untracked = e.kind == EntryKind::Untracked;
                    let mark = if untracked { '?' } else { e.worktree };
                    let side = if untracked { WorkingSide::Untracked } else { WorkingSide::Unstaged };
                    file_row(ui, p, e, mark, side, &current, &sel_set, &[IconName::Undo, IconName::Plus], &mut acts);
                }
            });
            section_header(ui, p, &t!("sidebar.changes.staged", n = staged.len()), |ui| {
                if !staged.is_empty() {
                    unstage_all = ui.button(t!("sidebar.changes.unstage_all")).icon(IconName::Minus).small().ghost().clicked();
                }
            });
            ui.scroll().w_fill().h_fill().px(4).py(2).children(|ui| {
                if staged.is_empty() {
                    ui.column().p(8).children(|ui| { ui.text(t!("sidebar.changes.staged_empty")).muted().text_size(SM); });
                }
                for e in &staged {
                    file_row(ui, p, e, e.index, WorkingSide::Staged, &current, &sel_set, &[IconName::Minus], &mut acts);
                }
            });
        });
        self.commit_box(ui);
        self.change_keys(ui, &order);
        if stage_all {
            self.stage_all();
        }
        if unstage_all {
            self.unstage_all();
        }
        for a in acts {
            match a {
                FileAct::Select(path, side) => {
                    let key = (path.clone(), side as u8);
                    if ui.input().command {
                        // ⌘-click: thêm / bỏ một file.
                        if !self.change_sel.remove(&key) {
                            self.change_sel.insert(key.clone());
                        }
                        self.change_anchor = Some(key);
                    } else if ui.input().shift && self.change_anchor.is_some() {
                        // ⇧-click: chọn dải từ mốc.
                        let pos = |k: &(String, u8)| order.iter().position(|(p, s)| *p == k.0 && *s as u8 == k.1);
                        if let (Some(a), Some(b)) = (self.change_anchor.as_ref().and_then(pos), pos(&key)) {
                            let (a, b) = (a.min(b), a.max(b));
                            self.change_sel = order[a..=b].iter().map(|(p, s)| (p.clone(), *s as u8)).collect();
                        }
                    } else {
                        self.change_sel.clear();
                        self.change_sel.insert(key.clone());
                        self.change_anchor = Some(key);
                        self.detail = Detail::working(&self.repo, path, side);
                    }
                }
                FileAct::Open(path) => {
                    let abs = self.repo.workdir().join(path);
                    self.open_in_editor(&abs);
                }
                FileAct::Stage(p) => self.stage(vec![p]),
                FileAct::Unstage(p) => self.unstage(vec![p]),
                FileAct::Discard(p, u) => self.confirm = Some((Confirm::Discard(vec![p], usize::from(u)), false)),
                FileAct::Reveal(p) => {
                    let abs = self.repo.workdir().join(p);
                    self.reveal(&abs);
                }
                FileAct::CopyPath(p) => ui.copy_text(self.repo.workdir().join(p).display()),
            }
        }
    }

    /// Ô commit (bản GPUI: cao 96, nút Amend dạng bật/tắt, nút Commit nhỏ màu chính).
    fn commit_box(&mut self, ui: &mut Ui<'_>) {
        let mut commit = false;
        ui.separator();
        ui.column().w_fill().p(8).gap(8).children(|ui| {
            let r = ui.textarea(&mut self.commit_msg).multiline(4).placeholder(t!("repo.commit.placeholder")).response();
            // Cmd+Enter: ô nhiều dòng đã chèn dòng mới, commit với chữ đã cắt khoảng trắng.
            if ui.key_pressed_on(&r, Key::Enter) && ui.input().command {
                commit = true;
            }
            ui.row().w_fill().gap(8).items_center().children(|ui| {
                let label = if self.amend { t!("sidebar.commit.amend_on") } else { t!("sidebar.commit.amend") };
                if ui.button(label).small().ghost().clicked() {
                    self.amend = !self.amend;
                    if self.amend && self.commit_msg.trim().is_empty() {
                        self.commit_msg = self.repo.last_commit_message().unwrap_or_default();
                    }
                }
                ui.spacer();
                let label = if self.amend { t!("sidebar.commit.amend_button") } else { t!("sidebar.commit.commit") };
                let busy = self.jobs.busy.is_some();
                let nothing = self.status.staged().next().is_none() && !self.amend;
                commit |= ui
                    .button(label)
                    .small()
                    .primary()
                    .disabled(busy || nothing || self.commit_msg.trim().is_empty())
                    .tooltip("Cmd+Enter")
                    .clicked();
            });
        });
        if commit {
            self.commit();
        }
    }

    /// Phím ở tab Thay đổi khi không gõ chữ (bản GPUI `keys.rs`): ↑ ↓ chuyển file, Space stage / bỏ stage,
    /// ⌫ / Delete bỏ thay đổi (có hỏi), ⌘A chọn hết.
    fn change_keys(&mut self, ui: &mut Ui<'_>, order: &[(String, WorkingSide)]) {
        if order.is_empty() || self.prompt.is_some() || self.confirm.is_some() || self.quick.is_some() {
            return;
        }
        let cur = self.detail.working_key();
        let at = cur.as_ref().and_then(|(p, s)| order.iter().position(|(op, os)| op == p && os == s));
        let step = if ui.key_pressed(Key::Down) { 1 } else if ui.key_pressed(Key::Up) { -1 } else { 0 };
        if step != 0 {
            let i = match at {
                Some(i) => (i as isize + step).clamp(0, order.len() as isize - 1) as usize,
                None => 0,
            };
            let (path, side) = order[i].clone();
            self.change_sel.clear();
            self.change_sel.insert((path.clone(), side as u8));
            self.change_anchor = Some((path.clone(), side as u8));
            self.detail = Detail::working(&self.repo, path, side);
        }
        if ui.key_pressed(Key::SelectAll) {
            self.change_sel = order.iter().map(|(p, s)| (p.clone(), *s as u8)).collect();
        }
        // Chọn nhiều thì theo tập chọn, không thì file đang xem.
        let picked: Vec<(String, WorkingSide)> = if self.change_sel.len() > 1 {
            order.iter().filter(|(p, s)| self.change_sel.contains(&(p.clone(), *s as u8))).cloned().collect()
        } else {
            cur.into_iter().collect()
        };
        if picked.is_empty() {
            return;
        }
        if ui.key_pressed(Key::Space) {
            let (staged, other): (Vec<_>, Vec<_>) = picked.iter().cloned().partition(|(_, s)| *s == WorkingSide::Staged);
            self.stage(other.into_iter().map(|(p, _)| p).collect());
            self.unstage(staged.into_iter().map(|(p, _)| p).collect());
        }
        if ui.key_pressed(Key::Backspace) || ui.key_pressed(Key::Delete) {
            let files: Vec<(String, WorkingSide)> = picked.into_iter().filter(|(_, s)| *s != WorkingSide::Staged).collect();
            if !files.is_empty() {
                let untracked = files.iter().filter(|(_, s)| *s == WorkingSide::Untracked).count();
                self.confirm = Some((Confirm::Discard(files.into_iter().map(|(p, _)| p).collect(), untracked), false));
            }
        }
    }

    // ---- Files ----

    fn files_view(&mut self, ui: &mut Ui<'_>, p: &Pal) {
        let root = self.repo.workdir().to_path_buf();
        let mut quick = false;
        let mut new_file = false;
        let mut new_folder = false;
        let mut toggle_center = false;
        let center_on = self.force_center();
        ui.column().w_fill().p(4).gap(4).children(|ui| {
            // Ô tìm file dạng viên, bấm mở Cmd+P.
            let r = row(ui, "files-search", 26.0, false, p, |pt, _| {
                let (w, h) = pt.size();
                pt.rounded(Rect::new(0.0, 0.0, w, h), 6.0, p.border);
                pt.rounded(Rect::new(1.0, 1.0, w - 2.0, h - 2.0), 5.0, p.bg);
                icon_v(pt, IconName::Search, 8.0, h, 14.0, p.muted);
                text_v(pt, font(), 28.0, h, t!("sidebar.files.search"), p.muted);
                text_v(pt, font_xs(), w - 28.0, h, "⌘P", p.muted);
            });
            quick = r.clicked();
            ui.row().w_fill().gap(2).items_center().children(|ui| {
                new_file = ui.button("File").icon(IconName::Plus).small().ghost().clicked();
                new_folder = ui.button(t!("sidebar.files.folder")).icon(IconName::Plus).small().ghost().clicked();
                ui.spacer();
                // Hiện / ẩn cột lịch sử + chi tiết (mặc định ẩn ở tab Files), như bản GPUI. Thư mục không có
                // git thì không có lịch sử để hiện.
                if self.repo.is_git() {
                    let tip = if center_on { t!("sidebar.files.hide_history") } else { t!("sidebar.files.show_history") };
                    let b = ui.button("").icon(IconName::GitBranch).small().tooltip(tip);
                    toggle_center = if center_on { b.outline() } else { b.ghost() }.clicked();
                }
            });
        });
        if quick {
            self.quick = Some((String::new(), false));
        }
        if toggle_center {
            self.toggle_center();
        }
        if new_file {
            self.prompt = Some((Prompt::NewFile { dir: root.clone() }, String::new(), false));
        }
        if new_folder {
            self.prompt = Some((Prompt::NewFolder { dir: root.clone() }, String::new(), false));
        }
        self.open_editors(ui, p);
        let rows = self.tree.rows_shared();
        let selected = self.editor.active_path().map(Path::to_path_buf);
        let mut toggle = None;
        let mut open = None;
        let mut menu: Option<(PathBuf, bool, &'static str)> = None;
        ui.list(rows.len()).row_height(ROW_H).fill().show(|ui, i| {
            let row_d = &rows[i];
            let e = &row_d.entry;
            let mark = if e.is_dir { self.index.dir_has_changes(&e.rel).then_some('M') } else { self.index.mark_of(&e.rel) };
            let sel = selected.as_deref() == Some(e.path.as_path());
            let r = row(ui, ("tree", &e.path), ROW_H, sel, p, |pt, _| {
                let (w, h) = pt.size();
                let (fg, muted) = row_colors(p, sel);
                let x = 10.0 + row_d.depth as f32 * 16.0;
                if e.is_dir {
                    let chev = if row_d.expanded { IconName::ChevronDown } else { IconName::ChevronRight };
                    icon_v(pt, chev, x, h, 12.0, muted);
                    let ic = if row_d.expanded { IconName::FolderOpen } else { IconName::Folder };
                    icon_v(pt, ic, x + 16.0, h, 16.0, folder_color());
                } else {
                    let (ic, c) = file_icon(&e.name);
                    icon_v(pt, ic, x + 16.0, h, 16.0, c);
                }
                let name_c = if sel && p.dark { fg } else { mark.map_or(fg, |m| status_color(m, p)) };
                let label = fit(pt, font(), &e.name, w - x - 62.0);
                text_v(pt, font(), x + 38.0, h, &label, name_c);
                if let Some(m) = mark.filter(|_| !e.is_dir) {
                    let c = status_color(m, p);
                    pt.rounded(Rect::new(w - 22.0, (h - 16.0) / 2.0, 16.0, 16.0), 4.0, c.alpha(0.15));
                    text_v(pt, font_xs().bold(), w - 18.0, h, &m.to_string(), c);
                }
            });
            if r.clicked() {
                if e.is_dir {
                    toggle = Some(e.path.clone());
                } else {
                    open = Some(e.path.clone());
                }
            }
            ui.context_menu(&r.r).children(|ui| {
                let dir = if e.is_dir { e.path.clone() } else { e.path.parent().map(Path::to_path_buf).unwrap_or_default() };
                if ui.menu_item(t!("sidebar.file_menu.new_file")).clicked() {
                    menu = Some((dir.clone(), true, "new_file"));
                }
                if ui.menu_item(t!("sidebar.file_menu.new_folder")).clicked() {
                    menu = Some((dir, true, "new_folder"));
                }
                ui.menu_separator();
                if ui.menu_item(t!("sidebar.menu.rename")).clicked() {
                    menu = Some((e.path.clone(), e.is_dir, "rename"));
                }
                if ui.menu_item(t!("sidebar.file_menu.delete")).danger().clicked() {
                    menu = Some((e.path.clone(), e.is_dir, "trash"));
                }
                ui.menu_separator();
                if ui.menu_item(t!("sidebar.file_menu.reveal")).clicked() {
                    menu = Some((e.path.clone(), e.is_dir, "reveal"));
                }
                if ui.menu_item(t!("sidebar.file_menu.copy_path")).clicked() {
                    menu = Some((e.path.clone(), e.is_dir, "copy"));
                }
                if !e.is_dir {
                    if ui.menu_item(t!("sidebar.file_menu.open_editor")).clicked() {
                        menu = Some((e.path.clone(), false, "open"));
                    }
                    if ui.menu_item(t!("sidebar.file_menu.history")).clicked() {
                        menu = Some((e.path.clone(), false, "history"));
                    }
                    if ui.menu_item(t!("sidebar.file_menu.blame")).clicked() {
                        menu = Some((e.path.clone(), false, "blame"));
                    }
                }
            });
        });
        if let Some(d) = toggle {
            if let Err(e) = self.tree.toggle(&self.repo, &d) {
                self.note(t!("sidebar.error.open_folder", e = e), true);
            }
        }
        if let Some(f) = open {
            self.open_in_editor(&f);
        }
        if let Some((path, _, what)) = menu {
            self.file_menu(ui, path, what);
        }
    }

    pub fn file_menu(&mut self, ui: &mut Ui<'_>, path: PathBuf, what: &str) {
        let rel = path.strip_prefix(self.repo.workdir()).unwrap_or(&path).to_string_lossy().replace('\\', "/");
        match what {
            "new_file" => self.prompt = Some((Prompt::NewFile { dir: path }, String::new(), false)),
            "new_folder" => self.prompt = Some((Prompt::NewFolder { dir: path }, String::new(), false)),
            "rename" => self.prompt = Some((Prompt::RenameFile { path }, String::new(), false)),
            "trash" => self.confirm = Some((Confirm::Trash(path), false)),
            "reveal" => self.reveal(&path),
            "copy" => ui.copy_text(path.display()),
            "open" => self.open_in_editor(&path),
            "history" => self.detail = Detail::file_history(&self.repo, rel),
            "blame" => self.detail = Detail::blame(&self.repo, rel),
            _ => {}
        }
    }

    /// OPEN EDITORS: các tab đang mở ở trình soạn.
    fn open_editors(&mut self, ui: &mut Ui<'_>, p: &Pal) {
        if self.editor.tabs.is_empty() {
            return;
        }
        let root = self.repo.workdir().to_path_buf();
        let mut pick = None;
        let mut close = None;
        let open = !self.collapsed.contains("open_editors");
        let mut toggle = false;
        ui.column().w_fill().px(4).children(|ui| {
            let r = row(ui, "open-editors", ROW_H, false, p, |pt, _| {
                let h = pt.size().1;
                let arrow = if open { "▾" } else { "▸" };
                text_v(pt, font_xs().bold(), 8.0, h, &format!("{arrow} {} ({})", t!("sidebar.files.open_editors"), self.editor.tabs.len()), p.muted);
            });
            toggle = r.clicked();
            if open {
                ui.scroll().w_fill().max_h(180).children(|ui| {
                    for (i, tab) in self.editor.tabs.iter().enumerate() {
                        let sel = i == self.editor.active;
                        let name = tab.name();
                        let rel = tab.path.strip_prefix(&root).ok().and_then(|r| r.parent()).map(|d| d.display().to_string()).unwrap_or_default();
                        let dirty = tab.dirty();
                        let r = row(ui, ("oe", &tab.path), ROW_H, sel, p, |pt, hov| {
                            let (w, h) = pt.size();
                            let (fg, muted) = row_colors(p, sel);
                            let (ic, c) = file_icon(&name);
                            icon_v(pt, ic, 8.0, h, 16.0, c);
                            text_v(pt, font(), 30.0, h, &name, fg);
                            let nx = 30.0 + pt.measure(font(), &name) + 8.0;
                            let d = fit(pt, font_xs(), &rel, w - nx - 28.0);
                            text_v(pt, font_xs(), nx, h, &d, muted);
                            let mark = if dirty && !hov { "●" } else { "×" };
                            text_v(pt, font_xs(), w - 18.0, h, mark, muted);
                        });
                        if r.hit_right(4.0, 20.0) {
                            close = Some(i);
                        } else if r.clicked() {
                            pick = Some(i);
                        }
                    }
                });
            }
        });
        ui.separator();
        if toggle {
            if open {
                self.collapsed.insert("open_editors");
            } else {
                self.collapsed.remove("open_editors");
            }
        }
        if let Some(i) = pick {
            self.editor.active = i;
        }
        if let Some(i) = close {
            self.editor.active = i;
            self.editor.close_active();
        }
    }

    // ---- All Commits: nhánh, remote, tag, stash, worktree ----

    fn git_view(&mut self, ui: &mut Ui<'_>, p: &Pal) {
        let head = self.status.branch.clone();
        let mut act: Option<(&'static str, String)> = None;
        let sections: [(&'static str, String); 5] = [
            ("branches", t!("sidebar.section.branches").into()),
            ("remotes", t!("sidebar.section.remotes").into()),
            ("tags", t!("sidebar.section.tags").into()),
            ("stashes", t!("sidebar.section.stashes").into()),
            ("worktrees", t!("sidebar.section.worktrees").into()),
        ];
        let mut toggle = None;
        ui.scroll().w_fill().h_fill().px(4).py(4).children(|ui| {
            for (id, title) in &sections {
                let open = !self.collapsed.contains(id);
                let r = row(ui, ("sec", *id), 29.0, false, p, |pt, hov| {
                    let h = pt.size().1;
                    icon_v(pt, if open { IconName::ChevronDown } else { IconName::ChevronRight }, 8.0, h, 12.0, p.muted);
                    text_v(pt, font().bold(), 26.0, h, title, p.fg);
                    // Nút "+" luôn hiện như bản GPUI (mọi mục trừ không có hành động thêm).
                    row_button(pt, IconName::Plus, 4.0, h, if hov { p.fg } else { p.muted }, None);
                });
                if r.hit_right(4.0, 20.0) {
                    act = Some(("add", id.to_string()));
                } else if r.clicked() {
                    toggle = Some(*id);
                }
                if !open {
                    continue;
                }
                match *id {
                    "branches" => {
                        for b in self.refs.iter().filter(|r| r.kind == RefKind::Local) {
                            let is_head = head.as_deref() == Some(b.name.as_str());
                            let mut extra = String::new();
                            if b.ahead > 0 {
                                extra.push_str(&format!("{}↑ ", b.ahead));
                            }
                            if b.behind > 0 {
                                extra.push_str(&format!("{}↓ ", b.behind));
                            }
                            if b.gone {
                                extra.push_str(t!("sidebar.branch.gone"));
                            }
                            let icon = if is_head { IconName::Check } else { IconName::GitBranch };
                            let r = node_row(ui, p, ("b", &b.name), 1, icon, None, &b.name, &extra, is_head);
                            if r.double_clicked() && !is_head {
                                act = Some(("checkout", b.name.clone()));
                            }
                            ui.context_menu(&r.r).children(|ui| {
                                for (k, label) in [
                                    ("checkout", t!("sidebar.menu.checkout")),
                                    ("merge", t!("sidebar.menu.merge")),
                                    ("rebase", t!("sidebar.menu.rebase")),
                                    ("-", ""),
                                    ("push", t!("sidebar.menu.push")),
                                    ("force_push", t!("sidebar.menu.force_push")),
                                    ("-", ""),
                                    ("rename", t!("sidebar.menu.rename")),
                                    ("delete", t!("sidebar.menu.delete")),
                                ] {
                                    if k == "-" {
                                        ui.menu_separator();
                                    } else if ui.menu_item(label).disabled(is_head && matches!(k, "checkout" | "merge" | "rebase" | "delete")).clicked() {
                                        act = Some((k, b.name.clone()));
                                    }
                                }
                            });
                        }
                    }
                    "remotes" => {
                        let remotes = self.repo.remotes().unwrap_or_default();
                        for rm in &remotes {
                            let r = node_row(ui, p, ("rm", &rm.name), 1, IconName::Globe, None, &rm.name, "", false);
                            ui.context_menu(&r.r).children(|ui| {
                                if ui.menu_item(t!("sidebar.menu.remote_fetch")).clicked() {
                                    act = Some(("fetch_remote", rm.name.clone()));
                                }
                                ui.menu_separator();
                                if ui.menu_item(t!("sidebar.menu.remote_remove")).danger().clicked() {
                                    act = Some(("remove_remote", rm.name.clone()));
                                }
                            });
                            for b in self.refs.iter().filter(|r| r.kind == RefKind::Remote && r.name.starts_with(&format!("{}/", rm.name))) {
                                let short = b.name.split_once('/').map_or(b.name.as_str(), |(_, s)| s);
                                let r = node_row(ui, p, ("rb", &b.name), 2, IconName::GitBranch, None, short, "", false);
                                if r.double_clicked() {
                                    act = Some(("track", b.name.clone()));
                                }
                                ui.context_menu(&r.r).children(|ui| {
                                    if ui.menu_item(t!("sidebar.menu.track")).clicked() {
                                        act = Some(("track", b.name.clone()));
                                    }
                                    if ui.menu_item(t!("sidebar.menu.merge")).clicked() {
                                        act = Some(("merge", b.name.clone()));
                                    }
                                    if ui.menu_item(t!("sidebar.menu.rebase")).clicked() {
                                        act = Some(("rebase", b.name.clone()));
                                    }
                                    ui.menu_separator();
                                    if ui.menu_item(t!("sidebar.menu.delete_remote_branch")).danger().clicked() {
                                        act = Some(("delete_remote", b.name.clone()));
                                    }
                                });
                            }
                        }
                    }
                    "tags" => {
                        for tg in self.refs.iter().filter(|r| r.kind == RefKind::Tag) {
                            let r = node_row(ui, p, ("t", &tg.name), 1, IconName::Star, None, &tg.name, "", false);
                            ui.context_menu(&r.r).children(|ui| {
                                if ui.menu_item(t!("sidebar.menu.checkout")).clicked() {
                                    act = Some(("checkout_tag", tg.name.clone()));
                                }
                                if ui.menu_item(t!("sidebar.menu.tag_push")).clicked() {
                                    act = Some(("push_tag", tg.name.clone()));
                                }
                                ui.menu_separator();
                                if ui.menu_item(t!("sidebar.menu.delete")).danger().clicked() {
                                    act = Some(("delete_tag", tg.name.clone()));
                                }
                            });
                        }
                    }
                    "stashes" => {
                        for s in &self.stashes {
                            let r = node_row(ui, p, ("s", &s.name), 1, IconName::Archive, None, &s.message, &s.name, false);
                            if r.clicked() {
                                act = Some(("view_stash", s.name.clone()));
                            }
                            ui.context_menu(&r.r).children(|ui| {
                                if ui.menu_item(t!("sidebar.menu.stash_apply")).clicked() {
                                    act = Some(("stash_apply", s.name.clone()));
                                }
                                if ui.menu_item(t!("sidebar.menu.stash_pop")).clicked() {
                                    act = Some(("stash_pop", s.name.clone()));
                                }
                                ui.menu_separator();
                                if ui.menu_item(t!("sidebar.menu.delete")).danger().clicked() {
                                    act = Some(("stash_drop", s.name.clone()));
                                }
                            });
                        }
                    }
                    _ => {
                        let here = self.repo.workdir().to_path_buf();
                        for w in self.worktrees.iter().filter(|w| !w.bare) {
                            let name = w.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                            let b = w.branch.clone().unwrap_or_else(|| t!("sidebar.worktree.detached").into());
                            let extra = if w.is_main { t!("sidebar.worktree.main", b = &b) } else { b };
                            let cur = w.path == here;
                            let r = node_row(ui, p, ("w", &w.path), 1, IconName::Folder, Some(p.primary), &name, &extra, cur);
                            if r.double_clicked() && !cur {
                                act = Some(("open_worktree", w.path.display().to_string()));
                            }
                            ui.context_menu(&r.r).children(|ui| {
                                if ui.menu_item(t!("sidebar.menu.worktree_open")).disabled(cur).clicked() {
                                    act = Some(("open_worktree", w.path.display().to_string()));
                                }
                                ui.menu_separator();
                                if ui.menu_item(t!("sidebar.menu.worktree_remove")).danger().disabled(cur || w.is_main).clicked() {
                                    act = Some(("remove_worktree", w.path.display().to_string()));
                                }
                            });
                        }
                    }
                }
            }
        });
        if let Some(id) = toggle {
            if !self.collapsed.remove(id) {
                self.collapsed.insert(id);
            }
        }
        if let Some((k, name)) = act {
            self.ref_action(k, name);
        }
    }

    /// Việc chọn ở tab All Commits / menu nhánh.
    pub fn ref_action(&mut self, k: &str, name: String) {
        let busy = || t!("detail.loading").to_string();
        match k {
            "add" => match name.as_str() {
                "branches" => self.prompt = Some((Prompt::NewBranch { start: None }, String::new(), false)),
                "tags" => self.prompt = Some((Prompt::NewTag { rev: "HEAD".into() }, String::new(), false)),
                "remotes" => self.prompt = Some((Prompt::AddRemote, String::new(), false)),
                "worktrees" => self.prompt = Some((Prompt::AddWorktree, String::new(), false)),
                _ => self.prompt = Some((Prompt::Stash, String::new(), false)),
            },
            "checkout" => self.checkout(name),
            // Tag không `git switch` thẳng được: checkout tách rời (detached) như bản GPUI.
            "checkout_tag" => {
                let done = name.clone();
                self.git(t!("commands.busy.checkout").into(), done, move |r| r.checkout_detached(&name))
            }
            "merge" => self.git(busy(), name.clone(), move |r| r.merge(&name, false)),
            "rebase" => self.git(t!("detail.busy.rebase").into(), name.clone(), move |r| r.rebase_onto(&name)),
            "push" => self.push_branch(name, false),
            "force_push" => self.confirm = Some((Confirm::ForcePush(name), false)),
            "rename" => self.prompt = Some((Prompt::RenameBranch { old: name }, String::new(), false)),
            "delete" => self.confirm = Some((Confirm::DeleteBranch(name), false)),
            "remove_remote" => self.confirm = Some((Confirm::RemoveRemote(name), false)),
            "remove_worktree" => self.confirm = Some((Confirm::RemoveWorktree(PathBuf::from(name)), false)),
            "fetch_remote" => self.git(t!("repo.fetch.busy").into(), t!("repo.fetch.done").into(), move |r| r.fetch_remote(&name)),
            "track" => {
                let local = name.split_once('/').map_or(name.clone(), |(_, b)| b.to_string());
                self.prompt = Some((Prompt::TrackRemote { remote_branch: name }, local, true));
                // Hộp chưa mở: đặt lại cờ để mở ở khung hình tới, giữ tên gợi ý.
                if let Some((_, _, opened)) = self.prompt.as_mut() {
                    *opened = false;
                }
            }
            "delete_remote" => self.confirm = Some((Confirm::DeleteRemoteBranch(name), false)),
            "push_tag" => {
                let remote = self.repo.remotes().unwrap_or_default().first().map(|r| r.name.clone()).unwrap_or_else(|| "origin".into());
                self.git(t!("repo.push.busy").into(), name.clone(), move |r| r.push_tag(&remote, &name));
            }
            "delete_tag" => self.confirm = Some((Confirm::DeleteTag(name), false)),
            "view_stash" => self.detail = Detail::stash(&self.repo, name),
            "stash_apply" => self.git(busy(), t!("detail.stash.apply").into(), move |r| r.stash_apply(&name)),
            "stash_pop" => self.git(busy(), t!("sidebar.menu.stash_pop").into(), move |r| r.stash_pop(&name)),
            "stash_drop" => self.confirm = Some((Confirm::DropStash(name), false)),
            "open_worktree" => self.open_requests.push(PathBuf::from(name)),
            _ => {}
        }
    }

    /// Bấm đúp commit (bản GPUI `history.rs:455`): đang ở đó thì báo; có nhánh local trỏ vào thì checkout nhánh;
    /// chỉ có nhánh remote thì tạo nhánh theo dõi; không có nhánh nào mới hỏi checkout tách rời.
    pub fn double_click_commit(&mut self, id: String) {
        let head = self.status.head_oid.clone().unwrap_or_default();
        let locals: Vec<&branchpad_core::git::GitRef> = self.refs.iter().filter(|r| r.kind == RefKind::Local && r.oid == id).collect();
        if id == head && (self.status.branch.is_none() || locals.iter().any(|r| r.is_head)) {
            let name = self.status.branch.clone().unwrap_or_else(|| id.chars().take(8).collect());
            self.note(t!("history.checkout.already_on", name = name), false);
            return;
        }
        if let Some(b) = locals.iter().find(|r| !r.is_head).or(locals.first()) {
            let name = b.name.clone();
            self.checkout(name);
            return;
        }
        if let Some(r) = self.refs.iter().find(|r| r.kind == RefKind::Remote && r.oid == id && !r.name.ends_with("/HEAD")) {
            let name = r.name.clone();
            self.ref_action("track", name);
            return;
        }
        self.confirm = Some((Confirm::CheckoutCommit(id), false));
    }

    /// Việc chọn ở menu commit (gọi từ lịch sử).
    pub fn commit_action(&mut self, k: &str, id: String) {
        let short: String = id.chars().take(8).collect();
        let busy = t!("detail.loading").to_string();
        match k {
            "checkout" => self.confirm = Some((Confirm::CheckoutCommit(id), false)),
            "branch" => self.prompt = Some((Prompt::NewBranch { start: Some(id) }, String::new(), false)),
            "tag" => self.prompt = Some((Prompt::NewTag { rev: id }, String::new(), false)),
            "cherry_pick" => self.git(busy, short, move |r| r.cherry_pick(&id)),
            "revert" => {
                let merge = self.history.commits.iter().find(|c| c.id == id).is_some_and(|c| c.parents.len() > 1);
                self.git(busy, short, move |r| r.revert(&id, merge));
            }
            "reset_soft" => self.git(busy, short, move |r| r.reset(&id, ResetMode::Soft)),
            "reset_mixed" => self.git(busy, short, move |r| r.reset(&id, ResetMode::Mixed)),
            "reset_hard" => self.confirm = Some((Confirm::ResetHard(id), false)),
            _ => {}
        }
    }
}

/// Đầu mục (Unstaged / Staged): cao 31, nền thẻ nhạt, viền trên dưới, chữ nhỏ đậm mờ.
fn section_header(ui: &mut Ui<'_>, p: &Pal, title: &str, right: impl FnOnce(&mut Ui<'_>)) {
    ui.separator();
    ui.row().w_fill().h(31).px(8).items_center().bg(p.card.alpha(0.5)).children(|ui| {
        ui.text(title).text_size(XS).font_bold().muted();
        ui.spacer();
        right(ui);
    });
    ui.separator();
}

/// Dòng file ở tab Thay đổi: chữ trạng thái, icon loại file, tên, thư mục, các nút bên phải.
#[allow(clippy::too_many_arguments)]
fn file_row(
    ui: &mut Ui<'_>,
    p: &Pal,
    e: &StatusEntry,
    mark: char,
    side: WorkingSide,
    current: &Option<(String, WorkingSide)>,
    sel_set: &std::collections::BTreeSet<(String, u8)>,
    buttons: &[IconName],
    acts: &mut Vec<FileAct>,
) {
    let sel = current.as_ref().is_some_and(|(cp, cs)| *cp == e.path && *cs == side) || sel_set.contains(&(e.path.clone(), side as u8));
    let (name, dir) = split_path(&e.path);
    let n = buttons.len() as f32;
    let r = row(ui, ("chg", &e.path, side as u8), ROW_H, sel, p, |pt, _| {
        let (w, h) = pt.size();
        let (fg, muted) = row_colors(p, sel);
        text_v(pt, font_xs().bold(), 8.0, h, &mark.to_string(), status_color(mark, p));
        let (ic, c) = file_icon(name);
        icon_v(pt, ic, 22.0, h, 16.0, c);
        let room = w - 44.0 - n * 22.0 - 4.0;
        let nm = fit(pt, font(), name, room);
        text_v(pt, font(), 44.0, h, &nm, fg);
        let nx = 44.0 + pt.measure(font(), &nm) + 6.0;
        let d = fit(pt, font_xs(), dir, w - nx - n * 22.0 - 6.0);
        text_v(pt, font_xs(), nx, h, &d, muted);
        for (k, ic) in buttons.iter().rev().enumerate() {
            row_button(pt, *ic, 2.0 + k as f32 * 22.0, h, muted, None);
        }
    });
    let mut on_button = false;
    for (k, ic) in buttons.iter().rev().enumerate() {
        if r.hit_right(2.0 + k as f32 * 22.0, 20.0) {
            on_button = true;
            match ic {
                IconName::Plus => acts.push(FileAct::Stage(e.path.clone())),
                IconName::Minus => acts.push(FileAct::Unstage(e.path.clone())),
                _ => acts.push(FileAct::Discard(e.path.clone(), side == WorkingSide::Untracked)),
            }
        }
    }
    if !on_button && r.double_clicked() {
        acts.push(FileAct::Open(e.path.clone()));
    } else if !on_button && r.clicked() {
        acts.push(FileAct::Select(e.path.clone(), side));
    }
    ui.context_menu(&r.r).children(|ui| {
        if mark == 'U' {
            // File xung đột: xử lý ở khung xung đột, không stage / bỏ thay đổi từ menu (như bản GPUI).
        } else if side == WorkingSide::Staged {
            if ui.menu_item(t!("sidebar.tip.unstage")).clicked() {
                acts.push(FileAct::Unstage(e.path.clone()));
            }
        } else {
            if ui.menu_item(t!("sidebar.tip.stage")).clicked() {
                acts.push(FileAct::Stage(e.path.clone()));
            }
            if ui.menu_item(t!("sidebar.tip.discard")).danger().clicked() {
                acts.push(FileAct::Discard(e.path.clone(), side == WorkingSide::Untracked));
            }
        }
        ui.menu_separator();
        if ui.menu_item(t!("sidebar.file_menu.open_editor")).clicked() {
            acts.push(FileAct::Open(e.path.clone()));
        }
        if ui.menu_item(t!("sidebar.file_menu.reveal")).clicked() {
            acts.push(FileAct::Reveal(e.path.clone()));
        }
        if ui.menu_item(t!("sidebar.file_menu.copy_path")).clicked() {
            acts.push(FileAct::CopyPath(e.path.clone()));
        }
    });
}

/// Dòng cây ở tab All Commits: thụt theo `depth`, icon, nhãn, chữ phụ mờ.
#[allow(clippy::too_many_arguments)]
fn node_row(
    ui: &mut Ui<'_>,
    p: &Pal,
    key: impl std::hash::Hash,
    depth: usize,
    icon: IconName,
    icon_color: Option<cpui::Color>,
    label: &str,
    extra: &str,
    current: bool,
) -> widgets::Row {
    row(ui, key, ROW_H, current, p, |pt, _| {
        let (w, h) = pt.size();
        let (fg, muted) = row_colors(p, current);
        let x = 8.0 + depth as f32 * 14.0;
        icon_v(pt, icon, x, h, 16.0, icon_color.unwrap_or(if current { fg } else { muted }));
        let f = if current { font().bold() } else { font() };
        let lw = (w - x - 26.0).min(pt.measure(f, label) + 1.0);
        let l = fit(pt, f, label, lw.max(40.0));
        text_v(pt, f, x + 22.0, h, &l, fg);
        if !extra.is_empty() {
            let ex = x + 22.0 + pt.measure(f, &l) + 8.0;
            let e = fit(pt, font_xs(), extra, w - ex - 4.0);
            text_v(pt, font_xs(), ex, h, &e, muted);
        }
    })
}

#[allow(dead_code)]
fn _cmd(_: Command) {}
