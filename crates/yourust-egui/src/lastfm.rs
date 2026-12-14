//! Last.fm API 2.0 authentication (Web auth), Now Playing updates, and scrobbling.

use std::collections::BTreeMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use yourust_source::{HttpTransport, WinHttpTransport};

const LASTFM_API_URL: &str = "https://ws.audioscrobbler.com/2.0/";
const LASTFM_AUTH_URL: &str = "https://www.last.fm/api/auth/";
const SESSION_FILE: &str = "lastfm_session.dpapi";
const APP_KEY_FILE: &str = "lastfm_app.json";

const BUILD_KEY: Option<(&[u8], &[u8])> = include!(concat!(env!("OUT_DIR"), "/lastfm_key.rs"));

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scrobble {
    pub artist: String,
    pub track: String,
    pub album: Option<String>,
    pub timestamp: i64,
    pub duration: Option<u32>,
}

#[derive(Clone, Debug, Deserialize)]
struct AppCredentials {
    api_key: String,
    api_secret: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct SavedSession {
    user: String,
    key: String,
}

#[derive(Default)]
struct LastfmState {
    data_dir: Option<PathBuf>,
    session: Option<SavedSession>,
}

static STATE: OnceLock<Mutex<LastfmState>> = OnceLock::new();
static REVOKED: AtomicBool = AtomicBool::new(false);

fn state() -> &'static Mutex<LastfmState> {
    STATE.get_or_init(Default::default)
}

fn load_app_credentials() -> Option<AppCredentials> {
    if let (Ok(k), Ok(s)) = (
        std::env::var("YTM_LASTFM_API_KEY"),
        std::env::var("YTM_LASTFM_API_SECRET"),
    ) {
        let (k, s) = (k.trim().to_owned(), s.trim().to_owned());
        if !k.is_empty() && !s.is_empty() {
            return Some(AppCredentials {
                api_key: k,
                api_secret: s,
            });
        }
    }

    let dir = state().lock().ok().and_then(|st| st.data_dir.clone());
    if let Some(dir) = dir
        && let Ok(bytes) = std::fs::read(dir.join(APP_KEY_FILE))
        && let Ok(parsed) = serde_json::from_slice::<AppCredentials>(&bytes)
    {
        let (k, s) = (
            parsed.api_key.trim().to_owned(),
            parsed.api_secret.trim().to_owned(),
        );
        if !k.is_empty() && !s.is_empty() {
            return Some(AppCredentials {
                api_key: k,
                api_secret: s,
            });
        }
    }

    if let Some((masked, pad)) = BUILD_KEY {
        let raw: Vec<u8> = masked.iter().zip(pad).map(|(a, b)| a ^ b).collect();
        if let Ok(text) = String::from_utf8(raw)
            && let Some((k, s)) = text.split_once('\n')
        {
            let (k, s) = (k.trim().to_owned(), s.trim().to_owned());
            if !k.is_empty() && !s.is_empty() {
                return Some(AppCredentials {
                    api_key: k,
                    api_secret: s,
                });
            }
        }
    }

    None
}

/// Computes lowercase hex MD5 (RFC 1321) for Last.fm `api_sig` signatures.
pub fn md5_hex(input: &[u8]) -> String {
    const S: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5,
        9, 14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10,
        15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    const K: [u32; 64] = [
        0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613,
        0xfd469501, 0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193,
        0xa679438e, 0x49b40821, 0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d,
        0x02441453, 0xd8a1e681, 0xe7d3fbc8, 0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed,
        0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a, 0xfffa3942, 0x8771f681, 0x6d9d6122,
        0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70, 0x289b7ec6, 0xeaa127fa,
        0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665, 0xf4292244,
        0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1,
        0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb,
        0xeb86d391,
    ];

    let bit_len = (input.len() as u64).wrapping_mul(8);
    let mut msg = input.to_vec();
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_le_bytes());

    let mut a0: u32 = 0x67452301;
    let mut b0: u32 = 0xefcdab89;
    let mut c0: u32 = 0x98badcfe;
    let mut d0: u32 = 0x10325476;

    for chunk in msg.chunks_exact(64) {
        let mut m = [0u32; 16];
        for (i, word) in m.iter_mut().enumerate() {
            let off = i * 4;
            *word = u32::from_le_bytes([
                chunk[off],
                chunk[off + 1],
                chunk[off + 2],
                chunk[off + 3],
            ]);
        }

        let (mut a, mut b, mut c, mut d) = (a0, b0, c0, d0);
        for i in 0..64 {
            let (f, g) = match i {
                0..=15 => ((b & c) | ((!b) & d), i),
                16..=31 => ((d & b) | ((!d) & c), (5 * i + 1) % 16),
                32..=47 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | (!d)), (7 * i) % 16),
            };
            let temp = d;
            d = c;
            c = b;
            let sum = a.wrapping_add(f).wrapping_add(K[i]).wrapping_add(m[g]);
            b = b.wrapping_add(sum.rotate_left(S[i]));
            a = temp;
        }
        a0 = a0.wrapping_add(a);
        b0 = b0.wrapping_add(b);
        c0 = c0.wrapping_add(c);
        d0 = d0.wrapping_add(d);
    }

    let mut digest = [0u8; 16];
    digest[0..4].copy_from_slice(&a0.to_le_bytes());
    digest[4..8].copy_from_slice(&b0.to_le_bytes());
    digest[8..12].copy_from_slice(&c0.to_le_bytes());
    digest[12..16].copy_from_slice(&d0.to_le_bytes());
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Computes Last.fm `api_sig`: sorted `(key, value)` excluding `format`/`callback` + `secret`.
pub fn sign_params(params: &[(&str, &str)], secret: &str) -> String {
    let mut sorted = BTreeMap::new();
    for &(k, v) in params {
        if k == "format" || k == "callback" || k == "api_sig" {
            continue;
        }
        sorted.insert(k, v);
    }
    let mut raw = String::new();
    for (k, v) in sorted {
        raw.push_str(k);
        raw.push_str(v);
    }
    raw.push_str(secret);
    md5_hex(raw.as_bytes())
}

