//! Cột giữa, phần dưới (bản GPUI `repo_view/detail.rs`): thông tin commit + file + diff, diff file đang làm (stage /
//! bỏ theo đoạn), stash, lịch sử một file, blame, xử lý xung đột theo khối, rebase tương tác.

use std::cell::{Cell, RefCell};
use std::path::Path;
use std::time::{Duration, Instant};

use branchpad_core::git::{
    conflict_count, parse_conflicts, resolve, BlameLine, ChangedFile, Commit, CommitDetail, ConflictPart, FileDiff,
    LineKind, LogQuery, Repo, Resolution, TodoAction, TodoItem, WorkingSide,
};
use cpui::{CursorIcon, IconName, Key, Rect, Response, Sizing, Ui};

use crate::buffer::is_word;
use crate::image_view::{self, ImageView};
use crate::repo::{Confirm, Prompt, RepoTab};
use crate::sidebar::split_path;
use crate::style::{self, file_icon, status_color, Pal, SM, XS};
use crate::widgets::{fit, font, font_xs, icon_v, mono_xs, row, row_colors, text_v};
use crate::t;

/// Cỡ chữ đều của khung diff.
const DIFF_FONT: f32 = 13.0;
/// Chữ của dòng diff bắt đầu từ đây (sau hai cột số dòng và dấu +/−).
const TEXT_X: f32 = 108.0;

thread_local! {
    /// Bề rộng một ký tự chữ đều của khung diff, đo lúc vẽ (font đổi thì đổi theo).
    static CHAR_W: Cell<f32> = const { Cell::new(7.8) };
    /// Bề rộng khung diff lần vẽ trước: khung diff mới (chọn file khác, đọc lại diff) xuống dòng theo đó ngay khung
    /// hình đầu, không vẽ một khung dòng dài chưa xuống dòng rồi mới xuống dòng (nháy).
    static LAST_W: Cell<f32> = const { Cell::new(0.0) };
}

/// Một dòng của khung diff.
pub enum Row {
    File(String),
    Hunk { file: usize, hunk: usize, header: String },
    Line { kind: LineKind, old: Option<u32>, new: Option<u32>, text: String },
    Note(String),
}

/// Dòng hiển thị của khung diff: (dòng diff, byte đầu, byte cuối).
type Line = (u32, u32, u32);

/// Vị trí trong diff: (dòng diff, byte trong chữ của dòng).
type At = (usize, usize);

/// Diff đã tách dòng để vẽ. Dòng dài xuống dòng theo bề rộng khung: danh sách chỉ có dòng cao bằng nhau nên mỗi
/// dòng diff tách thành nhiều dòng hiển thị, dựng lại khi số ký tự mỗi dòng đổi.
pub struct DiffView {
    rows: Vec<Row>,
    /// File ảnh (diff git chỉ ghi "binary"): ảnh trước / sau để xem thay cho dòng diff. `None` một bên: file mới
    /// thêm / đã xoá.
    images: Option<(Option<ImageView>, Option<ImageView>)>,
    width: Cell<f32>,
    /// (số ký tự mỗi dòng, các dòng hiển thị).
    wrap: RefCell<(usize, Vec<Line>)>,
    /// Chữ đang bôi đen: (chỗ bắt đầu bấm, chỗ chuột tới).
    sel: Cell<Option<(At, At)>>,
    dragging: Cell<bool>,
    /// Lần bấm trước (lúc, x, y, số lần liền nhau) để nhận bấm đúp / bấm ba lần.
    last_click: Cell<Option<(Instant, f32, f32, u32)>>,
}

impl DiffView {
    pub fn new(diffs: &[FileDiff]) -> Self {
        let mut rows = Vec::new();
        for (f, d) in diffs.iter().enumerate() {
            // Như bản GPUI: tên file khi diff có nhiều file, và luôn hiện "cũ → mới" khi đổi tên.
            match (&d.old_path, &d.new_path) {
                (Some(o), Some(n)) if o != n => rows.push(Row::File(format!("{o} → {n}"))),
                _ if diffs.len() > 1 => rows.push(Row::File(d.path().to_string())),
                _ => {}
            }
            if d.binary {
                rows.push(Row::Note(t!("detail.binary").into()));
            }
            for (h, hunk) in d.hunks.iter().enumerate() {
                rows.push(Row::Hunk { file: f, hunk: h, header: hunk.header.clone() });
                for l in &hunk.lines {
                    rows.push(Row::Line { kind: l.kind, old: l.old_no, new: l.new_no, text: l.text.replace('\t', "    ") });
                }
            }
        }
        if rows.is_empty() {
            rows.push(Row::Note(t!("detail.empty.no_changes").into()));
        }
        Self {
            rows,
            images: None,
            width: Cell::new(0.0),
            wrap: RefCell::new((usize::MAX, Vec::new())),
            sel: Cell::new(None),
            dragging: Cell::new(false),
            last_click: Cell::new(None),
        }
    }

    /// Chữ của dòng diff `i` (tên file, đầu đoạn, ghi chú không chọn được: rỗng).
    fn line_text(&self, i: usize) -> &str {
        match self.rows.get(i) {
            Some(Row::Line { text, .. }) => text,
            _ => "",
        }
    }

    /// Vùng đang bôi đen theo thứ tự trên xuống; `None` khi rỗng.
    fn selection(&self) -> Option<(At, At)> {
        let (a, b) = self.sel.get()?;
        (a != b).then(|| (a.min(b), a.max(b)))
    }

    /// Chữ đang bôi đen: chỉ nội dung code, không có số dòng, dấu +/− và dòng đầu đoạn.
    fn selected_text(&self) -> Option<String> {
        let (a, b) = self.selection()?;
        let mut out: Vec<&str> = Vec::new();
        for i in a.0..=b.0 {
            let Row::Line { text, .. } = &self.rows[i] else { continue };
            let from = if i == a.0 { a.1 } else { 0 };
            let to = if i == b.0 { b.1 } else { text.len() };
            out.push(&text[from..to]);
        }
        Some(out.join("\n")).filter(|t| !t.is_empty())
    }

    fn select_all(&self) {
        let last = self.rows.len() - 1;
        self.sel.set(Some(((0, 0), (last, self.line_text(last).len()))));
    }

    /// Bấm chuột ở `at`: một lần đặt chỗ bắt đầu (Shift thì nới vùng đang chọn), hai lần chọn từ, ba lần cả dòng.
    fn press(&self, at: At, (x, y): (f32, f32), shift: bool) {
        let now = Instant::now();
        let clicks = match self.last_click.get() {
            Some((t, px, py, n)) if now - t < Duration::from_millis(400) && (px - x).abs() < 4.0 && (py - y).abs() < 4.0 => n + 1,
            _ => 1,
        };
        self.last_click.set(Some((now, x, y, clicks)));
        self.dragging.set(clicks == 1);
        let text = self.line_text(at.0);
        self.sel.set(Some(match clicks {
            1 => (self.sel.get().filter(|_| shift).map_or(at, |s| s.0), at),
            2 => {
                let (before, after) = text.split_at(at.1);
                let a = before.trim_end_matches(is_word).len();
                let b = text.len() - after.trim_start_matches(is_word).len();
                ((at.0, a), (at.0, b))
            }
            _ => ((at.0, 0), (at.0, text.len())),
        }));
    }

    /// Diff một file ảnh nhị phân: đọc bản trước (`old`, theo đường dẫn cũ) và bản sau (`new`, đường dẫn mới) để
    /// hiện ảnh. File không phải ảnh, hoặc diff là chữ (SVG đổi nội dung) thì như `new`.
    pub fn with_images(diffs: &[FileDiff], old: impl Fn(&str) -> Option<Vec<u8>>, new: impl Fn(&str) -> Option<Vec<u8>>) -> Self {
        let mut view = Self::new(diffs);
        if let [d] = diffs {
            if d.binary && image_view::is_image(Path::new(d.path())) {
                let load = |p: &Option<String>, read: &dyn Fn(&str) -> Option<Vec<u8>>| {
                    let p = p.as_deref()?;
                    Some(ImageView::from_bytes(Path::new(p), &read(p)?))
                };
                let pair = (load(&d.old_path, &old), load(&d.new_path, &new));
                if pair.0.is_some() || pair.1.is_some() {
                    view.images = Some(pair);
                }
            }
        }
        view
    }

    /// Dòng hiển thị khi mỗi dòng chứa được `cols` ký tự.
    fn wrapped(&self, cols: usize) -> std::cell::Ref<'_, (usize, Vec<Line>)> {
        if self.wrap.borrow().0 != cols {
            *self.wrap.borrow_mut() = (cols, wrap_rows(&self.rows, cols));
        }
        self.wrap.borrow()
    }
}

fn wrap_rows(rows: &[Row], cols: usize) -> Vec<Line> {
    let mut out = Vec::with_capacity(rows.len());
    for (i, r) in rows.iter().enumerate() {
        let Row::Line { text, .. } = r else {
            out.push((i as u32, 0, 0));
            continue;
        };
        let mut start = 0;
        let mut n = 0;
        for (b, _) in text.char_indices() {
            if n == cols {
                out.push((i as u32, start as u32, b as u32));
                start = b;
                n = 0;
            }
            n += 1;
        }
        out.push((i as u32, start as u32, text.len() as u32));
    }
    out
}

