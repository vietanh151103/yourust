//! Giving memory back while the window stays hidden (minimized or in the tray).

use std::time::Duration;

/// How long the window stays hidden before memory is given back: long enough that a quick
/// minimize and restore never pays for reloading covers.
pub const AFTER: Duration = Duration::from_secs(15);

/// Ask the OS to page out what the process isn't using now. Only the working set shrinks:
/// nothing is freed, and what's used again comes back from memory (the standby list), not
/// the disk, unless the PC runs short.
pub fn working_set() {
    #[cfg(windows)]
    {
        use windows::Win32::System::{
            Memory::{SETPROCESSWORKINGSETSIZEEX_FLAGS, SetProcessWorkingSetSizeEx},
            Threading::GetCurrentProcess,
        };
        // (SIZE_T)-1 for both: "removes as many pages as possible from the working set".
        if let Err(e) = unsafe {
            SetProcessWorkingSetSizeEx(
                GetCurrentProcess(),
                usize::MAX,
                usize::MAX,
                SETPROCESSWORKINGSETSIZEEX_FLAGS(0),
            )
        } {
            log::debug!("trimming the working set: {e}");
        }
    }
}

/// Releases one-time startup and shader-compilation pages from the working set once ~5s after launch.
pub fn maybe_trim_after_startup(ctx: &egui::Context, now_secs: f64) {
    use std::sync::atomic::{AtomicBool, Ordering};
    static TRIMMED_STARTUP: AtomicBool = AtomicBool::new(false);
    static SCHEDULED: AtomicBool = AtomicBool::new(false);

    if TRIMMED_STARTUP.load(Ordering::Relaxed) {
        return;
    }
    if now_secs >= 5.0 {
        if !TRIMMED_STARTUP.swap(true, Ordering::Relaxed) {
            working_set();
        }
    } else if !SCHEDULED.swap(true, Ordering::Relaxed) {
        ctx.request_repaint_after(Duration::from_secs_f64((5.05 - now_secs).max(0.1)));
    }
}
