//! Cột giữa, phần trên (bản GPUI `repo_view/history.rs`): ô lọc, hàng tiêu đề cột, đồ thị nhánh + danh sách
//! commit (tải dần, chỉ dựng dòng đang hiện), menu chuột phải.

use branchpad_core::git::{Anchor, Commit, GraphBuilder, GraphRow, LogFilter, LogQuery, Repo, ResetMode};
use cpui::{Color, FileDialog, FileDialogOutcome, Font, IconName, Rect, Ui};

use crate::jobs::Loader;
use crate::repo::{Confirm, Prompt, RepoTab};
use crate::style::{self, lane_color, Pal, XS};
use crate::widgets::{fit, font, font_xs, mono_xs, row, row_colors, text_v};
use crate::t;

const PAGE: usize = 400;
const LANE_W: f32 = 14.0;
const MAX_LANES: usize = 16;
const AUTHOR_W: f32 = 140.0;
const HASH_W: f32 = 68.0;
const DATE_W: f32 = 110.0;

/// Dừng tìm commit cần cuộn tới (bấm nhánh / tag) sau chừng này commit đã tải.
const REVEAL_LIMIT: usize = 20 * PAGE;

/// Một trang `git log` đọc ở luồng nền.
struct Page {
    /// Lần tải lại mà trang này thuộc về (lọc mới / repo đổi thì trang cũ bị bỏ).
    gen: u64,
    skip: usize,
    result: Result<Vec<Commit>, String>,
}

#[derive(Default)]
pub struct History {
    pub commits: Vec<Commit>,
    pub graph: Vec<GraphRow>,
    builder: GraphBuilder,
    /// Số làn lớn nhất trên mọi dòng đã tải.
    lanes: usize,
    done: bool,
    pub query: String,
    filter: LogFilter,
    pub selected: Option<String>,
    error: Option<String>,
    loader: Loader<Page>,
    gen: u64,
    /// Đang chờ một trang từ luồng nền.
    loading: bool,
    /// Commit cần cuộn tới khi đã có trong danh sách.
    reveal: Option<String>,
    /// Commit đang chờ chọn chỗ lưu patch (hộp chọn thư mục của hệ thống).
    patch_for: Option<String>,
}

fn read_page(repo: &Repo, gen: u64, skip: usize, filter: LogFilter) -> Page {
    let q = LogQuery { skip, limit: PAGE, filter, path: None };
    Page { gen, skip, result: repo.log(&q).map_err(|e| e.to_string()) }
}

impl History {
    pub fn set_waker(&mut self, waker: cpui::Waker) {
        self.loader.set_waker(waker);
    }

    /// Đọc ngay trang đầu (lúc mở repo, đã ở luồng nền).
    pub fn load_now(&mut self, repo: &Repo) {
        self.filter = LogFilter::parse(&self.query);
        let page = read_page(repo, self.gen, 0, self.filter.clone());
        self.apply(page);
    }

    /// Đọc lại từ đầu ở luồng nền; danh sách cũ giữ tới khi trang mới về (không nháy trống).
    pub fn reload(&mut self, repo: &Repo) {
        self.gen += 1;
        self.loading = true;
        self.filter = LogFilter::parse(&self.query);
        let (gen, filter) = (self.gen, self.filter.clone());
        self.loader.spawn(repo, move |r| read_page(r, gen, 0, filter));
    }

    fn load_more(&mut self, repo: &Repo) {
        if self.done || self.loading {
            return;
        }
        self.loading = true;
        let (gen, skip, filter) = (self.gen, self.commits.len(), self.filter.clone());
        self.loader.spawn(repo, move |r| read_page(r, gen, skip, filter));
    }

