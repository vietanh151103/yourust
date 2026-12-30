//! macOS menu bar / Dock reopen stub.

pub enum Cmd {
    Settings,
    Close,
    Reopen,
    Quit,
}

pub fn take() -> Vec<Cmd> {
    Vec::new()
}

pub fn install(_wake: impl Fn() + Send + Sync + 'static) {}
