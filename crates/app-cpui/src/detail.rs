//! Cột giữa, phần dưới: thông tin commit + file + diff, hoặc diff file đang làm (stage theo đoạn).

use branchpad_core::git::{ChangedFile, CommitDetail, FileDiff, LineKind, Repo, WorkingSide};
use cpui::{Font, IconName, Rect, Sizing, Ui};

use crate::repo::RepoTab;
use crate::sidebar::{mark_color, split_path};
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
        let mut d = Detail::Commit { info, files, selected: None, diffs: Vec::new(), rows: Vec::new() };
        // Chọn sẵn file đầu tiên.
        let first = match &d {
            Detail::Commit { files, .. } => files.first().map(|f| f.path.clone()),
            _ => None,
        };
        if let Some(p) = first {
            d.select_commit_file(repo, p);
        }
        d
    }

    fn select_commit_file(&mut self, repo: &Repo, path: String) {
        if let Detail::Commit { info, selected, diffs, rows, .. } = self {
            *diffs = repo.commit_diff(&info.id, info.parents.first().map(String::as_str), &path).unwrap_or_default();
            *rows = flatten(diffs);
            *selected = Some(path);
        }
    }

    /// File đang làm đang xem (để tô dòng đang chọn ở tab Thay đổi).
    pub fn working_key(&self) -> Option<(String, WorkingSide)> {
        match self {
            Detail::Working { path, side, .. } => Some((path.clone(), *side)),
            _ => None,
        }
    }

    /// Đọc lại diff file đang làm sau khi file / index đổi.
    pub fn refresh_working(&mut self, repo: &Repo) {
        if let Some((path, side)) = self.working_key() {
            *self = Detail::working(repo, path, side);
        }
    }
}

impl RepoTab {
    pub fn detail_view(&mut self, ui: &mut Ui<'_>) {
        let mut select_file = None;
        let mut hunk_action = None;
        let theme = ui.theme();
        match &mut self.detail {
            Detail::None => {
                ui.column().fill().items_center().justify_center().children(|ui| {
                    ui.text(t!("detail.empty.select")).muted();
                });
            }
            Detail::Error(e) => {
                ui.column().fill().p(16).children(|ui| {
                    ui.alert(e.as_str()).danger();
                });
            }
            Detail::Working { path, side, rows, .. } => {
                let side_label = match side {
                    WorkingSide::Unstaged => t!("detail.side.unstaged"),
                    WorkingSide::Staged => t!("detail.side.staged"),
                    WorkingSide::Untracked => t!("detail.side.untracked"),
                };
                ui.row().w_fill().px(12).py(6).gap(8).items_center().children(|ui| {
                    ui.icon(IconName::File).size(14);
                    ui.text(path.as_str()).font_bold().truncate();
                    ui.badge(side_label);
                });
                ui.separator();
                let side = *side;
                diff_list(ui, rows, &theme, |file, hunk| {
                    if side != WorkingSide::Untracked {
                        hunk_action = Some((file, hunk, side));
                    }
                }, side);
            }
            Detail::Commit { info, files, selected, rows, .. } => {
                ui.column().w_fill().px(12).py(8).gap(4).children(|ui| {
                    let summary = info.message.lines().next().unwrap_or_default();
                    ui.text(summary).font_bold().selectable();
                    let when = crate::i18n::relative_time(info.author_time, branchpad_core::now_unix());
                    ui.text(format_args!("{} <{}> · {} · {}", info.author, info.email, when, &info.id[..info.id.len().min(10)])).muted().text_sm().selectable();
                    let body = info.message.lines().skip(1).collect::<Vec<_>>().join("\n");
                    if !body.trim().is_empty() {
                        ui.text(body.trim()).text_sm().selectable();
                    }
                });
                ui.separator();
                let mut cur = selected.clone();
                ui.scroll().w_fill().max_h(150).px(8).py(4).gap(1).children(|ui| {
                    for f in files.iter() {
                        let (name, dir) = split_path(&f.path);
                        ui.row().w_fill().gap(4).items_center().children(|ui| {
                            ui.text(f.status).mono().text_sm().text_color(mark_color(f.status, &theme)).w(14);
                            let label = if dir.is_empty() { name.to_string() } else { format!("{name}  {dir}") };
                            ui.sidebar_item(&mut cur, Some(f.path.clone()), label).tooltip(&f.path);
                        });
                    }
                });
                if cur != *selected {
                    select_file = cur;
                }
                ui.separator();
                diff_list(ui, rows, &theme, |_, _| {}, WorkingSide::Untracked);
            }
        }
        if let Some(p) = select_file {
            self.detail.select_commit_file(&self.repo, p);
        }
        if let Some((file, hunk, side)) = hunk_action {
            if let Detail::Working { diffs, .. } = &self.detail {
                let r = match side {
                    WorkingSide::Staged => self.repo.unstage_hunk(&diffs[file], hunk),
                    _ => self.repo.stage_hunk(&diffs[file], hunk),
                };
                if let Err(e) = r {
                    self.notes.push((e.to_string(), true));
                }
                self.after_index_change();
            }
        }
    }
}

