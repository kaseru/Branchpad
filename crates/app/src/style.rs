//! Giao diện giống bản GPUI: bảng màu các theme (`crates/app/src/ui.rs`), cỡ chữ, chiều cao dòng, icon theo
//! loại file. Bảng màu có thêm vài ô CPUI không có (thanh tab, dòng đang chọn…), lấy qua [`pal`].

use cpui::{Color, IconName, Theme, Ui};

/// Chiều cao dòng danh sách (bản GPUI: `ROW_H` = 25).
pub const ROW_H: f32 = 25.0;

/// Chiều cao dòng theo cài đặt "Mật độ dòng" (Compact 22 / Standard 26 / Relaxed 30), lưu dạng bit của `f32`.
static ROW: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0x41d0_0000); // 26.0

/// Chiều cao dòng của các danh sách ở cột trái (cây nhánh, thay đổi, kết quả tìm…) theo cài đặt.
pub fn row_h() -> f32 {
    f32::from_bits(ROW.load(std::sync::atomic::Ordering::Relaxed))
}

/// Đặt chiều cao dòng (cài đặt `row_height`), giữ trong khoảng dùng được.
pub fn set_row_h(h: f32) {
    ROW.store(h.clamp(18.0, 40.0).to_bits(), std::sync::atomic::Ordering::Relaxed);
}
/// Chiều cao thanh tab repo / thanh công cụ.
pub const BAR_H: f32 = 38.0;
/// Chữ nhỏ (`text_xs`) và chữ dòng (`text_sm`) của bản GPUI.
pub const XS: f32 = 12.0;
pub const SM: f32 = 14.0;

#[derive(Clone, Copy, Debug)]
pub struct Pal {
    pub dark: bool,
    pub bg: Color,
    /// Thẻ / panel (`secondary` của bản GPUI).
    pub card: Color,
    pub border: Color,
    pub primary: Color,
    /// Chữ trên nền `primary` / dòng đang chọn.
    pub on_primary: Color,
    pub fg: Color,
    pub muted: Color,
    pub hover: Color,
    pub active: Color,
    pub tab_bar: Color,
    pub tab_active: Color,
    pub success: Color,
    pub danger: Color,
    pub warning: Color,
    pub info: Color,
}

const fn hex(v: u32) -> Color {
    Color::hex(v)
}

const SUCCESS: u32 = 0x22c55e;
const DANGER: u32 = 0xef4444;
const WARNING: u32 = 0xeab308;
const INFO: u32 = 0x0ea5e9;

/// (id, tối?, bg, card, border, primary, fg, muted, hover, active, tab_bar, tab_active).
const PRESETS: &[(&str, bool, [u32; 10])] = &[
    ("modern-dark", true, [0x18181a, 0x28282d, 0x3a3a40, 0x007aff, 0xf5f5f7, 0x8e8e93, 0x262629, 0x0062e3, 0x131315, 0x222225]),
    ("one-dark", true, [0x282c34, 0x21252b, 0x1e2227, 0x61afef, 0xabb2bf, 0x6b7280, 0x2c313a, 0x3e4451, 0x21252b, 0x282c34]),
    ("nord", true, [0x2e3440, 0x3b4252, 0x4c566a, 0x88c0d0, 0xeceff4, 0xd8dee9, 0x3b4252, 0x434c5e, 0x252a34, 0x3b4252]),
    ("tokyo-night", true, [0x1a1b26, 0x24283b, 0x2f3549, 0x7aa2f7, 0xc0caf5, 0x565f89, 0x24283b, 0x33384f, 0x16161e, 0x24283b]),
    ("modern-light", false, [0xffffff, 0xf8fafc, 0xe2e8f0, 0x2563eb, 0x0f172a, 0x64748b, 0xf1f5f9, 0xe2e8f0, 0xf8fafc, 0xffffff]),
    ("warm-paper", false, [0xfbf8f3, 0xf3ede2, 0xe3dac9, 0xb45309, 0x292524, 0x78716c, 0xf3ede2, 0xe7ded0, 0xeee7dc, 0xfbf8f3]),
];

