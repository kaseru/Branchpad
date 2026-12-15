//! Sự kiện chung của mọi CLI.

use std::path::PathBuf;

/// Loại công cụ AI đang dùng (để chọn icon).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolKind {
    Read,
    Edit,
    Command,
    Search,
    Web,
    Other,
}

#[derive(Clone, Debug, PartialEq)]
pub enum AgentEvent {
    /// Phiên đã bắt đầu; `session_id` dùng để hỏi tiếp (resume).
    Started { session_id: String },
    /// Model CLI thực sự dùng cho lượt này (mã đầy đủ, ví dụ `claude-opus-5-5`), nếu CLI có báo.
    Model(String),
    /// Đoạn trả lời của AI.
    Text(String),
    /// Đoạn suy nghĩ (hiện mờ).
    Thinking(String),
    /// AI bắt đầu dùng một công cụ. `name` là tên công cụ, `detail` là file / lệnh / mẫu tìm.
    ToolStart { id: String, kind: ToolKind, name: String, detail: String },
    /// Công cụ chạy xong. `summary` là một dòng tóm tắt kết quả.
    ToolDone { id: String, ok: bool, summary: String },
    /// File bị AI sửa / tạo (đường dẫn tuyệt đối hoặc tương đối với thư mục chạy).
    FileChanged(PathBuf),
    /// Hết lượt. `summary` là câu trả lời cuối hoặc lỗi.
    /// - `session_cost_usd`: chi phí **cộng dồn cả phiên CLI** (Claude báo `total_cost_usd` như vậy khi `--resume`).
    /// - `tokens`: token của riêng lượt này (đầu vào gồm cả phần đọc / ghi cache + đầu ra).
    /// - `session_tokens`: token cộng dồn cả phiên CLI (Codex báo `turn.completed.usage` như vậy), khi CLI không
    ///   báo riêng lượt. Người nhận lấy hiệu với lần trước để ra số của lượt.
    Finished {
        ok: bool,
        summary: String,
        session_cost_usd: Option<f64>,
        tokens: Option<u64>,
        session_tokens: Option<u64>,
    },
    /// Lỗi không làm dừng phiên (hoặc stderr khi tiến trình thoát lỗi).
    Error(String),
    /// CLI xin quyền dùng một công cụ (chỉ Claude, khi hỏi quyền trong chat):
    /// trả lời bằng [`crate::AgentRun::respond_permission`] với cùng `id` và `input`.
    PermissionRequest { id: String, tool: String, detail: String, input: serde_json::Value },
    /// CLI tự huỷ yêu cầu xin quyền (hết lượt / bị ngắt).
    PermissionCancelled { id: String },
}