const ROW_H: f32 = 22.0;

/// Danh sách dòng diff: số dòng cũ / mới, nền xanh / đỏ cho dòng thêm / xoá. Đầu mỗi đoạn có nút
/// stage / bỏ stage (chỉ diff file đang làm, `side` khác `Untracked`).
fn diff_list(ui: &mut Ui<'_>, rows: &[Row], theme: &cpui::Theme, mut on_hunk: impl FnMut(usize, usize), side: WorkingSide) {
    let add_bg = theme.success.alpha(0.14);
    let del_bg = theme.danger.alpha(0.14);
    let font = Font::mono(12.5);
    ui.list(rows.len()).row_height(ROW_H).fill().show(|ui, i| match &rows[i] {
        Row::File(p) => {
            ui.row().w_fill().h(ROW_H).px(8).items_center().bg_muted().children(|ui| {
                ui.text(p).font_bold().text_sm();
            });
        }
        Row::Note(n) => {
            ui.row().w_fill().h(ROW_H).px(12).items_center().children(|ui| {
                ui.text(n).muted().text_sm();
            });
        }
        Row::Hunk { file, hunk, header } => {
            ui.row().w_fill().h(ROW_H).px(8).gap(8).items_center().children(|ui| {
                ui.text(header).mono().text_sm().muted().truncate().w_fill();
                if side != WorkingSide::Untracked {
                    let label = if side == WorkingSide::Staged { t!("detail.hunk.unstage") } else { t!("detail.hunk.stage") };
                    if ui.button(label).small().link().clicked() {
                        on_hunk(*file, *hunk);
                    }
                }
            });
        }
        Row::Line { kind, old, new, text } => {
            ui.canvas(Sizing::FILL, ROW_H).paint(|p| {
                let (w, h) = p.size();
                let (bg, sign) = match kind {
                    LineKind::Added => (Some(add_bg), "+"),
                    LineKind::Removed => (Some(del_bg), "-"),
                    _ => (None, " "),
                };
                if let Some(bg) = bg {
                    p.rect(Rect::new(0.0, 0.0, w, h), bg);
                }
                let muted = p.theme().muted_foreground;
                let fg = p.theme().foreground;
                let num = |n: Option<u32>| n.map(|n| n.to_string()).unwrap_or_default();
                p.text(font, (6.0, 3.0), format_args!("{:>5}", num(*old)), muted);
                p.text(font, (50.0, 3.0), format_args!("{:>5}", num(*new)), muted);
                p.text(font, (96.0, 3.0), sign, muted);
                p.text(font, (110.0, 3.0), text, fg);
            });
        }
    });
}
