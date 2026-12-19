//! Downloads manager stub (offline files not wired yet; keeps UI state & settings safe).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use crate::lyrics::Provider;
use crate::model::Track;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FileLyrics {
    #[default]
    Synced,
    Plain,
    Off,
}

impl FileLyrics {
    pub const ALL: [Self; 3] = [Self::Synced, Self::Plain, Self::Off];

    pub fn key(self) -> &'static str {
        match self {
            Self::Synced => "synced",
            Self::Plain => "plain",
            Self::Off => "off",
        }
    }

    pub fn from_key(key: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|v| v.key() == key)
            .unwrap_or_default()
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Synced => crate::tr!("settings-file-lyrics-synced"),
            Self::Plain => crate::tr!("settings-file-lyrics-plain"),
            Self::Off => crate::tr!("ui-off"),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FileFormat {
    #[default]
    Aac,
    Opus,
}

impl FileFormat {
    pub const ALL: [Self; 2] = [Self::Aac, Self::Opus];

    pub fn key(self) -> &'static str {
        match self {
            Self::Aac => "aac",
            Self::Opus => "opus",
        }
    }

    pub fn from_key(key: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|f| f.key() == key)
            .unwrap_or(Self::Aac)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Aac => "M4A (AAC)",
            Self::Opus => "Opus (.opus)",
        }
    }
}

#[derive(Default)]
pub struct CheckedPlaylist {
    pub queue: Option<(Vec<Track>, usize)>,
    pub missing: HashSet<String>,
}

#[derive(Default)]
struct Config {
    folder: PathBuf,
    per_list: bool,
    cleanup: bool,
    file_lyrics: FileLyrics,
    format: FileFormat,
    opus_only: bool,
}

static CFG: OnceLock<Mutex<Config>> = OnceLock::new();

fn cfg() -> &'static Mutex<Config> {
    CFG.get_or_init(|| Mutex::new(Config::default()))
}

pub fn default_folder() -> PathBuf {
    directories::UserDirs::new()
        .and_then(|u| u.audio_dir().map(Path::to_path_buf))
        .unwrap_or_else(|| crate::data_dir().join("downloads"))
}

pub fn init(
    _data_dir: &Path,
    folder: &str,
    per_list: bool,
    file_lyrics: FileLyrics,
    format: FileFormat,
    opus_only: bool,
) {
    let mut g = cfg().lock().unwrap();
    g.folder = if folder.is_empty() {
        default_folder()
    } else {
        PathBuf::from(folder)
    };
    g.per_list = per_list;
    g.file_lyrics = file_lyrics;
    g.format = format;
    g.opus_only = opus_only;
}

pub fn looks() -> u64 {
    0
}

pub fn folder() -> PathBuf {
    let g = cfg().lock().unwrap();
    if g.folder.as_os_str().is_empty() {
        default_folder()
    } else {
        g.folder.clone()
    }
}

pub fn per_list() -> bool {
    cfg().lock().unwrap().per_list
}

pub fn set_per_list(on: bool) {
    cfg().lock().unwrap().per_list = on;
}

pub fn cleanup() -> bool {
    cfg().lock().unwrap().cleanup
}

pub fn set_cleanup(on: bool) {
    cfg().lock().unwrap().cleanup = on;
}

pub fn format() -> FileFormat {
    cfg().lock().unwrap().format
}

pub fn set_format(f: FileFormat) {
    cfg().lock().unwrap().format = f;
}

pub fn opus_only() -> bool {
    cfg().lock().unwrap().opus_only
}

pub fn set_opus_only(on: bool) {
    cfg().lock().unwrap().opus_only = on;
}

pub fn file_lyrics() -> FileLyrics {
    cfg().lock().unwrap().file_lyrics
}

pub fn set_file_lyrics(m: FileLyrics) {
    cfg().lock().unwrap().file_lyrics = m;
}

pub fn set_lyric_choice(
    _order: Vec<(Provider, bool)>,
    _pins: HashMap<String, Provider>,
    _offsets: HashMap<String, f32>,
) {
}

pub fn lyrics_picked(_video_id: &str) {}
pub fn lyrics_retimed(_video_id: &str) {}
pub fn pick_folder(_ctx: &egui::Context) {}
pub fn open_folder() {
    open_dir(&folder());
}

pub fn open_dir(dir: &Path) {
    let _ = std::fs::create_dir_all(dir);
    let _ = crate::open::url(dir.as_os_str());
}

pub fn show_file(path: &Path) {
    #[cfg(windows)]
    {
        if path.exists() {
            let arg = format!("/select,{}", path.display());
            if let Err(err) = std::process::Command::new("explorer.exe").arg(arg).spawn() {
                log::warn!("failed to open explorer for {}: {err}", path.display());
                if let Some(parent) = path.parent() {
                    open_dir(parent);
                }
            }
            return;
        }
    }
    if let Some(parent) = path.parent() {
        open_dir(parent);
    }
}
pub fn show_list(_id: &str, _tracks: &[Track]) {}

pub fn path(_video_id: &str) -> Option<PathBuf> {
    None
}

pub fn file_for(_t: &Track) -> Option<PathBuf> {
    None
}

pub fn all_listed(_tracks: &[Track]) -> bool {
    false
}

pub fn is_listed(_t: &Track) -> bool {
    false
}

pub fn can_play(_t: &Track, _allow_song: bool, _clean: bool) -> bool {
    false
}

pub fn check_playback_queue(
    _tracks: Vec<Track>,
    _picked: Option<usize>,
    _allow_song: bool,
    _clean: bool,
) -> CheckedPlaylist {
    CheckedPlaylist {
        queue: None,
        missing: HashSet::new(),
    }
}

pub fn any_listed(_tracks: &[Track]) -> bool {
    false
}

pub fn has_list_folder(_id: &str) -> bool {
    false
}

pub fn cover(_id: &str) -> Option<Vec<u8>> {
    None
}

pub fn all() -> Vec<Track> {
    Vec::new()
}

pub fn saves() -> usize {
    0
}

pub fn saved_since(from: usize) -> (usize, Vec<Track>) {
    (from, Vec::new())
}
