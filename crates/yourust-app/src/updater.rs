//! Opt-in `yt-dlp.exe` release checker and SHA-256 verified binary updater.
//!
//! Network calls run ONLY when the user explicitly triggers `--check-yt-dlp-update`
//! or `--update-yt-dlp`; nothing checks GitHub automatically in the background.

use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use thiserror::Error;

const GITHUB_LATEST_RELEASE_URL: &str =
    "https://api.github.com/repos/yt-dlp/yt-dlp/releases/latest";
const YT_DLP_EXE_NAME: &str = "yt-dlp.exe";
const YT_DLP_SUMS_NAME: &str = "SHA2-256SUMS";

/// Parsed metadata for the latest `yt-dlp` GitHub release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct YtDlpReleaseInfo {
    pub tag: String,
    pub exe_url: String,
    pub exe_size: u64,
    pub sums_url: Option<String>,
}

/// Errors raised when inspecting, downloading, or verifying a `yt-dlp` update.
#[derive(Debug, Error)]
pub enum UpdateError {
    #[error("HTTP request error: {0}")]
    Http(String),
    #[error("invalid GitHub release JSON: {0}")]
    Parse(String),
    #[error("SHA-256 mismatch: expected {expected}, got {actual}")]
    HashMismatch { expected: String, actual: String },
    #[error("SHA-256 entry for {0} missing from release checksums")]
    MissingChecksum(String),
    #[error("filesystem error: {0}")]
    Io(#[from] std::io::Error),
    #[error("unsupported platform for Windows yt-dlp updater")]
    UnsupportedPlatform,
}

/// Computes lowercase SHA-256 hex digest using pure Rust (FIPS 180-4, zero extra crates).
pub fn sha256_hex(data: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a_2f98,
        0x7137_4491,
        0xb5c0_fbcf,
        0xe9b5_dba5,
        0x3956_c25b,
        0x59f1_11f1,
        0x923f_82a4,
        0xab1c_5ed5,
        0xd807_aa98,
        0x1283_5b01,
        0x2431_85be,
        0x550c_7dc3,
        0x72be_5d74,
        0x80de_b1fe,
        0x9bdc_06a7,
        0xc19b_f174,
        0xe49b_69c1,
        0xefbe_4786,
        0x0fc1_9dc6,
        0x240c_a1cc,
        0x2de9_2c6f,
        0x4a74_84aa,
        0x5cb0_a9dc,
        0x76f9_88da,
        0x983e_5152,
        0xa831_c66d,
        0xb003_27c8,
        0xbf59_7fc7,
        0xc6e0_0bf3,
        0xd5a7_9147,
        0x06ca_6351,
        0x1429_2967,
        0x27b7_0a85,
        0x2e1b_2138,
        0x4d2c_6dfc,
        0x5338_0d13,
        0x650a_7354,
        0x766a_0abb,
        0x81c2_c92e,
        0x9272_2c85,
        0xa2bf_e8a1,
        0xa81a_664b,
        0xc24b_8b70,
        0xc76c_51a3,
        0xd192_e819,
        0xd699_0624,
        0xf40e_3585,
        0x106a_a070,
        0x19a4_c116,
        0x1e37_6c08,
        0x2748_774c,
        0x34b0_bcb5,
        0x391c_0cb3,
        0x4ed8_aa4a,
        0x5b9c_ca4f,
        0x682e_6ff3,
        0x748f_82ee,
        0x78a5_636f,
        0x84c8_7814,
        0x8cc7_0208,
        0x90be_fffa,
        0xa450_6ceb,
        0xbef9_a3f7,
        0xc671_78f2,
    ];

    let mut state: [u32; 8] = [
        0x6a09_e667,
        0xbb67_ae85,
        0x3c6e_f372,
        0xa54f_f53a,
        0x510e_527f,
        0x9b05_688c,
        0x1f83_d9ab,
        0x5be0_cd19,
    ];

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity(data.len() + 72);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while (padded.len() % 64) != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    for block in padded.as_chunks::<64>().0 {
        let mut w = [0u32; 64];
        for (i, chunk) in block.as_chunks::<4>().0.iter().enumerate() {
            w[i] = u32::from_be_bytes(*chunk);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }

        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = state;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }

