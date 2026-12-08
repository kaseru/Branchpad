//! Bản thử: khung chat AI của Branchpad viết lại bằng CPUI.
//!
//! GPUI và CPUI đều giữ vòng lặp sự kiện chính và cửa sổ riêng nên không vẽ chung một cửa sổ được;
//! bản thử chạy thành cửa sổ riêng cho một repo, dùng lại `branchpad-agent` (chạy CLI) và lịch sử
//! phiên của `branchpad-core` (mở được phiên đã chat trong Branchpad và ngược lại).
//!
//! Chạy: `cargo run --release -p branchpad-chat -- /đường/dẫn/repo`.
//! Dùng làm thư viện: [`ChatApp::show`] vẽ khung chat trong một vùng của app khác (panel AI của `crates/app`).

// Chữ trên giao diện dùng chung với app (`crates/app/locales`, key `agent.*`).
#[path = "../../app/src/i18n.rs"]
pub mod i18n;
pub mod icons;
pub mod markdown;
pub mod session;
pub mod snapshot;
pub mod thumb;
pub mod view;

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};

use branchpad_agent::{AgentRun, CliKind, RunOptions, Secret};
use branchpad_core::agent_history::{self, SessionSummary};
use branchpad_core::Settings;
use cpui::{App, Ui};

use session::{Item, Session};

/// Kết quả việc chạy nền lúc mở app: CLI tìm thấy, token Claude.
pub struct Detected {
    bins: Vec<(CliKind, PathBuf)>,
    token: Option<Secret>,
}

pub struct ChatApp {
    pub repo: PathBuf,
    pub settings: Settings,
    pub bins: Vec<(CliKind, PathBuf)>,
    pub token: Option<Secret>,
    pub detect: Option<Receiver<Detected>>,
    pub sessions: Vec<Session>,
    pub active: usize,
    pub next_id: u64,
    pub input: String,
    pub history_dir: Option<PathBuf>,
    pub show_history: bool,
    pub history: Vec<SessionSummary>,
    pub waker: Option<cpui::Waker>,
    pub detect_started: bool,
    /// `--send`: gửi chữ trong ô nhập ngay khi dò xong CLI (chạy thử từ dòng lệnh).
    pub autosend: bool,
    /// `BRANCHPAD_BENCH`: kịch bản đo, nhịp từ thread nền, số nhịp đã chạy.
    pub bench: Option<(branchpad_agent::bench::Scenario, Receiver<()>, u64)>,
    /// Cuộn chờ áp ở khung hình tới (kịch bản cuộn).
    pub bench_scroll: f32,
    /// Màu giao diện do app truyền vào (theo theme của app).
    pub chrome: Option<view::Chrome>,
    /// Người dùng bấm nút đóng panel (app đọc rồi ẩn panel).
    pub close_requested: bool,
    pub composer_focused: bool,
    /// Lượt vừa xong chưa báo cho app.
    pub finished_turns: Vec<(bool, String)>,
    /// Bề rộng panel lần vẽ trước (ẩn bớt chữ khi hẹp).
    pub panel_w: f32,
    /// Vùng panel trên cửa sổ (nhận ảnh kéo thả vào).
    pub panel_rect: cpui::Rect,
    /// Ảnh đính kèm chờ gửi cùng tin nhắn kế tiếp (kéo thả từ Finder / dán Cmd+V).
    pub images: Vec<PathBuf>,
    /// Lỗi đính kèm ảnh (file không phải ảnh, không lưu được ảnh dán).
    pub image_error: Option<String>,
    /// Ảnh thu nhỏ trong các tin đã gửi (110×76, bộ đệm riêng để không bị xoá khi đổi ảnh đính kèm).
    pub msg_thumbs: thumb::Thumbs,
    /// File người dùng bấm mở trong khung chat (ảnh đã gửi): app đọc rồi mở trong trình soạn.
    pub open_requests: Vec<PathBuf>,
    /// Số dòng ô soạn tin (kéo thanh nắm ở mép trên để đổi, bấm đúp về mặc định); nhớ theo repo.
    pub input_rows: u32,
    /// Đang kéo thanh nắm: (y lúc bấm, số dòng lúc bấm).
    pub input_resize: Option<(f32, u32)>,
    /// Đoạn trích dẫn chờ gửi kèm tin nhắn kế tiếp (chuột phải lên câu trả lời của AI), hiện thành thẻ trên ô soạn.
    pub quotes: Vec<String>,
    /// Vừa trích dẫn: đưa con trỏ vào ô soạn ở khung tới.
    pub focus_composer: bool,
    /// Ảnh thu nhỏ của các ảnh đính kèm (giải mã một lần).
    pub thumbs: thumb::Thumbs,
}

impl ChatApp {
    pub fn new(repo: PathBuf) -> Self {
        Self::with_settings(repo, Settings::load())
    }

