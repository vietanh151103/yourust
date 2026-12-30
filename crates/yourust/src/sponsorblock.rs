//! SponsorBlock segment lookup & overlap normalization for skipping non-music parts.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use serde::Deserialize;
use yourust_source::{DefaultHttpTransport, HttpTransport};

const SPONSORBLOCK_API: &str = "https://sponsor.ajay.app/api/skipSegments";
const CATEGORIES_PARAM: &str = "%5B%22music_offtopic%22%2C%22sponsor%22%2C%22selfpromo%22%2C%22interaction%22%2C%22intro%22%2C%22outro%22%5D";
const MAX_CACHE_ENTRIES: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Segment {
    pub start: f64,
    pub end: f64,
    pub video_duration: f64,
}

impl Segment {
    pub fn fits(&self, duration: f64) -> bool {
        self.video_duration <= 0.0 || (self.video_duration - duration).abs() < 3.0
    }
}

#[derive(Deserialize)]
struct ApiSegment {
    segment: [f64; 2],
    #[serde(default, rename = "videoDuration")]
    video_duration: f64,
}

/// Parses SponsorBlock JSON array, filters invalid ranges, sorts, and merges touching/overlapping segments.
pub fn parse_segments(body: &[u8]) -> Result<Vec<Segment>, String> {
    let raw: Vec<ApiSegment> =
        serde_json::from_slice(body).map_err(|e| format!("sponsorblock json: {e}"))?;
    let mut list: Vec<Segment> = raw
        .into_iter()
        .filter_map(|s| {
            let [start, end] = s.segment;
            if start.is_finite() && end.is_finite() && start >= 0.0 && end > start + 0.5 {
                Some(Segment {
                    start,
                    end,
                    video_duration: if s.video_duration.is_finite() && s.video_duration > 0.0 {
                        s.video_duration
                    } else {
                        0.0
                    },
                })
            } else {
                None
            }
        })
        .collect();
    list.sort_by(|a, b| a.start.total_cmp(&b.start));

    let mut merged: Vec<Segment> = Vec::with_capacity(list.len());
    for seg in list {
        if let Some(last) = merged.last_mut()
            && seg.start <= last.end + 0.25
        {
            last.end = last.end.max(seg.end);
            if last.video_duration <= 0.0 {
                last.video_duration = seg.video_duration;
            }
            continue;
        }
        merged.push(seg);
    }
    Ok(merged)
}

/// Fetches SponsorBlock skip segments using `transport` (`HTTP 404` -> empty list).
pub fn fetch_with<T: HttpTransport>(transport: &T, video_id: &str) -> Result<Vec<Segment>, String> {
    let clean = video_id.trim();
    if clean.is_empty() {
        return Ok(Vec::new());
    }
    let url = format!("{SPONSORBLOCK_API}?videoID={clean}&categories={CATEGORIES_PARAM}");
    let resp = transport.get_bytes(&url, &[]).map_err(|e| e.to_string())?;
    if resp.status == 404 {
        return Ok(Vec::new());
    }
    if !(200..300).contains(&resp.status) {
        return Err(format!("sponsorblock HTTP {}", resp.status));
    }
    parse_segments(&resp.bytes)
}

fn cache() -> &'static Mutex<HashMap<String, Vec<Segment>>> {
    static CACHE: OnceLock<Mutex<HashMap<String, Vec<Segment>>>> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

/// Returns cached or freshly fetched SponsorBlock skip segments for `video_id`.
pub fn fetch(video_id: &str) -> Vec<Segment> {
    let clean = video_id.trim();
    if clean.is_empty() {
        return Vec::new();
    }
    if let Ok(guard) = cache().lock()
        && let Some(hit) = guard.get(clean)
    {
        return hit.clone();
    }
    let transport = DefaultHttpTransport::new();
    match fetch_with(&transport, clean) {
        Ok(segs) => {
            if let Ok(mut guard) = cache().lock() {
                if guard.len() >= MAX_CACHE_ENTRIES {
                    guard.clear();
                }
                guard.insert(clean.to_owned(), segs.clone());
            }
            segs
        }
        Err(e) => {
            log::debug!("sponsorblock fetch failed for {clean}: {e}");
            Vec::new()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use yourust_source::{HttpBytesResponse, HttpResponse, SourceError};

    struct MockHttp {
        status: u16,
        bytes: Vec<u8>,
        seen_url: Mutex<Option<String>>,
    }

    impl HttpTransport for MockHttp {
        fn post_json(
            &self,
            _url: &str,
            _headers: &[(&str, &str)],
            _body: &str,
        ) -> Result<HttpResponse, SourceError> {
            Err(SourceError::Http("unused".into()))
        }

        fn get_bytes(
            &self,
            url: &str,
            _headers: &[(&str, &str)],
        ) -> Result<HttpBytesResponse, SourceError> {
            *self.seen_url.lock().unwrap() = Some(url.to_owned());
            Ok(HttpBytesResponse {
                status: self.status,
                bytes: self.bytes.clone(),
            })
        }
    }

    #[test]
    fn parses_sorts_and_merges_overlapping_segments() {
        let json = br#"[
            {"segment": [180.0, 200.0], "videoDuration": 210.0},
            {"segment": [0.0, 12.0], "videoDuration": 210.0},
            {"segment": [11.8, 18.5], "videoDuration": 210.0},
            {"segment": [50.0, 50.2], "videoDuration": 210.0}
        ]"#;
        let segs = parse_segments(json).expect("parse");
        assert_eq!(segs.len(), 2);
        assert_eq!(segs[0].start, 0.0);
        assert_eq!(segs[0].end, 18.5);
        assert_eq!(segs[1].start, 180.0);
        assert_eq!(segs[1].end, 200.0);
        assert!(segs[0].fits(211.0));
        assert!(!segs[0].fits(180.0));
    }

    #[test]
    fn treats_http_404_as_empty_segments() {
        let mock = MockHttp {
            status: 404,
            bytes: Vec::new(),
            seen_url: Mutex::new(None),
        };
        let segs = fetch_with(&mock, "dQw4w9WgXcQ").expect("404 ok");
        assert!(segs.is_empty());
        let url = mock.seen_url.lock().unwrap().clone().unwrap();
        assert!(url.contains("videoID=dQw4w9WgXcQ"));
        assert!(url.contains("music_offtopic"));
    }
}
