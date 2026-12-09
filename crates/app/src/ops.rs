//! Hộp nhập tên / hộp xác nhận cho các thao tác git và file, và Cmd+P mở file nhanh.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;

use branchpad_core::file_tree;
use branchpad_core::git::ResetMode;
use cpui::{Color, IconName, Key, Ui};

use crate::repo::{Confirm, Prompt, RepoTab};
use crate::style::{self, Pal, SM, XS};
use crate::t;

/// Số kết quả tối đa của Cmd+P.
const QUICK_LIMIT: usize = 60;

/// Đầu hộp nhập (bản GPUI `overlay.rs:25`): icon, màu, nhãn loại ("CREATE BRANCH"…) và dòng gợi ý.
fn prompt_meta(prompt: &Prompt, p: &Pal) -> (IconName, Color, &'static str, String) {
    let short = |s: &str| s.chars().take(8).collect::<String>();
    match prompt {
        Prompt::NewBranch { start } => {
            let start = start.as_deref().map_or_else(|| "HEAD".to_string(), short);
            (IconName::GitBranch, p.primary, t!("overlay.prompt.kind.create_branch"), t!("overlay.prompt.hint.create_branch", start = start))
        }
        Prompt::TrackRemote { remote_branch } => {
            (IconName::GitBranch, p.primary, t!("overlay.prompt.kind.track_branch"), t!("overlay.prompt.hint.track_branch", remote_branch = remote_branch))
        }
        Prompt::RenameBranch { old } => (IconName::GitBranch, p.info, t!("overlay.prompt.kind.rename_branch"), t!("overlay.prompt.hint.rename_branch", old = old)),
        Prompt::NewTag { rev } => {
            let rev = if rev == "HEAD" { rev.clone() } else { short(rev) };
            (IconName::Tag, p.warning, t!("overlay.prompt.kind.create_tag"), t!("overlay.prompt.hint.create_tag", rev = rev))
        }
        Prompt::AddRemote => (IconName::Globe, p.primary, t!("overlay.prompt.kind.add_remote"), t!("overlay.prompt.hint.add_remote").into()),
        Prompt::NewFile { dir } => (IconName::FilePlus, p.success, t!("overlay.prompt.kind.new_file"), t!("overlay.prompt.hint.in_folder", dir = dir.display())),
        Prompt::NewFolder { dir } => (IconName::FolderPlus, p.warning, t!("overlay.prompt.kind.new_folder"), t!("overlay.prompt.hint.in_folder", dir = dir.display())),
        Prompt::RenameFile { path } => (IconName::Edit, p.info, t!("overlay.prompt.kind.rename_file"), t!("overlay.prompt.hint.rename_file", path = path.display())),
        Prompt::Stash => (IconName::Archive, p.info, t!("overlay.prompt.kind.stash"), t!("overlay.prompt.hint.stash").into()),
        Prompt::AddWorktree => (IconName::Folders, p.info, t!("overlay.prompt.kind.add_worktree"), t!("overlay.prompt.hint.add_worktree").into()),
        // Đổi lời nhắn một commit trong màn rebase tương tác.
        Prompt::Reword(_) => (IconName::Edit, p.info, t!("detail.rebase.new_message"), String::new()),
    }
}

