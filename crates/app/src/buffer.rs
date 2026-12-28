//! Nội dung một file đang soạn: các dòng, con trỏ, vùng chọn, hoàn tác. Không dính giao diện (có unit test).
//! Vị trí tính bằng (dòng, byte trong dòng), luôn nằm ở ranh giới ký tự.

use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Eq, Debug, PartialOrd, Ord, Default)]
pub struct Pos {
    pub line: usize,
    pub col: usize,
}

impl Pos {
    pub fn new(line: usize, col: usize) -> Self {
        Self { line, col }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Type,
    Delete,
    Other,
}

struct Snap {
    lines: Vec<String>,
    cur: Pos,
    anchor: Option<Pos>,
}

/// Gộp các lần gõ liền nhau trong khoảng này thành một bước hoàn tác.
const MERGE: Duration = Duration::from_millis(800);
const UNDO_KEEP: usize = 300;
pub const INDENT: &str = "    ";

pub struct Buffer {
    pub lines: Vec<String>,
    pub cur: Pos,
    /// Đầu kia của vùng chọn (`None` = không chọn).
    pub anchor: Option<Pos>,
    /// Cột (số ký tự) muốn giữ khi đi lên / xuống.
    want: Option<usize>,
    undo: Vec<Snap>,
    redo: Vec<Snap>,
    last: Option<(Instant, Kind)>,
    /// Tăng mỗi lần nội dung đổi (để biết cần tô màu / lưu lại).
    pub version: u64,
    /// File gốc xuống dòng kiểu Windows (CRLF): lưu lại đúng kiểu đó.
    pub crlf: bool,
}

pub(crate) fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

impl Buffer {
    pub fn from_text(text: &str) -> Self {
        let crlf = text.contains("\r\n");
        let text = text.replace("\r\n", "\n");
        Self {
            crlf,
            lines: text.split('\n').map(str::to_string).collect(),
            cur: Pos::default(),
            anchor: None,
            want: None,
            undo: Vec::new(),
            redo: Vec::new(),
            last: None,
            version: 0,
        }
    }

    pub fn text(&self) -> String {
        self.lines.join("\n")
    }

    /// Nội dung để ghi ra đĩa: giữ kiểu xuống dòng của file gốc.
    pub fn text_for_disk(&self) -> String {
        if self.crlf { self.lines.join("\r\n") } else { self.text() }
    }

    /// Độ dài nội dung (byte, xuống dòng `\n`).
    pub fn text_len(&self) -> usize {
        self.lines.iter().map(String::len).sum::<usize>() + self.lines.len() - 1
    }

    /// Nội dung có đúng bằng `s` (xuống dòng `\n`) không, so từng dòng chứ không ghép cả file.
    pub fn same_text(&self, s: &str) -> bool {
        if self.text_len() != s.len() {
            return false;
        }
        let mut rest = s;
        for (i, l) in self.lines.iter().enumerate() {
            if i > 0 {
                let Some(r) = rest.strip_prefix('\n') else { return false };
                rest = r;
            }
            let Some(r) = rest.strip_prefix(l.as_str()) else { return false };
            rest = r;
        }
        rest.is_empty()
    }

    // ---- Vùng chọn ----

    /// Vùng chọn (đầu, cuối), bỏ qua vùng rỗng.
    pub fn selection(&self) -> Option<(Pos, Pos)> {
        let a = self.anchor?;
        (a != self.cur).then(|| if a < self.cur { (a, self.cur) } else { (self.cur, a) })
    }

    pub fn text_in(&self, a: Pos, b: Pos) -> String {
        if a.line == b.line {
            return self.lines[a.line][a.col..b.col].to_string();
        }
        let mut s = self.lines[a.line][a.col..].to_string();
        for l in &self.lines[a.line + 1..b.line] {
            s.push('\n');
            s.push_str(l);
        }
        s.push('\n');
        s.push_str(&self.lines[b.line][..b.col]);
        s
    }

    pub fn selected_text(&self) -> Option<String> {
        self.selection().map(|(a, b)| self.text_in(a, b))
    }

