//! Cột giữa, phần dưới (bản GPUI `repo_view/detail.rs`): thông tin commit + file + diff, diff file đang làm (stage /
//! bỏ theo đoạn), stash, lịch sử một file, blame.

use branchpad_core::git::{BlameLine, ChangedFile, Commit, CommitDetail, FileDiff, LineKind, LogQuery, Repo, WorkingSide};
use cpui::{Font, IconName, Rect, Sizing, Ui};

use crate::repo::{Confirm, RepoTab};
use crate::sidebar::split_path;
use crate::style::{self, file_icon, status_color, Pal, ROW_H, SM, XS};
use crate::widgets::{fit, font, font_xs, icon_v, mono_xs, row, row_colors, text_v};
use crate::t;

/// Một dòng của khung diff (mọi dòng cao bằng nhau, chỉ dựng dòng đang thấy).
pub enum Row {
    File(String),
    Hunk { file: usize, hunk: usize, header: String },
    Line { kind: LineKind, old: Option<u32>, new: Option<u32>, text: String },
    Note(String),
}

fn flatten(diffs: &[FileDiff]) -> Vec<Row> {
    let mut rows = Vec::new();
    for (f, d) in diffs.iter().enumerate() {
        if diffs.len() > 1 {
            rows.push(Row::File(d.path().to_string()));
        }
        if d.binary {
            rows.push(Row::Note(t!("detail.binary").into()));
        }
        for (h, hunk) in d.hunks.iter().enumerate() {
            rows.push(Row::Hunk { file: f, hunk: h, header: hunk.header.clone() });
            for l in &hunk.lines {
                rows.push(Row::Line { kind: l.kind, old: l.old_no, new: l.new_no, text: l.text.replace('\t', "    ") });
            }
        }
    }
    if rows.is_empty() {
        rows.push(Row::Note(t!("detail.empty.no_changes").into()));
    }
    rows
}

pub enum Detail {
    None,
    Working { path: String, side: WorkingSide, diffs: Vec<FileDiff>, rows: Vec<Row> },
    Commit { info: CommitDetail, files: Vec<ChangedFile>, selected: Option<String>, diffs: Vec<FileDiff>, rows: Vec<Row> },
    Stash { name: String, files: Vec<ChangedFile>, selected: Option<String>, rows: Vec<Row> },
    FileHistory { path: String, commits: Vec<Commit> },
    Blame { path: String, lines: Vec<BlameLine> },
    Error(String),
}

impl Detail {
    pub fn working(repo: &Repo, path: String, side: WorkingSide) -> Self {
        match repo.working_diff(&path, side) {
            Ok(diffs) => {
                let rows = flatten(&diffs);
                Detail::Working { path, side, diffs, rows }
            }
            Err(e) => Detail::Error(e.to_string()),
        }
    }

    pub fn commit(repo: &Repo, id: &str) -> Self {
        let info = match repo.commit_detail(id) {
            Ok(i) => i,
            Err(e) => return Detail::Error(e.to_string()),
        };
        let files = repo.commit_files(id, info.parents.first().map(String::as_str)).unwrap_or_default();
        let first = files.first().map(|f| f.path.clone());
        let mut d = Detail::Commit { info, files, selected: None, diffs: Vec::new(), rows: Vec::new() };
        if let Some(p) = first {
            d.select_file(repo, p);
        }
        d
    }

    pub fn stash(repo: &Repo, name: String) -> Self {
        let files = repo.stash_files(&name).unwrap_or_default();
        let first = files.first().map(|f| f.path.clone());
        let mut d = Detail::Stash { name, files, selected: None, rows: Vec::new() };
        if let Some(p) = first {
            d.select_file(repo, p);
        }
        d
    }

    pub fn file_history(repo: &Repo, path: String) -> Self {
        let q = LogQuery { skip: 0, limit: 500, path: Some(path.clone()), ..Default::default() };
        match repo.log(&q) {
            Ok(commits) => Detail::FileHistory { path, commits },
            Err(e) => Detail::Error(e.to_string()),
        }
    }

    pub fn blame(repo: &Repo, path: String) -> Self {
        match repo.blame(&path, None) {
            Ok(lines) => Detail::Blame { path, lines },
            Err(e) => Detail::Error(e.to_string()),
        }
    }

    fn select_file(&mut self, repo: &Repo, path: String) {
        match self {
            Detail::Commit { info, selected, diffs, rows, .. } => {
                *diffs = repo.commit_diff(&info.id, info.parents.first().map(String::as_str), &path).unwrap_or_default();
                *rows = flatten(diffs);
                *selected = Some(path);
            }
            Detail::Stash { name, selected, rows, .. } => {
                *rows = flatten(&repo.stash_diff(name, &path).unwrap_or_default());
                *selected = Some(path);
            }
            _ => {}
        }
    }

