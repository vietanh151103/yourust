//! Spotify playlist transfers from OAuth-authorized user libraries.

use std::time::Duration;

use crate::model::Track as YtTrack;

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
            let id = if let Ok(url) = url::Url::parse(link)
                && url.scheme() == "https"
                && url.host_str() == Some("open.spotify.com")
            {
                let path = url.path().trim_end_matches('/');
                if path.ends_with("/collection/tracks") {
                    return Ok(Self::Liked);
                }
                path.rsplit_once("/playlist/")
                    .map(|(_, id)| id)
                    .unwrap_or_default()
                    .to_owned()
            } else {
                link.strip_prefix("spotify:playlist:")
                    .unwrap_or(link)
                    .to_owned()
            };
            anyhow::ensure!(valid_id(&id), "Invalid Spotify playlist link");
            Ok(Self::Playlist(id))
        }

        pub fn key(&self) -> String {
            match self {
                Source::Playlist(id) => format!("playlist:{id}"),
                Source::Liked => "liked".to_owned(),
            }
        }

        pub fn url(&self) -> String {
            match self {
                Source::Playlist(id) => format!("https://open.spotify.com/playlist/{id}"),
                Source::Liked => "https://open.spotify.com/collection/tracks".to_owned(),
            }
        }
    }

    pub(super) fn valid_id(id: &str) -> bool {
        id.len() == 22 && id.bytes().all(|byte| byte.is_ascii_alphanumeric())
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
    #[derive(Clone, Copy, Default, PartialEq, Debug, serde::Serialize, serde::Deserialize)]
    pub enum Auto {
        #[default]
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
    AccessDenied {
        details: String,
        reconnect: bool,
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

mod engine;
mod spotify_http;

pub use engine::Transfer;
pub use spotify_http::REDIRECT_REGISTRATION;
