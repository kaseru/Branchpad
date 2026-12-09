//! Trình soạn code (GĐ5b): một canvas nhận chữ (cả bộ gõ tiếng Việt) và phím soạn thảo, chỉ vẽ các dòng đang
//! thấy. Có số dòng, vạch dòng thêm / sửa / xoá so với git (cả thước bên phải), tô màu tree-sitter, tìm / thay,
//! đến dòng, bật / tắt chú thích, nhân đôi / xoá / chuyển dòng, menu chuột phải.

use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;
use std::time::{Duration, Instant};

use branchpad_core::LineMarkKind;
use cpui::{Color, Font, Key, Rect, Response, Shortcut, Sizing, Ui};

use crate::buffer::{Buffer, Pos};
use crate::highlight::{palette, Highlighter, Span};
use crate::style::{self, Pal, XS};
use crate::t;

/// File lớn hơn mức này hoặc có dòng dài hơn `HIGHLIGHT_MAX_LINE` thì không tô màu (bản GPUI `editor.rs:41`).
const HIGHLIGHT_MAX_BYTES: usize = 1024 * 1024;
const HIGHLIGHT_MAX_LINE: usize = 5000;
/// File lớn hơn mức này chỉ đánh dấu dòng khi mở / đổi bản gốc, không tính lại khi gõ (bản GPUI `editor.rs:37`).
const LIVE_MARKS_BYTES: usize = 512 * 1024;
/// Bề rộng thước vạch thay đổi bên phải.
const RULER_W: f32 = 4.0;

/// Trạng thái thanh tìm / thay.
#[derive(Default)]
pub struct Find {
    pub query: String,
    pub replace: String,
    pub case: bool,
    pub focus: bool,
    /// Các chỗ khớp (theo thứ tự) và khoá tính chúng (phiên bản nội dung, chữ tìm, phân biệt hoa thường): chỉ
    /// quét lại cả file khi một trong ba đổi, không phải mỗi khung hình.
    matches: Vec<(Pos, Pos)>,
    key: Option<(u64, String, bool)>,
}

/// Bản gốc để đánh dấu dòng thêm / sửa / xoá.
#[derive(Clone, Default)]
pub enum Base {
    /// Không đánh dấu: file chưa đặt tên, bản ở commit cũ, thư mục không có git.
    #[default]
    None,
    /// File chưa có trong git: mọi dòng là dòng thêm (bản GPUI `editor.rs:216`).
    Untracked,
    /// Nội dung ở HEAD.
    Head(Arc<str>),
}

impl Base {
    /// Có nội dung ở HEAD thì so với nó; không có mà ở trong repo git thì là file chưa theo dõi.
    pub fn from_head(head: Option<String>, git: bool) -> Base {
        match head {
            Some(s) => Base::Head(s.into()),
            None if git => Base::Untracked,
            None => Base::None,
        }
    }
}

/// Vạch dòng thay đổi của cả file: từng dòng (lề) và các đoạn liền nhau cùng loại (thước bên phải).
#[derive(Default)]
struct Marks {
    lines: Vec<Option<LineMarkKind>>,
    /// (dòng đầu, số dòng, loại).
    runs: Vec<(usize, usize, LineMarkKind)>,
}

/// Đánh dấu dòng của `text` so với `base` (chạy ở luồng nền: diff cả file).
fn compute_marks(base: &Base, text: &str) -> Marks {
    let n = text.split('\n').count();
    let list: Vec<(usize, LineMarkKind)> = match base {
        Base::None => Vec::new(),
        // Như bản GPUI: dòng trống sau dấu xuống dòng cuối không tính.
        Base::Untracked => (0..text.lines().count().max(1)).map(|l| (l, LineMarkKind::Added)).collect(),
        Base::Head(b) => branchpad_core::line_marks(b, text).into_iter().map(|m| (m.line, m.kind)).collect(),
    };
    let mut marks = Marks { lines: vec![None; n], runs: Vec::new() };
    for (line, kind) in list {
        if let Some(slot) = marks.lines.get_mut(line) {
            *slot = Some(kind);
        }
        match marks.runs.last_mut() {
            Some((start, len, k)) if *k == kind && *start + *len == line => *len += 1,
            _ => marks.runs.push((line, 1, kind)),
        }
    }
    marks
}

