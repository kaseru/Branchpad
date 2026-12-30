# Branchpad

App macOS gốc, nhẹ, viết bằng Rust: git làm trên máy (không cần tài khoản) như Fork, kèm trình soạn file gọn như VSCode.

## Cấu trúc

| Crate | Việc |
|---|---|
| `crates/git` (`branchpad-git`) | Gọi lệnh `git` có sẵn trên máy, đọc kết quả: status, log, đồ thị nhánh, diff + stage theo đoạn, nhánh/remote/tag, stash, worktree, merge/rebase/cherry-pick/revert/reset, patch, rebase tương tác, xung đột, blame, grep. Chỉ dùng thư viện chuẩn, có unit test. |
| `crates/core` (`branchpad-core`) | Không phụ thuộc giao diện: cây file tải dần (file trong .gitignore hiện mờ), theo dõi file bằng FSEvents (không polling), tìm file mờ (Cmd+P), đánh dấu dòng thêm/sửa/xoá, chú thích dòng, lưu cài đặt. |
| `crates/agent` (`branchpad-agent`) | Chạy Claude Code CLI / Codex CLI không tương tác trong repo, đọc sự kiện JSON theo dòng (không polling), dừng được cả nhóm tiến trình. Chỉ dùng thư viện chuẩn + serde_json, có unit test. |
| `crates/app` (`branchpad`) | Giao diện CPUI (vẽ bằng CPU, bản vá ở `vendor/cpui`): tab repo, cột trái (Files · Thay đổi · Git), giữa (đồ thị + danh sách commit, dưới là chi tiết/diff), phải (trình soạn nhiều tab). Trình soạn tự viết, tô màu bằng tree-sitter. |
| `crates/chat-cpui` (`branchpad-chat`) | Panel AI (khung chat) dùng trong app; chạy riêng được để thử (`cargo run -p branchpad-chat -- .`). |

## Build và chạy (macOS)

Cần Rust stable và Xcode Command Line Tools:

```sh
cargo test --workspace                           # unit test + test giao diện chạy không cần màn hình
cargo run -p branchpad -- .                      # chạy thử, mở repo hiện tại
cargo build --release -p branchpad               # bản release
scripts/release-macos.sh                         # build release, thay /Applications/Branchpad.app rồi mở lại
scripts/release-macos.sh --no-install            # chỉ đóng gói ra target/release/bundle/Branchpad.app
```

Mở từ dòng lệnh: `ln -s /Applications/Branchpad.app/Contents/MacOS/branchpad /usr/local/bin/branchpad`, rồi `branchpad .`
(app tự tách khỏi terminal; đặt `BRANCHPAD_FOREGROUND=1` để chạy ngay trong terminal và xem log).

Git: app dùng `git` của Homebrew nếu có, không thì `/usr/bin/git`; ép đường dẫn khác bằng `BRANCHPAD_GIT`.
SSH chạy với `BatchMode=yes` (trừ khi bạn tự đặt `core.sshCommand`/`GIT_SSH_COMMAND`), nên dùng key trong ssh-agent/keychain và không bao giờ hỏi mật khẩu.

## Build và chạy (Ubuntu)

Cần Rust stable và vài gói hệ thống (Ubuntu 24.04, chạy được cả Wayland lẫn X11):

```sh
sudo apt install build-essential pkg-config libwayland-dev libxkbcommon-dev git
cargo run -p branchpad -- .                      # chạy thử, mở repo hiện tại
scripts/release-linux.sh                         # build release, đóng gói rồi cài vào ~/.local (lệnh `branchpad`, mục trong danh sách ứng dụng)
scripts/release-linux.sh --no-install            # chỉ đóng gói target/release/bundle/branchpad-linux-<arch>.tar.gz
```

Trên Linux phím Cmd ở bảng dưới là Ctrl. Log panic: `~/.local/state/branchpad/panic.log`.
Chép / dán đi qua XWayland (Ubuntu có sẵn).

## Phím tắt

| Phím | Việc |
|---|---|
| Cmd+O / Cmd+Shift+W | Mở / đóng repo |
| Cmd+Shift+O | Clone repo từ URL (chạy nền, xong thì mở thành tab) |
| Cmd+Alt+← / → | Repo trước / sau |
| Cmd+P | Mở file nhanh |
| Cmd+N | File mới chưa đặt tên (hoặc bấm đúp chỗ trống trên thanh tab file); Cmd+S lần đầu mới hỏi nơi lưu |
| Cmd+Shift+F | Tìm chữ trong cả thư mục |
| F2 | Đổi tên file / thư mục đang chọn ở cây file |
| Cmd+S / Cmd+W | Lưu / đóng tab file |
| Cmd+/ | Bật/tắt chú thích dòng |
| Ctrl+G | Đến dòng |
| Cmd+Enter | Commit |
| Cmd+R | Tải lại |
| Cmd+Shift+P / Cmd+Shift+U | Pull / Push |
| Cmd+Alt+F | Fetch |
| Cmd+Alt+S | Stash thay đổi |
| Cmd+B | Nhánh mới |
| Cmd+1 / 2 / 3 | Tab Files / Thay đổi / Git |
| Cmd+4 | Hiện/ẩn panel AI (cột phải, cạnh trình soạn) |
| Cmd+Shift+A / Cmd+Shift+Z | Stage hết / Bỏ stage hết |
| Cmd+Alt+B | Hiện/ẩn trình soạn |
| Cmd+Alt+H | Hiện/ẩn cột lịch sử + chi tiết (mặc định ẩn ở tab Files) |
| Cmd+, | Cài đặt & chọn giao diện / chỉnh font |
| Esc | Đóng hộp nổi |

