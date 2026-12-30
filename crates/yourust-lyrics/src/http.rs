//! Pluggable HTTP client abstraction backed by WinHTTP on Windows and `ureq` on Linux/macOS.

use crate::model::LyricsError;

/// Abstract HTTP transport so lyrics providers can be unit-tested offline.
pub trait LyricsHttpClient: Send + Sync {
    /// Performs an HTTP GET request and returns `(status_code, utf8_body)`.
    fn get_text(&self, url: &str, headers: &[(&str, &str)]) -> Result<(u16, String), LyricsError>;

    /// Performs an HTTP POST request with a UTF-8 body and returns `(status_code, utf8_body)`.
    fn post_text(
        &self,
        url: &str,
        headers: &[(&str, &str)],
        body: &str,
    ) -> Result<(u16, String), LyricsError>;
}

#[cfg(windows)]
mod winhttp_impl {
    use super::LyricsHttpClient;
    use crate::model::LyricsError;
    use std::ffi::{c_void, OsStr};
    use std::mem::size_of;
    use std::os::windows::ffi::OsStrExt;
    use windows::core::{HSTRING, PCWSTR, PWSTR};
    use windows::Win32::Networking::WinHttp::{
        WinHttpAddRequestHeaders, WinHttpCloseHandle, WinHttpConnect, WinHttpCrackUrl, WinHttpOpen,
        WinHttpOpenRequest, WinHttpQueryDataAvailable, WinHttpQueryHeaders, WinHttpReadData,
        WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetTimeouts, URL_COMPONENTS,
        WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_ADDREQ_FLAG_ADD, WINHTTP_ADDREQ_FLAG_REPLACE,
        WINHTTP_FLAG_SECURE, WINHTTP_OPEN_REQUEST_FLAGS, WINHTTP_QUERY_FLAG_NUMBER,
        WINHTTP_QUERY_STATUS_CODE,
    };

    struct HandleGuard(*mut c_void);

