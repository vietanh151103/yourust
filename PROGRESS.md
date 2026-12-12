# Tiến độ: YouRust

Agent cập nhật file này sau mỗi nhiệm vụ. Không xóa lịch sử, chỉ thêm.

## Trạng thái nhiệm vụ
| ID | Nhiệm vụ | Trạng thái | Ghi chú |
|---|---|---|---|
| T0 | Thử nghiệm khả thi (đăng nhập + phát) | Chưa làm | |
| T1 | Khung dự án | Chưa làm | |
| T2 | Module phát nhạc | Chưa làm | |
| T3 | Dữ liệu YouTube Music | Chưa làm | |
| T4 | Khung giao diện | Chưa làm | |
| T5 | Hoàn thiện đăng nhập | Chưa làm | |
| T6 | Thư viện và phát liên tục | Chưa làm | |
| T7 | Trang "Đang phát" và nền động | Chưa làm | |
| T7c | Khung cửa sổ phẳng và thanh player | Chưa làm | |
| T7d | Trang Đang phát và hàng chờ | Chưa làm | |
| T7e | Trang Nghe ngay (dữ liệu từ YouTube Music) | Chưa làm | |
| T7f | Cài đặt và theme | Chưa làm | |
| T7g | Tài khoản trên giao diện | Chưa làm | |
| T8 | Lõi lyric | Chưa làm | |
| T9 | Thêm nguồn lyric và từng từ | Chưa làm | |
| T10 | Phiên âm | Chưa làm | |
| T11 | Hiệu ứng lyric | Chưa làm | |
| T12 | Tích hợp hệ thống | Chưa làm | |
| T13 | Tối ưu và đóng gói | Chưa làm | |
| EGUI-1 | Khung egui và phát nhạc cục bộ | Xong | Bản chạy riêng `yourust-egui`, đã kiểm tra LRC, tua và đổi thứ tự hàng chờ với WAV cục bộ |
| U19 | Thiết kế lại UI/UX và hiệu ứng kiểu ytm-rs (iced sạch) | Xong | 7 theme (`Flat` mặc định WCAG AA), Đang phát toàn vùng trên + đĩa than xoay `SpinningRecord` + visualizer 28 thanh + chế độ chỉ ảnh bìa + `Ctrl+K` Command Palette + `Ctrl+M` Mini + thẻ kệ phẳng; 173/173 test xanh, idle CPU `0.016%`, đóng gói `dist\yourust-win-x64.zip` (`9,28 MiB` exe) |
| U20 | Ưu tiên UI đẹp mặc định, Trang chủ ytm-rs, avatar tròn & Cài đặt 5 tab | Xong | Mặc định `Glass` + `Apple Music`, mở mặc định **Trang chủ** (icon ngôi nhà + dải chip tâm trạng), bỏ nút chữ "Đăng nhập" thay bằng avatar tròn góc phải mở tab `Tài khoản`, Cài đặt chia 5 tab riêng; 174/174 test xanh, `0%` CPU idle, đóng gói `dist\yourust-win-x64.zip` (`9,29 MiB` exe) |
| EGUI-2 | Tái dựng 1:1 UI/UX ytm-rs trên `yourust-egui` + nối backend & giao diện chờ | Xong | `yourust-egui` nối trọn `yourust-source` / `yourust-player` / `yourust-lyrics` / `yourust-platform`, 8 theme (`ytm-rs`, `Apple Music`, `Material 3`, `Spicy`, `Spinning Record`, `reCover`, `Fluent Glass`, `Minimal Flat`), `Trang chủ` + 10 chip tâm trạng, `Nghe chung` & `Tải xuống` chờ, avatar tròn góc phải -> `Cài đặt` 8 tab (gồm EQ 10 dải & tài khoản WebView2), Mini `340×126`, `Ctrl+K`; 176/176 test xanh, `6,66 MiB` exe, `68,08 MB` Private RAM |
| EGUI-3 | Chép nguyên bản UI/UX `grapedjuice/ytm-rs` vào `yourust-egui` (dùng cá nhân) | Xong | Chép 48 file `src/ui/`, 30 theme, font, icon, shader, 22 locales từ `ytm-rs` v0.4.2 (`GPL-3.0-only`, giữ `crates/yourust-egui/LICENSE`) lên `eframe/egui 0.37.0`; nối Trang chủ/Khám phá/Tìm kiếm/Album/Nghệ sĩ/Playlist/Thư viện/Lịch sử/Radio/Video đối ứng/Thích/Lyrics/Ảnh bìa/Đăng nhập WebView2 & Cookie/Phát nhạc `libmpv2`; giữ UI nguyên bản + stub cho tính năng chưa có; `600 passed; 0 failed; 10 ignored` (`yourust-egui`), `108 passed` backend, `65 passed` `yourust-app` (`--test-threads=1`); `20,12 MiB` exe, `221,31 MB` Private RAM, `0,3689%` CPU idle |
| EGUI-4 | Nối backend thật cho Home continuation, Moods, Search suggestions/continuation, Related, Account info & Uploads | Xong | Mở rộng `yourust-source` (`MusicSource`, `YtmClient`, `model.rs`) + nối `yourust-egui/src/backend.rs` cho Home chips & continuation, `Explore.moods` & `Mood` playlists, `SearchIn`/`SearchMore`/`Suggest`/`ForgetSearch`, `Related` (`MPTR`), `Account` (`account_menu`), `Uploads`; +4 unit test `MockTransport` (`31/31` test `yourust-source`, `600` passed/`10` ignored `yourust-egui`, `65/65` `yourust-app` `--test-threads=1`), `clippy` sạch ngoài `yourust-egui`; `20,21 MiB` exe, `224,97 MB` Private RAM, `0,7161%` CPU idle |
| EGUI-5 | Sửa lỗi bấm nút desktop (`AppWrapper`) + nối backend Thư viện đầy đủ, Nghệ sĩ, Đánh giá, Đăng ký & Playlist CRUD | Xong | Sửa `AppWrapper` chuyển tiếp `logic` + `raw_input_hook` trong `yourust-egui/src/main.rs`; bổ sung 13 method `MusicSource`/`YtmClient` (`get_library_albums`, `get_library_artists`, `get_artist_releases`, `save_playlist_to_library`, `set_subscription`, `get_track_rating`, `set_track_rating`, `create_playlist`, `edit_playlist`, `delete_playlist`, `add_playlist_items`, `remove_playlist_items`, `move_playlist_item`) & nối `backend.rs`; `33/33` test `yourust-source`, `600` passed/`10` ignored `yourust-egui`, `65/65` `yourust-app` (`--test-threads=1`), `clippy` sạch ngoài `yourust-egui`; đã build release & đóng gói `dist\yourust-win-x64.zip` (`20,54 MiB` exe, `227,21 MB` Private RAM, `0,1085%` CPU idle) |
| EGUI-6 | Nối backend Video/MusicVideo, SponsorBlock, Equalizer 10 dải/DSP `libmpv2` & Ngôn ngữ/Quốc gia `hl`/`gl` | Xong | Thêm `locale` (`hl`/`gl`) vào `YtmClient`; triển khai `sponsorblock.rs` (`https://sponsor.ajay.app/api/skipSegments`, HTTP 404 rỗng, gộp đoạn, cache 256 mục); thêm `af`/`speed` trong `yourust-player` + `build_mpv_af`/`SyncDsp` trong `audio.rs`; thêm `yourust-player::video_decoder` (`mpv_render_context_*` phần mềm RGBA) + `video::{Player, glow_colors, content_uv}` + `Req::VideoStream`; sửa `AppWrapper::logic` `--exit-after`; `34/34` `yourust-source`, `27/27` `yourust-player`, `606` passed/`10` ignored `yourust-egui`, `65/65` `yourust-app`, `clippy` sạch ngoài `yourust-egui`; release `20,60 MiB` exe, `220,21 MB` Private RAM, `0,0217%` CPU idle |
| EGUI-7 | Sửa khớp Music Video, mượt đoạn đầu video & làm mới ngay khi đổi quốc gia/ngôn ngữ | Xong | Gộp kệ `Videos` trong fallback MV + kiểm tra chặt nghệ sĩ (`-80`, ngưỡng `55`) + cache `v2:`; dùng `start=+{pos}`, `BLOCK_FOR_TARGET_TIME=0`, đồng bộ tốc độ mượt `±8%` & dùng chung `InnerTubeStreamClient`; gửi `Accept-Language` và làm mới `Home`/`Explore`/`Related` ngay trong `set_locale`; `35/35` `yourust-source`, `28/28` `yourust-player`, `606` passed/`10` ignored `yourust-egui`, `65/65` `yourust-app`, `clippy` sạch ngoài `yourust-egui`; release `20,61 MiB` exe, `219,30 MB` Private RAM, `0,0217%` CPU idle |
| EGUI-8 | Tăng tốc nạp bài, mượt khung hình video & đầy đủ kệ Trang chủ trên `yourust-egui` | Xong | Nối `ChainedResolveBackend` (`InnerTubeStreamClient` + `yt-dlp.exe` cạnh exe) qua `spawn_with_backend` trong `audio.rs` (`position_smooth` 600ms); đặt `POSITION_UPDATE_INTERVAL=100ms`, `hwdec=no` + `vd-lavc-threads=4`, tái sử dụng `render_buf`, `glow_colors` 4×4; thêm `musicImmersiveCarouselShelfRenderer` + `continuationItemRenderer` + `&ctoken=` + cache `v4:` + auto-continuation `<4` kệ cho Trang chủ; `36/36` `yourust-source`, `28/28` `yourust-player`, `606` passed/`10` ignored `yourust-egui`, `65/65` `yourust-app`, `clippy` sạch ngoài `yourust-egui`; release `20,62 MiB` exe, `219,57 MB` Private RAM, `0,1519%` CPU idle |
| EGUI-9 | Sửa lỗi `mpv event error: raw -13` & tối ưu độ trễ nạp luồng phát | Xong | Xóa `user-agent` cũ về `""` giữa các lượt phát, thêm `fallback_load_via_ytdl` sau `retry_direct_load_with_hls`, đặt `audio-buffer=0.2` & `Buffering` `15ms` trong `engine.rs`; giảm `DEFAULT_STREAM_MIN_INTERVAL` xuống `100ms` trong `stream.rs`; +1 test khôi phục `raw -13` (`29/29` `yourust-player`), `36/36` `yourust-source`, `606` passed/`10` ignored `yourust-egui`, `65/65` `yourust-app`, `clippy` sạch ngoài `yourust-egui`; release `20,62 MiB` exe, `219,50 MB` Private RAM, `0,1736%` CPU idle |
| EGUI-10 | Sửa lỗi `mpv event error: raw -17` & lấy Kết quả hàng đầu khi tìm kiếm | Xong | Bỏ giới hạn `demuxer-lavf-probesize=65536`/`analyzeduration=0.5` và đổi `ytdl-format` fallback audio sang `webm/m4a` trong `engine.rs`; thêm `push_card_shelf_top_result` cho `musicCardShelfRenderer` và nâng cache tìm kiếm lên `v4:` trong `ytm.rs`; +1 test `musicCardShelfRenderer` (`37/37` `yourust-source`), `29/29` `yourust-player`, `606` passed/`10` ignored `yourust-egui`, `65/65` `yourust-app`, `clippy` sạch ngoài `yourust-egui`; release `20,62 MiB` exe, `219,68 MB` Private RAM, `0,1953%` CPU idle |
| EGUI-11 | Sửa triệt để `Raw(-17)` / `Raw(-13)` với luồng `epbp=1` (`w4nihuYVTW0` — "What is Love?" TWICE) | Xong | Tìm ra nguyên nhân gốc `epbp=1` (HLS `VISIONOS` 404, HTTPS `251` 403 trong 6s đầu rồi mở `200`); bỏ qua HLS `epbp=1` trong `stream.rs`, ưu tiên HTTPS `webm/m4a` + gắn `ready_at` (`6200ms`) trong `resolver.rs`, đợi kích hoạt bất đồng bộ (`PendingDelayedLoad`) + tự nhận `yt-dlp.exe` cạnh exe trong `engine.rs`; +4 test offline (`38/38` `yourust-source`, `33/33` `yourust-player`, `606` passed/`10` ignored `yourust-egui`, `65/65` `yourust-app`, `clippy` sạch ngoài `yourust-egui`); kiểm chứng phát thật `w4nihuYVTW0` & `M83nVWOlQ0k` qua mạng đều `StateChanged: Playing`, `EXIT_CODE=0`; release `20,63 MiB` exe, `219,97 MB` Private RAM, `0,0651%` CPU idle |
| EGUI-12 | Sửa không hiện Music Video & tự chuyển Music Video cùng thời gian như YouTube Music | Xong | Bổ sung `PlayTrackAt` (`engine.rs`) + `seek_guard` (`audio.rs`) + dùng `song` trong `Req::Play` (`backend.rs`) để đổi Bài hát <-> MV đúng thời gian; sửa `VideoFrameDecoder` (`load-scripts=yes`, chuẩn hóa `/`, đợi `epbp=1` `ready_at`, fallback `ytdl_hook`) + `resolve_video_only_via_yt_dlp` & `video_stream_cache`; bật mặc định `show_video` (`show_video_v2`) + `auto_show_music_video` ở `ui/playback.rs`/`responses.rs`/`actions.rs`; +3 test offline (`36/36` `yourust-player`), `38/38` `yourust-source`, `606` passed/`10` ignored `yourust-egui`, `65/65` `yourust-app`, `clippy` sạch ngoài `yourust-egui`; release `20,64 MiB` exe, `219,61 MB` Private RAM, `0,1085%` CPU idle |
| EGUI-13 | Tăng tốc phát lạnh trực tiếp `VISIONOS`/`IOS_PRODUCER` (<0,5s), thêm MV tìm kiếm & chỉ hiện nút Video trên MV | Xong | Đổi `VISIONOS` sang `prefer_hls_manifest=false` + thêm `IOS_PRODUCER` ở `stream.rs`, bỏ chờ 6,2s cho `c=VISIONOS`/`c=IOS_PRODUCER` ở `resolver.rs` (phát lạnh `w4nihuYVTW0` giảm từ `9977 ms` xuống `359 ms`); thêm tìm kiếm `VIDEO_SEARCH_PARAMS` ở `ytm.rs` (`v5:`) + đánh dấu `video`/`music_video` ở `backend.rs`; gỡ tự động lấy MV & chỉ hiện nút Video khi mở MV (`ui/mod.rs`, `playback.rs`, `responses.rs`, `actions.rs`, `nowplaying.rs`); `40/40` `yourust-source`, `36/36` `yourust-player`, `606` passed/`10` ignored `yourust-egui`, `65/65` `yourust-app`, `clippy` sạch ngoài `yourust-egui`; release `20,65 MiB` exe, `219,00 MB` Private RAM, `0,1085%` CPU idle |

