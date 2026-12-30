//! YouTube Music UI-facing data types & lightweight client-side helpers.

use std::sync::atomic::{AtomicBool, Ordering};

use serde::{Deserialize, Serialize};

use crate::model::{Card, Link, Shelf, Target, Track};

pub const LIBRARY_SONGS: &str = "FEmusic_liked_videos";

static PODCASTS: AtomicBool = AtomicBool::new(false);

pub fn set_podcasts(on: bool) {
    PODCASTS.store(on, Ordering::Relaxed);
}

#[allow(dead_code)]
pub fn podcasts() -> bool {
    PODCASTS.load(Ordering::Relaxed)
}

pub fn list_id(id: &str) -> &str {
    id.strip_prefix("MPSP").unwrap_or(id)
}

pub struct HomePage {
    pub chips: Vec<crate::model::Chip>,
    pub shelves: Vec<Shelf>,
    pub continuation: Option<String>,
}

pub struct MoodGroup {
    pub title: String,
    pub moods: Vec<Mood>,
}

pub struct Mood {
    pub title: String,
    pub params: String,
    pub color: u32,
}

pub struct MoodPage {
    pub params: String,
    pub title: String,
    pub shelves: Vec<Shelf>,
}

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum Scope {
    #[default]
    Everywhere,
    Library,
    Uploads,
}

#[derive(Clone)]
pub struct Suggestion {
    pub text: String,
    pub forget: Option<String>,
}

#[derive(Clone)]
pub struct MusicVideo {
    pub video: Track,
    pub offset_ms: i64,
}

#[derive(Clone)]
pub struct Credit {
    pub role: String,
    pub names: Vec<String>,
}

pub struct ServerQueue {
    pub tracks: Vec<Track>,
    pub index: usize,
    pub watched_at: u64,
}

#[derive(Clone)]
pub struct Channel {
    pub name: String,
    pub handle: Option<String>,
    pub has_channel: bool,
    pub page_id: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SongRating {
    Like,
    Dislike,
    Indifferent,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Duplicates {
    Ask,
    Skip,
    Add,
}

#[derive(Clone)]
pub struct Collaboration {
    pub playlist_id: String,
    pub private: bool,
    pub on: bool,
    pub allow_new: bool,
    pub invite_link: Option<String>,
    pub collaborators: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CollabChange {
    Collaborate(bool),
    AllowNew(bool),
}

pub fn artist_release_card(mut card: Card, artist: &Link, single: bool) -> Card {
    if card.subtitle.is_empty() {
        card.subtitle = if single {
            format!("Single • {}", artist.name)
        } else {
            artist.name.clone()
        };
    }
    card
}

pub fn in_library(_video_id: &str) -> Option<bool> {
    None
}

pub fn forget_library_toggles() {}

pub fn album_playlist_id(album_id: &str) -> Option<String> {
    album_playlist_cache()
        .lock()
        .unwrap()
        .get(album_id)
        .cloned()
}

pub fn remember_album_playlist(album_id: &str, playlist_id: &str) {
    album_playlist_cache()
        .lock()
        .unwrap()
        .insert(album_id.to_owned(), playlist_id.to_owned());
}

fn album_playlist_cache() -> &'static std::sync::Mutex<std::collections::HashMap<String, String>> {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<String, String>>> =
        std::sync::OnceLock::new();
    CACHE.get_or_init(Default::default)
}

pub fn speed_dial(_target: &Target) -> Option<bool> {
    None
}

pub fn speed_dial_song(_video_id: &str) -> Option<bool> {
    None
}

pub fn forget_speed_dial() {}

pub fn upload_entity(_video_id: &str) -> Option<String> {
    None
}

pub fn uploaded(id: &str) -> bool {
    id.starts_with("FEmusic_library_privately_owned_")
        || id.starts_with("priv_")
        || id.starts_with("ML_")
}
