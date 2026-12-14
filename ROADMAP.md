# Lộ trình nhiệm vụ: YouRust

Mỗi nhiệm vụ = một prompt. Làm theo thứ tự, trừ khi tôi chỉ định khác. "Hoàn thành" nghĩa là đạt hết tiêu chí kiểm tra.

## T0. Thử nghiệm khả thi: đăng nhập trong app + phát nhạc (quan trọng nhất, quyết định cả dự án)
Tạo chương trình nhỏ, tách riêng, chỉ để kiểm chứng. Không dùng file cookie thủ công.
**Phần A, đăng nhập:**
- Mở cửa sổ WebView2 tối giản tới trang đăng nhập của YouTube Music. **Tôi tự gõ tài khoản và mật khẩu trong cửa sổ đó**; agent không bao giờ hỏi, nhận hay xử lý mật khẩu, và không tự động hóa việc nhập.
- Sau khi đăng nhập xong, lấy cookie qua API cookie của WebView2 (cần lấy cả cookie HttpOnly), **đóng hẳn WebView2**, lưu cookie vào Windows Credential Manager. WebView2 dùng thư mục dữ liệu riêng của app, xóa khi đóng.
- Kiểm tra Google có chặn đăng nhập trong cửa sổ nhúng không (thông báo kiểu "trình duyệt không an toàn"). Nếu bị chặn: thử tối đa 3 cách khác nhau theo luật vòng lặp (ví dụ đổi user-agent, đổi luồng đăng nhập), rồi báo cáo và đề xuất phương án dự phòng (dán cookie thủ công). Không dùng thủ thuật lách bảo mật của Google.
**Phần B, phát nhạc:**
- Phát một bài bằng `libmpv2` + `yt-dlp`, truyền cookie vừa lấy. yt-dlp cần file cookie, nên ghi file tạm trong thư mục dữ liệu riêng của app (quyền truy cập hạn chế), **xóa ngay sau khi dùng hoặc khi thoát**.
**Báo cáo:** Google có chặn không; sau khi đăng nhập còn tiến trình WebView2 nào không; tài khoản có Premium hay không; codec và bitrate thực tế (Premium kỳ vọng khoảng 256 kbps AAC); có quảng cáo không; độ trễ tới khi phát; RAM của tiến trình.
Xin phép trước khi: tải `libmpv-2.dll` và `yt-dlp.exe`, mở cửa sổ đăng nhập thật và gọi mạng tới YouTube/Google, ghi file cookie tạm, ghi vào Credential Manager.
Nếu không đạt (không lấy được chất lượng Premium, hoặc có quảng cáo): **không cố vượt rào**; báo cáo và đề xuất phương án.

## T1. Khung dự án
Cargo workspace tên `yourust` theo SPEC (6 crate, tiền tố `yourust-`), cấu hình release profile, logging, file cấu hình, `.gitignore` (cookie, token, DLL, exe), README ngắn (có dòng "không liên kết với YouTube/Google").
Kiểm tra: `cargo build --release` chạy được, workspace biên dịch sạch, clippy không cảnh báo.

## T2. Module phát nhạc
Bọc libmpv trong `player`: phát/tạm dừng, seek, âm lượng, hàng chờ, sự kiện (vị trí, hết bài, lỗi). Chạy ở thread riêng, giao tiếp qua kênh.
Kiểm tra: test thủ công qua CLI; vị trí phát cập nhật đúng; không rò rỉ tiến trình khi thoát.

## T3. Dữ liệu YouTube Music
Bao gồm cả trang chủ (kệ, chip, continuation), Khám phá, Thư viện, radio/hàng chờ, thông tin tài khoản, theo bảng ở `final-design.md` mục 10 (kiểm tra thư viện client hỗ trợ đến đâu trước khi tự viết).
Trait `MusicSource` + triển khai: tìm kiếm, thông tin bài, ảnh bìa, album, nghệ sĩ. Cache metadata trên đĩa. Giới hạn tần suất request.
Kiểm tra: tìm kiếm trả kết quả đúng; gọi lại cùng truy vấn thì lấy từ cache.

## T4. Khung giao diện
Dùng skill `yourust-ui-design` (tokens, màn hình, checklist) và `yourust-lightweight-ui` (ngân sách hiệu năng).
Cửa sổ iced: sidebar, thanh player dưới, trang tìm kiếm với danh sách kết quả, bấm để phát. Tải thumbnail nhỏ, cache.
Kiểm tra: đo RAM và CPU khi idle và khi phát. Báo cáo có đạt mục tiêu nhẹ không; nếu không thì đề xuất phương án (không tự đổi).

## T5. Hoàn thiện đăng nhập
Nâng phần đăng nhập thử nghiệm ở T0 thành tính năng hoàn chỉnh: màn hình đăng nhập trong app, hiển thị tài khoản đang dùng, tự phát hiện cookie hết hạn và mời đăng nhập lại, đăng xuất xóa sạch cookie và file tạm, phương án dự phòng dán cookie thủ công. Đổi tài khoản không cần khởi động lại.
Kiểm tra: sau đăng nhập không còn tiến trình WebView2; đăng xuất xóa hết khỏi Credential Manager và ổ đĩa; hết hạn cookie thì app xử lý nhẹ nhàng, không treo. **Xin phép trước khi chạy đăng nhập thật.**

## T6. Thư viện và phát liên tục
Trang chủ và đề xuất, thư viện, playlist, bài đã thích (like/unlike), lịch sử, radio, hàng chờ, tự phát bài tiếp, trang nghệ sĩ và album.
Kiểm tra: từng màn hình hoạt động với tài khoản thật; request có cache và giới hạn tần suất.

## T7. Trang "Đang phát" và nền động
Dùng skill `yourust-ui-design` (mục Đang phát, màu nhấn theo ảnh bìa) và `yourust-lightweight-ui`.
Ảnh bìa lớn, lấy màu chủ đạo, nền gradient mờ đổi mượt khi đổi bài, chuyển cảnh. Vẽ lại chỉ khi cần.
Kiểm tra: CPU gần 0% khi bài đang phát và không có animation.

## T7c. Khung cửa sổ phẳng, thanh tiêu đề, sidebar, thanh player 112 px
Theo `final-design.md` mục 1, 2, 3 (thanh player có nút Lời bài hát). Thanh tiêu đề tự vẽ (tìm kiếm ở giữa, ảnh đại diện hoặc nút Đăng nhập, nút cửa sổ, kéo để di chuyển), sidebar phẳng, thanh player với ảnh bìa khít mép và đường tiến trình mảnh trên mép, chế độ phát 4 trạng thái, nút tim, nghệ sĩ, hàng chờ, âm lượng.
Kiểm tra: ảnh chụp cửa sổ sáng/tối, cửa sổ nhỏ nhất; đo RAM/CPU; tua bằng thanh tiến trình hoạt động.

## T7d. Trang Đang phát và cột hàng chờ
Theo mục 4 và 5. Màn hình Đang phát là lớp phủ toàn cửa sổ, mở từ nút Lời bài hát hoặc ảnh bìa ở thanh player, nổi lên từ dưới 400-500 ms, đóng bằng nút, Esc hoặc mũi tên xuống. Ảnh bìa lớn có glow, công tắc Bài hát/Video (Video vô hiệu), lyric song ngữ với nhòe theo khoảng cách (preset Đầy đủ), cuộn thủ công và nút "Tiếp tục cuộn tự động", bấm dòng để tua, menu công cụ lyric. Cột hàng chờ bên phải có công tắc Tự động phát, kéo thả, xóa.
Kiểm tra: lyric Việt/Trung/Hàn không bị cắt; ba preset hoạt động; ẩn cửa sổ thì CPU về gần 0%; báo cáo số đo từng preset.

