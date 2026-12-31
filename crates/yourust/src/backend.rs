//! Backend adapter wiring `ytm-rs` UI requests to YouRust's existing backend crates
//! (`yourust-source`, `yourust-lyrics`, and `yourust-platform`).

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crossbeam_channel::Sender;
use tokio::runtime::Runtime;
use yourust_lyrics::{LyricFormat, LyricsDocument, LyricsProvider, LyricsService, TrackQuery};
use yourust_platform::{
    AppPaths, SessionStore,
    cookies::{format_netscape_cookie_file, parse_manual_cookies},
};
use yourust_source::{
    AlbumDetail, AlbumId, AlbumSummary, ArtistDetail, ArtistId, ArtistSummary, AuthCookies,
    DefaultHttpTransport, HomeFeed, HomeSection, HttpTransport, LikeStatus, MusicSource,
    PlaylistDetail, PlaylistId, PlaylistSummary, SearchResults as SourceSearchResults, SearchScope,
    SourceError, Thumbnail, TrackId, TrackRating, TrackSummary, YtmClient,
};

use crate::art::Art;
use crate::audio::{AudioCmd, AudioHandle};
use crate::link::Link;
use crate::lyrics::{self, Line, Lyrics, LyricsSet, Part, Provider, Sync as LyricSync};
use crate::model::{self, Card, Shelf, ShelfKind, Target, Thumb, Track};
use crate::{innertube, ytm, ytmapi};

#[derive(Default)]
pub struct UnlikeVersions {
    pub stand_ins: HashMap<String, String>,
    pub keep: HashSet<String>,
}

pub enum Req {
    Home(Option<String>),
    HomeMore(String),
    MoreQuickPicks(String),
    Explore(Vec<String>),
    Mood(String),
    Search(String),
    SearchSignedOut(String),
    SearchIn {
        query: String,
        scope: ytm::Scope,
    },
    SearchMore {
        query: String,
        scope: ytm::Scope,
        section: SearchSection,
        token: String,
    },
    Suggest {
        query: String,
        round: u64,
    },
    Link {
        link: Link,
        to: LinkUse,
    },
    ForgetSearch(String),
    Album {
        id: String,
        load: u64,
    },
    Artist(String),
    ArtistReleases {
        id: String,
        asked: std::time::Instant,
        shelf: usize,
        source: ArtistReleaseSource,
    },
    Playlist {
        id: String,
        load: u64,
        stream: bool,
    },
    Library,
    History,
    Uploads,
    Account,
    Channels,
    SwitchChannel {
        page_id: Option<String>,
        epoch: u64,
    },
    ServerQueue,
    SongRating {
        video_id: String,
        round: u64,
    },
    Upload(Vec<PathBuf>),
    Download {
        track: Track,
        for_video: Option<String>,
    },
    DownloadMany {
        target: Option<Target>,
        title: String,
        tracks: Option<Vec<Track>>,
        confirmed: bool,
        kept: Option<KeptDownload>,
    },
    Delete {
        track: Track,
    },
    KeptListed {
        kept: Vec<String>,
        lists: Vec<(String, Vec<String>)>,
    },
    Lyrics(Track),
    LyricsFromSource {
        track: Track,
        backend: String,
        /// `true`: switch to the fetched lyrics. `false`: only probe whether the source has any.
        pick: bool,
    },
    Segments {
        video_id: String,
    },
    ArtistPicture {
        id: String,
        name: String,
    },
    LyricsExtras {
        video_id: String,
        source: String,
        lines: Vec<String>,
        lang: Option<String>,
        target: String,
    },
    Art {
        key: String,
        url: Option<String>,
    },
    Radio {
        seed: String,
        song_of: Option<Track>,
        smart: bool,
        mix: Option<String>,
        ask: u64,
    },
    Comments {
        video_id: String,
    },
    Related {
        video_id: String,
        generation: u64,
        epoch: u64,
    },
    CommentsPage {
        token: String,
    },
    CommentAction {
        endpoint: String,
        body: serde_json::Value,
        tag: String,
    },
    PlayCollection {
        target: Target,
    },
    Play {
        video_id: String,
        generation: u64,
        at: Duration,
        report: bool,
        song_of: Option<Track>,
        song: Option<Box<Track>>,
    },
    VideoStream {
        video_id: String,
        max_height: u32,
    },
    MusicVideo(Track),
    SongVersion(Track),
    Canvas(Track),
    Prefetch {
        video_id: String,
        song_of: Option<Track>,
    },
    StageNext {
        video_id: String,
        after: u64,
        generation: u64,
        song_of: Option<Track>,
        fallback_duration_ms: u64,
    },
    GaplessStarted {
        video_id: String,
        generation: u64,
    },
    Like {
        video_id: String,
        like: bool,
    },
    UnlikeBoth {
        song: String,
        video: String,
    },
    LikeMany {
        video_ids: Vec<String>,
        like: bool,
        versions: UnlikeVersions,
    },
    Dislike {
        video_id: String,
        skip_generation: Option<u64>,
    },
    RemoveRating {
        video_id: String,
        was_disliked: bool,
    },
    CreatePlaylist {
        title: String,
        video_ids: Vec<String>,
    },
    EditPlaylist {
        id: String,
        title: String,
        description: String,
        privacy: Option<String>,
        cover: Option<CoverChange>,
    },
    SortPlaylist {
        id: String,
        actions: serde_json::Value,
    },
    AddToPlaylist {
        playlist_id: String,
        tracks: Vec<Track>,
        duplicates: ytm::Duplicates,
    },
    PlaylistsWith(String),
    RemoveFromPlaylist {
        playlist_id: String,
        items: Vec<(String, String)>,
    },
    MoveInPlaylist {
        playlist_id: String,
        move_id: u64,
        set_id: String,
        before: Option<String>,
    },
    DeletePlaylist(String),
    DeleteUpload {
        entity: String,
        title: String,
    },
    Credits(Track),
    Collaboration(String),
    SetCollaboration {
        info: ytm::Collaboration,
        change: ytm::CollabChange,
    },
    SaveToLibrary {
        target: Target,
        save: bool,
    },
    SpeedDial {
        target: Target,
        pin: bool,
    },
    Subscribe {
        channel_id: String,
        on: bool,
    },
    SetCookie(String),
    Logout,
    Reachable,
}

