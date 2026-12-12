# Thiết kế chốt của YouRust (đọc file này TRƯỚC, nó thay thế phần bố cục "thẻ nổi" trong layout-reference.md)

Nguồn: quyết định của chủ dự án sau khi xem các bản mẫu và một video tham khảo (một app YouTube Music trên Windows đã đổi giao diện). **Chỉ lấy bố cục và cảm giác, không sao chép logo, tên, biểu tượng, hình ảnh hay mã nguồn.** Dữ liệu trong bản mẫu (tên bài, lời, ảnh) là dữ liệu giả.

Bản mẫu bố cục: artboard "Cửa sổ theo mẫu video" trong canvas thiết kế mà chủ dự án có (nếu có ảnh đính kèm trong prompt thì bám theo ảnh). Các trang khác (Nghe ngay, Tìm kiếm, Playlist, Cài đặt) đã vẽ ở dạng thẻ nổi cũ: bỏ phần thẻ nổi, giữ nội dung và áp dụng khung phẳng dưới đây.

## 0. Quyết định chính
1. **Kiểu A, phẳng trên nền mờ**: một nền gradient mờ theo màu ảnh bìa phủ toàn cửa sổ; sidebar, cột hàng chờ và thanh player chỉ là lớp tối mờ trong suốt phủ lên nền, không có thẻ bo góc nổi.
2. **Preset "Đầy đủ" là mặc định và được phép dùng đủ hiệu ứng** (nền động, nhòe theo khoảng cách, glow, tô từng từ). Ưu tiên đẹp, nhưng vẫn phải có các chốt an toàn ở mục 11.
3. Màu nhấn trắng (nút chính, tiến trình, dòng đang hát); riêng công tắc bật dùng cam san hô `#ff8a65`. Màu chủ đạo của nền đổi theo ảnh bìa.
4. **Dùng như YouTube Music:** Trang chủ, Khám phá, Thư viện, hàng chờ/tự động phát lấy dữ liệu từ dịch vụ (xem mục 6 và 10), không tự chế nội dung.
5. **Màn hình Đang phát là lớp phủ toàn cửa sổ** mở từ nút Lời bài hát ở thanh player (mục 4), kiểu Apple Music.
6. Video: công tắc Bài hát/Video có trong thiết kế nhưng **tab Video bị vô hiệu** cho tới khi có tính năng video.

## 1. Khung cửa sổ
- **Thanh tiêu đề (cao 40 px)**, một hàng: trái là logo chữ "YouRust" + nút Quay lại/Tiến tới/Tải lại (ở màn hình Đang phát thay bằng một nút mũi tên xuống để thu gọn); **giữa là ô tìm kiếm hình viên thuốc** (rộng tối đa 380-420 px, luôn hiện); phải là **ảnh đại diện tròn 24 px** (hoặc nút "Đăng nhập" nếu chưa đăng nhập) rồi ba nút cửa sổ. Kéo thanh này để di chuyển cửa sổ.
- **Sidebar (rộng 200 px, phẳng, nền đen mờ ~16%)**: Nghe ngay, Khám phá, Thư viện (mục đang chọn là nền trắng mờ 14%); nhóm "DANH SÁCH PHÁT" với "Nhạc đã thích" (ô vuông tô màu) rồi playlist của người dùng (cuộn được); **Cài đặt ở đáy sidebar**. Dưới 1000 px: thu còn 64 px chỉ có biểu tượng.
- **Vùng nội dung** ở giữa, cuộn dọc, lề 28-48 px.
- **Cột hàng chờ bên phải (rộng 280 px, nền đen mờ ~20%)**, mở/đóng bằng nút trên thanh player (220 ms). Tự đóng khi cửa sổ dưới 1100 px.
- **Thanh player dưới (cao 112 px, nền đen mờ ~30%)** chiếm trọn chiều ngang, xem mục 3.

