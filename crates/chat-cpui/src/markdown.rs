//! Markdown cho câu trả lời của AI (bản GPUI dùng `TextView::markdown` của gpui-component): tiêu đề, đoạn,
//! danh sách lồng nhau (có ô việc `- [ ]`), khối code (tô màu cú pháp qua hook app đặt), trích dẫn, bảng,
//! đường kẻ `---`; trong dòng: **đậm**, *nghiêng*, ~~gạch~~, `code`, [link](url), URL trần.
//! CPUI không có sẵn markdown nên tự đổi sang các đoạn `rich_text` (bôi đen, copy được).

use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::ops::Range;
use std::rc::Rc;
use std::sync::OnceLock;

use cpui::{Color, IconName, Rect, Sizing, Ui};

/// Tô màu một khối code: (ngôn ngữ ghi sau ```, nội dung, theme tối) -> các đoạn (byte, màu) theo thứ tự,
/// không chồng nhau; `None` = không biết ngôn ngữ. App đặt bằng [`set_highlighter`] (tree-sitter nằm ở
/// crate app, crate này không phụ thuộc được).
pub type Highlighter = fn(&str, &str, bool) -> Option<Vec<(Range<usize>, Color)>>;

static HIGHLIGHTER: OnceLock<Highlighter> = OnceLock::new();

/// Đặt hàm tô màu khối code (gọi một lần lúc mở app).
pub fn set_highlighter(f: Highlighter) {
    let _ = HIGHLIGHTER.set(f);
}

type Spans = Option<Rc<Vec<(Range<usize>, Color)>>>;

thread_local! {
    /// Kết quả tô màu theo (ngôn ngữ, nội dung, theme): khối code vẽ lại mỗi khung, không phân tích lại.
    static HIGHLIGHTED: RefCell<HashMap<u64, Spans>> = RefCell::new(HashMap::new());
}

fn highlighted(lang: &str, body: &str, dark: bool) -> Spans {
    let f = *HIGHLIGHTER.get()?;
    if lang.is_empty() {
        return None;
    }
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (lang, body, dark).hash(&mut h);
    let key = h.finish();
    HIGHLIGHTED.with(|c| {
        let mut c = c.borrow_mut();
        if c.len() > 256 {
            c.clear();
        }
        c.entry(key).or_insert_with(|| f(lang, body, dark).map(Rc::new)).clone()
    })
}

#[derive(Debug, PartialEq)]
enum Mark {
    Bullet,
    Number(String),
    /// Ô việc `- [ ]` / `- [x]`.
    Task(bool),
}

#[derive(Debug, PartialEq)]
enum Block {
    Heading(u8, String),
    Para(String),
    /// Mục danh sách; `level` = cấp lồng (0 = ngoài cùng).
    Item { level: usize, mark: Mark, text: String },
    Quote(String),
    Code { lang: String, body: String },
    Table { head: Vec<String>, rows: Vec<Vec<String>> },
    Rule,
}

/// Số cột thụt lề (tab = 4).
fn indent_of(line: &str) -> usize {
    line.chars().take_while(|c| c.is_whitespace()).map(|c| if c == '\t' { 4 } else { 1 }).sum()
}

/// Bỏ tối đa `n` cột thụt lề ở đầu dòng (dòng code trong khối code của mục danh sách).
fn strip_indent(line: &str, n: usize) -> &str {
    let mut cols = 0;
    for (i, c) in line.char_indices() {
        if cols >= n || !c.is_whitespace() {
            return &line[i..];
        }
        cols += if c == '\t' { 4 } else { 1 };
    }
    ""
}

/// Rào mở khối code: "```" / "~~~" (3 dấu trở lên).
fn fence_of(trimmed: &str) -> Option<&str> {
    ["```", "~~~"].into_iter().find(|f| trimmed.starts_with(f)).map(|f| {
        let c = f.as_bytes()[0];
        let n = trimmed.bytes().take_while(|b| *b == c).count();
        &trimmed[..n]
    })
}