    /// Như [`ChatApp::new`] với cài đặt cho trước (app có file cài đặt riêng).
    pub fn with_settings(repo: PathBuf, settings: Settings) -> Self {
        let history_dir = agent_history::default_base().map(|b| agent_history::history_dir(&b, &repo));
        let cli = CliKind::from_id(&settings.agent_cli).unwrap_or_default();
        // Mở lại đúng các phiên Branchpad đang mở cho repo này (cùng thư mục lịch sử).
        let mut sessions = Vec::new();
        let mut active = 0;
        if let (Some(dir), Some(state)) = (&history_dir, settings.repo_state.get(&repo)) {
            for id in &state.agent_sessions {
                if let Ok(record) = agent_history::load_session(dir, id) {
                    if state.agent_active.as_deref() == Some(id.as_str()) {
                        active = sessions.len();
                    }
                    sessions.push(Session::from_record(sessions.len() as u64, record));
                }
            }
        }
        if sessions.is_empty() {
            sessions.push(Session::new(0, cli));
        }
        let next_id = sessions.len() as u64;
        let input_rows = settings.repo_state.get(&repo).map_or(0, |s| s.agent_input_rows);
        let input_rows = if input_rows == 0 { view::INPUT_ROWS } else { input_rows };
        Self {
            repo,
            settings,
            bins: Vec::new(),
            token: None,
            detect: None,
            sessions,
            active,
            next_id,
            input: String::new(),
            history_dir,
            show_history: false,
            history: Vec::new(),
            waker: None,
            detect_started: false,
            autosend: false,
            chrome: None,
            close_requested: false,
            composer_focused: false,
            finished_turns: Vec::new(),
            panel_w: 400.0,
            panel_rect: cpui::Rect::new(0.0, 0.0, 0.0, 0.0),
            images: Vec::new(),
            image_error: None,
            thumbs: thumb::Thumbs::default(),
            quotes: Vec::new(),
            input_rows,
            input_resize: None,
            msg_thumbs: thumb::Thumbs::default(),
            open_requests: Vec::new(),
            focus_composer: false,
            bench: None,
            bench_scroll: 0.0,
        }
    }

    /// Cài đặt AI đổi trong màn Cài đặt (CLI mặc định, đường dẫn, model, quyền shell, token Claude):
    /// nhận cài đặt mới và dò lại CLI + đọc lại token ở lần vẽ tới.
    pub fn apply_settings(&mut self, s: &Settings) {
        self.settings.agent_cli = s.agent_cli.clone();
        self.settings.claude_path = s.claude_path.clone();
        self.settings.codex_path = s.codex_path.clone();
        self.settings.agy_path = s.agy_path.clone();
        self.settings.claude_model = s.claude_model.clone();
        self.settings.codex_model = s.codex_model.clone();
        self.settings.agy_model = s.agy_model.clone();
        self.settings.agent_allow_shell = s.agent_allow_shell;
        if self.detect.is_none() {
            self.bins.clear();
            self.detect_started = false;
        }
    }

    fn binary(&self, kind: CliKind) -> Option<&PathBuf> {
        self.bins.iter().find(|(k, _)| *k == kind).map(|(_, p)| p)
    }

    fn config_model(&self, kind: CliKind) -> Option<String> {
        match kind {
            CliKind::Claude => self.settings.claude_model.clone(),
            CliKind::Codex => self.settings.codex_model.clone(),
            CliKind::Agy => self.settings.agy_model.clone(),
        }
        .filter(|m| !m.trim().is_empty())
    }

    fn current(&mut self) -> &mut Session {
        &mut self.sessions[self.active]
    }

    /// Dò CLI và đọc token ở luồng nền (đọc Keychain có thể chậm).
    fn start_detect(&mut self, ui: &mut Ui<'_>) {
        let (tx, rx) = mpsc::channel();
        let waker = ui.waker();
        let overrides = [
            (CliKind::Claude, self.settings.claude_path.clone()),
            (CliKind::Codex, self.settings.codex_path.clone()),
            (CliKind::Agy, self.settings.agy_path.clone()),
        ];
        std::thread::spawn(move || {
            let bins = overrides
                .iter()
                .filter_map(|(k, o)| branchpad_agent::find_cli(*k, o.as_deref()).map(|p| (*k, p)))
                .collect();
            let token = branchpad_agent::load_claude_token().ok().flatten();
            let _ = tx.send(Detected { bins, token });
            waker.wake();
        });
        self.detect = Some(rx);
    }

    /// Đọc mọi sự kiện đã tới (thread nền đã gọi `wake`).
    fn drain_events(&mut self) {
        if let Some(d) = self.detect.as_ref().and_then(|r| r.try_recv().ok()) {
            self.bins = d.bins;
            self.token = d.token;
            self.detect = None;
        }
        let allow_shell = self.settings.agent_allow_shell;
        let mut finished = Vec::new();
        for (i, s) in self.sessions.iter_mut().enumerate() {
            let evs: Vec<_> = s.events.as_ref().map(|rx| rx.try_iter().collect()).unwrap_or_default();
            let mut save = false;
            for ev in evs {
                save |= matches!(ev, branchpad_agent::AgentEvent::Started { .. });
                if s.apply(ev, &self.repo, allow_shell) {
                    finished.push(i);
                    save = true;
                }
            }
            if save {
                if let Some(dir) = &self.history_dir {
                    if let Err(e) = agent_history::save_session(dir, &s.to_record()) {
                        eprintln!("branchpad-chat: cannot save session: {e}");
                    }
                }
            }
        }
        for i in finished {
            let s = &mut self.sessions[i];
            // Báo app: lượt xong (ok, dòng tổng kết) để chấm tab repo / Dock / thanh thông báo.
            if let Some(Item::TurnEnd { ok, text }) = s.items.iter().rev().find(|it| matches!(it, Item::TurnEnd { .. })) {
                if !s.last_stopped {
                    self.finished_turns.push((*ok, text.clone()));
                }
            }
            // Như bản GPUI: lượt xong (kể cả lỗi) thì gửi tin chờ kế tiếp; bấm Dừng thì giữ hàng chờ lại.
            let send_now = std::mem::take(&mut s.send_now);
            if !s.queued.is_empty() && (!s.last_stopped || send_now) {
                let next = s.queued.remove(0);
                self.send(i, next, None);
            }
        }
    }

