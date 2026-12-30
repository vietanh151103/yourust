//! Listen together ("Jam"): WebSocket client over native Windows WinHTTP plus an
//! embedded RFC 6455 LAN/VPN relay (`LocalRelay`) for zero-setup rooms.

use std::collections::HashMap;
use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crossbeam_channel::{Receiver, Sender, unbounded};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::model::Track;

pub const ALPHABET: &str = "ABCDEFGHJKMNPQRSTUVWXYZ23456789";
pub const CODE_LEN: usize = 6;
pub const DEFAULT_LAN_PORT: u16 = 39_472;
const MAX_ROOM_MEMBERS: usize = 32;
const MAX_WS_MESSAGE_BYTES: usize = 2 * 1024 * 1024;
const WS_GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
const RECONNECT_BACKOFF_MS: [u64; 3] = [1_000, 2_000, 4_000];
const PING_EVERY: Duration = Duration::from_secs(25);

const DEFAULT_INTERNET_RELAY: &str = include_str!("../../../relay/default-url.txt");

/// A listener's custom relay takes precedence over the shipped Internet relay.
pub fn internet_relay(custom: &str) -> Option<String> {
    if !custom.trim().is_empty() {
        return Some(custom.trim().to_owned());
    }
    let runtime = std::env::var("YOURUST_JAM_RELAY").unwrap_or_default();
    let effective = if runtime.trim().is_empty() {
        DEFAULT_INTERNET_RELAY.trim()
    } else {
        runtime.trim()
    };
    (!effective.is_empty()).then(|| effective.to_owned())
}

fn splitmix64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

fn entropy_seed() -> u64 {
    static SEQ: AtomicU64 = AtomicU64::new(1);
    let mut hasher = RandomState::new().build_hasher();
    hasher.write_u64(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0),
    );
    hasher.write_u64(SEQ.fetch_add(1, Ordering::Relaxed));
    hasher.write_u32(std::process::id());
    hasher.finish()
}

pub fn new_code() -> String {
    let bytes = ALPHABET.as_bytes();
    let mut seed = entropy_seed();
    let mut out = String::with_capacity(CODE_LEN);
    for _ in 0..CODE_LEN {
        let idx = (splitmix64(&mut seed) as usize) % bytes.len();
        out.push(bytes[idx] as char);
    }
    out
}

fn new_client_id() -> String {
    let mut seed = entropy_seed();
    format!("m-{:016x}", splitmix64(&mut seed))
}

pub fn share_link_with_relay(code: &str, endpoint: Option<&str>) -> String {
    match endpoint.map(str::trim).filter(|s| !s.is_empty()) {
        Some(ep) => format!("yourust://jam/{code}?r={}", percent_encode_query(ep)),
        None => format!("yourust://jam/{code}"),
    }
}

fn discord_invite_page() -> Option<&'static str> {
    static PAGE: OnceLock<Option<String>> = OnceLock::new();
    PAGE.get_or_init(|| {
        let relay = url::Url::parse(DEFAULT_INTERNET_RELAY.trim()).ok()?;
        if !matches!(relay.scheme(), "wss" | "https") || relay.host().is_none() {
            return None;
        }
        let origin = relay.origin().ascii_serialization();
        let (_, authority) = origin.split_once("://")?;
        Some(format!("https://{authority}/join"))
    })
    .as_deref()
}

/// Rich Presence buttons take web URLs. The fragment keeps the invite out of relay HTTP requests.
pub fn discord_invite_link(code: &str, endpoint: Option<&str>) -> Option<String> {
    let page = discord_invite_page()?;
    let target = share_link_with_relay(&normalize_code(code)?, endpoint);
    let link = format!("{page}#{target}");
    (link.len() <= 512).then_some(link)
}

fn percent_encode_query(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn percent_decode_query(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(if bytes[i] == b'+' { b' ' } else { bytes[i] });
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

pub fn normalize_code(code: &str) -> Option<String> {
    let c: String = code
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .collect::<String>()
        .to_ascii_uppercase();
    let key = if c.len() == CODE_LEN + 2 {
        c.strip_prefix("JM")?
    } else {
        &c
    };
    (key.len() == CODE_LEN && key.chars().all(|ch| ALPHABET.contains(ch))).then(|| key.to_owned())
}

pub fn is_video_id(id: &str) -> bool {
    id.len() == 11
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedEndpoint {
    pub secure: bool,
    pub host: String,
    pub port: u16,
    pub path: String,
}

impl ParsedEndpoint {
    pub fn to_ws_url(&self) -> String {
        let scheme = if self.secure { "wss" } else { "ws" };
        let default_port = if self.secure { 443 } else { 80 };
        let host = if self.host.contains(':') && !self.host.starts_with('[') {
            format!("[{}]", self.host)
        } else {
            self.host.clone()
        };
        if self.port == default_port {
            format!("{scheme}://{host}{}", self.path)
        } else {
            format!("{scheme}://{host}:{}{}", self.port, self.path)
        }
    }

    pub fn is_local(&self) -> bool {
        let h = self.host.trim_matches(['[', ']']).to_ascii_lowercase();
        h == "localhost"
            || h == "::1"
            || h.starts_with("127.")
            || h.starts_with("10.")
            || h.starts_with("192.168.")
            || h.strip_prefix("172.")
                .and_then(|r| r.split('.').next())
                .and_then(|o| o.parse::<u8>().ok())
                .is_some_and(|o| (16..=31).contains(&o))
    }
}

pub fn parse_endpoint(raw: &str) -> Result<ParsedEndpoint, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("empty relay endpoint".to_owned());
    }
    let (secure, rest) = if let Some(r) = trimmed.strip_prefix("wss://") {
        (true, r)
    } else if let Some(r) = trimmed.strip_prefix("https://") {
        (true, r)
    } else if let Some(r) = trimmed.strip_prefix("ws://") {
        (false, r)
    } else if let Some(r) = trimmed.strip_prefix("http://") {
        (false, r)
    } else {
        let authority = trimmed.split('/').next().unwrap_or(trimmed);
        let has_port = if authority.starts_with('[') {
            authority.contains("]:")
        } else {
            authority.contains(':')
        };
        let is_ip_or_local = authority.starts_with("localhost")
            || authority.starts_with("127.")
            || authority.starts_with("10.")
            || authority.starts_with("192.168.")
            || authority.starts_with('[');
        (!has_port && !is_ip_or_local, trimmed)
    };

    let (authority, path_raw) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/jam"),
    };
    let authority = authority.trim();
    if authority.is_empty() {
        return Err("missing host in relay endpoint".to_owned());
    }

    let (host, port_opt) = if let Some(after_open) = authority.strip_prefix('[') {
        let close = after_open
            .find(']')
            .ok_or_else(|| "unclosed IPv6 bracket in relay endpoint".to_owned())?;
        let host = after_open[..close].to_owned();
        let tail = &after_open[close + 1..];
        let port = if let Some(p) = tail.strip_prefix(':') {
            Some(
                p.parse::<u16>()
                    .map_err(|_| "invalid port in relay endpoint".to_owned())?,
            )
        } else if tail.is_empty() {
            None
        } else {
            return Err("invalid IPv6 host in relay endpoint".to_owned());
        };
        (host, port)
    } else if let Some((h, p)) = authority.rsplit_once(':') {
        let port = p
            .parse::<u16>()
            .map_err(|_| "invalid port in relay endpoint".to_owned())?;
        (h.to_owned(), Some(port))
    } else {
        (authority.to_owned(), None)
    };

    if host.trim().is_empty() {
        return Err("missing host in relay endpoint".to_owned());
    }
    let port = port_opt.unwrap_or(if secure { 443 } else { 80 });
    let path = if path_raw.is_empty() || path_raw == "/" {
        "/jam".to_owned()
    } else if path_raw.starts_with('/') {
        path_raw.to_owned()
    } else {
        format!("/{path_raw}")
    };

    Ok(ParsedEndpoint {
        secure,
        host,
        port,
        path,
    })
}

/// Parses a plain 6-char code, `IP:PORT#CODE`, `ws(s)://...#CODE`, or `yourust://jam/CODE?r=...`.
pub fn parse_join_input(raw: &str) -> Option<(String, Option<String>)> {
    let text = raw.trim();
    if text.is_empty() {
        return None;
    }

    let text = discord_invite_page()
        .and_then(|page| text.strip_prefix(page)?.strip_prefix('#'))
        .unwrap_or(text);
    if let Some(rest) = text
        .strip_prefix("yourust://jam/")
        .or_else(|| text.strip_prefix("ytm-rs://jam/"))
        .or_else(|| text.strip_prefix("https://grapedjuice.github.io/ytm-rs/jam/?c="))
    {
        let (code_part, query) = rest.split_once('?').unwrap_or((rest, ""));
        let code = normalize_code(code_part.trim_end_matches('/'))?;
        let relay = query.split('&').find_map(|kv| {
            let (k, v) = kv.split_once('=')?;
            (k == "r" || k == "relay")
                .then(|| percent_decode_query(v))
                .filter(|s| !s.trim().is_empty())
        });
        return Some((code, relay));
    }

    if let Some((ep, code_part)) = text.rsplit_once('#')
        && let Some(code) = normalize_code(code_part)
        && parse_endpoint(ep).is_ok()
    {
        return Some((code, Some(ep.trim().to_owned())));
    }

    if let Some((ep, code_part)) = text.rsplit_once('/')
        && !ep.ends_with('/')
        && let Some(code) = normalize_code(code_part)
        && (ep.contains(':') || ep.contains('.'))
        && parse_endpoint(ep).is_ok()
    {
        return Some((code, Some(ep.trim().to_owned())));
    }

    normalize_code(text).map(|code| (code, None))
}