## 2. Nền
- Gradient 135° từ màu ảnh bìa (tối ở góc trên trái, sáng hơn ở góc dưới phải), luôn kiểm tra tương phản chữ bằng code.
- Đổi bài: chuyển chéo 800 ms. Preset Đầy đủ: nền chuyển động rất chậm (shader, độ phân giải thấp rồi phóng lên). Preset Nhẹ: gradient tĩnh. Preset Tắt: màu phẳng.
- Trang không phải Đang phát vẫn dùng cùng nền của bài đang phát (nếu chưa phát gì thì dùng gradient mặc định tím hồng).

## 3. Thanh player dưới
- **Đường tiến trình mảnh (3 px) chạy dọc mép trên của cả thanh**, tô trắng; rê chuột lên thì dày 6 px, hiện mốc thời gian, bấm hoặc kéo để tua.
- **Trái (rộng ~340 px)**: ảnh bìa vuông 112 px **khít mép trái và mép trên/dưới của thanh** (không lề), rồi tên bài (18 px đậm), nghệ sĩ (14 px, mờ), nút **tim** (thích/bỏ thích, có hiệu ứng nảy nhẹ khi thích). Bấm vào ảnh bìa hoặc tên bài cũng mở màn hình Đang phát; bấm tên nghệ sĩ mở trang nghệ sĩ.
- **Giữa (rộng ~500 px)**: hàng nút Bài trước, **Phát/Tạm dừng (tròn trắng 54 px, chữ tím đậm)**, Bài sau, nút **Chế độ phát**; bên dưới là thời gian hiện tại / tổng.
- **Chế độ phát là một nút bấm đổi vòng 4 trạng thái**: Tắt lặp (mặc định, biểu tượng lặp gạch chéo) → Lặp mãi → Lặp 1 lần (lặp có số 1, phát lại đúng một lần rồi chuyển bài) → Đảo bài (biểu tượng ngẫu nhiên) → quay về Tắt lặp. Lưu lựa chọn.
- **Phải (rộng ~300 px)**: nút **Lời bài hát** (mở/đóng màn hình Đang phát, nền sáng nhạt khi đang mở), nút Nghệ sĩ, nút Hàng chờ (bật/tắt cột bên phải, sáng lên khi đang mở), biểu tượng âm lượng (bấm = tắt tiếng) + thanh âm lượng (lăn chuột để đổi).
- Mọi nút có nhãn trợ năng và gợi ý khi rê chuột.

