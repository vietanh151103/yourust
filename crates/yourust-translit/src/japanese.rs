//! Japanese (Kanji + Kana) → Hepburn Romaji via `lindera` (IPADIC) and `wana_kana`.
//!
//! To keep the compiled binary small, the IPADIC dictionary is NOT embedded. On first
//! encounter with Kanji text (when auto-download is enabled and a local dictionary is not
//! already present), YouRust downloads the matching pre-built IPADIC release archive into
//! the app's cache directory and loads it lazily via memory-mapping (`mmap`).

use crate::script::{is_hanzi, is_kana};
use lindera::dictionary::load_fs_dictionary;
use lindera::mode::Mode;
use lindera::segmenter::Segmenter;
use std::borrow::Cow;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use wana_kana::ConvertJapanese;

/// Locked `lindera` crate version used to fetch a compatible pre-built IPADIC archive.
pub const LINDERA_VERSION: &str = "7.4.3";

const MAX_ARCHIVE_BYTES: usize = 128 * 1024 * 1024;
const LOCAL_FILE_HEADER_SIG: u32 = 0x0403_4b50;
const CENTRAL_DIR_HEADER_SIG: u32 = 0x0201_4b50;
const EOCD_SIG: u32 = 0x0605_4b50;
const METHOD_STORE: u16 = 0;
const METHOD_DEFLATE: u16 = 8;

type CachedSegmenter = (PathBuf, Arc<Segmenter>);

static CUSTOM_DICT_DIR: OnceLock<Mutex<Option<PathBuf>>> = OnceLock::new();
static SEGMENTER_CACHE: OnceLock<Mutex<Option<CachedSegmenter>>> = OnceLock::new();
static AUTO_DOWNLOAD: AtomicBool = AtomicBool::new(!cfg!(test));
static DOWNLOAD_FAILED: AtomicBool = AtomicBool::new(false);

fn custom_dict_slot() -> &'static Mutex<Option<PathBuf>> {
    CUSTOM_DICT_DIR.get_or_init(|| Mutex::new(None))
}

fn segmenter_slot() -> &'static Mutex<Option<CachedSegmenter>> {
    SEGMENTER_CACHE.get_or_init(|| Mutex::new(None))
}

/// Overrides the cache directory where the `lindera` IPADIC dictionary is stored/loaded.
pub fn set_dictionary_dir(dir: Option<PathBuf>) {
    let mut custom = match custom_dict_slot().lock() {
        Ok(g) => g,
        Err(poisoned) => poisoned.into_inner(),
    };
    if *custom != dir {
        *custom = dir;
        if let Ok(mut seg) = segmenter_slot().lock() {
            *seg = None;
        }
        DOWNLOAD_FAILED.store(false, Ordering::Relaxed);
    }
}

/// Enables or disables lazy first-time download of the IPADIC dictionary archive.
pub fn set_auto_download_enabled(enabled: bool) {
    AUTO_DOWNLOAD.store(enabled, Ordering::Relaxed);
    if enabled {
        DOWNLOAD_FAILED.store(false, Ordering::Relaxed);
    }
}

/// Returns the default URL for the matching pre-built Lindera IPADIC ZIP archive.
pub fn ipadic_download_url() -> String {
    format!(
        "https://github.com/lindera/lindera/releases/download/v{LINDERA_VERSION}/lindera-ipadic-{LINDERA_VERSION}.zip"
    )
}

/// Resolves the target dictionary cache directory.
pub fn resolve_dict_dir() -> PathBuf {
    if let Ok(guard) = custom_dict_slot().lock() {
        if let Some(ref custom) = *guard {
            return custom.clone();
        }
    }
    if let Some(env_dir) = std::env::var_os("YOURUST_IPADIC_DIR") {
        let p = PathBuf::from(env_dir);
        if !p.as_os_str().is_empty() {
            return p;
        }
    }
    if let Some(data_dir) = std::env::var_os("YTM_DATA_DIR") {
        let p = PathBuf::from(data_dir);
        if !p.as_os_str().is_empty() {
            return p.join("cache").join("lindera-ipadic");
        }
    }
    if let Some(local_app_data) = std::env::var_os("LOCALAPPDATA") {
        let p = PathBuf::from(local_app_data);
        if !p.as_os_str().is_empty() {
            return p.join("yourust").join("cache").join("lindera-ipadic");
        }
    }
    #[cfg(target_os = "macos")]
    if let Some(home) = std::env::var_os("HOME") {
        let p = PathBuf::from(home);
        if !p.as_os_str().is_empty() {
            return p
                .join("Library")
                .join("Caches")
                .join("yourust")
                .join("lindera-ipadic");
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Some(xdg_cache) = std::env::var_os("XDG_CACHE_HOME") {
            let p = PathBuf::from(xdg_cache);
            if p.is_absolute() {
                return p.join("yourust").join("lindera-ipadic");
            }
        }
        if let Some(home) = std::env::var_os("HOME") {
            let p = PathBuf::from(home);
            if !p.as_os_str().is_empty() {
                return p.join(".cache").join("yourust").join("lindera-ipadic");
            }
        }
    }
    std::env::temp_dir().join("yourust-lindera-ipadic")
}

fn has_dictionary_files(dir: &Path) -> bool {
    dir.join("metadata.json").is_file()
        && (dir.join("dict.trie").is_file()
            || dir.join("dict.da").is_file()
            || dir.join("dict.words").is_file())
}

/// Finds a built Lindera dictionary directory at `root` or inside one of its direct children.
pub fn find_valid_dict_dir(root: &Path) -> Option<PathBuf> {
    if has_dictionary_files(root) {
        return Some(root.to_path_buf());
    }
    let entries = fs::read_dir(root).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() && has_dictionary_files(&path) {
            return Some(path);
        }
    }
    None
}