/// Detects the active outbound IPv4 address for LAN/VPN display without sending any packets.
pub fn detect_lan_ipv4() -> String {
    UdpSocket::bind("0.0.0.0:0")
        .and_then(|s| {
            s.connect("1.1.1.1:80")?;
            s.local_addr()
        })
        .ok()
        .map(|addr| addr.ip().to_string())
        .filter(|ip| ip != "0.0.0.0")
        .unwrap_or_else(|| "127.0.0.1".to_owned())
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Member {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct QueueEntry {
    pub id: String,
    pub owner: String,
    pub by: Option<String>,
}

impl QueueEntry {
    pub fn new(owner: String, by: Option<String>) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(1);
        Self {
            id: format!("q-{}", SEQ.fetch_add(1, Ordering::Relaxed)),
            owner,
            by,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RoomState {
    pub queue: Vec<Track>,
    pub index: usize,
    #[serde(default)]
    pub by: HashMap<String, String>,
    #[serde(default)]
    pub owner: HashMap<String, String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub entries: Vec<Option<QueueEntry>>,
    pub vid: String,
    pub pos: u64,
    pub playing: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Tick {
    pub vid: String,
    pub pos: u64,
    pub playing: bool,
}

impl Tick {
    pub fn position_at(&self, at: Instant) -> Duration {
        let pos = Duration::from_millis(self.pos);
        if self.playing {
            pos + at.elapsed()
        } else {
            pos
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "k", rename_all = "lowercase")]
pub enum Cmd {
    Add { track: Track },
    Next { track: Track },
    Toggle,
    Skip,
    Prev,
    Seek { pos: u64 },
    Jump { index: usize },
}

impl Cmd {
    pub fn is_control(&self) -> bool {
        !matches!(self, Cmd::Add { .. } | Cmd::Next { .. })
    }
}

#[derive(Debug)]
pub enum Event {
    Welcome {
        you: String,
        host: String,
        control: bool,
        queue: bool,
        members: Vec<Member>,
    },
    Members {
        host: String,
        members: Vec<Member>,
    },
    Control {
        on: bool,
        queue: bool,
    },
    State(RoomState, Instant),
    Tick(Tick, Instant),
    Req {
        from: String,
        name: String,
        cmd: Cmd,
    },
    Notice(String),
    Reconnecting,
    Closed(String),
}

fn map_error_code(code: &str) -> String {
    match code {
        "not_found" => crate::tr!("jam-not-found").to_owned(),
        "code_taken" => crate::tr!("jam-code-taken").to_owned(),
        "full" => crate::tr!("jam-full").to_owned(),
        "slow_down" => crate::tr!("jam-slow-down").to_owned(),
        "host_ended" => crate::tr!("jam-host-ended").to_owned(),
        "host_only_playback" => crate::tr!("jam-host-only-playback").to_owned(),
        "adding_off" => crate::tr!("jam-adding-off").to_owned(),
        "connection_lost" => crate::tr!("jam-connection-lost").to_owned(),
        other => other.to_owned(),
    }
}

fn parse_server_message(text: &str, at: Instant) -> Option<Result<Event, (String, bool)>> {
    let mut v: Value = serde_json::from_str(text).ok()?;
    let ty = v.get("t")?.as_str()?.to_owned();
    match ty.as_str() {
        "welcome" => {
            let you = v.get("you")?.as_str()?.to_owned();
            let host = v.get("host")?.as_str()?.to_owned();
            let control = v.get("control").and_then(Value::as_bool).unwrap_or(false);
            let queue = v.get("queue").and_then(Value::as_bool).unwrap_or(true);
            let members: Vec<Member> = v
                .get_mut("members")
                .map(Value::take)
                .and_then(|m| serde_json::from_value(m).ok())
                .unwrap_or_default();
            Some(Ok(Event::Welcome {
                you,
                host,
                control,
                queue,
                members,
            }))
        }
        "members" => {
            let host = v.get("host")?.as_str()?.to_owned();
            let members: Vec<Member> = v
                .get_mut("members")
                .map(Value::take)
                .and_then(|m| serde_json::from_value(m).ok())
                .unwrap_or_default();
            Some(Ok(Event::Members { host, members }))
        }
        "control" => Some(Ok(Event::Control {
            on: v.get("on").and_then(Value::as_bool).unwrap_or(false),
            queue: v.get("queue").and_then(Value::as_bool).unwrap_or(true),
        })),
        "state" => {
            let state: RoomState = serde_json::from_value(v).ok()?;
            Some(Ok(Event::State(state, at)))
        }
        "tick" => {
            let tick: Tick = serde_json::from_value(v).ok()?;
            Some(Ok(Event::Tick(tick, at)))
        }
        "req" => {
            let from = v.get("from")?.as_str()?.to_owned();
            let name = v.get("name")?.as_str()?.to_owned();
            let cmd: Cmd = serde_json::from_value(v.get_mut("cmd")?.take()).ok()?;
            Some(Ok(Event::Req { from, name, cmd }))
        }
        "notice" => {
            let msg = v
                .get("msg")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            (!msg.is_empty()).then_some(Ok(Event::Notice(msg)))
        }
        "err" => {
            let code = v
                .get("code")
                .and_then(Value::as_str)
                .unwrap_or("connection_lost");
            let fatal = v.get("fatal").and_then(Value::as_bool).unwrap_or(true);
            let msg = v
                .get("msg")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| map_error_code(code));
            Some(Err((msg, fatal)))
        }
        "pong" => None,
        _ => None,
    }
}

// ------------------------------------------------------------ SHA-1 & Base64 (RFC 6455 handshake)

fn sha1(data: &[u8]) -> [u8; 20] {
    let mut h0: u32 = 0x6745_2301;
    let mut h1: u32 = 0xefcd_ab89;
    let mut h2: u32 = 0x98ba_dcfe;
    let mut h3: u32 = 0x1032_5476;
    let mut h4: u32 = 0xc3d2_e1f0;

    let mut msg = data.to_vec();
    let bit_len = (data.len() as u64) * 8;
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    let mut w = [0u32; 80];
    for chunk in msg.chunks_exact(64) {
        for (i, word) in chunk.chunks_exact(4).enumerate() {
            w[i] = u32::from_be_bytes([word[0], word[1], word[2], word[3]]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let (mut a, mut b, mut c, mut d, mut e) = (h0, h1, h2, h3, h4);
        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5a82_7999u32),
                20..=39 => (b ^ c ^ d, 0x6ed9_eba1u32),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8f1b_bcdcu32),
                _ => (b ^ c ^ d, 0xca62_c1d6u32),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        h0 = h0.wrapping_add(a);
        h1 = h1.wrapping_add(b);
        h2 = h2.wrapping_add(c);
        h3 = h3.wrapping_add(d);
        h4 = h4.wrapping_add(e);
    }

    let mut out = [0u8; 20];
    out[0..4].copy_from_slice(&h0.to_be_bytes());
    out[4..8].copy_from_slice(&h1.to_be_bytes());
    out[8..12].copy_from_slice(&h2.to_be_bytes());
    out[12..16].copy_from_slice(&h3.to_be_bytes());
    out[16..20].copy_from_slice(&h4.to_be_bytes());
    out
}

pub(crate) fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = if chunk.len() > 1 {
            u32::from(chunk[1])
        } else {
            0
        };
        let b2 = if chunk.len() > 2 {
            u32::from(chunk[2])
        } else {
            0
        };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((n >> 6) & 63) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(n & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}

fn ws_accept_key(client_key: &str) -> String {
    let combined = format!("{}{WS_GUID}", client_key.trim());
    base64_encode(&sha1(combined.as_bytes()))
}

// ------------------------------------------------------------ Embedded LAN / VPN WebSocket Relay

fn write_ws_frame(stream: &mut TcpStream, opcode: u8, payload: &[u8]) -> std::io::Result<()> {
    let mut header = Vec::with_capacity(10);
    header.push(0x80 | (opcode & 0x0f));
    let len = payload.len();
    if len < 126 {
        header.push(len as u8);
    } else if len <= u16::MAX as usize {
        header.push(126);
        header.extend_from_slice(&(len as u16).to_be_bytes());
    } else {
        header.push(127);
        header.extend_from_slice(&(len as u64).to_be_bytes());
    }
    stream.write_all(&header)?;
    if !payload.is_empty() {
        stream.write_all(payload)?;
    }
    stream.flush()
}

fn read_ws_frame(stream: &mut TcpStream) -> std::io::Result<(u8, Vec<u8>)> {
    let mut b = [0u8; 2];
    stream.read_exact(&mut b)?;
    let opcode = b[0] & 0x0f;
    let masked = (b[1] & 0x80) != 0;
    let len7 = b[1] & 0x7f;
    let len = match len7 {
        126 => {
            let mut ext = [0u8; 2];
            stream.read_exact(&mut ext)?;
            u16::from_be_bytes(ext) as usize
        }
        127 => {
            let mut ext = [0u8; 8];
            stream.read_exact(&mut ext)?;
            usize::try_from(u64::from_be_bytes(ext)).unwrap_or(MAX_WS_MESSAGE_BYTES + 1)
        }
        n => usize::from(n),
    };
    if len > MAX_WS_MESSAGE_BYTES {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "websocket frame too large",
        ));
    }
    let mut mask = [0u8; 4];
    if masked {
        stream.read_exact(&mut mask)?;
    }
    let mut payload = vec![0u8; len];
    if len > 0 {
        stream.read_exact(&mut payload)?;
        if masked {
            for (i, byte) in payload.iter_mut().enumerate() {
                *byte ^= mask[i & 3];
            }
        }
    }
    Ok((opcode, payload))
}

struct RelayMember {
    id: String,
    name: String,
    tx: Sender<Option<String>>,
}

struct RelayRoom {
    host_id: String,
    control: bool,
    queue: bool,
    members: Vec<RelayMember>,
    state: Option<(Value, Instant)>,
}

impl RelayRoom {
    fn members_json(&self) -> Vec<Value> {
        self.members
            .iter()
            .map(|m| json!({ "id": m.id, "name": m.name }))
            .collect()
    }

    fn send_to(&self, id: &str, text: &str) {
        if let Some(m) = self.members.iter().find(|m| m.id == id) {
            let _ = m.tx.send(Some(text.to_owned()));
        }
    }

    fn broadcast_except(&self, skip_id: Option<&str>, text: &str) {
        for m in &self.members {
            if skip_id != Some(m.id.as_str()) {
                let _ = m.tx.send(Some(text.to_owned()));
            }
        }
    }

    fn close_except(&self, skip_id: Option<&str>) {
        for m in &self.members {
            if skip_id != Some(m.id.as_str()) {
                let _ = m.tx.send(None);
            }
        }
    }
}

#[derive(Default)]
struct RelayHub {
    rooms: HashMap<String, RelayRoom>,
}

impl RelayHub {
    fn handle_hello(
        &mut self,
        code: String,
        want_host: bool,
        name: String,
        client_id: String,
        tx: Sender<Option<String>>,
    ) -> Result<(String, String), &'static str> {
        let clean_code = normalize_code(&code).ok_or("not_found")?;
        let display = {
            let t = name.trim();
            if t.is_empty() {
                "Guest".to_owned()
            } else {
                t.chars().take(32).collect()
            }
        };
        let member_id = if client_id.trim().is_empty() {
            new_client_id()
        } else {
            client_id.trim().chars().take(48).collect()
        };

        if want_host {
            if let Some(room) = self.rooms.get_mut(&clean_code) {
                if room.host_id != member_id && room.members.iter().any(|m| m.id == room.host_id) {
                    return Err("code_taken");
                }
                room.host_id = member_id.clone();
                room.members.retain(|m| m.id != member_id);
                room.members.push(RelayMember {
                    id: member_id.clone(),
                    name: display,
                    tx,
                });
                let welcome = json!({
                    "t": "welcome",
                    "you": member_id,
                    "host": room.host_id,
                    "control": room.control,
                    "queue": room.queue,
                    "members": room.members_json(),
                })
                .to_string();
                room.send_to(&member_id, &welcome);
                let mem_msg = json!({
                    "t": "members",
                    "host": room.host_id,
                    "members": room.members_json(),
                })
                .to_string();
                room.broadcast_except(Some(&member_id), &mem_msg);
                return Ok((clean_code, member_id));
            }
            let room = RelayRoom {
                host_id: member_id.clone(),
                control: false,
                queue: true,
                members: vec![RelayMember {
                    id: member_id.clone(),
                    name: display,
                    tx,
                }],
                state: None,
            };
            let welcome = json!({
                "t": "welcome",
                "you": member_id,
                "host": room.host_id,
                "control": room.control,
                "queue": room.queue,
                "members": room.members_json(),
            })
            .to_string();
            room.send_to(&member_id, &welcome);
            self.rooms.insert(clean_code.clone(), room);
            return Ok((clean_code, member_id));
        }

        let room = self.rooms.get_mut(&clean_code).ok_or("not_found")?;
        if room.members.len() >= MAX_ROOM_MEMBERS && !room.members.iter().any(|m| m.id == member_id)
        {
            return Err("full");
        }
        room.members.retain(|m| m.id != member_id);
        room.members.push(RelayMember {
            id: member_id.clone(),
            name: display,
            tx,
        });
        let welcome = json!({
            "t": "welcome",
            "you": member_id,
            "host": room.host_id,
            "control": room.control,
            "queue": room.queue,
            "members": room.members_json(),
        })
        .to_string();
        room.send_to(&member_id, &welcome);
        if let Some((mut state_val, updated_at)) = room.state.clone() {
            if state_val.get("playing").and_then(Value::as_bool) == Some(true)
                && let Some(pos) = state_val.get("pos").and_then(Value::as_u64)
            {
                let advanced = pos.saturating_add(updated_at.elapsed().as_millis() as u64);
                state_val["pos"] = json!(advanced);
            }
            room.send_to(&member_id, &state_val.to_string());
        }
        let mem_msg = json!({
            "t": "members",
            "host": room.host_id,
            "members": room.members_json(),
        })
        .to_string();
        room.broadcast_except(Some(&member_id), &mem_msg);
        Ok((clean_code, member_id))
    }

    fn handle_message(&mut self, code: &str, sender_id: &str, raw: &str) -> bool {
        let Ok(mut v) = serde_json::from_str::<Value>(raw) else {
            return true;
        };
        let Some(ty) = v.get("t").and_then(Value::as_str).map(str::to_owned) else {
            return true;
        };
        match ty.as_str() {
            "ping" => {
                if let Some(room) = self.rooms.get(code) {
                    room.send_to(sender_id, r#"{"t":"pong"}"#);
                }
            }
            "state" => {
                if let Some(room) = self.rooms.get_mut(code)
                    && room.host_id == sender_id
                {
                    v["t"] = "state".into();
                    let out = v.to_string();
                    room.state = Some((v, Instant::now()));
                    room.broadcast_except(Some(sender_id), &out);
                }
            }
            "tick" => {
                if let Some(room) = self.rooms.get_mut(code)
                    && room.host_id == sender_id
                {
                    let out = v.to_string();
                    if let Some((ref mut st, ref mut at)) = room.state {
                        if let Some(vid) = v.get("vid") {
                            st["vid"] = vid.clone();
                        }
                        if let Some(pos) = v.get("pos") {
                            st["pos"] = pos.clone();
                        }
                        if let Some(playing) = v.get("playing") {
                            st["playing"] = playing.clone();
                        }
                        *at = Instant::now();
                    }
                    room.broadcast_except(Some(sender_id), &out);
                }
            }
            "control" => {
                if let Some(room) = self.rooms.get_mut(code)
                    && room.host_id == sender_id
                {
                    room.control = v.get("on").and_then(Value::as_bool).unwrap_or(room.control);
                    room.queue = v
                        .get("queue")
                        .and_then(Value::as_bool)
                        .unwrap_or(room.queue);
                    let out = json!({
                        "t": "control",
                        "on": room.control,
                        "queue": room.queue,
                    })
                    .to_string();
                    room.broadcast_except(Some(sender_id), &out);
                }
            }
            "req" => {
                let Some(room) = self.rooms.get(code) else {
                    return false;
                };
                let Some(cmd_val) = v.get("cmd").cloned() else {
                    return true;
                };
                let Ok(cmd) = serde_json::from_value::<Cmd>(cmd_val.clone()) else {
                    return true;
                };
                if sender_id != room.host_id {
                    if cmd.is_control() && !room.control {
                        let err = json!({
                            "t": "err",
                            "code": "host_only_playback",
                            "fatal": false,
                        })
                        .to_string();
                        room.send_to(sender_id, &err);
                        return true;
                    }
                    if !cmd.is_control() && !room.queue {
                        let err = json!({
                            "t": "err",
                            "code": "adding_off",
                            "fatal": false,
                        })
                        .to_string();
                        room.send_to(sender_id, &err);
                        return true;
                    }
                }
                let sender_name = room
                    .members
                    .iter()
                    .find(|m| m.id == sender_id)
                    .map(|m| m.name.clone())
                    .unwrap_or_else(|| "Guest".to_owned());
                let fwd = json!({
                    "t": "req",
                    "from": sender_id,
                    "name": sender_name,
                    "cmd": cmd_val,
                })
                .to_string();
                room.send_to(&room.host_id, &fwd);
            }
            "end" => {
                if self.rooms.get(code).is_some_and(|r| r.host_id == sender_id)
                    && let Some(room) = self.rooms.remove(code)
                {
                    let err = json!({
                        "t": "err",
                        "code": "host_ended",
                        "fatal": true,
                    })
                    .to_string();
                    room.broadcast_except(Some(sender_id), &err);
                    room.close_except(Some(sender_id));
                    return false;
                }
            }
            "bye" => {
                return false;
            }
            _ => {}
        }
        true
    }

    fn disconnect(&mut self, code: &str, member_id: &str) {
        let Some(room) = self.rooms.get_mut(code) else {
            return;
        };
        room.members.retain(|m| m.id != member_id);
        if room.members.is_empty() {
            self.rooms.remove(code);
            return;
        }
        if room.host_id == member_id {
            room.host_id = room.members[0].id.clone();
        }
        let msg = json!({
            "t": "members",
            "host": room.host_id,
            "members": room.members_json(),
        })
        .to_string();
        room.broadcast_except(None, &msg);
    }
}

/// Embedded RFC 6455 WebSocket room relay used for direct LAN / VPN hosting and loopback tests.
pub struct LocalRelay {
    port: u16,
    shutdown: Arc<AtomicBool>,
    accept_thread: Option<thread::JoinHandle<()>>,
}

impl LocalRelay {
    pub fn bind(preferred_port: u16) -> std::io::Result<Self> {
        let listener = if preferred_port != 0 {
            match TcpListener::bind(("0.0.0.0", preferred_port)) {
                Ok(l) => l,
                Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {
                    TcpListener::bind(("0.0.0.0", 0))?
                }
                Err(e) => return Err(e),
            }
        } else {
            TcpListener::bind(("0.0.0.0", 0))?
        };
        let port = listener.local_addr()?.port();
        let shutdown = Arc::new(AtomicBool::new(false));
        let hub = Arc::new(Mutex::new(RelayHub::default()));
        let shutdown_bg = Arc::clone(&shutdown);
        let accept_thread = thread::Builder::new()
            .name("yourust-jam-relay".to_owned())
            .spawn(move || {
                for stream in listener.incoming() {
                    if shutdown_bg.load(Ordering::Acquire) {
                        break;
                    }
                    let Ok(stream) = stream else {
                        continue;
                    };
                    let hub_c = Arc::clone(&hub);
                    let shutdown_c = Arc::clone(&shutdown_bg);
                    let _ = thread::Builder::new()
                        .name("yourust-jam-peer".to_owned())
                        .spawn(move || serve_relay_peer(stream, hub_c, shutdown_c));
                }
            })?;

        Ok(Self {
            port,
            shutdown,
            accept_thread: Some(accept_thread),
        })
    }

    pub fn port(&self) -> u16 {
        self.port
    }
}

impl Drop for LocalRelay {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Release);
        let _ = TcpStream::connect_timeout(
            &format!("127.0.0.1:{}", self.port).parse().unwrap(),
            Duration::from_millis(100),
        );
        if let Some(h) = self.accept_thread.take() {
            let _ = h.join();
        }
    }
}

fn serve_relay_peer(mut stream: TcpStream, hub: Arc<Mutex<RelayHub>>, shutdown: Arc<AtomicBool>) {
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(60)));
    let Ok(writer_clone) = stream.try_clone() else {
        return;
    };

    // Perform HTTP -> WebSocket upgrade handshake.
    let mut reader = BufReader::new(writer_clone);
    let mut ws_key: Option<String> = None;
    let mut line = String::new();
    let mut first = true;
    let mut is_health = false;
    loop {
        line.clear();
        let Ok(n) = reader.read_line(&mut line) else {
            return;
        };
        if n == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if first {
            first = false;
            if trimmed.starts_with("GET /health ") {
                is_health = true;
            }
            continue;
        }
        if let Some((k, v)) = trimmed.split_once(':')
            && k.trim().eq_ignore_ascii_case("sec-websocket-key")
        {
            ws_key = Some(v.trim().to_owned());
        }
    }
    if is_health {
        let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok");
        return;
    }
    let Some(key) = ws_key else {
        let _ = stream.write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\n\r\n");
        return;
    };
    let accept = ws_accept_key(&key);
    let resp = format!(
        "HTTP/1.1 101 Switching Protocols\r\n\
         Upgrade: websocket\r\n\
         Connection: Upgrade\r\n\
         Sec-WebSocket-Accept: {accept}\r\n\r\n"
    );
    if stream.write_all(resp.as_bytes()).is_err() || stream.flush().is_err() {
        return;
    }

    let Ok(mut ws_write) = stream.try_clone() else {
        return;
    };
    let (out_tx, out_rx) = unbounded::<Option<String>>();
    let writer_handle = thread::Builder::new()
        .name("yourust-jam-peer-tx".to_owned())
        .spawn(move || {
            for msg in out_rx {
                match msg {
                    Some(text) => {
                        if write_ws_frame(&mut ws_write, 0x1, text.as_bytes()).is_err() {
                            break;
                        }
                    }
                    None => {
                        let _ = write_ws_frame(&mut ws_write, 0x8, &[]);
                        let _ = ws_write.shutdown(Shutdown::Both);
                        break;
                    }
                }
            }
        });
    let Ok(writer_handle) = writer_handle else {
        return;
    };

    let mut joined: Option<(String, String)> = None;
    while !shutdown.load(Ordering::Acquire) {
        let (opcode, payload) = match read_ws_frame(&mut stream) {
            Ok(frame) => frame,
            Err(_) => break,
        };
        match opcode {
            0x8 => break,
            0x9 => {
                let _ = write_ws_frame(&mut stream, 0xA, &payload);
            }
            0xA => {}
            0x1 => {
                let Ok(text) = String::from_utf8(payload) else {
                    break;
                };
                if let Some((ref code, ref member_id)) = joined {
                    let keep = hub
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .handle_message(code, member_id, &text);
                    if !keep {
                        break;
                    }
                } else {
                    let Ok(v) = serde_json::from_str::<Value>(&text) else {
                        break;
                    };
                    if v.get("t").and_then(Value::as_str) != Some("hello") {
                        continue;
                    }
                    let code = v
                        .get("code")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_owned();
                    let host = v.get("host").and_then(Value::as_bool).unwrap_or(false);
                    let name = v
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or("Guest")
                        .to_owned();
                    let client_id = v
                        .get("client_id")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_owned();
                    let res = hub.lock().unwrap_or_else(|e| e.into_inner()).handle_hello(
                        code,
                        host,
                        name,
                        client_id,
                        out_tx.clone(),
                    );
                    match res {
                        Ok(pair) => joined = Some(pair),
                        Err(err_code) => {
                            let err = json!({
                                "t": "err",
                                "code": err_code,
                                "fatal": true,
                            })
                            .to_string();
                            let _ = out_tx.send(Some(err));
                            break;
                        }
                    }
                }
            }
            _ => {}
        }
    }

    if let Some((code, member_id)) = joined {
        hub.lock()
            .unwrap_or_else(|e| e.into_inner())
            .disconnect(&code, &member_id);
    }
    let _ = out_tx.send(None);
    let _ = writer_handle.join();
}

