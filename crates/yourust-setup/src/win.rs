//! Windows integration helpers for `yourust-setup`: MessageBox prompts, per-user paths,
//! Desktop/Start Menu `.lnk` shortcuts, Uninstall registry entry, and uninstaller self-cleanup.

use std::path::{Path, PathBuf};

#[cfg(windows)]
const UNINSTALL_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\YouRust";

pub fn default_install_dir() -> Result<PathBuf, String> {
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        return Ok(PathBuf::from(local).join("Programs").join("YouRust"));
    }
    Err("không tìm thấy biến môi trường LOCALAPPDATA".to_owned())
}

#[cfg(windows)]
pub fn show_info(title: &str, msg: &str) {
    use windows::core::HSTRING;
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONINFORMATION, MB_OK};
    // SAFETY: Valid NUL-terminated UTF-16 strings passed synchronously to MessageBoxW.
    unsafe {
        MessageBoxW(
            HWND::default(),
            &HSTRING::from(msg),
            &HSTRING::from(title),
            MB_OK | MB_ICONINFORMATION,
        );
    }
}

#[cfg(not(windows))]
pub fn show_info(_title: &str, _msg: &str) {}

#[cfg(windows)]
pub fn show_error(title: &str, msg: &str) {
    use windows::core::HSTRING;
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK};
    // SAFETY: Valid NUL-terminated UTF-16 strings passed synchronously to MessageBoxW.
    unsafe {
        MessageBoxW(
            HWND::default(),
            &HSTRING::from(msg),
            &HSTRING::from(title),
            MB_OK | MB_ICONERROR,
        );
    }
}

#[cfg(not(windows))]
pub fn show_error(_title: &str, _msg: &str) {}

#[cfg(windows)]
pub fn ask_yes_no(title: &str, msg: &str) -> bool {
    use windows::core::HSTRING;
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, IDYES, MB_ICONQUESTION, MB_YESNO};
    // SAFETY: Valid NUL-terminated UTF-16 strings passed synchronously to MessageBoxW.
    let res = unsafe {
        MessageBoxW(
            HWND::default(),
            &HSTRING::from(msg),
            &HSTRING::from(title),
            MB_YESNO | MB_ICONQUESTION,
        )
    };
    res == IDYES
}

#[cfg(not(windows))]
pub fn ask_yes_no(_title: &str, _msg: &str) -> bool {
    false
}

#[cfg(windows)]
pub fn ask_retry_cancel(title: &str, msg: &str) -> bool {
    use windows::core::HSTRING;
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        MessageBoxW, IDRETRY, MB_ICONWARNING, MB_RETRYCANCEL,
    };
    // SAFETY: Valid NUL-terminated UTF-16 strings passed synchronously to MessageBoxW.
    let res = unsafe {
        MessageBoxW(
            HWND::default(),
            &HSTRING::from(msg),
            &HSTRING::from(title),
            MB_RETRYCANCEL | MB_ICONWARNING,
        )
    };
    res == IDRETRY
}

#[cfg(not(windows))]
pub fn ask_retry_cancel(_title: &str, _msg: &str) -> bool {
    false
}

#[cfg(windows)]
fn known_folder(id: &windows_core::GUID) -> Option<PathBuf> {
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{SHGetKnownFolderPath, KF_FLAG_DEFAULT};
    // SAFETY: `SHGetKnownFolderPath` allocates a wide string freed via `CoTaskMemFree`.
    unsafe {
        let raw = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
        let path = raw.to_string().ok().map(PathBuf::from);
        CoTaskMemFree(Some(raw.0.cast()));
        path
    }
}

#[cfg(windows)]
pub fn desktop_shortcut_path() -> Option<PathBuf> {
    use windows::Win32::UI::Shell::FOLDERID_Desktop;
    Some(known_folder(&FOLDERID_Desktop)?.join("YouRust.lnk"))
}

#[cfg(not(windows))]
pub fn desktop_shortcut_path() -> Option<PathBuf> {
    None
}