fn preset(dark: bool, c: [u32; 10]) -> Pal {
    let [bg, card, border, primary, fg, muted, hover, active, tab_bar, tab_active] = c;
    // Theme sáng có dòng chọn nhạt: chữ giữ màu thường; theme tối dòng chọn đậm: chữ trắng.
    let light_active = !dark;
    Pal {
        dark,
        bg: hex(bg),
        card: hex(card),
        border: hex(border),
        primary: hex(primary),
        on_primary: hex(0xffffff),
        fg: hex(fg),
        muted: hex(muted),
        hover: hex(hover),
        active: if light_active { hex(primary).alpha(0.16) } else { hex(active) },
        tab_bar: hex(tab_bar),
        tab_active: hex(tab_active),
        success: hex(SUCCESS),
        danger: hex(DANGER),
        warning: hex(WARNING),
        info: hex(INFO),
    }
}

/// "system": theme shadcn mặc định (bảng màu cũ của bản GPUI), theo sáng/tối của macOS.
fn system(dark: bool) -> Pal {
    if dark {
        Pal {
            dark,
            bg: hex(0x0a0a0a),
            card: hex(0x171717),
            border: hex(0x262626),
            primary: hex(0x3b82f6),
            on_primary: hex(0xffffff),
            fg: hex(0xfafafa),
            muted: hex(0x8a8a8a),
            hover: hex(0x262626),
            active: hex(0x1e40af).alpha(0.55),
            tab_bar: hex(0x171717),
            tab_active: hex(0x0a0a0a),
            success: hex(SUCCESS),
            danger: hex(DANGER),
            warning: hex(WARNING),
            info: hex(INFO),
        }
    } else {
        Pal {
            dark,
            bg: hex(0xffffff),
            card: hex(0xf5f5f5),
            border: hex(0xe5e5e5),
            primary: hex(0x2563eb),
            on_primary: hex(0xffffff),
            fg: hex(0x0a0a0a),
            muted: hex(0x737373),
            hover: hex(0xf5f5f5),
            active: hex(0xbfdbfe).alpha(0.6),
            tab_bar: hex(0xf5f5f5),
            tab_active: hex(0xffffff),
            success: hex(SUCCESS),
            danger: hex(DANGER),
            warning: hex(WARNING),
            info: hex(INFO),
        }
    }
}

/// Bảng màu (sáng, tối) của theme `id` trong cài đặt. Theme có sẵn thì cả hai là một.
pub fn palettes(id: &str) -> (Pal, Pal) {
    match PRESETS.iter().find(|(name, ..)| *name == id) {
        Some((_, dark, c)) => {
            let p = preset(*dark, *c);
            (p, p)
        }
        None => (system(false), system(true)),
    }
}

/// Theme CPUI dựng từ bảng màu, cỡ chữ giao diện `font` (cài đặt `ui_font_size`).
pub fn theme(p: &Pal, font: f32) -> Theme {
    let mut t = if p.dark { Theme::dark() } else { Theme::light() };
    t.background = p.bg;
    t.foreground = p.fg;
    t.surface = p.card;
    t.muted = p.hover;
    t.muted_foreground = p.muted;
    t.border = p.border;
    t.border_strong = p.border.mix(p.fg, 0.15);
    t.accent = p.primary;
    t.accent_hover = p.primary.mix(hex(0xffffff), 0.1);
    t.accent_active = p.primary.mix(hex(0x000000), 0.1);
    t.accent_foreground = p.on_primary;
    t.secondary = p.card;
    t.secondary_foreground = p.fg;
    t.success = p.success;
    t.danger = p.danger;
    t.danger_hover = p.danger.mix(hex(0xffffff), 0.1);
    t.danger_active = p.danger.mix(hex(0x000000), 0.1);
    t.warning = p.warning;
    t.ring = p.primary;
    t.selection = p.primary.alpha(0.35);
    // Bản GPUI: chữ thân = ui_font_size, chữ dòng 14, chữ nhỏ 12, bo góc 4 / 6 / 8, dòng 25.
    t.font_size = (font - 1.0).max(12.0);
    t.font_size_sm = XS;
    t.radius_sm = 4.0;
    t.radius = 6.0;
    t.radius_lg = 8.0;
    t.control_height_sm = 24.0;
    t.control_height = 28.0;
    t.row_height = ROW_H;
    t
}

/// Theme đang dùng (đổi được trong Cài đặt lúc đang chạy): id và bảng màu (sáng, tối).
static CURRENT: std::sync::RwLock<Option<(String, Pal, Pal)>> = std::sync::RwLock::new(None);

