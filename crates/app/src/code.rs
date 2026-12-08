//! Trình soạn code (GĐ5b): một canvas nhận chữ (cả bộ gõ tiếng Việt) và phím soạn thảo, chỉ vẽ các dòng đang
//! thấy. Có số dòng, vạch dòng thêm / sửa / xoá so với git, tô màu tree-sitter, tìm / thay, đến dòng, bật / tắt
//! chú thích, nhân đôi / xoá / chuyển dòng, phóng to chữ.

use std::time::{Duration, Instant};

use branchpad_core::LineMarkKind;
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
    /// Chiều cao / bề rộng vùng soạn lần vẽ trước.
    view_h: f32,
    view_w: f32,
    /// Lần bấm chuột trước (thời điểm, x, y, số lần liên tiếp) để nhận bấm đúp / ba lần.
    last_click: Option<(Instant, f32, f32, u32)>,
    /// Nội dung trong git (HEAD) để đánh dấu dòng; `None` = file mới / không theo dõi.
    base: Option<String>,
    marks: Vec<Option<LineMarkKind>>,
    marks_version: u64,
    marks_at: Instant,
    /// Vị trí cuộn dọc đọc từ vùng cuộn của CPUI (trượt mượt, quán tính như khung chat).
    scroll_y: f32,
    scroll_x: f32,
    /// Vùng cuộn của khung hình trước.
    area: Option<Response>,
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
    /// Gập dòng dài theo bề rộng cột (bản GPUI mặc định bật; Alt+Z bật / tắt).
    pub wrap: bool,
    /// Hàng hiển thị: (dòng, byte đầu, byte cuối). Không gập thì mỗi dòng một hàng.
    rows: Vec<(usize, usize, usize)>,
    /// Hàng đầu của từng dòng trong `rows`.
    line_row: Vec<usize>,
    /// Cách gập từng dòng lần trước, theo mã băm nội dung (gõ phím chỉ tính lại dòng đổi).
    row_cache: Vec<(u64, Vec<(usize, usize)>)>,
    rows_key: (u64, u32, u32, bool),
    /// Vị trí x muốn giữ khi đi lên / xuống theo hàng.
    want_x: Option<f32>,
    /// Vùng soạn trên cửa sổ lần vẽ trước (test bấm chuột).
    pub view_rect: Rect,
    /// Bề rộng phần chữ (gập dòng theo bề rộng này).
    text_w: f32,
}

/// Số hàng mỗi khối canvas. Khối không đổi khi cuộn nên CPUI chỉ vẽ lại vùng trình soạn, không phải cả cửa sổ.
const BLOCK: usize = 64;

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

/// Cỡ chữ trình soạn trong Cài đặt (`editor_font_size`), dùng cho tab mới mở và Cmd+0.
static EDITOR_FONT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

pub fn set_editor_font(size: f32) {
    EDITOR_FONT.store(size.to_bits(), std::sync::atomic::Ordering::Relaxed);
}

pub fn editor_font() -> f32 {
    let size = f32::from_bits(EDITOR_FONT.load(std::sync::atomic::Ordering::Relaxed));
    if size >= 9.0 { size } else { 14.0 }
}

impl CodeView {
    pub fn new(text: &str, path: &std::path::Path, base: Option<String>) -> Self {
        let lang = branchpad_core::language_for(path);
        let size = editor_font();
        Self {
            buf: Buffer::from_text(text),
            lang,
            hl: Highlighter::new(lang),
            spans: Vec::new(),
            hl_version: u64::MAX,
            hl_range: 0..0,
            view_h: 800.0,
            view_w: 600.0,
            last_click: None,
            base,
            marks: Vec::new(),
            marks_version: u64::MAX,
            marks_at: Instant::now() - Duration::from_secs(10),
            scroll_y: 0.0,
            scroll_x: 0.0,
            area: None,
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
            wrap: true,
            rows: Vec::new(),
            line_row: Vec::new(),
            row_cache: Vec::new(),
            rows_key: (u64::MAX, 0, 0, false),
            want_x: None,
            view_rect: Rect::new(0.0, 0.0, 0.0, 0.0),
            text_w: 600.0,
        }
    }

