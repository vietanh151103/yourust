//! Windows system integration running on one dedicated OS thread:
//! System Media Transport Controls (media keys + volume flyout), tray icon with menu,
//! and global hotkeys. All three share one hidden top-level window and a blocking
//! `GetMessageW` loop, so the thread sleeps completely while nothing happens.

use log::{debug, warn};
use std::cell::RefCell;
use std::ffi::c_void;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};
use std::time::Duration;
use windows::core::{HSTRING, PCWSTR};
use windows::Foundation::{TypedEventHandler, Uri};
use windows::Media::{
    MediaPlaybackStatus, MediaPlaybackType, SystemMediaTransportControls,
    SystemMediaTransportControlsButton, SystemMediaTransportControlsButtonPressedEventArgs,
};
use windows::Storage::Streams::RandomAccessStreamReference;
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::Com::{
    CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED, COINIT_MULTITHREADED,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::WinRT::ISystemMediaTransportControlsInterop;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, VK_LEFT, VK_RIGHT,
    VK_SPACE,
};
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
    DispatchMessageW, GetCursorPos, GetMessageW, LoadIconW, PostMessageW, PostQuitMessage,
    RegisterClassW, RegisterWindowMessageW, SetForegroundWindow, TrackPopupMenu, TranslateMessage,
    IDI_APPLICATION, MF_SEPARATOR, MF_STRING, MSG, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON,
    WINDOW_EX_STYLE, WM_APP, WM_CONTEXTMENU, WM_DESTROY, WM_HOTKEY, WM_LBUTTONUP, WM_NULL,
    WM_RBUTTONUP, WNDCLASSW, WS_OVERLAPPED,
};

/// Window class of the hidden platform window (also used by the single-instance signal).
pub const PLATFORM_WINDOW_CLASS: &str = "YouRustPlatformWindow";
/// Message posted to the platform window to wake it and drain queued commands.
const WM_APP_COMMAND: u32 = WM_APP + 0x20;
/// Tray icon callback message.
const WM_APP_TRAY: u32 = WM_APP + 0x21;
/// Message posted by a second app instance asking the primary one to show itself.
pub const WM_APP_SHOW_INSTANCE: u32 = WM_APP + 0x31;

const TRAY_ICON_ID: u32 = 1;
const TRAY_TIP_MAX_UNITS: usize = 127;

const HOTKEY_PLAY_PAUSE: i32 = 0x5901;
const HOTKEY_NEXT: i32 = 0x5902;
const HOTKEY_PREVIOUS: i32 = 0x5903;

const MENU_PLAY_PAUSE: usize = 101;
const MENU_NEXT: usize = 102;
const MENU_PREVIOUS: usize = 103;
const MENU_MINI: usize = 104;
const MENU_SHOW: usize = 105;
const MENU_QUIT: usize = 106;

/// Events emitted by the platform thread for the UI to handle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SystemEvent {
    TogglePlayPause,
    Play,
    Pause,
    Next,
    Previous,
    ShowWindow,
    ToggleMiniPlayer,
    Quit,
}

/// Which integrations to enable when the platform thread starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SystemIntegrationConfig {
    pub smtc: bool,
    pub tray: bool,
    pub global_hotkeys: bool,
}

/// Playback status mirrored to SMTC.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaStatus {
    Playing,
    Paused,
    Stopped,
}

/// Track metadata mirrored to SMTC and the tray tooltip.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MediaMetadata {
    pub title: String,
    pub artist: String,
    pub album: Option<String>,
    pub thumbnail_url: Option<String>,
}

/// Result of starting each integration (shown to the user, never fatal).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SystemIntegrationStatus {
    pub smtc_active: bool,
    pub tray_active: bool,
    pub hotkeys_registered: Vec<String>,
    pub errors: Vec<String>,
}

enum Command {
    Metadata(MediaMetadata),
    Status(MediaStatus),
    Shutdown,
}

/// Handle to the running platform thread. Dropping it removes the tray icon,
/// unregisters hotkeys, releases SMTC, and joins the thread.
pub struct SystemIntegration {
    hwnd_raw: isize,
    cmd_tx: Sender<Command>,
    thread: Option<JoinHandle<()>>,
    status: SystemIntegrationStatus,
}

