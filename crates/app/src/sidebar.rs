//! Cột trái (bản GPUI `repo_view/sidebar.rs`): tên repo, danh sách điều hướng (Changes · All Commits · Files ·
//! Search), nội dung từng mục, menu chuột phải.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use branchpad_core::git::{EntryKind, GitRef, RefKind, Status, StatusEntry, WorkingSide};
use cpui::{IconName, Key, Rect, Shortcut, Ui};

use crate::detail::Detail;
use crate::repo::{Confirm, Prompt, RepoTab, SideTab};
use crate::style::{self, file_icon, folder_color, status_color, Pal, BAR_H, SM, XS};
use crate::widgets::{self, fit, font, font_xs, icon_v, row, row_button, row_colors, text_v};
use crate::t;

/// Tên file và thư mục chứa nó.
pub fn split_path(path: &str) -> (&str, &str) {
    match path.rsplit_once('/') {
        Some((dir, name)) => (name, dir),
        None => (path, ""),
    }
}

/// Phím tắt hiện cạnh mục menu (chỉ để xem, phím thật xử lý ở nơi khác).
/// "Reveal in Finder" trên macOS, "Show in Files" nơi khác.
fn reveal_label() -> &'static str {
    if cfg!(target_os = "macos") { t!("sidebar.file_menu.reveal") } else { t!("sidebar.file_menu.reveal_files") }
}

fn hint(keys: &str) -> Shortcut {
    Shortcut::parse(keys).unwrap_or_else(|| panic!("phím tắt sai: {keys}"))
}

/// Việc chọn trong menu / nút của một dòng file ở tab Thay đổi.
enum FileAct {
    Select(String, WorkingSide),
    Open(String),
    Stage(String),
    Unstage(String),
    Discard(String, bool),
    /// Mục menu file dùng chung với cây file (`file_menu`): đường dẫn tương đối, việc.
    Menu(String, &'static str),
}

/// Một dòng ở một nửa của tab Thay đổi.
enum ChangeRow<'a> {
    /// Đầu nhóm "Xung đột (n)".
    Conflicts(usize),
    File { e: &'a StatusEntry, mark: char, side: WorkingSide, buttons: &'static [IconName] },
}

/// Các file ở tab Thay đổi theo thứ tự hiện (xung đột, chưa stage, đã stage) kèm phía của chúng, cho ↑ ↓,
/// chọn dải bằng ⇧ và ⌘A.
fn change_order(status: &Status) -> Vec<(String, WorkingSide)> {
    let side_of = |e: &StatusEntry| if e.kind == EntryKind::Untracked { WorkingSide::Untracked } else { WorkingSide::Unstaged };
    status
        .conflicted()
        .map(|e| (e.path.clone(), WorkingSide::Unstaged))
        .chain(status.entries.iter().filter(|e| e.is_unstaged() || e.kind == EntryKind::Untracked).map(|e| (e.path.clone(), side_of(e))))
        .chain(status.staged().map(|e| (e.path.clone(), WorkingSide::Staged)))
        .collect()
}

