//! Lightweight Apple Music-inspired desktop UI built with `iced` (`wgpu` + `tokio`).

use crate::artwork::{
    artwork_candidate_urls, extract_palette_from_rgba, load_current_cover, make_vinyl_disc_rgba,
    prepare_thumbnail, video_artwork_url, DynamicPalette, PreparedCover, PreparedThumbnail,
};
use crate::config::{AppConfig, AppTheme, SurfaceStyle, ThemeMode, UiFont};
use crate::icons::{icon, IconKind, IconTone};
use crate::integration::{build_discord_activity, DiscordWorker};
use crate::now_playing_bg::GradientBgProgram;
use crate::now_playing_view::{
    baked_cover_glow, lyric_anchor, lyric_row_id, track_lyric_scroll, visible_queue_rows,
    LyricBlurCache,
};
use crate::stream_backend::build_fast_resolve_backend;
use crate::theme_glass::{
    accent_color, app_backdrop_style, apple_segmented_pill_style, apple_transport_icon_btn_style,
    avatar_circle_btn_style, better_lyrics_menu_item_style, better_lyrics_menu_style,
    bottom_player_bar_style, command_palette_card_style, command_trigger_btn_style,
    dynamic_hero_style, empty_state_card_style, eyebrow_badge_style, frameless_shelf_card_style,
    glass_action_pill_style, glass_hero_style, glass_overlay_pill_style, glass_placeholder_style,
    glass_scrollable_style, glass_search_input_style, glass_slider_style,
    glass_track_row_style_striped, hairline_divider_color, icon_circle_accent_btn_style,
    mood_chip_btn_style, muted_text_color, now_playing_top_btn_style, segmented_tray_style,
    set_active_app_theme, set_active_surface_style, settings_card_style, settings_nav_btn_style,
    shell_avatar_style, shell_backdrop_style, shell_control_style, shell_overlay_style,
    shell_play_style, shell_progress_style, shell_search_style, shell_volume_style,
    skeleton_block_style, slim_seek_slider_style, theme_preview_card_style, top_nav_bar_style,
    visualizer_bar_style, SHELL,
};
use iced::futures::SinkExt;
use iced::widget::scrollable::{AbsoluteOffset, Direction, Scrollbar};
use iced::widget::{
    button, column, container, image, mouse_area, progress_bar, rich_text, row, scrollable, slider,
    span, stack, text as iced_text, text_input, tooltip, Shader, Space,
};
use iced::{
    clipboard, event, keyboard, mouse, window, Alignment, Background, Border, Color, ContentFit,
    Element, Event, Length, Point, Shadow, Size, Subscription, Task, Theme, Vector,
};
use log::{debug, info, warn};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use yourust_lyrics::{
    populate_transliterations, LyricEffectPreset, LyricFormat, LyricLayers, LyricLine, LyricWord,
    LyricsDocument, LyricsError, LyricsService, PlainLyricsProvider, TrackQuery,
};
use yourust_platform::{
    format_netscape_cookie_file, parse_manual_cookies, MediaMetadata, MediaStatus, SessionStatus,
    SessionStore, StorageBackend, SystemEvent, SystemIntegration, SystemIntegrationConfig,
    TempCookieFile,
};
use yourust_player::{
    extract_youtube_video_id, EndReason, MediaMode, PlaybackState, PlayerConfig, PlayerEvent,
    PlayerHandle, QueueEdit, QueueItem, RepeatMode,
};
use yourust_source::{
    select_thumbnail, AlbumDetail, AlbumId, AlbumSummary, ArtistDetail, ArtistId, ArtistSummary,
    AuthCookies, HomeFeed, LikeStatus, MusicSource, PlaylistDetail, PlaylistId, PlaylistSummary,
    SearchResults, Thumbnail, TrackId, TrackSummary, WinHttpTransport, YtmClient,
};

const MAX_THUMBS_PER_BATCH: usize = 24;
const MAX_MEM_THUMBNAILS: usize = 72;
const THUMB_TARGET_PX: u32 = 200;
const THUMB_FETCH_PX: u32 = 544;
const LARGE_COVER_MAX_PX: u32 = 960;
const LARGE_COVER_FETCH_PX: u32 = 1080;
const PAGE_TRANSITION_SECS: f32 = 0.30;
const SECTION_TRANSITION_SECS: f32 = 0.28;
const PLAY_PULSE_SECS: f32 = 0.26;
const ACTIVE_LINE_ANIM_SECS: f32 = 0.40;
const MAX_LOCAL_POS_INTERP_SECS: f64 = 0.75;
const MAIN_WINDOW_SIZE: (f32, f32) = (1180.0, 780.0);
const MINI_WINDOW_SIZE: (f32, f32) = (580.0, 270.0);

static ACTIVE_UI_FONT: AtomicU8 = AtomicU8::new(0);

fn set_active_ui_font(font: UiFont) {
    ACTIVE_UI_FONT.store(font.to_u8(), Ordering::Relaxed);
}

fn active_ui_font() -> UiFont {
    UiFont::from_u8(ACTIVE_UI_FONT.load(Ordering::Relaxed))
}

/// Forces modern font selection + advanced shaping with Windows system font fallback across every text widget
/// so CJK, Korean, Vietnamese diacritics, and non-focused lyric lines never render as tofu boxes (`□`).
fn text<'a>(content: impl iced_text::IntoFragment<'a>) -> iced_text::Text<'a> {
    iced_text(content)
        .font(active_ui_font().iced_font(iced::font::Weight::Normal))
        .shaping(iced_text::Shaping::Advanced)
}

fn text_semibold<'a>(content: impl iced_text::IntoFragment<'a>) -> iced_text::Text<'a> {
    iced_text(content)
        .font(active_ui_font().iced_font(iced::font::Weight::Semibold))
        .shaping(iced_text::Shaping::Advanced)
}

fn text_bold<'a>(content: impl iced_text::IntoFragment<'a>) -> iced_text::Text<'a> {
    iced_text(content)
        .font(active_ui_font().iced_font(iced::font::Weight::Bold))
        .shaping(iced_text::Shaping::Advanced)
}

/// Navigation items in the left sidebar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NavSection {
    #[default]
    ListenNow,
    Browse,
    Search,
    Library,
    Playlists,
    Settings,
}

impl NavSection {
    const DISCOVER: [Self; 2] = [Self::ListenNow, Self::Browse];
    const LIBRARY: [Self; 2] = [Self::Library, Self::Playlists];

    fn icon_kind(self) -> IconKind {
        match self {
            Self::ListenNow => IconKind::ListenNow,
            Self::Browse => IconKind::Browse,
            Self::Search => IconKind::Search,
            Self::Library => IconKind::Library,
            Self::Playlists => IconKind::Playlists,
            Self::Settings => IconKind::Settings,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::ListenNow => "Trang chủ",
            Self::Browse => "Khám phá",
            Self::Search => "Tìm kiếm",
            Self::Library => "Thư viện",
            Self::Playlists => "Playlist",
            Self::Settings => "Cài đặt",
        }
    }
}

/// Active category tab inside the dedicated Settings page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SettingsTab {
    #[default]
    Account,
    Appearance,
    Playback,
    Lyrics,
    System,
}

impl SettingsTab {
    const ALL: [Self; 5] = [
        Self::Account,
        Self::Appearance,
        Self::Playback,
        Self::Lyrics,
        Self::System,
    ];

    const fn label(self) -> &'static str {
        match self {
            Self::Account => "Tài khoản",
            Self::Appearance => "Giao diện & Theme",
            Self::Playback => "Phát nhạc",
            Self::Lyrics => "Lời bài hát",
            Self::System => "Hệ thống & Thông tin",
        }
    }

    const fn icon_kind(self) -> IconKind {
        match self {
            Self::Account => IconKind::Person,
            Self::Appearance => IconKind::Sparkles,
            Self::Playback => IconKind::Volume,
            Self::Lyrics => IconKind::Lyrics,
            Self::System => IconKind::Settings,
        }
    }

    const fn subtitle(self) -> &'static str {
        match self {
            Self::Account => "Đăng nhập tài khoản YouTube Music để đồng bộ thư viện và playlist",
            Self::Appearance => "Chọn 7 bộ theme, hiệu ứng kính mờ, sóng nhạc và phông chữ",
            Self::Playback => "Cấu hình âm thanh, Music Video, phát liên tục và lặp lại",
            Self::Lyrics => "Tùy chỉnh nguồn lời karaoke, hiệu ứng chuyển động và lớp hiển thị",
            Self::System => "Khay hệ thống, SMTC, phím tắt nhanh và thông tin ứng dụng",
        }
    }
}

const HOME_MOODS: [(&str, Option<&str>); 10] = [
    ("Tất cả", None),
    ("Năng lượng", Some("Energize music")),
    ("Tập luyện", Some("Workout music")),
    ("Thư giãn", Some("Relax chill music")),
    ("Tập trung", Some("Focus study music")),
    ("Vui vẻ", Some("Feel good music")),
    ("Lãng mạn", Some("Romance love songs")),
    ("Tiệc tùng", Some("Party hits")),
    ("Buồn", Some("Sad songs")),
    ("Ngủ ngon", Some("Sleep ambient music")),
];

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

/// Individual lyric display layer toggled in the Now Playing UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LyricLayerKind {
    Original,
    Translit,
    Translation,
}

#[derive(Debug, Clone)]
struct LargeCoverArt {
    url: String,
    handle: image::Handle,
    vinyl_handle: Option<image::Handle>,
}

/// Actions dispatched by the `Ctrl+K` quick command palette.
#[derive(Debug, Clone)]
pub enum CommandAction {
    Section(NavSection),
    SettingsTab(SettingsTab),
    Theme(AppTheme),
    ToggleThemeMode,
    ToggleNowPlaying,
    TogglePause,
    NextTrack,
    PrevTrack,
    ToggleVisualizer,
    ToggleArtworkOnly,
    ToggleMiniPlayer,
    Search(String),
}

/// Optional drill-down detail page overlaid in the main pane.
#[derive(Debug, Clone)]
enum DetailView {
    None,
    Album(AlbumDetail),
    Artist(ArtistDetail),
    Playlist(PlaylistDetail),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ShellRoute {
    Section(NavSection),
    NowPlaying,
    Album(AlbumId),
    Artist(ArtistId),
    Playlist(PlaylistId),
}

#[derive(Debug, Clone, Copy)]
pub enum WindowControl {
    Drag,
    Minimize,
    Maximize,
    Close,
    Resize(u32),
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
    pub demo_lyrics: bool,
    /// Enables SMTC / tray / global hotkeys / Discord (per `AppConfig.platform`).
    pub system_integration: bool,
    /// Starts hidden in the tray (only if the tray icon is active).
    pub start_in_tray: bool,
    /// Starts immediately in Mini player mode (ignored when `start_in_tray` is true).
    pub start_in_mini: bool,
    /// Optional automated graceful exit timeout (used for verification).
    pub exit_after_secs: Option<u64>,
}

#[derive(Debug, Clone)]
struct TrackContextMenu {
    track: TrackSummary,
    context_tracks: Vec<TrackSummary>,
    track_index: usize,
    use_up_next_radio: bool,
    position: Point,
}

/// UI and background messages processed by [`YouRustApp`].
#[derive(Debug, Clone)]
pub enum Message {
    NavigateHistory(bool),
    WindowControl(WindowControl),
    EnforceWindowMinimum(Size),
    PlayerProgressHovered(bool),
    ToggleMute,
    ScrollVolume(mouse::ScrollDelta),
    SelectSection(NavSection),
    SelectSettingsTab(SettingsTab),
    OpenSettingsTab(SettingsTab),
    SelectHomeMood(Option<&'static str>),
    CloseDetail,
    RefreshCurrentPage,
    SelectLibraryTab(LibraryTab),
    SearchInputChanged(String),
    DebouncedSearchFired {
        seq: u64,
        query: String,
    },
    SubmitSearch,
    SearchFinished {
        seq: u64,
        prefetch_limit: usize,
        result: Result<SearchResults, String>,
    },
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
        autoplay_request: Option<u64>,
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
        thumb: Option<PreparedThumbnail>,
    },
    PlayTrackList {
        tracks: Vec<TrackSummary>,
        start_index: usize,
    },
    PlayTrackWithUpNext(TrackSummary),
    UpNextLoaded {
        seq: u64,
        seed_id: String,
        result: Result<Vec<TrackSummary>, String>,
    },
    EnqueueTrack(TrackSummary),
    PlayNextTrack(TrackSummary),
    ToggleLikeTrack(TrackSummary),
    CopyTrackLink(TrackId),
    OpenTrackContextMenu {
        tracks: Vec<TrackSummary>,
        index: usize,
        use_up_next_radio: bool,
    },
    CloseTrackContextMenu,
    EscapePressed,
    JumpQueueIndex(usize),
    QueueViewport(scrollable::Viewport),
    QueueHover(usize, bool),
    QueueRowClicked(usize),
    StartQueueDrag(usize),
    FinishQueueDrag(bool),
    RemoveQueueRow(usize),
    ClearQueue,
    OpenQueueTrackContext(usize),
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
    ToggleRightDrawer,
    LargeCoverLoaded {
        track_id: Option<String>,
        url: String,
        cover: Option<PreparedCover>,
    },
    AnimationTick(Instant),
    WindowFocusChanged(bool),
    WindowMinimized,
    LyricsLoaded {
        track_id: Option<String>,
        query: TrackQuery,
        result: Result<Option<LyricsDocument>, String>,
    },
    AdjustLyricOffset(i64),
    ResetLyricOffset,
    SeekToLyricLine(u64),
    LyricViewport {
        viewport: scrollable::Viewport,
        manual: bool,
    },
    LyricAnchorResolved {
        index: usize,
        target: Option<f32>,
    },
    LyricResumeTimer,
    ResumeLyricScroll,
    ChangeLyricFontSize(i8),
    RetryLyrics,
    ToggleUnofficialLyricsProviders,
    ToggleLyricsSettingsPopup,
    CloseLyricsSettingsPopup,
    ToggleLyricsProviderMenu,
    CloseLyricsProviderMenu,
    CycleLyricsProvider(i8),
    SelectLyricsProvider(Option<String>),
    SetLyricEffectPreset(LyricEffectPreset),
    CycleLyricLayersQuick,
    ToggleLyricLayer(LyricLayerKind),
    SetUiFont(UiFont),
    CycleUiFont,
    SetThemeMode(ThemeMode),
    ToggleThemeMode,
    SetSurfaceStyle(SurfaceStyle),
    SetAppTheme(AppTheme),
    ToggleVisualizer,
    ToggleArtworkOnly,
    OpenCommandPalette,
    CloseCommandPalette,
    CommandPaletteInputChanged(String),
    CommandPaletteExecute(CommandAction),
    CommandPaletteSubmit,
    SystemEventReceived(SystemEvent),
    WindowCloseRequested(window::Id),
    MainWindowResolved(Option<window::Id>),
    ToggleMiniPlayer,
    SetMediaMode(MediaMode),
    ToggleMediaMode,
    CounterpartResolved {
        source_id: String,
        video_id: Option<String>,
        via: Option<String>,
    },
    AutoExit,
    NoOp,
}

struct YouRustApp {
    section: NavSection,
    settings_tab: SettingsTab,
    selected_home_mood: Option<&'static str>,
    detail: DetailView,
    library_tab: LibraryTab,
    theme_mode: ThemeMode,
    surface_style: SurfaceStyle,
    app_theme: AppTheme,
    ui_font: UiFont,
    visualizer_enabled: bool,
    artwork_only_mode: bool,
    vinyl_angle_rad: f32,
    command_palette_open: bool,
    command_palette_query: String,
    command_palette_input_id: text_input::Id,
    app_config: AppConfig,
    config_path: PathBuf,
    search_query: String,
    search_request_seq: u64,
    searching: bool,
    loading_page: bool,
    search_results: Option<SearchResults>,
    track_context_menu: Option<TrackContextMenu>,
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
    media_mode: MediaMode,
    counterpart_cache: HashMap<String, Option<String>>,
    resolving_counterpart_for: Option<String>,
    queue_tracks: Vec<TrackSummary>,
    queue_viewport: Option<scrollable::Viewport>,
    queue_hovered: Option<usize>,
    queue_drag: Option<usize>,
    queue_click: Option<(usize, Instant)>,
    queue_clear_pending: bool,
    queue_index: Option<usize>,
    shuffled_indices: Option<Vec<usize>>,
    repeat_mode: RepeatMode,
    player_progress_hovered: bool,
    last_audible_volume: u8,
    shell_history: Vec<ShellRoute>,
    shell_history_index: usize,
    autoplay_enabled: bool,
    autoplay_request_serial: u64,
    autoplay_pending_request: Option<u64>,
    up_next_request_seq: u64,
    up_next_seed_id: Option<String>,
    up_next_loading: bool,
    current_track_id: Option<String>,
    current_title: String,
    current_artist: String,
    current_album: Option<String>,
    current_thumb_url: Option<String>,
    dock_cover: Option<image::Handle>,
    current_large_cover_url: Option<String>,
    current_cover_thumbnails: Vec<Thumbnail>,
    current_cover_album: Option<AlbumId>,
    current_large_cover: Option<LargeCoverArt>,
    cover_glow: Option<image::Handle>,
    cover_reveal_started: Option<Instant>,
    loading_large_cover_url: Option<String>,
    now_playing_open: bool,
    now_playing_tab: NowPlayingTab,
    right_drawer_open: bool,
    palette_from: DynamicPalette,
    palette_to: DynamicPalette,
    palette_anim_start: Option<Instant>,
    page_anim_start: Option<Instant>,
    page_anim_opening: bool,
    section_anim_start: Option<Instant>,
    drawer_anim_start: Option<Instant>,
    play_pulse_start: Option<Instant>,
    favorite_pulse_start: Option<Instant>,
    eq_phase_secs: f32,
    window_focused: bool,
    window_minimized: bool,
    battery_saver: bool,
    reduced_motion: bool,
    effect_preset: LyricEffectPreset,
    lyric_layers: LyricLayers,
    shader_elapsed_secs: f32,
    last_anim_tick: Option<Instant>,
    lyrics_service: Arc<LyricsService>,
    unofficial_lyrics_enabled: bool,
    lyrics_settings_open: bool,
    lyrics_provider_menu_open: bool,
    preferred_lyrics_provider: Option<String>,
    current_lyrics: Option<LyricsDocument>,
    lyrics_query: Option<TrackQuery>,
    lyrics_loading: bool,
    lyrics_status: Option<String>,
    lyrics_scroll_id: scrollable::Id,
    last_active_lyric_line: Option<usize>,
    prev_active_lyric_line: Option<usize>,
    active_line_anim_start: Option<Instant>,
    lyrics_scroll_current_y: f32,
    lyrics_scroll_from_y: f32,
    lyrics_scroll_target_y: f32,
    lyrics_scroll_anim_start: Option<Instant>,
    lyrics_viewport: Option<scrollable::Viewport>,
    lyrics_manual_until: Option<Instant>,
    lyric_blur: RefCell<LyricBlurCache>,
    demo_lyrics_mode: bool,
    position_secs: f64,
    position_updated_at: Instant,
    duration_secs: f64,
    seeking_pos: Option<f64>,
    volume: u8,
    system: Option<SystemIntegration>,
    system_rx: Arc<Mutex<Option<std::sync::mpsc::Receiver<SystemEvent>>>>,
    discord: Option<DiscordWorker>,
    main_window_id: Option<window::Id>,
    window_hidden: bool,
    mini_mode: bool,
    close_to_tray: bool,
    start_in_tray: bool,
    start_in_mini: bool,
    last_media_meta: Option<MediaMetadata>,
    last_media_status: Option<MediaStatus>,
    last_discord_key: Option<(String, bool)>,
}

impl YouRustApp {
    fn new(init: UiInitConfig) -> (Self, Task<Message>) {
        let lyrics_cache_dir = init.cache_dir.join("lyrics");
        let player_cache_dir = init.cache_dir.clone();
        let source = Arc::new(YtmClient::new(init.cache_dir));
        let unofficial_lyrics_enabled = init.app_config.lyrics.enable_unofficial_providers;
        let source_for_lyrics = Arc::clone(&source);
        let ytm_plain = PlainLyricsProvider::new("ytm", move |q: &TrackQuery| {
            let Some(ref id) = q.track_id else {
                return Ok(None);
            };
            source_for_lyrics
                .get_track_lyrics(&TrackId(id.clone()))
                .map_err(|e| LyricsError::Http(e.to_string()))
        });
        let lyrics_service = Arc::new(LyricsService::with_default_providers_and_plain(
            lyrics_cache_dir,
            unofficial_lyrics_enabled,
            Some(Box::new(ytm_plain)),
        ));
        lyrics_service.set_custom_provider_config(init.app_config.lyrics.custom.clone());
        let session_store = Arc::new(SessionStore::new(&init.data_dir));
        let (auth_status, (loaded_auth, temp_cookie, initial_cookie_path)) =
            if cfg!(test) || init.demo_lyrics {
                (SessionStatus::default(), (None, None, None))
            } else {
                (
                    session_store.status(),
                    load_auth_artifacts(&session_store, &init.data_dir),
                )
            };
        source.set_auth_cookies(loaded_auth);

        let player_cfg = PlayerConfig {
            initial_volume: init.app_config.playback.volume,
            yt_dlp_path: init.yt_dlp_path,
            js_runtime: init.app_config.playback.js_runtime.clone(),
            cookie_file: initial_cookie_path,
            audio_device_null: false,
            audio_only: false,
            initial_audio_device: None,
            cache_dir: Some(player_cache_dir),
            enable_prefetch: true,
            high_quality: true,
        };

        let (player, rx, init_status) = match PlayerHandle::spawn_with_backend(
            player_cfg.clone(),
            build_fast_resolve_backend(&player_cfg),
        ) {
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

        let now = Instant::now();
        let (current_lyrics, current_title, current_artist, duration_secs) = if init.demo_lyrics {
            (
                Some(build_demo_word_synced_lyrics()),
                "Demo Word-Synced Lyrics".to_string(),
                "YouRust Offline Benchmark".to_string(),
                45.0,
            )
        } else {
            (
                None,
                "Chưa phát bài nào".to_string(),
                "YouRust".to_string(),
                0.0,
            )
        };

        let ui_font = init.app_config.general.font;
        set_active_ui_font(ui_font);
        let surface_style = init.app_config.general.surface_style;
        set_active_surface_style(surface_style);
        let app_theme = init.app_config.general.app_theme;
        set_active_app_theme(app_theme);
        let visualizer_enabled = init.app_config.general.visualizer_enabled;

        let mut app = Self {
            section: NavSection::ListenNow,
            settings_tab: SettingsTab::Account,
            selected_home_mood: None,
            detail: DetailView::None,
            library_tab: LibraryTab::Liked,
            theme_mode: init.app_config.general.theme,
            surface_style,
            app_theme,
            ui_font,
            visualizer_enabled,
            artwork_only_mode: false,
            vinyl_angle_rad: 0.0,
            command_palette_open: false,
            command_palette_query: String::new(),
            command_palette_input_id: text_input::Id::new("command-palette-input"),
            app_config: init.app_config.clone(),
            config_path: init.data_dir.join("config.toml"),
            search_query: String::new(),
            search_request_seq: 0,
            searching: false,
            loading_page: false,
            search_results: None,
            track_context_menu: None,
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
            media_mode: MediaMode::Audio,
            counterpart_cache: HashMap::new(),
            resolving_counterpart_for: None,
            queue_tracks: Vec::new(),
            queue_viewport: None,
            queue_hovered: None,
            queue_drag: None,
            queue_click: None,
            queue_clear_pending: false,
            queue_index: None,
            shuffled_indices: None,
            repeat_mode: init.app_config.playback.order.into(),
            player_progress_hovered: false,
            last_audible_volume: if init.app_config.playback.volume == 0 {
                crate::config::PlaybackConfig::default().volume
            } else {
                init.app_config.playback.volume
            },
            shell_history: vec![if init.start_in_now_playing {
                ShellRoute::NowPlaying
            } else {
                ShellRoute::Section(NavSection::ListenNow)
            }],
            shell_history_index: 0,
            autoplay_enabled: true,
            autoplay_request_serial: 0,
            autoplay_pending_request: None,
            up_next_request_seq: 0,
            up_next_seed_id: None,
            up_next_loading: false,
            current_track_id: None,
            current_title,
            current_artist,
            current_album: None,
            current_thumb_url: None,
            dock_cover: None,
            current_large_cover_url: None,
            current_cover_thumbnails: Vec::new(),
            current_cover_album: None,
            current_large_cover: None,
            cover_glow: None,
            cover_reveal_started: None,
            loading_large_cover_url: None,
            now_playing_open: init.start_in_now_playing,
            now_playing_tab: NowPlayingTab::Lyrics,
            right_drawer_open: true,
            palette_from: DynamicPalette::default_dark(),
            palette_to: DynamicPalette::default_dark(),
            palette_anim_start: None,
            page_anim_start: None,
            page_anim_opening: false,
            section_anim_start: None,
            drawer_anim_start: None,
            play_pulse_start: None,
            favorite_pulse_start: None,
            eq_phase_secs: 0.0,
            window_focused: true,
            window_minimized: false,
            battery_saver: is_battery_saver_active(),
            reduced_motion: is_windows_reduced_motion(),
            effect_preset: init.app_config.lyrics.effect_preset,
            lyric_layers: init.app_config.lyrics.layers,
            shader_elapsed_secs: 0.0,
            last_anim_tick: None,
            lyrics_service,
            unofficial_lyrics_enabled,
            lyrics_settings_open: false,
            lyrics_provider_menu_open: false,
            preferred_lyrics_provider: None,
            current_lyrics,
            lyrics_query: None,
            lyrics_loading: false,
            lyrics_status: None,
            lyrics_scroll_id: scrollable::Id::new("now-playing-lyrics-scroll"),
            last_active_lyric_line: None,
            prev_active_lyric_line: None,
            active_line_anim_start: None,
            lyrics_scroll_current_y: 0.0,
            lyrics_scroll_from_y: 0.0,
            lyrics_scroll_target_y: 0.0,
            lyrics_scroll_anim_start: None,
            lyrics_viewport: None,
            lyrics_manual_until: None,
            lyric_blur: RefCell::default(),
            demo_lyrics_mode: init.demo_lyrics,
            position_secs: 0.0,
            position_updated_at: now,
            duration_secs,
            seeking_pos: None,
            volume: init.app_config.playback.volume,
            system: None,
            system_rx: Arc::new(Mutex::new(None)),
            discord: None,
            main_window_id: None,
            window_hidden: false,
            mini_mode: false,
            close_to_tray: init.app_config.platform.close_to_tray,
            start_in_tray: init.start_in_tray,
            start_in_mini: init.start_in_mini,
            last_media_meta: None,
            last_media_status: None,
            last_discord_key: None,
        };

        if let Some(player) = &app.player {
            let _ = player.set_repeat(app.repeat_mode);
        }

        if init.system_integration {
            app.start_system_integrations(&init.app_config);
        }

        if let Some(url) = init.autoplay_url {
            if let Some(ref player) = app.player {
                let mut item = QueueItem::from_url(url.clone());
                if !app.demo_lyrics_mode {
                    item.id = extract_youtube_video_id(&url);
                }
                if let Err(err) = player.set_queue(vec![item], 0) {
                    app.status_message = Some(format!("Không thể phát URL khởi động: {err}"));
                } else if !app.demo_lyrics_mode {
                    app.current_title = "Đang tải...".to_string();
                    app.current_artist = url;
                }
            }
        }

        let mut init_tasks = vec![window::get_oldest().map(Message::MainWindowResolved)];
        if init.system_integration
            && !init.demo_lyrics
            && !init.start_in_now_playing
            && init.exit_after_secs.is_none()
        {
            init_tasks.push(app.load_section_if_needed(false));
        }
        if let Some(secs) = init.exit_after_secs {
            init_tasks.push(Task::perform(
                tokio::time::sleep(Duration::from_secs(secs)),
                |()| Message::AutoExit,
            ));
        }
        (app, Task::batch(init_tasks))
    }

    fn start_system_integrations(&mut self, cfg: &AppConfig) {
        let p = &cfg.platform;
        if p.smtc || p.tray || p.global_hotkeys {
            let (tx, rx) = std::sync::mpsc::channel::<SystemEvent>();
            match SystemIntegration::start(
                SystemIntegrationConfig {
                    smtc: p.smtc,
                    tray: p.tray,
                    global_hotkeys: p.global_hotkeys,
                },
                tx,
            ) {
                Ok(sys) => {
                    let st = sys.status();
                    info!(
                        "system integration started: smtc={}, tray={}, hotkeys={:?}, errors={:?}",
                        st.smtc_active, st.tray_active, st.hotkeys_registered, st.errors
                    );
                    if !st.errors.is_empty() {
                        let note = format!("Tích hợp hệ thống: {}", st.errors.join("; "));
                        warn!("{note}");
                        self.status_message = Some(note);
                    }
                    if let Ok(mut slot) = self.system_rx.lock() {
                        *slot = Some(rx);
                    }
                    self.system = Some(sys);
                }
                Err(err) => {
                    warn!("system integration unavailable: {err}");
                    self.status_message = Some(format!("Không bật được tích hợp hệ thống: {err}"));
                }
            }
        }
        if p.discord_rpc && !p.discord_client_id.is_empty() {
            self.discord = DiscordWorker::spawn(p.discord_client_id.clone());
        }
    }

    fn tray_active(&self) -> bool {
        self.system
            .as_ref()
            .is_some_and(SystemIntegration::tray_active)
    }

    fn shutdown_integrations(&mut self) {
        if let Some(mut sys) = self.system.take() {
            sys.shutdown();
        }
        self.discord = None;
    }

    fn sync_system_media(&mut self) {
        let status = match self.playback_state {
            PlaybackState::Playing => MediaStatus::Playing,
            PlaybackState::Paused | PlaybackState::Buffering => MediaStatus::Paused,
            PlaybackState::Stopped => MediaStatus::Stopped,
        };
        let has_track = self.current_track_id.is_some() || self.demo_lyrics_mode;
        if let Some(ref sys) = self.system {
            if has_track {
                let meta = MediaMetadata {
                    title: self.current_title.clone(),
                    artist: self.current_artist.clone(),
                    album: self.current_album.clone(),
                    thumbnail_url: self
                        .current_large_cover_url
                        .clone()
                        .or_else(|| self.current_thumb_url.clone()),
                };
                if self.last_media_meta.as_ref() != Some(&meta) {
                    sys.update_metadata(meta.clone());
                    self.last_media_meta = Some(meta);
                }
            }
            if self.last_media_status != Some(status) {
                sys.update_status(status);
                self.last_media_status = Some(status);
            }
        }
        if let Some(ref discord) = self.discord {
            let playing = status == MediaStatus::Playing;
            let key = (
                format!("{}|{}", self.current_title, self.current_artist),
                playing,
            );
            if self.last_discord_key.as_ref() != Some(&key) {
                let activity = (has_track && status != MediaStatus::Stopped).then(|| {
                    build_discord_activity(
                        &self.current_title,
                        &self.current_artist,
                        playing,
                        self.position_secs,
                        self.duration_secs,
                    )
                });
                discord.update(activity);
                self.last_discord_key = Some(key);
            }
        }
    }

    fn show_main_window(&mut self) -> Task<Message> {
        self.window_hidden = false;
        let mut tasks = Vec::new();
        if let Some(id) = self.main_window_id {
            tasks.push(window::change_mode(id, window::Mode::Windowed));
            tasks.push(window::gain_focus(id));
        }
        if self.now_playing_open {
            tasks.push(self.ensure_large_cover_loaded());
        }
        Task::batch(tasks)
    }

    fn hide_to_tray(&mut self) -> Task<Message> {
        self.window_hidden = true;
        self.pause_all_animations();
        // Release decoded artwork buffers while hidden in the tray to lower idle memory.
        self.current_large_cover = None;
        self.cover_glow = None;
        self.lyric_blur.get_mut().clear();
        self.loading_large_cover_url = None;
        let keep_thumb = self.current_thumb_url.clone();
        self.thumbnails
            .retain(|k, _| keep_thumb.as_deref() == Some(k.as_str()));
        match self.main_window_id {
            Some(id) => window::change_mode(id, window::Mode::Hidden),
            None => Task::none(),
        }
    }

    fn set_mini_mode(&mut self, mini: bool) -> Task<Message> {
        self.mini_mode = mini;
        if mini {
            self.pause_all_animations();
        }
        let Some(id) = self.main_window_id else {
            return Task::none();
        };
        let (w, h, level) = if mini {
            (
                MINI_WINDOW_SIZE.0,
                MINI_WINDOW_SIZE.1,
                window::Level::AlwaysOnTop,
            )
        } else {
            (
                MAIN_WINDOW_SIZE.0,
                MAIN_WINDOW_SIZE.1,
                window::Level::Normal,
            )
        };
        let mut tasks = vec![
            window::resize(id, Size::new(w, h)),
            window::change_level(id, level),
        ];
        if self.window_hidden {
            tasks.push(self.show_main_window());
        }
        if mini {
            tasks.push(self.ensure_large_cover_loaded());
            tasks.push(self.ensure_lyrics_loaded());
        }
        Task::batch(tasks)
    }

    fn shutdown_resources(&mut self) {
        self.shutdown_integrations();
        if let Some(mut player) = self.player.take() {
            player.shutdown();
        }
        self.active_temp_cookie = None;
    }

    fn quit_app(&mut self) -> Task<Message> {
        self.shutdown_resources();
        iced::exit()
    }

    fn handle_system_event(&mut self, ev: SystemEvent) -> Task<Message> {
        match ev {
            SystemEvent::TogglePlayPause => self.update(Message::TogglePause),
            SystemEvent::Play => {
                if self.playback_state == PlaybackState::Playing {
                    Task::none()
                } else {
                    self.update(Message::TogglePause)
                }
            }
            SystemEvent::Pause => {
                if self.playback_state == PlaybackState::Playing {
                    self.update(Message::TogglePause)
                } else {
                    Task::none()
                }
            }
            SystemEvent::Next => self.update(Message::NextTrack),
            SystemEvent::Previous => self.update(Message::PreviousTrack),
            SystemEvent::ShowWindow => {
                if self.mini_mode && !self.window_hidden {
                    self.set_mini_mode(false)
                } else {
                    self.show_main_window()
                }
            }
            SystemEvent::ToggleMiniPlayer => {
                let next = !self.mini_mode;
                self.set_mini_mode(next)
            }
            SystemEvent::Quit => self.quit_app(),
        }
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
        let close_sub = window::close_requests().map(Message::WindowCloseRequested);
        let mut subs = vec![player_sub, events_sub, close_sub];
        if self.queue_drag.is_some() {
            subs.push(event::listen_with(|event, _, _| match event {
                Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                    Some(Message::FinishQueueDrag(true))
                }
                Event::Mouse(mouse::Event::CursorLeft)
                | Event::Window(window::Event::Unfocused) => Some(Message::FinishQueueDrag(false)),
                _ => None,
            }));
        }
        if self.system.is_some() {
            let sys_slot = Arc::clone(&self.system_rx);
            subs.push(Subscription::run_with_id(
                "system-events",
                iced::stream::channel(16, move |mut output| async move {
                    let maybe_rx = match sys_slot.lock() {
                        Ok(mut guard) => guard.take(),
                        Err(poisoned) => poisoned.into_inner().take(),
                    };
                    let Some(std_rx) = maybe_rx else {
                        std::future::pending::<()>().await;
                        return;
                    };
                    let (async_tx, mut async_rx) = tokio::sync::mpsc::unbounded_channel();
                    thread::Builder::new()
                        .name("yourust-sys-ev-bridge".to_string())
                        .spawn(move || {
                            while let Ok(ev) = std_rx.recv() {
                                if async_tx.send(ev).is_err() {
                                    break;
                                }
                            }
                        })
                        .ok();
                    while let Some(ev) = async_rx.recv().await {
                        if output.send(Message::SystemEventReceived(ev)).await.is_err() {
                            break;
                        }
                    }
                }),
            ));
        }
        if self.has_active_animation() {
            let interval_ms = if self.is_full_live_animating() {
                33
            } else if self.is_micro_animating() {
                16
            } else {
                66
            };
            subs.push(
                iced::time::every(Duration::from_millis(interval_ms)).map(Message::AnimationTick),
            );
        }
        Subscription::batch(subs)
    }

    fn is_window_visible_and_active(&self) -> bool {
        self.window_focused && !self.window_minimized && !self.window_hidden && !self.mini_mode
    }

    fn effective_effect_preset(&self) -> LyricEffectPreset {
        effective_preset_with_motion(self.effect_preset, self.battery_saver, self.reduced_motion)
    }

    fn is_full_live_animating(&self) -> bool {
        self.is_window_visible_and_active()
            && self.now_playing_open
            && self.playback_state == PlaybackState::Playing
            && self.effective_effect_preset() == LyricEffectPreset::Full
    }

    fn is_eq_animating(&self) -> bool {
        self.is_window_visible_and_active()
            && !self.now_playing_open
            && self.playback_state == PlaybackState::Playing
            && self.effective_effect_preset() != LyricEffectPreset::Off
    }

    fn is_micro_animating(&self) -> bool {
        self.palette_anim_start.is_some()
            || self.page_anim_start.is_some()
            || self.section_anim_start.is_some()
            || self.drawer_anim_start.is_some()
            || self.play_pulse_start.is_some()
            || self.favorite_pulse_start.is_some()
            || self.lyrics_scroll_anim_start.is_some()
            || self.cover_reveal_started.is_some()
            || self.active_line_anim_start.is_some()
    }

