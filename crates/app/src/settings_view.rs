//! Màn Cài đặt (⌘, hoặc nút bánh răng trên thanh tab), như bản GPUI: cột trái chọn mục, bên phải nội dung.
//!
//! - Giao diện: 7 theme, cỡ chữ giao diện, mật độ dòng.
//! - Trình soạn: cỡ chữ code, font chữ đều, tự lưu, giới hạn 60 khung hình / giây.
//! - Trợ lý AI: CLI mặc định, đường dẫn / model từng CLI, token Claude trong Keychain, cho chạy lệnh shell.
//!
//! Đổi gì áp ngay (theme, cỡ chữ, AI) và được lưu vào `settings-cpui.json` cùng trạng thái app.

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use branchpad_agent::CliKind;
use branchpad_core::Settings;
use cpui::{Color, IconName, Rect, Sizing, Ui};

use crate::i18n::tr;
use crate::style::{self, Pal, SM, XS};
use crate::t;

pub const DIALOG: &str = "settings";

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum Tab {
    #[default]
    Appearance,
    Editor,
    Agent,
}

/// Cái gì vừa đổi (workspace áp xuống app / các tab repo).
#[derive(Default)]
pub struct Changes {
    pub theme: bool,
    pub editor_font: bool,
    pub frame_rate: bool,
    pub auto_save: bool,
    pub agent: bool,
    pub density: bool,
}

/// CLI dò được: (loại, đường dẫn, phiên bản).
type Found = Vec<(CliKind, Option<PathBuf>, Option<String>)>;

/// Việc Keychain chạy nền: kết quả là token có trong Keychain hay không.
type TokenJob = Receiver<Result<bool, String>>;

#[derive(Default)]
pub struct SettingsView {
    pub tab: Tab,
    /// Mở ở lần vẽ tới (⌘, / nút bánh răng).
    pub want_open: bool,
    found: Option<Found>,
    checking: Option<Receiver<Found>>,
    /// Ô đường dẫn / model của Claude, Codex, Antigravity (giữ chữ đang gõ).
    paths: [String; 3],
    models: [String; 3],
    /// Lần gõ cuối vào ô AI: chờ ngừng gõ 400 ms rồi mới áp (khỏi dò lại CLI mỗi phím).
    typed_at: Option<Instant>,
    token_input: String,
    /// `None` = chưa đọc Keychain xong.
    token_saved: Option<bool>,
    token_job: Option<TokenJob>,
    token_error: Option<String>,
}

impl SettingsView {
    /// Mở màn Cài đặt: chép cài đặt AI vào ô nhập, đọc trạng thái token, dò CLI.
    fn open(&mut self, ui: &mut Ui<'_>, s: &Settings) {
        let text = |v: &Option<String>| v.clone().unwrap_or_default();
        let path = |v: &Option<PathBuf>| v.as_ref().map(|p| p.display().to_string()).unwrap_or_default();
        self.paths = [path(&s.claude_path), path(&s.codex_path), path(&s.agy_path)];
        self.models = [text(&s.claude_model), text(&s.codex_model), text(&s.agy_model)];
        self.typed_at = None;
        self.token_error = None;
        if self.token_job.is_none() && self.token_saved.is_none() {
            self.token_job = Some(spawn(ui, || branchpad_agent::load_claude_token().map(|t| t.is_some()).map_err(|e| e.to_string())));
        }
        self.check_clis(ui, s);
        ui.open_dialog(DIALOG);
    }

    fn check_clis(&mut self, ui: &mut Ui<'_>, s: &Settings) {
        if self.checking.is_some() {
            return;
        }
        let overrides = [s.claude_path.clone(), s.codex_path.clone(), s.agy_path.clone()];
        self.checking = Some(spawn(ui, move || {
            CliKind::ALL
                .into_iter()
                .zip(overrides)
                .map(|(kind, o)| {
                    let path = branchpad_agent::find_cli(kind, o.as_deref());
                    let version = path.as_deref().and_then(branchpad_agent::cli_version);
                    (kind, path, version)
                })
                .collect()
        }));
    }

    /// Nhận kết quả việc chạy nền. Trả về `true` khi token Claude vừa lưu / xoá xong (cần áp xuống khung chat).
    fn poll(&mut self) -> bool {
        if let Some(found) = self.checking.as_ref().and_then(|r| r.try_recv().ok()) {
            self.found = Some(found);
            self.checking = None;
        }
        let Some(result) = self.token_job.as_ref().and_then(|r| r.try_recv().ok()) else { return false };
        self.token_job = None;
        let changed = self.token_saved.is_some();
        match result {
            Ok(saved) => self.token_saved = Some(saved),
            Err(e) => {
                self.token_saved.get_or_insert(false);
                self.token_error = Some(e);
            }
        }
        changed
    }