    /// Nhận các trang đã đọc xong.
    pub fn poll(&mut self, repo: &Repo) {
        for page in self.loader.results() {
            if page.gen == self.gen {
                self.loading = false;
                self.apply(page);
            }
        }
        // Commit cần cuộn tới chưa tải tới: đọc tiếp.
        if self.reveal.as_ref().is_some_and(|id| !self.commits.iter().any(|c| c.id == *id)) {
            if self.done || self.commits.len() >= REVEAL_LIMIT {
                self.reveal = None;
            } else {
                self.load_more(repo);
            }
        }
    }

    fn apply(&mut self, page: Page) {
        if page.skip == 0 {
            self.commits.clear();
            self.graph.clear();
            self.builder = GraphBuilder::new();
            self.lanes = 1;
            self.error = None;
        } else if page.skip != self.commits.len() {
            return;
        }
        match page.result {
            Ok(list) => {
                self.done = list.len() < PAGE;
                for c in list {
                    let g = self.builder.push(&c.id, &c.parents);
                    self.lanes = self.lanes.max(g.width);
                    self.graph.push(g);
                    self.commits.push(c);
                }
            }
            Err(e) => {
                self.done = true;
                self.error = Some(e);
            }
        }
    }

    /// Cuộn tới commit (tải thêm nếu chưa có) và chọn nó.
    pub fn reveal(&mut self, repo: &Repo, id: &str) {
        self.selected = Some(id.to_string());
        self.reveal = Some(id.to_string());
        self.poll(repo);
    }
}

fn anchor_y(a: Anchor) -> f32 {
    match a {
        Anchor::Top => 0.0,
        Anchor::Center => style::row_h() / 2.0,
        Anchor::Bottom => style::row_h(),
    }
}

fn lane_x(lane: usize) -> f32 {
    lane as f32 * LANE_W + 7.0 + 4.0
}

/// Màu avatar theo tên tác giả.
fn author_color(name: &str) -> Color {
    lane_color(name.bytes().fold(0usize, |h, b| h.wrapping_mul(31).wrapping_add(b as usize)))
}

/// Vẽ đường nối: đổi làn kiểu Fork (ngang, bo góc, rồi dọc).
fn draw_line(pt: &mut cpui::Painter<'_>, l: &branchpad_core::git::GraphLine) {
    let c = lane_color(l.color);
    let (x1, y1, x2, y2) = (lane_x(l.from_lane), anchor_y(l.from), lane_x(l.to_lane), anchor_y(l.to));
    if (x1 - x2).abs() < 0.5 {
        pt.line((x1, y1), (x2, y2), 1.25, c);
        return;
    }
    // Từ chấm (giữa dòng) sang làn khác: ngang tới gần làn đích, cong xuống / lên.
    let r = 5.0_f32.min((y2 - y1).abs());
    let dir = if x2 > x1 { 1.0 } else { -1.0 };
    let vy = if y2 > y1 { 1.0 } else { -1.0 };
    if l.from == Anchor::Center {
        pt.line((x1, y1), (x2 - dir * r, y1), 1.25, c);
        pt.line((x2 - dir * r, y1), (x2, y1 + vy * r), 1.25, c);
        pt.line((x2, y1 + vy * r), (x2, y2), 1.25, c);
    } else {
        pt.line((x1, y1), (x1, y2 - vy * r), 1.25, c);
        pt.line((x1, y2 - vy * r), (x1 + dir * r, y2), 1.25, c);
        pt.line((x1 + dir * r, y2), (x2, y2), 1.25, c);
    }
}

/// Một mục menu: khoá việc, chữ ("-" = vạch ngăn).
type Item = (&'static str, &'static str);

/// Menu nhánh local trên commit, giống menu nhánh ở cột trái (khoá việc của `ref_action`).
fn local_branch_menu() -> [Item; 9] {
    [
        ("checkout", t!("sidebar.menu.checkout")),
        ("merge", t!("sidebar.menu.merge")),
        ("rebase", t!("sidebar.menu.rebase")),
        ("-", ""),
        ("push", t!("sidebar.menu.push")),
        ("force_push", t!("sidebar.menu.force_push")),
        ("-", ""),
        ("rename", t!("sidebar.menu.rename")),
        ("delete", t!("sidebar.menu.delete")),
    ]
}