    fn has_fast_animation(&self) -> bool {
        self.is_micro_animating() || self.is_full_live_animating()
    }

    fn has_active_animation(&self) -> bool {
        self.is_window_visible_and_active() && (self.has_fast_animation() || self.is_eq_animating())
    }

    fn current_display_position_secs(&self, now: Instant) -> f64 {
        if let Some(seek) = self.seeking_pos {
            return seek;
        }
        let base = if self.playback_state == PlaybackState::Playing {
            let delta = now
                .saturating_duration_since(self.position_updated_at)
                .as_secs_f64()
                .min(MAX_LOCAL_POS_INTERP_SECS);
            self.position_secs + delta
        } else {
            self.position_secs
        };
        if self.duration_secs > 0.0 {
            base.min(self.duration_secs)
        } else {
            base.max(0.0)
        }
    }

    fn current_palette(&self, now: Instant) -> DynamicPalette {
        match self.palette_anim_start {
            Some(start) => {
                let raw = (now.saturating_duration_since(start).as_secs_f32()
                    / Duration::from_millis(SHELL.motion.duration_ms.background_crossfade)
                        .as_secs_f32())
                .clamp(0.0, 1.0);
                let t = ease_out_quint(raw);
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
                let eased = ease_out_quint(raw);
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

    fn right_drawer_width(&self, now: Instant) -> f32 {
        let full_width = SHELL.layout.queue_panel_width;
        match self.drawer_anim_start {
            Some(start) => {
                let raw = (now.saturating_duration_since(start).as_secs_f32()
                    / Duration::from_millis(SHELL.motion.duration_ms.page).as_secs_f32())
                .clamp(0.0, 1.0);
                let eased = ease_out_quint(raw);
                if self.right_drawer_open {
                    full_width * eased
                } else {
                    full_width * (1.0 - eased)
                }
            }
            None => {
                if self.right_drawer_open {
                    full_width
                } else {
                    0.0
                }
            }
        }
    }

    fn drawer_available(&self) -> bool {
        load_window_size().width >= SHELL.size.queue_panel.auto_close_below_window_width
    }

    fn queue_order(&self) -> Option<&[usize]> {
        self.shuffled_indices
            .as_deref()
            .filter(|order| order.len() == self.queue_tracks.len())
    }

    fn queue_index_at(&self, position: usize) -> Option<usize> {
        (position < self.queue_tracks.len())
            .then(|| self.queue_order().map_or(position, |order| order[position]))
    }

    fn edit_queue(&mut self, edit: QueueEdit) {
        let Some(player) = &self.player else { return };
        if self.queue_clear_pending {
            return;
        }
        if let Err(error) = player.edit_queue(edit) {
            self.status_message = Some(format!("Không sửa được hàng chờ: {error}"));
            return;
        }
        match edit {
            QueueEdit::Move { from, to }
                if from < self.queue_tracks.len() && to < self.queue_tracks.len() =>
            {
                if self.queue_order().is_some() {
                    if let Some(order) = &mut self.shuffled_indices {
                        if let (Some(source), Some(destination)) = (
                            order.iter().position(|&index| index == from),
                            order.iter().position(|&index| index == to),
                        ) {
                            order.remove(source);
                            order.insert(destination, from);
                        }
                    }
                } else if self.repeat_mode != RepeatMode::Shuffle {
                    let track = self.queue_tracks.remove(from);
                    self.queue_tracks.insert(to, track);
                    self.queue_index = self
                        .queue_index
                        .map(|index| QueueEdit::index_after_move(index, from, to));
                }
            }
            QueueEdit::Remove(index) if index < self.queue_tracks.len() => {
                self.queue_tracks.remove(index);
                self.queue_index = self.queue_index.and_then(|current| {
                    (current != index).then_some(current - usize::from(current > index))
                });
                if let Some(order) = &mut self.shuffled_indices {
                    order.retain(|&item| item != index);
                    for item in order {
                        *item -= usize::from(*item > index);
                    }
                }
            }
            QueueEdit::KeepCurrent => {
                self.queue_clear_pending = true;
                self.autoplay_pending_request = None;
                self.up_next_request_seq = self.up_next_request_seq.wrapping_add(1);
                self.up_next_seed_id = None;
                self.up_next_loading = false;
            }
            _ => {}
        }
        self.queue_click = None;
        self.queue_hovered = None;
    }

    fn sidebar_collapsed(&self) -> bool {
        load_window_size().width < SHELL.size.sidebar.collapse_below_window_width
    }

    fn sidebar_width(&self) -> f32 {
        if self.sidebar_collapsed() {
            SHELL.layout.sidebar_collapsed_width
        } else {
            SHELL.layout.sidebar_width
        }
    }

    fn start_palette_transition(&mut self, next: DynamicPalette) {
        if next == self.palette_to {
            return;
        }
        let now = Instant::now();
        if self.is_window_visible_and_active()
            && self.effective_effect_preset() != LyricEffectPreset::Off
        {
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
        if self.cover_reveal_started.is_some_and(|start| {
            now.saturating_duration_since(start)
                >= Duration::from_millis(SHELL.motion.duration_ms.standard)
        }) {
            self.cover_reveal_started = None;
        }
        if self.favorite_pulse_start.is_some_and(|start| {
            now.saturating_duration_since(start)
                >= Duration::from_millis(SHELL.motion.duration_ms.micro)
        }) {
            self.favorite_pulse_start = None;
        }
        if let Some(start) = self.palette_anim_start {
            if now.saturating_duration_since(start)
                >= Duration::from_millis(SHELL.motion.duration_ms.background_crossfade)
            {
                self.palette_from = self.palette_to;
                self.palette_anim_start = None;
            }
        }
        if let Some(start) = self.page_anim_start {
            if now.saturating_duration_since(start).as_secs_f32() >= PAGE_TRANSITION_SECS {
                self.page_anim_start = None;
            }
        }
        if let Some(start) = self.lyrics_scroll_anim_start {
            let raw = now.saturating_duration_since(start).as_secs_f32()
                / Duration::from_millis(SHELL.motion.duration_ms.lyric_line).as_secs_f32();
            if raw >= 1.0 {
                self.lyrics_scroll_current_y = self.lyrics_scroll_target_y;
                self.lyrics_scroll_anim_start = None;
            } else {
                let eased = ease_out_expo(raw);
                self.lyrics_scroll_current_y = self.lyrics_scroll_from_y
                    + (self.lyrics_scroll_target_y - self.lyrics_scroll_from_y) * eased;
            }
        }
        if let Some(start) = self.active_line_anim_start {
            if now.saturating_duration_since(start).as_secs_f32() >= ACTIVE_LINE_ANIM_SECS {
                self.active_line_anim_start = None;
            }
        }
        if let Some(start) = self.section_anim_start {
            if now.saturating_duration_since(start).as_secs_f32() >= SECTION_TRANSITION_SECS {
                self.section_anim_start = None;
            }
        }
        if let Some(start) = self.drawer_anim_start {
            if now.saturating_duration_since(start)
                >= Duration::from_millis(SHELL.motion.duration_ms.page)
            {
                self.drawer_anim_start = None;
            }
        }
        if let Some(start) = self.play_pulse_start {
            if now.saturating_duration_since(start).as_secs_f32() >= PLAY_PULSE_SECS {
                self.play_pulse_start = None;
            }
        }
    }

    fn trigger_section_transition(&mut self) {
        if self.is_window_visible_and_active()
            && self.effective_effect_preset() != LyricEffectPreset::Off
        {
            self.section_anim_start = Some(Instant::now());
        } else {
            self.section_anim_start = None;
        }
    }

    fn trigger_play_pulse(&mut self) {
        if self.is_window_visible_and_active()
            && self.effective_effect_preset() != LyricEffectPreset::Off
        {
            self.play_pulse_start = Some(Instant::now());
        } else {
            self.play_pulse_start = None;
        }
    }

    fn pause_all_animations(&mut self) {
        self.last_anim_tick = None;
        self.palette_from = self.palette_to;
        self.palette_anim_start = None;
        self.page_anim_start = None;
        self.section_anim_start = None;
        self.drawer_anim_start = None;
        self.play_pulse_start = None;
        self.favorite_pulse_start = None;
        self.prev_active_lyric_line = None;
        self.active_line_anim_start = None;
        self.lyrics_scroll_anim_start = None;
        self.cover_reveal_started = None;
    }

    fn ensure_large_cover_loaded(&mut self) -> Task<Message> {
        if self.window_hidden || (!self.now_playing_open && !self.mini_mode) {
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
        let Some(track_id) = self.current_track_id.clone() else {
            return Task::none();
        };
        let thumbnails = self.current_cover_thumbnails.clone();
        let album = self.current_cover_album.clone();
        let source = Arc::clone(&self.source);
        self.loading_large_cover_url = Some(url.clone());

        Task::perform(
            async move {
                let track = TrackId(track_id.clone());
                let cover = tokio::task::spawn_blocking(move || {
                    load_current_cover(
                        &*source,
                        &track,
                        album.as_ref(),
                        &thumbnails,
                        LARGE_COVER_MAX_PX,
                    )
                })
                .await
                .ok()
                .flatten();
                (Some(track_id), url, cover)
            },
            |(track_id, url, cover)| Message::LargeCoverLoaded {
                track_id,
                url,
                cover,
            },
        )
    }

    fn current_track_query(&self) -> TrackQuery {
        let duration_secs = if self.duration_secs.is_finite() && self.duration_secs > 1.0 {
            Some(self.duration_secs.round() as u32)
        } else {
            None
        };
        TrackQuery {
            title: self.current_title.clone(),
            artist: self.current_artist.clone(),
            album: self.current_album.clone(),
            duration_secs,
            track_id: self.current_track_id.clone(),
        }
    }

    fn ensure_lyrics_loaded(&mut self) -> Task<Message> {
        if (!self.now_playing_open && !self.mini_mode) || self.current_track_id.is_none() {
            return Task::none();
        }
        let query = self.current_track_query();
        if self.lyrics_query.as_ref() == Some(&query) {
            return Task::none();
        }

        let track_id = self.current_track_id.clone();
        let lyrics_service = Arc::clone(&self.lyrics_service);
        let preferred_provider = self.preferred_lyrics_provider.clone();
        self.lyrics_query = Some(query.clone());
        self.lyrics_loading = true;
        self.lyrics_status = Some(match preferred_provider.as_deref() {
            Some(p) => format!("Đang tải lời từ {}...", lyrics_provider_label(Some(p))),
            None => "Đang tìm lời bài hát...".to_string(),
        });

        Task::perform(
            async move {
                let q_clone = query.clone();
                let res =
                    tokio::task::spawn_blocking(move || match preferred_provider.as_deref() {
                        Some(name) => lyrics_service
                            .fetch_from_provider(&q_clone, name)
                            .map_err(|e| e.to_string()),
                        None => lyrics_service.fetch(&q_clone).map_err(|e| e.to_string()),
                    })
                    .await
                    .unwrap_or_else(|e| Err(format!("tác vụ tải lời bị gián đoạn: {e}")));
                (track_id, query, res)
            },
            |(track_id, query, result)| Message::LyricsLoaded {
                track_id,
                query,
                result,
            },
        )
    }

    fn snap_lyrics_if_changed(&mut self, position_secs: f64) -> Task<Message> {
        if !self.now_playing_open || self.now_playing_tab != NowPlayingTab::Lyrics {
            return Task::none();
        }
        let Some(ref doc) = self.current_lyrics else {
            return Task::none();
        };
        if doc.format == LyricFormat::Plain || doc.lines.is_empty() {
            return Task::none();
        }
        let pos_ms = if position_secs.is_finite() && position_secs > 0.0 {
            (position_secs * 1000.0).round() as u64
        } else {
            0
        };
        let active = doc.active_line_index(pos_ms);
        if active == self.last_active_lyric_line {
            return Task::none();
        }
        self.prev_active_lyric_line = self.last_active_lyric_line;
        self.last_active_lyric_line = active;
        self.active_line_anim_start = None;
        self.request_lyric_anchor()
    }

    fn request_lyric_anchor(&self) -> Task<Message> {
        if !self.now_playing_open || self.lyrics_manual_until.is_some() || self.window_hidden {
            return Task::none();
        }
        let Some(index) = self.last_active_lyric_line else {
            return Task::none();
        };
        lyric_anchor(self.lyrics_scroll_id.clone(), index)
            .map(move |target| Message::LyricAnchorResolved { index, target })
    }

    fn scroll_lyrics_to(&self, y: f32) -> Task<Message> {
        scrollable::scroll_to(self.lyrics_scroll_id.clone(), AbsoluteOffset { x: 0.0, y })
    }

    fn resume_lyric_scroll(&mut self) -> Task<Message> {
        self.lyrics_manual_until = None;
        self.request_lyric_anchor()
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
        let mut items = Vec::new();
        for track in tracks.iter().take(MAX_THUMBS_PER_BATCH) {
            if let Some(cands) = select_sharp_thumb_candidates(&track.thumbnails, THUMB_FETCH_PX) {
                items.push(cands);
            }
        }
        self.schedule_thumbnail_candidates(items)
    }

    fn schedule_thumbnail_candidates(
        &mut self,
        items: Vec<(String, Vec<String>)>,
    ) -> Task<Message> {
        if self.thumbnails.len() > MAX_MEM_THUMBNAILS {
            let keep = self.current_thumb_url.clone();
            self.thumbnails
                .retain(|k, _| keep.as_deref() == Some(k.as_str()));
        }

        let mut tasks = Vec::new();
        for (cache_key_url, candidates) in items.into_iter().take(MAX_THUMBS_PER_BATCH) {
            if !self.thumbnails.contains_key(&cache_key_url)
                && self.loading_thumbs.insert(cache_key_url.clone())
            {
                let source = Arc::clone(&self.source);
                tasks.push(Task::perform(
                    async move {
                        let prepared = tokio::task::spawn_blocking(move || {
                            for candidate in candidates {
                                if let Ok(raw) = source.fetch_cover_art(&candidate) {
                                    if let Some(thumb) =
                                        prepare_thumbnail(&raw, THUMB_TARGET_PX, 0.08)
                                    {
                                        return Some(thumb);
                                    }
                                }
                            }
                            None
                        })
                        .await
                        .ok()
                        .flatten();
                        (cache_key_url, prepared)
                    },
                    |(url, thumb)| Message::ThumbnailLoaded { url, thumb },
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
        let selected_thumb_cands = {
            let selected = &tracks[idx];
            self.apply_current_track_meta(selected);
            select_sharp_thumb_candidates(&selected.thumbnails, THUMB_FETCH_PX)
        };

        let queue_items: Vec<QueueItem> = tracks.iter().map(track_to_queue_item).collect();
        self.queue_tracks = tracks;
        self.queue_clear_pending = false;
        self.queue_viewport = None;
        self.queue_hovered = None;
        self.queue_drag = None;
        self.queue_click = None;
        self.queue_index = Some(idx);
        self.shuffled_indices = None;
        self.autoplay_pending_request = None;
        self.up_next_request_seq = self.up_next_request_seq.wrapping_add(1);
        self.up_next_seed_id = None;
        self.up_next_loading = false;

        if let Some(ref player) = self.player {
            if let Err(err) = player.set_queue(queue_items, idx) {
                self.status_message = Some(format!("Lỗi phát nhạc: {err}"));
            }
        } else {
            self.status_message = Some("Bộ phát nhạc chưa sẵn sàng.".to_string());
        }

        let thumb_task = if let Some(cands) = selected_thumb_cands {
            self.schedule_thumbnail_candidates(vec![cands])
        } else {
            Task::none()
        };
        let large_task = self.ensure_large_cover_loaded();
        let lyrics_task = self.ensure_lyrics_loaded();
        Task::batch([thumb_task, large_task, lyrics_task])
    }

    fn prefetch_featured_tracks(&self, tracks: &[TrackSummary], limit: usize) {
        if self.demo_lyrics_mode || limit == 0 {
            return;
        }
        let Some(ref player) = self.player else {
            return;
        };
        let mut urls = Vec::with_capacity(limit);
        for track in tracks {
            let url = track_watch_url(&track.id.0);
            if !urls.contains(&url) {
                urls.push(url);
                if urls.len() >= limit {
                    break;
                }
            }
        }
        if !urls.is_empty() {
            let _ = player.prefetch_urls(urls);
        }
    }

    fn prefetch_feed_tracks(&self, feed: &HomeFeed, limit: usize) {
        if self.demo_lyrics_mode || limit == 0 {
            return;
        }
        let Some(ref player) = self.player else {
            return;
        };
        let mut urls = Vec::with_capacity(limit);
        for section in &feed.sections {
            for track in &section.tracks {
                let url = track_watch_url(&track.id.0);
                if !urls.contains(&url) {
                    urls.push(url);
                    if urls.len() >= limit {
                        let _ = player.prefetch_urls(urls);
                        return;
                    }
                }
            }
        }
        if !urls.is_empty() {
            let _ = player.prefetch_urls(urls);
        }
    }

    fn apply_current_track_meta(&mut self, track: &TrackSummary) {
        let track_changed = self.current_track_id.as_deref() != Some(track.id.0.as_str());
        self.current_track_id = Some(track.id.0.clone());
        self.current_title = track.title.clone();
        self.current_artist = format_artists(track);
        self.current_album = track.album.as_ref().map(|a| a.title.clone());
        self.current_thumb_url =
            select_sharp_thumb_candidates(&track.thumbnails, THUMB_FETCH_PX).map(|(k, _)| k);

        if track_changed {
            self.autoplay_pending_request = None;
            self.favorite_pulse_start = None;
            self.lyrics_viewport = None;
            self.lyrics_manual_until = None;
            self.lyrics_scroll_anim_start = None;
            self.lyrics_scroll_current_y = 0.0;
            self.lyric_blur.get_mut().clear();
            self.current_lyrics = None;
            self.lyrics_query = None;
            self.lyrics_loading = false;
            self.lyrics_status = None;
            self.last_active_lyric_line = None;
            self.prev_active_lyric_line = None;
            self.active_line_anim_start = None;
        }
        let upgraded = select_sharp_thumb_candidates(&track.thumbnails, LARGE_COVER_FETCH_PX)
            .map(|(key, _)| key)
            .or_else(|| video_artwork_url(&track.id));
        self.current_cover_thumbnails.clone_from(&track.thumbnails);
        self.current_cover_album = track.album.as_ref().and_then(|album| album.id.clone());
        if track_changed || upgraded != self.current_large_cover_url {
            // Release previous track's large cover immediately to avoid retaining unused RGBA memory.
            self.current_large_cover = None;
            self.cover_glow = None;
            self.cover_reveal_started = None;
            self.loading_large_cover_url = None;
            self.current_large_cover_url = upgraded;
            if self.current_large_cover_url.is_none() {
                self.start_palette_transition(DynamicPalette::default_dark());
            }
        }
        if track_changed {
            self.refresh_dock_cover();
        }

        self.position_secs = 0.0;
        self.duration_secs = track.duration_secs.map(f64::from).unwrap_or(0.0);
        self.seeking_pos = None;
        self.sync_system_media();
    }

    fn close_now_playing_immediate(&mut self) {
        self.now_playing_open = false;
        self.lyrics_settings_open = false;
        self.lyrics_provider_menu_open = false;
        self.page_anim_start = None;
    }

    fn refresh_dock_cover(&mut self) {
        self.dock_cover = None;
        let Some(image::Handle::Rgba {
            width,
            height,
            pixels,
            ..
        }) = self
            .current_thumb_url
            .as_ref()
            .and_then(|url| self.thumbnails.get(url))
        else {
            return;
        };
        let side = width.min(height);
        let edge = ((*side as f32 / SHELL.layout.shell.cover_zoom) as u32).max(1);
        let (x, y) = ((*width - edge) / 2, (*height - edge) / 2);
        let mut square = Vec::with_capacity((edge * edge * 4) as usize);
        for row in y..y + edge {
            let start = ((row * width + x) * 4) as usize;
            square.extend_from_slice(&pixels[start..start + (edge * 4) as usize]);
        }
        let palette = extract_palette_from_rgba(edge, edge, &square);
        self.dock_cover = Some(image::Handle::from_rgba(edge, edge, square));
        if self.current_large_cover.is_none() {
            self.start_palette_transition(palette);
        }
    }

    fn detail_route(&self) -> ShellRoute {
        match &self.detail {
            DetailView::None => ShellRoute::Section(self.section),
            DetailView::Album(album) => ShellRoute::Album(album.id.clone()),
            DetailView::Artist(artist) => ShellRoute::Artist(artist.id.clone()),
            DetailView::Playlist(playlist) => ShellRoute::Playlist(playlist.id.clone()),
        }
    }

    fn record_shell_route(&mut self, route: ShellRoute) {
        const MAX_HISTORY: usize = 32;
        if self.shell_history.get(self.shell_history_index) == Some(&route) {
            return;
        }
        self.shell_history.truncate(self.shell_history_index + 1);
        self.shell_history.push(route);
        if self.shell_history.len() > MAX_HISTORY {
            self.shell_history.remove(0);
        }
        self.shell_history_index = self.shell_history.len() - 1;
    }

    fn open_shell_route(&mut self, route: ShellRoute) -> Task<Message> {
        let message = match route {
            ShellRoute::Section(section) => Message::SelectSection(section),
            ShellRoute::Album(id) => Message::OpenAlbum(id),
            ShellRoute::Artist(id) => Message::OpenArtist(id),
            ShellRoute::Playlist(id) => Message::OpenPlaylist(id),
            ShellRoute::NowPlaying if !self.now_playing_open => Message::ToggleNowPlaying,
            ShellRoute::NowPlaying => return Task::none(),
        };
        self.update(message)
    }

    fn save_app_config(&self) {
        if let Err(err) = self.app_config.save_to_path(&self.config_path) {
            warn!("failed to save preference to config.toml: {err}");
        }
    }

    fn apply_ui_font(&mut self, font: UiFont) {
        self.ui_font = font;
        self.app_config.general.font = font;
        set_active_ui_font(font);
        self.save_app_config();
    }

    fn apply_theme_mode(&mut self, mode: ThemeMode) {
        self.theme_mode = mode;
        self.app_config.general.theme = mode;
        self.save_app_config();
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::NavigateHistory(forward) => {
                let next = if forward {
                    (self.shell_history_index + 1 < self.shell_history.len())
                        .then_some(self.shell_history_index + 1)
                } else {
                    self.shell_history_index.checked_sub(1)
                };
                if let Some(next) = next {
                    self.shell_history_index = next;
                    return self.open_shell_route(self.shell_history[next].clone());
                }
                Task::none()
            }
            Message::WindowControl(control) => {
                let Some(id) = self.main_window_id else {
                    return Task::none();
                };
                match control {
                    WindowControl::Drag => window::drag(id),
                    WindowControl::Minimize => {
                        self.window_minimized = true;
                        self.pause_all_animations();
                        window::minimize(id, true)
                    }
                    WindowControl::Maximize => window::toggle_maximize(id),
                    WindowControl::Close => self.update(Message::WindowCloseRequested(id)),
                    WindowControl::Resize(edge) => resize_native_window(id, edge),
                }
            }
            Message::EnforceWindowMinimum(size) => {
                if !self.mini_mode {
                    if let Some(id) = self.main_window_id {
                        let min = SHELL.size.window_min();
                        return window::resize(
                            id,
                            Size::new(size.width.max(min.width), size.height.max(min.height)),
                        );
                    }
                }
                Task::none()
            }
            Message::PlayerProgressHovered(hovered) => {
                self.player_progress_hovered = hovered;
                Task::none()
            }
            Message::ToggleMute => self.update(Message::VolumeChanged(if self.volume == 0 {
                self.last_audible_volume
            } else {
                0
            })),
            Message::ScrollVolume(delta) => {
                let dy = match delta {
                    mouse::ScrollDelta::Lines { y, .. } | mouse::ScrollDelta::Pixels { y, .. } => y,
                };
                let step = (dy.signum() * 4.0) as i16;
                self.update(Message::VolumeChanged(
                    (i16::from(self.volume) + step).clamp(0, 100) as u8,
                ))
            }
            Message::SelectSection(section) => {
                self.record_shell_route(ShellRoute::Section(section));
                if self.now_playing_open
                    || self.section != section
                    || !matches!(self.detail, DetailView::None)
                {
                    self.trigger_section_transition();
                }
                self.close_now_playing_immediate();
                self.section = section;
                if section != NavSection::Search {
                    self.selected_home_mood = None;
                }
                self.detail = DetailView::None;
                self.track_context_menu = None;
                self.load_section_if_needed(false)
            }
            Message::SelectSettingsTab(tab) => {
                self.settings_tab = tab;
                self.track_context_menu = None;
                Task::none()
            }
            Message::OpenSettingsTab(tab) => {
                self.settings_tab = tab;
                self.update(Message::SelectSection(NavSection::Settings))
            }
            Message::SelectHomeMood(mood) => {
                self.selected_home_mood = mood;
                self.track_context_menu = None;
                match mood {
                    None => {
                        self.record_shell_route(ShellRoute::Section(NavSection::ListenNow));
                        self.close_now_playing_immediate();
                        self.section = NavSection::ListenNow;
                        self.detail = DetailView::None;
                        self.load_section_if_needed(false)
                    }
                    Some(query) => {
                        self.search_query = query.to_string();
                        self.search_request_seq = self.search_request_seq.wrapping_add(1);
                        let seq = self.search_request_seq;
                        self.launch_search(query.to_string(), seq, 6)
                    }
                }
            }
            Message::CloseDetail => {
                self.record_shell_route(ShellRoute::Section(self.section));
                self.detail = DetailView::None;
                self.track_context_menu = None;
                self.trigger_section_transition();
                Task::none()
            }
            Message::RefreshCurrentPage => {
                if self.now_playing_open {
                    return self.update(Message::RetryLyrics);
                }
                match self.detail_route() {
                    ShellRoute::Section(NavSection::Search) => self.update(Message::SubmitSearch),
                    ShellRoute::Section(_) => self.load_section_if_needed(true),
                    route => self.open_shell_route(route),
                }
            }
            Message::SelectLibraryTab(tab) => {
                self.record_shell_route(ShellRoute::Section(NavSection::Library));
                self.close_now_playing_immediate();
                self.section = NavSection::Library;
                self.detail = DetailView::None;
                self.library_tab = tab;
                self.load_section_if_needed(false)
            }
            Message::SearchInputChanged(val) => {
                self.search_query = val;
                self.track_context_menu = None;
                self.search_request_seq = self.search_request_seq.wrapping_add(1);
                let trimmed = self.search_query.trim().to_string();
                if trimmed.is_empty() {
                    self.searching = false;
                    self.search_results = None;
                    return Task::none();
                }
                if trimmed.chars().count() < 2 {
                    return Task::none();
                }
                let seq = self.search_request_seq;
                self.record_shell_route(ShellRoute::Section(NavSection::Search));
                self.close_now_playing_immediate();
                self.section = NavSection::Search;
                self.detail = DetailView::None;
                Task::perform(
                    async move {
                        tokio::time::sleep(Duration::from_millis(380)).await;
                        (seq, trimmed)
                    },
                    |(seq, query)| Message::DebouncedSearchFired { seq, query },
                )
            }
            Message::DebouncedSearchFired { seq, query } => {
                if seq != self.search_request_seq || self.search_query.trim() != query {
                    return Task::none();
                }
                self.launch_search(query, seq, 2)
            }
            Message::SubmitSearch => {
                let query = self.search_query.trim().to_string();
                if query.is_empty() {
                    return Task::none();
                }
                self.close_now_playing_immediate();
                self.search_request_seq = self.search_request_seq.wrapping_add(1);
                let seq = self.search_request_seq;
                self.launch_search(query, seq, 3)
            }
            Message::SearchFinished {
                seq,
                prefetch_limit,
                result,
            } => {
                if seq != self.search_request_seq {
                    return Task::none();
                }
                self.searching = false;
                match result {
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
                        let mut pairs = collect_thumb_candidates_from_tracks(&results.tracks);
                        for alb in results.albums.iter().take(10) {
                            if let Some(p) =
                                select_sharp_thumb_candidates(&alb.thumbnails, THUMB_FETCH_PX)
                            {
                                pairs.push(p);
                            }
                        }
                        for artist in results.artists.iter().take(10) {
                            if let Some(p) =
                                select_sharp_thumb_candidates(&artist.thumbnails, THUMB_FETCH_PX)
                            {
                                pairs.push(p);
                            }
                        }
                        let task = self.schedule_thumbnail_candidates(pairs);
                        self.prefetch_featured_tracks(&results.tracks, prefetch_limit);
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
                        let pairs = collect_feed_thumb_candidates(&feed);
                        self.status_message = Some(format!(
                            "Trang chủ: {} mục{}",
                            feed.sections.len(),
                            if feed.from_cache { " (từ cache)" } else { "" }
                        ));
                        self.prefetch_feed_tracks(&feed, 3);
                        self.home_feed = Some(feed);
                        self.schedule_thumbnail_candidates(pairs)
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
                        let pairs = collect_feed_thumb_candidates(&feed);
                        self.status_message = Some(format!(
                            "Duyệt: {} mục{}",
                            feed.sections.len(),
                            if feed.from_cache { " (từ cache)" } else { "" }
                        ));
                        self.prefetch_feed_tracks(&feed, 3);
                        self.explore_feed = Some(feed);
                        self.schedule_thumbnail_candidates(pairs)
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
                        self.prefetch_featured_tracks(&detail.tracks, 3);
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
                        self.prefetch_featured_tracks(&tracks, 3);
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
                        let pairs: Vec<(String, Vec<String>)> = playlists
                            .iter()
                            .filter_map(|p| {
                                select_sharp_thumb_candidates(&p.thumbnails, THUMB_FETCH_PX)
                            })
                            .collect();
                        self.status_message =
                            Some(format!("Thư viện: {} playlist", playlists.len()));
                        self.library_playlists = Some(playlists);
                        self.schedule_thumbnail_candidates(pairs)
                    }
                    Err(err) => {
                        self.status_message = Some(format!("Lỗi tải Playlist: {err}"));
                        Task::none()
                    }
                }
            }
            Message::OpenAlbum(id) => {
                self.record_shell_route(ShellRoute::Album(id.clone()));
                self.close_now_playing_immediate();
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
                        if self.shell_history.get(self.shell_history_index)
                            != Some(&ShellRoute::Album(album.id.clone()))
                        {
                            return Task::none();
                        }
                        self.status_message = Some(format!(
                            "Album: {} ({} bài)",
                            album.title,
                            album.tracks.len()
                        ));
                        let mut pairs = collect_thumb_candidates_from_tracks(&album.tracks);
                        if let Some(p) =
                            select_sharp_thumb_candidates(&album.thumbnails, THUMB_FETCH_PX)
                        {
                            pairs.insert(0, p);
                        }
                        let task = self.schedule_thumbnail_candidates(pairs);
                        self.prefetch_featured_tracks(&album.tracks, 3);
                        self.detail = DetailView::Album(album);
                        self.trigger_section_transition();
                        task
                    }
                    Err(err) => {
                        self.status_message = Some(format!("Lỗi tải album: {err}"));
                        Task::none()
                    }
                }
            }
            Message::OpenArtist(id) => {
                self.record_shell_route(ShellRoute::Artist(id.clone()));
                self.close_now_playing_immediate();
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
                        if self.shell_history.get(self.shell_history_index)
                            != Some(&ShellRoute::Artist(artist.id.clone()))
                        {
                            return Task::none();
                        }
                        self.status_message = Some(format!("Nghệ sĩ: {}", artist.name));
                        let mut pairs = collect_thumb_candidates_from_tracks(&artist.top_tracks);
                        if let Some(p) =
                            select_sharp_thumb_candidates(&artist.thumbnails, THUMB_FETCH_PX)
                        {
                            pairs.push(p);
                        }
                        for alb in artist.albums.iter().take(10) {
                            if let Some(p) =
                                select_sharp_thumb_candidates(&alb.thumbnails, THUMB_FETCH_PX)
                            {
                                pairs.push(p);
                            }
                        }
                        let task = self.schedule_thumbnail_candidates(pairs);
                        self.prefetch_featured_tracks(&artist.top_tracks, 3);
                        self.detail = DetailView::Artist(artist);
                        self.trigger_section_transition();
                        task
                    }
                    Err(err) => {
                        self.status_message = Some(format!("Lỗi tải nghệ sĩ: {err}"));
                        Task::none()
                    }
                }
            }
            Message::OpenPlaylist(id) => {
                self.record_shell_route(ShellRoute::Playlist(id.clone()));
                self.close_now_playing_immediate();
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
                        if self.shell_history.get(self.shell_history_index)
                            != Some(&ShellRoute::Playlist(pl.id.clone()))
                        {
                            return Task::none();
                        }
                        self.status_message =
                            Some(format!("Playlist: {} ({} bài)", pl.title, pl.tracks.len()));
                        let mut pairs = collect_thumb_candidates_from_tracks(&pl.tracks);
                        if let Some(p) =
                            select_sharp_thumb_candidates(&pl.thumbnails, THUMB_FETCH_PX)
                        {
                            pairs.insert(0, p);
                        }
                        let task = self.schedule_thumbnail_candidates(pairs);
                        self.prefetch_featured_tracks(&pl.tracks, 3);
                        self.detail = DetailView::Playlist(pl);
                        self.trigger_section_transition();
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
                        autoplay_request: None,
                        result,
                    },
                )
            }
            Message::RadioLoaded {
                autoplay_request,
                result,
            } => {
                if let Some(request) = autoplay_request {
                    if self.autoplay_pending_request != Some(request) {
                        return Task::none();
                    }
                    self.autoplay_pending_request = None;
                }
                match result {
                    Ok(tracks) if !tracks.is_empty() => {
                        if autoplay_request.is_some() {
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
                            let lyrics_task = self.ensure_lyrics_loaded();
                            Task::batch([thumb_task, large_task, lyrics_task])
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
                                if self.current_track_id.as_ref() == Some(&track_id)
                                    && self.is_window_visible_and_active()
                                    && self.effective_effect_preset() != LyricEffectPreset::Off
                                {
                                    self.favorite_pulse_start = Some(Instant::now());
                                }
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
            Message::ThumbnailLoaded { url, thumb } => {
                self.loading_thumbs.remove(&url);
                if let Some(prepared) = thumb {
                    let is_current = self.current_thumb_url.as_deref() == Some(url.as_str());
                    if self.thumbnails.len() >= MAX_MEM_THUMBNAILS {
                        let keep = self.current_thumb_url.clone();
                        self.thumbnails
                            .retain(|k, _| keep.as_deref() == Some(k.as_str()));
                    }
                    self.thumbnails.insert(
                        url,
                        image::Handle::from_rgba(prepared.width, prepared.height, prepared.rgba),
                    );
                    if is_current {
                        self.refresh_dock_cover();
                    }
                }
                Task::none()
            }
            Message::PlayTrackList {
                tracks,
                start_index,
            } => {
                self.track_context_menu = None;
                self.trigger_play_pulse();
                self.start_queue_playback(tracks, start_index)
            }
            Message::PlayTrackWithUpNext(track) => {
                self.track_context_menu = None;
                self.trigger_play_pulse();
                let seed_id = track.id.0.clone();
                let play_task = self.start_queue_playback(vec![track], 0);
                self.up_next_request_seq = self.up_next_request_seq.wrapping_add(1);
                let seq = self.up_next_request_seq;
                self.up_next_seed_id = Some(seed_id.clone());
                self.up_next_loading = true;
                let source = Arc::clone(&self.source);
                let seed_for_task = seed_id.clone();
                let up_next_task = Task::perform(
                    async move {
                        let res = spawn_blocking_source({
                            let id = TrackId(seed_for_task.clone());
                            move || source.get_radio_queue(&id)
                        })
                        .await;
                        (seq, seed_for_task, res)
                    },
                    |(seq, seed_id, result)| Message::UpNextLoaded {
                        seq,
                        seed_id,
                        result,
                    },
                );
                Task::batch([play_task, up_next_task])
            }
            Message::UpNextLoaded {
                seq,
                seed_id,
                result,
            } => {
                if seq != self.up_next_request_seq
                    || self.up_next_seed_id.as_deref() != Some(seed_id.as_str())
                {
                    return Task::none();
                }
                self.up_next_loading = false;
                match result {
                    Ok(tracks) => {
                        let mut existing: HashSet<String> =
                            self.queue_tracks.iter().map(|t| t.id.0.clone()).collect();
                        let mut fresh = Vec::new();
                        for tr in tracks {
                            if existing.insert(tr.id.0.clone()) {
                                fresh.push(tr);
                                if fresh.len() >= 25 {
                                    break;
                                }
                            }
                        }
                        if fresh.is_empty() {
                            return Task::none();
                        }
                        for tr in &fresh {
                            if let Some(ref player) = self.player {
                                let _ = player.enqueue(track_to_queue_item(tr));
                            }
                        }
                        let thumb_task = self.schedule_thumbnails_from_tracks(&fresh);
                        self.queue_tracks.extend(fresh);
                        thumb_task
                    }
                    Err(err) => {
                        warn!("failed to load Up Next recommendations for {seed_id}: {err}");
                        Task::none()
                    }
                }
            }
            Message::JumpQueueIndex(_) | Message::EnqueueTrack(_) | Message::PlayNextTrack(_)
                if self.queue_clear_pending =>
            {
                Task::none()
            }
            Message::EnqueueTrack(track) => {
                self.autoplay_pending_request = None;
                self.track_context_menu = None;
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
            Message::PlayNextTrack(track) => {
                self.autoplay_pending_request = None;
                self.track_context_menu = None;
                let title = track.title.clone();
                let thumb_task = self.schedule_thumbnails_from_tracks(std::slice::from_ref(&track));
                let insert_pos = self
                    .queue_index
                    .map(|idx| (idx + 1).min(self.queue_tracks.len()))
                    .unwrap_or(self.queue_tracks.len());
                if let Some(ref player) = self.player {
                    if let Err(err) = player.insert_next(track_to_queue_item(&track)) {
                        self.status_message = Some(format!("Không xếp phát tiếp được: {err}"));
                        return thumb_task;
                    }
                }
                self.queue_tracks.insert(insert_pos, track);
                self.status_message = Some(format!("Sẽ phát tiếp theo: \"{title}\"."));
                thumb_task
            }
            Message::ToggleLikeTrack(track) => {
                self.track_context_menu = None;
                if !self.auth_status.signed_in {
                    self.status_message =
                        Some("Cần đăng nhập để Thích / Bỏ thích bài hát.".to_string());
                    return Task::none();
                }
                let currently_liked = self.liked_track_ids.contains(&track.id.0);
                let target = if currently_liked {
                    LikeStatus::Indifferent
                } else {
                    LikeStatus::Liked
                };
                let id_str = track.id.0;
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
            Message::CopyTrackLink(id) => {
                self.track_context_menu = None;
                self.status_message = Some("Đã sao chép liên kết bài hát.".to_string());
                clipboard::write(format!("https://music.youtube.com/watch?v={}", id.0))
            }
            Message::OpenTrackContextMenu {
                tracks,
                index,
                use_up_next_radio,
            } => {
                if let Some(track) = tracks.get(index).cloned() {
                    self.track_context_menu = Some(TrackContextMenu {
                        track,
                        context_tracks: tracks,
                        track_index: index,
                        use_up_next_radio,
                        position: load_cursor_pos(),
                    });
                }
                Task::none()
            }
            Message::CloseTrackContextMenu => {
                self.track_context_menu = None;
                Task::none()
            }
            Message::EscapePressed => {
                if self.command_palette_open {
                    self.command_palette_open = false;
                    self.command_palette_query.clear();
                    return Task::none();
                }
                if self.track_context_menu.is_some() {
                    self.track_context_menu = None;
                    return Task::none();
                }
                if self.lyrics_provider_menu_open {
                    self.lyrics_provider_menu_open = false;
                    return Task::none();
                }
                if self.lyrics_settings_open {
                    self.lyrics_settings_open = false;
                    return Task::none();
                }
                self.update(Message::CloseNowPlaying)
            }
            Message::JumpQueueIndex(idx) => {
                self.autoplay_pending_request = None;
                if let Some(tr) = self.queue_tracks.get(idx).cloned() {
                    self.apply_current_track_meta(&tr);
                    self.queue_index = Some(idx);
                    if let Some(ref player) = self.player {
                        if let Err(err) = player.jump_to(idx) {
                            warn!("jump_to failed: {err}");
                        }
                    }
                    return Task::batch([
                        self.ensure_large_cover_loaded(),
                        self.ensure_lyrics_loaded(),
                    ]);
                }
                Task::none()
            }
            Message::QueueViewport(viewport) => {
                self.queue_viewport = Some(viewport);
                if self.queue_drag.is_some() {
                    let position = load_cursor_pos();
                    let bounds = viewport.bounds();
                    self.queue_hovered = bounds
                        .contains(position)
                        .then(|| {
                            let y = position.y - bounds.y + viewport.absolute_offset().y;
                            (y / SHELL.size.queue_panel.row_height) as usize
                        })
                        .and_then(|index| self.queue_index_at(index));
                }
                Task::none()
            }
            Message::QueueHover(index, entered) => {
                if entered {
                    self.queue_hovered = Some(index);
                } else if self.queue_hovered == Some(index) {
                    self.queue_hovered = None;
                }
                Task::none()
            }
            Message::QueueRowClicked(index) => {
                let now = Instant::now();
                if self.queue_click.take().is_some_and(|(first, at)| {
                    first == index
                        && now.duration_since(at)
                            <= Duration::from_millis(crate::theme_glass::QUEUE_DOUBLE_CLICK_MS)
                }) {
                    return self.update(Message::JumpQueueIndex(index));
                }
                self.queue_click = Some((index, now));
                Task::none()
            }
            Message::StartQueueDrag(index) => {
                self.queue_click = None;
                self.queue_drag = Some(index);
                self.queue_hovered = Some(index);
                Task::none()
            }
            Message::FinishQueueDrag(commit) => {
                if let (Some(from), Some(to)) = (self.queue_drag.take(), self.queue_hovered) {
                    if commit && from != to {
                        self.edit_queue(QueueEdit::Move { from, to });
                    }
                }
                Task::none()
            }
            Message::RemoveQueueRow(index) => {
                if self.queue_index != Some(index) {
                    self.edit_queue(QueueEdit::Remove(index));
                }
                Task::none()
            }
            Message::ClearQueue => {
                self.edit_queue(QueueEdit::KeepCurrent);
                Task::none()
            }
            Message::OpenQueueTrackContext(index) => self.update(Message::OpenTrackContextMenu {
                tracks: self.queue_tracks.clone(),
                index,
                use_up_next_radio: false,
            }),
            Message::CycleRepeatMode => {
                self.repeat_mode = match self.repeat_mode {
                    RepeatMode::Off => RepeatMode::All,
                    RepeatMode::All => RepeatMode::Once,
                    RepeatMode::Once | RepeatMode::One => RepeatMode::Shuffle,
                    RepeatMode::Shuffle => RepeatMode::Off,
                };
                if let Some(ref player) = self.player {
                    let _ = player.set_repeat(self.repeat_mode);
                }
                self.app_config.playback.order = self.repeat_mode.into();
                self.save_app_config();
                Task::none()
            }
            Message::ToggleAutoplay => {
                self.autoplay_enabled = !self.autoplay_enabled;
                if !self.autoplay_enabled {
                    self.autoplay_pending_request = None;
                }
                Task::none()
            }
            Message::TogglePause => {
                self.trigger_play_pulse();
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
                    self.position_updated_at = Instant::now();
                    if let Some(ref player) = self.player {
                        if let Err(err) = player.seek_absolute(pos) {
                            warn!("seek_absolute failed: {err}");
                        }
                    }
                    self.last_discord_key = None;
                    self.sync_system_media();
                    return self.snap_lyrics_if_changed(pos);
                }
                Task::none()
            }
            Message::VolumeChanged(vol) => {
                self.volume = vol.min(100);
                if self.volume > 0 {
                    self.last_audible_volume = self.volume;
                }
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
                self.record_shell_route(if self.now_playing_open {
                    ShellRoute::NowPlaying
                } else {
                    self.detail_route()
                });
                if !self.now_playing_open {
                    self.lyrics_settings_open = false;
                    self.lyrics_provider_menu_open = false;
                }
                if self.is_window_visible_and_active()
                    && self.effective_effect_preset() != LyricEffectPreset::Off
                {
                    self.page_anim_start = Some(Instant::now());
                    self.page_anim_opening = self.now_playing_open;
                } else {
                    self.page_anim_start = None;
                }
                if self.now_playing_open {
                    Task::batch([
                        self.ensure_large_cover_loaded(),
                        self.ensure_lyrics_loaded(),
                        self.snap_lyrics_if_changed(self.position_secs),
                    ])
                } else {
                    Task::none()
                }
            }
            Message::CloseNowPlaying => {
                self.lyrics_settings_open = false;
                self.lyrics_provider_menu_open = false;
                if self.now_playing_open {
                    self.now_playing_open = false;
                    self.record_shell_route(self.detail_route());
                    if self.is_window_visible_and_active()
                        && self.effective_effect_preset() != LyricEffectPreset::Off
                    {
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
                if tab != NowPlayingTab::Lyrics {
                    self.lyrics_settings_open = false;
                    self.lyrics_provider_menu_open = false;
                }
                if tab == NowPlayingTab::Lyrics {
                    self.last_active_lyric_line = None;
                    self.snap_lyrics_if_changed(self.position_secs)
                } else {
                    Task::none()
                }
            }
            Message::ToggleRightDrawer => {
                self.right_drawer_open = !self.right_drawer_open;
                self.track_context_menu = None;
                self.queue_hovered = None;
                self.queue_drag = None;
                self.queue_click = None;
                if self.is_window_visible_and_active()
                    && self.effective_effect_preset() != LyricEffectPreset::Off
                {
                    self.drawer_anim_start = Some(Instant::now());
                } else {
                    self.drawer_anim_start = None;
                }
                Task::none()
            }
            Message::LargeCoverLoaded {
                track_id,
                url,
                cover,
            } => {
                if track_id != self.current_track_id
                    || self.current_large_cover_url.as_deref() != Some(url.as_str())
                    || self.loading_large_cover_url.as_deref() != Some(url.as_str())
                {
                    return Task::none();
                }
                self.loading_large_cover_url = None;
                if self.window_hidden || (!self.now_playing_open && !self.mini_mode) {
                    return Task::none();
                }
                if let Some(prepared) = cover {
                    self.cover_glow = Some(baked_cover_glow(prepared.palette));
                    self.cover_reveal_started = (self.is_window_visible_and_active()
                        && self.effective_effect_preset() != LyricEffectPreset::Off)
                        .then(Instant::now);
                    let vinyl_handle = (self.app_theme == AppTheme::SpinningRecord).then(|| {
                        let vinyl_rgba =
                            make_vinyl_disc_rgba(&prepared.rgba, prepared.width, prepared.height);
                        image::Handle::from_rgba(prepared.width, prepared.height, vinyl_rgba)
                    });
                    self.current_large_cover = Some(LargeCoverArt {
                        url,
                        handle: image::Handle::from_rgba(
                            prepared.width,
                            prepared.height,
                            prepared.rgba,
                        ),
                        vinyl_handle,
                    });
                    self.start_palette_transition(prepared.palette);
                }
                Task::none()
            }
            Message::AnimationTick(now) => {
                let animating_eq = self.is_eq_animating();
                if self.is_full_live_animating() || animating_eq {
                    if let Some(prev) = self.last_anim_tick {
                        let dt = now
                            .saturating_duration_since(prev)
                            .as_secs_f32()
                            .clamp(0.0, 0.1);
                        if self.is_full_live_animating() {
                            self.shader_elapsed_secs += dt;
                            self.eq_phase_secs += dt;
                            if self.app_theme == AppTheme::SpinningRecord {
                                self.vinyl_angle_rad = (self.vinyl_angle_rad + dt * 0.65)
                                    % (2.0 * std::f32::consts::PI);
                            }
                        }
                        if animating_eq {
                            self.eq_phase_secs += dt;
                        }
                    }
                    self.last_anim_tick = Some(now);
                } else {
                    self.last_anim_tick = None;
                }

                let was_scrolling = self.lyrics_scroll_anim_start.is_some();
                self.settle_animations(now);

                let mut tasks = Vec::new();
                if was_scrolling {
                    tasks.push(self.scroll_lyrics_to(self.lyrics_scroll_current_y));
                }
                if self.is_full_live_animating() {
                    let display_pos = self.current_display_position_secs(now);
                    tasks.push(self.snap_lyrics_if_changed(display_pos));
                }
                Task::batch(tasks)
            }
            Message::WindowFocusChanged(focused) => {
                self.window_focused = focused;
                if focused {
                    self.window_minimized = false;
                    self.battery_saver = is_battery_saver_active();
                    self.reduced_motion = is_windows_reduced_motion();
                    if self.is_full_live_animating() || self.is_eq_animating() {
                        self.last_anim_tick = Some(Instant::now());
                    }
                } else {
                    self.pause_all_animations();
                }
                Task::none()
            }
            Message::WindowMinimized => {
                self.window_minimized = true;
                self.pause_all_animations();
                Task::none()
            }
            Message::LyricsLoaded {
                track_id,
                query,
                result,
            } => {
                if track_id != self.current_track_id || self.lyrics_query.as_ref() != Some(&query) {
                    return Task::none();
                }
                self.lyrics_loading = false;
                self.last_active_lyric_line = None;
                self.prev_active_lyric_line = None;
                match result {
                    Ok(Some(doc)) => {
                        self.lyrics_status = None;
                        self.current_lyrics = Some(doc);
                        self.snap_lyrics_if_changed(self.position_secs)
                    }
                    Ok(None) => {
                        self.current_lyrics = None;
                        self.lyrics_status = Some("Chưa có lời bài hát".to_string());
                        Task::none()
                    }
                    Err(err) => {
                        self.current_lyrics = None;
                        self.lyrics_status = Some(format!("Không tải được lời bài hát: {err}"));
                        Task::none()
                    }
                }
            }
            Message::AdjustLyricOffset(delta_ms) => self.apply_lyric_offset_update(Some(delta_ms)),
            Message::ResetLyricOffset => self.apply_lyric_offset_update(None),
            Message::LyricViewport { viewport, manual } => {
                let y = viewport.absolute_offset().y;
                let old = self.lyrics_viewport.replace(viewport);
                if self
                    .current_lyrics
                    .as_ref()
                    .is_none_or(|doc| doc.format == LyricFormat::Plain)
                {
                    return Task::none();
                }
                if !manual
                    && old.is_none_or(|old| {
                        old.bounds().size() != viewport.bounds().size()
                            || old.content_bounds().height != viewport.content_bounds().height
                    })
                {
                    self.lyrics_scroll_current_y = y;
                    self.lyrics_scroll_anim_start = None;
                    return self.request_lyric_anchor();
                }
                if manual {
                    self.lyrics_scroll_current_y = y;
                    self.lyrics_scroll_anim_start = None;
                    let delay = Duration::from_secs(
                        SHELL.typography.lyric.resume_auto_scroll_after_seconds,
                    );
                    let first = self
                        .lyrics_manual_until
                        .replace(Instant::now() + delay)
                        .is_none();
                    if first {
                        return Task::perform(
                            async move { tokio::time::sleep(delay).await },
                            |_| Message::LyricResumeTimer,
                        );
                    }
                }
                Task::none()
            }
            Message::LyricAnchorResolved { index, target } => {
                if !self.now_playing_open
                    || self.last_active_lyric_line != Some(index)
                    || self.lyrics_manual_until.is_some()
                {
                    return Task::none();
                }
                let Some(target) = target else {
                    return Task::none();
                };
                self.lyrics_scroll_target_y = target;
                if self.effective_effect_preset() == LyricEffectPreset::Off
                    || !self.is_window_visible_and_active()
                {
                    self.lyrics_scroll_current_y = target;
                    self.lyrics_scroll_anim_start = None;
                    return self.scroll_lyrics_to(target);
                }
                self.lyrics_scroll_from_y = self.lyrics_scroll_current_y;
                self.lyrics_scroll_anim_start =
                    ((self.lyrics_scroll_from_y - target).abs() > 1.0).then(Instant::now);
                Task::none()
            }
            Message::LyricResumeTimer => match self.lyrics_manual_until {
                Some(until) if until > Instant::now() => Task::perform(
                    async move {
                        tokio::time::sleep(until.saturating_duration_since(Instant::now())).await
                    },
                    |_| Message::LyricResumeTimer,
                ),
                Some(_) => self.resume_lyric_scroll(),
                None => Task::none(),
            },
            Message::ResumeLyricScroll => self.resume_lyric_scroll(),
            Message::ChangeLyricFontSize(step) => {
                self.app_config.lyrics.size_step = self
                    .app_config
                    .lyrics
                    .size_step
                    .saturating_add(step)
                    .clamp(-3, 4);
                self.save_app_config();
                Task::none()
            }
            Message::SeekToLyricLine(start_ms) => {
                let offset_ms = self
                    .current_lyrics
                    .as_ref()
                    .map(|d| d.offset_ms)
                    .unwrap_or(0);
                let target_ms = (i64::try_from(start_ms).unwrap_or(i64::MAX))
                    .saturating_sub(offset_ms)
                    .max(0);
                let target_secs = target_ms as f64 / 1000.0;
                self.position_secs = target_secs;
                self.position_updated_at = Instant::now();
                if let Some(ref player) = self.player {
                    if let Err(err) = player.seek_absolute(target_secs) {
                        warn!("seek_absolute failed: {err}");
                    }
                }
                self.last_discord_key = None;
                self.sync_system_media();
                self.snap_lyrics_if_changed(target_secs)
            }
            Message::RetryLyrics => {
                self.current_lyrics = None;
                self.lyrics_query = None;
                self.last_active_lyric_line = None;
                self.prev_active_lyric_line = None;
                self.ensure_lyrics_loaded()
            }
            Message::ToggleUnofficialLyricsProviders => {
                self.unofficial_lyrics_enabled = !self.unofficial_lyrics_enabled;
                self.app_config.lyrics.enable_unofficial_providers = self.unofficial_lyrics_enabled;
                self.save_app_config();
                self.lyrics_service
                    .set_unofficial_providers_enabled(self.unofficial_lyrics_enabled);
                if !self.unofficial_lyrics_enabled
                    && self
                        .preferred_lyrics_provider
                        .as_deref()
                        .is_some_and(|p| matches!(p, "qq" | "netease" | "kugou"))
                {
                    self.preferred_lyrics_provider = None;
                }
                self.current_lyrics = None;
                self.lyrics_query = None;
                self.last_active_lyric_line = None;
                self.prev_active_lyric_line = None;
                self.ensure_lyrics_loaded()
            }
            Message::ToggleLyricsSettingsPopup => {
                self.lyrics_settings_open = !self.lyrics_settings_open;
                if self.lyrics_settings_open {
                    self.lyrics_provider_menu_open = false;
                }
                Task::none()
            }
            Message::CloseLyricsSettingsPopup => {
                self.lyrics_settings_open = false;
                Task::none()
            }
            Message::ToggleLyricsProviderMenu => {
                self.lyrics_provider_menu_open = !self.lyrics_provider_menu_open;
                if self.lyrics_provider_menu_open {
                    self.lyrics_settings_open = false;
                }
                Task::none()
            }
            Message::CloseLyricsProviderMenu => {
                self.lyrics_provider_menu_open = false;
                Task::none()
            }
            Message::CycleLyricsProvider(delta) => {
                let mut options: Vec<Option<&'static str>> = vec![
                    None,
                    Some("betterlyrics"),
                    Some("binilyrics"),
                    Some("unison"),
                    Some("lrclib"),
                    Some("ytm"),
                ];
                if self.unofficial_lyrics_enabled {
                    options.extend([Some("qq"), Some("netease"), Some("kugou")]);
                }
                let current_idx = options
                    .iter()
                    .position(|opt| *opt == self.preferred_lyrics_provider.as_deref())
                    .unwrap_or(0);
                let len = options.len() as isize;
                let next_idx =
                    ((current_idx as isize + isize::from(delta)).rem_euclid(len)) as usize;
                let next_pref = options[next_idx].map(str::to_string);
                self.update(Message::SelectLyricsProvider(next_pref))
            }
            Message::SelectLyricsProvider(provider) => {
                self.lyrics_provider_menu_open = false;
                let normalized = provider
                    .map(|p| p.trim().to_ascii_lowercase())
                    .filter(|p| !p.is_empty() && p != "auto");
                if let Some(ref p) = normalized {
                    if matches!(p.as_str(), "qq" | "netease" | "kugou")
                        && !self.unofficial_lyrics_enabled
                    {
                        self.unofficial_lyrics_enabled = true;
                        self.lyrics_service.set_unofficial_providers_enabled(true);
                    }
                }
                self.preferred_lyrics_provider = normalized;
                self.current_lyrics = None;
                self.lyrics_query = None;
                self.last_active_lyric_line = None;
                self.prev_active_lyric_line = None;
                self.ensure_lyrics_loaded()
            }
            Message::SetUiFont(font) => {
                self.apply_ui_font(font);
                Task::none()
            }
            Message::CycleUiFont => {
                let next = self.ui_font.next();
                self.apply_ui_font(next);
                Task::none()
            }
            Message::SetThemeMode(mode) => {
                self.apply_theme_mode(mode);
                Task::none()
            }
            Message::ToggleThemeMode => {
                let next = if matches!(self.theme_mode, ThemeMode::Light) {
                    ThemeMode::Dark
                } else {
                    ThemeMode::Light
                };
                self.apply_theme_mode(next);
                Task::none()
            }
            Message::SetSurfaceStyle(style) => {
                self.surface_style = style;
                self.app_config.general.surface_style = style;
                set_active_surface_style(style);
                self.save_app_config();
                Task::none()
            }
            Message::SetAppTheme(theme) => {
                self.app_theme = theme;
                self.app_config.general.app_theme = theme;
                set_active_app_theme(theme);
                self.save_app_config();
                if theme == AppTheme::SpinningRecord
                    && self
                        .current_large_cover
                        .as_ref()
                        .is_some_and(|art| art.vinyl_handle.is_none())
                {
                    self.current_large_cover = None;
                    self.loading_large_cover_url = None;
                    return self.ensure_large_cover_loaded();
                }
                Task::none()
            }
            Message::ToggleVisualizer => {
                self.visualizer_enabled = !self.visualizer_enabled;
                self.app_config.general.visualizer_enabled = self.visualizer_enabled;
                self.save_app_config();
                Task::none()
            }
            Message::ToggleArtworkOnly => {
                self.artwork_only_mode = !self.artwork_only_mode;
                Task::none()
            }
            Message::OpenCommandPalette => {
                self.command_palette_open = true;
                self.command_palette_query.clear();
                self.track_context_menu = None;
                text_input::focus(self.command_palette_input_id.clone())
            }
            Message::CloseCommandPalette => {
                self.command_palette_open = false;
                self.command_palette_query.clear();
                Task::none()
            }
            Message::CommandPaletteInputChanged(query) => {
                self.command_palette_query = query;
                Task::none()
            }
            Message::CommandPaletteExecute(action) => self.execute_command_action(action),
            Message::CommandPaletteSubmit => {
                let matches = self.filtered_command_items();
                if let Some((_, _, action)) = matches.into_iter().next() {
                    self.execute_command_action(action)
                } else {
                    let q = self.command_palette_query.trim().to_string();
                    if q.is_empty() {
                        self.command_palette_open = false;
                        Task::none()
                    } else {
                        self.execute_command_action(CommandAction::Search(q))
                    }
                }
            }
            Message::SetLyricEffectPreset(preset) => {
                self.effect_preset = preset;
                self.app_config.lyrics.effect_preset = preset;
                self.save_app_config();
                self.battery_saver = is_battery_saver_active();
                self.reduced_motion = is_windows_reduced_motion();
                let eff = self.effective_effect_preset();
                if eff != LyricEffectPreset::Full {
                    self.last_anim_tick = None;
                    self.active_line_anim_start = None;
                } else if self.is_full_live_animating() {
                    self.last_anim_tick = Some(Instant::now());
                }
                if eff == LyricEffectPreset::Off {
                    self.lyrics_scroll_anim_start = None;
                    self.lyrics_scroll_current_y = self.lyrics_scroll_target_y;
                }
                Task::none()
            }
            Message::CycleLyricLayersQuick => {
                self.lyric_layers = cycle_lyric_layers_quick(self.lyric_layers);
                self.app_config.lyrics.layers = self.lyric_layers;
                self.save_app_config();
                Task::none()
            }
            Message::ToggleLyricLayer(kind) => {
                self.lyric_layers = toggle_lyric_layer(self.lyric_layers, kind);
                self.app_config.lyrics.layers = self.lyric_layers;
                self.save_app_config();
                Task::none()
            }
            Message::SystemEventReceived(ev) => self.handle_system_event(ev),
            Message::WindowCloseRequested(id) => {
                self.main_window_id = Some(id);
                if self.close_to_tray && self.tray_active() {
                    self.hide_to_tray()
                } else {
                    self.quit_app()
                }
            }
            Message::MainWindowResolved(id) => {
                if id.is_some() {
                    self.main_window_id = id;
                }
                if self.start_in_tray && self.tray_active() {
                    self.start_in_tray = false;
                    self.start_in_mini = false;
                    return self.hide_to_tray();
                }
                if self.start_in_mini {
                    self.start_in_mini = false;
                    return self.set_mini_mode(true);
                }
                Task::none()
            }
            Message::ToggleMiniPlayer => {
                let next = !self.mini_mode;
                self.set_mini_mode(next)
            }
            Message::SetMediaMode(target) => self.set_ui_media_mode(target),
            Message::ToggleMediaMode => {
                let next = match self.media_mode {
                    MediaMode::Audio => MediaMode::Video,
                    MediaMode::Video => MediaMode::Audio,
                };
                self.set_ui_media_mode(next)
            }
            Message::CounterpartResolved {
                source_id,
                video_id,
                via,
            } => {
                if self.counterpart_cache.len() >= 128 {
                    self.counterpart_cache.clear();
                }
                self.counterpart_cache
                    .insert(source_id.clone(), video_id.clone());
                if self.resolving_counterpart_for.as_deref() == Some(source_id.as_str()) {
                    self.resolving_counterpart_for = None;
                }
                if self.media_mode == MediaMode::Video
                    && self.current_track_id.as_deref() == Some(source_id.as_str())
                {
                    if let Some(ref player) = self.player {
                        if let Err(err) = player.set_media_mode_with_video(
                            MediaMode::Video,
                            video_id.as_deref().map(track_watch_url),
                        ) {
                            warn!("set_media_mode_with_video failed: {err}");
                        }
                    }
                    self.status_message = Some(if video_id.is_some() {
                        format!(
                            "Đang phát Music Video ({})",
                            via.unwrap_or_else(|| "OMV".to_string())
                        )
                    } else {
                        "Không tìm thấy MV riêng — đang mở video của bài hát hiện tại".to_string()
                    });
                }
                Task::none()
            }
            Message::AutoExit => self.quit_app(),
            Message::NoOp => Task::none(),
        }
    }

    fn apply_lyric_offset_update(&mut self, delta_ms: Option<i64>) -> Task<Message> {
        let Some(ref mut doc) = self.current_lyrics else {
            return Task::none();
        };
        let next_offset = match delta_ms {
            Some(delta) => doc.offset_ms.saturating_add(delta).clamp(-30_000, 30_000),
            None => 0,
        };
        if doc.offset_ms == next_offset {
            return Task::none();
        }
        doc.offset_ms = next_offset;
        self.last_active_lyric_line = None;

        let query = self
            .lyrics_query
            .clone()
            .unwrap_or_else(|| self.current_track_query());
        let service = Arc::clone(&self.lyrics_service);
        let save_task = Task::perform(
            async move {
                let _ = tokio::task::spawn_blocking(move || {
                    if let Err(err) = service.save_offset_ms(&query, next_offset) {
                        warn!("failed to persist lyric offset: {err}");
                    }
                })
                .await;
            },
            |()| Message::NoOp,
        );
        let snap_task = self.snap_lyrics_if_changed(self.position_secs);
        Task::batch([save_task, snap_task])
    }

    fn set_ui_media_mode(&mut self, target: MediaMode) -> Task<Message> {
        self.media_mode = target;
        match target {
            MediaMode::Audio => {
                self.resolving_counterpart_for = None;
                if let Some(ref player) = self.player {
                    if let Err(err) = player.set_media_mode(MediaMode::Audio) {
                        warn!("set_media_mode failed: {err}");
                    }
                }
                self.status_message = Some("Đã chuyển về chế độ Bài hát (Audio).".to_string());
                Task::none()
            }
            MediaMode::Video => {
                if let Some(track_id) = self.current_track_id.clone() {
                    if self.player.is_some() {
                        if let Some(cached_mv) = self.counterpart_cache.get(&track_id).cloned() {
                            if let Some(ref player) = self.player {
                                if let Err(err) = player.set_media_mode_with_video(
                                    MediaMode::Video,
                                    cached_mv.as_deref().map(track_watch_url),
                                ) {
                                    warn!("set_media_mode_with_video failed: {err}");
                                }
                            }
                            self.status_message = Some(if cached_mv.is_some() {
                                "Đang mở Music Video chính thức...".to_string()
                            } else {
                                "Đang mở cửa sổ Video đồng bộ (GPU)...".to_string()
                            });
                            return Task::none();
                        }

                        if self.resolving_counterpart_for.as_deref() == Some(track_id.as_str()) {
                            return Task::none();
                        }
                        self.resolving_counterpart_for = Some(track_id.clone());
                        self.status_message =
                            Some("Đang tìm Music Video chính thức...".to_string());

                        let source = Arc::clone(&self.source);
                        let title = self.current_title.clone();
                        let artist = self.current_artist.clone();
                        let dur =
                            (self.duration_secs > 1.0).then_some(self.duration_secs.round() as u32);

                        return Task::perform(
                            async move {
                                let lookup_id = track_id.clone();
                                let res = tokio::task::spawn_blocking(move || {
                                    source.resolve_counterpart(
                                        &TrackId(lookup_id),
                                        Some(title.as_str()),
                                        Some(artist.as_str()),
                                        dur,
                                    )
                                })
                                .await;
                                match res {
                                    Ok(Ok(Some(cp))) => (track_id, cp.video_id, Some(cp.via)),
                                    Ok(Ok(None)) => (track_id, None, None),
                                    Ok(Err(err)) => {
                                        warn!("counterpart lookup failed for {track_id}: {err}");
                                        (track_id, None, None)
                                    }
                                    Err(err) => {
                                        warn!("counterpart worker failed: {err}");
                                        (track_id, None, None)
                                    }
                                }
                            },
                            |(source_id, video_id, via)| Message::CounterpartResolved {
                                source_id,
                                video_id,
                                via,
                            },
                        );
                    }
                }

                if let Some(ref player) = self.player {
                    if let Err(err) = player.set_media_mode(MediaMode::Video) {
                        warn!("set_media_mode failed: {err}");
                    }
                }
                self.status_message = Some("Đang mở cửa sổ Video đồng bộ (GPU)...".to_string());
                Task::none()
            }
        }
    }

    fn handle_player_event(&mut self, ev: PlayerEvent) -> Task<Message> {
        match ev {
            PlayerEvent::StateChanged(state) => {
                self.playback_state = state;
                if state == PlaybackState::Playing {
                    self.position_updated_at = Instant::now();
                    if self.is_full_live_animating() || self.is_eq_animating() {
                        self.last_anim_tick = Some(Instant::now());
                    }
                } else {
                    self.last_anim_tick = None;
                }
                self.sync_system_media();
            }
            PlayerEvent::TrackStarted {
                item,
                duration_secs,
            } => {
                let mut current_thumb = None;
                if let Some(ref id) = item.id {
                    let metadata = self
                        .queue_tracks
                        .iter()
                        .find(|t| &t.id.0 == id)
                        .or_else(|| {
                            self.search_results
                                .as_ref()?
                                .tracks
                                .iter()
                                .find(|t| &t.id.0 == id)
                        });
                    if let Some(found) = metadata.cloned() {
                        current_thumb =
                            select_sharp_thumb_candidates(&found.thumbnails, THUMB_FETCH_PX);
                        self.apply_current_track_meta(&found);
                    } else if self.current_track_id.as_ref() != Some(id) {
                        self.apply_current_track_meta(&TrackSummary {
                            id: TrackId(id.clone()),
                            title: item.title.clone().unwrap_or_default(),
                            artists: Vec::new(),
                            artist_refs: Vec::new(),
                            album: None,
                            duration_secs: None,
                            thumbnails: Vec::new(),
                        });
                    }
                }
                if !self.demo_lyrics_mode {
                    if let Some(title) = item.title {
                        self.current_title = title;
                    }
                }
                if let Some(dur) = duration_secs {
                    self.duration_secs = dur;
                }
                self.position_secs = 0.0;
                self.position_updated_at = Instant::now();
                self.seeking_pos = None;
                self.sync_system_media();
                if self.demo_lyrics_mode {
                    return self.snap_lyrics_if_changed(0.0);
                }
                return Task::batch([
                    self.schedule_thumbnail_candidates(current_thumb.into_iter().collect()),
                    self.ensure_large_cover_loaded(),
                    self.ensure_lyrics_loaded(),
                ]);
            }
            PlayerEvent::Position {
                position_secs,
                duration_secs,
            } => {
                if self.seeking_pos.is_none() {
                    self.position_secs = position_secs;
                    self.position_updated_at = Instant::now();
                }
                if let Some(dur) = duration_secs {
                    self.duration_secs = dur;
                }
                return self.snap_lyrics_if_changed(self.position_secs);
            }
            PlayerEvent::VolumeChanged(v) => {
                self.volume = v;
                if v > 0 {
                    self.last_audible_volume = v;
                }
            }
            PlayerEvent::QueueChanged {
                current_index,
                shuffled_indices,
                ..
            } => {
                self.queue_index = current_index;
                self.shuffled_indices = shuffled_indices;
            }
            PlayerEvent::QueueRetained { previous_index } => {
                if self.queue_clear_pending {
                    let current =
                        previous_index.and_then(|index| self.queue_tracks.get(index).cloned());
                    self.queue_tracks = current.into_iter().collect();
                    self.queue_index = (!self.queue_tracks.is_empty()).then_some(0);
                    self.shuffled_indices = None;
                    self.queue_viewport = None;
                    self.queue_clear_pending = false;
                    return scrollable::scroll_to(
                        scrollable::Id::new("play-queue"),
                        AbsoluteOffset::default(),
                    );
                }
            }
            PlayerEvent::RepeatOnceConsumed => {
                if self.repeat_mode == RepeatMode::Once {
                    self.repeat_mode = RepeatMode::Off;
                    self.app_config.playback.order = self.repeat_mode.into();
                    self.save_app_config();
                }
            }
            PlayerEvent::TrackEnded { item, reason } => {
                debug!("track ended: {reason:?}");
                if reason == EndReason::Error {
                    self.status_message = Some("Không phát được bài hát hiện tại.".to_string());
                } else if reason == EndReason::Eof
                    && self.autoplay_enabled
                    && self.autoplay_pending_request.is_none()
                    && matches!(self.repeat_mode, RepeatMode::Off | RepeatMode::Shuffle)
                {
                    let at_end = self
                        .queue_tracks
                        .len()
                        .checked_sub(1)
                        .and_then(|last| self.queue_index_at(last))
                        == self.queue_index;
                    if at_end {
                        if let Some(seed) = item
                            .and_then(|i| i.id)
                            .or_else(|| self.current_track_id.clone())
                        {
                            self.autoplay_request_serial =
                                self.autoplay_request_serial.wrapping_add(1);
                            let request = self.autoplay_request_serial;
                            self.autoplay_pending_request = Some(request);
                            let source = Arc::clone(&self.source);
                            return Task::perform(
                                async move {
                                    let id = TrackId(seed);
                                    spawn_blocking_source(move || source.get_radio_queue(&id)).await
                                },
                                move |result| Message::RadioLoaded {
                                    autoplay_request: Some(request),
                                    result,
                                },
                            );
                        }
                    }
                }
            }
            PlayerEvent::StreamResolved {
                via,
                elapsed_ms,
                from_cache,
            } => {
                debug!("stream resolved via {via} in {elapsed_ms} ms (from_cache={from_cache})");
            }
            PlayerEvent::MediaModeChanged(mode) => {
                self.media_mode = mode;
            }
            PlayerEvent::Error(msg) => {
                self.status_message = Some(format!("Lỗi phát: {msg}"));
            }
        }
        Task::none()
    }

    fn view(&self) -> Element<'_, Message> {
        if self.window_hidden {
            // Nothing is visible while hidden in the tray: keep the widget tree trivial.
            return Space::new(Length::Fill, Length::Fill).into();
        }
        if self.mini_mode {
            return column![self.view_title_bar(), self.view_mini_player()].into();
        }
        let now = Instant::now();
        let reveal = self.now_playing_reveal(now);
        let workspace_palette = self
            .current_track_id
            .as_ref()
            .map(|_| self.current_palette(now));

        let sidebar = self.view_sidebar();

        let main_stage: Element<'_, Message> = if reveal >= 0.999 {
            self.view_now_playing_overlay(now, 1.0)
        } else if reveal > 0.001 {
            stack![
                self.view_main_content(),
                self.view_now_playing_overlay(now, reveal),
            ]
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
        } else {
            self.view_main_content()
        };

        let center_col = container(main_stage)
            .width(Length::Fill)
            .height(Length::Fill);

        let drawer_w = if self.drawer_available() {
            self.right_drawer_width(now)
        } else {
            0.0
        };
        let mut shell_row = row![sidebar, center_col]
            .width(Length::Fill)
            .height(Length::Fill);

        if drawer_w > 0.5 && reveal < 0.999 {
            shell_row = shell_row.push(
                container(self.view_right_drawer())
                    .width(drawer_w)
                    .height(Length::Fill)
                    .clip(true),
            );
        }

        let upper_stage: Element<'_, Message> = if reveal >= 0.999 {
            let np = self.view_now_playing_overlay(now, 1.0);
            if self.drawer_available() && drawer_w > 0.5 && self.right_drawer_open {
                row![
                    np,
                    container(self.view_right_drawer())
                        .width(drawer_w)
                        .height(Length::Fill)
                        .clip(true),
                ]
                .width(Length::Fill)
                .height(Length::Fill)
                .into()
            } else {
                np
            }
        } else if reveal > 0.001 {
            stack![shell_row, self.view_now_playing_overlay(now, reveal)]
                .width(Length::Fill)
                .height(Length::Fill)
                .into()
        } else {
            shell_row.into()
        };

        let body = container(column![
            container(self.view_title_bar())
                .width(Length::Fill)
                .style(top_nav_bar_style),
            upper_stage,
            self.view_player_bar()
        ])
        .width(Length::Fill)
        .height(Length::Fill);

        let use_cover_shader = reveal > 0.001
            && (self.app_theme.uses_animated_backdrop()
                || self.surface_style == SurfaceStyle::Glass)
            && self.theme_mode != ThemeMode::Light
            && self.effective_effect_preset() == LyricEffectPreset::Full
            && self.is_window_visible_and_active();
        let use_flat_backdrop = (self.app_theme == AppTheme::Flat
            && self.surface_style == SurfaceStyle::Flat)
            || (self.effect_preset == LyricEffectPreset::Off && reveal <= 0.001);

        let content: Element<'_, Message> = if use_cover_shader {
            stack![self.view_cover_background(now, reveal), body]
                .width(Length::Fill)
                .height(Length::Fill)
                .into()
        } else if use_flat_backdrop {
            body.style(app_backdrop_style).into()
        } else {
            body.style(move |t| shell_backdrop_style(t, workspace_palette))
                .into()
        };
        let mut content = self.with_resize_grips(content);

        if let Some(ref menu) = self.track_context_menu {
            let backdrop = mouse_area(Space::new(Length::Fill, Length::Fill))
                .on_press(Message::CloseTrackContextMenu)
                .on_right_press(Message::CloseTrackContextMenu);
            content = stack![content, backdrop, self.view_track_context_menu(menu)]
                .width(Length::Fill)
                .height(Length::Fill)
                .into();
        }
        if self.command_palette_open {
            let backdrop = mouse_area(
                container(Space::new(Length::Fill, Length::Fill))
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .style(|theme| shell_overlay_style(theme, 0.56)),
            )
            .on_press(Message::CloseCommandPalette);
            stack![content, backdrop, self.view_command_palette()]
                .width(Length::Fill)
                .height(Length::Fill)
                .into()
        } else {
            content
        }
    }

    fn with_resize_grips<'a>(&self, content: Element<'a, Message>) -> Element<'a, Message> {
        #[cfg(windows)]
        {
            use mouse::Interaction::{
                ResizingDiagonallyDown, ResizingDiagonallyUp, ResizingHorizontally,
                ResizingVertically,
            };
            use windows::Win32::UI::WindowsAndMessaging::{
                WMSZ_BOTTOM, WMSZ_BOTTOMLEFT, WMSZ_BOTTOMRIGHT, WMSZ_LEFT, WMSZ_RIGHT, WMSZ_TOP,
                WMSZ_TOPLEFT, WMSZ_TOPRIGHT,
            };
            use Alignment::{Center, End, Start};

            let mut frame = stack![content].width(Length::Fill).height(Length::Fill);
            let grip = SHELL.layout.shell.resize_grip;
            for (edge, horizontal, vertical, cursor) in [
                (WMSZ_LEFT, Start, Center, ResizingHorizontally),
                (WMSZ_RIGHT, End, Center, ResizingHorizontally),
                (WMSZ_TOP, Center, Start, ResizingVertically),
                (WMSZ_BOTTOM, Center, End, ResizingVertically),
                (WMSZ_TOPLEFT, Start, Start, ResizingDiagonallyDown),
                (WMSZ_TOPRIGHT, End, Start, ResizingDiagonallyUp),
                (WMSZ_BOTTOMLEFT, Start, End, ResizingDiagonallyUp),
                (WMSZ_BOTTOMRIGHT, End, End, ResizingDiagonallyDown),
            ] {
                let width = if horizontal == Center {
                    Length::Fill
                } else {
                    Length::Fixed(grip)
                };
                let height = if vertical == Center {
                    Length::Fill
                } else {
                    Length::Fixed(grip)
                };
                frame = frame.push(
                    container(
                        mouse_area(Space::new(width, height))
                            .interaction(cursor)
                            .on_press(Message::WindowControl(WindowControl::Resize(edge))),
                    )
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .align_x(horizontal)
                    .align_y(vertical),
                );
            }
            frame.into()
        }
        #[cfg(not(windows))]
        content
    }

    fn launch_search(&mut self, query: String, seq: u64, prefetch_limit: usize) -> Task<Message> {
        self.record_shell_route(ShellRoute::Section(NavSection::Search));
        self.section = NavSection::Search;
        self.detail = DetailView::None;
        self.track_context_menu = None;
        self.searching = true;
        self.status_message = Some(format!("Đang tìm \"{query}\"..."));
        let source = Arc::clone(&self.source);
        Task::perform(
            async move { spawn_blocking_source(move || source.search(&query)).await },
            move |result| Message::SearchFinished {
                seq,
                prefetch_limit,
                result,
            },
        )
    }

    fn view_track_context_menu<'a>(&'a self, menu: &'a TrackContextMenu) -> Element<'a, Message> {
        let track = &menu.track;
        let is_liked = self.liked_track_ids.contains(&track.id.0);
        let artist_line = if track.artists.is_empty() {
            "Nghệ sĩ chưa rõ".to_string()
        } else {
            track.artists.join(", ")
        };

        let title_color = Color::from_rgba(0.98, 0.99, 1.0, 0.97);
        let muted_color = Color::from_rgba(0.76, 0.79, 0.86, 0.85);

        let menu_item = |label: &'static str, msg: Message| {
            button(text(label).size(12).color(title_color))
                .width(Length::Fill)
                .padding([7, 10])
                .style(move |_t, status| {
                    let bg_alpha = match status {
                        button::Status::Hovered | button::Status::Pressed => 0.14,
                        _ => 0.0,
                    };
                    button::Style {
                        background: Some(Background::Color(Color::from_rgba(
                            1.0, 1.0, 1.0, bg_alpha,
                        ))),
                        text_color: title_color,
                        border: Border {
                            radius: 8.0.into(),
                            ..Default::default()
                        },
                        ..Default::default()
                    }
                })
                .on_press(msg)
        };

        let mut items = column![
            container(
                column![
                    text(truncate_label(&track.title, 28))
                        .size(12)
                        .color(title_color),
                    text(truncate_label(&artist_line, 30))
                        .size(11)
                        .color(muted_color),
                ]
                .spacing(2),
            )
            .padding([4, 10]),
            menu_item(
                "Phát ngay",
                if menu.use_up_next_radio {
                    Message::PlayTrackWithUpNext(track.clone())
                } else {
                    Message::PlayTrackList {
                        tracks: menu.context_tracks.clone(),
                        start_index: menu.track_index,
                    }
                }
            ),
            menu_item("Phát tiếp theo", Message::PlayNextTrack(track.clone())),
            menu_item(
                "Thêm vào danh sách chờ",
                Message::EnqueueTrack(track.clone())
            ),
            menu_item(
                "Bắt đầu Đài phát (Radio)",
                Message::StartRadio(track.id.clone())
            ),
            menu_item(
                if is_liked {
                    "Bỏ thích bài hát"
                } else {
                    "Thích bài hát"
                },
                Message::ToggleLikeTrack(track.clone())
            ),
        ]
        .spacing(2);

        if let Some(artist_id) = track.artist_refs.iter().find_map(|a| a.id.clone()) {
            items = items.push(menu_item(
                "Chuyển tới Nghệ sĩ",
                Message::OpenArtist(artist_id),
            ));
        }
        if let Some(album_id) = track.album.as_ref().and_then(|a| a.id.clone()) {
            items = items.push(menu_item("Chuyển tới Album", Message::OpenAlbum(album_id)));
        }
        items = items.push(menu_item(
            "Sao chép liên kết",
            Message::CopyTrackLink(track.id.clone()),
        ));

        let card = container(items)
            .width(240)
            .padding(8)
            .style(|_| container::Style {
                background: Some(Background::Color(Color::from_rgba(0.09, 0.10, 0.15, 0.96))),
                border: Border {
                    color: Color::from_rgba(1.0, 1.0, 1.0, 0.16),
                    width: 1.0,
                    radius: 14.0.into(),
                },
                shadow: Shadow {
                    color: Color::from_rgba(0.0, 0.0, 0.0, 0.52),
                    offset: Vector::new(0.0, 12.0),
                    blur_radius: 28.0,
                },
                ..Default::default()
            });

        let win_size = load_window_size();
        let x = menu
            .position
            .x
            .clamp(12.0, (win_size.width - 252.0).max(12.0));
        let y = menu
            .position
            .y
            .clamp(12.0, (win_size.height - 320.0).max(12.0));

        container(mouse_area(card).on_press(Message::NoOp))
            .padding(iced::Padding {
                top: y,
                left: x,
                right: 0.0,
                bottom: 0.0,
            })
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    }

