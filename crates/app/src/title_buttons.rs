//! Nút cửa sổ (đóng / thu nhỏ / phóng to) trên thanh tab repo cho Linux, như Chrome: cửa sổ không có
//! thanh tiêu đề hệ thống nên app tự vẽ, theo thứ tự và phía trong cài đặt GNOME
//! `org.gnome.desktop.wm.preferences button-layout` (ví dụ `close:` = chỉ nút đóng, bên trái).

use std::sync::OnceLock;

use cpui::{Color, Rect, Ui};

use crate::style::{self, BAR_H};
use crate::t;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TitleButton {
    Close,
    Minimize,
    Maximize,
}

/// Nút bên trái và bên phải thanh tab.
#[derive(Default, PartialEq, Debug)]
pub struct Layout {
    pub left: Vec<TitleButton>,
    pub right: Vec<TitleButton>,
}

/// Bố cục nút của hệ thống (đọc một lần). Không phải Linux: không có nút (macOS dùng nút của hệ thống).
pub fn layout() -> &'static Layout {
    static LAYOUT: OnceLock<Layout> = OnceLock::new();
    LAYOUT.get_or_init(|| {
        if !cfg!(target_os = "linux") {
            return Layout::default();
        }
        let out = std::process::Command::new("gsettings")
            .args(["get", "org.gnome.desktop.wm.preferences", "button-layout"])
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned());
        // Không đọc được (không phải GNOME…): như Chrome mặc định, ba nút bên phải.
        out.as_deref().map(parse).unwrap_or_else(|| parse(":minimize,maximize,close"))
    })
}

/// `'appmenu:minimize,maximize,close'` → nút mỗi bên; bỏ qua nút app không có (appmenu, spacer…).
pub fn parse(s: &str) -> Layout {
    let s = s.trim().trim_matches('\'');
    let (l, r) = s.split_once(':').unwrap_or(("", s));
    let side = |part: &str| {
        part.split(',')
            .filter_map(|n| match n.trim() {
                "close" => Some(TitleButton::Close),
                "minimize" => Some(TitleButton::Minimize),
                "maximize" => Some(TitleButton::Maximize),
                _ => None,
            })
            .collect()
    };
    Layout { left: side(l), right: side(r) }
}

/// Bề rộng một nút.
const W: f32 = 30.0;

/// Vẽ dãy nút; trả về nút vừa bấm. `hover` là nút đang trỏ chuột ở khung trước (cập nhật tại đây).
pub fn row(ui: &mut Ui<'_>, buttons: &[TitleButton], hover: &mut Option<TitleButton>) -> Option<TitleButton> {
    let p = style::pal(ui);
    let maximized = ui.window_maximized();
    let mut clicked = None;
    let mut now = None;
    for &b in buttons {
        let hot = *hover == Some(b);
        let r = ui.key(("title-button", b as u8), |ui| {
            ui.canvas(W, BAR_H).paint(|pt| {
                let (w, h) = pt.size();
                let (cx, cy) = (w / 2.0, h / 2.0);
                let rad = 8.0;
                let disc = Rect::new(cx - rad, cy - rad, rad * 2.0, rad * 2.0);
                let glyph;
                match b {
                    TitleButton::Close => {
                        // Như nút đóng của Chrome / Yaru: chấm đỏ, trỏ chuột vào thì hiện dấu ×.
                        let red = if hot { 0xd93a2e } else { 0xf0473b };
                        pt.rounded(disc, rad, Color::hex(red));
                        glyph = hot.then_some(Color::hex(0xffffff));
                    }
                    _ => {
                        pt.rounded(disc, rad, if hot { p.active } else { p.hover });
                        glyph = Some(p.fg);
                    }
                }
                let Some(c) = glyph else { return };
                let s = 3.5;
                match b {
                    TitleButton::Close => {
                        pt.line((cx - s, cy - s), (cx + s, cy + s), 1.5, c);
                        pt.line((cx - s, cy + s), (cx + s, cy - s), 1.5, c);
                    }
                    TitleButton::Minimize => pt.line((cx - s, cy), (cx + s, cy), 1.5, c),
                    TitleButton::Maximize if maximized => {
                        // Khôi phục: hai ô chồng nhau.
                        let o = 1.5;
                        square(pt, cx - s + o, cy - s, 2.0 * s - o, c);
                        pt.rect(Rect::new(cx - s, cy - s + o, 2.0 * s - o, 2.0 * s - o), if hot { p.active } else { p.hover });
                        square(pt, cx - s, cy - s + o, 2.0 * s - o, c);
                    }
                    TitleButton::Maximize => square(pt, cx - s, cy - s, 2.0 * s, c),
                }
            })
        });
        if r.hovered() {
            now = Some(b);
        }
        if r.clicked() {
            clicked = Some(b);
        }
        let tip = match b {
            TitleButton::Close => t!("workspace.window.close"),
            TitleButton::Minimize => t!("workspace.window.minimize"),
            TitleButton::Maximize if maximized => t!("workspace.window.restore"),
            TitleButton::Maximize => t!("workspace.window.maximize"),
        };
        ui.tooltip(&r, tip);
    }
    if now.is_some() || hover.is_some_and(|h| buttons.contains(&h)) {
        if *hover != now {
            *hover = now;
            ui.request_repaint();
        }
    }
    clicked
}

/// Viền ô vuông cạnh `size` từ góc (`x`, `y`).
fn square(pt: &mut cpui::Painter<'_>, x: f32, y: f32, size: f32, c: Color) {
    let lw = 1.2;
    pt.rect(Rect::new(x, y, size, lw), c);
    pt.rect(Rect::new(x, y + size - lw, size, lw), c);
    pt.rect(Rect::new(x, y, lw, size), c);
    pt.rect(Rect::new(x + size - lw, y, lw, size), c);
}

#[cfg(test)]
mod tests {
    use super::*;
    use TitleButton::*;

    #[test]
    fn parses_gnome_button_layout() {
        assert_eq!(parse("'close:'\n"), Layout { left: vec![Close], right: vec![] });
        assert_eq!(parse("'appmenu:minimize,maximize,close'"), Layout { left: vec![], right: vec![Minimize, Maximize, Close] });
        assert_eq!(parse("close,minimize,maximize:icon"), Layout { left: vec![Close, Minimize, Maximize], right: vec![] });
    }
}
