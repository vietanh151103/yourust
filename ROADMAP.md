# Lộ trình nhiệm vụ: YouRust

Mỗi nhiệm vụ = một prompt. Làm theo thứ tự, trừ khi tôi chỉ định khác. "Hoàn thành" nghĩa là đạt hết tiêu chí kiểm tra.

## T0. Thử nghiệm khả thi: đăng nhập trong app + phát nhạc (quan trọng nhất, quyết định cả dự án)
Tạo chương trình nhỏ, tách riêng, chỉ để kiểm chứng. Không dùng file cookie thủ công.
**Phần A, đăng nhập:**
- Mở cửa sổ WebView2 tối giản tới trang đăng nhập của YouTube Music. **Tôi tự gõ tài khoản và mật khẩu trong cửa sổ đó**; agent không bao giờ hỏi, nhận hay xử lý mật khẩu, và không tự động hóa việc nhập.
- Sau khi đăng nhập xong, lấy cookie qua API cookie của WebView2 (cần lấy cả cookie HttpOnly), **đóng hẳn WebView2**, lưu cookie vào Windows Credential Manager. WebView2 dùng thư mục dữ liệu riêng của app, xóa khi đóng.
- Kiểm tra Google có chặn đăng nhập trong cửa sổ nhúng không (thông báo kiểu "trình duyệt không an toàn"). Nếu bị chặn: thử tối đa 3 cách khác nhau theo luật vòng lặp (ví dụ đổi user-agent, đổi luồng đăng nhập), rồi báo cáo và đề xuất phương án dự phòng (dán cookie thủ công). Không dùng thủ thuật lách bảo mật của Google.
**Phần B, phát nhạc:**
- Phát một bài bằng `libmpv2` + `yt-dlp`, truyền cookie vừa lấy. yt-dlp cần file cookie, nên ghi file tạm trong thư mục dữ liệu riêng của app (quyền truy cập hạn chế), **xóa ngay sau khi dùng hoặc khi thoát**.
**Báo cáo:** Google có chặn không; sau khi đăng nhập còn tiến trình WebView2 nào không; tài khoản có Premium hay không; codec và bitrate thực tế (Premium kỳ vọng khoảng 256 kbps AAC); có quảng cáo không; độ trễ tới khi phát; RAM của tiến trình.
Xin phép trước khi: tải `libmpv-2.dll` và `yt-dlp.exe`, mở cửa sổ đăng nhập thật và gọi mạng tới YouTube/Google, ghi file cookie tạm, ghi vào Credential Manager.
Nếu không đạt (không lấy được chất lượng Premium, hoặc có quảng cáo): **không cố vượt rào**; báo cáo và đề xuất phương án.

## T1. Khung dự án
Cargo workspace tên `yourust` theo SPEC (6 crate, tiền tố `yourust-`), cấu hình release profile, logging, file cấu hình, `.gitignore` (cookie, token, DLL, exe), README ngắn (có dòng "không liên kết với YouTube/Google").
Kiểm tra: `cargo build --release` chạy được, workspace biên dịch sạch, clippy không cảnh báo.

## T2. Module phát nhạc
Bọc libmpv trong `player`: phát/tạm dừng, seek, âm lượng, hàng chờ, sự kiện (vị trí, hết bài, lỗi). Chạy ở thread riêng, giao tiếp qua kênh.
Kiểm tra: test thủ công qua CLI; vị trí phát cập nhật đúng; không rò rỉ tiến trình khi thoát.

## T3. Dữ liệu YouTube Music
Trait `MusicSource` + triển khai: tìm kiếm, thông tin bài, ảnh bìa, album, nghệ sĩ. Cache metadata trên đĩa. Giới hạn tần suất request.
Kiểm tra: tìm kiếm trả kết quả đúng; gọi lại cùng truy vấn thì lấy từ cache.

## T4. Khung giao diện
Cửa sổ iced: sidebar, thanh player dưới, trang tìm kiếm với danh sách kết quả, bấm để phát. Tải thumbnail nhỏ, cache.
Kiểm tra: đo RAM và CPU khi idle và khi phát. Báo cáo có đạt mục tiêu nhẹ không; nếu không thì đề xuất phương án (không tự đổi).

