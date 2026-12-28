//! Giao diện panel AI giống bản GPUI (`crates/app/src/repo_view/agent.rs`): tab phiên, thanh phiên, tin nhắn,
//! nhóm bước làm việc, thẻ file / xin quyền / kết thúc lượt, ô soạn có chọn model / effort, màn trống.

use std::cell::Cell;
use std::hash::{Hash, Hasher};

use branchpad_agent::{CliKind, ToolKind};
use cpui::{Color, Font, IconName, Painter, Rect, Response, Sizing, Theme, Ui};

use crate::icons;
use crate::session::{self, Item, PermState, Session, ToolState};
use crate::{t, ChatApp};

/// Màu giao diện panel (app truyền vào theo theme; không có thì lấy từ theme CPUI).
#[derive(Clone, Copy, Debug)]
pub struct Chrome {
    pub bg: Color,
    pub card: Color,
    pub border: Color,
    pub fg: Color,
    pub muted: Color,
    pub primary: Color,
    pub on_primary: Color,
    pub hover: Color,
    pub tab_bar: Color,
    pub tab_active: Color,
    pub success: Color,
    pub danger: Color,
    pub warning: Color,
}

impl Chrome {
    pub fn from_theme(t: &Theme) -> Self {
        Self {
            bg: t.background,
            card: t.surface,
            border: t.border,
            fg: t.foreground,
            muted: t.muted_foreground,
            primary: t.accent,
            on_primary: t.accent_foreground,
            hover: t.muted,
            tab_bar: t.surface,
            tab_active: t.background,
            success: t.success,
            danger: t.danger,
            warning: t.warning,
        }
    }
}

const XS: f32 = 12.0;

/// Thao tác trên một tin trong hàng chờ.
#[derive(Clone, Copy)]
enum QueueAct {
    SendNow,
    Edit,
    Remove,
}
const SM: f32 = 14.0;

thread_local! {
    static HOVER: Cell<u64> = const { Cell::new(0) };
    /// Tab phiên có chuột ở nút đóng (`id + 1`, 0 = không tab nào).
    static CLOSE_HOVER: Cell<u64> = const { Cell::new(0) };
}

fn key_of(k: impl Hash) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    k.hash(&mut h);
    h.finish() | 1
}

/// Ô vẽ bằng canvas có trạng thái hover (một ô trong cả cửa sổ).
fn hot(ui: &mut Ui<'_>, key: impl Hash, w: impl Into<Sizing>, h: f32, draw: impl FnOnce(&mut Painter<'_>, bool)) -> Response {
    let k = key_of(key);
    let hovered = HOVER.with(|c| c.get() == k);
    let r = ui.canvas(w, h).paint(|p| draw(p, hovered));
    HOVER.with(|c| {
        if r.hovered() {
            c.set(k);
        } else if c.get() == k {
            c.set(0);
        }
    });
    r
}

fn text_v(p: &mut Painter<'_>, f: Font, x: f32, h: f32, s: &str, c: Color) {
    p.text(f, (x, (h - f.size * 1.25) / 2.0), s, c);
}

fn fit(p: &Painter<'_>, f: Font, s: &str, max: f32) -> String {
    if p.measure(f, s) <= max {
        return s.to_string();
    }
    let mut end = s.len();
    while end > 0 && p.measure(f, &s[..end]) + p.measure(f, "…") > max {
        end = s[..end].char_indices().next_back().map_or(0, |(i, _)| i);
    }
    format!("{}…", &s[..end])
}

/// Avatar tròn của agent: nền nhạt cùng màu, viền, logo bằng 55% cỡ.
pub fn avatar(ui: &mut Ui<'_>, kind: CliKind, size: f32, c: &Chrome) {
    let color = icons::agent_color(kind, c.fg);
    ui.canvas(size, size).paint(|p| {
        p.rounded(Rect::new(0.0, 0.0, size, size), size / 2.0, color.alpha(0.3));
        p.rounded(Rect::new(1.0, 1.0, size - 2.0, size - 2.0), size / 2.0 - 1.0, c.bg);
        p.rounded(Rect::new(1.0, 1.0, size - 2.0, size - 2.0), size / 2.0 - 1.0, color.alpha(0.14));
        let s = size * 0.55;
        icons::agent(p, kind, Rect::new((size - s) / 2.0, (size - s) / 2.0, s, s), color);
    });
}

