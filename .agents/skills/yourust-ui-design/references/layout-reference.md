> **Đã được thay thế bởi `final-design.md` ở phần bố cục tổng.** Chủ dự án đã chọn khung phẳng trên nền mờ thay cho thẻ nổi. File này chỉ còn là tư liệu lịch sử; khi mâu thuẫn, `final-design.md` thắng.

# Bố cục tham khảo: kiểu "thẻ nổi" của một trình phát nhạc native

Nguồn: ảnh chụp màn hình mà chủ dự án đính kèm (một trình phát nhạc native cho YouTube Music viết bằng Rust + Slint). Ảnh này là **tham khảo bố cục và cảm giác**, không phải bản để sao chép.

## Giới hạn khi tham khảo (bắt buộc)
- Chỉ lấy ý tưởng bố cục, tỷ lệ, cách phân cấp. KHÔNG sao chép logo, tên, biểu tượng, hình ảnh hay mã nguồn của dự án đó (giấy phép GPLv3 của họ không tương thích nếu chép vào).
- Biểu tượng, màu, tên "YouRust", chuỗi tiếng Việt: của riêng ta.
- Không dựng lại từng pixel; mục tiêu là cùng "ngôn ngữ", không phải bản sao.

## Bố cục tổng (nên áp dụng)
Ba "thẻ" bo góc nổi trên nền tối, cách nhau một khoảng nhỏ, thay vì các vùng dính sát nhau:
1. **Thẻ sidebar** bên trái.
2. **Thẻ nội dung chính** bên phải sidebar (có thanh trên cùng riêng).
3. **Thẻ player** nằm ngang dưới cùng, chiếm hết chiều rộng.
Khoảng cách giữa các thẻ và lề ngoài khoảng 10 px; bo góc thẻ khoảng 16-18 px. Nền ngoài cùng là màu tối pha nhẹ sắc của ảnh bìa đang phát; các thẻ sáng hơn nền một bậc.

## Sidebar
- Đầu: logo nhỏ + tên app.
- Nhóm điều hướng: Nghe ngay, Khám phá, Thư viện, Cài đặt (biểu tượng nét mảnh, chữ vừa).
- Mục nổi bật "Bài đã thích": thẻ nền nhạt hơn, biểu tượng trái tim trong ô vuông bo góc màu nhấn.
- Các nhóm cuộn được bên dưới, mỗi nhóm có nhãn nhỏ viết hoa, giãn chữ: NGHỆ SĨ (ảnh tròn 34-36 px), ALBUM (ảnh vuông bo nhẹ), PLAYLIST. Ảnh tải lười, cache thumbnail, chỉ tải phần đang nhìn thấy.

## Thanh trên của thẻ nội dung
Nút quay lại bên trái; **ô tìm kiếm hình viên thuốc ở giữa, luôn hiện**; nút phụ bên phải (tài khoản hoặc chế độ). Nhờ vậy không cần trang Tìm kiếm riêng để bắt đầu tìm.

## Trang Đang phát (điểm chính)
Hai cột trong thẻ nội dung:
- **Cột trái**: ảnh bìa lớn (khoảng 400-480 px, bo góc ~16, đổ **ánh sáng màu theo ảnh bìa** quanh viền, tức là bóng màu mờ, không phải bóng đen). Dưới ảnh, căn giữa: tên bài (đậm, lớn), nghệ sĩ, rồi một dòng nhỏ mờ "album · năm".
- **Cột phải**: một thẻ có **tab** ở đầu: TIẾP THEO / LỜI BÀI HÁT / LIÊN QUAN. Tab đang chọn có gạch chân màu nhấn dày 2 px. Mặc định của YouRust: tab **LỜI BÀI HÁT**.
  - Tab Tiếp theo: dòng nhỏ "Đang phát từ hàng chờ" và công tắc Tự động phát; bài đang phát là thẻ tô nhạt màu nhấn có dấu hiệu đang phát; các bài sau là hàng 44-56 px (ảnh vuông, tên, nghệ sĩ mờ, **thời lượng căn phải màu mờ**).
  - Tab Lời bài hát: vùng lyric theo skill này (dòng hiện tại to, đậm; các dòng khác mờ dần); công cụ kỹ thuật (nguồn lyric, lệch thời gian, bật tắt phiên âm và dịch) nằm ở một nút menu nhỏ trên đầu tab, **không bao giờ đè lên lyric**.
  - Tab Liên quan: gợi ý bài, nghệ sĩ.
- Một chế độ **lyric toàn khung** (ẩn cột ảnh, lyric chiếm cả thẻ) là tùy chọn, bật bằng nút.

## Thanh player dưới (thẻ ngang)
- **Trái**: ảnh bìa nhỏ (khoảng 56 px), tên bài, nghệ sĩ, nút tim.
- **Giữa**: hàng nút (ngẫu nhiên, trước, **phát/tạm dừng là nút tròn lớn tô màu nhấn**, sau, lặp), và dưới nó **thanh tiến trình mảnh** có thời gian hiện tại ở trái, tổng thời gian ở phải. Thanh dài, kéo hoặc bấm để tua.
- **Phải**: nút hàng chờ, âm lượng (thanh trượt ngắn). Thêm nút lyric nhanh và mini player.
- Chiều cao khoảng 84 px.

## Màu và chiều sâu
- Một màu nhấn duy nhất cho: nút phát chính, thanh tiến trình, gạch chân tab, dòng đang phát, công tắc bật. Mọi thứ khác trung tính. (Bản hiện tại của dự án đang dùng quá nhiều chỗ màu đỏ; giảm lại.)
- Chữ phụ và thời lượng rất mờ nhưng vẫn đạt tương phản tối thiểu của tokens.
- Chiều sâu bằng bậc sáng của thẻ so với nền, và ánh sáng màu quanh ảnh bìa. Không kính mờ thời gian thực.

## Chi phí hiệu năng của các chi tiết trên
- Ánh sáng quanh ảnh bìa: **tính một lần khi đổi bài** từ ảnh đã thu nhỏ rồi làm mờ, lưu thành ảnh tĩnh; không blur theo thời gian thực.
- Nền pha màu theo ảnh bìa: gradient tĩnh (T7), nâng cấp shader ở T11 theo preset.
- Danh sách nghệ sĩ/album ở sidebar: tải lười, thumbnail nhỏ đã cache, giới hạn số ảnh giữ trong RAM.
- Tab chỉ dựng nội dung của tab đang mở.