impl Req {
    fn name(&self) -> &'static str {
        match self {
            Req::Home(_) | Req::HomeMore(_) => crate::tr!("settings-home"),
            Req::MoreQuickPicks(_) => crate::tr!("nav-quick-picks"),
            Req::Explore(_) => crate::tr!("nav-explore"),
            Req::Mood(_) => crate::tr!("nav-mood-genres"),
            Req::Search(_)
            | Req::SearchSignedOut(_)
            | Req::SearchIn { .. }
            | Req::SearchMore { .. }
            | Req::Suggest { .. } => crate::tr!("settings-search"),
            Req::ForgetSearch(_) => crate::tr!("nav-remove-recent-search"),
            Req::Album { .. } => crate::tr!("ui-album"),
            Req::Artist(_) | Req::ArtistReleases { .. } => crate::tr!("ui-artist"),
            Req::Playlist { .. } => crate::tr!("transfer-playlist"),
            Req::Library => crate::tr!("nav-library"),
            Req::History => crate::tr!("nav-history"),
            Req::Uploads => crate::tr!("nav-uploads"),
            Req::Account => crate::tr!("settings-account"),
            Req::Channels => crate::tr!("settings-channel"),
            Req::SwitchChannel { .. } => crate::tr!("backend-channel-switch"),
            Req::ServerQueue => crate::tr!("ui-queue"),
            Req::SongRating { .. } | Req::RemoveRating { .. } => crate::tr!("backend-rating"),
            Req::Upload(_) => crate::tr!("nav-upload-music"),
            Req::Download { .. } | Req::DownloadMany { .. } => crate::tr!("settings-download"),
            Req::Delete { .. } | Req::KeptListed { .. } => crate::tr!("widget-delete-download"),
            Req::Lyrics(_) | Req::LyricsFromSource { .. } => crate::tr!("settings-lyrics"),
            Req::Segments { .. } => "SponsorBlock",
            Req::ArtistPicture { .. } => crate::tr!("discord-artist-photo"),
            Req::LyricsExtras { .. } => crate::tr!("settings-translation"),
            Req::Art { .. } => crate::tr!("discord-album-art"),
            Req::Radio { .. } => crate::tr!("ui-radio"),
            Req::Comments { .. } | Req::CommentsPage { .. } | Req::CommentAction { .. } => {
                crate::tr!("player-comments")
            }
            Req::Related { .. } => crate::tr!("player-related"),
            Req::Link { .. } => crate::tr!("link-open"),
            Req::PlayCollection { .. }
            | Req::Play { .. }
            | Req::Prefetch { .. }
            | Req::StageNext { .. }
            | Req::GaplessStarted { .. } => crate::tr!("settings-playback"),
            Req::VideoStream { .. } | Req::MusicVideo(_) | Req::SongVersion(_) => {
                crate::tr!("ui-video")
            }
            Req::Canvas(_) => crate::tr!("settings-animated-covers"),
            Req::Like { .. } | Req::LikeMany { .. } | Req::UnlikeBoth { .. } => {
                crate::tr!("ui-like")
            }
            Req::Dislike { .. } => crate::tr!("ui-dislike-song"),
            Req::CreatePlaylist { .. } => crate::tr!("transfer-create-playlist"),
            Req::EditPlaylist { .. } => crate::tr!("dialog-edit-playlist"),
            Req::SortPlaylist { .. } => crate::tr!("ui-sort"),
            Req::AddToPlaylist { .. } | Req::PlaylistsWith(_) => crate::tr!("ui-add-playlist"),
            Req::RemoveFromPlaylist { .. } => crate::tr!("ui-remove-playlist"),
            Req::MoveInPlaylist { .. } => crate::tr!("backend-move-playlist"),
            Req::DeletePlaylist(_) => crate::tr!("dialog-delete-playlist"),
            Req::DeleteUpload { .. } => crate::tr!("dialog-delete-upload"),
            Req::Credits(_) => crate::tr!("ui-song-info"),
            Req::Collaboration(_) | Req::SetCollaboration { .. } => crate::tr!("ui-collaborate"),
            Req::SaveToLibrary { save: true, .. } => crate::tr!("ui-save-library"),
            Req::SaveToLibrary { save: false, .. } => crate::tr!("ui-remove-library"),
            Req::SpeedDial { pin: true, .. } => crate::tr!("widget-pin-speed-dial"),
            Req::SpeedDial { pin: false, .. } => crate::tr!("widget-unpin-speed-dial"),
            Req::Subscribe { .. } => crate::tr!("ui-subscribe"),
            Req::SetCookie(_) => crate::tr!("nav-sign-in"),
            Req::Logout => crate::tr!("settings-sign-out"),
            Req::Reachable => crate::tr!("settings-network"),
        }
    }

    fn quiet(&self) -> bool {
        matches!(
            self,
            Req::Suggest { .. }
                | Req::Account
                | Req::Channels
                | Req::ServerQueue
                | Req::SongRating { .. }
                | Req::Art { .. }
                | Req::Radio { smart: true, .. }
                | Req::Prefetch { .. }
                | Req::StageNext { .. }
                | Req::GaplessStarted { .. }
                | Req::HomeMore(_)
                | Req::Lyrics(_)
                | Req::LyricsFromSource { .. }
                | Req::Segments { .. }
                | Req::ArtistPicture { .. }
                | Req::MusicVideo(_)
                | Req::SongVersion(_)
                | Req::LyricsExtras { .. }
                | Req::Comments { .. }
                | Req::CommentsPage { .. }
                | Req::CommentAction { .. }
                | Req::Related { .. }
                | Req::Reachable
                | Req::KeptListed { .. }
        )
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum LinkUse {
    Open,
    Queue,
    Preview,
}

pub enum LinkTo {
    Page(Target),
    Song(Track),
    InList(Target, Vec<Track>, usize),
}

pub struct Explore {
    pub new_albums: Vec<Card>,
    pub charts: Vec<Card>,
    pub top: Vec<Track>,
    pub moods: Vec<ytm::MoodGroup>,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum SearchSection {
    Songs,
    Videos,
}

pub struct SearchResults {
    pub query: String,
    pub scope: ytm::Scope,
    pub tracks: Vec<Track>,
    pub tracks_more: Option<String>,
    pub tracks_more_loading: bool,
    pub videos: Vec<Track>,
    pub videos_more: Option<String>,
    pub videos_more_loading: bool,
    pub albums: Vec<Card>,
    pub artists: Vec<Card>,
    pub playlists: Vec<Card>,
    pub community: Vec<Card>,
    pub podcasts: Vec<Card>,
    pub episodes: Vec<Track>,
}

pub struct Collection {
    pub id: String,
    pub is_album: bool,
    pub save_id: Option<String>,
    pub mix: Option<String>,
    pub title: String,
    pub subtitle: String,
    pub artists: Vec<model::Link>,
    pub description: Option<String>,
    pub thumbs: Vec<Thumb>,
    pub tracks: Vec<Track>,
    pub set_ids: Vec<Option<String>>,
    pub count: Option<u64>,
    pub owned: bool,
    pub sorts: Vec<PlaylistSort>,
}

pub struct PlaylistSort {
    pub name: String,
    pub on: bool,
    pub manual: bool,
    pub actions: serde_json::Value,
}

impl Collection {
    pub fn is_show(&self) -> bool {
        ytm::list_id(&self.id) != self.id
    }

    pub fn item_count(&self, count: u64) -> String {
        if self.is_show() {
            crate::tr!("status-episodes", count = count)
        } else {
            crate::tr!("status-songs", count = count)
        }
    }

    pub fn byline(&self) -> String {
        match self.count {
            Some(n) if self.subtitle.is_empty() => self.item_count(n),
            Some(n) => format!("{} • {}", self.subtitle, self.item_count(n)),
            None => self.subtitle.clone(),
        }
    }

    pub fn move_row(&mut self, from: usize, gap: usize) -> Option<(String, Option<String>)> {
        let n = self.tracks.len();
        if from >= n || gap > n || self.set_ids.len() != n {
            return None;
        }
        let entry = self.set_ids[from].clone()?;
        let next = if gap < n {
            Some(self.set_ids[gap].clone()?)
        } else {
            None
        };
        let to = if gap > from { gap - 1 } else { gap };
        let (t, set) = (self.tracks.remove(from), self.set_ids.remove(from));
        self.tracks.insert(to, t);
        self.set_ids.insert(to, set);
        Some((entry, next))
    }

    pub fn remove_rows(&mut self, rows: &[usize]) {
        for &i in rows.iter().rev() {
            if i < self.tracks.len() {
                self.tracks.remove(i);
                if i < self.set_ids.len() {
                    self.set_ids.remove(i);
                }
                self.count = self.count.map(|n| n.saturating_sub(1));
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArtistReleaseSource {
    pub browse_id: String,
    pub params: String,
    pub continuation: Option<String>,
    pub single: bool,
}

pub type ArtistReleasePage = (Vec<Card>, Option<String>);

pub enum ArtistReleaseLoad {
    Ready(ArtistReleaseSource),
    Loading(ArtistReleaseSource),
    Failed(ArtistReleaseSource),
    Exhausted,
}

pub struct ArtistReleaseShelf {
    pub title: String,
    pub cards: Vec<Card>,
    pub load: ArtistReleaseLoad,
}

impl ArtistReleaseShelf {
    pub fn start(&mut self) -> Option<ArtistReleaseSource> {
        let source = match &self.load {
            ArtistReleaseLoad::Ready(source) | ArtistReleaseLoad::Failed(source) => source.clone(),
            _ => return None,
        };
        self.load = ArtistReleaseLoad::Loading(source.clone());
        Some(source)
    }

    pub fn finish(&mut self, page: Option<ArtistReleasePage>, artist: &model::Link) {
        let ArtistReleaseLoad::Loading(source) = &self.load else {
            return;
        };
        let Some((cards, next)) = page else {
            self.load = ArtistReleaseLoad::Failed(source.clone());
            return;
        };
        let mut seen: HashSet<String> = self
            .cards
            .iter()
            .filter_map(|c| match &c.target {
                Target::Album(id) => Some(id.clone()),
                _ => None,
            })
            .collect();
        self.cards.extend(
            cards
                .into_iter()
                .filter(|c| matches!(&c.target, Target::Album(id) if seen.insert(id.clone())))
                .map(|c| ytm::artist_release_card(c, artist, source.single)),
        );
        self.load = match next {
            Some(next) => ArtistReleaseLoad::Ready(ArtistReleaseSource {
                continuation: Some(next),
                ..source.clone()
            }),
            None => ArtistReleaseLoad::Exhausted,
        };
    }
}

pub struct ArtistPage {
    pub id: String,
    pub name: String,
    pub banner: Vec<Thumb>,
    pub subscribers: Option<u64>,
    pub monthly_audience: Option<u64>,
    pub subscribed: bool,
    pub channel_id: Option<String>,
    pub mix: Option<String>,
    pub asked: std::time::Instant,
    pub description: Option<String>,
    pub top: Vec<Track>,
    pub top_playlist: Option<String>,
    pub releases: Vec<ArtistReleaseShelf>,
    pub videos: Vec<Card>,
    pub library: Vec<Card>,
    pub playlists: Vec<Card>,
    pub similar: Vec<Card>,
}

pub struct Library {
    pub playlists: Vec<Card>,
    pub albums: Vec<Card>,
    pub podcasts: Vec<Card>,
    pub artists: Vec<Card>,
    pub playlists_failed: bool,
    pub albums_failed: bool,
    pub artists_failed: bool,
}

pub struct Channels {
    pub list: Vec<ytm::Channel>,
    pub current: Option<String>,
    pub epoch: u64,
}

pub enum CoverChange {
    Set(Vec<u8>),
    Remove,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PlaylistChange {
    Added,
    Updated,
    Sorted,
    SortFailed,
    Removed,
    Deleted,
    SavedToLibrary,
    RemovedFromLibrary,
}

#[derive(Clone)]
pub struct KeptDownload {
    pub id: String,
    cancelled: Arc<AtomicBool>,
}

impl KeptDownload {
    pub fn new(id: &str) -> Self {
        Self {
            id: id.to_owned(),
            cancelled: Arc::default(),
        }
    }

    pub fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.cancelled, &other.cancelled)
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }
}

#[derive(Clone, Debug, Default)]
pub struct DownloadRun {
    pub key: String,
    pub title: String,
    pub total: usize,
    pub done: usize,
    pub saved: usize,
    pub skipped: usize,
    pub failed: Vec<String>,
    pub failed_ids: Vec<String>,
    pub cancelled: bool,
    pub quiet: bool,
    pub kept_as: Option<String>,
}

impl DownloadRun {
    pub fn finished(&self) -> bool {
        self.done >= self.total
    }
}

pub enum Resp {
    Home(ytm::HomePage),
    HomeMore(ytm::HomePage),
    QuickPicksMore {
        seed: String,
        tracks: Vec<Track>,
    },
    Explore(Explore),
    Mood(ytm::MoodPage),
    Search(SearchResults),
    SearchIn(SearchResults),
    SearchMore {
        query: String,
        scope: ytm::Scope,
        section: SearchSection,
        token: String,
        tracks: Vec<Track>,
        continuation: Option<String>,
    },
    VideoStream {
        video_id: String,
        max_height: u32,
        stream: Option<innertube::VideoStream>,
    },
    Canvas {
        video_id: String,
        clip: Option<String>,
    },
    Suggest {
        query: String,
        round: u64,
        terms: Vec<ytm::Suggestion>,
        hits: Vec<Card>,
    },
    Collection {
        load: u64,
        c: Collection,
        more: bool,
    },
    CollectionMore {
        id: String,
        load: u64,
        tracks: Vec<Track>,
        set_ids: Vec<Option<String>>,
        more: bool,
        failed: bool,
    },
    Artist(ArtistPage),
    ArtistReleases {
        id: String,
        asked: std::time::Instant,
        shelf: usize,
        page: Option<ArtistReleasePage>,
    },
    Library(Library),
    History(Vec<Track>),
    Uploads(Vec<Track>),
    UploadDeleted(Vec<Track>),
    Account {
        name: Option<String>,
        photo: Option<String>,
    },
    Channels(Channels),
    SwitchedChannel {
        page_id: Option<String>,
        epoch: u64,
        error: Option<String>,
    },
    ServerQueue(ytm::ServerQueue),
    Uploaded {
        done: usize,
        failed: Vec<String>,
    },
    Downloaded {
        title: String,
        path: PathBuf,
    },
    Deleted {
        id: String,
        title: String,
        path: Option<PathBuf>,
    },
    KeptDeleted(Vec<String>),
    Downloads(Vec<DownloadRun>),
    ConfirmDownload {
        target: Option<Target>,
        title: String,
        tracks: Vec<Track>,
        count: usize,
        kept: Option<KeptDownload>,
    },
    KeptDownloadChecked(KeptDownload),
    Lyrics {
        video_id: String,
        lyrics: LyricsSet,
    },
    LyricsSource {
        video_id: String,
        backend: String,
        lyrics: Option<Lyrics>,
        pick: bool,
    },
    UnisonCredit {
        video_id: String,
        credits: Vec<(Provider, lyrics::UnisonCredit)>,
    },
    Segments {
        video_id: String,
        segments: Vec<crate::sponsorblock::Segment>,
    },
    ArtistPicture {
        id: String,
        pic: Option<crate::discord::Badge>,
    },
    LyricsExtras {
        video_id: String,
        source: String,
        target: String,
        extras: crate::translate::Extras,
    },
    Art {
        key: String,
        art: Option<Art>,
    },
    Radio {
        seed: String,
        tracks: Vec<Track>,
        smart: bool,
        ask: u64,
    },
    RadioFailed {
        ask: u64,
    },
    CommentsPage {
        token: String,
        page: Option<serde_json::Value>,
    },
    Related {
        generation: u64,
        epoch: u64,
        shelves: Option<Vec<Shelf>>,
    },
    Link {
        link: Link,
        to: LinkUse,
        found: Result<LinkTo, String>,
    },
    PlayQueue {
        target: Target,
        title: String,
        tracks: Vec<Track>,
    },
    Liked {
        video_id: String,
        like: bool,
        other: Option<String>,
    },
    Disliked {
        video_id: String,
        skip_generation: Option<u64>,
        ok: bool,
    },
    RatingRemoved {
        video_id: String,
        was_disliked: bool,
        ok: bool,
    },
    SongRating {
        video_id: String,
        round: u64,
        rating: Option<ytm::SongRating>,
    },
    LikeProgress {
        taken: Vec<String>,
        done: usize,
        total: usize,
        like: bool,
    },
    LikedMany {
        video_ids: Vec<String>,
        failed: Vec<String>,
        like: bool,
        others: Vec<String>,
    },
    Subscribed {
        channel_id: String,
        on: bool,
        ok: bool,
    },
    PlaylistCreated {
        id: String,
        songs: usize,
    },
    PlaylistChanged {
        id: String,
        change: PlaylistChange,
    },
    RemoveFailed {
        id: String,
        video_ids: Vec<String>,
        error: String,
    },
    DeleteFailed {
        error: String,
    },
    AddedToPlaylist {
        id: String,
        video_ids: Vec<String>,
        error: Option<String>,
    },
    AlreadyInPlaylist {
        id: String,
        tracks: Vec<Track>,
    },
    PlaylistsWith {
        video_id: String,
        ids: Option<HashSet<String>>,
    },
    PlaylistMoved {
        id: String,
        move_id: u64,
        ok: bool,
    },
    Credits {
        video_id: String,
        credits: Option<Vec<ytm::Credit>>,
    },
    Collaboration(ytm::Collaboration),
    PlayError {
        generation: u64,
        msg: String,
        offer_backup_at: Option<Duration>,
    },
    PlayingAs {
        generation: u64,
        listed: String,
        song: Option<Track>,
    },
    StagedSong {
        generation: u64,
        listed: String,
        song: Track,
    },
    MusicVideo {
        song: String,
        video: Option<ytm::MusicVideo>,
    },
    SongVersion {
        video: String,
        song: Option<Track>,
    },
    LoggedIn(bool),
    SearchForgotten,
    SpeedDialChanged {
        pinned: bool,
    },
    Error(String),
    Offline,
    LoadFailed {
        load: u64,
        failed: Box<Resp>,
    },
    Reachable(bool),
}

const CHANNEL_PAGE_ID_FILE: &str = "channel_page_id";

// Make `load_saved_page_id` crate-visible so `audio::spawn` can sync `page_id` at startup.
pub(crate) fn load_saved_page_id(data_dir: &Path) -> Option<String> {
    std::fs::read_to_string(data_dir.join(CHANNEL_PAGE_ID_FILE))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn save_page_id(data_dir: &Path, page_id: Option<&str>) -> std::io::Result<()> {
    let path = data_dir.join(CHANNEL_PAGE_ID_FILE);
    match page_id.map(str::trim).filter(|s| !s.is_empty()) {
        Some(pid) => {
            std::fs::create_dir_all(data_dir)?;
            std::fs::write(path, pid)
        }
        None => match std::fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(err),
        },
    }
}

#[derive(Clone)]
pub struct Backend {
    rt: Arc<Runtime>,
    api: Arc<ytmapi::Api>,
    tx: Sender<Resp>,
    audio: AudioHandle,
    wake: Arc<dyn Fn() + Send + Sync>,
    data_dir: PathBuf,
    ytm: Arc<YtmClient<DefaultHttpTransport>>,
    transfer_account: Arc<Mutex<()>>,
    like_lock: Arc<tokio::sync::Mutex<()>>,
    stream_client: Arc<yourust_source::InnerTubeStreamClient<DefaultHttpTransport>>,
    lyrics: Arc<LyricsService>,
    lyric_order: Arc<Mutex<Vec<(Provider, bool)>>>,
    lyric_pins: Arc<Mutex<HashMap<String, Provider>>>,
    sessions: Arc<SessionStore>,
    cookie_jar: Arc<Mutex<Option<String>>>,
    refresh_state: Arc<Mutex<Option<Instant>>>,
    track_cache: Arc<Mutex<HashMap<String, Track>>>,
    video_stream_cache: Arc<Mutex<HashMap<(String, u32), (innertube::VideoStream, Instant)>>>,
    home_epoch: Arc<AtomicU64>,
    latest_suggest_round: Arc<AtomicU64>,
    download_runs: Arc<Mutex<Vec<DownloadRun>>>,
    download_cancels: Arc<Mutex<HashMap<String, Arc<AtomicBool>>>>,
    download_batch_seq: Arc<AtomicU64>,
}

fn suggest_round_is_current(latest: &AtomicU64, round: u64) -> bool {
    latest.load(Ordering::Acquire) <= round
}

struct PlainSourceBridge(Arc<YtmClient<DefaultHttpTransport>>);

impl LyricsProvider for PlainSourceBridge {
    fn name(&self) -> &'static str {
        "YouTube Music"
    }

    fn is_unofficial(&self) -> bool {
        false
    }

    fn fetch(
        &self,
        query: &TrackQuery,
    ) -> Result<Option<LyricsDocument>, yourust_lyrics::LyricsError> {
        let Some(video_id) = query.track_id.as_deref() else {
            return Ok(None);
        };
        let Ok(Some(text)) = self.0.get_track_lyrics(&TrackId(video_id.to_owned())) else {
            return Ok(None);
        };
        let Some(mut doc) = yourust_lyrics::parse_plain_lyrics(&text, "YouTube Music") else {
            return Ok(None);
        };
        if doc.lines.is_empty() {
            return Ok(None);
        }
        doc.matched_title = Some(query.title.clone());
        doc.matched_artist = Some(query.artist.clone());
        doc.duration_secs = query.duration_secs;
        Ok(Some(doc))
    }
}

impl Backend {
    pub fn new(
        storage: PathBuf,
        tx: Sender<Resp>,
        audio: AudioHandle,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> anyhow::Result<Self> {
        std::fs::create_dir_all(&storage)?;
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .max_blocking_threads(32)
            .thread_keep_alive(Duration::from_secs(15))
            .thread_name("yourust-net")
            .enable_all()
            .build()?;

        let app_paths = if std::env::var_os("YTM_DATA_DIR").is_some() {
            AppPaths::from_roots(storage.clone(), storage.clone())
        } else {
            AppPaths::from_env()
                .unwrap_or_else(|_| AppPaths::from_roots(storage.clone(), storage.clone()))
        };
        let sessions = Arc::new(SessionStore::new(&app_paths.data_dir));
        let ytm_cache = app_paths.cache_dir.join("ytm");
        let ytm = Arc::new(YtmClient::new(ytm_cache));
        let stream_client = crate::audio::shared_stream_client();
        stream_client.set_js_cache_dir(Some(app_paths.cache_dir.join("player-js")));

        let cleaned = yourust_platform::cleanup_stale_temp_cookie_files(&app_paths.data_dir);
        if cleaned > 0 {
            log::info!("removed {cleaned} stale temp cookie file(s)");
        }

        let saved_page_id = load_saved_page_id(&storage);
        let mut initial_jar = None;
        if let Ok(Some((netscape, _))) = sessions.load_netscape_cookies()
            && let Some(auth) = AuthCookies::from_netscape_text(&netscape)
        {
            ytm.set_auth_cookies(Some(auth.clone()));
            ytm.set_page_id(saved_page_id.clone());
            stream_client.set_page_id(saved_page_id);
            stream_client.set_auth_cookies(Some(auth));
            initial_jar = Some(netscape);
        }

        let cookie_jar = Arc::new(Mutex::new(initial_jar));
        let refresh_state: Arc<Mutex<Option<Instant>>> = Arc::new(Mutex::new(None));

        let api = Arc::new(ytmapi::Api::default());
        api.set_account_scope(ytm.account_scope());

        // Wire live Set-Cookie rotation persistence across both InnerTube clients.
        {
            let jar_c = cookie_jar.clone();
            let sessions_c = sessions.clone();
            let ytm_w = Arc::downgrade(&ytm);
            let stream_w = Arc::downgrade(&stream_client);
            let rotate_hook: Arc<dyn Fn(&[String]) + Send + Sync> = Arc::new(move |set_cookies| {
                let updated = {
                    let mut jar = jar_c.lock().unwrap_or_else(|e| e.into_inner());
                    let Some(cur) = jar.as_deref() else {
                        return;
                    };
                    let Some(next) =
                        yourust_platform::apply_set_cookies_to_netscape(cur, set_cookies)
                    else {
                        return;
                    };
                    *jar = Some(next.clone());
                    next
                };
                if let Err(err) = sessions_c.save_netscape_cookies(&updated) {
                    log::warn!("failed to persist rotated YouTube cookies: {err}");
                }
                if let Some(y) = ytm_w.upgrade() {
                    let _ = y.update_rotated_cookies(set_cookies);
                }
                if let Some(s) = stream_w.upgrade() {
                    let _ = s.update_rotated_cookies(set_cookies);
                }
                log::debug!(
                    "persisted {} rotated YouTube Set-Cookie header(s)",
                    set_cookies.len()
                );
            });
            ytm.set_cookie_rotate_hook(Some(rotate_hook.clone()));
            stream_client.set_cookie_rotate_hook(Some(rotate_hook));
        }

        // Wire transparent session refresh on HTTP 401 / loggedOut=true.
        {
            let ytm_w = Arc::downgrade(&ytm);
            let stream_w = Arc::downgrade(&stream_client);
            let jar_c = cookie_jar.clone();
            let refresh_c = refresh_state.clone();
            let sessions_c = sessions.clone();
            let data_dir_c = storage.clone();
            let login_profile = storage.join("webview");
            let api_c = api.clone();
            let audio_c = audio.clone();
            let tx_c = tx.clone();
            let wake_c = wake.clone();

            ytm.set_auth_refresher(Some(Arc::new(move |failed_cookie_header| {
                let ytm_ref = ytm_w.upgrade()?;
                let stream_ref = stream_w.upgrade()?;
                let mut last_failed = refresh_c.lock().unwrap_or_else(|e| e.into_inner());
                let current = ytm_ref.auth_cookies()?;
                if current.cookie_header() != failed_cookie_header {
                    return Some(current);
                }
                if last_failed.is_some_and(|at| at.elapsed() < Duration::from_secs(15)) {
                    return None;
                }

                // Attempt 1: lightweight HTTP GET to music.youtube.com for rotated cookies.
                let http_res = DefaultHttpTransport::new().send_request(
                    "GET",
                    "https://music.youtube.com/",
                    &[
                        ("Cookie", current.cookie_header()),
                        ("Origin", "https://music.youtube.com"),
                        ("Referer", "https://music.youtube.com/"),
                    ],
                    None,
                    true,
                );
                if let Ok(resp) = &http_res
                    && !resp.set_cookies.is_empty()
                {
                    let _ = ytm_ref.update_rotated_cookies(&resp.set_cookies);
                    if matches!(ytm_ref.probe_authenticated_account(), Ok(true)) {
                        log::info!("YouTube session refreshed via HTTP Set-Cookie rotation");
                        *last_failed = None;
                        return ytm_ref.auth_cookies();
                    }
                }

                // Attempt 2: silent offscreen WebView2 DBSC refresh using preserved app-private profile.
                #[cfg(windows)]
                if login_profile.is_dir() {
                    match yourust_platform::run_webview2_silent_refresh(&login_profile) {
                        Ok(cookies) => {
                            let netscape = yourust_platform::format_netscape_cookie_file(&cookies);
                            if let Some(auth) = AuthCookies::from_netscape_text(&netscape) {
                                *jar_c.lock().unwrap_or_else(|e| e.into_inner()) =
                                    Some(netscape.clone());
                                if let Err(err) = sessions_c.save_netscape_cookies(&netscape) {
                                    log::warn!("failed to save silently refreshed cookies: {err}");
                                }
                                ytm_ref.set_auth_cookies(Some(auth.clone()));
                                stream_ref.set_auth_cookies(Some(auth.clone()));
                                audio_c.send(AudioCmd::ClearCache);
                                if matches!(ytm_ref.probe_authenticated_account(), Ok(true)) {
                                    log::info!(
                                        "YouTube session refreshed silently via WebView2 DBSC"
                                    );
                                    *last_failed = None;
                                    return Some(auth);
                                }
                            }
                        }
                        Err(err) => {
                            log::info!("silent WebView2 session refresh did not recover: {err}");
                        }
                    }
                }

                // Avoid wiping persisted cookies during pure transient offline errors.
                if http_res.is_err() && !login_profile.is_dir() {
                    *last_failed = Some(Instant::now());
                    return None;
                }

                log::warn!("YouTube session expired and could not be refreshed; signing out");
                *last_failed = Some(Instant::now());
                *jar_c.lock().unwrap_or_else(|e| e.into_inner()) = None;
                let _ = sessions_c.clear_session();
                let _ = save_page_id(&data_dir_c, None);
                ytm_ref.set_page_id(None);
                stream_ref.set_page_id(None);
                ytm_ref.set_auth_cookies(None);
                stream_ref.set_auth_cookies(None);
                api_c.set_account_scope(None);
                audio_c.send(AudioCmd::ClearCache);
                api_c.bump_epoch();
                let _ = tx_c.send(Resp::LoggedIn(false));
                wake_c();
                None
            })));
        }

        let lyrics_cache = app_paths.cache_dir.join("lyrics");
        yourust_translit::set_dictionary_dir(Some(app_paths.cache_dir.join("lindera-ipadic")));
        let plain: Box<dyn LyricsProvider> = Box::new(PlainSourceBridge(ytm.clone()));
        let lyrics = Arc::new(LyricsService::with_default_providers_and_plain(
            lyrics_cache,
            true,
            Some(plain),
        ));

        Ok(Self {
            rt: Arc::new(rt),
            api,
            tx,
            audio,
            wake,
            data_dir: storage,
            ytm,
            transfer_account: Arc::new(Mutex::new(())),
            like_lock: Arc::new(tokio::sync::Mutex::new(())),
            stream_client,
            lyrics,
            lyric_order: Arc::new(Mutex::new(Vec::new())),
            lyric_pins: Arc::new(Mutex::new(HashMap::new())),
            sessions,
            cookie_jar,
            refresh_state,
            track_cache: Arc::new(Mutex::new(HashMap::new())),
            video_stream_cache: Arc::new(Mutex::new(HashMap::new())),
            home_epoch: Arc::new(AtomicU64::new(0)),
            latest_suggest_round: Arc::new(AtomicU64::new(0)),
            download_runs: Arc::new(Mutex::new(Vec::new())),
            download_cancels: Arc::new(Mutex::new(HashMap::new())),
            download_batch_seq: Arc::new(AtomicU64::new(0)),
        })
    }

    pub fn api(&self) -> Arc<ytmapi::Api> {
        self.api.clone()
    }

    pub fn set_lyric_preferences(
        &self,
        order: Vec<(Provider, bool)>,
        custom: yourust_lyrics::CustomLrcConfig,
    ) {
        if let Ok(mut guard) = self.lyric_order.lock() {
            *guard = order;
        }
        self.lyrics.set_custom_provider_config(custom);
    }

    pub fn set_lyric_pins(&self, pins: HashMap<String, Provider>) {
        if let Ok(mut guard) = self.lyric_pins.lock() {
            *guard = pins;
        }
    }

    pub(crate) fn with_transfer_account<T>(
        &self,
        epoch: u64,
        run: impl FnOnce(&YtmClient<DefaultHttpTransport>) -> anyhow::Result<T>,
    ) -> anyhow::Result<T> {
        let _account = self
            .transfer_account
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        anyhow::ensure!(
            self.api.epoch() == epoch && self.is_logged_in(),
            "YouTube Music account changed"
        );
        run(&self.ytm)
    }

    pub(crate) fn like_lock(&self) -> Arc<tokio::sync::Mutex<()>> {
        self.like_lock.clone()
    }

    pub(crate) fn search_songs_signed_out(&self, query: &str) -> Result<Vec<Track>, SourceError> {
        let tracks = self.ytm.search_songs_anonymous(query)?;
        Ok(tracks.iter().map(map_track).collect())
    }

    pub(crate) fn search_videos_signed_out(&self, query: &str) -> Result<Vec<Track>, SourceError> {
        let tracks = self.ytm.search_videos_anonymous(query)?;
        Ok(tracks
            .iter()
            .map(|t| {
                let mut mt = map_track(t);
                mt.video = true;
                mt.music_video = true;
                mt
            })
            .collect())
    }

    pub(crate) fn search_songs_signed_in(
        &self,
        epoch: u64,
        query: &str,
    ) -> anyhow::Result<Vec<Track>> {
        self.with_transfer_account(epoch, |ytm| {
            let res = ytm.search(query)?;
            Ok(res.tracks.iter().map(map_track).collect())
        })
    }

    pub fn http(&self) {}

    pub fn fetch_image(&self, url: &str) -> Result<(Vec<u8>, Option<String>), String> {
        let transport = DefaultHttpTransport::default();
        let resp = transport.get_bytes(url, &[]).map_err(|e| e.to_string())?;
        if resp.status >= 400 {
            return Err(format!("HTTP {}", resp.status));
        }
        Ok((resp.bytes, None))
    }

    pub async fn fetch_image_async(&self, url: &str) -> anyhow::Result<Vec<u8>> {
        let this = self.clone();
        let url = url.to_owned();
        let (bytes, _) = tokio::task::spawn_blocking(move || this.fetch_image(&url))
            .await
            .map_err(|e| anyhow::anyhow!(e))?
            .map_err(|e| anyhow::anyhow!(e))?;
        Ok(bytes)
    }

    pub fn spawn<F: Future<Output = ()> + Send + 'static>(&self, f: F) {
        self.rt.spawn(f);
    }

    pub fn wake(&self) {
        (self.wake)()
    }

    pub fn waker(&self) -> Arc<dyn Fn() + Send + Sync> {
        self.wake.clone()
    }

    pub fn check_offline_playlist(
        &self,
        tracks: Vec<Track>,
        picked: Option<usize>,
        allow_song: bool,
        clean: bool,
    ) -> crossbeam_channel::Receiver<crate::downloads::CheckedPlaylist> {
        let (tx, rx) = crossbeam_channel::bounded(1);
        let wake = self.wake.clone();
        self.rt.spawn(async move {
            let checked = tokio::task::spawn_blocking(move || {
                crate::downloads::check_playback_queue(tracks, picked, allow_song, clean)
            })
            .await
            .unwrap_or_default();
            let _ = tx.send(checked);
            wake();
        });
        rx
    }

    pub fn request(&self, req: Req) {
        self.send(req, None);
    }

    pub fn request_load(&self, req: Req, load: u64) {
        self.send(req, Some(load));
    }

    pub fn request_now(&self, req: Req) {
        self.send(req, None);
    }

    pub fn cancel_downloads(&self, key: &str) {
        if let Some(flag) = self
            .download_cancels
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(key)
            .cloned()
        {
            flag.store(true, Ordering::Relaxed);
        }
        let snapshot = {
            let mut runs = self.download_runs.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(r) = runs.iter_mut().find(|r| r.key == key) {
                r.cancelled = true;
            }
            runs.clone()
        };
        let _ = self.tx.send(Resp::Downloads(snapshot));
        self.wake();
    }
    pub fn warm_signed_in(&self) {
        if !self.is_logged_in() {
            return;
        }
        let ytm = self.ytm.clone();
        self.rt.spawn(async move {
            let _ = tokio::task::spawn_blocking(move || ytm.get_account_info()).await;
        });
    }

    pub fn login_profile(&self) -> PathBuf {
        self.data_dir.join("webview")
    }

    pub fn report_error(&self, msg: String) {
        let _ = self.tx.send(Resp::Error(msg));
        self.wake();
    }

    pub fn data_dir(&self) -> &std::path::Path {
        &self.data_dir
    }

    pub fn set_high_quality(&self, on: bool) {
        self.audio.send(AudioCmd::SetHighQuality(on));
    }
    pub fn set_backup_stream(&self, _on: bool) {}
    pub fn set_hide_explicit(&self, _on: bool, _restricted: bool) {}
    pub fn set_locale(&self, locale: crate::locale::Locale) {
        self.ytm.set_locale(locale.hl, locale.gl);
    }

    pub fn playlist_cache_scope(&self) -> Option<(String, String)> {
        self.is_logged_in()
            .then(|| ("yourust".to_owned(), String::new()))
    }

    pub fn is_logged_in(&self) -> bool {
        self.ytm.is_authenticated()
    }

    fn send(&self, req: Req, load: Option<u64>) {
        let what = req.name();
        let quiet = req.quiet();
        let this = self.clone();

        // Fast-path synchronous playback / prefetch / video stream dispatch before spawning generic worker.
        let tx = self.tx.clone();
        let wake = self.wake.clone();
        match &req {
            Req::Play {
                video_id,
                generation,
                at,
                song,
                song_of,
                ..
            } => {
                if song.is_none()
                    && let Some(mv_track) = song_of.clone()
                {
                    let video_id = video_id.clone();
                    let generation = *generation;
                    let at = *at;
                    self.rt.spawn(async move {
                        let _ = tokio::task::spawn_blocking(move || {
                            if this.audio.status.wanted_gen.load(Ordering::Relaxed) != generation {
                                return;
                            }
                            let cp = this.ytm.resolve_counterpart(
                                &TrackId(mv_track.id.clone()),
                                None,
                                None,
                                None,
                            );
                            if this.audio.status.wanted_gen.load(Ordering::Relaxed) != generation {
                                return;
                            }
                            let matched_song =
                                cp.ok().flatten().and_then(|c| c.audio_id).and_then(|aid| {
                                    let trimmed = aid.trim();
                                    (!trimmed.is_empty() && trimmed != video_id).then(|| Track {
                                        id: trimmed.to_owned(),
                                        title: mv_track.title.clone(),
                                        artists: mv_track.artists.clone(),
                                        album: mv_track.album.clone(),
                                        duration: mv_track.duration,
                                        thumbs: mv_track.thumbs.clone(),
                                        music_video: false,
                                        video: false,
                                        ..Default::default()
                                    })
                                });
                            let (play_id, play_title) = match &matched_song {
                                Some(s) => (s.id.clone(), s.title.clone()),
                                None => (video_id.clone(), mv_track.title.clone()),
                            };
                            let _ = tx.send(Resp::PlayingAs {
                                generation,
                                listed: video_id,
                                song: matched_song,
                            });
                            wake();
                            this.audio.send(AudioCmd::PlayTrack {
                                generation,
                                video_id: play_id,
                                title: play_title,
                                at,
                            });
                        })
                        .await;
                    });
                    return;
                }
                let play_id = song
                    .as_ref()
                    .map(|t| t.id.as_str())
                    .unwrap_or(video_id.as_str());
                let title = song
                    .as_ref()
                    .map(|t| t.title.clone())
                    .or_else(|| {
                        this.track_cache
                            .lock()
                            .unwrap()
                            .get(play_id)
                            .map(|t| t.title.clone())
                    })
                    .unwrap_or_else(|| play_id.to_owned());
                this.audio.send(AudioCmd::PlayTrack {
                    generation: *generation,
                    video_id: play_id.to_owned(),
                    title,
                    at: *at,
                });
                return;
            }
            Req::VideoStream {
                video_id,
                max_height,
            } => {
                let video_id = video_id.clone();
                let max_height = *max_height;
                let _ = std::thread::Builder::new()
                    .name("yourust-vstream".into())
                    .spawn(move || {
                        let resp = this.resolve_video_stream_req(video_id, max_height);
                        let _ = tx.send(resp);
                        wake();
                    });
                return;
            }
            Req::Prefetch { video_id, .. } => {
                this.audio.send(AudioCmd::Prefetch(vec![format!(
                    "https://music.youtube.com/watch?v={video_id}"
                )]));
                return;
            }
            Req::StageNext { .. } | Req::GaplessStarted { .. } => return,
            Req::Download { track, for_video } => {
                let track = track.clone();
                let for_video = for_video.clone();
                let _ = std::thread::Builder::new()
                    .name("yourust-dl".into())
                    .spawn(move || {
                        let http = DefaultHttpTransport::new();
                        let abort = AtomicBool::new(false);
                        match this.download_track_to_disk(
                            &http,
                            &track,
                            for_video.as_deref(),
                            None,
                            false,
                            &abort,
                        ) {
                            Ok((path, _)) => {
                                let _ = tx.send(Resp::Downloaded {
                                    title: track.title,
                                    path,
                                });
                            }
                            Err(err) => {
                                log::warn!("download failed for {}: {err}", track.id);
                                let _ = tx.send(Resp::Error(format!("{what}: {err}")));
                            }
                        }
                        wake();
                    });
                return;
            }
            Req::DownloadMany {
                target,
                title,
                tracks,
                confirmed,
                kept,
            } => {
                let target = target.clone();
                let title = title.clone();
                let tracks = tracks.clone();
                let confirmed = *confirmed;
                let kept = kept.clone();
                let _ = std::thread::Builder::new()
                    .name("yourust-dl-batch".into())
                    .spawn(move || {
                        this.run_download_batch(target, title, tracks, confirmed, kept);
                    });
                return;
            }
            Req::Home(_) => {
                self.home_epoch.fetch_add(1, Ordering::AcqRel);
            }
            Req::Suggest { round, .. } => {
                self.latest_suggest_round
                    .fetch_max(*round, Ordering::AcqRel);
            }
            _ => {}
        }

        let collection_load = match &req {
            Req::Album { id, load } | Req::Playlist { id, load, .. } => Some((id.clone(), *load)),
            _ => None,
        };
        let api = self.api.clone();
        self.rt.spawn(async move {
            let res = tokio::task::spawn_blocking(move || this.handle_sync(req)).await;
            let failed = matches!(res, Ok(Err(_)) | Err(_));
            if failed
                && let Some((cid, cload)) = collection_load
            {
                let _ = tx.send(Resp::CollectionMore {
                    id: cid,
                    load: cload,
                    tracks: Vec::new(),
                    set_ids: Vec::new(),
                    more: false,
                    failed: true,
                });
            }
            let resp = match res {
                Ok(Ok(Some(r))) => Some(r),
                Ok(Ok(None)) => None,
                Ok(Err(e)) => {
                    if matches!(e, SourceError::RateLimited) {
                        api.set_limited(true);
                    }
                    let err_resp = if matches!(e, SourceError::Http(ref s) if s.contains("12007") || s.contains("12029")) {
                        Resp::Offline
                    } else if quiet {
                        log::debug!("{what} failed: {e}");
                        wake();
                        return;
                    } else {
                        Resp::Error(format!("{what}: {e}"))
                    };
                    Some(match load {
                        Some(load) => Resp::LoadFailed {
                            load,
                            failed: Box::new(err_resp),
                        },
                        None => err_resp,
                    })
                }
                Err(e) => (!quiet).then(|| Resp::Error(format!("{what}: {e}"))),
            };
            if let Some(r) = resp {
                let _ = tx.send(r);
                wake();
            } else if failed {
                wake();
            }
        });
    }

    fn download_track_to_disk(
        &self,
        http: &DefaultHttpTransport,
        track: &Track,
        for_video: Option<&str>,
        collection: Option<(&str, &str)>,
        kept_only: bool,
        abort: &AtomicBool,
    ) -> Result<(PathBuf, bool), String> {
        use std::io::Write;
        const CHUNK_BYTES: u64 = 512 * 1024;

        if abort.load(Ordering::Relaxed) {
            return Err("cancelled".to_owned());
        }
        if let Some(existing) =
            crate::downloads::has_verified_file(&track.id, !kept_only, for_video)
        {
            return Ok((existing, false));
        }

        let mut tried_clients: Vec<&'static str> = Vec::new();
        let mut resolved: Option<(yourust_source::AudioFmp4Stream, Vec<u8>, String)> = None;
        let mut last_err = String::from("no playable fMP4 AAC stream found");

        while tried_clients.len() < 3 {
            if abort.load(Ordering::Relaxed) {
                return Err("cancelled".to_owned());
            }
            let stream = if tried_clients.is_empty() {
                self.stream_client.resolve_audio_fmp4(&track.id)
            } else {
                self.stream_client
                    .resolve_audio_fmp4_excluding(&track.id, &tried_clients)
            };
            let stream = match stream {
                Ok(s) => s,
                Err(e) => {
                    last_err = e.to_string();
                    break;
                }
            };
            if !tried_clients.contains(&stream.client_name) {
                tried_clients.push(stream.client_name);
            }
            let urls =
                std::iter::once(stream.url.clone()).chain(crate::video::second_host(&stream.url));
            let mut got_init = None;
            for url in urls {
                if abort.load(Ordering::Relaxed) {
                    return Err("cancelled".to_owned());
                }
                let range_url = crate::audio::native_append_range_query(&url, 0, stream.index.1);
                let mut init_buf =
                    Vec::with_capacity(usize::try_from(stream.index.1 + 1).unwrap_or(8_192));
                let headers = [("User-Agent", stream.user_agent.as_str())];
                match http.stream_bytes(&range_url, &headers, |chunk| {
                    if abort.load(Ordering::Relaxed) {
                        return false;
                    }
                    init_buf.extend_from_slice(chunk);
                    true
                }) {
                    Ok(status)
                        if (200..300).contains(&status)
                            && init_buf.len() as u64 > stream.init_end =>
                    {
                        got_init = Some((init_buf, url));
                        break;
                    }
                    Ok(status) => {
                        last_err = format!("HTTP {status} for init+sidx");
                        if status == 403 && stream.client_name == "VISIONOS" {
                            self.stream_client.mark_visionos_audio_throttled();
                        }
                    }
                    Err(e) => {
                        last_err = e.to_string();
                    }
                }
            }
            if let Some((init_buf, effective_url)) = got_init {
                resolved = Some((stream, init_buf, effective_url));
                break;
            }
        }

        let Some((stream, init_and_idx, effective_url)) = resolved else {
            return Err(last_err);
        };
        let init_len = usize::try_from(stream.init_end + 1).unwrap_or(0);
        let sidx_start = usize::try_from(stream.index.0).unwrap_or(init_len);
        let sidx_end = usize::try_from(stream.index.1 + 1)
            .unwrap_or(init_and_idx.len())
            .min(init_and_idx.len());
        if init_and_idx.len() < init_len || sidx_end <= sidx_start + 8 {
            return Err("truncated fMP4 init/sidx response".to_owned());
        }

        let init_slice = &init_and_idx[..init_len];
        let moov_body = crate::video::boxes(init_slice)
            .find(|(kind, _)| *kind == b"moov")
            .map(|(_, body)| body)
            .ok_or_else(|| "missing moov box in audio init segment".to_owned())?;
        if crate::audio::decoder::parse_aac_track(moov_body).is_none() {
            return Err("unsupported audio codec in moov (expected AAC)".to_owned());
        }

        let sidx_full = &init_and_idx[sidx_start..sidx_end];
        let sidx_body = crate::video::boxes(sidx_full)
            .find(|(kind, _)| *kind == b"sidx")
            .map(|(_, body)| body)
            .unwrap_or(&sidx_full[8..]);
        let fragments = crate::video::parse_index(sidx_body, stream.index.1 + 1)
            .filter(|f| !f.is_empty())
            .ok_or_else(|| "failed to parse sidx fragment index".to_owned())?;
        let last_frag = fragments[fragments.len() - 1];
        let total_end = last_frag.offset + u64::from(last_frag.size) - 1;

        let (target_path, list_folder) = crate::downloads::build_target_path(
            &crate::downloads::folder(),
            crate::downloads::per_list(),
            collection,
            track,
        );
        if let Some(parent) = target_path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("create download dir {}: {e}", parent.display()))?;
        }

        let part_path = target_path.with_extension("m4a.part");
        let write_result = (|| -> Result<(), String> {
            let mut file = std::fs::File::create(&part_path)
                .map_err(|e| format!("create {}: {e}", part_path.display()))?;
            let header_end = usize::try_from(stream.index.1 + 1)
                .unwrap_or(init_and_idx.len())
                .min(init_and_idx.len());
            file.write_all(&init_and_idx[..header_end])
                .map_err(|e| format!("write header: {e}"))?;

            let alt_url = crate::video::second_host(&effective_url);
            let headers = [("User-Agent", stream.user_agent.as_str())];
            let mut pos = stream.index.1 + 1;
            while pos <= total_end {
                if abort.load(Ordering::Relaxed) {
                    return Err("cancelled".to_owned());
                }
                let end = (pos + CHUNK_BYTES - 1).min(total_end);
                let expected_len = usize::try_from(end - pos + 1).unwrap_or(0);
                let mut chunk_ok = false;
                let mut chunk_err = String::from("range download failed");
                for url in std::iter::once(effective_url.as_str()).chain(alt_url.as_deref()) {
                    let range_url = crate::audio::native_append_range_query(url, pos, end);
                    let mut buf = Vec::with_capacity(expected_len);
                    match http.stream_bytes(&range_url, &headers, |data| {
                        if abort.load(Ordering::Relaxed) {
                            return false;
                        }
                        buf.extend_from_slice(data);
                        true
                    }) {
                        Ok(status) if (200..300).contains(&status) && buf.len() == expected_len => {
                            file.write_all(&buf)
                                .map_err(|e| format!("write chunk {pos}..={end}: {e}"))?;
                            chunk_ok = true;
                            break;
                        }
                        Ok(status) => {
                            chunk_err = format!("HTTP {status} for bytes {pos}..={end}");
                        }
                        Err(e) => {
                            chunk_err = e.to_string();
                        }
                    }
                }
                if !chunk_ok {
                    return Err(chunk_err);
                }
                pos = end + 1;
            }
            file.flush().map_err(|e| format!("flush: {e}"))?;
            Ok(())
        })();

        if let Err(err) = write_result {
            let _ = std::fs::remove_file(&part_path);
            return Err(err);
        }

        if target_path.exists() {
            let _ = std::fs::remove_file(&target_path);
        }
        std::fs::rename(&part_path, &target_path).map_err(|e| {
            let _ = std::fs::remove_file(&part_path);
            format!("rename to {}: {e}", target_path.display())
        })?;

        let lyrics_mode = crate::downloads::file_lyrics();
        if lyrics_mode != crate::downloads::FileLyrics::Off {
            let query = TrackQuery {
                track_id: Some(track.id.clone()),
                title: track.title.clone(),
                artist: track.artist_line(),
                album: track.album.as_ref().map(|a| a.name.clone()),
                duration_secs: track.duration,
            };
            if let Ok(Some(doc)) = self.lyrics.fetch(&query) {
                crate::downloads::write_sidecar_lyrics(&target_path, lyrics_mode, track, &doc);
            }
        }

        if let Some(thumb) = track.thumbs.last()
            && let Ok((bytes, _)) = self.fetch_image(&thumb.url)
        {
            crate::downloads::save_cover(&track.id, &bytes);
        }

        let saved_at_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
            .unwrap_or(0);
        crate::downloads::register_saved(
            crate::downloads::DownloadEntry {
                track: track.clone(),
                path: target_path.clone(),
                list_id: collection.map(|(id, _)| id.to_owned()),
                list_folder,
                kept_only,
                saved_at_ms,
                sidx_end: Some(stream.index.1),
            },
            for_video.map(str::to_owned),
        );
        log::info!(
            "downloaded offline m4a: id={} path={} itag={:?}",
            track.id,
            target_path.display(),
            stream.itag
        );
        Ok((target_path, true))
    }

    fn run_download_batch(
        &self,
        target: Option<Target>,
        title: String,
        tracks: Option<Vec<Track>>,
        confirmed: bool,
        kept: Option<KeptDownload>,
    ) {
        let collection_id = target.as_ref().and_then(|t| match t {
            Target::Album(id) | Target::Playlist(id) => Some(id.clone()),
            _ => None,
        });
        let resolved_tracks = match tracks {
            Some(list) => list,
            None => match &target {
                Some(Target::Album(id)) => match self.ytm.get_album(&AlbumId(id.clone())) {
                    Ok(detail) => detail.tracks.iter().map(map_track).collect(),
                    Err(e) => {
                        let _ = self.tx.send(Resp::Error(format!(
                            "{}: {e}",
                            crate::tr!("settings-download")
                        )));
                        self.wake();
                        return;
                    }
                },
                Some(Target::Playlist(id)) => {
                    let res = if id == "LM" || id == ytm::LIBRARY_SONGS {
                        self.ytm.get_liked_songs()
                    } else {
                        self.ytm.get_playlist(&PlaylistId(id.clone()))
                    };
                    match res {
                        Ok(detail) => detail.tracks.iter().map(map_track).collect(),
                        Err(e) => {
                            let _ = self.tx.send(Resp::Error(format!(
                                "{}: {e}",
                                crate::tr!("settings-download")
                            )));
                            self.wake();
                            return;
                        }
                    }
                }
                _ => Vec::new(),
            },
        };

        if kept.as_ref().is_some_and(KeptDownload::is_cancelled) {
            return;
        }

        let todo_count = resolved_tracks
            .iter()
            .filter(|t| !crate::downloads::is_listed(t))
            .count();

        if todo_count == 0 {
            if let Some(k) = kept {
                let _ = self.tx.send(Resp::KeptDownloadChecked(k));
                self.wake();
            } else if !resolved_tracks.is_empty() {
                let key = collection_id.unwrap_or_else(|| {
                    let seq = self.download_batch_seq.fetch_add(1, Ordering::Relaxed) + 1;
                    format!("batch-{seq}")
                });
                let total = resolved_tracks.len();
                let mut snapshot = self
                    .download_runs
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .clone();
                snapshot.push(DownloadRun {
                    key,
                    title,
                    total,
                    done: total,
                    saved: 0,
                    skipped: total,
                    failed: Vec::new(),
                    failed_ids: Vec::new(),
                    cancelled: false,
                    quiet: false,
                    kept_as: None,
                });
                let _ = self.tx.send(Resp::Downloads(snapshot));
                self.wake();
            }
            return;
        }

        if !confirmed && todo_count > 100 {
            let _ = self.tx.send(Resp::ConfirmDownload {
                target,
                title,
                tracks: resolved_tracks,
                count: todo_count,
                kept,
            });
            self.wake();
            return;
        }

        let kept_as = kept.as_ref().map(|k| k.id.clone());
        let quiet = kept.is_some();
        if let Some(ref k) = kept {
            let _ = self.tx.send(Resp::KeptDownloadChecked(k.clone()));
            self.wake();
        }

        let key = kept_as
            .clone()
            .or_else(|| collection_id.clone())
            .unwrap_or_else(|| {
                let seq = self.download_batch_seq.fetch_add(1, Ordering::Relaxed) + 1;
                format!("batch-{seq}")
            });
        let cancel_flag = Arc::new(AtomicBool::new(false));
        self.download_cancels
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(key.clone(), Arc::clone(&cancel_flag));

        let total = resolved_tracks.len();
        let initial_run = DownloadRun {
            key: key.clone(),
            title: title.clone(),
            total,
            done: 0,
            saved: 0,
            skipped: 0,
            failed: Vec::new(),
            failed_ids: Vec::new(),
            cancelled: false,
            quiet,
            kept_as,
        };
        let initial_snapshot = {
            let mut runs = self.download_runs.lock().unwrap_or_else(|e| e.into_inner());
            runs.retain(|r| r.key != key);
            runs.push(initial_run);
            runs.clone()
        };
        let _ = self.tx.send(Resp::Downloads(initial_snapshot));
        self.wake();

        let http = DefaultHttpTransport::new();
        let collection_ref = collection_id.as_deref().map(|id| (id, title.as_str()));
        let kept_only = kept.is_some();

        for track in &resolved_tracks {
            if cancel_flag.load(Ordering::Relaxed)
                || kept.as_ref().is_some_and(KeptDownload::is_cancelled)
            {
                let mut runs = self.download_runs.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(r) = runs.iter_mut().find(|r| r.key == key) {
                    r.cancelled = true;
                    r.done = r.total;
                }
                break;
            }
            match self.download_track_to_disk(
                &http,
                track,
                None,
                collection_ref,
                kept_only,
                &cancel_flag,
            ) {
                Ok((_, newly_saved)) => {
                    let snapshot = {
                        let mut runs = self.download_runs.lock().unwrap_or_else(|e| e.into_inner());
                        if let Some(r) = runs.iter_mut().find(|r| r.key == key) {
                            r.done += 1;
                            if newly_saved {
                                r.saved += 1;
                            } else {
                                r.skipped += 1;
                            }
                        }
                        runs.clone()
                    };
                    let _ = self.tx.send(Resp::Downloads(snapshot));
                    self.wake();
                    if newly_saved {
                        std::thread::sleep(Duration::from_millis(120));
                    }
                }
                Err(err) => {
                    if err == "cancelled" || cancel_flag.load(Ordering::Relaxed) {
                        let mut runs = self.download_runs.lock().unwrap_or_else(|e| e.into_inner());
                        if let Some(r) = runs.iter_mut().find(|r| r.key == key) {
                            r.cancelled = true;
                            r.done = r.total;
                        }
                        break;
                    }
                    log::warn!("batch download failed for {}: {err}", track.id);
                    let snapshot = {
                        let mut runs = self.download_runs.lock().unwrap_or_else(|e| e.into_inner());
                        if let Some(r) = runs.iter_mut().find(|r| r.key == key) {
                            r.done += 1;
                            r.failed.push(track.title.clone());
                            r.failed_ids.push(track.id.clone());
                        }
                        runs.clone()
                    };
                    let _ = self.tx.send(Resp::Downloads(snapshot));
                    self.wake();
                }
            }
        }

        // Send final snapshot with finished run so UI displays summary toast, then remove from active list.
        let final_snapshot = {
            let mut runs = self.download_runs.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(r) = runs.iter_mut().find(|r| r.key == key) {
                r.done = r.total;
            }
            let snap = runs.clone();
            runs.retain(|r| r.key != key);
            snap
        };
        self.download_cancels
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&key);
        let _ = self.tx.send(Resp::Downloads(final_snapshot));
        self.wake();
    }

    fn cache_tracks(&self, tracks: &[Track]) {
        let mut cache = self.track_cache.lock().unwrap();
        if cache.len() > 512 {
            cache.clear();
        }
        for t in tracks {
            cache.insert(t.id.clone(), t.clone());
        }
    }

    fn handle_sync(&self, req: Req) -> Result<Option<Resp>, SourceError> {
        match req {
            Req::Home(params) => {
                let epoch = self.home_epoch.load(Ordering::Acquire);
                let feed = self.ytm.get_home_page(params.as_deref())?;
                let section_count = feed.sections.len();
                let next_token = feed.continuation.clone();
                let (page, tracks) = map_home_feed(feed);
                self.cache_tracks(&tracks);
                if self.home_epoch.load(Ordering::Acquire) != epoch {
                    return Ok(None);
                }
                let _ = self.tx.send(Resp::Home(page));
                self.wake();
                if section_count < 4
                    && let Some(tok) = next_token
                    && self.home_epoch.load(Ordering::Acquire) == epoch
                    && let Ok(more) = self.ytm.get_home_continuation(&tok)
                    && self.home_epoch.load(Ordering::Acquire) == epoch
                {
                    let (more_page, more_tracks) = map_home_feed(more);
                    self.cache_tracks(&more_tracks);
                    let _ = self.tx.send(Resp::HomeMore(more_page));
                    self.wake();
                }
                Ok(None)
            }
            Req::HomeMore(token) => {
                let feed = self.ytm.get_home_continuation(&token)?;
                let (page, tracks) = map_home_feed(feed);
                self.cache_tracks(&tracks);
                Ok(Some(Resp::HomeMore(page)))
            }
            Req::MoreQuickPicks(seed) => {
                let raw = self.ytm.get_radio_queue(&TrackId(seed.clone()))?;
                let tracks: Vec<Track> = raw
                    .into_iter()
                    .map(|t| map_track(&t))
                    .filter(|t| t.id != seed)
                    .collect();
                self.cache_tracks(&tracks);
                Ok(Some(Resp::QuickPicksMore { seed, tracks }))
            }
            Req::Explore(_) => {
                let (feed_res, moods_res) = std::thread::scope(|s| {
                    let h_feed = s.spawn(|| self.ytm.get_explore());
                    let h_moods = s.spawn(|| self.ytm.get_mood_categories());
                    (
                        h_feed
                            .join()
                            .unwrap_or_else(|_| Err(SourceError::Parse("explore panicked".into()))),
                        h_moods
                            .join()
                            .unwrap_or_else(|_| Err(SourceError::Parse("moods panicked".into()))),
                    )
                });
                let feed = feed_res?;
                let mut new_albums = Vec::new();
                let mut charts = Vec::new();
                let mut top = Vec::new();
                for sec in feed.sections {
                    let lower = sec.title.to_ascii_lowercase();
                    if lower.contains("chart")
                        || lower.contains("bảng xếp hạng")
                        || lower.contains("trending")
                        || lower.contains("thịnh hành")
                    {
                        charts.extend(sec.playlists.iter().map(map_playlist_card));
                        charts.extend(sec.albums.iter().map(map_album_card));
                    } else {
                        new_albums.extend(sec.albums.iter().map(map_album_card));
                        new_albums.extend(sec.playlists.iter().map(map_playlist_card));
                    }
                    top.extend(sec.tracks.iter().map(map_track));
                }
                self.cache_tracks(&top);
                let moods = moods_res
                    .unwrap_or_default()
                    .into_iter()
                    .map(|g| ytm::MoodGroup {
                        title: g.title,
                        moods: g
                            .moods
                            .into_iter()
                            .map(|m| ytm::Mood {
                                title: m.title,
                                params: m.params,
                                color: m.color,
                            })
                            .collect(),
                    })
                    .collect();
                Ok(Some(Resp::Explore(Explore {
                    new_albums,
                    charts,
                    top,
                    moods,
                })))
            }
            Req::Mood(params) => {
                let page = self.ytm.get_mood_playlists(&params)?;
                let (shelves, tracks) = map_sections_to_shelves(page.sections);
                self.cache_tracks(&tracks);
                Ok(Some(Resp::Mood(ytm::MoodPage {
                    params,
                    title: page.title,
                    shelves,
                })))
            }
            Req::Search(query) => {
                let r = self.ytm.search(&query)?;
                Ok(Some(Resp::Search(self.map_search(
                    query,
                    ytm::Scope::Everywhere,
                    r,
                ))))
            }
            Req::SearchSignedOut(query) => {
                let r = self.ytm.search_anonymous(&query)?;
                Ok(Some(Resp::Search(self.map_search(
                    query,
                    ytm::Scope::Everywhere,
                    r,
                ))))
            }
            Req::SearchIn { query, scope } => {
                let src_scope = match scope {
                    ytm::Scope::Everywhere => SearchScope::Everywhere,
                    ytm::Scope::Library => SearchScope::Library,
                    ytm::Scope::Uploads => SearchScope::Uploads,
                };
                let r = self.ytm.search_scoped(&query, src_scope)?;
                Ok(Some(Resp::SearchIn(self.map_search(query, scope, r))))
            }
            Req::SearchMore {
                query,
                scope,
                section,
                token,
            } => {
                let page = self.ytm.get_search_continuation(&query, &token)?;
                let mut tracks: Vec<Track> = page.tracks.iter().map(map_track).collect();
                if matches!(section, SearchSection::Videos) {
                    for t in &mut tracks {
                        t.video = true;
                        t.music_video = true;
                    }
                }
                self.cache_tracks(&tracks);
                Ok(Some(Resp::SearchMore {
                    query,
                    scope,
                    section,
                    token,
                    tracks,
                    continuation: page.continuation,
                }))
            }
            Req::Suggest { query, round } => {
                if !suggest_round_is_current(&self.latest_suggest_round, round) {
                    return Ok(None);
                }
                let res = self.ytm.get_search_suggestions(&query)?;
                if !suggest_round_is_current(&self.latest_suggest_round, round) {
                    return Ok(None);
                }
                let terms = res
                    .terms
                    .into_iter()
                    .map(|t| ytm::Suggestion {
                        text: t.text,
                        forget: t.forget_token,
                    })
                    .collect();
                let mut hits = Vec::new();
                let mut tracks_to_cache = Vec::new();
                for t in &res.tracks {
                    let mt = map_track(t);
                    tracks_to_cache.push(mt.clone());
                    hits.push(Card {
                        title: mt.title.clone(),
                        subtitle: mt.artist_line(),
                        thumbs: mt.thumbs.clone(),
                        target: Target::Song(mt),
                        round: false,
                        links: Vec::new(),
                        album: t.album.as_ref().map(|a| a.title.clone()),
                    });
                }
                hits.extend(res.albums.iter().map(map_album_card));
                hits.extend(res.artists.iter().map(map_artist_card));
                hits.extend(res.playlists.iter().map(map_playlist_card));
                self.cache_tracks(&tracks_to_cache);
                Ok(Some(Resp::Suggest {
                    query,
                    round,
                    terms,
                    hits,
                }))
            }
            Req::ForgetSearch(token) => {
                self.ytm.forget_search_suggestion(&token)?;
                Ok(Some(Resp::SearchForgotten))
            }
            Req::Album { id, load } => {
                let a = self.ytm.get_album(&AlbumId(id.clone()))?;
                let mut c = self.map_album_detail(a);
                c.id = id;
                self.cache_tracks(&c.tracks);
                Ok(Some(Resp::Collection {
                    load,
                    c,
                    more: false,
                }))
            }
            Req::Artist(id) => {
                let a = self.ytm.get_artist(&ArtistId(id))?;
                let page = self.map_artist_detail(a);
                self.cache_tracks(&page.top);
                let extra_tracks: Vec<Track> = page
                    .videos
                    .iter()
                    .chain(page.library.iter())
                    .filter_map(|c| match &c.target {
                        Target::Song(t) => Some(t.clone()),
                        _ => None,
                    })
                    .collect();
                if !extra_tracks.is_empty() {
                    self.cache_tracks(&extra_tracks);
                }
                Ok(Some(Resp::Artist(page)))
            }
            Req::Playlist { id, load, stream } => {
                let is_liked = id == "LM" || id == ytm::LIBRARY_SONGS;
                let pid = PlaylistId(if is_liked {
                    "LM".to_owned()
                } else {
                    id.clone()
                });
                if !stream {
                    let detail = if is_liked {
                        self.ytm.get_liked_songs()?
                    } else {
                        self.ytm.get_playlist(&pid)?
                    };
                    let mut c = map_playlist_detail(detail);
                    c.id = id;
                    self.cache_tracks(&c.tracks);
                    return Ok(Some(Resp::Collection {
                        load,
                        c,
                        more: false,
                    }));
                }

                let first = self.ytm.get_playlist_first_page(&pid)?;
                stream_playlist_pages(
                    id,
                    load,
                    first,
                    yourust_source::ytm::DEFAULT_MAX_PLAYLIST_TRACKS,
                    |token| self.ytm.get_playlist_continuation(&pid, token),
                    |tracks| self.cache_tracks(tracks),
                    |detail| self.ytm.cache_complete_playlist(&pid, detail),
                    |resp| {
                        let _ = self.tx.send(resp);
                        self.wake();
                    },
                    || self.api.set_limited(true),
                );
                Ok(None)
            }
            Req::Library => {
                let playlists = self
                    .ytm
                    .get_library_playlists()
                    .map(|v| v.iter().map(map_playlist_card).collect::<Vec<_>>());
                let albums = self
                    .ytm
                    .get_library_albums()
                    .map(|v| v.iter().map(map_album_card).collect::<Vec<_>>());
                let artists = self
                    .ytm
                    .get_library_artists()
                    .map(|v| v.iter().map(map_artist_card).collect::<Vec<_>>());
                Ok(Some(Resp::Library(Library {
                    playlists: playlists.as_ref().cloned().unwrap_or_default(),
                    albums: albums.as_ref().cloned().unwrap_or_default(),
                    podcasts: Vec::new(),
                    artists: artists.as_ref().cloned().unwrap_or_default(),
                    playlists_failed: playlists.is_err(),
                    albums_failed: albums.is_err(),
                    artists_failed: artists.is_err(),
                })))
            }
            Req::History => {
                let tracks: Vec<Track> = self.ytm.get_history()?.iter().map(map_track).collect();
                self.cache_tracks(&tracks);
                Ok(Some(Resp::History(tracks)))
            }
            Req::Uploads => {
                let tracks: Vec<Track> = self
                    .ytm
                    .get_uploaded_songs()?
                    .iter()
                    .map(map_track)
                    .collect();
                self.cache_tracks(&tracks);
                Ok(Some(Resp::Uploads(tracks)))
            }
            Req::Account => {
                if !self.is_logged_in() {
                    return Ok(Some(Resp::Account {
                        name: None,
                        photo: None,
                    }));
                }
                match self.ytm.get_account_info()? {
                    Some(info) => Ok(Some(Resp::Account {
                        name: info
                            .name
                            .or(info.handle)
                            .or_else(|| Some("YouRust User".to_owned())),
                        photo: info.photo_url,
                    })),
                    None => Ok(Some(Resp::Account {
                        name: Some("YouRust User".to_owned()),
                        photo: None,
                    })),
                }
            }
            Req::Channels => {
                if !self.is_logged_in() {
                    return Ok(Some(Resp::Channels(Channels {
                        list: Vec::new(),
                        current: None,
                        epoch: self.api.epoch(),
                    })));
                }
                match self.ytm.list_account_channels() {
                    Ok(raw) => {
                        let list = raw
                            .into_iter()
                            .map(|c| ytm::Channel {
                                name: c.name,
                                handle: c.handle,
                                has_channel: c.has_channel,
                                page_id: c.page_id,
                            })
                            .collect();
                        Ok(Some(Resp::Channels(Channels {
                            list,
                            current: self.ytm.page_id(),
                            epoch: self.api.epoch(),
                        })))
                    }
                    Err(e) => {
                        if matches!(e, SourceError::RateLimited) {
                            self.api.set_limited(true);
                        }
                        log::debug!("account channels fetch failed: {e}");
                        Ok(None)
                    }
                }
            }
            Req::SwitchChannel { page_id, epoch } => {
                let _account = self
                    .transfer_account
                    .lock()
                    .unwrap_or_else(|err| err.into_inner());
                if !self.is_logged_in() || epoch != self.api.epoch() {
                    return Ok(Some(Resp::SwitchedChannel {
                        page_id,
                        epoch: self.api.epoch(),
                        error: Some("Session changed, please try again".to_string()),
                    }));
                }
                let clean = page_id
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty());
                if let Err(e) = save_page_id(&self.data_dir, clean.as_deref()) {
                    log::warn!("failed to persist channel selection: {e}");
                    return Ok(Some(Resp::SwitchedChannel {
                        page_id: clean,
                        epoch: self.api.epoch(),
                        error: Some(e.to_string()),
                    }));
                }
                self.ytm.set_page_id(clean.clone());
                self.stream_client.set_page_id(clean.clone());
                self.api.set_account_scope(self.ytm.account_scope());
                self.audio.send(AudioCmd::ClearCache);
                self.track_cache.lock().unwrap().clear();
                let new_epoch = self.api.bump_epoch();
                log::info!(
                    "switched YouTube channel (brand_account={})",
                    clean.is_some()
                );
                Ok(Some(Resp::SwitchedChannel {
                    page_id: clean,
                    epoch: new_epoch,
                    error: None,
                }))
            }
            Req::Radio {
                seed,
                song_of,
                smart,
                ask,
                ..
            } => {
                let seed_id = song_of.as_ref().map(|t| t.id.as_str()).unwrap_or(&seed);
                let tracks: Vec<Track> = self
                    .ytm
                    .get_radio_queue(&TrackId(seed_id.to_owned()))?
                    .iter()
                    .map(map_track)
                    .collect();
                self.cache_tracks(&tracks);
                Ok(Some(Resp::Radio {
                    seed,
                    tracks,
                    smart,
                    ask,
                }))
            }
            Req::MusicVideo(track) => {
                let dur = track.duration;
                let artist = track.artists.first().map(|a| a.name.as_str());
                let res = self.ytm.resolve_counterpart(
                    &TrackId(track.id.clone()),
                    Some(&track.title),
                    artist,
                    dur,
                )?;
                let video = res
                    .and_then(|cp| cp.video_id)
                    .filter(|vid| !vid.trim().is_empty() && vid != &track.id)
                    .map(|vid| ytm::MusicVideo {
                        video: Track {
                            id: vid,
                            title: track.title.clone(),
                            artists: track.artists.clone(),
                            album: track.album.clone(),
                            duration: track.duration,
                            thumbs: track.thumbs.clone(),
                            music_video: true,
                            video: true,
                            ..Default::default()
                        },
                        offset_ms: 0,
                    });
                if let Some(ref mv) = video {
                    self.audio.send(AudioCmd::Prefetch(vec![format!(
                        "https://music.youtube.com/watch?v={}",
                        mv.video.id
                    )]));
                }
                Ok(Some(Resp::MusicVideo {
                    song: track.id,
                    video,
                }))
            }
            Req::SongVersion(mv_track) => {
                let cp = self.ytm.resolve_counterpart(
                    &TrackId(mv_track.id.clone()),
                    None,
                    None,
                    None,
                )?;
                let song = cp
                    .and_then(|c| c.audio_id)
                    .map(|aid| aid.trim().to_owned())
                    .filter(|aid| !aid.is_empty() && aid != &mv_track.id)
                    .map(|audio_id| Track {
                        id: audio_id,
                        title: mv_track.title.clone(),
                        artists: mv_track.artists.clone(),
                        album: mv_track.album.clone(),
                        duration: mv_track.duration,
                        thumbs: mv_track.thumbs.clone(),
                        music_video: false,
                        video: false,
                        ..Default::default()
                    });
                if let Some(ref song_track) = song {
                    self.audio.send(AudioCmd::Prefetch(vec![format!(
                        "https://music.youtube.com/watch?v={}",
                        song_track.id
                    )]));
                }
                Ok(Some(Resp::SongVersion {
                    video: mv_track.id,
                    song,
                }))
            }
            Req::Like { video_id, like } => {
                let status = if like {
                    LikeStatus::Liked
                } else {
                    LikeStatus::Indifferent
                };
                self.ytm
                    .set_like_status(&TrackId(video_id.clone()), status)?;
                Ok(Some(Resp::Liked {
                    video_id,
                    like,
                    other: None,
                }))
            }
            Req::Lyrics(track) => {
                let query = TrackQuery {
                    track_id: Some(track.id.clone()),
                    title: track.title.clone(),
                    artist: track.artist_line(),
                    album: track.album.as_ref().map(|a| a.name.clone()),
                    duration_secs: track.duration,
                };
                let order = self
                    .lyric_order
                    .lock()
                    .map(|g| g.clone())
                    .unwrap_or_default();
                let pinned_backend = self
                    .lyric_pins
                    .lock()
                    .ok()
                    .and_then(|m| m.get(&track.id).copied())
                    .and_then(crate::ui::lyric_prefs::Prefs::backend_for_provider);
                let mut sources: Vec<Lyrics> = Vec::new();
                if order.is_empty() {
                    if let Ok(Some(doc)) = self.lyrics.fetch(&query) {
                        sources.push(map_lyrics_doc(doc));
                    }
                } else {
                    let steps = crate::ui::lyric_prefs::Prefs::backend_steps_for(&order);
                    if let Ok(docs) = self
                        .lyrics
                        .fetch_set_ordered(&query, &steps, pinned_backend)
                    {
                        for doc in docs {
                            let mapped = map_lyrics_doc(doc);
                            if !sources.iter().any(|s| s.provider == mapped.provider) {
                                sources.push(mapped);
                            }
                        }
                    }
                }
                if sources.is_empty()
                    && let Some(doc) = crate::downloads::read_sidecar_lyrics(&track.id)
                {
                    sources.push(map_lyrics_doc(doc));
                }
                Ok(Some(Resp::Lyrics {
                    video_id: track.id,
                    lyrics: LyricsSet { sources },
                }))
            }
            Req::LyricsFromSource {
                track,
                backend,
                pick,
            } => {
                let query = TrackQuery {
                    track_id: Some(track.id.clone()),
                    title: track.title.clone(),
                    artist: track.artist_line(),
                    album: track.album.as_ref().map(|a| a.name.clone()),
                    duration_secs: track.duration,
                };
                let lyrics = match self.lyrics.fetch_from_provider_cached(&query, &backend) {
                    Ok(Some(doc)) => Some(map_lyrics_doc(doc)),
                    Ok(None) => None,
                    Err(err) => {
                        log::warn!("on-demand lyrics source `{backend}` failed: {err}");
                        None
                    }
                };
                Ok(Some(Resp::LyricsSource {
                    video_id: track.id,
                    backend,
                    lyrics,
                    pick,
                }))
            }
            Req::Art { key, url } => {
                let art = match url {
                    Some(u) => match self.fetch_image(&u) {
                        Ok((bytes, _)) => crate::art::process(&bytes).ok(),
                        Err(_) => None,
                    },
                    None => None,
                };
                Ok(Some(Resp::Art { key, art }))
            }
            Req::SetCookie(cookie) => {
                let _account = self
                    .transfer_account
                    .lock()
                    .unwrap_or_else(|err| err.into_inner());
                let netscape = if cookie.contains('\t') {
                    cookie
                } else {
                    let parsed = parse_manual_cookies(&cookie)
                        .map_err(|e| SourceError::InvalidInput(e.to_string()))?;
                    format_netscape_cookie_file(&parsed)
                };
                let auth = AuthCookies::from_netscape_text(&netscape).ok_or_else(|| {
                    SourceError::InvalidInput("Missing YouTube auth cookies".into())
                })?;
                self.sessions
                    .save_netscape_cookies(&netscape)
                    .map_err(|e| SourceError::Parse(e.to_string()))?;
                self.ytm.set_page_id(None);
                self.stream_client.set_page_id(None);
                let _ = save_page_id(&self.data_dir, None);
                *self.cookie_jar.lock().unwrap_or_else(|e| e.into_inner()) = Some(netscape.clone());
                *self.refresh_state.lock().unwrap_or_else(|e| e.into_inner()) = None;
                self.ytm.set_auth_cookies(Some(auth.clone()));
                self.stream_client.set_auth_cookies(Some(auth));
                self.api.set_account_scope(self.ytm.account_scope());
                self.audio.send(AudioCmd::ClearCache);
                self.api.bump_epoch();
                Ok(Some(Resp::LoggedIn(true)))
            }
            Req::Logout => {
                let _account = self
                    .transfer_account
                    .lock()
                    .unwrap_or_else(|err| err.into_inner());
                let _ = self.sessions.clear_session();
                crate::login::forget(&self.login_profile());
                *self.cookie_jar.lock().unwrap_or_else(|e| e.into_inner()) = None;
                *self.refresh_state.lock().unwrap_or_else(|e| e.into_inner()) = None;
                self.ytm.set_page_id(None);
                self.stream_client.set_page_id(None);
                let _ = save_page_id(&self.data_dir, None);
                self.ytm.set_auth_cookies(None);
                self.stream_client.set_auth_cookies(None);
                self.api.set_account_scope(None);
                self.audio.send(AudioCmd::ClearCache);
                self.api.bump_epoch();
                Ok(Some(Resp::LoggedIn(false)))
            }
            Req::Reachable => Ok(Some(Resp::Reachable(true))),
            // Unimplemented backend features return quiet/clean empty responses so UI never spins forever
            Req::ArtistReleases {
                id,
                asked,
                shelf,
                source,
            } => match self.ytm.get_artist_releases(
                &source.browse_id,
                &source.params,
                source.continuation.as_deref(),
            ) {
                Ok(rel) => {
                    let cards: Vec<Card> = rel.albums.iter().map(map_album_card).collect();
                    Ok(Some(Resp::ArtistReleases {
                        id,
                        asked,
                        shelf,
                        page: Some((cards, rel.continuation)),
                    }))
                }
                Err(e) => {
                    if matches!(e, SourceError::RateLimited) {
                        self.api.set_limited(true);
                    }
                    log::debug!("artist releases failed: {e}");
                    Ok(Some(Resp::ArtistReleases {
                        id,
                        asked,
                        shelf,
                        page: None,
                    }))
                }
            },
            Req::SongRating { video_id, round } => {
                let rating = self
                    .ytm
                    .get_track_rating(&TrackId(video_id.clone()))
                    .ok()
                    .flatten()
                    .map(|r| match r {
                        TrackRating::Like => ytm::SongRating::Like,
                        TrackRating::Dislike => ytm::SongRating::Dislike,
                        TrackRating::Indifferent => ytm::SongRating::Indifferent,
                    });
                Ok(Some(Resp::SongRating {
                    video_id,
                    round,
                    rating,
                }))
            }
            Req::Dislike {
                video_id,
                skip_generation,
            } => {
                let ok = self
                    .ytm
                    .set_track_rating(&TrackId(video_id.clone()), TrackRating::Dislike)
                    .is_ok();
                Ok(Some(Resp::Disliked {
                    video_id,
                    skip_generation,
                    ok,
                }))
            }
            Req::RemoveRating {
                video_id,
                was_disliked,
            } => {
                let ok = self
                    .ytm
                    .set_track_rating(&TrackId(video_id.clone()), TrackRating::Indifferent)
                    .is_ok();
                Ok(Some(Resp::RatingRemoved {
                    video_id,
                    was_disliked,
                    ok,
                }))
            }
            Req::LikeMany {
                video_ids, like, ..
            } => {
                let status = if like {
                    LikeStatus::Liked
                } else {
                    LikeStatus::Indifferent
                };
                let mut succeeded = Vec::new();
                let mut failed = Vec::new();
                for vid in &video_ids {
                    if self
                        .ytm
                        .set_like_status(&TrackId(vid.clone()), status)
                        .is_ok()
                    {
                        succeeded.push(vid.clone());
                    } else {
                        failed.push(vid.clone());
                    }
                }
                Ok(Some(Resp::LikedMany {
                    video_ids: succeeded,
                    failed,
                    like,
                    others: Vec::new(),
                }))
            }
            Req::SaveToLibrary { target, save } => {
                let change = if save {
                    PlaylistChange::SavedToLibrary
                } else {
                    PlaylistChange::RemovedFromLibrary
                };
                match target {
                    Target::Playlist(id) => {
                        self.ytm.save_playlist_to_library(&id, save)?;
                        Ok(Some(Resp::PlaylistChanged { id, change }))
                    }
                    Target::Album(id) => {
                        let olak = if let Some(cached_id) = ytm::album_playlist_id(&id) {
                            cached_id
                        } else {
                            let alb = self.ytm.get_album(&AlbumId(id.clone()))?;
                            alb.audio_playlist_id.ok_or_else(|| {
                                SourceError::Parse(
                                    "album has no audio playlist id for saving".to_string(),
                                )
                            })?
                        };
                        ytm::remember_album_playlist(&id, &olak);
                        self.ytm.save_playlist_to_library(&olak, save)?;
                        Ok(Some(Resp::PlaylistChanged { id, change }))
                    }
                    Target::Song(track) => {
                        let status = if save {
                            LikeStatus::Liked
                        } else {
                            LikeStatus::Indifferent
                        };
                        self.ytm
                            .set_like_status(&TrackId(track.id.clone()), status)?;
                        Ok(Some(Resp::PlaylistChanged {
                            id: track.id,
                            change,
                        }))
                    }
                    Target::Artist(id) => {
                        let ok = self.ytm.set_subscription(&id, save).is_ok();
                        Ok(Some(Resp::Subscribed {
                            channel_id: id,
                            on: save,
                            ok,
                        }))
                    }
                }
            }
            Req::Subscribe { channel_id, on } => {
                let ok = self.ytm.set_subscription(&channel_id, on).is_ok();
                Ok(Some(Resp::Subscribed { channel_id, on, ok }))
            }
            Req::CreatePlaylist { title, video_ids } => {
                let songs = video_ids.len();
                let pid = self.ytm.create_playlist(&title, &video_ids)?;
                Ok(Some(Resp::PlaylistCreated { id: pid.0, songs }))
            }
            Req::EditPlaylist {
                id,
                title,
                description,
                privacy,
                ..
            } => {
                self.ytm.edit_playlist(
                    &PlaylistId(id.clone()),
                    &title,
                    &description,
                    privacy.as_deref(),
                )?;
                Ok(Some(Resp::PlaylistChanged {
                    id,
                    change: PlaylistChange::Updated,
                }))
            }
            Req::DeletePlaylist(id) => match self.ytm.delete_playlist(&PlaylistId(id.clone())) {
                Ok(()) => Ok(Some(Resp::PlaylistChanged {
                    id,
                    change: PlaylistChange::Deleted,
                })),
                Err(e) => Ok(Some(Resp::DeleteFailed {
                    error: e.to_string(),
                })),
            },
            Req::AddToPlaylist {
                playlist_id,
                tracks,
                duplicates,
            } => {
                let video_ids: Vec<String> = tracks.iter().map(|t| t.id.clone()).collect();
                let check_dupes =
                    matches!(duplicates, ytm::Duplicates::Skip | ytm::Duplicates::Ask);
                match self.ytm.add_playlist_items(
                    &PlaylistId(playlist_id.clone()),
                    &video_ids,
                    check_dupes,
                ) {
                    Ok(()) => Ok(Some(Resp::AddedToPlaylist {
                        id: playlist_id,
                        video_ids,
                        error: None,
                    })),
                    Err(e) => Ok(Some(Resp::AddedToPlaylist {
                        id: playlist_id,
                        video_ids,
                        error: Some(e.to_string()),
                    })),
                }
            }
            Req::RemoveFromPlaylist { playlist_id, items } => {
                let video_ids: Vec<String> = items.iter().map(|(v, _)| v.clone()).collect();
                match self
                    .ytm
                    .remove_playlist_items(&PlaylistId(playlist_id.clone()), &items)
                {
                    Ok(()) => Ok(Some(Resp::PlaylistChanged {
                        id: playlist_id,
                        change: PlaylistChange::Removed,
                    })),
                    Err(e) => Ok(Some(Resp::RemoveFailed {
                        id: playlist_id,
                        video_ids,
                        error: e.to_string(),
                    })),
                }
            }
            Req::MoveInPlaylist {
                playlist_id,
                move_id,
                set_id,
                before,
            } => {
                let ok = self
                    .ytm
                    .move_playlist_item(
                        &PlaylistId(playlist_id.clone()),
                        &set_id,
                        before.as_deref(),
                    )
                    .is_ok();
                Ok(Some(Resp::PlaylistMoved {
                    id: playlist_id,
                    move_id,
                    ok,
                }))
            }
            Req::Related {
                video_id,
                generation,
                epoch,
            } => match self.ytm.get_related(&TrackId(video_id)) {
                Ok(sections) => {
                    let (shelves, tracks) = map_sections_to_shelves(sections);
                    self.cache_tracks(&tracks);
                    Ok(Some(Resp::Related {
                        generation,
                        epoch,
                        shelves: Some(shelves),
                    }))
                }
                Err(e) => {
                    if matches!(e, SourceError::RateLimited) {
                        self.api.set_limited(true);
                    }
                    log::debug!("related failed: {e}");
                    Ok(Some(Resp::Related {
                        generation,
                        epoch,
                        shelves: None,
                    }))
                }
            },
            Req::Segments { video_id } => {
                let segments = crate::sponsorblock::fetch(&video_id);
                Ok(Some(Resp::Segments { video_id, segments }))
            }
            Req::ArtistPicture { id, name } => {
                let pic = self
                    .ytm
                    .get_artist(&ArtistId(id.clone()))
                    .ok()
                    .and_then(|detail| {
                        yourust_source::select_thumbnail(&detail.thumbnails, 512)
                            .or_else(|| detail.thumbnails.last())
                            .map(|th| th.url.clone())
                    })
                    .map(|url| crate::discord::Badge { name, url });
                Ok(Some(Resp::ArtistPicture { id, pic }))
            }
            Req::Comments { video_id } => {
                let page = match self.ytm.get_comments(&TrackId(video_id.clone())) {
                    Ok(p) => Some(p),
                    Err(e) => {
                        if matches!(e, SourceError::RateLimited) {
                            self.api.set_limited(true);
                        }
                        log::debug!("comments fetch failed: {e}");
                        None
                    }
                };
                Ok(Some(Resp::CommentsPage {
                    token: format!("video:{video_id}"),
                    page,
                }))
            }
            Req::CommentsPage { token } => {
                let page = match self.ytm.get_comments_page(&token) {
                    Ok(p) => Some(p),
                    Err(e) => {
                        if matches!(e, SourceError::RateLimited) {
                            self.api.set_limited(true);
                        }
                        log::debug!("comments page failed: {e}");
                        None
                    }
                };
                Ok(Some(Resp::CommentsPage { token, page }))
            }
            Req::CommentAction {
                endpoint,
                body,
                tag,
            } => {
                let page = match self.ytm.perform_comment_action(&endpoint, &body) {
                    Ok(p) => Some(p),
                    Err(e) => {
                        if matches!(e, SourceError::RateLimited) {
                            self.api.set_limited(true);
                        }
                        log::debug!("comment action failed: {e}");
                        None
                    }
                };
                Ok(Some(Resp::CommentsPage { token: tag, page }))
            }
            Req::Canvas(track) => Ok(Some(Resp::Canvas {
                video_id: track.id,
                clip: None,
            })),
            Req::VideoStream {
                video_id,
                max_height,
            } => Ok(Some(self.resolve_video_stream_req(video_id, max_height))),
            Req::LyricsExtras {
                video_id,
                source,
                lines,
                lang,
                target,
            } => {
                let extras = crate::translate::fetch_extras(
                    &self.data_dir.join("lyrics-translate-cache"),
                    &video_id,
                    &source,
                    &lines,
                    lang.as_deref(),
                    &target,
                );
                Ok(Some(Resp::LyricsExtras {
                    video_id,
                    source,
                    target,
                    extras,
                }))
            }
            Req::Credits(t) => {
                let credits = match self.ytm.get_track_credits(&TrackId(t.id.clone())) {
                    Ok(list) => Some(
                        list.into_iter()
                            .map(|c| ytm::Credit {
                                role: c.role,
                                names: c.names,
                            })
                            .collect(),
                    ),
                    Err(e) => {
                        if matches!(e, SourceError::RateLimited) {
                            self.api.set_limited(true);
                        }
                        log::debug!("track credits failed: {e}");
                        None
                    }
                };
                Ok(Some(Resp::Credits {
                    video_id: t.id,
                    credits,
                }))
            }
            Req::PlaylistsWith(video_id) => {
                let ids = self
                    .ytm
                    .get_playlists_containing_track(&TrackId(video_id.clone()))
                    .ok();
                Ok(Some(Resp::PlaylistsWith { video_id, ids }))
            }
            Req::Delete { track } => {
                let path = crate::downloads::delete_track(&track.id);
                Ok(Some(Resp::Deleted {
                    id: track.id,
                    title: track.title,
                    path,
                }))
            }
            Req::KeptListed { kept, lists } => {
                let ids = crate::downloads::relist_kept(kept, lists);
                Ok((!ids.is_empty()).then_some(Resp::KeptDeleted(ids)))
            }
            _ => Ok(None),
        }
    }

    fn map_search(
        &self,
        query: String,
        scope: ytm::Scope,
        r: SourceSearchResults,
    ) -> SearchResults {
        let tracks: Vec<Track> = r.tracks.iter().map(map_track).collect();
        let videos: Vec<Track> = r
            .videos
            .iter()
            .map(|t| {
                let mut mt = map_track(t);
                mt.video = true;
                mt.music_video = true;
                mt
            })
            .collect();
        self.cache_tracks(&tracks);
        self.cache_tracks(&videos);
        SearchResults {
            query,
            scope,
            tracks,
            tracks_more: r.tracks_continuation,
            tracks_more_loading: false,
            videos,
            videos_more: r.videos_continuation,
            videos_more_loading: false,
            albums: r.albums.iter().map(map_album_card).collect(),
            artists: r.artists.iter().map(map_artist_card).collect(),
            playlists: r.playlists.iter().map(map_playlist_card).collect(),
            community: Vec::new(),
            podcasts: Vec::new(),
            episodes: Vec::new(),
        }
    }

    fn map_album_detail(&self, a: AlbumDetail) -> Collection {
        if let Some(ref pid) = a.audio_playlist_id {
            ytm::remember_album_playlist(&a.id.0, pid);
        }
        let artists = a
            .artists
            .iter()
            .map(|name| model::Link {
                name: name.clone(),
                id: None,
            })
            .collect();
        let subtitle = match a.year {
            Some(ref y) if !a.artists.is_empty() => format!("{} • {}", a.artists.join(", "), y),
            Some(ref y) => y.clone(),
            None => a.artists.join(", "),
        };
        let tracks: Vec<Track> = a.tracks.iter().map(map_track).collect();
        let n = tracks.len();
        Collection {
            id: a.id.0,
            is_album: true,
            save_id: a.audio_playlist_id,
            mix: None,
            title: a.title,
            subtitle,
            artists,
            description: None,
            thumbs: a.thumbnails.iter().map(map_thumb).collect(),
            tracks,
            set_ids: vec![None; n],
            count: Some(n as u64),
            owned: false,
            sorts: Vec::new(),
        }
    }

    fn map_artist_detail(&self, a: ArtistDetail) -> ArtistPage {
        map_artist_detail_pure(a)
    }

    fn resolve_video_stream_req(&self, video_id: String, max_height: u32) -> Resp {
        let cap_h = if max_height == 0 {
            720
        } else {
            max_height.clamp(144, 1080)
        };
        {
            let now = Instant::now();
            let visionos_throttled = self.stream_client.is_visionos_video_throttled();
            let mut cache = self.video_stream_cache.lock().unwrap();
            cache.retain(|_, (s, exp)| {
                *exp > now && !(visionos_throttled && s.client_name == "VISIONOS")
            });
            if let Some((cached, _)) = cache.get(&(video_id.clone(), cap_h)) {
                return Resp::VideoStream {
                    video_id,
                    max_height,
                    stream: Some(cached.clone()),
                };
            }
        }

        let now_unix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);

        let fmp4 = match self.stream_client.resolve_video_fmp4(&video_id, cap_h) {
            Ok(fmp4) => fmp4,
            Err(e) => {
                log::warn!("video fmp4 stream unavailable for {video_id}: {e}");
                return Resp::VideoStream {
                    video_id,
                    max_height,
                    stream: None,
                };
            }
        };

        let ttl = parse_stream_ttl(&fmp4.url, now_unix);
        let expires_at = Instant::now() + ttl;
        let itag = fmp4.itag.or_else(|| extract_stream_itag(&fmp4.url));
        let stream = innertube::VideoStream {
            video_id: video_id.clone(),
            max_height: cap_h,
            client_name: fmp4.client_name,
            url: fmp4.url,
            width: fmp4.width,
            height: fmp4.height,
            init_end: fmp4.init_end,
            index: fmp4.index,
            user_agent: Some(fmp4.user_agent),
        };

        log::info!(
            "video stream resolved for {video_id}: mode=fmp4-h264 ({}x{}) source=innertube:{} max_height={cap_h} itag={}",
            stream.width,
            stream.height,
            fmp4.client_name,
            itag.map_or_else(|| "n/a".to_string(), |i| i.to_string())
        );

        let now = Instant::now();
        if expires_at > now {
            let mut cache = self.video_stream_cache.lock().unwrap();
            cache.retain(|_, (_, e)| *e > now);
            if cache.len() >= 16 {
                if let Some(oldest_k) = cache
                    .iter()
                    .min_by_key(|(_, (_, e))| *e)
                    .map(|(k, _)| k.clone())
                {
                    cache.remove(&oldest_k);
                }
            }
            cache.insert((video_id.clone(), cap_h), (stream.clone(), expires_at));
        }

        Resp::VideoStream {
            video_id,
            max_height,
            stream: Some(stream),
        }
    }
}

