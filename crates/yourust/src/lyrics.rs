//! Time-synced lyrics from every source the Better Lyrics extension uses, parsed the way
//! its parsers (`@braccato/parsers`) parse them, so any of them can be shown and the
//! listener can switch between them.
//!
//! - The Better Lyrics API streams its providers as server-sent events: Better Lyrics
//!   (Apple-style TTML), BiniLyrics (TTML), LRCLib (LRC and plain), Legato (KuGou LRC) and
//!   Portato (QQ QRC). It dropped Musixmatch, as the extension did.
//! - Unison, the community lyrics service, answers a plain GET.
//! - YouTube Music's own Lyrics tab, plain text (see `ytm::lyrics`).
//! - LRCLib directly, by the song's bare title, when the stream brought nothing from it.
//! - The original's LRCLib lyrics, retimed for a speed edit with no synced lyrics.
//!
//! Better Lyrics is asked through the maintainer's caching proxy, which needs no token. Only
//! with `YTM_LYRICS_DIRECT=1` is the API itself the fallback: it needs a JWT, obtained by
//! exchanging a Cloudflare Turnstile token (see turnstile.rs). JWTs last 24 h and are cached
//! on disk.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};

use serde::{Deserialize, Serialize};
use serde_json::Value;

const API: &str = "https://lyrics.api.dacubeking.com/";
/// The maintainer's caching proxy in front of `API`, asked first for the Better Lyrics
/// stream. `YTM_LYRICS_SERVER` overrides it (e.g. `http://127.0.0.1:8787/` for `wrangler
/// dev`); empty or `off` skips it, so `API` is used only with `YTM_LYRICS_DIRECT`.
const LYRICS_PROXY: &str = "https://ytm-rs-lyrics.grapedjuice.workers.dev/";
const UNISON_API: &str = "https://unison.betterlyrics.org/lyrics";
const LRCLIB_SEARCH: &str = "https://lrclib.net/api/search";
const NETEASE: &str = "https://music.163.com";
static NETEASE_ENABLED: AtomicBool = AtomicBool::new(false);

pub fn set_netease_enabled(enabled: bool) {
    NETEASE_ENABLED.store(enabled, Ordering::Relaxed);
}

/// One source of lyrics, in the extension's default priority order (its
/// `PROVIDER_CONFIGS`, with YouTube Music's own plain lyrics last instead of its two
/// YouTube sources).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
pub enum Provider {
    BLyricsRich,
    UnisonRich,
    BinimumRich,
    UnisonWord,
    PortatoRich,
    NeteaseWord,
    BLyricsSynced,
    UnisonSynced,
    BinimumSynced,
    LrclibSynced,
    LegatoSynced,
    NeteaseSynced,
    Custom,
    OriginalRetimed,
    UnisonPlain,
    LrclibPlain,
    NeteasePlain,
    YoutubePlain,
    /// Musixmatch lyrics a downloaded song kept from when it was a source. Never asked
    /// for, and not in the listener's order: shown after every source that is.
    #[serde(alias = "MusixmatchRich", alias = "MusixmatchSynced")]
    MusixmatchSaved,
}

/// How finely a provider's lyrics are timed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SyncKind {
    Syllable,
    Word,
    Line,
    Unsynced,
}

impl Provider {
    pub const ALL: [Provider; 18] = [
        Provider::BLyricsRich,
        Provider::UnisonRich,
        Provider::BinimumRich,
        Provider::UnisonWord,
        Provider::PortatoRich,
        Provider::NeteaseWord,
        Provider::BLyricsSynced,
        Provider::UnisonSynced,
        Provider::BinimumSynced,
        Provider::LrclibSynced,
        Provider::LegatoSynced,
        Provider::NeteaseSynced,
        Provider::Custom,
        Provider::OriginalRetimed,
        Provider::UnisonPlain,
        Provider::LrclibPlain,
        Provider::NeteasePlain,
        Provider::YoutubePlain,
    ];

