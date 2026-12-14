# YouRust

**YouRust** (`yourust`) là ứng dụng nghe nhạc native, siêu nhẹ cho Windows viết bằng Rust.

> Dự án cá nhân, không liên kết với YouTube/Google (Not affiliated with YouTube or Google).

## Cấu trúc workspace

| Crate | Vai trò |
|---|---|
| `yourust-egui` | Giao diện desktop chính (`egui`/`eframe`), hệ thống theme, karaoke lyrics, video player |
| `yourust-app` | Giao diện gốc tối giản (`iced`, binary `yourust`), cấu hình, logging, trình cập nhật `yt-dlp` |
| `yourust-source` | Trait `MusicSource` và client nguồn nhạc InnerTube |
| `yourust-player` | Module phát nhạc và giải mã video bọc `libmpv2` |
| `yourust-lyrics` | Đồng bộ, phân tích và cache lyric (`Better Lyrics`, `Unison`, `BiniLyrics`, `LRCLIB`, tùy chọn QQ/NetEase/Kugou, plain YTM) |
| `yourust-translit` | Phiên âm tiếng Trung (pinyin) và tiếng Hàn (Revised Romanization) |
| `yourust-platform` | WebView2 login, Credential Manager/DPAPI, SMTC, khay hệ thống, phím tắt, 1-instance, Discord RPC |
| `yourust-setup` | Trình cài đặt & gỡ cài đặt Windows 1 tệp không cần quyền admin (`YouRust-Setup-x64.exe`) |

## Ghi công & Nguồn giao diện UI/UX

- Phần giao diện người dùng (UI/UX) trong [`crates/yourust-egui`](crates/yourust-egui) — bao gồm bố cục cửa sổ, hệ thống 30+ theme, trình hiển thị karaoke lyrics (hiệu ứng nốt nhạc/chữ theo nhịp, theme preset), shader nền, biểu tượng và các tệp bản địa hóa giao diện — được lấy và chuyển thể trực tiếp từ dự án mã nguồn mở **[grapedjuice/ytm-rs](https://github.com/grapedjuice/ytm-rs)** (giấy phép GPL-3.0, xem [`crates/yourust-egui/LICENSE`](crates/yourust-egui/LICENSE)).
- Các crate backend xử lý nguồn nhạc, phát âm thanh/video, tải & đồng bộ lời bài hát, phiên âm và tích hợp Windows (`yourust-source`, `yourust-player`, `yourust-lyrics`, `yourust-translit`, `yourust-platform`) do YouRust phát triển và nối vào UI qua [`crates/yourust-egui/src/backend.rs`](crates/yourust-egui/src/backend.rs).
## Yêu cầu chạy thực tế

- Đặt `libmpv-2.dll`, `yt-dlp.exe` và `WebView2Loader.dll` (cho cửa sổ đăng nhập WebView2 nếu cần) vào thư mục `bin/` trên máy trước khi đóng gói hoặc cạnh file `.exe` / trong `PATH`. Các file nhị phân, thư viện DLL, gói nén (`bin/`, `dist/`, `*.dll`, `*.exe`, `*.zip`) và cookie/token không được đẩy lên Git.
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

Lệnh trên build `target/release/yourust.exe` và `target/release/yourust-egui.exe`, gom đủ DLL (`libmpv-2.dll`, `WebView2Loader.dll`), `yt-dlp.exe`, `config.example.toml`, hướng dẫn `README.txt` và `SHA256SUMS.txt` vào `dist/yourust-win-x64/` (và file nén `dist/yourust-win-x64.zip`).

## Tạo bộ cài đặt 1 tệp Windows (`dist/YouRust-Setup-x64.exe`)

```powershell
.\scripts\build-installer.ps1
```

Dùng `-SkipAppBuild` nếu `dist/yourust-win-x64/` đã được build sẵn trước đó. Bộ cài đặt giải nén vào `%LOCALAPPDATA%\Programs\YouRust` (không cần quyền Administrator), tạo shortcut Desktop & Start Menu, đăng ký mục gỡ cài đặt trong Windows Apps (`HKCU`), giữ lại `Uninstall-YouRust.exe` (~374 KiB) và tự mở `yourust-egui.exe` ngay sau khi cài xong.

## Phím tắt & cập nhật `yt-dlp`

- `Ctrl+Shift+Space`: Phát / Tạm dừng (toàn cục).
- `Ctrl+Shift+Right` / `Ctrl+Shift+Left`: Bài tiếp / Bài trước (toàn cục).
- `Esc`: Thu gọn trang "Đang phát".
- Kiểm tra / cập nhật `yt-dlp.exe` từ GitHub Releases (kèm kiểm tra SHA-256, chỉ chạy khi bạn gọi lệnh):

```powershell
.\yourust.exe --check-yt-dlp-update
.\yourust.exe --update-yt-dlp
```
