# Đặc tả: YouRust

**YouRust** là client YouTube Music **native, siêu nhẹ** cho Windows, viết bằng Rust. Dùng cá nhân. Giai đoạn phát triển dùng một tài khoản test riêng (nên có Premium để kiểm tra chất lượng và quảng cáo). Không có trình duyệt hay WebView chạy thường trực.

## Tên và nhận diện
- Tên app: **YouRust** ("You" gợi YouTube, "Rust" là ngôn ngữ lập trình; đọc là "your Rust"). Luôn viết hoa chữ R: YouRust. Tên crate/binary: `yourust`. Tên các crate con: `yourust-app`, `yourust-source`, `yourust-player`, `yourust-lyrics`, `yourust-translit`, `yourust-platform`.
- Tên chỉ **gợi** chứ không chứa "YouTube" hay "YT Music". Không dùng logo, màu nút play đỏ hay biểu tượng của YouTube/Google trong icon và giao diện; icon tự thiết kế. README ghi rõ "không liên kết với YouTube/Google".

## Mục tiêu
- Không quảng cáo (nhờ Premium + cookie), đăng nhập bình thường như YouTube.
- Giao diện đẹp, lấy cảm hứng từ Apple Music.
- Đủ tính năng chính của YouTube Music (xem bảng bên dưới).
- Lyric đồng bộ, đa nguồn, tự fallback, kèm phiên âm và lời dịch có sẵn.
- Hiệu năng: **40-80 MB RAM** khi đang phát, CPU gần 0% khi idle, file exe nhỏ.

## Kiến trúc
Cargo workspace, các crate tách biệt:

| Crate | Nhiệm vụ |
|---|---|
| `yourust-app` | Cửa sổ, UI, điều hướng, trạng thái chung |
| `yourust-source` | Trait `MusicSource` + bản triển khai YouTube Music (API không chính thức qua `ytmapi-rs` hoặc client tự viết) |
| `yourust-player` | Bọc `libmpv2`: phát, tạm dừng, seek, âm lượng, hàng chờ, sự kiện vị trí. mpv gọi `yt-dlp` để lấy stream |
| `yourust-lyrics` | Provider, parser, khớp bài, cache, đồng bộ |
| `yourust-translit` | Phiên âm: pinyin, romanization tiếng Hàn |
| `yourust-platform` | SMTC (phím media), tray, phím tắt toàn cục, Discord RPC, Credential Manager |

## Công nghệ mặc định
- UI: **iced** (chạy trên wgpu, cho phép shader nền tùy chỉnh). Nếu T4 cho thấy iced không đạt mục tiêu nhẹ hoặc đẹp thì báo cáo và đề xuất phương án khác (Slint, hoặc winit + wgpu tự vẽ). Không tự đổi.
- Async: `tokio`, mạng chạy ở thread riêng, UI không bị chặn.
- Phát nhạc: `libmpv2` + `yt-dlp` (người dùng cung cấp `libmpv-2.dll` và `yt-dlp.exe`).
- Phím media: `souvlaki`. Tray: `tray-icon`. Discord: `discord-rich-presence`.
- Đăng nhập: cửa sổ WebView2 **chỉ tồn tại trong lúc đăng nhập**, người dùng tự nhập tài khoản, app lấy cookie qua API cookie của WebView2 (gồm cả HttpOnly) rồi đóng hẳn. Lưu bằng Windows Credential Manager. Khi phát, ghi file cookie tạm cho yt-dlp trong thư mục dữ liệu riêng của app và xóa ngay sau khi dùng. Phương án dự phòng nếu Google chặn đăng nhập nhúng: dán cookie thủ công. Không làm đăng nhập qua trình duyệt mặc định hay tiện ích mở rộng (đã cân nhắc và loại).
- Release profile: `opt-level="s"`, `lto=true`, `codegen-units=1`, `strip=true`, `panic="abort"`.

## Tính năng
| Nhóm | Phạm vi |
|---|---|
| Tìm kiếm, trang chủ, đề xuất, mixes | Có |
| Thư viện, playlist, bài đã thích, like/unlike | Có (cần cookie) |
| Radio, hàng chờ, tự phát bài tiếp | Có |
| Lịch sử nghe, trang nghệ sĩ, album | Có |
| Phím media, tray, phím tắt, Discord RPC, mini player | Có |
| Podcast | Ưu tiên thấp, làm sau |
| Tải nhạc offline, lưu audio lâu dài | **KHÔNG** |
| Chặn quảng cáo | **KHÔNG** (Premium đã không có quảng cáo) |
| Xem video, upload nhạc cá nhân | **KHÔNG** (ngoài phạm vi) |

## Giao diện (cảm hứng Apple Music)
- Sidebar trái: Nghe ngay, Duyệt, Thư viện, Playlist. Thanh player cố định phía dưới.
- Trang "Đang phát": ảnh bìa lớn bo góc đổ bóng, lyric bên phải, chuyển cảnh mượt.
- Nền động: lấy màu chủ đạo từ ảnh bìa, gradient mờ, đổi mượt khi đổi bài. Về sau nâng lên shader chuyển động chậm, render độ phân giải thấp (khoảng 1/4) rồi phóng lên.
- Chế độ sáng/tối theo hệ thống. Thumbnail nhỏ (khoảng 120px), cache xuống đĩa, giải mã một lần.
- **Chỉ vẽ lại khi có thay đổi**, thanh tiến trình cập nhật khoảng 2 lần/giây.