/// `---`, `***`, `___` (có thể cách nhau bằng dấu cách).
fn is_rule(trimmed: &str) -> bool {
    let s: Vec<char> = trimmed.chars().filter(|c| !c.is_whitespace()).collect();
    s.len() >= 3 && matches!(s[0], '-' | '*' | '_') && s.iter().all(|c| *c == s[0])
}

/// `## Tiêu đề ##` → (2, "Tiêu đề").
fn heading(trimmed: &str) -> Option<(u8, &str)> {
    let n = trimmed.bytes().take_while(|b| *b == b'#').count();
    let rest = &trimmed[n..];
    ((1..=6).contains(&n) && (rest.is_empty() || rest.starts_with(' '))).then(|| (n as u8, rest.trim().trim_end_matches('#').trim_end()))
}

/// Mục danh sách: `- a`, `* a`, `+ a`, `1. a`, `1) a`, ô việc `- [x] a`.
fn list_item(trimmed: &str) -> Option<(Mark, &str)> {
    if let Some(rest) = ["- ", "* ", "+ "].into_iter().find_map(|m| trimmed.strip_prefix(m)) {
        for (box_, done) in [("[ ] ", false), ("[x] ", true), ("[X] ", true)] {
            if let Some(text) = rest.strip_prefix(box_) {
                return Some((Mark::Task(done), text));
            }
        }
        return Some((Mark::Bullet, rest));
    }
    let digits = trimmed.bytes().take_while(u8::is_ascii_digit).count();
    let rest = &trimmed[digits..];
    let text = rest.strip_prefix(". ").or_else(|| rest.strip_prefix(") "))?;
    (1..=9).contains(&digits).then(|| (Mark::Number(trimmed[..digits].to_string()), text))
}

/// Ô của một dòng bảng `| a | b |` (dấu `|` trong `code` hoặc viết `\|` không tách ô).
fn cells(line: &str) -> Vec<String> {
    let line = line.trim();
    let line = line.strip_prefix('|').unwrap_or(line);
    let line = line.strip_suffix('|').filter(|l| !l.ends_with('\\')).unwrap_or(line);
    let mut out = Vec::new();
    let mut cur = String::new();
    let (mut code, mut chars) = (false, line.chars().peekable());
    while let Some(c) = chars.next() {
        match c {
            '\\' if chars.peek() == Some(&'|') => cur.push(chars.next().unwrap_or('|')),
            '`' => {
                code = !code;
                cur.push(c);
            }
            '|' if !code => out.push(std::mem::take(&mut cur).trim().to_string()),
            _ => cur.push(c),
        }
    }
    out.push(cur.trim().to_string());
    out
}

/// Dòng phân cách đầu bảng: `|---|:--:|`.
fn is_delimiter_row(line: &str) -> bool {
    let line = line.trim();
    line.contains('-')
        && line.contains(['|', '-'])
        && cells(line).iter().all(|c| {
            let c = c.trim_start_matches(':').trim_end_matches(':');
            !c.is_empty() && c.bytes().all(|b| b == b'-')
        })
}

fn blocks(src: &str) -> Vec<Block> {
    blocks_with(src, false)
}