impl std::fmt::Debug for SystemIntegration {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SystemIntegration")
            .field("status", &self.status)
            .finish()
    }
}

impl SystemIntegration {
    /// Spawns the platform thread and enables the requested integrations.
    pub fn start(
        config: SystemIntegrationConfig,
        event_tx: Sender<SystemEvent>,
    ) -> Result<Self, String> {
        let (cmd_tx, cmd_rx) = mpsc::channel::<Command>();
        let (ready_tx, ready_rx) =
            mpsc::channel::<Result<(isize, SystemIntegrationStatus), String>>();

        let thread = thread::Builder::new()
            .name("yourust-platform".to_string())
            .spawn(move || platform_thread_main(config, event_tx, cmd_rx, ready_tx))
            .map_err(|e| format!("cannot spawn platform thread: {e}"))?;

        match ready_rx.recv_timeout(Duration::from_secs(5)) {
            Ok(Ok((hwnd_raw, status))) => Ok(Self {
                hwnd_raw,
                cmd_tx,
                thread: Some(thread),
                status,
            }),
            Ok(Err(err)) => {
                let _ = thread.join();
                Err(err)
            }
            Err(_) => Err("platform thread did not start within 5 s".to_string()),
        }
    }

    /// Returns which integrations started successfully.
    pub fn status(&self) -> &SystemIntegrationStatus {
        &self.status
    }

    /// Returns `true` when the tray icon is visible (close-to-tray is possible).
    pub fn tray_active(&self) -> bool {
        self.status.tray_active
    }

    /// Updates SMTC metadata and the tray tooltip.
    pub fn update_metadata(&self, metadata: MediaMetadata) {
        self.send(Command::Metadata(metadata));
    }

    /// Updates the SMTC playback status.
    pub fn update_status(&self, status: MediaStatus) {
        self.send(Command::Status(status));
    }

    fn send(&self, cmd: Command) {
        if self.cmd_tx.send(cmd).is_ok() {
            post_to_raw(self.hwnd_raw, WM_APP_COMMAND);
        }
    }

    /// Stops the platform thread and removes every system registration.
    pub fn shutdown(&mut self) {
        if let Some(handle) = self.thread.take() {
            let _ = self.cmd_tx.send(Command::Shutdown);
            post_to_raw(self.hwnd_raw, WM_APP_COMMAND);
            let _ = handle.join();
        }
    }
}

