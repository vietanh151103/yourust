---
name: yourust-lyrics
description: Design and implementation rules for YouRust's synchronized lyrics system. Use when working on lyric providers (LRCLIB, QQ Music, NetEase, Kugou, YouTube Music lyrics), the fallback chain, song matching, parsing LRC/TTML/QRC/KRC/YRC, lyric cache, offsets, provider-supplied translations, the lyrics UI layers, or lyric animation presets (tasks T8, T9, T11). Make sure to use it for anything about lyrics, karaoke-style highlighting, or lyric sync.
---

# YouRust: hệ thống lyric

Chi tiết quyết định nằm ở SPEC.md (mục Lyric). Skill này là hướng dẫn thao tác.

## Chuỗi fallback (dừng ở nguồn đầu tiên đạt)
1. Cache đĩa (khóa: hash của tên bài + ca sĩ + độ dài)
2. Lyric từng từ: TTML, QRC, KRC, YRC
3. LRC theo dòng: LRCLIB trước, rồi QQ, NetEase, Kugou
4. Lyric thường không timestamp (YouTube Music nếu có): hiện chữ tĩnh
Mỗi nguồn là một provider sau `trait LyricsProvider`. Ghi log nguồn nào được dùng. Chạy tuần tự, không bắn song song.

## Nguồn không chính thức (QQ, NetEase, Kugou)
Tùy chọn, mặc định TẮT, có công tắc. Tự viết parser; KHÔNG sao chép code của BetterLyrics hay Lyricify (chỉ tham khảo ý tưởng và định dạng; kiểm tra giấy phép nếu muốn dùng gì hơn). Xin phép từng dịch vụ trước khi gọi mạng.

## Khớp đúng bài
- Chuẩn hóa tên: bỏ "(Remastered)", "feat.", "Official Audio", "Live", dấu câu thừa, chuẩn hóa Unicode và khoảng trắng.
- So mờ bằng `strsim` (tên bài và ca sĩ), cộng điểm khi độ dài bài lệch dưới 2-3 giây.
- Bài lệch độ dài nhiều (bản live, remix) thì không nhận trừ khi người dùng chọn.
- Cho chỉnh offset thủ công, nhớ theo bài.
- Viết test với: tên có "feat.", bản Remastered, lệch độ dài, tên ca sĩ khác cách viết (Hàn/Trung/Latin).

## Định dạng
- LRC: `[mm:ss.xx]` mỗi dòng; LRC nâng cao có mốc từng từ.
- TTML: XML có `begin/end` theo dòng và theo từ (span).
- QRC/KRC/YRC: định dạng từng từ của QQ/Kugou/NetEase, có thể cần giải mã. Parser tách riêng khỏi bước tải.
- Mô hình chung trong bộ nhớ: `Line { start, end, words: Vec<Word{start,end,text,roman?}>, translation? }`. Nguồn chỉ có dòng thì `words` rỗng.

## Lời dịch
Chỉ dùng bản CÓ SẴN từ provider. Không có thì không hiện. Không dịch máy, không model offline. Lưu chung file cache với lyric.

## Hiển thị
Tối đa 3 lớp mỗi dòng (gốc, phiên âm, dịch), bật tắt độc lập. Công tắc nhanh: Gốc / Gốc + phiên âm / Gốc + phiên âm + dịch. Phiên âm xem skill `yourust-translit`.

## Hiệu ứng (3 preset)
- Đầy đủ (mặc định): cuộn mượt, dòng đang hát to và sáng, dòng khác mờ theo khoảng cách, tô sáng từng từ nếu có dữ liệu, nền shader.
- Nhẹ: cuộn mượt và đổi độ sáng, nền gradient tĩnh.
- Tắt: chỉ đổi màu dòng hiện tại.
Quy tắc hiệu năng: xem skill `yourust-lightweight-ui`. Chỉ chạy animation 300-500 ms lúc chuyển dòng; tô sáng từng từ giới hạn khoảng 30 fps; đứng yên giữa hai dòng thì không vẽ lại.