fn form_encode(params: &[(&str, &str)]) -> String {
    let mut ser = url::form_urlencoded::Serializer::new(String::new());
    for &(k, v) in params {
        ser.append_pair(k, v);
    }
    ser.finish()
}

fn parse_lastfm_error(v: &serde_json::Value) -> Option<(i64, String)> {
    let code = v.get("error")?.as_i64()?;
    let msg = v
        .get("message")
        .and_then(|m| m.as_str())
        .unwrap_or("Last.fm error")
        .to_owned();
    Some((code, msg))
}

fn api_get<T: HttpTransport>(
    transport: &T,
    creds: &AppCredentials,
    extra: &[(&str, &str)],
) -> anyhow::Result<serde_json::Value> {
    let mut params: Vec<(&str, &str)> = Vec::with_capacity(extra.len() + 3);
    params.push(("api_key", &creds.api_key));
    params.extend_from_slice(extra);
    let sig = sign_params(&params, &creds.api_secret);
    params.push(("api_sig", &sig));
    params.push(("format", "json"));
    let url = format!("{LASTFM_API_URL}?{}", form_encode(&params));
    let resp = transport.get_bytes(&url, &[("Accept", "application/json")])?;
    if resp.status >= 500 {
        anyhow::bail!("Last.fm HTTP {}", resp.status);
    }
    let json: serde_json::Value = serde_json::from_slice(&resp.bytes)?;
    Ok(json)
}

fn api_post<T: HttpTransport>(
    transport: &T,
    creds: &AppCredentials,
    session_key: &str,
    extra: &[(&str, &str)],
) -> anyhow::Result<serde_json::Value> {
    let mut params: Vec<(&str, &str)> = Vec::with_capacity(extra.len() + 4);
    params.push(("api_key", &creds.api_key));
    params.push(("sk", session_key));
    params.extend_from_slice(extra);
    let sig = sign_params(&params, &creds.api_secret);
    params.push(("api_sig", &sig));
    params.push(("format", "json"));
    let body = form_encode(&params);
    let headers = [
        (
            "Content-Type",
            "application/x-www-form-urlencoded; charset=utf-8",
        ),
        ("Accept", "application/json"),
    ];
    let resp = transport.post_json(LASTFM_API_URL, &headers, &body)?;
    if resp.status >= 500 {
        anyhow::bail!("Last.fm HTTP {}", resp.status);
    }
    let json: serde_json::Value = serde_json::from_str(&resp.body)?;
    Ok(json)
}

fn save_session(dir: Option<&Path>, session: &SavedSession) -> anyhow::Result<()> {
    let Some(dir) = dir else {
        return Ok(());
    };
    std::fs::create_dir_all(dir)?;
    let plain = serde_json::to_vec(session)?;
    let cipher = yourust_platform::protect_bytes(&plain)?;
    std::fs::write(dir.join(SESSION_FILE), cipher)?;
    Ok(())
}

fn load_saved_session(dir: &Path) -> Option<SavedSession> {
    let cipher = std::fs::read(dir.join(SESSION_FILE)).ok()?;
    let plain = yourust_platform::unprotect_bytes(&cipher).ok()?;
    serde_json::from_slice(&plain).ok()
}

pub fn available() -> bool {
    load_app_credentials().is_some()
}

pub fn take_revoked() -> bool {
    REVOKED.swap(false, Ordering::AcqRel)
}

