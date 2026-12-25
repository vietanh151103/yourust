//! Spotify Web API access using Authorization Code with PKCE and a loopback callback.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use url::Url;
use yourust_platform::SessionStore;
use yourust_source::http::{HttpTransport, WinHttpTransport};

use super::spotify::{Entry, Source, Track};

pub const REDIRECT_REGISTRATION: &str = "http://127.0.0.1:8000/spotify/callback";
const CALLBACK_PATH: &str = "/spotify/callback";
const TOKEN_URL: &str = "https://accounts.spotify.com/api/token";
const SCOPES: &str = "playlist-read-private user-library-read";
const PAGE_SIZE: usize = 50;

#[derive(Serialize, Deserialize)]
struct Saved {
    client_id: String,
    refresh_token: String,
}

struct Access {
    token: String,
    expires: Instant,
}

#[derive(Deserialize)]
struct Token {
    access_token: String,
    expires_in: u64,
    refresh_token: Option<String>,
}

#[derive(Default)]
struct Auth {
    saved: Option<Saved>,
    access: Option<Access>,
}

pub struct Client {
    store: SessionStore,
    transport: Box<dyn HttpTransport>,
    auth: Mutex<Auth>,
    limited: AtomicBool,
}

#[derive(Debug, Deserialize)]
pub struct Profile {
    pub id: String,
    pub display_name: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum AccessDenied {
    UserNotRegistered,
    MissingScope,
    Unspecified,
}

impl AccessDenied {
    fn from_response(bytes: &[u8]) -> Self {
        // Match known Spotify errors without showing the raw response in the UI.
        let message = String::from_utf8_lossy(&bytes[..bytes.len().min(8192)]).to_ascii_lowercase();
        if message.contains("user may not be registered")
            || message.contains("user is not registered")
        {
            Self::UserNotRegistered
        } else if message.contains("insufficient client scope")
            || message.contains("insufficient_scope")
        {
            Self::MissingScope
        } else {
            Self::Unspecified
        }
    }
}

impl std::fmt::Display for AccessDenied {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::UserNotRegistered => crate::tr!("transfer-spotify-403-user"),
            Self::MissingScope => crate::tr!("transfer-spotify-403-scope"),
            Self::Unspecified => crate::tr!("transfer-spotify-403-check-app"),
        })
    }
}

impl std::error::Error for AccessDenied {}

impl Client {
    pub fn new(data_dir: &Path) -> Self {
        Self {
            store: SessionStore::spotify(data_dir),
            transport: Box::new(WinHttpTransport::default()),
            auth: Mutex::new(Auth::default()),
            limited: AtomicBool::new(false),
        }
    }

    pub fn restore(&self) -> Result<bool> {
        let mut auth = self.auth.lock().unwrap_or_else(|err| err.into_inner());
        if auth.saved.is_none()
            && let Some((value, _)) = self.store.load_secret()?
        {
            auth.saved = Some(serde_json::from_str(&value).context("Invalid Spotify session")?);
        }
        Ok(auth.saved.is_some())
    }

    pub fn disconnect(&self) -> Result<()> {
        *self.auth.lock().unwrap_or_else(|err| err.into_inner()) = Auth::default();
        self.store.clear_session()?;
        Ok(())
    }

    pub fn sign_in(&self, client_id: &str) -> Result<()> {
        let client_id = client_id.trim();
        ensure!(
            client_id.len() == 32 && client_id.bytes().all(|byte| byte.is_ascii_hexdigit()),
            "{}",
            crate::tr!("transfer-spotify-invalid-client-id")
        );
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .context("Could not open the local Spotify callback")?;
        listener.set_nonblocking(true)?;
        let redirect = format!(
            "http://127.0.0.1:{}{CALLBACK_PATH}",
            listener.local_addr()?.port()
        );
        let (verifier, digest, state) = yourust_platform::credentials::pkce_material()?;
        let challenge = crate::jam::base64_encode(&digest)
            .replace('+', "-")
            .replace('/', "_")
            .trim_end_matches('=')
            .to_owned();
        let url = Url::parse_with_params(
            "https://accounts.spotify.com/authorize",
            [
                ("client_id", client_id),
                ("response_type", "code"),
                ("redirect_uri", &redirect),
                ("scope", SCOPES),
                ("state", &state),
                ("code_challenge_method", "S256"),
                ("code_challenge", &challenge),
            ],
        )?;
        crate::open::url(url.as_str()).context("Could not open the system browser")?;
        let code = wait_for_code(listener, &state)?;
        let token = self.token_request(&[
            ("grant_type", "authorization_code"),
            ("client_id", client_id),
            ("code", &code),
            ("redirect_uri", &redirect),
            ("code_verifier", &verifier),
        ])?;
        let refresh_token = token
            .refresh_token
            .clone()
            .context("Spotify did not return a refresh token")?;
        let saved = Saved {
            client_id: client_id.to_owned(),
            refresh_token,
        };
        self.store.save_secret(&serde_json::to_string(&saved)?)?;
        *self.auth.lock().unwrap_or_else(|err| err.into_inner()) = Auth {
            saved: Some(saved),
            access: Some(access(token)),
        };
        Ok(())
    }

