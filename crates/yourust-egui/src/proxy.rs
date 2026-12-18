//! Proxy settings stub.

use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Setting {
    #[default]
    System,
    Off,
    Custom(String),
}

impl Setting {
    pub fn label(&self) -> &'static str {
        match self {
            Setting::System if cfg!(windows) => crate::tr!("settings-proxy-use-system"),
            Setting::System => crate::tr!("settings-proxy-use-system-system"),
            Setting::Off => crate::tr!("settings-proxy-off"),
            Setting::Custom(_) => crate::tr!("settings-custom"),
        }
    }
}

static ACTIVE: Setting = Setting::System;

pub fn init(_data_dir: &Path) {}

pub fn active() -> &'static Setting {
    &ACTIVE
}

pub fn in_use() -> bool {
    false
}

pub fn load(_data_dir: &Path) -> Setting {
    Setting::System
}

pub fn save(_data_dir: &Path, _s: &Setting) -> anyhow::Result<()> {
    Ok(())
}

pub fn redact(u: &url::Url) -> String {
    u.to_string()
}

pub fn parse(s: &str) -> anyhow::Result<url::Url> {
    url::Url::parse(s).map_err(Into::into)
}

pub async fn test(_s: &Setting) -> anyhow::Result<std::time::Duration> {
    anyhow::bail!("Proxy testing is not wired yet")
}

pub fn system() -> Option<url::Url> {
    None
}
