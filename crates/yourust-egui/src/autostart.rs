//! Windows sign-in autostart backed by `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`.

use std::path::Path;

pub(crate) const AUTOSTART_ARG: &str = "--autostart";

#[cfg(windows)]
const RUN_SUBKEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
#[cfg(windows)]
const VALUE_NAME: &str = "YouRust";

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
            Self::Window => "window",
            Self::Minimized => "minimized",
            Self::Tray => "tray",
        }
    }

    pub fn from_key(k: &str) -> Self {
        if k == "open" {
            return Self::Window;
        }
        Self::ALL
            .into_iter()
            .find(|s| s.key() == k)
            .unwrap_or_default()
    }
}

/// Format the command line stored in the Windows Run key.
pub(crate) fn launch_command(exe: &Path) -> String {
    format!("\"{}\" {AUTOSTART_ARG}", exe.display())
}

fn has_autostart_arg<I, S>(args: I) -> bool
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    args.into_iter().any(|a| a.as_ref() == AUTOSTART_ARG)
}

#[cfg(any(windows, test))]
fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn launched() -> bool {
    has_autostart_arg(std::env::args().skip(1))
}

pub fn supported() -> bool {
    cfg!(windows)
}

#[cfg(windows)]
struct RegKeyGuard(windows::Win32::System::Registry::HKEY);

#[cfg(windows)]
impl Drop for RegKeyGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = windows::Win32::System::Registry::RegCloseKey(self.0);
        }
    }
}

#[cfg(windows)]
pub fn set(on: bool) -> anyhow::Result<()> {
    use anyhow::Context;
    use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
    use windows::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ, RegCreateKeyExW,
        RegDeleteValueW, RegOpenKeyExW, RegSetValueExW,
    };
    use windows::core::PCWSTR;

    let subkey = to_wide_null(RUN_SUBKEY);
    let value_name = to_wide_null(VALUE_NAME);

    if on {
        let exe = std::env::current_exe().context("resolve current executable path")?;
        let cmd = launch_command(&exe);
        let wide = to_wide_null(&cmd);
        let bytes =
            unsafe { std::slice::from_raw_parts(wide.as_ptr() as *const u8, wide.len() * 2) };

        let mut hkey = HKEY::default();
        let err = unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(subkey.as_ptr()),
                None,
                None,
                REG_OPTION_NON_VOLATILE,
                KEY_SET_VALUE,
                None,
                &mut hkey,
                None,
            )
        };
        if err != ERROR_SUCCESS {
            anyhow::bail!("RegCreateKeyExW failed with error {}", err.0);
        }
        let guard = RegKeyGuard(hkey);

        let err = unsafe {
            RegSetValueExW(
                guard.0,
                PCWSTR(value_name.as_ptr()),
                None,
                REG_SZ,
                Some(bytes),
            )
        };
        if err != ERROR_SUCCESS {
            anyhow::bail!("RegSetValueExW failed with error {}", err.0);
        }
        Ok(())
    } else {
        let mut hkey = HKEY::default();
        let err = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(subkey.as_ptr()),
                None,
                KEY_SET_VALUE,
                &mut hkey,
            )
        };
        if err == ERROR_FILE_NOT_FOUND {
            return Ok(());
        }
        if err != ERROR_SUCCESS {
            anyhow::bail!("RegOpenKeyExW failed with error {}", err.0);
        }
        let guard = RegKeyGuard(hkey);

        let err = unsafe { RegDeleteValueW(guard.0, PCWSTR(value_name.as_ptr())) };
        if err != ERROR_SUCCESS && err != ERROR_FILE_NOT_FOUND {
            anyhow::bail!("RegDeleteValueW failed with error {}", err.0);
        }
        Ok(())
    }
}

#[cfg(not(windows))]
pub fn set(_on: bool) -> anyhow::Result<()> {
    Err(anyhow::anyhow!("Autostart is only supported on Windows"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn start_key_roundtrip_and_fallback() {
        for mode in Start::ALL {
            assert_eq!(Start::from_key(mode.key()), mode);
        }
        assert_eq!(Start::Window.key(), "window");
        assert_eq!(Start::from_key("open"), Start::Window);
        assert_eq!(Start::from_key("unknown"), Start::Off);
        assert_eq!(Start::from_key(""), Start::Off);
    }

    #[test]
    fn launch_command_quotes_spaces_and_appends_arg() {
        let path = PathBuf::from(r"C:\Program Files\YouRust\yourust-egui.exe");
        assert_eq!(
            launch_command(&path),
            r#""C:\Program Files\YouRust\yourust-egui.exe" --autostart"#
        );
    }

    #[test]
    fn has_autostart_arg_matches_exact_flag() {
        assert!(has_autostart_arg(["--autostart"]));
        assert!(has_autostart_arg(["--foo", "--autostart", "--bar"]));
        assert!(!has_autostart_arg(["--autostart=1"]));
        assert!(!has_autostart_arg(["--exit-after", "3"]));
        assert!(!has_autostart_arg(std::iter::empty::<&str>()));
    }

    #[test]
    fn to_wide_null_encodes_unicode_and_terminates() {
        let wide = to_wide_null(r"C:\Nhạc\YouRust");
        assert_eq!(wide.last(), Some(&0));
        let decoded = String::from_utf16(&wide[..wide.len() - 1]).unwrap();
        assert_eq!(decoded, r"C:\Nhạc\YouRust");
    }

    #[test]
    fn supported_matches_windows_platform() {
        assert_eq!(supported(), cfg!(windows));
    }
}
