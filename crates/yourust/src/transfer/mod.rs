//! Spotify -> YouTube Music playlist and Liked Songs importer with resumable progress
//! and automatic synchronization.

mod matching;
pub mod spotify;
pub mod sync;

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use tokio::sync::{Notify, Semaphore};
use yourust_platform::SessionStore;
use yourust_source::{MusicSource, PlaylistId, SourceError, TrackId, TrackRating};

use crate::backend::Backend;
use crate::model::Track as YtTrack;
use crate::ytmapi::Api;
use matching::{build_queries, pick_best_match, score_candidate};
use spotify::{Source, Track as SpTrack, WebPlayerClient};

pub(crate) const SEARCH_CONCURRENCY: usize = 16;
pub(crate) const CHECKING_CONCURRENCY: usize = 8;
pub(crate) const PLAYLIST_PART_LIMIT: usize = 5_000;
const AUTO_SAVE_INTERVAL: Duration = Duration::from_secs(5);
const SAVED_SCHEMA_VERSION: u32 = 1;
const LIKE_PACE: Duration = Duration::from_millis(350);

/// Matching outcome for a single Spotify track.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Search {
    Pending,
    Found(YtTrack),
    Unsure(YtTrack),
    Missing,
    Skipped,
}

impl Search {
    pub fn track(&self) -> Option<&YtTrack> {
        match self {
            Self::Found(t) | Self::Unsure(t) => Some(t),
            _ => None,
        }
    }
}

/// Target destination on YouTube Music.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Dest {
    Playlist(String),
    Liked,
}

/// Lifecycle phase of an active import or review job.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Phase {
    Reading,
    Searching,
    Checking,
    Review,
    Saving,
    Done,
    Failed(String),
}

impl Phase {
    pub fn running(&self) -> bool {
        !matches!(self, Self::Done | Self::Failed(_))
    }
}

/// Ambiguous match awaiting user confirmation or override.
pub struct Doubt {
    pub index: usize,
    pub candidates: Vec<YtTrack>,
    pub videos: Vec<bool>,
    pub decision: Option<Decision>,
    pub loading: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Decision {
    Keep,
    Pick(usize),
    Skip,
}

/// Summary displayed after a transfer completes.
#[derive(Clone, Debug)]
pub struct Summary {
    pub added: usize,
    pub duplicates: usize,
    pub already: usize,
    pub playlists: Vec<String>,
    pub elapsed: Duration,
}

/// Live progress snapshot read by the egui transfer page and sidebar card.
pub struct Job {
    pub waiting: bool,
    pub source: Source,
    pub name: String,
    pub dest: Dest,
    pub phase: Phase,
    pub read: (usize, usize),
    pub read_secs: Option<f32>,
    pub tracks: Vec<SpTrack>,
    pub results: Vec<Search>,
    pub not_songs: usize,
    search_started: Option<(Instant, usize)>,
    pub doubts: Vec<Doubt>,
    pub saving: (usize, usize),
    pub redo: Option<(usize, usize)>,
    pub summary: Option<Summary>,
    pub paused: bool,
    started: Instant,
    created: Vec<String>,
    added: usize,
    liked: usize,
    reviewed: bool,
    art: Option<String>,
    pub sync: bool,
    pub review: bool,
    link_song_indices: Vec<usize>,
}

impl Job {
    pub fn searched(&self) -> usize {
        self.results
            .iter()
            .filter(|r| **r != Search::Pending)
            .count()
    }

    pub fn count(&self, pred: impl Fn(&Search) -> bool) -> usize {
        self.results.iter().filter(|r| pred(r)).count()
    }

    pub fn eta(&self) -> Option<u64> {
        let (started_at, pending_at_start) = self.search_started?;
        let remaining = self.results.len().saturating_sub(self.searched());
        let done = pending_at_start.saturating_sub(remaining);
        let elapsed = started_at.elapsed().as_secs_f64();
        (done >= 8 && elapsed > 1.0)
            .then(|| (remaining as f64 * elapsed / done as f64).ceil() as u64)
    }

    pub fn current_doubt(&self) -> Option<usize> {
        self.doubts.iter().position(|d| d.decision.is_none())
    }
}

/// Identifies playlist titles that map naturally to Liked Music.
pub fn is_likes(name: &str) -> bool {
    let lower = name.trim().to_lowercase();
    matches!(lower.as_str(), "liked songs" | "likes")
}

/// Signed-in Spotify account state.
#[derive(Clone, Debug)]
pub enum Account {
    Unknown,
    SignedOut,
    Loading,
    SignedIn {
        name: String,
        library: Vec<spotify::Entry>,
    },
    Failed(String),
}

/// Metadata for a previously interrupted transfer saved on disk.
#[derive(Clone, Debug)]
pub struct Resumable {
    pub source: Source,
    pub name: String,
    pub dest: Dest,
    pub searched: usize,
    pub total: usize,
}

pub type Lookup = (String, Option<Result<spotify::Entry, String>>);

#[derive(Serialize, Deserialize)]
struct SavedProgress {
    version: u32,
    key: String,
    name: String,
    dest: Dest,
    tracks: Vec<SpTrack>,
    results: Vec<Search>,
    not_songs: usize,
    created: Vec<String>,
    #[serde(default)]
    added: usize,
    #[serde(default)]
    liked: usize,
    #[serde(default)]
    reviewed: bool,
    #[serde(default)]
    sync: bool,
}

fn lock_unpoisoned<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Coordinator owning Spotify authentication, transfer jobs, resumable progress, and sync links.
pub struct Transfer {
    pub job: Mutex<Option<Job>>,
    pub account: Mutex<Account>,
    pub resumable: Mutex<Option<Resumable>>,
    pub lookup: Mutex<Option<Lookup>>,
    pub signing_in: AtomicBool,
    links: Mutex<Vec<sync::Link>>,
    rows: Mutex<Vec<sync::Row>>,
    auto_mode: AtomicU8,
    scheduled: AtomicBool,
    notices: Mutex<Vec<String>>,
    checking: Mutex<Option<String>>,
    library_dirty: AtomicBool,
    liked_dirty: AtomicBool,
    account_gen: AtomicU64,
    cancelled: AtomicBool,
    pinned: Mutex<Option<(Arc<Api>, u64)>>,
    review_notify: Notify,
    store: SessionStore,
    data_dir: PathBuf,
    wake: Arc<dyn Fn() + Send + Sync>,
}

impl Transfer {
    pub fn new(data_dir: &Path, wake: Arc<dyn Fn() + Send + Sync>) -> Arc<Self> {
        let store = SessionStore::spotify(data_dir);
        let initial_account = if store.status().signed_in {
            Account::Unknown
        } else {
            Account::SignedOut
        };
        let this = Arc::new(Self {
            job: Mutex::new(None),
            account: Mutex::new(initial_account),
            resumable: Mutex::new(None),
            lookup: Mutex::new(None),
            signing_in: AtomicBool::new(false),
            links: Mutex::new(Vec::new()),
            rows: Mutex::new(Vec::new()),
            auto_mode: AtomicU8::new(sync::Auto::Hours as u8),
            scheduled: AtomicBool::new(false),
            notices: Mutex::new(Vec::new()),
            checking: Mutex::new(None),
            library_dirty: AtomicBool::new(false),
            liked_dirty: AtomicBool::new(false),
            account_gen: AtomicU64::new(0),
            cancelled: AtomicBool::new(false),
            pinned: Mutex::new(None),
            review_notify: Notify::new(),
            store,
            data_dir: data_dir.to_owned(),
            wake,
        });
        *lock_unpoisoned(&this.resumable) = this.find_latest_resumable();
        let links = this.load_links_and_mode();
        *lock_unpoisoned(&this.links) = links;
        this
    }

