//! Native Windows system tray icon and context menu via Win32 `Shell_NotifyIconW`.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cmd {
    Click,
    Toggle,
    PlayPause,
    Next,
    Prev,
    Recognize,
    Quit,
}

static CMDS: Mutex<Vec<Cmd>> = Mutex::new(Vec::new());
static INTERACTING: AtomicBool = AtomicBool::new(false);

#[cfg_attr(not(any(windows, test)), allow(dead_code))]
fn push_cmd(cmd: Cmd) {
    CMDS.lock().unwrap_or_else(|e| e.into_inner()).push(cmd);
}

pub fn take() -> Vec<Cmd> {
    std::mem::take(&mut *CMDS.lock().unwrap_or_else(|e| e.into_inner()))
}

pub fn interacting() -> bool {
    INTERACTING.load(Ordering::Acquire)
}

pub fn finish_interaction() {
    INTERACTING.store(false, Ordering::Release);
}

pub fn double_click_time() -> Duration {
    #[cfg(windows)]
    {
        let ms = unsafe { windows::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime() };
        Duration::from_millis(u64::from(ms).clamp(150, 1000))
    }
    #[cfg(not(windows))]
    {
        Duration::from_millis(500)
    }
}

#[derive(Debug)]
pub struct Unsupported(pub String);

impl std::fmt::Display for Unsupported {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Unsupported {}

/// Truncate `s` to fit within `max` units measured by `len`, cutting only on grapheme
/// boundaries so combining marks and multi-codepoint emoji remain intact.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
fn cut(s: &str, max: usize, len: impl Fn(&str) -> usize) -> String {
    use unicode_segmentation::UnicodeSegmentation;
    if s.graphemes(true).map(&len).sum::<usize>() <= max {
        return s.to_owned();
    }
    let mut out = String::new();
    let mut used = len("…");
    for g in s.graphemes(true) {
        used += len(g);
        if used > max {
            break;
        }
        out.push_str(g);
    }
    out.truncate(out.trim_end().len());
    out.push('…');
    out
}

/// "YouRust", or "YouRust\nTitle — Artist" clamped to Windows' 127 UTF-16 unit limit.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
fn format_tooltip(song: Option<(&str, &str)>) -> String {
    let line = match song {
        Some((title, artist)) if !title.is_empty() && !artist.is_empty() => {
            format!("{title} — {artist}")
        }
        Some((title, _)) if !title.is_empty() => title.to_owned(),
        _ => return "YouRust".to_owned(),
    };
    cut(&format!("YouRust\n{line}"), 127, |g| {
        g.encode_utf16().count()
    })
}

#[cfg_attr(not(any(windows, test)), allow(dead_code))]
fn escape_menu_text(text: &str) -> String {
    text.replace('&', "&&")
}

/// Song line shown at the top of the tray context menu, capped to 60 graphemes so a long
/// title does not stretch the popup across the screen.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
fn format_menu_song(song: Option<&(String, String)>) -> String {
    let raw = match song {
        Some((title, artist)) if !title.is_empty() && !artist.is_empty() => {
            format!("{title} — {artist}")
        }
        Some((title, _)) if !title.is_empty() => title.clone(),
        _ => return escape_menu_text(crate::tr!("player-nothing-playing")),
    };
    escape_menu_text(&cut(&raw, 60, |_| 1))
}

#[cfg_attr(not(any(windows, test)), allow(dead_code))]
fn fill_utf16_fixed<const N: usize>(dst: &mut [u16; N], text: &str) {
    dst.fill(0);
    if N <= 1 {
        return;
    }
    let limit = N - 1;
    let needs_truncation = text.encode_utf16().count() > limit;
    let mut pos = 0;
    let max_body = if needs_truncation && limit >= 1 {
        limit - 1
    } else {
        limit
    };
    for ch in text.chars() {
        let len = ch.len_utf16();
        if pos + len > max_body {
            break;
        }
        ch.encode_utf16(&mut dst[pos..pos + len]);
        pos += len;
    }
    if needs_truncation && pos < limit {
        dst[pos] = '…' as u16;
    }
}

#[cfg_attr(not(any(windows, test)), allow(dead_code))]
fn rgba_to_bgra(rgba: &[u8]) -> Vec<u8> {
    let mut bgra = Vec::with_capacity(rgba.len());
    for px in rgba.chunks_exact(4) {
        bgra.push(px[2]);
        bgra.push(px[1]);
        bgra.push(px[0]);
        bgra.push(px[3]);
    }
    bgra
}

#[cfg(windows)]
mod win {
    use super::*;
    use std::ffi::c_void;
    use std::sync::Once;
    use std::sync::mpsc::sync_channel;
    use std::thread::JoinHandle;
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, TRUE, WPARAM};
    use windows::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateBitmap, CreateCompatibleDC, CreateDIBSection,
        DIB_RGB_COLORS, DeleteDC, DeleteObject,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::Shell::{
        NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
        Shell_NotifyIconW,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        AppendMenuW, CreateIconIndirect, CreatePopupMenu, CreateWindowExW, DefWindowProcW,
        DestroyIcon, DestroyMenu, DestroyWindow, DispatchMessageW, GWLP_USERDATA, GetCursorPos,
        GetMessageW, GetWindowLongPtrW, HICON, ICONINFO, IDI_APPLICATION, LoadIconW, MF_GRAYED,
        MF_SEPARATOR, MF_STRING, MSG, PostMessageW, PostQuitMessage, RegisterClassW,
        RegisterWindowMessageW, SetForegroundWindow, SetWindowLongPtrW, TPM_BOTTOMALIGN,
        TPM_LEFTALIGN, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu,
        TranslateMessage, WINDOW_EX_STYLE, WM_APP, WM_CONTEXTMENU, WM_DESTROY, WM_LBUTTONDBLCLK,
        WM_LBUTTONDOWN, WM_LBUTTONUP, WM_NULL, WM_RBUTTONDBLCLK, WM_RBUTTONDOWN, WM_RBUTTONUP,
        WNDCLASSW, WS_OVERLAPPED,
    };
    use windows::core::{PCWSTR, w};