fn load_segmenter_from_dir(dir: &Path) -> Result<Arc<Segmenter>, String> {
    let dict = load_fs_dictionary(dir).map_err(|e| format!("load IPADIC failed: {e}"))?;
    let segmenter = Segmenter::new(Mode::Normal, dict, None);
    Ok(Arc::new(segmenter))
}

fn get_segmenter(needs_kanji: bool) -> Option<Arc<Segmenter>> {
    let base_dir = resolve_dict_dir();
    if let Ok(guard) = segmenter_slot().lock() {
        if let Some((ref cached_path, ref seg)) = *guard {
            if cached_path == &base_dir {
                return Some(Arc::clone(seg));
            }
        }
    }

    let mut ready_dir = find_valid_dict_dir(&base_dir);
    if ready_dir.is_none()
        && needs_kanji
        && AUTO_DOWNLOAD.load(Ordering::Relaxed)
        && !DOWNLOAD_FAILED.load(Ordering::Relaxed)
    {
        match download_and_extract_ipadic(&base_dir) {
            Ok(found) => {
                log::info!(
                    "downloaded lindera IPADIC dictionary to {}",
                    found.display()
                );
                ready_dir = Some(found);
            }
            Err(err) => {
                log::warn!("failed to download lindera IPADIC dictionary: {err}");
                DOWNLOAD_FAILED.store(true, Ordering::Relaxed);
            }
        }
    }

    let dict_dir = ready_dir?;
    match load_segmenter_from_dir(&dict_dir) {
        Ok(seg) => {
            if let Ok(mut guard) = segmenter_slot().lock() {
                *guard = Some((base_dir, Arc::clone(&seg)));
            }
            Some(seg)
        }
        Err(err) => {
            log::warn!(
                "failed to initialize lindera segmenter from {}: {err}",
                dict_dir.display()
            );
            None
        }
    }
}

fn le_u16(slice: &[u8]) -> Result<u16, String> {
    let arr: [u8; 2] = slice
        .try_into()
        .map_err(|_| "unexpected EOF reading ZIP u16".to_string())?;
    Ok(u16::from_le_bytes(arr))
}

fn le_u32(slice: &[u8]) -> Result<u32, String> {
    let arr: [u8; 4] = slice
        .try_into()
        .map_err(|_| "unexpected EOF reading ZIP u32".to_string())?;
    Ok(u32::from_le_bytes(arr))
}

fn crc32_ieee(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320u32 & mask);
        }
    }
    !crc
}

fn sanitize_zip_rel_path(raw: &str) -> Result<PathBuf, String> {
    if raw.is_empty() || raw.contains('\0') {
        return Err("empty entry name in ZIP".to_string());
    }
    let normalized = raw.replace('\\', "/");
    if normalized.starts_with('/') {
        return Err(format!("absolute path rejected in ZIP: {raw}"));
    }
    let mut clean = PathBuf::new();
    for seg in normalized.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." || seg.contains(':') {
            return Err(format!("unsafe path rejected in ZIP: {raw}"));
        }
        let mut comps = Path::new(seg).components();
        match (comps.next(), comps.next()) {
            (Some(Component::Normal(part)), None) => clean.push(part),
            _ => return Err(format!("invalid path component in ZIP: {raw}")),
        }
    }
    if clean.as_os_str().is_empty() {
        return Err(format!("invalid entry path in ZIP: {raw}"));
    }
    Ok(clean)
}

fn find_eocd(zip: &[u8]) -> Result<usize, String> {
    if zip.len() < 22 {
        return Err("ZIP archive too short".to_string());
    }
    let min_pos = zip.len().saturating_sub(22 + usize::from(u16::MAX));
    let mut pos = zip.len() - 22;
    loop {
        if zip[pos..pos + 4] == EOCD_SIG.to_le_bytes() {
            let comment_len = usize::from(le_u16(&zip[pos + 20..pos + 22])?);
            if pos + 22 + comment_len == zip.len() {
                return Ok(pos);
            }
        }
        if pos == min_pos {
            break;
        }
        pos -= 1;
    }
    Err("ZIP End of Central Directory not found".to_string())
}

