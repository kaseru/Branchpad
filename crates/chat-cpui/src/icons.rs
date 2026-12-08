//! Icon riêng của panel AI vẽ bằng path: logo Claude / Codex / Antigravity (SVG trong
//! `crates/app/assets/icons/bp`), vòng tròn có dấu tích / dấu X (CPUI không có sẵn).

use std::sync::OnceLock;

use branchpad_agent::CliKind;
use cpui::{Color, FillRule, IconName, LineCap, LineJoin, Painter, Path, Rect, StrokeStyle};

/// Icon + màu theo tên file (thẻ file AI đã sửa), app đặt bằng [`set_file_icon`] để dùng chung bảng icon với
/// cây file của app.
pub type FileIcon = fn(&str) -> (IconName, Color);

static FILE_ICON: OnceLock<FileIcon> = OnceLock::new();

pub fn set_file_icon(f: FileIcon) {
    let _ = FILE_ICON.set(f);
}

/// Icon của file `name`; app chưa đặt hook thì `None`.
pub fn file_icon(name: &str) -> Option<(IconName, Color)> {
    FILE_ICON.get().map(|f| f(name))
}

const CLAUDE: &str = include_str!("../../app/assets/icons/bp/claude.svg");
const CODEX: &str = include_str!("../../app/assets/icons/bp/codex.svg");
const AGY: &str = include_str!("../../app/assets/icons/bp/agy.svg");

/// Màu của agent (bản GPUI `agent_color`): Claude cam đất, Codex màu chữ, Antigravity xanh dương.
pub fn agent_color(kind: CliKind, fg: Color) -> Color {
    match kind {
        CliKind::Claude => hsl(15.0, 0.63, 0.60),
        CliKind::Codex => fg,
        CliKind::Agy => hsl(217.0, 0.89, 0.61),
    }
}

fn hsl(h: f32, s: f32, l: f32) -> Color {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let hp = h / 60.0;
    let x = c * (1.0 - (hp % 2.0 - 1.0).abs());
    let (r, g, b) = match hp as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = l - c / 2.0;
    let to = |v: f32| ((v + m).clamp(0.0, 1.0) * 255.0).round() as u32;
    Color::hex((to(r) << 16) | (to(g) << 8) | to(b))
}

/// Vẽ logo agent vào ô `r`.
pub fn agent(p: &mut Painter<'_>, kind: CliKind, r: Rect, color: Color) {
    let svg = match kind {
        CliKind::Claude => CLAUDE,
        CliKind::Codex => CODEX,
        CliKind::Agy => AGY,
    };
    draw_svg(p, svg, r, color);
}

/// Vòng xoay "đang chạy" vẽ tay trong canvas (tab phiên, tiêu đề nhóm bước): cung 3/4 vòng quay theo `angle`.
pub fn spinner(p: &mut Painter<'_>, r: Rect, angle: f32, color: Color) {
    let c = (r.x + r.w / 2.0, r.y + r.h / 2.0);
    let rad = r.w.min(r.h) / 2.0 - 1.0;
    p.circle(c, rad, 1.5, color.alpha(0.25));
    let mut path = Path::new();
    path.arc(c, rad, angle, angle + std::f32::consts::PI * 1.4);
    p.stroke_path(&path, StrokeStyle::new(1.8).cap(LineCap::Round), color);
}

/// Góc quay hiện tại của vòng xoay (một vòng / 0,9 giây).
pub fn spin_angle() -> f32 {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    let t = START.get_or_init(std::time::Instant::now).elapsed().as_secs_f32();
    (t / 0.9).fract() * std::f32::consts::TAU
}

/// Vòng tròn có dấu tích (`ok`) hoặc dấu X.
pub fn circle_mark(p: &mut Painter<'_>, ok: bool, r: Rect, color: Color) {
    let svg = if ok {
        r#"<svg fill="none" stroke="currentColor" stroke-width="2"><circle cx="12" cy="12" r="10"/><path d="M8 12l3 3 5-6"/></svg>"#
    } else {
        r#"<svg fill="none" stroke="currentColor" stroke-width="2"><circle cx="12" cy="12" r="10"/><path d="M15 9l-6 6M9 9l6 6"/></svg>"#
    };
    draw_svg(p, svg, r, color);
}

fn attr<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let key = format!(" {name}=\"");
    let at = tag.find(&key)? + key.len();
    let end = tag[at..].find('"')?;
    Some(&tag[at..at + end])
}

