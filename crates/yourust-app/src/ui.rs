//! Lightweight Apple Music-inspired desktop UI built with `iced` (`wgpu` + `tokio`).

use crate::config::{AppConfig, ThemeMode};
use iced::futures::SinkExt;
use iced::widget::{
    button, column, container, horizontal_rule, image, row, scrollable, slider, text, text_input,
    Space,
};
use iced::{Alignment, Background, Border, Color, Element, Length, Subscription, Task, Theme};
use log::{debug, warn};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread;
use yourust_platform::{
    format_netscape_cookie_file, parse_manual_cookies, SessionStatus, SessionStore, StorageBackend,
};
use yourust_player::{
    EndReason, PlaybackState, PlayerConfig, PlayerEvent, PlayerHandle, QueueItem,
};
use yourust_source::{
    select_thumbnail, MusicSource, SearchResults, TrackSummary, WinHttpTransport, YtmClient,
};

const MAX_SEARCH_THUMBNAILS: usize = 15;

/// Navigation items in the left sidebar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NavSection {
    ListenNow,
    Browse,
    #[default]
    Search,
    Library,
    Playlists,
}

impl NavSection {
    const ALL: [Self; 5] = [
        Self::ListenNow,
        Self::Browse,
        Self::Search,
        Self::Library,
        Self::Playlists,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::ListenNow => "Nghe ngay",
            Self::Browse => "Duyệt",
            Self::Search => "Tìm kiếm",
            Self::Library => "Thư viện",
            Self::Playlists => "Playlist",
        }
    }
}

/// Initialization parameters passed from CLI/startup into the GUI.
#[derive(Debug, Clone)]
pub struct UiInitConfig {
    pub app_config: AppConfig,
    pub cache_dir: PathBuf,
    pub data_dir: PathBuf,
    pub yt_dlp_path: Option<PathBuf>,
    pub autoplay_url: Option<String>,
}

/// UI and background messages processed by [`YouRustApp`].
#[derive(Debug, Clone)]
pub enum Message {
    SelectSection(NavSection),
    SearchInputChanged(String),
    SubmitSearch,
    SearchFinished(Result<SearchResults, String>),
    ThumbnailLoaded { url: String, bytes: Option<Vec<u8>> },
    PlayTrackAt(usize),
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
}

struct YouRustApp {
    section: NavSection,
    theme_mode: ThemeMode,
    search_query: String,
    searching: bool,
    search_results: Option<SearchResults>,
    status_message: Option<String>,
    source: Arc<YtmClient<WinHttpTransport>>,
    session_store: Arc<SessionStore>,
    auth_status: SessionStatus,
    auth_busy: bool,
    manual_cookie_open: bool,
    manual_cookie_input: String,
    thumbnails: HashMap<String, image::Handle>,
    loading_thumbs: HashSet<String>,
    player: Option<PlayerHandle>,
    event_rx: Arc<Mutex<Option<std::sync::mpsc::Receiver<PlayerEvent>>>>,
    playback_state: PlaybackState,
    current_title: String,
    current_artist: String,
    current_thumb_url: Option<String>,
    position_secs: f64,
    duration_secs: f64,
    seeking_pos: Option<f64>,
    volume: u8,
}

