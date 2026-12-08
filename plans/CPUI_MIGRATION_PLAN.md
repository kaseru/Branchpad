# Plan chuyển giao diện Branchpad từ GPUI sang CPUI

## Mục tiêu

Branchpad chạy hoàn toàn bằng CPUI, đủ tính năng như bản GPUI hiện tại (xem `plans/BRANCHPAD_PLAN.md`), rồi bỏ GPUI.
Đo bằng: dùng hằng ngày không thiếu tính năng nào so với bản GPUI; bộ nhớ thực lúc rảnh với một repo thấp hơn bản GPUI
(bản GPUI đang khoảng 50–60 MB); gõ và AI trả lời không tốn CPU hơn bản GPUI (kịch bản đo `BRANCHPAD_BENCH` đã có).

## Ràng buộc chung

- Bản GPUI vẫn là bản dùng hằng ngày cho tới giai đoạn cuối. Bản CPUI là binary riêng `branchpad-cpui` (crate
  `crates/app-cpui`), không nằm trong `default-members`, không thay `/Applications/Branchpad.app`.
- Bản CPUI chỉ đọc `settings.json` của Branchpad, không ghi đè (hai bản chạy cùng lúc không giẫm cài đặt của nhau).
  Lịch sử phiên AI dùng chung định dạng nên được ghi.
- Dùng lại nguyên các crate `git`, `core`, `agent` và chuỗi giao diện trong `crates/app/locales`. Chỉ sửa chúng khi
  cần một hàm mới không dính giao diện.
- Ghim chính xác phiên bản CPUI. Nâng phiên bản là một việc riêng (CPUI còn ở 0.1.x, API đổi giữa các bản).
- Làm trên nhánh `try/cpui-chat` (worktree `../Branchpad-cpui-chat`). Theo AGENTS.md, chỉ đưa lên `main` khi
  người dùng đồng ý.

## Không làm

- Không sửa giao diện bản GPUI, trừ phần đo hiệu năng đã có.
- Không đổi tính năng hay bố cục. Bản CPUI làm lại đúng như bản GPUI. Chỉnh giao diện để sau, khi đã đủ tính năng.
- Không làm Windows / Linux / điện thoại, dù CPUI chạy được trên đó.
- Không viết LSP, gợi ý code hay bất cứ thứ gì bản GPUI chưa có.

## Các giai đoạn

### GĐ1 – Khung app

**Việc làm.** Cửa sổ chính với mỗi repo một tab, mở từ dòng lệnh (`branchpad-cpui .`) và mở lại các repo trong cài
đặt. Bố cục ba cột kéo rộng/hẹp được: trái (Files · Thay đổi · Git), giữa (lịch sử + chi tiết), phải (trình soạn +
panel AI). Thanh trên có nhánh hiện tại, số commit đi trước/đi sau, Fetch / Pull / Push, lỗi git hiện thành thông
báo. Sáng/tối theo hệ thống. Chữ trên giao diện lấy từ `crates/app/locales`.

**Cách kiểm tra.** `cargo run --release -p branchpad-cpui -- <repo>` mở đúng repo. Đổi tab repo được. Kéo cột được.
Fetch trên repo có remote thì không báo lỗi.

### GĐ2 – Cột trái

**Việc làm.**
- Thay đổi: danh sách staged / unstaged / untracked / xung đột. Stage / bỏ stage / bỏ thay đổi theo file (bỏ thay
  đổi có hỏi lại). Ô commit, Cmd+Enter để commit, sửa commit cuối (amend). Bấm file thì xem diff ở cột giữa.
- Files: cây file tải dần, ẩn file trong `.gitignore`, tô màu file đã đổi. Bấm đúp mở ở trình soạn.
- Git: nhánh local / remote, tag, stash. Bấm đúp nhánh để checkout.
- Tự cập nhật khi file đổi (watcher của `core`, không polling).

**Cách kiểm tra.** Sửa một file trong repo thì file đó hiện ở Thay đổi trong vòng 1 giây. Stage, commit được. Commit
mới hiện ở lịch sử. Checkout nhánh khác thì thanh trên đổi theo.

