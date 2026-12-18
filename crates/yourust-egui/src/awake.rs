//! Keep-awake stub.

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Keep {
    #[default]
    Never,
    Playing,
    Video,
}

impl Keep {
    pub const ALL: [Self; 3] = [Self::Never, Self::Playing, Self::Video];

    pub fn of(playing: bool, video: bool, keep_screen_on: bool) -> Self {
        if video {
            Self::Video
        } else if playing && keep_screen_on {
            Self::Playing
        } else {
            Self::Never
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Never => "Off",
            Self::Playing => "Playing",
            Self::Video => "Video",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::Never => "off",
            Self::Playing => "playing",
            Self::Video => "video",
        }
    }

    pub fn from_key(k: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|v| v.key() == k)
            .unwrap_or_default()
    }
}

#[derive(Default)]
pub struct Awake;

impl Awake {
    pub fn spawn() -> Option<Self> {
        Some(Self)
    }

    pub fn set(&mut self, _want: Keep) {}
}