/// Chọn theme `id`; trả về bảng màu (sáng, tối) để dựng theme CPUI.
pub fn init(id: &str) -> (Pal, Pal) {
    let (light, dark) = palettes(id);
    if let Ok(mut c) = CURRENT.write() {
        *c = Some((id.to_string(), light, dark));
    }
    (light, dark)
}

/// Theme trong cài đặt (cho bảng màu cú pháp).
pub fn theme_id() -> String {
    CURRENT.read().ok().and_then(|c| c.as_ref().map(|c| c.0.clone())).unwrap_or_else(|| "system".into())
}

/// Bảng màu đang hiện (theo sáng / tối của theme cửa sổ).
pub fn pal(ui: &Ui<'_>) -> Pal {
    let (light, dark) = CURRENT.read().ok().and_then(|c| c.as_ref().map(|c| (c.1, c.2))).unwrap_or_else(|| palettes("system"));
    if ui.theme().is_dark() { dark } else { light }
}

/// Các theme trong Cài đặt: (id, khoá chữ tên, khoá chữ mô tả).
pub const THEMES: &[(&str, &str, &str)] = &[
    ("system", "settings.theme.system", "settings.theme.system_desc"),
    ("modern-dark", "settings.theme.modern_dark", "settings.theme.modern_dark_desc"),
    ("one-dark", "settings.theme.one_dark", "settings.theme.one_dark_desc"),
    ("nord", "settings.theme.nord", "settings.theme.nord_desc"),
    ("tokyo-night", "settings.theme.tokyo_night", "settings.theme.tokyo_night_desc"),
    ("modern-light", "settings.theme.modern_light", "settings.theme.modern_light_desc"),
    ("warm-paper", "settings.theme.warm_paper", "settings.theme.warm_paper_desc"),
];

/// Màu làn đồ thị thứ `i`: `hsla(hue, 0.65, 0.52)` như bản GPUI.
pub fn lane_color(i: usize) -> Color {
    const HUES: [f32; 8] = [209.0, 119.0, 29.0, 299.0, 0.0, 180.0, 54.0, 252.0];
    hsl(HUES[i % HUES.len()], 0.65, 0.52)
}

pub fn hsl(h: f32, s: f32, l: f32) -> Color {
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
    hex((to(r) << 16) | (to(g) << 8) | to(b))
}

/// Màu theo chữ trạng thái git (bản GPUI `ui.rs:25`): A ? thêm, D xoá, R C info, còn lại vàng.
pub fn status_color(mark: char, p: &Pal) -> Color {
    match mark {
        'A' | '?' => p.success,
        'D' => p.danger,
        'R' | 'C' => p.info,
        _ => p.warning,
    }
}

/// Icon và màu theo tên file (bản GPUI `icons.rs`).
pub fn file_icon(name: &str) -> (IconName, Color) {
    let lower = name.to_ascii_lowercase();
    let ext = lower.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
    let c = |h: f32| hsl(h, 0.55, 0.58);
    let gray = hex(0x999999);
    match (lower.as_str(), ext) {
        (_, "lock") | ("package-lock.json", _) => (IconName::FileLock, c(0.0)),
        (_, "rb") | ("gemfile" | "podfile", _) => (IconName::FileCode, c(0.0)),
        (_, "gradle" | "kts" | "groovy") => (IconName::FileCode, c(162.0)),
        (_, "rs") => (IconName::FileCode, c(18.0)),
        (_, "js" | "jsx" | "mjs" | "cjs") => (IconName::FileCode, c(50.0)),
        (_, "ts" | "tsx") => (IconName::FileCode, c(216.0)),
        (_, "py") => (IconName::FileCode, c(108.0)),
        (_, "go") => (IconName::FileCode, c(180.0)),
        (_, "java" | "kt" | "swift" | "m" | "mm" | "c" | "h" | "cpp" | "hpp" | "cs") => (IconName::FileCode, c(29.0)),
        (_, "html" | "vue" | "xml" | "svg") => (IconName::FileCode, c(14.0)),
        (_, "css" | "scss" | "sass" | "less") => (IconName::FileCode, c(270.0)),
        (_, "json" | "jsonc") => (IconName::FileJson, c(50.0)),
        (_, "md" | "txt" | "rst") => (IconName::FileText, c(198.0)),
        (_, "png" | "jpg" | "jpeg" | "gif" | "webp" | "ico" | "icns" | "bmp") => (IconName::FileImage, c(295.0)),
        (_, "sh" | "zsh" | "bash" | "fish") | (".zshrc" | "gradlew", _) => (IconName::FileShell, c(119.0)),
        (_, "toml" | "yml" | "yaml" | "ini" | "env" | "plist")
        | (".gitignore" | "dockerfile" | "makefile" | ".env", _) => (IconName::FileConfig, gray),
        _ => (IconName::File, gray),
    }
}

