//! Offline M4A (fMP4 AAC) downloads manager, index, sidecar LRC/TXT lyrics, and cover cache.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use yourust_lyrics::{LyricFormat, LyricsDocument};

use crate::lyrics::Provider;
use crate::model::Track;

const INDEX_FILE: &str = "downloads.json";
const COVERS_DIR: &str = "download-covers";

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

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DownloadEntry {
    pub track: Track,
    pub path: PathBuf,
    #[serde(default)]
    pub list_id: Option<String>,
    #[serde(default)]
    pub list_folder: Option<PathBuf>,
    #[serde(default)]
    pub kept_only: bool,
    #[serde(default)]
    pub saved_at_ms: u64,
    #[serde(default)]
    pub sidx_end: Option<u64>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct DownloadIndex {
    #[serde(default)]
    entries: HashMap<String, DownloadEntry>,
    #[serde(default)]
    video_to_song: HashMap<String, String>,
    #[serde(default)]
    list_folders: HashMap<String, PathBuf>,
    #[serde(default)]
    kept_lists: Vec<String>,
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

#[derive(Default)]
struct State {
    data_dir: PathBuf,
    cfg: Config,
    index: DownloadIndex,
    looks: u64,
    session_saves: Vec<Track>,
    lyric_order: Vec<(Provider, bool)>,
    lyric_pins: HashMap<String, Provider>,
    lyric_offsets: HashMap<String, f32>,
}

static STATE: OnceLock<Mutex<State>> = OnceLock::new();
static PICKING_FOLDER: AtomicBool = AtomicBool::new(false);

fn state() -> &'static Mutex<State> {
    STATE.get_or_init(|| Mutex::new(State::default()))
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

fn is_windows_reserved(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name);
    let upper = stem.to_ascii_uppercase();
    matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || matches!(
            upper.as_str(),
            "COM1"
                | "COM2"
                | "COM3"
                | "COM4"
                | "COM5"
                | "COM6"
                | "COM7"
                | "COM8"
                | "COM9"
                | "LPT1"
                | "LPT2"
                | "LPT3"
                | "LPT4"
                | "LPT5"
                | "LPT6"
                | "LPT7"
                | "LPT8"
                | "LPT9"
        )
}

/// Sanitizes a single path component safely for Windows filesystems.
pub fn sanitize_filename_component(raw: &str, max_chars: usize) -> String {
    let mut cleaned = String::with_capacity(raw.len());
    let mut prev_space = false;
    for c in raw.chars() {
        let ch = match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            c if c <= '\x1F' => '_',
            c if c.is_whitespace() => ' ',
            c => c,
        };
        if ch == ' ' {
            if !prev_space {
                cleaned.push(' ');
                prev_space = true;
            }
        } else {
            cleaned.push(ch);
            prev_space = false;
        }
    }
    let trimmed = cleaned.trim().trim_end_matches(['.', ' ']);
    let mut out: String = if trimmed.is_empty() {
        "Untitled".to_owned()
    } else if max_chars > 0 {
        trimmed.chars().take(max_chars).collect()
    } else {
        trimmed.to_owned()
    };
    while out.ends_with(['.', ' ']) {
        out.pop();
    }
    if out.is_empty() {
        out.push_str("Untitled");
    }
    if is_windows_reserved(&out) {
        out.insert(0, '_');
    }
    out
}

/// Computes `(audio_file_path, optional_collection_subfolder)` for a track download.
pub fn build_target_path(
    base_folder: &Path,
    per_list: bool,
    collection: Option<(&str, &str)>,
    track: &Track,
) -> (PathBuf, Option<PathBuf>) {
    let (dir, list_folder) = if per_list
        && let Some((_, list_title)) = collection
        && !list_title.trim().is_empty()
    {
        let sub = base_folder.join(sanitize_filename_component(list_title, 64));
        (sub.clone(), Some(sub))
    } else {
        (base_folder.to_path_buf(), None)
    };
    let artist_raw = track.artist_line();
    let title = sanitize_filename_component(&track.title, 70);
    let id = sanitize_filename_component(&track.id, 32);
    let filename = if !artist_raw.trim().is_empty() {
        let artist = sanitize_filename_component(&artist_raw, 50);
        format!("{artist} - {title} [{id}].m4a")
    } else {
        format!("{title} [{id}].m4a")
    };
    (dir.join(filename), list_folder)
}

