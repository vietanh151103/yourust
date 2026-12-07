mod webview_login;

use libmpv2::events::Event;
use libmpv2::Mpv;
use std::env;
use std::error::Error;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use webview_login::{app_local_data_dir, format_netscape_cookie_file, run_webview2_login};

struct CliArgs {
    url: String,
    bin_dir: PathBuf,
    play_secs: u64,
    cookies_override: Option<PathBuf>,
    self_test_mpv: bool,
}

struct TempCookieGuard {
    path: PathBuf,
}

impl TempCookieGuard {
    fn create(dir: &Path, content: &str) -> Result<Self, Box<dyn Error>> {
        let path = dir.join(format!("t0-temp-cookies-{}.txt", std::process::id()));
        let mut file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&path)?;
        file.write_all(content.as_bytes())?;
        file.sync_all()?;
        Ok(Self { path })
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempCookieGuard {
    fn drop(&mut self) {
        if self.path.exists() {
            // Overwrite with zeros before removing.
            if let Ok(meta) = fs::metadata(&self.path) {
                let zeros = vec![0u8; meta.len() as usize];
                let _ = fs::write(&self.path, zeros);
            }
            let _ = fs::remove_file(&self.path);
        }
    }
}

fn parse_args() -> Result<CliArgs, Box<dyn Error>> {
    let mut args = env::args().skip(1);
    let mut url: Option<String> = None;
    let mut bin_dir: Option<PathBuf> = None;
    let mut play_secs: u64 = 25;
    let mut cookies_override: Option<PathBuf> = None;
    let mut self_test_mpv = false;

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--self-test-mpv" => {
                self_test_mpv = true;
            }
            "--bin-dir" => {
                let value = args.next().ok_or("Missing value for --bin-dir <path>")?;
                bin_dir = Some(PathBuf::from(value));
            }
            "--play-secs" => {
                let value = args
                    .next()
                    .ok_or("Missing value for --play-secs <seconds>")?;
                play_secs = value.parse::<u64>()?;
            }
            "--cookies" => {
                let value = args
                    .next()
                    .ok_or("Missing value for --cookies <path-to-cookies.txt>")?;
                cookies_override = Some(PathBuf::from(value));
            }
            "--help" | "-h" => {
                return Err(
                    "Usage: yourust-t0-poc <youtube-music-url> [--bin-dir <dir>] [--play-secs <N>] [--cookies <file>]"
                        .into(),
                );
            }
            other if !other.starts_with('-') && url.is_none() => {
                url = Some(other.to_string());
            }
            other => {
                return Err(format!("Unexpected argument: {other}").into());
            }
        }
    }

    let url = if self_test_mpv {
        String::new()
    } else {
        url.ok_or(
            "Missing track URL. Usage: yourust-t0-poc <youtube-music-url> [--bin-dir <dir>] [--play-secs <N>]",
        )?
    };

    let resolved_bin_dir = match bin_dir {
        Some(dir) => dir,
        None => env::current_dir()?.join("bin"),
    };

    Ok(CliArgs {
        url,
        bin_dir: resolved_bin_dir,
        play_secs,
        cookies_override,
        self_test_mpv,
    })
}

fn format_ytdl_raw_options(cookie_path: &Path) -> Result<String, Box<dyn Error>> {
    let raw = cookie_path
        .to_str()
        .ok_or("Cookie file path is not valid UTF-8")?;
    if raw.contains(',') || raw.contains('=') {
        Ok(format!("cookies=[{raw}],no-playlist=,js-runtimes=node"))
    } else {
        Ok(format!("cookies={raw},no-playlist=,js-runtimes=node"))
    }
}

struct ProcessRamMb {
    working_set_mb: f64,
    private_mb: f64,
}