#[cfg(windows)]
pub fn start_menu_shortcut_path() -> Option<PathBuf> {
    use windows::Win32::UI::Shell::FOLDERID_Programs;
    Some(known_folder(&FOLDERID_Programs)?.join("YouRust.lnk"))
}

#[cfg(not(windows))]
pub fn start_menu_shortcut_path() -> Option<PathBuf> {
    None
}

#[cfg(windows)]
pub fn create_shortcut(
    lnk_path: &Path,
    target_exe: &Path,
    work_dir: &Path,
    icon_path: &Path,
    description: &str,
) -> Result<(), String> {
    use windows::core::{Interface, HSTRING};
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, IPersistFile, CLSCTX_INPROC_SERVER,
        COINIT_APARTMENTTHREADED,
    };
    use windows::Win32::UI::Shell::{
        IShellLinkW, SHChangeNotify, ShellLink, SHCNE_CREATE, SHCNF_PATHW,
    };

    if let Some(parent) = lnk_path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("không tạo được thư mục shortcut: {e}"))?;
    }

    // SAFETY: Initializes STA COM (tolerating RPC_E_CHANGED_MODE if already initialized) and
    // creates a standard ShellLink object owned exclusively in this function.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)
            .map_err(|e| format!("CoCreateInstance ShellLink lỗi: {e}"))?;
        link.SetPath(&HSTRING::from(target_exe.as_os_str()))
            .map_err(|e| format!("IShellLinkW::SetPath lỗi: {e}"))?;
        link.SetWorkingDirectory(&HSTRING::from(work_dir.as_os_str()))
            .map_err(|e| format!("IShellLinkW::SetWorkingDirectory lỗi: {e}"))?;
        link.SetIconLocation(&HSTRING::from(icon_path.as_os_str()), 0)
            .map_err(|e| format!("IShellLinkW::SetIconLocation lỗi: {e}"))?;
        link.SetDescription(&HSTRING::from(description))
            .map_err(|e| format!("IShellLinkW::SetDescription lỗi: {e}"))?;

        let persist: IPersistFile = link
            .cast()
            .map_err(|e| format!("query IPersistFile lỗi: {e}"))?;
        persist
            .Save(&HSTRING::from(lnk_path.as_os_str()), true)
            .map_err(|e| format!("IPersistFile::Save {} lỗi: {e}", lnk_path.display()))?;

        let wide = HSTRING::from(lnk_path.as_os_str());
        SHChangeNotify(SHCNE_CREATE, SHCNF_PATHW, Some(wide.as_ptr().cast()), None);
    }
    Ok(())
}

#[cfg(not(windows))]
pub fn create_shortcut(
    _lnk_path: &Path,
    _target_exe: &Path,
    _work_dir: &Path,
    _icon_path: &Path,
    _description: &str,
) -> Result<(), String> {
    Ok(())
}

#[cfg(windows)]
fn set_reg_sz(
    hkey: windows::Win32::System::Registry::HKEY,
    name: &str,
    val: &str,
) -> Result<(), String> {
    use windows::core::HSTRING;
    use windows::Win32::System::Registry::{RegSetValueExW, REG_SZ};

    let mut utf16: Vec<u16> = val.encode_utf16().collect();
    utf16.push(0);
    let bytes: &[u8] =
        // SAFETY: `utf16` is a valid aligned `Vec<u16>` alive across the synchronous call.
        unsafe { std::slice::from_raw_parts(utf16.as_ptr().cast::<u8>(), utf16.len() * 2) };
    // SAFETY: `hkey` is an open registry key with write access.
    let err = unsafe { RegSetValueExW(hkey, &HSTRING::from(name), 0, REG_SZ, Some(bytes)) };
    err.ok()
        .map_err(|e| format!("RegSetValueExW({name}) lỗi: {e}"))
}

#[cfg(windows)]
fn set_reg_dword(
    hkey: windows::Win32::System::Registry::HKEY,
    name: &str,
    val: u32,
) -> Result<(), String> {
    use windows::core::HSTRING;
    use windows::Win32::System::Registry::{RegSetValueExW, REG_DWORD};

    let bytes = val.to_le_bytes();
    // SAFETY: `hkey` is an open registry key with write access.
    let err = unsafe { RegSetValueExW(hkey, &HSTRING::from(name), 0, REG_DWORD, Some(&bytes)) };
    err.ok()
        .map_err(|e| format!("RegSetValueExW({name}) lỗi: {e}"))
}