/// Nút tròn nổi giữa mép dưới khung chat: cuộn xuống tin mới nhất. Trả về `true` khi bấm.
pub fn to_end_button(ui: &mut Ui<'_>, c: &Chrome) -> bool {
    ui.row().self_end().justify_self_center().pb(12).children(|ui| {
        ui.row().size(32, 32).center().rounded_full().bg(c.card).border(1, c.border).shadow_md().overflow_hidden().children(|ui| {
            let label = t!("agent.scroll_to_end");
            ui.button(&label).icon(IconName::ArrowDown).icon_only().ghost().tooltip(&label).clicked()
        })
    })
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

/// Việc chọn trong khung chat (xử lý sau khi vẽ).
pub enum Act {
    Toggle(usize),
    Answer(usize, PermState),
    Starter(&'static str),
    /// Trích dẫn (chuột phải lên câu trả lời): đoạn đang bôi đen, không thì cả tin nhắn.
    Quote(String),
    /// Bấm ảnh trong tin đã gửi: mở ảnh (app mở trong trình soạn).
    Open(std::path::PathBuf),
    /// "View diff" trên thẻ file AI đã sửa (đường dẫn như trên thẻ).
    ViewDiff(String),
    /// Bấm link trong tin nhắn (URL hoặc đường dẫn file).
    Link(String),
}

impl ChatApp {
    pub(crate) fn chrome(&self, ui: &Ui<'_>) -> Chrome {
        self.chrome.unwrap_or_else(|| Chrome::from_theme(&ui.theme()))
    }

    /// Tab phiên (bản GPUI: cao 32, nền thanh tab, tab rộng tối đa 180, viền phải).
    pub(crate) fn tabs(&mut self, ui: &mut Ui<'_>) {
        // Vòng xoay chạy thật khi có phiên đang chạy (~30 khung / giây cho nhẹ).
        let spin = icons::spin_angle();
        if self.sessions.iter().any(Session::is_running) {
            ui.request_repaint_after(std::time::Duration::from_millis(33));
        }
        let c = self.chrome(ui);
        let mut select = None;
        let mut close = None;
        let mut add = false;
        let mut history = false;
        let close_hover = CLOSE_HOVER.with(Cell::get);
        let mut x_hover = 0;
        ui.row().w_fill().h(32).items_center().bg(c.tab_bar).children(|ui| {
            ui.scroll().flex_row().w_fill().h(32).children(|ui| {
                for (i, s) in self.sessions.iter().enumerate() {
                    let active = i == self.active;
                    let title = if s.title.is_empty() { t!("agent.session.new").to_string() } else { s.title.clone() };
                    let running = s.is_running();
                    let failed = !running && s.items.last().is_some_and(|it| matches!(it, Item::TurnEnd { ok: false, .. }));
                    let w = (8.0 + 14.0 + 6.0 + title.chars().count() as f32 * 7.4 + 6.0 + if running || failed { 18.0 } else { 0.0 } + 28.0).min(188.0);
                    let r = hot(ui, ("tab", s.id), w, 32.0, |p, hov| {
                        let (w, h) = p.size();
                        if active {
                            p.rect(Rect::new(0.0, 0.0, w, h), c.tab_active);
                        } else if hov {
                            p.rect(Rect::new(0.0, 0.0, w, h), c.hover);
                        }
                        p.rect(Rect::new(w - 1.0, 0.0, 1.0, h), c.border);
                        icons::agent(p, s.cli, Rect::new(8.0, (h - 14.0) / 2.0, 14.0, 14.0), icons::agent_color(s.cli, c.fg));
                        let f = Font::ui(SM);
                        let room = w - 28.0 - 32.0 - if running || failed { 18.0 } else { 0.0 };
                        let label = fit(p, f, &title, room);
                        text_v(p, f, 28.0, h, &label, if active { c.fg } else { c.muted });
                        let sx = 28.0 + p.measure(f, &label) + 6.0;
                        if running {
                            icons::spinner(p, Rect::new(sx, (h - 12.0) / 2.0, 12.0, 12.0), spin, c.primary);
                        } else if failed {
                            icons::circle_mark(p, false, Rect::new(sx, (h - 12.0) / 2.0, 12.0, 12.0), c.danger);
                        }
                        // Nút đóng 20×20, icon × 14 px (trước là chữ "×" cỡ XS, bé khó bấm).
                        let on = close_hover == s.id + 1;
                        let bx = w - 24.0;
                        if on {
                            p.rounded(Rect::new(bx, (h - 20.0) / 2.0, 20.0, 20.0), 4.0, c.fg.alpha(0.12));
                        }
                        p.icon(IconName::Close, Rect::new(bx + 3.0, (h - 14.0) / 2.0, 14.0, 14.0), if on { c.fg } else { c.muted });
                    });
                    let x = ui.input().pointer.map_or(-1.0, |(px, _)| px - r.rect().x);
                    let on_x = x > r.rect().w - 30.0;
                    if r.hovered() && on_x {
                        x_hover = s.id + 1;
                    }
                    if r.clicked() {
                        if on_x {
                            close = Some(i);
                        } else {
                            select = Some(i);
                        }
                    }
                    // Bấm chuột giữa vào bất kỳ chỗ nào trên tab cũng đóng (như tab trình soạn).
                    if r.middle_clicked() {
                        close = Some(i);
                    }
                }
            });
            ui.row().h(32).px(4).gap(2).items_center().children(|ui| {
                let b = ui.button("").icon(IconName::History).small().tooltip(t!("agent.history.tooltip"));
                history = if self.show_history { b.outline() } else { b.ghost() }.clicked();
                add = ui.button("").icon(IconName::Plus).small().ghost().tooltip(t!("agent.session.new_tooltip")).clicked();
                if ui.button("").icon(IconName::PanelRight).small().ghost().tooltip(t!("agent.panel.close", keys = crate::i18n::keys("mod-4"))).clicked() {
                    self.close_requested = true;
                }
            });
        });
        ui.separator();
        if x_hover != close_hover {
            CLOSE_HOVER.with(|h| h.set(x_hover));
            ui.request_repaint();
        }
        if let Some(i) = select {
            self.active = i;
            self.show_history = false;
        }
        if let Some(i) = close {
            if let Some(run) = &self.sessions[i].run {
                run.cancel();
            }
            self.sessions.remove(i);
            if self.sessions.is_empty() {
                self.sessions.push(Session::new(self.next_id, self.default_cli()));
                self.next_id += 1;
            }
            if self.active >= self.sessions.len() || self.active > i {
                self.active = self.active.saturating_sub(1);
            }
        }
        if add {
            self.new_session();
        }
        if history {
            self.toggle_history();
        }
    }

    /// Thanh phiên (cao 36): chưa chạy thì chọn CLI (+ hạn mức gói); đã chạy thì CLI, nơi chạy, hạn mức gói,
    /// nút mở worktree và viên trạng thái.
    pub(crate) fn session_bar(&mut self, ui: &mut Ui<'_>) {
        let c = self.chrome(ui);
        let repo_name = self.repo.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        // CLI chưa cài (đã dò xong mà không thấy): nút chọn có tooltip cách cài.
        let missing: Vec<CliKind> = CliKind::ALL.into_iter().filter(|k| self.missing(*k)).collect();
        let worktree = self.worktree_dir(&self.sessions[self.active]);
        let s = &self.sessions[self.active];
        let kind = s.cli;
        let mut pick = None;
        let mut refresh = false;
        let mut open_worktree = false;
        ui.row().w_fill().h(36).px(8).gap(4).items_center().children(|ui| {
            if s.is_blank() {
                for k in CliKind::ALL {
                    let sel = k == s.cli;
                    let label = k.label();
                    let w = 8.0 + 14.0 + 6.0 + label.chars().count() as f32 * 7.0 + 10.0;
                    let r = hot(ui, ("cli", k as u8), w, 24.0, |p, hov| {
                        let (w, h) = p.size();
                        if sel {
                            p.rounded(Rect::new(0.0, 0.0, w, h), 6.0, c.border);
                            p.rounded(Rect::new(1.0, 1.0, w - 2.0, h - 2.0), 5.0, c.card);
                        } else if hov {
                            p.rounded(Rect::new(0.0, 0.0, w, h), 6.0, c.hover);
                        }
                        icons::agent(p, k, Rect::new(8.0, (h - 14.0) / 2.0, 14.0, 14.0), icons::agent_color(k, c.fg));
                        text_v(p, Font::ui(XS), 28.0, h, label, c.fg);
                    });
                    if missing.contains(&k) {
                        ui.tooltip(&r, t!("agent.cli.not_installed"));
                    }
                    if r.clicked() {
                        pick = Some(k);
                    }
                }
                ui.spacer();
                refresh = self.quota_pill(ui, kind, &c);
            } else {
                let (label, color) = if s.is_running() {
                    (t!("agent.status.running"), c.primary)
                } else {
                    match s.items.iter().rev().find_map(|i| if let Item::TurnEnd { ok, .. } = i { Some(*ok) } else { None }) {
                        Some(true) => (t!("agent.status.done"), c.success),
                        Some(false) => (t!("agent.status.failed"), c.danger),
                        None => (t!("agent.status.idle"), c.muted),
                    }
                };
                ui.canvas(16, 16).paint(|p| icons::agent(p, kind, Rect::new(0.0, 0.0, 16.0, 16.0), icons::agent_color(kind, c.fg)));
                ui.text(kind.label()).text_size(SM).font_weight(cpui::FontWeight::MEDIUM);
                let place = s.run_dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or(repo_name);
                ui.text(place).text_size(XS).muted().truncate().w_fill();
                refresh = self.quota_pill(ui, kind, &c);
                if worktree.is_some() {
                    open_worktree = ui
                        .button(t!("agent.worktree.open"))
                        .icon(IconName::GitBranch)
                        .small()
                        .ghost()
                        .tooltip(t!("agent.worktree.open_tooltip"))
                        .clicked();
                }
                let running = s.is_running();
                ui.row().px(8).py(1).gap(4).items_center().rounded_full().bg(color.alpha(0.14)).children(|ui| {
                    if running {
                        ui.spinner().size(12);
                    }
                    ui.text(label).text_size(XS).font_weight(cpui::FontWeight::MEDIUM).text_color(color);
                });
            }
        });
        ui.separator();
        if let Some(dir) = worktree.filter(|_| open_worktree) {
            self.requests.push(crate::Request::OpenRepo(dir));
        }
        if refresh {
            self.refresh_quota(kind, true);
        }
        if let Some(k) = pick {
            let s = &mut self.sessions[self.active];
            s.cli = k;
            s.model = None;
            s.effort = None;
            self.refresh_quota(k, false);
        }
    }

    /// Hạn mức gói của CLI: mỗi hạn mức một viên "5h 88%" (màu theo mức còn lại, tối đa 2 viên sắp hết nhất),
    /// rê chuột xem giờ reset, bấm để lấy lại (trả về `true`). Chưa lấy lần nào thì không hiện.
    fn quota_pill(&self, ui: &mut Ui<'_>, kind: CliKind, c: &Chrome) -> bool {
        let Some(q) = self.quota.get(&kind) else { return false };
        let pills = q.pills();
        let failed = q.error.is_some() && q.items.is_empty();
        let (_, r) = ui.row().gap(4).items_center().children_with_response(|ui| {
            if q.loading {
                ui.spinner().size(12);
            } else if failed {
                ui.canvas(12, 12).paint(|p| icons::circle_mark(p, false, Rect::new(0.0, 0.0, 12.0, 12.0), c.muted));
            }
            for (name, left) in &pills {
                let color = if *left < 15 { c.danger } else if *left < 40 { c.warning } else { c.muted };
                ui.row().px(6).py(1).rounded_sm().bg(color.alpha(0.12)).children(|ui| {
                    ui.text(format_args!("{name} {left}%")).text_size(XS).text_color(color);
                });
            }
        });
        ui.tooltip(&r, q.tooltip(branchpad_core::now_unix()));
        if r.hovered() {
            ui.set_cursor(cpui::CursorIcon::Pointer);
        }
        r.clicked()
    }

    /// Chưa có CLI trên máy (bản GPUI): avatar, "… CLI is not installed", cách cài, nút mở Cài đặt.
    pub(crate) fn missing_cli(&mut self, ui: &mut Ui<'_>, kind: CliKind, c: &Chrome) {
        let mut settings = false;
        ui.scroll().w_fill().h_fill().p(16).gap(12).items_center().justify_center().children(|ui| {
            avatar(ui, kind, 48.0, c);
            ui.text(t!("agent.missing.title", cli = kind.label())).text_size(16).font_bold();
            ui.text(t!("agent.missing.hint")).text_size(SM).muted().text_align(cpui::Align::Center);
            ui.column().w_fill().px(12).py(8).rounded_md().border(1, c.border).bg(c.card).children(|ui| {
                ui.text(kind.install_hint()).text_size(XS).mono().selectable();
            });
            settings = ui.button(t!("agent.missing.open_settings")).icon(IconName::Settings).small().clicked();
        });
        if settings {
            self.requests.push(crate::Request::OpenSettings);
        }
    }

    /// Danh sách phiên đã lưu (bản GPUI): tiêu đề, mỗi phiên một dòng có avatar, tên, CLI · giờ · số tin ·
    /// "view only", nút × xoá; bấm dòng để mở lại. Đang đọc / lỗi / trống thì chữ ở giữa.
    pub(crate) fn history_list(&mut self, ui: &mut Ui<'_>) {
        let c = self.chrome(ui);
        let center = |ui: &mut Ui<'_>, text: &str, color: Color| {
            ui.column().w_fill().h_fill().p(16).items_center().justify_center().children(|ui| {
                ui.text(text).text_size(SM).text_color(color).text_align(cpui::Align::Center);
            });
        };
        let list = match &self.history {
            None => return center(ui, t!("agent.history.loading"), c.muted),
            Some(Err(e)) => return center(ui, &t!("agent.history.error", e = e), c.danger),
            Some(Ok(list)) if list.is_empty() => return center(ui, t!("agent.history.empty"), c.muted),
            Some(Ok(list)) => list,
        };
        let now = branchpad_core::now_unix();
        let (mut open, mut delete) = (None, None);
        ui.scroll().w_fill().h_fill().children(|ui| {
            ui.row().w_fill().px(12).py(8).children(|ui| {
                ui.text(t!("agent.history.title")).text_size(XS).font_weight(cpui::FontWeight::SEMIBOLD).muted();
            });
            for h in list {
                ui.key(&h.id, |ui| {
                    let kind = CliKind::from_id(&h.cli).unwrap_or_default();
                    let title = if h.title.is_empty() { t!("agent.session.new") } else { &h.title };
                    let mut meta = vec![kind.label().to_string(), crate::i18n::relative_time(h.updated, now), t!("agent.history.messages", n = h.messages)];
                    if !h.can_resume {
                        meta.push(t!("agent.history.no_resume").to_string());
                    }
                    let k = key_of(("history", &h.id));
                    let row = ui.row().w_fill().px(12).py(8).gap(8).items_center();
                    let row = if HOVER.with(|v| v.get() == k) { row.bg(c.hover) } else { row };
                    let (_, r) = row.children_with_response(|ui| {
                        avatar(ui, kind, 26.0, &c);
                        ui.column().w_fill().gap(2).children(|ui| {
                            ui.text(title).text_size(SM).truncate().w_fill();
                            ui.text(meta.join("  ·  ")).text_size(XS).muted().truncate().w_fill();
                        });
                        if ui.button("×").small().ghost().tooltip(t!("agent.history.delete")).clicked() {
                            delete = Some(h.id.clone());
                        }
                    });
                    HOVER.with(|v| {
                        if r.hovered() {
                            v.set(k);
                        } else if v.get() == k {
                            v.set(0);
                        }
                    });
                    if r.hovered() {
                        ui.set_cursor(cpui::CursorIcon::Pointer);
                    }
                    if r.clicked() {
                        open = Some(h.id.clone());
                    }
                    ui.separator();
                });
            }
        });
        if let Some(id) = delete {
            self.delete_history(id);
        } else if let Some(id) = open {
            self.open_history(&id);
        }
    }

    /// Màn trống của phiên mới: avatar 48, tiêu đề, gợi ý, ba câu mở đầu.
    pub(crate) fn welcome(&mut self, ui: &mut Ui<'_>, c: &Chrome) -> Option<&'static str> {
        const STARTERS: [&str; 3] = ["agent.starter.explain", "agent.starter.review", "agent.starter.tests"];
        let kind = self.sessions[self.active].cli;
        let mut picked = None;
        ui.scroll().w_fill().h_fill().px(16).py(24).gap(16).items_center().children(|ui| {
            avatar(ui, kind, 48.0, c);
            ui.column().gap(4).items_center().children(|ui| {
                ui.text(t!("agent.empty.title", cli = kind.label())).text_size(16).font_bold();
                ui.text(t!("agent.empty.hint")).text_size(SM).muted().text_align(cpui::Align::Center);
            });
            ui.column().w_fill().gap(8).children(|ui| {
                for key in STARTERS {
                    let text = crate::i18n::tr(key);
                    let r = hot(ui, ("starter", key), Sizing::FILL, 38.0, |p, hov| {
                        let (w, h) = p.size();
                        p.rounded(Rect::new(0.0, 0.0, w, h), 6.0, if hov { c.primary.alpha(0.5) } else { c.border });
                        p.rounded(Rect::new(1.0, 1.0, w - 2.0, h - 2.0), 5.0, if hov { c.hover } else { c.bg });
                        p.icon(IconName::Sparkle, Rect::new(12.0, (h - 14.0) / 2.0, 14.0, 14.0), c.primary);
                        let s = fit(p, Font::ui(SM), text, w - 44.0);
                        text_v(p, Font::ui(SM), 34.0, h, &s, c.fg);
                    });
                    if r.clicked() {
                        picked = Some(text);
                    }
                }
            });
        });
        picked
    }

    /// Ô soạn (bản GPUI): thẻ bo 16, viền màu chính khi đang gõ, ô nhập không viền, hàng dưới có model / effort,
    /// gợi ý phím, Stop, Run / Continue / Queue.
    pub(crate) fn composer(&mut self, ui: &mut Ui<'_>) {
        let c = self.chrome(ui);
        let i = self.active;
        let running = self.sessions[i].is_running();
        let can_resume = self.sessions[i].cli_session.is_some();
        let (send_label, hint) = if running {
            (t!("agent.button.queue"), t!("agent.composer.hint_running", enter = crate::i18n::keys("enter"), newline = crate::i18n::keys("shift-enter")))
        } else if can_resume {
            (t!("agent.button.continue"), t!("agent.composer.hint_continue", enter = crate::i18n::keys("enter"), newline = crate::i18n::keys("shift-enter")))
        } else {
            (t!("agent.button.run"), t!("agent.composer.hint", enter = crate::i18n::keys("enter"), newline = crate::i18n::keys("shift-enter")))
        };
        let mut send = false;
        let mut stop = false;
        let mut queue_act = None;
        let focused = self.composer_focused;
        let mut field_theme = ui.theme();
        field_theme.background = c.card;
        field_theme.surface = c.card;
        field_theme.border = c.card;
        field_theme.border_strong = c.card;
        field_theme.ring = c.card.alpha(0.0);
        // Viền ô nhập lúc focus pha từ `accent`: cũng đặt bằng nền thẻ (viền xanh vẽ ở thẻ bên ngoài).
        field_theme.accent = c.card;
        // Con trỏ vẫn màu chính (bản vá `Theme::caret` trong vendor/cpui).
        field_theme.caret = Some(c.primary);
        let kind = self.sessions[i].cli;
        let models = self.models(kind);
        ui.column().w_fill().px(12).pt(4).pb(8).gap(6).children(|ui| {
            // Hàng chờ: một thẻ có tiêu đề (số tin, trạng thái), mỗi tin một dòng có số thứ tự, nội dung (tối đa
            // 2 dòng, số ảnh kèm theo) và các nút Gửi ngay / Sửa / Bỏ.
            let queued = &self.sessions[i].queued;
            if !queued.is_empty() {
                let title = if running { t!("agent.queue.title", n = queued.len()) } else { t!("agent.queue.paused", n = queued.len()) };
                ui.column().w_fill().rounded_lg().border(1, c.border).bg(c.bg).children(|ui| {
                    ui.row().w_fill().gap(6).px(10).pt(7).pb(5).items_center().children(|ui| {
                        ui.icon(IconName::List).size(13).text_color(c.primary);
                        ui.text(title).text_size(XS).muted().truncate().w_fill();
                    });
                    for (q, msg) in queued.iter().enumerate() {
                        let (text, imgs) = session::split_images(msg);
                        let text = session::split_quotes(&text).1;
                        let text = text.trim();
                        ui.key(("queued", q), |ui| {
                            ui.separator();
                            ui.row().w_fill().gap(8).pl(10).pr(4).py(6).items_center().children(|ui| {
                                ui.column().w(20).h(20).rounded_full().bg(c.primary.alpha(0.14)).items_center().justify_center().children(|ui| {
                                    ui.text(format!("{}", q + 1)).text_size(11.0).text_color(c.primary).font_weight(cpui::FontWeight::SEMIBOLD);
                                });
                                ui.column().w_fill().gap(2).children(|ui| {
                                    let mut lines = text.lines().filter(|l| !l.trim().is_empty());
                                    let first = lines.next().unwrap_or_default();
                                    ui.text(first).text_size(SM).truncate().w_fill();
                                    let more = lines.next();
                                    if more.is_some() || !imgs.is_empty() {
                                        ui.row().gap(6).items_center().children(|ui| {
                                            if !imgs.is_empty() {
                                                ui.icon(IconName::Image).size(12).text_color(c.muted);
                                                ui.text(t!("agent.queue.images", n = imgs.len())).text_size(XS).muted();
                                            }
                                            if let Some(l) = more {
                                                ui.text(l.trim()).text_size(XS).muted().truncate().w_fill();
                                            }
                                        });
                                    }
                                });
                                ui.row().gap(2).items_center().children(|ui| {
                                    if ui.button(t!("agent.queue.send_now_label")).icon(IconName::ArrowUp).small().outline().tooltip(t!("agent.queue.send_now")).clicked() {
                                        queue_act = Some((q, QueueAct::SendNow));
                                    }
                                    if ui.button("").icon(IconName::Edit).small().ghost().tooltip(t!("agent.queue.edit")).clicked() {
                                        queue_act = Some((q, QueueAct::Edit));
                                    }
                                    if ui.button("").icon(IconName::Close).small().ghost().tooltip(t!("agent.queue.remove")).clicked() {
                                        queue_act = Some((q, QueueAct::Remove));
                                    }
                                });
                            });
                        });
                    }
                });
            }
            // File đính kèm chờ gửi: chip icon + tên, rê chuột hiện đường dẫn, nút ✕ bỏ.
            let mut unfile = None;
            if !self.files.is_empty() {
                let repo = self.repo.clone();
                ui.flow().w_fill().gap(6).children(|ui| {
                    for (k, f) in self.files.iter().enumerate() {
                        let rel = session::mention(&repo, f);
                        ui.key(("file-chip", k), |ui| {
                            if file_chip(ui, f.is_dir(), &chip_name(rel.trim_start_matches('@').trim_matches('"')), &rel[1..], true, &c) {
                                unfile = Some(k);
                            }
                        });
                    }
                });
            }
            if let Some(k) = unfile {
                self.files.remove(k);
            }
            // Ảnh đính kèm chờ gửi: ô ảnh thu nhỏ 72×56 có nút ✕ ở góc (như bản GPUI). Ảnh không giải
            // mã được (gif, heic…) thì hiện thẻ tên file.
            let mut remove = None;
            if !self.images.is_empty() {
                let thumbs = &mut self.thumbs;
                ui.flow().w_fill().gap(8).children(|ui| {
                    for (k, img) in self.images.iter().enumerate() {
                        let name = img.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                        ui.key(("img", k), |ui| {
                            if let Some(bmp) = thumbs.get(img) {
                                ui.stack().size(crate::thumb::W, crate::thumb::H).rounded_lg().overflow_hidden().border(1, c.border).bg(c.bg).children(|ui| {
                                    ui.image(bmp).size(crate::thumb::W, crate::thumb::H).alt(&name);
                                    // Nút bỏ: chấm tròn tối 18px góc trên phải, rê chuột thì đỏ.
                                    ui.row().size(crate::thumb::W, crate::thumb::H).justify_end().items_start().p(3).children(|ui| {
                                        let r = hot(ui, ("img-x", k), 18.0, 18.0, |p, hov| {
                                            p.rounded(Rect::new(0.0, 0.0, 18.0, 18.0), 9.0, if hov { c.danger } else { Color::hex(0x000000).alpha(0.75) });
                                            p.icon(IconName::Close, Rect::new(4.0, 4.0, 10.0, 10.0), Color::hex(0xffffff));
                                        });
                                        if r.clicked() {
                                            remove = Some(k);
                                        }
                                    });
                                });
                            } else {
                                ui.row().gap(4).pl(8).pr(2).py(2).items_center().rounded_lg().border(1, c.border).bg(c.bg).children(|ui| {
                                    ui.icon(IconName::Image).size(14).text_color(c.primary);
                                    ui.text(&name).text_size(XS).truncate().w(160);
                                    if ui.button("").icon(IconName::Close).small().ghost().tooltip(t!("agent.images.remove")).clicked() {
                                        remove = Some(k);
                                    }
                                });
                            }
                        });
                    }
                });
            }
            if let Some(k) = remove {
                self.images.remove(k);
                self.thumbs.retain(&self.images);
            }
            // Đoạn trích dẫn chờ gửi: thẻ có vạch màu bên trái, nút ✕ bỏ.
            let header = t!("agent.quote.header", cli = kind.label());
            let mut unquote = None;
            for (k, q) in self.quotes.iter().enumerate() {
                ui.key(("quote", k), |ui| {
                    ui.row().w_fill().gap(4).items_start().children(|ui| {
                        ui.column().w_fill().children(|ui| quote_card(ui, Some(&header), &session::short(q, 280), &c));
                        if ui.button("").icon(IconName::Close).small().ghost().tooltip(t!("agent.quote.remove")).clicked() {
                            unquote = Some(k);
                        }
                    });
                });
            }
            if let Some(k) = unquote {
                self.quotes.remove(k);
            }
            if let Some(e) = &self.image_error {
                ui.text(e).text_size(XS).text_color(c.danger);
            }
            // Đang kéo file qua cửa sổ: viền thẻ soạn sáng lên để thả ảnh vào.
            let hovering = ui.files_hovering();
            let mut field = None;
            let (_, card) = ui
                .column()
                .w_fill()
                .rounded(16)
                .border(1, if focused || hovering { c.primary } else { c.border })
                .bg(c.card)
                .shadow_sm()
                .children_with_response(|ui| {
                    // Thanh nắm ở mép trên thẻ: kéo lên cho ô soạn cao thêm, kéo xuống thấp lại (đặt cỡ cố định);
                    // bấm đúp về tự giãn theo nội dung.
                    let max_rows = ((self.panel_rect.h * 0.6 / INPUT_LINE).floor() as u32).clamp(INPUT_ROWS, INPUT_ROWS_MAX);
                    // Tự giãn: số dòng hiện ra của chữ đang gõ, kể cả dòng tự xuống.
                    let font = Font::ui(ui.theme().font_size);
                    let auto = auto_rows(&self.input, self.input_w - 24.0, max_rows, |l| ui.font_system().measure(font, l));
                    // Cỡ kéo tay là chiều cao tối thiểu: gõ dài hơn thì vẫn tự cao thêm (trước bị cố định, phải kéo tay).
                    let rows = auto.max(self.input_rows);
                    let dragging = self.input_resize.is_some();
                    let grip = hot(ui, "composer-grip", Sizing::FILL, 8.0, |p, hov| {
                        // Luôn hiện mờ cho biết kéo được; rê chuột vào thì rõ, đang kéo thì màu chính.
                        let (w, _) = p.size();
                        let color = if dragging { c.primary } else if hov { c.muted.alpha(0.8) } else { c.muted.alpha(0.25) };
                        p.rounded(Rect::new((w - 36.0) / 2.0, 3.0, 36.0, 4.0), 2.0, color);
                    });
                    if grip.hovered() || dragging {
                        ui.set_cursor(cpui::CursorIcon::ResizeRow);
                    }
                    let input = ui.input();
                    let (pointer, down) = (input.pointer, input.down);
                    if grip.double_clicked() {
                        self.input_rows = 0;
                        self.input_resize = None;
                    } else if grip.pressed() && !dragging {
                        if let Some((_, y)) = pointer {
                            self.input_resize = Some((y, rows));
                        }
                    }
                    if let Some((y0, rows0)) = self.input_resize {
                        match pointer.filter(|_| down) {
                            // Chỉ bấm (chưa kéo) thì vẫn tự giãn.
                            Some((_, y)) if (y - y0).abs() < 1.0 => {}
                            Some((_, y)) => {
                                let rows = rows0 as f32 + (y0 - y) / INPUT_LINE;
                                self.input_rows = (rows.round().max(0.0) as u32).clamp(INPUT_ROWS, max_rows);
                            }
                            None => self.input_resize = None,
                        }
                    }
                    let rows = if self.input_rows == 0 { auto } else { auto.max(self.input_rows.clamp(INPUT_ROWS, max_rows)) };
                    ui.column().w_fill().px(4).children(|ui| {
                        let r = ui.with_theme(field_theme, |ui| {
                            ui.textarea(&mut self.input).multiline(rows).placeholder(t!("agent.input.placeholder")).autofocus().response()
                        });
                        if r.rect().w > 0.0 {
                            (self.input_w, self.input_h) = (r.rect().w, r.rect().h);
                        }
                        self.composer_focused = r.focused();
                        // Cmd+V khi clipboard có ảnh (ảnh chụp màn hình…): đính kèm.
                        if r.pasted() {
                            if let Some(img) = ui.clipboard_image() {
                                self.paste_image(img.png());
                            }
                        }
                        // CPUI 0.1.4: Enter trong ô nhiều dòng luôn chèn xuống dòng; Enter không kèm Shift thì gửi
                        // phần chữ đã cắt khoảng trắng.
                        if ui.key_pressed_on(&r, cpui::Key::Enter) && !ui.input().shift {
                            send = true;
                        }
                        field = Some(r);
                    });
                    // Hàng dưới: đính kèm ảnh, chọn model / effort, gợi ý phím, Stop, Run. Panel hẹp thì nút gửi xuống
                    // dòng riêng. Sau Dừng còn tin chờ: Gửi với ô trống gửi tin chờ kế tiếp (bản GPUI). Chưa dò xong /
                    // thiếu CLI thì khoá.
                    let paused = !running && !self.sessions[i].queued.is_empty();
                    let missing = self.detect.is_some() || self.binary(kind).is_none();
                    let empty = (self.input.trim().is_empty() && self.images.is_empty() && self.quotes.is_empty() && self.files.is_empty() && !paused) || missing;
                    let buttons = |ui: &mut Ui<'_>, send: &mut bool, stop: &mut bool| {
                        ui.text(&hint).text_size(XS).muted().truncate().text_align(cpui::Align::End).w_fill();
                        if running {
                            *stop = ui.button(t!("agent.button.stop")).icon(IconName::Close).small().danger().clicked();
                        }
                        let tip = format!("{send_label} (↵)");
                        *send |= ui.button(send_label).icon(IconName::ArrowUp).small().primary().disabled(empty).tooltip(tip).clicked();
                    };
                    let mut attach = false;
                    let pickers = |this: &mut Self, ui: &mut Ui<'_>, attach: &mut bool| {
                        *attach = ui.button("").icon(IconName::FileImage).small().ghost().tooltip(t!("agent.images.attach_tooltip", paste = crate::i18n::keys("mod-v"))).clicked();
                        this.model_picker(ui, &c, kind, &models);
                        this.effort_picker(ui, kind);
                    };
                    if self.panel_w >= 600.0 {
                        ui.row().w_fill().px(10).pb(8).pt(4).gap(6).items_center().children(|ui| {
                            pickers(self, ui, &mut attach);
                            buttons(ui, &mut send, &mut stop);
                        });
                    } else {
                        ui.row().w_fill().px(10).pt(4).gap(4).items_center().children(|ui| pickers(self, ui, &mut attach));
                        ui.row().w_fill().px(10).pb(8).pt(2).gap(6).items_center().children(|ui| buttons(ui, &mut send, &mut stop));
                    }
                    if attach {
                        let images = ["png", "jpg", "jpeg", "gif", "webp", "bmp", "tiff", "heic"];
                        let dialog = cpui::FileDialog::open_files().title(t!("agent.images.pick")).filter(t!("agent.images.title"), &images);
                        ui.show_file_dialog(("chat-attach", &self.repo), dialog);
                    }
                });
            // Bấm chỗ trống trên thẻ soạn (ngoài nút): con trỏ vào ô nhập.
            if let Some(r) = field.filter(|_| card.clicked() || std::mem::take(&mut self.focus_composer)) {
                ui.focus(&r);
            }
            if let Some(paths) = ui.file_dialog_result(("chat-attach", &self.repo)).map(<[std::path::PathBuf]>::to_vec) {
                self.attach(paths);
                self.focus_composer = true;
            }
        });
        match queue_act {
            Some((q, QueueAct::Remove)) => {
                self.sessions[i].queued.remove(q);
            }
            Some((q, QueueAct::Edit)) => {
                // Đưa tin về ô soạn (nối sau phần đang gõ), ảnh về danh sách ảnh đính kèm.
                let (text, imgs) = session::split_images(&self.sessions[i].queued.remove(q));
                let text = text.trim();
                if self.input.trim().is_empty() {
                    self.input = text.to_string();
                } else if !text.is_empty() {
                    self.input = format!("{}\n\n{text}", self.input.trim_end());
                }
                self.images.extend(imgs);
            }
            Some((q, QueueAct::SendNow)) => {
                let s = &mut self.sessions[i];
                let msg = s.queued.remove(q);
                if s.is_running() {
                    // Dừng lượt đang chạy; lượt kết thúc thì `poll` gửi tin này (đã đưa lên đầu hàng chờ).
                    s.queued.insert(0, msg);
                    s.send_now = true;
                    if let Some(run) = &s.run {
                        run.cancel();
                    }
                    s.stopping = true;
                } else {
                    self.show_history = false;
                    self.send(i, msg, Some(ui.waker()));
                }
            }
            None => {}
        }
        if stop {
            let s = &mut self.sessions[i];
            if let Some(run) = &s.run {
                run.cancel();
                s.stopping = true;
            }
        }
        if send {
            let i = self.active;
            if !self.input.trim().is_empty() || !self.images.is_empty() || !self.quotes.is_empty() || !self.files.is_empty() {
                let mut text = std::mem::take(&mut self.input).trim().to_string();
                let images = std::mem::take(&mut self.images);
                // Chip file thành dòng `@đường/dẫn` đầu tin (đọc lại bằng `split_mentions`).
                let mentions: Vec<String> = std::mem::take(&mut self.files).iter().map(|f| session::mention(&self.repo, f)).collect();
                text = session::join_mentions(&mentions, &text);
                self.image_error = None;
                // Đoạn trích dẫn ghép vào đầu tin dạng khối `>` (đọc lại bằng `split_quotes`).
                if !self.quotes.is_empty() {
                    let header = t!("agent.quote.header", cli = self.sessions[i].cli.label());
                    text = session::join_quotes(&header, &std::mem::take(&mut self.quotes), &text);
                }
                // Ảnh ghi ở cuối tin (định dạng bản GPUI); đang chạy thì cả tin + ảnh vào hàng chờ.
                let prompt = if images.is_empty() { text } else { session::join_images(&text, &images) };
                self.show_history = false;
                // Gửi xong: ô soạn thu về cỡ ban đầu (2 dòng, tự giãn), bỏ cả cỡ đã kéo tay.
                (self.input_rows, self.input_resize) = (0, None);
                self.send(i, prompt, Some(ui.waker()));
            } else if !self.sessions[i].queued.is_empty() && !self.sessions[i].is_running() {
                let next = self.sessions[i].queued.remove(0);
                self.send(i, next, Some(ui.waker()));
            }
        }
    }

    /// Nút chọn model: logo agent + tên model, bấm mở menu có dấu chọn.
    fn model_picker(&mut self, ui: &mut Ui<'_>, c: &Chrome, kind: CliKind, models: &[(String, String)]) {
        let s = &mut self.sessions[self.active];
        let label = match &s.model {
            Some(m) => models.iter().find(|(v, _)| v == m).map_or_else(|| m.clone(), |(_, l)| l.clone()),
            None => t!("agent.model.default").to_string(),
        };
        let w = 8.0 + 14.0 + 6.0 + label.chars().count() as f32 * 6.9 + 18.0;
        let r = hot(ui, "model-picker", w, 24.0, |p, hov| {
            let (w, h) = p.size();
            if hov {
                p.rounded(Rect::new(0.0, 0.0, w, h), 6.0, c.hover);
            }
            icons::agent(p, kind, Rect::new(6.0, (h - 14.0) / 2.0, 14.0, 14.0), icons::agent_color(kind, c.fg));
            text_v(p, Font::ui(XS), 26.0, h, &label, c.fg);
            p.icon(IconName::ChevronDown, Rect::new(w - 16.0, (h - 12.0) / 2.0, 12.0, 12.0), c.muted);
        });
        ui.tooltip(&r, t!("agent.model.tooltip"));
        let mut pick: Option<Option<String>> = None;
        ui.dropdown_menu(&r).children(|ui| {
            if ui.menu_item(t!("agent.model.default")).checked(s.model.is_none()).clicked() {
                pick = Some(None);
            }
            for (v, l) in models {
                if ui.menu_item(l).checked(s.model.as_deref() == Some(v.as_str())).clicked() {
                    pick = Some(Some(v.clone()));
                }
            }
        });
        if let Some(m) = pick {
            s.model = m;
        }
    }

    fn effort_picker(&mut self, ui: &mut Ui<'_>, kind: CliKind) {
        let efforts = kind.efforts();
        if efforts.is_empty() {
            return;
        }
        let s = &mut self.sessions[self.active];
        let label = match &s.effort {
            Some(e) => t!("agent.effort.value", e = e),
            None => t!("agent.effort.default").to_string(),
        };
        let r = ui.button(label).small().ghost().tooltip(t!("agent.effort.tooltip")).response();
        let mut pick: Option<Option<String>> = None;
        ui.dropdown_menu(&r).children(|ui| {
            if ui.menu_item(t!("agent.effort.default")).checked(s.effort.is_none()).clicked() {
                pick = Some(None);
            }
            for e in efforts {
                if ui.menu_item(*e).checked(s.effort.as_deref() == Some(*e)).clicked() {
                    pick = Some(Some(e.to_string()));
                }
            }
        });
        if let Some(e) = pick {
            s.effort = e;
        }
    }
}