    fn view_cover_background(&self, now: Instant, reveal: f32) -> Element<'_, Message> {
        let palette = self.current_palette(now);
        let dark_mode = !matches!(self.theme_mode, ThemeMode::Light);
        let eff_preset = self.effective_effect_preset();
        let low_res_animated = eff_preset == LyricEffectPreset::Full;

        Shader::new(GradientBgProgram {
            palette,
            reveal_alpha: reveal,
            dark_mode,
            time_secs: if low_res_animated {
                self.shader_elapsed_secs
            } else {
                0.0
            },
            low_res_animated,
        })
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
    }

    fn view_now_playing_overlay(&self, now: Instant, reveal: f32) -> Element<'_, Message> {
        let subtle_text = Color::from_rgba(1.0, 1.0, 1.0, 0.72 * reveal);
        let title_color = Color::from_rgba(1.0, 1.0, 1.0, 0.98 * reveal);

        let window_size = load_window_size();
        let metrics = &SHELL.layout.shell;
        let cover_sizes = &SHELL.size.now_playing;
        let drawer_width = if self.drawer_available() && self.right_drawer_open {
            self.right_drawer_width(now)
        } else {
            0.0
        };
        let stage_width = (window_size.width - drawer_width).max(360.0);
        let side = (stage_width * crate::theme_glass::NOW_PLAYING_COVER_FRACTION)
            .min(
                window_size.height
                    - SHELL.layout.player_bar_height
                    - SHELL.layout.title_bar_height
                    - crate::theme_glass::NOW_PLAYING_TEXT_RESERVE,
            )
            .clamp(cover_sizes.cover_min, cover_sizes.cover_max);

