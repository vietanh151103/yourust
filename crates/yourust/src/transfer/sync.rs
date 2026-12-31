//! Persistent Spotify -> YouTube Music sync links and scheduled background checks.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use yourust_source::{MusicSource, PlaylistId, SourceError, TrackId, TrackRating};

use super::matching::{pick_best_match, score_candidate};
use super::spotify::{self, Source, Track as SpTrack, WebPlayerClient};
use super::{
    CHECKING_CONCURRENCY, Dest, PLAYLIST_PART_LIMIT, SEARCH_CONCURRENCY, Search, Transfer,
    fetch_review_candidates, is_auth_expired, run_bounded, search_single_song,
};
use crate::backend::Backend;
use crate::ytmapi::Api;

const LINK_SCHEMA_VERSION: u32 = 1;
const HOUR_SECS: u64 = 3600;
const SYNC_MODE_FILE: &str = "sync_mode.txt";

/// Automatic background check cadence for linked Spotify playlists.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Auto {
    #[default]
    Off,
    Start,
    Hours,
}

impl Auto {
    pub const ALL: [Self; 3] = [Self::Off, Self::Start, Self::Hours];

    fn storage_key(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Start => "start",
            Self::Hours => "6h",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => crate::tr!("sync-auto-off"),
            Self::Start => crate::tr!("sync-auto-start"),
            Self::Hours => crate::tr!("sync-auto-hours"),
        }
    }
}

/// Actionable problem requiring user attention on a linked playlist row.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Problem {
    SpotifySignIn,
    Unreadable,
    PlaylistGone,
}

/// Lightweight UI summary for a persisted sync link.
#[derive(Clone, Debug)]
pub struct Row {
    pub key: String,
    pub name: String,
    pub art: Option<String>,
    pub liked: bool,
    pub playlist: Option<String>,
    pub parts: Vec<String>,
    pub account: (String, String),
    pub songs: usize,
    pub to_review: usize,
    pub last_checked: Option<u64>,
    pub last_added: usize,
    pub last_removed: usize,
    pub remove: bool,
    pub problem: Option<Problem>,
    pub error: Option<String>,
}

/// Destination on YouTube Music bound to a Spotify source.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum LinkDest {
    Playlists { title: String, ids: Vec<String> },
    Liked,
}

/// Track state stored inside a [`Link`].
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct LinkSong {
    pub track: SpTrack,
    pub result: Search,
    /// YouTube video ID actually inserted by this link (`None` if not added or skipped).
    #[serde(default)]
    pub added: Option<String>,
}

/// Persisted association between one Spotify playlist (or Liked Songs) and YouTube Music.
#[derive(Clone, Serialize, Deserialize)]
pub struct Link {
    version: u32,
    pub key: String,
    pub name: String,
    #[serde(default)]
    pub art: Option<String>,
    pub dest: LinkDest,
    pub account: (String, String),
    pub songs: Vec<LinkSong>,
    #[serde(default)]
    pub last_checked: Option<u64>,
    #[serde(default)]
    pub last_added: usize,
    #[serde(default)]
    pub last_removed: usize,
    #[serde(default)]
    pub remove: bool,
    #[serde(default)]
    pub problem: Option<Problem>,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    failures: u32,
    #[serde(default)]
    last_tried: Option<u64>,
}

impl Link {
    pub(super) fn new_link(
        source: &Source,
        name: String,
        art: Option<String>,
        dest: LinkDest,
        account: (String, String),
        songs: Vec<LinkSong>,
    ) -> Self {
        Self {
            version: LINK_SCHEMA_VERSION,
            key: source.key(),
            name,
            art,
            dest,
            account,
            songs,
            last_checked: Some(unix_now()),
            last_added: 0,
            last_removed: 0,
            remove: false,
            problem: None,
            error: None,
            failures: 0,
            last_tried: None,
        }
    }

    pub fn source(&self) -> Source {
        Source::from_key(&self.key)
    }

    pub fn playlist(&self) -> Option<&str> {
        match &self.dest {
            LinkDest::Playlists { ids, .. } => ids.last().map(String::as_str),
            LinkDest::Liked => None,
        }
    }

    pub fn to_review(&self) -> usize {
        self.songs
            .iter()
            .filter(|s| matches!(s.result, Search::Unsure(_)) && s.added.is_none())
            .count()
    }