/// Tên hiện trên chip file: phần cuối đường dẫn (thư mục giữ `/`).
fn chip_name(rel: &str) -> String {
    let dir = rel.ends_with('/');
    let name = rel.trim_end_matches('/').rsplit('/').next().unwrap_or(rel);
    if dir { format!("{name}/") } else { name.to_string() }
}

/// Chip file: icon file / thư mục, tên, rê chuột hiện đường dẫn đầy đủ. `removable`: có nút ✕, trả về `true` khi
/// bấm ✕; không thì trả về `true` khi bấm chip.
fn file_chip(ui: &mut Ui<'_>, dir: bool, name: &str, tip: &str, removable: bool, c: &Chrome) -> bool {
    let mut hit = false;
    let pr = if removable { 2 } else { 8 };
    let (_, r) = ui.row().gap(4).pl(8).pr(pr).h(24).items_center().rounded_md().border(1, c.primary.alpha(0.35)).bg(c.primary.alpha(0.1)).children_with_response(|ui| {
        ui.icon(if dir { IconName::Folder } else { IconName::File }).size(13).text_color(c.primary);
        // Tên dài: giữ đầu và đuôi (thấy được phần mở rộng).
        let n: Vec<char> = name.chars().collect();
        let shown = if n.len() > 32 { format!("{}…{}", n[..20].iter().collect::<String>(), n[n.len() - 11..].iter().collect::<String>()) } else { name.to_string() };
        ui.text(shown).text_size(XS).text_color(c.fg);
        if removable && ui.button("").icon(IconName::Close).small().ghost().tooltip(t!("agent.images.remove")).clicked() {
            hit = true;
        }
    });
    ui.tooltip(&r, tip);
    if !removable {
        if r.hovered() {
            ui.set_cursor(cpui::CursorIcon::Pointer);
        }
        hit = r.clicked();
    }
    hit
}