/// `breaks`: mỗi lần xuống dòng là xuống dòng thật (tin người dùng gõ, như chat), không nối thành một đoạn.
fn blocks_with(src: &str, breaks: bool) -> Vec<Block> {
    let lines: Vec<&str> = src.lines().collect();
    let mut out = Vec::new();
    let mut para = String::new();
    // Dòng trước kết thúc bằng hai dấu cách / `\`: xuống dòng thật.
    let mut hard_break = false;
    let mut prev_blank = true;
    // Thụt lề các cấp danh sách đang mở (tính cấp lồng của mục mới).
    let mut indents: Vec<usize> = Vec::new();
    let flush = |para: &mut String, out: &mut Vec<Block>| {
        if !para.trim().is_empty() {
            out.push(Block::Para(std::mem::take(para)));
        }
        para.clear();
    };
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim();
        let indent = indent_of(line);
        i += 1;
        if let Some(fence) = fence_of(trimmed) {
            flush(&mut para, &mut out);
            let lang = trimmed[fence.len()..].split_whitespace().next().unwrap_or("").to_string();
            let mut body = Vec::new();
            while i < lines.len() && !lines[i].trim_start().starts_with(fence) {
                body.push(strip_indent(lines[i], indent));
                i += 1;
            }
            i += 1;
            out.push(Block::Code { lang, body: body.join("\n") });
            prev_blank = false;
            continue;
        }
        let blank = trimmed.is_empty();
        let was_blank = std::mem::replace(&mut prev_blank, blank);
        if blank {
            flush(&mut para, &mut out);
            continue;
        }
        if trimmed.contains('|') && lines.get(i).is_some_and(|l| is_delimiter_row(l) && cells(l).len() == cells(trimmed).len()) {
            flush(&mut para, &mut out);
            let head = cells(trimmed);
            i += 1;
            let mut rows = Vec::new();
            while i < lines.len() && lines[i].contains('|') && !lines[i].trim().is_empty() {
                let mut row = cells(lines[i]);
                row.resize(head.len(), String::new());
                rows.push(row);
                i += 1;
            }
            out.push(Block::Table { head, rows });
            indents.clear();
            continue;
        }
        if is_rule(trimmed) {
            flush(&mut para, &mut out);
            out.push(Block::Rule);
            indents.clear();
            continue;
        }
        if let Some((level, text)) = heading(trimmed) {
            flush(&mut para, &mut out);
            out.push(Block::Heading(level, text.to_string()));
            indents.clear();
            continue;
        }
        if let Some((mark, text)) = list_item(trimmed) {
            flush(&mut para, &mut out);
            while indents.last().is_some_and(|&n| n > indent) {
                indents.pop();
            }
            if indents.last().is_none_or(|&n| n < indent) {
                indents.push(indent);
            }
            out.push(Block::Item { level: indents.len() - 1, mark, text: text.trim().to_string() });
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix('>') {
            flush(&mut para, &mut out);
            let rest = rest.trim();
            match out.last_mut() {
                Some(Block::Quote(q)) if !was_blank => {
                    q.push(if rest.is_empty() { '\n' } else { ' ' });
                    q.push_str(rest);
                }
                _ => out.push(Block::Quote(rest.to_string())),
            }
            continue;
        }
        // Dòng tiếp của mục danh sách: viết liền ngay sau mục, hoặc thụt vào sau dòng trống (đoạn mới trong mục).
        if para.is_empty() {
            if let Some(Block::Item { text, .. }) = out.last_mut() {
                if !was_blank || indent > 0 {
                    text.push(if was_blank || breaks { '\n' } else { ' ' });
                    text.push_str(trimmed);
                    continue;
                }
            }
            if indent == 0 {
                indents.clear();
            }
        }
        if !para.is_empty() {
            para.push(if hard_break { '\n' } else { ' ' });
        }
        hard_break = breaks || line.ends_with("  ") || trimmed.ends_with('\\');
        para.push_str(trimmed.strip_suffix('\\').unwrap_or(trimmed));
    }
    flush(&mut para, &mut out);
    out
}

/// Kiểu chữ của một đoạn; kết hợp được (`**`code`**` là code đậm).
#[derive(Clone, Copy, PartialEq, Debug, Default)]
struct Style {
    bold: bool,
    italic: bool,
    code: bool,
    strike: bool,
}

/// Một đoạn chữ cùng kiểu; `link` = chỉ số trong danh sách link của dòng.
#[derive(Debug, PartialEq)]
struct Piece {
    style: Style,
    text: String,
    link: Option<usize>,
}

