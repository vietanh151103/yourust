# Tiến độ: YouRust

Agent cập nhật file này sau mỗi nhiệm vụ. Không xóa lịch sử, chỉ thêm.

## Trạng thái nhiệm vụ
| ID | Nhiệm vụ | Trạng thái | Ghi chú |
|---|---|---|---|
| T0 | Thử nghiệm khả thi (đăng nhập + phát) | Xong | Chốt theo Phương án A: WebView2 + `yt-dlp` (`--js-runtimes node`) + `libmpv2` hoạt động sạch (`Exit code 0`, không quảng cáo, Opus `139.5–166.6 kbps` VBR `itag 251`, RAM đang phát `63.6 MB` WorkingSet / `43.1 MB` Private, trễ `8.37 s`, 0 tiến trình/file cookie sót) |
| T1 | Khung dự án | Xong | Cargo workspace `yourust` gồm 6 crate `yourust-*`, release profile (`opt-level="s"`, LTO, strip, panic=abort), logger cấp độ, cấu hình TOML (`AppConfig`), `.gitignore`, `README.md`, `Cargo.lock`; `clippy`, `test`, `build --release` sạch |
| T2 | Module phát nhạc | Xong | `crates/yourust-player` bọc `libmpv2` chạy trên thread OS riêng (`yourust-player`), giao tiếp qua `std::sync::mpsc` (`PlayerHandle`, `PlayQueue`, phát/tạm dừng, seek, âm lượng, repeat, sự kiện vị trí ~2 lần/giây, hết bài, lỗi), tích hợp chế độ test CLI `--play` trong `yourust-app`; test offline WAV + test phát YouTube Music qua CLI đều đạt (`Exit code 0`, `Leaked processes: 0`) |
| T3 | Dữ liệu YouTube Music | Xong | Trait `MusicSource` + `YtmClient` (InnerTube `WEB_REMIX` qua WinHTTP) trong `crates/yourust-source`: tìm kiếm, chi tiết bài/album/nghệ sĩ, tải ảnh bìa, `DiskCache` (TTL + hash FNV-1a), `RateLimiter` (`1000 ms`) & chặn 429/captcha; test offline (8/8) + test thật `--search` qua CLI trả 14 bài/3 album/6 nghệ sĩ và gọi lại lấy từ cache (`from_cache=true`, `network_requests=1`, `13 ms`) |
| T4 | Khung giao diện | Xong | Khung `iced 0.13.1` (`wgpu` + `image` + `tokio`) trong `crates/yourust-app/src/ui.rs`: sidebar, thanh player dưới, trang Tìm kiếm kèm thumbnail ~120px cache đĩa, bấm phát qua `PlayerHandle`. CPU idle đạt (`0.02%` sys / `0.21%` 1-core), nhưng RAM (`182.8 MB` WS idle, `213.9 MB` WS khi phát) vượt ngân sách `40-80 MB` do `wgpu` Vulkan + `fontdb`; đã báo cáo và đề xuất phương án (không tự đổi framework) |
| T5 | Hoàn thiện đăng nhập | Xong | Chủ dự án đã xác nhận chạy thử đăng nhập WebView2 thật thành công, 0 tiến trình `msedgewebview2` sót và nút Đăng xuất xóa sạch cookie |
| T6 | Thư viện và phát liên tục | Xong | Đã nối cookie vào `YtmClient` (`SAPISIDHASH` SHA-1 pure Rust) + `yourust-player` (`SetCookieFile` + `TempCookieFile`), triển khai Trang chủ/Duyệt/Thư viện (Bài đã thích + Lịch sử)/Playlist/Radio/Hàng chờ/Like-Unlike/Chi tiết Album-Nghệ sĩ-Playlist/Autoplay Radio. Chủ dự án đã chạy `.\run-yourust.ps1 -Build` và xác nhận các màn hình hoạt động với tài khoản thật |
| T7 | Trang "Đang phát" và nền động | Xong | `crates/yourust-app/src/artwork.rs`, `src/now_playing_bg.rs` và `src/ui.rs`: trang "Đang phát" kiểu Apple Music (ảnh bìa lớn bo góc đổ bóng, điều khiển phát/seek/like/radio/lặp/tự phát, tab Lời bài hát chờ T8 & Tiếp theo), tách bảng 3 màu chủ đạo từ ảnh bìa (`=w544-h544`), shader nền WGSL gradient 3 màu mờ chuyển mượt (`550 ms`) khi đổi bài & mở/đóng (`240 ms`), dừng tick khi hết animation hoặc mất tiêu điểm; `clippy`, `34/34` test, `build --release` sạch và CPU đang phát đo 30s đạt `0.25%` sys |
| T8 | Lõi lyric | Chưa làm | |
| T9 | Thêm nguồn lyric và từng từ | Chưa làm | |
| T10 | Phiên âm | Chưa làm | |
| T11 | Hiệu ứng lyric | Chưa làm | |
| T12 | Tích hợp hệ thống | Chưa làm | |
| T13 | Tối ưu và đóng gói | Chưa làm | |