/// Extracts a Store/Deflate ZIP archive safely into `dest_dir`, verifying CRC-32 for each file.
pub fn extract_zip(zip_bytes: &[u8], dest_dir: &Path) -> Result<PathBuf, String> {
    fs::create_dir_all(dest_dir)
        .map_err(|e| format!("create dir {} failed: {e}", dest_dir.display()))?;

    let eocd = find_eocd(zip_bytes)?;
    let total_entries = usize::from(le_u16(&zip_bytes[eocd + 10..eocd + 12])?);
    let cd_size = usize::try_from(le_u32(&zip_bytes[eocd + 12..eocd + 16])?)
        .map_err(|_| "central directory size overflow".to_string())?;
    let cd_offset = usize::try_from(le_u32(&zip_bytes[eocd + 16..eocd + 20])?)
        .map_err(|_| "central directory offset overflow".to_string())?;
    let cd_end = cd_offset
        .checked_add(cd_size)
        .filter(|&end| end <= eocd)
        .ok_or_else(|| "central directory out of bounds".to_string())?;

    let mut cursor = cd_offset;
    for _ in 0..total_entries {
        if cursor + 46 > cd_end {
            return Err("truncated central directory entry".to_string());
        }
        if le_u32(&zip_bytes[cursor..cursor + 4])? != CENTRAL_DIR_HEADER_SIG {
            return Err("invalid central directory signature".to_string());
        }
        let flags = le_u16(&zip_bytes[cursor + 8..cursor + 10])?;
        if (flags & 0x0001) != 0 {
            return Err("encrypted ZIP entries are not supported".to_string());
        }
        let method = le_u16(&zip_bytes[cursor + 10..cursor + 12])?;
        let expected_crc = le_u32(&zip_bytes[cursor + 16..cursor + 20])?;
        let comp_size = usize::try_from(le_u32(&zip_bytes[cursor + 20..cursor + 24])?)
            .map_err(|_| "compressed size overflow".to_string())?;
        let uncomp_size = usize::try_from(le_u32(&zip_bytes[cursor + 24..cursor + 28])?)
            .map_err(|_| "uncompressed size overflow".to_string())?;
        let name_len = usize::from(le_u16(&zip_bytes[cursor + 28..cursor + 30])?);
        let extra_len = usize::from(le_u16(&zip_bytes[cursor + 30..cursor + 32])?);
        let comment_len = usize::from(le_u16(&zip_bytes[cursor + 32..cursor + 34])?);
        let local_offset = usize::try_from(le_u32(&zip_bytes[cursor + 42..cursor + 46])?)
            .map_err(|_| "local header offset overflow".to_string())?;

        let name_start = cursor + 46;
        let name_end = name_start + name_len;
        let next_cd = name_end + extra_len + comment_len;
        if next_cd > cd_end {
            return Err("central directory entry extends past end".to_string());
        }
        let raw_name = std::str::from_utf8(&zip_bytes[name_start..name_end])
            .map_err(|_| "non-UTF8 ZIP entry name".to_string())?;
        cursor = next_cd;

        if raw_name.ends_with('/') || raw_name.ends_with('\\') {
            continue;
        }
        let rel = sanitize_zip_rel_path(raw_name)?;
        if local_offset + 30 > zip_bytes.len() {
            return Err(format!("truncated local header for {raw_name}"));
        }
        if le_u32(&zip_bytes[local_offset..local_offset + 4])? != LOCAL_FILE_HEADER_SIG {
            return Err(format!("invalid local header signature for {raw_name}"));
        }
        let local_name_len = usize::from(le_u16(&zip_bytes[local_offset + 26..local_offset + 28])?);
        let local_extra_len =
            usize::from(le_u16(&zip_bytes[local_offset + 28..local_offset + 30])?);
        let data_start = local_offset + 30 + local_name_len + local_extra_len;
        let data_end = data_start
            .checked_add(comp_size)
            .filter(|&end| end <= cd_offset)
            .ok_or_else(|| format!("compressed payload truncated for {raw_name}"))?;
        let compressed = &zip_bytes[data_start..data_end];

        let decoded = match method {
            METHOD_STORE => compressed.to_vec(),
            METHOD_DEFLATE => miniz_oxide::inflate::decompress_to_vec(compressed)
                .map_err(|e| format!("deflate error for {raw_name}: {e:?}"))?,
            other => return Err(format!("unsupported ZIP method {other} for {raw_name}")),
        };
        if decoded.len() != uncomp_size {
            return Err(format!("size mismatch for {raw_name}"));
        }
        if crc32_ieee(&decoded) != expected_crc {
            return Err(format!("CRC-32 mismatch for {raw_name}"));
        }

        let out_path = dest_dir.join(rel);
        if let Some(parent) = out_path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("create parent {} failed: {e}", parent.display()))?;
        }
        fs::write(&out_path, &decoded)
            .map_err(|e| format!("write {} failed: {e}", out_path.display()))?;
    }

    find_valid_dict_dir(dest_dir)
        .ok_or_else(|| "extracted archive does not contain a valid lindera dictionary".to_string())
}

