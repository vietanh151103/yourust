# Tiến độ: YouRust

> Bản tóm tắt gọn để các cuộc trò chuyện sau đọc nhanh.
> Toàn bộ lịch sử chi tiết từ đầu tới `EGUI-72` (`v3.0.4`) được lưu nguyên vẹn tại [`docs/progress-archive.md`](docs/progress-archive.md).
> **Quy tắc giữ gọn:** khi mục `Nhật ký gần đây` vượt quá ~10 mục, chuyển các mục cũ sang `docs/progress-archive.md` và cập nhật bảng chặng bên dưới.

## Tổng quan hiện tại
- **Phiên bản phát hành mới nhất:** `v3.0.5` (commit `b3ca124`, Release run `53142215869` xanh 4/4 job: Windows x64, Linux x64, macOS arm64, Publish; CI run `53142211308` xanh 3/3 OS).
- **Release notes `v3.0.5`:** [`dist/RELEASE-NOTES-v3.0.5.md`](dist/RELEASE-NOTES-v3.0.5.md) (gitignored).
- **Kiến trúc workspace (6 crate):** `yourust` (`eframe`/`egui 0.37.0` + `wgpu 30.0.1`), `yourust-source`, `yourust-lyrics`, `yourust-translit`, `yourust-platform`, `yourust-setup`.
- **Môi trường build Windows trên máy hiện tại:** Visual Studio Build Tools 2022 `17.14.47` **đã cài sẵn** machine-wide tại `C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools`. Sandbox không thấy bản cài này nên cần chạy `cargo build` / `cargo test` với `BypassSandbox: true`.
- **Lưu ý Git:** luôn bỏ qua `PROMPTS.md` (đang staged) và không chạm `.gitignore` khi commit.

## Trạng thái nhiệm vụ
| Chặng / ID | Nội dung tóm tắt | Trạng thái | Ghi chú |
|---|---|---|---|
| EGUI-1..24 | Dựng `yourust-egui` nguyên bản UI/UX `ytm-rs` (dùng cá nhân), nối backend YTM/Lyrics/Video/DSP/Discord/Last.fm/SponsorBlock, tối ưu RAM (<100 MB), bộ cài Inno Setup, auto-update, mini Liquid Glass, phát hành `v0.2.0`–`v0.2.2` | Xong | Chi tiết trong `docs/progress-archive.md` |
| EGUI-25..42 | Audio chất lượng cao (`256 kbps`), log `yourust.log`, đăng nhập WebView2 & Brand Accounts, fMP4 native + gỡ hẳn `libmpv`/`yt-dlp`, tải offline M4A+LRC/TXT, hiệu ứng âm thanh, Listening Together/Jam (`relay/`), phát hành `v0.2.4`–`v0.2.7` | Xong | Chi tiết trong `docs/progress-archive.md` |
| EGUI-43..48 | Mở khóa `itag=141` 256kbps (`WEB_REMIX` + `rquickjs`), sửa trang Nghệ sĩ, Import & Auto-Sync Spotify, chọn nguồn lyrics & Romaji Nhật, giữ đăng nhập bền vững, bỏ file cookie thô, chuẩn hóa `en-US`/`vi-VN`, phát hành `v2.1.0`–`v2.3.1` | Xong | Chi tiết trong `docs/progress-archive.md` |
| EGUI-49..62 | Chuyển engine Audio/Video đa nền tảng (`rodio` + `symphonia` + `rusty-opus` + `rubato` + `openh264`), port Linux/macOS, đổi tên `yourust-egui` → `yourust`, tạo CI & Release workflow 3 OS, phát hành **`v3.0.0`** | Xong | Chi tiết trong `docs/progress-archive.md` |
| EGUI-63..68 | Phân trang playlist/Liked Songs >100 bài (`#1`, `@IamConfussion`), chuẩn hóa đóng gói Linux `.deb` (`.desktop`, icon `512×512`, `postinst`/`postrm`, smoke-checks), phát hành `v3.0.1`–`v3.0.2` | Xong | Chi tiết trong `docs/progress-archive.md` |
| EGUI-69 | Sửa lỗi `glutin: provided native window is not supported` trên Ubuntu (`eframe` `wayland`/`x11`) | Xong | Commit `0fecafd`, CI `52974249395` xanh 3/3 OS |
| EGUI-70 | Phát hành **`v3.0.3`** đa nền tảng | Xong | Commit `9e1f0e7`, Release `52977061453` xanh 4/4 |
| EGUI-71 | Sửa lỗi không hiện playlist import từ Spotify trong dialog Add to Playlist (`VL` prefix + refresh/optimistic sync) | Xong | `21 passed; 0 failed` |
| EGUI-72 | Phát hành **`v3.0.4`** đa nền tảng | Xong | Commit `fec4ac8`, Release `53015029309` xanh 4/4 |
| EGUI-73 | Sửa giật khung hình & delay khi chuyển từ Bài hát sang Video (ưu tiên `MfH264Decoder` trên Windows, sửa `pending` PTS & clock race `Start::Swap`) | Xong | `73 passed; 0 failed`, clippy sạch |
| EGUI-74 | Phát hành **`v3.0.5`** đa nền tảng | Xong | Commit `b3ca124`, Release `53142215869` xanh 4/4, CI `53142211308` xanh 3/3 |

