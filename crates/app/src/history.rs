//! Cột giữa, phần trên (bản GPUI `repo_view/history.rs`): ô lọc, hàng tiêu đề cột, đồ thị nhánh + danh sách
//! commit (tải dần, chỉ dựng dòng đang hiện), menu chuột phải.

use branchpad_core::git::{Anchor, Commit, GraphBuilder, GraphRow, LogFilter, LogQuery, Repo};
use cpui::{Color, Font, IconName, Rect, Ui};

use crate::detail::Detail;
use crate::repo::RepoTab;
use crate::style::{self, lane_color, Pal, ROW_H, XS};
use crate::widgets::{fit, font, font_xs, mono_xs, row, row_colors, text_v};
use crate::t;

const PAGE: usize = 400;
const LANE_W: f32 = 14.0;
const MAX_LANES: usize = 16;
const AUTHOR_W: f32 = 140.0;
const HASH_W: f32 = 68.0;
const DATE_W: f32 = 110.0;

#[derive(Default)]
pub struct History {
    pub commits: Vec<Commit>,
    pub graph: Vec<GraphRow>,
    builder: GraphBuilder,
    done: bool,
    pub query: String,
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
                if !self.commits.is_empty() {
                    self.error = Some(e.to_string());
                }
            }
        }
    }
}

fn anchor_y(a: Anchor) -> f32 {
    match a {
        Anchor::Top => 0.0,
        Anchor::Center => ROW_H / 2.0,
        Anchor::Bottom => ROW_H,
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

impl RepoTab {
    pub fn history_view(&mut self, ui: &mut Ui<'_>) {
        let p = style::pal(ui);
        let mut search = false;
        let mut clear = false;
        ui.row().w_fill().p(4).gap(4).items_center().children(|ui| {
            search = ui.text_input(&mut self.history.query).placeholder(t!("repo.search.placeholder")).icon(IconName::Search).small().changed();
            if !self.history.query.is_empty() {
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
        let remotes: std::collections::HashSet<String> =
            self.refs.iter().filter(|r| r.kind == branchpad_core::git::RefKind::Remote).map(|r| r.name.clone()).collect();
        let h = &mut self.history;
        if h.commits.is_empty() {
            ui.column().fill().items_center().justify_center().children(|ui| {
                let text = if h.query.trim().is_empty() { t!("history.empty.no_commits") } else { t!("history.empty.no_match") };
                ui.text(text).muted().text_size(style::SM);
                if let Some(e) = &h.error {
                    ui.text(e).text_size(XS).text_color(p.danger);
                }
            });
            return;
        }
        let show_graph = matches!(h.filter, LogFilter::None);
        let lanes = if show_graph { h.graph.iter().take(200).map(|g| g.width).max().unwrap_or(1).min(MAX_LANES) } else { 0 };
        let graph_w = if show_graph { LANE_W * lanes as f32 + 8.0 } else { 8.0 };
        let wide = ui.window_size().0 > 0.0;
        // Hàng tiêu đề cột.
        let header_w = std::cell::Cell::new(0.0f32);
        ui.canvas(cpui::Sizing::FILL, 24).paint(|pt| {
            let (w, hh) = pt.size();
            header_w.set(w);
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
        let _ = wide;
        let now = branchpad_core::now_unix();
        let mut clicked = None;
        let mut menu: Option<(&'static str, String)> = None;
        let mut near_end = false;
        let (commits, graph, selected) = (&h.commits, &h.graph, &h.selected);
        ui.list(commits.len()).row_height(ROW_H).fill().show(|ui, i| {
            if i + 50 >= commits.len() {
                near_end = true;
            }
            let c = &commits[i];
            let g = &graph[i];
            let sel = selected.as_deref() == Some(c.id.as_str());
            let when = crate::i18n::relative_time(c.time, now);
            let r = row(ui, ("c", &c.id), ROW_H, sel, &p, |pt, _| commit_row(pt, &p, c, g, sel, show_graph, graph_w, &when, &remotes));
            if r.clicked() {
                clicked = Some(c.id.clone());
            }
            if r.double_clicked() {
                menu = Some(("dbl", c.id.clone()));
            }
            ui.context_menu(&r.r).children(|ui| {
                for rf in &c.refs {
                    let name = rf.strip_prefix("HEAD -> ").unwrap_or(rf);
                    if let Some(tag) = name.strip_prefix("tag: ") {
                        ui.submenu(t!("history.menu.ref_tag", name = tag)).children(|ui| {
                            if ui.menu_item(t!("sidebar.menu.checkout")).clicked() {
                                menu = Some(("ref:checkout_tag", tag.to_string()));
                            }
                            if ui.menu_item(t!("sidebar.menu.delete")).danger().clicked() {
                                menu = Some(("ref:delete_tag", tag.to_string()));
                            }
                        });
                    } else if name != "HEAD" && !name.ends_with("/HEAD") {
                        let remote = remotes.contains(name);
                        let title = if remote { t!("history.menu.ref_remote", name = name) } else { t!("history.menu.ref_branch", name = name) };
                        ui.submenu(title).children(|ui| {
                            if remote {
                                if ui.menu_item(t!("sidebar.menu.track")).clicked() {
                                    menu = Some(("ref:track", name.to_string()));
                                }
                            } else if ui.menu_item(t!("sidebar.menu.checkout")).clicked() {
                                menu = Some(("ref:checkout", name.to_string()));
                            }
                            if ui.menu_item(t!("sidebar.menu.merge")).clicked() {
                                menu = Some(("ref:merge", name.to_string()));
                            }
                            if ui.menu_item(t!("sidebar.menu.rebase")).clicked() {
                                menu = Some(("ref:rebase", name.to_string()));
                            }
                        });
                    }
                }
                if !c.refs.is_empty() {
                    ui.menu_separator();
                }
                let items: [(&'static str, &str); 12] = [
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
                    ("copy", "Copy hash"),
                ];
                for (k, label) in items {
                    if k == "-" {
                        ui.menu_separator();
                    } else {
                        let item = ui.menu_item(label);
                        let item = if k == "reset_hard" { item.danger() } else { item };
                        if item.clicked() {
                            menu = Some((k, c.id.clone()));
                        }
                    }
                }
            });
        });
        if near_end {
            h.load_more(&self.repo);
        }
        if let Some(id) = clicked {
            self.history.selected = Some(id.clone());
            self.detail = Detail::commit(&self.repo, &id);
        }
        if let Some((k, v)) = menu {
            match k {
                "copy" => {
                    ui.copy_text(&v);
                    self.note(format!("Copied {}", &v[..v.len().min(8)]), false);
                }
                "dbl" => self.double_click_commit(v),
                _ if k.starts_with("ref:") => self.ref_action(&k[4..], v),
                _ => self.commit_action(k, v),
            }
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
