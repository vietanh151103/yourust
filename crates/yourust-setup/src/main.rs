//! Native single-file Windows installer & uninstaller for YouRust (`yourust-egui`).

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod sha256;
mod win;
mod zip;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const APP_EXE_NAME: &str = "yourust-egui.exe";
const UNINSTALL_EXE_NAME: &str = "Uninstall-YouRust.exe";
const ICON_NAME: &str = "yourust.ico";

const PAYLOAD_FILES: &[&str] = &[
    "yourust-egui.exe",
    "libmpv-2.dll",
    "WebView2Loader.dll",
    "yt-dlp.exe",
    "yourust.ico",
    "config.example.toml",
    "README.txt",
    "SHA256SUMS.txt",
];

#[derive(Debug, Default, PartialEq, Eq)]
struct CliArgs {
    silent: bool,
    uninstall: bool,
    no_shortcuts: bool,
    no_registry: bool,
    no_launch: bool,
    dir: Option<PathBuf>,
}

fn parse_args(args: impl Iterator<Item = String>) -> Result<CliArgs, String> {
    let mut out = CliArgs::default();
    let mut iter = args;
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--silent" | "/S" | "/silent" => out.silent = true,
            "--uninstall" => out.uninstall = true,
            "--no-shortcuts" => out.no_shortcuts = true,
            "--no-registry" => out.no_registry = true,
            "--no-launch" => out.no_launch = true,
            "--dir" => {
                let val = iter
                    .next()
                    .filter(|v| !v.trim().is_empty())
                    .ok_or_else(|| "thiếu đường dẫn sau tham số --dir".to_owned())?;
                out.dir = Some(PathBuf::from(val));
            }
            other if other.starts_with("--dir=") => {
                let val = other.trim_start_matches("--dir=").trim();
                if val.is_empty() {
                    return Err("đường dẫn --dir= bị rỗng".to_owned());
                }
                out.dir = Some(PathBuf::from(val));
            }
            other => return Err(format!("tham số không hợp lệ: {other}")),
        }
    }
    Ok(out)
}

fn wait_until_writable(app_exe: &Path, silent: bool) -> Result<(), String> {
    loop {
        if !app_exe.exists() {
            return Ok(());
        }
        match fs::OpenOptions::new().write(true).open(app_exe) {
            Ok(_) => return Ok(()),
            Err(err) => {
                if silent {
                    return Err(format!(
                        "Không ghi đè được {} vì YouRust đang chạy: {err}",
                        app_exe.display()
                    ));
                }
                let retry = win::ask_retry_cancel(
                    "Cài đặt YouRust",
                    "YouRust đang chạy trên máy.\n\nVui lòng thoát hẳn YouRust (chuột phải biểu tượng ở khay hệ thống -> Thoát) rồi bấm Retry để tiếp tục.",
                );
                if !retry {
                    return Err("Đã hủy cài đặt vì ứng dụng đang chạy.".to_owned());
                }
            }
        }
    }
}

fn dir_size_kb(files: &[PathBuf]) -> u32 {
    let bytes: u64 = files
        .iter()
        .filter_map(|p| fs::metadata(p).ok().map(|m| m.len()))
        .sum();
    u32::try_from((bytes / 1024).max(1)).unwrap_or(u32::MAX)
}

fn run_install(opts: &CliArgs) -> Result<(), String> {
    let install_dir = match &opts.dir {
        Some(dir) => dir.clone(),
        None => win::default_install_dir()?,
    };

    if !opts.silent {
        let prompt = format!(
            "Cài đặt YouRust v{} vào:\n{}\n\n\
            Trình cài đặt sẽ:\n\
            • Giải nén ứng dụng và thư viện phát nhạc\n\
            • Tạo lối tắt trên Desktop và Start Menu\n\
            • Đăng ký mục gỡ cài đặt trong Windows Apps\n\
            • Mở YouRust ngay sau khi cài xong\n\n\
            Bạn có muốn tiếp tục?",
            env!("CARGO_PKG_VERSION"),
            install_dir.display()
        );
        if !win::ask_yes_no("Cài đặt YouRust", &prompt) {
            return Ok(());
        }
    }

    let current_exe = std::env::current_exe()
        .map_err(|e| format!("không xác định được đường dẫn tệp cài đặt: {e}"))?;
    let exe_bytes = fs::read(&current_exe)
        .map_err(|e| format!("không đọc được tệp cài đặt {}: {e}", current_exe.display()))?;
    let (stub_end, payload_zip) = zip::read_embedded_payload(&exe_bytes)?;

    let app_exe = install_dir.join(APP_EXE_NAME);
    wait_until_writable(&app_exe, opts.silent)?;

    let extracted = zip::extract_zip(payload_zip, &install_dir)?;

    let uninstaller_exe = install_dir.join(UNINSTALL_EXE_NAME);
    fs::write(&uninstaller_exe, &exe_bytes[..stub_end]).map_err(|e| {
        format!(
            "không ghi được trình gỡ cài đặt {}: {e}",
            uninstaller_exe.display()
        )
    })?;

    let icon_path = install_dir.join(ICON_NAME);
    let shortcut_icon = if icon_path.exists() {
        icon_path.as_path()
    } else {
        app_exe.as_path()
    };

    if !opts.no_shortcuts {
        if let Some(desktop) = win::desktop_shortcut_path() {
            win::create_shortcut(
                &desktop,
                &app_exe,
                &install_dir,
                shortcut_icon,
                "YouRust — Nghe nhạc YouTube Music",
            )?;
        }
        if let Some(programs) = win::start_menu_shortcut_path() {
            win::create_shortcut(
                &programs,
                &app_exe,
                &install_dir,
                shortcut_icon,
                "YouRust — Nghe nhạc YouTube Music",
            )?;
        }
    }

    if !opts.no_registry {
        win::register_uninstall(
            &install_dir,
            &uninstaller_exe,
            shortcut_icon,
            env!("CARGO_PKG_VERSION"),
            dir_size_kb(&extracted),
        )?;
    }

    if !opts.no_launch {
        Command::new(&app_exe)
            .current_dir(&install_dir)
            .spawn()
            .map_err(|e| format!("đã cài xong nhưng không mở được {}: {e}", app_exe.display()))?;
    }

    Ok(())
}