    fn to_row(&self) -> Row {
        Row {
            key: self.key.clone(),
            name: self.name.clone(),
            art: self.art.clone(),
            liked: self.dest == LinkDest::Liked,
            playlist: self.playlist().map(str::to_owned),
            parts: match &self.dest {
                LinkDest::Playlists { ids, .. } => ids.clone(),
                LinkDest::Liked => Vec::new(),
            },
            account: self.account.clone(),
            songs: self.songs.len(),
            to_review: self.to_review(),
            last_checked: self.last_checked,
            last_added: self.last_added,
            last_removed: self.last_removed,
            remove: self.remove,
            problem: self.problem,
            error: self.error.clone().filter(|_| self.failures >= 3),
        }
    }

    fn is_due(&self, auto: Auto, now_secs: u64, app_started: u64) -> bool {
        if auto == Auto::Off
            || matches!(
                self.problem,
                Some(Problem::Unreadable | Problem::PlaylistGone)
            )
        {
            return false;
        }
        let last = self.last_tried.or(self.last_checked).unwrap_or(0);
        match (self.failures, auto) {
            (0, Auto::Start) => last < app_started,
            (0, _) => now_secs >= last.saturating_add(6 * HOUR_SECS),
            (1, _) => now_secs >= last.saturating_add(HOUR_SECS),
            (2, _) => now_secs >= last.saturating_add(6 * HOUR_SECS),
            _ => now_secs >= last.saturating_add(24 * HOUR_SECS),
        }
    }
}

#[derive(Debug)]
struct DestinationMissing;

impl std::fmt::Display for DestinationMissing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(crate::tr!("sync-playlist-gone"))
    }
}

impl std::error::Error for DestinationMissing {}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn classify_problem(err: &anyhow::Error) -> Option<Problem> {
    err.chain().find_map(|cause| {
        if cause.is::<spotify::SpotifyAuthExpired>() {
            Some(Problem::SpotifySignIn)
        } else if cause.is::<spotify::SpotifyPlaylistNotFound>() {
            Some(Problem::Unreadable)
        } else if cause.is::<DestinationMissing>() {
            Some(Problem::PlaylistGone)
        } else {
            None
        }
    })
}

fn is_not_found_error(err: &anyhow::Error) -> bool {
    err.chain().any(|cause| {
        cause
            .downcast_ref::<SourceError>()
            .is_some_and(|e| matches!(e, SourceError::Http(msg) if msg.contains("404")))
    })
}

fn fallback_track_key(track: &SpTrack) -> String {
    format!(
        "{}|{}|{}",
        track.name.trim().to_lowercase(),
        track.artist_line().trim().to_lowercase(),
        track.duration.unwrap_or(0)
    )
}

/// Reconciles freshly fetched Spotify tracks against prior link records using `spotify:track:...`
/// URIs (with title/artist/duration fallback for records lacking a URI).
///
/// Tracks already seen keep their previous `result` and `added` state so songs the user removed
/// manually on YouTube Music are never re-added.
pub(crate) fn reconcile_songs(
    previous: Vec<LinkSong>,
    fresh: Vec<SpTrack>,
) -> (Vec<LinkSong>, Vec<LinkSong>) {
    let mut uri_buckets: HashMap<String, VecDeque<LinkSong>> = HashMap::new();
    let mut key_buckets: HashMap<String, VecDeque<LinkSong>> = HashMap::new();

    for entry in previous {
        if let Some(uri) = entry.track.uri.clone() {
            uri_buckets.entry(uri).or_default().push_back(entry);
        } else {
            key_buckets
                .entry(fallback_track_key(&entry.track))
                .or_default()
                .push_back(entry);
        }
    }

    let mut updated = Vec::with_capacity(fresh.len());
    for track in fresh {
        let matched = track
            .uri
            .as_deref()
            .and_then(|uri| uri_buckets.get_mut(uri)?.pop_front())
            .or_else(|| {
                key_buckets
                    .get_mut(&fallback_track_key(&track))?
                    .pop_front()
            });
        match matched {
            Some(old) => updated.push(LinkSong { track, ..old }),
            None => updated.push(LinkSong {
                track,
                result: Search::Pending,
                added: None,
            }),
        }
    }

    let removed = uri_buckets
        .into_values()
        .chain(key_buckets.into_values())
        .flatten()
        .collect();
    (updated, removed)
}