fn download_and_extract_ipadic(dest_dir: &Path) -> Result<PathBuf, String> {
    let url = ipadic_download_url();
    log::info!("downloading lindera IPADIC dictionary from {url}");
    let bytes = download_bytes(&url)?;

    let parent = dest_dir
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(std::env::temp_dir);
    fs::create_dir_all(&parent).map_err(|e| format!("create cache parent failed: {e}"))?;

    let staging = parent.join(format!("lindera-ipadic-tmp-{}", std::process::id()));
    let _ = fs::remove_dir_all(&staging);
    let extracted_dir = match extract_zip(&bytes, &staging) {
        Ok(dir) => dir,
        Err(err) => {
            let _ = fs::remove_dir_all(&staging);
            return Err(err);
        }
    };

    let _ = fs::remove_dir_all(dest_dir);
    if fs::rename(&extracted_dir, dest_dir).is_err() {
        copy_dir_recursive(&extracted_dir, dest_dir)?;
    }
    let _ = fs::remove_dir_all(&staging);

    find_valid_dict_dir(dest_dir)
        .ok_or_else(|| "installed dictionary verification failed".to_string())
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<(), String> {
    fs::create_dir_all(dst).map_err(|e| format!("mkdir {} failed: {e}", dst.display()))?;
    for entry in fs::read_dir(src).map_err(|e| format!("read_dir {} failed: {e}", src.display()))? {
        let entry = entry.map_err(|e| format!("read_dir entry failed: {e}"))?;
        let from = entry.path();
        let to = dst.join(entry.file_name());
        if from.is_dir() {
            copy_dir_recursive(&from, &to)?;
        } else {
            fs::copy(&from, &to).map_err(|e| format!("copy {} failed: {e}", from.display()))?;
        }
    }
    Ok(())
}

#[cfg(windows)]
fn download_bytes(url: &str) -> Result<Vec<u8>, String> {
    download_bytes_winhttp(url)
}

#[cfg(not(windows))]
fn download_bytes(url: &str) -> Result<Vec<u8>, String> {
    use std::io::Read;
    use std::time::Duration;

    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(15))
        .timeout_read(Duration::from_secs(60))
        .build();
    let resp = match agent.get(url).set("User-Agent", "YouRust/2.3").call() {
        Ok(resp) => resp,
        Err(ureq::Error::Status(status, _)) => {
            return Err(format!("HTTP {status} downloading IPADIC archive"));
        }
        Err(ureq::Error::Transport(e)) => {
            return Err(format!("IPADIC download failed: {e}"));
        }
    };
    let status = resp.status();
    if !(200..300).contains(&status) {
        return Err(format!("HTTP {status} downloading IPADIC archive"));
    }
    let mut body = Vec::new();
    resp.into_reader()
        .take((MAX_ARCHIVE_BYTES + 1) as u64)
        .read_to_end(&mut body)
        .map_err(|e| format!("read IPADIC archive failed: {e}"))?;
    if body.len() > MAX_ARCHIVE_BYTES {
        return Err("IPADIC archive exceeds maximum allowed size".to_string());
    }
    Ok(body)
}

#[cfg(windows)]
fn download_bytes_winhttp(url: &str) -> Result<Vec<u8>, String> {
    use std::ffi::c_void;
    use std::ffi::OsStr;
    use std::mem::size_of;
    use std::os::windows::ffi::OsStrExt;
    use windows::core::{HSTRING, PCWSTR, PWSTR};
    use windows::Win32::Networking::WinHttp::{
        WinHttpCloseHandle, WinHttpConnect, WinHttpCrackUrl, WinHttpOpen, WinHttpOpenRequest,
        WinHttpQueryDataAvailable, WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse,
        WinHttpSendRequest, WinHttpSetTimeouts, URL_COMPONENTS,
        WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_SECURE, WINHTTP_OPEN_REQUEST_FLAGS,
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
            .map_err(|e| format!("WinHttpCrackUrl failed: {e}"))?;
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

    let agent = HSTRING::from("YouRust/2.2 (Windows NT 10.0; Win64; x64)");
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
        return Err(format!(
            "WinHttpOpen failed: {}",
            std::io::Error::last_os_error()
        ));
    }
    let _session = HandleGuard(session_raw);

    let host_wide = HSTRING::from(host.as_str());
    let connect_raw = unsafe { WinHttpConnect(session_raw, &host_wide, port, 0) };
    if connect_raw.is_null() {
        return Err(format!(
            "WinHttpConnect failed: {}",
            std::io::Error::last_os_error()
        ));
    }
    let _connect = HandleGuard(connect_raw);

    let verb = HSTRING::from("GET");
    let path_wide = HSTRING::from(path_and_query.as_str());
    let flags = if is_https {
        WINHTTP_FLAG_SECURE
    } else {
        WINHTTP_OPEN_REQUEST_FLAGS(0)
    };
    let req_raw = unsafe {
        WinHttpOpenRequest(
            connect_raw,
            &verb,
            &path_wide,
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            flags,
        )
    };
    if req_raw.is_null() {
        return Err(format!(
            "WinHttpOpenRequest failed: {}",
            std::io::Error::last_os_error()
        ));
    }
    let _request = HandleGuard(req_raw);

    unsafe {
        let _ = WinHttpSetTimeouts(req_raw, 15_000, 15_000, 30_000, 60_000);
        WinHttpSendRequest(req_raw, None, None, 0, 0, 0)
            .map_err(|e| format!("WinHttpSendRequest failed: {e}"))?;
        WinHttpReceiveResponse(req_raw, std::ptr::null_mut())
            .map_err(|e| format!("WinHttpReceiveResponse failed: {e}"))?;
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
        .map_err(|e| format!("WinHttpQueryHeaders failed: {e}"))?;
    }
    if !(200..300).contains(&status_code) {
        return Err(format!("HTTP {status_code} downloading IPADIC archive"));
    }

    let mut body = Vec::new();
    loop {
        let mut available: u32 = 0;
        unsafe {
            WinHttpQueryDataAvailable(req_raw, &mut available)
                .map_err(|e| format!("WinHttpQueryDataAvailable failed: {e}"))?;
        }
        if available == 0 {
            break;
        }
        if body.len().saturating_add(available as usize) > MAX_ARCHIVE_BYTES {
            return Err("IPADIC archive exceeds maximum allowed size".to_string());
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
            .map_err(|e| format!("WinHttpReadData failed: {e}"))?;
        }
        if read == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..read as usize]);
    }
    Ok(body)
}

