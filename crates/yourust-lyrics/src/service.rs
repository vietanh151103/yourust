//! Sequential fallback orchestrator combining disk cache, providers, and plain fallback.

use crate::betterlyrics::BetterLyricsProvider;
use crate::binilyrics::BiniLyricsProvider;
use crate::cache::LyricsCache;
use crate::lrclib::LrclibProvider;
use crate::model::{LyricFormat, LyricsDocument, LyricsError, LyricsProvider, TrackQuery};
use crate::providers::{
    CustomLrcConfig, CustomLrcProvider, KugouProvider, NeteaseProvider, QqMusicProvider,
};
use crate::unison::UnisonProvider;
use log::{debug, info, warn};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use yourust_translit::{
    detect_script, is_cantonese_tag, is_japanese_tag, looks_like_cantonese_lyrics,
    looks_like_japanese_lyrics, map_japanese_words, transliterate_japanese_line,
    transliterate_line, transliterate_word_tokens, ScriptKind,
};

/// Populates missing line- and word-level transliterations once for the entire document,
/// preserving provider-supplied romanizations and skipping Cantonese/Latin tracks.
pub fn populate_transliterations(doc: &mut LyricsDocument) -> bool {
    if doc.lines.is_empty() {
        return false;
    }

    let line_refs: Vec<&str> = doc.lines.iter().map(|l| l.text.as_str()).collect();
    let is_japanese = doc.language.as_deref().is_some_and(is_japanese_tag)
        || looks_like_japanese_lyrics(&line_refs);
    let is_cantonese = !is_japanese
        && (doc.language.as_deref().is_some_and(is_cantonese_tag)
            || looks_like_cantonese_lyrics(&line_refs));

    let mut changed = false;
    for line in &mut doc.lines {
        if line.roman.is_some() {
            continue;
        }
        let line_script = detect_script(&line.text);
        if !line.words.is_empty() {
            let word_refs: Vec<&str> = line.words.iter().map(|w| w.text.as_str()).collect();
            if is_japanese && line_script == ScriptKind::Chinese {
                let (full, words) = map_japanese_words(&line.text, &word_refs);
                if !full.is_empty() {
                    line.roman = Some(full);
                    changed = true;
                }
                for (word, rom) in line.words.iter_mut().zip(words) {
                    if word.roman.is_none() && rom.is_some() {
                        word.roman = rom;
                        changed = true;
                    }
                }
            } else {
                let res = transliterate_word_tokens(&line.text, &word_refs, is_cantonese);
                if let Some(full) = res.line_roman {
                    line.roman = Some(full);
                    changed = true;
                }
                for (word, rom) in line.words.iter_mut().zip(res.word_romans) {
                    if word.roman.is_none() && rom.is_some() {
                        word.roman = rom;
                        changed = true;
                    }
                }
            }
        } else if is_japanese && line_script == ScriptKind::Chinese {
            let full = transliterate_japanese_line(&line.text);
            if !full.is_empty() && full != line.text.trim() {
                line.roman = Some(full);
                changed = true;
            }
        } else if let Some(full) = transliterate_line(&line.text, is_cantonese) {
            line.roman = Some(full);
            changed = true;
        }
    }

    changed
}

/// Resolves lyrics by checking disk cache first, then querying providers sequentially.
pub struct LyricsService {
    cache: LyricsCache,
    providers: Vec<Box<dyn LyricsProvider>>,
    plain_fallback: Option<Box<dyn LyricsProvider>>,
    unofficial_enabled: AtomicBool,
    custom_config: Arc<RwLock<CustomLrcConfig>>,
}

impl LyricsService {
    /// Builds a [`LyricsService`] with an explicit ordered provider chain (unofficial disabled).
    pub fn new(cache_dir: PathBuf, providers: Vec<Box<dyn LyricsProvider>>) -> Self {
        Self::with_providers_and_config(cache_dir, providers, false, None)
    }

    /// Builds a [`LyricsService`] with custom providers, unofficial toggle, and plain fallback.
    pub fn with_providers_and_config(
        cache_dir: PathBuf,
        providers: Vec<Box<dyn LyricsProvider>>,
        enable_unofficial: bool,
        plain_fallback: Option<Box<dyn LyricsProvider>>,
    ) -> Self {
        Self::with_providers_and_custom(
            cache_dir,
            providers,
            enable_unofficial,
            plain_fallback,
            Arc::new(RwLock::new(CustomLrcConfig::default())),
        )
    }

    fn with_providers_and_custom(
        cache_dir: PathBuf,
        providers: Vec<Box<dyn LyricsProvider>>,
        enable_unofficial: bool,
        plain_fallback: Option<Box<dyn LyricsProvider>>,
        custom_config: Arc<RwLock<CustomLrcConfig>>,
    ) -> Self {
        Self {
            cache: LyricsCache::new(cache_dir),
            providers,
            plain_fallback,
            unofficial_enabled: AtomicBool::new(enable_unofficial),
            custom_config,
        }
    }

    /// Builds the default provider chain (LRCLIB + optional QQ/NetEase/Kugou + Custom).
    pub fn with_default_providers(cache_dir: PathBuf) -> Self {
        Self::with_default_providers_and_plain(cache_dir, false, None)
    }