    pub fn select_all(&mut self) {
        self.anchor = Some(Pos::default());
        let last = self.lines.len() - 1;
        self.cur = Pos::new(last, self.lines[last].len());
    }

    pub fn select_word_at(&mut self, p: Pos) {
        let line = &self.lines[p.line];
        let mut a = p.col;
        let mut b = p.col;
        while let Some(c) = line[..a].chars().next_back().filter(|c| is_word(*c)) {
            a -= c.len_utf8();
        }
        while let Some(c) = line[b..].chars().next().filter(|c| is_word(*c)) {
            b += c.len_utf8();
        }
        self.anchor = Some(Pos::new(p.line, a));
        self.cur = Pos::new(p.line, b);
    }

    pub fn select_line(&mut self, line: usize) {
        self.anchor = Some(Pos::new(line, 0));
        self.cur = if line + 1 < self.lines.len() { Pos::new(line + 1, 0) } else { Pos::new(line, self.lines[line].len()) };
    }

    /// Đặt con trỏ; `select` giữ đầu vùng chọn.
    pub fn set_cursor(&mut self, p: Pos, select: bool) {
        if select {
            self.anchor.get_or_insert(self.cur);
        } else {
            self.anchor = None;
        }
        self.cur = self.clamp(p);
        self.want = None;
    }

    pub fn clamp(&self, p: Pos) -> Pos {
        let line = p.line.min(self.lines.len() - 1);
        let l = &self.lines[line];
        let mut col = p.col.min(l.len());
        while !l.is_char_boundary(col) {
            col -= 1;
        }
        Pos::new(line, col)
    }

    // ---- Hoàn tác ----

    fn checkpoint(&mut self, kind: Kind) {
        let now = Instant::now();
        let merge = matches!(self.last, Some((t, k)) if k == kind && kind != Kind::Other && now - t < MERGE);
        if !merge {
            self.undo.push(Snap { lines: self.lines.clone(), cur: self.cur, anchor: self.anchor });
            if self.undo.len() > UNDO_KEEP {
                self.undo.remove(0);
            }
        }
        self.last = Some((now, kind));
        self.redo.clear();
        self.version += 1;
    }

    pub fn undo(&mut self) -> bool {
        let Some(s) = self.undo.pop() else { return false };
        let now = Snap { lines: std::mem::replace(&mut self.lines, s.lines), cur: self.cur, anchor: self.anchor };
        self.redo.push(now);
        self.cur = s.cur;
        self.anchor = s.anchor;
        self.last = None;
        self.version += 1;
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(s) = self.redo.pop() else { return false };
        let now = Snap { lines: std::mem::replace(&mut self.lines, s.lines), cur: self.cur, anchor: self.anchor };
        self.undo.push(now);
        self.cur = s.cur;
        self.anchor = s.anchor;
        self.last = None;
        self.version += 1;
        true
    }

    // ---- Sửa ----

    fn remove(&mut self, a: Pos, b: Pos) {
        if a.line == b.line {
            self.lines[a.line].replace_range(a.col..b.col, "");
        } else {
            let tail = self.lines[b.line][b.col..].to_string();
            self.lines[a.line].truncate(a.col);
            self.lines[a.line].push_str(&tail);
            self.lines.drain(a.line + 1..=b.line);
        }
        self.cur = a;
        self.anchor = None;
    }

    /// Xoá vùng chọn (nếu có).
    fn take_selection(&mut self) -> bool {
        match self.selection() {
            Some((a, b)) => {
                self.remove(a, b);
                true
            }
            None => {
                self.anchor = None;
                false
            }
        }
    }

    fn insert_raw(&mut self, text: &str) {
        let p = self.cur;
        let tail = self.lines[p.line].split_off(p.col);
        let mut parts = text.split('\n');
        let first = parts.next().unwrap_or("");
        self.lines[p.line].push_str(first);
        let mut line = p.line;
        for part in parts {
            line += 1;
            self.lines.insert(line, part.to_string());
        }
        let col = self.lines[line].len();
        self.lines[line].push_str(&tail);
        self.cur = Pos::new(line, col);
        self.anchor = None;
        self.want = None;
    }

