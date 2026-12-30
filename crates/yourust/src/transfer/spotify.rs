//! Spotify Web Player metadata reader using TOTP session tokens, client tokens,
//! and persisted Pathfinder GraphQL queries without requiring a Developer App.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, anyhow, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::Semaphore;
use url::Url;
use yourust_source::http::{DefaultHttpTransport, HttpFullResponse, HttpTransport};

const WEB_PLAYER_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36";
const WEB_HOME_URL: &str = "https://open.spotify.com";
const SERVER_TIME_URL: &str = "https://open.spotify.com/api/server-time";
const WEB_TOKEN_URL: &str = "https://open.spotify.com/api/token";
const CLIENT_TOKEN_URL: &str = "https://clienttoken.spotify.com/v1/clienttoken";
const PATHFINDER_URL: &str = "https://api-partner.spotify.com/pathfinder/v1/query";
const WEB_API_PLAYLISTS_URL: &str = "https://api.spotify.com/v1/me/playlists?limit=50";
const SECRETS_DICT_URL: &str =
    "https://code.thetadev.de/ThetaDev/spotify-secrets/raw/branch/main/secrets/secretDict.json";
const WEB_PLAYER_CDN: &str = "https://open.spotifycdn.com/cdn/build/web-player/";
const QUERY_CACHE_FILE: &str = "spotify_queries.json";

const FALLBACK_TOTP_VERSION: u32 = 61;
const FALLBACK_TOTP_SECRET: &[u8] = &[
    44, 55, 47, 42, 70, 40, 34, 114, 76, 74, 50, 111, 120, 97, 75, 76, 94, 102, 43, 69, 49, 120,
    118, 80, 64, 78,
];

pub const PLAYLIST_PAGE_SIZE: usize = 343;
pub const LIBRARY_PAGE_SIZE: usize = 50;
const REQUIRED_OPERATIONS: &[&str] = &[
    "fetchPlaylist",
    "fetchLibraryTracks",
    "libraryV3",
    "profileAttributes",
];

/// A track record extracted from a Spotify playlist or Liked Songs collection.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Track {
    pub name: String,
    pub artists: Vec<String>,
    #[serde(default)]
    pub local: bool,
    #[serde(default)]
    pub art: Option<String>,
    #[serde(default)]
    pub duration: Option<u32>,
    #[serde(default)]
    pub uri: Option<String>,
}

impl Track {
    pub fn artist_line(&self) -> String {
        self.artists.join(", ")
    }
}

/// Complete playlist or Liked Songs payload returned by the Web Player reader.
#[derive(Clone, Debug)]
pub struct PlaylistData {
    pub name: String,
    pub art: Option<String>,
    pub tracks: Vec<Track>,
    pub skipped: usize,
}

/// A Spotify source target to import or synchronize.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Source {
    Playlist(String),
    Liked,
}

impl Source {
    /// Parses `https://open.spotify.com/[intl-xx/]playlist/<id>`, `spotify:playlist:<id>`,
    /// a bare 22-character alphanumeric ID, or `.../collection/tracks`.
    pub fn parse(input: &str) -> Result<Self> {
        let trimmed = input.trim();
        ensure!(
            !trimmed.is_empty(),
            "{}",
            crate::tr!("transfer-error-not-spotify-playlist")
        );

        if let Some(rest) = trimmed.strip_prefix("spotify:playlist:") {
            ensure!(
                is_valid_playlist_id(rest),
                "{}",
                crate::tr!("transfer-error-not-spotify-playlist")
            );
            return Ok(Self::Playlist(rest.to_owned()));
        }

        if let Ok(parsed) = Url::parse(trimmed) {
            let host = parsed.host_str().unwrap_or_default().to_ascii_lowercase();
            ensure!(
                matches!(parsed.scheme(), "https" | "http")
                    && (host == "open.spotify.com" || host == "www.open.spotify.com"),
                "{}",
                crate::tr!("transfer-error-not-spotify-link")
            );
            let segments: Vec<&str> = parsed
                .path_segments()
                .map(|iter| {
                    iter.filter(|s| !s.is_empty() && !s.starts_with("intl-"))
                        .collect()
                })
                .unwrap_or_default();
            return match segments.as_slice() {
                ["collection", "tracks"] => Ok(Self::Liked),
                ["playlist", id] if is_valid_playlist_id(id) => {
                    Ok(Self::Playlist((*id).to_owned()))
                }
                _ => bail!("{}", crate::tr!("transfer-error-not-playlist-link")),
            };
        }

        if trimmed
            .trim_end_matches('/')
            .ends_with("/collection/tracks")
        {
            return Ok(Self::Liked);
        }

        ensure!(
            is_valid_playlist_id(trimmed),
            "{}",
            crate::tr!("transfer-error-not-spotify-playlist")
        );
        Ok(Self::Playlist(trimmed.to_owned()))
    }

    /// Reconstructs a `Source` from its persisted storage key.
    pub fn from_key(key: &str) -> Self {
        let clean = key.strip_prefix("playlist:").unwrap_or(key);
        if clean == "liked" {
            Self::Liked
        } else {
            Self::Playlist(clean.to_owned())
        }
    }

    /// Returns the filesystem-safe key used for progress and link files.
    pub fn key(&self) -> String {
        match self {
            Self::Playlist(id) => id.clone(),
            Self::Liked => "liked".to_owned(),
        }
    }

    /// Returns the canonical Spotify web link for this source.
    pub fn url(&self) -> String {
        match self {
            Self::Playlist(id) => format!("https://open.spotify.com/playlist/{id}"),
            Self::Liked => "https://open.spotify.com/collection/tracks".to_owned(),
        }
    }
}

pub(super) fn is_valid_playlist_id(id: &str) -> bool {
    id.len() == 22 && id.bytes().all(|b| b.is_ascii_alphanumeric())
}

/// Summary row displayed in the user's Spotify source list.
#[derive(Clone, Debug)]
pub struct Entry {
    pub source: Source,
    pub name: String,
    pub owner: String,
    pub count: Option<usize>,
    pub art: Option<String>,
}

/// Signed-in Spotify profile and library entries.
#[derive(Clone, Debug)]
pub struct UserAccount {
    pub name: String,
    pub library: Vec<Entry>,
}

/// Error raised when a saved `sp_dc` cookie is expired or revoked.
#[derive(Debug)]
pub struct SpotifyAuthExpired;

impl std::fmt::Display for SpotifyAuthExpired {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(crate::tr!("transfer-error-expired"))
    }
}

impl std::error::Error for SpotifyAuthExpired {}

/// Error raised when a playlist does not exist or is private without access.
#[derive(Debug)]
pub struct SpotifyPlaylistNotFound;

impl std::fmt::Display for SpotifyPlaylistNotFound {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(crate::tr!("transfer-error-playlist-not-found"))
    }
}

impl std::error::Error for SpotifyPlaylistNotFound {}