#[derive(Debug, Clone)]
struct SegToken {
    surface: String,
    reading: String,
    pos0: String,
    pos1: String,
}

fn segment_japanese(seg: &Segmenter, line: &str) -> Vec<SegToken> {
    let Ok(tokens) = seg.segment(Cow::Borrowed(line)) else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(tokens.len());
    for mut tok in tokens {
        let surface = tok.surface.to_string();
        let details = tok.details();
        let pos0 = details.first().copied().unwrap_or("").to_string();
        let pos1 = details.get(1).copied().unwrap_or("").to_string();
        let raw_reading = details
            .get(7)
            .copied()
            .filter(|r| !r.is_empty() && *r != "*" && *r != "UNK")
            .unwrap_or(surface.as_str());

        let reading = if pos0 == "助詞" && surface == "は" {
            "わ".to_string()
        } else if pos0 == "助詞" && surface == "へ" {
            "え".to_string()
        } else {
            raw_reading.to_string()
        };

        out.push(SegToken {
            surface,
            reading,
            pos0,
            pos1,
        });
    }
    out
}

fn should_attach_to_prev(prev: &SegToken, prev_buf: &str, cur: &SegToken) -> bool {
    if prev_buf.ends_with('っ') || prev_buf.ends_with('ッ') {
        return true;
    }
    if cur.pos0 == "助動詞" && matches!(prev.pos0.as_str(), "動詞" | "形容詞" | "助動詞")
    {
        return true;
    }
    if cur.pos0 == "助詞"
        && cur.pos1 == "接続助詞"
        && matches!(
            cur.surface.as_str(),
            "て" | "で" | "ば" | "たら" | "ちゃ" | "じゃ"
        )
        && matches!(prev.pos0.as_str(), "動詞" | "形容詞" | "助動詞")
    {
        return true;
    }
    if cur.pos1 == "接尾" {
        return true;
    }
    if cur.pos0 == "動詞"
        && cur.pos1 == "非自立"
        && matches!(cur.surface.as_str(), "る" | "いる" | "てる" | "でる")
        && matches!(prev.surface.as_str(), "て" | "で")
    {
        return true;
    }
    false
}

fn kana_to_romaji_word(kana: &str) -> String {
    let rom = kana.to_romaji();
    rom.trim_matches('\'').to_string()
}

fn push_spaced_token(out: &mut String, token: &str) {
    if token.is_empty() {
        return;
    }
    if let Some(last) = out.chars().next_back() {
        if !last.is_whitespace() && !suppresses_following_space(last) {
            out.push(' ');
        }
    }
    out.push_str(token);
}

fn suppresses_following_space(ch: char) -> bool {
    matches!(
        ch,
        '(' | '[' | '{' | '（' | '【' | '「' | '《' | '“' | '‘' | '、' | '。' | '，' | '；' | '：'
    )
}

fn is_punctuation_like(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| !c.is_alphanumeric() && !is_kana(c) && !is_hanzi(c) && !c.is_whitespace())
}

fn fallback_kana_romaji(line: &str) -> String {
    let mut out = String::with_capacity(line.len() * 2);
    let mut chars = line.char_indices().peekable();

    while let Some(&(start, ch)) = chars.peek() {
        if is_kana(ch) {
            let mut end = start + ch.len_utf8();
            chars.next();
            while let Some(&(nb, nch)) = chars.peek() {
                if is_kana(nch) || nch == 'ー' {
                    end = nb + nch.len_utf8();
                    chars.next();
                } else {
                    break;
                }
            }
            push_spaced_token(&mut out, &kana_to_romaji_word(&line[start..end]));
        } else if ch.is_whitespace() {
            chars.next();
        } else if ch.is_ascii_alphanumeric() {
            let mut end = start + ch.len_utf8();
            chars.next();
            while let Some(&(nb, nch)) = chars.peek() {
                if nch.is_ascii_alphanumeric() || nch == '\'' || nch == '-' {
                    end = nb + nch.len_utf8();
                    chars.next();
                } else {
                    break;
                }
            }
            push_spaced_token(&mut out, &line[start..end]);
        } else if is_hanzi(ch) {
            let mut end = start + ch.len_utf8();
            chars.next();
            while let Some(&(nb, nch)) = chars.peek() {
                if is_hanzi(nch) {
                    end = nb + nch.len_utf8();
                    chars.next();
                } else {
                    break;
                }
            }
            let ascii = any_ascii::any_ascii(&line[start..end]);
            let clean = ascii.trim();
            if !clean.is_empty() {
                push_spaced_token(&mut out, clean);
            }
        } else {
            out.push(ch);
            chars.next();
        }
    }

    out.trim().to_string()
}

fn render_tokens_to_romaji(tokens: &[SegToken]) -> String {
    let mut out = String::new();
    let mut kana_buf = String::new();
    let mut prev_tok: Option<&SegToken> = None;

    let flush = |buf: &mut String, dst: &mut String| {
        if !buf.is_empty() {
            let rom = kana_to_romaji_word(buf);
            push_spaced_token(dst, &rom);
            buf.clear();
        }
    };

    for tok in tokens {
        if tok.surface.trim().is_empty() {
            flush(&mut kana_buf, &mut out);
            prev_tok = None;
            continue;
        }
        if tok.pos0 == "記号" || is_punctuation_like(&tok.surface) {
            flush(&mut kana_buf, &mut out);
            out.push_str(&tok.surface);
            prev_tok = None;
            continue;
        }

        let is_ascii_word = tok
            .surface
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '\'' || c == '-');
        if is_ascii_word {
            flush(&mut kana_buf, &mut out);
            push_spaced_token(&mut out, &tok.surface);
            prev_tok = Some(tok);
            continue;
        }

        let attach = prev_tok.is_some_and(|prev| should_attach_to_prev(prev, &kana_buf, tok));
        if !attach {
            flush(&mut kana_buf, &mut out);
        }
        kana_buf.push_str(&tok.reading);
        prev_tok = Some(tok);
    }

    flush(&mut kana_buf, &mut out);
    out.trim().to_string()
}

