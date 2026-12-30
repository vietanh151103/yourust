//! Audio output destination stub (local system output only; AirPlay/Chromecast not wired).

use crate::theme::icon;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    AirPlay,
    Chromecast,
}

impl Kind {
    pub const ALL: [Self; 2] = [Self::AirPlay, Self::Chromecast];

    pub fn label(self) -> &'static str {
        match self {
            Self::AirPlay => "AirPlay",
            Self::Chromecast => "Chromecast",
        }
    }

    pub fn icon(self) -> char {
        match self {
            Self::AirPlay => icon::RADIO,
            Self::Chromecast => icon::CAST,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Destination {
    Local(Option<String>),
    Remote { kind: Kind, members: Vec<String> },
}

impl Default for Destination {
    fn default() -> Self {
        Self::Local(None)
    }
}

impl Destination {
    pub fn parse(s: &str) -> Self {
        if s.is_empty() {
            Self::Local(None)
        } else {
            Self::Local(Some(s.to_owned()))
        }
    }

    pub fn speaker(r: &Receiver) -> Self {
        Self::Remote {
            kind: r.best(),
            members: vec![r.id.clone()],
        }
    }

    pub fn key(&self) -> String {
        match self {
            Self::Local(Some(id)) => id.clone(),
            Self::Local(None) | Self::Remote { .. } => String::new(),
        }
    }

    pub fn has(&self, id: &str) -> bool {
        match self {
            Self::Local(Some(cur)) => cur == id,
            Self::Remote { members, .. } => members.iter().any(|m| m == id),
            Self::Local(None) => false,
        }
    }

    pub fn is_remote(&self) -> bool {
        matches!(self, Self::Remote { .. })
    }

    pub fn kind(&self) -> Option<Kind> {
        match self {
            Self::Local(_) => None,
            Self::Remote { kind, .. } => Some(*kind),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Receiver {
    pub id: String,
    pub name: String,
}

impl Receiver {
    pub fn best(&self) -> Kind {
        Kind::Chromecast
    }

    pub fn supports(&self, _kind: Kind) -> bool {
        false
    }
}

pub fn set_allowed(_on: bool) {}

pub fn discover() {}

pub fn receivers() -> Vec<Receiver> {
    Vec::new()
}

pub fn shared_kind(_members: &[Receiver]) -> Option<Kind> {
    None
}

pub fn find_all(_members: &[String]) -> Option<Vec<Receiver>> {
    None
}