fn index_path(data_dir: &Path) -> PathBuf {
    data_dir.join(INDEX_FILE)
}

fn cover_path_for(data_dir: &Path, video_id: &str) -> PathBuf {
    let safe_id = sanitize_filename_component(video_id, 64);
    data_dir.join(COVERS_DIR).join(format!("{safe_id}.img"))
}

fn load_index(data_dir: &Path) -> DownloadIndex {
    let path = index_path(data_dir);
    std::fs::read(&path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<DownloadIndex>(&bytes).ok())
        .unwrap_or_default()
}

fn persist_index(data_dir: &Path, index: &DownloadIndex) {
    if data_dir.as_os_str().is_empty() {
        return;
    }
    if let Err(err) = std::fs::create_dir_all(data_dir) {
        log::warn!("failed to create downloads index dir: {err}");
        return;
    }
    let path = index_path(data_dir);
    let tmp = path.with_extension("json.tmp");
    let result = serde_json::to_vec(index)
        .map_err(std::io::Error::other)
        .and_then(|bytes| std::fs::write(&tmp, bytes))
        .and_then(|()| {
            if path.exists() {
                let _ = std::fs::remove_file(&path);
            }
            std::fs::rename(&tmp, &path)
        });
    if let Err(err) = result {
        log::warn!(
            "failed to persist downloads index {}: {err}",
            path.display()
        );
        let _ = std::fs::remove_file(&tmp);
    }
}

/// Removes entries whose audio file no longer exists on disk. Returns removed video IDs.
fn prune_missing(index: &mut DownloadIndex) -> Vec<String> {
    let missing: Vec<String> = index
        .entries
        .iter()
        .filter(|(_, e)| !e.path.is_file())
        .map(|(id, _)| id.clone())
        .collect();
    if !missing.is_empty() {
        for id in &missing {
            index.entries.remove(id);
        }
        index
            .video_to_song
            .retain(|_, sid| index.entries.contains_key(sid));
        index.list_folders.retain(|_, dir| dir.is_dir());
    }
    missing
}

fn find_entry<'a>(index: &'a DownloadIndex, video_id: &str) -> Option<&'a DownloadEntry> {
    index.entries.get(video_id).or_else(|| {
        index
            .video_to_song
            .get(video_id)
            .and_then(|sid| index.entries.get(sid))
    })
}

fn remove_sidecars_and_cover(data_dir: &Path, video_id: &str, entry: &DownloadEntry) {
    for ext in ["m4a", "lrc", "txt"] {
        let p = entry.path.with_extension(ext);
        if p.exists()
            && let Err(err) = std::fs::remove_file(&p)
        {
            log::warn!("failed to delete {}: {err}", p.display());
        }
    }
    let cover = cover_path_for(data_dir, video_id);
    if cover.exists() {
        let _ = std::fs::remove_file(&cover);
    }
}

pub fn default_folder() -> PathBuf {
    directories::UserDirs::new()
        .and_then(|u| u.audio_dir().map(Path::to_path_buf))
        .unwrap_or_else(|| crate::data_dir().join("downloads"))
}

pub fn init(
    data_dir: &Path,
    folder: &str,
    per_list: bool,
    file_lyrics: FileLyrics,
    _format: FileFormat,
    opus_only: bool,
) {
    let mut g = state().lock().unwrap_or_else(|e| e.into_inner());
    g.data_dir = data_dir.to_path_buf();
    g.cfg.folder = if folder.is_empty() {
        default_folder()
    } else {
        PathBuf::from(folder)
    };
    g.cfg.per_list = per_list;
    g.cfg.file_lyrics = file_lyrics;
    // Pure native Media Foundation engine decodes AAC (.m4a) natively with zero external decoders.
    g.cfg.format = FileFormat::Aac;
    g.cfg.opus_only = opus_only;
    g.index = load_index(data_dir);
    let pruned = prune_missing(&mut g.index);
    if !pruned.is_empty() {
        persist_index(&g.data_dir, &g.index);
    }
    g.session_saves.clear();
    g.looks = g.looks.wrapping_add(1);
}

pub fn looks() -> u64 {
    state().lock().unwrap_or_else(|e| e.into_inner()).looks
}