    pub(super) fn transfers_dir(&self) -> PathBuf {
        self.data_dir.join("transfers")
    }

    pub(super) fn wake_ui(&self) {
        (self.wake)();
    }

    pub(super) fn mark_library_dirty(&self) {
        self.library_dirty.store(true, Ordering::Release);
    }

    pub(super) fn mark_liked_dirty(&self) {
        self.liked_dirty.store(true, Ordering::Release);
    }

    pub fn take_library_dirty(&self) -> bool {
        self.library_dirty.swap(false, Ordering::AcqRel)
    }

    pub fn take_liked_dirty(&self) -> bool {
        self.liked_dirty.swap(false, Ordering::AcqRel)
    }

    /// Directory used exclusively by the isolated Spotify WebView2 sign-in window.
    pub fn spotify_profile(&self) -> PathBuf {
        self.data_dir.join("webview-spotify")
    }

    pub(super) fn load_sp_dc(&self) -> Option<String> {
        self.store
            .load_secret()
            .ok()
            .flatten()
            .map(|(text, _)| text.trim().to_owned())
            .filter(|s| !s.is_empty())
    }

    pub fn running(&self) -> bool {
        lock_unpoisoned(&self.job)
            .as_ref()
            .is_some_and(|j| j.phase.running())
    }

    /// Saves or removes the Spotify `sp_dc` cookie in Windows Credential Manager (`YouRust:spotify_sp_dc`).
    pub fn set_cookie(self: &Arc<Self>, sp_dc: Option<String>, backend: &Backend) {
        match sp_dc.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()) {
            Some(cookie) => {
                if let Err(err) = self.store.save_secret(&cookie) {
                    *lock_unpoisoned(&self.account) = Account::Failed(crate::tr!(
                        "transfer-error-save-sign-in",
                        error = err.to_string()
                    ));
                    self.wake_ui();
                    return;
                }
                self.reset_links_waiting_for_spotify();
                self.load_account(backend);
            }
            None => {
                self.account_gen.fetch_add(1, Ordering::AcqRel);
                let _ = self.store.clear_session();
                crate::login::forget(&self.spotify_profile());
                *lock_unpoisoned(&self.account) = Account::SignedOut;
                self.wake_ui();
            }
        }
    }

    pub fn ensure_account(self: &Arc<Self>, backend: &Backend) {
        if matches!(*lock_unpoisoned(&self.account), Account::Unknown) {
            self.load_account(backend);
        }
    }

    pub fn load_account(self: &Arc<Self>, backend: &Backend) {
        let Some(cookie) = self.load_sp_dc() else {
            *lock_unpoisoned(&self.account) = Account::SignedOut;
            return;
        };
        *lock_unpoisoned(&self.account) = Account::Loading;
        let generation = self.account_gen.fetch_add(1, Ordering::AcqRel) + 1;
        let this = self.clone();
        backend.spawn(async move {
            let result = async {
                let client = WebPlayerClient::connect(Some(&cookie), &this.data_dir).await?;
                client.account().await
            }
            .await;
            if this.account_gen.load(Ordering::Acquire) != generation {
                return;
            }
            let next_state = match result {
                Ok(acc) => Account::SignedIn {
                    name: acc.name,
                    library: acc.library,
                },
                Err(err) if err.is::<spotify::SpotifyAuthExpired>() => {
                    let _ = this.store.clear_session();
                    Account::Failed(err.to_string())
                }
                Err(err) => {
                    log::warn!("spotify account load failed: {err:#}");
                    Account::Failed(crate::tr!(
                        "transfer-error-read-library",
                        error = err.to_string()
                    ))
                }
            };
            *lock_unpoisoned(&this.account) = next_state;
            this.wake_ui();
        });
    }

    /// Resolves a pasted Spotify playlist link or `/collection/tracks` URL once per input string.
    pub fn look_up(self: &Arc<Self>, backend: &Backend, raw_link: &str) {
        let link = raw_link.trim().to_owned();
        {
            let mut slot = lock_unpoisoned(&self.lookup);
            if slot.as_ref().is_some_and(|(cur, _)| *cur == link) {
                return;
            }
            if link.is_empty() {
                *slot = None;
                return;
            }
            let parsed = match Source::parse(&link) {
                Ok(src) => src,
                Err(err) => {
                    *slot = Some((link, Some(Err(err.to_string()))));
                    return;
                }
            };
            if parsed == Source::Liked {
                let entry = spotify::Entry {
                    source: Source::Liked,
                    name: crate::tr!("transfer-liked-songs").to_owned(),
                    owner: String::new(),
                    count: None,
                    art: None,
                };
                *slot = Some((link, Some(Ok(entry))));
                return;
            }
            *slot = Some((link.clone(), None));
        }

        let this = self.clone();
        backend.spawn(async move {
            let outcome = async {
                let Source::Playlist(id) = Source::parse(&link)? else {
                    bail!("{}", crate::tr!("transfer-error-not-playlist-link"));
                };
                let cookie = this.load_sp_dc();
                let client = WebPlayerClient::connect(cookie.as_deref(), &this.data_dir).await?;
                client.playlist_info(&id).await
            }
            .await
            .map_err(|e| e.to_string());

            let mut slot = lock_unpoisoned(&this.lookup);
            if slot.as_ref().is_some_and(|(cur, _)| *cur == link) {
                *slot = Some((link, Some(outcome)));
            }
            drop(slot);
            this.wake_ui();
        });
    }

