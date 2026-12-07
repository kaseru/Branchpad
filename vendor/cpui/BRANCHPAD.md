# cpui 0.1.4 (vá cho Branchpad)

Bản gốc: crate `cpui` 0.1.4 trên crates.io, dùng qua `[patch.crates-io]` trong `Cargo.toml` của workspace
(chỉ bản giao diện CPUI `crates/app-cpui` / `crates/chat-cpui` dùng). Mọi chỗ sửa có ghi chú `[Branchpad]`:

- `src/frame_cap.rs` + `src/platform/apple/display_link.rs` + `src/app/view.rs` (`frame_interval`):
  `cpui::set_max_frame_rate(Some(fps))` xin `CADisplayLink` đúng tần số đó và bỏ các nhịp đến sớm hơn
  `0.9 / fps` giây (như bản vá `gpui::set_max_frame_rate`). Bản gốc xin 120 Hz: màn 175 Hz khi cuộn vẽ
  ~120 frame/giây, vẽ bằng CPU nên tốn CPU tỉ lệ thuận. App đặt 60 theo cài đặt "Limit to 60 FPS".

Lên phiên bản cpui mới: bỏ patch nếu bản mới đã có giới hạn frame, không thì chép lại các chỗ `[Branchpad]`.
