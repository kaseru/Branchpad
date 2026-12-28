//! Dữ liệu một phiên chat và cách xử lý sự kiện của CLI. Không phụ thuộc giao diện: giống logic
//! trong `crates/app/src/repo_view/agent.rs`, rút gọn cho bản thử.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;

use branchpad_agent::{AgentEvent, AgentRun, CliKind, ToolKind};
use branchpad_core::agent_history::{HistoryItem, SessionRecord};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ToolState {
    Running,
    Ok,
    Failed,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PermState {
    Pending,
    Allowed,
    /// "Luôn cho phép": công cụ này không hỏi lại trong phiên.
    AllowedAlways,
    Denied,
    Expired,
}

pub enum Item {
    User(String),
    Text(String),
    Thinking(String),
    Tool { id: String, kind: ToolKind, name: String, detail: String, state: ToolState, summary: String },
    File(String),
    Warning(String),
    Error(String),
    TurnEnd { ok: bool, text: String },
    Permission { id: String, tool: String, detail: String, input: serde_json::Value, state: PermState },
}

/// Một lượt vừa xong (báo app: chấm trên tab repo, thanh thông báo).
#[derive(Clone, Debug, PartialEq)]
pub struct TurnDone {
    /// Xong không lỗi và không do bấm Dừng.
    pub ok: bool,
    /// Bấm Dừng (không báo app, giữ hàng chờ lại).
    pub stopped: bool,
    /// Số file AI đã sửa trong phiên.
    pub files: usize,
    /// Dòng đầu câu tổng kết của CLI.
    pub summary: String,
}

impl Item {
    /// Bước làm việc (gom vào nhóm thu gọn), không phải kết quả.
    pub fn is_work(&self) -> bool {
        matches!(self, Item::Thinking(_) | Item::Tool { .. })
    }
}

pub struct Session {
    pub id: u64,
    pub cli: CliKind,
    pub title: String,
    pub items: Vec<Item>,
    pub run: Option<AgentRun>,
    /// Sự kiện của lần chạy hiện tại (đọc mỗi khung hình; thread nền gọi `Waker::wake`).
    pub events: Option<Receiver<AgentEvent>>,
    pub cli_session: Option<String>,
    pub run_dir: PathBuf,
    pub changed: BTreeSet<PathBuf>,
    pub stopping: bool,
    pub always_allow: BTreeSet<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub run_model: Option<String>,
    pub record_id: String,
    pub created: i64,
    pub queued: Vec<String>,
    /// Lượt vừa xong là do bấm Dừng (giữ hàng chờ lại, không gửi tiếp).
    pub last_stopped: bool,
    /// Bấm "Gửi ngay" ở tin chờ: lượt đang chạy bị dừng, xong thì gửi tin đầu hàng chờ thay vì giữ hàng chờ.
    pub send_now: bool,
    /// Nhóm bước làm việc đang mở (theo chỉ số mục đầu nhóm); mặc định thu gọn.
    pub expanded: BTreeSet<usize>,
    /// Trạng thái ảo hoá danh sách chat.
    pub view: ChatView,
    /// Chi phí / token cộng dồn CLI báo ở lượt trước của `cli_session` (Claude báo chi phí, Codex báo token
    /// cộng dồn cả phiên): lấy hiệu để dòng cuối lượt chỉ hiện số của lượt đó.
    pub cli_cost_usd: Option<f64>,
    pub cli_tokens: Option<u64>,
}

/// Chiều cao đã đo của từng dòng chat (theo chỉ số mục đầu dòng) để chỉ dựng phần đang thấy.
#[derive(Default)]
pub struct ChatView {
    pub heights: std::collections::HashMap<usize, f32>,
    /// Dòng đã đo ở bề rộng hiện tại (đổi bề rộng thì chiều cao cũ chỉ là ước lượng).
    pub measured: std::collections::HashSet<usize>,
    pub width: f32,
    /// Đã dựng hết một lần để đo.
    pub primed: bool,
    /// Vùng cuộn của khung hình trước (đọc vị trí cuộn, kích thước).
    pub area: Option<cpui::Response>,
    /// Khối bọc vùng cuộn (cho kích thước vùng nhìn thấy).
    pub frame: Option<cpui::Response>,
    /// Khung hình tới cuộn xuống cuối (vừa bấm nút cuộn xuống).
    pub to_end: bool,
}

impl ChatView {
    /// Chiều cao dòng bắt đầu ở `start`; chưa đo thì ước lượng.
    pub fn height(&self, start: usize) -> f32 {
        self.heights.get(&start).copied().unwrap_or(80.0)
    }
}

impl Session {
    pub fn new(id: u64, cli: CliKind) -> Self {
        Self {
            id,
            cli,
            title: String::new(),
            items: Vec::new(),
            run: None,
            events: None,
            cli_session: None,
            run_dir: PathBuf::new(),
            changed: BTreeSet::new(),
            stopping: false,
            always_allow: BTreeSet::new(),
            model: None,
            effort: None,
            run_model: None,
            record_id: new_record_id(id),
            created: branchpad_core::now_unix(),
            queued: Vec::new(),
            expanded: BTreeSet::new(),
            last_stopped: false,
            send_now: false,
            view: ChatView::default(),
            cli_cost_usd: None,
            cli_tokens: None,
        }
    }

    pub fn is_running(&self) -> bool {
        self.run.is_some()
    }

    pub fn is_blank(&self) -> bool {
        self.items.is_empty() && !self.is_running()
    }

    /// Bỏ cuộc chat cũ trước khi bắt đầu lượt mới không hỏi tiếp được (phiên chỉ xem từ lịch sử, lượt đầu
    /// chưa chạy được), như bản GPUI.
    pub fn clear_conversation(&mut self) {
        self.items.clear();
        self.changed.clear();
        self.expanded.clear();
        self.view = ChatView::default();
    }

    /// Xử lý một sự kiện. Trả về lượt vừa xong (cần lưu lịch sử / gửi tin chờ / báo app).
    pub fn apply(&mut self, ev: AgentEvent, repo: &Path, allow_shell: bool) -> Option<TurnDone> {
        let run_dir = self.run_dir.clone();
        match ev {
            AgentEvent::Started { session_id } => {
                // Phiên CLI mới (không phải hỏi tiếp): số cộng dồn bắt đầu lại.
                if self.cli_session.as_deref() != Some(session_id.as_str()) {
                    self.cli_cost_usd = None;
                    self.cli_tokens = None;
                }
                self.cli_session = Some(session_id);
            }
            AgentEvent::Model(m) => self.run_model = Some(m),
            AgentEvent::Text(t) => self.items.push(Item::Text(t)),
            AgentEvent::Thinking(t) => self.items.push(Item::Thinking(t)),
            AgentEvent::ToolStart { id, kind, name, detail } => {
                let detail = rel_display(&detail, &run_dir, repo);
                self.items.push(Item::Tool { id, kind, name, detail, state: ToolState::Running, summary: String::new() });
            }
            AgentEvent::ToolDone { id, ok, summary } => {
                if let Some(Item::Tool { state, summary: sm, .. }) =
                    self.items.iter_mut().rev().find(|i| matches!(i, Item::Tool { id: tid, .. } if *tid == id))
                {
                    *state = if ok { ToolState::Ok } else { ToolState::Failed };
                    *sm = summary;
                }
            }
            AgentEvent::FileChanged(p) => {
                let abs = if p.is_absolute() { p } else { run_dir.join(p) };
                if self.changed.insert(abs.clone()) {
                    self.items.push(Item::File(rel_display(&abs.to_string_lossy(), &run_dir, repo)));
                }
            }
            AgentEvent::Error(e) => self.items.push(Item::Error(e)),
            AgentEvent::PermissionRequest { id, tool, detail, input } => {
                if self.always_allow.contains(&tool) {
                    if let Some(Err(e)) = self.run.as_ref().map(|r| r.respond_permission(&id, true, &input)) {
                        self.items.push(Item::Error(crate::t!("agent.permission.send_failed", e = e)));
                    }
                } else {
                    let detail = rel_display(&detail, &run_dir, repo);
                    self.items.push(Item::Permission { id, tool, detail, input, state: PermState::Pending });
                }
            }
            AgentEvent::PermissionCancelled { id } => {
                for item in &mut self.items {
                    if let Item::Permission { id: pid, state: state @ PermState::Pending, .. } = item {
                        if *pid == id {
                            *state = PermState::Expired;
                        }
                    }
                }
            }
            AgentEvent::Finished { ok, summary, session_cost_usd, tokens, session_tokens } => {
                let cost_usd = session_cost_usd.map(|total| turn_share(total, &mut self.cli_cost_usd));
                let tokens = tokens.or_else(|| session_tokens.map(|total| turn_share(total, &mut self.cli_tokens)));
                self.run = None;
                self.events = None;
                let stopped = std::mem::take(&mut self.stopping);
                self.last_stopped = stopped;
                for item in &mut self.items {
                    match item {
                        Item::Permission { state: state @ PermState::Pending, .. } => *state = PermState::Expired,
                        Item::Tool { state: state @ ToolState::Running, summary, .. } => {
                            *state = ToolState::Failed;
                            if summary.is_empty() {
                                *summary = crate::t!("agent.tool.unfinished").into();
                            }
                        }
                        _ => {}
                    }
                }
                if !ok && !stopped && !summary.trim().is_empty() {
                    self.items.push(Item::Error(summary.clone()));
                }
                let turn = self.items.iter().rposition(|i| matches!(i, Item::User(_))).map_or(0, |i| i + 1);
                let replied = self.items[turn..].iter().any(|i| matches!(i, Item::Text(_)));
                let failed = self.items[turn..]
                    .iter()
                    .filter(|i| matches!(i, Item::Tool { kind: ToolKind::Command, state: ToolState::Failed, .. }))
                    .count();
                if ok && !replied && !stopped {
                    self.items.push(Item::Warning(crate::t!("agent.warning.no_reply").into()));
                }
                if failed > 0 && !stopped && !allow_shell {
                    self.items.push(Item::Warning(crate::t!("agent.warning.failed_steps", n = failed)));
                }
                let mut parts = vec![if stopped { crate::t!("agent.status.stopped") } else if ok { crate::t!("agent.status.done") } else { crate::t!("agent.status.failed") }.to_string()];
                if let Some(c) = cost_usd {
                    parts.push(format!("${c:.2}"));
                }
                if let Some(m) = self.run_model.as_deref().filter(|m| !m.trim().is_empty()) {
                    parts.push(pretty_model(m));
                }
                if let Some(n) = tokens {
                    parts.push(crate::t!("agent.status.tokens", n = format_tokens(n)));
                }
                if !self.changed.is_empty() {
                    parts.push(crate::t!("agent.status.files", n = self.changed.len()));
                }
                self.items.push(Item::TurnEnd { ok: ok && !stopped, text: parts.join("  ·  ") });
                let summary = summary.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or_default().to_string();
                return Some(TurnDone { ok: ok && !stopped, stopped, files: self.changed.len(), summary });
            }
        }
        None
    }

    pub fn to_record(&self) -> SessionRecord {
        SessionRecord {
            id: self.record_id.clone(),
            cli: self.cli.id().to_string(),
            title: self.title.clone(),
            cli_session: self.cli_session.clone(),
            model: self.model.clone(),
            effort: self.effort.clone(),
            run_dir: self.run_dir.clone(),
            created: self.created,
            updated: branchpad_core::now_unix(),
            items: self.items.iter().map(to_history).collect(),
            cli_cost_usd: self.cli_cost_usd,
            cli_tokens: self.cli_tokens,
        }
    }

    pub fn from_record(id: u64, r: SessionRecord) -> Self {
        let mut s = Session::new(id, CliKind::from_id(&r.cli).unwrap_or_default());
        s.title = r.title;
        s.cli_session = r.cli_session;
        s.model = r.model;
        s.effort = r.effort;
        s.record_id = r.id;
        s.created = r.created;
        s.cli_cost_usd = r.cli_cost_usd;
        s.cli_tokens = r.cli_tokens;
        s.items = r.items.into_iter().map(from_history).collect();
        // Thẻ file đã sửa: dựng lại danh sách file của phiên (số file ở dòng kết thúc lượt, "View diff").
        s.changed = s.items.iter().filter_map(|i| if let Item::File(rel) = i { Some(r.run_dir.join(rel)) } else { None }).collect();
        s.run_dir = r.run_dir;
        s
    }
}

/// Phần của lượt này trong số cộng dồn cả phiên `total`, so với số lượt trước `prev` (rồi ghi `total` vào `prev`).
/// Chưa có số trước, hoặc số mới nhỏ hơn (CLI bắt đầu đếm lại), thì cả `total` là của lượt này.
fn turn_share<T: Copy + PartialOrd + std::ops::Sub<Output = T>>(total: T, prev: &mut Option<T>) -> T {
    let share = match *prev {
        Some(p) if total >= p => total - p,
        _ => total,
    };
    *prev = Some(total);
    share
}

/// Dòng mở đầu khối ảnh đính kèm ở cuối tin nhắn (cùng định dạng bản GPUI để lịch sử phiên dùng chung).
pub const IMAGES_MARKER: &str = "[Attached images: open each file to view it]";

pub fn is_image_file(path: &Path) -> bool {
    path.is_file()
        && path.extension().is_some_and(|e| {
            matches!(e.to_string_lossy().to_lowercase().as_str(), "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "tiff" | "heic")
        })
}

/// `@đường/dẫn` cho file đính kèm dạng chip: tương đối so với repo nếu nằm trong repo, thư mục có `/` ở cuối, đường
/// dẫn có khoảng trắng thì đặt trong ngoặc kép.
pub fn mention(repo: &Path, path: &Path) -> String {
    let mut s = path.strip_prefix(repo).unwrap_or(path).to_string_lossy().replace('\\', "/");
    if path.is_dir() && !s.ends_with('/') {
        s.push('/');
    }
    if s.contains(char::is_whitespace) { format!("@\"{s}\"") } else { format!("@{s}") }
}

/// Ghép các `@đường/dẫn` (chip file) thành dòng đầu tin nhắn, chữ gõ ở sau.
pub fn join_mentions(mentions: &[String], text: &str) -> String {
    if mentions.is_empty() {
        return text.to_string();
    }
    let head = mentions.join(" ");
    if text.trim().is_empty() { head } else { format!("{head}\n\n{text}") }
}

/// Tách các `@đường/dẫn` đứng đầu tin nhắn (dòng đầu chỉ gồm các mục `@…`): (đường dẫn bỏ `@` và ngoặc, phần còn lại).
pub fn split_mentions(text: &str) -> (Vec<String>, String) {
    let (first, rest) = text.split_once('\n').unwrap_or((text, ""));
    let mut out = Vec::new();
    let mut s = first.trim();
    while !s.is_empty() {
        let Some(t) = s.strip_prefix('@') else { return (Vec::new(), text.to_string()) };
        let (item, tail) = match t.strip_prefix('"') {
            Some(q) => match q.split_once('"') {
                Some((item, tail)) => (item, tail),
                None => return (Vec::new(), text.to_string()),
            },
            None => t.split_once(char::is_whitespace).unwrap_or((t, "")),
        };
        if item.is_empty() {
            return (Vec::new(), text.to_string());
        }
        out.push(item.to_string());
        s = tail.trim_start();
    }
    if out.is_empty() {
        return (Vec::new(), text.to_string());
    }
    (out, rest.trim_start_matches('\n').to_string())
}

/// Thêm khối ảnh đính kèm vào cuối tin nhắn: `[Attached images…]` + mỗi ảnh một dòng `- /đường/dẫn`.
pub fn join_images(text: &str, images: &[PathBuf]) -> String {
    let list: Vec<String> = images.iter().map(|p| format!("- {}", p.display())).collect();
    let text = text.trim_end();
    let sep = if text.is_empty() { "" } else { "\n\n" };
    format!("{text}{sep}{IMAGES_MARKER}\n{}", list.join("\n"))
}

/// Tách khối ảnh đính kèm ở cuối tin nhắn: (phần chữ, danh sách ảnh).
pub fn split_images(text: &str) -> (String, Vec<PathBuf>) {
    let Some(at) = text.rfind(IMAGES_MARKER) else {
        return (text.to_string(), Vec::new());
    };
    if at > 0 && !text[..at].ends_with('\n') {
        return (text.to_string(), Vec::new());
    }
    let images = text[at + IMAGES_MARKER.len()..]
        .lines()
        .filter_map(|l| l.trim().strip_prefix("- "))
        .map(|p| PathBuf::from(p.trim()))
        .collect();
    (text[..at].trim_end().to_string(), images)
}

/// Ghép thẻ trích dẫn vào đầu tin nhắn (định dạng bản GPUI): mỗi đoạn là một khối `> [nguồn]` + các dòng
/// `> ...`, cách nhau dòng trống.
pub fn join_quotes(header: &str, quotes: &[String], text: &str) -> String {
    let mut out = String::new();
    for q in quotes {
        out.push_str(&format!("> [{header}]\n"));
        for line in q.lines() {
            out.push_str(&format!("> {line}\n"));
        }
        out.push('\n');
    }
    out.push_str(text);
    out.trim_end().to_string()
}

/// Tách các khối trích dẫn ở đầu tin nhắn: (danh sách (nguồn, nội dung), phần còn lại).
/// Dòng đầu khối dạng `> [..]` là nguồn; khối không có dòng nguồn vẫn được nhận.
pub fn split_quotes(text: &str) -> (Vec<(Option<String>, String)>, String) {
    let mut quotes: Vec<(Option<String>, String)> = Vec::new();
    let mut lines = text.lines().peekable();
    let mut in_block = false;
    while let Some(line) = lines.peek() {
        if let Some(q) = line.strip_prefix('>') {
            let q = q.strip_prefix(' ').unwrap_or(q);
            let header = q.strip_prefix('[').and_then(|h| h.strip_suffix(']')).filter(|h| !h.contains("]("));
            match (header, in_block) {
                (Some(h), _) => quotes.push((Some(h.to_string()), String::new())),
                (None, false) => quotes.push((None, q.to_string())),
                (None, true) => {
                    if let Some(last) = quotes.last_mut() {
                        if !last.1.is_empty() {
                            last.1.push('\n');
                        }
                        last.1.push_str(q);
                    }
                }
            }
            in_block = true;
        } else if line.trim().is_empty() && (in_block || !quotes.is_empty()) {
            in_block = false;
        } else {
            break;
        }
        lines.next();
    }
    let rest: Vec<&str> = lines.collect();
    (quotes, rest.join("\n"))
}

/// Chữ dài quá `max` ký tự thì cắt, thêm "…" (thẻ trích dẫn trên ô soạn).
pub fn short(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((at, _)) => format!("{}…", text[..at].trim_end()),
        None => text.to_string(),
    }
}

fn new_record_id(id: u64) -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    format!("{nanos:x}-{id}")
}

