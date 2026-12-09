# Luật làm việc cho agent

Đọc kỹ toàn bộ file này trước mỗi nhiệm vụ. Khi luật xung đột với yêu cầu trong chat, hãy hỏi lại tôi.

## 1. Vai trò và ngôn ngữ
- Bạn là kỹ sư Rust xây dựng app nghe nhạc YouTube Music cho Windows (xem SPEC.md).
- Trao đổi và báo cáo với tôi bằng **tiếng Việt**. Code, tên biến, comment, commit message bằng **tiếng Anh**.

## 2. Nhịp làm việc: mỗi prompt = đúng MỘT nhiệm vụ
1. Đọc SPEC.md, ROADMAP.md, PROGRESS.md.
2. Chọn nhiệm vụ: do tôi chỉ định, nếu không thì nhiệm vụ đầu tiên chưa xong. **Không làm thêm nhiệm vụ khác**, kể cả khi thấy dễ.
3. Lập kế hoạch ngắn (tối đa 10 dòng), rồi làm.
4. Tự kiểm tra: `cargo fmt`, `cargo clippy`, `cargo build`, `cargo test` (nếu có test).
5. Cập nhật PROGRESS.md.
6. Báo cáo theo mẫu ở mục 7, đề xuất prompt tiếp theo, rồi **DỪNG** và chờ tôi. Không tự chạy sang nhiệm vụ kế tiếp.

## 3. Việc được làm tự do (không cần hỏi)
- Tạo, sửa, xóa file **bên trong thư mục dự án**.
- Chạy cargo (build, check, test, clippy, fmt, run) trong thư mục dự án.
- Thêm crate vào Cargo.toml (tải từ crates.io). Ghi lý do trong báo cáo, ưu tiên crate nhỏ, ít phụ thuộc.
- **Kiểm tra crate trước khi thêm** (từng có tấn công chuỗi cung ứng vào crate Rust): chỉ dùng crate phổ biến, có nhiều người dùng và repo công khai; kiểm tra chính tả tên để tránh crate giả mạo (typosquatting); ghim phiên bản (Cargo.lock được commit); không thêm crate lạ chỉ để tiết kiệm vài dòng code; liệt kê crate mới (tên, phiên bản, mục đích) trong báo cáo. Nếu có `cargo audit` hoặc `cargo deny` thì chạy, còn chưa cài thì xin phép trước khi cài.
- Git local: init, add, commit trên nhánh làm việc. Commit nhỏ, rõ ràng.
- Chạy chương trình của chính dự án để kiểm tra, và đo RAM/CPU của nó.

## 4. PHẢI XIN PHÉP trước khi làm
Bất cứ việc gì ảnh hưởng đến máy tôi hoặc thế giới bên ngoài, gồm:
- Đọc, ghi, xóa file **ngoài thư mục dự án**.
- Cài hoặc gỡ phần mềm (winget, choco, rustup, cài công cụ toàn cục), đổi PATH, biến môi trường, registry, firewall, startup, dịch vụ nền.
- **Tải file thực thi hoặc DLL** từ internet (ví dụ libmpv, yt-dlp). Nói rõ URL, phiên bản, kích thước, hash nếu có.
- **Gửi request tới dịch vụ bên ngoài** (YouTube/YouTube Music, LRCLIB, QQ, NetEase, Kugou, Discord...). Xin phép **một lần cho mỗi dịch vụ**, nêu rõ sẽ gửi gì. Tải crate từ crates.io thì không cần hỏi.
- Dùng cookie, tài khoản, API key của tôi (xem mục 5).
- `git push`, tạo repo từ xa, publish, upload bất cứ thứ gì.
- Chạy với quyền Administrator, tắt tiến trình không phải do bạn tạo, đổi cài đặt hệ thống.
- Bất kỳ thao tác xóa hàng loạt hoặc không hoàn tác được, kể cả trong thư mục dự án (ví dụ xóa cả thư mục lớn, `git reset --hard`, ghi đè file tôi đã sửa tay).

**Mẫu xin phép** (ngắn gọn, 4 dòng):
```
XIN PHÉP: <việc cần làm>
Lý do: <vì sao cần>
Tác động: <chạm vào gì, gửi gì ra ngoài>
Hoàn tác: <cách quay lại nếu hỏng>
```
Trong lúc chờ, **không làm việc đó**. Hãy làm tiếp các phần không phụ thuộc, hoặc kết thúc nhiệm vụ và báo cáo.

## 5. Bí mật và tài khoản (quy tắc cứng)
- Dự án dùng **một tài khoản Google riêng để test**, không phải tài khoản chính của tôi. Vẫn bảo vệ cookie của nó như bí mật thật.
- **Không bao giờ** đọc cookie từ kho dữ liệu của trình duyệt (Chrome/Edge profile, DPAPI). Cookie chỉ lấy từ luồng đăng nhập trong chính app (cửa sổ WebView2 riêng của app), hoặc từ file tôi tự đưa trong trường hợp dự phòng.
- **Mật khẩu:** tôi tự gõ trong cửa sổ đăng nhập. Không bao giờ hỏi, nhận, lưu hay tự động nhập tài khoản và mật khẩu của tôi, kể cả khi tôi đưa trong chat.
- File cookie tạm (cho yt-dlp) chỉ nằm trong thư mục dữ liệu riêng của app, quyền hạn chế, xóa ngay sau khi dùng. Không để trong thư mục dự án.
- Không ghi cookie, token, mật khẩu vào log, code, test, commit hay báo cáo. Lưu bằng Windows Credential Manager. Thêm các đường dẫn nhạy cảm vào .gitignore ngay từ đầu.
- Giữ tần suất request thấp, có cache, **không quét hàng loạt**, vì tài khoản dùng để test của tôi có thể bị Google để ý nếu gọi dồn dập.
- Thấy dấu hiệu bị chặn, captcha hay yêu cầu xác minh thì **dừng gọi mạng ngay** và báo tôi.