    /// Builds the default provider chain with an explicit unofficial toggle and plain fallback.
    #[cfg(windows)]
    pub fn with_default_providers_and_plain(
        cache_dir: PathBuf,
        enable_unofficial: bool,
        plain_fallback: Option<Box<dyn LyricsProvider>>,
    ) -> Self {
        use crate::http::WinHttpLyricsClient;

        let custom_config = Arc::new(RwLock::new(CustomLrcConfig::default()));
        let providers: Vec<Box<dyn LyricsProvider>> = vec![
            Box::new(BetterLyricsProvider::new(WinHttpLyricsClient::new())),
            Box::new(BiniLyricsProvider::new(WinHttpLyricsClient::new())),
            Box::new(UnisonProvider::new(WinHttpLyricsClient::new())),
            Box::new(LrclibProvider::new(WinHttpLyricsClient::new())),
            Box::new(QqMusicProvider::new(WinHttpLyricsClient::new())),
            Box::new(NeteaseProvider::new(WinHttpLyricsClient::new())),
            Box::new(KugouProvider::new(WinHttpLyricsClient::new())),
            Box::new(CustomLrcProvider::with_shared_config(
                WinHttpLyricsClient::new(),
                Arc::clone(&custom_config),
            )),
        ];
        Self::with_providers_and_custom(
            cache_dir,
            providers,
            enable_unofficial,
            plain_fallback,
            custom_config,
        )
    }

    /// Non-Windows fallback constructor (plain fallback + disk cache only).
    #[cfg(not(windows))]
    pub fn with_default_providers_and_plain(
        cache_dir: PathBuf,
        enable_unofficial: bool,
        plain_fallback: Option<Box<dyn LyricsProvider>>,
    ) -> Self {
        Self::with_providers_and_config(cache_dir, Vec::new(), enable_unofficial, plain_fallback)
    }

    /// Updates the runtime configuration for the built-in [`CustomLrcProvider`].
    pub fn set_custom_provider_config(&self, config: CustomLrcConfig) {
        let mut guard = match self.custom_config.write() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        if guard.url_template.trim() != config.url_template.trim() {
            self.cache.purge_provider_entries("custom");
        }
        *guard = config;
    }

    /// Returns a snapshot of the active [`CustomLrcConfig`].
    pub fn custom_provider_config(&self) -> CustomLrcConfig {
        match self.custom_config.read() {
            Ok(g) => g.clone(),
            Err(poisoned) => poisoned.into_inner().clone(),
        }
    }

    /// Fetches lyrics following an explicit ordered list of `(provider_name, expected_format)`.
    ///
    /// Each underlying provider is queried at most once per call (memoized in memory) even when
    /// it appears multiple times in `steps` for different sync granularities.
    pub fn fetch_ordered(
        &self,
        query: &TrackQuery,
        steps: &[(&str, Option<LyricFormat>)],
    ) -> Result<Option<LyricsDocument>, LyricsError> {
        if steps.is_empty() {
            return Ok(None);
        }

        let custom_configured = self.custom_provider_config().is_configured();
        let custom_pos = steps
            .iter()
            .position(|(name, _)| name.eq_ignore_ascii_case("custom"));

        if let Some(mut cached) = self.cache.get_lyrics(query) {
            let match_idx = steps.iter().position(|(name, fmt)| {
                name.eq_ignore_ascii_case(&cached.provider)
                    && fmt.is_none_or(|expected| expected == cached.format)
            });
            let overridden_by_custom = custom_configured
                && !cached.provider.eq_ignore_ascii_case("custom")
                && custom_pos.is_some_and(|cp| match_idx.is_some_and(|mi| cp < mi));
            if match_idx.is_some() && !overridden_by_custom {
                if populate_transliterations(&mut cached) {
                    if let Err(err) = self.cache.put_lyrics(query, &cached) {
                        warn!("failed to persist backfilled transliteration cache: {err}");
                    }
                }
                info!(
                    "lyrics loaded from disk cache (provider={}, format={:?}, lines={}, offset={}ms)",
                    cached.provider,
                    cached.format,
                    cached.lines.len(),
                    cached.offset_ms
                );
                return Ok(Some(cached));
            }
        }

        let mut memo: HashMap<String, Option<LyricsDocument>> = HashMap::new();
        let mut last_err: Option<LyricsError> = None;

        for &(target_name, expected_fmt) in steps {
            let key = target_name.to_ascii_lowercase();
            let doc_opt = if let Some(cached) = memo.get(&key) {
                cached.clone()
            } else {
                let provider = self
                    .providers
                    .iter()
                    .find(|p| p.name().eq_ignore_ascii_case(target_name))
                    .or_else(|| {
                        self.plain_fallback
                            .iter()
                            .find(|p| p.name().eq_ignore_ascii_case(target_name))
                    });
                let fetched = match provider {
                    Some(p) => match p.fetch(query) {
                        Ok(res) => res,
                        Err(LyricsError::RateLimited) => {
                            warn!(
                                "lyrics provider={} returned HTTP 429; skipping it",
                                p.name()
                            );
                            last_err = Some(LyricsError::RateLimited);
                            None
                        }
                        Err(err) => {
                            warn!("lyrics provider={} failed: {err}", p.name());
                            last_err = Some(err);
                            None
                        }
                    },
                    None => None,
                };
                memo.insert(key, fetched.clone());
                fetched
            };

            if let Some(doc) = doc_opt {
                if expected_fmt.is_none_or(|fmt| doc.format == fmt) {
                    return Ok(Some(self.finalize_hit(query, doc)));
                }
            }
        }

        if let Some(err) = last_err {
            return Err(err);
        }
        Ok(None)
    }