Trạng thái: Chưa làm / Đang làm / Xong / Xong một phần / BLOCKED

## BLOCKED
(Mỗi mục: nhiệm vụ, lỗi chính xác, 3 cách đã thử, giả thuyết nguyên nhân, đề xuất)

## Quyết định
- Tên app: YouRust (do chủ dự án chọn). Crate/binary: `yourust`.
- Đăng nhập: dùng cửa sổ WebView2 riêng của app (chủ dự án đã chọn). KHÔNG làm đăng nhập qua trình duyệt mặc định + tiện ích mở rộng; KHÔNG đọc cookie từ kho trình duyệt (Chrome/Edge mã hóa gắn với trình duyệt nên không đọc được từ ngoài). Dự phòng: dán cookie thủ công.
(Mỗi mục thêm: ngày, quyết định, lý do)

- Giao diện: chốt kiểu A, khung phẳng trên nền mờ; preset Đầy đủ là mặc định, ưu tiên đẹp, RAM trần tạm 300-400 MB, tối ưu sau (xem SPEC.md và final-design.md). Trang chủ lấy dữ liệu từ trang chủ YouTube Music; không đếm lượt nghe cục bộ.
- 2026-12-10 — Tối ưu RAM của preset Đầy đủ ở T13, sau giai đoạn áp dụng trần tạm 300–400 MB.
- 2026-12-11 — Chuyển giao diện sang egui theo từng chặng. Chặng đầu dựng khung, bộ điều khiển phát, Đang phát và hàng chờ cục bộ trong `yourust-egui`, tham khảo bố cục công khai của [ytm-rs](https://github.com/grapedjuice/ytm-rs). Dùng `eframe` 0.31.1 với Glow/OpenGL và các phiên bản phụ thuộc đã kiểm tra trên Rust Windows GNU. Bản thử nằm tại `target/release/yourust-egui.exe`, chạy cùng `libmpv-2.dll` cạnh tệp. Chặng tiếp theo mang dữ liệu YouTube Music lên egui trước khi thay đổi bộ phát.
- 2026-12-11 (U19) — Triển khai giao diện và hiệu ứng lấy cảm hứng từ `grapedjuice/ytm-rs` bằng mã viết mới 100% trên nền `iced 0.13.1` + `libmpv2` hiện tại (không sao chép mã GPL-3.0, không thêm crate ngoài). Giữ `AppTheme::Flat` + `SurfaceStyle::Flat` (theo `design-tokens.json`, 0 đổ bóng, tắt shader nền mặc định) làm mặc định siêu nhẹ; 6 theme còn lại và Visualizer chỉ bật/chạy hiệu ứng liên tục khi đang phát và cửa sổ hiển thị, bảo đảm WCAG AA >= 4.5:1 cho cả 7 theme sáng/tối.
- 2026-12-11 (U20) — Theo yêu cầu mới của chủ dự án (không ưu tiên nhẹ mặc định cho UI/UX nữa): chuyển mặc định sang `SurfaceStyle::Glass` + `AppTheme::AppleMusic`; đặt **Trang chủ** (`NavSection::ListenNow`, icon ngôi nhà + 10 chip tâm trạng) làm màn hình khởi đầu; thay nút chữ "Đăng nhập" ở thanh tiêu đề bằng nút avatar tròn mặc định dẫn tới tab **Tài khoản**; tái cấu trúc **Cài đặt** thành giao diện 2 cột gồm 5 tab độc lập (`Tài khoản`, `Giao diện & Theme`, `Phát nhạc`, `Lời bài hát`, `Hệ thống & Thông tin`). Vẫn giữ không vòng lặp bận khi đứng yên để idle CPU ở `0%`.
- 2026-12-11 (EGUI-2) — Thực hiện tái dựng sạch 1:1 UI/UX của `grapedjuice/ytm-rs` trên crate `yourust-egui` (`eframe` 0.31.1 / `egui`, 0 dòng code GPL-3.0 sao chép) và nối vào toàn bộ backend hiện có của YouRust (`YtmClient`, `InnerTubeResolveBackend -> YtDlpBackend`, `LyricsService`, `SessionStore` + `run_webview2_login`). Các tính năng backend chưa có (`Nghe chung`, `Tải xuống`, `Equalizer 10 dải`, `Loudness/Gapless/Crossfade`, `SponsorBlock`, `Last.fm/ListenBrainz`) được dựng đầy đủ giao diện tương tác ở trạng thái chờ để bổ sung logic sau. Cập nhật `scripts/package-release.ps1` xuất đồng thời cả `yourust-egui.exe` và `yourust.exe` trong `dist\yourust-win-x64`.
- 2026-12-11 (EGUI-3) — Theo yêu cầu mới của chủ dự án (dùng cá nhân), sao chép nguyên bản toàn bộ lớp UI/UX (48 file `src/ui/`, 30 preset theme, font, icon, shader, 22 gói `locales/`, `assets/`, `site/badge/`) từ `grapedjuice/ytm-rs` v0.4.2 (`GPL-3.0-only`, giữ `crates/yourust-egui/LICENSE`) sang `crates/yourust-egui` với `eframe`/`egui 0.37.0` và `wgpu 30.0.1` từ crates.io. Thư viện UI chạy `edition = "2024"`, đặt `[lints]` riêng cho `yourust-egui` để giữ nguyên bản mã giao diện, bỏ qua 2 test gắn chặt với bản `epaint` fork hoặc chuỗi backend chưa nối (`the_font_atlas_is_at_most_4096_wide`, `every_id_used_is_in_english_and_every_english_id_is_used`), thay `reqwest`/`memmap2`/`souvlaki` Linux bằng adapter `WinHttpTransport`/`std::fs::read`/SMTC tương thích Windows và tách các module backend chưa triển khai thành stub sạch. Trên toolchain `x86_64-pc-windows-gnu`, `raw-dylib` của `eframe 0.37` / `wgpu 30` / `windows 0.62` cần link qua `llvm-dlltool` (`llvm-tools`) + `ld.lld` (qua wrapper cục bộ trong `target\tools`).
- 2026-12-11 (EGUI-4) — Bổ sung các endpoint InnerTube thật trong `yourust-source` (`get_home_page`, `get_home_continuation`, `get_mood_categories`, `get_mood_playlists`, `search_scoped`, `get_search_continuation`, `get_search_suggestions`, `forget_search_suggestion`, `get_related`, `get_account_info`, `get_uploaded_songs`) và nối trực tiếp qua `crates/yourust-egui/src/backend.rs` mà không thêm crate mới. Các trường mới trên `SearchResults`/`HomeSection`/`HomeFeed` dùng `#[serde(default)]` để giữ tương thích cache cũ trên đĩa; thêm `auth_epoch: AtomicU64` trong `YtmClient` để phân tách cache cá nhân (`search_scoped`, `account`, `uploads`) khi đổi cookie/đăng xuất mà không ghi khóa bí mật xuống tên file; giữ xử lý lỗi `Req::Related` trả về `shelves: None` thay vì nuốt im ở `quiet()` để UI hiện đúng trạng thái thử lại.
- 2026-12-11 (EGUI-5) — Tìm ra nguyên nhân không bấm được các nút trên bản desktop: `eframe 0.37` tách chu kỳ xử lý sang `eframe::App::logic` (nơi `App` chạy `pump()` và thực thi `actions`), nhưng `AppWrapper` trong `crates/yourust-egui/src/main.rs` trước đó chưa chuyển tiếp `logic`, `raw_input_hook`, `persist_egui_memory`, `auto_save_interval`. Đã chuyển tiếp đầy đủ trên `AppWrapper` và trả trực tiếp `inner` khi không truyền `--exit-after`. Khi mở rộng `ArtistDetail` cho dữ liệu Releases/Similar/Subscription, gom các trường mới vào `Box<ArtistDetailExtras>` để giữ kích thước `DetailView` trong `yourust-app` dưới ngưỡng `clippy::large_enum_variant` mà không phải sửa `yourust-app`. Không thêm crate mới; sau đó đã build lại release, đóng gói `dist\yourust-win-x64.zip` và đo idle RAM/CPU theo yêu cầu tiếp theo của chủ dự án.
- 2026-12-12 (EGUI-6) — Không thêm crate mới: SponsorBlock gọi `https://sponsor.ajay.app/api/skipSegments` qua `WinHttpTransport` (chỉ kiểm tra bằng mock offline trong bộ test; khi chạy app thật và bật SponsorBlock cần lưu ý dịch vụ ngoài này), bộ giải mã khung hình video `VideoFrameDecoder` dùng FFI `mpv_render_context_*` phần mềm (`MPV_RENDER_API_TYPE_SW`, `rgb0` ép alpha 255, giới hạn tối đa `1280×720`) qua thư viện `mpv` đã liên kết sẵn từ `libmpv2-sys` đồng bộ đồng hồ với `AudioStatus`, và chuyển lịch hẹn giờ `--exit-after` sang `AppWrapper::logic` (`ctx.request_repaint_after`) để tiến trình thoát đúng hạn ngay cả khi UI idle hoàn toàn.
- 2026-12-12 (EGUI-7) — Xử lý 3 lỗi thực tế từ EGUI-6 (không thêm crate mới): đổi tiền tố cache `counterparts` sang `v2:` để loại các MV từng ghép nhầm trước đó và ưu tiên kệ `Videos` kết hợp phạt `-80` khi sai nghệ sĩ; thay vòng lặp seek `600ms` ở đầu video bằng tùy chọn `start` + `MPV_RENDER_PARAM_BLOCK_FOR_TARGET_TIME = 0` và hiệu chỉnh tốc độ mượt `±8%` (`compute_sync_action`); đồng bộ xóa cache UI `home`/`explore`/`related` cùng gửi header `Accept-Language` ngay khi gọi `set_locale`.
- 2026-12-12 (EGUI-8) — Khắc phục đồng thời 3 nút thắt từ trải nghiệm thực tế (không thêm crate mới): `yourust-egui/src/audio.rs` trước đó chưa dùng `ChainedResolveBackend` (`InnerTubeStreamClient` -> `YtDlpBackend`) và chưa chỉ định `yt_dlp_path` tới `yt-dlp.exe` cạnh file chạy nên tải nhạc chậm/lệ thuộc hoàn toàn vào hook mặc định của mpv; tắt `hwdec` trong `VideoFrameDecoder` (`hwdec=no`, `vd-lavc-threads=4`, tái sử dụng buffer, đồng hồ vị trí `100ms`, lấy mẫu glow 4×4) để loại hiện tượng nghẽn copy VRAM->RAM khi render phần mềm RGBA; nâng cache `browse` lên `v4:` kết hợp `musicImmersiveCarouselShelfRenderer`, `continuationItemRenderer` và `&ctoken=` cho `Home` / `HomeMore`.
- 2026-12-12 (EGUI-9) — Tìm ra nguyên nhân gốc của `mpv event error: raw -13` (`MPV_ERROR_LOADING_FAILED`): `load_resolved_stream` trước đó chỉ gọi `set_property("user-agent", ...)` khi `resolved.user_agent` là `Some(...)`, khiến user-agent Safari/`VISIONOS` của bài trước rò sang URL `yt-dlp`/InnerTube khác gây HTTP 403, đồng thời thiếu bước fallback cuối `fallback_load_via_ytdl` khi cả URL trực tiếp và lượt thử lại `prefer_hls` cùng thất bại trước khi phát. Đã xóa sạch `user-agent` khi chuyển luồng, bổ sung tầng dự phòng `ytdl_hook` cuối cùng và hạ `DEFAULT_STREAM_MIN_INTERVAL` từ `300ms` xuống `100ms`. Không thêm crate mới.
- 2026-12-12 (EGUI-10) — Bỏ hai tùy chọn `demuxer-lavf-probesize=65536` và `demuxer-lavf-analyzeduration=0.5` trong `PlayerWorker::new` vì khiến FFmpeg dừng dò sớm và báo `MPV_ERROR_UNKNOWN_FORMAT` (`raw -17`) với một số luồng M4A/HLS (như "What is Love"), đồng thời tách trực tiếp thực thể Kết quả hàng đầu (`musicCardShelfRenderer`) trong `walk_search_tree` kèm tăng tiền tố cache `search` lên `v4:` để tìm nghệ sĩ như "twice" đưa đúng nhóm chính lên đầu. Không thêm crate mới.
- 2026-12-12 (EGUI-11) — Chẩn đoán trực tiếp luồng phát `w4nihuYVTW0` ("What is Love?" — TWICE) xác nhận YouTube gắn cờ trì hoãn kích hoạt sớm `epbp=1`: HLS `VISIONOS` (`/epbp/1/`) trả HTTP 404 liên tục, còn luồng HTTPS `251` (`&epbp=1`) trả HTTP 403 ở `t=0s` và mở `HTTP 200` sau ~6 giây. Bỏ qua HLS `epbp=1` ở `stream.rs` để rơi thẳng xuống `YtDlpBackend`, gắn `ready_at` (`6200 ms`) ở `resolver.rs` (các bài bình thường hoặc đã prefetch trước >= 6,2s có `ready_at = None` / đã quá hạn nên phát ngay 0 ms chờ), và đợi kích hoạt bất đồng bộ `PendingDelayedLoad` trong `engine.rs` (có thể hủy tức thì qua `Stop`/`PlayTrack`/`Shutdown`). Không thêm crate mới.
- 2026-12-12 (EGUI-12) — Tìm ra 4 nguyên nhân khiến Music Video không hiện và không đồng bộ thời gian trên `yourust-egui`: `VideoFrameDecoder` thiếu `load-scripts=yes` (mọi fallback `watch?v=...` đều hỏng), thiếu `ready_at` cho luồng `epbp=1` và thiếu `fallback_watch_url`; `Req::Play` bỏ qua `song` (`playing_as`) khiến audio không chuyển sang MV; `AudioCmd::PlayTrack` phát từ `0:00` rồi mới seek; và `show_video` mặc định là `false` khiến app luôn chặn công tắc/tra cứu MV. Đã sửa đủ 4 điểm, bật mặc định `show_video` qua khóa `show_video_v2` (vẫn giữ khóa `show_video` cho `settings_file.rs`) và tự động chuyển sang Music Video cùng vị trí qua `auto_show_music_video` khi bài hát có MV (không ghi đè lựa chọn tay `video_choice` của người dùng). Không thêm crate mới.
- 2026-12-12 (EGUI-13) — Theo yêu cầu mới và học hỏi cách làm của `grapedjuice/ytm-rs` (`src/innertube.rs`): chuyển `VISIONOS` sang `prefer_hls_manifest: false` (ưu tiên `adaptiveFormats` trực tiếp như Opus `itag 251`, tránh URL HLS `/epbp/1/` 404 và tránh rơi xuống `yt-dlp` `TVHTML5` phải chờ ~6s), thêm `IOS_PRODUCER`, và miễn chờ 6,2s cho URL có `c=VISIONOS` / `c=IOS_PRODUCER` (đã xác minh trả `HTTP 206` ngay tại `t=0s` kể cả khi mang `epbp=1`). Đồng thời bổ sung `VIDEO_SEARCH_PARAMS` trong `YtmClient::search` (`v5:`) để tìm kiếm luôn có kệ Music Videos, bỏ hoàn toàn bước tự động tra/chuyển MV cho bài hát thường và chỉ hiển thị nút `Bài hát | Video` khi mở trực tiếp MV. Không thêm crate mới.

## Dịch vụ và quyền đã được cấp
- 2026-12-11 (EGUI-3) — Chủ dự án đã đồng ý: clone tạm `grapedjuice/ytm-rs` từ GitHub để chép mã UI/UX (đã xóa bản clone sau khi xong), tải các crate mới từ crates.io cho `yourust-egui`, thay thế nội dung `crates/yourust-egui`, và chạy `rustup component add llvm-tools` để hỗ trợ link `raw-dylib` trên `windows-gnu`.
- 2026-12-12 (EGUI-11) — Chủ dự án đã đồng ý (`"đồng ý, what is love của twice"`): cho phép kiểm tra chẩn đoán và xác minh phát thử trực tiếp qua mạng tới YouTube / YouTube Music cho `"what is love"` / `w4nihuYVTW0` (không dùng cookie cá nhân).

## Số đo
(Bảng RAM, CPU, bitrate, kích thước theo từng mốc)

### EGUI-1 · Windows x64, release, 30 giây mỗi lượt

| Bản và trạng thái | Working Set (MiB) | Private Bytes (MiB) | CPU toàn máy |
|---|---:|---:|---:|
| iced T7c · đứng yên, số tham chiếu đã lưu | 192,3 | 151,8 | 0,013% |
| egui · đứng yên | 110,7 | 63,8 | 0,009% |
| iced T7c · phát WAV, số tham chiếu đã lưu | 187,3 | 156,6 | 0,226% |
| egui · phát cùng WAV | 121,9 | 73,4 | 0,226% |

### U19 · iced release (`dist\yourust-win-x64\yourust.exe --no-system-integration --gui-exit-after 14`)
- Kích thước binary `yourust.exe`: `9.729.024 bytes` (`9,28 MiB`); gói nén `dist\yourust-win-x64.zip`: `75.649.267 bytes` (`72,14 MiB`).
- Idle GUI (12 nhân, cửa sổ mặc định `Flat`): `WorkingSet64 = 204,8 MB`, `PrivateMemorySize64 = 152,11 MB`, CPU trung bình = `0,016%` (`cpu_delta_s = 0,016s` trong 8 giây).

### U20 · iced release (`dist\yourust-win-x64\yourust.exe --no-system-integration --gui-exit-after 14`)
- Kích thước binary `yourust.exe`: `9.738.240 bytes` (`9,29 MiB`); gói nén `dist\yourust-win-x64.zip`: `75.653.250 bytes` (`72,15 MiB`).
- Idle GUI (12 nhân, cửa sổ mặc định mới `Glass` + `AppleMusic` + `Trang chủ`): `WorkingSet64 = 199,26 MB`, `PrivateMemorySize64 = 152,04 MB`, CPU trung bình = `0%` (`cpu_delta_s = 0s` trong 8 giây).

### EGUI-2 · egui release (`dist\yourust-win-x64\yourust-egui.exe --exit-after 12`)
- Kích thước binary `yourust-egui.exe`: `6.980.096 bytes` (`6,66 MiB`); `yourust.exe`: `9.738.240 bytes` (`9,29 MiB`); gói nén `dist\yourust-win-x64.zip`: `78.901.614 bytes` (`75,25 MiB`).
- Idle GUI (12 nhân, màn hình mặc định `Trang chủ` + theme `ytm-rs`): `WorkingSet64 = 117,78 MB`, `PrivateMemorySize64 = 68,08 MB`, CPU trung bình = `0,635%` (`cpu_delta_s = 0,609s` trong 8 giây).

### EGUI-3 · egui release nguyên bản UI/UX `ytm-rs` (`dist\yourust-win-x64\yourust-egui.exe --exit-after 12`, `YTM_BACKGROUND=1`)
- Kích thước binary `yourust-egui.exe`: `21.099.008 bytes` (`20,12 MiB`); `yourust.exe`: `9.739.264 bytes` (`9,29 MiB`); gói nén `dist\yourust-win-x64.zip`: `85.428.585 bytes` (`81,47 MiB`).
- Idle GUI (12 nhân logic, lấy mẫu tại t=4s và t=10s):
  - `t=4s`: `WorkingSet64 = 290.127.872 bytes` (`276,69 MB`), `PrivateMemorySize64 = 231.927.808 bytes` (`221,18 MB`).
  - `t=10s`: `WorkingSet64 = 290.258.944 bytes` (`276,81 MB`), `PrivateMemorySize64 = 232.058.880 bytes` (`221,31 MB`).
  - `CPU_DELTA_S` trong 6 giây: `0,265625s` -> CPU trung bình toàn máy = `0,3689%`; `EXIT_CODE=0`.

### EGUI-4 · egui release nối backend Home cont / Moods / Search / Related / Account / Uploads (`dist\yourust-win-x64\yourust-egui.exe --exit-after 12`, `YTM_BACKGROUND=1`)
- Kích thước binary `yourust-egui.exe`: `21.188.096 bytes` (`20,21 MiB`); `yourust.exe`: `9.763.328 bytes` (`9,31 MiB`); gói nén `dist\yourust-win-x64.zip`: `85.470.174 bytes` (`81,51 MiB`).
- Idle GUI (12 nhân logic, lấy mẫu tại t=4s và t=10s):
  - `t=4s`: `WorkingSet64 = 289.648.640 bytes` (`276,23 MB`), `PrivateMemorySize64 = 231.493.632 bytes` (`220,77 MB`).
  - `t=10s`: `WorkingSet64 = 294.985.728 bytes` (`281,32 MB`), `PrivateMemorySize64 = 235.896.832 bytes` (`224,97 MB`).
  - `CPU_DELTA_S` trong 6 giây: `0,515625s` -> CPU trung bình toàn máy = `0,7161%`; `EXIT_CODE=0`.

### EGUI-5 · egui release sau sửa `AppWrapper` & nối Thư viện/Nghệ sĩ/Đánh giá/Playlist (`dist\yourust-win-x64\yourust-egui.exe --exit-after 12`, `YTM_BACKGROUND=1`)
- Kích thước binary `yourust-egui.exe`: `21.539.840 bytes` (`20,54 MiB`); `yourust.exe`: `9.786.880 bytes` (`9,33 MiB`); gói nén `dist\yourust-win-x64.zip`: `85.650.534 bytes` (`81,68 MiB`).
- Idle GUI (12 nhân logic, lấy mẫu tại t=4s và t=10s):
  - `t=4s`: `WorkingSet64 = 313.012.224 bytes` (`298,51 MB`), `PrivateMemorySize64 = 229.814.272 bytes` (`219,17 MB`).
  - `t=10s`: `WorkingSet64 = 322.146.304 bytes` (`307,22 MB`), `PrivateMemorySize64 = 238.252.032 bytes` (`227,21 MB`).
  - `CPU_DELTA_S` trong 6 giây: `0,078125s` -> CPU trung bình toàn máy = `0,1085%`; `EXIT_CODE=0`.

### EGUI-6 · egui release nối Video/MusicVideo, SponsorBlock, EQ 10 dải/DSP & Locale `hl`/`gl` (`dist\yourust-win-x64\yourust-egui.exe --exit-after 12`, `YTM_BACKGROUND=1`)
- Kích thước binary `yourust-egui.exe`: `21.598.720 bytes` (`20,60 MiB`); `yourust.exe`: `9.788.928 bytes` (`9,34 MiB`); gói nén `dist\yourust-win-x64.zip`: `85.682.571 bytes` (`81,71 MiB`).
- Idle GUI (12 nhân logic, lấy mẫu tại t=4s và t=10s):
  - `t=4s`: `WorkingSet64 = 302.235.648 bytes` (`288,23 MB`), `PrivateMemorySize64 = 230.903.808 bytes` (`220,21 MB`).
  - `t=10s`: `WorkingSet64 = 302.235.648 bytes` (`288,23 MB`), `PrivateMemorySize64 = 230.903.808 bytes` (`220,21 MB`).
  - `CPU_DELTA_S` trong 6 giây: `0,015625s` -> CPU trung bình toàn máy = `0,0217%`; `EXIT_CODE=0`.

### EGUI-7 · egui release sau sửa khớp Music Video, mượt video & tự làm mới Locale (`dist\yourust-win-x64\yourust-egui.exe --exit-after 12`, `YTM_BACKGROUND=1`)
- Kích thước binary `yourust-egui.exe`: `21.607.936 bytes` (`20,61 MiB`); `yourust.exe`: `9.790.976 bytes` (`9,34 MiB`); gói nén `dist\yourust-win-x64.zip`: `85.687.792 bytes` (`81,72 MiB`).
- Idle GUI (12 nhân logic, lấy mẫu tại t=4s và t=10s):
  - `t=4s`: `WorkingSet64 = 301.473.792 bytes` (`287,51 MB`), `PrivateMemorySize64 = 229.949.440 bytes` (`219,30 MB`).
  - `t=10s`: `WorkingSet64 = 301.477.888 bytes` (`287,51 MB`), `PrivateMemorySize64 = 229.949.440 bytes` (`219,30 MB`).
  - `CPU_DELTA_S` trong 6 giây: `0,015625s` -> CPU trung bình toàn máy = `0,0217%`; `EXIT_CODE=0`.

### EGUI-8 · egui release tăng tốc nạp bài, mượt video & đầy đủ kệ Trang chủ (`dist\yourust-win-x64\yourust-egui.exe --exit-after 12`, `YTM_BACKGROUND=1`)
- Kích thước binary `yourust-egui.exe`: `21.617.152 bytes` (`20,62 MiB`); `yourust.exe`: `9.791.488 bytes` (`9,34 MiB`); gói nén `dist\yourust-win-x64.zip`: `85.695.491 bytes` (`81,73 MiB`).
- Idle GUI (12 nhân logic, lấy mẫu tại t=4s và t=10s):
  - `t=4s`: `WorkingSet64 = 301.752.320 bytes` (`287,77 MB`), `PrivateMemorySize64 = 230.232.064 bytes` (`219,57 MB`).
  - `t=10s`: `WorkingSet64 = 301.752.320 bytes` (`287,77 MB`), `PrivateMemorySize64 = 230.232.064 bytes` (`219,57 MB`).
  - `CPU_DELTA_S` trong 6 giây: `0,109375s` -> CPU trung bình toàn máy = `0,1519%`; `EXIT_CODE=0`.

### EGUI-9 · egui release sửa `mpv event error: raw -13` & tối ưu độ trễ (`dist\yourust-win-x64\yourust-egui.exe --exit-after 12`, `YTM_BACKGROUND=1`)
- Kích thước binary `yourust-egui.exe`: `21.619.200 bytes` (`20,62 MiB`); `yourust.exe`: `9.794.048 bytes` (`9,34 MiB`); gói nén `dist\yourust-win-x64.zip`: `85.697.621 bytes` (`81,73 MiB`).
- Idle GUI (12 nhân logic, lấy mẫu tại t=4s và t=10s):
  - `t=4s`: `WorkingSet64 = 301.142.016 bytes` (`287,19 MB`), `PrivateMemorySize64 = 229.867.520 bytes` (`219,22 MB`).
  - `t=10s`: `WorkingSet64 = 302.051.328 bytes` (`288,06 MB`), `PrivateMemorySize64 = 230.162.432 bytes` (`219,50 MB`).
  - `CPU_DELTA_S` trong 6 giây: `0,125000s` -> CPU trung bình toàn máy = `0,1736%`; `EXIT_CODE=0`.

### EGUI-10 · egui release sửa `mpv event error: raw -17` & Top Result tìm kiếm (`dist\yourust-win-x64\yourust-egui.exe --exit-after 12`, `YTM_BACKGROUND=1`)
- Kích thước binary `yourust-egui.exe`: `21.622.272 bytes` (`20,62 MiB`); `yourust.exe`: `9.797.632 bytes` (`9,34 MiB`); gói nén `dist\yourust-win-x64.zip`: `85.701.005 bytes` (`81,73 MiB`).
- Idle GUI (12 nhân logic, lấy mẫu tại t=4s và t=10s):
  - `t=4s`: `WorkingSet64 = 301.522.944 bytes` (`287,55 MB`), `PrivateMemorySize64 = 230.412.288 bytes` (`219,74 MB`).
  - `t=10s`: `WorkingSet64 = 301.580.288 bytes` (`287,61 MB`), `PrivateMemorySize64 = 230.346.752 bytes` (`219,68 MB`).
  - `CPU_DELTA_S` trong 6 giây: `0,140625s` -> CPU trung bình toàn máy = `0,1953%`; `EXIT_CODE=0`.

### EGUI-11 · egui release khắc phục `Raw(-17)` / `Raw(-13)` luồng `epbp=1` (`dist\yourust-win-x64\yourust-egui.exe --exit-after 12`, `YTM_BACKGROUND=1`)
- Kích thước binary `yourust-egui.exe`: `21.628.928 bytes` (`20,63 MiB`); `yourust.exe`: `9.803.776 bytes` (`9,35 MiB`); gói nén `dist\yourust-win-x64.zip`: `85.706.326 bytes` (`81,74 MiB`).
- Kiểm chứng phát trực tiếp trên `dist\yourust-win-x64\yourust.exe` (với sự đồng ý của chủ dự án):
  - `w4nihuYVTW0` ("What is Love?" — TWICE): giải mã `yt-dlp` `3611 ms`, nhận diện `epbp=1` chờ kích hoạt `6192 ms`, phát sạch `playback audio started in 9977 ms (direct_stream=true)`, `StateChanged: Playing`, tua vị trí mượt `0.00 s -> 3.96 s / 208.26 s`, `EXIT_CODE=0`.
  - `M83nVWOlQ0k`: giải mã `yt-dlp` `3680 ms`, nhận diện `epbp=1` chờ kích hoạt `6186 ms`, phát sạch `playback audio started in 10303 ms (direct_stream=true)`, `StateChanged: Playing`, `0.00 s -> 1.90 s / 212.08 s`, `EXIT_CODE=0`.
- Idle GUI (12 nhân logic, lấy mẫu tại t=4s và t=10s):
  - `t=4s`: `WorkingSet64 = 302.030.848 bytes` (`288,04 MB`), `PrivateMemorySize64 = 230.658.048 bytes` (`219,97 MB`).
  - `t=10s`: `WorkingSet64 = 302.034.944 bytes` (`288,04 MB`), `PrivateMemorySize64 = 230.658.048 bytes` (`219,97 MB`).
  - `CPU_DELTA_S` trong 6 giây: `0,046875s` -> CPU trung bình toàn máy = `0,0651%`; `EXIT_CODE=0`.

### EGUI-12 · egui release sửa Music Video & tự chuyển MV cùng thời gian (`dist\yourust-win-x64\yourust-egui.exe --exit-after 12`, `YTM_BACKGROUND=1`)
- Kích thước binary `yourust-egui.exe`: `21.646.336 bytes` (`20,64 MiB`); `yourust.exe`: `9.802.752 bytes` (`9,35 MiB`); gói nén `dist\yourust-win-x64.zip`: `85.707.927 bytes` (`81,74 MiB`).
- Idle GUI (12 nhân logic, lấy mẫu tại t=4s và t=10s):
  - `t=4s`: `WorkingSet64 = 301.658.112 bytes` (`287,68 MB`), `PrivateMemorySize64 = 230.273.024 bytes` (`219,61 MB`).
  - `t=10s`: `WorkingSet64 = 301.658.112 bytes` (`287,68 MB`), `PrivateMemorySize64 = 230.273.024 bytes` (`219,61 MB`).
  - `CPU_DELTA_S` trong 6 giây: `0,078125s` -> CPU trung bình toàn máy = `0,1085%`; `EXIT_CODE=0`.

### EGUI-13 · egui release tối ưu phát lạnh trực tiếp `VISIONOS` (<0,5s), MV trong Tìm kiếm & chỉ nút Video trên MV (`dist\yourust-win-x64\yourust-egui.exe --exit-after 12`, `YTM_BACKGROUND=1`)
- Kích thước binary `yourust-egui.exe`: `21.649.920 bytes` (`20,65 MiB`); `yourust.exe`: `9.807.360 bytes` (`9,35 MiB`); gói nén `dist\yourust-win-x64.zip`: `85.712.422 bytes` (`81,74 MiB`).
- Kiểm chứng tốc độ phát lạnh trực tiếp `w4nihuYVTW0` ("What is Love?" — TWICE) trên `dist\yourust-win-x64\yourust.exe` (không cache trước):
  - Trước tối ưu (`EGUI-11`): `yt-dlp` `3611 ms` + chờ `6192 ms` -> nổ tiếng sau `9977 ms`.
  - Sau tối ưu (`EGUI-13`): `innertube:VISIONOS` giải mã trực tiếp `itag 251` trong `269 ms`, `playback audio started in 359 ms (direct_stream=true)` (`Track playback started in 361 ms`), `StateChanged: Playing`, `0.00 s -> 3.97 s / 208.26 s`, `EXIT_CODE=0` (nhanh hơn ~27,8 lần).
- Idle GUI (12 nhân logic, lấy mẫu tại t=4s và t=10s):
  - `t=4s`: `WorkingSet64 = 301.129.728 bytes` (`287,18 MB`), `PrivateMemorySize64 = 229.634.048 bytes` (`219,00 MB`).
  - `t=10s`: `WorkingSet64 = 301.129.728 bytes` (`287,18 MB`), `PrivateMemorySize64 = 229.634.048 bytes` (`219,00 MB`).
  - `CPU_DELTA_S` trong 6 giây: `0,078125s` -> CPU trung bình toàn máy = `0,1085%`; `EXIT_CODE=0`.

### EGUI-14 · Nốt nhạc đoạn dạo trong Lyrics, ghi công UI `grapedjuice/ytm-rs` & dọn staging commit/push
- Bổ sung chèn dòng `instrumental: true` cho khoảng nhạc dạo đầu bài / giữa bài (`> 5000 ms`) trong `map_lyrics_doc` / `insert_instrumental_breaks` (`crates/yourust-egui/src/backend.rs`) + 5 unit test.
- Cập nhật `README.md` (bảng crate workspace, ghi công UI/UX lấy từ `grapedjuice/ytm-rs` theo giấy phép GPL-3.0, ghi chú loại trừ thư viện/nhị phân khỏi Git) và `.gitignore` (thêm `/docs/screens/` và 7 skill bên thứ ba trong `.agents/skills/`).
- Kiểm tra offline workspace:
  - `cargo fmt -p yourust-source -p yourust-player -p yourust-lyrics -p yourust-translit -p yourust-platform -p yourust-app -- --check`: đạt.
  - `cargo clippy --workspace --exclude yourust-egui --all-targets --offline -- -D warnings`: đạt.
  - Unit tests: `yourust-lyrics` `36/36`, `yourust-platform` `13/13`, `yourust-player` `36/36`, `yourust-source` `40/40`, `yourust-translit` `8/8`, `yourust-app` `65/65`, `yourust-egui` `611 passed / 0 failed / 10 ignored`.
- Đóng gói release (`.\scripts\package-release.ps1 -SkipBuild -Zip`):
  - `yourust-egui.exe`: `21.651.456 bytes` (`20,65 MiB`)
  - `yourust.exe`: `9.807.360 bytes` (`9,35 MiB`)
  - `dist\yourust-win-x64.zip`: `85.713.427 bytes` (`81,74 MiB`)

Ảnh kiểm tra: [Danh sách và hàng chờ](docs/screens/egui-library-dark-100.png), [Đang phát](docs/screens/egui-now-playing-dark-100.png), [Cửa sổ tối thiểu ở mức zoom 150%](docs/screens/egui-min-light-150.png).
