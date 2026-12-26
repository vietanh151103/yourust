//! The listener's lyrics settings, the same ones the better-lyrics extension keeps:
//! source order (some switched off) with a per-song pick, translation language, and
//! timing offsets. Also the smoothed clock the lyrics follow.

use std::collections::HashMap;

use yourust_lyrics::{CustomLrcConfig, LyricFormat};

use crate::lyrics::{Line, LyricsSet, Provider, SyncKind};
use crate::preset::{LyricStyle, Preset, Weight};

/// Offsets are seconds taken off the lyrics clock: positive shows lyrics later.
pub struct Prefs {
    pub order: Vec<(Provider, bool)>,
    /// User-configured custom HTTP `.lrc` / JSON lyrics provider.
    pub custom: CustomLrcConfig,
    /// Editable multi-line `Header: Value` buffer backing `custom.headers`.
    pub custom_headers_text: String,
    pub target: String,
    pub global_offset: f32,
    pub word_trim: f32,
    pub line_trim: f32,
    /// "videoId|source" → offset.
    pub song_offsets: HashMap<String, f32>,
    /// videoId → source picked for that song.
    pub pins: HashMap<String, Provider>,
    /// Lyrics text size, as a multiple of the theme's own size.
    pub text_scale: f32,
    /// The lines' weight in place of the theme's. `None`: the theme's own.
    pub weight: Option<Weight>,
    /// Translations' and romanizations' size, as a multiple of their own against the line.
    pub deco_scale: f32,
    /// The theme whose lyrics look the lyrics take (its fonts, sweep, glow, blur and
    /// breaks), the rest of the app keeping its own. `None`: the theme in use.
    pub look: Option<String>,
}

/// The range and step of the lyrics text size setting.
pub const TEXT_SCALE: (f32, f32, f32) = (0.6, 1.8, 0.1);
/// … and of the translation size setting.
pub const DECO_SCALE: (f32, f32, f32) = (0.6, 2.0, 0.1);

/// One selectable lyrics backend exposed in Now Playing's source switcher.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SourceChoice<'a> {
    pub backend: &'static str,
    pub label: &'a str,
    pub default_sync: SyncKind,
    pub enabled: bool,
}

