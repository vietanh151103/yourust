//! Lightweight HTTP transport abstraction backed by Windows WinHTTP.

use crate::SourceError;

/// UTF-8 HTTP response returned by [`HttpTransport::post_json`].
#[derive(Debug, Clone)]
pub struct HttpResponse {
    pub status: u16,
    pub body: String,
}

/// Binary HTTP response returned by [`HttpTransport::get_bytes`].
#[derive(Debug, Clone)]
pub struct HttpBytesResponse {
    pub status: u16,
    pub bytes: Vec<u8>,
}

/// Pluggable HTTP transport so YouTube Music parsing and caching can be unit-tested offline.
pub trait HttpTransport: Send + Sync {
    /// Sends an HTTP POST request with a UTF-8 JSON body.
    fn post_json(
        &self,
        url: &str,
        headers: &[(&str, &str)],
        body: &str,
    ) -> Result<HttpResponse, SourceError>;

    /// Sends an HTTP GET request and returns raw bytes.
    fn get_bytes(
        &self,
        url: &str,
        headers: &[(&str, &str)],
    ) -> Result<HttpBytesResponse, SourceError>;
}

#[cfg(windows)]
mod winhttp_impl {
    use super::{HttpBytesResponse, HttpResponse, HttpTransport};
    use crate::SourceError;
    use std::collections::HashMap;
    use std::ffi::{c_void, OsStr};
    use std::mem::size_of;
    use std::os::windows::ffi::OsStrExt;
    use std::sync::{Mutex, OnceLock};
    use windows::core::{HSTRING, PCWSTR, PWSTR};
    use windows::Win32::Networking::WinHttp::{
        WinHttpAddRequestHeaders, WinHttpCloseHandle, WinHttpConnect, WinHttpCrackUrl, WinHttpOpen,
        WinHttpOpenRequest, WinHttpQueryDataAvailable, WinHttpQueryHeaders, WinHttpReadData,
        WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetTimeouts, URL_COMPONENTS,
        WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_ADDREQ_FLAG_ADD, WINHTTP_ADDREQ_FLAG_REPLACE,
        WINHTTP_FLAG_SECURE, WINHTTP_OPEN_REQUEST_FLAGS, WINHTTP_QUERY_CONTENT_LENGTH,
        WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE,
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

    struct SendHandle(*mut c_void);
    unsafe impl Send for SendHandle {}
    unsafe impl Sync for SendHandle {}

    static SESSION_POOL: OnceLock<Mutex<HashMap<String, SendHandle>>> = OnceLock::new();

    fn open_session_handle(ua: &str) -> Result<*mut c_void, SourceError> {
        let agent = HSTRING::from(ua);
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
            return Err(SourceError::Http(format!(
                "WinHttpOpen failed: {}",
                std::io::Error::last_os_error()
            )));
        }
        Ok(session_raw)
    }

