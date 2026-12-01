//! Tìm chữ trong cả thư mục (Cmd+Shift+F) như VSCode: một tab ở cột trái, kết quả gom theo file,
//! bấm kết quả mở file ở trình soạn mà danh sách vẫn giữ nguyên để mở tiếp các file liên quan.

use std::collections::HashSet;
use std::time::Duration;

use branchpad_core::git::GrepMatch;
use gpui::{
    div, prelude::*, px, AnyElement, Context, Entity, FontWeight, HighlightStyle, MouseButton, MouseDownEvent,
    SharedString, StyledText, UniformListScrollHandle, Window,
};
use gpui_component::{
    button::{Button, ButtonVariants},
    h_flex,
    input::{Input, InputState},
    v_flex, ActiveTheme, Icon, IconName, Sizable,
};

use super::{RepoView, SidebarTab};
use crate::actions::FindInFiles;
use crate::icons::file_icon;
use crate::ui::{list_row, split_path, MONO};

const FIND_LIMIT: usize = 2000;
/// Gõ xong chừng này thì tự tìm (không cần Enter).
const FIND_DEBOUNCE: Duration = Duration::from_millis(350);
const FIND_MIN_CHARS: usize = 2;

pub struct FindState {
    pub(super) input: Entity<InputState>,
    results: Vec<GrepMatch>,
    /// Từ khóa của lần tìm đã cho ra `results` (để tô sáng).
    query: String,
    searching: bool,
    /// Lần tìm gần nhất lỗi (git grep thất bại): hiện thông báo kèm nút thử lại.
    failed: Option<String>,
    /// Đã chạy ít nhất một lần (để phân biệt "chưa tìm" với "0 kết quả").
    searched: bool,
    collapsed: HashSet<String>,
    selected: Option<usize>,
    scroll: UniformListScrollHandle,
    /// Tăng mỗi lần gõ / tìm: kết quả của lần tìm cũ bị bỏ.
    generation: usize,
}

impl FindState {
    pub fn new(input: Entity<InputState>) -> Self {
        Self {
            input,
            results: Vec::new(),
            query: String::new(),
            searching: false,
            failed: None,
            searched: false,
            collapsed: HashSet::new(),
            selected: None,
            scroll: UniformListScrollHandle::new(),
            generation: 0,
        }
    }

    /// Dòng hiển thị: tiêu đề file (số kết quả) rồi các dòng khớp của file đó (nếu không thu gọn).
    fn rows(&self) -> Vec<FindRow> {
        let mut rows = Vec::new();
        let mut i = 0;
        while i < self.results.len() {
            let path = &self.results[i].path;
            let mut j = i;
            while j < self.results.len() && self.results[j].path == *path {
                j += 1;
            }
            rows.push(FindRow::File { first: i, count: j - i });
            if !self.collapsed.contains(path) {
                rows.extend((i..j).map(FindRow::Match));
            }
            i = j;
        }
        rows
    }

    fn file_count(&self) -> usize {
        let mut n = 0;
        let mut last: Option<&str> = None;
        for m in &self.results {
            if last != Some(m.path.as_str()) {
                n += 1;
                last = Some(&m.path);
            }
        }
        n
    }
}

enum FindRow {
    File { first: usize, count: usize },
    Match(usize),
}