    impl Drop for HandleGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    let _ = WinHttpCloseHandle(self.0);
                }
            }
        }
    }

    struct ParsedUrl {
        host: String,
        path_and_query: String,
        port: u16,
        is_https: bool,
    }

    fn to_wide_null(s: &str) -> Vec<u16> {
        OsStr::new(s).encode_wide().chain(Some(0)).collect()
    }

    fn crack_url(url: &str) -> Result<ParsedUrl, LyricsError> {
        let wide: Vec<u16> = OsStr::new(url).encode_wide().collect();
        let mut host_buf = vec![0u16; wide.len() + 1];
        let mut path_buf = vec![0u16; wide.len() + 1];
        let mut extra_buf = vec![0u16; wide.len() + 1];

        let mut comps = URL_COMPONENTS {
            dwStructSize: size_of::<URL_COMPONENTS>() as u32,
            lpszHostName: PWSTR(host_buf.as_mut_ptr()),
            dwHostNameLength: host_buf.len() as u32,
            lpszUrlPath: PWSTR(path_buf.as_mut_ptr()),
            dwUrlPathLength: path_buf.len() as u32,
            lpszExtraInfo: PWSTR(extra_buf.as_mut_ptr()),
            dwExtraInfoLength: extra_buf.len() as u32,
            ..Default::default()
        };

        unsafe {
            WinHttpCrackUrl(&wide, 0, &mut comps)
                .map_err(|e| LyricsError::Http(format!("WinHttpCrackUrl failed: {e}")))?;
        }

        let host = String::from_utf16_lossy(&host_buf[..comps.dwHostNameLength as usize]);
        let path = String::from_utf16_lossy(&path_buf[..comps.dwUrlPathLength as usize]);
        let extra = String::from_utf16_lossy(&extra_buf[..comps.dwExtraInfoLength as usize]);
        let mut path_and_query = format!("{path}{extra}");
        if path_and_query.is_empty() {
            path_and_query.push('/');
        }

        let is_https = comps.nScheme.0 == 2;
        let port = if comps.nPort != 0 {
            comps.nPort
        } else if is_https {
            443
        } else {
            80
        };

        Ok(ParsedUrl {
            host,
            path_and_query,
            port,
            is_https,
        })
    }

    /// Native Windows HTTP/HTTPS client powered by WinHTTP.
    #[derive(Debug, Default, Clone)]
    pub struct WinHttpLyricsClient;

    impl WinHttpLyricsClient {
        pub fn new() -> Self {
            Self
        }

        fn execute(
            &self,
            method: &str,
            url: &str,
            headers: &[(&str, &str)],
            body: Option<&[u8]>,
        ) -> Result<(u16, String), LyricsError> {
            let parsed = crack_url(url)?;
            let agent = HSTRING::from("YouRust/0.1 (Windows NT 10.0; Win64; x64)");

            let session_raw = unsafe {
                WinHttpOpen(
                    &agent,
                    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                    PCWSTR::null(),
                    PCWSTR::null(),
                    0,
                )
            };
            if session_raw.is_null() {
                return Err(LyricsError::Http(format!(
                    "WinHttpOpen failed: {}",
                    std::io::Error::last_os_error()
                )));
            }
            let _session = HandleGuard(session_raw);

            let host_wide = HSTRING::from(parsed.host.as_str());
            let connect_raw = unsafe { WinHttpConnect(session_raw, &host_wide, parsed.port, 0) };
            if connect_raw.is_null() {
                return Err(LyricsError::Http(format!(
                    "WinHttpConnect failed: {}",
                    std::io::Error::last_os_error()
                )));
            }
            let _connect = HandleGuard(connect_raw);

            let method_wide = HSTRING::from(method);
            let path_wide = HSTRING::from(parsed.path_and_query.as_str());
            let flags = if parsed.is_https {
                WINHTTP_FLAG_SECURE
            } else {
                WINHTTP_OPEN_REQUEST_FLAGS(0)
            };

            let req_raw = unsafe {
                WinHttpOpenRequest(
                    connect_raw,
                    &method_wide,
                    &path_wide,
                    PCWSTR::null(),
                    PCWSTR::null(),
                    std::ptr::null(),
                    flags,
                )
            };
            if req_raw.is_null() {
                return Err(LyricsError::Http(format!(
                    "WinHttpOpenRequest failed: {}",
                    std::io::Error::last_os_error()
                )));
            }
            let _request = HandleGuard(req_raw);

            unsafe {
                let _ = WinHttpSetTimeouts(req_raw, 10_000, 10_000, 10_000, 10_000);
            }

            if !headers.is_empty() {
                let mut joined = String::new();
                for (name, value) in headers {
                    joined.push_str(name);
                    joined.push_str(": ");
                    joined.push_str(value);
                    joined.push_str("\r\n");
                }
                let header_wide = to_wide_null(&joined);
                let header_len = header_wide.len().saturating_sub(1);
                unsafe {
                    WinHttpAddRequestHeaders(
                        req_raw,
                        &header_wide[..header_len],
                        WINHTTP_ADDREQ_FLAG_ADD | WINHTTP_ADDREQ_FLAG_REPLACE,
                    )
                    .map_err(|e| {
                        LyricsError::Http(format!("WinHttpAddRequestHeaders failed: {e}"))
                    })?;
                }
            }

            let (body_ptr, body_len) = match body {
                Some(bytes) if !bytes.is_empty() => {
                    (Some(bytes.as_ptr().cast::<c_void>()), bytes.len() as u32)
                }
                _ => (None, 0),
            };

            unsafe {
                WinHttpSendRequest(req_raw, None, body_ptr, body_len, body_len, 0)
                    .map_err(|e| LyricsError::Http(format!("WinHttpSendRequest failed: {e}")))?;
                WinHttpReceiveResponse(req_raw, std::ptr::null_mut()).map_err(|e| {
                    LyricsError::Http(format!("WinHttpReceiveResponse failed: {e}"))
                })?;
            }

            let mut status_code: u32 = 0;
            let mut status_len: u32 = size_of::<u32>() as u32;
            unsafe {
                WinHttpQueryHeaders(
                    req_raw,
                    WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                    PCWSTR::null(),
                    Some((&mut status_code as *mut u32).cast::<c_void>()),
                    &mut status_len,
                    std::ptr::null_mut(),
                )
                .map_err(|e| LyricsError::Http(format!("WinHttpQueryHeaders failed: {e}")))?;
            }

            let mut response_bytes = Vec::new();
            loop {
                let mut available: u32 = 0;
                unsafe {
                    WinHttpQueryDataAvailable(req_raw, &mut available).map_err(|e| {
                        LyricsError::Http(format!("WinHttpQueryDataAvailable failed: {e}"))
                    })?;
                }
                if available == 0 {
                    break;
                }
                let mut chunk = vec![0u8; available as usize];
                let mut read: u32 = 0;
                unsafe {
                    WinHttpReadData(
                        req_raw,
                        chunk.as_mut_ptr().cast::<c_void>(),
                        available,
                        &mut read,
                    )
                    .map_err(|e| LyricsError::Http(format!("WinHttpReadData failed: {e}")))?;
                }
                if read == 0 {
                    break;
                }
                response_bytes.extend_from_slice(&chunk[..read as usize]);
            }

            let text = String::from_utf8(response_bytes)
                .map_err(|e| LyricsError::Http(format!("response body is not valid UTF-8: {e}")))?;
            Ok((status_code as u16, text))
        }
    }

    impl LyricsHttpClient for WinHttpLyricsClient {
        fn get_text(
            &self,
            url: &str,
            headers: &[(&str, &str)],
        ) -> Result<(u16, String), LyricsError> {
            self.execute("GET", url, headers, None)
        }

        fn post_text(
            &self,
            url: &str,
            headers: &[(&str, &str)],
            body: &str,
        ) -> Result<(u16, String), LyricsError> {
            self.execute("POST", url, headers, Some(body.as_bytes()))
        }
    }
}

