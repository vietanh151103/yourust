//! App auto-update stub (YouRust uses external release packaging).

use std::path::{Path, PathBuf};

pub const RELEASES: &str = "https://github.com/vietanh151103/yourust/releases";

#[derive(Clone, PartialEq, Eq)]
pub enum State {
    Idle,
    Checking,
    UpToDate,
    Downloading { version: String, percent: u8 },
    Ready { version: String, installer: PathBuf },
    Available { version: String, url: String },
    RateLimited { until: std::time::Instant },
    Failed(String),
}

#[derive(Clone)]
pub struct Updater;

impl Updater {
    pub fn new(
        _data_dir: &Path,
        _nightly: bool,
        _wake: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        Self
    }

    pub fn set_nightly(&self, _nightly: bool) {}

    pub fn state(&self) -> State {
        State::Idle
    }

    pub fn notes(&self, _version: &str) -> Option<String> {
        None
    }

    pub fn downloads(&self) -> Option<u64> {
        None
    }

    pub fn check(&self) {}

    pub fn install(&self, _relaunch: bool) {}
}

pub fn build_version() -> String {
    env!("CARGO_PKG_VERSION").to_owned()
}

pub fn current_version() -> String {
    build_version()
}

pub fn launch_nightly(
    _saved: Option<&str>,
    _last_version: Option<&str>,
    _current_version: &str,
    _flatpak: bool,
) -> bool {
    false
}

pub fn installed() -> bool {
    false
}

pub fn flatpak() -> bool {
    false
}

pub fn packaged() -> bool {
    false
}

pub fn package_step() -> &'static str {
    ""
}

pub fn other_copy() -> Option<(&'static str, &'static str)> {
    None
}

pub fn portable_dir() -> Option<PathBuf> {
    None
}

pub fn start_after_exit(_exe: &Path) -> bool {
    false
}

pub fn newer(_a: &str, _b: &str) -> bool {
    false
}
