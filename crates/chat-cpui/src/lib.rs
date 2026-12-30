//! Bản thử: khung chat AI của Branchpad viết lại bằng CPUI.
//!
//! GPUI và CPUI đều giữ vòng lặp sự kiện chính và cửa sổ riêng nên không vẽ chung một cửa sổ được;
//! bản thử chạy thành cửa sổ riêng cho một repo, dùng lại `branchpad-agent` (chạy CLI) và lịch sử
//! phiên của `branchpad-core` (mở được phiên đã chat trong Branchpad và ngược lại).
//!
//! Chạy: `cargo run --release -p branchpad-chat -- /đường/dẫn/repo`.
//! Dùng làm thư viện: [`ChatApp::show`] vẽ khung chat trong một vùng của app khác (panel AI của `crates/app`).

pub mod bmp;
// Chữ trên giao diện dùng chung với app (`crates/app/locales`, key `agent.*`).
#[path = "../../app/src/i18n.rs"]
pub mod i18n;
pub mod icons;
pub mod markdown;
pub mod quota;
pub mod session;
pub mod snapshot;
pub mod thumb;
pub mod view;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};

use branchpad_agent::{AgentRun, CliKind, QuotaItem, RunOptions, Secret};
use branchpad_core::agent_history::{self, SessionSummary};
use branchpad_core::Settings;
use cpui::{App, Ui};

use session::{Item, Session, TurnDone};

/// Kết quả việc chạy nền lúc mở app: CLI tìm thấy, token Claude.
pub struct Detected {
    bins: Vec<(CliKind, PathBuf)>,
    token: Option<Secret>,
}

/// Kết quả các việc chạy nền khác (chạy CLI, đọc đĩa): về luồng giao diện qua một kênh chung.
enum Bg {
    Quota(CliKind, Result<Vec<QuotaItem>, String>),
    AgyModels(Vec<(String, String)>),
    /// Danh sách phiên đã lưu (đọc khi mở lịch sử) hoặc lỗi đọc / xoá.
    History(Result<Vec<SessionSummary>, String>),
}

/// File / thư mục đang kéo trong cửa sổ (từ cây file của app): thả vào panel thì ảnh được đính kèm, còn lại chèn
/// `@đường/dẫn` vào ô soạn.
#[derive(Clone, Debug, PartialEq)]
pub struct FileDrag(pub Vec<PathBuf>);

/// Việc khung chat nhờ app làm (app đọc rồi xoá sau mỗi lần vẽ).
#[derive(Clone, Debug, PartialEq)]
pub enum Request {
    /// Mở file trong trình soạn (ảnh đã gửi, link tới file trong repo).
    OpenFile(PathBuf),
    /// Hiện diff thư mục làm việc của file (đường dẫn tương đối so với repo) ở khung chi tiết.
    ShowDiff(String),
    /// Mở thư mục thành tab repo (worktree AI đang làm việc).
    OpenRepo(PathBuf),
    OpenSettings,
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
    /// Phiên đã lưu: `None` = đang đọc, `Err` = lỗi đọc / xoá.
    pub history: Option<Result<Vec<SessionSummary>, String>>,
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
    pub finished_turns: Vec<TurnDone>,
    /// Bề rộng panel lần vẽ trước (ẩn bớt chữ khi hẹp).
    pub panel_w: f32,
    /// Vùng panel trên cửa sổ (nhận ảnh kéo thả vào).
    pub panel_rect: cpui::Rect,
    /// Ảnh đính kèm chờ gửi cùng tin nhắn kế tiếp (nút đính kèm / kéo thả từ Finder / dán Cmd+V).
    pub images: Vec<PathBuf>,
    /// Lỗi đính kèm ảnh (file không phải ảnh, không lưu được ảnh dán).
    pub image_error: Option<String>,
    /// Ảnh thu nhỏ trong các tin đã gửi (110×76, bộ đệm riêng để không bị xoá khi đổi ảnh đính kèm).
    pub msg_thumbs: thumb::Thumbs,
    /// Việc nhờ app làm (mở file, xem diff, mở worktree, mở Cài đặt).
    pub requests: Vec<Request>,
    /// Số dòng ô soạn tin người dùng kéo thanh nắm ở mép trên để đặt; 0 = tự giãn theo nội dung (bấm đúp thanh
    /// nắm để về tự giãn). Nhớ theo repo.
    pub input_rows: u32,
    /// Đang kéo thanh nắm: (y lúc bấm, số dòng lúc bấm).
    pub input_resize: Option<(f32, u32)>,
    /// Bề rộng ô nhập lần vẽ trước (đếm dòng tự xuống khi tự giãn).
    input_w: f32,
    /// Chiều cao ô soạn ở khung trước (để test xem ô có tự cao lên).
    input_h: f32,
    /// Đoạn trích dẫn chờ gửi kèm tin nhắn kế tiếp (chuột phải lên câu trả lời của AI), hiện thành thẻ trên ô soạn.
    pub quotes: Vec<String>,
    /// File / thư mục đính kèm (kéo vào panel), hiện thành chip trên ô soạn; gửi đi thành dòng `@đường/dẫn` đầu tin.
    pub files: Vec<PathBuf>,
    /// Đưa con trỏ vào ô soạn ở khung tới (trích dẫn, bấm gợi ý, phiên mới, mở panel).
    pub focus_composer: bool,
    /// Ảnh thu nhỏ của các ảnh đính kèm (giải mã một lần).
    pub thumbs: thumb::Thumbs,
    /// Model của agy (lấy bằng `agy models` ở luồng nền).
    pub agy_models: Vec<(String, String)>,
    /// Hạn mức gói theo CLI.
    pub quota: HashMap<CliKind, quota::Quota>,
    /// File kéo từ cây file đang ở trên panel (khung trước): viền màu nhấn báo thả được.
    drop_hover: bool,
    bg_tx: Sender<Bg>,
    bg_rx: Receiver<Bg>,
}