impl Drop for SystemIntegration {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn post_to_raw(hwnd_raw: isize, msg: u32) {
    // SAFETY: posting to a window handle owned by our platform thread; a stale handle only fails.
    unsafe {
        let _ = PostMessageW(HWND(hwnd_raw as *mut c_void), msg, WPARAM(0), LPARAM(0));
    }
}

/// Maps a `WM_HOTKEY` identifier to a UI event.
pub fn hotkey_event(id: i32) -> Option<SystemEvent> {
    match id {
        HOTKEY_PLAY_PAUSE => Some(SystemEvent::TogglePlayPause),
        HOTKEY_NEXT => Some(SystemEvent::Next),
        HOTKEY_PREVIOUS => Some(SystemEvent::Previous),
        _ => None,
    }
}

/// Maps a tray menu command identifier to a UI event.
pub fn menu_event(cmd: usize) -> Option<SystemEvent> {
    match cmd {
        MENU_PLAY_PAUSE => Some(SystemEvent::TogglePlayPause),
        MENU_NEXT => Some(SystemEvent::Next),
        MENU_PREVIOUS => Some(SystemEvent::Previous),
        MENU_MINI => Some(SystemEvent::ToggleMiniPlayer),
        MENU_SHOW => Some(SystemEvent::ShowWindow),
        MENU_QUIT => Some(SystemEvent::Quit),
        _ => None,
    }
}

/// Maps an SMTC button to a UI event.
fn smtc_button_event(button: SystemMediaTransportControlsButton) -> Option<SystemEvent> {
    match button {
        SystemMediaTransportControlsButton::Play => Some(SystemEvent::Play),
        SystemMediaTransportControlsButton::Pause => Some(SystemEvent::Pause),
        SystemMediaTransportControlsButton::Next => Some(SystemEvent::Next),
        SystemMediaTransportControlsButton::Previous => Some(SystemEvent::Previous),
        _ => None,
    }
}

/// Builds the tray tooltip text, truncated to the 127 UTF-16 units Windows allows.
pub fn tray_tooltip(metadata: &MediaMetadata) -> String {
    let raw = if metadata.title.trim().is_empty() {
        "YouRust".to_string()
    } else if metadata.artist.trim().is_empty() {
        format!("YouRust — {}", metadata.title.trim())
    } else {
        format!(
            "YouRust — {} — {}",
            metadata.title.trim(),
            metadata.artist.trim()
        )
    };
    truncate_utf16(&raw, TRAY_TIP_MAX_UNITS)
}

fn truncate_utf16(s: &str, max_units: usize) -> String {
    let mut out = String::new();
    let mut used = 0usize;
    for ch in s.chars() {
        let len = ch.len_utf16();
        if used + len > max_units {
            break;
        }
        used += len;
        out.push(ch);
    }
    out
}

fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

struct PlatformState {
    hwnd: HWND,
    event_tx: Sender<SystemEvent>,
    cmd_rx: Receiver<Command>,
    smtc: Option<SystemMediaTransportControls>,
    tray_wanted: bool,
    tray_active: bool,
    tray_tip: String,
    hotkeys: Vec<i32>,
    taskbar_created_msg: u32,
}

thread_local! {
    static STATE: RefCell<Option<PlatformState>> = const { RefCell::new(None) };
}

fn emit(event: SystemEvent) {
    STATE.with(|slot| {
        if let Some(st) = slot.borrow().as_ref() {
            let _ = st.event_tx.send(event);
        }
    });
}

fn platform_thread_main(
    config: SystemIntegrationConfig,
    event_tx: Sender<SystemEvent>,
    cmd_rx: Receiver<Command>,
    ready_tx: Sender<Result<(isize, SystemIntegrationStatus), String>>,
) {
    // SAFETY: Win32 Shell_NotifyIconW requires STA (COINIT_APARTMENTTHREADED); fallback to MTA if already MTA.
    let com_ok = unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED)
            .ok()
            .or_else(|_| CoInitializeEx(None, COINIT_MULTITHREADED).ok())
    }
    .is_ok();

    let hwnd = match create_platform_window() {
        Ok(h) => h,
        Err(err) => {
            let _ = ready_tx.send(Err(err));
            if com_ok {
                // SAFETY: balances the successful CoInitializeEx above.
                unsafe { CoUninitialize() };
            }
            return;
        }
    };

    let mut status = SystemIntegrationStatus::default();
    // SAFETY: valid null-terminated literal string.
    let taskbar_created_msg =
        unsafe { RegisterWindowMessageW(windows::core::w!("TaskbarCreated")) };

    let mut state = PlatformState {
        hwnd,
        event_tx: event_tx.clone(),
        cmd_rx,
        smtc: None,
        tray_wanted: config.tray,
        tray_active: false,
        tray_tip: "YouRust".to_string(),
        hotkeys: Vec::new(),
        taskbar_created_msg,
    };

    if config.smtc {
        match create_smtc(hwnd, event_tx) {
            Ok(smtc) => {
                state.smtc = Some(smtc);
                status.smtc_active = true;
            }
            Err(err) => status.errors.push(format!("SMTC: {err}")),
        }
    }

    if config.tray {
        match add_tray_icon(hwnd, &state.tray_tip, NIM_ADD) {
            Ok(()) => {
                state.tray_active = true;
                status.tray_active = true;
            }
            Err(err) => status.errors.push(format!("Tray: {err}")),
        }
    }

    if config.global_hotkeys {
        let modifiers = MOD_CONTROL | MOD_SHIFT | MOD_NOREPEAT;
        for (id, vk, label) in [
            (HOTKEY_PLAY_PAUSE, VK_SPACE, "Ctrl+Shift+Space"),
            (HOTKEY_NEXT, VK_RIGHT, "Ctrl+Shift+Right"),
            (HOTKEY_PREVIOUS, VK_LEFT, "Ctrl+Shift+Left"),
        ] {
            // SAFETY: hwnd belongs to this thread; the id range is private to this window.
            match unsafe { RegisterHotKey(hwnd, id, modifiers, u32::from(vk.0)) } {
                Ok(()) => {
                    state.hotkeys.push(id);
                    status.hotkeys_registered.push(label.to_string());
                }
                Err(err) => status
                    .errors
                    .push(format!("Hotkey {label} is already in use: {err}")),
            }
        }
    }

    STATE.with(|slot| *slot.borrow_mut() = Some(state));
    let _ = ready_tx.send(Ok((hwnd.0 as isize, status)));

    let mut msg = MSG::default();
    loop {
        // SAFETY: standard blocking Win32 message loop for windows owned by this thread.
        let ret = unsafe { GetMessageW(&mut msg, HWND::default(), 0, 0) };
        if ret.0 <= 0 {
            break;
        }
        // SAFETY: `msg` was filled by GetMessageW above.
        unsafe {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    STATE.with(|slot| {
        if let Some(st) = slot.borrow_mut().take() {
            cleanup_registrations(&st);
        }
    });

    if com_ok {
        // SAFETY: balances the successful CoInitializeEx above.
        unsafe { CoUninitialize() };
    }
    debug!("platform thread stopped");
}

fn create_platform_window() -> Result<HWND, String> {
    // SAFETY: plain Win32 calls with valid, null-terminated wide strings kept alive in scope.
    unsafe {
        let hinstance = GetModuleHandleW(None).map_err(|e| format!("GetModuleHandleW: {e}"))?;
        let class_name = to_wide_null(PLATFORM_WINDOW_CLASS);
        let title = to_wide_null("YouRust Platform");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(platform_wnd_proc),
            hInstance: hinstance.into(),
            lpszClassName: PCWSTR(class_name.as_ptr()),
            ..Default::default()
        };
        RegisterClassW(&wc);
        // A hidden (never shown) top-level window: SMTC GetForWindow requires a real window,
        // and the tray/hotkeys need a message target.
        CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            PCWSTR(class_name.as_ptr()),
            PCWSTR(title.as_ptr()),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            HWND::default(),
            None,
            hinstance,
            None,
        )
        .map_err(|e| format!("CreateWindowExW: {e}"))
    }
}

