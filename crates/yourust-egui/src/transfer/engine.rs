//! Import jobs and opt-in synchronization.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use yourust_source::{MusicSource, PlaylistId, TrackId, TrackRating};

use super::spotify::{Source, Track};
use super::spotify_http::{AccessDenied, Client};
use super::sync::{Auto, Problem, Row};
use super::{
    Account, Decision, Dest, Doubt, Job, Lookup, Phase, Resumable, Search, Summary, YtTrack,
};
use crate::backend::Backend;
use crate::ytmapi::Api;

#[derive(Clone, Serialize, Deserialize)]
struct Progress {
    source: Source,
    name: String,
    dest: Dest,
    accounts: (String, String),
    tracks: Vec<Track>,
    results: Vec<Search>,
    skipped: usize,
    keep: bool,
    playlist: Option<String>,
}

#[derive(Clone, Serialize, Deserialize)]
struct Link {
    source: Source,
    name: String,
    accounts: (String, String),
    playlist: Option<String>,
    matched: HashMap<String, String>,
    managed: HashSet<String>,
    checked: u64,
    added: usize,
    removed: usize,
    remove: bool,
}

impl Link {
    fn key(&self) -> String {
        format!(
            "{}/{}/{}",
            self.accounts.0,
            self.accounts.1,
            self.source.key()
        )
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct State {
    auto: Auto,
    progress: Option<Progress>,
    links: Vec<Link>,
}

#[derive(Clone)]
struct Run {
    backend: Backend,
    epoch: u64,
    link: Option<Link>,
    automatic: bool,
    started: Instant,
}

pub struct Transfer {
    pub job: Mutex<Option<Job>>,
    pub account: Mutex<Account>,
    pub resumable: Mutex<Option<Resumable>>,
    pub lookup: Mutex<Option<Lookup>>,
    pub signing_in: AtomicBool,
    client: Client,
    path: PathBuf,
    state: Mutex<State>,
    run: Mutex<Option<(Run, Progress)>>,
    wake: Arc<dyn Fn() + Send + Sync>,
    youtube: Mutex<Option<(u64, String)>>,
    spotify: Mutex<Option<String>>,
    checking: Mutex<Option<String>>,
    notices: Mutex<Vec<String>>,
    errors: Mutex<HashMap<String, String>>,
    next_check: AtomicU64,
    checked: Mutex<HashSet<String>>,
    cancelled: AtomicBool,
}

fn lock<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap_or_else(|error| error.into_inner())
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

impl Transfer {
    pub fn new(data_dir: &Path, wake: Arc<dyn Fn() + Send + Sync>) -> Arc<Self> {
        let path = data_dir.join("spotify-transfer.json");
        let state: State = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        let resume = state.progress.as_ref().map(resumable);
        Arc::new(Self {
            job: Mutex::new(None),
            account: Mutex::new(Account::Unknown),
            resumable: Mutex::new(resume),
            lookup: Mutex::new(None),
            signing_in: AtomicBool::new(false),
            client: Client::new(data_dir),
            path,
            state: Mutex::new(state),
            run: Mutex::new(None),
            wake,
            youtube: Mutex::new(None),
            spotify: Mutex::new(None),
            checking: Mutex::new(None),
            notices: Mutex::new(Vec::new()),
            errors: Mutex::new(HashMap::new()),
            next_check: AtomicU64::new(0),
            checked: Mutex::new(HashSet::new()),
            cancelled: AtomicBool::new(false),
        })
    }

    fn update_state(&self, change: impl FnOnce(&mut State)) -> Result<()> {
        let mut state = lock(&self.state);
        let mut next = state.clone();
        change(&mut next);
        let temp = self.path.with_extension("json.tmp");
        std::fs::write(&temp, serde_json::to_vec(&next)?)?;
        std::fs::rename(temp, &self.path)?;
        *state = next;
        Ok(())
    }

    fn notice(&self, error: anyhow::Error) {
        lock(&self.notices).push(error.to_string());
        (self.wake)();
    }

    pub fn running(&self) -> bool {
        lock(&self.job)
            .as_ref()
            .is_some_and(|job| job.phase.running())
    }

    pub fn connect(self: &Arc<Self>, backend: &Backend, client_id: String) {
        self.load_account(backend, Some(client_id), false);
    }

    pub fn disconnect(self: &Arc<Self>, backend: &Backend) {
        self.load_account(backend, None, true);
    }

    pub fn retry_access(self: &Arc<Self>, backend: &Backend) {
        self.load_account(backend, None, false);
    }

    pub fn ensure_account(self: &Arc<Self>, backend: &Backend) {
        let unknown = matches!(*lock(&self.account), Account::Unknown);
        if unknown {
            self.load_account(backend, None, false);
        }
    }

    fn load_account(
        self: &Arc<Self>,
        backend: &Backend,
        client_id: Option<String>,
        disconnect: bool,
    ) {
        if self.running() || self.signing_in.swap(true, Ordering::AcqRel) {
            return;
        }
        *lock(&self.account) = Account::Loading;
        *lock(&self.lookup) = None;
        *lock(&self.spotify) = None;
        let this = self.clone();
        backend.spawn(async move {
            let work = this.clone();
            let result = tokio::task::spawn_blocking(move || -> Result<Account> {
                if disconnect {
                    let disconnected = work.client.disconnect();
                    work.update_state(|state| {
                        state.progress = None;
                        state.links.clear();
                    })?;
                    *lock(&work.resumable) = None;
                    *lock(&work.run) = None;
                    *lock(&work.job) = None;
                    lock(&work.errors).clear();
                    lock(&work.checked).clear();
                    disconnected?;
                    return Ok(Account::SignedOut);
                }
                if let Some(client_id) = client_id {
                    work.client.sign_in(&client_id)?;
                } else if !work.client.restore()? {
                    return Ok(Account::SignedOut);
                }
                let profile = work
                    .client
                    .profile()
                    .with_context(|| crate::tr!("transfer-spotify-step-profile"))?;
                let library = work
                    .client
                    .library(&profile.id)
                    .with_context(|| crate::tr!("transfer-spotify-step-library"))?;
                *lock(&work.spotify) = Some(profile.id);
                Ok(Account::SignedIn {
                    name: profile.display_name.unwrap_or_default(),
                    library,
                })
            })
            .await;
            *lock(&this.account) = match result {
                Ok(Ok(account)) => account,
                Ok(Err(error)) => match error.downcast_ref::<AccessDenied>() {
                    Some(reason) => Account::AccessDenied {
                        details: format!("{error:#}"),
                        reconnect: *reason == AccessDenied::MissingScope,
                    },
                    None => Account::Failed(format!("{error:#}")),
                },
                Err(_) => Account::Failed("Spotify sign-in worker stopped".into()),
            };
            this.signing_in.store(false, Ordering::Release);
            (this.wake)();
        });
    }

    pub fn look_up(self: &Arc<Self>, backend: &Backend, link: &str) {
        let link = link.trim();
        let Some(owner) = lock(&self.spotify).clone() else {
            return;
        };
        let mut lookup = lock(&self.lookup);
        if link.is_empty() || lookup.as_ref().is_some_and(|(current, _)| current == link) {
            return;
        }
        let source = match Source::parse(link) {
            Ok(source) => source,
            Err(error) => {
                *lookup = Some((link.to_owned(), Some(Err(error.to_string()))));
                return;
            }
        };
        *lookup = Some((link.to_owned(), None));
        drop(lookup);
        let this = self.clone();
        let link = link.to_owned();
        backend.spawn(async move {
            tokio::time::sleep(Duration::from_millis(300)).await;
            let work = this.clone();
            let request = link.clone();
            let result = tokio::task::spawn_blocking(move || {
                if !lock(&work.lookup)
                    .as_ref()
                    .is_some_and(|(current, _)| current == &request)
                    || lock(&work.spotify).as_deref() != Some(&owner)
                {
                    return None;
                }
                let entry = work
                    .client
                    .entry(&source, &owner)
                    .map_err(|error| error.to_string());
                (lock(&work.spotify).as_deref() == Some(&owner)).then_some(entry)
            })
            .await;
            if let Ok(Some(result)) = result
                && let Some((current, entry)) = lock(&this.lookup).as_mut()
                && current == &link
            {
                *entry = Some(result);
            }
            (this.wake)();
        });
    }

    fn change_job(&self, change: impl FnOnce(&mut Job)) {
        if let Some(job) = lock(&self.job).as_mut() {
            change(job);
        }
        (self.wake)();
    }

    fn checkpoint(&self, run: &Run) -> Result<()> {
        loop {
            ensure!(
                !self.cancelled.load(Ordering::Acquire),
                "{}",
                crate::tr!("transfer-cancelled-local")
            );
            ensure!(
                run.backend.api().epoch() == run.epoch,
                "YouTube Music account changed"
            );
            ensure!(
                !run.backend.api().limited(),
                "YouTube Music requests are paused"
            );
            if !lock(&self.job).as_ref().is_some_and(|job| job.paused) {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }

    fn accounts(&self, run: &Run) -> Result<(String, String)> {
        let spotify = lock(&self.spotify)
            .clone()
            .context("Spotify sign in required")?;
        let youtube = run.backend.with_transfer_account(run.epoch, |ytm| {
            let info = ytm
                .get_account_info()?
                .context("YouTube Music sign in required")?;
            if let Some(id) = ytm.page_id().or(info.handle) {
                return Ok(id);
            }
            ytm.list_account_channels()?
                .into_iter()
                .find(|channel| channel.is_selected)
                .and_then(|channel| channel.page_id.or(channel.handle))
                .context("YouTube Music account could not be identified")
        })?;
        *lock(&self.youtube) = Some((run.epoch, youtube.clone()));
        Ok((youtube, spotify))
    }

    fn remember(&self, progress: &Progress, syncing: bool) -> Result<()> {
        if !syncing {
            self.update_state(|state| state.progress = Some(progress.clone()))?;
            *lock(&self.resumable) = Some(resumable(progress));
        }
        Ok(())
    }

    pub fn start(
        self: &Arc<Self>,
        backend: &Backend,
        source: Source,
        dest: Dest,
        resume: bool,
        keep: bool,
    ) {
        self.begin(backend, source, dest, resume, keep, None);
    }

    fn begin(
        self: &Arc<Self>,
        backend: &Backend,
        source: Source,
        dest: Dest,
        resume: bool,
        keep: bool,
        scheduled_link: Option<(Link, bool)>,
    ) {
        if self.signing_in.load(Ordering::Acquire) || self.running() {
            return;
        }
        let automatic = scheduled_link
            .as_ref()
            .is_some_and(|(_, automatic)| *automatic);
        let link = scheduled_link.map(|(link, _)| link);
        *lock(&self.checking) = link.as_ref().map(Link::key);
        let run = Run {
            backend: backend.clone(),
            epoch: backend.api().epoch(),
            link,
            automatic,
            started: Instant::now(),
        };
        self.cancelled.store(false, Ordering::Release);
        *lock(&self.run) = None;
        *lock(&self.job) = Some(Job {
            name: match &dest {
                Dest::Playlist(name) => name.clone(),
                Dest::Liked => crate::tr!("nav-liked-songs").to_owned(),
            },
            source: source.clone(),
            dest: dest.clone(),
            waiting: false,
            phase: Phase::Reading,
            read: (0, 0),
            read_secs: None,
            tracks: Vec::new(),
            results: Vec::new(),
            not_songs: 0,
            doubts: Vec::new(),
            saving: (0, 0),
            redo: None,
            summary: None,
            paused: false,
            sync: keep,
            review: false,
        });
        (self.wake)();
        let this = self.clone();
        backend.spawn(async move {
            let work = this.clone();
            let current = run.clone();
            let result = tokio::task::spawn_blocking(move || {
                work.prepare(&current, source, dest, resume, keep)
            })
            .await;
            this.finish_worker(&run, result);
        });
    }

    fn finish_worker(&self, run: &Run, result: Result<Result<()>, tokio::task::JoinError>) {
        let failure = match result {
            Ok(Ok(())) => None,
            Ok(Err(error)) => {
                if matches!(
                    error.downcast_ref::<yourust_source::SourceError>(),
                    Some(
                        yourust_source::SourceError::RateLimited
                            | yourust_source::SourceError::BlockedByChallenge(_)
                    )
                ) {
                    run.backend.api().set_limited(true);
                }
                Some(error.to_string())
            }
            Err(_) => Some("Spotify transfer worker stopped".to_owned()),
        };
        if let Some(error) = failure {
            if let Some(link) = &run.link {
                lock(&self.errors).insert(link.key(), error.clone());
            }
            self.change_job(|job| job.phase = Phase::Failed(error));
        }
        if run.automatic {
            let mut job = lock(&self.job);
            if job.as_ref().is_some_and(|job| !job.phase.running()) {
                *job = None;
            }
        }
        *lock(&self.checking) = None;
        (self.wake)();
    }

    fn prepare(
        &self,
        run: &Run,
        source: Source,
        dest: Dest,
        resume: bool,
        keep: bool,
    ) -> Result<()> {
        let accounts = self.accounts(run)?;
        if let Some(link) = &run.link {
            ensure!(
                link.accounts == accounts,
                "The connected accounts do not own this sync"
            );
        }
        let syncing = run.link.is_some();
        if !resume && !syncing {
            ensure!(
                lock(&self.state).progress.is_none(),
                "{}",
                crate::tr!("transfer-resume-or-discard")
            );
        }
        let mut progress = if resume {
            lock(&self.state)
                .progress
                .clone()
                .filter(|saved| saved.source == source && saved.accounts == accounts)
                .context("No saved transfer for these accounts")?
        } else {
            let (name, tracks, skipped) =
                self.client.tracks(&source, &accounts.1, |done, total| {
                    self.checkpoint(run)?;
                    self.change_job(|job| job.read = (done, total.max(done)));
                    Ok(())
                })?;
            let results = tracks
                .iter()
                .map(|song| {
                    run.link
                        .as_ref()
                        .and_then(|link| link.matched.get(&song_key(song)))
                        .map_or(Search::Pending, |id| {
                            Search::Found(YtTrack {
                                id: id.clone(),
                                title: song.name.clone(),
                                ..Default::default()
                            })
                        })
                })
                .collect();
            let dest = match dest {
                Dest::Playlist(title) if title.trim().is_empty() => Dest::Playlist(name.clone()),
                value => value,
            };
            Progress {
                source,
                name,
                dest,
                accounts,
                tracks,
                results,
                skipped,
                keep,
                playlist: run.link.as_ref().and_then(|link| link.playlist.clone()),
            }
        };
        self.change_job(|job| {
            job.phase = Phase::Searching;
            job.name = progress.name.clone();
            job.dest = progress.dest.clone();
            job.tracks = progress.tracks.clone();
            job.results = progress.results.clone();
            job.not_songs = progress.skipped;
        });
        self.remember(&progress, syncing)?;
        for (index, song) in progress.tracks.iter().enumerate() {
            if progress.results[index] != Search::Pending {
                continue;
            }
            self.checkpoint(run)?;
            let (found, doubt) = find_song(run, index, song)?;
            progress.results[index] = found.clone();
            self.change_job(|job| {
                job.results[index] = found;
                if let Some(doubt) = doubt {
                    job.doubts.push(doubt);
                }
            });
            if (index + 1).is_multiple_of(8) {
                self.remember(&progress, syncing)?;
            }
        }
        self.remember(&progress, syncing)?;
        self.change_job(|job| {
            for (index, result) in job.results.iter().enumerate() {
                if let Search::Unsure(track) = result
                    && !job.doubts.iter().any(|doubt| doubt.index == index)
                {
                    job.doubts.push(Doubt {
                        index,
                        candidates: vec![track.clone()],
                        videos: vec![false],
                        decision: None,
                        loading: false,
                    });
                }
            }
        });
        let needs_review = lock(&self.job)
            .as_ref()
            .is_some_and(|job| !job.doubts.is_empty());
        if needs_review {
            *lock(&self.run) = Some((run.clone(), progress));
            self.change_job(|job| job.phase = Phase::Review);
            Ok(())
        } else {
            self.save(run, progress)
        }
    }

    fn save(&self, run: &Run, mut progress: Progress) -> Result<()> {
        self.checkpoint(run)?;
        let (ids, duplicates) = unique_ids(&progress.results);
        let mut managed = run
            .link
            .as_ref()
            .map(|link| link.managed.clone())
            .unwrap_or_default();
        let mut added = 0;
        let mut removed = 0;
        let mut already = 0;
        self.change_job(|job| {
            job.phase = Phase::Saving;
            job.saving = (0, ids.len());
        });
        match &progress.dest {
            Dest::Playlist(title) if progress.playlist.is_none() && !ids.is_empty() => {
                progress.playlist = Some(run.backend.with_transfer_account(run.epoch, |ytm| {
                    Ok(ytm.create_playlist(title, &[])?.0)
                })?);
                self.remember(&progress, run.link.is_some())?;
            }
            _ => {}
        }
        if progress.dest == Dest::Liked {
            let liked = run
                .backend
                .with_transfer_account(run.epoch, |ytm| Ok(ytm.get_liked_songs()?))?;
            let liked: HashSet<_> = liked.tracks.into_iter().map(|song| song.id.0).collect();
            for (index, id) in ids.iter().enumerate() {
                self.checkpoint(run)?;
                if liked.contains(id) {
                    already += 1;
                } else {
                    run.backend.with_transfer_account(run.epoch, |ytm| {
                        Ok(ytm.set_track_rating(&TrackId(id.clone()), TrackRating::Like)?)
                    })?;
                    added += 1;
                }
                self.change_job(|job| job.saving.0 = index + 1);
            }
        } else if let Some(playlist) = &progress.playlist {
            let id = PlaylistId(playlist.clone());
            let existing = run
                .backend
                .with_transfer_account(run.epoch, |ytm| Ok(ytm.get_playlist(&id)?))?;
            ensure!(
                existing.owned,
                "Destination playlist is unavailable or belongs to another account"
            );
            let have: HashSet<_> = existing
                .tracks
                .iter()
                .map(|song| song.id.0.as_str())
                .collect();
            let missing: Vec<_> = ids
                .iter()
                .filter(|song| !have.contains(song.as_str()))
                .cloned()
                .collect();
            already = ids.len() - missing.len();
            for batch in missing.chunks(50) {
                self.checkpoint(run)?;
                run.backend.with_transfer_account(run.epoch, |ytm| {
                    Ok(ytm.add_playlist_items(&id, batch, true)?)
                })?;
                managed.extend(batch.iter().cloned());
                added += batch.len();
                self.change_job(|job| job.saving.0 = added + already);
            }
            if run.link.as_ref().is_some_and(|link| link.remove) {
                // Remove only an unambiguous item previously inserted by this importer.
                let still_on_spotify: HashSet<_> = progress.tracks.iter().map(song_key).collect();
                if let Some(link) = &run.link {
                    let keep: HashSet<_> = ids
                        .iter()
                        .map(String::as_str)
                        .chain(
                            link.matched
                                .iter()
                                .filter(|(track, _)| still_on_spotify.contains(*track))
                                .map(|(_, video)| video.as_str()),
                        )
                        .collect();
                    let mut counts = HashMap::new();
                    for song in &existing.tracks {
                        *counts.entry(song.id.0.as_str()).or_insert(0usize) += 1;
                    }
                    let items: Vec<_> = existing
                        .tracks
                        .iter()
                        .zip(&existing.set_video_ids)
                        .filter_map(|(song, set_id)| {
                            let video = &song.id.0;
                            if managed.contains(video)
                                && !keep.contains(video.as_str())
                                && counts.get(video.as_str()) == Some(&1)
                            {
                                Some((video.clone(), set_id.as_ref()?.clone()))
                            } else {
                                None
                            }
                        })
                        .collect();
                    for batch in items.chunks(50) {
                        self.checkpoint(run)?;
                        run.backend.with_transfer_account(run.epoch, |ytm| {
                            Ok(ytm.remove_playlist_items(&id, batch)?)
                        })?;
                        for (video, _) in batch {
                            managed.remove(video);
                        }
                        removed += batch.len();
                    }
                }
            }
        }
        if (progress.keep && (progress.playlist.is_some() || progress.dest == Dest::Liked))
            || run.link.is_some()
        {
            let link = Link {
                source: progress.source.clone(),
                name: progress.name.clone(),
                accounts: progress.accounts.clone(),
                playlist: progress.playlist.clone(),
                matched: progress
                    .tracks
                    .iter()
                    .zip(&progress.results)
                    .filter_map(|(song, found)| Some((song_key(song), found.track()?.id.clone())))
                    .collect(),
                managed,
                checked: now(),
                added,
                removed,
                remove: run.link.as_ref().is_some_and(|link| link.remove),
            };
            let key = link.key();
            self.update_state(|state| {
                state.links.retain(|current| current.key() != key);
                state.links.push(link);
                if run.link.is_none() {
                    state.progress = None;
                }
            })?;
            lock(&self.errors).remove(&key);
        } else {
            self.update_state(|state| state.progress = None)?;
        }
        if run.link.is_none() {
            *lock(&self.resumable) = None;
        }
        self.change_job(|job| {
            job.summary = Some(Summary {
                added,
                already,
                duplicates,
                playlists: progress.playlist.into_iter().collect(),
                elapsed: run.started.elapsed(),
            });
            job.phase = Phase::Done;
        });
        Ok(())
    }

    pub fn finish_review(self: &Arc<Self>) {
        let mut slot = lock(&self.job);
        let Some(job) = slot.as_mut().filter(|job| job.phase == Phase::Review) else {
            return;
        };
        if job.doubts.iter().any(|doubt| doubt.decision.is_none()) {
            return;
        }
        let Some((run, mut progress)) = lock(&self.run).take() else {
            return;
        };
        job.phase = Phase::Checking;
        progress.results.clone_from(&job.results);
        drop(slot);
        let this = self.clone();
        run.backend.clone().spawn(async move {
            let work = this.clone();
            let current = run.clone();
            let result = tokio::task::spawn_blocking(move || {
                work.remember(&progress, current.link.is_some())?;
                work.save(&current, progress)
            })
            .await;
            this.finish_worker(&run, result);
        });
    }

    pub fn set_paused(&self, paused: bool) {
        self.change_job(|job| job.paused = paused);
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
        self.change_job(|job| {
            if job.phase == Phase::Review {
                job.phase = Phase::Failed(crate::tr!("transfer-cancelled-local").to_owned());
            }
        });
    }

    pub fn dismiss(&self) {
        if !self.running() {
            *lock(&self.job) = None;
            *lock(&self.run) = None;
        }
    }

    pub fn decide(&self, index: usize, decision: Decision) {
        self.change_job(|job| {
            let Some(doubt) = job.doubts.get_mut(index) else {
                return;
            };
            let result = match decision {
                Decision::Skip => Some(Search::Skipped),
                Decision::Keep => job.results[doubt.index].track().cloned().map(Search::Found),
                Decision::Pick(candidate) => {
                    doubt.candidates.get(candidate).cloned().map(Search::Found)
                }
            };
            if let Some(result) = result {
                job.results[doubt.index] = result;
                doubt.decision = Some(decision);
            }
        });
    }

    pub fn decide_with(&self, index: usize, track: YtTrack) {
        self.change_job(|job| {
            if let Some(doubt) = job.doubts.get_mut(index) {
                doubt.decision = Some(Decision::Keep);
                job.results[doubt.index] = Search::Found(track);
            }
        });
    }

    pub fn edit_match(self: &Arc<Self>, _backend: &Backend, index: usize) -> Option<usize> {
        let mut slot = lock(&self.job);
        let job = slot.as_mut()?;
        let current = job.results.get(index)?.track()?.clone();
        if let Some(existing) = job.doubts.iter().position(|doubt| doubt.index == index) {
            job.doubts[existing].decision = None;
            return Some(existing);
        }
        let position = job.doubts.len();
        job.doubts.push(Doubt {
            index,
            candidates: vec![current],
            videos: vec![false],
            decision: None,
            loading: false,
        });
        Some(position)
    }

    pub fn discard_saved(&self, source: &Source) {
        if let Err(error) = self.update_state(|state| {
            if state
                .progress
                .as_ref()
                .is_some_and(|progress| &progress.source == source)
            {
                state.progress = None;
            }
        }) {
            self.notice(error);
        } else {
            *lock(&self.resumable) = None;
        }
    }

    pub fn auto(&self) -> Auto {
        lock(&self.state).auto
    }

    pub fn set_auto(&self, auto: Auto) {
        if let Err(error) = self.update_state(|state| state.auto = auto) {
            self.notice(error);
        }
        lock(&self.checked).clear();
        self.next_check.store(0, Ordering::Relaxed);
    }

    pub fn checking(&self) -> Option<String> {
        lock(&self.checking).clone()
    }

    pub fn rows(&self) -> Vec<Row> {
        let checking = self.checking();
        let review_key = lock(&self.run)
            .as_ref()
            .and_then(|(run, _)| run.link.as_ref())
            .map(Link::key);
        let to_review = lock(&self.job)
            .as_ref()
            .filter(|job| job.phase == Phase::Review)
            .map_or(0, |job| {
                job.doubts
                    .iter()
                    .filter(|doubt| doubt.decision.is_none())
                    .count()
            });
        let errors = lock(&self.errors);
        lock(&self.state)
            .links
            .iter()
            .map(|link| {
                let key = link.key();
                let error = errors.get(&key).cloned();
                let problem = error.as_ref().and_then(|message| {
                    if message.contains("Spotify sign in") || message.contains("Spotify HTTP 401") {
                        Some(Problem::SpotifySignIn)
                    } else if message.contains("Spotify HTTP 404") {
                        Some(Problem::Unreadable)
                    } else {
                        None
                    }
                });
                Row {
                    checking: checking.as_ref() == Some(&key),
                    key,
                    name: link.name.clone(),
                    art: None,
                    liked: link.playlist.is_none(),
                    playlist: link.playlist.clone(),
                    parts: link.playlist.iter().cloned().collect(),
                    account: link.accounts.clone(),
                    songs: link.matched.len(),
                    to_review: if review_key.as_ref() == Some(&link.key()) {
                        to_review
                    } else {
                        0
                    },
                    last_checked: Some(link.checked),
                    error,
                    problem,
                    last_added: link.added,
                    last_removed: link.removed,
                    remove: link.remove,
                }
            })
            .collect()
    }

    pub fn own(&self, row: &Row, api: &Api) -> bool {
        lock(&self.youtube)
            .as_ref()
            .is_none_or(|(epoch, owner)| *epoch != api.epoch() || owner == &row.account.0)
    }

    pub fn row_for_playlist(&self, id: &str, _api: &Api) -> Option<Row> {
        self.rows()
            .into_iter()
            .find(|row| row.playlist.as_deref() == Some(id))
    }

    pub fn needs_you(&self) -> Option<Row> {
        self.rows()
            .into_iter()
            .find(|row| row.problem.is_some() || row.error.is_some())
    }

    pub fn take_notices(&self) -> Vec<String> {
        std::mem::take(&mut *lock(&self.notices))
    }

    pub fn check_link(self: &Arc<Self>, backend: &Backend, key: &str) {
        self.check_link_with(backend, key, false);
    }

    fn check_link_with(self: &Arc<Self>, backend: &Backend, key: &str, automatic: bool) {
        let link = lock(&self.state)
            .links
            .iter()
            .find(|link| link.key() == key)
            .cloned();
        if let Some(link) = link {
            let dest = if link.playlist.is_some() {
                Dest::Playlist(link.name.clone())
            } else {
                Dest::Liked
            };
            self.begin(
                backend,
                link.source.clone(),
                dest,
                false,
                true,
                Some((link, automatic)),
            );
        }
    }

    pub fn review_link(self: &Arc<Self>, backend: &Backend, key: &str) {
        self.check_link(backend, key);
    }

    pub fn set_remove(&self, key: &str, on: bool) {
        if self.running() {
            return;
        }
        if let Err(error) = self.update_state(|state| {
            if let Some(link) = state
                .links
                .iter_mut()
                .find(|link| link.key() == key && link.playlist.is_some())
            {
                link.remove = on;
            }
        }) {
            self.notice(error);
        }
    }

    pub fn unlink(&self, key: &str) {
        if self.running() {
            return;
        }
        if let Err(error) = self.update_state(|state| state.links.retain(|link| link.key() != key))
        {
            self.notice(error);
        }
        lock(&self.errors).remove(key);
    }

    pub fn ensure_schedule(self: &Arc<Self>, backend: &Backend) {
        const INTERVAL: u64 = 6 * 60 * 60;
        let time = now();
        if self.next_check.load(Ordering::Relaxed) > time
            || lock(&self.job).is_some()
            || self.signing_in.load(Ordering::Acquire)
            || backend.api().limited()
        {
            return;
        }
        let state = lock(&self.state);
        if state.links.is_empty() || state.auto == Auto::Off {
            return;
        }
        if matches!(*lock(&self.account), Account::Unknown) {
            drop(state);
            self.ensure_account(backend);
            return;
        }
        let Some(spotify) = lock(&self.spotify).clone() else {
            return;
        };
        let checked = lock(&self.checked);
        let next = state
            .links
            .iter()
            .filter(|link| link.accounts.1 == spotify)
            .map(Link::key)
            .find(|key| !checked.contains(key));
        let auto = state.auto;
        drop(checked);
        drop(state);
        if let Some(key) = next {
            lock(&self.checked).insert(key.clone());
            self.check_link_with(backend, &key, true);
        } else if auto == Auto::Start {
            self.next_check.store(u64::MAX, Ordering::Relaxed);
        } else {
            lock(&self.checked).clear();
            self.next_check.store(time + INTERVAL, Ordering::Relaxed);
        }
    }

    pub fn scheduled_repaint(&self) -> Option<Duration> {
        let due = self.next_check.load(Ordering::Relaxed);
        (due != 0 && due != u64::MAX && lock(&self.job).is_none())
            .then(|| Duration::from_secs(due.saturating_sub(now()).max(1)))
    }
}

fn resumable(progress: &Progress) -> Resumable {
    Resumable {
        source: progress.source.clone(),
        name: progress.name.clone(),
        dest: progress.dest.clone(),
        searched: progress
            .results
            .iter()
            .filter(|item| **item != Search::Pending)
            .count(),
        total: progress.tracks.len(),
    }
}

fn song_key(song: &Track) -> String {
    song.uri
        .clone()
        .unwrap_or_else(|| format!("{} / {}", song.name, song.artist_line()))
}

fn normalized(text: &str) -> String {
    text.chars()
        .filter(|ch| ch.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn confident(song: &Track, candidate: &YtTrack) -> bool {
    normalized(&song.name) == normalized(&candidate.title)
        && !song.artists.is_empty()
        && song.artists.iter().all(|artist| {
            candidate
                .artists
                .iter()
                .any(|found| normalized(artist) == normalized(&found.name))
        })
        && song
            .duration
            .zip(candidate.duration)
            .is_none_or(|(a, b)| a.abs_diff(b) <= 5)
}

fn find_song(run: &Run, index: usize, song: &Track) -> Result<(Search, Option<Doubt>)> {
    if song.local {
        return Ok((Search::Missing, None));
    }
    let query = format!("{} {}", song.name, song.artist_line());
    let result = run
        .backend
        .with_transfer_account(run.epoch, |ytm| Ok(ytm.search(&query)?))?;
    let mut seen = HashSet::new();
    let candidates: Vec<_> = result
        .tracks
        .iter()
        .chain(result.videos.iter())
        .filter(|track| seen.insert(track.id.0.as_str()))
        .take(8)
        .map(crate::backend::map_track)
        .collect();
    let Some(first) = candidates.first() else {
        return Ok((Search::Missing, None));
    };
    let mut strong = candidates
        .iter()
        .filter(|candidate| confident(song, candidate));
    if let Some(found) = strong.next()
        && strong.next().is_none()
    {
        return Ok((Search::Found(found.clone()), None));
    }
    let videos = candidates
        .iter()
        .map(|candidate| result.videos.iter().any(|video| video.id.0 == candidate.id))
        .collect();
    Ok((
        Search::Unsure(first.clone()),
        Some(Doubt {
            index,
            candidates,
            videos,
            decision: None,
            loading: false,
        }),
    ))
}

fn unique_ids(results: &[Search]) -> (Vec<String>, usize) {
    let mut seen = HashSet::new();
    let mut duplicates = 0;
    let ids = results
        .iter()
        .filter_map(|result| {
            let Search::Found(song) = result else {
                return None;
            };
            if seen.insert(&song.id) {
                Some(song.id.clone())
            } else {
                duplicates += 1;
                None
            }
        })
        .collect();
    (ids, duplicates)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn automatic_matches_require_title_artists_and_compatible_duration() {
        let mut song = Track {
            name: "A song!".into(),
            artists: vec!["Band".into()],
            local: false,
            art: None,
            duration: Some(180),
            uri: None,
        };
        let found = YtTrack {
            title: "A song".into(),
            artists: vec![crate::model::Link {
                name: "Band".into(),
                id: None,
            }],
            duration: Some(182),
            ..Default::default()
        };
        assert!(confident(&song, &found));
        song.duration = Some(220);
        assert!(!confident(&song, &found));
        song.duration = Some(180);
        song.artists.push("Guest".to_owned());
        assert!(!confident(&song, &found));
    }

    #[test]
    fn sync_preference_survives_reopening_and_can_be_replaced() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/test-tmp")
            .join(format!("spotify-transfer-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let transfer = Transfer::new(&root, Arc::new(|| {}));
        transfer.set_auto(Auto::Start);
        transfer.set_auto(Auto::Hours);
        let reopened = Transfer::new(&root, Arc::new(|| {}));
        assert_eq!(reopened.auto(), Auto::Hours);
        assert!(transfer.take_notices().is_empty());
        std::fs::remove_file(root.join("spotify-transfer.json")).unwrap();
        std::fs::remove_dir(root).unwrap();
    }
}
