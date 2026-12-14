//! Minimal Discord Rich Presence client over the local IPC named pipe.
//!
//! Disabled by default; only used when the user enables it and provides a Discord
//! application client id. Talks only to the local Discord desktop client.

use serde_json::json;
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};

const OP_HANDSHAKE: u32 = 0;
const OP_FRAME: u32 = 1;
const MAX_FRAME_BYTES: u32 = 64 * 1024;

/// Activity shown on the user's Discord profile.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DiscordActivity {
    pub details: String,
    pub state: String,
    pub start_unix: Option<i64>,
    pub end_unix: Option<i64>,
    pub activity_type: Option<u8>,
    pub name: Option<String>,
    pub status_display_type: Option<u8>,
    pub details_url: Option<String>,
    pub state_url: Option<String>,
    pub large_image: Option<String>,
    pub large_text: Option<String>,
    pub large_url: Option<String>,
    pub small_image: Option<String>,
    pub small_text: Option<String>,
    pub buttons: Vec<(String, String)>,
}

/// Encodes one IPC frame: little-endian opcode, little-endian length, JSON payload.
pub fn encode_frame(opcode: u32, payload: &str) -> Vec<u8> {
    let bytes = payload.as_bytes();
    let mut out = Vec::with_capacity(8 + bytes.len());
    out.extend_from_slice(&opcode.to_le_bytes());
    out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(bytes);
    out
}

/// Discord requires 2..=128 characters for text fields.
fn clamp_field(s: &str) -> String {
    let mut out: String = s.trim().chars().take(128).collect();
    while out.chars().count() < 2 {
        out.push(' ');
    }
    out
}

/// Builds the handshake JSON payload.
pub fn handshake_payload(client_id: &str) -> String {
    json!({ "v": 1, "client_id": client_id }).to_string()
}

/// Builds a `SET_ACTIVITY` command payload (`None` clears the activity).
pub fn activity_payload(pid: u32, nonce: u64, activity: Option<&DiscordActivity>) -> String {
    let activity_json = activity.map(|a| {
        let mut obj = serde_json::Map::new();
        if let Some(kind) = a.activity_type {
            obj.insert("type".to_string(), json!(kind));
        }
        if let Some(name) = a.name.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            obj.insert(
                "name".to_string(),
                json!(name.chars().take(128).collect::<String>()),
            );
        }
        if let Some(display_type) = a.status_display_type {
            obj.insert("status_display_type".to_string(), json!(display_type));
        }
        obj.insert("details".to_string(), json!(clamp_field(&a.details)));
        obj.insert("state".to_string(), json!(clamp_field(&a.state)));
        if let Some(url) = a
            .details_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            obj.insert("details_url".to_string(), json!(url));
        }
        if let Some(url) = a
            .state_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            obj.insert("state_url".to_string(), json!(url));
        }
        if a.start_unix.is_some() || a.end_unix.is_some() {
            let mut ts = serde_json::Map::new();
            if let Some(s) = a.start_unix {
                ts.insert("start".to_string(), json!(s));
            }
            if let Some(e) = a.end_unix {
                ts.insert("end".to_string(), json!(e));
            }
            obj.insert("timestamps".to_string(), serde_json::Value::Object(ts));
        }
        let mut assets = serde_json::Map::new();
        if let Some(img) = a
            .large_image
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            assets.insert("large_image".to_string(), json!(img));
        }
        if let Some(txt) = a
            .large_text
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            assets.insert("large_text".to_string(), json!(clamp_field(txt)));
        }
        if let Some(url) = a
            .large_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            assets.insert("large_url".to_string(), json!(url));
        }
        if let Some(img) = a
            .small_image
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            assets.insert("small_image".to_string(), json!(img));
        }
        if let Some(txt) = a
            .small_text
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            assets.insert("small_text".to_string(), json!(clamp_field(txt)));
        }
        if !assets.is_empty() {
            obj.insert("assets".to_string(), serde_json::Value::Object(assets));
        }
        let buttons: Vec<serde_json::Value> = a
            .buttons
            .iter()
            .filter_map(|(label, url)| {
                let lbl: String = label.trim().chars().take(32).collect();
                let u = url.trim();
                (!lbl.is_empty() && !u.is_empty()).then(|| json!({ "label": lbl, "url": u }))
            })
            .take(2)
            .collect();
        if !buttons.is_empty() {
            obj.insert("buttons".to_string(), serde_json::Value::Array(buttons));
        }
        serde_json::Value::Object(obj)
    });
    json!({
        "cmd": "SET_ACTIVITY",
        "args": { "pid": pid, "activity": activity_json },
        "nonce": nonce.to_string(),
    })
    .to_string()
}

