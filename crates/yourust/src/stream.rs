//! Minimal stream failure markers referenced by audio/backend boundaries.

use std::sync::atomic::AtomicBool;

pub static LIVE: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Debug)]
pub struct DownloadFailure {
    pub reason: String,
    pub offer_backup: bool,
}

impl std::fmt::Display for DownloadFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.reason)
    }
}

pub fn init_dev_hooks() {}
