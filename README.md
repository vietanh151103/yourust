# YouRust

<img src="crates/yourust/assets/icon/icon.png" width="72" height="72" alt="YouRust app icon">

**YouRust 3.0.5 · Windows x64 · Linux x64 · macOS arm64** · [Release notes / Ghi chú phát hành](https://github.com/vietanh151103/yourust/releases/tag/v3.0.5) · [SHA256SUMS.txt](https://github.com/vietanh151103/yourust/releases/download/v3.0.5/SHA256SUMS.txt)

- **Windows x64:** [YouRust-Setup-x64.exe](https://github.com/vietanh151103/yourust/releases/download/v3.0.5/YouRust-Setup-x64.exe) · [yourust-win-x64.zip](https://github.com/vietanh151103/yourust/releases/download/v3.0.5/yourust-win-x64.zip)
- **Linux x64:** [yourust_3.0.5_amd64.deb](https://github.com/vietanh151103/yourust/releases/download/v3.0.5/yourust_3.0.5_amd64.deb) · [yourust-linux-x64.tar.gz](https://github.com/vietanh151103/yourust/releases/download/v3.0.5/yourust-linux-x64.tar.gz)
- **macOS (Apple Silicon arm64):** [YouRust-macOS-arm64.dmg](https://github.com/vietanh151103/yourust/releases/download/v3.0.5/YouRust-macOS-arm64.dmg) · [yourust-macos-arm64.tar.gz](https://github.com/vietanh151103/yourust/releases/download/v3.0.5/yourust-macos-arm64.tar.gz)

**English** ([read below](#english)) · **Tiếng Việt** ([đọc bên dưới](#tiếng-việt)) · [Screenshots / Ảnh chụp](#screenshots)

<a id="screenshots"></a>

## Screenshots / Ảnh chụp màn hình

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

**YouRust** (`yourust`) is a fast, lightweight, native cross-platform music player built in Rust for **Windows, Linux, and macOS** — no Electron, ~54–70 MB RAM on Windows, cross-platform audio/video playback, synchronized karaoke lyrics, and a Liquid Glass floating mini player.

> Personal project, **not affiliated with YouTube or Google**.

### About YouRust

- **Cross-platform playback engine (`v3.0.0`):** Rust desktop UI built with `eframe`/`egui`, `rodio` + `symphonia` (AAC, ALAC, FLAC, ISOMP4, MKV, MP3, OGG, PCM, Vorbis, WAV) + `rusty-opus` + `rubato`, full DSP chain (`eq` → `stereo` → `reverb` → `tempo` → `limiter` → `spectrum`), 4-worker parallel seek-aware stream buffer (`Range:`, `?range=`, HLS `.m3u8`, DASH fMP4), and `openh264` H.264 video decoding (with Windows Media Foundation fallback for High Profile on Windows).
- **Synchronized Lyrics & Transliteration:** Multi-provider synced lyrics (`Better Lyrics`, `Unison`, `BiniLyrics`, `LRCLIB`, plain YTM, custom LRC/TTML/JSON provider, and optional QQ/NetEase/Kugou), offline Chinese Pinyin, Korean Revised Romanization, Japanese Romaji (`lindera` + `wana_kana`, lazy IPADIC download), and batch lyric translation.
- **Liquid Glass Dynamic Mini Player:** Self-sizing single-line floating capsule (`38 px` tall) with in-place crossfading Latin-only lyrics that morphs smoothly via spring physics into a glass control card on hover/click.
- **Offline downloads & Spotify Import:** Save tracks as M4A with sidecar LRC/TXT lyrics for offline playback, and import/auto-sync Spotify playlists & Liked Songs via the Spotify Web Player flow.
- **Listening Together / Jam:** Sync playback with friends over LAN/VPN (`LocalRelay`) or through a [self-hosted relay](relay/README.md) using native WinHTTP WebSockets on Windows and an RFC 6455 `rustls` WebSocket client (`portable_ws`) on Linux/macOS.
- **OS Integration & Discord Rich Presence:** `souvlaki` OS media controls (SMTC / MPRIS / Now Playing), Discord Rich Presence (Windows named pipe + Unix domain socket, built-in default Application ID), Last.fm scrobbling, SponsorBlock, system tray, global hotkeys, and SHA-256 verified updates via GitHub Releases on Windows.
- **Bilingual UI:** Complete `en-US` and `vi-VN` localization parity checked by automated tests.

### Workspace Structure

| Crate | Role |
|---|---|
| `yourust` | Cross-platform desktop UI (`egui`/`eframe`), 30+ themes, audio/video engine (`rodio`/`symphonia`/`openh264`), karaoke lyrics, `portable_ws` Jam client, Liquid Glass mini player |
| `yourust-source` | `MusicSource` trait, InnerTube API client, direct stream resolver, and `DefaultHttpTransport` (WinHTTP on Windows, `ureq` on Linux/macOS) |
| `yourust-lyrics` | Synced lyric providers (incl. custom provider), matching, LRC/TTML/QRC/KRC/YRC parsing, disk cache, and cross-platform HTTP |
| `yourust-translit` | Offline Chinese (Pinyin), Korean (Revised Romanization), and Japanese (Hepburn Romaji via `lindera`/`wana_kana`) transliteration |
| `yourust-platform` | WebView2 login (Windows), Credential Manager/DPAPI (Windows), macOS/XDG paths & `0o600` private file storage (non-Windows), Discord RPC (Windows pipe & Unix socket) |
| `yourust-setup` | Native single-file Windows installer/uninstaller fallback (`--silent`) |

### Installation by OS

Download the latest release from [GitHub Releases](https://github.com/vietanh151103/yourust/releases/latest) (direct links for `v3.0.5` at the top of this README). Verify downloads against [`SHA256SUMS.txt`](https://github.com/vietanh151103/yourust/releases/download/v3.0.5/SHA256SUMS.txt) or the matching `.sha256.txt` asset.

#### Windows x64
- **Installer (recommended):** Download and run **`YouRust-Setup-x64.exe`** (Inno Setup). Default per-user install path is `%LOCALAPPDATA%\Programs\YouRust`; choose all-users during setup for a system-wide install. Check for updates in **Settings → About → Updates** (SHA-256 verified before install).
- **Portable ZIP:** Extract **`yourust-win-x64.zip`** and run `yourust.exe`. Keep `WebView2Loader.dll` next to `yourust.exe`.

#### Linux x64
- **Debian / Ubuntu (`.deb`):**
  ```bash
  sudo apt install ./yourust_3.0.5_amd64.deb
  ```
  Installs `/usr/bin/yourust`, icon (`hicolor/512x512`), and `.desktop` launcher (including the `yourust://` URL handler), integrates with Ubuntu App Center / `apt`, and refreshes the desktop and icon caches automatically.
- **Uninstall / clean purge:**
  ```bash
  sudo apt remove yourust
  # Clean purge (removes package metadata and refreshes desktop/icon cache):
  sudo apt remove --purge yourust
  ```
  Optional per-user config and data live in `~/.config/yourust` and `~/.local/share/yourust` (remove manually if desired).
- **Portable tarball (`.tar.gz`):**
  ```bash
  tar -xzf yourust-linux-x64.tar.gz
  cd yourust-linux-x64
  ./yourust
  ```

#### macOS (Apple Silicon `arm64`)
- **DMG installer:** Open **`YouRust-macOS-arm64.dmg`** and drag **`YouRust.app`** into **Applications**.
- **Portable archive:** Extract **`yourust-macos-arm64.tar.gz`** and move **`YouRust.app`** to `/Applications`.
- **Gatekeeper (ad-hoc signed build):** Because the macOS build is ad-hoc signed and not notarized with an Apple Developer ID, macOS may block the first launch. Either **Right-click `YouRust.app` → Open → Open**, or clear the quarantine attribute in Terminal:
  ```bash
  xattr -dr com.apple.quarantine /Applications/YouRust.app
  ```

### Known Limitations on Linux & macOS (v3.0.x)

- **Session storage:** Credentials on Linux and macOS are currently stored in an owner-only (`0o600`) private file (`session.dat`) rather than Secret Service / macOS Keychain.
- **Interactive sign-in:** Embedded Google and Spotify WebView login (WebView2) is Windows-only. On Linux/macOS, use manual cookie import where supported.
- **macOS signing:** The `.app` / `.dmg` is ad-hoc signed (not notarized); see the Gatekeeper step above.
- **Video decoding:** H.264 uses `openh264` on Linux and macOS without a secondary hardware decoder fallback.
- **Hardware testing status:** Linux and macOS builds and unit tests are verified on GitHub Actions CI & Release workflows, but have not yet been manually tested on physical Linux or macOS machines.

### Build from Source

- **Linux system dependencies (Debian/Ubuntu):**
  ```bash
  sudo apt-get update
  sudo apt-get install -y \
    libasound2-dev libdbus-1-dev libgtk-3-dev libxkbcommon-dev \
    libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev \
    libwayland-dev desktop-file-utils pkg-config nasm
  cargo build --release --locked -p yourust

  # Build a local .deb package (amd64 / arm64) + SHA-256:
  bash packaging/linux/build-deb.sh
  # Or with cargo-deb:
  cargo deb -p yourust
  ```
- **macOS:**
  ```bash
  cargo build --release --locked -p yourust
  ```
- **Windows:** Place `WebView2Loader.dll` (x64) in `bin/` before packaging. Binaries, archives, and local credentials are excluded by [`.gitignore`](.gitignore).
  ```powershell
  cargo build --release --locked -p yourust

  # Package portable folder & ZIP (dist/yourust-win-x64)
  .\scripts\package-release.ps1 -SkipBuild -Zip

  # Build Inno Setup installer (dist/YouRust-Setup-x64.exe + .sha256.txt)
  .\scripts\build-installer.ps1 -SkipAppBuild -Mode Inno
  ```

### Shortcuts

- `Ctrl+Shift+Space`: Play / Pause (global)
- `Ctrl+Shift+Right` / `Ctrl+Shift+Left`: Next / Previous track (global)
- `Ctrl+M`: Toggle Liquid Glass Mini Player
- `Ctrl+K`: Command Palette · `Esc`: Collapse Now Playing

### Credits & Licenses

- **UI/UX and performance (`crates/yourust`):** Layouts, 30+ themes, karaoke lyrics renderer, shaders, icons, and localizations are adapted from **[grapedjuice/ytm-rs](https://github.com/grapedjuice/ytm-rs)** under `GPL-3.0-only` (see [`crates/yourust/LICENSE`](crates/yourust/LICENSE)).
- **Liquid Glass Mini Player Inspiration:** Capsule proportions and spring morphing behavior in `mini.rs` were inspired by **[AndrewQng/DynamicRust](https://github.com/AndrewQng/DynamicRust)** (`GPL-3.0`).
- **Fonts & Shaders:** Inter, DM Sans, Google Sans Flex, Figtree, Instrument Sans (`SIL OFL 1.1`), Lucide icons (`ISC`), Kawarp background shader port (`MIT`, Better Lyrics).

---

<a id="tiếng-việt"></a>

## Tiếng Việt

**YouRust** (`yourust`) là ứng dụng nghe nhạc native, siêu nhẹ và đa nền tảng viết bằng Rust cho **Windows, Linux và macOS** — không dùng Electron, tiêu tốn ~54–70 MB RAM trên Windows, hỗ trợ phát âm thanh/video đa nền tảng, karaoke lyrics đồng bộ và trình phát thu nhỏ Liquid Glass.

> Dự án cá nhân, **không liên kết với YouTube/Google** (Not affiliated with YouTube or Google).

### Giới thiệu (About)

- **Engine phát âm thanh & video đa nền tảng (`v3.0.0`):** Giao diện Rust với `eframe`/`egui`, giải mã âm thanh bằng `rodio` + `symphonia` (AAC, ALAC, FLAC, ISOMP4, MKV, MP3, OGG, PCM, Vorbis, WAV) + `rusty-opus` + `rubato`, giữ trọn chuỗi DSP (`eq` → `stereo` → `reverb` → `tempo` → `limiter` → `spectrum`), bộ đệm stream song song 4 worker (`Range:`, `?range=`, HLS `.m3u8`, DASH fMP4), và giải mã video H.264 bằng `openh264` (kèm fallback Windows Media Foundation cho High Profile trên Windows).
- **Lyrics đồng bộ & Phiên âm:** Hỗ trợ đa nguồn lời bài hát (`Better Lyrics`, `Unison`, `BiniLyrics`, `LRCLIB`, plain YTM, nguồn tùy chỉnh LRC/TTML/JSON và tùy chọn QQ/NetEase/Kugou), phiên âm offline tiếng Trung (Pinyin), tiếng Hàn (Revised Romanization), tiếng Nhật (Romaji qua `lindera` + `wana_kana`, tải lười IPADIC) cùng dịch lời bài hát.
- **Trình phát thu nhỏ Liquid Glass:** Con nhộng nổi cao `38 px` hiển thị lời **1 dòng** với crossfade mờ tại chỗ và tự co giãn theo câu lời; rê chuột hoặc bấm để bung mượt thành thẻ điều khiển kính bằng lò xo vật lý.
- **Tải nhạc offline & Nhập Spotify:** Lưu bài hát dạng M4A kèm lời LRC/TXT để nghe offline, đồng thời hỗ trợ nhập & tự động đồng bộ playlist/Liked Songs từ Spotify Web Player.
- **Cùng nghe / Jam:** Đồng bộ nhạc qua LAN/VPN (`LocalRelay`) hoặc [máy chủ trung chuyển tự triển khai](relay/README.md) (WinHTTP WebSocket trên Windows; client RFC 6455 `portable_ws` qua `rustls` trên Linux/macOS).
- **Tích hợp hệ điều hành & Discord Rich Presence:** Điều khiển media qua `souvlaki` (SMTC / MPRIS / Now Playing), Discord Rich Presence (Windows named pipe + Unix domain socket, có sẵn Application ID mặc định), Last.fm, SponsorBlock, khay hệ thống, phím tắt toàn cục và tự cập nhật kiểm tra SHA-256 trên Windows.
- **Đa ngôn ngữ:** Bản địa hóa đầy đủ `en-US` và `vi-VN` được kiểm tra bằng unit test tự động.

### Cấu trúc workspace

| Crate | Vai trò |
|---|---|
| `yourust` | Giao diện desktop đa nền tảng (`egui`/`eframe`), 30+ theme, audio/video engine (`rodio`/`symphonia`/`openh264`), karaoke lyrics, client Jam `portable_ws`, mini player Liquid Glass |
| `yourust-source` | Trait `MusicSource`, client API InnerTube, bộ lấy stream trực tiếp và `DefaultHttpTransport` (WinHTTP trên Windows, `ureq` trên Linux/macOS) |
| `yourust-lyrics` | Nguồn lyric đồng bộ (gồm nguồn tùy chỉnh), khớp bài, phân tích LRC/TTML/QRC/KRC/YRC, cache ổ đĩa và HTTP đa nền tảng |
| `yourust-translit` | Phiên âm offline tiếng Trung (Pinyin), tiếng Hàn (Revised Romanization) và tiếng Nhật (Romaji Hepburn qua `lindera`/`wana_kana`) |
| `yourust-platform` | Đăng nhập WebView2 (Windows), Credential Manager/DPAPI (Windows), đường dẫn macOS/XDG & file `0o600` (non-Windows), Discord RPC (pipe Windows & Unix socket) |
| `yourust-setup` | Trình cài đặt & gỡ cài đặt Windows 1 tệp dự phòng (`--silent`) |

### Cài đặt theo hệ điều hành

Tải bản phát hành mới nhất tại [GitHub Releases](https://github.com/vietanh151103/yourust/releases/latest) (link trực tiếp `v3.0.5` ở đầu README). Có thể kiểm tra toàn vẹn bằng [`SHA256SUMS.txt`](https://github.com/vietanh151103/yourust/releases/download/v3.0.5/SHA256SUMS.txt) hoặc tệp `.sha256.txt` đi kèm.

#### Windows x64
- **Bộ cài Inno Setup (khuyên dùng):** Tải và chạy **`YouRust-Setup-x64.exe`**. Thư mục mặc định cho tài khoản hiện tại là `%LOCALAPPDATA%\Programs\YouRust` (hoặc chọn cài cho mọi người dùng). Kiểm tra cập nhật tại **Cài đặt → Giới thiệu → Cập nhật** (có xác minh SHA-256).
- **Bản portable ZIP:** Giải nén **`yourust-win-x64.zip`** và chạy `yourust.exe`. Giữ `WebView2Loader.dll` nằm cạnh `yourust.exe`.

#### Linux x64
- **Debian / Ubuntu (`.deb`):**
  ```bash
  sudo apt install ./yourust_3.0.5_amd64.deb
  ```
  Cài `/usr/bin/yourust`, biểu tượng (`hicolor/512x512`), tệp `.desktop` (hỗ trợ liên kết `yourust://`), hiển thị trong Ubuntu App Center / `apt` và tự cập nhật desktop/icon cache.
- **Gỡ cài đặt sạch:**
  ```bash
  sudo apt remove yourust
  # Gỡ sạch (xóa metadata gói và cập nhật lại desktop/icon cache):
  sudo apt remove --purge yourust
  ```
  Cấu hình và dữ liệu người dùng (nếu có) nằm tại `~/.config/yourust` và `~/.local/share/yourust` (có thể tự xóa nếu muốn).
- **Bản portable (`.tar.gz`):**
  ```bash
  tar -xzf yourust-linux-x64.tar.gz
  cd yourust-linux-x64
  ./yourust
  ```

#### macOS (Apple Silicon `arm64`)
- **Bộ cài `.dmg`:** Mở **`YouRust-macOS-arm64.dmg`** và kéo **`YouRust.app`** vào thư mục **Applications**.
- **Bản nén `.tar.gz`:** Giải nén **`yourust-macos-arm64.tar.gz`** và chép **`YouRust.app`** vào `/Applications`.
- **Gatekeeper (bản ký ad-hoc):** Do bản macOS hiện được ký ad-hoc (chưa notarize bằng Apple Developer ID), macOS có thể chặn lần mở đầu tiên. Hãy **chuột phải vào `YouRust.app` → Open → Open**, hoặc gỡ cờ quarantine bằng Terminal:
  ```bash
  xattr -dr com.apple.quarantine /Applications/YouRust.app
  ```

### Giới hạn hiện tại trên Linux & macOS (v3.0.x)

- **Lưu phiên đăng nhập:** Trên Linux và macOS hiện lưu phiên trong tệp riêng quyền chỉ chủ sở hữu (`0o600`, `session.dat`), chưa tích hợp Secret Service / macOS Keychain.
- **Đăng nhập WebView:** Cửa sổ đăng nhập Google/Spotify bằng WebView2 hiện chỉ có trên Windows. Trên Linux/macOS dùng phương án nhập cookie thủ công nếu cần.
- **Chữ ký ứng dụng macOS:** `.app` / `.dmg` chỉ ký ad-hoc (chưa notarize); cần làm theo bước Gatekeeper ở trên khi mở lần đầu.
- **Giải mã video H.264:** Chỉ dùng `openh264` trên Linux/macOS, chưa có decoder phần cứng dự phòng thứ hai.
- **Trạng thái kiểm thử thực tế:** Bản Linux và macOS đã build/pass unit test và đóng gói trên GitHub Actions, nhưng chưa kiểm thử chạy thực tế trên máy Linux/macOS vật lý.

### Tự build từ mã nguồn

- **Linux (Debian/Ubuntu):**
  ```bash
  sudo apt-get update
  sudo apt-get install -y \
    libasound2-dev libdbus-1-dev libgtk-3-dev libxkbcommon-dev \
    libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev \
    libwayland-dev desktop-file-utils pkg-config nasm
  cargo build --release --locked -p yourust

  # Đóng gói .deb cục bộ (amd64 / arm64) kèm SHA-256:
  bash packaging/linux/build-deb.sh
  # Hoặc dùng cargo-deb:
  cargo deb -p yourust
  ```
- **macOS:**
  ```bash
  cargo build --release --locked -p yourust
  ```
- **Windows:** Đặt `WebView2Loader.dll` (x64) vào `bin/` trước khi đóng gói. Git bỏ qua tệp nhị phân, gói nén và thông tin xác thực cục bộ theo [`.gitignore`](.gitignore).
  ```powershell
  cargo build --release --locked -p yourust

  # Đóng gói bản portable & ZIP (dist/yourust-win-x64)
  .\scripts\package-release.ps1 -SkipBuild -Zip

  # Tạo bộ cài đặt Inno Setup (dist/YouRust-Setup-x64.exe + .sha256.txt)
  .\scripts\build-installer.ps1 -SkipAppBuild -Mode Inno
  ```

### Phím tắt

- `Ctrl+Shift+Space`: Phát / Tạm dừng (toàn cục).
- `Ctrl+Shift+Right` / `Ctrl+Shift+Left`: Bài tiếp / Bài trước (toàn cục).
- `Ctrl+M`: Bật / Tắt trình phát thu nhỏ Liquid Glass.
- `Ctrl+K`: Bảng lệnh nhanh · `Esc`: Thu gọn trang "Đang phát".

### Ghi công & Giấy phép

- **UI/UX và hiệu năng (`crates/yourust`):** Bố cục cửa sổ, 30+ theme, trình hiển thị karaoke lyrics, shader nền, biểu tượng và bản địa hóa được chuyển thể từ **[grapedjuice/ytm-rs](https://github.com/grapedjuice/ytm-rs)** (giấy phép `GPL-3.0-only`, xem [`crates/yourust/LICENSE`](crates/yourust/LICENSE)).
- **Cảm hứng Mini Player Liquid Glass:** Kích thước con nhộng và chuyển động lò xo trong `mini.rs` tham khảo từ **[AndrewQng/DynamicRust](https://github.com/AndrewQng/DynamicRust)** (`GPL-3.0`).
- **Phông chữ & Shader:** Inter, DM Sans, Google Sans Flex, Figtree, Instrument Sans (`SIL OFL 1.1`), Lucide icons (`ISC`), Kawarp background shader (`MIT`, Better Lyrics).
- Các crate backend (`yourust-source`, `yourust-lyrics`, `yourust-translit`, `yourust-platform`) do YouRust phát triển và nối vào UI qua [`crates/yourust/src/backend.rs`](crates/yourust/src/backend.rs).
