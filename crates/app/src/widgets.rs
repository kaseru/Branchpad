//! Dòng danh sách vẽ bằng canvas, giống `list_row` của bản GPUI: cao 25, bo 4, hover nền nhạt, dòng chọn nền
//! đậm chữ trắng; nút trong dòng xác định bằng vị trí chuột. Nhanh với danh sách dài (chỉ dựng dòng đang thấy).

use std::cell::Cell;
use std::hash::{Hash, Hasher};

use cpui::{Color, Font, IconName, Painter, Rect, Response, Sizing, Ui};

use crate::style::{Pal, SM, XS};

thread_local! {
    /// Dòng đang có chuột (chỉ một dòng trong cả cửa sổ).
    static HOVER: Cell<u64> = const { Cell::new(0) };
}

pub fn key_of(k: impl Hash) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    k.hash(&mut h);
    h.finish() | 1
}

pub struct Row {
    pub r: Response,
    /// Vị trí x của chuột trong dòng (khi bấm).
    pub x: f32,
    pub w: f32,
}

impl Row {
    pub fn clicked(&self) -> bool {
        self.r.clicked()
    }
    pub fn double_clicked(&self) -> bool {
        self.r.double_clicked()
    }
    /// Bấm vào ô rộng `w` cách mép phải `right` (nút trong dòng).
    pub fn hit_right(&self, right: f32, w: f32) -> bool {
        let x0 = self.w - right - w;
        self.r.clicked() && self.x >= x0 && self.x <= x0 + w
    }
}

/// Màu chữ chính / phụ của một dòng (dòng chọn ở theme tối: chữ trắng).
pub fn row_colors(p: &Pal, selected: bool) -> (Color, Color) {
    if selected && p.dark {
        (p.on_primary, p.on_primary.alpha(0.85))
    } else {
        (p.fg, p.muted)
    }
}

/// Một dòng: `draw(painter, hovered)` vẽ nội dung, nền hover / chọn vẽ sẵn.
pub fn row(ui: &mut Ui<'_>, key: impl Hash, h: f32, selected: bool, p: &Pal, draw: impl FnOnce(&mut Painter<'_>, bool)) -> Row {
    let k = key_of(key);
    let hovered = HOVER.with(|c| c.get() == k);
    let (bg_sel, bg_hover) = (p.active, p.hover);
    let r = ui.canvas(Sizing::FILL, h).paint(|pt| {
        let (w, h) = pt.size();
        if selected {
            pt.rounded(Rect::new(0.0, 0.0, w, h), 4.0, bg_sel);
        } else if hovered {
            pt.rounded(Rect::new(0.0, 0.0, w, h), 4.0, bg_hover);
        }
        draw(pt, hovered);
    });
    HOVER.with(|c| {
        if r.hovered() {
            c.set(k);
        } else if c.get() == k {
            c.set(0);
        }
    });
    let rect = r.rect();
    let x = ui.input().pointer.map_or(-1.0, |(px, _)| px - rect.x);
    Row { r, x, w: rect.w }
}

/// Chữ cắt cho vừa `max` px, thêm "…".
pub fn fit(p: &Painter<'_>, font: Font, text: &str, max: f32) -> String {
    // Vừa chỗ thì giữ nguyên, kể cả chỗ hẹp (tên repo một chữ như "b" trước bị mất hẳn).
    if p.measure(font, text) <= max {
        return text.to_string();
    }
    if max <= 8.0 {
        return String::new();
    }
    let ell = p.measure(font, "…");
    let mut end = text.len();
    while end > 0 && p.measure(font, &text[..end]) + ell > max {
        end = text[..end].char_indices().next_back().map_or(0, |(i, _)| i);
    }
    format!("{}…", &text[..end])
}

/// Chữ dòng (14) và chữ nhỏ (12).
pub fn font() -> Font {
    Font::ui(SM)
}
pub fn font_xs() -> Font {
    Font::ui(XS)
}
pub fn mono_xs() -> Font {
    Font::mono(XS)
}

/// Vẽ chữ căn giữa theo chiều dọc dòng cao `h`.
pub fn text_v(p: &mut Painter<'_>, font: Font, x: f32, h: f32, text: &str, color: Color) {
    p.text(font, (x, (h - font.size * 1.25) / 2.0), text, color);
}

/// Icon `size` căn giữa dọc.
pub fn icon_v(p: &mut Painter<'_>, name: IconName, x: f32, h: f32, size: f32, color: Color) {
    p.icon(name, Rect::new(x, (h - size) / 2.0, size, size), color);
}

/// Bề ngang vùng bấm nút đóng tab tính từ mép phải (rộng hơn ô vẽ một chút cho dễ trúng).
pub const CLOSE_HIT: f32 = 30.0;

/// Nút đóng tab: ô 20×20 cách mép phải `right`, icon × 14 px (trước là chữ "×" cỡ XS, bé khó thấy khó bấm).
/// Chuột đang ở nút: nền nhạt và × đậm màu chữ; `dirty` mà chuột không ở nút: chấm tròn báo chưa lưu.
pub fn tab_close(p: &mut Painter<'_>, right: f32, h: f32, hover: bool, dirty: bool, fg: Color, muted: Color) {
    let (w, _) = p.size();
    let x = w - right - 20.0;
    if dirty && !hover {
        p.rounded(Rect::new(x + 6.0, (h - 8.0) / 2.0, 8.0, 8.0), 4.0, muted);
        return;
    }
    if hover {
        p.rounded(Rect::new(x, (h - 20.0) / 2.0, 20.0, 20.0), 4.0, fg.alpha(0.12));
    }
    p.icon(IconName::Close, Rect::new(x + 3.0, (h - 14.0) / 2.0, 14.0, 14.0), if hover { fg } else { muted });
}

/// Nút icon nhỏ (20×20) vẽ trong dòng, cách mép phải `right`; hover thì nền nhạt.
pub fn row_button(p: &mut Painter<'_>, name: IconName, right: f32, h: f32, color: Color, hover_bg: Option<Color>) {
    let (w, _) = p.size();
    let x = w - right - 20.0;
    if let Some(bg) = hover_bg {
        p.rounded(Rect::new(x, (h - 20.0) / 2.0, 20.0, 20.0), 4.0, bg);
    }
    p.icon(name, Rect::new(x + 3.0, (h - 14.0) / 2.0, 14.0, 14.0), color);
}