/// Tách một đoạn thành các đoạn cùng kiểu + danh sách đích của các link.
fn inlines(text: &str, base: Style) -> (Vec<Piece>, Vec<String>) {
    let (mut out, mut links) = (Vec::new(), Vec::new());
    parse_inline(text, base, None, &mut out, &mut links);
    (out, links)
}

/// `[nhãn](đích)` bắt đầu ở `s` (ngay sau `[`): (nhãn, đích, số byte đã đọc kể cả `[`).
fn link_at(s: &str) -> Option<(&str, &str, usize)> {
    let mut depth = 0;
    let close = s.char_indices().find(|&(_, c)| {
        match c {
            '[' => depth += 1,
            ']' if depth == 0 => return true,
            ']' => depth -= 1,
            _ => {}
        }
        false
    })?;
    let label = &s[..close.0];
    let rest = s[close.0 + 1..].strip_prefix('(')?;
    let mut depth = 0;
    let end = rest.char_indices().find(|&(_, c)| {
        match c {
            '(' => depth += 1,
            ')' if depth == 0 => return true,
            ')' => depth -= 1,
            _ => {}
        }
        false
    })?;
    // `[x](url "tiêu đề")`: bỏ phần tiêu đề.
    let target = rest[..end.0].trim();
    let target = target.split_once(" \"").map_or(target, |(t, _)| t).trim_matches(['<', '>']);
    Some((label, target, 1 + close.0 + 2 + end.0 + 1))
}

/// URL trần (`https://…`) ở đầu `s`: độ dài, bỏ dấu câu ở cuối.
fn bare_url(s: &str) -> Option<usize> {
    if !(s.starts_with("https://") || s.starts_with("http://")) {
        return None;
    }
    let mut end = s.find(|c: char| c.is_whitespace() || c == '<' || c == '`').unwrap_or(s.len());
    loop {
        let url = &s[..end];
        match url.chars().last() {
            Some('.' | ',' | ';' | ':' | '!' | '?' | '\'' | '"' | '*' | '_') => end -= 1,
            Some(')') if url.matches(')').count() > url.matches('(').count() => end -= 1,
            _ => break,
        }
    }
    (end > "https://".len()).then_some(end)
}

