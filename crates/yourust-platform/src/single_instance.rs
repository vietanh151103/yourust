//! Single-instance guard based on a session-local named mutex.

use crate::system::{PLATFORM_WINDOW_CLASS, WM_APP_SHOW_INSTANCE};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, LPARAM, WPARAM,
};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, PostMessageW};

const MUTEX_NAME: &str = "Local\\YouRust.SingleInstance";

/// Holds the named mutex for the lifetime of the primary instance.
#[derive(Debug)]
pub struct SingleInstanceGuard {
    handle: HANDLE,
}

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        // SAFETY: closes the mutex handle owned by this guard exactly once.
        unsafe {
            let _ = CloseHandle(self.handle);
        }
    }
}

/// Outcome of trying to become the only running YouRust instance.
#[derive(Debug)]
pub enum InstanceStatus {
    /// This process is the primary instance; keep the guard alive until exit.
    Primary(SingleInstanceGuard),
    /// Another instance is running; `signaled` tells whether it was asked to show itself.
    AlreadyRunning { signaled: bool },
}

/// Acquires the single-instance mutex, or signals the running instance to show its window.
///
/// If the mutex cannot be created at all, the app runs normally (returns `Primary` is impossible
/// without a handle, so `AlreadyRunning { signaled: false }` is never returned for that case).
pub fn acquire_single_instance() -> Option<InstanceStatus> {
    let name: Vec<u16> = MUTEX_NAME.encode_utf16().chain(Some(0)).collect();
    // SAFETY: valid null-terminated name; the handle is owned by the returned guard.
    let handle = unsafe { CreateMutexW(None, false, PCWSTR(name.as_ptr())) }.ok()?;
    // SAFETY: reads the thread-local last-error value set by CreateMutexW.
    let already_exists = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    if !already_exists {
        return Some(InstanceStatus::Primary(SingleInstanceGuard { handle }));
    }
    // SAFETY: closing our duplicate handle to the existing mutex.
    unsafe {
        let _ = CloseHandle(handle);
    }
    Some(InstanceStatus::AlreadyRunning {
        signaled: signal_running_instance(),
    })
}

fn signal_running_instance() -> bool {
    let class: Vec<u16> = PLATFORM_WINDOW_CLASS
        .encode_utf16()
        .chain(Some(0))
        .collect();
    // SAFETY: valid class string; posting a private message to the other instance's window.
    unsafe {
        match FindWindowW(PCWSTR(class.as_ptr()), PCWSTR::null()) {
            Ok(hwnd) if !hwnd.is_invalid() => {
                PostMessageW(hwnd, WM_APP_SHOW_INSTANCE, WPARAM(0), LPARAM(0)).is_ok()
            }
            _ => false,
        }
    }
}