    pub fn show(&mut self, ui: &mut Ui<'_>, s: &mut Settings) -> Changes {
        let mut ch = Changes::default();
        ch.agent |= self.poll();
        if std::mem::take(&mut self.want_open) {
            self.open(ui, s);
        }
        if !ui.is_dialog_open(DIALOG) {
            return ch;
        }
        if self.typed_at.is_some_and(|t| t.elapsed() >= Duration::from_millis(400)) {
            self.typed_at = None;
            ch.agent = true;
        } else if self.typed_at.is_some() {
            ui.request_repaint_after(Duration::from_millis(100));
        }
        let p = style::pal(ui);
        let mut close = false;
        ui.dialog(DIALOG).width(860.0).children(|ui| {
            ui.row().w_fill().h(580).children(|ui| {
                self.nav(ui, &p, s, &mut ch);
                ui.column().fill().children(|ui| {
                    let (title, desc) = match self.tab {
                        Tab::Appearance => (t!("settings.tab.appearance"), t!("settings.appearance.desc")),
                        Tab::Editor => (t!("settings.tab.editor"), t!("settings.editor.desc")),
                        Tab::Agent => (t!("settings.tab.agent"), t!("settings.agent.desc")),
                    };
                    ui.row().w_fill().px(24).pb(12).gap(12).items_center().children(|ui| {
                        ui.column().w_fill().gap(2).children(|ui| {
                            ui.text(title).font_bold().text_size(16);
                            ui.text(desc).muted().text_size(XS);
                        });
                        close = ui.button(t!("settings.close")).small().primary().clicked();
                    });
                    ui.separator();
                    ui.scroll().fill().children(|ui| {
                        ui.column().w_fill().px(24).py(16).gap(20).children(|ui| match self.tab {
                            Tab::Appearance => appearance(ui, &p, s, &mut ch),
                            Tab::Editor => editor(ui, s, &mut ch),
                            Tab::Agent => self.agent(ui, &p, s, &mut ch),
                        });
                    });
                });
            });
        });
        if close {
            ui.close_dialog(DIALOG);
        }
        ch
    }

    /// Cột trái: tiêu đề, ba mục, nút "Reset to Defaults" ở đáy.
    fn nav(&mut self, ui: &mut Ui<'_>, p: &Pal, s: &mut Settings, ch: &mut Changes) {
        let mut pick = None;
        let mut reset = false;
        ui.column().w(200).h(Sizing::FILL).pr(12).gap(4).children(|ui| {
            ui.row().px(8).pb(10).gap(8).items_start().children(|ui| {
                ui.row().size(24, 24).rounded_md().bg(p.primary.alpha(0.15)).items_center().justify_center().children(|ui| {
                    ui.icon(IconName::Settings).size(14).text_color(p.primary);
                });
                ui.column().w_fill().gap(2).children(|ui| {
                    ui.text(t!("settings.title")).font_bold();
                    ui.text(t!("settings.subtitle")).text_size(XS).muted();
                });
            });
            for (tab, icon, label) in [
                (Tab::Appearance, IconName::Palette, t!("settings.tab.appearance")),
                (Tab::Editor, IconName::FileCode, t!("settings.tab.editor")),
                (Tab::Agent, IconName::Sparkle, t!("settings.tab.agent")),
            ] {
                let on = self.tab == tab;
                let (fg, ic) = if on { (p.primary, p.primary) } else { (p.fg, p.muted) };
                let (_, r) = ui
                    .row()
                    .w_fill()
                    .px(10)
                    .py(7)
                    .gap(10)
                    .items_center()
                    .rounded_lg()
                    .bg(if on { p.primary.alpha(0.12) } else { p.primary.alpha(0.0) })
                    .hover(|st| if on { st } else { st.bg(p.hover) })
                    .children_with_response(|ui| {
                        ui.icon(icon).size(16).text_color(ic);
                        let txt = ui.text(label).text_size(SM).text_color(fg);
                        if on {
                            txt.font_semibold();
                        }
                    });
                if r.clicked() {
                    pick = Some(tab);
                }
            }
            ui.spacer();
            reset = ui.button(t!("settings.reset_default")).small().ghost().w_fill().clicked();
        });
        ui.container(cpui::Style::default().w(1).h(Sizing::FILL)).bg(p.border).children(|_| {});
        if let Some(tab) = pick {
            if tab == Tab::Agent && self.found.is_none() {
                self.check_clis(ui, s);
            }
            self.tab = tab;
        }
        if reset {
            let keep = std::mem::take(s);
            *s = Settings { repos: keep.repos, active: keep.active, active_repo: keep.active_repo, repo_state: keep.repo_state, agent_panel_width: keep.agent_panel_width, ..Settings::default() };
            self.paths = Default::default();
            self.models = Default::default();
            *ch = Changes { theme: true, editor_font: true, frame_rate: true, auto_save: true, agent: true, density: true };
        }
    }