    const TRAY_UID: u32 = 1;
    const WM_TRAY: u32 = WM_APP + 1;
    const WM_TRAY_UPDATE_TIP: u32 = WM_APP + 2;
    const WM_TRAY_SHUTDOWN: u32 = WM_APP + 3;

    const ID_TOGGLE: usize = 1001;
    const ID_PLAY_PAUSE: usize = 1002;
    const ID_NEXT: usize = 1003;
    const ID_PREV: usize = 1004;
    const ID_QUIT: usize = 1005;

    const CLASS_NAME: PCWSTR = w!("YouRustTrayWindowClass");
    static REGISTER_CLASS: Once = Once::new();

    #[derive(Default)]
    pub(super) struct TrayMenuState {
        pub(super) shown: bool,
        pub(super) playing: bool,
        pub(super) song: Option<(String, String)>,
        pub(super) tooltip: String,
    }

    struct WindowContext {
        state: Arc<Mutex<TrayMenuState>>,
        wake: Arc<dyn Fn() + Send + Sync>,
        hicon: HICON,
        taskbar_created: u32,
    }

    fn to_wide_null(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub(super) fn create_hicon(icon: &crate::appicon::Variant) -> Option<HICON> {
        let img = icon.rgba(32)?;
        let w = img.width() as i32;
        let h = img.height() as i32;
        if w <= 0 || h <= 0 {
            return None;
        }
        let bgra = rgba_to_bgra(img.as_raw());
        let mask_stride = ((w as usize).div_ceil(16)) * 2;
        let mask_zeros = vec![0u8; mask_stride * h as usize];

        unsafe {
            let hdc = CreateCompatibleDC(None);
            if hdc.0.is_null() {
                return None;
            }
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    // Negative height selects a top-down DIB so the icon is upright.
                    biHeight: -h,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut c_void = std::ptr::null_mut();
            let color = match CreateDIBSection(Some(hdc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0)
            {
                Ok(bmp) => bmp,
                Err(_) => {
                    let _ = DeleteDC(hdc);
                    return None;
                }
            };
            if !bits.is_null() {
                std::ptr::copy_nonoverlapping(bgra.as_ptr(), bits as *mut u8, bgra.len());
            }
            let mask = CreateBitmap(w, h, 1, 1, Some(mask_zeros.as_ptr() as *const c_void));
            let icon_info = ICONINFO {
                fIcon: TRUE,
                xHotspot: 0,
                yHotspot: 0,
                hbmMask: mask,
                hbmColor: color,
            };
            let hicon = CreateIconIndirect(&icon_info).ok();
            let _ = DeleteObject(color.into());
            let _ = DeleteObject(mask.into());
            let _ = DeleteDC(hdc);
            hicon
        }
    }

    fn base_nid(hwnd: HWND) -> NOTIFYICONDATAW {
        NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: TRAY_UID,
            ..Default::default()
        }
    }

    unsafe fn add_icon(hwnd: HWND, hicon: HICON, tip: &str) -> bool {
        let mut nid = base_nid(hwnd);
        nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        nid.uCallbackMessage = WM_TRAY;
        nid.hIcon = hicon;
        fill_utf16_fixed(&mut nid.szTip, tip);
        unsafe { Shell_NotifyIconW(NIM_ADD, &nid).as_bool() }
    }

    unsafe fn update_tip(hwnd: HWND, tip: &str) {
        let mut nid = base_nid(hwnd);
        nid.uFlags = NIF_TIP;
        fill_utf16_fixed(&mut nid.szTip, tip);
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
        }
    }