Trạng thái: Chưa làm / Đang làm / Xong / Xong một phần / BLOCKED

## BLOCKED
(Không có)

## Quyết định (đang còn hiệu lực)
- **Tên & nhận diện:** app là **YouRust**, crate/binary là `yourust`. Không dùng logo/nhãn YouTube/Google trong giao diện.
- **UI/UX:** `crates/yourust` chuyển thể nguyên bản UI/UX từ `grapedjuice/ytm-rs` (`GPL-3.0-only`, giữ `LICENSE` & ghi công ở `README.md`) trên `eframe`/`egui 0.37.0` + `wgpu 30.0.1`.
- **Engine đa nền tảng (`v3.0.x`):** audio dùng `rodio` + `symphonia` + `rusty-opus` + `rubato` và Parallel Seek-Aware Stream Buffer 4 worker; video H.264 ưu tiên Windows Media Foundation (`MfH264Decoder`) trên Windows (fallback `openh264`) và dùng `openh264` trên Linux/macOS (`EGUI-73`). Đã gỡ hoàn toàn `libmpv-2.dll` và `yt-dlp.exe`.
- **Đăng nhập & bí mật:** dùng cửa sổ WebView2 riêng của app (lưu bằng Credential Manager/DPAPI trên Windows, file `0o600` trên Unix); không đọc cookie từ kho trình duyệt, không lưu mật khẩu/cookie thô.
- **Dịch & phiên âm lời:** phiên âm offline (`yourust-translit`, gồm pinyin Trung, RR Hàn, Romaji Nhật); dịch qua endpoint công khai không gửi cookie và có cache.
- **Tải offline:** ngoại lệ theo yêu cầu chủ dự án (`EGUI-38`) hỗ trợ tải M4A AAC + sidecar `.lrc`/`.txt` phát trực tiếp không cần mạng.
- **Chuẩn hóa ID playlist (`EGUI-71`):** luôn so sánh bằng ID đã bỏ tiền tố `VL` (`canonical_playlist_id`) vì `FEmusic_liked_playlists` trả `VLPL...` trong khi `playlist/create` / `get_add_to_playlist` trả `PL...`.
- **Đóng gói & phát hành:** GitHub Actions `.github/workflows/release.yml` tự build 3 OS khi push tag `v*` (Windows Inno Setup + `.zip`, Linux `.deb` + `.tar.gz`, macOS `.dmg` + `.tar.gz`, kèm `SHA256SUMS.txt`).

## Dịch vụ và quyền đã được cấp
- Đã duyệt trước đó (chi tiết ngày cấp trong `docs/progress-archive.md`):
  - **YouTube / YouTube Music:** phát/kiểm tra stream, đăng nhập WebView2 riêng, đọc log `yourust.log` cục bộ.
  - **GitHub & Releases API (`vietanh151103/yourust`):** kiểm tra tự cập nhật, `git push`, gắn tag và phát hành đến `v3.0.5`.
  - **Cloudflare Workers (`yourust-jam-relay`):** triển khai relay Cùng nghe (gồm route `/join`).
  - **Discord Desktop:** kiểm tra trạng thái Rich Presence thử nghiệm.
  - **Spotify Web API (PKCE):** luồng Import & Auto-Sync do người dùng tự cấu hình Client ID.
  - **VS 2022 Build Tools (2027-01-01):** chủ dự án đồng ý cài machine-wide; kiểm tra xác nhận đã cài sẵn `17.14.47`.