Trong tab Thay đổi (khi không gõ ở ô nhập): ↑/↓ chuyển file, Cmd+A chọn hết, Cmd+click chọn thêm, Shift+click chọn dải, Space stage/bỏ stage file đã chọn, Backspace/Delete bỏ thay đổi file đã chọn (có hỏi xác nhận); Cmd+Backspace làm việc này ở bất cứ đâu trong repo; chuột phải file có Stage/Bỏ stage/Discard.

## AI (Claude Code / Codex / Antigravity)

Panel **AI** ở cột phải, bên phải trình soạn (nút **AI** ở góc phải thanh tab của trình soạn, hoặc Cmd+4) giao việc cho `claude`, `codex` hoặc `agy` (Antigravity) đã cài và đăng nhập sẵn trên máy (app không lưu API key).
Gõ yêu cầu, Enter để chạy (Shift+Enter xuống dòng): panel hiện AI đang đọc/sửa file nào, chạy lệnh gì; bấm file đã sửa để xem diff rồi stage/commit hoặc discard. Mặc định AI sửa thẳng thư mục đang làm. Bật "Chạy trong worktree mới" trong Cài đặt thì mỗi phiên mới làm trên nhánh `ai/…` ở `<repo>-worktrees/`; nút **Mở worktree** mở nó thành tab repo để review và commit.
Đính kèm ảnh: nút ảnh ở ô nhập, dán ảnh (⌘V) hoặc kéo thả ảnh vào khung nhập; ảnh hiện thu nhỏ trong tin nhắn (bấm để mở), CLI đọc ảnh theo đường dẫn (Codex nhận qua `-i`). Thanh phiên hiện hạn mức gói (Claude Code: `claude -p /usage` hoặc header hạn mức khi dùng token; Antigravity: `agy -p /quota`), bấm để lấy lại. Dưới ô nhập chọn model và mức suy luận (effort) cho từng phiên. Mỗi phiên là một tab trong panel, được lưu sau mỗi lượt (`<thư mục cài đặt>/Branchpad/agent-history/`); nút lịch sử mở lại phiên cũ để xem và hỏi tiếp (icon cho biết Claude hay Codex); **+** mở phiên mới, **Hỏi tiếp** chạy tiếp cùng phiên, **Dừng** hoặc đóng tab phiên tắt hẳn CLI (đóng tab repo cũng vậy).
App tự tìm CLI ở `~/.local/bin`, `/opt/homebrew/bin`, `/usr/local/bin`, thư mục npm/bun…; ép đường dẫn bằng `BRANCHPAD_CLAUDE` / `BRANCHPAD_CODEX` / `BRANCHPAD_AGY`.
Cài đặt → AI có ô dán `CLAUDE_CODE_OAUTH_TOKEN` (tạo bằng `claude setup-token`): token lưu trong Keychain của macOS, app tự truyền cho `claude` mỗi lần chạy; để trống thì `claude` dùng đăng nhập sẵn của nó.
Claude chạy với `--permission-mode acceptEdits`; đọc file và tra web không hỏi; sửa file trong repo và các worktree khác của repo không hỏi, sửa ngoài repo thì hỏi. Khi cần quyền khác (chạy lệnh…) Claude hỏi ngay trong khung chat (Cho phép / Luôn cho phép trong phiên / Từ chối) qua `--permission-prompt-tool stdio`. Bật "cho chạy lệnh" trong Cài đặt thì không hỏi lệnh shell nữa. Codex và Antigravity chưa hỏi được trong chat.
Chi tiết: Claude chạy với `--permission-mode acceptEdits`; Codex chạy trong sandbox `workspace-write` (chỉ ghi trong repo, chặn mạng); Antigravity chạy `agy -p … --output-format stream-json --mode accept-edits` (bật "cho chạy lệnh" thì dùng `--dangerously-skip-permissions`).

Trình soạn: hoàn tác/làm lại (Cmd+Z, Cmd+Shift+Z), tìm trong file (Cmd+F), đến dòng, tự xuống dòng.

App chuyển từ GPUI sang CPUI; vài tính năng của bản GPUI cũ chưa làm lại (xem danh sách còn thiếu trong `plans/CPUI_MIGRATION_PLAN.md`). Cài đặt của app lưu ở `settings-cpui.json` trong thư mục cài đặt.