#[derive(Clone, Default, Serialize, Deserialize)]
struct QueryHashCache {
    bundle: String,
    operations: BTreeMap<String, String>,
}

/// Async client over a pluggable [`HttpTransport`] speaking the Spotify Web Player protocol.
pub struct WebPlayerClient {
    transport: Arc<dyn HttpTransport>,
    access_token: String,
    client_token: String,
    client_version: String,
    hashes: QueryHashCache,
}

impl WebPlayerClient {
    /// Connects to the Spotify Web Player endpoints using WinHTTP (`sp_dc = None` for anonymous).
    pub async fn connect(sp_dc: Option<&str>, data_dir: &Path) -> Result<Self> {
        let transport: Arc<dyn HttpTransport> = Arc::new(DefaultHttpTransport::new());
        Self::connect_with_transport(transport, sp_dc, data_dir).await
    }

    /// Connects using a custom transport (used by offline unit tests).
    pub async fn connect_with_transport(
        transport: Arc<dyn HttpTransport>,
        sp_dc: Option<&str>,
        data_dir: &Path,
    ) -> Result<Self> {
        let home_resp = http_get(
            transport.clone(),
            WEB_HOME_URL,
            &[("User-Agent", WEB_PLAYER_UA)],
        )
        .await
        .context("failed to reach open.spotify.com")?;
        ensure_ok_status(home_resp.status, "open.spotify.com")?;
        let device_id = extract_cookie_value(&home_resp.set_cookies, "sp_t").unwrap_or_default();
        let html = String::from_utf8(home_resp.bytes)
            .context("open.spotify.com returned non-UTF-8 HTML")?;

        let (client_version, bundle_url) = parse_web_home(&html)?;
        let sp_dc_owned = sp_dc.map(str::to_owned);
        let data_dir_owned = data_dir.to_path_buf();

        let (token_res, hashes_res) = join2(
            fetch_access_token(transport.clone(), sp_dc_owned.as_deref(), &device_id),
            load_query_hashes(transport.clone(), &bundle_url, &data_dir_owned),
        )
        .await;
        let (access_token, client_id) = token_res?;
        let hashes = hashes_res?;

        let client_token =
            fetch_client_token(transport.clone(), &client_version, &client_id, &device_id).await?;

        Ok(Self {
            transport,
            access_token,
            client_token,
            client_version,
            hashes,
        })
    }

    fn operation_hash(&self, operation: &str) -> Result<&str> {
        self.hashes
            .operations
            .get(operation)
            .map(String::as_str)
            .ok_or_else(|| anyhow!("Spotify query hash missing for `{operation}`"))
    }

    async fn pathfinder_query(&self, operation: &str, variables: Value) -> Result<Value> {
        let hash = self.operation_hash(operation)?;
        let extensions = json!({
            "persistedQuery": {
                "version": 1,
                "sha256Hash": hash,
            }
        });
        let query = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("operationName", operation)
            .append_pair("variables", &variables.to_string())
            .append_pair("extensions", &extensions.to_string())
            .finish();
        let url = format!("{PATHFINDER_URL}?{query}");
        let auth_header = format!("Bearer {}", self.access_token);

        let mut attempt = 0u64;
        loop {
            attempt += 1;
            let resp = http_post(
                self.transport.clone(),
                &url,
                &[
                    ("User-Agent", WEB_PLAYER_UA),
                    ("Authorization", &auth_header),
                    ("Client-Token", &self.client_token),
                    ("Spotify-App-Version", &self.client_version),
                    ("Accept", "application/json"),
                    ("Accept-Language", "en"),
                    ("Content-Length", "0"),
                ],
                None,
            )
            .await;

            match resp {
                Ok(r) if (200..300).contains(&r.status) => {
                    return serde_json::from_slice(&r.bytes)
                        .with_context(|| format!("invalid JSON for Spotify `{operation}`"));
                }
                Ok(r) if r.status == 401 => return Err(anyhow::Error::new(SpotifyAuthExpired)),
                Ok(r) if attempt < 3 && (r.status >= 500 || r.status == 429) => {
                    tokio::time::sleep(Duration::from_millis(500 * attempt)).await;
                }
                Ok(r) => {
                    bail!("Spotify `{operation}` failed with HTTP {}", r.status);
                }
                Err(err) if attempt < 3 => {
                    log::debug!("Spotify `{operation}` retry {attempt}: {err}");
                    tokio::time::sleep(Duration::from_millis(500 * attempt)).await;
                }
                Err(err) => {
                    return Err(err)
                        .with_context(|| format!("Spotify `{operation}` request failed"));
                }
            }
        }
    }

