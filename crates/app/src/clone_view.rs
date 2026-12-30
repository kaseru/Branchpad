//! Clone repo: hộp nhập URL + nơi lưu, và dải tiến độ dưới thanh tab. Clone chạy ở luồng nền nên trong lúc chờ
//! vẫn dùng app bình thường; xong thì repo mở thành tab.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};

use branchpad_core::git::{clone_dir_name, clone_repo, looks_like_repo_url, CloneCancel, CloneProgress};
use cpui::{FileDialog, FileDialogOutcome, IconName, Ui};

use crate::style::{self, SM};
use crate::t;

const DIALOG: &str = "clone-repo";
const FOLDER_DIALOG: &str = "clone-folder";

/// Nội dung hộp clone.
#[derive(Clone, Default)]
struct Form {
    url: String,
    /// Thư mục cha.
    parent: String,
    name: String,
    /// Người dùng đã tự sửa tên: không lấy tên theo URL nữa.
    name_edited: bool,
    /// Lỗi ở ô thư mục cha / ô tên.
    parent_error: Option<String>,
    name_error: Option<String>,
}

enum Event {
    Progress(CloneProgress),
    Done(Result<(), String>),
}

enum Status {
    Running { rx: Receiver<Event>, cancel: CloneCancel, progress: Option<CloneProgress> },
    Failed(String),
}

struct Job {
    form: Form,
    dest: PathBuf,
    status: Status,
}

#[derive(Default)]
pub struct CloneView {
    /// Hộp nhập đang mở (đã gọi `open_dialog` chưa).
    form: Option<(Form, bool)>,
    jobs: Vec<Job>,
}

/// `~` / `~/x` thành đường dẫn trong thư mục nhà (git chạy không qua shell nên không tự hiểu `~`).
fn expand_home(path: &str) -> PathBuf {
    let rest = if path == "~" { Some("") } else { path.strip_prefix("~/") };
    match (rest, std::env::home_dir()) {
        (Some(rest), Some(home)) => home.join(rest),
        _ => PathBuf::from(path),
    }
}

/// Bỏ `git clone ` khi dán cả câu lệnh.
fn clean_url(text: &str) -> String {
    let text = text.trim();
    let url = text.strip_prefix("git clone ").unwrap_or(text).trim();
    if url.starts_with("~/") {
        return expand_home(url).display().to_string();
    }
    url.to_string()
}

impl Form {
    /// Thư mục đích, hoặc ghi lỗi vào ô sai.
    fn validate(&mut self, running: &[Job]) -> Option<PathBuf> {
        let parent = expand_home(self.parent.trim());
        if !parent.is_absolute() {
            self.parent_error = Some(t!("clone.error.parent").to_string());
            return None;
        }
        let name = self.name.trim();
        if name == "." || name == ".." || name.contains(['/', '\\']) {
            self.name_error = Some(t!("clone.error.name").to_string());
            return None;
        }
        let dest = parent.join(name);
        // Thư mục trống thì git clone vào được.
        let taken = std::fs::symlink_metadata(&dest).is_ok() && !std::fs::read_dir(&dest).is_ok_and(|mut d| d.next().is_none());
        let cloning = running.iter().any(|j| j.dest == dest && matches!(j.status, Status::Running { .. }));
        if taken || cloning {
            self.name_error = Some(t!("clone.error.exists", name = name));
            return None;
        }
        Some(dest)
    }

    fn ready(&self) -> bool {
        !clean_url(&self.url).is_empty() && !self.parent.trim().is_empty() && !self.name.trim().is_empty()
    }
}

impl CloneView {
    /// Mở hộp clone: `parent` là thư mục cha điền sẵn, URL lấy từ clipboard nếu giống URL repo.
    pub fn open(&mut self, ui: &Ui<'_>, parent: &Path) {
        if self.form.is_some() {
            return;
        }
        let clip = if cfg!(test) { None } else { ui.clipboard_text() };
        let url = clip.map(|c| clean_url(&c)).filter(|c| looks_like_repo_url(c)).unwrap_or_default();
        self.form = Some((Form { url, parent: parent.display().to_string(), ..Default::default() }, false));
    }