// Chép từ `crates/app/src/repo_view/agent.rs` (bản thử không phụ thuộc crate app).
/// Tên model dễ đọc từ mã CLI báo: `claude-opus-5-5` → "Claude Opus 5.5",
/// `claude-3-5-sonnet-20241022` → "Claude Sonnet 3.5", `claude-opus-4-8[1m]` → "Claude Opus 4.8 (1M)",
/// `opus` → "Opus", `gpt-5.1-codex` → "GPT-5.1-Codex". Tên đã có chữ hoa / dấu cách (agy) giữ nguyên.
pub fn pretty_model(id: &str) -> String {
    let id = id.trim();
    if id.chars().any(|c| c.is_uppercase() || c == ' ') {
        return id.to_string();
    }
    let (base, ctx) = match id.split_once('[') {
        Some((b, rest)) => (b, Some(rest.trim_end_matches(']').to_uppercase())),
        None => (id, None),
    };
    let cap = |w: &str| {
        let mut c = w.chars();
        c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
    };
    let is_num = |p: &str| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit());
    let name = if let Some(rest) = base.strip_prefix("claude-") {
        // Bỏ đuôi ngày (8 chữ số); chữ thành tên dòng model, số ghép lại thành phiên bản.
        let parts: Vec<&str> = rest.split('-').filter(|p| !(p.len() == 8 && is_num(p))).collect();
        let words: Vec<String> = parts.iter().filter(|p| !is_num(p)).map(|p| cap(p)).collect();
        let version = parts.iter().filter(|p| is_num(p)).copied().collect::<Vec<_>>().join(".");
        let mut n = String::from("Claude");
        for w in &words {
            n.push(' ');
            n.push_str(w);
        }
        if !version.is_empty() {
            n.push(' ');
            n.push_str(&version);
        }
        n
    } else if let Some(rest) = base.strip_prefix("gpt-") {
        let tail: Vec<String> = rest.split('-').map(|p| cap(p)).collect();
        format!("GPT-{}", tail.join("-"))
    } else {
        base.split('-').map(|p| cap(p)).collect::<Vec<_>>().join(" ")
    };
    match ctx {
        Some(c) if !c.is_empty() => format!("{name} ({c})"),
        _ => name,
    }
}