    pub fn set_paused(&self, paused: bool) {
        if let Some(job) = lock_unpoisoned(&self.job).as_mut() {
            job.paused = paused;
        }
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
        self.review_notify.notify_one();
    }

    pub fn dismiss(&self) {
        let mut slot = lock_unpoisoned(&self.job);
        if slot.as_ref().is_some_and(|j| !j.phase.running()) {
            *slot = None;
        }
    }

    pub fn decide(&self, doubt_idx: usize, decision: Decision) {
        let mut slot = lock_unpoisoned(&self.job);
        let Some(job) = slot.as_mut() else { return };
        if let Some(doubt) = job.doubts.get_mut(doubt_idx) {
            doubt.decision = Some(decision);
            if job.current_doubt().is_none() {
                self.review_notify.notify_one();
            }
        }
    }

    pub fn decide_with(&self, doubt_idx: usize, track: YtTrack) {
        {
            let mut slot = lock_unpoisoned(&self.job);
            let Some(job) = slot.as_mut().filter(|j| j.phase == Phase::Review) else {
                return;
            };
            let Some(doubt) = job.doubts.get_mut(doubt_idx) else {
                return;
            };
            let pos = match doubt.candidates.iter().position(|c| c.id == track.id) {
                Some(idx) => idx,
                None => {
                    doubt.videos.push(track.video || track.album.is_none());
                    doubt.candidates.push(track);
                    doubt.candidates.len() - 1
                }
            };
            doubt.loading = false;
            doubt.decision = Some(Decision::Pick(pos));
            if job.current_doubt().is_none() {
                self.review_notify.notify_one();
            }
        }
        self.wake_ui();
    }

    pub fn edit_match(self: &Arc<Self>, backend: &Backend, track_idx: usize) -> Option<usize> {
        let (doubt_pos, sp_track) = {
            let mut slot = lock_unpoisoned(&self.job);
            let job = slot.as_mut()?;
            if let Some(existing) = job.doubts.iter().position(|d| d.index == track_idx) {
                return Some(existing);
            }
            let sp = job.tracks.get(track_idx)?.clone();
            job.doubts.push(Doubt {
                index: track_idx,
                candidates: Vec::new(),
                videos: Vec::new(),
                decision: None,
                loading: true,
            });
            (job.doubts.len() - 1, sp)
        };

        let this = self.clone();
        let backend_c = backend.clone();
        let epoch = backend.api().epoch();
        backend.spawn(async move {
            let cands = fetch_review_candidates(&backend_c, epoch, &sp_track, CHECKING_CONCURRENCY)
                .await
                .unwrap_or_default();
            if let Some(job) = lock_unpoisoned(&this.job).as_mut()
                && let Some(doubt) = job.doubts.iter_mut().find(|d| d.index == track_idx)
            {
                let (tracks, vids) = cands.into_iter().unzip();
                doubt.candidates = tracks;
                doubt.videos = vids;
                doubt.loading = false;
            }
            this.wake_ui();
        });
        Some(doubt_pos)
    }

    pub fn finish_review(&self) {
        let mut slot = lock_unpoisoned(&self.job);
        let Some(job) = slot.as_mut() else { return };
        for doubt in &mut job.doubts {
            doubt.decision.get_or_insert(Decision::Keep);
        }
        self.review_notify.notify_one();
    }

    pub fn start(
        self: &Arc<Self>,
        backend: &Backend,
        source: Source,
        dest: Dest,
        resume: bool,
        keep_synced: bool,
    ) {
        self.start_internal(backend, source, dest, resume, keep_synced, false);
    }

    pub(super) fn start_internal(
        self: &Arc<Self>,
        backend: &Backend,
        source: Source,
        dest: Dest,
        resume: bool,
        keep_synced: bool,
        review_only: bool,
    ) {
        if self.running() || self.checking().is_some() {
            return;
        }
        if !resume && !review_only {
            self.delete_saved_file(&source);
        }
        self.cancelled.store(false, Ordering::Release);
        *lock_unpoisoned(&self.resumable) = None;
        *lock_unpoisoned(&self.job) = Some(Job {
            waiting: false,
            source: source.clone(),
            name: String::new(),
            dest,
            phase: Phase::Reading,
            read: (0, 0),
            read_secs: None,
            tracks: Vec::new(),
            results: Vec::new(),
            not_songs: 0,
            search_started: None,
            doubts: Vec::new(),
            saving: (0, 0),
            redo: None,
            summary: None,
            paused: false,
            started: Instant::now(),
            created: Vec::new(),
            added: 0,
            liked: 0,
            reviewed: false,
            art: None,
            sync: keep_synced,
            review: review_only,
            link_song_indices: Vec::new(),
        });
        let api = backend.api();
        let epoch = api.epoch();
        *lock_unpoisoned(&self.pinned) = Some((api, epoch));

        let this = self.clone();
        let backend_c = backend.clone();
        backend.spawn(async move {
            let outcome = this.run_pipeline(&backend_c, epoch).await;
            let mut slot = lock_unpoisoned(&this.job);
            if let Some(job) = slot.as_mut() {
                match outcome {
                    Ok(()) => {}
                    Err(_) if this.cancelled.load(Ordering::Acquire) => {
                        this.delete_saved_file(&job.source);
                        *slot = None;
                    }
                    Err(err) => {
                        log::warn!("spotify transfer stopped: {err:#}");
                        let has_saved = !job.tracks.is_empty() && !job.review;
                        job.phase = Phase::Failed(if has_saved {
                            crate::tr!("transfer-error-progress-saved", error = err.to_string())
                        } else {
                            err.to_string()
                        });
                        drop(slot);
                        *lock_unpoisoned(&this.resumable) = this.find_latest_resumable();
                    }
                }
            }
            this.wake_ui();
        });
    }

