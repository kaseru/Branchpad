//! Cột phải: các tab file, mỗi tab là một trình soạn code (`code.rs`): tô màu, số dòng, đánh dấu dòng so với
//! git, tìm / thay. Thanh tab và thanh trạng thái như bản GPUI. Có thêm tab xem nhanh (tên nghiêng), tab chỉ đọc
//! cho file ở một commit, tab so sánh hai file, khung xem trước markdown, kéo đổi thứ tự tab.

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use branchpad_core::{CompareKind, CompareLine};
use cpui::{FileDialog, FileDialogOutcome, IconName, Rect, Sizing, Ui, Waker};

use crate::code::{Base, CodeView};
use crate::hex_view::HexView;
use crate::image_view::{self, ImageView};
use crate::style::{self, Pal};
use crate::widgets::{fit, font, font_xs, icon_v, tab_close, text_v, CLOSE_HIT};

use crate::repo::RepoTab;
use crate::t;

/// Không mở file lớn hơn (giống bản GPUI).
const MAX_BYTES: u64 = 20 * 1024 * 1024;
/// Mỗi bên của so sánh hai file lớn hơn mức này thì không so (diff bậc hai theo số dòng, bản GPUI).
const COMPARE_MAX_BYTES: usize = 2 * 1024 * 1024;
/// Đọc file ở luồng nền nhưng chờ chừng này trước khi hiện vòng xoay: file nhỏ mở ngay, không nháy. Test chờ đủ
/// để chạy giống nhau mọi lần.
const OPEN_WAIT: Duration = if cfg!(test) { Duration::from_secs(5) } else { Duration::from_millis(20) };

/// Việc đọc ở luồng nền gửi về tab (theo số của tab).
enum Load {
    /// Chữ của file / bản ở commit, hoặc lỗi đọc.
    Text(Result<Content, String>),
    /// Bản gốc để đánh dấu dòng (HEAD).
    Base(Base),
    /// Các dòng của tab so sánh.
    Compare(Result<Vec<CompareLine>, String>),
}

/// Nội dung đọc được: chữ (sửa được) hoặc file nhị phân (xem dạng hex, chỉ đọc).
enum Content {
    Text(String),
    Binary(Vec<u8>),
}

/// Tab đang kéo để đổi chỗ: (vị trí, tên).
struct DragTab(usize, String);

pub struct FileTab {
    pub path: PathBuf,
    /// Số riêng của tab (việc đọc nền gửi kết quả theo số này, tab có thể đã đổi chỗ / đóng).
    id: u64,
    pub view: CodeView,
    /// Nội dung lúc mở / lưu (xuống dòng `\n`): khác nội dung đang soạn = chưa lưu, hoàn tác về đúng bản này thì
    /// hết "chưa lưu" (bản GPUI `editor.rs:523`).
    saved: String,
    /// (phiên bản nội dung, chưa lưu) lần so trước: chỉ so lại khi nội dung đổi.
    dirty_cache: Cell<(u64, bool)>,
    /// File đổi trên đĩa trong lúc còn sửa chưa lưu: hiện dải "Reload / Keep mine" (bản GPUI).
    pub conflict: bool,
    /// File ảnh (PNG, JPEG, WebP, GIF, SVG, BMP, ICO): hiện ảnh thay cho trình soạn, `view` để trống, không lưu.
    pub image: Option<ImageView>,
    /// File nhị phân: hiện dạng hex thay cho trình soạn, `view` để trống, không lưu.
    hex: Option<HexView>,
    /// Tự lưu: phiên bản nội dung lần cuối thấy đổi và lúc đó.
    edited: Option<(u64, Instant)>,
    /// File mới chưa đặt tên ("Untitled-N", như VSCode): `path` chỉ là chỗ giữ, chưa có trên đĩa;
    /// lưu lần đầu thì hỏi nơi lưu.
    pub untitled: bool,
    /// Bản của file ở một commit / stash (chỉ đọc), tên tab "file @ abc1234".
    pub rev: Option<String>,
    /// Tab so sánh hai file (chỉ xem): tiêu đề "a ↔ b" và các dòng đã so.
    compare: Option<(String, Vec<CompareLine>)>,
    /// Tab xem nhanh (tên nghiêng): mở file khác bằng một lần bấm thì thay tab này; sửa hoặc bấm đúp thì gim.
    pub transient: bool,
    /// Đang đọc ở luồng nền (vòng xoay trên tab).
    loading: bool,
    /// Dòng cần tới khi đọc xong (kết quả tìm mở file chưa đọc xong).
    goto: Option<usize>,
    /// Khung xem trước markdown (bật sẵn cho file markdown như bản GPUI, Cmd+Shift+V bật / tắt).
    preview: bool,
    /// Nguồn của khung xem trước theo phiên bản nội dung (không ghép cả file mỗi khung hình).
    preview_src: (u64, String),
}

impl FileTab {
    fn new(path: PathBuf, id: u64) -> Self {
        let view = CodeView::new("", &path, Base::None);
        Self {
            path,
            id,
            view,
            saved: String::new(),
            dirty_cache: Cell::new((u64::MAX, false)),
            conflict: false,
            image: None,
            hex: None,
            edited: None,
            untitled: false,
            rev: None,
            compare: None,
            transient: false,
            loading: false,
            goto: None,
            preview: false,
            preview_src: (u64::MAX, String::new()),
        }
    }

    /// Tab của một file trên đĩa sửa được (không phải bản ở commit / tab so sánh).
    pub fn is_file(&self) -> bool {
        self.rev.is_none() && self.compare.is_none()
    }

    /// Mở lại được khi bật app: file thật đã có trên đĩa.
    pub fn restorable(&self) -> bool {
        self.is_file() && !self.untitled
    }

    /// Nội dung không nằm trong trình soạn chữ (ảnh, hex): `view` trống, không được so / lưu theo nó.
    fn view_only(&self) -> bool {
        self.image.is_some() || self.hex.is_some()
    }

    pub fn dirty(&self) -> bool {
        if self.loading || self.view_only() || !self.is_file() {
            return false;
        }
        let v = self.view.buf.version;
        match self.dirty_cache.get() {
            (seen, dirty) if seen == v => dirty,
            _ => {
                let dirty = !self.view.buf.same_text(&self.saved);
                self.dirty_cache.set((v, dirty));
                dirty
            }
        }
    }

    /// Đặt bản "đã lưu" (lưu xong, nạp lại, giữ bản của mình khi file đổi trên đĩa).
    fn set_saved(&mut self, text: String) {
        self.saved = text;
        self.dirty_cache.set((u64::MAX, false));
    }

    pub fn name(&self) -> String {
        self.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
    }

    /// Tên trên tab: "a ↔ b" cho tab so sánh, "file @ abc1234" cho bản ở commit.
    pub fn title(&self) -> String {
        match (&self.compare, &self.rev) {
            (Some((title, _)), _) => title.clone(),
            (_, Some(rev)) => format!("{} @ {}", self.name(), &rev[..rev.len().min(7)]),
            _ => self.name(),
        }
    }

    fn is_markdown(&self) -> bool {
        self.compare.is_none() && !self.view_only() && self.view.language() == "markdown"
    }
}

/// Đọc file. Quá lớn thì báo lỗi.
fn read_content(path: &Path) -> Result<Content, String> {
    let meta = std::fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if meta.len() > MAX_BYTES {
        return Err(t!("editor.error.too_large", path = path.display()));
    }
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(content_of(bytes))
}

/// Có byte 0 hoặc không phải UTF-8 (Latin-1, Shift-JIS…) thì coi là nhị phân: soạn như chữ rồi lưu sẽ hỏng file.
fn content_of(bytes: Vec<u8>) -> Content {
    if bytes.iter().take(8000).any(|b| *b == 0) {
        return Content::Binary(bytes);
    }
    String::from_utf8(bytes).map_or_else(|e| Content::Binary(e.into_bytes()), Content::Text)
}