/// 1234 → "1.2k".
pub fn format_tokens(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.1}M", n as f64 / 1_000_000.)
    } else if n >= 1_000 {
        format!("{:.1}k", n as f64 / 1_000.)
    } else {
        n.to_string()
    }
}

/// Đường dẫn trong thư mục chạy / repo thì hiện dạng tương đối.
fn rel_display(text: &str, run_dir: &Path, repo: &Path) -> String {
    for base in [run_dir, repo] {
        if base.as_os_str().is_empty() {
            continue;
        }
        let prefix = format!("{}/", base.to_string_lossy().trim_end_matches('/'));
        if text.contains(&prefix) {
            return text.replace(&prefix, "");
        }
    }
    text.to_string()
}

fn tool_kind_id(kind: ToolKind) -> &'static str {
    match kind {
        ToolKind::Read => "read",
        ToolKind::Edit => "edit",
        ToolKind::Command => "command",
        ToolKind::Search => "search",
        ToolKind::Web => "web",
        ToolKind::Other => "other",
    }
}

fn tool_kind_from_id(id: &str) -> ToolKind {
    match id {
        "read" => ToolKind::Read,
        "edit" => ToolKind::Edit,
        "command" => ToolKind::Command,
        "search" => ToolKind::Search,
        "web" => ToolKind::Web,
        _ => ToolKind::Other,
    }
}

