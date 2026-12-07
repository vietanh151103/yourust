//! Lightweight Apple Music-inspired desktop UI built with `iced` (`wgpu` + `tokio`).

use crate::artwork::{prepare_large_cover, upgrade_cover_art_url, DynamicPalette, PreparedCover};
use crate::config::{AppConfig, ThemeMode};
use crate::now_playing_bg::GradientBgProgram;
use iced::futures::SinkExt;
use iced::widget::{
    button, column, container, horizontal_rule, image, row, scrollable, slider, stack, text,
    text_input, Shader, Space,
};
use iced::{
    event, keyboard, window, Alignment, Background, Border, Color, ContentFit, Element, Event,
    Length, Shadow, Subscription, Task, Theme, Vector,
};
use log::{debug, warn};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use yourust_platform::{
    format_netscape_cookie_file, parse_manual_cookies, SessionStatus, SessionStore, StorageBackend,
    TempCookieFile,
};
use yourust_player::{
    EndReason, PlaybackState, PlayerConfig, PlayerEvent, PlayerHandle, QueueItem, RepeatMode,
};
use yourust_source::{
    select_thumbnail, AlbumDetail, AlbumId, AlbumSummary, ArtistDetail, ArtistId, AuthCookies,
    HomeFeed, LikeStatus, MusicSource, PlaylistDetail, PlaylistId, PlaylistSummary, SearchResults,
    TrackId, TrackSummary, WinHttpTransport, YtmClient,
};

const MAX_THUMBS_PER_BATCH: usize = 15;
const MAX_MEM_THUMBNAILS: usize = 60;
const LARGE_COVER_MAX_PX: u32 = 440;
const PALETTE_TRANSITION_SECS: f32 = 0.55;
const PAGE_TRANSITION_SECS: f32 = 0.24;

/// Navigation items in the left sidebar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NavSection {
    ListenNow,
    Browse,
    #[default]
    Search,
    Library,
    Playlists,
    Queue,
}

impl NavSection {
    const ALL: [Self; 6] = [
        Self::ListenNow,
        Self::Browse,
        Self::Search,
        Self::Library,
        Self::Playlists,
        Self::Queue,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::ListenNow => "Nghe ngay",
            Self::Browse => "Duyệt",
            Self::Search => "Tìm kiếm",
            Self::Library => "Thư viện",
            Self::Playlists => "Playlist",
            Self::Queue => "Hàng chờ",
        }
    }
}

/// Active tab inside the Library page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LibraryTab {
    #[default]
    Liked,
    History,
}

/// Active tab inside the right panel of the Now Playing page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NowPlayingTab {
    #[default]
    Lyrics,
    UpNext,
}

#[derive(Debug, Clone)]
struct LargeCoverArt {
    url: String,
    handle: image::Handle,
}

/// Optional drill-down detail page overlaid in the main pane.
#[derive(Debug, Clone)]
enum DetailView {
    None,
    Album(AlbumDetail),
    Artist(ArtistDetail),
    Playlist(PlaylistDetail),
}

/// Initialization parameters passed from CLI/startup into the GUI.
#[derive(Debug, Clone)]
pub struct UiInitConfig {
    pub app_config: AppConfig,
    pub cache_dir: PathBuf,
    pub data_dir: PathBuf,
    pub yt_dlp_path: Option<PathBuf>,
    pub autoplay_url: Option<String>,
    pub start_in_now_playing: bool,
}

/// UI and background messages processed by [`YouRustApp`].
#[derive(Debug, Clone)]
pub enum Message {
    SelectSection(NavSection),
    CloseDetail,
    RefreshCurrentPage,
    SelectLibraryTab(LibraryTab),
    SearchInputChanged(String),
    SubmitSearch,
    SearchFinished(Result<SearchResults, String>),
    HomeLoaded(Result<HomeFeed, String>),
    ExploreLoaded(Result<HomeFeed, String>),
    LikedLoaded(Result<PlaylistDetail, String>),
    HistoryLoaded(Result<Vec<TrackSummary>, String>),
    PlaylistsLoaded(Result<Vec<PlaylistSummary>, String>),
    OpenAlbum(AlbumId),
    AlbumLoaded(Result<AlbumDetail, String>),
    OpenArtist(ArtistId),
    ArtistLoaded(Result<ArtistDetail, String>),
    OpenPlaylist(PlaylistId),
    PlaylistLoaded(Result<PlaylistDetail, String>),
    StartRadio(TrackId),
    RadioLoaded {
        auto_append: bool,
        result: Result<Vec<TrackSummary>, String>,
    },
    ToggleLikeCurrent,
    LikeFinished {
        track_id: String,
        target: LikeStatus,
        result: Result<(), String>,
    },
    ThumbnailLoaded {
        url: String,
        bytes: Option<Vec<u8>>,
    },
    PlayTrackList {
        tracks: Vec<TrackSummary>,
        start_index: usize,
    },
    EnqueueTrack(TrackSummary),
    JumpQueueIndex(usize),
    CycleRepeatMode,
    ToggleAutoplay,
    TogglePause,
    NextTrack,
    PreviousTrack,
    SeekChanged(f64),
    SeekReleased,
    VolumeChanged(u8),
    PlayerEventReceived(PlayerEvent),
    StartWebViewLogin,
    WebViewLoginFinished(Result<StorageBackend, String>),
    ToggleManualCookiePanel,
    ManualCookieInputChanged(String),
    SaveManualCookies,
    SignOut,
    ToggleNowPlaying,
    CloseNowPlaying,
    SelectNowPlayingTab(NowPlayingTab),
    LargeCoverLoaded {
        track_id: Option<String>,
        url: String,
        cover: Option<PreparedCover>,
    },
    AnimationTick(Instant),
    WindowFocusChanged(bool),
}

struct YouRustApp {
    section: NavSection,
    detail: DetailView,
    library_tab: LibraryTab,
    theme_mode: ThemeMode,
    search_query: String,
    searching: bool,
    loading_page: bool,
    search_results: Option<SearchResults>,
    home_feed: Option<HomeFeed>,
    explore_feed: Option<HomeFeed>,
    liked_playlist: Option<PlaylistDetail>,
    history_tracks: Option<Vec<TrackSummary>>,
    library_playlists: Option<Vec<PlaylistSummary>>,
    liked_track_ids: HashSet<String>,
    status_message: Option<String>,
    source: Arc<YtmClient<WinHttpTransport>>,
    session_store: Arc<SessionStore>,
    data_dir: PathBuf,
    active_temp_cookie: Option<TempCookieFile>,
    auth_status: SessionStatus,
    auth_busy: bool,
    manual_cookie_open: bool,
    manual_cookie_input: String,
    thumbnails: HashMap<String, image::Handle>,
    loading_thumbs: HashSet<String>,
    player: Option<PlayerHandle>,
    event_rx: Arc<Mutex<Option<std::sync::mpsc::Receiver<PlayerEvent>>>>,
    playback_state: PlaybackState,
    queue_tracks: Vec<TrackSummary>,
    queue_index: Option<usize>,
    repeat_mode: RepeatMode,
    autoplay_enabled: bool,
    autoplay_pending_seed: Option<String>,
    current_track_id: Option<String>,
    current_title: String,
    current_artist: String,
    current_album: Option<String>,
    current_thumb_url: Option<String>,
    current_large_cover_url: Option<String>,
    current_large_cover_fallback_url: Option<String>,
    current_large_cover: Option<LargeCoverArt>,
    loading_large_cover_url: Option<String>,
    now_playing_open: bool,
    now_playing_tab: NowPlayingTab,
    palette_from: DynamicPalette,
    palette_to: DynamicPalette,
    palette_anim_start: Option<Instant>,
    page_anim_start: Option<Instant>,
    page_anim_opening: bool,
    window_focused: bool,
    position_secs: f64,
    duration_secs: f64,
    seeking_pos: Option<f64>,
    volume: u8,
}

impl YouRustApp {
    fn new(init: UiInitConfig) -> (Self, Task<Message>) {
        let source = Arc::new(YtmClient::new(init.cache_dir));
        let session_store = Arc::new(SessionStore::new(&init.data_dir));
        let auth_status = session_store.status();

        let (loaded_auth, temp_cookie, initial_cookie_path) =
            load_auth_artifacts(&session_store, &init.data_dir);
        source.set_auth_cookies(loaded_auth);

        let player_cfg = PlayerConfig {
            initial_volume: init.app_config.playback.volume,
            yt_dlp_path: init.yt_dlp_path,
            js_runtime: init.app_config.playback.js_runtime.clone(),
            cookie_file: initial_cookie_path,
            audio_device_null: false,
        };

        let (player, rx, init_status) = match PlayerHandle::spawn(player_cfg) {
            Ok((handle, rx)) => (Some(handle), Some(rx), None),
            Err(err) => {
                warn!("failed to initialize libmpv player: {err}");
                (
                    None,
                    None,
                    Some(format!(
                        "Không thể khởi tạo bộ phát nhạc (kiểm tra libmpv-2.dll): {err}"
                    )),
                )
            }
        };

        let mut app = Self {
            section: NavSection::Search,
            detail: DetailView::None,
            library_tab: LibraryTab::Liked,
            theme_mode: init.app_config.general.theme,
            search_query: String::new(),
            searching: false,
            loading_page: false,
            search_results: None,
            home_feed: None,
            explore_feed: None,
            liked_playlist: None,
            history_tracks: None,
            library_playlists: None,
            liked_track_ids: HashSet::new(),
            status_message: init_status,
            source,
            session_store,
            data_dir: init.data_dir,
            active_temp_cookie: temp_cookie,
            auth_status,
            auth_busy: false,
            manual_cookie_open: false,
            manual_cookie_input: String::new(),
            thumbnails: HashMap::new(),
            loading_thumbs: HashSet::new(),
            player,
            event_rx: Arc::new(Mutex::new(rx)),
            playback_state: PlaybackState::Stopped,
            queue_tracks: Vec::new(),
            queue_index: None,
            repeat_mode: RepeatMode::Off,
            autoplay_enabled: true,
            autoplay_pending_seed: None,
            current_track_id: None,
            current_title: "Chưa phát bài nào".to_string(),
            current_artist: "YouRust".to_string(),
            current_album: None,
            current_thumb_url: None,
            current_large_cover_url: None,
            current_large_cover_fallback_url: None,
            current_large_cover: None,
            loading_large_cover_url: None,
            now_playing_open: init.start_in_now_playing,
            now_playing_tab: NowPlayingTab::Lyrics,
            palette_from: DynamicPalette::default_dark(),
            palette_to: DynamicPalette::default_dark(),
            palette_anim_start: None,
            page_anim_start: None,
            page_anim_opening: false,
            window_focused: true,
            position_secs: 0.0,
            duration_secs: 0.0,
            seeking_pos: None,
            volume: init.app_config.playback.volume,
        };

        if let Some(url) = init.autoplay_url {
            if let Some(ref player) = app.player {
                let item = QueueItem::from_url(url.clone());
                if let Err(err) = player.set_queue(vec![item], 0) {
                    app.status_message = Some(format!("Không thể phát URL khởi động: {err}"));
                } else {
                    app.current_title = "Đang tải...".to_string();
                    app.current_artist = url;
                }
            }
        }

        (app, Task::none())
    }

    fn theme(&self) -> Theme {
        match self.theme_mode {
            ThemeMode::Light => Theme::Light,
            ThemeMode::Dark | ThemeMode::System => Theme::Dark,
        }
    }