    /// Hộp nhập. Trả về thư mục cha khi bắt đầu clone (để nhớ cho lần sau).
    pub fn dialog(&mut self, ui: &mut Ui<'_>) -> Option<PathBuf> {
        let (mut form, opened) = self.form.take()?;
        if !opened {
            ui.open_dialog(DIALOG);
        }
        if let Some(FileDialogOutcome::Chosen([dir, ..])) = ui.file_dialog_outcome(FOLDER_DIALOG) {
            form.parent = dir.display().to_string();
            (form.parent_error, form.name_error) = (None, None);
        }
        if !form.name_edited {
            form.name = clone_dir_name(&clean_url(&form.url)).unwrap_or_default();
        }
        let (mut submit, mut cancel, mut choose) = (false, false, false);
        ui.dialog(DIALOG).title(t!("clone.title")).width(520.0).children(|ui| {
            ui.column().w_fill().gap(16).children(|ui| {
                ui.field(t!("clone.url")).children(|ui| {
                    let r = ui.text_input(&mut form.url).placeholder("https://github.com/owner/repo.git").w_fill().autofocus().response();
                    submit |= r.submitted();
                    if r.changed() {
                        form.name_error = None;
                    }
                });
                ui.field(t!("clone.parent")).when_some(form.parent_error.clone(), |f, e| f.error(e)).children(|ui| {
                    ui.row().w_fill().gap(8).items_center().children(|ui| {
                        let r = ui.text_input(&mut form.parent).w_fill().response();
                        submit |= r.submitted();
                        if r.changed() {
                            (form.parent_error, form.name_error) = (None, None);
                        }
                        choose = ui.button(t!("clone.choose")).icon(IconName::FolderOpen).clicked();
                    });
                });
                ui.field(t!("clone.name")).when_some(form.name_error.clone(), |f, e| f.error(e)).children(|ui| {
                    let r = ui.text_input(&mut form.name).w_fill().response();
                    submit |= r.submitted();
                    if r.changed() {
                        // Xoá trống thì lại lấy tên theo URL.
                        form.name_edited = !form.name.trim().is_empty();
                        form.name_error = None;
                    }
                });
                ui.row().w_fill().gap(8).children(|ui| {
                    ui.spacer();
                    cancel = ui.button(t!("common.cancel")).clicked();
                    submit |= ui.button(t!("clone.confirm")).primary().disabled(!form.ready()).clicked();
                });
            });
        });
        if choose {
            let mut dialog = FileDialog::open_folder().title(t!("clone.parent"));
            let dir = expand_home(form.parent.trim());
            if dir.is_dir() {
                dialog = dialog.directory(dir);
            }
            ui.show_file_dialog(FOLDER_DIALOG, dialog);
        }
        if cancel || (opened && !submit && !ui.is_dialog_open(DIALOG)) {
            ui.close_dialog(DIALOG);
            return None;
        }
        if submit && form.ready() {
            if let Some(dest) = form.validate(&self.jobs) {
                ui.close_dialog(DIALOG);
                let parent = dest.parent().map(Path::to_path_buf);
                self.start(ui, form, dest);
                return parent;
            }
            ui.request_repaint();
        }
        self.form = Some((form, true));
        None
    }

    fn start(&mut self, ui: &Ui<'_>, form: Form, dest: PathBuf) {
        let (tx, rx) = mpsc::channel();
        let cancel = CloneCancel::default();
        let (url, target, stop, waker) = (clean_url(&form.url), dest.clone(), cancel.clone(), ui.waker());
        std::thread::spawn(move || {
            let result = clone_repo(&url, &target, &stop, |p| {
                let _ = tx.send(Event::Progress(p));
                waker.wake();
            });
            let _ = tx.send(Event::Done(result.map_err(|e| e.to_string())));
            waker.wake();
        });
        self.jobs.push(Job { form, dest, status: Status::Running { rx, cancel, progress: None } });
    }

