//! Secure cookie persistence using Windows Credential Manager with DPAPI fallback.

use crate::cookies::secure_delete_file;
use crate::AuthError;
use std::fs;
use std::path::PathBuf;

/// Target identifier in Windows Credential Manager.
pub const CREDENTIAL_TARGET: &str = "YouRust:youtube_music_session";
/// Target identifier in Windows Credential Manager for Spotify Web Player `sp_dc` cookie.
pub const SPOTIFY_CREDENTIAL_TARGET: &str = "YouRust:spotify_sp_dc";
const LEGACY_SPOTIFY_OAUTH_TARGET: &str = "YouRust:spotify_oauth";
/// Safe threshold below Windows Credential Manager's ~2.5 KB credential blob limit.
pub const CRED_MAX_SAFE_BYTES: usize = 2048;

/// Backend where the current session cookie jar is stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StorageBackend {
    CredentialManager,
    DpapiFile,
}

impl StorageBackend {
    pub fn label(self) -> &'static str {
        match self {
            Self::CredentialManager => "Credential Manager",
            Self::DpapiFile => "DPAPI",
        }
    }
}

/// Summary of authentication state safe to display in the UI (never contains secrets).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SessionStatus {
    pub signed_in: bool,
    pub backend: Option<StorageBackend>,
}

/// Manages saving, loading, inspecting, and wiping persisted YouTube Music cookies.
#[derive(Debug, Clone)]
pub struct SessionStore {
    data_dir: PathBuf,
    target_name: String,
}

impl SessionStore {
    /// Creates a store using the default Credential Manager target and `data_dir` for DPAPI fallback.
    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        Self {
            data_dir: data_dir.into(),
            target_name: CREDENTIAL_TARGET.to_string(),
        }
    }

    /// Keep Spotify `sp_dc` cookie and its encrypted fallback separate from YouTube Music.
    pub fn spotify(data_dir: impl Into<PathBuf>) -> Self {
        Self {
            data_dir: data_dir.into().join("spotify"),
            target_name: SPOTIFY_CREDENTIAL_TARGET.to_owned(),
        }
    }

    /// Path to the DPAPI-encrypted session file used when cookies exceed CredMan size limits.
    pub fn dpapi_path(&self) -> PathBuf {
        self.data_dir.join("session.dpapi")
    }

    /// Path to the isolated WebView2 user data directory.
    pub fn webview_dir(&self) -> PathBuf {
        self.data_dir.join("webview-login")
    }

    /// Persists Netscape-formatted cookies into Credential Manager or DPAPI-encrypted file.
    pub fn save_netscape_cookies(&self, netscape_text: &str) -> Result<StorageBackend, AuthError> {
        self.save_secret(netscape_text)
    }

    pub fn save_secret(&self, value: &str) -> Result<StorageBackend, AuthError> {
        let bytes = value.as_bytes();
        if bytes.len() <= CRED_MAX_SAFE_BYTES {
            cred_write_bytes(&self.target_name, bytes)?;
            secure_delete_file(&self.dpapi_path());
            Ok(StorageBackend::CredentialManager)
        } else {
            let encrypted = dpapi_protect(bytes)?;
            fs::create_dir_all(&self.data_dir)?;
            let dpapi_path = self.dpapi_path();
            let tmp_path = self.data_dir.join("session.dpapi.tmp");
            fs::write(&tmp_path, &encrypted)?;
            if fs::rename(&tmp_path, &dpapi_path).is_err() {
                fs::write(&dpapi_path, &encrypted)?;
                secure_delete_file(&tmp_path);
            }
            let _ = cred_delete(&self.target_name);
            Ok(StorageBackend::DpapiFile)
        }
    }

    /// Loads persisted Netscape cookie text and identifies which backend stored it.
    pub fn load_netscape_cookies(&self) -> Result<Option<(String, StorageBackend)>, AuthError> {
        self.load_secret()
    }

    pub fn load_secret(&self) -> Result<Option<(String, StorageBackend)>, AuthError> {
        if let Some(raw) = cred_read_bytes(&self.target_name)? {
            let text = String::from_utf8(raw)
                .map_err(|e| AuthError::Storage(format!("stored cookie UTF-8 error: {e}")))?;
            if !text.trim().is_empty() {
                return Ok(Some((text, StorageBackend::CredentialManager)));
            }
        }

        let dpapi_path = self.dpapi_path();
        if dpapi_path.is_file() {
            let cipher = fs::read(&dpapi_path)?;
            let plain = dpapi_unprotect(&cipher)?;
            let text = String::from_utf8(plain)
                .map_err(|e| AuthError::Storage(format!("DPAPI cookie UTF-8 error: {e}")))?;
            if !text.trim().is_empty() {
                return Ok(Some((text, StorageBackend::DpapiFile)));
            }
        }

        Ok(None)
    }

    /// Checks whether a persisted session exists without exposing cookie contents.
    pub fn status(&self) -> SessionStatus {
        if cred_exists(&self.target_name) {
            return SessionStatus {
                signed_in: true,
                backend: Some(StorageBackend::CredentialManager),
            };
        }
        if self.dpapi_path().is_file() {
            return SessionStatus {
                signed_in: true,
                backend: Some(StorageBackend::DpapiFile),
            };
        }
        SessionStatus {
            signed_in: false,
            backend: None,
        }
    }

    /// Deletes all persisted credentials, DPAPI blobs, temporary cookie files, and WebView2 data.
    pub fn clear_session(&self) -> Result<(), AuthError> {
        cred_delete(&self.target_name)?;
        if self.target_name == SPOTIFY_CREDENTIAL_TARGET {
            let _ = cred_delete(LEGACY_SPOTIFY_OAUTH_TARGET);
        }
        self.clear_local_files()
    }

    /// Clears only local DPAPI, temporary cookie files, and WebView2 folder in `data_dir`.
    pub fn clear_local_files(&self) -> Result<(), AuthError> {
        secure_delete_file(&self.dpapi_path());
        secure_delete_file(&self.data_dir.join("session.dpapi.tmp"));

        if self.data_dir.is_dir() {
            for entry in fs::read_dir(&self.data_dir)? {
                let entry = entry?;
                let path = entry.path();
                if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                    if name.starts_with("temp-cookies-") && name.ends_with(".txt") {
                        secure_delete_file(&path);
                    }
                }
            }
        }

        let wv = self.webview_dir();
        if wv.exists() {
            let _ = fs::remove_dir_all(&wv);
        }

        Ok(())
    }
}