    fn subscription(&self) -> Subscription<Message> {
        let rx_slot = Arc::clone(&self.event_rx);
        let player_sub = Subscription::run_with_id(
            "player-events",
            iced::stream::channel(64, move |mut output| async move {
                let maybe_rx = match rx_slot.lock() {
                    Ok(mut guard) => guard.take(),
                    Err(poisoned) => poisoned.into_inner().take(),
                };
                let Some(std_rx) = maybe_rx else {
                    std::future::pending::<()>().await;
                    return;
                };

                let (async_tx, mut async_rx) = tokio::sync::mpsc::unbounded_channel();
                thread::Builder::new()
                    .name("yourust-ui-ev-bridge".to_string())
                    .spawn(move || {
                        while let Ok(ev) = std_rx.recv() {
                            if async_tx.send(ev).is_err() {
                                break;
                            }
                        }
                    })
                    .ok();

                while let Some(ev) = async_rx.recv().await {
                    if output.send(Message::PlayerEventReceived(ev)).await.is_err() {
                        break;
                    }
                }
            }),
        );

        let events_sub = event::listen_with(filter_window_and_escape);
        let mut subs = vec![player_sub, events_sub];
        if self.has_active_animation() {
            subs.push(iced::time::every(Duration::from_millis(33)).map(Message::AnimationTick));
        }
        Subscription::batch(subs)
    }

    fn has_active_animation(&self) -> bool {
        self.window_focused && (self.palette_anim_start.is_some() || self.page_anim_start.is_some())
    }

    fn current_palette(&self, now: Instant) -> DynamicPalette {
        match self.palette_anim_start {
            Some(start) => {
                let t = (now.saturating_duration_since(start).as_secs_f32()
                    / PALETTE_TRANSITION_SECS)
                    .clamp(0.0, 1.0);
                self.palette_from.lerp(&self.palette_to, t)
            }
            None => self.palette_to,
        }
    }

    fn now_playing_reveal(&self, now: Instant) -> f32 {
        match self.page_anim_start {
            Some(start) => {
                let raw = (now.saturating_duration_since(start).as_secs_f32()
                    / PAGE_TRANSITION_SECS)
                    .clamp(0.0, 1.0);
                let eased = raw * raw * (3.0 - 2.0 * raw);
                if self.page_anim_opening {
                    eased
                } else {
                    1.0 - eased
                }
            }
            None => {
                if self.now_playing_open {
                    1.0
                } else {
                    0.0
                }
            }
        }
    }

    fn start_palette_transition(&mut self, next: DynamicPalette) {
        if next == self.palette_to {
            return;
        }
        let now = Instant::now();
        if self.window_focused && self.now_playing_open {
            self.palette_from = self.current_palette(now);
            self.palette_to = next;
            self.palette_anim_start = Some(now);
        } else {
            self.palette_from = next;
            self.palette_to = next;
            self.palette_anim_start = None;
        }
    }

    fn settle_animations(&mut self, now: Instant) {
        if let Some(start) = self.palette_anim_start {
            if now.saturating_duration_since(start).as_secs_f32() >= PALETTE_TRANSITION_SECS {
                self.palette_from = self.palette_to;
                self.palette_anim_start = None;
            }
        }
        if let Some(start) = self.page_anim_start {
            if now.saturating_duration_since(start).as_secs_f32() >= PAGE_TRANSITION_SECS {
                self.page_anim_start = None;
            }
        }
    }

    fn ensure_large_cover_loaded(&mut self) -> Task<Message> {
        if !self.now_playing_open {
            return Task::none();
        }
        let Some(ref target_url) = self.current_large_cover_url else {
            return Task::none();
        };
        if self
            .current_large_cover
            .as_ref()
            .is_some_and(|c| c.url == *target_url)
        {
            return Task::none();
        }
        if self.loading_large_cover_url.as_deref() == Some(target_url.as_str()) {
            return Task::none();
        }

        let url = target_url.clone();
        let fallback_url = self.current_large_cover_fallback_url.clone();
        let track_id = self.current_track_id.clone();
        let source = Arc::clone(&self.source);
        self.loading_large_cover_url = Some(url.clone());

        Task::perform(
            async move {
                let req_url = url.clone();
                let cover = tokio::task::spawn_blocking(move || {
                    let bytes = source.fetch_cover_art(&req_url).or_else(|err| {
                        if let Some(ref fb) = fallback_url {
                            if fb != &req_url {
                                return source.fetch_cover_art(fb);
                            }
                        }
                        Err(err)
                    });
                    bytes
                        .ok()
                        .and_then(|raw| prepare_large_cover(&raw, LARGE_COVER_MAX_PX, 0.055))
                })
                .await
                .ok()
                .flatten();
                (track_id, url, cover)
            },
            |(track_id, url, cover)| Message::LargeCoverLoaded {
                track_id,
                url,
                cover,
            },
        )
    }

    fn sync_auth_to_services(&mut self) {
        let (loaded_auth, temp_cookie, cookie_path) =
            load_auth_artifacts(&self.session_store, &self.data_dir);
        self.source.set_auth_cookies(loaded_auth);
        self.active_temp_cookie = temp_cookie;
        if let Some(ref player) = self.player {
            if let Err(err) = player.set_cookie_file(cookie_path) {
                warn!("failed to sync cookie file to player: {err}");
            }
        }
        // Clear cached personal views when account state changes.
        self.home_feed = None;
        self.liked_playlist = None;
        self.history_tracks = None;
        self.library_playlists = None;
        self.liked_track_ids.clear();
    }

    fn schedule_thumbnails_from_tracks(&mut self, tracks: &[TrackSummary]) -> Task<Message> {
        let mut urls = Vec::new();
        for track in tracks.iter().take(MAX_THUMBS_PER_BATCH) {
            if let Some(t) = select_thumbnail(&track.thumbnails, 120) {
                urls.push(t.url.clone());
            }
        }
        self.schedule_thumbnail_urls(urls)
    }

    fn schedule_thumbnail_urls(&mut self, urls: Vec<String>) -> Task<Message> {
        if self.thumbnails.len() > MAX_MEM_THUMBNAILS {
            let keep = self.current_thumb_url.clone();
            self.thumbnails
                .retain(|k, _| keep.as_deref() == Some(k.as_str()));
        }

        let mut tasks = Vec::new();
        for url in urls.into_iter().take(MAX_THUMBS_PER_BATCH) {
            if !self.thumbnails.contains_key(&url) && self.loading_thumbs.insert(url.clone()) {
                let source = Arc::clone(&self.source);
                let req_url = url.clone();
                tasks.push(Task::perform(
                    async move {
                        let bytes = tokio::task::spawn_blocking(move || {
                            source.fetch_cover_art(&req_url).ok()
                        })
                        .await
                        .ok()
                        .flatten();
                        (url, bytes)
                    },
                    |(url, bytes)| Message::ThumbnailLoaded { url, bytes },
                ));
            }
        }
        Task::batch(tasks)
    }

    fn load_section_if_needed(&mut self, force: bool) -> Task<Message> {
        match self.section {
            NavSection::ListenNow if force || self.home_feed.is_none() => {
                self.loading_page = true;
                self.status_message = Some("Đang tải Trang chủ...".to_string());
                let source = Arc::clone(&self.source);
                Task::perform(
                    async move { spawn_blocking_source(move || source.get_home()).await },
                    Message::HomeLoaded,
                )
            }
            NavSection::Browse if force || self.explore_feed.is_none() => {
                self.loading_page = true;
                self.status_message = Some("Đang tải Duyệt...".to_string());
                let source = Arc::clone(&self.source);
                Task::perform(
                    async move { spawn_blocking_source(move || source.get_explore()).await },
                    Message::ExploreLoaded,
                )
            }
            NavSection::Library => match self.library_tab {
                LibraryTab::Liked if force || self.liked_playlist.is_none() => {
                    if !self.auth_status.signed_in {
                        self.status_message =
                            Some("Hãy đăng nhập để xem Bài đã thích.".to_string());
                        return Task::none();
                    }
                    self.loading_page = true;
                    self.status_message = Some("Đang tải Bài đã thích...".to_string());
                    let source = Arc::clone(&self.source);
                    Task::perform(
                        async move { spawn_blocking_source(move || source.get_liked_songs()).await },
                        Message::LikedLoaded,
                    )
                }
                LibraryTab::History if force || self.history_tracks.is_none() => {
                    if !self.auth_status.signed_in {
                        self.status_message =
                            Some("Hãy đăng nhập để xem Lịch sử nghe.".to_string());
                        return Task::none();
                    }
                    self.loading_page = true;
                    self.status_message = Some("Đang tải Lịch sử nghe...".to_string());
                    let source = Arc::clone(&self.source);
                    Task::perform(
                        async move { spawn_blocking_source(move || source.get_history()).await },
                        Message::HistoryLoaded,
                    )
                }
                _ => Task::none(),
            },
            NavSection::Playlists if force || self.library_playlists.is_none() => {
                if !self.auth_status.signed_in {
                    self.status_message = Some("Hãy đăng nhập để xem Playlist.".to_string());
                    return Task::none();
                }
                self.loading_page = true;
                self.status_message = Some("Đang tải Playlist...".to_string());
                let source = Arc::clone(&self.source);
                Task::perform(
                    async move { spawn_blocking_source(move || source.get_library_playlists()).await },
                    Message::PlaylistsLoaded,
                )
            }
            _ => Task::none(),
        }
    }

    fn start_queue_playback(
        &mut self,
        tracks: Vec<TrackSummary>,
        start_index: usize,
    ) -> Task<Message> {
        if tracks.is_empty() {
            return Task::none();
        }
        let idx = start_index.min(tracks.len() - 1);
        let selected = &tracks[idx];
        self.apply_current_track_meta(selected);

        let queue_items: Vec<QueueItem> = tracks.iter().map(track_to_queue_item).collect();
        self.queue_tracks = tracks;
        self.queue_index = Some(idx);
        self.autoplay_pending_seed = None;

        if let Some(ref player) = self.player {
            if let Err(err) = player.set_queue(queue_items, idx) {
                self.status_message = Some(format!("Lỗi phát nhạc: {err}"));
            }
        } else {
            self.status_message = Some("Bộ phát nhạc chưa sẵn sàng.".to_string());
        }

        let thumb_task = if let Some(ref url) = self.current_thumb_url {
            self.schedule_thumbnail_urls(vec![url.clone()])
        } else {
            Task::none()
        };
        let large_task = self.ensure_large_cover_loaded();
        Task::batch([thumb_task, large_task])
    }

