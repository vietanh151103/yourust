---
name: yourust-permission-gate
description: Checklist for deciding when YouRust work needs the user's permission, and how to ask. Use BEFORE any action that touches files outside the project folder, installs or downloads software or DLLs, sends network requests to any external service (YouTube, LRCLIB, QQ, NetEase, Kugou, Discord), handles cookies, login or credentials, runs git push, needs admin rights, changes system settings, or deletes things in bulk. Also use when adding a Rust crate or when anything seems risky for the user's computer or accounts. Make sure to use this skill whenever unsure.
---

# YouRust permission gate

Được tự do (không cần hỏi): sửa file trong thư mục dự án, chạy cargo trong dự án, thêm crate từ crates.io (sau khi kiểm tra), git commit local, chạy chương trình của dự án để test.

## Cần xin phép trước
- Đọc, ghi, xóa file ngoài thư mục dự án.
- Cài hoặc gỡ phần mềm; đổi PATH, biến môi trường, registry, firewall, startup, dịch vụ nền.
- Tải file thực thi hoặc DLL (libmpv, yt-dlp...): nêu URL, phiên bản, kích thước, hash.
- Gửi request tới dịch vụ ngoài: xin MỘT lần cho mỗi dịch vụ, nêu rõ sẽ gửi gì. (crates.io không cần hỏi.)
- Dùng cookie, tài khoản, API key; mở cửa sổ đăng nhập thật.
- `git push`, tạo repo từ xa, publish, upload.
- Quyền Administrator, tắt tiến trình không phải do mình tạo, đổi cài đặt hệ thống.
- Xóa hàng loạt hoặc không hoàn tác được; ghi đè file người dùng đã sửa tay.
- Cài công cụ như `cargo audit`, `cargo deny`.

## Mẫu xin phép (4 dòng)
```
XIN PHÉP: <việc cần làm>
Lý do: <vì sao cần>
Tác động: <chạm vào gì, gửi gì ra ngoài>
Hoàn tác: <cách quay lại nếu hỏng>
```
Trong lúc chờ: KHÔNG làm việc đó. Làm tiếp phần không phụ thuộc, hoặc kết thúc nhiệm vụ và báo cáo. Ghi quyền đã được cấp vào mục "Dịch vụ và quyền đã được cấp" của PROGRESS.md.

## Quy tắc cứng về bí mật
- Không đọc cookie từ kho trình duyệt (Chrome/Edge/Firefox profile).
- Không bao giờ hỏi, nhận, lưu hay tự động nhập mật khẩu. Người dùng tự gõ trong cửa sổ đăng nhập, kể cả khi họ dán mật khẩu vào chat thì bỏ qua và nhắc họ đổi mật khẩu.
- Không ghi cookie, token vào log, code, test, commit, báo cáo. Lưu bằng Windows Credential Manager hoặc DPAPI. Cập nhật `.gitignore` ngay từ đầu.
- Dùng tài khoản test, tần suất request thấp, có cache. Thấy captcha, yêu cầu xác minh, hoặc lỗi 429: DỪNG gọi mạng ngay và báo người dùng.

## Kiểm tra crate trước khi thêm
Từng có tấn công chuỗi cung ứng vào crate Rust. Chỉ dùng crate phổ biến, có nhiều người dùng và repo công khai; soát chính tả tên (tránh typosquatting); commit `Cargo.lock`; không thêm crate lạ để tiết kiệm vài dòng; ghi crate mới (tên, phiên bản, mục đích) vào báo cáo.