    fn get_or_open_session(ua: &str) -> Result<(*mut c_void, Option<HandleGuard>), SourceError> {
        let pool = SESSION_POOL.get_or_init(|| Mutex::new(HashMap::new()));
        let mut guard = pool.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(existing) = guard.get(ua) {
            return Ok((existing.0, None));
        }
        if guard.len() >= 16 {
            drop(guard);
            let raw = open_session_handle(ua)?;
            return Ok((raw, Some(HandleGuard(raw))));
        }
        let raw = open_session_handle(ua)?;
        guard.insert(ua.to_string(), SendHandle(raw));
        Ok((raw, None))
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

    fn crack_url(url: &str) -> Result<ParsedUrl, SourceError> {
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
                .map_err(|e| SourceError::Http(format!("WinHttpCrackUrl failed: {e}")))?;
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

    /// Native Windows HTTP/HTTPS transport using WinHTTP (zero external TLS crate dependencies).
    #[derive(Debug, Default, Clone)]
    pub struct WinHttpTransport;

    impl WinHttpTransport {
        pub fn new() -> Self {
            Self
        }

        fn open_and_send(
            &self,
            method: &str,
            url: &str,
            headers: &[(&str, &str)],
            body: Option<&[u8]>,
            read_timeout_ms: i32,
        ) -> Result<(HandleGuard, HandleGuard, u16), SourceError> {
            let parsed = crack_url(url)?;
            let ua = headers
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case("user-agent"))
                .map(|(_, v)| *v)
                .unwrap_or("Mozilla/5.0 (Windows NT 10.0; Win64; x64) YouRust/0.1");
            let (session_raw, _transient_session) = get_or_open_session(ua)?;

            let host_wide = HSTRING::from(parsed.host.as_str());
            let connect_raw = unsafe { WinHttpConnect(session_raw, &host_wide, parsed.port, 0) };
            if connect_raw.is_null() {
                return Err(SourceError::Http(format!(
                    "WinHttpConnect failed: {}",
                    std::io::Error::last_os_error()
                )));
            }
            let connect = HandleGuard(connect_raw);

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
                return Err(SourceError::Http(format!(
                    "WinHttpOpenRequest failed: {}",
                    std::io::Error::last_os_error()
                )));
            }
            let request = HandleGuard(req_raw);

            unsafe {
                let _ = WinHttpSetTimeouts(req_raw, 15_000, 15_000, 30_000, read_timeout_ms);
            }

            if !headers.is_empty() {
                let mut joined = String::new();
                for (name, value) in headers {
                    if name.eq_ignore_ascii_case("user-agent") {
                        continue;
                    }
                    joined.push_str(name);
                    joined.push_str(": ");
                    joined.push_str(value);
                    joined.push_str("\r\n");
                }
                if !joined.is_empty() {
                    let header_wide = to_wide_null(&joined);
                    let header_len = header_wide.len().saturating_sub(1);
                    unsafe {
                        WinHttpAddRequestHeaders(
                            req_raw,
                            &header_wide[..header_len],
                            WINHTTP_ADDREQ_FLAG_ADD | WINHTTP_ADDREQ_FLAG_REPLACE,
                        )
                        .map_err(|e| {
                            SourceError::Http(format!("WinHttpAddRequestHeaders failed: {e}"))
                        })?;
                    }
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
                    .map_err(|e| SourceError::Http(format!("WinHttpSendRequest failed: {e}")))?;
                WinHttpReceiveResponse(req_raw, std::ptr::null_mut()).map_err(|e| {
                    SourceError::Http(format!("WinHttpReceiveResponse failed: {e}"))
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
                .map_err(|e| SourceError::Http(format!("WinHttpQueryHeaders failed: {e}")))?;
            }

            Ok((connect, request, status_code as u16))
        }

        fn execute(
            &self,
            method: &str,
            url: &str,
            headers: &[(&str, &str)],
            body: Option<&[u8]>,
        ) -> Result<(u16, Vec<u8>), SourceError> {
            let (_connect, request, status_code) =
                self.open_and_send(method, url, headers, body, 15_000)?;

            let mut response_bytes = Vec::new();
            loop {
                let mut available: u32 = 0;
                unsafe {
                    WinHttpQueryDataAvailable(request.0, &mut available).map_err(|e| {
                        SourceError::Http(format!("WinHttpQueryDataAvailable failed: {e}"))
                    })?;
                }
                if available == 0 {
                    break;
                }
                let mut chunk = vec![0u8; available as usize];
                let mut read: u32 = 0;
                unsafe {
                    WinHttpReadData(
                        request.0,
                        chunk.as_mut_ptr().cast::<c_void>(),
                        available,
                        &mut read,
                    )
                    .map_err(|e| SourceError::Http(format!("WinHttpReadData failed: {e}")))?;
                }
                if read == 0 {
                    break;
                }
                response_bytes.extend_from_slice(&chunk[..read as usize]);
            }

            Ok((status_code, response_bytes))
        }

        /// Streams an HTTPS/HTTP GET response directly to `dest` using bounded memory and reporting progress.
        pub fn download_to_file(
            &self,
            url: &str,
            headers: &[(&str, &str)],
            dest: &std::path::Path,
            on_progress: &mut dyn FnMut(u64, Option<u64>),
        ) -> Result<u16, SourceError> {
            use std::io::{BufWriter, Write};

            let (_connect, request, status_code) =
                self.open_and_send("GET", url, headers, None, 60_000)?;
            if !(200..300).contains(&status_code) {
                return Ok(status_code);
            }

            let mut cl_buf = [0u16; 32];
            let mut cl_bytes = (cl_buf.len() * size_of::<u16>()) as u32;
            let total_len = unsafe {
                WinHttpQueryHeaders(
                    request.0,
                    WINHTTP_QUERY_CONTENT_LENGTH,
                    PCWSTR::null(),
                    Some(cl_buf.as_mut_ptr().cast::<c_void>()),
                    &mut cl_bytes,
                    std::ptr::null_mut(),
                )
            }
            .ok()
            .and_then(|()| {
                let count = (cl_bytes as usize) / size_of::<u16>();
                String::from_utf16_lossy(&cl_buf[..count.min(cl_buf.len())])
                    .trim_matches('\0')
                    .trim()
                    .parse::<u64>()
                    .ok()
                    .filter(|&n| n > 0)
            });

            if let Some(parent) = dest.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| SourceError::Http(format!("create download dir failed: {e}")))?;
            }
            let file = std::fs::File::create(dest)
                .map_err(|e| SourceError::Http(format!("create download file failed: {e}")))?;
            let mut writer = BufWriter::with_capacity(64 * 1024, file);
            let mut buf = vec![0u8; 64 * 1024];
            let mut written: u64 = 0;

            loop {
                let mut available: u32 = 0;
                unsafe {
                    WinHttpQueryDataAvailable(request.0, &mut available).map_err(|e| {
                        SourceError::Http(format!("WinHttpQueryDataAvailable failed: {e}"))
                    })?;
                }
                if available == 0 {
                    break;
                }
                let to_read = (available as usize).min(buf.len()) as u32;
                let mut read: u32 = 0;
                unsafe {
                    WinHttpReadData(
                        request.0,
                        buf.as_mut_ptr().cast::<c_void>(),
                        to_read,
                        &mut read,
                    )
                    .map_err(|e| SourceError::Http(format!("WinHttpReadData failed: {e}")))?;
                }
                if read == 0 {
                    break;
                }
                writer
                    .write_all(&buf[..read as usize])
                    .map_err(|e| SourceError::Http(format!("write download file failed: {e}")))?;
                written = written.saturating_add(u64::from(read));
                on_progress(written, total_len);
            }
            writer
                .flush()
                .map_err(|e| SourceError::Http(format!("flush download file failed: {e}")))?;

            Ok(status_code)
        }
    }

    impl HttpTransport for WinHttpTransport {
        fn post_json(
            &self,
            url: &str,
            headers: &[(&str, &str)],
            body: &str,
        ) -> Result<HttpResponse, SourceError> {
            let has_ct = headers
                .iter()
                .any(|(k, _)| k.eq_ignore_ascii_case("content-type"));
            let mut merged: Vec<(&str, &str)> =
                Vec::with_capacity(headers.len() + usize::from(!has_ct));
            if !has_ct {
                merged.push(("Content-Type", "application/json; charset=utf-8"));
            }
            merged.extend_from_slice(headers);
            let (status, raw) = self.execute("POST", url, &merged, Some(body.as_bytes()))?;
            let text = String::from_utf8(raw)
                .map_err(|e| SourceError::Http(format!("response body is not valid UTF-8: {e}")))?;
            Ok(HttpResponse { status, body: text })
        }

        fn get_bytes(
            &self,
            url: &str,
            headers: &[(&str, &str)],
        ) -> Result<HttpBytesResponse, SourceError> {
            let (status, bytes) = self.execute("GET", url, headers, None)?;
            Ok(HttpBytesResponse { status, bytes })
        }
    }
}

#[cfg(windows)]
pub use winhttp_impl::WinHttpTransport;
