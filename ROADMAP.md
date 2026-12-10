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
Trait `MusicSource` + triển khai: tìm kiếm, thông tin bài, ảnh bìa, album, nghệ sĩ. Cache metadata trên đĩa. Giới hạn tần suất request.
Kiểm tra: tìm kiếm trả kết quả đúng; gọi lại cùng truy vấn thì lấy từ cache.

## T4. Khung giao diện
Cửa sổ iced: sidebar, thanh player dưới, trang tìm kiếm với danh sách kết quả, bấm để phát. Tải thumbnail nhỏ, cache.
Kiểm tra: đo RAM và CPU khi idle và khi phát. Báo cáo có đạt mục tiêu nhẹ không; nếu không thì đề xuất phương án (không tự đổi).

## T5. Hoàn thiện đăng nhập
Nâng phần đăng nhập thử nghiệm ở T0 thành tính năng hoàn chỉnh: màn hình đăng nhập trong app, hiển thị tài khoản đang dùng, tự phát hiện cookie hết hạn và mời đăng nhập lại, đăng xuất xóa sạch cookie và file tạm, phương án dự phòng dán cookie thủ công. Đổi tài khoản không cần khởi động lại.
Kiểm tra: sau đăng nhập không còn tiến trình WebView2; đăng xuất xóa hết khỏi Credential Manager và ổ đĩa; hết hạn cookie thì app xử lý nhẹ nhàng, không treo. **Xin phép trước khi chạy đăng nhập thật.**

## T6. Thư viện và phát liên tục
Trang chủ và đề xuất, thư viện, playlist, bài đã thích (like/unlike), lịch sử, radio, hàng chờ, tự phát bài tiếp, trang nghệ sĩ và album.
Kiểm tra: từng màn hình hoạt động với tài khoản thật; request có cache và giới hạn tần suất.

## T7. Trang "Đang phát" và nền động
Ảnh bìa lớn, lấy màu chủ đạo, nền gradient mờ đổi mượt khi đổi bài, chuyển cảnh. Vẽ lại chỉ khi cần.
Kiểm tra: CPU gần 0% khi bài đang phát và không có animation.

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
Profile RAM và kích thước, tối ưu điểm nóng, kiểm tra rò rỉ, tự cập nhật yt-dlp (xin phép), tạo bản đóng gói chạy được trên máy sạch.
Kiểm tra: báo cáo số đo cuối so với mục tiêu trong SPEC.

## Nâng cấp sau T13 (U1–U6)

## U1. Nâng cấp UI/UX Apple Music + Liquid Glass & Ảnh bìa sắc nét (HiDPI)
Làm mới toàn bộ giao diện theo phong cách Apple Music kết hợp Liquid Glass (sidebar kính nổi, player dock nổi, lưới card album/playlist ngang, hero header chi tiết, slider & nút capsule), nâng cấp pipeline ảnh bìa & thumbnail lên độ phân giải HiDPI (`256px` / `720px`) với cắt vuông chuẩn + lọc `Lanczos3`.
Kiểm tra: `fmt`, `clippy`, `test`, `build --release`, đo idle CPU giữ gần 0% và ảnh hiển thị sắc nét.

## U2. Tăng tốc phát nhạc tức thì như web
Giảm mạnh thời gian chờ từ lúc bấm phát đến lúc nhạc cất tiếng (~8s xuống ~1-2s): giải URL stream song song + tái sử dụng cookie / InnerTube stream extraction hoặc pre-resolve + prefetch bài kế tiếp trong hàng chờ.
Kiểm tra: đo thời gian bấm phát -> âm thanh bắt đầu thật.

## U3. Chuyển Bài hát ↔ Video như YouTube Music
Thêm nút chuyển qua lại mượt giữa **Bài hát (Audio)** và **Video** dùng cửa sổ video `libmpv` riêng đồng bộ thời gian phát, hỗ trợ giải mã phần cứng GPU và giữ nguyên hàng chờ/lyric.
Kiểm tra: chuyển Bài hát ↔ Video không mất vị trí phát và giải phóng tài nguyên video sạch khi quay lại Audio hoặc đóng app.