    // ---- Trợ lý AI ----

    fn agent(&mut self, ui: &mut Ui<'_>, p: &Pal, s: &mut Settings, ch: &mut Changes) {
        ui.column().w_fill().gap(12).children(|ui| {
            heading(ui, t!("settings.section.agent_default"));
            setting_row(ui, t!("settings.agent.default_cli"), t!("settings.agent.default_cli_desc"), |ui| {
                let mut cli = CliKind::from_id(&s.agent_cli);
                if ui
                    .segmented(&mut cli)
                    .small()
                    .children(|g| {
                        g.item(None, t!("settings.agent.auto"));
                        g.item(Some(CliKind::Claude), "Claude");
                        g.item(Some(CliKind::Codex), "Codex");
                        g.item(Some(CliKind::Agy), "Antigravity");
                    })
                {
                    s.agent_cli = cli.map(|k| k.id().to_string()).unwrap_or_default();
                    ch.agent = true;
                }
            });
            let checking = self.checking.is_some();
            let mut recheck = false;
            ui.row().w_fill().gap(12).items_center().children(|ui| {
                ui.text(t!("settings.agent.recheck_desc")).muted().text_size(XS).w_fill();
                recheck = ui.button(t!("settings.agent.recheck")).icon(IconName::Refresh).small().ghost().loading(checking).clicked();
            });
            if recheck {
                self.check_clis(ui, s);
            }
        });
        divider(ui, p);
        ui.column().w_fill().gap(12).children(|ui| {
            heading(ui, t!("settings.section.agent_clis"));
            for (i, kind) in CliKind::ALL.into_iter().enumerate() {
                self.cli_card(ui, p, i, kind, s);
            }
        });
        divider(ui, p);
        ui.column().w_fill().gap(12).children(|ui| {
            heading(ui, t!("settings.section.agent_permissions"));
            setting_row(ui, t!("settings.agent.shell"), t!("settings.agent.shell_desc"), |ui| {
                if ui.switch(&mut s.agent_allow_shell, "").changed() {
                    ch.agent = true;
                }
            });
        });
    }

    fn cli_card(&mut self, ui: &mut Ui<'_>, p: &Pal, i: usize, kind: CliKind, s: &mut Settings) {
        let info = self.found.as_ref().and_then(|f| f.iter().find(|(k, ..)| *k == kind));
        let (status, found) = match info {
            None if self.checking.is_some() => (t!("settings.agent.checking").to_string(), false),
            Some((_, Some(_), version)) => (t!("settings.agent.found", version = version.as_deref().unwrap_or("?")), true),
            _ => (t!("settings.agent.not_found").to_string(), false),
        };
        let color = branchpad_chat::icons::agent_color(kind, p.fg);
        let mut typed = false;
        ui.column().w_fill().p(16).gap(12).rounded_lg().bg(p.card.alpha(0.5)).border(1, p.border).children(|ui| {
            ui.row().w_fill().gap(8).items_center().children(|ui| {
                ui.canvas(24, 24).paint(|pt| {
                    pt.rounded(Rect::new(0.0, 0.0, 24.0, 24.0), 6.0, color.alpha(0.15));
                    branchpad_chat::icons::agent(pt, kind, Rect::new(4.0, 4.0, 16.0, 16.0), color);
                });
                ui.text(kind.label()).font_semibold().w_fill();
                let c = if found { p.success } else { p.muted };
                ui.row().px(10).py(2).rounded_full().bg(c.alpha(0.12)).children(|ui| {
                    ui.text(status).text_size(XS).text_color(c);
                });
            });
            ui.row().w_fill().gap(12).children(|ui| {
                ui.column().w_fill().gap(4).children(|ui| {
                    ui.text(t!("settings.agent.binary_path")).text_size(XS).muted();
                    typed |= ui.text_input(&mut self.paths[i]).placeholder(t!("settings.agent.path_placeholder")).small().w_fill().changed();
                });
                ui.column().w(240).gap(4).children(|ui| {
                    ui.text(t!("settings.agent.model")).text_size(XS).muted();
                    typed |= ui.text_input(&mut self.models[i]).placeholder(t!("settings.agent.model_placeholder")).small().w_fill().changed();
                });
            });
            // Token chỉ lưu được vào Keychain của macOS; nơi khác CLI dùng đăng nhập sẵn của nó.
            if kind == CliKind::Claude && cfg!(target_os = "macos") {
                self.token(ui, p);
            }
        });
        if typed {
            let path = Some(self.paths[i].trim()).filter(|v| !v.is_empty()).map(PathBuf::from);
            let model = Some(self.models[i].trim().to_string()).filter(|v| !v.is_empty());
            match kind {
                CliKind::Claude => (s.claude_path, s.claude_model) = (path, model),
                CliKind::Codex => (s.codex_path, s.codex_model) = (path, model),
                CliKind::Agy => (s.agy_path, s.agy_model) = (path, model),
            }
            self.typed_at = Some(Instant::now());
            ui.request_repaint_after(Duration::from_millis(450));
        }
    }

