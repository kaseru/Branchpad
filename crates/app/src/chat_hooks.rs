//! Phần của app panel AI (`branchpad-chat`) dùng mà không phụ thuộc được: tô màu khối code trong câu trả lời
//! (tree-sitter như trình soạn) và icon theo loại file trên thẻ file AI đã sửa.

use std::ops::Range;
use std::path::Path;

use cpui::Color;

use crate::highlight::{palette, Highlighter};

/// Gắn các hook vào panel AI (gọi một lần lúc mở app).
pub fn install() {
    branchpad_chat::markdown::set_highlighter(highlight);
    branchpad_chat::icons::set_file_icon(crate::style::file_icon);
}

/// Tên ngôn ngữ của tree-sitter cho chữ ghi sau ``` (`rust`, `rs`, `sh`, `c++`…).
fn language(fence: &str) -> String {
    let fence = fence.to_ascii_lowercase();
    match fence.as_str() {
        "shell" | "console" | "shellscript" | "terminal" => "bash".into(),
        "c++" => "cpp".into(),
        _ => match branchpad_core::language_for(Path::new(&format!("x.{fence}"))) {
            "text" | "" => fence,
            lang => lang.into(),
        },
    }
}

/// Tô màu khối code theo bảng màu cú pháp của theme đang dùng: các đoạn (byte trong `code`, màu).
fn highlight(fence: &str, code: &str, dark: bool) -> Option<Vec<(Range<usize>, Color)>> {
    let mut h = Highlighter::new(&language(fence))?;
    let colors = palette(&crate::style::theme_id(), dark);
    let lines: Vec<String> = code.split('\n').map(str::to_string).collect();
    let mut out = Vec::new();
    let mut at = 0;
    for (line, spans) in lines.iter().zip(h.highlight_range(&lines, 0..lines.len())) {
        out.extend(spans.into_iter().map(|(s, e, class)| (at + s as usize..at + e as usize, colors[class as usize])));
        at += line.len() + 1;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fenced_code_is_highlighted() {
        assert_eq!(language("rs"), "rust");
        assert_eq!(language("Python"), "python");
        assert_eq!(language("sh"), "bash");
        assert_eq!(language("c++"), "cpp");
        let code = "fn main() {\n    let s = \"hi\";\n}";
        let spans = highlight("rust", code, true).expect("rust grammar");
        assert!(spans.iter().any(|(r, _)| &code[r.clone()] == "fn"), "keyword");
        assert!(spans.iter().any(|(r, _)| &code[r.clone()] == "\"hi\""), "string on the second line");
        assert!(highlight("klingon", code, true).is_none());
    }

    /// Ảnh khối code đã tô màu trong panel AI để xem bằng mắt: `BP_AI_CODE_SNAP=/tmp/c.png cargo test -p branchpad ai_code`.
    #[test]
    fn ai_code_snapshot() {
        let Ok(out) = std::env::var("BP_AI_CODE_SNAP") else { return };
        install();
        crate::style::init("system");
        let mut app = branchpad_chat::ChatApp::with_settings(std::env::temp_dir(), branchpad_core::Settings::default());
        // Không dò CLI thật (dò xong sẽ lấy hạn mức gói bằng CLI / mạng).
        app.detect_started = true;
        app.bins = vec![(branchpad_agent::CliKind::Claude, "/usr/bin/true".into())];
        app.sessions[0].items = vec![
            branchpad_chat::session::Item::User("sửa".into()),
            branchpad_chat::session::Item::Text("```rust\nfn main() {\n    let x = 42; // trả lời\n    println!(\"{x}\");\n}\n```".into()),
            branchpad_chat::session::Item::File("src/main.rs".into()),
        ];
        branchpad_chat::snapshot::render(&mut app, 460.0, 420.0, true, Path::new(&out), |_| false).unwrap();
    }
}