impl Prefs {
    pub fn load(get: &dyn Fn(&str) -> Option<String>) -> Self {
        // Stored like the extension's `preferredProviderList`: keys in order, "d_" = off;
        // sources it doesn't list are merged in next to their default neighbours.
        let mut order: Vec<(Provider, bool)> = get("lyric_providers")
            .unwrap_or_default()
            .split(',')
            .filter_map(|k| {
                let (k, on) = match k.strip_prefix("d_") {
                    Some(k) => (k, false),
                    None => (k, true),
                };
                Provider::from_key(k).map(|p| (p, on))
            })
            .collect();
        for (di, p) in Provider::ALL.iter().enumerate() {
            if order.iter().any(|(q, _)| q == p) {
                continue;
            }
            let at = if *p == Provider::OriginalRetimed {
                order
                    .iter()
                    .position(|(q, _)| q.sync() == SyncKind::Unsynced)
                    .unwrap_or(order.len())
            } else {
                Provider::ALL[..di]
                    .iter()
                    .rev()
                    .find_map(|prev| order.iter().position(|(q, _)| q == prev).map(|i| i + 1))
                    .or_else(|| {
                        Provider::ALL[di + 1..]
                            .iter()
                            .find_map(|next| order.iter().position(|(q, _)| q == next))
                    })
                    .unwrap_or(order.len())
            };
            order.insert(at, (*p, !p.is_netease()));
        }
        let num = |k: &str| get(k).and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.0);
        let custom = get("lyric_custom_provider")
            .and_then(|s| serde_json::from_str::<CustomLrcConfig>(&s).ok())
            .or_else(|| {
                #[cfg(not(test))]
                {
                    load_custom_from_config_toml()
                }
                #[cfg(test)]
                {
                    None
                }
            })
            .unwrap_or_default();
        let custom_headers_text = CustomLrcConfig::format_headers_input(&custom.headers);
        Self {
            order,
            custom,
            custom_headers_text,
            target: get("lyric_lang")
                .filter(|l| !l.is_empty())
                .unwrap_or_else(|| "en".into()),
            global_offset: num("lyric_offset"),
            word_trim: num("lyric_trim_word"),
            line_trim: num("lyric_trim_line"),
            text_scale: get("lyric_scale")
                .and_then(|v| v.parse::<f32>().ok())
                .unwrap_or(1.0)
                .clamp(TEXT_SCALE.0, TEXT_SCALE.1),
            weight: get("lyric_weight").and_then(|v| Weight::from_key(&v)),
            deco_scale: super::shell::load_factor(get("lyric_deco_scale"), DECO_SCALE),
            // A theme since removed: the one in use.
            look: get("lyric_look").filter(|id| crate::preset::all().iter().any(|p| p.id == *id)),
            song_offsets: get("lyric_song_offsets")
                .and_then(|s| serde_json::from_str::<HashMap<String, f32>>(&s).ok())
                .map(|m| {
                    m.into_iter()
                        .map(|(k, v)| (saved_offset_key(k), v))
                        .collect()
                })
                .unwrap_or_default(),
            pins: get("lyric_pins")
                .and_then(|s| serde_json::from_str::<HashMap<String, String>>(&s).ok())
                .map(|m| {
                    m.into_iter()
                        .filter_map(|(k, v)| Provider::from_pin_key(&v).map(|p| (k, p)))
                        .collect()
                })
                .unwrap_or_default(),
        }
    }

    pub fn save(&self, storage: &mut dyn eframe::Storage) {
        let order: Vec<String> = self
            .order
            .iter()
            .map(|(p, on)| {
                if *on {
                    p.key().to_owned()
                } else {
                    format!("d_{}", p.key())
                }
            })
            .collect();
        storage.set_string("lyric_providers", order.join(","));
        storage.set_string(
            "lyric_custom_provider",
            serde_json::to_string(&self.custom).unwrap_or_default(),
        );
        storage.set_string("lyric_lang", self.target.clone());
        storage.set_string("lyric_offset", format!("{:.1}", self.global_offset));
        storage.set_string("lyric_trim_word", format!("{:.1}", self.word_trim));
        storage.set_string("lyric_trim_line", format!("{:.1}", self.line_trim));
        storage.set_string("lyric_scale", format!("{:.2}", self.text_scale));
        storage.set_string(
            "lyric_weight",
            self.weight.map_or("", Weight::key).to_owned(),
        );
        storage.set_string("lyric_deco_scale", format!("{:.2}", self.deco_scale));
        storage.set_string("lyric_look", self.look.clone().unwrap_or_default());
        storage.set_string(
            "lyric_song_offsets",
            serde_json::to_string(&self.song_offsets).unwrap_or_default(),
        );
        let pins: HashMap<&String, &str> = self.pins.iter().map(|(k, p)| (k, p.key())).collect();
        storage.set_string(
            "lyric_pins",
            serde_json::to_string(&pins).unwrap_or_default(),
        );
    }

    /// The lyrics look: the picked theme's, else `theme`'s own.
    pub fn style(&self, theme: &'static Preset) -> &'static LyricStyle {
        self.look
            .as_deref()
            .map_or(&theme.lyrics, |id| &crate::preset::get(id).lyrics)
    }

    /// Sources that have lyrics for this song, in the listener's order (switched-off ones
    /// left out). This is what the source counter counts through.
    pub fn available(&self, set: &LyricsSet) -> Vec<Provider> {
        crate::lyrics::available(&self.order, set)
    }

    /// The source to show: the song's pick when it has lyrics, else the first in the
    /// listener's order that does (`orderByPin`, then fall through on failure).
    pub fn choose(&self, video_id: &str, set: &LyricsSet) -> Option<Provider> {
        crate::lyrics::choose(&self.order, &self.pins, video_id, set)
    }

    /// Pick a source for one song (`pinForPick`: the listener's own first choice needs no pin).
    pub fn pick(&mut self, video_id: &str, set: &LyricsSet, p: Provider) {
        if self.available(set).first() == Some(&p) {
            self.pins.remove(video_id);
        } else {
            self.pins.insert(video_id.to_owned(), p);
        }
        self.share();
    }

    /// Hand the source order, picks and per-song timing to the downloads, whose files'
    /// lyrics follow them. Only the song's own timing: the global offset and trims suit
    /// this setup's playback (Bluetooth delay and the like), not the lyrics themselves.
    pub fn share(&self) {
        crate::lyrics::set_netease_enabled(self.order.iter().any(|(p, on)| p.is_netease() && *on));
        crate::downloads::set_lyric_choice(
            self.order.clone(),
            self.pins.clone(),
            self.song_offsets.clone(),
        );
    }

    /// Display label for `p`, substituting the configured custom source name when present.
    pub fn provider_label(&self, p: Provider) -> &str {
        if p == Provider::Custom {
            self.custom.display_name()
        } else {
            p.name()
        }
    }

    /// Display label for a backend provider key (`"lrclib"`, `"netease"`, `"custom"`, …).
    pub fn backend_label<'a>(&'a self, backend: &'a str) -> &'a str {
        match backend.to_ascii_lowercase().as_str() {
            "betterlyrics" => "Better Lyrics",
            "unison" => "Unison",
            "binilyrics" => "BiniLyrics",
            "qq_music" => "QQ Music (Portato)",
            "lrclib" => "LRCLib",
            "kugou" => "KuGou (Legato)",
            "netease" => "NetEase Cloud Music",
            "custom" => self.custom.display_name(),
            "youtube music" => "YouTube Music",
            _ => backend,
        }
    }

    /// Maps a UI `Provider` variant to its underlying `yourust-lyrics` backend identifier.
    pub fn backend_for_provider(p: Provider) -> Option<&'static str> {
        match p {
            Provider::BLyricsRich | Provider::BLyricsSynced => Some("betterlyrics"),
            Provider::UnisonRich
            | Provider::UnisonWord
            | Provider::UnisonSynced
            | Provider::UnisonPlain => Some("unison"),
            Provider::BinimumRich | Provider::BinimumSynced => Some("binilyrics"),
            Provider::PortatoRich => Some("qq_music"),
            Provider::LrclibSynced | Provider::LrclibPlain => Some("lrclib"),
            Provider::LegatoSynced => Some("kugou"),
            Provider::NeteaseWord | Provider::NeteaseSynced | Provider::NeteasePlain => {
                Some("netease")
            }
            Provider::Custom => Some("custom"),
            Provider::YoutubePlain => Some("YouTube Music"),
            Provider::OriginalRetimed | Provider::MusixmatchSaved => None,
        }
    }

    /// Every usable source already loaded for `video_id`, keeping enabled priority order first
    /// followed by any manually fetched / pinned source whose global toggle is off.
    pub fn loaded_sources(&self, video_id: &str, set: &LyricsSet) -> Vec<Provider> {
        let mut out = self.available(set);
        if let Some(&pinned) = self.pins.get(video_id)
            && set.get(pinned).is_some_and(crate::lyrics::usable)
            && !out.contains(&pinned)
        {
            out.insert(0, pinned);
        }
        for l in &set.sources {
            if crate::lyrics::usable(l) && !out.contains(&l.provider) {
                out.push(l.provider);
            }
        }
        out
    }

    /// Distinct selectable backends in the listener's priority order for on-demand switching.
    pub fn selectable_backends(&self) -> Vec<SourceChoice<'_>> {
        let mut out: Vec<SourceChoice<'_>> = Vec::new();
        for &(p, on) in &self.order {
            let Some(backend) = Self::backend_for_provider(p) else {
                continue;
            };
            if backend == "custom" && !self.custom.is_configured() {
                continue;
            }
            if let Some(existing) = out.iter_mut().find(|c| c.backend == backend) {
                existing.enabled |= on;
            } else {
                out.push(SourceChoice {
                    backend,
                    label: self.backend_label(backend),
                    default_sync: p.sync(),
                    enabled: on,
                });
            }
        }
        out
    }

    /// Converts an enabled UI provider order into `yourust-lyrics::LyricsService::fetch_ordered` steps.
    pub fn backend_steps_for(
        order: &[(Provider, bool)],
    ) -> Vec<(&'static str, Option<LyricFormat>)> {
        let mut steps = Vec::with_capacity(order.len());
        for &(provider, enabled) in order {
            if !enabled {
                continue;
            }
            let step = match provider {
                Provider::BLyricsRich => ("betterlyrics", Some(LyricFormat::WordSynced)),
                Provider::BLyricsSynced => ("betterlyrics", Some(LyricFormat::LineSynced)),
                Provider::UnisonRich | Provider::UnisonWord => {
                    ("unison", Some(LyricFormat::WordSynced))
                }
                Provider::UnisonSynced => ("unison", Some(LyricFormat::LineSynced)),
                Provider::UnisonPlain => ("unison", Some(LyricFormat::Plain)),
                Provider::BinimumRich => ("binilyrics", Some(LyricFormat::WordSynced)),
                Provider::BinimumSynced => ("binilyrics", Some(LyricFormat::LineSynced)),
                Provider::PortatoRich => ("qq_music", None),
                Provider::LrclibSynced => ("lrclib", Some(LyricFormat::LineSynced)),
                Provider::LrclibPlain => ("lrclib", Some(LyricFormat::Plain)),
                Provider::LegatoSynced => ("kugou", None),
                Provider::NeteaseWord => ("netease", Some(LyricFormat::WordSynced)),
                Provider::NeteaseSynced => ("netease", Some(LyricFormat::LineSynced)),
                Provider::NeteasePlain => ("netease", Some(LyricFormat::Plain)),
                Provider::Custom => ("custom", None),
                Provider::YoutubePlain => ("YouTube Music", None),
                Provider::OriginalRetimed | Provider::MusixmatchSaved => continue,
            };
            steps.push(step);
        }
        steps
    }

    /// Renders interactive lyrics source toggles, priority reorder buttons, and custom source form.
    ///
    /// Returns `true` when any provider toggle, priority order, or custom source field changed.
    pub fn sources_ui(&mut self, ui: &mut egui::Ui) -> bool {
        use egui::{RichText, Sense, vec2};

        let mut changed = false;
        let n = self.order.len();
        let mut swap_pair: Option<(usize, usize)> = None;

        for i in 0..n {
            let (p, mut on) = self.order[i];
            let label = self.provider_label(p).to_owned();
            ui.push_id(p.key(), |ui| {
                let (rect, _) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::hover());
                let mut row = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(rect)
                        .layout(egui::Layout::left_to_right(egui::Align::Center)),
                );
                if super::pages::toggle(&mut row, &mut on, &label).changed() {
                    self.order[i].1 = on;
                    changed = true;
                }
                row.add_space(10.0);
                let kind = match p.sync() {
                    SyncKind::Syllable => "syllable",
                    SyncKind::Word => "word",
                    SyncKind::Line => "line",
                    SyncKind::Unsynced => "plain",
                };
                row.label(
                    RichText::new(&label)
                        .font(crate::theme::semibold(13.5))
                        .color(if on {
                            crate::theme::text()
                        } else {
                            crate::theme::text_dim()
                        }),
                );
                row.label(
                    RichText::new(kind)
                        .font(crate::theme::regular(12.0))
                        .color(crate::theme::text_dim()),
                );
                if p == Provider::Custom && !self.custom.is_configured() {
                    row.label(
                        RichText::new(crate::tr!("settings-custom-lyrics-unconfigured"))
                            .font(crate::theme::regular(11.5))
                            .color(crate::theme::text_faint()),
                    );
                }
                row.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add_enabled(i + 1 < n, egui::Button::new("↓").min_size(vec2(28.0, 24.0)))
                        .on_hover_text(crate::tr!("settings-lower"))
                        .clicked()
                    {
                        swap_pair = Some((i, i + 1));
                    }
                    if ui
                        .add_enabled(i > 0, egui::Button::new("↑").min_size(vec2(28.0, 24.0)))
                        .on_hover_text(crate::tr!("settings-higher"))
                        .clicked()
                    {
                        swap_pair = Some((i, i - 1));
                    }
                });
            });
        }

        if let Some((a, b)) = swap_pair {
            self.order.swap(a, b);
            changed = true;
        }

        ui.add_space(10.0);
        super::pages::divider(ui);
        ui.add_space(10.0);

        ui.label(
            RichText::new(crate::tr!("settings-custom-lyrics-title"))
                .font(crate::theme::semibold(13.5))
                .color(crate::theme::text()),
        );
        ui.add_space(2.0);
        super::widgets::note(
            ui,
            crate::tr!("settings-custom-lyrics-desc"),
            crate::theme::regular(12.0),
            crate::theme::text_dim(),
        );
        ui.add_space(8.0);

        let field_frame =
            |ui: &mut egui::Ui,
             label: &str,
             h: f32,
             draw: &mut dyn FnMut(&mut egui::Ui, egui::Rect)| {
                ui.label(
                    RichText::new(label)
                        .font(crate::theme::regular(12.0))
                        .color(crate::theme::text_dim()),
                );
                ui.add_space(3.0);
                let (rect, _) =
                    ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
                ui.painter().rect_filled(
                    rect,
                    crate::theme::corner(8.0),
                    crate::theme::glass(0.08),
                );
                draw(ui, rect.shrink2(vec2(10.0, 5.0)));
                ui.add_space(6.0);
            };

        field_frame(
            ui,
            crate::tr!("settings-custom-lyrics-name"),
            34.0,
            &mut |ui, inner| {
                if ui
                    .put(
                        inner,
                        egui::TextEdit::singleline(&mut self.custom.name)
                            .id_salt("custom_lrc_name")
                            .hint_text(RichText::new("Custom").color(crate::theme::text_faint()))
                            .font(crate::theme::regular(13.0))
                            .frame(egui::Frame::NONE)
                            .align(egui::Align2::LEFT_CENTER)
                            .desired_width(inner.width()),
                    )
                    .changed()
                {
                    changed = true;
                }
            },
        );

        field_frame(
            ui,
            crate::tr!("settings-custom-lyrics-url"),
            34.0,
            &mut |ui, inner| {
                if ui
                    .put(
                        inner,
                        egui::TextEdit::singleline(&mut self.custom.url_template)
                            .id_salt("custom_lrc_url")
                            .hint_text(
                                RichText::new(
                                    "https://example.com/lyrics?title={title}&artist={artist}&duration={duration}",
                                )
                                .color(crate::theme::text_faint()),
                            )
                            .font(crate::theme::regular(12.5))
                            .frame(egui::Frame::NONE)
                            .align(egui::Align2::LEFT_CENTER)
                            .desired_width(inner.width()),
                    )
                    .changed()
                {
                    changed = true;
                }
            },
        );

        field_frame(
            ui,
            crate::tr!("settings-custom-lyrics-headers"),
            58.0,
            &mut |ui, inner| {
                if ui
                    .put(
                        inner,
                        egui::TextEdit::multiline(&mut self.custom_headers_text)
                            .id_salt("custom_lrc_headers")
                            .desired_rows(2)
                            .hint_text(
                                RichText::new("Authorization: Bearer ...")
                                    .color(crate::theme::text_faint()),
                            )
                            .font(crate::theme::regular(12.0))
                            .frame(egui::Frame::NONE)
                            .desired_width(inner.width()),
                    )
                    .changed()
                {
                    self.custom.headers =
                        CustomLrcConfig::parse_headers_input(&self.custom_headers_text);
                    changed = true;
                }
            },
        );

        if changed {
            self.share();
        }
        changed
    }

    pub fn song_offset(&self, video_id: &str, source: Provider) -> f32 {
        self.song_offsets
            .get(&format!("{video_id}|{}", source.key()))
            .copied()
            .unwrap_or(0.0)
    }

    pub fn set_song_offset(&mut self, video_id: &str, source: Provider, v: f32) {
        let k = format!("{video_id}|{}", source.key());
        let v = (v * 10.0).round() / 10.0;
        if v == 0.0 {
            self.song_offsets.remove(&k);
        } else {
            self.song_offsets.insert(k, v);
        }
        self.share();
        crate::downloads::lyrics_retimed(video_id);
    }

    /// Seconds to take off the clock for this song and source, as the extension does
    /// (`globalLyricOffset + lyricOffset` and the per-sync-type trim).
    pub fn offset(&self, video_id: &str, source: Provider, richsync: bool) -> f64 {
        (self.global_offset
            + self.song_offset(video_id, source)
            + if richsync {
                self.word_trim
            } else {
                self.line_trim
            }) as f64
    }
}