    pub fn working_key(&self) -> Option<(String, WorkingSide)> {
        match self {
            Detail::Working { path, side, .. } => Some((path.clone(), *side)),
            _ => None,
        }
    }

    pub fn refresh_working(&mut self, repo: &Repo) {
        if let Some((path, side)) = self.working_key() {
            *self = Detail::working(repo, path, side);
        }
    }
}

/// Việc chọn trong khung chi tiết.
enum Act {
    SelectFile(String),
    Hunk(usize, usize, bool),
    OpenFile(String),
    Stage(String),
    Unstage(String),
    Discard(String, bool),
    History(String),
    Blame(String),
    Stash(&'static str, String),
    Commit(String),
}

impl RepoTab {
    pub fn detail_view(&mut self, ui: &mut Ui<'_>) {
        let p = style::pal(ui);
        let mut acts: Vec<Act> = Vec::new();
        let now = branchpad_core::now_unix();
        match &self.detail {
            Detail::None => {
                ui.column().fill().items_center().justify_center().children(|ui| {
                    ui.text(t!("detail.empty.select")).muted().text_size(SM);
                });
            }
            Detail::Error(e) => {
                ui.column().fill().p(16).children(|ui| {
                    ui.text(e.as_str()).text_color(p.danger).text_size(SM).selectable();
                });
            }
            Detail::Working { path, side, rows, .. } => {
                let side = *side;
                let label = match side {
                    WorkingSide::Unstaged => t!("detail.side.unstaged"),
                    WorkingSide::Staged => t!("detail.side.staged"),
                    WorkingSide::Untracked => t!("detail.side.untracked"),
                };
                ui.row().w_fill().h(34).px(8).gap(6).items_center().children(|ui| {
                    let (ic, c) = file_icon(split_path(path).0);
                    ui.icon(ic).size(16).text_color(c);
                    ui.text(path.as_str()).text_size(SM).font_bold().truncate();
                    ui.text(label).text_size(XS).muted();
                    ui.spacer();
                    if side == WorkingSide::Staged {
                        if ui.button(t!("detail.file.unstage")).small().ghost().clicked() {
                            acts.push(Act::Unstage(path.clone()));
                        }
                    } else {
                        if ui.button(t!("sidebar.tip.stage")).small().ghost().clicked() {
                            acts.push(Act::Stage(path.clone()));
                        }
                        if ui.button(t!("detail.file.discard")).small().ghost().clicked() {
                            acts.push(Act::Discard(path.clone(), side == WorkingSide::Untracked));
                        }
                    }
                    if ui.button(t!("detail.file.open")).small().ghost().clicked() {
                        acts.push(Act::OpenFile(path.clone()));
                    }
                    if side != WorkingSide::Untracked {
                        if ui.button(t!("detail.file.history")).small().ghost().clicked() {
                            acts.push(Act::History(path.clone()));
                        }
                        if ui.button(t!("sidebar.file_menu.blame")).small().ghost().clicked() {
                            acts.push(Act::Blame(path.clone()));
                        }
                    }
                });
                ui.separator();
                diff_list(ui, &p, rows, side, &mut acts);
            }
            Detail::Commit { info, files, selected, rows, .. } => {
                ui.scroll().w_fill().max_h(160).p(8).gap(6).children(|ui| {
                    let when = crate::i18n::relative_time(info.author_time, now);
                    let merge = if info.parents.len() > 1 { " (merge)" } else { "" };
                    ui.rich_text::<()>(|t| {
                        t.code(&info.id);
                        t.text(format_args!("  {} <{}> · {when}{merge}", info.author, info.email));
                    })
                    .text_size(XS)
                    .muted()
                    .selectable();
                    ui.column().w_fill().p(8).rounded_md().bg(p.card.alpha(0.6)).children(|ui| {
                        ui.text(info.message.trim_end()).text_size(SM).selectable();
                    });
                });
                ui.separator();
                files_and_diff(ui, &p, files, selected, rows, &mut acts);
            }
            Detail::Stash { name, files, selected, rows } => {
                ui.row().w_fill().h(34).px(8).gap(6).items_center().children(|ui| {
                    ui.icon(IconName::Archive).size(16);
                    ui.text(name.as_str()).text_size(SM).font_bold();
                    ui.spacer();
                    if ui.button(t!("detail.stash.apply")).small().ghost().clicked() {
                        acts.push(Act::Stash("stash_apply", name.clone()));
                    }
                    if ui.button("Pop").small().ghost().clicked() {
                        acts.push(Act::Stash("stash_pop", name.clone()));
                    }
                    if ui.button(t!("detail.stash.drop")).small().ghost().clicked() {
                        acts.push(Act::Stash("stash_drop", name.clone()));
                    }
                });
                ui.separator();
                files_and_diff(ui, &p, files, selected, rows, &mut acts);
            }
            Detail::FileHistory { path, commits } => {
                ui.row().w_fill().h(34).px(8).items_center().children(|ui| {
                    ui.text(t!("detail.history.title", path = path, n = commits.len())).text_size(SM).font_bold().truncate();
                });
                ui.separator();
                ui.list(commits.len()).row_height(ROW_H).fill().show(|ui, i| {
                    let c = &commits[i];
                    let when = crate::i18n::relative_time(c.time, now);
                    let r = row(ui, ("fh", &c.id), ROW_H, false, &p, |pt, _| {
                        let (w, h) = pt.size();
                        text_v(pt, mono_xs(), 8.0, h, c.short_id(), p.muted);
                        let s = fit(pt, font(), &c.summary, w - 72.0 - 250.0);
                        text_v(pt, font(), 72.0, h, &s, p.fg);
                        let a = fit(pt, font_xs(), &c.author, 140.0);
                        text_v(pt, font_xs(), w - 250.0, h, &a, p.muted);
                        text_v(pt, font_xs(), w - 100.0, h, &when, p.muted);
                    });
                    if r.clicked() {
                        acts.push(Act::Commit(c.id.clone()));
                    }
                });
            }
            Detail::Blame { path, lines } => {
                ui.row().w_fill().h(34).px(8).items_center().children(|ui| {
                    ui.text(format_args!("Blame: {path}")).text_size(SM).font_bold().truncate();
                });
                ui.separator();
                let mono = Font::mono(XS);
                ui.list(lines.len()).row_height(20).fill().show(|ui, i| {
                    let l = &lines[i];
                    let first = i == 0 || lines[i - 1].commit != l.commit;
                    let r = ui.canvas(Sizing::FILL, 20).paint(|pt| {
                        let (w, h) = pt.size();
                        if first {
                            pt.rect(Rect::new(0.0, 0.0, w, 1.0), p.border.alpha(0.5));
                            let when = crate::i18n::relative_time(l.time, now);
                            let info = format!("{} {} · {}", &l.commit[..l.commit.len().min(7)], l.author, when);
                            let s = fit(pt, mono, &info, 290.0);
                            text_v(pt, mono, 6.0, h, &s, p.muted);
                        }
                        let n = l.line_no.to_string();
                        let nw = pt.measure(mono, &n);
                        text_v(pt, mono, 300.0 + 40.0 - nw, h, &n, p.muted);
                        text_v(pt, mono, 352.0, h, &l.text.replace('\t', "    "), p.fg);
                    });
                    if r.clicked() {
                        acts.push(Act::Commit(l.commit.clone()));
                    }
                });
            }
        }
        for a in acts {
            match a {
                Act::SelectFile(path) => self.detail.select_file(&self.repo, path),
                Act::Hunk(file, hunk, true) => self.confirm = Some((Confirm::DiscardHunk(file, hunk), false)),
                Act::Hunk(file, hunk, discard) => {
                    if let Detail::Working { diffs, side, .. } = &self.detail {
                        let d = &diffs[file];
                        let r = match (side, discard) {
                            (_, true) => self.repo.discard_hunk(d, hunk),
                            (WorkingSide::Staged, _) => self.repo.unstage_hunk(d, hunk),
                            _ => self.repo.stage_hunk(d, hunk),
                        };
                        if let Err(e) = r {
                            self.note(e.to_string(), true);
                        }
                        self.after_index_change();
                    }
                }
                Act::OpenFile(path) => {
                    let abs = self.repo.workdir().join(path);
                    self.open_in_editor(&abs);
                }
                Act::Stage(p) => self.stage(vec![p]),
                Act::Unstage(p) => self.unstage(vec![p]),
                Act::Discard(p, u) => self.confirm = Some((Confirm::Discard(vec![p], usize::from(u)), false)),
                Act::History(p) => self.detail = Detail::file_history(&self.repo, p),
                Act::Blame(p) => self.detail = Detail::blame(&self.repo, p),
                Act::Stash(k, n) => {
                    if k != "stash_apply" {
                        self.detail = Detail::None;
                    }
                    self.ref_action(k, n);
                }
                Act::Commit(id) => {
                    self.history.selected = Some(id.clone());
                    self.detail = Detail::commit(&self.repo, &id);
                }
            }
        }
    }
}

/// Danh sách file (280 px, viền phải) cạnh khung diff.
fn files_and_diff(ui: &mut Ui<'_>, p: &Pal, files: &[ChangedFile], selected: &Option<String>, rows: &[Row], acts: &mut Vec<Act>) {
    ui.row().w_fill().h_fill().children(|ui| {
        ui.column().w(280).h_fill().children(|ui| {
            ui.list(files.len()).row_height(ROW_H).fill().show(|ui, i| {
                let f = &files[i];
                let sel = selected.as_deref() == Some(f.path.as_str());
                let (name, dir) = split_path(&f.path);
                let r = row(ui, ("df", &f.path), ROW_H, sel, p, |pt, _| {
                    let (w, h) = pt.size();
                    let (fg, muted) = row_colors(p, sel);
                    text_v(pt, font_xs().bold(), 8.0, h, &f.status.to_string(), status_color(f.status, p));
                    let (ic, c) = file_icon(name);
                    icon_v(pt, ic, 22.0, h, 16.0, c);
                    let nm = fit(pt, font(), name, w - 50.0);
                    text_v(pt, font(), 44.0, h, &nm, fg);
                    let nx = 44.0 + pt.measure(font(), &nm) + 6.0;
                    let d = fit(pt, font_xs(), dir, w - nx - 4.0);
                    text_v(pt, font_xs(), nx, h, &d, muted);
                });
                if r.clicked() && !sel {
                    acts.push(Act::SelectFile(f.path.clone()));
                }
                if r.double_clicked() {
                    acts.push(Act::OpenFile(f.path.clone()));
                }
            });
        });
        ui.column().w(1).h_fill().bg(p.border).children(|_| {});
        ui.column().h_fill().w_fill().children(|ui| {
            diff_list(ui, p, rows, WorkingSide::Untracked, acts);
        });
    });
}

/// Khung diff (bản GPUI): cột số dòng 88 px (hai cột 44), dấu 16 px, nền xanh / đỏ 0.14, cột số 0.24; đầu
/// đoạn nền info 0.08 có nút Stage / Discard / Unstage hunk (chỉ diff file đang làm).
fn diff_list(ui: &mut Ui<'_>, p: &Pal, rows: &[Row], side: WorkingSide, acts: &mut Vec<Act>) {
    let mono = Font::mono(13.0);
    let sign_f = Font::mono(13.0).bold();
    ui.list(rows.len()).row_height(ROW_H).fill().show(|ui, i| match &rows[i] {
        Row::File(path) => {
            ui.row().w_fill().h(ROW_H).px(12).items_center().bg(p.card.alpha(0.6)).children(|ui| {
                ui.text(path).text_size(SM).font_bold().truncate();
            });
        }
        Row::Note(n) => {
            ui.row().w_fill().h(ROW_H).px(12).items_center().children(|ui| {
                ui.text(n).muted().text_size(SM);
            });
        }
        Row::Hunk { file, hunk, header } => {
            ui.row().w_fill().h(ROW_H).px(12).gap(4).items_center().bg(p.info.alpha(0.08)).children(|ui| {
                ui.text(header).text_size(XS).muted().truncate().w_fill();
                match side {
                    WorkingSide::Unstaged => {
                        if ui.button(t!("detail.hunk.stage")).small().ghost().clicked() {
                            acts.push(Act::Hunk(*file, *hunk, false));
                        }
                        if ui.button(t!("detail.hunk.discard")).small().ghost().clicked() {
                            acts.push(Act::Hunk(*file, *hunk, true));
                        }
                    }
                    WorkingSide::Staged => {
                        if ui.button(t!("detail.hunk.unstage")).small().ghost().clicked() {
                            acts.push(Act::Hunk(*file, *hunk, false));
                        }
                    }
                    WorkingSide::Untracked => {}
                }
            });
        }
        Row::Line { kind, old, new, text } => {
            ui.canvas(Sizing::FILL, ROW_H).paint(|pt| {
                let (w, h) = pt.size();
                let (bg, gut, sign, sc) = match kind {
                    LineKind::Added => (Some(p.success.alpha(0.14)), Some(p.success.alpha(0.24)), "+", p.success),
                    LineKind::Removed => (Some(p.danger.alpha(0.14)), Some(p.danger.alpha(0.24)), "−", p.danger),
                    _ => (None, None, " ", p.muted),
                };
                if let Some(bg) = bg {
                    pt.rect(Rect::new(0.0, 0.0, w, h), bg);
                }
                if let Some(g) = gut {
                    pt.rect(Rect::new(0.0, 0.0, 88.0, h), g);
                }
                let num = |n: Option<u32>| n.map(|n| n.to_string()).unwrap_or_default();
                let (o, n) = (num(*old), num(*new));
                text_v(pt, mono, 40.0 - pt.measure(mono, &o), h, &o, p.muted);
                text_v(pt, mono, 84.0 - pt.measure(mono, &n), h, &n, p.muted);
                text_v(pt, sign_f, 92.0, h, sign, sc);
                text_v(pt, mono, 108.0, h, text, p.fg);
            });
        }
    });
}