    pub fn discard_saved(&self, source: &Source) {
        self.delete_saved_file(source);
        *lock_unpoisoned(&self.resumable) = self.find_latest_resumable();
    }

    fn saved_path(&self, source: &Source) -> PathBuf {
        self.transfers_dir().join(format!("{}.json", source.key()))
    }

    fn delete_saved_file(&self, source: &Source) {
        let _ = std::fs::remove_file(self.saved_path(source));
    }

    fn find_latest_resumable(&self) -> Option<Resumable> {
        let newest = std::fs::read_dir(self.transfers_dir())
            .ok()?
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
            .max_by_key(|e| e.metadata().and_then(|m| m.modified()).ok())?;
        let bytes = std::fs::read(newest.path()).ok()?;
        let saved: SavedProgress = serde_json::from_slice(&bytes).ok()?;
        if saved.version != SAVED_SCHEMA_VERSION {
            return None;
        }
        Some(Resumable {
            source: Source::from_key(&saved.key),
            name: saved.name,
            dest: saved.dest,
            searched: saved
                .results
                .iter()
                .filter(|r| **r != Search::Pending)
                .count(),
            total: saved.tracks.len(),
        })
    }

    fn load_saved(&self, source: &Source) -> Option<SavedProgress> {
        let bytes = std::fs::read(self.saved_path(source)).ok()?;
        let saved: SavedProgress = serde_json::from_slice(&bytes).ok()?;
        (saved.version == SAVED_SCHEMA_VERSION
            && saved.key == source.key()
            && saved.results.len() == saved.tracks.len())
        .then_some(saved)
    }

    fn persist_progress(&self) {
        let snapshot = {
            let slot = lock_unpoisoned(&self.job);
            let Some(job) = slot.as_ref() else { return };
            if job.tracks.is_empty() || job.review {
                return;
            }
            SavedProgress {
                version: SAVED_SCHEMA_VERSION,
                key: job.source.key(),
                name: job.name.clone(),
                dest: job.dest.clone(),
                tracks: job.tracks.clone(),
                results: job.results.clone(),
                not_songs: job.not_songs,
                created: job.created.clone(),
                added: job.added,
                liked: job.liked,
                reviewed: job.reviewed,
                sync: job.sync,
            }
        };
        let path = self.saved_path(&Source::from_key(&snapshot.key));
        let write_res = (|| -> Result<()> {
            std::fs::create_dir_all(self.transfers_dir())?;
            let tmp = path.with_extension("json.tmp");
            std::fs::write(&tmp, serde_json::to_vec(&snapshot)?)?;
            std::fs::rename(tmp, path)?;
            Ok(())
        })();
        if let Err(err) = write_res {
            log::warn!("failed to persist Spotify transfer progress: {err:#}");
        }
    }

    fn with_job<R>(&self, f: impl FnOnce(&mut Job) -> R) -> Option<R> {
        let mut slot = lock_unpoisoned(&self.job);
        slot.as_mut().map(f)
    }