/// Khung xử lý xung đột của một file: các khối, lựa chọn cho từng khối.
pub struct ConflictView {
    pub path: String,
    parts: Vec<ConflictPart>,
    choices: Vec<Option<Resolution>>,
}

pub enum Detail {
    None,
    /// Đang đọc ở luồng nền: `key` để nhận đúng kết quả (người dùng chọn cái khác thì kết quả cũ bị bỏ).
    Loading { key: String, text: String },
    Working { path: String, side: WorkingSide, diffs: Vec<FileDiff>, diff: DiffView },
    /// `diff = None`: đang đọc diff của file đang chọn.
    Commit { info: CommitDetail, files: Vec<ChangedFile>, selected: Option<String>, diff: Option<DiffView> },
    Stash { name: String, files: Vec<ChangedFile>, selected: Option<String>, diff: Option<DiffView> },
    FileHistory { path: String, commits: Vec<Commit> },
    Blame { path: String, lines: Vec<BlameLine> },
    Conflict(ConflictView),
    /// Rebase tương tác các commit sau `base` (cũ ở trên).
    Rebase { base: String, items: Vec<TodoItem> },
    Error(String),
}

/// Kết quả đọc ở luồng nền cho khung chi tiết.
pub enum Loaded {
    /// Cả khung, thay cho `Detail::Loading` cùng khoá.
    View { key: String, view: Detail },
    /// Diff một file của commit / stash `owner`.
    Diff { owner: String, path: String, diff: DiffView },
}

impl Detail {
    /// Diff file đang làm; file còn xung đột thì mở khung xử lý xung đột.
    pub fn working(repo: &Repo, path: String, side: WorkingSide) -> Self {
        if side == WorkingSide::Unstaged && repo.is_unmerged(&path).unwrap_or(false) {
            return Detail::conflict(repo, path);
        }
        match repo.working_diff(&path, side) {
            Ok(diffs) => {
                let disk = |p: &str| std::fs::read(repo.workdir().join(p)).ok();
                let index = |p: &str| repo.show_file("", p).ok();
                let diff = match side {
                    WorkingSide::Unstaged => DiffView::with_images(&diffs, index, disk),
                    WorkingSide::Staged => DiffView::with_images(&diffs, |p| repo.show_file("HEAD", p).ok(), index),
                    WorkingSide::Untracked => DiffView::with_images(&diffs, |_| None, disk),
                };
                Detail::Working { path, side, diffs, diff }
            }
            Err(e) => Detail::Error(e.to_string()),
        }
    }

    fn conflict(repo: &Repo, path: String) -> Self {
        match std::fs::read_to_string(repo.workdir().join(&path)) {
            Ok(text) => {
                let parts = parse_conflicts(&text);
                let choices = vec![None; conflict_count(&parts)];
                Detail::Conflict(ConflictView { path, parts, choices })
            }
            Err(e) => Detail::Error(t!("detail.err.read", path = path, e = e)),
        }
    }

    /// Thông tin commit, danh sách file và diff file đầu (chạy ở luồng nền).
    fn commit(repo: &Repo, id: &str) -> Self {
        let info = match repo.commit_detail(id) {
            Ok(i) => i,
            Err(e) => return Detail::Error(e.to_string()),
        };
        let files = repo.commit_files(id, info.parents.first().map(String::as_str)).unwrap_or_default();
        let selected = files.first().map(|f| f.path.clone());
        let parent = info.parents.first().map(String::as_str);
        let diff = selected.as_ref().map(|p| commit_view(repo, id, parent, p));
        Detail::Commit { info, files, selected, diff }
    }

    pub fn stash(repo: &Repo, name: String) -> Self {
        let files = repo.stash_files(&name).unwrap_or_default();
        let selected = files.first().map(|f| f.path.clone());
        let diff = selected.as_ref().map(|p| stash_view(repo, &name, p));
        Detail::Stash { name, files, selected, diff }
    }

    pub fn file_history(repo: &Repo, path: String) -> Self {
        let q = LogQuery { skip: 0, limit: 500, path: Some(path.clone()), ..Default::default() };
        match repo.log(&q) {
            Ok(commits) => Detail::FileHistory { path, commits },
            Err(e) => Detail::Error(e.to_string()),
        }
    }

    pub fn blame(repo: &Repo, path: String) -> Self {
        match repo.blame(&path, None) {
            Ok(lines) => Detail::Blame { path, lines },
            Err(e) => Detail::Error(e.to_string()),
        }
    }

    /// Các commit sau `base` trên nhánh hiện tại để rebase tương tác (chạy ở luồng nền).
    fn rebase(repo: &Repo, base: String) -> Self {
        match repo.rebase_items(Some(&base)) {
            Ok(items) if items.is_empty() => Detail::Error(t!("commands.error.no_commits_after").into()),
            Ok(items) => Detail::Rebase { base, items },
            Err(e) => Detail::Error(e.to_string()),
        }
    }

    pub fn working_key(&self) -> Option<(String, WorkingSide)> {
        match self {
            Detail::Working { path, side, .. } => Some((path.clone(), *side)),
            _ => None,
        }
    }

    /// Đọc lại diff file đang làm (file đổi trên đĩa, AI đang sửa…). Diff không đổi thì giữ nguyên khung; đổi thì
    /// khung mới nhận bề rộng của khung cũ, không thì khung hình đầu vẽ dòng dài chưa xuống dòng rồi khung sau mới
    /// xuống dòng: khung diff nháy mỗi lần AI ghi file.
    pub fn refresh_working(&mut self, repo: &Repo) {
        let Some((path, side)) = self.working_key() else { return };
        let fresh = Detail::working(repo, path, side);
        if let (Detail::Working { diffs: old, diff: old_view, .. }, Detail::Working { diffs: new, diff: new_view, .. }) = (&*self, &fresh) {
            if old == new {
                return;
            }
            new_view.width.set(old_view.width.get());
        }
        *self = fresh;
    }
}

/// Việc chọn trong khung chi tiết.
enum Act {
    SelectFile(String),
    Hunk(usize, usize, bool),
    OpenFile(String),
    Stage(String),
    Unstage(String),
    Discard(String, bool),
    History(String),
    Blame(String),
    Stash(&'static str, String),
    Reveal(String),
    Pick(usize, Resolution),
    TakeSide(bool),
    SaveConflict,
    RebaseCycle(usize),
    RebaseMove(usize, usize),
    RebaseStart,
    Close,
}

impl RepoTab {
    /// Chọn commit: đọc thông tin + diff ở luồng nền, khung hiện "Loading…" trong lúc chờ.
    pub fn show_commit(&mut self, id: String) {
        self.history.selected = Some(id.clone());
        if matches!(&self.detail, Detail::Commit { info, .. } if info.id == id) {
            return;
        }
        self.load_view(id.clone(), t!("detail.loading"), move |r| Detail::commit(r, &id));
    }

    /// Cuộn lịch sử tới commit và chọn nó (bấm nhánh / tag ở cột trái, dòng blame, lịch sử file).
    pub fn reveal_commit(&mut self, id: &str) {
        self.history.reveal(&self.repo, id);
        self.show_commit(id.to_string());
    }

    /// Mở khung rebase tương tác các commit sau `base`.
    pub fn start_interactive_rebase(&mut self, base: String) {
        if self.status.branch.is_none() {
            self.note(t!("commands.error.rebase_needs_branch"), true);
            return;
        }
        self.load_view(format!("rebase:{base}"), t!("commands.busy.read_commits"), move |r| Detail::rebase(r, base));
    }

    fn load_view(&mut self, key: String, text: &str, f: impl FnOnce(&Repo) -> Detail + Send + 'static) {
        self.detail = Detail::Loading { key: key.clone(), text: text.into() };
        self.detail_loader.spawn(&self.repo, move |r| Loaded::View { key, view: f(r) });
    }

    fn select_file(&mut self, path: String) {
        type Job = Box<dyn FnOnce(&Repo) -> DiffView + Send>;
        let (owner, job): (String, Job) = match &mut self.detail {
            Detail::Commit { info, selected, diff, .. } => {
                *selected = Some(path.clone());
                *diff = None;
                let (id, parent, p) = (info.id.clone(), info.parents.first().cloned(), path.clone());
                (info.id.clone(), Box::new(move |r| commit_view(r, &id, parent.as_deref(), &p)))
            }
            Detail::Stash { name, selected, diff, .. } => {
                *selected = Some(path.clone());
                *diff = None;
                let (n, p) = (name.clone(), path.clone());
                (name.clone(), Box::new(move |r| stash_view(r, &n, &p)))
            }
            _ => return,
        };
        self.detail_loader.spawn(&self.repo, move |r| Loaded::Diff { owner, path, diff: job(r) });
    }