    /// Gõ / dán chữ, thay vùng chọn.
    pub fn insert(&mut self, text: &str) {
        let text = text.replace("\r\n", "\n");
        let kind = if text.len() <= 4 && !text.contains('\n') && !text.contains(' ') { Kind::Type } else { Kind::Other };
        self.checkpoint(kind);
        self.take_selection();
        self.insert_raw(&text);
    }

    /// Enter: xuống dòng, giữ thụt lề của dòng hiện tại (thêm một mức sau `{ ( [ :`).
    pub fn newline(&mut self) {
        self.checkpoint(Kind::Other);
        self.take_selection();
        let line = &self.lines[self.cur.line];
        let indent: String = line.chars().take_while(|c| *c == ' ' || *c == '\t').collect();
        let before = line[..self.cur.col].trim_end();
        let extra = if before.ends_with(['{', '(', '[', ':']) { INDENT } else { "" };
        let after = &line[self.cur.col..];
        let closes = extra == INDENT && after.trim_start().starts_with(['}', ')', ']']);
        self.insert_raw(&format!("\n{indent}{extra}"));
        if closes {
            // `{|}` + Enter: đưa ngoặc đóng xuống dòng riêng.
            let keep = self.cur;
            self.insert_raw(&format!("\n{indent}"));
            self.cur = keep;
        }
    }

    pub fn backspace(&mut self, word: bool) {
        self.checkpoint(Kind::Delete);
        if self.take_selection() {
            return;
        }
        let p = self.cur;
        let a = if word { self.word_left(p) } else { self.left_of(p) };
        // Xoá thụt lề theo mức (4 dấu cách) khi trước con trỏ toàn khoảng trắng.
        let a = if !word && p.col > 0 && self.lines[p.line][..p.col].chars().all(|c| c == ' ') {
            Pos::new(p.line, (p.col - 1) / INDENT.len() * INDENT.len())
        } else {
            a
        };
        if a != p {
            self.remove(a, p);
        }
    }

    pub fn delete_forward(&mut self, word: bool) {
        self.checkpoint(Kind::Delete);
        if self.take_selection() {
            return;
        }
        let p = self.cur;
        let b = if word { self.word_right(p) } else { self.right_of(p) };
        if b != p {
            self.remove(p, b);
        }
    }

    /// Xoá từ con trỏ tới `p` cùng dòng (Cmd+⌫ về đầu dòng, Cmd+Delete / Ctrl+K tới cuối dòng); con trỏ đã ở
    /// đúng chỗ đó thì xoá dấu xuống dòng (nối dòng). Có vùng chọn thì xoá vùng chọn.
    pub fn delete_to(&mut self, p: Pos, forward: bool) {
        self.checkpoint(Kind::Delete);
        if self.take_selection() {
            return;
        }
        let cur = self.cur;
        let (a, b) = if p != cur {
            (p.min(cur), p.max(cur))
        } else if forward {
            (cur, self.right_of(cur))
        } else {
            (self.left_of(cur), cur)
        };
        if a != b {
            self.remove(a, b);
        }
    }

    /// Đầu / cuối dòng của con trỏ.
    pub fn line_start(&self) -> Pos {
        Pos::new(self.cur.line, 0)
    }

    pub fn line_end(&self) -> Pos {
        Pos::new(self.cur.line, self.lines[self.cur.line].len())
    }