/// Converts a Japanese lyric line (Kanji + Kana) into space-separated Hepburn Romaji.
pub fn transliterate_japanese_line(line: &str) -> String {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return String::new();
    }

    let has_kanji = trimmed.chars().any(is_hanzi);
    if let Some(seg) = get_segmenter(has_kanji) {
        let tokens = segment_japanese(&seg, trimmed);
        if !tokens.is_empty() {
            return render_tokens_to_romaji(&tokens);
        }
    }

    fallback_kana_romaji(trimmed)
}

fn to_hiragana_char(ch: char) -> char {
    let code = u32::from(ch);
    if (0x30A1..=0x30F6).contains(&code) {
        char::from_u32(code - 0x60).unwrap_or(ch)
    } else {
        ch
    }
}

fn is_small_kana(ch: char) -> bool {
    matches!(
        ch,
        'ぁ' | 'ぃ'
            | 'ぅ'
            | 'ぇ'
            | 'ぉ'
            | 'ゃ'
            | 'ゅ'
            | 'ょ'
            | 'ゎ'
            | 'ァ'
            | 'ィ'
            | 'ゥ'
            | 'ェ'
            | 'ォ'
            | 'ャ'
            | 'ュ'
            | 'ョ'
            | 'ヮ'
    )
}

fn split_kana_morae(kana: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for ch in kana.chars() {
        if is_small_kana(ch) || ch == 'ー' {
            if let Some(last) = out.last_mut() {
                last.push(ch);
                continue;
            }
        }
        out.push(ch.to_string());
    }
    out
}

fn align_token_chars(surface: &str, reading: &str) -> Vec<String> {
    let surf_chars: Vec<char> = surface.chars().collect();
    if surf_chars.is_empty() {
        return Vec::new();
    }
    if surf_chars.iter().all(|&c| !is_hanzi(c)) {
        if is_punctuation_like(surface) {
            return vec![String::new(); surf_chars.len()];
        }
        if surf_chars.iter().all(|c| c.is_ascii_alphanumeric()) {
            return surf_chars.iter().map(|c| c.to_string()).collect();
        }
        // Pure kana token: preserve okurigana/sokuon romaji per character when simple.
        let mut res = Vec::with_capacity(surf_chars.len());
        let src = if reading.chars().any(is_kana) {
            reading
        } else {
            surface
        };
        let src_chars: Vec<char> = src.chars().collect();
        if src_chars.len() == surf_chars.len() {
            let mut i = 0;
            while i < src_chars.len() {
                if i + 1 < src_chars.len() && is_small_kana(src_chars[i + 1]) {
                    let pair: String = [src_chars[i], src_chars[i + 1]].iter().collect();
                    res.push(kana_to_romaji_word(&pair));
                    res.push(String::new());
                    i += 2;
                } else {
                    res.push(kana_to_romaji_word(&src_chars[i].to_string()));
                    i += 1;
                }
            }
            return res;
        }
        let full = kana_to_romaji_word(src);
        res.push(full);
        res.resize(surf_chars.len(), String::new());
        return res;
    }

    let read_chars: Vec<char> = reading.chars().collect();
    // Match leading kana prefix (okurigana/prefix).
    let mut prefix_len = 0usize;
    while prefix_len < surf_chars.len()
        && prefix_len < read_chars.len()
        && is_kana(surf_chars[prefix_len])
        && to_hiragana_char(surf_chars[prefix_len]) == to_hiragana_char(read_chars[prefix_len])
    {
        prefix_len += 1;
    }

    // Match trailing kana suffix (okurigana).
    let mut suffix_len = 0usize;
    while suffix_len + prefix_len < surf_chars.len()
        && suffix_len + prefix_len < read_chars.len()
        && is_kana(surf_chars[surf_chars.len() - 1 - suffix_len])
        && to_hiragana_char(surf_chars[surf_chars.len() - 1 - suffix_len])
            == to_hiragana_char(read_chars[read_chars.len() - 1 - suffix_len])
    {
        suffix_len += 1;
    }

    let mut out = vec![String::new(); surf_chars.len()];
    for i in 0..prefix_len {
        out[i] = kana_to_romaji_word(&surf_chars[i].to_string());
    }
    let stem_surf_end = surf_chars.len() - suffix_len;
    let stem_read_end = read_chars.len() - suffix_len;
    let stem_kana: String = read_chars[prefix_len..stem_read_end].iter().collect();
    let morae = split_kana_morae(&stem_kana);
    let stem_count = stem_surf_end.saturating_sub(prefix_len);

    if stem_count > 0 {
        if morae.is_empty() {
            out[prefix_len] = kana_to_romaji_word(&stem_kana);
        } else {
            let mut m_idx = 0usize;
            for offset in 0..stem_count {
                let remaining_chars = stem_count - offset;
                let remaining_morae = morae.len().saturating_sub(m_idx);
                let take = if remaining_chars == 1 {
                    remaining_morae
                } else {
                    (remaining_morae / remaining_chars).max(1)
                };
                if take > 0 && m_idx < morae.len() {
                    let end = (m_idx + take).min(morae.len());
                    let chunk = morae[m_idx..end].join("");
                    out[prefix_len + offset] = kana_to_romaji_word(&chunk);
                    m_idx = end;
                }
            }
        }
    }

    for s_off in 0..suffix_len {
        let idx = surf_chars.len() - suffix_len + s_off;
        let ch = surf_chars[idx];
        out[idx] = kana_to_romaji_word(&ch.to_string());
    }

    out
}

