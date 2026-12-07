//! Trình soạn code (GĐ5b): một canvas nhận chữ (cả bộ gõ tiếng Việt) và phím soạn thảo, chỉ vẽ các dòng đang
//! thấy. Có số dòng, vạch dòng thêm / sửa / xoá so với git, tô màu tree-sitter, tìm / thay, đến dòng, bật / tắt
//! chú thích, nhân đôi / xoá / chuyển dòng, phóng to chữ.

use std::time::{Duration, Instant};

use branchpad_core::{LineMarkKind, Settings};
use cpui::{Color, Font, Key, Rect, Response, Shortcut, Sizing, Ui};

use crate::buffer::{Buffer, Pos};
use crate::highlight::{palette, Highlighter, Span};
use crate::style::{self, Pal, XS};

/// Trạng thái thanh tìm / thay.
#[derive(Default)]
pub struct Find {
    pub query: String,
    pub replace: String,
    pub case: bool,
    pub focus: bool,
}

pub struct CodeView {
    pub buf: Buffer,
    lang: &'static str,
    hl: Option<Highlighter>,
    spans: Vec<Vec<Span>>,
    hl_version: u64,
    /// Các dòng đã tô màu (vùng thấy ± một khoảng); cuộn ra ngoài thì tô lại.
    hl_range: std::ops::Range<usize>,
    /// Chiều cao vùng soạn lần vẽ trước.
    view_h: f32,
    /// Nội dung trong git (HEAD) để đánh dấu dòng; `None` = file mới / không theo dõi.
    base: Option<String>,
    marks: Vec<Option<LineMarkKind>>,
    marks_version: u64,
    marks_at: Instant,
    /// Vị trí cuộn dọc đọc từ vùng cuộn của CPUI (trượt mượt, quán tính như khung chat).
    scroll_y: f32,
    scroll_x: f32,
    /// Vùng cuộn và khối bọc (kích thước vùng nhìn thấy) của khung hình trước.
    area: Option<Response>,
    frame: Option<Response>,
    dragging: bool,
    /// Đưa con trỏ vào tầm nhìn ở khung hình tới.
    follow: bool,
    pub focus: bool,
    /// Lấy focus ở khung hình tới (vừa mở file / đến dòng).
    want_focus: bool,
    preedit: String,
    pub find: Option<Find>,
    pub goto: Option<String>,
    pub font_size: f32,
    pub read_only: bool,
    demo_done: bool,
}

pub struct Events {
    pub save: bool,
}

fn sc(ui: &Ui<'_>, s: &str) -> bool {
    let Some(want) = Shortcut::parse(s) else { return false };
    ui.input().shortcuts.contains(&want)
}

/// Chữ hiển thị (tab = 4 dấu cách).
fn disp(s: &str) -> std::borrow::Cow<'_, str> {
    if s.contains('\t') {
        s.replace('\t', "    ").into()
    } else {
        s.into()
    }
}

impl CodeView {
    pub fn new(text: &str, path: &std::path::Path, base: Option<String>) -> Self {
        let lang = branchpad_core::language_for(path);
        let size = Settings::load().editor_font_size;
        Self {
            buf: Buffer::from_text(text),
            lang,
            hl: Highlighter::new(lang),
            spans: Vec::new(),
            hl_version: u64::MAX,
            hl_range: 0..0,
            view_h: 800.0,
            base,
            marks: Vec::new(),
            marks_version: u64::MAX,
            marks_at: Instant::now() - Duration::from_secs(10),
            scroll_y: 0.0,
            scroll_x: 0.0,
            area: None,
            frame: None,
            dragging: false,
            follow: false,
            focus: false,
            want_focus: true,
            preedit: String::new(),
            find: None,
            goto: None,
            font_size: if size > 0.0 { size } else { 14.0 },
            read_only: false,
            demo_done: false,
        }
    }