#[cfg(windows)]
pub fn register_uninstall(
    install_dir: &Path,
    uninstaller_exe: &Path,
    icon_path: &Path,
    version: &str,
    estimated_kb: u32,
) -> Result<(), String> {
    use windows::core::{HSTRING, PCWSTR};
    use windows::Win32::System::Registry::{
        RegCloseKey, RegCreateKeyExW, HKEY, HKEY_CURRENT_USER, KEY_WRITE, REG_OPTION_NON_VOLATILE,
    };

    let mut hkey = HKEY::default();
    // SAFETY: Creates/opens HKCU per-user Uninstall key without requiring admin elevation.
    let err = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            &HSTRING::from(UNINSTALL_SUBKEY),
            0,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE,
            None,
            &mut hkey,
            None,
        )
    };
    err.ok()
        .map_err(|e| format!("RegCreateKeyExW Uninstall lỗi: {e}"))?;

    let uninstall_cmd = format!("\"{}\" --uninstall", uninstaller_exe.display());
    let install_loc = install_dir.display().to_string();
    let icon_str = icon_path.display().to_string();

    let res = (|| {
        set_reg_sz(hkey, "DisplayName", "YouRust")?;
        set_reg_sz(hkey, "DisplayVersion", version)?;
        set_reg_sz(hkey, "Publisher", "YouRust (Personal Project)")?;
        set_reg_sz(hkey, "InstallLocation", &install_loc)?;
        set_reg_sz(hkey, "DisplayIcon", &icon_str)?;
        set_reg_sz(hkey, "UninstallString", &uninstall_cmd)?;
        set_reg_dword(hkey, "EstimatedSize", estimated_kb)?;
        set_reg_dword(hkey, "NoModify", 1)?;
        set_reg_dword(hkey, "NoRepair", 1)?;
        Ok(())
    })();

    // SAFETY: `hkey` was successfully opened above.
    unsafe {
        let _ = RegCloseKey(hkey);
    }
    res
}

#[cfg(not(windows))]
pub fn register_uninstall(
    _install_dir: &Path,
    _uninstaller_exe: &Path,
    _icon_path: &Path,
    _version: &str,
    _estimated_kb: u32,
) -> Result<(), String> {
    Ok(())
}

#[cfg(windows)]
pub fn unregister_uninstall() -> Result<(), String> {
    use windows::core::HSTRING;
    use windows::Win32::Foundation::ERROR_FILE_NOT_FOUND;
    use windows::Win32::System::Registry::{RegDeleteTreeW, HKEY_CURRENT_USER};

    // SAFETY: Removes per-user HKCU Uninstall entry if present.
    let err = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(UNINSTALL_SUBKEY)) };
    if err.is_ok() || err == ERROR_FILE_NOT_FOUND {
        Ok(())
    } else {
        Err(format!("RegDeleteTreeW lỗi: {}", err.to_hresult()))
    }
}

#[cfg(not(windows))]
pub fn unregister_uninstall() -> Result<(), String> {
    Ok(())
}

#[cfg(windows)]
pub fn schedule_self_delete(uninstaller_exe: &Path, install_dir: &Path) {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let exe_str = uninstaller_exe.display().to_string().replace('"', "");
    let dir_str = install_dir.display().to_string().replace('"', "");
    let raw = format!(
        "/C \"ping 127.0.0.1 -n 3 >NUL & del /F /Q \"{exe_str}\" & rmdir \"{dir_str}\" 2>NUL\""
    );
    let _ = Command::new("cmd.exe")
        .raw_arg(raw)
        .current_dir(std::env::temp_dir())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn();
}

#[cfg(not(windows))]
pub fn schedule_self_delete(_uninstaller_exe: &Path, _install_dir: &Path) {}