fn remote_branch_menu() -> [Item; 5] {
    [
        ("track", t!("sidebar.menu.track")),
        ("merge", t!("sidebar.menu.merge")),
        ("rebase", t!("sidebar.menu.rebase")),
        ("-", ""),
        ("delete_remote", t!("sidebar.menu.delete_remote_branch")),
    ]
}

fn tag_menu() -> [Item; 4] {
    [
        ("checkout_tag", t!("sidebar.menu.checkout")),
        ("push_tag", t!("sidebar.menu.tag_push")),
        ("-", ""),
        ("delete_tag", t!("sidebar.menu.delete")),
    ]
}

/// Menu của chính commit (khoá việc của `commit_action`).
fn commit_menu() -> [Item; 15] {
    [
        ("checkout", t!("history.menu.checkout")),
        ("branch", t!("history.menu.create_branch")),
        ("tag", t!("history.menu.create_tag")),
        ("-", ""),
        ("cherry_pick", t!("history.menu.cherry_pick")),
        ("revert", t!("history.menu.revert")),
        ("-", ""),
        ("reset_soft", t!("history.menu.reset_soft")),
        ("reset_mixed", t!("history.menu.reset_mixed")),
        ("reset_hard", t!("history.menu.reset_hard")),
        ("-", ""),
        ("rebase_i", t!("history.menu.rebase")),
        ("patch", t!("history.menu.patch")),
        ("-", ""),
        ("copy", "Copy hash"),
    ]
}

