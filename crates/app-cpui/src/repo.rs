//! Một tab repo: cột trái (Files · Thay đổi · Git), giữa (lịch sử + chi tiết), phải (trình soạn + panel AI).

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};

use branchpad_chat::ChatApp;
use branchpad_core::git::{GitRef, PullMode, Repo, StashEntry, Status, StatusIndex};
use branchpad_core::{FileTree, Settings, WatchBatch, Watcher};
use cpui::{IconName, Ui, Waker};

use crate::detail::Detail;
use crate::editor::Editor;
use crate::history::History;
use crate::jobs::Jobs;
use crate::{t, Command};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SideTab {
    Files,
    Changes,
    Git,
}

pub struct RepoTab {
    pub repo: Repo,
    name: String,
    pub status: Status,
    pub index: StatusIndex,
    pub refs: Vec<GitRef>,
    pub stashes: Vec<StashEntry>,
    pub tree: FileTree,
    pub history: History,
    pub detail: Detail,
    pub editor: Editor,
    chat: ChatApp,
    pub side: SideTab,
    pub commit_msg: String,
    pub amend: bool,
    show_center: bool,
    show_editor: bool,
    show_agent: bool,
    left_w: f32,
    center_w: f32,
    editor_w: f32,
    pub history_h: f32,
    pub jobs: Jobs,
    _watcher: Option<Watcher>,
    fs: Receiver<WatchBatch>,
    /// Thông báo chờ hiện (chữ, có phải lỗi).
    pub notes: Vec<(String, bool)>,
    /// File chờ xác nhận bỏ thay đổi (đường dẫn, là file mới chưa theo dõi).
    pub pending_discard: Option<(String, bool)>,
}

impl RepoTab {
    pub fn open(path: &Path, settings: &Settings, waker: Waker) -> Result<Self, String> {
        let repo = Repo::open(path).map_err(|e| e.to_string())?;
        let name = repo.name();
        let (tx, fs) = mpsc::channel();
        let w = waker.clone();
        let watcher = Watcher::start(repo.workdir(), repo.git_dir(), move |batch| {
            let _ = tx.send(batch);
            w.wake();
        })
        .map_err(|e| eprintln!("branchpad: cannot watch file changes: {e}"))
        .ok();
        let tree = FileTree::new(&repo).unwrap_or_else(|_| FileTree::empty(&repo));
        let state = settings.repo_state.get(repo.workdir()).cloned().unwrap_or_default();
        let mut chat = ChatApp::new(repo.workdir().to_path_buf());
        chat.waker = Some(waker.clone());
        let mut tab = Self {
            name,
            status: Status::default(),
            index: StatusIndex::new(&Status::default()),
            refs: Vec::new(),
            stashes: Vec::new(),
            tree,
            history: History::default(),
            detail: Detail::None,
            editor: Editor::default(),
            chat,
            side: match state.sidebar.as_str() {
                "files" => SideTab::Files,
                "git" => SideTab::Git,
                _ => SideTab::Changes,
            },
            commit_msg: String::new(),
            amend: false,
            show_center: true,
            show_editor: !state.hide_editor,
            show_agent: state.show_agent,
            left_w: 300.0,
            center_w: 560.0,
            editor_w: 460.0,
            history_h: 340.0,
            jobs: Jobs::new(waker),
            _watcher: watcher,
            fs,
            notes: Vec::new(),
            pending_discard: None,
            repo,
        };
        tab.refresh();
        tab.history.reload(&tab.repo);
        for f in state.open_files.iter().filter(|f| f.is_file()) {
            tab.editor.open(f);
        }
        Ok(tab)
    }

    /// `BRANCHPAD_DEMO`: chọn commit đầu và mở README, để chụp soát các khung khi không bấm được chuột.
    pub fn demo(&mut self) {
        if let Some(id) = self.history.commits.first().map(|c| c.id.clone()) {
            self.history.selected = Some(id.clone());
            self.detail = Detail::commit(&self.repo, &id);
        }
        let readme = self.repo.workdir().join("README.md");
        if readme.is_file() {
            self.open_in_editor(&readme);
        }
        if std::env::var("BRANCHPAD_DEMO").as_deref() == Ok("files") {
            self.side = SideTab::Files;
        }
    }