    /// Queries a single explicitly selected provider, reading/writing its per-provider cache slot
    /// without clobbering the primary cached entry.
    pub fn fetch_from_provider_cached(
        &self,
        query: &TrackQuery,
        provider_name: &str,
    ) -> Result<Option<LyricsDocument>, LyricsError> {
        let target = provider_name.trim();
        if target.is_empty() {
            return self.fetch(query);
        }

        if let Some(mut cached) = self.cache.get_lyrics_for_provider(query, target) {
            if populate_transliterations(&mut cached) {
                let _ = self.cache.put_lyrics_for_provider(query, target, &cached);
            }
            info!(
                "lyrics loaded from per-provider cache (provider={}, format={:?}, lines={})",
                cached.provider,
                cached.format,
                cached.lines.len()
            );
            return Ok(Some(cached));
        }

        let provider = self
            .providers
            .iter()
            .find(|p| p.name().eq_ignore_ascii_case(target))
            .or_else(|| {
                self.plain_fallback
                    .iter()
                    .find(|p| p.name().eq_ignore_ascii_case(target))
            });
        let Some(provider) = provider else {
            return Ok(None);
        };

        let Some(mut doc) = provider.fetch(query)? else {
            return Ok(None);
        };
        if let Some(saved_offset) = self.cache.get_offset_ms(query) {
            doc.offset_ms = saved_offset;
        }
        let _ = populate_transliterations(&mut doc);
        info!(
            "lyrics fetched on-demand from provider={} format={:?} lines={}",
            doc.provider,
            doc.format,
            doc.lines.len()
        );
        if let Err(err) = self.cache.put_lyrics_for_provider(query, target, &doc) {
            warn!("failed to persist per-provider lyrics cache: {err}");
        }
        Ok(Some(doc))
    }

    /// Returns all cached documents for `query`, ensures any `pinned_backend` is loaded if set,
    /// and runs sequential fallback only when no enabled winner (or pinned source) is present.
    pub fn fetch_set_ordered(
        &self,
        query: &TrackQuery,
        steps: &[(&str, Option<LyricFormat>)],
        pinned_backend: Option<&str>,
    ) -> Result<Vec<LyricsDocument>, LyricsError> {
        let mut docs = self.cache.get_all_cached_lyrics(query);
        for doc in &mut docs {
            if populate_transliterations(doc) {
                let _ = self
                    .cache
                    .put_lyrics_for_provider(query, &doc.provider, doc);
            }
        }

        let pin = pinned_backend.map(str::trim).filter(|s| !s.is_empty());
        if let Some(pin_name) = pin {
            if !docs
                .iter()
                .any(|d| d.provider.eq_ignore_ascii_case(pin_name))
            {
                match self.fetch_from_provider_cached(query, pin_name) {
                    Ok(Some(doc)) => docs.push(doc),
                    Ok(None) => {}
                    Err(err) => {
                        warn!("pinned lyrics provider={pin_name} failed: {err}");
                    }
                }
            }
        }

        let custom_configured = self.custom_provider_config().is_configured();
        let custom_pos = steps
            .iter()
            .position(|(name, _)| name.eq_ignore_ascii_case("custom"));
        let has_custom = docs
            .iter()
            .any(|d| d.provider.eq_ignore_ascii_case("custom"));

        let best_step_idx = docs
            .iter()
            .filter_map(|doc| {
                steps.iter().position(|(name, fmt)| {
                    name.eq_ignore_ascii_case(&doc.provider)
                        && fmt.is_none_or(|expected| expected == doc.format)
                })
            })
            .min();

        let overridden_by_custom = custom_configured
            && !has_custom
            && custom_pos.is_some_and(|cp| best_step_idx.is_none_or(|mi| cp < mi));
        let has_pin = pin.is_some_and(|p| docs.iter().any(|d| d.provider.eq_ignore_ascii_case(p)));

        if !has_pin && (best_step_idx.is_none() || overridden_by_custom) && !steps.is_empty() {
            if let Some(doc) = self.fetch_ordered(query, steps)? {
                if !docs.iter().any(|d| {
                    d.provider.eq_ignore_ascii_case(&doc.provider) && d.format == doc.format
                }) {
                    docs.push(doc);
                }
            }
        }

        Ok(docs)
    }

    /// Returns whether optional unofficial providers (QQ, NetEase, Kugou) are enabled.
    pub fn unofficial_providers_enabled(&self) -> bool {
        self.unofficial_enabled.load(Ordering::Relaxed)
    }

    /// Dynamically enables or disables optional unofficial providers without restart.
    pub fn set_unofficial_providers_enabled(&self, enabled: bool) {
        self.unofficial_enabled.store(enabled, Ordering::Relaxed);
    }