        let top_controls = row![
            button(
                row![
                    icon(IconKind::ChevronDown, IconTone::Light, 14.0),
                    text_semibold("Thu gọn").size(12).color(title_color),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            )
            .padding([6, 12])
            .style(|t, s| now_playing_top_btn_style(t, s, false))
            .on_press(Message::CloseNowPlaying),
            Space::with_width(Length::Fill),
            button(
                row![
                    icon(IconKind::Sparkles, IconTone::Light, 13.0),
                    text_semibold(if self.artwork_only_mode {
                        "Hiện lời"
                    } else {
                        "Chỉ ảnh bìa"
                    })
                    .size(12),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            )
            .padding([6, 12])
            .style(move |t, s| now_playing_top_btn_style(t, s, self.artwork_only_mode))
            .on_press(Message::ToggleArtworkOnly),
            button(
                row![
                    icon(IconKind::Sliders, IconTone::Light, 13.0),
                    text_semibold("Sóng nhạc").size(12),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            )
            .padding([6, 12])
            .style(move |t, s| now_playing_top_btn_style(t, s, self.visualizer_enabled))
            .on_press(Message::ToggleVisualizer),
            button(icon(IconKind::Settings, IconTone::Light, 14.0))
                .padding([7, 10])
                .style(|t, s| now_playing_top_btn_style(t, s, false))
                .on_press(Message::SelectSection(NavSection::Settings)),
        ]
        .spacing(8)
        .padding([metrics.gap, metrics.padding])
        .align_y(Alignment::Center);

        let media = row![
            button(
                text_semibold("Bài hát")
                    .size(SHELL.typography.scale.body)
                    .color(title_color)
            )
            .style(move |t, status| {
                glass_overlay_pill_style(t, status, self.media_mode == MediaMode::Audio, reveal)
            })
            .on_press(Message::SetMediaMode(MediaMode::Audio)),
            button(text("Video").size(SHELL.typography.scale.body).color(
                if self.media_mode == MediaMode::Video {
                    title_color
                } else {
                    subtle_text
                }
            ))
            .style(move |t, status| {
                glass_overlay_pill_style(t, status, self.media_mode == MediaMode::Video, reveal)
            })
            .on_press(Message::SetMediaMode(MediaMode::Video)),
        ]
        .spacing(metrics.compact_gap);

        let cover_side = if self.app_theme == AppTheme::SpinningRecord {
            (side * 0.94).min(360.0)
        } else if self.artwork_only_mode {
            (side * 1.12).min(420.0)
        } else {
            side
        };
        let cover = self.view_large_cover(cover_side, reveal, now);
        let artwork = column![
            container(media)
                .width(Length::Fill)
                .align_x(Alignment::Center),
            cover,
            column![
                text_bold(truncate_label(&self.current_title, 52))
                    .size(SHELL.typography.scale.title)
                    .color(title_color),
                text(truncate_label(&self.current_artist, 54))
                    .size(SHELL.typography.scale.body)
                    .color(subtle_text),
            ]
            .width(Length::Fill)
            .align_x(if self.artwork_only_mode {
                Alignment::Center
            } else {
                Alignment::Start
            })
            .padding([0.0, metrics.padding])
            .spacing(metrics.compact_gap),
        ]
        .width(cover_side + 2.0 * metrics.padding)
        .align_x(Alignment::Center)
        .spacing(metrics.gap);

        let main_columns: Element<'_, Message> = if self.artwork_only_mode {
            container(artwork)
                .width(Length::Fill)
                .height(Length::Fill)
                .center_x(Length::Fill)
                .center_y(Length::Fill)
                .into()
        } else {
            let lyric_width =
                (stage_width - cover_side - 4.0 * metrics.padding - metrics.section_gap)
                    .clamp(280.0, cover_sizes.lyric_max_width);
            let lyrics =
                self.view_now_playing_lyrics(now, reveal, title_color, subtle_text, lyric_width);
            let artwork_col = container(artwork)
                .height(Length::Fill)
                .padding([metrics.gap, metrics.padding])
                .align_y(Alignment::Center);
            container(
                row![artwork_col, lyrics]
                    .spacing(metrics.section_gap)
                    .width(Length::Fill)
                    .height(Length::Fill),
            )
            .padding([0.0, metrics.padding])
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
        };

        let mut overlay_col = column![top_controls, main_columns]
            .width(Length::Fill)
            .height(Length::Fill);
        if self.visualizer_enabled {
            overlay_col = overlay_col.push(self.view_audio_visualizer(now, reveal));
        }

        let foreground: Element<'_, Message> = overlay_col.into();
        let backdrop_shader = (self.app_theme.uses_animated_backdrop()
            || self.surface_style == SurfaceStyle::Glass)
            && self.theme_mode == ThemeMode::Light;
        if backdrop_shader {
            stack![self.view_cover_background(now, reveal), foreground]
                .width(Length::Fill)
                .height(Length::Fill)
                .into()
        } else {
            foreground
        }
    }

    fn view_current_cover(&self, size: f32, reveal: f32, large: bool) -> Element<'_, Message> {
        let small_handle = self
            .current_thumb_url
            .as_ref()
            .and_then(|url| self.thumbnails.get(url));
        let large_handle = self.current_large_cover.as_ref().map(|art| &art.handle);
        if let Some(handle) = large_handle.or(small_handle) {
            image(handle.clone())
                .width(size)
                .height(size)
                .content_fit(ContentFit::Cover)
                .opacity(reveal)
                .into()
        } else if large {
            now_playing_cover_placeholder(size, reveal)
        } else {
            thumb_placeholder(size)
        }
    }

