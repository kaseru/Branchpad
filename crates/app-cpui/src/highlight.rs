//! Tô màu cú pháp bằng tree-sitter (cùng grammar với bản GPUI). Mỗi lần sửa dựng lại cây cho cả file (file vài
//! nghìn dòng chỉ vài ms), đổi capture của query thành một trong các loại màu bên dưới.

use cpui::Color;
use tree_sitter::{InputEdit, Language, Parser, Point, Query, QueryCursor, StreamingIterator, Tree};

/// Loại màu, theo thứ tự bảng màu của bản GPUI (`ui.rs:430`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum Class {
    Keyword,
    Preproc,
    String,
    Number,
    Comment,
    Function,
    Type,
    Property,
    Tag,
    Attribute,
    Constant,
}

fn class_of(capture: &str) -> Option<Class> {
    let head = capture.split('.').next().unwrap_or(capture);
    Some(match head {
        "keyword" | "conditional" | "repeat" | "include" | "exception" | "storageclass" => Class::Keyword,
        "preproc" | "label" | "annotation" | "decorator" => Class::Preproc,
        "string" | "character" | "escape" => Class::String,
        "number" | "float" | "boolean" => Class::Number,
        "comment" => Class::Comment,
        "function" | "method" | "constructor" => Class::Function,
        "type" | "module" | "namespace" => Class::Type,
        "property" | "field" => Class::Property,
        "tag" => Class::Tag,
        "attribute" => Class::Attribute,
        "constant" => Class::Constant,
        "variable" if capture.contains("builtin") => Class::Keyword,
        "variable" if capture.contains("member") => Class::Property,
        _ => return None,
    })
}

/// Bảng màu cú pháp theo theme (bản GPUI): keyword, preproc, string, number, comment, function, type,
/// property, tag, attribute, constant.
pub fn palette(theme: &str, dark: bool) -> [Color; 11] {
    let hx: [u32; 11] = match theme {
        "one-dark" => [0xc678dd, 0xe06c75, 0x98c379, 0xd19a66, 0x5c6370, 0x61afef, 0xe5c07b, 0xabb2bf, 0xe06c75, 0xd19a66, 0x56b6c2],
        "nord" => [0x81a1c1, 0x81a1c1, 0xa3be8c, 0xb48ead, 0x616e88, 0x88c0d0, 0x8fbcbb, 0xd8dee9, 0x81a1c1, 0xebcb8b, 0xd08770],
        "tokyo-night" => [0xbb9af7, 0xbb9af7, 0x9ece6a, 0xff9e64, 0x565f89, 0x7aa2f7, 0x2ac3de, 0xc0caf5, 0xf7768e, 0xe0af68, 0x7dcfff],
        "warm-paper" => [0x7e22ce, 0x9a3412, 0x15803d, 0xb45309, 0x78716c, 0x1d4ed8, 0x0f766e, 0x292524, 0x9a3412, 0xb45309, 0xc2410c],
        _ if dark => [0x569cd6, 0xc586c0, 0xce9178, 0xb5cea8, 0x6a9955, 0xdcdcaa, 0x4ec9b0, 0x9cdcfe, 0x569cd6, 0x9cdcfe, 0x4fc1ff],
        _ => [0x0000ff, 0xaf00db, 0xa31515, 0x098658, 0x008000, 0x795e26, 0x267f99, 0x001080, 0x800000, 0xe50000, 0x0070c1],
    };
    hx.map(Color::hex)
}

/// Grammar và query tô màu của một ngôn ngữ (tên theo `branchpad_core::language_for`).
fn grammar(lang: &str) -> Option<(Language, String)> {
    let js = tree_sitter_javascript::HIGHLIGHT_QUERY;
    let jsx = tree_sitter_javascript::JSX_HIGHLIGHT_QUERY;
    let c = tree_sitter_c::HIGHLIGHT_QUERY;
    Some(match lang {
        "rust" => (tree_sitter_rust::LANGUAGE.into(), tree_sitter_rust::HIGHLIGHTS_QUERY.into()),
        "javascript" => (tree_sitter_javascript::LANGUAGE.into(), format!("{js}\n{jsx}")),
        // Query của TypeScript chỉ phần thêm, dựa trên query JavaScript.
        "typescript" => (tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(), format!("{}\n{js}", tree_sitter_typescript::HIGHLIGHTS_QUERY)),
        "tsx" => (tree_sitter_typescript::LANGUAGE_TSX.into(), format!("{}\n{js}\n{jsx}", tree_sitter_typescript::HIGHLIGHTS_QUERY)),
        "json" => (tree_sitter_json::LANGUAGE.into(), tree_sitter_json::HIGHLIGHTS_QUERY.into()),
        "python" => (tree_sitter_python::LANGUAGE.into(), tree_sitter_python::HIGHLIGHTS_QUERY.into()),
        "swift" => (tree_sitter_swift::LANGUAGE.into(), tree_sitter_swift::HIGHLIGHTS_QUERY.into()),
        "yaml" => (tree_sitter_yaml::LANGUAGE.into(), tree_sitter_yaml::HIGHLIGHTS_QUERY.into()),
        "html" => (tree_sitter_html::LANGUAGE.into(), tree_sitter_html::HIGHLIGHTS_QUERY.into()),
        "css" => (tree_sitter_css::LANGUAGE.into(), tree_sitter_css::HIGHLIGHTS_QUERY.into()),
        "toml" => (tree_sitter_toml_ng::LANGUAGE.into(), tree_sitter_toml_ng::HIGHLIGHTS_QUERY.into()),
        "bash" => (tree_sitter_bash::LANGUAGE.into(), tree_sitter_bash::HIGHLIGHT_QUERY.into()),
        "go" => (tree_sitter_go::LANGUAGE.into(), tree_sitter_go::HIGHLIGHTS_QUERY.into()),
        "ruby" => (tree_sitter_ruby::LANGUAGE.into(), tree_sitter_ruby::HIGHLIGHTS_QUERY.into()),
        "java" => (tree_sitter_java::LANGUAGE.into(), tree_sitter_java::HIGHLIGHTS_QUERY.into()),
        "c" => (tree_sitter_c::LANGUAGE.into(), c.into()),
        "cpp" => (tree_sitter_cpp::LANGUAGE.into(), format!("{}\n{c}", tree_sitter_cpp::HIGHLIGHT_QUERY)),
        _ => return None,
    })
}