    /// Fetches lyrics for `query` sequentially along the SPEC fallback chain and caches hits.
    pub fn fetch(&self, query: &TrackQuery) -> Result<Option<LyricsDocument>, LyricsError> {
        let unofficial_on = self.unofficial_providers_enabled();
        let mut cached_fallback: Option<LyricsDocument> = None;

        if let Some(mut cached) = self.cache.get_lyrics(query) {
            let use_cache = !unofficial_on || cached.format != LyricFormat::Plain;
            if use_cache {
                if populate_transliterations(&mut cached) {
                    if let Err(err) = self.cache.put_lyrics(query, &cached) {
                        warn!("failed to persist backfilled transliteration cache: {err}");
                    }
                }
                info!(
                    "lyrics loaded from disk cache (provider={}, format={:?}, lines={}, offset={}ms)",
                    cached.provider,
                    cached.format,
                    cached.lines.len(),
                    cached.offset_ms
                );
                return Ok(Some(cached));
            }
            cached_fallback = Some(cached);
        }

        let mut best_line_fallback: Option<LyricsDocument> = None;
        let mut best_plain_fallback: Option<LyricsDocument> = cached_fallback;
        let mut last_err: Option<LyricsError> = None;

        if unofficial_on {
            // 1. Word-synced providers first (QQ QRC, NetEase YRC, Kugou KRC) sequentially.
            for provider in self.providers.iter().filter(|p| p.supports_word_sync()) {
                match provider.fetch(query) {
                    Ok(Some(doc)) if doc.format == LyricFormat::WordSynced => {
                        return Ok(Some(self.finalize_hit(query, doc)));
                    }
                    Ok(Some(doc)) if doc.format == LyricFormat::LineSynced => {
                        if best_line_fallback.is_none() {
                            best_line_fallback = Some(doc);
                        }
                    }
                    Ok(Some(doc)) => {
                        if best_plain_fallback.is_none() {
                            best_plain_fallback = Some(doc);
                        }
                    }
                    Ok(None) => {
                        debug!("lyrics provider={} returned no match", provider.name());
                    }
                    Err(LyricsError::RateLimited) => {
                        warn!(
                            "lyrics provider={} returned HTTP 429; skipping it",
                            provider.name()
                        );
                    }
                    Err(err) => {
                        warn!("lyrics provider={} failed: {err}", provider.name());
                        last_err = Some(err);
                    }
                }
            }

            // 2. Line-synced official provider (LRCLIB) before unofficial LRC fallbacks.
            for provider in self
                .providers
                .iter()
                .filter(|p| !p.supports_word_sync() && !p.is_unofficial())
            {
                match provider.fetch(query) {
                    Ok(Some(doc)) if doc.format != LyricFormat::Plain => {
                        return Ok(Some(self.finalize_hit(query, doc)));
                    }
                    Ok(Some(doc)) => {
                        if best_plain_fallback.is_none() {
                            best_plain_fallback = Some(doc);
                        }
                    }
                    Ok(None) => {
                        debug!("lyrics provider={} returned no match", provider.name());
                    }
                    Err(LyricsError::RateLimited) => {
                        warn!(
                            "lyrics provider={} returned HTTP 429; continuing fallback chain",
                            provider.name()
                        );
                        last_err = Some(LyricsError::RateLimited);
                    }
                    Err(err) => {
                        warn!("lyrics provider={} failed: {err}", provider.name());
                        last_err = Some(err);
                    }
                }
            }

            if let Some(doc) = best_line_fallback {
                return Ok(Some(self.finalize_hit(query, doc)));
            }
        } else {
            // Unofficial providers OFF: only official providers (Unison, LRCLIB) sequentially.
            for provider in self.providers.iter().filter(|p| !p.is_unofficial()) {
                match provider.fetch(query) {
                    Ok(Some(doc)) if doc.format != LyricFormat::Plain => {
                        return Ok(Some(self.finalize_hit(query, doc)));
                    }
                    Ok(Some(doc)) => {
                        if best_plain_fallback.is_none() {
                            best_plain_fallback = Some(doc);
                        }
                    }
                    Ok(None) => {
                        debug!("lyrics provider={} returned no match", provider.name());
                    }
                    Err(LyricsError::RateLimited) => {
                        warn!(
                            "lyrics provider={} returned HTTP 429; continuing fallback chain",
                            provider.name()
                        );
                        last_err = Some(LyricsError::RateLimited);
                    }
                    Err(err) => {
                        warn!("lyrics provider={} failed: {err}", provider.name());
                        last_err = Some(err);
                    }
                }
            }
        }

        // 3. Untimed plain lyrics fallback (YouTube Music lyrics sheet if available).
        if let Some(ref plain_provider) = self.plain_fallback {
            match plain_provider.fetch(query) {
                Ok(Some(doc)) => {
                    return Ok(Some(self.finalize_hit(query, doc)));
                }
                Ok(None) => {
                    debug!(
                        "plain fallback provider={} returned no match",
                        plain_provider.name()
                    );
                }
                Err(LyricsError::RateLimited) => {
                    warn!(
                        "plain fallback provider={} returned HTTP 429",
                        plain_provider.name()
                    );
                }
                Err(err) => {
                    warn!(
                        "plain fallback provider={} failed: {err}",
                        plain_provider.name()
                    );
                    if last_err.is_none() {
                        last_err = Some(err);
                    }
                }
            }
        }

        if let Some(doc) = best_plain_fallback {
            return Ok(Some(self.finalize_hit(query, doc)));
        }

        if let Some(err) = last_err {
            return Err(err);
        }
        Ok(None)
    }

    fn finalize_hit(&self, query: &TrackQuery, mut doc: LyricsDocument) -> LyricsDocument {
        if let Some(saved_offset) = self.cache.get_offset_ms(query) {
            doc.offset_ms = saved_offset;
        }
        let _ = populate_transliterations(&mut doc);
        info!(
            "lyrics loaded from provider={} format={:?} lines={}",
            doc.provider,
            doc.format,
            doc.lines.len()
        );
        if let Err(err) = self.cache.put_lyrics(query, &doc) {
            warn!("failed to cache lyrics on disk: {err}");
        }
        doc
    }

