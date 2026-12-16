# YouRust

**English** ([read below](#english)) · **Tiếng Việt** ([đọc bên dưới](#tiếng-việt)) · [Screenshots / Ảnh chụp](#screenshots)

<a id="screenshots"></a>

## YouRust on Windows / YouRust trên Windows

[![Now Playing with synchronized karaoke lyrics, Pinyin, and Vietnamese translation](docs/screenshots/now-playing.png)](docs/screenshots/now-playing.png)

*Now Playing with synced lyrics, Pinyin and Vietnamese translation / Màn hình Đang phát với lời đồng bộ, phiên âm Pinyin và bản dịch tiếng Việt.*

### Liquid Glass Mini Player

| Expanded controls / Bảng điều khiển | Compact lyrics / Lời bài hát thu gọn |
| :---: | :---: |
| [![Expanded Liquid Glass mini player with lyrics and playback controls](docs/screenshots/mini-player-expanded.png)](docs/screenshots/mini-player-expanded.png) | [![Compact Liquid Glass mini player showing one line of lyrics](docs/screenshots/mini-player-compact.png)](docs/screenshots/mini-player-compact.png) |

*Design reference / Tham khảo thiết kế · [AndrewQng/DynamicRust](https://github.com/AndrewQng/DynamicRust)*

### Home / Trang chủ

[![YouRust home screen with mood filters, song recommendations, and playlists](docs/screenshots/home.png)](docs/screenshots/home.png)

*UI/UX and performance reference / Tham khảo UI/UX và tối ưu hiệu năng · [grapedjuice/ytm-rs](https://github.com/grapedjuice/ytm-rs)*

---

<a id="english"></a>

## English

**YouRust** (`yourust`) is a fast, lightweight, native Windows music player built in Rust — no Electron, ~60–70 MB active RAM, native audio/video playback, synchronized karaoke lyrics, and a Liquid Glass floating mini player.

> Personal project, **not affiliated with YouTube or Google**.

### About YouRust

- **Lightweight native architecture:** Built directly in Rust (`eframe`/`egui` + `libmpv2` + Windows WinRT/Win32 APIs), keeping idle CPU near 0% and active playback memory around ~60–70 MB.
- **Fast YouTube Music playback & video support:** Direct InnerTube stream resolution with automatic `yt-dlp` fallback, gapless/crossfade/10-band EQ DSP, Music Video switching, and SponsorBlock segment skipping.
- **Synchronized Lyrics & Transliteration:** Multi-provider synced lyrics (`Better Lyrics`, `Unison`, `BiniLyrics`, `LRCLIB`, plain YTM, and optional QQ/NetEase/Kugou), offline Chinese Pinyin & Korean Revised Romanization, and batch lyric translation.
- **Liquid Glass Dynamic Mini Player:** Self-sizing single-line floating capsule (`38 px` tall) with in-place crossfading Latin-only lyrics that morphs smoothly via spring physics into a `444 × 286 px` glass control card on hover/click.
- **Windows Integration & Self-Updater:** WebView2 in-app sign-in, Windows Credential Manager/DPAPI storage, System Media Transport Controls (SMTC), tray icon, global hotkeys, Discord Rich Presence, Last.fm scrobbling, and built-in background updates via GitHub Releases + Inno Setup.

### Workspace Structure

| Crate | Role |
|---|---|
| `yourust-egui` | Primary desktop UI (`egui`/`eframe`), 30+ themes, karaoke lyrics, video player, Liquid Glass mini player |
| `yourust-app` | Minimalist original UI (`iced`, binary `yourust`), configuration, logging, `yt-dlp` CLI updater |
| `yourust-source` | `MusicSource` trait, InnerTube API client, and direct stream resolver |
| `yourust-player` | Audio playback engine, 10-band EQ/DSP, and software video decoder wrapping `libmpv2` |
| `yourust-lyrics` | Synced lyric providers, matching, LRC/TTML/QRC/KRC/YRC parsing, and disk cache |
| `yourust-translit` | Offline Chinese (Pinyin) and Korean (Revised Romanization) transliteration |
| `yourust-platform` | WebView2 login, Credential Manager/DPAPI, SMTC, system tray, hotkeys, single-instance, Discord RPC |
| `yourust-setup` | Native single-file Windows installer/uninstaller fallback (`--silent`) |

### Credits & Licenses

- **UI/UX and performance (`crates/yourust-egui`)**. Layouts, 30+ themes, karaoke lyrics renderer, shaders, icons, and localizations are adapted from **[grapedjuice/ytm-rs](https://github.com/grapedjuice/ytm-rs)** under `GPL-3.0-only` (see [`crates/yourust-egui/LICENSE`](crates/yourust-egui/LICENSE)). YouRust also uses the project as a reference for performance optimizations, including reducing memory usage.
- **Liquid Glass Mini Player Inspiration:** Capsule proportions and spring morphing behavior in `mini.rs` were inspired by **[AndrewQng/DynamicRust](https://github.com/AndrewQng/DynamicRust)** (`GPL-3.0`).
- **Fonts, Shaders & Media Tools:** Inter, DM Sans, Google Sans Flex, Figtree, Instrument Sans (`SIL OFL 1.1`), Lucide icons (`ISC`), Kawarp background shader port (`MIT`, Better Lyrics), `libmpv`, and `yt-dlp`.

### Installation & Auto-Update

Download **`YouRust-Setup-x64.exe`** (Inno Setup 7 installer) or the portable **`yourust-win-x64.zip`** from [GitHub Releases](https://github.com/vietanh151103/yourust/releases).
- Installs per-user into `%LOCALAPPDATA%\Programs\YouRust` without Administrator privileges (or system-wide if elevated).
- Includes built-in **Settings → About → Updates** verification (`SHA-256` checked) and silent in-place updates on restart.

### Requirements (From Source)

- Place `libmpv-2.dll`, `yt-dlp.exe`, and `WebView2Loader.dll` in `bin/` before packaging, or alongside the `.exe` / in `PATH`. Binaries, archives (`bin/`, `dist/`, `*.dll`, `*.exe`, `*.zip`), and cookies/tokens are excluded from Git.
- Ensure **Node.js** is in `PATH` if resolving cookie-authenticated streams with `yt-dlp` (`js_runtime = "node"`).

### Build, Package & Shortcuts

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --offline -- -D warnings
cargo test --workspace --offline
cargo build --release --workspace --offline

# Package portable folder & ZIP (dist/yourust-win-x64)
.\scripts\package-release.ps1 -Zip

# Build Inno Setup installer (dist/YouRust-Setup-x64.exe + .sha256.txt)
.\scripts\build-installer.ps1
```

- `Ctrl+Shift+Space`: Play / Pause (global)
- `Ctrl+Shift+Right` / `Ctrl+Shift+Left`: Next / Previous track (global)
- `Ctrl+M`: Toggle Liquid Glass Mini Player
- `Ctrl+K`: Command Palette · `Esc`: Collapse Now Playing
- Update `yt-dlp.exe`: `.\yourust.exe --check-yt-dlp-update` / `.\yourust.exe --update-yt-dlp`

---

<a id="tiếng-việt"></a>

## Tiếng Việt

**YouRust** (`yourust`) là ứng dụng nghe nhạc native, siêu nhẹ cho Windows viết bằng Rust — không dùng Electron, tiêu tốn ~60–70 MB RAM khi phát, hỗ trợ phát âm thanh/video mượt mà, karaoke lyrics đồng bộ và trình phát thu nhỏ Liquid Glass.

> Dự án cá nhân, **không liên kết với YouTube/Google** (Not affiliated with YouTube or Google).

### Giới thiệu (About)

- **Kiến trúc native siêu nhẹ:** Xây dựng hoàn toàn bằng Rust (`eframe`/`egui` + `libmpv2` + Windows WinRT/Win32 API), giữ CPU idle gần 0% và RAM khi đang phát ở mức ~60–70 MB.
- **Phát nhạc tức thì & Music Video:** Giải mã luồng trực tiếp qua InnerTube kèm dự phòng `yt-dlp`, hỗ trợ Equalizer 10 dải, đổi đầu ra âm thanh trực tiếp, chuyển Music Video và tự bỏ qua đoạn SponsorBlock.
- **Lyrics đồng bộ & Phiên âm:** Hỗ trợ đa nguồn lời bài hát (`Better Lyrics`, `Unison`, `BiniLyrics`, `LRCLIB`, plain YTM và tùy chọn QQ/NetEase/Kugou), phiên âm offline tiếng Trung (Pinyin) & tiếng Hàn (Revised Romanization) cùng dịch lời bài hát.
- **Trình phát thu nhỏ Liquid Glass:** Con nhộng nổi cao `38 px` hiển thị lời **1 dòng** với crossfade mờ tại chỗ và tự co giãn độ rộng theo câu lời; rê chuột hoặc bấm để bung mượt thành thẻ điều khiển `444 × 286 px` bằng lò xo vật lý.
- **Tích hợp Windows & Tự cập nhật:** Đăng nhập an toàn qua WebView2, lưu cookie bằng Credential Manager/DPAPI, hỗ trợ SMTC, khay hệ thống, phím tắt toàn cục, Discord Rich Presence, Last.fm và tự cập nhật từ GitHub Releases (`SHA-256` + Inno Setup).

### Cấu trúc workspace

| Crate | Vai trò |
|---|---|
| `yourust-egui` | Giao diện desktop chính (`egui`/`eframe`), 30+ theme, karaoke lyrics, video player, mini player Liquid Glass |
| `yourust-app` | Giao diện gốc tối giản (`iced`, binary `yourust`), cấu hình, logging, trình cập nhật `yt-dlp` |
| `yourust-source` | Trait `MusicSource`, client API InnerTube và bộ giải mã luồng phát |
| `yourust-player` | Module phát nhạc, EQ 10 dải/DSP và bộ giải mã khung hình video bọc `libmpv2` |
| `yourust-lyrics` | Đồng bộ, phân tích và cache lyric (`Better Lyrics`, `Unison`, `BiniLyrics`, `LRCLIB`, tùy chọn QQ/NetEase/Kugou, plain YTM) |
| `yourust-translit` | Phiên âm tiếng Trung (Pinyin) và tiếng Hàn (Revised Romanization) |
| `yourust-platform` | WebView2 login, Credential Manager/DPAPI, SMTC, khay hệ thống, phím tắt, 1-instance, Discord RPC |
| `yourust-setup` | Trình cài đặt & gỡ cài đặt Windows 1 tệp dự phòng (`--silent`) |

### Ghi công & Nguồn giao diện UI/UX

- **UI/UX và hiệu năng (`crates/yourust-egui`)**. Bố cục cửa sổ, 30+ theme, trình hiển thị karaoke lyrics, shader nền, biểu tượng và bản địa hóa được chuyển thể từ dự án mã nguồn mở **[grapedjuice/ytm-rs](https://github.com/grapedjuice/ytm-rs)** (giấy phép `GPL-3.0-only`, xem [`crates/yourust-egui/LICENSE`](crates/yourust-egui/LICENSE)). YouRust cũng tham khảo dự án này khi tối ưu hiệu năng, bao gồm giảm mức sử dụng RAM.
- **Cảm hứng Mini Player Liquid Glass:** Kích thước con nhộng và chuyển động lò xo trong `mini.rs` tham khảo từ **[AndrewQng/DynamicRust](https://github.com/AndrewQng/DynamicRust)** (`GPL-3.0`).
- Các crate backend (`yourust-source`, `yourust-player`, `yourust-lyrics`, `yourust-translit`, `yourust-platform`) do YouRust phát triển và nối vào UI qua [`crates/yourust-egui/src/backend.rs`](crates/yourust-egui/src/backend.rs).

### Cài đặt & Tự cập nhật

Tải **`YouRust-Setup-x64.exe`** (trình cài đặt Inno Setup 7) hoặc bản portable **`yourust-win-x64.zip`** tại [GitHub Releases](https://github.com/vietanh151103/yourust/releases).
- Mặc định cài vào `%LOCALAPPDATA%\Programs\YouRust` không cần quyền Administrator, tự tạo lối tắt Desktop/Start Menu và hỗ trợ cập nhật tự động trong **Cài đặt → Giới thiệu → Cập nhật**.

### Yêu cầu chạy thực tế (khi tự build)

- Đặt `libmpv-2.dll`, `yt-dlp.exe` và `WebView2Loader.dll` vào thư mục `bin/` trước khi đóng gói hoặc cạnh file `.exe` / trong `PATH`. Các file nhị phân, thư viện DLL, gói nén (`bin/`, `dist/`, `*.dll`, `*.exe`, `*.zip`) và cookie/token không được đẩy lên Git.
- Máy Windows cần có Node.js trong `PATH` nếu dùng `yt-dlp` giải stream kèm cookie (`js_runtime = "node"`).

### Build, đóng gói & phím tắt

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --offline -- -D warnings
cargo test --workspace --offline
cargo build --release --workspace --offline

# Đóng gói bản portable & ZIP (dist/yourust-win-x64)
.\scripts\package-release.ps1 -Zip

# Tạo bộ cài đặt Inno Setup (dist/YouRust-Setup-x64.exe + .sha256.txt)
.\scripts\build-installer.ps1
```

- `Ctrl+Shift+Space`: Phát / Tạm dừng (toàn cục).
- `Ctrl+Shift+Right` / `Ctrl+Shift+Left`: Bài tiếp / Bài trước (toàn cục).
- `Ctrl+M`: Bật / Tắt trình phát thu nhỏ Liquid Glass.
- `Ctrl+K`: Bảng lệnh nhanh · `Esc`: Thu gọn trang "Đang phát".
- Kiểm tra / cập nhật `yt-dlp.exe` từ GitHub Releases (kèm kiểm tra SHA-256, chỉ chạy khi bạn gọi lệnh):

```powershell
.\yourust.exe --check-yt-dlp-update
.\yourust.exe --update-yt-dlp
```