/// Converts `line` to Hepburn Romaji and maps romaji chunks onto `word_texts` for word syncing.
pub fn map_japanese_words(line: &str, word_texts: &[&str]) -> (String, Vec<Option<String>>) {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return (String::new(), vec![None; word_texts.len()]);
    }

    let has_kanji = trimmed.chars().any(is_hanzi);
    let seg_tokens = get_segmenter(has_kanji).map(|seg| segment_japanese(&seg, trimmed));

    let (line_roman, per_char): (String, Vec<String>) = match seg_tokens {
        Some(ref tokens) if !tokens.is_empty() => {
            let rom = render_tokens_to_romaji(tokens);
            let mut chars = Vec::new();
            for tok in tokens {
                if tok.surface.trim().is_empty() {
                    continue;
                }
                chars.extend(align_token_chars(&tok.surface, &tok.reading));
            }
            (rom, chars)
        }
        _ => {
            let rom = fallback_kana_romaji(trimmed);
            let mut chars = Vec::new();
            for ch in trimmed.chars() {
                if ch.is_whitespace() {
                    continue;
                }
                if is_kana(ch) {
                    chars.push(kana_to_romaji_word(&ch.to_string()));
                } else if ch.is_ascii_alphanumeric() {
                    chars.push(ch.to_string());
                } else if is_hanzi(ch) {
                    chars.push(any_ascii::any_ascii(&ch.to_string()));
                } else {
                    chars.push(String::new());
                }
            }
            (rom, chars)
        }
    };

    let mut cursor = 0usize;
    let mut mapped = Vec::with_capacity(word_texts.len());
    for &tok in word_texts {
        let count = tok.chars().filter(|c| !c.is_whitespace()).count();
        if count == 0 || is_punctuation_like(tok.trim()) {
            cursor = cursor.saturating_add(count);
            mapped.push(None);
            continue;
        }
        if cursor < per_char.len() {
            let end = (cursor + count).min(per_char.len());
            let joined = per_char[cursor..end].concat();
            cursor = end;
            let clean = joined.trim();
            if clean.is_empty() {
                mapped.push(None);
            } else {
                mapped.push(Some(clean.to_string()));
            }
        } else {
            let fb = transliterate_japanese_line(tok);
            mapped.push(if fb.is_empty() { None } else { Some(fb) });
        }
    }

    (line_roman, mapped)
}

#[cfg(test)]
mod tests {
    use super::*;
    use lindera::dictionary::{DictionaryBuilder, Metadata};
    use std::sync::OnceLock;

    static TEST_DICT_LOCK: OnceLock<Mutex<PathBuf>> = OnceLock::new();

    fn ensure_test_ipadic_dir() -> PathBuf {
        let mutex = TEST_DICT_LOCK.get_or_init(|| {
            let base = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("..")
                .join("..")
                .join("target")
                .join("test-tmp")
                .join("lindera-ipadic-unit");
            let src = base.join("src");
            let out = base.join("dict");
            let _ = fs::remove_dir_all(&base);
            fs::create_dir_all(&src).expect("create test ipadic src dir");

            let char_def = "\
DEFAULT 0 1 0
SPACE   0 1 0
KANJI   0 0 2
HIRAGANA 0 1 2
KATAKANA 1 1 2
ALPHA   1 1 0
NUMERIC 1 1 0
SYMBOL  1 1 0

0x0020 SPACE
0x0030..0x0039 NUMERIC
0x0041..0x005A ALPHA
0x0061..0x007A ALPHA
0x3040..0x309F HIRAGANA
0x30A0..0x30FF KATAKANA
0x4E00..0x9FFF KANJI
";
            let unk_def = "\
DEFAULT,0,0,5000,名詞,一般,*,*,*,*,*,*,*
SPACE,0,0,5000,記号,空白,*,*,*,*,*,*,*
KANJI,0,0,5000,名詞,一般,*,*,*,*,*,*,*
HIRAGANA,0,0,5000,名詞,一般,*,*,*,*,*,*,*
KATAKANA,0,0,5000,名詞,一般,*,*,*,*,*,*,*
ALPHA,0,0,5000,名詞,固有名詞,一般,*,*,*,*,*,*
NUMERIC,0,0,5000,名詞,数,*,*,*,*,*,*,*
SYMBOL,0,0,5000,記号,一般,*,*,*,*,*,*,*
";
            let matrix_def = "1 1\n0 0 0\n";
            let lex_csv = "\
夜,0,0,100,名詞,一般,*,*,*,*,夜,ヨル,ヨル
に,0,0,100,助詞,格助詞,一般,*,*,*,に,ニ,ニ
駆ける,0,0,100,動詞,自立,*,*,一段,基本形,駆ける,カケル,カケル
君,0,0,100,名詞,代名詞,一般,*,*,*,君,キミ,キミ
は,0,0,100,助詞,係助詞,*,*,*,*,は,ハ,ワ
東京,0,0,100,名詞,固有名詞,地域,一般,*,*,東京,トウキョウ,トーキョー
へ,0,0,100,助詞,格助詞,一般,*,*,*,へ,ヘ,エ
走っ,0,0,100,動詞,自立,*,*,五段・ラ行,連用タ接続,走る,ハシッ,ハシッ
て,0,0,100,助詞,接続助詞,*,*,*,*,て,テ,テ
世界,0,0,100,名詞,一般,*,*,*,*,世界,セカイ,セカイ
";
            fs::write(src.join("char.def"), char_def).expect("write char.def");
            fs::write(src.join("unk.def"), unk_def).expect("write unk.def");
            fs::write(src.join("matrix.def"), matrix_def).expect("write matrix.def");
            fs::write(src.join("lex.csv"), lex_csv).expect("write lex.csv");

            let metadata = Metadata::default();
            DictionaryBuilder::new(metadata)
                .build_dictionary(&src, &out)
                .expect("build mini IPADIC test dictionary");

            Mutex::new(out)
        });
        mutex.lock().expect("lock test dict").clone()
    }