#[cfg(windows)]
fn current_process_ram_mb() -> Option<ProcessRamMb> {
    use std::mem::{size_of, zeroed};
    use windows::Win32::System::ProcessStatus::{
        K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
    };
    use windows::Win32::System::Threading::GetCurrentProcess;

    unsafe {
        let mut pmc: PROCESS_MEMORY_COUNTERS_EX = zeroed();
        pmc.cb = size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
        let ok = K32GetProcessMemoryInfo(
            GetCurrentProcess(),
            (&mut pmc as *mut PROCESS_MEMORY_COUNTERS_EX).cast::<PROCESS_MEMORY_COUNTERS>(),
            pmc.cb,
        );
        if ok.as_bool() {
            Some(ProcessRamMb {
                working_set_mb: pmc.WorkingSetSize as f64 / (1024.0 * 1024.0),
                private_mb: pmc.PrivateUsage as f64 / (1024.0 * 1024.0),
            })
        } else {
            None
        }
    }
}

#[cfg(not(windows))]
fn current_process_ram_mb() -> Option<ProcessRamMb> {
    None
}

fn read_str_prop(mpv: &Mpv, name: &str) -> String {
    mpv.get_property::<String>(name)
        .unwrap_or_else(|_| "<unavailable>".to_string())
}

fn read_f64_prop(mpv: &Mpv, name: &str) -> Option<f64> {
    mpv.get_property::<f64>(name).ok()
}

fn read_i64_prop(mpv: &Mpv, name: &str) -> Option<i64> {
    mpv.get_property::<i64>(name).ok()
}

fn check_yt_dlp_formats(
    yt_dlp: &Path,
    cookie_file: &Path,
    url: &str,
) -> Result<(), Box<dyn Error>> {
    println!("\n=== [1/2] Checking available audio formats via yt-dlp -F ===");
    let _ = std::io::stdout().flush();
    let output = Command::new(yt_dlp)
        .arg("--no-playlist")
        .arg("--js-runtimes")
        .arg("node")
        .arg("--cookies")
        .arg(cookie_file)
        .arg("-F")
        .arg(url)
        .output()?;

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);

    if !stderr.trim().is_empty() {
        for line in stderr.lines() {
            if line.contains("WARNING:") || line.contains("ERROR:") {
                println!("yt-dlp: {line}");
            }
        }
    }

    if !output.status.success() {
        eprintln!("yt-dlp -F exited with status: {}", output.status);
        if !stderr.trim().is_empty() {
            eprintln!("yt-dlp stderr:\n{stderr}");
        }
        return Err("yt-dlp -F failed".into());
    }

    for line in stdout.lines() {
        if line.contains("ID ")
            || line.starts_with("---")
            || line.contains("audio only")
            || line.contains("Premium")
            || line.contains("DRC")
        {
            println!("{line}");
        }
    }

    let meta_out = Command::new(yt_dlp)
        .arg("--no-playlist")
        .arg("--js-runtimes")
        .arg("node")
        .arg("--cookies")
        .arg(cookie_file)
        .arg("--print")
        .arg("title=%(title)s | duration=%(duration)ss | uploader=%(uploader)s")
        .arg(url)
        .output()?;

    if meta_out.status.success() {
        let meta = String::from_utf8_lossy(&meta_out.stdout);
        println!("Metadata: {}", meta.trim());
    }
    let _ = std::io::stdout().flush();

    Ok(())
}