## 4. Màn hình Đang phát (lớp phủ toàn cửa sổ)
- **Mở**: bấm nút Lời bài hát ở thanh player, hoặc bấm ảnh bìa/tên bài ở thanh player. Một lớp phủ **nổi lên từ phía dưới và phủ kín cửa sổ trong khoảng 400-500 ms**; ảnh bìa và lyric hiện dần (mờ vào, ảnh bìa phóng nhẹ từ 96% lên 100%). Khi mở, **sidebar, nội dung trang và cột hàng chờ ẩn đi**, thanh player dưới vẫn còn (nút Lời bài hát sáng lên).
- **Đóng**: bấm lại nút Lời bài hát, phím Esc, hoặc nút mũi tên xuống ở góc trên trái; lớp phủ hạ xuống cùng thời lượng. Nút Hàng chờ ở thanh dưới vẫn mở được cột hàng chờ bên phải.
- Nền của lớp phủ là gradient/shader theo ảnh bìa như mục 2; thanh tiêu đề chỉ còn nút thu gọn, ảnh đại diện và các nút cửa sổ.
- **Cột trái (rộng ~300-380 px, canh giữa theo chiều dọc)**: công tắc **Bài hát | Video** ở trên cùng (Video bị vô hiệu), **ảnh bìa lớn bo 14-16 px có ánh sáng màu quanh viền**, và dưới ảnh là tên bài + nghệ sĩ (căn trái, cỡ 20/14 px).
- **Cột phải: lyric, chiếm phần còn lại.** Mỗi dòng gồm: dòng gốc (đậm), **dòng phiên âm** (nhỏ, nếu bật), **dòng dịch** (nhỏ hơn, mờ hơn, nếu nhà cung cấp có sẵn). Dòng đang hát 40 px/dịch 20 px; dòng khác 28 px/dịch 17 px.
- **Hiệu ứng (preset Đầy đủ):** dòng đang hát sáng 100%, các dòng khác mờ dần theo khoảng cách (opacity 0.55 → 0.45 → 0.3) **và nhòe dần theo khoảng cách** (blur 0 → 1.2 → 2.5 → 4 px); cuộn mượt 400 ms, dòng đang hát neo khoảng 38% chiều cao; **tô sáng từng từ** nếu có dữ liệu từng từ, ngược lại tô theo dòng; chuyển cảnh ảnh bìa 250 ms.
- **Cuộn thủ công:** khi người dùng cuộn lyric bằng tay, tự cuộn theo bài tạm dừng và hiện nút **"Tiếp tục cuộn tự động"** (hình viên thuốc, góc dưới vùng lyric). Bấm nút hoặc sau 6 giây không thao tác thì quay lại tự cuộn.
- **Bấm vào một dòng** (có mốc thời gian) = tua tới dòng đó.
- **Nút menu nhỏ ở góc vùng lyric** chứa công cụ kỹ thuật: nguồn lyric đang dùng và đổi nguồn, chỉnh lệch thời gian (±0,1 s), bật/tắt từng lớp (gốc/phiên âm/dịch), cỡ chữ lyric. **Không bao giờ đè lên lyric.**
- Bài không có lyric: thông điệp nhẹ "Chưa có lời bài hát", không báo lỗi đỏ. Bài chỉ có chữ thường: hiện tĩnh, cuộn tay.

## 5. Cột hàng chờ (bên phải)
- Đầu cột: tiêu đề **"Tiếp theo"**, công tắc **"Tự động phát"** (tự thêm bài tương tự khi hết hàng chờ), nút xóa hàng chờ.
- Hàng: ảnh vuông 40 px, tên bài, nghệ sĩ, thời lượng căn phải; bài đang phát tô nền trắng mờ 14% và có chỉ báo đang phát; rê chuột hiện nút xóa và tay cầm kéo thả để sắp xếp; bấm hai lần = phát ngay.
- Danh sách ảo hóa (chỉ dựng hàng đang nhìn thấy), thumbnail 40 px lấy từ cache.

## 6. Trang Nghe ngay (Home): lấy dữ liệu từ trang chủ YouTube Music
Mục đích của app là **dùng như YouTube Music**, nên trang này hiển thị **đúng nội dung trang chủ của tài khoản đang đăng nhập** (cùng các mục, cùng thứ tự, cá nhân hóa theo tài khoản), chỉ khác giao diện.
- **Dữ liệu**: gọi endpoint trang chủ của dịch vụ, nhận danh sách "kệ" (shelf) gồm tiêu đề + các mục; **không viết cứng tên mục** vì tiêu đề thay đổi theo ngôn ngữ và người dùng. Tải thêm các kệ bằng **continuation** khi người dùng cuộn gần cuối (tải lười). Kiểm tra thư viện client đang dùng đã hỗ trợ continuation chưa; nếu chưa thì gọi trực tiếp cùng endpoint.
- **Chip tâm trạng ở đầu trang** (Nạp năng lượng, Vui nhộn, Thư giãn, Tập thể dục, Trên đường đi làm, Tiệc tùng, Tập trung, Lãng mạn, Buồn, Dễ ngủ...) lấy từ chính phản hồi trang chủ; chọn một chip thì gọi lại trang chủ với tham số của chip đó, bỏ chọn thì về trang chủ thường. Nếu thư viện chưa hỗ trợ chip thì agent báo cáo và tạm ẩn hàng chip, không tự bịa danh sách.
- **Chọn kiểu hiển thị theo loại nội dung của kệ, không theo tên kệ:**
  - Kệ gồm các **bài hát dạng hàng chọn nhanh** (nhiều hàng, mỗi hàng có ảnh, tên, nghệ sĩ và, nếu dữ liệu có, **số lượt phát của dịch vụ**, ví dụ "74 N lượt phát") → **lưới 3 cột hàng nhỏ 44 px**, nút tim ở cuối hàng.
  - Kệ gồm **album, playlist, mix, nghệ sĩ, video, đĩa đơn** → **hàng thẻ vuông 150 px** cuộn ngang, có mũi tên trái/phải ở góc tiêu đề; thẻ nghệ sĩ có ảnh tròn.
  - Kệ "Nghe lại" (nội dung vừa nghe) dùng hàng thẻ.
