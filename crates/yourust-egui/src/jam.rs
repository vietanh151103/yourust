//! Listen together ("Jam") stub (relay client not wired in this build).

use std::collections::HashMap;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender, unbounded};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::model::Track;

pub const ALPHABET: &str = "ABCDEFGHJKMNPQRSTUVWXYZ23456789";
pub const CODE_LEN: usize = 6;

pub fn share_link(code: &str) -> String {
    format!("yourust://jam/{code}")
}

pub fn new_code() -> String {
    "AAAAAA".to_owned()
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

#[derive(Clone, Debug, Deserialize)]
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
        use std::sync::atomic::{AtomicU64, Ordering};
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

pub struct Jam {
    pub code: String,
    rx: Receiver<Event>,
    out_tx: Sender<Value>,
}

impl Jam {
    pub fn start(
        _backend: &crate::backend::Backend,
        code: String,
        _host: bool,
        _name: String,
    ) -> Self {
        let (tx, rx) = unbounded();
        let (out_tx, _out_rx) = unbounded();
        let _ = tx.send(Event::Closed(
            "Listen together is not implemented yet".into(),
        ));
        Self { code, rx, out_tx }
    }

    #[cfg(test)]
    pub fn test_connection() -> (Self, impl FnMut() -> Vec<Value>) {
        let (_tx, rx) = unbounded();
        let (out_tx, out_rx) = unbounded();
        let jam = Self {
            code: "TEST00".into(),
            rx,
            out_tx,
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
            .send(serde_json::json!({ "t": "control", "on": on, "queue": queue }));
    }

    pub fn request(&self, cmd: Cmd) {
        let _ = self
            .out_tx
            .send(serde_json::json!({ "t": "req", "cmd": cmd }));
    }

    pub fn end(&self) {
        let _ = self.out_tx.send(serde_json::json!({ "t": "end" }));
    }

    pub fn leave(&self) {
        let _ = self.out_tx.send(serde_json::json!({ "t": "bye" }));
    }
}

impl Drop for Jam {
    fn drop(&mut self) {
        self.leave();
    }
}
