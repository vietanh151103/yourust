//! Discord Rich Presence UI configuration, card formatting, and Windows IPC worker.

use std::path::Path;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use yourust_platform::{DiscordActivity, DiscordRpcClient};

pub const APP_NAME: &str = "YouRust";
pub const ICON: &str = "";

const DISCORD_MIN_UPDATE_GAP: Duration = Duration::from_secs(4);
const DISCORD_RECONNECT_GAP: Duration = Duration::from_secs(15);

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
        let song_url = (!p.video_id.is_empty())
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
            match s {
                Show::Title => Some(Line {
                    text: p.title.clone(),
                    url: allow_link.then(|| song_url.clone()).flatten(),
                }),
                Show::Artist => Some(Line {
                    text: p.artist.clone(),
                    url: allow_link.then(|| artist_url.clone()).flatten(),
                }),
                Show::Album => p.album.clone().map(|a| Line {
                    text: a,
                    url: allow_link.then(|| album_url.clone()).flatten(),
                }),
                Show::Nothing => None,
            }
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
        let show_badge = prefs.badge == BadgeShows::Artist && art.is_some();
        let art_url = if art.is_some() && prefs.art_link {
            album_url.clone().or_else(|| song_url.clone())
        } else {
            None
        };

        Self {
            name,
            status: prefs.status,
            lines: [
                field(prefs.lines[0], prefs.links[0]),
                field(prefs.lines[1], prefs.links[1]),
                field(prefs.lines[2], false),
            ],
            art,
            art_url,
            badge: if show_badge {
                p.artist_pic.clone()
            } else {
                None
            },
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
        let line = |i: usize| self.lines[i].as_ref().map(|l| l.text.as_str());
        match self.status {
            Status::Name => None,
            Status::Line1 | Status::Both => line(0),
            Status::Line2 => line(1),
        }
        .unwrap_or(self.name())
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
    for var in ["YOURUST_DISCORD_CLIENT_ID", "YTM_DISCORD_CLIENT_ID"] {
        if let Ok(val) = std::env::var(var)
            && let Some(id) = digits_only(&val)
        {
            return Some(id);
        }
    }
    if let Ok(raw) = std::fs::read_to_string(data_dir.join("discord_client_id.txt"))
        && let Some(id) = digits_only(&raw)
    {
        return Some(id);
    }
    if let Ok(raw) = std::fs::read_to_string(data_dir.join("config.toml"))
        && let Some(id) = parse_client_id_from_toml(&raw)
    {
        return Some(id);
    }
    None
}

pub fn resolve_client_id() -> Option<String> {
    resolve_client_id_from_dir(&crate::data_dir())
}

/// Converts a UI preview [`Card`] into a `yourust-platform` Discord IPC payload.
pub fn card_to_activity(card: &Card) -> DiscordActivity {
    let line0 = card.lines[0].as_ref();
    let line1 = card.lines[1].as_ref();
    let line2 = card.lines[2].as_ref();

    let details = line0
        .map(|l| l.text.clone())
        .unwrap_or_else(|| card.name().to_owned());
    let state = if card.status == Status::Name && line0.is_none() && line1.is_none() {
        "Listening to music".to_owned()
    } else {
        line1
            .map(|l| l.text.clone())
            .or_else(|| line2.map(|l| l.text.clone()))
            .unwrap_or_else(|| card.name().to_owned())
    };
    let status_display_type = match card.status {
        Status::Name => Some(0),
        Status::Line1 | Status::Both => Some(2),
        Status::Line2 => Some(1),
    };

    DiscordActivity {
        details,
        state,
        start_unix: card.times.map(|(s, _)| s / 1000),
        end_unix: card.times.and_then(|(_, e)| e.map(|v| v / 1000)),
        activity_type: Some(2),
        name: card.name.clone(),
        status_display_type,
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
        let client_id = resolve_client_id()?;
        let (tx, rx) = mpsc::channel::<Msg>();
        let thread = thread::Builder::new()
            .name("yourust-discord".to_owned())
            .spawn(move || {
                let mut client: Option<DiscordRpcClient<std::fs::File>> = None;
                let mut pending: Option<Option<Card>> = None;
                let mut last_sent: Option<Instant> = None;
                let mut last_connect_fail: Option<Instant> = None;

                loop {
                    let wait = match (&pending, last_sent) {
                        (Some(_), Some(t)) => DISCORD_MIN_UPDATE_GAP.saturating_sub(t.elapsed()),
                        (Some(_), None) => Duration::ZERO,
                        (None, _) => Duration::from_secs(3600),
                    };
                    match rx.recv_timeout(wait) {
                        Ok(Msg::Set(card)) => {
                            pending = Some(card);
                            while let Ok(next) = rx.try_recv() {
                                match next {
                                    Msg::Set(c) => pending = Some(c),
                                    Msg::Stop => {
                                        if let Some(mut c) = client {
                                            let _ = c.set_activity(None);
                                        }
                                        return;
                                    }
                                }
                            }
                            continue;
                        }
                        Ok(Msg::Stop) | Err(RecvTimeoutError::Disconnected) => break,
                        Err(RecvTimeoutError::Timeout) => {}
                    }

                    let Some(next_card) = pending.take() else {
                        continue;
                    };
                    if next_card.is_none() && client.is_none() {
                        continue;
                    }
                    if client.is_none() {
                        if last_connect_fail
                            .is_some_and(|t| t.elapsed() < DISCORD_RECONNECT_GAP)
                        {
                            continue;
                        }
                        match DiscordRpcClient::connect(&client_id) {
                            Ok(c) => client = Some(c),
                            Err(err) => {
                                log::debug!("Discord IPC not running: {err}");
                                last_connect_fail = Some(Instant::now());
                                continue;
                            }
                        }
                    }

                    let activity = next_card.as_ref().map(card_to_activity);
                    if let Some(ref mut c) = client
                        && let Err(err) = c.set_activity(activity.as_ref())
                    {
                        log::debug!("Discord IPC set_activity failed: {err}");
                        client = None;
                    }
                    last_sent = Some(Instant::now());
                }

                if let Some(mut c) = client {
                    let _ = c.set_activity(None);
                }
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