## Nhật ký gần đây

### EGUI-69 · Sửa lỗi `glutin: provided native window is not supported` trên Ubuntu (`eframe` `wayland`/`x11`) — Xong
- **Commit & push:** `0fecafd` (`Enable wayland and x11 features on eframe to fix Linux GUI startup`).
- **Nguyên nhân gốc:** `crates/yourust/Cargo.toml` đặt `eframe` với `default-features = false` nhưng thiếu feature `"wayland"` và `"x11"`, khiến `glutin` không biên dịch backend Wayland/X11.
- **Đã sửa:** bật `"wayland", "x11"` trên `eframe`; chuyển `libwayland-egl1`, `libwayland-cursor0` từ `Recommends` lên `Depends` trong `[package.metadata.deb]` và `packaging/linux/build-deb.sh`. Cập nhật `Cargo.lock` tối thiểu (9 gói bắc cầu chuẩn từ crates.io).
- **Kiểm tra:** CI run `52974249395` **PASS 3/3 OS** (Linux `6m27s`, Windows `8m28s`, macOS `7m33s`).

### EGUI-70 · Phát hành **YouRust v3.0.3** (sửa lỗi `glutin` Wayland/X11 trên Ubuntu) — Xong
- **Commit & tag:** `9e1f0e7`, tag `v3.0.3`, đã push lên `origin`.
- **Release run `52977061453`:** 4/4 job xanh (Linux `5m10s`, Windows `8m21s`, macOS `6m32s`, Publish `25s`).
- **Release:** `https://github.com/vietanh151103/yourust/releases/tag/v3.0.3` (13 assets, `.deb` SHA-256 `0ddb2fd5b0926609836de0c114e4ebaf1282c760769dd9c78f3ddc4b7b0848bd`).

### EGUI-71 · Sửa lỗi không hiện playlist import từ Spotify trong dialog Add to Playlist — Xong
- **Nguyên nhân gốc:** `YtmClient::get_library_playlists()` trả `browseId` có tiền tố `VL` (`VLPL...`), còn `playlists_to_add_to` (`collections.rs`) lọc cứng `id.starts_with("PL")` và thiếu fallback `sidebar_cache`; các điểm đối chiếu ID khác (`Ticks`, drag-drop sidebar, `row_for_playlist`) cũng chưa chuẩn hóa `VL`; luồng import/sync chưa chèn lạc quan playlist mới (kể cả part tách `> 5000` bài) và `sync_once` chưa đánh dấu refresh thư viện.
- **Đã sửa (0 crate mới):**
  - `collections.rs`: thêm `canonical_playlist_id`, `is_addable_playlist_id`, `filter_playlists_to_add_to`, `merge_library_playlists`, `App::upsert_library_playlists`; cập nhật `playlists_to_add_to` (fallback `sidebar_cache`) và `pinned_first`.
  - `dialogs.rs`: thêm `#[derive(Debug)]` cho `Tick`, thêm `Ticks::set`/`unset` và chuẩn hóa ID bằng `canonical_playlist_id`.
  - `responses.rs` / `shell.rs` / `actions.rs`: cập nhật `sidebar_cache`, dùng `ticks.unset`, dùng `is_addable_playlist_id`/`canonical_playlist_id` cho kéo thả sidebar, gọi `request_library()` nếu `self.library.is_none()`.
  - `transfer/mod.rs` / `transfer/sync.rs` / `ui/transfer.rs`: thêm `library_dirty`/`liked_dirty`, chuẩn hóa `VL` trong `row_for_playlist`, thêm `imported_playlist_cards` và chèn lạc quan + refresh trong `poll`.
  - **Unit test:** thêm 4 test mới trong `ui::collections`, `ui::dialogs`, `ui::transfer`.
- **Kiểm tra:** `rustfmt --check` `EXIT=0`; `cargo test -p yourust --offline -- ui::collections ui::dialogs ui::transfer transfer::sync` (ngoài sandbox): **`21 passed; 0 failed; 0 ignored` (`0.09s`)**.