/// Generates independent PKCE verifier and OAuth state values with the system RNG.
#[cfg(windows)]
pub fn pkce_material() -> Result<(String, [u8; 32], String), AuthError> {
    use windows::Win32::Security::Cryptography::{
        BCryptGenRandom, BCryptHash, BCRYPT_ALG_HANDLE, BCRYPT_SHA256_ALG_HANDLE,
        BCRYPT_USE_SYSTEM_PREFERRED_RNG,
    };

    let mut random = [0u8; 64];
    let mut challenge = [0u8; 32];
    // SAFETY: The slices point to writable buffers and the handles select system providers.
    unsafe {
        BCryptGenRandom(
            BCRYPT_ALG_HANDLE::default(),
            &mut random,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    }
    .ok()
    .map_err(|e| AuthError::Storage(format!("OAuth randomness unavailable: {e}")))?;
    let hex = |data: &[u8]| data.iter().map(|b| format!("{b:02x}")).collect::<String>();
    let verifier = hex(&random[..32]);
    let state = hex(&random[32..]);
    // SAFETY: The SHA-256 provider writes at most the stated digest length.
    unsafe {
        BCryptHash(
            BCRYPT_SHA256_ALG_HANDLE,
            None,
            verifier.as_bytes(),
            &mut challenge,
        )
    }
    .ok()
    .map_err(|e| AuthError::Storage(format!("OAuth challenge unavailable: {e}")))?;
    Ok((verifier, challenge, state))
}

#[cfg(windows)]
mod win_sec {
    use crate::AuthError;
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows::core::{PCWSTR, PWSTR};
    use windows::Win32::Foundation::{LocalFree, ERROR_NOT_FOUND, HLOCAL};
    use windows::Win32::Security::Credentials::{
        CredDeleteW, CredFree, CredReadW, CredWriteW, CREDENTIALW, CRED_PERSIST_LOCAL_MACHINE,
        CRED_TYPE_GENERIC,
    };
    use windows::Win32::Security::Cryptography::{
        CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    fn to_wide_null(s: &str) -> Vec<u16> {
        OsStr::new(s).encode_wide().chain(Some(0)).collect()
    }

    pub fn dpapi_protect(plain: &[u8]) -> Result<Vec<u8>, AuthError> {
        let mut input = plain.to_vec();
        let in_blob = CRYPT_INTEGER_BLOB {
            cbData: u32::try_from(input.len())
                .map_err(|_| AuthError::Storage("cookie payload too large".to_string()))?,
            pbData: input.as_mut_ptr(),
        };
        let mut out_blob = CRYPT_INTEGER_BLOB::default();

        unsafe {
            CryptProtectData(
                &in_blob,
                PCWSTR::null(),
                None,
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out_blob,
            )
            .map_err(|e| AuthError::Storage(format!("CryptProtectData failed: {e}")))?;
        }

        let out_slice =
            unsafe { std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize) };
        let result = out_slice.to_vec();
        unsafe {
            let _ = LocalFree(HLOCAL(out_blob.pbData.cast()));
        }
        Ok(result)
    }

    pub fn dpapi_unprotect(cipher: &[u8]) -> Result<Vec<u8>, AuthError> {
        let mut input = cipher.to_vec();
        let in_blob = CRYPT_INTEGER_BLOB {
            cbData: u32::try_from(input.len())
                .map_err(|_| AuthError::Storage("encrypted blob too large".to_string()))?,
            pbData: input.as_mut_ptr(),
        };
        let mut out_blob = CRYPT_INTEGER_BLOB::default();

        unsafe {
            CryptUnprotectData(
                &in_blob,
                None,
                None,
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out_blob,
            )
            .map_err(|e| AuthError::Storage(format!("CryptUnprotectData failed: {e}")))?;
        }

        let out_slice =
            unsafe { std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize) };
        let result = out_slice.to_vec();
        unsafe {
            let _ = LocalFree(HLOCAL(out_blob.pbData.cast()));
        }
        Ok(result)
    }

    pub fn cred_write_bytes(target: &str, bytes: &[u8]) -> Result<(), AuthError> {
        let mut target_w = to_wide_null(target);
        let mut user_w = to_wide_null("YouRust");
        let mut blob = bytes.to_vec();

        let cred = CREDENTIALW {
            Type: CRED_TYPE_GENERIC,
            TargetName: PWSTR(target_w.as_mut_ptr()),
            UserName: PWSTR(user_w.as_mut_ptr()),
            CredentialBlobSize: u32::try_from(blob.len())
                .map_err(|_| AuthError::Storage("credential blob too large".to_string()))?,
            CredentialBlob: blob.as_mut_ptr(),
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            ..Default::default()
        };

        unsafe {
            CredWriteW(&cred, 0)
                .map_err(|e| AuthError::Storage(format!("CredWriteW failed: {e}")))?;
        }
        Ok(())
    }

    pub fn cred_read_bytes(target: &str) -> Result<Option<Vec<u8>>, AuthError> {
        let target_w = to_wide_null(target);
        let mut cred_ptr: *mut CREDENTIALW = std::ptr::null_mut();

        let res = unsafe {
            CredReadW(
                PCWSTR(target_w.as_ptr()),
                CRED_TYPE_GENERIC,
                0,
                &mut cred_ptr,
            )
        };
        if let Err(err) = res {
            if err.code() == ERROR_NOT_FOUND.to_hresult() {
                return Ok(None);
            }
            return Err(AuthError::Storage(format!("CredReadW failed: {err}")));
        }
        if cred_ptr.is_null() {
            return Ok(None);
        }

        let bytes = unsafe {
            let cred = &*cred_ptr;
            if cred.CredentialBlob.is_null() || cred.CredentialBlobSize == 0 {
                Vec::new()
            } else {
                std::slice::from_raw_parts(cred.CredentialBlob, cred.CredentialBlobSize as usize)
                    .to_vec()
            }
        };
        unsafe {
            CredFree(cred_ptr.cast());
        }
        Ok(Some(bytes))
    }

    pub fn cred_exists(target: &str) -> bool {
        let target_w = to_wide_null(target);
        let mut cred_ptr: *mut CREDENTIALW = std::ptr::null_mut();
        let res = unsafe {
            CredReadW(
                PCWSTR(target_w.as_ptr()),
                CRED_TYPE_GENERIC,
                0,
                &mut cred_ptr,
            )
        };
        if res.is_ok() && !cred_ptr.is_null() {
            unsafe {
                CredFree(cred_ptr.cast());
            }
            true
        } else {
            false
        }
    }

    pub fn cred_delete(target: &str) -> Result<(), AuthError> {
        let target_w = to_wide_null(target);
        let res = unsafe { CredDeleteW(PCWSTR(target_w.as_ptr()), CRED_TYPE_GENERIC, 0) };
        if let Err(err) = res {
            if err.code() != ERROR_NOT_FOUND.to_hresult() {
                return Err(AuthError::Storage(format!("CredDeleteW failed: {err}")));
            }
        }
        Ok(())
    }
}