## U4. Xóa sạch ô vuông (`Shaping::Advanced` + Icon Vector), Ảnh bìa không mờ & Hiệu ứng Lyrics LineSynced
- Bắt buộc toàn bộ chữ UI & lyrics (kể cả dòng chưa focus, tiếng Việt có dấu, Hàn, Trung, Nhật) dùng `Shaping::Advanced` để Windows tự fallback font hệ thống, triệt tiêu hoàn toàn ô vuông `□`.
- Thay toàn bộ ký tự Unicode dễ lỗi thành bộ icon vector SDF khử răng cưa (`icons.rs`) trong sidebar, dock, Đang phát, Mini player và nút hành động.
- Sửa lỗi URL `i.ytimg.com` có `?sqp=...` và viền đen letterbox 4:3 để lấy ảnh bìa/thumbnail gốc độ phân giải cao (`maxresdefault` / `sddefault` / `512px`–`1080px`).
- Nâng cấp hiệu ứng lyrics Apple Music (karaoke quét mượt từng chữ, thanh sáng bên trái, thu phóng tiêu điểm `260 ms`, căn giữa mượt theo tiến trình) cho cả `LineSynced` (LRCLIB) lẫn `WordSynced`.
Kiểm tra: `fmt`, `clippy`, `test`, `build --release`, đóng gói ZIP và smoke check idle CPU/RAM.

## U5. Phát nhạc tức thì như web bằng InnerTube `/youtubei/v1/player` trực tiếp
Bổ sung đường giải mã stream trực tiếp qua WinHTTP InnerTube (`/youtubei/v1/player` với Android/iOS client JSON + fallback `yt-dlp`) để giảm độ trễ bấm phát cold miss từ `~4 s` xuống `~0.6–1.2 s` như web mà không cần chờ PyInstaller `yt-dlp`.
Kiểm tra: đo trực tiếp cold miss vs prefetched trên YouTube Music.

## U6. Đổi sang Music Video chính thức (`OMV` Counterpart) như YouTube Music
Dùng InnerTube `/youtubei/v1/next` (`counterpartRenderer`) ánh xạ qua lại giữa Audio Track (`ATV`) và Official Music Video (`OMV`) của cùng bài hát khi bấm chuyển **Bài hát ↔ Video**, đồng bộ lại vị trí phát và lyric.
Kiểm tra: test parse `counterpartRenderer` và kiểm chứng chuyển đổi Audio ID ↔ MV ID thật.

## U7. Tối ưu tốc độ phát <1s (`VISIONOS` HLS + WinHTTP keep-alive), Ảnh bìa sắc nét, Sửa thiếu tác giả tìm kiếm & Nguồn lyric Unison (`TTML`)
- Bổ sung client InnerTube `VISIONOS` (`hlsManifestUrl` + cache `visitorData`), tái sử dụng session `WinHttpOpen` để giữ kết nối keep-alive, và tinh chỉnh tham số mở stream nhanh cho `libmpv`.
- Mở khóa tốc độ tải ảnh qua CDN riêng, thêm `hq720.jpg` + `-l95` cho Google artwork, đồng bộ cỡ texture vừa khung (`200px`/`720px`) kèm unsharp nhẹ khi thu nhỏ.
- Kế thừa nghệ sĩ từ `musicCardShelfRenderer` và hoàn thiện trích `flexColumns` để kết quả tìm kiếm không bị thiếu tác giả.
- Bổ sung `UnisonProvider` (lấy TTML đồng bộ từng từ qua `videoId` trên `unison.betterlyrics.org`) đứng đầu chuỗi provider kèm hiển thị ghi nguồn (attribution).
Kiểm tra: `fmt`, `clippy`, `test`, đo thật độ trễ phát lạnh `VISIONOS_HLS` & tìm kiếm `--search "Son Tung MTP"` (không tự gọi mạng tới Unison nếu chưa xin phép).

## U8. Chuyển nguồn lời thủ công và popup tùy chỉnh lời gọn
- Hỗ trợ chọn đích danh nguồn lời trong `LyricsService::fetch_from_provider` (`Unison`, `LRCLIB`, `YouTube`, hoặc `QQ`/`NetEase`/`Kugou` khi bật `Nguồn mở rộng`) và cờ CLI `--lyrics-provider <name>` (bỏ `Genius` vì không hỗ trợ đồng bộ thời gian thực).
- Gom toàn bộ 4 nhóm điều khiển lời bài hát (**Nguồn lời**, **Chế độ hiển thị**, **Hiệu ứng**, **Độ lệch thời gian**) vào 1 popup kính mờ (`Tùy chỉnh`) để khung lời sạch và gọn hơn.
Kiểm tra: `fmt`, `clippy`, `test`, `build --release`, đóng gói ZIP và đo thật `--lyrics-test` tới `unison.betterlyrics.org` + `--lyrics-provider lrclib`.