/// Đọc file chữ để so sánh; file nhị phân thì báo lỗi.
fn read_text(path: &Path) -> Result<String, String> {
    match read_content(path)? {
        Content::Text(t) => Ok(t),
        Content::Binary(_) => {
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            Err(t!("editor.error.binary", name = name))
        }
    }
}

pub struct Editor {
    pub tabs: Vec<FileTab>,
    pub active: usize,
    /// Lỗi mở / lưu chờ báo.
    errors: Vec<String>,
    /// Tab chờ hỏi "lưu không" trước khi đóng.
    /// (tab, đã mở hộp hỏi chưa).
    closing: Option<(usize, bool)>,
    /// Cài đặt "Auto Save": lưu file 1 giây sau khi ngừng gõ.
    pub auto_save: bool,
    /// Tab "Untitled" chờ hộp chọn nơi lưu: (tab, đóng sau khi lưu, đã mở hộp chưa).
    save_as: Option<(usize, bool, bool)>,
    /// Kết quả đọc nền gửi về: (số tab, việc).
    tx: Sender<(u64, Load)>,
    rx: Receiver<(u64, Load)>,
    /// Đánh thức giao diện khi việc nền xong (không có trong test).
    waker: Option<Waker>,
    next_id: u64,
    /// Tab có chuột ở nút × (khung hình trước): nền nút sáng lên.
    close_hover: Option<u64>,
    /// Tab đang kéo đang ở trên tab này (khung hình trước): vạch chỗ thả.
    drop_at: Option<usize>,
    /// File kéo từ cây file đang ở trên trình soạn (khung trước): viền màu nhấn báo thả được.
    file_drop: bool,
}

impl Editor {
    pub fn new(auto_save: bool, waker: Option<Waker>) -> Self {
        let (tx, rx) = mpsc::channel();
        Self { tabs: Vec::new(), active: 0, errors: Vec::new(), closing: None, auto_save, save_as: None, tx, rx, waker, next_id: 0, close_hover: None, drop_at: None, file_drop: false }
    }

    fn new_tab(&mut self, path: PathBuf) -> FileTab {
        self.next_id += 1;
        FileTab::new(path, self.next_id)
    }

    /// Chạy `f` ở luồng nền, gửi các việc nó trả về cho tab `id` rồi đánh thức giao diện.
    fn spawn(&self, id: u64, f: impl FnOnce(&dyn Fn(Load)) + Send + 'static) {
        let (tx, waker) = (self.tx.clone(), self.waker.clone());
        std::thread::spawn(move || {
            f(&|load| {
                let _ = tx.send((id, load));
                if let Some(w) = &waker {
                    w.wake();
                }
            });
        });
    }

    /// Mở file; `base` (chạy ở luồng nền, thường là `git show HEAD:path`) cho bản gốc để đánh dấu dòng.
    /// `pin = false`: tab xem nhanh, thay tab xem nhanh đang có (bấm một lần ở cây file).
    pub fn open(&mut self, path: &Path, pin: bool, base: impl FnOnce() -> Base + Send + 'static) {
        self.open_with(path, pin, base, OPEN_WAIT);
    }

    fn open_with(&mut self, path: &Path, pin: bool, base: impl FnOnce() -> Base + Send + 'static, wait: Duration) {
        if let Some(i) = self.tabs.iter().position(|t| t.path == path && t.restorable()) {
            if pin {
                self.tabs[i].transient = false;
            }
            self.activate(i);
            return;
        }
        let mut tab = self.new_tab(path.to_path_buf());
        tab.transient = !pin;
        if image_view::is_image(path) {
            tab.image = Some(ImageView::load(path));
        } else {
            tab.loading = true;
            let p = path.to_path_buf();
            self.spawn(tab.id, move |send| {
                send(Load::Text(read_content(&p)));
                send(Load::Base(base()));
            });
        }
        let id = tab.id;
        // Tab xem nhanh thay tab xem nhanh chưa sửa đang có (như VSCode).
        match self.tabs.iter().position(|t| t.transient && !t.dirty()).filter(|_| !pin) {
            Some(i) => {
                self.tabs[i] = tab;
                self.active = i;
            }
            None => {
                self.tabs.push(tab);
                self.active = self.tabs.len() - 1;
            }
        }
        self.wait(id, wait);
    }

    /// Chờ tab `id` đọc xong tối đa `wait`.
    fn wait(&mut self, id: u64, wait: Duration) {
        let until = Instant::now() + wait;
        while self.tabs.iter().any(|t| t.id == id && t.loading) {
            match self.rx.recv_timeout(until.saturating_duration_since(Instant::now())) {
                Ok(m) => self.receive(m),
                Err(_) => break,
            }
        }
    }

    /// Nhận kết quả đọc nền. Trả về `true` khi còn tab đang đọc.
    pub fn poll(&mut self) -> bool {
        while let Ok(m) = self.rx.try_recv() {
            self.receive(m);
        }
        self.tabs.iter().any(|t| t.loading)
    }

    fn receive(&mut self, (id, load): (u64, Load)) {
        let Some(i) = self.tabs.iter().position(|t| t.id == id) else { return };
        let tab = &mut self.tabs[i];
        match load {
            Load::Text(Ok(Content::Binary(bytes))) => {
                tab.hex = Some(HexView::new(bytes));
                tab.goto = None;
                tab.loading = false;
            }
            Load::Text(Ok(Content::Text(text))) => {
                let mut view = CodeView::new(&text, &tab.path, Base::None);
                view.read_only = tab.rev.is_some();
                if let Some(line) = tab.goto.take() {
                    view.goto(line);
                }
                tab.view = view;
                tab.preview = tab.is_markdown();
                tab.set_saved(text.replace("\r\n", "\n"));
                tab.loading = false;
            }
            Load::Base(base) => tab.view.set_base(base),
            Load::Compare(Ok(lines)) => {
                if let Some((_, l)) = tab.compare.as_mut() {
                    *l = lines;
                }
                tab.loading = false;
            }
            Load::Text(Err(e)) | Load::Compare(Err(e)) => {
                self.errors.push(e);
                self.close(i);
            }
        }
    }

    /// Mở bản của file `path` ở commit / stash `rev` (chỉ đọc); `show` đọc nội dung ở luồng nền.
    pub fn open_revision(&mut self, path: PathBuf, rev: String, show: impl FnOnce() -> Result<Vec<u8>, String> + Send + 'static) {
        if let Some(i) = self.tabs.iter().position(|t| t.path == path && t.rev.as_deref() == Some(rev.as_str())) {
            self.activate(i);
            return;
        }
        let mut tab = self.new_tab(path);
        tab.rev = Some(rev);
        tab.loading = true;
        self.spawn(tab.id, move |send| send(Load::Text(show().map(content_of))));
        let id = tab.id;
        self.tabs.push(tab);
        self.active = self.tabs.len() - 1;
        self.wait(id, OPEN_WAIT);
    }

    /// So sánh hai file (bản đang mở trong app nếu có, kể cả chưa lưu; không thì đọc từ đĩa), đọc và so ở luồng nền.
    /// `title`: tên tab, "a ↔ b".
    pub fn open_compare(&mut self, left: PathBuf, right: PathBuf, title: String) {
        let key = PathBuf::from(format!("{title}.compare"));
        if let Some(i) = self.tabs.iter().position(|t| t.path == key && t.compare.is_some()) {
            self.activate(i);
            return;
        }
        let open_text = |p: &Path| self.tabs.iter().find(|t| t.path == p && t.restorable() && !t.loading && !t.view_only()).map(|t| t.view.buf.text());
        let (a, b) = (open_text(&left), open_text(&right));
        let mut tab = self.new_tab(key);
        tab.compare = Some((title, Vec::new()));
        tab.loading = true;
        self.spawn(tab.id, move |send| {
            let texts = a.map_or_else(|| read_text(&left), Ok).and_then(|a| Ok((a, b.map_or_else(|| read_text(&right), Ok)?)));
            let result = texts.and_then(|(a, b)| {
                if a.len().max(b.len()) > COMPARE_MAX_BYTES {
                    return Err(t!("editor.error.compare_too_large", mb = COMPARE_MAX_BYTES / (1024 * 1024)));
                }
                Ok(branchpad_core::compare_lines(&a, &b))
            });
            send(Load::Compare(result));
        });
        let id = tab.id;
        self.tabs.push(tab);
        self.active = self.tabs.len() - 1;
        self.wait(id, OPEN_WAIT);
    }

