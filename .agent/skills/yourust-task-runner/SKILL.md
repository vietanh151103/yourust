---
name: yourust-task-runner
description: Procedure for executing exactly ONE YouRust roadmap task (T0-T13) and reporting back with a proposed next prompt. Use at the start of EVERY prompt in this project, whenever the user says "làm nhiệm vụ Tn", "tiếp tục", "next task", "báo cáo", "prompt tiếp theo", or when a task is blocked, fails repeatedly, or the same error keeps coming back. Make sure to use this skill even if the user's message is very short.
---

# YouRust task runner

Quy trình làm việc cho mỗi prompt. Luật gốc nằm ở GEMINI.md; skill này là bản thao tác từng bước.

## Quy trình (mỗi prompt = đúng 1 nhiệm vụ)
1. Đọc PROGRESS.md. Chọn nhiệm vụ: do người dùng chỉ định, nếu không thì nhiệm vụ đầu tiên chưa "Xong".
2. Đọc mục nhiệm vụ đó trong ROADMAP.md và chỉ những phần liên quan trong SPEC.md.
3. Nếu nhiệm vụ cần mạng, cài đặt, cookie, hoặc chạm file ngoài dự án: dùng skill `yourust-permission-gate` TRƯỚC khi làm.
4. Lập kế hoạch tối đa 10 dòng, rồi làm. Không làm thêm nhiệm vụ khác.
5. Tự kiểm tra: `cargo fmt`, `cargo clippy`, `cargo build`, `cargo test`, rồi chạy các tiêu chí "Kiểm tra" ghi trong ROADMAP.
6. Cập nhật PROGRESS.md: bảng trạng thái, số đo thật, quyết định, quyền đã được cấp.
7. Viết báo cáo theo mẫu bên dưới, đề xuất prompt tiếp theo, rồi DỪNG.

## Giới hạn vòng lặp: tối đa 3 lần mỗi vấn đề
- Lần 1 và lần 2 sửa và lần 3 phải là **ba cách khác nhau về bản chất**. Tăng timeout, thử lại y hệt, hoặc đổi tên biến KHÔNG tính là cách khác.
- Mỗi lần thử ghi một dòng vào nhật ký tạm: `Thử #n: <cách> -> <kết quả>`.
- Dấu hiệu đang lặp: sửa cùng một chỗ từ 2 lần, cùng một thông báo lỗi xuất hiện lại, hoặc đang thêm workaround chồng lên workaround.
- Sau lần thứ 3 vẫn lỗi: dừng, bỏ qua phần đó, ghi vào mục BLOCKED của PROGRESS.md theo mẫu:
```
### BLOCKED: <Tn> <vấn đề>
- Lỗi chính xác: ...
- Đã thử: (1) ... (2) ... (3) ...
- Giả thuyết nguyên nhân: ...
- Đề xuất hướng khác: ...
```
- Sau đó: phần còn lại không phụ thuộc thì làm tiếp; nếu phụ thuộc thì kết thúc nhiệm vụ với trạng thái "Xong một phần" hoặc "Bị chặn".
- Không để tiến trình nền chạy sau khi xong, không tạo vòng lặp vô hạn.

## Mẫu báo cáo (tiếng Việt, ngắn gọn)
```
## Báo cáo: <Tn> <tên nhiệm vụ>
**Trạng thái:** Xong / Xong một phần / Bị chặn
**Đã làm:** (gạch đầu dòng ngắn)
**Cách kiểm tra:** (lệnh đã chạy và kết quả thật)
**Số đo:** (RAM / CPU / bitrate / kích thước nếu liên quan)
**Bỏ qua hoặc BLOCKED:** (vấn đề, 3 cách đã thử)
**Cần tôi làm / xin phép:** (nếu có)
**Rủi ro hoặc điều bất ngờ:** (nếu có)
**Prompt tiếp theo đề xuất:**
<khối prompt ngắn, dán vào là chạy>
```
Trung thực: phần làm tạm (stub, hard-code, mock) phải ghi rõ; không nói "chạy tốt" khi chưa chạy.

## Chọn và viết prompt tiếp theo
- Mặc định là nhiệm vụ kế tiếp trong ROADMAP.md.
- Nếu nhiệm vụ kế phụ thuộc phần đang BLOCKED: đề xuất nhiệm vụ độc lập, hoặc đề xuất một prompt riêng để gỡ phần bị chặn bằng hướng khác.
- Prompt đề xuất phải ngắn, theo mẫu: `Đọc lại GEMINI.md và PROGRESS.md, rồi làm nhiệm vụ <Tn> trong ROADMAP.md. <1 câu nêu lưu ý riêng nếu có>. Xong thì báo cáo, đề xuất prompt tiếp theo và dừng.`
