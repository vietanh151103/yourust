//! Dock icon stub (macOS only).

use std::path::Path;

pub fn set(_icon: &egui::IconData) {}

pub fn set_bundle(_icon: Option<&egui::IconData>, _bundle: &Path) -> bool {
    false
}
