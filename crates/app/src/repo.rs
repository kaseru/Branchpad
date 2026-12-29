//! Một tab repo, bố cục như bản GPUI (`repo_view/mod.rs:1434`): cột trái | giữa (thanh công cụ, banner, lịch sử,
//! chi tiết, thanh thông báo) | trình soạn | panel AI.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};

use branchpad_chat::{ChatApp, Request};
use branchpad_core::git::{
    EntryKind, GitRef, PullMode, Remote, Repo, RepoState, SequenceStep, StashEntry, Status, StatusIndex, WorkingSide,
};
use branchpad_core::{FileTree, Settings, WatchBatch, Watcher};
use cpui::{IconName, Ui, Waker};

use crate::detail::{Detail, Loaded};
use crate::editor::Editor;
use crate::history::History;
use crate::jobs::{Jobs, Loader};
use crate::search::Search;
use crate::style::{self, BAR_H, SM, XS};
use crate::{t, Command};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SideTab {
    Changes,
    Commits,
    Files,
    Search,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum MsgKind {
    Info,
    Error,
}

/// Hộp nhập một dòng (tên nhánh, tag, file…).
#[derive(Clone)]
pub enum Prompt {
    NewBranch { start: Option<String> },
    NewTag { rev: String },
    RenameBranch { old: String },
    TrackRemote { remote_branch: String },
    NewFile { dir: PathBuf },
    NewFolder { dir: PathBuf },
    RenameFile { path: PathBuf },
    Stash,
    /// "tên url" rồi fetch remote đó.
    AddRemote,
    /// "đường dẫn [tên nhánh mới]".
    AddWorktree,
    /// Lời nhắn mới cho commit thứ i của khung rebase tương tác.
    Reword(usize),
}

/// Hộp hỏi lại trước thao tác khó hoàn tác.
#[derive(Clone)]
pub enum Confirm {
    DeleteBranch(String),
    DeleteRemoteBranch(String),
    DeleteTag(String),
    DropStash(String),
    ResetHard(String),
    Trash(PathBuf),
    ForcePush(String),
    CheckoutCommit(String),
    /// Các file, số file mới chưa theo dõi trong đó.
    Discard(Vec<String>, usize),
    /// Bỏ một đoạn của diff file đang làm (file, đoạn).
    DiscardHunk(usize, usize),
    RemoveRemote(String),
    RemoveWorktree(PathBuf),
    /// Pull khi có thay đổi chưa commit: nút chính = Stash & Pull, nút phụ = Pull luôn.
    StashPull,
}

pub struct RepoTab {
    pub repo: Repo,
    name: String,
    pub status: Status,
    pub index: StatusIndex,
    pub state: RepoState,
    pub refs: Vec<GitRef>,
    /// Remote của repo (đọc cùng lúc với nhánh, không chạy `git remote` mỗi khung hình).
    pub remotes: Vec<Remote>,
    pub stashes: Vec<StashEntry>,
    pub worktrees: Vec<branchpad_core::git::Worktree>,
    pub tree: FileTree,
    pub history: History,
    pub detail: Detail,
    /// Đọc chi tiết commit / diff ở luồng nền.
    pub detail_loader: Loader<Loaded>,
    pub editor: Editor,
    pub search: Search,
    pub chat: ChatApp,
    pub side: SideTab,
    pub commit_msg: String,
    pub amend: bool,
    /// Ở tab Files / Search cột giữa (lịch sử + chi tiết) ẩn để nhường chỗ cho trình soạn; Cmd+Alt+H hiện lại.
    force_center: bool,
    show_editor: bool,
    show_agent: bool,
    left_w: f32,
    center_w: f32,
    editor_w: f32,
    /// Bề rộng panel AI (dùng chung mọi repo, `Settings::agent_panel_width`; Workspace lưu khi kéo đổi).
    pub agent_w: f32,
    pub history_h: f32,
    pub jobs: Jobs,
    _watcher: Option<Watcher>,
    fs: Receiver<WatchBatch>,
    /// Thanh thông báo dưới cột giữa (bản GPUI không dùng toast).
    pub message: Option<(String, MsgKind)>,
    pub prompt: Option<(Prompt, String, bool)>,
    pub confirm: Option<(Confirm, bool)>,
    /// Cmd+P: (chữ tìm, đã mở hộp).
    pub quick: Option<(String, bool)>,
    /// Danh sách file cho Cmd+P (nạp ở luồng nền).
    pub quick_files: crate::ops::QuickFiles,
    /// Dòng đang chọn trong Cmd+P (↑ / ↓).
    pub quick_sel: usize,
    /// Repo cần mở thành tab mới (worktree).
    pub open_requests: Vec<PathBuf>,
    /// File đang chọn ở tab Thay đổi (đường dẫn, phía: 0 unstaged / 1 staged / 2 untracked) và mốc chọn dải.
    pub change_sel: std::collections::BTreeSet<(String, u8)>,
    pub change_anchor: Option<(String, u8)>,
    /// AI vừa xong trong lúc tab không được xem: `Some(ok)` = chấm trên tab repo.
    pub unread: Option<bool>,
    /// Section đang thu gọn ở tab Git.
    pub collapsed: std::collections::BTreeSet<&'static str>,
    /// Thư mục nhánh / remote ở tab Git người dùng đã mở (`true`) hoặc đóng (`false`); chưa có thì theo mặc định.
    pub ref_open: std::collections::BTreeMap<String, bool>,
    /// File đang chọn ở cây file (⌘ / ⇧-click chọn nhiều để so sánh).
    pub files_sel: Vec<PathBuf>,
    /// Lần bấm chuột gần nhất trúng cây file: phím của cây (F2 đổi tên) chạy dù trình soạn vừa lấy focus khi mở file.
    pub tree_active: bool,
    /// Vùng cây file lần vẽ trước.
    pub tree_rect: cpui::Rect,
}

/// Phần nặng khi mở repo (các lệnh `git`, đọc thư mục gốc, nội dung HEAD của file đang mở), chạy được ở
/// luồng nền: mỗi repo mất vài trăm ms, mở lại 10+ repo lúc khởi động mà làm trên luồng giao diện thì cửa sổ treo
/// vài giây trước khi vẽ được gì.
pub struct Preload {
    repo: Repo,
    root: Option<Vec<branchpad_core::Entry>>,
    status: Result<Status, String>,
    state: RepoState,
    refs: Vec<GitRef>,
    remotes: Vec<Remote>,
    stashes: Vec<StashEntry>,
    worktrees: Vec<branchpad_core::git::Worktree>,
    history: History,
    /// File đang mở lúc tắt app (còn trên đĩa) và nội dung của nó trong HEAD.
    bases: Vec<(PathBuf, Option<String>)>,
}

/// Trạng thái đã lưu của từng repo (file đang mở…).
type Saved = std::collections::BTreeMap<PathBuf, branchpad_core::settings::RepoState>;

impl Preload {
    /// Mở một đường dẫn (bản GPUI `resolve_folder`): là repo (hoặc nằm trong repo) thì một tab; không thì quét các
    /// repo bên trong và mở từng cái; không có repo nào thì mở như thư mục thường. Trả về (repo, kết quả).
    /// Thư mục đã từng mở như thư mục thường (có trạng thái lưu) thì vẫn mở đúng nó, dù sau đó bên trong có thêm
    /// repo (vd. AI vừa clone về): không thì mở lại app là mất tab và chat của thư mục đó.
    pub fn load_folder(path: &Path, saved: &Saved) -> Vec<(PathBuf, Result<Self, String>)> {
        if let Ok(repo) = Repo::open(path) {
            return vec![(path.to_path_buf(), Ok(Self::from_repo(repo, saved)))];
        }
        let repos = if path.is_dir() && !saved.contains_key(path) { branchpad_core::repo_scan::find_git_repos(path) } else { Vec::new() };
        if repos.is_empty() {
            return vec![(path.to_path_buf(), Self::load(path, saved))];
        }
        repos.into_iter().map(|p| (p.clone(), Self::load(&p, saved))).collect()
    }

    pub fn load(path: &Path, saved: &Saved) -> Result<Self, String> {
        // Thư mục không có git vẫn mở được (chỉ Files / Search / trình soạn / AI).
        Repo::open_or_folder(path).map(|repo| Self::from_repo(repo, saved)).map_err(|e| e.to_string())
    }

    fn from_repo(repo: Repo, saved: &Saved) -> Self {
        let root = FileTree::read_dir_at(&repo, repo.workdir(), repo.workdir()).ok();
        let mut history = History::default();
        let git = repo.is_git();
        if git {
            history.load_now(&repo);
        }
        let bases = saved
            .get(repo.workdir())
            .map(|s| s.open_files.iter().filter(|f| f.is_file()).map(|f| (f.clone(), base_of(&repo, f))).collect())
            .unwrap_or_default();
        Self {
            status: if git { repo.status().map_err(|e| e.to_string()) } else { Ok(Status::default()) },
            state: repo.state(),
            refs: if git { repo.refs().unwrap_or_default() } else { Vec::new() },
            remotes: if git { repo.remotes().unwrap_or_default() } else { Vec::new() },
            stashes: if git { repo.stashes().unwrap_or_default() } else { Vec::new() },
            worktrees: if git { repo.worktrees().unwrap_or_default() } else { Vec::new() },
            root,
            history,
            bases,
            repo,
        }
    }
}

/// Nội dung file trong HEAD (để đánh dấu dòng đã đổi); file mới / không theo dõi thì `None`.
pub(crate) fn base_of(repo: &Repo, path: &Path) -> Option<String> {
    let rel = path.strip_prefix(repo.workdir()).ok()?.to_string_lossy().replace('\\', "/");
    let bytes = repo.show_file("HEAD", &rel).ok()?;
    String::from_utf8(bytes).ok()
}

impl RepoTab {
    /// Dựng tab từ phần đã đọc sẵn bằng [`Preload::load`] (thường ở luồng nền); ở đây chỉ còn việc nhẹ:
    /// theo dõi file, chat, trình soạn.
    pub fn from_preload(pre: Preload, settings: &Settings, waker: Waker) -> Self {
        let Preload { repo, root, status, state: repo_state, refs, remotes, stashes, worktrees, mut history, bases } = pre;
        history.set_waker(waker.clone());
        let mut detail_loader = Loader::default();
        detail_loader.set_waker(waker.clone());
        let (status, status_err) = match status {
            Ok(s) => (s, None),
            Err(e) => (Status::default(), Some(e)),
        };
        let name = repo.name();
        let (tx, fs) = mpsc::channel();
        let w = waker.clone();
        let watcher = Watcher::start(repo.workdir(), repo.git_dir(), move |batch| {
            let _ = tx.send(batch);
            w.wake();
        })
        .map_err(|e| eprintln!("branchpad: cannot watch file changes: {e}"))
        .ok();
        let mut tree = FileTree::empty(&repo);
        if let Some(entries) = root {
            tree.set_children(repo.workdir().to_path_buf(), entries);
        }
        let state = settings.repo_state.get(repo.workdir()).cloned().unwrap_or_default();
        let mut chat = ChatApp::with_settings(repo.workdir().to_path_buf(), settings.clone());
        chat.waker = Some(waker.clone());
        let mut collapsed = std::collections::BTreeSet::new();
        collapsed.insert("remotes");
        collapsed.insert("tags");
        // Như bản GPUI: OPEN EDITORS thu gọn sẵn.
        collapsed.insert("open_editors");
        let mut tab = Self {
            name,
            index: StatusIndex::new(&status),
            status,
            state: repo_state,
            refs,
            remotes,
            stashes,
            worktrees,
            tree,
            history,
            detail: Detail::None,
            detail_loader,
            editor: Editor::new(settings.auto_save, Some(waker.clone())),
            search: Search::default(),
            chat,
            side: match state.sidebar.as_str() {
                _ if !repo.is_git() => SideTab::Files,
                "files" => SideTab::Files,
                "git" => SideTab::Commits,
                "search" => SideTab::Search,
                _ => SideTab::Changes,
            },
            commit_msg: String::new(),
            amend: false,
            force_center: false,
            show_editor: !state.hide_editor,
            show_agent: state.show_agent,
            left_w: if state.left_w > 0.0 { state.left_w } else { 280.0 },
            center_w: if state.center_w > 0.0 { state.center_w } else { 560.0 },
            editor_w: if state.editor_w > 0.0 { state.editor_w } else { 560.0 },
            agent_w: settings.agent_panel_width,
            history_h: if state.history_h > 0.0 { state.history_h } else { 420.0 },
            jobs: Jobs::new(waker),
            _watcher: watcher,
            fs,
            message: None,
            prompt: None,
            confirm: None,
            quick: None,
            quick_files: Default::default(),
            quick_sel: 0,
            open_requests: Vec::new(),
            unread: None,
            change_sel: std::collections::BTreeSet::new(),
            change_anchor: None,
            files_sel: Vec::new(),
            tree_active: false,
            tree_rect: cpui::Rect::new(0.0, 0.0, 0.0, 0.0),
            collapsed,
            ref_open: std::collections::BTreeMap::new(),
            repo,
        };
        if let Some(e) = status_err {
            tab.note(e, true);
        }
        // Mở app ở tab Changes: không hiện trình soạn (như khi bấm sang tab này).
        if tab.side == SideTab::Changes {
            tab.show_editor = false;
        }
        let git = tab.repo.is_git();
        for (f, base) in bases {
            tab.editor.open(&f, true, move || crate::code::Base::from_head(base, git));
        }
        // Chọn lại file đang mở lúc tắt app.
        if let Some(i) = state.active_file.as_ref().and_then(|a| tab.editor.tabs.iter().position(|t| t.path == *a)) {
            tab.editor.active = i;
        }
        tab
    }

    /// `BRANCHPAD_DEMO`: chọn commit đầu và mở README, để chụp soát các khung khi không bấm được chuột.
    pub fn demo(&mut self) {
        if let Some(id) = self.history.commits.first().map(|c| c.id.clone()) {
            self.show_commit(id);
        }
        let file = std::env::var("BRANCHPAD_DEMO_FILE").unwrap_or_else(|_| "README.md".into());
        let f = self.repo.workdir().join(file);
        if f.is_file() {
            self.open_in_editor(&f);
        }
        match std::env::var("BRANCHPAD_DEMO").as_deref() {
            Ok("files") => self.side = SideTab::Files,
            Ok("git") => self.side = SideTab::Commits,
            Ok("confirm") => self.confirm = Some((Confirm::DeleteBranch("feature/login".into()), false)),
            Ok("quick") => self.quick = Some(("rs".into(), false)),
            Ok("changes") => {
                self.side = SideTab::Changes;
                if let Some(e) = self.status.entries.first() {
                    self.detail = Detail::working(&self.repo, e.path.clone(), branchpad_core::git::WorkingSide::Unstaged);
                }
            }
            Ok("search") => {
                self.side = SideTab::Search;
                self.search.query = "RepoTab".into();
                self.search.request();
            }
            _ => {}
        }
    }

    /// Cột giữa (lịch sử + chi tiết) ẩn ở tab Files / Search để trình soạn có chỗ, trừ khi bật lại (Cmd+Alt+H).
    pub fn center_visible(&self) -> bool {
        // Thư mục không có git: không có lịch sử / chi tiết commit, cột giữa luôn ẩn.
        self.repo.is_git() && !matches!(self.side, SideTab::Files | SideTab::Search) || self.force_center
    }

    /// Trình soạn hiện khi bật, hoặc luôn hiện khi cột giữa đang ẩn.
    pub fn editor_visible(&self) -> bool {
        self.show_editor || !self.center_visible()
    }

    pub fn toggle_center(&mut self) {
        self.force_center = !self.force_center;
        if matches!(self.side, SideTab::Files | SideTab::Search) && !self.force_center {
            self.show_editor = true;
        }
    }

    /// Đổi mục cột trái. Sang Changes thì luôn ẩn trình soạn để diff có chỗ (bấm đúp file / Show editor vẫn mở
    /// lại được); sang All Commits mà trình soạn chưa mở file nào thì ẩn nó cho gọn.
    pub fn switch_side(&mut self, tab: SideTab) {
        if !self.repo.is_git() && matches!(tab, SideTab::Changes | SideTab::Commits) {
            return;
        }
        self.side = tab;
        if tab == SideTab::Changes || tab == SideTab::Commits && self.editor.tabs.is_empty() {
            self.show_editor = false;
        }
    }

    pub fn force_center(&self) -> bool {
        self.force_center
    }

    pub fn workdir(&self) -> &Path {
        self.repo.workdir()
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn note(&mut self, text: impl Into<String>, err: bool) {
        self.message = Some((text.into(), if err { MsgKind::Error } else { MsgKind::Info }));
    }

    /// Đọc lại trạng thái, nhánh, stash, worktree.
    pub fn refresh(&mut self) {
        if !self.repo.is_git() {
            return;
        }
        self.refresh_status();
        self.state = self.repo.state();
        self.refs = self.repo.refs().unwrap_or_default();
        self.remotes = self.repo.remotes().unwrap_or_default();
        self.stashes = self.repo.stashes().unwrap_or_default();
        self.worktrees = self.repo.worktrees().unwrap_or_default();
    }

    /// Chỉ đọc lại trạng thái file (`git status`): file trong thư mục làm việc đổi (AI đang ghi file) không đổi
    /// được nhánh, remote, stash hay worktree, khỏi chạy thêm năm lệnh git trên luồng giao diện mỗi đợt.
    fn refresh_status(&mut self) {
        if !self.repo.is_git() {
            return;
        }
        match self.repo.status() {
            Ok(s) => {
                self.index = StatusIndex::new(&s);
                self.status = s;
            }
            Err(e) => self.note(e.to_string(), true),
        }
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
            let (head, refs, stashes) = (self.status.head_oid.clone(), self.refs.clone(), self.stashes.clone());
            if git {
                self.refresh();
            } else {
                self.refresh_status();
            }
            self.tree.refresh_paths(&self.repo, paths.iter());
            for name in self.editor.reload_changed(&paths) {
                // AI đang chạy sửa file mà trình soạn còn sửa chưa lưu: báo trong khung chat như bản GPUI.
                self.chat.warn_if_running(crate::t!("agent.warning.unsaved", file = &name));
            }
            // `.git` đổi chỉ vì index (stage, `git add` của AI…): lịch sử và bản HEAD của file đang mở vẫn thế, khỏi
            // đọc lại cả trang lịch sử và nội dung HEAD của mọi tab.
            let head_moved = self.status.head_oid != head;
            if git && (head_moved || self.refs != refs || self.stashes != stashes) {
                self.history.reload(&self.repo);
            }
            if git && head_moved {
                self.refresh_editor_bases();
            }
            self.detail.refresh_working(&self.repo);
            self.quick_files.invalidate();
        }
        self.history.poll(&self.repo);
        self.poll_detail();
        for d in self.jobs.finished() {
            match d.result {
                Ok(()) => {
                    if d.ok_text == t!("repo.commit.done") {
                        self.commit_msg.clear();
                        self.amend = false;
                    }
                    self.note(d.ok_text, false)
                }
                Err(e) => self.note(e, true),
            }
            self.refresh();
            self.tree.refresh_all(&self.repo);
            if d.history_changed {
                self.history.reload(&self.repo);
            }
            self.detail.refresh_working(&self.repo);
        }
        self.chat.poll();
        // AI xong một lượt: chấm trên tab repo (xanh xong / đỏ lỗi); xong không lỗi thì thêm thanh thông báo
        // (số file đã sửa, câu tổng kết) như bản GPUI.
        for done in self.chat.take_finished() {
            if done.ok {
                let text = match done.files {
                    0 => t!("agent.done.no_files", msg = &done.summary),
                    n => t!("agent.done.files", n = n, msg = &done.summary),
                };
                self.note(text, false);
            }
            self.unread = Some(done.ok);
        }
    }

    fn handle_actions(&mut self, ui: &mut Ui<'_>) {
        if ui.action(Command::Refresh) {
            self.refresh();
            self.tree.refresh_all(&self.repo);
            if self.repo.is_git() {
                self.history.reload(&self.repo);
            }
        }
        if ui.action(Command::Fetch) {
            self.fetch();
        }
        if ui.action(Command::Pull) {
            self.pull();
        }
        if ui.action(Command::Push) {
            self.push(false);
        }
        if ui.action(Command::StageAll) {
            self.stage_all();
        }
        if ui.action(Command::UnstageAll) {
            self.unstage_all();
        }
        if ui.action(Command::DiscardSelected) && self.repo.is_git() {
            self.discard_selected();
        }
        if ui.action(Command::ToggleEditor) {
            if self.center_visible() {
                self.show_editor = !self.show_editor;
            } else {
                // Chỉ còn trình soạn trên màn: không ẩn nó, hiện lại cột giữa.
                self.force_center = true;
            }
        }
        if ui.action(Command::ToggleCenter) {
            self.toggle_center();
        }
        if ui.action(Command::ToggleAgent) {
            self.show_agent = !self.show_agent;
            if self.show_agent {
                self.chat.opened();
            }
        }
        if ui.action(Command::FilesTab) {
            self.switch_side(SideTab::Files);
        }
        if ui.action(Command::ChangesTab) {
            self.switch_side(SideTab::Changes);
        }
        if ui.action(Command::GitTab) {
            self.switch_side(SideTab::Commits);
        }
        if ui.action(Command::FindInFiles) {
            self.switch_side(SideTab::Search);
            self.search.focus = true;
        }
        if ui.action(Command::QuickOpen) {
            self.quick = Some((String::new(), false));
        }
        if ui.action(Command::NewBranch) {
            self.prompt = Some((Prompt::NewBranch { start: None }, String::new(), false));
        }
        if ui.action(Command::Stash) {
            self.prompt = Some((Prompt::Stash, String::new(), false));
        }
        if ui.action(Command::Commit) {
            self.commit();
        }
        if ui.action(Command::SaveAll) {
            if let Err(e) = self.editor.save_all() {
                self.note(e, true);
            }
        }
        if ui.action(Command::NextTab) {
            self.editor.cycle(1);
        }
        if ui.action(Command::PrevTab) {
            self.editor.cycle(-1);
        }
        if ui.action(Command::Save) {
            if let Err(e) = self.editor.save_active() {
                self.note(e, true);
            }
        }
        if ui.action(Command::CloseTab) {
            self.editor.close_active();
        }
        self.editor_actions(ui);
        if ui.action(Command::NewFile) {
            // Như bản GPUI: mở tab "Untitled-N" trống, tên chỉ hỏi khi lưu.
            self.editor.new_untitled(self.repo.workdir());
            self.show_editor = true;
        }
    }

    // ---- Thao tác git (chạy nền) ----

    /// Chạy một lệnh git ở nền; xong thì tải lại trạng thái + lịch sử. Đang có việc thì bỏ qua: thanh thông báo
    /// đang hiện việc đó và các nút khoá trong lúc chờ.
    pub fn git(&mut self, busy: String, done: String, f: impl FnOnce(&Repo) -> branchpad_core::git::Result<()> + Send + 'static) {
        self.jobs.run(&self.repo, busy, done, true, move |r| f(r).map_err(|e| e.to_string()));
    }

    pub fn fetch(&mut self) {
        self.git(t!("repo.fetch.busy").into(), t!("repo.fetch.done").into(), |r| r.fetch_all());
    }

    fn pull(&mut self) {
        if self.status.upstream.is_none() {
            self.note(t!("repo.pull.no_upstream"), true);
            return;
        }
        // Có thay đổi chưa commit (trừ file mới): hỏi "Stash & Pull" như bản GPUI.
        let dirty = self.status.entries.iter().any(|e| e.is_staged() || e.is_unstaged());
        if dirty {
            self.confirm = Some((Confirm::StashPull, false));
        } else {
            self.pull_now(false);
        }
    }

    /// Pull; `stash`: cất thay đổi trước rồi áp lại sau khi pull.
    pub fn pull_now(&mut self, stash: bool) {
        self.git(t!("repo.pull.busy").into(), t!("repo.pull.done").into(), move |r| {
            if stash {
                r.stash_push("Branchpad: Stash & Pull")?;
                r.pull(PullMode::Merge, false)?;
                r.stash_pop("stash@{0}")
            } else {
                r.pull(PullMode::Merge, false)
            }
        });
    }

    /// Remote mặc định: remote của upstream nhánh hiện tại, rồi `origin`, rồi remote đầu tiên.
    pub fn default_remote(&self) -> Option<String> {
        let remotes = &self.remotes;
        self.status
            .upstream
            .as_deref()
            .and_then(|u| u.split_once('/'))
            .map(|(r, _)| r.to_string())
            .filter(|r| remotes.iter().any(|x| x.name == *r))
            .or_else(|| remotes.iter().find(|r| r.name == "origin").map(|r| r.name.clone()))
            .or_else(|| remotes.first().map(|r| r.name.clone()))
    }

    pub fn push(&mut self, force: bool) {
        let Some(branch) = self.status.branch.clone() else {
            self.note(t!("repo.push.detached"), true);
            return;
        };
        // Nhánh chưa có upstream: đẩy lên remote mặc định (origin trước), như bản GPUI `mod.rs:916`.
        let (remote, remote_branch, set_upstream) = match self.status.upstream.as_deref().and_then(|u| u.split_once('/')) {
            Some((r, b)) => (r.to_string(), b.to_string(), false),
            None => match self.default_remote() {
                Some(r) => (r, branch.clone(), true),
                None => {
                    self.note(t!("repo.push.no_remote"), true);
                    return;
                }
            },
        };
        let done = t!("repo.push.done", branch = &branch, remote = &remote, remote_branch = &remote_branch);
        self.git(t!("repo.push.busy").into(), done, move |r| r.push(&remote, &branch, &remote_branch, set_upstream, force));
    }

    pub fn push_branch(&mut self, branch: String, force: bool) {
        let upstream = self.refs.iter().find(|r| r.name == branch).and_then(|r| r.upstream.clone());
        let default = self.default_remote();
        let (remote, rb, set) = match upstream.as_deref().and_then(|u| u.split_once('/')) {
            Some((r, b)) => (r.to_string(), b.to_string(), false),
            None => match default {
                Some(r) => (r, branch.clone(), true),
                None => {
                    self.note(t!("repo.push.no_remote"), true);
                    return;
                }
            },
        };
        let done = t!("repo.push.done", branch = &branch, remote = &remote, remote_branch = &rb);
        self.git(t!("repo.push.busy").into(), done, move |r| r.push(&remote, &branch, &rb, set, force));
    }

    pub fn stage_all(&mut self) {
        let paths: Vec<String> =
            self.status.entries.iter().filter(|e| e.is_unstaged() || e.kind == EntryKind::Untracked).map(|e| e.path.clone()).collect();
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
            self.note(e.to_string(), true);
        }
        self.after_index_change();
    }

    pub fn unstage(&mut self, paths: Vec<String>) {
        if paths.is_empty() {
            return;
        }
        let refs: Vec<&str> = paths.iter().map(String::as_str).collect();
        if let Err(e) = self.repo.unstage(&refs, self.status.head_oid.is_some()) {
            self.note(e.to_string(), true);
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
            self.note(t!("repo.commit.nothing_staged"), true);
            return;
        }
        let amend = self.amend;
        // Lời nhắn chỉ xoá khi commit xong (hook / lỗi thì giữ để sửa lại), xem `poll`.
        self.git(t!("repo.commit.busy").into(), t!("repo.commit.done").into(), move |r| r.commit(&msg, amend));
    }

    pub fn checkout(&mut self, name: String) {
        let done = t!("commands.done.checkout", name = &name);
        self.git(t!("commands.busy.checkout").into(), done, move |r| r.checkout(&name));
    }

    /// "View diff" trên thẻ file của panel AI: diff thư mục làm việc của file ở khung chi tiết, chọn file ở tab
    /// Thay đổi (bản GPUI `show_file_changes`).
    fn show_file_changes(&mut self, rel: &str) {
        let rel = Path::new(rel).strip_prefix(self.repo.workdir()).map_or(rel.to_string(), |p| p.to_string_lossy().into_owned());
        let side = match self.status.entries.iter().find(|e| e.path == rel) {
            Some(e) if e.kind == EntryKind::Untracked => WorkingSide::Untracked,
            Some(e) if e.is_staged() && !e.is_unstaged() => WorkingSide::Staged,
            _ => WorkingSide::Unstaged,
        };
        if !self.center_visible() {
            self.switch_side(SideTab::Changes);
        }
        let key = (rel.clone(), side as u8);
        self.change_sel = [key.clone()].into();
        self.change_anchor = Some(key);
        self.detail = Detail::working(&self.repo, rel, side);
    }

    pub fn open_in_editor(&mut self, path: &Path) {
        self.open_file(path, true);
    }

    /// Hiện cột trình soạn (mở file, bấm OPEN EDITORS…).
    pub fn reveal_editor(&mut self) {
        self.show_editor = true;
    }

    pub fn reveal(&mut self, path: &Path) {
        if let Err(e) = branchpad_core::file_tree::reveal_in_finder(path) {
            self.note(e.to_string(), true);
        }
    }

    // ---- Vẽ ----

    pub fn show(&mut self, ui: &mut Ui<'_>) {
        self.poll();
        self.handle_actions(ui);
        self.panes(ui);
        self.dialogs(ui);
        self.quick_open(ui);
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
        if self.center_visible() {
            panes.push(Pane::Center);
        }
        if self.editor_visible() {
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
                    tab.editor_pane_with_drop(ui);
                    // Thanh thông báo nằm ở cột giữa; cột đó ẩn (tab Files, Search) thì hiện ở đây, không thì mất lỗi.
                    if !tab.center_visible() {
                        tab.message_bar(ui);
                    }
                }
                Pane::Agent => {
                    let p = style::pal(ui);
                    tab.chat.chrome = Some(branchpad_chat::view::Chrome {
                        bg: p.bg,
                        card: p.card,
                        border: p.border,
                        fg: p.fg,
                        muted: p.muted,
                        primary: p.primary,
                        on_primary: p.on_primary,
                        hover: p.hover,
                        tab_bar: p.tab_bar,
                        tab_active: p.tab_active,
                        success: p.success,
                        danger: p.danger,
                        warning: p.warning,
                    });
                    tab.chat.show(ui);
                    for req in std::mem::take(&mut tab.chat.requests) {
                        match req {
                            // Ảnh đã gửi, link tới file: mở trong trình soạn.
                            Request::OpenFile(path) => tab.open_in_editor(&path),
                            Request::ShowDiff(rel) => tab.show_file_changes(&rel),
                            Request::OpenRepo(dir) => tab.open_requests.push(dir),
                            Request::OpenSettings => ui.trigger(Command::OpenSettings),
                        }
                    }
                    if std::mem::take(&mut tab.chat.close_requested) {
                        tab.show_agent = false;
                    }
                }
            });
        }
        fn min_w(p: Pane) -> f32 {
            match p {
                Pane::Side => 180.0,
                Pane::Center => 320.0,
                Pane::Editor => 280.0,
                Pane::Agent => 360.0,
            }
        }
        fn split(tab: &mut RepoTab, ui: &mut Ui<'_>, panes: &[Pane], avail: f32) {
            let Some((&first, rest)) = panes.split_first() else { return };
            if rest.is_empty() {
                draw(tab, ui, first);
                return;
            }
            let max = (avail - rest.iter().map(|p| min_w(*p)).sum::<f32>()).max(min_w(first));
            let min = min_w(first).min(max);
            // Cột ngay trước panel AI lấy phần còn lại sau bề rộng đã nhớ của panel AI.
            let before_agent = rest == [Pane::Agent];
            let shown = match first {
                _ if before_agent => avail - tab.agent_w,
                Pane::Side => tab.left_w,
                Pane::Center => tab.center_w,
                _ => tab.editor_w,
            }
            .clamp(min, max);
            let mut w = shown;
            let left = avail - w;
            let second = ui.resizable(&mut w).min(min).max(max).first(|ui| draw(tab, ui, first));
            second.second(|ui| split(tab, ui, rest, left));
            // Chỉ ghi lại khi người dùng kéo: cửa sổ còn nhỏ lúc mới mở (chưa phóng to) thì bề rộng bị kẹp
            // tạm thời, ghi đè luôn thì bề rộng đã lưu mất sau mỗi lần mở lại app.
            if (w - shown).abs() < 0.5 {
                return;
            }
            match first {
                _ if before_agent => tab.agent_w = avail - w,
                Pane::Side => tab.left_w = w,
                Pane::Center => tab.center_w = w,
                _ => tab.editor_w = w,
            }
        }
        let avail = ui.window_size().0;
        split(self, ui, &panes, avail);
    }

    fn center(&mut self, ui: &mut Ui<'_>) {
        self.toolbar(ui);
        self.banner(ui);
        ui.column().w_fill().h_fill().children(|ui| {
            let mut h = self.history_h;
            let second = ui.resizable(&mut h).vertical().min(120).max(2000).first(|ui| self.history_view(ui));
            second.second(|ui| self.detail_view(ui));
            self.history_h = h;
        });
        self.message_bar(ui);
    }

    /// Thanh công cụ cột giữa (bản GPUI `repo_view/mod.rs:1129`): nhánh dạng viên bên trái, nút ghost bên phải.
    fn toolbar(&mut self, ui: &mut Ui<'_>) {
        let (ai_busy, ai_wait) = (self.ai_running(), self.ai_waiting());
        let p = style::pal(ui);
        let branch = match (&self.status.branch, &self.status.head_oid) {
            (Some(b), _) => b.clone(),
            (None, Some(h)) => format!("(detached {})", &h[..h.len().min(7)]),
            (None, None) => t!("repo.toolbar.no_commits").into(),
        };
        let (ahead, behind) = (self.status.ahead, self.status.behind);
        let busy = self.jobs.busy.is_some();
        // Vòng xoay trên nút của việc đang chạy (bản GPUI `mod.rs:1200`).
        let running = |k: &str| self.jobs.busy.as_deref() == Some(k);
        let (fetching, pulling, pushing) = (running(t!("repo.fetch.busy")), running(t!("repo.pull.busy")), running(t!("repo.push.busy")));
        let mut patch = false;
        ui.row().w_fill().h(BAR_H).px(12).gap(4).items_center().bg(p.card.alpha(0.4)).children(|ui| {
            ui.row().px(8).py(2).gap(6).items_center().rounded_md().bg(p.bg).border(1, p.border).children(|ui| {
                ui.icon(IconName::GitBranch).size(12).text_color(p.primary);
                ui.text(&branch).text_size(XS).font_weight(cpui::FontWeight::MEDIUM);
                if ahead > 0 || behind > 0 {
                    ui.row().px(4).py(1).rounded_sm().bg(p.primary.alpha(0.18)).children(|ui| {
                        ui.text(format_args!("↑{ahead} ↓{behind}")).text_size(XS).font_bold().text_color(p.primary);
                    });
                }
            });
            ui.spacer();
            ui.button("").icon(IconName::Search).small().ghost().tooltip(t!("repo.toolbar.quick_open_tooltip", keys = crate::i18n::keys("mod-p"))).action(Command::QuickOpen);
            ui.button(t!("repo.toolbar.find")).icon(IconName::Search).small().ghost().tooltip(crate::i18n::keys("mod-shift-f")).action(Command::FindInFiles);
            ui.button("Fetch").icon(IconName::Download).small().ghost().disabled(busy).loading(fetching).tooltip(t!("repo.toolbar.fetch_tooltip")).action(Command::Fetch);
            let pull = if behind > 0 { format!("Pull ↓{behind}") } else { "Pull".into() };
            ui.button(pull).icon(IconName::ArrowDown).small().ghost().disabled(busy).loading(pulling).action(Command::Pull);
            let push = if ahead > 0 { format!("Push ↑{ahead}") } else { "Push".into() };
            ui.button(push).icon(IconName::Upload).small().ghost().disabled(busy).loading(pushing).action(Command::Push);
            ui.button("Stash").icon(IconName::Archive).small().ghost().disabled(busy).tooltip(t!("repo.toolbar.stash_tooltip")).action(Command::Stash);
            patch = ui.button("Patch…").icon(IconName::FileGit).small().ghost().disabled(busy).tooltip(t!("commands.patch.apply_prompt")).clicked();
            ui.button("").icon(IconName::Refresh).small().ghost().tooltip(t!("repo.toolbar.refresh")).action(Command::Refresh);
            if !self.editor_visible() {
                // AI đang chạy: vòng xoay động cạnh nút (bản GPUI hiện vòng xoay trên thanh tab trình soạn).
                if ai_busy {
                    ui.spinner().size(14);
                }
                let b = ui.button(if ai_wait { "AI ●" } else { "AI" }).icon(IconName::Sparkle).small().tooltip(if ai_wait { t!("agent.permission.waiting").to_string() } else { t!("repo.toolbar.agent_tooltip", keys = crate::i18n::keys("mod-4")) });
                let b = if self.show_agent { b.outline() } else { b.ghost() };
                b.action(Command::ToggleAgent);
            }
            let tip = if self.editor_visible() { t!("repo.toolbar.hide_editor") } else { t!("repo.toolbar.show_editor") };
            ui.button("").icon(IconName::PanelRight).small().ghost().tooltip(tip).action(Command::ToggleEditor);
        });
        ui.separator();
        self.apply_patch_dialog(ui, patch);
    }

    /// Banner khi đang merge / rebase / cherry-pick / revert.
    fn banner(&mut self, ui: &mut Ui<'_>) {
        if self.state == RepoState::Clean {
            return;
        }
        let p = style::pal(ui);
        let label = crate::i18n::repo_state_label(self.state);
        let conflicts = self.status.conflicted().count();
        let text = if conflicts > 0 {
            t!("repo.banner.conflicts", state = label, n = conflicts)
        } else {
            t!("repo.banner.resolved", state = label)
        };
        let mut step = None;
        let busy = self.jobs.busy.is_some();
        ui.row().w_fill().px(12).py(4).gap(8).items_center().bg(p.warning.alpha(0.15)).children(|ui| {
            ui.text(&text).text_size(SM).w_fill();
            if ui.button(t!("repo.banner.continue")).small().primary().disabled(conflicts > 0 || busy).clicked() {
                step = Some(SequenceStep::Continue);
            }
            if self.state.can_skip() && ui.button(t!("repo.banner.skip")).small().ghost().disabled(busy).clicked() {
                step = Some(SequenceStep::Skip);
            }
            if ui.button(t!("common.cancel")).small().danger().disabled(busy).clicked() {
                step = Some(SequenceStep::Abort);
            }
        });
        ui.separator();
        if let Some(s) = step {
            let busy = match s {
                SequenceStep::Continue => t!("repo.sequence.continuing"),
                SequenceStep::Skip => t!("repo.sequence.skipping"),
                SequenceStep::Abort => t!("repo.sequence.aborting"),
            };
            self.git(busy.into(), label.into(), move |r| r.sequence(s));
        }
    }

    /// Thanh thông báo dưới cột giữa (dưới trình soạn khi cột giữa ẩn): đang chạy / lỗi / xong.
    fn message_bar(&mut self, ui: &mut Ui<'_>) {
        let p = style::pal(ui);
        let (text, icon, color, closable) = if let Some(b) = &self.jobs.busy {
            (b.clone(), IconName::Refresh, p.muted, false)
        } else if let Some((m, k)) = &self.message {
            match k {
                MsgKind::Error => (m.clone(), IconName::Warning, p.danger, true),
                MsgKind::Info => (m.clone(), IconName::Check, p.success, true),
            }
        } else {
            return;
        };
        let mut close = false;
        ui.scroll().w_fill().max_h(120).px(12).py(8).bg(color.alpha(0.12)).children(|ui| {
            ui.row().w_fill().gap(8).items_start().children(|ui| {
                if self.jobs.busy.is_some() {
                    ui.spinner().size(16);
                } else {
                    ui.icon(icon).size(16).text_color(color);
                }
                ui.text(&text).text_size(SM).selectable().w_fill();
                if closable && ui.button(t!("common.close")).small().ghost().clicked() {
                    close = true;
                }
            });
        });
        if close {
            self.message = None;
        }
    }
}