fn parse_inline(text: &str, base: Style, link: Option<usize>, out: &mut Vec<Piece>, links: &mut Vec<String>) {
    let mut cur = String::new();
    let mut style = base;
    let push = |out: &mut Vec<Piece>, cur: &mut String, style: Style| {
        if !cur.is_empty() {
            out.push(Piece { style, text: std::mem::take(cur), link });
        }
    };
    let mut at = 0;
    let mut prev: Option<char> = None;
    while at < text.len() {
        let rest = &text[at..];
        let c = rest.chars().next().unwrap_or(' ');
        let next = rest[c.len_utf8()..].chars().next();
        let word = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
        let mut step = c.len_utf8();
        if style.code {
            if c == '`' {
                push(out, &mut cur, style);
                style.code = false;
            } else {
                cur.push(c);
            }
        } else if c == '\\' && next.is_some_and(|n| n.is_ascii_punctuation()) {
            cur.push(next.unwrap_or('\\'));
            step += 1;
        } else if c == '`' && rest[1..].contains('`') {
            push(out, &mut cur, style);
            style.code = true;
        } else if (rest.starts_with("**") || rest.starts_with("__") && !word(prev)) && (style.bold || rest[2..].contains(&rest[..2])) {
            push(out, &mut cur, style);
            style.bold = !style.bold;
            step = 2;
        } else if rest.starts_with("~~") && (style.strike || rest[2..].contains("~~")) {
            push(out, &mut cur, style);
            style.strike = !style.strike;
            step = 2;
        } else if c == '*' && !rest.starts_with("**") && (style.italic || next.is_some_and(|n| !n.is_whitespace()) && rest[1..].contains('*')) {
            // `*nghiêng*`: mở khi ký tự sau không phải khoảng trắng (tránh "a * b").
            push(out, &mut cur, style);
            style.italic = !style.italic;
        } else if c == '_' && !rest.starts_with("__") && (if style.italic { !word(next) } else { !word(prev) && next.is_some_and(|n| !n.is_whitespace()) && rest[1..].contains('_') }) {
            // `_nghiêng_` chỉ ở ranh giới từ (tên kiểu `snake_case` giữ nguyên).
            push(out, &mut cur, style);
            style.italic = !style.italic;
        } else if let Some((label, target, len)) = (link.is_none())
            .then(|| rest.strip_prefix("![").or_else(|| rest.strip_prefix('[')))
            .flatten()
            .and_then(link_at)
        {
            push(out, &mut cur, style);
            links.push(target.to_string());
            let label = if label.trim().is_empty() { target } else { label };
            parse_inline(label, style, Some(links.len() - 1), out, links);
            step = len + usize::from(rest.starts_with('!'));
        } else if let Some(len) = (link.is_none() && !word(prev)).then(|| bare_url(rest)).flatten() {
            push(out, &mut cur, style);
            links.push(rest[..len].to_string());
            out.push(Piece { style, text: rest[..len].to_string(), link: Some(links.len() - 1) });
            step = len;
        } else if let Some(url) = (link.is_none() && c == '<').then(|| rest[1..].split_once('>')).flatten().map(|(u, _)| u).filter(|u| bare_url(u) == Some(u.len())) {
            push(out, &mut cur, style);
            links.push(url.to_string());
            out.push(Piece { style, text: url.to_string(), link: Some(links.len() - 1) });
            step = url.len() + 2;
        } else {
            cur.push(c);
        }
        prev = text[..at + step].chars().next_back();
        at += step;
    }
    push(out, &mut cur, style);
}

/// Cách vẽ một đoạn trong dòng.
#[derive(Clone, Copy, Default)]
struct Look {
    size: Option<f32>,
    bold: bool,
    muted: bool,
}

/// Vẽ một đoạn; trả về đích của link vừa bấm.
fn inline(ui: &mut Ui<'_>, text: &str, look: Look) -> Option<String> {
    let (pieces, links) = inlines(text, Style { bold: look.bold, ..Style::default() });
    let rich = ui.rich_text::<usize>(|t| {
        for p in &pieces {
            let run = match p.link {
                Some(k) if p.style.code => t.link(&p.text, k).mono(),
                Some(k) => t.link(&p.text, k),
                None if p.style.code => t.code(&p.text),
                None => t.text(&p.text),
            };
            let run = if p.style.bold { run.font_bold() } else { run };
            let run = if p.style.italic { run.italic() } else { run };
            if p.style.strike {
                run.line_through();
            }
        }
    });
    let mut rich = rich.selectable().w_fill();
    if let Some(size) = look.size {
        rich = rich.text_size(size);
    }
    if look.muted {
        rich = rich.muted();
    }
    rich.clicked_key().and_then(|k| links.get(k).cloned())
}

/// Ô việc của danh sách `- [ ]` / `- [x]` (vẽ, không bấm được: chỉ là chữ của AI).
fn task_box(ui: &mut Ui<'_>, done: bool) {
    let t = ui.theme();
    let (border, accent, fg) = (t.border_strong, t.accent, t.accent_foreground);
    ui.column().pt(3).children(|ui| {
        ui.canvas(14, 14).paint(|p| {
            let r = Rect::new(0.0, 0.0, 14.0, 14.0);
            if done {
                p.rounded(r, 3.0, accent);
                p.icon(IconName::Check, Rect::new(2.0, 2.0, 10.0, 10.0), fg);
            } else {
                p.rounded(r, 3.0, border);
                p.rounded(Rect::new(1.0, 1.0, 12.0, 12.0), 2.0, t.background);
            }
        });
    });
}