fn parse_stream_ttl(url: &str, now_unix: u64) -> Duration {
    let default = Duration::from_secs(3600);
    let expire = url_param_u64(url, "expire").or_else(|| path_segment_u64(url, "expire"));
    match expire {
        Some(exp) => {
            let remaining = exp.saturating_sub(now_unix).saturating_sub(300);
            Duration::from_secs(remaining.clamp(60, 7200))
        }
        None => default,
    }
}

fn extract_stream_itag(url: &str) -> Option<u32> {
    url_param_u64(url, "itag")
        .or_else(|| path_segment_u64(url, "itag"))
        .and_then(|v| u32::try_from(v).ok())
}

fn url_param_u64(url: &str, key: &str) -> Option<u64> {
    let query = url.split_once('?')?.1.split('#').next()?;
    for kv in query.split('&') {
        if let Some((k, v)) = kv.split_once('=')
            && k == key
        {
            return v.parse::<u64>().ok();
        }
    }
    None
}

fn path_segment_u64(url: &str, key: &str) -> Option<u64> {
    let path = url.split('?').next().unwrap_or(url);
    let mut parts = path.split('/');
    while let Some(part) = parts.next() {
        if part == key {
            return parts.next()?.parse::<u64>().ok();
        }
    }
    None
}

pub fn compact(n: u64) -> String {
    if n < 1_000 {
        return n.to_string();
    }
    let units = [(1e3, "K"), (1e6, "M"), (1e9, "B")];
    let mut at = match n {
        1_000..1_000_000 => 0,
        1_000_000..1_000_000_000 => 1,
        _ => 2,
    };
    let rounded = |at: usize| {
        let v = n as f64 / units[at].0;
        if v >= 99.95 {
            format!("{v:.0}")
        } else {
            format!("{v:.1}")
        }
    };
    let mut s = rounded(at);
    if at + 1 < units.len() && s.parse::<f64>().is_ok_and(|v| v >= 1000.0) {
        at += 1;
        s = rounded(at);
    }
    format!("{}{}", s.strip_suffix(".0").unwrap_or(&s), units[at].1)
}