    pub fn language(&self) -> &'static str {
        self.lang
    }

    /// Đặt lại nội dung (file đổi trên đĩa), giữ vị trí cuộn.
    pub fn reload(&mut self, text: &str) {
        let cur = self.buf.cur;
        self.buf = Buffer::from_text(text);
        self.buf.cur = self.buf.clamp(cur);
        self.hl_version = u64::MAX;
        self.marks_version = u64::MAX;
    }

    pub fn set_base(&mut self, base: Option<String>) {
        self.base = base;
        self.marks_version = u64::MAX;
    }

    fn font(&self) -> Font {
        Font::mono(self.font_size)
    }

    fn line_h(&self) -> f32 {
        (self.font_size * 1.5).round()
    }

    fn refresh(&mut self) {
        let v = self.buf.version;
        let lh = self.line_h();
        let first = (self.scroll_y / lh) as usize;
        let last = first + (self.view_h / lh) as usize + 2;
        let covered = self.hl_range.start <= first && last <= self.hl_range.end;
        if self.hl_version != v || !covered {
            // Tô vùng thấy ± 100 dòng (cây cú pháp dựng tăng dần nên gõ phím vẫn nhanh).
            let range = first.saturating_sub(100)..(last + 100).min(self.buf.lines.len());
            self.spans = match self.hl.as_mut() {
                Some(h) => h.highlight_range(&self.buf.lines, range.clone()),
                None => Vec::new(),
            };
            self.hl_range = range;
            self.hl_version = v;
        }
        // Đánh dấu dòng so với git: tối đa 4 lần / giây khi đang gõ.
        if self.marks_version != v && self.marks_at.elapsed() > Duration::from_millis(250) {
            self.marks = vec![None; self.buf.lines.len()];
            if let Some(base) = &self.base {
                for m in branchpad_core::line_marks(base, &self.buf.text()) {
                    if let Some(slot) = self.marks.get_mut(m.line) {
                        *slot = Some(m.kind);
                    }
                }
            }
            self.marks_version = v;
            self.marks_at = Instant::now();
        }
    }

    /// Vị trí x (tính từ đầu chữ) của cột `col` trong dòng `line`.
    fn x_of(&self, ui: &Ui<'_>, cw: f32, line: usize, col: usize) -> f32 {
        let s = &self.buf.lines[line][..col];
        if s.is_ascii() && !s.contains('\t') {
            s.len() as f32 * cw
        } else {
            ui.font_system().measure(self.font(), &disp(s))
        }
    }

    /// Cột gần vị trí x nhất trong dòng.
    fn col_at(&self, ui: &Ui<'_>, cw: f32, line: usize, x: f32) -> usize {
        let l = &self.buf.lines[line];
        let bounds: Vec<usize> = l.char_indices().map(|(i, _)| i).chain(std::iter::once(l.len())).collect();
        let (mut lo, mut hi) = (0usize, bounds.len() - 1);
        while lo < hi {
            let mid = (lo + hi).div_ceil(2);
            if self.x_of(ui, cw, line, bounds[mid]) <= x {
                lo = mid;
            } else {
                hi = mid - 1;
            }
        }
        // Gần ký tự sau hơn thì lấy ký tự sau.
        if lo + 1 < bounds.len() {
            let a = self.x_of(ui, cw, line, bounds[lo]);
            let b = self.x_of(ui, cw, line, bounds[lo + 1]);
            if x - a > (b - a) / 2.0 {
                return bounds[lo + 1];
            }
        }
        bounds[lo]
    }

    pub fn show(&mut self, ui: &mut Ui<'_>, theme_id: &str) -> Events {
        let mut ev = Events { save: false };
        let p = style::pal(ui);
        if let Some(a) = self.area {
            self.scroll_y = ui.scroll_offset(&a);
        }
        // Chụp thử: `BRANCHPAD_DEMO_LINE=n` đưa con trỏ tới dòng n một lần.
        if self.buf.version == 0 && !self.demo_done {
            self.demo_done = true;
            if let Some(n) = std::env::var("BRANCHPAD_DEMO_LINE").ok().and_then(|v| v.parse::<usize>().ok()) {
                self.buf.set_cursor(Pos::new(n.saturating_sub(1), 0), false);
                self.follow = true;
            }
        }
        self.refresh();
        self.find_bar(ui, &p);
        self.goto_bar(ui);
        let font = self.font();
        let cw = ui.font_system().measure(font, "M");
        let lh = self.line_h();
        let digits = self.buf.lines.len().to_string().len().max(3) as f32;
        let gutter = digits * cw + 26.0;
        let text_x = gutter + 8.0;
        let syntax = palette(theme_id, p.dark);
        let sel = self.buf.selection();
        let cur = self.buf.cur;
        let (sy, sx) = (self.scroll_y, self.scroll_x);
        let matches: Vec<(Pos, Pos)> = self.find.as_ref().map(|f| self.buf.find_all(&f.query, f.case)).unwrap_or_default();
        let focused = self.focus;
        let preedit = self.preedit.clone();
        let view_h = self.view_h;
        let content_h = self.buf.lines.len() as f32 * lh + view_h * 0.5;
        // Canvas cao bằng cả file, nằm trong vùng cuộn của CPUI; chỉ vẽ các dòng quanh vùng nhìn thấy.
        let ((area, scroll), frame) = ui.column().w_fill().h_fill().children_with_response(|ui| {
            ui.scroll().w_fill().h_fill().children_with_response(|ui| {
        ui.canvas(Sizing::FILL, content_h).ime().focusable().paint(|pt| {
            let (w, _) = pt.size();
            let first = ((sy / lh).floor() as isize - 10).max(0) as usize;
            let last = (((sy + view_h) / lh).ceil() as usize + 10).min(self.buf.lines.len());
            let measure = |pt: &cpui::Painter<'_>, s: &str| -> f32 {
                if s.is_ascii() && !s.contains('\t') {
                    s.len() as f32 * cw
                } else {
                    pt.measure(font, &disp(s))
                }
            };
            for li in first..last {
                let y = li as f32 * lh;
                let line = &self.buf.lines[li];
                if li == cur.line && sel.is_none() {
                    pt.rect(Rect::new(0.0, y, w, lh), p.hover.alpha(0.6));
                }
                // Vùng chọn.
                if let Some((a, b)) = sel.filter(|(a, b)| a.line <= li && li <= b.line) {
                    let ca = if a.line == li { a.col } else { 0 };
                    let x0 = text_x - sx + measure(pt, &line[..ca]);
                    let x1 = if b.line == li { text_x - sx + measure(pt, &line[..b.col]) } else { text_x - sx + measure(pt, line) + cw * 0.6 };
                    pt.rect(Rect::new(x0, y, (x1 - x0).max(2.0), lh), p.primary.alpha(0.30));
                }
                // Chỗ khớp khi tìm.
                for (a, b) in matches.iter().filter(|(a, _)| a.line == li) {
                    let x0 = text_x - sx + measure(pt, &line[..a.col]);
                    let x1 = text_x - sx + measure(pt, &line[..b.col]);
                    pt.rounded(Rect::new(x0 - 1.0, y + 1.0, x1 - x0 + 2.0, lh - 2.0), 3.0, p.warning.alpha(0.35));
                }
                // Chữ theo đoạn tô màu.
                let spans = self.spans.get(li).map(Vec::as_slice).unwrap_or(&[]);
                let ty = y + (lh - self.font_size * 1.25) / 2.0;
                let mut at = 0usize;
                let draw = |pt: &mut cpui::Painter<'_>, a: usize, b: usize, c: Color| {
                    if a < b {
                        let x = text_x - sx + measure(pt, &line[..a]);
                        if x < w {
                            pt.text(font, (x, ty), disp(&line[a..b]), c);
                        }
                    }
                };
                for &(a, b, class) in spans {
                    let (a, b) = (a as usize, b as usize);
                    draw(pt, at, a, p.fg);
                    draw(pt, a, b, syntax[class as usize]);
                    at = b;
                }
                draw(pt, at, line.len(), p.fg);
            }
            // Cột số dòng (vẽ đè lên chữ đã cuộn ngang).
            pt.rect(Rect::new(0.0, first as f32 * lh, gutter, (last - first) as f32 * lh), p.bg);
            for li in first..last {
                let y = li as f32 * lh;
                let n = (li + 1).to_string();
                let nw = n.len() as f32 * cw;
                let c = if li == cur.line { p.fg } else { p.muted.alpha(0.7) };
                pt.text(font, (gutter - 14.0 - nw, y + (lh - self.font_size * 1.25) / 2.0), &n, c);
                match self.marks.get(li).copied().flatten() {
                    Some(LineMarkKind::Added) => pt.rect(Rect::new(gutter - 6.0, y, 4.0, lh), p.success),
                    Some(LineMarkKind::Modified) => pt.rect(Rect::new(gutter - 6.0, y, 4.0, lh), p.warning),
                    Some(LineMarkKind::Deleted) => pt.rect(Rect::new(gutter - 8.0, y - 2.0, 8.0, 4.0), p.danger),
                    None => {}
                }
            }
            // Con trỏ và chữ đang gõ dở của bộ gõ.
            if focused && cur.line >= first && cur.line < last {
                let line = &self.buf.lines[cur.line];
                let x = text_x - sx + measure(pt, &line[..cur.col]);
                let y = cur.line as f32 * lh;
                if !preedit.is_empty() {
                    let pw = pt.measure(font, &preedit);
                    pt.rect(Rect::new(x, y, pw, lh), p.bg);
                    pt.text(font, (x, y + (lh - self.font_size * 1.25) / 2.0), &preedit, p.fg);
                    pt.rect(Rect::new(x, y + lh - 3.0, pw, 1.0), p.fg);
                } else {
                    pt.rect(Rect::new(x, y + 2.0, 2.0, lh - 4.0), p.primary);
                }
            }
        })
            })
        });
        self.area = Some(scroll);
        self.frame = Some(frame);
        if std::mem::take(&mut self.want_focus) {
            ui.focus(&area);
        }
        self.focus = area.focused();
        self.handle_mouse(ui, &area, &frame, &scroll, cw, lh, text_x);
        if area.focused() {
            ev.save |= self.handle_keys(ui, &area);
        }
        self.scroll(ui, &frame, &scroll, lh, cw, text_x);
        if frame.rect().h > 0.0 {
            self.view_h = frame.rect().h;
        }
        // Ô gợi ý của bộ gõ mở ngay chỗ con trỏ (toạ độ canvas đã tính cả vị trí cuộn).
        let r = area.rect();
        let cx = text_x - self.scroll_x + self.x_of(ui, cw, self.buf.cur.line, self.buf.cur.col);
        let cy = self.buf.cur.line as f32 * lh;
        ui.set_ime_caret(&area, Rect::new(r.x + cx, r.y + cy, 2.0, lh));
        ev
    }

    #[allow(clippy::too_many_arguments)]
    fn handle_mouse(&mut self, ui: &mut Ui<'_>, area: &Response, frame: &Response, scroll: &Response, cw: f32, lh: f32, text_x: f32) {
        // `area` là canvas cả file (toạ độ đã tính vị trí cuộn), `frame` là vùng nhìn thấy.
        let r = area.rect();
        let v = frame.rect();
        let Some((px, py)) = ui.input().pointer else { return };
        let (x, y) = (px - r.x, py - r.y);
        let at = |me: &Self, ui: &Ui<'_>| {
            let line = ((y / lh).floor().max(0.0) as usize).min(me.buf.lines.len() - 1);
            let col = me.col_at(ui, cw, line, (x - text_x + me.scroll_x).max(0.0));
            Pos::new(line, col)
        };
        let inside = px >= v.x && py >= v.y && px < v.x + v.w && py < v.y + v.h;
        if ui.input().pressed && inside {
            let p = at(self, ui);
            let shift = ui.input().shift;
            self.buf.set_cursor(p, shift);
            self.dragging = true;
            ui.focus(area);
        } else if self.dragging && ui.input().down {
            let p = at(self, ui);
            if self.buf.anchor.is_none() {
                self.buf.anchor = Some(self.buf.cur);
            }
            self.buf.cur = self.buf.clamp(p);
            // Kéo ra ngoài mép: cuộn theo.
            if py < v.y || py > v.y + v.h {
                let step = if py < v.y { -lh } else { lh };
                ui.set_scroll_offset(scroll, (self.scroll_y + step).max(0.0));
            }
        }
        if ui.input().released {
            self.dragging = false;
        }
        match area.clicks() {
            2 => {
                let p = at(self, ui);
                self.buf.select_word_at(p);
            }
            3 => {
                let p = at(self, ui);
                self.buf.select_line(p.line);
            }
            _ => {}
        }
    }

    /// Phím khi trình soạn có focus. Trả về `true` khi cần lưu (Cmd+S).
    fn handle_keys(&mut self, ui: &mut Ui<'_>, area: &Response) -> bool {
        let shift = ui.input().shift;
        let cmd = ui.input().command;
        let k = |ui: &Ui<'_>, key: Key| ui.key_pressed_on(area, key);
        let before = (self.buf.cur, self.buf.version);
        // Chữ gõ / dán / bộ gõ.
        if let Some(ime) = ui.ime_on(area) {
            let text = ime.text().to_string();
            self.preedit = ime.preedit().to_string();
            if !text.is_empty() && !self.read_only {
                self.buf.insert(&text);
            }
        }
        let ro = self.read_only;
        if k(ui, Key::Left) {
            if cmd { self.buf.home(shift) } else { self.buf.left(shift, false) }
        }
        if k(ui, Key::Right) {
            if cmd { self.buf.end(shift) } else { self.buf.right(shift, false) }
        }
        if k(ui, Key::WordLeft) {
            self.buf.left(shift, true);
        }
        if k(ui, Key::WordRight) {
            self.buf.right(shift, true);
        }
        let page = 30isize;
        if k(ui, Key::Up) {
            if sc(ui, "alt-up") && !ro {
                self.move_line(true);
            } else if cmd {
                self.buf.doc_start(shift);
            } else {
                self.buf.vertical(-1, shift);
            }
        }
        if k(ui, Key::Down) {
            if sc(ui, "alt-down") && !ro {
                self.move_line(false);
            } else if cmd {
                self.buf.doc_end(shift);
            } else {
                self.buf.vertical(1, shift);
            }
        }
        if k(ui, Key::PageUp) {
            self.buf.vertical(-page, shift);
        }
        if k(ui, Key::PageDown) {
            self.buf.vertical(page, shift);
        }
        if k(ui, Key::Home) {
            if cmd { self.buf.doc_start(shift) } else { self.buf.home(shift) }
        }
        if k(ui, Key::End) {
            if cmd { self.buf.doc_end(shift) } else { self.buf.end(shift) }
        }
        if k(ui, Key::SelectAll) {
            self.buf.select_all();
        }
        if k(ui, Key::Copy) || k(ui, Key::Cut) {
            // Không chọn gì: chép / cắt cả dòng (như bản GPUI).
            let whole = self.buf.selection().is_none();
            if whole {
                self.buf.select_line(self.buf.cur.line);
            }
            if let Some(t) = self.buf.selected_text() {
                ui.copy_text(t);
            }
            if k(ui, Key::Cut) && !ro {
                self.buf.backspace(false);
            } else if whole {
                self.buf.anchor = None;
                self.buf.cur = before.0;
            }
        }
        if !ro {
            if k(ui, Key::Backspace) {
                self.buf.backspace(ui.input().shortcuts.iter().any(|s| s.mods.alt));
            }
            if k(ui, Key::Delete) {
                self.buf.delete_forward(false);
            }
            if k(ui, Key::Enter) {
                self.buf.newline();
            }
            if k(ui, Key::Tab) {
                self.buf.indent(shift);
            }
            if k(ui, Key::Undo) {
                self.buf.undo();
            }
            if k(ui, Key::Redo) {
                self.buf.redo();
            }
            if sc(ui, "mod-/") {
                self.toggle_comment();
            }
            if sc(ui, "mod-shift-d") {
                self.line_op(branchpad_core::duplicate_line);
            }
            if sc(ui, "mod-shift-k") {
                self.line_op(branchpad_core::delete_line);
            }
            if sc(ui, "mod-]") {
                self.buf.indent(false);
            }
            if sc(ui, "mod-[") {
                self.buf.indent(true);
            }
        }
        if k(ui, Key::Escape) {
            self.buf.anchor = None;
            self.find = None;
            self.goto = None;
        }
        if sc(ui, "mod-f") {
            let q = self.buf.selected_text().filter(|t| !t.contains('\n')).unwrap_or_default();
            let f = self.find.get_or_insert_with(Find::default);
            if !q.is_empty() {
                f.query = q;
            }
            f.focus = true;
        }
        if sc(ui, "ctrl-g") {
            self.goto = Some(String::new());
        }
        if sc(ui, "mod-=") || sc(ui, "mod-shift-=") {
            self.font_size = (self.font_size + 1.0).min(40.0);
        }
        if sc(ui, "mod--") {
            self.font_size = (self.font_size - 1.0).max(9.0);
        }
        if sc(ui, "mod-0") {
            self.font_size = Settings::load().editor_font_size.max(9.0);
        }
        if (self.buf.cur, self.buf.version) != before {
            self.follow = true;
        }
        sc(ui, "mod-s")
    }

    fn toggle_comment(&mut self) {
        let Some(prefix) = branchpad_core::line_comment(self.lang) else { return };
        let (a, b) = self.buf.selection().unwrap_or((self.buf.cur, self.buf.cur));
        let last = if b.col == 0 && b.line > a.line { b.line - 1 } else { b.line };
        let text = branchpad_core::toggle_comment(&self.buf.text(), a.line, last, prefix);
        self.buf.replace_all(&text, self.buf.cur.line, true);
    }

    fn line_op(&mut self, f: fn(&str, usize) -> Option<(String, usize)>) {
        if let Some((text, line)) = f(&self.buf.text(), self.buf.cur.line) {
            self.buf.replace_all(&text, line, false);
        }
    }

    fn move_line(&mut self, up: bool) {
        if let Some((text, line)) = branchpad_core::move_line(&self.buf.text(), self.buf.cur.line, up) {
            self.buf.replace_all(&text, line, false);
        }
    }

    /// Cuộn dọc do vùng cuộn của CPUI lo (trượt mượt); ở đây chỉ cuộn ngang và đưa con trỏ vào tầm nhìn.
    fn scroll(&mut self, ui: &mut Ui<'_>, frame: &Response, scroll: &Response, lh: f32, cw: f32, text_x: f32) {
        let r = frame.rect();
        let hover = ui.input().pointer.is_some_and(|(x, y)| x >= r.x && y >= r.y && x < r.x + r.w && y < r.y + r.h);
        if hover {
            self.scroll_x += ui.input().scroll_x;
        }
        if self.follow && r.h > 0.0 {
            self.follow = false;
            let cy = self.buf.cur.line as f32 * lh;
            if cy < self.scroll_y {
                ui.set_scroll_offset(scroll, cy);
            } else if cy + lh > self.scroll_y + r.h {
                ui.set_scroll_offset(scroll, cy + lh - r.h);
            }
            let cx = self.x_of(ui, cw, self.buf.cur.line, self.buf.cur.col);
            let room = r.w - text_x - 2.0 * cw;
            if cx < self.scroll_x {
                self.scroll_x = (cx - 4.0 * cw).max(0.0);
            } else if cx > self.scroll_x + room {
                self.scroll_x = cx - room;
            }
        }
        self.scroll_x = self.scroll_x.max(0.0);
    }

    /// Thanh tìm / thay (Cmd+F): Enter = kế tiếp, Shift+Enter = trước đó, Esc = đóng.
    fn find_bar(&mut self, ui: &mut Ui<'_>, p: &Pal) {
        let Some(f) = self.find.as_mut() else { return };
        let total = self.buf.find_all(&f.query, f.case).len();
        let (mut next, mut prev, mut one, mut all, mut close) = (false, false, false, false, false);
        let focus = std::mem::take(&mut f.focus);
        ui.column().w_fill().px(8).py(6).gap(4).bg(p.card.alpha(0.6)).children(|ui| {
            ui.row().w_fill().gap(4).items_center().children(|ui| {
                let i = ui.text_input(&mut f.query).placeholder("Find").small();
                let i = if focus { i.autofocus() } else { i };
                let r = i.response();
                if focus {
                    ui.focus(&r);
                }
                if r.submitted() {
                    if ui.input().shift { prev = true } else { next = true }
                }
                let b = ui.button("Aa").small().tooltip("Match case");
                if (if f.case { b.outline() } else { b.ghost() }).clicked() {
                    f.case = !f.case;
                }
                ui.text(format_args!("{total}")).text_size(XS).muted();
                prev |= ui.button("↑").small().ghost().clicked();
                next |= ui.button("↓").small().ghost().clicked();
                close = ui.button("×").small().ghost().clicked();
            });
            ui.row().w_fill().gap(4).items_center().children(|ui| {
                ui.text_input(&mut f.replace).placeholder("Replace").small();
                one = ui.button("Replace").small().ghost().disabled(total == 0).clicked();
                all = ui.button("All").small().ghost().disabled(total == 0).clicked();
            });
        });
        ui.separator();
        let (q, rep, case) = (f.query.clone(), f.replace.clone(), f.case);
        if close {
            self.find = None;
            return;
        }
        if one {
            if self.buf.selected_text().is_some_and(|t| if case { t == q } else { t.to_lowercase() == q.to_lowercase() }) {
                self.buf.replace_selection(&rep);
            }
            next = true;
        }
        if all {
            self.buf.replace_all_matches(&q, &rep, case);
        }
        if next || prev {
            if let Some((a, b)) = self.buf.find(&q, case, prev) {
                self.buf.set_cursor(a, false);
                self.buf.set_cursor(b, true);
                self.follow = true;
            }
        }
    }

    /// Ctrl+G: đến dòng.
    fn goto_bar(&mut self, ui: &mut Ui<'_>) {
        let Some(mut text) = self.goto.take() else { return };
        let mut go = false;
        let mut close = false;
        ui.row().w_fill().px(8).py(6).gap(6).items_center().children(|ui| {
            ui.text(format_args!("Go to line (1–{}):", self.buf.lines.len())).text_size(XS).muted();
            go = ui.text_input(&mut text).small().w(120).autofocus().submitted();
            close = ui.button("×").small().ghost().clicked();
        });
        ui.separator();
        if close {
            return;
        }
        if go {
            if let Ok(n) = text.trim().parse::<usize>() {
                self.buf.set_cursor(Pos::new(n.saturating_sub(1), 0), false);
                self.follow = true;
                self.want_focus = true;
            }
            return;
        }
        self.goto = Some(text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cpui::{App, Context, Offscreen, Theme};

    struct Host(CodeView);

    impl App for Host {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.show(ui, "modern-dark");
        }
    }

    /// Vòng nhập liệu thật của CPUI (không cửa sổ): gõ chữ tiếng Việt, Enter, Backspace, hoàn tác.
    #[test]
    fn typing_through_cpui_input() {
        let mut target = Offscreen::new(600.0, 300.0, 1.0).unwrap();
        let mut ctx = Context::new(Theme::dark());
        let mut app = Host(CodeView::new("fn main() {}", std::path::Path::new("a.rs"), None));
        ctx.frame(&mut target, &mut app);
        ctx.frame(&mut target, &mut app);
        // Con trỏ ở cuối dòng rồi gõ.
        app.0.buf.set_cursor(Pos::new(0, 11), false);
        ctx.input.text = "xin chào".into();
        ctx.frame(&mut target, &mut app);
        ctx.input.text.clear();
        assert_eq!(app.0.buf.lines[0], "fn main() {xin chào}");
        ctx.input.keys = vec![Key::Enter];
        ctx.frame(&mut target, &mut app);
        ctx.input.keys.clear();
        assert_eq!(app.0.buf.lines, vec!["fn main() {xin chào", "}"]);
        ctx.input.keys = vec![Key::Undo];
        ctx.frame(&mut target, &mut app);
        ctx.input.keys.clear();
        assert_eq!(app.0.buf.lines.len(), 1);
        assert!(app.0.spans.first().is_some_and(|s| !s.is_empty()), "rust highlighting");
    }
}
