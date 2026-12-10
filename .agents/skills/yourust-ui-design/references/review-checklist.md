# Danh sách rà soát giao diện

Đánh dấu từng mục trong báo cáo. Mục nào chưa đạt thì ghi rõ lý do.

## Thị giác
- [ ] Mọi màu, cỡ chữ, khoảng cách, bo góc lấy từ module theme (không số "cứng" trong widget).
- [ ] Phân cấp chữ rõ ràng; không quá 3 cỡ chữ trong một vùng.
- [ ] Khoảng cách theo thang 4 px; căn lề thẳng hàng.
- [ ] Ảnh bìa bo góc đúng, không méo; ảnh 16:9 có viền đen đã được cắt vuông.
- [ ] Không dùng font, biểu tượng hay hình của Apple/Google/YouTube.

## Màu và tương phản (đo bằng code, không bằng mắt)
- [ ] Chữ thường >= 4.5:1; chữ lớn và biểu tượng >= 3:1, ở cả sáng và tối.
- [ ] Chữ trên nền gradient theo ảnh bìa vẫn đạt tối thiểu với ảnh sáng, tối và nhiều màu.
- [ ] Màu nhấn lấy từ ảnh đã bị ép vào khoảng cho phép; có fallback.
- [ ] Không chỉ dùng màu để truyền đạt trạng thái (kèm biểu tượng hoặc chữ).

## Chữ và ngôn ngữ
- [ ] Dấu tiếng Việt không bị cắt ở mọi cỡ.
- [ ] Lyric tiếng Trung và tiếng Hàn dùng font dự phòng đúng; không hiện ô vuông.
- [ ] Dòng dài tự xuống hàng hoặc cắt bằng dấu ba chấm có chủ ý; tên bài rất dài không phá bố cục.
- [ ] Chuỗi giao diện nằm ở một nơi, sẵn sàng đổi ngôn ngữ.

## Bố cục và DPI
- [ ] Đẹp ở cửa sổ nhỏ nhất (900x600), cửa sổ rộng và toàn màn hình.
- [ ] Đúng ở 100%, 125%, 150%, 200% DPI; ảnh và biểu tượng không mờ.
- [ ] Hai cột chuyển một cột đúng ngưỡng; sidebar thu gọn đúng ngưỡng.

## Trạng thái và tương tác
- [ ] Có đủ: tải, rỗng, lỗi, mất mạng cho mọi màn hình dữ liệu.
- [ ] Hover, nhấn, focus, vô hiệu rõ ràng; vòng focus nhìn thấy được.
- [ ] Phần tử đang focus bàn phím không bị thanh player, tiêu đề cố định hay dock nổi che khuất (Focus Not Obscured).
- [ ] Chế độ mặc định dùng bề mặt phẳng phân tầng nhẹ; hiệu ứng kính mờ / Liquid Glass chỉ là tùy chọn tắt mặc định.
- [ ] Dùng được hoàn toàn bằng bàn phím; vùng bấm tối thiểu 32 px.
- [ ] Không có chuyển động chạy mãi khi không có thay đổi.

## Chuyển động
- [ ] Thời lượng và đường cong lấy từ tokens.
- [ ] Tôn trọng cài đặt hiệu ứng động của Windows (tắt thì chuyển tức thì hoặc mờ dần 100 ms).
- [ ] Animation dừng khi cửa sổ thu nhỏ, bị che, tiết kiệm pin hoặc ẩn xuống tray.
- [ ] Preset Đầy đủ / Nhẹ / Tắt hoạt động đúng.

## Hiệu năng (xem yourust-lightweight-ui)
- [ ] CPU gần 0% khi đứng yên; RAM trong ngân sách; số đo ghi vào PROGRESS.md.
- [ ] Không có blur thời gian thực; shader nền ở độ phân giải thấp; thumbnail đã cache.

## Bằng chứng
- [ ] Ảnh chụp chỉ cửa sổ app ở `docs/screens/` cho: sáng, tối, 100% và 150% DPI, cỡ nhỏ nhất, lyric Việt/Trung/Hàn.