/// Các mục của một menu; mục xoá / reset hard màu đỏ, `off(k)` = mục bị khoá. Trả về khoá mục được chọn.
fn menu_items(ui: &mut Ui<'_>, items: &[Item], off: impl Fn(&str) -> bool) -> Option<&'static str> {
    let mut picked = None;
    for &(k, label) in items {
        if k == "-" {
            ui.menu_separator();
            continue;
        }
        let item = ui.menu_item(label).disabled(off(k));
        let item = if matches!(k, "delete" | "delete_remote" | "delete_tag" | "reset_hard") { item.danger() } else { item };
        if item.clicked() {
            picked = Some(k);
        }
    }
    picked
}

impl RepoTab {
    pub fn history_view(&mut self, ui: &mut Ui<'_>) {
        let p = style::pal(ui);
        let mut search = false;
        let mut clear = false;
        let filtered = !matches!(self.history.filter, LogFilter::None);
        ui.row().w_fill().p(4).gap(4).items_center().children(|ui| {
            // Như bản GPUI: lọc khi Enter (mỗi lần lọc là một lần `git log`); xoá trắng ô thì bỏ lọc.
            let r = ui.text_input(&mut self.history.query).placeholder(t!("repo.search.placeholder")).icon(IconName::Search).small().response();
            search = r.submitted() || (r.changed() && filtered && self.history.query.trim().is_empty());
            if !self.history.query.is_empty() || filtered {
                clear = ui.button(t!("history.clear_filter")).small().ghost().clicked();
            }
        });
        ui.separator();
        if clear {
            self.history.query.clear();
            search = true;
        }
        if search {
            self.history.reload(&self.repo);
        }
        self.patch_dialog(ui);
        let remotes: std::collections::HashSet<String> =
            self.refs.iter().filter(|r| r.kind == branchpad_core::git::RefKind::Remote).map(|r| r.name.clone()).collect();
        let head = self.status.branch.clone();
        let h = &mut self.history;
        if h.commits.is_empty() {
            if h.loading {
                crate::detail::loading(ui, t!("history.loading"));
                return;
            }
            ui.column().fill().items_center().justify_center().gap(4).children(|ui| {
                let text = if h.query.trim().is_empty() { t!("history.empty.no_commits") } else { t!("history.empty.no_match") };
                ui.text(text).muted().text_size(style::SM);
                if let Some(e) = &h.error {
                    ui.text(e).text_size(XS).text_color(p.danger).selectable();
                }
            });
            return;
        }
        let show_graph = matches!(h.filter, LogFilter::None);
        let lanes = if show_graph { h.lanes.min(MAX_LANES) } else { 0 };
        let graph_w = if show_graph { LANE_W * lanes as f32 + 8.0 } else { 8.0 };
        // Hàng tiêu đề cột.
        ui.canvas(cpui::Sizing::FILL, 24).paint(|pt| {
            let (w, hh) = pt.size();
            pt.rect(Rect::new(0.0, 0.0, w, hh), p.card.alpha(0.75));
            let f = font_xs().bold();
            text_v(pt, f, graph_w + 8.0, hh, "Description", p.muted);
            if w > 560.0 {
                text_v(pt, f, w - DATE_W - HASH_W - AUTHOR_W - 16.0, hh, "Author", p.muted);
            }
            text_v(pt, f, w - DATE_W - HASH_W - 4.0 + 6.0, hh, "Commit", p.muted);
            if w > 560.0 {
                let tw = pt.measure(f, "Date");
                text_v(pt, f, w - tw - 8.0, hh, "Date", p.muted);
            }
        });
        ui.separator();
        // Lỗi khi tải thêm: danh sách đã có vẫn giữ.
        if let Some(e) = &h.error {
            ui.row().w_fill().px(8).py(2).bg(p.danger.alpha(0.12)).children(|ui| {
                ui.text(e).text_size(XS).text_color(p.danger).selectable();
            });
        }
        let now = branchpad_core::now_unix();
        let mut clicked = None;
        let mut menu: Option<(&'static str, String)> = None;
        let mut ref_menu: Option<(&'static str, String)> = None;
        let mut near_end = false;
        let (commits, graph, selected) = (&h.commits, &h.graph, &h.selected);
        let list = ui.list(commits.len()).row_height(style::row_h()).fill().show(|ui, i| {
            if i + 50 >= commits.len() {
                near_end = true;
            }
            let c = &commits[i];
            let g = &graph[i];
            let sel = selected.as_deref() == Some(c.id.as_str());
            let when = crate::i18n::relative_time(c.time, now);
            let r = row(ui, ("c", &c.id), style::row_h(), sel, &p, |pt, _| commit_row(pt, &p, c, g, sel, show_graph, graph_w, &when, &remotes));
            if r.clicked() {
                clicked = Some(c.id.clone());
            }
            if r.double_clicked() {
                menu = Some(("dbl", c.id.clone()));
            }
            ui.context_menu(&r.r).children(|ui| {
                // Mỗi nhánh / tag trên commit một menu con đầy đủ như ở cột trái (bản GPUI `history.rs:134`).
                for rf in &c.refs {
                    let current = rf.starts_with("HEAD -> ");
                    let name = rf.strip_prefix("HEAD -> ").unwrap_or(rf);
                    if name == "HEAD" || name.ends_with("/HEAD") {
                        continue;
                    }
                    let (title, icon, items, target): (String, IconName, &[Item], &str) = if let Some(tag) = name.strip_prefix("tag: ") {
                        (t!("history.menu.ref_tag", name = tag), IconName::Star, &tag_menu(), tag)
                    } else if remotes.contains(name) {
                        (t!("history.menu.ref_remote", name = name), IconName::Globe, &remote_branch_menu(), name)
                    } else {
                        (t!("history.menu.ref_branch", name = name), IconName::GitBranch, &local_branch_menu(), name)
                    };
                    let current = current || head.as_deref() == Some(name);
                    let off = |k: &str| current && matches!(k, "checkout" | "merge" | "rebase" | "delete");
                    ui.submenu(title).icon(icon).children(|ui| {
                        if let Some(k) = menu_items(ui, items, off) {
                            ref_menu = Some((k, target.to_string()));
                        }
                    });
                }
                if !c.refs.is_empty() {
                    ui.menu_separator();
                }
                if let Some(k) = menu_items(ui, &commit_menu(), |_| false) {
                    menu = Some((k, c.id.clone()));
                }
            });
        });
        // Cuộn tới commit chọn từ nhánh / tag / blame khi nó đã có trong danh sách.
        if let Some(i) = h.reveal.as_ref().and_then(|id| commits.iter().position(|c| c.id == *id)) {
            ui.scroll_to_row(&list, i);
            h.reveal = None;
        }
        if near_end {
            h.load_more(&self.repo);
        }
        if let Some(id) = clicked {
            self.show_commit(id);
        }
        if let Some((k, name)) = ref_menu {
            self.ref_action(k, name);
        }
        if let Some((k, id)) = menu {
            match k {
                "copy" => {
                    ui.copy_text(&id);
                    self.note(t!("commands.done.copy_hash", short = &id[..id.len().min(8)]), false);
                }
                "dbl" => self.double_click_commit(id),
                "patch" => {
                    ui.show_file_dialog("patch-save", FileDialog::open_folder().title(t!("commands.patch.save_prompt")));
                    self.history.patch_for = Some(id);
                }
                _ => self.commit_action(k, id),
            }
        }
    }

    /// Đã chọn thư mục lưu patch: `git format-patch` ở nền, xong báo tên file.
    fn patch_dialog(&mut self, ui: &mut Ui<'_>) {
        match ui.file_dialog_outcome("patch-save") {
            Some(FileDialogOutcome::Chosen([dir, ..])) => {
                let Some(id) = self.history.patch_for.take() else { return };
                let dir = dir.clone();
                self.jobs.run_text(&self.repo, t!("commands.busy.format_patch").into(), false, move |r| {
                    let file = r.format_patch(&id, &dir).map_err(|e| e.to_string())?;
                    Ok(t!("commands.done.patch_created", file = file.display()))
                });
            }
            Some(_) => self.history.patch_for = None,
            None => {}
        }
    }

    /// Nút "Patch…" trên thanh công cụ: chọn file patch rồi áp (`git am` / `git apply`) ở nền.
    pub fn apply_patch_dialog(&mut self, ui: &mut Ui<'_>, open: bool) {
        if open {
            ui.show_file_dialog("patch-apply", FileDialog::open_file().title(t!("commands.patch.apply_prompt")));
        }
        if let Some([file, ..]) = ui.file_dialog_result("patch-apply") {
            let file = file.clone();
            let name = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            self.git(t!("commands.busy.apply_patch").into(), t!("commands.done.apply_patch", name = name), move |r| r.apply_patch_file(&file));
        }
    }

    /// Việc chọn ở menu commit (bản GPUI `commands.rs:29`): chữ đang chạy / xong riêng cho từng việc.
    pub fn commit_action(&mut self, k: &str, id: String) {
        let short: String = id.chars().take(8).collect();
        match k {
            "checkout" => self.confirm = Some((Confirm::CheckoutCommit(id), false)),
            "branch" => self.prompt = Some((Prompt::NewBranch { start: Some(id) }, String::new(), false)),
            "tag" => self.prompt = Some((Prompt::NewTag { rev: id }, String::new(), false)),
            "cherry_pick" => self.git(t!("commands.busy.cherry_pick").into(), t!("commands.done.cherry_pick", short = short), move |r| r.cherry_pick(&id)),
            "revert" => {
                let merge = self.history.commits.iter().find(|c| c.id == id).is_some_and(|c| c.parents.len() > 1);
                self.git(t!("commands.busy.revert").into(), t!("commands.done.revert", short = short), move |r| r.revert(&id, merge));
            }
            "reset_soft" => self.git(t!("commands.busy.reset").into(), t!("commands.done.reset_soft").into(), move |r| r.reset(&id, ResetMode::Soft)),
            "reset_mixed" => self.git(t!("commands.busy.reset").into(), t!("commands.done.reset_mixed").into(), move |r| r.reset(&id, ResetMode::Mixed)),
            "reset_hard" => self.confirm = Some((Confirm::ResetHard(id), false)),
            "rebase_i" => self.start_interactive_rebase(id),
            _ => {}
        }
    }
}

/// Một dòng commit: đồ thị, nhãn ref, tóm tắt, tác giả (avatar), mã, ngày.
#[allow(clippy::too_many_arguments)]
fn commit_row(
    pt: &mut cpui::Painter<'_>,
    p: &Pal,
    c: &Commit,
    g: &GraphRow,
    sel: bool,
    show_graph: bool,
    graph_w: f32,
    when: &str,
    remotes: &std::collections::HashSet<String>,
) {
    let (w, h) = pt.size();
    let (fg, muted) = row_colors(p, sel);
    let row_bg = if sel { p.active } else { p.bg };
    if show_graph {
        for l in g.lines.iter().filter(|l| l.from_lane < MAX_LANES && l.to_lane < MAX_LANES) {
            draw_line(pt, l);
        }
        if g.lane < MAX_LANES {
            let (cx, cy) = (lane_x(g.lane), h / 2.0);
            let col = lane_color(g.color);
            pt.rounded(Rect::new(cx - 5.0, cy - 5.0, 10.0, 10.0), 5.0, col);
            if !g.is_merge {
                // Chấm rỗng: lòng chấm màu nền dòng.
                pt.rounded(Rect::new(cx - 2.5, cy - 2.5, 5.0, 5.0), 2.5, if sel && !p.dark { p.bg } else { row_bg });
            }
        }
    }
    let show_cols = w > 560.0;
    let right = DATE_W + HASH_W + if show_cols { AUTHOR_W + 16.0 } else { 4.0 };
    let mut x = graph_w + 8.0;
    // Nhãn ref (tối đa 4).
    let lane_c = lane_color(g.color);
    for rf in c.refs.iter().take(4) {
        let (icon, label) = if let Some(b) = rf.strip_prefix("HEAD -> ") {
            (IconName::Check, b)
        } else if let Some(tag) = rf.strip_prefix("tag: ") {
            (IconName::Star, tag)
        } else if remotes.contains(rf.as_str()) || rf.ends_with("/HEAD") {
            (IconName::Globe, rf.as_str())
        } else {
            (IconName::GitBranch, rf.as_str())
        };
        let f = if rf.starts_with("HEAD") { font_xs().bold() } else { font_xs() };
        let tw = pt.measure(f, label).min(140.0);
        let pw = tw + 26.0;
        if x + pw > w - right - 60.0 {
            break;
        }
        let (border, bg) = if sel && p.dark { (p.on_primary.alpha(0.4), p.on_primary.alpha(0.18)) } else { (lane_c.alpha(0.5), lane_c.alpha(0.14)) };
        let y = (h - 18.0) / 2.0;
        pt.rounded(Rect::new(x, y, pw, 18.0), 4.0, border);
        pt.rounded(Rect::new(x + 1.0, y + 1.0, pw - 2.0, 16.0), 3.0, if sel { p.active } else { p.bg });
        pt.rounded(Rect::new(x + 1.0, y + 1.0, pw - 2.0, 16.0), 3.0, bg);
        pt.icon(icon, Rect::new(x + 4.0, y + 3.0, 12.0, 12.0), fg);
        let l = fit(pt, f, label, 140.0);
        text_v(pt, f, x + 20.0, h, &l, fg);
        x += pw + 4.0;
    }
    let s = fit(pt, font(), &c.summary, w - right - x - 8.0);
    text_v(pt, font(), x, h, &s, fg);
    if show_cols {
        let ax = w - right + 8.0;
        let ac = author_color(&c.author);
        pt.rounded(Rect::new(ax, (h - 16.0) / 2.0, 16.0, 16.0), 8.0, ac);
        let init: String = c.author.chars().next().map(|ch| ch.to_uppercase().collect()).unwrap_or_default();
        let iw = pt.measure(Font::ui(10.0).bold(), &init);
        pt.text(Font::ui(10.0).bold(), (ax + 8.0 - iw / 2.0, (h - 12.5) / 2.0), &init, Color::hex(0xffffff));
        let a = fit(pt, font_xs(), &c.author, AUTHOR_W - 24.0);
        text_v(pt, font_xs(), ax + 22.0, h, &a, muted);
    }
    // Ô mã commit.
    let hx = w - DATE_W - HASH_W - 4.0;
    let chip = if sel && p.dark { p.on_primary.alpha(0.2) } else { p.card.alpha(0.6) };
    pt.rounded(Rect::new(hx, (h - 18.0) / 2.0, HASH_W - 4.0, 18.0), 4.0, chip);
    let short = c.short_id().chars().take(7).collect::<String>();
    let sw = pt.measure(mono_xs(), &short);
    text_v(pt, mono_xs(), hx + (HASH_W - 4.0 - sw) / 2.0, h, &short, muted);
    if show_cols {
        let dw = pt.measure(font_xs(), when);
        text_v(pt, font_xs(), w - dw - 8.0, h, when, muted);
    }
}

#[cfg(test)]
mod tests {
    use crate::detail::tests::{git, open_tab, temp_repo, wait};
    use std::io::Write;

    /// Repo có `n` commit nối tiếp nhau "c1".."cn" (tạo nhanh bằng `git fast-import`), tag `old` ở commit đầu.
    fn long_repo(name: &str, n: usize) -> std::path::PathBuf {
        let dir = temp_repo(name);
        let mut stream = String::new();
        for i in 1..=n {
            stream.push_str(&format!("commit refs/heads/main\ncommitter T <t@t> {} +0000\ndata <<E\nc{i}\nE\n", 1_600_000_000 + i));
            if i == 1 {
                stream.push_str("from refs/heads/main^0\n");
            }
            stream.push('\n');
        }
        let mut child = std::process::Command::new("git")
            .arg("-C")
            .arg(&dir)
            .args(["fast-import", "--quiet", "--force"])
            .stdin(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(stream.as_bytes()).unwrap();
        assert!(child.wait().unwrap().success());
        git(&dir, &["reset", "-q", "--hard", "main"]);
        git(&dir, &["tag", "old", "main~449"]);
        dir
    }

    /// Bấm tag ở commit chưa tải tới: đọc tiếp các trang ở nền tới khi có, chọn và mở chi tiết commit đó.
    #[test]
    fn reveal_loads_until_found() {
        let dir = long_repo("reveal", 450);
        let mut tab = open_tab(&dir);
        assert_eq!(tab.history.commits.len(), super::PAGE);
        let old = tab.refs.iter().find(|r| r.name == "old").unwrap().oid.clone();
        tab.reveal_commit(&old);
        wait(&mut tab, |t| t.history.commits.iter().any(|c| c.id == old) && matches!(t.detail, crate::detail::Detail::Commit { .. }));
        assert_eq!(tab.history.selected.as_deref(), Some(old.as_str()));
        assert_eq!(tab.history.reveal.as_deref(), Some(old.as_str()), "the view scrolls to it");
        // Số làn tính trên mọi dòng đã tải.
        assert_eq!(tab.history.lanes, 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Lọc chạy ở nền; xoá lọc đọc lại cả lịch sử.
    #[test]
    fn filter_runs_in_background() {
        let dir = long_repo("filter", 450);
        let mut tab = open_tab(&dir);
        tab.history.query = "c44".into();
        tab.history.reload(&tab.repo);
        assert!(tab.history.loading);
        wait(&mut tab, |t| !t.history.loading);
        let mut got: Vec<&str> = tab.history.commits.iter().map(|c| c.summary.as_str()).collect();
        got.sort();
        assert_eq!(got.len(), 11, "{got:?}");
        tab.history.query.clear();
        tab.history.reload(&tab.repo);
        wait(&mut tab, |t| !t.history.loading);
        assert_eq!(tab.history.commits.len(), super::PAGE);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
