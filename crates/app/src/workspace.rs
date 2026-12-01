//! Cửa sổ chính: mỗi repo một tab, nhớ các repo đã mở, quản lý cài đặt và giao diện.

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use branchpad_agent::{cli_version, delete_claude_token, find_cli, load_claude_token, save_claude_token, CliKind, Secret};
use branchpad_core::{git::Repo, repo_scan::find_git_repos, Settings};
use gpui::{
    div, prelude::*, px, Animation, AnimationExt, Context, Entity, ExternalPaths, FocusHandle, MouseButton, PathPromptOptions,
    SharedString, Subscription, Window,
};
use gpui_component::{
    button::{Button, ButtonVariants},
    h_flex,
    input::{InputEvent, InputState},
    v_flex, ActiveTheme, Icon, Sizable,
};

use crate::actions::{
    Cancel, CloseRepository, NextRepository, OpenRepository, OpenSettings, PreviousRepository, ZoomIn,
    ZoomOut, ZoomReset,
};
use crate::icons::BpIcon;
use crate::repo_view::{AgentConfig, RepoView, RepoViewEvent};
use crate::settings_view::SettingsTab;
use crate::ui::confirm;

/// Dữ liệu kéo thả một tab repo để đổi vị trí.
#[derive(Clone)]
struct DraggedRepoTab {
    ix: usize,
    name: SharedString,
}

impl Render for DraggedRepoTab {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.theme();
        div()
            .px_3()
            .py_1()
            .text_xs()
            .rounded_sm()
            .border_1()
            .border_color(t.border)
            .bg(t.tab_active)
            .text_color(t.foreground)
            .opacity(0.9)
            .child(self.name.clone())
    }
}

/// Ô nhập của mục AI trong Cài đặt.
pub(crate) struct AgentInputs {
    pub(crate) claude_path: Entity<InputState>,
    pub(crate) codex_path: Entity<InputState>,
    pub(crate) agy_path: Entity<InputState>,
    pub(crate) claude_model: Entity<InputState>,
    pub(crate) codex_model: Entity<InputState>,
    pub(crate) agy_model: Entity<InputState>,
    /// Ô dán token Claude (che ký tự); lưu xong thì xoá trắng, không hiện lại token.
    pub(crate) claude_token: Entity<InputState>,
}

/// CLI tìm thấy trên máy (hiện trong Cài đặt): đường dẫn và phiên bản.
pub(crate) struct AgentCliInfo {
    pub(crate) kind: CliKind,
    pub(crate) path: Option<PathBuf>,
    pub(crate) version: Option<String>,
}

struct RepoTab {
    /// Thư mục gốc repo (lưu vào settings).
    path: PathBuf,
    name: SharedString,
    view: Entity<RepoView>,
    /// AI đã trả lời xong trong lúc tab không được mở: chấm dấu trên tab cho tới khi mở lại.
    /// `Some(true)` = xong, `Some(false)` = có lỗi, `None` = không có gì mới.
    unread: Option<bool>,
    _sub: Subscription,
}

pub struct Workspace {
    tabs: Vec<RepoTab>,
    active: usize,
    focus: FocusHandle,
    error: Option<String>,
    pub(crate) settings: Settings,
    pub(crate) show_settings: bool,
    pub(crate) settings_tab: SettingsTab,
    pub(crate) agent_inputs: AgentInputs,
    pub(crate) agent_found: Vec<AgentCliInfo>,
    pub(crate) agent_checking: bool,
    /// Token Claude trong Keychain (`None` = chưa có / chưa nạp xong).
    pub(crate) claude_token: Option<Secret>,
    pub(crate) token_loaded: bool,
    pub(crate) token_busy: bool,
    pub(crate) token_error: Option<String>,
    /// Lưu cài đặt AI đang chờ sau khi ngừng gõ (thay task mới là huỷ task cũ).
    agent_save: Option<gpui::Task<()>>,
    /// Đang mở các repo đã lưu / repo từ dòng lệnh ở luồng nền (chưa lưu danh sách repo để khỏi ghi đè bằng danh sách rỗng).
    opening: usize,
    /// Đang khôi phục các repo của lần trước lúc mở app: hiện màn hình khởi động thay cho màn chào mừng.
    booting: Option<usize>,
    /// Số lượt AI xong ở tab đang mở khi cửa sổ không được chú ý (tính vào badge Dock).
    away_done: usize,
    _activation: Subscription,
    _appearance: Subscription,
    _agent_subs: Vec<Subscription>,
    _quit: Option<Subscription>,
}

impl Workspace {
    pub fn new(cli_paths: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let settings = Settings::load();
        crate::ui::apply_settings(&settings, window, cx);

        let appearance = cx.observe_window_appearance(window, |this, window, cx| {
            crate::ui::apply_settings(&this.settings, window, cx);
        });

        let mut text_input = |value: Option<String>, placeholder: &'static str| {
            let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
            if let Some(v) = value.filter(|v| !v.is_empty()) {
                input.update(cx, |s, cx| s.set_value(v, window, cx));
            }
            input
        };
        let path_text = |p: &Option<PathBuf>| p.as_ref().map(|p| p.to_string_lossy().into_owned());
        let agent_inputs = AgentInputs {
            claude_path: text_input(path_text(&settings.claude_path), t!("settings.agent.path_placeholder")),
            codex_path: text_input(path_text(&settings.codex_path), t!("settings.agent.path_placeholder")),
            agy_path: text_input(path_text(&settings.agy_path), t!("settings.agent.path_placeholder")),
            claude_model: text_input(settings.claude_model.clone(), t!("settings.agent.model_placeholder")),
            codex_model: text_input(settings.codex_model.clone(), t!("settings.agent.model_placeholder")),
            agy_model: text_input(settings.agy_model.clone(), t!("settings.agent.model_placeholder")),
            claude_token: cx.new(|cx| InputState::new(window, cx).masked(true).placeholder(t!("settings.agent.token_placeholder"))),
        };
        // Đăng ký sau khi đặt giá trị ban đầu để không lưu lại ngay lúc mở app.
        let agent_subs = vec![
            Self::watch_agent_input(&agent_inputs.claude_path, |s, v| s.claude_path = (!v.is_empty()).then(|| PathBuf::from(v)), window, cx),
            Self::watch_agent_input(&agent_inputs.codex_path, |s, v| s.codex_path = (!v.is_empty()).then(|| PathBuf::from(v)), window, cx),
            Self::watch_agent_input(&agent_inputs.agy_path, |s, v| s.agy_path = (!v.is_empty()).then(|| PathBuf::from(v)), window, cx),
            Self::watch_agent_input(&agent_inputs.claude_model, |s, v| s.claude_model = (!v.is_empty()).then_some(v), window, cx),
            Self::watch_agent_input(&agent_inputs.codex_model, |s, v| s.codex_model = (!v.is_empty()).then_some(v), window, cx),
            Self::watch_agent_input(&agent_inputs.agy_model, |s, v| s.agy_model = (!v.is_empty()).then_some(v), window, cx),
        ];

