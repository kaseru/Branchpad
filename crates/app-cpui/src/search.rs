//! Tìm chữ trong cả thư mục (Cmd+Shift+F), tab Search ở cột trái (bản GPUI `repo_view/search.rs`): ô tìm có
//! Aa / ab / .*, kết quả gom theo file, chữ khớp tô màu; bấm kết quả mở file.

use branchpad_core::git::{GrepMatch, GrepOpts, Repo};
use cpui::{Font, IconName, Rect, Ui};

use crate::repo::RepoTab;
use crate::style::{file_icon, Pal, SM, XS};
use crate::widgets::{fit, font, font_xs, icon_v, row, row_colors, text_v};
use crate::t;

const LIMIT: usize = 2000;
const ROW: f32 = 28.0;

#[derive(Default)]
pub struct Search {
    pub query: String,
    pub case: bool,
    pub word: bool,
    pub regex: bool,
    pub focus: bool,
    results: Vec<GrepMatch>,
    /// Dòng hiển thị: `None` = đầu nhóm file (chỉ số kết quả đầu), `Some(i)` = một kết quả.
    rows: Vec<(usize, bool)>,
    error: Option<String>,
    selected: Option<usize>,
}

impl Search {
    pub fn run(&mut self, repo: &Repo) {
        self.selected = None;
        let opts = GrepOpts { case_sensitive: self.case, whole_word: self.word, regex: self.regex };
        match repo.grep(self.query.trim(), opts, LIMIT) {
            Ok(r) => {
                self.results = r;
                self.error = None;
            }
            Err(e) => {
                self.results.clear();
                self.error = Some(e.to_string());
            }
        }
        self.rows.clear();
        for (i, m) in self.results.iter().enumerate() {
            if i == 0 || self.results[i - 1].path != m.path {
                self.rows.push((i, true));
            }
            self.rows.push((i, false));
        }
    }

    pub fn line_of(&self, k: usize) -> usize {
        self.results.get(k).map_or(1, |m| m.line_no as usize)
    }

    fn count(&self, path: &str) -> usize {
        self.results.iter().filter(|m| m.path == path).count()
    }
}

/// Vị trí các đoạn khớp trong `text` (không phân biệt hoa thường nếu `case` tắt; regex thì bỏ tô).
fn matches(text: &str, q: &str, case: bool) -> Vec<(usize, usize)> {
    if q.is_empty() {
        return Vec::new();
    }
    let (t, q) = if case { (text.to_string(), q.to_string()) } else { (text.to_lowercase(), q.to_lowercase()) };
    if t.len() != text.len() {
        return Vec::new();
    }
    t.match_indices(&q).map(|(i, m)| (i, i + m.len())).collect()
}