## U9. Tìm kiếm khi gõ, đủ thời lượng bài hát và menu chuột phải bài hát
- Bổ sung tìm kiếm tức thì theo thời gian thực khi gõ (debounce `380 ms` từ 2 ký tự trở lên, hủy kết quả cũ theo số thứ tự `seq` để không nhảy giật).
- Khắc phục thiếu thời lượng ở kết quả tìm kiếm bằng cách quét đầy đủ `flexColumns[1..]` bất kể đã có tên ca sĩ, `fixedColumns`, `thumbnailOverlays`, card 2 hàng và nhãn `accessibility` (`giờ`/`phút`/`giây`, `hour`/`minute`/`second`).
- Thêm `PlayerHandle::insert_next` trong `yourust-player` và menu ngữ cảnh chuột phải (`TrackContextMenu`: **Phát ngay**, **Phát tiếp theo**, **Thêm vào danh sách chờ**, **Bắt đầu Đài phát (Radio)**, **Thích / Bỏ thích**, **Chuyển tới Nghệ sĩ**, **Chuyển tới Album**, **Sao chép liên kết**) kèm vị trí con trỏ lock-free `AtomicU64` (`0%` CPU thừa khi di chuột).
Kiểm tra: `fmt`, `clippy`, `test`, `build --release`, đóng gói ZIP và chạy thật `--search "Son Tung MTP"`.

## U10. Thời lượng bài hát đầy đủ khi tìm kiếm, biên dịch theme Appletify & animation mượt
- Bổ sung pha làm giàu tìm kiếm lọc tab `Songs` (`SONGS_SEARCH_PARAMS = "EgWKAQIIAWoKEAkQChAFEAMQBA=="`, `search_enrich_limiter`) trong `yourust-source` (`ytm.rs`) để mọi bài hát kết quả tìm kiếm đều có thời lượng, album và ảnh vuông đầy đủ.
- Biên dịch bộ thiết kế **Appletify** (`#FF375F`, `#FA586A`, `#D60017`, nền `#1F1F1F`, sidebar `#141414`, dock capsule `rgb(38, 38, 40)`, sọc zebra bảng bài hát, hỗ trợ Sáng/Tối) sang Rust gốc tại `theme_glass.rs` và `icons.rs` (`IconKind::MoreDots` `•••`).
- Thêm hiệu ứng chuyển trang/chi tiết (`section_slide_offset` `220 ms`), nhịp nảy nút Play/Pause kiểu Appletify (`play_pulse_icon_size` `190 ms`) và 3 thanh sóng nhạc `#FF375F` (`view_eq_bars` ~15 fps khi đang phát); toàn bộ animation tự tắt hoàn toàn khi đứng yên, tạm dừng, mất tiêu điểm hoặc thu nhỏ.
Kiểm tra: `fmt`, `clippy`, `test`, `build --release`, đóng gói ZIP, chạy thật `--search "Son Tung MTP"` và đo idle CPU/RAM.

## U11: Tinh chỉnh layout Appletify / Apple Music 3 cột edge-to-edge
Mục tiêu: chỉnh sửa bố cục tổng thể của YouRust cho khớp ảnh tham chiếu Appletify / macOS Apple Music:
1. Thanh Transport Bar trên cùng (`56 px`) gồm điều khiển phát nhạc bên trái (`Prev`, `Play/Pause`, `Next`, `Repeat`, `Like`), cụm pill LCD ở giữa (ảnh bìa `40x40`, tên bài/ca sĩ, thanh tua tích hợp) và cụm bên phải (`Volume`, nút Lyrics, chuyển Video OMV, đóng/mở Right Drawer, Mini Player).
2. Cột Sidebar trái sát mép (`220 px`) tích hợp ô tìm kiếm trực tiếp phía trên, danh sách mục điều hướng và thẻ tài khoản phía dưới.
3. Vùng trung tâm hiển thị trang nội dung chính hoặc chuyển toàn bộ sang nền shader karaoke lyrics động khi bật `now_playing_open`.
4. Cột Right Drawer thu gọn được bên phải (`276 px`) với tab chuyển `Tiếp theo | Lời bài hát`.
Kiểm tra: `fmt`, `clippy`, `test`, `build --release`, đóng gói ZIP và đo idle CPU/RAM thực tế.