    /// Token Claude (`CLAUDE_CODE_OAUTH_TOKEN`) trong Keychain: dán rồi Lưu, hoặc Xoá.
    fn token(&mut self, ui: &mut Ui<'_>, p: &Pal) {
        let busy = self.token_job.is_some();
        let (status, color) = match self.token_saved {
            None => (t!("settings.agent.checking"), p.muted),
            Some(true) => (t!("settings.agent.token_saved"), p.success),
            Some(false) => (t!("settings.agent.token_none"), p.muted),
        };
        let (mut save, mut delete) = (false, false);
        ui.separator();
        ui.column().w_fill().gap(6).children(|ui| {
            ui.row().w_fill().gap(6).items_center().children(|ui| {
                ui.icon(IconName::Key).size(12).text_color(p.primary);
                ui.text("CLAUDE_CODE_OAUTH_TOKEN").text_size(XS).font_medium().w_fill();
                ui.text(status).text_size(XS).text_color(color);
            });
            ui.row().w_fill().gap(8).items_center().children(|ui| {
                let submitted = ui.text_input(&mut self.token_input).placeholder(t!("settings.agent.token_placeholder")).password().small().w_fill().submitted();
                save = ui.button(t!("settings.agent.token_save")).small().primary().loading(busy).clicked() || submitted;
                if self.token_saved == Some(true) {
                    delete = ui.button(t!("settings.agent.token_delete")).small().ghost().clicked();
                }
            });
            ui.text(t!("settings.agent.token_hint")).text_size(XS).muted();
            if let Some(e) = &self.token_error {
                ui.text(e).text_size(XS).text_color(p.danger);
            }
        });
        if busy {
            return;
        }
        let token = self.token_input.trim().to_string();
        if save && !token.is_empty() {
            self.token_input.clear();
            self.token_error = None;
            self.token_job = Some(spawn(ui, move || branchpad_agent::save_claude_token(&token).map(|()| true).map_err(|e| e.to_string())));
        } else if delete {
            self.token_error = None;
            self.token_job = Some(spawn(ui, || branchpad_agent::delete_claude_token().map(|()| false).map_err(|e| e.to_string())));
        }
    }
}

/// Chạy `f` ở luồng nền, đánh thức cửa sổ khi xong.
fn spawn<T: Send + 'static>(ui: &mut Ui<'_>, f: impl FnOnce() -> T + Send + 'static) -> Receiver<T> {
    let (tx, rx) = mpsc::channel();
    let waker = ui.waker();
    std::thread::spawn(move || {
        let _ = tx.send(f());
        waker.wake();
    });
    rx
}

// ---- Giao diện ----