/// Một dòng của khung chat: tin nhắn, nhóm bước làm việc, thẻ.
#[allow(clippy::too_many_arguments)]
pub fn row(ui: &mut Ui<'_>, s: &Session, start: usize, end: usize, running: bool, width: f32, c: &Chrome, acts: &mut Vec<Act>, thumbs: &mut crate::thumb::Thumbs) {
    let it = &s.items[start];
    if it.is_work() {
        let live = running && end == s.items.len();
        work_group(ui, s, start, end, live, c, acts);
        return;
    }
    match it {
        Item::User(text) => {
            let (text, images) = crate::session::split_images(text);
            let (quotes, text) = crate::session::split_quotes(&text);
            let (files, text) = crate::session::split_mentions(&text);
            ui.row().w_fill().justify_end().children(|ui| {
                // Có trích dẫn: bong bóng rộng hết cỡ cho thẻ trích dẫn khỏi bị bóp theo dòng chữ ngắn.
                let max = (width * 0.85).max(120.0);
                let bubble = if quotes.is_empty() { ui.column().max_w(max) } else { ui.column().w(max) };
                bubble.px(14).py(10).gap(6).rounded(12).bg(c.primary.alpha(0.12)).border(1, c.primary.alpha(0.25)).children(|ui| {
                    for (h, body) in &quotes {
                        quote_card(ui, h.as_deref(), body, c);
                    }
                    // File đã gửi kèm: chip như trên ô soạn, bấm mở file trong trình soạn.
                    if !files.is_empty() {
                        ui.flow().gap(6).children(|ui| {
                            for (k, rel) in files.iter().enumerate() {
                                let dir = rel.ends_with('/');
                                let clicked = ui.key(("sent-file", start, k), |ui| file_chip(ui, dir, &chip_name(rel), rel, false, c));
                                if clicked && !dir {
                                    acts.push(Act::Link(rel.clone()));
                                }
                            }
                        });
                    }
                    if !text.trim().is_empty() {
                        // Tin của người dùng cũng là markdown (bản GPUI), bôi đen & copy được; xuống dòng lúc gõ được
                        // giữ nguyên (markdown chuẩn nối các dòng liền nhau thành một đoạn, tin hiện viết liền).
                        let link = ui.column().text_size(SM).children(|ui| crate::markdown::show_with_breaks(ui, text.trim()));
                        acts.extend(link.map(Act::Link));
                    }
                    // Ảnh đã gửi: ô thu nhỏ 110×76 (bản GPUI), bấm thì mở ảnh trong trình soạn. File không còn /
                    // không giải mã được thì thẻ tên file (vẫn bấm mở được nếu file còn).
                    if !images.is_empty() {
                        ui.flow().gap(6).children(|ui| {
                            for (k, img) in images.iter().enumerate() {
                                let name = img.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                                let clicked = ui.key(("sent-img", start, k), |ui| match thumbs.get_sized(img, MSG_THUMB.0, MSG_THUMB.1) {
                                    Some(bmp) => {
                                        let (_, r) = ui.stack().size(MSG_THUMB.0, MSG_THUMB.1).rounded_lg().overflow_hidden().border(1, c.border).bg(c.bg).children_with_response(|ui| {
                                            ui.image(bmp).size(MSG_THUMB.0, MSG_THUMB.1).alt(&name);
                                        });
                                        if r.hovered() {
                                            ui.set_cursor(cpui::CursorIcon::Pointer);
                                        }
                                        ui.tooltip(&r, img.display());
                                        r.clicked()
                                    }
                                    None => {
                                        let (_, r) = ui.row().gap(4).px(6).py(2).items_center().rounded_md().bg(c.bg.alpha(0.6)).children_with_response(|ui| {
                                            ui.icon(IconName::Image).size(12).text_color(c.primary);
                                            ui.text(&name).text_size(XS);
                                        });
                                        r.clicked() && img.is_file()
                                    }
                                });
                                if clicked {
                                    acts.push(Act::Open(img.clone()));
                                }
                            }
                        });
                    }
                });
            });
        }
        Item::Text(text) => {
            ui.row().w_fill().gap(8).items_start().children(|ui| {
                avatar(ui, s.cli, 22.0, c);
                let (link, r) = ui.column().w_fill().pt(2).children_with_response(|ui| crate::markdown::show(ui, text));
                acts.extend(link.map(Act::Link));
                // Chuột phải lên câu trả lời: trích đoạn đang bôi đen (không chọn gì thì cả tin) vào ô soạn (bản GPUI).
                let input = ui.input();
                if input.secondary && input.pointer.is_some_and(|(x, y)| r.rect().contains(x, y)) {
                    let quote = ui.selected_text().map(str::trim).filter(|t| !t.is_empty()).unwrap_or(text.trim()).to_string();
                    acts.push(Act::Quote(quote));
                }
            });
        }
        Item::File(rel) => {
            let (name, dir) = rel.rsplit_once('/').map_or((rel.as_str(), ""), |(d, n)| (n, d));
            // Icon theo loại file như cây file của app (hook app đặt), không có thì icon file màu xanh.
            let (icon, color) = icons::file_icon(name).unwrap_or((IconName::File, c.success));
            ui.row().w_fill().pl(30).children(|ui| {
                let r = hot(ui, ("file", start), Sizing::FILL, 30.0, |p, hov| {
                    let (w, h) = p.size();
                    p.rounded(Rect::new(0.0, 0.0, w, h), 6.0, c.success.alpha(0.35));
                    p.rounded(Rect::new(1.0, 1.0, w - 2.0, h - 2.0), 5.0, c.bg);
                    p.rounded(Rect::new(1.0, 1.0, w - 2.0, h - 2.0), 5.0, c.success.alpha(if hov { 0.16 } else { 0.08 }));
                    p.icon(icon, Rect::new(8.0, (h - 16.0) / 2.0, 16.0, 16.0), color);
                    let f = Font::ui(SM);
                    text_v(p, f, 30.0, h, name, c.fg);
                    let nx = 30.0 + p.measure(f, name) + 8.0;
                    let vd = t!("agent.file.view_diff");
                    let vw = p.measure(Font::ui(XS), vd);
                    let d = fit(p, Font::ui(XS), dir, w - nx - vw - 20.0);
                    text_v(p, Font::ui(XS), nx, h, &d, c.muted);
                    text_v(p, Font::ui(XS), w - vw - 10.0, h, vd, c.success);
                });
                if r.hovered() {
                    ui.set_cursor(cpui::CursorIcon::Pointer);
                }
                if r.clicked() {
                    acts.push(Act::ViewDiff(rel.clone()));
                }
            });
        }
        Item::Warning(text) => notice(ui, c.warning, text, acts),
        Item::Error(text) => notice(ui, c.danger, text, acts),
        Item::TurnEnd { ok, text } => {
            let stopped = text.starts_with(t!("agent.status.stopped"));
            let color = if *ok { c.success } else if stopped { c.muted } else { c.danger };
            ui.row().w_fill().gap(8).items_center().children(|ui| {
                ui.column().w_fill().h(1).bg(c.border).children(|_| {});
                ui.row().px(8).py(2).gap(4).items_center().rounded_full().bg(color.alpha(0.14)).border(1, color.alpha(0.5)).children(|ui| {
                    ui.canvas(12, 12).paint(|p| icons::circle_mark(p, *ok, Rect::new(0.0, 0.0, 12.0, 12.0), color));
                    ui.text(text).text_size(XS).text_color(c.fg);
                });
                ui.column().w_fill().h(1).bg(c.border).children(|_| {});
            });
        }
        Item::Permission { tool, detail, state, .. } => {
            let (accent, done) = match state {
                PermState::Pending => (c.warning, None),
                PermState::Allowed => (c.success, Some((true, t!("agent.permission.allowed")))),
                PermState::AllowedAlways => (c.success, Some((true, t!("agent.permission.allowed_always")))),
                PermState::Denied => (c.danger, Some((false, t!("agent.permission.denied")))),
                PermState::Expired => (c.muted, Some((false, t!("agent.permission.expired")))),
            };
            ui.row().w_fill().pl(30).children(|ui| {
                ui.column().w_fill().p(10).gap(8).rounded_md().border(1, accent.alpha(0.45)).bg(accent.alpha(0.08)).children(|ui| {
                    ui.row().gap(8).items_center().children(|ui| {
                        let kind = s.cli;
                        ui.canvas(14, 14).paint(|p| icons::agent(p, kind, Rect::new(0.0, 0.0, 14.0, 14.0), icons::agent_color(kind, c.fg)));
                        ui.text(t!("agent.permission.title", cli = s.cli.label(), tool = tool)).text_size(SM);
                    });
                    if !detail.is_empty() {
                        ui.column().w_fill().px(8).py(4).rounded_md().bg(c.card).children(|ui| {
                            ui.text(detail).text_size(XS).mono().selectable();
                        });
                    }
                    match done {
                        None => {
                            ui.row().gap(6).children(|ui| {
                                if ui.button(t!("agent.permission.allow")).small().primary().clicked() {
                                    acts.push(Act::Answer(start, PermState::Allowed));
                                }
                                if ui.button(t!("agent.permission.allow_always")).small().outline().tooltip(t!("agent.permission.allow_always_tooltip")).clicked() {
                                    acts.push(Act::Answer(start, PermState::AllowedAlways));
                                }
                                if ui.button(t!("agent.permission.deny")).small().ghost().clicked() {
                                    acts.push(Act::Answer(start, PermState::Denied));
                                }
                            });
                        }
                        Some((ok, label)) => {
                            ui.row().gap(6).items_center().children(|ui| {
                                ui.canvas(12, 12).paint(|p| icons::circle_mark(p, ok, Rect::new(0.0, 0.0, 12.0, 12.0), accent));
                                ui.text(label).text_size(XS).text_color(accent);
                            });
                        }
                    }
                });
            });
        }
        Item::Thinking(_) | Item::Tool { .. } => {}
    }
}