pub fn art_url(t: &Track) -> Option<String> {
    model::pick(&t.thumbs, 120).map(|u| model::sized(u, 544))
}

fn map_thumb(t: &Thumbnail) -> Thumb {
    Thumb {
        url: t.url.clone(),
        width: t.width.unwrap_or(544),
        height: t.height.unwrap_or(544),
    }
}

pub(crate) fn map_track(t: &TrackSummary) -> Track {
    let artists = if t.artist_refs.is_empty() {
        t.artists
            .iter()
            .map(|name| model::Link {
                name: name.clone(),
                id: None,
            })
            .collect()
    } else {
        t.artist_refs
            .iter()
            .map(|ar| model::Link {
                name: ar.name.clone(),
                id: ar.id.as_ref().map(|i| i.0.clone()),
            })
            .collect()
    };
    let album = t.album.as_ref().map(|a| model::Link {
        name: a.title.clone(),
        id: a.id.as_ref().map(|i| i.0.clone()),
    });
    Track {
        id: t.id.0.clone(),
        title: t.title.clone(),
        artists,
        album,
        duration: t.duration_secs,
        thumbs: t.thumbnails.iter().map(map_thumb).collect(),
        ..Default::default()
    }
}

fn map_album_card(a: &AlbumSummary) -> Card {
    let subtitle = match a.year {
        Some(ref y) if !a.artists.is_empty() => format!("{} • {}", a.artists.join(", "), y),
        Some(ref y) => y.clone(),
        None => a.artists.join(", "),
    };
    Card {
        title: a.title.clone(),
        subtitle,
        thumbs: a.thumbnails.iter().map(map_thumb).collect(),
        target: Target::Album(a.id.0.clone()),
        round: false,
        links: Vec::new(),
        album: None,
    }
}