fn appearance(ui: &mut Ui<'_>, p: &Pal, s: &mut Settings, ch: &mut Changes) {
    ui.column().w_fill().gap(12).children(|ui| {
        heading(ui, t!("settings.section.appearance"));
        // Bề rộng nội dung: hộp 860 − lề hộp 2×20 − cột trái 213 − lề 2×24; ba thẻ cách nhau 12.
        let card_w = ((860.0 - 40.0 - 213.0 - 48.0 - 24.0) / 3.0_f32).floor();
        for chunk in style::THEMES.chunks(3) {
            ui.row().w_fill().gap(12).children(|ui| {
                for &(id, key, desc) in chunk {
                    if theme_card(ui, p, (id, key, desc), s.theme == id, card_w) {
                        s.theme = id.to_string();
                        ch.theme = true;
                    }
                }
            });
        }
    });
    divider(ui, p);
    ui.column().w_fill().gap(12).children(|ui| {
        heading(ui, t!("settings.section.typography"));
        setting_row(ui, t!("settings.ui_font_size"), t!("settings.ui_font_desc"), |ui| {
            if stepper(ui, &mut s.ui_font_size, 12.0, 20.0) {
                ch.theme = true;
            }
        });
        ui.row().w_fill().px(14).py(10).rounded_lg().bg(p.card.alpha(0.6)).border(1, p.border).children(|ui| {
            ui.text(t!("settings.preview_text")).text_size(s.ui_font_size - 1.0);
        });
        // Mật độ dòng (bản GPUI `settings_view.rs:~680`): chiều cao dòng của cây nhánh, danh sách thay đổi, kết quả tìm.
        setting_row(ui, t!("settings.section.density"), t!("settings.density_desc"), |ui| {
            let mut h = s.row_height.round() as u32;
            if ui
                .segmented(&mut h)
                .small()
                .children(|g| {
                    g.item(22, t!("settings.row_height.compact"));
                    g.item(26, t!("settings.row_height.standard"));
                    g.item(30, t!("settings.row_height.relaxed"));
                })
            {
                s.row_height = h as f32;
                ch.density = true;
            }
        });
    });
}

/// Thẻ theme: hình IDE thu nhỏ bằng màu của theme, tên, mô tả và dấu ✓ khi đang chọn. Trả về `true` khi bấm.
fn theme_card(ui: &mut Ui<'_>, p: &Pal, (id, key, desc): (&str, &'static str, &'static str), on: bool, w: f32) -> bool {
    let (light, dark) = style::palettes(id);
    let system = id == "system";
    let border = if on { p.primary } else { p.border };
    let (_, r) = ui
        .column()
        .w(w)
        .p(2)
        .rounded_lg()
        .border(2, border)
        .children_with_response(|ui| {
            ui.canvas(w - 8.0, 56).paint(|pt| {
                let (w, h) = pt.size();
                if system {
                    // Theo macOS: nửa sáng nửa tối.
                    mockup(pt, &light, Rect::new(0.0, 0.0, w / 2.0, h));
                    mockup(pt, &dark, Rect::new(w / 2.0, 0.0, w / 2.0, h));
                } else {
                    mockup(pt, &dark, Rect::new(0.0, 0.0, w, h));
                }
            });
            ui.column().w_fill().px(10).py(6).gap(2).bg(if on { p.primary.alpha(0.1) } else { p.card.alpha(0.4) }).children(|ui| {
                ui.row().w_fill().gap(6).items_center().children(|ui| {
                    let name = ui.text(tr(key)).text_size(XS).truncate().w_fill().text_color(if on { p.primary } else { p.fg });
                    if on {
                        name.font_semibold();
                        ui.row().size(14, 14).rounded_full().bg(p.primary).items_center().justify_center().children(|ui| {
                            ui.icon(IconName::Check).size(10).text_color(p.on_primary);
                        });
                    }
                });
                // Mô tả ngắn của theme (`settings.theme.*_desc`).
                ui.text(tr(desc)).text_size(11).muted().truncate().w_fill();
            });
        });
    r.clicked()
}

/// IDE thu nhỏ: thanh tab có 3 chấm cửa sổ, cột trái, vài dòng chữ.
fn mockup(pt: &mut cpui::Painter<'_>, c: &Pal, r: Rect) {
    pt.rect(r, c.bg);
    pt.rect(Rect::new(r.x, r.y, r.w, 14.0), c.tab_bar);
    for (i, hex) in [0xf87171, 0xfbbf24, 0x4ade80].into_iter().enumerate() {
        pt.rounded(Rect::new(r.x + 6.0 + i as f32 * 6.0, r.y + 5.0, 4.0, 4.0), 2.0, Color::hex(hex));
    }
    let side = (r.w * 0.22).min(28.0);
    pt.rect(Rect::new(r.x, r.y + 14.0, side, r.h - 14.0), c.tab_active);
    pt.rect(Rect::new(r.x + side, r.y + 14.0, 1.0, r.h - 14.0), c.border);
    let x = r.x + side + 6.0;
    let room = (r.w - side - 12.0).max(0.0);
    for (i, (frac, color)) in [(0.45, c.primary), (0.75, c.fg.alpha(0.35)), (0.35, c.fg.alpha(0.2))].into_iter().enumerate() {
        pt.rounded(Rect::new(x, r.y + 20.0 + i as f32 * 7.0, room * frac, 3.0), 1.5, color);
    }
}

