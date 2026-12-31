# cpui 0.1.4 (vá cho Branchpad)

Bản gốc: crate `cpui` 0.1.4 trên crates.io, dùng qua `[patch.crates-io]` trong `Cargo.toml` của workspace
(chỉ bản giao diện CPUI `crates/app-cpui` / `crates/chat-cpui` dùng). Mọi chỗ sửa có ghi chú `[Branchpad]`:

- `src/frame_cap.rs` + `src/platform/apple/display_link.rs` + `src/app/view.rs` (`frame_interval`):
  `cpui::set_max_frame_rate(Some(fps))` xin `CADisplayLink` đúng tần số đó và bỏ các nhịp đến sớm hơn
  `0.9 / fps` giây (như bản vá `gpui::set_max_frame_rate`). Bản gốc xin 120 Hz: màn 175 Hz khi cuộn vẽ
  ~120 frame/giây, vẽ bằng CPU nên tốn CPU tỉ lệ thuận. App đặt 60 theo cài đặt "Limit to 60 FPS".

- `src/context/focus.rs` (`request_widget_focus`): `Ui::focus` gọi trong khung có bấm chuột thì coi như cú bấm
  đã chọn widget đó (`focus_claimed`). Bản gốc xoá focus cuối khung khi bấm không trúng widget nhận focus, nên
  trình soạn (các khối chữ là canvas thường, focus ở một canvas nhận phím riêng) không lấy được focus bằng chuột.

- `src/caret_blink.rs` + `src/ui/text_input/editor.rs` (`element`): con trỏ ô nhập nhấp nháy 530 ms (bản gốc đứng
  yên), hiện liền khi gõ / di chuyển / bấm. `cpui::caret_visible(ui)` để widget tự vẽ (trình soạn) nháy cùng nhịp.

- `src/theme.rs` (`Theme::caret`) + `src/paint.rs` (`Ink::caret`): màu con trỏ ô nhập riêng, mặc định `accent`.
  Ô soạn tin của panel AI đặt `accent` trùng nền thẻ để giấu viền ô nhập bên trong thẻ; trước đó con trỏ biến
  mất theo.

- `src/ui/popup.rs` (`Dialog::width`, `Dialog::top`): popup rộng tuỳ ý và đặt sát trên cửa sổ. Bản gốc cố định
  rộng 512 và luôn ở giữa; popup mở file nhanh (Cmd+P) rộng 580 như bản GPUI bị tràn nội dung ra ngoài mép.

- `src/ui/image.rs` (`Bitmap::rgba`): công khai điểm ảnh RGBA để panel AI tự cắt giữa + thu nhỏ ảnh đính
  kèm thành ô 72×56 (CPUI chưa có `object-fit: cover`).

- `src/ui/text_input.rs` + `src/ui/text_input/editor.rs` (`clamp_scroll`): ô nhiều dòng (ô soạn tin panel AI) cuộn
  được bằng chuột / trackpad khi chuột nằm trên ô; chỉ kéo về con trỏ gõ khi con trỏ di chuyển hoặc chữ đổi. Bản
  gốc không nhận cuộn và mỗi khung kéo về con trỏ gõ, chữ dài hơn ô không xem lại được.

- `src/context.rs` + `src/context/text.rs` (`select_text`) + `src/ui.rs` (`Ui::selected_text`): app đọc được chữ
  đang bôi đen trong nhãn `selectable` (bản gốc chỉ cho Cmd+C chép). Panel AI dùng để trích dẫn câu trả lời.

- `src/context/text.rs` (`select_text`, `selectable_near`, `select_across`) + `src/context.rs`
  (`text_selection_end`): kéo chọn chữ xuyên nhiều nhãn `selectable` (đoạn văn, dòng danh sách… của câu trả lời
  AI), chép nối bằng xuống dòng. Bản gốc chỉ chọn trong một nhãn nên chỉ bôi đen được một đoạn / một dòng.