    /// HEAD đổi (commit, checkout…): đọc lại bản gốc của các file đang mở ở luồng nền, so lại vạch dòng.
    pub fn refresh_bases(&mut self, base_of: impl Fn(&Path) -> Base + Send + 'static) {
        let files: Vec<(u64, PathBuf)> = self.tabs.iter().filter(|t| t.restorable() && !t.view_only()).map(|t| (t.id, t.path.clone())).collect();
        let (tx, waker) = (self.tx.clone(), self.waker.clone());
        if files.is_empty() {
            return;
        }
        std::thread::spawn(move || {
            for (id, p) in files {
                let _ = tx.send((id, Load::Base(base_of(&p))));
            }
            if let Some(w) = waker {
                w.wake();
            }
        });
    }

    /// Chọn tab `i` và đưa con trỏ vào trình soạn (bản GPUI `focus_active`).
    pub fn activate(&mut self, i: usize) {
        if let Some(tab) = self.tabs.get_mut(i) {
            self.active = i;
            tab.view.focus();
        }
    }

    /// Cmd+N / bấm đúp chỗ trống trên thanh tab: mở tab "Untitled-N" trống, chưa cần tên;
    /// lưu lần đầu mới hỏi nơi lưu (như bản GPUI / VSCode).
    pub fn new_untitled(&mut self, root: &Path) {
        let n = (1..).find(|n| !self.tabs.iter().any(|t| t.untitled && t.name() == format!("Untitled-{n}"))).unwrap_or(1);
        let mut tab = self.new_tab(root.join(format!("Untitled-{n}")));
        tab.untitled = true;
        self.tabs.push(tab);
        self.active = self.tabs.len() - 1;
    }

    /// Lưu mọi tab chưa lưu (Cmd+Shift+S), trừ tab chưa đặt tên. Trả về lỗi đầu tiên.
    pub fn save_all(&mut self) -> Result<(), String> {
        let keep = self.active;
        let mut first = Ok(());
        for i in 0..self.tabs.len() {
            if self.tabs[i].dirty() && !self.tabs[i].untitled {
                self.active = i;
                if let Err(e) = self.save_active() {
                    first = first.and(Err(e));
                }
            }
        }
        self.active = keep;
        first
    }

    /// Tab kế / trước (Ctrl+Tab / Ctrl+Shift+Tab).
    pub fn cycle(&mut self, step: isize) {
        let n = self.tabs.len() as isize;
        if n > 0 {
            self.activate(((self.active as isize + step).rem_euclid(n)) as usize);
        }
    }

    /// Kéo tab `from` thả vào chỗ tab `to`; tab đang chọn vẫn là tab cũ.
    fn move_tab(&mut self, from: usize, to: usize) {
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
    }

    /// Đưa con trỏ tới dòng `line` (từ 1) của tab đang chọn (chưa đọc xong thì tới khi đọc xong).
    pub fn goto_line(&mut self, line: usize) {
        if let Some(tab) = self.tabs.get_mut(self.active) {
            if tab.loading {
                tab.goto = Some(line);
            } else {
                tab.view.goto(line);
            }
        }
    }

    pub fn active_path(&self) -> Option<&Path> {
        self.tabs.get(self.active).map(|t| t.path.as_path())
    }

    pub fn save_active(&mut self) -> Result<(), String> {
        self.save_tab(self.active)
    }

    /// Tự lưu (cài đặt Auto Save): tab chưa lưu, không xung đột với bản trên đĩa, ngừng gõ 1 giây thì lưu.
    /// Trả về `true` khi còn tab chờ lưu (cần vẽ lại sau).
    fn auto_save_tick(&mut self) -> bool {
        if !self.auto_save {
            return false;
        }
        let mut waiting = false;
        for i in 0..self.tabs.len() {
            let tab = &mut self.tabs[i];
            if !tab.dirty() || tab.conflict || tab.untitled {
                tab.edited = None;
                continue;
            }
            let v = tab.view.buf.version;
            match tab.edited {
                Some((seen, at)) if seen == v && at.elapsed() >= Duration::from_secs(1) => {
                    tab.edited = None;
                    if let Err(e) = self.save_tab(i) {
                        self.errors.push(e);
                    }
                }
                Some((seen, _)) if seen == v => waiting = true,
                _ => {
                    tab.edited = Some((v, Instant::now()));
                    waiting = true;
                }
            }
        }
        waiting
    }

    fn save_tab(&mut self, i: usize) -> Result<(), String> {
        let Some(tab) = self.tabs.get_mut(i) else { return Ok(()) };
        if tab.view_only() || tab.loading || !tab.is_file() {
            return Ok(());
        }
        if tab.untitled {
            // Chưa có tên: hỏi nơi lưu (hộp lưu file của hệ thống), lưu xong mới ghi.
            self.save_as.get_or_insert((i, false, false));
            return Ok(());
        }
        std::fs::write(&tab.path, tab.view.buf.text_for_disk()).map_err(|e| t!("editor.error.save_failed", name = tab.name(), error = e))?;
        let text = tab.view.buf.text();
        tab.set_saved(text);
        Ok(())
    }

    /// Đóng tab đang chọn; chưa lưu thì hỏi trước.
    pub fn close_active(&mut self) {
        if self.tabs.get(self.active).is_some_and(FileTab::dirty) {
            self.closing = Some((self.active, false));
        } else {
            self.close(self.active);
        }
    }

    /// Hộp chọn nơi lưu đã chọn xong `path`: ghi file, đổi tab "Untitled" thành file thật (tên, tô màu).
    fn finish_save_as(&mut self, i: usize, path: &Path, close_after: bool) -> Result<(), String> {
        let Some(tab) = self.tabs.get_mut(i).filter(|t| t.untitled) else { return Ok(()) };
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        path.parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(path, tab.view.buf.text_for_disk()))
            .map_err(|e| t!("editor.error.save_failed", name = name, error = e))?;
        tab.path = path.to_path_buf();
        tab.untitled = false;
        tab.view.set_path(path);
        tab.preview = tab.is_markdown();
        let text = tab.view.buf.text();
        tab.set_saved(text);
        let mut i = i;
        // File này có thể đang mở ở tab khác (lưu đè file có sẵn): bỏ tab cũ, giữ tab vừa lưu.
        if let Some(j) = (0..self.tabs.len()).find(|&j| j != i && self.tabs[j].path == path && self.tabs[j].restorable()) {
            self.close(j);
            i -= usize::from(j < i);
        }
        if close_after {
            self.close(i);
        }
        Ok(())
    }

    fn close(&mut self, i: usize) {
        if i < self.tabs.len() {
            self.tabs.remove(i);
            // Hộp lưu / hỏi đang chờ trỏ theo số thứ tự tab: dời theo.
            let shift = |x: Option<usize>| match x {
                Some(j) if j == i => None,
                Some(j) if j > i => Some(j - 1),
                x => x,
            };
            self.save_as = self.save_as.and_then(|(j, c, o)| shift(Some(j)).map(|j| (j, c, o)));
            self.closing = self.closing.and_then(|(j, o)| shift(Some(j)).map(|j| (j, o)));
            if self.active >= self.tabs.len() || self.active > i {
                self.active = self.active.saturating_sub(1);
            }
        }
    }

    /// File đổi trên đĩa (app khác / AI sửa): tải lại nếu trong app chưa sửa (như một lần sửa, Cmd+Z lấy lại).
    /// Trả về tên các file đổi trên đĩa trong lúc còn sửa chưa lưu (không tải lại, hiện dải hỏi).
    pub fn reload_changed(&mut self, paths: &[PathBuf]) -> Vec<String> {
        let mut conflicts = Vec::new();
        for tab in self.tabs.iter_mut().filter(|t| t.restorable() && !t.loading && paths.contains(&t.path)) {
            if tab.image.is_some() {
                tab.image = Some(ImageView::load(&tab.path));
                continue;
            }
            if tab.hex.is_some() {
                match read_content(&tab.path) {
                    Ok(Content::Binary(bytes)) => tab.hex = Some(HexView::new(bytes)),
                    // Thành file chữ: chuyển sang trình soạn.
                    Ok(Content::Text(text)) => {
                        tab.hex = None;
                        tab.view = CodeView::new(&text, &tab.path, Base::None);
                        tab.set_saved(text.replace("\r\n", "\n"));
                    }
                    Err(_) => {}
                }
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&tab.path) else { continue };
            let disk = text.replace("\r\n", "\n");
            if disk == tab.saved {
                continue;
            }
            if tab.view.buf.same_text(&disk) {
                // Bản trên đĩa đúng bằng bản đang soạn (vừa lưu từ nơi khác): thành bản đã lưu.
                tab.set_saved(disk);
            } else if tab.dirty() {
                if !tab.conflict {
                    tab.conflict = true;
                    conflicts.push(tab.name());
                }
            } else {
                tab.view.reload(&text);
                tab.set_saved(disk);
            }
        }
        conflicts
    }
}