### GĐ3 – Cột giữa: lịch sử và diff

**Việc làm.** Danh sách commit tải dần, chỉ dựng dòng đang hiện, có đồ thị nhánh bên trái và nhãn ref. Ô tìm commit
theo message / tác giả / hash. Chọn commit thì phần dưới hiện thông tin commit, danh sách file và diff tô màu
thêm/xoá có số dòng. Diff file đang làm (từ tab Thay đổi), có stage / bỏ stage theo đoạn.

**Cách kiểm tra.** Mở repo Branchpad, cuộn hết lịch sử không giật. Đồ thị khớp với `git log --graph`. Stage một đoạn
thì `git diff --cached` chỉ có đoạn đó.

### GĐ4 – Panel AI

**Việc làm.** Đưa khung chat của bản thử `crates/chat-cpui` vào cột phải. Cmd+4 ẩn/hiện. Mở lại các phiên đang mở
của repo. File AI sửa hiện ở tab Thay đổi nhờ watcher.

**Cách kiểm tra.** Gửi một câu cho Claude Haiku trong repo tạm, câu trả lời hiện ra. Chat dài vẫn gõ mượt (kịch bản
đo `typing`, `stream`).

### GĐ5a – Trình soạn tạm bằng ô nhập nhiều dòng của CPUI

**Việc làm.** Mở nhiều tab file, sửa, Cmd+S lưu, chấm báo chưa lưu, hỏi trước khi đóng tab chưa lưu. Chữ đơn cách,
chưa tô màu, chưa có số dòng. File lớn hơn 1 MB hoặc file nhị phân thì chỉ báo, không mở.

**Cách kiểm tra.** Mở, sửa, lưu một file; `git diff` thấy đúng thay đổi.

### GĐ5b – Trình soạn thật

**Việc làm.** Tự viết bộ soạn trên vùng vẽ riêng của CPUI (có sẵn đo chữ cho editor): số dòng, tô màu bằng
tree-sitter (cùng danh sách ngôn ngữ như bản GPUI), tìm/thay trong file, đến dòng (Ctrl+G), bật/tắt chú thích
(Cmd+/), thụt lề tự động, gập code, lề trái đánh dấu dòng thêm/sửa/xoá so với git, tự tải lại khi file đổi từ app
khác. Mở file 10.000 dòng vẫn cuộn mượt.

**Cách kiểm tra.** Mở `crates/app/src/repo_view/agent.rs` (khoảng 3.000 dòng): tô màu đúng, cuộn hết file không
giật, gõ không trễ. Đo tô màu: `cargo test --release -p branchpad-cpui highlight_speed -- --ignored --nocapture`.

### GĐ6 – Các phần còn lại

**Việc làm.** Cmd+P mở file nhanh. Cmd+Shift+F tìm chữ trong cả thư mục. Menu chuột phải commit (checkout, tạo
nhánh/tag, cherry-pick, revert, reset, tạo patch, copy hash). Merge, rebase, rebase tương tác, xử lý xung đột,
blame, lịch sử từng file, worktree, màn Cài đặt, đủ phím tắt như README.

**Cách kiểm tra.** Đi hết bảng phím tắt trong README trên bản CPUI, phím nào cũng chạy.

### GĐ7 – 👤 Người làm: dùng thử và đo trên máy Retina

**Việc làm.** Dùng bản CPUI hằng ngày ít nhất một tuần, ghi lại chỗ thiếu hoặc lỗi. Chạy các kịch bản
`BRANCHPAD_BENCH` của cả hai bản trên một MacBook Retina.

**Cách kiểm tra.** Danh sách lỗi đã sửa hết. Khi cuộn trên máy Retina, bản CPUI không tốn CPU quá 1,5 lần bản GPUI.

### GĐ8 – Đổi hẳn

**Việc làm.** Bản CPUI thành binary `branchpad` và `Branchpad.app`, `scripts/release-macos.sh` build bản này. Xoá
crate app GPUI, `vendor/gpui`, `vendor/gpui-component`, bản thử `crates/chat-cpui` và phần đo trong bản GPUI.

