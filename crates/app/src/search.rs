//! Tìm chữ trong cả thư mục (Cmd+Shift+F), tab Search ở cột trái (bản GPUI `repo_view/search.rs`): gõ xong
//! 350 ms thì tự tìm ở luồng nền (kết quả của lần tìm cũ bị bỏ), Aa / ab / .*, kết quả gom theo file thu gọn
//! được, chữ khớp tô màu; bấm kết quả mở file đúng dòng.

use std::collections::HashSet;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use branchpad_core::git::{GrepMatch, GrepOpts, Repo};
use cpui::{Align, Font, IconName, Rect, Ui};
use regex::Regex;

use crate::repo::RepoTab;
use crate::style::{self, file_icon, Pal, SM, XS};
use crate::widgets::{fit, font, font_xs, icon_v, row, row_colors, text_v};
use crate::t;

const LIMIT: usize = 2000;
/// Gõ xong chừng này thì tự tìm (không cần Enter).
const DEBOUNCE: Duration = Duration::from_millis(350);
const MIN_CHARS: usize = 2;

/// Kết quả một lần tìm ở luồng nền: (từ khoá, tuỳ chọn, kết quả hoặc lỗi).
type Found = (String, GrepOpts, Result<Vec<GrepMatch>, String>);

#[derive(Default)]
pub struct Search {
    pub query: String,
    pub case: bool,
    pub word: bool,
    pub regex: bool,
    pub focus: bool,
    results: Vec<GrepMatch>,
    /// Từ khoá của lần tìm đã cho ra `results`.
    shown: String,
    /// Regex tô chỗ khớp (`None` khi biểu thức chưa hợp lệ).
    highlight: Option<Regex>,
    /// Lần tìm đang chạy; thay bằng lần mới thì kết quả lần cũ bị bỏ (đầu nhận đã đóng).
    pending: Option<Receiver<Found>>,
    /// Lần tìm gần nhất lỗi: hiện thông báo kèm nút thử lại.
    failed: Option<String>,
    /// Đã tìm ít nhất một lần (phân biệt "chưa tìm" với "0 kết quả").
    searched: bool,
    collapsed: HashSet<String>,
    selected: Option<usize>,
    /// Lần gõ cuối chưa tìm: tìm khi đủ `DEBOUNCE`.
    typed_at: Option<Instant>,
}

/// Một dòng hiển thị: đầu nhóm file (kết quả đầu, số kết quả) hoặc một kết quả.
enum FindRow {
    File { first: usize, count: usize },
    Match(usize),
}

impl Search {
    fn opts(&self) -> GrepOpts {
        GrepOpts { case_sensitive: self.case, whole_word: self.word, regex: self.regex }
    }

    /// Tìm ngay ở khung hình tới (dùng khi chưa có `Ui`, ví dụ `BRANCHPAD_DEMO`).
    pub fn request(&mut self) {
        self.typed_at = Some(Instant::now().checked_sub(DEBOUNCE).unwrap_or_else(Instant::now));
    }

    /// Gõ chữ: chờ một nhịp rồi tự tìm; xoá hết thì xoá luôn kết quả.
    fn typed(&mut self) {
        self.pending = None;
        self.typed_at = None;
        if self.query.trim().is_empty() {
            self.clear();
        } else if self.query.trim().chars().count() >= MIN_CHARS {
            self.typed_at = Some(Instant::now());
        }
    }

    fn clear(&mut self) {
        self.results.clear();
        self.collapsed.clear();
        self.shown.clear();
        self.highlight = None;
        self.pending = None;
        self.failed = None;
        self.searched = false;
        self.selected = None;
        self.typed_at = None;
    }

    /// Chạy `git grep` ở luồng nền; xong thì đánh thức giao diện.
    fn run(&mut self, ui: &Ui<'_>, repo: &Repo) {
        self.typed_at = None;
        let query = self.query.trim().to_string();
        if query.is_empty() {
            self.clear();
            return;
        }
        let opts = self.opts();
        let (tx, rx) = mpsc::channel();
        let (repo, waker) = (repo.clone(), ui.waker());
        std::thread::spawn(move || {
            let found = repo.grep(&query, opts, LIMIT).map_err(|e| e.to_string());
            if tx.send((query, opts, found)).is_ok() {
                waker.wake();
            }
        });
        self.pending = Some(rx);
    }