// ------------------------------------------------------------ WinHTTP WebSocket Client

#[cfg(windows)]
mod ws_client {
    use std::ffi::c_void;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::thread;
    use std::time::Instant;

    use crossbeam_channel::{Receiver, RecvTimeoutError, Sender};
    use serde_json::{Value, json};
    use windows::Win32::Networking::WinHttp::{
        WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_ACCESS_TYPE_NO_PROXY, WINHTTP_FLAG_SECURE,
        WINHTTP_OPTION_UPGRADE_TO_WEB_SOCKET, WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE,
        WINHTTP_WEB_SOCKET_BINARY_FRAGMENT_BUFFER_TYPE,
        WINHTTP_WEB_SOCKET_BINARY_MESSAGE_BUFFER_TYPE, WINHTTP_WEB_SOCKET_BUFFER_TYPE,
        WINHTTP_WEB_SOCKET_CLOSE_BUFFER_TYPE, WINHTTP_WEB_SOCKET_SUCCESS_CLOSE_STATUS,
        WINHTTP_WEB_SOCKET_UTF8_FRAGMENT_BUFFER_TYPE, WINHTTP_WEB_SOCKET_UTF8_MESSAGE_BUFFER_TYPE,
        WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryHeaders,
        WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetOption, WinHttpSetTimeouts,
        WinHttpWebSocketClose, WinHttpWebSocketCompleteUpgrade, WinHttpWebSocketReceive,
        WinHttpWebSocketSend,
    };
    use windows::core::{HSTRING, PCWSTR};