## U12: Phóng to icon, tinh gọn cột 1/cột 3 & gợi ý Tiếp theo chuẩn YouTube Music
Mục tiêu: hoàn thiện trải nghiệm theo góp ý dùng thử U11:
1. Tăng nhẹ kích thước các icon ở sidebar (`24`/`19 px`), top transport bar (`21`/`18`/`17.5`/`17`/`16 px`, kèm `max_width(380)` co giãn cho cụm LCD), bảng bài hát (`MoreDots` `17 px`), drawer phải (`16 px`), trang chi tiết (`15 px`), lớp phủ Đang phát (`15 px`) và mini player (`17`/`16 px`).
2. Cột 1 (`view_sidebar`): bỏ mục điều hướng `Hàng chờ` (`Queue`) và bỏ ô `text_input` tìm kiếm dưới icon/tên app.
3. Cột 3 (`view_right_drawer`): bỏ hoàn toàn tab `Lời bài hát`, giữ giao diện `Tiếp theo` chuyên biệt kèm nút bật/tắt `Tự phát`.
4. Gợi ý Tiếp theo: khi chọn phát từ Tìm kiếm, Khám phá hoặc Lịch sử, phát ngay bài đã chọn (`PlayTrackWithUpNext`) và nạp bất đồng bộ các bài gợi ý tiếp theo từ YouTube Music (`get_radio_queue` / `RDAMVM` + fallback `RD` mix, bỏ qua `counterpart` trong wrapper để tránh trùng bài) vào cột `Tiếp theo`.
Kiểm tra: `fmt`, `clippy`, `test`, `build --release`, đóng gói ZIP và đo idle CPU/RAM thực tế.

## U13: Lyrics & Mini Player chuẩn Better Lyrics, Dock nổi, sửa điều hướng cột 1 & Font hiện đại
Mục tiêu: nâng cấp theo góp ý dùng thử U12 và 3 ảnh tham chiếu Better Lyrics:
1. Bấm bất kỳ nút điều hướng/tìm kiếm nào ở cột 1 khi đang mở Lyrics (`now_playing_open`) sẽ đóng ngay Lyrics và chuyển sang trang vừa chọn (`close_now_playing_immediate`).
2. Bỏ hẳn phần ảnh bìa/tên bài/ca sĩ/album và nút thu gọn trên đầu trang Lyrics toàn vùng (`view_now_playing_overlay`).
3. Nâng cấp giao diện Lyrics theo Better Lyrics (chữ karaoke đậm cỡ lớn `24..30 px`, bỏ khung nền/vạch đỏ ở dòng đang phát, dòng chờ mờ dịu `0.50/0.34/0.20`), thay nút "Tùy chỉnh" bằng **dock điều khiển nổi góc dưới phải** (`< Nguồn >` kèm menu nguồn bật lên | `A/a`/`Dịch` | đồng hồ `- 0.0s +` | `Sliders` | `Mini`).
4. Nâng cấp Mini Player (`580x270`) kiểu Better Lyrics PiP: nền gradient theo ảnh bìa (tĩnh để không tốn CPU), bên trái ảnh `164x164` + thanh tua + giờ + nút `Prev/Play/Next`, bên phải tên bài đậm + ca sĩ/album + nút mở rộng + 3 dòng lời karaoke trực tiếp.
5. Thay font mặc định sang `Segoe UI Variable` và thêm lựa chọn 6 font hiện đại (`UiFont`: `Segoe UI Variable`, `Bahnschrift`, `Segoe UI`, `Calibri`, `Georgia`, `Consolas`) đổi trực tiếp toàn giao diện + lưu vào `config.toml` (trong popover Tùy chỉnh Lyrics và nút gọn ở Sidebar).
Kiểm tra: `fmt`, `clippy`, `test`, `build --release`, đóng gói ZIP và đo idle CPU/RAM thực tế.

