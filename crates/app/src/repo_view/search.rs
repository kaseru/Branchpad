//! Tìm chữ trong cả thư mục (Cmd+Shift+F) như VSCode: một tab ở cột trái, kết quả gom theo file,
//! bấm kết quả mở file ở trình soạn mà danh sách vẫn giữ nguyên để mở tiếp các file liên quan.

use std::collections::HashSet;

use branchpad_core::git::GrepMatch;
use gpui::{
    div, prelude::*, px, AnyElement, Context, Entity, MouseButton, MouseDownEvent, UniformListScrollHandle, Window,
};
use gpui_component::{
    input::{Input, InputState},
    v_flex, ActiveTheme, Icon, IconName, Sizable,
};

use super::{RepoView, SidebarTab};
use crate::actions::FindInFiles;
use crate::ui::{list_row, split_path, MONO};

const FIND_LIMIT: usize = 2000;

pub struct FindState {
    pub(super) input: Entity<InputState>,
    results: Vec<GrepMatch>,
    searching: bool,
    /// Đã chạy ít nhất một lần (để phân biệt "chưa tìm" với "0 kết quả").
    searched: bool,
    collapsed: HashSet<String>,
    selected: Option<usize>,
    scroll: UniformListScrollHandle,
}

impl FindState {
    pub fn new(input: Entity<InputState>) -> Self {
        Self {
            input,
            results: Vec::new(),
            searching: false,
            searched: false,
            collapsed: HashSet::new(),
            selected: None,
            scroll: UniformListScrollHandle::new(),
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
}

enum FindRow {
    File { first: usize, count: usize },
    Match(usize),
}

impl RepoView {
    pub(super) fn on_find_in_files(&mut self, _: &FindInFiles, window: &mut Window, cx: &mut Context<Self>) {
        self.switch_sidebar(SidebarTab::Search, cx);
        let input = self.find.input.clone();
        window.defer(cx, move |window, cx| {
            input.update(cx, |s, cx| s.focus(window, cx));
        });
    }

    pub(super) fn run_find(&mut self, query: String, cx: &mut Context<Self>) {
        self.find.selected = None;
        self.find.collapsed.clear();
        if query.is_empty() {
            self.find.results.clear();
            self.find.searched = false;
            self.find.searching = false;
            cx.notify();
            return;
        }
        self.find.searching = true;
        cx.notify();
        self.spawn_git(
            None,
            cx,
            move |r| r.grep(&query, FIND_LIMIT),
            |this, results, _| {
                this.find.results = results;
                this.find.searching = false;
                this.find.searched = true;
            },
        );
    }

    pub(super) fn render_search(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let t = cx.theme();
        let (border, muted) = (t.border, t.muted_foreground);
        let f = &self.find;
        let count = f.rows().len();
        let files = f.rows().iter().filter(|r| matches!(r, FindRow::File { .. })).count();
        let status = if f.searching {
            t!("overlay.find.searching").to_string()
        } else if !f.searched {
            String::new()
        } else if f.results.len() >= FIND_LIMIT {
            t!("overlay.find.limit", n = FIND_LIMIT)
        } else {
            t!("overlay.find.summary", n = f.results.len(), files = files)
        };
        let workdir = self.repo.workdir().to_path_buf();
        v_flex()
            .size_full()
            .child(
                v_flex()
                    .p_2()
                    .gap_1()
                    .flex_none()
                    .border_b_1()
                    .border_color(border)
                    .child(Input::new(&f.input).small())
                    .child(div().h(px(16.)).text_xs().text_color(muted).child(status)),
            )
            .child(
                div().flex_1().min_h_0().child(
                    gpui::uniform_list(
                        "find-results",
                        count,
                        cx.processor(move |this, range: std::ops::Range<usize>, _window, cx| {
                            let rows = this.find.rows();
                            let (muted, primary) = {
                                let t = cx.theme();
                                (t.muted_foreground, t.primary)
                            };
                            range
                                .filter_map(|n| rows.get(n).map(|r| (n, r)))
                                .map(|(n, row)| match *row {
                                    FindRow::File { first, count } => {
                                        let m = &this.find.results[first];
                                        let collapsed = this.find.collapsed.contains(&m.path);
                                        let (name, dir) = split_path(&m.path);
                                        let path = m.path.clone();
                                        list_row(("find-file", n), false, cx)
                                            .child(
                                                Icon::new(if collapsed { IconName::ChevronRight } else { IconName::ChevronDown })
                                                    .size_3()
                                                    .text_color(muted),
                                            )
                                            .child(div().flex_none().font_weight(gpui::FontWeight::MEDIUM).child(name))
                                            .child(div().flex_1().truncate().text_xs().text_color(muted).child(dir))
                                            .child(
                                                div()
                                                    .px(px(6.))
                                                    .rounded_full()
                                                    .text_xs()
                                                    .text_color(primary)
                                                    .bg(primary.opacity(0.18))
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
                                        let abs = workdir.join(&m.path);
                                        let line = m.line_no;
                                        list_row(("find-match", n), this.find.selected == Some(i), cx)
                                            .pl(px(22.))
                                            .child(div().w(px(30.)).flex_none().text_xs().opacity(0.6).child(line.to_string()))
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .truncate()
                                                    .font_family(MONO)
                                                    .text_xs()
                                                    .child(m.text.trim().to_string()),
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
                    .track_scroll(f.scroll.clone())
                    .size_full(),
                ),
            )
            .into_any_element()
    }
}