    fn apply_current_track_meta(&mut self, track: &TrackSummary) {
        self.current_track_id = Some(track.id.0.clone());
        self.current_title = track.title.clone();
        self.current_artist = format_artists(track);
        self.current_album = track.album.as_ref().map(|a| a.title.clone());
        self.current_thumb_url = select_thumbnail(&track.thumbnails, 120).map(|t| t.url.clone());

        let raw_best = select_thumbnail(&track.thumbnails, 544).map(|t| t.url.clone());
        let upgraded = raw_best.as_deref().map(|u| upgrade_cover_art_url(u, 544));
        if upgraded != self.current_large_cover_url {
            // Release previous track's large cover immediately to avoid retaining unused RGBA memory.
            self.current_large_cover = None;
            self.loading_large_cover_url = None;
            self.current_large_cover_url = upgraded;
            self.current_large_cover_fallback_url = raw_best;
            if self.current_large_cover_url.is_none() {
                self.start_palette_transition(DynamicPalette::default_dark());
            }
        }

        self.position_secs = 0.0;
        self.duration_secs = track.duration_secs.map(f64::from).unwrap_or(0.0);
        self.seeking_pos = None;
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::SelectSection(section) => {
                self.section = section;
                self.detail = DetailView::None;
                self.load_section_if_needed(false)
            }
            Message::CloseDetail => {
                self.detail = DetailView::None;
                Task::none()
            }
            Message::RefreshCurrentPage => {
                self.detail = DetailView::None;
                self.load_section_if_needed(true)
            }
            Message::SelectLibraryTab(tab) => {
                self.library_tab = tab;
                self.load_section_if_needed(false)
            }
            Message::SearchInputChanged(val) => {
                self.search_query = val;
                Task::none()
            }
            Message::SubmitSearch => {
                let query = self.search_query.trim().to_string();
                if query.is_empty() || self.searching {
                    return Task::none();
                }
                self.section = NavSection::Search;
                self.detail = DetailView::None;
                self.searching = true;
                self.status_message = Some(format!("Đang tìm \"{query}\"..."));
                let source = Arc::clone(&self.source);
                Task::perform(
                    async move { spawn_blocking_source(move || source.search(&query)).await },
                    Message::SearchFinished,
                )
            }
            Message::SearchFinished(res) => {
                self.searching = false;
                match res {
                    Ok(results) => {
                        let cache_note = if results.from_cache {
                            " (từ cache)"
                        } else {
                            ""
                        };
                        self.status_message = Some(format!(
                            "Tìm thấy {} bài hát, {} album, {} nghệ sĩ{cache_note}",
                            results.tracks.len(),
                            results.albums.len(),
                            results.artists.len()
                        ));
                        let task = self.schedule_thumbnails_from_tracks(&results.tracks);
                        self.search_results = Some(results);
                        task
                    }
                    Err(err) => {
                        self.status_message = Some(format!("Lỗi tìm kiếm: {err}"));
                        Task::none()
                    }
                }
            }
            Message::HomeLoaded(res) => {
                self.loading_page = false;
                match res {
                    Ok(feed) => {
                        let urls = collect_feed_thumb_urls(&feed);
                        self.status_message = Some(format!(
                            "Trang chủ: {} mục{}",
                            feed.sections.len(),
                            if feed.from_cache { " (từ cache)" } else { "" }
                        ));
                        self.home_feed = Some(feed);
                        self.schedule_thumbnail_urls(urls)
                    }
                    Err(err) => {
                        self.status_message = Some(format!("Lỗi tải Trang chủ: {err}"));
                        Task::none()
                    }
                }
            }
            Message::ExploreLoaded(res) => {
                self.loading_page = false;
                match res {
                    Ok(feed) => {
                        let urls = collect_feed_thumb_urls(&feed);
                        self.status_message = Some(format!(
                            "Duyệt: {} mục{}",
                            feed.sections.len(),
                            if feed.from_cache { " (từ cache)" } else { "" }
                        ));
                        self.explore_feed = Some(feed);
                        self.schedule_thumbnail_urls(urls)
                    }
                    Err(err) => {
                        self.status_message = Some(format!("Lỗi tải Duyệt: {err}"));
                        Task::none()
                    }
                }
            }
            Message::LikedLoaded(res) => {
                self.loading_page = false;
                match res {
                    Ok(detail) => {
                        for tr in &detail.tracks {
                            self.liked_track_ids.insert(tr.id.0.clone());
                        }
                        self.status_message =
                            Some(format!("Bài đã thích: {} bài", detail.tracks.len()));
                        let task = self.schedule_thumbnails_from_tracks(&detail.tracks);
                        self.liked_playlist = Some(detail);
                        task
                    }
                    Err(err) => {
                        self.status_message = Some(format!("Lỗi tải Bài đã thích: {err}"));
                        Task::none()
                    }
                }
            }
            Message::HistoryLoaded(res) => {
                self.loading_page = false;
                match res {
                    Ok(tracks) => {
                        self.status_message = Some(format!("Lịch sử: {} bài", tracks.len()));
                        let task = self.schedule_thumbnails_from_tracks(&tracks);
                        self.history_tracks = Some(tracks);
                        task
                    }
                    Err(err) => {
                        self.status_message = Some(format!("Lỗi tải Lịch sử: {err}"));
                        Task::none()
                    }
                }
            }
            Message::PlaylistsLoaded(res) => {
                self.loading_page = false;
                match res {
                    Ok(playlists) => {
                        let urls: Vec<String> = playlists
                            .iter()
                            .filter_map(|p| {
                                select_thumbnail(&p.thumbnails, 120).map(|t| t.url.clone())
                            })
                            .collect();
                        self.status_message =
                            Some(format!("Thư viện: {} playlist", playlists.len()));
                        self.library_playlists = Some(playlists);
                        self.schedule_thumbnail_urls(urls)
                    }
                    Err(err) => {
                        self.status_message = Some(format!("Lỗi tải Playlist: {err}"));
                        Task::none()
                    }
                }
            }
            Message::OpenAlbum(id) => {
                self.loading_page = true;
                self.status_message = Some("Đang tải album...".to_string());
                let source = Arc::clone(&self.source);
                Task::perform(
                    async move { spawn_blocking_source(move || source.get_album(&id)).await },
                    Message::AlbumLoaded,
                )
            }
            Message::AlbumLoaded(res) => {
                self.loading_page = false;
                match res {
                    Ok(album) => {
                        self.status_message = Some(format!(
                            "Album: {} ({} bài)",
                            album.title,
                            album.tracks.len()
                        ));
                        let task = self.schedule_thumbnails_from_tracks(&album.tracks);
                        self.detail = DetailView::Album(album);
                        task
                    }
                    Err(err) => {
                        self.status_message = Some(format!("Lỗi tải album: {err}"));
                        Task::none()
                    }
                }
            }
            Message::OpenArtist(id) => {
                self.loading_page = true;
                self.status_message = Some("Đang tải nghệ sĩ...".to_string());
                let source = Arc::clone(&self.source);
                Task::perform(
                    async move { spawn_blocking_source(move || source.get_artist(&id)).await },
                    Message::ArtistLoaded,
                )
            }
            Message::ArtistLoaded(res) => {
                self.loading_page = false;
                match res {
                    Ok(artist) => {
                        self.status_message = Some(format!("Nghệ sĩ: {}", artist.name));
                        let task = self.schedule_thumbnails_from_tracks(&artist.top_tracks);
                        self.detail = DetailView::Artist(artist);
                        task
                    }
                    Err(err) => {
                        self.status_message = Some(format!("Lỗi tải nghệ sĩ: {err}"));
                        Task::none()
                    }
                }
            }
            Message::OpenPlaylist(id) => {
                self.loading_page = true;
                self.status_message = Some("Đang tải playlist...".to_string());
                let source = Arc::clone(&self.source);
                Task::perform(
                    async move { spawn_blocking_source(move || source.get_playlist(&id)).await },
                    Message::PlaylistLoaded,
                )
            }
            Message::PlaylistLoaded(res) => {
                self.loading_page = false;
                match res {
                    Ok(pl) => {
                        self.status_message =
                            Some(format!("Playlist: {} ({} bài)", pl.title, pl.tracks.len()));
                        let task = self.schedule_thumbnails_from_tracks(&pl.tracks);
                        self.detail = DetailView::Playlist(pl);
                        task
                    }
                    Err(err) => {
                        self.status_message = Some(format!("Lỗi tải playlist: {err}"));
                        Task::none()
                    }
                }
            }
            Message::StartRadio(seed_id) => {
                self.status_message = Some("Đang tạo Radio phát tiếp...".to_string());
                let source = Arc::clone(&self.source);
                Task::perform(
                    async move { spawn_blocking_source(move || source.get_radio_queue(&seed_id)).await },
                    |result| Message::RadioLoaded {
                        auto_append: false,
                        result,
                    },
                )
            }
            Message::RadioLoaded {
                auto_append,
                result,
            } => {
                self.autoplay_pending_seed = None;
                match result {
                    Ok(tracks) if !tracks.is_empty() => {
                        if auto_append {
                            let existing: HashSet<String> =
                                self.queue_tracks.iter().map(|t| t.id.0.clone()).collect();
                            let fresh: Vec<TrackSummary> = tracks
                                .into_iter()
                                .filter(|t| !existing.contains(&t.id.0))
                                .collect();
                            if fresh.is_empty() {
                                return Task::none();
                            }
                            let next_idx = self.queue_tracks.len();
                            for tr in &fresh {
                                if let Some(ref player) = self.player {
                                    let _ = player.enqueue(track_to_queue_item(tr));
                                }
                            }
                            self.queue_tracks.extend(fresh);
                            self.queue_index = Some(next_idx);
                            if let Some(tr) = self.queue_tracks.get(next_idx).cloned() {
                                self.apply_current_track_meta(&tr);
                            }
                            if let Some(ref player) = self.player {
                                let _ = player.jump_to(next_idx);
                            }
                            self.status_message =
                                Some("Tự phát bài gợi ý tiếp theo từ Radio.".to_string());
                            let copy = self.queue_tracks[next_idx..].to_vec();
                            let thumb_task = self.schedule_thumbnails_from_tracks(&copy);
                            let large_task = self.ensure_large_cover_loaded();
                            Task::batch([thumb_task, large_task])
                        } else {
                            self.status_message =
                                Some(format!("Radio: đã nạp {} bài hát.", tracks.len()));
                            let thumb_task = self.schedule_thumbnails_from_tracks(&tracks);
                            let play_task = self.start_queue_playback(tracks, 0);
                            Task::batch([thumb_task, play_task])
                        }
                    }
                    Ok(_) => {
                        self.status_message = Some("Không có bài gợi ý Radio.".to_string());
                        Task::none()
                    }
                    Err(err) => {
                        self.status_message = Some(format!("Lỗi tải Radio: {err}"));
                        Task::none()
                    }
                }
            }
            Message::ToggleLikeCurrent => {
                let Some(ref track_id) = self.current_track_id else {
                    return Task::none();
                };
                if !self.auth_status.signed_in {
                    self.status_message =
                        Some("Cần đăng nhập để Thích / Bỏ thích bài hát.".to_string());
                    return Task::none();
                }
                let currently_liked = self.liked_track_ids.contains(track_id);
                let target = if currently_liked {
                    LikeStatus::Indifferent
                } else {
                    LikeStatus::Liked
                };
                let id_str = track_id.clone();
                let source = Arc::clone(&self.source);
                Task::perform(
                    async move {
                        let id = TrackId(id_str.clone());
                        let result =
                            spawn_blocking_source(move || source.set_like_status(&id, target))
                                .await;
                        (id_str, target, result)
                    },
                    |(track_id, target, result)| Message::LikeFinished {
                        track_id,
                        target,
                        result,
                    },
                )
            }
            Message::LikeFinished {
                track_id,
                target,
                result,
            } => {
                match result {
                    Ok(()) => {
                        match target {
                            LikeStatus::Liked => {
                                self.liked_track_ids.insert(track_id);
                                self.status_message = Some("Đã thêm vào Bài đã thích.".to_string());
                            }
                            LikeStatus::Indifferent => {
                                self.liked_track_ids.remove(&track_id);
                                self.status_message = Some("Đã bỏ thích bài hát.".to_string());
                            }
                        }
                        self.liked_playlist = None;
                    }
                    Err(err) => {
                        self.status_message =
                            Some(format!("Không cập nhật được trạng thái thích: {err}"));
                    }
                }
                Task::none()
            }
            Message::ThumbnailLoaded { url, bytes } => {
                self.loading_thumbs.remove(&url);
                if let Some(raw) = bytes {
                    self.thumbnails.insert(url, image::Handle::from_bytes(raw));
                }
                Task::none()
            }
            Message::PlayTrackList {
                tracks,
                start_index,
            } => self.start_queue_playback(tracks, start_index),
            Message::EnqueueTrack(track) => {
                let title = track.title.clone();
                let thumb_task = self.schedule_thumbnails_from_tracks(std::slice::from_ref(&track));
                if let Some(ref player) = self.player {
                    if let Err(err) = player.enqueue(track_to_queue_item(&track)) {
                        self.status_message = Some(format!("Không thêm được vào hàng chờ: {err}"));
                    } else {
                        self.queue_tracks.push(track);
                        self.status_message = Some(format!("Đã thêm \"{title}\" vào hàng chờ."));
                    }
                }
                thumb_task
            }
            Message::JumpQueueIndex(idx) => {
                if let Some(tr) = self.queue_tracks.get(idx).cloned() {
                    self.apply_current_track_meta(&tr);
                    self.queue_index = Some(idx);
                    if let Some(ref player) = self.player {
                        if let Err(err) = player.jump_to(idx) {
                            warn!("jump_to failed: {err}");
                        }
                    }
                    return self.ensure_large_cover_loaded();
                }
                Task::none()
            }
            Message::CycleRepeatMode => {
                self.repeat_mode = match self.repeat_mode {
                    RepeatMode::Off => RepeatMode::All,
                    RepeatMode::All => RepeatMode::One,
                    RepeatMode::One => RepeatMode::Off,
                };
                if let Some(ref player) = self.player {
                    let _ = player.set_repeat(self.repeat_mode);
                }
                Task::none()
            }
            Message::ToggleAutoplay => {
                self.autoplay_enabled = !self.autoplay_enabled;
                Task::none()
            }
            Message::TogglePause => {
                if let Some(ref player) = self.player {
                    if let Err(err) = player.toggle_pause() {
                        warn!("toggle_pause failed: {err}");
                    }
                }
                Task::none()
            }
            Message::NextTrack => {
                if let Some(ref player) = self.player {
                    if let Err(err) = player.next() {
                        warn!("next failed: {err}");
                    }
                }
                Task::none()
            }
            Message::PreviousTrack => {
                if let Some(ref player) = self.player {
                    if let Err(err) = player.previous() {
                        warn!("previous failed: {err}");
                    }
                }
                Task::none()
            }
            Message::SeekChanged(pos) => {
                self.seeking_pos = Some(pos);
                Task::none()
            }
            Message::SeekReleased => {
                if let Some(pos) = self.seeking_pos.take() {
                    self.position_secs = pos;
                    if let Some(ref player) = self.player {
                        if let Err(err) = player.seek_absolute(pos) {
                            warn!("seek_absolute failed: {err}");
                        }
                    }
                }
                Task::none()
            }
            Message::VolumeChanged(vol) => {
                self.volume = vol.min(100);
                if let Some(ref player) = self.player {
                    if let Err(err) = player.set_volume(self.volume) {
                        warn!("set_volume failed: {err}");
                    }
                }
                Task::none()
            }
            Message::PlayerEventReceived(ev) => self.handle_player_event(ev),
            Message::StartWebViewLogin => {
                if self.auth_busy {
                    return Task::none();
                }
                self.auth_busy = true;
                self.manual_cookie_open = false;
                self.status_message = Some(
                    "Đang mở cửa sổ đăng nhập WebView2... Hãy tự đăng nhập tài khoản test."
                        .to_string(),
                );
                let store = Arc::clone(&self.session_store);
                Task::perform(
                    async move { run_webview_login_task(store).await },
                    Message::WebViewLoginFinished,
                )
            }
            Message::WebViewLoginFinished(res) => {
                self.auth_busy = false;
                match res {
                    Ok(backend) => {
                        self.auth_status = SessionStatus {
                            signed_in: true,
                            backend: Some(backend),
                        };
                        self.sync_auth_to_services();
                        self.status_message = Some(format!(
                            "Đã đăng nhập và lưu cookie an toàn ({}).",
                            backend.label()
                        ));
                    }
                    Err(err) => {
                        self.auth_status = self.session_store.status();
                        self.status_message = Some(format!("Đăng nhập chưa hoàn tất: {err}"));
                    }
                }
                Task::none()
            }
            Message::ToggleManualCookiePanel => {
                self.manual_cookie_open = !self.manual_cookie_open;
                if !self.manual_cookie_open {
                    self.manual_cookie_input.clear();
                }
                Task::none()
            }
            Message::ManualCookieInputChanged(val) => {
                self.manual_cookie_input = val;
                Task::none()
            }
            Message::SaveManualCookies => {
                let res = parse_manual_cookies(&self.manual_cookie_input).and_then(|cookies| {
                    let netscape = format_netscape_cookie_file(&cookies);
                    self.session_store.save_netscape_cookies(&netscape)
                });
                self.manual_cookie_input.clear();
                match res {
                    Ok(backend) => {
                        self.manual_cookie_open = false;
                        self.auth_status = SessionStatus {
                            signed_in: true,
                            backend: Some(backend),
                        };
                        self.sync_auth_to_services();
                        self.status_message = Some(format!(
                            "Đã lưu cookie thủ công an toàn ({}).",
                            backend.label()
                        ));
                    }
                    Err(err) => {
                        self.status_message = Some(format!("Cookie không hợp lệ: {err}"));
                    }
                }
                Task::none()
            }
            Message::SignOut => {
                match self.session_store.clear_session() {
                    Ok(()) => {
                        self.auth_status = SessionStatus::default();
                        self.manual_cookie_input.clear();
                        self.manual_cookie_open = false;
                        self.sync_auth_to_services();
                        self.status_message =
                            Some("Đã đăng xuất và xóa sạch cookie khỏi máy.".to_string());
                    }
                    Err(err) => {
                        self.status_message = Some(format!("Lỗi khi đăng xuất: {err}"));
                    }
                }
                Task::none()
            }
            Message::ToggleNowPlaying => {
                self.now_playing_open = !self.now_playing_open;
                if self.window_focused {
                    self.page_anim_start = Some(Instant::now());
                    self.page_anim_opening = self.now_playing_open;
                } else {
                    self.page_anim_start = None;
                }
                if self.now_playing_open {
                    self.ensure_large_cover_loaded()
                } else {
                    Task::none()
                }
            }
            Message::CloseNowPlaying => {
                if self.now_playing_open {
                    self.now_playing_open = false;
                    if self.window_focused {
                        self.page_anim_start = Some(Instant::now());
                        self.page_anim_opening = false;
                    } else {
                        self.page_anim_start = None;
                    }
                }
                Task::none()
            }
            Message::SelectNowPlayingTab(tab) => {
                self.now_playing_tab = tab;
                Task::none()
            }
            Message::LargeCoverLoaded {
                track_id,
                url,
                cover,
            } => {
                if self.loading_large_cover_url.as_deref() == Some(url.as_str()) {
                    self.loading_large_cover_url = None;
                }
                if track_id != self.current_track_id {
                    return Task::none();
                }
                if let Some(prepared) = cover {
                    self.current_large_cover = Some(LargeCoverArt {
                        url,
                        handle: image::Handle::from_rgba(
                            prepared.width,
                            prepared.height,
                            prepared.rgba,
                        ),
                    });
                    self.start_palette_transition(prepared.palette);
                }
                Task::none()
            }
            Message::AnimationTick(now) => {
                self.settle_animations(now);
                Task::none()
            }
            Message::WindowFocusChanged(focused) => {
                self.window_focused = focused;
                if !focused {
                    // Snap any in-progress transition and stop ticks immediately when unfocused/minimized.
                    self.palette_from = self.palette_to;
                    self.palette_anim_start = None;
                    self.page_anim_start = None;
                }
                Task::none()
            }
        }
    }

    fn handle_player_event(&mut self, ev: PlayerEvent) -> Task<Message> {
        match ev {
            PlayerEvent::StateChanged(state) => {
                self.playback_state = state;
            }
            PlayerEvent::TrackStarted {
                item,
                duration_secs,
            } => {
                if let Some(ref id) = item.id {
                    self.current_track_id = Some(id.clone());
                    if let Some(found) = self.queue_tracks.iter().find(|t| &t.id.0 == id).cloned() {
                        self.apply_current_track_meta(&found);
                    } else if let Some(ref results) = self.search_results {
                        if let Some(found) = results.tracks.iter().find(|t| &t.id.0 == id).cloned()
                        {
                            self.apply_current_track_meta(&found);
                        }
                    }
                }
                if let Some(title) = item.title {
                    self.current_title = title;
                }
                if let Some(dur) = duration_secs {
                    self.duration_secs = dur;
                }
                self.position_secs = 0.0;
                self.seeking_pos = None;
                return self.ensure_large_cover_loaded();
            }
            PlayerEvent::Position {
                position_secs,
                duration_secs,
            } => {
                if self.seeking_pos.is_none() {
                    self.position_secs = position_secs;
                }
                if let Some(dur) = duration_secs {
                    self.duration_secs = dur;
                }
            }
            PlayerEvent::VolumeChanged(v) => {
                self.volume = v;
            }
            PlayerEvent::QueueChanged { current_index, .. } => {
                self.queue_index = current_index;
            }
            PlayerEvent::TrackEnded { item, reason } => {
                debug!("track ended: {reason:?}");
                if reason == EndReason::Error {
                    self.status_message = Some("Không phát được bài hát hiện tại.".to_string());
                } else if reason == EndReason::Eof
                    && self.autoplay_enabled
                    && self.repeat_mode == RepeatMode::Off
                {
                    let at_end = match (self.queue_index, self.queue_tracks.len()) {
                        (Some(idx), len) => idx + 1 >= len,
                        (None, _) => true,
                    };
                    if at_end {
                        if let Some(seed) = item
                            .and_then(|i| i.id)
                            .or_else(|| self.current_track_id.clone())
                        {
                            if self.autoplay_pending_seed.as_deref() != Some(seed.as_str()) {
                                self.autoplay_pending_seed = Some(seed.clone());
                                let source = Arc::clone(&self.source);
                                return Task::perform(
                                    async move {
                                        let id = TrackId(seed);
                                        spawn_blocking_source(move || source.get_radio_queue(&id))
                                            .await
                                    },
                                    |result| Message::RadioLoaded {
                                        auto_append: true,
                                        result,
                                    },
                                );
                            }
                        }
                    }
                }
            }
            PlayerEvent::Error(msg) => {
                self.status_message = Some(format!("Lỗi phát: {msg}"));
            }
        }
        Task::none()
    }

    fn view(&self) -> Element<'_, Message> {
        let now = Instant::now();
        let reveal = self.now_playing_reveal(now);
        if self.now_playing_open && self.page_anim_start.is_none() {
            return self.view_now_playing_overlay(now, 1.0);
        }

        let sidebar = self.view_sidebar();
        let main_pane = self.view_main_content();
        let top_area = row![sidebar, main_pane]
            .height(Length::Fill)
            .width(Length::Fill);

        let player_bar = self.view_player_bar();

        let base: Element<'_, Message> = column![top_area, horizontal_rule(1), player_bar]
            .width(Length::Fill)
            .height(Length::Fill)
            .into();

        if self.now_playing_open || reveal > 0.001 {
            stack![base, self.view_now_playing_overlay(now, reveal)]
                .width(Length::Fill)
                .height(Length::Fill)
                .into()
        } else {
            base
        }
    }

    fn view_now_playing_overlay(&self, now: Instant, reveal: f32) -> Element<'_, Message> {
        let palette = self.current_palette(now);
        let dark_mode = !matches!(self.theme_mode, ThemeMode::Light);

        let bg = Shader::new(GradientBgProgram {
            palette,
            reveal_alpha: reveal,
            dark_mode,
        })
        .width(Length::Fill)
        .height(Length::Fill);

        let subtle_text = Color::from_rgba(1.0, 1.0, 1.0, 0.76 * reveal);
        let title_color = Color::from_rgba(1.0, 1.0, 1.0, 0.98 * reveal);

        let top_bar = row![
            text("YouRust • Đang phát").size(14).color(subtle_text),
            Space::with_width(Length::Fill),
            button(text("↓ Thu gọn (Esc)").size(13).color(title_color))
                .padding([7, 14])
                .style(move |t, s| glass_pill_style(t, s, false, reveal))
                .on_press(Message::CloseNowPlaying),
        ]
        .align_y(Alignment::Center)
        .width(Length::Fill);

        let cover_size = 330.0;
        let cover_inner: Element<'_, Message> = if let Some(ref art) = self.current_large_cover {
            image(art.handle.clone())
                .width(cover_size)
                .height(cover_size)
                .content_fit(ContentFit::Cover)
                .into()
        } else if let Some(ref url) = self.current_thumb_url {
            if let Some(handle) = self.thumbnails.get(url) {
                image(handle.clone())
                    .width(cover_size)
                    .height(cover_size)
                    .content_fit(ContentFit::Cover)
                    .into()
            } else {
                now_playing_cover_placeholder(cover_size, reveal)
            }
        } else {
            now_playing_cover_placeholder(cover_size, reveal)
        };

        let cover_frame = container(cover_inner)
            .width(cover_size)
            .height(cover_size)
            .style(move |_| container::Style {
                background: Some(Background::Color(Color::from_rgba(
                    0.08,
                    0.08,
                    0.12,
                    0.35 * reveal,
                ))),
                border: Border {
                    radius: 20.0.into(),
                    width: 1.0,
                    color: Color::from_rgba(1.0, 1.0, 1.0, 0.14 * reveal),
                },
                shadow: Shadow {
                    color: Color::from_rgba(0.0, 0.0, 0.0, 0.45 * reveal),
                    offset: Vector::new(0.0, 16.0),
                    blur_radius: 36.0,
                },
                ..Default::default()
            });

        let subtitle = match self.current_album.as_deref() {
            Some(alb) if !alb.is_empty() => format!("{} — {alb}", self.current_artist),
            _ => self.current_artist.clone(),
        };

        let meta = column![
            text(self.current_title.as_str())
                .size(24)
                .color(title_color),
            text(subtitle).size(15).color(subtle_text),
        ]
        .spacing(6)
        .align_x(Alignment::Center);

        let max_dur = if self.duration_secs > 1.0 {
            self.duration_secs
        } else {
            1.0
        };
        let display_pos = self.seeking_pos.unwrap_or(self.position_secs).min(max_dur);
        let seek_row = container(
            row![
                text(format_mm_ss(display_pos)).size(12).color(subtle_text),
                slider(0.0..=max_dur, display_pos, Message::SeekChanged)
                    .on_release(Message::SeekReleased)
                    .width(Length::Fill),
                text(format_mm_ss(self.duration_secs))
                    .size(12)
                    .color(subtle_text),
            ]
            .spacing(10)
            .align_y(Alignment::Center),
        )
        .max_width(420)
        .width(Length::Fill);

        let play_label = match self.playback_state {
            PlaybackState::Playing => "Tạm dừng",
            PlaybackState::Buffering => "Đang tải...",
            PlaybackState::Paused | PlaybackState::Stopped => "Phát",
        };

        let is_liked = self
            .current_track_id
            .as_ref()
            .is_some_and(|id| self.liked_track_ids.contains(id));
        let like_label = if is_liked {
            "♥ Đã thích"
        } else {
            "♡ Thích"
        };
        let mut like_btn = button(text(like_label).size(13).color(title_color))
            .padding([8, 12])
            .style(move |t, s| glass_pill_style(t, s, is_liked, reveal));
        if self.current_track_id.is_some() {
            like_btn = like_btn.on_press(Message::ToggleLikeCurrent);
        }

        let mut radio_btn = button(text("Radio").size(13).color(title_color))
            .padding([8, 12])
            .style(move |t, s| glass_pill_style(t, s, false, reveal));
        if let Some(ref id) = self.current_track_id {
            radio_btn = radio_btn.on_press(Message::StartRadio(TrackId(id.clone())));
        }

        let repeat_label = match self.repeat_mode {
            RepeatMode::Off => "Lặp: Tắt",
            RepeatMode::All => "Lặp: Tất cả",
            RepeatMode::One => "Lặp: 1 bài",
        };
        let autoplay_label = if self.autoplay_enabled {
            "Tự phát: Bật"
        } else {
            "Tự phát: Tắt"
        };

        let transport = row![
            button(text("Trước").size(14).color(title_color))
                .padding([9, 16])
                .style(move |t, s| glass_pill_style(t, s, false, reveal))
                .on_press(Message::PreviousTrack),
            button(text(play_label).size(15).color(title_color))
                .padding([10, 24])
                .style(move |t, s| glass_pill_style(t, s, true, reveal))
                .on_press(Message::TogglePause),
            button(text("Sau").size(14).color(title_color))
                .padding([9, 16])
                .style(move |t, s| glass_pill_style(t, s, false, reveal))
                .on_press(Message::NextTrack),
        ]
        .spacing(12)
        .align_y(Alignment::Center);

        let extras = row![
            like_btn,
            radio_btn,
            button(text(repeat_label).size(12).color(title_color))
                .padding([7, 10])
                .style(move |t, s| glass_pill_style(
                    t,
                    s,
                    self.repeat_mode != RepeatMode::Off,
                    reveal
                ))
                .on_press(Message::CycleRepeatMode),
            button(text(autoplay_label).size(12).color(title_color))
                .padding([7, 10])
                .style(move |t, s| glass_pill_style(t, s, self.autoplay_enabled, reveal))
                .on_press(Message::ToggleAutoplay),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        let volume_row = container(
            row![
                text(format!("Âm lượng: {}%", self.volume))
                    .size(12)
                    .color(subtle_text),
                slider(0..=100, self.volume, Message::VolumeChanged).width(Length::Fill),
            ]
            .spacing(10)
            .align_y(Alignment::Center),
        )
        .max_width(260)
        .width(Length::Fill);

        let left_col = column![cover_frame, meta, seek_row, transport, extras, volume_row]
            .spacing(16)
            .align_x(Alignment::Center)
            .width(Length::FillPortion(5));

        let lyrics_active = self.now_playing_tab == NowPlayingTab::Lyrics;
        let queue_active = self.now_playing_tab == NowPlayingTab::UpNext;
        let tab_bar = row![
            button(text("Lời bài hát").size(14).color(title_color))
                .padding([8, 16])
                .style(move |t, s| glass_pill_style(t, s, lyrics_active, reveal))
                .on_press(Message::SelectNowPlayingTab(NowPlayingTab::Lyrics)),
            button(
                text(format!("Tiếp theo ({})", self.queue_tracks.len()))
                    .size(14)
                    .color(title_color)
            )
            .padding([8, 16])
            .style(move |t, s| glass_pill_style(t, s, queue_active, reveal))
            .on_press(Message::SelectNowPlayingTab(NowPlayingTab::UpNext)),
        ]
        .spacing(8);

        let right_body: Element<'_, Message> =
            match self.now_playing_tab {
                NowPlayingTab::Lyrics => column![
                Space::with_height(Length::Fill),
                text(self.current_title.as_str())
                    .size(22)
                    .color(title_color),
                text(self.current_artist.as_str())
                    .size(15)
                    .color(subtle_text),
                Space::with_height(12),
                text("Khung lời bài hát đồng bộ đã sẵn sàng cho nhiệm vụ T8 (LRCLIB / TTML / LRC).")
                    .size(14)
                    .color(subtle_text),
                Space::with_height(Length::Fill),
            ]
                .align_x(Alignment::Start)
                .spacing(6)
                .height(Length::Fill)
                .width(Length::Fill)
                .into(),
                NowPlayingTab::UpNext => {
                    if self.queue_tracks.is_empty() {
                        column![
                            Space::with_height(Length::Fill),
                            text("Hàng chờ đang trống. Hãy chọn bài hát để phát.")
                                .size(14)
                                .color(subtle_text),
                            Space::with_height(Length::Fill),
                        ]
                        .height(Length::Fill)
                        .into()
                    } else {
                        let mut list = column![].spacing(6);
                        for (idx, tr) in self.queue_tracks.iter().enumerate() {
                            let active = self.queue_index == Some(idx);
                            let prefix = if active { "▶ " } else { "" };
                            let dur = tr
                                .duration_secs
                                .map(|s| format_mm_ss(f64::from(s)))
                                .unwrap_or_else(|| "--:--".to_string());
                            let row_ui = row![
                                column![
                                    text(format!("{prefix}{}", tr.title))
                                        .size(14)
                                        .color(title_color),
                                    text(format_artists(tr)).size(12).color(subtle_text),
                                ]
                                .spacing(2)
                                .width(Length::Fill),
                                text(dur).size(12).color(subtle_text),
                            ]
                            .align_y(Alignment::Center);

                            list = list.push(
                                button(row_ui)
                                    .width(Length::Fill)
                                    .padding([8, 12])
                                    .style(move |t, s| glass_pill_style(t, s, active, reveal))
                                    .on_press(Message::JumpQueueIndex(idx)),
                            );
                        }
                        scrollable(list)
                            .width(Length::Fill)
                            .height(Length::Fill)
                            .into()
                    }
                }
            };

        let right_panel = container(
            column![tab_bar, horizontal_rule(1), right_body]
                .spacing(14)
                .height(Length::Fill),
        )
        .padding(22)
        .width(Length::FillPortion(5))
        .height(Length::Fill)
        .style(move |_| glass_panel_style(reveal));

        let split = row![left_col, right_panel]
            .spacing(36)
            .align_y(Alignment::Center)
            .height(Length::Fill);

        let foreground = container(
            column![top_bar, split]
                .spacing(20)
                .width(Length::Fill)
                .height(Length::Fill),
        )
        .padding([22, 34])
        .width(Length::Fill)
        .height(Length::Fill);

        stack![bg, foreground]
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    }

    fn view_sidebar(&self) -> Element<'_, Message> {
        let mut items = column![text("YouRust").size(22), Space::with_height(14)].spacing(6);

        for section in NavSection::ALL {
            let active = self.section == section && matches!(self.detail, DetailView::None);
            let label = if section == NavSection::Queue && !self.queue_tracks.is_empty() {
                format!("{} ({})", section.label(), self.queue_tracks.len())
            } else {
                section.label().to_string()
            };
            let btn = button(text(label).size(15))
                .width(Length::Fill)
                .padding([9, 12])
                .style(move |theme, status| nav_button_style(theme, status, active))
                .on_press(Message::SelectSection(section));
            items = items.push(btn);
        }

        let auth_label = if self.auth_status.signed_in {
            let backend_name = self
                .auth_status
                .backend
                .map(|b| b.label())
                .unwrap_or("An toàn");
            format!("Đã đăng nhập\n({backend_name})")
        } else {
            "Chưa đăng nhập".to_string()
        };

        let mut auth_box = column![
            horizontal_rule(1),
            Space::with_height(8),
            text("Tài khoản").size(13),
            text(auth_label).size(12),
        ]
        .spacing(6);

        if self.auth_status.signed_in {
            auth_box = auth_box.push(
                button(text("Đăng xuất").size(13))
                    .width(Length::Fill)
                    .padding([7, 10])
                    .on_press(Message::SignOut),
            );
        } else {
            let login_text = if self.auth_busy {
                "Đang đăng nhập..."
            } else {
                "Đăng nhập WebView2"
            };
            let mut login_btn = button(text(login_text).size(13))
                .width(Length::Fill)
                .padding([7, 10]);
            if !self.auth_busy {
                login_btn = login_btn.on_press(Message::StartWebViewLogin);
            }
            auth_box = auth_box.push(login_btn).push(
                button(text("Dán cookie").size(13))
                    .width(Length::Fill)
                    .padding([7, 10])
                    .on_press(Message::ToggleManualCookiePanel),
            );
        }

        let sidebar_col =
            column![items, Space::with_height(Length::Fill), auth_box].height(Length::Fill);

        container(sidebar_col)
            .width(210)
            .height(Length::Fill)
            .padding(16)
            .style(sidebar_container_style)
            .into()
    }

    fn view_main_content(&self) -> Element<'_, Message> {
        let body: Element<'_, Message> = match self.detail {
            DetailView::Album(ref album) => self.view_album_detail(album),
            DetailView::Artist(ref artist) => self.view_artist_detail(artist),
            DetailView::Playlist(ref pl) => self.view_playlist_detail(pl),
            DetailView::None => match self.section {
                NavSection::Search => self.view_search_page(),
                NavSection::ListenNow => self.view_feed_page("Nghe ngay", self.home_feed.as_ref()),
                NavSection::Browse => self.view_feed_page("Duyệt", self.explore_feed.as_ref()),
                NavSection::Library => self.view_library_page(),
                NavSection::Playlists => self.view_playlists_page(),
                NavSection::Queue => self.view_queue_page(),
            },
        };

        let content: Element<'_, Message> = if self.manual_cookie_open {
            let panel = self.view_manual_cookie_panel();
            column![panel, Space::with_height(14), body]
                .width(Length::Fill)
                .height(Length::Fill)
                .into()
        } else {
            body
        };

        container(content)
            .width(Length::Fill)
            .height(Length::Fill)
            .padding(24)
            .into()
    }

    fn view_manual_cookie_panel(&self) -> Element<'_, Message> {
        let input = text_input(
            "Dán cookie Netscape (cookies.txt) hoặc HTTP Cookie header...",
            &self.manual_cookie_input,
        )
        .on_input(Message::ManualCookieInputChanged)
        .on_submit(Message::SaveManualCookies)
        .padding(8)
        .width(Length::Fill);

        let controls = row![
            input,
            button(text("Lưu").size(13))
                .padding([8, 14])
                .on_press(Message::SaveManualCookies),
            button(text("Hủy").size(13))
                .padding([8, 14])
                .on_press(Message::ToggleManualCookiePanel),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        container(
            column![
                text("Dán cookie thủ công (dự phòng khi WebView2 bị chặn)").size(14),
                text("Cookie chỉ lưu cục bộ trong Credential Manager / DPAPI, không ghi vào log.")
                    .size(12),
                controls,
            ]
            .spacing(8),
        )
        .padding(12)
        .width(Length::Fill)
        .style(sidebar_container_style)
        .into()
    }

    fn view_search_page(&self) -> Element<'_, Message> {
        let search_input = text_input("Tìm bài hát, ca sĩ, album...", &self.search_query)
            .on_input(Message::SearchInputChanged)
            .on_submit(Message::SubmitSearch)
            .padding(10)
            .width(Length::Fill);

        let search_btn_label = if self.searching {
            "Đang tìm..."
        } else {
            "Tìm"
        };
        let mut search_btn = button(text(search_btn_label).size(14)).padding([10, 18]);
        if !self.searching {
            search_btn = search_btn.on_press(Message::SubmitSearch);
        }

        let search_bar = row![search_input, search_btn]
            .spacing(10)
            .align_y(Alignment::Center);

        let mut content = column![text("Tìm kiếm").size(26), search_bar].spacing(14);

        if let Some(ref msg) = self.status_message {
            content = content.push(text(msg.as_str()).size(13));
        }

        if let Some(ref results) = self.search_results {
            let mut list = column![].spacing(10);

            if !results.tracks.is_empty() {
                list = list.push(text("Bài hát").size(17));
                list = list.push(self.view_track_list(&results.tracks));
            }

            if !results.albums.is_empty() {
                list = list.push(text("Album").size(17));
                list = list.push(self.view_album_list(&results.albums));
            }

            if !results.artists.is_empty() {
                list = list.push(text("Nghệ sĩ").size(17));
                for artist in &results.artists {
                    let sub = artist.subscribers.as_deref().unwrap_or("");
                    let row_ui = row![
                        text(artist.name.as_str()).size(15).width(Length::Fill),
                        text(sub).size(12),
                    ]
                    .align_y(Alignment::Center);
                    list = list.push(
                        button(row_ui)
                            .width(Length::Fill)
                            .padding([8, 12])
                            .style(track_row_style)
                            .on_press(Message::OpenArtist(artist.id.clone())),
                    );
                }
            }

            content = content.push(scrollable(list).width(Length::Fill).height(Length::Fill));
        } else {
            content =
                content.push(text("Nhập tên bài hát, ca sĩ hoặc album rồi nhấn Enter.").size(14));
        }

        content.into()
    }

    fn view_feed_page<'a>(
        &'a self,
        title: &'a str,
        feed: Option<&'a HomeFeed>,
    ) -> Element<'a, Message> {
        let header = row![
            text(title).size(26).width(Length::Fill),
            button(
                text(if self.loading_page {
                    "Đang tải..."
                } else {
                    "Làm mới"
                })
                .size(13)
            )
            .padding([7, 14])
            .on_press(Message::RefreshCurrentPage),
        ]
        .align_y(Alignment::Center);

        let mut content = column![header].spacing(14);
        if let Some(ref msg) = self.status_message {
            content = content.push(text(msg.as_str()).size(13));
        }

        if let Some(feed) = feed {
            if feed.sections.is_empty() {
                content = content.push(text("Chưa có mục nào để hiển thị.").size(14));
            } else {
                let mut list = column![].spacing(16);
                for sec in &feed.sections {
                    list = list.push(text(sec.title.as_str()).size(18));
                    if !sec.tracks.is_empty() {
                        list = list.push(self.view_track_list(&sec.tracks));
                    }
                    if !sec.albums.is_empty() {
                        list = list.push(self.view_album_list(&sec.albums));
                    }
                    if !sec.playlists.is_empty() {
                        list = list.push(self.view_playlist_list(&sec.playlists));
                    }
                }
                content = content.push(scrollable(list).width(Length::Fill).height(Length::Fill));
            }
        } else if !self.loading_page {
            content = content.push(text("Đang chờ dữ liệu...").size(14));
        }

        content.into()
    }

    fn view_library_page(&self) -> Element<'_, Message> {
        let liked_active = self.library_tab == LibraryTab::Liked;
        let hist_active = self.library_tab == LibraryTab::History;

        let header = row![
            text("Thư viện").size(26).width(Length::Fill),
            button(text("Bài đã thích").size(13))
                .padding([7, 14])
                .style(move |t, s| nav_button_style(t, s, liked_active))
                .on_press(Message::SelectLibraryTab(LibraryTab::Liked)),
            button(text("Lịch sử nghe").size(13))
                .padding([7, 14])
                .style(move |t, s| nav_button_style(t, s, hist_active))
                .on_press(Message::SelectLibraryTab(LibraryTab::History)),
            button(text("Làm mới").size(13))
                .padding([7, 14])
                .on_press(Message::RefreshCurrentPage),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        let mut content = column![header].spacing(14);
        if let Some(ref msg) = self.status_message {
            content = content.push(text(msg.as_str()).size(13));
        }

        if !self.auth_status.signed_in {
            content = content.push(
                text("Hãy đăng nhập tài khoản ở góc dưới sidebar để xem Bài đã thích và Lịch sử nghe.")
                    .size(14),
            );
            return content.into();
        }

        let tracks_opt = match self.library_tab {
            LibraryTab::Liked => self.liked_playlist.as_ref().map(|p| &p.tracks),
            LibraryTab::History => self.history_tracks.as_ref(),
        };

        if let Some(tracks) = tracks_opt {
            if tracks.is_empty() {
                content = content.push(text("Danh sách trống.").size(14));
            } else {
                content = content.push(
                    scrollable(self.view_track_list(tracks))
                        .width(Length::Fill)
                        .height(Length::Fill),
                );
            }
        }

        content.into()
    }

    fn view_playlists_page(&self) -> Element<'_, Message> {
        let header = row![
            text("Playlist").size(26).width(Length::Fill),
            button(text("Làm mới").size(13))
                .padding([7, 14])
                .on_press(Message::RefreshCurrentPage),
        ]
        .align_y(Alignment::Center);

        let mut content = column![header].spacing(14);
        if let Some(ref msg) = self.status_message {
            content = content.push(text(msg.as_str()).size(13));
        }

        if !self.auth_status.signed_in {
            content = content.push(
                text("Hãy đăng nhập tài khoản ở góc dưới sidebar để xem Playlist cá nhân.")
                    .size(14),
            );
            return content.into();
        }

        if let Some(ref playlists) = self.library_playlists {
            if playlists.is_empty() {
                content = content.push(text("Chưa tìm thấy playlist nào.").size(14));
            } else {
                content = content.push(
                    scrollable(self.view_playlist_list(playlists))
                        .width(Length::Fill)
                        .height(Length::Fill),
                );
            }
        }

        content.into()
    }

    fn view_queue_page(&self) -> Element<'_, Message> {
        let repeat_label = match self.repeat_mode {
            RepeatMode::Off => "Lặp: Tắt",
            RepeatMode::All => "Lặp: Tất cả",
            RepeatMode::One => "Lặp: 1 bài",
        };
        let autoplay_label = if self.autoplay_enabled {
            "Tự phát tiếp: Bật"
        } else {
            "Tự phát tiếp: Tắt"
        };

        let header = row![
            text("Hàng chờ").size(26).width(Length::Fill),
            button(text(repeat_label).size(13))
                .padding([7, 12])
                .on_press(Message::CycleRepeatMode),
            button(text(autoplay_label).size(13))
                .padding([7, 12])
                .on_press(Message::ToggleAutoplay),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        let mut content = column![header].spacing(14);
        if self.queue_tracks.is_empty() {
            content =
                content.push(text("Hàng chờ đang trống. Chọn bài hát để bắt đầu phát.").size(14));
            return content.into();
        }

        let mut list = column![].spacing(6);
        for (idx, tr) in self.queue_tracks.iter().enumerate() {
            let active = self.queue_index == Some(idx);
            let prefix = if active { "▶ " } else { "" };
            let title = format!("{prefix}{}", tr.title);
            let dur = tr
                .duration_secs
                .map(|s| format_mm_ss(f64::from(s)))
                .unwrap_or_else(|| "--:--".to_string());
            let row_ui = row![
                column![text(title).size(14), text(format_artists(tr)).size(12)]
                    .spacing(2)
                    .width(Length::Fill),
                text(dur).size(12),
            ]
            .align_y(Alignment::Center);

            list = list.push(
                button(row_ui)
                    .width(Length::Fill)
                    .padding([8, 12])
                    .style(move |t, s| nav_button_style(t, s, active))
                    .on_press(Message::JumpQueueIndex(idx)),
            );
        }

        content = content.push(scrollable(list).width(Length::Fill).height(Length::Fill));
        content.into()
    }

    fn view_album_detail<'a>(&'a self, album: &'a AlbumDetail) -> Element<'a, Message> {
        let artists_line = if album.artists.is_empty() {
            "Nghệ sĩ chưa rõ".to_string()
        } else {
            album.artists.join(", ")
        };
        let year_note = album
            .year
            .as_deref()
            .map(|y| format!(" • {y}"))
            .unwrap_or_default();

        let header = row![
            button(text("← Quay lại").size(13))
                .padding([7, 12])
                .on_press(Message::CloseDetail),
            column![
                text(album.title.as_str()).size(22),
                text(format!("{artists_line}{year_note}")).size(13),
            ]
            .spacing(2)
            .width(Length::Fill),
            button(text("Phát album").size(13))
                .padding([8, 14])
                .on_press(Message::PlayTrackList {
                    tracks: album.tracks.clone(),
                    start_index: 0,
                }),
        ]
        .spacing(12)
        .align_y(Alignment::Center);

        column![
            header,
            scrollable(self.view_track_list(&album.tracks))
                .width(Length::Fill)
                .height(Length::Fill),
        ]
        .spacing(14)
        .into()
    }

    fn view_artist_detail<'a>(&'a self, artist: &'a ArtistDetail) -> Element<'a, Message> {
        let sub_note = artist.subscribers.as_deref().unwrap_or("");
        let header = row![
            button(text("← Quay lại").size(13))
                .padding([7, 12])
                .on_press(Message::CloseDetail),
            column![text(artist.name.as_str()).size(22), text(sub_note).size(13),]
                .spacing(2)
                .width(Length::Fill),
        ]
        .spacing(12)
        .align_y(Alignment::Center);

        let mut list = column![].spacing(12);
        if !artist.top_tracks.is_empty() {
            list = list.push(text("Bài hát nổi bật").size(17));
            list = list.push(self.view_track_list(&artist.top_tracks));
        }
        if !artist.albums.is_empty() {
            list = list.push(text("Album & Đĩa đơn").size(17));
            list = list.push(self.view_album_list(&artist.albums));
        }

        column![
            header,
            scrollable(list).width(Length::Fill).height(Length::Fill),
        ]
        .spacing(14)
        .into()
    }

    fn view_playlist_detail<'a>(&'a self, pl: &'a PlaylistDetail) -> Element<'a, Message> {
        let sub = pl.subtitle.as_deref().unwrap_or("");
        let header = row![
            button(text("← Quay lại").size(13))
                .padding([7, 12])
                .on_press(Message::CloseDetail),
            column![text(pl.title.as_str()).size(22), text(sub).size(13)]
                .spacing(2)
                .width(Length::Fill),
            button(text("Phát tất cả").size(13))
                .padding([8, 14])
                .on_press(Message::PlayTrackList {
                    tracks: pl.tracks.clone(),
                    start_index: 0,
                }),
        ]
        .spacing(12)
        .align_y(Alignment::Center);

        column![
            header,
            scrollable(self.view_track_list(&pl.tracks))
                .width(Length::Fill)
                .height(Length::Fill),
        ]
        .spacing(14)
        .into()
    }

    fn view_track_list<'a>(&'a self, tracks: &'a [TrackSummary]) -> Element<'a, Message> {
        let mut list = column![].spacing(6);
        for (idx, track) in tracks.iter().enumerate() {
            let thumb_el = self.view_track_thumb(track, 44.0);
            let artist_line = format_artists(track);
            let dur_text = track
                .duration_secs
                .map(|s| format_mm_ss(f64::from(s)))
                .unwrap_or_else(|| "--:--".to_string());

            let info_col = column![
                text(track.title.as_str()).size(14),
                text(artist_line).size(12),
            ]
            .spacing(2)
            .width(Length::Fill);

            let play_row = row![thumb_el, info_col, text(dur_text).size(12)]
                .spacing(12)
                .align_y(Alignment::Center);

            let play_btn = button(play_row)
                .width(Length::Fill)
                .padding([7, 10])
                .style(track_row_style)
                .on_press(Message::PlayTrackList {
                    tracks: tracks.to_vec(),
                    start_index: idx,
                });

            let mut actions = row![play_btn].spacing(6).align_y(Alignment::Center);

            if let Some(first_artist) = track.artist_refs.iter().find_map(|a| a.id.clone()) {
                actions = actions.push(
                    button(text("Ca sĩ").size(11))
                        .padding([6, 8])
                        .on_press(Message::OpenArtist(first_artist)),
                );
            }
            if let Some(album_id) = track.album.as_ref().and_then(|a| a.id.clone()) {
                actions = actions.push(
                    button(text("Album").size(11))
                        .padding([6, 8])
                        .on_press(Message::OpenAlbum(album_id)),
                );
            }
            actions = actions
                .push(
                    button(text("+ Chờ").size(11))
                        .padding([6, 8])
                        .on_press(Message::EnqueueTrack(track.clone())),
                )
                .push(
                    button(text("Radio").size(11))
                        .padding([6, 8])
                        .on_press(Message::StartRadio(track.id.clone())),
                );

            list = list.push(actions);
        }
        list.into()
    }

    fn view_album_list<'a>(&'a self, albums: &'a [AlbumSummary]) -> Element<'a, Message> {
        let mut list = column![].spacing(6);
        for alb in albums {
            let sub = if alb.artists.is_empty() {
                alb.year.as_deref().unwrap_or("").to_string()
            } else {
                let artists = alb.artists.join(", ");
                match alb.year.as_deref() {
                    Some(y) => format!("{artists} • {y}"),
                    None => artists,
                }
            };
            let row_ui = row![
                text(alb.title.as_str()).size(14).width(Length::Fill),
                text(sub).size(12),
            ]
            .align_y(Alignment::Center);
            list = list.push(
                button(row_ui)
                    .width(Length::Fill)
                    .padding([8, 12])
                    .style(track_row_style)
                    .on_press(Message::OpenAlbum(alb.id.clone())),
            );
        }
        list.into()
    }

    fn view_playlist_list<'a>(&'a self, playlists: &'a [PlaylistSummary]) -> Element<'a, Message> {
        let mut list = column![].spacing(6);
        for pl in playlists {
            let sub = pl.subtitle.as_deref().unwrap_or("");
            let thumb_el: Element<'_, Message> =
                if let Some(t) = select_thumbnail(&pl.thumbnails, 120) {
                    if let Some(handle) = self.thumbnails.get(&t.url) {
                        image(handle.clone()).width(42.0).height(42.0).into()
                    } else {
                        thumb_placeholder(42.0)
                    }
                } else {
                    thumb_placeholder(42.0)
                };

            let row_ui = row![
                thumb_el,
                column![text(pl.title.as_str()).size(14), text(sub).size(12)]
                    .spacing(2)
                    .width(Length::Fill),
            ]
            .spacing(12)
            .align_y(Alignment::Center);

            list = list.push(
                button(row_ui)
                    .width(Length::Fill)
                    .padding([8, 12])
                    .style(track_row_style)
                    .on_press(Message::OpenPlaylist(pl.id.clone())),
            );
        }
        list.into()
    }

    fn view_track_thumb(&self, track: &TrackSummary, size: f32) -> Element<'_, Message> {
        if let Some(t) = select_thumbnail(&track.thumbnails, 120) {
            if let Some(handle) = self.thumbnails.get(&t.url) {
                return image(handle.clone()).width(size).height(size).into();
            }
        }
        thumb_placeholder(size)
    }

    fn view_player_bar(&self) -> Element<'_, Message> {
        let thumb_el: Element<'_, Message> = if let Some(ref url) = self.current_thumb_url {
            if let Some(handle) = self.thumbnails.get(url) {
                image(handle.clone()).width(52.0).height(52.0).into()
            } else {
                thumb_placeholder(52.0)
            }
        } else {
            thumb_placeholder(52.0)
        };

        let meta_col = column![
            text(self.current_title.as_str()).size(14),
            text(self.current_artist.as_str()).size(12),
        ]
        .spacing(2)
        .width(220);

        let open_now_playing_btn = button(
            row![thumb_el, meta_col]
                .spacing(10)
                .align_y(Alignment::Center),
        )
        .padding(4)
        .style(flat_player_info_style)
        .on_press(Message::ToggleNowPlaying);

        let is_liked = self
            .current_track_id
            .as_ref()
            .is_some_and(|id| self.liked_track_ids.contains(id));
        let like_label = if is_liked { "♥" } else { "♡" };
        let mut like_btn = button(text(like_label).size(15)).padding([6, 10]);
        if self.current_track_id.is_some() {
            like_btn = like_btn.on_press(Message::ToggleLikeCurrent);
        }

        let mut radio_btn = button(text("Radio").size(12)).padding([6, 10]);
        if let Some(ref id) = self.current_track_id {
            radio_btn = radio_btn.on_press(Message::StartRadio(TrackId(id.clone())));
        }

        let np_btn = button(text("Đang phát").size(12))
            .padding([6, 10])
            .on_press(Message::ToggleNowPlaying);

        let left = row![open_now_playing_btn, like_btn, radio_btn, np_btn]
            .spacing(8)
            .align_y(Alignment::Center);

        let play_label = match self.playback_state {
            PlaybackState::Playing => "Tạm dừng",
            PlaybackState::Buffering => "Đang tải...",
            PlaybackState::Paused | PlaybackState::Stopped => "Phát",
        };

        let controls = row![
            button(text("Trước").size(13))
                .padding([6, 12])
                .on_press(Message::PreviousTrack),
            button(text(play_label).size(13))
                .padding([6, 16])
                .on_press(Message::TogglePause),
            button(text("Sau").size(13))
                .padding([6, 12])
                .on_press(Message::NextTrack),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        let max_dur = if self.duration_secs > 1.0 {
            self.duration_secs
        } else {
            1.0
        };
        let display_pos = self.seeking_pos.unwrap_or(self.position_secs).min(max_dur);
        let seek_slider = slider(0.0..=max_dur, display_pos, Message::SeekChanged)
            .on_release(Message::SeekReleased)
            .width(Length::Fill);

        let progress_row = row![
            text(format_mm_ss(display_pos)).size(12),
            seek_slider,
            text(format_mm_ss(self.duration_secs)).size(12),
        ]
        .spacing(10)
        .align_y(Alignment::Center)
        .width(Length::Fill);

        let center = column![controls, progress_row]
            .spacing(6)
            .align_x(Alignment::Center)
            .width(Length::Fill);

        let volume_row = row![
            text(format!("{}%", self.volume)).size(12),
            slider(0..=100, self.volume, Message::VolumeChanged).width(95),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        let bar = row![left, center, volume_row]
            .spacing(16)
            .align_y(Alignment::Center);

        container(bar)
            .width(Length::Fill)
            .height(84)
            .padding([10, 18])
            .style(player_bar_style)
            .into()
    }
}