/// SVG 24×24 tối giản: `<path d>` (M L H V C S Z, tuyệt đối / tương đối) và `<circle>`, tô hoặc viền theo
/// thuộc tính của thẻ `<svg>`.
fn draw_svg(p: &mut Painter<'_>, svg: &str, r: Rect, color: Color) {
    let k = r.w / 24.0;
    let root = &svg[..svg.find('>').unwrap_or(svg.len())];
    let stroke = attr(root, "stroke").is_some_and(|s| s != "none");
    let width = attr(root, "stroke-width").and_then(|w| w.parse::<f32>().ok()).unwrap_or(2.0) * k;
    let style = StrokeStyle::new(width).cap(LineCap::Round).join(LineJoin::Round);
    let map = |x: f32, y: f32| (r.x + x * k, r.y + y * k);
    let mut rest = svg;
    while let Some(i) = rest.find('<') {
        rest = &rest[i + 1..];
        let end = rest.find('>').unwrap_or(rest.len());
        let tag = &rest[..end];
        let mut path = Path::new();
        if tag.starts_with("circle") {
            let n = |a| attr(tag, a).and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.0);
            let (cx, cy) = map(n("cx"), n("cy"));
            path.arc((cx, cy), n("r") * k, 0.0, std::f32::consts::TAU);
            path.close();
        } else if tag.starts_with("path") {
            let Some(d) = attr(tag, "d") else { continue };
            build(&mut path, d, &map);
        } else {
            continue;
        }
        if stroke {
            p.stroke_path(&path, style, color);
        } else {
            p.fill_path(&path, FillRule::NonZero, color);
        }
    }
}

/// Đọc dữ liệu `d` của path.
fn build(path: &mut Path, d: &str, map: &dyn Fn(f32, f32) -> (f32, f32)) {
    // Tách thành lệnh và số.
    let mut toks: Vec<Result<char, f32>> = Vec::new();
    let mut num = String::new();
    let flush = |num: &mut String, toks: &mut Vec<Result<char, f32>>| {
        if !num.is_empty() {
            if let Ok(v) = num.parse() {
                toks.push(Err(v));
            }
            num.clear();
        }
    };
    for c in d.chars() {
        if c.is_ascii_alphabetic() {
            flush(&mut num, &mut toks);
            toks.push(Ok(c));
        } else if (c == '-' && !num.is_empty() && !num.ends_with('e')) || (c == '.' && num.contains('.')) {
            // Số mới bắt đầu ngay sau số trước ("1-2", "1.5.5").
            flush(&mut num, &mut toks);
            num.push(c);
        } else if c.is_ascii_digit() || c == '.' || c == '-' {
            num.push(c);
        } else {
            flush(&mut num, &mut toks);
        }
    }
    flush(&mut num, &mut toks);
    let (mut x, mut y, mut sx, mut sy) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
    // Điểm điều khiển cuối của đường cong (cho S).
    let mut last_c: Option<(f32, f32)> = None;
    let mut cmd = 'M';
    let mut i = 0;
    let nums = |i: &mut usize, n: usize| -> Option<Vec<f32>> {
        let mut v = Vec::with_capacity(n);
        for _ in 0..n {
            match toks.get(*i) {
                Some(Err(f)) => v.push(*f),
                _ => return None,
            }
            *i += 1;
        }
        Some(v)
    };
    while i < toks.len() {
        if let Ok(c) = toks[i] {
            cmd = c;
            i += 1;
            if c == 'Z' || c == 'z' {
                path.close();
                x = sx;
                y = sy;
                last_c = None;
                continue;
            }
        }
        let rel = cmd.is_ascii_lowercase();
        let (ox, oy) = if rel { (x, y) } else { (0.0, 0.0) };
        match cmd.to_ascii_uppercase() {
            'M' => {
                let Some(v) = nums(&mut i, 2) else { break };
                x = ox + v[0];
                y = oy + v[1];
                let (px, py) = map(x, y);
                path.move_to(px, py);
                sx = x;
                sy = y;
                last_c = None;
                // Cặp số tiếp theo sau M là L.
                cmd = if rel { 'l' } else { 'L' };
            }
            'L' => {
                let Some(v) = nums(&mut i, 2) else { break };
                x = ox + v[0];
                y = oy + v[1];
                let (px, py) = map(x, y);
                path.line_to(px, py);
                last_c = None;
            }
            'H' => {
                let Some(v) = nums(&mut i, 1) else { break };
                x = if rel { x + v[0] } else { v[0] };
                let (px, py) = map(x, y);
                path.line_to(px, py);
                last_c = None;
            }
            'V' => {
                let Some(v) = nums(&mut i, 1) else { break };
                y = if rel { y + v[0] } else { v[0] };
                let (px, py) = map(x, y);
                path.line_to(px, py);
                last_c = None;
            }
            'C' => {
                let Some(v) = nums(&mut i, 6) else { break };
                let (c1, c2) = ((ox + v[0], oy + v[1]), (ox + v[2], oy + v[3]));
                x = ox + v[4];
                y = oy + v[5];
                let (a, b, e) = (map(c1.0, c1.1), map(c2.0, c2.1), map(x, y));
                path.cubic_to(a.0, a.1, b.0, b.1, e.0, e.1);
                last_c = Some(c2);
            }
            'S' => {
                let Some(v) = nums(&mut i, 4) else { break };
                let c1 = last_c.map_or((x, y), |(cx, cy)| (2.0 * x - cx, 2.0 * y - cy));
                let c2 = (ox + v[0], oy + v[1]);
                x = ox + v[2];
                y = oy + v[3];
                let (a, b, e) = (map(c1.0, c1.1), map(c2.0, c2.1), map(x, y));
                path.cubic_to(a.0, a.1, b.0, b.1, e.0, e.1);
                last_c = Some(c2);
            }
            _ => {
                // Lệnh không hỗ trợ (A, Q…): bỏ phần còn lại.
                break;
            }
        }
    }
}