**Cách kiểm tra.** `scripts/release-macos.sh` cài và mở được app. Cài đặt cũ vẫn đọc được.

## Rủi ro / câu hỏi còn mở

- Trình soạn (GĐ5b) là phần nặng nhất, khoảng một nửa khối lượng. Nếu không đạt độ mượt thì dừng ở GĐ5a và cân nhắc
  lại việc đổi.
- Trên máy Retina, khi cuộn CPUI có thể tốn CPU hơn GPUI (đo trên máy 1× thì ngang nhau). GĐ7 sẽ trả lời.
- CPUI mới ra, gần như một người viết. Nếu dự án dừng thì phải tự giữ bản vá như đang làm với GPUI.
- CPUI 0.1.4 chưa có cách bắt phím trước ô nhập (`take_key` mới ở bản chưa phát hành), và trả kích thước 0 cho chính
  vùng cuộn. Cả hai đã có cách vòng trong bản thử.

## Đã làm

- Bản thử khung chat `crates/chat-cpui` (nay là thư viện, dùng làm panel AI), ảo hoá chat dài, kịch bản đo chung
  `BRANCHPAD_BENCH`.
- GĐ1, bản đầu: `crates/app-cpui` (binary `branchpad-cpui`). Có tab repo, mở bằng Cmd+O / dòng lệnh / cài đặt, bố
  cục bốn cột kéo được (cột sau luôn còn chỗ), thanh trên có Fetch / Pull / Push chạy nền, thông báo lỗi, phím tắt
  như README. Đóng gói: `scripts/bundle-cpui-macos.sh` ra `target/release/Branchpad CPUI.app` (không cài vào
  /Applications).
- GĐ2, bản đầu: Thay đổi (stage / bỏ stage / bỏ thay đổi theo file có hỏi lại, stage tất cả, commit, amend,
  Cmd+Enter), Files (cây tải dần, tô màu trạng thái), Git (nhánh, remote, tag, stash; bấm đúp nhánh để checkout). Tự
  cập nhật qua watcher.
  Chưa có: menu chuột phải, tạo / xoá / đổi tên nhánh, tag, remote, worktree, chọn nhiều file.
- GĐ3, bản đầu: lịch sử tải dần có đồ thị và nhãn ref, tìm commit, chi tiết commit + file + diff, diff file đang làm
  có stage / bỏ stage theo đoạn. Chưa có: menu chuột phải commit, bỏ đoạn (discard hunk), lịch sử file, blame.
- GĐ4: panel AI ở cột phải, Cmd+4, chữ dùng key `agent.*` chung. Chưa có: đính kèm ảnh, trích dẫn, hạn mức gói.
- GĐ5a: xem file chữ đơn cách có số dòng, Sửa / Lưu (Cmd+S) / Đóng (Cmd+W, hỏi khi chưa lưu), tự tải lại khi file
  đổi trên đĩa.
- Đo nhanh (repo Branchpad + một repo nhỏ, máy 1×): bộ nhớ thực 26,6 MB, file chạy 4,8 MB.
- Giao diện giống bản GPUI (đặc tả rút từ code GPUI): bảng màu 7 theme theo cài đặt `theme`, cỡ chữ / dòng 25 px /
  bo góc như bản GPUI, thanh tab repo 38 px liền thanh tiêu đề, cột trái có tên repo + danh sách điều hướng dọc
  (Changes · All Commits · Files · Search), Changes chia hai nửa, icon có màu theo loại file, thanh công cụ trong cột
  giữa (nhánh dạng viên), thanh thông báo dưới cột giữa thay toast, lịch sử có hàng tiêu đề cột / chấm rỗng / nhãn
  ref theo màu làn / avatar / ô mã, diff cột số dòng 88 px, thanh tab trình soạn 32 px + thanh trạng thái.