// ---- Trình soạn ----

fn editor(ui: &mut Ui<'_>, s: &mut Settings, ch: &mut Changes) {
    ui.column().w_fill().gap(12).children(|ui| {
        heading(ui, t!("settings.section.editor_font"));
        setting_row(ui, t!("settings.editor_font_size"), t!("settings.editor_font_desc"), |ui| {
            if stepper(ui, &mut s.editor_font_size, 11.0, 22.0) {
                ch.editor_font = true;
            }
        });
        // Font chữ đều (bản GPUI `settings_view.rs:585`).
        setting_row(ui, t!("settings.section.mono_font"), t!("settings.mono_font_desc"), |ui| {
            let mut k = style::MONO_FONTS.iter().position(|(v, _)| *v == s.mono_font).unwrap_or(0);
            let cur = k;
            let changed = ui.segmented(&mut k).small().children(|g| {
                // SF Mono chỉ có trên macOS (vẫn hiện nếu đang chọn).
                for (i, (v, label)) in style::MONO_FONTS.iter().enumerate() {
                    if *v == "SF Mono" && !cfg!(target_os = "macos") && i != cur {
                        continue;
                    }
                    g.item(i, *label);
                }
            });
            if changed {
                s.mono_font = style::MONO_FONTS[k].0.to_string();
                ch.editor_font = true;
            }
        });
        let p = style::pal(ui);
        let kind = style::mono(s.editor_font_size).kind;
        ui.column().w_fill().p(12).rounded_lg().bg(p.card.alpha(0.6)).border(1, p.border).children(|ui| {
            for line in ["fn main() {", "    let client = \"Branchpad\"; // Git & editor", "    println!(\"Running with {client}\");", "}"] {
                ui.text(line).font(kind).text_size(s.editor_font_size);
            }
        });
    });
    let p = style::pal(ui);
    divider(ui, &p);
    ui.column().w_fill().gap(12).children(|ui| {
        heading(ui, t!("settings.section.editor_behavior"));
        setting_row(ui, t!("settings.section.auto_save"), t!("settings.auto_save_desc"), |ui| {
            if ui.switch(&mut s.auto_save, "").changed() {
                ch.auto_save = true;
            }
        });
        setting_row(ui, t!("settings.limit_frame_rate"), t!("settings.limit_frame_rate_desc"), |ui| {
            if ui.switch(&mut s.limit_frame_rate, "").changed() {
                ch.frame_rate = true;
            }
        });
    });
}

// ---- Thành phần dùng chung ----

fn heading(ui: &mut Ui<'_>, text: &str) {
    ui.text(text).text_size(XS).font_bold().muted();
}

fn divider(ui: &mut Ui<'_>, p: &Pal) {
    ui.container(cpui::Style::default().w(Sizing::FILL).h(1)).bg(p.border.alpha(0.6)).children(|_| {});
}

/// Một dòng cài đặt: tên + mô tả bên trái, nút điều khiển bên phải.
fn setting_row(ui: &mut Ui<'_>, title: &str, desc: &str, control: impl FnOnce(&mut Ui<'_>)) {
    ui.row().w_fill().gap(16).items_center().children(|ui| {
        ui.column().w_fill().gap(2).children(|ui| {
            ui.text(title).text_size(SM).font_medium();
            ui.text(desc).text_size(XS).muted();
        });
        control(ui);
    });
}

/// [ − ]  14 px  [ + ]: tăng / giảm 1 trong khoảng `min..=max`. Trả về `true` khi đổi.
fn stepper(ui: &mut Ui<'_>, value: &mut f32, min: f32, max: f32) -> bool {
    let mut next = *value;
    ui.row().gap(4).items_center().children(|ui| {
        if ui.button("").icon(IconName::Minus).small().outline().disabled(*value <= min).clicked() {
            next = (*value - 1.0).max(min);
        }
        ui.row().w(56).justify_center().children(|ui| {
            ui.text(format_args!("{} px", value.round())).text_size(SM).font_medium();
        });
        if ui.button("").icon(IconName::Plus).small().outline().disabled(*value >= max).clicked() {
            next = (*value + 1.0).min(max);
        }
    });
    let changed = next != *value;
    *value = next;
    changed
}