- `src/native.rs` + `src/platform/apple/menu.rs` + `src/app/runner.rs` (`Event::Menu`, `resumed`) + `src/app/view.rs`
  (`View::press`) + `src/app.rs` (`run`): thanh menu macOS (`cpui::set_menu_bar`, NSMenu thay menu mặc định của
  winit) và file macOS gửi tới app (`cpui::take_opened_files`, `application:openURLs:` thêm vào application
  delegate trước khi vòng sự kiện chạy: "Open With", thả lên icon Dock, `open -a`). Menu đầu (menu app) để AppKit xử
  lý phím; các menu sau có delegate trả NO cho `menuHasKeyEquivalent:` nên chỉ hiện phím tắt, phím vẫn vào cửa sổ
  như cũ (ô nhập chữ giữ ⌘C / ⌘V / ⌘A); chọn mục bằng chuột = bấm phím tắt của mục trong cửa sổ đang dùng.

- `src/context/damage.rs` (`moved_area`, `LARGE_SCROLL`): vùng cuộn chiếm từ 15% cửa sổ trở lên (trình soạn,
  diff, lịch sử, panel AI) luôn dời điểm ảnh cũ khi cuộn rồi chỉ vẽ dải mới lộ ra. Bản gốc chỉ dời khi vùng có
  nhiều đổ bóng; với chữ thường nó vẽ lại cả vùng, damage (chỗ cũ + chỗ mới) vượt ngưỡng 60% của renderer nên
  cả cửa sổ vẽ lại mỗi khung cuộn. Đo (cuộn trình soạn liên tục 60 khung/giây, cửa sổ 2560×1380): damage mỗi khung
  từ 124–166% xuống 1–4% cửa sổ, CPU từ 30–36% xuống 18–21% một nhân; ảnh sau khi cuộn trùng từng điểm ảnh với
  ảnh vẽ lại cả khung (màn 1× và 2×).

- `src/context/pointer.rs` (`notch_step`) + `src/app/view.rs` (`LINE_SCROLL` công khai trong crate): trên Linux
  mỗi nấc bánh xe chuột cuộn `viewport^(2/3)` điểm ảnh như GTK (vùng cao 1200 ≈ 113, 400 ≈ 54, 120 ≈ 24; tối thiểu
  20). Bản gốc cố định 40 mỗi nấc, trình soạn / diff to cuộn chậm hơn hẳn app khác trên GNOME. Trackpad không đổi.

- `src/native.rs` (`set_activation_token`) + `src/app/view.rs` (`attributes`) + `src/platform.rs` (`focus_window`) +
  `src/platform/linux/wayland.rs` (`activate`) + `src/platform/linux.rs` (`startup_complete_x11`) + `Cargo.toml`
  (`wayland-protocols` thêm `staging`): Linux dùng token kích hoạt desktop cấp khi mở app / mở file
  (`XDG_ACTIVATION_TOKEN`, `DESKTOP_STARTUP_ID`). Cửa sổ chính tạo kèm token; tạo rồi thì `Ui::focus_window` dùng
  nó (Wayland `xdg_activation_v1.activate`, X11 tin `remove: ID=…`). Bản gốc không đọc token: GNOME hiện con trỏ
  "đang mở" tới khi hết giờ chờ, và trên Wayland cửa sổ đang chạy không lên trước được khi mở file từ chỗ khác.

- `src/platform/linux/badge.rs` + `src/platform/linux/dbus.rs` (`signal`, `Writer::i64`) + `src/platform.rs`
  (`desktop_id`, `set_badge`): `Ui::set_badge` có tác dụng trên Linux, gửi tín hiệu D-Bus
  `com.canonical.Unity.LauncherEntry.Update` (dock Ubuntu, Dash to Dock, KDE); chỉ hiện được số nguyên. Dock tìm icon
  theo `<app_id>.desktop`, không đặt `app_id` thì theo tên file chạy. Bản gốc bỏ qua badge trên Linux.

Lên phiên bản cpui mới: bỏ patch nếu bản mới đã có giới hạn frame, không thì chép lại các chỗ `[Branchpad]`.
