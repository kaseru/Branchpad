//! Xem file nhị phân trong trình soạn (chỉ đọc): mỗi hàng là vị trí · các byte dạng hex · chữ ASCII.

use std::cell::Cell;

use cpui::{Sizing, Ui};

use crate::style::{self, Pal};
use crate::widgets::text_v;

pub struct HexView {
    bytes: Vec<u8>,
    /// Bề rộng khung xem ở khung hình trước: hẹp thì mỗi hàng 8 byte thay cho 16.
    width: Cell<f32>,
}

impl HexView {
    pub fn new(bytes: Vec<u8>) -> Self {
        Self { bytes, width: Cell::new(0.0) }
    }

    /// Dòng thanh trạng thái: "Binary · 34.5 KB".
    pub fn status(&self) -> String {
        format!("{} · {}", crate::t!("editor.hex.binary"), crate::image_view::human_size(self.bytes.len() as u64))
    }

    pub fn show(&self, ui: &mut Ui<'_>, p: &Pal, size: f32) {
        let f = style::mono(size);
        let lh = (size * 1.5).round();
        let cw = ui.font_system().measure(f, "0000000000") / 10.0;
        // Số ký tự một hàng: vị trí (8) + 2 cách, hex "xx " mỗi byte + 1 cách ở giữa, 1 cách, ASCII; lề 12 hai bên.
        let need = |per: usize| (10 + per * 3 + 2 + per) as f32 * cw + 24.0;
        let w = self.width.get();
        let per = if w > 0.0 && w < need(16) { 8 } else { 16 };
        let r = ui.list(self.bytes.len().div_ceil(per)).row_height(lh).fill().show(|ui, i| {
            let at = i * per;
            let (hex, ascii) = row(&self.bytes[at..(at + per).min(self.bytes.len())], per);
            ui.canvas(Sizing::FILL, lh).paint(|pt| {
                let h = pt.size().1;
                text_v(pt, f, 12.0, h, &format!("{at:08x}"), p.muted);
                text_v(pt, f, 12.0 + 10.0 * cw, h, &hex, p.fg);
                text_v(pt, f, 12.0 + (12 + per * 3) as f32 * cw, h, &ascii, p.muted);
            });
        });
        let now = r.rect().w;
        if now != w {
            self.width.set(now);
            ui.request_repaint();
        }
    }
}

/// Một hàng: (hex, cách thêm một ô ở giữa; ASCII, byte không in được là dấu chấm).
fn row(bytes: &[u8], per: usize) -> (String, String) {
    let mut hex = String::with_capacity(per * 3 + 1);
    for (i, b) in bytes.iter().enumerate() {
        if i == per / 2 {
            hex.push(' ');
        }
        hex.push_str(&format!("{b:02x} "));
    }
    let ascii = bytes.iter().map(|&b| if b == b' ' || b.is_ascii_graphic() { b as char } else { '.' }).collect();
    (hex, ascii)
}

#[cfg(test)]
mod tests {
    #[test]
    fn formats_a_row() {
        let (hex, ascii) = super::row(&[0, 0x41, 0xff, 0x20, 0x7a], 8);
        assert_eq!(hex, "00 41 ff 20  7a ");
        assert_eq!(ascii, ".A. z");
    }
}