/// `findBestLanguageMatch`: a translation shipped with the lyrics in the listener's language.
pub fn shipped_translation<'a>(l: &'a Line, target: &str) -> Option<&'a str> {
    let base = |s: &str| {
        s.split(['-', '_'])
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase()
    };
    l.translations
        .iter()
        .find(|(lang, _)| lang.eq_ignore_ascii_case(target))
        .or_else(|| {
            l.translations
                .iter()
                .find(|(lang, _)| base(lang) == base(target))
        })
        .map(|(_, t)| t.as_str())
}

/// The lyrics clock: the audio position smoothed so it never steps backwards while
/// playing (the output device takes audio in ~40 ms blocks, so the raw position jumps).
#[derive(Default)]
pub struct Clock {
    shown: f64,
    wall: f64,
    playing: bool,
}

impl Clock {
    /// `speed`: how much song goes by each second.
    pub fn tick(&mut self, pos: f64, playing: bool, now: f64, speed: f64) -> f64 {
        if !playing || !self.playing || self.wall == 0.0 {
            self.shown = pos;
        } else {
            let dt = (now - self.wall).max(0.0);
            let predicted = self.shown + dt * speed;
            let err = pos - predicted;
            if err.abs() > 0.25 {
                self.shown = pos;
            } else {
                // Ease toward the audio, never backwards.
                self.shown = (predicted + err * (dt * 6.0).min(1.0)).max(self.shown);
            }
        }
        self.wall = now;
        self.playing = playing;
        self.shown
    }
}

