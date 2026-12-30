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

/// Full HTTP response including raw `Set-Cookie` headers returned by [`HttpTransport::send_request`].
#[derive(Debug, Clone)]
pub struct HttpFullResponse {
    pub status: u16,
    pub bytes: Vec<u8>,
    pub set_cookies: Vec<String>,
}

/// Response metadata returned before streaming an HTTP body via [`HttpTransport::stream_bytes_with_meta`].
#[derive(Debug, Clone, Default)]
pub struct HttpStreamMeta {
    pub status: u16,
    pub content_length: Option<u64>,
    pub content_range_total: Option<u64>,
    pub accept_ranges: bool,
}

/// Parses total resource length from an HTTP `Content-Range` header value.
///
/// Examples:
/// - `"bytes 0-65535/1234567"` -> `Some(1234567)`
/// - `"bytes */1234"` -> `Some(1234)`
/// - `"bytes 0-65535/*"` -> `None`
pub fn parse_content_range_total(header_val: &str) -> Option<u64> {
    let (_, total_part) = header_val.trim().rsplit_once('/')?;
    let total = total_part.trim();
    if total.is_empty() || total == "*" {
        return None;
    }
    total.parse::<u64>().ok().filter(|&n| n > 0)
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

    /// Streams an HTTP GET response, reporting header metadata via `on_meta` before invoking
    /// `on_chunk` for each received body slice. Returning `false` from either callback aborts
    /// the transfer cleanly.
    fn stream_bytes_with_meta(
        &self,
        url: &str,
        headers: &[(&str, &str)],
        on_meta: &mut dyn FnMut(&HttpStreamMeta) -> bool,
        on_chunk: &mut dyn FnMut(&[u8]) -> bool,
    ) -> Result<HttpStreamMeta, SourceError> {
        let resp = self.get_bytes(url, headers)?;
        let meta = HttpStreamMeta {
            status: resp.status,
            content_length: (!resp.bytes.is_empty()).then_some(resp.bytes.len() as u64),
            content_range_total: None,
            accept_ranges: false,
        };
        if !(200..300).contains(&meta.status) {
            let _ = on_meta(&meta);
            return Ok(meta);
        }
        if !on_meta(&meta) {
            return Ok(meta);
        }
        if !resp.bytes.is_empty() {
            let _ = on_chunk(&resp.bytes);
        }
        Ok(meta)
    }

    /// Sends a generic HTTP request, optionally disabling automatic cookie jars and returning
    /// any `Set-Cookie` headers received from the server.
    fn send_request(
        &self,
        method: &str,
        url: &str,
        headers: &[(&str, &str)],
        body: Option<&[u8]>,
        _disable_auto_cookies: bool,
    ) -> Result<HttpFullResponse, SourceError> {
        if method.eq_ignore_ascii_case("POST") {
            let text_body = body
                .map(std::str::from_utf8)
                .transpose()
                .map_err(|e| SourceError::Http(format!("request body is not UTF-8: {e}")))?
                .unwrap_or("");
            let resp = self.post_json(url, headers, text_body)?;
            Ok(HttpFullResponse {
                status: resp.status,
                bytes: resp.body.into_bytes(),
                set_cookies: Vec::new(),
            })
        } else {
            let resp = self.get_bytes(url, headers)?;
            Ok(HttpFullResponse {
                status: resp.status,
                bytes: resp.bytes,
                set_cookies: Vec::new(),
            })
        }
    }
}

#[cfg(windows)]
mod winhttp_impl {
    use super::{
        parse_content_range_total, HttpBytesResponse, HttpFullResponse, HttpResponse,
        HttpStreamMeta, HttpTransport,
    };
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
        WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetOption, WinHttpSetTimeouts,
        URL_COMPONENTS, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_ADDREQ_FLAG_ADD,
        WINHTTP_ADDREQ_FLAG_REPLACE, WINHTTP_DECOMPRESSION_FLAG_DEFLATE,
        WINHTTP_DECOMPRESSION_FLAG_GZIP, WINHTTP_DISABLE_COOKIES, WINHTTP_FLAG_SECURE,
        WINHTTP_OPEN_REQUEST_FLAGS, WINHTTP_OPTION_DECOMPRESSION, WINHTTP_OPTION_DISABLE_FEATURE,
        WINHTTP_OPTION_ENABLE_HTTP_PROTOCOL, WINHTTP_OPTION_MAX_CONNS_PER_1_0_SERVER,
        WINHTTP_OPTION_MAX_CONNS_PER_SERVER, WINHTTP_PROTOCOL_FLAG_HTTP2,
        WINHTTP_QUERY_ACCEPT_RANGES, WINHTTP_QUERY_CONTENT_LENGTH, WINHTTP_QUERY_CONTENT_RANGE,
        WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_SET_COOKIE, WINHTTP_QUERY_STATUS_CODE,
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