    /// Tab: có chọn nhiều dòng thì thụt cả khối, không thì chèn 4 dấu cách.
    pub fn indent(&mut self, out: bool) {
        let (a, b) = self.selection().unwrap_or((self.cur, self.cur));
        if !out && a.line == b.line {
            self.insert(INDENT);
            return;
        }
        self.checkpoint(Kind::Other);
        let last = if b.col == 0 && b.line > a.line { b.line - 1 } else { b.line };
        for l in a.line..=last {
            let line = &mut self.lines[l];
            if out {
                let n = line.chars().take(INDENT.len()).take_while(|c| *c == ' ').count();
                let n = if n == 0 && line.starts_with('\t') { 1 } else { n };
                line.replace_range(..n, "");
                if l == self.cur.line {
                    self.cur.col = self.cur.col.saturating_sub(n);
                }
                if let Some(an) = self.anchor.as_mut().filter(|an| an.line == l) {
                    an.col = an.col.saturating_sub(n);
                }
            } else if !line.is_empty() {
                line.insert_str(0, INDENT);
                if l == self.cur.line {
                    self.cur.col += INDENT.len();
                }
                if let Some(an) = self.anchor.as_mut().filter(|an| an.line == l) {
                    an.col += INDENT.len();
                }
            }
        }
    }

    /// Thay cả nội dung (bật/tắt chú thích, nhân đôi dòng…), giữ được hoàn tác; con trỏ về `line`.
    pub fn replace_all(&mut self, text: &str, line: usize, keep_selection: bool) {
        self.checkpoint(Kind::Other);
        let (anchor, cur) = (self.anchor, self.cur);
        self.lines = text.split('\n').map(str::to_string).collect();
        if keep_selection {
            self.anchor = anchor.map(|p| self.clamp(p));
            self.cur = self.clamp(cur);
        } else {
            self.anchor = None;
            self.cur = self.clamp(Pos::new(line, cur.col));
        }
    }

    /// Thay vùng chọn bằng `text` (thay thế khi tìm).
    pub fn replace_selection(&mut self, text: &str) {
        self.checkpoint(Kind::Other);
        self.take_selection();
        self.insert_raw(text);
    }

    // ---- Di chuyển ----

    fn left_of(&self, p: Pos) -> Pos {
        if p.col > 0 {
            let c = self.lines[p.line][..p.col].chars().next_back().map_or(1, char::len_utf8);
            Pos::new(p.line, p.col - c)
        } else if p.line > 0 {
            Pos::new(p.line - 1, self.lines[p.line - 1].len())
        } else {
            p
        }
    }

    fn right_of(&self, p: Pos) -> Pos {
        let l = &self.lines[p.line];
        if p.col < l.len() {
            Pos::new(p.line, p.col + l[p.col..].chars().next().map_or(1, char::len_utf8))
        } else if p.line + 1 < self.lines.len() {
            Pos::new(p.line + 1, 0)
        } else {
            p
        }
    }

    fn word_left(&self, p: Pos) -> Pos {
        if p.col == 0 {
            return self.left_of(p);
        }
        let l = &self.lines[p.line];
        let mut col = p.col;
        let mut it = l[..col].chars().rev().peekable();
        while let Some(c) = it.peek().copied().filter(|c| c.is_whitespace()) {
            col -= c.len_utf8();
            it.next();
        }
        let word = it.peek().is_some_and(|c| is_word(*c));
        while let Some(c) = it.peek().copied().filter(|c| !c.is_whitespace() && is_word(*c) == word) {
            col -= c.len_utf8();
            it.next();
        }
        Pos::new(p.line, col)
    }

    fn word_right(&self, p: Pos) -> Pos {
        let l = &self.lines[p.line];
        if p.col >= l.len() {
            return self.right_of(p);
        }
        let mut col = p.col;
        let mut it = l[col..].chars().peekable();
        while let Some(c) = it.peek().copied().filter(|c| c.is_whitespace()) {
            col += c.len_utf8();
            it.next();
        }
        let word = it.peek().is_some_and(|c| is_word(*c));
        while let Some(c) = it.peek().copied().filter(|c| !c.is_whitespace() && is_word(*c) == word) {
            col += c.len_utf8();
            it.next();
        }
        Pos::new(p.line, col)
    }

    fn move_to(&mut self, p: Pos, select: bool, keep_want: bool) {
        if select {
            self.anchor.get_or_insert(self.cur);
        } else {
            self.anchor = None;
        }
        self.cur = p;
        if !keep_want {
            self.want = None;
        }
        self.last = None;
    }

