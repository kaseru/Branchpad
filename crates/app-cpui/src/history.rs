//! Cột giữa, phần trên: đồ thị nhánh + danh sách commit (tải dần, chỉ dựng dòng đang hiện).

use branchpad_core::git::{Anchor, Commit, GraphBuilder, GraphRow, LogFilter, LogQuery, Repo};
use cpui::{Color, Font, IconName, Rect, Sizing, Ui};

use crate::detail::Detail;
use crate::repo::RepoTab;
use crate::t;

/// Số commit mỗi lần tải.
const PAGE: usize = 400;
const ROW_H: f32 = 26.0;
const LANE_W: f32 = 14.0;

/// Màu các làn đồ thị (theo chỉ số màu của `GraphBuilder`).
const LANES: [u32; 8] = [0x4c8dff, 0x34c759, 0xff9f0a, 0xaf52de, 0xff375f, 0x32ade6, 0xffd60a, 0x8e8e93];

#[derive(Default)]
pub struct History {
    pub commits: Vec<Commit>,
    pub graph: Vec<GraphRow>,
    builder: GraphBuilder,
    /// Đã tải hết.
    done: bool,
    pub query: String,
    /// Bộ lọc của danh sách đang có (đổi thì tải lại).
    filter: LogFilter,
    pub selected: Option<String>,
    error: Option<String>,
}

impl History {
    pub fn reload(&mut self, repo: &Repo) {
        self.commits.clear();
        self.graph.clear();
        self.builder = GraphBuilder::new();
        self.done = false;
        self.filter = LogFilter::parse(&self.query);
        self.load_more(repo);
    }

    fn load_more(&mut self, repo: &Repo) {
        if self.done {
            return;
        }
        let q = LogQuery { skip: self.commits.len(), limit: PAGE, filter: self.filter.clone(), path: None };
        match repo.log(&q) {
            Ok(list) => {
                self.done = list.len() < PAGE;
                for c in list {
                    self.graph.push(self.builder.push(&c.id, &c.parents));
                    self.commits.push(c);
                }
                self.error = None;
            }
            Err(e) => {
                self.done = true;
                // Repo chưa có commit: git log báo lỗi, coi như danh sách trống.
                if !self.commits.is_empty() {
                    self.error = Some(e.to_string());
                }
            }
        }
    }
}

fn lane_color(i: usize) -> Color {
    Color::hex(LANES[i % LANES.len()])
}

fn anchor_y(a: Anchor) -> f32 {
    match a {
        Anchor::Top => 0.0,
        Anchor::Center => ROW_H / 2.0,
        Anchor::Bottom => ROW_H,
    }
}

/// Nhãn ref gọn: `HEAD -> main` → `main`, `tag: v1` → `v1`.
fn ref_label(r: &str) -> &str {
    r.strip_prefix("HEAD -> ").or_else(|| r.strip_prefix("tag: ")).unwrap_or(r)
}

impl RepoTab {
    pub fn history_view(&mut self, ui: &mut Ui<'_>) {
        let theme = ui.theme();
        let mut search = false;
        ui.row().w_fill().px(8).py(6).gap(6).items_center().children(|ui| {
            search = ui
                .text_input(&mut self.history.query)
                .placeholder(t!("repo.search.placeholder"))
                .icon(IconName::Search)
                .small()
                .clearable()
                .changed();
        });
        if search {
            self.history.reload(&self.repo);
        }
        let h = &mut self.history;
        if h.commits.is_empty() {
            ui.column().fill().items_center().justify_center().children(|ui| {
                let text = if h.query.trim().is_empty() { t!("history.empty.no_commits") } else { t!("history.empty.no_match") };
                ui.text(text).muted();
                if let Some(e) = &h.error {
                    ui.text(e).text_sm().text_color(theme.danger);
                }
            });
            return;
        }
        let show_graph = matches!(h.filter, LogFilter::None);
        let now = branchpad_core::now_unix();
        let mut clicked = None;
        let mut near_end = false;
        let (commits, graph, selected) = (&h.commits, &h.graph, &h.selected);
        ui.list(commits.len()).row_height(ROW_H).fill().show(|ui, i| {
            if i + 50 >= commits.len() {
                near_end = true;
            }
            let c = &commits[i];
            let g = &graph[i];
            let is_sel = selected.as_deref() == Some(c.id.as_str());
            let when = crate::i18n::relative_time(c.time, now);
            let r = ui
                .canvas(Sizing::FILL, ROW_H)
                .paint(|p| {
                    let (w, _) = p.size();
                    if is_sel {
                        p.rect(Rect::new(0.0, 0.0, w, ROW_H), theme.accent.alpha(0.18));
                    }
                    let mut x = 8.0;
                    if show_graph {
                        let lx = |lane: usize| 8.0 + lane as f32 * LANE_W + LANE_W / 2.0;
                        for l in &g.lines {
                            p.line((lx(l.from_lane), anchor_y(l.from)), (lx(l.to_lane), anchor_y(l.to)), 2.0, lane_color(l.color));
                        }
                        let (cx, cy) = (lx(g.lane), ROW_H / 2.0);
                        let r = if g.is_merge { 3.5 } else { 4.5 };
                        p.rounded(Rect::new(cx - r, cy - r, r * 2.0, r * 2.0), r, lane_color(g.color));
                        x = 8.0 + g.width.max(1) as f32 * LANE_W + 8.0;
                    }
                    let font = Font::ui(13.0);
                    let small = Font::ui(12.0);
                    for rf in &c.refs {
                        let label = ref_label(rf);
                        let tw = p.measure(small, label);
                        let head = rf.starts_with("HEAD");
                        let col = if head { theme.accent } else if rf.starts_with("tag: ") { theme.warning } else { theme.success };
                        p.rounded(Rect::new(x, 4.0, tw + 12.0, ROW_H - 8.0), 4.0, col.alpha(0.2));
                        p.text(small, (x + 6.0, 6.0), label, col);
                        x += tw + 18.0;
                    }
                    let right_w = 230.0;
                    let summary_w = w - x - right_w;
                    // Cắt tóm tắt theo bề rộng còn lại.
                    let mut s = if summary_w < 30.0 { "" } else { c.summary.as_str() };
                    if p.measure(font, s) > summary_w {
                        let mut end = s.len();
                        while end > 0 && p.measure(font, &s[..end]) > summary_w - 12.0 {
                            end = s[..end].char_indices().next_back().map_or(0, |(i, _)| i);
                        }
                        s = &s[..end];
                    }
                    p.text(font, (x, 5.0), s, theme.foreground);
                    if !s.is_empty() && s.len() < c.summary.len() {
                        p.text(font, (x + p.measure(font, s), 5.0), "…", theme.muted_foreground);
                    }
                    let author: String = c.author.chars().take(18).collect();
                    p.text(small, (w - right_w + 8.0, 6.0), author, theme.muted_foreground);
                    p.text(small, (w - 96.0, 6.0), &when, theme.muted_foreground);
                });
            if r.clicked() {
                clicked = Some(c.id.clone());
            }
        });
        if near_end {
            h.load_more(&self.repo);
        }
        if let Some(id) = clicked {
            self.history.selected = Some(id.clone());
            self.detail = Detail::commit(&self.repo, &id);
        }
    }
}
