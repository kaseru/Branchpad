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
        let short = |s: &str| s.chars().take(8).collect::<String>();
        let title = match &prompt {
            // Từ menu commit: ghi rõ commit nào (bản GPUI `commands.rs:38`).
            Prompt::NewBranch { start: Some(id) } => t!("commands.prompt.new_branch_at", short = short(id)),
            Prompt::NewBranch { start: None } => t!("sidebar.prompt.new_branch").to_string(),
            Prompt::NewTag { rev } if rev != "HEAD" => t!("commands.prompt.new_tag_at", short = short(rev)),
            Prompt::NewTag { .. } => t!("sidebar.prompt.new_tag").to_string(),
            Prompt::RenameBranch { .. } => t!("sidebar.menu.rename").trim_end_matches('…').to_string(),
            Prompt::TrackRemote { .. } => t!("sidebar.menu.track").trim_end_matches('…').to_string(),
            Prompt::NewFile { .. } => t!("sidebar.prompt.new_file").to_string(),
            Prompt::NewFolder { .. } => t!("sidebar.prompt.new_folder").to_string(),
            Prompt::RenameFile { .. } => t!("sidebar.menu.rename").trim_end_matches('…').to_string(),
            Prompt::Stash => t!("commands.prompt.stash_message").to_string(),
            Prompt::AddRemote => t!("sidebar.prompt.add_remote").to_string(),
            Prompt::AddWorktree => t!("sidebar.prompt.add_worktree").to_string(),
            Prompt::Reword(_) => t!("detail.rebase.new_message").to_string(),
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
                let done = t!("commands.done.create_branch", v = &name);
                self.git(t!("commands.busy.create_branch").into(), done, move |r| r.create_branch(&name, start.as_deref(), true));
            }
            Prompt::NewTag { rev } => {
                // "tên : lời nhắn" = tag có chú thích.
                let (tag, msg) = match name.split_once(" : ") {
                    Some((a, b)) => (a.trim().to_string(), Some(b.trim().to_string())),
                    None => (name.clone(), None),
                };
                let done = t!("commands.done.create_tag", name = &tag);
                self.git(t!("commands.busy.create_tag").into(), done, move |r| r.create_tag(&tag, &rev, msg.as_deref()));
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
            Prompt::AddRemote => {
                let Some((rname, url)) = name.split_once(char::is_whitespace).map(|(a, b)| (a.to_string(), b.trim().to_string())) else {
                    self.note(t!("commands.error.add_remote_format"), true);
                    return;
                };
                let done = t!("commands.done.add_remote", name = &rname);
                self.git(t!("commands.busy.add_remote").into(), done, move |r| {
                    r.add_remote(&rname, &url)?;
                    r.fetch_remote(&rname)
                });
            }
            Prompt::AddWorktree => {
                let mut parts = name.split_whitespace();
                let path = parts.next().unwrap_or_default().to_string();
                let branch = parts.next().map(str::to_string);
                let base = self.repo.workdir().to_path_buf();
                let abs = if std::path::Path::new(&path).is_absolute() { std::path::PathBuf::from(&path) } else { base.join(&path) };
                let target = abs.display().to_string();
                let done = t!("commands.done.add_worktree", target = &target);
                self.git(t!("commands.busy.add_worktree").into(), done, move |r| r.add_worktree(&target, "HEAD", branch.as_deref()));
            }
            Prompt::Reword(i) => self.set_reword(i, text.trim_end().to_string()),
            Prompt::Stash => {
                self.git(t!("detail.loading").into(), "Stash".into(), move |r| r.stash_push(&name));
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
            Confirm::DeleteTag(n) => (
                t!("commands.delete_tag.title", name = n),
                t!("commands.delete_tag.detail").into(),
                t!("commands.delete_tag.both").into(),
                Some(t!("commands.delete_tag.local").into()),
                true,
            ),
            Confirm::DropStash(n) => (format!("{n}?"), t!("commands.stash_drop.detail").into(), t!("commands.stash_drop.ok").into(), None, true),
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
                // Nút chính: xoá cả ở máy và trên remote mặc định; nút phụ: chỉ ở máy.
                let remote = self.default_remote();
                self.git(busy("commands.busy.delete_tag"), t!("commands.done.delete_tag").into(), move |r| {
                    r.delete_tag(&n)?;
                    match (main, remote) {
                        (true, Some(rm)) => r.delete_remote_tag(&rm, &n),
                        _ => Ok(()),
                    }
                });
            }
            Confirm::DropStash(n) => self.git(busy("commands.busy.stash_drop"), t!("commands.done.stash_drop").into(), move |r| r.stash_drop(&n)),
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
        let n = hits.len();
        if !opened {
            self.quick_sel = 0;
        }
        self.quick_sel = self.quick_sel.min(n.saturating_sub(1));
        let mut sel = self.quick_sel;
        let mut moved = false;
        // Như bản GPUI: hộp rộng 580 sát phía trên cửa sổ (không nhảy khi danh sách đổi dài ngắn).
        ui.dialog("quick").width(580.0).top(56.0).children(|ui| {
            ui.column().w_fill().gap(8).children(|ui| {
                ui.row().gap(8).items_center().children(|ui| {
                    ui.icon(IconName::File).size(16).text_color(p.primary);
                    ui.text("QUICK OPEN FILE (⌘P)").text_size(XS).font_bold().text_color(p.primary);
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
        self.quick_sel = sel;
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