## Lyric
**Chuỗi fallback** (mỗi nguồn là một provider sau `trait LyricsProvider`, dừng ở nguồn đầu tiên đạt chất lượng):
1. Cache trên đĩa (khóa theo hash của tên bài + ca sĩ + độ dài)
2. Lyric từng từ (TTML, QRC, KRC, YRC)
3. LRC theo dòng: LRCLIB trước, rồi QQ Music, NetEase, Kugou
4. Lyric thường không timestamp (hiện tĩnh), lấy từ chính YouTube Music nếu có

**Khớp bài**: chuẩn hóa tên (bỏ "Remastered", "feat.", "Official Audio", dấu câu), so mờ bằng `strsim`, đối chiếu độ dài với dung sai 2-3 giây, cho chỉnh offset thủ công và nhớ theo bài.

**Nguồn không chính thức** (QQ, NetEase, Kugou) là tùy chọn, tách riêng để có thể tắt. Tự viết parser, **không sao chép code** từ BetterLyrics hay Lyricify; chỉ tham khảo ý tưởng và định dạng.

**Lời dịch**: chỉ dùng bản **có sẵn từ provider**. Không có thì không hiện. Không dịch máy, không model offline.

**Phiên âm** (crate `translit`):
- Nhận diện chữ viết theo dải Unicode từng dòng. Chỉ hỗ trợ **tiếng Trung và tiếng Hàn**; chữ viết khác dùng bộ chuyển chung nhỏ làm dự phòng.
- Tiếng Trung: pinyin có dấu thanh, tách từ trước khi tra để xử lý chữ đa âm, hỗ trợ giản thể và phồn thể. Bài tiếng Quảng Đông thì tắt pinyin thay vì hiện sai.
- Tiếng Hàn: Revised Romanization, **áp dụng quy tắc biến âm** (nối âm, mũi hóa, âm căng) để ra cách đọc thực tế. Phần phiên âm phải gán đúng về từng khối chữ để tô sáng khớp thời gian.
- Ưu tiên phiên âm có sẵn từ provider, chỉ tự chuyển khi không có.
- Cache cùng file lyric. Tự chuyển một lần cho cả bài.
- Tùy chọn sau: âm Hán-Việt (từ Unihan). Ngoài phạm vi: tiếng Nhật, Jyutping.

**Hiển thị**: mỗi dòng tối đa 3 lớp (gốc, phiên âm, lời dịch), bật tắt độc lập. Công tắc nhanh: Gốc / Gốc + phiên âm / Gốc + phiên âm + dịch.

**Hiệu ứng, 3 preset**:
- Đầy đủ (mặc định): cuộn mượt đến dòng hiện tại, dòng đang hát to và sáng, dòng khác mờ theo khoảng cách, tô sáng từng từ nếu có dữ liệu, nền shader.
- Nhẹ: cuộn mượt và đổi độ sáng, nền gradient tĩnh.
- Tắt: chỉ đổi màu dòng hiện tại.
- Chỉ chạy animation khoảng 300-500 ms lúc chuyển dòng. Tô sáng từng từ giới hạn khoảng 30 fps. Tạm dừng shader và animation khi cửa sổ thu nhỏ, bị che hoặc máy ở chế độ tiết kiệm pin.
- Dữ liệu từng từ thì tô từng từ, chỉ có LRC thì tô theo dòng, không có timestamp thì hiện chữ tĩnh.

## Rủi ro đã chấp nhận
- API không chính thức và yt-dlp hay hỏng khi YouTube đổi; cần cập nhật thường xuyên.
- Dùng cookie Premium với client không chính thức có rủi ro nhỏ cho tài khoản. Vì vậy: tần suất request thấp, có cache, dừng ngay khi thấy captcha hoặc yêu cầu xác minh.
- Dùng cá nhân. Không phát hành công khai khi chưa xem lại vấn đề pháp lý (ToS, DMCA, nhãn hiệu).

## Cập nhật quyết định giao diện (thay thế các mục cũ nếu mâu thuẫn)
- Thiết kế chốt: `.agents/skills/yourust-ui-design/references/final-design.md` (kiểu A, khung phẳng trên nền mờ, thanh player 112 px, cột hàng chờ bên phải, lyric song ngữ có nhòe theo khoảng cách, hệ thống theme).
- Preset "Đầy đủ" là mặc định và ưu tiên đẹp; RAM trần tạm 300-400 MB, tối ưu sau ở T13. Preset Nhẹ và Tắt giữ 40-80 MB. Ở mọi preset, dừng hiệu ứng khi cửa sổ không nhìn thấy.
- Công tắc Bài hát/Video có trong giao diện nhưng tab Video bị vô hiệu cho tới khi làm tính năng video.
- Nút Karaoke riêng bị bỏ (lyric là tab/vùng mặc định của trang Đang phát).
- **Dùng như YouTube Music:** trang Nghe ngay hiển thị đúng trang chủ YouTube Music của tài khoản (kệ, chip tâm trạng, tải thêm bằng continuation); phát một bài từ trang chủ hay tìm kiếm thì điền hàng chờ bằng radio của bài đó. Số lượt phát hiển thị là của dịch vụ, không đếm cục bộ.