fn run_uninstall(opts: &CliArgs) -> Result<(), String> {
    let current_exe = std::env::current_exe()
        .map_err(|e| format!("không xác định được đường dẫn trình gỡ cài đặt: {e}"))?;
    let install_dir = match &opts.dir {
        Some(dir) => dir.clone(),
        None => current_exe
            .parent()
            .map(Path::to_path_buf)
            .ok_or_else(|| "không xác định được thư mục cài đặt".to_owned())?,
    };

    if !opts.silent {
        let prompt = format!(
            "Gỡ cài đặt YouRust khỏi:\n{}\n\n\
            (Dữ liệu tài khoản và cài đặt cá nhân trong AppData vẫn được giữ nguyên.)\n\
            Bạn có chắc chắn muốn gỡ?",
            install_dir.display()
        );
        if !win::ask_yes_no("Gỡ cài đặt YouRust", &prompt) {
            return Ok(());
        }
    }

    let app_exe = install_dir.join(APP_EXE_NAME);
    wait_until_writable(&app_exe, opts.silent)?;

    if !opts.no_shortcuts {
        if let Some(desktop) = win::desktop_shortcut_path() {
            let _ = fs::remove_file(desktop);
        }
        if let Some(programs) = win::start_menu_shortcut_path() {
            let _ = fs::remove_file(programs);
        }
    }

    if !opts.no_registry {
        let _ = win::unregister_uninstall();
    }

    for name in PAYLOAD_FILES {
        let path = install_dir.join(name);
        if path.exists() {
            fs::remove_file(&path)
                .map_err(|e| format!("không xóa được {}: {e}", path.display()))?;
        }
    }

    let uninstaller_exe = install_dir.join(UNINSTALL_EXE_NAME);
    let running_self = fs::canonicalize(&current_exe)
        .ok()
        .zip(fs::canonicalize(&uninstaller_exe).ok())
        .is_some_and(|(a, b)| a == b);

    if running_self {
        win::schedule_self_delete(&uninstaller_exe, &install_dir);
    } else {
        let _ = fs::remove_file(&uninstaller_exe);
        let _ = fs::remove_dir(&install_dir);
    }

    if !opts.silent {
        win::show_info("Gỡ cài đặt YouRust", "Đã gỡ cài đặt YouRust hoàn tất.");
    }
    Ok(())
}

fn main() {
    let opts = match parse_args(std::env::args().skip(1)) {
        Ok(o) => o,
        Err(err) => {
            win::show_error("Cài đặt YouRust", &err);
            std::process::exit(2);
        }
    };

    let res = if opts.uninstall {
        run_uninstall(&opts)
    } else {
        run_install(&opts)
    };

    if let Err(err) = res {
        if !opts.silent {
            win::show_error("YouRust Setup", &err);
        } else {
            eprintln!("yourust-setup error: {err}");
        }
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_install_and_uninstall_cli_flags() {
        let args = parse_args(
            [
                "--silent",
                "--dir",
                r"C:\Temp\YouRust",
                "--no-shortcuts",
                "--no-registry",
                "--no-launch",
            ]
            .into_iter()
            .map(str::to_owned),
        )
        .expect("parse install flags");
        assert_eq!(
            args,
            CliArgs {
                silent: true,
                uninstall: false,
                no_shortcuts: true,
                no_registry: true,
                no_launch: true,
                dir: Some(PathBuf::from(r"C:\Temp\YouRust")),
            }
        );

        let uninstall = parse_args(
            ["--uninstall", "--dir=D:\\Apps\\YouRust"]
                .into_iter()
                .map(str::to_owned),
        )
        .expect("parse uninstall flags");
        assert!(uninstall.uninstall);
        assert_eq!(uninstall.dir, Some(PathBuf::from(r"D:\Apps\YouRust")));
        assert!(parse_args(["--unknown".to_owned()].into_iter()).is_err());
    }
}
