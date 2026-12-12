//! Spotify playlist transfer stub (UI renders normally; transfer backend not wired).

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::model::Track as YtTrack;
use crate::ytmapi::Api;

pub mod spotify {
    use serde::{Deserialize, Serialize};

    #[derive(Clone, serde::Serialize, serde::Deserialize)]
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

    #[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
    pub enum Source {
        Playlist(String),
        Liked,
    }

    impl Source {
        pub fn parse(link: &str) -> anyhow::Result<Self> {
            let link = link.trim();
            if link.ends_with("/collection/tracks") {
                return Ok(Self::Liked);
            }
            let id = link
                .strip_prefix("spotify:playlist:")
                .or_else(|| {
                    link.split("/playlist/")
                        .nth(1)
                        .map(|s| s.split(['?', '/']).next().unwrap_or(s))
                })
                .unwrap_or(link);
            if id.is_empty() {
                anyhow::bail!("Invalid Spotify playlist link");
            }
            Ok(Self::Playlist(id.to_owned()))
        }

        pub fn key(&self) -> String {
            match self {
                Source::Playlist(id) => format!("playlist:{id}"),
                Source::Liked => "liked".to_owned(),
            }
        }
    }

    #[derive(Clone)]
    pub struct Entry {
        pub source: Source,
        pub name: String,
        pub owner: String,
        pub count: Option<usize>,
        pub art: Option<String>,
    }
}

pub mod sync {
    #[derive(Clone, Copy, PartialEq, Debug)]
    pub enum Auto {
        Off,
        Start,
        Hours,
    }

    impl Auto {
        pub const ALL: [Auto; 3] = [Auto::Off, Auto::Start, Auto::Hours];

        pub fn label(self) -> &'static str {
            match self {
                Auto::Off => crate::tr!("sync-auto-off"),
                Auto::Start => crate::tr!("sync-auto-start"),
                Auto::Hours => crate::tr!("sync-auto-hours"),
            }
        }
    }

    #[derive(Clone, Copy, PartialEq, Debug, serde::Serialize, serde::Deserialize)]
    pub enum Problem {
        SpotifySignIn,
        Unreadable,
        PlaylistGone,
    }

    #[derive(Clone)]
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
        pub checking: bool,
        pub error: Option<String>,
        pub problem: Option<Problem>,
        pub last_added: usize,
        pub last_removed: usize,
        pub remove: bool,
    }
}

#[derive(Clone, PartialEq, serde::Serialize, serde::Deserialize)]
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
            Search::Found(t) | Search::Unsure(t) => Some(t),
            _ => None,
        }
    }
}

#[derive(Clone, PartialEq, Debug, serde::Serialize, serde::Deserialize)]
pub enum Dest {
    Playlist(String),
    Liked,
}

#[derive(Clone, PartialEq, Debug)]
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
        !matches!(self, Phase::Done | Phase::Failed(_))
    }
}

pub struct Doubt {
    pub index: usize,
    pub candidates: Vec<YtTrack>,
    pub videos: Vec<bool>,
    pub decision: Option<Decision>,
    pub loading: bool,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Decision {
    Keep,
    Pick(usize),
    Skip,
}

#[derive(Clone)]
pub struct Summary {
    pub added: usize,
    pub duplicates: usize,
    pub already: usize,
    pub playlists: Vec<String>,
    pub elapsed: Duration,
}

pub struct Job {
    pub waiting: bool,
    pub source: spotify::Source,
    pub name: String,
    pub dest: Dest,
    pub phase: Phase,
    pub read: (usize, usize),
    pub read_secs: Option<f32>,
    pub tracks: Vec<spotify::Track>,
    pub results: Vec<Search>,
    pub not_songs: usize,
    pub doubts: Vec<Doubt>,
    pub saving: (usize, usize),
    pub redo: Option<(usize, usize)>,
    pub summary: Option<Summary>,
    pub paused: bool,
    pub sync: bool,
    pub review: bool,
}

impl Job {
    pub fn searched(&self) -> usize {
        self.results
            .iter()
            .filter(|r| **r != Search::Pending)
            .count()
    }

    pub fn count(&self, f: impl Fn(&Search) -> bool) -> usize {
        self.results.iter().filter(|r| f(r)).count()
    }