    /// Nhận kết quả đọc ở luồng nền; kết quả không còn khớp khung đang xem thì bỏ.
    pub fn poll_detail(&mut self) {
        for l in self.detail_loader.results() {
            match l {
                Loaded::View { key, view } => {
                    if matches!(&self.detail, Detail::Loading { key: k, .. } if *k == key) {
                        self.detail = view;
                    }
                }
                Loaded::Diff { owner, path, diff: d } => match &mut self.detail {
                    Detail::Commit { info, selected, diff, .. } if info.id == owner && selected.as_ref() == Some(&path) => *diff = Some(d),
                    Detail::Stash { name, selected, diff, .. } if *name == owner && selected.as_ref() == Some(&path) => *diff = Some(d),
                    _ => {}
                },
            }
        }
    }

    pub fn detail_view(&mut self, ui: &mut Ui<'_>) {
        let p = style::pal(ui);
        let mut acts: Vec<Act> = Vec::new();
        let now = branchpad_core::now_unix();
        let busy = self.jobs.busy.is_some();
        match &self.detail {
            Detail::None => {
                ui.column().fill().items_center().justify_center().children(|ui| {
                    ui.text(t!("detail.empty.select")).muted().text_size(SM);
                });
            }
            Detail::Loading { text, .. } => loading(ui, text),
            Detail::Error(e) => {
                ui.column().fill().p(16).children(|ui| {
                    ui.text(e.as_str()).text_color(p.danger).text_size(SM).selectable();
                });
            }
            Detail::Working { path, side, diff, .. } => {
                let side = *side;
                let label = match side {
                    WorkingSide::Unstaged => t!("detail.side.unstaged"),
                    WorkingSide::Staged => t!("detail.side.staged"),
                    WorkingSide::Untracked => t!("detail.side.untracked"),
                };
                ui.row().w_fill().h(34).px(8).gap(6).items_center().children(|ui| {
                    let (ic, c) = file_icon(split_path(path).0);
                    ui.icon(ic).size(16).text_color(c);
                    ui.text(path.as_str()).text_size(SM).font_bold().truncate();
                    ui.text(label).text_size(XS).muted();
                    ui.spacer();
                    if side == WorkingSide::Staged {
                        if ui.button(t!("detail.file.unstage")).small().ghost().clicked() {
                            acts.push(Act::Unstage(path.clone()));
                        }
                    } else {
                        if ui.button(t!("sidebar.tip.stage")).small().ghost().clicked() {
                            acts.push(Act::Stage(path.clone()));
                        }
                        if ui.button(t!("detail.file.discard")).small().ghost().clicked() {
                            acts.push(Act::Discard(path.clone(), side == WorkingSide::Untracked));
                        }
                    }
                    if ui.button(t!("detail.file.open")).small().ghost().clicked() {
                        acts.push(Act::OpenFile(path.clone()));
                    }
                    if side != WorkingSide::Untracked {
                        if ui.button(t!("detail.file.history")).small().ghost().clicked() {
                            acts.push(Act::History(path.clone()));
                        }
                        if ui.button(t!("sidebar.file_menu.blame")).small().ghost().clicked() {
                            acts.push(Act::Blame(path.clone()));
                        }
                    }
                });
                ui.separator();
                diff_list(ui, &p, diff, Some(side), &mut acts);
            }
            Detail::Commit { info, files, selected, diff } => {
                ui.scroll().w_fill().max_h(160).p(8).gap(6).children(|ui| {
                    let when = crate::i18n::relative_time(info.author_time, now);
                    let merge = if info.parents.len() > 1 { " (merge)" } else { "" };
                    ui.rich_text::<()>(|t| {
                        t.code(&info.id);
                        t.text(format_args!("  {} <{}> · {when}{merge}", info.author, info.email));
                    })
                    .text_size(XS)
                    .muted()
                    .selectable();
                    ui.column().w_fill().p(8).rounded_md().bg(p.card.alpha(0.6)).children(|ui| {
                        ui.text(info.message.trim_end()).text_size(SM).selectable();
                    });
                });
                ui.separator();
                files_and_diff(ui, &p, files, selected, diff.as_ref(), &mut acts);
            }
            Detail::Stash { name, files, selected, diff } => {
                // Như bản GPUI: "stash@{n}: lời nhắn".
                let message = self.stashes.iter().find(|s| s.name == *name).map(|s| s.message.as_str()).unwrap_or_default();
                ui.row().w_fill().h(34).px(8).gap(6).items_center().children(|ui| {
                    ui.icon(IconName::Archive).size(16);
                    ui.text(format_args!("{name}: {message}")).text_size(SM).font_bold().truncate().w_fill();
                    if ui.button(t!("detail.stash.apply")).small().ghost().clicked() {
                        acts.push(Act::Stash("stash_apply", name.clone()));
                    }
                    if ui.button("Pop").small().ghost().clicked() {
                        acts.push(Act::Stash("stash_pop", name.clone()));
                    }
                    if ui.button(t!("detail.stash.drop")).small().ghost().clicked() {
                        acts.push(Act::Stash("stash_drop", name.clone()));
                    }
                });
                ui.separator();
                files_and_diff(ui, &p, files, selected, diff.as_ref(), &mut acts);
            }
            Detail::FileHistory { path, commits } => {
                ui.row().w_fill().h(34).px(8).items_center().children(|ui| {
                    ui.text(t!("detail.history.title", path = path, n = commits.len())).text_size(SM).font_bold().truncate();
                });
                ui.separator();
                ui.list(commits.len()).row_height(style::row_h()).fill().show(|ui, i| {
                    let c = &commits[i];
                    let when = crate::i18n::relative_time(c.time, now);
                    let r = row(ui, ("fh", &c.id), style::row_h(), false, &p, |pt, _| {
                        let (w, h) = pt.size();
                        text_v(pt, mono_xs(), 8.0, h, c.short_id(), p.muted);
                        let s = fit(pt, font(), &c.summary, w - 72.0 - 250.0);
                        text_v(pt, font(), 72.0, h, &s, p.fg);
                        let a = fit(pt, font_xs(), &c.author, 140.0);
                        text_v(pt, font_xs(), w - 250.0, h, &a, p.muted);
                        text_v(pt, font_xs(), w - 100.0, h, &when, p.muted);
                    });
                    if r.clicked() {
                        acts.push(Act::Reveal(c.id.clone()));
                    }
                });
            }
            Detail::Blame { path, lines } => blame_view(ui, &p, path, lines, now, &mut acts),
            Detail::Conflict(v) => conflict_view(ui, &p, v, busy, &mut acts),
            Detail::Rebase { base, items } => rebase_view(ui, &p, base, items, busy, &mut acts),
        }
        for a in acts {
            self.detail_act(a);
        }
    }

    fn detail_act(&mut self, a: Act) {
        match a {
            Act::SelectFile(path) => self.select_file(path),
            Act::Hunk(file, hunk, true) => self.confirm = Some((Confirm::DiscardHunk(file, hunk), false)),
            Act::Hunk(file, hunk, _) => {
                let Detail::Working { diffs, side, path, .. } = &self.detail else { return };
                let (side, path) = (*side, path.clone());
                let r = match side {
                    WorkingSide::Staged => self.repo.unstage_hunk(&diffs[file], hunk),
                    _ => self.repo.stage_hunk(&diffs[file], hunk),
                };
                if let Err(e) = r {
                    self.note(e.to_string(), true);
                }
                self.after_index_change();
                // File mới vừa stage một đoạn: không còn "chưa theo dõi", xem phần chưa stage (hoặc đã stage nếu hết).
                if side == WorkingSide::Untracked {
                    self.detail = Detail::working(&self.repo, path.clone(), WorkingSide::Unstaged);
                    if matches!(&self.detail, Detail::Working { diffs, .. } if diffs.is_empty()) {
                        self.detail = Detail::working(&self.repo, path, WorkingSide::Staged);
                    }
                }
            }
            // File trong commit / stash: mở bản ở đó (chỉ đọc), như bản GPUI.
            Act::OpenFile(path) => match &self.detail {
                Detail::Commit { info, .. } => self.open_revision(&info.id.clone(), &path),
                Detail::Stash { name, .. } => self.open_revision(&name.clone(), &path),
                _ => {
                    let abs = self.repo.workdir().join(path);
                    self.open_in_editor(&abs);
                }
            },
            Act::Stage(p) => self.stage(vec![p]),
            Act::Unstage(p) => self.unstage(vec![p]),
            Act::Discard(p, u) => self.confirm = Some((Confirm::Discard(vec![p], usize::from(u)), false)),
            Act::History(p) => self.detail = Detail::file_history(&self.repo, p),
            Act::Blame(p) => self.detail = Detail::blame(&self.repo, p),
            Act::Stash(k, n) => {
                if k != "stash_apply" {
                    self.detail = Detail::None;
                }
                self.ref_action(k, n);
            }
            Act::Reveal(id) => self.reveal_commit(&id),
            Act::Pick(i, r) => {
                if let Detail::Conflict(v) = &mut self.detail {
                    if let Some(c) = v.choices.get_mut(i) {
                        // Bấm lại lựa chọn đang chọn thì bỏ chọn.
                        *c = if *c == Some(r) { None } else { Some(r) };
                    }
                }
            }
            Act::TakeSide(theirs) => {
                let Detail::Conflict(v) = &self.detail else { return };
                let path = v.path.clone();
                self.detail = Detail::None;
                self.git(t!("detail.busy.apply_choice").into(), t!("detail.done.conflict_resolved").into(), move |r| {
                    r.checkout_side(&path, theirs)?;
                    r.mark_resolved(&path)
                });
            }
            Act::SaveConflict => {
                let Detail::Conflict(v) = &self.detail else { return };
                let path = v.path.clone();
                if let Err(e) = std::fs::write(self.repo.workdir().join(&path), resolve(&v.parts, &v.choices)) {
                    self.note(t!("detail.err.save", path = path, e = e), true);
                    return;
                }
                self.detail = Detail::None;
                let done = t!("detail.done.conflict_path", path = path);
                self.git(t!("detail.busy.mark_resolved").into(), done, move |r| r.mark_resolved(&path));
            }
            Act::RebaseCycle(i) => {
                let Detail::Rebase { items, .. } = &mut self.detail else { return };
                let Some(item) = items.get_mut(i) else { return };
                item.action = item.action.next();
                if item.action == TodoAction::Reword {
                    let initial = item.message.clone().unwrap_or_else(|| item.summary.clone());
                    self.prompt = Some((Prompt::Reword(i), initial, false));
                }
            }
            Act::RebaseMove(i, j) => {
                if let Detail::Rebase { items, .. } = &mut self.detail {
                    if j < items.len() {
                        items.swap(i, j);
                    }
                }
            }
            Act::RebaseStart => {
                let Detail::Rebase { base, items } = std::mem::replace(&mut self.detail, Detail::None) else { return };
                self.git(t!("detail.busy.rebase").into(), t!("detail.done.rebase").into(), move |r| r.rebase_interactive(Some(&base), &items));
            }
            Act::Close => self.detail = Detail::None,
        }
    }