fn print_stream_metrics(mpv: &Mpv, latency: Duration, label: &str) {
    let title = read_str_prop(mpv, "media-title");
    let codec = read_str_prop(mpv, "audio-codec-name");
    let file_format = read_str_prop(mpv, "file-format");
    let bitrate_bps = read_f64_prop(mpv, "audio-bitrate");
    let sample_rate = read_i64_prop(mpv, "audio-params/samplerate");
    let channels = read_i64_prop(mpv, "audio-params/channel-count");
    let duration = read_f64_prop(mpv, "duration");
    let time_pos = read_f64_prop(mpv, "time-pos");
    let ram = current_process_ram_mb();

    println!("\n--- YouRust T0 Playback Metrics ({label}) ---");
    println!("Title:        {title}");
    println!("Latency:      {:.2} s", latency.as_secs_f64());
    println!("File format:  {file_format}");
    println!("Audio codec:  {codec}");
    match bitrate_bps {
        Some(bps) => println!("Bitrate:      {:.1} kbps ({:.0} bps)", bps / 1000.0, bps),
        None => println!("Bitrate:      <unavailable>"),
    }
    match (sample_rate, channels) {
        (Some(sr), Some(ch)) => println!("Audio params: {sr} Hz, {ch} ch"),
        _ => println!("Audio params: <unavailable>"),
    }
    match (time_pos, duration) {
        (Some(pos), Some(dur)) => println!("Position/Dur: {pos:.1} s / {dur:.1} s"),
        (_, Some(dur)) => println!("Duration:     {dur:.1} s"),
        _ => println!("Duration:     <unavailable>"),
    }
    match ram {
        Some(r) => println!(
            "Process RAM:  {:.1} MB WorkingSet / {:.1} MB Private",
            r.working_set_mb, r.private_mb
        ),
        None => println!("Process RAM:  <unavailable>"),
    }
    println!("----------------------------------------------");
}

fn play_with_libmpv(
    yt_dlp: &Path,
    cookie_file: &Path,
    url: &str,
    play_secs: u64,
) -> Result<(), Box<dyn Error>> {
    println!("\n=== [2/2] Starting playback via libmpv2 + yt-dlp ===");
    let _ = std::io::stdout().flush();
    let raw_opts = format_ytdl_raw_options(cookie_file)?;
    let yt_dlp_str = yt_dlp
        .to_str()
        .ok_or("yt-dlp.exe path is not valid UTF-8")?;
    let script_opts = format!("ytdl_hook-ytdl_path={yt_dlp_str}");

    let mpv = Mpv::with_initializer(|init| {
        init.set_option("load-scripts", "yes")?;
        init.set_option("ytdl", "yes")?;
        init.set_option("video", "no")?;
        init.set_option("ytdl-format", "bestaudio")?;
        init.set_option("script-opts", script_opts.as_str())?;
        init.set_option("ytdl-raw-options", raw_opts.as_str())?;
        init.set_option("terminal", "no")?;
        Ok(())
    })?;

    let start = Instant::now();
    mpv.command("loadfile", &[url, "replace"])?;

    let mut started_at: Option<Instant> = None;
    let mut printed_early = false;
    let mut printed_steady = false;
    let max_load_wait = Duration::from_secs(40);

    loop {
        if let Some(t0) = started_at {
            let elapsed = t0.elapsed();
            if !printed_early && elapsed >= Duration::from_secs(4) {
                print_stream_metrics(&mpv, t0.duration_since(start), "t+4s");
                printed_early = true;
            }
            if !printed_steady && play_secs >= 15 && elapsed >= Duration::from_secs(14) {
                print_stream_metrics(&mpv, t0.duration_since(start), "t+14s");
                printed_steady = true;
            }
            if elapsed >= Duration::from_secs(play_secs) {
                if !printed_early {
                    print_stream_metrics(&mpv, t0.duration_since(start), "final");
                }
                println!("Sample playback finished ({play_secs} s). Stopping mpv.");
                break;
            }
        } else if start.elapsed() >= max_load_wait {
            return Err("Timed out waiting for playback to start (40 s).".into());
        }

        if let Some(ev) = mpv.wait_event(0.25) {
            match ev {
                Ok(Event::PlaybackRestart) => {
                    if started_at.is_none() {
                        let now = Instant::now();
                        started_at = Some(now);
                        println!(
                            "Playback started in {:.2} s.",
                            now.duration_since(start).as_secs_f64()
                        );
                    }
                }
                Ok(Event::EndFile(reason)) => {
                    if started_at.is_none() {
                        return Err(format!("Playback ended before starting: {reason:?}").into());
                    }
                    println!("Track ended: {reason:?}");
                    break;
                }
                Ok(_) => {}
                Err(err) => {
                    return Err(format!("mpv event error: {err}").into());
                }
            }
        }
    }

    let _ = mpv.command("quit", &[]);
    Ok(())
}