/// Ô soạn tin: số dòng tối thiểu, tối đa (cả tự giãn lẫn kéo thanh nắm, còn bị giới hạn 60% chiều cao panel),
/// chiều cao một dòng (kéo thanh nắm đổi theo bước này).
pub const INPUT_ROWS: u32 = 2;
const INPUT_ROWS_MAX: u32 = 40;
const INPUT_LINE: f32 = 20.0;

/// Số dòng ô soạn khi tự giãn: số dòng hiện ra của `text` trong bề rộng `room` (kể cả dòng tự xuống), trong
/// khoảng [`INPUT_ROWS`]..=`max` (60% chiều cao panel; dài hơn nữa thì ô cuộn).
fn auto_rows(text: &str, room: f32, max: u32, measure: impl Fn(&str) -> f32) -> u32 {
    let room = room.max(40.0);
    let lines: u32 = text.split('\n').map(|l| wrapped_lines(l, room, &measure)).sum();
    lines.clamp(INPUT_ROWS, max.max(INPUT_ROWS))
}

/// Số dòng một dòng chữ chiếm khi xuống dòng theo từ như ô soạn (từ không vừa thì sang dòng mới, từ dài hơn cả
/// dòng thì bị cắt). Đếm theo ký tự sẽ thiếu dòng: ô không cao lên mà hiện thanh cuộn.
fn wrapped_lines(line: &str, room: f32, measure: impl Fn(&str) -> f32) -> u32 {
    let (mut lines, mut x) = (1u32, 0.0f32);
    for word in line.split_inclusive(' ') {
        let w = measure(word);
        // Dấu cách cuối từ được treo ở cuối dòng, không đẩy từ sang dòng mới.
        let fit = measure(word.trim_end_matches(' '));
        if x > 0.0 && x + fit > room {
            lines += 1;
            x = 0.0;
        }
        if fit > room {
            let extra = (fit / room).ceil() as u32 - 1;
            lines += extra;
            x = w - room * extra as f32;
        } else {
            x += w;
        }
    }
    lines
}