impl RepoTab {
    /// Mở file ở trình soạn (đọc nền, cả bản HEAD để đánh dấu dòng). `pin = false`: tab xem nhanh.
    pub fn open_file(&mut self, path: &Path, pin: bool) {
        self.reveal_editor();
        let (repo, p) = (self.repo.clone(), path.to_path_buf());
        self.editor.open(path, pin, move || Base::from_head(crate::repo::base_of(&repo, &p), repo.is_git()));
    }

    /// Bấm đúp file trong commit / stash: mở bản ở `rev` (chỉ đọc), như bản GPUI `open_revision`.
    pub fn open_revision(&mut self, rev: &str, rel: &str) {
        self.reveal_editor();
        let (repo, r, f) = (self.repo.clone(), rev.to_string(), rel.to_string());
        let path = self.repo.workdir().join(rel);
        self.editor.open_revision(path, rev.to_string(), move || repo.show_file(&r, &f).map_err(|e| e.to_string()));
    }

    /// "Compare selected files" ở cây file: so hai file trong một tab.
    pub fn compare_files(&mut self, left: PathBuf, right: PathBuf) {
        self.reveal_editor();
        let root = self.repo.workdir();
        let rel = |p: &Path| p.strip_prefix(root).unwrap_or(p).to_string_lossy().into_owned();
        let title = format!("{} ↔ {}", rel(&left), rel(&right));
        self.editor.open_compare(left, right, title);
    }

    /// HEAD đổi (commit, checkout…): so lại các file đang mở với bản mới trong git (ở luồng nền).
    pub fn refresh_editor_bases(&mut self) {
        let repo = self.repo.clone();
        self.editor.refresh_bases(move |p| Base::from_head(crate::repo::base_of(&repo, p), repo.is_git()));
    }

    /// Lệnh của trình soạn chạy được ở bất cứ đâu trong tab repo: Ctrl+G đến dòng.
    pub fn editor_actions(&mut self, ui: &mut Ui<'_>) {
        if ui.action(crate::Command::GotoLine) {
            let tab = self.editor.tabs.get_mut(self.editor.active).filter(|t| !t.loading && t.compare.is_none() && !t.view_only());
            if let Some(tab) = tab {
                tab.view.goto = Some(String::new());
                self.reveal_editor();
            }
        }
    }

    /// Trình soạn nhận file kéo từ cây file: thả vào thì mở hẳn (không phải tab xem nhanh) các file, bỏ thư mục.
    pub fn editor_pane_with_drop(&mut self, ui: &mut Ui<'_>) {
        let p = style::pal(ui);
        let mut col = ui.column().fill().overflow_hidden();
        if self.editor.file_drop {
            col = col.border(2, p.primary);
        }
        let (_, r) = col.children_with_response(|ui| self.editor_pane(ui));
        let mut target = ui.drop_target::<branchpad_chat::FileDrag>(&r);
        let hover = target.hovered();
        let dropped = target.drop();
        if hover != self.editor.file_drop {
            self.editor.file_drop = hover;
            ui.request_repaint();
        }
        for path in dropped.into_iter().flat_map(|d| d.0).filter(|p| p.is_file()) {
            self.open_file(&path, true);
        }
    }