    /// Lời nhắn mới cho commit thứ `i` của khung rebase (hộp "Reword").
    pub fn set_reword(&mut self, i: usize, message: String) {
        if let Detail::Rebase { items, .. } = &mut self.detail {
            if let Some(item) = items.get_mut(i) {
                item.message = Some(message);
                item.action = TodoAction::Reword;
            }
        }
    }
}

/// Diff một file của commit `id` (so với `parent`, commit đầu thì so với cây rỗng), kèm ảnh trước / sau.
fn commit_view(repo: &Repo, id: &str, parent: Option<&str>, path: &str) -> DiffView {
    let diffs = repo.commit_diff(id, parent, path).unwrap_or_default();
    DiffView::with_images(&diffs, |p| parent.and_then(|b| repo.show_file(b, p).ok()), |p| repo.show_file(id, p).ok())
}

/// Diff một file của stash `name` (so với commit gốc `name^1`), kèm ảnh trước / sau.
fn stash_view(repo: &Repo, name: &str, path: &str) -> DiffView {
    let diffs = repo.stash_diff(name, path).unwrap_or_default();
    DiffView::with_images(&diffs, |p| repo.show_file(&format!("{name}^1"), p).ok(), |p| repo.show_file(name, p).ok())
}

/// Ảnh trước / sau cạnh nhau (một bên khi file mới thêm / đã xoá), dưới mỗi ảnh ghi loại · cỡ · dung lượng.
fn image_compare(ui: &mut Ui<'_>, p: &Pal, old: Option<&ImageView>, new: Option<&ImageView>) {
    let both = old.is_some() && new.is_some();
    ui.row().fill().children(|ui| {
        for (i, (img, label)) in [(old, t!("detail.image.before")), (new, t!("detail.image.after"))].into_iter().enumerate() {
            let Some(img) = img else { continue };
            if both && i == 1 {
                ui.column().w(1).h_fill().bg(p.border).children(|_| {});
            }
            ui.column().w_fill().h_fill().children(|ui| {
                ui.row().w_fill().h(style::row_h()).px(12).gap(8).items_center().children(|ui| {
                    if both {
                        ui.text(label).text_size(XS).font_bold().text_color(if i == 0 { p.danger } else { p.success });
                    }
                    ui.spacer();
                    ui.text(img.status()).text_size(XS).muted();
                });
                img.show(ui);
            });
        }
    });
}

/// Vòng xoay + chữ giữa khung trong lúc đọc.
pub fn loading(ui: &mut Ui<'_>, text: &str) {
    ui.column().fill().items_center().justify_center().gap(8).children(|ui| {
        ui.spinner().size(18);
        ui.text(text).muted().text_size(SM);
    });
}

/// Đầu khung cao 34: chữ bên trái, nút bên phải.
fn header(ui: &mut Ui<'_>, text: &str, buttons: impl FnOnce(&mut Ui<'_>)) {
    ui.row().w_fill().h(34).px(8).gap(6).items_center().children(|ui| {
        ui.text(text).text_size(SM).font_bold().truncate().w_fill();
        buttons(ui);
    });
    ui.separator();
}

/// Blame (bản GPUI): dòng đầu mỗi đoạn cùng commit ghi mã, tác giả, thời gian, tóm tắt; bấm dòng thì nhảy tới
/// commit trong lịch sử (dòng chưa commit `0000000` thì không).
fn blame_view(ui: &mut Ui<'_>, p: &Pal, path: &str, lines: &[BlameLine], now: i64, acts: &mut Vec<Act>) {
    header(ui, &format!("Blame: {path}"), |_| {});
    let mono = style::mono(XS);
    ui.list(lines.len()).row_height(20).fill().show(|ui, i| {
        let l = &lines[i];
        let first = i == 0 || lines[i - 1].commit != l.commit;
        let r = ui.canvas(Sizing::FILL, 20).paint(|pt| {
            let (w, h) = pt.size();
            if first {
                pt.rect(Rect::new(0.0, 0.0, w, 1.0), p.border.alpha(0.5));
                let when = crate::i18n::relative_time(l.time, now);
                let info = format!("{} {} · {} · {}", &l.commit[..l.commit.len().min(7)], l.author, when, l.summary);
                let s = fit(pt, mono, &info, 290.0);
                text_v(pt, mono, 6.0, h, &s, p.muted);
            }
            let n = l.line_no.to_string();
            let nw = pt.measure(mono, &n);
            text_v(pt, mono, 300.0 + 40.0 - nw, h, &n, p.muted);
            text_v(pt, mono, 352.0, h, &l.text.replace('\t', "    "), p.fg);
        });
        if r.clicked() && !l.commit.starts_with("0000000") {
            acts.push(Act::Reveal(l.commit.clone()));
        }
    });
}

/// Xử lý xung đột theo khối (bản GPUI `detail.rs:583`): mỗi khối chọn Ours / Theirs / Both / Both (theirs trước),
/// hoặc lấy cả file một phía; lưu xong thì đánh dấu đã xử lý (stage).
fn conflict_view(ui: &mut Ui<'_>, p: &Pal, v: &ConflictView, busy: bool, acts: &mut Vec<Act>) {
    let total = v.choices.len();
    let chosen = v.choices.iter().filter(|c| c.is_some()).count();
    header(ui, &t!("detail.conflict.header", path = v.path, chosen = chosen, total = total), |ui| {
        if ui.button(t!("detail.conflict.ours_all")).small().ghost().disabled(busy).clicked() {
            acts.push(Act::TakeSide(false));
        }
        if ui.button(t!("detail.conflict.theirs_all")).small().ghost().disabled(busy).clicked() {
            acts.push(Act::TakeSide(true));
        }
        if ui.button(t!("detail.conflict.open_editor")).small().ghost().clicked() {
            acts.push(Act::OpenFile(v.path.clone()));
        }
        let label = if total == 0 { t!("detail.conflict.mark_resolved") } else { t!("detail.conflict.save_mark_resolved") };
        if ui.button(label).small().primary().disabled(chosen < total || busy).clicked() {
            acts.push(Act::SaveConflict);
        }
    });
    let code = |s: &str| s.trim_end_matches('\n').replace('\t', "    ");
    ui.scroll().w_fill().h_fill().py(4).children(|ui| {
        let mut ci = 0;
        for part in &v.parts {
            match part {
                ConflictPart::Common(text) => {
                    // Đoạn chung dài: giữ 3 dòng đầu và 3 dòng cuối quanh khối.
                    let lines: Vec<&str> = text.lines().collect();
                    let shown = if lines.len() > 8 {
                        let gap = t!("detail.conflict.unchanged_lines", n = lines.len() - 6);
                        [lines[..3].join("\n"), gap, lines[lines.len() - 3..].join("\n")].join("\n")
                    } else {
                        lines.join("\n")
                    };
                    ui.column().w_fill().px(8).children(|ui| {
                        ui.text(code(&shown)).mono().text_size(XS).muted();
                    });
                }
                ConflictPart::Conflict(b) => {
                    let idx = ci;
                    ci += 1;
                    let choice = v.choices[idx];
                    let border = if choice.is_some() { p.success } else { p.warning };
                    ui.column().w_fill().px(8).py(4).children(|ui| {
                        ui.column().w_fill().p(1).rounded_md().border(1, border).children(|ui| {
                            ui.row().w_fill().px(8).py(2).gap(4).items_center().bg(p.card).children(|ui| {
                                ui.text(t!("detail.conflict.block", n = idx + 1)).text_size(XS).w_fill();
                                for (label, r) in [
                                    (t!("detail.conflict.ours"), Resolution::Ours),
                                    (t!("detail.conflict.theirs"), Resolution::Theirs),
                                    (t!("detail.conflict.both"), Resolution::OursThenTheirs),
                                    (t!("detail.conflict.both_rev"), Resolution::TheirsThenOurs),
                                ] {
                                    let btn = ui.button(label).small();
                                    let btn = if choice == Some(r) { btn.primary() } else { btn.ghost() };
                                    if btn.clicked() {
                                        acts.push(Act::Pick(idx, r));
                                    }
                                }
                            });
                            // Phía không được chọn mờ đi.
                            let side = |ui: &mut Ui<'_>, label: String, text: &str, color: cpui::Color, dim: bool| {
                                ui.column().w_fill().px(8).py(4).bg(color.alpha(if dim { 0.05 } else { 0.15 })).children(|ui| {
                                    ui.text(label).text_size(XS).muted();
                                    ui.text(code(text)).mono().text_size(XS).text_color(if dim { p.muted } else { p.fg });
                                });
                            };
                            side(ui, t!("detail.conflict.ours_label", label = b.ours_label), &b.ours, p.success, choice == Some(Resolution::Theirs));
                            if let Some(base) = &b.base {
                                side(ui, t!("detail.conflict.base_label", label = b.base_label), base, p.muted, true);
                            }
                            side(ui, t!("detail.conflict.theirs_label", label = b.theirs_label), &b.theirs, p.info, choice == Some(Resolution::Ours));
                        });
                    });
                }
            }
        }
    });
}

