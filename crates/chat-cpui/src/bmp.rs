//! Giải mã BMP / DIB (CPUI không có): dùng cho trình xem ảnh và để đổi ảnh BMP đính kèm sang PNG cho AI
//! (công cụ Read của Claude chỉ đọc được PNG, JPEG, GIF, WebP).

use std::path::{Path, PathBuf};

pub fn u16le(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

pub fn u32le(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// Điểm ảnh RGBA (trên xuống) của file BMP: 14 byte đầu file (vị trí điểm ảnh ở byte 10) rồi tới phần DIB.
pub fn bmp_rgba(bytes: &[u8]) -> Option<(usize, usize, Vec<u8>)> {
    if !bytes.starts_with(b"BM") {
        return None;
    }
    let at = u32le(bytes, 10)? as usize;
    dib_rgba(bytes.get(14..)?, Some(at.checked_sub(14)?), false)
}

/// File BMP → PNG (RGBA, bỏ alpha nếu đục hết).
pub fn bmp_to_png(bytes: &[u8]) -> Option<Vec<u8>> {
    let (w, h, rgba) = bmp_rgba(bytes)?;
    let bitmap = cpui::Bitmap::from_rgba(w as u32, h as u32, rgba)?;
    Some(cpui::ClipboardImage::from_bitmap(&bitmap)?.into_png())
}

/// Ảnh đính kèm cho AI: BMP thì ghi bản PNG vào `dir` rồi trả đường dẫn PNG, ảnh khác giữ nguyên.
/// `None`: BMP không giải mã / không ghi được.
pub fn attachable(path: &Path, dir: &Path) -> Option<PathBuf> {
    if !path.extension().is_some_and(|e| e.eq_ignore_ascii_case("bmp")) {
        return Some(path.to_path_buf());
    }
    let png = bmp_to_png(&std::fs::read(path).ok()?)?;
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or_default();
    let out = dir.join(format!("{stem}-{stamp:x}.png"));
    std::fs::create_dir_all(dir).and_then(|()| std::fs::write(&out, png)).ok()?;
    Some(out)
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

/// Điểm ảnh RGBA (trên xuống) của DIB (BITMAPINFOHEADER trở lên): (rộng, cao, điểm ảnh). 1 / 4 / 8 bit có bảng
/// màu, 16 / 24 / 32 bit, không nén hoặc theo mặt nạ bit (nén RLE thì bỏ). `pixels`: vị trí điểm ảnh trong `dib`
/// (BMP ghi sẵn), không có thì ngay sau bảng màu. `ico`: chiều cao gồm cả mặt nạ AND (bit 1 = trong suốt) nằm sau
/// phần điểm ảnh.
pub fn dib_rgba(dib: &[u8], pixels: Option<usize>, ico: bool) -> Option<(usize, usize, Vec<u8>)> {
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

#[cfg(test)]
mod tests {
    use super::*;

    /// BMP 24 bit 2×2: hàng dưới đỏ, xanh lá; hàng trên xanh dương, trắng.
    fn sample_bmp() -> Vec<u8> {
        let mut bmp = b"BM".to_vec();
        bmp.extend([0u8; 8]);
        bmp.extend(54u32.to_le_bytes());
        for v in [40u32, 2, 2] {
            bmp.extend(v.to_le_bytes());
        }
        bmp.extend(1u16.to_le_bytes());
        bmp.extend(24u16.to_le_bytes());
        bmp.extend([0u8; 24]);
        bmp.extend([0, 0, 255, 0, 255, 0, 0, 0]);
        bmp.extend([255, 0, 0, 255, 255, 255, 0, 0]);
        bmp
    }

    #[test]
    fn bmp_attachment_becomes_png() {
        let dir = std::env::temp_dir().join(format!("bp-bmp-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("shot.BMP");
        std::fs::write(&src, sample_bmp()).unwrap();
        let out = attachable(&src, &dir.join("att")).expect("converted");
        assert_eq!(out.extension().unwrap(), "png");
        assert!(out.file_name().unwrap().to_string_lossy().starts_with("shot-"));
        let png = std::fs::read(&out).unwrap();
        let b = cpui::Bitmap::from_png(&png).expect("valid png");
        assert_eq!(b.size(), (2, 2));
        // Ảnh khác giữ nguyên; BMP hỏng thì không đính kèm được.
        let p = dir.join("a.png");
        assert_eq!(attachable(&p, &dir).unwrap(), p);
        let bad = dir.join("bad.bmp");
        std::fs::write(&bad, b"BMxx").unwrap();
        assert!(attachable(&bad, &dir).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