## T7e. Trang Nghe ngay lấy dữ liệu từ trang chủ YouTube Music
Theo `final-design.md` mục 6 và 10. Client nguồn có hàm trang chủ: kệ, chip tâm trạng, continuation; giao diện chọn kiểu hiển thị theo loại nội dung (lưới hàng chọn nhanh có số lượt phát của dịch vụ, hàng thẻ cuộn ngang), bấm mục để phát (điền hàng chờ bằng radio của bài) hoặc mở trang; cache 10 phút, nút Tải lại, bản cache khi mất mạng; tải lười khi cuộn. Xin phép trước khi gọi mạng.
Kiểm tra: nội dung khớp trang chủ của tài khoản trên YouTube Music; không viết cứng tên kệ; continuation tải thêm khi cuộn; chip lọc đúng (hoặc báo cáo rõ nếu thư viện chưa hỗ trợ).

## T7f. Cài đặt và hệ thống theme
Theo mục 8 và 9. Điều hướng bên trái + ô tìm trong cài đặt, lưới thẻ theme (5 theme), áp dụng ngay, kiểm tra tương phản từng theme bằng code.
Kiểm tra: đổi theme không cần khởi động lại; mọi theme đạt tương phản tối thiểu.

## T7g. Tài khoản trên giao diện
Theo mục 7. Ảnh đại diện, tên, handle từ thông tin tài khoản; menu tài khoản; nút Đăng nhập khi chưa đăng nhập; cache ảnh đại diện. Xin phép trước khi gọi mạng.
Kiểm tra: hai trạng thái đăng nhập/chưa đăng nhập đúng; đăng xuất xóa ảnh cache.

## T8. Lõi lyric
Parser LRC và TTML, client LRCLIB, khớp bài, cache, hiển thị đồng bộ theo vị trí phát, chỉnh offset.
Kiểm tra: có bộ test cho parser và hàm khớp bài (tên có "feat.", "Remastered", lệch độ dài).

## T9. Thêm nguồn lyric và từng từ
Provider QQ Music, NetEase, Kugou (tùy chọn, mặc định tắt, có công tắc), parser QRC/KRC/YRC, lời dịch có sẵn từ provider, chuỗi fallback hoàn chỉnh. Tự viết, không sao chép code.
Kiểm tra: một bài không có ở nguồn đầu thì tự chuyển nguồn kế; ghi log nguồn nào được dùng. **Xin phép từng dịch vụ trước khi gọi.**

## T10. Phiên âm
Crate `translit`: nhận diện chữ viết; pinyin (tách từ, giản/phồn, bỏ qua bài Quảng Đông); romanization Hàn có biến âm; dự phòng chữ khác; gán phiên âm về đúng khối chữ cho đồng bộ từng từ; cache.
Kiểm tra: test với danh sách câu mẫu có chữ đa âm và các trường hợp biến âm tiếng Hàn.

## T11. Hiệu ứng lyric và giao diện lyric
3 preset (Đầy đủ, Nhẹ, Tắt), 3 lớp hiển thị (gốc, phiên âm, dịch), công tắc nhanh, tạm dừng animation khi cửa sổ bị ẩn. Nâng nền gradient lên shader độ phân giải thấp.
Kiểm tra: đo CPU và GPU ở từng preset, báo cáo số thật.

## T12. Tích hợp hệ thống
SMTC (phím media và thông tin trên overlay âm lượng), tray (đóng cửa sổ thì thu xuống tray), phím tắt toàn cục, Discord RPC, mini player.
Kiểm tra: khi ẩn xuống tray thì CPU gần 0%. **Xin phép trước khi bật phím tắt toàn cục hoặc đăng ký với hệ thống.**

## T13. Tối ưu và đóng gói
Tối ưu RAM của preset Đầy đủ từ trần tạm 300-400 MB xuống mức thấp nhất có thể mà không mất hiệu ứng đã chốt; báo cáo từng bước giảm.
Profile RAM và kích thước, tối ưu điểm nóng, kiểm tra rò rỉ, tự cập nhật yt-dlp (xin phép), tạo bản đóng gói chạy được trên máy sạch.
Kiểm tra: báo cáo số đo cuối so với mục tiêu trong SPEC.