fn run() -> Result<(), Box<dyn Error>> {
    let cli = parse_args()?;

    if cli.self_test_mpv {
        let yt_dlp_path = cli.bin_dir.join("yt-dlp.exe");
        let yt_dlp_str = yt_dlp_path.to_str().unwrap_or("yt-dlp.exe");
        let script_opts = format!("ytdl_hook-ytdl_path={yt_dlp_str}");
        let mpv = Mpv::with_initializer(|init| {
            init.set_option("load-scripts", "yes")?;
            init.set_option("ytdl", "yes")?;
            init.set_option("video", "no")?;
            init.set_option("ytdl-format", "bestaudio")?;
            init.set_option("script-opts", script_opts.as_str())?;
            init.set_option("ytdl-raw-options", "no-playlist=,js-runtimes=node")?;
            init.set_option("terminal", "no")?;
            Ok(())
        })?;
        let version = read_str_prop(&mpv, "mpv-version");
        let ram = current_process_ram_mb();
        println!("libmpv self-test OK: {version}");
        if let Some(r) = ram {
            println!(
                "Idle RAM after libmpv init (with ytdl_hook): {:.1} MB WorkingSet / {:.1} MB Private",
                r.working_set_mb, r.private_mb
            );
        }
        let _ = mpv.command("quit", &[]);
        return Ok(());
    }

    let yt_dlp_path = cli.bin_dir.join("yt-dlp.exe");
    if !yt_dlp_path.is_file() {
        return Err(format!("yt-dlp.exe not found at {}", yt_dlp_path.display()).into());
    }

    let _temp_guard: Option<TempCookieGuard>;
    let cookie_path: PathBuf;

    if let Some(existing) = cli.cookies_override {
        if !existing.is_file() {
            return Err("Provided --cookies file does not exist.".into());
        }
        _temp_guard = None;
        cookie_path = existing;
    } else {
        let local_data = app_local_data_dir()?;
        let webview_dir = local_data.join("t0-webview");
        println!("Opening isolated WebView2 login window for YouTube Music...");
        println!("Please sign in with your test account in the window.");
        let cookies = run_webview2_login(&webview_dir)?;
        println!(
            "WebView2 closed and isolated profile deleted. Captured {} relevant cookies (values not logged).",
            cookies.len()
        );
        let _ = std::io::stdout().flush();
        let netscape_text = format_netscape_cookie_file(&cookies);
        let guard = TempCookieGuard::create(&local_data, &netscape_text)?;
        cookie_path = guard.path().to_path_buf();
        _temp_guard = Some(guard);
    }

    check_yt_dlp_formats(&yt_dlp_path, &cookie_path, &cli.url)?;
    play_with_libmpv(&yt_dlp_path, &cookie_path, &cli.url, cli.play_secs)?;

    drop(_temp_guard);
    println!("Temporary cookie file securely wiped and removed.");
    Ok(())
}

fn main() {
    if let Err(err) = run() {
        eprintln!("Error: {err}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_options_handles_standard_and_comma_paths() {
        let normal = Path::new(r"C:\Users\Test\AppData\Local\yourust\cookies.txt");
        assert_eq!(
            format_ytdl_raw_options(normal).expect("valid utf8"),
            r"cookies=C:\Users\Test\AppData\Local\yourust\cookies.txt,no-playlist=,js-runtimes=node"
        );

        let with_comma = Path::new(r"C:\Users\A,B\cookies.txt");
        assert_eq!(
            format_ytdl_raw_options(with_comma).expect("valid utf8"),
            r"cookies=[C:\Users\A,B\cookies.txt],no-playlist=,js-runtimes=node"
        );
    }
}
