//! WebSocket remote-control stub.

use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum RepeatMode {
    Off,
    All,
    One,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Snapshot {
    pub title: String,
    pub artist: String,
    pub album: Option<String>,
    pub cover_url: Option<String>,
    pub playing: bool,
    pub liked: bool,
    pub disliked: bool,
    pub repeat: RepeatMode,
    pub shuffle: bool,
    pub volume: f32,
    pub position: u64,
    pub duration: u64,
}

impl Default for RepeatMode {
    fn default() -> Self {
        Self::Off
    }
}

#[derive(Debug, PartialEq)]
pub enum Cmd {
    Toggle,
    Next,
    Prev,
    VolumeUp,
    VolumeDown,
    SetVolume(f32),
    Like(Option<bool>),
    Dislike(Option<bool>),
    Shuffle,
    Repeat(Option<RepeatMode>),
}

#[derive(Default)]
pub struct Remote;

impl Remote {
    pub fn new() -> Self {
        Self
    }

    pub fn is_running(&self) -> bool {
        false
    }

    pub fn start(&mut self, _wake: impl Fn() + Send + Sync + 'static) {}

    pub fn stop(&mut self) {}

    pub fn drain(&self) -> Vec<Cmd> {
        Vec::new()
    }

    pub fn publish(&self, _snap: Snapshot) {}
}