/// A song's timing for Musixmatch lyrics, set when they were a source, kept for the
/// lyrics its download saved.
fn saved_offset_key(k: String) -> String {
    match k.rsplit_once('|') {
        Some((song, source)) if Provider::saved_key(source) => {
            format!("{song}|{}", Provider::MusixmatchSaved.key())
        }
        _ => k,
    }
}

fn unquote_toml_value(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.len() >= 2
        && ((trimmed.starts_with('"') && trimmed.ends_with('"'))
            || (trimmed.starts_with('\'') && trimmed.ends_with('\'')))
    {
        let inner = &trimmed[1..trimmed.len() - 1];
        if trimmed.starts_with('"') {
            return inner.replace("\\\"", "\"").replace("\\\\", "\\");
        }
        return inner.to_owned();
    }
    trimmed.to_owned()
}

fn parse_custom_toml_section(toml_text: &str) -> Option<CustomLrcConfig> {
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Section {
        Other,
        Custom,
        Headers,
    }

    let mut section = Section::Other;
    let mut cfg = CustomLrcConfig::default();
    for raw_line in toml_text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            let name = line[1..line.len() - 1].trim();
            section = match name {
                "lyrics.custom" => Section::Custom,
                "lyrics.custom.headers" => Section::Headers,
                _ => Section::Other,
            };
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let key = unquote_toml_value(k);
        let val = unquote_toml_value(v);
        match section {
            Section::Custom => match key.as_str() {
                "name" => cfg.name = val,
                "url_template" => cfg.url_template = val,
                _ => {}
            },
            Section::Headers => {
                if !key.is_empty() {
                    cfg.headers.insert(key, val);
                }
            }
            Section::Other => {}
        }
    }

    cfg.is_configured().then_some(cfg)
}