pub fn folder() -> PathBuf {
    let g = state().lock().unwrap_or_else(|e| e.into_inner());
    if g.cfg.folder.as_os_str().is_empty() {
        default_folder()
    } else {
        g.cfg.folder.clone()
    }
}

pub fn per_list() -> bool {
    state()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .cfg
        .per_list
}

pub fn set_per_list(on: bool) {
    state()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .cfg
        .per_list = on;
}

pub fn cleanup() -> bool {
    state()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .cfg
        .cleanup
}

pub fn set_cleanup(on: bool) {
    state()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .cfg
        .cleanup = on;
}

pub fn format() -> FileFormat {
    state().lock().unwrap_or_else(|e| e.into_inner()).cfg.format
}

pub fn set_format(_f: FileFormat) {
    state().lock().unwrap_or_else(|e| e.into_inner()).cfg.format = FileFormat::Aac;
}

pub fn opus_only() -> bool {
    state()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .cfg
        .opus_only
}

pub fn set_opus_only(on: bool) {
    state()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .cfg
        .opus_only = on;
}

pub fn file_lyrics() -> FileLyrics {
    state()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .cfg
        .file_lyrics
}

pub fn set_file_lyrics(m: FileLyrics) {
    state()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .cfg
        .file_lyrics = m;
}

pub fn set_lyric_choice(
    order: Vec<(Provider, bool)>,
    pins: HashMap<String, Provider>,
    offsets: HashMap<String, f32>,
) {
    let mut g = state().lock().unwrap_or_else(|e| e.into_inner());
    g.lyric_order = order;
    g.lyric_pins = pins;
    g.lyric_offsets = offsets;
}

pub fn lyrics_picked(_video_id: &str) {}
pub fn lyrics_retimed(_video_id: &str) {}

pub fn pick_folder(ctx: &egui::Context) {
    if PICKING_FOLDER
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return;
    }
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let cur = folder();
        let chosen = crate::ui::picking(|| rfd::FileDialog::new().set_directory(cur).pick_folder());
        if let Some(dir) = chosen {
            let mut g = state().lock().unwrap_or_else(|e| e.into_inner());
            g.cfg.folder = dir;
            g.looks = g.looks.wrapping_add(1);
            drop(g);
            ctx.request_repaint();
        }
        PICKING_FOLDER.store(false, Ordering::Release);
    });
}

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

pub fn show_list(id: &str, tracks: &[Track]) {
    let list_dir = {
        let g = state().lock().unwrap_or_else(|e| e.into_inner());
        g.index.list_folders.get(id).cloned()
    };
    if let Some(dir) = list_dir.filter(|d| d.is_dir()) {
        open_dir(&dir);
        return;
    }
    if let Some(file) = tracks.iter().find_map(file_for) {
        show_file(&file);
        return;
    }
    open_folder();
}

/// O(1) index lookup for the UI thread (no filesystem `stat`).
pub fn path(video_id: &str) -> Option<PathBuf> {
    state()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .index
        .entries
        .get(video_id)
        .map(|e| e.path.clone())
}

/// O(1) index lookup for a track or its audio song counterpart when `t` is a music video.
pub fn file_for(t: &Track) -> Option<PathBuf> {
    let g = state().lock().unwrap_or_else(|e| e.into_inner());
    find_entry(&g.index, &t.id).map(|e| e.path.clone())
}

pub fn all_listed(tracks: &[Track]) -> bool {
    !tracks.is_empty() && tracks.iter().all(is_listed)
}

pub fn is_listed(t: &Track) -> bool {
    file_for(t).is_some()
}

pub fn can_play(t: &Track, allow_song: bool, clean: bool) -> bool {
    if clean && t.explicit {
        return false;
    }
    let g = state().lock().unwrap_or_else(|e| e.into_inner());
    if g.index.entries.contains_key(&t.id) {
        return true;
    }
    allow_song
        && g.index
            .video_to_song
            .get(&t.id)
            .is_some_and(|sid| g.index.entries.contains_key(sid))
}