    /// Gửi tin nhắn cho phiên `i`; đang chạy thì vào hàng chờ.
    fn send(&mut self, i: usize, prompt: String, waker: Option<cpui::Waker>) {
        let s = &self.sessions[i];
        if s.is_running() {
            self.sessions[i].queued.push(prompt);
            return;
        }
        let kind = s.cli;
        let Some(binary) = self.binary(kind).cloned() else {
            self.sessions[i].items.push(Item::Error(t!("agent.error.not_found", cli = kind.label())));
            return;
        };
        let model = s.model.clone().or_else(|| self.config_model(kind));
        let effort = s.effort.clone().filter(|e| kind.efforts().contains(&e.as_str()));
        let workdir = if s.run_dir.as_os_str().is_empty() { self.repo.clone() } else { s.run_dir.clone() };
        let opts = RunOptions {
            kind,
            binary,
            workdir: workdir.clone(),
            prompt: prompt.clone(),
            resume: s.cli_session.clone(),
            model: model.clone(),
            effort,
            allow_shell: self.settings.agent_allow_shell,
            ask_permissions: kind == CliKind::Claude,
            images: session::split_images(&prompt).1.into_iter().filter(|p| p.is_file()).collect(),
            oauth_token: if kind == CliKind::Claude { self.token.clone() } else { None },
        };
        let waker = waker.or_else(|| self.waker.clone());
        let s = &mut self.sessions[i];
        if s.title.is_empty() {
            // Tên phiên lấy dòng đầu phần chữ tự gõ (bỏ khối trích dẫn ở đầu và ảnh ở cuối).
            let shown = session::split_quotes(&session::split_images(&prompt).0).1;
            let first = shown.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or(t!("agent.images.title"));
            s.title = first.chars().take(40).collect();
        }
        s.run_dir = workdir;
        s.run_model = model;
        s.items.push(Item::User(prompt));
        let (tx, rx) = mpsc::channel();
        match AgentRun::start(opts, move |ev| {
            let _ = tx.send(ev);
            if let Some(w) = &waker {
                w.wake();
            }
        }) {
            Ok(run) => {
                s.run = Some(run);
                s.events = Some(rx);
            }
            Err(e) => s.items.push(Item::Error(t!("agent.error.start", cli = kind.label(), e = e))),
        }
    }
}

// `Waker` lấy một lần ở khung hình đầu để gửi tin chờ (không có `ui` lúc đó).
impl ChatApp {
    fn remember_waker(&mut self, ui: &Ui<'_>) {
        if self.waker.is_none() {
            self.waker = Some(ui.waker());
        }
    }
}

impl ChatApp {
    /// Kịch bản đo (giống hệt bản GPUI, xem `branchpad_agent::bench`).
    fn bench_tick(&mut self, ui: &mut Ui<'_>) {
        use branchpad_agent::bench::{self, Scenario};
        if self.bench.is_none() {
            let Some(sc) = Scenario::from_env() else { return };
            let (tx, rx) = mpsc::channel();
            let waker = ui.waker();
            std::thread::spawn(move || {
                std::thread::sleep(Scenario::WARMUP);
                loop {
                    std::thread::sleep(sc.tick());
                    if tx.send(()).is_err() {
                        break;
                    }
                    waker.wake();
                }
            });
            self.bench = Some((sc, rx, 0));
        }
        let Some((sc, rx, n)) = self.bench.as_mut() else { return };
        let ticks = rx.try_iter().count();
        for _ in 0..ticks {
            match sc {
                Scenario::Idle => {}
                Scenario::Typing => match bench::typing_char(*n) {
                    Some(c) => self.input.push(c),
                    None => self.input.clear(),
                },
                Scenario::Stream => {
                    let allow = self.settings.agent_allow_shell;
                    let s = &mut self.sessions[self.active];
                    for ev in bench::stream_event(*n) {
                        s.apply(ev, &self.repo, allow);
                    }
                }
                Scenario::Scroll => self.bench_scroll += bench::SCROLL_STEP,
            }
            *n += 1;
        }
    }
}

impl App for ChatApp {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        self.show(ui);
    }
}

impl ChatApp {
    /// Phiên đã có nội dung (mã lịch sử) theo thứ tự tab và phiên đang chọn, để mở lại khi chạy app lần sau.
    pub fn open_session_ids(&self) -> (Vec<String>, Option<String>) {
        let ids = self.sessions.iter().filter(|s| !s.items.is_empty()).map(|s| s.record_id.clone()).collect();
        let cur = &self.sessions[self.active];
        (ids, (!cur.items.is_empty()).then(|| cur.record_id.clone()))
    }