fn map_playlist_card(p: &PlaylistSummary) -> Card {
    Card {
        title: p.title.clone(),
        subtitle: p.subtitle.clone().unwrap_or_default(),
        thumbs: p.thumbnails.iter().map(map_thumb).collect(),
        target: Target::Playlist(p.id.0.clone()),
        round: false,
        links: Vec::new(),
        album: None,
    }
}

fn map_artist_detail_pure(a: ArtistDetail) -> ArtistPage {
    let subscribers = a.subscribers.as_deref().and_then(parse_approx_count);
    let top: Vec<Track> = a.top_tracks.iter().map(map_track).collect();
    let mut releases = Vec::new();
    let album_cards: Vec<Card> = a.albums.iter().map(map_album_card).collect();
    let extras = *a.extras;
    let monthly_audience = extras
        .monthly_audience
        .as_deref()
        .and_then(parse_approx_count);
    if !album_cards.is_empty() {
        let load = match extras.albums_browse {
            Some(b) => ArtistReleaseLoad::Ready(ArtistReleaseSource {
                browse_id: b.browse_id,
                params: b.params,
                continuation: None,
                single: false,
            }),
            None => ArtistReleaseLoad::Exhausted,
        };
        releases.push(ArtistReleaseShelf {
            title: crate::tr!("nav-albums").to_owned(),
            cards: album_cards,
            load,
        });
    }
    let single_cards: Vec<Card> = extras.singles.iter().map(map_album_card).collect();
    if !single_cards.is_empty() {
        let load = match extras.singles_browse {
            Some(b) => ArtistReleaseLoad::Ready(ArtistReleaseSource {
                browse_id: b.browse_id,
                params: b.params,
                continuation: None,
                single: true,
            }),
            None => ArtistReleaseLoad::Exhausted,
        };
        releases.push(ArtistReleaseShelf {
            title: "Singles & EPs".to_owned(),
            cards: single_cards,
            load,
        });
    }
    let videos: Vec<Card> = extras
        .videos
        .iter()
        .map(|t| {
            let mut mt = map_track(t);
            mt.video = true;
            mt.music_video = true;
            Card {
                title: mt.title.clone(),
                subtitle: mt.artist_line(),
                thumbs: mt.thumbs.clone(),
                target: Target::Song(mt),
                round: false,
                links: Vec::new(),
                album: t.album.as_ref().map(|al| al.title.clone()),
            }
        })
        .collect();
    let library: Vec<Card> = extras
        .library
        .iter()
        .map(|t| {
            let mt = map_track(t);
            Card {
                title: mt.title.clone(),
                subtitle: mt.artist_line(),
                thumbs: mt.thumbs.clone(),
                target: Target::Song(mt),
                round: false,
                links: Vec::new(),
                album: t.album.as_ref().map(|al| al.title.clone()),
            }
        })
        .collect();
    let playlists: Vec<Card> = extras.playlists.iter().map(map_playlist_card).collect();
    let similar: Vec<Card> = extras.similar_artists.iter().map(map_artist_card).collect();
    ArtistPage {
        id: a.id.0.clone(),
        name: a.name,
        banner: a.thumbnails.iter().map(map_thumb).collect(),
        subscribers,
        monthly_audience,
        subscribed: extras.subscribed,
        channel_id: extras.channel_id.or(Some(a.id.0)),
        mix: extras.mix,
        asked: std::time::Instant::now(),
        description: a.description,
        top,
        top_playlist: extras.top_playlist,
        releases,
        videos,
        library,
        playlists,
        similar,
    }
}