        let mut ws = Workspace {
            tabs: Vec::new(),
            active: 0,
            focus: cx.focus_handle(),
            error: None,
            settings,
            show_settings: false,
            settings_tab: SettingsTab::Appearance,
            agent_inputs,
            agent_found: Vec::new(),
            agent_checking: false,
            claude_token: None,
            token_loaded: false,
            token_busy: false,
            token_error: None,
            agent_save: None,
            opening: 0,
            booting: None,
            away_done: 0,
            _activation: cx.observe_window_activation(window, |this, window, cx| {
                if window.is_window_active() && this.away_done > 0 {
                    this.away_done = 0;
                    this.update_dock_badge();
                }
                let _ = cx;
            }),
            _appearance: appearance,
            _agent_subs: agent_subs,
            _quit: None,
        };

        // Mở repo (git rev-parse) và quét thư mục ở luồng nền: không chặn lúc khởi động.
        let saved = ws.settings.repos.clone();
        let active_repo = ws.settings.active_repo.clone();
        let active_index = ws.settings.active;
        ws.opening += 1;
        let restoring = saved.len() + cli_paths.len();
        ws.booting = (restoring > 0).then_some(saved.len());
        cx.spawn_in(window, async move |this, cx| {
            let (saved_repos, folders) = cx
                .background_executor()
                .spawn(async move {
                    let saved_repos: Vec<(PathBuf, Result<Repo, String>)> =
                        saved.into_iter().map(|p| (p.clone(), Repo::open(&p).map_err(|e| e.to_string()))).collect();
                    let folders: Vec<(PathBuf, FolderOpen)> =
                        cli_paths.into_iter().map(|p| (p.clone(), resolve_folder(&p))).collect();
                    (saved_repos, folders)
                })
                .await;
            this.update_in(cx, |ws, window, cx| {
                ws.opening = ws.opening.saturating_sub(1);
                ws.booting = None;
                let mut errors = Vec::new();
                for (path, repo) in saved_repos {
                    match repo.and_then(|r| ws.add_repo(r, window, cx)) {
                        Ok(_) => {}
                        Err(e) => errors.push(format!("{}: {e}", path.display())),
                    }
                }
                // Chọn lại repo theo đường dẫn: chỉ số lệch nếu có repo không mở được nữa.
                let by_path = active_repo.as_ref().and_then(|p| ws.tabs.iter().position(|t| t.path == *p));
                ws.active = by_path.unwrap_or(active_index).min(ws.tabs.len().saturating_sub(1));
                for (path, folder) in folders {
                    match ws.apply_folder(folder, &path, window, cx) {
                        Ok(i) => ws.active = i,
                        Err(e) => errors.push(format!("{}: {e}", path.display())),
                    }
                }
                if !errors.is_empty() {
                    ws.error = Some(t!("workspace.open_failed", errors = errors.join("\n")));
                }
                ws.persist(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
        // Lưu lần cuối khi thoát app: file đang mở, phiên AI đang mở của từng repo.
        ws._quit = Some(cx.on_app_quit(|this, cx| {
            this.persist(cx);
            async {}
        }));
        ws.load_token_from_keychain(cx);
        ws.check_agent_clis(cx);
        window.focus(&ws.focus);
        ws
    }

    /// Mở repo thành tab (nếu đã mở thì trả về tab đó).
    fn add_tab(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<usize, String> {
        let repo = Repo::open(&path).map_err(|e| e.to_string())?;
        self.add_repo(repo, window, cx)
    }

    /// Dựng tab cho một repo đã mở (nếu đã mở thì trả về tab đó).
    fn add_repo(&mut self, repo: Repo, window: &mut Window, cx: &mut Context<Self>) -> Result<usize, String> {
        let root = repo.workdir().to_path_buf();
        if let Some(i) = self.tabs.iter().position(|t| t.path == root) {
            return Ok(i);
        }
        let name = SharedString::from(repo.name());
        let view = cx.new(|cx| RepoView::new(repo, window, cx));
        let (size, family) = (self.settings.editor_font_size, SharedString::from(self.settings.mono_font.clone()));
        view.update(cx, |v, cx| v.set_editor_style(size, family, cx));
        let auto_save = self.settings.auto_save;
        view.update(cx, |v, cx| v.set_auto_save(auto_save, cx));
        let agent = self.agent_config();
        view.update(cx, |v, cx| v.set_agent_config(agent, cx));
        let agent_width = self.settings.agent_panel_width;
        view.update(cx, |v, cx| v.set_agent_width(agent_width, cx));
        if let Some(state) = self.settings.repo_state.get(&root).cloned() {
            view.update(cx, |v, cx| v.restore_state(state, window, cx));
        }
        let sub = cx.subscribe_in(
            &view,
            window,
            |this, view, event: &RepoViewEvent, window, cx| match event {
                RepoViewEvent::OpenRepository(path) => this.open_path(path.clone(), window, cx),
                RepoViewEvent::AgentWidthChanged(width) => this.set_agent_width(*width, cx),
                RepoViewEvent::AgentFinished { ok } => this.on_agent_finished(view, *ok, window, cx),
            },
        );
        self.tabs.push(RepoTab {
            path: root,
            name,
            view,
            unread: None,
            _sub: sub,
        });
        Ok(self.tabs.len() - 1)
    }

    /// Dựng tab từ kết quả `resolve_folder` (đã chạy ở luồng nền). Trả về tab đầu tiên.
    fn apply_folder(&mut self, folder: FolderOpen, path: &Path, window: &mut Window, cx: &mut Context<Self>) -> Result<usize, String> {
        match folder {
            FolderOpen::Repo(repo) => self.add_repo(repo, window, cx),
            FolderOpen::Failed(e) => Err(e),
            FolderOpen::Repos(repos) => {
                let mut first = None;
                let mut errors = Vec::new();
                for (repo_path, repo) in repos {
                    match repo.and_then(|r| self.add_repo(r, window, cx)) {
                        Ok(i) => {
                            first.get_or_insert(i);
                        }
                        Err(e) => errors.push(format!("{}: {e}", repo_path.display())),
                    }
                }
                match first {
                    Some(i) => {
                        if !errors.is_empty() {
                            self.error = Some(t!("workspace.open_failed", errors = errors.join("\n")));
                        }
                        Ok(i)
                    }
                    None if errors.is_empty() => Err(t!("workspace.no_repo_found", path = path.display())),
                    None => Err(errors.join("\n")),
                }
            }
        }
    }

    /// Mở một thư mục: là repo (hoặc nằm trong repo) thì mở thành một tab, nếu không thì quét các git repo
    /// bên trong và mở từng cái. Mở / quét ở luồng nền.
    pub fn open_path(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.error = None;
        self.opening += 1;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let p = path.clone();
            let folder = cx.background_executor().spawn(async move { resolve_folder(&p) }).await;
            this.update_in(cx, |this, window, cx| {
                this.opening = this.opening.saturating_sub(1);
                match this.apply_folder(folder, &path, window, cx) {
                    Ok(i) => this.active = i,
                    Err(e) => this.error = Some(e),
                }
                this.persist(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Kéo thả từ Finder/Explorer vào cửa sổ: thư mục thì mở thành repo, file thì mở trong
    /// trình soạn của repo chứa nó (chưa mở thì mở repo đó trước).
    pub(crate) fn open_dropped(&mut self, paths: &[PathBuf], window: &mut Window, cx: &mut Context<Self>) {
        self.error = None;
        for path in paths {
            if path.is_dir() {
                self.open_path(path.clone(), window, cx);
                continue;
            }
            let found = self.tabs.iter().position(|t| path.starts_with(&t.path));
            let index = match found {
                Some(i) => Some(i),
                None => match path.parent().map(|p| self.add_tab(p.to_path_buf(), window, cx)) {
                    Some(Ok(i)) => Some(i),
                    // Không phải git repo: không phải lỗi, mở file trong repo đang chọn.
                    // Chỉ báo lỗi khi chưa có repo nào để mở file vào.
                    Some(Err(e)) => {
                        if self.tabs.is_empty() {
                            self.error = Some(e);
                        }
                        None
                    }
                    None => None,
                },
            };
            // Không thuộc repo nào: mở trong repo đang chọn.
            let Some(i) = index.or_else(|| (!self.tabs.is_empty()).then_some(self.active)) else {
                continue;
            };
            self.active = i;
            let view = self.tabs[i].view.clone();
            let path = path.clone();
            view.update(cx, |v, cx| v.open_in_editor(path, None, window, cx));
        }
        self.persist(cx);
        cx.notify();
    }

    /// Lưu danh sách repo, repo đang chọn và trạng thái từng repo (file đang mở, phiên AI).
    fn persist(&mut self, cx: &gpui::App) {
        // Đang mở lại các repo đã lưu: danh sách chưa đầy đủ, không ghi đè cài đặt.
        if self.opening > 0 {
            return;
        }
        self.settings.repos = self.tabs.iter().map(|t| t.path.clone()).collect();
        self.settings.active = self.active;
        self.settings.active_repo = self.tabs.get(self.active).map(|t| t.path.clone());
        self.settings.repo_state = self.tabs.iter().map(|t| (t.path.clone(), t.view.read(cx).snapshot_state(cx))).collect();
        if let Err(e) = self.settings.save() {
            eprintln!("branchpad: cannot save settings: {e}");
        }
    }

    /// Kéo tab repo `from` thả vào vị trí của tab `to`; repo đang mở vẫn là repo cũ.
    fn move_tab(&mut self, from: usize, to: usize, cx: &mut Context<Self>) {
        if from == to || from >= self.tabs.len() || to >= self.tabs.len() {
            return;
        }
        let tab = self.tabs.remove(from);
        self.tabs.insert(to, tab);
        self.active = if self.active == from {
            to
        } else if from < self.active && to >= self.active {
            self.active - 1
        } else if from > self.active && to <= self.active {
            self.active + 1
        } else {
            self.active
        };
        self.persist(cx);
        cx.notify();
    }

    fn select(&mut self, i: usize, cx: &mut Context<Self>) {
        if i < self.tabs.len() && i != self.active {
            self.active = i;
            // Mở tab là đã thấy câu trả lời: bỏ dấu báo.
            self.tabs[i].unread = None;
            self.update_dock_badge();
            self.persist(cx);
            cx.notify();
        }
    }

    /// AI của một tab repo vừa trả lời xong: chấm dấu báo nếu đó không phải tab đang mở.
    fn on_agent_finished(&mut self, view: &Entity<RepoView>, ok: bool, window: &Window, cx: &mut Context<Self>) {
        let Some(i) = self.tabs.iter().position(|t| t.view.entity_id() == view.entity_id()) else {
            return;
        };
        if i == self.active {
            // Đang xem tab này: chỉ báo ở Dock khi cửa sổ không phải cửa sổ chính.
            if !window.is_window_active() {
                self.away_done += 1;
                self.update_dock_badge();
            }
            return;
        }
        self.tabs[i].unread = Some(ok);
        self.update_dock_badge();
        cx.notify();
    }

    /// Badge trên icon Dock (macOS): số lượt AI đã xong mà người dùng chưa xem.
    fn update_dock_badge(&self) {
        let n = self.tabs.iter().filter(|t| t.unread.is_some()).count() + self.away_done;
        set_dock_badge(n);
    }

    fn open_repository(&mut self, _: &OpenRepository, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(t!("workspace.open_folder.prompt").into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                if let Some(path) = paths.into_iter().next() {
                    this.update_in(cx, |this, window, cx| this.open_path(path, window, cx))
                        .ok();
                }
            }
        })
        .detach();
    }

    fn close_tab(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(i) else { return };
        // Luôn hỏi trước khi đóng; có file chưa lưu thì cảnh báo mạnh (nút đỏ).
        let unsaved = tab.view.read(cx).has_unsaved(cx);
        let path = tab.path.clone();
        let (title, detail) = if unsaved {
            (t!("workspace.close.unsaved_title", name = tab.name), t!("workspace.close.unsaved_detail"))
        } else {
            (t!("workspace.close.title", name = tab.name), t!("workspace.close.detail"))
        };
        let on_answer = move |this: &mut Self, _: usize, _: &mut Window, cx: &mut Context<Self>| {
            if let Some(i) = this.tabs.iter().position(|t| t.path == path) {
                this.remove_tab(i, cx);
            }
        };
        let buttons = [t!("common.cancel"), t!("common.close")];
        if unsaved {
            confirm(window, cx, &title, &detail, &buttons, on_answer);
        } else {
            crate::ui::confirm_with_tone(
                window,
                cx,
                crate::ui::ModalTone::Primary,
                &title,
                &detail,
                &buttons,
                on_answer,
            );
        }
    }

    fn remove_tab(&mut self, i: usize, cx: &mut Context<Self>) {
        if i >= self.tabs.len() {
            return;
        }
        self.tabs.remove(i);
        if self.active > i || self.active >= self.tabs.len() {
            self.active = self.active.saturating_sub(1);
        }
        self.persist(cx);
        cx.notify();
    }

    fn close_repository(&mut self, _: &CloseRepository, window: &mut Window, cx: &mut Context<Self>) {
        self.close_tab(self.active, window, cx);
    }

    fn next_repository(&mut self, _: &NextRepository, _: &mut Window, cx: &mut Context<Self>) {
        if !self.tabs.is_empty() {
            self.select((self.active + 1) % self.tabs.len(), cx);
        }
    }

    fn previous_repository(&mut self, _: &PreviousRepository, _: &mut Window, cx: &mut Context<Self>) {
        if !self.tabs.is_empty() {
            self.select((self.active + self.tabs.len() - 1) % self.tabs.len(), cx);
        }
    }

    pub(crate) fn toggle_settings(&mut self, cx: &mut Context<Self>) {
        self.show_settings = !self.show_settings;
        if self.show_settings {
            self.check_agent_clis(cx);
        }
        cx.notify();
    }

    fn open_settings(&mut self, _: &OpenSettings, _: &mut Window, cx: &mut Context<Self>) {
        self.toggle_settings(cx);
    }

    // ---- Cài đặt AI ----

    /// Cài đặt AI cho các tab repo.
    fn agent_config(&self) -> AgentConfig {
        let s = &self.settings;
        AgentConfig {
            cli: CliKind::from_id(&s.agent_cli),
            claude_path: s.claude_path.clone(),
            codex_path: s.codex_path.clone(),
            agy_path: s.agy_path.clone(),
            claude_model: s.claude_model.clone(),
            codex_model: s.codex_model.clone(),
            agy_model: s.agy_model.clone(),
            allow_shell: s.agent_allow_shell,
            claude_token: self.claude_token.clone(),
        }
    }

    /// Lưu cài đặt và đẩy cài đặt AI xuống mọi tab repo.
    fn save_agent_settings(&mut self, cx: &mut Context<Self>) {
        if let Err(e) = self.settings.save() {
            eprintln!("branchpad: cannot save settings: {e}");
        }
        self.apply_agent_config(cx);
    }

    /// Đẩy cài đặt AI (kèm token) xuống mọi tab repo.
    fn apply_agent_config(&mut self, cx: &mut Context<Self>) {
        let config = self.agent_config();
        for tab in &self.tabs {
            tab.view.update(cx, |v, cx| v.set_agent_config(config.clone(), cx));
        }
        cx.notify();
    }

    fn watch_agent_input(
        input: &Entity<InputState>,
        apply: fn(&mut Settings, String),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Subscription {
        cx.subscribe_in(input, window, move |this, input, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::Change { .. }) {
                let value = input.read(cx).value().trim().to_string();
                apply(&mut this.settings, value);
                // Mỗi phím gõ không ghi file + đẩy cài đặt xuống mọi tab: chờ ngừng gõ 400 ms.
                this.agent_save = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(std::time::Duration::from_millis(400)).await;
                    this.update(cx, |this, cx| this.save_agent_settings(cx)).ok();
                }));
            }
        })
    }

    /// Lưu bề rộng panel AI và áp cho mọi tab repo.
    fn set_agent_width(&mut self, width: f32, cx: &mut Context<Self>) {
        if (self.settings.agent_panel_width - width).abs() < 0.5 {
            return;
        }
        self.settings.agent_panel_width = width;
        if let Err(e) = self.settings.save() {
            eprintln!("branchpad: cannot save settings: {e}");
        }
        for tab in &self.tabs {
            tab.view.update(cx, |v, cx| v.set_agent_width(width, cx));
        }
    }

    /// Nạp token Claude từ Keychain ở luồng nền (lệnh `security`).
    fn load_token_from_keychain(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(async move { load_claude_token() }).await;
            this.update(cx, |this, cx| {
                this.token_loaded = true;
                match result {
                    Ok(token) => this.claude_token = token,
                    Err(e) => {
                        eprintln!("branchpad: {e}");
                        this.token_error = Some(e.to_string());
                    }
                }
                this.apply_agent_config(cx);
            })
            .ok();
        })
        .detach();
    }

    /// Nút Lưu: ghi token đang dán vào Keychain, xoá trắng ô nhập.
    pub(crate) fn save_token_to_keychain(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let token = self.agent_inputs.claude_token.read(cx).value().trim().to_string();
        if token.is_empty() || self.token_busy {
            return;
        }
        self.token_busy = true;
        self.token_error = None;
        self.agent_inputs.claude_token.update(cx, |s, cx| s.set_value("", window, cx));
        cx.notify();
        cx.spawn(async move |this, cx| {
            let secret = Secret::new(token);
            let to_save = secret.clone();
            let result = cx.background_spawn(async move { save_claude_token(to_save.expose()) }).await;
            this.update(cx, |this, cx| {
                this.token_busy = false;
                match result {
                    Ok(()) => this.claude_token = Some(secret),
                    Err(e) => this.token_error = Some(e.to_string()),
                }
                this.apply_agent_config(cx);
            })
            .ok();
        })
        .detach();
    }

    /// Nút Xoá: bỏ token khỏi Keychain; Claude quay về dùng đăng nhập sẵn của CLI.
    pub(crate) fn delete_token_from_keychain(&mut self, cx: &mut Context<Self>) {
        if self.token_busy {
            return;
        }
        self.token_busy = true;
        self.token_error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(async move { delete_claude_token() }).await;
            this.update(cx, |this, cx| {
                this.token_busy = false;
                match result {
                    Ok(()) => this.claude_token = None,
                    Err(e) => this.token_error = Some(e.to_string()),
                }
                this.apply_agent_config(cx);
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn set_agent_cli(&mut self, kind: Option<CliKind>, cx: &mut Context<Self>) {
        self.settings.agent_cli = kind.map(|k| k.id().to_string()).unwrap_or_default();
        self.save_agent_settings(cx);
    }

    pub(crate) fn set_agent_allow_shell(&mut self, on: bool, cx: &mut Context<Self>) {
        self.settings.agent_allow_shell = on;
        self.save_agent_settings(cx);
    }

    /// Dò lại CLI và phiên bản (`--version`) ở luồng nền, để hiện trong Cài đặt.
    pub(crate) fn check_agent_clis(&mut self, cx: &mut Context<Self>) {
        if self.agent_checking {
            return;
        }
        self.agent_checking = true;
        let overrides = [self.settings.claude_path.clone(), self.settings.codex_path.clone(), self.settings.agy_path.clone()];
        cx.spawn(async move |this, cx| {
            let found = cx
                .background_spawn(async move {
                    CliKind::ALL
                        .into_iter()
                        .zip(overrides)
                        .map(|(kind, path)| {
                            let path = find_cli(kind, path.as_deref());
                            let version = path.as_deref().and_then(cli_version);
                            AgentCliInfo { kind, path, version }
                        })
                        .collect::<Vec<_>>()
                })
                .await;
            this.update(cx, |this, cx| {
                this.agent_checking = false;
                this.agent_found = found;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn on_cancel(&mut self, _: &Cancel, _: &mut Window, cx: &mut Context<Self>) {
        if self.show_settings {
            self.show_settings = false;
            cx.notify();
        } else {
            cx.propagate();
        }
    }

    // ---- Cài đặt giao diện & font chữ ----

    pub(crate) fn set_theme(&mut self, theme: String, window: &mut Window, cx: &mut Context<Self>) {
        self.settings.theme = theme;
        let _ = self.settings.save();
        crate::ui::apply_settings(&self.settings, window, cx);
        cx.notify();
    }

    pub(crate) fn set_ui_font_size(&mut self, size: f32, window: &mut Window, cx: &mut Context<Self>) {
        self.settings.ui_font_size = size;
        let _ = self.settings.save();
        crate::ui::apply_settings(&self.settings, window, cx);
        cx.notify();
    }

    pub(crate) fn set_editor_font_size(&mut self, size: f32, _window: &mut Window, cx: &mut Context<Self>) {
        self.settings.editor_font_size = size;
        let _ = self.settings.save();
        self.apply_editor_style(cx);
        cx.notify();
    }

    /// Đẩy cỡ chữ / font của trình soạn xuống mọi repo đang mở.
    fn apply_editor_style(&self, cx: &mut Context<Self>) {
        let (size, family) = (self.settings.editor_font_size, SharedString::from(self.settings.mono_font.clone()));
        for tab in &self.tabs {
            tab.view.update(cx, |v, cx| v.set_editor_style(size, family.clone(), cx));
        }
    }

    pub(crate) fn set_auto_save(&mut self, on: bool, cx: &mut Context<Self>) {
        self.settings.auto_save = on;
        let _ = self.settings.save();
        for tab in &self.tabs {
            tab.view.update(cx, |v, cx| v.set_auto_save(on, cx));
        }
        cx.notify();
    }

    pub(crate) fn set_limit_frame_rate(&mut self, on: bool, cx: &mut Context<Self>) {
        self.settings.limit_frame_rate = on;
        let _ = self.settings.save();
        gpui::set_max_frame_rate(on.then_some(60));
        cx.notify();
    }

    fn zoom_editor(&mut self, delta: f32, window: &mut Window, cx: &mut Context<Self>) {
        let size = if delta == 0.0 { 14.0 } else { (self.settings.editor_font_size + delta).clamp(9.0, 40.0) };
        self.set_editor_font_size(size, window, cx);
    }

    fn zoom_in(&mut self, _: &ZoomIn, window: &mut Window, cx: &mut Context<Self>) {
        self.zoom_editor(1.0, window, cx);
    }

    fn zoom_out(&mut self, _: &ZoomOut, window: &mut Window, cx: &mut Context<Self>) {
        self.zoom_editor(-1.0, window, cx);
    }

    fn zoom_reset(&mut self, _: &ZoomReset, window: &mut Window, cx: &mut Context<Self>) {
        self.zoom_editor(0.0, window, cx);
    }

    pub(crate) fn set_row_height(&mut self, height: f32, cx: &mut Context<Self>) {
        self.settings.row_height = height;
        let _ = self.settings.save();
        cx.notify();
    }

    pub(crate) fn set_mono_font(&mut self, font: String, cx: &mut Context<Self>) {
        self.settings.mono_font = font;
        let _ = self.settings.save();
        self.apply_editor_style(cx);
        cx.notify();
    }

    pub(crate) fn reset_settings_to_default(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let repos = self.settings.repos.clone();
        let active = self.settings.active;
        self.settings = Settings::default();
        self.settings.repos = repos;
        self.settings.active = active;
        let _ = self.settings.save();
        crate::ui::apply_settings(&self.settings, window, cx);
        let inputs = &self.agent_inputs;
        for input in [&inputs.claude_path, &inputs.codex_path, &inputs.agy_path, &inputs.claude_model, &inputs.codex_model, &inputs.agy_model] {
            input.update(cx, |s, cx| s.set_value("", window, cx));
        }
        self.save_agent_settings(cx);
        cx.notify();
    }

    // ---- Vẽ thanh Tab chính ----

    fn render_tab_bar(&self, cx: &Context<Self>) -> impl IntoElement {
        let t = cx.theme();
        h_flex()
            .id("repo-tabs")
            .h(px(38.))
            .w_full()
            // macOS: tab nằm ngay trong thanh tiêu đề, chừa chỗ cho 3 nút đóng/thu/phóng.
            .when(cfg!(target_os = "macos"), |d| d.pl(px(78.)))
            .flex_none()
            .bg(t.tab_bar)
            .border_b_1()
            .border_color(t.border)
            .items_center()
            .child(
                h_flex()
                    .id("repo-tab-scroll")
                    .min_w_0()
                    .h_full()
                    .items_center()
                    .overflow_x_scroll()
                    // Như Chrome: giữ chuột trên tab chỉ để kéo đổi chỗ tab, không kéo cả cửa sổ.
                    // Chỗ trống bên phải vẫn kéo được cửa sổ.
                    .on_hover(|hovered, window, _| set_window_movable(window, !*hovered))
                    .children(self.tabs.iter().enumerate().map(|(i, tab)| {
                        let active = i == self.active;
                        let hover_bg = t.tab_active.opacity(0.6);
                        let drag_border = t.primary;
                        // Dấu báo AI trả lời xong (chỉ khi tab không mở): xanh = xong, đỏ = lỗi.
                        let unread = (!active).then_some(tab.unread).flatten();
                        h_flex()
                            .id(("repo-tab", i))
                            .relative()
                            .h_full()
                            .px_3()
                            .gap_2()
                            .text_xs()
                            .items_center()
                            .border_r_1()
                            .border_color(t.border)
                            .cursor_pointer()
                            .when(active, |d| {
                                d.bg(t.tab_active)
                                    .text_color(t.foreground)
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                            })
                            .when(!active, |d| {
                                d.text_color(t.muted_foreground)
                                    .hover(|s| s.bg(t.list_hover))
                            })
                            .on_drag(
                                DraggedRepoTab { ix: i, name: tab.name.clone() },
                                |d, _, _, cx| cx.new(|_| d.clone()),
                            )
                            .drag_over::<DraggedRepoTab>(move |s, _, _, _| {
                                s.bg(hover_bg).border_l_2().border_color(drag_border)
                            })
                            .on_drop(cx.listener(move |this, d: &DraggedRepoTab, _, cx| {
                                this.move_tab(d.ix, i, cx);
                            }))
                            .on_click(cx.listener(move |this, _, _, cx| this.select(i, cx)))
                            .on_mouse_down(
                                MouseButton::Middle,
                                cx.listener(move |this, _, window, cx| {
                                    this.close_tab(i, window, cx);
                                }),
                            )
                            .child(Icon::new(BpIcon::Branch).size_3().text_color(if active { t.primary } else { t.muted_foreground }))
                            .child(tab.name.clone())
                            .when_some(unread, |d, ok| {
                                d.child(
                                    // Absolute (góc trên-phải icon nhánh): có chấm hay không, tab vẫn rộng như nhau.
                                    div()
                                        .absolute()
                                        .top(px(5.))
                                        .left(px(19.))
                                        .size(px(9.))
                                        .rounded_full()
                                        // Màu cố định, sáng hẳn: màu theme (success/danger) quá trầm trên nền tab tối.
                                        .bg(if ok { gpui::rgb(0x2BFF6E) } else { gpui::rgb(0xFF3B47) })
                                        .border_1()
                                        .border_color(gpui::white().opacity(0.85)),
                                )
                            })
                            .child(
                                div()
                                    .id(("repo-tab-close", i))
                                    .size(px(16.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded_full()
                                    .hover(|s| s.bg(gpui::white().opacity(0.12)))
                                    .child("×")
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.close_tab(i, window, cx);
                                    })),
                            )
                    }))
                    .child(
                        Button::new("open-repo")
                            .label("+")
                            .ghost()
                            .xsmall()
                            .tooltip(t!("workspace.open_folder.tooltip"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_repository(&OpenRepository, window, cx)
                            })),
                    ),
            )
            // Phần trống của thanh tab: kéo để di chuyển cửa sổ (như Chrome).
            .child(
                div()
                    .id("repo-tabs-drag")
                    .flex_1()
                    .h_full()
                    .window_control_area(gpui::WindowControlArea::Drag)
                    // Bấm đúp vào chỗ trống: phóng to / thu nhỏ cửa sổ như thanh tiêu đề.
                    .on_click(|ev, window, _| {
                        if ev.click_count() == 2 {
                            window.titlebar_double_click();
                        }
                    }),
            )
            // Nút mở Cài đặt ở góc phải thanh Tab
            .child(
                h_flex()
                    .px_2()
                    .flex_none()
                    .child(
                        Button::new("tb-settings")
                            .icon(BpIcon::Settings)
                            .ghost()
                            .xsmall()
                            .tooltip(t!("actions.app.settings"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.toggle_settings(cx);
                            })),
                    ),
            )
    }

    // ---- Màn hình khởi động (đang mở lại các repo của lần trước) ----

    fn render_boot_view(&self, repos: usize, cx: &Context<Self>) -> impl IntoElement {
        let t = cx.theme();
        let (fg, muted, border, primary) = (t.foreground, t.muted_foreground, t.border, t.primary);
        const TRACK: f32 = 168.;
        const BAR: f32 = 56.;
        let status = if repos > 1 {
            t!("workspace.boot.repos", count = repos)
        } else {
            t!("workspace.opening").to_string()
        };
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .relative()
            .child(
                v_flex()
                    .items_center()
                    .gap_5()
                    .child(gpui::img(app_icon()).size(px(96.)))
                    .child(
                        v_flex()
                            .items_center()
                            .gap_1()
                            .child(div().text_2xl().font_weight(gpui::FontWeight::SEMIBOLD).text_color(fg).child("Branchpad"))
                            .child(div().text_sm().text_color(muted).child(status)),
                    )
                    // Thanh chạy qua lại (không biết trước thời gian mở xong).
                    .child(
                        div()
                            .relative()
                            .w(px(TRACK))
                            .h(px(3.))
                            .rounded_full()
                            .overflow_hidden()
                            .bg(border.opacity(0.6))
                            .child(
                                div()
                                    .absolute()
                                    .top_0()
                                    .h_full()
                                    .w(px(BAR))
                                    .rounded_full()
                                    .bg(primary)
                                    .with_animation(
                                        "boot-progress",
                                        Animation::new(Duration::from_millis(1100)).repeat().with_easing(gpui::ease_in_out),
                                        |bar, delta| bar.left(px(-BAR + (TRACK + BAR) * delta)),
                                    ),
                            ),
                    ),
            )
            .child(
                div()
                    .absolute()
                    .bottom(px(20.))
                    .text_xs()
                    .text_color(muted.opacity(0.7))
                    .child(concat!("v", env!("CARGO_PKG_VERSION"))),
            )
            .with_animation(
                "boot-fade-in",
                Animation::new(Duration::from_millis(220)).with_easing(gpui::ease_in_out),
                |view, delta| view.opacity(delta),
            )
    }

    // ---- Màn hình chào mừng (khi chưa mở repo nào) ----

    fn render_welcome_view(&self, cx: &Context<Self>) -> impl IntoElement {
        let t = cx.theme();
        let fg = t.foreground;
        let muted = t.muted_foreground;
        let card = t.secondary;
        let border = t.border;
        let primary = t.primary;

        v_flex()
            .flex_1()
            .items_center()
            .justify_center()
            .p_8()
            .gap_6()
            .child(
                v_flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .size(px(64.))
                            .rounded_lg()
                            .bg(primary.opacity(0.12))
                            .border_1()
                            .border_color(primary.opacity(0.3))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_color(primary)
                            .child(Icon::new(BpIcon::Branch).size_8()),
                    )
                    .child(
                        div()
                            .text_2xl()
                            .font_weight(gpui::FontWeight::BOLD)
                            .text_color(fg)
                            .child("Branchpad"),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(muted)
                            .child(if self.opening > 0 { t!("workspace.opening") } else { t!("workspace.empty.hint") }),
                    ),
            )
            .child(
                h_flex()
                    .gap_3()
                    .child(
                        Button::new("open-repo-welcome")
                            .label(t!("workspace.open_folder.label"))
                            .primary()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_repository(&OpenRepository, window, cx)
                            })),
                    )
                    .child(
                        Button::new("settings-welcome")
                            .icon(BpIcon::Settings)
                            .label(t!("settings.title"))
                            .ghost()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.toggle_settings(cx);
                            })),
                    ),
            )
            // Gợi ý phím tắt nhanh
            .child(
                h_flex()
                    .p_3()
                    .gap_4()
                    .rounded_lg()
                    .bg(card)
                    .border_1()
                    .border_color(border)
                    .text_xs()
                    .text_color(muted)
                    .child(
                        h_flex()
                            .gap_1()
                            .items_center()
                            .child(div().px_1().py(px(2.)).rounded_sm().bg(border).text_color(fg).child("⌘O"))
                            .child(t!("actions.file.open_folder")),
                    )
                    .child(
                        h_flex()
                            .gap_1()
                            .items_center()
                            .child(div().px_1().py(px(2.)).rounded_sm().bg(border).text_color(fg).child("⌘P"))
                            .child(t!("actions.file.quick_open")),
                    )
                    .child(
                        h_flex()
                            .gap_1()
                            .items_center()
                            .child(div().px_1().py(px(2.)).rounded_sm().bg(border).text_color(fg).child("⌘,"))
                            .child(t!("actions.app.settings")),
                    ),
            )
    }
}

