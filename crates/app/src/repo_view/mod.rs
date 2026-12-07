//! Một tab repo: cột trái (file, thay đổi, nhánh...), giữa (đồ thị + chi tiết),
//! phải (trình soạn).

mod agent;
mod commands;
mod detail;
mod history;
mod keys;
mod overlay;
mod search;
mod sidebar;

use std::collections::BTreeSet;
use std::rc::Rc;
use std::path::PathBuf;

use branchpad_core::{
    git::{
        self, BlameLine, ChangedFile, Commit, CommitDetail, ConflictPart, FileDiff, GitRef,
        GraphBuilder, GraphRow, LogFilter, LogQuery, Remote, Repo, RepoState, Resolution,
        SequenceStep, StashEntry, Status, TodoItem, WorkingSide, Worktree,
    },
    FileTree, WatchBatch, Watcher,
};
use futures::StreamExt;
use gpui::{
    div, prelude::*, px, AnyView, App, ListAlignment, ListState, Context, Entity, EventEmitter, FocusHandle, Focusable,
    SharedString, StyleRefinement, Subscription, UniformListScrollHandle, WeakEntity, Window,
};
use gpui_component::{
    button::{Button, ButtonVariants},
    h_flex,
    input::{InputEvent, InputState},
    resizable::{h_resizable, resizable_panel, v_resizable},
    v_flex, ActiveTheme, Disableable, Icon, IconName, PixelsExt, Sizable,
};

use crate::icons::BpIcon;
use crate::actions::{Cancel, CommitChanges, Fetch, FindInFiles, Pull, Push, QuickOpen, Refresh, NewFile, ToggleAgent, ToggleCenter, ToggleEditor};
use crate::editor::{EditorEvent, EditorPane};
use branchpad_core::settings::RepoState as SavedState;
pub(crate) use agent::{agent_color, agent_icon};
pub use agent::AgentConfig;
pub use overlay::Overlay;

/// Bề rộng mặc định cột trái (px).
const SIDEBAR_WIDTH: f32 = 280.;

/// Khoảng bề rộng kéo được của panel AI (px).
const AGENT_MIN_WIDTH: f32 = 260.;
const AGENT_MAX_WIDTH: f32 = 900.;

/// Số commit mỗi lần tải thêm.
const HISTORY_PAGE: usize = 1000;

pub enum RepoViewEvent {
    /// Mở một thư mục (worktree) thành tab mới.
    OpenRepository(PathBuf),
    /// Người dùng kéo đổi bề rộng panel AI (px): Workspace lưu vào cài đặt.
    AgentWidthChanged(f32),
    /// AI vừa trả lời xong một lượt (`ok` = xong không lỗi): Workspace chấm dấu báo
    /// lên tab repo nếu đó không phải tab đang mở.
    AgentFinished { ok: bool },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SidebarTab {
    Files,
    Search,
    Changes,
    Git,
}

pub struct CommitView {
    pub id: String,
    pub detail: Option<CommitDetail>,
    pub files: Vec<ChangedFile>,
    pub selected: Option<usize>,
    pub diff: Vec<FileDiff>,
}

pub struct ConflictView {
    pub path: String,
    pub parts: Vec<ConflictPart>,
    pub choices: Vec<Option<Resolution>>,
}

pub struct RebaseView {
    pub base: Option<String>,
    pub items: Vec<TodoItem>,
}

/// Nội dung phần dưới của cột giữa.
pub enum Detail {
    Empty,
    Commit(CommitView),
    Working {
        path: String,
        side: WorkingSide,
        diff: Vec<FileDiff>,
    },
    Stash {
        name: String,
        files: Vec<ChangedFile>,
        selected: Option<usize>,
        diff: Vec<FileDiff>,
    },
    Conflict(ConflictView),
    Blame {
        path: String,
        lines: Vec<BlameLine>,
    },
    FileHistory {
        path: String,
        commits: Vec<Commit>,
    },
    Rebase(RebaseView),
}

struct RefsSnapshot {
    refs: Vec<GitRef>,
    remotes: Vec<Remote>,
    stashes: Vec<StashEntry>,
    worktrees: Vec<Worktree>,
}

/// Danh sách file của tab Thay đổi, tách sẵn theo nhóm khi trạng thái đổi.
#[derive(Default)]
struct ChangeLists {
    conflicted: Vec<git::StatusEntry>,
    staged: Vec<git::StatusEntry>,
    unstaged: Vec<git::StatusEntry>,
    untracked: Vec<git::StatusEntry>,
    /// Đường dẫn cho nút "Stage all" / "Unstage all" (dựng một lần khi trạng thái đổi; handler chỉ clone Rc).
    staged_paths: Rc<[String]>,
    unstaged_paths: Rc<[String]>,
}

impl ChangeLists {
    fn new(status: &Status) -> Self {
        let staged: Vec<_> = status.staged().cloned().collect();
        let unstaged: Vec<_> = status.unstaged().cloned().collect();
        let untracked: Vec<_> = status.untracked().cloned().collect();
        let staged_paths = staged.iter().map(|e| e.path.clone()).collect();
        let unstaged_paths = unstaged.iter().chain(untracked.iter()).map(|e| e.path.clone()).collect();
        Self {
            conflicted: status.conflicted().cloned().collect(),
            staged,
            unstaged,
            untracked,
            staged_paths,
            unstaged_paths,
        }
    }
}

struct Snapshot {
    status: Status,
    state: RepoState,
    refs: Option<RefsSnapshot>,
}

pub struct RepoView {
    pub(crate) repo: Repo,
    focus: FocusHandle,
    sidebar: SidebarTab,

    status: Status,
    /// Tra cứu theo đường dẫn + các danh sách của tab Thay đổi, dựng lại khi trạng thái đổi (không mỗi lần vẽ).
    status_idx: git::StatusIndex,
    changes: Rc<ChangeLists>,
    /// Các dòng của tab Git (dựng lại khi nhánh / remote / tag / stash / worktree / mở-đóng nhóm đổi).
    git_rows: Option<Rc<Vec<sidebar::GitRow>>>,
    git_list: ListState,
    state: RepoState,
    refs: Vec<GitRef>,
    refs_sig: Vec<(String, String)>,
    remotes: Vec<Remote>,
    stashes: Vec<StashEntry>,
    worktrees: Vec<Worktree>,
    tree: Option<FileTree>,
    /// Thư mục cây file đang chờ đọc lại / đang đọc ở luồng nền, và thư mục sẽ mở khi đọc xong.
    tree_pending: BTreeSet<PathBuf>,
    tree_expand: BTreeSet<PathBuf>,
    tree_loading: bool,
    selected_path: Option<PathBuf>,
    /// Các file chọn nhiều bằng Cmd/Ctrl+click (để so sánh).
    multi_selected: Vec<PathBuf>,
    /// Mục Open Editors ở tab Files đang mở rộng (mặc định thu gọn).
    open_editors_expanded: bool,
    refreshing: bool,
    pending_refresh: Option<bool>,

    commits: Vec<Commit>,
    graph: GraphBuilder,
    rows: Vec<GraphRow>,
    history_end: bool,
    history_loading: bool,
    history_gen: u64,
    filter: LogFilter,
    search_input: Entity<InputState>,
    selected_commit: Option<String>,
    commit_scroll: UniformListScrollHandle,
    tree_scroll: UniformListScrollHandle,
    /// Nhóm/thư mục trong cột Git được mở hoặc đóng rõ ràng bởi người dùng.
    ref_open: std::collections::HashSet<String>,
    ref_closed: std::collections::HashSet<String>,
    /// Multi-selection in the Changes tab: selected paths, which pane (staged?) and the last clicked file.
    change_sel: BTreeSet<String>,
    change_sel_staged: bool,
    change_cursor: Option<String>,
    diff_list: ListState,
    /// Các dòng của diff đang hiện, dùng lại khi hình dạng diff không đổi.
    /// Tăng mỗi khi diff của `detail` bị gán lại; `diff_rows_cache` dựng theo thế hệ này.
    diff_gen: u64,
    diff_rows_cache: std::cell::RefCell<Option<(u64, Rc<Vec<detail::DiffRow>>)>>,
    /// Bề rộng đo được của panel lịch sử (để ẩn cột Author/Date khi hẹp).
    history_w: Rc<std::cell::Cell<f32>>,