pub fn init(data_dir: &Path) {
    let loaded = load_saved_session(data_dir);
    if let Ok(mut guard) = state().lock() {
        guard.data_dir = Some(data_dir.to_path_buf());
        guard.session = loaded;
    }
}

pub fn user() -> Option<String> {
    state()
        .lock()
        .ok()
        .and_then(|st| st.session.as_ref().map(|s| s.user.clone()))
}

pub fn sign_out() {
    REVOKED.store(false, Ordering::Release);
    if let Ok(mut guard) = state().lock() {
        guard.session = None;
        if let Some(ref dir) = guard.data_dir {
            let _ = std::fs::remove_file(dir.join(SESSION_FILE));
        }
    }
}

pub async fn sign_in<H>(_http: H) -> anyhow::Result<String> {
    let creds = load_app_credentials().ok_or_else(|| {
        anyhow::anyhow!(
            "Chưa cấu hình Last.fm API key (tạo lastfm_app.json hoặc đặt YTM_LASTFM_API_KEY / YTM_LASTFM_API_SECRET)"
        )
    })?;

    let token_creds = creds.clone();
    let token = tokio::task::spawn_blocking(move || -> anyhow::Result<String> {
        let transport = WinHttpTransport::new();
        let json = api_get(&transport, &token_creds, &[("method", "auth.getToken")])?;
        if let Some((code, msg)) = parse_lastfm_error(&json) {
            anyhow::bail!("Last.fm {code}: {msg}");
        }
        json.get("token")
            .and_then(|t| t.as_str())
            .map(str::to_owned)
            .filter(|t| !t.is_empty())
            .ok_or_else(|| anyhow::anyhow!("Last.fm did not return auth token"))
    })
    .await??;

    let auth_url = format!(
        "{LASTFM_AUTH_URL}?{}",
        form_encode(&[("api_key", &creds.api_key), ("token", &token)])
    );
    crate::open::url(&auth_url);

    for _ in 0..45 {
        tokio::time::sleep(Duration::from_secs(2)).await;
        let poll_creds = creds.clone();
        let poll_token = token.clone();
        let step = tokio::task::spawn_blocking(move || -> anyhow::Result<Option<SavedSession>> {
            let transport = WinHttpTransport::new();
            let json = api_get(
                &transport,
                &poll_creds,
                &[("method", "auth.getSession"), ("token", &poll_token)],
            )?;
            if let Some((code, msg)) = parse_lastfm_error(&json) {
                if code == 14 {
                    return Ok(None);
                }
                anyhow::bail!("Last.fm {code}: {msg}");
            }
            let session_obj = json
                .get("session")
                .ok_or_else(|| anyhow::anyhow!("Missing Last.fm session payload"))?;
            let user = session_obj
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .trim()
                .to_owned();
            let key = session_obj
                .get("key")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .trim()
                .to_owned();
            if user.is_empty() || key.is_empty() {
                anyhow::bail!("Empty Last.fm session username or key");
            }
            Ok(Some(SavedSession { user, key }))
        })
        .await??;

        if let Some(session) = step {
            let username = session.user.clone();
            let dir = state().lock().ok().and_then(|st| st.data_dir.clone());
            save_session(dir.as_deref(), &session)?;
            if let Ok(mut guard) = state().lock() {
                guard.session = Some(session);
            }
            REVOKED.store(false, Ordering::Release);
            return Ok(username);
        }
    }

    anyhow::bail!("Hết thời gian chờ xác nhận Last.fm trên trình duyệt")
}

fn send_scrobble_with<T: HttpTransport>(
    transport: &T,
    creds: &AppCredentials,
    session_key: &str,
    play: &Scrobble,
    is_now_playing: bool,
) -> Result<(), String> {
    let method = if is_now_playing {
        "track.updateNowPlaying"
    } else {
        "track.scrobble"
    };
    let ts_str = play.timestamp.to_string();
    let dur_str = play.duration.map(|d| d.to_string());
    let mut params: Vec<(&str, &str)> = vec![
        ("method", method),
        ("artist", play.artist.as_str()),
        ("track", play.track.as_str()),
    ];
    if !is_now_playing {
        params.push(("timestamp", &ts_str));
    }
    if let Some(ref album) = play.album
        && !album.trim().is_empty()
    {
        params.push(("album", album.trim()));
    }
    if let Some(ref dur) = dur_str {
        params.push(("duration", dur.as_str()));
    }

    let json = api_post(transport, creds, session_key, &params).map_err(|e| e.to_string())?;
    if let Some((code, msg)) = parse_lastfm_error(&json) {
        if code == 9 {
            sign_out();
            REVOKED.store(true, Ordering::Release);
        }
        return Err(format!("Last.fm {code}: {msg}"));
    }
    Ok(())
}

