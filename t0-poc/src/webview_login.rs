use std::cell::RefCell;
use std::error::Error;
use std::ffi::OsStr;
use std::fs;
use std::io::{self, Write};
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::thread;
use std::time::Duration;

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
use windows::Win32::System::Threading::{GetStartupInfoW, STARTUPINFOW};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect, GetMessageW,
    GetSystemMetrics, GetWindowRect, IsWindowVisible, KillTimer, PostMessageW, PostQuitMessage,
    RegisterClassW, SetForegroundWindow, SetTimer, SetWindowPos, SetWindowTextW, ShowWindow,
    TranslateMessage, CS_HREDRAW, CS_VREDRAW, HWND_NOTOPMOST, HWND_TOPMOST, MSG, SM_CXSCREEN,
    SM_CYSCREEN, SWP_SHOWWINDOW, SW_SHOWNORMAL, WINDOW_EX_STYLE, WM_APP, WM_CLOSE, WM_DESTROY,
    WM_SIZE, WM_TIMER, WNDCLASSW, WS_OVERLAPPEDWINDOW, WS_VISIBLE,
};

const LOGIN_URL: &str = "https://music.youtube.com/";
const POLL_TIMER_ID: usize = 1;
const POLL_INTERVAL_MS: u32 = 1500;
const CONFIRM_POLLS_REQUIRED: u32 = 2;
const WM_APP_FINISH: u32 = WM_APP + 1;

fn post_finish(hwnd: HWND) {
    unsafe {
        let _ = PostMessageW(hwnd, WM_APP_FINISH, WPARAM(0), LPARAM(0));
    }
}

fn log_step(msg: &str) {
    println!("[webview-login] {msg}");
    let _ = io::stdout().flush();
}

#[derive(Clone, Debug)]
pub struct NetscapeCookie {
    pub domain: String,
    pub include_subdomains: bool,
    pub path: String,
    pub secure: bool,
    pub expires: i64,
    pub name: String,
    pub value: String,
}

impl NetscapeCookie {
    pub fn to_netscape_line(&self) -> String {
        let include = if self.include_subdomains {
            "TRUE"
        } else {
            "FALSE"
        };
        let secure = if self.secure { "TRUE" } else { "FALSE" };
        format!(
            "{}\t{}\t{}\t{}\t{}\t{}\t{}",
            self.domain, include, self.path, secure, self.expires, self.name, self.value
        )
    }
}

pub fn format_netscape_cookie_file(cookies: &[NetscapeCookie]) -> String {
    let mut out =
        String::from("# Netscape HTTP Cookie File\n# Generated temporarily by YouRust T0\n\n");
    for cookie in cookies {
        out.push_str(&cookie.to_netscape_line());
        out.push('\n');
    }
    out
}

pub fn is_relevant_domain(domain: &str) -> bool {
    let d = domain.trim_start_matches('.').to_ascii_lowercase();
    d == "youtube.com"
        || d.ends_with(".youtube.com")
        || d == "google.com"
        || d.ends_with(".google.com")
        || d == "googlevideo.com"
        || d.ends_with(".googlevideo.com")
        || d == "googleusercontent.com"
        || d.ends_with(".googleusercontent.com")
}

pub fn has_youtube_login_cookies(cookies: &[NetscapeCookie]) -> bool {
    let mut has_login_info = false;
    let mut has_sapisid = false;
    for c in cookies {
        let d = c.domain.trim_start_matches('.').to_ascii_lowercase();
        let is_yt_or_google = d == "youtube.com"
            || d.ends_with(".youtube.com")
            || d == "google.com"
            || d.ends_with(".google.com");
        if !is_yt_or_google || c.value.is_empty() {
            continue;
        }
        match c.name.as_str() {
            "LOGIN_INFO" => has_login_info = true,
            "SAPISID" | "__Secure-3PAPISID" | "__Secure-1PAPISID" => has_sapisid = true,
            _ => {}
        }
    }
    has_login_info && has_sapisid
}

#[derive(Default)]
struct LoginWindowState {
    hwnd: HWND,
    controller: Option<ICoreWebView2Controller>,
    webview: Option<ICoreWebView2>,
    latest_cookies: Vec<NetscapeCookie>,
    signed_in_polls: u32,
    poll_in_flight: bool,
    closing_after_capture: bool,
    init_error: Option<String>,
}

