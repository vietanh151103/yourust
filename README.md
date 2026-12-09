# YouRust

**YouRust** (`yourust`) là ứng dụng nghe nhạc native, siêu nhẹ cho Windows viết bằng Rust.

> Dự án cá nhân, không liên kết với YouTube/Google (Not affiliated with YouTube or Google).

## Cấu trúc workspace

| Crate | Vai trò |
|---|---|
| `yourust-app` | Ứng dụng chính (binary `yourust`), cấu hình, logging, UI, trình cập nhật `yt-dlp` |
| `yourust-source` | Trait `MusicSource` và client nguồn nhạc |
| `yourust-player` | Module phát nhạc bọc `libmpv2` |
| `yourust-lyrics` | Đồng bộ, phân tích và cache lyric (`LRCLIB`, tùy chọn QQ/NetEase/Kugou, plain YTM) |
| `yourust-translit` | Phiên âm tiếng Trung (pinyin) và tiếng Hàn (Revised Romanization) |
| `yourust-platform` | WebView2 login, Credential Manager/DPAPI, SMTC, khay hệ thống, phím tắt, 1-instance, Discord RPC |

## Yêu cầu chạy thực tế

- Đặt `libmpv-2.dll`, `yt-dlp.exe` và `WebView2Loader.dll` (cho cửa sổ đăng nhập WebView2 nếu cần) cạnh `yourust.exe` hoặc trong `bin/` / `PATH`.
- Máy Windows cần có Node.js trong `PATH` nếu dùng `yt-dlp` giải stream YouTube có cookie (`js_runtime = "node"`).

## Build & kiểm tra

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --offline -- -D warnings
cargo test --workspace --offline
cargo build --release --workspace --offline
```

## Đóng gói bản portable (`dist/yourust-win-x64`)

```powershell
.\scripts\package-release.ps1 -Zip
```

Lệnh trên build `target/release/yourust.exe`, gom đủ DLL (`libmpv-2.dll`, `WebView2Loader.dll`), `yt-dlp.exe`, `config.example.toml`, hướng dẫn `README.txt` và `SHA256SUMS.txt` vào `dist/yourust-win-x64/` (và file nén `dist/yourust-win-x64.zip`).

## Phím tắt & cập nhật `yt-dlp`

- `Ctrl+Shift+Space`: Phát / Tạm dừng (toàn cục).
- `Ctrl+Shift+Right` / `Ctrl+Shift+Left`: Bài tiếp / Bài trước (toàn cục).
- `Esc`: Thu gọn trang "Đang phát".
- Kiểm tra / cập nhật `yt-dlp.exe` từ GitHub Releases (kèm kiểm tra SHA-256, chỉ chạy khi bạn gọi lệnh):

```powershell
.\yourust.exe --check-yt-dlp-update
.\yourust.exe --update-yt-dlp
```
