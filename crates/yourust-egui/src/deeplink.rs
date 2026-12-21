//! Single-instance wake and deep-link IPC over a per-user Windows named pipe.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::link::Link;

static PENDING: Mutex<Vec<Link>> = Mutex::new(Vec::new());
static SHOW: AtomicBool = AtomicBool::new(false);

#[cfg_attr(not(any(windows, test)), allow(dead_code))]
const MAX_MSG: usize = 2048;
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
const SHOW_MSG: &str = "show";
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
const HERE_MSG: &str = "here";
const RELAUNCH_FLAG: &str = "--relaunch";
const EXIT_AFTER_FLAG: &str = "--exit-after";

fn message(link: &Link, word: &str) -> String {
    match link {
        Link::Jam { code, endpoint } => {
            crate::jam::share_link_with_relay(code, endpoint.as_deref())
        }
        _ => word.to_owned(),
    }
}

pub fn from_args() -> Option<(Link, String)> {
    let mut args = std::env::args_os().skip(1);
    while let Some(arg) = args.next() {
        if arg == EXIT_AFTER_FLAG {
            let _ = args.next();
            continue;
        }
        let text = arg.to_string_lossy();
        for word in text.split_whitespace() {
            if let Some(link) = crate::link::parse(word) {
                let msg = message(&link, word);
                return Some((link, msg));
            }
        }
    }
    None
}

pub fn push(link: Link) {
    PENDING.lock().unwrap_or_else(|e| e.into_inner()).push(link);
}

pub fn take() -> Vec<Link> {
    std::mem::take(&mut *PENDING.lock().unwrap_or_else(|e| e.into_inner()))
}

pub fn take_show() -> bool {
    SHOW.swap(false, Ordering::Relaxed)
}

/// Forward a plain launch to an already-running instance so clicking the shortcut or exe
/// brings the window back from the system tray without starting a second Google session.
pub fn forward_show() -> bool {
    if std::env::args_os().any(|a| a == RELAUNCH_FLAG || a == EXIT_AFTER_FLAG) {
        return false;
    }
    #[cfg(windows)]
    unsafe {
        use windows::Win32::UI::WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow};
        let _ = AllowSetForegroundWindow(ASFW_ANY);
    }
    forward_to_running(if crate::autostart::launched() {
        HERE_MSG
    } else {
        SHOW_MSG
    })
}

#[cfg_attr(not(any(windows, test)), allow(dead_code))]
fn pipe_name() -> String {
    let user: String = std::env::var("USERNAME")
        .unwrap_or_default()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    format!(r"\\.\pipe\yourust-ipc-{user}{}", profile_suffix())
}

#[cfg_attr(not(any(windows, test)), allow(dead_code))]
fn profile_suffix() -> String {
    match std::env::var_os("YTM_DATA_DIR") {
        Some(dir) => {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            dir.hash(&mut h);
            format!("-{:016x}", h.finish())
        }
        None => String::new(),
    }
}

#[cfg(windows)]
pub use win::{forward_to_running, listen};

#[cfg(not(windows))]
pub fn forward_to_running(_msg: &str) -> bool {
    false
}