    fn token_request(&self, fields: &[(&str, &str)]) -> Result<Token> {
        self.check_limit()?;
        let mut body = url::form_urlencoded::Serializer::new(String::new());
        body.extend_pairs(fields.iter().copied());
        // The transport accepts an explicit content type for UTF-8 POST bodies.
        let response = self.transport.post_json(
            TOKEN_URL,
            &[("Content-Type", "application/x-www-form-urlencoded")],
            &body.finish(),
        )?;
        self.check_status(response.status)
            .with_context(|| crate::tr!("transfer-spotify-step-token"))?;
        serde_json::from_str(&response.body).context("Invalid Spotify token response")
    }

    fn access_token(&self) -> Result<String> {
        let mut auth = self.auth.lock().unwrap_or_else(|err| err.into_inner());
        if let Some(access) = &auth.access
            && access.expires > Instant::now()
        {
            return Ok(access.token.clone());
        }
        let saved = auth
            .saved
            .as_mut()
            .with_context(|| crate::tr!("transfer-spotify-sign-in-desc"))?;
        let token = self.token_request(&[
            ("grant_type", "refresh_token"),
            ("client_id", &saved.client_id),
            ("refresh_token", &saved.refresh_token),
        ])?;
        if let Some(refresh) = &token.refresh_token {
            saved.refresh_token = refresh.clone();
            self.store.save_secret(&serde_json::to_string(saved)?)?;
        }
        let next = access(token);
        let value = next.token.clone();
        auth.access = Some(next);
        Ok(value)
    }

    fn check_limit(&self) -> Result<()> {
        ensure!(
            !self.limited.load(Ordering::Relaxed),
            "Spotify HTTP 429. Requests for this session are paused."
        );
        Ok(())
    }

    fn check_status(&self, status: u16) -> Result<()> {
        match status {
            200..=299 => Ok(()),
            429 => {
                self.limited.store(true, Ordering::Relaxed);
                self.check_limit()
            }
            _ => bail!("Spotify HTTP {status}"),
        }
    }

    fn get(&self, path: &str) -> Result<Value> {
        self.check_limit()?;
        let token = self.access_token()?;
        let bearer = format!("Bearer {token}");
        let response = self.transport.get_bytes(
            &format!("https://api.spotify.com/v1{path}"),
            &[("Authorization", &bearer)],
        )?;
        if response.status == 403 {
            return Err(AccessDenied::from_response(&response.bytes).into());
        }
        self.check_status(response.status)?;
        serde_json::from_slice(&response.bytes).context("Invalid Spotify API response")
    }

    pub fn profile(&self) -> Result<Profile> {
        serde_json::from_value(self.get("/me")?).context("Invalid Spotify profile")
    }

    pub fn entry(&self, source: &Source, owner: &str) -> Result<Entry> {
        match source {
            Source::Liked => {
                let page = self.get("/me/tracks?limit=1")?;
                Ok(liked_entry(
                    page["total"].as_u64().map(|total| total as usize),
                ))
            }
            Source::Playlist(id) => {
                owner_entry(source, &self.get(&format!("/playlists/{id}"))?, owner)
            }
        }
    }

    pub fn library(&self, owner: &str) -> Result<Vec<Entry>> {
        let mut entries = vec![liked_entry(None)];
        self.pages("/me/playlists", |page| {
            for value in items(page)? {
                if let Some(id) = value["id"]
                    .as_str()
                    .filter(|id| super::spotify::valid_id(id))
                    && let Ok(entry) = owner_entry(&Source::Playlist(id.to_owned()), value, owner)
                {
                    entries.push(entry);
                }
            }
            Ok(())
        })?;
        Ok(entries)
    }

    pub fn tracks(
        &self,
        source: &Source,
        owner: &str,
        mut tick: impl FnMut(usize, usize) -> Result<()>,
    ) -> Result<(String, Vec<Track>, usize)> {
        let entry = self.entry(source, owner)?;
        let path = match source {
            Source::Liked => "/me/tracks".to_owned(),
            Source::Playlist(id) => format!("/playlists/{id}/items"),
        };
        let mut tracks = Vec::new();
        let mut skipped = 0;
        self.pages(&path, |page| {
            tick(tracks.len() + skipped, entry.count.unwrap_or(0))?;
            for item in items(page)? {
                if let Some(track) = read_track(item) {
                    tracks.push(track);
                } else {
                    skipped += 1;
                }
            }
            tick(tracks.len() + skipped, entry.count.unwrap_or(0))
        })?;
        Ok((entry.name, tracks, skipped))
    }