    /// Nhận tiến độ; trả về các repo vừa clone xong để mở.
    pub fn poll(&mut self) -> Vec<PathBuf> {
        let mut done = Vec::new();
        self.jobs.retain_mut(|job| {
            let Status::Running { rx, cancel, progress } = &mut job.status else { return true };
            let result = loop {
                match rx.try_recv() {
                    Ok(Event::Progress(p)) => *progress = Some(p),
                    Ok(Event::Done(r)) => break r,
                    Err(TryRecvError::Empty) => return true,
                    Err(TryRecvError::Disconnected) => break Err(String::new()),
                }
            };
            match result {
                Ok(()) => {
                    done.push(job.dest.clone());
                    false
                }
                Err(_) if cancel.is_cancelled() => false,
                Err(e) => {
                    job.status = Status::Failed(e);
                    true
                }
            }
        });
        done
    }

    /// Dải dưới thanh tab: mỗi lần clone một dòng (tiến độ + Huỷ, hoặc lỗi + Sửa / Đóng).
    pub fn strips(&mut self, ui: &mut Ui<'_>) {
        let p = style::pal(ui);
        let (mut close, mut edit) = (None, None);
        for (i, job) in self.jobs.iter().enumerate() {
            let name = job.form.name.trim();
            ui.key(("clone", &job.dest), |ui| match &job.status {
                Status::Running { cancel, progress, .. } => {
                    let stopping = cancel.is_cancelled();
                    ui.row().w_fill().px(12).py(4).gap(12).items_center().bg(p.card).children(|ui| {
                        ui.icon(IconName::Download).size(16).text_color(p.primary);
                        let label = if stopping { t!("clone.cancelling", name = name) } else { t!("clone.running", name = name) };
                        ui.text(label).text_size(SM);
                        if let Some(pr) = progress.as_ref().filter(|_| !stopping) {
                            ui.progress(f64::from(pr.percent) / 100.0).w(160);
                            ui.text(format_args!("{} {}%", pr.phase, pr.percent)).text_size(SM).muted();
                        }
                        ui.spacer();
                        if ui.button(t!("common.cancel")).small().ghost().disabled(stopping).clicked() {
                            cancel.cancel();
                        }
                    });
                    ui.separator();
                }
                Status::Failed(e) => {
                    ui.row().w_fill().px(12).py(4).gap(8).items_center().bg(p.danger.alpha(0.12)).children(|ui| {
                        ui.text(t!("clone.failed", name = name, error = e)).text_color(p.danger).text_size(SM).w_fill();
                        if ui.button(t!("clone.edit")).small().clicked() {
                            edit = Some(i);
                        }
                        if ui.button(t!("common.close")).small().ghost().clicked() {
                            close = Some(i);
                        }
                    });
                }
            });
        }
        if let Some(i) = edit {
            if self.form.is_none() {
                self.form = Some((self.jobs.remove(i).form, false));
                ui.request_repaint();
            }
        } else if let Some(i) = close {
            self.jobs.remove(i);
            ui.request_repaint();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::Workspace;
    use branchpad_core::Settings;
    use cpui::{Context, Key, Offscreen, Theme};

    #[test]
    fn cleans_pasted_command() {
        assert_eq!(clean_url("  git clone https://h/a/b.git \n"), "https://h/a/b.git");
        assert_eq!(clean_url("git@h:a/b.git"), "git@h:a/b.git");
    }

    /// Mở hộp, nhập URL, Enter: clone xong thì repo thành tab đang chọn và nhớ thư mục cha; clone lại cùng chỗ báo
    /// lỗi trong hộp; URL sai hiện dải lỗi.
    /// Ảnh để soát: `BP_CLONE_SNAP=/tmp/c cargo test -p branchpad clone_from_dialog` (ra c-form/exists/run/fail.png).
    #[test]
    fn clone_from_dialog() {
        let base = std::env::temp_dir().join(format!("bp-cloneui-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("src")).unwrap();
        let base = base.canonicalize().unwrap();
        let src = base.join("src");
        let git = |args: &[&str]| assert!(std::process::Command::new("git").arg("-C").arg(&src).args(args).status().unwrap().success());
        git(&["init", "-q"]);
        git(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "--allow-empty", "-m", "init"]);
        let url = format!("file://{}", src.display());
        let parent = base.join("out");
        let mut app = Workspace::new(Settings { clone_dir: Some(parent.clone()), ..Default::default() }, Vec::new());
        let mut target = Offscreen::new(1200.0, 760.0, 1.0).unwrap();
        let new_ctx = || {
            let mut ctx = Context::new(Theme::dark());
            ctx.set_keymap(crate::keymap());
            ctx
        };
        let mut ctx = new_ctx();
        let mut frames = |ctx: &mut Context, app: &mut Workspace, n: usize| {
            for _ in 0..n {
                ctx.frame(&mut target, app);
            }
        };
        let snap = |app: &mut Workspace, name: &str| {
            let Ok(out) = std::env::var("BP_CLONE_SNAP") else { return };
            // Khung vẽ mới chưa biết hộp đang mở: mở lại.
            if let Some((_, opened)) = &mut app.clone_view.form {
                *opened = false;
            }
            branchpad_chat::snapshot::render_with(app, 1200.0, 760.0, Theme::dark(), Path::new(&format!("{out}-{name}.png")), |_| false).unwrap();
        };
        let submit = |ctx: &mut Context, app: &mut Workspace, frames: &mut dyn FnMut(&mut Context, &mut Workspace, usize), url: &str| {
            ctx.input.shortcuts.push(cpui::Shortcut::parse("mod-shift-o").unwrap());
            frames(ctx, app, 3);
            ctx.input.text = url.into();
            frames(ctx, app, 1);
            ctx.input.text.clear();
            frames(ctx, app, 2);
            ctx.input.push_key(Key::Enter);
            frames(ctx, app, 2);
        };
        let wait = |ctx: &mut Context, app: &mut Workspace, frames: &mut dyn FnMut(&mut Context, &mut Workspace, usize)| {
            let start = std::time::Instant::now();
            while app.clone_view.jobs.iter().any(|j| matches!(j.status, Status::Running { .. })) && start.elapsed().as_secs() < 20 {
                std::thread::sleep(std::time::Duration::from_millis(10));
                frames(ctx, app, 1);
            }
            frames(ctx, app, 2);
        };
        submit(&mut ctx, &mut app, &mut frames, &url);
        assert!(app.clone_view.form.is_none(), "dialog closed");
        wait(&mut ctx, &mut app, &mut frames);
        assert_eq!(app.tabs.iter().map(|t| t.workdir()).collect::<Vec<_>>(), [parent.join("src").as_path()]);
        assert!(app.tabs[0].repo.is_git() && app.clone_view.jobs.is_empty());
        // Cùng URL lần nữa: thư mục đã có, lỗi ở ô tên, không clone.
        submit(&mut ctx, &mut app, &mut frames, &url);
        assert!(app.clone_view.form.as_ref().is_some_and(|(f, _)| f.name == "src" && f.name_error.is_some()));
        assert!(app.clone_view.jobs.is_empty());
        snap(&mut app, "exists");
        app.clone_view.form = Some((Form { url: "https://github.com/owner/project.git".into(), parent: "/home/me/code".into(), ..Default::default() }, false));
        snap(&mut app, "form");
        app.clone_view.form = None;
        ctx = new_ctx();
        // Repo không có: dải lỗi kèm lý do của git.
        submit(&mut ctx, &mut app, &mut frames, &format!("{url}-missing"));
        wait(&mut ctx, &mut app, &mut frames);
        assert!(matches!(&app.clone_view.jobs[0].status, Status::Failed(e) if e.contains("src-missing")));
        assert_eq!(app.tabs.len(), 1);
        snap(&mut app, "fail");
        let (_tx, rx) = mpsc::channel();
        app.clone_view.jobs[0].status = Status::Running { rx, cancel: CloneCancel::default(), progress: Some(CloneProgress { phase: "Receiving objects".into(), percent: 45 }) };
        snap(&mut app, "run");
        let _ = std::fs::remove_dir_all(&base);
    }
}