    unsafe fn remove_icon(hwnd: HWND) {
        let nid = base_nid(hwnd);
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
        }
    }

    unsafe fn show_context_menu(hwnd: HWND, ctx: &WindowContext) {
        let (shown, playing, song) = {
            let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
            (st.shown, st.playing, st.song.clone())
        };

        INTERACTING.store(true, Ordering::Release);
        (ctx.wake)();

        let menu = match unsafe { CreatePopupMenu() } {
            Ok(m) => m,
            Err(_) => {
                INTERACTING.store(false, Ordering::Release);
                return;
            }
        };

        let has_song = song.as_ref().is_some_and(|(t, _)| !t.is_empty());
        let media_flags = if has_song {
            MF_STRING
        } else {
            MF_STRING | MF_GRAYED
        };

        let song_label = to_wide_null(&format_menu_song(song.as_ref()));
        let play_label = to_wide_null(if playing {
            crate::tr!("ui-pause")
        } else {
            crate::tr!("ui-play")
        });
        let next_label = to_wide_null(crate::tr!("ui-next"));
        let prev_label = to_wide_null(crate::tr!("ui-previous"));
        let toggle_label = to_wide_null(if shown {
            crate::tr!("window-tray-hide")
        } else {
            crate::tr!("window-tray-show")
        });
        let quit_label = to_wide_null(crate::tr!("window-quit"));

        unsafe {
            let _ = AppendMenuW(menu, MF_STRING | MF_GRAYED, 0, PCWSTR(song_label.as_ptr()));
            let _ = AppendMenuW(
                menu,
                media_flags,
                ID_PLAY_PAUSE,
                PCWSTR(play_label.as_ptr()),
            );
            let _ = AppendMenuW(menu, media_flags, ID_NEXT, PCWSTR(next_label.as_ptr()));
            let _ = AppendMenuW(menu, media_flags, ID_PREV, PCWSTR(prev_label.as_ptr()));
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(menu, MF_STRING, ID_TOGGLE, PCWSTR(toggle_label.as_ptr()));
            let _ = AppendMenuW(menu, MF_STRING, ID_QUIT, PCWSTR(quit_label.as_ptr()));

            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let _ = SetForegroundWindow(hwnd);
            let selected = TrackPopupMenu(
                menu,
                TPM_RIGHTBUTTON | TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_NONOTIFY | TPM_RETURNCMD,
                pt.x,
                pt.y,
                Some(0),
                hwnd,
                None,
            );
            let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
            let _ = DestroyMenu(menu);

            let cmd = match selected.0 as usize {
                ID_TOGGLE => Some(Cmd::Toggle),
                ID_PLAY_PAUSE => Some(Cmd::PlayPause),
                ID_NEXT => Some(Cmd::Next),
                ID_PREV => Some(Cmd::Prev),
                ID_QUIT => Some(Cmd::Quit),
                _ => None,
            };
            if let Some(cmd) = cmd {
                // Keep INTERACTING set until the UI frame finishes handling focus and the command.
                push_cmd(cmd);
                (ctx.wake)();
            } else {
                INTERACTING.store(false, Ordering::Release);
            }
        }
    }

    unsafe extern "system" fn wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const WindowContext };
        if !ptr.is_null() {
            let ctx = unsafe { &*ptr };
            if ctx.taskbar_created != 0 && msg == ctx.taskbar_created {
                let tip = ctx
                    .state
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .tooltip
                    .clone();
                unsafe {
                    let _ = add_icon(hwnd, ctx.hicon, &tip);
                }
                return LRESULT(0);
            }
            match msg {
                WM_TRAY_UPDATE_TIP => {
                    let tip = ctx
                        .state
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .tooltip
                        .clone();
                    unsafe { update_tip(hwnd, &tip) };
                    return LRESULT(0);
                }
                WM_TRAY_SHUTDOWN => {
                    unsafe {
                        remove_icon(hwnd);
                        let _ = DestroyWindow(hwnd);
                    }
                    return LRESULT(0);
                }
                WM_TRAY => {
                    let event = (lparam.0 & 0xFFFF) as u32;
                    match event {
                        WM_LBUTTONUP => {
                            INTERACTING.store(true, Ordering::Release);
                            push_cmd(Cmd::Click);
                            (ctx.wake)();
                        }
                        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK | WM_RBUTTONDOWN | WM_RBUTTONDBLCLK => {
                            INTERACTING.store(true, Ordering::Release);
                            (ctx.wake)();
                        }
                        WM_RBUTTONUP | WM_CONTEXTMENU => unsafe {
                            show_context_menu(hwnd, ctx);
                        },
                        _ => {}
                    }
                    return LRESULT(0);
                }
                WM_DESTROY => {
                    unsafe { PostQuitMessage(0) };
                    return LRESULT(0);
                }
                _ => {}
            }
        } else if msg == WM_DESTROY {
            unsafe { PostQuitMessage(0) };
            return LRESULT(0);
        }
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }

    pub(super) struct Inner {
        hwnd: isize,
        state: Arc<Mutex<TrayMenuState>>,
        last_tooltip: String,
        thread: Option<JoinHandle<()>>,
    }

    impl Inner {
        pub(super) fn new(
            icon: &crate::appicon::Variant,
            wake: impl Fn() + Send + Sync + Clone + 'static,
        ) -> anyhow::Result<Self> {
            let (hicon_raw, owns_icon) = match create_hicon(icon) {
                Some(h) => (h.0 as usize, true),
                None => {
                    let fallback = unsafe { LoadIconW(None, IDI_APPLICATION) }
                        .map_err(|e| anyhow::anyhow!("LoadIconW failed: {e}"))?;
                    (fallback.0 as usize, false)
                }
            };
            let initial_tip = "YouRust".to_owned();
            let state = Arc::new(Mutex::new(TrayMenuState {
                shown: true,
                playing: false,
                song: None,
                tooltip: initial_tip.clone(),
            }));
            let state_thread = Arc::clone(&state);
            let wake_arc: Arc<dyn Fn() + Send + Sync> = Arc::new(wake);
            let (tx, rx) = sync_channel::<Result<isize, String>>(1);

            let thread = std::thread::Builder::new()
                .name("yourust-tray".into())
                .spawn(move || unsafe {
                    let hicon = HICON(hicon_raw as *mut c_void);
                    let hinstance = match GetModuleHandleW(None) {
                        Ok(h) => h,
                        Err(e) => {
                            if owns_icon {
                                let _ = DestroyIcon(hicon);
                            }
                            let _ = tx.send(Err(format!("GetModuleHandleW failed: {e}")));
                            return;
                        }
                    };

                    REGISTER_CLASS.call_once(|| {
                        let wc = WNDCLASSW {
                            lpfnWndProc: Some(wnd_proc),
                            hInstance: hinstance.into(),
                            lpszClassName: CLASS_NAME,
                            ..Default::default()
                        };
                        let _ = RegisterClassW(&wc);
                    });

                    // Hidden top-level window so Explorer's TaskbarCreated broadcast is received.
                    let hwnd = match CreateWindowExW(
                        WINDOW_EX_STYLE(0),
                        CLASS_NAME,
                        w!("YouRust Tray"),
                        WS_OVERLAPPED,
                        0,
                        0,
                        0,
                        0,
                        None,
                        None,
                        Some(hinstance.into()),
                        None,
                    ) {
                        Ok(h) => h,
                        Err(e) => {
                            if owns_icon {
                                let _ = DestroyIcon(hicon);
                            }
                            let _ = tx.send(Err(format!("CreateWindowExW failed: {e}")));
                            return;
                        }
                    };

                    let taskbar_created = RegisterWindowMessageW(w!("TaskbarCreated"));
                    let ctx_ptr = Box::into_raw(Box::new(WindowContext {
                        state: state_thread,
                        wake: wake_arc,
                        hicon,
                        taskbar_created,
                    }));
                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, ctx_ptr as isize);

                    if !add_icon(hwnd, hicon, "YouRust") {
                        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                        drop(Box::from_raw(ctx_ptr));
                        let _ = DestroyWindow(hwnd);
                        if owns_icon {
                            let _ = DestroyIcon(hicon);
                        }
                        let _ = tx.send(Err("Shell_NotifyIconW(NIM_ADD) failed".into()));
                        return;
                    }

                    let _ = tx.send(Ok(hwnd.0 as isize));

                    let mut msg = MSG::default();
                    while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                        let _ = TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }

                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                    drop(Box::from_raw(ctx_ptr));
                    if owns_icon {
                        let _ = DestroyIcon(hicon);
                    }
                })
                .map_err(|e| anyhow::anyhow!("spawn tray thread failed: {e}"))?;

            match rx.recv() {
                Ok(Ok(hwnd)) => Ok(Self {
                    hwnd,
                    state,
                    last_tooltip: initial_tip,
                    thread: Some(thread),
                }),
                Ok(Err(msg)) => {
                    let _ = thread.join();
                    Err(anyhow::anyhow!("{msg}"))
                }
                Err(_) => {
                    let _ = thread.join();
                    Err(anyhow::anyhow!("tray thread exited unexpectedly"))
                }
            }
        }

        pub(super) fn set_shown(&mut self, shown: bool) {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if st.shown != shown {
                st.shown = shown;
            }
        }

        pub(super) fn set_now(&mut self, song: Option<(&str, &str)>, playing: bool) {
            let tip = format_tooltip(song);
            let tip_changed = tip != self.last_tooltip;
            {
                let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                st.playing = playing;
                st.song = song.map(|(t, a)| (t.to_owned(), a.to_owned()));
                if tip_changed {
                    st.tooltip.clone_from(&tip);
                }
            }
            if tip_changed {
                self.last_tooltip = tip;
                unsafe {
                    let hwnd = HWND(self.hwnd as *mut c_void);
                    let _ = PostMessageW(Some(hwnd), WM_TRAY_UPDATE_TIP, WPARAM(0), LPARAM(0));
                }
            }
        }
    }

    impl Drop for Inner {
        fn drop(&mut self) {
            unsafe {
                let hwnd = HWND(self.hwnd as *mut c_void);
                let _ = PostMessageW(Some(hwnd), WM_TRAY_SHUTDOWN, WPARAM(0), LPARAM(0));
            }
            if let Some(handle) = self.thread.take() {
                let _ = handle.join();
            }
        }
    }
}