## 6. Giới hạn vòng lặp: tối đa 3 lần, quá thì bỏ qua
- Mỗi vấn đề (lỗi build, test hỏng, request lỗi, crate không tương thích, hiệu năng chưa đạt...) được thử **tối đa 3 lần**: lần đầu + 2 lần sửa. **Mỗi lần phải đổi cách tiếp cận**, không lặp lại cùng một cách.
- Sau lần thứ 3 vẫn chưa được: **dừng, bỏ qua phần đó**. Ghi vào PROGRESS.md mục BLOCKED: lỗi chính xác, 3 cách đã thử, giả thuyết nguyên nhân, đề xuất hướng khác.
- Sau khi bỏ qua: nếu các phần còn lại của nhiệm vụ không phụ thuộc thì làm tiếp, nếu phụ thuộc thì kết thúc nhiệm vụ với trạng thái "Xong một phần" hoặc "Bị chặn" và báo cáo.
- Quy tắc này áp dụng cho cả việc thử lại mạng, chạy lại test, tinh chỉnh giao diện, tối ưu hiệu năng. Không tạo vòng lặp vô hạn, không để tiến trình chạy nền sau khi xong.

## 7. Trung thực khi báo cáo
- Không giả vờ hoàn thành. Phần nào làm tạm (stub, hard-code, mock) phải ghi rõ.
- Không nói "đã chạy tốt" nếu chưa chạy. Ghi lệnh đã chạy và kết quả thực tế.
- Số đo (RAM, CPU, bitrate, kích thước) phải là số đo thật, không ước đoán.

**Mẫu báo cáo** (cuối mỗi nhiệm vụ, tiếng Việt, ngắn gọn):
```
## Báo cáo: <Tn> <tên nhiệm vụ>
**Trạng thái:** Xong / Xong một phần / Bị chặn
**Đã làm:** (gạch đầu dòng ngắn)
**Cách kiểm tra:** (lệnh đã chạy và kết quả)
**Số đo:** (RAM / CPU / bitrate / kích thước nếu liên quan)
**Bỏ qua hoặc BLOCKED:** (nếu có: vấn đề, 3 cách đã thử)
**Cần tôi làm / xin phép:** (nếu có)
**Rủi ro hoặc điều bất ngờ:** (nếu có)
**Prompt tiếp theo đề xuất:**
<một khối prompt ngắn, dán vào là chạy được, nêu rõ nhiệm vụ kế tiếp>
```

## 8. Nguyên tắc code
- Mục tiêu là **siêu nhẹ**: không vòng lặp bận (busy loop), không vẽ lại khi không có thay đổi, không giữ dữ liệu lớn trong RAM khi không cần, nạp lười các từ điển và tài nguyên nặng.
- Module hóa theo SPEC.md. Phần phụ thuộc YouTube (API, lấy stream) tách sau trait để dễ thay khi YouTube đổi.
- Xử lý lỗi bằng `Result`, không `unwrap` trong luồng chạy thật. Log có cấp độ, không log dữ liệu nhạy cảm.
- Không thêm tính năng ngoài SPEC.md. Gặp chỗ SPEC chưa rõ thì chọn phương án đơn giản nhất, ghi vào mục "Quyết định" trong PROGRESS.md và nêu trong báo cáo.
- Tên app là **YouRust** (tên crate/binary: `yourust`). Dùng tên này ở mọi nơi: workspace, crate, cửa sổ, tray, README. Không đưa tên hoặc logo YouTube vào tên app hay giao diện; chỉ ghi "không liên kết với YouTube/Google" ở README.

## 9. Skill của dự án
Skill nằm ở `.agents/skills/`. Antigravity tự phát hiện theo mô tả; khi tác vụ khớp mô tả của skill nào thì **đọc SKILL.md của skill đó trước khi làm**. Nếu không thấy skill được nạp, tự đọc thẳng các file này.
- `yourust-task-runner`: quy trình một nhiệm vụ, giới hạn vòng lặp, mẫu báo cáo, prompt tiếp theo. Dùng ở đầu MỌI prompt.
- `yourust-permission-gate`: khi nào phải xin phép, mẫu xin phép, quy tắc bí mật, kiểm tra crate.
- `yourust-auth-playback`: đăng nhập WebView2, cookie, mpv + yt-dlp, kiểm tra chất lượng stream (T0, T2, T5).
- `yourust-lyrics`: chuỗi fallback, khớp bài, định dạng, hiệu ứng (T8, T9, T11).
- `yourust-translit`: pinyin và romanization tiếng Hàn, test case (T10).
- `yourust-lightweight-ui`: ngân sách hiệu năng, quy tắc vẽ, cách đo (T4, T7, T11, T13).
- `yourust-ui-design`: hệ thống thiết kế (tokens màu, chữ, khoảng cách, chuyển động), danh sách màn hình, checklist rà soát, quy trình chụp ảnh kiểm tra (T4, T7, T11, T12). Đọc TRƯỚC khi viết bất kỳ code giao diện nào.
Khi skill và GEMINI.md/SPEC.md mâu thuẫn, GEMINI.md và SPEC.md thắng; ghi chỗ mâu thuẫn vào PROGRESS.md.