/// Việc chọn ở menu chuột phải.
#[derive(Clone, Copy)]
enum MenuAct {
    Undo,
    Redo,
    Cut,
    Copy,
    Paste,
    SelectAll,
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
    base: Base,
    marks: Marks,
    marks_version: u64,
    marks_at: Instant,
    /// Đang tính vạch dòng ở luồng nền.
    marks_job: Option<Receiver<Marks>>,
    /// Đã tính vạch dòng với bản gốc hiện tại (file lớn chỉ tính lần đầu).
    marks_ready: bool,
    /// Vị trí cuộn dọc đọc từ vùng cuộn của CPUI (trượt mượt, quán tính như khung chat).
    scroll_y: f32,
    scroll_x: f32,
    /// Vùng cuộn của khung hình trước.
    area: Option<Response>,
    dragging: bool,
    /// Đưa con trỏ vào tầm nhìn ở khung hình tới.
    follow: bool,
    pub focus: bool,
    /// Lấy focus ở khung hình tới (vừa mở file / đến dòng / chọn tab).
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

/// Cỡ chữ trình soạn trong Cài đặt (`editor_font_size`, đổi bằng Cmd+= / Cmd+- / Cmd+0), cho tab mới mở.
static EDITOR_FONT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

pub fn set_editor_font(size: f32) {
    EDITOR_FONT.store(size.to_bits(), std::sync::atomic::Ordering::Relaxed);
}

pub fn editor_font() -> f32 {
    let size = f32::from_bits(EDITOR_FONT.load(std::sync::atomic::Ordering::Relaxed));
    if size >= 9.0 { size } else { 14.0 }
}

/// Bộ tô màu cho nội dung `buf`; file quá lớn hoặc có dòng quá dài (file nén một dòng) thì không tô.
fn highlighter(lang: &str, buf: &Buffer) -> Option<Highlighter> {
    let huge = buf.text_len() > HIGHLIGHT_MAX_BYTES || buf.lines.iter().any(|l| l.len() > HIGHLIGHT_MAX_LINE);
    if huge { None } else { Highlighter::new(lang) }
}

impl CodeView {
    pub fn new(text: &str, path: &std::path::Path, base: Base) -> Self {
        let lang = branchpad_core::language_for(path);
        let buf = Buffer::from_text(text);
        Self {
            hl: highlighter(lang, &buf),
            buf,
            lang,
            spans: Vec::new(),
            hl_version: u64::MAX,
            hl_range: 0..0,
            view_h: 800.0,
            view_w: 600.0,
            last_click: None,
            base,
            marks: Marks::default(),
            marks_version: u64::MAX,
            marks_at: Instant::now() - Duration::from_secs(10),
            marks_job: None,
            marks_ready: false,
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
            font_size: editor_font(),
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

    /// Lấy focus ở khung hình tới (chọn tab, mở lại file đang mở).
    pub fn focus(&mut self) {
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
            self.hl = highlighter(lang, &self.buf);
            self.hl_version = u64::MAX;
        }
    }

    /// Nội dung đổi trên đĩa: thay bằng `text` như một lần sửa (Cmd+Z lấy lại bản cũ), giữ con trỏ và vị trí
    /// cuộn (bản GPUI `editor.rs:66`).
    pub fn reload(&mut self, text: &str) {
        let crlf = text.contains("\r\n");
        let text = text.replace("\r\n", "\n");
        self.buf.crlf = crlf;
        if self.buf.same_text(&text) {
            return;
        }
        self.buf.replace_all(&text, self.buf.cur.line, true);
        self.hl = highlighter(self.lang, &self.buf);
        self.hl_version = u64::MAX;
        self.marks_ready = false;
    }

    pub fn set_base(&mut self, base: Base) {
        self.base = base;
        self.marks_version = u64::MAX;
        self.marks_ready = false;
    }

    /// Có tô màu không (file lớn / dòng quá dài thì tắt).
    #[cfg(test)]
    fn highlighted(&self) -> bool {
        self.hl.is_some()
    }

    fn font(&self) -> Font {
        style::mono(self.font_size)
    }

    fn line_h(&self) -> f32 {
        (self.font_size * 1.5).round()
    }

    /// Tô màu vùng thấy, nhận / chạy việc đánh dấu dòng. Trả về `true` khi còn việc chờ (cần vẽ lại sau).
    fn refresh(&mut self) -> bool {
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
        // Đánh dấu dòng so với git ở luồng nền: tối đa 4 lần / giây khi đang gõ; file lớn chỉ lần đầu.
        if let Some(m) = self.marks_job.as_ref().and_then(|r| r.try_recv().ok()) {
            self.marks = m;
            self.marks_job = None;
            self.marks_ready = true;
        }
        if self.marks_version == v || self.marks_job.is_some() {
            return self.marks_job.is_some();
        }
        if matches!(self.base, Base::None) {
            self.marks = Marks::default();
            self.marks_version = v;
            return false;
        }
        if self.marks_ready && self.buf.text_len() > LIVE_MARKS_BYTES {
            self.marks_version = v;
            return false;
        }
        if self.marks_at.elapsed() < Duration::from_millis(250) {
            return true;
        }
        let (tx, rx) = mpsc::channel();
        let (base, text) = (self.base.clone(), self.buf.text());
        std::thread::spawn(move || {
            let _ = tx.send(compute_marks(&base, &text));
        });
        self.marks_job = Some(rx);
        self.marks_version = v;
        self.marks_at = Instant::now();
        true
    }

    /// Các chỗ khớp của thanh tìm cho nội dung hiện tại (quét lại khi nội dung / chữ tìm đổi).
    fn refresh_matches(&mut self) {
        let Some(f) = self.find.as_mut() else { return };
        let key = (self.buf.version, f.query.clone(), f.case);
        if f.key.as_ref() != Some(&key) {
            f.matches = self.buf.find_all(&f.query, f.case);
            f.key = Some(key);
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
        if self.refresh() {
            ui.request_repaint_after(Duration::from_millis(50));
        }
        self.refresh_matches();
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
        let focused = self.focus;
        // Con trỏ nhấp nháy cùng nhịp với ô nhập của CPUI (chỉ khi có focus).
        let caret_on = focused && cpui::caret_visible(ui);
        let preedit = self.preedit.clone();
        let view_h = self.view_h;
        let nrows = self.rows.len();
        let first_block = ((sy / lh) as usize / BLOCK).saturating_sub(1);
        let last_block = (((sy + view_h) / lh) as usize / BLOCK + 2).min(nrows.div_ceil(BLOCK));
        let fs = self.font_size;
        let ro = self.read_only;
        let mut menu = None;
        // Ô nhận phím và chữ từ bộ gõ (focus ở đây; các khối chữ chỉ để vẽ).
        let ime = ui.canvas(Sizing::FILL, 1).ime().focusable().paint(|pt| {
            let (w, h) = pt.size();
            pt.rect(Rect::new(0.0, 0.0, w, h), p.bg);
        });
        // Các khối `BLOCK` hàng trong vùng cuộn của CPUI (trượt mượt); khối ngoài tầm nhìn là khoảng trống. Bên
        // phải là thước vạch thay đổi của cả file (bản GPUI `editor.rs:1339`).
        let (scroll, frame) = ui.row().w_fill().h_fill().children_with_response(|ui| {
            let matches: &[(Pos, Pos)] = self.find.as_ref().map_or(&[], |f| &f.matches);
            let (_, scroll) = ui.scroll().w_fill().h_fill().children_with_response(|ui| {
                if first_block > 0 {
                    ui.key("above", |ui| ui.column().w_fill().h(first_block as f32 * BLOCK as f32 * lh).children(|_| {}));
                }
                for blk in first_block..last_block {
                    let (r0, r1) = (blk * BLOCK, ((blk + 1) * BLOCK).min(nrows));
                    let rows = &self.rows[r0..r1];
                    let r = ui.key(("blk", blk), |ui| {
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
                                // Chỗ khớp tìm trong hàng (danh sách đã xếp theo vị trí: tìm nhị phân tới dòng).
                                let from = matches.partition_point(|m| m.0.line < li);
                                for (ma, mb) in matches[from..].iter().take_while(|m| m.0.line == li).filter(|(ma, mb)| ma.col < b && mb.col > a) {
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
                                match self.marks.lines.get(li).copied().flatten() {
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
                    // Menu chuột phải (bản GPUI `editor.rs:78`): mỗi khối chữ là một đích bấm.
                    if let Some(Some(act)) = ui.context_menu(&r).children(|ui| edit_menu(ui, ro)) {
                        menu = Some(act);
                    }
                }
                let below = nrows.saturating_sub(last_block * BLOCK) as f32 * lh + view_h * 0.5;
                ui.key("below", |ui| ui.column().w_fill().h(below).children(|_| {}));
            });
            self.ruler(ui, &p);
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
            self.view_w = frame.rect().w - RULER_W;
        }
        self.handle_mouse(ui, &ime, &frame, &scroll, cw, lh, text_x);
        if ime.focused() {
            ev.save |= self.handle_keys(ui, &ime, cw, lh);
        }
        if let Some(act) = menu {
            self.menu_action(ui, act);
            ui.focus(&ime);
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

    /// Thước dọc 4 px bên phải: vị trí các dòng thêm / sửa / xoá trên cả file.
    fn ruler(&self, ui: &mut Ui<'_>, p: &Pal) {
        let total = self.buf.lines.len().max(1) as f32;
        ui.canvas(RULER_W, Sizing::FILL).paint(|pt| {
            let (w, h) = pt.size();
            pt.rect(Rect::new(0.0, 0.0, w, h), p.bg);
            for &(line, len, kind) in &self.marks.runs {
                let c = match kind {
                    LineMarkKind::Added => p.success,
                    LineMarkKind::Modified => p.warning,
                    LineMarkKind::Deleted => p.danger,
                };
                let y = h * line as f32 / total;
                pt.rect(Rect::new(0.0, y, w, (h * len as f32 / total).max(2.0)), c);
            }
        });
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
        let inside = px >= v.x && py >= v.y && px < v.x + v.w - RULER_W && py < v.y + v.h;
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

    /// Chép / cắt; không chọn gì thì cả dòng (như bản GPUI).
    fn copy_cut(&mut self, ui: &mut Ui<'_>, cut: bool) {
        let before = self.buf.cur;
        let whole = self.buf.selection().is_none();
        if whole {
            self.buf.select_line(self.buf.cur.line);
        }
        if let Some(t) = self.buf.selected_text() {
            ui.copy_text(t);
        }
        if cut && !self.read_only {
            self.buf.backspace(false);
        } else if whole {
            self.buf.anchor = None;
            self.buf.cur = before;
        }
    }

    fn menu_action(&mut self, ui: &mut Ui<'_>, act: MenuAct) {
        match act {
            MenuAct::Undo => {
                self.buf.undo();
            }
            MenuAct::Redo => {
                self.buf.redo();
            }
            MenuAct::Cut => self.copy_cut(ui, true),
            MenuAct::Copy => self.copy_cut(ui, false),
            MenuAct::Paste => {
                if let Some(text) = ui.clipboard_text() {
                    self.buf.insert(&text);
                }
            }
            MenuAct::SelectAll => self.buf.select_all(),
        }
        self.follow = true;
    }

    /// Phím khi trình soạn có focus. Trả về `true` khi cần lưu (Cmd+S).
    fn handle_keys(&mut self, ui: &mut Ui<'_>, area: &Response, cw: f32, lh: f32) -> bool {
        let shift = ui.input().shift;
        let cmd = ui.input().command;
        let alt = ui.input().shortcuts.iter().any(|s| s.mods.alt);
        // Phím kiểu macOS (Cmd+⌫ xoá tới đầu dòng, Ctrl+A/E/K/D/H như ô nhập của macOS) chỉ có trên macOS; nơi khác
        // Ctrl là phím lệnh (Ctrl+A chọn hết…) và Ctrl+⌫ / Ctrl+Delete xoá theo từ.
        let mac = cfg!(target_os = "macos");
        let word = if mac { alt } else { cmd };
        let k = |ui: &Ui<'_>, key: Key| ui.key_pressed_on(area, key);
        let before = (self.buf.cur, self.buf.version);
        // Chữ gõ / dán / bộ gõ.
        if let Some(ime) = ui.ime_on(area) {
            let text = ime.text().to_string();
            self.preedit = ime.preedit().to_string();
            // File markdown: Cmd+Shift+V bật / tắt xem trước (`editor.rs`), không dán.
            let preview_key = self.lang == "markdown" && sc(ui, "mod-shift-v");
            if !text.is_empty() && !self.read_only && !preview_key {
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
        // Phím kiểu ô nhập của macOS: Ctrl+A / Ctrl+E đầu / cuối dòng.
        if mac && (sc(ui, "ctrl-a") || sc(ui, "ctrl-shift-a")) {
            self.buf.set_cursor(self.buf.line_start(), shift);
        }
        if mac && (sc(ui, "ctrl-e") || sc(ui, "ctrl-shift-e")) {
            self.buf.set_cursor(self.buf.line_end(), shift);
        }
        if k(ui, Key::SelectAll) {
            self.buf.select_all();
        }
        if k(ui, Key::Copy) || k(ui, Key::Cut) {
            self.copy_cut(ui, k(ui, Key::Cut));
        }
        if !ro {
            // macOS: Cmd+⌫ / Cmd+Delete xoá tới đầu / cuối dòng, ⌥ xoá theo từ. Nơi khác: Ctrl xoá theo từ.
            if k(ui, Key::Backspace) {
                if mac && cmd { self.buf.delete_to(self.buf.line_start(), false) } else { self.buf.backspace(word) }
            }
            if k(ui, Key::Delete) {
                if mac && cmd { self.buf.delete_to(self.buf.line_end(), true) } else { self.buf.delete_forward(word) }
            }
            // Ctrl+K xoá tới cuối dòng, Ctrl+D / Ctrl+H xoá ký tự sau / trước (như ô nhập của macOS).
            if mac && sc(ui, "ctrl-k") {
                self.buf.delete_to(self.buf.line_end(), true);
            }
            if mac && sc(ui, "ctrl-d") {
                self.buf.delete_forward(false);
            }
            if mac && sc(ui, "ctrl-h") {
                self.buf.backspace(false);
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
            if self.wrap {
                self.scroll_x = 0.0;
            } else {
                // Không gập dòng mới cần x tính từ đầu dòng (đo cả dòng dài rất tốn).
                let cx = self.x_in(ui, cw, self.buf.cur.line, 0, self.buf.cur.col);
                let room = r.w - text_x - 2.0 * cw;
                if cx < self.scroll_x {
                    self.scroll_x = (cx - 4.0 * cw).max(0.0);
                } else if cx > self.scroll_x + room {
                    self.scroll_x = cx - room;
                }
            }
        }
        self.scroll_x = self.scroll_x.max(0.0);
    }

    /// Thanh tìm / thay (Cmd+F): Enter = kế tiếp, Shift+Enter = trước đó, Esc = đóng.
    fn find_bar(&mut self, ui: &mut Ui<'_>, p: &Pal) {
        self.refresh_matches();
        let sel = self.buf.selection();
        let Some(f) = self.find.as_mut() else { return };
        let total = f.matches.len();
        // "k / N": chỗ khớp đang chọn là chỗ thứ mấy.
        let at = sel.and_then(|s| f.matches.iter().position(|m| *m == s));
        let count = match (total, at) {
            (0, _) if f.query.is_empty() => String::new(),
            (0, _) => t!("editor.find.none").to_string(),
            (n, Some(k)) => t!("editor.find.count", k = k + 1, n = n),
            (n, None) => t!("editor.find.total", n = n),
        };
        let (mut next, mut prev, mut one, mut all, mut close) = (false, false, false, false, false);
        let focus = std::mem::take(&mut f.focus);
        ui.column().w_fill().px(8).py(6).gap(4).bg(p.card.alpha(0.6)).children(|ui| {
            ui.row().w_fill().gap(4).items_center().children(|ui| {
                let i = ui.text_input(&mut f.query).placeholder(t!("editor.find.placeholder")).small();
                let i = if focus { i.autofocus() } else { i };
                let r = i.response();
                if focus {
                    ui.focus(&r);
                }
                if r.submitted() {
                    if ui.input().shift { prev = true } else { next = true }
                }
                let b = ui.button("Aa").small().tooltip(t!("editor.find.match_case"));
                if (if f.case { b.outline() } else { b.ghost() }).clicked() {
                    f.case = !f.case;
                }
                ui.text(&count).text_size(XS).muted();
                prev |= ui.button("↑").small().ghost().clicked();
                next |= ui.button("↓").small().ghost().clicked();
                close = ui.button("×").small().ghost().clicked();
            });
            ui.row().w_fill().gap(4).items_center().children(|ui| {
                ui.text_input(&mut f.replace).placeholder(t!("editor.find.replace_placeholder")).small();
                one = ui.button(t!("editor.find.replace")).small().ghost().disabled(total == 0 || self.read_only).clicked();
                all = ui.button(t!("editor.find.all")).small().ghost().disabled(total == 0 || self.read_only).clicked();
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
            ui.text(t!("editor.goto.label", n = self.buf.lines.len())).text_size(XS).muted();
            go = ui.text_input(&mut text).small().w(120).autofocus().submitted();
            close = ui.button("×").small().ghost().clicked();
        });
        ui.separator();
        if close {
            self.want_focus = true;
            return;
        }
        if go {
            if let Ok(n) = text.trim().parse::<usize>() {
                self.goto(n);
            }
            self.want_focus = true;
            return;
        }
        self.goto = Some(text);
    }
}

/// Các mục menu chuột phải; trả về mục được chọn.
fn edit_menu(ui: &mut Ui<'_>, read_only: bool) -> Option<MenuAct> {
    let mut pick = None;
    let mut item = |ui: &mut Ui<'_>, label: &str, key: &str, act: MenuAct, on: bool| {
        let mut it = ui.menu_item(label).disabled(!on);
        if let Some(s) = Shortcut::parse(key) {
            it = it.shortcut(s);
        }
        if it.clicked() {
            pick = Some(act);
        }
    };
    item(ui, t!("actions.edit.undo"), "mod-z", MenuAct::Undo, !read_only);
    item(ui, t!("actions.edit.redo"), "mod-shift-z", MenuAct::Redo, !read_only);
    ui.menu_separator();
    item(ui, t!("actions.edit.cut"), "mod-x", MenuAct::Cut, !read_only);
    item(ui, t!("actions.edit.copy"), "mod-c", MenuAct::Copy, true);
    item(ui, t!("actions.edit.paste"), "mod-v", MenuAct::Paste, !read_only);
    ui.menu_separator();
    item(ui, t!("actions.edit.select_all"), "mod-a", MenuAct::SelectAll, true);
    pick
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
/// hơn cả hàng thì ngắt giữa từ. Cộng dồn bề rộng từng ký tự (chữ đều), ký tự không phải ASCII đo một lần rồi nhớ:
/// đi qua dòng đúng một lần, file nén một dòng vài MB vẫn nhanh.
fn wrap_line(ui: &Ui<'_>, font: Font, cw: f32, line: &str, max_w: f32) -> Vec<(usize, usize)> {
    if line.is_empty() {
        return vec![(0, 0)];
    }
    if line.len() as f32 * cw <= max_w && line.is_ascii() && !line.contains('\t') {
        return vec![(0, line.len())];
    }
    let mut widths: std::collections::HashMap<char, f32> = std::collections::HashMap::new();
    let mut width = |c: char| match c {
        '\t' => 4.0 * cw,
        c if c.is_ascii() => cw,
        c => *widths.entry(c).or_insert_with(|| ui.font_system().measure(font, c.encode_utf8(&mut [0; 4]))),
    };
    let mut out = Vec::new();
    let (mut start, mut x) = (0usize, 0.0f32);
    // Chỗ ngắt sau dấu cách gần nhất trong hàng: (byte, bề rộng tới đó).
    let mut space: Option<(usize, f32)> = None;
    for (i, c) in line.char_indices() {
        let w = width(c);
        while x + w > max_w && i > start {
            match space.take().filter(|&(sp, _)| sp > start) {
                Some((sp, xs)) => {
                    out.push((start, sp));
                    start = sp;
                    x -= xs;
                }
                // Một ký tự còn rộng hơn hàng vẫn đứng một mình một hàng (không lặp mãi).
                None => {
                    out.push((start, i));
                    start = i;
                    x = 0.0;
                }
            }
        }
        x += w;
        if c == ' ' {
            space = Some((i + 1, x));
        }
    }
    out.push((start, line.len()));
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
        let mut app = Host(CodeView::new(text, std::path::Path::new("a.rs"), Base::None));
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
        let mut app = Host(CodeView::new(old, std::path::Path::new("a.rs"), Base::None));
        ctx.frame(&mut target, &mut app);
        ctx.frame(&mut target, &mut app);
        for new in ["// Đã đổi: ưu tiên\n", "// ố\nfn a() {}\nfn b() {}\n", ""] {
            app.0.reload(new);
            ctx.frame(&mut target, &mut app);
            ctx.frame(&mut target, &mut app);
            assert!(app.0.rows.iter().all(|&(li, _, b)| b <= app.0.buf.lines[li].len()), "rows after reload");
        }
        // Nạp lại là một lần sửa: Cmd+Z lấy lại bản trước.
        app.0.buf.undo();
        assert_eq!(app.0.buf.text(), "// ố\nfn a() {}\nfn b() {}\n");
    }

    /// Vòng nhập liệu thật của CPUI (không cửa sổ): gõ chữ tiếng Việt, Enter, Backspace, hoàn tác.
    #[test]
    fn typing_through_cpui_input() {
        let mut target = Offscreen::new(600.0, 300.0, 1.0).unwrap();
        let mut ctx = Context::new(Theme::dark());
        let mut app = Host(CodeView::new("fn main() {}", std::path::Path::new("a.rs"), Base::None));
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
        // macOS: Cmd+⌫ xoá tới đầu dòng, Ctrl+K tới cuối dòng. Nơi khác: Ctrl+⌫ xoá một từ, Ctrl+K không xoá.
        app.0.buf.set_cursor(Pos::new(0, 7), false);
        ctx.input.command = true;
        ctx.input.keys = vec![Key::Backspace];
        ctx.frame(&mut target, &mut app);
        ctx.input.command = false;
        ctx.input.keys.clear();
        let mac = cfg!(target_os = "macos");
        assert_eq!(app.0.buf.lines[0], if mac { "() {xin chào}" } else { "fn () {xin chào}" });
        app.0.buf.set_cursor(Pos::new(0, 2), false);
        ctx.input.shortcuts = vec![Shortcut::parse("ctrl-k").unwrap()];
        ctx.frame(&mut target, &mut app);
        ctx.input.shortcuts.clear();
        assert_eq!(app.0.buf.lines[0], if mac { "()" } else { "fn () {xin chào}" });
    }

    /// File nén một dòng vài MB (chữ có dấu, không ngắt được nhiều): gập dòng một lượt, không treo; tô màu tắt.
    #[test]
    fn huge_single_line_wraps_fast() {
        let mut target = Offscreen::new(800.0, 400.0, 1.0).unwrap();
        let mut ctx = Context::new(Theme::dark());
        let line = "var a=\"xin chào thế giới\";".repeat(100_000);
        assert!(line.len() > 2_000_000);
        let start = Instant::now();
        let mut app = Host(CodeView::new(&line, std::path::Path::new("app.min.js"), Base::None));
        ctx.frame(&mut target, &mut app);
        ctx.frame(&mut target, &mut app);
        assert!(!app.0.highlighted(), "no highlighting for a huge line");
        assert!(app.0.rows.len() > 10_000, "wrapped into many rows: {}", app.0.rows.len());
        assert!(app.0.rows.windows(2).all(|w| w[0].2 == w[1].1), "rows are contiguous");
        // Bản cũ đo lại cả đoạn đầu hàng mỗi ký tự: với chữ có dấu thì treo cả phút.
        assert!(start.elapsed() < Duration::from_secs(20), "took {:?}", start.elapsed());
    }

    #[test]
    fn untracked_file_marks_every_line_added() {
        let m = compute_marks(&Base::Untracked, "a\nb\nc");
        assert_eq!(m.lines, vec![Some(LineMarkKind::Added); 3]);
        assert_eq!(m.runs, vec![(0, 3, LineMarkKind::Added)]);
        let m = compute_marks(&Base::Head("a\nb\nc\n".into()), "a\nx\nc\nd\n");
        assert_eq!(m.runs, vec![(1, 1, LineMarkKind::Modified), (3, 1, LineMarkKind::Added)]);
        assert!(compute_marks(&Base::None, "a").runs.is_empty());
    }
}
