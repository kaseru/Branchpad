# gpui-component 0.4.0 (vá cho Branchpad)

Bản gốc: crate `gpui-component` 0.4.0 trên crates.io (checksum `2f58e192c970…`), dùng qua
`[patch.crates-io]` trong `Cargo.toml` của workspace. Chỉ sửa phần chọn chữ của `TextView`
(mọi chỗ sửa có ghi chú `[Branchpad]`):

- `src/text/text_view.rs`: `selection_slop(ngang, dọc)` cho bắt đầu kéo chọn từ vùng sát ngoài khung chữ;
  bấm đúp / ba lần ghi yêu cầu chọn (`pending_select`) thay vì bắt đầu kéo.
- `src/text/text_view.rs`: `on_select(f)` báo đoạn vừa chọn (sau khi kéo, bấm đúp, bấm ba lần), app dùng để hiện nút trích dẫn.
- `src/text/inline.rs`: đoạn chữ nằm dưới chỗ bấm tự chọn từ (bấm đúp) hoặc cả đoạn (bấm ba lần).

Lên phiên bản gpui-component mới: bỏ patch nếu bản mới đã có bấm đúp chọn từ, không thì chép lại
các chỗ `[Branchpad]`.

- `src/text/inline.rs`: `char_in_selection` chọn đúng từ điểm bắt đầu tới điểm kết thúc khi kéo qua nhiều dòng
  (bản gốc dùng hình chữ nhật bao nên lấy thừa / thiếu chữ ở dòng đầu, dòng cuối). `on_select` cũng báo chuỗi rỗng khi đoạn chọn mất.
- `src/text/text_view.rs`: `TextView::selection()` trả `TextViewSelection` để đọc đoạn đang chọn ngay lúc cần (chuột phải trích dẫn), không phải chờ `on_select`.


- `src/input/element.rs`: `highlight_lines` gọi highlighter một lần cho cả khối dòng đang thấy (bản gốc gộp từng dòng vào Vec tăng dần, bậc hai theo số dòng, làm cuộn file tốn cả một lõi CPU).
- `src/highlighter/highlighter.rs`: `unique_styles` quét (sweep) theo điểm đầu/cuối thay vì duyệt mọi style cho từng đoạn (bản gốc O(đoạn × style)); kết quả giống bản cũ, có test so sánh ngẫu nhiên.
- `src/highlighter/highlighter.rs`: `SyntaxHighlighter::styles()` nhớ kết quả lần gọi trước theo (đoạn, phiên bản text, theme); frame không cuộn/sửa (con trỏ nhấp nháy, thanh cuộn mờ dần) không chạy lại truy vấn tree-sitter. `update()` tăng phiên bản khi text đổi.
- `src/highlighter/highlighter.rs`: `handle_injection` (vd markdown nhúng markdown_inline) nhớ kết quả theo (đoạn byte, ngôn ngữ), xoá khi text đổi; bản gốc tạo Parser mới và parse lại từng node mỗi frame.
- `src/input/element.rs`: `layout_lines` và số dòng (`line_numbers`) đặt sẵn sức chứa Vec. Mỗi `LineLayout` chứa `ShapedLine` (~2,5KB, SmallVec nội tuyến), push dần làm cấp phát lại và chép hàng trăm KB mỗi frame khi cuộn.
- `src/input/element.rs` + `src/highlighter/highlighter.rs`: `highlight_lines` truy vấn tô màu theo khối 64 dòng quanh vùng đang thấy (`SyntaxHighlighter::styles_clipped` cắt lại đúng vùng thấy), cuộn trong khối dùng lại cache thay vì chạy tree-sitter mỗi khi dòng đầu đổi. Bỏ `combine_highlights` khi không có diagnostic / hover.
- `src/input/element.rs` + `src/input/state.rs`: `paint` chỉ `cx.notify()` khi offset cuộn thật sự đổi (`set_scroll_offset_clamped`). Bản gốc notify mỗi lần vẽ nên editor luôn "bẩn": frame nào khác (AI đang trả lời…) cũng vẽ lại + layout lại mọi view cha của editor.
- `src/text/node.rs`: `render_table` chia bề ngang cột theo tỉ lệ độ dài chữ (flex-grow, basis 0, trần 40) và cho chữ trong ô xuống dòng. Bản gốc đặt `.w(relative(len))` (= len × 100%) + `.truncate()` nên bảng markdown tràn khung và cắt mất chữ.
