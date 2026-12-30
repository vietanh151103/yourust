//! Discord Rich Presence UI configuration, card formatting, and Windows IPC worker.

use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use yourust_platform::{DiscordActivity, DiscordRpcClient};

pub const APP_NAME: &str = "YouRust";

const DISCORD_MIN_UPDATE_GAP: Duration = Duration::from_secs(4);
const DISCORD_RECONNECT_GAP: Duration = Duration::from_secs(15);
const YOURUST_APPLICATION_ID: &str = "1584164035341848698";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Show {
    Title,
    Artist,
    Album,
    Nothing,
}

impl Show {
    pub const ALL: [Self; 4] = [Self::Title, Self::Artist, Self::Album, Self::Nothing];

    pub fn label(self) -> &'static str {
        match self {
            Self::Title => crate::tr!("discord-song-title"),
            Self::Artist => crate::tr!("ui-artist"),
            Self::Album => crate::tr!("ui-album"),
            Self::Nothing => crate::tr!("ui-none"),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Name,
    #[default]
    Line1,
    Line2,
    Both,
}

impl Status {
    pub const ALL: [Self; 4] = [Self::Name, Self::Line1, Self::Line2, Self::Both];
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BadgeShows {
    #[default]
    Nothing,
    Artist,
    AppIcon,
}

impl BadgeShows {
    pub const ALL: [Self; 3] = [Self::Nothing, Self::Artist, Self::AppIcon];