fn create_smtc(
    hwnd: HWND,
    event_tx: Sender<SystemEvent>,
) -> windows::core::Result<SystemMediaTransportControls> {
    let interop = windows::core::factory::<
        SystemMediaTransportControls,
        ISystemMediaTransportControlsInterop,
    >()?;
    // SAFETY: hwnd is a valid top-level window owned by this thread.
    let smtc: SystemMediaTransportControls = unsafe { interop.GetForWindow(hwnd)? };
    smtc.SetIsEnabled(true)?;
    smtc.SetIsPlayEnabled(true)?;
    smtc.SetIsPauseEnabled(true)?;
    smtc.SetIsNextEnabled(true)?;
    smtc.SetIsPreviousEnabled(true)?;
    smtc.SetPlaybackStatus(MediaPlaybackStatus::Closed)?;

    let handler = TypedEventHandler::<
        SystemMediaTransportControls,
        SystemMediaTransportControlsButtonPressedEventArgs,
    >::new(move |_sender, args| {
        if let Some(args) = args.as_ref() {
            if let Some(ev) = smtc_button_event(args.Button()?) {
                let _ = event_tx.send(ev);
            }
        }
        Ok(())
    });
    smtc.ButtonPressed(&handler)?;
    Ok(smtc)
}

fn apply_smtc_metadata(
    smtc: &SystemMediaTransportControls,
    metadata: &MediaMetadata,
) -> windows::core::Result<()> {
    let updater = smtc.DisplayUpdater()?;
    updater.SetType(MediaPlaybackType::Music)?;
    let music = updater.MusicProperties()?;
    music.SetTitle(&HSTRING::from(metadata.title.as_str()))?;
    music.SetArtist(&HSTRING::from(metadata.artist.as_str()))?;
    music.SetAlbumTitle(&HSTRING::from(metadata.album.as_deref().unwrap_or("")))?;
    match metadata.thumbnail_url.as_deref() {
        Some(url) if url.starts_with("https://") => {
            let uri = Uri::CreateUri(&HSTRING::from(url))?;
            updater.SetThumbnail(&RandomAccessStreamReference::CreateFromUri(&uri)?)?;
        }
        _ => {
            updater.SetThumbnail(None::<&RandomAccessStreamReference>)?;
        }
    }
    updater.Update()
}