fn to_history(item: &Item) -> HistoryItem {
    match item {
        Item::User(t) => HistoryItem::User { text: t.clone() },
        Item::Text(t) => HistoryItem::Text { text: t.clone() },
        Item::Thinking(t) => HistoryItem::Thinking { text: t.clone() },
        Item::Tool { kind, name, detail, state, summary, .. } => HistoryItem::Tool {
            kind: tool_kind_id(*kind).into(),
            name: name.clone(),
            detail: detail.clone(),
            ok: match state {
                ToolState::Running => None,
                ToolState::Ok => Some(true),
                ToolState::Failed => Some(false),
            },
            summary: summary.clone(),
        },
        Item::File(p) => HistoryItem::File { path: p.clone() },
        Item::Warning(t) => HistoryItem::Warning { text: t.clone() },
        Item::Error(t) => HistoryItem::Error { text: t.clone() },
        Item::TurnEnd { ok, text } => HistoryItem::TurnEnd { ok: *ok, text: text.clone() },
        Item::Permission { tool, detail, state, .. } => HistoryItem::Permission {
            tool: tool.clone(),
            detail: detail.clone(),
            decision: match state {
                PermState::Allowed | PermState::AllowedAlways => "allowed",
                PermState::Denied => "denied",
                PermState::Pending | PermState::Expired => "expired",
            }
            .into(),
        },
    }
}

