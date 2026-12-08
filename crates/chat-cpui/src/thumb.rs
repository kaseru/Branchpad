//! Ảnh thu nhỏ của ảnh đính kèm (giống bản GPUI: ô 72×56, cắt giữa cho kín ô).
//!
//! CPUI không có `object-fit: cover` nên tự cắt phần giữa đúng tỉ lệ ô rồi thu nhỏ (lấy trung
//! bình từng khối điểm ảnh). Ảnh nhỏ lại còn gấp đôi cỡ ô cho màn Retina, giữ trong bộ nhớ ít.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use cpui::Bitmap;

/// Cỡ ô thu nhỏ (điểm logic).
pub const W: f32 = 72.0;
pub const H: f32 = 56.0;

/// Bộ nhớ đệm ảnh thu nhỏ theo (đường dẫn, cỡ ô). `None`: không đọc / giải mã được (hiện thẻ tên file).
#[derive(Default)]
pub struct Thumbs(HashMap<(PathBuf, u32, u32), Option<Bitmap>>);

impl Thumbs {
    /// Ảnh thu nhỏ cỡ ô soạn (72×56).
    pub fn get(&mut self, path: &Path) -> Option<&Bitmap> {
        self.get_sized(path, W, H)
    }

    /// Ảnh thu nhỏ cắt giữa cho kín ô `w × h` (điểm logic).
    pub fn get_sized(&mut self, path: &Path, w: f32, h: f32) -> Option<&Bitmap> {
        let (pw, ph) = ((w * 2.0) as u32, (h * 2.0) as u32);
        self.0.entry((path.to_path_buf(), pw, ph)).or_insert_with(|| load(path, pw, ph)).as_ref()
    }

    /// Bỏ ảnh không còn đính kèm.
    pub fn retain(&mut self, keep: &[PathBuf]) {
        self.0.retain(|(p, ..), _| keep.contains(p));
    }
}

fn load(path: &Path, w: u32, h: u32) -> Option<Bitmap> {
    let bytes = std::fs::read(path).ok()?;
    let full = decode(&bytes)?;
    cover(&full, w, h)
}

fn decode(bytes: &[u8]) -> Option<Bitmap> {
    if bytes.starts_with(b"\x89PNG") {
        Bitmap::from_png(bytes).ok()
    } else if bytes.starts_with(&[0xff, 0xd8]) {
        Bitmap::from_jpeg(bytes).ok()
    } else if bytes.len() > 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Bitmap::from_webp(bytes).ok()
    } else {
        None
    }
}

/// Cắt phần giữa `src` theo tỉ lệ `tw:th` rồi thu nhỏ về `tw × th` (không phóng to ảnh nhỏ hơn).
fn cover(src: &Bitmap, tw: u32, th: u32) -> Option<Bitmap> {
    let (sw, sh) = src.size();
    if sw == 0 || sh == 0 {
        return None;
    }
    // Vùng cắt lớn nhất đúng tỉ lệ ô.
    let (cw, ch) = if sw as u64 * th as u64 > sh as u64 * tw as u64 {
        ((sh as u64 * tw as u64 / th as u64).max(1) as u32, sh)
    } else {
        (sw, (sw as u64 * th as u64 / tw as u64).max(1) as u32)
    };
    let (x0, y0) = ((sw - cw) / 2, (sh - ch) / 2);
    let (ow, oh) = (tw.min(cw), th.min(ch));
    let px = src.rgba();
    let mut out = vec![0u8; (ow * oh * 4) as usize];
    for oy in 0..oh {
        let (ya, yb) = (y0 + oy * ch / oh, (y0 + (oy + 1) * ch / oh).max(y0 + oy * ch / oh + 1));
        for ox in 0..ow {
            let (xa, xb) = (x0 + ox * cw / ow, (x0 + (ox + 1) * cw / ow).max(x0 + ox * cw / ow + 1));
            let mut sum = [0u64; 4];
            for y in ya..yb {
                for x in xa..xb {
                    let i = ((y * sw + x) * 4) as usize;
                    for k in 0..4 {
                        sum[k] += px[i + k] as u64;
                    }
                }
            }
            let n = ((yb - ya) * (xb - xa)) as u64;
            let o = ((oy * ow + ox) * 4) as usize;
            for k in 0..4 {
                out[o + k] = (sum[k] / n) as u8;
            }
        }
    }
    Bitmap::from_rgba(ow, oh, out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cover_crops_the_middle_to_the_cell_ratio() {
        // 8×2: nửa trái đỏ, nửa phải xanh; ô 2×2 lấy phần giữa (cột 3..5) -> trái đỏ, phải xanh.
        let mut rgba = Vec::new();
        for _ in 0..2 {
            for x in 0..8 {
                rgba.extend_from_slice(if x < 4 { &[255, 0, 0, 255] } else { &[0, 0, 255, 255] });
            }
        }
        let src = Bitmap::from_rgba(8, 2, rgba).unwrap();
        let t = cover(&src, 2, 2).unwrap();
        assert_eq!(t.size(), (2, 2));
        assert_eq!(&t.rgba()[0..4], &[255, 0, 0, 255]);
        assert_eq!(&t.rgba()[4..8], &[0, 0, 255, 255]);
    }
}
