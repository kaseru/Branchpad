//! Markdown tối giản cho câu trả lời của AI: tiêu đề, đoạn, danh sách, khối code, trích dẫn;
//! trong dòng: **đậm**, *nghiêng*, `code`. CPUI không có sẵn markdown (app tự đổi sang các đoạn
//! `rich_text`), nên chỉ làm đủ phần AI hay dùng.

use cpui::Ui;

enum Block<'s> {
    Heading(u8, &'s str),
    Para(String),
    Bullet(String, &'s str),
    Quote(String),
    Code(String),
}

fn blocks(src: &str) -> Vec<Block<'_>> {
    let mut out = Vec::new();
    let mut para = String::new();
    let mut code: Option<String> = None;
    let flush = |para: &mut String, out: &mut Vec<Block<'_>>| {
        if !para.trim().is_empty() {
            out.push(Block::Para(std::mem::take(para)));
        }
        para.clear();
    };
    for line in src.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") {
            match code.take() {
                Some(body) => out.push(Block::Code(body.trim_end_matches('\n').to_string())),
                None => {
                    flush(&mut para, &mut out);
                    code = Some(String::new());
                }
            }
            continue;
        }
        if let Some(body) = code.as_mut() {
            body.push_str(line);
            body.push('\n');
            continue;
        }
        if trimmed.is_empty() {
            flush(&mut para, &mut out);
        } else if let Some(level) = (1..=4).find(|n| trimmed.starts_with(&format!("{} ", "#".repeat(*n)))) {
            flush(&mut para, &mut out);
            out.push(Block::Heading(level as u8, trimmed[level + 1..].trim()));
        } else if let Some(rest) = trimmed.strip_prefix("- ").or_else(|| trimmed.strip_prefix("* ")) {
            flush(&mut para, &mut out);
            out.push(Block::Bullet("•".into(), rest));
        } else if let Some((num, rest)) = ordered(trimmed) {
            flush(&mut para, &mut out);
            out.push(Block::Bullet(format!("{num}."), rest));
        } else if let Some(rest) = trimmed.strip_prefix('>') {
            flush(&mut para, &mut out);
            match out.last_mut() {
                Some(Block::Quote(q)) => {
                    q.push(' ');
                    q.push_str(rest.trim());
                }
                _ => out.push(Block::Quote(rest.trim().to_string())),
            }
        } else {
            if !para.is_empty() {
                para.push(' ');
            }
            para.push_str(trimmed);
        }
    }
    if let Some(body) = code {
        out.push(Block::Code(body.trim_end_matches('\n').to_string()));
    }
    flush(&mut para, &mut out);
    out
}

/// `12. abc` → ("12", "abc").
fn ordered(line: &str) -> Option<(&str, &str)> {
    let dot = line.find(". ")?;
    let num = &line[..dot];
    (!num.is_empty() && num.len() <= 3 && num.bytes().all(|b| b.is_ascii_digit())).then(|| (num, &line[dot + 2..]))
}

/// Kiểu chữ của một đoạn; kết hợp được (`**`code`**` là code đậm).
#[derive(Clone, Copy, PartialEq, Debug, Default)]
struct Span {
    bold: bool,
    italic: bool,
    code: bool,
}

/// Tách một dòng thành các đoạn theo `**`, `*`, `` ` ``. Trong code không đổi kiểu.
fn spans(text: &str) -> Vec<(Span, String)> {
    let mut out: Vec<(Span, String)> = Vec::new();
    let mut cur = String::new();
    let mut style = Span::default();
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    let push = |out: &mut Vec<(Span, String)>, cur: &mut String, style: Span| {
        if !cur.is_empty() {
            out.push((style, std::mem::take(cur)));
        }
    };
    while i < chars.len() {
        let c = chars[i];
        if c == '`' {
            push(&mut out, &mut cur, style);
            style.code = !style.code;
            i += 1;
            continue;
        }
        if !style.code {
            if c == '*' && chars.get(i + 1) == Some(&'*') {
                push(&mut out, &mut cur, style);
                style.bold = !style.bold;
                i += 2;
                continue;
            }
            // `*nghiêng*`: chỉ nhận khi ký tự sau không phải khoảng trắng (tránh "a * b").
            if c == '*' && (style.italic || chars.get(i + 1).is_some_and(|n| !n.is_whitespace())) {
                push(&mut out, &mut cur, style);
                style.italic = !style.italic;
                i += 1;
                continue;
            }
        }
        cur.push(c);
        i += 1;
    }
    push(&mut out, &mut cur, style);
    out
}

fn inline(ui: &mut Ui<'_>, text: &str, muted: bool) {
    let parts = spans(text);
    let rich = ui.rich_text::<()>(|t| {
        for (style, s) in &parts {
            let run = if style.code { t.code(s) } else { t.text(s) };
            let run = if style.bold { run.font_bold() } else { run };
            if style.italic {
                run.italic();
            }
        }
    });
    let rich = rich.selectable().w_fill();
    if muted {
        rich.muted();
    }
}

/// Vẽ `src` thành các khối, chữ bôi đen & copy được.
pub fn show(ui: &mut Ui<'_>, src: &str) {
    ui.column().w_fill().gap(8).children(|ui| {
        for block in blocks(src) {
            match block {
                Block::Heading(level, text) => {
                    let size = match level {
                        1 => 18,
                        2 => 16,
                        _ => 15,
                    };
                    ui.text(text).font_bold().text_size(size).selectable();
                }
                Block::Para(text) => inline(ui, &text, false),
                Block::Bullet(mark, text) => {
                    ui.row().w_fill().gap(6).items_start().children(|ui| {
                        ui.text(&mark).muted();
                        inline(ui, text, false);
                    });
                }
                Block::Quote(text) => {
                    ui.row().w_fill().gap(8).children(|ui| {
                        ui.column().w(3).h_fill().bg_muted().rounded_full().children(|_| {});
                        inline(ui, &text, true);
                    });
                }
                Block::Code(body) => {
                    ui.column().w_fill().p(10).bg_muted().rounded_md().children(|ui| {
                        ui.text(&body).mono().text_sm().selectable();
                    });
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inline_spans() {
        let p = Span::default();
        let b = Span { bold: true, ..p };
        let c = Span { code: true, ..p };
        let bc = Span { bold: true, code: true, ..p };
        let i = Span { italic: true, ..p };
        let s = spans("a **b** `c*d` *e* 2 * 3 **`x`**");
        let got: Vec<_> = s.iter().map(|(st, t)| (*st, t.as_str())).collect();
        assert_eq!(
            got,
            vec![(p, "a "), (b, "b"), (p, " "), (c, "c*d"), (p, " "), (i, "e"), (p, " 2 * 3 "), (bc, "x")]
        );
    }

    #[test]
    fn block_kinds() {
        let b = blocks("# T\n\nxin\nchào\n\n- a\n1. b\n```rs\nfn x() {}\n```\n> q");
        assert!(matches!(b[0], Block::Heading(1, "T")));
        assert!(matches!(&b[1], Block::Para(p) if p == "xin chào"));
        assert!(matches!(&b[2], Block::Bullet(m, "a") if m == "•"));
        assert!(matches!(&b[3], Block::Bullet(m, "b") if m == "1."));
        assert!(matches!(&b[4], Block::Code(c) if c == "fn x() {}"));
        assert!(matches!(&b[5], Block::Quote(q) if q == "q"));
    }
}