fn from_history(item: HistoryItem) -> Item {
    match item {
        HistoryItem::User { text } => Item::User(text),
        HistoryItem::Text { text } => Item::Text(text),
        HistoryItem::Thinking { text } => Item::Thinking(text),
        HistoryItem::Tool { kind, name, detail, ok, summary } => Item::Tool {
            id: String::new(),
            kind: tool_kind_from_id(&kind),
            name,
            detail,
            state: if ok == Some(true) { ToolState::Ok } else { ToolState::Failed },
            summary,
        },
        HistoryItem::File { path } => Item::File(path),
        HistoryItem::Warning { text } => Item::Warning(text),
        HistoryItem::Error { text } => Item::Error(text),
        HistoryItem::TurnEnd { ok, text } => Item::TurnEnd { ok, text },
        HistoryItem::Permission { tool, detail, decision } => Item::Permission {
            id: String::new(),
            tool,
            detail,
            input: serde_json::Value::Null,
            state: match decision.as_str() {
                "allowed" => PermState::Allowed,
                "denied" => PermState::Denied,
                _ => PermState::Expired,
            },
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finished_turn_summarises() {
        let mut s = Session::new(0, CliKind::Claude);
        s.items.push(Item::User("hi".into()));
        let repo = Path::new("/r");
        s.apply(AgentEvent::Text("xin chào".into()), repo, false);
        s.apply(
            AgentEvent::ToolStart { id: "1".into(), kind: ToolKind::Read, name: "Read".into(), detail: "/r/a.rs".into() },
            repo,
            false,
        );
        let done = s.apply(AgentEvent::Finished { ok: true, summary: "\n Đã sửa.\nChi tiết".into(), session_cost_usd: Some(0.5), tokens: Some(1500), session_tokens: None }, repo, false);
        assert_eq!(done, Some(TurnDone { ok: true, stopped: false, files: 0, summary: "Đã sửa.".into() }));
        assert!(matches!(&s.items[2], Item::Tool { detail, state: ToolState::Failed, .. } if detail == "a.rs"));
        assert!(matches!(s.items.last(), Some(Item::TurnEnd { ok: true, text }) if text == "Done  ·  $0.50  ·  1.5k tokens"));
    }

    fn finish(s: &mut Session, cost: Option<f64>, tokens: Option<u64>, session_tokens: Option<u64>) -> String {
        s.items.push(Item::User("tiếp".into()));
        s.items.push(Item::Text("ok".into()));
        let ev = AgentEvent::Finished { ok: true, summary: "ok".into(), session_cost_usd: cost, tokens, session_tokens };
        s.apply(ev, Path::new("/r"), false);
        match s.items.last() {
            Some(Item::TurnEnd { text, .. }) => text.clone(),
            _ => panic!("no turn end"),
        }
    }

    /// Claude báo `total_cost_usd` cộng dồn khi `--resume`: lượt sau chỉ hiện phần chênh. Token của Claude đã là
    /// của riêng lượt.
    #[test]
    fn resumed_turn_shows_only_its_own_cost() {
        let mut s = Session::new(0, CliKind::Claude);
        s.apply(AgentEvent::Started { session_id: "a".into() }, Path::new("/r"), false);
        assert_eq!(finish(&mut s, Some(0.13), Some(27_927), None), "Done  ·  $0.13  ·  27.9k tokens");
        s.apply(AgentEvent::Started { session_id: "a".into() }, Path::new("/r"), false);
        assert_eq!(finish(&mut s, Some(0.24), Some(27_946), None), "Done  ·  $0.11  ·  27.9k tokens");
        // Mở lại từ lịch sử vẫn nhớ mốc cộng dồn.
        let mut s = Session::from_record(1, s.to_record());
        s.apply(AgentEvent::Started { session_id: "a".into() }, Path::new("/r"), false);
        assert_eq!(finish(&mut s, Some(0.30), None, None), "Done  ·  $0.06");
        // Phiên CLI mới: đếm lại từ đầu.
        s.apply(AgentEvent::Started { session_id: "b".into() }, Path::new("/r"), false);
        assert_eq!(finish(&mut s, Some(0.05), None, None), "Done  ·  $0.05");
    }

    /// Codex báo token cộng dồn cả phiên ở `turn.completed`.
    #[test]
    fn resumed_codex_turn_shows_only_its_own_tokens() {
        let mut s = Session::new(0, CliKind::Codex);
        assert_eq!(finish(&mut s, None, None, Some(9_418)), "Done  ·  9.4k tokens");
        assert_eq!(finish(&mut s, None, None, Some(14_423)), "Done  ·  5.0k tokens");
    }

    #[test]
    fn model_names() {
        assert_eq!(pretty_model("claude-haiku-5-5"), "Claude Haiku 5.5");
        assert_eq!(pretty_model("claude-opus-4-8[1m]"), "Claude Opus 4.8 (1M)");
        assert_eq!(pretty_model("gpt-5.1-codex"), "GPT-5.1-Codex");
    }

    #[test]
    fn images_round_trip() {
        let imgs = vec![PathBuf::from("/a/b.png"), PathBuf::from("/c d.jpg")];
        let joined = join_images("xem ảnh", &imgs);
        assert_eq!(split_images(&joined), ("xem ảnh".to_string(), imgs.clone()));
        assert_eq!(split_images(&join_images("", &imgs)).1, imgs);
    }

    #[test]
    fn history_round_trip() {
        let mut s = Session::new(3, CliKind::Codex);
        s.title = "t".into();
        s.run_dir = PathBuf::from("/r");
        s.items.push(Item::User("u".into()));
        s.items.push(Item::File("src/a.rs".into()));
        s.items.push(Item::TurnEnd { ok: true, text: "Xong".into() });
        let back = Session::from_record(9, s.to_record());
        assert_eq!(back.cli, CliKind::Codex);
        assert_eq!(back.items.len(), 3);
        assert_eq!(back.changed.into_iter().collect::<Vec<_>>(), vec![PathBuf::from("/r/src/a.rs")]);
    }

    #[test]
    fn quotes_round_trip() {
        let msg = join_quotes("From Claude", &["line one\nline two".to_string(), "other".to_string()], "my question");
        let (quotes, rest) = split_quotes(&msg);
        assert_eq!(quotes.len(), 2);
        assert_eq!(quotes[0], (Some("From Claude".into()), "line one\nline two".into()));
        assert_eq!(quotes[1].1, "other");
        assert_eq!(rest, "my question");
        let (none, rest) = split_quotes("plain text\n> not a leading quote");
        assert!(none.is_empty());
        assert_eq!(rest, "plain text\n> not a leading quote");
        let (q, rest) = split_quotes("> old style quote\n\nreply");
        assert_eq!(q, vec![(None, "old style quote".to_string())]);
        assert_eq!(rest, "reply");
        assert_eq!(short("abcdef", 3), "abc…");
        assert_eq!(short("abc", 3), "abc");
    }

    /// Chip file thành dòng `@…` đầu tin và tách lại được; dòng đầu có chữ thường thì không phải chip.
    #[test]
    fn mentions_round_trip() {
        let m = vec!["@Cargo.toml".to_string(), "@\"a b/c.rs\"".to_string(), "@src/".to_string()];
        let joined = join_mentions(&m, "xem giúp");
        assert_eq!(joined, "@Cargo.toml @\"a b/c.rs\" @src/\n\nxem giúp");
        assert_eq!(split_mentions(&joined), (vec!["Cargo.toml".into(), "a b/c.rs".into(), "src/".into()], "xem giúp".into()));
        assert_eq!(split_mentions("@Cargo.toml"), (vec!["Cargo.toml".into()], String::new()));
        assert_eq!(split_mentions("@bot sửa giúp"), (Vec::new(), "@bot sửa giúp".into()));
        assert_eq!(split_mentions("chào @a").0.len(), 0);
    }
}
