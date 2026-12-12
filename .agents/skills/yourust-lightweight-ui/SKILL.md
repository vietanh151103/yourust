---
name: yourust-lightweight-ui
description: Performance budget and rendering rules that keep YouRust ultra-light (40-80 MB RAM, near 0% idle CPU), plus how to measure them. Use when building or changing the UI (iced, wgpu, shaders, animations, the Now Playing page, dynamic gradient background, thumbnails, lyric animation), when optimizing memory or CPU, when choosing dependencies, or when a task asks for measurements (T4, T7, T11, T13). Make sure to use it whenever UI code, images, animation, or release build settings are involved.
---

# YouRust: nhẹ và đẹp

Mục tiêu: **40-80 MB RAM** khi đang phát, **CPU gần 0%** khi idle, file exe nhỏ. Không có trình duyệt hay WebView chạy thường trực.

## Quy tắc vẽ
- Chỉ vẽ lại khi có thay đổi (sự kiện, đổi bài, chuyển dòng lyric). Không vòng lặp vẽ liên tục.
- Thanh tiến trình cập nhật khoảng 2 lần/giây.
- Animation lyric chỉ chạy 300-500 ms lúc chuyển dòng; tô sáng từng từ giới hạn khoảng 30 fps; đứng yên thì không vẽ.
- Cửa sổ thu nhỏ, bị che hoặc xuống tray: dừng animation và shader; CPU phải về gần 0%.
- Máy ở chế độ tiết kiệm pin: tự hạ preset hiệu ứng.

## Nền động và shader
- Lấy màu chủ đạo từ ảnh bìa; gradient mờ đổi mượt khi đổi bài.
- Shader nền render ở độ phân giải thấp (khoảng 1/4) rồi phóng lên, chuyển động rất chậm.
- Nâng cấp theo bậc: gradient tĩnh trước (T7), shader sau (T11).

## Ảnh
- Thumbnail nhỏ (khoảng 120 px) cho danh sách; cache xuống đĩa; giải mã một lần; không giữ ảnh gốc kích thước lớn trong RAM khi không cần.
- Ảnh bìa lớn chỉ nạp cho bài đang phát và giải phóng khi đổi bài.

## Phụ thuộc và build
- Ưu tiên crate nhỏ, ít phụ thuộc; nạp lười từ điển nặng (pinyin, tách từ).
- Release profile: `opt-level="s"`, `lto=true`, `codegen-units=1`, `strip=true`, `panic="abort"`.
- Mạng chạy ở thread riêng (tokio); UI không bị chặn.

## Cách đo (báo cáo số thật, không ước đoán)
- RAM: lấy Private Bytes và Working Set của tiến trình, ví dụ bằng PowerShell `Get-Process yourust | Select-Object WorkingSet64, PrivateMemorySize64`. Đo ở các trạng thái: vừa mở, đang phát, mở trang Đang phát, bật lyric, thu xuống tray.
- CPU: đo trung bình trong 30-60 giây ở từng trạng thái (Task Manager hoặc chênh lệch thời gian CPU của tiến trình qua `Get-Process`).
- Ghi kết quả vào mục "Số đo" của PROGRESS.md dạng bảng, mỗi mốc một dòng, và so với mục tiêu.
- Nếu không đạt mục tiêu: báo cáo kèm điểm nóng nghi ngờ và đề xuất; KHÔNG tự đổi framework UI (xem SPEC.md).

## Ngoại lệ cho preset "Đầy đủ" (quyết định của chủ dự án)
Preset Đầy đủ là mặc định và được phép dùng hiệu ứng nặng hơn (nền động tối đa 30 fps, nhòe lyric theo khoảng cách, glow ảnh bìa) để ưu tiên vẻ đẹp. Giới hạn bắt buộc vẫn giữ: dừng hết khi cửa sổ không nhìn thấy, không vẽ khi không có thay đổi ở trang không phải Đang phát, tự hạ preset khi tiết kiệm pin hoặc tắt hiệu ứng động của Windows. Mục tiêu đo cho Đầy đủ: **RAM trần tạm 300-400 MB, tối ưu sau ở T13**; preset Nhẹ và Tắt giữ 40-80 MB. Vượt mục tiêu thì báo cáo số đo và hỏi chủ dự án, không tự cắt hiệu ứng.