/// Bảng: cột chia theo độ dài chữ (cột ngắn không bị bóp quá hẹp), ô dài tự xuống dòng; viền lưới, hàng đầu nền
/// nhạt chữ đậm.
fn table(ui: &mut Ui<'_>, head: &[String], rows: &[Vec<String>]) -> Option<String> {
    let border = ui.theme().border;
    let weights: Vec<f32> = (0..head.len())
        .map(|k| {
            // Theo ô dài nhất (tối đa 32 ký tự), nhưng đủ chỗ cho từ dài nhất để không bị cắt giữa từ; + lề trong ô.
            let cells = || std::iter::once(head).chain(rows.iter().map(Vec::as_slice)).filter_map(move |r| r.get(k));
            let longest = cells().map(|c| c.chars().count()).max().unwrap_or(0).min(32);
            let word = cells().flat_map(|c| c.split_whitespace()).map(|w| w.chars().count() + 2).max().unwrap_or(0);
            (longest.max(word).clamp(6, 40) + 3) as f32
        })
        .collect();
    let total: f32 = weights.iter().sum::<f32>().max(1.0);
    let mut clicked = None;
    ui.column().w_fill().rounded_md().border(1, border).children(|ui| {
        for (r, row) in std::iter::once(head).chain(rows.iter().map(Vec::as_slice)).enumerate() {
            if r > 0 {
                ui.column().w_fill().h(1).bg(border).children(|_| {});
            }
            let line = ui.row().w_fill();
            let line = if r == 0 { line.bg_muted() } else { line };
            line.children(|ui| {
                for (k, cell) in row.iter().enumerate() {
                    ui.row().w(Sizing::Percent(weights[k] / total)).self_stretch().children(|ui| {
                        if k > 0 {
                            ui.column().w(1).self_stretch().bg(border).children(|_| {});
                        }
                        ui.column().w_fill().px(8).py(5).children(|ui| {
                            let c = inline(ui, cell, Look { bold: r == 0, ..Look::default() });
                            clicked = clicked.take().or(c);
                        });
                    });
                }
            });
        }
    });
    clicked
}

fn code_block(ui: &mut Ui<'_>, lang: &str, body: &str) {
    let spans = highlighted(lang, body, ui.theme().is_dark());
    ui.column().w_fill().p(10).bg_muted().rounded_md().children(|ui| match spans {
        Some(spans) => {
            ui.rich_text::<()>(|t| {
                let mut at = 0;
                for (r, color) in spans.iter() {
                    if r.start < at || r.end > body.len() || !body.is_char_boundary(r.start) || !body.is_char_boundary(r.end) {
                        continue;
                    }
                    if r.start > at {
                        t.text(&body[at..r.start]).mono();
                    }
                    t.text(&body[r.clone()]).mono().text_color(*color);
                    at = r.end;
                }
                if at < body.len() {
                    t.text(&body[at..]).mono();
                }
            })
            .text_sm()
            .selectable()
            .w_fill();
        }
        None => {
            ui.text(body).mono().text_sm().selectable();
        }
    });
}

fn list_item_row(ui: &mut Ui<'_>, level: usize, mark: &Mark, text: &str) -> Option<String> {
    let mut clicked = None;
    ui.row().w_fill().pl(level as f32 * 18.0).gap(6).items_start().children(|ui| {
        match mark {
            Mark::Bullet => {
                ui.text(["•", "◦", "▪"][level.min(2)]).muted();
            }
            Mark::Number(n) => {
                ui.text(format_args!("{n}.")).muted();
            }
            Mark::Task(done) => task_box(ui, *done),
        }
        let look = Look { muted: *mark == Mark::Task(true), ..Look::default() };
        clicked = inline(ui, text, look);
    });
    clicked
}

/// Vẽ `src` thành các khối, chữ bôi đen & copy được. Trả về đích của link vừa bấm (URL hoặc đường dẫn file).
pub fn show(ui: &mut Ui<'_>, src: &str) -> Option<String> {
    show_blocks(ui, &blocks(src))
}