/// Cỡ ảnh thu nhỏ trong tin đã gửi (bản GPUI: 110×76).
const MSG_THUMB: (f32, f32) = (110.0, 76.0);

/// Thẻ trích dẫn (bản GPUI): vạch màu bên trái, dòng nguồn nhỏ "❝ …", đoạn trích chữ mờ.
fn quote_card(ui: &mut Ui<'_>, header: Option<&str>, body: &str, c: &Chrome) {
    ui.row().w_fill().rounded_md().bg(c.bg.alpha(0.6)).border(1, c.border).overflow_hidden().children(|ui| {
        ui.column().w(3).self_stretch().bg(c.primary).children(|_| {});
        ui.column().w_fill().px(8).py(6).gap(2).children(|ui| {
            if let Some(h) = header {
                ui.row().gap(4).items_center().children(|ui| {
                    ui.text("❝").text_size(XS).text_color(c.primary);
                    ui.text(h).text_size(XS).font_medium().text_color(c.primary).truncate().w_fill();
                });
            }
            ui.text(body).text_size(SM).text_color(c.muted).selectable();
        });
    });
}

/// Khối cảnh báo / lỗi: thụt 30, nền nhạt cùng màu, vòng tròn dấu X, chữ markdown (bản GPUI).
fn notice(ui: &mut Ui<'_>, color: Color, text: &str, acts: &mut Vec<Act>) {
    ui.row().w_fill().pl(30).children(|ui| {
        ui.row().w_fill().gap(8).items_start().p(10).rounded_md().bg(color.alpha(0.10)).border(1, color.alpha(0.3)).children(|ui| {
            ui.canvas(16, 16).paint(|p| icons::circle_mark(p, false, Rect::new(0.0, 0.0, 16.0, 16.0), color));
            let link = ui.column().w_fill().text_size(SM).children(|ui| crate::markdown::show(ui, text));
            acts.extend(link.map(Act::Link));
        });
    });
}