/// Chữ gõ ở Cmd+P là đường dẫn tới một file có thật? `~/` = thư mục nhà, tương đối thì tính từ `root`; nhận đuôi
/// `:dòng` hoặc `:dòng:cột` (bản GPUI `overlay.rs:140`).
pub fn direct_path(query: &str, root: &Path) -> Option<(PathBuf, Option<usize>)> {
    let q = query.trim().trim_matches(|c| c == '"' || c == '\'');
    if q.is_empty() {
        return None;
    }
    // (đường dẫn, dòng): thử nguyên chuỗi, rồi bỏ `:dòng`, rồi bỏ `:dòng:cột`.
    let mut candidates = vec![(q, None)];
    if let Some((path, line)) = q.rsplit_once(':') {
        if let Ok(line) = line.parse::<usize>() {
            candidates.push((path, Some(line)));
        }
        if let Some((path, l)) = path.rsplit_once(':').filter(|_| line.parse::<usize>().is_ok()) {
            if let Ok(l) = l.parse::<usize>() {
                candidates.push((path, Some(l)));
            }
        }
    }
    candidates.into_iter().find_map(|(p, line)| {
        let path = if let Some(rest) = p.strip_prefix("~/") {
            PathBuf::from(std::env::var_os("HOME")?).join(rest)
        } else if Path::new(p).is_absolute() {
            PathBuf::from(p)
        } else {
            root.join(p)
        };
        path.is_file().then_some((path, line))
    })
}

/// Danh sách file cho Cmd+P: nạp ở luồng nền, kết quả khớp mờ chỉ tính lại khi chữ gõ đổi.
#[derive(Default)]
pub struct QuickFiles {
    files: Arc<Vec<String>>,
    /// Danh sách đang dùng còn đúng (file trên đĩa đổi thì nạp lại, vẫn dùng danh sách cũ trong lúc chờ).
    fresh: bool,
    loading: Option<Receiver<Vec<String>>>,
    /// (chữ gõ, kết quả khớp mờ, đường dẫn gõ thẳng).
    cache: Option<(String, Vec<usize>, Option<(PathBuf, Option<usize>)>)>,
}

impl QuickFiles {
    /// File trên đĩa đổi: lần mở / khung hình tới nạp lại danh sách.
    pub fn invalidate(&mut self) {
        self.fresh = false;
    }

    /// Đang nạp danh sách ở luồng nền.
    #[cfg(test)]
    pub fn loading(&self) -> bool {
        self.loading.is_some()
    }