    use super::{
        Event, MAX_WS_MESSAGE_BYTES, PING_EVERY, ParsedEndpoint, RECONNECT_BACKOFF_MS,
        map_error_code, parse_server_message,
    };

    struct Handle(*mut c_void);
    unsafe impl Send for Handle {}
    unsafe impl Sync for Handle {}

    impl Drop for Handle {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    let _ = WinHttpCloseHandle(self.0);
                }
            }
        }
    }

    struct WsConn {
        _session: Handle,
        _connect: Handle,
        ws: *mut c_void,
    }
    unsafe impl Send for WsConn {}
    unsafe impl Sync for WsConn {}

    impl WsConn {
        fn connect(ep: &ParsedEndpoint) -> Result<Self, String> {
            let access = if ep.is_local() {
                WINHTTP_ACCESS_TYPE_NO_PROXY
            } else {
                WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY
            };
            let ua = HSTRING::from("YouRust-Jam/1.0");
            let session_raw = unsafe {
                WinHttpOpen(
                    PCWSTR(ua.as_ptr()),
                    access,
                    PCWSTR::null(),
                    PCWSTR::null(),
                    0,
                )
            };
            if session_raw.is_null() {
                return Err(map_error_code("connection_lost"));
            }
            let session = Handle(session_raw);
            unsafe {
                let _ = WinHttpSetTimeouts(session.0, 8_000, 8_000, 10_000, 0);
            }

            let host_w = HSTRING::from(ep.host.as_str());
            let connect_raw =
                unsafe { WinHttpConnect(session.0, PCWSTR(host_w.as_ptr()), ep.port, 0) };
            if connect_raw.is_null() {
                return Err(map_error_code("connection_lost"));
            }
            let connect = Handle(connect_raw);

            let verb = HSTRING::from("GET");
            let path_w = HSTRING::from(ep.path.as_str());
            let flags = if ep.secure {
                WINHTTP_FLAG_SECURE
            } else {
                Default::default()
            };
            let req_raw = unsafe {
                WinHttpOpenRequest(
                    connect.0,
                    PCWSTR(verb.as_ptr()),
                    PCWSTR(path_w.as_ptr()),
                    PCWSTR::null(),
                    PCWSTR::null(),
                    std::ptr::null(),
                    flags,
                )
            };
            if req_raw.is_null() {
                return Err(map_error_code("connection_lost"));
            }
            let req = Handle(req_raw);

            unsafe {
                WinHttpSetOption(
                    Some(req.0.cast_const()),
                    WINHTTP_OPTION_UPGRADE_TO_WEB_SOCKET,
                    None,
                )
                .map_err(|e| format!("WebSocket upgrade option failed: {e}"))?;
                WinHttpSendRequest(req.0, None, None, 0, 0, 0)
                    .map_err(|_| map_error_code("connection_lost"))?;
                WinHttpReceiveResponse(req.0, std::ptr::null_mut())
                    .map_err(|_| map_error_code("connection_lost"))?;
            }

            let mut status: u32 = 0;
            let mut status_len = std::mem::size_of::<u32>() as u32;
            let ok = unsafe {
                WinHttpQueryHeaders(
                    req.0,
                    WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                    PCWSTR::null(),
                    Some((&mut status as *mut u32).cast()),
                    &mut status_len,
                    std::ptr::null_mut(),
                )
            };
            if ok.is_err() || status != 101 {
                return Err(format!("Relay handshake failed (HTTP {status})"));
            }

            let ws_raw = unsafe { WinHttpWebSocketCompleteUpgrade(req.0, None) };
            if ws_raw.is_null() {
                return Err(map_error_code("connection_lost"));
            }
            // Drop request handle immediately after upgrade; socket now belongs to `ws_raw`.
            drop(req);

            Ok(Self {
                _session: session,
                _connect: connect,
                ws: ws_raw,
            })
        }

        fn send_text(&self, text: &str) -> Result<(), u32> {
            let bytes = text.as_bytes();
            let err = unsafe {
                WinHttpWebSocketSend(
                    self.ws,
                    WINHTTP_WEB_SOCKET_UTF8_MESSAGE_BUFFER_TYPE,
                    Some(bytes),
                )
            };
            if err == 0 { Ok(()) } else { Err(err) }
        }

        fn close(&self) {
            unsafe {
                let _ = WinHttpWebSocketClose(
                    self.ws,
                    WINHTTP_WEB_SOCKET_SUCCESS_CLOSE_STATUS.0 as u16,
                    None,
                    0,
                );
            }
        }
    }

    impl Drop for WsConn {
        fn drop(&mut self) {
            if !self.ws.is_null() {
                unsafe {
                    let _ = WinHttpCloseHandle(self.ws);
                }
            }
        }
    }

    pub fn run_client(
        ep: ParsedEndpoint,
        code: String,
        host: bool,
        name: String,
        client_id: String,
        tx: Sender<Event>,
        out_rx: Receiver<Value>,
        stop: Arc<AtomicBool>,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) {
        let mut ever_welcomed = false;
        let mut attempts = 0usize;

        loop {
            if stop.load(Ordering::Acquire) {
                break;
            }
            let conn = match WsConn::connect(&ep) {
                Ok(c) => Arc::new(c),
                Err(err) => {
                    if ever_welcomed && attempts < RECONNECT_BACKOFF_MS.len() {
                        let _ = tx.send(Event::Reconnecting);
                        wake();
                        thread::sleep(std::time::Duration::from_millis(
                            RECONNECT_BACKOFF_MS[attempts],
                        ));
                        attempts += 1;
                        continue;
                    }
                    let _ = tx.send(Event::Closed(err));
                    wake();
                    break;
                }
            };

            let hello = json!({
                "t": "hello",
                "code": code,
                "host": host,
                "name": name,
                "client_id": client_id,
            })
            .to_string();
            if conn.send_text(&hello).is_err() {
                conn.close();
                if ever_welcomed && attempts < RECONNECT_BACKOFF_MS.len() {
                    let _ = tx.send(Event::Reconnecting);
                    wake();
                    thread::sleep(std::time::Duration::from_millis(
                        RECONNECT_BACKOFF_MS[attempts],
                    ));
                    attempts += 1;
                    continue;
                }
                let _ = tx.send(Event::Closed(map_error_code("connection_lost")));
                wake();
                break;
            }

            let conn_done = Arc::new(AtomicBool::new(false));
            let conn_tx = Arc::clone(&conn);
            let out_rx_c = out_rx.clone();
            let stop_tx = Arc::clone(&stop);
            let done_tx = Arc::clone(&conn_done);
            let writer = thread::Builder::new()
                .name("yourust-jam-ws-tx".to_owned())
                .spawn(move || {
                    let mut last_ping = Instant::now();
                    loop {
                        if stop_tx.load(Ordering::Acquire) || done_tx.load(Ordering::Acquire) {
                            break;
                        }
                        match out_rx_c.recv_timeout(std::time::Duration::from_millis(250)) {
                            Ok(val) => {
                                let is_exit = matches!(
                                    val.get("t").and_then(Value::as_str),
                                    Some("bye" | "end")
                                );
                                let text = val.to_string();
                                if conn_tx.send_text(&text).is_err() {
                                    break;
                                }
                                if is_exit {
                                    stop_tx.store(true, Ordering::Release);
                                    conn_tx.close();
                                    break;
                                }
                            }
                            Err(RecvTimeoutError::Timeout) => {
                                if last_ping.elapsed() >= PING_EVERY {
                                    if conn_tx.send_text(r#"{"t":"ping"}"#).is_err() {
                                        break;
                                    }
                                    last_ping = Instant::now();
                                }
                            }
                            Err(RecvTimeoutError::Disconnected) => {
                                stop_tx.store(true, Ordering::Release);
                                let _ = conn_tx.send_text(r#"{"t":"bye"}"#);
                                conn_tx.close();
                                break;
                            }
                        }
                    }
                });

            let mut fatal_msg: Option<String> = None;
            let mut msg_buf = Vec::<u8>::with_capacity(4096);
            let mut chunk = vec![0u8; 8192];

            loop {
                let mut read = 0u32;
                let mut buf_type = WINHTTP_WEB_SOCKET_BUFFER_TYPE(0);
                let err = unsafe {
                    WinHttpWebSocketReceive(
                        conn.ws,
                        chunk.as_mut_ptr().cast(),
                        chunk.len() as u32,
                        &mut read,
                        &mut buf_type,
                    )
                };
                if err != 0 {
                    break;
                }
                if buf_type == WINHTTP_WEB_SOCKET_CLOSE_BUFFER_TYPE {
                    break;
                }
                if buf_type == WINHTTP_WEB_SOCKET_BINARY_FRAGMENT_BUFFER_TYPE
                    || buf_type == WINHTTP_WEB_SOCKET_BINARY_MESSAGE_BUFFER_TYPE
                {
                    continue;
                }
                let n = read as usize;
                if msg_buf.len().saturating_add(n) > MAX_WS_MESSAGE_BYTES {
                    fatal_msg = Some(map_error_code("connection_lost"));
                    stop.store(true, Ordering::Release);
                    break;
                }
                msg_buf.extend_from_slice(&chunk[..n]);
                if buf_type == WINHTTP_WEB_SOCKET_UTF8_FRAGMENT_BUFFER_TYPE {
                    continue;
                }
                if buf_type == WINHTTP_WEB_SOCKET_UTF8_MESSAGE_BUFFER_TYPE {
                    if let Ok(text) = std::str::from_utf8(&msg_buf)
                        && let Some(parsed) = parse_server_message(text, Instant::now())
                    {
                        match parsed {
                            Ok(evt) => {
                                if matches!(evt, Event::Welcome { .. }) {
                                    ever_welcomed = true;
                                    attempts = 0;
                                }
                                let _ = tx.send(evt);
                                wake();
                            }
                            Err((msg, fatal)) => {
                                if fatal {
                                    fatal_msg = Some(msg);
                                    stop.store(true, Ordering::Release);
                                    break;
                                }
                                let _ = tx.send(Event::Notice(msg));
                                wake();
                            }
                        }
                    }
                    msg_buf.clear();
                }
            }

            conn_done.store(true, Ordering::Release);
            if let Some(msg) = fatal_msg {
                let _ = tx.send(Event::Closed(msg));
                wake();
                conn.close();
                if let Ok(w) = writer {
                    let _ = w.join();
                }
                break;
            }
            conn.close();
            if let Ok(w) = writer {
                let _ = w.join();
            }
            if stop.load(Ordering::Acquire) {
                break;
            }
            if ever_welcomed && attempts < RECONNECT_BACKOFF_MS.len() {
                let _ = tx.send(Event::Reconnecting);
                wake();
                thread::sleep(std::time::Duration::from_millis(
                    RECONNECT_BACKOFF_MS[attempts],
                ));
                attempts += 1;
                continue;
            }
            let _ = tx.send(Event::Closed(map_error_code("connection_lost")));
            wake();
            break;
        }
    }
}

