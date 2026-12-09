//! Optional unofficial word-synced providers (QQ, NetEase, Kugou) and plain fallback provider.

pub mod kugou;
pub mod netease;
pub mod plain;
pub mod qq;

pub use kugou::KugouProvider;
pub use netease::NeteaseProvider;
pub use plain::PlainLyricsProvider;
pub use qq::QqMusicProvider;