fn map_artist_card(a: &ArtistSummary) -> Card {
    Card {
        title: a.name.clone(),
        subtitle: a.subscribers.clone().unwrap_or_default(),
        thumbs: a.thumbnails.iter().map(map_thumb).collect(),
        target: Target::Artist(a.id.0.clone()),
        round: true,
        links: Vec::new(),
        album: None,
    }
}

#[allow(clippy::too_many_arguments)]
fn stream_playlist_pages<FFetch, FCacheTracks, FCacheComplete, FEmit, FLimited>(
    id: String,
    load: u64,
    mut full_detail: PlaylistDetail,
    max_tracks: usize,
    mut fetch_page: FFetch,
    mut cache_tracks: FCacheTracks,
    mut cache_complete: FCacheComplete,
    mut emit: FEmit,
    mut on_rate_limited: FLimited,
) where
    FFetch: FnMut(&str) -> Result<yourust_source::PlaylistPage, SourceError>,
    FCacheTracks: FnMut(&[Track]),
    FCacheComplete: FnMut(&PlaylistDetail),
    FEmit: FnMut(Resp),
    FLimited: FnMut(),
{
    let mut next_token = full_detail.continuation.take();
    let mut c = map_playlist_detail(full_detail.clone());
    c.id = id.clone();
    cache_tracks(&c.tracks);

    if next_token.is_none() || full_detail.tracks.len() >= max_tracks {
        emit(Resp::Collection {
            load,
            c,
            more: false,
        });
        return;
    }

    emit(Resp::Collection {
        load,
        c,
        more: true,
    });

    let mut seen_tokens = HashSet::new();
    while let Some(token) = next_token.take() {
        if full_detail.tracks.len() >= max_tracks || !seen_tokens.insert(token.clone()) {
            full_detail.continuation = None;
            cache_complete(&full_detail);
            emit(Resp::CollectionMore {
                id,
                load,
                tracks: Vec::new(),
                set_ids: Vec::new(),
                more: false,
                failed: false,
            });
            return;
        }
        match fetch_page(&token) {
            Ok(page) => {
                if page.tracks.is_empty() {
                    full_detail.continuation = None;
                    cache_complete(&full_detail);
                    emit(Resp::CollectionMore {
                        id,
                        load,
                        tracks: Vec::new(),
                        set_ids: Vec::new(),
                        more: false,
                        failed: false,
                    });
                    return;
                }
                let remaining = max_tracks.saturating_sub(full_detail.tracks.len());
                let take_n = page.tracks.len().min(remaining);
                let src_tracks: Vec<_> = page.tracks.into_iter().take(take_n).collect();
                let mut src_sets = page.set_video_ids;
                src_sets.resize(take_n, None);

                let tracks: Vec<Track> = src_tracks.iter().map(map_track).collect();
                cache_tracks(&tracks);
                full_detail.tracks.extend(src_tracks);
                full_detail.set_video_ids.extend(src_sets.iter().cloned());

                next_token = page.continuation.filter(|tok| {
                    full_detail.tracks.len() < max_tracks && !seen_tokens.contains(tok)
                });
                let has_more = next_token.is_some();
                if !has_more {
                    full_detail.continuation = None;
                    cache_complete(&full_detail);
                }
                emit(Resp::CollectionMore {
                    id: id.clone(),
                    load,
                    tracks,
                    set_ids: src_sets,
                    more: has_more,
                    failed: false,
                });
            }
            Err(err) => {
                log::warn!("playlist continuation failed for {id}: {err}");
                if matches!(err, SourceError::RateLimited) {
                    on_rate_limited();
                }
                emit(Resp::CollectionMore {
                    id,
                    load,
                    tracks: Vec::new(),
                    set_ids: Vec::new(),
                    more: false,
                    failed: true,
                });
                return;
            }
        }
    }
}