#[cfg(windows)]
pub struct Tray(win::Inner);

#[cfg(not(windows))]
pub struct Tray;

impl Tray {
    #[cfg(windows)]
    pub fn new(
        icon: &crate::appicon::Variant,
        wake: impl Fn() + Send + Sync + Clone + 'static,
    ) -> anyhow::Result<Self> {
        win::Inner::new(icon, wake).map(Self)
    }

    #[cfg(not(windows))]
    pub fn new(
        _icon: &crate::appicon::Variant,
        _wake: impl Fn() + Send + Sync + Clone + 'static,
    ) -> anyhow::Result<Self> {
        Err(anyhow::Error::new(Unsupported(
            "Tray is only supported on Windows".into(),
        )))
    }

    #[cfg(windows)]
    pub fn set_shown(&mut self, shown: bool) {
        self.0.set_shown(shown);
    }

    #[cfg(not(windows))]
    pub fn set_shown(&mut self, _shown: bool) {}

    #[cfg(windows)]
    pub fn set_now(&mut self, song: Option<(&str, &str)>, playing: bool) {
        self.0.set_now(song, playing);
    }

    #[cfg(not(windows))]
    pub fn set_now(&mut self, _song: Option<(&str, &str)>, _playing: bool) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tooltip_fits_windows() {
        assert_eq!(format_tooltip(None), "YouRust");
        assert_eq!(format_tooltip(Some(("", ""))), "YouRust");
        assert_eq!(format_tooltip(Some(("Magnetic", ""))), "YouRust\nMagnetic");
        assert_eq!(
            format_tooltip(Some(("Magnetic", "ILLIT"))),
            "YouRust\nMagnetic — ILLIT"
        );
        let fits = "a".repeat(127 - 8);
        assert_eq!(
            format_tooltip(Some((&fits, ""))),
            format!("YouRust\n{fits}")
        );
        assert_eq!(
            format_tooltip(Some((&"a".repeat(200), ""))),
            format!("YouRust\n{}…", "a".repeat(118))
        );
        // Emoji are two UTF-16 code units; truncation must keep them whole.
        let emoji = format_tooltip(Some((&"😀".repeat(100), "")));
        assert!(emoji.starts_with("YouRust\n"));
        assert!(emoji.ends_with('…'));
        assert!(emoji.encode_utf16().count() <= 127);
        // No trailing space left before ellipsis.
        let spaced = format_tooltip(Some((
            &format!("{} {}", "a".repeat(117), "b".repeat(20)),
            "",
        )));
        assert_eq!(spaced, format!("YouRust\n{}…", "a".repeat(117)));
    }

