//! Shazam song recognition stub (desktop audio capture not wired yet).

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::model::Track;

pub const BARS: usize = 24;

#[derive(Clone, Debug, PartialEq)]
pub struct Heard {
    pub title: String,
    pub artist: String,
}

#[derive(Clone)]
pub enum Phase {
    Listening { hearing: bool },
    Identifying,
    Found(Box<Track>),
    Unsure(Heard),
    NoMatch,
    Failed(Problem),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Problem {
    Unsupported,
    HeadsetOutput,
    NoDevice,
    NothingPlaying,
    DeviceChanged,
    Offline,
    NoAnswer,
    RateLimited(Instant),
}

#[derive(Default)]
pub struct Recognizer {
    phase: Mutex<Option<Phase>>,
}

impl Recognizer {
    pub fn new() -> Arc<Self> {
        Arc::default()
    }

    pub fn phase(&self) -> Option<Phase> {
        self.phase.lock().unwrap().clone()
    }

    pub fn bars(&self) -> [f32; BARS] {
        [0.0; BARS]
    }

    pub fn busy(&self) -> bool {
        false
    }

    pub fn close(&self) {
        *self.phase.lock().unwrap() = None;
    }

    pub fn start(self: &Arc<Self>, _rt: &crate::backend::Backend, _skip: Duration) -> bool {
        *self.phase.lock().unwrap() = Some(Phase::Failed(Problem::Unsupported));
        true
    }
}
