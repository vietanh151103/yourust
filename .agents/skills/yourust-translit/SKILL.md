---
name: yourust-translit
description: Rules and test cases for YouRust's transliteration (phiên âm) of Chinese lyrics to pinyin and Korean lyrics to Revised Romanization. Use when working on the translit crate (task T10), script detection, pinyin with word segmentation and polyphonic characters, Korean sound-change rules (liaison, nasalization, aspiration), mapping romanization back to words for synced highlighting, or when asked about romanization, pinyin, or converting non-Latin lyrics to Latin. Make sure to use it for any non-Latin script lyric display.
---

# YouRust: phiên âm tiếng Trung và tiếng Hàn

Phạm vi: CHỈ tiếng Trung và tiếng Hàn. Tiếng Nhật, Jyutping, Hán-Việt là việc sau. Chữ viết khác dùng bộ chuyển chung nhỏ làm dự phòng (`any_ascii` hoặc `deunicode`), không đầu tư. Ưu tiên phiên âm CÓ SẴN từ provider; chỉ tự chuyển khi không có. Chuyển một lần cho cả bài, cache cùng file lyric.

## Nhận diện chữ viết (theo từng dòng, bằng dải Unicode)
- Có Hangul → tiếng Hàn.
- Có chữ Hán và không có kana → tiếng Trung. Có kana → tiếng Nhật (ngoài phạm vi: để nguyên hoặc dùng dự phòng).
- Bài tiếng Quảng Đông (nhận từ tag ngôn ngữ của provider): TẮT pinyin, đừng hiện pinyin sai.

## Tiếng Trung → pinyin
- Pinyin có dấu thanh (nǐ hǎo), không dùng số.
- **Tách từ trước khi tra** (ví dụ `jieba-rs`), rồi tra từng từ để xử lý chữ đa âm; viết phiên âm theo từ, cách nhau bởi khoảng trắng; giữ nguyên dấu câu.
- Hỗ trợ giản thể và phồn thể.
- Không áp dụng biến điệu (不 giữ bù, 一 giữ yī) để đơn giản; ghi quyết định này vào PROGRESS.md.
- Mỗi chữ Hán ứng một âm tiết nên gán mốc thời gian từng chữ cho đồng bộ từng từ rất đơn giản.

Test chữ đa âm (kỳ vọng):
| Câu | Pinyin |
|---|---|
| 银行 | yínháng |
| 行走 | xíngzǒu |
| 长城 | chángchéng |
| 长大 | zhǎngdà |
| 重庆 | chóngqìng |
| 重要 | zhòngyào |
| 音乐 | yīnyuè |
| 快乐 | kuàilè |
| 还是 | háishi |

Nếu thư viện cho kết quả khác kỳ vọng, ghi rõ chỗ sai vào báo cáo thay vì sửa tay chồng chéo (tính vào giới hạn 3 lần).

## Tiếng Hàn → Revised Romanization, CÓ biến âm
Mục tiêu là cách đọc thực tế, không phải phiên âm từng chữ cái. Áp dụng biến âm trước khi chuyển. Các quy tắc chính:
- Nối âm: phụ âm cuối + nguyên âm (ㅇ câm) → phụ âm sang khối sau.
- Mũi hóa: ㄱ/ㄷ/ㅂ cuối + ㄴ/ㅁ → ㅇ/ㄴ/ㅁ.
- ㄹ: giữa hai nguyên âm là r; ở cuối hoặc trước phụ âm là l; ㄴ+ㄹ → ll.
- ㅎ: ㅎ + nguyên âm thì ㅎ câm; ㅎ gộp với ㄱ/ㄷ/ㅂ/ㅈ thành âm bật hơi.
- Âm cuối rút về 7 âm đại diện khi không nối âm.
- Khẩu cái hóa: ㄷ/ㅌ + 이 → j/ch.
- RR không đánh dấu âm căng (학교 → hakgyo).

Test (kỳ vọng):
| Hangul | RR |
|---|---|
| 한국어 | hangugeo |
| 음악 | eumak |
| 국물 | gungmul |
| 신라 | silla |
| 좋다 | jota |
| 좋아 | joa |
| 같이 | gachi |
| 꽃이 | kkochi |
| 있어 | isseo |
| 사랑해 | saranghae |
| 넣어 | neoeo |

## Gán phiên âm về từng khối chữ (cho đồng bộ từng từ)
Biến âm làm phụ âm cuối nhảy sang khối sau (음악 → eu-mak). Cách làm: tính phiên âm cho cả cụm từ sau khi đã áp dụng biến âm, rồi tách ra theo từng khối Hangul và gán về đúng khối để tô sáng khớp thời gian. Viết test cho các ca có nối âm.

## Hiển thị
Dòng phiên âm nhỏ hơn và mờ hơn dòng gốc, nằm giữa dòng gốc và lời dịch. Mặc định chỉ bật phiên âm cho bài không dùng chữ Latin.