## U14: Bổ sung nguồn Better Lyrics & BiniLyrics cạnh LRCLIB
Mục tiêu: bổ sung đủ 2 nguồn lời đồng bộ từng từ phổ biến của hệ sinh thái Better Lyrics cùng **LRCLIB**, **Unison** và **YouTube Music**:
1. Thêm `BetterLyricsProvider` (`https://lyrics-api.boidu.dev/getLyrics`, hỗ trợ TTML/LRC/JSON flat & wrapped, fallback chuẩn hóa tên bài/ca sĩ, RateGate 500 ms, dừng ngay trên HTTP 429) và `BiniLyricsProvider` (`https://lyrics-api.binimum.org/getLyrics`, hỗ trợ JSON/TTML và theo liên kết `ttmlUrl`) vào `yourust-lyrics` (`lib.rs`, `service.rs`).
2. Nối `Better Lyrics` (`betterlyrics`) và `BiniLyrics` (`binilyrics`) vào chuỗi nguồn chính thức trong `LyricsService::with_default_providers_and_plain` và menu/chu trình chuyển nguồn trong dock nổi (`ui.rs`), giữ nguyên `LRCLIB` (`lrclib`).
Kiểm tra: `fmt`, `clippy`, `test` offline với HTTP mock (`154/154`), `build --release`, đóng gói ZIP, đo idle CPU/RAM và xin phép trước khi gọi thử mạng thật tới `lyrics-api.boidu.dev` / `lyrics-api.binimum.org`.

## U15: Kiểm thử mạng thật Better Lyrics / BiniLyrics / LRCLIB & hiệu ứng chuyển tiếp shading cho lyrics
Mục tiêu: xác nhận 3 nguồn lời qua mạng thật, sửa schema thực tế của BiniLyrics (`?title=...&artist=...` -> `results[].lyricsUrl` tới `lrc.red`) và thêm hiệu ứng chuyển tiếp shading mượt cho lời bài hát:
1. Sửa `BiniLyricsProvider` (`crates/yourust-lyrics/src/binilyrics.rs`) theo schema API thật (`https://lyrics-api.binimum.org/?title=...&artist=...` + chấm điểm `score_candidate` ưu tiên `timing_type=word` + tải `.ttml` từ `lyricsUrl`).
2. Thêm hiệu ứng chuyển tiếp shading cho lyrics (`theme_glass.rs`, `ui.rs`): dải shading làm mờ mép trên/dưới (`lyrics_edge_shade_style`), cross-fade kích thước & độ mờ cả dòng đang vào lẫn dòng vừa rời (`prev_active_lyric_line`), và tô màu mượt từng từ theo hàm smoothstep kèm pre-glow dẫn sang từ kế tiếp.
Kiểm tra: `fmt`, `clippy`, `test` offline (`155/155`), `build --release`, đóng gói ZIP, chạy `--lyrics-test` thật cho cả `betterlyrics`, `binilyrics` và `lrclib`, cùng đo idle GUI.

## U16: Căn chỉnh Lyrics sát viền cột 2 & Nâng cấp animation hiện đại
Mục tiêu: căn lề khung lyrics khớp sát biên cột 2 và nâng cấp toàn bộ chuyển động app mượt theo chuẩn hiện đại:
1. Loại bỏ padding bao ngoài & giới hạn `max_width(820)` để `scrollable(list)`, thanh cuộn và dải shading mép trên/dưới (`edge_shades`) trải sát 4 cạnh cột 2 (`24 px` padding nội bộ, dock nổi & popup canh lề `16 px`/`64 px`).
2. Nâng cấp hệ thống animation (`ui.rs`): bổ sung `ease_out_quint`, `ease_out_expo`, lực bật lò xo giảm chấn cho `play_pulse_icon_size`, sóng EQ harmonic kép (`view_eq_bars`), trượt đóng/mở cột phải mượt `DRAWER_TRANSITION_SECS = 0.26` (`drawer_anim_start` + `right_drawer_width`), cross-fade lớp phủ `view_now_playing_overlay` trên nền nội dung chính và nhịp tick 3 tầng thích ứng (`16 ms` 60 fps cho micro-animation, `33 ms` khi tô lời, `66 ms` cho EQ, `0` tick khi idle).
Kiểm tra: `fmt`, `clippy`, `test` offline (`156/156`), `build --release`, đóng gói ZIP (`dist/yourust-win-x64.zip`) và đo idle GUI trên `dist/yourust-win-x64/yourust.exe`.