impl YouRustApp {
    fn new(init: UiInitConfig) -> (Self, Task<Message>) {
        let source = Arc::new(YtmClient::new(init.cache_dir));
        let session_store = Arc::new(SessionStore::new(init.data_dir));
        let auth_status = session_store.status();

        let player_cfg = PlayerConfig {
            initial_volume: init.app_config.playback.volume,
            yt_dlp_path: init.yt_dlp_path,
            js_runtime: init.app_config.playback.js_runtime.clone(),
            cookie_file: None,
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
            theme_mode: init.app_config.general.theme,
            search_query: String::new(),
            searching: false,
            search_results: None,
            status_message: init_status,
            source,
            session_store,
            auth_status,
            auth_busy: false,
            manual_cookie_open: false,
            manual_cookie_input: String::new(),
            thumbnails: HashMap::new(),
            loading_thumbs: HashSet::new(),
            player,
            event_rx: Arc::new(Mutex::new(rx)),
            playback_state: PlaybackState::Stopped,
            current_title: "Chưa phát bài nào".to_string(),
            current_artist: "YouRust".to_string(),
            current_thumb_url: None,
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
        Subscription::run_with_id(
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
        )
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::SelectSection(section) => {
                self.section = section;
                Task::none()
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
                self.searching = true;
                self.status_message = Some(format!("Đang tìm \"{query}\"..."));
                let source = Arc::clone(&self.source);
                Task::perform(
                    async move {
                        let res = tokio::task::spawn_blocking(move || source.search(&query)).await;
                        match res {
                            Ok(Ok(results)) => Ok(results),
                            Ok(Err(err)) => Err(err.to_string()),
                            Err(err) => Err(format!("tác vụ tìm kiếm bị gián đoạn: {err}")),
                        }
                    },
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
                        // Drop old result handles from RAM while keeping the current track's cover.
                        let keep_url = self.current_thumb_url.clone();
                        self.thumbnails
                            .retain(|k, _| keep_url.as_deref() == Some(k.as_str()));
                        self.loading_thumbs.clear();

                        let mut thumb_tasks = Vec::new();
                        for track in results.tracks.iter().take(MAX_SEARCH_THUMBNAILS) {
                            if let Some(thumb) = select_thumbnail(&track.thumbnails, 120) {
                                let url = thumb.url.clone();
                                if !self.thumbnails.contains_key(&url)
                                    && self.loading_thumbs.insert(url.clone())
                                {
                                    let source = Arc::clone(&self.source);
                                    let req_url = url.clone();
                                    thumb_tasks.push(Task::perform(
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
                        }

                        self.search_results = Some(results);
                        Task::batch(thumb_tasks)
                    }
                    Err(err) => {
                        self.status_message = Some(format!("Lỗi tìm kiếm: {err}"));
                        Task::none()
                    }
                }
            }
            Message::ThumbnailLoaded { url, bytes } => {
                self.loading_thumbs.remove(&url);
                if let Some(raw) = bytes {
                    self.thumbnails.insert(url, image::Handle::from_bytes(raw));
                }
                Task::none()
            }
            Message::PlayTrackAt(idx) => {
                let Some(ref results) = self.search_results else {
                    return Task::none();
                };
                if idx >= results.tracks.len() {
                    return Task::none();
                }

                let selected = &results.tracks[idx];
                self.current_title = selected.title.clone();
                self.current_artist = format_artists(selected);
                self.current_thumb_url =
                    select_thumbnail(&selected.thumbnails, 120).map(|t| t.url.clone());
                self.position_secs = 0.0;
                self.duration_secs = selected.duration_secs.map(f64::from).unwrap_or(0.0);
                self.seeking_pos = None;

                let queue_items: Vec<QueueItem> =
                    results.tracks.iter().map(track_to_queue_item).collect();
                if let Some(ref player) = self.player {
                    if let Err(err) = player.set_queue(queue_items, idx) {
                        self.status_message = Some(format!("Lỗi phát nhạc: {err}"));
                    }
                } else {
                    self.status_message = Some("Bộ phát nhạc chưa sẵn sàng.".to_string());
                }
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
            Message::PlayerEventReceived(ev) => {
                self.handle_player_event(ev);
                Task::none()
            }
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
                // Clear pasted secrets from UI memory immediately.
                self.manual_cookie_input.clear();
                match res {
                    Ok(backend) => {
                        self.manual_cookie_open = false;
                        self.auth_status = SessionStatus {
                            signed_in: true,
                            backend: Some(backend),
                        };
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
                        self.status_message =
                            Some("Đã đăng xuất và xóa sạch cookie khỏi máy.".to_string());
                    }
                    Err(err) => {
                        self.status_message = Some(format!("Lỗi khi đăng xuất: {err}"));
                    }
                }
                Task::none()
            }
        }
    }

    fn handle_player_event(&mut self, ev: PlayerEvent) {
        match ev {
            PlayerEvent::StateChanged(state) => {
                self.playback_state = state;
            }
            PlayerEvent::TrackStarted {
                item,
                duration_secs,
            } => {
                if let Some(title) = item.title {
                    self.current_title = title;
                }
                if let Some(dur) = duration_secs {
                    self.duration_secs = dur;
                }
                if let Some(ref id) = item.id {
                    if let Some(ref results) = self.search_results {
                        if let Some(found) = results.tracks.iter().find(|t| &t.id.0 == id) {
                            self.current_title = found.title.clone();
                            self.current_artist = format_artists(found);
                            self.current_thumb_url =
                                select_thumbnail(&found.thumbnails, 120).map(|t| t.url.clone());
                        }
                    }
                }
                self.position_secs = 0.0;
                self.seeking_pos = None;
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
            PlayerEvent::TrackEnded { reason, .. } => {
                debug!("track ended: {reason:?}");
                if reason == EndReason::Error {
                    self.status_message = Some("Không phát được bài hát hiện tại.".to_string());
                }
            }
            PlayerEvent::Error(msg) => {
                self.status_message = Some(format!("Lỗi phát: {msg}"));
            }
            PlayerEvent::QueueChanged { .. } => {}
        }
    }

    fn view(&self) -> Element<'_, Message> {
        let sidebar = self.view_sidebar();
        let main_pane = self.view_main_content();
        let top_area = row![sidebar, main_pane]
            .height(Length::Fill)
            .width(Length::Fill);

        let player_bar = self.view_player_bar();

        column![top_area, horizontal_rule(1), player_bar]
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    }

    fn view_sidebar(&self) -> Element<'_, Message> {
        let mut items = column![text("YouRust").size(22), Space::with_height(14),].spacing(6);

        for section in NavSection::ALL {
            let active = self.section == section;
            let btn = button(text(section.label()).size(15))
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
        let body: Element<'_, Message> = match self.section {
            NavSection::Search => self.view_search_page(),
            NavSection::ListenNow => self.view_placeholder(
                "Nghe ngay",
                "Trang chủ và đề xuất cá nhân sẽ được triển khai ở nhiệm vụ T6.",
            ),
            NavSection::Browse => self.view_placeholder(
                "Duyệt",
                "Khám phá bảng xếp hạng và thể loại sẽ được triển khai ở nhiệm vụ T6.",
            ),
            NavSection::Library => self.view_placeholder(
                "Thư viện",
                "Thư viện bài đã thích và lịch sử nghe (cần đăng nhập T5) sẽ triển khai ở T6.",
            ),
            NavSection::Playlists => self.view_placeholder(
                "Playlist",
                "Danh sách phát cá nhân (cần đăng nhập T5) sẽ triển khai ở T6.",
            ),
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

    fn view_placeholder<'a>(&self, title: &'a str, subtitle: &'a str) -> Element<'a, Message> {
        column![
            text(title).size(26),
            Space::with_height(10),
            text(subtitle).size(14),
        ]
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
            let mut list = column![].spacing(6);
            for (idx, track) in results.tracks.iter().enumerate() {
                let thumb_el = self.view_track_thumb(track, 48.0);
                let artist_line = format_artists(track);
                let dur_text = track
                    .duration_secs
                    .map(|s| format_mm_ss(f64::from(s)))
                    .unwrap_or_else(|| "--:--".to_string());

                let info_col = column![
                    text(track.title.as_str()).size(15),
                    text(artist_line).size(12),
                ]
                .spacing(3)
                .width(Length::Fill);

                let row_content = row![thumb_el, info_col, text(dur_text).size(13)]
                    .spacing(12)
                    .align_y(Alignment::Center);

                let item_btn = button(row_content)
                    .width(Length::Fill)
                    .padding([8, 12])
                    .style(track_row_style)
                    .on_press(Message::PlayTrackAt(idx));
                list = list.push(item_btn);
            }

            content = content.push(scrollable(list).width(Length::Fill).height(Length::Fill));
        } else {
            content = content.push(
                text("Nhập tên bài hát hoặc ca sĩ rồi nhấn Enter để tìm kiếm và bấm vào kết quả để phát.")
                    .size(14),
            );
        }

        content.into()
    }

    fn view_track_thumb(&self, track: &TrackSummary, size: f32) -> Element<'_, Message> {
        if let Some(t) = select_thumbnail(&track.thumbnails, 120) {
            if let Some(handle) = self.thumbnails.get(&t.url) {
                return image(handle.clone()).width(size).height(size).into();
            }
        }
        container(text("♪").size(16))
            .width(size)
            .height(size)
            .align_x(Alignment::Center)
            .align_y(Alignment::Center)
            .style(thumb_placeholder_style)
            .into()
    }

    fn view_player_bar(&self) -> Element<'_, Message> {
        let thumb_el: Element<'_, Message> = if let Some(ref url) = self.current_thumb_url {
            if let Some(handle) = self.thumbnails.get(url) {
                image(handle.clone()).width(52.0).height(52.0).into()
            } else {
                container(text("♪").size(18))
                    .width(52.0)
                    .height(52.0)
                    .align_x(Alignment::Center)
                    .align_y(Alignment::Center)
                    .style(thumb_placeholder_style)
                    .into()
            }
        } else {
            container(text("♪").size(18))
                .width(52.0)
                .height(52.0)
                .align_x(Alignment::Center)
                .align_y(Alignment::Center)
                .style(thumb_placeholder_style)
                .into()
        };

        let meta_col = column![
            text(self.current_title.as_str()).size(14),
            text(self.current_artist.as_str()).size(12),
        ]
        .spacing(2)
        .width(240);

        let left = row![thumb_el, meta_col]
            .spacing(12)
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
            text(format!("Âm lượng {}%", self.volume)).size(12),
            slider(0..=100, self.volume, Message::VolumeChanged).width(100),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        let bar = row![left, center, volume_row]
            .spacing(20)
            .align_y(Alignment::Center);

        container(bar)
            .width(Length::Fill)
            .height(84)
            .padding([10, 18])
            .style(player_bar_style)
            .into()
    }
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
}