    /// Saves a manual timing offset (`offset_ms`) for `query` onto disk.
    pub fn save_offset_ms(&self, query: &TrackQuery, offset_ms: i64) -> Result<(), LyricsError> {
        self.cache.set_offset_ms(query, offset_ms)
    }

    /// Queries a single explicitly selected lyrics provider (bypassing stale cache from others).
    pub fn fetch_from_provider(
        &self,
        query: &TrackQuery,
        provider_name: &str,
    ) -> Result<Option<LyricsDocument>, LyricsError> {
        let target = provider_name.trim();
        if target.is_empty() {
            return self.fetch(query);
        }

        if let Some(provider) = self
            .providers
            .iter()
            .find(|p| p.name().eq_ignore_ascii_case(target))
        {
            return match provider.fetch(query)? {
                Some(doc) => Ok(Some(self.finalize_hit(query, doc))),
                None => Ok(None),
            };
        }

        if let Some(ref plain_provider) = self.plain_fallback {
            if plain_provider.name().eq_ignore_ascii_case(target) {
                return match plain_provider.fetch(query)? {
                    Some(doc) => Ok(Some(self.finalize_hit(query, doc))),
                    None => Ok(None),
                };
            }
        }

        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{LyricLine, LyricWord};
    use crate::providers::PlainLyricsProvider;
    use std::fs;
    use std::sync::atomic::AtomicUsize;
    use std::sync::Arc;

    struct CountingProvider {
        calls: Arc<AtomicUsize>,
        result: Option<LyricsDocument>,
        tag: &'static str,
        unofficial: bool,
        word_sync: bool,
    }

    impl LyricsProvider for CountingProvider {
        fn name(&self) -> &'static str {
            self.tag
        }

        fn is_unofficial(&self) -> bool {
            self.unofficial
        }

        fn supports_word_sync(&self) -> bool {
            self.word_sync
        }

        fn fetch(&self, _query: &TrackQuery) -> Result<Option<LyricsDocument>, LyricsError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(self.result.clone())
        }
    }

    fn line_doc(provider: &str) -> LyricsDocument {
        LyricsDocument {
            provider: provider.to_string(),
            format: LyricFormat::LineSynced,
            lines: vec![LyricLine {
                start_ms: 2_000,
                end_ms: Some(5_000),
                text: "First synced line".to_string(),
                words: Vec::new(),
                roman: None,
                translation: None,
            }],
            offset_ms: 0,
            matched_title: Some("Song".to_string()),
            matched_artist: Some("Artist".to_string()),
            duration_secs: Some(180),
            language: None,
            attribution: None,
        }
    }

    fn word_doc(provider: &str) -> LyricsDocument {
        LyricsDocument {
            provider: provider.to_string(),
            format: LyricFormat::WordSynced,
            lines: vec![LyricLine {
                start_ms: 2_000,
                end_ms: Some(4_000),
                text: "Word synced".to_string(),
                words: vec![LyricWord {
                    start_ms: 2_000,
                    end_ms: 3_000,
                    text: "Word ".to_string(),
                    roman: None,
                }],
                roman: None,
                translation: Some("Lời dịch".to_string()),
            }],
            offset_ms: 0,
            matched_title: Some("Song".to_string()),
            matched_artist: Some("Artist".to_string()),
            duration_secs: Some(180),
            language: None,
            attribution: None,
        }
    }

    #[test]
    fn runs_providers_sequentially_caches_hit_and_persists_offset() {
        let tmp_dir = PathBuf::from("target")
            .join("test-tmp")
            .join("lyrics-service-unit");
        let _ = fs::remove_dir_all(&tmp_dir);

        let first_calls = Arc::new(AtomicUsize::new(0));
        let second_calls = Arc::new(AtomicUsize::new(0));

        let service = LyricsService::new(
            tmp_dir.clone(),
            vec![
                Box::new(CountingProvider {
                    calls: Arc::clone(&first_calls),
                    result: None,
                    tag: "mock-first",
                    unofficial: false,
                    word_sync: false,
                }),
                Box::new(CountingProvider {
                    calls: Arc::clone(&second_calls),
                    result: Some(line_doc("mock-second")),
                    tag: "mock-second",
                    unofficial: false,
                    word_sync: false,
                }),
            ],
        );

        let query = TrackQuery {
            title: "Song (Remastered)".to_string(),
            artist: "Artist".to_string(),
            album: None,
            duration_secs: Some(180),
            track_id: None,
        };

        let fetched = service
            .fetch(&query)
            .expect("first fetch")
            .expect("lyrics present");
        assert_eq!(fetched.provider, "mock-second");
        assert_eq!(first_calls.load(Ordering::SeqCst), 1);
        assert_eq!(second_calls.load(Ordering::SeqCst), 1);

        service.save_offset_ms(&query, 350).expect("save offset");

        let cached = service
            .fetch(&query)
            .expect("second fetch")
            .expect("cached lyrics");
        assert_eq!(cached.offset_ms, 350);
        assert_eq!(first_calls.load(Ordering::SeqCst), 1);
        assert_eq!(second_calls.load(Ordering::SeqCst), 1);

        let _ = fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn skips_unofficial_when_disabled_and_falls_back_through_chain_when_enabled() {
        let tmp_dir = PathBuf::from("target")
            .join("test-tmp")
            .join("lyrics-fallback-chain");
        let _ = fs::remove_dir_all(&tmp_dir);

        let lrclib_calls = Arc::new(AtomicUsize::new(0));
        let qq_calls = Arc::new(AtomicUsize::new(0));
        let netease_calls = Arc::new(AtomicUsize::new(0));
        let ytm_calls = Arc::new(AtomicUsize::new(0));
        let ytm_calls_inner = Arc::clone(&ytm_calls);

        let plain = PlainLyricsProvider::new("ytm", move |_q| {
            ytm_calls_inner.fetch_add(1, Ordering::SeqCst);
            Ok(Some("Static line one\nStatic line two".to_string()))
        });

        let service = LyricsService::with_providers_and_config(
            tmp_dir.clone(),
            vec![
                Box::new(CountingProvider {
                    calls: Arc::clone(&lrclib_calls),
                    result: None,
                    tag: "lrclib",
                    unofficial: false,
                    word_sync: false,
                }),
                Box::new(CountingProvider {
                    calls: Arc::clone(&qq_calls),
                    result: None,
                    tag: "qq_music",
                    unofficial: true,
                    word_sync: true,
                }),
                Box::new(CountingProvider {
                    calls: Arc::clone(&netease_calls),
                    result: Some(word_doc("netease")),
                    tag: "netease",
                    unofficial: true,
                    word_sync: true,
                }),
            ],
            false,
            Some(Box::new(plain)),
        );

        let query = TrackQuery {
            title: "Song".to_string(),
            artist: "Artist".to_string(),
            album: None,
            duration_secs: Some(180),
            track_id: Some("vid1".to_string()),
        };

        // Unofficial disabled: skips QQ/NetEase, falls back from LRCLIB miss to YTM plain lyrics.
        let doc1 = service.fetch(&query).expect("fetch 1").expect("plain hit");
        assert_eq!(doc1.provider, "ytm");
        assert_eq!(doc1.format, LyricFormat::Plain);
        assert_eq!(lrclib_calls.load(Ordering::SeqCst), 1);
        assert_eq!(qq_calls.load(Ordering::SeqCst), 0);
        assert_eq!(netease_calls.load(Ordering::SeqCst), 0);
        assert_eq!(ytm_calls.load(Ordering::SeqCst), 1);

        // Enable unofficial providers: tries QQ (miss) -> moves to NetEase YRC (word-synced hit).
        service.set_unofficial_providers_enabled(true);
        let doc2 = service
            .fetch(&query)
            .expect("fetch 2")
            .expect("netease word hit");
        assert_eq!(doc2.provider, "netease");
        assert_eq!(doc2.format, LyricFormat::WordSynced);
        assert_eq!(doc2.lines[0].translation.as_deref(), Some("Lời dịch"));
        assert_eq!(qq_calls.load(Ordering::SeqCst), 1);
        assert_eq!(netease_calls.load(Ordering::SeqCst), 1);

        let _ = fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn populates_and_caches_transliterations_while_respecting_provider_and_cantonese() {
        let tmp_dir = PathBuf::from("target")
            .join("test-tmp")
            .join("lyrics-translit-cache");
        let _ = fs::remove_dir_all(&tmp_dir);

        let mut canto_doc = LyricsDocument {
            provider: "qq_music".to_string(),
            format: LyricFormat::LineSynced,
            lines: vec![LyricLine {
                start_ms: 1_000,
                end_ms: Some(3_000),
                text: "喜欢你".to_string(),
                words: Vec::new(),
                roman: None,
                translation: None,
            }],
            offset_ms: 0,
            matched_title: None,
            matched_artist: None,
            duration_secs: None,
            language: Some("yue".to_string()),
            attribution: None,
        };
        assert!(!populate_transliterations(&mut canto_doc));
        assert_eq!(canto_doc.lines[0].roman, None);

        let ko_calls = Arc::new(AtomicUsize::new(0));
        let ko_doc = LyricsDocument {
            provider: "netease".to_string(),
            format: LyricFormat::WordSynced,
            lines: vec![
                LyricLine {
                    start_ms: 1_000,
                    end_ms: Some(3_000),
                    text: "음악".to_string(),
                    words: vec![
                        LyricWord {
                            start_ms: 1_000,
                            end_ms: 1_500,
                            text: "음".to_string(),
                            roman: None,
                        },
                        LyricWord {
                            start_ms: 1_500,
                            end_ms: 2_500,
                            text: "악".to_string(),
                            roman: None,
                        },
                    ],
                    roman: None,
                    translation: None,
                },
                LyricLine {
                    start_ms: 4_000,
                    end_ms: Some(6_000),
                    text: "사랑해".to_string(),
                    words: Vec::new(),
                    roman: Some("provider-custom-roman".to_string()),
                    translation: None,
                },
            ],
            offset_ms: 0,
            matched_title: Some("Music".to_string()),
            matched_artist: Some("Tester".to_string()),
            duration_secs: Some(180),
            language: None,
            attribution: None,
        };

        let service = LyricsService::new(
            tmp_dir.clone(),
            vec![Box::new(CountingProvider {
                calls: Arc::clone(&ko_calls),
                result: Some(ko_doc),
                tag: "netease",
                unofficial: false,
                word_sync: true,
            })],
        );

        let query = TrackQuery {
            title: "Music".to_string(),
            artist: "Tester".to_string(),
            album: None,
            duration_secs: Some(180),
            track_id: None,
        };

        let first = service.fetch(&query).expect("fetch 1").expect("doc 1");
        assert_eq!(first.lines[0].roman.as_deref(), Some("eumak"));
        assert_eq!(first.lines[0].words[0].roman.as_deref(), Some("eu"));
        assert_eq!(first.lines[0].words[1].roman.as_deref(), Some("mak"));
        assert_eq!(
            first.lines[1].roman.as_deref(),
            Some("provider-custom-roman")
        );

        // Cached copy must preserve computed transliterations with zero extra provider calls.
        let cached = service.fetch(&query).expect("fetch 2").expect("doc 2");
        assert_eq!(cached.lines[0].roman.as_deref(), Some("eumak"));
        assert_eq!(cached.lines[0].words[1].roman.as_deref(), Some("mak"));
        assert_eq!(ko_calls.load(Ordering::SeqCst), 1);

        let _ = fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn prefers_unison_word_synced_over_lrclib_and_falls_back_when_missing() {
        let tmp_dir = PathBuf::from("target")
            .join("test-tmp")
            .join("lyrics-unison-priority");
        let _ = fs::remove_dir_all(&tmp_dir);

        let unison_calls = Arc::new(AtomicUsize::new(0));
        let lrclib_calls = Arc::new(AtomicUsize::new(0));

        let service_hit = LyricsService::new(
            tmp_dir.join("hit"),
            vec![
                Box::new(CountingProvider {
                    calls: Arc::clone(&unison_calls),
                    result: Some(word_doc("unison")),
                    tag: "unison",
                    unofficial: false,
                    word_sync: true,
                }),
                Box::new(CountingProvider {
                    calls: Arc::clone(&lrclib_calls),
                    result: Some(line_doc("lrclib")),
                    tag: "lrclib",
                    unofficial: false,
                    word_sync: false,
                }),
            ],
        );

        let query = TrackQuery {
            title: "Song".to_string(),
            artist: "Artist".to_string(),
            album: None,
            duration_secs: Some(180),
            track_id: Some("Ugr4KKK_SqY".to_string()),
        };

        let first = service_hit
            .fetch(&query)
            .expect("unison priority fetch")
            .expect("unison hit");
        assert_eq!(first.provider, "unison");
        assert_eq!(first.format, LyricFormat::WordSynced);
        assert_eq!(unison_calls.load(Ordering::SeqCst), 1);
        assert_eq!(lrclib_calls.load(Ordering::SeqCst), 0);

        let unison_miss_calls = Arc::new(AtomicUsize::new(0));
        let lrclib_fb_calls = Arc::new(AtomicUsize::new(0));
        let service_miss = LyricsService::new(
            tmp_dir.join("miss"),
            vec![
                Box::new(CountingProvider {
                    calls: Arc::clone(&unison_miss_calls),
                    result: None,
                    tag: "unison",
                    unofficial: false,
                    word_sync: true,
                }),
                Box::new(CountingProvider {
                    calls: Arc::clone(&lrclib_fb_calls),
                    result: Some(line_doc("lrclib")),
                    tag: "lrclib",
                    unofficial: false,
                    word_sync: false,
                }),
            ],
        );

        let second = service_miss
            .fetch(&query)
            .expect("lrclib fallback fetch")
            .expect("lrclib hit");
        assert_eq!(second.provider, "lrclib");
        assert_eq!(unison_miss_calls.load(Ordering::SeqCst), 1);
        assert_eq!(lrclib_fb_calls.load(Ordering::SeqCst), 1);

        let _ = fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn fetch_from_provider_targets_selected_source() {
        let tmp_dir =
            std::env::temp_dir().join(format!("yourust_select_svc_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp_dir);

        let unison_calls = Arc::new(AtomicUsize::new(0));
        let lrclib_calls = Arc::new(AtomicUsize::new(0));
        let service = LyricsService::with_providers_and_config(
            tmp_dir.clone(),
            vec![
                Box::new(CountingProvider {
                    calls: Arc::clone(&unison_calls),
                    result: Some(word_doc("unison")),
                    tag: "unison",
                    unofficial: false,
                    word_sync: true,
                }),
                Box::new(CountingProvider {
                    calls: Arc::clone(&lrclib_calls),
                    result: Some(line_doc("lrclib")),
                    tag: "lrclib",
                    unofficial: false,
                    word_sync: false,
                }),
            ],
            false,
            None,
        );

        let query = TrackQuery {
            title: "Song".to_string(),
            artist: "Artist".to_string(),
            album: None,
            duration_secs: Some(180),
            track_id: Some("J7p4bzqLvCw".to_string()),
        };

        // Explicit LRCLIB query bypasses Unison directly.
        let direct = service
            .fetch_from_provider(&query, "lrclib")
            .expect("explicit lrclib fetch")
            .expect("lrclib result");
        assert_eq!(direct.provider, "lrclib");
        assert_eq!(lrclib_calls.load(Ordering::SeqCst), 1);
        assert_eq!(unison_calls.load(Ordering::SeqCst), 0);

        let _ = fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn fetch_ordered_respects_custom_priority_and_memoizes_multi_format_provider() {
        let tmp_dir =
            std::env::temp_dir().join(format!("yourust_ordered_svc_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp_dir);

        let custom_calls = Arc::new(AtomicUsize::new(0));
        let better_calls = Arc::new(AtomicUsize::new(0));
        let shared_custom = Arc::new(RwLock::new(CustomLrcConfig {
            name: "My Custom".to_string(),
            url_template: "https://lyrics.example.com/{title}".to_string(),
            headers: std::collections::BTreeMap::new(),
        }));

        // First run: custom misses, betterlyrics returns LineSynced and must only be called once
        // even though steps asks for WordSynced first and LineSynced second.
        let service_miss = LyricsService::with_providers_and_custom(
            tmp_dir.clone(),
            vec![
                Box::new(CountingProvider {
                    calls: Arc::clone(&custom_calls),
                    result: None,
                    tag: "custom",
                    unofficial: false,
                    word_sync: false,
                }),
                Box::new(CountingProvider {
                    calls: Arc::clone(&better_calls),
                    result: Some(line_doc("betterlyrics")),
                    tag: "betterlyrics",
                    unofficial: false,
                    word_sync: true,
                }),
            ],
            false,
            None,
            Arc::clone(&shared_custom),
        );

        let query = TrackQuery {
            title: "Ordered Track".to_string(),
            artist: "Tester".to_string(),
            album: None,
            duration_secs: Some(180),
            track_id: Some("ord1".to_string()),
        };
        let steps = [
            ("custom", None),
            ("betterlyrics", Some(LyricFormat::WordSynced)),
            ("betterlyrics", Some(LyricFormat::LineSynced)),
        ];

        let doc = service_miss
            .fetch_ordered(&query, &steps)
            .expect("fetch ordered")
            .expect("doc present");
        assert_eq!(doc.provider, "betterlyrics");
        assert_eq!(custom_calls.load(Ordering::SeqCst), 1);
        assert_eq!(better_calls.load(Ordering::SeqCst), 1);

        // Second run: configured custom source now returns a hit and must override the cached
        // lower-priority `betterlyrics` entry.
        let custom_hit_calls = Arc::new(AtomicUsize::new(0));
        let better_skip_calls = Arc::new(AtomicUsize::new(0));
        let service_hit = LyricsService::with_providers_and_custom(
            tmp_dir.clone(),
            vec![
                Box::new(CountingProvider {
                    calls: Arc::clone(&custom_hit_calls),
                    result: Some(line_doc("custom")),
                    tag: "custom",
                    unofficial: false,
                    word_sync: false,
                }),
                Box::new(CountingProvider {
                    calls: Arc::clone(&better_skip_calls),
                    result: Some(line_doc("betterlyrics")),
                    tag: "betterlyrics",
                    unofficial: false,
                    word_sync: true,
                }),
            ],
            false,
            None,
            shared_custom,
        );

        let doc2 = service_hit
            .fetch_ordered(&query, &steps)
            .expect("fetch ordered custom override")
            .expect("custom doc");
        assert_eq!(doc2.provider, "custom");
        assert_eq!(custom_hit_calls.load(Ordering::SeqCst), 1);
        assert_eq!(better_skip_calls.load(Ordering::SeqCst), 0);

        let _ = fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn fetch_from_provider_cached_and_fetch_set_ordered_preserve_multiple_sources() {
        let tmp_dir =
            std::env::temp_dir().join(format!("yourust_set_ordered_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp_dir);

        let lrclib_calls = Arc::new(AtomicUsize::new(0));
        let netease_calls = Arc::new(AtomicUsize::new(0));
        let service = LyricsService::new(
            tmp_dir.clone(),
            vec![
                Box::new(CountingProvider {
                    calls: Arc::clone(&lrclib_calls),
                    result: Some(line_doc("lrclib")),
                    tag: "lrclib",
                    unofficial: false,
                    word_sync: false,
                }),
                Box::new(CountingProvider {
                    calls: Arc::clone(&netease_calls),
                    result: Some(word_doc("netease")),
                    tag: "netease",
                    unofficial: true,
                    word_sync: true,
                }),
            ],
        );

        let query = TrackQuery {
            title: "Multi Source".to_string(),
            artist: "Tester".to_string(),
            album: None,
            duration_secs: Some(180),
            track_id: Some("ms1".to_string()),
        };
        let steps = [("lrclib", Some(LyricFormat::LineSynced))];

        // Initial auto-fetch loads only enabled LRCLIB.
        let initial = service
            .fetch_set_ordered(&query, &steps, None)
            .expect("initial set");
        assert_eq!(initial.len(), 1);
        assert_eq!(initial[0].provider, "lrclib");
        assert_eq!(lrclib_calls.load(Ordering::SeqCst), 1);
        assert_eq!(netease_calls.load(Ordering::SeqCst), 0);

        // User fetches NetEase on-demand in Now Playing: cached separately without losing LRCLIB.
        let on_demand = service
            .fetch_from_provider_cached(&query, "netease")
            .expect("netease fetch")
            .expect("netease doc");
        assert_eq!(on_demand.provider, "netease");
        assert_eq!(netease_calls.load(Ordering::SeqCst), 1);

        // Subsequent load returns both cached sources with zero additional HTTP calls.
        let both = service
            .fetch_set_ordered(&query, &steps, Some("netease"))
            .expect("both cached");
        assert_eq!(both.len(), 2);
        assert!(both.iter().any(|d| d.provider == "lrclib"));
        assert!(both.iter().any(|d| d.provider == "netease"));
        assert_eq!(lrclib_calls.load(Ordering::SeqCst), 1);
        assert_eq!(netease_calls.load(Ordering::SeqCst), 1);

        let _ = fs::remove_dir_all(&tmp_dir);
    }
}