- GĐ6, phần lớn: menu chuột phải cho commit (checkout, tạo nhánh / tag, cherry-pick, revert, reset soft / mixed /
  hard, copy hash, menu theo ref), nhánh local / remote, tag, stash, worktree, file ở Files và Changes; tạo / đổi tên /
  xoá nhánh, theo dõi nhánh remote, xoá nhánh remote, tag (có chú thích), push tag, stash / apply / pop / drop,
  merge, rebase, push --force-with-lease, banner merge / rebase / cherry-pick / revert có Continue / Skip / Cancel,
  Cmd+P, tab Search (Aa / ab / .*), lịch sử file, blame, xem stash, bỏ đoạn (discard hunk), tạo / đổi tên / xoá
  file và thư mục, mở worktree thành tab, Cmd+B / Cmd+Alt+S / Cmd+N / Cmd+Shift+F.
  Chưa có: rebase tương tác, xử lý xung đột theo khối, so sánh hai file, tạo patch, màn Cài đặt, chọn nhiều file,
  chấm báo AI xong trên tab repo, hỏi lại trước khi bỏ đoạn.
- GĐ5b, phần chính: trình soạn tự viết trên canvas (`code.rs`, `buffer.rs`, `highlight.rs`): gõ qua bộ gõ macOS
  (tiếng Việt), con trỏ / chọn bằng phím và chuột (bấm đúp chọn từ, ba lần chọn dòng, kéo chọn), hoàn tác gộp theo
  lượt gõ, Enter tự thụt lề, Tab / Shift+Tab theo khối, chép / cắt cả dòng khi không chọn, Cmd+/ chú thích,
  Cmd+Shift+D / Cmd+Shift+K nhân đôi / xoá dòng, Alt+↑↓ chuyển dòng, Cmd+F tìm / thay, Ctrl+G đến dòng, Cmd+= / −
  / 0 cỡ chữ, vạch dòng thêm / sửa / xoá so với HEAD, tô màu tree-sitter 17 ngôn ngữ với bảng màu theo theme.
  Đo (file 2.961 dòng): gõ một ký tự tô lại 1,4 ms nhờ dựng cây tăng dần và chỉ chạy query ở vùng thấy (trước
  21 ms); đánh dấu dòng 1 ms.
  Chưa có: gập code, xuống dòng mềm (Alt+Z), xem trước markdown, tab chỉ đọc cho file của commit cũ, con trỏ
  nhấp nháy, nhiều con trỏ.
- Panel AI làm lại theo bản GPUI (`crates/chat-cpui/src/view.rs`): tab phiên 32 px có logo agent (SVG của bản GPUI
  vẽ bằng path), thanh phiên (chọn Claude / Codex / Antigravity, hoặc CLI + nơi chạy + viên trạng thái), bong bóng
  người dùng, avatar agent cạnh câu trả lời, nhóm "Worked through N steps" bấm mở, thẻ file / xin quyền / cảnh báo,
  mốc hết lượt có đường kẻ, ô soạn dạng thẻ bo 16 có chọn model (logo + menu có dấu chọn) / effort / Run, màn trống
  có ba câu mở đầu, màu theo theme của app.
- Trình soạn cuộn bằng vùng cuộn của CPUI (trượt mượt, quán tính như khung chat), canvas cao bằng cả file, chỉ vẽ
  dòng quanh vùng thấy.
- Gập dòng (mặc định bật như bản GPUI, Alt+Z bật / tắt), ↑↓ / PageUp / PageDown đi theo hàng hiển thị.
- CPU khi cuộn: trình soạn vẽ thành các khối 64 hàng không đổi khi cuộn (trước đó một canvas cao cả file đổi
  nội dung mỗi khung nên CPUI vẽ lại cả cửa sổ mỗi khung). Vá `vendor/cpui`: giới hạn 60 khung/giây theo cài đặt
  "Limit to 60 FPS" (CPUI gốc xin 120 Hz). Đo (cuộn liên tục, màn 1×, panel AI mở): khoảng 18% một nhân, không
  tăng dần, về 0% khi ngừng cuộn.
