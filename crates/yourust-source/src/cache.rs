//! Disk metadata and cover-art cache with TTL expiration.

use crate::SourceError;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[derive(Debug, Serialize, Deserialize)]
struct CacheEnvelope<T> {
    expires_at_epoch_secs: u64,
    payload: T,
}

/// File-backed cache organized by namespace and FNV-1a hashed keys.
#[derive(Debug, Clone)]
pub struct DiskCache {
    root: PathBuf,
}

impl DiskCache {
    /// Creates a cache handle rooted at `root`. Directories are created lazily on write.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// Returns the root cache directory.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Reads and deserializes a JSON entry if present and unexpired.
    pub fn get_json<T: DeserializeOwned>(&self, namespace: &str, key: &str) -> Option<T> {
        let path = self.entry_path(namespace, key, "json");
        let raw = fs::read_to_string(path).ok()?;
        let env: CacheEnvelope<T> = serde_json::from_str(&raw).ok()?;
        if now_epoch_secs() > env.expires_at_epoch_secs {
            return None;
        }
        Some(env.payload)
    }

    /// Atomically writes a JSON entry with the specified TTL.
    pub fn put_json<T: Serialize>(
        &self,
        namespace: &str,
        key: &str,
        ttl: Duration,
        value: &T,
    ) -> Result<(), SourceError> {
        let path = self.entry_path(namespace, key, "json");
        let env = CacheEnvelope {
            expires_at_epoch_secs: now_epoch_secs().saturating_add(ttl.as_secs()),
            payload: value,
        };
        let bytes = serde_json::to_vec(&env)?;
        write_atomic(&path, &bytes)
    }

    /// Removes a cached JSON entry if present.
    pub fn remove_json(&self, namespace: &str, key: &str) {
        let path = self.entry_path(namespace, key, "json");
        let _ = fs::remove_file(path);
    }

    /// Reads raw cached bytes (e.g. cover artwork) if younger than `max_age`.
    pub fn get_bytes(&self, namespace: &str, key: &str, max_age: Duration) -> Option<Vec<u8>> {
        let path = self.entry_path(namespace, key, "bin");
        let meta = fs::metadata(&path).ok()?;
        let modified = meta.modified().ok()?;
        let age = SystemTime::now().duration_since(modified).ok()?;
        if age > max_age {
            return None;
        }
        fs::read(&path).ok()
    }

    /// Atomically writes raw bytes to the cache.
    pub fn put_bytes(&self, namespace: &str, key: &str, data: &[u8]) -> Result<(), SourceError> {
        let path = self.entry_path(namespace, key, "bin");
        write_atomic(&path, data)
    }

    fn entry_path(&self, namespace: &str, key: &str, ext: &str) -> PathBuf {
        let file_name = format!("{}.{ext}", fnv1a_hex(key.as_bytes()));
        self.root.join(namespace).join(file_name)
    }
}

fn now_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn fnv1a_hex(bytes: &[u8]) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{hash:016x}")
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), SourceError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp_name = format!(
        "{}.tmp.{}",
        path.file_name().and_then(|n| n.to_str()).unwrap_or("cache"),
        std::process::id()
    );
    let tmp_path = path.with_file_name(tmp_name);
    fs::write(&tmp_path, bytes)?;
    if fs::rename(&tmp_path, path).is_err() {
        fs::write(path, bytes)?;
        let _ = fs::remove_file(&tmp_path);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_dir(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("target")
            .join("test-tmp")
            .join(name)
    }

    #[test]
    fn json_cache_hits_expires_and_ignores_corrupt_entries() {
        let root = test_dir("source-cache-unit");
        let _ = fs::remove_dir_all(&root);
        let cache = DiskCache::new(&root);

        assert!(cache.get_json::<String>("search", "missing").is_none());

        cache
            .put_json(
                "search",
                "hello",
                Duration::from_secs(60),
                &"world".to_string(),
            )
            .expect("put_json");
        assert_eq!(
            cache.get_json::<String>("search", "hello").as_deref(),
            Some("world")
        );

        let corrupt_path = cache.entry_path("search", "corrupt", "json");
        fs::create_dir_all(corrupt_path.parent().expect("parent")).expect("mkdir");
        fs::write(&corrupt_path, b"{not valid json").expect("write corrupt");
        assert!(cache.get_json::<String>("search", "corrupt").is_none());

        // Expired entry (ttl = 0 written with past epoch).
        let expired_path = cache.entry_path("search", "expired", "json");
        fs::write(
            &expired_path,
            br#"{"expires_at_epoch_secs":1,"payload":"old"}"#,
        )
        .expect("write expired");
        assert!(cache.get_json::<String>("search", "expired").is_none());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn byte_cache_stores_and_reads_cover_art() {
        let root = test_dir("source-bytes-unit");
        let _ = fs::remove_dir_all(&root);
        let cache = DiskCache::new(&root);

        let sample = vec![0x89, b'P', b'N', b'G', 1, 2, 3];
        cache
            .put_bytes("covers", "https://img.example/a.jpg", &sample)
            .expect("put_bytes");
        let loaded = cache
            .get_bytes(
                "covers",
                "https://img.example/a.jpg",
                Duration::from_secs(60),
            )
            .expect("get_bytes");
        assert_eq!(loaded, sample);

        let _ = fs::remove_dir_all(&root);
    }
}
