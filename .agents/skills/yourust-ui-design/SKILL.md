---
name: yourust-ui-design
description: Visual and UX design system for YouRust, a native Windows music player inspired by Apple Music but original, light and fast. Use whenever designing, building, restyling or reviewing any YouRust screen or component (sidebar, player bar, home, search, library, album/artist pages, Now Playing, lyric view, queue, mini player, login, settings), choosing colors, fonts, spacing, icons, motion or dark/light themes, or when asked to make the UI prettier, more polished or more Apple-like (tasks T4, T7, T11, T12). Works for iced or Slint because tokens are framework-neutral. Make sure to use this skill before writing any UI code.
---

# YouRust: thiết kế giao diện

Mục tiêu: đẹp kiểu Apple Music (sạch, ảnh bìa là nhân vật chính, lyric lớn, chuyển động mượt) nhưng **tự thiết kế**, và vẫn **siêu nhẹ**. Luật hiệu năng nằm ở skill `yourust-lightweight-ui` và SPEC.md; khi mâu thuẫn, hiệu năng thắng.

## Nguyên tắc
0. **Preset "Đầy đủ" ưu tiên đẹp** (xem mục 11 của final-design.md); preset Nhẹ/Tắt ưu tiên nhẹ.
1. **Ảnh bìa dẫn dắt**: màu nhấn và nền đổi theo ảnh bìa, phần còn lại trung tính.
2. **Ít thứ, nhiều khoảng thở**: ít viền, ít đường kẻ; phân tầng bằng độ sáng nền, không bằng đổ bóng nặng.
3. **Chữ là thành phần chính**: phân cấp bằng cỡ chữ và độ đậm, không bằng nhiều màu.
4. **Chuyển động có mục đích**: chỉ để chỉ ra thay đổi (đổi bài, chuyển dòng lyric, mở trang). Không trang trí liên tục.
5. **Rẻ trước, đẹp sau**: ưu tiên màu, chữ, khoảng cách, bo góc (gần như miễn phí). Hiệu ứng tốn GPU là tùy chọn, theo preset.
6. **Không sao chép Apple**: không dùng font SF, biểu tượng, hình ảnh hay tên "Apple Music". Chỉ lấy cảm hứng về bố cục và cảm giác.

## Quy trình mỗi lần làm giao diện
1. Đọc `references/final-design.md` (THIẾT KẾ CHỐT, thắng khi mâu thuẫn), rồi `references/design-tokens.json` (nguồn sự thật duy nhất về màu, chữ, khoảng cách, chuyển động) và `references/screens.md` cho màn hình cần làm.
2. Tạo hoặc cập nhật **một module theme** trong code ánh xạ từ tokens; mọi màu, cỡ chữ, khoảng cách phải lấy từ đó, không viết số trực tiếp trong từng widget. Đổi framework UI thì chỉ viết lại phần ánh xạ.
3. Dựng màn hình với **đủ trạng thái**: bình thường, đang tải (khung xương), rỗng, lỗi, mất mạng; hover, nhấn, focus bàn phím, vô hiệu.
4. Kiểm tra bằng ảnh chụp **chỉ cửa sổ của app** (không chụp toàn màn hình, vì có thể lộ nội dung khác của người dùng; chụp toàn màn hình cần xin phép). Lưu vào `docs/screens/` trong dự án. Chụp tối thiểu: sáng và tối; 100% và 150% DPI; cỡ cửa sổ nhỏ nhất; lyric dài tiếng Việt có dấu, tiếng Trung và tiếng Hàn.
5. Tự rà theo `references/review-checklist.md`, sửa lỗi rõ ràng (tính vào giới hạn 3 lần thử).
6. Đo RAM/CPU theo `yourust-lightweight-ui` nếu thay đổi đụng vào animation, ảnh hoặc shader.
7. Báo cáo kèm đường dẫn ảnh chụp, những chỗ chưa đạt và đề xuất.

## Phông chữ (không nhúng để giữ app nhẹ)
- Chính: `Segoe UI Variable` (Windows 11), dự phòng `Segoe UI`. Hỗ trợ đầy đủ dấu tiếng Việt.
- Lyric tiếng Trung: `Microsoft YaHei UI`; tiếng Hàn: `Malgun Gothic`; đặt làm font dự phòng theo chữ viết của dòng.
- Kiểm tra dấu tiếng Việt không bị cắt (chiều cao dòng tối thiểu 1.3 cho chữ nhỏ).

## Biểu tượng
Bộ biểu tượng SVG đơn giản nét đều (khoảng 20-24 biểu tượng cần thiết), vẽ một lần rồi cache. Dùng bộ có giấy phép cho phép (ví dụ Lucide, kiểm tra giấy phép trước khi dùng) hoặc tự vẽ. Không dùng biểu tượng của Apple, Google hay YouTube.

## Màu nhấn theo ảnh bìa
Thu ảnh xuống khoảng 32 px, lấy màu nổi bật; ép độ bão hòa và độ sáng vào khoảng cho phép trong tokens; kiểm tra độ tương phản của chữ trên nền (tối thiểu 4.5:1, tính bằng code); nếu không đạt thì làm tối nền hoặc lùi về màu nhấn mặc định. Chọn chữ trắng hay gần đen trên nút nhấn tùy theo độ tương phản cao hơn.

## Khi dùng chung skill khác
Nếu skill `ui-ux-pro-max` được cài, chỉ dùng nó để tham khảo hướng phong cách và danh sách lỗi UX thường gặp; bỏ mọi thứ chỉ dành cho web. Skill này và SPEC.md thắng khi mâu thuẫn.
