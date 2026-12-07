//! Kịch bản đo hiệu năng khung chat, dùng chung cho bản GPUI (`crates/app`) và bản CPUI
//! (`crates/chat-cpui`) để hai bên chạy y hệt nhau. Bật bằng `BRANCHPAD_BENCH=<kịch bản>`.

use std::time::Duration;

use crate::{AgentEvent, ToolKind};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scenario {
    /// Không làm gì (chat dài đang mở).
    Idle,
    /// Gõ 10 ký tự/giây vào ô nhập.
    Typing,
    /// AI trả lời: 10 sự kiện/giây (đoạn chữ markdown, bước công cụ bắt đầu / xong).
    Stream,
    /// Cuộn lên 30 px mỗi 16 ms.
    Scroll,
}

impl Scenario {
    pub fn from_env() -> Option<Scenario> {
        match std::env::var("BRANCHPAD_BENCH").ok()?.as_str() {
            "idle" => Some(Scenario::Idle),
            "typing" => Some(Scenario::Typing),
            "stream" => Some(Scenario::Stream),
            "scroll" => Some(Scenario::Scroll),
            _ => None,
        }
    }

    /// Chờ app mở xong trước khi bắt đầu.
    pub const WARMUP: Duration = Duration::from_secs(3);

    pub fn tick(self) -> Duration {
        match self {
            Scenario::Scroll => Duration::from_millis(16),
            _ => Duration::from_millis(100),
        }
    }
}

/// Bước cuộn mỗi nhịp (px, âm = lên).
pub const SCROLL_STEP: f32 = -30.0;

const TYPING: &str = "Sửa giúp mình lỗi xuống dòng tiếng Việt trong ô tìm kiếm, nhớ chạy test trước khi commit nhé. ";

/// Ký tự gõ ở nhịp `n`; `None` = xoá ô nhập (để ô không dài mãi).
pub fn typing_char(n: u64) -> Option<char> {
    let chars: Vec<char> = TYPING.chars().collect();
    let k = (n % (chars.len() as u64 * 3 + 1)) as usize;
    (k < chars.len() * 3).then(|| chars[k % chars.len()])
}

const PARAGRAPH: &str = "Mình đã đọc `crates/core/src/text.rs` và thấy chỗ cắt dòng dùng **độ rộng byte** thay vì \
độ rộng ký tự, nên chữ có dấu như *tiếng Việt* bị cắt sai. Cách sửa:\n\n- Đổi sang `unicode-segmentation`\n\
- Thêm test cho chuỗi có dấu\n\n```rust\nlet parts = text.graphemes(true).collect::<Vec<_>>();\n```";

/// Sự kiện thứ `n` của kịch bản AI trả lời.
pub fn stream_event(n: u64) -> Vec<AgentEvent> {
    let id = format!("bench-{n}");
    match n % 3 {
        0 => vec![AgentEvent::Text(PARAGRAPH.to_string())],
        1 => vec![AgentEvent::ToolStart { id, kind: ToolKind::Read, name: "Read".into(), detail: format!("crates/core/src/file_{n}.rs") }],
        _ => vec![AgentEvent::ToolDone { id: format!("bench-{}", n - 1), ok: true, summary: "120 dòng".into() }],
    }
}