pub struct Highlighter {
    parser: Parser,
    /// Cây và nội dung lần trước: lần sau chỉ phân tích lại chỗ vừa sửa (tree-sitter dựng tăng dần).
    tree: Option<Tree>,
    last: String,
    query: Query,
    /// Loại màu theo chỉ số capture của query.
    classes: Vec<Option<Class>>,
}

/// Đoạn tô màu trong một dòng: (byte đầu, byte cuối, loại).
pub type Span = (u32, u32, Class);

impl Highlighter {
    pub fn new(lang: &str) -> Option<Self> {
        let (language, src) = grammar(lang)?;
        let mut parser = Parser::new();
        parser.set_language(&language).ok()?;
        let query = match Query::new(&language, &src) {
            Ok(q) => q,
            Err(e) => {
                eprintln!("branchpad: highlight query for {lang}: {e}");
                return None;
            }
        };
        let classes = query.capture_names().iter().map(|n| class_of(n)).collect();
        Some(Self { parser, tree: None, last: String::new(), query, classes })
    }

    /// Đoạn tô màu của từng dòng. Dựng cây cho cả file, nhưng chỉ chạy query trong các dòng `range` (vùng đang
    /// thấy ± một khoảng): file vài nghìn dòng vẫn nhanh khi gõ. Dòng ngoài `range` trả về rỗng.
    pub fn highlight_range(&mut self, lines: &[String], range: std::ops::Range<usize>) -> Vec<Vec<Span>> {
        let text = lines.join("\n");
        let mut out: Vec<Vec<Span>> = vec![Vec::new(); lines.len()];
        let Some(tree) = self.parse(&text) else { return out };
        let mut starts = Vec::with_capacity(lines.len() + 1);
        let mut at = 0usize;
        for l in lines {
            starts.push(at);
            at += l.len() + 1;
        }
        starts.push(text.len() + 1);
        let range = range.start.min(lines.len())..range.end.min(lines.len());
        if range.is_empty() {
            return out;
        }
        let (lo, hi) = (starts[range.start], (starts[range.end] - 1).min(text.len()));
        let mut cursor = QueryCursor::new();
        cursor.set_byte_range(lo..hi);
        let mut caps = cursor.captures(&self.query, tree.root_node(), text.as_bytes());
        let mut ranges: Vec<(usize, usize, Class, usize)> = Vec::new();
        while let Some((m, i)) = caps.next() {
            let cap = m.captures[*i];
            if let Some(Some(class)) = self.classes.get(cap.index as usize) {
                let r = cap.node.byte_range();
                ranges.push((r.start.max(lo), r.end.min(hi), *class, m.pattern_index));
            }
        }
        // Vùng lớn vẽ trước, vùng nhỏ nằm trong ghi đè (ký tự thoát trong chuỗi…); cùng vùng thì pattern đứng
        // trước trong query thắng (như tree-sitter-highlight).
        ranges.sort_by_key(|r| (std::cmp::Reverse(r.1.saturating_sub(r.0)), std::cmp::Reverse(r.3)));
        let mut per_byte: Vec<Option<Class>> = vec![None; hi - lo];
        for (s, e, c, _) in ranges {
            if s < e {
                for b in &mut per_byte[s - lo..e - lo] {
                    *b = Some(c);
                }
            }
        }
        for li in range {
            let line = &lines[li];
            let base = starts[li] - lo;
            let mut i = 0usize;
            while i < line.len() {
                let c = per_byte[base + i];
                let mut j = i + 1;
                while j < line.len() && per_byte[base + j] == c {
                    j += 1;
                }
                if let Some(c) = c {
                    out[li].push((i as u32, j as u32, c));
                }
                i = j;
            }
        }
        out
    }