    fn pages(&self, path: &str, mut consume: impl FnMut(&Value) -> Result<()>) -> Result<()> {
        let mut offset = 0;
        loop {
            // Follow offsets on the original endpoint. A response cannot redirect the bearer token.
            let page = self.get(&format!("{path}?limit={PAGE_SIZE}&offset={offset}"))?;
            consume(&page)?;
            if page.get("next").is_none_or(Value::is_null) {
                return Ok(());
            }
            let count = items(&page)?.len();
            ensure!(
                count > 0 && offset + count <= 100_000,
                "Invalid Spotify pagination"
            );
            offset += count;
        }
    }
}

fn access(token: Token) -> Access {
    Access {
        token: token.access_token,
        expires: Instant::now()
            + Duration::from_secs(token.expires_in.saturating_sub(30).min(86_400)),
    }
}

fn items(page: &Value) -> Result<&[Value]> {
    page["items"]
        .as_array()
        .map(Vec::as_slice)
        .context("Spotify response has no items")
}

fn liked_entry(count: Option<usize>) -> Entry {
    Entry {
        source: Source::Liked,
        name: crate::tr!("nav-liked-songs").to_owned(),
        owner: "Spotify".to_owned(),
        count,
        art: None,
    }
}

fn owner_entry(source: &Source, json: &Value, owner: &str) -> Result<Entry> {
    ensure!(
        json["owner"]["id"].as_str() == Some(owner),
        "{}",
        crate::tr!("transfer-spotify-own-playlists")
    );
    let name = json["name"]
        .as_str()
        .context("Spotify playlist has no name")?;
    Ok(Entry {
        source: source.clone(),
        name: name.to_owned(),
        owner: json["owner"]["display_name"]
            .as_str()
            .unwrap_or("Spotify")
            .to_owned(),
        count: json["items"]["total"]
            .as_u64()
            .or_else(|| json["tracks"]["total"].as_u64())
            .map(|total| total as usize),
        art: None,
    })
}

fn read_track(item: &Value) -> Option<Track> {
    let track = item
        .get("item")
        .filter(|x| !x.is_null())
        .or_else(|| item.get("track"))?;
    if track["type"].as_str().is_some_and(|kind| kind != "track") {
        return None;
    }
    Some(Track {
        name: track["name"].as_str()?.to_owned(),
        artists: track["artists"]
            .as_array()?
            .iter()
            .filter_map(|artist| artist["name"].as_str().map(str::to_owned))
            .collect(),
        local: item["is_local"].as_bool().unwrap_or(false)
            || track["is_local"].as_bool().unwrap_or(false),
        art: None,
        duration: track["duration_ms"]
            .as_u64()
            .and_then(|ms| u32::try_from(ms / 1000).ok()),
        uri: track["uri"].as_str().map(str::to_owned),
    })
}