#[cfg(not(windows))]
mod win_sec {
    use crate::AuthError;

    pub fn dpapi_protect(_plain: &[u8]) -> Result<Vec<u8>, AuthError> {
        Err(AuthError::Storage("DPAPI requires Windows".to_string()))
    }

    pub fn dpapi_unprotect(_cipher: &[u8]) -> Result<Vec<u8>, AuthError> {
        Err(AuthError::Storage("DPAPI requires Windows".to_string()))
    }

    pub fn cred_write_bytes(_target: &str, _bytes: &[u8]) -> Result<(), AuthError> {
        Err(AuthError::Storage(
            "Credential Manager requires Windows".to_string(),
        ))
    }

    pub fn cred_read_bytes(_target: &str) -> Result<Option<Vec<u8>>, AuthError> {
        Ok(None)
    }

    pub fn cred_exists(_target: &str) -> bool {
        false
    }

    pub fn cred_delete(_target: &str) -> Result<(), AuthError> {
        Ok(())
    }
}

use win_sec::{cred_delete, cred_exists, cred_read_bytes, cred_write_bytes};
pub use win_sec::{dpapi_protect, dpapi_unprotect};

/// Encrypts `plain` bytes for the current Windows user via DPAPI.
pub fn protect_bytes(plain: &[u8]) -> Result<Vec<u8>, AuthError> {
    dpapi_protect(plain)
}