    fn view_large_cover(&self, side: f32, reveal: f32, now: Instant) -> Element<'_, Message> {
        let progress = self.cover_reveal_started.map_or(1.0, |start| {
            ease_out_quint(
                (now.saturating_duration_since(start).as_secs_f32()
                    / Duration::from_millis(SHELL.motion.duration_ms.standard).as_secs_f32())
                .clamp(0.0, 1.0),
            )
        });
        let glow = self
            .cover_glow
            .as_ref()
            .filter(|_| self.effective_effect_preset() == LyricEffectPreset::Full);
        let background: Element<'_, Message> = if self.current_large_cover.is_some() {
            Space::new(side, side).into()
        } else {
            now_playing_cover_placeholder(side, reveal)
        };
        let mut art = stack![background];
        if progress < 1.0 {
            if let Some(thumb) = self
                .current_thumb_url
                .as_ref()
                .and_then(|url| self.thumbnails.get(url))
            {
                art = art.push(
                    image(thumb.clone())
                        .width(side)
                        .height(side)
                        .content_fit(ContentFit::Cover)
                        .opacity(reveal),
                );
            }
        }
        if let Some(cover) = &self.current_large_cover {
            let mut img = if self.app_theme == AppTheme::SpinningRecord {
                image(cover.vinyl_handle.as_ref().unwrap_or(&cover.handle).clone())
                    .width(side)
                    .height(side)
                    .content_fit(ContentFit::Cover)
                    .opacity(reveal * progress)
            } else {
                image(cover.handle.clone())
                    .width(side)
                    .height(side)
                    .content_fit(ContentFit::Cover)
                    .opacity(reveal * progress)
            };
            if self.app_theme == AppTheme::SpinningRecord {
                img = img.rotation(iced::Rotation::Floating(iced::Radians(
                    self.vinyl_angle_rad,
                )));
            }
            art = art.push(img);
        } else if let Some(thumb) = self
            .current_thumb_url
            .as_ref()
            .and_then(|url| self.thumbnails.get(url))
        {
            art = art.push(
                image(thumb.clone())
                    .width(side)
                    .height(side)
                    .content_fit(ContentFit::Cover)
                    .opacity(reveal),
            );
        }
        let bloom = SHELL.layout.shell.padding;
        let extent = side + 2.0 * bloom;
        let art = container(art.width(side).height(side)).center(extent);
        if let Some(glow) = glow {
            stack![
                Space::new(extent, extent),
                image(glow.clone())
                    .width(extent)
                    .height(extent)
                    .opacity(reveal * progress),
                art,
            ]
            .into()
        } else {
            art.into()
        }
    }

    fn view_now_playing_lyrics(
        &self,
        now: Instant,
        reveal: f32,
        title_color: Color,
        subtle_text: Color,
        lyric_width: f32,
    ) -> Element<'_, Message> {
        let eff_preset = self.effective_effect_preset();
        let tokens = &SHELL.typography.lyric;
        let metrics = &SHELL.layout.shell;
        let size_delta = f32::from(self.app_config.lyrics.size_step.clamp(-3, 4))
            * crate::theme_glass::LYRIC_FONT_STEP_PX;
        let viewport_height = self.lyrics_viewport.map_or(
            load_window_size().height
                - SHELL.layout.player_bar_height
                - SHELL.layout.title_bar_height,
            |viewport| viewport.bounds().height,
        );
        let mut blur_cache = self.lyric_blur.borrow_mut();

        let lyrics_body: Element<'_, Message> = if let Some(ref doc) = self.current_lyrics {
            let display_pos = self.current_display_position_secs(now);
            let pos_ms = if display_pos.is_finite() && display_pos > 0.0 {
                (display_pos * 1000.0).round() as u64
            } else {
                0
            };
            let effective_ms = {
                let clamped = i64::try_from(pos_ms).unwrap_or(i64::MAX);
                let shifted = clamped.saturating_add(doc.offset_ms);
                if shifted <= 0 {
                    0
                } else {
                    shifted as u64
                }
            };
            let active_idx = doc.active_line_index(pos_ms);

            let top_padding = if doc.format == LyricFormat::Plain {
                metrics.padding
            } else {
                (viewport_height * tokens.anchor_from_top
                    - (tokens.active_size + size_delta) * 0.75)
                    .max(0.0)
            };
            let mut list = column![Space::with_height(top_padding)]
                .spacing(crate::theme_glass::LYRIC_LINE_SPACING)
                .width(Length::Fill);
            if doc.format == LyricFormat::Plain {
                for line in &doc.lines {
                    let has_rm = line.roman.is_some();
                    let has_tr = line.translation.is_some();
                    let show_rm = self.lyric_layers.show_translit && has_rm;
                    let show_tr = self.lyric_layers.show_translation && has_tr;
                    let show_orig = self.lyric_layers.show_original || (!show_rm && !show_tr);

                    let mut line_col = column![].spacing(4);
                    if show_orig {
                        line_col = line_col.push(
                            text_semibold(line.text.as_str())
                                .size(22)
                                .color(Color::from_rgba(1.0, 1.0, 1.0, 0.88 * reveal)),
                        );
                    }
                    if show_rm {
                        if let Some(ref rm) = line.roman {
                            line_col =
                                line_col.push(text(rm.as_str()).size(14).color(Color::from_rgba(
                                    1.0,
                                    1.0,
                                    1.0,
                                    0.58 * reveal,
                                )));
                        }
                    }
                    if show_tr {
                        if let Some(ref tr) = line.translation {
                            line_col =
                                line_col.push(text(tr.as_str()).size(14).color(Color::from_rgba(
                                    1.0,
                                    1.0,
                                    1.0,
                                    0.64 * reveal,
                                )));
                        }
                    }
                    list = list.push(line_col);
                }
            } else {
                for (idx, line) in doc.lines.iter().enumerate() {
                    let is_active = active_idx == Some(idx);
                    let distance = active_idx.map_or(4, |active| active.abs_diff(idx)).min(4);
                    let spicy_align = self.app_theme == AppTheme::Spicy;
                    let active_boost =
                        if matches!(self.app_theme, AppTheme::AppleMusic | AppTheme::Spicy) {
                            2.0
                        } else {
                            0.0
                        };
                    let font_size = (if is_active {
                        tokens.active_size + active_boost
                    } else {
                        tokens.inactive_size
                    } + size_delta) as u16;
                    let roman_size = tokens.romanization_scale * f32::from(font_size);
                    let translation_size = if is_active {
                        tokens.translation_active_size
                    } else {
                        tokens.translation_inactive_size
                    };
                    let text_alpha = if is_active {
                        1.0
                    } else if self.lyrics_manual_until.is_some() {
                        0.74
                    } else if eff_preset == LyricEffectPreset::Off {
                        0.52
                    } else {
                        tokens.opacity_by_distance[distance]
                    } * reveal;
                    let line_color = Color::from_rgba(1.0, 1.0, 1.0, text_alpha);
                    let blurred = eff_preset == LyricEffectPreset::Full
                        && !is_active
                        && active_idx.is_some()
                        && self.lyrics_manual_until.is_none()
                        && active_idx.is_some_and(|active| active.abs_diff(idx) <= 8);
                    let mut render_blur = |text: &str, size: u16, opacity: f32, bold: bool| {
                        if !blurred {
                            return None;
                        }
                        blur_cache
                            .get(
                                text,
                                self.ui_font,
                                size,
                                (lyric_width - metrics.padding * 2.0).max(1.0) as u16,
                                distance,
                                bold,
                            )
                            .map(|raster| {
                                image(raster.handle)
                                    .width(raster.width)
                                    .height(raster.height)
                                    .opacity(opacity)
                            })
                    };
                    let has_rm =
                        line.roman.is_some() || line.words.iter().any(|w| w.roman.is_some());
                    let has_tr = line.translation.is_some();
                    let show_rm = self.lyric_layers.show_translit && has_rm;
                    let show_tr = self.lyric_layers.show_translation && has_tr;
                    let show_orig = self.lyric_layers.show_original || (!show_rm && !show_tr);

                    let mut line_col =
                        column![]
                            .spacing(4)
                            .width(Length::Fill)
                            .align_x(if spicy_align {
                                Alignment::End
                            } else {
                                Alignment::Start
                            });
                    let h_align = if spicy_align {
                        iced::alignment::Horizontal::Right
                    } else {
                        iced::alignment::Horizontal::Left
                    };

                    if show_orig {
                        if is_active
                            && eff_preset == LyricEffectPreset::Full
                            && doc.format == LyricFormat::WordSynced
                            && !line.words.is_empty()
                        {
                            let direct_len: usize = line.words.iter().map(|w| w.text.len()).sum();
                            let insert_space = direct_len < line.text.len();
                            let mut words = row![].align_y(Alignment::Center);
                            for (index, word) in line.words.iter().enumerate() {
                                if insert_space && index > 0 {
                                    let previous = &line.words[index - 1];
                                    if !previous.text.ends_with(char::is_whitespace)
                                        && !word.text.starts_with(char::is_whitespace)
                                    {
                                        words = words.push(Space::with_width(
                                            f32::from(font_size)
                                                * crate::theme_glass::LYRIC_WORD_GAP_EM,
                                        ));
                                    }
                                }
                                let color = word_span_color(
                                    word_highlight_progress(word, effective_ms),
                                    reveal,
                                    true,
                                );
                                words = words.push(
                                    text_bold(word.text.as_str()).size(font_size).color(color),
                                );
                            }
                            line_col = line_col.push(words.wrap());
                        } else if is_active {
                            line_col = line_col.push(
                                text_bold(line.text.as_str())
                                    .size(font_size)
                                    .color(line_color)
                                    .align_x(h_align),
                            );
                        } else if !spicy_align {
                            if let Some(image) =
                                render_blur(&line.text, font_size, text_alpha, true)
                            {
                                line_col = line_col.push(image);
                            } else {
                                line_col = line_col.push(
                                    text_semibold(line.text.as_str())
                                        .size(font_size)
                                        .color(line_color)
                                        .align_x(h_align),
                                );
                            }
                        } else {
                            line_col = line_col.push(
                                text_semibold(line.text.as_str())
                                    .size(font_size)
                                    .color(line_color)
                                    .align_x(h_align),
                            );
                        }
                    }

                    if show_rm {
                        let any_word_roman = line.words.iter().any(|w| w.roman.is_some());
                        if is_active
                            && eff_preset == LyricEffectPreset::Full
                            && doc.format == LyricFormat::WordSynced
                            && any_word_roman
                        {
                            let words = row(line.words.iter().filter_map(|word| {
                                let roman = word.roman.as_deref()?;
                                let color = word_span_color(
                                    word_highlight_progress(word, effective_ms),
                                    reveal,
                                    false,
                                );
                                Some(text(roman).size(roman_size).color(color).into())
                            }))
                            .spacing(roman_size * crate::theme_glass::LYRIC_WORD_GAP_EM)
                            .align_y(Alignment::Center)
                            .wrap();
                            line_col = line_col.push(words);
                        } else if let Some(ref rm) = line.roman {
                            let rm_alpha = text_alpha * 0.86;
                            if let Some(image) = render_blur(rm, roman_size as u16, rm_alpha, false)
                            {
                                line_col = line_col.push(image);
                            } else {
                                line_col = line_col.push(
                                    text(rm.as_str())
                                        .size(roman_size)
                                        .color(Color::from_rgba(1.0, 1.0, 1.0, rm_alpha)),
                                );
                            }
                        }
                    }

                    if let Some(tr) = line.translation.as_ref().filter(|_| show_tr) {
                        let tr_alpha = text_alpha * 0.74;
                        if let Some(image) =
                            render_blur(tr, translation_size as u16, tr_alpha, false)
                        {
                            line_col = line_col.push(image);
                        } else {
                            line_col = line_col.push(
                                text(tr.as_str())
                                    .size(translation_size)
                                    .color(Color::from_rgba(1.0, 1.0, 1.0, tr_alpha)),
                            );
                        }
                    }
                    let row_btn = button(line_col)
                        .width(Length::Fill)
                        .padding([6, 10])
                        .style(move |_theme, status| {
                            let bg_alpha = if matches!(
                                status,
                                button::Status::Hovered | button::Status::Pressed
                            ) {
                                0.07 * reveal
                            } else {
                                0.0
                            };
                            button::Style {
                                background: Some(Background::Color(Color::from_rgba(
                                    1.0, 1.0, 1.0, bg_alpha,
                                ))),
                                text_color: line_color,
                                border: Border {
                                    radius: 12.0.into(),
                                    ..Default::default()
                                },
                                ..Default::default()
                            }
                        })
                        .on_press(Message::SeekToLyricLine(line.start_ms));
                    list = list.push(container(row_btn).id(lyric_row_id(idx)));
                }
            }
            if doc.format != LyricFormat::Plain {
                list = list.push(Space::with_height(
                    viewport_height * (1.0 - tokens.anchor_from_top),
                ));
            }

            track_lyric_scroll(
                scrollable(container(list).width(Length::Fill).padding(iced::Padding {
                    top: (1.0 - reveal) * 20.0,
                    right: 24.0,
                    bottom: 0.0,
                    left: 24.0,
                }))
                .id(self.lyrics_scroll_id.clone())
                .on_scroll(|viewport| Message::LyricViewport {
                    viewport,
                    manual: false,
                })
                .style(glass_scrollable_style)
                .width(Length::Fill)
                .height(Length::Fill),
            )
        } else {
            let status_msg =
                self.lyrics_status
                    .as_deref()
                    .unwrap_or(if self.current_track_id.is_some() {
                        "Đang tìm lời bài hát..."
                    } else {
                        "Chọn một bài hát để xem lời đồng bộ."
                    });

            let mut empty_col = column![
                Space::with_height(Length::Fill),
                text_semibold(status_msg).size(18).color(subtle_text),
            ]
            .spacing(12)
            .align_x(Alignment::Center);

            if self.current_track_id.is_some() && !self.lyrics_loading {
                empty_col = empty_col.push(
                    button(text("Thử tìm lại").size(13).color(title_color))
                        .padding([7, 16])
                        .style(move |t, s| glass_overlay_pill_style(t, s, false, reveal))
                        .on_press(Message::RetryLyrics),
                );
            }
            empty_col = empty_col.push(Space::with_height(Length::Fill));
            container(empty_col)
                .width(Length::Fill)
                .height(Length::Fill)
                .align_x(Alignment::Center)
                .into()
        };

        let control = |label, message, selected| {
            button(
                text_semibold(label)
                    .size(SHELL.typography.scale.caption)
                    .color(title_color),
            )
            .padding([metrics.compact_gap, metrics.gap])
            .style(move |_, status| better_lyrics_menu_item_style(status, selected, reveal))
            .on_press(message)
        };
        let toolbar = row![
            Space::with_width(Length::Fill),
            control(
                "Công cụ lời",
                Message::ToggleLyricsSettingsPopup,
                self.lyrics_settings_open || self.lyrics_provider_menu_open
            ),
        ];
        let mut panel = column![toolbar].spacing(metrics.compact_gap);
        if self.lyrics_provider_menu_open {
            panel = panel.push(self.view_lyrics_provider_menu(reveal));
        } else if self.lyrics_settings_open {
            panel = panel.push(self.view_lyrics_settings_popup(reveal, title_color, subtle_text));
        }
        panel = panel.push(lyrics_body);
        if self.lyrics_manual_until.is_some() {
            panel = panel.push(row![
                Space::with_width(Length::Fill),
                control("Tiếp tục cuộn tự động", Message::ResumeLyricScroll, true),
            ]);
        }
        container(panel)
            .width(Length::Fill)
            .height(Length::Fill)
            .max_width(SHELL.size.now_playing.lyric_max_width)
            .padding(metrics.gap)
            .into()
    }

    fn view_lyrics_provider_menu(&self, reveal: f32) -> Element<'_, Message> {
        let metrics = &SHELL.layout.shell;
        let mut options = vec![
            None,
            Some("betterlyrics"),
            Some("binilyrics"),
            Some("unison"),
            Some("lrclib"),
            Some("ytm"),
        ];
        if self.unofficial_lyrics_enabled {
            options.extend([Some("qq"), Some("netease"), Some("kugou")]);
        }
        let list = row(options.into_iter().map(|provider| {
            let selected = self.preferred_lyrics_provider.as_deref() == provider;
            button(
                text_semibold(lyrics_provider_label(provider)).size(SHELL.typography.scale.caption),
            )
            .padding([metrics.compact_gap, metrics.gap])
            .style(move |_, status| better_lyrics_menu_item_style(status, selected, reveal))
            .on_press(Message::SelectLyricsProvider(provider.map(str::to_string)))
            .into()
        }))
        .spacing(metrics.compact_gap)
        .wrap();
        container(
            column![
                text("Nguồn lời")
                    .size(SHELL.typography.scale.caption)
                    .color(Color::WHITE),
                list
            ]
            .spacing(metrics.compact_gap),
        )
        .padding(metrics.gap)
        .style(move |_| better_lyrics_menu_style(reveal))
        .into()
    }

    fn view_lyrics_settings_popup(
        &self,
        reveal: f32,
        title: Color,
        muted: Color,
    ) -> Element<'_, Message> {
        let metrics = &SHELL.layout.shell;
        let sizes = &SHELL.typography.scale;
        let chip = |label: String, message, selected| {
            button(text_semibold(label).size(sizes.caption).color(title))
                .padding([metrics.compact_gap, metrics.gap])
                .style(move |_, status| better_lyrics_menu_item_style(status, selected, reveal))
                .on_press(message)
        };
        let actual = self
            .current_lyrics
            .as_ref()
            .map(|doc| lyrics_provider_label(Some(&doc.provider)));
        let label = format!(
            "Nguồn · {}",
            actual.unwrap_or_else(|| lyrics_provider_label(
                self.preferred_lyrics_provider.as_deref()
            ))
        );
        let offset_ms = self.current_lyrics.as_ref().map_or(0, |doc| doc.offset_ms);
        let offset = format!("{:+.1} s", offset_ms as f64 / 1000.0).replace('.', ",");
        let step = crate::theme_glass::LYRIC_OFFSET_STEP_MS;
        let controls = column![
            row![
                chip(label, Message::ToggleLyricsProviderMenu, false),
                chip("−".into(), Message::AdjustLyricOffset(-step), false),
                chip(offset, Message::ResetLyricOffset, offset_ms != 0),
                chip("+".into(), Message::AdjustLyricOffset(step), false),
            ]
            .spacing(metrics.compact_gap)
            .wrap(),
            row![
                chip(
                    "Gốc".into(),
                    Message::ToggleLyricLayer(LyricLayerKind::Original),
                    self.lyric_layers.show_original
                ),
                chip(
                    "Phiên âm".into(),
                    Message::ToggleLyricLayer(LyricLayerKind::Translit),
                    self.lyric_layers.show_translit
                ),
                chip(
                    "Dịch".into(),
                    Message::ToggleLyricLayer(LyricLayerKind::Translation),
                    self.lyric_layers.show_translation
                ),
            ]
            .spacing(metrics.compact_gap)
            .wrap(),
            row![
                text("Cỡ chữ").size(sizes.caption).color(muted),
                chip("A−".into(), Message::ChangeLyricFontSize(-1), false),
                chip("A+".into(), Message::ChangeLyricFontSize(1), false),
            ]
            .spacing(metrics.compact_gap)
            .align_y(Alignment::Center),
        ]
        .spacing(metrics.compact_gap);
        container(controls)
            .padding(metrics.gap)
            .style(move |_| better_lyrics_menu_style(reveal))
            .into()
    }

    fn shell_icon(
        &self,
        kind: IconKind,
        label: &'static str,
        selected: bool,
        action: Option<Message>,
    ) -> Element<'_, Message> {
        let tone = match (kind, action.is_some(), self.theme_mode == ThemeMode::Light) {
            (IconKind::HeartFilled, _, _) => IconTone::ShellFavorite,
            (_, false, true) => IconTone::MutedLight,
            (_, false, false) => IconTone::MutedDark,
            (_, true, true) => IconTone::Dark,
            (_, true, false) => IconTone::Light,
        };
        let size = SHELL.size.hit_target_min;
        let mut icon_size = SHELL.layout.shell.icon_size;
        if kind == IconKind::HeartFilled {
            if let Some(start) = self.favorite_pulse_start {
                let duration = Duration::from_millis(SHELL.motion.duration_ms.micro);
                let progress =
                    (start.elapsed().as_secs_f32() / duration.as_secs_f32()).clamp(0.0, 1.0);
                icon_size +=
                    SHELL.layout.shell.compact_gap * (std::f32::consts::PI * progress).sin();
            }
        }
        tooltip(
            button(
                container(icon(kind, tone, icon_size))
                    .width(size)
                    .height(size)
                    .center_x(size)
                    .center_y(size),
            )
            .padding(0)
            .style(move |theme, status| shell_control_style(theme, status, selected))
            .on_press_maybe(action),
            container(text(label).size(SHELL.typography.scale.caption))
                .padding(SHELL.layout.shell.compact_gap)
                .style(settings_card_style),
            tooltip::Position::FollowCursor,
        )
        .into()
    }

    fn view_title_bar(&self) -> Element<'_, Message> {
        let layout = &SHELL.layout;
        let t = &layout.shell;
        let font = &SHELL.typography.scale;
        let drag = || {
            mouse_area(Space::new(Length::Fill, layout.title_bar_height))
                .on_press(Message::WindowControl(WindowControl::Drag))
        };
        let brand = mouse_area(text_bold("YouRust").size(font.subtitle))
            .on_press(Message::WindowControl(WindowControl::Drag));
        let close = self.shell_icon(
            IconKind::Close,
            "Đóng",
            false,
            Some(Message::WindowControl(WindowControl::Close)),
        );
        let minimize = self.shell_icon(
            IconKind::Minimize,
            "Thu nhỏ",
            false,
            Some(Message::WindowControl(WindowControl::Minimize)),
        );
        let maximize = self.shell_icon(
            IconKind::Maximize,
            "Phóng to / Khôi phục",
            false,
            Some(Message::WindowControl(WindowControl::Maximize)),
        );

        if self.mini_mode {
            let expand = self.shell_icon(
                IconKind::Mini,
                "Mở cửa sổ chính",
                false,
                Some(Message::ToggleMiniPlayer),
            );
            return row![brand, drag(), expand, minimize, close]
                .padding([0.0, t.padding])
                .spacing(t.gap)
                .height(layout.title_bar_height)
                .align_y(Alignment::Center)
                .into();
        }

        let navigation = if self.now_playing_open {
            row![
                brand,
                self.shell_icon(
                    IconKind::ChevronDown,
                    "Thu gọn Đang phát",
                    false,
                    Some(Message::CloseNowPlaying),
                ),
            ]
        } else {
            row![
                brand,
                self.shell_icon(
                    IconKind::ChevronLeft,
                    "Quay lại",
                    false,
                    (self.shell_history_index > 0).then_some(Message::NavigateHistory(false)),
                ),
                self.shell_icon(
                    IconKind::ChevronRight,
                    "Tiến tới",
                    false,
                    (self.shell_history_index + 1 < self.shell_history.len())
                        .then_some(Message::NavigateHistory(true)),
                ),
                self.shell_icon(
                    IconKind::Refresh,
                    "Tải lại",
                    false,
                    (!self.loading_page && !self.searching).then_some(Message::RefreshCurrentPage),
                ),
            ]
        };
        let left = navigation
            .push(drag())
            .spacing(t.compact_gap)
            .width(t.title_side_width)
            .align_y(Alignment::Center);

        let search_width =
            (load_window_size().width - 2.0 * (t.title_side_width + t.padding) - 96.0)
                .clamp(160.0, SHELL.size.top_bar.search_width_max);
        let center: Element<'_, Message> = if self.now_playing_open {
            drag().into()
        } else {
            row![
                drag(),
                container(
                    text_input("Tìm bài hát, nghệ sĩ, album…", &self.search_query)
                        .on_input(Message::SearchInputChanged)
                        .on_submit(Message::SubmitSearch)
                        .style(shell_search_style)
                        .padding([t.compact_gap, t.section_gap])
                        .size(font.body)
                        .width(Length::Fill),
                )
                .width(search_width),
                button(text_semibold("Lệnh Ctrl+K").size(font.caption))
                    .padding([6, 12])
                    .style(command_trigger_btn_style)
                    .on_press(Message::OpenCommandPalette),
                drag(),
            ]
            .spacing(8)
            .width(Length::Fill)
            .align_y(Alignment::Center)
            .into()
        };

        let mini_btn = self.shell_icon(
            IconKind::Mini,
            "Thu gọn Mini Player (Ctrl+M)",
            false,
            Some(Message::ToggleMiniPlayer),
        );

        let avatar_tone = if self.theme_mode == ThemeMode::Light {
            IconTone::Dark
        } else {
            IconTone::Light
        };
        let avatar_tip = if self.auth_status.signed_in {
            "Tài khoản · Đã đăng nhập (Mở Cài đặt)"
        } else {
            "Tài khoản & Cài đặt"
        };
        let signed_in = self.auth_status.signed_in;
        let account: Element<'_, Message> = tooltip(
            button(
                container(icon(IconKind::Person, avatar_tone, 16.0))
                    .center_x(34.0)
                    .center_y(34.0),
            )
            .padding(0)
            .style(move |theme, status| avatar_circle_btn_style(theme, status, signed_in))
            .on_press(Message::OpenSettingsTab(SettingsTab::Account)),
            container(text(avatar_tip).size(font.caption))
                .padding(t.compact_gap)
                .style(settings_card_style),
            tooltip::Position::Bottom,
        )
        .into();
        let right = row![drag(), mini_btn, account, minimize, maximize, close]
            .spacing(t.compact_gap)
            .width(t.title_side_width)
            .align_y(Alignment::Center);

        row![left, center, right]
            .height(layout.title_bar_height)
            .width(Length::Fill)
            .align_y(Alignment::Center)
            .padding([0.0, t.padding])
            .into()
    }

    fn view_sidebar(&self) -> Element<'_, Message> {
        let t = &SHELL.layout.shell;
        let font = &SHELL.typography.scale;
        let collapsed = self.sidebar_collapsed();
        let tone = if self.theme_mode == ThemeMode::Light {
            IconTone::Dark
        } else {
            IconTone::Light
        };
        let item = |kind, label: &'_ str, selected, action| {
            let graphic: Element<'_, Message> = if kind == IconKind::HeartFilled {
                container(icon(kind, IconTone::ShellFavorite, t.icon_size))
                    .center_x(t.avatar_size)
                    .center_y(t.avatar_size)
                    .style(shell_avatar_style)
                    .into()
            } else {
                icon(kind, tone, t.icon_size)
            };
            let content: Element<'_, Message> = if collapsed {
                container(graphic).center_x(Length::Fill).into()
            } else {
                row![graphic, text(label.to_owned()).size(font.body)]
                    .spacing(t.gap)
                    .align_y(Alignment::Center)
                    .into()
            };
            tooltip(
                button(content)
                    .width(Length::Fill)
                    .height(SHELL.size.hit_target_min)
                    .clip(true)
                    .padding([t.compact_gap, t.gap])
                    .style(move |theme, status| shell_control_style(theme, status, selected))
                    .on_press(action),
                container(text(label.to_owned()).size(font.caption))
                    .padding(t.compact_gap)
                    .style(settings_card_style),
                tooltip::Position::Right,
            )
        };
        let is_section = |section| {
            !self.now_playing_open
                && self.section == section
                && matches!(self.detail, DetailView::None)
        };
        let mut nav = column![].spacing(t.compact_gap);
        for section in NavSection::DISCOVER
            .into_iter()
            .chain(NavSection::LIBRARY.into_iter().take(1))
        {
            nav = nav.push(item(
                section.icon_kind(),
                section.label(),
                is_section(section),
                Message::SelectSection(section),
            ));
        }
        if !collapsed {
            nav = nav.push(
                container(text_semibold("DANH SÁCH PHÁT").size(font.caption))
                    .padding(iced::padding::top(t.section_gap).left(t.gap)),
            );
        }
        nav = nav.push(item(
            IconKind::HeartFilled,
            "Nhạc đã thích",
            is_section(NavSection::Library) && self.library_tab == LibraryTab::Liked,
            Message::SelectLibraryTab(LibraryTab::Liked),
        ));
        nav = nav.push(item(
            IconKind::Playlists,
            "Playlist",
            is_section(NavSection::Playlists),
            Message::SelectSection(NavSection::Playlists),
        ));
        if !collapsed {
            if let Some(playlists) = self.library_playlists.as_ref() {
                for playlist in playlists {
                    let active = matches!(&self.detail, DetailView::Playlist(detail) if detail.id == playlist.id);
                    nav = nav.push(item(
                        IconKind::Playlists,
                        &playlist.title,
                        active,
                        Message::OpenPlaylist(playlist.id.clone()),
                    ));
                }
            }
        }
        let theme_kind = if self.theme_mode == ThemeMode::Light {
            IconKind::Moon
        } else {
            IconKind::Sun
        };
        let sidebar = column![
            scrollable(nav)
                .height(Length::Fill)
                .style(glass_scrollable_style),
            item(
                theme_kind,
                "Đổi sáng / tối",
                false,
                Message::ToggleThemeMode
            ),
            item(
                IconKind::Settings,
                "Cài đặt",
                is_section(NavSection::Settings),
                Message::SelectSection(NavSection::Settings)
            ),
        ]
        .spacing(t.compact_gap)
        .height(Length::Fill);

        container(sidebar)
            .width(self.sidebar_width())
            .height(Length::Fill)
            .padding([t.padding, t.gap])
            .style(|theme| shell_overlay_style(theme, SHELL.layout.overlay_alpha.sidebar))
            .into()
    }

    fn view_main_content(&self) -> Element<'_, Message> {
        let body: Element<'_, Message> = match self.detail {
            DetailView::Album(ref album) => self.view_album_detail(album),
            DetailView::Artist(ref artist) => self.view_artist_detail(artist),
            DetailView::Playlist(ref pl) => self.view_playlist_detail(pl),
            DetailView::None => match self.section {
                NavSection::Search => self.view_search_page(),
                NavSection::ListenNow => self.view_feed_page("Trang chủ", self.home_feed.as_ref()),
                NavSection::Browse => {
                    self.view_feed_page(self.section.label(), self.explore_feed.as_ref())
                }
                NavSection::Library => self.view_library_page(),
                NavSection::Playlists => self.view_playlists_page(),
                NavSection::Settings => self.view_settings_page(),
            },
        };

        let content: Element<'_, Message> =
            if self.manual_cookie_open && self.section != NavSection::Settings {
                let panel = self.view_manual_cookie_panel();
                column![panel, Space::with_height(14), body]
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .into()
            } else {
                body
            };

        let slide_offset = self
            .section_anim_start
            .map(|start| section_slide_offset(start.elapsed().as_secs_f32()))
            .unwrap_or(0.0);

        let inset = SHELL.layout.shell.content_inset;
        container(content)
            .width(Length::Fill)
            .height(Length::Fill)
            .padding(iced::Padding {
                top: inset + slide_offset,
                right: inset,
                bottom: inset,
                left: inset,
            })
            .into()
    }

    fn view_settings_page(&self) -> Element<'_, Message> {
        let avatar_tone = if self.theme_mode == ThemeMode::Light {
            IconTone::Dark
        } else {
            IconTone::Light
        };
        let auth_label = if self.auth_status.signed_in {
            let backend_name = self
                .auth_status
                .backend
                .map(|b| b.label())
                .unwrap_or("Credential Manager");
            format!("Đã đăng nhập an toàn ({backend_name})")
        } else {
            "Chưa đăng nhập — đăng nhập tài khoản Google test để đồng bộ thư viện, bài đã thích và playlist".to_string()
        };

        let mut account_col = column![row![
            container(icon(IconKind::Person, avatar_tone, 22.0))
                .center_x(48.0)
                .center_y(48.0)
                .style(shell_avatar_style),
            column![
                text_bold(if self.auth_status.signed_in {
                    "Tài khoản YouTube Music"
                } else {
                    "Khách (Chưa đăng nhập)"
                })
                .size(16),
                text(auth_label).size(12).style(|t| iced_text::Style {
                    color: Some(muted_text_color(t)),
                }),
            ]
            .spacing(4),
        ]
        .spacing(14)
        .align_y(Alignment::Center),]
        .spacing(14);

        if self.auth_status.signed_in {
            account_col = account_col.push(
                button(text_semibold("Đăng xuất").size(12))
                    .padding([8, 18])
                    .style(|t, s| glass_action_pill_style(t, s, false))
                    .on_press(Message::SignOut),
            );
        } else {
            let login_text = if self.auth_busy {
                "Đang mở cửa sổ đăng nhập..."
            } else {
                "Đăng nhập bằng WebView2"
            };
            let mut login_btn = button(text_semibold(login_text).size(12))
                .padding([8, 18])
                .style(|t, s| glass_action_pill_style(t, s, true));
            if !self.auth_busy {
                login_btn = login_btn.on_press(Message::StartWebViewLogin);
            }
            account_col = account_col.push(
                row![
                    login_btn,
                    button(text_semibold("Dán cookie thủ công").size(12))
                        .padding([8, 16])
                        .style(|t, s| glass_action_pill_style(t, s, false))
                        .on_press(Message::ToggleManualCookiePanel),
                ]
                .spacing(10)
                .align_y(Alignment::Center),
            );
        }
        if self.manual_cookie_open {
            account_col = account_col.push(self.view_manual_cookie_panel());
        }
        let account_card = container(account_col)
            .padding(20)
            .width(Length::Fill)
            .style(settings_card_style);

        let theme_tray = container(
            row![
                button(text_semibold("Hệ thống").size(12))
                    .padding([6, 14])
                    .style(move |t, s| {
                        apple_segmented_pill_style(t, s, self.theme_mode == ThemeMode::System)
                    })
                    .on_press(Message::SetThemeMode(ThemeMode::System)),
                button(text_semibold("Tối").size(12))
                    .padding([6, 14])
                    .style(move |t, s| {
                        apple_segmented_pill_style(t, s, self.theme_mode == ThemeMode::Dark)
                    })
                    .on_press(Message::SetThemeMode(ThemeMode::Dark)),
                button(text_semibold("Sáng").size(12))
                    .padding([6, 14])
                    .style(move |t, s| {
                        apple_segmented_pill_style(t, s, self.theme_mode == ThemeMode::Light)
                    })
                    .on_press(Message::SetThemeMode(ThemeMode::Light)),
            ]
            .spacing(3)
            .align_y(Alignment::Center),
        )
        .padding(3)
        .style(segmented_tray_style);

        let surface_tray = container(
            row![
                button(text_semibold("Kính mờ (Mặc định)").size(12))
                    .padding([6, 14])
                    .style(move |t, s| {
                        apple_segmented_pill_style(t, s, self.surface_style == SurfaceStyle::Glass)
                    })
                    .on_press(Message::SetSurfaceStyle(SurfaceStyle::Glass)),
                button(text_semibold("Phẳng nhẹ").size(12))
                    .padding([6, 14])
                    .style(move |t, s| {
                        apple_segmented_pill_style(t, s, self.surface_style == SurfaceStyle::Flat)
                    })
                    .on_press(Message::SetSurfaceStyle(SurfaceStyle::Flat)),
            ]
            .spacing(3)
            .align_y(Alignment::Center),
        )
        .padding(3)
        .style(segmented_tray_style);

        let font_row_1 = row(UiFont::ALL[..3].iter().map(|font| {
            let active = self.ui_font == *font;
            button(text_semibold(font.label()).size(12))
                .padding([6, 14])
                .style(move |t, s| glass_action_pill_style(t, s, active))
                .on_press(Message::SetUiFont(*font))
                .into()
        }))
        .spacing(8)
        .align_y(Alignment::Center);

        let font_row_2 = row(UiFont::ALL[3..].iter().map(|font| {
            let active = self.ui_font == *font;
            button(text_semibold(font.label()).size(12))
                .padding([6, 14])
                .style(move |t, s| glass_action_pill_style(t, s, active))
                .on_press(Message::SetUiFont(*font))
                .into()
        }))
        .spacing(8)
        .align_y(Alignment::Center);

        let theme_gallery = |slice: &[AppTheme]| {
            row(slice.iter().map(|preset| {
                let selected = self.app_theme == *preset;
                let swatches = preset.preview_swatches();
                let dots = row(swatches.into_iter().map(|hex| {
                    let c = Color::from_rgb(
                        ((hex >> 16) & 0xFF) as f32 / 255.0,
                        ((hex >> 8) & 0xFF) as f32 / 255.0,
                        (hex & 0xFF) as f32 / 255.0,
                    );
                    container(Space::new(12, 12))
                        .style(move |_| container::Style {
                            background: Some(Background::Color(c)),
                            border: Border {
                                radius: 999.0.into(),
                                width: 1.0,
                                color: Color::from_rgba(1.0, 1.0, 1.0, 0.24),
                            },
                            ..Default::default()
                        })
                        .into()
                }))
                .spacing(5)
                .align_y(Alignment::Center);

                button(
                    column![
                        row![
                            dots,
                            Space::with_width(Length::Fill),
                            text_semibold(if selected { "Đang dùng" } else { "" }).size(10),
                        ]
                        .align_y(Alignment::Center),
                        text_semibold(preset.label()).size(13),
                        text(preset.description())
                            .size(11)
                            .style(|t| iced_text::Style {
                                color: Some(muted_text_color(t)),
                            }),
                    ]
                    .spacing(4),
                )
                .padding([10, 12])
                .width(195)
                .style(move |t, s| theme_preview_card_style(t, s, selected))
                .on_press(Message::SetAppTheme(*preset))
                .into()
            }))
            .spacing(10)
            .align_y(Alignment::Center)
        };

        let visualizer_row = row![
            text("Sóng nhạc Now Playing (Visualizer)")
                .size(13)
                .width(240),
            container(
                row![
                    button(text_semibold("Bật").size(12))
                        .padding([6, 14])
                        .style(move |t, s| {
                            apple_segmented_pill_style(t, s, self.visualizer_enabled)
                        })
                        .on_press(Message::ToggleVisualizer),
                    button(text_semibold("Tắt").size(12))
                        .padding([6, 14])
                        .style(move |t, s| {
                            apple_segmented_pill_style(t, s, !self.visualizer_enabled)
                        })
                        .on_press(Message::ToggleVisualizer),
                ]
                .spacing(3),
            )
            .padding(3)
            .style(segmented_tray_style),
        ]
        .spacing(12)
        .align_y(Alignment::Center);

        let appearance_card = container(
            column![
                text_bold("Giao diện & Phong cách").size(16),
                row![text("Chủ đề").size(13).width(160), theme_tray,]
                    .spacing(12)
                    .align_y(Alignment::Center),
                column![
                    text("Bộ sưu tập 7 Theme").size(13),
                    theme_gallery(&AppTheme::ALL[..4]),
                    theme_gallery(&AppTheme::ALL[4..]),
                ]
                .spacing(8),
                row![text("Bề mặt").size(13).width(160), surface_tray,]
                    .spacing(12)
                    .align_y(Alignment::Center),
                visualizer_row,
                column![text("Phông chữ hệ thống").size(13), font_row_1, font_row_2,].spacing(8),
            ]
            .spacing(12),
        )
        .padding(18)
        .width(Length::Fill)
        .style(settings_card_style);

        let mut effect_row = row![
            button(text_semibold("Đầy đủ").size(12))
                .padding([6, 14])
                .style(move |t, s| {
                    glass_action_pill_style(t, s, self.effect_preset == LyricEffectPreset::Full)
                })
                .on_press(Message::SetLyricEffectPreset(LyricEffectPreset::Full)),
            button(text_semibold("Nhẹ").size(12))
                .padding([6, 14])
                .style(move |t, s| {
                    glass_action_pill_style(t, s, self.effect_preset == LyricEffectPreset::Light)
                })
                .on_press(Message::SetLyricEffectPreset(LyricEffectPreset::Light)),
            button(text_semibold("Tắt").size(12))
                .padding([6, 14])
                .style(move |t, s| {
                    glass_action_pill_style(t, s, self.effect_preset == LyricEffectPreset::Off)
                })
                .on_press(Message::SetLyricEffectPreset(LyricEffectPreset::Off)),
        ]
        .spacing(8)
        .align_y(Alignment::Center);
        if self.reduced_motion {
            effect_row = effect_row.push(
                text("(Đang theo cờ giảm chuyển động Windows -> Tắt)")
                    .size(11)
                    .style(|t| iced_text::Style {
                        color: Some(muted_text_color(t)),
                    }),
            );
        } else if self.battery_saver && self.effect_preset == LyricEffectPreset::Full {
            effect_row =
                effect_row.push(
                    text("(Pin yếu -> Nhẹ)")
                        .size(11)
                        .style(|t| iced_text::Style {
                            color: Some(muted_text_color(t)),
                        }),
                );
        }

        let layers_row = row![
            button(text_semibold("Gốc").size(12))
                .padding([6, 14])
                .style(move |t, s| glass_action_pill_style(t, s, self.lyric_layers.show_original))
                .on_press(Message::ToggleLyricLayer(LyricLayerKind::Original)),
            button(text_semibold("Phiên âm").size(12))
                .padding([6, 14])
                .style(move |t, s| glass_action_pill_style(t, s, self.lyric_layers.show_translit))
                .on_press(Message::ToggleLyricLayer(LyricLayerKind::Translit)),
            button(text_semibold("Dịch").size(12))
                .padding([6, 14])
                .style(move |t, s| {
                    glass_action_pill_style(t, s, self.lyric_layers.show_translation)
                })
                .on_press(Message::ToggleLyricLayer(LyricLayerKind::Translation)),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        let provider_options: [(&'static str, Option<&'static str>); 6] = [
            ("Tự động", None),
            ("Better Lyrics", Some("betterlyrics")),
            ("BiniLyrics", Some("binilyrics")),
            ("Unison", Some("unison")),
            ("LRCLIB", Some("lrclib")),
            ("YouTube", Some("ytm")),
        ];
        let provider_row = row(provider_options.into_iter().map(|(label, key)| {
            let active = self.preferred_lyrics_provider.as_deref() == key;
            button(text_semibold(label).size(12))
                .padding([6, 12])
                .style(move |t, s| glass_action_pill_style(t, s, active))
                .on_press(Message::SelectLyricsProvider(key.map(str::to_string)))
                .into()
        }))
        .spacing(6)
        .align_y(Alignment::Center);

        let unofficial_text = if self.unofficial_lyrics_enabled {
            "Nguồn mở rộng (QQ/NetEase/Kugou): Bật"
        } else {
            "Nguồn mở rộng (QQ/NetEase/Kugou): Tắt"
        };

        let lyrics_card = container(
            column![
                text_bold("Lời bài hát & Hiệu ứng").size(16),
                row![text("Hiệu ứng chuyển động").size(13).width(160), effect_row]
                    .spacing(12)
                    .align_y(Alignment::Center),
                row![text("Lớp hiển thị").size(13).width(160), layers_row]
                    .spacing(12)
                    .align_y(Alignment::Center),
                column![
                    text("Nguồn lời ưu tiên").size(13),
                    provider_row,
                    button(text_semibold(unofficial_text).size(12))
                        .padding([6, 14])
                        .style(move |t, s| {
                            glass_action_pill_style(t, s, self.unofficial_lyrics_enabled)
                        })
                        .on_press(Message::ToggleUnofficialLyricsProviders),
                ]
                .spacing(8),
            ]
            .spacing(12),
        )
        .padding(18)
        .width(Length::Fill)
        .style(settings_card_style);

        let (_, repeat_label) = playback_mode_icon(self.repeat_mode);
        let autoplay_text = if self.autoplay_enabled {
            "Tự phát radio: Bật"
        } else {
            "Tự phát radio: Tắt"
        };

        let playback_card = container(
            column![
                text_bold("Phát nhạc").size(16),
                row![
                    text("Chế độ mặc định").size(13).width(160),
                    button(text_semibold("Bài hát").size(12))
                        .padding([6, 14])
                        .style(move |t, s| {
                            glass_action_pill_style(t, s, self.media_mode == MediaMode::Audio)
                        })
                        .on_press(Message::SetMediaMode(MediaMode::Audio)),
                    button(text_semibold("Video").size(12))
                        .padding([6, 14])
                        .style(move |t, s| {
                            glass_action_pill_style(t, s, self.media_mode == MediaMode::Video)
                        })
                        .on_press(Message::SetMediaMode(MediaMode::Video)),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
                row![
                    text("Liên tục").size(13).width(160),
                    button(text_semibold(autoplay_text).size(12))
                        .padding([6, 14])
                        .style(move |t, s| glass_action_pill_style(t, s, self.autoplay_enabled))
                        .on_press(Message::ToggleAutoplay),
                    button(text_semibold(repeat_label).size(12))
                        .padding([6, 14])
                        .style(move |t, s| {
                            glass_action_pill_style(t, s, self.repeat_mode != RepeatMode::Off)
                        })
                        .on_press(Message::CycleRepeatMode),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            ]
            .spacing(12),
        )
        .padding(18)
        .width(Length::Fill)
        .style(settings_card_style);

        let system_card = container(
            column![
                text_bold("Tích hợp Windows & Phím tắt").size(16),
                text(format!(
                    "Khay hệ thống: {} · SMTC Media: {} · Phím tắt toàn cục: {} · Discord RPC: {}",
                    if self.app_config.platform.tray {
                        "Bật"
                    } else {
                        "Tắt"
                    },
                    if self.app_config.platform.smtc {
                        "Bật"
                    } else {
                        "Tắt"
                    },
                    if self.app_config.platform.global_hotkeys {
                        "Bật"
                    } else {
                        "Tắt"
                    },
                    if self.app_config.platform.discord_rpc {
                        "Bật"
                    } else {
                        "Tắt"
                    },
                ))
                .size(13),
                text("Phím tắt trong app: Ctrl+K mở Bảng lệnh nhanh · Ctrl+M thu gọn Mini Player · Esc đóng lớp phủ")
                    .size(12)
                    .style(|t| iced_text::Style {
                        color: Some(muted_text_color(t)),
                    }),
            ]
            .spacing(8),
        )
        .padding(18)
        .width(Length::Fill)
        .style(settings_card_style);

        let about_card = container(
            column![
                text_bold("Về ứng dụng").size(16),
                text("YouRust — trình phát nhạc bản địa cho Windows bằng Rust.").size(13),
                text("Dự án độc lập, không liên kết với YouTube/Google.")
                    .size(12)
                    .style(|t| iced_text::Style {
                        color: Some(muted_text_color(t)),
                    }),
            ]
            .spacing(6),
        )
        .padding(18)
        .width(Length::Fill)
        .style(settings_card_style);

        let tab_nav = column(SettingsTab::ALL.into_iter().map(|tab| {
            let active = self.settings_tab == tab;
            button(
                row![
                    icon(tab.icon_kind(), avatar_tone, 15.0),
                    text_semibold(tab.label()).size(13),
                ]
                .spacing(10)
                .align_y(Alignment::Center),
            )
            .width(Length::Fill)
            .padding([10, 12])
            .style(move |t, s| settings_nav_btn_style(t, s, active))
            .on_press(Message::SelectSettingsTab(tab))
            .into()
        }))
        .spacing(6)
        .width(215);

        let left_rail = column![
            text_bold("Cài đặt").size(26),
            text("Chia theo từng mục")
                .size(12)
                .style(|t| iced_text::Style {
                    color: Some(muted_text_color(t)),
                }),
            Space::with_height(6),
            tab_nav,
        ]
        .spacing(6)
        .width(215);

        let mut detail_col = column![
            text_bold(self.settings_tab.label()).size(22),
            text(self.settings_tab.subtitle())
                .size(12)
                .style(|t| iced_text::Style {
                    color: Some(muted_text_color(t)),
                }),
        ]
        .spacing(10)
        .width(Length::Fill);

        match self.settings_tab {
            SettingsTab::Account => {
                detail_col = detail_col.push(account_card);
            }
            SettingsTab::Appearance => {
                detail_col = detail_col.push(appearance_card);
            }
            SettingsTab::Playback => {
                detail_col = detail_col.push(playback_card);
            }
            SettingsTab::Lyrics => {
                detail_col = detail_col.push(lyrics_card);
            }
            SettingsTab::System => {
                detail_col = detail_col.push(system_card).push(about_card);
            }
        }

        row![
            left_rail,
            scrollable(detail_col)
                .style(glass_scrollable_style)
                .width(Length::Fill)
                .height(Length::Fill),
        ]
        .spacing(22)
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
    }

    fn view_manual_cookie_panel(&self) -> Element<'_, Message> {
        let input = text_input(
            "Dán cookie Netscape (cookies.txt) hoặc HTTP Cookie header...",
            &self.manual_cookie_input,
        )
        .on_input(Message::ManualCookieInputChanged)
        .on_submit(Message::SaveManualCookies)
        .style(glass_search_input_style)
        .padding(10)
        .width(Length::Fill);

        let controls = row![
            input,
            button(text("Lưu").size(13))
                .padding([8, 16])
                .style(|t, s| glass_action_pill_style(t, s, true))
                .on_press(Message::SaveManualCookies),
            button(text("Hủy").size(13))
                .padding([8, 16])
                .style(|t, s| glass_action_pill_style(t, s, false))
                .on_press(Message::ToggleManualCookiePanel),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        container(
            column![
                text("Dán cookie thủ công (dự phòng khi WebView2 bị chặn)").size(14),
                text("Cookie chỉ lưu cục bộ trong Credential Manager / DPAPI, không ghi vào log.")
                    .size(12)
                    .style(|t| iced_text::Style {
                        color: Some(muted_text_color(t)),
                    }),
                controls,
            ]
            .spacing(8),
        )
        .padding(16)
        .width(Length::Fill)
        .style(glass_hero_style)
        .into()
    }

    fn view_search_page(&self) -> Element<'_, Message> {
        let mut content = column![text_bold("Tìm kiếm").size(30)].spacing(14);

        if let Some(ref msg) = self.status_message {
            content = content.push(text(msg.as_str()).size(12).style(|t| iced_text::Style {
                color: Some(muted_text_color(t)),
            }));
        }

        if let Some(ref results) = self.search_results {
            let mut list = column![].spacing(18);

            if !results.tracks.is_empty() {
                list = list.push(text_bold("Bài hát").size(20));
                list = list.push(self.view_track_table_header());
                list = list.push(self.view_track_list(&results.tracks, true));
            }

            if !results.albums.is_empty() {
                list = list.push(text_bold("Album").size(20));
                list = list.push(self.view_album_shelf(&results.albums));
            }

            if !results.artists.is_empty() {
                list = list.push(text_bold("Nghệ sĩ").size(20));
                list = list.push(self.view_artist_shelf(&results.artists));
            }

            if results.tracks.is_empty() && results.albums.is_empty() && results.artists.is_empty()
            {
                list = list.push(self.view_empty_state_card(
                    IconKind::Search,
                    "Không tìm thấy kết quả phù hợp",
                    "Thử từ khóa khác hoặc kiểm tra chính tả tên bài hát, ca sĩ.",
                ));
            }

            content = content.push(
                scrollable(list)
                    .style(glass_scrollable_style)
                    .width(Length::Fill)
                    .height(Length::Fill),
            );
        } else if self.searching {
            content = content.push(self.view_loading_skeleton());
        } else {
            content = content.push(self.view_empty_state_card(
                IconKind::Search,
                "Khám phá âm nhạc tức thì",
                "Nhập tên bài hát, nghệ sĩ hoặc album để xem kết quả ngay trong lúc gõ.",
            ));
        }

        content.into()
    }

    fn view_feed_page<'a>(
        &'a self,
        title: &'a str,
        feed: Option<&'a HomeFeed>,
    ) -> Element<'a, Message> {
        let refresh_tone = if self.theme_mode == ThemeMode::Light {
            IconTone::Dark
        } else {
            IconTone::Light
        };
        let header = row![
            column![
                text_semibold(if title == "Trang chủ" {
                    "BẢNG TIN ÂM NHẠC"
                } else {
                    "XU HƯỚNG & THỂ LOẠI"
                })
                .size(11)
                .style(|t| iced_text::Style {
                    color: Some(muted_text_color(t)),
                }),
                text_bold(title).size(30),
            ]
            .spacing(2)
            .width(Length::Fill),
            button(
                container(icon(IconKind::Refresh, refresh_tone, 17.0))
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .align_x(Alignment::Center)
                    .align_y(Alignment::Center),
            )
            .width(36)
            .height(36)
            .padding(0)
            .style(|t, s| apple_transport_icon_btn_style(t, s, false))
            .on_press(Message::RefreshCurrentPage),
        ]
        .align_y(Alignment::Center);

        let mut content = column![header].spacing(14);
        if title == "Trang chủ" {
            let chips = row(HOME_MOODS.into_iter().map(|(label, query)| {
                let active =
                    self.selected_home_mood == query && self.section == NavSection::ListenNow;
                button(text_semibold(label).size(12))
                    .padding([6, 14])
                    .style(move |t, s| mood_chip_btn_style(t, s, active))
                    .on_press(Message::SelectHomeMood(query))
                    .into()
            }))
            .spacing(8)
            .align_y(Alignment::Center);
            content = content.push(
                scrollable(chips)
                    .direction(Direction::Horizontal(Scrollbar::default()))
                    .style(glass_scrollable_style)
                    .width(Length::Fill),
            );
        }
        if let Some(ref msg) = self.status_message {
            content = content.push(text(msg.as_str()).size(12).style(|t| iced_text::Style {
                color: Some(muted_text_color(t)),
            }));
        }

        if let Some(feed) = feed {
            if feed.sections.is_empty() {
                content = content.push(self.view_empty_state_card(
                    IconKind::ListenNow,
                    "Chưa có nội dung nổi bật",
                    "Nhấn Làm mới để tải lại đề xuất âm nhạc.",
                ));
            } else {
                let mut list = column![].spacing(20);
                for sec in &feed.sections {
                    list = list.push(text_bold(sec.title.as_str()).size(20));
                    if !sec.tracks.is_empty() {
                        list = list.push(self.view_track_table_header());
                        list = list.push(self.view_track_list(&sec.tracks, true));
                    }
                    if !sec.albums.is_empty() {
                        list = list.push(self.view_album_shelf(&sec.albums));
                    }
                    if !sec.playlists.is_empty() {
                        list = list.push(self.view_playlist_shelf(&sec.playlists));
                    }
                }
                content = content.push(
                    scrollable(list)
                        .style(glass_scrollable_style)
                        .width(Length::Fill)
                        .height(Length::Fill),
                );
            }
        } else if self.loading_page {
            content = content.push(self.view_loading_skeleton());
        } else {
            content = content.push(self.view_empty_state_card(
                IconKind::Browse,
                "Đang chờ dữ liệu",
                "Nhấn Làm mới để cập nhật bảng tin âm nhạc.",
            ));
        }

        content.into()
    }

    fn view_library_page(&self) -> Element<'_, Message> {
        let liked_active = self.library_tab == LibraryTab::Liked;
        let hist_active = self.library_tab == LibraryTab::History;

        let tab_tray = container(
            row![
                button(text_semibold("Bài đã thích").size(12))
                    .padding([6, 14])
                    .style(move |t, s| apple_segmented_pill_style(t, s, liked_active))
                    .on_press(Message::SelectLibraryTab(LibraryTab::Liked)),
                button(text_semibold("Lịch sử nghe").size(12))
                    .padding([6, 14])
                    .style(move |t, s| apple_segmented_pill_style(t, s, hist_active))
                    .on_press(Message::SelectLibraryTab(LibraryTab::History)),
            ]
            .spacing(3)
            .align_y(Alignment::Center),
        )
        .padding(3)
        .style(segmented_tray_style);

        let refresh_tone = if self.theme_mode == ThemeMode::Light {
            IconTone::Dark
        } else {
            IconTone::Light
        };
        let header = row![
            text_bold("Thư viện").size(30).width(Length::Fill),
            tab_tray,
            button(
                container(icon(IconKind::Refresh, refresh_tone, 17.0))
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .align_x(Alignment::Center)
                    .align_y(Alignment::Center),
            )
            .width(36)
            .height(36)
            .padding(0)
            .style(|t, s| apple_transport_icon_btn_style(t, s, false))
            .on_press(Message::RefreshCurrentPage),
        ]
        .spacing(10)
        .align_y(Alignment::Center);

        let mut content = column![header].spacing(14);
        if let Some(ref msg) = self.status_message {
            content = content.push(text(msg.as_str()).size(12).style(|t| iced_text::Style {
                color: Some(muted_text_color(t)),
            }));
        }

        if !self.auth_status.signed_in {
            content = content.push(self.view_empty_state_card(
                IconKind::Library,
                "Đăng nhập để xem Thư viện cá nhân",
                "Mở mục Cài đặt -> Tài khoản để Đăng nhập WebView2 hoặc Dán cookie và đồng bộ Bài đã thích, Lịch sử nghe.",
            ));
            return content.into();
        }

        let tracks_opt = match self.library_tab {
            LibraryTab::Liked => self.liked_playlist.as_ref().map(|p| &p.tracks),
            LibraryTab::History => self.history_tracks.as_ref(),
        };

        if let Some(tracks) = tracks_opt {
            if tracks.is_empty() {
                content = content.push(self.view_empty_state_card(
                    IconKind::Library,
                    "Danh sách hiện đang trống",
                    "Những bài hát bạn thích hoặc vừa nghe sẽ xuất hiện tại đây.",
                ));
            } else {
                let use_up_next = self.library_tab == LibraryTab::History;
                content = content.push(self.view_track_table_header());
                content = content.push(
                    scrollable(self.view_track_list(tracks, use_up_next))
                        .style(glass_scrollable_style)
                        .width(Length::Fill)
                        .height(Length::Fill),
                );
            }
        } else if self.loading_page {
            content = content.push(self.view_loading_skeleton());
        }

        content.into()
    }

    fn view_playlists_page(&self) -> Element<'_, Message> {
        let refresh_tone = if self.theme_mode == ThemeMode::Light {
            IconTone::Dark
        } else {
            IconTone::Light
        };
        let header = row![
            text_bold("Playlist").size(30).width(Length::Fill),
            button(
                container(icon(IconKind::Refresh, refresh_tone, 17.0))
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .align_x(Alignment::Center)
                    .align_y(Alignment::Center),
            )
            .width(36)
            .height(36)
            .padding(0)
            .style(|t, s| apple_transport_icon_btn_style(t, s, false))
            .on_press(Message::RefreshCurrentPage),
        ]
        .align_y(Alignment::Center);

        let mut content = column![header].spacing(14);
        if let Some(ref msg) = self.status_message {
            content = content.push(text(msg.as_str()).size(12).style(|t| iced_text::Style {
                color: Some(muted_text_color(t)),
            }));
        }

        if !self.auth_status.signed_in {
            content = content.push(self.view_empty_state_card(
                IconKind::Playlists,
                "Đăng nhập để xem Playlist cá nhân",
                "Mở mục Cài đặt -> Tài khoản để kết nối và tải toàn bộ playlist của bạn.",
            ));
            return content.into();
        }

        if let Some(ref playlists) = self.library_playlists {
            if playlists.is_empty() {
                content = content.push(self.view_empty_state_card(
                    IconKind::Playlists,
                    "Chưa có playlist nào",
                    "Nhấn Làm mới sau khi tạo playlist trên tài khoản của bạn.",
                ));
            } else {
                content = content.push(
                    scrollable(self.view_playlist_grid(playlists))
                        .style(glass_scrollable_style)
                        .width(Length::Fill)
                        .height(Length::Fill),
                );
            }
        } else if self.loading_page {
            content = content.push(self.view_loading_skeleton());
        }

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
        let meta_line = format!("{artists_line}{year_note} • {} bài hát", album.tracks.len());
        let cover = self.view_artwork_from_thumbs(&album.thumbnails, 180.0);
        let palette = self.current_palette(Instant::now());

        let detail_tone = if self.theme_mode == ThemeMode::Light {
            IconTone::Dark
        } else {
            IconTone::Light
        };
        let play_icon_tone = if self.theme_mode == ThemeMode::Light {
            IconTone::Light
        } else {
            IconTone::Dark
        };
        let badge = container(text_bold("ALBUM").size(10).color(accent_color()))
            .padding([3, 10])
            .style(eyebrow_badge_style);

        let hero = container(
            row![
                cover,
                column![
                    badge,
                    text_bold(album.title.as_str()).size(30),
                    text_semibold(meta_line).size(13).color(accent_color()),
                    row![
                        button(
                            container(icon(IconKind::Play, play_icon_tone, 20.0))
                                .width(Length::Fill)
                                .height(Length::Fill)
                                .align_x(Alignment::Center)
                                .align_y(Alignment::Center),
                        )
                        .width(44)
                        .height(44)
                        .padding(0)
                        .style(icon_circle_accent_btn_style)
                        .on_press(Message::PlayTrackList {
                            tracks: album.tracks.clone(),
                            start_index: 0,
                        }),
                        button(
                            container(icon(IconKind::Back, detail_tone, 18.0))
                                .width(Length::Fill)
                                .height(Length::Fill)
                                .align_x(Alignment::Center)
                                .align_y(Alignment::Center),
                        )
                        .width(36)
                        .height(36)
                        .padding(0)
                        .style(|t, s| apple_transport_icon_btn_style(t, s, false))
                        .on_press(Message::CloseDetail),
                    ]
                    .spacing(10)
                    .align_y(Alignment::Center),
                ]
                .spacing(9)
                .width(Length::Fill),
            ]
            .spacing(22)
            .align_y(Alignment::Center),
        )
        .padding(22)
        .width(Length::Fill)
        .style(move |t| dynamic_hero_style(t, palette));

        column![
            hero,
            self.view_track_table_header(),
            scrollable(self.view_track_list(&album.tracks, false))
                .style(glass_scrollable_style)
                .width(Length::Fill)
                .height(Length::Fill),
        ]
        .spacing(12)
        .into()
    }

    fn view_artist_detail<'a>(&'a self, artist: &'a ArtistDetail) -> Element<'a, Message> {
        let sub_note = artist.subscribers.as_deref().unwrap_or("");
        let portrait = self.view_artwork_from_thumbs(&artist.thumbnails, 156.0);
        let palette = self.current_palette(Instant::now());
        let detail_tone = if self.theme_mode == ThemeMode::Light {
            IconTone::Dark
        } else {
            IconTone::Light
        };
        let play_icon_tone = if self.theme_mode == ThemeMode::Light {
            IconTone::Light
        } else {
            IconTone::Dark
        };
        let badge = container(text_bold("NGHỆ SĨ").size(10).color(accent_color()))
            .padding([3, 10])
            .style(eyebrow_badge_style);

        let mut info_col = column![badge, text_bold(artist.name.as_str()).size(32)].spacing(8);
        if !sub_note.is_empty() {
            info_col =
                info_col.push(
                    text_semibold(sub_note)
                        .size(13)
                        .style(|t| iced_text::Style {
                            color: Some(muted_text_color(t)),
                        }),
                );
        }
        if let Some(ref desc) = artist.description {
            let trimmed = desc.trim();
            if !trimmed.is_empty() {
                info_col = info_col.push(text(truncate_label(trimmed, 120)).size(12).style(|t| {
                    iced_text::Style {
                        color: Some(muted_text_color(t)),
                    }
                }));
            }
        }

        let mut actions = row![].spacing(10).align_y(Alignment::Center);
        if !artist.top_tracks.is_empty() {
            actions = actions.push(
                button(
                    container(icon(IconKind::Play, play_icon_tone, 20.0))
                        .width(Length::Fill)
                        .height(Length::Fill)
                        .align_x(Alignment::Center)
                        .align_y(Alignment::Center),
                )
                .width(44)
                .height(44)
                .padding(0)
                .style(icon_circle_accent_btn_style)
                .on_press(Message::PlayTrackList {
                    tracks: artist.top_tracks.clone(),
                    start_index: 0,
                }),
            );
        }
        actions = actions.push(
            button(
                container(icon(IconKind::Back, detail_tone, 18.0))
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .align_x(Alignment::Center)
                    .align_y(Alignment::Center),
            )
            .width(36)
            .height(36)
            .padding(0)
            .style(|t, s| apple_transport_icon_btn_style(t, s, false))
            .on_press(Message::CloseDetail),
        );
        info_col = info_col.push(actions).width(Length::Fill);

        let hero = container(
            row![portrait, info_col]
                .spacing(22)
                .align_y(Alignment::Center),
        )
        .padding(22)
        .width(Length::Fill)
        .style(move |t| dynamic_hero_style(t, palette));

        let mut list = column![].spacing(16);
        if !artist.top_tracks.is_empty() {
            list = list.push(text_bold("Bài hát nổi bật").size(20));
            list = list.push(self.view_track_table_header());
            list = list.push(self.view_track_list(&artist.top_tracks, false));
        }
        if !artist.albums.is_empty() {
            list = list.push(text_bold("Album & Đĩa đơn").size(20));
            list = list.push(self.view_album_shelf(&artist.albums));
        }

        column![
            hero,
            scrollable(list)
                .style(glass_scrollable_style)
                .width(Length::Fill)
                .height(Length::Fill),
        ]
        .spacing(14)
        .into()
    }

    fn view_playlist_detail<'a>(&'a self, pl: &'a PlaylistDetail) -> Element<'a, Message> {
        let sub = pl.subtitle.as_deref().unwrap_or("");
        let meta_line = if sub.is_empty() {
            format!("{} bài hát", pl.tracks.len())
        } else {
            format!("{sub} • {} bài hát", pl.tracks.len())
        };
        let cover = self.view_artwork_from_thumbs(&pl.thumbnails, 180.0);
        let palette = self.current_palette(Instant::now());
        let detail_tone = if self.theme_mode == ThemeMode::Light {
            IconTone::Dark
        } else {
            IconTone::Light
        };
        let play_icon_tone = if self.theme_mode == ThemeMode::Light {
            IconTone::Light
        } else {
            IconTone::Dark
        };
        let badge = container(text_bold("PLAYLIST").size(10).color(accent_color()))
            .padding([3, 10])
            .style(eyebrow_badge_style);

        let hero = container(
            row![
                cover,
                column![
                    badge,
                    text_bold(pl.title.as_str()).size(30),
                    text_semibold(meta_line).size(13).color(accent_color()),
                    row![
                        button(
                            container(icon(IconKind::Play, play_icon_tone, 20.0))
                                .width(Length::Fill)
                                .height(Length::Fill)
                                .align_x(Alignment::Center)
                                .align_y(Alignment::Center),
                        )
                        .width(44)
                        .height(44)
                        .padding(0)
                        .style(icon_circle_accent_btn_style)
                        .on_press(Message::PlayTrackList {
                            tracks: pl.tracks.clone(),
                            start_index: 0,
                        }),
                        button(
                            container(icon(IconKind::Back, detail_tone, 18.0))
                                .width(Length::Fill)
                                .height(Length::Fill)
                                .align_x(Alignment::Center)
                                .align_y(Alignment::Center),
                        )
                        .width(36)
                        .height(36)
                        .padding(0)
                        .style(|t, s| apple_transport_icon_btn_style(t, s, false))
                        .on_press(Message::CloseDetail),
                    ]
                    .spacing(10)
                    .align_y(Alignment::Center),
                ]
                .spacing(9)
                .width(Length::Fill),
            ]
            .spacing(22)
            .align_y(Alignment::Center),
        )
        .padding(22)
        .width(Length::Fill)
        .style(move |t| dynamic_hero_style(t, palette));

        column![
            hero,
            self.view_track_table_header(),
            scrollable(self.view_track_list(&pl.tracks, false))
                .style(glass_scrollable_style)
                .width(Length::Fill)
                .height(Length::Fill),
        ]
        .spacing(12)
        .into()
    }

    fn view_eq_bars(&self) -> Element<'_, Message> {
        let phase = if self.playback_state == PlaybackState::Playing {
            self.eq_phase_secs
        } else {
            0.0
        };
        let bar = |freq: f32, offset: f32| {
            let h = if self.playback_state == PlaybackState::Playing {
                let w = (phase * freq + offset).sin() * 0.65
                    + (phase * freq * 1.63 + offset * 0.5).sin() * 0.35;
                let s = (w * 0.5 + 0.5).clamp(0.0, 1.0);
                4.5 + s * 11.5
            } else {
                8.0
            };
            container(Space::new(2.5, h)).style(|_| container::Style {
                background: Some(Background::Color(accent_color())),
                border: Border {
                    radius: 1.5.into(),
                    ..Default::default()
                },
                ..Default::default()
            })
        };
        container(
            row![bar(6.2, 0.0), bar(8.4, 1.8), bar(7.1, 3.6)]
                .spacing(2)
                .align_y(Alignment::End),
        )
        .width(24)
        .height(18)
        .align_x(Alignment::Center)
        .align_y(Alignment::Center)
        .into()
    }

    fn view_track_table_header(&self) -> Element<'_, Message> {
        let header_row = row![
            container(text_semibold("#").size(10).style(|t| iced_text::Style {
                color: Some(muted_text_color(t)),
            }))
            .width(24)
            .align_x(Alignment::Center),
            Space::with_width(58),
            text_semibold("BÀI HÁT")
                .size(10)
                .width(Length::Fill)
                .style(|t| iced_text::Style {
                    color: Some(muted_text_color(t)),
                }),
            text_semibold("THỜI LƯỢNG")
                .size(10)
                .style(|t| iced_text::Style {
                    color: Some(muted_text_color(t)),
                }),
            Space::with_width(34),
        ]
        .spacing(12)
        .align_y(Alignment::Center);

        column![
            container(header_row).padding([4, 14]).width(Length::Fill),
            container(Space::new(Length::Fill, 1.0)).style(|t| container::Style {
                background: Some(Background::Color(hairline_divider_color(t))),
                ..Default::default()
            }),
        ]
        .spacing(4)
        .into()
    }

    fn view_loading_skeleton(&self) -> Element<'_, Message> {
        let sk_card = || {
            column![
                container(Space::new(164.0, 164.0)).style(|t| skeleton_block_style(t, 14.0)),
                container(Space::new(124.0, 13.0)).style(|t| skeleton_block_style(t, 6.0)),
                container(Space::new(86.0, 11.0)).style(|t| skeleton_block_style(t, 6.0)),
            ]
            .spacing(8)
        };
        let cards_row = row![sk_card(), sk_card(), sk_card()].spacing(16);

        let mut rows = column![].spacing(8);
        for _ in 0..5 {
            rows = rows.push(
                row![
                    container(Space::new(46.0, 46.0)).style(|t| skeleton_block_style(t, 10.0)),
                    column![
                        container(Space::new(220.0, 14.0)).style(|t| skeleton_block_style(t, 6.0)),
                        container(Space::new(140.0, 11.0)).style(|t| skeleton_block_style(t, 6.0)),
                    ]
                    .spacing(6)
                    .width(Length::Fill),
                    container(Space::new(40.0, 12.0)).style(|t| skeleton_block_style(t, 6.0)),
                ]
                .spacing(12)
                .align_y(Alignment::Center),
            );
        }

        column![cards_row, rows]
            .spacing(22)
            .width(Length::Fill)
            .into()
    }

    fn view_empty_state_card(
        &self,
        icon_kind: IconKind,
        title: &'static str,
        subtitle: &'static str,
    ) -> Element<'_, Message> {
        let tone = if self.theme_mode == ThemeMode::Light {
            IconTone::Accent
        } else {
            IconTone::Light
        };
        container(
            column![
                icon(icon_kind, tone, 32.0),
                text_bold(title).size(18),
                text(subtitle).size(13).style(|t| iced_text::Style {
                    color: Some(muted_text_color(t)),
                }),
            ]
            .spacing(8)
            .align_x(Alignment::Center),
        )
        .width(Length::Fill)
        .padding([34, 24])
        .align_x(Alignment::Center)
        .style(empty_state_card_style)
        .into()
    }

    fn view_track_list<'a>(
        &'a self,
        tracks: &'a [TrackSummary],
        use_up_next_radio: bool,
    ) -> Element<'a, Message> {
        let mut list = column![].spacing(2);
        for (idx, track) in tracks.iter().enumerate() {
            let is_playing_track = self.current_track_id.as_deref() == Some(track.id.0.as_str());
            let thumb_el = self.view_track_thumb(track, 46.0);
            let artist_line = format_artists(track);
            let dur_text = track
                .duration_secs
                .map(|s| format_mm_ss(f64::from(s)))
                .unwrap_or_else(|| "--:--".to_string());

            let leading: Element<'_, Message> = if is_playing_track {
                self.view_eq_bars()
            } else {
                container(
                    text(format!("{}", idx + 1))
                        .size(12)
                        .style(|t| iced_text::Style {
                            color: Some(muted_text_color(t)),
                        }),
                )
                .width(24)
                .align_x(Alignment::Center)
                .into()
            };

            let title_text = if is_playing_track {
                text_semibold(track.title.as_str())
                    .size(14)
                    .color(accent_color())
            } else {
                text_semibold(track.title.as_str()).size(14)
            };

            let info_col = column![
                title_text,
                text(artist_line).size(12).style(|t| iced_text::Style {
                    color: Some(muted_text_color(t)),
                }),
            ]
            .spacing(2)
            .width(Length::Fill);

            let play_row = row![
                leading,
                thumb_el,
                info_col,
                text(dur_text).size(12).style(|t| iced_text::Style {
                    color: Some(muted_text_color(t)),
                }),
            ]
            .spacing(12)
            .align_y(Alignment::Center);

            let striped = idx % 2 == 1;
            let on_play_msg = if use_up_next_radio {
                Message::PlayTrackWithUpNext(track.clone())
            } else {
                Message::PlayTrackList {
                    tracks: tracks.to_vec(),
                    start_index: idx,
                }
            };
            let play_btn = button(play_row)
                .width(Length::Fill)
                .padding([8, 12])
                .style(move |t, s| glass_track_row_style_striped(t, s, is_playing_track, striped))
                .on_press(on_play_msg);

            let more_btn = button(icon(IconKind::MoreDots, IconTone::Accent, 17.0))
                .padding([6, 8])
                .style(|t, s| apple_transport_icon_btn_style(t, s, false))
                .on_press(Message::OpenTrackContextMenu {
                    tracks: tracks.to_vec(),
                    index: idx,
                    use_up_next_radio,
                });

            let actions = row![play_btn, more_btn]
                .spacing(4)
                .align_y(Alignment::Center);

            let row_with_ctx = mouse_area(actions).on_right_press(Message::OpenTrackContextMenu {
                tracks: tracks.to_vec(),
                index: idx,
                use_up_next_radio,
            });
            list = list.push(row_with_ctx);
        }
        list.into()
    }

    fn view_album_shelf<'a>(&'a self, albums: &'a [AlbumSummary]) -> Element<'a, Message> {
        let mut shelf = row![].spacing(16);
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
            let cover = self.view_artwork_from_thumbs(&alb.thumbnails, 164.0);
            let card = column![
                cover,
                text_semibold(truncate_label(&alb.title, 22)).size(13),
                text(truncate_label(&sub, 24))
                    .size(11)
                    .style(|t| iced_text::Style {
                        color: Some(muted_text_color(t)),
                    }),
            ]
            .spacing(7)
            .width(164);

            shelf = shelf.push(
                button(card)
                    .padding(10)
                    .style(frameless_shelf_card_style)
                    .on_press(Message::OpenAlbum(alb.id.clone())),
            );
        }
        scrollable(shelf)
            .direction(Direction::Horizontal(Scrollbar::default()))
            .style(glass_scrollable_style)
            .width(Length::Fill)
            .into()
    }

    fn view_artist_shelf<'a>(&'a self, artists: &'a [ArtistSummary]) -> Element<'a, Message> {
        let mut shelf = row![].spacing(16);
        for artist in artists {
            let sub = artist.subscribers.as_deref().unwrap_or("Nghệ sĩ");
            let portrait = self.view_artwork_from_thumbs(&artist.thumbnails, 136.0);
            let card = column![
                portrait,
                text_semibold(truncate_label(&artist.name, 20)).size(13),
                text(truncate_label(sub, 22))
                    .size(11)
                    .style(|t| iced_text::Style {
                        color: Some(muted_text_color(t)),
                    }),
            ]
            .spacing(6)
            .width(136)
            .align_x(Alignment::Center);

            shelf = shelf.push(
                button(card)
                    .padding(10)
                    .style(frameless_shelf_card_style)
                    .on_press(Message::OpenArtist(artist.id.clone())),
            );
        }
        scrollable(shelf)
            .direction(Direction::Horizontal(Scrollbar::default()))
            .style(glass_scrollable_style)
            .width(Length::Fill)
            .into()
    }

    fn view_playlist_shelf<'a>(&'a self, playlists: &'a [PlaylistSummary]) -> Element<'a, Message> {
        let mut shelf = row![].spacing(16);
        for pl in playlists {
            shelf = shelf.push(self.view_playlist_card(pl));
        }
        scrollable(shelf)
            .direction(Direction::Horizontal(Scrollbar::default()))
            .style(glass_scrollable_style)
            .width(Length::Fill)
            .into()
    }

    fn view_playlist_grid<'a>(&'a self, playlists: &'a [PlaylistSummary]) -> Element<'a, Message> {
        let mut col = column![].spacing(16);
        for chunk in playlists.chunks(4) {
            let mut r = row![].spacing(16);
            for pl in chunk {
                r = r.push(self.view_playlist_card(pl));
            }
            col = col.push(r);
        }
        col.into()
    }

    fn view_playlist_card<'a>(&'a self, pl: &'a PlaylistSummary) -> Element<'a, Message> {
        let sub = pl.subtitle.as_deref().unwrap_or("");
        let cover = self.view_artwork_from_thumbs(&pl.thumbnails, 164.0);
        let card = column![
            cover,
            text_semibold(truncate_label(&pl.title, 22)).size(13),
            text(truncate_label(sub, 24))
                .size(11)
                .style(|t| iced_text::Style {
                    color: Some(muted_text_color(t)),
                }),
        ]
        .spacing(7)
        .width(164);

        button(card)
            .padding(10)
            .style(frameless_shelf_card_style)
            .on_press(Message::OpenPlaylist(pl.id.clone()))
            .into()
    }

    fn view_artwork_from_thumbs(&self, thumbs: &[Thumbnail], size: f32) -> Element<'_, Message> {
        if let Some((up_url, _)) = select_sharp_thumb_candidates(thumbs, THUMB_FETCH_PX) {
            if let Some(handle) = self.thumbnails.get(&up_url) {
                return image(handle.clone())
                    .width(size)
                    .height(size)
                    .content_fit(ContentFit::Cover)
                    .into();
            }
        }
        thumb_placeholder(size)
    }

    fn view_track_thumb(&self, track: &TrackSummary, size: f32) -> Element<'_, Message> {
        self.view_artwork_from_thumbs(&track.thumbnails, size)
    }

    fn view_player_bar(&self) -> Element<'_, Message> {
        let layout = &SHELL.layout;
        let t = &layout.shell;
        let font = &SHELL.typography.scale;
        let play_size = self
            .play_pulse_start
            .map(|start| play_pulse_icon_size(start.elapsed().as_secs_f32(), t.play_icon_size))
            .unwrap_or(t.play_icon_size);
        let (play_kind, play_label) = match self.playback_state {
            PlaybackState::Playing => (IconKind::Pause, "Tạm dừng"),
            PlaybackState::Buffering => (IconKind::Play, "Đang tải"),
            _ => (IconKind::Play, "Phát"),
        };
        let play_content: Element<'_, Message> = if self.playback_state == PlaybackState::Buffering
        {
            text("…").size(font.body).into()
        } else {
            icon(play_kind, IconTone::ShellPlay, play_size)
        };
        let play = tooltip(
            button(
                container(play_content)
                    .center_x(t.play_size)
                    .center_y(t.play_size),
            )
            .padding(0)
            .style(shell_play_style)
            .on_press(Message::TogglePause),
            container(text(play_label).size(font.caption))
                .padding(t.compact_gap)
                .style(settings_card_style),
            tooltip::Position::Top,
        );

        let duration = self.duration_secs.max(1.0);
        let position = self
            .seeking_pos
            .unwrap_or(self.position_secs)
            .clamp(0.0, duration);
        let clock = format!(
            "{} / {}",
            format_mm_ss(position),
            format_mm_ss(self.duration_secs)
        );
        let rail_height = if self.player_progress_hovered || self.seeking_pos.is_some() {
            layout.progress_line_hover_height
        } else {
            layout.progress_line_height
        };
        let rail = progress_bar(0.0..=duration as f32, position as f32)
            .width(Length::Fill)
            .height(rail_height)
            .style(shell_progress_style);

        let current_track = self
            .current_track_id
            .as_ref()
            .and_then(|id| self.queue_tracks.iter().find(|track| &track.id.0 == id));
        let artist_action = current_track
            .and_then(|track| {
                track
                    .artist_refs
                    .iter()
                    .find_map(|artist| artist.id.clone())
            })
            .map(Message::OpenArtist);
        let is_liked = self
            .current_track_id
            .as_ref()
            .is_some_and(|id| self.liked_track_ids.contains(id));
        let like = self.shell_icon(
            if is_liked {
                IconKind::HeartFilled
            } else {
                IconKind::HeartOutline
            },
            if is_liked { "Bỏ thích" } else { "Thích" },
            is_liked,
            self.current_track_id
                .as_ref()
                .map(|_| Message::ToggleLikeCurrent),
        );

        let cover: Element<'_, Message> = if let Some(handle) = self
            .dock_cover
            .as_ref()
            .or_else(|| self.current_large_cover.as_ref().map(|art| &art.handle))
        {
            image(handle.clone())
                .width(layout.player_bar_height)
                .height(layout.player_bar_height)
                .content_fit(ContentFit::Cover)
                .into()
        } else {
            let tone = if self.theme_mode == ThemeMode::Light {
                IconTone::MutedLight
            } else {
                IconTone::MutedDark
            };
            container(icon(IconKind::MusicNote, tone, t.play_icon_size))
                .center_x(layout.player_bar_height)
                .center_y(layout.player_bar_height)
                .style(|theme| shell_overlay_style(theme, SHELL.layout.overlay_alpha.sidebar))
                .into()
        };
        let cover = tooltip(
            button(cover)
                .padding(0)
                .style(|theme, status| shell_control_style(theme, status, false))
                .on_press(Message::ToggleNowPlaying),
            container(text("Đang phát").size(font.caption))
                .padding(t.compact_gap)
                .style(settings_card_style),
            tooltip::Position::Top,
        );
        let title =
            button(text_bold(truncate_label(&self.current_title, 42)).size(t.track_title_size))
                .padding([t.compact_gap, t.gap])
                .width(Length::Fill)
                .clip(true)
                .on_press(Message::ToggleNowPlaying)
                .style(|theme, status| shell_control_style(theme, status, false));
        let artist = button(
            text(truncate_label(&self.current_artist, 42))
                .size(font.body)
                .style(|theme| iced_text::Style {
                    color: Some(muted_text_color(theme)),
                }),
        )
        .padding([0.0, t.gap])
        .width(Length::Fill)
        .clip(true)
        .on_press_maybe(artist_action.clone())
        .style(|theme, status| shell_control_style(theme, status, false));
        let left = row![cover, column![title, artist].width(Length::Fill), like]
            .spacing(t.compact_gap)
            .width(Length::Fill)
            .align_y(Alignment::Center);

        let (mode_icon, mode_label) = playback_mode_icon(self.repeat_mode);
        let transport = column![
            row![
                self.shell_icon(
                    IconKind::Prev,
                    "Bài trước",
                    false,
                    Some(Message::PreviousTrack)
                ),
                play,
                self.shell_icon(IconKind::Next, "Bài sau", false, Some(Message::NextTrack)),
                self.shell_icon(
                    mode_icon,
                    mode_label,
                    self.repeat_mode != RepeatMode::Off,
                    Some(Message::CycleRepeatMode)
                ),
            ]
            .spacing(t.section_gap)
            .align_y(Alignment::Center),
            text(clock.clone())
                .size(font.caption)
                .style(|theme| iced_text::Style {
                    color: Some(muted_text_color(theme))
                }),
        ]
        .spacing(t.compact_gap)
        .align_x(Alignment::Center);

        let volume = mouse_area(
            row![
                self.shell_icon(
                    if self.volume == 0 {
                        IconKind::VolumeMuted
                    } else {
                        IconKind::Volume
                    },
                    if self.volume == 0 {
                        "Bật tiếng"
                    } else {
                        "Tắt tiếng"
                    },
                    self.volume == 0,
                    Some(Message::ToggleMute),
                ),
                slider(0..=100, self.volume, Message::VolumeChanged)
                    .style(shell_volume_style)
                    .width(t.volume_width),
            ]
            .spacing(t.compact_gap)
            .align_y(Alignment::Center),
        )
        .on_scroll(Message::ScrollVolume);
        let right = row![
            self.shell_icon(
                IconKind::Lyrics,
                if self.now_playing_open {
                    "Đóng lời bài hát"
                } else {
                    "Lời bài hát"
                },
                self.now_playing_open,
                Some(Message::ToggleNowPlaying),
            ),
            self.shell_icon(IconKind::Person, "Nghệ sĩ", false, artist_action),
            self.shell_icon(
                IconKind::Queue,
                "Hàng chờ",
                self.drawer_available() && self.right_drawer_open,
                self.drawer_available()
                    .then_some(Message::ToggleRightDrawer),
            ),
            volume,
        ]
        .spacing(t.gap)
        .align_y(Alignment::Center);

        let palette = self.current_palette(Instant::now());
        let body = container(
            row![
                left,
                transport,
                container(right).width(Length::Fill).align_x(Alignment::End),
            ]
            .padding(iced::padding::right(t.padding))
            .spacing(t.gap)
            .align_y(Alignment::Center),
        )
        .width(Length::Fill)
        .height(layout.player_bar_height)
        .style(move |theme| bottom_player_bar_style(theme, palette));

        let rail: Element<'_, Message> = if self.duration_secs > 0.0 {
            let drag_seek = slider(0.0..=duration, position, Message::SeekChanged)
                .step(0.1)
                .on_release(Message::SeekReleased)
                .height(t.edge_seek_target)
                .width(Length::Fill)
                .style(slim_seek_slider_style);
            mouse_area(tooltip(
                drag_seek,
                container(text(clock).size(font.caption))
                    .padding(t.compact_gap)
                    .style(settings_card_style),
                tooltip::Position::Top,
            ))
            .on_enter(Message::PlayerProgressHovered(true))
            .on_exit(Message::PlayerProgressHovered(false))
            .into()
        } else {
            rail.into()
        };

        stack![body, rail].width(Length::Fill).into()
    }

    fn filtered_command_items(&self) -> Vec<(&'static str, &'static str, CommandAction)> {
        let mut all = vec![
            (
                "Trang chủ",
                "Chuyển trang",
                CommandAction::Section(NavSection::ListenNow),
            ),
            (
                "Khám phá",
                "Chuyển trang",
                CommandAction::Section(NavSection::Browse),
            ),
            (
                "Tìm kiếm",
                "Chuyển trang",
                CommandAction::Section(NavSection::Search),
            ),
            (
                "Thư viện",
                "Chuyển trang",
                CommandAction::Section(NavSection::Library),
            ),
            (
                "Playlist",
                "Chuyển trang",
                CommandAction::Section(NavSection::Playlists),
            ),
            (
                "Cài đặt: Tài khoản & Đăng nhập",
                "Cài đặt",
                CommandAction::SettingsTab(SettingsTab::Account),
            ),
            (
                "Cài đặt",
                "Chuyển trang",
                CommandAction::Section(NavSection::Settings),
            ),
            (
                "Đang phát / Lời bài hát",
                "Giao diện",
                CommandAction::ToggleNowPlaying,
            ),
            ("Phát / Tạm dừng", "Điều khiển", CommandAction::TogglePause),
            ("Bài tiếp theo", "Điều khiển", CommandAction::NextTrack),
            ("Bài trước", "Điều khiển", CommandAction::PrevTrack),
            (
                "Bật / Tắt Mini Player (Ctrl+M)",
                "Cửa sổ",
                CommandAction::ToggleMiniPlayer,
            ),
            (
                "Bật / Tắt Sóng nhạc (Visualizer)",
                "Hiệu ứng",
                CommandAction::ToggleVisualizer,
            ),
            (
                "Chỉ hiện ảnh bìa (Artwork-only)",
                "Đang phát",
                CommandAction::ToggleArtworkOnly,
            ),
            (
                "Đổi chế độ Sáng / Tối",
                "Giao diện",
                CommandAction::ToggleThemeMode,
            ),
        ];
        for preset in AppTheme::ALL {
            let label = match preset {
                AppTheme::Flat => "Theme: Flat",
                AppTheme::AppleMusic => "Theme: Apple Music (Mặc định)",
                AppTheme::Fluent => "Theme: Fluent Glass",
                AppTheme::Classic => "Theme: Classic",
                AppTheme::Spicy => "Theme: Spicy",
                AppTheme::Material3 => "Theme: Material 3",
                AppTheme::SpinningRecord => "Theme: Spinning Record",
            };
            all.push((label, "Giao diện", CommandAction::Theme(preset)));
        }

        let needle = self.command_palette_query.trim().to_lowercase();
        if needle.is_empty() {
            return all;
        }
        all.into_iter()
            .filter(|(label, cat, _)| {
                label.to_lowercase().contains(&needle) || cat.to_lowercase().contains(&needle)
            })
            .collect()
    }

    fn execute_command_action(&mut self, action: CommandAction) -> Task<Message> {
        self.command_palette_open = false;
        self.command_palette_query.clear();
        match action {
            CommandAction::Section(sec) => self.update(Message::SelectSection(sec)),
            CommandAction::SettingsTab(tab) => self.update(Message::OpenSettingsTab(tab)),
            CommandAction::Theme(theme) => self.update(Message::SetAppTheme(theme)),
            CommandAction::ToggleThemeMode => self.update(Message::ToggleThemeMode),
            CommandAction::ToggleNowPlaying => self.update(Message::ToggleNowPlaying),
            CommandAction::TogglePause => self.update(Message::TogglePause),
            CommandAction::NextTrack => self.update(Message::NextTrack),
            CommandAction::PrevTrack => self.update(Message::PreviousTrack),
            CommandAction::ToggleVisualizer => self.update(Message::ToggleVisualizer),
            CommandAction::ToggleArtworkOnly => self.update(Message::ToggleArtworkOnly),
            CommandAction::ToggleMiniPlayer => self.update(Message::ToggleMiniPlayer),
            CommandAction::Search(q) => {
                self.search_query = q.clone();
                self.search_request_seq = self.search_request_seq.wrapping_add(1);
                let seq = self.search_request_seq;
                self.launch_search(q, seq, 10)
            }
        }
    }

    fn view_audio_visualizer(&self, now: Instant, reveal: f32) -> Element<'_, Message> {
        const BAR_COUNT: usize = 28;
        let animating = self.playback_state == PlaybackState::Playing
            && self.effective_effect_preset() != LyricEffectPreset::Off;
        let palette = self.current_palette(now);
        let phase = self.eq_phase_secs;

        let bars = (0..BAR_COUNT).map(|i| {
            let fi = i as f32;
            let height = if animating {
                let w1 = (phase * 4.8 + fi * 0.52).sin() * 0.5 + 0.5;
                let w2 = (phase * 8.1 - fi * 0.87).cos() * 0.5 + 0.5;
                let envelope = 1.0 - ((fi - 13.5).abs() / 16.0).powf(1.6) * 0.45;
                5.0 + (w1 * 0.58 + w2 * 0.42) * envelope * 28.0
            } else {
                4.0
            };
            let t_norm = fi / (BAR_COUNT as f32 - 1.0);
            let bar_color = Color::from_rgba(
                palette.primary.r * (1.0 - t_norm) + palette.secondary.r * t_norm,
                palette.primary.g * (1.0 - t_norm) + palette.secondary.g * t_norm,
                palette.primary.b * (1.0 - t_norm) + palette.secondary.b * t_norm,
                0.84 * reveal,
            );
            container(Space::new(4.0, height.max(3.0)))
                .style(move |theme| visualizer_bar_style(theme, bar_color))
                .into()
        });

        container(row(bars).spacing(5).align_y(Alignment::End).height(36))
            .width(Length::Fill)
            .padding([0.0, 24.0])
            .align_x(Alignment::Center)
            .align_y(Alignment::End)
            .into()
    }

    fn view_command_palette(&self) -> Element<'_, Message> {
        let items = self.filtered_command_items();
        let mut list = column![].spacing(4);
        if items.is_empty() {
            let q = self.command_palette_query.trim();
            if !q.is_empty() {
                list = list.push(
                    button(
                        row![
                            text_semibold(format!("Tìm kiếm \"{q}\"")).size(13),
                            Space::with_width(Length::Fill),
                            text("Enter").size(11).style(|t| iced_text::Style {
                                color: Some(muted_text_color(t)),
                            }),
                        ]
                        .align_y(Alignment::Center),
                    )
                    .width(Length::Fill)
                    .padding([8, 12])
                    .style(frameless_shelf_card_style)
                    .on_press(Message::CommandPaletteSubmit),
                );
            }
        } else {
            for (label, cat, action) in items.into_iter().take(9) {
                list = list.push(
                    button(
                        row![
                            text_semibold(label).size(13),
                            Space::with_width(Length::Fill),
                            text(cat).size(11).style(|t| iced_text::Style {
                                color: Some(muted_text_color(t)),
                            }),
                        ]
                        .align_y(Alignment::Center),
                    )
                    .width(Length::Fill)
                    .padding([8, 12])
                    .style(frameless_shelf_card_style)
                    .on_press(Message::CommandPaletteExecute(action)),
                );
            }
        }

        let card = container(
            column![
                row![
                    text_input(
                        "Gõ lệnh, tên trang, theme hoặc tìm bài hát...",
                        &self.command_palette_query,
                    )
                    .id(self.command_palette_input_id.clone())
                    .on_input(Message::CommandPaletteInputChanged)
                    .on_submit(Message::CommandPaletteSubmit)
                    .style(glass_search_input_style)
                    .padding([8, 12])
                    .size(14)
                    .width(Length::Fill),
                    button(icon(IconKind::Close, IconTone::Dark, 12.0))
                        .padding([8, 10])
                        .style(|t, s| now_playing_top_btn_style(t, s, false))
                        .on_press(Message::CloseCommandPalette),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
                scrollable(list)
                    .height(Length::Shrink)
                    .style(glass_scrollable_style),
            ]
            .spacing(10),
        )
        .width(520)
        .max_height(380)
        .padding(14)
        .style(command_palette_card_style);

        container(mouse_area(card).on_press(Message::NoOp))
            .width(Length::Fill)
            .height(Length::Fill)
            .padding(iced::padding::top(76))
            .align_x(Alignment::Center)
            .align_y(Alignment::Start)
            .into()
    }

    fn view_right_drawer(&self) -> Element<'_, Message> {
        let metrics = &SHELL.layout;
        let sizes = &SHELL.typography.scale;
        let row_height = SHELL.size.queue_panel.row_height;
        let tone = if self.theme_mode == ThemeMode::Light {
            IconTone::Dark
        } else {
            IconTone::Light
        };
        let clear = button(icon(IconKind::Close, tone, metrics.shell.icon_size))
            .padding(metrics.shell.compact_gap)
            .style(|theme, status| shell_control_style(theme, status, false))
            .on_press_maybe(
                (self.queue_tracks.len() > usize::from(self.queue_index.is_some()))
                    .then_some(Message::ClearQueue),
            );
        let header = row![
            text_bold("Tiếp theo")
                .size(sizes.subtitle)
                .width(Length::Fill),
            tooltip(clear, text("Xóa hàng chờ"), tooltip::Position::Top),
        ]
        .align_y(Alignment::Center);
        let autoplay = iced::widget::toggler(self.autoplay_enabled)
            .label("Tự động phát")
            .text_size(sizes.caption)
            .on_toggle(|_| Message::ToggleAutoplay);
        let mut drawer = column![header, autoplay]
            .spacing(metrics.shell.gap)
            .width(Length::Fill)
            .height(Length::Fill);
        if self.up_next_loading {
            drawer = drawer.push(text("Đang tải bài tiếp theo…").size(sizes.caption));
        }
        if self.queue_tracks.is_empty() {
            drawer = drawer.push(
                container(text("Hàng chờ trống").size(sizes.caption).style(|theme| {
                    iced_text::Style {
                        color: Some(muted_text_color(theme)),
                    }
                }))
                .center(Length::Fill),
            );
        } else {
            let offset = self
                .queue_viewport
                .map_or(0.0, |viewport| viewport.absolute_offset().y);
            let height = self
                .queue_viewport
                .map_or(load_window_size().height, |viewport| {
                    viewport.bounds().height
                });
            let visible = visible_queue_rows(self.queue_tracks.len(), offset, height, row_height);
            let mut list = column![Space::with_height(visible.start as f32 * row_height)];
            for position in visible.clone() {
                if let Some(index) = self.queue_index_at(position) {
                    list = list.push(self.view_queue_row(index, tone));
                }
            }
            list = list.push(Space::with_height(
                (self.queue_tracks.len() - visible.end) as f32 * row_height,
            ));
            drawer = drawer.push(
                scrollable(list.width(Length::Fill))
                    .id(scrollable::Id::new("play-queue"))
                    .on_scroll(Message::QueueViewport)
                    .style(glass_scrollable_style)
                    .width(Length::Fill)
                    .height(Length::Fill),
            );
        }

        container(drawer)
            .width(metrics.queue_panel_width)
            .height(Length::Fill)
            .padding(metrics.shell.padding)
            .style(|theme| shell_overlay_style(theme, SHELL.layout.overlay_alpha.queue))
            .into()
    }

    fn view_queue_row(&self, index: usize, tone: IconTone) -> Element<'_, Message> {
        let track = &self.queue_tracks[index];
        let sizes = &SHELL.typography.scale;
        let metrics = &SHELL.layout.shell;
        let active = self.queue_index == Some(index);
        let hovered = self.queue_hovered == Some(index);
        let dragged = self.queue_drag == Some(index);
        let drop_target = hovered && self.queue_drag.is_some() && !dragged;
        let action_size = metrics.icon_size + metrics.compact_gap;
        let cover = self.view_track_thumb(track, crate::theme_glass::QUEUE_COVER_PX);
        let cover: Element<'_, Message> = if active {
            stack![
                cover,
                container(icon(IconKind::Play, IconTone::Light, metrics.icon_size))
                    .center(crate::theme_glass::QUEUE_COVER_PX)
                    .style(|_| container::Style {
                        background: Some(Color::from_rgba(0.0, 0.0, 0.0, 0.46).into()),
                        border: Border {
                            radius: SHELL.radius.thumb.into(),
                            ..Border::default()
                        },
                        ..container::Style::default()
                    })
            ]
            .into()
        } else {
            cover
        };
        let (remove, grip): (Element<'_, Message>, Element<'_, Message>) = if hovered || dragged {
            (
                if active || self.queue_drag.is_some() {
                    Space::with_width(action_size).into()
                } else {
                    button(icon(IconKind::Close, tone, metrics.icon_size))
                        .width(action_size)
                        .padding(0)
                        .style(|theme, status| shell_control_style(theme, status, false))
                        .on_press(Message::RemoveQueueRow(index))
                        .into()
                },
                mouse_area(
                    container(icon(IconKind::Grip, tone, metrics.icon_size)).center(action_size),
                )
                .interaction(mouse::Interaction::Grab)
                .on_press(Message::StartQueueDrag(index))
                .into(),
            )
        } else {
            (
                Space::with_width(action_size).into(),
                Space::with_width(action_size).into(),
            )
        };
        let duration = track
            .duration_secs
            .map(|secs| format_mm_ss(f64::from(secs)))
            .unwrap_or_else(|| "—".to_string());
        let details = column![
            text_semibold(truncate_label(&track.title, if hovered { 15 } else { 19 }))
                .size(sizes.caption),
            text(truncate_label(&format_artists(track), 19))
                .size(sizes.caption)
                .style(|theme| iced_text::Style {
                    color: Some(muted_text_color(theme))
                }),
        ]
        .width(Length::Fill)
        .clip(true);
        let content = row![
            cover,
            details,
            text(duration)
                .size(sizes.caption)
                .shaping(iced_text::Shaping::Basic),
            remove,
            grip
        ]
        .spacing(metrics.compact_gap)
        .height(Length::Fill)
        .align_y(Alignment::Center);
        let card = container(content)
            .width(Length::Fill)
            .height(SHELL.size.queue_panel.row_height)
            .padding([0.0, metrics.compact_gap])
            .style(move |theme| crate::theme_glass::queue_row_style(theme, active, drop_target));
        mouse_area(card)
            .on_enter(Message::QueueHover(index, true))
            .on_exit(Message::QueueHover(index, false))
            .on_press(Message::QueueRowClicked(index))
            .on_right_press(Message::OpenQueueTrackContext(index))
            .into()
    }

    fn view_mini_player(&self) -> Element<'_, Message> {
        let now = Instant::now();
        let palette = self.current_palette(now);
        let bg = Shader::new(GradientBgProgram {
            palette,
            reveal_alpha: 1.0,
            dark_mode: true,
            time_secs: 0.0,
            low_res_animated: false,
        })
        .width(Length::Fill)
        .height(Length::Fill);

        let title_color = Color::from_rgba(1.0, 1.0, 1.0, 0.97);
        let subtle_text = Color::from_rgba(1.0, 1.0, 1.0, 0.66);
        let bold_font = self.ui_font.iced_font(iced::font::Weight::Bold);

        let cover_el = self.view_current_cover(164.0, 1.0, true);

        let max_dur = if self.duration_secs > 1.0 {
            self.duration_secs
        } else {
            1.0
        };
        let display_pos = self.seeking_pos.unwrap_or(self.position_secs).min(max_dur);
        let seek_bar = slider(0.0..=max_dur, display_pos, Message::SeekChanged)
            .on_release(Message::SeekReleased)
            .style(|t, s| glass_slider_style(t, s, true))
            .width(Length::Fill);

        let time_row = row![
            text(format_mm_ss(display_pos)).size(10).color(subtle_text),
            Space::with_width(Length::Fill),
            text(format_mm_ss(self.duration_secs))
                .size(10)
                .color(subtle_text),
        ]
        .width(Length::Fill);

        let play_btn_inner: Element<'_, Message> = match self.playback_state {
            PlaybackState::Playing => icon(IconKind::Pause, IconTone::Light, 15.0),
            PlaybackState::Buffering => text("...").size(12).color(title_color).into(),
            PlaybackState::Paused | PlaybackState::Stopped => {
                icon(IconKind::Play, IconTone::Light, 15.0)
            }
        };

        let transport_row = row![
            button(icon(IconKind::Prev, IconTone::Light, 14.0))
                .padding([5, 10])
                .style(|t, s| glass_overlay_pill_style(t, s, false, 1.0))
                .on_press(Message::PreviousTrack),
            button(play_btn_inner)
                .padding([5, 13])
                .style(|t, s| glass_overlay_pill_style(t, s, true, 1.0))
                .on_press(Message::TogglePause),
            button(icon(IconKind::Next, IconTone::Light, 14.0))
                .padding([5, 10])
                .style(|t, s| glass_overlay_pill_style(t, s, false, 1.0))
                .on_press(Message::NextTrack),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        let left_col = column![
            cover_el,
            seek_bar,
            time_row,
            container(transport_row)
                .width(Length::Fill)
                .align_x(Alignment::Center),
        ]
        .spacing(4)
        .width(170);

        let artist_album = match self.current_album.as_deref() {
            Some(alb) if !alb.is_empty() => format!("{} • {alb}", self.current_artist),
            _ => self.current_artist.clone(),
        };

        let right_header = row![
            column![
                text_bold(truncate_label(&self.current_title, 34))
                    .size(18)
                    .color(title_color),
                text(truncate_label(&artist_album, 44))
                    .size(12)
                    .color(subtle_text),
            ]
            .spacing(2)
            .width(Length::Fill),
            button(icon(IconKind::ChevronDown, IconTone::Light, 15.0))
                .padding([5, 8])
                .style(|t, s| glass_overlay_pill_style(t, s, false, 1.0))
                .on_press(Message::ToggleMiniPlayer),
        ]
        .spacing(8)
        .align_y(Alignment::Start);

        let lyrics_block: Element<'_, Message> = if let Some(ref doc) = self.current_lyrics {
            let pos_ms = if display_pos.is_finite() && display_pos > 0.0 {
                (display_pos * 1000.0).round() as u64
            } else {
                0
            };
            let effective_ms = {
                let clamped = i64::try_from(pos_ms).unwrap_or(i64::MAX);
                let shifted = clamped.saturating_add(doc.offset_ms);
                if shifted <= 0 {
                    0
                } else {
                    shifted as u64
                }
            };
            let active_idx = doc.active_line_index(pos_ms).unwrap_or(0);
            let mut lines_col = column![].spacing(8).width(Length::Fill);

            if let Some(active_line) = doc.lines.get(active_idx) {
                let active_widget: Element<'_, Message> = if doc.format == LyricFormat::WordSynced
                    && !active_line.words.is_empty()
                {
                    let direct_len: usize = active_line.words.iter().map(|w| w.text.len()).sum();
                    let insert_space = direct_len < active_line.text.len();
                    let mut spans = Vec::with_capacity(active_line.words.len() * 2);
                    for (w_idx, word) in active_line.words.iter().enumerate() {
                        if insert_space && w_idx > 0 {
                            spans.push(
                                span(" ")
                                    .color(Color::from_rgba(1.0, 1.0, 1.0, 0.45))
                                    .font(bold_font),
                            );
                        }
                        let p = word_highlight_progress(word, effective_ms);
                        spans.push(
                            span(word.text.as_str())
                                .color(word_span_color(p, 1.0, true))
                                .font(bold_font),
                        );
                    }
                    rich_text(spans).size(18).into()
                } else if doc.format != LyricFormat::Plain {
                    let next_start = doc.lines.get(active_idx + 1).map(|n| n.start_ms);
                    let line_end = active_line
                        .end_ms
                        .or(next_start)
                        .unwrap_or_else(|| active_line.start_ms.saturating_add(4500));
                    let tokens = synthesize_line_word_tokens(
                        &active_line.text,
                        active_line.start_ms,
                        line_end,
                    );
                    if tokens.is_empty() {
                        text_bold(active_line.text.as_str())
                            .size(18)
                            .color(title_color)
                            .into()
                    } else {
                        let space_separated = active_line.text.chars().any(char::is_whitespace);
                        let mut spans = Vec::with_capacity(tokens.len() * 2);
                        for (tok_idx, (tok, w_start, w_end)) in tokens.iter().enumerate() {
                            if space_separated && tok_idx > 0 {
                                spans.push(
                                    span(" ")
                                        .color(Color::from_rgba(1.0, 1.0, 1.0, 0.45))
                                        .font(bold_font),
                                );
                            }
                            let pseudo = LyricWord {
                                start_ms: *w_start,
                                end_ms: *w_end,
                                text: String::new(),
                                roman: None,
                            };
                            let p = word_highlight_progress(&pseudo, effective_ms);
                            spans.push(
                                span(tok.clone())
                                    .color(word_span_color(p, 1.0, true))
                                    .font(bold_font),
                            );
                        }
                        rich_text(spans).size(18).into()
                    }
                } else {
                    text_bold(active_line.text.as_str())
                        .size(18)
                        .color(title_color)
                        .into()
                };

                lines_col = lines_col.push(
                    button(active_widget)
                        .width(Length::Fill)
                        .padding(0)
                        .style(move |_, _| button::Style {
                            background: Some(Background::Color(Color::TRANSPARENT)),
                            text_color: title_color,
                            ..Default::default()
                        })
                        .on_press(Message::SeekToLyricLine(active_line.start_ms)),
                );
            }

            for (step, next_line) in doc.lines.iter().skip(active_idx + 1).take(2).enumerate() {
                let alpha = if step == 0 { 0.56 } else { 0.34 };
                lines_col = lines_col.push(
                    button(
                        text_semibold(next_line.text.as_str())
                            .size(15)
                            .color(Color::from_rgba(1.0, 1.0, 1.0, alpha)),
                    )
                    .width(Length::Fill)
                    .padding(0)
                    .style(move |_, _| button::Style {
                        background: Some(Background::Color(Color::TRANSPARENT)),
                        text_color: Color::from_rgba(1.0, 1.0, 1.0, alpha),
                        ..Default::default()
                    })
                    .on_press(Message::SeekToLyricLine(next_line.start_ms)),
                );
            }

            lines_col.into()
        } else {
            let msg = self
                .lyrics_status
                .as_deref()
                .unwrap_or("Chưa có lời bài hát cho bài này.");
            text(msg).size(13).color(subtle_text).into()
        };

        let right_col = column![right_header, Space::with_height(10), lyrics_block]
            .width(Length::Fill)
            .height(Length::Fill);

        let foreground = container(
            row![left_col, right_col]
                .spacing(18)
                .width(Length::Fill)
                .height(Length::Fill),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .padding([16, 18])
        .style(|_| container::Style {
            background: Some(Background::Color(Color::from_rgba(0.06, 0.06, 0.08, 0.34))),
            ..Default::default()
        });

        stack![bg, foreground]
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    }
}