    /// Đến dòng `line` (từ 1), cuộn tới và lấy focus.
    pub fn goto(&mut self, line: usize) {
        self.buf.set_cursor(Pos::new(line.saturating_sub(1), 0), false);
        self.follow = true;
        self.want_focus = true;
    }

    pub fn language(&self) -> &'static str {
        self.lang
    }

    /// File được đặt tên (lưu tab "Untitled" lần đầu): tô màu theo ngôn ngữ của tên mới.
    pub fn set_path(&mut self, path: &std::path::Path) {
        let lang = branchpad_core::language_for(path);
        if lang != self.lang {
            self.lang = lang;
            self.hl = Highlighter::new(lang);
            self.hl_version = u64::MAX;
        }
    }

    /// Đặt lại nội dung (file đổi trên đĩa), giữ vị trí cuộn.
    pub fn reload(&mut self, text: &str) {
        let (cur, version) = (self.buf.cur, self.buf.version);
        self.buf = Buffer::from_text(text);
        self.buf.cur = self.buf.clamp(cur);
        // Số phiên bản tăng tiếp: buffer mới bắt đầu từ 0, nếu file chưa sửa (cũng 0) thì cache theo phiên bản
        // (hàng gập dòng) tưởng nội dung không đổi và cắt chữ mới theo vị trí của chữ cũ → crash.
        self.buf.version = version + 1;
        self.hl_version = u64::MAX;
        self.marks_version = u64::MAX;
        self.rows_key.0 = u64::MAX;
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
        // Vùng thấy tính theo hàng hiển thị (gập dòng) của lần vẽ trước, đổi ra dòng.
        let r0 = (self.scroll_y / lh) as usize;
        let r1 = r0 + (self.view_h / lh) as usize + 2;
        let line_of = |r: usize| self.rows.get(r.min(self.rows.len().saturating_sub(1))).map_or(r, |x| x.0);
        let (first, last) = if self.rows.is_empty() { (r0, r1) } else { (line_of(r0), line_of(r1) + 1) };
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

    pub fn show(&mut self, ui: &mut Ui<'_>, theme_id: &str) -> Events {
        let mut ev = Events { save: false };
        let p = style::pal(ui);
        if let Some(a) = self.area {
            self.scroll_y = ui.scroll_offset(&a);
            // Đo hiệu năng: `BRANCHPAD_BENCH=edscroll` cuộn qua lại 30 px mỗi 16 ms.
            let secs: u64 = std::env::var("BRANCHPAD_BENCH_SECS").ok().and_then(|v| v.parse().ok()).unwrap_or(u64::MAX);
            thread_local!(static BEGIN: std::time::Instant = std::time::Instant::now());
            let running = BEGIN.with(|b| b.elapsed().as_secs() < secs);
            if running && std::env::var("BRANCHPAD_BENCH").as_deref() == Ok("edscroll") {
                let max = (self.buf.lines.len() as f32 * self.line_h() - self.view_h).max(0.0);
                thread_local!(static START: std::time::Instant = std::time::Instant::now());
                let t = START.with(|s| s.elapsed().as_millis());
                let phase = ((t / 16) as f64 * 30.0 % (2.0 * max.max(1.0) as f64)) as f32;
                let y = if phase > max { 2.0 * max - phase } else { phase };
                ui.set_scroll_offset(&a, y);
                // Vẽ liên tục như lúc trượt quán tính của trackpad (tốc độ do frame clock quyết định).
                ui.request_repaint();
                thread_local!(static N: std::cell::Cell<(u128, u32)> = const { std::cell::Cell::new((0, 0)) });
                N.with(|n| {
                    let (t0, k) = n.get();
                    if t - t0 >= 1000 {
                        eprintln!("edscroll: {k} khung/s, offset {:.0}", self.scroll_y);
                        n.set((t, 0));
                    } else {
                        n.set((t0, k + 1));
                    }
                });
            }
        }
        // Chụp thử: `BRANCHPAD_DEMO_LINE=n` đưa con trỏ tới dòng n một lần.
        if self.buf.version == 0 && !self.demo_done {
            self.demo_done = true;
            if let Some(n) = std::env::var("BRANCHPAD_DEMO_LINE").ok().and_then(|v| v.parse::<usize>().ok()) {
                self.buf.set_cursor(Pos::new(n.saturating_sub(1), 0), false);
                self.follow = true;
            }
        }
        // Thanh tìm / thay có thể sửa chữ (Replace, All): tô màu sau đó để màu khớp chữ sẽ vẽ.
        self.find_bar(ui, &p);
        self.goto_bar(ui);
        self.refresh();
        let font = self.font();
        let cw = ui.font_system().measure(font, "M");
        let lh = self.line_h();
        let digits = self.buf.lines.len().to_string().len().max(3) as f32;
        let gutter = digits * cw + 26.0;
        let text_x = gutter + 8.0;
        let text_w = (self.view_w - text_x - 2.0 * cw).max(cw * 20.0);
        self.text_w = text_w;
        self.layout(ui, cw, text_w);
        let syntax = palette(theme_id, p.dark);
        let sel = self.buf.selection();
        let cur = self.buf.cur;
        let (sy, sx) = (self.scroll_y, if self.wrap { 0.0 } else { self.scroll_x });
        let matches: Vec<(Pos, Pos)> = self.find.as_ref().map(|f| self.buf.find_all(&f.query, f.case)).unwrap_or_default();
        let focused = self.focus;
        // Con trỏ nhấp nháy cùng nhịp với ô nhập của CPUI (chỉ khi có focus).
        let caret_on = focused && cpui::caret_visible(ui);
        let preedit = self.preedit.clone();
        let view_h = self.view_h;
        let nrows = self.rows.len();
        let first_block = ((sy / lh) as usize / BLOCK).saturating_sub(1);
        let last_block = (((sy + view_h) / lh) as usize / BLOCK + 2).min(nrows.div_ceil(BLOCK));
        let fs = self.font_size;
        // Ô nhận phím và chữ từ bộ gõ (focus ở đây; các khối chữ chỉ để vẽ).
        let ime = ui.canvas(Sizing::FILL, 1).ime().focusable().paint(|pt| {
            let (w, h) = pt.size();
            pt.rect(Rect::new(0.0, 0.0, w, h), p.bg);
        });
        // Các khối `BLOCK` hàng trong vùng cuộn của CPUI (trượt mượt); khối ngoài tầm nhìn là khoảng trống.
        let (scroll, frame) = ui.column().w_fill().h_fill().children_with_response(|ui| {
            let (_, scroll) = ui.scroll().w_fill().h_fill().children_with_response(|ui| {
                if first_block > 0 {
                    ui.key("above", |ui| ui.column().w_fill().h(first_block as f32 * BLOCK as f32 * lh).children(|_| {}));
                }
                for blk in first_block..last_block {
                    let (r0, r1) = (blk * BLOCK, ((blk + 1) * BLOCK).min(nrows));
                    let rows = &self.rows[r0..r1];
                    ui.key(("blk", blk), |ui| {
                        ui.canvas(Sizing::FILL, (r1 - r0) as f32 * lh).paint(|pt| {
                            let (w, _) = pt.size();
                            let measure = |pt: &cpui::Painter<'_>, s: &str| -> f32 {
                                if s.is_ascii() && !s.contains('\t') {
                                    s.len() as f32 * cw
                                } else {
                                    pt.measure(font, &disp(s))
                                }
                            };
                            let ty = (lh - fs * 1.25) / 2.0;
                            pt.rect(Rect::new(0.0, 0.0, gutter, (r1 - r0) as f32 * lh), p.bg);
                            for (k, &(li, a, b)) in rows.iter().enumerate() {
                                let y = k as f32 * lh;
                                // Vị trí lệch (cache cũ) chỉ làm vẽ sai một khung, không được làm sập app (panic = abort).
                                let Some(line) = self.buf.lines.get(li) else { continue };
                                let (a, b) = (floor_boundary(line, a), floor_boundary(line, b));
                                let last_of_line = b == line.len();
                                if li == cur.line && sel.is_none() {
                                    pt.rect(Rect::new(gutter, y, w - gutter, lh), p.hover.alpha(0.6));
                                }
                                let x_of = |pt: &cpui::Painter<'_>, c: usize| text_x - sx + measure(pt, &line[a..floor_boundary(line, c.clamp(a, b))]);
                                // Vùng chọn trong hàng.
                                if let Some((sa, sb)) = sel.filter(|(sa, sb)| sa.line <= li && li <= sb.line) {
                                    let ca = if sa.line == li { sa.col.max(a) } else { a };
                                    let cb = if sb.line == li { sb.col.min(b) } else { b };
                                    let tail = sb.line > li && last_of_line;
                                    if ca < cb || (ca == cb && tail && ca <= b) || (sa.line < li && sb.line > li) {
                                        let x0 = x_of(pt, ca);
                                        let x1 = x_of(pt, cb) + if tail { cw * 0.6 } else { 0.0 };
                                        pt.rect(Rect::new(x0, y, (x1 - x0).max(2.0), lh), p.primary.alpha(0.30));
                                    }
                                }
                                for (ma, mb) in matches.iter().filter(|(ma, mb)| ma.line == li && ma.col < b && mb.col > a) {
                                    let x0 = x_of(pt, ma.col);
                                    let x1 = x_of(pt, mb.col);
                                    pt.rounded(Rect::new(x0 - 1.0, y + 1.0, x1 - x0 + 2.0, lh - 2.0), 3.0, p.warning.alpha(0.35));
                                }
                                // Chữ theo đoạn tô màu, cắt theo hàng.
                                let spans = self.spans.get(li).map(Vec::as_slice).unwrap_or(&[]);
                                let mut at = a;
                                let draw = |pt: &mut cpui::Painter<'_>, s0: usize, s1: usize, c: Color| {
                                    let (s0, s1) = (floor_boundary(line, s0.max(a)), floor_boundary(line, s1.min(b)));
                                    if s0 < s1 {
                                        let x = x_of(pt, s0);
                                        if x < w {
                                            pt.text(font, (x, y + ty), disp(&line[s0..s1]), c);
                                        }
                                    }
                                };
                                for &(s0, s1, class) in spans {
                                    let (s0, s1) = (s0 as usize, s1 as usize);
                                    if s1 <= a || s0 >= b {
                                        continue;
                                    }
                                    draw(pt, at, s0, p.fg);
                                    draw(pt, s0, s1, syntax[class as usize]);
                                    at = s1.max(at);
                                }
                                draw(pt, at, b, p.fg);
                                // Số dòng chỉ ở hàng đầu của dòng.
                                if a == 0 {
                                    pt.rect(Rect::new(0.0, y, gutter, lh), p.bg);
                                    let n = (li + 1).to_string();
                                    let c = if li == cur.line { p.fg } else { p.muted.alpha(0.7) };
                                    pt.text(font, (gutter - 14.0 - n.len() as f32 * cw, y + ty), &n, c);
                                }
                                match self.marks.get(li).copied().flatten() {
                                    Some(LineMarkKind::Added) => pt.rect(Rect::new(gutter - 6.0, y, 4.0, lh), p.success),
                                    Some(LineMarkKind::Modified) => pt.rect(Rect::new(gutter - 6.0, y, 4.0, lh), p.warning),
                                    Some(LineMarkKind::Deleted) if a == 0 => pt.rect(Rect::new(gutter - 8.0, y - 2.0, 8.0, 4.0), p.danger),
                                    _ => {}
                                }
                                // Con trỏ / chữ đang gõ dở: ở hàng chứa nó (cuối hàng gập thì sang hàng sau).
                                let here = li == cur.line && cur.col >= a && (cur.col < b || last_of_line);
                                if focused && here {
                                    let x = x_of(pt, cur.col);
                                    if !preedit.is_empty() {
                                        let pw = pt.measure(font, &preedit);
                                        pt.rect(Rect::new(x, y, pw, lh), p.bg);
                                        pt.text(font, (x, y + ty), &preedit, p.fg);
                                        pt.rect(Rect::new(x, y + lh - 3.0, pw, 1.0), p.fg);
                                    } else if caret_on {
                                        pt.rect(Rect::new(x, y + 2.0, 2.0, lh - 4.0), p.primary);
                                    }
                                }
                            }
                        })
                    });
                }
                let below = nrows.saturating_sub(last_block * BLOCK) as f32 * lh + view_h * 0.5;
                ui.key("below", |ui| ui.column().w_fill().h(below).children(|_| {}));
            });
            scroll
        });
        self.area = Some(scroll);
        if std::mem::take(&mut self.want_focus) {
            ui.focus(&ime);
        }
        self.focus = ime.focused();
        self.view_rect = frame.rect();
        if frame.rect().h > 0.0 {
            self.view_h = frame.rect().h;
            self.view_w = frame.rect().w;
        }
        self.handle_mouse(ui, &ime, &frame, &scroll, cw, lh, text_x);
        if ime.focused() {
            ev.save |= self.handle_keys(ui, &ime, cw, lh, text_x);
        }
        // Nội dung có thể vừa đổi: hàng hiển thị phải khớp trước khi cuộn theo con trỏ / đặt ô bộ gõ.
        self.layout(ui, cw, self.text_w);
        self.scroll(ui, &frame, &scroll, lh, cw, text_x);
        // Ô gợi ý của bộ gõ mở ngay chỗ con trỏ.
        let v = frame.rect();
        let row = self.row_of(self.buf.cur);
        let (_, a, _) = self.rows.get(row).copied().unwrap_or((0, 0, 0));
        let cx = text_x - sx + self.x_in(ui, cw, self.buf.cur.line, a, self.buf.cur.col);
        let cy = row as f32 * lh - self.scroll_y;
        ui.set_ime_caret(&ime, Rect::new(v.x + cx, v.y + cy, 2.0, lh));
        ev
    }

    /// Chia các dòng thành hàng hiển thị theo bề rộng `max_w` (gập ở dấu cách nếu được).
    fn layout(&mut self, ui: &Ui<'_>, cw: f32, max_w: f32) {
        let key = (self.buf.version, max_w.to_bits(), self.font_size.to_bits(), self.wrap);
        if key == self.rows_key && !self.rows.is_empty() {
            return;
        }
        self.rows_key = key;
        let font = self.font();
        self.row_cache.resize(self.buf.lines.len(), (0, Vec::new()));
        self.rows.clear();
        self.line_row.clear();
        for (li, line) in self.buf.lines.iter().enumerate() {
            self.line_row.push(self.rows.len());
            if !self.wrap {
                self.rows.push((li, 0, line.len()));
                continue;
            }
            let mut h = std::collections::hash_map::DefaultHasher::new();
            std::hash::Hash::hash(line, &mut h);
            std::hash::Hash::hash(&max_w.to_bits(), &mut h);
            std::hash::Hash::hash(&self.font_size.to_bits(), &mut h);
            let hash = std::hash::Hasher::finish(&h);
            if self.row_cache[li].0 != hash || self.row_cache[li].1.is_empty() {
                self.row_cache[li] = (hash, wrap_line(ui, font, cw, line, max_w));
            }
            for &(a, b) in &self.row_cache[li].1 {
                self.rows.push((li, a, b));
            }
        }
    }

    /// Hàng hiển thị chứa vị trí `p`.
    fn row_of(&self, p: Pos) -> usize {
        let Some(&first) = self.line_row.get(p.line) else { return 0 };
        let mut r = first;
        while r + 1 < self.rows.len() && self.rows[r + 1].0 == p.line && self.rows[r + 1].1 <= p.col && p.col >= self.rows[r].2 {
            r += 1;
        }
        r
    }

    /// x (tính từ đầu chữ) của cột `col` trong hàng bắt đầu ở byte `a` của dòng `line`.
    fn x_in(&self, ui: &Ui<'_>, cw: f32, line: usize, a: usize, col: usize) -> f32 {
        let Some(l) = self.buf.lines.get(line) else { return 0.0 };
        let col = floor_boundary(l, col);
        let s = &l[floor_boundary(l, a.min(col))..col];
        if s.is_ascii() && !s.contains('\t') {
            s.len() as f32 * cw
        } else {
            ui.font_system().measure(self.font(), &disp(s))
        }
    }

    /// Vị trí gần x nhất trong hàng `row`.
    fn pos_at(&self, ui: &Ui<'_>, cw: f32, row: usize, x: f32) -> Pos {
        let Some(&(li, a, b)) = self.rows.get(row) else { return self.buf.cur };
        let Some(l) = self.buf.lines.get(li) else { return self.buf.cur };
        let b = floor_boundary(l, b);
        let a = floor_boundary(l, a.min(b));
        let bounds: Vec<usize> = l[a..b].char_indices().map(|(i, _)| a + i).chain(std::iter::once(b)).collect();
        let (mut lo, mut hi) = (0usize, bounds.len() - 1);
        while lo < hi {
            let mid = (lo + hi).div_ceil(2);
            if self.x_in(ui, cw, li, a, bounds[mid]) <= x {
                lo = mid;
            } else {
                hi = mid - 1;
            }
        }
        if lo + 1 < bounds.len() {
            let xa = self.x_in(ui, cw, li, a, bounds[lo]);
            let xb = self.x_in(ui, cw, li, a, bounds[lo + 1]);
            if x - xa > (xb - xa) / 2.0 {
                lo += 1;
            }
        }
        // Hàng gập (không phải hàng cuối của dòng): không đặt con trỏ sau ký tự cuối, nó thuộc hàng sau.
        let mut col = bounds[lo];
        if col == b && b < l.len() && lo > 0 {
            col = bounds[lo - 1];
        }
        Pos::new(li, col)
    }

    /// Lên / xuống `n` hàng hiển thị, giữ vị trí x.
    fn vmove(&mut self, ui: &Ui<'_>, cw: f32, n: isize, select: bool) {
        // Có thể vừa gõ trong cùng khung: tính lại hàng hiển thị cho nội dung mới trước khi dùng.
        self.layout(ui, cw, self.text_w);
        let row = self.row_of(self.buf.cur);
        let (li, a, _) = self.rows[row];
        let x = match self.want_x {
            Some(x) => x,
            None => self.x_in(ui, cw, li, a, self.buf.cur.col),
        };
        self.want_x = Some(x);
        let target = (row as isize + n).clamp(0, self.rows.len() as isize - 1) as usize;
        let p = if target == row {
            if n < 0 { Pos::new(0, 0) } else { Pos::new(self.buf.lines.len() - 1, self.buf.lines.last().map_or(0, String::len)) }
        } else {
            self.pos_at(ui, cw, target, x)
        };
        let want = self.want_x;
        self.buf.set_cursor(p, select);
        self.want_x = want;
    }

    #[allow(clippy::too_many_arguments)]
    fn handle_mouse(&mut self, ui: &mut Ui<'_>, ime: &Response, frame: &Response, scroll: &Response, cw: f32, lh: f32, text_x: f32) {
        let v = frame.rect();
        let Some((px, py)) = ui.input().pointer else { return };
        let sx = if self.wrap { 0.0 } else { self.scroll_x };
        let at = |me: &Self, ui: &Ui<'_>| {
            let row = (((py - v.y + me.scroll_y) / lh).floor().max(0.0) as usize).min(me.rows.len().saturating_sub(1));
            me.pos_at(ui, cw, row, (px - v.x - text_x + sx).max(0.0))
        };
        let inside = px >= v.x && py >= v.y && px < v.x + v.w && py < v.y + v.h;
        // Bấm nhiều lần: đếm theo khoảng thời gian và vị trí (các khối chữ là canvas thường).
        if ui.input().pressed && inside {
            let now = Instant::now();
            let near = self.last_click.is_some_and(|(t, x, y, _)| now - t < Duration::from_millis(400) && (x - px).abs() < 4.0 && (y - py).abs() < 4.0);
            let clicks = if near { self.last_click.map_or(1, |c| c.3 + 1) } else { 1 };
            self.last_click = Some((now, px, py, clicks));
            let p = at(self, ui);
            match clicks {
                2 => self.buf.select_word_at(p),
                3 => self.buf.select_line(p.line),
                _ => {
                    let shift = ui.input().shift;
                    self.buf.set_cursor(p, shift);
                    self.dragging = true;
                }
            }
            self.want_x = None;
            ui.focus(ime);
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
    }

    /// Phím khi trình soạn có focus. Trả về `true` khi cần lưu (Cmd+S).
    fn handle_keys(&mut self, ui: &mut Ui<'_>, area: &Response, cw: f32, lh: f32, _text_x: f32) -> bool {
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
        let page = ((self.view_h / lh) as isize - 2).max(1);
        let vertical = k(ui, Key::Up) || k(ui, Key::Down) || k(ui, Key::PageUp) || k(ui, Key::PageDown);
        if !vertical {
            self.want_x = None;
        }
        if k(ui, Key::Up) {
            if sc(ui, "alt-up") && !ro {
                self.move_line(true);
            } else if cmd {
                self.buf.doc_start(shift);
            } else {
                self.vmove(ui, cw, -1, shift);
            }
        }
        if k(ui, Key::Down) {
            if sc(ui, "alt-down") && !ro {
                self.move_line(false);
            } else if cmd {
                self.buf.doc_end(shift);
            } else {
                self.vmove(ui, cw, 1, shift);
            }
        }
        if k(ui, Key::PageUp) {
            self.vmove(ui, cw, -page, shift);
        }
        if k(ui, Key::PageDown) {
            self.vmove(ui, cw, page, shift);
        }
        if sc(ui, "alt-z") {
            self.wrap = !self.wrap;
            self.scroll_x = 0.0;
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
            self.font_size = editor_font();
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
        if hover && !self.wrap {
            self.scroll_x += ui.input().scroll_x;
        }
        if self.follow && r.h > 0.0 {
            self.follow = false;
            let cy = self.row_of(self.buf.cur) as f32 * lh;
            if cy < self.scroll_y {
                ui.set_scroll_offset(scroll, cy);
            } else if cy + lh > self.scroll_y + r.h {
                ui.set_scroll_offset(scroll, cy + lh - r.h);
            }
            let cx = self.x_of(ui, cw, self.buf.cur.line, self.buf.cur.col);
            let room = r.w - text_x - 2.0 * cw;
            if self.wrap {
                self.scroll_x = 0.0;
            } else if cx < self.scroll_x {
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

/// Ranh giới ký tự gần nhất không vượt `at` (cắt chuỗi an toàn khi vị trí lệch giữa chữ có dấu).
fn floor_boundary(s: &str, at: usize) -> usize {
    let mut i = at.min(s.len());
    while !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

/// Gập một dòng vào bề rộng `max_w`: trả về các khoảng byte (đầu, cuối). Ưu tiên ngắt sau dấu cách; từ dài
/// hơn cả hàng thì ngắt giữa từ.
fn wrap_line(ui: &Ui<'_>, font: Font, cw: f32, line: &str, max_w: f32) -> Vec<(usize, usize)> {
    if line.is_empty() {
        return vec![(0, 0)];
    }
    let simple = line.is_ascii() && !line.contains('\t');
    if simple && line.len() as f32 * cw <= max_w {
        return vec![(0, line.len())];
    }
    let width = |s: &str| if s.is_ascii() && !s.contains('\t') { s.len() as f32 * cw } else { ui.font_system().measure(font, &disp(s)) };
    if width(line) <= max_w {
        return vec![(0, line.len())];
    }
    let mut out = Vec::new();
    let mut start = 0usize;
    while start < line.len() {
        // Điểm ngắt xa nhất còn vừa hàng.
        let mut fit = start;
        let mut space = None;
        for (i, c) in line[start..].char_indices() {
            let end = start + i + c.len_utf8();
            if width(&line[start..end]) > max_w {
                break;
            }
            fit = end;
            if c == ' ' {
                space = Some(end);
            }
        }
        if fit >= line.len() {
            out.push((start, line.len()));
            break;
        }
        let end = match space {
            Some(sp) if sp > start => sp,
            _ if fit > start => fit,
            // Một ký tự còn rộng hơn hàng: vẫn lấy nó để không lặp mãi.
            _ => start + line[start..].chars().next().map_or(1, char::len_utf8),
        };
        out.push((start, end));
        start = end;
    }
    out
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

    /// Gõ ngẫu nhiên (chữ có dấu, Enter, xoá, phím mũi tên, gập dòng) qua vòng nhập liệu thật: không được panic.
    #[test]
    fn random_editing_does_not_panic() {
        let mut target = Offscreen::new(420.0, 300.0, 1.0).unwrap();
        let mut ctx = Context::new(Theme::dark());
        let text = "fn main() {\n    // Chú thích tiếng Việt rất dài để gập dòng: xin chào thế giới, đây là một dòng dài\n}\n";
        let mut app = Host(CodeView::new(text, std::path::Path::new("a.rs"), None));
        ctx.frame(&mut target, &mut app);
        ctx.frame(&mut target, &mut app);
        let words = ["ế", "xin chào ", "đợi", " ", "{", "\t", "ươ", "a", "😀"];
        let keys = [Key::Enter, Key::Backspace, Key::Delete, Key::Up, Key::Down, Key::Left, Key::Right, Key::PageDown, Key::PageUp, Key::Home, Key::End, Key::WordLeft, Key::WordRight, Key::Undo, Key::Redo];
        // `BRANCHPAD_FUZZ=seed:số_thao_tác` để chạy nặng hơn.
        let (mut seed, ops) = std::env::var("BRANCHPAD_FUZZ")
            .ok()
            .and_then(|v| v.split_once(':').and_then(|(a, b)| Some((a.parse().ok()?, b.parse().ok()?))))
            .unwrap_or((12345u64, 3000usize));
        let mut rnd = |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n as u64) as usize
        };
        for i in 0..ops {
            match rnd(3) {
                0 => ctx.input.text = words[rnd(words.len())].to_string(),
                1 => ctx.input.push_key(keys[rnd(keys.len())]),
                _ => {
                    ctx.input.text = words[rnd(words.len())].to_string();
                    ctx.input.push_key(keys[rnd(keys.len())]);
                }
            }
            ctx.input.shift = rnd(4) == 0;
            if i % 400 == 0 {
                app.0.wrap = !app.0.wrap;
            }
            ctx.frame(&mut target, &mut app);
            ctx.input.text.clear();
            ctx.input.keys.clear();
        }
    }

    /// File đang mở chưa sửa (version 0) bị AI / công cụ khác đổi trên đĩa: nạp lại không được vẽ chữ mới theo
    /// hàng gập dòng của chữ cũ (từng làm sập app: "byte index is not a char boundary" ở chỗ vẽ chữ).
    #[test]
    fn reload_unedited_file_with_shorter_lines() {
        let mut target = Offscreen::new(600.0, 300.0, 1.0).unwrap();
        let mut ctx = Context::new(Theme::dark());
        let old = "// Chú thích tiếng Việt khá dài: xin chào thế giới\nfn main() {}\n";
        let mut app = Host(CodeView::new(old, std::path::Path::new("a.rs"), None));
        ctx.frame(&mut target, &mut app);
        ctx.frame(&mut target, &mut app);
        for new in ["// Đã đổi: ưu tiên\n", "// ố\nfn a() {}\nfn b() {}\n", ""] {
            app.0.reload(new);
            ctx.frame(&mut target, &mut app);
            ctx.frame(&mut target, &mut app);
            assert!(app.0.rows.iter().all(|&(li, _, b)| b <= app.0.buf.lines[li].len()), "rows after reload");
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