/// Như [`show`] nhưng giữ mọi lần xuống dòng (tin người dùng: Shift+Enter xuống dòng thì hiện đúng thế).
pub fn show_with_breaks(ui: &mut Ui<'_>, src: &str) -> Option<String> {
    show_blocks(ui, &blocks_with(src, true))
}

fn show_blocks(ui: &mut Ui<'_>, blocks: &[Block]) -> Option<String> {
    let mut clicked = None;
    ui.column().w_fill().gap(8).children(|ui| {
        let mut i = 0;
        while i < blocks.len() {
            let c = match &blocks[i] {
                Block::Heading(level, text) => {
                    let size = match level {
                        1 => 18.0,
                        2 => 16.0,
                        _ => 15.0,
                    };
                    inline(ui, text, Look { size: Some(size), bold: true, ..Look::default() })
                }
                Block::Para(text) => inline(ui, text, Look::default()),
                Block::Item { .. } => {
                    // Các mục liền nhau sát nhau hơn khoảng cách giữa các khối.
                    let end = blocks[i..].iter().position(|b| !matches!(b, Block::Item { .. })).map_or(blocks.len(), |n| i + n);
                    let mut c = None;
                    ui.column().w_fill().gap(4).children(|ui| {
                        for b in &blocks[i..end] {
                            if let Block::Item { level, mark, text } = b {
                                c = list_item_row(ui, *level, mark, text).or(c.take());
                            }
                        }
                    });
                    i = end - 1;
                    c
                }
                Block::Quote(text) => {
                    let mut c = None;
                    ui.row().w_fill().gap(8).children(|ui| {
                        ui.column().w(3).self_stretch().bg_muted().rounded_full().children(|_| {});
                        c = inline(ui, text, Look { muted: true, ..Look::default() });
                    });
                    c
                }
                Block::Code { lang, body } => {
                    code_block(ui, lang, body);
                    None
                }
                Block::Table { head, rows } => table(ui, head, rows),
                Block::Rule => {
                    let border = ui.theme().border;
                    ui.column().w_fill().py(4).children(|ui| {
                        ui.column().w_fill().h(1).bg(border).children(|_| {});
                    });
                    None
                }
            };
            clicked = clicked.take().or(c);
            i += 1;
        }
    });
    clicked
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pieces(s: &str) -> Vec<(Style, String, Option<usize>)> {
        inlines(s, Style::default()).0.into_iter().map(|p| (p.style, p.text, p.link)).collect()
    }

    /// Tin người dùng: mỗi lần xuống dòng giữ nguyên; markdown chuẩn (trả lời của AI) vẫn nối thành một đoạn.
    #[test]
    fn user_line_breaks_are_kept() {
        let src = "dòng một\ndòng hai\n- mục\n  tiếp mục\n\nđoạn mới";
        let b = blocks_with(src, true);
        assert_eq!(b[0], Block::Para("dòng một\ndòng hai".into()));
        assert!(matches!(&b[1], Block::Item { text, .. } if text == "mục\ntiếp mục"), "{:?}", b[1]);
        assert_eq!(b[2], Block::Para("đoạn mới".into()));
        assert_eq!(blocks("dòng một\ndòng hai")[0], Block::Para("dòng một dòng hai".into()));
    }

    #[test]
    fn inline_spans() {
        let p = Style::default();
        let b = Style { bold: true, ..p };
        let c = Style { code: true, ..p };
        let bc = Style { bold: true, code: true, ..p };
        let i = Style { italic: true, ..p };
        let s = pieces("a **b** `c*d` *e* 2 * 3 **`x`**");
        let got: Vec<_> = s.iter().map(|(st, t, _)| (*st, t.as_str())).collect();
        assert_eq!(got, vec![(p, "a "), (b, "b"), (p, " "), (c, "c*d"), (p, " "), (i, "e"), (p, " 2 * 3 "), (bc, "x")]);
    }

    #[test]
    fn inline_links_strike_and_names() {
        let (ps, links) = inlines("see [the **docs**](https://x.dev/a_(b)) or https://y.org/p. ~~old~~ snake_case **open", Style::default());
        assert_eq!(links, vec!["https://x.dev/a_(b)".to_string(), "https://y.org/p".to_string()]);
        let got: Vec<_> = ps.iter().map(|p| (p.text.as_str(), p.link, p.style.bold, p.style.strike)).collect();
        assert_eq!(
            got,
            vec![
                ("see ", None, false, false),
                ("the ", Some(0), false, false),
                ("docs", Some(0), true, false),
                (" or ", None, false, false),
                ("https://y.org/p", Some(1), false, false),
                (". ", None, false, false),
                ("old", None, false, true),
                // Tên có `_` giữ nguyên; `**` không có cặp đóng thì là chữ thường.
                (" snake_case **open", None, false, false),
            ]
        );
        let (_, links) = inlines("[src/lib.rs](src/lib.rs#L10) <https://a.b/c> ![logo](img.png)", Style::default());
        assert_eq!(links, vec!["src/lib.rs#L10", "https://a.b/c", "img.png"]);
    }

    #[test]
    fn block_kinds() {
        let b = blocks("# T\n\nxin\nchào\n\n- a\n1. b\n```rs\nfn x() {}\n```\n> q\n\n---\n- [ ] todo\n- [x] done");
        assert_eq!(b[0], Block::Heading(1, "T".into()));
        assert_eq!(b[1], Block::Para("xin chào".into()));
        assert_eq!(b[2], Block::Item { level: 0, mark: Mark::Bullet, text: "a".into() });
        assert_eq!(b[3], Block::Item { level: 0, mark: Mark::Number("1".into()), text: "b".into() });
        assert_eq!(b[4], Block::Code { lang: "rs".into(), body: "fn x() {}".into() });
        assert_eq!(b[5], Block::Quote("q".into()));
        assert_eq!(b[6], Block::Rule);
        assert_eq!(b[7], Block::Item { level: 0, mark: Mark::Task(false), text: "todo".into() });
        assert_eq!(b[8], Block::Item { level: 0, mark: Mark::Task(true), text: "done".into() });
    }

    #[test]
    fn nested_lists_keep_their_level() {
        let b = blocks("1. one\n   - sub\n     - subsub\n       more\n   - sub2\n2. two\n\nafter");
        let levels: Vec<_> = b.iter().map(|x| match x {
            Block::Item { level, text, .. } => (Some(*level), text.as_str()),
            Block::Para(t) => (None, t.as_str()),
            _ => (None, ""),
        }).collect();
        assert_eq!(levels, vec![(Some(0), "one"), (Some(1), "sub"), (Some(2), "subsub more"), (Some(1), "sub2"), (Some(0), "two"), (None, "after")]);
    }

    #[test]
    fn tables() {
        let b = blocks("| File | Change |\n|:--|---:|\n| `a\\|b` | added **x** |\n| c |\n\ntext");
        assert_eq!(
            b[0],
            Block::Table { head: vec!["File".into(), "Change".into()], rows: vec![vec!["`a|b`".into(), "added **x**".into()], vec!["c".into(), String::new()]] }
        );
        assert_eq!(b[1], Block::Para("text".into()));
        // Không có dòng phân cách: không phải bảng.
        assert!(matches!(&blocks("a | b\nc | d")[0], Block::Para(_)));
    }

    #[test]
    fn hard_breaks_and_fenced_code_in_lists() {
        assert_eq!(blocks("a  \nb\\\nc d")[0], Block::Para("a\nb\nc d".into()));
        let b = blocks("- step\n  ```sh\n  cargo test\n  ```");
        assert_eq!(b[1], Block::Code { lang: "sh".into(), body: "cargo test".into() });
    }
}