fn load_auth_artifacts(
    store: &SessionStore,
    data_dir: &std::path::Path,
) -> (Option<AuthCookies>, Option<TempCookieFile>, Option<PathBuf>) {
    let Ok(Some((netscape, _backend))) = store.load_netscape_cookies() else {
        return (None, None, None);
    };
    let auth = AuthCookies::from_netscape_text(&netscape);
    let temp = TempCookieFile::create(data_dir, &netscape).ok();
    let path = temp.as_ref().map(|t| t.path().to_path_buf());
    (auth, temp, path)
}

async fn spawn_blocking_source<F, T, E>(work: F) -> Result<T, String>
where
    F: FnOnce() -> Result<T, E> + Send + 'static,
    T: Send + 'static,
    E: std::fmt::Display + Send + 'static,
{
    match tokio::task::spawn_blocking(work).await {
        Ok(Ok(val)) => Ok(val),
        Ok(Err(err)) => Err(err.to_string()),
        Err(err) => Err(format!("tác vụ nền bị gián đoạn: {err}")),
    }
}

fn collect_feed_thumb_urls(feed: &HomeFeed) -> Vec<String> {
    let mut urls = Vec::new();
    for sec in &feed.sections {
        for tr in &sec.tracks {
            if let Some(t) = select_thumbnail(&tr.thumbnails, 120) {
                urls.push(t.url.clone());
            }
        }
        for alb in &sec.albums {
            if let Some(t) = select_thumbnail(&alb.thumbnails, 120) {
                urls.push(t.url.clone());
            }
        }
        for pl in &sec.playlists {
            if let Some(t) = select_thumbnail(&pl.thumbnails, 120) {
                urls.push(t.url.clone());
            }
        }
    }
    urls
}