## U19. Thiết kế lại UI/UX và hiệu ứng lấy cảm hứng từ ytm-rs (cài đặt sạch từ đầu trên iced)
Lấy cảm hứng từ bố cục và trải nghiệm của [grapedjuice/ytm-rs](https://github.com/grapedjuice/ytm-rs) (viết sạch 100% trên `iced` + `wgpu` hiện có, không chép mã GPL-3.0, giữ `Flat` theo `design-tokens.json` là mặc định):
- 7 theme (`Flat`, `Apple Music`, `Fluent Glass`, `Classic`, `Spicy`, `Material 3`, `Spinning Record`), gallery chọn theme trực quan kèm swatch màu trong Cài đặt.
- Bố cục thanh phát tràn ngang dưới đáy với thanh tua mảnh trên mép, chế độ Đang phát toàn vùng trên (2 cột ảnh bìa lớn / đĩa than xoay + lời karaoke, nút nổi góc trên Thu gọn / Chỉ ảnh bìa / Sóng nhạc / Cài đặt).
- Bộ cân bằng sóng nhạc 28 thanh (`Visualizer`), bảng lệnh nhanh (`Ctrl+K`), phím tắt thu gọn Mini (`Ctrl+M`), và thẻ kệ phẳng không viền nặng (`frameless_shelf_card_style`).
Kiểm tra: toàn bộ test workspace xanh, clippy sạch `-D warnings`, kiểm tra tương phản WCAG AA (>= 4.5:1) trên cả 7 theme sáng/tối, build release + đóng gói `dist\yourust-win-x64.zip` và đo RAM/CPU idle.

## U20. Ưu tiên UI/UX giàu thẩm mỹ mặc định, Trang chủ kiểu `ytm-rs`, avatar tròn & Cài đặt phân tab
Theo yêu cầu chủ dự án ("không ưu tiên nhẹ mặc định nữa"):
- Đặt `SurfaceStyle::Glass` + `AppTheme::AppleMusic` làm mặc định ở [config.rs](crates/yourust-app/src/config.rs), [theme_glass.rs](crates/yourust-app/src/theme_glass.rs) và [config.example.toml](config.example.toml), nâng cấp `frameless_shelf_card_style` có hiệu ứng nổi kính mờ khi hover.
- Đặt mục **Trang chủ** (`NavSection::ListenNow`, icon ngôi nhà mới ở [icons.rs](crates/yourust-app/src/icons.rs)) làm màn hình mở mặc định, bổ sung dải chip tâm trạng ngang kiểu `ytm-rs` và tự tải bảng tin khi khởi động thực.
- Bỏ nút chữ "Đăng nhập" trên thanh trên, thay bằng nút avatar tròn mặc định ở góc phải (`avatar_circle_btn_style`) bấm vào mở thẳng tab **Tài khoản** trong Cài đặt.
- Chia trang **Cài đặt** thành bố cục 2 cột với 5 tab (`Tài khoản`, `Giao diện & Theme`, `Phát nhạc`, `Lời bài hát`, `Hệ thống & Thông tin`), đưa toàn bộ phần đăng nhập WebView2 / dán cookie / đăng xuất vào tab Tài khoản.

## EGUI-2. Tái dựng 1:1 giao diện `grapedjuice/ytm-rs` trên `yourust-egui` (cài đặt sạch + giao diện chờ)
Tái dựng sạch toàn bộ trải nghiệm và bố cục của [grapedjuice/ytm-rs](https://github.com/grapedjuice/ytm-rs) trên `crates/yourust-egui` (`eframe 0.31.1` / `egui`, không sao chép mã GPL-3.0, nối backend YouRust hiện có và tạo giao diện chờ cho các tính năng backend chưa làm):
- Thanh trên kiểu `ytm-rs` (`≡`, `<` `>` `↻`, ô tìm kiếm `Ctrl+K`, nút avatar tròn mặc định mở thẳng `Cài đặt -> Tài khoản`, không dùng nút chữ "Đăng nhập").
- Thanh bên thu gọn được với 5 mục chính (`Trang chủ` mặc định có 10 chip tâm trạng, `Khám phá`, `Thư viện` 4 tab, `Nghe chung` giao diện chờ, `Tải xuống` giao diện chờ), danh sách playlist, và `Cài đặt` ở đáy.
- Trang `Cài đặt` chia 2 cột gồm 8 tab riêng (`Tài khoản` WebView2/cookie ngay trong tab, `Giao diện & Theme` với 8 theme, `Phát nhạc & Âm thanh`, `Equalizer (10 dải)` kèm 7 preset, `Lời bài hát`, `Tải ngoại tuyến`, `Tích hợp & Tiện ích`, `Phím tắt & Thông tin`).
- Màn hình Đang phát cho cả 8 theme (`ytm-rs`, `Apple Music`, `Material 3`, `Spicy`, `Spinning Record`, `reCover`, `Fluent Glass`, `Minimal Flat`), Visualizer 28 thanh, chế độ Chỉ ảnh bìa, Mini Player `340×126`, và Command Palette `Ctrl+K`.
Kiểm tra: `cargo fmt`, `cargo clippy --workspace --all-targets -- -D warnings`, toàn bộ `cargo test --workspace`, đóng gói `yourust-egui.exe` vào `dist\yourust-win-x64.zip` và đo RAM/CPU idle.

## EGUI-3. Chép nguyên bản UI/UX từ `grapedjuice/ytm-rs` vào `yourust-egui` (dùng cá nhân)
Theo yêu cầu chủ dự án (chỉ dùng cá nhân, sao chép nguyên bản UI/UX từ [grapedjuice/ytm-rs](https://github.com/grapedjuice/ytm-rs) v0.4.2, `GPL-3.0-only`, giữ nguyên `crates/yourust-egui/LICENSE`, không tự làm thêm ngoài phạm vi được duyệt):
- Chép nguyên 48 file giao diện `src/ui/`, `assets/` (30 theme JSON, 28 ảnh bìa, font, icon, shader), `site/badge/` (10 PNG) và 22 gói ngôn ngữ `locales/` của `ytm-rs` sang `crates/yourust-egui` (`edition = "2024"`, `eframe`/`egui 0.37.0`, `wgpu 30.0.1`, `fluent-templates 0.15.1`, `windows 0.62.2`).
- Nối `backend.rs`, `audio.rs`, `login.rs` và `images.rs` vào backend hiện có của YouRust (`yourust-source`, `yourust-player`, `yourust-lyrics`, `yourust-platform`), đồng thời dựng module stub sạch cho các tính năng chưa có backend để toàn bộ giao diện hoạt động không treo.
- Sửa `Backend::new` tôn trọng `YTM_DATA_DIR` khi được đặt; đóng gói bản release và đo RAM/CPU idle thực tế.
Kiểm tra: toàn bộ test `yourust-egui`, backend crates, `yourust-app -- --test-threads=1`, `cargo clippy --workspace --exclude yourust-egui --all-targets -- -D warnings`, đóng gói `dist\yourust-win-x64.zip` và chạy `yourust-egui.exe --exit-after 12`.

## EGUI-4. Nối backend thật cho Home continuation, Moods, Search suggestions/continuation, Related và Account info/Uploads
Mở rộng trait `MusicSource` + `YtmClient` trong `yourust-source` (`model.rs`, `lib.rs`, `ytm.rs`) và nối vào `crates/yourust-egui/src/backend.rs`:
- **Home chips & continuation**: `get_home_page(params)` (`FEmusic_home` + `chipCloudRenderer`), `get_home_continuation(token)`, kèm `strapline`/`strap_thumb` và `ArtistSummary` trên shelf.
- **Moods & genres**: `get_mood_categories()` (`FEmusic_moods_and_genres` với `musicNavigationButtonRenderer`) và `get_mood_playlists(params)` (`FEmusic_moods_and_genres_category`).
- **Search nâng cao**: tách riêng kệ `Videos` + playlists + token phân trang, `search_scoped` (`Library` `agIYAw==`, `Uploads` `agIYBA==`), `get_search_continuation`, `get_search_suggestions` (`music/get_search_suggestions`) và `forget_search_suggestion` (`feedback`).
- **Related, Account & Uploads**: `get_related` (`next` -> `MPTR*` -> `browse`), `get_account_info` (`account/account_menu`), và `get_uploaded_songs` (`FEmusic_library_privately_owned_tracks`).
Kiểm tra: unit test offline với `MockTransport` trong `yourust-source`, toàn bộ test workspace, `clippy` sạch `-D warnings` trên workspace ngoài `yourust-egui`, đóng gói release và đo RAM/CPU idle.

## EGUI-5. Sửa lỗi bấm nút trên desktop (`AppWrapper`) và nối backend Thư viện đầy đủ, Nghệ sĩ, Đánh giá, Đăng ký & Quản lý Playlist
- **Sửa lỗi tương tác desktop (`crates/yourust-egui/src/main.rs`)**: chuyển tiếp `logic`, `raw_input_hook`, `persist_egui_memory`, `auto_save_interval` trên `AppWrapper` (và trả trực tiếp `inner` khi không dùng `--exit-after`) để `App::logic` chạy `pump()` và xử lý hàng đợi `actions` của mọi nút bấm.
- **Thư viện & Nghệ sĩ**: `get_library_albums` (`FEmusic_liked_albums`), `get_library_artists` (`FEmusic_library_corpus_artists`), mở rộng `parse_artist_detail` (`subscribed`, `channel_id`, `singles`, `similar_artists`, `playlists`, `albums_browse`, `singles_browse` gom trong `Box<ArtistDetailExtras>`) và `get_artist_releases`.
- **Lưu, Đăng ký, Đánh giá & Playlist CRUD**: `save_playlist_to_library`, `set_subscription`, `get_track_rating`, `set_track_rating` (`Like`/`Dislike`/`Indifferent`), `create_playlist`, `edit_playlist`, `delete_playlist`, `add_playlist_items`, `remove_playlist_items`, `move_playlist_item`, kèm `audio_playlist_id` (album) và `set_video_ids`/`owned` (playlist).
Kiểm tra: unit test offline với `MockTransport` trong `yourust-source`, toàn bộ test workspace, `clippy` sạch `-D warnings` ngoài `yourust-egui`, build debug `yourust-egui` và kiểm tra `--exit-after 3` (không build release theo yêu cầu).

## EGUI-6. Video trong cửa sổ, SponsorBlock, Equalizer 10 dải/DSP & Ngôn ngữ/Quốc gia trên `yourust-egui`
- **Ngôn ngữ thông tin bài hát (`hl`) & Quốc gia bảng xếp hạng/đề xuất (`gl`)**: thêm `locale: RwLock<(String, String)>` + `set_locale(hl, gl)` / `locale()` trong `yourust-source::YtmClient` (kèm `(hl, gl)` trong `innertube_context` và khóa cache duyệt/tìm kiếm, tăng `auth_epoch` khi đổi); nối `Backend::set_locale` trong `yourust-egui`.
- **SponsorBlock (`crates/yourust-egui/src/sponsorblock.rs`)**: gọi `https://sponsor.ajay.app/api/skipSegments` qua `WinHttpTransport` để lấy các đoạn cần bỏ qua (`sponsor`, `selfpromo`, `interaction`, `intro`, `outro`, `music_offtopic`), gộp đoạn chồng lấn (`<= 0,25s`), lọc đoạn `<= 0,5s`, coi HTTP 404 là rỗng và cache LRU đơn giản 256 mục; nối `Req::Segments` trong `backend.rs`.
- **DSP / Equalizer 10 dải & tốc độ qua `libmpv2`**: thêm `PlayerCommand::{SetAudioFilter, SetPlaybackSpeed}` trong `yourust-player::engine`, thêm `DspState` + `build_mpv_af` + `AudioCmd::SyncDsp` trong `yourust-egui/src/audio.rs` cho EQ 10 dải (cộng `no_clip`, stereo mono/balance, reverb và `dynaudnorm`), tốc độ phát và giữ cao độ (`audio-pitch-correction`).
- **Video / MusicVideo trong cửa sổ Đang phát**: thêm `yourust-player::video_decoder` dùng `mpv_render_context_*` (`MPV_RENDER_API_TYPE_SW`, `vo=libmpv`, `ao=null`, `audio=no`) đồng bộ theo `VideoSyncState`, xuất `VideoFrameDecoder`; cài đặt `video::{Player, glow_colors, content_uv}` trong `yourust-egui` và nối `Req::VideoStream` (`InnerTubeStreamClient` kèm fallback URL `watch?v=...` cho `yt-dlp`).
- **Sửa `--exit-after` khi idle thật (`crates/yourust-egui/src/main.rs`)**: chuyển kiểm tra `--exit-after` kèm `ctx.request_repaint_after(...)` vào `AppWrapper::logic` để cửa sổ đóng sạch ngay cả khi UI đang đứng yên `0%` repaint.
Kiểm tra: unit test offline trên `yourust-source` (`34/34`), `yourust-player` (`27/27`, gồm EQ/tốc độ và giải mã khung BMP qua `libmpv2`), `yourust-egui` (`606 passed, 10 ignored`), toàn bộ workspace & `clippy -D warnings` ngoài `yourust-egui`, đóng gói release và đo idle `--exit-after 12` (`EXIT_CODE=0`).

## EGUI-7. Sửa khớp Music Video, mượt đoạn đầu video & làm mới ngay khi đổi quốc gia/ngôn ngữ
- **Khớp Music Video (`yourust-source/src/ytm.rs`)**: sửa fallback tìm MV khi `parse_counterpart_from_next` không có kết quả (gộp `videos` trước `tracks` theo ID duy nhất thay vì bỏ qua `videos` khi `tracks` không rỗng), tìm theo tên đã bỏ ngoặc `strip_title_brackets`, phạt `-80` nếu không khớp tên nghệ sĩ (có khớp dạng nối liền như `TaylorSwiftVEVO`), bổ sung từ khóa loại trừ (`dance practice`, `visualizer`, `teaser`, `trailer`, `fancam`, `concert`, `acoustic`, `piano`, ...), nâng ngưỡng điểm `30 -> 55` và đổi tiền tố cache `counterparts` sang `v2:`.
- **Chống giật đoạn đầu video (`yourust-player/src/video_decoder.rs` & `backend.rs`)**: truyền `MPV_RENDER_PARAM_BLOCK_FOR_TARGET_TIME = 0`, khởi tạo mpv với `hr-seek=yes`, `framedrop=vo`, `demuxer-readahead-secs=5` và `start=+{pos}`, dùng `compute_sync_action` điều chỉnh tốc độ mượt `±8%` cho lệch vừa (`0,12s..=1,5s`) thay cho seek lặp mỗi `600ms`, chỉ dùng `seek absolute+exact` sau `1,2s` khởi động khi lệch `> 1,5s` (cooldown `2s`), đồng thời dùng chung `InnerTubeStreamClient` trên `Backend`.
- **Tự cập nhật ngay khi đổi quốc gia/ngôn ngữ (`ytm.rs` & `ui/playback.rs`)**: gửi thêm header `Accept-Language: {hl}-{gl},{hl};q=0.9` trên InnerTube; trong `App::set_locale` xóa `home`, `explore`, `related` và gọi ngay `Req::Home` + `Req::Explore` để Khám phá/Bảng xếp hạng làm mới tức thì.
Kiểm tra: toàn bộ test workspace (gồm 2 test mới trong `yourust-source` và `yourust-player`), `clippy -D warnings` ngoài `yourust-egui`, đóng gói release và đo idle `--exit-after 12`.

## EGUI-8. Tăng tốc nạp bài, mượt khung hình video & đầy đủ kệ Trang chủ trên `yourust-egui`
- **Nạp bài nhanh & ổn định (`crates/yourust-egui/src/audio.rs`)**: cấu hình `yt_dlp_path` trỏ tới `yt-dlp.exe` cạnh exe, dựng `ChainedResolveBackend` (`InnerTubeStreamClient` trực tiếp qua WinHTTP + `YtDlpBackend` dự phòng) và khởi tạo qua `PlayerHandle::spawn_with_backend` thay cho `PlayerHandle::spawn`; nâng trần nội suy `position_smooth` lên `600ms`.
- **Mượt khung hình video (`engine.rs`, `video_decoder.rs`, `video.rs`)**: hạ `POSITION_UPDATE_INTERVAL` từ `500ms` xuống `100ms` giúp đồng hồ đồng bộ phẳng; đặt `hwdec=no` + `vd-lavc-threads=4` cho `MPV_RENDER_API_TYPE_SW` tránh readback VRAM, tái sử dụng `render_buf` (không `.clone()` ~3,6 MB mỗi frame), giảm tần suất kiểm tra lệch sang `250ms` (`0,20s..=0,08s`) và lấy mẫu `glow_colors` tối đa lưới `4×4` mỗi ô.
- **Đầy đủ Trang chủ & cuộn vô hạn (`yourust-source/src/ytm.rs`, `backend.rs`)**: tăng tiền tố cache `fetch_browse_feed` lên `v4:`, nhận thêm `musicImmersiveCarouselShelfRenderer` trong `walk_shelves`, hỗ trợ `continuationItemRenderer.continuationEndpoint.continuationCommand.token` (kèm `onResponseReceivedActions`) và `nextRadioContinuationData`, gửi query `&ctoken=...&continuation=...&type=next` trong `get_home_continuation`, đồng thời tự tải sẵn 1 trang continuation trong `Req::Home` khi phản hồi đầu có dưới `4` kệ.
Kiểm tra: toàn bộ test workspace (gồm test mới `parses_home_immersive_shelf_and_continuation_item_renderer_with_ctoken_url`), `clippy -D warnings` ngoài `yourust-egui`, build release, đóng gói `dist\yourust-win-x64.zip` và đo idle `--exit-after 12`.

## EGUI-9. Sửa lỗi `mpv event error: raw -13` & tối ưu độ trễ nạp luồng phát
- **Khắc phục triệt để `raw -13` (`MPV_ERROR_LOADING_FAILED`) trong `yourust-player/src/engine.rs`**: xóa sạch thuộc tính `user-agent` (`""`) mỗi khi `resolved.user_agent` là `None` hoặc chuyển sang nhánh `ytdl=yes` (ngăn user-agent `VISIONOS`/Safari rò rỉ sang link phát khác gây HTTP 403); bổ sung `fallback_load_via_ytdl` làm tầng dự phòng thứ hai (sau `retry_direct_load_with_hls`) trong cả `handle_mpv_wait_error` lẫn `MpvSignal::EndFile(Error)`.
- **Giảm độ trễ khởi phát (`engine.rs`, `yourust-source/src/stream.rs`)**: đặt `audio-buffer=0.2` trong `mpv`, giảm chu kỳ chờ sự kiện ở trạng thái `Buffering` từ `30ms` xuống `15ms`, và hạ `DEFAULT_STREAM_MIN_INTERVAL` trong `InnerTubeStreamClient` từ `300ms` xuống `100ms` (giữ nguyên thứ tự client `VISIONOS -> IOS -> ANDROID_VR`).
**Kiểm tra**: toàn bộ test workspace (gồm test mới `retries_failed_direct_stream_via_prefer_hls_and_clears_stale_user_agent`), `clippy -D warnings` ngoài `yourust-egui`, build release, đóng gói `dist\yourust-win-x64.zip` và đo idle `--exit-after 12`.

## EGUI-10. Sửa lỗi `mpv event error: raw -17` & lấy Kết quả hàng đầu khi tìm kiếm
- **Khắc phục `raw -17` (`MPV_ERROR_UNKNOWN_FORMAT`) trong `yourust-player/src/engine.rs`**: bỏ giới hạn quá chật `demuxer-lavf-probesize=65536` / `demuxer-lavf-analyzeduration=0.5` để FFmpeg không cắt sớm phần nhận dạng định dạng MP4/M4A/fMP4; đặt `ytdl-format` audio mặc định sang `"bestaudio[ext=webm]/bestaudio[ext=m4a]/bestaudio/best"` ở các nhánh fallback.
- **Lấy Kết quả hàng đầu (`musicCardShelfRenderer`) trong `yourust-source/src/ytm.rs`**: thêm `push_card_shelf_top_result` trích xuất Nghệ sĩ / Album / Playlist / Bài hát từ thẻ kết quả hàng đầu (gọi trước khi duyệt các kệ dưới để nghệ sĩ chính như TWICE đứng đầu `artists`), đồng thời tăng tiền tố khóa cache tìm kiếm `search` / `search_scoped` lên `v4:`.
**Kiểm tra**: toàn bộ test workspace (gồm test mới `extracts_top_result_artist_from_music_card_shelf_before_other_artists`), `clippy -D warnings` ngoài `yourust-egui`, build release, đóng gói `dist\yourust-win-x64.zip` và đo idle `--exit-after 12`.

## EGUI-11. Khắc phục tận gốc `mpv event error: Raw(-17)` / `Raw(-13)` với luồng YouTube `epbp=1` ("What is Love?" — TWICE)
- **Nguyên nhân gốc đã chứng minh trên thực tế**: một số bài (như `w4nihuYVTW0` — "What is Love?" của TWICE) bị YouTube gắn cờ trì hoãn kích hoạt sớm **`epbp=1`**:
  - Luồng HLS của `VISIONOS` (`/epbp/1/`) trả `HTTP 404` cả ở `t=0s` lẫn `t=6s`.
  - Luồng HTTPS trực tiếp (`yt-dlp` định dạng `251` mang `&epbp=1`) trả `HTTP 403` ở `t=0s` nhưng mở khóa `HTTP 200` sau ~6 giây.
- **Khắc phục triệt để trong 3 lớp**:
  - `yourust-source/src/stream.rs`: phát hiện `/epbp/1` hoặc `epbp=1` trên luồng HLS `VISIONOS` để nhường thẳng cho `YtDlpBackend` thay vì giao URL HLS 404 vào `mpv`.
  - `yourust-player/src/resolver.rs` (+ `yourust-app/src/stream_backend.rs`, `yourust-egui/src/audio.rs`): ưu tiên định dạng HTTPS `webm`/`m4a` không phải `m3u8` trong `YtDlpBackend`, bổ sung `stream_activation_delay` / `EPBP_ACTIVATION_DELAY` (`6200 ms`) và trường `ready_at: Option<Instant>` trên `ResolvedStream` (để các bài không có `epbp=1` hoặc đã prefetch trước không phải chờ).
  - `yourust-player/src/engine.rs`: tự động trỏ `ytdl_hook-ytdl_path` tới `yt-dlp.exe` cạnh exe (chuẩn hóa dấu `/`), giữ `PendingDelayedLoad` bất đồng bộ đến mốc `ready_at` ở trạng thái `Buffering` (hủy tức thì khi `Stop`/`PlayTrack`/`Shutdown`).
**Kiểm tra**: toàn bộ test workspace offline + `clippy -D warnings` ngoài `yourust-egui`, phát thử trực tiếp `w4nihuYVTW0` (`StateChanged: Playing`, `EXIT_CODE=0`) và `M83nVWOlQ0k` (`EXIT_CODE=0`) với sự đồng ý của chủ dự án, đóng gói `dist\yourust-win-x64.zip` và đo idle `--exit-after 12`.

## EGUI-12. Sửa lỗi không hiện Music Video & tự chuyển Music Video cùng thời gian như YouTube Music
- **Phát đúng vị trí & âm thanh MV trong `yourust-player` / `yourust-egui`**:
  - Thêm `PlayerCommand::PlayTrackAt` / `PlayerHandle::play_track_at` (`engine.rs`) và `seek_guard` (`audio.rs`) để chuyển đổi Bài hát <-> Music Video tiếp nối đúng mốc thời gian hiện tại mà không giật về `0:00`.
  - Sửa `Req::Play` trong `backend.rs` dùng `song` (`playing_as`) thay vì luôn phát lại ID audio gốc; chặn `Req::MusicVideo` tự ghép về chính ID hiện tại.
- **Sửa giải mã khung hình & fallback video (`video_decoder.rs`, `resolver.rs`, `backend.rs`)**:
  - Thêm `resolve_video_only_via_yt_dlp` (ưu tiên HTTPS trực tiếp tránh `av01` và `m3u8`) kèm cache `video_stream_cache` tối đa 16 mục trong `backend.rs`.
  - Bổ sung `load-scripts=yes`, chuẩn hóa đường dẫn `ytdl_hook-ytdl_path` (`/`), `network-timeout=15`, `reconnect`, đợi `ready_at` cho luồng `epbp=1` (có hủy tức thì khi đóng), đọc lại đồng hồ audio sau khi đợi, khớp seek ngay khi `FileLoaded`, và thử lại `fallback_watch_url` qua `ytdl_hook` trước khi báo lỗi.
- **Hành vi giống YouTube Music trên UI (`ui/mod.rs`, `ui/playback.rs`, `ui/responses.rs`, `ui/actions.rs`)**:
  - Bật mặc định `show_video` (`show_video_v2`) để hiển thị công tắc Bài hát | Video, tự động tra cứu `Req::MusicVideo` và tự chuyển sang Music Video cùng thời gian qua `auto_show_music_video` (khi người dùng chưa chọn tay chế độ Bài hát cho lượt phát đó).
**Kiểm tra**: toàn bộ test offline workspace (gồm 3 test mới trong `yourust-player`: `play_track_at_starts_at_requested_position`, `video_only_format_expr_avoids_av1_and_prefers_direct_https_over_hls`, `waits_for_epbp_ready_at_and_exits_quickly_when_closed`), `clippy -D warnings` ngoài `yourust-egui`, build release, đóng gói `dist\yourust-win-x64.zip` và đo idle `--exit-after 12`.

## EGUI-13. Tăng tốc phát lạnh trực tiếp qua `VISIONOS`/`IOS_PRODUCER` (< 0,5s), thêm MV trong Tìm kiếm & chỉ hiện nút Video trên MV
- **Tối ưu tốc độ mở bài hát (học từ `grapedjuice/ytm-rs/src/innertube.rs`)**:
  - `yourust-source/src/stream.rs`: chuyển `VISIONOS` sang `prefer_hls_manifest: false` để lấy thẳng `adaptiveFormats` (`itag 251` Opus / `itag 140` AAC, tránh URL HLS `/epbp/1/` 404 và tránh gọi `yt-dlp` chậm + ngủ 6s của `TVHTML5`), bổ sung client `IOS_PRODUCER` (fallback bài "Made for Kids"), và cache `visitorData` theo từng lượt `resolve_stream`.
  - `yourust-player/src/resolver.rs`: cập nhật `url_has_epbp_delay` bỏ qua độ trễ 6,2s khi URL thuộc `c=VISIONOS` hoặc `c=IOS_PRODUCER` (đã xác minh trả `HTTP 206` ngay tại `t=0s`), vẫn giữ đợi 6,2s cho `TVHTML5` dự phòng.
- **Hiện thêm Music Video trong Tìm kiếm (`ytm.rs`, `backend.rs`)**:
  - Nâng khóa cache `search` lên `v5:`, mở rộng nhận diện tiêu đề kệ video trong `walk_search_tree`, tự bổ sung tìm kiếm với `VIDEO_SEARCH_PARAMS` khi tìm kiếm chung thiếu kệ Videos; đánh dấu `video = true` và `music_video = true` ở `map_search` & `Req::SearchMore` (`SearchSection::Videos`).
- **Bỏ tự động lấy MV cho bài hát & chỉ hiện nút Video khi mở MV (`ui/mod.rs`, `playback.rs`, `responses.rs`, `actions.rs`, `nowplaying.rs`)**:
  - Gỡ `auto_show_music_video` và tra cứu `song_video()` trên bài hát thường; công tắc `Bài hát | Video` chỉ xuất hiện khi mở MV (`track.has_video()`), đồng thời bật video ngay ở vị trí hiện tại không ngắt tiếng khi bấm từ trạng thái ẩn.
**Kiểm tra**: toàn bộ test workspace offline (`40/40` `yourust-source`, `36/36` `yourust-player`, `606` passed/`10` ignored `yourust-egui`, `65/65` `yourust-app`), `clippy -D warnings` ngoài `yourust-egui`, phát thử lạnh `w4nihuYVTW0` (`359 ms` qua `innertube:VISIONOS`), đóng gói release và đo idle `--exit-after 12`.

## EGUI-14. Nốt nhạc chờ đoạn nhạc dạo trong Lyrics, ghi công UI `grapedjuice/ytm-rs` & dọn repo đẩy lên GitHub
- **Chèn đoạn nhạc dạo (`instrumental: true`) cho Lyrics trong `crates/yourust-egui/src/backend.rs`**:
  - Bổ sung `INSTRUMENTAL_GAP_MS` (`5_000 ms`) và `insert_instrumental_breaks` trong `map_lyrics_doc` cho lời đồng bộ (`LineSynced`/`WordSynced`): tự động chèn dòng `instrumental: true` khi câu hát đầu tiên vào sau mốc `5 s` (đoạn intro) hoặc khoảng nghỉ giữa hai câu có kết thúc xác định vượt quá `5 s` (đoạn giang tấu), giúp renderer `karaoke.rs` tự động hiển thị nốt nhạc đổ sóng / 3 dấu chấm chờ theo preset theme.
  - Thêm 5 unit test trong `backend.rs::tests` kiểm tra intro `> 5s`, intro `<= 5s`, interlude `> 5s`, mốc trống kết thúc câu không có `end_ms` và lời `Plain`.
- **Ghi công & dọn cấu trúc Git (`README.md`, `.gitignore`)**:
  - Cập nhật `README.md` bổ sung `yourust-egui` và mục **Ghi công & Nguồn giao diện UI/UX** ghi rõ phần UI/UX của `yourust-egui` được chuyển thể từ dự án mã nguồn mở `grapedjuice/ytm-rs` (giấy phép GPL-3.0).
  - Cập nhật `.gitignore` bỏ qua `/docs/screens/` và 7 skill bên thứ ba trong `.agents/skills/` (chỉ giữ lại các skill `yourust-*` và chặn tuyệt đối `bin/`, `dist/`, `target/`, `*.dll`, `*.exe`, `*.zip`, cookie/secret).
**Kiểm tra**: `cargo fmt --check` (các crate YouRust), `cargo clippy --workspace --exclude yourust-egui --all-targets --offline -- -D warnings`, toàn bộ test workspace (`yourust-lyrics` 36/36, `yourust-platform` 13/13, `yourust-player` 36/36, `yourust-source` 40/40, `yourust-translit` 8/8, `yourust-app` 65/65, `yourust-egui` 611 passed / 10 ignored), build release & đóng gói `dist\yourust-win-x64.zip`, và đẩy lên `origin/main`.

## EGUI-15. Dịch & phiên âm lời bài hát và chuyển đổi thiết bị đầu ra âm thanh trực tiếp trong app
- **Dịch & phiên âm lời bài hát (`yourust-egui/src/translate.rs`, `backend.rs`, `ui/playback.rs`)**:
  - Triển khai `translate::fetch_extras` / `fetch_extras_with`: tính phiên âm offline tức thì qua `yourust_translit` (tiếng Trung pinyin, tiếng Hàn Revised Romanization, tự động phát hiện tiếng Quảng Đông), đồng thời dịch gộp theo lô (~900 ký tự / 24 dòng mỗi request, tự lùi sang từng dòng nếu số dòng lệch) và lấy phiên âm phụ cho ngôn ngữ khác (như Nhật romaji) qua endpoint công khai `translate.googleapis.com` (`client=gtx&dt=t&dt=rm`, không gửi cookie/tài khoản, dừng ngay khi gặp HTTP `429`/`403`).
  - Cache hai tầng trong RAM (tối đa 128 mục) và trên đĩa (`lyrics-translate-cache/`, khớp đúng số dòng hiện tại để tương thích dòng nhạc dạo), nối `Req::LyricsExtras -> Resp::LyricsExtras` trong `backend.rs`, và sửa chốt `extras_asked` trong `ui/playback.rs` để bật `Dịch` sau khi từng kiểm tra `Phiên âm` vẫn gửi yêu cầu dịch bình thường.
  - Thêm 4 unit test mock HTTP offline trong `translate.rs::tests`.
- **Chuyển thiết bị đầu ra âm thanh trong app (`yourust-player`, `yourust-egui/src/audio.rs`)**:
  - Bổ sung `AudioOutputDevice`, `parse_audio_device_list` (lọc `"auto"`, ưu tiên WASAPI trên Windows để tránh trùng OpenAL/SDL), `PlayerConfig::initial_audio_device`, `PlayerCommand::{SetAudioDevice, ListAudioDevices}` và `PlayerHandle::{set_audio_device, list_audio_devices}` trong `yourust-player` (+2 unit test gồm đọc/chuyển thiết bị thật trên `libmpv-2.dll`).
  - Nối `output_devices`, `AudioCmd::ListDevices`, `AudioCmd::SetDestination` và `initial_audio_device` trong `crates/yourust-egui/src/audio.rs` (kèm cập nhật `initial_audio_device: None` tại `yourust-app`).
**Kiểm tra**: `cargo fmt --check`, `cargo clippy --workspace --exclude yourust-egui --all-targets --offline -- -D warnings`, toàn bộ test workspace (`36/36` `yourust-lyrics`, `13/13` `yourust-platform`, `38/38` `yourust-player`, `40/40` `yourust-source`, `8/8` `yourust-translit`, `65/65` `yourust-app`, `615` passed/`10` ignored `yourust-egui`), build release, đóng gói `dist\yourust-win-x64.zip` và đo idle `--exit-after 12`.

## EGUI-16. Tích hợp Discord Rich Presence (1), Last.fm API 2.0 (2) & Bình luận / Credits / Mục phụ YouTube Music (4)
- **Discord Rich Presence (`yourust-platform::discord`, `yourust-egui/src/discord.rs`, `ui/integrations.rs`)**:
  - Mở rộng `DiscordActivity` thêm các trường Listening giàu chi tiết (`activity_type: 2`, `name`, `status_display_type`, `details_url`/`state_url`, `large_image`/`large_text`/`large_url`, `small_image`/`small_text`, tối đa 2 `buttons`) và cập nhật `yourust-app/src/integration.rs` dùng `Box<DiscordActivity>` giữ sạch `clippy`.
  - Hoàn thiện `Card::new` (liên kết dòng, liên kết ảnh bìa, 2 nút bấm), `card_to_activity`, `resolve_client_id` (đọc `YOURUST_DISCORD_CLIENT_ID` / `YTM_DISCORD_CLIENT_ID`, `discord_client_id.txt` hoặc `config.toml`), và luồng nền `Discord` kết nối IPC Windows với cơ chế gộp cập nhật + backoff 15s (+3 test: 1 test `yourust-platform`, 2 test `yourust-egui`).
- **Last.fm API 2.0 (`yourust-egui/src/lastfm.rs`, `yourust-platform::credentials`, `yourust-source::http`)**:
  - Xuất `protect_bytes`/`unprotect_bytes` DPAPI từ `yourust-platform`, sửa `WinHttpTransport::post_json` giữ nguyên `Content-Type` khi caller truyền `application/x-www-form-urlencoded`.
  - Triển khai MD5 thuần RFC 1321, chữ ký `api_sig`, nạp API key/secret qua env/tệp `lastfm_app.json`/build-time XOR, luồng đăng nhập `auth.getToken` + mở trình duyệt + thăm dò `auth.getSession`, lưu phiên mã hóa DPAPI tại `lastfm_session.dpapi`, `track.updateNowPlaying` / `track.scrobble` và tự đăng xuất khi gặp lỗi `9` (+3 test offline `MockHttp`).
- **Mục phụ trợ YouTube Music (`yourust-source`, `yourust-egui/src/backend.rs`)**:
  - Bổ sung `TrackCredit`, `get_comments`, `get_comments_page`, `perform_comment_action` (`/youtubei/v1/next` & `comment/*` WEB), `get_track_credits` (`parse_credits_from_description`), `get_playlists_containing_track` (`/youtubei/v1/playlist/get_add_to_playlist`), nối thêm `Req::ArtistPicture`, `Req::MoreQuickPicks` và mở rộng nhận diện bảng xếp hạng/thịnh hành trong `Req::Explore` (+3 test `MockTransport` trong `yourust-source`).
**Kiểm tra**: `cargo fmt --check`, `cargo clippy --workspace --exclude yourust-egui --all-targets --offline -- -D warnings`, toàn bộ test workspace (`36/36` `yourust-lyrics`, `14/14` `yourust-platform`, `38/38` `yourust-player`, `43/43` `yourust-source`, `8/8` `yourust-translit`, `65/65` `yourust-app`, `620` passed/`10` ignored `yourust-egui`), build release, đóng gói `dist\yourust-win-x64.zip` và đo idle `--exit-after 12`.

## EGUI-17. Tối ưu tài nguyên & giảm RAM cho `yourust-egui` xuống dưới 100 MB (bỏ phân bậc Đầy đủ/Nhẹ/Tắt)
- **Ánh xạ file font hệ thống chỉ-đọc (`Win32 CreateFileMappingW`/`MapViewOfFile`) & quét lười (`crates/yourust-egui/src/theme.rs`, `main.rs`, `Cargo.toml`)**:
  - Thay `std::fs::read` + `Box::leak` ở `theme::map()` và `std::fs::read` ở `theme::scan_fonts()` bằng wrapper RAII `MappedFile` dùng ánh xạ trang ảo chỉ-đọc Windows (`Win32_Security` trên `windows 0.62.2` sẵn có, không thêm crate mới), giúp các tệp font CJK/Emoji/Symbol (~146 MB) không còn bị đọc hết vào Private Heap ngay lúc khởi động.
  - Bỏ `theme::warm_fonts(&ctx)` lúc khởi động; truyền `ctx.request_repaint()` trong `load_choice` để tải lười khi người dùng chọn font hệ thống (+1 test `mapped_file_reads_bytes_rejects_empty_and_unmaps_cleanly`).
- **Giới hạn chiều rộng Font Atlas (`crates/yourust-egui/src/ui/mod.rs`)**:
  - Thêm `cap_max_texture_side` trong `raw_input_hook` để giới hạn `max_texture_side <= 4096` (hạ kích thước atlas từ `16384×32` xuống `4096×32`, giảm 4× RAM atlas khi hiển thị CJK/lyrics) (+1 test `cap_max_texture_side_clamps_above_4096`).
- **Thu gọn cache ảnh/texture & cache phụ (`images.rs`, `backend.rs`, `translate.rs`, `sponsorblock.rs`)**:
  - Hạ `BYTES_BUDGET` (`32 -> 6 MiB`), `TEXTURE_BUDGET` (`64 -> 20 MiB`), `BIG_UNUSED` (`30s -> 15s`), `UNUSED` (`240s -> 90s`).
  - Giới hạn `tokio` blocking pool (`max_blocking_threads(6)`, `thread_keep_alive(15s)`), `track_cache` (`2000 -> 512`), `translate` RAM cache (`128 -> 48`), `sponsorblock` RAM cache (`256 -> 64`).
- **Cấu hình `libmpv2` thuần âm thanh & tiết kiệm thức dậy (`yourust-player/src/{engine.rs,video_decoder.rs,lib.rs}`, `yourust-egui/src/{audio.rs,trim.rs}`, `yourust-app/src/{main.rs,ui.rs}`)**:
  - Bổ sung `PlayerConfig::audio_only` (`vo=null`, `hwdec=no`, `demuxer-max-bytes=4MiB`, `demuxer-max-back-bytes=1MiB`, `demuxer-readahead-secs=15`, tắt script tích hợp thừa `load-stats-overlay`/`load-auto-profiles`/`load-console`) và bật `audio_only: true` trên `yourust-egui` (+1 test `audio_only_config_initializes_mpv_and_plays_wav_to_eof`).
  - Hạ bộ đệm `video_decoder` (`32MiB -> 12MiB`/`2MiB`), dùng `rx.recv_timeout(120ms)` khi luồng `yourust-audio` đang dừng, hạ `trim::AFTER` (`60s -> 15s`) và thêm `trim::maybe_trim_after_startup` (chạy 1 lần ở `t >= 5s`).
**Kiểm tra**: `fmt`, `clippy --exclude yourust-egui -D warnings`, toàn bộ unit test workspace offline (`622` passed/`10` ignored `yourust-egui`, `39/39` `yourust-player`, `36/36` `yourust-lyrics`, `14/14` `yourust-platform`, `43/43` `yourust-source`, `8/8` `yourust-translit`, `65/65` `yourust-app`), build release, đóng gói `dist\yourust-win-x64.zip` và đo trước/sau trên `yourust-egui.exe --exit-after 12`.

## EGUI-18. Tạo bộ cài đặt 1 tệp Windows (`YouRust-Setup-x64.exe`) & đẩy mã nguồn lên `origin/main`
- **Crate cài đặt native không phụ thuộc ngoài (`crates/yourust-setup`)**:
  - `sha256.rs` (SHA-256 + CRC-32 thuần Rust), `zip.rs` (kiểm tra footer `YRSTINST` + giải nén ZIP Store/Deflate qua `miniz_oxide` sẵn có và chặn path traversal), `win.rs` (`MessageBoxW`, `%LOCALAPPDATA%\Programs\YouRust`, shortcut Desktop/Start Menu COM `IShellLinkW`, đăng ký `HKCU\...\Uninstall\YouRust`, tự dọn `Uninstall-YouRust.exe` qua `cmd.exe /C`), và `main.rs` hỗ trợ cài đặt GUI / `--silent` / `--uninstall` và tự khởi chạy `yourust-egui.exe` ngay sau khi cài xong.
- **Script đóng gói (`scripts/build-installer.ps1`)**:
  - Build release `yourust-setup`, đóng gói toàn bộ `yourust-egui.exe`, `libmpv-2.dll`, `WebView2Loader.dll`, `yt-dlp.exe`, `yourust.ico`, `config.example.toml`, `README.txt`, `SHA256SUMS.txt` vào `dist\YouRust-Setup-x64.exe` (kèm `dist\YouRust-Setup-x64.sha256.txt`).
- **Kiểm tra & đồng bộ Git**:
  - `cargo fmt -p yourust-setup -- --check`, `cargo clippy --workspace --exclude yourust-egui --all-targets --offline -- -D warnings`, `cargo test -p yourust-setup --offline` (`6/6`), kiểm chứng E2E cài im lặng -> mở `yourust-egui.exe --exit-after 4` -> gỡ sạch (`DIR_EXISTS_AFTER_UNINSTALL=False`), commit & push sạch mã nguồn/tài liệu `EGUI-15`..`EGUI-18` lên `origin/main`.

## EGUI-19. Làm mờ các mục Cài đặt chưa có backend & tạo bộ cài đặt Windows bằng Inno Setup 7
- **Làm mờ và khóa tương tác các mục Cài đặt chưa nối backend (`crates/yourust-egui/src/ui/{pages.rs,transfer.rs,hotkeys.rs}`)**:
  - Bổ sung `unavailable_note()` / `unavailable_setting()` (disable + `multiply_opacity(0.45)` + tooltip `"Chưa hỗ trợ trong phiên bản này"`), giữ nguyên mọi `SettingsTab::ALL` và tiêu đề section để bảo toàn 100% kiểm tra của `palette::tests::sections_are_in_settings`.
  - Làm mờ các mục chưa nối backend: `pick-up-queue`, `gapless`, `crossfade`, `skip-silence`, `keep-screen-on`, `transpose` (giữ `speed`/`keep-pitch`/`reverb`), `pause-fade`, `high-quality`, `local-network`, `headphone-crossfeed` (giữ `mono`/`balance`), sắp xếp nguồn lời thủ công, `animated-covers`, `show-podcasts`, `restricted-mode`, `pulse-with-the-music`, `visualizer`, `stream-deck`, `ListenBrainz`, `Import/Transfer Spotify`, `close-to-tray`, `Downloads`, phím tắt `Recognize`, `disable-rtss`, `Network` (`backup-stream`/`proxy`) và `Updates` trên dev build.
- **Bộ cài đặt Windows Wizard bằng Inno Setup 7 (`installer/yourust.iss`, `installer/Vietnamese.isl`, `scripts/build-installer.ps1`)**:
  - Bổ sung `installer/Vietnamese.isl` (UTF-8 có BOM, kế thừa `compiler:Default.isl`) và `installer/yourust.iss` (`WizardStyle=modern dynamic`, `Compression=lzma2/max`, hỗ trợ per-user `PrivilegesRequired=lowest`, đóng app tự động khi cài/gỡ, chọn lối tắt Desktop/Start Menu, `unins000.exe`).
  - Cập nhật `scripts/build-installer.ps1` hỗ trợ `-Mode Auto|Inno|Native` (tự nhận `ISCC.exe` của Inno Setup 6/7, giữ `Native` làm dự phòng).
- **Kiểm tra**:
  - `cargo test -p yourust-egui --offline` (`622` passed / `0` failed / `10` ignored), `cargo clippy --workspace --exclude yourust-egui --all-targets --offline -- -D warnings`, `cargo test -p yourust-setup --offline` (`6/6`), build release `yourust-egui.exe` (`21.777.408 bytes`), biên dịch `dist\YouRust-Setup-x64.exe` bằng Inno Setup `7.1.1` (`67.501.352 bytes`), kiểm chứng E2E cài/chạy/gỡ sạch (`INSTALL_EXIT=0`, `APP_EXIT=0`, `UNINSTALL_EXIT=0`, `DIR_EXISTS=False`, `REG_EXISTS=False`).

## EGUI-20. Tính năng tự cập nhật trong ứng dụng (`GitHub Releases` + Inno Setup)
- **Tải tệp dạng luồng không tốn RAM (`crates/yourust-source/src/http.rs`)**:
  - Bổ sung `WinHttpTransport::download_to_file` đọc `Content-Length` và ghi từng khối 64 KiB trực tiếp xuống tệp đích kèm callback tiến trình `%`.
- **Triển khai trình tự cập nhật hoàn chỉnh (`crates/yourust-egui/src/update.rs`)**:
  - Đọc feed `https://api.github.com/repos/vietanh151103/yourust/releases?per_page=10` (hoặc `YTM_UPDATE_FEED` cục bộ khi test offline), hỗ trợ kênh `stable`/`nightly`, so sánh SemVer chính xác (kể cả `-beta` / prerelease), tự bật trên bản cài đặt có `unins000.exe` hoặc `Uninstall-YouRust.exe` (giữ mờ trên dev build).
  - Tải nền `YouRust-Setup-x64.exe` về `<data_dir>/updates/` có báo tiến trình `%`, kiểm tra SHA-256 thuần Rust theo `YouRust-Setup-x64.sha256.txt` (xóa file và báo lỗi nếu sai), lưu ghi chú phát hành, và khi người dùng bấm "Khởi động lại để cập nhật" hoặc đóng app sẽ tự chạy `/SILENT [/CURRENTUSER] /CLOSEAPPLICATIONS /SUPPRESSMSGBOXES /NORESTART /SP- /DIR="<app_dir>"`, dọn tệp tạm và khởi chạy lại `yourust-egui.exe`. Triển khai luôn `start_after_exit`.
- **Kiểm tra**:
  - `cargo fmt -p yourust-source -- --check`, `cargo clippy --workspace --exclude yourust-egui --all-targets --offline -- -D warnings`, `cargo test -p yourust-source --offline` (`43/43`), `cargo test -p yourust-egui --offline` (`628` passed / `0` failed / `10` ignored, +6 unit test offline cho `update::tests`), đóng gói release `yourust-egui.exe` (`21.830.144 bytes`) + `dist\YouRust-Setup-x64.exe` (`67.517.886 bytes`) và kiểm chứng E2E cài -> cập nhật đè tại chỗ -> mở app -> gỡ sạch (`INSTALL_EXIT=0`, `UPDATE_EXIT=0`, `APP_EXIT=0`, `UNINSTALL_EXIT=0`, `DIR_EXISTS=False`, `REG_EXISTS=False`).

## Sau này (không làm nếu chưa được yêu cầu)
Podcast, âm Hán-Việt, Jyutping, tiếng Nhật.
