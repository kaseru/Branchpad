//! Xem ảnh trong trình soạn: PNG, JPEG, WebP, GIF (khung đầu), SVG (vẽ ra điểm ảnh bằng `resvg`).
//!
//! Ảnh vừa khung thì hiện đúng cỡ (1 điểm ảnh = 1 điểm logic), lớn hơn thì thu nhỏ cho vừa, giữ tỉ lệ.
//! Nền ô cờ để thấy phần trong suốt; thanh trạng thái ghi loại · kích thước · dung lượng.

use std::path::Path;
use std::sync::OnceLock;

use cpui::{Bitmap, Rect, Ui};

use crate::style;

/// Đuôi file mở bằng trình xem ảnh thay vì trình soạn chữ.
const EXTS: &[&str] = &["png", "jpg", "jpeg", "webp", "gif", "svg"];

/// Cạnh dài nhất khi vẽ SVG ra điểm ảnh (đủ nét trên Retina, không tốn bộ nhớ).
const SVG_MAX_PX: f32 = 2048.0;

pub fn is_image(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| EXTS.iter().any(|x| e.eq_ignore_ascii_case(x)))
}

pub struct ImageView {
    /// `None`: không giải mã được (hiện dòng báo lỗi).
    pub bitmap: Option<Bitmap>,
    /// Cỡ hiện tự nhiên (điểm logic): ảnh thường = số điểm ảnh, SVG = cỡ khai báo trong file.
    natural: (f32, f32),
    /// Loại ảnh (PNG, SVG…), cỡ gốc, dung lượng file: cho thanh trạng thái.
    kind: &'static str,
    dims: (u32, u32),
    bytes: u64,
    /// Cỡ khung xem ở khung hình trước (để tính cỡ ảnh vừa khung).
    area: (f32, f32),
}

impl ImageView {
    pub fn load(path: &Path) -> ImageView {
        let bytes = std::fs::read(path).unwrap_or_default();
        let svg = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("svg")) || looks_like_svg(&bytes);
        let (kind, decoded) = if svg { ("SVG", render_svg(&bytes)) } else { decode(&bytes) };
        let (bitmap, natural, dims) = match decoded {
            Some((bmp, natural, dims)) => (Some(bmp), natural, dims),
            None => (None, (0.0, 0.0), (0, 0)),
        };
        ImageView { bitmap, natural, kind, dims, bytes: bytes.len() as u64, area: (0.0, 0.0) }
    }

    /// Dòng thanh trạng thái: "PNG · 1200 × 800 · 34.5 KB".
    pub fn status(&self) -> String {
        let size = human_size(self.bytes);
        match self.bitmap {
            Some(_) => format!("{} · {} × {} · {size}", self.kind, self.dims.0, self.dims.1),
            None => format!("{} · {size}", self.kind),
        }
    }

    pub fn show(&mut self, ui: &mut Ui<'_>) {
        let p = style::pal(ui);
        let Some(bmp) = self.bitmap.clone() else {
            ui.column().fill().items_center().justify_center().children(|ui| {
                ui.text(crate::t!("editor.image.failed")).muted().text_size(style::SM);
            });
            return;
        };
        let (w, h) = fit(self.natural, self.area, 24.0);
        let (_, r) = ui.column().fill().items_center().justify_center().bg(p.card).children_with_response(|ui| {
            ui.stack().size(w, h).border(1, p.border).children(|ui| {
                ui.canvas(w, h).paint(|pt| checker(pt, w, h));
                ui.image(&bmp).size(w, h).alt(self.kind);
            });
        });
        let a = r.rect();
        self.area = (a.w, a.h);
    }
}

/// Cỡ hiện ảnh: thu nhỏ (giữ tỉ lệ) cho vừa khung trừ lề `pad`, không phóng to quá cỡ tự nhiên.
fn fit(natural: (f32, f32), area: (f32, f32), pad: f32) -> (f32, f32) {
    let (nw, nh) = (natural.0.max(1.0), natural.1.max(1.0));
    // Khung hình đầu chưa biết cỡ khung: tạm hiện tối đa 400.
    let (aw, ah) = if area.0 > 0.0 && area.1 > 0.0 { (area.0 - 2.0 * pad, area.1 - 2.0 * pad) } else { (400.0, 400.0) };
    let k = (aw.max(16.0) / nw).min(ah.max(16.0) / nh).min(1.0);
    ((nw * k).round().max(1.0), (nh * k).round().max(1.0))
}

/// Nền ô cờ xám nhạt dưới ảnh (thấy phần trong suốt).
fn checker(pt: &mut cpui::Painter<'_>, w: f32, h: f32) {
    const CELL: f32 = 8.0;
    pt.rect(Rect::new(0.0, 0.0, w, h), cpui::Color::hex(0xffffff));
    let dark = cpui::Color::hex(0xe6e6e6);
    let (cols, rows) = ((w / CELL).ceil() as u32, (h / CELL).ceil() as u32);
    for y in 0..rows {
        for x in (y % 2..cols).step_by(2) {
            let (x0, y0) = (x as f32 * CELL, y as f32 * CELL);
            pt.rect(Rect::new(x0, y0, CELL.min(w - x0), CELL.min(h - y0)), dark);
        }
    }
}

type Decoded = Option<(Bitmap, (f32, f32), (u32, u32))>;