## U17: Thiết kế lại giao diện cảm hứng Apple Music Sequoia / Cider 2 / Tidal
Mục tiêu: làm mới toàn diện ngôn ngữ thiết kế theo chiều sâu Obsidian + pha màu theo ảnh bìa + typography biên tập sắc nét (hỗ trợ cả Sáng/Tối) nhưng vẫn giữ nguyên 0% idle GPU shader và mọi lựa chọn bố cục trước đây của chủ dự án:
1. Mở rộng `theme_glass.rs`: tinh chỉnh các bề mặt Obsidian (`apple_sidebar_flat_style`, `apple_topbar_style`, `apple_right_drawer_style`, `apple_lcd_pill_style`), chuyển active nav sang kính mờ viền đỏ (`nav_pill_style`), thêm `dynamic_workspace_backdrop_style`, `dynamic_hero_style`, `play_circle_btn_style`, `brand_badge_style`, `segmented_tray_style`, `now_playing_mini_card_style`, `skeleton_block_style`, `empty_state_card_style` và `eyebrow_badge_style`.
2. Tái thiết kế các màn hình trong `ui.rs`: nút chuyển nóng Sáng/Tối (`ToggleThemeMode` lưu `config.toml`), logo badge ở sidebar, top bar với nút Play tròn tương phản cao + LCD pill rộng `460 px`, header bảng bài hát (`view_track_table_header`), kệ Nghệ sĩ chân dung (`view_artist_shelf`) & kệ Album/Playlist `164 px`, khung xương tải (`view_loading_skeleton`) + hộp trạng thái rỗng (`view_empty_state_card`), hero động cho Album/Nghệ sĩ/Playlist và thẻ "ĐANG PHÁT" ghim ở đầu cột phải (`view_right_drawer`).
Kiểm tra: `fmt`, `clippy`, `test` offline (`157/157`), `build --release`, đóng gói `dist/yourust-win-x64.zip` và đo idle GUI trên `dist/yourust-win-x64/yourust.exe`.

## U18: Đồng bộ design-tokens.json (Flat mặc định + Kính mờ opt-in), Windows Reduced Motion, nút Icon & mục Cài đặt riêng
Mục tiêu: chốt `design-tokens.json` làm nguồn sự thật duy nhất (từ gợi ý `ui-ux-pro-max`), đưa chế độ bề mặt phẳng nhẹ làm mặc định, đọc cờ giảm chuyển động Windows, ưu tiên icon cho nút thao tác và gom toàn bộ cài đặt vào mục Cài đặt riêng:
1. Cập nhật `.agents/skills/yourust-ui-design/references/design-tokens.json` (`accentDefault`: `#FF375F` dark / `#D60017` light, `onAccent`, `onDanger`, `focusRing`, `typography.numeric.tabularFixedWidthSlots`, `elevation.surfaceStyle.default = "flat"`) và `review-checklist.md` (Focus Not Obscured + chế độ phẳng mặc định).
2. Thêm `SurfaceStyle` (`Flat` mặc định / `Glass` tùy chọn) trong `config.rs`, 5 icon SDF (`Settings`, `Refresh`, `Close`, `Sun`, `Moon`) trong `icons.rs`, đồng bộ `theme_glass.rs` với test tương phản WCAG AA (`token_contrast_meets_wcag_aa_in_both_themes`), bổ sung `SPI_GETCLIENTAREAANIMATION` (`is_windows_reduced_motion`), trang `Cài đặt` phân loại 5 nhóm (`NavSection::Settings`) và chuyển các nút Làm mới / Tìm / Quay lại / Phát hero / Tự phát / Đóng sang ưu tiên icon trong `ui.rs`.
Kiểm tra: `fmt`, `clippy`, `test` offline (`160/160`), `build --release`, đóng gói `dist/yourust-win-x64.zip` và đo idle GUI trên `dist/yourust-win-x64/yourust.exe`.

## Sau này (không làm nếu chưa được yêu cầu)
Podcast, âm Hán-Việt, Jyutping, tiếng Nhật.