    pub fn label(self) -> &'static str {
        match self {
            Self::Nothing => crate::tr!("ui-none"),
            Self::Artist => crate::tr!("discord-artist-photo"),
            Self::AppIcon => crate::tr!("settings-app-icon"),
        }
    }
}

impl<'de> Deserialize<'de> for BadgeShows {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Saved {
            Switch(bool),
            Kind(String),
        }
        Ok(match Saved::deserialize(d)? {
            Saved::Switch(on) => {
                if on {
                    Self::AppIcon
                } else {
                    Self::Nothing
                }
            }
            Saved::Kind(k) => match k.as_str() {
                "artist" => Self::Artist,
                "app_icon" => Self::AppIcon,
                _ => Self::Nothing,
            },
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Page {
    None,
    Song,
    Artist,
    Album,
    Jam,
}

impl Page {
    pub const ALL: [Self; 5] = [Self::None, Self::Song, Self::Artist, Self::Album, Self::Jam];

    pub fn label(self) -> &'static str {
        match self {
            Self::None => crate::tr!("ui-none"),
            Self::Song => crate::tr!("ui-song"),
            Self::Artist => crate::tr!("ui-artist"),
            Self::Album => crate::tr!("ui-album"),
            Self::Jam => crate::tr!("nav-listen-together"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    pub when_paused: bool,
    pub hide_details: bool,
    pub app_name: String,
    pub status: Status,
    pub lines: [Show; 3],
    pub art: bool,
    pub badge: BadgeShows,
    pub progress: bool,
    pub links: [bool; 2],
    pub art_link: bool,
    pub show_buttons: bool,
    pub buttons: [Page; 2],
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            when_paused: false,
            hide_details: false,
            app_name: String::new(),
            status: Status::Line1,
            lines: [Show::Title, Show::Artist, Show::Album],
            art: true,
            badge: BadgeShows::Nothing,
            progress: true,
            links: [true, true],
            art_link: false,
            show_buttons: true,
            buttons: [Page::Song, Page::None],
        }
    }
}

impl Prefs {
    pub fn load(s: Option<&str>) -> Self {
        s.and_then(|j| serde_json::from_str(j).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Presence {
    pub video_id: String,
    pub title: String,
    pub artist: String,
    pub artist_id: Option<String>,
    pub album: Option<String>,
    pub album_id: Option<String>,
    pub art: Option<String>,
    pub artist_pic: Option<Badge>,
    pub app_icon: &'static str,
    pub start_ms: i64,
    pub end_ms: Option<i64>,
    pub paused: bool,
    pub jam: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Badge {
    pub name: String,
    pub url: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub text: String,
    pub url: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Card {
    pub name: Option<String>,
    pub status: Status,
    pub lines: [Option<Line>; 3],
    pub art: Option<String>,
    pub art_url: Option<String>,
    pub badge: Option<Badge>,
    pub times: Option<(i64, Option<i64>)>,
    pub buttons: Vec<(&'static str, String)>,
}

impl Card {
    pub fn new(p: &Presence, prefs: &Prefs) -> Self {
        let name = Some(prefs.app_name.trim())
            .filter(|n| !n.is_empty())
            .map(str::to_owned);
        if prefs.hide_details {
            return Self {
                name,
                status: Status::Name,
                ..Default::default()
            };
        }
        let song_url = crate::jam::is_video_id(&p.video_id)
            .then(|| format!("https://music.youtube.com/watch?v={}", p.video_id));
        let artist_url = p
            .artist_id
            .as_ref()
            .map(|id| format!("https://music.youtube.com/channel/{id}"));
        let album_url = p
            .album_id
            .as_ref()
            .map(|id| format!("https://music.youtube.com/browse/{id}"));

        let field = |s: Show, allow_link: bool| -> Option<Line> {
            let (text, url) = match s {
                Show::Title => (p.title.as_str(), &song_url),
                Show::Artist => (p.artist.as_str(), &artist_url),
                Show::Album => (p.album.as_deref()?, &album_url),
                Show::Nothing => return None,
            };
            let text = text.trim();
            (!text.is_empty()).then(|| Line {
                text: text.to_owned(),
                url: allow_link.then(|| url.clone()).flatten(),
            })
        };

        let mut buttons: Vec<(&'static str, String)> = Vec::new();
        if prefs.show_buttons {
            for target in prefs.buttons {
                let entry = match target {
                    Page::None => None,
                    Page::Song => song_url
                        .clone()
                        .map(|u| (crate::tr!("discord-listen-on-youtube"), u)),
                    Page::Artist => artist_url
                        .clone()
                        .map(|u| (crate::tr!("discord-view-artist"), u)),
                    Page::Album => album_url
                        .clone()
                        .map(|u| (crate::tr!("discord-view-album"), u)),
                    Page::Jam => p
                        .jam
                        .clone()
                        .map(|u| (crate::tr!("nav-listen-together"), u)),
                };
                if let Some((label, url)) = entry
                    && !buttons.iter().any(|(_, u)| u == &url)
                {
                    buttons.push((label, url));
                }
                if buttons.len() >= 2 {
                    break;
                }
            }
        }

        let art = prefs.art.then(|| p.art.clone()).flatten();
        let badge = art.as_ref().and_then(|_| match prefs.badge {
            BadgeShows::Nothing => None,
            BadgeShows::Artist => p.artist_pic.clone(),
            BadgeShows::AppIcon => Some(Badge {
                name: APP_NAME.to_owned(),
                url: crate::appicon::get(p.app_icon).badge_url(),
            }),
        });
        let art_url = if art.is_some() && prefs.art_link {
            album_url.clone().or_else(|| song_url.clone())
        } else {
            None
        };
        let mut line1 = field(prefs.lines[0], prefs.links[0]);
        let line2 = field(prefs.lines[1], prefs.links[1]);
        // Discord's member list can use only one activity field for the status text.
        if prefs.status == Status::Both
            && let (Some(first), Some(second)) = (&mut line1, &line2)
        {
            first.text = format!("{} - {}", first.text, second.text);
        }
        let line3 = art.as_ref().and_then(|_| field(prefs.lines[2], false));

        Self {
            name,
            status: prefs.status,
            lines: [line1, line2, line3],
            art,
            art_url,
            badge,
            times: if prefs.progress && !p.paused {
                Some((p.start_ms, p.end_ms))
            } else {
                None
            },
            buttons,
        }
    }

    pub fn name(&self) -> &str {
        self.name.as_deref().unwrap_or(APP_NAME)
    }

    pub fn same(&self, other: &Self) -> bool {
        let Self {
            name,
            status,
            lines,
            art,
            art_url,
            badge,
            times,
            buttons,
        } = self;
        let near = |a: i64, b: i64| (a - b).abs() < 2000;
        let near_end = |a: Option<i64>, b: Option<i64>| match (a, b) {
            (Some(a), Some(b)) => near(a, b),
            (a, b) => a.is_none() && b.is_none(),
        };
        let times = match (*times, other.times) {
            (Some((a, x)), Some((b, y))) => near(a, b) && near_end(x, y),
            (a, b) => a.is_none() && b.is_none(),
        };
        times
            && *name == other.name
            && *status == other.status
            && *lines == other.lines
            && *art == other.art
            && *art_url == other.art_url
            && *badge == other.badge
            && *buttons == other.buttons
    }

    pub fn status_text(&self) -> &str {
        self.status_line()
            .and_then(|i| self.lines[i].as_ref())
            .map_or_else(|| self.name(), |line| line.text.as_str())
    }

    fn status_line(&self) -> Option<usize> {
        match self.status {
            Status::Name => None,
            Status::Line1 => self.lines[0].as_ref().map(|_| 0),
            Status::Line2 => self.lines[1].as_ref().map(|_| 1),
            Status::Both => self.lines[..2].iter().position(Option::is_some),
        }
    }
}

fn digits_only(raw: &str) -> Option<String> {
    let digits: String = raw.trim().chars().filter(char::is_ascii_digit).collect();
    (!digits.is_empty()).then_some(digits)
}

fn parse_client_id_from_toml(text: &str) -> Option<String> {
    for line in text.lines() {
        let trimmed = line.split('#').next().unwrap_or("").trim();
        let Some((k, v)) = trimmed.split_once('=') else {
            continue;
        };
        if k.trim() == "discord_client_id" {
            let unquoted = v.trim().trim_matches('"').trim_matches('\'');
            return digits_only(unquoted);
        }
    }
    None
}

fn resolve_client_id_from_dir(data_dir: &Path) -> Option<String> {
    if let Ok(raw) = std::fs::read_to_string(data_dir.join("discord_client_id.txt"))
        && let Some(id) = digits_only(&raw)
    {
        return Some(id);
    }
    let config = std::fs::read_to_string(data_dir.join("config.toml")).ok()?;
    parse_client_id_from_toml(&config)
}

fn resolve_client_id() -> String {
    for var in ["YOURUST_DISCORD_CLIENT_ID", "YTM_DISCORD_CLIENT_ID"] {
        if let Ok(val) = std::env::var(var)
            && let Some(id) = digits_only(&val)
        {
            return id;
        }
    }
    resolve_client_id_from_dir(&crate::data_dir())
        .unwrap_or_else(|| YOURUST_APPLICATION_ID.to_owned())
}

/// Converts a UI preview [`Card`] into a `yourust-platform` Discord IPC payload.
pub fn card_to_activity(card: &Card) -> DiscordActivity {
    let line0 = card.lines[0].as_ref();
    let line1 = card.lines[1].as_ref();
    let line2 = card.lines[2].as_ref();

    let status_display_type = card
        .status_line()
        .map_or(0, |line| if line == 0 { 2 } else { 1 });

    DiscordActivity {
        details: line0.map_or_else(String::new, |l| l.text.clone()),
        state: line1.map_or_else(String::new, |l| l.text.clone()),
        start_unix: card.times.map(|(s, _)| s / 1000),
        end_unix: card.times.and_then(|(_, e)| e.map(|v| v / 1000)),
        activity_type: Some(2),
        name: card.name.clone(),
        status_display_type: Some(status_display_type),
        details_url: line0.and_then(|l| l.url.clone()),
        state_url: line1.and_then(|l| l.url.clone()),
        large_image: card.art.clone(),
        large_text: line2.map(|l| l.text.clone()),
        large_url: card.art_url.clone(),
        small_image: card.badge.as_ref().map(|b| b.url.clone()),
        small_text: card.badge.as_ref().map(|b| b.name.clone()),
        buttons: card
            .buttons
            .iter()
            .map(|(lbl, url)| ((*lbl).to_owned(), url.clone()))
            .collect(),
    }
}

enum Msg {
    Set(Option<Card>),
    Stop,
}

pub struct Discord {
    tx: Sender<Msg>,
    thread: Option<JoinHandle<()>>,
}

impl Discord {
    pub fn spawn() -> Option<Self> {
        let client_id = resolve_client_id();
        let (tx, rx) = mpsc::channel::<Msg>();
        let thread = thread::Builder::new()
            .name("yourust-discord".to_owned())
            .spawn(move || {
                let source = if client_id == YOURUST_APPLICATION_ID {
                    "YouRust application ID"
                } else {
                    "custom application ID"
                };
                log::info!("Discord Rich Presence enabled ({source})");
                run_worker(rx, DISCORD_RECONNECT_GAP, || {
                    DiscordRpcClient::connect(&client_id)
                });
            })
            .ok()?;

        Some(Self {
            tx,
            thread: Some(thread),
        })
    }

    pub fn set(&self, card: Option<Card>) {
        let _ = self.tx.send(Msg::Set(card));
    }
}

fn run_worker<S: Read + Write>(
    rx: Receiver<Msg>,
    reconnect_gap: Duration,
    mut connect: impl FnMut() -> io::Result<DiscordRpcClient<S>>,
) {
    let mut client = None;
    let mut pending = None;
    let mut next_attempt = Instant::now();
    let mut last_error = None;

    'worker: loop {
        let message = if pending.is_some() {
            rx.recv_timeout(next_attempt.saturating_duration_since(Instant::now()))
        } else {
            rx.recv().map_err(|_| RecvTimeoutError::Disconnected)
        };
        match message {
            Ok(Msg::Set(card)) => {
                pending = Some(card);
                while let Ok(next) = rx.try_recv() {
                    match next {
                        Msg::Set(card) => pending = Some(card),
                        Msg::Stop => break 'worker,
                    }
                }
                continue;
            }
            Ok(Msg::Stop) | Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {}
        }

        let Some(card) = pending.take() else { continue };
        let connecting = client.is_none();
        if connecting && card.is_some() {
            match connect() {
                Ok(connection) => client = Some(connection),
                Err(err) => {
                    report_rpc_error(&mut last_error, &err);
                    pending = Some(card);
                    next_attempt = Instant::now() + reconnect_gap;
                    continue;
                }
            }
        }

        let Some(connection) = client.as_mut() else {
            continue;
        };
        let activity = card.as_ref().map(card_to_activity);
        match connection.set_activity(activity.as_ref()) {
            Ok(()) => {
                if connecting {
                    log::info!("Discord accepted the Rich Presence activity");
                }
                last_error = None;
                next_attempt = Instant::now() + DISCORD_MIN_UPDATE_GAP;
            }
            Err(err) => {
                report_rpc_error(&mut last_error, &err);
                client = None;
                pending = card.map(Some);
                next_attempt = Instant::now() + reconnect_gap;
            }
        }
    }

    if let Some(mut connection) = client {
        let _ = connection.set_activity(None);
    }
}

fn report_rpc_error(last_error: &mut Option<String>, error: &io::Error) {
    let message = error.to_string();
    if last_error.as_ref() != Some(&message) {
        log::warn!("Discord Rich Presence update failed: {message}");
        *last_error = Some(message);
    }
}

impl Drop for Discord {
    fn drop(&mut self) {
        let _ = self.tx.send(Msg::Stop);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct MockPipe {
        replies: io::Cursor<Vec<u8>>,
        frames: Sender<serde_json::Value>,
    }

    impl Read for MockPipe {
        fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
            self.replies.read(bytes)
        }
    }

    impl Write for MockPipe {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            let payload = serde_json::from_slice(&bytes[8..]).unwrap();
            self.frames.send(payload).unwrap();
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    fn sample_presence() -> Presence {
        Presence {
            video_id: "w4nihuYVTW0".to_owned(),
            title: "What is Love?".to_owned(),
            artist: "TWICE".to_owned(),
            artist_id: Some("UCzgxx_DM2Dcb9Y1spb9mUJA".to_owned()),
            album: Some("What is Love?".to_owned()),
            album_id: Some("MPREb_album123".to_owned()),
            art: Some("https://lh3.googleusercontent.com/cover".to_owned()),
            artist_pic: Some(Badge {
                name: "TWICE".to_owned(),
                url: "https://lh3.googleusercontent.com/artist".to_owned(),
            }),
            app_icon: "classic",
            start_ms: 1_700_000_000_000,
            end_ms: Some(1_700_000_208_000),
            paused: false,
            jam: None,
        }
    }

    #[test]
    fn sends_current_song_when_discord_opens_after_playback_starts() {
        use yourust_platform::discord::encode_frame;

        let (messages, rx) = mpsc::channel();
        let (frames, received) = mpsc::channel();
        let worker = thread::spawn(move || {
            let mut attempts = 0;
            run_worker(rx, Duration::from_millis(10), || {
                attempts += 1;
                if attempts == 1 {
                    return Err(io::ErrorKind::NotFound.into());
                }
                let mut replies = encode_frame(1, r#"{"cmd":"DISPATCH","evt":"READY"}"#);
                replies.extend(encode_frame(1, r#"{"cmd":"SET_ACTIVITY","nonce":"1"}"#));
                replies.extend(encode_frame(1, r#"{"cmd":"SET_ACTIVITY","nonce":"2"}"#));
                let pipe = MockPipe {
                    replies: io::Cursor::new(replies),
                    frames: frames.clone(),
                };
                DiscordRpcClient::with_stream(pipe, YOURUST_APPLICATION_ID)
            });
        });

        let card = Card::new(&sample_presence(), &Prefs::default());
        messages.send(Msg::Set(Some(card))).unwrap();
        let receive = || received.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(receive()["client_id"], YOURUST_APPLICATION_ID);
        assert_eq!(receive()["args"]["activity"]["details"], "What is Love?");
        messages.send(Msg::Stop).unwrap();
        assert!(receive()["args"]["activity"].is_null());
        worker.join().unwrap();
    }

    #[test]
    fn card_respects_links_buttons_badge_and_hide_details() {
        let p = sample_presence();
        let prefs = Prefs {
            badge: BadgeShows::Artist,
            art_link: true,
            buttons: [Page::Song, Page::Artist],
            ..Prefs::default()
        };
        let card = Card::new(&p, &prefs);
        assert_eq!(
            card.lines[0].as_ref().and_then(|l| l.url.as_deref()),
            Some("https://music.youtube.com/watch?v=w4nihuYVTW0")
        );
        assert_eq!(
            card.lines[1].as_ref().and_then(|l| l.url.as_deref()),
            Some("https://music.youtube.com/channel/UCzgxx_DM2Dcb9Y1spb9mUJA")
        );
        assert_eq!(
            card.art_url.as_deref(),
            Some("https://music.youtube.com/browse/MPREb_album123")
        );
        assert_eq!(card.buttons.len(), 2);

        let hidden = Card::new(
            &p,
            &Prefs {
                hide_details: true,
                ..prefs
            },
        );
        assert!(hidden.art.is_none() && hidden.buttons.is_empty());
        assert_eq!(hidden.status, Status::Name);
        let activity = activity_json(&hidden);
        for key in ["details", "state", "assets", "timestamps", "buttons"] {
            assert!(activity.get(key).is_none(), "unexpected field {key}");
        }
    }

    fn activity_json(card: &Card) -> serde_json::Value {
        let payload =
            yourust_platform::discord::activity_payload(1, 1, Some(&card_to_activity(card)));
        let json: serde_json::Value = serde_json::from_str(&payload).unwrap();
        json["args"]["activity"].clone()
    }

    #[test]
    fn publishes_combined_status_and_falls_back_to_the_available_line() {
        let presence = sample_presence();
        let mut prefs = Prefs {
            status: Status::Both,
            app_name: "My Music".into(),
            ..Prefs::default()
        };
        let card = Card::new(&presence, &prefs);
        let activity = activity_json(&card);
        assert_eq!(card.status_text(), "What is Love? - TWICE");
        assert_eq!(activity["details"], card.status_text());
        assert_eq!(activity["status_display_type"], 2);
        assert_eq!(activity["name"], "My Music");
        assert!(activity["details_url"].is_string() && activity["state_url"].is_string());

        prefs.lines[0] = Show::Nothing;
        let card = Card::new(&presence, &prefs);
        let activity = activity_json(&card);
        assert_eq!(card.status_text(), "TWICE");
        assert_eq!(activity["status_display_type"], 1);
        assert!(activity.get("details").is_none());

        prefs.lines[1] = Show::Nothing;
        let card = Card::new(&presence, &prefs);
        let activity = activity_json(&card);
        assert_eq!(card.status_text(), "My Music");
        assert_eq!(activity["status_display_type"], 0);
        assert!(activity.get("state").is_none());
        assert_eq!(activity["assets"]["large_text"], "What is Love?");
    }

    #[test]
    fn sends_selected_app_icon_as_a_badge_only_with_artwork() {
        let mut presence = sample_presence();
        let mut prefs = Prefs {
            badge: BadgeShows::AppIcon,
            ..Prefs::default()
        };
        for id in [crate::appicon::DEFAULT_ICON, "wave"] {
            presence.app_icon = id;
            let card = Card::new(&presence, &prefs);
            let activity = activity_json(&card);
            let url = activity["assets"]["small_image"].as_str().unwrap();
            let icon = crate::appicon::Variant::by_badge_url(url).unwrap();
            assert_eq!(icon.id, id);
            assert_eq!(activity["assets"]["small_text"], APP_NAME);
        }

        prefs.art = false;
        let card = Card::new(&presence, &prefs);
        assert!(activity_json(&card).get("assets").is_none());
        assert!(card.lines[2].is_none());
    }

    #[test]
    fn sends_a_room_invite_and_keeps_song_and_album_buttons_conditional() {
        let mut presence = sample_presence();
        let mut prefs = Prefs {
            buttons: [Page::Jam, Page::Album],
            ..Prefs::default()
        };
        assert_eq!(Card::new(&presence, &prefs).buttons.len(), 1);

        presence.jam = crate::jam::discord_invite_link("ABC234", Some("192.168.1.25:39472"));
        let activity = activity_json(&Card::new(&presence, &prefs));
        let jam_url = activity["buttons"][0]["url"].as_str().unwrap();
        assert!(jam_url.starts_with("https://"));
        assert_eq!(
            crate::jam::parse_join_input(jam_url),
            Some(("ABC234".into(), Some("192.168.1.25:39472".into())))
        );
        assert_eq!(
            activity["buttons"][1]["url"],
            "https://music.youtube.com/browse/MPREb_album123"
        );

        prefs.buttons = [Page::Song, Page::None];
        presence.video_id = "local:example.m4a".into();
        let activity = activity_json(&Card::new(&presence, &prefs));
        assert!(activity.get("buttons").is_none());
        assert!(activity.get("details_url").is_none());
    }

    #[test]
    fn maps_card_to_listening_discord_activity_and_parses_config_id() {
        let card = Card::new(&sample_presence(), &Prefs::default());
        let act = card_to_activity(&card);
        assert_eq!(act.activity_type, Some(2));
        assert_eq!(act.details, "What is Love?");
        assert_eq!(act.state, "TWICE");
        assert_eq!(act.status_display_type, Some(2));
        assert_eq!(act.start_unix, Some(1_700_000_000));
        assert_eq!(act.end_unix, Some(1_700_000_208));
        assert_eq!(
            act.large_image.as_deref(),
            Some("https://lh3.googleusercontent.com/cover")
        );
        assert_eq!(act.buttons.len(), 1);

        let parsed = parse_client_id_from_toml(
            "[platform]\ndiscord_rpc = true\ndiscord_client_id = \"123456789012345678\"\n",
        );
        assert_eq!(parsed.as_deref(), Some("123456789012345678"));
    }
}