/// Nhóm bước làm việc (bản GPUI `render_agent_work_group`): một dòng tiêu đề gọn, bấm để mở các bước.
fn work_group(ui: &mut Ui<'_>, s: &Session, start: usize, end: usize, live: bool, c: &Chrome, acts: &mut Vec<Act>) {
    let steps = &s.items[start..end];
    let tools = steps.iter().filter(|i| matches!(i, Item::Tool { .. })).count();
    let failed = steps.iter().filter(|i| matches!(i, Item::Tool { state: ToolState::Failed, .. })).count();
    let open = s.expanded.contains(&start);
    let headline = if live {
        let last = steps.iter().rev().find_map(|i| match i {
            Item::Tool { name, detail, .. } => Some(format!("{name}  {detail}")),
            _ => None,
        });
        match (s.stopping, last) {
            (true, _) => t!("agent.stopping").to_string(),
            (false, Some(l)) => l,
            (false, None) => t!("agent.log.thinking").to_string(),
        }
    } else if tools == 0 {
        t!("agent.log.thoughts").to_string()
    } else {
        t!("agent.log.steps", n = tools)
    };
    ui.column().w_fill().pl(30).gap(4).children(|ui| {
        let r = hot(ui, ("work", start), Sizing::FILL, 26.0, |p, hov| {
            let (w, h) = p.size();
            if hov {
                p.rounded(Rect::new(0.0, 0.0, w, h), 6.0, c.hover);
            }
            let fg = if hov { c.fg } else { c.muted };
            let ir = Rect::new(8.0, (h - 14.0) / 2.0, 14.0, 14.0);
            if live {
                icons::spinner(p, ir, icons::spin_angle(), c.primary);
            } else {
                icons::circle_mark(p, failed == 0, ir, if failed > 0 { c.danger } else { c.muted });
            }
            let f = if live { Font::mono(XS) } else { Font::ui(XS) };
            let fail = if failed > 0 && !live { t!("agent.log.failed", n = failed) } else { String::new() };
            let fw = if fail.is_empty() { 0.0 } else { p.measure(Font::ui(XS), &fail) + 8.0 };
            let s = fit(p, f, &headline, w - 30.0 - fw - 24.0);
            text_v(p, f, 30.0, h, &s, fg);
            if !fail.is_empty() {
                text_v(p, Font::ui(XS), w - 24.0 - fw, h, &fail, c.danger);
            }
            p.icon(if open { IconName::ChevronDown } else { IconName::ChevronRight }, Rect::new(w - 20.0, (h - 14.0) / 2.0, 14.0, 14.0), fg);
        });
        if r.clicked() {
            acts.push(Act::Toggle(start));
        }
        if open {
            ui.row().w_fill().pl(8).children(|ui| {
                ui.column().w(1).h_fill().bg(c.border).children(|_| {});
                ui.column().w_fill().pl(12).py(4).gap(6).children(|ui| {
                    for (k, it) in steps.iter().enumerate() {
                        ui.key(start + k, |ui| match it {
                            Item::Thinking(text) => {
                                ui.row().w_fill().children(|ui| {
                                    ui.column().w(2).h_fill().bg(c.border).children(|_| {});
                                    ui.column().pl(8).w_fill().children(|ui| {
                                        ui.text(text.chars().take(300).collect::<String>()).text_size(XS).italic().muted();
                                    });
                                });
                            }
                            Item::Tool { kind, name, detail, state, summary, .. } => {
                                ui.row().w_fill().gap(6).items_center().children(|ui| {
                                    let st = *state;
                                    ui.canvas(12, 12).paint(|p| {
                                        let r = Rect::new(0.0, 0.0, 12.0, 12.0);
                                        match st {
                                            ToolState::Running => icons::spinner(p, r, icons::spin_angle(), c.primary),
                                            ToolState::Ok => icons::circle_mark(p, true, r, c.success),
                                            ToolState::Failed => icons::circle_mark(p, false, r, c.danger),
                                        }
                                    });
                                    ui.icon(tool_icon(*kind)).size(12).text_color(c.muted);
                                    ui.text(name).text_size(XS).font_bold();
                                    ui.text(detail).text_size(XS).mono().muted().truncate().w_fill();
                                });
                                if *state == ToolState::Failed {
                                    let msg = if summary.is_empty() { t!("agent.tool.failed").to_string() } else { summary.clone() };
                                    ui.row().pl(18).children(|ui| {
                                        ui.text(msg).text_size(XS).text_color(c.danger);
                                    });
                                }
                            }
                            _ => {}
                        });
                    }
                });
            });
        }
    });
}