Trạng thái: Chưa làm / Đang làm / Xong / Xong một phần / BLOCKED

## BLOCKED
(Mỗi mục: nhiệm vụ, lỗi chính xác, 3 cách đã thử, giả thuyết nguyên nhân, đề xuất)

## Quyết định
- Tên app: YouRust (do chủ dự án chọn). Crate/binary: `yourust`.
- Đăng nhập: dùng cửa sổ WebView2 riêng của app (chủ dự án đã chọn). KHÔNG làm đăng nhập qua trình duyệt mặc định + tiện ích mở rộng; KHÔNG đọc cookie từ kho trình duyệt (Chrome/Edge mã hóa gắn với trình duyệt nên không đọc được từ ngoài). Dự phòng: dán cookie thủ công.
- 2026-12-07: Ở T0, thử nghiệm thẳng luồng đăng nhập WebView2 (thay vì file `cookies.txt` ngoài dự án) theo yêu cầu của chủ dự án.
- 2026-12-07: Máy chưa cài Visual Studio C++ Build Tools nên cài Rust với toolchain `stable-x86_64-pc-windows-gnu` (đi kèm linker MinGW và khớp trực tiếp với `libmpv.dll.a` của `shinchiro/mpv-winbuild-cmake`). Dùng `windows = "0.58"` + `webview2-com = "0.34"` (dùng `windows-targets` import lib có sẵn, tránh lỗi thiếu `as.exe` khi `windows 0.59+` gọi `dlltool.exe`).
- 2026-12-07: `libmpv2` phải khởi tạo bằng `Mpv::with_initializer` với `load-scripts=yes` và `ytdl=yes` để nạp `ytdl_hook`.
- 2026-12-07: `yt-dlp 2026.12.06` cần `--js-runtimes node` khi giải stream YouTube kèm cookie.
- 2026-12-07: Đóng cửa sổ WebView2 phải gửi `PostMessageW` bất đồng bộ, không gọi `DestroyWindow` trực tiếp bên trong COM callback.
- 2026-12-07: Chốt T0 theo Phương án A (Opus ~140–167 kbps VBR itag `251`, không quảng cáo, RAM đang phát 63.6 MB) và chuyển sang T1.
- 2026-12-07: Ở T1, dùng `log` + custom logger nội bộ siêu nhẹ ghi thẳng ra `stderr` (không giữ buffer RAM) và `serde` + `toml` + `thiserror` cho cấu hình TOML (`config.toml`), không thêm crate nặng không cần thiết.
- 2026-12-07: Ở T2, dùng `std::sync::mpsc` kết hợp vòng chờ `mpv.wait_event` timeout động (`0.08 s` khi `Playing`/`Buffering`, `0.2 s` khi `Stopped`/`Paused`) trên thread riêng, không thêm crate channel hay async runtime thừa cho module phát nhạc.
- 2026-12-07: Ở T3, tự viết InnerTube `WEB_REMIX` client sau trait `MusicSource` dùng Windows `WinHTTP` qua `windows 0.58` (kèm `serde_json 1.0`) thay vì `reqwest`/`schannel` để tránh kéo `windows-sys >= 0.60`/`ring` trên toolchain GNU và giữ file thực thi siêu nhẹ.
- 2026-12-07: Ở T4, dùng `iced 0.13.1` (`wgpu`, `image`, `tokio`) với `Subscription` đọc kênh `PlayerEvent` ngủ hoàn toàn khi idle (không timer polling); ghim `libloading 0.8.6`, `winapi-util 0.1.8`, `parking_lot 0.11.2` trong `Cargo.lock` để không kéo `windows-link` trên toolchain `x86_64-pc-windows-gnu`. Không tự đổi framework UI khi thấy RAM vượt 40–80 MB; chờ quyết định của chủ dự án.
- 2026-12-07: Ở T5, lưu phiên cookie theo 2 tầng qua `windows 0.58` (không thêm crate ngoài): Windows Credential Manager (`YouRust:youtube_music_session`) nếu <= 2048 bytes, tự động chuyển sang file mã hóa Windows DPAPI (`%LOCALAPPDATA%\yourust\session.dpapi`) nếu vượt 2048 bytes.
- 2026-12-07: Ở T6, dùng SHA-1 pure Rust (RFC 3174) cho `SAPISIDHASH` (0 crate ngoài), tải lười dữ liệu từng màn hình khi người dùng mở tab, và gắn vòng đời `TempCookieFile` theo trạng thái đăng nhập/đăng xuất.
- 2026-12-07: Ở T7, dùng `iced::widget::shader` WGSL vẽ nền gradient mờ 3 màu chỉ render khi UI vẽ lại (không vòng lặp liên tục, chuyển động shader liên tục để dành cho T11), chuyển màu giới hạn `550 ms` / mở-đóng `240 ms` ở ~30 fps và tự dừng khi mất focus; dùng `image 0.24.9` (`jpeg`, `png`, `gif` — đã có sẵn trong `Cargo.lock`) để giải mã một lần, cắt vuông/resize `<=440px`, bo góc SDF và tách 3 màu chủ đạo trên thread nền, giải phóng ngay ảnh lớn cũ khi đổi bài.
(Mỗi mục thêm: ngày, quyết định, lý do)