/// Một dòng của tab All Commits (danh sách ảo: chỉ dựng dòng đang thấy).
enum GitRow {
    /// Đầu mục (Branches, Remotes…): id, đang mở.
    Section(&'static str, bool),
    /// Thư mục gom nhánh theo "/": khoá nhớ đóng / mở, tên, độ sâu, đang mở.
    Folder { key: String, name: String, depth: usize, open: bool },
    /// Nhánh local: chỉ số trong `refs`, nhãn (phần sau thư mục), độ sâu.
    Local { ix: usize, label: String, depth: usize },
    /// Một remote (thu gọn riêng từng cái).
    Remote { name: String, open: bool },
    RemoteBranch { ix: usize, label: String, depth: usize },
    Tag(usize),
    Stash(usize),
    Worktree(usize),
}

/// Một dòng của cây nhánh (nhóm theo dấu `/` trong tên).
#[derive(Debug, PartialEq)]
enum BranchRow {
    Folder { key: String, name: String, depth: usize, open: bool },
    Leaf { idx: usize, label: String, depth: usize },
}

#[derive(Default)]
struct BranchNode {
    dirs: BTreeMap<String, BranchNode>,
    leaves: Vec<(String, usize)>,
}

/// Dựng cây từ tên nhánh (bản GPUI `sidebar.rs:1251`): nhánh lẻ trước, thư mục sau; thư mục chứa nhánh `head`
/// mở sẵn. `prefix` đứng trước khoá của thư mục; `is_open(khoá, mặc định)` cho biết thư mục đang mở hay đóng.
fn branch_rows(names: &[&str], prefix: &str, head: Option<&str>, is_open: &dyn Fn(&str, bool) -> bool) -> Vec<BranchRow> {
    let mut root = BranchNode::default();
    for (idx, name) in names.iter().enumerate() {
        let mut segs: Vec<&str> = name.split('/').collect();
        let leaf = segs.pop().unwrap_or(name);
        let mut node = &mut root;
        for s in segs {
            node = node.dirs.entry(s.to_string()).or_default();
        }
        node.leaves.push((leaf.to_string(), idx));
    }
    struct Walk<'a> {
        prefix: &'a str,
        head: Option<&'a str>,
        is_open: &'a dyn Fn(&str, bool) -> bool,
        out: Vec<BranchRow>,
    }
    fn walk(w: &mut Walk<'_>, node: &BranchNode, path: &str, depth: usize) {
        let mut leaves = node.leaves.clone();
        leaves.sort();
        w.out.extend(leaves.into_iter().map(|(label, idx)| BranchRow::Leaf { idx, label, depth }));
        for (name, child) in &node.dirs {
            let child_path = if path.is_empty() { name.clone() } else { format!("{path}/{name}") };
            let key = format!("{}{child_path}", w.prefix);
            let default_open = w.head.is_some_and(|h| h.starts_with(&format!("{child_path}/")));
            let open = (w.is_open)(&key, default_open);
            w.out.push(BranchRow::Folder { key, name: name.clone(), depth, open });
            if open {
                walk(w, child, &child_path, depth + 1);
            }
        }
    }
    let mut w = Walk { prefix, head, is_open, out: Vec::new() };
    walk(&mut w, &root, "", 0);
    w.out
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
        if self.side != SideTab::Files {
            self.tree_active = false;
        }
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
        let order = change_order(&self.status);
        let conflicts: Vec<&StatusEntry> = self.status.conflicted().collect();
        let unstaged: Vec<&StatusEntry> = self.status.entries.iter().filter(|e| e.is_unstaged() || e.kind == EntryKind::Untracked).collect();
        let staged: Vec<&StatusEntry> = self.status.staged().collect();
        // Bỏ các file không còn trong danh sách sau khi làm mới.
        self.change_sel.retain(|(p, s)| order.iter().any(|(op, os)| op == p && *os as u8 == *s));
        let current = self.detail.working_key();
        let sel_set = &self.change_sel;
        let mut acts: Vec<FileAct> = Vec::new();
        // Nửa trên: đầu nhóm xung đột, file xung đột, file chưa stage. Nửa dưới: file đã stage.
        let mut top: Vec<ChangeRow> = Vec::new();
        if !conflicts.is_empty() {
            top.push(ChangeRow::Conflicts(conflicts.len()));
            top.extend(conflicts.iter().map(|e| ChangeRow::File { e, mark: 'U', side: WorkingSide::Unstaged, buttons: &[] }));
        }
        top.extend(unstaged.iter().map(|e| {
            let untracked = e.kind == EntryKind::Untracked;
            let (mark, side) = if untracked { ('?', WorkingSide::Untracked) } else { (e.worktree, WorkingSide::Unstaged) };
            ChangeRow::File { e, mark, side, buttons: &[IconName::Undo, IconName::Plus] }
        }));
        let bottom: Vec<ChangeRow> =
            staged.iter().map(|e| ChangeRow::File { e, mark: e.index, side: WorkingSide::Staged, buttons: &[IconName::Minus] }).collect();
        let mut stage_all = false;
        let mut unstage_all = false;
        // Hai nửa cao bằng nhau: Unstaged trên, Staged dưới.
        ui.column().w_fill().h_fill().children(|ui| {
            section_header(ui, p, &t!("sidebar.changes.unstaged", n = unstaged.len() + conflicts.len()), |ui| {
                if !unstaged.is_empty() {
                    stage_all = ui.button(t!("sidebar.changes.stage_all")).icon(IconName::Plus).small().ghost().clicked();
                }
            });
            change_list(ui, p, &top, t!("sidebar.changes.unstaged_empty"), &current, sel_set, &mut acts);
            section_header(ui, p, &t!("sidebar.changes.staged", n = staged.len()), |ui| {
                if !staged.is_empty() {
                    unstage_all = ui.button(t!("sidebar.changes.unstage_all")).icon(IconName::Minus).small().ghost().clicked();
                }
            });
            change_list(ui, p, &bottom, t!("sidebar.changes.staged_empty"), &current, sel_set, &mut acts);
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
                FileAct::Menu(rel, what) => {
                    let abs = self.repo.workdir().join(rel);
                    // File mới / thư mục mới tạo cạnh file được bấm.
                    let path = match what {
                        "new_file" | "new_folder" => abs.parent().map(Path::to_path_buf).unwrap_or(abs),
                        _ => abs,
                    };
                    self.file_menu(ui, path, what);
                }
            }
        }
    }

    /// Ô commit (bản GPUI: cao 96, nút Amend dạng bật/tắt, nút Commit nhỏ màu chính).
    fn commit_box(&mut self, ui: &mut Ui<'_>) {
        let mut commit = false;
        ui.separator();
        ui.column().w_fill().p(8).gap(8).children(|ui| {
            let r = ui.textarea(&mut self.commit_msg).multiline(4).placeholder(t!("repo.commit.placeholder", keys = crate::i18n::keys("mod-enter"))).response();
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
                    .tooltip(crate::i18n::keys("mod-enter"))
                    .clicked();
            });
        });
        if commit {
            self.commit();
        }
    }

    /// File đang chọn ở tab Thay đổi (theo thứ tự `order`); chưa chọn thì file đang xem diff.
    fn picked_changes(&self, order: &[(String, WorkingSide)]) -> Vec<(String, WorkingSide)> {
        if self.change_sel.is_empty() {
            return self.detail.working_key().into_iter().collect();
        }
        order.iter().filter(|(p, s)| self.change_sel.contains(&(p.clone(), *s as u8))).cloned().collect()
    }

    /// Bỏ thay đổi các file đang chọn (có hỏi trước). Bản GPUI: ⌫ ở tab Thay đổi, ⌘⌫ / Ctrl+Shift+D ở mọi chỗ
    /// trong repo (trừ ô nhập chữ).
    pub fn discard_selected(&mut self) {
        let order = change_order(&self.status);
        let files: Vec<(String, WorkingSide)> = self.picked_changes(&order).into_iter().filter(|(_, s)| *s != WorkingSide::Staged).collect();
        if files.is_empty() {
            return;
        }
        let untracked = files.iter().filter(|(_, s)| *s == WorkingSide::Untracked).count();
        self.confirm = Some((Confirm::Discard(files.into_iter().map(|(p, _)| p).collect(), untracked), false));
    }

    /// Phím ở tab Thay đổi khi không gõ chữ (bản GPUI `keys.rs`): ↑ ↓ chuyển file, Space stage / bỏ stage,
    /// ⌫ / Delete bỏ thay đổi (có hỏi), ⌘A chọn hết nửa đang chọn (Unstaged hoặc Staged).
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
            // Nửa đang chọn: theo mốc chọn, không có thì theo file đang xem; mặc định nửa Unstaged.
            let staged = match (&self.change_anchor, &cur) {
                (Some((_, s)), _) => *s == WorkingSide::Staged as u8,
                (None, Some((_, s))) => *s == WorkingSide::Staged,
                _ => false,
            };
            self.change_sel = order.iter().filter(|(_, s)| (*s == WorkingSide::Staged) == staged).map(|(p, s)| (p.clone(), *s as u8)).collect();
        }
        let picked = self.picked_changes(order);
        if picked.is_empty() {
            return;
        }
        if ui.key_pressed(Key::Space) {
            let (staged, other): (Vec<_>, Vec<_>) = picked.iter().cloned().partition(|(_, s)| *s == WorkingSide::Staged);
            self.stage(other.into_iter().map(|(p, _)| p).collect());
            self.unstage(staged.into_iter().map(|(p, _)| p).collect());
        }
        if ui.key_pressed(Key::Backspace) || ui.key_pressed(Key::Delete) {
            self.discard_selected();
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
                text_v(pt, font_xs(), w - 28.0, h, &crate::i18n::keys("mod-p"), p.muted);
            });
            quick = r.clicked();
            ui.row().w_fill().gap(2).items_center().children(|ui| {
                new_file = ui.button("File").icon(IconName::Plus).small().ghost().clicked();
                new_folder = ui.button(t!("sidebar.files.folder")).icon(IconName::Plus).small().ghost().clicked();
                ui.spacer();
                // Hiện / ẩn cột lịch sử + chi tiết (mặc định ẩn ở tab Files), như bản GPUI. Thư mục không có
                // git thì không có lịch sử để hiện.
                if self.repo.is_git() {
                    let tip = if center_on { t!("sidebar.files.hide_history", keys = crate::i18n::keys("mod-alt-h")) } else { t!("sidebar.files.show_history", keys = crate::i18n::keys("mod-alt-h")) };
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
        // Không đọc được thư mục gốc (bản GPUI `sidebar.rs:303`).
        if !self.tree.is_loaded(&root) {
            ui.column().p(8).children(|ui| {
                ui.text(t!("sidebar.files.unreadable")).text_size(SM).text_color(p.danger);
            });
            return;
        }
        let rows = self.tree.rows_shared();
        // Dòng chọn: các file đã bấm (chọn nhiều bằng ⌘ / ⇧), chưa bấm gì thì file đang mở ở trình soạn.
        let active = self.editor.active_path().map(Path::to_path_buf);
        let picked = self.files_sel.clone();
        let mut toggle = None;
        let mut dir_click = None;
        let mut click: Option<(PathBuf, String, u8)> = None;
        let mut menu: Option<(PathBuf, bool, &'static str)> = None;
        let (_, tree_r) = ui.column().w_fill().h_fill().children_with_response(|ui| ui.list(rows.len()).row_height(style::row_h()).fill().show(|ui, i| {
            let row_d = &rows[i];
            let e = &row_d.entry;
            let mark = if e.is_dir { self.index.dir_has_changes(&e.rel).then_some('M') } else { self.index.mark_of(&e.rel) };
            let sel = if picked.is_empty() { active.as_deref() == Some(e.path.as_path()) } else { picked.contains(&e.path) };
            let r = row(ui, ("tree", &e.path), style::row_h(), sel, p, |pt, _| {
                let (w, h) = pt.size();
                let (fg, muted) = row_colors(p, sel);
                // File trong .gitignore: chữ và biểu tượng mờ.
                let dim = |c: cpui::Color| if e.ignored { c.alpha(0.5) } else { c };
                let x = 10.0 + row_d.depth as f32 * 16.0;
                if e.is_dir {
                    let chev = if row_d.expanded { IconName::ChevronDown } else { IconName::ChevronRight };
                    icon_v(pt, chev, x, h, 12.0, muted);
                    let ic = if row_d.expanded { IconName::FolderOpen } else { IconName::Folder };
                    icon_v(pt, ic, x + 16.0, h, 16.0, dim(folder_color()));
                } else {
                    let (ic, c) = file_icon(&e.name);
                    icon_v(pt, ic, x + 16.0, h, 16.0, dim(c));
                }
                let name_c = if sel && p.dark { fg } else { mark.map_or(fg, |m| status_color(m, p)) };
                let label = fit(pt, font(), &e.name, w - x - 62.0);
                text_v(pt, font(), x + 38.0, h, &label, dim(name_c));
                if let Some(m) = mark.filter(|_| !e.is_dir) {
                    let c = status_color(m, p);
                    pt.rounded(Rect::new(w - 22.0, (h - 16.0) / 2.0, 16.0, 16.0), 4.0, c.alpha(0.15));
                    text_v(pt, font_xs().bold(), w - 18.0, h, &m.to_string(), c);
                }
            });
            // Kéo dòng sang trình soạn (mở file) / panel AI (chèn `@đường/dẫn`): dòng nằm trong nhóm đang chọn thì kéo
            // cả nhóm.
            ui.drag_source(&r.r, || {
                let group = picked.len() > 1 && picked.contains(&e.path);
                branchpad_chat::FileDrag(if group { picked.clone() } else { vec![e.path.clone()] })
            });
            if r.clicked() {
                if e.is_dir {
                    toggle = Some(e.path.clone());
                    dir_click = Some(e.path.clone());
                } else {
                    // 0 bấm một lần, 1 bấm đúp, 2 ⌘ / ⇧-click (chọn nhiều).
                    let kind = if r.double_clicked() { 1 } else if ui.input().command || ui.input().shift { 2 } else { 0 };
                    click = Some((e.path.clone(), e.rel.clone(), kind));
                }
            }
            let can_compare = picked.len() == 2 && picked.contains(&e.path);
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
                if ui.menu_item(reveal_label()).clicked() {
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
                    if can_compare {
                        ui.menu_separator();
                        if ui.menu_item(t!("sidebar.file_menu.compare")).clicked() {
                            menu = Some((e.path.clone(), false, "compare"));
                        }
                    }
                }
            });
        }));
        self.tree_rect = tree_r.rect();
        // Bấm chuột ở đâu đó (trừ menu chuột phải của cây đang mở): cây file có "focus" khi bấm trúng nó.
        if ui.input().pressed && menu.is_none() {
            self.tree_active = ui.input().pointer.is_some_and(|(x, y)| tree_r.rect().contains(x, y));
        }
        if let Some(names) = ui.drag_payload::<branchpad_chat::FileDrag>().map(|d| drag_label(&d.0)) {
            ui.drag_preview(|ui| {
                ui.text(names).text_size(SM);
            });
        }
        // Bấm thư mục: chọn nó (F2 đổi tên được), không đổi tập chọn khi đang giữ ⌘ / ⇧.
        if let Some(d) = dir_click.filter(|_| !ui.input().command && !ui.input().shift) {
            self.files_sel = vec![d];
        }
        if let Some(d) = toggle {
            if let Err(e) = self.tree.toggle(&self.repo, &d) {
                self.note(t!("sidebar.error.open_folder", e = e), true);
            }
        }
        if let Some((path, rel, kind)) = click {
            self.tree_click(path, rel, kind);
        }
        if let Some((path, _, what)) = menu {
            self.file_menu(ui, path, what);
        }
        self.files_keys(ui);
    }

    /// Phím ở cây file khi lần bấm gần nhất trúng cây: F2 đổi tên file / thư mục đang chọn (chưa chọn gì thì file đang mở).
    fn files_keys(&mut self, ui: &mut Ui<'_>) {
        if !ui.key_pressed(Key::F2) || self.prompt.is_some() || self.confirm.is_some() || self.quick.is_some() {
            return;
        }
        // Vừa bấm chỗ khác (trình soạn, ô soạn AI…): F2 không thuộc về cây file.
        if !self.tree_active {
            return;
        }
        let target = match self.files_sel.as_slice() {
            [one] => Some(one.clone()),
            [] => self.editor.tabs.get(self.editor.active).filter(|t| t.is_file()).map(|t| t.path.clone()),
            _ => None,
        };
        if let Some(path) = target.filter(|p| p.exists() && p.as_path() != self.repo.workdir()) {
            self.file_menu(ui, path, "rename");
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
            "copy" => {
                ui.copy_text(path.display());
                self.note(t!("commands.done.copy_path", rel = &rel), false);
            }
            "open" => self.open_in_editor(&path),
            "history" => self.detail = Detail::file_history(&self.repo, rel),
            "blame" => self.detail = Detail::blame(&self.repo, rel),
            "compare" => match self.files_sel.as_slice() {
                [a, b] => {
                    let (a, b) = (a.clone(), b.clone());
                    self.compare_files(a, b);
                }
                _ => self.note(t!("commands.done.compare_none"), false),
            },
            _ => {}
        }
    }

    /// Bấm file ở cây file (bản GPUI `repo_view/sidebar.rs:517`): ⌘ / ⇧-click thêm / bỏ khỏi tập chọn (so sánh
    /// hai file); bấm đúp mở hẳn; bấm một lần thì hiện diff ở cột giữa nếu cột giữa đang hiện, không thì mở tab
    /// xem nhanh.
    pub fn tree_click(&mut self, path: PathBuf, rel: String, kind: u8) {
        if kind == 2 {
            // Thư mục (chọn bằng bấm thường) không nằm chung nhóm chọn nhiều file.
            self.files_sel.retain(|p| !p.is_dir());
            if self.files_sel.is_empty() {
                // Bắt đầu chọn nhiều từ file đang mở.
                self.files_sel.extend(self.editor.active_path().filter(|p| p.is_file() && *p != path).map(Path::to_path_buf));
            }
            match self.files_sel.iter().position(|p| *p == path) {
                Some(i) => {
                    self.files_sel.remove(i);
                }
                None => self.files_sel.push(path),
            }
            return;
        }
        self.files_sel = vec![path.clone()];
        if kind == 1 {
            self.open_file(&path, true);
        } else if !self.center_visible() {
            self.open_file(&path, false);
        } else {
            let e = self.status.entries.iter().find(|e| e.path == rel);
            let side = match e {
                Some(e) if e.kind == EntryKind::Untracked => WorkingSide::Untracked,
                Some(e) if !e.is_unstaged() && e.is_staged() => WorkingSide::Staged,
                _ => WorkingSide::Unstaged,
            };
            self.detail = Detail::working(&self.repo, rel, side);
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
            let r = row(ui, "open-editors", style::row_h(), false, p, |pt, _| {
                let h = pt.size().1;
                let arrow = if open { "▾" } else { "▸" };
                text_v(pt, font_xs().bold(), 8.0, h, &format!("{arrow} {} ({})", t!("sidebar.files.open_editors"), self.editor.tabs.len()), p.muted);
            });
            toggle = r.clicked();
            if open {
                ui.scroll().w_fill().max_h(180).children(|ui| {
                    for (i, tab) in self.editor.tabs.iter().enumerate() {
                        let sel = i == self.editor.active;
                        let name = tab.title();
                        let rel = if tab.is_file() { tab.path.strip_prefix(&root).ok().and_then(|r| r.parent()).map(|d| d.display().to_string()).unwrap_or_default() } else { String::new() };
                        let dirty = tab.dirty();
                        let r = row(ui, ("oe", i, &tab.path), style::row_h(), sel, p, |pt, hov| {
                            let (w, h) = pt.size();
                            let (fg, muted) = row_colors(p, sel);
                            let (ic, c) = file_icon(&tab.name());
                            icon_v(pt, ic, 8.0, h, 16.0, c);
                            text_v(pt, font(), 30.0, h, &name, fg);
                            let nx = 30.0 + pt.measure(font(), &name) + 8.0;
                            let d = fit(pt, font_xs(), &rel, w - nx - 28.0);
                            text_v(pt, font_xs(), nx, h, &d, muted);
                            widgets::tab_close(pt, 4.0, h, false, dirty && !hov, fg, muted);
                        });
                        // Như tab trình soạn: bấm × hoặc bấm chuột giữa vào dòng là đóng.
                        if r.hit_right(4.0, 20.0) || r.r.middle_clicked() {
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
            self.reveal_editor();
            self.editor.activate(i);
        }
        if let Some(i) = close {
            self.editor.active = i;
            self.editor.close_active();
        }
    }


    // ---- All Commits: nhánh, remote, tag, stash, worktree ----

    /// Thư mục nhánh / remote đang mở: người dùng đã đóng / mở thì theo đó, không thì `default`.
    fn ref_node_open(&self, key: &str, default: bool) -> bool {
        self.ref_open.get(key).copied().unwrap_or(default)
    }

    /// Các dòng của tab All Commits (bản GPUI `build_git_rows`): nhánh local và nhánh của từng remote gom thư mục
    /// theo "/", thư mục chứa nhánh hiện tại mở sẵn; mỗi remote thu gọn riêng.
    fn git_rows(&self) -> Vec<GitRow> {
        let head = self.status.branch.as_deref();
        let is_open = |key: &str, default: bool| self.ref_node_open(key, default);
        let mut rows = Vec::new();
        for id in ["branches", "remotes", "tags", "stashes", "worktrees"] {
            let open = !self.collapsed.contains(id);
            rows.push(GitRow::Section(id, open));
            if !open {
                continue;
            }
            match id {
                "branches" => {
                    let locals: Vec<(usize, &GitRef)> = self.refs.iter().enumerate().filter(|(_, r)| r.kind == RefKind::Local).collect();
                    let names: Vec<&str> = locals.iter().map(|(_, r)| r.name.as_str()).collect();
                    rows.extend(branch_rows(&names, "local:", head, &is_open).into_iter().map(|r| match r {
                        BranchRow::Folder { key, name, depth, open } => GitRow::Folder { key, name, depth: depth + 1, open },
                        BranchRow::Leaf { idx, label, depth } => GitRow::Local { ix: locals[idx].0, label, depth: depth + 1 },
                    }));
                }
                "remotes" => {
                    for rm in &self.remotes {
                        let key = format!("remote:{}", rm.name);
                        let open = is_open(&key, true);
                        rows.push(GitRow::Remote { name: rm.name.clone(), open });
                        if !open {
                            continue;
                        }
                        let prefix = format!("{}/", rm.name);
                        let branches: Vec<(usize, &str)> = (self.refs.iter().enumerate())
                            .filter(|(_, r)| r.kind == RefKind::Remote)
                            .filter_map(|(i, r)| r.name.strip_prefix(&prefix).map(|short| (i, short)))
                            .collect();
                        let names: Vec<&str> = branches.iter().map(|(_, n)| *n).collect();
                        rows.extend(branch_rows(&names, &format!("{key}/"), None, &is_open).into_iter().map(|r| match r {
                            BranchRow::Folder { key, name, depth, open } => GitRow::Folder { key, name, depth: depth + 2, open },
                            BranchRow::Leaf { idx, label, depth } => GitRow::RemoteBranch { ix: branches[idx].0, label, depth: depth + 2 },
                        }));
                    }
                }
                "tags" => rows.extend((self.refs.iter().enumerate()).filter(|(_, r)| r.kind == RefKind::Tag).map(|(i, _)| GitRow::Tag(i))),
                "stashes" => rows.extend((0..self.stashes.len()).map(GitRow::Stash)),
                _ => rows.extend((0..self.worktrees.len()).filter(|&i| !self.worktrees[i].bare).map(GitRow::Worktree)),
            }
        }
        rows
    }

    fn git_view(&mut self, ui: &mut Ui<'_>, p: &Pal) {
        let head = self.status.branch.clone();
        let rows = self.git_rows();
        let rh = style::row_h();
        let mut act: Option<(&'static str, String)> = None;
        let mut toggle: Option<String> = None;
        let here = self.repo.workdir().to_path_buf();
        ui.column().w_fill().h_fill().px(4).py(4).children(|ui| {
            ui.list(rows.len()).row_height(rh).fill().show(|ui, i| match &rows[i] {
                GitRow::Section(id, open) => {
                    let (title, tip) = match *id {
                        "branches" => (t!("sidebar.section.branches"), t!("sidebar.tip.new_branch")),
                        "remotes" => (t!("sidebar.section.remotes"), t!("sidebar.tip.add_remote")),
                        "tags" => (t!("sidebar.section.tags"), t!("sidebar.tip.new_tag")),
                        "stashes" => (t!("sidebar.section.stashes"), t!("sidebar.tip.stash")),
                        _ => (t!("sidebar.section.worktrees"), t!("sidebar.tip.add_worktree")),
                    };
                    let mut add = false;
                    let (_, r) = ui.row().w_fill().h(rh).pl(8).pr(2).gap(6).items_center().hover(|st| st.bg(p.hover)).rounded_sm().children_with_response(|ui| {
                        ui.icon(if *open { IconName::ChevronDown } else { IconName::ChevronRight }).size(12).text_color(p.muted);
                        ui.text(title).text_size(SM).font_bold().truncate().w_fill();
                        // Nút "+" có chú thích như bản GPUI (`sidebar.rs:1063`).
                        add = ui.button("").icon(IconName::Plus).small().ghost().tooltip(tip).clicked();
                    });
                    if add {
                        act = Some(("add", id.to_string()));
                    } else if r.clicked() {
                        toggle = Some(id.to_string());
                    }
                }
                GitRow::Folder { key, name, depth, open } => {
                    if folder_row(ui, p, key, *depth, name, *open, rh).clicked() {
                        toggle = Some(key.clone());
                    }
                }
                GitRow::Local { ix, label, depth } => {
                    let b = &self.refs[*ix];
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
                    let r = node_row(ui, p, ("b", &b.name), *depth, icon, None, label, &extra, is_head, rh);
                    // Bấm một lần: nhảy tới commit trong lịch sử (bản GPUI `reveal_commit`).
                    if r.clicked() {
                        act = Some(("reveal", b.oid.clone()));
                    }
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
                                continue;
                            }
                            let item = ui.menu_item(label).disabled(is_head && matches!(k, "checkout" | "merge" | "rebase" | "delete"));
                            let item = match k {
                                "checkout" => item.shortcut(hint("space")),
                                "delete" => item.shortcut(hint("mod-backspace")),
                                _ => item,
                            };
                            if item.clicked() {
                                act = Some((k, b.name.clone()));
                            }
                        }
                    });
                }
                GitRow::Remote { name, open } => {
                    let r = row(ui, ("rm", name), rh, false, p, |pt, _| {
                        let h = pt.size().1;
                        let x = 8.0 + 14.0;
                        icon_v(pt, if *open { IconName::ChevronDown } else { IconName::ChevronRight }, x, h, 12.0, p.muted);
                        icon_v(pt, IconName::Globe, x + 14.0, h, 16.0, p.muted);
                        text_v(pt, font(), x + 36.0, h, name, p.fg);
                    });
                    if r.clicked() {
                        toggle = Some(format!("remote:{name}"));
                    }
                    ui.context_menu(&r.r).children(|ui| {
                        if ui.menu_item(t!("sidebar.menu.remote_fetch")).clicked() {
                            act = Some(("fetch_remote", name.clone()));
                        }
                        ui.menu_separator();
                        if ui.menu_item(t!("sidebar.menu.remote_remove")).danger().clicked() {
                            act = Some(("remove_remote", name.clone()));
                        }
                    });
                }
                GitRow::RemoteBranch { ix, label, depth } => {
                    let b = &self.refs[*ix];
                    let r = node_row(ui, p, ("rb", &b.name), *depth, IconName::GitBranch, None, label, "", false, rh);
                    if r.clicked() {
                        act = Some(("reveal", b.oid.clone()));
                    }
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
                        if ui.menu_item(t!("sidebar.menu.delete_remote_branch")).danger().shortcut(hint("mod-backspace")).clicked() {
                            act = Some(("delete_remote", b.name.clone()));
                        }
                    });
                }
                GitRow::Tag(ix) => {
                    let tg = &self.refs[*ix];
                    let r = node_row(ui, p, ("t", &tg.name), 1, IconName::Star, None, &tg.name, "", false, rh);
                    if r.clicked() {
                        act = Some(("reveal", tg.oid.clone()));
                    }
                    ui.context_menu(&r.r).children(|ui| {
                        if ui.menu_item(t!("sidebar.menu.checkout")).shortcut(hint("space")).clicked() {
                            act = Some(("checkout_tag", tg.name.clone()));
                        }
                        if ui.menu_item(t!("sidebar.menu.tag_push")).clicked() {
                            act = Some(("push_tag", tg.name.clone()));
                        }
                        ui.menu_separator();
                        if ui.menu_item(t!("sidebar.menu.delete")).danger().shortcut(hint("mod-backspace")).clicked() {
                            act = Some(("delete_tag", tg.name.clone()));
                        }
                    });
                }
                GitRow::Stash(ix) => {
                    let s = &self.stashes[*ix];
                    let r = node_row(ui, p, ("s", &s.name), 1, IconName::Archive, None, &s.message, &s.name, false, rh);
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
                        if ui.menu_item(t!("sidebar.menu.delete")).danger().shortcut(hint("mod-backspace")).clicked() {
                            act = Some(("stash_drop", s.name.clone()));
                        }
                    });
                }
                GitRow::Worktree(ix) => {
                    let w = &self.worktrees[*ix];
                    let name = w.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    let b = w.branch.clone().unwrap_or_else(|| t!("sidebar.worktree.detached").into());
                    let extra = if w.is_main { t!("sidebar.worktree.main", b = &b) } else { b };
                    let cur = w.path == here;
                    let r = node_row(ui, p, ("w", &w.path), 1, IconName::Folder, Some(p.primary), &name, &extra, cur, rh);
                    if r.double_clicked() && !cur {
                        act = Some(("open_worktree", w.path.display().to_string()));
                    }
                    ui.context_menu(&r.r).children(|ui| {
                        if ui.menu_item(t!("sidebar.menu.worktree_open")).disabled(cur).clicked() {
                            act = Some(("open_worktree", w.path.display().to_string()));
                        }
                        ui.menu_separator();
                        if ui.menu_item(t!("sidebar.menu.worktree_remove")).danger().shortcut(hint("mod-backspace")).disabled(cur || w.is_main).clicked() {
                            act = Some(("remove_worktree", w.path.display().to_string()));
                        }
                    });
                }
            });
        });
        if let Some(key) = toggle {
            match ["branches", "remotes", "tags", "stashes", "worktrees"].into_iter().find(|id| *id == key) {
                Some(id) => {
                    if !self.collapsed.remove(id) {
                        self.collapsed.insert(id);
                    }
                }
                None => {
                    // Thư mục nhánh: mặc định mở khi chứa nhánh hiện tại; remote: mặc định mở.
                    let default = rows.iter().find_map(|r| match r {
                        GitRow::Folder { key: k, open, .. } if *k == key => Some(*open),
                        GitRow::Remote { name, open } if format!("remote:{name}") == key => Some(*open),
                        _ => None,
                    });
                    if let Some(open) = default {
                        self.ref_open.insert(key, !open);
                    }
                }
            }
        }
        if let Some((k, name)) = act {
            self.ref_action(k, name);
        }
    }

    /// Việc chọn ở tab All Commits / menu nhánh. Chữ "đang chạy… / xong" như bản GPUI (`commands.busy.*` /
    /// `commands.done.*`).
    pub fn ref_action(&mut self, k: &str, name: String) {
        let busy = |key: &'static str| crate::i18n::tr(key).to_string();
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
                let done = t!("commands.done.checkout", name = &name);
                self.git(busy("commands.busy.checkout"), done, move |r| r.checkout_detached(&name))
            }
            "merge" => {
                let done = t!("commands.done.merge", name = &name);
                self.git(busy("commands.busy.merge"), done, move |r| r.merge(&name, false))
            }
            "rebase" => {
                let done = t!("commands.done.rebase", name = &name);
                self.git(busy("commands.busy.rebase"), done, move |r| r.rebase_onto(&name))
            }
            "push" => self.push_branch(name, false),
            "force_push" => self.confirm = Some((Confirm::ForcePush(name), false)),
            "rename" => self.prompt = Some((Prompt::RenameBranch { old: name }, String::new(), false)),
            "delete" => self.confirm = Some((Confirm::DeleteBranch(name), false)),
            "remove_remote" => self.confirm = Some((Confirm::RemoveRemote(name), false)),
            "remove_worktree" => self.confirm = Some((Confirm::RemoveWorktree(PathBuf::from(name)), false)),
            "fetch_remote" => {
                let done = t!("commands.done.fetch", name = &name);
                self.git(busy("commands.busy.fetch"), done, move |r| r.fetch_remote(&name))
            }
            "track" => {
                let local = name.split_once('/').map_or(name.clone(), |(_, b)| b.to_string());
                // Hộp chưa mở (cờ `false`): mở ở khung hình tới, giữ tên gợi ý.
                self.prompt = Some((Prompt::TrackRemote { remote_branch: name }, local, false));
            }
            "delete_remote" => self.confirm = Some((Confirm::DeleteRemoteBranch(name), false)),
            // Đẩy tag lên remote mặc định (origin trước), như bản GPUI `commands.rs:203`.
            "push_tag" => {
                let Some(remote) = self.default_remote() else {
                    self.note(t!("commands.error.no_remote"), true);
                    return;
                };
                let done = t!("commands.done.push_tag", name = &name, remote = &remote);
                self.git(busy("commands.busy.push_tag"), done, move |r| r.push_tag(&remote, &name));
            }
            "delete_tag" => self.confirm = Some((Confirm::DeleteTag(name), false)),
            "view_stash" => self.detail = Detail::stash(&self.repo, name),
            "stash_apply" => self.git(busy("commands.busy.stash_apply"), busy("commands.done.stash_apply"), move |r| r.stash_apply(&name)),
            "stash_pop" => {
                // Stash sắp mất: thôi hiện nó ở khung chi tiết (bản GPUI `commands.rs:239`).
                self.forget_stash_detail(&name);
                self.git(busy("commands.busy.stash_pop"), busy("commands.done.stash_pop"), move |r| r.stash_pop(&name))
            }
            "stash_drop" => self.confirm = Some((Confirm::DropStash(name), false)),
            "open_worktree" => self.open_requests.push(PathBuf::from(name)),
            // Bấm một lần nhánh / tag: cuộn lịch sử tới commit của nó (bản GPUI `sidebar.rs:1116`).
            "reveal" => self.reveal_commit(&name),
            _ => {}
        }
    }

    /// Khung chi tiết đang hiện stash `name` (sắp bị pop / drop): xoá khung.
    pub fn forget_stash_detail(&mut self, name: &str) {
        if matches!(&self.detail, Detail::Stash { name: n, .. } if n == name) {
            self.detail = Detail::None;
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
}

/// Chữ trên ô xem trước khi kéo file: tên file, nhiều file thì "tên (+n)".
fn drag_label(paths: &[PathBuf]) -> String {
    let name = |p: &PathBuf| p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    match paths {
        [] => String::new(),
        [one] => name(one),
        [first, rest @ ..] => format!("{} (+{})", name(first), rest.len()),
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

/// Một nửa của tab Thay đổi: danh sách ảo (chỉ dựng dòng đang thấy), trống thì hiện `empty`.
fn change_list(
    ui: &mut Ui<'_>,
    p: &Pal,
    rows: &[ChangeRow],
    empty: &str,
    current: &Option<(String, WorkingSide)>,
    sel_set: &std::collections::BTreeSet<(String, u8)>,
    acts: &mut Vec<FileAct>,
) {
    let rh = style::row_h();
    ui.column().w_fill().h_fill().px(4).py(2).children(|ui| {
        if rows.is_empty() {
            ui.column().p(8).children(|ui| {
                ui.text(empty).muted().text_size(SM);
            });
            return;
        }
        ui.list(rows.len()).row_height(rh).fill().show(|ui, i| match &rows[i] {
            ChangeRow::Conflicts(n) => {
                ui.row().w_fill().h(rh).px(8).items_center().bg(p.card.alpha(0.5)).children(|ui| {
                    ui.text(t!("sidebar.changes.conflicts", n = n)).text_size(XS).font_bold().muted();
                });
            }
            ChangeRow::File { e, mark, side, buttons } => file_row(ui, p, e, *mark, *side, current, sel_set, buttons, acts),
        });
    });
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
    let r = row(ui, ("chg", &e.path, side as u8), style::row_h(), sel, p, |pt, _| {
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
    // Menu như bản GPUI (`change_menu` + `file_menu`, `sidebar.rs:29-74`): stage / bỏ stage / bỏ thay đổi, rồi các
    // mục của file, kèm phím tắt.
    ui.context_menu(&r.r).children(|ui| {
        let path = &e.path;
        // File xung đột: xử lý ở khung xung đột, không stage / bỏ thay đổi từ menu.
        if mark != 'U' {
            if side == WorkingSide::Staged {
                if ui.menu_item(t!("sidebar.tip.unstage")).shortcut(hint("space")).clicked() {
                    acts.push(FileAct::Unstage(path.clone()));
                }
            } else {
                if ui.menu_item(t!("sidebar.tip.stage")).shortcut(hint("space")).clicked() {
                    acts.push(FileAct::Stage(path.clone()));
                }
                if ui.menu_item(t!("sidebar.tip.discard")).danger().shortcut(hint("mod-backspace")).clicked() {
                    acts.push(FileAct::Discard(path.clone(), side == WorkingSide::Untracked));
                }
            }
            ui.menu_separator();
        }
        let items: [(&str, &'static str, Option<&str>); 11] = [
            (t!("sidebar.file_menu.new_file"), "new_file", None),
            (t!("sidebar.file_menu.new_folder"), "new_folder", None),
            ("-", "", None),
            (t!("sidebar.menu.rename"), "rename", None),
            (t!("sidebar.file_menu.delete"), "trash", Some("mod-backspace")),
            ("-", "", None),
            (reveal_label(), "reveal", Some("mod-alt-r")),
            (t!("sidebar.file_menu.copy_path"), "copy", Some("mod-alt-c")),
            (t!("sidebar.file_menu.open_editor"), "open", Some("mod-o")),
            (t!("sidebar.file_menu.history"), "history", None),
            (t!("sidebar.file_menu.blame"), "blame", None),
        ];
        for (label, what, keys) in items {
            if label == "-" {
                ui.menu_separator();
                continue;
            }
            let item = ui.menu_item(label);
            let item = match keys {
                Some(k) => item.shortcut(hint(k)),
                None => item,
            };
            let item = if what == "trash" { item.danger() } else { item };
            if item.clicked() {
                acts.push(FileAct::Menu(path.clone(), what));
            }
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
    h: f32,
) -> widgets::Row {
    row(ui, key, h, current, p, |pt, _| {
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

/// Thư mục gom nhánh ở tab All Commits: mũi tên mở / đóng, icon thư mục, tên.
fn folder_row(ui: &mut Ui<'_>, p: &Pal, key: &str, depth: usize, name: &str, open: bool, h: f32) -> widgets::Row {
    row(ui, ("bf", key), h, false, p, |pt, _| {
        let (w, h) = pt.size();
        let x = 8.0 + depth as f32 * 14.0 - 14.0;
        icon_v(pt, if open { IconName::ChevronDown } else { IconName::ChevronRight }, x, h, 12.0, p.muted);
        icon_v(pt, if open { IconName::FolderOpen } else { IconName::Folder }, x + 14.0, h, 16.0, folder_color());
        let l = fit(pt, font(), name, w - x - 40.0);
        text_v(pt, font(), x + 36.0, h, &l, p.fg);
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Nhánh gom thư mục theo "/": nhánh lẻ trước, thư mục sau, thư mục chứa nhánh hiện tại mở sẵn.
    #[test]
    fn groups_branches_by_slash() {
        let names = ["main", "feat/a", "feat/b", "dev/x/y", "zeta"];
        let rows = branch_rows(&names, "local:", Some("dev/x/y"), &|_, d| d);
        let shape: Vec<String> = rows
            .iter()
            .map(|r| match r {
                BranchRow::Folder { name, depth, open, .. } => format!("D{depth}:{name}:{open}"),
                BranchRow::Leaf { label, depth, .. } => format!("L{depth}:{label}"),
            })
            .collect();
        assert_eq!(shape, ["L0:main", "L0:zeta", "D0:dev:true", "D1:x:true", "L2:y", "D0:feat:false"]);
        // Mở thư mục "feat" bằng tay: hiện hai nhánh bên trong, khoá có tiền tố.
        let rows = branch_rows(&names, "local:", None, &|k, d| d || k == "local:feat");
        assert!(rows.contains(&BranchRow::Folder { key: "local:feat".into(), name: "feat".into(), depth: 0, open: true }));
        assert!(rows.contains(&BranchRow::Leaf { idx: 2, label: "b".into(), depth: 1 }));
        assert!(rows.contains(&BranchRow::Folder { key: "local:dev".into(), name: "dev".into(), depth: 0, open: false }));
    }
}