    pub fn workdir(&self) -> &Path {
        self.repo.workdir()
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// Đọc lại trạng thái, nhánh, stash (nhanh, chạy ngay trên luồng giao diện như bản GPUI làm ở nền).
    pub fn refresh(&mut self) {
        match self.repo.status() {
            Ok(s) => {
                self.index = StatusIndex::new(&s);
                self.status = s;
            }
            Err(e) => self.notes.push((e.to_string(), true)),
        }
        self.refs = self.repo.refs().unwrap_or_default();
        self.stashes = self.repo.stashes().unwrap_or_default();
    }

    /// Nhận sự kiện file / việc nền / AI (cả khi tab không hiện).
    pub fn poll(&mut self) {
        let mut paths: Vec<PathBuf> = Vec::new();
        let mut git = false;
        for b in self.fs.try_iter() {
            git |= b.git_changed;
            paths.extend(b.paths);
        }
        if !paths.is_empty() || git {
            self.refresh();
            self.tree.refresh_paths(&self.repo, paths.iter());
            self.editor.reload_changed(&paths);
            if git {
                self.history.reload(&self.repo);
            }
            self.detail.refresh_working(&self.repo);
        }
        for d in self.jobs.finished() {
            match d.result {
                Ok(()) => self.notes.push((d.ok_text, false)),
                Err(e) => self.notes.push((e, true)),
            }
            self.refresh();
            self.tree.refresh_all(&self.repo);
            if d.history_changed {
                self.history.reload(&self.repo);
            }
            self.detail.refresh_working(&self.repo);
        }
        self.chat.poll();
    }

    fn handle_actions(&mut self, ui: &mut Ui<'_>) {
        if ui.action(Command::Refresh) {
            self.refresh();
            self.tree.refresh_all(&self.repo);
            self.history.reload(&self.repo);
        }
        if ui.action(Command::Fetch) {
            self.fetch();
        }
        if ui.action(Command::Pull) {
            self.pull();
        }
        if ui.action(Command::Push) {
            self.push();
        }
        if ui.action(Command::StageAll) {
            self.stage_all();
        }
        if ui.action(Command::UnstageAll) {
            self.unstage_all();
        }
        if ui.action(Command::ToggleEditor) {
            self.show_editor = !self.show_editor;
        }
        if ui.action(Command::ToggleCenter) {
            self.show_center = !self.show_center;
        }
        if ui.action(Command::ToggleAgent) {
            self.show_agent = !self.show_agent;
        }
        if ui.action(Command::FilesTab) {
            self.side = SideTab::Files;
        }
        if ui.action(Command::ChangesTab) {
            self.side = SideTab::Changes;
        }
        if ui.action(Command::GitTab) {
            self.side = SideTab::Git;
        }
        if ui.action(Command::Save) {
            if let Err(e) = self.editor.save_active() {
                self.notes.push((e, true));
            }
        }
        if ui.action(Command::CloseTab) {
            self.editor.close_active();
        }
    }

    pub fn fetch(&mut self) {
        self.jobs.run(&self.repo, t!("repo.fetch.busy").into(), t!("repo.fetch.done").into(), true, |r| {
            r.fetch_all().map_err(|e| e.to_string())
        });
    }

    fn pull(&mut self) {
        if self.status.upstream.is_none() {
            self.notes.push((t!("repo.pull.no_upstream").into(), true));
            return;
        }
        self.jobs.run(&self.repo, t!("repo.pull.busy").into(), t!("repo.pull.done").into(), true, |r| {
            r.pull(PullMode::Merge, false).map_err(|e| e.to_string())
        });
    }

    fn push(&mut self) {
        let Some(branch) = self.status.branch.clone() else {
            self.notes.push((t!("repo.push.detached").into(), true));
            return;
        };
        let remotes = self.repo.remotes().unwrap_or_default();
        // Có upstream thì đẩy lên đó; chưa có thì lên remote đầu tiên, cùng tên, đặt upstream.
        let (remote, remote_branch, set_upstream) = match self.status.upstream.as_deref().and_then(|u| u.split_once('/')) {
            Some((r, b)) => (r.to_string(), b.to_string(), false),
            None => match remotes.first() {
                Some(r) => (r.name.clone(), branch.clone(), true),
                None => {
                    self.notes.push((t!("repo.push.no_remote").into(), true));
                    return;
                }
            },
        };
        let done = t!("repo.push.done", branch = &branch, remote = &remote, remote_branch = &remote_branch);
        self.jobs.run(&self.repo, t!("repo.push.busy").into(), done, true, move |r| {
            r.push(&remote, &branch, &remote_branch, set_upstream, false).map_err(|e| e.to_string())
        });
    }

    pub fn stage_all(&mut self) {
        let paths: Vec<String> = self.status.entries.iter().filter(|e| e.is_unstaged() || e.kind == branchpad_core::git::EntryKind::Untracked).map(|e| e.path.clone()).collect();
        self.stage(paths);
    }

    pub fn unstage_all(&mut self) {
        let paths: Vec<String> = self.status.staged().map(|e| e.path.clone()).collect();
        self.unstage(paths);
    }

    pub fn stage(&mut self, paths: Vec<String>) {
        if paths.is_empty() {
            return;
        }
        let refs: Vec<&str> = paths.iter().map(String::as_str).collect();
        if let Err(e) = self.repo.stage(&refs) {
            self.notes.push((e.to_string(), true));
        }
        self.after_index_change();
    }

    pub fn unstage(&mut self, paths: Vec<String>) {
        if paths.is_empty() {
            return;
        }
        let refs: Vec<&str> = paths.iter().map(String::as_str).collect();
        if let Err(e) = self.repo.unstage(&refs, self.status.head_oid.is_some()) {
            self.notes.push((e.to_string(), true));
        }
        self.after_index_change();
    }

    pub fn after_index_change(&mut self) {
        self.refresh();
        self.detail.refresh_working(&self.repo);
    }

    pub fn commit(&mut self) {
        let msg = self.commit_msg.trim().to_string();
        if msg.is_empty() || (self.status.staged().next().is_none() && !self.amend) {
            self.notes.push((t!("repo.commit.nothing_staged").into(), true));
            return;
        }
        let amend = self.amend;
        if self.jobs.run(&self.repo, t!("repo.commit.busy").into(), t!("repo.commit.done").into(), true, move |r| {
            r.commit(&msg, amend).map_err(|e| e.to_string())
        }) {
            self.commit_msg.clear();
            self.amend = false;
        }
    }

    pub fn checkout(&mut self, name: String) {
        self.jobs.run(&self.repo, t!("sidebar.op.checkout").into(), name.clone(), true, move |r| {
            r.checkout(&name).map_err(|e| e.to_string())
        });
    }

    pub fn open_in_editor(&mut self, path: &Path) {
        self.show_editor = true;
        self.editor.open(path);
    }

    pub fn show(&mut self, ui: &mut Ui<'_>) {
        self.poll();
        self.handle_actions(ui);
        for (text, err) in self.notes.drain(..) {
            let toast = ui.toast(text);
            if err {
                toast.danger();
            }
        }
        ui.column().fill().children(|ui| {
            self.toolbar(ui);
            ui.separator();
            self.panes(ui);
        });
    }

    fn toolbar(&mut self, ui: &mut Ui<'_>) {
        let branch = match (&self.status.branch, &self.status.head_oid) {
            (Some(b), _) => b.clone(),
            (None, Some(h)) => format!("(detached {})", &h[..h.len().min(7)]),
            (None, None) => t!("repo.toolbar.no_commits").into(),
        };
        let busy = self.jobs.busy.clone();
        ui.row().w_fill().px(12).py(6).gap(8).items_center().children(|ui| {
            ui.icon(IconName::GitBranch).size(16);
            ui.text(&branch).font_bold();
            if self.status.ahead > 0 || self.status.behind > 0 {
                ui.text(format_args!("↑{} ↓{}", self.status.ahead, self.status.behind)).muted().text_sm();
            }
            if let Some(b) = &busy {
                ui.spinner().size(14);
                ui.text(b).muted().text_sm();
            }
            ui.spacer();
            let disabled = busy.is_some();
            ui.button("Fetch").icon(IconName::Download).small().ghost().disabled(disabled).tooltip(t!("repo.toolbar.fetch_tooltip")).action(Command::Fetch);
            ui.button("Pull").icon(IconName::ArrowDown).small().ghost().disabled(disabled).action(Command::Pull);
            ui.button("Push").icon(IconName::Upload).small().ghost().disabled(disabled).action(Command::Push);
            ui.button("").icon(IconName::Refresh).small().ghost().tooltip(t!("repo.toolbar.refresh")).action(Command::Refresh);
            let editor_tip = if self.show_editor { t!("repo.toolbar.hide_editor") } else { t!("repo.toolbar.show_editor") };
            let b = ui.button("").icon(IconName::PanelRight).small().tooltip(editor_tip);
            let b = if self.show_editor { b.outline() } else { b.ghost() };
            b.action(Command::ToggleEditor);
            let b = ui.button("").icon(IconName::Sparkle).small().tooltip(t!("repo.toolbar.agent_tooltip"));
            let b = if self.show_agent { b.outline() } else { b.ghost() };
            b.action(Command::ToggleAgent);
        });
    }

    /// Các cột đang hiện, chia bằng thanh kéo; cột cuối lấy phần còn lại.
    fn panes(&mut self, ui: &mut Ui<'_>) {
        #[derive(Clone, Copy, PartialEq)]
        enum Pane {
            Side,
            Center,
            Editor,
            Agent,
        }
        let mut panes = vec![Pane::Side];
        if self.show_center {
            panes.push(Pane::Center);
        }
        if self.show_editor {
            panes.push(Pane::Editor);
        }
        if self.show_agent {
            panes.push(Pane::Agent);
        }
        fn draw(tab: &mut RepoTab, ui: &mut Ui<'_>, pane: Pane) {
            ui.column().fill().overflow_hidden().children(|ui| match pane {
                Pane::Side => tab.sidebar(ui),
                Pane::Center => tab.center(ui),
                Pane::Editor => {
                    let tab_ptr: &mut RepoTab = tab;
                    tab_ptr.editor_pane(ui);
                }
                Pane::Agent => tab.chat.show(ui),
            });
        }
        /// Bề rộng tối thiểu của từng cột (panel AI cần chỗ cho thanh chọn model).
        fn min_w(p: Pane) -> f32 {
            match p {
                Pane::Side => 200.0,
                Pane::Center => 320.0,
                Pane::Editor => 280.0,
                Pane::Agent => 380.0,
            }
        }
        fn split(tab: &mut RepoTab, ui: &mut Ui<'_>, panes: &[Pane], avail: f32) {
            let Some((&first, rest)) = panes.split_first() else { return };
            if rest.is_empty() {
                draw(tab, ui, first);
                return;
            }
            // Chừa chỗ cho các cột sau (cửa sổ hẹp thì cột trước nhường).
            let max = (avail - rest.iter().map(|p| min_w(*p)).sum::<f32>()).max(min_w(first));
            let min = min_w(first).min(max);
            let mut w = match first {
                Pane::Side => tab.left_w,
                Pane::Center => tab.center_w,
                _ => tab.editor_w,
            }
            .clamp(min, max);
            let left = avail - w;
            let second = ui.resizable(&mut w).min(min).max(max).first(|ui| draw(tab, ui, first));
            second.second(|ui| split(tab, ui, rest, left));
            match first {
                Pane::Side => tab.left_w = w,
                Pane::Center => tab.center_w = w,
                _ => tab.editor_w = w,
            }
        }
        let avail = ui.window_size().0;
        split(self, ui, &panes, avail);
    }

    fn center(&mut self, ui: &mut Ui<'_>) {
        let mut h = self.history_h;
        let second = ui.resizable(&mut h).vertical().min(120).max(2000).first(|ui| {
            self.history_view(ui);
        });
        second.second(|ui| {
            self.detail_view(ui);
        });
        self.history_h = h;
    }
}