    pub fn left(&mut self, select: bool, word: bool) {
        if !select {
            if let Some((a, _)) = self.selection() {
                return self.move_to(a, false, false);
            }
        }
        let p = if word { self.word_left(self.cur) } else { self.left_of(self.cur) };
        self.move_to(p, select, false);
    }

    pub fn right(&mut self, select: bool, word: bool) {
        if !select {
            if let Some((_, b)) = self.selection() {
                return self.move_to(b, false, false);
            }
        }
        let p = if word { self.word_right(self.cur) } else { self.right_of(self.cur) };
        self.move_to(p, select, false);
    }

    /// Lên / xuống `n` dòng, giữ cột (theo số ký tự). Trình soạn đi theo hàng hiển thị (`CodeView::vmove`).
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn vertical(&mut self, n: isize, select: bool) {
        let want = *self.want.get_or_insert_with(|| self.lines[self.cur.line][..self.cur.col].chars().count());
        let line = (self.cur.line as isize + n).clamp(0, self.lines.len() as isize - 1) as usize;
        let p = if line == self.cur.line {
            if n < 0 { Pos::new(line, 0) } else { Pos::new(line, self.lines[line].len()) }
        } else {
            let l = &self.lines[line];
            let col = l.char_indices().nth(want).map_or(l.len(), |(i, _)| i);
            Pos::new(line, col)
        };
        self.move_to(p, select, true);
    }

    /// Home: lần đầu về ký tự đầu không phải khoảng trắng, lần nữa về cột 0.
    pub fn home(&mut self, select: bool) {
        let l = &self.lines[self.cur.line];
        let first = l.len() - l.trim_start().len();
        let col = if self.cur.col == first { 0 } else { first };
        self.move_to(Pos::new(self.cur.line, col), select, false);
    }

    pub fn end(&mut self, select: bool) {
        let p = Pos::new(self.cur.line, self.lines[self.cur.line].len());
        self.move_to(p, select, false);
    }

    pub fn doc_start(&mut self, select: bool) {
        self.move_to(Pos::default(), select, false);
    }

    pub fn doc_end(&mut self, select: bool) {
        let last = self.lines.len() - 1;
        self.move_to(Pos::new(last, self.lines[last].len()), select, false);
    }

    // ---- Tìm ----

    /// Chỗ khớp kế tiếp (hoặc trước đó) tính từ con trỏ, quay vòng.
    pub fn find(&self, query: &str, case: bool, back: bool) -> Option<(Pos, Pos)> {
        let all = self.find_all(query, case);
        if all.is_empty() {
            return None;
        }
        let from = self.selection().map_or(self.cur, |(a, b)| if back { a } else { b });
        if back {
            all.iter().rev().find(|(a, _)| *a < from).or(all.last()).copied()
        } else {
            all.iter().find(|(a, _)| *a >= from).or(all.first()).copied()
        }
    }

    pub fn find_all(&self, query: &str, case: bool) -> Vec<(Pos, Pos)> {
        if query.is_empty() || query.contains('\n') {
            return Vec::new();
        }
        let q = if case { query.to_string() } else { query.to_lowercase() };
        let mut out = Vec::new();
        for (i, l) in self.lines.iter().enumerate() {
            let hay = if case { l.clone() } else { l.to_lowercase() };
            if hay.len() != l.len() {
                continue;
            }
            for (at, m) in hay.match_indices(&q) {
                out.push((Pos::new(i, at), Pos::new(i, at + m.len())));
            }
        }
        out
    }