fn thumb_placeholder<'a>(size: f32) -> Element<'a, Message> {
    container(text("♪").size(16))
        .width(size)
        .height(size)
        .align_x(Alignment::Center)
        .align_y(Alignment::Center)
        .style(thumb_placeholder_style)
        .into()
}

#[cfg(windows)]
async fn run_webview_login_task(store: Arc<SessionStore>) -> Result<StorageBackend, String> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let spawn_res = thread::Builder::new()
        .name("yourust-webview-login".to_string())
        .spawn(move || {
            let outcome = yourust_platform::run_webview2_login(&store.webview_dir())
                .and_then(|cookies| {
                    let netscape = format_netscape_cookie_file(&cookies);
                    store.save_netscape_cookies(&netscape)
                })
                .map_err(|e| e.to_string());
            let _ = tx.send(outcome);
        });

    if let Err(err) = spawn_res {
        return Err(format!("không thể mở luồng đăng nhập: {err}"));
    }

    rx.await
        .unwrap_or_else(|_| Err("luồng đăng nhập kết thúc bất ngờ".to_string()))
}

#[cfg(not(windows))]
async fn run_webview_login_task(_store: Arc<SessionStore>) -> Result<StorageBackend, String> {
    Err("Đăng nhập WebView2 chỉ hỗ trợ trên Windows.".to_string())
}