    /// Nạp danh sách ở luồng nền nếu cần; nhận kết quả đã xong.
    fn poll(&mut self, ui: &Ui<'_>, repo: &branchpad_core::git::Repo) {
        if let Some(files) = self.loading.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.files = Arc::new(files);
            self.loading = None;
            self.cache = None;
        }
        if !self.fresh && self.loading.is_none() {
            self.fresh = true;
            let (tx, rx) = mpsc::channel();
            let (repo, waker) = (repo.clone(), ui.waker());
            std::thread::spawn(move || {
                let _ = tx.send(repo.list_files().unwrap_or_default());
                waker.wake();
            });
            self.loading = Some(rx);
        }
    }

    /// Kết quả cho `query` (tính lại khi chữ gõ hoặc danh sách đổi).
    fn hits(&mut self, query: &str, root: &Path) -> (&[usize], Option<&(PathBuf, Option<usize>)>) {
        if self.cache.as_ref().is_none_or(|(q, ..)| q != query) {
            let hits = branchpad_core::fuzzy_filter(query, &self.files, QUICK_LIMIT);
            self.cache = Some((query.to_string(), hits, direct_path(query, root)));
        }
        let (_, hits, direct) = self.cache.as_ref().expect("vừa tính");
        (hits, direct.as_ref())
    }
}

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
        let short = |s: &str| s.chars().take(8).collect::<String>();
        // Tiêu đề như bản GPUI (`commands.rs`): nói rõ đang hỏi gì.
        let title = match &prompt {
            Prompt::NewBranch { start: Some(id) } => t!("commands.prompt.new_branch_at", short = short(id)),
            Prompt::NewBranch { start: None } => t!("sidebar.prompt.new_branch").to_string(),
            Prompt::NewTag { rev } if rev != "HEAD" => t!("commands.prompt.new_tag_at", short = short(rev)),
            Prompt::NewTag { .. } => t!("sidebar.prompt.new_tag").to_string(),
            Prompt::RenameBranch { .. } | Prompt::RenameFile { .. } => t!("commands.prompt.new_name").to_string(),
            Prompt::TrackRemote { remote_branch } => t!("commands.prompt.track_branch", name = remote_branch),
            Prompt::NewFile { .. } => t!("commands.prompt.new_file").to_string(),
            Prompt::NewFolder { .. } => t!("commands.prompt.new_folder").to_string(),
            Prompt::Stash => t!("commands.prompt.stash_message").to_string(),
            Prompt::AddRemote => t!("sidebar.prompt.add_remote").to_string(),
            Prompt::AddWorktree => t!("sidebar.prompt.add_worktree").to_string(),
            Prompt::Reword(_) => t!("detail.rebase.new_message").to_string(),
        };
        let p = style::pal(ui);
        let (icon, color, kind, hint) = prompt_meta(&prompt, &p);
        let mut submit = false;
        let mut cancel = false;
        ui.dialog("prompt").title(&title).width(480.0).children(|ui| {
            ui.column().w_fill().gap(12).children(|ui| {
                ui.row().w_fill().p(10).gap(12).items_center().rounded_lg().bg(p.card).border(1, p.border).children(|ui| {
                    ui.column().size(40, 40).rounded_lg().bg(color.alpha(0.18)).border(1, color.alpha(0.45)).items_center().justify_center().children(|ui| {
                        ui.icon(icon).size(20).text_color(color);
                    });
                    ui.column().w_fill().gap(2).children(|ui| {
                        ui.text(kind).text_size(XS).font_bold().text_color(color);
                        ui.text(&hint).text_size(XS).muted();
                    });
                });
                submit |= ui.text_input(&mut text).w_fill().autofocus().submitted();
                ui.row().w_fill().gap(8).children(|ui| {
                    ui.spacer();
                    cancel = ui.button(t!("overlay.cancel")).clicked();
                    submit |= ui.button(t!("overlay.ok")).primary().disabled(text.trim().is_empty() && !matches!(prompt, Prompt::Stash)).clicked();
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
        let busy = |k: &'static str| crate::i18n::tr(k).to_string();
        match prompt {
            Prompt::NewBranch { start } => {
                let done = t!("commands.done.create_branch", v = &name);
                self.git(busy("commands.busy.create_branch"), done, move |r| r.create_branch(&name, start.as_deref(), true));
            }
            Prompt::NewTag { rev } => {
                // "tên : lời nhắn" = tag có chú thích.
                let (tag, msg) = match name.split_once(" : ") {
                    Some((a, b)) => (a.trim().to_string(), Some(b.trim().to_string())),
                    None => (name.clone(), None),
                };
                let done = t!("commands.done.create_tag", name = &tag);
                self.git(busy("commands.busy.create_tag"), done, move |r| r.create_tag(&tag, &rev, msg.as_deref()));
            }
            Prompt::RenameBranch { old } => {
                self.git(busy("commands.busy.rename_branch"), busy("commands.done.rename_branch"), move |r| r.rename_branch(&old, &name));
            }
            Prompt::TrackRemote { remote_branch } => {
                let done = t!("commands.done.track_branch", v = &name, remote_branch = &remote_branch);
                self.git(busy("commands.busy.create_branch"), done, move |r| r.track_remote_branch(&remote_branch, &name));
            }
            Prompt::NewFile { dir } => match file_tree::create_file(&dir, &name) {
                Ok(p) => {
                    self.tree.refresh_all(&self.repo);
                    self.open_in_editor(&p);
                }
                Err(e) => self.note(t!("commands.error.create_file", error = e), true),
            },
            Prompt::NewFolder { dir } => {
                if let Err(e) = file_tree::create_dir(&dir, &name) {
                    self.note(t!("commands.error.create_folder", error = e), true);
                }
                self.tree.refresh_all(&self.repo);
            }
            Prompt::RenameFile { path } => {
                if let Err(e) = file_tree::rename(&path, &name) {
                    self.note(t!("commands.error.rename", error = e), true);
                }
                self.tree.refresh_all(&self.repo);
            }
            Prompt::AddRemote => {
                let Some((rname, url)) = name.split_once(char::is_whitespace).map(|(a, b)| (a.to_string(), b.trim().to_string())) else {
                    self.note(t!("commands.error.add_remote_format"), true);
                    return;
                };
                let done = t!("commands.done.add_remote", name = &rname);
                self.git(busy("commands.busy.add_remote"), done, move |r| {
                    r.add_remote(&rname, &url)?;
                    r.fetch_remote(&rname)
                });
            }
            Prompt::AddWorktree => {
                let mut parts = name.split_whitespace();
                let path = parts.next().unwrap_or_default().to_string();
                let branch = parts.next().map(str::to_string);
                let base = self.repo.workdir().to_path_buf();
                let abs = if Path::new(&path).is_absolute() { PathBuf::from(&path) } else { base.join(&path) };
                let target = abs.display().to_string();
                let done = t!("commands.done.add_worktree", target = &target);
                self.git(busy("commands.busy.add_worktree"), done, move |r| r.add_worktree(&target, "HEAD", branch.as_deref()));
            }
            Prompt::Reword(i) => self.set_reword(i, text.trim_end().to_string()),
            Prompt::Stash => {
                self.git(busy("commands.busy.stash"), busy("commands.done.stash"), move |r| r.stash_push(&name));
            }
        }
    }

    /// Hộp xác nhận (bản GPUI `ui.rs` confirm): tiêu đề + mô tả của từng thao tác, nút Huỷ, nút phụ (nếu có)
    /// và nút chính (đỏ khi mất dữ liệu). Enter = nút chính, Esc = huỷ.
    fn confirm_dialog(&mut self, ui: &mut Ui<'_>) {
        let Some((c, opened)) = self.confirm.take() else { return };
        if !opened {
            ui.open_dialog("confirm");
        }
        let short = |s: &str| s.chars().take(8).collect::<String>();
        let name_of = |p: &std::path::Path| p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        // (tiêu đề, mô tả, nút chính, nút phụ, nút chính màu đỏ)
        let (title, detail, ok, alt, danger): (String, String, String, Option<String>, bool) = match &c {
            Confirm::DeleteBranch(n) => (
                t!("commands.delete_branch.title", name = n),
                t!("commands.delete_branch.detail").into(),
                t!("commands.force_delete").into(),
                Some(t!("commands.delete").into()),
                true,
            ),
            Confirm::DeleteRemoteBranch(n) => {
                let (remote, branch) = n.split_once('/').unwrap_or(("", n));
                (
                    t!("commands.delete_remote_branch.title", branch = branch, remote = remote),
                    t!("commands.delete_remote_branch.detail").into(),
                    t!("commands.delete_remote_branch.ok").into(),
                    None,
                    true,
                )
            }
            // "Xoá cả trên remote" chỉ có khi repo có remote (bản GPUI `commands.rs:212`).
            Confirm::DeleteTag(n) if self.remotes.is_empty() => {
                (t!("commands.delete_tag.title", name = n), t!("commands.delete_tag.detail").into(), t!("commands.delete_tag.local").into(), None, true)
            }
            Confirm::DeleteTag(n) => (
                t!("commands.delete_tag.title", name = n),
                t!("commands.delete_tag.detail").into(),
                t!("commands.delete_tag.both").into(),
                Some(t!("commands.delete_tag.local").into()),
                true,
            ),
            Confirm::DropStash(n) => (
                t!("commands.delete_named.title", name = n),
                t!("commands.stash_drop.detail").into(),
                t!("commands.stash_drop.ok").into(),
                None,
                true,
            ),
            Confirm::ResetHard(id) => (
                t!("commands.reset_hard.title", short = short(id)),
                t!("commands.reset_hard.detail").into(),
                t!("commands.reset_hard.ok").into(),
                None,
                true,
            ),
            Confirm::Trash(p) => (
                format!("{} {}?", t!("sidebar.file_menu.delete").trim_end_matches('…'), name_of(p)),
                t!("commands.delete_file.detail").into(),
                t!("sidebar.file_menu.delete").trim_end_matches('…').into(),
                None,
                true,
            ),
            Confirm::ForcePush(b) => (t!("commands.force_push.title", name = b), t!("commands.force_push.detail").into(), t!("commands.force_push.ok").into(), None, true),
            Confirm::CheckoutCommit(id) => (
                t!("history.checkout.confirm_title", short = short(id)),
                t!("history.checkout.confirm_detail").into(),
                t!("history.checkout.confirm_ok").into(),
                None,
                false,
            ),
            Confirm::Discard(paths, untracked) => {
                let what = if paths.len() == 1 {
                    paths[0].rsplit('/').next().unwrap_or(&paths[0]).to_string()
                } else {
                    t!("sidebar.discard.n_files", n = paths.len())
                };
                let tracked = paths.len() > *untracked;
                let detail = match (*untracked > 0, tracked) {
                    (true, true) => t!("sidebar.discard.detail_mixed"),
                    (true, false) => t!("sidebar.discard.detail_untracked"),
                    _ => t!("sidebar.discard.detail_unstaged"),
                };
                (t!("sidebar.discard.title", what = what), detail.into(), t!("sidebar.discard.confirm").into(), None, true)
            }
            Confirm::DiscardHunk(..) => (
                t!("detail.confirm.discard_hunk.title").into(),
                t!("detail.confirm.discard_hunk.detail").into(),
                t!("detail.hunk.discard").into(),
                None,
                true,
            ),
            Confirm::RemoveRemote(n) => (
                t!("commands.remove_remote.title", name = n),
                t!("commands.remove_remote.detail").into(),
                t!("commands.remove_remote.ok").into(),
                None,
                true,
            ),
            Confirm::RemoveWorktree(p) => (
                t!("commands.remove_worktree.title", name = name_of(p)),
                t!("commands.remove_worktree.detail").into(),
                t!("commands.force_delete").into(),
                Some(t!("commands.delete").into()),
                true,
            ),
            Confirm::StashPull => (
                t!("repo.pull.dirty_title").into(),
                t!("repo.pull.dirty_detail").into(),
                t!("repo.pull.dirty_ok").into(),
                Some("Pull".into()),
                false,
            ),
        };
        let p = style::pal(ui);
        // 0 = huỷ, 1 = nút phụ, 2 = nút chính.
        let mut answer = None;
        ui.dialog("confirm").children(|ui| {
            ui.column().w(460).gap(12).children(|ui| {
                ui.row().w_fill().gap(12).items_start().children(|ui| {
                    let color = if danger { p.danger } else { p.primary };
                    ui.column().size(40, 40).rounded_lg().bg(color.alpha(0.18)).border(1, color.alpha(0.45)).items_center().justify_center().children(|ui| {
                        ui.icon(if danger { IconName::Warning } else { IconName::Info }).size(20).text_color(color);
                    });
                    ui.column().w_fill().gap(4).children(|ui| {
                        let label = if danger { "WARNING / DESTRUCTIVE ACTION" } else { "ACTION CONFIRMATION" };
                        ui.text(label).text_size(XS).font_bold().text_color(color);
                        ui.text(&title).font_bold();
                        if !detail.is_empty() {
                            ui.text(&detail).text_size(SM).muted();
                        }
                    });
                });
                ui.row().w_fill().gap(8).children(|ui| {
                    ui.spacer();
                    if ui.button(t!("commands.cancel")).clicked() || ui.key_pressed(Key::Escape) {
                        answer = Some(0);
                    }
                    // Enter: hộp nguy hiểm có lựa chọn nhẹ hơn (Delete thay vì Force delete…) thì chọn cái nhẹ.
                    let enter = ui.key_pressed(Key::Enter);
                    let enter_alt = danger && alt.is_some();
                    if let Some(alt) = &alt {
                        if ui.button(alt).outline().clicked() || (enter && enter_alt) {
                            answer = Some(1);
                        }
                    }
                    let b = ui.button(&ok);
                    let b = if danger { b.danger() } else { b.primary() };
                    if b.clicked() || (enter && !enter_alt) {
                        answer = Some(2);
                    }
                });
            });
        });
        let Some(answer) = answer else {
            if !opened || ui.is_dialog_open("confirm") {
                self.confirm = Some((c, true));
            }
            return;
        };
        ui.close_dialog("confirm");
        if answer == 0 {
            return;
        }
        let main = answer == 2;
        let busy = |k: &'static str| crate::i18n::tr(k).to_string();
        match c {
            Confirm::DeleteBranch(n) => {
                // Nút chính "Force delete", nút phụ "Delete" (git từ chối nếu nhánh chưa merge).
                self.git(busy("commands.busy.delete_branch"), t!("commands.done.delete_branch").into(), move |r| r.delete_branch(&n, main))
            }
            Confirm::DeleteRemoteBranch(n) => {
                let (remote, branch) = n.split_once('/').map(|(a, b)| (a.to_string(), b.to_string())).unwrap_or_default();
                self.git(busy("commands.busy.delete_remote_branch"), t!("commands.done.delete_remote_branch").into(), move |r| {
                    r.delete_remote_branch(&remote, &branch)
                });
            }
            Confirm::DeleteTag(n) => {
                // Nút chính: xoá cả ở máy và trên remote mặc định (không có remote thì chỉ ở máy); nút phụ: chỉ ở máy.
                let remote = self.default_remote();
                self.git(busy("commands.busy.delete_tag"), t!("commands.done.delete_tag").into(), move |r| {
                    r.delete_tag(&n)?;
                    match (main, remote) {
                        (true, Some(rm)) => r.delete_remote_tag(&rm, &n),
                        _ => Ok(()),
                    }
                });
            }
            Confirm::DropStash(n) => {
                self.forget_stash_detail(&n);
                self.git(busy("commands.busy.stash_drop"), t!("commands.done.stash_drop").into(), move |r| r.stash_drop(&n))
            }
            Confirm::ResetHard(id) => self.git(busy("commands.busy.reset"), t!("commands.done.reset_hard").into(), move |r| r.reset(&id, ResetMode::Hard)),
            Confirm::Trash(p) => {
                if let Err(e) = file_tree::delete(&p) {
                    self.note(e.to_string(), true);
                }
                self.tree.refresh_all(&self.repo);
            }
            Confirm::ForcePush(b) => self.push_branch(b, true),
            Confirm::CheckoutCommit(id) => {
                let done = t!("commands.done.checkout", name = short(&id));
                self.git(busy("commands.busy.checkout"), done, move |r| r.checkout_detached(&id))
            }
            Confirm::Discard(paths, _) => {
                let (untracked, tracked): (Vec<String>, Vec<String>) = paths
                    .into_iter()
                    .partition(|p| self.status.entries.iter().any(|e| e.path == *p && e.kind == branchpad_core::git::EntryKind::Untracked));
                for (list, u) in [(tracked, false), (untracked, true)] {
                    if list.is_empty() {
                        continue;
                    }
                    let refs: Vec<&str> = list.iter().map(String::as_str).collect();
                    if let Err(e) = self.repo.discard(&refs, u) {
                        self.note(e.to_string(), true);
                    }
                }
                self.after_index_change();
            }
            Confirm::DiscardHunk(file, hunk) => {
                if let crate::detail::Detail::Working { diffs, .. } = &self.detail {
                    if let Some(d) = diffs.get(file) {
                        if let Err(e) = self.repo.discard_hunk(d, hunk) {
                            self.note(e.to_string(), true);
                        }
                    }
                }
                self.after_index_change();
            }
            Confirm::RemoveRemote(n) => self.git(busy("commands.busy.remove_remote"), t!("commands.done.remove_remote").into(), move |r| r.remove_remote(&n)),
            Confirm::RemoveWorktree(p) => {
                let path = p.display().to_string();
                self.git(busy("commands.busy.remove_worktree"), t!("commands.done.remove_worktree").into(), move |r| r.remove_worktree(&path, main))
            }
            Confirm::StashPull => self.pull_now(main),
        }
    }

    /// Cmd+P: tìm file theo tên (khớp mờ), hoặc gõ thẳng đường dẫn (tuyệt đối, `~/`, tương đối, kèm `:dòng`) để mở
    /// cả file ngoài repo. Enter mở dòng đang chọn.
    pub fn quick_open(&mut self, ui: &mut Ui<'_>) {
        let Some((mut query, opened)) = self.quick.take() else { return };
        if !opened {
            ui.open_dialog("quick");
            self.quick_sel = 0;
        }
        self.quick_files.poll(ui, &self.repo);
        let p = style::pal(ui);
        let root = self.repo.workdir().to_path_buf();
        let loading = self.quick_files.loading.is_some() && self.quick_files.files.is_empty();
        let files = Arc::clone(&self.quick_files.files);
        let (hits, direct) = self.quick_files.hits(&query, &root);
        let (hits, mut direct) = (hits.to_vec(), direct.cloned());
        let mut open: Option<(PathBuf, Option<usize>)> = None;
        let mut enter = false;
        let n = hits.len();
        self.quick_sel = self.quick_sel.min(n.saturating_sub(1));
        let mut sel = self.quick_sel;
        let mut moved = false;
        // Như bản GPUI: hộp rộng 580 sát phía trên cửa sổ (không nhảy khi danh sách đổi dài ngắn).
        ui.dialog("quick").width(580.0).top(56.0).children(|ui| {
            ui.column().w_fill().gap(8).children(|ui| {
                ui.row().gap(8).items_center().children(|ui| {
                    ui.icon(IconName::File).size(16).text_color(p.primary);
                    ui.text(format_args!("QUICK OPEN FILE ({})", crate::i18n::keys("mod-p"))).text_size(XS).font_bold().text_color(p.primary);
                });
                let r = ui.text_input(&mut query).w_fill().placeholder(t!("overlay.quick_open.placeholder")).icon(IconName::Search).autofocus().response();
                enter = r.submitted();
                if r.changed() {
                    sel = 0;
                }
                // ↑ / ↓ chọn dòng: đọc trên chính ô nhập (như Enter của ô chat), không đọc phím thô.
                if n > 0 {
                    if ui.key_pressed_on(&r, Key::Down) {
                        sel = (sel + 1) % n;
                        moved = true;
                    }
                    if ui.key_pressed_on(&r, Key::Up) {
                        sel = (sel + n - 1) % n;
                        moved = true;
                    }
                }
                ui.scroll().w_fill().max_h(380).gap(1).children(|ui| {
                    // Đường dẫn gõ thẳng tới một file có thật: dòng "Open file …" đầu danh sách.
                    if let Some((path, line)) = &direct {
                        let label = match line {
                            Some(l) => format!("{}:{l}", path.display()),
                            None => path.display().to_string(),
                        };
                        let r = crate::widgets::row(ui, "quick-direct", style::row_h() + 3.0, n == 0, &p, |pt, _| {
                            let (w, h) = pt.size();
                            let (fg, muted) = crate::widgets::row_colors(&p, n == 0);
                            crate::widgets::icon_v(pt, IconName::File, 8.0, h, 16.0, p.primary);
                            let f = crate::widgets::font().weight(cpui::FontWeight::MEDIUM);
                            let open_label = t!("overlay.quick_open.open_path");
                            crate::widgets::text_v(pt, f, 32.0, h, open_label, fg);
                            let nx = 32.0 + pt.measure(f, open_label) + 10.0;
                            let l = crate::widgets::fit(pt, crate::widgets::font_xs(), &label, w - nx - 8.0);
                            crate::widgets::text_v(pt, crate::widgets::font_xs(), nx, h, &l, muted);
                        });
                        if r.clicked() {
                            open = Some((path.clone(), *line));
                        }
                    }
                    if loading {
                        ui.row().w_fill().p(8).gap(8).items_center().children(|ui| {
                            ui.spinner().size(14);
                            ui.text(t!("detail.loading")).text_size(SM).muted();
                        });
                    }
                    for (k, &i) in hits.iter().enumerate() {
                        let path = &files[i];
                        let (name, dir) = crate::sidebar::split_path(path);
                        let (icon, color) = style::file_icon(name);
                        let picked = k == sel;
                        let r = crate::widgets::row(ui, ("quick", path), style::row_h() + 3.0, picked, &p, |pt, _| {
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
                            open = Some((root.join(path), None));
                        }
                    }
                });
            });
        });
        self.quick_sel = sel;
        if enter && open.is_none() {
            // Đường dẫn gõ thẳng được ưu tiên khi bắt đầu bằng `/` hoặc `~`, hoặc khi không có kết quả nào.
            let explicit = matches!(query.trim().chars().next(), Some('/' | '~'));
            open = match direct.take() {
                Some(d) if explicit || hits.is_empty() => Some(d),
                _ => hits.get(sel).map(|&i| (root.join(&files[i]), None)),
            };
        }
        if let Some((path, line)) = open {
            ui.close_dialog("quick");
            self.open_quick(&path, line);
            return;
        }
        if ui.key_pressed(Key::Escape) || (opened && !ui.is_dialog_open("quick")) {
            ui.close_dialog("quick");
            return;
        }
        self.quick = Some((query, true));
    }

    /// Mở file chọn ở Cmd+P: file trong repo thì mở các thư mục cha ở cây file để thấy nó (bản GPUI
    /// `overlay.rs:394`), có dòng thì nhảy tới dòng đó.
    fn open_quick(&mut self, path: &Path, line: Option<usize>) {
        if path.starts_with(self.repo.workdir()) {
            if let Err(e) = self.tree.reveal(&self.repo, path) {
                self.note(t!("sidebar.error.open_folder", e = e), true);
            }
        }
        self.open_in_editor(path);
        if let Some(line) = line {
            self.editor.goto_line(line);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::direct_path;

    /// Cmd+P nhận đường dẫn tuyệt đối, tương đối với repo, `~/`, kèm `:dòng` / `:dòng:cột`.
    #[test]
    fn direct_paths() {
        let dir = std::env::temp_dir().join(format!("bp-qo-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("src/a.rs"), "x").unwrap();
        let abs = dir.join("src/a.rs");
        assert_eq!(direct_path(&abs.display().to_string(), &dir), Some((abs.clone(), None)));
        assert_eq!(direct_path(&format!("{}:7", abs.display()), &dir), Some((abs.clone(), Some(7))));
        assert_eq!(direct_path("src/a.rs:12", &dir), Some((abs.clone(), Some(12))));
        assert_eq!(direct_path("src/a.rs:12:3", &dir), Some((abs.clone(), Some(12))));
        assert_eq!(direct_path(" 'src/a.rs' ", &dir), Some((abs.clone(), None)));
        assert_eq!(direct_path("src", &dir), None, "thư mục không phải file");
        assert_eq!(direct_path("nope.rs", &dir), None);
        assert_eq!(direct_path("", &dir), None);
        if let Some(home) = std::env::var_os("HOME") {
            let home = std::path::PathBuf::from(home);
            if let Ok(rel) = abs.strip_prefix(&home) {
                assert_eq!(direct_path(&format!("~/{}", rel.display()), &dir), Some((abs.clone(), None)));
            }
        }
        std::fs::remove_dir_all(dir).ok();
    }
}