    /// Các lượt vừa xong từ lần gọi trước: (ok, dòng tổng kết).
    pub fn take_finished(&mut self) -> Vec<(bool, String)> {
        std::mem::take(&mut self.finished_turns)
    }

    /// Thêm ảnh đính kèm; file không phải ảnh thì báo.
    pub fn attach(&mut self, paths: Vec<PathBuf>) {
        let (ok, bad): (Vec<PathBuf>, Vec<PathBuf>) = paths.into_iter().partition(|p| session::is_image_file(p));
        self.image_error = (!bad.is_empty()).then(|| t!("agent.images.not_image").to_string());
        for p in ok {
            if !self.images.contains(&p) {
                self.images.push(p);
            }
        }
    }

    /// Ảnh trong clipboard (Cmd+V): lưu PNG vào thư mục đính kèm rồi đính kèm.
    pub fn paste_image(&mut self, png: &[u8]) {
        let Some(dir) = agent_history::attachments_dir() else { return };
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or_default();
        let path = dir.join(format!("paste-{stamp:x}.png"));
        match std::fs::create_dir_all(&dir).and_then(|()| std::fs::write(&path, png)) {
            Ok(()) => self.attach(vec![path]),
            Err(e) => self.image_error = Some(t!("agent.images.save_failed", e = e)),
        }
    }

    /// Có phiên đang chạy (hiện vòng xoay trên nút AI khi panel ẩn).
    pub fn is_running(&self) -> bool {
        self.sessions.iter().any(Session::is_running)
    }

    /// Có phiên đang chờ người dùng cho phép dùng công cụ.
    pub fn waiting_permission(&self) -> bool {
        self.sessions.iter().any(|s| s.items.iter().any(|i| matches!(i, Item::Permission { state: session::PermState::Pending, .. })))
    }

    /// Thêm cảnh báo vào phiên đang chạy (ví dụ AI sửa file còn sửa dở trong trình soạn).
    pub fn warn_if_running(&mut self, text: String) {
        if let Some(s) = self.sessions.iter_mut().find(|s| s.is_running()) {
            s.items.push(Item::Warning(text));
        }
    }

    /// Nhận sự kiện của AI khi khung chat không hiện (tab repo khác đang mở, panel ẩn).
    pub fn poll(&mut self) {
        self.drain_events();
    }

    /// Vẽ cả khung chat vào vùng hiện tại (cửa sổ riêng hoặc panel trong app khác).
    pub fn show(&mut self, ui: &mut Ui<'_>) {
        self.remember_waker(ui);
        if self.detect.is_none() && self.bins.is_empty() && !self.detect_started {
            self.detect_started = true;
            self.start_detect(ui);
        }
        self.drain_events();
        self.bench_tick(ui);
        if self.autosend && self.detect_started && self.detect.is_none() {
            self.autosend = false;
            let prompt = std::mem::take(&mut self.input);
            self.send(self.active, prompt, Some(ui.waker()));
        }

        let (_, frame) = ui.column().fill().overflow_hidden().children_with_response(|ui| {
            self.tabs(ui);
            self.session_bar(ui);
            if self.show_history {
                self.history_list(ui);
            } else {
                self.chat(ui);
            }
            self.composer(ui);
        });
        if frame.rect().w > 0.0 {
            self.panel_w = frame.rect().w;
            self.panel_rect = frame.rect();
        }
        // Ảnh kéo từ Finder thả vào panel (cả khi AI đang chạy: gửi kèm tin nhắn xếp hàng).
        let dropped = ui.dropped_files().to_vec();
        if !dropped.is_empty() {
            let r = self.panel_rect;
            let over = ui.input().pointer.is_none_or(|(x, y)| x >= r.x && y >= r.y && x < r.x + r.w && y < r.y + r.h);
            if over {
                self.attach(dropped);
            }
        }
    }
}

impl ChatApp {
    pub fn new_session(&mut self) {
        self.show_history = false;
        // Phiên đang chọn còn trống thì dùng luôn, không mở thêm tab.
        if self.current().is_blank() {
            return;
        }
        let cli = self.current().cli;
        self.sessions.push(Session::new(self.next_id, cli));
        self.next_id += 1;
        self.active = self.sessions.len() - 1;
        self.show_history = false;
    }

    /// Model chọn được: có sẵn của CLI + model trong Cài đặt.
    pub(crate) fn models(&self, kind: CliKind) -> Vec<(String, String)> {
        let mut list: Vec<(String, String)> = kind.builtin_models().iter().map(|(v, l)| (v.to_string(), l.to_string())).collect();
        if let Some(m) = self.config_model(kind) {
            if !list.iter().any(|(v, _)| *v == m) {
                list.insert(0, (m.clone(), m));
            }
        }
        list
    }