thread_local! {
    static ACTIVE_STATE: RefCell<Option<Rc<RefCell<LoginWindowState>>>> = const { RefCell::new(None) };
}

fn to_wide_null(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(Some(0)).collect()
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

fn read_cookie_list(list: &ICoreWebView2CookieList) -> windows::core::Result<Vec<NetscapeCookie>> {
    let mut count = 0u32;
    unsafe { list.Count(&mut count)? };
    let mut cookies = Vec::with_capacity(count as usize);

    for idx in 0..count {
        let cookie = unsafe { list.GetValueAtIndex(idx)? };

        let mut domain_ptr = PWSTR::null();
        unsafe { cookie.Domain(&mut domain_ptr)? };
        let domain = take_pwstr(domain_ptr);

        if !is_relevant_domain(&domain) {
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

fn trigger_cookie_poll(state_rc: Rc<RefCell<LoginWindowState>>, close_when_done: bool) {
    let (webview, hwnd) = {
        let mut st = state_rc.borrow_mut();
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
        (wv, st.hwnd)
    };

    let current_url = unsafe {
        let mut src = PWSTR::null();
        if webview.Source(&mut src).is_ok() {
            take_pwstr(src)
        } else {
            String::new()
        }
    };
    let on_ytm = current_url.starts_with("https://music.youtube.com");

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
        let mut new_title: Option<&str> = None;

        {
            let mut st = state_cb.borrow_mut();
            st.poll_in_flight = false;

            if result.is_ok() {
                if let Some(cookie_list) = list {
                    if let Ok(cookies) = read_cookie_list(&cookie_list) {
                        let logged_in = has_youtube_login_cookies(&cookies);
                        if !cookies.is_empty() {
                            st.latest_cookies = cookies;
                        }
                        if logged_in && on_ytm {
                            st.signed_in_polls += 1;
                            if st.signed_in_polls == 1 {
                                log_step("Detected signed-in YouTube Music session; confirming...");
                            }
                            new_title =
                                Some("YouRust T0 — Signed in! Capturing session cookies...");
                            if st.signed_in_polls >= CONFIRM_POLLS_REQUIRED {
                                log_step("Sign-in confirmed; closing WebView2 window.");
                                st.closing_after_capture = true;
                                should_destroy = true;
                            }
                        } else {
                            st.signed_in_polls = 0;
                        }
                    }
                }
            }

            if st.closing_after_capture {
                should_destroy = true;
            }
        }

        if let Some(title) = new_title {
            let wide = to_wide_null(title);
            unsafe {
                let _ = SetWindowTextW(hwnd, PCWSTR(wide.as_ptr()));
            }
        }

        if should_destroy {
            // Post asynchronously so WebView2 finishes this COM callback cleanly
            // before the controller is closed and the window is destroyed.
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
            log_step("WM_CLOSE received; performing final cookie check before closing.");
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
            log_step("WM_APP_FINISH received; closing WebView2 controller cleanly.");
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
            log_step("WM_DESTROY received; stopping message loop.");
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
}

pub fn run_webview2_login(user_data_dir: &Path) -> Result<Vec<NetscapeCookie>, Box<dyn Error>> {
    if user_data_dir.exists() {
        remove_dir_with_retries(user_data_dir);
    }
    fs::create_dir_all(user_data_dir)?;

    log_step("Step 1/7: Initializing COM (COINIT_APARTMENTTHREADED) on main thread...");
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
    }

    let result = run_webview2_login_inner(user_data_dir);

    unsafe {
        CoUninitialize();
    }

    thread::sleep(Duration::from_millis(600));
    remove_dir_with_retries(user_data_dir);

    result
}

fn run_webview2_login_inner(user_data_dir: &Path) -> Result<Vec<NetscapeCookie>, Box<dyn Error>> {
    let mut si = STARTUPINFOW {
        cb: std::mem::size_of::<STARTUPINFOW>() as u32,
        ..Default::default()
    };
    unsafe {
        GetStartupInfoW(&mut si);
    }
    let screen_w = unsafe { GetSystemMetrics(SM_CXSCREEN) };
    let screen_h = unsafe { GetSystemMetrics(SM_CYSCREEN) };
    let (x, y, width, height) = compute_centered_rect(screen_w, screen_h);
    log_step(&format!(
        "Step 2/7: STARTUPINFO dwFlags=0x{:X}, wShowWindow={}; primary screen={}x{}; window rect=({x},{y},{width}x{height})",
        si.dwFlags.0, si.wShowWindow, screen_w, screen_h
    ));

    let class_name = to_wide_null("YouRustT0WebViewLoginWindow");
    let title = to_wide_null(
        "YouRust T0 — Sign in to YouTube Music (auto-closes after sign-in, or close window when done)",
    );

    let hinstance = unsafe { GetModuleHandleW(None)? };

    let wc = WNDCLASSW {
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(wnd_proc),
        hInstance: hinstance.into(),
        hbrBackground: HBRUSH((COLOR_WINDOW.0 + 1) as *mut _),
        lpszClassName: PCWSTR(class_name.as_ptr()),
        ..Default::default()
    };

    let atom = unsafe { RegisterClassW(&wc) };
    if atom == 0 {
        return Err("RegisterClassW failed".into());
    }

    let hwnd = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            PCWSTR(class_name.as_ptr()),
            PCWSTR(title.as_ptr()),
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            x,
            y,
            width,
            height,
            HWND::default(),
            None,
            hinstance,
            None,
        )?
    };
    log_step(&format!(
        "Step 3/7: Window created (hwnd={:?}, class_atom={atom})",
        hwnd.0
    ));

    let state_rc = Rc::new(RefCell::new(LoginWindowState {
        hwnd,
        ..Default::default()
    }));

    ACTIVE_STATE.with(|slot| {
        *slot.borrow_mut() = Some(Rc::clone(&state_rc));
    });

    // Call ShowWindow twice so STARTUPINFO.wShowWindow (which can be SW_HIDE from a background
    // shell) only affects the first call, then explicitly position and raise the window.
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
        let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
        let _ = SetWindowPos(hwnd, HWND_TOPMOST, x, y, width, height, SWP_SHOWWINDOW);
        let _ = SetWindowPos(hwnd, HWND_NOTOPMOST, x, y, width, height, SWP_SHOWWINDOW);
        let _ = UpdateWindow(hwnd);
        let _ = SetForegroundWindow(hwnd);
        SetTimer(hwnd, POLL_TIMER_ID, POLL_INTERVAL_MS, None);
    }

    let visible = unsafe { IsWindowVisible(hwnd).as_bool() };
    let mut win_rect = RECT::default();
    let mut client_rect = RECT::default();
    unsafe {
        let _ = GetWindowRect(hwnd, &mut win_rect);
        let _ = GetClientRect(hwnd, &mut client_rect);
    }
    log_step(&format!(
        "Step 4/7: ShowWindow x2 + SetWindowPos + UpdateWindow + SetForegroundWindow -> visible={visible}, win_rect=({},{},{},{}), client_rect=({},{},{},{})",
        win_rect.left,
        win_rect.top,
        win_rect.right,
        win_rect.bottom,
        client_rect.left,
        client_rect.top,
        client_rect.right,
        client_rect.bottom
    ));

    let user_data_hstring = HSTRING::from(user_data_dir.as_os_str());
    let env_state = Rc::clone(&state_rc);
    let env_handler = CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(
        move |err, env: Option<ICoreWebView2Environment>| {
            log_step("Step 6/7: WebView2 environment callback received.");
            if let Err(e) = err {
                log_step(&format!("WebView2 environment error: {e}"));
                env_state.borrow_mut().init_error =
                    Some(format!("Failed to create WebView2 environment: {e}"));
                post_finish(hwnd);
                return Ok(());
            }

            let Some(environment) = env else {
                env_state.borrow_mut().init_error =
                    Some("WebView2 environment returned None.".to_string());
                post_finish(hwnd);
                return Ok(());
            };

            let ctrl_state = Rc::clone(&env_state);
            let ctrl_handler = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(
                move |ctrl_err, ctrl: Option<ICoreWebView2Controller>| {
                    log_step("Step 7/7: WebView2 controller callback received.");
                    if let Err(e) = ctrl_err {
                        log_step(&format!("WebView2 controller error: {e}"));
                        ctrl_state.borrow_mut().init_error =
                            Some(format!("Failed to create WebView2 controller: {e}"));
                        post_finish(hwnd);
                        return Ok(());
                    }

                    let Some(controller) = ctrl else {
                        ctrl_state.borrow_mut().init_error =
                            Some("WebView2 controller returned None.".to_string());
                        post_finish(hwnd);
                        return Ok(());
                    };

                    let mut rect = RECT::default();
                    let bounds_res = unsafe {
                        let _ = GetClientRect(hwnd, &mut rect);
                        controller.SetBounds(rect)
                    };
                    let vis_res = unsafe { controller.SetIsVisible(true) };
                    log_step(&format!(
                        "Controller SetBounds(({},{},{},{}))={:?}, SetIsVisible(true)={:?}",
                        rect.left, rect.top, rect.right, rect.bottom, bounds_res, vis_res
                    ));

                    match unsafe { controller.CoreWebView2() } {
                        Ok(webview) => {
                            let nav_url = HSTRING::from(LOGIN_URL);
                            let nav_res = unsafe { webview.Navigate(&nav_url) };
                            log_step(&format!("CoreWebView2 Navigate({LOGIN_URL})={nav_res:?}"));
                            let mut st = ctrl_state.borrow_mut();
                            st.controller = Some(controller);
                            st.webview = Some(webview);
                        }
                        Err(e) => {
                            ctrl_state.borrow_mut().init_error =
                                Some(format!("Failed to get CoreWebView2: {e}"));
                            post_finish(hwnd);
                        }
                    }

                    Ok(())
                },
            ));

            if let Err(e) = unsafe { environment.CreateCoreWebView2Controller(hwnd, &ctrl_handler) }
            {
                log_step(&format!("CreateCoreWebView2Controller call failed: {e}"));
                env_state.borrow_mut().init_error =
                    Some(format!("CreateCoreWebView2Controller failed: {e}"));
                post_finish(hwnd);
            }

            Ok(())
        },
    ));

    log_step("Step 5/7: Calling CreateCoreWebView2EnvironmentWithOptions...");
    unsafe {
        CreateCoreWebView2EnvironmentWithOptions(
            PCWSTR::null(),
            PCWSTR(user_data_hstring.as_ptr()),
            None,
            &env_handler,
        )?;
    }

    log_step("Entering Win32 message loop on main thread (waiting for user sign-in)...");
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
    if let Some(err) = &st.init_error {
        return Err(err.clone().into());
    }

    if !has_youtube_login_cookies(&st.latest_cookies) {
        return Err(
            "Sign-in was not completed (required YouTube/Google authentication cookies were not found)."
                .into(),
        );
    }

    Ok(st.latest_cookies.clone())
}