        state[0] = state[0].wrapping_add(a);
        state[1] = state[1].wrapping_add(b);
        state[2] = state[2].wrapping_add(c);
        state[3] = state[3].wrapping_add(d);
        state[4] = state[4].wrapping_add(e);
        state[5] = state[5].wrapping_add(f);
        state[6] = state[6].wrapping_add(g);
        state[7] = state[7].wrapping_add(h);
    }

    let mut hex = String::with_capacity(64);
    for word in state {
        use std::fmt::Write;
        let _ = write!(hex, "{word:08x}");
    }
    hex
}

/// Parses GitHub's `/releases/latest` JSON payload for `yt-dlp.exe` and `SHA2-256SUMS`.
pub fn parse_github_release_json(raw: &str) -> Result<YtDlpReleaseInfo, UpdateError> {
    let root: Value = serde_json::from_str(raw).map_err(|e| UpdateError::Parse(e.to_string()))?;
    let tag = root
        .get("tag_name")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| UpdateError::Parse("missing `tag_name`".to_string()))?
        .trim()
        .to_string();

    let assets = root
        .get("assets")
        .and_then(Value::as_array)
        .ok_or_else(|| UpdateError::Parse("missing `assets` array".to_string()))?;

    let mut exe_url: Option<String> = None;
    let mut exe_size: u64 = 0;
    let mut sums_url: Option<String> = None;

    for asset in assets {
        let Some(name) = asset.get("name").and_then(Value::as_str) else {
            continue;
        };
        let Some(url) = asset.get("browser_download_url").and_then(Value::as_str) else {
            continue;
        };
        if name == YT_DLP_EXE_NAME {
            exe_url = Some(url.to_string());
            exe_size = asset.get("size").and_then(Value::as_u64).unwrap_or(0);
        } else if name == YT_DLP_SUMS_NAME {
            sums_url = Some(url.to_string());
        }
    }

    let exe_url = exe_url
        .ok_or_else(|| UpdateError::Parse(format!("asset `{YT_DLP_EXE_NAME}` not found")))?;

    Ok(YtDlpReleaseInfo {
        tag,
        exe_url,
        exe_size,
        sums_url,
    })
}