- Rà soát so với bản GPUI (07/12/2026, khoảng 110 chỗ khác). Đã sửa: hỏi trước khi đóng tab repo (đỏ khi còn file
  chưa lưu); xoá nhánh có Delete / Force delete; hỏi trước khi bỏ đoạn; hộp xác nhận dùng đúng chữ của bản GPUI
  (reset hard, xoá tag local / cả remote, xoá nhánh remote, force push, drop stash, xoá file, bỏ nhiều file);
  Pull khi có thay đổi hỏi "Stash & Pull"; lời nhắn commit chỉ xoá khi commit xong; push nhánh mới chọn remote
  như bản GPUI; file xung đột không có Stage / Discard; thêm / xoá remote và worktree; dải "đổi trên đĩa" (Reload /
  Keep mine) và cảnh báo vào khung chat khi AI sửa file còn sửa dở; nút AI báo đang chạy / chờ quyền; hỏi Save /
  Don't Save / Cancel khi đóng tab file; Save All; Ctrl+Tab; kết quả tìm mở đúng dòng; hàng chờ chat gửi tiếp cả khi
  lượt lỗi; dòng trạng thái "chờ quyền" / "đang dừng"; lượt lỗi màu đỏ; khoá Gửi khi thiếu CLI; chấm AI xong trên
  tab repo + số trên Dock + thông báo; lưu trạng thái vào `settings-cpui.json` (repo, tab, file, panel, phiên AI);
  bấm đúp commit như bản GPUI; Copy hash có báo; nút Commit khoá khi chưa stage, Cmd+Enter; chọn nhiều file ở
  Thay đổi (⌘ / ⇧-click, ↑ ↓, Space, ⌫, ⌘A); giữ CRLF khi lưu.
- Còn thiếu so với bản GPUI:
  - Cao: khung xử lý xung đột theo khối (Ours / Theirs / Both, lưu và đánh dấu đã xử lý).
  - Trung bình: thanh menu; rebase tương tác; tạo / áp patch; so sánh hai file; xem trước markdown;
    tab chỉ đọc cho file của commit cũ (bấm đúp file trong commit); file Untitled + Save As; tab xem trước
    khi bấm một lần; kéo đổi thứ tự tab repo / tab file; mở thư mục chứa nhiều repo; kéo thả từ Finder; nhánh
    gom thư mục theo "/"; bấm nhánh / tag nhảy tới commit; menu đầy đủ của nhánh trên commit; Stage hunk cho file
    mới; Cmd+P nhận đường dẫn / `:dòng`; tìm trong thư mục chờ gõ xong + thu gọn kết quả; panel AI: "View diff" trên
    thẻ file, màn thiếu CLI, đính kèm ảnh, hạn mức gói, nút mở worktree, danh sách lịch sử có xoá / giờ,
    danh sách model của agy.
  - Thấp: các chi tiết hiển thị còn lại trong báo cáo rà soát (nhãn, trạng thái trống, tooltip, spinner trên nút).
- GĐ8 (07/12/2026, làm trước GĐ7 theo yêu cầu): bỏ hẳn bản GPUI. Xoá crate app GPUI, `vendor/gpui`,
  `vendor/gpui-component`, `scripts/bundle-cpui-macos.sh`. Bản CPUI chuyển vào `crates/app`, binary `branchpad`,
  `scripts/release-macos.sh` đóng gói thành `Branchpad.app` (bundle id `vn.kaseru.branchpad`). Giữ `crates/chat-cpui`
  vì app dùng nó làm panel AI. Chữ giao diện (`crates/app/locales`, `src/i18n.rs`) và logo agent giữ lại. Cài đặt vẫn
  lưu ở `settings-cpui.json` (chưa có thì đọc `settings.json` cũ). Code GPUI cũ xem lại ở commit `8c894e2` trở về trước.
- Sau GĐ8 (08/12/2026): xem ảnh PNG / JPEG / WebP / GIF / SVG trong trình soạn; màn Cài đặt (⌘, / nút bánh răng):
  theme, cỡ chữ giao diện, cỡ chữ code, tự lưu, giới hạn 60 khung hình / giây, AI (CLI mặc định, đường dẫn / model,
  token Claude trong Keychain, cho chạy shell), áp ngay không cần mở lại app. Chưa có: chọn font chữ đều, mật độ dòng. Trích dẫn câu trả lời AI (chuột phải, như bản GPUI).