    async fn wait_if_paused(&self) -> Result<()> {
        loop {
            ensure!(!self.cancelled.load(Ordering::Acquire), "cancelled");
            let account_changed = lock_unpoisoned(&self.pinned)
                .as_ref()
                .is_some_and(|(api, epoch)| api.epoch() != *epoch);
            ensure!(
                !account_changed,
                "{}",
                crate::tr!("transfer-error-account-changed")
            );
            let paused = self.with_job(|j| j.paused).unwrap_or(false);
            if !paused {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }

    async fn run_pipeline(self: &Arc<Self>, backend: &Backend, epoch: u64) -> Result<()> {
        ensure!(
            backend.api().account_scope().is_some(),
            "{}",
            crate::tr!("transfer-youtube-sign-in")
        );
        let (source, dest, review_only) = self
            .with_job(|j| (j.source.clone(), j.dest.clone(), j.review))
            .context("transfer job missing")?;

        // Phase 1: Reading (or loading saved progress / review slice)
        if review_only {
            let (link, indices) = self.collect_review_songs(&source.key())?;
            self.with_job(|j| {
                j.name = link.name.clone();
                j.art = link.art.clone();
                j.tracks = indices
                    .iter()
                    .map(|&i| link.songs[i].track.clone())
                    .collect();
                j.results = indices
                    .iter()
                    .map(|&i| link.songs[i].result.clone())
                    .collect();
                j.read = (indices.len(), indices.len());
                j.created = link.playlist().map(str::to_owned).into_iter().collect();
                j.link_song_indices = indices;
            });
        } else if let Some(saved) = self.load_saved(&source).filter(|s| s.dest == dest) {
            self.with_job(|j| {
                j.sync = saved.sync;
                j.name = saved.name;
                j.read = (saved.tracks.len(), saved.tracks.len());
                j.tracks = saved.tracks;
                j.results = saved.results;
                j.not_songs = saved.not_songs;
                j.created = saved.created;
                j.added = saved.added;
                j.liked = saved.liked;
                j.reviewed = saved.reviewed;
            });
        } else {
            let read_start = Instant::now();
            let sp_dc = self.load_sp_dc();
            ensure!(
                sp_dc.is_some() || source != Source::Liked,
                "{}",
                crate::tr!("transfer-error-liked-signed-out")
            );
            let client = WebPlayerClient::connect(sp_dc.as_deref(), &self.data_dir).await?;
            let on_progress = |done: usize, total: usize| {
                self.with_job(|j| j.read = (done, total));
                self.wake_ui();
            };
            let data = match &source {
                Source::Playlist(id) => client.read_playlist(id, &on_progress).await?,
                Source::Liked => client.read_liked(&on_progress).await?,
            };
            self.with_job(|j| {
                j.read_secs = Some(read_start.elapsed().as_secs_f32());
                j.read = (data.tracks.len(), data.tracks.len());
                j.results = vec![Search::Pending; data.tracks.len()];
                j.name = data.name;
                j.art = data.art;
                j.tracks = data.tracks;
                j.not_songs = data.skipped;
            });
            self.persist_progress();
        }

        // Phase 2: Searching (16 parallel signed-out workers, up to 3 retry passes)
        self.with_job(|j| j.phase = Phase::Searching);
        self.wake_ui();
        for pass in 0..3 {
            if pass > 0 {
                tokio::time::sleep(Duration::from_secs(3 * pass)).await;
            }
            if self.run_search_pass(backend, epoch).await? == 0 {
                break;
            }
        }
        let still_pending = self
            .with_job(|j| j.count(|r| *r == Search::Pending))
            .unwrap_or(0);
        ensure!(
            still_pending == 0,
            "{}",
            crate::tr!("transfer-error-not-searched", count = still_pending)
        );

        // Phase 3: Checking (8 parallel workers searching Unsure/Missing with videos)
        let to_check: Vec<(usize, SpTrack)> = self
            .with_job(|j| {
                j.phase = Phase::Checking;
                if j.reviewed {
                    return Vec::new();
                }
                j.results
                    .iter()
                    .enumerate()
                    .filter(|(_, r)| matches!(r, Search::Unsure(_) | Search::Missing))
                    .map(|(i, _)| (i, j.tracks[i].clone()))
                    .collect()
            })
            .unwrap_or_default();
        self.wake_ui();

        let to_check_owned: Vec<(usize, SpTrack, Arc<Self>, Backend, u64)> = to_check
            .into_iter()
            .map(|(idx, sp_track)| (idx, sp_track, self.clone(), backend.clone(), epoch))
            .collect();
        let checked = run_bounded(
            to_check_owned,
            CHECKING_CONCURRENCY,
            |(idx, sp_track, xfer, b, ep)| async move {
                if xfer.wait_if_paused().await.is_err() {
                    return (idx, Vec::new());
                }
                let cands = fetch_review_candidates(&b, ep, &sp_track, CHECKING_CONCURRENCY)
                    .await
                    .unwrap_or_default();
                (idx, cands)
            },
        )
        .await;
        self.wait_if_paused().await?;

        let mut sorted_checked = checked;
        sorted_checked.sort_by_key(|(idx, _)| *idx);
        self.with_job(|j| {
            for (idx, cands) in sorted_checked {
                let sp_track = &j.tracks[idx];
                let audio_only: Vec<YtTrack> = cands
                    .iter()
                    .filter(|(_, is_video)| !*is_video)
                    .map(|(t, _)| t.clone())
                    .collect();
                if let Some((best, confident)) = pick_best_match(&audio_only, sp_track) {
                    if confident {
                        j.results[idx] = Search::Found(best);
                        continue;
                    }
                    let improves = j.results[idx].track().is_none_or(|cur| {
                        score_candidate(&best, sp_track) > score_candidate(cur, sp_track)
                    });
                    if improves {
                        j.results[idx] = Search::Unsure(best);
                    }
                }
                let (candidates, videos) = cands.into_iter().unzip();
                j.doubts.push(Doubt {
                    index: idx,
                    candidates,
                    videos,
                    decision: None,
                    loading: false,
                });
            }
        });
        self.persist_progress();

        // Phase 4: Review (wait until user decides Keep / Pick(i) / Skip for every doubt)
        if self.with_job(|j| !j.doubts.is_empty()).unwrap_or(false) {
            self.with_job(|j| j.phase = Phase::Review);
            self.wake_ui();
            while self
                .with_job(|j| j.current_doubt().is_some())
                .unwrap_or(false)
            {
                self.review_notify.notified().await;
                self.wait_if_paused().await?;
            }
            self.with_job(|j| {
                for doubt in std::mem::take(&mut j.doubts) {
                    match doubt.decision {
                        Some(Decision::Pick(k)) if k < doubt.candidates.len() => {
                            j.results[doubt.index] = Search::Found(doubt.candidates[k].clone());
                        }
                        Some(Decision::Skip) => {
                            j.results[doubt.index] = Search::Skipped;
                        }
                        _ => {}
                    }
                }
            });
        }
        self.with_job(|j| j.reviewed = true);
        self.persist_progress();

        // Phase 5: Saving
        self.with_job(|j| j.phase = Phase::Saving);
        self.wake_ui();
        let (unique_ids, picked_total, final_dest) = self
            .with_job(|j| {
                if j.dest == Dest::Playlist(String::new()) {
                    j.dest =
                        Dest::Playlist(crate::tr!("transfer-from-spotify", name = j.name.as_str()));
                }
                let mut seen = HashSet::new();
                let ids: Vec<String> = j
                    .results
                    .iter()
                    .filter_map(Search::track)
                    .filter(|t| seen.insert(t.id.clone()))
                    .map(|t| t.id.clone())
                    .collect();
                let picked = j.results.iter().filter(|r| r.track().is_some()).count();
                (ids, picked, j.dest.clone())
            })
            .context("transfer job missing")?;
        ensure!(
            !unique_ids.is_empty() || review_only,
            "{}",
            crate::tr!("transfer-error-none-found")
        );
        let duplicates = picked_total.saturating_sub(unique_ids.len());

        let (playlists, already) = match &final_dest {
            _ if unique_ids.is_empty() => (Vec::new(), 0),
            Dest::Playlist(title) => (
                self.save_playlists(backend, epoch, title, &unique_ids)
                    .await?,
                0,
            ),
            Dest::Liked => (
                Vec::new(),
                self.save_liked_songs(backend, epoch, &unique_ids).await?,
            ),
        };

        let finish_info = self.with_job(|j| {
            let elapsed = j.started.elapsed();
            let added = if final_dest == Dest::Liked {
                j.liked
            } else {
                unique_ids.len()
            };
            j.summary = Some(Summary {
                added,
                duplicates,
                already,
                playlists: playlists.clone(),
                elapsed,
            });
            j.phase = Phase::Done;
            (
                j.sync,
                j.name.clone(),
                j.art.clone(),
                j.tracks.clone(),
                j.results.clone(),
                j.link_song_indices.clone(),
            )
        });

        if let Some((keep_sync, name, art, tracks, results, link_indices)) = finish_info {
            if review_only {
                let updates = link_indices.into_iter().zip(results).collect();
                self.apply_review_decisions(&source.key(), updates);
                return Ok(());
            }
            if keep_sync && let Some(scope) = backend.api().account_scope() {
                let link_dest = match &final_dest {
                    Dest::Playlist(title) => sync::LinkDest::Playlists {
                        title: title.clone(),
                        ids: playlists,
                    },
                    Dest::Liked => sync::LinkDest::Liked,
                };
                let songs = tracks
                    .into_iter()
                    .zip(results)
                    .map(|(track, result)| sync::LinkSong {
                        added: result.track().map(|t| t.id.clone()),
                        track,
                        result,
                    })
                    .collect();
                let link = sync::Link::new_link(&source, name, art, link_dest, scope, songs);
                self.upsert_link(link);
            }
        }
        self.delete_saved_file(&source);
        Ok(())
    }

    async fn run_search_pass(&self, backend: &Backend, epoch: u64) -> Result<usize> {
        let pending: Vec<(usize, SpTrack)> = self
            .with_job(|j| {
                let list: Vec<(usize, SpTrack)> = j
                    .results
                    .iter()
                    .enumerate()
                    .filter(|(_, r)| **r == Search::Pending)
                    .map(|(i, _)| (i, j.tracks[i].clone()))
                    .collect();
                j.search_started = Some((Instant::now(), list.len()));
                list
            })
            .unwrap_or_default();

        if pending.is_empty() {
            return Ok(0);
        }

        let sem = Arc::new(Semaphore::new(SEARCH_CONCURRENCY));
        let mut set = tokio::task::JoinSet::new();
        for (idx, sp_track) in pending {
            let permit_sem = sem.clone();
            let b = backend.clone();
            set.spawn(async move {
                let Ok(_permit) = permit_sem.acquire_owned().await else {
                    return (idx, Err(anyhow::anyhow!("search cancelled")));
                };
                (idx, search_single_song(&b, epoch, &sp_track).await)
            });
        }

        let mut failed_count = 0usize;
        let mut last_save = Instant::now();
        let mut last_wake = Instant::now();

        while let Some(joined) = set.join_next().await {
            if let Err(err) = self.wait_if_paused().await {
                set.abort_all();
                return Err(err);
            }
            let (idx, res) = match joined {
                Ok(pair) => pair,
                Err(_) => {
                    failed_count += 1;
                    continue;
                }
            };
            let status = match res {
                Ok(Some((track, true))) => Search::Found(track),
                Ok(Some((track, false))) => Search::Unsure(track),
                Ok(None) => Search::Missing,
                Err(err) if is_auth_expired(&err) => {
                    set.abort_all();
                    return Err(err.context(crate::tr!("transfer-error-signed-out")));
                }
                Err(err) => {
                    log::debug!("transfer search error: {err:#}");
                    failed_count += 1;
                    Search::Pending
                }
            };
            self.with_job(|j| {
                if let Some(slot) = j.results.get_mut(idx) {
                    *slot = status;
                }
            });
            if last_save.elapsed() >= AUTO_SAVE_INTERVAL {
                self.persist_progress();
                last_save = Instant::now();
            }
            if last_wake.elapsed() >= Duration::from_millis(120) {
                self.wake_ui();
                last_wake = Instant::now();
            }
        }

        self.persist_progress();
        self.wake_ui();
        Ok(failed_count)
    }

    async fn save_playlists(
        &self,
        backend: &Backend,
        epoch: u64,
        title: &str,
        ids: &[String],
    ) -> Result<Vec<String>> {
        const BATCH_SIZE: usize = 200;
        let parts: Vec<&[String]> = ids.chunks(PLAYLIST_PART_LIMIT).collect();
        self.with_job(|j| j.saving = (j.added.min(ids.len()), ids.len()));

        for (part_idx, part_ids) in parts.iter().enumerate() {
            let base = part_idx * PLAYLIST_PART_LIMIT;
            let playlist_id = match self
                .with_job(|j| j.created.get(part_idx).cloned())
                .flatten()
            {
                Some(existing) => existing,
                None => {
                    self.wait_if_paused().await?;
                    let part_title = if parts.len() > 1 {
                        format!("{title} ({})", part_idx + 1)
                    } else {
                        title.to_owned()
                    };
                    let initial: Vec<String> = part_ids[..part_ids.len().min(BATCH_SIZE)].to_vec();
                    let initial_len = initial.len();
                    let b = backend.clone();
                    let created_id = tokio::task::spawn_blocking(move || {
                        b.with_transfer_account(epoch, |ytm| {
                            Ok(ytm.create_playlist(&part_title, &initial)?.0)
                        })
                    })
                    .await
                    .context("playlist create worker panicked")?
                    .with_context(|| crate::tr!("transfer-error-create"))?;

                    self.with_job(|j| {
                        j.created.push(created_id.clone());
                        j.added = base + initial_len;
                        j.saving.0 = j.added;
                    });
                    self.mark_library_dirty();
                    self.persist_progress();
                    self.wake_ui();
                    created_id
                }
            };

            loop {
                let done_in_part = self
                    .with_job(|j| j.added.saturating_sub(base))
                    .unwrap_or(0)
                    .min(part_ids.len());
                if done_in_part >= part_ids.len() {
                    break;
                }
                self.wait_if_paused().await?;
                let end = (done_in_part + BATCH_SIZE).min(part_ids.len());
                let batch = part_ids[done_in_part..end].to_vec();
                let batch_len = batch.len();
                retry_yt(|| {
                    let b = backend.clone();
                    let pid = playlist_id.clone();
                    let vids = batch.clone();
                    async move {
                        tokio::task::spawn_blocking(move || {
                            b.with_transfer_account(epoch, |ytm| {
                                Ok(ytm.add_playlist_items(&PlaylistId(pid), &vids, true)?)
                            })
                        })
                        .await
                        .context("playlist add worker panicked")?
                    }
                })
                .await
                .with_context(|| crate::tr!("transfer-error-add"))?;

                self.with_job(|j| {
                    j.added = base + done_in_part + batch_len;
                    j.saving.0 = j.added;
                });
                self.persist_progress();
                self.wake_ui();
            }
        }

        Ok(self.with_job(|j| j.created.clone()).unwrap_or_default())
    }

    async fn save_liked_songs(
        &self,
        backend: &Backend,
        epoch: u64,
        ids: &[String],
    ) -> Result<usize> {
        let lock_arc = backend.like_lock();
        let _turn = match lock_arc.try_lock() {
            Ok(guard) => guard,
            Err(_) => {
                self.with_job(|j| j.waiting = true);
                self.wake_ui();
                let guard = lock_arc.lock().await;
                self.with_job(|j| j.waiting = false);
                guard
            }
        };

        let read_liked = || {
            let b = backend.clone();
            async move {
                retry_yt(|| {
                    let b_inner = b.clone();
                    async move {
                        tokio::task::spawn_blocking(move || {
                            b_inner.with_transfer_account(epoch, |ytm| {
                                Ok(ytm.get_playlist_full(&PlaylistId("LM".into()), 20_000)?)
                            })
                        })
                        .await
                        .context("liked songs read worker panicked")?
                    }
                })
                .await
                .map(|d| {
                    d.tracks
                        .into_iter()
                        .map(|t| t.id.0)
                        .collect::<HashSet<String>>()
                })
                .with_context(|| crate::tr!("transfer-error-read-liked"))
            }
        };

        let initial_liked = read_liked().await?;
        let pending: Vec<String> = ids
            .iter()
            .rev()
            .filter(|id| !initial_liked.contains(*id))
            .cloned()
            .collect();

        let earlier = self
            .with_job(|j| {
                j.saving = (j.liked, j.liked + pending.len());
                j.liked
            })
            .unwrap_or(0);

        let mut last_save = Instant::now();
        for video_id in &pending {
            self.like_single(backend, epoch, video_id, true).await?;
            tokio::time::sleep(LIKE_PACE).await;
            if last_save.elapsed() >= AUTO_SAVE_INTERVAL {
                self.persist_progress();
                last_save = Instant::now();
            }
        }

        // Re-check Liked Music up to 2 times for silently dropped likes.
        let mut dropped_before = 0usize;
        let mut prev_missing = usize::MAX;
        for round in 0..2 {
            tokio::time::sleep(Duration::from_secs(2)).await;
            let now_liked = read_liked().await?;
            let missing: Vec<String> = ids
                .iter()
                .rev()
                .filter(|id| !now_liked.contains(*id))
                .cloned()
                .collect();
            if round == 0 {
                dropped_before = missing
                    .iter()
                    .filter(|id| initial_liked.contains(*id))
                    .count();
                self.with_job(|j| j.saving.1 += dropped_before);
            }
            if missing.is_empty() || missing.len() >= prev_missing {
                break;
            }
            prev_missing = missing.len();
            self.with_job(|j| j.redo = Some((0, missing.len())));
            self.wake_ui();
            for (idx, vid) in missing.iter().enumerate() {
                let count_new = round == 0 && initial_liked.contains(vid);
                self.like_single(backend, epoch, vid, count_new).await?;
                self.with_job(|j| j.redo = Some((idx + 1, missing.len())));
                tokio::time::sleep(LIKE_PACE).await;
            }
        }
        self.with_job(|j| j.redo = None);
        self.persist_progress();

        Ok(ids
            .len()
            .saturating_sub(pending.len())
            .saturating_sub(dropped_before)
            .saturating_sub(earlier))
    }

    async fn like_single(
        &self,
        backend: &Backend,
        epoch: u64,
        video_id: &str,
        count_progress: bool,
    ) -> Result<()> {
        self.wait_if_paused().await?;
        let mut attempts = 0u64;
        loop {
            attempts += 1;
            let b = backend.clone();
            let vid = video_id.to_owned();
            let res = tokio::task::spawn_blocking(move || {
                b.with_transfer_account(epoch, |ytm| {
                    Ok(ytm.set_track_rating(&TrackId(vid), TrackRating::Like)?)
                })
            })
            .await
            .context("like worker panicked")?;
            match res {
                Ok(()) => break,
                Err(err) if is_auth_expired(&err) => {
                    return Err(err.context(crate::tr!("transfer-error-signed-out")));
                }
                Err(err) if attempts < 4 => {
                    log::debug!("retrying like ({attempts}): {err:#}");
                    tokio::time::sleep(Duration::from_millis(750 * attempts)).await;
                }
                Err(err) => return Err(err.context(crate::tr!("transfer-error-like"))),
            }
        }
        if count_progress {
            self.with_job(|j| {
                j.liked += 1;
                j.saving.0 = j.liked;
            });
            self.wake_ui();
        }
        Ok(())
    }
}

pub(crate) fn is_auth_expired(err: &anyhow::Error) -> bool {
    err.chain().any(|cause| {
        cause
            .downcast_ref::<SourceError>()
            .is_some_and(|e| matches!(e, SourceError::AuthRequired))
    })
}

async fn retry_yt<T, F, Fut>(mut op: F) -> Result<T>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<T>>,
{
    let mut attempt = 0u64;
    loop {
        attempt += 1;
        match op().await {
            Err(err) if attempt < 3 && !is_auth_expired(&err) => {
                log::debug!("transfer YT retry {attempt}: {err:#}");
                tokio::time::sleep(Duration::from_millis(900 * attempt)).await;
            }
            other => return other,
        }
    }
}

pub(crate) async fn run_bounded<I, O, F, Fut>(items: Vec<I>, limit: usize, f: F) -> Vec<O>
where
    I: Send + 'static,
    O: Send + 'static,
    F: Fn(I) -> Fut + Send + Sync + 'static,
    Fut: std::future::Future<Output = O> + Send + 'static,
{
    if items.is_empty() {
        return Vec::new();
    }
    let sem = Arc::new(Semaphore::new(limit.max(1)));
    let func = Arc::new(f);
    let mut set = tokio::task::JoinSet::new();
    for item in items {
        let permit_sem = sem.clone();
        let func_c = func.clone();
        set.spawn(async move {
            let _permit = permit_sem.acquire_owned().await.ok();
            func_c(item).await
        });
    }
    let mut out = Vec::new();
    while let Some(res) = set.join_next().await {
        if let Ok(val) = res {
            out.push(val);
        }
    }
    out
}

/// Searches for a Spotify track using signed-out English YouTube Music searches first,
/// falling back once to the signed-in account only when signed-out results are absent or unsure.
pub(crate) async fn search_single_song(
    backend: &Backend,
    epoch: u64,
    song: &SpTrack,
) -> Result<Option<(YtTrack, bool)>> {
    if song.local {
        return Ok(None);
    }
    let mut hits: Vec<YtTrack> = Vec::new();
    let append_unique = |target: &mut Vec<YtTrack>, incoming: Vec<YtTrack>| {
        for cand in incoming.into_iter().take(5) {
            if !target.iter().any(|x| x.id == cand.id) {
                target.push(cand);
            }
        }
    };

    let queries = build_queries(song);
    for query in &queries {
        let b = backend.clone();
        let q = query.clone();
        let anon_res = tokio::task::spawn_blocking(move || b.search_songs_signed_out(&q))
            .await
            .context("signed-out search worker panicked")?;
        match anon_res {
            Ok(found) => append_unique(&mut hits, found),
            Err(err) => {
                log::debug!("signed-out search failed ({err}); falling back to account search");
                let b_fb = backend.clone();
                let q_fb = query.clone();
                let signed_found =
                    tokio::task::spawn_blocking(move || b_fb.search_songs_signed_in(epoch, &q_fb))
                        .await
                        .context("signed-in fallback search worker panicked")??;
                append_unique(&mut hits, signed_found);
            }
        }
        if let Some(winner) = pick_best_match(&hits, song).filter(|(_, sure)| *sure) {
            return Ok(Some(winner));
        }
    }

    if backend.api().account_scope().is_some()
        && let Some(first_query) = queries.first()
    {
        let b = backend.clone();
        let q = first_query.clone();
        let extra = tokio::task::spawn_blocking(move || b.search_songs_signed_in(epoch, &q))
            .await
            .context("signed-in search worker panicked")?;
        match extra {
            Ok(found) => append_unique(&mut hits, found),
            Err(err) if hits.is_empty() => return Err(err),
            Err(err) => log::debug!("optional signed-in search failed: {err:#}"),
        }
    }

    Ok(pick_best_match(&hits, song))
}

/// Fetches song + video review candidates for an ambiguous Spotify track.
pub(crate) async fn fetch_review_candidates(
    backend: &Backend,
    epoch: u64,
    song: &SpTrack,
    _limit: usize,
) -> Result<Vec<(YtTrack, bool)>> {
    let query = build_queries(song).into_iter().next().unwrap_or_default();
    if query.is_empty() {
        return Ok(Vec::new());
    }

    let (b1, q1) = (backend.clone(), query.clone());
    let (b2, q2) = (backend.clone(), query.clone());
    let (b3, q3) = (backend.clone(), query);

    let h1 = tokio::task::spawn_blocking(move || b1.search_songs_signed_in(epoch, &q1));
    let h2 = tokio::task::spawn_blocking(move || b2.search_videos_signed_out(&q2));
    let h3 = tokio::task::spawn_blocking(move || b3.search_songs_signed_out(&q3));
    let signed_songs = h1.await;
    let videos = h2.await;
    let anon_songs = h3.await;

    let mut combined: Vec<(YtTrack, bool)> = Vec::new();
    let push_unique = |dst: &mut Vec<(YtTrack, bool)>, track: YtTrack, is_video: bool| {
        let key = (
            track.title.to_lowercase(),
            track.artist_line().to_lowercase(),
        );
        let exists = dst.iter().any(|(existing, _)| {
            existing.id == track.id
                || (!is_video
                    && (
                        existing.title.to_lowercase(),
                        existing.artist_line().to_lowercase(),
                    ) == key)
        });
        if !exists {
            dst.push((track, is_video));
        }
    };

    if let Ok(Ok(list)) = signed_songs {
        for t in list.into_iter().take(5) {
            push_unique(&mut combined, t, false);
        }
    }
    if let Ok(Ok(list)) = anon_songs {
        for t in list.into_iter().take(5) {
            push_unique(&mut combined, t, false);
        }
    }
    if let Ok(Ok(list)) = videos {
        for t in list.into_iter().take(3) {
            push_unique(&mut combined, t, true);
        }
    }

    combined.sort_by_key(|(track, is_video)| {
        (
            *is_video,
            if *is_video {
                0
            } else {
                -score_candidate(track, song)
            },
        )
    });
    let mut kept_songs = 0usize;
    combined.retain(|(_, is_video)| {
        if !*is_video {
            kept_songs += 1;
            kept_songs <= 5
        } else {
            true
        }
    });
    Ok(combined)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_progress_roundtrips_and_is_found_as_resumable() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/test-tmp")
            .join(format!("spotify-progress-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("mkdir");

        let transfer = Transfer::new(&dir, Arc::new(|| {}));
        *lock_unpoisoned(&transfer.job) = Some(Job {
            waiting: false,
            source: Source::Playlist("37i9dQZF1DXcBWIGoYBM5M".into()),
            name: "Today's Top Hits".into(),
            dest: Dest::Playlist("Hits from Spotify".into()),
            phase: Phase::Searching,
            read: (2, 2),
            read_secs: Some(0.5),
            tracks: vec![
                SpTrack {
                    name: "Song A".into(),
                    artists: vec!["Artist A".into()],
                    local: false,
                    art: None,
                    duration: Some(180),
                    uri: Some("spotify:track:1".into()),
                },
                SpTrack {
                    name: "Song B".into(),
                    artists: vec!["Artist B".into()],
                    local: false,
                    art: None,
                    duration: Some(200),
                    uri: Some("spotify:track:2".into()),
                },
            ],
            results: vec![
                Search::Found(YtTrack {
                    id: "yt1".into(),
                    ..Default::default()
                }),
                Search::Pending,
            ],
            not_songs: 0,
            search_started: None,
            doubts: Vec::new(),
            saving: (0, 0),
            redo: None,
            summary: None,
            paused: false,
            started: Instant::now(),
            created: Vec::new(),
            added: 0,
            liked: 0,
            reviewed: false,
            art: None,
            sync: true,
            review: false,
            link_song_indices: Vec::new(),
        });
        transfer.persist_progress();

        let reopened = Transfer::new(&dir, Arc::new(|| {}));
        let res = lock_unpoisoned(&reopened.resumable)
            .clone()
            .expect("resumable progress");
        assert_eq!(res.name, "Today's Top Hits");
        assert_eq!(res.searched, 1);
        assert_eq!(res.total, 2);

        reopened.discard_saved(&res.source);
        assert!(lock_unpoisoned(&reopened.resumable).is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