impl RepoTab {
    /// Trạng thái để mở lại đúng như lúc tắt app (bản GPUI `SavedState`).
    pub fn saved_state(&self) -> branchpad_core::settings::RepoState {
        let (agent_sessions, agent_active) = self.chat.open_session_ids();
        branchpad_core::settings::RepoState {
            // Tab "Untitled" chưa có trên đĩa, tab bản ở commit / so sánh: không mở lại.
            open_files: self.editor.tabs.iter().filter(|t| t.restorable()).map(|t| t.path.clone()).collect(),
            active_file: self.editor.tabs.get(self.editor.active).filter(|t| t.restorable()).map(|t| t.path.clone()),
            show_agent: self.show_agent,
            hide_editor: !self.show_editor,
            sidebar: match self.side {
                SideTab::Files => "files",
                SideTab::Search => "search",
                SideTab::Changes => "changes",
                SideTab::Commits => "git",
            }
            .into(),
            agent_sessions,
            agent_active,
            left_w: self.left_w,
            center_w: self.center_w,
            editor_w: self.editor_w,
            history_h: self.history_h,
            agent_input_rows: self.chat.input_rows,
        }
    }

    pub fn show_agent_flag(&self) -> bool {
        self.show_agent
    }

    pub fn ai_running(&self) -> bool {
        self.chat.is_running()
    }

    pub fn ai_waiting(&self) -> bool {
        self.chat.waiting_permission()
    }
}