/// Looks up a local `.m4a` file for playback and verifies it exists on disk.
/// Prunes stale entries if deleted externally.
pub fn local_audio_for_playback(video_id: &str) -> Option<(PathBuf, Option<u64>)> {
    let mut g = state().lock().unwrap_or_else(|e| e.into_inner());
    let key = if g.index.entries.contains_key(video_id) {
        video_id.to_owned()
    } else {
        g.index.video_to_song.get(video_id)?.clone()
    };
    let entry = g.index.entries.get(&key)?;
    if entry.path.is_file() {
        return Some((entry.path.clone(), entry.sidx_end));
    }
    let idx = &mut g.index;
    idx.entries.remove(&key);
    idx.video_to_song
        .retain(|_, sid| idx.entries.contains_key(sid));
    idx.list_folders.retain(|_, dir| dir.is_dir());
    g.looks = g.looks.wrapping_add(1);
    persist_index(&g.data_dir, &g.index);
    None
}

/// Checks whether `video_id` already has a verified local file on disk before downloading.
pub fn has_verified_file(
    video_id: &str,
    mark_manual: bool,
    for_video: Option<&str>,
) -> Option<PathBuf> {
    let mut g = state().lock().unwrap_or_else(|e| e.into_inner());
    let Some(path) = g.index.entries.get(video_id).map(|e| e.path.clone()) else {
        return None;
    };
    if !path.is_file() {
        let idx = &mut g.index;
        idx.entries.remove(video_id);
        idx.video_to_song
            .retain(|_, sid| idx.entries.contains_key(sid));
        idx.list_folders.retain(|_, dir| dir.is_dir());
        g.looks = g.looks.wrapping_add(1);
        persist_index(&g.data_dir, &g.index);
        return None;
    }
    let mut changed = false;
    if mark_manual
        && let Some(entry) = g.index.entries.get_mut(video_id)
        && entry.kept_only
    {
        entry.kept_only = false;
        changed = true;
    }
    if let Some(vid) = for_video
        && vid != video_id
        && g.index.video_to_song.get(vid).map(String::as_str) != Some(video_id)
    {
        g.index
            .video_to_song
            .insert(vid.to_owned(), video_id.to_owned());
        changed = true;
    }
    if changed {
        g.looks = g.looks.wrapping_add(1);
        persist_index(&g.data_dir, &g.index);
    }
    Some(path)
}

/// Registers a completed download in the index and persists `downloads.json`.
pub fn register_saved(mut entry: DownloadEntry, for_video: Option<String>) {
    let mut g = state().lock().unwrap_or_else(|e| e.into_inner());
    if entry.saved_at_ms == 0 {
        entry.saved_at_ms = now_ms();
    }
    let id = entry.track.id.clone();
    if let Some(existing) = g.index.entries.get(&id)
        && !existing.kept_only
    {
        entry.kept_only = false;
    }
    if let (Some(list_id), Some(folder)) = (&entry.list_id, &entry.list_folder) {
        g.index.list_folders.insert(list_id.clone(), folder.clone());
    }
    if let Some(vid) = for_video.filter(|v| !v.is_empty() && v != &id) {
        g.index.video_to_song.insert(vid, id.clone());
    }
    g.session_saves.push(entry.track.clone());
    g.index.entries.insert(id, entry);
    g.looks = g.looks.wrapping_add(1);
    persist_index(&g.data_dir, &g.index);
}

/// Deletes a downloaded track, its sidecar lyrics/cover, and its list folder if now empty.
pub fn delete_track(video_id: &str) -> Option<PathBuf> {
    let (data_dir, removed) = {
        let mut g = state().lock().unwrap_or_else(|e| e.into_inner());
        let Some(entry) = g.index.entries.remove(video_id) else {
            return None;
        };
        g.index.video_to_song.retain(|_, sid| sid != video_id);
        g.looks = g.looks.wrapping_add(1);
        let dir = g.data_dir.clone();
        persist_index(&dir, &g.index);
        (dir, entry)
    };
    remove_sidecars_and_cover(&data_dir, video_id, &removed);
    if let Some(list_dir) = &removed.list_folder
        && std::fs::remove_dir(list_dir).is_ok()
    {
        let mut g = state().lock().unwrap_or_else(|e| e.into_inner());
        g.index.list_folders.retain(|_, p| p != list_dir);
        persist_index(&g.data_dir, &g.index);
    }
    Some(removed.path)
}