/// Kết quả mở một thư mục ở luồng nền.
enum FolderOpen {
    Repo(Repo),
    /// Thư mục không phải repo: các repo tìm thấy bên trong.
    Repos(Vec<(PathBuf, Result<Repo, String>)>),
    Failed(String),
}

fn resolve_folder(path: &Path) -> FolderOpen {
    let err = match Repo::open(path) {
        Ok(r) => return FolderOpen::Repo(r),
        Err(e) => e.to_string(),
    };
    if !path.is_dir() {
        return FolderOpen::Failed(err);
    }
    let repos: Vec<(PathBuf, Result<Repo, String>)> =
        find_git_repos(path).into_iter().map(|p| (p.clone(), Repo::open(&p).map_err(|e| e.to_string()))).collect();
    if repos.is_empty() {
        FolderOpen::Failed(t!("workspace.no_repo_found", path = path.display()))
    } else {
        FolderOpen::Repos(repos)
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.theme();
        let (bg, fg, danger) = (t.background, t.foreground, t.danger);
        if let Some(repos) = self.booting {
            return v_flex()
                .size_full()
                .bg(bg)
                .text_color(fg)
                .child(self.render_boot_view(repos, cx))
                .into_any_element();
        }
        let content = match self.tabs.get(self.active) {
            Some(tab) => tab.view.clone().into_any_element(),
            None => self.render_welcome_view(cx).into_any_element(),
        };

        let modal = if self.show_settings {
            Some(self.render_settings_modal(window, cx))
        } else {
            None
        };

        v_flex()
            .key_context("Workspace")
            .track_focus(&self.focus)
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                this.open_dropped(paths.paths(), window, cx);
            }))
            .on_action(cx.listener(Self::open_repository))
            .on_action(cx.listener(Self::close_repository))
            .on_action(cx.listener(Self::next_repository))
            .on_action(cx.listener(Self::previous_repository))
            .on_action(cx.listener(Self::open_settings))
            .on_action(cx.listener(Self::zoom_in))
            .on_action(cx.listener(Self::zoom_out))
            .on_action(cx.listener(Self::zoom_reset))
            .on_action(cx.listener(Self::on_cancel))
            .size_full()
            .bg(bg)
            .text_color(fg)
            .relative()
            .child(self.render_tab_bar(cx))
            .when_some(self.error.clone(), |d, e| {
                d.child(
                    h_flex()
                        .px_3()
                        .py_1()
                        .gap_2()
                        .text_sm()
                        .bg(danger.opacity(0.12))
                        .text_color(danger)
                        .child(div().flex_1().child(e))
                        .child(
                            Button::new("dismiss-ws-error")
                                .label(t!("common.close"))
                                .ghost()
                                .xsmall()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.error = None;
                                    cx.notify();
                                })),
                        ),
                )
            })
            .child(div().flex_1().overflow_hidden().child(content))
            .children(modal)
            .children(gpui_component::Root::render_dialog_layer(window, cx))
            .into_any_element()
    }
}