/// Các font chữ đều chọn được trong Cài đặt (`mono_font`, bản GPUI `settings_view.rs:605`): (giá trị lưu, tên
/// hiện). Mục đầu là font chữ đều mặc định của hệ thống.
pub const MONO_FONTS: [(&str, &str); 4] =
    [(branchpad_core::settings::DEFAULT_MONO_FONT, "System"), ("SF Mono", "SF Mono"), ("JetBrains Mono", "JetBrains"), ("Fira Code", "Fira Code")];

/// Font đang chọn: 0 = mặc định của hệ thống, k = `MONO_FONTS[k]`.
static MONO_PICK: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
/// Đã thêm các font chữ đều vào bộ font của cửa sổ (`add_mono_fonts`); chưa thêm (test, ảnh chụp) thì luôn dùng
/// font mặc định, vì `FontKind::Custom` không có trong bộ font sẽ vẽ bằng font giao diện.
static MONO_READY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Thêm mỗi font chữ đều (trừ mục mặc định) thành một chồng font của cửa sổ, theo thứ tự `MONO_FONTS`: font
/// không có trên máy thì rơi về font chữ đều mặc định.
pub fn add_mono_fonts(fonts: &mut cpui::FontSet) {
    for (name, _) in &MONO_FONTS[1..] {
        fonts.add(cpui::FontStack::monospaced(vec![cpui::FontSpec::Name((*name).into())]));
    }
    MONO_READY.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// Chọn font chữ đều theo giá trị cài đặt `mono_font` (lạ thì dùng mặc định).
pub fn set_mono_font(name: &str) {
    let k = MONO_FONTS.iter().position(|(v, _)| *v == name).unwrap_or(0);
    MONO_PICK.store(k, std::sync::atomic::Ordering::Relaxed);
}

/// Font chữ đều cỡ `size` theo Cài đặt (trình soạn; khung diff / blame dùng chung được).
pub fn mono(size: f32) -> cpui::Font {
    let k = MONO_PICK.load(std::sync::atomic::Ordering::Relaxed);
    if k == 0 || !MONO_READY.load(std::sync::atomic::Ordering::Relaxed) {
        return cpui::Font::mono(size);
    }
    cpui::Font::new(cpui::FontKind::Custom((k - 1) as u8), size)
}

/// Màu thư mục (bản GPUI: hsl 209°, 50%, 62%).
pub fn folder_color() -> Color {
    hsl(209.0, 0.5, 0.62)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Font chữ đều chọn trong Cài đặt vẽ bằng chồng font riêng, vẫn là chữ đều (font không có trên máy thì rơi về
    /// font chữ đều mặc định, không phải font giao diện).
    #[test]
    fn mono_font_choices_stay_monospaced() {
        let mut fonts = cpui::FontSet::default();
        add_mono_fonts(&mut fonts);
        let mut target = cpui::Offscreen::with_fonts(200.0, 100.0, 1.0, &fonts).unwrap();
        let mut ctx = cpui::Context::new(Theme::dark());
        struct Probe(Vec<(f32, f32)>);
        impl cpui::App for Probe {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                self.0 = (1..MONO_FONTS.len())
                    .map(|k| {
                        let f = cpui::Font::new(cpui::FontKind::Custom((k - 1) as u8), 14.0);
                        (ui.font_system().measure(f, "iiii"), ui.font_system().measure(f, "MMMM"))
                    })
                    .collect();
            }
        }
        let mut probe = Probe(Vec::new());
        ctx.frame(&mut target, &mut probe);
        assert_eq!(probe.0.len(), 3);
        for (narrow, wide) in probe.0 {
            assert!((narrow - wide).abs() < 0.5, "{narrow} vs {wide}");
        }
    }
}