    pub fn editor_pane(&mut self, ui: &mut Ui<'_>) {
        let p = style::pal(ui);
        let agent_on = self.show_agent_flag();
        let (ai_busy, ai_wait) = (self.ai_running(), self.ai_waiting());
        let root = self.repo.workdir().to_path_buf();
        let ed = &mut self.editor;
        let loading = ed.poll();
        if ed.auto_save_tick() {
            ui.request_repaint_after(Duration::from_millis(250));
        }
        for e in ed.errors.drain(..) {
            self.message = Some((e, crate::repo::MsgKind::Error));
            // Cột giữa (chứa thanh thông báo) đã vẽ xong ở khung hình này.
            ui.request_repaint();
        }
        if loading {
            // Vòng xoay trên tab đang đọc.
            ui.request_repaint_after(Duration::from_millis(33));
        }
        let mut select = None;
        let mut pin = None;
        let mut close = None;
        let mut new_file = false;
        let mut moved = None;
        let mut hover = None;
        let mut drop_at = None;
        let md = ed.tabs.get(ed.active).filter(|t| t.is_markdown()).map(|t| (t.preview, t.view.focus));
        // Cmd+Shift+V (bản GPUI `actions.rs:151`): khi không ô nhập nào khác giữ phím này, hoặc trình soạn đang có
        // focus (ô nhận chữ của nó coi Cmd+Shift+V là dán, `code.rs` bỏ qua lần dán đó ở file markdown).
        let preview_key = cpui::Shortcut::parse("mod-shift-v").filter(|s| ui.shortcut_pressed(*s) || (md.is_some_and(|m| m.1) && ui.input().shortcuts.contains(s)));
        let mut toggle_preview = preview_key.is_some();
        let spin = branchpad_chat::icons::spin_angle();
        // Thanh tab (bản GPUI `editor.rs:1211`): cao 32, nền thanh tab, mỗi tab viền phải, tab chọn nổi nền.
        ui.row().w_fill().h(32).items_center().bg(p.tab_bar).children(|ui| {
            ui.scroll().flex_row().w_fill().h(32).children(|ui| {
                let dragging = ui.drag_payload::<DragTab>().map(|d| d.0);
                for (i, tab) in ed.tabs.iter().enumerate() {
                    let active = i == ed.active;
                    let title = tab.title();
                    let dirty = tab.dirty();
                    let mut f = font();
                    f.italic = tab.transient;
                    let ro = tab.rev.as_ref().map(|_| t!("editor.read_only"));
                    let tw = ui.font_system().measure(f, &title);
                    let rw = ro.map_or(0.0, |r| ui.font_system().measure(font_xs(), r) + 8.0);
                    let w = (12.0 + 16.0 + 8.0 + tw + rw + 8.0 + 14.0 + 12.0).min(320.0);
                    let x_hover = ed.close_hover == Some(tab.id);
                    let drop_here = dragging.is_some() && ed.drop_at == Some(i);
                    let r = ui.key(("tab", tab.id), |ui| {
                        ui.canvas(w, 32).paint(|pt| {
                            let (w, h) = pt.size();
                            if active {
                                pt.rect(Rect::new(0.0, 0.0, w, h), p.tab_active);
                            }
                            pt.rect(Rect::new(w - 1.0, 0.0, 1.0, h), p.border);
                            if tab.loading {
                                branchpad_chat::icons::spinner(pt, Rect::new(13.0, (h - 14.0) / 2.0, 14.0, 14.0), spin, p.primary);
                            } else {
                                let (ic, c) = style::file_icon(&tab.name());
                                icon_v(pt, ic, 12.0, h, 16.0, c);
                            }
                            let fg = if active { p.fg } else { p.muted };
                            let label = fit(pt, f, &title, w - 66.0 - rw);
                            text_v(pt, f, 36.0, h, &label, fg);
                            if let Some(r) = ro {
                                text_v(pt, font_xs(), 36.0 + pt.measure(f, &label) + 8.0, h, r, p.muted);
                            }
                            tab_close(pt, 6.0, h, x_hover, dirty, p.fg, p.muted);
                            // Chỗ thả tab đang kéo: vạch màu nhấn ở mép trái.
                            if drop_here {
                                pt.rect(Rect::new(0.0, 0.0, 2.0, h), p.primary);
                            }
                        })
                    });
                    let x = ui.input().pointer.map_or(-1.0, |(px, _)| px - r.rect().x);
                    let on_x = x > r.rect().w - CLOSE_HIT;
                    if r.hovered() && on_x {
                        hover = Some(tab.id);
                    }
                    if r.double_clicked() && !on_x {
                        pin = Some(i);
                    } else if r.clicked() {
                        if on_x { close = Some(i) } else { select = Some(i) }
                    }
                    if r.middle_clicked() {
                        close = Some(i);
                    }
                    // Kéo tab thả lên tab khác để đổi chỗ (bản GPUI `editor.rs:1242`).
                    ui.drag_source(&r, || DragTab(i, title.clone()));
                    let mut target = ui.drop_target::<DragTab>(&r);
                    if target.hovered() && dragging.is_some_and(|from| from != i) {
                        drop_at = Some(i);
                    }
                    if let Some(DragTab(from, _)) = target.drop() {
                        moved = Some((from, i));
                    }
                }
                // Bấm đúp chỗ trống trên thanh tab: file mới (như bản GPUI / VSCode).
                if ui.canvas(Sizing::FILL, 32).paint(|_| {}).double_clicked() {
                    new_file = true;
                }
            });
            if let Some(name) = ui.drag_payload::<DragTab>().map(|d| d.1.clone()) {
                ui.drag_preview(|ui| {
                    ui.text(name).text_size(style::SM);
                });
            }
            ui.row().h(32).px(4).gap(2).items_center().children(|ui| {
                // Xem trước markdown (bản GPUI `editor.rs:1293`).
                if let Some((on, _)) = md {
                    toggle_preview |= ui.button(t!("editor.preview")).icon(if on { IconName::Eye } else { IconName::EyeOff }).small().ghost().tooltip(crate::i18n::keys("mod-shift-v")).clicked();
                }
                // AI đang chạy: vòng xoay động cạnh nút (bản GPUI hiện vòng xoay trên thanh tab trình soạn).
                if ai_busy {
                    ui.spinner().size(14);
                }
                let b = ui.button(if ai_wait { "AI ●" } else { "AI" }).icon(IconName::Sparkle).small().tooltip(if ai_wait { t!("agent.permission.waiting").to_string() } else { t!("repo.toolbar.agent_tooltip", keys = crate::i18n::keys("mod-4")) });
                let b = if agent_on { b.outline() } else { b.ghost() };
                b.action(crate::Command::ToggleAgent);
                ui.button("").icon(IconName::PanelRight).small().ghost().tooltip(t!("editor.hide_tooltip", keys = crate::i18n::keys("mod-alt-b"))).action(crate::Command::ToggleEditor);
            });
        });
        ui.separator();
        if (ed.close_hover, ed.drop_at) != (hover, drop_at) {
            (ed.close_hover, ed.drop_at) = (hover, drop_at);
            ui.request_repaint();
        }
        if let Some((from, to)) = moved {
            ed.move_tab(from, to);
        }
        if let Some(i) = select {
            ed.activate(i);
        }
        if let Some(i) = pin {
            ed.activate(i);
            ed.tabs[i].transient = false;
        }
        if toggle_preview {
            if let Some(tab) = ed.tabs.get_mut(ed.active) {
                tab.preview = !tab.preview;
            }
        }
        if new_file {
            ed.new_untitled(&root);
        }
        if let Some(i) = close {
            ed.active = i;
            ed.close_active();
        }
        if ed.tabs.is_empty() {
            ui.column().fill().items_center().justify_center().gap(6).children(|ui| {
                ui.text(t!("editor.empty.open_hint")).muted().text_size(style::SM);
                ui.text(t!("editor.empty.quick_open_hint", keys = crate::i18n::keys("mod-p"))).muted().text_size(style::XS);
            });
            return;
        }
        let mut link = None;
        let save = ed.tabs.get_mut(ed.active).is_some_and(|tab| tab_body(ui, &p, tab, &mut link));
        if save {
            if let Err(e) = ed.save_active() {
                self.message = Some((e, crate::repo::MsgKind::Error));
            }
        }
        if let Some((target, from)) = link {
            self.open_preview_link(&target, &from);
        }
        self.close_dialog(ui);
        self.save_as_dialog(ui, &root);
    }

    /// Hỏi Cancel / Don't Save / Save khi đóng tab chưa lưu (bản GPUI `editor.rs:994`): Save ghi file rồi đóng.
    fn close_dialog(&mut self, ui: &mut Ui<'_>) {
        let ed = &mut self.editor;
        let Some((i, opened)) = ed.closing else { return };
        if !opened {
            ui.open_dialog("close-file");
            ed.closing = Some((i, true));
        }
        let name = ed.tabs.get(i).map(FileTab::name).unwrap_or_default();
        let mut answer = None;
        ui.dialog("close-file").children(|ui| {
            ui.column().w(440).gap(12).children(|ui| {
                ui.text(t!("editor.close.save_title", name = &name)).font_bold();
                ui.text(t!("editor.close.save_detail")).text_size(style::SM).muted();
                ui.row().w_fill().gap(8).children(|ui| {
                    if ui.button(t!("editor.close.dont_save")).danger().clicked() {
                        answer = Some(1);
                    }
                    ui.spacer();
                    if ui.button(t!("common.cancel")).clicked() || ui.key_pressed(cpui::Key::Escape) {
                        answer = Some(0);
                    }
                    if ui.button(t!("editor.close.save")).primary().clicked() || ui.key_pressed(cpui::Key::Enter) {
                        answer = Some(2);
                    }
                });
            });
        });
        match answer {
            Some(0) => {
                ed.closing = None;
                ui.close_dialog("close-file");
            }
            Some(1) => {
                ed.closing = None;
                ui.close_dialog("close-file");
                ed.close(i);
            }
            Some(_) => {
                ed.closing = None;
                ui.close_dialog("close-file");
                ed.active = i;
                if ed.tabs.get(i).is_some_and(|t| t.untitled) {
                    // Chưa có tên: hỏi nơi lưu, lưu xong mới đóng.
                    ed.save_as = Some((i, true, false));
                } else {
                    match ed.save_active() {
                        Ok(()) => ed.close(i),
                        Err(e) => self.message = Some((e, crate::repo::MsgKind::Error)),
                    }
                }
            }
            None if opened && !ui.is_dialog_open("close-file") => ed.closing = None,
            None => {}
        }
    }