/// Rebase tương tác (bản GPUI `detail.rs:883`): mỗi commit một dòng, bấm nhãn để đổi Pick → Reword → Squash →
/// Fixup → Drop, ↑ ↓ đổi thứ tự, Start rebase chạy ở nền.
fn rebase_view(ui: &mut Ui<'_>, p: &Pal, base: &str, items: &[TodoItem], busy: bool, acts: &mut Vec<Act>) {
    let n = items.len();
    header(ui, &t!("detail.rebase.title", n = n, base = &base[..base.len().min(8)]), |ui| {
        if ui.button(t!("detail.cancel")).small().ghost().clicked() {
            acts.push(Act::Close);
        }
        if ui.button(t!("detail.rebase.start")).small().primary().disabled(n == 0 || busy).clicked() {
            acts.push(Act::RebaseStart);
        }
    });
    ui.list(n).row_height(style::row_h() + 4.0).fill().show(|ui, i| {
        let item = &items[i];
        let dropped = item.action == TodoAction::Drop;
        ui.row().w_fill().h(style::row_h() + 4.0).px(8).gap(6).items_center().children(|ui| {
            let b = ui.button(crate::i18n::todo_action_label(item.action)).small().outline().w(72).tooltip(t!("detail.rebase.action_tooltip"));
            if b.clicked() {
                acts.push(Act::RebaseCycle(i));
            }
            ui.text(&item.id[..item.id.len().min(7)]).mono().text_size(XS).muted();
            let summary = item.message.as_deref().and_then(|m| m.lines().next()).unwrap_or(&item.summary);
            ui.text(summary).text_size(SM).truncate().w_fill().text_color(if dropped { p.muted.alpha(0.6) } else { p.fg });
            if ui.button("↑").small().ghost().disabled(i == 0).clicked() {
                acts.push(Act::RebaseMove(i, i.wrapping_sub(1)));
            }
            if ui.button("↓").small().ghost().disabled(i + 1 >= n).clicked() {
                acts.push(Act::RebaseMove(i, i + 1));
            }
        });
    });
}

/// Danh sách file (280 px, viền phải) cạnh khung diff.
fn files_and_diff(ui: &mut Ui<'_>, p: &Pal, files: &[ChangedFile], selected: &Option<String>, diff: Option<&DiffView>, acts: &mut Vec<Act>) {
    ui.row().w_fill().h_fill().children(|ui| {
        ui.column().w(280).h_fill().children(|ui| {
            ui.list(files.len()).row_height(style::row_h()).fill().show(|ui, i| {
                let f = &files[i];
                let sel = selected.as_deref() == Some(f.path.as_str());
                let (name, dir) = split_path(&f.path);
                let r = row(ui, ("df", &f.path), style::row_h(), sel, p, |pt, _| {
                    let (w, h) = pt.size();
                    let (fg, muted) = row_colors(p, sel);
                    text_v(pt, font_xs().bold(), 8.0, h, &f.status.to_string(), status_color(f.status, p));
                    let (ic, c) = file_icon(name);
                    icon_v(pt, ic, 22.0, h, 16.0, c);
                    let nm = fit(pt, font(), name, w - 50.0);
                    text_v(pt, font(), 44.0, h, &nm, fg);
                    let nx = 44.0 + pt.measure(font(), &nm) + 6.0;
                    let d = fit(pt, font_xs(), dir, w - nx - 4.0);
                    text_v(pt, font_xs(), nx, h, &d, muted);
                });
                if r.clicked() && !sel {
                    acts.push(Act::SelectFile(f.path.clone()));
                }
                if r.double_clicked() {
                    acts.push(Act::OpenFile(f.path.clone()));
                }
            });
        });
        ui.column().w(1).h_fill().bg(p.border).children(|_| {});
        ui.column().h_fill().w_fill().children(|ui| match diff {
            Some(d) => diff_list(ui, p, d, None, acts),
            None if selected.is_some() => loading(ui, t!("detail.loading")),
            None => {}
        });
    });
}