/// Cắt dòng khớp để từ khóa luôn nằm trong vùng nhìn thấy, rồi tô sáng mọi chỗ khớp (không phân biệt hoa thường).
fn match_snippet(text: &str, query: &str) -> (String, Vec<std::ops::Range<usize>>) {
    let text = text.trim();
    let (lower, q) = (text.to_lowercase(), query.to_lowercase());
    // to_lowercase có thể đổi độ dài byte (ký tự lạ): khi đó không tô sáng, tránh lệch vị trí.
    if q.is_empty() || lower.len() != text.len() {
        return (text.to_string(), Vec::new());
    }
    let first = lower.find(&q);
    let mut start = 0;
    let mut prefix = "";
    if let Some(pos) = first {
        if text[..pos].chars().count() > 24 {
            // Lùi 20 ký tự trước chỗ khớp đầu tiên.
            start = text[..pos].char_indices().rev().nth(19).map_or(0, |(i, _)| i);
            prefix = "…";
        }
    }
    let body = &text[start..];
    let mut out = format!("{prefix}{body}");
    let mut ranges = Vec::new();
    let lbody = &lower[start..];
    let mut from = 0;
    while let Some(p) = lbody[from..].find(&q) {
        let s = from + p;
        ranges.push(prefix.len() + s..prefix.len() + s + q.len());
        from = s + q.len();
    }
    // Dòng quá dài (file nén): chỉ giữ đầu dòng, bỏ các chỗ khớp nằm ngoài phần giữ lại.
    if out.len() > 400 {
        let mut cut = 400;
        while !out.is_char_boundary(cut) {
            cut -= 1;
        }
        out.truncate(cut);
        ranges.retain(|r| r.end <= cut);
    }
    (out, ranges)
}

impl RepoView {
    pub(super) fn on_find_in_files(&mut self, _: &FindInFiles, window: &mut Window, cx: &mut Context<Self>) {
        self.switch_sidebar(SidebarTab::Search, cx);
        let input = self.find.input.clone();
        window.defer(cx, move |window, cx| {
            input.update(cx, |s, cx| s.focus(window, cx));
        });
    }