#[cfg(any(not(windows), test))]
mod portable_ws {
    use std::io::{self, Read, Write};
    use std::net::{Shutdown, TcpStream, ToSocketAddrs};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::thread;
    use std::time::{Duration, Instant};

    use crossbeam_channel::{Receiver, Sender};
    use serde_json::{Value, json};

    use super::{
        Event, MAX_WS_MESSAGE_BYTES, PING_EVERY, ParsedEndpoint, RECONNECT_BACKOFF_MS,
        base64_encode, entropy_seed, map_error_code, parse_server_message, splitmix64,
        ws_accept_key,
    };

    const CONNECT_TIMEOUT: Duration = Duration::from_secs(8);
    const IO_POLL_TIMEOUT: Duration = Duration::from_millis(50);
    const MAX_HANDSHAKE_BYTES: usize = 16 * 1024;
    const MAX_FRAME_RETRY: usize = 100;

    enum WsTransport {
        Plain(TcpStream),
        #[cfg(not(windows))]
        Tls(Box<rustls::StreamOwned<rustls::ClientConnection, TcpStream>>),
    }

    impl WsTransport {
        fn tcp(&self) -> &TcpStream {
            match self {
                Self::Plain(s) => s,
                #[cfg(not(windows))]
                Self::Tls(s) => s.get_ref(),
            }
        }

        fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
            self.tcp().set_read_timeout(timeout)
        }