/// CLI cho phiên mới: theo Cài đặt, "Auto" thì CLI đầu tiên có trên máy, không có thì Claude.
fn default_cli(setting: &str, bins: &[(CliKind, PathBuf)]) -> CliKind {
    CliKind::from_id(setting).or_else(|| CliKind::ALL.into_iter().find(|k| bins.iter().any(|(b, _)| b == k))).unwrap_or_default()
}

impl ChatApp {
    pub fn new(repo: PathBuf) -> Self {
        Self::with_settings(repo, Settings::load())
    }

    /// Như [`ChatApp::new`] với cài đặt cho trước (app có file cài đặt riêng).
    pub fn with_settings(repo: PathBuf, settings: Settings) -> Self {
        let history_dir = agent_history::default_base().map(|b| agent_history::history_dir(&b, &repo));
        let cli = default_cli(&settings.agent_cli, &[]);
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
        let (bg_tx, bg_rx) = mpsc::channel();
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
            history: None,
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
            files: Vec::new(),
            input_rows,
            input_resize: None,
            input_w: 0.0,
            input_h: 0.0,
            msg_thumbs: thumb::Thumbs::default(),
            requests: Vec::new(),
            focus_composer: false,
            agy_models: Vec::new(),
            quota: HashMap::new(),
            drop_hover: false,
            bg_tx,
            bg_rx,
            bench: None,
            bench_scroll: 0.0,
        }
    }

    /// Cài đặt AI đổi trong màn Cài đặt (CLI mặc định, đường dẫn, model, quyền shell, token Claude):
    /// nhận cài đặt mới và dò lại CLI + đọc lại token ở lần vẽ tới; dò xong thì phiên trống theo CLI mặc định mới.
    pub fn apply_settings(&mut self, s: &Settings) {
        self.settings.agent_cli = s.agent_cli.clone();
        self.settings.claude_path = s.claude_path.clone();
        self.settings.codex_path = s.codex_path.clone();
        self.settings.agy_path = s.agy_path.clone();
        self.settings.claude_model = s.claude_model.clone();
        self.settings.codex_model = s.codex_model.clone();
        self.settings.agy_model = s.agy_model.clone();
        self.settings.agent_allow_shell = s.agent_allow_shell;
        let cli = self.default_cli();
        for s in self.sessions.iter_mut().filter(|s| s.is_blank()) {
            s.cli = cli;
        }
        if self.detect.is_none() {
            self.bins.clear();
            self.detect_started = false;
        }
    }

    fn binary(&self, kind: CliKind) -> Option<&PathBuf> {
        self.bins.iter().find(|(k, _)| *k == kind).map(|(_, p)| p)
    }

    /// Đã dò xong mà không thấy CLI `kind` trên máy.
    pub(crate) fn missing(&self, kind: CliKind) -> bool {
        self.detect_started && self.detect.is_none() && self.binary(kind).is_none()
    }

    pub(crate) fn default_cli(&self) -> CliKind {
        default_cli(&self.settings.agent_cli, &self.bins)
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

    /// Thư mục worktree riêng của phiên (khác repo đang mở), nếu có.
    pub(crate) fn worktree_dir(&self, s: &Session) -> Option<PathBuf> {
        (!s.run_dir.as_os_str().is_empty() && s.run_dir != self.repo).then(|| s.run_dir.clone())
    }

    /// Chạy `job` ở luồng nền; kết quả về `drain_events` (đánh thức vòng lặp giao diện).
    fn spawn_bg(&self, job: impl FnOnce() -> Option<Bg> + Send + 'static) {
        let (tx, waker) = (self.bg_tx.clone(), self.waker.clone());
        std::thread::spawn(move || {
            if let Some(r) = job() {
                let _ = tx.send(r);
                if let Some(w) = waker {
                    w.wake();
                }
            }
        });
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

    /// Dò xong CLI: phiên trống theo CLI mặc định (Auto = CLI có trên máy), lấy model của agy, hạn mức gói.
    fn detected(&mut self, d: Detected) {
        self.bins = d.bins;
        self.token = d.token;
        self.detect = None;
        let cli = self.default_cli();
        for s in self.sessions.iter_mut().filter(|s| s.is_blank()) {
            s.cli = cli;
        }
        if self.agy_models.is_empty() {
            if let Some(bin) = self.binary(CliKind::Agy).cloned() {
                self.spawn_bg(move || Some(Bg::AgyModels(branchpad_agent::list_models(CliKind::Agy, &bin))));
            }
        }
        self.refresh_quota(self.sessions[self.active].cli, false);
    }

    /// Lấy hạn mức gói của `kind` ở luồng nền. `force = false`: bỏ qua nếu vừa lấy (< 5 phút).
    pub fn refresh_quota(&mut self, kind: CliKind, force: bool) {
        // Test không chạy CLI / gọi mạng thật (dò CLI trong test vẫn có thể thấy CLI trên máy).
        if kind == CliKind::Codex || cfg!(test) {
            return;
        }
        let Some(binary) = self.binary(kind).cloned() else { return };
        let token = if kind == CliKind::Claude { self.token.clone() } else { None };
        let q = self.quota.entry(kind).or_default();
        if !q.wants(force, branchpad_core::now_unix()) {
            return;
        }
        q.loading = true;
        self.spawn_bg(move || Some(Bg::Quota(kind, branchpad_agent::fetch_quota(kind, &binary, token.as_ref()))));
    }

    /// Panel vừa mở: con trỏ vào ô soạn, lấy hạn mức gói nếu đã cũ.
    pub fn opened(&mut self) {
        self.focus_composer = true;
        self.refresh_quota(self.sessions[self.active].cli, false);
    }

    /// Đọc mọi sự kiện đã tới (thread nền đã gọi `wake`).
    fn drain_events(&mut self) {
        if let Some(d) = self.detect.as_ref().and_then(|r| r.try_recv().ok()) {
            self.detected(d);
        }
        while let Ok(r) = self.bg_rx.try_recv() {
            match r {
                Bg::Quota(kind, result) => {
                    let q = self.quota.entry(kind).or_default();
                    q.loading = false;
                    q.at = branchpad_core::now_unix();
                    match result {
                        Ok(items) => {
                            q.items = items;
                            q.error = None;
                        }
                        Err(e) => {
                            eprintln!("branchpad-chat: cannot read {} quota: {e}", kind.label());
                            q.error = Some(e);
                        }
                    }
                }
                Bg::AgyModels(models) => self.agy_models = models,
                Bg::History(h) => self.history = Some(h),
            }
        }
        let allow_shell = self.settings.agent_allow_shell;
        let mut finished = Vec::new();
        for (i, s) in self.sessions.iter_mut().enumerate() {
            let evs: Vec<_> = s.events.as_ref().map(|rx| rx.try_iter().collect()).unwrap_or_default();
            let mut save = false;
            for ev in evs {
                save |= matches!(ev, branchpad_agent::AgentEvent::Started { .. });
                if let Some(done) = s.apply(ev, &self.repo, allow_shell) {
                    finished.push((i, done));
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
        for (i, done) in finished {
            // Hết lượt: hạn mức gói vừa bị dùng, lấy lại.
            self.refresh_quota(self.sessions[i].cli, true);
            // Báo app (chấm tab repo / Dock / thanh thông báo); bấm Dừng thì không.
            let stopped = done.stopped;
            if !stopped {
                self.finished_turns.push(done);
            }
            // Như bản GPUI: lượt xong (kể cả lỗi) thì gửi tin chờ kế tiếp; bấm Dừng thì giữ hàng chờ lại.
            let s = &mut self.sessions[i];
            let send_now = std::mem::take(&mut s.send_now);
            if !s.queued.is_empty() && (!stopped || send_now) {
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
        // Không hỏi tiếp được (phiên chỉ xem từ lịch sử, lượt đầu chưa chạy được): bắt đầu lại từ đầu.
        if s.cli_session.is_none() {
            s.clear_conversation();
        }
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

    /// Các lượt vừa xong từ lần gọi trước.
    pub fn take_finished(&mut self) -> Vec<TurnDone> {
        std::mem::take(&mut self.finished_turns)
    }

    /// Thêm ảnh đính kèm; file không phải ảnh thì báo. BMP đổi sang PNG trong thư mục đính kèm (AI không đọc được BMP).
    pub fn attach(&mut self, paths: Vec<PathBuf>) {
        let (ok, bad): (Vec<PathBuf>, Vec<PathBuf>) = paths.into_iter().partition(|p| session::is_image_file(p));
        self.image_error = (!bad.is_empty()).then(|| t!("agent.images.not_image").to_string());
        let dir = agent_history::attachments_dir().unwrap_or_else(std::env::temp_dir);
        for p in ok {
            let Some(p) = bmp::attachable(&p, &dir) else {
                self.image_error = Some(t!("agent.images.bmp_failed").to_string());
                continue;
            };
            if !self.images.contains(&p) {
                self.images.push(p);
            }
        }
    }

    /// File / thư mục thả vào panel (từ cây file hoặc trình quản lý file): ảnh đính kèm như ảnh, còn lại thành chip
    /// trên ô soạn, rồi đưa con trỏ vào ô soạn.
    pub fn drop_paths(&mut self, paths: Vec<PathBuf>) {
        let (images, others): (Vec<PathBuf>, Vec<PathBuf>) = paths.into_iter().partition(|p| session::is_image_file(p));
        if !images.is_empty() {
            self.attach(images);
        }
        for p in others {
            if !self.files.contains(&p) {
                self.files.push(p);
            }
        }
        self.show_history = false;
        self.focus_composer = true;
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

        let ring = self.drop_hover.then(|| self.chrome(ui).primary);
        let mut panel = ui.column().fill().overflow_hidden();
        if let Some(c) = ring {
            panel = panel.border(2, c);
        }
        let (_, frame) = panel.children_with_response(|ui| {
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
        // File kéo từ cây file của app thả vào panel.
        let mut target = ui.drop_target::<FileDrag>(&frame);
        let hover = target.hovered();
        if let Some(FileDrag(paths)) = target.drop() {
            self.drop_paths(paths);
        }
        if hover != self.drop_hover {
            self.drop_hover = hover;
            ui.request_repaint();
        }
        // File kéo từ Finder / trình quản lý file thả vào panel: ảnh đính kèm (cả khi AI đang chạy: gửi kèm tin nhắn
        // xếp hàng), file khác thành `@đường/dẫn` trong ô soạn như kéo từ cây file.
        let dropped = ui.dropped_files().to_vec();
        if !dropped.is_empty() {
            let r = self.panel_rect;
            let over = ui.input().pointer.is_none_or(|(x, y)| x >= r.x && y >= r.y && x < r.x + r.w && y < r.y + r.h);
            if over {
                self.drop_paths(dropped);
            }
        }
    }
}

impl ChatApp {
    /// Phiên mới (nút "+"): CLI mặc định; phiên đang chọn còn trống thì dùng luôn, không mở thêm tab.
    pub fn new_session(&mut self) {
        self.show_history = false;
        self.focus_composer = true;
        if self.current().is_blank() {
            return;
        }
        self.sessions.push(Session::new(self.next_id, self.default_cli()));
        self.next_id += 1;
        self.active = self.sessions.len() - 1;
    }

    /// Model chọn được: có sẵn của CLI (agy: lấy từ `agy models`) + model trong Cài đặt.
    pub(crate) fn models(&self, kind: CliKind) -> Vec<(String, String)> {
        let mut list: Vec<(String, String)> = match kind {
            CliKind::Agy => self.agy_models.clone(),
            _ => kind.builtin_models().iter().map(|(v, l)| (v.to_string(), l.to_string())).collect(),
        };
        if let Some(m) = self.config_model(kind) {
            if !list.iter().any(|(v, _)| *v == m) {
                list.insert(0, (m.clone(), m));
            }
        }
        list
    }

    /// Nút lịch sử: bật / tắt danh sách phiên đã lưu (đọc lại ở luồng nền mỗi lần mở).
    pub(crate) fn toggle_history(&mut self) {
        self.show_history = !self.show_history;
        if !self.show_history {
            return;
        }
        self.history = None;
        let dir = self.history_dir.clone();
        self.spawn_bg(move || {
            Some(Bg::History(match dir {
                Some(d) => agent_history::list_sessions(&d).map_err(|e| e.to_string()),
                None => Ok(Vec::new()),
            }))
        });
    }

    /// Mở một phiên đã lưu thành tab (đã mở thì chuyển sang tab đó; tab đang chọn còn trống thì thay luôn).
    pub(crate) fn open_history(&mut self, id: &str) {
        if let Some(i) = self.sessions.iter().position(|s| s.record_id == id) {
            self.active = i;
            self.show_history = false;
            return;
        }
        let Some(dir) = self.history_dir.as_deref() else { return };
        match agent_history::load_session(dir, id) {
            Ok(record) => {
                let s = Session::from_record(self.next_id, record);
                self.next_id += 1;
                if self.sessions[self.active].is_blank() {
                    self.sessions[self.active] = s;
                } else {
                    self.sessions.push(s);
                    self.active = self.sessions.len() - 1;
                }
                self.show_history = false;
            }
            Err(e) => self.history = Some(Err(e.to_string())),
        }
    }

    /// Xoá một phiên khỏi lịch sử (bỏ khỏi danh sách ngay, xoá file ở luồng nền).
    pub(crate) fn delete_history(&mut self, id: String) {
        let Some(dir) = self.history_dir.clone() else { return };
        if let Some(Ok(list)) = &mut self.history {
            list.retain(|h| h.id != id);
        }
        self.spawn_bg(move || agent_history::delete_session(&dir, &id).err().map(|e| Bg::History(Err(e.to_string()))));
    }

    /// Bấm link trong khung chat: URL mở bằng trình duyệt; đường dẫn file trong repo / nơi AI chạy (có thể kèm
    /// `#L10` / `:10`) mở trong trình soạn.
    fn open_link(&mut self, target: &str, run_dir: &Path) {
        if ["http://", "https://", "mailto:"].iter().any(|p| target.starts_with(p)) {
            if let Err(e) = std::process::Command::new("open").arg(target).spawn() {
                eprintln!("branchpad-chat: cannot open {target}: {e}");
            }
            return;
        }
        let path = target.strip_prefix("file://").unwrap_or(target);
        let path = path.split('#').next().unwrap_or(path);
        // `src/lib.rs:42` / `src/lib.rs:42:7`: bỏ số dòng / cột.
        let mut path = path;
        while let Some((head, tail)) = path.rsplit_once(':') {
            if tail.is_empty() || !tail.bytes().all(|b| b.is_ascii_digit()) {
                break;
            }
            path = head;
        }
        let bases = [run_dir, self.repo.as_path()];
        let found = bases.iter().filter(|b| !b.as_os_str().is_empty()).map(|b| b.join(path)).find(|p| p.is_file() && bases.iter().any(|b| !b.as_os_str().is_empty() && p.starts_with(b)));
        if let Some(p) = found {
            self.requests.push(Request::OpenFile(p));
        }
    }

    fn chat(&mut self, ui: &mut Ui<'_>) {
        let c = self.chrome(ui);
        let kind = self.sessions[self.active].cli;
        if self.missing(kind) {
            self.missing_cli(ui, kind, &c);
            return;
        }
        if self.sessions[self.active].items.is_empty() {
            if let Some(text) = self.welcome(ui, &c) {
                self.input = text.to_string();
                self.focus_composer = true;
            }
            return;
        }
        let worktree = self.worktree_dir(&self.sessions[self.active]);
        let s = &mut self.sessions[self.active];
        let running = s.is_running();
        let mut acts: Vec<view::Act> = Vec::new();
        // Vừa bấm nút cuộn xuống cuối ở khung hình trước.
        let to_end = std::mem::take(&mut s.view.to_end);
        let ((area, jump), frame) = ui.stack().w_fill().h_fill().children_with_response(|ui| {
        let (_, area) = ui.scroll().w_fill().h_fill().px(20).py(12).stick_to_end().children_with_response(|ui| {
            // Ảo hoá tự làm cho dòng cao thấp khác nhau (`ui.list` của CPUI chỉ nhận dòng cao bằng nhau):
            // chỉ dựng các dòng trong vùng nhìn thấy (± một màn), phần còn lại là khoảng trống đúng chiều cao.
            let rows = chat_rows(&s.items);
            let n = rows.len();
            // CPUI 0.1.4 trả kích thước 0×0 cho chính vùng cuộn: lấy kích thước từ khối bọc ngoài.
            let (viewport, width) = s.view.frame.map_or((0.0, 0.0), |f| (f.rect().h, f.rect().w));
            let offset = if to_end {
                // Dựng sẵn các dòng cuối ngay khung hình này để nhảy tới không bị nháy trống.
                (rows.iter().map(|r| s.view.height(r.0)).sum::<f32>() - viewport).max(0.0)
            } else {
                s.view.area.map_or(0.0, |a| ui.scroll_offset(&a))
            };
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
                // Dòng chưa đo (tin mới rất dài, vừa đổi bề rộng) có thể cao hơn ước lượng nhiều màn: vị trí cuộn thật
                // vượt quá tổng ước lượng thì không dòng nào được dựng, nên không bao giờ đo được và khung hình nhảy
                // qua lại mãi. Chặn lại để các dòng cuối luôn được dựng.
                let total: f32 = rows.iter().map(|r| s.view.height(r.0)).sum();
                let offset = offset.min((total - viewport).max(0.0));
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
                if to_end || s.view.area.is_some_and(|a| ui.is_scrolled_to_end(&a)) {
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
        let away = s.view.primed && !to_end && !ui.is_scrolled_to_end(&area);
        let jump = away && view::to_end_button(ui, &c);
        (area, jump)
        });
        s.view.area = Some(area);
        if to_end {
            ui.scroll_to_end(&area);
        }
        if jump {
            s.view.to_end = true;
            ui.request_repaint();
        }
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
        let run_dir = s.run_dir.clone();
        let mut links = Vec::new();
        for a in &acts {
            match a {
                view::Act::Open(p) => self.requests.push(Request::OpenFile(p.clone())),
                // File AI sửa trong worktree riêng: mở worktree thành tab để xem diff ở đó (bản GPUI).
                view::Act::ViewDiff(rel) => self.requests.push(match &worktree {
                    Some(dir) => Request::OpenRepo(dir.clone()),
                    None => Request::ShowDiff(rel.clone()),
                }),
                view::Act::Link(target) => links.push(target.clone()),
                view::Act::Quote(q) => {
                    if !self.quotes.contains(q) {
                        self.quotes.push(q.clone());
                    }
                    self.focus_composer = true;
                }
                _ => {}
            }
        }
        view::apply(&mut self.sessions[self.active], acts);
        for target in links {
            self.open_link(&target, &run_dir);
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
    fn dropping_files_attaches_images_and_mentions_others() {
        let dir = std::env::temp_dir().join(format!("bp-img-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let png = dir.join("shot.png");
        std::fs::write(&png, b"\x89PNG").unwrap();
        let txt = dir.join("note.txt");
        std::fs::write(&txt, "x").unwrap();
        let mut app = Host(with_cli(ChatApp::with_settings(dir.clone(), Settings::default())));
        let mut target = Offscreen::new(420.0, 700.0, 1.0).unwrap();
        let mut ctx = Context::new(Theme::dark());
        ctx.frame(&mut target, &mut app);
        ctx.frame(&mut target, &mut app);
        ctx.input.pointer = Some((200.0, 400.0));
        ctx.input.dropped = vec![png.clone(), txt.clone()];
        ctx.frame(&mut target, &mut app);
        ctx.input.dropped.clear();
        ctx.frame(&mut target, &mut app);
        assert_eq!(app.0.images, vec![png.clone()]);
        assert!(app.0.image_error.is_none(), "non-image is not an error");
        assert_eq!(app.0.files, vec![txt.clone()], "non-image becomes a file chip");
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
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("Cargo.toml"), "").unwrap();
        app.drop_paths(vec![dir.join("Cargo.toml"), dir.join("src")]);
        assert_eq!(app.files.len(), 2, "file chips");
        // Tin đã gửi kèm chip file.
        app.sessions[0].items.push(Item::User(session::join_mentions(&["@Cargo.toml".into(), "@src/".into()], "xem giúp hai file này")));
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

    /// Có sẵn CLI (không dò trên máy): máy không cài `claude` (CI) thì khung chat hiện màn "thiếu CLI" thay cho
    /// cuộc chat, các test bấm vào tin nhắn không trúng gì.
    fn with_cli(mut app: ChatApp) -> ChatApp {
        app.bins = vec![(CliKind::Claude, PathBuf::from("/usr/bin/true"))];
        app
    }

    /// Cuộn lên thì hiện nút cuộn xuống cuối; bấm thì về cuối, nút ẩn và lại bám theo tin mới. Ảnh
    /// `BP_TO_END_SNAP` (`.dark.png` / `.light.png`) để xem bằng mắt.
    #[test]
    fn button_scrolls_back_to_the_end() {
        struct Probe(Host, bool);
        impl App for Probe {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                self.0.ui(ui);
                self.1 = self.0.0.sessions[0].view.area.is_some_and(|a| ui.is_scrolled_to_end(&a));
            }
        }
        for dark in [true, false] {
            let mut app = Probe(Host(with_cli(ChatApp::with_settings(std::env::temp_dir(), Settings::default()))), false);
            for i in 0..40 {
                app.0.0.sessions[0].items.push(Item::User(format!("Câu hỏi {i}")));
                app.0.0.sessions[0].items.push(Item::Text(format!("Trả lời {i}: đoạn chữ đủ dài để xuống dòng trong khung chat hẹp của panel AI.")));
            }
            let mut target = Offscreen::new(460.0, 600.0, 1.0).unwrap();
            let mut ctx = Context::new(if dark { Theme::dark() } else { Theme::light() });
            let frames = |ctx: &mut Context, app: &mut Probe, target: &mut Offscreen| {
                for _ in 0..4 {
                    ctx.frame(target, app);
                }
            };
            frames(&mut ctx, &mut app, &mut target);
            assert!(app.1, "opens at the end");
            app.0.0.bench_scroll = -1500.0;
            frames(&mut ctx, &mut app, &mut target);
            assert!(!app.1, "scrolled away");
            let r = app.0.0.sessions[0].view.frame.unwrap().rect();
            let button = (r.x + r.w / 2.0, r.y + r.h - 12.0 - 16.0);
            if let Ok(out) = std::env::var("BP_TO_END_SNAP") {
                let snap = target.snapshot();
                let out = format!("{out}.{}.png", if dark { "dark" } else { "light" });
                snapshot::write_png(std::path::Path::new(&out), snap.width, snap.height, &snap.pixels).unwrap();
            }
            ctx.input.pointer = Some(button);
            ctx.frame(&mut target, &mut app);
            ctx.input.pressed = true;
            ctx.input.down = true;
            ctx.frame(&mut target, &mut app);
            ctx.input.pressed = false;
            ctx.input.down = false;
            ctx.input.released = true;
            ctx.frame(&mut target, &mut app);
            ctx.input.released = false;
            frames(&mut ctx, &mut app, &mut target);
            assert!(app.1, "the button scrolls to the end");
            app.0.0.sessions[0].items.push(Item::Text("Tin mới\n\ndài\n\nra".into()));
            frames(&mut ctx, &mut app, &mut target);
            assert!(app.1, "follows new messages again");
        }
    }

    /// Tin trả lời cao hơn nhiều màn tới một lần (hoặc tới lúc khung chat đang ẩn): vẫn bám cuối, cuộn được, và
    /// đứng yên chứ không nhảy qua lại vì dòng mới chưa đo chỉ có chiều cao ước lượng.
    #[test]
    fn a_very_tall_reply_stays_scrollable() {
        struct Probe(Host, bool, f32, bool);
        impl App for Probe {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                if self.3 {
                    self.0.0.poll();
                    return;
                }
                self.0.ui(ui);
                if let Some(a) = self.0.0.sessions[0].view.area {
                    self.1 = ui.is_scrolled_to_end(&a);
                    self.2 = ui.scroll_offset(&a);
                }
            }
        }
        let song = "## Bài hát\n\n**Style:** `Tet dance pop`\n\n```\n[Verse]\nTing ting! Xuân sang rồi\nCháu chúc bác cười\n```\n\n".repeat(60);
        for hidden in [false, true] {
            for (w, h) in [(460.0, 600.0), (1530.0, 1370.0)] {
                let mut app = Probe(Host(with_cli(ChatApp::with_settings(std::env::temp_dir(), Settings::default()))), false, 0.0, false);
                let items = |app: &mut Probe, new: Vec<Item>| app.0.0.sessions[0].items.extend(new);
                items(&mut app, vec![Item::User("ý tưởng".into()), Item::Text("Dạ, 5 ý tưởng.\n\n".repeat(30)), Item::TurnEnd { ok: true, text: "Done".into() }]);
                let mut target = Offscreen::new(w, h, 1.0).unwrap();
                let mut ctx = Context::new(Theme::dark());
                for _ in 0..6 {
                    ctx.frame(&mut target, &mut app);
                }
                items(&mut app, vec![Item::User("viết lời".into())]);
                for _ in 0..4 {
                    ctx.frame(&mut target, &mut app);
                }
                app.3 = hidden;
                ctx.frame(&mut target, &mut app);
                items(&mut app, vec![Item::Text(song.clone()), Item::TurnEnd { ok: true, text: "Done".into() }]);
                ctx.frame(&mut target, &mut app);
                app.3 = false;
                let mut trace = Vec::new();
                for _ in 0..12 {
                    ctx.frame(&mut target, &mut app);
                    trace.push((app.1, app.2));
                }
                let case = format!("hidden {hidden} {w}x{h}: {trace:?}");
                assert!(app.1 && app.2 > 3.0 * h, "at the end: {case}");
                assert!(trace[4..].iter().all(|t| *t == trace[4]), "settled: {case}");
                app.0.0.bench_scroll = -h;
                let end = app.2;
                for _ in 0..4 {
                    ctx.frame(&mut target, &mut app);
                }
                assert!(!app.1 && (end - h - app.2).abs() < 2.0, "scrolls up from {end} to {}", app.2);
                // Thu hẹp cửa sổ: các dòng cao thêm nhiều màn, vẫn bám cuối và đứng yên.
                app.0.0.sessions[0].view.to_end = true;
                for _ in 0..4 {
                    ctx.frame(&mut target, &mut app);
                }
                let mut target = Offscreen::new(320.0, h, 1.0).unwrap();
                for _ in 0..8 {
                    ctx.frame(&mut target, &mut app);
                }
                let end = app.2;
                app.0.0.bench_scroll = -h;
                for _ in 0..4 {
                    ctx.frame(&mut target, &mut app);
                }
                assert!((end - h - app.2).abs() < 2.0, "after resize: scrolls up from {end} to {}", app.2);
            }
        }
    }

    /// Chuột phải lên câu trả lời của AI: trích cả tin (không bôi đen), hoặc đúng chữ đang chọn (bấm đúp một
    /// từ); thẻ trích dẫn hiện trên ô soạn và ghép vào tin gửi đi. Ảnh `BP_QUOTE_SNAP` để xem bằng mắt.
    #[test]
    fn right_click_quotes_a_reply() {
        let dir = std::env::temp_dir().join(format!("bp-quote-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = Host(with_cli(ChatApp::with_settings(dir.clone(), Settings::default())));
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
        let mut app = Host(with_cli(ChatApp::with_settings(dir.clone(), Settings::default())));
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
                if !app.0.requests.is_empty() {
                    break 'scan;
                }
            }
        }
        assert_eq!(app.0.requests, vec![Request::OpenFile(icon.clone())]);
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
        let mut app = Host(with_cli(ChatApp::with_settings(dir.clone(), Settings::default())));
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

    /// Đã kéo tay ô soạn thấp, gõ / dán nhiều dòng thì ô vẫn tự cao lên theo chữ (cỡ kéo tay là tối thiểu),
    /// tới 60% chiều cao panel; xoá chữ thì về lại cỡ đã kéo; gửi xong thì về cỡ ban đầu.
    #[test]
    fn composer_grows_past_its_dragged_size() {
        let dir = std::env::temp_dir().join(format!("bp-grow-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = Host(with_cli(ChatApp::with_settings(dir.clone(), Settings::default())));
        let mut target = Offscreen::new(460.0, 700.0, 1.0).unwrap();
        let mut ctx = Context::new(Theme::dark());
        app.0.input_rows = view::INPUT_ROWS + 1;
        let mut frames = |ctx: &mut Context, app: &mut Host| {
            for _ in 0..4 {
                ctx.frame(&mut target, app);
            }
        };
        frames(&mut ctx, &mut app);
        let small = app.0.input_h;
        assert!(small > 0.0);
        app.0.input = "một dòng chữ\n".repeat(8);
        frames(&mut ctx, &mut app);
        let tall = app.0.input_h;
        assert!(tall >= small + 5.0 * 15.0, "9 dòng phải cao hơn hẳn 3 dòng: {small} → {tall}");
        // Một đoạn dài không xuống dòng tay: tự xuống dòng theo từ cũng làm ô cao lên.
        app.0.input = "thêm kiểm tra cho hàm đổi tên nhánh khi tên có dấu cách ".repeat(6);
        frames(&mut ctx, &mut app);
        assert!(app.0.input_h > small + 2.0 * 15.0, "đoạn dài: {small} → {}", app.0.input_h);
        // Rất nhiều dòng: dừng ở ~60% panel (700 px; dòng thật cao hơn 20 px chút), phần còn lại cuộn.
        app.0.input = "x\n".repeat(200);
        frames(&mut ctx, &mut app);
        assert!(app.0.input_h <= 700.0 * 0.7, "{}", app.0.input_h);
        if let Ok(out) = std::env::var("BP_GROW_SNAP") {
            app.0.input = "thêm kiểm tra cho hàm đổi tên nhánh khi tên có dấu cách ".repeat(6);
            snapshot::render(&mut app.0, 460.0, 700.0, true, std::path::Path::new(&out), |_| false).unwrap();
        }
        app.0.input.clear();
        frames(&mut ctx, &mut app);
        assert_eq!(app.0.input_h, small, "xoá chữ: về cỡ đã kéo");
        assert_eq!(app.0.input_rows, view::INPUT_ROWS + 1, "không đổi cỡ đã kéo");
        // Gõ nhiều dòng rồi Enter gửi: ô thu về cỡ ban đầu (2 dòng), thấp hơn cả cỡ đã kéo.
        app.0.input = "dòng một\ndòng hai\ndòng ba\ndòng bốn".into();
        frames(&mut ctx, &mut app);
        ctx.input.keys.push(cpui::Key::Enter);
        frames(&mut ctx, &mut app);
        assert!(app.0.input.is_empty(), "{:?}", app.0.input);
        assert!(matches!(app.0.sessions[0].items.first(), Some(Item::User(t)) if t == "dòng một\ndòng hai\ndòng ba\ndòng bốn"));
        assert_eq!(app.0.input_rows, 0);
        assert!(app.0.input_h < small, "gửi xong: {small} → {}", app.0.input_h);
        if let Ok(out) = std::env::var("BP_SENT_SNAP") {
            snapshot::render(&mut app.0, 460.0, 700.0, true, std::path::Path::new(&out), |_| false).unwrap();
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Ô soạn tự giãn theo nội dung (tới 60% panel); kéo thanh nắm ở mép trên: lên thì ô cao thêm, xuống thì thấp lại
    /// (tối thiểu 2 dòng), giữ cỡ đã kéo; bấm đúp về tự giãn. Ảnh `BP_COMPOSER_SNAP` để xem bằng mắt.
    #[test]
    fn composer_resizes_by_dragging_its_top_edge() {
        let dir = std::env::temp_dir().join(format!("bp-grip-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = Host(with_cli(ChatApp::with_settings(dir.clone(), Settings::default())));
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
        // Tìm thanh nắm: dò từ dưới lên, kéo lên 100 px tới khi đặt cỡ tay.
        let mut grip = None;
        for y in (300..690).rev().step_by(2) {
            drag(&mut ctx, &mut app, y as f32, y as f32 - 100.0);
            if app.0.input_rows != 0 {
                grip = Some(y as f32);
                break;
            }
        }
        let y = grip.expect("found the grip");
        assert_eq!(app.0.input_rows, view::INPUT_ROWS + 5, "100 px up = 5 rows of 20");
        if let Ok(out) = std::env::var("BP_COMPOSER_SNAP") {
            snapshot::render(&mut app.0, 460.0, 700.0, true, std::path::Path::new(&out), |_| false).unwrap();
        }
        // Thanh nắm đã lên ~100 px theo ô (cao dòng chữ đổi chút theo font của máy); kéo xuống thật xa: về tối thiểu.
        for dy in (-12..=12).step_by(2) {
            drag(&mut ctx, &mut app, y - 100.0 + dy as f32, y + 400.0);
            if app.0.input_rows == view::INPUT_ROWS {
                break;
            }
        }
        assert_eq!(app.0.input_rows, view::INPUT_ROWS);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// "Auto" chọn CLI đầu tiên có trên máy (bản GPUI `default_cli`), không có thì Claude; Cài đặt chọn sẵn thì theo đó.
    #[test]
    fn default_cli_prefers_setting_then_installed() {
        let codex = vec![(CliKind::Codex, PathBuf::from("/x/codex")), (CliKind::Agy, PathBuf::from("/x/agy"))];
        assert_eq!(default_cli("", &codex), CliKind::Codex);
        assert_eq!(default_cli("agy", &codex), CliKind::Agy);
        assert_eq!(default_cli("", &[]), CliKind::Claude);
        // Dò xong: phiên trống theo CLI mặc định mới, phiên đã chat giữ nguyên.
        let mut app = ChatApp::with_settings(std::env::temp_dir(), Settings::default());
        app.sessions.push(Session::new(1, CliKind::Claude));
        app.sessions[1].items.push(Item::User("x".into()));
        app.detected(Detected { bins: codex, token: None });
        assert_eq!((app.sessions[0].cli, app.sessions[1].cli), (CliKind::Codex, CliKind::Claude));
        app.sessions[0].items.push(Item::User("y".into()));
        app.new_session();
        assert_eq!(app.sessions[app.active].cli, CliKind::Codex, "new tab uses the default CLI");
    }

    /// Gửi trong phiên không hỏi tiếp được (mở từ lịch sử, "view only"): bỏ cuộc chat cũ, bắt đầu lại.
    #[test]
    fn sending_without_a_cli_session_starts_over() {
        let dir = std::env::temp_dir().join(format!("bp-over-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = ChatApp::with_settings(dir.clone(), Settings::default());
        app.bins = vec![(CliKind::Claude, PathBuf::from("/usr/bin/true"))];
        let s = &mut app.sessions[0];
        s.items = vec![Item::User("cũ".into()), Item::Text("trả lời cũ".into()), Item::File("a.rs".into())];
        s.changed.insert(dir.join("a.rs"));
        app.send(0, "mới".into(), None);
        let s = &app.sessions[0];
        assert!(matches!(s.items.as_slice(), [Item::User(t)] if t == "mới"), "{}", s.items.len());
        assert!(s.changed.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Bấm "View diff" trên thẻ file: báo app hiện diff; phiên chạy trong worktree khác thì mở worktree đó.
    #[test]
    fn view_diff_on_a_file_card() {
        let dir = std::env::temp_dir().join(format!("bp-diff-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = Host(with_cli(ChatApp::with_settings(dir.clone(), Settings::default())));
        app.0.sessions[0].items = vec![Item::User("sửa".into()), Item::File("src/main.rs".into())];
        let mut target = Offscreen::new(460.0, 600.0, 1.0).unwrap();
        let mut ctx = Context::new(Theme::dark());
        let mut click = |ctx: &mut Context, app: &mut Host| {
            for _ in 0..4 {
                ctx.frame(&mut target, app);
            }
            for y in (40..500).step_by(6) {
                ctx.input.pointer = Some((300.0, y as f32));
                (ctx.input.pressed, ctx.input.down) = (true, true);
                ctx.frame(&mut target, app);
                (ctx.input.pressed, ctx.input.down, ctx.input.released) = (false, false, true);
                ctx.frame(&mut target, app);
                ctx.input.released = false;
                if !app.0.requests.is_empty() {
                    return std::mem::take(&mut app.0.requests);
                }
            }
            Vec::new()
        };
        assert_eq!(click(&mut ctx, &mut app), vec![Request::ShowDiff("src/main.rs".into())]);
        let wt = dir.join("wt");
        app.0.sessions[0].run_dir = wt.clone();
        assert_eq!(click(&mut ctx, &mut app), vec![Request::OpenRepo(wt)]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Ảnh soát giao diện (đặt `BP_CHAT_SNAPS=/thư/mục`): markdown đầy đủ, màn thiếu CLI, lịch sử phiên, hạn mức gói.
    #[test]
    fn panel_snapshots() {
        let Ok(out) = std::env::var("BP_CHAT_SNAPS").map(PathBuf::from) else { return };
        let dir = std::env::temp_dir().join(format!("bp-snaps-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let reply = "## Đã sửa\n\nĐổi `load_config` thành **read_settings**, ~~bỏ~~ hàm cũ. Xem [README](README.md) hoặc https://example.com/docs.\n\n\
1. Sửa parser\n   - thêm test\n     - ca rỗng\n   - [x] chạy lại\n   - [ ] cập nhật docs\n2. Dọn code\n\n\
| File | Thay đổi | Ghi chú |\n|---|:--:|---|\n| `src/lib.rs` | +12 −3 | đổi tên hàm, thêm một nhánh xử lý lỗi dài để xem ô tự xuống dòng |\n| `README.md` | +1 | |\n\n---\n\n\
```rust\nfn main() {\n    let x = 42; // trả lời\n    println!(\"{x}\");\n}\n```\n\n> Ghi chú: chạy `cargo test` trước khi gửi.";
        let mut app = ChatApp::with_settings(dir.clone(), Settings::default());
        app.detect_started = true;
        app.bins = vec![(CliKind::Claude, PathBuf::from("/usr/bin/true"))];
        app.quota.insert(
            CliKind::Claude,
            quota::Quota {
                items: vec![
                    QuotaItem { name: "Session · 5h".into(), remaining: Some(88), reset: Some("@9999999999".into()) },
                    QuotaItem { name: "Week · 7d".into(), remaining: Some(31), reset: None },
                ],
                at: 1,
                ..Default::default()
            },
        );
        let s = &mut app.sessions[0];
        s.cli_session = Some("x".into());
        s.title = "Đổi tên hàm".into();
        s.items = vec![
            Item::User("Đổi tên **load_config** giúp, xem [file](src/lib.rs)".into()),
            Item::Text(reply.into()),
            Item::File("src/lib.rs".into()),
            Item::Warning("Lệnh `cargo test` **bị chặn**: bật quyền shell trong Cài đặt.".into()),
            Item::Permission { id: String::new(), tool: "Bash".into(), detail: "cargo test".into(), input: serde_json::Value::Null, state: session::PermState::AllowedAlways },
            Item::TurnEnd { ok: true, text: "Done  ·  $0.02".into() },
        ];
        app.input = "dòng 1\ndòng 2\ndòng 3\ndòng 4".into();
        snapshot::render(&mut app, 520.0, 1400.0, true, &out.join("chat-markdown.png"), |_| false).unwrap();
        // Thiếu CLI.
        let mut app = ChatApp::with_settings(dir.clone(), Settings::default());
        app.detect_started = true;
        app.bins = vec![(CliKind::Agy, PathBuf::from("/usr/bin/true"))];
        snapshot::render(&mut app, 440.0, 600.0, true, &out.join("chat-missing.png"), |_| false).unwrap();
        // Lịch sử phiên.
        let now = branchpad_core::now_unix();
        app.show_history = true;
        app.history = Some(Ok(vec![
            SessionSummary { id: "a".into(), cli: "claude".into(), title: "Sửa lỗi crash khi danh sách rỗng".into(), updated: now - 300, messages: 4, can_resume: true },
            SessionSummary { id: "b".into(), cli: "codex".into(), title: String::new(), updated: now - 90_000, messages: 1, can_resume: false },
        ]));
        snapshot::render(&mut app, 440.0, 400.0, false, &out.join("chat-history.png"), |_| false).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