/// Discord IPC client over any duplex byte stream (the named pipe in production).
pub struct DiscordRpcClient<S: Read + Write> {
    stream: S,
    nonce: u64,
}

impl DiscordRpcClient<File> {
    /// Connects to the local Discord client (`\\.\pipe\discord-ipc-0..9`) and performs the handshake.
    pub fn connect(client_id: &str) -> io::Result<Self> {
        let mut last_err = io::Error::new(io::ErrorKind::NotFound, "Discord is not running");
        for idx in 0..10 {
            let path = format!(r"\\.\pipe\discord-ipc-{idx}");
            match OpenOptions::new().read(true).write(true).open(&path) {
                Ok(file) => return Self::with_stream(file, client_id),
                Err(err) => last_err = err,
            }
        }
        Err(last_err)
    }
}

impl<S: Read + Write> DiscordRpcClient<S> {
    /// Performs the handshake on an already-open stream.
    pub fn with_stream(stream: S, client_id: &str) -> io::Result<Self> {
        let mut client = Self { stream, nonce: 0 };
        client.write_frame(OP_HANDSHAKE, &handshake_payload(client_id))?;
        let (op, _payload) = client.read_frame()?;
        if op != OP_FRAME {
            return Err(io::Error::new(
                io::ErrorKind::ConnectionRefused,
                format!("Discord handshake rejected (opcode {op})"),
            ));
        }
        Ok(client)
    }

    /// Sets (or clears with `None`) the Rich Presence activity.
    pub fn set_activity(&mut self, activity: Option<&DiscordActivity>) -> io::Result<()> {
        self.nonce = self.nonce.wrapping_add(1);
        let payload = activity_payload(std::process::id(), self.nonce, activity);
        self.write_frame(OP_FRAME, &payload)?;
        let (op, _payload) = self.read_frame()?;
        if op != OP_FRAME {
            return Err(io::Error::new(
                io::ErrorKind::ConnectionAborted,
                format!("unexpected Discord opcode {op}"),
            ));
        }
        Ok(())
    }

    fn write_frame(&mut self, opcode: u32, payload: &str) -> io::Result<()> {
        self.stream.write_all(&encode_frame(opcode, payload))?;
        self.stream.flush()
    }

