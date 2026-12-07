//! Bản thử: khung chat AI của Branchpad viết lại bằng CPUI.
//!
//! GPUI và CPUI đều giữ vòng lặp sự kiện chính và cửa sổ riêng nên không vẽ chung một cửa sổ được;
//! bản thử chạy thành cửa sổ riêng cho một repo, dùng lại `branchpad-agent` (chạy CLI) và lịch sử
//! phiên của `branchpad-core` (mở được phiên đã chat trong Branchpad và ngược lại).
//!
//! Chạy: `cargo run --release -p branchpad-chat -- /đường/dẫn/repo`

mod markdown;
mod session;
mod snapshot;

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};

use branchpad_agent::{AgentRun, CliKind, RunOptions, Secret, ToolKind};
use branchpad_core::agent_history::{self, SessionSummary};
use branchpad_core::Settings;
use cpui::{App, Color, IconName, Key, Options, Ui};

use session::{Item, PermState, Session, ToolState};

/// Kết quả việc chạy nền lúc mở app: CLI tìm thấy, token Claude.
struct Detected {
    bins: Vec<(CliKind, PathBuf)>,
    token: Option<Secret>,
}

struct ChatApp {
    repo: PathBuf,
    settings: Settings,
    bins: Vec<(CliKind, PathBuf)>,
    token: Option<Secret>,
    detect: Option<Receiver<Detected>>,
    sessions: Vec<Session>,
    active: usize,
    next_id: u64,
    input: String,
    history_dir: Option<PathBuf>,
    show_history: bool,
    history: Vec<SessionSummary>,
    waker: Option<cpui::Waker>,
    detect_started: bool,
    /// `--send`: gửi chữ trong ô nhập ngay khi dò xong CLI (chạy thử từ dòng lệnh).
    autosend: bool,
    /// `BRANCHPAD_BENCH`: kịch bản đo, nhịp từ thread nền, số nhịp đã chạy.
    bench: Option<(branchpad_agent::bench::Scenario, Receiver<()>, u64)>,
    /// Cuộn chờ áp ở khung hình tới (kịch bản cuộn).
    bench_scroll: f32,
}

impl ChatApp {
    fn new(repo: PathBuf) -> Self {
        let settings = Settings::load();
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
            bench: None,
            bench_scroll: 0.0,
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
            if !s.queued.is_empty() && s.items.last().is_some_and(|it| matches!(it, Item::TurnEnd { ok: true, .. })) {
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
            self.sessions[i].items.push(Item::Error(format!("Không tìm thấy {}. {}", kind.label(), kind.install_hint())));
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
            images: Vec::new(),
            oauth_token: if kind == CliKind::Claude { self.token.clone() } else { None },
        };
        let waker = waker.or_else(|| self.waker.clone());
        let s = &mut self.sessions[i];
        if s.title.is_empty() {
            let first = prompt.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("Phiên mới");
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
            Err(e) => s.items.push(Item::Error(format!("Không chạy được {}: {e}", kind.label()))),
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

        ui.column().fill().children(|ui| {
            self.tabs(ui);
            self.session_bar(ui);
            if self.show_history {
                self.history_list(ui);
            } else {
                self.chat(ui);
            }
            self.composer(ui);
        });
    }
}

impl ChatApp {
    fn tabs(&mut self, ui: &mut Ui<'_>) {
        let mut select = None;
        let mut close = None;
        let mut add = false;
        let mut history = false;
        ui.row().w_fill().px(8).py(6).gap(4).items_center().children(|ui| {
            ui.scroll().flex_row().w_fill().gap(2).children(|ui| {
                for (i, s) in self.sessions.iter().enumerate() {
                    let title = if s.title.is_empty() { "Phiên mới" } else { s.title.as_str() };
                    ui.key(s.id, |ui| {
                        ui.row().gap(0).items_center().children(|ui| {
                            let b = ui.button(title).small().ghost();
                            let b = if s.is_running() { b.icon(IconName::Loader) } else { b };
                            let b = if i == self.active { b.outline() } else { b };
                            if b.clicked() {
                                select = Some(i);
                            }
                            if self.sessions.len() > 1 && ui.button("").icon(IconName::Close).small().ghost().tooltip("Đóng phiên").clicked() {
                                close = Some(i);
                            }
                        });
                    });
                }
            });
            add = ui.button("").icon(IconName::Plus).small().ghost().tooltip("Phiên mới").clicked();
            history = ui.button("").icon(IconName::History).small().ghost().tooltip("Lịch sử").clicked();
        });
        ui.separator();
        if let Some(i) = select {
            self.active = i;
            self.show_history = false;
        }
        if let Some(i) = close {
            if let Some(run) = &self.sessions[i].run {
                run.cancel();
            }
            self.sessions.remove(i);
            if self.active >= self.sessions.len() || self.active > i {
                self.active = self.active.saturating_sub(1);
            }
        }
        if add {
            self.new_session();
        }
        if history {
            self.show_history = !self.show_history;
            if self.show_history {
                self.history = self
                    .history_dir
                    .as_deref()
                    .and_then(|d| agent_history::list_sessions(d).ok())
                    .unwrap_or_default();
            }
        }
    }