### EGUI-72 · Phát hành **YouRust v3.0.4** (sửa lỗi không hiện playlist import từ Spotify trong Add to Playlist) — Xong
- **Commit & tag:** `fec4ac8` (14 tệp, không dính `PROMPTS.md`), tag `v3.0.4`, đã push lên `origin`.
- **Kiểm tra trước push:** `cargo test -p yourust --offline --locked -- ui::collections ui::dialogs ui::transfer transfer::sync`: **`21 passed; 0 failed; 0 ignored` (`0.02s`)**.
- **Release run `53015029309`:** 4/4 job xanh (Linux `5m41s`, macOS `7m55s`, Windows `9m45s`, Publish `23s`).
- **Release:** `https://github.com/vietanh151103/yourust/releases/tag/v3.0.4` (13 assets):
  - Windows x64: `YouRust-Setup-x64.exe` (`11.181.072 B`), `yourust-win-x64.zip` (`12.363.297 B`) + `.sha256.txt`
  - Linux x64: `yourust_3.0.4_amd64.deb` (`11.608.890 B`, SHA-256 `175d1ce97b3e82516211d168c43f5a9c4fb90379f96d0c9285c615f0f8d840a8`), `yourust-linux-x64.tar.gz` (`14.717.245 B`) + `.sha256.txt`
  - macOS arm64: `YouRust-macOS-arm64.dmg` (`13.332.330 B`), `yourust-macos-arm64.tar.gz` (`12.382.626 B`) + `.sha256.txt`
  - Tổng hợp: `SHA256SUMS.txt` (`538 B`)

### EGUI-73 · Sửa lỗi giật khung hình & delay khi chuyển từ Bài hát sang Video — Xong
- **Nguyên nhân gốc (đối chiếu log `v2.3.1` vs `git diff` `2fa4f4a`):**
  1. Từ `v3.0.0` (`2fa4f4a`), `VideoH264Decoder::new()` chạy `OpenH264Decoder` trước cả trên Windows thay vì `MfH264Decoder`, khiến luồng YouTube H.264 High Profile có B-frames (`720p`/`1080p`) bị giật khung hoặc lỗi giữa chừng GOP.
  2. Giới hạn cắt `MAX_PENDING_PTS = 16` trên min-heap `pending` ném mất PTS cũ nhất khi bộ giải mã đệm/bỏ khung, khiến khung ảnh sau bị gán PTS tương lai → `take_due()` giữ hình gây delay kéo dài; đồng thời gọi `MFT_MESSAGE_COMMAND_DRAIN` trên MFT ở mỗi IDR (~5s).
  3. Khi chuyển Song ↔ Video (`Start::Swap` bỏ `AudioCmd::Stop`), `CrossPlatformAudioEngine::play()` không xóa `PcmQueue` ngay khiến PCM bài cũ tiếp tục đẩy `position_ms` vượt lên trước rồi giật lùi khi `open_track()` gọi `reset_stream`; kết hợp `SEEK_BACK` bị siết xuống `0.25s` gây flush decoder video ngay lúc vừa bật. Ngoài ra `DirectHttp` bỏ qua lỗi `decoder.seek(at)` làm lệch `track_ms`.
- **Đã sửa (0 crate mới):**
  - `crates/yourust/src/video/mod.rs`: khôi phục ưu tiên `MfH264Decoder` trước trên Windows (fallback `OpenH264` nếu MFT init lỗi), giữ trọn `pending` PTS không cắt ngưỡng 16 cho MFT, chỉ dùng `has_idr_slice` `drain_all` cho `OpenH264`, khôi phục `SEEK_BACK = 0.5`, ghi log `video fmp4-h264 decoder=...`, và thêm test `video_decoder_prefers_media_foundation_on_windows`.
  - `crates/yourust/src/audio/engine.rs`: gọi `output.reset_stream(generation, at, false)` ngay trong `CrossPlatformAudioEngine::play()` để chặn xung đột đồng hồ bài cũ; thêm `ActiveTrack::start_ms` cập nhật đúng `status.set_position(track.start_ms)` khi `decoder.seek(at)` thất bại ở `DirectHttp`/local.
- **Kiểm tra:** `rustfmt --edition 2024 --check` (`EXIT=0`); `cargo test -p yourust --offline -- video:: audio::`: **`73 passed; 0 failed; 0 ignored` (`0.81s`)**; `cargo clippy --workspace --exclude yourust --all-targets --offline -- -D warnings` sạch; `cargo build -p yourust --offline` thành công (0 cảnh báo mới trên `video/mod.rs` và `audio/engine.rs`).

