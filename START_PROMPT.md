# Prompt khởi động (dán vào Gemini trong Antigravity)

Dán nguyên khối dưới đây ở lần đầu tiên:

```
Dự án tên YouRust (app nghe nhạc YouTube Music cho Windows bằng Rust), nằm ở thư mục hiện tại. Trước khi làm gì, hãy đọc 4 file: GEMINI.md (luật làm việc, bắt buộc tuân thủ), SPEC.md (đặc tả), ROADMAP.md (danh sách nhiệm vụ), PROGRESS.md (tiến độ).
Sau đó thực hiện đúng MỘT nhiệm vụ: T0 trong ROADMAP.md.
Khi xong: cập nhật PROGRESS.md, báo cáo theo mẫu trong GEMINI.md, đề xuất prompt tiếp theo, rồi DỪNG và chờ tôi.
```

Các lần sau, dán đúng prompt mà agent đề xuất ở cuối báo cáo, hoặc dùng mẫu ngắn này:

```
Đọc lại GEMINI.md và PROGRESS.md, rồi làm nhiệm vụ <Tn> trong ROADMAP.md. Xong thì báo cáo, đề xuất prompt tiếp theo và dừng.
```

## Cách dùng
1. Tạo thư mục dự án rỗng, chép vào thư mục gốc: GEMINI.md, SPEC.md, ROADMAP.md, PROGRESS.md và thư mục ẩn `.agent` (chứa 6 skill). Dùng file zip đi kèm cho nhanh. START_PROMPT.md không bắt buộc.
2. Mở thư mục đó trong Antigravity, dán prompt khởi động.
3. Đọc báo cáo, trả lời các yêu cầu xin phép (nếu có), rồi dán prompt tiếp theo.
4. Muốn đổi hướng thì sửa SPEC.md hoặc ROADMAP.md, không cần viết lại prompt.

## Skill
Thư mục `.agent/skills/` có 6 skill giúp Gemini nhớ quy trình và quy tắc của dự án. Sau khi chép vào, **khởi động lại phiên làm việc** của agent để Antigravity phát hiện skill. Nếu agent không thấy skill: thử đổi tên `.agent` thành `.agents`, hoặc chép các thư mục skill vào `~/.gemini/antigravity/skills/` (dùng chung cho mọi dự án). Hỏi agent "bạn đang có những skill nào?" để kiểm tra.