        fn shutdown(&self) {
            let _ = self.tcp().shutdown(Shutdown::Both);
        }
    }

    impl Read for WsTransport {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            match self {
                Self::Plain(s) => s.read(buf),
                #[cfg(not(windows))]
                Self::Tls(s) => s.read(buf),
            }
        }
    }

    impl Write for WsTransport {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            match self {
                Self::Plain(s) => s.write(buf),
                #[cfg(not(windows))]
                Self::Tls(s) => s.write(buf),
            }
        }

        fn flush(&mut self) -> io::Result<()> {
            match self {
                Self::Plain(s) => s.flush(),
                #[cfg(not(windows))]
                Self::Tls(s) => s.flush(),
            }
        }
    }

    #[cfg(not(windows))]
    fn tls_client_config() -> Arc<rustls::ClientConfig> {
        use std::sync::OnceLock;
        static CONFIG: OnceLock<Arc<rustls::ClientConfig>> = OnceLock::new();
        Arc::clone(CONFIG.get_or_init(|| {
            let mut roots = rustls::RootCertStore::empty();
            roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
            let provider = Arc::new(rustls::crypto::ring::default_provider());
            let cfg = rustls::ClientConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .expect("default TLS protocol versions")
                .with_root_certificates(roots)
                .with_no_client_auth();
            Arc::new(cfg)
        }))
    }

    pub(super) fn format_host_header(host: &str, port: u16, secure: bool) -> String {
        let trimmed = host.trim_matches(['[', ']']);
        let formatted_host = if trimmed.contains(':') {
            format!("[{trimmed}]")
        } else {
            trimmed.to_owned()
        };
        let default_port = if secure { 443 } else { 80 };
        if port == default_port {
            formatted_host
        } else {
            format!("{formatted_host}:{port}")
        }
    }

    fn random_mask_key() -> [u8; 4] {
        let mut seed = entropy_seed();
        (splitmix64(&mut seed) as u32).to_ne_bytes()
    }

    fn random_ws_key() -> String {
        let mut seed = entropy_seed();
        let mut raw = [0u8; 16];
        raw[0..8].copy_from_slice(&splitmix64(&mut seed).to_le_bytes());
        raw[8..16].copy_from_slice(&splitmix64(&mut seed).to_le_bytes());
        base64_encode(&raw)
    }

    fn connect_ws(ep: &ParsedEndpoint) -> Result<WsTransport, String> {
        let host = ep.host.trim_matches(['[', ']']);
        let addrs = (host, ep.port)
            .to_socket_addrs()
            .map_err(|_| map_error_code("connection_lost"))?;
        let mut tcp = None;
        for addr in addrs {
            if let Ok(stream) = TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT) {
                tcp = Some(stream);
                break;
            }
        }
        let tcp = tcp.ok_or_else(|| map_error_code("connection_lost"))?;
        let _ = tcp.set_nodelay(true);
        let _ = tcp.set_read_timeout(Some(CONNECT_TIMEOUT));
        let _ = tcp.set_write_timeout(Some(CONNECT_TIMEOUT));

        let mut transport = if ep.secure {
            #[cfg(not(windows))]
            {
                let server_name = rustls_pki_types::ServerName::try_from(host.to_owned())
                    .map_err(|_| map_error_code("connection_lost"))?;
                let conn = rustls::ClientConnection::new(tls_client_config(), server_name)
                    .map_err(|_| map_error_code("connection_lost"))?;
                WsTransport::Tls(Box::new(rustls::StreamOwned::new(conn, tcp)))
            }
            #[cfg(windows)]
            {
                let _ = tcp;
                return Err("TLS is handled by WinHTTP on Windows".to_owned());
            }
        } else {
            WsTransport::Plain(tcp)
        };

        let client_key = random_ws_key();
        let host_header = format_host_header(host, ep.port, ep.secure);
        let path = if ep.path.is_empty() { "/" } else { &ep.path };
        let req = format!(
            "GET {path} HTTP/1.1\r\n\
             Host: {host_header}\r\n\
             Upgrade: websocket\r\n\
             Connection: Upgrade\r\n\
             Sec-WebSocket-Key: {client_key}\r\n\
             Sec-WebSocket-Version: 13\r\n\r\n"
        );
        transport
            .write_all(req.as_bytes())
            .and_then(|()| transport.flush())
            .map_err(|_| map_error_code("connection_lost"))?;

        let mut header_buf = Vec::with_capacity(512);
        let mut byte = [0u8; 1];
        loop {
            transport
                .read_exact(&mut byte)
                .map_err(|_| map_error_code("connection_lost"))?;
            header_buf.push(byte[0]);
            if header_buf.len() > MAX_HANDSHAKE_BYTES {
                return Err(map_error_code("connection_lost"));
            }
            if header_buf.ends_with(b"\r\n\r\n") {
                break;
            }
        }
        let header_text =
            std::str::from_utf8(&header_buf).map_err(|_| map_error_code("connection_lost"))?;
        let mut lines = header_text.split("\r\n");
        let status = lines
            .next()
            .ok_or_else(|| map_error_code("connection_lost"))?;
        if !status.contains(" 101 ") && !status.ends_with(" 101") {
            return Err(map_error_code("connection_lost"));
        }
        let expected_accept = ws_accept_key(&client_key);
        let mut accept_ok = false;
        for line in lines {
            if let Some((k, v)) = line.split_once(':')
                && k.trim().eq_ignore_ascii_case("sec-websocket-accept")
                && v.trim() == expected_accept
            {
                accept_ok = true;
                break;
            }
        }
        if !accept_ok {
            return Err(map_error_code("connection_lost"));
        }
        let _ = transport.set_read_timeout(Some(IO_POLL_TIMEOUT));
        Ok(transport)
    }

    pub(super) fn write_client_ws_frame(
        w: &mut impl Write,
        opcode: u8,
        payload: &[u8],
    ) -> io::Result<()> {
        let mask = random_mask_key();
        let mut header = Vec::with_capacity(14);
        header.push(0x80 | (opcode & 0x0f));
        let len = payload.len();
        if len < 126 {
            header.push(0x80 | (len as u8));
        } else if len <= u16::MAX as usize {
            header.push(0x80 | 126);
            header.extend_from_slice(&(len as u16).to_be_bytes());
        } else {
            header.push(0x80 | 127);
            header.extend_from_slice(&(len as u64).to_be_bytes());
        }
        header.extend_from_slice(&mask);
        w.write_all(&header)?;
        if !payload.is_empty() {
            let mut masked = vec![0u8; len];
            for (i, &b) in payload.iter().enumerate() {
                masked[i] = b ^ mask[i & 3];
            }
            w.write_all(&masked)?;
        }
        w.flush()
    }

    pub(super) enum FrameRead {
        Frame {
            fin: bool,
            opcode: u8,
            payload: Vec<u8>,
        },
        Timeout,
    }

    fn is_timeout(err: &io::Error) -> bool {
        matches!(
            err.kind(),
            io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
        )
    }

    fn read_exact_retry(
        r: &mut impl Read,
        buf: &mut [u8],
        stop: &AtomicBool,
        allow_first_timeout: bool,
    ) -> io::Result<bool> {
        let mut offset = 0usize;
        let mut retries = 0usize;
        while offset < buf.len() {
            if stop.load(Ordering::Acquire) {
                return Err(io::Error::new(io::ErrorKind::Interrupted, "stopped"));
            }
            match r.read(&mut buf[offset..]) {
                Ok(0) => {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "websocket closed",
                    ));
                }
                Ok(n) => {
                    offset += n;
                    retries = 0;
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) if is_timeout(&e) => {
                    if offset == 0 && allow_first_timeout {
                        return Ok(false);
                    }
                    retries += 1;
                    if retries >= MAX_FRAME_RETRY {
                        return Err(e);
                    }
                }
                Err(e) => return Err(e),
            }
        }
        Ok(true)
    }

    pub(super) fn read_server_ws_frame(
        r: &mut impl Read,
        stop: &AtomicBool,
    ) -> io::Result<FrameRead> {
        let mut head = [0u8; 2];
        if !read_exact_retry(r, &mut head, stop, true)? {
            return Ok(FrameRead::Timeout);
        }
        let fin = (head[0] & 0x80) != 0;
        let opcode = head[0] & 0x0f;
        let masked = (head[1] & 0x80) != 0;
        let len7 = head[1] & 0x7f;
        let len = match len7 {
            126 => {
                let mut ext = [0u8; 2];
                read_exact_retry(r, &mut ext, stop, false)?;
                u16::from_be_bytes(ext) as usize
            }
            127 => {
                let mut ext = [0u8; 8];
                read_exact_retry(r, &mut ext, stop, false)?;
                usize::try_from(u64::from_be_bytes(ext)).unwrap_or(MAX_WS_MESSAGE_BYTES + 1)
            }
            n => usize::from(n),
        };
        if len > MAX_WS_MESSAGE_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "websocket frame too large",
            ));
        }
        let mut mask = [0u8; 4];
        if masked {
            read_exact_retry(r, &mut mask, stop, false)?;
        }
        let mut payload = vec![0u8; len];
        if len > 0 {
            read_exact_retry(r, &mut payload, stop, false)?;
            if masked {
                for (i, byte) in payload.iter_mut().enumerate() {
                    *byte ^= mask[i & 3];
                }
            }
        }
        Ok(FrameRead::Frame {
            fin,
            opcode,
            payload,
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn run_client(
        ep: ParsedEndpoint,
        code: String,
        host: bool,
        name: String,
        client_id: String,
        tx: Sender<Event>,
        out_rx: Receiver<Value>,
        stop: Arc<AtomicBool>,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) {
        let mut ever_welcomed = false;
        let mut attempts = 0usize;

        loop {
            if stop.load(Ordering::Acquire) {
                break;
            }
            let mut transport = match connect_ws(&ep) {
                Ok(t) => t,
                Err(err) => {
                    if ever_welcomed && attempts < RECONNECT_BACKOFF_MS.len() {
                        let _ = tx.send(Event::Reconnecting);
                        wake();
                        thread::sleep(Duration::from_millis(RECONNECT_BACKOFF_MS[attempts]));
                        attempts += 1;
                        continue;
                    }
                    let _ = tx.send(Event::Closed(err));
                    wake();
                    break;
                }
            };

            let hello = json!({
                "t": "hello",
                "code": code,
                "host": host,
                "name": name,
                "client_id": client_id,
            })
            .to_string();
            if write_client_ws_frame(&mut transport, 0x1, hello.as_bytes()).is_err() {
                transport.shutdown();
                if ever_welcomed && attempts < RECONNECT_BACKOFF_MS.len() {
                    let _ = tx.send(Event::Reconnecting);
                    wake();
                    thread::sleep(Duration::from_millis(RECONNECT_BACKOFF_MS[attempts]));
                    attempts += 1;
                    continue;
                }
                let _ = tx.send(Event::Closed(map_error_code("connection_lost")));
                wake();
                break;
            }

            let mut last_ping = Instant::now();
            let mut fatal_msg: Option<String> = None;
            let mut frag_buf = Vec::<u8>::new();
            let mut in_text_frag = false;

            loop {
                if stop.load(Ordering::Acquire) {
                    let _ = write_client_ws_frame(&mut transport, 0x8, &[]);
                    break;
                }

                // Drain outbound messages promptly before polling the socket.
                let mut send_failed = false;
                let mut sent_exit = false;
                while let Ok(val) = out_rx.try_recv() {
                    let is_exit =
                        matches!(val.get("t").and_then(Value::as_str), Some("bye" | "end"));
                    let text = val.to_string();
                    if write_client_ws_frame(&mut transport, 0x1, text.as_bytes()).is_err() {
                        send_failed = true;
                        break;
                    }
                    if is_exit {
                        stop.store(true, Ordering::Release);
                        let _ = write_client_ws_frame(&mut transport, 0x8, &[]);
                        sent_exit = true;
                        break;
                    }
                }
                if send_failed || sent_exit {
                    break;
                }

                if last_ping.elapsed() >= PING_EVERY {
                    if write_client_ws_frame(&mut transport, 0x1, br#"{"t":"ping"}"#).is_err() {
                        break;
                    }
                    last_ping = Instant::now();
                }

                match read_server_ws_frame(&mut transport, &stop) {
                    Ok(FrameRead::Timeout) => continue,
                    Ok(FrameRead::Frame {
                        fin,
                        opcode,
                        payload,
                    }) => match opcode {
                        0x8 => {
                            let _ = write_client_ws_frame(&mut transport, 0x8, &[]);
                            break;
                        }
                        0x9 => {
                            if write_client_ws_frame(&mut transport, 0xA, &payload).is_err() {
                                break;
                            }
                        }
                        0xA | 0x2 => {}
                        0x1 | 0x0 => {
                            let complete_bytes = if opcode == 0x1 && fin && !in_text_frag {
                                payload
                            } else {
                                if opcode == 0x1 {
                                    frag_buf.clear();
                                    in_text_frag = true;
                                } else if !in_text_frag {
                                    continue;
                                }
                                if frag_buf.len().saturating_add(payload.len())
                                    > MAX_WS_MESSAGE_BYTES
                                {
                                    fatal_msg = Some(map_error_code("connection_lost"));
                                    stop.store(true, Ordering::Release);
                                    break;
                                }
                                frag_buf.extend_from_slice(&payload);
                                if !fin {
                                    continue;
                                }
                                in_text_frag = false;
                                std::mem::take(&mut frag_buf)
                            };
                            if let Ok(text) = std::str::from_utf8(&complete_bytes)
                                && let Some(parsed) = parse_server_message(text, Instant::now())
                            {
                                match parsed {
                                    Ok(evt) => {
                                        if matches!(evt, Event::Welcome { .. }) {
                                            ever_welcomed = true;
                                            attempts = 0;
                                        }
                                        let _ = tx.send(evt);
                                        wake();
                                    }
                                    Err((msg, fatal)) => {
                                        if fatal {
                                            fatal_msg = Some(msg);
                                            stop.store(true, Ordering::Release);
                                            break;
                                        }
                                        let _ = tx.send(Event::Notice(msg));
                                        wake();
                                    }
                                }
                            }
                        }
                        _ => {}
                    },
                    Err(_) => break,
                }
            }

            transport.shutdown();
            if let Some(msg) = fatal_msg {
                let _ = tx.send(Event::Closed(msg));
                wake();
                break;
            }
            if stop.load(Ordering::Acquire) {
                break;
            }
            if ever_welcomed && attempts < RECONNECT_BACKOFF_MS.len() {
                let _ = tx.send(Event::Reconnecting);
                wake();
                thread::sleep(Duration::from_millis(RECONNECT_BACKOFF_MS[attempts]));
                attempts += 1;
                continue;
            }
            let _ = tx.send(Event::Closed(map_error_code("connection_lost")));
            wake();
            break;
        }
    }
}

pub struct Jam {
    pub code: String,
    pub endpoint: String,
    /// Present when hosting directly over LAN/VPN via the embedded relay (`IP:PORT`).
    pub local_addr: Option<String>,
    rx: Receiver<Event>,
    out_tx: Sender<Value>,
    stop: Arc<AtomicBool>,
    _local_relay: Option<LocalRelay>,
}

impl Jam {
    pub fn host_lan(
        backend: &crate::backend::Backend,
        code: String,
        name: String,
    ) -> std::io::Result<Self> {
        let relay = LocalRelay::bind(DEFAULT_LAN_PORT)?;
        let port = relay.port();
        let lan_addr = format!("{}:{port}", detect_lan_ipv4());
        let connect_ep = ParsedEndpoint {
            secure: false,
            host: "127.0.0.1".to_owned(),
            port,
            path: "/jam".to_owned(),
        };
        Ok(Self::spawn_ws(
            code,
            true,
            name,
            connect_ep,
            Some(lan_addr),
            Some(relay),
            backend.waker(),
        ))
    }

    pub fn connect(
        backend: &crate::backend::Backend,
        code: String,
        host: bool,
        name: String,
        endpoint: ParsedEndpoint,
    ) -> Self {
        Self::spawn_ws(code, host, name, endpoint, None, None, backend.waker())
    }

    fn spawn_ws(
        code: String,
        host: bool,
        name: String,
        ep: ParsedEndpoint,
        local_addr: Option<String>,
        local_relay: Option<LocalRelay>,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> Self {
        let (tx, rx) = unbounded();
        let (out_tx, out_rx) = unbounded();
        let stop = Arc::new(AtomicBool::new(false));
        let endpoint = ep.to_ws_url();
        let client_id = new_client_id();

        #[cfg(windows)]
        {
            let code_bg = code.clone();
            let stop_bg = Arc::clone(&stop);
            let _ = thread::Builder::new()
                .name("yourust-jam-ws".to_owned())
                .spawn(move || {
                    ws_client::run_client(
                        ep, code_bg, host, name, client_id, tx, out_rx, stop_bg, wake,
                    );
                });
        }
        #[cfg(not(windows))]
        {
            let code_bg = code.clone();
            let stop_bg = Arc::clone(&stop);
            let _ = thread::Builder::new()
                .name("yourust-jam-ws".to_owned())
                .spawn(move || {
                    portable_ws::run_client(
                        ep, code_bg, host, name, client_id, tx, out_rx, stop_bg, wake,
                    );
                });
        }

        Self {
            code,
            endpoint,
            local_addr,
            rx,
            out_tx,
            stop,
            _local_relay: local_relay,
        }
    }

    pub fn share_endpoint(&self) -> Option<&str> {
        self.local_addr
            .as_deref()
            .or_else(|| (!self.endpoint.is_empty()).then_some(self.endpoint.as_str()))
    }

    #[cfg(test)]
    pub fn test_connection() -> (Self, impl FnMut() -> Vec<Value>) {
        let (_tx, rx) = unbounded();
        let (out_tx, out_rx) = unbounded();
        let jam = Self {
            code: "TEST00".into(),
            endpoint: String::new(),
            local_addr: None,
            rx,
            out_tx,
            stop: Arc::new(AtomicBool::new(true)),
            _local_relay: None,
        };
        let drain = move || out_rx.try_iter().collect();
        (jam, drain)
    }

    pub fn try_recv(&self) -> Option<Event> {
        self.rx.try_recv().ok()
    }

    pub fn send_state(&self, s: &RoomState) {
        let mut v = serde_json::to_value(s).unwrap_or_default();
        v["t"] = "state".into();
        let _ = self.out_tx.send(v);
    }

    pub fn send_tick(&self, t: &Tick) {
        let mut v = serde_json::to_value(t).unwrap_or_default();
        v["t"] = "tick".into();
        let _ = self.out_tx.send(v);
    }

    pub fn set_control(&self, on: bool, queue: bool) {
        let _ = self
            .out_tx
            .send(json!({ "t": "control", "on": on, "queue": queue }));
    }

    pub fn request(&self, cmd: Cmd) {
        let _ = self.out_tx.send(json!({ "t": "req", "cmd": cmd }));
    }

    pub fn end(&self) {
        let _ = self.out_tx.send(json!({ "t": "end" }));
    }

    pub fn leave(&self) {
        let _ = self.out_tx.send(json!({ "t": "bye" }));
        self.stop.store(true, Ordering::Release);
    }
}

impl Drop for Jam {
    fn drop(&mut self) {
        self.leave();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_code_generates_valid_distinct_6_char_codes() {
        let codes: Vec<String> = (0..16).map(|_| new_code()).collect();
        for c in &codes {
            assert_eq!(c.len(), CODE_LEN);
            assert!(c.chars().all(|ch| ALPHABET.contains(ch)));
            assert_eq!(normalize_code(c).as_deref(), Some(c.as_str()));
        }
        assert!(codes.iter().any(|c| c != &codes[0]));
    }

    #[test]
    fn custom_internet_relay_overrides_the_shared_address() {
        assert_eq!(
            internet_relay(" https://private-relay.example.org/ ").as_deref(),
            Some("https://private-relay.example.org/")
        );
    }

    #[test]
    fn parse_endpoint_normalizes_ws_wss_https_and_lan_ip_port() {
        let ep1 = parse_endpoint("wss://jam.example.workers.dev").unwrap();
        assert_eq!(ep1.to_ws_url(), "wss://jam.example.workers.dev/jam");
        assert!(!ep1.is_local());

        let ep2 = parse_endpoint("https://my-relay.workers.dev/").unwrap();
        assert_eq!(ep2.to_ws_url(), "wss://my-relay.workers.dev/jam");

        let ep3 = parse_endpoint("192.168.1.25:39472").unwrap();
        assert_eq!(ep3.to_ws_url(), "ws://192.168.1.25:39472/jam");
        assert!(ep3.is_local());

        let ep4 = parse_endpoint("ws://127.0.0.1:45678/custom").unwrap();
        assert_eq!(ep4.to_ws_url(), "ws://127.0.0.1:45678/custom");
        assert!(ep4.is_local());

        assert!(parse_endpoint("").is_err());
    }

    #[test]
    fn parse_join_input_handles_plain_codes_lan_tokens_and_deeplinks() {
        assert_eq!(
            parse_join_input("abc-234"),
            Some(("ABC234".to_owned(), None))
        );
        assert_eq!(
            parse_join_input("192.168.1.25:39472#ABC234"),
            Some(("ABC234".to_owned(), Some("192.168.1.25:39472".to_owned())))
        );
        let link = share_link_with_relay("ABC234", Some("wss://jam.example.workers.dev/jam"));
        assert_eq!(
            parse_join_input(&link),
            Some((
                "ABC234".to_owned(),
                Some("wss://jam.example.workers.dev/jam".to_owned())
            ))
        );
        assert_eq!(parse_join_input("invalid"), None);
    }

    #[test]
    fn rfc6455_accept_key_matches_standard_vector() {
        assert_eq!(
            ws_accept_key("dGhlIHNhbXBsZSBub25jZQ=="),
            "s3pPLMBiTxaQ9kYGzzhZRbK+xOo="
        );
    }

    #[test]
    fn live_loopback_host_and_guest_sync_state_requests_and_clean_end() {
        let relay = LocalRelay::bind(0).expect("bind loopback relay");
        let port = relay.port();
        let ep = ParsedEndpoint {
            secure: false,
            host: "127.0.0.1".to_owned(),
            port,
            path: "/jam".to_owned(),
        };
        let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(|| {});
        let code = new_code();

        let host = Jam::spawn_ws(
            code.clone(),
            true,
            "Host".to_owned(),
            ep.clone(),
            None,
            None,
            Arc::clone(&wake),
        );
        let wait_event = |jam: &Jam, pred: &dyn Fn(&Event) -> bool| -> Event {
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut seen = Vec::new();
            while Instant::now() < deadline {
                if let Some(ev) = jam.try_recv() {
                    if pred(&ev) {
                        return ev;
                    }
                    seen.push(format!("{ev:?}"));
                }
                thread::sleep(Duration::from_millis(10));
            }
            panic!("timed out waiting for expected jam event; seen={seen:?}");
        };

        wait_event(&host, &|e| matches!(e, Event::Welcome { .. }));

        let guest = Jam::spawn_ws(
            code,
            false,
            "Guest".to_owned(),
            ep,
            None,
            None,
            Arc::clone(&wake),
        );
        wait_event(&guest, &|e| matches!(e, Event::Welcome { .. }));
        wait_event(
            &host,
            &|e| matches!(e, Event::Members { members, .. } if members.len() == 2),
        );

        let track = Track {
            id: "dQw4w9WgXcQ".to_owned(),
            title: "Test Track".to_owned(),
            ..Default::default()
        };
        host.send_state(&RoomState {
            queue: vec![track.clone()],
            index: 0,
            by: HashMap::new(),
            owner: HashMap::new(),
            entries: Vec::new(),
            vid: track.id.clone(),
            pos: 12_345,
            playing: true,
        });
        match wait_event(&guest, &|e| matches!(e, Event::State(..))) {
            Event::State(st, _) => {
                assert_eq!(st.vid, "dQw4w9WgXcQ");
                assert_eq!(st.pos, 12_345);
                assert!(st.playing);
            }
            _ => unreachable!(),
        }

        // Guest control request should be rejected as Notice when control=false.
        guest.request(Cmd::Toggle);
        wait_event(&guest, &|e| matches!(e, Event::Notice(_)));

        // Enable guest control and verify Toggle reaches Host as Event::Req.
        host.set_control(true, true);
        wait_event(&guest, &|e| matches!(e, Event::Control { on: true, .. }));
        guest.request(Cmd::Toggle);
        wait_event(
            &host,
            &|e| matches!(e, Event::Req { name, cmd: Cmd::Toggle, .. } if name == "Guest"),
        );

        // Host ending the room closes the guest cleanly.
        host.end();
        wait_event(&guest, &|e| matches!(e, Event::Closed(_)));
        drop(guest);
        drop(host);
        drop(relay);
    }

    #[test]
    fn portable_ws_loopback_host_and_guest_sync_state_requests_and_clean_end() {
        let relay = LocalRelay::bind(0).expect("bind loopback relay");
        let ep = ParsedEndpoint {
            secure: false,
            host: "127.0.0.1".to_owned(),
            port: relay.port(),
            path: "/jam".to_owned(),
        };
        let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(|| {});
        let code = new_code();

        let spawn_portable = |is_host: bool, name: &str| {
            let (tx, rx) = unbounded();
            let (out_tx, out_rx) = unbounded();
            let stop = Arc::new(AtomicBool::new(false));
            let ep_c = ep.clone();
            let code_c = code.clone();
            let name_c = name.to_owned();
            let stop_c = Arc::clone(&stop);
            let wake_c = Arc::clone(&wake);
            let handle = thread::spawn(move || {
                portable_ws::run_client(
                    ep_c,
                    code_c,
                    is_host,
                    name_c,
                    new_client_id(),
                    tx,
                    out_rx,
                    stop_c,
                    wake_c,
                );
            });
            (rx, out_tx, stop, handle)
        };

        let wait_ev = |rx: &Receiver<Event>, pred: &dyn Fn(&Event) -> bool| -> Event {
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut seen = Vec::new();
            while Instant::now() < deadline {
                if let Ok(ev) = rx.recv_timeout(Duration::from_millis(20)) {
                    if pred(&ev) {
                        return ev;
                    }
                    seen.push(format!("{ev:?}"));
                }
            }
            panic!("timed out waiting for portable_ws event; seen={seen:?}");
        };

        let (host_rx, host_tx, host_stop, host_h) = spawn_portable(true, "Host");
        wait_ev(&host_rx, &|e| matches!(e, Event::Welcome { .. }));

        let (guest_rx, guest_tx, guest_stop, guest_h) = spawn_portable(false, "Guest");
        wait_ev(&guest_rx, &|e| matches!(e, Event::Welcome { .. }));
        wait_ev(
            &host_rx,
            &|e| matches!(e, Event::Members { members, .. } if members.len() == 2),
        );

        let track = Track {
            id: "dQw4w9WgXcQ".to_owned(),
            title: "Portable Test".to_owned(),
            ..Default::default()
        };
        let mut st = serde_json::to_value(RoomState {
            queue: vec![track.clone()],
            index: 0,
            by: HashMap::new(),
            owner: HashMap::new(),
            entries: Vec::new(),
            vid: track.id,
            pos: 5_432,
            playing: true,
        })
        .unwrap();
        st["t"] = "state".into();
        let _ = host_tx.send(st);
        match wait_ev(&guest_rx, &|e| matches!(e, Event::State(..))) {
            Event::State(s, _) => {
                assert_eq!(s.vid, "dQw4w9WgXcQ");
                assert_eq!(s.pos, 5_432);
                assert!(s.playing);
            }
            _ => unreachable!(),
        }

        let _ = guest_tx.send(json!({ "t": "req", "cmd": Cmd::Toggle }));
        wait_ev(&guest_rx, &|e| matches!(e, Event::Notice(_)));

        let _ = host_tx.send(json!({ "t": "control", "on": true, "queue": true }));
        wait_ev(&guest_rx, &|e| matches!(e, Event::Control { on: true, .. }));
        let _ = guest_tx.send(json!({ "t": "req", "cmd": Cmd::Toggle }));
        wait_ev(
            &host_rx,
            &|e| matches!(e, Event::Req { name, cmd: Cmd::Toggle, .. } if name == "Guest"),
        );

        let _ = host_tx.send(json!({ "t": "end" }));
        wait_ev(&guest_rx, &|e| matches!(e, Event::Closed(_)));
        host_stop.store(true, Ordering::Release);
        guest_stop.store(true, Ordering::Release);
        let _ = host_h.join();
        let _ = guest_h.join();
        drop(relay);
    }

    #[test]
    fn portable_ws_codec_handles_masking_and_fragmented_frames() {
        assert_eq!(
            portable_ws::format_host_header("example.com", 443, true),
            "example.com"
        );
        assert_eq!(
            portable_ws::format_host_header("example.com", 80, false),
            "example.com"
        );
        assert_eq!(
            portable_ws::format_host_header("127.0.0.1", 8080, false),
            "127.0.0.1:8080"
        );
        assert_eq!(portable_ws::format_host_header("::1", 443, true), "[::1]");
        assert_eq!(
            portable_ws::format_host_header("[::1]", 9000, false),
            "[::1]:9000"
        );

        // Verify client frames are masked and decode back to the original payload.
        let mut wire = Vec::new();
        let payload = br#"{"t":"ping"}"#;
        portable_ws::write_client_ws_frame(&mut wire, 0x1, payload).unwrap();
        assert_eq!(wire[0], 0x81);
        assert_ne!(wire[1] & 0x80, 0);
        let stop = AtomicBool::new(false);
        let mut cursor = std::io::Cursor::new(wire);
        match portable_ws::read_server_ws_frame(&mut cursor, &stop).unwrap() {
            portable_ws::FrameRead::Frame {
                fin,
                opcode,
                payload: decoded,
            } => {
                assert!(fin);
                assert_eq!(opcode, 0x1);
                assert_eq!(decoded, payload);
            }
            portable_ws::FrameRead::Timeout => panic!("unexpected timeout"),
        }

        // Verify fragmented server text frames parse in sequence.
        let mut frag_wire = Vec::new();
        frag_wire.extend_from_slice(&[0x01, 5]);
        frag_wire.extend_from_slice(b"hello");
        frag_wire.extend_from_slice(&[0x80, 6]);
        frag_wire.extend_from_slice(b" world");
        let mut frag_cur = std::io::Cursor::new(frag_wire);
        let f1 = portable_ws::read_server_ws_frame(&mut frag_cur, &stop).unwrap();
        let f2 = portable_ws::read_server_ws_frame(&mut frag_cur, &stop).unwrap();
        let mut combined = Vec::new();
        match f1 {
            portable_ws::FrameRead::Frame {
                fin,
                opcode,
                payload,
            } => {
                assert!(!fin);
                assert_eq!(opcode, 0x1);
                combined.extend_from_slice(&payload);
            }
            portable_ws::FrameRead::Timeout => panic!("unexpected timeout"),
        }
        match f2 {
            portable_ws::FrameRead::Frame {
                fin,
                opcode,
                payload,
            } => {
                assert!(fin);
                assert_eq!(opcode, 0x0);
                combined.extend_from_slice(&payload);
            }
            portable_ws::FrameRead::Timeout => panic!("unexpected timeout"),
        }
        assert_eq!(combined, b"hello world");
    }
}
