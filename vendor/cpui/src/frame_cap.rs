//! [Branchpad] Giới hạn số frame mỗi giây (như bản vá `gpui::set_max_frame_rate` của Branchpad).
//!
//! Màn 175 Hz khi cuộn / chạy hiệu ứng vẽ tới 120 frame/giây (CPUI xin `CADisplayLink` 120 Hz); vẽ bằng CPU
//! nên tốn CPU tỉ lệ thuận. App đặt 60 theo cài đặt "Limit to 60 FPS".

use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

/// fps × 1000; 0 = không giới hạn.
static MAX: AtomicU32 = AtomicU32::new(0);

/// Giới hạn số frame mỗi giây (`None` = theo màn hình). Gọi trước khi mở cửa sổ để display link xin đúng tần
/// số; gọi sau vẫn có hiệu lực nhờ bỏ qua các nhịp đến sớm.
pub fn set_max_frame_rate(fps: Option<f32>) {
    let v = fps.filter(|f| *f >= 1.0).map_or(0, |f| (f * 1000.0) as u32);
    MAX.store(v, Ordering::Relaxed);
}

pub(crate) fn max_frame_rate() -> Option<f32> {
    match MAX.load(Ordering::Relaxed) {
        0 => None,
        v => Some(v as f32 / 1000.0),
    }
}

/// Khoảng tối thiểu giữa hai frame; nhịp đến sớm hơn 0.9 lần khoảng này thì bỏ qua (như bản vá gpui).
#[cfg_attr(not(target_vendor = "apple"), allow(dead_code))] // [Branchpad] chỉ display link của Apple dùng.
pub(crate) fn min_interval() -> Option<Duration> {
    max_frame_rate().map(|f| Duration::from_secs_f32(0.9 / f))
}