/// Extracts the SHA-256 hex digest for `filename` from a `SHA2-256SUMS` text file.
pub fn parse_sha256sums(raw: &str, filename: &str) -> Option<String> {
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let Some(hash) = parts.next() else {
            continue;
        };
        let Some(name) = parts.next() else {
            continue;
        };
        let clean_name = name.trim_start_matches('*');
        if clean_name.eq_ignore_ascii_case(filename)
            && hash.len() == 64
            && hash.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

/// Reads the version string printed by an existing local `yt-dlp.exe`.
pub fn current_yt_dlp_version(path: &Path) -> Result<String, UpdateError> {
    let out = Command::new(path).arg("--version").output()?;
    if !out.status.success() {
        return Err(UpdateError::Http(format!(
            "`{}` --version exited with {}",
            path.display(),
            out.status
        )));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// Verifies `bytes` against `expected_sha256` and atomically replaces `dest_path`.
pub fn verify_and_install_binary(
    bytes: &[u8],
    expected_sha256: &str,
    dest_path: &Path,
) -> Result<(), UpdateError> {
    let actual = sha256_hex(bytes);
    let expected = expected_sha256.trim().to_ascii_lowercase();
    if actual != expected {
        return Err(UpdateError::HashMismatch { expected, actual });
    }

    if let Some(parent) = dest_path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }

    let tmp_new = PathBuf::from(format!("{}.new", dest_path.display()));
    let tmp_bak = PathBuf::from(format!("{}.bak", dest_path.display()));
    let _ = fs::remove_file(&tmp_new);
    let _ = fs::remove_file(&tmp_bak);

    fs::write(&tmp_new, bytes)?;
    let had_existing = dest_path.exists();
    if had_existing {
        fs::rename(dest_path, &tmp_bak)?;
    }

    if let Err(err) = fs::rename(&tmp_new, dest_path) {
        if had_existing && tmp_bak.exists() {
            let _ = fs::rename(&tmp_bak, dest_path);
        }
        let _ = fs::remove_file(&tmp_new);
        return Err(UpdateError::Io(err));
    }

    let _ = fs::remove_file(&tmp_bak);
    Ok(())
}

/// Queries GitHub for the latest `yt-dlp` release metadata (network request on demand).
pub fn check_latest_release() -> Result<YtDlpReleaseInfo, UpdateError> {
    let body = fetch_https_bytes(GITHUB_LATEST_RELEASE_URL)?;
    let text = String::from_utf8_lossy(&body);
    parse_github_release_json(&text)
}

/// Downloads `yt-dlp.exe` and `SHA2-256SUMS`, verifies SHA-256, and installs into `dest_path`.
pub fn download_and_install_update(
    info: &YtDlpReleaseInfo,
    dest_path: &Path,
) -> Result<String, UpdateError> {
    let sums_url = info
        .sums_url
        .as_deref()
        .ok_or_else(|| UpdateError::MissingChecksum(YT_DLP_SUMS_NAME.to_string()))?;
    let sums_bytes = fetch_https_bytes(sums_url)?;
    let sums_text = String::from_utf8_lossy(&sums_bytes);
    let expected_hash = parse_sha256sums(&sums_text, YT_DLP_EXE_NAME)
        .ok_or_else(|| UpdateError::MissingChecksum(YT_DLP_EXE_NAME.to_string()))?;

    let exe_bytes = fetch_https_bytes(&info.exe_url)?;
    verify_and_install_binary(&exe_bytes, &expected_hash, dest_path)?;
    Ok(expected_hash)
}

#[cfg(windows)]
fn fetch_https_bytes(url: &str) -> Result<Vec<u8>, UpdateError> {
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
                // SAFETY: closes a valid WinHTTP handle owned by this guard.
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
    // SAFETY: buffers are sized to hold any slice of `wide`.
    unsafe {
        WinHttpCrackUrl(&wide, 0, &mut comps)
            .map_err(|e| UpdateError::Http(format!("WinHttpCrackUrl failed: {e}")))?;
    }
    let host = String::from_utf16_lossy(&host_buf[..comps.dwHostNameLength as usize]);
    let path = String::from_utf16_lossy(&path_buf[..comps.dwUrlPathLength as usize]);
    let extra = String::from_utf16_lossy(&extra_buf[..comps.dwExtraInfoLength as usize]);
    let path_and_query = if path.is_empty() && extra.is_empty() {
        "/".to_string()
    } else {
        format!("{path}{extra}")
    };
    let is_https = comps.nScheme.0 == 2;
    let port = if comps.nPort != 0 {
        comps.nPort
    } else if is_https {
        443
    } else {
        80
    };

    let agent = HSTRING::from("YouRust/0.1.0");
    // SAFETY: opens a transient WinHTTP session closed by `_session`.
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
        return Err(UpdateError::Http(format!(
            "WinHttpOpen failed: {}",
            std::io::Error::last_os_error()
        )));
    }
    let _session = HandleGuard(session_raw);

    let host_wide = HSTRING::from(host.as_str());
    // SAFETY: connects to parsed host/port for `_session`.
    let connect_raw = unsafe { WinHttpConnect(session_raw, &host_wide, port, 0) };
    if connect_raw.is_null() {
        return Err(UpdateError::Http(format!(
            "WinHttpConnect failed: {}",
            std::io::Error::last_os_error()
        )));
    }
    let _connect = HandleGuard(connect_raw);

    let method_wide = HSTRING::from("GET");
    let path_wide = HSTRING::from(path_and_query.as_str());
    let flags = if is_https {
        WINHTTP_FLAG_SECURE
    } else {
        WINHTTP_OPEN_REQUEST_FLAGS(0)
    };
    // SAFETY: creates GET request handle freed by `_request`.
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
        return Err(UpdateError::Http(format!(
            "WinHttpOpenRequest failed: {}",
            std::io::Error::last_os_error()
        )));
    }
    let _request = HandleGuard(req_raw);

    // SAFETY: sets network timeouts and accepts GitHub JSON headers cleanly.
    unsafe {
        let _ = WinHttpSetTimeouts(req_raw, 10_000, 10_000, 15_000, 60_000);
        let hdr = HSTRING::from("Accept: application/vnd.github+json\r\n");
        let _ = WinHttpAddRequestHeaders(
            req_raw,
            hdr.as_wide(),
            WINHTTP_ADDREQ_FLAG_ADD | WINHTTP_ADDREQ_FLAG_REPLACE,
        );
        WinHttpSendRequest(req_raw, None, None, 0, 0, 0)
            .map_err(|e| UpdateError::Http(format!("WinHttpSendRequest failed: {e}")))?;
        WinHttpReceiveResponse(req_raw, std::ptr::null_mut())
            .map_err(|e| UpdateError::Http(format!("WinHttpReceiveResponse failed: {e}")))?;
    }

    let mut status_code: u32 = 0;
    let mut status_len: u32 = size_of::<u32>() as u32;
    // SAFETY: reads numeric HTTP status code into `status_code`.
    unsafe {
        WinHttpQueryHeaders(
            req_raw,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some((&mut status_code as *mut u32).cast::<c_void>()),
            &mut status_len,
            std::ptr::null_mut(),
        )
        .map_err(|e| UpdateError::Http(format!("WinHttpQueryHeaders failed: {e}")))?;
    }
    if !(200..300).contains(&status_code) {
        return Err(UpdateError::Http(format!(
            "server returned HTTP status {status_code} for {url}"
        )));
    }

    let mut out = Vec::new();
    loop {
        let mut avail: u32 = 0;
        // SAFETY: queries remaining buffered bytes for the response handle.
        unsafe {
            WinHttpQueryDataAvailable(req_raw, &mut avail)
                .map_err(|e| UpdateError::Http(format!("WinHttpQueryDataAvailable failed: {e}")))?;
        }
        if avail == 0 {
            break;
        }
        let mut chunk = vec![0u8; avail as usize];
        let mut read: u32 = 0;
        // SAFETY: `chunk` has capacity `avail`.
        unsafe {
            WinHttpReadData(
                req_raw,
                chunk.as_mut_ptr().cast::<c_void>(),
                avail,
                &mut read,
            )
            .map_err(|e| UpdateError::Http(format!("WinHttpReadData failed: {e}")))?;
        }
        chunk.truncate(read as usize);
        if chunk.is_empty() {
            break;
        }
        out.extend_from_slice(&chunk);
    }

    Ok(out)
}