/// Identifies YouTube video IDs originally inserted by this link that are no longer on Spotify.
pub(crate) fn removable_video_ids(current: &[LinkSong], gone: &[LinkSong]) -> HashSet<String> {
    let still_needed: HashSet<&str> = current.iter().filter_map(|s| s.added.as_deref()).collect();
    gone.iter()
        .filter_map(|s| s.added.clone())
        .filter(|id| !still_needed.contains(id.as_str()))
        .collect()
}

fn save_link_file(links_dir: &PathBuf, link: &Link) -> Result<()> {
    std::fs::create_dir_all(links_dir)?;
    let path = links_dir.join(format!("{}.json", link.key));
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec(link)?)?;
    std::fs::rename(tmp, path)?;
    Ok(())
}

fn load_links_from_dir(links_dir: &PathBuf) -> Vec<Link> {
    let Ok(entries) = std::fs::read_dir(links_dir) else {
        return Vec::new();
    };
    let mut links: Vec<Link> = entries
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|ext| ext == "json"))
        .filter_map(|e| std::fs::read(e.path()).ok())
        .filter_map(|bytes| serde_json::from_slice::<Link>(&bytes).ok())
        .filter(|link| link.version == LINK_SCHEMA_VERSION)
        .collect();
    links.sort_by_key(|l| l.name.to_lowercase());
    links
}

impl Transfer {
    fn links_dir(&self) -> PathBuf {
        self.transfers_dir().join("links")
    }

    pub(super) fn load_links_and_mode(&self) -> Vec<Link> {
        let links = load_links_from_dir(&self.links_dir());
        *self.rows.lock().unwrap_or_else(|e| e.into_inner()) =
            links.iter().map(Link::to_row).collect();

        let mode_path = self.transfers_dir().join(SYNC_MODE_FILE);
        let stored = std::fs::read_to_string(mode_path).ok();
        let mode = Auto::ALL
            .into_iter()
            .find(|a| Some(a.storage_key()) == stored.as_deref().map(str::trim))
            .unwrap_or(Auto::Hours);
        self.auto_mode.store(mode as u8, Ordering::Relaxed);
        links
    }

    pub fn auto(&self) -> Auto {
        let raw = self.auto_mode.load(Ordering::Relaxed) as usize;
        Auto::ALL[raw % Auto::ALL.len()]
    }

    pub fn set_auto(&self, auto: Auto) {
        self.auto_mode.store(auto as u8, Ordering::Relaxed);
        let res = std::fs::create_dir_all(self.transfers_dir()).and_then(|()| {
            std::fs::write(
                self.transfers_dir().join(SYNC_MODE_FILE),
                auto.storage_key(),
            )
        });
        if let Err(err) = res {
            log::warn!("failed to save Spotify sync cadence: {err}");
        }
    }