fn map_playlist_detail(p: PlaylistDetail) -> Collection {
    let tracks: Vec<Track> = p.tracks.iter().map(map_track).collect();
    let n = tracks.len();
    let mut set_ids = p.set_video_ids;
    if set_ids.len() != n {
        set_ids.resize(n, None);
    }
    Collection {
        id: p.id.0,
        is_album: false,
        save_id: None,
        mix: None,
        title: p.title,
        subtitle: p.subtitle.unwrap_or_default(),
        artists: Vec::new(),
        description: None,
        thumbs: p.thumbnails.iter().map(map_thumb).collect(),
        tracks,
        set_ids,
        count: Some(n as u64),
        owned: p.owned,
        sorts: Vec::new(),
    }
}

fn map_sections_to_shelves(sections: Vec<HomeSection>) -> (Vec<Shelf>, Vec<Track>) {
    let mut shelves = Vec::new();
    let mut cached = Vec::new();
    for sec in sections {
        let own =
            sec.strap_thumb.is_some() && sec.strapline.as_deref().is_some_and(|s| !s.is_empty());
        if !sec.tracks.is_empty()
            && sec.albums.is_empty()
            && sec.playlists.is_empty()
            && sec.artists.is_empty()
        {
            let tracks: Vec<Track> = sec.tracks.iter().map(map_track).collect();
            cached.extend(tracks.iter().cloned());
            shelves.push(Shelf {
                title: sec.title,
                strapline: sec.strapline,
                strap_thumb: sec.strap_thumb,
                own,
                speed_dial: false,
                kind: ShelfKind::Songs { tracks, rows: 4 },
            });
        } else {
            let mut cards: Vec<Card> = Vec::new();
            for t in &sec.tracks {
                let mt = map_track(t);
                cached.push(mt.clone());
                cards.push(Card {
                    title: mt.title.clone(),
                    subtitle: mt.artist_line(),
                    thumbs: mt.thumbs.clone(),
                    target: Target::Song(mt),
                    round: false,
                    links: Vec::new(),
                    album: t.album.as_ref().map(|a| a.title.clone()),
                });
            }
            cards.extend(sec.albums.iter().map(map_album_card));
            cards.extend(sec.playlists.iter().map(map_playlist_card));
            cards.extend(sec.artists.iter().map(map_artist_card));
            if !cards.is_empty() {
                shelves.push(Shelf {
                    title: sec.title,
                    strapline: sec.strapline,
                    strap_thumb: sec.strap_thumb,
                    own,
                    speed_dial: false,
                    kind: ShelfKind::Cards(cards),
                });
            }
        }
    }
    (shelves, cached)
}

fn map_home_feed(feed: HomeFeed) -> (ytm::HomePage, Vec<Track>) {
    let chips = feed
        .chips
        .into_iter()
        .map(|c| model::Chip {
            title: c.title,
            params: c.params,
            selected: c.selected,
        })
        .collect();
    let (shelves, cached) = map_sections_to_shelves(feed.sections);
    (
        ytm::HomePage {
            chips,
            shelves,
            continuation: feed.continuation,
        },
        cached,
    )
}

const INSTRUMENTAL_GAP_MS: i32 = 5_000;

fn map_lyrics_doc(doc: LyricsDocument) -> Lyrics {
    let provider = match (doc.provider.to_ascii_lowercase().as_str(), doc.format) {
        (p, LyricFormat::WordSynced) if p.contains("better") => Provider::BLyricsRich,
        (p, _) if p.contains("better") => Provider::BLyricsSynced,
        (p, LyricFormat::WordSynced) if p.contains("unison") => Provider::UnisonRich,
        (p, LyricFormat::LineSynced) if p.contains("unison") => Provider::UnisonSynced,
        (p, _) if p.contains("unison") => Provider::UnisonPlain,
        (p, LyricFormat::WordSynced) if p.contains("bini") => Provider::BinimumRich,
        (p, _) if p.contains("bini") => Provider::BinimumSynced,
        (p, LyricFormat::LineSynced) if p.contains("lrclib") => Provider::LrclibSynced,
        (p, _) if p.contains("lrclib") => Provider::LrclibPlain,
        (p, _) if p.contains("qq") => Provider::PortatoRich,
        (p, _) if p.contains("kugou") => Provider::LegatoSynced,
        (p, LyricFormat::WordSynced) if p.contains("netease") => Provider::NeteaseWord,
        (p, LyricFormat::LineSynced) if p.contains("netease") => Provider::NeteaseSynced,
        (p, _) if p.contains("netease") => Provider::NeteasePlain,
        (p, _) if p == "custom" || p.starts_with("custom:") => Provider::Custom,
        _ => Provider::YoutubePlain,
    };
    let sync = match doc.format {
        LyricFormat::Plain => LyricSync::None,
        LyricFormat::LineSynced => LyricSync::Line,
        LyricFormat::WordSynced => LyricSync::Word,
    };
    let mut lines: Vec<Line> = doc
        .lines
        .into_iter()
        .map(|l| {
            let start = i32::try_from(l.start_ms).unwrap_or(i32::MAX);
            let raw_end = l.end_ms.filter(|&e| e > l.start_ms).or_else(|| {
                l.words
                    .iter()
                    .map(|w| w.end_ms)
                    .max()
                    .filter(|&e| e > l.start_ms)
            });
            let dur = raw_end
                .map(|e| i32::try_from(e.saturating_sub(l.start_ms)).unwrap_or(i32::MAX))
                .unwrap_or(0);
            let parts = l
                .words
                .iter()
                .map(|w| Part {
                    start: i32::try_from(w.start_ms).unwrap_or(i32::MAX),
                    dur: i32::try_from(w.end_ms.saturating_sub(w.start_ms)).unwrap_or(i32::MAX),
                    text: w.text.clone(),
                    bg: false,
                })
                .collect();
            let translations = l
                .translation
                .map(|t| vec![("vi".to_owned(), t)])
                .unwrap_or_default();
            Line {
                start,
                dur,
                text: l.text,
                parts,
                agent: None,
                instrumental: false,
                translations,
                romanization: l.roman,
                timed_roman: Vec::new(),
            }
        })
        .collect();
    if sync != LyricSync::None {
        lines = insert_instrumental_breaks(lines);
    }
    Lyrics {
        lines,
        sync,
        provider,
        language: doc.language,
        songwriters: Vec::new(),
        unison: None,
    }
}

fn insert_instrumental_breaks(lines: Vec<Line>) -> Vec<Line> {
    enum PrevEnd {
        BeforeFirst,
        Known(i32),
        Unknown,
    }

    let mut out = Vec::with_capacity(lines.len() + 2);
    let mut prev_end = PrevEnd::BeforeFirst;

    for line in lines {
        if line.text.trim().is_empty() && line.parts.is_empty() {
            if matches!(prev_end, PrevEnd::Unknown) {
                prev_end = PrevEnd::Known(line.start);
            }
            continue;
        }

        match prev_end {
            PrevEnd::BeforeFirst if line.start > INSTRUMENTAL_GAP_MS => {
                out.push(Line {
                    start: 0,
                    dur: line.start,
                    instrumental: true,
                    ..Line::default()
                });
            }
            PrevEnd::Known(end) if line.start.saturating_sub(end) > INSTRUMENTAL_GAP_MS => {
                out.push(Line {
                    start: end,
                    dur: line.start - end,
                    instrumental: true,
                    ..Line::default()
                });
            }
            _ => {}
        }

        let part_end = line
            .parts
            .iter()
            .map(|p| p.start.saturating_add(p.dur.max(0)))
            .max()
            .filter(|&end| end > line.start);
        prev_end = if line.dur > 0 {
            PrevEnd::Known(line.end())
        } else if let Some(end) = part_end {
            PrevEnd::Known(end)
        } else {
            PrevEnd::Unknown
        };

        out.push(line);
    }

    out
}

fn is_bidi_control(c: char) -> bool {
    matches!(
        c,
        '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
    )
}