fn track_to_queue_item(track: &TrackSummary) -> QueueItem {
    let url = format!("https://music.youtube.com/watch?v={}", track.id.0);
    QueueItem::from_url(url)
        .with_id(track.id.0.clone())
        .with_title(track.title.clone())
}

fn format_artists(track: &TrackSummary) -> String {
    if track.artists.is_empty() {
        "Nghệ sĩ chưa rõ".to_string()
    } else {
        track.artists.join(", ")
    }
}

/// Formats seconds as `MM:SS` (or `H:MM:SS` when >= 1 hour).
fn filter_window_and_escape(
    event: Event,
    _status: event::Status,
    _id: window::Id,
) -> Option<Message> {
    match event {
        Event::Window(window::Event::Focused) => Some(Message::WindowFocusChanged(true)),
        Event::Window(window::Event::Unfocused) => Some(Message::WindowFocusChanged(false)),
        Event::Keyboard(keyboard::Event::KeyPressed {
            key: keyboard::Key::Named(keyboard::key::Named::Escape),
            ..
        }) => Some(Message::CloseNowPlaying),
        _ => None,
    }
}

fn now_playing_cover_placeholder<'a>(size: f32, reveal: f32) -> Element<'a, Message> {
    container(
        text("♪")
            .size(72)
            .color(Color::from_rgba(1.0, 1.0, 1.0, 0.55 * reveal)),
    )
    .width(size)
    .height(size)
    .align_x(Alignment::Center)
    .align_y(Alignment::Center)
    .style(move |_| container::Style {
        background: Some(Background::Color(Color::from_rgba(
            1.0,
            1.0,
            1.0,
            0.07 * reveal,
        ))),
        border: Border {
            radius: 20.0.into(),
            ..Default::default()
        },
        ..Default::default()
    })
    .into()
}