/// Updates kept playlist memberships and optionally removes `kept_only` songs that left all lists.
pub fn relist_kept(kept: Vec<String>, lists: Vec<(String, Vec<String>)>) -> Vec<String> {
    let to_delete = {
        let mut g = state().lock().unwrap_or_else(|e| e.into_inner());
        g.index.kept_lists = kept;
        if !g.cfg.cleanup || lists.is_empty() {
            return Vec::new();
        }
        let still_kept: HashSet<&str> = lists
            .iter()
            .flat_map(|(_, ids)| ids.iter().map(String::as_str))
            .collect();
        g.index
            .entries
            .iter()
            .filter(|(id, e)| e.kept_only && !still_kept.contains(id.as_str()))
            .map(|(id, _)| id.clone())
            .collect::<Vec<_>>()
    };
    let mut deleted = Vec::new();
    for id in to_delete {
        if delete_track(&id).is_some() {
            deleted.push(id);
        }
    }
    deleted
}

pub fn check_playback_queue(
    tracks: Vec<Track>,
    picked: Option<usize>,
    allow_song: bool,
    clean: bool,
) -> CheckedPlaylist {
    let mut g = state().lock().unwrap_or_else(|e| e.into_inner());
    let mut pruned = false;
    let mut missing = HashSet::new();
    let mut queue = Vec::new();
    let mut start = None;
    let wanted_idx = picked.unwrap_or(0);

    for (i, t) in tracks.into_iter().enumerate() {
        let target_key = if g.index.entries.contains_key(&t.id) {
            Some(t.id.clone())
        } else if allow_song {
            g.index
                .video_to_song
                .get(&t.id)
                .filter(|sid| g.index.entries.contains_key(*sid))
                .cloned()
        } else {
            None
        };
        let Some(key) = target_key else {
            missing.insert(t.id.clone());
            continue;
        };
        let exists = g.index.entries.get(&key).is_some_and(|e| e.path.is_file());
        if !exists {
            g.index.entries.remove(&key);
            pruned = true;
            missing.insert(t.id.clone());
            continue;
        }
        if clean && t.explicit {
            continue;
        }
        if start.is_none() && i >= wanted_idx {
            start = Some(queue.len());
        }
        queue.push(t);
    }

    if pruned {
        let idx = &mut g.index;
        idx.video_to_song
            .retain(|_, sid| idx.entries.contains_key(sid));
        idx.list_folders.retain(|_, dir| dir.is_dir());
        g.looks = g.looks.wrapping_add(1);
        persist_index(&g.data_dir, &g.index);
    }

    CheckedPlaylist {
        queue: (!queue.is_empty()).then_some((queue, start.unwrap_or(0))),
        missing,
    }
}

pub fn any_listed(tracks: &[Track]) -> bool {
    tracks.iter().any(is_listed)
}

pub fn has_list_folder(id: &str) -> bool {
    state()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .index
        .list_folders
        .get(id)
        .is_some_and(|p| p.is_dir())
}

pub fn save_cover(video_id: &str, bytes: &[u8]) {
    if bytes.is_empty() {
        return;
    }
    let data_dir = state()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .data_dir
        .clone();
    if data_dir.as_os_str().is_empty() {
        return;
    }
    let path = cover_path_for(&data_dir, video_id);
    if let Some(parent) = path.parent()
        && let Err(err) = std::fs::create_dir_all(parent)
    {
        log::debug!("failed to create download-covers dir: {err}");
        return;
    }
    if let Err(err) = std::fs::write(&path, bytes) {
        log::debug!("failed to save offline cover {}: {err}", path.display());
    }
}

pub fn cover(id: &str) -> Option<Vec<u8>> {
    let (data_dir, resolved_id) = {
        let g = state().lock().unwrap_or_else(|e| e.into_inner());
        let resolved = if g.index.entries.contains_key(id) {
            id.to_owned()
        } else {
            g.index
                .video_to_song
                .get(id)
                .cloned()
                .unwrap_or_else(|| id.to_owned())
        };
        (g.data_dir.clone(), resolved)
    };
    if data_dir.as_os_str().is_empty() {
        return None;
    }
    std::fs::read(cover_path_for(&data_dir, &resolved_id)).ok()
}

pub fn all() -> Vec<Track> {
    let mut g = state().lock().unwrap_or_else(|e| e.into_inner());
    let pruned = prune_missing(&mut g.index);
    if !pruned.is_empty() {
        g.looks = g.looks.wrapping_add(1);
        persist_index(&g.data_dir, &g.index);
    }
    let mut list: Vec<(u64, Track)> = g
        .index
        .entries
        .values()
        .map(|e| (e.saved_at_ms, e.track.clone()))
        .collect();
    list.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.id.cmp(&b.1.id)));
    list.into_iter().map(|(_, t)| t).collect()
}