    pub fn eta(&self) -> Option<u64> {
        None
    }

    pub fn current_doubt(&self) -> Option<usize> {
        self.doubts.iter().position(|d| d.decision.is_none())
    }
}

pub fn is_likes(name: &str) -> bool {
    let n = name.trim().to_lowercase();
    matches!(n.as_str(), "liked songs" | "likes")
}

#[derive(Clone)]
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

#[derive(Clone)]
pub struct Resumable {
    pub source: spotify::Source,
    pub name: String,
    pub dest: Dest,
    pub searched: usize,
    pub total: usize,
}

pub type Lookup = (String, Option<Result<spotify::Entry, String>>);

pub struct Transfer {
    pub job: Mutex<Option<Job>>,
    pub account: Mutex<Account>,
    pub resumable: Mutex<Option<Resumable>>,
    pub lookup: Mutex<Option<Lookup>>,
    pub signing_in: AtomicBool,
    profile_dir: PathBuf,
}

impl Transfer {
    pub fn new(data_dir: &Path, _wake: Arc<dyn Fn() + Send + Sync>) -> Arc<Self> {
        Arc::new(Self {
            job: Mutex::new(None),
            account: Mutex::new(Account::SignedOut),
            resumable: Mutex::new(None),
            lookup: Mutex::new(None),
            signing_in: AtomicBool::new(false),
            profile_dir: data_dir.join("spotify-profile"),
        })
    }

    pub fn running(&self) -> bool {
        self.job
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|j| j.phase.running())
    }

    pub fn own(_row: &sync::Row, _api: &Api) -> bool {
        true
    }

    pub fn spotify_profile(&self) -> PathBuf {
        self.profile_dir.clone()
    }

    pub fn set_cookie(self: &Arc<Self>, _sp_dc: Option<String>, _rt: &crate::backend::Backend) {}
    pub fn ensure_account(self: &Arc<Self>, _rt: &crate::backend::Backend) {}
    pub fn load_account(self: &Arc<Self>, _rt: &crate::backend::Backend) {}
    pub fn look_up(self: &Arc<Self>, _rt: &crate::backend::Backend, _link: &str) {}
    pub fn set_paused(&self, _paused: bool) {}
    pub fn cancel(&self) {}
    pub fn dismiss(&self) {
        *self.job.lock().unwrap() = None;
    }
    pub fn decide(&self, _doubt: usize, _decision: Decision) {}
    pub fn decide_with(&self, _doubt: usize, _track: YtTrack) {}
    pub fn edit_match(
        self: &Arc<Self>,
        _rt: &crate::backend::Backend,
        _index: usize,
    ) -> Option<usize> {
        None
    }
    pub fn finish_review(&self) {}
    pub fn start(
        self: &Arc<Self>,
        _rt: &crate::backend::Backend,
        _source: spotify::Source,
        _dest: Dest,
        _resume: bool,
        _sync: bool,
    ) {
    }
    pub fn discard_saved(&self, _source: &spotify::Source) {}
    pub fn forget_account(&self) {}
    pub fn set_auto(&self, _auto: sync::Auto) {}
    pub fn auto(&self) -> sync::Auto {
        sync::Auto::Off
    }
    pub fn rows(&self) -> Vec<sync::Row> {
        Vec::new()
    }
    pub fn checking(&self) -> Option<String> {
        None
    }
    pub fn row_for_playlist(&self, _id: &str, _api: &Api) -> Option<sync::Row> {
        None
    }
    pub fn needs_you(&self, _api: &Api) -> Option<sync::Row> {
        None
    }
    pub fn ensure_schedule(self: &Arc<Self>, _rt: &crate::backend::Backend) {}
    pub fn take_notices(&self) -> Vec<String> {
        Vec::new()
    }
    pub fn check_link(self: &Arc<Self>, _rt: &crate::backend::Backend, _key: &str) {}
    pub fn review_link(self: &Arc<Self>, _rt: &crate::backend::Backend, _key: &str) {}
    pub fn adopt_link(&self, _key: &str, _api: &Api) {}
    pub fn set_remove(&self, _key: &str, _on: bool) {}
    pub fn unlink(&self, _key: &str) {}
    pub fn sign_out(&self) {
        *self.account.lock().unwrap() = Account::SignedOut;
    }
}