impl Drop for YouRustApp {
    fn drop(&mut self) {
        self.shutdown_resources();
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

fn playback_mode_icon(mode: RepeatMode) -> (IconKind, &'static str) {
    match mode {
        RepeatMode::Off => (IconKind::RepeatOff, "Tắt lặp"),
        RepeatMode::All => (IconKind::Repeat, "Lặp mãi"),
        RepeatMode::One => (IconKind::Repeat, "Lặp một bài"),
        RepeatMode::Once => (IconKind::RepeatOnce, "Lặp 1 lần"),
        RepeatMode::Shuffle => (IconKind::Shuffle, "Đảo bài"),
    }
}

fn select_sharp_thumb_candidates(
    thumbs: &[Thumbnail],
    fetch_px: u32,
) -> Option<(String, Vec<String>)> {
    let best = select_thumbnail(thumbs, 1000)?;
    let candidates = artwork_candidate_urls(&best.url, fetch_px);
    let cache_key = candidates
        .first()
        .cloned()
        .unwrap_or_else(|| best.url.clone());
    Some((cache_key, candidates))
}

fn collect_thumb_candidates_from_tracks(tracks: &[TrackSummary]) -> Vec<(String, Vec<String>)> {
    let mut items = Vec::new();
    for tr in tracks.iter().take(MAX_THUMBS_PER_BATCH) {
        if let Some(p) = select_sharp_thumb_candidates(&tr.thumbnails, THUMB_FETCH_PX) {
            items.push(p);
        }
    }
    items
}

fn collect_feed_thumb_candidates(feed: &HomeFeed) -> Vec<(String, Vec<String>)> {
    let mut items = Vec::new();
    for sec in &feed.sections {
        for tr in &sec.tracks {
            if let Some(p) = select_sharp_thumb_candidates(&tr.thumbnails, THUMB_FETCH_PX) {
                items.push(p);
            }
        }
        for alb in &sec.albums {
            if let Some(p) = select_sharp_thumb_candidates(&alb.thumbnails, THUMB_FETCH_PX) {
                items.push(p);
            }
        }
        for pl in &sec.playlists {
            if let Some(p) = select_sharp_thumb_candidates(&pl.thumbnails, THUMB_FETCH_PX) {
                items.push(p);
            }
        }
    }
    items
}

fn truncate_label(s: &str, max_chars: usize) -> String {
    let count = s.chars().count();
    if count <= max_chars {
        return s.to_string();
    }
    let keep = max_chars.saturating_sub(1);
    let mut out: String = s.chars().take(keep).collect();
    out.push('…');
    out
}

fn thumb_placeholder<'a>(size: f32) -> Element<'a, Message> {
    let radius = (size * 0.14).clamp(8.0, 22.0);
    let icon_size = (size * 0.34).clamp(14.0, 36.0);
    container(icon(IconKind::MusicNote, IconTone::MutedDark, icon_size))
        .width(size)
        .height(size)
        .align_x(Alignment::Center)
        .align_y(Alignment::Center)
        .style(move |t| glass_placeholder_style(t, radius))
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

fn track_watch_url(track_id: &str) -> String {
    format!("https://music.youtube.com/watch?v={track_id}")
}

fn track_to_queue_item(track: &TrackSummary) -> QueueItem {
    let url = track_watch_url(&track.id.0);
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

static LAST_CURSOR_POS: AtomicU64 = AtomicU64::new(0);
static LAST_WINDOW_SIZE: AtomicU64 = AtomicU64::new(0);

fn pack_f32_pair(a: f32, b: f32) -> u64 {
    ((a.to_bits() as u64) << 32) | (b.to_bits() as u64)
}

fn unpack_f32_pair(raw: u64) -> (f32, f32) {
    let a = f32::from_bits((raw >> 32) as u32);
    let b = f32::from_bits((raw & 0xFFFF_FFFF) as u32);
    (a, b)
}

fn store_cursor_pos(pos: Point) {
    LAST_CURSOR_POS.store(pack_f32_pair(pos.x, pos.y), Ordering::Relaxed);
}

fn load_cursor_pos() -> Point {
    let (x, y) = unpack_f32_pair(LAST_CURSOR_POS.load(Ordering::Relaxed));
    Point::new(x, y)
}

fn store_window_size(size: Size) {
    LAST_WINDOW_SIZE.store(pack_f32_pair(size.width, size.height), Ordering::Relaxed);
}

fn load_window_size() -> Size {
    let raw = LAST_WINDOW_SIZE.load(Ordering::Relaxed);
    if raw == 0 {
        return Size::new(1200.0, 780.0);
    }
    let (w, h) = unpack_f32_pair(raw);
    Size::new(w.max(320.0), h.max(240.0))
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
        Event::Window(window::Event::Resized(size)) if size.width <= 1.0 || size.height <= 1.0 => {
            Some(Message::WindowMinimized)
        }
        Event::Window(window::Event::Resized(size)) => {
            store_window_size(size);
            let min = SHELL.size.window_min();
            (size.width < min.width || size.height < min.height)
                .then_some(Message::EnforceWindowMinimum(size))
        }
        Event::Mouse(mouse::Event::CursorMoved { position }) => {
            store_cursor_pos(position);
            None
        }
        Event::Keyboard(keyboard::Event::KeyPressed {
            key: keyboard::Key::Named(keyboard::key::Named::Escape),
            ..
        }) => Some(Message::EscapePressed),
        Event::Keyboard(keyboard::Event::KeyPressed {
            key: keyboard::Key::Character(ref ch),
            modifiers,
            ..
        }) if modifiers.control() && ch.eq_ignore_ascii_case("k") => {
            Some(Message::OpenCommandPalette)
        }
        Event::Keyboard(keyboard::Event::KeyPressed {
            key: keyboard::Key::Character(ref ch),
            modifiers,
            ..
        }) if modifiers.control() && ch.eq_ignore_ascii_case("m") => {
            Some(Message::ToggleMiniPlayer)
        }
        _ => None,
    }
}

fn resize_native_window(id: window::Id, edge: u32) -> Task<Message> {
    #[cfg(windows)]
    {
        use iced::window::raw_window_handle::RawWindowHandle;
        use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
        use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, SC_SIZE, WM_SYSCOMMAND};
        window::run_with_handle(id, move |window_handle| {
            if let RawWindowHandle::Win32(handle) = window_handle.as_raw() {
                let hwnd = HWND(handle.hwnd.get() as *mut _);
                // SAFETY: iced runs this closure while the native window handle is valid.
                let _ = unsafe {
                    PostMessageW(
                        hwnd,
                        WM_SYSCOMMAND,
                        WPARAM((SC_SIZE | edge) as usize),
                        LPARAM(0),
                    )
                };
            }
            Message::NoOp
        })
    }
    #[cfg(not(windows))]
    {
        let _ = (id, edge);
        Task::none()
    }
}

#[cfg(windows)]
#[repr(C)]
struct SystemPowerStatus {
    ac_line_status: u8,
    battery_flag: u8,
    battery_life_percent: u8,
    system_status_flag: u8,
    battery_life_time: u32,
    battery_full_life_time: u32,
}

#[cfg(windows)]
extern "system" {
    fn GetSystemPowerStatus(lp_system_power_status: *mut SystemPowerStatus) -> i32;
}

fn is_battery_saver_active() -> bool {
    #[cfg(windows)]
    {
        let mut status = SystemPowerStatus {
            ac_line_status: 0,
            battery_flag: 0,
            battery_life_percent: 0,
            system_status_flag: 0,
            battery_life_time: 0,
            battery_full_life_time: 0,
        };
        // SAFETY: `status` points to a valid initialized `SYSTEM_POWER_STATUS` buffer on the stack.
        let ok = unsafe { GetSystemPowerStatus(&mut status) };
        ok != 0 && status.system_status_flag == 1
    }
    #[cfg(not(windows))]
    {
        false
    }
}

#[cfg(windows)]
#[link(name = "user32")]
extern "system" {
    fn SystemParametersInfoW(
        ui_action: u32,
        ui_param: u32,
        pv_param: *mut u32,
        f_win_ini: u32,
    ) -> i32;
}

fn is_windows_reduced_motion() -> bool {
    // Unit tests exercise motion preferences independently of the desktop settings.
    if cfg!(test) {
        return false;
    }
    #[cfg(windows)]
    {
        const SPI_GETCLIENTAREAANIMATION: u32 = 0x1042;
        let mut enabled: u32 = 1;
        // SAFETY: `enabled` is an initialized 32-bit `BOOL` out-parameter on the stack.
        let ok = unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, &mut enabled, 0) };
        ok != 0 && enabled == 0
    }
    #[cfg(not(windows))]
    {
        false
    }
}

