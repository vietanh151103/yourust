//! Non-Windows stand-in for the system integration API (no-op, keeps the UI portable).

use std::sync::mpsc::Sender;

/// Events emitted by system integrations (never produced on this platform).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SystemEvent {
    TogglePlayPause,
    Play,
    Pause,
    Next,
    Previous,
    ShowWindow,
    ToggleMiniPlayer,
    Quit,
}

/// Which integrations to enable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SystemIntegrationConfig {
    pub smtc: bool,
    pub tray: bool,
    pub global_hotkeys: bool,
}

/// Playback status mirrored to the OS media overlay.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaStatus {
    Playing,
    Paused,
    Stopped,
}

/// Track metadata mirrored to the OS media overlay.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MediaMetadata {
    pub title: String,
    pub artist: String,
    pub album: Option<String>,
    pub thumbnail_url: Option<String>,
}

/// Result of starting each integration.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SystemIntegrationStatus {
    pub smtc_active: bool,
    pub tray_active: bool,
    pub hotkeys_registered: Vec<String>,
    pub errors: Vec<String>,
}

/// Unsupported on this platform.
#[derive(Debug)]
pub struct SystemIntegration {
    status: SystemIntegrationStatus,
}

impl SystemIntegration {
    /// Always fails: system integration is Windows-only.
    pub fn start(
        _config: SystemIntegrationConfig,
        _event_tx: Sender<SystemEvent>,
    ) -> Result<Self, String> {
        Err("system integration is only supported on Windows".to_string())
    }

    /// Returns the (empty) status.
    pub fn status(&self) -> &SystemIntegrationStatus {
        &self.status
    }

    /// Always `false`.
    pub fn tray_active(&self) -> bool {
        false
    }

    /// No-op.
    pub fn update_metadata(&self, _metadata: MediaMetadata) {}

    /// No-op.
    pub fn update_status(&self, _status: MediaStatus) {}

    /// No-op.
    pub fn shutdown(&mut self) {}
}