    /// The extension's key for it (also how the order is stored).
    pub fn key(self) -> &'static str {
        match self {
            Provider::BLyricsRich => "bLyrics-richsynced",
            Provider::UnisonRich => "unison-richsynced",
            Provider::BinimumRich => "binimum-richsynced",
            Provider::UnisonWord => "unison-wordsynced",
            Provider::PortatoRich => "portato-richsynced",
            Provider::NeteaseWord => "netease-wordsynced",
            Provider::BLyricsSynced => "bLyrics-synced",
            Provider::UnisonSynced => "unison-synced",
            Provider::BinimumSynced => "binimum-synced",
            Provider::LrclibSynced => "lrclib-synced",
            Provider::LegatoSynced => "legato-synced",
            Provider::NeteaseSynced => "netease-synced",
            Provider::Custom => "custom-lrc",
            Provider::OriginalRetimed => "original-retimed",
            Provider::UnisonPlain => "unison-plain",
            Provider::LrclibPlain => "lrclib-plain",
            Provider::NeteasePlain => "netease-plain",
            Provider::YoutubePlain => "yt-lyrics",
            Provider::MusixmatchSaved => "musixmatch-saved",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.key() == key)
    }

    /// [`Self::from_key`], also for the saved Musixmatch lyrics a song was pinned to or
    /// timed for, under its key now or either it had as a source.
    pub fn from_pin_key(key: &str) -> Option<Self> {
        Self::from_key(key).or_else(|| Self::saved_key(key).then_some(Provider::MusixmatchSaved))
    }

    /// Whether `key` is the saved Musixmatch lyrics', now or from when it was a source.
    pub fn saved_key(key: &str) -> bool {
        matches!(
            key,
            "musixmatch-saved" | "musixmatch-richsync" | "musixmatch-synced"
        )
    }

    pub fn name(self) -> &'static str {
        match self {
            Provider::BLyricsRich | Provider::BLyricsSynced => "Better Lyrics",
            Provider::UnisonRich
            | Provider::UnisonWord
            | Provider::UnisonSynced
            | Provider::UnisonPlain => "Unison",
            Provider::BinimumRich | Provider::BinimumSynced => "BiniLyrics",
            // Named by where they come from, as LRCLib through the same API is: Better
            // Lyrics' names for them don't say it (#507).
            Provider::PortatoRich => "QQ Music (Portato)",
            Provider::LrclibSynced | Provider::LrclibPlain => "LRCLib",
            Provider::LegatoSynced => "KuGou (Legato)",
            Provider::NeteaseWord | Provider::NeteaseSynced | Provider::NeteasePlain => {
                "NetEase Cloud Music"
            }
            Provider::Custom => "Custom",
            Provider::OriginalRetimed => crate::tr!("player-lyrics-original-retimed"),
            Provider::YoutubePlain => "YouTube Music",
            Provider::MusixmatchSaved => "Musixmatch",
        }
    }

    pub fn is_unison(self) -> bool {
        matches!(
            self,
            Provider::UnisonRich
                | Provider::UnisonWord
                | Provider::UnisonSynced
                | Provider::UnisonPlain
        )
    }

    /// NetEase is only asked while one of these is on; they start off.
    pub fn is_netease(self) -> bool {
        matches!(
            self,
            Provider::NeteaseWord | Provider::NeteaseSynced | Provider::NeteasePlain
        )
    }

    pub fn sync(self) -> SyncKind {
        match self {
            Provider::BLyricsRich | Provider::UnisonRich | Provider::BinimumRich => {
                SyncKind::Syllable
            }
            Provider::UnisonWord | Provider::PortatoRich | Provider::NeteaseWord => SyncKind::Word,
            Provider::BLyricsSynced
            | Provider::UnisonSynced
            | Provider::BinimumSynced
            | Provider::LrclibSynced
            | Provider::LegatoSynced
            | Provider::NeteaseSynced
            | Provider::Custom
            | Provider::OriginalRetimed
            | Provider::MusixmatchSaved => SyncKind::Line,
            Provider::UnisonPlain
            | Provider::LrclibPlain
            | Provider::NeteasePlain
            | Provider::YoutubePlain => SyncKind::Unsynced,
        }
    }
}

/// How a set of lines is timed, decided from the lines themselves (`deriveSyncType`).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Serialize, Deserialize)]
pub enum Sync {
    None,
    Line,
    Word,
}