- **Bấm vào một mục:** bài hát = phát ngay và **điền hàng chờ bằng radio/bài tương tự của bài đó** (giống YouTube Music), album/playlist/nghệ sĩ = mở trang tương ứng, mix/radio = phát hàng chờ của mix đó. Nút tim thích/bỏ thích đồng bộ với tài khoản.
- **Làm mới:** nút Tải lại trên thanh tiêu đề tải lại trang chủ. Cache phản hồi trang chủ khoảng 10 phút; khi mất mạng hiện bản cache gần nhất kèm dải thông báo nhẹ.
- **Chưa đăng nhập:** hiện trang chủ công khai nếu dịch vụ trả về (agent kiểm tra), kèm lời mời đăng nhập để có nội dung cá nhân hóa. Giới hạn tần suất request, không tải lại liên tục.
- Trạng thái tải: khung xương mờ theo hình dạng từng kệ. Lỗi/mất mạng: thông điệp nhẹ có nút Thử lại.

## 7. Các trang khác
- **Tìm kiếm** (kết quả hiện ngay dưới ô tìm kiếm trên thanh tiêu đề, tìm khi dừng gõ 300 ms): nhóm lọc (Tất cả, Bài hát, Album, Nghệ sĩ, Playlist), thẻ "Kết quả hàng đầu", danh sách bài (hàng 52 px).
- **Thư viện / Playlist / Album / Nghệ sĩ**: đầu trang ảnh lớn có nền gradient theo ảnh, nút Phát (trắng) và Ngẫu nhiên, danh sách bài dạng bảng gọn có hàng đang phát tô sáng. Làm theo `screens.md`, chuyển sang khung phẳng.
- **Đăng nhập**: xem skill `yourust-auth-playback`; nút "Đăng nhập" ở góc phải thanh tiêu đề thay cho ảnh đại diện khi chưa đăng nhập; menu ảnh đại diện (tên, handle, Cài đặt, Đăng xuất). Ảnh đại diện, tên, handle lấy từ thông tin tài khoản của dịch vụ, tải một lần và cache.

## 8. Cài đặt
- **Điều hướng bên trái** + ô "Tìm trong cài đặt": Tài khoản, Phát nhạc, Lời bài hát, Giao diện, Kết nối, Chung, Phím tắt, Giới thiệu.
- **Giao diện**: **lưới thẻ theme** (ảnh xem trước + tên, thẻ đang dùng có viền sáng, bấm là áp dụng ngay không cần khởi động lại); thêm công tắc Sáng/Tối/Hệ thống và lựa chọn preset hiệu ứng (Đầy đủ/Nhẹ/Tắt).
- **Lời bài hát**: lớp hiển thị (phiên âm, dịch), cỡ chữ, thứ tự ưu tiên nguồn lyric, bật nguồn không chính thức (mặc định tắt).
- **Phát nhạc**: tự động phát, chế độ phát mặc định, chuyển bài mượt, âm lượng mặc định.
- **Kết nối**: Discord Rich Presence (khi làm T12).
- **Giới thiệu**: phiên bản, giấy phép, dòng "không liên kết với YouTube/Google", xóa cache cục bộ.