    /// Lưu tab "Untitled": hộp lưu file của hệ thống, mở ở thư mục repo với tên sẵn "Untitled-N".
    fn save_as_dialog(&mut self, ui: &mut Ui<'_>, root: &Path) {
        let ed = &mut self.editor;
        let Some((i, close_after, shown)) = ed.save_as else { return };
        if !shown {
            let name = ed.tabs.get(i).map(FileTab::name).unwrap_or_default();
            ui.show_file_dialog("save-as", FileDialog::save_file().directory(root).file_name(name));
            ed.save_as = Some((i, close_after, true));
        }
        match ui.file_dialog_outcome("save-as") {
            Some(FileDialogOutcome::Chosen([path, ..])) => {
                let path = path.clone();
                ed.save_as = None;
                if let Err(e) = ed.finish_save_as(i, &path, close_after) {
                    self.message = Some((e, crate::repo::MsgKind::Error));
                }
            }
            Some(_) => ed.save_as = None,
            None => {}
        }
    }
}

/// Nội dung tab đang chọn: dải "đổi trên đĩa", trình soạn (+ xem trước markdown) / ảnh / so sánh, thanh trạng
/// thái. Trả về `true` khi cần lưu (Cmd+S trong trình soạn); bấm link ở khung xem trước thì ghi vào `link`
/// (đích, file markdown chứa link).
impl RepoTab {
    /// Bấm link trong khung xem trước markdown: URL mở bằng trình duyệt, đường dẫn (tính từ thư mục của file
    /// markdown, bỏ `#đoạn`) mở trong trình soạn.
    fn open_preview_link(&mut self, target: &str, from: &Path) {
        if ["http://", "https://", "mailto:"].iter().any(|p| target.starts_with(p)) {
            if let Err(e) = branchpad_core::file_tree::open_url(target) {
                self.message = Some((e.to_string(), crate::repo::MsgKind::Error));
            }
            return;
        }
        let rel = target.split('#').next().unwrap_or(target);
        if rel.is_empty() {
            return;
        }
        let path = from.parent().unwrap_or(from).join(rel);
        if path.is_file() {
            self.open_in_editor(&path);
        }
    }
}

fn tab_body(ui: &mut Ui<'_>, p: &Pal, tab: &mut FileTab, link: &mut Option<(String, PathBuf)>) -> bool {
    // File đổi trên đĩa khi còn sửa chưa lưu (bản GPUI `editor.rs:1559`).
    if tab.conflict {
        let (mut reload, mut keep) = (false, false);
        ui.row().w_fill().px(12).py(6).gap(8).items_center().bg(p.warning.alpha(0.15)).children(|ui| {
            ui.text(t!("editor.conflict.message", name = tab.name())).text_size(style::XS).w_fill();
            reload = ui.button(t!("editor.conflict.reload")).small().clicked();
            keep = ui.button(t!("editor.conflict.keep")).small().ghost().clicked();
        });
        if reload || keep {
            if let Ok(text) = std::fs::read_to_string(&tab.path) {
                // Nạp lại là một lần sửa (Cmd+Z lấy lại bản của mình); giữ bản của mình thì bản trên đĩa thành bản
                // đã lưu, lần lưu sau ghi đè nó (bản GPUI `editor.rs:934`).
                if reload {
                    tab.view.reload(&text);
                }
                tab.set_saved(text.replace("\r\n", "\n"));
            }
            tab.conflict = false;
        }
    }
    if tab.loading {
        ui.column().fill().items_center().justify_center().children(|ui| {
            ui.spinner().size(20);
        });
        return false;
    }
    if let Some((_, lines)) = &tab.compare {
        compare_view(ui, p, lines, tab.view.font_size);
        return false;
    }
    let status = if let Some(img) = &tab.image {
        img.show(ui);
        Some(img.status())
    } else if let Some(hex) = &tab.hex {
        hex.show(ui, p, tab.view.font_size);
        Some(hex.status())
    } else {
        None
    };
    if let Some(status) = status {
        ui.separator();
        ui.row().w_fill().h(22).px(12).gap(8).items_center().children(|ui| {
            ui.spacer();
            ui.text(status).text_size(style::XS).muted();
        });
        return false;
    }
    let theme_id = style::theme_id();
    let mut save = false;
    if tab.preview && tab.is_markdown() {
        let v = tab.view.buf.version;
        if tab.preview_src.0 != v {
            tab.preview_src = (v, tab.view.buf.text());
        }
        // Xem trước markdown bên phải, cập nhật theo nội dung đang soạn (bản GPUI `editor.rs:1514`).
        ui.row().w_fill().h_fill().children(|ui| {
            ui.column().w_fill().h_fill().children(|ui| {
                save = tab.view.show(ui, &theme_id).save;
            });
            ui.column().w(1).h_fill().bg(p.border).children(|_| {});
            ui.scroll().w_fill().h_fill().children(|ui| {
                if let Some(target) = ui.column().w_fill().p(16).children(|ui| branchpad_chat::markdown::show(ui, &tab.preview_src.1)) {
                    *link = Some((target, tab.path.clone()));
                }
            });
        });
    } else {
        save = tab.view.show(ui, &theme_id).save;
    }
    // Sửa thì gim tab xem nhanh.
    if tab.transient && tab.dirty() {
        tab.transient = false;
    }
    // Thanh trạng thái: Ln, Col · số dòng · ngôn ngữ · UTF-8.
    ui.separator();
    let b = &tab.view.buf;
    let col = b.lines[b.cur.line][..b.cur.col].chars().count() + 1;
    let dirty = tab.dirty();
    let lang = match tab.view.language() {
        "text" => "Plain Text",
        l => l,
    };
    ui.row().w_fill().h(22).px(12).gap(8).items_center().children(|ui| {
        if dirty {
            ui.text("●").text_size(style::XS).muted();
        }
        ui.spacer();
        ui.text(format_args!("Ln {}, Col {} · {} lines · {} · UTF-8", b.cur.line + 1, col, b.lines.len(), lang)).text_size(style::XS).muted();
    });
    save
}