    /// Reads the signed-in user's display name and library (Liked Songs + playlists).
    pub async fn account(&self) -> Result<UserAccount> {
        let (profile_res, library_res) = join2(
            self.pathfinder_query("profileAttributes", json!({})),
            self.fetch_library_entries(),
        )
        .await;
        let name = profile_res
            .ok()
            .and_then(|v| {
                v.pointer("/data/me/profile/name")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
            .unwrap_or_default();

        let mut library = match library_res {
            Ok(list) if !list.is_empty() => list,
            primary => {
                if let Err(ref err) = primary {
                    log::warn!(
                        "spotify libraryV3 failed ({err:#}); falling back to /v1/me/playlists"
                    );
                }
                match self.fetch_web_api_playlists().await {
                    Ok(list) => list,
                    Err(err) => {
                        log::warn!("spotify /v1/me/playlists fallback failed: {err:#}");
                        primary?
                    }
                }
            }
        };

        if !library.iter().any(|e| e.source == Source::Liked) {
            let liked_count = self
                .pathfinder_query("fetchLibraryTracks", json!({"offset": 0, "limit": 1}))
                .await
                .ok()
                .and_then(|v| {
                    v.pointer("/data/me/library/tracks/totalCount")
                        .and_then(Value::as_u64)
                })
                .map(|n| n as usize);
            library.insert(
                0,
                Entry {
                    source: Source::Liked,
                    name: crate::tr!("transfer-liked-songs").to_owned(),
                    owner: String::new(),
                    count: liked_count,
                    art: None,
                },
            );
        }

        Ok(UserAccount { name, library })
    }

    async fn fetch_web_api_playlists(&self) -> Result<Vec<Entry>> {
        let mut entries = Vec::new();
        let mut next_url = Some(WEB_API_PLAYLISTS_URL.to_owned());
        let auth_header = format!("Bearer {}", self.access_token);
        while let Some(url) = next_url.take() {
            let resp = http_get(
                self.transport.clone(),
                &url,
                &[
                    ("User-Agent", WEB_PLAYER_UA),
                    ("Authorization", &auth_header),
                    ("Accept", "application/json"),
                ],
            )
            .await?;
            ensure_ok_status(resp.status, "api.spotify.com/v1/me/playlists")?;
            let page: Value = serde_json::from_slice(&resp.bytes)?;
            if let Some(items) = page.get("items").and_then(Value::as_array) {
                for item in items {
                    let (Some(id), Some(name)) = (
                        item.get("id").and_then(Value::as_str),
                        item.get("name").and_then(Value::as_str),
                    ) else {
                        continue;
                    };
                    if !is_valid_playlist_id(id) {
                        continue;
                    }
                    let owner = item
                        .pointer("/owner/display_name")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned();
                    let count = item
                        .pointer("/tracks/total")
                        .and_then(Value::as_u64)
                        .or_else(|| item.pointer("/items/total").and_then(Value::as_u64))
                        .map(|n| n as usize);
                    let art = item
                        .get("images")
                        .and_then(Value::as_array)
                        .and_then(|imgs| imgs.last())
                        .and_then(|i| i.get("url"))
                        .and_then(Value::as_str)
                        .map(str::to_owned);
                    entries.push(Entry {
                        source: Source::Playlist(id.to_owned()),
                        name: name.trim().to_owned(),
                        owner,
                        count,
                        art,
                    });
                }
            }
            next_url = page
                .get("next")
                .and_then(Value::as_str)
                .filter(|s| s.starts_with("https://api.spotify.com/"))
                .map(str::to_owned);
        }
        Ok(entries)
    }

    async fn fetch_library_entries(&self) -> Result<Vec<Entry>> {
        let first = self.library_page(0).await?;
        let total = first.get("totalCount").and_then(Value::as_u64).unwrap_or(0) as usize;
        let mut items = first
            .get("items")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();

        let offsets: Vec<usize> = (LIBRARY_PAGE_SIZE..total)
            .step_by(LIBRARY_PAGE_SIZE)
            .collect();
        let mut pages = self.fetch_library_pages_parallel(offsets, 4).await?;
        pages.sort_by_key(|(offset, _)| *offset);
        for (_, page_items) in pages {
            items.extend(page_items);
        }

        Ok(items
            .iter()
            .filter_map(|raw| parse_library_entry(raw.get("item").unwrap_or(raw)))
            .collect())
    }

    async fn library_page(&self, offset: usize) -> Result<Value> {
        let variables = json!({
            "filters": ["Playlists"],
            "order": null,
            "textFilter": null,
            "features": ["LIKED_SONGS"],
            "limit": LIBRARY_PAGE_SIZE,
            "offset": offset,
            "flatten": true,
            "folderUri": null,
            "includeFoldersWhenFlattening": true,
        });
        let body = self.pathfinder_query("libraryV3", variables).await?;
        let lib = body
            .pointer("/data/me/libraryV3")
            .filter(|v| v.is_object())
            .cloned()
            .ok_or_else(|| anyhow!("{}", crate::tr!("transfer-error-library-sign-in")))?;
        Ok(lib)
    }

    async fn fetch_library_pages_parallel(
        &self,
        offsets: Vec<usize>,
        limit: usize,
    ) -> Result<Vec<(usize, Vec<Value>)>> {
        let sem = Arc::new(Semaphore::new(limit));
        let mut results = Vec::with_capacity(offsets.len());
        let mut iter = offsets.into_iter();
        while let Some(chunk_start) = iter.next() {
            let mut batch = vec![chunk_start];
            for _ in 1..limit {
                if let Some(off) = iter.next() {
                    batch.push(off);
                }
            }
            let futs = batch.into_iter().map(|offset| {
                let sem_c = sem.clone();
                async move {
                    let _permit = sem_c
                        .acquire()
                        .await
                        .map_err(|_| anyhow!("semaphore closed"))?;
                    let page = self.library_page(offset).await?;
                    let list = page
                        .get("items")
                        .and_then(Value::as_array)
                        .cloned()
                        .unwrap_or_default();
                    Ok::<_, anyhow::Error>((offset, list))
                }
            });
            for item in join_all_results(futs).await? {
                results.push(item);
            }
        }
        Ok(results)
    }

    async fn fetch_playlist_page(&self, id: &str, offset: usize, limit: usize) -> Result<Value> {
        let variables = json!({
            "uri": format!("spotify:playlist:{id}"),
            "offset": offset,
            "limit": limit,
            "enableWatchFeedEntrypoint": false,
        });
        let body = self.pathfinder_query("fetchPlaylist", variables).await?;
        let playlist = body
            .pointer("/data/playlistV2")
            .filter(|v| {
                !v.is_null() && v.get("__typename").and_then(Value::as_str) != Some("NotFound")
            })
            .ok_or_else(|| anyhow::Error::new(SpotifyPlaylistNotFound))?;
        Ok(playlist.clone())
    }

    /// Reads basic metadata for a pasted playlist link using a 1-track page.
    pub async fn playlist_info(&self, id: &str) -> Result<Entry> {
        let page = self.fetch_playlist_page(id, 0, 1).await?;
        let cover = page
            .pointer("/images/items/0/sources")
            .and_then(pick_thumbnail_url);
        Ok(Entry {
            source: Source::Playlist(id.to_owned()),
            name: page
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .trim()
                .to_owned(),
            owner: page
                .pointer("/ownerV2/data/name")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            count: page
                .pointer("/content/totalCount")
                .and_then(Value::as_u64)
                .map(|n| n as usize),
            art: cover,
        })
    }

    /// Fetches all Liked Songs in pages of 50 tracks.
    pub async fn read_liked(
        &self,
        on_progress: &(dyn Fn(usize, usize) + Sync),
    ) -> Result<PlaylistData> {
        let first = self.liked_page(0).await?;
        let mut items = first
            .get("items")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let total = first
            .get("totalCount")
            .and_then(Value::as_u64)
            .unwrap_or(0)
            .max(items.len() as u64) as usize;
        let done = AtomicUsize::new(items.len());
        on_progress(items.len(), total);

        let offsets: Vec<usize> = (LIBRARY_PAGE_SIZE..total)
            .step_by(LIBRARY_PAGE_SIZE)
            .collect();
        let mut pages = Vec::with_capacity(offsets.len());
        for chunk in offsets.chunks(6) {
            let futs = chunk.iter().copied().map(|offset| {
                let done_ref = &done;
                async move {
                    let page = self.liked_page(offset).await?;
                    let list = page
                        .get("items")
                        .and_then(Value::as_array)
                        .cloned()
                        .unwrap_or_default();
                    let cur = done_ref.fetch_add(list.len(), Ordering::Relaxed) + list.len();
                    on_progress(cur, total);
                    Ok::<_, anyhow::Error>((offset, list))
                }
            });
            for res in join_all_results(futs).await? {
                pages.push(res);
            }
        }
        pages.sort_by_key(|(offset, _)| *offset);
        for (_, page_items) in pages {
            items.extend(page_items);
        }
        build_playlist_data(crate::tr!("transfer-liked-songs").to_owned(), None, &items)
    }

    async fn liked_page(&self, offset: usize) -> Result<Value> {
        let body = self
            .pathfinder_query(
                "fetchLibraryTracks",
                json!({"offset": offset, "limit": LIBRARY_PAGE_SIZE}),
            )
            .await?;
        body.pointer("/data/me/library/tracks")
            .filter(|v| v.is_object())
            .cloned()
            .ok_or_else(|| anyhow!("{}", crate::tr!("transfer-error-liked-sign-in")))
    }

    /// Fetches all tracks in a playlist using pages of 343 tracks.
    pub async fn read_playlist(
        &self,
        id: &str,
        on_progress: &(dyn Fn(usize, usize) + Sync),
    ) -> Result<PlaylistData> {
        let first = self.fetch_playlist_page(id, 0, PLAYLIST_PAGE_SIZE).await?;
        let name = first
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .context("Spotify returned an empty playlist name")?
            .to_owned();
        let cover = first
            .pointer("/images/items/0/sources")
            .and_then(pick_thumbnail_url);
        let mut items = first
            .pointer("/content/items")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let total = first
            .pointer("/content/totalCount")
            .and_then(Value::as_u64)
            .unwrap_or(0)
            .max(items.len() as u64) as usize;
        let done = AtomicUsize::new(items.len());
        on_progress(items.len(), total);

        let offsets: Vec<usize> = (PLAYLIST_PAGE_SIZE..total)
            .step_by(PLAYLIST_PAGE_SIZE)
            .collect();
        let mut pages = Vec::with_capacity(offsets.len());
        for chunk in offsets.chunks(6) {
            let futs = chunk.iter().copied().map(|offset| {
                let done_ref = &done;
                async move {
                    let page = self
                        .fetch_playlist_page(id, offset, PLAYLIST_PAGE_SIZE)
                        .await?;
                    let list = page
                        .pointer("/content/items")
                        .and_then(Value::as_array)
                        .cloned()
                        .unwrap_or_default();
                    let cur = done_ref.fetch_add(list.len(), Ordering::Relaxed) + list.len();
                    on_progress(cur, total);
                    Ok::<_, anyhow::Error>((offset, list))
                }
            });
            for res in join_all_results(futs).await? {
                pages.push(res);
            }
        }
        pages.sort_by_key(|(offset, _)| *offset);
        for (_, page_items) in pages {
            items.extend(page_items);
        }
        build_playlist_data(name, cover, &items)
    }
}

/// Runs a small batch of futures concurrently inside the current Tokio runtime without `futures-util`.
async fn join_all_results<T, F>(futs: impl IntoIterator<Item = F>) -> Result<Vec<T>>
where
    T: Send + 'static,
    F: std::future::Future<Output = Result<T>> + Send,
{
    let mut results = Vec::new();
    let collected: Vec<F> = futs.into_iter().collect();
    match collected.len() {
        0 => {}
        1 => {
            if let Some(f) = collected.into_iter().next() {
                results.push(f.await?);
            }
        }
        _ => {
            // Execute up to 8 futures concurrently using tokio::select!-free pinned polling.
            let mut active: Vec<std::pin::Pin<Box<F>>> =
                collected.into_iter().map(Box::pin).collect();
            let mut out = Vec::with_capacity(active.len());
            std::future::poll_fn(|cx| {
                let mut idx = 0;
                while idx < active.len() {
                    match active[idx].as_mut().poll(cx) {
                        std::task::Poll::Ready(Ok(val)) => {
                            out.push(val);
                            active.swap_remove(idx);
                        }
                        std::task::Poll::Ready(Err(err)) => {
                            return std::task::Poll::Ready(Err(err));
                        }
                        std::task::Poll::Pending => {
                            idx += 1;
                        }
                    }
                }
                if active.is_empty() {
                    std::task::Poll::Ready(Ok(()))
                } else {
                    std::task::Poll::Pending
                }
            })
            .await?;
            results = out;
        }
    }
    Ok(results)
}

async fn http_get(
    transport: Arc<dyn HttpTransport>,
    url: &str,
    headers: &[(&str, &str)],
) -> Result<HttpFullResponse> {
    let url_owned = url.to_owned();
    let headers_owned: Vec<(String, String)> = headers
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
    tokio::task::spawn_blocking(move || {
        let refs: Vec<(&str, &str)> = headers_owned
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        transport
            .send_request("GET", &url_owned, &refs, None, true)
            .map_err(|e| anyhow!(e))
    })
    .await
    .context("HTTP GET worker panicked")?
}

async fn http_post(
    transport: Arc<dyn HttpTransport>,
    url: &str,
    headers: &[(&str, &str)],
    body: Option<&[u8]>,
) -> Result<HttpFullResponse> {
    let url_owned = url.to_owned();
    let headers_owned: Vec<(String, String)> = headers
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
    let body_owned = body.map(<[u8]>::to_vec);
    tokio::task::spawn_blocking(move || {
        let refs: Vec<(&str, &str)> = headers_owned
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        transport
            .send_request("POST", &url_owned, &refs, body_owned.as_deref(), true)
            .map_err(|e| anyhow!(e))
    })
    .await
    .context("HTTP POST worker panicked")?
}

fn ensure_ok_status(status: u16, target: &str) -> Result<()> {
    if status == 401 {
        return Err(anyhow::Error::new(SpotifyAuthExpired));
    }
    ensure!(
        (200..300).contains(&status),
        "{target} returned HTTP {status}"
    );
    Ok(())
}

fn extract_cookie_value(set_cookies: &[String], name: &str) -> Option<String> {
    let prefix = format!("{name}=");
    for header in set_cookies {
        if let Some(rest) = header.trim().strip_prefix(&prefix) {
            let value = rest.split(';').next().unwrap_or(rest).trim();
            if !value.is_empty() {
                return Some(value.to_owned());
            }
        }
    }
    None
}

fn slice_between<'a>(haystack: &'a str, open: &str, close: &str) -> Option<&'a str> {
    let start = haystack.find(open)? + open.len();
    let rest = haystack.get(start..)?;
    let end = rest.find(close)?;
    rest.get(..end)
}

