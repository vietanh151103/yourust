//! Audio playback module skeleton for YouRust.
//!
//! The `libmpv2` dedicated-thread wrapper, queue, and playback event channel are scheduled for T2.

/// High-level playback state exposed to the UI and platform integrations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PlaybackState {
    #[default]
    Stopped,
    Playing,
    Paused,
    Buffering,
}
