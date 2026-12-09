# Plan chạy Branchpad trên Ubuntu

## Mục tiêu

`cargo run -p branchpad -- .` trên Ubuntu 24.04 (Wayland là phiên chính người dùng dùng, X11 thử thêm) mở cửa sổ, vẽ đủ giao diện như bản macOS và dùng
được các việc hằng ngày (xem / stage / commit, pull / push, soạn file, panel AI). Đo bằng: CI có job Ubuntu build +
`cargo test --workspace` xanh, và bảng thử tay ở GĐ6 đạt hết.

## Hiện trạng (đã đọc code, 2026-12-09)

- CPUI (`vendor/cpui`) đã có sẵn nền Linux: cửa sổ winit, clipboard X11, hộp chọn file qua portal, sáng/tối qua
  portal / xsettings. Các bản vá `[Branchpad]` (xem `vendor/cpui/BRANCHPAD.md`) phần lớn không phụ thuộc hệ điều
  hành; giới hạn 60 FPS ngoài macOS đã đi qua nhánh hẹn giờ chung trong `src/app/view.rs`. Thanh menu và "Open
  With" chỉ có trên macOS, trên Linux là hàm rỗng (không lỗi).
- `core` đã chọn `notify` không FSEvents ngoài macOS; "mở trình quản lý file" đã có nhánh `xdg-open`.
- `agent`: lưu token Claude chỉ có trên macOS (Keychain), Linux trả lỗi "Unsupported".
- Chưa từng build trên Linux: CI (`.github/workflows/build.yml`) chỉ có macOS; máy agent hiện không có `cargo` nên
  chưa build thử được.
- Chỗ app còn ngầm định macOS:
  - Thanh tab repo luôn chừa 78px cho nút cửa sổ macOS (`crates/app/src/workspace.rs`), trên Linux cửa sổ dùng
    thanh tiêu đề hệ thống nên chỗ đó thành khoảng trống.
  - Phím: `mod` = Ctrl trên Linux, nên các phím kiểu macOS trong trình soạn (Ctrl+A/E/K/D/H ở `crates/app/src/code.rs`)
    giành mất Ctrl+A chọn hết, Ctrl+D…; chữ hiện phím tắt trên giao diện viết cứng `⌘ ⌥ ⇧` (~28 chỗ trong
    `crates/app/src`, `crates/app/locales`, `crates/chat-cpui/src`).
  - Font chữ đều mặc định "Menlo", danh sách chọn có "SF Mono" (`crates/core/src/settings.rs`, `crates/app/src/style.rs`).
  - Mở link trong xem trước markdown gọi lệnh `open` (`crates/app/src/editor.rs`).
  - Log panic ghi vào `~/Library/Logs/Branchpad` (`crates/app/src/main.rs`).
  - Chữ "Reveal in Finder", "Stored securely in macOS Keychain" và mục token trong Cài đặt.

## Đã làm (2026-12-09)

- GĐ1: job `linux` (ubuntu-24.04) trong CI build + `cargo test --workspace` + chụp ảnh giao diện; 5 test panel AI
  hỏng vì máy CI không cài `claude` (hiện màn "thiếu CLI") nay không phụ thuộc máy. README có mục Ubuntu.
- GĐ2: thanh tab repo chỉ chừa 78px trên macOS; log panic Linux ở `~/.local/state/branchpad/panic.log`.
- GĐ3: Ctrl+A/E/K/D/H kiểu macOS chỉ bật trên macOS; Linux Ctrl+⌫ / Ctrl+Delete xoá theo từ; chữ phím tắt lấy
  từ một hàm chung trong `i18n.rs` (macOS `⌘P`, Linux `Ctrl+P`).
- GĐ4: mở link qua hàm chung trong `core` (Linux `xdg-open`); ẩn mục token Keychain và "SF Mono" trên Linux;
  "Show in Files". Không cần sửa: font mặc định đã là font chữ đều của hệ thống qua CPUI (giá trị "Menlo" lạ thì rơi
  về đó), dò CLI đã có `~/.local/bin`, `~/.npm-global/bin`, nvm, fnm.