pub fn saves() -> usize {
    state()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .session_saves
        .len()
}

pub fn saved_since(from: usize) -> (usize, Vec<Track>) {
    let g = state().lock().unwrap_or_else(|e| e.into_inner());
    let len = g.session_saves.len();
    let start = from.min(len);
    let new = g.session_saves[start..].iter().rev().cloned().collect();
    (len, new)
}

fn format_lrc_timestamp(ms: u64) -> String {
    let total_cs = ms / 10;
    let cs = total_cs % 100;
    let total_secs = total_cs / 100;
    let secs = total_secs % 60;
    let mins = total_secs / 60;
    format!("[{mins:02}:{secs:02}.{cs:02}]")
}

fn sanitize_lrc_tag(value: &str) -> String {
    value.replace(['\r', '\n', '[', ']'], " ").trim().to_owned()
}

fn lyric_offset_ms(video_id: &str) -> i64 {
    let g = state().lock().unwrap_or_else(|e| e.into_inner());
    let prefix = format!("{video_id}|");
    g.lyric_offsets
        .iter()
        .find(|(k, _)| k.starts_with(&prefix))
        .map(|(_, v)| (*v * 1000.0).round() as i64)
        .unwrap_or(0)
}

/// Writes sidecar `.lrc` (for timed lyrics) or `.txt` (for plain lyrics) beside `audio_path`.
pub fn write_sidecar_lyrics(
    audio_path: &Path,
    mode: FileLyrics,
    track: &Track,
    doc: &LyricsDocument,
) {
    if mode == FileLyrics::Off || doc.lines.is_empty() {
        return;
    }
    let lrc_path = audio_path.with_extension("lrc");
    let txt_path = audio_path.with_extension("txt");
    if mode == FileLyrics::Synced && doc.format != LyricFormat::Plain {
        let user_off = lyric_offset_ms(&track.id);
        let mut content = String::new();
        let ti = sanitize_lrc_tag(&track.title);
        if !ti.is_empty() {
            content.push_str(&format!("[ti:{ti}]\n"));
        }
        let ar = sanitize_lrc_tag(&track.artist_line());
        if !ar.is_empty() {
            content.push_str(&format!("[ar:{ar}]\n"));
        }
        if let Some(ref album) = track.album {
            let al = sanitize_lrc_tag(&album.name);
            if !al.is_empty() {
                content.push_str(&format!("[al:{al}]\n"));
            }
        }
        for line in &doc.lines {
            let shifted = (line.start_ms as i64)
                .saturating_add(doc.offset_ms)
                .saturating_add(user_off)
                .max(0) as u64;
            let text = line.text.replace(['\r', '\n'], " ");
            content.push_str(&format!("{} {}\n", format_lrc_timestamp(shifted), text));
        }
        if let Err(err) = std::fs::write(&lrc_path, content) {
            log::warn!("failed to write sidecar LRC {}: {err}", lrc_path.display());
        } else {
            let _ = std::fs::remove_file(&txt_path);
        }
    } else {
        let content: String = doc
            .lines
            .iter()
            .map(|l| l.text.trim_end())
            .collect::<Vec<_>>()
            .join("\n");
        if let Err(err) = std::fs::write(&txt_path, content) {
            log::warn!("failed to write sidecar TXT {}: {err}", txt_path.display());
        } else {
            let _ = std::fs::remove_file(&lrc_path);
        }
    }
}