pub fn app_local_data_dir() -> Result<PathBuf, Box<dyn Error>> {
    let base =
        std::env::var_os("LOCALAPPDATA").ok_or("LOCALAPPDATA environment variable is not set")?;
    let dir = PathBuf::from(base).join("yourust");
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn netscape_line_formatting() {
        let cookie = NetscapeCookie {
            domain: ".youtube.com".to_string(),
            include_subdomains: true,
            path: "/".to_string(),
            secure: true,
            expires: 1_800_000_000,
            name: "TEST_COOKIE".to_string(),
            value: "dummy_val".to_string(),
        };
        assert_eq!(
            cookie.to_netscape_line(),
            ".youtube.com\tTRUE\t/\tTRUE\t1800000000\tTEST_COOKIE\tdummy_val"
        );
    }

    #[test]
    fn centered_rect_stays_inside_primary_screen() {
        let (x, y, w, h) = compute_centered_rect(1920, 1080);
        assert!(x >= 20 && y >= 20);
        assert_eq!((w, h), (1100, 760));
        assert!(x + w <= 1920 && y + h <= 1080);

        let (x2, y2, w2, h2) = compute_centered_rect(1024, 768);
        assert!(x2 >= 20 && y2 >= 20);
        assert!(x2 + w2 <= 1024 && y2 + h2 <= 768);
    }

    #[test]
    fn domain_filtering_and_login_detection() {
        assert!(is_relevant_domain(".youtube.com"));
        assert!(is_relevant_domain("music.youtube.com"));
        assert!(is_relevant_domain(".google.com"));
        assert!(!is_relevant_domain("example.com"));

        let cookies = vec![
            NetscapeCookie {
                domain: ".youtube.com".to_string(),
                include_subdomains: true,
                path: "/".to_string(),
                secure: true,
                expires: 0,
                name: "LOGIN_INFO".to_string(),
                value: "present".to_string(),
            },
            NetscapeCookie {
                domain: ".youtube.com".to_string(),
                include_subdomains: true,
                path: "/".to_string(),
                secure: true,
                expires: 0,
                name: "SAPISID".to_string(),
                value: "present".to_string(),
            },
        ];
        assert!(has_youtube_login_cookies(&cookies));
    }
}