fn parse_web_home(html: &str) -> Result<(String, String)> {
    let encoded_cfg = slice_between(
        html,
        r#"<script id="appServerConfig" type="text/plain">"#,
        "</script>",
    )
    .context("open.spotify.com HTML missing appServerConfig")?;
    let cfg_bytes = base64_decode(encoded_cfg.trim())?;
    let cfg_json: Value =
        serde_json::from_slice(&cfg_bytes).context("invalid appServerConfig JSON")?;
    let client_version = cfg_json
        .get("clientVersion")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .context("appServerConfig missing clientVersion")?
        .to_owned();

    let bundle_url = html
        .split("<script")
        .skip(1)
        .filter_map(|chunk| {
            let tag_end = chunk.find('>')?;
            slice_between(&chunk[..tag_end], r#"src=""#, "\"")
        })
        .find(|src| src.contains("web-player/web-player") && src.ends_with(".js"))
        .context("open.spotify.com HTML missing web-player bundle URL")?
        .to_owned();

    Ok((client_version, bundle_url))
}

async fn fetch_server_time(transport: Arc<dyn HttpTransport>) -> u64 {
    let res = http_get(transport, SERVER_TIME_URL, &[("User-Agent", WEB_PLAYER_UA)]).await;
    if let Ok(resp) = res
        && (200..300).contains(&resp.status)
        && let Ok(val) = serde_json::from_slice::<Value>(&resp.bytes)
        && let Some(ts) = val.get("serverTime").and_then(Value::as_u64)
    {
        return ts;
    }
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

async fn fetch_totp_secret(transport: Arc<dyn HttpTransport>) -> (u32, Vec<u8>) {
    let res = http_get(
        transport,
        SECRETS_DICT_URL,
        &[("User-Agent", WEB_PLAYER_UA)],
    )
    .await;
    if let Ok(resp) = res
        && (200..300).contains(&resp.status)
        && let Ok(map) = serde_json::from_slice::<serde_json::Map<String, Value>>(&resp.bytes)
        && let Some((ver, arr)) = map
            .iter()
            .filter_map(|(k, v)| Some((k.parse::<u32>().ok()?, v.as_array()?)))
            .max_by_key(|(v, _)| *v)
        && let Some(bytes) = arr
            .iter()
            .map(|n| n.as_u64().and_then(|u| u8::try_from(u).ok()))
            .collect::<Option<Vec<u8>>>()
        && !bytes.is_empty()
    {
        return (ver, bytes);
    }
    (FALLBACK_TOTP_VERSION, FALLBACK_TOTP_SECRET.to_vec())
}

async fn join2<A, B>(a: A, b: B) -> (A::Output, B::Output)
where
    A: std::future::Future,
    B: std::future::Future,
{
    let mut fa = std::pin::pin!(a);
    let mut fb = std::pin::pin!(b);
    let mut oa: Option<A::Output> = None;
    let mut ob: Option<B::Output> = None;
    std::future::poll_fn(|cx| {
        if oa.is_none()
            && let std::task::Poll::Ready(v) = fa.as_mut().poll(cx)
        {
            oa = Some(v);
        }
        if ob.is_none()
            && let std::task::Poll::Ready(v) = fb.as_mut().poll(cx)
        {
            ob = Some(v);
        }
        if oa.is_some()
            && ob.is_some()
            && let (Some(va), Some(vb)) = (oa.take(), ob.take())
        {
            return std::task::Poll::Ready((va, vb));
        }
        std::task::Poll::Pending
    })
    .await
}

async fn fetch_access_token(
    transport: Arc<dyn HttpTransport>,
    sp_dc: Option<&str>,
    device_id: &str,
) -> Result<(String, String)> {
    let ((totp_ver, secret), unix_secs) = join2(
        fetch_totp_secret(transport.clone()),
        fetch_server_time(transport.clone()),
    )
    .await;
    let code = generate_totp(&secret, unix_secs);
    let ver_str = totp_ver.to_string();
    let qs = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("reason", "init")
        .append_pair("productType", "web-player")
        .append_pair("totp", &code)
        .append_pair("totpServer", &code)
        .append_pair("totpVer", &ver_str)
        .finish();
    let url = format!("{WEB_TOKEN_URL}?{qs}");

    let cookie = match sp_dc {
        Some(dc) => format!("sp_t={device_id}; sp_dc={dc}"),
        None => format!("sp_t={device_id}"),
    };
    let resp = http_get(
        transport,
        &url,
        &[
            ("User-Agent", WEB_PLAYER_UA),
            ("Cookie", &cookie),
            ("Accept", "application/json"),
        ],
    )
    .await
    .context("Spotify token request failed")?;
    ensure_ok_status(resp.status, "open.spotify.com/api/token")?;

    let json: Value = serde_json::from_slice(&resp.bytes).context("invalid Spotify token JSON")?;
    if sp_dc.is_some() && json.get("isAnonymous").and_then(Value::as_bool) != Some(false) {
        return Err(anyhow::Error::new(SpotifyAuthExpired));
    }
    let access_token = json
        .get("accessToken")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .context("Spotify token response missing accessToken")?
        .to_owned();
    let client_id = json
        .get("clientId")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .context("Spotify token response missing clientId")?
        .to_owned();
    Ok((access_token, client_id))
}

async fn fetch_client_token(
    transport: Arc<dyn HttpTransport>,
    client_version: &str,
    client_id: &str,
    device_id: &str,
) -> Result<String> {
    let payload = json!({
        "client_data": {
            "client_version": client_version,
            "client_id": client_id,
            "js_sdk_data": {
                "device_brand": "unknown",
                "device_model": "unknown",
                "os": "windows",
                "os_version": "NT 10.0",
                "device_id": device_id,
                "device_type": "computer",
            }
        }
    });
    let body = serde_json::to_vec(&payload)?;
    let resp = http_post(
        transport,
        CLIENT_TOKEN_URL,
        &[
            ("User-Agent", WEB_PLAYER_UA),
            ("Accept", "application/json"),
            ("Content-Type", "application/json"),
        ],
        Some(&body),
    )
    .await
    .context("Spotify client token request failed")?;
    ensure_ok_status(resp.status, "clienttoken.spotify.com")?;

    let json: Value =
        serde_json::from_slice(&resp.bytes).context("invalid Spotify client token JSON")?;
    let resp_type = json
        .get("response_type")
        .and_then(Value::as_str)
        .unwrap_or_default();
    ensure!(
        resp_type == "RESPONSE_GRANTED_TOKEN_RESPONSE",
        "Spotify client token refused ({resp_type})"
    );
    json.pointer("/granted_token/token")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .context("Spotify client token response missing granted_token.token")
        .map(str::to_owned)
}

async fn load_query_hashes(
    transport: Arc<dyn HttpTransport>,
    bundle_url: &str,
    data_dir: &Path,
) -> Result<QueryHashCache> {
    let cache_path = data_dir.join(QUERY_CACHE_FILE);
    if let Ok(raw) = std::fs::read(&cache_path)
        && let Ok(cached) = serde_json::from_slice::<QueryHashCache>(&raw)
        && cached.bundle == bundle_url
        && cached.operations.contains_key("fetchPlaylist")
    {
        return Ok(cached);
    }

    let bundle_resp = http_get(
        transport.clone(),
        bundle_url,
        &[("User-Agent", WEB_PLAYER_UA)],
    )
    .await
    .context("failed to download Spotify web-player bundle")?;
    ensure_ok_status(bundle_resp.status, "Spotify web-player bundle")?;
    let main_js = String::from_utf8_lossy(&bundle_resp.bytes).into_owned();

    let mut ops = BTreeMap::new();
    scan_operation_hashes(&main_js, &mut ops);

    if ops.len() < REQUIRED_OPERATIONS.len() {
        let chunks = discover_lazy_chunk_urls(&main_js);
        for batch in chunks.chunks(8) {
            if ops.len() == REQUIRED_OPERATIONS.len() {
                break;
            }
            let futs = batch.iter().map(|url| {
                let tr = transport.clone();
                async move {
                    let resp = http_get(tr, url, &[("User-Agent", WEB_PLAYER_UA)])
                        .await
                        .ok()?;
                    (200..300)
                        .contains(&resp.status)
                        .then(|| String::from_utf8_lossy(&resp.bytes).into_owned())
                }
            });
            for chunk_js in join_all_opt(futs).await.into_iter().flatten() {
                scan_operation_hashes(&chunk_js, &mut ops);
            }
        }
    }

    ensure!(
        ops.contains_key("fetchPlaylist"),
        "could not locate Spotify `fetchPlaylist` query hash in bundle"
    );

    let cache = QueryHashCache {
        bundle: bundle_url.to_owned(),
        operations: ops,
    };
    let _ = std::fs::create_dir_all(data_dir);
    if let Ok(encoded) = serde_json::to_vec_pretty(&cache) {
        let tmp = cache_path.with_extension("json.tmp");
        if std::fs::write(&tmp, encoded).is_ok() {
            let _ = std::fs::rename(tmp, cache_path);
        }
    }
    Ok(cache)
}

async fn join_all_opt<T: Send>(
    futs: impl IntoIterator<Item = impl std::future::Future<Output = T> + Send>,
) -> Vec<T> {
    let mut active: Vec<_> = futs.into_iter().map(Box::pin).collect();
    let mut out = Vec::with_capacity(active.len());
    std::future::poll_fn(|cx| {
        let mut idx = 0;
        while idx < active.len() {
            match active[idx].as_mut().poll(cx) {
                std::task::Poll::Ready(val) => {
                    out.push(val);
                    active.swap_remove(idx);
                }
                std::task::Poll::Pending => idx += 1,
            }
        }
        if active.is_empty() {
            std::task::Poll::Ready(())
        } else {
            std::task::Poll::Pending
        }
    })
    .await;
    out
}

fn scan_operation_hashes(js: &str, out: &mut BTreeMap<String, String>) {
    for &op in REQUIRED_OPERATIONS {
        if out.contains_key(op) {
            continue;
        }
        let needle = format!(r#""{op}","query",""#);
        if let Some(candidate) = slice_between(js, &needle, "\"")
            && candidate.len() == 64
            && candidate.bytes().all(|b| b.is_ascii_hexdigit())
        {
            out.insert(op.to_owned(), candidate.to_owned());
        }
    }
}

fn discover_lazy_chunk_urls(js: &str) -> Vec<String> {
    let mut name_maps = Vec::new();
    let mut hash_maps = Vec::new();
    let mut pos = 0usize;
    while let Some(rel) = js[pos..].find('{') {
        let start = pos + rel;
        pos = start + 1;
        let Some(entries) = parse_numeric_str_map(&js[start..]) else {
            continue;
        };
        let all_hex8 = entries
            .iter()
            .all(|(_, v)| v.len() == 8 && v.bytes().all(|b| b.is_ascii_hexdigit()));
        if all_hex8 {
            hash_maps.push(entries);
        } else {
            name_maps.push(entries);
        }
    }

    let mut urls = BTreeSet::new();
    for names in &name_maps {
        for hashes in &hash_maps {
            let hash_lookup: BTreeMap<&str, &str> = hashes.iter().copied().collect();
            for (id, name) in names {
                if let Some(hash) = hash_lookup.get(id) {
                    urls.insert(format!("{WEB_PLAYER_CDN}{name}.{hash}.js"));
                }
            }
        }
    }
    urls.into_iter().collect()
}

fn parse_numeric_str_map(input: &str) -> Option<Vec<(&str, &str)>> {
    let close = input.find('}')?;
    let body = input.get(1..close)?;
    let mut out = Vec::new();
    for pair in body.split(',') {
        let (k, v) = pair.split_once(':')?;
        if k.is_empty() || !k.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let val = v.strip_prefix('"')?.strip_suffix('"')?;
        if val.is_empty() || val.contains('"') {
            return None;
        }
        out.push((k, val));
    }
    (out.len() >= 2).then_some(out)
}

fn parse_library_entry(raw: &Value) -> Option<Entry> {
    let data = raw.get("data").filter(|v| v.is_object()).unwrap_or(raw);
    match data.get("__typename").and_then(Value::as_str)? {
        "PseudoPlaylist" => {
            let is_collection = data
                .get("uri")
                .and_then(Value::as_str)
                .is_some_and(|u| u.ends_with(":collection"));
            let is_liked = data.get("name").and_then(Value::as_str) == Some("Liked Songs");
            if !is_collection && !is_liked {
                return None;
            }
            Some(Entry {
                source: Source::Liked,
                name: crate::tr!("transfer-liked-songs").to_owned(),
                owner: String::new(),
                count: data
                    .get("count")
                    .and_then(Value::as_u64)
                    .map(|n| n as usize),
                art: None,
            })
        }
        "Playlist" => {
            let id = data
                .get("uri")
                .and_then(Value::as_str)?
                .strip_prefix("spotify:playlist:")?;
            if !is_valid_playlist_id(id) {
                return None;
            }
            let name = data.get("name").and_then(Value::as_str)?.trim().to_owned();
            let owner = data
                .pointer("/ownerV2/data/name")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let art = data
                .pointer("/images/items/0/sources")
                .and_then(pick_thumbnail_url);
            Some(Entry {
                source: Source::Playlist(id.to_owned()),
                name,
                owner,
                count: None,
                art,
            })
        }
        _ => None,
    }
}

fn pick_thumbnail_url(sources: &Value) -> Option<String> {
    let list = sources.as_array()?;
    let width_of = |v: &Value| v.get("width").and_then(Value::as_u64).unwrap_or(0);
    list.iter()
        .filter(|v| width_of(v) >= 60)
        .min_by_key(|v| width_of(v))
        .or_else(|| list.first())
        .and_then(|v| v.get("url"))
        .and_then(Value::as_str)
        .map(str::to_owned)
}

fn build_playlist_data(name: String, art: Option<String>, items: &[Value]) -> Result<PlaylistData> {
    let mut tracks = Vec::with_capacity(items.len());
    let mut skipped = 0usize;
    for raw in items {
        match parse_track_item(raw) {
            Some(track) => tracks.push(track),
            None => skipped += 1,
        }
    }
    ensure!(
        !tracks.is_empty(),
        "{}",
        crate::tr!("transfer-error-no-songs")
    );
    Ok(PlaylistData {
        name,
        art,
        tracks,
        skipped,
    })
}

fn parse_track_item(raw: &Value) -> Option<Track> {
    let inner = ["itemV2", "item", "track"]
        .iter()
        .filter_map(|k| raw.get(*k))
        .find(|v| v.is_object())
        .unwrap_or(raw);
    let node = inner.get("data").filter(|v| v.is_object()).unwrap_or(inner);
    let name = node.get("name").and_then(Value::as_str)?.trim();
    if name.is_empty() {
        return None;
    }
    let uri = node
        .get("uri")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    if node.get("__typename").and_then(Value::as_str) == Some("LocalTrack") {
        let artists = node
            .get("artistName")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .split([',', ';'])
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect();
        return Some(Track {
            name: name.to_owned(),
            artists,
            local: true,
            art: None,
            duration: None,
            uri,
        });
    }

    let artist_list = node
        .pointer("/artists/items")
        .and_then(Value::as_array)
        .or_else(|| node.get("artists").and_then(Value::as_array))?;
    let artists: Vec<String> = artist_list
        .iter()
        .filter_map(|a| {
            a.pointer("/profile/name")
                .and_then(Value::as_str)
                .or_else(|| a.get("name").and_then(Value::as_str))
        })
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect();
    if artists.is_empty() {
        return None;
    }

    let art = node
        .pointer("/albumOfTrack/coverArt/sources")
        .and_then(pick_thumbnail_url);
    let duration = [
        node.pointer("/trackDuration/totalMilliseconds"),
        node.pointer("/duration/totalMilliseconds"),
        node.get("duration_ms"),
    ]
    .into_iter()
    .flatten()
    .find_map(Value::as_u64)
    .map(|ms| ((ms + 500) / 1000) as u32);

    Some(Track {
        name: name.to_owned(),
        artists,
        local: false,
        art,
        duration,
        uri,
    })
}

/// Computes a 6-digit RFC 6238 TOTP (SHA-1, 30s period) from Spotify's XOR-obfuscated secret.
pub(super) fn generate_totp(obfuscated_secret: &[u8], unix_secs: u64) -> String {
    let mut key_ascii = String::with_capacity(obfuscated_secret.len() * 3);
    for (idx, &byte) in obfuscated_secret.iter().enumerate() {
        let mask = (idx % 33) as u8 + 9;
        key_ascii.push_str(&(byte ^ mask).to_string());
    }
    let counter = (unix_secs / 30).to_be_bytes();
    let digest = hmac_sha1(key_ascii.as_bytes(), &counter);
    let offset = (digest[19] & 0x0f) as usize;
    let truncated = u32::from_be_bytes([
        digest[offset] & 0x7f,
        digest[offset + 1],
        digest[offset + 2],
        digest[offset + 3],
    ]);
    format!("{:06}", truncated % 1_000_000)
}

fn hmac_sha1(key: &[u8], message: &[u8]) -> [u8; 20] {
    const BLOCK: usize = 64;
    let mut padded_key = [0u8; BLOCK];
    if key.len() > BLOCK {
        let hashed = sha1_bytes(key);
        padded_key[..20].copy_from_slice(&hashed);
    } else {
        padded_key[..key.len()].copy_from_slice(key);
    }

    let mut inner = Vec::with_capacity(BLOCK + message.len());
    for b in padded_key {
        inner.push(b ^ 0x36);
    }
    inner.extend_from_slice(message);
    let inner_hash = sha1_bytes(&inner);

    let mut outer = [0u8; BLOCK + 20];
    for (idx, b) in padded_key.iter().enumerate() {
        outer[idx] = b ^ 0x5c;
    }
    outer[BLOCK..].copy_from_slice(&inner_hash);
    sha1_bytes(&outer)
}

fn sha1_bytes(data: &[u8]) -> [u8; 20] {
    let mut h: [u32; 5] = [
        0x6745_2301,
        0xEFCD_AB89,
        0x98BA_DCFE,
        0x1032_5476,
        0xC3D2_E1F0,
    ];
    let mut buf = data.to_vec();
    buf.push(0x80);
    while buf.len() % 64 != 56 {
        buf.push(0);
    }
    buf.extend_from_slice(&((data.len() as u64).wrapping_mul(8)).to_be_bytes());

    let (chunks, _) = buf.as_chunks::<64>();
    for chunk in chunks {
        let mut w = [0u32; 80];
        for (i, slot) in w.iter_mut().take(16).enumerate() {
            let p = i * 4;
            *slot = u32::from_be_bytes([chunk[p], chunk[p + 1], chunk[p + 2], chunk[p + 3]]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = h;
        for (i, &word) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A82_7999),
                20..=39 => (b ^ c ^ d, 0x6ED9_EBA1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDC),
                _ => (b ^ c ^ d, 0xCA62_C1D6),
            };
            let next = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(word);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = next;
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
    }

    let mut out = [0u8; 20];
    for (i, word) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

fn base64_decode(input: &str) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let mut buf = 0u32;
    let mut bits = 0u8;
    for byte in input.bytes() {
        if byte.is_ascii_whitespace() {
            continue;
        }
        if byte == b'=' {
            break;
        }
        let val = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => bail!("invalid base64 byte"),
        };
        buf = (buf << 6) | u32::from(val);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use yourust_source::SourceError;
    use yourust_source::http::{HttpBytesResponse, HttpResponse};

    struct MockWebTransport {
        handler: Box<dyn Fn(&str, &str, &[(&str, &str)]) -> HttpFullResponse + Send + Sync>,
        calls: Mutex<Vec<String>>,
    }

    impl HttpTransport for MockWebTransport {
        fn post_json(
            &self,
            _: &str,
            _: &[(&str, &str)],
            _: &str,
        ) -> std::result::Result<HttpResponse, SourceError> {
            Err(SourceError::Http("unexpected post_json".into()))
        }

        fn get_bytes(
            &self,
            _: &str,
            _: &[(&str, &str)],
        ) -> std::result::Result<HttpBytesResponse, SourceError> {
            Err(SourceError::Http("unexpected get_bytes".into()))
        }

        fn send_request(
            &self,
            method: &str,
            url: &str,
            headers: &[(&str, &str)],
            _body: Option<&[u8]>,
            disable_auto_cookies: bool,
        ) -> std::result::Result<HttpFullResponse, SourceError> {
            assert!(
                disable_auto_cookies,
                "Spotify calls must disable auto cookies"
            );
            self.calls
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(format!("{method} {url}"));
            Ok((self.handler)(method, url, headers))
        }
    }

    #[test]
    fn source_parse_accepts_supported_spotify_forms_and_rejects_invalid() {
        let expected = Source::Playlist("37i9dQZF1DXcBWIGoYBM5M".into());
        for valid in [
            "https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M",
            "https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M?si=12345",
            "https://open.spotify.com/intl-vi/playlist/37i9dQZF1DXcBWIGoYBM5M",
            "spotify:playlist:37i9dQZF1DXcBWIGoYBM5M",
            "37i9dQZF1DXcBWIGoYBM5M",
        ] {
            assert_eq!(Source::parse(valid).expect(valid), expected);
        }
        assert_eq!(
            Source::parse("https://open.spotify.com/collection/tracks").expect("liked"),
            Source::Liked
        );
        assert!(Source::parse("https://evil.example/playlist/37i9dQZF1DXcBWIGoYBM5M").is_err());
        assert!(Source::parse("https://open.spotify.com/album/37i9dQZF1DXcBWIGoYBM5M").is_err());
        assert!(Source::parse("short-id").is_err());
        assert_eq!(Source::from_key("liked"), Source::Liked);
        assert_eq!(
            Source::from_key("playlist:37i9dQZF1DXcBWIGoYBM5M"),
            expected
        );
    }

    #[test]
    fn totp_matches_known_rfc_vector_for_fallback_secret() {
        assert_eq!(generate_totp(FALLBACK_TOTP_SECRET, 1_699_999_980), "371599");
        assert_eq!(generate_totp(FALLBACK_TOTP_SECRET, 1_700_000_009), "371599");
    }

    #[test]
    fn lazy_chunk_discovery_and_operation_hash_scan() {
        let js = r#"let a={1:"chunkA",2:"chunkB"};let b={1:"0123abcd",2:"deadbeef"};"#;
        let urls = discover_lazy_chunk_urls(js);
        assert_eq!(
            urls,
            vec![
                format!("{WEB_PLAYER_CDN}chunkA.0123abcd.js"),
                format!("{WEB_PLAYER_CDN}chunkB.deadbeef.js"),
            ]
        );
        let hash = "a".repeat(64);
        let bundle = format!(r#"("fetchPlaylist","query","{hash}")"#);
        let mut ops = BTreeMap::new();
        scan_operation_hashes(&bundle, &mut ops);
        assert_eq!(
            ops.get("fetchPlaylist").map(String::as_str),
            Some(hash.as_str())
        );
    }

    #[test]
    fn web_player_connects_caches_hashes_and_paginates_playlist() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .expect("tokio test runtime");
        rt.block_on(async {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/test-tmp")
            .join(format!("spotify-web-player-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("mkdir");

        let cfg = crate::jam::base64_encode(br#"{"clientVersion":"1.2.3"}"#);
        let html = format!(
            r#"<html><script id="appServerConfig" type="text/plain">{cfg}</script><script src="https://open.spotifycdn.com/cdn/build/web-player/web-player.abc123.js"></script></html>"#
        );
        let h_pl = "1".repeat(64);
        let h_liked = "2".repeat(64);
        let h_lib = "3".repeat(64);
        let h_prof = "4".repeat(64);
        let bundle_js = format!(
            r#""fetchPlaylist","query","{h_pl}""fetchLibraryTracks","query","{h_liked}""libraryV3","query","{h_lib}""profileAttributes","query","{h_prof}""#
        );

        let transport: Arc<dyn HttpTransport> = Arc::new(MockWebTransport {
            calls: Mutex::new(Vec::new()),
            handler: Box::new(move |method, url, headers| {
                if url == WEB_HOME_URL {
                    return HttpFullResponse {
                        status: 200,
                        bytes: html.as_bytes().to_vec(),
                        set_cookies: vec!["sp_t=dev-123; Path=/".into()],
                    };
                }
                if url == SERVER_TIME_URL {
                    return HttpFullResponse {
                        status: 200,
                        bytes: br#"{"serverTime":1700000000}"#.to_vec(),
                        set_cookies: Vec::new(),
                    };
                }
                if url == SECRETS_DICT_URL {
                    return HttpFullResponse {
                        status: 404,
                        bytes: Vec::new(),
                        set_cookies: Vec::new(),
                    };
                }
                if url.starts_with(WEB_TOKEN_URL) {
                    let has_cookie = headers.iter().any(|(k, v)| {
                        k.eq_ignore_ascii_case("Cookie") && v.contains("sp_t=dev-123")
                    });
                    assert!(has_cookie);
                    return HttpFullResponse {
                        status: 200,
                        bytes: br#"{"accessToken":"tok","clientId":"cid","isAnonymous":true}"#
                            .to_vec(),
                        set_cookies: Vec::new(),
                    };
                }
                if url == CLIENT_TOKEN_URL {
                    assert_eq!(method, "POST");
                    return HttpFullResponse {
                        status: 200,
                        bytes: br#"{"response_type":"RESPONSE_GRANTED_TOKEN_RESPONSE","granted_token":{"token":"ctok"}}"#.to_vec(),
                        set_cookies: Vec::new(),
                    };
                }
                if url.ends_with("web-player.abc123.js") {
                    return HttpFullResponse {
                        status: 200,
                        bytes: bundle_js.as_bytes().to_vec(),
                        set_cookies: Vec::new(),
                    };
                }
                if url.starts_with(PATHFINDER_URL) && url.contains("operationName=fetchPlaylist") {
                    let offset_is_0 = url.contains("%22offset%22%3A0");
                    let items: Vec<Value> = if offset_is_0 {
                        (0..PLAYLIST_PAGE_SIZE)
                            .map(|i| {
                                json!({
                                    "itemV2": {
                                        "data": {
                                            "__typename": "Track",
                                            "name": format!("Song {i}"),
                                            "uri": format!("spotify:track:{i:022}"),
                                            "artists": {"items": [{"profile": {"name": "Band"}}]},
                                            "duration": {"totalMilliseconds": 180000},
                                            "albumOfTrack": {"coverArt": {"sources": [{"url": "https://img/64.jpg", "width": 64}]}}
                                        }
                                    }
                                })
                            })
                            .collect()
                    } else {
                        vec![json!({
                            "itemV2": {
                                "data": {
                                    "__typename": "Track",
                                    "name": "Last Song",
                                    "uri": "spotify:track:9999999999999999999999",
                                    "artists": {"items": [{"profile": {"name": "Band"}}]},
                                    "duration": {"totalMilliseconds": 200000}
                                }
                            }
                        })]
                    };
                    let payload = json!({
                        "data": {
                            "playlistV2": {
                                "__typename": "Playlist",
                                "name": "Test List",
                                "content": {
                                    "totalCount": PLAYLIST_PAGE_SIZE + 1,
                                    "items": items
                                }
                            }
                        }
                    });
                    return HttpFullResponse {
                        status: 200,
                        bytes: serde_json::to_vec(&payload).unwrap_or_default(),
                        set_cookies: Vec::new(),
                    };
                }
                panic!("unexpected URL: {method} {url}");
            }),
        });

        let client = WebPlayerClient::connect_with_transport(transport, None, &dir)
            .await
            .expect("connect");
        assert!(dir.join(QUERY_CACHE_FILE).is_file());
        let data = client
            .read_playlist("37i9dQZF1DXcBWIGoYBM5M", &|_, _| {})
            .await
            .expect("playlist");
        assert_eq!(data.name, "Test List");
        assert_eq!(data.tracks.len(), PLAYLIST_PAGE_SIZE + 1);
        assert_eq!(data.tracks[0].duration, Some(180));
        assert_eq!(data.tracks[0].art.as_deref(), Some("https://img/64.jpg"));
        assert_eq!(
            data.tracks[PLAYLIST_PAGE_SIZE].uri.as_deref(),
            Some("spotify:track:9999999999999999999999")
        );

        let _ = std::fs::remove_dir_all(&dir);
        });
    }
}
