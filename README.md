# YouRust

<img src="crates/yourust-egui/assets/icon/icon.png" width="72" height="72" alt="YouRust app icon">

**YouRust 2.0.8 · Windows x64** · [Installer / Bộ cài](https://github.com/vietanh151103/yourust/releases/download/v2.0.8/YouRust-Setup-x64.exe) · [SHA-256](https://github.com/vietanh151103/yourust/releases/download/v2.0.8/YouRust-Setup-x64.sha256.txt) · [Release notes / Ghi chú phát hành](https://github.com/vietanh151103/yourust/releases/tag/v2.0.8)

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

**YouRust** (`yourust`) is a fast, lightweight, native Windows Youtube music player built in Rust — no Electron, ~60–70 MB active RAM, native audio/video playback, synchronized karaoke lyrics, and a Liquid Glass floating mini player.

> Personal project, **not affiliated with YouTube or Google**.

### About YouRust

- **Native Windows playback** — Rust desktop UI built with `eframe`/`egui`, with Media Foundation decoding and WASAPI audio output. YouTube Music streams resolve directly through InnerTube, with music video switching, 10-band EQ, and SponsorBlock.
- **Synchronized Lyrics & Transliteration:** Multi-provider synced lyrics (`Better Lyrics`, `Unison`, `BiniLyrics`, `LRCLIB`, plain YTM, and optional QQ/NetEase/Kugou), offline Chinese Pinyin & Korean Revised Romanization, and batch lyric translation.
- **Liquid Glass Dynamic Mini Player:** Self-sizing single-line floating capsule (`38 px` tall) with in-place crossfading Latin-only lyrics that morphs smoothly via spring physics into a `444 × 286 px` glass control card on hover/click.
- **Offline downloads** — Save tracks as M4A with lyrics in LRC or TXT format and play them offline.
- **Listening Together / Jam** — Sync playback with friends over LAN/VPN or through a [self-hosted relay](relay/README.md).
- **Automatic Discord Rich Presence** — Show the current track when Discord Desktop is open and activity sharing is enabled. YouRust ships with a default Application ID.
- **Windows integration and updates** — WebView2 sign-in, Credential Manager/DPAPI storage, SMTC, system tray, global hotkeys, Last.fm scrobbling, and updates via GitHub Releases and Inno Setup.

### Workspace Structure

| Crate | Role |
|---|---|
| `yourust-egui` | Primary desktop UI (`egui`/`eframe`), 30+ themes, karaoke lyrics, video player, Liquid Glass mini player |
| `yourust-app` | Legacy desktop UI (`iced`, binary `yourust`), configuration, logging, `yt-dlp` CLI updater |
| `yourust-source` | `MusicSource` trait, InnerTube API client, and direct stream resolver |
| `yourust-player` | Legacy `libmpv2` playback engine, 10-band EQ/DSP, and software video decoder |
| `yourust-lyrics` | Synced lyric providers, matching, LRC/TTML/QRC/KRC/YRC parsing, and disk cache |
| `yourust-translit` | Offline Chinese (Pinyin) and Korean (Revised Romanization) transliteration |
| `yourust-platform` | WebView2 login, Credential Manager/DPAPI, SMTC, system tray, hotkeys, single-instance, Discord RPC |
| `yourust-setup` | Native single-file Windows installer/uninstaller fallback (`--silent`) |

### Credits & Licenses

- **UI/UX and performance (`crates/yourust-egui`)**. Layouts, 30+ themes, karaoke lyrics renderer, shaders, icons, and localizations are adapted from **[grapedjuice/ytm-rs](https://github.com/grapedjuice/ytm-rs)** under `GPL-3.0-only` (see [`crates/yourust-egui/LICENSE`](crates/yourust-egui/LICENSE)). YouRust also uses the project as a reference for performance optimizations, including reducing memory usage.
- **Liquid Glass Mini Player Inspiration:** Capsule proportions and spring morphing behavior in `mini.rs` were inspired by **[AndrewQng/DynamicRust](https://github.com/AndrewQng/DynamicRust)** (`GPL-3.0`).
- **Fonts, Shaders & Media Tools:** Inter, DM Sans, Google Sans Flex, Figtree, Instrument Sans (`SIL OFL 1.1`), Lucide icons (`ISC`), Kawarp background shader port (`MIT`, Better Lyrics), `libmpv`, and `yt-dlp`.

### Installation & Auto-Update

Download **`YouRust-Setup-x64.exe`** from the latest release. The **`YouRust-Setup-x64.sha256.txt`** asset provides the installer checksum. [GitHub Releases](https://github.com/vietanh151103/yourust/releases/latest)

- The default per-user installation path is `%LOCALAPPDATA%\Programs\YouRust`. Select the all-users option in the installer for a system-wide installation.
- Check for updates in **Settings → About → Updates**. YouRust verifies the installer with SHA-256 before updating.

### Requirements (From Source)

- Place `WebView2Loader.dll` in `bin/` before packaging `yourust-egui`. Keep it beside the executable when running the portable build.
- For the legacy `yourust-app` build, provide `libmpv-2.dll` and `yt-dlp.exe`. Use **Node.js** on `PATH` for cookie-authenticated `yt-dlp` streams with `js_runtime = "node"`.
- Binaries, archives, and local credentials are listed in [`.gitignore`](.gitignore).

### Build, Package & Shortcuts

```powershell
cargo build --release --locked -p yourust-egui

# Package portable folder & ZIP (dist/yourust-win-x64)
.\scripts\package-release.ps1 -SkipBuild -Zip

# Build Inno Setup installer (dist/YouRust-Setup-x64.exe + .sha256.txt)
.\scripts\build-installer.ps1 -SkipAppBuild -Mode Inno
```

- `Ctrl+Shift+Space`: Play / Pause (global)
- `Ctrl+Shift+Right` / `Ctrl+Shift+Left`: Next / Previous track (global)
- `Ctrl+M`: Toggle Liquid Glass Mini Player
- `Ctrl+K`: Command Palette · `Esc`: Collapse Now Playing
- Update `yt-dlp.exe` in the legacy build with `.\yourust.exe --check-yt-dlp-update` or `.\yourust.exe --update-yt-dlp`.

---

<a id="tiếng-việt"></a>

## Tiếng Việt

**YouRust** (`yourust`) là ứng dụng nghe nhạc Youtube music native, siêu nhẹ cho Windows viết bằng Rust — không dùng Electron, tiêu tốn ~60–70 MB RAM khi phát, hỗ trợ phát âm thanh/video mượt mà, karaoke lyrics đồng bộ và trình phát thu nhỏ Liquid Glass.

> Dự án cá nhân, **không liên kết với YouTube/Google** (Not affiliated with YouTube or Google).

### Giới thiệu (About)

- **Phát nhạc native trên Windows** — Giao diện Rust với `eframe`/`egui`, giải mã qua Media Foundation và xuất âm thanh qua WASAPI. Phát trực tiếp từ YouTube Music qua InnerTube, hỗ trợ chuyển Music Video, EQ 10 dải và SponsorBlock.
- **Lyrics đồng bộ & Phiên âm:** Hỗ trợ đa nguồn lời bài hát (`Better Lyrics`, `Unison`, `BiniLyrics`, `LRCLIB`, plain YTM và tùy chọn QQ/NetEase/Kugou), phiên âm offline tiếng Trung (Pinyin) & tiếng Hàn (Revised Romanization) cùng dịch lời bài hát.
- **Trình phát thu nhỏ Liquid Glass:** Con nhộng nổi cao `38 px` hiển thị lời **1 dòng** với crossfade mờ tại chỗ và tự co giãn độ rộng theo câu lời; rê chuột hoặc bấm để bung mượt thành thẻ điều khiển `444 × 286 px` bằng lò xo vật lý.
- **Tải nhạc để nghe offline** — Lưu bài hát dưới dạng M4A kèm lời LRC hoặc TXT và phát khi không có mạng.
- **Cùng nghe / Jam** — Đồng bộ nhạc với bạn bè qua LAN/VPN hoặc [máy chủ trung chuyển tự triển khai](relay/README.md).
- **Discord Rich Presence tự động** — Hiển thị bài đang nghe khi Discord Desktop đang mở và cho phép chia sẻ hoạt động. YouRust có sẵn Application ID mặc định.
- **Tích hợp Windows và cập nhật** — Đăng nhập qua WebView2, lưu cookie bằng Credential Manager/DPAPI, hỗ trợ SMTC, khay hệ thống, phím tắt toàn cục, Last.fm và cập nhật qua GitHub Releases cùng Inno Setup.

### Cấu trúc workspace

| Crate | Vai trò |
|---|---|
| `yourust-egui` | Giao diện desktop chính (`egui`/`eframe`), 30+ theme, karaoke lyrics, video player, mini player Liquid Glass |
| `yourust-app` | Giao diện cũ (`iced`, tệp thực thi `yourust`), cấu hình, nhật ký và trình cập nhật `yt-dlp` |
| `yourust-source` | Trait `MusicSource`, client API InnerTube và bộ giải mã luồng phát |
| `yourust-player` | Bộ phát cũ dùng `libmpv2`, EQ 10 dải/DSP và bộ giải mã khung hình video |
| `yourust-lyrics` | Đồng bộ, phân tích và cache lyric (`Better Lyrics`, `Unison`, `BiniLyrics`, `LRCLIB`, tùy chọn QQ/NetEase/Kugou, plain YTM) |
| `yourust-translit` | Phiên âm tiếng Trung (Pinyin) và tiếng Hàn (Revised Romanization) |
| `yourust-platform` | WebView2 login, Credential Manager/DPAPI, SMTC, khay hệ thống, phím tắt, 1-instance, Discord RPC |
| `yourust-setup` | Trình cài đặt & gỡ cài đặt Windows 1 tệp dự phòng (`--silent`) |

### Ghi công & Nguồn giao diện UI/UX

- **UI/UX và hiệu năng (`crates/yourust-egui`)**. Bố cục cửa sổ, 30+ theme, trình hiển thị karaoke lyrics, shader nền, biểu tượng và bản địa hóa được chuyển thể từ dự án mã nguồn mở **[grapedjuice/ytm-rs](https://github.com/grapedjuice/ytm-rs)** (giấy phép `GPL-3.0-only`, xem [`crates/yourust-egui/LICENSE`](crates/yourust-egui/LICENSE)). YouRust cũng tham khảo dự án này khi tối ưu hiệu năng, bao gồm giảm mức sử dụng RAM.
- **Cảm hứng Mini Player Liquid Glass:** Kích thước con nhộng và chuyển động lò xo trong `mini.rs` tham khảo từ **[AndrewQng/DynamicRust](https://github.com/AndrewQng/DynamicRust)** (`GPL-3.0`).
- Các crate backend (`yourust-source`, `yourust-player`, `yourust-lyrics`, `yourust-translit`, `yourust-platform`) do YouRust phát triển và nối vào UI qua [`crates/yourust-egui/src/backend.rs`](crates/yourust-egui/src/backend.rs).

### Cài đặt & Tự cập nhật

Tải **`YouRust-Setup-x64.exe`** từ bản phát hành mới nhất. Tệp **`YouRust-Setup-x64.sha256.txt`** chứa mã kiểm tra của bộ cài. [GitHub Releases](https://github.com/vietanh151103/yourust/releases/latest)

- Thư mục cài đặt mặc định cho tài khoản hiện tại là `%LOCALAPPDATA%\Programs\YouRust`. Chọn cài cho mọi người dùng nếu muốn cài cho toàn máy.
- Kiểm tra phiên bản mới tại **Cài đặt → Giới thiệu → Cập nhật**. YouRust kiểm tra SHA-256 của bộ cài trước khi cập nhật.

### Yêu cầu chạy thực tế (khi tự build)

- Đặt `WebView2Loader.dll` vào `bin/` trước khi đóng gói `yourust-egui`. Khi chạy bản portable, để DLL này cạnh tệp thực thi.
- Bản cũ `yourust-app` dùng `libmpv-2.dll` và `yt-dlp.exe`. Đặt **Node.js** trong `PATH` nếu `yt-dlp` cần phân giải luồng kèm cookie với `js_runtime = "node"`.
- Git bỏ qua tệp nhị phân, gói nén và thông tin xác thực cục bộ theo [`.gitignore`](.gitignore).

### Build, đóng gói & phím tắt

```powershell
cargo build --release --locked -p yourust-egui

# Đóng gói bản portable & ZIP (dist/yourust-win-x64)
.\scripts\package-release.ps1 -SkipBuild -Zip

# Tạo bộ cài đặt Inno Setup (dist/YouRust-Setup-x64.exe + .sha256.txt)
.\scripts\build-installer.ps1 -SkipAppBuild -Mode Inno
```

- `Ctrl+Shift+Space`: Phát / Tạm dừng (toàn cục).
- `Ctrl+Shift+Right` / `Ctrl+Shift+Left`: Bài tiếp / Bài trước (toàn cục).
- `Ctrl+M`: Bật / Tắt trình phát thu nhỏ Liquid Glass.
- `Ctrl+K`: Bảng lệnh nhanh · `Esc`: Thu gọn trang "Đang phát".
- Kiểm tra hoặc cập nhật `yt-dlp.exe` cho bản cũ:

```powershell
.\yourust.exe --check-yt-dlp-update
.\yourust.exe --update-yt-dlp
```