fn decode(bytes: &[u8]) -> (&'static str, Decoded) {
    let raster = |b: Option<Bitmap>| {
        b.map(|b| {
            let (w, h) = b.size();
            (b, (w as f32, h as f32), (w, h))
        })
    };
    if bytes.starts_with(b"\x89PNG") {
        ("PNG", raster(Bitmap::from_png(bytes).ok()))
    } else if bytes.starts_with(&[0xff, 0xd8]) {
        ("JPEG", raster(Bitmap::from_jpeg(bytes).ok()))
    } else if bytes.len() > 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        ("WebP", raster(Bitmap::from_webp(bytes).ok()))
    } else if bytes.starts_with(b"GIF8") {
        ("GIF", raster(decode_gif(bytes)))
    } else {
        ("Image", None)
    }
}

/// Khung đầu của GIF.
fn decode_gif(bytes: &[u8]) -> Option<Bitmap> {
    let mut opts = gif::DecodeOptions::new();
    opts.set_color_output(gif::ColorOutput::RGBA);
    let mut dec = opts.read_info(bytes).ok()?;
    let (w, h) = (dec.width() as u32, dec.height() as u32);
    let frame = dec.read_next_frame().ok()??;
    // Khung có thể nhỏ hơn ảnh: đặt vào đúng chỗ trên nền trong suốt.
    let mut rgba = vec![0u8; (w * h * 4) as usize];
    let (fl, ft, fw, fh) = (frame.left as u32, frame.top as u32, frame.width as u32, frame.height as u32);
    for y in 0..fh.min(h.saturating_sub(ft)) {
        let n = fw.min(w.saturating_sub(fl)) as usize * 4;
        let src = (y * fw * 4) as usize;
        let dst = (((ft + y) * w + fl) * 4) as usize;
        rgba[dst..dst + n].copy_from_slice(&frame.buffer[src..src + n]);
    }
    Bitmap::from_rgba(w, h, rgba)
}

fn looks_like_svg(bytes: &[u8]) -> bool {
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(1024)]);
    head.contains("<svg")
}

/// Vẽ SVG ra điểm ảnh: gấp đôi cỡ khai báo cho Retina, icon nhỏ thì vẽ to lên cho rõ, tối đa `SVG_MAX_PX`.
fn render_svg(bytes: &[u8]) -> Decoded {
    let mut opt = resvg::usvg::Options::default();
    // Nạp font hệ thống một lần (chỉ khi file có chữ, nạp mất cả trăm ms).
    if String::from_utf8_lossy(bytes).contains("<text") {
        static FONTS: OnceLock<std::sync::Arc<resvg::usvg::fontdb::Database>> = OnceLock::new();
        opt.fontdb = FONTS
            .get_or_init(|| {
                let mut db = resvg::usvg::fontdb::Database::new();
                db.load_system_fonts();
                std::sync::Arc::new(db)
            })
            .clone();
    }
    let tree = resvg::usvg::Tree::from_data(bytes, &opt).ok()?;
    let size = tree.size();
    let (sw, sh) = (size.width().max(1.0), size.height().max(1.0));
    // Icon nhỏ (24×24…) hiện to tối thiểu 256 điểm ở cạnh dài, cho dễ nhìn.
    let natural_k = (256.0 / sw.max(sh)).max(1.0);
    let natural = (sw * natural_k, sh * natural_k);
    let k = (natural_k * 2.0).min(SVG_MAX_PX / sw.max(sh));
    let (pw, ph) = ((sw * k).round().max(1.0) as u32, (sh * k).round().max(1.0) as u32);
    let mut pixmap = resvg::tiny_skia::Pixmap::new(pw, ph)?;
    resvg::render(&tree, resvg::tiny_skia::Transform::from_scale(k, k), &mut pixmap.as_mut());
    // tiny-skia giữ màu đã nhân alpha; Bitmap cần màu chưa nhân.
    let rgba: Vec<u8> = pixmap
        .pixels()
        .iter()
        .flat_map(|px| {
            let c = px.demultiply();
            [c.red(), c.green(), c.blue(), c.alpha()]
        })
        .collect();
    Some((Bitmap::from_rgba(pw, ph, rgba)?, natural, (sw.round() as u32, sh.round() as u32)))
}

fn human_size(n: u64) -> String {
    match n {
        n if n < 1024 => format!("{n} B"),
        n if n < 1024 * 1024 => format!("{:.1} KB", n as f64 / 1024.0),
        n => format!("{:.1} MB", n as f64 / (1024.0 * 1024.0)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_images_by_extension() {
        assert!(is_image(Path::new("a/b/logo.PNG")));
        assert!(is_image(Path::new("icon.svg")));
        assert!(is_image(Path::new("photo.jpeg")));
        assert!(!is_image(Path::new("main.rs")));
        assert!(!is_image(Path::new("Makefile")));
    }

    #[test]
    fn fit_shrinks_but_never_enlarges() {
        assert_eq!(fit((100.0, 50.0), (1000.0, 1000.0), 0.0), (100.0, 50.0));
        assert_eq!(fit((2000.0, 1000.0), (1000.0, 1000.0), 0.0), (1000.0, 500.0));
    }

    #[test]
    fn renders_a_small_svg_icon() {
        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24"><rect width="24" height="24" fill="red"/></svg>"#;
        let (bmp, natural, dims) = render_svg(svg).unwrap();
        assert_eq!(dims, (24, 24));
        assert_eq!(natural, (256.0, 256.0));
        assert_eq!(bmp.size(), (512, 512));
    }
}
