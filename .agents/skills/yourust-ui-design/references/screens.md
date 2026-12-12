# Màn hình và thành phần

**Đọc thêm `layout-reference.md`** (bố cục kiểu thẻ nổi lấy từ ảnh tham khảo). Khi có mâu thuẫn giữa file này và layout-reference.md, layout-reference.md thắng ở phần bố cục tổng, sidebar, trang Đang phát và thanh player.

Ngôn ngữ giao diện mặc định: tiếng Việt (đặt chuỗi ở một nơi để dễ đổi). Mọi màn hình phải có đủ trạng thái: **bình thường, đang tải (khung xương), rỗng, lỗi, mất mạng**.

## Khung chính
- **Sidebar trái** (220 px; thu còn 64 px chỉ biểu tượng khi cửa sổ hẹp): Nghe ngay, Duyệt, Thư viện, Tìm kiếm, rồi danh sách playlist cuộn được. Mục đang chọn tô bằng nền `surfaceHover` và màu nhấn ở biểu tượng.
- **Thanh player dưới** (cao 76 px, luôn hiện): ảnh bìa nhỏ + tên bài + nghệ sĩ (bấm mở Đang phát) | điều khiển giữa (trước, phát/tạm dừng, sau, ngẫu nhiên, lặp) + thanh tiến trình | phải: lyric nhanh, hàng chờ, âm lượng.
- **Vùng nội dung**: cuộn dọc, lề 24-32 px, tiêu đề trang cỡ `headline`.

## Nghe ngay (Home)
Các hàng ngang cuộn: tiếp tục nghe, mix, đề xuất, nghệ sĩ. Thẻ album 160 px, ảnh bo `cover`, dưới ảnh là 2 dòng chữ (tên, phụ đề). Tải trước vài thẻ đầu, còn lại tải lười khi cuộn tới. Khung xương hình chữ nhật mờ khi đang tải.

## Tìm kiếm
Ô tìm kiếm lớn ở đầu trang, tìm khi dừng gõ khoảng 300 ms. Kết quả chia nhóm: Hàng đầu, Bài hát, Album, Nghệ sĩ, Playlist. Hàng bài hát 56 px: ảnh 48, tên, nghệ sĩ, thời lượng; hover hiện nút phát và menu "...".

## Thư viện và Playlist
Tab (Bài đã thích, Playlist, Album, Nghệ sĩ). Danh sách dạng bảng gọn có sắp xếp. Đầu trang playlist/album: ảnh lớn (coverLarge) bên trái, tên và thông tin bên phải, nút Phát và Ngẫu nhiên.

## Nghệ sĩ / Album
Đầu trang có nền gradient theo ảnh; danh sách bài nổi bật; các hàng album ngang bên dưới.

## Đang phát (Now Playing)
- Từ 1000 px: hai cột. Trái: ảnh bìa lớn (tối đa 480 px, bo `coverLarge`, bóng tĩnh), tên bài, nghệ sĩ, thanh tiến trình, điều khiển. Phải: vùng lyric cuộn (rộng tối đa 720 px), dòng hiện tại luôn nằm khoảng 35-40% chiều cao từ trên.
- Dưới 1000 px: một cột; lyric thay thế vùng ảnh khi bật.
- Nền: gradient mờ từ ảnh bìa, đổi chéo 800 ms khi đổi bài.
- Lyric: 3 lớp (gốc, phiên âm, dịch) theo công tắc; preset hiệu ứng theo cài đặt. Bài không có lyric: hiện trạng thái rỗng nhẹ nhàng ("Chưa có lời bài hát"), không báo lỗi đỏ.
- Công tắc nhanh phía trên lyric: Gốc / Gốc + phiên âm / Gốc + phiên âm + dịch.

## Hàng chờ
Bảng trượt từ phải hoặc cột phụ: đang phát, tiếp theo, kéo thả sắp xếp, xóa. Không hiện thêm nhiều ảnh lớn.

## Mini player
Cửa sổ nhỏ 340x120: ảnh, tên, điều khiển cơ bản, một dòng lyric hiện tại. Luôn trên cùng là tùy chọn. Dừng mọi animation khi không có thay đổi.

## Đăng nhập
Màn hình ngắn gọn: logo chữ, một câu giải thích, nút "Đăng nhập" mở cửa sổ đăng nhập riêng. Trạng thái: chưa đăng nhập, đang chờ, thành công, thất bại có hướng dẫn thử lại, và liên kết "Dán cookie thủ công" ở dạng phụ. Không bao giờ hiện hay lưu mật khẩu.

## Cài đặt
Nhóm: Tài khoản, Giao diện (sáng/tối/theo hệ thống), Lyric (lớp hiển thị, preset hiệu ứng, bật nguồn không chính thức mặc định tắt), Phát nhạc, Phím tắt, Về ứng dụng (kèm dòng "không liên kết với YouTube/Google"). Công tắc và nhóm chọn đoạn (segmented) thay cho danh sách thả khi có ít lựa chọn.

## Thành phần chung và trạng thái
- Hàng bài hát, thẻ album, nút (chính tô màu nhấn, phụ viền mờ, biểu tượng), thanh trượt (tiến trình, âm lượng), công tắc, nhóm chọn đoạn, menu ngữ cảnh, khung xương, hộp thoại xác nhận (tự dựng trong app, gọn).
- Mỗi thành phần có: mặc định, hover, nhấn, focus bàn phím (vòng 2 px màu nhấn), vô hiệu, đang tải.
- Điều hướng đầy đủ bằng bàn phím: Tab/Shift+Tab, mũi tên trong danh sách, Space phát/tạm dừng, Enter mở.