fn glass_panel_style(reveal: f32) -> container::Style {
    container::Style {
        background: Some(Background::Color(Color::from_rgba(
            1.0,
            1.0,
            1.0,
            0.07 * reveal,
        ))),
        border: Border {
            radius: 18.0.into(),
            width: 1.0,
            color: Color::from_rgba(1.0, 1.0, 1.0, 0.12 * reveal),
        },
        ..Default::default()
    }
}

fn glass_pill_style(
    _theme: &Theme,
    status: button::Status,
    active: bool,
    reveal: f32,
) -> button::Style {
    let alpha = if active {
        0.24
    } else if matches!(status, button::Status::Hovered | button::Status::Pressed) {
        0.18
    } else {
        0.10
    };
    button::Style {
        background: Some(Background::Color(Color::from_rgba(
            1.0,
            1.0,
            1.0,
            alpha * reveal,
        ))),
        text_color: Color::from_rgba(1.0, 1.0, 1.0, 0.96 * reveal),
        border: Border {
            radius: 10.0.into(),
            width: 1.0,
            color: Color::from_rgba(1.0, 1.0, 1.0, if active { 0.25 } else { 0.12 } * reveal),
        },
        ..Default::default()
    }
}

fn flat_player_info_style(theme: &Theme, status: button::Status) -> button::Style {
    let palette = theme.extended_palette();
    let bg = match status {
        button::Status::Hovered | button::Status::Pressed => palette.background.strong.color,
        _ => Color::TRANSPARENT,
    };
    button::Style {
        background: Some(Background::Color(bg)),
        text_color: palette.background.base.text,
        border: Border {
            radius: 8.0.into(),
            ..Default::default()
        },
        ..Default::default()
    }
}

