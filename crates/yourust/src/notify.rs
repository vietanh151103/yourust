//! Desktop song notification stub.

use std::path::PathBuf;

pub const SUPPORTED: bool = false;

pub fn available() -> bool {
    false
}

pub fn look_up() {}

#[derive(Clone, Default)]
pub struct Song {
    pub title: String,
    pub artist: String,
    pub cover: Option<PathBuf>,
}

#[derive(Clone)]
pub struct Notifier;

impl Notifier {
    pub fn spawn() -> Option<Self> {
        None
    }

    pub fn expect(&self, _generation: u64) {}

    pub fn show(&self, _generation: u64, _song: Song) {}
}