fn effective_preset(selected: LyricEffectPreset, battery_saver: bool) -> LyricEffectPreset {
    if battery_saver && selected == LyricEffectPreset::Full {
        LyricEffectPreset::Light
    } else {
        selected
    }
}

fn effective_preset_with_motion(
    selected: LyricEffectPreset,
    battery_saver: bool,
    reduced_motion: bool,
) -> LyricEffectPreset {
    if reduced_motion {
        LyricEffectPreset::Off
    } else {
        effective_preset(selected, battery_saver)
    }
}

fn cycle_lyric_layers_quick(current: LyricLayers) -> LyricLayers {
    match (
        current.show_original,
        current.show_translit,
        current.show_translation,
    ) {
        (true, false, false) => LyricLayers {
            show_original: true,
            show_translit: true,
            show_translation: false,
        },
        (true, true, false) => LyricLayers {
            show_original: true,
            show_translit: true,
            show_translation: true,
        },
        _ => LyricLayers {
            show_original: true,
            show_translit: false,
            show_translation: false,
        },
    }
}

fn toggle_lyric_layer(current: LyricLayers, kind: LyricLayerKind) -> LyricLayers {
    let mut next = current;
    match kind {
        LyricLayerKind::Original => next.show_original = !next.show_original,
        LyricLayerKind::Translit => next.show_translit = !next.show_translit,
        LyricLayerKind::Translation => next.show_translation = !next.show_translation,
    }
    if !next.show_original && !next.show_translit && !next.show_translation {
        next.show_original = true;
    }
    next
}

#[cfg(test)]
fn lyric_quick_mode_label(layers: LyricLayers) -> &'static str {
    match (
        layers.show_original,
        layers.show_translit,
        layers.show_translation,
    ) {
        (true, false, false) => "Chế độ: Gốc",
        (true, true, false) => "Chế độ: Gốc + Phiên âm",
        (true, true, true) => "Chế độ: Gốc + Phiên âm + Dịch",
        _ => "Chế độ: Tùy chỉnh",
    }
}

fn lyrics_provider_label(pref: Option<&str>) -> &'static str {
    match pref.map(str::trim) {
        None | Some("") | Some("auto") => "Tự động",
        Some(p) if p.eq_ignore_ascii_case("betterlyrics") => "Better Lyrics",
        Some(p) if p.eq_ignore_ascii_case("binilyrics") => "BiniLyrics",
        Some(p) if p.eq_ignore_ascii_case("unison") => "Unison",
        Some(p) if p.eq_ignore_ascii_case("lrclib") => "LRCLIB",
        Some(p) if p.eq_ignore_ascii_case("ytm") => "YouTube",
        Some(p) if p.eq_ignore_ascii_case("qq") => "QQ Music",
        Some(p) if p.eq_ignore_ascii_case("netease") => "NetEase",
        Some(p) if p.eq_ignore_ascii_case("kugou") => "Kugou",
        Some(_) => "Tùy chọn",
    }
}

fn synthesize_line_word_tokens(
    line_text: &str,
    start_ms: u64,
    end_ms: u64,
) -> Vec<(String, u64, u64)> {
    let trimmed = line_text.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }

    let raw_tokens: Vec<String> = if trimmed.chars().any(char::is_whitespace) {
        trimmed
            .split_whitespace()
            .map(ToString::to_string)
            .collect()
    } else {
        let chars: Vec<char> = trimmed.chars().collect();
        chars
            .chunks(2)
            .map(|c| c.iter().collect::<String>())
            .collect()
    };

    if raw_tokens.is_empty() {
        return Vec::new();
    }

    let span_ms = end_ms.saturating_sub(start_ms).clamp(800, 9000);
    let total_weight: u64 = raw_tokens
        .iter()
        .map(|t| (t.chars().count() as u64).max(1))
        .sum::<u64>()
        .max(1);

    let mut out = Vec::with_capacity(raw_tokens.len());
    let mut acc_weight = 0u64;
    for tok in raw_tokens {
        let w = (tok.chars().count() as u64).max(1);
        let tok_start = start_ms + (span_ms * acc_weight) / total_weight;
        acc_weight += w;
        let tok_end = start_ms + (span_ms * acc_weight) / total_weight;
        out.push((tok, tok_start, tok_end.max(tok_start + 40)));
    }
    out
}

fn word_highlight_progress(word: &LyricWord, effective_ms: u64) -> f32 {
    if effective_ms < word.start_ms {
        0.0
    } else if word.end_ms <= word.start_ms || effective_ms >= word.end_ms {
        1.0
    } else {
        ((effective_ms - word.start_ms) as f32 / (word.end_ms - word.start_ms) as f32)
            .clamp(0.0, 1.0)
    }
}

fn word_span_color(progress: f32, reveal: f32, primary_line: bool) -> Color {
    let p = progress.clamp(0.0, 1.0);
    let smooth = p * p * (3.0 - 2.0 * p);
    let (base_a, done_a) = if primary_line {
        (0.34, 0.99)
    } else {
        (0.30, 0.86)
    };
    let alpha = (base_a + (done_a - base_a) * smooth) * reveal;
    let crest = (p * std::f32::consts::PI).sin().max(0.0);
    let g = 1.0 - 0.03 * crest;
    let b = 1.0 - 0.14 * crest;
    Color::from_rgba(1.0, g, b, alpha)
}

fn ease_out_quint(t: f32) -> f32 {
    let inv = 1.0 - t.clamp(0.0, 1.0);
    1.0 - inv.powi(5)
}

fn ease_out_expo(t: f32) -> f32 {
    if t >= 1.0 {
        1.0
    } else {
        1.0 - 2.0_f32.powf(-10.0 * t.max(0.0))
    }
}

fn section_slide_offset(elapsed_secs: f32) -> f32 {
    let raw = (elapsed_secs / SECTION_TRANSITION_SECS).clamp(0.0, 1.0);
    (1.0 - ease_out_quint(raw)) * 16.0
}

fn play_pulse_icon_size(elapsed_secs: f32, base_px: f32) -> f32 {
    let raw = (elapsed_secs / PLAY_PULSE_SECS).clamp(0.0, 1.0);
    if raw >= 1.0 {
        return base_px;
    }
    let decay = (-6.5 * raw).exp();
    let scale = 1.0 - 0.22 * decay * (raw * 11.5).cos();
    base_px * scale
}

fn make_demo_line(start_ms: u64, tokens: &[(&str, u64)], translation: &str) -> LyricLine {
    let mut cursor = start_ms;
    let mut words = Vec::with_capacity(tokens.len());
    let mut text = String::new();
    for (idx, (tok, dur_ms)) in tokens.iter().enumerate() {
        let end_ms = cursor + dur_ms;
        words.push(LyricWord {
            start_ms: cursor,
            end_ms,
            text: (*tok).to_string(),
            roman: None,
        });
        if idx > 0 && tok.chars().all(|c| c.is_ascii_alphanumeric()) {
            text.push(' ');
        }
        text.push_str(tok);
        cursor = end_ms;
    }
    LyricLine {
        start_ms,
        end_ms: Some(cursor),
        text,
        words,
        roman: None,
        translation: Some(translation.to_string()),
    }
}

fn build_demo_word_synced_lyrics() -> LyricsDocument {
    let lines = vec![
        make_demo_line(
            0,
            &[("밤", 650), ("하늘", 900), ("빛나는", 1000), ("별빛", 1100)],
            "Ánh sao tỏa sáng trên bầu trời đêm",
        ),
        make_demo_line(
            3_900,
            &[("사랑해", 1200), ("기억해", 1200), ("항상", 1200)],
            "Yêu thương và nhớ mãi không quên",
        ),
        make_demo_line(
            7_800,
            &[("风", 700), ("吹过", 1100), ("寂寞", 1000), ("街道", 1100)],
            "Gió thổi qua con phố lặng lẽ",
        ),
        make_demo_line(
            12_000,
            &[("星光", 900), ("照亮", 1000), ("我们", 900), ("梦想", 1200)],
            "Ánh sao soi sáng ước mơ chúng ta",
        ),
        make_demo_line(
            16_300,
            &[
                ("Walking", 900),
                ("through", 800),
                ("the", 500),
                ("night", 1200),
            ],
            "Bước đi xuyên qua màn đêm tĩnh lặng",
        ),
        make_demo_line(
            20_000,
            &[("오늘도", 1000), ("함께", 900), ("노래해", 1400)],
            "Hôm nay cũng cùng nhau cất tiếng hát",
        ),
        make_demo_line(
            23_800,
            &[("月亮", 1000), ("代表", 1000), ("我的", 800), ("心", 1200)],
            "Ánh trăng nói hộ lòng tôi",
        ),
        make_demo_line(
            28_200,
            &[
                ("Shining", 1100),
                ("like", 800),
                ("morning", 1100),
                ("light", 1200),
            ],
            "Rực rỡ tựa ánh nắng ban mai",
        ),
        make_demo_line(
            32_800,
            &[
                ("시간이", 1100),
                ("흘러도", 1200),
                ("변치", 900),
                ("않아", 1300),
            ],
            "Dẫu thời gian trôi vẫn chẳng đổi thay",
        ),
        make_demo_line(
            37_600,
            &[
                ("永远", 1100),
                ("相信", 1100),
                ("希望", 1200),
                ("还在", 1200),
            ],
            "Mãi tin rằng hy vọng vẫn còn đây",
        ),
    ];

    let mut doc = LyricsDocument {
        provider: "demo-word-sync".to_string(),
        format: LyricFormat::WordSynced,
        lines,
        offset_ms: 0,
        matched_title: Some("Demo Word-Synced Lyrics".to_string()),
        matched_artist: Some("YouRust Offline Benchmark".to_string()),
        duration_secs: Some(45),
        language: None,
        attribution: None,
    };
    populate_transliterations(&mut doc);
    doc
}

fn now_playing_cover_placeholder<'a>(size: f32, reveal: f32) -> Element<'a, Message> {
    container(icon(IconKind::MusicNote, IconTone::Light, 72.0))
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
                radius: SHELL.radius.cover_large.into(),
                ..Default::default()
            },
            ..Default::default()
        })
        .into()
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

