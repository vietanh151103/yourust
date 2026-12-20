//! Keep-awake manager backed by Win32 `SetThreadExecutionState` on a dedicated idle thread.

use std::thread;

use crossbeam_channel::{Sender, bounded};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Keep {
    #[default]
    Never,
    Playing,
    Video,
}

impl Keep {
    pub const ALL: [Self; 3] = [Self::Never, Self::Playing, Self::Video];

    pub fn of(playing: bool, video: bool, keep_screen_on: bool) -> Self {
        if video {
            Self::Video
        } else if playing && keep_screen_on {
            Self::Playing
        } else {
            Self::Never
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Never => "Off",
            Self::Playing => "Playing",
            Self::Video => "Video",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::Never => "off",
            Self::Playing => "playing",
            Self::Video => "video",
        }
    }

    pub fn from_key(k: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|v| v.key() == k)
            .unwrap_or_default()
    }
}

#[cfg(windows)]
pub(crate) fn execution_flags(keep: Keep) -> u32 {
    use windows::Win32::System::Power::{ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED};
    match keep {
        Keep::Never => ES_CONTINUOUS.0,
        Keep::Playing | Keep::Video => (ES_CONTINUOUS | ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED).0,
    }
}

#[cfg(not(windows))]
pub(crate) fn execution_flags(keep: Keep) -> u32 {
    match keep {
        Keep::Never => 0,
        Keep::Playing | Keep::Video => 1,
    }
}

#[cfg(windows)]
fn apply_keep(keep: Keep) {
    use windows::Win32::System::Power::{EXECUTION_STATE, SetThreadExecutionState};
    let flags = EXECUTION_STATE(execution_flags(keep));
    let prev = unsafe { SetThreadExecutionState(flags) };
    if prev.0 == 0 {
        log::warn!("SetThreadExecutionState({keep:?}) failed");
    } else {
        log::debug!("keep-awake state updated: {keep:?} (flags=0x{:x})", flags.0);
    }
}

#[cfg(not(windows))]
fn apply_keep(_keep: Keep) {}

/// Manages system/display sleep inhibition on its own OS thread because
/// `SetThreadExecutionState` is scoped to the calling thread.
pub struct Awake {
    tx: Option<Sender<Keep>>,
    last: Keep,
    thread: Option<thread::JoinHandle<()>>,
}

impl Awake {
    pub fn spawn() -> Option<Self> {
        let (tx, rx) = bounded::<Keep>(4);
        let handle = thread::Builder::new()
            .name("yourust-awake".to_owned())
            .spawn(move || {
                let mut current = Keep::Never;
                while let Ok(want) = rx.recv() {
                    if want != current {
                        apply_keep(want);
                        current = want;
                    }
                }
                // Always restore normal display/system sleep policy when exiting.
                if current != Keep::Never {
                    apply_keep(Keep::Never);
                }
            })
            .map_err(|err| {
                log::warn!("failed to spawn keep-awake thread: {err}");
                err
            })
            .ok()?;

        Some(Self {
            tx: Some(tx),
            last: Keep::Never,
            thread: Some(handle),
        })
    }

    pub fn set(&mut self, want: Keep) {
        if want == self.last {
            return;
        }
        self.last = want;
        if let Some(tx) = &self.tx {
            let _ = tx.try_send(want);
        }
    }
}

impl Drop for Awake {
    fn drop(&mut self) {
        drop(self.tx.take());
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keep_of_prioritizes_video_then_playing_with_setting() {
        assert_eq!(Keep::of(false, false, false), Keep::Never);
        assert_eq!(Keep::of(false, false, true), Keep::Never);
        assert_eq!(Keep::of(true, false, false), Keep::Never);
        assert_eq!(Keep::of(true, false, true), Keep::Playing);
        assert_eq!(Keep::of(false, true, false), Keep::Video);
        assert_eq!(Keep::of(true, true, false), Keep::Video);
    }

    #[test]
    fn keep_key_roundtrip() {
        for mode in Keep::ALL {
            assert_eq!(Keep::from_key(mode.key()), mode);
        }
        assert_eq!(Keep::from_key("unknown"), Keep::Never);
    }

    #[test]
    fn execution_flags_match_expected_win32_bits() {
        #[cfg(windows)]
        {
            use windows::Win32::System::Power::{
                ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED,
            };
            assert_eq!(execution_flags(Keep::Never), ES_CONTINUOUS.0);
            let active = (ES_CONTINUOUS | ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED).0;
            assert_eq!(execution_flags(Keep::Playing), active);
            assert_eq!(execution_flags(Keep::Video), active);
        }
        #[cfg(not(windows))]
        {
            assert_eq!(execution_flags(Keep::Never), 0);
            assert_eq!(execution_flags(Keep::Playing), 1);
            assert_eq!(execution_flags(Keep::Video), 1);
        }
    }
}
