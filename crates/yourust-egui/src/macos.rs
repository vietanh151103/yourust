//! macOS menu bar / Dock reopen stub.

pub enum Cmd {
    OpenSettings,
    HideWindow,
    ShowWindow,
}

pub fn take() -> Vec<Cmd> {
    Vec::new()
}

pub fn install(_wake: fn()) {}
