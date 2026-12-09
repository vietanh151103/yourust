//! Untimed plain-text lyrics fallback provider (e.g. YouTube Music lyrics tab).

use crate::lrc::parse_plain_lyrics;
use crate::model::{LyricsDocument, LyricsError, LyricsProvider, TrackQuery};

type PlainLookupFn = Box<dyn Fn(&TrackQuery) -> Result<Option<String>, LyricsError> + Send + Sync>;

/// Fallback provider wrapping a lookup callback that supplies plain untimed lyrics.
pub struct PlainLyricsProvider {
    provider_name: &'static str,
    fetcher: PlainLookupFn,
}

impl PlainLyricsProvider {
    /// Creates a plain-lyrics fallback provider labeled `provider_name`.
    pub fn new(
        provider_name: &'static str,
        fetcher: impl Fn(&TrackQuery) -> Result<Option<String>, LyricsError> + Send + Sync + 'static,
    ) -> Self {
        Self {
            provider_name,
            fetcher: Box::new(fetcher),
        }
    }
}

impl LyricsProvider for PlainLyricsProvider {
    fn name(&self) -> &'static str {
        self.provider_name
    }

    fn fetch(&self, query: &TrackQuery) -> Result<Option<LyricsDocument>, LyricsError> {
        let Some(raw) = (self.fetcher)(query)? else {
            return Ok(None);
        };
        let Some(mut doc) = parse_plain_lyrics(&raw, self.provider_name) else {
            return Ok(None);
        };
        doc.duration_secs = query.duration_secs;
        Ok(Some(doc))
    }
}