/// Khung diff (bản GPUI): cột số dòng 88 px (hai cột 44), dấu 16 px, nền xanh / đỏ 0.14, cột số 0.24; đầu
/// đoạn nền info 0.08 có nút Stage / Discard / Unstage hunk (chỉ diff file đang làm, `side`). Dòng dài xuống
/// dòng; kéo chuột để bôi đen chữ, chép bằng Cmd/Ctrl+C hoặc chuột phải (không bôi đen gì thì chép cả dòng).
fn diff_list(ui: &mut Ui<'_>, p: &Pal, diff: &DiffView, side: Option<WorkingSide>, acts: &mut Vec<Act>) {
    if let Some((old, new)) = &diff.images {
        image_compare(ui, p, old.as_ref(), new.as_ref());
        return;
    }
    let mono = style::mono(DIFF_FONT);
    let sign_f = style::mono(DIFF_FONT).bold();
    let char_w = CHAR_W.with(Cell::get);
    // Khung mới chưa đo: lấy bề rộng khung diff vẽ lần trước; chưa từng vẽ thì chưa xuống dòng.
    let width = match diff.width.get() {
        w if w > 0.0 => w,
        _ => LAST_W.with(Cell::get),
    };
    let cols = if width > 0.0 { ((width - TEXT_X - 8.0) / char_w).floor().max(20.0) as usize } else { usize::MAX };
    let wrap = diff.wrapped(cols);
    let rows = &diff.rows;
    let mut copy = None;
    let sel = diff.selection();
    // Ô cao 0 giữ focus để nhận phím chép / chọn hết (danh sách chỉ dựng dòng đang thấy nên dòng không giữ được).
    let keys: &[Key] = if sel.is_some() { &[Key::Copy, Key::SelectAll, Key::Escape] } else { &[Key::Copy, Key::SelectAll] };
    let focus = ui.canvas(Sizing::FILL, 0).keys(keys).paint(|_| {});
    let mut pressed = false;
    let mut menu_used = false;
    let list = ui.list(wrap.1.len()).row_height(style::row_h()).fill().show(|ui, i| {
        let (ri, start, end) = wrap.1[i];
        match &rows[ri as usize] {
            Row::File(path) => {
                ui.row().w_fill().h(style::row_h()).px(12).items_center().bg(p.card.alpha(0.6)).children(|ui| {
                    ui.text(path).text_size(SM).font_bold().truncate();
                });
            }
            Row::Note(n) => {
                ui.row().w_fill().h(style::row_h()).px(12).items_center().children(|ui| {
                    ui.text(n).muted().text_size(SM);
                });
            }
            Row::Hunk { file, hunk, header } => {
                ui.row().w_fill().h(style::row_h()).px(12).gap(4).items_center().bg(p.info.alpha(0.08)).children(|ui| {
                    ui.text(header).text_size(XS).muted().truncate().w_fill();
                    // File mới chưa theo dõi cũng stage được từng đoạn (bản GPUI `detail.rs:188`).
                    if let Some(side) = side {
                        let label = if side == WorkingSide::Staged { t!("detail.hunk.unstage") } else { t!("detail.hunk.stage") };
                        if ui.button(label).small().ghost().clicked() {
                            acts.push(Act::Hunk(*file, *hunk, false));
                        }
                        if side == WorkingSide::Unstaged && ui.button(t!("detail.hunk.discard")).small().ghost().clicked() {
                            acts.push(Act::Hunk(*file, *hunk, true));
                        }
                    }
                });
            }
            Row::Line { kind, old, new, text } => {
                let first = start == 0;
                let r = ui.canvas(Sizing::FILL, style::row_h()).paint(|pt| {
                    let (w, h) = pt.size();
                    CHAR_W.with(|c| c.set(pt.measure(mono, "0")));
                    let (bg, gut, sign, sc) = match kind {
                        LineKind::Added => (Some(p.success.alpha(0.14)), Some(p.success.alpha(0.24)), "+", p.success),
                        LineKind::Removed => (Some(p.danger.alpha(0.14)), Some(p.danger.alpha(0.24)), "−", p.danger),
                        _ => (None, None, " ", p.muted),
                    };
                    if let Some(bg) = bg {
                        pt.rect(Rect::new(0.0, 0.0, w, h), bg);
                    }
                    if let Some(g) = gut {
                        pt.rect(Rect::new(0.0, 0.0, 88.0, h), g);
                    }
                    // Dòng nối (phần xuống dòng) chỉ có chữ, không lặp số dòng / dấu.
                    if first {
                        let num = |n: Option<u32>| n.map(|n| n.to_string()).unwrap_or_default();
                        let (o, n) = (num(*old), num(*new));
                        text_v(pt, mono, 40.0 - pt.measure(mono, &o), h, &o, p.muted);
                        text_v(pt, mono, 84.0 - pt.measure(mono, &n), h, &n, p.muted);
                        text_v(pt, sign_f, 92.0, h, sign, sc);
                    }
                    let (start, end) = (start as usize, end as usize);
                    if let Some((a, b)) = sel.filter(|(a, b)| (a.0..=b.0).contains(&(ri as usize))) {
                        let from = if a.0 == ri as usize { a.1.clamp(start, end) } else { start };
                        let to = if b.0 == ri as usize { b.1.clamp(start, end) } else { end };
                        // Vùng chọn sang dòng sau: tô thêm một mẩu cho ký tự xuống dòng (dòng trống cũng thấy).
                        let tail = if b.0 > ri as usize && end == text.len() { char_w * 0.6 } else { 0.0 };
                        let x = TEXT_X + pt.measure(mono, &text[start..from]);
                        let sw = pt.measure(mono, &text[from..to]) + tail;
                        if sw > 0.0 {
                            pt.rect(Rect::new(x, 0.0, sw, h), p.primary.alpha(0.35));
                        }
                    }
                    text_v(pt, mono, TEXT_X, h, &text[start..end], p.fg);
                });
                pressed |= r.pressed();
                if r.hovered() {
                    ui.set_cursor(CursorIcon::Text);
                }
                ui.context_menu(&r).children(|ui| {
                    if ui.menu_item(t!("actions.edit.copy")).icon(IconName::Copy).clicked() {
                        copy = Some(diff.selected_text().unwrap_or_else(|| text.clone()));
                        menu_used = true;
                    }
                    if ui.menu_item(t!("actions.edit.select_all")).clicked() {
                        diff.select_all();
                        menu_used = true;
                    }
                });
            }
        }
    });
    select_with_mouse(ui, diff, &wrap.1, &list, &focus, pressed);
    if menu_used {
        ui.focus(&focus);
    }
    if ui.key_pressed_on(&focus, Key::SelectAll) {
        diff.select_all();
    }
    if ui.key_pressed_on(&focus, Key::Copy) {
        copy = diff.selected_text();
    }
    if ui.key_pressed_on(&focus, Key::Escape) {
        diff.sel.set(None);
    }
    if let Some(text) = copy {
        ui.copy_text(&text);
    }
    if diff.selection() != sel {
        ui.request_repaint();
    }
    // Bề rộng / cỡ chữ đổi: dựng lại chỗ xuống dòng ở khung sau.
    let w = list.rect().w;
    if w > 0.0 {
        LAST_W.with(|c| c.set(w));
    }
    let char_changed = CHAR_W.with(Cell::get) != char_w;
    if (w - diff.width.get()).abs() > 0.5 || char_changed {
        diff.width.set(w);
        // Chỉ vẽ lại khi chỗ xuống dòng thật sự đổi (khung mới đã xuống dòng theo bề rộng lần trước thì thôi).
        if (w - width).abs() > 0.5 || char_changed {
            ui.request_repaint();
        }
    }
}

/// Bấm / kéo chuột trong khung diff để bôi đen; kéo ra ngoài mép trên / dưới thì cuộn theo. `pressed`: chuột đang
/// giữ trên một dòng code (không phải nút, thanh cuộn hay hộp thoại đè lên).
fn select_with_mouse(ui: &mut Ui<'_>, diff: &DiffView, lines: &[Line], list: &Response, focus: &Response, pressed: bool) {
    let (down, press, touch, shift) = (ui.input().down, ui.input().pressed, ui.input().touch, ui.input().shift);
    // Màn cảm ứng: kéo là cuộn.
    let start = press && pressed && !touch;
    if !down {
        diff.dragging.set(false);
    }
    let Some((x, y)) = ui.input().pointer.filter(|_| start || diff.dragging.get()) else { return };
    let (v, scroll) = (list.rect(), ui.scroll_offset(list));
    let row = (y.clamp(v.y, v.y + v.h) - v.y + scroll) / style::row_h();
    let at = match lines.get(row as usize) {
        Some(&(ri, a, b)) => {
            let text = &diff.line_text(ri as usize)[a as usize..b as usize];
            (ri as usize, a as usize + byte_at(ui, text, x - v.x - TEXT_X))
        }
        // Dưới dòng cuối.
        None => (diff.rows.len() - 1, diff.line_text(diff.rows.len() - 1).len()),
    };
    if start {
        diff.press(at, (x, y), shift);
        ui.focus(focus);
        return;
    }
    if let Some((from, _)) = diff.sel.get() {
        diff.sel.set(Some((from, at)));
    }
    let out = if y < v.y { y - v.y } else { (y - v.y - v.h).max(0.0) };
    if out != 0.0 {
        // Càng xa mép cuộn càng nhanh; chuột đứng yên vẫn cuộn tiếp.
        let step = (out * 0.3).clamp(-style::row_h(), style::row_h());
        ui.set_scroll_offset(list, (scroll + step).max(0.0));
        ui.request_repaint();
    }
}