### EGUI-74 · Phát hành **YouRust v3.0.5** (sửa giật khung hình & delay khi chuyển từ Bài hát sang Video) — Xong
- **Commit & tag:** `f575fae` (`EGUI-73`) + `b3ca124` (bump 5 tệp phát hành: `Cargo.toml`, `Cargo.lock` 6 dòng workspace, `CHANGELOG.md`, `README.md`, `installer/yourust.iss`, không dính `PROMPTS.md`), tag `v3.0.5`, đã push lên `origin`.
- **Kiểm tra cục bộ (`--offline --locked`):**
  - `rustfmt --edition 2024 --check` trên `video/mod.rs` và `audio/engine.rs`: `EXIT=0`.
  - `cargo clippy --workspace --exclude yourust --all-targets --offline --locked -- -D warnings`: sạch, 0 cảnh báo.
  - Crate backend: `yourust-lyrics` **`43/43`**, `yourust-platform` **`25/25`**, `yourust-setup` **`6/6`**, `yourust-source` **`78 passed; 0 failed; 1 ignored`**, `yourust-translit` **`10/10`** khi tách `YOURUST_IPADIC_DIR` (chạy không tách trên máy này lỗi `respects_cantonese_disable_japanese_romaji_and_any_ascii_fallback` do `%LOCALAPPDATA%\yourust\cache\lindera-ipadic` có sẵn tách `ひらがな` → `"hira ga na"`).
  - `yourust` bộ test mục tiêu CI: **`202 passed; 0 failed; 1 ignored` (`4.38s`)**.
  - `yourust` chạy đơn luồng (`downloads::tests::index_lifecycle_register_query_relist_cleanup_and_delete` + `ui::collections ui::dialogs ui::transfer transfer::sync cli_tests`): **`25 passed; 0 failed` (`0.04s`)**.
  - `yourust` full không lọc: `742 passed; 3 failed; 10 ignored` (1 race song song `downloads::tests` trên `YTM_DATA_DIR`, và 2 meta-test UI có sẵn ngoài CI: `ui::palette::tests::sections_are_in_settings`, `ui::settings_file::tests::every_preference_is_one_the_app_saves`).
  - `.\target\debug\yourust.exe --version` → `yourust 3.0.5`.
- **Release run `53142215869`:** xanh 4/4 job (Linux `6m17s`, macOS `7m41s`, Windows `8m45s`, Publish `23s`).
- **CI run `53142211308` (`main`):** xanh 3/3 OS (Linux `4m34s`, macOS `6m17s`, Windows `9m16s`).
- **Release:** `https://github.com/vietanh151103/yourust/releases/tag/v3.0.5` (13 assets, đã cập nhật release notes song ngữ Việt–Anh từ `dist/RELEASE-NOTES-v3.0.5.md`):
  - Windows x64: `YouRust-Setup-x64.exe` (`11.181.732 B`, SHA-256 `8f7aaa459fc5ba5b1d9aa428acc55edb342dced7ae310e4e39fe53b98c5af543`), `yourust-win-x64.zip` (`12.363.639 B`, SHA-256 `274d46b480ac7d557b753bbf655956be016a5a1db2499ac769bb068fd3209019`) + 2 `.sha256.txt`
  - Linux x64: `yourust_3.0.5_amd64.deb` (`11.609.942 B`, SHA-256 `9509d6778830d75096480464826e752c6a98a0a6bd50a895c447c2fc844ba61c`), `yourust-linux-x64.tar.gz` (`14.718.419 B`, SHA-256 `92be5315945e611ff1f62b082070a9d956d49d23fbdf67512368379a50248e44`) + 2 `.sha256.txt`
  - macOS arm64: `YouRust-macOS-arm64.dmg` (`13.334.881 B`, SHA-256 `6d35061f366a4c205c35b89c985494d1361d21df3e8eb327444f1e9ec36e7672`), `yourust-macos-arm64.tar.gz` (`12.384.985 B`, SHA-256 `bc2008b38a1e98bbd711b8097277d00e60bfe9830048561123fa52bab075a593`) + 2 `.sha256.txt`
  - Tổng hợp: `SHA256SUMS.txt` (`538 B`)