/// Reads offline sidecar `.lrc` or `.txt` lyrics for a downloaded track.
pub fn read_sidecar_lyrics(video_id: &str) -> Option<LyricsDocument> {
    let (audio_path, _) = local_audio_for_playback(video_id)?;
    let lrc_path = audio_path.with_extension("lrc");
    if let Ok(text) = std::fs::read_to_string(&lrc_path)
        && let Ok(doc) = yourust_lyrics::parse_lrc(&text, "LRCLIB")
        && !doc.lines.is_empty()
    {
        return Some(doc);
    }
    let txt_path = audio_path.with_extension("txt");
    if let Ok(text) = std::fs::read_to_string(&txt_path)
        && let Some(doc) = yourust_lyrics::parse_plain_lyrics(&text, "YouTube Music")
        && !doc.lines.is_empty()
    {
        return Some(doc);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use yourust_lyrics::LyricLine;

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::current_dir()
            .expect("cwd")
            .join("target")
            .join(format!("test-tmp-egui38-{label}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    fn sample_track(id: &str, title: &str, artist: &str) -> Track {
        Track {
            id: id.to_owned(),
            title: title.to_owned(),
            artists: vec![crate::model::Link {
                name: artist.to_owned(),
                id: None,
            }],
            album: Some(crate::model::Link {
                name: "Test Album".to_owned(),
                id: Some("MPREb_test".to_owned()),
            }),
            ..Default::default()
        }
    }

    #[test]
    fn sanitize_filename_handles_invalid_chars_and_reserved_windows_names() {
        assert_eq!(sanitize_filename_component("CON", 50), "_CON");
        assert_eq!(sanitize_filename_component("aux.txt", 50), "_aux.txt");
        assert_eq!(
            sanitize_filename_component("A<b>:C\"D/E\\F|G?H*...   ", 60),
            "A_b__C_D_E_F_G_H_"
        );
        assert_eq!(sanitize_filename_component("   ...  ", 32), "Untitled");
        assert_eq!(sanitize_filename_component("   LPT9  ", 32), "_LPT9");
    }

    #[test]
    fn index_lifecycle_register_query_relist_cleanup_and_delete() {
        let root = temp_dir("lifecycle");
        let data_dir = root.join("data");
        let music_dir = root.join("music");
        std::fs::create_dir_all(&music_dir).expect("music dir");

        init(
            &data_dir,
            music_dir.to_str().expect("utf8 path"),
            true,
            FileLyrics::Synced,
            FileFormat::Opus,
            false,
        );
        assert_eq!(format(), FileFormat::Aac);

        let manual = sample_track("song_manual", "Manual Song", "Artist A");
        let kept = sample_track("song_kept", "Kept Song", "Artist B");
        let mv = sample_track("mv_for_manual", "Manual Song (MV)", "Artist A");

        let (manual_path, manual_folder) =
            build_target_path(&music_dir, true, Some(("PL1", "Road Trip")), &manual);
        assert!(manual_folder.is_some());
        std::fs::create_dir_all(manual_path.parent().unwrap()).expect("create sub");
        std::fs::write(&manual_path, b"fake-m4a-manual").expect("write manual");
        save_cover(&manual.id, b"cover-bytes");

        let (kept_path, kept_folder) =
            build_target_path(&music_dir, true, Some(("PL1", "Road Trip")), &kept);
        std::fs::write(&kept_path, b"fake-m4a-kept").expect("write kept");

        let seen0 = saves();
        register_saved(
            DownloadEntry {
                track: manual.clone(),
                path: manual_path.clone(),
                list_id: Some("PL1".to_owned()),
                list_folder: manual_folder.clone(),
                kept_only: false,
                saved_at_ms: 100,
                sidx_end: Some(256),
            },
            Some(mv.id.clone()),
        );
        register_saved(
            DownloadEntry {
                track: kept.clone(),
                path: kept_path.clone(),
                list_id: Some("PL1".to_owned()),
                list_folder: kept_folder.clone(),
                kept_only: true,
                saved_at_ms: 200,
                sidx_end: Some(256),
            },
            None,
        );

        assert!(is_listed(&manual));
        assert!(is_listed(&mv));
        assert_eq!(file_for(&mv).as_deref(), Some(manual_path.as_path()));
        assert!(all_listed(&[manual.clone(), kept.clone()]));
        assert!(has_list_folder("PL1"));
        assert_eq!(cover(&mv.id).as_deref(), Some(&b"cover-bytes"[..]));

        let (seen1, added) = saved_since(seen0);
        assert_eq!(seen1, seen0 + 2);
        assert_eq!(added.len(), 2);
        assert_eq!(added[0].id, kept.id);

        // Cleanup removes kept_only song when it leaves all kept lists, keeping manual song.
        set_cleanup(true);
        let removed = relist_kept(vec!["PL1".to_owned()], vec![("PL1".to_owned(), vec![])]);
        assert_eq!(removed, vec!["song_kept".to_owned()]);
        assert!(!kept_path.exists());
        assert!(is_listed(&manual));
        assert!(manual_folder.as_ref().unwrap().is_dir());

        // Externally deleted file gets pruned by check_playback_queue.
        let checked = check_playback_queue(vec![manual.clone()], Some(0), true, false);
        assert!(checked.missing.is_empty());
        assert_eq!(checked.queue.unwrap().1, 0);

        // Write sidecar and delete manual track; empty collection subfolder should be removed.
        std::fs::write(manual_path.with_extension("lrc"), "[00:01.00] Hi\n").expect("write lrc");
        let deleted = delete_track(&manual.id);
        assert_eq!(deleted.as_deref(), Some(manual_path.as_path()));
        assert!(!manual_path.exists());
        assert!(!manual_path.with_extension("lrc").exists());
        assert!(cover(&manual.id).is_none());
        assert!(!manual_folder.unwrap().exists());
        assert!(!has_list_folder("PL1"));

        // Verify pruning of externally missing file in check_playback_queue.
        let gone = sample_track("song_gone", "Gone", "Nobody");
        let gone_path = music_dir.join("gone.m4a");
        std::fs::write(&gone_path, b"temp").expect("write gone");
        register_saved(
            DownloadEntry {
                track: gone.clone(),
                path: gone_path.clone(),
                list_id: None,
                list_folder: None,
                kept_only: false,
                saved_at_ms: 300,
                sidx_end: None,
            },
            None,
        );
        std::fs::remove_file(&gone_path).expect("remove gone");
        let checked2 = check_playback_queue(vec![gone.clone()], Some(0), true, false);
        assert!(checked2.queue.is_none());
        assert!(checked2.missing.contains("song_gone"));
        assert!(!is_listed(&gone));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn sidecar_lyrics_roundtrip_synced_lrc_and_plain_txt() {
        let root = temp_dir("lyrics");
        let data_dir = root.join("data");
        let music_dir = root.join("music");
        std::fs::create_dir_all(&music_dir).expect("music dir");
        init(
            &data_dir,
            music_dir.to_str().expect("utf8 path"),
            false,
            FileLyrics::Synced,
            FileFormat::Aac,
            false,
        );

        let track = sample_track("song_lyr", "Lyric Song", "Singer");
        let audio_path = music_dir.join("Singer - Lyric Song [song_lyr].m4a");
        std::fs::write(&audio_path, b"fake-m4a").expect("write m4a");
        register_saved(
            DownloadEntry {
                track: track.clone(),
                path: audio_path.clone(),
                list_id: None,
                list_folder: None,
                kept_only: false,
                saved_at_ms: 1,
                sidx_end: None,
            },
            None,
        );

        let synced_doc = LyricsDocument {
            provider: "LRCLIB".to_owned(),
            format: LyricFormat::LineSynced,
            lines: vec![
                LyricLine {
                    start_ms: 12_340,
                    end_ms: None,
                    text: "First line".to_owned(),
                    words: Vec::new(),
                    roman: None,
                    translation: None,
                },
                LyricLine {
                    start_ms: 65_500,
                    end_ms: None,
                    text: "Second line".to_owned(),
                    words: Vec::new(),
                    roman: None,
                    translation: None,
                },
            ],
            offset_ms: 0,
            matched_title: None,
            matched_artist: None,
            duration_secs: None,
            language: None,
            attribution: None,
        };

        write_sidecar_lyrics(&audio_path, FileLyrics::Synced, &track, &synced_doc);
        assert!(audio_path.with_extension("lrc").is_file());
        let parsed_lrc = read_sidecar_lyrics(&track.id).expect("read lrc");
        assert_eq!(parsed_lrc.format, LyricFormat::LineSynced);
        assert_eq!(parsed_lrc.lines.len(), 2);
        assert_eq!(parsed_lrc.lines[0].start_ms, 12_340);
        assert_eq!(parsed_lrc.lines[0].text, "First line");
        assert_eq!(parsed_lrc.lines[1].start_ms, 65_500);

        write_sidecar_lyrics(&audio_path, FileLyrics::Plain, &track, &synced_doc);
        assert!(!audio_path.with_extension("lrc").exists());
        assert!(audio_path.with_extension("txt").is_file());
        let parsed_txt = read_sidecar_lyrics(&track.id).expect("read txt");
        assert_eq!(parsed_txt.format, LyricFormat::Plain);
        assert_eq!(parsed_txt.lines.len(), 2);
        assert_eq!(parsed_txt.lines[1].text, "Second line");

        let _ = std::fs::remove_dir_all(&root);
    }
}
