//! Discord Rich Presence UI types & no-op sender stub (keeps Discord settings/preview functional).

use serde::{Deserialize, Serialize};

pub const APP_NAME: &str = "YouRust";
pub const ICON: &str = "";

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
        s.and_then(|j| serde_json::from_str(j).ok()).unwrap_or_default()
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
        let field = |s: Show| -> Option<Line> {
            match s {
                Show::Title => Some(Line {
                    text: p.title.clone(),
                    url: Some(format!("https://music.youtube.com/watch?v={}", p.video_id)),
                }),
                Show::Artist => Some(Line {
                    text: p.artist.clone(),
                    url: p
                        .artist_id
                        .as_ref()
                        .map(|id| format!("https://music.youtube.com/channel/{id}")),
                }),
                Show::Album => p.album.clone().map(|a| Line {
                    text: a,
                    url: p
                        .album_id
                        .as_ref()
                        .map(|id| format!("https://music.youtube.com/browse/{id}")),
                }),
                Show::Nothing => None,
            }
        };
        Self {
            name,
            status: prefs.status,
            lines: [
                field(prefs.lines[0]),
                field(prefs.lines[1]),
                field(prefs.lines[2]),
            ],
            art: prefs.art.then(|| p.art.clone()).flatten(),
            art_url: None,
            badge: if prefs.badge == BadgeShows::Artist {
                p.artist_pic.clone()
            } else {
                None
            },
            times: if prefs.progress && !p.paused {
                Some((p.start_ms, p.end_ms))
            } else {
                None
            },
            buttons: Vec::new(),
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

pub struct Discord;

impl Discord {
    pub fn spawn() -> Option<Self> {
        None
    }

    pub fn set(&self, _card: Option<Card>) {}
}