/// Tab so sánh hai file (bản GPUI `editor.rs:1403`): hai cột số dòng (trái / phải), dấu + / −, nền xanh / đỏ.
fn compare_view(ui: &mut Ui<'_>, p: &Pal, lines: &[CompareLine], size: f32) {
    if lines.iter().all(|l| l.kind == CompareKind::Same) {
        ui.row().w_fill().px(16).py(8).children(|ui| {
            ui.text(t!("editor.compare.identical")).text_size(style::SM).muted();
        });
        ui.separator();
    }
    let f = style::mono(size);
    let lh = (size * 1.5).round();
    ui.list(lines.len()).row_height(lh).fill().show(|ui, i| {
        let l = &lines[i];
        ui.canvas(Sizing::FILL, lh).paint(|pt| {
            let (w, h) = pt.size();
            let (sign, tint) = match l.kind {
                CompareKind::Added => ("+", Some(p.success)),
                CompareKind::Removed => ("-", Some(p.danger)),
                CompareKind::Same => (" ", None),
            };
            if let Some(c) = tint {
                pt.rect(Rect::new(0.0, 0.0, w, h), c.alpha(0.14));
                pt.rect(Rect::new(0.0, 0.0, 88.0, h), c.alpha(0.24));
            }
            for (n, right) in [(l.old_no, 44.0), (l.new_no, 88.0)] {
                if let Some(n) = n {
                    let s = n.to_string();
                    text_v(pt, f, right - 4.0 - pt.measure(f, &s), h, &s, p.muted);
                }
            }
            text_v(pt, f.bold(), 92.0, h, sign, tint.unwrap_or(p.muted));
            text_v(pt, f, 108.0, h, &l.text.trim_end_matches(['\n', '\r']).replace('\t', "    "), p.fg);
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("bp-ed-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn untitled_tab_is_named_on_first_save() {
        let dir = temp_dir("untitled");
        let mut ed = Editor::new(true, None);
        ed.new_untitled(&dir);
        ed.new_untitled(&dir);
        assert_eq!(ed.tabs[1].name(), "Untitled-2");
        assert!(!dir.join("Untitled-2").exists(), "not on disk yet");
        ed.tabs[1].view.buf.insert("fn main() {}");
        // Cmd+S trên tab chưa đặt tên: không ghi, chờ hộp chọn nơi lưu.
        ed.save_active().unwrap();
        assert_eq!(ed.save_as, Some((1, false, false)));
        assert!(ed.save_all().is_ok() && !dir.join("Untitled-2").exists());
        let path = dir.join("src/main.rs");
        ed.save_as = None;
        ed.finish_save_as(1, &path, false).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "fn main() {}");
        let tab = &ed.tabs[1];
        assert!(!tab.untitled && !tab.dirty() && tab.view.language() == "rust");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Hoàn tác về đúng bản đã lưu thì hết "chưa lưu" (so theo nội dung, không theo số lần sửa).
    #[test]
    fn dirty_follows_content() {
        let dir = temp_dir("dirty");
        let f = dir.join("a.txt");
        std::fs::write(&f, "hello\r\nworld\r\n").unwrap();
        let mut ed = Editor::new(false, None);
        ed.open(&f, true, || Base::None);
        assert!(!ed.tabs[0].dirty());
        ed.tabs[0].view.buf.insert("x");
        assert!(ed.tabs[0].dirty());
        ed.tabs[0].view.buf.undo();
        assert!(!ed.tabs[0].dirty(), "undo back to the saved text");
        ed.tabs[0].view.buf.insert("y");
        ed.save_active().unwrap();
        assert!(!ed.tabs[0].dirty());
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "yhello\r\nworld\r\n");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Đọc ở luồng nền: tab hiện ngay (đang đọc), đến dòng chờ đọc xong; file nhị phân mở dạng hex, không lưu đè.
    #[test]
    fn opens_in_background() {
        let dir = temp_dir("bg");
        let f = dir.join("a.rs");
        std::fs::write(&f, "a\nb\nc\nd\n").unwrap();
        std::fs::write(dir.join("b.bin"), [0u8, 1, 2]).unwrap();
        let mut ed = Editor::new(false, None);
        ed.open_with(&f, true, || Base::Untracked, Duration::ZERO);
        assert!(ed.tabs[0].loading && ed.active_path() == Some(f.as_path()));
        ed.goto_line(3);
        let start = Instant::now();
        while ed.poll() && start.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(5));
        }
        // Bản gốc tới sau chữ.
        std::thread::sleep(Duration::from_millis(20));
        ed.poll();
        assert_eq!(ed.tabs[0].view.buf.cur.line, 2);
        assert!(!ed.tabs[0].dirty());
        ed.open(&dir.join("b.bin"), true, || Base::None);
        assert!(ed.errors.is_empty() && ed.tabs.len() == 2);
        assert!(ed.tabs[1].hex.is_some() && !ed.tabs[1].dirty());
        ed.save_active().unwrap();
        assert_eq!(std::fs::read(dir.join("b.bin")).unwrap(), [0u8, 1, 2], "save does not overwrite");
        // So sánh với file nhị phân đang mở: báo lỗi, không so với nội dung trống.
        ed.open_compare(f.clone(), dir.join("b.bin"), "a ↔ b".into());
        assert_eq!((ed.tabs.len(), ed.errors.len()), (2, 1));
        // File trên đĩa thành chữ thì chuyển sang trình soạn.
        std::fs::write(dir.join("b.bin"), "text\n").unwrap();
        ed.reload_changed(&[dir.join("b.bin")]);
        assert!(ed.tabs[1].hex.is_none() && ed.tabs[1].view.buf.text() == "text\n" && !ed.tabs[1].dirty());
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Bấm một lần mở tab xem nhanh, bấm file khác thì thay nó; sửa hoặc mở hẳn thì gim.
    #[test]
    fn preview_tab_is_replaced_until_pinned() {
        let dir = temp_dir("preview");
        for n in ["a", "b", "c"] {
            std::fs::write(dir.join(n), n).unwrap();
        }
        let mut ed = Editor::new(false, None);
        ed.open(&dir.join("a"), false, || Base::None);
        ed.open(&dir.join("b"), false, || Base::None);
        assert_eq!(ed.tabs.len(), 1);
        assert!(ed.tabs[0].transient && ed.tabs[0].name() == "b");
        ed.tabs[0].view.buf.insert("x");
        ed.tabs[0].transient &= !ed.tabs[0].dirty();
        ed.open(&dir.join("c"), false, || Base::None);
        assert_eq!(ed.tabs.len(), 2, "edited preview tab is kept");
        // Mở hẳn file đang xem nhanh: gim lại, không mở tab thứ hai.
        ed.open(&dir.join("c"), true, || Base::None);
        assert_eq!(ed.tabs.len(), 2);
        assert!(!ed.tabs[1].transient);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// File đổi trên đĩa: nạp lại hoàn tác được; còn sửa dở thì hỏi, "Keep mine" lấy bản trên đĩa làm bản đã lưu.
    #[test]
    fn reload_from_disk_is_undoable() {
        let dir = temp_dir("reload");
        let f = dir.join("a.txt");
        std::fs::write(&f, "one\n").unwrap();
        let mut ed = Editor::new(false, None);
        ed.open(&f, true, || Base::None);
        std::fs::write(&f, "two\n").unwrap();
        assert!(ed.reload_changed(std::slice::from_ref(&f)).is_empty());
        assert_eq!(ed.tabs[0].view.buf.text(), "two\n");
        assert!(!ed.tabs[0].dirty());
        ed.tabs[0].view.buf.undo();
        assert_eq!(ed.tabs[0].view.buf.text(), "one\n");
        assert!(ed.tabs[0].dirty());
        std::fs::write(&f, "three\n").unwrap();
        assert_eq!(ed.reload_changed(std::slice::from_ref(&f)), vec!["a.txt".to_string()]);
        assert!(ed.tabs[0].conflict);
        // "Keep mine".
        let tab = &mut ed.tabs[0];
        tab.set_saved(std::fs::read_to_string(&f).unwrap());
        tab.conflict = false;
        assert!(tab.dirty() && tab.view.buf.text() == "one\n");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Cả app không cửa sổ: bấm file ở cây file (cột giữa ẩn) mở tab xem nhanh; tab markdown có xem trước; bản ở
    /// commit chỉ đọc; Ctrl+G ở đâu cũng mở ô đến dòng; Cmd+= phóng to mọi tab.
    /// Ảnh để soát: `BP_EDITOR_SNAP=/tmp/ed cargo test -p branchpad editor_features_ui` (ra ed-1.png … ed-4.png).
    #[test]
    fn editor_features_ui() {
        use cpui::{Context, Offscreen, Shortcut, Theme};
        let dir = temp_dir("ui");
        let run = |args: &[&str]| std::process::Command::new("git").arg("-C").arg(&dir).args(args).output().unwrap();
        run(&["init", "-q"]);
        let md = "# Ghi chú\n\nMột đoạn **đậm**, `code` và [liên kết](https://example.com).\n\n- mục một\n- mục hai\n\n| A | B |\n|---|---|\n| 1 | 2 |\n";
        std::fs::write(dir.join("README.md"), md).unwrap();
        std::fs::write(dir.join("a.rs"), "fn main() {\n    let x = 1;\n    let y = x;\n}\n").unwrap();
        run(&["add", "."]);
        run(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "init"]);
        std::fs::write(dir.join("a.rs"), "fn main() {\n    let x = 2;\n    let y = x;\n    println!(\"{x} {y}\");\n}\n").unwrap();
        std::fs::write(dir.join("new.txt"), "dòng mới\n").unwrap();
        let mut app = crate::workspace::Workspace::new(branchpad_core::Settings::default(), vec![dir.clone()]);
        let mut target = Offscreen::new(1440.0, 900.0, 1.0).unwrap();
        let mut ctx = Context::new(Theme::dark());
        ctx.set_keymap(crate::keymap());
        let frames = |ctx: &mut Context, app: &mut crate::workspace::Workspace, target: &mut Offscreen, n: usize| {
            for _ in 0..n {
                ctx.frame(target, app);
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        frames(&mut ctx, &mut app, &mut target, 2);
        let root = app.tabs[0].workdir().to_path_buf();
        let tab = &mut app.tabs[0];
        tab.switch_side(crate::repo::SideTab::Files);
        // Test khác chạy song song có thể bật BRANCHPAD_DEMO (mở sẵn README): đóng hết cho chắc.
        tab.editor.tabs.clear();
        tab.open_file(&root.join("README.md"), true);
        tab.open_file(&root.join("a.rs"), true);
        tab.tree_click(root.join("new.txt"), "new.txt".into(), 0);
        let head = String::from_utf8(run(&["rev-parse", "HEAD"]).stdout).unwrap().trim().to_string();
        tab.open_revision(&head, "a.rs");
        tab.compare_files(root.join("a.rs"), root.join("new.txt"));
        let titles: Vec<String> = tab.editor.tabs.iter().map(FileTab::title).collect();
        assert_eq!(titles, ["README.md", "a.rs", "new.txt", format!("a.rs @ {}", &head[..7]).as_str(), "a.rs ↔ new.txt"]);
        assert!(tab.editor.tabs[2].transient, "single click with the center hidden opens a preview tab");
        assert!(tab.editor.tabs[0].preview, "markdown preview on");
        let snap = |target: &mut Offscreen, n: u32| {
            if let Ok(out) = std::env::var("BP_EDITOR_SNAP") {
                let s = target.snapshot();
                branchpad_chat::snapshot::write_png(Path::new(&format!("{out}-{n}.png")), s.width, s.height, &s.pixels).unwrap();
            }
        };
        app.tabs[0].editor.activate(0);
        frames(&mut ctx, &mut app, &mut target, 4);
        snap(&mut target, 1);
        // Cmd+Shift+V trong trình soạn markdown: tắt xem trước, không dán (cửa sổ thật gửi kèm chữ dán).
        assert!(app.tabs[0].editor.tabs[0].view.focus);
        ctx.input.shortcuts.push(Shortcut::parse("mod-shift-v").unwrap());
        ctx.input.text = "PASTE".into();
        frames(&mut ctx, &mut app, &mut target, 1);
        ctx.input.shortcuts.clear();
        ctx.input.text.clear();
        frames(&mut ctx, &mut app, &mut target, 1);
        let readme = &app.tabs[0].editor.tabs[0];
        assert!(!readme.preview && !readme.dirty(), "Cmd+Shift+V toggles the preview without pasting");
        // a.rs: tìm "x" (đếm "k of N"), vạch dòng sửa / thêm ở lề và thước bên phải.
        app.tabs[0].editor.activate(1);
        let mut f = crate::code::Find::default();
        f.query = "x".into();
        app.tabs[0].editor.tabs[1].view.find = Some(f);
        frames(&mut ctx, &mut app, &mut target, 6);
        assert!(app.tabs[0].editor.tabs[1].view.focus, "activating a tab focuses the editor");
        // Ctrl+G và Cmd+=: phím của cả app, chạy cả khi trình soạn có focus.
        ctx.input.shortcuts.push(Shortcut::parse("ctrl-g").unwrap());
        ctx.input.shortcuts.push(Shortcut::parse("mod-=").unwrap());
        frames(&mut ctx, &mut app, &mut target, 1);
        ctx.input.shortcuts.clear();
        frames(&mut ctx, &mut app, &mut target, 2);
        assert!(app.tabs[0].editor.tabs[1].view.goto.is_some(), "Ctrl+G opens the go-to-line bar");
        assert!(app.tabs[0].editor.tabs.iter().all(|t| t.view.font_size == 15.0), "zoom applies to every tab");
        snap(&mut target, 2);
        ctx.input.shortcuts.push(Shortcut::parse("mod-0").unwrap());
        frames(&mut ctx, &mut app, &mut target, 1);
        ctx.input.shortcuts.clear();
        assert_eq!(crate::code::editor_font(), 14.0);
        app.tabs[0].editor.activate(3);
        frames(&mut ctx, &mut app, &mut target, 3);
        assert!(app.tabs[0].editor.tabs[3].view.read_only);
        snap(&mut target, 3);
        app.tabs[0].editor.activate(4);
        frames(&mut ctx, &mut app, &mut target, 3);
        snap(&mut target, 4);
        // Menu chuột phải trong trình soạn.
        app.tabs[0].editor.activate(2);
        frames(&mut ctx, &mut app, &mut target, 3);
        let r = app.tabs[0].editor.tabs[2].view.view_rect;
        ctx.input.pointer = Some((r.x + 120.0, r.y + 10.0));
        ctx.input.secondary = true;
        frames(&mut ctx, &mut app, &mut target, 1);
        ctx.input.secondary = false;
        frames(&mut ctx, &mut app, &mut target, 2);
        snap(&mut target, 5);
        // Kéo tab README (đầu tiên) thả lên tab thứ tư: đổi chỗ.
        ctx.input.push_key(cpui::Key::Escape);
        frames(&mut ctx, &mut app, &mut target, 2);
        let y = r.y - 18.0;
        let tab_x = |app: &crate::workspace::Workspace, i: usize| {
            let ed = &app.tabs[0].editor;
            r.x + ed.tabs[..i].iter().map(|t| 12.0 + 16.0 + 8.0 + t.title().chars().count() as f32 * 7.0 + 42.0).sum::<f32>() + 30.0
        };
        let to = tab_x(&app, 3);
        for (x, pressed, down, released) in [(r.x + 30.0, true, true, false), (r.x + 50.0, false, true, false), (to, false, true, false), (to, false, true, false), (to, false, false, true)] {
            ctx.input.pointer = Some((x, y));
            (ctx.input.pressed, ctx.input.down, ctx.input.released) = (pressed, down, released);
            frames(&mut ctx, &mut app, &mut target, 1);
        }
        ctx.input.released = false;
        frames(&mut ctx, &mut app, &mut target, 1);
        let titles: Vec<String> = app.tabs[0].editor.tabs.iter().map(FileTab::title).collect();
        assert_eq!(titles[3], "README.md", "dragged tab moved: {titles:?}");
        // Tab bản ở commit / so sánh không được mở lại khi bật app.
        let saved = app.tabs[0].saved_state().open_files;
        assert_eq!(saved.len(), 3);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Tab bản ở commit (chỉ đọc) và tab so sánh: không lưu, không mở lại khi bật app, kéo đổi chỗ giữ tab chọn.
    #[test]
    fn revision_compare_and_move() {
        let dir = temp_dir("rev");
        let (a, b) = (dir.join("a.rs"), dir.join("b.rs"));
        std::fs::write(&a, "x\ny\n").unwrap();
        std::fs::write(&b, "x\nz\n").unwrap();
        let mut ed = Editor::new(false, None);
        ed.open(&a, true, || Base::None);
        ed.open_revision(a.clone(), "0123456789abcdef".into(), || Ok(b"old\n".to_vec()));
        let rev = &ed.tabs[1];
        assert_eq!(rev.title(), "a.rs @ 0123456");
        assert!(rev.view.read_only && !rev.restorable() && rev.view.buf.text() == "old\n");
        // Sửa bản trên đĩa chưa lưu: so sánh dùng bản đang soạn.
        ed.tabs[0].view.buf.insert("q");
        ed.open_compare(a.clone(), b.clone(), "a.rs ↔ b.rs".into());
        let cmp = &ed.tabs[2];
        let lines = &cmp.compare.as_ref().unwrap().1;
        assert_eq!(lines.iter().filter(|l| l.kind != CompareKind::Same).count(), 4);
        assert!(lines[0].text.starts_with("qx"));
        assert_eq!(ed.active, 2);
        ed.move_tab(2, 0);
        assert_eq!(ed.active, 0);
        assert_eq!(ed.tabs.iter().map(FileTab::title).collect::<Vec<_>>(), ["a.rs ↔ b.rs", "a.rs", "a.rs @ 0123456"]);
        std::fs::remove_dir_all(&dir).ok();
    }
}