    fn history_list(&mut self, ui: &mut Ui<'_>) {
        let mut open = None;
        ui.scroll().w_fill().h_fill().p(10).gap(4).children(|ui| {
            if self.history.is_empty() {
                ui.empty(t!("agent.history.empty"));
            }
            for h in &self.history {
                ui.key(&h.id, |ui| {
                    let label = format!("{}  ·  {}  ·  {}", if h.title.is_empty() { t!("agent.session.new") } else { &h.title }, t!("agent.history.messages", n = h.messages), h.cli);
                    if ui.button(label).ghost().w_fill().clicked() {
                        open = Some(h.id.clone());
                    }
                });
            }
        });
        if let Some(id) = open {
            if let Some(Ok(record)) = self.history_dir.as_deref().map(|d| agent_history::load_session(d, &id)) {
                if let Some(i) = self.sessions.iter().position(|s| s.record_id == record.id) {
                    self.active = i;
                } else {
                    let s = Session::from_record(self.next_id, record);
                    self.next_id += 1;
                    if self.sessions[self.active].is_blank() {
                        self.sessions[self.active] = s;
                    } else {
                        self.sessions.push(s);
                        self.active = self.sessions.len() - 1;
                    }
                }
            }
            self.show_history = false;
        }
    }

    fn chat(&mut self, ui: &mut Ui<'_>) {
        let c = self.chrome(ui);
        if self.sessions[self.active].items.is_empty() {
            if let Some(text) = self.welcome(ui, &c) {
                self.input = text.to_string();
            }
            return;
        }
        let s = &mut self.sessions[self.active];
        let running = s.is_running();
        let mut acts: Vec<view::Act> = Vec::new();
        let (area, frame) = ui.column().w_fill().h_fill().children_with_response(|ui| {
        let (_, area) = ui.scroll().w_fill().h_fill().px(20).py(12).stick_to_end().children_with_response(|ui| {
            // Ảo hoá tự làm cho dòng cao thấp khác nhau (`ui.list` của CPUI chỉ nhận dòng cao bằng nhau):
            // chỉ dựng các dòng trong vùng nhìn thấy (± một màn), phần còn lại là khoảng trống đúng chiều cao.
            let rows = chat_rows(&s.items);
            let n = rows.len();
            // CPUI 0.1.4 trả kích thước 0×0 cho chính vùng cuộn: lấy kích thước từ khối bọc ngoài.
            let offset = s.view.area.map_or(0.0, |a| ui.scroll_offset(&a));
            let (viewport, width) = s.view.frame.map_or((0.0, 0.0), |f| (f.rect().h, f.rect().w));
            if width > 0.0 && (width - s.view.width).abs() > 0.5 {
                // Đổi bề rộng: chiều cao cũ chỉ còn là ước lượng, đo lại khi dòng hiện ra.
                if s.view.width > 0.0 {
                    s.view.measured.clear();
                }
                s.view.width = width;
            }
            // Mở phiên lần đầu: dựng hết một lần để đo (tránh cuộn lên bị nhảy vì ước lượng sai).
            let prime = !s.view.primed;
            let mut visible = 0..n;
            if !prime && viewport > 0.0 {
                let (lo, hi) = (offset - viewport, offset + 2.0 * viewport);
                let mut top = 0.0;
                let mut first = n;
                let mut last = 0;
                for (r, row) in rows.iter().enumerate() {
                    let h = s.view.height(row.0);
                    if top + h > lo && top < hi {
                        first = first.min(r);
                        last = r + 1;
                    }
                    top += h;
                }
                // Đang ở cuối thì dựng tới dòng cuối (đang stream, dài ra) để vùng cuộn bám theo.
                if s.view.area.is_some_and(|a| ui.is_scrolled_to_end(&a)) {
                    last = n;
                }
                visible = first.min(last)..last;
            }
            let above: f32 = rows[..visible.start].iter().map(|r| s.view.height(r.0)).sum();
            let below: f32 = rows[visible.end..].iter().map(|r| s.view.height(r.0)).sum();
            if above > 0.0 {
                ui.key("above", |ui| ui.column().w_fill().h(above).children(|_| {}));
            }
            for &(start, end) in &rows[visible.clone()] {
                let (_, r) = ui.key(("row", start), |ui| {
                    ui.column().w_fill().pb(ROW_GAP).children_with_response(|ui| {
                        view::row(ui, s, start, end, running, width - 40.0, &c, &mut acts, &mut self.msg_thumbs);
                    })
                });
                // `rect` là bố cục của khung hình trước; 0 = dòng chưa dựng lần nào.
                if r.rect().h > 0.0 {
                    s.view.heights.insert(start, r.rect().h);
                    s.view.measured.insert(start);
                }
            }
            if below > 0.0 {
                ui.key("below", |ui| ui.column().w_fill().h(below).children(|_| {}));
            }
            if prime && rows.iter().all(|r| s.view.measured.contains(&r.0)) {
                s.view.primed = true;
            }
            if running && !s.items.last().is_some_and(Item::is_work) {
                ui.row().pl(38).gap(8).items_center().children(|ui| {
                    ui.spinner().size(12);
                    let waiting = s.items.iter().any(|i| matches!(i, Item::Permission { state: session::PermState::Pending, .. }));
                    let label = if s.stopping {
                        t!("agent.stopping")
                    } else if waiting {
                        t!("agent.permission.waiting")
                    } else {
                        t!("agent.status.running")
                    };
                    ui.text(label).muted().text_size(12);
                });
            }
        });
        area
        });
        s.view.area = Some(area);
        if self.bench_scroll != 0.0 {
            ui.set_scroll_offset(&area, (ui.scroll_offset(&area) + self.bench_scroll).max(0.0));
            self.bench_scroll = 0.0;
        }
        s.view.frame = Some(frame);
        // Đo hiệu năng: `BRANCHPAD_CHAT_SCROLL=0.5` giữ vùng cuộn ở giữa cuộc chat (chỉ dùng khi chụp thử).
        if let Some(frac) = std::env::var("BRANCHPAD_CHAT_SCROLL").ok().and_then(|v| v.parse::<f32>().ok()) {
            if s.view.primed {
                let total: f32 = chat_rows(&s.items).iter().map(|r| s.view.height(r.0)).sum();
                ui.set_scroll_offset(&area, total * frac);
            }
        }
        self.open_requests.extend(acts.iter().filter_map(|a| if let view::Act::Open(p) = a { Some(p.clone()) } else { None }));
        let quoted: Vec<String> = acts.iter().filter_map(|a| if let view::Act::Quote(q) = a { Some(q.clone()) } else { None }).collect();
        view::apply(s, acts);
        for q in quoted {
            if !self.quotes.contains(&q) {
                self.quotes.push(q);
            }
            self.focus_composer = true;
        }
    }

}

