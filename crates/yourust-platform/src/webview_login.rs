//! Isolated, ephemeral WebView2 window used solely during YouTube Music sign-in.

use crate::cookies::{has_youtube_login_cookies, is_relevant_domain, NetscapeCookie};
use crate::AuthError;
use log::{debug, warn};
use std::cell::RefCell;
use std::ffi::OsStr;
use std::fs;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::rc::Rc;
use std::thread;
use std::time::{Duration, Instant};
use webview2_com::Microsoft::Web::WebView2::Win32::{
    CreateCoreWebView2EnvironmentWithOptions, ICoreWebView2, ICoreWebView2Controller,
    ICoreWebView2CookieList, ICoreWebView2Environment, ICoreWebView2_2,
};
use webview2_com::{
    take_pwstr, CreateCoreWebView2ControllerCompletedHandler,
    CreateCoreWebView2EnvironmentCompletedHandler, GetCookiesCompletedHandler,
};
use windows::core::{Interface, HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::{BOOL, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{UpdateWindow, COLOR_WINDOW, HBRUSH};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect, GetMessageW,
    GetSystemMetrics, KillTimer, PostMessageW, PostQuitMessage, RegisterClassW,
    SetForegroundWindow, SetTimer, SetWindowPos, SetWindowTextW, ShowWindow, TranslateMessage,
    CS_HREDRAW, CS_VREDRAW, HWND_NOTOPMOST, HWND_TOPMOST, MSG, SM_CXSCREEN, SM_CYSCREEN,
    SWP_SHOWWINDOW, SW_SHOWNORMAL, WINDOW_EX_STYLE, WM_APP, WM_CLOSE, WM_DESTROY, WM_SIZE,
    WM_TIMER, WNDCLASSW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_OVERLAPPEDWINDOW, WS_POPUP,
    WS_VISIBLE,
};

const LOGIN_URL: &str = "https://accounts.google.com/ServiceLogin?service=youtube&uilel=3&passive=true&continue=https%3A%2F%2Fwww.youtube.com%2Fsignin%3Faction_handle_signin%3Dtrue%26app%3Ddesktop%26next%3Dhttps%253A%252F%252Fmusic.youtube.com%252F";
const YTM_HOME_URL: &str = "https://music.youtube.com/";
const SPOTIFY_LOGIN_URL: &str =
    "https://accounts.spotify.com/en/login?continue=https%3A%2F%2Fopen.spotify.com%2F";
const POLL_TIMER_ID: usize = 1;
const POLL_INTERVAL_MS: u32 = 1500;
const SPOTIFY_POLL_INTERVAL_MS: u32 = 1000;
const SILENT_POLL_INTERVAL_MS: u32 = 500;
const SILENT_REFRESH_TIMEOUT: Duration = Duration::from_secs(8);
const CONFIRM_POLLS_REQUIRED: u32 = 2;
const SILENT_CONFIRM_POLLS_REQUIRED: u32 = 3;
const WM_APP_FINISH: u32 = WM_APP + 1;

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum LoginTarget {
    #[default]
    Google,
    GoogleSilentRefresh,
    Spotify,
}

/// Localized titles shown on the WebView2 sign-in window.
#[derive(Debug, Clone)]
pub struct LoginWindowTitles {
    pub title: String,
    pub signed_in_title: String,
}

#[derive(Default)]
struct LoginWindowState {
    target: LoginTarget,
    hwnd: HWND,
    titles: Option<LoginWindowTitles>,
    controller: Option<ICoreWebView2Controller>,
    webview: Option<ICoreWebView2>,
    latest_cookies: Vec<NetscapeCookie>,
    spotify_sp_dc: Option<String>,
    signed_in_polls: u32,
    poll_in_flight: bool,
    closing_after_capture: bool,
    aborted: bool,
    deadline: Option<Instant>,
    init_error: Option<String>,
}

thread_local! {
    static ACTIVE_STATE: RefCell<Option<Rc<RefCell<LoginWindowState>>>> = const { RefCell::new(None) };
}

fn to_wide_null(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(Some(0)).collect()
}

fn post_finish(hwnd: HWND) {
    unsafe {
        let _ = PostMessageW(hwnd, WM_APP_FINISH, WPARAM(0), LPARAM(0));
    }
}

fn compute_centered_rect(screen_w: i32, screen_h: i32) -> (i32, i32, i32, i32) {
    let sw = if screen_w >= 400 { screen_w } else { 1280 };
    let sh = if screen_h >= 300 { screen_h } else { 800 };
    let width = 1100.min(sw - 80).max(480);
    let height = 760.min(sh - 80).max(400);
    let x = ((sw - width) / 2).max(20);
    let y = ((sh - height) / 2).max(20);
    (x, y, width, height)
}

fn read_cookie_list(
    list: &ICoreWebView2CookieList,
    target: LoginTarget,
) -> windows::core::Result<Vec<NetscapeCookie>> {
    let mut count = 0u32;
    unsafe { list.Count(&mut count)? };
    let mut cookies = Vec::with_capacity(count as usize);

    for idx in 0..count {
        let cookie = unsafe { list.GetValueAtIndex(idx)? };

        let mut domain_ptr = PWSTR::null();
        unsafe { cookie.Domain(&mut domain_ptr)? };
        let domain = take_pwstr(domain_ptr);

        let keep = match target {
            LoginTarget::Google | LoginTarget::GoogleSilentRefresh => is_relevant_domain(&domain),
            LoginTarget::Spotify => is_spotify_domain(&domain),
        };
        if !keep {
            continue;
        }

        let mut name_ptr = PWSTR::null();
        unsafe { cookie.Name(&mut name_ptr)? };
        let name = take_pwstr(name_ptr);

        let mut value_ptr = PWSTR::null();
        unsafe { cookie.Value(&mut value_ptr)? };
        let value = take_pwstr(value_ptr);

        let mut path_ptr = PWSTR::null();
        unsafe { cookie.Path(&mut path_ptr)? };
        let path = take_pwstr(path_ptr);

        let mut is_secure = BOOL::from(false);
        unsafe { cookie.IsSecure(&mut is_secure)? };

        let mut is_session = BOOL::from(false);
        unsafe { cookie.IsSession(&mut is_session)? };

        let mut expires_f64 = 0.0f64;
        unsafe { cookie.Expires(&mut expires_f64)? };

        let expires = if is_session.as_bool() || !expires_f64.is_finite() || expires_f64 <= 0.0 {
            0
        } else {
            expires_f64 as i64
        };

        let include_subdomains = domain.starts_with('.');

        cookies.push(NetscapeCookie {
            domain,
            include_subdomains,
            path,
            secure: is_secure.as_bool(),
            expires,
            name,
            value,
        });
    }

    Ok(cookies)
}

fn is_spotify_domain(domain: &str) -> bool {
    let clean = domain.trim().trim_start_matches('.').to_ascii_lowercase();
    clean == "spotify.com" || clean.ends_with(".spotify.com")
}

fn is_signed_in_spotify_url(url: &str) -> bool {
    url.starts_with("https://open.spotify.com")
        && !url.contains("accounts.spotify.com")
        && !url.contains("/login")
}

fn extract_spotify_sp_dc(cookies: &[NetscapeCookie]) -> Option<String> {
    cookies
        .iter()
        .find(|c| is_spotify_domain(&c.domain) && c.name == "sp_dc" && !c.value.trim().is_empty())
        .map(|c| c.value.trim().to_owned())
}

fn is_signed_in_ytm_url(url: &str) -> bool {
    url.starts_with("https://music.youtube.com")
        && !url.contains("accounts.google.com")
        && !url.contains("/signin")
        && !url.contains("ServiceLogin")
        && !url.contains("channel_switcher")
}

fn trigger_cookie_poll(state_rc: Rc<RefCell<LoginWindowState>>, close_when_done: bool) {
    let (webview, hwnd, target) = {
        let mut st = state_rc.borrow_mut();
        if st.deadline.is_some_and(|dl| Instant::now() >= dl) {
            st.closing_after_capture = true;
            let h = st.hwnd;
            drop(st);
            post_finish(h);
            return;
        }
        if st.closing_after_capture || (st.poll_in_flight && !close_when_done) {
            return;
        }
        let Some(wv) = st.webview.clone() else {
            if close_when_done {
                let h = st.hwnd;
                drop(st);
                post_finish(h);
            }
            return;
        };
        st.poll_in_flight = true;
        if close_when_done {
            st.closing_after_capture = true;
        }
        (wv, st.hwnd, st.target)
    };

    let current_url = unsafe {
        let mut src = PWSTR::null();
        if webview.Source(&mut src).is_ok() {
            take_pwstr(src)
        } else {
            String::new()
        }
    };
    if target == LoginTarget::GoogleSilentRefresh
        && current_url.contains("accounts.google.com")
        && (current_url.contains("ServiceLogin") || current_url.contains("/signin"))
    {
        let mut st = state_rc.borrow_mut();
        st.aborted = true;
        st.closing_after_capture = true;
        st.poll_in_flight = false;
        drop(st);
        post_finish(hwnd);
        return;
    }
    let on_target_home = match target {
        LoginTarget::Google | LoginTarget::GoogleSilentRefresh => {
            is_signed_in_ytm_url(&current_url)
        }
        LoginTarget::Spotify => is_signed_in_spotify_url(&current_url),
    };

    let Ok(webview2) = webview.cast::<ICoreWebView2_2>() else {
        let mut st = state_rc.borrow_mut();
        st.poll_in_flight = false;
        if close_when_done {
            drop(st);
            post_finish(hwnd);
        }
        return;
    };

    let Ok(cookie_mgr) = (unsafe { webview2.CookieManager() }) else {
        let mut st = state_rc.borrow_mut();
        st.poll_in_flight = false;
        if close_when_done {
            drop(st);
            post_finish(hwnd);
        }
        return;
    };

    let state_cb = Rc::clone(&state_rc);
    let handler = GetCookiesCompletedHandler::create(Box::new(move |result, list| {
        let mut should_destroy = false;
        let mut new_title: Option<String> = None;

        {
            let mut st = state_cb.borrow_mut();
            st.poll_in_flight = false;

            if result.is_ok() {
                if let Some(cookie_list) = list {
                    if let Ok(cookies) = read_cookie_list(&cookie_list, target) {
                        match target {
                            LoginTarget::Google => {
                                let logged_in = has_youtube_login_cookies(&cookies);
                                if !cookies.is_empty() {
                                    st.latest_cookies = cookies;
                                }
                                if logged_in && on_target_home {
                                    st.signed_in_polls += 1;
                                    new_title =
                                        st.titles.as_ref().map(|t| t.signed_in_title.clone());
                                    if st.signed_in_polls >= CONFIRM_POLLS_REQUIRED {
                                        st.closing_after_capture = true;
                                        should_destroy = true;
                                    }
                                } else {
                                    st.signed_in_polls = 0;
                                }
                            }
                            LoginTarget::GoogleSilentRefresh => {
                                let logged_in = has_youtube_login_cookies(&cookies);
                                if logged_in && on_target_home {
                                    st.latest_cookies = cookies;
                                    st.signed_in_polls += 1;
                                    if st.signed_in_polls >= SILENT_CONFIRM_POLLS_REQUIRED {
                                        st.closing_after_capture = true;
                                        should_destroy = true;
                                    }
                                } else {
                                    st.signed_in_polls = 0;
                                }
                            }
                            LoginTarget::Spotify => {
                                if let Some(sp_dc) = extract_spotify_sp_dc(&cookies) {
                                    st.spotify_sp_dc = Some(sp_dc);
                                    if on_target_home {
                                        st.signed_in_polls += 1;
                                        new_title =
                                            st.titles.as_ref().map(|t| t.signed_in_title.clone());
                                        if st.signed_in_polls >= CONFIRM_POLLS_REQUIRED {
                                            st.closing_after_capture = true;
                                            should_destroy = true;
                                        }
                                    } else {
                                        st.signed_in_polls = 0;
                                    }
                                } else {
                                    st.signed_in_polls = 0;
                                }
                            }
                        }
                    }
                }
            }

            if st.closing_after_capture {
                should_destroy = true;
            }
        }

        if let Some(title) = new_title {
            let wide = to_wide_null(&title);
            unsafe {
                let _ = SetWindowTextW(hwnd, PCWSTR(wide.as_ptr()));
            }
        }

        if should_destroy {
            post_finish(hwnd);
        }

        Ok(())
    }));

    if unsafe { cookie_mgr.GetCookies(PCWSTR::null(), &handler) }.is_err() {
        let mut st = state_rc.borrow_mut();
        st.poll_in_flight = false;
        if close_when_done {
            drop(st);
            post_finish(hwnd);
        }
    }
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_SIZE => {
            ACTIVE_STATE.with(|slot| {
                if let Some(state_rc) = slot.borrow().as_ref() {
                    if let Some(controller) = state_rc.borrow().controller.as_ref() {
                        let mut rect = RECT::default();
                        if GetClientRect(hwnd, &mut rect).is_ok() {
                            let _ = controller.SetBounds(rect);
                        }
                    }
                }
            });
            LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == POLL_TIMER_ID {
                let state_opt = ACTIVE_STATE.with(|slot| slot.borrow().clone());
                if let Some(state_rc) = state_opt {
                    trigger_cookie_poll(state_rc, false);
                }
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            let state_opt = ACTIVE_STATE.with(|slot| slot.borrow().clone());
            if let Some(state_rc) = state_opt {
                let already_closing = state_rc.borrow().closing_after_capture;
                if !already_closing && state_rc.borrow().webview.is_some() {
                    trigger_cookie_poll(state_rc, true);
                    return LRESULT(0);
                }
            }
            let _ = DestroyWindow(hwnd);
            LRESULT(0)
        }
        WM_APP_FINISH => {
            let _ = KillTimer(hwnd, POLL_TIMER_ID);
            ACTIVE_STATE.with(|slot| {
                if let Some(state_rc) = slot.borrow().as_ref() {
                    let mut st = state_rc.borrow_mut();
                    st.webview = None;
                    if let Some(ctrl) = st.controller.take() {
                        let _ = ctrl.Close();
                    }
                }
            });
            let _ = DestroyWindow(hwnd);
            LRESULT(0)
        }
        WM_DESTROY => {
            let _ = KillTimer(hwnd, POLL_TIMER_ID);
            ACTIVE_STATE.with(|slot| {
                if let Some(state_rc) = slot.borrow().as_ref() {
                    let mut st = state_rc.borrow_mut();
                    st.webview = None;
                    if let Some(ctrl) = st.controller.take() {
                        let _ = ctrl.Close();
                    }
                }
            });
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn remove_dir_with_retries(dir: &Path) {
    for _ in 0..15 {
        if !dir.exists() {
            return;
        }
        if fs::remove_dir_all(dir).is_ok() {
            return;
        }
        thread::sleep(Duration::from_millis(200));
    }
    if dir.exists() {
        warn!("WebView2 temporary user data directory still exists after retries");
    }
}

/// Opens a dedicated WebView2 window for YouTube Music sign-in, captures cookies, and closes WebView2.
///
/// The isolated app-private `user_data_dir` is preserved until logout so Google DBSC
/// session-binding keys remain valid for silent token refresh across app restarts.
pub fn run_webview2_login(user_data_dir: &Path) -> Result<Vec<NetscapeCookie>, AuthError> {
    run_webview2_login_with_titles(
        user_data_dir,
        LoginWindowTitles {
            title: "YouRust — Sign in to YouTube Music".to_string(),
            signed_in_title: "YouRust — Signed in! Saving session…".to_string(),
        },
    )
}

/// Opens a dedicated WebView2 window for YouTube Music sign-in using caller-localized window titles.
pub fn run_webview2_login_with_titles(
    user_data_dir: &Path,
    titles: LoginWindowTitles,
) -> Result<Vec<NetscapeCookie>, AuthError> {
    let (cookies, _) = run_webview2_session(LoginTarget::Google, user_data_dir, Some(titles))?;
    Ok(cookies)
}

/// Runs an offscreen, hidden, non-activating WebView2 session against the preserved app-private
/// `user_data_dir` so Edge WebView2 DBSC can refresh expired Google/YouTube Music cookies.
pub fn run_webview2_silent_refresh(user_data_dir: &Path) -> Result<Vec<NetscapeCookie>, AuthError> {
    if !user_data_dir.is_dir() {
        return Err(AuthError::NotCompleted);
    }
    let dir = user_data_dir.to_path_buf();
    let handle = thread::Builder::new()
        .name("yourust-wv2-refresh".into())
        .spawn(move || run_webview2_session(LoginTarget::GoogleSilentRefresh, &dir, None))
        .map_err(|e| AuthError::WebView(format!("failed to spawn silent refresh thread: {e}")))?;
    let (cookies, _) = handle
        .join()
        .map_err(|_| AuthError::WebView("silent refresh thread panicked".to_string()))??;
    Ok(cookies)
}

/// Opens a dedicated WebView2 window for Spotify sign-in, captures the `sp_dc` cookie, closes WebView2, and removes temp data.
pub fn run_spotify_webview2_login(user_data_dir: &Path) -> Result<String, AuthError> {
    run_spotify_webview2_login_with_titles(
        user_data_dir,
        LoginWindowTitles {
            title: "YouRust — Sign in to Spotify".to_string(),
            signed_in_title: "YouRust — Signed in to Spotify! Closing…".to_string(),
        },
    )
}

/// Opens a dedicated WebView2 window for Spotify sign-in using caller-localized window titles.
pub fn run_spotify_webview2_login_with_titles(
    user_data_dir: &Path,
    titles: LoginWindowTitles,
) -> Result<String, AuthError> {
    let (_, sp_dc) = run_webview2_session(LoginTarget::Spotify, user_data_dir, Some(titles))?;
    sp_dc.ok_or(AuthError::NotCompleted)
}

fn run_webview2_session(
    target: LoginTarget,
    user_data_dir: &Path,
    titles: Option<LoginWindowTitles>,
) -> Result<(Vec<NetscapeCookie>, Option<String>), AuthError> {
    let ephemeral_profile = target == LoginTarget::Spotify;
    if ephemeral_profile && user_data_dir.exists() {
        remove_dir_with_retries(user_data_dir);
    }
    fs::create_dir_all(user_data_dir)?;

    debug!("initializing COM STA for WebView2 session");
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED)
            .ok()
            .map_err(|e| AuthError::WebView(format!("CoInitializeEx failed: {e}")))?;
    }

    let result = run_webview2_login_inner(target, user_data_dir, titles);

    unsafe {
        CoUninitialize();
    }

    if ephemeral_profile {
        // Allow msedgewebview2 subprocesses to exit before deleting the temporary profile folder.
        thread::sleep(Duration::from_millis(600));
        remove_dir_with_retries(user_data_dir);
    }

    result
}

fn run_webview2_login_inner(
    target: LoginTarget,
    user_data_dir: &Path,
    titles: Option<LoginWindowTitles>,
) -> Result<(Vec<NetscapeCookie>, Option<String>), AuthError> {
    let is_silent = target == LoginTarget::GoogleSilentRefresh;
    let screen_w = unsafe { GetSystemMetrics(SM_CXSCREEN) };
    let screen_h = unsafe { GetSystemMetrics(SM_CYSCREEN) };
    let (x, y, width, height) = if is_silent {
        (-32000, -32000, 320, 240)
    } else {
        compute_centered_rect(screen_w, screen_h)
    };

    let (class_str, default_title, start_url, poll_ms) = match target {
        LoginTarget::Google => (
            "YouRustWebViewLoginWindow",
            "YouRust — Sign in to YouTube Music",
            LOGIN_URL,
            POLL_INTERVAL_MS,
        ),
        LoginTarget::GoogleSilentRefresh => (
            "YouRustWebViewSilentRefreshWindow",
            "YouRust",
            YTM_HOME_URL,
            SILENT_POLL_INTERVAL_MS,
        ),
        LoginTarget::Spotify => (
            "YouRustSpotifyWebViewLoginWindow",
            "YouRust — Sign in to Spotify",
            SPOTIFY_LOGIN_URL,
            SPOTIFY_POLL_INTERVAL_MS,
        ),
    };
    let class_name = to_wide_null(class_str);
    let title_str = titles
        .as_ref()
        .map(|t| t.title.as_str())
        .unwrap_or(default_title);
    let title = to_wide_null(title_str);

    let hinstance = unsafe {
        GetModuleHandleW(None)
            .map_err(|e| AuthError::WebView(format!("GetModuleHandleW failed: {e}")))?
    };

    let wc = WNDCLASSW {
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(wnd_proc),
        hInstance: hinstance.into(),
        hbrBackground: HBRUSH((COLOR_WINDOW.0 + 1) as *mut _),
        lpszClassName: PCWSTR(class_name.as_ptr()),
        ..Default::default()
    };

    unsafe {
        RegisterClassW(&wc);
    }

    let (ex_style, style) = if is_silent {
        (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, WS_POPUP)
    } else {
        (WINDOW_EX_STYLE::default(), WS_OVERLAPPEDWINDOW | WS_VISIBLE)
    };

    let hwnd = unsafe {
        CreateWindowExW(
            ex_style,
            PCWSTR(class_name.as_ptr()),
            PCWSTR(title.as_ptr()),
            style,
            x,
            y,
            width,
            height,
            HWND::default(),
            None,
            hinstance,
            None,
        )
        .map_err(|e| AuthError::WebView(format!("CreateWindowExW failed: {e}")))?
    };

    let state_rc = Rc::new(RefCell::new(LoginWindowState {
        target,
        hwnd,
        titles,
        deadline: is_silent.then(|| Instant::now() + SILENT_REFRESH_TIMEOUT),
        ..Default::default()
    }));

    ACTIVE_STATE.with(|slot| {
        *slot.borrow_mut() = Some(Rc::clone(&state_rc));
    });

    unsafe {
        if !is_silent {
            let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
            let _ = SetWindowPos(hwnd, HWND_TOPMOST, x, y, width, height, SWP_SHOWWINDOW);
            let _ = SetWindowPos(hwnd, HWND_NOTOPMOST, x, y, width, height, SWP_SHOWWINDOW);
            let _ = UpdateWindow(hwnd);
            let _ = SetForegroundWindow(hwnd);
        }
        SetTimer(hwnd, POLL_TIMER_ID, poll_ms, None);
    }

    let user_data_hstring = HSTRING::from(user_data_dir.as_os_str());
    let env_state = Rc::clone(&state_rc);
    let env_handler = CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(
        move |err, env: Option<ICoreWebView2Environment>| {
            if let Err(e) = err {
                env_state.borrow_mut().init_error =
                    Some(format!("WebView2 environment failed: {e}"));
                post_finish(hwnd);
                return Ok(());
            }

            let Some(environment) = env else {
                env_state.borrow_mut().init_error =
                    Some("WebView2 environment returned None".to_string());
                post_finish(hwnd);
                return Ok(());
            };

            let ctrl_state = Rc::clone(&env_state);
            let ctrl_handler = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(
                move |ctrl_err, ctrl: Option<ICoreWebView2Controller>| {
                    if let Err(e) = ctrl_err {
                        ctrl_state.borrow_mut().init_error =
                            Some(format!("WebView2 controller failed: {e}"));
                        post_finish(hwnd);
                        return Ok(());
                    }

                    let Some(controller) = ctrl else {
                        ctrl_state.borrow_mut().init_error =
                            Some("WebView2 controller returned None".to_string());
                        post_finish(hwnd);
                        return Ok(());
                    };

                    let mut rect = RECT::default();
                    unsafe {
                        let _ = GetClientRect(hwnd, &mut rect);
                        let _ = controller.SetBounds(rect);
                        let _ = controller.SetIsVisible(true);
                    }

                    match unsafe { controller.CoreWebView2() } {
                        Ok(webview) => {
                            let nav_url = HSTRING::from(start_url);
                            let _ = unsafe { webview.Navigate(&nav_url) };
                            let mut st = ctrl_state.borrow_mut();
                            st.controller = Some(controller);
                            st.webview = Some(webview);
                        }
                        Err(e) => {
                            ctrl_state.borrow_mut().init_error =
                                Some(format!("CoreWebView2 lookup failed: {e}"));
                            post_finish(hwnd);
                        }
                    }

                    Ok(())
                },
            ));

            if let Err(e) = unsafe { environment.CreateCoreWebView2Controller(hwnd, &ctrl_handler) }
            {
                env_state.borrow_mut().init_error =
                    Some(format!("CreateCoreWebView2Controller failed: {e}"));
                post_finish(hwnd);
            }

            Ok(())
        },
    ));

    unsafe {
        CreateCoreWebView2EnvironmentWithOptions(
            PCWSTR::null(),
            PCWSTR(user_data_hstring.as_ptr()),
            None,
            &env_handler,
        )
        .map_err(|e| {
            AuthError::WebView(format!(
                "CreateCoreWebView2EnvironmentWithOptions failed: {e}"
            ))
        })?;
    }

    let mut msg = MSG::default();
    unsafe {
        while GetMessageW(&mut msg, HWND::default(), 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    ACTIVE_STATE.with(|slot| {
        *slot.borrow_mut() = None;
    });

    let st = state_rc.borrow();
    if let Some(ref err) = st.init_error {
        return Err(AuthError::WebView(err.clone()));
    }

    match target {
        LoginTarget::Google => {
            if !has_youtube_login_cookies(&st.latest_cookies) {
                return Err(AuthError::NotCompleted);
            }
            debug!(
                "captured {} relevant login cookies",
                st.latest_cookies.len()
            );
            Ok((st.latest_cookies.clone(), None))
        }
        LoginTarget::GoogleSilentRefresh => {
            if st.aborted || !has_youtube_login_cookies(&st.latest_cookies) {
                return Err(AuthError::NotCompleted);
            }
            debug!(
                "silently refreshed {} relevant login cookies",
                st.latest_cookies.len()
            );
            Ok((st.latest_cookies.clone(), None))
        }
        LoginTarget::Spotify => {
            let Some(ref sp_dc) = st.spotify_sp_dc else {
                return Err(AuthError::NotCompleted);
            };
            debug!("captured Spotify session cookie");
            Ok((Vec::new(), Some(sp_dc.clone())))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn login_url_opens_google_signin_redirecting_to_youtube_music() {
        assert!(LOGIN_URL.starts_with("https://accounts.google.com/ServiceLogin"));
        assert!(LOGIN_URL.contains("service=youtube"));
        assert!(LOGIN_URL.contains("music.youtube.com"));
    }

    #[test]
    fn signed_in_ytm_url_rejects_google_signin_and_channel_switcher_pages() {
        assert!(!is_signed_in_ytm_url(LOGIN_URL));
        assert!(!is_signed_in_ytm_url(
            "https://accounts.google.com/v3/signin/identifier"
        ));
        assert!(!is_signed_in_ytm_url(
            "https://www.youtube.com/signin?action_handle_signin=true"
        ));
        assert!(!is_signed_in_ytm_url(
            "https://music.youtube.com/channel_switcher"
        ));
        assert!(is_signed_in_ytm_url("https://music.youtube.com/"));
        assert!(is_signed_in_ytm_url("https://music.youtube.com/library"));
    }

    #[test]
    fn spotify_login_helpers_validate_domain_url_and_sp_dc() {
        assert!(is_spotify_domain(".spotify.com"));
        assert!(is_spotify_domain("open.spotify.com"));
        assert!(!is_spotify_domain("evilspotify.com"));

        assert!(!is_signed_in_spotify_url(SPOTIFY_LOGIN_URL));
        assert!(!is_signed_in_spotify_url(
            "https://accounts.spotify.com/en/status"
        ));
        assert!(!is_signed_in_spotify_url("https://open.spotify.com/login"));
        assert!(is_signed_in_spotify_url("https://open.spotify.com/"));
        assert!(is_signed_in_spotify_url(
            "https://open.spotify.com/collection/tracks"
        ));

        let cookies = vec![
            NetscapeCookie {
                domain: ".evil.com".into(),
                include_subdomains: true,
                path: "/".into(),
                secure: true,
                expires: 0,
                name: "sp_dc".into(),
                value: "wrong".into(),
            },
            NetscapeCookie {
                domain: ".spotify.com".into(),
                include_subdomains: true,
                path: "/".into(),
                secure: true,
                expires: 0,
                name: "sp_dc".into(),
                value: "valid-cookie".into(),
            },
        ];
        assert_eq!(
            extract_spotify_sp_dc(&cookies).as_deref(),
            Some("valid-cookie")
        );
    }
}