impl RepoTab {
    pub fn search_view(&mut self, ui: &mut Ui<'_>, p: &Pal) {
        let mut run = false;
        ui.column().w_fill().p(8).gap(6).children(|ui| {
            let mut input = ui.text_input(&mut self.search.query).placeholder(t!("sidebar.tab.search")).icon(IconName::Search).small();
            if std::mem::take(&mut self.search.focus) {
                input = input.autofocus();
            }
            let r = input.response();
            run |= r.submitted() || (r.changed() && self.search.query.trim().len() >= 3);
            ui.row().gap(4).items_center().children(|ui| {
                for (on, label, tip) in [(&mut self.search.case, "Aa", "Match case"), (&mut self.search.word, "ab", "Whole word"), (&mut self.search.regex, ".*", "Regex")] {
                    let b = ui.button(label).small().tooltip(tip);
                    let b = if *on { b.outline() } else { b.ghost() };
                    if b.clicked() {
                        *on = !*on;
                        run = true;
                    }
                }
                ui.spacer();
                if !self.search.results.is_empty() {
                    ui.text(format_args!("{}{} results", self.search.results.len(), if self.search.results.len() >= LIMIT { "+" } else { "" })).text_size(XS).muted();
                }
            });
        });
        ui.separator();
        if run {
            self.search.run(&self.repo);
        }
        let s = &self.search;
        if let Some(e) = &s.error {
            ui.column().p(8).children(|ui| { ui.text(e.as_str()).text_size(SM).text_color(p.danger); });
            return;
        }
        if s.rows.is_empty() {
            ui.column().fill().items_center().justify_center().gap(8).children(|ui| {
                ui.column().size(48, 48).rounded_full().bg(p.primary.alpha(0.12)).items_center().justify_center().children(|ui| {
                    ui.icon(IconName::Search).size(24).text_color(p.primary);
                });
                if !s.query.trim().is_empty() {
                    ui.text(t!("history.empty.no_match")).muted().text_size(SM);
                }
            });
            return;
        }
        let mut open: Option<(String, usize)> = None;
        let q = s.query.trim().to_string();
        let mono = Font::mono(XS);
        ui.list(s.rows.len()).row_height(ROW).fill().show(|ui, i| {
            let (k, head) = s.rows[i];
            let m = &s.results[k];
            if head {
                let n = s.count(&m.path);
                let (name, dir) = crate::sidebar::split_path(&m.path);
                row(ui, ("sh", &m.path), ROW, false, p, |pt, _| {
                    let (w, h) = pt.size();
                    pt.rect(Rect::new(0.0, 0.0, w, h), p.card);
                    let (ic, c) = file_icon(name);
                    icon_v(pt, ic, 8.0, h, 16.0, c);
                    text_v(pt, font().bold(), 30.0, h, name, p.fg);
                    let nx = 30.0 + pt.measure(font().bold(), name) + 6.0;
                    let ns = n.to_string();
                    let pw = pt.measure(font_xs().bold(), &ns) + 12.0;
                    let d = fit(pt, font_xs(), dir, w - nx - pw - 12.0);
                    text_v(pt, font_xs(), nx, h, &d, p.muted);
                    pt.rounded(Rect::new(w - pw - 6.0, (h - 18.0) / 2.0, pw, 18.0), 9.0, p.primary.alpha(0.15));
                    text_v(pt, font_xs().bold(), w - pw, h, &ns, p.primary);
                });
            } else {
                let sel = s.selected == Some(k);
                let text = m.text.trim_start().replace('\t', "  ");
                let hits = if s.regex { Vec::new() } else { matches(&text, &q, s.case) };
                let r = row(ui, ("sm", k), ROW, sel, p, |pt, _| {
                    let (w, h) = pt.size();
                    let (fg, muted) = row_colors(p, sel);
                    pt.rect(Rect::new(14.0, 0.0, 1.0, h), muted.alpha(0.35));
                    let ln = m.line_no.to_string();
                    text_v(pt, mono, 20.0 + 30.0 - pt.measure(mono, &ln), h, &ln, muted.alpha(0.55));
                    let x0 = 58.0;
                    let shown = fit(pt, mono, &text, w - x0 - 6.0);
                    for &(a, b) in &hits {
                        if b <= shown.len() {
                            let xa = x0 + pt.measure(mono, &shown[..a]);
                            let xb = x0 + pt.measure(mono, &shown[..b]);
                            pt.rounded(Rect::new(xa - 1.0, 5.0, xb - xa + 2.0, h - 10.0), 3.0, p.warning.alpha(if sel { 0.45 } else { 0.30 }));
                        }
                    }
                    text_v(pt, mono, x0, h, &shown, fg);
                });
                if r.clicked() {
                    open = Some((m.path.clone(), k));
                }
            }
        });
        if let Some((path, k)) = open {
            self.search.selected = Some(k);
            let line = self.search.line_of(k);
            let abs = self.repo.workdir().join(path);
            self.open_in_editor(&abs);
            // Mở đúng dòng của kết quả (bản GPUI `search.rs:477`).
            self.editor.goto_line(line);
        }
    }
}