fn parse_approx_count(s: &str) -> Option<u64> {
    let cleaned: String = s.chars().filter(|&c| !is_bidi_control(c)).collect();
    let start = cleaned.find(|c: char| c.is_ascii_digit())?;
    let tail = &cleaned[start..];

    let mut last_digit_end = 0;
    let mut byte_idx = 0;
    while byte_idx < tail.len() {
        let ch = tail[byte_idx..].chars().next()?;
        let next_idx = byte_idx + ch.len_utf8();
        if ch.is_ascii_digit() {
            last_digit_end = next_idx;
            byte_idx = next_idx;
        } else if matches!(ch, '.' | ',' | '\'') {
            byte_idx = next_idx;
        } else if ch.is_whitespace() {
            let after_ws = tail[next_idx..].trim_start();
            if after_ws.starts_with(|c: char| c.is_ascii_digit()) {
                byte_idx = next_idx;
            } else {
                break;
            }
        } else {
            break;
        }
    }
    if last_digit_end == 0 {
        return None;
    }

    let num_raw = &tail[..last_digit_end];
    let rest = tail[last_digit_end..].trim().to_lowercase();

    let mult_opt = if rest.starts_with('億') || rest.starts_with('亿') || rest.starts_with('억')
    {
        Some(1e8)
    } else if rest.starts_with('万') || rest.starts_with('萬') || rest.starts_with('만') {
        Some(1e4)
    } else if rest.starts_with('千') || rest.starts_with('천') {
        Some(1e3)
    } else if rest.starts_with("ล้าน") {
        Some(1e6)
    } else if rest.starts_with("แสน") {
        Some(1e5)
    } else if rest.starts_with("หมื่น") {
        Some(1e4)
    } else if rest.starts_with("พัน") {
        Some(1e3)
    } else if rest.starts_with("mil millones") || rest.starts_with("mil m") {
        Some(1e9)
    } else {
        let word: String = rest.chars().take_while(|c| c.is_alphanumeric()).collect();
        match word.as_str() {
            "b" | "bn" | "t" | "tỷ" | "tỉ" | "md" | "mrd" | "bi" | "млрд" => Some(1e9),
            "m" | "mn" | "mio" | "mill" | "tr" | "triệu" | "mi" | "jt" | "juta" | "млн" => {
                Some(1e6)
            }
            "k" | "n" | "nghìn" | "ngàn" | "mil" | "rb" | "ribu" | "тыс" | "тис" | "bin" => {
                Some(1e3)
            }
            _ => None,
        }
    };

    let has_unit = mult_opt.is_some();
    let mult = mult_opt.unwrap_or(1.0);

    let compact: String = num_raw
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '\'')
        .collect();
    let dots = compact.chars().filter(|&c| c == '.').count();
    let commas = compact.chars().filter(|&c| c == ',').count();

    let normalized = if dots > 0 && commas > 0 {
        let last_dot = compact.rfind('.');
        let last_comma = compact.rfind(',');
        let dec = if last_dot > last_comma { '.' } else { ',' };
        let thou = if dec == '.' { ',' } else { '.' };
        compact
            .chars()
            .filter(|&c| c != thou)
            .map(|c| if c == dec { '.' } else { c })
            .collect::<String>()
    } else if dots > 1 || commas > 1 {
        compact.chars().filter(|c| c.is_ascii_digit()).collect()
    } else if dots == 1 || commas == 1 {
        let sep = if dots == 1 { '.' } else { ',' };
        let (int_part, frac_part) = compact.split_once(sep)?;
        let is_thousands =
            !has_unit && frac_part.len() == 3 && !int_part.is_empty() && !int_part.starts_with('0');
        if is_thousands {
            format!("{int_part}{frac_part}")
        } else {
            format!("{int_part}.{frac_part}")
        }
    } else {
        compact
    };

    let val = normalized.parse::<f64>().ok()?;
    if !val.is_finite() || val < 0.0 {
        return None;
    }
    let result = (val * mult).round();
    if !result.is_finite() || result < 0.0 || result > u64::MAX as f64 {
        return None;
    }
    Some(result as u64)
}

#[cfg(test)]
mod tests {
    use super::{load_saved_page_id, map_lyrics_doc, save_page_id};
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};
    use yourust_lyrics::{LyricFormat, LyricLine, LyricsDocument};

    fn make_doc(format: LyricFormat, lines: Vec<LyricLine>) -> LyricsDocument {
        LyricsDocument {
            provider: "betterlyrics".to_owned(),
            format,
            lines,
            offset_ms: 0,
            matched_title: None,
            matched_artist: None,
            duration_secs: None,
            language: None,
            attribution: None,
        }
    }

    fn sung_line(start_ms: u64, end_ms: Option<u64>, text: &str) -> LyricLine {
        LyricLine {
            start_ms,
            end_ms,
            text: text.to_owned(),
            words: Vec::new(),
            roman: None,
            translation: None,
        }
    }

    #[test]
    fn map_lyrics_doc_inserts_intro_instrumental_when_first_line_after_5s() {
        let doc = make_doc(
            LyricFormat::LineSynced,
            vec![sung_line(12_000, Some(16_000), "First sung line")],
        );
        let mapped = map_lyrics_doc(doc);
        assert_eq!(mapped.lines.len(), 2);
        assert!(mapped.lines[0].instrumental);
        assert_eq!(mapped.lines[0].start, 0);
        assert_eq!(mapped.lines[0].dur, 12_000);
        assert!(!mapped.lines[1].instrumental);
        assert_eq!(mapped.lines[1].text, "First sung line");
    }

    #[test]
    fn map_lyrics_doc_skips_intro_instrumental_when_first_line_within_5s() {
        let doc = make_doc(
            LyricFormat::LineSynced,
            vec![sung_line(3_500, Some(7_000), "Early line")],
        );
        let mapped = map_lyrics_doc(doc);
        assert_eq!(mapped.lines.len(), 1);
        assert!(!mapped.lines[0].instrumental);
    }

    #[test]
    fn map_lyrics_doc_inserts_interlude_only_for_gaps_over_5s() {
        let doc = make_doc(
            LyricFormat::WordSynced,
            vec![
                sung_line(0, Some(10_000), "Line 1"),
                sung_line(14_000, Some(20_000), "Line 2"),
                sung_line(32_000, Some(38_000), "Line 3"),
            ],
        );
        let mapped = map_lyrics_doc(doc);
        assert_eq!(mapped.lines.len(), 4);
        assert_eq!(mapped.lines[0].text, "Line 1");
        assert_eq!(mapped.lines[1].text, "Line 2");
        assert!(mapped.lines[2].instrumental);
        assert_eq!(mapped.lines[2].start, 20_000);
        assert_eq!(mapped.lines[2].dur, 12_000);
        assert_eq!(mapped.lines[3].text, "Line 3");
    }

    #[test]
    fn map_lyrics_doc_uses_empty_timestamp_line_to_close_unbounded_line() {
        let with_marker = map_lyrics_doc(make_doc(
            LyricFormat::LineSynced,
            vec![
                sung_line(10_000, None, "Line 1"),
                sung_line(15_000, None, "   "),
                sung_line(25_000, None, "Line 2"),
            ],
        ));
        assert_eq!(with_marker.lines.len(), 4);
        assert!(with_marker.lines[0].instrumental);
        assert_eq!(with_marker.lines[0].start, 0);
        assert_eq!(with_marker.lines[0].dur, 10_000);
        assert_eq!(with_marker.lines[1].text, "Line 1");
        assert!(with_marker.lines[2].instrumental);
        assert_eq!(with_marker.lines[2].start, 15_000);
        assert_eq!(with_marker.lines[2].dur, 10_000);
        assert_eq!(with_marker.lines[3].text, "Line 2");

        let without_marker = map_lyrics_doc(make_doc(
            LyricFormat::LineSynced,
            vec![
                sung_line(10_000, None, "Line 1"),
                sung_line(25_000, None, "Line 2"),
            ],
        ));
        assert_eq!(without_marker.lines.len(), 3);
        assert!(without_marker.lines[0].instrumental);
        assert!(!without_marker.lines[1].instrumental);
        assert!(!without_marker.lines[2].instrumental);
    }

    #[test]
    fn map_lyrics_doc_plain_lyrics_never_insert_instrumental() {
        let doc = make_doc(
            LyricFormat::Plain,
            vec![
                sung_line(12_000, Some(15_000), "Verse 1"),
                sung_line(30_000, Some(35_000), "Verse 2"),
            ],
        );
        let mapped = map_lyrics_doc(doc);
        assert_eq!(mapped.lines.len(), 2);
        assert!(mapped.lines.iter().all(|l| !l.instrumental));
    }

    #[test]
    fn channel_page_id_persists_and_clears_cleanly() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("target")
            .join(format!("test-channel-page-id-{unique}"));
        std::fs::create_dir_all(&dir).expect("create temp dir");

        assert_eq!(load_saved_page_id(&dir), None);
        save_page_id(&dir, Some("  109876543210987654321 \n")).expect("save page id");
        assert_eq!(
            load_saved_page_id(&dir).as_deref(),
            Some("109876543210987654321")
        );

        save_page_id(&dir, None).expect("clear page id");
        assert_eq!(load_saved_page_id(&dir), None);
        save_page_id(&dir, Some("   ")).expect("empty clears page id");
        assert_eq!(load_saved_page_id(&dir), None);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn suggest_round_check_skips_superseded_rounds() {
        let latest = std::sync::atomic::AtomicU64::new(0);
        assert!(super::suggest_round_is_current(&latest, 1));
        latest.fetch_max(4, std::sync::atomic::Ordering::AcqRel);
        assert!(!super::suggest_round_is_current(&latest, 2));
        assert!(super::suggest_round_is_current(&latest, 4));
        assert!(super::suggest_round_is_current(&latest, 5));
    }

    #[test]
    fn parse_stream_ttl_and_itag_support_query_and_path() {
        use std::time::Duration;
        let q = "https://rr1.googlevideo.com/videoplayback?expire=2000&itag=136&clen=123";
        assert_eq!(super::parse_stream_ttl(q, 500), Duration::from_secs(1200));
        assert_eq!(super::extract_stream_itag(q), Some(136));

        let p = "https://rr1.googlevideo.com/videoplayback/expire/1500/itag/140/source/youtube";
        assert_eq!(super::parse_stream_ttl(p, 500), Duration::from_secs(700));
        assert_eq!(super::extract_stream_itag(p), Some(140));

        assert_eq!(
            super::parse_stream_ttl("https://example.com/no-expire", 500),
            Duration::from_secs(3600)
        );
        assert_eq!(
            super::extract_stream_itag("https://example.com/no-itag"),
            None
        );
    }

    #[test]
    fn parse_approx_count_handles_multilingual_units_and_separators() {
        use super::parse_approx_count;
        assert_eq!(parse_approx_count("1,2 Tr người đăng ký"), Some(1_200_000));
        assert_eq!(parse_approx_count("450 N người đăng ký"), Some(450_000));
        assert_eq!(parse_approx_count("1,5 T"), Some(1_500_000_000));
        assert_eq!(parse_approx_count("12.345 người đăng ký"), Some(12_345));
        assert_eq!(parse_approx_count("12\u{00A0}345 abonnés"), Some(12_345));
        assert_eq!(parse_approx_count("1,2 Mio. Abonnenten"), Some(1_200_000));
        assert_eq!(parse_approx_count("1.2B subscribers"), Some(1_200_000_000));
        assert_eq!(parse_approx_count("1,2M abonnés"), Some(1_200_000));
        assert_eq!(parse_approx_count("500K views"), Some(500_000));
        assert_eq!(parse_approx_count("1,234.56K"), Some(1_234_560));
        assert_eq!(parse_approx_count("120万 位订阅者"), Some(1_200_000));
        assert_eq!(parse_approx_count("구독자 1.2만명"), Some(12_000));
        assert_eq!(parse_approx_count("1.5億"), Some(150_000_000));
        assert_eq!(parse_approx_count("1,2 mil millones"), Some(1_200_000_000));
        assert_eq!(
            parse_approx_count("\u{200E}3,4 Tr\u{200F}"),
            Some(3_400_000)
        );
        assert_eq!(parse_approx_count("0.5K"), Some(500));
        assert_eq!(parse_approx_count("no digits here"), None);
    }

    #[test]
    fn map_artist_detail_populates_audience_mix_top_playlist_videos_and_library() {
        use yourust_source::{ArtistDetail, ArtistDetailExtras, ArtistId, TrackId, TrackSummary};
        let detail = ArtistDetail {
            id: ArtistId("UC_ART".to_owned()),
            name: "Artist A".to_owned(),
            description: Some("Bio".to_owned()),
            subscribers: Some("1,2 Tr người đăng ký".to_owned()),
            thumbnails: Vec::new(),
            top_tracks: vec![TrackSummary {
                id: TrackId("TOP1".to_owned()),
                title: "Top Song".to_owned(),
                artists: vec!["Artist A".to_owned()],
                artist_refs: Vec::new(),
                album: None,
                duration_secs: Some(200),
                thumbnails: Vec::new(),
            }],
            albums: Vec::new(),
            extras: Box::new(ArtistDetailExtras {
                subscribed: true,
                channel_id: Some("UC_ART".to_owned()),
                monthly_audience: Some("5,4 Tr người nghe hằng tháng".to_owned()),
                mix: Some("RDEM_ART".to_owned()),
                top_playlist: Some("OLAK5uy_ART".to_owned()),
                videos: vec![TrackSummary {
                    id: TrackId("VID1".to_owned()),
                    title: "MV One".to_owned(),
                    artists: vec!["Artist A".to_owned()],
                    artist_refs: Vec::new(),
                    album: None,
                    duration_secs: Some(210),
                    thumbnails: Vec::new(),
                }],
                library: vec![TrackSummary {
                    id: TrackId("LIB1".to_owned()),
                    title: "Saved One".to_owned(),
                    artists: vec!["Artist A".to_owned()],
                    artist_refs: Vec::new(),
                    album: None,
                    duration_secs: Some(190),
                    thumbnails: Vec::new(),
                }],
                library_list: Some("FEmusic_library_privately_owned_artist_detail".to_owned()),
                ..Default::default()
            }),
        };

        let page = super::map_artist_detail_pure(detail);
        assert_eq!(page.subscribers, Some(1_200_000));
        assert_eq!(page.monthly_audience, Some(5_400_000));
        assert_eq!(page.mix.as_deref(), Some("RDEM_ART"));
        assert_eq!(page.top_playlist.as_deref(), Some("OLAK5uy_ART"));
        assert_eq!(page.videos.len(), 1);
        match &page.videos[0].target {
            crate::model::Target::Song(t) => {
                assert_eq!(t.id, "VID1");
                assert!(t.video);
                assert!(t.music_video);
            }
            other => panic!("expected song target, got {other:?}"),
        }
        assert_eq!(page.library.len(), 1);
        match &page.library[0].target {
            crate::model::Target::Song(t) => assert_eq!(t.id, "LIB1"),
            other => panic!("expected song target, got {other:?}"),
        }
    }

    fn dummy_summary(idx: usize) -> yourust_source::TrackSummary {
        use yourust_source::{TrackId, TrackSummary};
        TrackSummary {
            id: TrackId(format!("T_{idx:04}")),
            title: format!("Track {idx}"),
            artists: vec!["Artist".to_owned()],
            artist_refs: Vec::new(),
            album: None,
            duration_secs: Some(180),
            thumbnails: Vec::new(),
        }
    }

    #[test]
    fn stream_playlist_pages_emits_all_250_tracks_and_caches_when_complete() {
        use yourust_source::{PlaylistDetail, PlaylistId, PlaylistPage};
        let first = PlaylistDetail {
            id: PlaylistId("PL_250".to_owned()),
            title: "250 Songs".to_owned(),
            subtitle: None,
            thumbnails: Vec::new(),
            tracks: (0..100).map(dummy_summary).collect(),
            set_video_ids: (0..100).map(|i| Some(format!("S_{i:04}"))).collect(),
            owned: false,
            continuation: Some("TOK_2".to_owned()),
        };

        let mut events = Vec::new();
        let mut cached_tracks = 0usize;
        let mut cached_complete = None;
        let mut limited = false;

        super::stream_playlist_pages(
            "PL_250".to_owned(),
            42,
            first,
            yourust_source::ytm::DEFAULT_MAX_PLAYLIST_TRACKS,
            |tok| match tok {
                "TOK_2" => Ok(PlaylistPage {
                    tracks: (100..200).map(dummy_summary).collect(),
                    set_video_ids: (100..200).map(|i| Some(format!("S_{i:04}"))).collect(),
                    continuation: Some("TOK_3".to_owned()),
                }),
                "TOK_3" => Ok(PlaylistPage {
                    tracks: (200..250).map(dummy_summary).collect(),
                    set_video_ids: (200..250).map(|i| Some(format!("S_{i:04}"))).collect(),
                    continuation: None,
                }),
                other => panic!("unexpected token: {other}"),
            },
            |ts| cached_tracks += ts.len(),
            |d| cached_complete = Some(d.tracks.len()),
            |resp| events.push(resp),
            || limited = true,
        );

        assert!(!limited);
        assert_eq!(cached_tracks, 250);
        assert_eq!(cached_complete, Some(250));
        assert_eq!(events.len(), 3);
        match &events[0] {
            super::Resp::Collection { load, c, more } => {
                assert_eq!(*load, 42);
                assert_eq!(c.tracks.len(), 100);
                assert!(*more);
            }
            _ => panic!("expected Collection"),
        }
        match &events[1] {
            super::Resp::CollectionMore {
                tracks,
                more,
                failed,
                ..
            } => {
                assert_eq!(tracks.len(), 100);
                assert!(*more);
                assert!(!*failed);
            }
            _ => panic!("expected CollectionMore #1"),
        }
        match &events[2] {
            super::Resp::CollectionMore {
                tracks,
                more,
                failed,
                ..
            } => {
                assert_eq!(tracks.len(), 50);
                assert!(!*more);
                assert!(!*failed);
            }
            _ => panic!("expected CollectionMore #2"),
        }
    }

    #[test]
    fn stream_playlist_pages_reports_failure_without_caching_partial_list() {
        use yourust_source::{PlaylistDetail, PlaylistId, SourceError};
        let first = PlaylistDetail {
            id: PlaylistId("PL_FAIL".to_owned()),
            title: "Fail Mid".to_owned(),
            subtitle: None,
            thumbnails: Vec::new(),
            tracks: (0..100).map(dummy_summary).collect(),
            set_video_ids: vec![None; 100],
            owned: false,
            continuation: Some("TOK_2".to_owned()),
        };

        let mut events = Vec::new();
        let mut cached_complete = false;
        let mut limited = false;

        super::stream_playlist_pages(
            "PL_FAIL".to_owned(),
            7,
            first,
            yourust_source::ytm::DEFAULT_MAX_PLAYLIST_TRACKS,
            |_| Err(SourceError::RateLimited),
            |_| {},
            |_| cached_complete = true,
            |resp| events.push(resp),
            || limited = true,
        );

        assert!(limited);
        assert!(!cached_complete);
        assert_eq!(events.len(), 2);
        assert!(matches!(
            &events[0],
            super::Resp::Collection { more: true, .. }
        ));
        assert!(matches!(
            &events[1],
            super::Resp::CollectionMore {
                more: false,
                failed: true,
                tracks,
                ..
            } if tracks.is_empty()
        ));
    }
}