/// A timed piece of a line: a syllable, a word or several words.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Part {
    pub start: i32,
    pub dur: i32,
    pub text: String,
    /// Background vocals, shown on their own row under the line.
    pub bg: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Line {
    pub start: i32,
    pub dur: i32,
    pub text: String,
    /// Empty for line-synced and plain lyrics.
    pub parts: Vec<Part>,
    /// Singer: `v1`, `v2`, â€¦ or `v1000` for everyone.
    pub agent: Option<String>,
    /// A gap of more than five seconds nobody sings over.
    pub instrumental: bool,
    /// Translations shipped with the lyrics, by language.
    pub translations: Vec<(String, String)>,
    /// Romanization shipped with the lyrics, and its timing when it has some.
    pub romanization: Option<String>,
    pub timed_roman: Vec<Part>,
}

impl Line {
    pub fn end(&self) -> i32 {
        self.start + self.dur
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Lyrics {
    pub lines: Vec<Line>,
    pub sync: Sync,
    pub provider: Provider,
    /// Language the source says the lyrics are in.
    pub language: Option<String>,
    pub songwriters: Vec<String>,
    /// Unison's credit: its song page and who submitted the lyrics.
    #[serde(default)]
    pub unison: Option<UnisonCredit>,
}

/// Unison asks every app to credit it and the lyrics' submitter, both linked.
#[derive(Clone, Debug, PartialEq, Hash, Serialize, Deserialize)]
pub struct UnisonCredit {
    pub video_id: String,
    /// `submitter.displayName` and `submitter.keyId`.
    pub submitter: Option<(String, String)>,
}

impl UnisonCredit {
    pub fn song_url(&self) -> String {
        format!("https://unison.betterlyrics.org/song/{}", self.video_id)
    }

    pub fn submitter_url(key_id: &str) -> String {
        format!("https://unison.betterlyrics.org/curator/{key_id}")
    }
}

impl Lyrics {
    fn new(
        provider: Provider,
        lines: Vec<Line>,
        language: Option<String>,
        songwriters: Vec<String>,
    ) -> Option<Self> {
        if lines.is_empty() {
            return None;
        }
        let sync = derive_sync(&lines);
        Some(Self {
            lines,
            sync,
            provider,
            language,
            songwriters,
            unison: None,
        })
    }
}

/// `deriveSyncType`: richsync if any sung line has a part with a duration.
fn derive_sync(lines: &[Line]) -> Sync {
    if lines
        .iter()
        .any(|l| !l.instrumental && l.parts.iter().any(|p| p.dur != 0))
    {
        Sync::Word
    } else if lines.iter().all(|l| l.start == 0) {
        Sync::None
    } else {
        Sync::Line
    }
}

/// Every source that had lyrics for a song, in default priority order.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct LyricsSet {
    #[serde(deserialize_with = "known_sources")]
    pub sources: Vec<Lyrics>,
}

/// A downloaded song's saved lyrics without any source the app can't read: the rest of
/// the song's lyrics still do.
fn known_sources<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<Lyrics>, D::Error> {
    let all = Vec::<Value>::deserialize(d)?;
    let mut sources: Vec<Lyrics> = all
        .into_iter()
        .filter_map(|l| serde_json::from_value(l).ok())
        .collect();
    // Musixmatch's word and line timed lyrics both read as the one saved source: the first
    // with words sung is kept.
    let saved = |l: &Lyrics| l.provider == Provider::MusixmatchSaved;
    if let Some(keep) = sources
        .iter()
        .position(|l| saved(l) && usable(l))
        .or_else(|| sources.iter().position(saved))
    {
        let mut i = 0;
        sources.retain(|l| {
            i += 1;
            !saved(l) || i - 1 == keep
        });
    }
    Ok(sources)
}

impl LyricsSet {
    pub fn get(&self, p: Provider) -> Option<&Lyrics> {
        self.sources.iter().find(|l| l.provider == p)
    }