    /// Gõ ký tự: chờ một nhịp rồi tự tìm; xóa hết thì xóa luôn kết quả.
    pub(super) fn find_typed(&mut self, query: String, cx: &mut Context<Self>) {
        self.find.generation += 1;
        let generation = self.find.generation;
        if query.trim().is_empty() {
            self.run_find(String::new(), cx);
            return;
        }
        if query.chars().count() < FIND_MIN_CHARS {
            return;
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(FIND_DEBOUNCE).await;
            this.update(cx, |this, cx| {
                if this.find.generation == generation {
                    this.run_find(query, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn run_find(&mut self, query: String, cx: &mut Context<Self>) {
        self.find.generation += 1;
        let generation = self.find.generation;
        self.find.selected = None;
        if query.is_empty() {
            self.find.results.clear();
            self.find.collapsed.clear();
            self.find.query.clear();
            self.find.searched = false;
            self.find.searching = false;
            self.find.failed = None;
            cx.notify();
            return;
        }
        self.find.searching = true;
        cx.notify();
        let q = query.clone();
        self.spawn_git(
            None,
            cx,
            // Gói lỗi vào kết quả: nếu để lỗi thoát ra ngoài thì `searching` kẹt mãi ở trạng thái đang tìm.
            move |r| Ok(r.grep(&q, FIND_LIMIT).map_err(|e| e.to_string())),
            move |this, outcome, _| {
                if this.find.generation != generation {
                    return;
                }
                this.find.searching = false;
                this.find.query = query;
                this.find.searched = true;
                this.find.collapsed.clear();
                match outcome {
                    Ok(results) => {
                        this.find.results = results;
                        this.find.failed = None;
                    }
                    Err(e) => {
                        this.find.results.clear();
                        this.find.failed = Some(e);
                    }
                }
            },
        );
    }

    fn render_find_empty(&self, cx: &mut Context<Self>) -> AnyElement {
        let (primary, muted, danger) = {
            let t = cx.theme();
            (t.primary, t.muted_foreground, t.danger)
        };
        let query = self.find.input.read(cx).value().to_string();
        let (icon, color, title, hint) = if self.find.searching {
            (IconName::Loader, primary, t!("overlay.find.searching").to_string(), String::new())
        } else if let Some(err) = &self.find.failed {
            (IconName::TriangleAlert, danger, t!("overlay.find.failed").to_string(), err.clone())
        } else if self.find.searched {
            (
                IconName::Search,
                muted,
                t!("overlay.find.none", q = self.find.query.clone()).to_string(),
                t!("overlay.find.none_hint").to_string(),
            )
        } else {
            (IconName::Search, primary, t!("overlay.find.idle").to_string(), t!("overlay.find.idle_hint").to_string())
        };
        // Có nút hành động khi tìm lỗi (thử lại) hoặc không ra kết quả (xóa từ khóa để tìm lại).
        let action = if self.find.failed.is_some() {
            Some(("find-retry", t!("overlay.find.retry").to_string(), true))
        } else if self.find.searched {
            Some(("find-clear", t!("overlay.find.clear").to_string(), false))
        } else {
            None
        };
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap_3()
            .px_4()
            .text_center()
            .child(
                div()
                    .size(px(48.))
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(color.opacity(0.12))
                    .text_color(color)
                    .child(Icon::new(icon).size_6()),
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(title))
                    .child(div().text_xs().text_color(muted).child(hint)),
            )
            .children(action.map(|(id, label, retry)| {
                Button::new(id).label(label).small().outline().on_click(cx.listener(move |this, _, window, cx| {
                    if retry {
                        let q = query.clone();
                        this.run_find(q, cx);
                    } else {
                        this.find.input.update(cx, |s, cx| s.set_value("", window, cx));
                        this.run_find(String::new(), cx);
                        this.find.input.update(cx, |s, cx| s.focus(window, cx));
                    }
                }))
            }))
            .into_any_element()
    }

    pub(super) fn render_search(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let t = cx.theme();
        let (border, muted, primary) = (t.border, t.muted_foreground, t.primary);
        let f = &self.find;
        let has_results = !f.results.is_empty();
        let count = f.rows().len();
        let summary: SharedString = if f.searching && has_results {
            t!("overlay.find.searching").into()
        } else if has_results && f.results.len() >= FIND_LIMIT {
            t!("overlay.find.limit", n = FIND_LIMIT).into()
        } else if has_results {
            t!("overlay.find.summary", n = f.results.len(), files = f.file_count()).into()
        } else {
            SharedString::default()
        };
        let all_collapsed = has_results && f.collapsed.len() >= f.file_count();
        let workdir = self.repo.workdir().to_path_buf();

        let header = v_flex()
            .px_2()
            .pt_2()
            .pb_1p5()
            .gap_1p5()
            .flex_none()
            .border_b_1()
            .border_color(border)
            .child(
                h_flex()
                    .h(px(20.))
                    .items_center()
                    .gap_1()
                    .child(Icon::new(IconName::Search).size_4().text_color(primary))
                    .child(
                        div()
                            .flex_1()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(t!("overlay.find.title")),
                    )
                    .when(has_results, |d| {
                        d.child(
                            Button::new("find-toggle-all")
                                .icon(if all_collapsed { IconName::ChevronsUpDown } else { IconName::ChevronUp })
                                .xsmall()
                                .ghost()
                                .tooltip(if all_collapsed { t!("overlay.find.expand_all") } else { t!("overlay.find.collapse_all") })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if all_collapsed {
                                        this.find.collapsed.clear();
                                    } else {
                                        let paths = this.find.results.iter().map(|m| m.path.clone());
                                        this.find.collapsed.extend(paths);
                                    }
                                    cx.notify();
                                })),
                        )
                    }),
            )
            .child(
                Input::new(&f.input)
                    .small()
                    .cleanable(true),
            )
            .child(div().h(px(14.)).text_xs().text_color(muted).child(summary));

        let body: AnyElement = if !has_results {
            self.render_find_empty(cx)
        } else {
            let query = f.query.clone();
            let scroll = f.scroll.clone();
            gpui::uniform_list(
                "find-results",
                count,
                cx.processor(move |this, range: std::ops::Range<usize>, _window, cx| {
                    let rows = this.find.rows();
                    let (muted, primary, border, warning, secondary) = {
                        let t = cx.theme();
                        (t.muted_foreground, t.primary, t.border, t.warning, t.secondary)
                    };
                    range
                        .filter_map(|n| rows.get(n).map(|r| (n, r)))
                        .map(|(n, row)| match *row {
                            FindRow::File { first, count } => {
                                let m = &this.find.results[first];
                                let collapsed = this.find.collapsed.contains(&m.path);
                                let (name, dir) = split_path(&m.path);
                                let (icon, color) = file_icon(&name, false, false);
                                let path = m.path.clone();
                                list_row(("find-file", n), false, cx)
                                    .gap_1p5()
                                    .bg(secondary)
                                    .child(
                                        Icon::new(if collapsed { IconName::ChevronRight } else { IconName::ChevronDown })
                                            .size_3()
                                            .text_color(muted),
                                    )
                                    .child(icon.size_4().text_color(color))
                                    .child(div().flex_none().font_weight(FontWeight::SEMIBOLD).child(name))
                                    .child(div().flex_1().truncate().text_xs().text_color(muted).child(dir))
                                    .child(
                                        div()
                                            .flex_none()
                                            .min_w(px(18.))
                                            .px(px(5.))
                                            .rounded_full()
                                            .text_center()
                                            .text_xs()
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(primary)
                                            .bg(primary.opacity(0.15))
                                            .child(count.to_string()),
                                    )
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                                            if !this.find.collapsed.remove(&path) {
                                                this.find.collapsed.insert(path.clone());
                                            }
                                            cx.notify();
                                        }),
                                    )
                            }
                            FindRow::Match(i) => {
                                let m = &this.find.results[i];
                                let selected = this.find.selected == Some(i);
                                let abs = workdir.join(&m.path);
                                let line = m.line_no;
                                let (snippet, ranges) = match_snippet(&m.text, &query);
                                let hl = HighlightStyle {
                                    color: Some(if selected { gpui::white() } else { warning }),
                                    font_weight: Some(FontWeight::BOLD),
                                    background_color: Some(warning.opacity(0.22)),
                                    ..Default::default()
                                };
                                let text = StyledText::new(snippet).with_highlights(ranges.into_iter().map(|r| (r, hl)));
                                list_row(("find-match", n), selected, cx)
                                    .pl(px(14.))
                                    .gap_0()
                                    // Đường dẫn dọc nối các dòng khớp với file như cây thư mục.
                                    .child(div().w(px(1.)).h_full().flex_none().bg(border))
                                    .child(
                                        div()
                                            .w(px(34.))
                                            .flex_none()
                                            .pr_2()
                                            .text_right()
                                            .text_xs()
                                            .opacity(0.55)
                                            .font_family(MONO)
                                            .child(line.to_string()),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .font_family(MONO)
                                            .text_xs()
                                            .child(text),
                                    )
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                                            this.find.selected = Some(i);
                                            this.open_in_editor(abs.clone(), Some(line), window, cx);
                                        }),
                                    )
                            }
                        })
                        .collect::<Vec<_>>()
                }),
            )
            .track_scroll(scroll)
            .size_full()
            .into_any_element()
        };
        v_flex()
            .size_full()
            .child(header)
            .child(div().flex_1().min_h_0().px_1().py_1().child(body))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::match_snippet;

    #[test]
    fn highlights_case_insensitive() {
        let (t, r) = match_snippet("  let Foo = foo();", "foo");
        assert_eq!(t, "let Foo = foo();");
        assert_eq!(r, vec![4..7, 10..13]);
    }

    #[test]
    fn long_and_unicode_lines_do_not_panic() {
        let line = format!("{}đây là foo {}", "ă".repeat(60), "é".repeat(500));
        let (t, r) = match_snippet(&line, "foo");
        assert!(t.starts_with('…'));
        for x in r {
            assert_eq!(&t[x], "foo");
        }
    }
}