    type ConnectKey = (String, String, u16);
    static SESSION_POOL: OnceLock<Mutex<HashMap<String, SendHandle>>> = OnceLock::new();
    static CONNECT_POOL: OnceLock<Mutex<HashMap<ConnectKey, SendHandle>>> = OnceLock::new();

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
        unsafe {
            let http2 = WINHTTP_PROTOCOL_FLAG_HTTP2.to_ne_bytes();
            let _ = WinHttpSetOption(
                Some(session_raw.cast_const()),
                WINHTTP_OPTION_ENABLE_HTTP_PROTOCOL,
                Some(&http2),
            );
            let max_conns = 16u32.to_ne_bytes();
            let _ = WinHttpSetOption(
                Some(session_raw.cast_const()),
                WINHTTP_OPTION_MAX_CONNS_PER_SERVER,
                Some(&max_conns),
            );
            let _ = WinHttpSetOption(
                Some(session_raw.cast_const()),
                WINHTTP_OPTION_MAX_CONNS_PER_1_0_SERVER,
                Some(&max_conns),
            );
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

    fn open_connect_handle(
        session_raw: *mut c_void,
        host: &str,
        port: u16,
    ) -> Result<*mut c_void, SourceError> {
        let host_wide = HSTRING::from(host);
        let connect_raw = unsafe { WinHttpConnect(session_raw, &host_wide, port, 0) };
        if connect_raw.is_null() {
            return Err(SourceError::Http(format!(
                "WinHttpConnect failed: {}",
                std::io::Error::last_os_error()
            )));
        }
        Ok(connect_raw)
    }

    fn get_or_open_connect(
        ua: &str,
        session_raw: *mut c_void,
        session_is_pooled: bool,
        host: &str,
        port: u16,
    ) -> Result<(*mut c_void, Option<HandleGuard>), SourceError> {
        if !session_is_pooled {
            let raw = open_connect_handle(session_raw, host, port)?;
            return Ok((raw, Some(HandleGuard(raw))));
        }
        let key = (ua.to_string(), host.to_string(), port);
        let pool = CONNECT_POOL.get_or_init(|| Mutex::new(HashMap::new()));
        let mut guard = pool.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(existing) = guard.get(&key) {
            return Ok((existing.0, None));
        }
        if guard.len() >= 64 {
            drop(guard);
            let raw = open_connect_handle(session_raw, host, port)?;
            return Ok((raw, Some(HandleGuard(raw))));
        }
        let raw = open_connect_handle(session_raw, host, port)?;
        guard.insert(key, SendHandle(raw));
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

        #[allow(clippy::too_many_arguments)]
        fn open_and_send_opts(
            &self,
            method: &str,
            url: &str,
            headers: &[(&str, &str)],
            body: Option<&[u8]>,
            read_timeout_ms: i32,
            decompress: bool,
            disable_auto_cookies: bool,
        ) -> Result<(Option<HandleGuard>, Option<HandleGuard>, HandleGuard, u16), SourceError>
        {
            let parsed = crack_url(url)?;
            let ua = headers
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case("user-agent"))
                .map(|(_, v)| *v)
                .unwrap_or("Mozilla/5.0 (Windows NT 10.0; Win64; x64) YouRust/0.1");
            let (session_raw, transient_session) = get_or_open_session(ua)?;
            let (connect_raw, transient_connect) = get_or_open_connect(
                ua,
                session_raw,
                transient_session.is_none(),
                parsed.host.as_str(),
                parsed.port,
            )?;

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
                if decompress {
                    let flags = (WINHTTP_DECOMPRESSION_FLAG_GZIP
                        | WINHTTP_DECOMPRESSION_FLAG_DEFLATE)
                        .to_ne_bytes();
                    let _ = WinHttpSetOption(
                        Some(req_raw.cast_const()),
                        WINHTTP_OPTION_DECOMPRESSION,
                        Some(&flags),
                    );
                }
                if disable_auto_cookies {
                    let disable_flags = WINHTTP_DISABLE_COOKIES.to_ne_bytes();
                    let _ = WinHttpSetOption(
                        Some(req_raw.cast_const()),
                        WINHTTP_OPTION_DISABLE_FEATURE,
                        Some(&disable_flags),
                    );
                }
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

            Ok((
                transient_session,
                transient_connect,
                request,
                status_code as u16,
            ))
        }

        fn open_and_send(
            &self,
            method: &str,
            url: &str,
            headers: &[(&str, &str)],
            body: Option<&[u8]>,
            read_timeout_ms: i32,
            decompress: bool,
        ) -> Result<(Option<HandleGuard>, Option<HandleGuard>, HandleGuard, u16), SourceError>
        {
            self.open_and_send_opts(
                method,
                url,
                headers,
                body,
                read_timeout_ms,
                decompress,
                false,
            )
        }

        fn read_response_body(request: &HandleGuard) -> Result<Vec<u8>, SourceError> {
            let mut cl: u32 = 0;
            let mut cl_len: u32 = size_of::<u32>() as u32;
            let prealloc = unsafe {
                WinHttpQueryHeaders(
                    request.0,
                    WINHTTP_QUERY_CONTENT_LENGTH | WINHTTP_QUERY_FLAG_NUMBER,
                    PCWSTR::null(),
                    Some((&mut cl as *mut u32).cast::<c_void>()),
                    &mut cl_len,
                    std::ptr::null_mut(),
                )
            }
            .ok()
            .map_or(0, |()| (cl as usize).min(4 * 1024 * 1024));

            let mut response_bytes = Vec::with_capacity(prealloc);
            let mut scratch = vec![0u8; 32 * 1024];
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
                let to_read = (available as usize).min(scratch.len()) as u32;
                let mut read: u32 = 0;
                unsafe {
                    WinHttpReadData(
                        request.0,
                        scratch.as_mut_ptr().cast::<c_void>(),
                        to_read,
                        &mut read,
                    )
                    .map_err(|e| SourceError::Http(format!("WinHttpReadData failed: {e}")))?;
                }
                if read == 0 {
                    break;
                }
                response_bytes.extend_from_slice(&scratch[..read as usize]);
            }

            Ok(response_bytes)
        }

