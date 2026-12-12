//! RivaTuner Statistics Server hook opt-out stub.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

static ACTIVE: AtomicBool = AtomicBool::new(false);

pub fn load(_data_dir: &Path) -> bool {
    false
}

pub fn save(_data_dir: &Path, disabled: bool) -> std::io::Result<()> {
    ACTIVE.store(disabled, Ordering::Relaxed);
    Ok(())
}

pub fn init(_data_dir: &Path) {}

pub fn active() -> bool {
    ACTIVE.load(Ordering::Relaxed)
}