    pub fn rows(&self) -> Vec<Row> {
        self.rows.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn checking(&self) -> Option<String> {
        self.checking
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn take_notices(&self) -> Vec<String> {
        std::mem::take(&mut *self.notices.lock().unwrap_or_else(|e| e.into_inner()))
    }

    pub fn own(row: &Row, api: &Api) -> bool {
        api.account_scope()
            .is_some_and(|scope| scope == row.account)
    }

    fn owns_link(&self, link: &Link, api: &Api) -> bool {
        api.account_scope()
            .is_some_and(|scope| scope == link.account)
    }

    pub fn row_for_playlist(&self, id: &str, api: &Api) -> Option<Row> {
        let scope = api.account_scope()?;
        let target = id.trim().strip_prefix("VL").unwrap_or(id.trim());
        self.rows
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .find(|row| {
                row.account == scope
                    && row
                        .parts
                        .iter()
                        .any(|p| p.trim().strip_prefix("VL").unwrap_or(p.trim()) == target)
            })
            .cloned()
    }

    pub fn needs_you(&self, api: &Api) -> Option<Row> {
        let scope = api.account_scope()?;
        self.rows
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .find(|row| row.account == scope && (row.to_review > 0 || row.problem.is_some()))
            .cloned()
    }

    pub(super) fn get_link(&self, key: &str) -> Option<Link> {
        self.links
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .find(|l| l.key == key)
            .cloned()
    }

    pub(super) fn upsert_link(&self, link: Link) {
        if let Err(err) = save_link_file(&self.links_dir(), &link) {
            log::warn!("failed to persist Spotify sync link: {err:#}");
        }
        let mut links = self.links.lock().unwrap_or_else(|e| e.into_inner());
        match links.iter_mut().find(|l| l.key == link.key) {
            Some(slot) => *slot = link,
            None => {
                links.push(link);
                links.sort_by_key(|l| l.name.to_lowercase());
            }
        }
        *self.rows.lock().unwrap_or_else(|e| e.into_inner()) =
            links.iter().map(Link::to_row).collect();
    }

    pub fn unlink(&self, key: &str) {
        let _ = std::fs::remove_file(self.links_dir().join(format!("{key}.json")));
        let mut links = self.links.lock().unwrap_or_else(|e| e.into_inner());
        links.retain(|l| l.key != key);
        *self.rows.lock().unwrap_or_else(|e| e.into_inner()) =
            links.iter().map(Link::to_row).collect();
    }

    pub fn set_remove(&self, key: &str, remove: bool) {
        if let Some(mut link) = self.get_link(key)
            && link.dest != LinkDest::Liked
        {
            link.remove = remove;
            self.upsert_link(link);
        }
    }

    pub fn adopt_link(&self, key: &str, api: &Api) {
        if let (Some(mut link), Some(scope)) = (self.get_link(key), api.account_scope()) {
            link.account = scope;
            link.problem = None;
            link.error = None;
            link.failures = 0;
            self.upsert_link(link);
        }
    }

    pub(super) fn reset_links_waiting_for_spotify(&self) {
        let waiting: Vec<Link> = self
            .links
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .filter(|l| l.problem == Some(Problem::SpotifySignIn))
            .cloned()
            .collect();
        for mut link in waiting {
            link.problem = None;
            link.error = None;
            link.failures = 0;
            link.last_tried = None;
            self.upsert_link(link);
        }
    }

    pub fn check_link(self: &Arc<Self>, backend: &Backend, key: &str) {
        let this = self.clone();
        let backend_c = backend.clone();
        let key_owned = key.to_owned();
        backend.spawn(async move {
            this.execute_check(&backend_c, &key_owned, false).await;
        });
    }

    pub fn review_link(self: &Arc<Self>, backend: &Backend, key: &str) {
        let Some(link) = self.get_link(key) else {
            return;
        };
        if self.checking().is_some() || !self.owns_link(&link, &backend.api()) {
            return;
        }
        let dest = match &link.dest {
            LinkDest::Playlists { title, .. } => Dest::Playlist(title.clone()),
            LinkDest::Liked => Dest::Liked,
        };
        self.start_internal(backend, link.source(), dest, false, false, true);
    }

    pub(super) fn collect_review_songs(&self, key: &str) -> Result<(Link, Vec<usize>)> {
        let link = self
            .get_link(key)
            .context("linked Spotify playlist not found")?;
        let indices: Vec<usize> = link
            .songs
            .iter()
            .enumerate()
            .filter(|(_, s)| matches!(s.result, Search::Unsure(_)) && s.added.is_none())
            .map(|(idx, _)| idx)
            .collect();
        ensure!(
            !indices.is_empty(),
            "{}",
            crate::tr!("sync-nothing-to-review")
        );
        Ok((link, indices))
    }

    pub(super) fn apply_review_decisions(&self, key: &str, updates: Vec<(usize, Search)>) {
        let Some(mut link) = self.get_link(key) else {
            return;
        };
        for (idx, result) in updates {
            let Some(song) = link.songs.get_mut(idx) else {
                continue;
            };
            match result {
                Search::Found(track) | Search::Unsure(track) => {
                    song.added = Some(track.id.clone());
                    song.result = Search::Found(track);
                }
                other => song.result = other,
            }
        }
        self.upsert_link(link);
    }

    pub fn ensure_schedule(self: &Arc<Self>, backend: &Backend) {
        if self.scheduled.swap(true, Ordering::AcqRel) {
            return;
        }
        let this = self.clone();
        let backend_c = backend.clone();
        let app_started = unix_now();
        backend.spawn(async move {
            tokio::time::sleep(Duration::from_secs(10)).await;
            loop {
                let due_key = {
                    let api = backend_c.api();
                    let mode = this.auto();
                    let now_secs = unix_now();
                    this.links
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .iter()
                        .find(|l| this.owns_link(l, &api) && l.is_due(mode, now_secs, app_started))
                        .map(|l| l.key.clone())
                };
                match due_key.filter(|_| !this.running()) {
                    Some(key) => {
                        this.execute_check(&backend_c, &key, true).await;
                        tokio::time::sleep(Duration::from_secs(5 + (unix_now() % 7))).await;
                    }
                    None => {
                        tokio::time::sleep(Duration::from_secs(60)).await;
                    }
                }
            }
        });
    }

    async fn execute_check(&self, backend: &Backend, key: &str, scheduled: bool) {
        if self.running() {
            return;
        }
        {
            let mut active = self.checking.lock().unwrap_or_else(|e| e.into_inner());
            if active.is_some() {
                return;
            }
            *active = Some(key.to_owned());
        }
        self.wake_ui();

        let outcome = self.sync_once(backend, key).await;
        if let Some(mut link) = self.get_link(key) {
            link.last_tried = Some(unix_now());
            match outcome {
                Ok(()) => {
                    link.problem = None;
                    link.error = None;
                    link.failures = 0;
                    let dest_label = match &link.dest {
                        LinkDest::Playlists { title, .. } => title.clone(),
                        LinkDest::Liked => crate::tr!("transfer-liked-songs").to_owned(),
                    };
                    if scheduled && link.last_added > 0 {
                        self.notices
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .push(crate::tr!(
                                "sync-notice",
                                count = link.last_added,
                                name = dest_label.as_str()
                            ));
                    }
                    if scheduled && link.last_removed > 0 {
                        self.notices
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .push(crate::tr!(
                                "sync-notice-removed",
                                count = link.last_removed,
                                name = dest_label.as_str()
                            ));
                    }
                }
                Err(err) => {
                    log::warn!("spotify sync failed: {err:#}");
                    link.problem = classify_problem(&err);
                    link.failures = link.failures.saturating_add(1);
                    link.error = Some(err.to_string());
                    if !scheduled && link.problem.is_none() {
                        self.notices
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .push(err.to_string());
                    }
                }
            }
            self.upsert_link(link);
        }

        *self.checking.lock().unwrap_or_else(|e| e.into_inner()) = None;
        self.wake_ui();
    }

    async fn sync_once(&self, backend: &Backend, key: &str) -> Result<()> {
        let mut link = self.get_link(key).context("sync link does not exist")?;
        let api = backend.api();
        let epoch = api.epoch();
        ensure!(
            self.owns_link(&link, &api),
            "{}",
            crate::tr!("sync-error-other-account")
        );

        let source = link.source();
        let sp_dc = self.load_sp_dc();
        if sp_dc.is_none() && source == Source::Liked {
            return Err(anyhow::Error::new(spotify::SpotifyAuthExpired));
        }

        let client = WebPlayerClient::connect(sp_dc.as_deref(), &self.data_dir).await?;
        let data = match &source {
            Source::Playlist(id) => client.read_playlist(id, &|_, _| {}).await?,
            Source::Liked => client.read_liked(&|_, _| {}).await?,
        };
        if source != Source::Liked {
            link.name = data.name;
        }
        if data.art.is_some() {
            link.art = data.art;
        }
        ensure!(
            !(link.remove && data.tracks.is_empty() && !link.songs.is_empty()),
            "{}",
            crate::tr!("sync-error-empty")
        );

        let (reconciled, gone) = reconcile_songs(std::mem::take(&mut link.songs), data.tracks);
        link.songs = reconciled;

        let mut removed_count = 0usize;
        if link.remove
            && let LinkDest::Playlists { ids: parts, .. } = &link.dest
        {
            let mut drop_ids = removable_video_ids(&link.songs, &gone);
            if !drop_ids.is_empty() {
                ensure!(
                    api.epoch() == epoch,
                    "{}",
                    crate::tr!("transfer-error-account-changed")
                );
                for part_id in parts {
                    let existing = {
                        let b = backend.clone();
                        let pid = part_id.clone();
                        tokio::task::spawn_blocking(move || {
                            b.with_transfer_account(epoch, |ytm| {
                                Ok(ytm.get_playlist_full(&PlaylistId(pid), PLAYLIST_PART_LIMIT)?)
                            })
                        })
                        .await
                        .context("playlist read worker panicked")?
                    };
                    let detail = match existing {
                        Ok(d) => d,
                        Err(e) if is_not_found_error(&e) => {
                            return Err(anyhow::Error::new(DestinationMissing));
                        }
                        Err(e) => return Err(e.context(crate::tr!("sync-error-remove"))),
                    };
                    let to_delete: Vec<(String, String)> = detail
                        .tracks
                        .iter()
                        .zip(detail.set_video_ids.iter().chain(std::iter::repeat(&None)))
                        .filter_map(|(t, set_opt)| {
                            if drop_ids.remove(&t.id.0) {
                                Some((t.id.0.clone(), set_opt.clone().unwrap_or_default()))
                            } else {
                                None
                            }
                        })
                        .collect();
                    for chunk in to_delete.chunks(200) {
                        let b = backend.clone();
                        let pid = part_id.clone();
                        let items = chunk.to_vec();
                        tokio::task::spawn_blocking(move || {
                            b.with_transfer_account(epoch, |ytm| {
                                Ok(ytm.remove_playlist_items(&PlaylistId(pid), &items)?)
                            })
                        })
                        .await
                        .context("playlist remove worker panicked")?
                        .with_context(|| crate::tr!("sync-error-remove"))?;
                        removed_count += chunk.len();
                    }
                }
            }
        }

        let pending: Vec<(usize, SpTrack)> = link
            .songs
            .iter()
            .enumerate()
            .filter(|(_, s)| s.result == Search::Pending)
            .map(|(i, s)| (i, s.track.clone()))
            .collect();

        let pending_owned: Vec<(usize, SpTrack, Backend, u64)> = pending
            .into_iter()
            .map(|(idx, sp_track)| (idx, sp_track, backend.clone(), epoch))
            .collect();
        let search_outcomes = run_bounded(
            pending_owned,
            SEARCH_CONCURRENCY,
            |(idx, sp_track, b, ep)| async move {
                let first = match search_single_song(&b, ep, &sp_track).await {
                    Ok(Some((hit, true))) => return (idx, Ok(Search::Found(hit))),
                    Ok(Some((hit, false))) => Search::Unsure(hit),
                    Ok(None) => Search::Missing,
                    Err(err) => return (idx, Err(err)),
                };
                let cands = fetch_review_candidates(&b, ep, &sp_track, CHECKING_CONCURRENCY)
                    .await
                    .unwrap_or_default();
                let songs_only: Vec<_> = cands
                    .into_iter()
                    .filter(|(_, is_video)| !*is_video)
                    .map(|(track, _)| track)
                    .collect();
                let refined = match pick_best_match(&songs_only, &sp_track) {
                    Some((hit, true)) => Search::Found(hit),
                    Some((hit, false))
                        if first.track().is_none_or(|cur| {
                            score_candidate(&hit, &sp_track) > score_candidate(cur, &sp_track)
                        }) =>
                    {
                        Search::Unsure(hit)
                    }
                    _ => first,
                };
                (idx, Ok(refined))
            },
        )
        .await;

        for (idx, res) in search_outcomes {
            match res {
                Ok(result) => link.songs[idx].result = result,
                Err(err) if is_auth_expired(&err) => {
                    return Err(err.context(crate::tr!("transfer-error-signed-out")));
                }
                Err(err) => log::debug!("sync search skipped for retry: {err:#}"),
            }
        }

        let mut already_added: HashSet<String> =
            link.songs.iter().filter_map(|s| s.added.clone()).collect();
        let new_matches: Vec<(usize, String)> = link
            .songs
            .iter()
            .enumerate()
            .filter(|(_, s)| s.added.is_none())
            .filter_map(|(i, s)| match &s.result {
                Search::Found(track) => Some((i, track.id.clone())),
                _ => None,
            })
            .collect();
        let unique_new_ids: Vec<String> = new_matches
            .iter()
            .map(|(_, id)| id.clone())
            .filter(|id| already_added.insert(id.clone()))
            .collect();

        ensure!(
            api.epoch() == epoch,
            "{}",
            crate::tr!("transfer-error-account-changed")
        );

        let mut created_part = false;
        if !unique_new_ids.is_empty() {
            match &mut link.dest {
                LinkDest::Playlists { title, ids: parts } => {
                    let existing_count = already_added.len().saturating_sub(unique_new_ids.len());
                    let mut remaining_room =
                        (PLAYLIST_PART_LIMIT * parts.len()).saturating_sub(existing_count);
                    for chunk in unique_new_ids.chunks(200) {
                        let (fits, overflow) = chunk.split_at(remaining_room.min(chunk.len()));
                        if !fits.is_empty()
                            && let Some(part_id) = parts.last().cloned()
                        {
                            let b = backend.clone();
                            let add_vec = fits.to_vec();
                            let res = tokio::task::spawn_blocking(move || {
                                b.with_transfer_account(epoch, |ytm| {
                                    Ok(ytm.add_playlist_items(
                                        &PlaylistId(part_id),
                                        &add_vec,
                                        true,
                                    )?)
                                })
                            })
                            .await
                            .context("playlist add worker panicked")?;
                            if let Err(err) = res {
                                return Err(if is_not_found_error(&err) {
                                    anyhow::Error::new(DestinationMissing)
                                } else {
                                    err.context(crate::tr!("transfer-error-add"))
                                });
                            }
                            remaining_room = remaining_room.saturating_sub(fits.len());
                        }
                        if !overflow.is_empty() {
                            let part_title = if parts.is_empty() {
                                title.clone()
                            } else {
                                format!("{title} ({})", parts.len() + 1)
                            };
                            let b = backend.clone();
                            let ov = overflow.to_vec();
                            let new_id = tokio::task::spawn_blocking(move || {
                                b.with_transfer_account(epoch, |ytm| {
                                    Ok(ytm.create_playlist(&part_title, &ov)?.0)
                                })
                            })
                            .await
                            .context("playlist create worker panicked")?
                            .with_context(|| crate::tr!("transfer-error-create"))?;
                            parts.push(new_id);
                            created_part = true;
                            remaining_room = PLAYLIST_PART_LIMIT.saturating_sub(overflow.len());
                        }
                    }
                }
                LinkDest::Liked => {
                    let like_lock = backend.like_lock();
                    let _guard = like_lock.lock().await;
                    let liked_set: HashSet<String> = {
                        let b = backend.clone();
                        tokio::task::spawn_blocking(move || {
                            b.with_transfer_account(epoch, |ytm| {
                                Ok(ytm.get_playlist_full(&PlaylistId("LM".into()), 20_000)?)
                            })
                        })
                        .await
                        .context("liked songs read worker panicked")?
                        .with_context(|| crate::tr!("transfer-error-read-liked"))?
                        .tracks
                        .into_iter()
                        .map(|t| t.id.0)
                        .collect()
                    };
                    for vid in unique_new_ids
                        .iter()
                        .rev()
                        .filter(|id| !liked_set.contains(*id))
                    {
                        let b = backend.clone();
                        let video = vid.clone();
                        tokio::task::spawn_blocking(move || {
                            b.with_transfer_account(epoch, |ytm| {
                                Ok(ytm.set_track_rating(&TrackId(video), TrackRating::Like)?)
                            })
                        })
                        .await
                        .context("like worker panicked")?
                        .with_context(|| crate::tr!("transfer-error-like"))?;
                        tokio::time::sleep(Duration::from_millis(350)).await;
                    }
                }
            }
        }

        for (idx, id) in new_matches {
            link.songs[idx].added = Some(id);
        }
        link.last_added = unique_new_ids.len();
        link.last_removed = removed_count;
        link.last_checked = Some(unix_now());
        let refresh_library = created_part
            || (matches!(link.dest, LinkDest::Playlists { .. })
                && (link.last_added > 0 || link.last_removed > 0));
        let refresh_liked = link.dest == LinkDest::Liked && link.last_added > 0;
        self.upsert_link(link);
        if refresh_library {
            self.mark_library_dirty();
        }
        if refresh_liked {
            self.mark_liked_dirty();
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Track as YtTrack;

    fn sp(name: &str, uri: Option<&str>) -> SpTrack {
        SpTrack {
            name: name.into(),
            artists: vec!["Artist".into()],
            local: false,
            art: None,
            duration: Some(195),
            uri: uri.map(str::to_owned),
        }
    }

    fn added_song(name: &str, uri: Option<&str>, vid: &str) -> LinkSong {
        LinkSong {
            track: sp(name, uri),
            result: Search::Found(YtTrack {
                id: vid.into(),
                ..Default::default()
            }),
            added: Some(vid.into()),
        }
    }

    #[test]
    fn reconcile_keeps_existing_matches_and_never_readds_removed_yt_songs() {
        let mut user_removed = added_song("Deleted On YT", Some("spotify:track:1"), "yt1");
        user_removed.added = Some("yt1".into());
        let old = vec![
            user_removed,
            added_song("Removed On Spotify", Some("spotify:track:9"), "yt9"),
        ];
        let fresh = vec![
            sp("New Track", Some("spotify:track:2")),
            sp("Deleted On YT", Some("spotify:track:1")),
        ];
        let (reconciled, gone) = reconcile_songs(old, fresh);
        assert_eq!(reconciled.len(), 2);
        assert_eq!(reconciled[0].result, Search::Pending);
        assert_eq!(reconciled[0].added, None);
        assert_eq!(reconciled[1].added.as_deref(), Some("yt1"));
        assert_eq!(gone.len(), 1);
        assert_eq!(
            removable_video_ids(&reconciled, &gone),
            HashSet::from(["yt9".into()])
        );
    }

    #[test]
    fn link_persistence_roundtrip_and_auto_mode() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/test-tmp")
            .join(format!("spotify-sync-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("mkdir");

        let transfer = Transfer::new(&dir, Arc::new(|| {}));
        assert_eq!(transfer.auto(), Auto::Hours);
        transfer.set_auto(Auto::Start);

        let link = Link::new_link(
            &Source::Playlist("37i9dQZF1DXcBWIGoYBM5M".into()),
            "Road Trip".into(),
            None,
            LinkDest::Playlists {
                title: "Road Trip from Spotify".into(),
                ids: vec!["PL_1".into()],
            },
            ("fp1".into(), "".into()),
            vec![added_song("Track A", Some("spotify:track:abc"), "ytA")],
        );
        transfer.upsert_link(link);

        let reopened = Transfer::new(&dir, Arc::new(|| {}));
        assert_eq!(reopened.auto(), Auto::Start);
        let rows = reopened.rows();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].name, "Road Trip");
        assert_eq!(rows[0].parts, vec!["PL_1"]);
        assert_eq!(rows[0].songs, 1);

        reopened.unlink("37i9dQZF1DXcBWIGoYBM5M");
        assert!(reopened.rows().is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn schedule_due_logic_and_problem_mapping() {
        let started = 1_000_000u64;
        let now_secs = started + 120;
        let mut link = Link::new_link(
            &Source::Liked,
            "Liked Songs".into(),
            None,
            LinkDest::Liked,
            ("fp".into(), "".into()),
            Vec::new(),
        );
        link.last_checked = Some(started - 5);
        assert!(!link.is_due(Auto::Off, now_secs, started));
        assert!(link.is_due(Auto::Start, now_secs, started));
        assert!(!link.is_due(Auto::Hours, now_secs, started));
        assert!(link.is_due(Auto::Hours, started - 5 + 6 * HOUR_SECS, started));

        link.failures = 1;
        link.last_tried = Some(now_secs);
        assert!(!link.is_due(Auto::Hours, now_secs + HOUR_SECS - 1, started));
        assert!(link.is_due(Auto::Start, now_secs + HOUR_SECS, started));

        link.problem = Some(Problem::PlaylistGone);
        assert!(!link.is_due(Auto::Hours, u64::MAX / 2, 0));
        assert_eq!(
            classify_problem(&anyhow::Error::new(spotify::SpotifyAuthExpired)),
            Some(Problem::SpotifySignIn)
        );
        assert_eq!(
            classify_problem(&anyhow::Error::new(spotify::SpotifyPlaylistNotFound)),
            Some(Problem::Unreadable)
        );
    }
}