        fn read_set_cookies(request: &HandleGuard) -> Vec<String> {
            let mut cookies = Vec::new();
            let mut index: u32 = 0;
            let mut buf = vec![0u16; 1024];
            for _ in 0..64 {
                let mut byte_len = (buf.len() * size_of::<u16>()) as u32;
                let res = unsafe {
                    WinHttpQueryHeaders(
                        request.0,
                        WINHTTP_QUERY_SET_COOKIE,
                        PCWSTR::null(),
                        Some(buf.as_mut_ptr().cast::<c_void>()),
                        &mut byte_len,
                        &mut index,
                    )
                };
                if res.is_err() {
                    break;
                }
                let chars = (byte_len as usize) / size_of::<u16>();
                if chars == 0 || chars > buf.len() {
                    break;
                }
                let val = String::from_utf16_lossy(&buf[..chars]);
                let trimmed = val.trim_end_matches('\0').trim();
                if !trimmed.is_empty() {
                    cookies.push(trimmed.to_string());
                }
            }
            cookies
        }

        fn execute(
            &self,
            method: &str,
            url: &str,
            headers: &[(&str, &str)],
            body: Option<&[u8]>,
            decompress: bool,
        ) -> Result<(u16, Vec<u8>), SourceError> {
            let (_session, _connect, request, status_code) =
                self.open_and_send(method, url, headers, body, 15_000, decompress)?;
            let response_bytes = Self::read_response_body(&request)?;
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

            let (_session, _connect, request, status_code) =
                self.open_and_send("GET", url, headers, None, 60_000, false)?;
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

        fn read_header_string(request: &HandleGuard, query_id: u32) -> Option<String> {
            let mut buf = [0u16; 256];
            let mut byte_len = (buf.len() * size_of::<u16>()) as u32;
            unsafe {
                WinHttpQueryHeaders(
                    request.0,
                    query_id,
                    PCWSTR::null(),
                    Some(buf.as_mut_ptr().cast::<c_void>()),
                    &mut byte_len,
                    std::ptr::null_mut(),
                )
            }
            .ok()?;
            let count = (byte_len as usize) / size_of::<u16>();
            let text = String::from_utf16_lossy(&buf[..count.min(buf.len())]);
            let trimmed = text.trim_matches('\0').trim();
            (!trimmed.is_empty()).then(|| trimmed.to_string())
        }

        fn read_stream_meta(request: &HandleGuard, status: u16) -> HttpStreamMeta {
            let content_length = Self::read_header_string(request, WINHTTP_QUERY_CONTENT_LENGTH)
                .and_then(|s| s.parse::<u64>().ok());
            let content_range_total =
                Self::read_header_string(request, WINHTTP_QUERY_CONTENT_RANGE)
                    .and_then(|s| parse_content_range_total(&s));
            let accept_ranges = Self::read_header_string(request, WINHTTP_QUERY_ACCEPT_RANGES)
                .is_some_and(|s| s.eq_ignore_ascii_case("bytes"))
                || status == 206;
            HttpStreamMeta {
                status,
                content_length,
                content_range_total,
                accept_ranges,
            }
        }

        /// Streams an HTTP GET response in chunks, invoking `on_chunk` for each received slice.
        /// Returning `false` from `on_chunk` aborts the transfer cleanly.
        pub fn stream_bytes<F>(
            &self,
            url: &str,
            headers: &[(&str, &str)],
            mut on_chunk: F,
        ) -> Result<u16, SourceError>
        where
            F: FnMut(&[u8]) -> bool,
        {
            let meta = <Self as HttpTransport>::stream_bytes_with_meta(
                self,
                url,
                headers,
                &mut |_| true,
                &mut on_chunk,
            )?;
            Ok(meta.status)
        }
    }