#[cfg(not(windows))]
fn fetch_https_bytes(_url: &str) -> Result<Vec<u8>, UpdateError> {
    Err(UpdateError::UnsupportedPlatform)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_matches_nist_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn parses_github_release_and_sha256sums() {
        let sample = r#"{
            "tag_name": "2026.12.10",
            "assets": [
                {"name": "yt-dlp.exe", "size": 24000000, "browser_download_url": "https://example.test/yt-dlp.exe"},
                {"name": "SHA2-256SUMS", "size": 1024, "browser_download_url": "https://example.test/SHA2-256SUMS"}
            ]
        }"#;
        let info = parse_github_release_json(sample).expect("valid release JSON");
        assert_eq!(info.tag, "2026.12.10");
        assert_eq!(info.exe_size, 24_000_000);
        assert_eq!(info.exe_url, "https://example.test/yt-dlp.exe");
        assert_eq!(
            info.sums_url.as_deref(),
            Some("https://example.test/SHA2-256SUMS")
        );

        let sums = "deadbeef  other.bin\nac8abef21e2c2a6a341cff7969b05497aad40390b22beb5ab1bd1cdcf8792df5  yt-dlp.exe\n";
        assert_eq!(
            parse_sha256sums(sums, "yt-dlp.exe").as_deref(),
            Some("ac8abef21e2c2a6a341cff7969b05497aad40390b22beb5ab1bd1cdcf8792df5")
        );
    }

    #[test]
    fn verify_and_install_rejects_bad_hash_and_replaces_valid_binary_atomically() {
        let dir = PathBuf::from("target")
            .join("test-tmp")
            .join("updater-atomic");
        let _ = fs::remove_dir_all(&dir);
        let dest = dir.join("yt-dlp.exe");
        fs::create_dir_all(&dir).expect("create test dir");
        fs::write(&dest, b"old-binary").expect("write old file");

        let new_bytes = b"new-yt-dlp-payload";
        let err = verify_and_install_binary(
            new_bytes,
            "0000000000000000000000000000000000000000000000000000000000000000",
            &dest,
        )
        .expect_err("bad hash must be rejected");
        assert!(matches!(err, UpdateError::HashMismatch { .. }));
        assert_eq!(fs::read(&dest).expect("old file untouched"), b"old-binary");

        let good_hash = sha256_hex(new_bytes);
        verify_and_install_binary(new_bytes, &good_hash, &dest).expect("valid hash installs");
        assert_eq!(fs::read(&dest).expect("new file installed"), new_bytes);
        assert!(!PathBuf::from(format!("{}.bak", dest.display())).exists());
        assert!(!PathBuf::from(format!("{}.new", dest.display())).exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn reads_local_yt_dlp_version_when_present() {
        let bin = PathBuf::from("..")
            .join("..")
            .join("bin")
            .join("yt-dlp.exe");
        if bin.is_file() {
            let ver = current_yt_dlp_version(&bin).expect("yt-dlp --version should succeed");
            assert!(!ver.is_empty());
        }
    }
}