    /// Nhận kết quả lần tìm đang chạy; tới lúc tự tìm sau khi gõ thì tìm.
    fn poll(&mut self, ui: &mut Ui<'_>, repo: &Repo) {
        if let Some((query, opts, found)) = self.pending.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.pending = None;
            self.selected = None;
            self.highlight = highlight_regex(&query, opts);
            self.shown = query;
            self.searched = true;
            self.collapsed.clear();
            match found {
                Ok(r) => {
                    self.results = r;
                    self.failed = None;
                }
                Err(e) => {
                    self.results.clear();
                    self.failed = Some(e);
                }
            }
        }
        if let Some(at) = self.typed_at {
            match DEBOUNCE.checked_sub(at.elapsed()) {
                Some(left) if !left.is_zero() => ui.request_repaint_after(left),
                _ => self.run(ui, repo),
            }
        }
    }

    fn searching(&self) -> bool {
        self.pending.is_some()
    }

    /// Dòng hiển thị: đầu nhóm file rồi các dòng khớp của file đó (nếu không thu gọn).
    fn rows(&self) -> Vec<FindRow> {
        let mut rows = Vec::new();
        let mut i = 0;
        while i < self.results.len() {
            let path = &self.results[i].path;
            let j = i + self.results[i..].iter().take_while(|m| m.path == *path).count();
            rows.push(FindRow::File { first: i, count: j - i });
            if !self.collapsed.contains(path) {
                rows.extend((i..j).map(FindRow::Match));
            }
            i = j;
        }
        rows
    }

    fn file_count(&self) -> usize {
        self.results.iter().enumerate().filter(|(i, m)| *i == 0 || self.results[i - 1].path != m.path).count()
    }

    /// Dòng tóm tắt trên danh sách: đang tìm, quá giới hạn, hoặc "N results in M files".
    fn summary(&self) -> String {
        let n = self.results.len();
        if n == 0 {
            String::new()
        } else if self.searching() {
            t!("overlay.find.searching").into()
        } else if n >= LIMIT {
            t!("overlay.find.limit", n = LIMIT)
        } else {
            match (n, self.file_count()) {
                (1, _) => t!("overlay.find.summary_one").into(),
                (n, 1) => t!("overlay.find.summary_one_file", n = n),
                (n, files) => t!("overlay.find.summary", n = n, files = files),
            }
        }
    }
}

/// Regex tô chỗ khớp cho từ khoá: cùng tuỳ chọn với lần tìm (hoa thường, nguyên từ, regex).
fn highlight_regex(query: &str, opts: GrepOpts) -> Option<Regex> {
    let body = if opts.regex { query.to_string() } else { regex::escape(query) };
    let body = if opts.whole_word { format!(r"\b(?:{body})\b") } else { body };
    let flag = if opts.case_sensitive { "" } else { "(?i)" };
    Regex::new(&format!("{flag}{body}")).ok()
}