## 9. Hệ thống theme
- Một theme = một bộ tokens (màu, bán kính, độ mờ lớp phủ) + vài cờ (nền có động không, mức nhòe). Theme chỉ đổi tokens và cờ, **không đổi bố cục hay logic**.
- Bản đầu có 5 theme: **YouRust** (mặc định, kiểu A), **Tối giản** (nền một màu phẳng, ít hiệu ứng), **Kính** (lớp phủ trong hơn, nhòe nhiều hơn), **Sáng**, **Tương phản cao**. Thêm theme mới = thêm một file tokens.
- Mỗi theme phải qua kiểm tra độ tương phản bằng code. Ảnh xem trước của theme tạo từ một màn hình mẫu thu nhỏ khi build hoặc khi mở trang Giao diện lần đầu, rồi cache.

## 10. Nguồn dữ liệu của từng trang (để dùng như YouTube Music)
Mọi trang lấy dữ liệu từ dịch vụ, qua `trait MusicSource`, có cache và giới hạn tần suất. Agent kiểm tra từng chức năng mà thư viện client hỗ trợ; chỗ nào chưa có thì báo cáo trước khi tự viết.
| Trang hoặc chức năng | Dữ liệu cần |
|---|---|
| Nghe ngay | Trang chủ: kệ, chip tâm trạng, continuation |
| Khám phá | Mới phát hành, bảng xếp hạng, tâm trạng và thể loại |
| Thư viện | Bài đã thích, playlist, album, nghệ sĩ đã đăng ký, lịch sử nghe |
| Tìm kiếm | Tìm kiếm có nhóm kết quả, gợi ý khi gõ |
| Hàng chờ / Tự động phát | Danh sách "tiếp theo" (radio) của bài đang phát |
| Lyric | Lyric từ nhiều nguồn (xem skill yourust-lyrics) |
| Tài khoản | Tên, handle, ảnh đại diện |
Số lượt phát hiển thị trên giao diện là **số của dịch vụ** (nếu phản hồi có); không tự đếm lượt nghe cục bộ ở giai đoạn này.

## 11. Hiệu ứng "Đầy đủ" và chốt an toàn
Preset Đầy đủ được phép: nền shader chuyển động liên tục khi trang Đang phát hiển thị, nhòe lyric theo khoảng cách, glow ảnh bìa, tô sáng từng từ, chuyển cảnh trang. Các chốt bắt buộc:
- **Chỉ vẽ khi cửa sổ nhìn thấy được.** Thu nhỏ, bị che hoàn toàn, ẩn xuống khay: dừng nền động và mọi animation; CPU phải về gần 0%.
- Nền động giới hạn tối đa 30 fps, render độ phân giải thấp rồi phóng lên; tô sáng từng từ và cuộn lyric tối đa theo tần số quét của màn hình.
- Trang khác ngoài Đang phát: nền chỉ đổi khi đổi bài, không chạy chuyển động liên tục.
- Chế độ tiết kiệm pin của Windows bật hoặc cài đặt "hiệu ứng động" tắt: tự hạ xuống Nhẹ hoặc Tắt.
- **Mục tiêu đo (báo cáo số thật, không tự cắt hiệu ứng nếu vượt, hãy hỏi chủ dự án)**: preset Đầy đủ: **RAM trần tạm 300-400 MB (sẽ tối ưu sau ở T13)**, CPU trung bình thấp khi trang Đang phát hiển thị; preset Nhẹ và Tắt giữ mục tiêu 40-80 MB.

## 12. Không làm trong giai đoạn này
Xem video, tải nhạc, tính năng "cộng đồng/nghe cùng", tiếng Nhật, Jyutping.

## 13. Tiêu chí chấp nhận chung
Mọi màn hình có đủ trạng thái tải, rỗng, lỗi, mất mạng; dùng được bằng bàn phím; tương phản đạt; đúng ở DPI 100-200%; ảnh chụp chỉ cửa sổ app lưu ở `docs/screens/` (sáng/tối, cửa sổ nhỏ nhất, lyric Việt/Trung/Hàn); báo cáo số đo RAM/CPU trước và sau.