- Rà soát lần 2 so với bản GPUI (08/12/2026, đọc code `7326cd1^` với bản hiện tại). Đã sửa ngay: Cmd+N mở tab
  Untitled + Save As; Checkout tag (trước gọi `git switch <tag>` nên luôn lỗi); file không phải UTF-8 không mở nữa
  (trước mở bằng `from_utf8_lossy`, lưu lại là hỏng file). Các mục ở danh sách "Còn thiếu" phía trên vẫn còn thiếu
  hết, trừ con trỏ nhấp nháy (đã có). Gập code, nhiều con trỏ, menu chuột phải trên tab file: bản GPUI cũng không có.
  Tìm thêm:
  - Lỗi / dễ giật: không còn ngưỡng file lớn / dòng rất dài (tô màu, đánh dấu dòng, gập dòng O(n²) trên luồng giao
    diện); mở file, `git log` (cả khi gõ ô lọc lịch sử), chi tiết commit, tìm trong thư mục (mỗi phím), cây file,
    Cmd+P đều chạy trên luồng giao diện; hoàn tác về đúng bản đã lưu vẫn báo chưa lưu; ⌘A ở Thay đổi chọn cả hai
    khung nên Space vừa stage vừa bỏ stage; nút Push / push tag lấy remote đầu tiên thay vì origin; "View diff" trên
    thẻ file của panel AI vẽ ra nhưng bấm không ăn; markdown trong panel AI vỡ bảng / link / danh sách lồng.
  - Trung bình: bấm đúp file trong commit mở bản trên đĩa thay vì bản ở commit; bấm nhánh / tag không nhảy tới
    commit; menu nhánh trên commit thiếu Push / Rename / Delete, tag thiếu Push; menu file ở Thay đổi mất History /
    Blame / Rename / Trash; dòng diff dài bị cắt, không copy được; ⌘= / ⌘− / ⌘0 chỉ áp tab đang focus, không lưu;
    menu chuột phải trong trình soạn; chữ báo đang chạy / xong chung chung ("Loading…"); trạng thái trống của Search;
    màn thiếu CLI, CLI "Auto" luôn ra Claude, hạn mức gói, nút đính kèm ảnh, model agy, lịch sử phiên có giờ / xoá;
    `branchpad .` không tách khỏi terminal; "Open With" / thả file lên icon Dock.
  - Thấp: blame bấm dòng chưa commit ra lỗi; đuôi bmp / ico; tải lại từ đĩa mất hoàn tác; tooltip / nhãn còn lại.
- Làm bù toàn bộ danh sách trên (08/12/2026, 4 nhánh song song rồi gộp): xung đột theo khối, rebase tương tác,
  tạo / áp patch, git / đọc file / tìm chạy nền, menu ref đầy đủ trên commit, bấm nhánh / tag nhảy tới commit,
  diff tự xuống dòng + Copy, tab chỉ đọc ở commit, xem trước markdown, so sánh hai file, tab xem nhanh, kéo đổi thứ
  tự tab file / tab repo, menu chuột phải trình soạn, zoom toàn app, font chữ đều, mật độ dòng, thanh tổng quan,
  ngưỡng file lớn, thanh menu macOS, Open With / Dock, kéo thả từ Finder, thư mục nhiều repo, nhánh gom thư mục,
  Cmd+P nhận đường dẫn `:dòng`, Search chạy nền có thu gọn, panel AI (View diff, markdown bảng / link / tô màu,
  màn thiếu CLI, hạn mức gói, nút đính kèm ảnh, model agy, lịch sử phiên). Vá `vendor/cpui` cho thanh menu và mở
  file từ hệ thống (`vendor/cpui/BRANCHPAD.md`).
  Còn lại: dán nhiều ảnh một lần giữ định dạng gốc (CPUI 0.1.4 chỉ trả một ảnh PNG); blame / lịch sử file / danh
  sách file của stash vẫn đọc trên luồng giao diện; Cmd+P mở file chưa cuộn cây Files tới dòng đó.
- Chưa làm: GĐ7.
