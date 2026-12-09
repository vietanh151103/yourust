//! Disk cache and per-track manual offset storage for lyrics.

use crate::model::{LyricsDocument, LyricsError, TrackQuery};
use log::warn;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const DEFAULT_LYRICS_TTL_SECS: u64 = 30 * 24 * 3600;

#[derive(Debug, Serialize, Deserialize)]
struct CachedLyricsEntry {
    fetched_at_unix: u64,
    document: LyricsDocument,
}

/// Persistent JSON cache for parsed lyrics and `.offset` user timing adjustments.
#[derive(Debug, Clone)]
pub struct LyricsCache {
    root: PathBuf,
    ttl_secs: u64,
}

impl LyricsCache {
    /// Creates a cache rooted at `root` with a 30-day default TTL.
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            ttl_secs: DEFAULT_LYRICS_TTL_SECS,
        }
    }

    /// Returns the cache directory root path.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Loads cached lyrics for `query` if present and fresh, applying any stored manual offset.
    pub fn get_lyrics(&self, query: &TrackQuery) -> Option<LyricsDocument> {
        let key = query.cache_key();
        let path = self.lyrics_path(&key);
        let raw = fs::read_to_string(&path).ok()?;
        let entry: CachedLyricsEntry = match serde_json::from_str(&raw) {
            Ok(parsed) => parsed,
            Err(err) => {
                warn!(
                    "ignoring corrupt lyrics cache file `{}`: {err}",
                    path.display()
                );
                let _ = fs::remove_file(&path);
                return None;
            }
        };

        let age = unix_now_secs().saturating_sub(entry.fetched_at_unix);
        if age > self.ttl_secs {
            let _ = fs::remove_file(&path);
            return None;
        }

        let mut doc = entry.document;
        if let Some(user_offset) = self.read_offset_by_key(&key) {
            doc.offset_ms = user_offset;
        }
        Some(doc)
    }

    /// Persists `doc` to disk under `query.cache_key()`.
    pub fn put_lyrics(&self, query: &TrackQuery, doc: &LyricsDocument) -> Result<(), LyricsError> {
        fs::create_dir_all(&self.root)?;
        let key = query.cache_key();
        let entry = CachedLyricsEntry {
            fetched_at_unix: unix_now_secs(),
            document: doc.clone(),
        };
        let encoded = serde_json::to_string_pretty(&entry)?;
        write_atomic(&self.lyrics_path(&key), encoded.as_bytes())?;
        Ok(())
    }

    /// Reads the saved manual offset in milliseconds for `query`, if any.
    pub fn get_offset_ms(&self, query: &TrackQuery) -> Option<i64> {
        self.read_offset_by_key(&query.cache_key())
    }

    /// Persists the manual timing offset in milliseconds for `query`.
    pub fn set_offset_ms(&self, query: &TrackQuery, offset_ms: i64) -> Result<(), LyricsError> {
        fs::create_dir_all(&self.root)?;
        let path = self.offset_path(&query.cache_key());
        write_atomic(&path, offset_ms.to_string().as_bytes())?;
        Ok(())
    }

    fn read_offset_by_key(&self, key: &str) -> Option<i64> {
        let raw = fs::read_to_string(self.offset_path(key)).ok()?;
        raw.trim().parse::<i64>().ok()
    }

    fn lyrics_path(&self, key: &str) -> PathBuf {
        self.root.join(format!("{key}.json"))
    }

    fn offset_path(&self, key: &str) -> PathBuf {
        self.root.join(format!("{key}.offset"))
    }
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), std::io::Error> {
    let mut tmp_os = path.as_os_str().to_os_string();
    tmp_os.push(".tmp");
    let tmp_path = PathBuf::from(tmp_os);
    fs::write(&tmp_path, bytes)?;
    if path.exists() {
        let _ = fs::remove_file(path);
    }
    fs::rename(&tmp_path, path)?;
    Ok(())
}

fn unix_now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{LyricFormat, LyricLine};

    #[test]
    fn stores_and_reads_lyrics_with_per_track_offset_override() {
        let tmp_dir = PathBuf::from("target")
            .join("test-tmp")
            .join("lyrics-cache-unit");
        let _ = fs::remove_dir_all(&tmp_dir);
        let cache = LyricsCache::new(tmp_dir.clone());

        let q1 = TrackQuery {
            title: "All The Stars (feat. SZA) [Official Audio]".to_string(),
            artist: "Kendrick Lamar".to_string(),
            album: None,
            duration_secs: Some(232),
            track_id: None,
        };
        let q2 = TrackQuery {
            title: "All The Stars (2023 Remastered)".to_string(),
            artist: "Kendrick Lamar - Topic".to_string(),
            album: None,
            duration_secs: Some(232),
            track_id: None,
        };
        assert_eq!(q1.cache_key(), q2.cache_key());

        let doc = LyricsDocument {
            provider: "lrclib".to_string(),
            format: LyricFormat::LineSynced,
            lines: vec![LyricLine {
                start_ms: 1_000,
                end_ms: Some(4_000),
                text: "Love, let's talk about love".to_string(),
                words: Vec::new(),
                roman: None,
                translation: None,
            }],
            offset_ms: 0,
            matched_title: Some("All the Stars".to_string()),
            matched_artist: Some("Kendrick Lamar".to_string()),
            duration_secs: Some(232),
            language: None,
            attribution: None,
        };

        cache.put_lyrics(&q1, &doc).expect("write cache");
        cache.set_offset_ms(&q1, -400).expect("write offset");

        let loaded = cache.get_lyrics(&q2).expect("read normalized cache hit");
        assert_eq!(loaded.offset_ms, -400);
        assert_eq!(loaded.lines[0].text, "Love, let's talk about love");

        let _ = fs::remove_dir_all(&tmp_dir);
    }
}