/// Xử lý việc chọn trong khung chat.
pub fn apply(s: &mut Session, acts: Vec<Act>) -> Option<&'static str> {
    let mut starter = None;
    for a in acts {
        match a {
            Act::Toggle(i) => {
                if !s.expanded.remove(&i) {
                    s.expanded.insert(i);
                }
            }
            Act::Starter(t) => starter = Some(t),
            Act::Quote(_) | Act::Open(_) | Act::ViewDiff(_) | Act::Link(_) => {}
            Act::Answer(idx, decision) => {
                if let Some(Item::Permission { id, tool, input, state, .. }) = s.items.get_mut(idx) {
                    let allow = decision != PermState::Denied;
                    match s.run.as_ref().map(|r| r.respond_permission(id, allow, input)) {
                        Some(Ok(())) => {
                            *state = decision;
                            if decision == PermState::AllowedAlways {
                                s.always_allow.insert(tool.clone());
                            }
                        }
                        Some(Err(e)) => {
                            *state = PermState::Expired;
                            s.items.push(Item::Error(t!("agent.permission.send_failed", e = e)));
                        }
                        None => *state = PermState::Expired,
                    }
                }
            }
        }
    }
    starter
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn composer_grows_with_its_text() {
        let measure = |l: &str| l.chars().count() as f32 * 10.0;
        assert_eq!(auto_rows("", 200.0, 10, measure), INPUT_ROWS);
        assert_eq!(auto_rows("a\nb\nc\nd", 200.0, 10, measure), 4);
        // 45 ký tự × 10 px trong ô 200 px: 3 dòng tự xuống + 1 dòng.
        assert_eq!(auto_rows(&format!("{}\nx", "y".repeat(45)), 200.0, 10, measure), 4);
        assert_eq!(auto_rows(&"x\n".repeat(30), 200.0, 10, measure), 10);
        assert_eq!(auto_rows(&"x\n".repeat(30), 200.0, 25, measure), 25);
        // Xuống dòng theo từ: 3 từ 12 ký tự (+ dấu cách) trong ô 20 ký tự là 3 dòng, đếm theo ký tự chỉ ra 2.
        assert_eq!(wrapped_lines("aaaaaaaaaaaa bbbbbbbbbbbb cccccccccccc", 200.0, measure), 3);
        assert_eq!(wrapped_lines("aaaa bbbb", 200.0, measure), 1);
    }
}