    detail: Detail,

    editor: Entity<EditorPane>,
    show_editor: bool,
    /// Show the history + detail column even in the Files tab (it is hidden there by default).
    force_center: bool,
    commit_input: Entity<InputState>,
    amend: bool,

    /// Panel AI (Claude Code / Codex CLI) ở cột phải, cạnh trình soạn.
    agent: agent::AgentPanel,
    /// Cột trái, cột giữa và panel AI là view riêng có cache (xem [`RepoRegion`]).
    sidebar_region: Option<Entity<RepoRegion>>,
    center_region: Option<Entity<RepoRegion>>,
    agent_region: Option<Entity<RepoRegion>>,
    /// Tóm tắt các tab trình soạn lần cuối RepoView vẽ: chỉ khi nó đổi mới vẽ lại (cuộn, con trỏ thì không).
    editor_sig: Vec<(String, String, bool, bool)>,
    show_agent: bool,
    /// Bề rộng panel AI (từ cài đặt).
    agent_width: f32,
    /// Tăng mỗi lần mở panel AI: bố cục cột được chia đều lại (lịch sử · trình soạn · AI).
    agent_layout_gen: usize,

    overlay: Overlay,
    find: search::FindState,
    busy: Option<SharedString>,
    error: Option<String>,
    info: Option<String>,

    _watcher: Option<Watcher>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<RepoViewEvent> for RepoView {}

impl Focusable for RepoView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl RepoView {
    pub fn new(repo: Repo, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let editor = cx.new(|cx| EditorPane::new(repo.clone(), cx));
        let search_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(t!("repo.search.placeholder"))
        });
        let find_input = cx.new(|cx| InputState::new(window, cx).placeholder(t!("overlay.find.placeholder")));
        let find = search::FindState::new(find_input.clone());
        let commit_input = cx.new(|cx| {
            InputState::new(window, cx)
                .multi_line()
                .placeholder(t!("repo.commit.placeholder"))
        });