    fn new_session(&mut self) {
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

    fn session_bar(&mut self, ui: &mut Ui<'_>) {
        let blank = self.sessions[self.active].is_blank();
        let detected: Vec<CliKind> = CliKind::ALL.into_iter().filter(|k| self.binary(*k).is_some()).collect();
        let s = &mut self.sessions[self.active];
        ui.row().w_fill().px(10).py(6).gap(6).items_center().children(|ui| {
            let clis: Vec<(CliKind, &str)> = CliKind::ALL.iter().map(|k| (*k, k.label())).collect();
            let mut cli = s.cli;
            ui.select(&mut cli, &clis).w(140).small().disabled(!blank);
            if cli != s.cli {
                s.cli = cli;
                s.model = None;
                s.effort = None;
            }
            let mut models: Vec<(Option<String>, String)> = vec![(None, "Model mặc định".into())];
            models.extend(s.cli.builtin_models().iter().map(|(v, l)| (Some(v.to_string()), l.to_string())));
            ui.select(&mut s.model, &models).w(130).small();
            if !s.cli.efforts().is_empty() {
                let mut efforts: Vec<(Option<String>, String)> = vec![(None, "Effort mặc định".into())];
                efforts.extend(s.cli.efforts().iter().map(|e| (Some(e.to_string()), e.to_string())));
                ui.select(&mut s.effort, &efforts).w(130).small();
            }
            if !detected.contains(&s.cli) && !detected.is_empty() {
                ui.badge("Chưa cài").danger();
            }
        });
    }

    fn history_list(&mut self, ui: &mut Ui<'_>) {
        let mut open = None;
        ui.scroll().w_fill().h_fill().p(10).gap(4).children(|ui| {
            if self.history.is_empty() {
                ui.empty("Chưa có phiên nào").description("Các phiên đã chat với AI trong repo này sẽ hiện ở đây.");
            }
            for h in &self.history {
                ui.key(&h.id, |ui| {
                    let label = format!("{}  ·  {} tin  ·  {}", if h.title.is_empty() { "(không tên)" } else { &h.title }, h.messages, h.cli);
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
        let theme = ui.theme();
        let s = &mut self.sessions[self.active];
        let running = s.is_running();
        let mut answer: Option<(usize, PermState, bool)> = None;
        let (area, frame) = ui.column().w_fill().h_fill().children_with_response(|ui| {
        let (_, area) = ui.scroll().w_fill().h_fill().px(14).py(12).stick_to_end().children_with_response(|ui| {
            if s.items.is_empty() {
                ui.empty(format_args!("Giao việc cho {}", s.cli.label()))
                    .icon(IconName::Sparkle)
                    .description("AI chạy trong repo này; file nó sửa hiện ở tab Thay đổi của Branchpad.");
                return;
            }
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
                        if s.items[start].is_work() {
                            let live = running && end == s.items.len();
                            work_group(ui, &s.items[start..end], start, live, &theme);
                        } else {
                            item(ui, &s.items[start], start, &theme, &mut answer);
                        }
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
                ui.row().gap(8).items_center().children(|ui| {
                    ui.spinner().size(14);
                    ui.text("Đang làm…").muted().text_sm();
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
        if let Some((idx, decision, always)) = answer {
            if let Some(Item::Permission { id, tool, input, state, .. }) = s.items.get_mut(idx) {
                let allow = decision == PermState::Allowed;
                let sent = s.run.as_ref().map(|r| r.respond_permission(id, allow, input));
                match sent {
                    Some(Ok(())) => {
                        *state = decision;
                        if always {
                            s.always_allow.insert(tool.clone());
                        }
                    }
                    Some(Err(e)) => {
                        *state = PermState::Expired;
                        s.items.push(Item::Error(format!("Không gửi được câu trả lời: {e}")));
                    }
                    None => *state = PermState::Expired,
                }
            }
        }
    }

    fn composer(&mut self, ui: &mut Ui<'_>) {
        let i = self.active;
        let running = self.sessions[i].is_running();
        let mut send = false;
        let mut stop = false;
        let mut unqueue = None;
        ui.separator();
        ui.column().w_fill().p(10).gap(8).children(|ui| {
            for (q, text) in self.sessions[i].queued.iter().enumerate() {
                ui.key(("queued", q), |ui| {
                    ui.row().w_fill().gap(6).items_center().px(8).py(4).bg_muted().rounded_md().children(|ui| {
                        ui.icon(IconName::Clock).size(14);
                        ui.text(text).text_sm().muted().truncate().w_fill();
                        if ui.button("").icon(IconName::Close).small().ghost().tooltip("Bỏ khỏi hàng chờ").clicked() {
                            unqueue = Some(q);
                        }
                    });
                });
            }
            let r = ui
                .textarea(&mut self.input)
                .multiline(3)
                .placeholder("Nhắn cho AI… (Enter gửi, Shift+Enter xuống dòng)")
                .autofocus()
                .response();
            // CPUI 0.1.4: Enter trong ô nhiều dòng luôn chèn xuống dòng và chưa có `take_key` (có ở bản sau),
            // nên Enter không kèm Shift thì gửi phần chữ đã cắt khoảng trắng (dòng mới vừa chèn bị bỏ).
            if ui.key_pressed_on(&r, Key::Enter) && !ui.input().shift {
                send = true;
            }
            ui.row().w_fill().gap(8).items_center().children(|ui| {
                ui.text(self.repo.file_name().map(|n| n.to_string_lossy()).unwrap_or_default()).muted().text_sm().truncate().w_fill();
                if running {
                    stop = ui.button("Dừng").icon(IconName::Stop).small().outline().clicked();
                }
                let label = if running { "Thêm vào hàng chờ" } else { "Gửi" };
                send |= ui.button(label).icon(IconName::Send).small().primary().disabled(self.input.trim().is_empty()).clicked();
            });
        });
        if let Some(q) = unqueue {
            self.sessions[i].queued.remove(q);
        }
        if stop {
            let s = &mut self.sessions[i];
            if let Some(run) = &s.run {
                run.cancel();
                s.stopping = true;
            }
        }
        if send && !self.input.trim().is_empty() {
            let prompt = std::mem::take(&mut self.input).trim().to_string();
            self.show_history = false;
            self.send(i, prompt, Some(ui.waker()));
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

fn tool_icon(kind: ToolKind) -> IconName {
    match kind {
        ToolKind::Read => IconName::File,
        ToolKind::Edit => IconName::Edit,
        ToolKind::Command => IconName::Terminal,
        ToolKind::Search => IconName::Search,
        ToolKind::Web => IconName::Globe,
        ToolKind::Other => IconName::Wrench,
    }
}

/// Các bước làm việc liền nhau gom thành một nhóm thu gọn ("Đã làm N bước").
fn work_group(ui: &mut Ui<'_>, items: &[Item], start: usize, live: bool, theme: &cpui::Theme) {
    let steps = items.iter().filter(|i| matches!(i, Item::Tool { .. })).count();
    let files = items.iter().filter(|i| matches!(i, Item::File(_))).count();
    let mut title = if live { format!("Đang làm · {steps} bước") } else { format!("Đã làm {steps} bước") };
    if files > 0 {
        title.push_str(&format!(" · sửa {files} file"));
    }
    ui.key(("work", start), |ui| {
        ui.collapsible(&title).default_open(live).children(|ui| {
            ui.column().w_fill().gap(4).pl(6).children(|ui| {
                for (k, it) in items.iter().enumerate() {
                    ui.key(start + k, |ui| match it {
                        Item::Thinking(t) => {
                            ui.text(t.chars().take(400).collect::<String>()).italic().muted().text_sm().selectable();
                        }
                        Item::Tool { kind, name, detail, state, summary, .. } => {
                            ui.row().w_fill().gap(6).items_center().children(|ui| {
                                match state {
                                    ToolState::Running => {
                                        ui.spinner().size(14);
                                    }
                                    ToolState::Ok => {
                                        ui.icon(tool_icon(*kind)).size(14).text_color(theme.muted_foreground);
                                    }
                                    ToolState::Failed => {
                                        ui.icon(IconName::Warning).size(14).text_color(theme.danger);
                                    }
                                }
                                ui.text(name).text_sm().font_bold();
                                ui.text(detail).text_sm().muted().mono().truncate().w_fill();
                            });
                            if !summary.is_empty() && *state == ToolState::Failed {
                                ui.text(summary).text_sm().text_color(theme.danger);
                            }
                        }
                        Item::File(p) => {
                            ui.row().gap(6).items_center().children(|ui| {
                                ui.icon(IconName::Edit).size(14).text_color(theme.success);
                                ui.text(p).text_sm().mono();
                            });
                        }
                        _ => {}
                    });
                }
            });
        });
    });
}

fn notice(ui: &mut Ui<'_>, icon: IconName, color: Color, text: &str) {
    ui.row().w_fill().gap(8).items_start().p(10).rounded_md().bg(color.alpha(0.10)).children(|ui| {
        ui.icon(icon).size(16).text_color(color);
        ui.text(text).text_sm().selectable().w_fill();
    });
}

fn item(ui: &mut Ui<'_>, it: &Item, idx: usize, theme: &cpui::Theme, answer: &mut Option<(usize, PermState, bool)>) {
    match it {
        Item::User(t) => {
            ui.row().w_fill().justify_end().children(|ui| {
                ui.column().max_w(320).px(12).py(8).bg_muted().rounded_lg().children(|ui| {
                    ui.text(t).selectable();
                });
            });
        }
        Item::Text(t) => markdown::show(ui, t),
        Item::Warning(t) => notice(ui, IconName::Warning, theme.warning, t),
        Item::Error(t) => notice(ui, IconName::Alert, theme.danger, t),
        Item::TurnEnd { ok, text } => {
            ui.row().w_fill().gap(6).items_center().children(|ui| {
                let (icon, color) = if *ok { (IconName::Check, theme.success) } else { (IconName::Info, theme.muted_foreground) };
                ui.icon(icon).size(14).text_color(color);
                ui.text(text).text_sm().muted();
            });
        }
        Item::Permission { tool, detail, state, .. } => {
            ui.card().w_fill().gap(8).children(|ui| {
                ui.row().gap(8).items_center().children(|ui| {
                    ui.icon(IconName::Shield).size(16).text_color(theme.warning);
                    ui.text(format_args!("AI xin dùng {tool}")).font_bold();
                });
                if !detail.is_empty() {
                    ui.text(detail).mono().text_sm().muted().selectable();
                }
                match state {
                    PermState::Pending => {
                        ui.row().gap(6).children(|ui| {
                            if ui.button("Cho phép").small().primary().clicked() {
                                *answer = Some((idx, PermState::Allowed, false));
                            }
                            if ui.button("Luôn cho phép").small().outline().clicked() {
                                *answer = Some((idx, PermState::Allowed, true));
                            }
                            if ui.button("Từ chối").small().ghost().clicked() {
                                *answer = Some((idx, PermState::Denied, false));
                            }
                        });
                    }
                    PermState::Allowed => {
                        ui.text("Đã cho phép").text_sm().text_color(theme.success);
                    }
                    PermState::Denied => {
                        ui.text("Đã từ chối").text_sm().text_color(theme.danger);
                    }
                    PermState::Expired => {
                        ui.text("Hết hạn").text_sm().muted();
                    }
                }
            });
        }
        Item::Thinking(_) | Item::Tool { .. } | Item::File(_) => {}
    }
}

/// Gốc repo của `path` (`git rev-parse --show-toplevel`); không phải repo thì giữ nguyên.
fn repo_root(path: &Path) -> PathBuf {
    std::process::Command::new("git")
        .arg("-C")
        .arg(path)
        .args(["rev-parse", "--show-toplevel"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| PathBuf::from(String::from_utf8_lossy(&o.stdout).trim()))
        .unwrap_or_else(|| path.to_path_buf())
}

fn main() -> Result<(), cpui::Error> {
    // branchpad-chat [repo] [--snapshot out.png] [--dark] [--prompt "chữ trong ô nhập"] [--send] [--model haiku]
    let mut args = std::env::args_os().skip(1);
    let mut size = (440.0f32, 760.0f32);
    let (mut path, mut snap, mut dark, mut prompt, mut send, mut model, mut open) = (None, None, false, None, false, None, None::<String>);
    while let Some(a) = args.next() {
        match a.to_str() {
            Some("--snapshot") => snap = args.next().map(PathBuf::from),
            Some("--dark") => dark = true,
            Some("--size") => {
                if let Some((w, h)) = args.next().and_then(|v| v.to_str().and_then(|v| v.split_once('x')).and_then(|(w, h)| Some((w.parse::<f32>().ok()?, h.parse::<f32>().ok()?)))) {
                    size = (w, h);
                }
            }
            Some("--send") => send = true,
            Some("--open") => open = args.next().map(|m| m.to_string_lossy().into_owned()),
            Some("--model") => model = args.next().map(|m| m.to_string_lossy().into_owned()),
            Some("--prompt") => prompt = args.next().map(|p| p.to_string_lossy().into_owned()),
            _ => path = Some(PathBuf::from(a)),
        }
    }
    let arg = path.unwrap_or_else(|| PathBuf::from("."));
    let repo = repo_root(&arg.canonicalize().unwrap_or(arg));
    let name = repo.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let mut app = ChatApp::new(repo);
    if let Some(p) = prompt {
        app.input = p;
    }
    if let Some(id) = open {
        // `--open <mã phiên>`: mở một phiên trong lịch sử (đo hiệu năng với chat dài).
        if let Some(Ok(r)) = app.history_dir.as_deref().map(|d| agent_history::load_session(d, &id)) {
            app.sessions = vec![Session::from_record(0, r)];
            app.active = 0;
        }
    }
    if send {
        // Phiên mới (không hỏi tiếp phiên cũ đã mở lại từ Branchpad).
        app.new_session();
        app.sessions[app.active].model = model;
        app.autosend = !app.input.trim().is_empty();
    }
    if let Some(out) = snap {
        return snapshot::render(&mut app, size.0, size.1, dark, &out, |a| a.autosend || a.detect.is_some() || a.sessions.iter().any(Session::is_running) || a.bench.as_ref().is_some_and(|b| b.2 < 30)).map_err(|e| {
            eprintln!("branchpad-chat: {e}");
            std::process::exit(1)
        });
    }
    let mut options = Options::new(format!("Chat AI — {name}")).size(size.0, size.1).min_size(340, 420);
    if dark || std::env::var_os("BRANCHPAD_BENCH").is_some() {
        options = options.appearance(cpui::Appearance::Dark);
    }
    cpui::run(options, app)
}