- GĐ5: `scripts/release-linux.sh` (+ `--install` vào `~/.local`), `scripts/linux/branchpad.desktop`; CI tải
  `branchpad-linux-x86_64`.
- Còn lại: GĐ6 (người dùng thử tay trên Wayland).

## Ràng buộc chung

- Bản macOS chạy y như cũ: mọi chỗ sửa tách theo hệ điều hành, không đổi hành vi / phím / giao diện trên macOS.
- Sửa ít nhất có thể, dùng lại nền Linux sẵn có của CPUI và các helper trong `core`; không thêm thư viện giao diện mới.
- Sửa trong `vendor/cpui` thì ghi chú `[Branchpad]` và thêm dòng vào `vendor/cpui/BRANCHPAD.md`.
- Không polling (theo dõi file vẫn bằng `notify`, Linux dùng inotify).

## Không làm

- Không làm thanh menu kiểu GNOME / menu toàn cục, không vẽ nút cửa sổ tự làm (dùng thanh tiêu đề hệ thống).
- Không lưu token Claude vào keyring Linux (Secret Service): Linux ẩn mục token, CLI dùng đăng nhập sẵn của nó.
- Không làm gói `.deb` / Snap / Flatpak, không ký gói; chỉ file nén chạy được + file `.desktop`.
- Không làm Windows, không đổi bố cục hay tính năng.

## Các giai đoạn

### GĐ1 – Build và test được trên Ubuntu

**Việc làm.**
- Thêm job `ubuntu-latest` vào `.github/workflows/build.yml`: cài gói hệ thống cần cho winit / x11 / font (ghi rõ
  danh sách gói), chạy `cargo build -p branchpad` và `cargo test --workspace`.
- Sửa mọi lỗi biên dịch / cảnh báo thành lỗi chỉ xuất hiện trên Linux (code chỉ có trên macOS mà thiếu `cfg`, test
  giả định đường dẫn macOS như `/opt/homebrew`, `Library/…`).
- README: thêm mục "Build và chạy (Ubuntu)" với lệnh `apt install …` và lệnh chạy.

**Cách kiểm tra.** Job Ubuntu trên CI xanh (build + test). Job macOS vẫn xanh.
`cargo run -p branchpad -- --snapshot /tmp/bp.png` trên Ubuntu ra ảnh giao diện đầy đủ như ảnh chụp trên macOS.

### GĐ2 – Cửa sổ và thanh trên

**Việc làm.**
- Thanh tab repo chỉ chừa chỗ nút cửa sổ khi hệ điều hành có (macOS); Linux lấy theo khoảng chừa CPUI báo (bằng 0).
- Kiểm tra sáng / tối theo hệ thống chạy qua portal của CPUI; Cài đặt vẫn mở bằng phím tắt (không có menu app).
- Log panic trên Linux ghi vào `~/.local/state/branchpad/panic.log` (theo `XDG_STATE_HOME` nếu có).

**Cách kiểm tra.** Ảnh `--snapshot` trên Linux: tab repo đầu tiên sát mép trái, không có khoảng trống 78px. Trên
macOS ảnh giữ nguyên như trước. Gây panic thử (môi trường dev) thì file log Linux có dòng mới.

### GĐ3 – Phím tắt kiểu Linux

**Việc làm.**
- Các phím kiểu ô nhập macOS trong trình soạn (Ctrl+A/E đầu/cuối dòng, Ctrl+K/D/H xoá) chỉ bật trên macOS; trên Linux
  Ctrl+A là chọn hết như mọi trình soạn khác. Rà các chỗ đọc thẳng phím Cmd / Ctrl trong `code.rs`, `editor.rs`,
  `chat-cpui` để Linux dùng Ctrl đúng vai Cmd, không trùng phím.
- Chữ hiện phím tắt trên giao diện (gợi ý, nhãn menu chuột phải, ô "QUICK OPEN FILE (⌘P)"…) lấy từ một chỗ chung:
  macOS hiện `⌘ ⌥ ⇧`, Linux hiện `Ctrl+ Alt+ Shift+`.