    /// Dựng cây cho `text`, dùng lại cây lần trước (báo cho tree-sitter đoạn vừa đổi).
    fn parse(&mut self, text: &str) -> Option<Tree> {
        if let Some(old) = self.tree.as_mut() {
            if self.last != text {
                let (start, old_end, inserted) = branchpad_core::minimal_edit(&self.last, text);
                let new_end = start + inserted.len();
                old.edit(&InputEdit {
                    start_byte: start,
                    old_end_byte: old_end,
                    new_end_byte: new_end,
                    start_position: point(&self.last, start),
                    old_end_position: point(&self.last, old_end),
                    new_end_position: point(text, new_end),
                });
            }
        }
        let tree = self.parser.parse(text, self.tree.as_ref())?;
        self.tree = Some(tree.clone());
        self.last = text.to_string();
        Some(tree)
    }

    /// Tô màu cả file.
    #[cfg(test)]
    pub fn highlight(&mut self, lines: &[String]) -> Vec<Vec<Span>> {
        self.highlight_range(lines, 0..lines.len())
    }

    /// Chỉ dựng cây (để đo).
    #[cfg(test)]
    pub fn parse_only(&mut self, text: &str) {
        self.parser.parse(text, None);
    }
}

/// (dòng, cột byte) của vị trí `at` trong `text`.
fn point(text: &str, at: usize) -> Point {
    let before = &text[..at];
    let row = before.bytes().filter(|b| *b == b'\n').count();
    let column = at - before.rfind('\n').map_or(0, |i| i + 1);
    Point { row, column }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rust_keywords_and_strings() {
        let mut h = Highlighter::new("rust").expect("rust grammar");
        let lines = vec!["fn main() {".to_string(), "    let s = \"xin chào\"; // note".to_string(), "}".to_string()];
        let spans = h.highlight(&lines);
        assert!(spans[0].iter().any(|s| s.2 == Class::Keyword && &lines[0][s.0 as usize..s.1 as usize] == "fn"));
        assert!(spans[1].iter().any(|s| s.2 == Class::String));
        assert!(spans[1].iter().any(|s| s.2 == Class::Comment));
    }

    #[test]
    fn incremental_matches_fresh_parse() {
        let mut lines: Vec<String> = vec!["fn a() {".into(), "    let x = 1;".into(), "}".into()];
        let mut h = Highlighter::new("rust").unwrap();
        h.highlight(&lines);
        lines[1] = "    let s = \"chuỗi\"; // ghi chú".into();
        lines.insert(2, "    // thêm".into());
        let inc = h.highlight(&lines);
        let fresh = Highlighter::new("rust").unwrap().highlight(&lines);
        assert_eq!(inc, fresh);
    }

    #[test]
    fn every_language_query_compiles() {
        for lang in ["rust", "javascript", "typescript", "tsx", "json", "python", "swift", "yaml", "html", "css", "toml", "bash", "go", "ruby", "java", "c", "cpp"] {
            assert!(Highlighter::new(lang).is_some(), "{lang}");
        }
    }
}

#[cfg(test)]
mod bench {
    /// Đo tô màu file lớn: `cargo test --release -p branchpad-cpui highlight_speed -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn highlight_speed() {
        let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../app/src/repo_view/agent.rs")).unwrap();
        let lines: Vec<String> = text.split('\n').map(str::to_string).collect();
        let mut h = super::Highlighter::new("rust").unwrap();
        h.highlight(&lines);
        let t = std::time::Instant::now();
        for _ in 0..10 {
            h.highlight(&lines);
        }
        let full = t.elapsed().as_secs_f64() * 100.0;
        let t = std::time::Instant::now();
        for _ in 0..10 {
            h.parse_only(&text);
        }
        let parse = t.elapsed().as_secs_f64() * 100.0;
        let t = std::time::Instant::now();
        for _ in 0..10 {
            h.highlight_range(&lines, 1400..1520);
        }
        let visible = t.elapsed().as_secs_f64() * 100.0;
        // Gõ một ký tự rồi tô lại vùng thấy (dựng cây tăng dần).
        let mut edited = lines.clone();
        let t = std::time::Instant::now();
        for i in 0..10 {
            edited[1450].push(if i % 2 == 0 { 'x' } else { 'y' });
            h.highlight_range(&edited, 1400..1520);
        }
        let typing = t.elapsed().as_secs_f64() * 100.0;
        println!("cả file {full:.1} ms, chỉ dựng cây {parse:.1} ms, vùng thấy 120 dòng {visible:.1} ms, gõ 1 ký tự {typing:.1} ms");
        let t = std::time::Instant::now();
        let marks = std::time::Instant::now();
        for _ in 0..10 {
            branchpad_core::line_marks(&text, &text.replacen("fn ", "fn  ", 3));
        }
        println!(
            "{} dòng: tô màu {:.1} ms/lần, đánh dấu dòng {:.1} ms/lần",
            lines.len(),
            (marks - t).as_secs_f64() * 100.0,
            marks.elapsed().as_secs_f64() * 100.0
        );
    }
}