/// Icon của app (256 px, nhúng sẵn) cho màn hình khởi động.
fn app_icon() -> Arc<gpui::Image> {
    static ICON: OnceLock<Arc<gpui::Image>> = OnceLock::new();
    ICON.get_or_init(|| {
        Arc::new(gpui::Image::from_bytes(
            gpui::ImageFormat::Png,
            include_bytes!("../assets/app-icon-256.png").to_vec(),
        ))
    })
    .clone()
}

/// macOS: cho / không cho kéo cửa sổ bằng dải tiêu đề (`-[NSWindow setMovable:]`). Hệ điều hành
/// quyết định lúc nhấn chuột, nên đặt trước theo chỗ chuột đang trỏ (trên tab repo thì tắt).
#[cfg(target_os = "macos")]
fn set_window_movable(window: &Window, movable: bool) {
    use objc::{msg_send, runtime::Object, sel, sel_impl};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let Ok(handle) = HasWindowHandle::window_handle(window) else { return };
    let RawWindowHandle::AppKit(h) = handle.as_raw() else { return };
    // SAFETY: `ns_view` là NSView còn sống của cửa sổ này; chỉ gọi trên luồng giao diện.
    unsafe {
        let view = h.ns_view.as_ptr() as *mut Object;
        let ns_window: *mut Object = msg_send![view, window];
        if !ns_window.is_null() {
            let _: () = msg_send![ns_window, setMovable: movable as objc::runtime::BOOL];
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn set_window_movable(_: &Window, _: bool) {}

/// macOS: đặt chữ badge trên icon Dock (`-[NSDockTile setBadgeLabel:]`); 0 thì xoá.
#[cfg(target_os = "macos")]
fn set_dock_badge(count: usize) {
    use objc::{class, msg_send, runtime::Object, sel, sel_impl};
    use std::ffi::CString;
    // SAFETY: gọi trên luồng giao diện; NSApp và dockTile luôn tồn tại khi app đang chạy.
    unsafe {
        let app: *mut Object = msg_send![class!(NSApplication), sharedApplication];
        let tile: *mut Object = msg_send![app, dockTile];
        let label: *mut Object = if count == 0 {
            std::ptr::null_mut()
        } else {
            let c = CString::new(count.to_string()).unwrap();
            msg_send![class!(NSString), stringWithUTF8String: c.as_ptr()]
        };
        let _: () = msg_send![tile, setBadgeLabel: label];
    }
}

#[cfg(not(target_os = "macos"))]
fn set_dock_badge(_: usize) {}