/// Cắt dòng khớp để chỗ khớp đầu tiên luôn thấy được ("…" + 20 ký tự trước nó), rồi tìm mọi chỗ khớp.
fn match_snippet(text: &str, re: Option<&Regex>) -> (String, Vec<std::ops::Range<usize>>) {
    let text = text.trim().replace('\t', "  ");
    let Some(re) = re else { return (text, Vec::new()) };
    let mut start = 0;
    let mut prefix = "";
    if let Some(m) = re.find(&text) {
        if text[..m.start()].chars().count() > 24 {
            start = text[..m.start()].char_indices().rev().nth(19).map_or(0, |(i, _)| i);
            prefix = "…";
        }
    }
    let body = &text[start..];
    let mut out = format!("{prefix}{body}");
    // Bỏ khớp rỗng (regex như `a*`) để không tô vô nghĩa.
    let mut ranges: Vec<_> =
        re.find_iter(body).filter(|m| !m.is_empty()).map(|m| prefix.len() + m.start()..prefix.len() + m.end()).collect();
    // Dòng quá dài (file nén): chỉ giữ đầu dòng.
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

impl RepoTab {
    pub fn search_view(&mut self, ui: &mut Ui<'_>, p: &Pal) {
        self.search.poll(ui, &self.repo);
        let mut run = false;
        let mut toggle_all = false;
        let has_results = !self.search.results.is_empty();
        let all_collapsed = has_results && self.search.collapsed.len() >= self.search.file_count();
        let summary = self.search.summary();
        ui.column().w_fill().px(8).pt(8).pb(6).gap(6).children(|ui| {
            let s = &mut self.search;
            let mut input = ui.text_input(&mut s.query).placeholder(t!("overlay.find.placeholder")).icon(IconName::Search).clearable().small();
            if std::mem::take(&mut s.focus) {
                input = input.autofocus();
            }
            let r = input.response();
            if r.changed() {
                s.typed();
            }
            run |= r.submitted();
            ui.row().w_fill().gap(4).items_center().children(|ui| {
                for (on, label, tip) in [
                    (&mut s.case, "Aa", t!("overlay.find.opt_case")),
                    (&mut s.word, "ab", t!("overlay.find.opt_word")),
                    (&mut s.regex, ".*", t!("overlay.find.opt_regex")),
                ] {
                    let b = ui.button(label).small().tooltip(tip);
                    let b = if *on { b.outline() } else { b.ghost() };
                    if b.clicked() {
                        *on = !*on;
                        run = true;
                    }
                }
                ui.spacer();
                if has_results {
                    let (icon, tip) = if all_collapsed { (IconName::ExpandAll, t!("overlay.find.expand_all")) } else { (IconName::CollapseAll, t!("overlay.find.collapse_all")) };
                    toggle_all = ui.button("").icon(icon).small().ghost().tooltip(tip).clicked();
                }
            });
            if !summary.is_empty() {
                ui.text(&summary).text_size(XS).muted().truncate().w_fill();
            }
        });
        ui.separator();
        if run {
            self.search.run(ui, &self.repo);
        }
        if toggle_all {
            if all_collapsed {
                self.search.collapsed.clear();
            } else {
                let paths: Vec<String> = self.search.results.iter().map(|m| m.path.clone()).collect();
                self.search.collapsed.extend(paths);
            }
        }
        if self.search.results.is_empty() {
            self.search_empty(ui, p);
            return;
        }
        self.search_results(ui, p);
    }

    /// Bốn trạng thái khi chưa có kết quả (bản GPUI `render_find_empty`): chưa tìm, đang tìm, lỗi (thử lại),
    /// không ra kết quả (xoá từ khoá).
    fn search_empty(&mut self, ui: &mut Ui<'_>, p: &Pal) {
        let s = &self.search;
        let (icon, color, title, hint, action) = if s.searching() {
            (None, p.primary, t!("overlay.find.searching").to_string(), String::new(), None)
        } else if let Some(e) = &s.failed {
            (Some(IconName::Warning), p.danger, t!("overlay.find.failed").to_string(), e.clone(), Some((t!("overlay.find.retry"), true)))
        } else if s.searched {
            let title = t!("overlay.find.none", q = &s.shown);
            (Some(IconName::Search), p.muted, title, t!("overlay.find.none_hint").to_string(), Some((t!("overlay.find.clear"), false)))
        } else {
            (Some(IconName::Search), p.primary, t!("overlay.find.idle").to_string(), t!("overlay.find.idle_hint").to_string(), None)
        };
        let mut clicked = None;
        ui.column().fill().px(16).items_center().justify_center().gap(12).children(|ui| {
            ui.column().size(48, 48).rounded_full().bg(color.alpha(0.12)).items_center().justify_center().children(|ui| match icon {
                Some(icon) => {
                    ui.icon(icon).size(24).text_color(color);
                }
                None => {
                    ui.spinner().size(24);
                }
            });
            ui.column().w_fill().gap(4).items_center().children(|ui| {
                ui.text(&title).text_size(SM).font_semibold().text_align(Align::Center);
                if !hint.is_empty() {
                    ui.text(&hint).text_size(XS).muted().text_align(Align::Center);
                }
            });
            if let Some((label, retry)) = action {
                if ui.button(label).small().outline().clicked() {
                    clicked = Some(retry);
                }
            }
        });
        match clicked {
            Some(true) => self.search.run(ui, &self.repo),
            Some(false) => {
                self.search.query.clear();
                self.search.clear();
                self.search.focus = true;
            }
            None => {}
        }
    }

    fn search_results(&mut self, ui: &mut Ui<'_>, p: &Pal) {
        let s = &self.search;
        let rows = s.rows();
        let rh = style::row_h() + 2.0;
        let mono = Font::mono(XS);
        let mut open: Option<usize> = None;
        let mut toggle: Option<String> = None;
        ui.column().w_fill().h_fill().px(4).py(4).children(|ui| {
            ui.list(rows.len()).row_height(rh).fill().show(|ui, i| match rows[i] {
                FindRow::File { first, count } => {
                    let m = &s.results[first];
                    let collapsed = s.collapsed.contains(&m.path);
                    let (name, dir) = crate::sidebar::split_path(&m.path);
                    let r = row(ui, ("sh", &m.path), rh, false, p, |pt, _| {
                        let (w, h) = pt.size();
                        pt.rounded(Rect::new(0.0, 0.0, w, h), 4.0, p.card);
                        icon_v(pt, if collapsed { IconName::ChevronRight } else { IconName::ChevronDown }, 6.0, h, 12.0, p.muted);
                        let (ic, c) = file_icon(name);
                        icon_v(pt, ic, 22.0, h, 16.0, c);
                        text_v(pt, font().bold(), 44.0, h, name, p.fg);
                        let nx = 44.0 + pt.measure(font().bold(), name) + 6.0;
                        let ns = count.to_string();
                        let pw = pt.measure(font_xs().bold(), &ns) + 12.0;
                        let d = fit(pt, font_xs(), dir, w - nx - pw - 12.0);
                        text_v(pt, font_xs(), nx, h, &d, p.muted);
                        pt.rounded(Rect::new(w - pw - 6.0, (h - 18.0) / 2.0, pw, 18.0), 9.0, p.primary.alpha(0.15));
                        text_v(pt, font_xs().bold(), w - pw, h, &ns, p.primary);
                    });
                    if r.clicked() {
                        toggle = Some(m.path.clone());
                    }
                }
                FindRow::Match(k) => {
                    let m = &s.results[k];
                    let sel = s.selected == Some(k);
                    let (snippet, ranges) = match_snippet(&m.text, s.highlight.as_ref());
                    let r = row(ui, ("sm", k), rh, sel, p, |pt, _| {
                        let (w, h) = pt.size();
                        let (fg, muted) = row_colors(p, sel);
                        // Đường dọc nối các dòng khớp với file như cây thư mục.
                        pt.rect(Rect::new(14.0, 0.0, 1.0, h), muted.alpha(0.35));
                        let ln = m.line_no.to_string();
                        text_v(pt, mono, 50.0 - pt.measure(mono, &ln), h, &ln, muted.alpha(0.55));
                        let x0 = 58.0;
                        let shown = fit(pt, mono, &snippet, w - x0 - 6.0);
                        // `fit` cắt đuôi và thêm "…": chỉ tô các chỗ khớp nằm trong phần còn giữ.
                        let kept = shown.strip_suffix('…').filter(|_| shown.len() != snippet.len()).map_or(shown.len(), str::len);
                        let hl = if sel { p.on_primary } else { p.warning };
                        let bold = mono.bold();
                        let mut x = x0;
                        let mut at = 0;
                        for r in ranges.iter().filter(|r| r.end <= kept) {
                            let before = &shown[at..r.start];
                            text_v(pt, mono, x, h, before, fg);
                            x += pt.measure(mono, before);
                            let hit = &shown[r.start..r.end];
                            let hw = pt.measure(bold, hit);
                            pt.rounded(Rect::new(x - 1.0, 5.0, hw + 2.0, h - 10.0), 3.0, p.warning.alpha(if sel { 0.45 } else { 0.30 }));
                            text_v(pt, bold, x, h, hit, hl);
                            x += hw;
                            at = r.end;
                        }
                        text_v(pt, mono, x, h, &shown[at..], fg);
                    });
                    if r.clicked() {
                        open = Some(k);
                    }
                }
            });
        });
        if let Some(path) = toggle {
            if !self.search.collapsed.remove(&path) {
                self.search.collapsed.insert(path);
            }
        }
        if let Some(k) = open {
            self.search.selected = Some(k);
            let m = &self.search.results[k];
            let line = m.line_no as usize;
            let abs = self.repo.workdir().join(&m.path);
            self.open_in_editor(&abs);
            // Mở đúng dòng của kết quả (bản GPUI `search.rs:477`).
            self.editor.goto_line(line);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{highlight_regex, match_snippet};
    use branchpad_core::git::GrepOpts;

    #[test]
    fn highlights_case_insensitive() {
        let re = highlight_regex("foo", GrepOpts::default());
        let (t, r) = match_snippet("  let Foo = foo();", re.as_ref());
        assert_eq!(t, "let Foo = foo();");
        assert_eq!(r, vec![4..7, 10..13]);
    }

    #[test]
    fn whole_word_case_and_regex() {
        let opts = GrepOpts { case_sensitive: true, whole_word: true, regex: false };
        let (_, r) = match_snippet("foo foobar Foo", highlight_regex("foo", opts).as_ref());
        assert_eq!(r, vec![0..3]);
        let opts = GrepOpts { case_sensitive: false, whole_word: false, regex: true };
        let (_, r) = match_snippet("fn a1() { b22 }", highlight_regex(r"[a-z]\d+", opts).as_ref());
        assert_eq!(r, vec![3..5, 10..13]);
    }

    /// Dòng dài: chỗ khớp đầu nằm sau hơn 24 ký tự thì cắt, giữ "…" + 20 ký tự trước nó; chữ có dấu không vỡ.
    #[test]
    fn long_and_unicode_lines_do_not_panic() {
        let line = format!("{}đây là foo {}", "ă".repeat(60), "é".repeat(500));
        let re = highlight_regex("foo", GrepOpts::default());
        let (t, r) = match_snippet(&line, re.as_ref());
        assert!(t.starts_with('…'));
        assert_eq!(t[..r[0].start].chars().count(), 21);
        for x in r {
            assert_eq!(&t[x], "foo");
        }
    }
}