    fn read_frame(&mut self) -> io::Result<(u32, Vec<u8>)> {
        let mut header = [0u8; 8];
        self.stream.read_exact(&mut header)?;
        let op = u32::from_le_bytes([header[0], header[1], header[2], header[3]]);
        let len = u32::from_le_bytes([header[4], header[5], header[6], header[7]]);
        if len > MAX_FRAME_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Discord frame too large",
            ));
        }
        let mut payload = vec![0u8; len as usize];
        self.stream.read_exact(&mut payload)?;
        Ok((op, payload))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    struct MockPipe {
        incoming: Cursor<Vec<u8>>,
        written: Vec<u8>,
    }

    impl Read for MockPipe {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            self.incoming.read(buf)
        }
    }

    impl Write for MockPipe {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.written.extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn encodes_frames_little_endian() {
        let frame = encode_frame(1, "{}");
        assert_eq!(&frame[0..4], &1u32.to_le_bytes());
        assert_eq!(&frame[4..8], &2u32.to_le_bytes());
        assert_eq!(&frame[8..], b"{}");
    }

    #[test]
    fn builds_activity_payload_with_clamped_fields_and_timestamps() {
        let act = DiscordActivity {
            details: "A".to_string(),
            state: "x".repeat(300),
            start_unix: Some(1_700_000_000),
            end_unix: None,
            ..Default::default()
        };
        let raw = activity_payload(42, 7, Some(&act));
        let v: serde_json::Value = serde_json::from_str(&raw).expect("valid json");
        assert_eq!(v["cmd"], "SET_ACTIVITY");
        assert_eq!(v["nonce"], "7");
        assert_eq!(v["args"]["pid"], 42);
        assert_eq!(v["args"]["activity"]["details"], "A ");
        assert_eq!(
            v["args"]["activity"]["state"]
                .as_str()
                .map(|s| s.chars().count()),
            Some(128)
        );
        assert_eq!(v["args"]["activity"]["timestamps"]["start"], 1_700_000_000);

        let cleared: serde_json::Value =
            serde_json::from_str(&activity_payload(1, 1, None)).expect("valid json");
        assert!(cleared["args"]["activity"].is_null());
    }

    #[test]
    fn builds_rich_listening_payload_with_assets_and_buttons() {
        let act = DiscordActivity {
            details: "What is Love?".to_string(),
            state: "TWICE".to_string(),
            start_unix: Some(100),
            end_unix: Some(300),
            activity_type: Some(2),
            name: Some("YouRust".to_string()),
            status_display_type: Some(2),
            details_url: Some("https://music.youtube.com/watch?v=w4nihuYVTW0".to_string()),
            large_image: Some("https://lh3.googleusercontent.com/cover".to_string()),
            large_text: Some("What is Love?".to_string()),
            small_image: Some("https://lh3.googleusercontent.com/artist".to_string()),
            small_text: Some("TWICE".to_string()),
            buttons: vec![
                (
                    "Listen on YouTube Music".to_string(),
                    "https://music.youtube.com/watch?v=w4nihuYVTW0".to_string(),
                ),
                (
                    "Extra ignored?".to_string(),
                    "https://example.com/2".to_string(),
                ),
                (
                    "Third button".to_string(),
                    "https://example.com/3".to_string(),
                ),
            ],
            ..Default::default()
        };
        let raw = activity_payload(10, 2, Some(&act));
        let v: serde_json::Value = serde_json::from_str(&raw).expect("valid json");
        assert_eq!(v["args"]["activity"]["type"], 2);
        assert_eq!(v["args"]["activity"]["name"], "YouRust");
        assert_eq!(v["args"]["activity"]["status_display_type"], 2);
        assert_eq!(
            v["args"]["activity"]["assets"]["large_image"],
            "https://lh3.googleusercontent.com/cover"
        );
        assert_eq!(v["args"]["activity"]["assets"]["small_text"], "TWICE");
        assert_eq!(
            v["args"]["activity"]["buttons"].as_array().map(Vec::len),
            Some(2)
        );
    }

    #[test]
    fn performs_handshake_and_set_activity_over_mock_pipe() {
        let mut incoming = encode_frame(1, r#"{"cmd":"DISPATCH","evt":"READY"}"#);
        incoming.extend(encode_frame(1, r#"{"cmd":"SET_ACTIVITY"}"#));
        let pipe = MockPipe {
            incoming: Cursor::new(incoming),
            written: Vec::new(),
        };
        let mut client = DiscordRpcClient::with_stream(pipe, "123").expect("handshake ok");
        client
            .set_activity(Some(&DiscordActivity {
                details: "Song".to_string(),
                state: "Artist".to_string(),
                ..Default::default()
            }))
            .expect("activity ok");
        let written = &client.stream.written;
        assert_eq!(&written[0..4], &0u32.to_le_bytes());
        let hs_len = u32::from_le_bytes([written[4], written[5], written[6], written[7]]) as usize;
        let hs: serde_json::Value =
            serde_json::from_slice(&written[8..8 + hs_len]).expect("handshake json");
        assert_eq!(hs["client_id"], "123");
        assert_eq!(&written[8 + hs_len..12 + hs_len], &1u32.to_le_bytes());
    }

    #[test]
    fn rejects_handshake_close_frame() {
        let pipe = MockPipe {
            incoming: Cursor::new(encode_frame(2, r#"{"code":4000}"#)),
            written: Vec::new(),
        };
        assert!(DiscordRpcClient::with_stream(pipe, "bad").is_err());
    }
}