pub fn now_playing<H>(_http: H, s: &Scrobble) -> impl Future<Output = ()> + Send + 'static {
    let owned = s.clone();
    async move {
        let Some(creds) = load_app_credentials() else {
            return;
        };
        let Some(sk) = state()
            .lock()
            .ok()
            .and_then(|st| st.session.as_ref().map(|sess| sess.key.clone()))
        else {
            return;
        };
        let _ = tokio::task::spawn_blocking(move || {
            let transport = WinHttpTransport::new();
            if let Err(err) = send_scrobble_with(&transport, &creds, &sk, &owned, true) {
                log::debug!("Last.fm now playing failed: {err}");
            }
        })
        .await;
    }
}

pub fn scrobble<H>(_http: H, s: Scrobble) -> impl Future<Output = ()> + Send + 'static {
    async move {
        let Some(creds) = load_app_credentials() else {
            return;
        };
        let Some(sk) = state()
            .lock()
            .ok()
            .and_then(|st| st.session.as_ref().map(|sess| sess.key.clone()))
        else {
            return;
        };
        let _ = tokio::task::spawn_blocking(move || {
            let transport = WinHttpTransport::new();
            if let Err(err) = send_scrobble_with(&transport, &creds, &sk, &s, false) {
                log::debug!("Last.fm scrobble failed: {err}");
            }
        })
        .await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use yourust_source::{HttpBytesResponse, HttpResponse, SourceError};

    struct MockHttp {
        posts: Mutex<VecDeque<Result<HttpResponse, SourceError>>>,
        seen_bodies: Mutex<Vec<String>>,
    }

    impl MockHttp {
        fn new(posts: Vec<Result<HttpResponse, SourceError>>) -> Self {
            Self {
                posts: Mutex::new(VecDeque::from(posts)),
                seen_bodies: Mutex::new(Vec::new()),
            }
        }
    }

    impl HttpTransport for MockHttp {
        fn post_json(
            &self,
            _url: &str,
            _headers: &[(&str, &str)],
            body: &str,
        ) -> Result<HttpResponse, SourceError> {
            self.seen_bodies.lock().unwrap().push(body.to_owned());
            self.posts
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or_else(|| Err(SourceError::Http("empty".into())))
        }

        fn get_bytes(
            &self,
            _url: &str,
            _headers: &[(&str, &str)],
        ) -> Result<HttpBytesResponse, SourceError> {
            Err(SourceError::Http("unused".into()))
        }
    }

    #[test]
    fn md5_matches_rfc1321_vectors() {
        assert_eq!(md5_hex(b""), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(md5_hex(b"a"), "0cc175b9c0f1b6a831c399e269772661");
        assert_eq!(md5_hex(b"abc"), "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(
            md5_hex(b"message digest"),
            "f96b697d7cb7938d525a2f31aaf161d0"
        );
        assert_eq!(
            md5_hex(b"abcdefghijklmnopqrstuvwxyz"),
            "c3fcd3d76192e4007dfb496cca67e13b"
        );
    }

    #[test]
    fn sign_params_sorts_excludes_format_and_hashes() {
        let sig = sign_params(
            &[
                ("method", "auth.getToken"),
                ("api_key", "mykey"),
                ("format", "json"),
            ],
            "mysecret",
        );
        assert_eq!(
            sig,
            md5_hex(b"api_keymykeymethodauth.getTokenmysecret")
        );
    }

    #[test]
    fn now_playing_and_scrobble_build_signed_form_and_handle_revoked_error_9() {
        let creds = AppCredentials {
            api_key: "key123".to_owned(),
            api_secret: "sec456".to_owned(),
        };
        let play = Scrobble {
            artist: "TWICE".to_owned(),
            track: "What is Love?".to_owned(),
            album: Some("What is Love?".to_owned()),
            timestamp: 1_700_000_000,
            duration: Some(208),
        };
        let mock = MockHttp::new(vec![
            Ok(HttpResponse {
                status: 200,
                body: r#"{"nowplaying":{}}"#.to_owned(),
            }),
            Ok(HttpResponse {
                status: 403,
                body: r#"{"error":9,"message":"Invalid session key"}"#.to_owned(),
            }),
        ]);

        send_scrobble_with(&mock, &creds, "sess789", &play, true).expect("now playing ok");
        let err = send_scrobble_with(&mock, &creds, "sess789", &play, false)
            .expect_err("error 9 should return Err");
        assert!(err.contains("Last.fm 9"));
        assert!(take_revoked());
        assert!(!take_revoked());

        let bodies = mock.seen_bodies.lock().unwrap();
        assert_eq!(bodies.len(), 2);
        assert!(bodies[0].contains("method=track.updateNowPlaying"));
        assert!(!bodies[0].contains("timestamp="));
        assert!(bodies[1].contains("method=track.scrobble"));
        assert!(bodies[1].contains("timestamp=1700000000"));
        assert!(bodies[1].contains("api_sig="));
    }
}