fn add_tray_icon(
    hwnd: HWND,
    tip: &str,
    action: windows::Win32::UI::Shell::NOTIFY_ICON_MESSAGE,
) -> Result<(), String> {
    let mut nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: TRAY_ICON_ID,
        uFlags: NIF_MESSAGE | NIF_TIP,
        uCallbackMessage: WM_APP_TRAY,
        ..Default::default()
    };
    // SAFETY: loads a shared stock icon; no ownership transfer.
    match unsafe { LoadIconW(HINSTANCE::default(), IDI_APPLICATION) } {
        Ok(icon) if !icon.is_invalid() => {
            nid.hIcon = icon;
            nid.uFlags |= NIF_ICON;
        }
        Ok(_) => warn!("LoadIconW(IDI_APPLICATION) returned null handle"),
        Err(err) => warn!("LoadIconW(IDI_APPLICATION) failed: {err}"),
    }
    for (dst, src) in nid
        .szTip
        .iter_mut()
        .zip(truncate_utf16(tip, TRAY_TIP_MAX_UNITS).encode_utf16())
    {
        *dst = src;
    }
    // SAFETY: `nid` is fully initialized and lives for the duration of the call.
    if unsafe { Shell_NotifyIconW(action, &nid) }.as_bool() {
        Ok(())
    } else {
        let os_err = std::io::Error::last_os_error();
        Err(format!("Shell_NotifyIconW failed: {os_err}"))
    }
}

fn remove_tray_icon(hwnd: HWND) {
    let nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: TRAY_ICON_ID,
        ..Default::default()
    };
    // SAFETY: removes the icon previously added for (hwnd, TRAY_ICON_ID).
    unsafe {
        let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
    }
}

fn cleanup_registrations(st: &PlatformState) {
    for id in &st.hotkeys {
        // SAFETY: unregisters hotkeys registered on this thread's window.
        unsafe {
            let _ = UnregisterHotKey(st.hwnd, *id);
        }
    }
    if st.tray_active {
        remove_tray_icon(st.hwnd);
    }
    if let Some(ref smtc) = st.smtc {
        let _ = smtc.SetPlaybackStatus(MediaPlaybackStatus::Closed);
        let _ = smtc.SetIsEnabled(false);
    }
}

fn show_tray_menu(hwnd: HWND) {
    // SAFETY: menu is created, shown modally, and destroyed on this thread.
    unsafe {
        let Ok(menu) = CreatePopupMenu() else {
            return;
        };
        let items: [(usize, &str); 5] = [
            (MENU_PLAY_PAUSE, "Phát / Tạm dừng"),
            (MENU_NEXT, "Bài tiếp"),
            (MENU_PREVIOUS, "Bài trước"),
            (MENU_MINI, "Mini player"),
            (MENU_SHOW, "Mở YouRust"),
        ];
        let wide: Vec<Vec<u16>> = items.iter().map(|(_, s)| to_wide_null(s)).collect();
        for ((id, _), w) in items.iter().zip(wide.iter()) {
            let _ = AppendMenuW(menu, MF_STRING, *id, PCWSTR(w.as_ptr()));
        }
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let quit = to_wide_null("Thoát");
        let _ = AppendMenuW(menu, MF_STRING, MENU_QUIT, PCWSTR(quit.as_ptr()));

        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let _ = SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
            pt.x,
            pt.y,
            0,
            hwnd,
            None,
        );
        let _ = PostMessageW(hwnd, WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);
        if cmd.0 > 0 {
            if let Some(ev) = menu_event(cmd.0 as usize) {
                emit(ev);
            }
        }
    }
}

