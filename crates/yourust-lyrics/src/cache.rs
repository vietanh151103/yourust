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

    /// Persists `doc` to disk under `query.cache_key()` and its per-provider cache slot.
    pub fn put_lyrics(&self, query: &TrackQuery, doc: &LyricsDocument) -> Result<(), LyricsError> {
        fs::create_dir_all(&self.root)?;
        let key = query.cache_key();
        let entry = CachedLyricsEntry {
            fetched_at_unix: unix_now_secs(),
            document: doc.clone(),
        };
        let encoded = serde_json::to_string_pretty(&entry)?;
        write_atomic(&self.lyrics_path(&key), encoded.as_bytes())?;
        let tag = safe_provider_tag(&doc.provider);
        if !tag.is_empty() {
            write_atomic(&self.lyrics_provider_path(&key, &tag), encoded.as_bytes())?;
        }
        Ok(())
    }

    /// Persists `doc` only under the provider-specific cache slot `{key}_{provider}.json`.
    pub fn put_lyrics_for_provider(
        &self,
        query: &TrackQuery,
        provider: &str,
        doc: &LyricsDocument,
    ) -> Result<(), LyricsError> {
        let tag = safe_provider_tag(provider);
        if tag.is_empty() {
            return self.put_lyrics(query, doc);
        }
        fs::create_dir_all(&self.root)?;
        let key = query.cache_key();
        let entry = CachedLyricsEntry {
            fetched_at_unix: unix_now_secs(),
            document: doc.clone(),
        };
        let encoded = serde_json::to_string_pretty(&entry)?;
        write_atomic(&self.lyrics_provider_path(&key, &tag), encoded.as_bytes())?;
        Ok(())
    }

    /// Loads a cached lyric document for a specific `provider`, if fresh.
    pub fn get_lyrics_for_provider(
        &self,
        query: &TrackQuery,
        provider: &str,
    ) -> Option<LyricsDocument> {
        let key = query.cache_key();
        let tag = safe_provider_tag(provider);
        if !tag.is_empty() {
            if let Some(doc) = self.read_lyrics_file(&self.lyrics_provider_path(&key, &tag), &key) {
                return Some(doc);
            }
        }
        self.get_lyrics(query)
            .filter(|doc| doc.provider.eq_ignore_ascii_case(provider.trim()))
    }

    /// Collects the primary cached document plus all fresh per-provider cached documents for `query`.
    pub fn get_all_cached_lyrics(&self, query: &TrackQuery) -> Vec<LyricsDocument> {
        let key = query.cache_key();
        let prefix = format!("{key}_");
        let mut docs: Vec<LyricsDocument> = Vec::new();
        let mut seen: Vec<String> = Vec::new();

        if let Some(primary) = self.get_lyrics(query) {
            seen.push(primary.provider.to_ascii_lowercase());
            docs.push(primary);
        }

        if let Ok(entries) = fs::read_dir(&self.root) {
            let mut paths: Vec<PathBuf> = entries
                .flatten()
                .map(|e| e.path())
                .filter(|p| {
                    p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|name| name.starts_with(&prefix) && name.ends_with(".json"))
                })
                .collect();
            paths.sort();

            for path in paths {
                if let Some(doc) = self.read_lyrics_file(&path, &key) {
                    let lower = doc.provider.to_ascii_lowercase();
                    if !seen.iter().any(|s| s == &lower) {
                        seen.push(lower);
                        docs.push(doc);
                    }
                }
            }
        }

        docs
    }

    /// Removes cached per-provider and matching primary entries for `provider`.
    pub fn purge_provider_entries(&self, provider: &str) {
        let tag = safe_provider_tag(provider);
        if tag.is_empty() {
            return;
        }
        let suffix = format!("_{tag}.json");
        let Ok(entries) = fs::read_dir(&self.root) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let is_primary_match = name.ends_with(".json")
                && !name.contains('_')
                && fs::read_to_string(&path)
                    .ok()
                    .and_then(|raw| serde_json::from_str::<CachedLyricsEntry>(&raw).ok())
                    .is_some_and(|e| e.document.provider.eq_ignore_ascii_case(provider.trim()));
            if name.ends_with(&suffix) || is_primary_match {
                let _ = fs::remove_file(&path);
            }
        }
    }

    fn read_lyrics_file(&self, path: &Path, key: &str) -> Option<LyricsDocument> {
        let raw = fs::read_to_string(path).ok()?;
        let entry: CachedLyricsEntry = match serde_json::from_str(&raw) {
            Ok(parsed) => parsed,
            Err(err) => {
                warn!(
                    "ignoring corrupt lyrics cache file `{}`: {err}",
                    path.display()
                );
                let _ = fs::remove_file(path);
                return None;
            }
        };

        let age = unix_now_secs().saturating_sub(entry.fetched_at_unix);
        if age > self.ttl_secs {
            let _ = fs::remove_file(path);
            return None;
        }

        let mut doc = entry.document;
        if let Some(user_offset) = self.read_offset_by_key(key) {
            doc.offset_ms = user_offset;
        }
        Some(doc)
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

    fn lyrics_provider_path(&self, key: &str, provider_tag: &str) -> PathBuf {
        self.root.join(format!("{key}_{provider_tag}.json"))
    }

    fn offset_path(&self, key: &str) -> PathBuf {
        self.root.join(format!("{key}.offset"))
    }
}