#[cfg(windows)]
pub use winhttp_impl::WinHttpLyricsClient;
#[cfg(windows)]
pub type DefaultLyricsHttpClient = WinHttpLyricsClient;

#[cfg(not(windows))]
mod ureq_impl {
    use super::LyricsHttpClient;
    use crate::model::LyricsError;
    use std::sync::OnceLock;
    use std::time::Duration;

    fn shared_agent() -> &'static ureq::Agent {
        static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
        AGENT.get_or_init(|| {
            ureq::AgentBuilder::new()
                .timeout_connect(Duration::from_secs(10))
                .timeout_read(Duration::from_secs(10))
                .build()
        })
    }

    /// Cross-platform HTTP/HTTPS lyrics client backed by `ureq` on Linux and macOS.
    #[derive(Debug, Default, Clone)]
    pub struct UreqLyricsClient;

    impl UreqLyricsClient {
        pub fn new() -> Self {
            Self
        }

        fn execute(
            &self,
            method: &str,
            url: &str,
            headers: &[(&str, &str)],
            body: Option<&str>,
        ) -> Result<(u16, String), LyricsError> {
            let mut req = shared_agent().request(method, url);
            let has_ua = headers
                .iter()
                .any(|(k, _)| k.eq_ignore_ascii_case("user-agent"));
            if !has_ua {
                req = req.set("User-Agent", "YouRust/2.3");
            }
            for &(k, v) in headers {
                req = req.set(k, v);
            }
            let res = match body {
                Some(text) if !text.is_empty() => req.send_string(text),
                _ => req.call(),
            };
            let resp = match res {
                Ok(resp) => resp,
                Err(ureq::Error::Status(_, resp)) => resp,
                Err(ureq::Error::Transport(e)) => return Err(LyricsError::Http(e.to_string())),
            };
            let status = resp.status();
            let text = resp
                .into_string()
                .map_err(|e| LyricsError::Http(format!("response read failed: {e}")))?;
            Ok((status, text))
        }
    }

    impl LyricsHttpClient for UreqLyricsClient {
        fn get_text(
            &self,
            url: &str,
            headers: &[(&str, &str)],
        ) -> Result<(u16, String), LyricsError> {
            self.execute("GET", url, headers, None)
        }

        fn post_text(
            &self,
            url: &str,
            headers: &[(&str, &str)],
            body: &str,
        ) -> Result<(u16, String), LyricsError> {
            self.execute("POST", url, headers, Some(body))
        }
    }
}

#[cfg(not(windows))]
pub use ureq_impl::UreqLyricsClient;
#[cfg(not(windows))]
pub type DefaultLyricsHttpClient = UreqLyricsClient;