    pub fn replace_all_matches(&mut self, query: &str, with: &str, case: bool) -> usize {
        let all = self.find_all(query, case);
        if all.is_empty() {
            return 0;
        }
        self.checkpoint(Kind::Other);
        for (a, b) in all.iter().rev() {
            self.lines[a.line].replace_range(a.col..b.col, with);
        }
        self.anchor = None;
        self.cur = self.clamp(self.cur);
        all.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typing_newline_and_undo() {
        let mut b = Buffer::from_text("fn x() {}");
        b.set_cursor(Pos::new(0, 8), false);
        b.newline();
        assert_eq!(b.text(), "fn x() {\n    \n}");
        assert_eq!(b.cur, Pos::new(1, 4));
        b.insert("l");
        b.insert("ế");
        assert_eq!(b.lines[1], "    lế");
        assert!(b.undo());
        assert_eq!(b.lines[1], "    ");
        assert!(b.undo());
        assert_eq!(b.text(), "fn x() {}");
        assert!(b.redo());
        assert_eq!(b.text(), "fn x() {\n    \n}");
    }

    #[test]
    fn selection_delete_and_words() {
        let mut b = Buffer::from_text("xin chào thế giới\nhai");
        b.set_cursor(Pos::new(0, 4), false);
        b.right(true, true);
        assert_eq!(b.selected_text().as_deref(), Some("chào"));
        b.backspace(false);
        assert_eq!(b.lines[0], "xin  thế giới");
        b.select_all();
        b.insert("z");
        assert_eq!(b.text(), "z");
    }

    #[test]
    fn indent_block_and_vertical_keeps_column() {
        let mut b = Buffer::from_text("a\nb\nccc");
        b.set_cursor(Pos::new(0, 0), false);
        b.set_cursor(Pos::new(1, 1), true);
        b.indent(false);
        assert_eq!(b.text(), "    a\n    b\nccc");
        b.indent(true);
        assert_eq!(b.text(), "a\nb\nccc");
        b.set_cursor(Pos::new(2, 3), false);
        b.vertical(-1, false);
        assert_eq!(b.cur, Pos::new(1, 1));
        b.vertical(1, false);
        assert_eq!(b.cur, Pos::new(2, 3));
    }

    #[test]
    fn find_and_replace() {
        let mut b = Buffer::from_text("Foo foo\nfoo");
        assert_eq!(b.find_all("foo", false).len(), 3);
        assert_eq!(b.find_all("foo", true).len(), 2);
        assert_eq!(b.find("foo", false, false), Some((Pos::new(0, 0), Pos::new(0, 3))));
        assert_eq!(b.replace_all_matches("foo", "bar", false), 3);
        assert_eq!(b.text(), "bar bar\nbar");
    }

    #[test]
    fn keeps_crlf_line_endings() {
        let mut b = Buffer::from_text("a\r\nb\r\n");
        b.set_cursor(Pos::new(0, 1), false);
        b.insert("x");
        assert_eq!(b.text_for_disk(), "ax\r\nb\r\n");
        assert_eq!(Buffer::from_text("a\nb").text_for_disk(), "a\nb");
    }

    #[test]
    fn same_text_compares_by_content() {
        let mut b = Buffer::from_text("a\nbc");
        assert!(b.same_text("a\nbc"));
        assert!(!b.same_text("a\nbd") && !b.same_text("a\nb") && !b.same_text("ab\nc"));
        b.set_cursor(Pos::new(1, 2), false);
        b.insert("x");
        assert!(!b.same_text("a\nbc"));
        b.undo();
        assert!(b.same_text("a\nbc"));
    }

    #[test]
    fn delete_to_line_start_and_end() {
        let mut b = Buffer::from_text("abc def\nxyz");
        b.set_cursor(Pos::new(0, 4), false);
        b.delete_to(b.line_start(), false);
        assert_eq!(b.text(), "def\nxyz");
        b.delete_to(b.line_end(), true);
        assert_eq!(b.text(), "\nxyz");
        // Đã ở cuối dòng: nối dòng sau; ở đầu dòng: nối dòng trước.
        b.delete_to(b.line_end(), true);
        assert_eq!(b.text(), "xyz");
        b.set_cursor(Pos::new(0, 0), false);
        b.delete_to(b.line_start(), false);
        assert_eq!(b.text(), "xyz");
    }

    #[test]
    fn backspace_removes_indent_level() {
        let mut b = Buffer::from_text("        x");
        b.set_cursor(Pos::new(0, 8), false);
        b.backspace(false);
        assert_eq!(b.lines[0], "    x");
    }
}
