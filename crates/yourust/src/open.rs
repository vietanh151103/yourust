//! External URL opener helper.

use std::ffi::OsStr;

pub const ORIG_XDG_SESSION_TYPE: &str = "YTM_ORIG_XDG_SESSION_TYPE";
pub const ORIG_GDK_BACKEND: &str = "YTM_ORIG_GDK_BACKEND";

pub fn url(target: impl AsRef<OsStr>) -> std::io::Result<()> {
    let target = target.as_ref();
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows::Win32::UI::Shell::ShellExecuteW;
        use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
        use windows::core::{PCWSTR, w};
        let wide: Vec<u16> = target.encode_wide().chain(std::iter::once(0)).collect();
        unsafe {
            ShellExecuteW(
                None,
                w!("open"),
                PCWSTR(wide.as_ptr()),
                None,
                None,
                SW_SHOWNORMAL,
            );
        }
        Ok(())
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(target)
            .spawn()
            .map(|_| ())
    }
    #[cfg(all(not(windows), not(target_os = "macos")))]
    {
        std::process::Command::new("xdg-open")
            .arg(target)
            .spawn()
            .map(|_| ())
    }
}

pub struct DrainLinks(pub egui::Context);

impl DrainLinks {
    pub fn take(&self) -> Vec<String> {
        Vec::new()
    }
}
