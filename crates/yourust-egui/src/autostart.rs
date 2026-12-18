//! Autostart stub.

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Start {
    #[default]
    Off,
    Window,
    Minimized,
    Tray,
}

impl Start {
    pub const ALL: [Self; 4] = [Self::Off, Self::Window, Self::Minimized, Self::Tray];

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => crate::tr!("ui-off"),
            Self::Window => crate::tr!("settings-autostart-window"),
            Self::Minimized => crate::tr!("settings-autostart-minimized"),
            Self::Tray => crate::tr!("settings-autostart-tray"),
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Window => "open",
            Self::Minimized => "minimized",
            Self::Tray => "tray",
        }
    }

    pub fn from_key(k: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|s| s.key() == k)
            .unwrap_or_default()
    }
}

pub fn launched() -> bool {
    false
}

pub fn supported() -> bool {
    false
}

pub fn set(_on: bool) -> anyhow::Result<()> {
    Ok(())
}
