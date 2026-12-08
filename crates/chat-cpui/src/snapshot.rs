//! `--snapshot <file.png>`: vẽ khung chat không cần cửa sổ (CPUI `Offscreen`) rồi ghi PNG, để xem /
//! so giao diện mà không cần quyền ghi màn hình.

use std::io::Write;
use std::path::Path;

use cpui::{App, Context, Offscreen, Theme};

/// `busy(app)` còn đúng thì vẽ tiếp (chờ AI chạy xong, tối đa 3 phút).
pub fn render<A: App>(app: &mut A, width: f32, height: f32, dark: bool, out: &Path, busy: impl Fn(&A) -> bool) -> Result<(), String> {
    render_with(app, width, height, if dark { Theme::dark() } else { Theme::light() }, out, busy)
}

/// Như [`render`] với theme cho trước (app có theme riêng).
pub fn render_with<A: App>(app: &mut A, width: f32, height: f32, theme: Theme, out: &Path, busy: impl Fn(&A) -> bool) -> Result<(), String> {
    let scale = std::env::var("BRANCHPAD_SNAPSHOT_SCALE").ok().and_then(|v| v.parse().ok()).unwrap_or(2.0);
    let mut target = Offscreen::new(width, height, scale).map_err(|e| e.to_string())?;
    let mut ctx = Context::new(theme);
    // Vài khung hình: lần đầu đo bố cục, các lần sau cuộn tới cuối (stick_to_end) và nhận việc chạy nền.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(180);
    let mut frames = 0;
    while frames < 6 || (busy(app) && std::time::Instant::now() < deadline) {
        ctx.frame(&mut target, app);
        frames += 1;
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    // Đo: vẽ lại cả khung (như khi gõ phím / sự kiện mới tới) 20 lần.
    let t = std::time::Instant::now();
    for _ in 0..20 {
        target.invalidate();
        ctx.frame(&mut target, app);
    }
    let full = t.elapsed().as_secs_f64() * 1000.0 / 20.0;
    // Khung hình không đổi gì trên màn: chỉ còn dựng `ui` + bố cục (cái giá mỗi phím gõ / sự kiện).
    let t = std::time::Instant::now();
    for _ in 0..20 {
        ctx.frame(&mut target, app);
    }
    let build = t.elapsed().as_secs_f64() * 1000.0 / 20.0;
    eprintln!("branchpad-chat: vẽ lại toàn bộ {full:.2} ms/khung, chỉ dựng ui + bố cục {build:.2} ms/khung");
    let snap = target.snapshot();
    write_png(out, snap.width, snap.height, &snap.pixels).map_err(|e| e.to_string())
}

/// PNG RGB 8 bit, nén "stored" (không nén): đủ cho ảnh chụp thử, không cần thêm thư viện.
pub fn write_png(path: &Path, w: u32, h: u32, pixels: &[u32]) -> std::io::Result<()> {
    let mut raw = Vec::with_capacity((w as usize * 3 + 1) * h as usize);
    for row in pixels.chunks(w as usize) {
        raw.push(0);
        for p in row {
            raw.extend_from_slice(&[(p >> 16) as u8, (p >> 8) as u8, *p as u8]);
        }
    }
    let mut z = vec![0x78, 0x01];
    let chunks: Vec<&[u8]> = raw.chunks(65_535).collect();
    for (i, c) in chunks.iter().enumerate() {
        z.push(u8::from(i + 1 == chunks.len()));
        let len = c.len() as u16;
        z.extend_from_slice(&len.to_le_bytes());
        z.extend_from_slice(&(!len).to_le_bytes());
        z.extend_from_slice(c);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for &x in &raw {
        a = (a + u32::from(x)) % 65_521;
        b = (b + a) % 65_521;
    }
    z.extend_from_slice(&((b << 16) | a).to_be_bytes());

    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&w.to_be_bytes());
    ihdr.extend_from_slice(&h.to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
    let mut f = std::fs::File::create(path)?;
    f.write_all(b"\x89PNG\r\n\x1a\n")?;
    for (kind, data) in [(b"IHDR", &ihdr), (b"IDAT", &z), (b"IEND", &Vec::new())] {
        f.write_all(&(data.len() as u32).to_be_bytes())?;
        let mut body = kind.to_vec();
        body.extend_from_slice(data);
        f.write_all(&body)?;
        f.write_all(&crc32(&body).to_be_bytes())?;
    }
    Ok(())
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
        }
    }
    !crc
}