/// Ranh giới ký tự gần `x` nhất trong `text` (chữ đều của khung diff, `x` tính từ đầu chữ).
fn byte_at(ui: &Ui<'_>, text: &str, x: f32) -> usize {
    let mono = style::mono(DIFF_FONT);
    let bounds: Vec<usize> = text.char_indices().map(|(i, _)| i).chain([text.len()]).collect();
    let width = |i: usize| ui.font_system().measure(mono, &text[..bounds[i]]);
    // Ranh giới đầu tiên nằm bên phải x, rồi so với ranh giới ngay trước nó.
    let (mut lo, mut hi) = (0, bounds.len() - 1);
    while lo < hi {
        let mid = (lo + hi) / 2;
        if width(mid) < x {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    if lo > 0 && x - width(lo - 1) < width(lo) - x {
        lo -= 1;
    }
    bounds[lo]
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::repo::Preload;
    use std::path::{Path, PathBuf};

    /// Repo tạm có sẵn một commit; `name` để các test chạy song song không đụng nhau.
    pub fn temp_repo(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("bp-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        git(&dir, &["init", "-q", "-b", "main"]);
        git(&dir, &["config", "user.email", "t@t"]);
        git(&dir, &["config", "user.name", "T"]);
        std::fs::write(dir.join("a.txt"), "one\ntwo\nthree\n").unwrap();
        git(&dir, &["add", "."]);
        git(&dir, &["commit", "-q", "-m", "first"]);
        dir.canonicalize().unwrap()
    }

    pub fn git(dir: &Path, args: &[&str]) -> String {
        let out = std::process::Command::new("git").arg("-C").arg(dir).args(args).output().unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    pub fn open_tab(dir: &Path) -> RepoTab {
        let pre = Preload::load(dir, &Default::default()).unwrap();
        RepoTab::from_preload(pre, &branchpad_core::Settings::default(), cpui::Waker::new(|| {}))
    }

    /// Gọi `poll` tới khi `done` đúng (việc nền xong), tối đa 20 giây.
    pub fn wait(tab: &mut RepoTab, done: impl Fn(&RepoTab) -> bool) {
        let start = std::time::Instant::now();
        while !done(tab) && start.elapsed() < std::time::Duration::from_secs(20) {
            std::thread::sleep(std::time::Duration::from_millis(10));
            tab.poll();
        }
        assert!(done(tab), "timed out");
    }

    /// Repo đang merge, `a.txt` xung đột ở một khối.
    pub fn conflicted_repo(name: &str) -> PathBuf {
        let dir = temp_repo(name);
        git(&dir, &["checkout", "-q", "-b", "feature"]);
        std::fs::write(dir.join("a.txt"), "one\nfeature\nthree\n").unwrap();
        git(&dir, &["commit", "-q", "-am", "feature"]);
        git(&dir, &["checkout", "-q", "main"]);
        std::fs::write(dir.join("a.txt"), "one\nmain\nthree\n").unwrap();
        git(&dir, &["commit", "-q", "-am", "main"]);
        git(&dir, &["merge", "feature"]);
        dir
    }

    #[test]
    fn wraps_long_lines_by_chars() {
        let rows = vec![
            Row::Note("n".into()),
            Row::Line { kind: LineKind::Added, old: None, new: Some(1), text: "abcdéfgh".into() },
            Row::Line { kind: LineKind::Context, old: Some(1), new: Some(2), text: String::new() },
        ];
        // "é" hai byte: cắt theo ký tự, không cắt giữa ký tự.
        assert_eq!(wrap_rows(&rows, 3), vec![(0, 0, 0), (1, 0, 3), (1, 3, 7), (1, 7, 9), (2, 0, 0)]);
        assert_eq!(wrap_rows(&rows, usize::MAX).len(), 3);
    }

    /// Bôi đen chữ trong khung diff qua vòng nhập liệu thật: kéo qua nhiều dòng, bấm đúp, chọn hết, kéo ra ngoài mép,
    /// chép. Ảnh để soát: `BP_DIFFSEL_SNAP=/tmp/s.png cargo test -p branchpad selects_diff_text`.
    #[test]
    fn selects_diff_text() {
        use cpui::{App, Context, Offscreen, Theme};
        struct Host(DiffView);
        impl App for Host {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                let p = style::pal(ui);
                ui.column().fill().children(|ui| diff_list(ui, &p, &self.0, None, &mut Vec::new()));
            }
        }
        let line = |kind, text: &str| Row::Line { kind, old: None, new: Some(1), text: text.into() };
        let mut view = DiffView::new(&[]);
        view.rows = vec![
            line(LineKind::Context, "let tên = 1;"),
            line(LineKind::Added, ""),
            Row::Hunk { file: 0, hunk: 0, header: "@@".into() },
            line(LineKind::Removed, "đổi tên hàm"),
        ];
        view.rows.extend((0..60).map(|i| line(LineKind::Context, &format!("line {i}"))));
        let mut app = Host(view);
        let mut target = Offscreen::new(600.0, 300.0, 1.0).unwrap();
        let mut ctx = Context::new(Theme::dark());
        for _ in 0..3 {
            ctx.frame(&mut target, &mut app);
        }
        let cw = CHAR_W.with(Cell::get);
        let at = |col: f32, row: f32| Some((TEXT_X + cw * col + 1.0, style::row_h() * (row + 0.5)));
        let mut step = |ctx: &mut Context, app: &mut Host, pos, down: bool, was: bool| {
            // Khung đầu chỉ dời chuột; phím để dành cho khung sau.
            let keys = std::mem::take(&mut ctx.input.keys);
            ctx.input.pointer = pos;
            ctx.frame(&mut target, app);
            ctx.input.keys = keys;
            (ctx.input.pressed, ctx.input.released, ctx.input.down) = (down && !was, was && !down, down);
            let clip = ctx.frame(&mut target, app).clipboard;
            (ctx.input.pressed, ctx.input.released) = (false, false);
            ctx.input.keys.clear();
            clip
        };
        // Kéo từ "tên" ở dòng đầu tới sau "đổi": bỏ dòng đầu đoạn, giữ dòng trống.
        step(&mut ctx, &mut app, at(4.0, 0.0), true, false);
        step(&mut ctx, &mut app, at(3.0, 3.0), true, true);
        step(&mut ctx, &mut app, at(3.0, 3.0), false, true);
        if let Ok(out) = std::env::var("BP_DIFFSEL_SNAP") {
            let mut shot = Offscreen::new(600.0, 300.0, 1.0).unwrap();
            ctx.frame(&mut shot, &mut app);
            let snap = shot.snapshot();
            branchpad_chat::snapshot::write_png(Path::new(&out), snap.width, snap.height, &snap.pixels).unwrap();
        }
        ctx.input.push_key(Key::Copy);
        assert_eq!(step(&mut ctx, &mut app, at(3.0, 3.0), false, false).as_deref(), Some("tên = 1;\n\nđổi"));
        // Bấm đúp chọn một từ.
        for _ in 0..2 {
            step(&mut ctx, &mut app, at(5.0, 0.0), true, false);
            step(&mut ctx, &mut app, at(5.0, 0.0), false, true);
        }
        assert_eq!(app.0.selected_text().as_deref(), Some("tên"));
        // Bấm một chỗ khác: bỏ chọn; Cmd/Ctrl+A rồi Esc.
        step(&mut ctx, &mut app, at(1.0, 4.0), true, false);
        step(&mut ctx, &mut app, at(1.0, 4.0), false, true);
        assert_eq!(app.0.selected_text(), None);
        ctx.input.push_key(Key::SelectAll);
        step(&mut ctx, &mut app, at(1.0, 4.0), false, false);
        assert!(app.0.selected_text().is_some_and(|t| t.starts_with("let tên") && t.ends_with("line 59")));
        ctx.input.push_key(Key::Escape);
        step(&mut ctx, &mut app, at(1.0, 4.0), false, false);
        assert_eq!(app.0.selected_text(), None);
        // Kéo xuống dưới mép khung rồi giữ yên: cuộn theo tới cuối.
        step(&mut ctx, &mut app, at(0.0, 0.0), true, false);
        for _ in 0..200 {
            step(&mut ctx, &mut app, Some((TEXT_X + 200.0, 400.0)), true, true);
        }
        step(&mut ctx, &mut app, Some((TEXT_X + 200.0, 400.0)), false, true);
        assert!(app.0.selected_text().is_some_and(|t| t.ends_with("line 59")), "scrolled to the end");
    }

    /// File đổi trên đĩa (AI đang ghi): diff không đổi thì giữ nguyên khung, đổi thì khung mới giữ bề rộng cũ (không
    /// có khung hình nào vẽ dòng dài chưa xuống dòng, khung diff khỏi nháy).
    #[test]
    fn refresh_working_keeps_layout() {
        let dir = temp_repo("refresh-diff");
        let repo = Repo::open(&dir).unwrap();
        std::fs::write(dir.join("a.txt"), "one\nTWO\nthree\n").unwrap();
        let mut d = Detail::working(&repo, "a.txt".into(), WorkingSide::Unstaged);
        let width = |d: &Detail| match d {
            Detail::Working { diff, .. } => diff.width.get(),
            _ => panic!("working diff expected"),
        };
        if let Detail::Working { diff, .. } = &d {
            diff.width.set(640.0);
        }
        d.refresh_working(&repo);
        assert_eq!(width(&d), 640.0, "same diff: view kept");
        std::fs::write(dir.join("a.txt"), "one\nTWO\nthree\nfour\n").unwrap();
        d.refresh_working(&repo);
        let Detail::Working { diffs, .. } = &d else { panic!() };
        assert!(diffs[0].hunks[0].lines.iter().any(|l| l.text == "four"), "diff reloaded");
        assert_eq!(width(&d), 640.0, "new view keeps the width");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn renamed_file_header_shows_both_names() {
        let d = FileDiff { old_path: Some("old.rs".into()), new_path: Some("new.rs".into()), ..Default::default() };
        let v = DiffView::new(&[d]);
        assert!(matches!(&v.rows[0], Row::File(t) if t == "old.rs → new.rs"));
    }

    /// BMP 24 bit `w`×`h` một màu (b, g, r).
    fn solid_bmp(w: u32, h: u32, bgr: [u8; 3]) -> Vec<u8> {
        let stride = (w * 3).div_ceil(4) * 4;
        let mut b = b"BM".to_vec();
        b.extend((54 + stride * h).to_le_bytes());
        b.extend([0u8; 4]);
        b.extend(54u32.to_le_bytes());
        for v in [40u32, w, h] {
            b.extend(v.to_le_bytes());
        }
        b.extend(1u16.to_le_bytes());
        b.extend(24u16.to_le_bytes());
        b.extend([0u8; 24]);
        for _ in 0..h {
            let mut row: Vec<u8> = (0..w).flat_map(|_| bgr).collect();
            row.resize(stride as usize, 0);
            b.extend(row);
        }
        b
    }

    fn images(d: &Detail) -> (bool, bool) {
        let diff = match d {
            Detail::Working { diff, .. } => diff,
            Detail::Commit { diff: Some(diff), .. } => diff,
            _ => panic!("diff expected"),
        };
        let (o, n) = diff.images.as_ref().expect("image preview");
        (o.as_ref().is_some_and(|i| i.bitmap.is_some()), n.as_ref().is_some_and(|i| i.bitmap.is_some()))
    }

    /// File ảnh (diff git chỉ ghi "binary"): hiện ảnh trước / sau. Ảnh để soát:
    /// `BP_IMGDIFF_SNAP=/tmp/id cargo test -p branchpad image_diff` (ra id-modified.png, id-new.png).
    #[test]
    fn image_diff_shows_pictures() {
        let dir = temp_repo("image-diff");
        std::fs::write(dir.join("c.bmp"), solid_bmp(120, 80, [0, 0, 220])).unwrap();
        git(&dir, &["add", "."]);
        git(&dir, &["commit", "-q", "-m", "img"]);
        let repo = Repo::open(&dir).unwrap();
        std::fs::write(dir.join("c.bmp"), solid_bmp(160, 100, [200, 120, 0])).unwrap();
        std::fs::write(dir.join("c2.bmp"), solid_bmp(90, 120, [0, 180, 0])).unwrap();
        let modified = Detail::working(&repo, "c.bmp".into(), WorkingSide::Unstaged);
        assert_eq!(images(&modified), (true, true), "before and after");
        let added = Detail::working(&repo, "c2.bmp".into(), WorkingSide::Untracked);
        assert_eq!(images(&added), (false, true), "new file: after only");
        git(&dir, &["add", "c.bmp"]);
        assert_eq!(images(&Detail::working(&repo, "c.bmp".into(), WorkingSide::Staged)), (true, true), "staged");
        let id = git(&dir, &["rev-parse", "HEAD"]).trim().to_string();
        assert_eq!(images(&Detail::commit(&repo, &id)), (false, true), "commit adding the image");
        // File chữ vẫn là diff dòng.
        std::fs::write(dir.join("a.txt"), "x\n").unwrap();
        let Detail::Working { diff, .. } = Detail::working(&repo, "a.txt".into(), WorkingSide::Unstaged) else { panic!() };
        assert!(diff.images.is_none());
        if let Ok(out) = std::env::var("BP_IMGDIFF_SNAP") {
            use crate::workspace::Workspace;
            let mut app = Workspace::new(branchpad_core::Settings::default(), vec![dir.clone()]);
            let mut target = cpui::Offscreen::new(1400.0, 820.0, 1.0).unwrap();
            cpui::Context::new(cpui::Theme::dark()).frame(&mut target, &mut app);
            git(&dir, &["reset", "-q"]);
            for (name, path, side) in [("modified", "c.bmp", WorkingSide::Unstaged), ("new", "c2.bmp", WorkingSide::Untracked)] {
                app.tabs[0].detail = Detail::working(&app.tabs[0].repo, path.into(), side);
                let file = format!("{out}-{name}.png");
                branchpad_chat::snapshot::render_with(&mut app, 1400.0, 820.0, cpui::Theme::dark(), Path::new(&file), |_| false).unwrap();
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Bấm file xung đột: khung xử lý theo khối; chọn Both, lưu, file đúng nội dung và đã stage.
    #[test]
    fn resolves_conflict_by_block() {
        let dir = conflicted_repo("conflict");
        let mut tab = open_tab(&dir);
        tab.detail = Detail::working(&tab.repo, "a.txt".into(), WorkingSide::Unstaged);
        let Detail::Conflict(v) = &tab.detail else { panic!("conflict view expected") };
        assert_eq!(v.choices.len(), 1);
        tab.detail_act(Act::Pick(0, Resolution::OursThenTheirs));
        tab.detail_act(Act::SaveConflict);
        wait(&mut tab, |t| t.jobs.busy.is_none());
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "one\nmain\nfeature\nthree\n");
        assert_eq!(git(&dir, &["ls-files", "-u"]), "", "marked resolved");
        assert!(matches!(tab.detail, Detail::None));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn takes_whole_file_side() {
        let dir = conflicted_repo("conflict-side");
        let mut tab = open_tab(&dir);
        tab.detail = Detail::working(&tab.repo, "a.txt".into(), WorkingSide::Unstaged);
        tab.detail_act(Act::TakeSide(true));
        wait(&mut tab, |t| t.jobs.busy.is_none());
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "one\nfeature\nthree\n");
        assert_eq!(git(&dir, &["ls-files", "-u"]), "");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Stage một đoạn của file mới chưa theo dõi.
    #[test]
    fn stages_hunk_of_untracked_file() {
        let dir = temp_repo("untracked-hunk");
        std::fs::write(dir.join("new.txt"), "x\ny\n").unwrap();
        let mut tab = open_tab(&dir);
        tab.detail = Detail::working(&tab.repo, "new.txt".into(), WorkingSide::Untracked);
        tab.detail_act(Act::Hunk(0, 0, false));
        assert_eq!(git(&dir, &["diff", "--cached", "--name-only"]), "new.txt\n");
        assert!(matches!(&tab.detail, Detail::Working { side: WorkingSide::Staged, .. }), "now shows the staged side");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Chi tiết commit đọc ở nền: "Loading…" trước, rồi thông tin + diff file đầu.
    #[test]
    fn loads_commit_in_background() {
        let dir = temp_repo("commit-load");
        let mut tab = open_tab(&dir);
        let id = tab.history.commits[0].id.clone();
        tab.show_commit(id.clone());
        assert!(matches!(tab.detail, Detail::Loading { .. }));
        wait(&mut tab, |t| matches!(&t.detail, Detail::Commit { diff: Some(_), .. }));
        let Detail::Commit { info, selected, .. } = &tab.detail else { unreachable!() };
        assert_eq!(info.id, id);
        assert_eq!(selected.as_deref(), Some("a.txt"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Rebase tương tác: bỏ commit giữa, đổi thứ tự hai commit còn lại, đổi lời nhắn một commit.
    #[test]
    fn interactive_rebase_reorders_and_drops() {
        let dir = temp_repo("rebase-i");
        for n in ["b", "c", "d"] {
            std::fs::write(dir.join(format!("{n}.txt")), n).unwrap();
            git(&dir, &["add", "."]);
            git(&dir, &["commit", "-q", "-m", n]);
        }
        let mut tab = open_tab(&dir);
        let base = tab.history.commits.last().unwrap().id.clone();
        tab.commit_action("rebase_i", base);
        wait(&mut tab, |t| matches!(t.detail, Detail::Rebase { .. }));
        let Detail::Rebase { items, .. } = &tab.detail else { unreachable!() };
        assert_eq!(items.iter().map(|i| i.summary.as_str()).collect::<Vec<_>>(), ["b", "c", "d"]);
        // b, c, d: bỏ c; d lên trước b; b đổi lời nhắn.
        for _ in 0..4 {
            tab.detail_act(Act::RebaseCycle(1));
        }
        tab.detail_act(Act::RebaseMove(2, 1));
        tab.detail_act(Act::RebaseMove(1, 0));
        tab.detail_act(Act::RebaseCycle(1));
        assert!(matches!(&tab.prompt, Some((Prompt::Reword(1), m, _)) if m == "b"));
        tab.set_reword(1, "b2".into());
        tab.detail_act(Act::RebaseStart);
        wait(&mut tab, |t| t.jobs.busy.is_none());
        assert_eq!(git(&dir, &["log", "--format=%s"]), "b2\nd\nfirst\n", "{:?}", tab.message.as_ref().map(|m| &m.0));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Ảnh để soát khung xung đột, diff dòng dài, rebase tương tác, lịch sử:
    /// `BP_DETAIL_SNAP=/tmp/d cargo test -p branchpad detail_snapshots` (ra d-conflict.png, d-diff.png, d-rebase.png).
    #[test]
    fn detail_snapshots() {
        let Ok(out) = std::env::var("BP_DETAIL_SNAP") else { return };
        use crate::workspace::Workspace;
        let dir = conflicted_repo("snap");
        let long = format!("let s = \"{}\";\n", "lorem ipsum dolor sit amet ".repeat(12));
        std::fs::write(dir.join("long.rs"), &long).unwrap();
        git(&dir, &["add", "long.rs"]);
        let render = |app: &mut Workspace, name: &str| {
            let path = format!("{out}-{name}.png");
            branchpad_chat::snapshot::render_with(app, 1400.0, 820.0, cpui::Theme::dark(), Path::new(&path), |a| {
                a.tabs[0].jobs.busy.is_some() || matches!(a.tabs[0].detail, Detail::Loading { .. })
            })
            .unwrap();
        };
        let mut app = Workspace::new(branchpad_core::Settings::default(), vec![dir.clone()]);
        // Khung đầu mở repo.
        let mut target = cpui::Offscreen::new(1400.0, 820.0, 1.0).unwrap();
        cpui::Context::new(cpui::Theme::dark()).frame(&mut target, &mut app);
        app.tabs[0].switch_side(crate::repo::SideTab::Commits);
        app.tabs[0].detail = Detail::working(&app.tabs[0].repo, "a.txt".into(), WorkingSide::Unstaged);
        render(&mut app, "conflict");
        app.tabs[0].detail = Detail::working(&app.tabs[0].repo, "long.rs".into(), WorkingSide::Staged);
        render(&mut app, "diff");
        let base = app.tabs[0].history.commits.last().unwrap().id.clone();
        git(&dir, &["merge", "--abort"]);
        app.tabs[0].refresh();
        app.tabs[0].start_interactive_rebase(base);
        render(&mut app, "rebase");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