/// Normalizes a provider identifier into a safe lowercase filename segment.
pub(crate) fn safe_provider_tag(provider: &str) -> String {
    let mut out = String::with_capacity(provider.len());
    let mut prev_underscore = false;
    for ch in provider.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_underscore = false;
        } else if !prev_underscore && !out.is_empty() {
            out.push('_');
            prev_underscore = true;
        }
    }
    while out.ends_with('_') {
        out.pop();
    }
    out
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

    #[test]
    fn stores_multiple_providers_coexisting_and_purges_one_cleanly() {
        let tmp_dir =
            std::env::temp_dir().join(format!("yourust_multi_cache_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp_dir);
        let cache = LyricsCache::new(tmp_dir.clone());
        let q = TrackQuery {
            title: "Song".to_string(),
            artist: "Artist".to_string(),
            album: None,
            duration_secs: Some(180),
            track_id: Some("id1".to_string()),
        };

        let make_doc = |prov: &str, text: &str| LyricsDocument {
            provider: prov.to_string(),
            format: LyricFormat::LineSynced,
            lines: vec![LyricLine {
                start_ms: 1_000,
                end_ms: Some(2_000),
                text: text.to_string(),
                words: Vec::new(),
                roman: None,
                translation: None,
            }],
            offset_ms: 0,
            matched_title: None,
            matched_artist: None,
            duration_secs: Some(180),
            language: None,
            attribution: None,
        };

        cache
            .put_lyrics(&q, &make_doc("lrclib", "Primary LRCLIB"))
            .expect("put primary");
        cache
            .put_lyrics_for_provider(&q, "custom", &make_doc("custom", "Custom Override"))
            .expect("put custom");
        cache
            .put_lyrics_for_provider(&q, "YouTube Music", &make_doc("YouTube Music", "YTM Plain"))
            .expect("put ytm");

        assert_eq!(
            cache.get_lyrics(&q).expect("primary untouched").provider,
            "lrclib"
        );
        assert_eq!(
            cache
                .get_lyrics_for_provider(&q, "custom")
                .expect("custom cached")
                .lines[0]
                .text,
            "Custom Override"
        );
        let all = cache.get_all_cached_lyrics(&q);
        assert_eq!(all.len(), 3);

        cache.purge_provider_entries("custom");
        assert!(cache.get_lyrics_for_provider(&q, "custom").is_none());
        assert_eq!(cache.get_all_cached_lyrics(&q).len(), 2);

        let _ = fs::remove_dir_all(&tmp_dir);
    }
}
