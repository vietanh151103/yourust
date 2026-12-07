# YouRust

**YouRust** (`yourust`) là ứng dụng nghe nhạc native, siêu nhẹ cho Windows viết bằng Rust.

> Dự án cá nhân, không liên kết với YouTube/Google (Not affiliated with YouTube or Google).

## Cấu trúc workspace

| Crate | Vai trò |
|---|---|
| `yourust-app` | Ứng dụng chính (binary `yourust`), cấu hình, logging, UI & điều hướng |
| `yourust-source` | Trait `MusicSource` và client nguồn nhạc |
| `yourust-player` | Module phát nhạc bọc `libmpv2` |
| `yourust-lyrics` | Đồng bộ, phân tích và cache lyric |
| `yourust-translit` | Phiên âm tiếng Trung (pinyin) và tiếng Hàn (romanization) |
| `yourust-platform` | Đường dẫn hệ thống, Credential Manager, SMTC, tray, phím tắt, Discord RPC |

## Yêu cầu chạy thực tế (từ T2 trở đi)

Đặt `libmpv-2.dll` và `yt-dlp.exe` vào thư mục `bin/` hoặc trong `PATH`.

## Build & kiểm tra

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build --release
```

File thực thi release nằm tại `target/release/yourust.exe`. Xem mẫu cấu hình tại `config.example.toml`.