    impl HttpTransport for WinHttpTransport {
        fn stream_bytes_with_meta(
            &self,
            url: &str,
            headers: &[(&str, &str)],
            on_meta: &mut dyn FnMut(&HttpStreamMeta) -> bool,
            on_chunk: &mut dyn FnMut(&[u8]) -> bool,
        ) -> Result<HttpStreamMeta, SourceError> {
            let (_session, _connect, request, status_code) =
                self.open_and_send("GET", url, headers, None, 20_000, false)?;
            let meta = Self::read_stream_meta(&request, status_code);
            if !(200..300).contains(&status_code) {
                let _ = on_meta(&meta);
                return Ok(meta);
            }
            if !on_meta(&meta) {
                return Ok(meta);
            }

            let mut buf = vec![0u8; 32 * 1024];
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
                if !on_chunk(&buf[..read as usize]) {
                    break;
                }
            }

            Ok(meta)
        }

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
            let (status, raw) = self.execute("POST", url, &merged, Some(body.as_bytes()), true)?;
            let text = String::from_utf8(raw)
                .map_err(|e| SourceError::Http(format!("response body is not valid UTF-8: {e}")))?;
            Ok(HttpResponse { status, body: text })
        }

        fn get_bytes(
            &self,
            url: &str,
            headers: &[(&str, &str)],
        ) -> Result<HttpBytesResponse, SourceError> {
            let (status, bytes) = self.execute("GET", url, headers, None, false)?;
            Ok(HttpBytesResponse { status, bytes })
        }

        fn send_request(
            &self,
            method: &str,
            url: &str,
            headers: &[(&str, &str)],
            body: Option<&[u8]>,
            disable_auto_cookies: bool,
        ) -> Result<HttpFullResponse, SourceError> {
            let (_session, _connect, request, status) = self.open_and_send_opts(
                method,
                url,
                headers,
                body,
                20_000,
                true,
                disable_auto_cookies,
            )?;
            let set_cookies = Self::read_set_cookies(&request);
            let bytes = Self::read_response_body(&request)?;
            Ok(HttpFullResponse {
                status,
                bytes,
                set_cookies,
            })
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn session_and_connect_pools_reuse_handles_without_leaking() {
            let ua = "YouRust-PoolTest/1.0";
            let (s1, g_s1) = get_or_open_session(ua).expect("first session handle");
            let (s2, g_s2) = get_or_open_session(ua).expect("second session handle");
            assert!(!s1.is_null());
            assert_eq!(s1, s2);
            assert!(g_s1.is_none());
            assert!(g_s2.is_none());

            let (c1, g_c1) =
                get_or_open_connect(ua, s1, true, "music.youtube.com", 443).expect("first connect");
            let (c2, g_c2) = get_or_open_connect(ua, s2, true, "music.youtube.com", 443)
                .expect("second connect");
            assert!(!c1.is_null());
            assert_eq!(c1, c2);
            assert!(g_c1.is_none());
            assert!(g_c2.is_none());
        }
    }
}