## T5. Hoàn thiện đăng nhập
Nâng phần đăng nhập thử nghiệm ở T0 thành tính năng hoàn chỉnh: màn hình đăng nhập trong app, hiển thị tài khoản đang dùng, tự phát hiện cookie hết hạn và mời đăng nhập lại, đăng xuất xóa sạch cookie và file tạm, phương án dự phòng dán cookie thủ công. Đổi tài khoản không cần khởi động lại.
Kiểm tra: sau đăng nhập không còn tiến trình WebView2; đăng xuất xóa hết khỏi Credential Manager và ổ đĩa; hết hạn cookie thì app xử lý nhẹ nhàng, không treo. **Xin phép trước khi chạy đăng nhập thật.**

## T6. Thư viện và phát liên tục
Trang chủ và đề xuất, thư viện, playlist, bài đã thích (like/unlike), lịch sử, radio, hàng chờ, tự phát bài tiếp, trang nghệ sĩ và album.
Kiểm tra: từng màn hình hoạt động với tài khoản thật; request có cache và giới hạn tần suất.

## T7. Trang "Đang phát" và nền động
Ảnh bìa lớn, lấy màu chủ đạo, nền gradient mờ đổi mượt khi đổi bài, chuyển cảnh. Vẽ lại chỉ khi cần.
Kiểm tra: CPU gần 0% khi bài đang phát và không có animation.

## T8. Lõi lyric
Parser LRC và TTML, client LRCLIB, khớp bài, cache, hiển thị đồng bộ theo vị trí phát, chỉnh offset.
Kiểm tra: có bộ test cho parser và hàm khớp bài (tên có "feat.", "Remastered", lệch độ dài).

## T9. Thêm nguồn lyric và từng từ
Provider QQ Music, NetEase, Kugou (tùy chọn, mặc định tắt, có công tắc), parser QRC/KRC/YRC, lời dịch có sẵn từ provider, chuỗi fallback hoàn chỉnh. Tự viết, không sao chép code.
Kiểm tra: một bài không có ở nguồn đầu thì tự chuyển nguồn kế; ghi log nguồn nào được dùng. **Xin phép từng dịch vụ trước khi gọi.**

## T10. Phiên âm
Crate `translit`: nhận diện chữ viết; pinyin (tách từ, giản/phồn, bỏ qua bài Quảng Đông); romanization Hàn có biến âm; dự phòng chữ khác; gán phiên âm về đúng khối chữ cho đồng bộ từng từ; cache.
Kiểm tra: test với danh sách câu mẫu có chữ đa âm và các trường hợp biến âm tiếng Hàn.

## T11. Hiệu ứng lyric và giao diện lyric
3 preset (Đầy đủ, Nhẹ, Tắt), 3 lớp hiển thị (gốc, phiên âm, dịch), công tắc nhanh, tạm dừng animation khi cửa sổ bị ẩn. Nâng nền gradient lên shader độ phân giải thấp.
Kiểm tra: đo CPU và GPU ở từng preset, báo cáo số thật.

## T12. Tích hợp hệ thống
SMTC (phím media và thông tin trên overlay âm lượng), tray (đóng cửa sổ thì thu xuống tray), phím tắt toàn cục, Discord RPC, mini player.
Kiểm tra: khi ẩn xuống tray thì CPU gần 0%. **Xin phép trước khi bật phím tắt toàn cục hoặc đăng ký với hệ thống.**

## T13. Tối ưu và đóng gói
Profile RAM và kích thước, tối ưu điểm nóng, kiểm tra rò rỉ, tự cập nhật yt-dlp (xin phép), tạo bản đóng gói chạy được trên máy sạch.
Kiểm tra: báo cáo số đo cuối so với mục tiêu trong SPEC.

## Sau này (không làm nếu chưa được yêu cầu)
Podcast, âm Hán-Việt, Jyutping, tiếng Nhật.