/// Launches the `iced` GUI application window.
pub fn run_gui(init: UiInitConfig, config_path: Option<PathBuf>) -> Result<(), iced::Error> {
    let default_font = init
        .app_config
        .general
        .font
        .iced_font(iced::font::Weight::Normal);
    iced::application("YouRust", YouRustApp::update, YouRustApp::view)
        .default_font(default_font)
        .subscription(YouRustApp::subscription)
        .theme(YouRustApp::theme)
        .window(window::Settings {
            size: Size::new(MAIN_WINDOW_SIZE.0, MAIN_WINDOW_SIZE.1),
            min_size: Some(Size::new(MINI_WINDOW_SIZE.0, MINI_WINDOW_SIZE.1)),
            decorations: !cfg!(windows),
            exit_on_close_request: false,
            ..window::Settings::default()
        })
        .run_with(move || {
            let (mut app, task) = YouRustApp::new(init);
            if let Some(path) = config_path {
                app.config_path = path;
            }
            (app, task)
        })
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
            demo_lyrics: false,
            system_integration: false,
            start_in_tray: false,
            start_in_mini: false,
            exit_after_secs: None,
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

    #[test]
    fn lyric_offset_adjustment_updates_active_line_and_resets() {
        let tmp_dir = PathBuf::from("target")
            .join("test-tmp")
            .join("ui-t8-offset");
        let _ = std::fs::remove_dir_all(&tmp_dir);
        let (mut app, _) = YouRustApp::new(UiInitConfig {
            app_config: AppConfig::default(),
            cache_dir: tmp_dir.join("cache"),
            data_dir: tmp_dir.join("data"),
            yt_dlp_path: None,
            autoplay_url: None,
            start_in_now_playing: true,
            demo_lyrics: false,
            system_integration: false,
            start_in_tray: false,
            start_in_mini: false,
            exit_after_secs: None,
        });

        let doc = yourust_lyrics::parse_lrc("[00:10.00]Line 1\n[00:15.00]Line 2\n", "lrclib")
            .expect("valid test LRC");
        app.current_track_id = Some("vid123".to_string());
        app.current_title = "Song".to_string();
        app.current_artist = "Artist".to_string();
        app.position_secs = 9.9;
        app.current_lyrics = Some(doc);

        assert_eq!(
            app.current_lyrics
                .as_ref()
                .and_then(|d| d.active_line_index(9_900)),
            None
        );

        let _ = app.update(Message::AdjustLyricOffset(200));
        assert_eq!(app.current_lyrics.as_ref().map(|d| d.offset_ms), Some(200));
        assert_eq!(
            app.current_lyrics
                .as_ref()
                .and_then(|d| d.active_line_index(9_900)),
            Some(0)
        );

        let _ = app.update(Message::ResetLyricOffset);
        assert_eq!(app.current_lyrics.as_ref().map(|d| d.offset_ms), Some(0));

        assert!(!app.unofficial_lyrics_enabled);
        assert!(!app.lyrics_service.unofficial_providers_enabled());
        let _ = app.update(Message::ToggleUnofficialLyricsProviders);
        assert!(app.unofficial_lyrics_enabled);
        assert!(app.lyrics_service.unofficial_providers_enabled());

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn effect_preset_switches_and_battery_saver_downgrades_full_to_light() {
        assert_eq!(
            effective_preset(LyricEffectPreset::Full, false),
            LyricEffectPreset::Full
        );
        assert_eq!(
            effective_preset(LyricEffectPreset::Full, true),
            LyricEffectPreset::Light
        );
        assert_eq!(
            effective_preset(LyricEffectPreset::Light, true),
            LyricEffectPreset::Light
        );
        assert_eq!(
            effective_preset(LyricEffectPreset::Off, true),
            LyricEffectPreset::Off
        );

        let tmp_dir = PathBuf::from("target")
            .join("test-tmp")
            .join("ui-t11-preset");
        let (mut app, _) = YouRustApp::new(UiInitConfig {
            app_config: AppConfig::default(),
            cache_dir: tmp_dir.join("cache"),
            data_dir: tmp_dir.join("data"),
            yt_dlp_path: None,
            autoplay_url: None,
            start_in_now_playing: true,
            demo_lyrics: false,
            system_integration: false,
            start_in_tray: false,
            start_in_mini: false,
            exit_after_secs: None,
        });
        assert_eq!(app.effect_preset, LyricEffectPreset::Full);

        let _ = app.update(Message::SetLyricEffectPreset(LyricEffectPreset::Light));
        assert_eq!(app.effect_preset, LyricEffectPreset::Light);

        let _ = app.update(Message::SetLyricEffectPreset(LyricEffectPreset::Off));
        assert_eq!(app.effect_preset, LyricEffectPreset::Off);

        app.battery_saver = true;
        app.effect_preset = LyricEffectPreset::Full;
        assert_eq!(app.effective_effect_preset(), LyricEffectPreset::Light);

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn lyric_layers_quick_cycle_and_independent_toggle_never_blank() {
        let mut layers = LyricLayers {
            show_original: true,
            show_translit: false,
            show_translation: false,
        };
        assert_eq!(lyric_quick_mode_label(layers), "Chế độ: Gốc");

        layers = cycle_lyric_layers_quick(layers);
        assert_eq!(
            layers,
            LyricLayers {
                show_original: true,
                show_translit: true,
                show_translation: false,
            }
        );
        assert_eq!(lyric_quick_mode_label(layers), "Chế độ: Gốc + Phiên âm");

        layers = cycle_lyric_layers_quick(layers);
        assert_eq!(
            layers,
            LyricLayers {
                show_original: true,
                show_translit: true,
                show_translation: true,
            }
        );
        assert_eq!(
            lyric_quick_mode_label(layers),
            "Chế độ: Gốc + Phiên âm + Dịch"
        );

        layers = cycle_lyric_layers_quick(layers);
        assert!(!layers.show_translit && !layers.show_translation && layers.show_original);

        let only_orig_forced = toggle_lyric_layer(layers, LyricLayerKind::Original);
        assert!(only_orig_forced.show_original);

        let custom = toggle_lyric_layer(layers, LyricLayerKind::Translation);
        assert!(custom.show_original && !custom.show_translit && custom.show_translation);
        assert_eq!(lyric_quick_mode_label(custom), "Chế độ: Tùy chỉnh");
    }

    #[test]
    fn word_highlight_progress_clamps_before_during_and_after_word() {
        let word = LyricWord {
            start_ms: 1_000,
            end_ms: 2_000,
            text: "별빛".to_string(),
            roman: Some("byeolbit".to_string()),
        };
        assert_eq!(word_highlight_progress(&word, 900), 0.0);
        assert!((word_highlight_progress(&word, 1_500) - 0.5).abs() < 1e-4);
        assert_eq!(word_highlight_progress(&word, 2_500), 1.0);
    }

    #[test]
    fn animation_tick_active_only_in_full_playing_focused_and_stops_on_minimize_or_unfocus() {
        let tmp_dir = PathBuf::from("target")
            .join("test-tmp")
            .join("ui-t11-anim-lifecycle");
        let (mut app, _) = YouRustApp::new(UiInitConfig {
            app_config: AppConfig::default(),
            cache_dir: tmp_dir.join("cache"),
            data_dir: tmp_dir.join("data"),
            yt_dlp_path: None,
            autoplay_url: None,
            start_in_now_playing: true,
            demo_lyrics: true,
            system_integration: false,
            start_in_tray: false,
            start_in_mini: false,
            exit_after_secs: None,
        });
        app.battery_saver = false;
        app.playback_state = PlaybackState::Playing;
        assert!(app.is_full_live_animating());
        assert!(app.has_active_animation());

        let t0 = Instant::now();
        let _ = app.update(Message::AnimationTick(t0));
        let _ = app.update(Message::AnimationTick(t0 + Duration::from_millis(50)));
        assert!(app.shader_elapsed_secs > 0.0);

        let _ = app.update(Message::SetLyricEffectPreset(LyricEffectPreset::Light));
        app.battery_saver = false;
        assert!(!app.is_full_live_animating());
        assert!(!app.has_active_animation());

        let _ = app.update(Message::SetLyricEffectPreset(LyricEffectPreset::Full));
        app.battery_saver = false;
        assert!(app.has_active_animation());

        let _ = app.update(Message::WindowMinimized);
        assert!(!app.has_active_animation());

        let _ = app.update(Message::WindowFocusChanged(true));
        app.battery_saver = false;
        assert!(app.has_active_animation());

        let _ = app.update(Message::WindowFocusChanged(false));
        assert!(!app.has_active_animation());

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn demo_word_synced_lyrics_has_words_translit_and_translation() {
        let doc = build_demo_word_synced_lyrics();
        assert_eq!(doc.format, LyricFormat::WordSynced);
        assert!(!doc.lines.is_empty());
        assert!(doc.lines.iter().any(|l| l.roman.is_some()));
        assert!(doc
            .lines
            .iter()
            .any(|l| l.words.iter().any(|w| w.roman.is_some())));
        assert!(doc.lines.iter().all(|l| l.translation.is_some()));
    }

    #[test]
    fn mini_player_mode_toggles_and_pauses_live_animations() {
        let tmp_dir = PathBuf::from("target").join("test-tmp").join("ui-t12-mini");
        let (mut app, _) = YouRustApp::new(UiInitConfig {
            app_config: AppConfig::default(),
            cache_dir: tmp_dir.join("cache"),
            data_dir: tmp_dir.join("data"),
            yt_dlp_path: None,
            autoplay_url: None,
            start_in_now_playing: true,
            demo_lyrics: true,
            system_integration: false,
            start_in_tray: false,
            start_in_mini: false,
            exit_after_secs: None,
        });
        app.battery_saver = false;
        app.playback_state = PlaybackState::Playing;
        assert!(!app.mini_mode);
        assert!(app.has_active_animation());

        let _ = app.update(Message::ToggleMiniPlayer);
        assert!(app.mini_mode);
        assert!(!app.has_active_animation());

        let _ = app.update(Message::ToggleMiniPlayer);
        assert!(!app.mini_mode);
        assert!(app.has_active_animation());

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn system_events_control_playback_and_window_visibility_and_pause_animations_when_hidden() {
        let tmp_dir = PathBuf::from("target")
            .join("test-tmp")
            .join("ui-t12-sysevents");
        let (mut app, _) = YouRustApp::new(UiInitConfig {
            app_config: AppConfig::default(),
            cache_dir: tmp_dir.join("cache"),
            data_dir: tmp_dir.join("data"),
            yt_dlp_path: None,
            autoplay_url: None,
            start_in_now_playing: true,
            demo_lyrics: true,
            system_integration: false,
            start_in_tray: false,
            start_in_mini: false,
            exit_after_secs: None,
        });
        app.battery_saver = false;
        app.playback_state = PlaybackState::Playing;
        assert!(app.has_active_animation());

        let _ = app.hide_to_tray();
        assert!(app.window_hidden);
        assert!(!app.has_active_animation());

        let _ = app.update(Message::SystemEventReceived(SystemEvent::ShowWindow));
        assert!(!app.window_hidden);
        assert!(app.has_active_animation());

        let _ = app.update(Message::SystemEventReceived(SystemEvent::ToggleMiniPlayer));
        assert!(app.mini_mode);
        let _ = app.update(Message::SystemEventReceived(SystemEvent::ShowWindow));
        assert!(!app.mini_mode);

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn discord_rpc_is_disabled_by_default_in_app_config() {
        let cfg = AppConfig::default();
        assert!(!cfg.platform.discord_rpc);
        assert!(cfg.platform.discord_client_id.is_empty());
        assert!(cfg.platform.close_to_tray);
        assert!(cfg.platform.smtc);
        assert!(cfg.platform.tray);
        assert!(cfg.platform.global_hotkeys);
        assert!(cfg.platform.single_instance);
    }

    #[test]
    fn hide_to_tray_releases_large_cover_and_trims_thumbnail_cache() {
        let tmp_dir = PathBuf::from("target")
            .join("test-tmp")
            .join("ui-t13-tray-trim");
        let (mut app, _) = YouRustApp::new(UiInitConfig {
            app_config: AppConfig::default(),
            cache_dir: tmp_dir.join("cache"),
            data_dir: tmp_dir.join("data"),
            yt_dlp_path: None,
            autoplay_url: None,
            start_in_now_playing: true,
            demo_lyrics: false,
            system_integration: false,
            start_in_tray: false,
            start_in_mini: false,
            exit_after_secs: None,
        });
        app.current_thumb_url = Some("https://img.example/keep.jpg".to_string());
        app.thumbnails.insert(
            "https://img.example/keep.jpg".to_string(),
            image::Handle::from_rgba(1, 1, vec![255, 255, 255, 255]),
        );
        app.thumbnails.insert(
            "https://img.example/drop.jpg".to_string(),
            image::Handle::from_rgba(1, 1, vec![0, 0, 0, 255]),
        );
        app.current_large_cover = Some(LargeCoverArt {
            url: "https://img.example/large.jpg".to_string(),
            handle: image::Handle::from_rgba(1, 1, vec![255, 0, 0, 255]),
            vinyl_handle: None,
        });

        let _ = app.hide_to_tray();
        assert!(app.window_hidden);
        assert!(app.current_large_cover.is_none());
        assert_eq!(app.thumbnails.len(), 1);
        assert!(app.thumbnails.contains_key("https://img.example/keep.jpg"));

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn media_mode_toggle_and_player_event_sync_cleanly() {
        let tmp_dir = PathBuf::from("target")
            .join("test-tmp")
            .join("ui-u3-mediamode");
        let (mut app, _) = YouRustApp::new(UiInitConfig {
            app_config: AppConfig::default(),
            cache_dir: tmp_dir.join("cache"),
            data_dir: tmp_dir.join("data"),
            yt_dlp_path: None,
            autoplay_url: None,
            start_in_now_playing: true,
            demo_lyrics: false,
            system_integration: false,
            start_in_tray: false,
            start_in_mini: false,
            exit_after_secs: None,
        });
        assert_eq!(app.media_mode, MediaMode::Audio);

        let _ = app.update(Message::ToggleMediaMode);
        assert_eq!(app.media_mode, MediaMode::Video);

        let _ = app.update(Message::PlayerEventReceived(PlayerEvent::MediaModeChanged(
            MediaMode::Audio,
        )));
        assert_eq!(app.media_mode, MediaMode::Audio);

        let _ = app.update(Message::SetMediaMode(MediaMode::Video));
        assert_eq!(app.media_mode, MediaMode::Video);

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn counterpart_resolved_updates_cache_and_status_for_video_mode() {
        let tmp_dir = PathBuf::from("target")
            .join("test-tmp")
            .join("ui-u6-counterpart");
        let (mut app, _) = YouRustApp::new(UiInitConfig {
            app_config: AppConfig::default(),
            cache_dir: tmp_dir.join("cache"),
            data_dir: tmp_dir.join("data"),
            yt_dlp_path: None,
            autoplay_url: None,
            start_in_now_playing: true,
            demo_lyrics: false,
            system_integration: false,
            start_in_tray: false,
            start_in_mini: false,
            exit_after_secs: None,
        });

        app.current_track_id = Some("J7p4bzqLvCw".to_string());
        app.resolving_counterpart_for = Some("J7p4bzqLvCw".to_string());
        app.media_mode = MediaMode::Video;

        let _ = app.update(Message::CounterpartResolved {
            source_id: "J7p4bzqLvCw".to_string(),
            video_id: Some("4NRXx6U8ABQ".to_string()),
            via: Some("video_search".to_string()),
        });

        assert_eq!(
            app.counterpart_cache.get("J7p4bzqLvCw").cloned(),
            Some(Some("4NRXx6U8ABQ".to_string()))
        );
        assert!(app.resolving_counterpart_for.is_none());
        assert!(app
            .status_message
            .as_deref()
            .is_some_and(|s| s.contains("Music Video") && s.contains("video_search")));

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn synthesizes_karaoke_tokens_for_line_synced_vietnamese_and_cjk() {
        let vn = synthesize_line_word_tokens("Tháng tư là lời nói dối", 10_000, 13_000);
        assert_eq!(vn.len(), 6);
        assert_eq!(vn[0].0, "Tháng");
        assert_eq!(vn[0].1, 10_000);
        assert!(vn[5].2 >= 13_000);
        for pair in vn.windows(2) {
            assert!(pair[0].2 >= pair[0].1);
            assert!(pair[1].1 <= pair[0].2);
        }

        let cjk = synthesize_line_word_tokens("星光照亮梦想", 5_000, 8_000);
        assert_eq!(cjk.len(), 3);
        assert_eq!(cjk[0].0, "星光");
        assert_eq!(cjk[1].0, "照亮");
        assert_eq!(cjk[2].0, "梦想");
    }

    #[test]
    fn lyrics_settings_popup_toggles_and_closes_when_leaving_lyrics() {
        let tmp_dir = PathBuf::from("target").join("test-tmp").join("ui-u8-popup");
        let (mut app, _) = YouRustApp::new(UiInitConfig {
            app_config: AppConfig::default(),
            cache_dir: tmp_dir.join("cache"),
            data_dir: tmp_dir.join("data"),
            yt_dlp_path: None,
            autoplay_url: None,
            start_in_now_playing: true,
            demo_lyrics: false,
            system_integration: false,
            start_in_tray: false,
            start_in_mini: false,
            exit_after_secs: None,
        });

        assert!(!app.lyrics_settings_open);
        let _ = app.update(Message::ToggleLyricsSettingsPopup);
        assert!(app.lyrics_settings_open);

        let _ = app.update(Message::SelectNowPlayingTab(NowPlayingTab::UpNext));
        assert!(!app.lyrics_settings_open);

        let _ = app.update(Message::SelectNowPlayingTab(NowPlayingTab::Lyrics));
        let _ = app.update(Message::ToggleLyricsSettingsPopup);
        assert!(app.lyrics_settings_open);
        let _ = app.update(Message::CloseNowPlaying);
        assert!(!app.lyrics_settings_open);

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn select_lyrics_provider_updates_preference_and_clears_active_lyrics() {
        let tmp_dir = PathBuf::from("target")
            .join("test-tmp")
            .join("ui-u8-provider");
        let (mut app, _) = YouRustApp::new(UiInitConfig {
            app_config: AppConfig::default(),
            cache_dir: tmp_dir.join("cache"),
            data_dir: tmp_dir.join("data"),
            yt_dlp_path: None,
            autoplay_url: None,
            start_in_now_playing: true,
            demo_lyrics: false,
            system_integration: false,
            start_in_tray: false,
            start_in_mini: false,
            exit_after_secs: None,
        });

        app.current_lyrics = Some(LyricsDocument {
            provider: "lrclib".to_string(),
            format: LyricFormat::LineSynced,
            lines: Vec::new(),
            offset_ms: 0,
            matched_title: None,
            matched_artist: None,
            duration_secs: None,
            language: None,
            attribution: None,
        });

        let _ = app.update(Message::SelectLyricsProvider(Some("LRCLIB".to_string())));
        assert_eq!(app.preferred_lyrics_provider.as_deref(), Some("lrclib"));
        assert!(app.current_lyrics.is_none());

        let _ = app.update(Message::SelectLyricsProvider(Some("qq".to_string())));
        assert!(app.unofficial_lyrics_enabled);
        assert!(app.lyrics_service.unofficial_providers_enabled());

        let _ = app.update(Message::SelectLyricsProvider(None));
        assert!(app.preferred_lyrics_provider.is_none());

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn live_search_debounce_ignores_stale_sequence_numbers() {
        let tmp_dir = PathBuf::from("target")
            .join("test-tmp")
            .join("ui-u9-live-search");
        let (mut app, _) = YouRustApp::new(UiInitConfig {
            app_config: AppConfig::default(),
            cache_dir: tmp_dir.join("cache"),
            data_dir: tmp_dir.join("data"),
            yt_dlp_path: None,
            autoplay_url: None,
            start_in_now_playing: false,
            demo_lyrics: false,
            system_integration: false,
            start_in_tray: false,
            start_in_mini: false,
            exit_after_secs: None,
        });

        let _ = app.update(Message::SearchInputChanged("so".to_string()));
        let stale_seq = app.search_request_seq;
        let _ = app.update(Message::SearchInputChanged("son tung".to_string()));
        let current_seq = app.search_request_seq;
        assert!(current_seq > stale_seq);

        // Stale debounced trigger is ignored cleanly.
        let _ = app.update(Message::DebouncedSearchFired {
            seq: stale_seq,
            query: "so".to_string(),
        });
        assert!(!app.searching);

        // Stale SearchFinished is ignored cleanly.
        let _ = app.update(Message::SearchFinished {
            seq: stale_seq,
            prefetch_limit: 2,
            result: Ok(SearchResults::default()),
        });
        assert!(app.search_results.is_none());

        // Clearing search clears results.
        let _ = app.update(Message::SearchInputChanged(String::new()));
        assert!(!app.searching);
        assert!(app.search_results.is_none());

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn track_context_menu_opens_closes_on_escape_and_inserts_play_next() {
        let tmp_dir = PathBuf::from("target")
            .join("test-tmp")
            .join("ui-u9-ctx-menu");
        let (mut app, _) = YouRustApp::new(UiInitConfig {
            app_config: AppConfig::default(),
            cache_dir: tmp_dir.join("cache"),
            data_dir: tmp_dir.join("data"),
            yt_dlp_path: None,
            autoplay_url: None,
            start_in_now_playing: false,
            demo_lyrics: false,
            system_integration: false,
            start_in_tray: false,
            start_in_mini: false,
            exit_after_secs: None,
        });

        let make_track = |id: &str, title: &str| TrackSummary {
            id: TrackId(id.to_string()),
            title: title.to_string(),
            artists: vec!["Sơn Tùng M-TP".to_string()],
            artist_refs: Vec::new(),
            album: None,
            duration_secs: Some(200),
            thumbnails: Vec::new(),
        };

        let t1 = make_track("T1", "Bài 1");
        let t2 = make_track("T2", "Bài 2");
        let t3 = make_track("T3", "Bài chèn tiếp");
        app.queue_tracks = vec![t1.clone(), t2.clone()];
        app.queue_index = Some(0);

        store_cursor_pos(Point::new(320.0, 240.0));
        let _ = app.update(Message::OpenTrackContextMenu {
            tracks: vec![t1, t3.clone()],
            index: 1,
            use_up_next_radio: true,
        });
        assert!(app.track_context_menu.is_some());

        let _ = app.update(Message::EscapePressed);
        assert!(app.track_context_menu.is_none());

        let _ = app.update(Message::PlayNextTrack(t3));
        assert_eq!(app.queue_tracks.len(), 3);
        assert_eq!(app.queue_tracks[1].id.0, "T3");

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn section_and_play_pulse_animations_settle_cleanly_to_idle() {
        assert!((section_slide_offset(0.0) - 16.0).abs() < 0.01);
        assert!((section_slide_offset(SECTION_TRANSITION_SECS)).abs() < 0.01);
        assert!(play_pulse_icon_size(0.0, 16.0) < 16.0);
        assert!((play_pulse_icon_size(PLAY_PULSE_SECS, 16.0) - 16.0).abs() < 0.01);

        let tmp_dir = PathBuf::from("target")
            .join("test-tmp")
            .join("ui-u10-anims");
        let (mut app, _) = YouRustApp::new(UiInitConfig {
            app_config: AppConfig::default(),
            cache_dir: tmp_dir.join("cache"),
            data_dir: tmp_dir.join("data"),
            yt_dlp_path: None,
            autoplay_url: None,
            start_in_now_playing: false,
            demo_lyrics: false,
            system_integration: false,
            start_in_tray: false,
            start_in_mini: false,
            exit_after_secs: None,
        });

        assert!(!app.has_active_animation());
        let _ = app.update(Message::SelectSection(NavSection::Browse));
        let _ = app.update(Message::TogglePause);
        assert!(app.section_anim_start.is_some());
        assert!(app.play_pulse_start.is_some());
        assert!(app.has_active_animation());

        let later = Instant::now() + Duration::from_secs(1);
        let _ = app.update(Message::AnimationTick(later));
        assert!(app.section_anim_start.is_none());
        assert!(app.play_pulse_start.is_none());
        assert!(!app.has_active_animation());

        // Equalizer ticks only while Playing & visible/focused, and stops immediately when unfocused.
        app.playback_state = PlaybackState::Playing;
        assert!(app.has_active_animation());
        let _ = app.update(Message::WindowFocusChanged(false));
        assert!(!app.has_active_animation());

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn right_drawer_toggles_and_sidebar_omits_queue() {
        let tmp_dir = PathBuf::from("target")
            .join("test-tmp")
            .join("ui-u12-drawer");
        let (mut app, _) = YouRustApp::new(UiInitConfig {
            app_config: AppConfig::default(),
            cache_dir: tmp_dir.join("cache"),
            data_dir: tmp_dir.join("data"),
            yt_dlp_path: None,
            autoplay_url: None,
            start_in_now_playing: false,
            demo_lyrics: false,
            system_integration: false,
            start_in_tray: false,
            start_in_mini: false,
            exit_after_secs: None,
        });

        assert_eq!(
            NavSection::LIBRARY,
            [NavSection::Library, NavSection::Playlists]
        );
        assert!(app.right_drawer_open);

        let _ = app.update(Message::ToggleRightDrawer);
        assert!(!app.right_drawer_open);

        let _ = app.update(Message::ToggleRightDrawer);
        assert!(app.right_drawer_open);

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn play_track_with_up_next_appends_deduped_recommendations_and_ignores_stale() {
        let tmp_dir = PathBuf::from("target")
            .join("test-tmp")
            .join("ui-u12-up-next");
        let (mut app, _) = YouRustApp::new(UiInitConfig {
            app_config: AppConfig::default(),
            cache_dir: tmp_dir.join("cache"),
            data_dir: tmp_dir.join("data"),
            yt_dlp_path: None,
            autoplay_url: None,
            start_in_now_playing: false,
            demo_lyrics: false,
            system_integration: false,
            start_in_tray: false,
            start_in_mini: false,
            exit_after_secs: None,
        });

        let make_track = |id: &str, title: &str| TrackSummary {
            id: TrackId(id.to_string()),
            title: title.to_string(),
            artists: vec!["Artist".to_string()],
            artist_refs: Vec::new(),
            album: None,
            duration_secs: Some(180),
            thumbnails: Vec::new(),
        };

        let seed = make_track("SEED_ID", "Seed Song");
        let manual = make_track("MANUAL_ID", "Manual Next");
        let rec1 = make_track("REC_1", "Rec One");
        let rec2 = make_track("REC_2", "Rec Two");

        let _ = app.update(Message::PlayTrackWithUpNext(seed.clone()));
        assert_eq!(app.queue_tracks.len(), 1);
        assert_eq!(app.queue_tracks[0].id.0, "SEED_ID");
        assert_eq!(app.queue_index, Some(0));
        assert!(app.up_next_loading);
        let active_seq = app.up_next_request_seq;

        let _ = app.update(Message::PlayNextTrack(manual.clone()));
        assert_eq!(app.queue_tracks.len(), 2);

        // Stale Up Next payload must be ignored.
        let _ = app.update(Message::UpNextLoaded {
            seq: active_seq.saturating_sub(1),
            seed_id: "SEED_ID".to_string(),
            result: Ok(vec![rec1.clone()]),
        });
        assert_eq!(app.queue_tracks.len(), 2);
        assert!(app.up_next_loading);

        // Active Up Next payload appends deduped tracks after seed + manual.
        let _ = app.update(Message::UpNextLoaded {
            seq: active_seq,
            seed_id: "SEED_ID".to_string(),
            result: Ok(vec![seed, manual, rec1.clone(), rec2, rec1]),
        });
        assert!(!app.up_next_loading);
        let ids: Vec<&str> = app.queue_tracks.iter().map(|t| t.id.0.as_str()).collect();
        assert_eq!(ids, vec!["SEED_ID", "MANUAL_ID", "REC_1", "REC_2"]);

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn selecting_sidebar_section_closes_lyrics_overlay_and_switches_page() {
        let tmp_dir = PathBuf::from("target")
            .join("test-tmp")
            .join("ui-u13-nav-close-lyrics");
        let (mut app, _) = YouRustApp::new(UiInitConfig {
            app_config: AppConfig::default(),
            cache_dir: tmp_dir.join("cache"),
            data_dir: tmp_dir.join("data"),
            yt_dlp_path: None,
            autoplay_url: None,
            start_in_now_playing: true,
            demo_lyrics: false,
            system_integration: false,
            start_in_tray: false,
            start_in_mini: false,
            exit_after_secs: None,
        });

        assert!(app.now_playing_open);
        let _ = app.update(Message::SelectSection(NavSection::Search));
        assert!(!app.now_playing_open);
        assert_eq!(app.section, NavSection::Search);

        let _ = app.update(Message::ToggleNowPlaying);
        assert!(app.now_playing_open);
        let _ = app.update(Message::SelectSection(NavSection::ListenNow));
        assert!(!app.now_playing_open);
        assert_eq!(app.section, NavSection::ListenNow);

        let _ = app.update(Message::NavigateHistory(false));
        assert!(app.now_playing_open);
        let _ = app.update(Message::NavigateHistory(true));
        assert!(!app.now_playing_open);
        assert_eq!(app.section, NavSection::ListenNow);

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn ui_font_selection_updates_active_font_and_cycles_cleanly() {
        let tmp_dir = PathBuf::from("target").join("test-tmp").join("ui-u13-font");
        let _ = std::fs::remove_dir_all(&tmp_dir);
        let (mut app, _) = YouRustApp::new(UiInitConfig {
            app_config: AppConfig::default(),
            cache_dir: tmp_dir.join("cache"),
            data_dir: tmp_dir.join("data"),
            yt_dlp_path: None,
            autoplay_url: None,
            start_in_now_playing: false,
            demo_lyrics: false,
            system_integration: false,
            start_in_tray: false,
            start_in_mini: false,
            exit_after_secs: None,
        });

        assert_eq!(app.ui_font, UiFont::SegoeUiVariable);

        let _ = app.update(Message::CycleUiFont);
        assert_eq!(app.ui_font, UiFont::Bahnschrift);

        let _ = app.update(Message::SetUiFont(UiFont::Georgia));
        assert_eq!(app.ui_font, UiFont::Georgia);

        let loaded = AppConfig::load_from_path(&tmp_dir.join("data").join("config.toml"))
            .expect("saved cfg");
        assert_eq!(loaded.general.font, UiFont::Georgia);

        let _ = app.update(Message::SetUiFont(UiFont::SegoeUiVariable));
        assert_eq!(app.ui_font, UiFont::SegoeUiVariable);
        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn lyrics_provider_menu_and_cycle_switch_sources_cleanly() {
        let tmp_dir = PathBuf::from("target")
            .join("test-tmp")
            .join("ui-u13-provider-menu");
        let (mut app, _) = YouRustApp::new(UiInitConfig {
            app_config: AppConfig::default(),
            cache_dir: tmp_dir.join("cache"),
            data_dir: tmp_dir.join("data"),
            yt_dlp_path: None,
            autoplay_url: None,
            start_in_now_playing: true,
            demo_lyrics: false,
            system_integration: false,
            start_in_tray: false,
            start_in_mini: false,
            exit_after_secs: None,
        });

        let _ = app.update(Message::ToggleLyricsProviderMenu);
        assert!(app.lyrics_provider_menu_open);
        let _ = app.update(Message::ToggleLyricsSettingsPopup);
        assert!(app.lyrics_settings_open);
        assert!(!app.lyrics_provider_menu_open);

        let _ = app.update(Message::CycleLyricsProvider(1));
        assert_eq!(
            app.preferred_lyrics_provider.as_deref(),
            Some("betterlyrics")
        );
        let _ = app.update(Message::CycleLyricsProvider(1));
        assert_eq!(app.preferred_lyrics_provider.as_deref(), Some("binilyrics"));
        let _ = app.update(Message::CycleLyricsProvider(-1));
        assert_eq!(
            app.preferred_lyrics_provider.as_deref(),
            Some("betterlyrics")
        );

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn word_shading_color_interpolates_smoothly_and_tracks_previous_line() {
        let unsung = word_span_color(0.0, 1.0, true);
        let mid = word_span_color(0.5, 1.0, true);
        let sung = word_span_color(1.0, 1.0, true);
        assert!(unsung.a < mid.a && mid.a < sung.a);
        assert!(mid.b < 0.95);
        assert!(sung.a > 0.95);

        let tmp_dir = PathBuf::from("target")
            .join("test-tmp")
            .join("ui-u15-shade-transition");
        let (mut app, _) = YouRustApp::new(UiInitConfig {
            app_config: AppConfig::default(),
            cache_dir: tmp_dir.join("cache"),
            data_dir: tmp_dir.join("data"),
            yt_dlp_path: None,
            autoplay_url: None,
            start_in_now_playing: true,
            demo_lyrics: true,
            system_integration: false,
            start_in_tray: false,
            start_in_mini: false,
            exit_after_secs: None,
        });
        let _ = app.snap_lyrics_if_changed(0.5);
        assert_eq!(app.last_active_lyric_line, Some(0));
        assert_eq!(app.prev_active_lyric_line, None);

        let _ = app.snap_lyrics_if_changed(4.2);
        assert_eq!(app.last_active_lyric_line, Some(1));
        assert_eq!(app.prev_active_lyric_line, Some(0));

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn modern_easing_and_right_drawer_slide_settle_cleanly() {
        assert!((ease_out_quint(0.0) - 0.0).abs() < 1e-6);
        assert!((ease_out_quint(1.0) - 1.0).abs() < 1e-6);
        assert!(ease_out_quint(0.25) > 0.5);
        assert!((ease_out_expo(0.0) - 0.0).abs() < 1e-3);
        assert!((ease_out_expo(1.0) - 1.0).abs() < 1e-6);
        assert!(ease_out_expo(0.25) > 0.5);

        let tmp_dir = PathBuf::from("target")
            .join("test-tmp")
            .join("ui-u16-modern-anims");
        let (mut app, _) = YouRustApp::new(UiInitConfig {
            app_config: AppConfig::default(),
            cache_dir: tmp_dir.join("cache"),
            data_dir: tmp_dir.join("data"),
            yt_dlp_path: None,
            autoplay_url: None,
            start_in_now_playing: false,
            demo_lyrics: false,
            system_integration: false,
            start_in_tray: false,
            start_in_mini: false,
            exit_after_secs: None,
        });

        let now = Instant::now();
        assert_eq!(app.right_drawer_width(now), SHELL.layout.queue_panel_width);
        assert!(!app.is_micro_animating());

        let _ = app.update(Message::ToggleRightDrawer);
        assert!(!app.right_drawer_open);
        assert!(app.drawer_anim_start.is_some());
        assert!(app.is_micro_animating());

        let mid = app.drawer_anim_start.expect("drawer anim started")
            + Duration::from_millis(SHELL.motion.duration_ms.page / 2);
        let w_mid = app.right_drawer_width(mid);
        assert!(w_mid > 0.0 && w_mid < SHELL.layout.queue_panel_width);

        let later = mid + Duration::from_secs(1);
        let _ = app.update(Message::AnimationTick(later));
        assert!(app.drawer_anim_start.is_none());
        assert_eq!(app.right_drawer_width(later), 0.0);
        assert!(!app.has_active_animation());

        let _ = app.update(Message::ToggleRightDrawer);
        assert!(app.right_drawer_open);
        assert!(app.drawer_anim_start.is_some());
        let later_open = Instant::now() + Duration::from_secs(1);
        let _ = app.update(Message::AnimationTick(later_open));
        assert!(app.drawer_anim_start.is_none());
        assert_eq!(
            app.right_drawer_width(later_open),
            SHELL.layout.queue_panel_width
        );
        assert!(!app.has_active_animation());

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn theme_mode_toggle_switches_and_persists_to_config() {
        let tmp_dir = PathBuf::from("target")
            .join("test-tmp")
            .join("ui-u17-theme-toggle");
        let _ = std::fs::remove_dir_all(&tmp_dir);
        let (mut app, _) = YouRustApp::new(UiInitConfig {
            app_config: AppConfig::default(),
            cache_dir: tmp_dir.join("cache"),
            data_dir: tmp_dir.join("data"),
            yt_dlp_path: None,
            autoplay_url: None,
            start_in_now_playing: false,
            demo_lyrics: false,
            system_integration: false,
            start_in_tray: false,
            start_in_mini: false,
            exit_after_secs: None,
        });

        assert!(!matches!(app.theme_mode, ThemeMode::Light));
        let _ = app.update(Message::ToggleThemeMode);
        assert_eq!(app.theme_mode, ThemeMode::Light);

        let loaded = AppConfig::load_from_path(&tmp_dir.join("data").join("config.toml"))
            .expect("saved theme cfg");
        assert_eq!(loaded.general.theme, ThemeMode::Light);

        let _ = app.update(Message::ToggleThemeMode);
        assert_eq!(app.theme_mode, ThemeMode::Dark);
        let loaded_dark = AppConfig::load_from_path(&tmp_dir.join("data").join("config.toml"))
            .expect("saved dark theme cfg");
        assert_eq!(loaded_dark.general.theme, ThemeMode::Dark);

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn settings_section_surface_style_and_reduced_motion_behave_cleanly() {
        let _guard = crate::theme_glass::TEST_THEME_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        assert_eq!(
            effective_preset_with_motion(LyricEffectPreset::Full, false, true),
            LyricEffectPreset::Off
        );
        assert_eq!(
            effective_preset_with_motion(LyricEffectPreset::Full, true, false),
            LyricEffectPreset::Light
        );

        let tmp_dir = PathBuf::from("target")
            .join("test-tmp")
            .join("ui-u18-settings");
        let _ = std::fs::remove_dir_all(&tmp_dir);
        let (mut app, _) = YouRustApp::new(UiInitConfig {
            app_config: AppConfig::default(),
            cache_dir: tmp_dir.join("cache"),
            data_dir: tmp_dir.join("data"),
            yt_dlp_path: None,
            autoplay_url: None,
            start_in_now_playing: true,
            demo_lyrics: false,
            system_integration: false,
            start_in_tray: false,
            start_in_mini: false,
            exit_after_secs: None,
        });

        assert_eq!(app.surface_style, SurfaceStyle::Glass);
        assert_eq!(
            crate::theme_glass::active_surface_style(),
            SurfaceStyle::Glass
        );

        let _ = app.update(Message::SetSurfaceStyle(SurfaceStyle::Flat));
        assert_eq!(app.surface_style, SurfaceStyle::Flat);
        assert_eq!(
            crate::theme_glass::active_surface_style(),
            SurfaceStyle::Flat
        );

        let loaded = AppConfig::load_from_path(&tmp_dir.join("data").join("config.toml"))
            .expect("saved surface_style cfg");
        assert_eq!(loaded.general.surface_style, SurfaceStyle::Flat);

        let _ = app.update(Message::SetSurfaceStyle(SurfaceStyle::Glass));
        assert_eq!(
            crate::theme_glass::active_surface_style(),
            SurfaceStyle::Glass
        );

        let _ = app.update(Message::SelectSection(NavSection::Settings));
        assert!(!app.now_playing_open);
        assert_eq!(app.section, NavSection::Settings);

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn u19_themes_visualizer_artwork_only_and_command_palette_work_cleanly() {
        let _guard = crate::theme_glass::TEST_THEME_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let tmp_dir = PathBuf::from("target")
            .join("test-tmp")
            .join("ui-u19-redesign");
        let _ = std::fs::remove_dir_all(&tmp_dir);
        let (mut app, _) = YouRustApp::new(UiInitConfig {
            app_config: AppConfig::default(),
            cache_dir: tmp_dir.join("cache"),
            data_dir: tmp_dir.join("data"),
            yt_dlp_path: None,
            autoplay_url: None,
            start_in_now_playing: true,
            demo_lyrics: false,
            system_integration: false,
            start_in_tray: false,
            start_in_mini: false,
            exit_after_secs: None,
        });

        assert_eq!(app.app_theme, AppTheme::AppleMusic);
        assert_eq!(crate::theme_glass::active_app_theme(), AppTheme::AppleMusic);
        assert!(app.visualizer_enabled);
        assert!(!app.artwork_only_mode);
        assert!(!app.command_palette_open);

        let _ = app.update(Message::SetAppTheme(AppTheme::SpinningRecord));
        assert_eq!(app.app_theme, AppTheme::SpinningRecord);
        assert_eq!(
            crate::theme_glass::active_app_theme(),
            AppTheme::SpinningRecord
        );
        app.playback_state = PlaybackState::Playing;
        let t0 = Instant::now();
        let _ = app.update(Message::AnimationTick(t0));
        let _ = app.update(Message::AnimationTick(t0 + Duration::from_millis(80)));
        assert!(app.vinyl_angle_rad > 0.0);

        let _ = app.update(Message::ToggleVisualizer);
        assert!(!app.visualizer_enabled);
        let _ = app.update(Message::ToggleArtworkOnly);
        assert!(app.artwork_only_mode);

        let _ = app.update(Message::OpenCommandPalette);
        assert!(app.command_palette_open);
        let _ = app.update(Message::CommandPaletteInputChanged("Spicy".into()));
        let matches = app.filtered_command_items();
        assert!(matches.iter().any(|(label, _, _)| label.contains("Spicy")));
        let _ = app.update(Message::CommandPaletteSubmit);
        assert!(!app.command_palette_open);
        assert_eq!(app.app_theme, AppTheme::Spicy);

        let loaded = AppConfig::load_from_path(&tmp_dir.join("data").join("config.toml"))
            .expect("saved u19 config");
        assert_eq!(loaded.general.app_theme, AppTheme::Spicy);
        assert!(!loaded.general.visualizer_enabled);

        crate::theme_glass::set_active_app_theme(AppTheme::AppleMusic);
        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn u20_home_default_avatar_opens_settings_account_and_tabs_switch_cleanly() {
        let _guard = crate::theme_glass::TEST_THEME_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let tmp_dir = PathBuf::from("target")
            .join("test-tmp")
            .join("ui-u20-home-settings");
        let _ = std::fs::remove_dir_all(&tmp_dir);
        let (mut app, _) = YouRustApp::new(UiInitConfig {
            app_config: AppConfig::default(),
            cache_dir: tmp_dir.join("cache"),
            data_dir: tmp_dir.join("data"),
            yt_dlp_path: None,
            autoplay_url: None,
            start_in_now_playing: false,
            demo_lyrics: false,
            system_integration: false,
            start_in_tray: false,
            start_in_mini: false,
            exit_after_secs: None,
        });

        assert_eq!(app.section, NavSection::ListenNow);
        assert_eq!(app.surface_style, SurfaceStyle::Glass);
        assert_eq!(app.app_theme, AppTheme::AppleMusic);
        assert_eq!(app.settings_tab, SettingsTab::Account);

        let _ = app.update(Message::ToggleNowPlaying);
        assert!(app.now_playing_open);

        let _ = app.update(Message::OpenSettingsTab(SettingsTab::Account));
        assert!(!app.now_playing_open);
        assert_eq!(app.section, NavSection::Settings);
        assert_eq!(app.settings_tab, SettingsTab::Account);

        let _ = app.update(Message::SelectSettingsTab(SettingsTab::Lyrics));
        assert_eq!(app.section, NavSection::Settings);
        assert_eq!(app.settings_tab, SettingsTab::Lyrics);

        let _ = app.update(Message::SelectHomeMood(None));
        assert_eq!(app.section, NavSection::ListenNow);
        assert_eq!(app.selected_home_mood, None);

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }
}