    fn build_zip_with_nested_dict() -> Vec<u8> {
        let entries: [(&str, &[u8]); 2] = [
            ("lindera-ipadic-test/metadata.json", br#"{"name":"ipadic"}"#),
            ("lindera-ipadic-test/dict.trie", b"TRIEDATA"),
        ];
        let mut out = Vec::new();
        struct Meta<'a> {
            name: &'a str,
            crc: u32,
            comp: Vec<u8>,
            raw_len: usize,
            offset: u32,
        }
        let mut metas = Vec::new();
        for (name, raw) in entries {
            let comp = miniz_oxide::deflate::compress_to_vec(raw, 6);
            let crc = crc32_ieee(raw);
            let offset = out.len() as u32;
            out.extend_from_slice(&LOCAL_FILE_HEADER_SIG.to_le_bytes());
            out.extend_from_slice(&20u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&METHOD_DEFLATE.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&crc.to_le_bytes());
            out.extend_from_slice(&(comp.len() as u32).to_le_bytes());
            out.extend_from_slice(&(raw.len() as u32).to_le_bytes());
            out.extend_from_slice(&(name.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(name.as_bytes());
            out.extend_from_slice(&comp);
            metas.push(Meta {
                name,
                crc,
                comp,
                raw_len: raw.len(),
                offset,
            });
        }
        let cd_offset = out.len() as u32;
        for m in &metas {
            out.extend_from_slice(&CENTRAL_DIR_HEADER_SIG.to_le_bytes());
            out.extend_from_slice(&20u16.to_le_bytes());
            out.extend_from_slice(&20u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&METHOD_DEFLATE.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&m.crc.to_le_bytes());
            out.extend_from_slice(&(m.comp.len() as u32).to_le_bytes());
            out.extend_from_slice(&(m.raw_len as u32).to_le_bytes());
            out.extend_from_slice(&(m.name.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes());
            out.extend_from_slice(&m.offset.to_le_bytes());
            out.extend_from_slice(m.name.as_bytes());
        }
        let cd_size = (out.len() as u32) - cd_offset;
        out.extend_from_slice(&EOCD_SIG.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&(metas.len() as u16).to_le_bytes());
        out.extend_from_slice(&(metas.len() as u16).to_le_bytes());
        out.extend_from_slice(&cd_size.to_le_bytes());
        out.extend_from_slice(&cd_offset.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    }

    #[test]
    fn converts_kanji_and_kana_with_ipadic_segmenter_and_particle_rules() {
        let dict_dir = ensure_test_ipadic_dir();
        set_auto_download_enabled(false);
        set_dictionary_dir(Some(dict_dir));

        assert_eq!(transliterate_japanese_line("夜に駆ける"), "yoru ni kakeru");
        assert_eq!(
            transliterate_japanese_line("君は東京へ走って"),
            "kimi wa toukyou e hashitte"
        );
        assert_eq!(
            transliterate_japanese_line("ひらがな カタカナ"),
            "hiragana katakana"
        );

        let (line, words) = map_japanese_words("夜に駆ける", &["夜", "に", "駆", "ける"]);
        assert_eq!(line, "yoru ni kakeru");
        assert_eq!(
            words,
            vec![
                Some("yoru".to_string()),
                Some("ni".to_string()),
                Some("ka".to_string()),
                Some("keru".to_string()),
            ]
        );
    }

    #[test]
    fn extracts_nested_ipadic_zip_archive_and_rejects_traversal() {
        let dst = std::env::temp_dir().join(format!("yourust-ipadic-zip-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dst);
        let zip = build_zip_with_nested_dict();
        let found = extract_zip(&zip, &dst).expect("extract valid nested zip");
        assert!(found.join("metadata.json").is_file());
        assert!(found.join("dict.trie").is_file());
        let _ = fs::remove_dir_all(&dst);

        assert!(sanitize_zip_rel_path("../escape").is_err());
        assert!(sanitize_zip_rel_path("/abs/path").is_err());
    }
}