/// Decrypts DPAPI-protected `cipher` bytes for the current Windows user.
pub fn unprotect_bytes(cipher: &[u8]) -> Result<Vec<u8>, AuthError> {
    dpapi_unprotect(cipher)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn dpapi_roundtrip_encrypts_and_decrypts() {
        let plain =
            b"# Netscape HTTP Cookie File\n.youtube.com\tTRUE\t/\tTRUE\t0\tSAPISID\tdummy\n";
        let cipher = dpapi_protect(plain).expect("dpapi protect");
        assert_ne!(cipher.as_slice(), plain);
        let decrypted = dpapi_unprotect(&cipher).expect("dpapi unprotect");
        assert_eq!(decrypted.as_slice(), plain);
    }

    #[test]
    fn clear_local_files_wipes_dpapi_and_temp_cookies() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("target")
            .join("test-tmp")
            .join("platform-creds-unit");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("mkdir");

        let store = SessionStore::new(&dir);
        fs::write(store.dpapi_path(), b"cipher-bytes").expect("write dpapi");
        fs::write(dir.join("temp-cookies-1234.txt"), b"temp").expect("write temp");
        fs::create_dir_all(store.webview_dir()).expect("mkdir wv");

        store.clear_local_files().expect("clear local files");
        assert!(!store.dpapi_path().exists());
        assert!(!dir.join("temp-cookies-1234.txt").exists());
        assert!(!store.webview_dir().exists());

        let _ = fs::remove_dir_all(&dir);
    }
}