fn drain_commands(hwnd: HWND) {
    let mut shutdown = false;
    STATE.with(|slot| {
        let mut guard = slot.borrow_mut();
        let Some(st) = guard.as_mut() else {
            return;
        };
        while let Ok(cmd) = st.cmd_rx.try_recv() {
            match cmd {
                Command::Metadata(meta) => {
                    if let Some(ref smtc) = st.smtc {
                        if let Err(err) = apply_smtc_metadata(smtc, &meta) {
                            warn!("SMTC metadata update failed: {err}");
                        }
                    }
                    st.tray_tip = tray_tooltip(&meta);
                    if st.tray_active {
                        if let Err(err) = add_tray_icon(hwnd, &st.tray_tip, NIM_MODIFY) {
                            warn!("Tray tooltip update failed: {err}");
                        }
                    }
                }
                Command::Status(status) => {
                    if let Some(ref smtc) = st.smtc {
                        let value = match status {
                            MediaStatus::Playing => MediaPlaybackStatus::Playing,
                            MediaStatus::Paused => MediaPlaybackStatus::Paused,
                            MediaStatus::Stopped => MediaPlaybackStatus::Stopped,
                        };
                        if let Err(err) = smtc.SetPlaybackStatus(value) {
                            warn!("SMTC status update failed: {err}");
                        }
                    }
                }
                Command::Shutdown => shutdown = true,
            }
        }
    });
    if shutdown {
        STATE.with(|slot| {
            if let Some(st) = slot.borrow_mut().take() {
                cleanup_registrations(&st);
            }
        });
        // SAFETY: destroys our own window; WM_DESTROY then ends the message loop.
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    }
}

unsafe extern "system" fn platform_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_APP_COMMAND => {
            drain_commands(hwnd);
            LRESULT(0)
        }
        WM_APP_TRAY => {
            let mouse_msg = (lparam.0 as u32) & 0xFFFF;
            match mouse_msg {
                WM_LBUTTONUP => emit(SystemEvent::ShowWindow),
                WM_RBUTTONUP | WM_CONTEXTMENU => show_tray_menu(hwnd),
                _ => {}
            }
            LRESULT(0)
        }
        WM_HOTKEY => {
            if let Some(ev) = hotkey_event(wparam.0 as i32) {
                emit(ev);
            }
            LRESULT(0)
        }
        WM_APP_SHOW_INSTANCE => {
            emit(SystemEvent::ShowWindow);
            LRESULT(0)
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => {
            let is_taskbar_created = STATE.with(|slot| {
                slot.borrow()
                    .as_ref()
                    .is_some_and(|st| st.taskbar_created_msg != 0 && msg == st.taskbar_created_msg)
            });
            if is_taskbar_created {
                // Explorer started or restarted: register the tray icon if enabled.
                STATE.with(|slot| {
                    if let Some(st) = slot.borrow_mut().as_mut() {
                        if st.tray_wanted && add_tray_icon(hwnd, &st.tray_tip, NIM_ADD).is_ok() {
                            st.tray_active = true;
                        }
                    }
                });
                return LRESULT(0);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_hotkeys_and_tray_menu_commands_to_events() {
        assert_eq!(
            hotkey_event(HOTKEY_PLAY_PAUSE),
            Some(SystemEvent::TogglePlayPause)
        );
        assert_eq!(hotkey_event(HOTKEY_NEXT), Some(SystemEvent::Next));
        assert_eq!(hotkey_event(HOTKEY_PREVIOUS), Some(SystemEvent::Previous));
        assert_eq!(hotkey_event(42), None);

        assert_eq!(menu_event(MENU_QUIT), Some(SystemEvent::Quit));
        assert_eq!(menu_event(MENU_MINI), Some(SystemEvent::ToggleMiniPlayer));
        assert_eq!(menu_event(MENU_SHOW), Some(SystemEvent::ShowWindow));
        assert_eq!(menu_event(0), None);

        assert_eq!(
            smtc_button_event(SystemMediaTransportControlsButton::Pause),
            Some(SystemEvent::Pause)
        );
        assert_eq!(
            smtc_button_event(SystemMediaTransportControlsButton::Record),
            None
        );
    }

    #[test]
    fn tray_tooltip_is_truncated_to_127_utf16_units() {
        let short = MediaMetadata {
            title: "Song".to_string(),
            artist: "Artist".to_string(),
            ..Default::default()
        };
        assert_eq!(tray_tooltip(&short), "YouRust — Song — Artist");
        assert_eq!(tray_tooltip(&MediaMetadata::default()), "YouRust");

        let long = MediaMetadata {
            title: "가".repeat(200),
            artist: "😀".repeat(10),
            ..Default::default()
        };
        let tip = tray_tooltip(&long);
        assert!(tip.encode_utf16().count() <= TRAY_TIP_MAX_UNITS);
        assert!(tip.starts_with("YouRust — 가"));
    }
}