pub fn format_mm_ss(secs: f64) -> String {
    let total = if secs.is_finite() && secs >= 0.0 {
        secs.floor() as u64
    } else {
        0
    };
    let hours = total / 3600;
    let mins = (total % 3600) / 60;
    let rem = total % 60;
    if hours > 0 {
        format!("{hours}:{mins:02}:{rem:02}")
    } else {
        format!("{mins:02}:{rem:02}")
    }
}

fn sidebar_container_style(theme: &Theme) -> container::Style {
    let palette = theme.extended_palette();
    container::Style {
        background: Some(Background::Color(palette.background.weak.color)),
        ..Default::default()
    }
}

fn player_bar_style(theme: &Theme) -> container::Style {
    let palette = theme.extended_palette();
    container::Style {
        background: Some(Background::Color(palette.background.weak.color)),
        ..Default::default()
    }
}

fn thumb_placeholder_style(theme: &Theme) -> container::Style {
    let palette = theme.extended_palette();
    container::Style {
        background: Some(Background::Color(palette.background.strong.color)),
        border: Border {
            radius: 6.0.into(),
            ..Default::default()
        },
        ..Default::default()
    }
}

fn nav_button_style(theme: &Theme, status: button::Status, active: bool) -> button::Style {
    let palette = theme.extended_palette();
    let bg = if active {
        palette.primary.weak.color
    } else if matches!(status, button::Status::Hovered | button::Status::Pressed) {
        palette.background.strong.color
    } else {
        Color::TRANSPARENT
    };
    button::Style {
        background: Some(Background::Color(bg)),
        text_color: palette.background.base.text,
        border: Border {
            radius: 8.0.into(),
            ..Default::default()
        },
        ..Default::default()
    }
}

fn track_row_style(theme: &Theme, status: button::Status) -> button::Style {
    let palette = theme.extended_palette();
    let bg = match status {
        button::Status::Hovered | button::Status::Pressed => palette.background.weak.color,
        _ => Color::TRANSPARENT,
    };
    button::Style {
        background: Some(Background::Color(bg)),
        text_color: palette.background.base.text,
        border: Border {
            radius: 8.0.into(),
            ..Default::default()
        },
        ..Default::default()
    }
}

/// Launches the `iced` GUI application window.
pub fn run_gui(init: UiInitConfig) -> Result<(), iced::Error> {
    iced::application("YouRust", YouRustApp::update, YouRustApp::view)
        .subscription(YouRustApp::subscription)
        .theme(YouRustApp::theme)
        .window_size((1160.0, 760.0))
        .run_with(move || YouRustApp::new(init))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_mm_ss_and_hours() {
        assert_eq!(format_mm_ss(0.0), "00:00");
        assert_eq!(format_mm_ss(65.4), "01:05");
        assert_eq!(format_mm_ss(3725.0), "1:02:05");
        assert_eq!(format_mm_ss(-3.0), "00:00");
    }

    #[test]
    fn animation_flags_settle_and_stop_on_unfocus() {
        let tmp_dir = PathBuf::from("target").join("test-tmp").join("ui-t7-unit");
        let (mut app, _) = YouRustApp::new(UiInitConfig {
            app_config: AppConfig::default(),
            cache_dir: tmp_dir.join("cache"),
            data_dir: tmp_dir.join("data"),
            yt_dlp_path: None,
            autoplay_url: None,
            start_in_now_playing: false,
        });

        assert!(!app.has_active_animation());
        assert_eq!(app.now_playing_reveal(Instant::now()), 0.0);

        let _ = app.update(Message::ToggleNowPlaying);
        assert!(app.now_playing_open);
        assert!(app.has_active_animation());

        let start = app.page_anim_start.expect("opening animation started");
        app.settle_animations(start + Duration::from_millis(300));
        assert!(!app.has_active_animation());
        assert!((app.now_playing_reveal(Instant::now()) - 1.0).abs() < 1e-4);

        let target_palette = DynamicPalette {
            primary: crate::artwork::RgbColor::new(0.45, 0.22, 0.28),
            secondary: crate::artwork::RgbColor::new(0.18, 0.35, 0.48),
            tertiary: crate::artwork::RgbColor::new(0.12, 0.14, 0.20),
        };
        app.start_palette_transition(target_palette);
        assert!(app.has_active_animation());

        let _ = app.update(Message::WindowFocusChanged(false));
        assert!(!app.window_focused);
        assert!(!app.has_active_animation());
        assert_eq!(app.current_palette(Instant::now()), target_palette);
    }
}
