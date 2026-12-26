//! Optional unofficial word-synced providers (QQ, NetEase, Kugou), custom HTTP provider, and plain fallback.

pub mod custom;
pub mod kugou;
pub mod netease;
pub mod plain;
pub mod qq;

pub use custom::{parse_custom_payload, CustomLrcConfig, CustomLrcProvider};
pub use kugou::KugouProvider;
pub use netease::NeteaseProvider;
pub use plain::PlainLyricsProvider;
pub use qq::QqMusicProvider;