## Dịch vụ và quyền đã được cấp
- 2026-12-07: Cài Rust toolchain (`Rustlang.Rustup` 1.29.3 -> `rustc 1.100.1`, `cargo 1.100.1`, `stable-x86_64-pc-windows-gnu`).
- 2026-12-07: Tải `yt-dlp.exe` (`2026.12.06`, 23,634,477 bytes, SHA-256 `ac8abef21e2c2a6a341cff7969b05497aad40390b22beb5ab1bd1cdcf8792df5`) và `mpv-dev-x86_64-20261207-git-afd386480c.7z` (`libmpv-2.dll`, 123,157,504 bytes, SHA-256 `ec8d6c6c3b3e17386190e096ef37d9e3b8da067ae57f16dea28c2306e4ffcb9e`) vào `bin/`.
- 2026-12-07: Mở cửa sổ đăng nhập WebView2 và gọi mạng tới YouTube/Google bằng tài khoản test để phát thử `https://music.youtube.com/watch?v=HOxWN893k9k`.
- 2026-12-07: Đã duyệt chạy đăng nhập thật WebView2 với tài khoản test và kiểm tra Đăng xuất xóa sạch cookie (T5).

## Số đo
| Mốc | RAM idle | RAM đang phát | Codec | Bitrate thực tế | Độ trễ | Quảng cáo | Kích thước file |
|---|---|---|---|---|---|---|---|
| T0 (`t0-poc`) | 18.3 MB WorkingSet / 17.4 MB Private | 63.6 MB WorkingSet / 43.1 MB Private | `opus` (`48000 Hz, 2 ch`) | `139.5–166.6 kbps` VBR (`itag 251`, ~137 kbps ABR) | `8.37 s` | Không (`254.0 s / 254 s`) | `yourust-t0-poc.exe`: `2.10 MB` (`2,201,740` bytes) |
| T1 (`yourust`) | - | - | - | - | - | - | `yourust.exe` (release): `519.0 KiB` (`531,456` bytes) |
| T2 (`yourust` + `libmpv2`) | - | - | - | - | - | - | `yourust.exe` (release): `610.5 KiB` (`625,152` bytes) |
| T3 (`yourust` + `YtmClient`) | - | - | - | - | - | - | `yourust.exe` (release): `741.0 KiB` (`758,784` bytes) |
| T4 (`yourust` + `iced` `wgpu`) | `182.8 MB` WS / `149.3 MB` Private (`0.02%` CPU sys / `0.21%` 1-core) | `213.9 MB` WS / `172.6 MB` Private (`0.28%` CPU sys / `3.33%` 1-core) | - | - | - | - | `yourust.exe` (release): `6.88 MiB` (`7,211,520` bytes) |
| T5 (`yourust` + WebView2/CredMan) | - | - | - | - | - | - | `yourust.exe` (release): `6.92 MiB` (`7,254,016` bytes) |
| T6 (`yourust` + Thư viện/Autoplay) | - | - | - | - | - | - | `yourust.exe` (release): `7.08 MiB` (`7,425,536` bytes) |
| T7 (`yourust` + Đang phát/Shader) | `197.5 MB` WS / `151.8 MB` Private (`0.06%` CPU sys / `0.68%` 1-core, 30s) | `220.2 MB` WS / `169.9 MB` Private (`0.25%` CPU sys / `3.02%` 1-core, 30s) | - | - | - | - | `yourust.exe` (release): `7.18 MiB` (`7,533,568` bytes) |