        let mut subs = Vec::new();
        subs.push(cx.subscribe_in(&search_input, window, |this, input, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::PressEnter { .. }) {
                let q = input.read(cx).value().to_string();
                this.filter = LogFilter::parse(&q);
                this.reload_history(cx);
            }
        }));
        subs.push(cx.subscribe_in(&find_input, window, |this, input, ev: &InputEvent, _, cx| {
            let q = input.read(cx).value().to_string();
            match ev {
                InputEvent::PressEnter { .. } => this.run_find(q, cx),
                InputEvent::Change { .. } => this.find_typed(q, cx),
                _ => {}
            }
        }));
        subs.push(cx.subscribe_in(&commit_input, window, |this, _, ev: &InputEvent, window, cx| {
            if let InputEvent::PressEnter { secondary: true } = ev {
                this.commit_changes(&CommitChanges, window, cx);
            }
        }));
        let agent = agent::AgentPanel::new(repo.workdir(), window, cx);
        // Ô nhập AI: Enter (hoặc Cmd+Enter) để chạy; Shift+Enter xuống dòng (action `NewLine`).
        subs.push(cx.subscribe_in(&agent.input, window, |_, _, ev: &InputEvent, window, cx| {
            // Không `cx.notify()` theo từng phím: khung nhập vẫn vẽ lại theo cửa sổ, còn báo RepoView đổi sẽ
            // làm thân panel AI (có cache) dựng lại cả cuộc chat ở mỗi phím gõ.
            let InputEvent::PressEnter { secondary } = ev else { return };
            if !*secondary && window.modifiers().shift {
                return;
            }
            // Đợi ô nhập xử lý xong phím Enter (ô nhiều dòng tự chèn "\n") rồi mới gửi.
            let view = cx.entity();
            window.defer(cx, move |window, cx| {
                view.update(cx, |this, cx| {
                    let input = this.agent.input.clone();
                    let value = input.read(cx).value().to_string();
                    if value.ends_with('\n') {
                        let trimmed = value.trim_end_matches('\n').to_string();
                        input.update(cx, |s, cx| s.set_value(trimmed, window, cx));
                    }
                    this.agent_submit(window, cx);
                });
            });
        }));
        // Cuộn / di con trỏ trong trình soạn không đổi gì ở cột trái và cột giữa: chỉ báo khi danh sách tab đổi.
        subs.push(cx.observe(&editor, |this, editor, cx| {
            let sig = editor.read(cx).tab_summaries();
            if sig != this.editor_sig {
                this.editor_sig = sig;
                cx.notify();
            }
        }));
        subs.push(cx.subscribe_in(&editor, window, |this, _, ev: &EditorEvent, window, cx| match ev {
            EditorEvent::Saved => this.refresh(false, None, cx),
            EditorEvent::ToggleAgent => this.on_toggle_agent(&ToggleAgent, window, cx),
            EditorEvent::NewFile => this.on_new_file(&NewFile, window, cx),
            EditorEvent::Hide => this.on_toggle_editor(&ToggleEditor, window, cx),
        }));

        // Gốc cây đọc ở luồng nền ngay sau khi dựng view (không chặn lúc mở repo).
        let tree = Some(FileTree::empty(&repo));

        // Theo dõi file bằng sự kiện hệ điều hành; đợt thay đổi đi qua kênh async.
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<WatchBatch>();
        let watcher = match Watcher::start(repo.workdir(), repo.git_dir(), move |batch| {
            let _ = tx.unbounded_send(batch);
        }) {
            Ok(w) => Some(w),
            Err(e) => {
                eprintln!("branchpad: cannot watch file changes: {e}");
                None
            }
        };
        cx.spawn_in(window, async move |this, cx| {
            while let Some(batch) = rx.next().await {
                if this
                    .update_in(cx, |this, window, cx| this.on_fs_batch(batch, window, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();

        let mut view = RepoView {
            repo,
            focus: cx.focus_handle(),
            sidebar: SidebarTab::Changes,
            status: Status::default(),
            status_idx: git::StatusIndex::default(),
            changes: Rc::new(ChangeLists::default()),
            git_rows: None,
            git_list: ListState::new(0, ListAlignment::Top, px(200.)),
            state: RepoState::Clean,
            refs: Vec::new(),
            refs_sig: Vec::new(),
            remotes: Vec::new(),
            stashes: Vec::new(),
            worktrees: Vec::new(),
            tree,
            tree_pending: BTreeSet::new(),
            tree_expand: BTreeSet::new(),
            tree_loading: false,
            selected_path: None,
            multi_selected: Vec::new(),
            open_editors_expanded: false,
            refreshing: false,
            pending_refresh: None,
            commits: Vec::new(),
            graph: GraphBuilder::new(),
            rows: Vec::new(),
            history_end: false,
            history_loading: false,
            history_gen: 0,
            filter: LogFilter::None,
            search_input,
            selected_commit: None,
            commit_scroll: UniformListScrollHandle::new(),
            tree_scroll: UniformListScrollHandle::new(),
            ref_open: Default::default(),
            ref_closed: Default::default(),
            change_sel: BTreeSet::new(),
            change_sel_staged: false,
            change_cursor: None,
            diff_list: ListState::new(0, ListAlignment::Top, px(400.)),
            diff_gen: 0,
            diff_rows_cache: std::cell::RefCell::new(None),
            history_w: Rc::new(std::cell::Cell::new(f32::MAX)),
            detail: Detail::Empty,
            editor,
            show_editor: true,
            force_center: false,
            commit_input,
            amend: false,
            agent,
            sidebar_region: None,
            center_region: None,
            agent_region: None,
            editor_sig: Vec::new(),
            show_agent: false,
            agent_width: 360.0,
            agent_layout_gen: 0,
            overlay: Overlay::None,
            find,
            busy: None,
            error: None,
            info: None,
            _watcher: watcher,
            _subs: subs,
        };
        let root = view.repo.workdir().to_path_buf();
        view.load_tree_dirs([root], cx);
        view.refresh(true, None, cx);
        view.reload_history(cx);
        view
    }

    pub fn repo(&self) -> &Repo {
        &self.repo
    }

    pub fn set_auto_save(&mut self, on: bool, cx: &mut Context<Self>) {
        self.editor.update(cx, |e, _| e.set_auto_save(on));
    }

    pub fn set_editor_style(&mut self, size: f32, family: SharedString, cx: &mut Context<Self>) {
        self.editor.update(cx, |e, cx| e.set_style(size, family, cx));
    }

    /// Bề rộng panel AI đã lưu (giới hạn trong khoảng kéo được).
    pub fn set_agent_width(&mut self, width: f32, cx: &mut Context<Self>) {
        self.agent_width = width.clamp(AGENT_MIN_WIDTH, AGENT_MAX_WIDTH);
        cx.notify();
    }

    pub fn has_unsaved(&self, cx: &App) -> bool {
        self.editor.read(cx).has_unsaved()
    }

    // ---- Chạy git ở luồng nền ----

    /// Chạy `job` ở luồng nền rồi gọi `done` trên luồng giao diện.
    /// `busy` hiện ở thanh trạng thái trong lúc chạy.
    pub(crate) fn spawn_git<T: Send + 'static>(
        &mut self,
        busy: Option<&str>,
        cx: &mut Context<Self>,
        job: impl FnOnce(&Repo) -> git::Result<T> + Send + 'static,
        done: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
    ) {
        let repo = self.repo.clone();
        let label: Option<SharedString> = busy.map(|b| SharedString::from(b.to_string()));
        if label.is_some() {
            self.busy = label.clone();
            self.error = None;
            self.info = None;
            cx.notify();
        }
        cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(async move { job(&repo) }).await;
            this.update(cx, |this, cx| {
                if label.is_some() && this.busy == label {
                    this.busy = None;
                }
                match result {
                    Ok(v) => done(this, v, cx),
                    Err(e) => this.error = Some(e.to_string()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Như `spawn_git` nhưng `done` có `Window` (mở file, đặt focus...).
    pub(crate) fn spawn_git_in<T: Send + 'static>(
        &mut self,
        busy: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
        job: impl FnOnce(&Repo) -> git::Result<T> + Send + 'static,
        done: impl FnOnce(&mut Self, T, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let repo = self.repo.clone();
        let label: Option<SharedString> = busy.map(|b| SharedString::from(b.to_string()));
        if label.is_some() {
            self.busy = label.clone();
            self.error = None;
            self.info = None;
            cx.notify();
        }
        cx.spawn_in(window, async move |this, cx| {
            let result = cx.background_spawn(async move { job(&repo) }).await;
            this.update_in(cx, |this, window, cx| {
                if label.is_some() && this.busy == label {
                    this.busy = None;
                }
                match result {
                    Ok(v) => done(this, v, window, cx),
                    Err(e) => this.error = Some(e.to_string()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Thao tác thay đổi repo: chạy, báo kết quả, luôn tải lại trạng thái
    /// (kể cả khi lỗi giữa chừng như xung đột, vì repo vẫn có thể đã đổi).
    pub(crate) fn run_op(
        &mut self,
        busy: &str,
        success: Option<&str>,
        cx: &mut Context<Self>,
        job: impl FnOnce(&Repo) -> git::Result<()> + Send + 'static,
    ) {
        let repo = self.repo.clone();
        let label = SharedString::from(busy.to_string());
        let success = success.map(str::to_string);
        self.busy = Some(label.clone());
        self.error = None;
        self.info = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(async move { job(&repo) }).await;
            this.update(cx, |this, cx| {
                if this.busy.as_ref() == Some(&label) {
                    this.busy = None;
                }
                match result {
                    Ok(()) => this.info = success,
                    Err(e) => this.error = Some(e.to_string()),
                }
                this.refresh(true, None, cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    // ---- Cây file (đọc đĩa + git check-ignore ở luồng nền) ----

    /// Đọc lại các thư mục `dirs` của cây ở luồng nền rồi áp vào cây; các yêu cầu trong lúc đang đọc gộp lại.
    pub(crate) fn load_tree_dirs(&mut self, dirs: impl IntoIterator<Item = PathBuf>, cx: &mut Context<Self>) {
        self.tree_pending.extend(dirs);
        if self.tree_loading || self.tree_pending.is_empty() {
            return;
        }
        let Some(root) = self.tree.as_ref().map(|t| t.root().to_path_buf()) else { return };
        let dirs: Vec<PathBuf> = std::mem::take(&mut self.tree_pending).into_iter().collect();
        self.tree_loading = true;
        let repo = self.repo.clone();
        let task_root = root.clone();
        cx.spawn(async move |this, cx| {
            let loaded = cx
                .background_spawn(async move {
                    dirs.into_iter()
                        .map(|d| {
                            let r = FileTree::read_dir_at(&repo, &task_root, &d);
                            (d, r)
                        })
                        .collect::<Vec<_>>()
                })
                .await;
            this.update(cx, |this, cx| {
                this.tree_loading = false;
                let mut root_failed = None;
                if let Some(tree) = this.tree.as_mut() {
                    for (d, r) in loaded {
                        match r {
                            Ok(entries) => {
                                tree.set_children(d.clone(), entries);
                                if this.tree_expand.remove(&d) {
                                    tree.expand(&d);
                                }
                            }
                            Err(e) if d == root => root_failed = Some(e),
                            Err(e) => {
                                this.tree_expand.remove(&d);
                                if d.is_dir() {
                                    this.error = Some(t!("sidebar.error.open_folder", e = e));
                                } else {
                                    tree.forget(&d);
                                }
                            }
                        }
                    }
                }
                if let Some(e) = root_failed {
                    eprintln!("branchpad: cannot read folder {}: {e}", root.display());
                    // Làm mới mà gốc lỗi tạm thời (đang đổi nhánh...) thì giữ cây cũ; chỉ lần tải đầu mới bỏ cây.
                    if this.tree.as_ref().is_some_and(|t| !t.is_loaded(&root)) {
                        this.tree = None;
                    }
                }
                cx.notify();
                this.load_tree_dirs([], cx);
            })
            .ok();
        })
        .detach();
    }

    /// File vừa thêm / xoá / đổi tên: đọc lại các thư mục cha đã tải.
    pub(crate) fn refresh_tree_paths<'a>(&mut self, paths: impl IntoIterator<Item = &'a PathBuf>, cx: &mut Context<Self>) {
        let dirs = self.tree.as_ref().map(|t| t.stale_dirs(paths)).unwrap_or_default();
        self.load_tree_dirs(dirs, cx);
    }

    /// Đọc lại mọi thư mục đã tải (sau checkout, đổi .gitignore...).
    pub(crate) fn refresh_tree_all(&mut self, cx: &mut Context<Self>) {
        let dirs = self.tree.as_ref().map(|t| t.loaded_dirs()).unwrap_or_default();
        self.load_tree_dirs(dirs, cx);
    }

    /// Mở các thư mục cha của `path` trên cây (đọc ở luồng nền những thư mục chưa tải).
    pub(crate) fn reveal_in_tree(&mut self, path: &std::path::Path, cx: &mut Context<Self>) {
        let missing = self.tree.as_mut().map(|t| t.reveal_plan(path)).unwrap_or_default();
        self.tree_expand.extend(missing.iter().cloned());
        self.load_tree_dirs(missing, cx);
    }

    /// Mở / đóng một thư mục: thư mục chưa tải thì đọc ở luồng nền rồi mới mở.
    pub(crate) fn toggle_tree_dir(&mut self, dir: PathBuf, cx: &mut Context<Self>) {
        let Some(tree) = self.tree.as_mut() else { return };
        if tree.is_loaded(&dir) {
            tree.toggle_loaded(&dir);
        } else {
            self.tree_expand.insert(dir.clone());
            self.load_tree_dirs([dir], cx);
        }
        cx.notify();
    }

    // ---- Trạng thái repo ----

    fn on_fs_batch(&mut self, batch: WatchBatch, window: &mut Window, cx: &mut Context<Self>) {
        if !batch.paths.is_empty() {
            self.editor
                .update(cx, |e, cx| e.reload_changed(&batch.paths, window, cx));
            self.refresh_tree_paths(batch.paths.iter(), cx);
        }
        let paths = (!batch.git_changed).then_some(batch.paths);
        self.refresh(batch.git_changed, paths, cx);
    }

    /// Tải lại trạng thái. `full` = cả nhánh/tag/stash/worktree.
    /// `paths` = chỉ các file này đổi; nếu tất cả đều bị .gitignore thì bỏ qua.
    pub(crate) fn refresh(&mut self, full: bool, paths: Option<BTreeSet<PathBuf>>, cx: &mut Context<Self>) {
        if self.refreshing {
            self.pending_refresh = Some(self.pending_refresh.unwrap_or(false) || full);
            return;
        }
        self.refreshing = true;
        let repo = self.repo.clone();
        // File đổi trong lượt này (None = không rõ / đổi trong .git): quyết định có tải lại diff đang xem không.
        let touched = paths.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move { load_snapshot(&repo, full, paths) })
                .await;
            this.update(cx, |this, cx| {
                this.refreshing = false;
                // Không có gì đổi (`Ok(None)`: các file đổi đều bị .gitignore) thì không vẽ lại gì cả.
                let mut changed = true;
                match result {
                    Ok(Some(s)) => this.apply_snapshot(s, &touched, cx),
                    Ok(None) => changed = false,
                    Err(e) => this.error = Some(e.to_string()),
                }
                if let Some(full) = this.pending_refresh.take() {
                    this.refresh(full, None, cx);
                }
                if changed {
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn apply_snapshot(&mut self, s: Snapshot, touched: &Option<BTreeSet<PathBuf>>, cx: &mut Context<Self>) {
        let head_changed = s.status.head_oid != self.status.head_oid;
        let branch_changed = s.status.branch != self.status.branch;
        // Dòng trạng thái của file đang xem diff trước khi thay: để biết diff có cần tải lại không.
        let open_path = match &self.detail {
            Detail::Working { path, .. } => Some(path.clone()),
            _ => None,
        };
        let old_entry = open_path.as_ref().and_then(|p| self.status.entries.iter().find(|e| e.path == *p).cloned());
        if s.status != self.status {
            self.status_idx = git::StatusIndex::new(&s.status);
            self.changes = Rc::new(ChangeLists::new(&s.status));
        }
        self.status = s.status;
        self.state = s.state;
        // Drop selected files that are no longer in their pane (staged, discarded, committed…).
        let in_pane: BTreeSet<String> = self.pane_entries(self.change_sel_staged).into_iter().map(|e| e.path).collect();
        self.change_sel.retain(|p| in_pane.contains(p));
        let mut reload = head_changed;
        if let Some(r) = s.refs {
            let sig: Vec<(String, String)> = r
                .refs
                .iter()
                .map(|x| (x.full.clone(), x.oid.clone()))
                .collect();
            reload |= sig != self.refs_sig;
            self.refs_sig = sig;
            self.refs = r.refs;
            self.remotes = r.remotes;
            self.stashes = r.stashes;
            self.worktrees = r.worktrees;
            self.git_rows = None;
        }
        if branch_changed {
            // Mở sẵn các thư mục chứa nhánh hiện tại (một lần khi nhánh đổi, để người dùng vẫn thu gọn được).
            if let Some(h) = self.status.branch.clone() {
                self.ensure_branch_folder_open(&h, "local:");
            }
            self.git_rows = None;
        }
        if reload {
            self.reload_history(cx);
        }
        if head_changed {
            self.refresh_tree_all(cx);
            self.editor.update(cx, |e, cx| e.refresh_bases(cx));
        }
        // Chỉ chạy lại `git diff` khi dòng trạng thái của file đang xem đổi, hoặc chính file đó vừa bị sửa
        // (nội dung đổi mà trạng thái vẫn là `M`), hoặc không rõ file nào đổi.
        if let Some(p) = open_path {
            let new_entry = self.status.entries.iter().find(|e| e.path == p);
            let abs = self.repo.workdir().join(&p);
            let touched_open = touched.as_ref().is_none_or(|set| set.contains(&abs));
            if touched_open || old_entry.as_ref() != new_entry {
                self.reload_working_detail(cx);
            }
        }
    }

    /// Diff đang xem của file đang làm: tải lại theo trạng thái mới.
    fn reload_working_detail(&mut self, cx: &mut Context<Self>) {
        let Detail::Working { path, side, .. } = &self.detail else {
            return;
        };
        let (path, side) = (path.clone(), *side);
        // File đã chuyển giữa staged/unstaged: theo nó sang bên còn diff.
        let entry = self.status.entries.iter().find(|e| e.path == path).cloned();
        let side = match (side, entry) {
            (_, None) => {
                self.detail = Detail::Empty;
                return;
            }
            (WorkingSide::Staged, Some(e)) if !e.is_staged() && e.is_unstaged() => WorkingSide::Unstaged,
            (WorkingSide::Unstaged, Some(e)) if !e.is_unstaged() && e.is_staged() => WorkingSide::Staged,
            (s, _) => s,
        };
        self.show_working_diff(path, side, cx);
    }

    // ---- Lịch sử ----

    pub(crate) fn reload_history(&mut self, cx: &mut Context<Self>) {
        self.history_gen += 1;
        self.commits.clear();
        self.rows.clear();
        self.graph = GraphBuilder::new();
        self.history_end = false;
        self.history_loading = false;
        self.load_more_history(cx);
    }

    pub(crate) fn load_more_history(&mut self, cx: &mut Context<Self>) {
        if self.history_loading || self.history_end {
            return;
        }
        self.history_loading = true;
        let gen = self.history_gen;
        let query = LogQuery {
            skip: self.commits.len(),
            limit: HISTORY_PAGE,
            filter: self.filter.clone(),
            path: None,
        };
        let repo = self.repo.clone();
        cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(async move { repo.log(&query) }).await;
            this.update(cx, |this, cx| {
                if gen != this.history_gen {
                    return;
                }
                this.history_loading = false;
                match result {
                    Ok(list) => {
                        if list.len() < HISTORY_PAGE {
                            this.history_end = true;
                        }
                        for c in list {
                            this.rows.push(this.graph.push(&c.id, &c.parents));
                            this.commits.push(c);
                        }
                    }
                    Err(e) => {
                        this.history_end = true;
                        this.error = Some(e.to_string());
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    // ---- Hiển thị ----

    pub(crate) fn show_working_diff(&mut self, path: String, side: WorkingSide, cx: &mut Context<Self>) {
        let p = path.clone();
        self.spawn_git(
            None,
            cx,
            move |repo| repo.working_diff(&p, side),
            move |this, diff, _| {
                this.diff_gen += 1;
                this.detail = Detail::Working { path, side, diff };
            },
        );
    }

    pub(crate) fn current_branch(&self) -> Option<&str> {
        self.status.branch.as_deref()
    }

    /// Remote mặc định: remote của upstream, rồi `origin`, rồi remote đầu tiên.
    pub(crate) fn default_remote(&self) -> Option<String> {
        if let Some(up) = &self.status.upstream {
            if let Some((r, _)) = up.split_once('/') {
                return Some(r.to_string());
            }
        }
        if self.remotes.iter().any(|r| r.name == "origin") {
            return Some("origin".into());
        }
        self.remotes.first().map(|r| r.name.clone())
    }

    // ---- Action ----

    fn on_refresh(&mut self, _: &Refresh, _: &mut Window, cx: &mut Context<Self>) {
        self.refresh_tree_all(cx);
        self.refresh(true, None, cx);
        self.reload_history(cx);
    }

    fn on_fetch(&mut self, _: &Fetch, _: &mut Window, cx: &mut Context<Self>) {
        self.run_op(t!("repo.fetch.busy"), Some(t!("repo.fetch.done")), cx, |r| r.fetch_all());
    }

    fn on_pull(&mut self, _: &Pull, window: &mut Window, cx: &mut Context<Self>) {
        if self.status.upstream.is_none() {
            self.error = Some(t!("repo.pull.no_upstream").into());
            cx.notify();
            return;
        }
        // Tracked local changes can block the merge: offer to stash them around the pull.
        let dirty = self.status.entries.iter().any(|e| e.kind != git::EntryKind::Untracked && e.kind != git::EntryKind::Ignored);
        if dirty {
            crate::ui::confirm_with_tone(
                window,
                cx,
                crate::ui::ModalTone::Primary,
                t!("repo.pull.dirty_title"),
                t!("repo.pull.dirty_detail"),
                &[t!("common.cancel"), t!("repo.pull.dirty_ok")],
                |this, _, _, cx| {
                    this.run_op(t!("repo.pull.busy"), Some(t!("repo.pull.done")), cx, |r| {
                        r.pull(git::PullMode::Merge, true)
                    })
                },
            );
            return;
        }
        self.run_op(t!("repo.pull.busy"), Some(t!("repo.pull.done")), cx, |r| {
            r.pull(git::PullMode::Merge, false)
        });
    }

    fn on_push(&mut self, _: &Push, _: &mut Window, cx: &mut Context<Self>) {
        let Some(branch) = self.current_branch().map(str::to_string) else {
            self.error = Some(t!("repo.push.detached").into());
            cx.notify();
            return;
        };
        self.push_branch(branch, false, cx);
    }

    pub(crate) fn push_branch(&mut self, branch: String, force: bool, cx: &mut Context<Self>) {
        let upstream = self
            .refs
            .iter()
            .find(|r| r.kind == git::RefKind::Local && r.name == branch)
            .and_then(|r| r.upstream.clone());
        let (remote, remote_branch, set_upstream) = match upstream.as_deref().and_then(|u| u.split_once('/')) {
            Some((r, b)) => (r.to_string(), b.to_string(), false),
            None => match self.default_remote() {
                Some(r) => (r, branch.clone(), true),
                None => {
                    self.error = Some(t!("repo.push.no_remote").into());
                    cx.notify();
                    return;
                }
            },
        };
        let msg = t!("repo.push.done", branch = branch, remote = remote, remote_branch = remote_branch);
        self.run_op(t!("repo.push.busy"), Some(&msg), cx, move |r| {
            r.push(&remote, &branch, &remote_branch, set_upstream, force)
        });
    }

    fn commit_changes(&mut self, _: &CommitChanges, window: &mut Window, cx: &mut Context<Self>) {
        let message = self.commit_input.read(cx).value().to_string();
        let amend = self.amend;
        if self.status.staged().next().is_none() && !amend {
            self.error = Some(t!("repo.commit.nothing_staged").into());
            cx.notify();
            return;
        }
        let input = self.commit_input.clone();
        self.spawn_git_in(
            Some(t!("repo.commit.busy")),
            window,
            cx,
            move |r| r.commit(&message, amend),
            move |this, (), window, cx| {
                input.update(cx, |s, cx| s.set_value("", window, cx));
                this.amend = false;
                this.info = Some(t!("repo.commit.done").into());
                this.refresh(true, None, cx);
            },
        );
    }

    pub(crate) fn toggle_amend(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.amend = !self.amend;
        if self.amend && self.commit_input.read(cx).value().trim().is_empty() {
            let input = self.commit_input.clone();
            self.spawn_git_in(
                None,
                window,
                cx,
                |r| r.last_commit_message(),
                move |_, msg, window, cx| input.update(cx, |s, cx| s.set_value(msg, window, cx)),
            );
        }
        cx.notify();
    }

    pub(crate) fn sequence(&mut self, step: SequenceStep, cx: &mut Context<Self>) {
        let label = match step {
            SequenceStep::Continue => t!("repo.sequence.continuing"),
            SequenceStep::Skip => t!("repo.sequence.skipping"),
            SequenceStep::Abort => t!("repo.sequence.aborting"),
        };
        self.run_op(label, None, cx, move |r| r.sequence(step));
    }

    fn on_cancel(&mut self, _: &Cancel, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.overlay, Overlay::None) {
            self.overlay = Overlay::None;
            window.focus(&self.focus);
            cx.notify();
        } else {
            cx.propagate();
        }
    }

    /// Cột trình soạn đang hiện (ở tab Files không có cột giữa thì luôn hiện).
    pub(crate) fn editor_column_visible(&self) -> bool {
        self.show_editor || !self.center_visible()
    }

    /// Đổi tab cột trái. Sang Thay đổi / Git mà trình soạn chưa mở file nào thì ẩn nó cho gọn
    /// (bấm mở file là hiện lại).
    pub(crate) fn switch_sidebar(&mut self, tab: SidebarTab, cx: &mut Context<Self>) {
        self.sidebar = tab;
        if !matches!(tab, SidebarTab::Files | SidebarTab::Search) && !self.editor.read(cx).has_tabs() {
            self.show_editor = false;
        }
        cx.notify();
    }

    /// The middle column (history + details) is hidden in the Files tab so the editor gets the room.
    pub(crate) fn center_visible(&self) -> bool {
        !matches!(self.sidebar, SidebarTab::Files | SidebarTab::Search) || self.force_center
    }

    fn on_toggle_editor(&mut self, _: &ToggleEditor, _: &mut Window, cx: &mut Context<Self>) {
        if self.center_visible() {
            self.show_editor = !self.show_editor;
        } else {
            // Only the editor is on screen: never hide it, bring the middle column back instead.
            self.force_center = true;
        }
        cx.notify();
    }

    /// Cmd+4 / nút AI: hiện/ẩn panel AI ở cột phải; hiện thì đặt con trỏ vào ô nhập.
    pub(crate) fn on_toggle_agent(&mut self, _: &ToggleAgent, window: &mut Window, cx: &mut Context<Self>) {
        self.show_agent = !self.show_agent;
        if self.show_agent {
            self.agent_layout_gen += 1;
            let kind = self.agent.current_cli();
            self.refresh_agent_quota(kind, false, cx);
            self.agent.input.update(cx, |s, cx| s.focus(window, cx));
        } else {
            window.focus(&self.focus);
        }
        cx.notify();
    }

    /// Cmd+N / bấm đúp chỗ trống trên thanh tab: mở tab "Untitled" trống như VSCode; tên chỉ hỏi khi lưu.
    pub(crate) fn on_new_file(&mut self, _: &NewFile, window: &mut Window, cx: &mut Context<Self>) {
        self.show_editor = true;
        self.editor.update(cx, |e, cx| e.new_untitled(window, cx));
        cx.notify();
    }

    pub(crate) fn on_toggle_center(&mut self, _: &ToggleCenter, _: &mut Window, cx: &mut Context<Self>) {
        self.force_center = !self.force_center;
        if matches!(self.sidebar, SidebarTab::Files | SidebarTab::Search) && !self.force_center {
            self.show_editor = true;
        }
        cx.notify();
    }

    pub(crate) fn open_in_editor(&mut self, path: PathBuf, line: Option<u32>, window: &mut Window, cx: &mut Context<Self>) {
        self.show_editor = true;
        self.editor
            .update(cx, |e, cx| e.open_file(path, line, window, cx));
        // The click that got us here still bubbles up to the RepoView, which takes the focus
        // back; focus the editor again once the event is done so the caret shows.
        let editor = self.editor.clone();
        window.defer(cx, move |window, cx| editor.update(cx, |e, cx| e.focus_active(window, cx)));
        cx.notify();
    }

    /// Bấm một lần trong cây file: xem nhanh ở tab tạm, chưa gim.
    pub(crate) fn open_in_editor_preview(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.show_editor = true;
        self.editor
            .update(cx, |e, cx| e.open_file_with(path, None, false, true, window, cx));
        let editor = self.editor.clone();
        window.defer(cx, move |window, cx| editor.update(cx, |e, cx| e.focus_active(window, cx)));
        cx.notify();
    }

    /// Trạng thái cần nhớ khi tắt app: file đang mở, panel AI, các phiên AI.
    pub(crate) fn snapshot_state(&self, cx: &App) -> SavedState {
        let (open_files, active_file) = self.editor.read(cx).open_paths();
        let (agent_sessions, agent_active) = self.agent.open_sessions();
        let sidebar = match self.sidebar {
            SidebarTab::Files => "files",
            SidebarTab::Search => "search",
            SidebarTab::Changes => "changes",
            SidebarTab::Git => "git",
        };
        SavedState {
            open_files,
            active_file,
            show_agent: self.show_agent,
            hide_editor: !self.show_editor,
            sidebar: sidebar.to_string(),
            agent_sessions,
            agent_active,
        }
    }

    /// Mở lại đúng như lúc tắt app; file / phiên không còn thì bỏ qua.
    pub(crate) fn restore_state(&mut self, state: SavedState, window: &mut Window, cx: &mut Context<Self>) {
        let files: Vec<PathBuf> = state.open_files.into_iter().filter(|p| p.is_file()).collect();
        if !files.is_empty() {
            let active = state.active_file;
            self.editor.update(cx, |e, cx| e.restore_files(files, active, window, cx));
            self.show_editor = true;
        }
        match state.sidebar.as_str() {
            "files" => self.sidebar = SidebarTab::Files,
            "search" => self.sidebar = SidebarTab::Search,
            "changes" => self.sidebar = SidebarTab::Changes,
            "git" => self.sidebar = SidebarTab::Git,
            _ => {}
        }
        if state.hide_editor {
            self.show_editor = false;
        }
        self.show_agent = state.show_agent;
        self.restore_agent_sessions(state.agent_sessions, state.agent_active);
        self.start_agent_bench(window, cx);
        cx.notify();
    }

    pub(crate) fn open_revision_in_editor(&mut self, rev: String, rel: String, window: &mut Window, cx: &mut Context<Self>) {
        self.show_editor = true;
        self.editor
            .update(cx, |e, cx| e.open_revision(&rev, &rel, window, cx));
        cx.notify();
    }

    // ---- Vẽ ----

    fn render_toolbar(&self, cx: &Context<Self>) -> impl IntoElement {
        let t = cx.theme();
        let branch = match &self.status.branch {
            Some(b) => b.clone(),
            None => match &self.status.head_oid {
                Some(h) => format!("(detached {})", &h[..h.len().min(7)]),
                None => t!("repo.toolbar.no_commits").into(),
            },
        };
        let mut track = String::new();
        if self.status.ahead > 0 {
            track.push_str(&format!("↑{} ", self.status.ahead));
        }
        if self.status.behind > 0 {
            track.push_str(&format!("↓{}", self.status.behind));
        }
        let busy = self.busy.is_some();
        h_flex()
            .h(px(38.))
            .px_3()
            .gap_2()
            .flex_none()
            .items_center()
            .bg(t.secondary.opacity(0.4))
            .border_b_1()
            .border_color(t.border)
            .child(
                h_flex()
                    .gap_2()
                    .px_2()
                    .py(px(2.))
                    .rounded_md()
                    .bg(t.background)
                    .border_1()
                    .border_color(t.border)
                    .text_xs()
                    .child(
                        h_flex()
                            .gap_1()
                            .items_center()
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .child(Icon::new(BpIcon::Branch).size_3().text_color(t.primary))
                            .child(branch.clone()),
                    )
                    .when(!track.is_empty(), |d| {
                        d.child(
                            div()
                                .px_1()
                                .py(px(1.))
                                .rounded_sm()
                                .bg(t.primary.opacity(0.18))
                                .text_color(t.primary)
                                .font_weight(gpui::FontWeight::BOLD)
                                .text_xs()
                                .child(track.clone()),
                        )
                    }),
            )
            .child(div().flex_1())
            .child(
                Button::new("tb-open-file").icon(IconName::Search).xsmall().ghost()
                    .tooltip(t!("repo.toolbar.quick_open_tooltip"))
                    .on_click(cx.listener(|this, _, w, cx| this.on_quick_open(&QuickOpen, w, cx))),
            )
            .child(
                Button::new("tb-find").icon(IconName::Search).label(t!("repo.toolbar.find")).xsmall().ghost()
                    .tooltip("Cmd+Shift+F")
                    .on_click(cx.listener(|this, _, w, cx| this.on_find_in_files(&FindInFiles, w, cx))),
            )
            .child(
                Button::new("tb-fetch").icon(BpIcon::Fetch).label("Fetch").xsmall().ghost().disabled(busy).loading(self.busy.as_ref().is_some_and(|b| b.as_ref() == t!("repo.fetch.busy")))
                    .tooltip(t!("repo.toolbar.fetch_tooltip"))
                    .on_click(cx.listener(|this, _, w, cx| this.on_fetch(&Fetch, w, cx))),
            )
            .child(
                Button::new("tb-pull").icon(BpIcon::Pull).label(if self.status.behind > 0 { format!("Pull ↓{}", self.status.behind) } else { "Pull".into() })
                    .xsmall().ghost().disabled(busy).loading(self.busy.as_ref().is_some_and(|b| b.as_ref() == t!("repo.pull.busy")))
                    .on_click(cx.listener(|this, _, w, cx| this.on_pull(&Pull, w, cx))),
            )
            .child(
                Button::new("tb-push").icon(BpIcon::Push).label(if self.status.ahead > 0 { format!("Push ↑{}", self.status.ahead) } else { "Push".into() })
                    .xsmall().ghost().disabled(busy).loading(self.busy.as_ref().is_some_and(|b| b.as_ref() == t!("repo.push.busy")))
                    .on_click(cx.listener(|this, _, w, cx| this.on_push(&Push, w, cx))),
            )
            .child(
                Button::new("tb-stash").icon(BpIcon::Stash).label("Stash").xsmall().ghost().disabled(busy)
                    .tooltip(t!("repo.toolbar.stash_tooltip"))
                    .on_click(cx.listener(|this, _, w, cx| this.prompt_stash(w, cx))),
            )
            .child(
                Button::new("tb-patch").icon(BpIcon::Patch).label("Patch…").xsmall().ghost().disabled(busy)
                    .on_click(cx.listener(|this, _, w, cx| this.apply_patch(w, cx))),
            )
            .child(
                Button::new("tb-refresh").icon(BpIcon::Refresh).label(t!("repo.toolbar.refresh")).xsmall().ghost()
                    .tooltip("Cmd+R")
                    .on_click(cx.listener(|this, _, w, cx| this.on_refresh(&Refresh, w, cx))),
            )
            // Trình soạn đang ẩn thì nút AI ở thanh tab của nó cũng ẩn: hiện nút AI ở đây.
            .when(!self.editor_column_visible(), |d| {
                d.child(
                    Button::new("tb-agent").icon(BpIcon::Sparkles).label("AI").xsmall()
                        .when(!self.show_agent, |b| b.ghost())
                        .tooltip(t!("repo.toolbar.agent_tooltip"))
                        .on_click(cx.listener(|this, _, w, cx| this.on_toggle_agent(&ToggleAgent, w, cx))),
                )
            })
            .child(
                Button::new("tb-editor").icon(if self.show_editor { IconName::PanelRightClose } else { IconName::PanelRightOpen }).label(if self.show_editor { t!("repo.toolbar.hide_editor") } else { t!("repo.toolbar.show_editor") })
                    .xsmall().ghost()
                    .on_click(cx.listener(|this, _, w, cx| this.on_toggle_editor(&ToggleEditor, w, cx))),
            )
    }

    fn render_state_banner(&self, cx: &Context<Self>) -> Option<impl IntoElement> {
        if self.state == RepoState::Clean {
            return None;
        }
        let t = cx.theme();
        let conflicts = self.status.conflicted().count();
        let can_skip = self.state.can_skip();
        Some(
            h_flex()
                .px_3()
                .py_1()
                .gap_2()
                .flex_none()
                .text_sm()
                .bg(t.warning.opacity(0.15))
                .child(div().flex_1().child(if conflicts > 0 {
                    t!("repo.banner.conflicts", state = crate::i18n::repo_state_label(self.state), n = conflicts)
                } else {
                    t!("repo.banner.resolved", state = crate::i18n::repo_state_label(self.state))
                }))
                .child(
                    Button::new("seq-continue").label(t!("repo.banner.continue")).small().primary()
                        .disabled(conflicts > 0 || self.busy.is_some())
                        .on_click(cx.listener(|this, _, _, cx| this.sequence(SequenceStep::Continue, cx))),
                )
                .when(can_skip, |d| {
                    d.child(
                        Button::new("seq-skip").label(t!("repo.banner.skip")).small().ghost()
                            .disabled(self.busy.is_some())
                            .on_click(cx.listener(|this, _, _, cx| this.sequence(SequenceStep::Skip, cx))),
                    )
                })
                .child(
                    Button::new("seq-abort").label(t!("common.cancel")).small().danger()
                        .disabled(self.busy.is_some())
                        .on_click(cx.listener(|this, _, _, cx| this.sequence(SequenceStep::Abort, cx))),
                ),
        )
    }

    fn render_message_bar(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let t = cx.theme();
        // (text, accent color, icon)
        let (text, color, icon) = if let Some(b) = &self.busy {
            (b.to_string(), t.muted_foreground, IconName::Loader)
        } else if let Some(e) = &self.error {
            (e.clone(), t.danger, IconName::CircleX)
        } else if let Some(i) = &self.info {
            (i.clone(), t.success, IconName::CircleCheck)
        } else {
            return None;
        };
        let dismissable = self.busy.is_none();
        let body: gpui::AnyElement = if self.busy.is_some() {
            text.into_any_element()
        } else {
            detail::selectable_text("msg-bar-text", &text, window, cx).into_any_element()
        };
        let t = cx.theme();
        Some(
            h_flex()
                .px_3()
                .py_2()
                .gap_2()
                .flex_none()
                .items_start()
                .border_t_1()
                .border_color(color.opacity(0.5))
                .bg(color.opacity(0.12))
                .text_sm()
                .text_color(t.foreground)
                .child(Icon::new(icon).size_4().text_color(color).flex_none())
                .child(div().id("msg-bar-body").flex_1().max_h(px(120.)).overflow_y_scroll().whitespace_normal().child(body))
                .when(dismissable, |d| {
                    d.child(
                        Button::new("msg-close").label(t!("common.close")).xsmall().ghost().on_click(
                            cx.listener(|this, _, _, cx| {
                                this.error = None;
                                this.info = None;
                                cx.notify();
                            }),
                        ),
                    )
                }),
        )
    }
}

fn load_snapshot(repo: &Repo, full: bool, paths: Option<BTreeSet<PathBuf>>) -> git::Result<Option<Snapshot>> {
    if let Some(paths) = paths {
        // Chỉ file bị .gitignore đổi (build, node_modules...) thì không cần tải lại.
        if !paths.is_empty() && paths.len() <= 500 {
            let rels: Vec<String> = paths
                .iter()
                .filter_map(|p| p.strip_prefix(repo.workdir()).ok())
                .map(|p| p.to_string_lossy().into_owned())
                .collect();
            let ignored = repo.ignored(&rels)?;
            if rels.iter().all(|r| ignored.contains(r)) {
                return Ok(None);
            }
        }
    }
    let status = repo.status()?;
    let state = repo.state();
    let refs = if full {
        Some(RefsSnapshot {
            refs: repo.refs()?,
            remotes: repo.remotes()?,
            stashes: repo.stashes()?,
            worktrees: repo.worktrees()?,
        })
    } else {
        None
    };
    Ok(Some(Snapshot { status, state, refs }))
}

#[derive(Clone, Copy)]
enum RegionKind {
    Sidebar,
    Center,
    Agent,
}

/// Cột trái / cột giữa / panel AI là view riêng có cache: cuộn hay gõ trong trình soạn chỉ vẽ lại trình soạn, không
/// dựng và tính bố cục lại các vùng này. RepoView báo đổi (`cx.notify()`) thì view này vẽ lại theo.
struct RepoRegion {
    repo: WeakEntity<RepoView>,
    kind: RegionKind,
    _obs: Subscription,
}

impl Render for RepoRegion {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let kind = self.kind;
        self.repo
            .update(cx, |rv, cx| match kind {
                RegionKind::Sidebar => rv.render_sidebar(window, cx).into_any_element(),
                RegionKind::Center => rv.render_center(window, cx),
                RegionKind::Agent => rv.render_agent(window, cx),
            })
            .unwrap_or_else(|_| div().into_any_element())
    }
}

impl RepoView {
    fn region(&mut self, kind: RegionKind, cx: &mut Context<Self>) -> AnyView {
        let slot = match kind {
            RegionKind::Sidebar => &mut self.sidebar_region,
            RegionKind::Center => &mut self.center_region,
            RegionKind::Agent => &mut self.agent_region,
        };
        let region = match slot {
            Some(r) => r.clone(),
            None => {
                let repo = cx.entity();
                let r = cx.new(|cx| RepoRegion { repo: repo.downgrade(), kind, _obs: cx.observe(&repo, |_, _, cx| cx.notify()) });
                *slot = Some(r.clone());
                r
            }
        };
        AnyView::from(region).cached(StyleRefinement::default().size_full())
    }

    /// Cột giữa: thanh công cụ, lịch sử + chi tiết, thanh thông báo.
    fn render_center(&mut self, window: &mut Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        let history = self.render_history(window, cx);
        let detail = self.render_detail(window, cx);
        let toolbar = self.render_toolbar(cx);
        let banner = self.render_state_banner(cx);
        let message = self.render_message_bar(window, cx);
        v_flex()
            .size_full()
            .relative()
            .child(toolbar)
            .children(banner)
            // flex_1 + min_h_0 keep the status bar below visible instead of pushed out of the window.
            .child(
                div().flex_1().min_h_0().child(
                    v_resizable("center-split")
                        .child(resizable_panel().size(px(420.)).child(history))
                        .child(resizable_panel().child(detail)),
                ),
            )
            .children(message)
            .into_any_element()
    }
}

impl Render for RepoView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.theme();
        let border = t.border;
        let bg = t.background;
        let sidebar = self.region(RegionKind::Sidebar, cx);
        let center = self.region(RegionKind::Center, cx);
        let overlay = self.render_overlay(window, cx);
        let agent = self.show_agent.then(|| self.region(RegionKind::Agent, cx).into_any_element());
        let (agent_open, agent_running) = (self.show_agent, self.agent.is_running());
        self.editor.update(cx, |e, cx| e.set_agent_state(agent_open, agent_running, cx));
        // Phím Space/Backspace/lên/xuống của tab Thay đổi chỉ chạy khi chính RepoView giữ focus (bấm vào
        // danh sách). Đang gõ ở bất kỳ ô nào (commit, khung AI, tìm kiếm, trình soạn...) thì phím phải đi
        // vào ô nhập: trước đây chỉ chừa ô commit nên gõ trong khung AI bị mất dấu cách, Backspace bỏ file.
        let typing = !self.focus.is_focused(window);

        // Trình soạn là view có cache: RepoView đổi (AI stream, danh sách...) không dựng lại trình soạn.
        let editor = AnyView::from(self.editor.clone()).cached(StyleRefinement::default().size_full());
        let center_visible = self.center_visible();
        // Cột phải: trình soạn, panel AI, hoặc cả hai cạnh nhau (AI bên phải trình soạn).
        let editor_visible = self.show_editor || !center_visible;
        let right_visible = editor_visible || agent.is_some();
        let split_id = match (center_visible, right_visible) {
            (true, true) => "repo-split-3",
            (true, false) => "repo-split-2",
            (false, _) => "repo-split-files",
        };
        // Panel AI mở cùng cột lịch sử: thu cột lịch sử lại, chia đều lịch sử · trình soạn · AI.
        // Id bố cục đổi mỗi lần mở panel (và khi ẩn/hiện trình soạn) để kích thước chia đều được áp lại.
        let (agent, agent_column) = match agent {
            Some(a) if center_visible => (None, Some(a)),
            other => (other, None),
        };
        let equal_split = agent_column.is_some();
        let outer_id: gpui::ElementId = if equal_split {
            (if editor_visible { "repo-split-agent-3" } else { "repo-split-agent-2" }, self.agent_layout_gen).into()
        } else {
            split_id.into()
        };
        let columns = if editor_visible { 3. } else { 2. };
        let column_w = ((window.viewport_size().width.as_f32() - SIDEBAR_WIDTH) / columns).max(AGENT_MIN_WIDTH);
        let view = cx.entity().downgrade();
        let right: Option<gpui::AnyElement> = match (editor_visible, agent) {
            (true, Some(agent)) => Some(
                h_resizable("editor-agent-split")
                    // Kéo xong (nhả chuột): nhớ bề rộng panel AI.
                    .on_resize(move |state, _, cx| {
                        let Some(width) = state.read(cx).sizes().get(1).map(|w| w.as_f32()) else { return };
                        view.update(cx, |this, cx| {
                            this.agent_width = width;
                            cx.emit(RepoViewEvent::AgentWidthChanged(width));
                        })
                        .ok();
                    })
                    .child(resizable_panel().child(editor))
                    .child(
                        resizable_panel()
                            .size(px(self.agent_width))
                            .size_range(px(AGENT_MIN_WIDTH)..px(AGENT_MAX_WIDTH))
                            .child(div().size_full().border_l_1().border_color(border).child(agent)),
                    )
                    .into_any_element(),
            ),
            (false, Some(agent)) => Some(agent),
            (true, None) => Some(editor.into_any_element()),
            (false, None) => None,
        };
        v_flex()
            .key_context(if self.sidebar == SidebarTab::Changes && !typing { "RepoView ChangesPane" } else { "RepoView" })
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::on_refresh))
            .on_action(cx.listener(Self::on_fetch))
            .on_action(cx.listener(Self::on_pull))
            .on_action(cx.listener(Self::on_push))
            .on_action(cx.listener(Self::commit_changes))
            .on_action(cx.listener(Self::on_cancel))
            .on_action(cx.listener(Self::on_toggle_editor))
            .on_action(cx.listener(Self::on_toggle_center))
            .on_action(cx.listener(Self::on_select_all_changes))
            .on_action(cx.listener(Self::on_change_up))
            .on_action(cx.listener(Self::on_change_down))
            .on_action(cx.listener(|this, _: &gpui_component::input::MoveUp, _, cx| {
                if matches!(this.overlay, Overlay::QuickOpen(_)) {
                    this.quick_open_prev(cx);
                }
            }))
            .on_action(cx.listener(|this, _: &gpui_component::input::MoveDown, _, cx| {
                if matches!(this.overlay, Overlay::QuickOpen(_)) {
                    this.quick_open_next(cx);
                }
            }))
            .on_action(cx.listener(Self::on_toggle_stage_selected))
            .on_action(cx.listener(Self::on_discard_selected))
            .on_action(cx.listener(Self::on_stage_all))
            .on_action(cx.listener(Self::on_unstage_all))
            .on_action(cx.listener(Self::on_new_branch))
            .on_action(cx.listener(Self::on_stash_changes))
            .on_action(cx.listener(Self::on_show_files_tab))
            .on_action(cx.listener(Self::on_show_changes_tab))
            .on_action(cx.listener(Self::on_show_git_tab))
            .on_action(cx.listener(Self::on_toggle_agent))
            .on_action(cx.listener(Self::on_new_file))
            .on_action(cx.listener(Self::on_quick_open))
            .on_action(cx.listener(Self::on_find_in_files))
            .on_action(cx.listener(Self::on_goto_line))
            .on_action(cx.listener(Self::on_commit_action))
            .on_action(cx.listener(Self::on_ref_action))
            .on_action(cx.listener(Self::on_file_action))
            .size_full()
            .relative()
            .bg(bg)
            .child(
                h_resizable(outer_id)
                    .child(
                        resizable_panel()
                            .size(px(SIDEBAR_WIDTH))
                            .size_range(px(180.)..px(600.))
                            .child(div().size_full().border_r_1().border_color(border).child(sidebar)),
                    )
                    .when(center_visible, |r| {
                        let panel = resizable_panel().child(center);
                        r.child(if equal_split { panel.size(px(column_w)) } else { panel })
                    })
                    .when_some(right, |r, right| {
                        let panel = resizable_panel()
                            .child(div().size_full().border_l_1().border_color(border).child(right));
                        // Without the middle column the editor takes all the remaining width.
                        r.child(match (center_visible, equal_split) {
                            (true, true) => panel.size(px(column_w)).size_range(px(200.)..px(1600.)),
                            (true, false) => panel.size(px(560.)).size_range(px(280.)..px(1600.)),
                            (false, _) => panel,
                        })
                    })
                    .when_some(agent_column, |r, agent| {
                        r.child(
                            resizable_panel()
                                .size_range(px(AGENT_MIN_WIDTH)..px(1600.))
                                .child(div().size_full().border_l_1().border_color(border).child(agent)),
                        )
                    }),
            )
            .children(overlay)
    }
}
