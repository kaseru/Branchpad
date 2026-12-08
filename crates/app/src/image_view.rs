//! Xem ảnh trong trình soạn: PNG, JPEG, WebP, GIF (khung đầu), SVG (vẽ ra điểm ảnh bằng `resvg`), BMP và ICO
//! (giải mã ở đây, CPUI không có).
//!
//! Ảnh vừa khung thì hiện đúng cỡ (1 điểm ảnh = 1 điểm logic), lớn hơn thì thu nhỏ cho vừa, giữ tỉ lệ.
//! Nền ô cờ để thấy phần trong suốt; thanh trạng thái ghi loại · kích thước · dung lượng.

use std::path::Path;
use std::sync::OnceLock;

use cpui::{Bitmap, Rect, Ui};

use crate::style;

/// Đuôi file mở bằng trình xem ảnh thay vì trình soạn chữ.
const EXTS: &[&str] = &["png", "jpg", "jpeg", "webp", "gif", "svg", "bmp", "ico"];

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
    } else if bytes.starts_with(b"BM") {
        ("BMP", raster(decode_bmp(bytes)))
    } else if bytes.starts_with(&[0, 0, 1, 0]) {
        ("ICO", raster(decode_ico(bytes)))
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

fn u16le(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn u32le(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// BMP: 14 byte đầu file (vị trí điểm ảnh ở byte 10) rồi tới phần DIB.
fn decode_bmp(bytes: &[u8]) -> Option<Bitmap> {
    let at = u32le(bytes, 10)? as usize;
    decode_dib(bytes.get(14..)?, Some(at.checked_sub(14)?), false)
}

/// ICO: lấy ảnh to nhất (rồi nhiều màu nhất); ảnh trong đó là PNG hoặc DIB kèm mặt nạ trong suốt.
fn decode_ico(bytes: &[u8]) -> Option<Bitmap> {
    let n = u16le(bytes, 4)? as usize;
    let entry = |i: usize| -> Option<(u32, u16, usize, usize)> {
        let e = bytes.get(6 + i * 16..6 + i * 16 + 16)?;
        let w = if e[0] == 0 { 256 } else { u32::from(e[0]) };
        Some((w, u16le(e, 6)?, u32le(e, 12)? as usize, u32le(e, 8)? as usize))
    };
    let (_, _, at, len) = (0..n).filter_map(entry).max_by_key(|&(w, bpp, ..)| (w, bpp))?;
    let data = bytes.get(at..at.checked_add(len)?)?;
    if data.starts_with(b"\x89PNG") { Bitmap::from_png(data).ok() } else { decode_dib(data, None, true) }
}

/// Giá trị 8 bit của kênh màu theo mặt nạ bit (BMP 16 / 32 bit).
fn channel(v: u32, mask: u32) -> u8 {
    if mask == 0 {
        return 0;
    }
    let shift = mask.trailing_zeros();
    let bits = (mask >> shift).count_ones();
    let x = (v & mask) >> shift;
    if bits >= 8 { (x >> (bits - 8)) as u8 } else { (x * 255 / ((1 << bits) - 1)) as u8 }
}

/// Giải mã DIB (BITMAPINFOHEADER trở lên): 1 / 4 / 8 bit có bảng màu, 16 / 24 / 32 bit, không nén hoặc theo mặt
/// nạ bit (nén RLE thì bỏ). `pixels`: vị trí điểm ảnh trong `dib` (BMP ghi sẵn), không có thì ngay sau bảng màu.
/// `ico`: chiều cao gồm cả mặt nạ AND (bit 1 = trong suốt) nằm sau phần điểm ảnh.
fn decode_dib(dib: &[u8], pixels: Option<usize>, ico: bool) -> Option<Bitmap> {
    let (w, h, rgba) = dib_rgba(dib, pixels, ico)?;
    Bitmap::from_rgba(w as u32, h as u32, rgba)
}

/// Điểm ảnh RGBA (trên xuống) của DIB: (rộng, cao, điểm ảnh).
fn dib_rgba(dib: &[u8], pixels: Option<usize>, ico: bool) -> Option<(usize, usize, Vec<u8>)> {
    let header = u32le(dib, 0)? as usize;
    let (w, h) = (u32le(dib, 4)? as i32, u32le(dib, 8)? as i32);
    let (bpp, comp) = (usize::from(u16le(dib, 14)?), u32le(dib, 16)?);
    if header < 40 || !matches!(comp, 0 | 3 | 6) {
        return None;
    }
    let (w, top_down) = (w.unsigned_abs() as usize, h < 0);
    let h = h.unsigned_abs() as usize / if ico { 2 } else { 1 };
    if w == 0 || h == 0 || w > 16384 || h > 16384 {
        return None;
    }
    let mut at = header;
    let mut masks: [u32; 4] = match bpp {
        16 => [0x7c00, 0x03e0, 0x001f, 0],
        _ => [0x00ff_0000, 0x0000_ff00, 0x0000_00ff, 0xff00_0000],
    };
    if comp != 0 {
        // Mặt nạ R, G, B (A) ngay sau phần đầu 40 byte, hoặc nằm trong phần đầu V4 / V5.
        let n = if header >= 56 || comp == 6 { 4 } else { 3 };
        for (k, m) in masks.iter_mut().enumerate() {
            *m = if k < n { u32le(dib, 40 + 4 * k)? } else { 0 };
        }
        if header == 40 {
            at += 4 * n;
        }
    }
    let colors = match u32le(dib, 32)? as usize {
        _ if bpp > 8 => 0,
        0 => 1 << bpp,
        c => c.min(256),
    };
    let pal = dib.get(at..at + colors * 4)?;
    let px = pixels.unwrap_or(at + colors * 4);
    let stride = (w * bpp).div_ceil(32) * 4;
    let mut rgba = vec![0u8; w * h * 4];
    let mut alpha = false;
    for y in 0..h {
        let src = if top_down { y } else { h - 1 - y };
        let row = dib.get(px + src * stride..px + (src + 1) * stride)?;
        for x in 0..w {
            let [r, g, b, a] = match bpp {
                1 | 4 | 8 => {
                    let bit = x * bpp;
                    let i = usize::from(row[bit / 8] >> (8 - bpp - bit % 8)) & ((1 << bpp) - 1);
                    let c = pal.get(i * 4..i * 4 + 3)?;
                    [c[2], c[1], c[0], 255]
                }
                24 => [row[x * 3 + 2], row[x * 3 + 1], row[x * 3], 255],
                16 | 32 => {
                    let v = if bpp == 16 { u32::from(u16le(row, x * 2)?) } else { u32le(row, x * 4)? };
                    [channel(v, masks[0]), channel(v, masks[1]), channel(v, masks[2]), if masks[3] == 0 { 255 } else { channel(v, masks[3]) }]
                }
                _ => return None,
            };
            alpha |= a != 0;
            rgba[(y * w + x) * 4..(y * w + x) * 4 + 4].copy_from_slice(&[r, g, b, a]);
        }
    }
    // 32 bit mà kênh alpha toàn 0: ảnh không dùng alpha (BMP cũ), coi là đục.
    if !alpha {
        rgba.iter_mut().skip(3).step_by(4).for_each(|a| *a = 255);
    }
    // ICO dưới 32 bit: mặt nạ AND quyết định điểm trong suốt.
    if ico && bpp < 32 {
        let (mstride, start) = (w.div_ceil(32) * 4, px + stride * h);
        for y in 0..h {
            let src = if top_down { y } else { h - 1 - y };
            let row = dib.get(start + src * mstride..start + (src + 1) * mstride)?;
            for x in 0..w {
                if row[x / 8] >> (7 - x % 8) & 1 == 1 {
                    rgba[(y * w + x) * 4 + 3] = 0;
                }
            }
        }
    }
    Some((w, h, rgba))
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

    /// BMP 24 bit 2×2 (dưới lên, hàng đệm 4 byte) và ICO 8 bit có bảng màu + mặt nạ trong suốt, ICO chứa PNG.
    #[test]
    fn decodes_bmp_and_ico() {
        let dib_header = |w: i32, h: i32, bpp: u16, colors: u32| {
            let mut d = Vec::new();
            for v in [40u32, w as u32, h as u32] {
                d.extend(v.to_le_bytes());
            }
            d.extend(1u16.to_le_bytes());
            d.extend(bpp.to_le_bytes());
            d.extend([0u8; 16]);
            d.extend(colors.to_le_bytes());
            d.extend(0u32.to_le_bytes());
            d
        };
        // Hàng dưới: đỏ, xanh lá; hàng trên: xanh dương, trắng.
        let mut bmp = b"BM".to_vec();
        bmp.extend([0u8; 8]);
        bmp.extend(54u32.to_le_bytes());
        bmp.extend(dib_header(2, 2, 24, 0));
        bmp.extend([0, 0, 255, 0, 255, 0, 0, 0]);
        bmp.extend([255, 0, 0, 255, 255, 255, 0, 0]);
        let (kind, decoded) = decode(&bmp);
        let (b, _, dims) = decoded.expect("bmp decodes");
        assert_eq!((kind, dims), ("BMP", (2, 2)));
        assert_eq!(b.size(), (2, 2));
        let (_, _, px) = dib_rgba(&bmp[14..], Some(40), false).unwrap();
        assert_eq!(px, [0, 0, 255, 255, 255, 255, 255, 255, 255, 0, 0, 255, 0, 255, 0, 255]);
        // ICO 8 bit 1×1 màu xanh, mặt nạ trong suốt.
        let mut dib = dib_header(1, 2, 8, 1);
        dib.extend([255, 0, 0, 0]);
        dib.extend([0, 0, 0, 0]);
        dib.extend([0x80, 0, 0, 0]);
        let mut ico = vec![0, 0, 1, 0, 1, 0, 1, 1, 1, 0, 1, 0, 8, 0];
        ico.extend((dib.len() as u32).to_le_bytes());
        ico.extend(22u32.to_le_bytes());
        ico.extend(&dib);
        let (kind, decoded) = decode(&ico);
        assert_eq!(kind, "ICO");
        assert_eq!(decoded.expect("ico decodes").2, (1, 1));
        assert_eq!(dib_rgba(&dib, None, true).unwrap().2, [0, 0, 255, 0], "blue, transparent by the AND mask");
        let png = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/icon/icon.png")).unwrap();
        let mut ico = vec![0, 0, 1, 0, 1, 0, 0, 0, 0, 0, 1, 0, 32, 0];
        ico.extend((png.len() as u32).to_le_bytes());
        ico.extend(22u32.to_le_bytes());
        ico.extend(&png);
        assert!(decode(&ico).1.is_some(), "ico with png");
        assert!(is_image(Path::new("favicon.ico")) && is_image(Path::new("a.BMP")));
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