    /// Unison lyrics saved before they carried its credit get one crediting Unison alone,
    /// linked to `video_id`'s page there: who submitted them comes with the next fresh look.
    pub fn credit_unison(&mut self, video_id: &str) {
        for l in self
            .sources
            .iter_mut()
            .filter(|l| l.provider.is_unison() && l.unison.is_none())
        {
            l.unison = Some(UnisonCredit {
                video_id: video_id.to_owned(),
                submitter: None,
            });
        }
    }
}

/// Lyrics worth showing: some line is sung (the extension's `hideInstrumentalOnly`).
pub fn usable(l: &Lyrics) -> bool {
    l.lines
        .iter()
        .any(|x| !x.instrumental && !x.text.trim().is_empty())
}

/// Sources that have lyrics for a song, in the listener's `order` (switched-off ones
/// left out), then Musixmatch lyrics a download kept.
pub fn available(order: &[(Provider, bool)], set: &LyricsSet) -> Vec<Provider> {
    let saved = Some(Provider::MusixmatchSaved).filter(|p| set.get(*p).is_some_and(usable));
    order
        .iter()
        .filter(|(p, on)| *on && set.get(*p).is_some_and(usable))
        .map(|(p, _)| *p)
        .chain(saved)
        .collect()
}

/// The source a song's lyrics come from: its pick when that has lyrics (even if globally
/// switched off for auto-fetching), else the first in the listener's order that does.
pub fn choose(
    order: &[(Provider, bool)],
    pins: &HashMap<String, Provider>,
    video_id: &str,
    set: &LyricsSet,
) -> Option<Provider> {
    if let Some(&pinned) = pins.get(video_id)
        && set.get(pinned).is_some_and(usable)
    {
        return Some(pinned);
    }
    available(order, set).into_iter().next()
}

/// Lyrics as LRC, a `[mm:ss.xx]` line each, for players that read timed lyrics from a
/// file's lyrics tag. A break nobody sings over is an empty timed line, so the last
/// line sung doesn't stay up through it. Lyrics without timing are just their words.
/// `shift_ms` is added to every stamp: the song's own timing, as set in the app.
pub fn to_lrc(l: &Lyrics, shift_ms: i32) -> String {
    if l.sync == Sync::None {
        return plain_words(l);
    }
    let stamp = |ms: i32| {
        let cs = (ms + shift_ms).max(0) / 10;
        format!("[{:02}:{:02}.{:02}]", cs / 6000, cs / 100 % 60, cs % 100)
    };
    let mut out = Vec::with_capacity(l.lines.len());
    for (i, line) in l.lines.iter().enumerate() {
        if line.instrumental {
            out.push(stamp(line.start));
            continue;
        }
        let text = line.text.trim();
        if text.is_empty() {
            out.push(stamp(line.start));
            continue;
        }
        out.push(format!("{}{text}", stamp(line.start)));
        // A long quiet after this line that the lyrics don't mark: clear it at its end.
        let next = l.lines.get(i + 1);
        let quiet = next.map_or(line.dur > 0, |n| {
            !n.instrumental && line.dur > 0 && n.start - line.end() > 5000
        });
        if quiet {
            out.push(stamp(line.end()));
        }
    }
    out.join("\n")
}

/// The words, a sung line each.
pub fn plain_words(l: &Lyrics) -> String {
    l.lines
        .iter()
        .filter(|l| !l.instrumental)
        .map(|l| l.text.trim())
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_owned()
}

/// A line's words as shown: its timed words joined, then the background vocals sung under
/// it. Lines without timed words are their text. Line breaks and indents between timed
/// words (formatted TTML) show as one space, and copy as one.
pub fn line_words(l: &Line) -> String {
    let joined = |bg: bool| {
        l.parts
            .iter()
            .filter(|p| p.bg == bg)
            .map(|p| p.text.as_str())
            .collect::<String>()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    };
    let main = joined(false);
    if main.is_empty() {
        return l.text.trim().to_owned();
    }
    let bg = joined(true);
    if bg.is_empty() {
        main
    } else {
        format!("{main} {bg}")
    }
}

/// The lyrics to copy: a line each as shown, without times or the breaks nobody sings over.
pub fn copy_text(l: &Lyrics) -> String {
    l.lines
        .iter()
        .filter(|l| !l.instrumental)
        .map(line_words)
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_owned()
}