#[cfg(not(windows))]
pub fn listen(_wake: impl Fn() + Send + 'static) {}

#[cfg(windows)]
mod win {
    use std::io::Write;

    use windows::Win32::Foundation::{CloseHandle, ERROR_PIPE_CONNECTED, HANDLE};
    use windows::Win32::Storage::FileSystem::{
        FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_INBOUND, ReadFile,
    };
    use windows::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE,
        PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
    };
    use windows::core::HSTRING;

    use super::{HERE_MSG, MAX_MSG, SHOW, SHOW_MSG, pipe_name, push};

    pub(super) fn forward_to_pipe(name: &str, msg: &str) -> bool {
        for _ in 0..20 {
            match std::fs::OpenOptions::new().write(true).open(name) {
                Ok(mut pipe) => {
                    return pipe
                        .write_all(format!("{msg}\n").as_bytes())
                        .and_then(|()| pipe.flush())
                        .is_ok();
                }
                // ERROR_PIPE_BUSY: another client is mid-handoff.
                Err(e) if e.raw_os_error() == Some(231) => {
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
                Err(_) => return false,
            }
        }
        false
    }

    pub fn forward_to_running(msg: &str) -> bool {
        forward_to_pipe(&pipe_name(), msg)
    }

    pub(super) struct Pipe(HANDLE);
    // SAFETY: a Win32 pipe handle can be moved to the listener thread.
    unsafe impl Send for Pipe {}
    impl Drop for Pipe {
        fn drop(&mut self) {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }

    pub(super) fn create_pipe(name: &str) -> Option<Pipe> {
        let handle = unsafe {
            CreateNamedPipeW(
                &HSTRING::from(name),
                PIPE_ACCESS_INBOUND | FILE_FLAG_FIRST_PIPE_INSTANCE,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                0,
                512,
                0,
                None,
            )
        };
        if handle.is_invalid() {
            log::info!(
                "single-instance pipe not served by this instance: {}",
                windows::core::Error::from_thread()
            );
            return None;
        }
        Some(Pipe(handle))
    }

    pub(super) fn serve_one(pipe: &Pipe, wake: &impl Fn()) -> bool {
        let connected = unsafe { ConnectNamedPipe(pipe.0, None) };
        if let Err(e) = connected
            && e.code() != ERROR_PIPE_CONNECTED.to_hresult()
        {
            log::warn!("single-instance pipe: {e} (code={:?})", e.code());
            std::thread::sleep(std::time::Duration::from_millis(200));
            return false;
        }
        let mut msg = Vec::new();
        let mut buf = [0u8; 64];
        loop {
            let mut n = 0u32;
            let ok = unsafe { ReadFile(pipe.0, Some(&mut buf), Some(&mut n), None) };
            if ok.is_err() || n == 0 {
                break;
            }
            msg.extend_from_slice(&buf[..n as usize]);
            if msg.len() > MAX_MSG {
                break;
            }
        }
        unsafe {
            let _ = DisconnectNamedPipe(pipe.0);
        }
        let text = String::from_utf8_lossy(&msg);
        let trimmed = text.trim();
        if trimmed == HERE_MSG {
            return true;
        }
        if trimmed == SHOW_MSG {
            log::info!("another launch asked for the window");
            SHOW.store(true, std::sync::atomic::Ordering::Relaxed);
            wake();
            return true;
        }
        match crate::link::parse(trimmed) {
            Some(link) => {
                log::info!("link received from another launch");
                push(link);
                wake();
            }
            None => log::warn!("single-instance pipe: ignored an invalid message"),
        }
        true
    }

    pub fn listen(wake: impl Fn() + Send + 'static) {
        let Some(pipe) = create_pipe(&pipe_name()) else {
            return;
        };
        let spawned = std::thread::Builder::new()
            .name("yourust-ipc".into())
            .spawn(move || {
                loop {
                    serve_one(&pipe, &wake);
                }
            });
        if let Err(e) = spawned {
            log::warn!("single-instance listener: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pipe_name_sanitizes_prefix() {
        let name = pipe_name();
        assert!(name.starts_with(r"\\.\pipe\yourust-ipc-"), "{name}");
    }

    #[test]
    fn forwards_jam_invites_with_the_original_endpoint() {
        for endpoint in [
            None,
            Some("192.168.1.25:39472"),
            Some("wss://custom.example/jam?room=abc"),
        ] {
            let url = crate::jam::discord_invite_link("ABC234", endpoint).unwrap();
            let link = crate::link::parse(&url).unwrap();
            assert_eq!(
                link,
                Link::Jam {
                    code: "ABC234".into(),
                    endpoint: endpoint.map(str::to_owned)
                }
            );
            assert_eq!(crate::link::parse(&message(&link, &url)), Some(link));
        }
        assert!(crate::link::parse("yourust://jam/ABCD").is_none());
    }

    #[test]
    fn push_and_take_links_and_show_flag() {
        let _ = take();
        let _ = take_show();
        push(Link::Jam {
            code: "ABCDEF".into(),
            endpoint: None,
        });
        assert_eq!(take().len(), 1);
        assert!(take().is_empty());
        SHOW.store(true, Ordering::Relaxed);
        assert!(take_show());
        assert!(!take_show());
    }

    #[cfg(windows)]
    #[test]
    fn named_pipe_forwards_show_and_wakes() {
        use std::sync::Arc;

        let _ = take_show();
        let pipe_path = format!(r"\\.\pipe\yourust-ipc-test-{}", std::process::id());
        let pipe = win::create_pipe(&pipe_path).expect("test pipe should create");
        let woken = Arc::new(AtomicBool::new(false));
        let woken_bg = Arc::clone(&woken);
        let ready = Arc::new(AtomicBool::new(false));
        let ready_bg = Arc::clone(&ready);

        let handle = std::thread::spawn(move || {
            ready_bg.store(true, Ordering::Release);
            let ok = win::serve_one(&pipe, &move || {
                woken_bg.store(true, Ordering::Release);
            });
            assert!(ok, "serve_one failed");
        });

        while !ready.load(Ordering::Acquire) {
            std::thread::yield_now();
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
        assert!(win::forward_to_pipe(&pipe_path, SHOW_MSG));
        handle.join().expect("test pipe thread should exit cleanly");
        assert!(woken.load(Ordering::Acquire));
        assert!(take_show());
    }
}