**Cách kiểm tra.** Unit test phím của trình soạn có thêm ca Linux: Ctrl+A chọn hết, Ctrl+K không xoá dòng; ca macOS
giữ nguyên. Ảnh `--snapshot` Linux không còn ký hiệu `⌘`. `git grep '⌘'` chỉ còn ở chỗ chung và comment.

### GĐ4 – Font, mở link, chữ riêng macOS

**Việc làm.**
- Font chữ đều mặc định trên Linux là "DejaVu Sans Mono" (có sẵn trên Ubuntu); danh sách chọn font bỏ "SF Mono" trên
  Linux. Cài đặt cũ đang lưu "Menlo" / "SF Mono" mà máy không có thì rơi về mặc định, không vẽ ô vuông.
- Mở link http(s) / mailto trong xem trước markdown: dùng chung lệnh mở theo hệ điều hành (macOS `open`, Linux
  `xdg-open`), đặt cạnh helper mở trình quản lý file sẵn có trong `core`.
- Chữ: "Reveal in Finder" → "Show in Files" trên Linux; mục token Claude trong Cài đặt ẩn trên Linux (Keychain chỉ có
  trên macOS).
- Dò CLI AI (`crates/agent/src/binary.rs`): thêm các chỗ hay cài trên Linux (`~/.local/bin`, `~/.npm-global/bin`,
  `~/.nvm/…`) để app mở từ launcher vẫn thấy `claude` / `codex`.

**Cách kiểm tra.** Unit test: font không có trên máy → dùng mặc định; dò CLI thấy file trong `~/.local/bin` giả lập.
Ảnh `--snapshot` Linux: trình soạn vẽ bằng DejaVu Sans Mono, Cài đặt không có mục token, menu chuột phải file ghi
"Show in Files".

### GĐ5 – Đóng gói Linux

**Việc làm.**
- `scripts/release-linux.sh`: build release, gói `branchpad` + `branchpad.desktop` + icon PNG (từ `assets/icon`)
  thành `target/release/bundle/branchpad-linux-<arch>.tar.gz`; tuỳ chọn `--install` chép vào `~/.local/bin` và
  `~/.local/share/applications`.
- Job Ubuntu trên CI tải file nén lên artifact như job macOS.

**Cách kiểm tra.** Chạy script trên Ubuntu ra file nén; giải nén và chạy được. CI có artifact `branchpad-linux-x86_64`.

### GĐ6 – 👤 Người làm: thử tay trên Ubuntu 24.04

**Việc làm.** Cài bản ở GĐ5 trên máy Ubuntu thật, thử cả phiên X11 và Wayland:
- Mở repo từ dòng lệnh và từ launcher; đổi tab repo; kéo cột.
- Sửa file ngoài app → hiện ở Thay đổi trong 1 giây; stage, commit, pull / push qua ssh-agent.
- Soạn file: gõ tiếng Việt (IBus), Ctrl+C / Ctrl+V với app khác, Ctrl+S, Ctrl+P, Ctrl+Shift+F.
- Hộp chọn thư mục (Ctrl+O), kéo thả file vào cửa sổ, "Show in Files", mở link markdown.
- Panel AI với `claude` cài ở `~/.local/bin`; sáng / tối đổi theo hệ thống; màn HiDPI (scale 2×, 1.25×).

**Cách kiểm tra.** Mọi mục trên chạy được; mục nào lỗi thì ghi lại (X11 hay Wayland, ảnh chụp) để mở việc sửa.

## Rủi ro / câu hỏi còn mở

- Chưa build thử trên Linux lần nào: GĐ1 có thể lộ thêm lỗi biên dịch trong `vendor/cpui` hoặc phụ thuộc hệ thống.
- Gõ tiếng Việt qua IBus / Fcitx (IME) trên Wayland phụ thuộc winit; nếu lỗi thì tách thành việc riêng.
- Clipboard trên Wayland đi qua XWayland (theo CPUI); máy không có XWayland thì không chép / dán được.
- Kéo thả file vào cửa sổ trên Wayland: winit chưa hỗ trợ đầy đủ, có thể chỉ chạy trên X11.
