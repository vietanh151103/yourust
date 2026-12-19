//! RivaTuner Statistics Server (RTSS) overlay hook opt-out on Windows.
//!
//! When enabled in Settings › Advanced, `init()` runs before window/graphics creation to:
//! 1. Set Vulkan implicit-layer opt-out environment variables (`DISABLE_RTSS_LAYER`, `RTSS_DISABLE`).
//! 2. Apply `ProcessExtensionPointDisablePolicy` to block global hook / AppInit DLL injection
//!    (`RTSSHooks64.dll`) into this process.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

const FILE_NAME: &str = "disable_rtss";
static ACTIVE: AtomicBool = AtomicBool::new(false);

fn file_path(data_dir: &Path) -> PathBuf {
    data_dir.join(FILE_NAME)
}

pub fn load(data_dir: &Path) -> bool {
    std::fs::read_to_string(file_path(data_dir))
        .ok()
        .is_some_and(|raw| matches!(raw.trim(), "1" | "true"))
}

/// Persists the RTSS opt-out preference for the next launch.
/// Does not update [`active`] so Settings can show a restart notice until relaunch.
pub fn save(data_dir: &Path, disabled: bool) -> std::io::Result<()> {
    let path = file_path(data_dir);
    if disabled {
        std::fs::create_dir_all(data_dir)?;
        std::fs::write(path, "1")
    } else {
        match std::fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(err),
        }
    }
}

pub fn init(data_dir: &Path) {
    let on = load(data_dir);
    ACTIVE.store(on, Ordering::Relaxed);
    if !on {
        return;
    }

    #[cfg(windows)]
    {
        use windows::Win32::System::Threading::{
            ProcessExtensionPointDisablePolicy, SetProcessMitigationPolicy,
        };

        // Called during early single-threaded startup before creating the graphics context.
        unsafe {
            std::env::set_var("DISABLE_RTSS_LAYER", "1");
            std::env::set_var("RTSS_DISABLE", "1");
        }

        let flags: u32 = 1; // PROCESS_MITIGATION_EXTENSION_POINT_DISABLE_POLICY.DisableExtensionPoints
        match unsafe {
            SetProcessMitigationPolicy(
                ProcessExtensionPointDisablePolicy,
                (&raw const flags).cast(),
                std::mem::size_of::<u32>(),
            )
        } {
            Ok(()) => {
                log::info!(
                    "rtss: overlay hook opt-out enabled (ProcessExtensionPointDisablePolicy + Vulkan layer env)"
                );
            }
            Err(err) => {
                log::warn!(
                    "rtss: ProcessExtensionPointDisablePolicy unavailable ({err}); Vulkan layer opt-out env still set"
                );
            }
        }
    }
}

pub fn active() -> bool {
    ACTIVE.load(Ordering::Relaxed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn save_and_load_roundtrip_without_mutating_active() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("target")
            .join(format!("test-rtss-{unique}"));
        std::fs::create_dir_all(&dir).expect("create temp dir");

        let before = active();
        assert!(!load(&dir));

        save(&dir, true).expect("save true");
        assert!(load(&dir));
        assert_eq!(active(), before);

        save(&dir, false).expect("save false");
        assert!(!load(&dir));
        assert_eq!(active(), before);

        // Removing again when already absent stays Ok.
        save(&dir, false).expect("save false idempotent");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