fn wait_for_code(listener: TcpListener, state: &str) -> Result<String> {
    let deadline = Instant::now() + Duration::from_secs(180);
    while Instant::now() < deadline {
        match listener.accept() {
            Ok((mut socket, _)) => {
                if let Some(result) = receive_callback(&mut socket, state) {
                    return result;
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(err) => return Err(err.into()),
        }
    }
    bail!("{}", crate::tr!("transfer-spotify-timeout"))
}

fn receive_callback(socket: &mut TcpStream, state: &str) -> Option<Result<String>> {
    socket.set_read_timeout(Some(Duration::from_secs(1))).ok()?;
    socket
        .set_write_timeout(Some(Duration::from_secs(1)))
        .ok()?;
    let mut line = String::new();
    BufReader::new(&mut *socket)
        .take(8192)
        .read_line(&mut line)
        .ok()?;
    let result = callback(&line, state);
    let (status, message) = match &result {
        Some(Ok(_)) => ("200 OK", crate::tr!("transfer-spotify-callback-received")),
        _ => (
            "400 Bad Request",
            crate::tr!("transfer-spotify-callback-denied"),
        ),
    };
    let _ = write!(
        socket,
        "HTTP/1.1 {status}\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{message}",
        message.len()
    );
    result
}

fn callback(line: &str, expected: &str) -> Option<Result<String>> {
    let (method, rest) = line.split_once(' ')?;
    let (request, _) = rest.split_once(' ')?;
    if method != "GET" || !request.starts_with("/spotify/callback?") {
        return None;
    }
    let parsed = Url::parse(&format!("http://127.0.0.1{request}")).ok()?;
    let field = |name| {
        parsed
            .query_pairs()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.into_owned())
    };
    if field("state").as_deref() != Some(expected) {
        return None;
    }
    Some(
        field("code")
            .filter(|s| !s.is_empty())
            .context("Spotify authorization was cancelled or denied"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use yourust_source::SourceError;
    use yourust_source::http::{HttpBytesResponse, HttpResponse};

    struct Mock(Mutex<VecDeque<(&'static str, u16, Value)>>);

    impl HttpTransport for Mock {
        fn post_json(
            &self,
            _: &str,
            _: &[(&str, &str)],
            _: &str,
        ) -> std::result::Result<HttpResponse, SourceError> {
            panic!("unexpected token request")
        }

        fn get_bytes(
            &self,
            url: &str,
            headers: &[(&str, &str)],
        ) -> std::result::Result<HttpBytesResponse, SourceError> {
            let (expected, status, body) = self
                .0
                .lock()
                .unwrap()
                .pop_front()
                .expect("unexpected Spotify request");
            assert_eq!(url, format!("https://api.spotify.com/v1{expected}"));
            assert_eq!(headers, [("Authorization", "Bearer test-token")]);
            Ok(HttpBytesResponse {
                status,
                bytes: match body {
                    Value::String(text) => text.into_bytes(),
                    value => serde_json::to_vec(&value).unwrap(),
                },
            })
        }
    }

    #[test]
    fn checking_access_again_can_reuse_the_session_after_an_allowlist_error() {
        let mut client = Client::new(Path::new("unused-test-dir"));
        client.transport = Box::new(Mock(Mutex::new(VecDeque::from([
            (
                "/me",
                403,
                serde_json::json!(
                    "Check settings on https://developer.spotify.com/dashboard, the user may not be registered."
                ),
            ),
            ("/me", 200, serde_json::json!({"id":"user"})),
        ]))));
        client.auth.lock().unwrap().access = Some(Access {
            token: "test-token".into(),
            expires: Instant::now() + Duration::from_secs(60),
        });
        let error = client.profile().unwrap_err();
        assert_eq!(
            error.downcast_ref::<AccessDenied>(),
            Some(&AccessDenied::UserNotRegistered)
        );
        assert_eq!(client.profile().unwrap().id, "user");
    }

    #[test]
    fn spotify_forbidden_errors_show_known_causes_without_echoing_response_body() {
        assert_eq!(
            AccessDenied::from_response(br#"{"error":{"message":"Insufficient client scope"}}"#),
            AccessDenied::MissingScope,
        );
        let error = AccessDenied::from_response(b"unrecognized response containing private data");
        assert_eq!(error, AccessDenied::Unspecified);
        assert!(!error.to_string().contains("private data"));
    }

    #[test]
    fn playlist_pages_keep_bearer_on_spotify_and_only_return_owned_lists() {
        let own =
            serde_json::json!({"id":"3cEYpjA9oz9GiPac4AsH4n", "name":"Own", "owner":{"id":"user"}});
        let other = serde_json::json!({"id":"37i9dQZEVXbMDoHDwVN2tF", "name":"Other", "owner":{"id":"other-user"}});
        let mut client = Client::new(Path::new("unused-test-dir"));
        client.transport = Box::new(Mock(Mutex::new(VecDeque::from([
            (
                "/me/playlists?limit=50&offset=0",
                200,
                serde_json::json!({"items":[own], "next":"https://example.invalid"}),
            ),
            (
                "/me/playlists?limit=50&offset=1",
                200,
                serde_json::json!({"items":[other], "next":null}),
            ),
            ("/me", 429, Value::Null),
        ]))));
        client.auth.lock().unwrap().access = Some(Access {
            token: "test-token".into(),
            expires: Instant::now() + Duration::from_secs(60),
        });
        let library = client.library("user").unwrap();
        assert_eq!(library.len(), 2);
        assert_eq!(library[0].source, Source::Liked);
        assert_eq!(library[1].name, "Own");
        assert!(client.profile().unwrap_err().to_string().contains("429"));
        assert!(client.profile().unwrap_err().to_string().contains("429"));
    }

    #[test]
    fn oauth_callback_requires_exact_state_and_path() {
        let accepted = "GET /spotify/callback?code=sample&state=expected HTTP/1.1\r\n";
        assert_eq!(callback(accepted, "expected").unwrap().unwrap(), "sample");
        assert!(callback(accepted, "other").is_none());
        assert!(callback("GET /other?code=sample&state=expected HTTP/1.1", "expected").is_none());
    }

    #[test]
    fn playlist_tracks_accept_current_and_legacy_item_fields() {
        let track = serde_json::json!({"type":"track","name":"Example","artists":[{"name":"Band"}],"duration_ms":200000});
        for key in ["item", "track"] {
            let value = serde_json::json!({key:track});
            assert_eq!(read_track(&value).unwrap().duration, Some(200));
        }
        assert!(read_track(&serde_json::json!({"item":{"type":"episode"}})).is_none());
    }
}