#[cfg(not(test))]
fn load_custom_from_config_toml() -> Option<CustomLrcConfig> {
    let mut candidates = Vec::new();
    if let Some(dir) = std::env::var_os("YTM_DATA_DIR") {
        candidates.push(std::path::PathBuf::from(dir).join("config.toml"));
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        candidates.push(dir.join("config.toml"));
    }
    if let Some(appdata) = std::env::var_os("APPDATA") {
        candidates.push(
            std::path::PathBuf::from(appdata)
                .join("yourust")
                .join("config.toml"),
        );
    }
    for path in candidates {
        if let Ok(raw) = std::fs::read_to_string(path)
            && let Some(cfg) = parse_custom_toml_section(&raw)
        {
            return Some(cfg);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The lyrics look follows the theme until another theme's is picked, and one that's
    /// no longer there is the theme's again.
    #[test]
    fn the_lyrics_look_is_the_themes_unless_another_is_picked() {
        let theme = crate::preset::get("classic");
        let spicy = crate::preset::get("spicy-for-ytm");
        assert_eq!(spicy.id, "spicy-for-ytm");
        let p = Prefs::load(&|_| None);
        assert!(p.look.is_none() && std::ptr::eq(p.style(theme), &theme.lyrics));
        let p = Prefs::load(&|k| (k == "lyric_look").then(|| "spicy-for-ytm".to_owned()));
        assert!(std::ptr::eq(p.style(theme), &spicy.lyrics));
        let p = Prefs::load(&|k| (k == "lyric_look").then(|| "gone".to_owned()));
        assert!(p.look.is_none());
    }

    /// Unsaved, or saved as anything unreadable, the weight and translation size are the theme's own.
    #[test]
    fn theme_overrides_default_to_the_theme() {
        let p = Prefs::load(&|_| None);
        assert!(p.weight.is_none() && p.deco_scale == 1.0);
        let get = |k: &str| match k {
            "lyric_weight" => Some("extra_bold".to_owned()),
            "lyric_deco_scale" => Some("1.40".to_owned()),
            _ => None,
        };
        let p = Prefs::load(&get);
        assert!(p.weight == Some(Weight::ExtraBold) && p.deco_scale == 1.4);
        let bad = |k: &str| (k != "lyric_providers").then(|| "NaN".to_owned());
        let p = Prefs::load(&bad);
        assert!(p.weight.is_none() && p.deco_scale == 1.0);
    }

    #[test]
    fn stored_order_merges_new_sources_and_keeps_disabled() {
        let get = |k: &str| {
            (k == "lyric_providers").then(|| "lrclib-synced,d_bLyrics-richsynced".to_owned())
        };
        let p = Prefs::load(&get);
        assert_eq!(p.order.len(), Provider::ALL.len());
        let i = |q: Provider| p.order.iter().position(|(x, _)| *x == q).unwrap();
        assert!(i(Provider::LrclibSynced) < i(Provider::BLyricsRich));
        assert!(!p.order[i(Provider::BLyricsRich)].1);
    }

    #[test]
    fn dropped_sources_in_a_stored_order_and_picks_go() {
        // Saved while Musixmatch was a source: it leaves the order, the rest keep theirs. A
        // pick of it holds, for the lyrics a download kept from there.
        let get = |k: &str| match k {
            "lyric_providers" => Some(
                "musixmatch-richsync,lrclib-synced,d_musixmatch-synced,d_bLyrics-richsynced"
                    .to_owned(),
            ),
            "lyric_pins" => Some(r#"{"a":"musixmatch-synced","b":"lrclib-synced"}"#.to_owned()),
            _ => None,
        };
        let p = Prefs::load(&get);
        assert_eq!(p.order.len(), Provider::ALL.len());
        assert_eq!(p.order[0], (Provider::LrclibSynced, true));
        assert!(p.order.contains(&(Provider::BLyricsRich, false)));
        assert_eq!(
            p.pins,
            HashMap::from([
                ("a".to_owned(), Provider::MusixmatchSaved),
                ("b".to_owned(), Provider::LrclibSynced)
            ])
        );
    }

    #[test]
    fn netease_starts_off_whether_or_not_an_order_was_saved() {
        let saved = |k: &str| {
            (k == "lyric_providers").then(|| "lrclib-synced,legato-synced,lrclib-plain".to_owned())
        };
        for p in [Prefs::load(&|_| None), Prefs::load(&saved)] {
            assert!(p.order.iter().filter(|(x, _)| x.is_netease()).count() == 3);
            assert!(p.order.iter().all(|(x, on)| *on != x.is_netease()));
        }
    }

    #[test]
    fn retimed_original_is_enabled_between_synced_and_plain_sources() {
        let get = |k: &str| {
            (k == "lyric_providers")
                .then(|| "musixmatch-synced,lrclib-synced,d_yt-lyrics,unison-plain".to_owned())
        };
        for p in [Prefs::load(&|_| None), Prefs::load(&get)] {
            let i = p
                .order
                .iter()
                .position(|(q, _)| *q == Provider::OriginalRetimed)
                .unwrap();
            assert!(p.order[i].1);
            assert!(
                p.order[..i]
                    .iter()
                    .all(|(q, _)| q.sync() != SyncKind::Unsynced)
            );
            assert!(
                p.order[i + 1..]
                    .iter()
                    .all(|(q, _)| q.sync() == SyncKind::Unsynced)
            );
        }
        let get = |k: &str| (k == "lyric_providers").then(|| "d_original-retimed".to_owned());
        assert!(
            Prefs::load(&get)
                .order
                .contains(&(Provider::OriginalRetimed, false))
        );
    }

    fn set(of: &[Provider]) -> LyricsSet {
        use crate::lyrics::{Lyrics, Sync};
        let line = Line {
            start: 1000,
            dur: 1000,
            text: "la".into(),
            ..Default::default()
        };
        LyricsSet {
            sources: of
                .iter()
                .map(|p| Lyrics {
                    lines: vec![line.clone()],
                    sync: Sync::Line,
                    provider: *p,
                    language: None,
                    songwriters: vec![],
                    unison: None,
                })
                .collect(),
        }
    }

    #[test]
    fn falls_back_through_the_order() {
        let p = Prefs::load(&|_| None);
        // The best source failed: the next one in order shows.
        let s = set(&[Provider::PortatoRich, Provider::LrclibSynced]);
        assert_eq!(p.choose("v", &s), Some(Provider::PortatoRich));
        // A source switched off is skipped.
        let mut p2 = Prefs::load(&|_| None);
        p2.order
            .iter_mut()
            .find(|(x, _)| *x == Provider::PortatoRich)
            .unwrap()
            .1 = false;
        assert_eq!(p2.choose("v", &s), Some(Provider::LrclibSynced));
        // Lyrics with nothing sung don't count.
        let mut s2 = set(&[Provider::BLyricsRich, Provider::LrclibSynced]);
        s2.sources[0].lines[0].instrumental = true;
        assert_eq!(p.choose("v", &s2), Some(Provider::LrclibSynced));
        assert_eq!(p.choose("v", &LyricsSet::default()), None);
    }

    #[test]
    fn a_pick_wins_while_it_has_lyrics() {
        let mut p = Prefs::load(&|_| None);
        let s = set(&[
            Provider::BLyricsRich,
            Provider::LrclibSynced,
            Provider::LegatoSynced,
        ]);
        p.pick("v", &s, Provider::LegatoSynced);
        assert_eq!(p.choose("v", &s), Some(Provider::LegatoSynced));
        // Picking the first choice again needs no pin.
        p.pick("v", &s, Provider::BLyricsRich);
        assert!(p.pins.is_empty());
        // A pick whose lyrics failed this time falls back.
        p.pick("v", &s, Provider::LegatoSynced);
        let without = set(&[Provider::BLyricsRich, Provider::LrclibSynced]);
        assert_eq!(p.choose("v", &without), Some(Provider::BLyricsRich));
    }

    #[test]
    fn counter_counts_the_shown_source() {
        let mut p = Prefs::load(&|_| None);
        let s = set(&[
            Provider::BLyricsRich,
            Provider::PortatoRich,
            Provider::LrclibSynced,
        ]);
        let at = |p: &Prefs| {
            let a = p.available(&s);
            (
                a.iter()
                    .position(|x| Some(*x) == p.choose("v", &s))
                    .unwrap()
                    + 1,
                a.len(),
            )
        };
        assert_eq!(at(&p), (1, 3));
        p.pick("v", &s, Provider::PortatoRich);
        assert_eq!(at(&p), (2, 3));
        p.pick("v", &s, Provider::LrclibSynced);
        assert_eq!(at(&p), (3, 3));
    }

    #[test]
    fn clock_never_steps_back_while_playing() {
        let mut c = Clock::default();
        let a = c.tick(10.0, true, 100.0, 1.0);
        let b = c.tick(10.0, true, 100.016, 1.0);
        let d = c.tick(9.99, true, 100.032, 1.0);
        assert!(b >= a && d >= b);
        // A seek snaps.
        assert_eq!(c.tick(50.0, true, 100.05, 1.0), 50.0);
    }

    #[test]
    fn a_musixmatch_timing_moves_to_the_saved_lyrics() {
        assert_eq!(
            saved_offset_key("v|musixmatch-richsync".into()),
            "v|musixmatch-saved"
        );
        assert_eq!(
            saved_offset_key("v|musixmatch-synced".into()),
            "v|musixmatch-saved"
        );
        assert_eq!(
            saved_offset_key("v|lrclib-synced".into()),
            "v|lrclib-synced"
        );
    }

    #[test]
    fn clock_keeps_up_when_sped_up() {
        let mut c = Clock::default();
        let dt = 1.0 / 60.0;
        let mut shown = 0.0;
        for i in 0..600 {
            let t = i as f64 * dt;
            shown = c.tick(10.0 + t * 2.0, true, 100.0 + t, 2.0);
        }
        let pos = 10.0 + 599.0 * dt * 2.0;
        assert!((pos - shown).abs() < 0.005, "{}", pos - shown);
    }

    #[test]
    fn custom_provider_roundtrips_in_order_and_backend_steps() {
        let custom_json = serde_json::json!({
            "name": "My LRC",
            "url_template": "https://lyrics.example.com/{title}/{artist}?d={duration}",
            "headers": { "X-Api-Key": "secret" }
        })
        .to_string();
        let get = |k: &str| match k {
            "lyric_providers" => Some("custom-lrc,lrclib-synced,d_yt-lyrics".to_owned()),
            "lyric_custom_provider" => Some(custom_json.clone()),
            _ => None,
        };
        let p = Prefs::load(&get);
        assert_eq!(p.order[0], (Provider::Custom, true));
        assert_eq!(p.provider_label(Provider::Custom), "My LRC");
        assert_eq!(
            p.custom.headers.get("X-Api-Key").map(String::as_str),
            Some("secret")
        );
        assert!(p.custom_headers_text.contains("X-Api-Key: secret"));

        let steps = Prefs::backend_steps_for(&p.order);
        assert_eq!(steps[0], ("custom", None));
        assert!(steps.contains(&("lrclib", Some(LyricFormat::LineSynced))));
        assert!(!steps.iter().any(|(name, _)| *name == "YouTube Music"));

        let toml_sample = r#"
[lyrics.custom]
name = "Self Hosted"
url_template = "https://lrc.local/get?title={title}&artist={artist}"

[lyrics.custom.headers]
Authorization = "Bearer abc"
"#;
        let parsed = parse_custom_toml_section(toml_sample).expect("parse custom toml");
        assert_eq!(parsed.name, "Self Hosted");
        assert_eq!(
            parsed.url_template,
            "https://lrc.local/get?title={title}&artist={artist}"
        );
        assert_eq!(
            parsed.headers.get("Authorization").map(String::as_str),
            Some("Bearer abc")
        );
    }

    #[test]
    fn loaded_sources_and_pinned_override_include_manually_fetched_disabled_provider() {
        let get = |k: &str| {
            (k == "lyric_providers").then(|| "lrclib-synced,d_netease-wordsynced".to_owned())
        };
        let mut p = Prefs::load(&get);
        let s = set(&[Provider::LrclibSynced, Provider::NeteaseWord]);
        assert_eq!(p.choose("vid", &s), Some(Provider::LrclibSynced));

        let loaded = p.loaded_sources("vid", &s);
        assert_eq!(loaded, vec![Provider::LrclibSynced, Provider::NeteaseWord]);

        p.pick("vid", &s, Provider::NeteaseWord);
        assert_eq!(p.choose("vid", &s), Some(Provider::NeteaseWord));
        assert_eq!(p.loaded_sources("vid", &s)[0], Provider::NeteaseWord);

        let backends = p.selectable_backends();
        assert!(backends.iter().any(|c| c.backend == "lrclib" && c.enabled));
        assert!(
            backends
                .iter()
                .any(|c| c.backend == "netease" && !c.enabled)
        );
        assert!(!backends.iter().any(|c| c.backend == "custom"));
    }
}
