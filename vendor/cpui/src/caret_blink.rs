//! [Branchpad] Con trỏ nhấp nháy (CPUI gốc vẽ con trỏ đứng yên). Nhịp 530 ms như macOS; gõ phím, di chuyển,
//! bấm chuột thì hiện liền rồi mới nháy lại. Chỉ widget đang có focus gọi, nên cửa sổ rảnh chỉ vẽ lại ô nhập
//! hai lần mỗi giây.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::Ui;

const PERIOD: Duration = Duration::from_millis(530);

static SINCE: Mutex<Option<Instant>> = Mutex::new(None);

/// Con trỏ đang ở pha sáng; hẹn vẽ lại lúc đổi pha. Gọi mỗi khung từ widget đang có focus.
pub fn caret_visible(ui: &mut Ui<'_>) -> bool {
    let now = ui.ctx.now();
    let input = &ui.ctx.input;
    let active = !input.keys.is_empty() || !input.text.is_empty() || input.pressed || input.down || !input.preedit.is_empty();
    let Ok(mut since) = SINCE.lock() else { return true };
    if active || since.is_none_or(|s| s > now) {
        *since = Some(now);
    }
    let start = since.unwrap_or(now);
    let phase = (now - start).as_millis() / PERIOD.as_millis();
    let next = start + PERIOD * (phase as u32 + 1);
    drop(since);
    ui.request_repaint_after(next.saturating_duration_since(now));
    phase % 2 == 0
}