    #[test]
    fn menu_song_stays_narrow() {
        let idle = format_menu_song(None);
        assert!(!idle.is_empty());

        let pair = ("Rock & Roll".to_owned(), "A&B".to_owned());
        assert_eq!(format_menu_song(Some(&pair)), "Rock && Roll — A&&B");

        let fits = ("a".repeat(60), String::new());
        assert_eq!(format_menu_song(Some(&fits)), "a".repeat(60));

        let long = ("a".repeat(200), String::new());
        assert_eq!(
            format_menu_song(Some(&long)),
            format!("{}…", "a".repeat(59))
        );

        let family = "👨‍👩‍👧";
        assert_eq!(
            format_menu_song(Some(&(family.repeat(100), String::new()))),
            format!("{}…", family.repeat(59))
        );
        let accented = "e\u{301}";
        assert_eq!(
            format_menu_song(Some(&(accented.repeat(100), String::new()))),
            format!("{}…", accented.repeat(59))
        );
        let spaced = (
            format!("{} b{}", "a".repeat(58), "c".repeat(50)),
            String::new(),
        );
        assert_eq!(
            format_menu_song(Some(&spaced)),
            format!("{}…", "a".repeat(58))
        );
    }

    #[test]
    fn fill_utf16_fixed_handles_unicode_and_surrogates() {
        let mut ascii = [0u16; 16];
        fill_utf16_fixed(&mut ascii, "YouRust");
        let end = ascii.iter().position(|&c| c == 0).unwrap();
        assert_eq!(String::from_utf16(&ascii[..end]).unwrap(), "YouRust");

        let mut small = [0u16; 6];
        fill_utf16_fixed(&mut small, "Hi🎵🎵🎵");
        assert_eq!(small[5], 0);
        let end = small.iter().position(|&c| c == 0).unwrap();
        let decoded = String::from_utf16(&small[..end]).unwrap();
        assert!(decoded.ends_with('…'));

        let mut tiny = [1u16; 1];
        fill_utf16_fixed(&mut tiny, "abc");
        assert_eq!(tiny, [0]);
    }

    #[test]
    fn rgba_to_bgra_swaps_red_and_blue() {
        assert_eq!(
            rgba_to_bgra(&[10, 20, 30, 255, 1, 2, 3, 128]),
            vec![30, 20, 10, 255, 3, 2, 1, 128]
        );
    }

    #[test]
    fn command_queue_fifo_and_drain() {
        let _ = take();
        push_cmd(Cmd::PlayPause);
        push_cmd(Cmd::Next);
        push_cmd(Cmd::Toggle);
        assert_eq!(take(), vec![Cmd::PlayPause, Cmd::Next, Cmd::Toggle]);
        assert!(take().is_empty());
    }

    #[test]
    fn double_click_time_is_clamped() {
        let d = double_click_time();
        assert!(d >= Duration::from_millis(150));
        assert!(d <= Duration::from_millis(1000));
    }

    #[cfg(windows)]
    #[test]
    fn creates_hicon_for_the_default_and_classic_icons() {
        for id in [crate::appicon::DEFAULT_ICON, crate::appicon::CLASSIC] {
            let hicon = win::create_hicon(crate::appicon::get(id))
                .unwrap_or_else(|| panic!("{id} icon should produce an HICON"));
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::DestroyIcon(hicon);
            }
        }
    }
}