#[cfg(windows)]
pub use winhttp_impl::WinHttpTransport;
#[cfg(windows)]
pub type DefaultHttpTransport = WinHttpTransport;

#[cfg(not(windows))]
mod ureq_impl {
    use super::{
        parse_content_range_total, HttpBytesResponse, HttpFullResponse, HttpResponse,
        HttpStreamMeta, HttpTransport,
    };
    use crate::SourceError;
    use std::io::{BufWriter, Read, Write};
    use std::sync::OnceLock;
    use std::time::Duration;

    fn shared_agent() -> &'static ureq::Agent {
        static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
        AGENT.get_or_init(|| {
            ureq::AgentBuilder::new()
                .timeout_connect(Duration::from_secs(15))
                .timeout_read(Duration::from_secs(20))
                .build()
        })
    }

    /// Cross-platform HTTP/HTTPS transport backed by `ureq` on Linux and macOS.
    #[derive(Debug, Default, Clone)]
    pub struct UreqTransport;

    impl UreqTransport {
        pub fn new() -> Self {
            Self
        }

        fn build_request(method: &str, url: &str, headers: &[(&str, &str)]) -> ureq::Request {
            let mut req = shared_agent().request(method, url);
            let has_ua = headers
                .iter()
                .any(|(k, _)| k.eq_ignore_ascii_case("user-agent"));
            if !has_ua {
                req = req.set("User-Agent", "Mozilla/5.0 YouRust/2.3");
            }
            for &(k, v) in headers {
                req = req.set(k, v);
            }
            req
        }

        fn call(
            method: &str,
            url: &str,
            headers: &[(&str, &str)],
            body: Option<&[u8]>,
        ) -> Result<ureq::Response, SourceError> {
            let req = Self::build_request(method, url, headers);
            let res = match body {
                Some(bytes) if !bytes.is_empty() => req.send_bytes(bytes),
                _ => req.call(),
            };
            match res {
                Ok(resp) => Ok(resp),
                Err(ureq::Error::Status(_, resp)) => Ok(resp),
                Err(ureq::Error::Transport(e)) => Err(SourceError::Http(e.to_string())),
            }
        }

        fn read_meta(resp: &ureq::Response) -> HttpStreamMeta {
            let status = resp.status();
            let content_length = resp
                .header("content-length")
                .and_then(|s| s.trim().parse::<u64>().ok());
            let content_range_total = resp
                .header("content-range")
                .and_then(parse_content_range_total);
            let accept_ranges = resp
                .header("accept-ranges")
                .is_some_and(|s| s.trim().eq_ignore_ascii_case("bytes"))
                || status == 206;
            HttpStreamMeta {
                status,
                content_length,
                content_range_total,
                accept_ranges,
            }
        }

        pub fn download_to_file(
            &self,
            url: &str,
            headers: &[(&str, &str)],
            dest: &std::path::Path,
            on_progress: &mut dyn FnMut(u64, Option<u64>),
        ) -> Result<u16, SourceError> {
            let resp = Self::call("GET", url, headers, None)?;
            let meta = Self::read_meta(&resp);
            if !(200..300).contains(&meta.status) {
                return Ok(meta.status);
            }
            if let Some(parent) = dest.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| SourceError::Http(format!("create download dir failed: {e}")))?;
            }
            let file = std::fs::File::create(dest)
                .map_err(|e| SourceError::Http(format!("create download file failed: {e}")))?;
            let mut writer = BufWriter::with_capacity(64 * 1024, file);
            let mut reader = resp.into_reader();
            let mut buf = vec![0u8; 64 * 1024];
            let mut written = 0u64;
            loop {
                let n = reader
                    .read(&mut buf)
                    .map_err(|e| SourceError::Http(format!("read failed: {e}")))?;
                if n == 0 {
                    break;
                }
                writer
                    .write_all(&buf[..n])
                    .map_err(|e| SourceError::Http(format!("write failed: {e}")))?;
                written = written.saturating_add(n as u64);
                on_progress(written, meta.content_length);
            }
            writer
                .flush()
                .map_err(|e| SourceError::Http(format!("flush failed: {e}")))?;
            Ok(meta.status)
        }

        pub fn stream_bytes<F>(
            &self,
            url: &str,
            headers: &[(&str, &str)],
            mut on_chunk: F,
        ) -> Result<u16, SourceError>
        where
            F: FnMut(&[u8]) -> bool,
        {
            let meta = <Self as HttpTransport>::stream_bytes_with_meta(
                self,
                url,
                headers,
                &mut |_| true,
                &mut on_chunk,
            )?;
            Ok(meta.status)
        }
    }

    impl HttpTransport for UreqTransport {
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
            let resp = Self::call("POST", url, &merged, Some(body.as_bytes()))?;
            let status = resp.status();
            let text = resp
                .into_string()
                .map_err(|e| SourceError::Http(format!("response read failed: {e}")))?;
            Ok(HttpResponse { status, body: text })
        }

        fn get_bytes(
            &self,
            url: &str,
            headers: &[(&str, &str)],
        ) -> Result<HttpBytesResponse, SourceError> {
            let resp = Self::call("GET", url, headers, None)?;
            let status = resp.status();
            let mut bytes = Vec::new();
            resp.into_reader()
                .read_to_end(&mut bytes)
                .map_err(|e| SourceError::Http(format!("response read failed: {e}")))?;
            Ok(HttpBytesResponse { status, bytes })
        }

        fn send_request(
            &self,
            method: &str,
            url: &str,
            headers: &[(&str, &str)],
            body: Option<&[u8]>,
            _disable_auto_cookies: bool,
        ) -> Result<HttpFullResponse, SourceError> {
            let resp = Self::call(method, url, headers, body)?;
            let status = resp.status();
            let set_cookies = resp
                .all("set-cookie")
                .into_iter()
                .map(str::to_string)
                .collect();
            let mut bytes = Vec::new();
            resp.into_reader()
                .read_to_end(&mut bytes)
                .map_err(|e| SourceError::Http(format!("response read failed: {e}")))?;
            Ok(HttpFullResponse {
                status,
                bytes,
                set_cookies,
            })
        }

        fn stream_bytes_with_meta(
            &self,
            url: &str,
            headers: &[(&str, &str)],
            on_meta: &mut dyn FnMut(&HttpStreamMeta) -> bool,
            on_chunk: &mut dyn FnMut(&[u8]) -> bool,
        ) -> Result<HttpStreamMeta, SourceError> {
            let resp = Self::call("GET", url, headers, None)?;
            let meta = Self::read_meta(&resp);
            if !(200..300).contains(&meta.status) {
                let _ = on_meta(&meta);
                return Ok(meta);
            }
            if !on_meta(&meta) {
                return Ok(meta);
            }
            let mut reader = resp.into_reader();
            let mut buf = vec![0u8; 32 * 1024];
            loop {
                let n = reader
                    .read(&mut buf)
                    .map_err(|e| SourceError::Http(format!("stream read failed: {e}")))?;
                if n == 0 {
                    break;
                }
                if !on_chunk(&buf[..n]) {
                    break;
                }
            }
            Ok(meta)
        }
    }
}

#[cfg(not(windows))]
pub use ureq_impl::UreqTransport;
#[cfg(not(windows))]
pub type DefaultHttpTransport = UreqTransport;

#[cfg(test)]
mod parse_range_tests {
    use super::parse_content_range_total;

    #[test]
    fn parses_content_range_header_totals() {
        assert_eq!(
            parse_content_range_total("bytes 0-65535/1234567"),
            Some(1_234_567)
        );
        assert_eq!(parse_content_range_total("bytes */4096"), Some(4096));
        assert_eq!(parse_content_range_total("bytes 0-65535/*"), None);
        assert_eq!(parse_content_range_total("invalid"), None);
        assert_eq!(parse_content_range_total("bytes 0-0/0"), None);
    }
}
