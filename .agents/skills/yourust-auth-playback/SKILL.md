---
name: yourust-auth-playback
description: How YouRust logs in to YouTube Music and plays audio. Use when working on login (WebView2 login window, cookie capture, Credential Manager), the temporary cookie file for yt-dlp, libmpv playback setup, stream quality checks (bitrate, codec, ads, Premium), the T0 feasibility test, the T2 player module, T5 login polish, or when yt-dlp or the YouTube API breaks. Make sure to use it for anything involving cookies, sign-in, mpv, yt-dlp, or stream URLs.
---

# YouRust: đăng nhập và phát nhạc

Quyết định đã chốt (SPEC.md): đăng nhập bằng cửa sổ WebView2 riêng của app; KHÔNG đọc cookie từ kho trình duyệt; KHÔNG làm tiện ích mở rộng. Dự phòng: dán cookie thủ công.

## Luồng đăng nhập
1. Xin phép (xem `yourust-permission-gate`).
2. Mở cửa sổ WebView2 với **thư mục dữ liệu riêng** trong `%LOCALAPPDATA%\yourust\` (không dùng profile trình duyệt của người dùng), tới `music.youtube.com`.
3. Người dùng tự đăng nhập. Phát hiện đã đăng nhập bằng việc có các cookie đăng nhập của Google/YouTube (tên cụ thể kiểm tra khi chạy; KHÔNG bao giờ in hoặc log giá trị cookie).
4. Lấy cookie qua API cookie của WebView2 (lấy cả cookie HttpOnly), đóng hẳn WebView2, xóa thư mục dữ liệu tạm của nó. Xác nhận không còn tiến trình `msedgewebview2` do app sinh ra.
5. Lưu cookie bằng Windows Credential Manager. Mỗi mục có giới hạn kích thước khoảng 2,5 KB; nếu vượt, mã hóa bằng DPAPI rồi ghi file trong thư mục dữ liệu riêng của app (quyền hạn chế) và ghi quyết định vào PROGRESS.md.
6. Đăng xuất: xóa sạch Credential Manager, file mã hóa, file cookie tạm.

## Nếu Google chặn đăng nhập trong cửa sổ nhúng
Thử tối đa 3 cách khác nhau (theo luật vòng lặp). Ví dụ: kiểm tra phiên bản WebView2 Runtime, đổi luồng bắt đầu đăng nhập, thử cờ khởi tạo hợp lệ của WebView2. KHÔNG dùng thủ thuật giả mạo hay lách kiểm tra bảo mật của Google. Sau 3 lần: báo cáo và đề xuất dán cookie thủ công.

## Phát nhạc bằng libmpv + yt-dlp
- Thuộc tính mpv thường dùng: `video=no`, `ytdl=yes`, `ytdl-format=bestaudio`, và truyền cookie qua `ytdl-raw-options` (`cookies=<đường dẫn file>`).
- yt-dlp cần **file cookie định dạng Netscape**. Ghi file tạm trong thư mục dữ liệu riêng của app, quyền hạn chế, xóa ngay khi mpv đã giải xong URL (hoặc khi thoát, kể cả khi lỗi). Không bao giờ để trong thư mục dự án.
- mpv chạy ở thread riêng; giao tiếp với UI qua kênh. Lắng nghe sự kiện vị trí, hết bài, lỗi.

## Kiểm tra chất lượng stream (T0)
Đọc từ mpv (ví dụ các thuộc tính `audio-codec-name`, `audio-bitrate`, `audio-params`, `file-format`) và ghi số thật vào báo cáo:
- Tài khoản có Premium không? Bản Premium kỳ vọng khoảng 256 kbps; bản miễn phí thấp hơn. Có thể liệt kê định dạng bằng `yt-dlp -F` kèm cookie (cần xin phép vì gọi mạng).
- Có quảng cáo không: so độ dài phát với độ dài bài trong metadata, quan sát có đoạn mở đầu lạ không.
- Độ trễ từ lúc bấm phát tới lúc có tiếng; RAM của tiến trình.
- Nếu không đạt (không ra chất lượng Premium, hoặc có quảng cáo): KHÔNG cố vượt rào. Báo cáo và đề xuất phương án.

## Khi YouTube đổi
Lỗi kiểu "cần đăng nhập", PO token, hay không giải được URL: ghi lại thông báo chính xác và phiên bản yt-dlp, thử tối đa 3 cách hợp lệ (ví dụ cập nhật yt-dlp, sau khi xin phép), rồi báo cáo. Tách phần phụ thuộc YouTube sau trait `MusicSource` để dễ thay.

## Tần suất và an toàn tài khoản
Cache metadata, giới hạn tần suất request, không quét hàng loạt. Thấy captcha, xác minh, hoặc 429 thì dừng gọi mạng ngay và báo người dùng.