/// Khoảng cách giữa các dòng chat (nằm trong dòng để chiều cao đo được gồm cả nó).
const ROW_GAP: f32 = 12.0;

/// Các dòng của cuộc chat: (đầu, cuối) trong `items`; bước làm việc liền nhau gom một dòng.
fn chat_rows(items: &[Item]) -> Vec<(usize, usize)> {
    let mut rows = Vec::new();
    let mut i = 0;
    while i < items.len() {
        let start = i;
        i += 1;
        if items[start].is_work() {
            while i < items.len() && items[i].is_work() {
                i += 1;
            }
        }
        rows.push((start, i));
    }
    rows
}


#[cfg(test)]
mod tests {
    use super::*;
    use cpui::{Context, Offscreen, Theme};

    struct Host(ChatApp);

    impl App for Host {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.show(ui);
        }
    }

    /// Kéo thả ảnh vào panel: nhận ảnh, file khác thì báo; gửi kèm theo định dạng bản GPUI.
    #[test]
    fn dropping_images_attaches_them() {
        let dir = std::env::temp_dir().join(format!("bp-img-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let png = dir.join("shot.png");
        std::fs::write(&png, b"\x89PNG").unwrap();
        let txt = dir.join("note.txt");
        std::fs::write(&txt, "x").unwrap();
        let mut app = Host(ChatApp::with_settings(dir.clone(), Settings::default()));
        let mut target = Offscreen::new(420.0, 700.0, 1.0).unwrap();
        let mut ctx = Context::new(Theme::dark());
        ctx.frame(&mut target, &mut app);
        ctx.frame(&mut target, &mut app);
        ctx.input.pointer = Some((200.0, 400.0));
        ctx.input.dropped = vec![png.clone(), txt];
        ctx.frame(&mut target, &mut app);
        ctx.input.dropped.clear();
        ctx.frame(&mut target, &mut app);
        assert_eq!(app.0.images, vec![png.clone()]);
        assert!(app.0.image_error.is_some(), "non-image reported");
        let joined = session::join_images("xem", &app.0.images);
        assert_eq!(session::split_images(&joined).1, vec![png]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Ảnh đính kèm hiện thành ô thu nhỏ (ảnh `BP_THUMB_SNAP` nếu đặt biến môi trường để xem bằng mắt).
    #[test]
    fn attached_images_show_thumbnails() {
        let dir = std::env::temp_dir().join(format!("bp-thumb-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let icon = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/icon/icon.png");
        let mut app = ChatApp::with_settings(dir.clone(), Settings::default());
        let gif = dir.join("anim.gif");
        std::fs::write(&gif, b"GIF89a").unwrap();
        app.attach(vec![icon.clone(), gif.clone()]);
        assert!(app.thumbs.get(&icon).is_some(), "png decoded");
        assert!(app.thumbs.get(&gif).is_none(), "gif falls back to a name chip");
        let out = std::env::var("BP_THUMB_SNAP").map(PathBuf::from).unwrap_or_else(|_| dir.join("t.png"));
        snapshot::render(&mut app, 460.0, 600.0, true, &out, |_| false).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Hàng chờ có tin: vẽ được (ảnh `BP_QUEUE_SNAP` nếu đặt biến môi trường để xem bằng mắt).
    #[test]
    fn queued_messages_render() {
        let dir = std::env::temp_dir().join(format!("bp-q-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = ChatApp::with_settings(dir.clone(), Settings::default());
        app.sessions[0].queued.push("Sửa luôn phần test cho module search".into());
        app.sessions[0].queued.push(session::join_images("Xem ảnh này rồi chỉnh lại khoảng cách\nchi tiết: padding 12px", &[dir.join("a.png"), dir.join("b.png")]));
        let out = std::env::var("BP_QUEUE_SNAP").map(PathBuf::from).unwrap_or_else(|_| dir.join("q.png"));
        snapshot::render(&mut app, 460.0, 520.0, true, &out, |_| false).unwrap();
        assert_eq!(app.sessions[0].queued.len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Chuột phải lên câu trả lời của AI: trích cả tin (không bôi đen), hoặc đúng chữ đang chọn (bấm đúp một
    /// từ); thẻ trích dẫn hiện trên ô soạn và ghép vào tin gửi đi. Ảnh `BP_QUOTE_SNAP` để xem bằng mắt.
    #[test]
    fn right_click_quotes_a_reply() {
        let dir = std::env::temp_dir().join(format!("bp-quote-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = Host(ChatApp::with_settings(dir.clone(), Settings::default()));
        let reply = "Đổi tên hàm load_config thành read_settings";
        app.0.sessions[0].items.push(Item::User("đổi tên giúp".into()));
        app.0.sessions[0].items.push(Item::Text(reply.into()));
        let mut target = Offscreen::new(460.0, 600.0, 1.0).unwrap();
        let mut ctx = Context::new(Theme::dark());
        let start = std::time::Instant::now();
        let ms = std::cell::Cell::new(0u64);
        let frame = |ctx: &mut Context, app: &mut Host, target: &mut Offscreen| {
            ms.set(ms.get() + 16);
            ctx.input.time = Some(start + std::time::Duration::from_millis(ms.get()));
            ctx.frame(target, app);
        };
        for _ in 0..4 {
            frame(&mut ctx, &mut app, &mut target);
        }
        // Tìm chỗ có câu trả lời: chuột phải dò từ trên xuống.
        let mut at = None;
        for y in (40..500).step_by(6) {
            ctx.input.pointer = Some((120.0, y as f32));
            ctx.input.secondary = true;
            frame(&mut ctx, &mut app, &mut target);
            ctx.input.secondary = false;
            frame(&mut ctx, &mut app, &mut target);
            if !app.0.quotes.is_empty() {
                at = Some((120.0, y as f32));
                break;
            }
        }
        let at = at.expect("right-click on the reply quotes it");
        assert_eq!(app.0.quotes, vec![reply.to_string()], "nothing selected: the whole reply");
        app.0.quotes.clear();
        // Bấm đúp chọn một từ rồi chuột phải: chỉ trích từ đó (dò ngang tới chỗ trúng chữ, không trúng khoảng trắng).
        for x in (60..300).step_by(9) {
            ms.set(ms.get() + 1000);
            for _ in 0..2 {
                ctx.input.pointer = Some((x as f32, at.1));
                ctx.input.pressed = true;
                ctx.input.down = true;
                frame(&mut ctx, &mut app, &mut target);
                ctx.input.pressed = false;
                ctx.input.down = false;
                ctx.input.released = true;
                frame(&mut ctx, &mut app, &mut target);
                ctx.input.released = false;
            }
            frame(&mut ctx, &mut app, &mut target);
            ctx.input.secondary = true;
            frame(&mut ctx, &mut app, &mut target);
            ctx.input.secondary = false;
            frame(&mut ctx, &mut app, &mut target);
            if app.0.quotes.first().is_some_and(|q| q != reply) {
                break;
            }
            app.0.quotes.clear();
        }
        assert_eq!(app.0.quotes.len(), 1);
        let word = app.0.quotes[0].clone();
        assert!(!word.contains(' ') && reply.contains(&word), "one word quoted: {word:?}");
        if let Ok(out) = std::env::var("BP_QUOTE_SNAP") {
            app.0.input = "đổi luôn chỗ gọi".into();
            let sent = session::join_quotes("Quoted from Claude Code's reply", &[reply.to_string()], "cả chỗ gọi nữa nhé");
            app.0.sessions[0].items.push(Item::User(sent));
            snapshot::render(&mut app.0, 460.0, 600.0, true, std::path::Path::new(&out), |_| false).unwrap();
        }
        let msg = session::join_quotes("Quoted from Claude Code's reply", &app.0.quotes, "đổi luôn chỗ gọi");
        let (quotes, rest) = session::split_quotes(&msg);
        assert_eq!((quotes[0].1.as_str(), rest.as_str()), (word.as_str(), "đổi luôn chỗ gọi"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Ảnh đã gửi hiện ô thu nhỏ trong tin; bấm vào thì báo app mở ảnh. Ảnh `BP_SENT_IMG_SNAP` để xem bằng mắt.
    #[test]
    fn sent_images_show_and_open() {
        let dir = std::env::temp_dir().join(format!("bp-sent-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let icon = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/icon/icon.png");
        let mut app = Host(ChatApp::with_settings(dir.clone(), Settings::default()));
        app.0.sessions[0].items.push(Item::User(session::join_images("xem ảnh này", &[icon.clone()])));
        let mut target = Offscreen::new(460.0, 600.0, 1.0).unwrap();
        let mut ctx = Context::new(Theme::dark());
        for _ in 0..4 {
            ctx.frame(&mut target, &mut app);
        }
        assert!(app.0.msg_thumbs.get_sized(&icon, 110.0, 76.0).is_some(), "thumbnail decoded");
        // Bấm dò từ trên xuống ở cột bên phải (bong bóng tin người dùng nằm sát phải) tới khi trúng ảnh.
        'scan: for y in (60..400).step_by(8) {
            for x in [300.0, 360.0, 400.0] {
                ctx.input.pointer = Some((x, y as f32));
                ctx.input.pressed = true;
                ctx.input.down = true;
                ctx.frame(&mut target, &mut app);
                ctx.input.pressed = false;
                ctx.input.down = false;
                ctx.input.released = true;
                ctx.frame(&mut target, &mut app);
                ctx.input.released = false;
                if !app.0.open_requests.is_empty() {
                    break 'scan;
                }
            }
        }
        assert_eq!(app.0.open_requests, vec![icon.clone()]);
        if let Ok(out) = std::env::var("BP_SENT_IMG_SNAP") {
            snapshot::render(&mut app.0, 460.0, 400.0, true, std::path::Path::new(&out), |_| false).unwrap();
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Kéo chọn xuyên các đoạn / dòng danh sách của câu trả lời rồi Cmd+C: chép đủ các dòng (trước đây chỉ
    /// chọn được trong một dòng). Ảnh `BP_SELECT_SNAP` để xem vùng tô bằng mắt.
    #[test]
    fn selecting_across_reply_lines_copies_them() {
        let dir = std::env::temp_dir().join(format!("bp-sel-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = Host(ChatApp::with_settings(dir.clone(), Settings::default()));
        app.0.sessions[0].items.push(Item::Text("Đã sửa xong:\n\n- đổi tên hàm\n- thêm test\n- cập nhật README".into()));
        let mut target = Offscreen::new(460.0, 600.0, 1.0).unwrap();
        let mut ctx = Context::new(Theme::dark());
        for _ in 0..4 {
            ctx.frame(&mut target, &mut app);
        }
        // Dòng đầu của câu trả lời: chuột phải dò từ trên xuống (trích cả tin = trúng câu trả lời).
        let mut top = None;
        for y in (40..400).step_by(4) {
            ctx.input.pointer = Some((70.0, y as f32));
            ctx.input.secondary = true;
            ctx.frame(&mut target, &mut app);
            ctx.input.secondary = false;
            ctx.frame(&mut target, &mut app);
            if !app.0.quotes.is_empty() {
                top = Some(y as f32);
                break;
            }
        }
        let y = top.expect("found the reply") + 4.0;
        app.0.quotes.clear();
        ctx.input.pointer = Some((66.0, y));
        (ctx.input.pressed, ctx.input.down) = (true, true);
        ctx.frame(&mut target, &mut app);
        ctx.input.pointer = Some((420.0, y + 110.0));
        ctx.frame(&mut target, &mut app);
        (ctx.input.released, ctx.input.down) = (true, false);
        ctx.frame(&mut target, &mut app);
        if let Ok(out) = std::env::var("BP_SELECT_SNAP") {
            let snap = target.snapshot();
            snapshot::write_png(std::path::Path::new(&out), snap.width, snap.height, &snap.pixels).unwrap();
        }
        ctx.input.keys.push(cpui::Key::Copy);
        let copied = ctx.frame(&mut target, &mut app).clipboard.unwrap_or_default();
        assert!(copied.contains("đổi tên hàm") && copied.contains("thêm test") && copied.contains("cập nhật README"), "{copied:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Kéo thanh nắm ở mép trên ô soạn: lên thì ô cao thêm, xuống thì thấp lại (tối thiểu mặc định), bấm đúp về
    /// mặc định. Ảnh `BP_COMPOSER_SNAP` để xem bằng mắt.
    #[test]
    fn composer_resizes_by_dragging_its_top_edge() {
        let dir = std::env::temp_dir().join(format!("bp-grip-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = Host(ChatApp::with_settings(dir.clone(), Settings::default()));
        let mut target = Offscreen::new(460.0, 700.0, 1.0).unwrap();
        let mut ctx = Context::new(Theme::dark());
        for _ in 0..4 {
            ctx.frame(&mut target, &mut app);
        }
        let mut drag = |ctx: &mut Context, app: &mut Host, from: f32, to: f32| {
            ctx.input.pointer = Some((230.0, from));
            (ctx.input.pressed, ctx.input.down) = (true, true);
            ctx.frame(&mut target, app);
            ctx.input.pressed = false;
            ctx.input.pointer = Some((230.0, to));
            ctx.frame(&mut target, app);
            (ctx.input.released, ctx.input.down) = (true, false);
            ctx.frame(&mut target, app);
            ctx.input.released = false;
            ctx.frame(&mut target, app);
        };
        // Tìm thanh nắm: dò từ dưới lên, kéo lên 100 px tới khi số dòng đổi.
        let mut grip = None;
        for y in (300..690).rev().step_by(2) {
            drag(&mut ctx, &mut app, y as f32, y as f32 - 100.0);
            if app.0.input_rows != view::INPUT_ROWS {
                grip = Some(y as f32);
                break;
            }
        }
        let y = grip.expect("found the grip");
        assert_eq!(app.0.input_rows, view::INPUT_ROWS + 5, "100 px up = 5 rows of 20");
        if let Ok(out) = std::env::var("BP_COMPOSER_SNAP") {
            snapshot::render(&mut app.0, 460.0, 700.0, true, std::path::Path::new(&out), |_| false).unwrap();
        }
        // Thanh nắm đã lên 100 px theo ô; kéo xuống thật xa: về tối thiểu.
        drag(&mut ctx, &mut app, y - 100.0, y + 400.0);
        assert_eq!(app.0.input_rows, view::INPUT_ROWS);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
