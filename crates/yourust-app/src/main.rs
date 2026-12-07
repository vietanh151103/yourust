use log::{error, warn};
use std::env;
use std::error::Error;
use std::io::{self, BufRead};
use std::path::PathBuf;
use std::sync::mpsc::RecvTimeoutError;
use std::thread;
use std::time::{Duration, Instant};
use yourust_app::config::AppConfig;
use yourust_app::logging::init_logging;
use yourust_app::ui::{run_gui, UiInitConfig};
use yourust_platform::{AppPaths, APP_NAME};
use yourust_player::{
    EndReason, PlaybackState, PlayerConfig, PlayerEvent, PlayerHandle, QueueItem,
};
use yourust_source::{MusicSource, TrackId, YtmClient};
use yourust_translit::ScriptKind;

enum CliAction {
    Run {
        config_path: Option<PathBuf>,
        play_urls: Vec<String>,
        play_secs: Option<u64>,
        volume_override: Option<u8>,
        yt_dlp_override: Option<PathBuf>,
        search_query: Option<String>,
        track_id: Option<String>,
        cache_dir: Option<PathBuf>,
        gui_play_url: Option<String>,
        gui_now_playing: bool,
        no_gui: bool,
    },
    PrintDefaultConfig,
    WriteDefaultConfig(PathBuf),
    ShowVersion,
    ShowHelp,
}

fn print_help() {
    println!(
        "{APP_NAME} ({} v{})\n\
         Usage:\n  \
           yourust [--config <path>] [--cache-dir <dir>] [--gui-now-playing]\n  \
           yourust --gui-play <url> [--gui-now-playing] [--volume <0-100>] [--cache-dir <dir>]\n  \
           yourust --play <url> [--play <url>...] [--play-secs <N>] [--volume <0-100>] [--yt-dlp <path>]\n  \
           yourust --search <query> [--cache-dir <dir>]\n  \
           yourust --track <video_id> [--cache-dir <dir>]\n  \
           yourust --print-default-config\n  \
           yourust --write-default-config <path>\n  \
           yourust --version | --help",
        env!("CARGO_PKG_NAME"),
        env!("CARGO_PKG_VERSION")
    );
}

fn parse_cli() -> Result<CliAction, Box<dyn Error>> {
    let mut args = env::args().skip(1);
    let mut config_path: Option<PathBuf> = None;
    let mut play_urls: Vec<String> = Vec::new();
    let mut play_secs: Option<u64> = None;
    let mut volume_override: Option<u8> = None;
    let mut yt_dlp_override: Option<PathBuf> = None;
    let mut search_query: Option<String> = None;
    let mut track_id: Option<String> = None;
    let mut cache_dir: Option<PathBuf> = None;
    let mut gui_play_url: Option<String> = None;
    let mut gui_now_playing = false;
    let mut no_gui = false;

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--version" | "-V" => return Ok(CliAction::ShowVersion),
            "--help" | "-h" => return Ok(CliAction::ShowHelp),
            "--print-default-config" => return Ok(CliAction::PrintDefaultConfig),
            "--write-default-config" => {
                let path = args
                    .next()
                    .ok_or("missing path argument for --write-default-config")?;
                return Ok(CliAction::WriteDefaultConfig(PathBuf::from(path)));
            }
            "--config" => {
                let path = args.next().ok_or("missing path argument for --config")?;
                config_path = Some(PathBuf::from(path));
            }
            "--play" => {
                let url = args.next().ok_or("missing URL argument for --play")?;
                play_urls.push(url);
            }
            "--play-secs" => {
                let raw = args.next().ok_or("missing seconds for --play-secs")?;
                play_secs = Some(raw.parse::<u64>()?);
            }
            "--volume" => {
                let raw = args.next().ok_or("missing 0-100 value for --volume")?;
                let parsed = raw.parse::<u8>()?.min(100);
                volume_override = Some(parsed);
            }
            "--yt-dlp" => {
                let raw = args.next().ok_or("missing path argument for --yt-dlp")?;
                yt_dlp_override = Some(PathBuf::from(raw));
            }
            "--search" => {
                let query = args.next().ok_or("missing query argument for --search")?;
                search_query = Some(query);
            }
            "--track" => {
                let id = args.next().ok_or("missing video ID for --track")?;
                track_id = Some(id);
            }
            "--cache-dir" => {
                let raw = args.next().ok_or("missing path argument for --cache-dir")?;
                cache_dir = Some(PathBuf::from(raw));
            }
            "--gui-play" => {
                let url = args.next().ok_or("missing URL argument for --gui-play")?;
                gui_play_url = Some(url);
            }
            "--gui-now-playing" => {
                gui_now_playing = true;
            }
            "--no-gui" => {
                no_gui = true;
            }
            other => {
                return Err(format!("unknown argument `{other}`; run with --help").into());
            }
        }
    }

    Ok(CliAction::Run {
        config_path,
        play_urls,
        play_secs,
        volume_override,
        yt_dlp_override,
        search_query,
        track_id,
        cache_dir,
        gui_play_url,
        gui_now_playing,
        no_gui,
    })
}

fn resolve_yt_dlp_path(explicit: Option<PathBuf>, config: &AppConfig) -> Option<PathBuf> {
    if let Some(p) = explicit {
        return Some(p);
    }
    if let Some(ref p) = config.playback.yt_dlp_path {
        return Some(p.clone());
    }
    let local_bin = PathBuf::from("bin").join("yt-dlp.exe");
    if local_bin.is_file() {
        return Some(local_bin);
    }
    None
}

fn print_player_event(ev: &PlayerEvent) {
    match ev {
        PlayerEvent::StateChanged(state) => println!("[event] StateChanged: {state:?}"),
        PlayerEvent::TrackStarted {
            item,
            duration_secs,
        } => {
            let title = item.title.as_deref().unwrap_or("<untitled>");
            match duration_secs {
                Some(d) => println!("[event] TrackStarted: {title} ({d:.1} s)"),
                None => println!("[event] TrackStarted: {title}"),
            }
        }
        PlayerEvent::Position {
            position_secs,
            duration_secs,
        } => match duration_secs {
            Some(d) => println!("[event] Position: {position_secs:.2} s / {d:.2} s"),
            None => println!("[event] Position: {position_secs:.2} s"),
        },
        PlayerEvent::VolumeChanged(v) => println!("[event] VolumeChanged: {v}%"),
        PlayerEvent::QueueChanged { len, current_index } => {
            println!("[event] QueueChanged: len={len}, current={current_index:?}");
        }
        PlayerEvent::TrackEnded { item, reason } => {
            let title = item
                .as_ref()
                .and_then(|i| i.title.as_deref())
                .unwrap_or("<none>");
            println!("[event] TrackEnded: {title} ({reason:?})");
        }
        PlayerEvent::Error(msg) => eprintln!("[event] Error: {msg}"),
    }
}

fn handle_interactive_line(line: &str, player: &PlayerHandle) -> bool {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return true;
    }
    let mut parts = trimmed.split_whitespace();
    let Some(cmd) = parts.next() else {
        return true;
    };

    match cmd {
        "q" | "quit" => return false,
        "p" | "pause" => {
            if let Err(err) = player.toggle_pause() {
                warn!("toggle_pause failed: {err}");
            }
        }
        "n" | "next" => {
            if let Err(err) = player.next() {
                warn!("next failed: {err}");
            }
        }
        "b" | "prev" => {
            if let Err(err) = player.previous() {
                warn!("previous failed: {err}");
            }
        }
        "+" => {
            if let Err(err) = player.seek_relative(5.0) {
                warn!("seek_relative failed: {err}");
            }
        }
        "-" => {
            if let Err(err) = player.seek_relative(-5.0) {
                warn!("seek_relative failed: {err}");
            }
        }
        "s" | "seek" => {
            if let Some(arg) = parts.next() {
                match arg.parse::<f64>() {
                    Ok(secs) => {
                        if let Err(err) = player.seek_absolute(secs) {
                            warn!("seek_absolute failed: {err}");
                        }
                    }
                    Err(_) => eprintln!("Usage: s <seconds>"),
                }
            } else {
                eprintln!("Usage: s <seconds>");
            }
        }
        "v" | "vol" => {
            if let Some(arg) = parts.next() {
                match arg.parse::<u8>() {
                    Ok(vol) => {
                        if let Err(err) = player.set_volume(vol) {
                            warn!("set_volume failed: {err}");
                        }
                    }
                    Err(_) => eprintln!("Usage: v <0-100>"),
                }
            } else {
                eprintln!("Usage: v <0-100>");
            }
        }
        _ => {
            println!("Commands: p (pause/resume), s <sec> (seek), +/- (seek 5s), v <0-100> (volume), n (next), b (prev), q (quit)");
        }
    }
    true
}

fn run_cli_playback(
    config: &AppConfig,
    play_urls: Vec<String>,
    play_secs: Option<u64>,
    volume_override: Option<u8>,
    yt_dlp_override: Option<PathBuf>,
) -> Result<(), Box<dyn Error>> {
    let player_cfg = PlayerConfig {
        initial_volume: volume_override.unwrap_or(config.playback.volume),
        yt_dlp_path: resolve_yt_dlp_path(yt_dlp_override, config),
        js_runtime: config.playback.js_runtime.clone(),
        cookie_file: None,
        audio_device_null: false,
    };

    let (mut player, events) = PlayerHandle::spawn(player_cfg)?;
    let items: Vec<QueueItem> = play_urls.into_iter().map(QueueItem::from_url).collect();
    player.set_queue(items, 0)?;

    if let Some(max_secs) = play_secs {
        let mut play_started_at: Option<Instant> = None;
        let load_deadline = Instant::now() + Duration::from_secs(30);

        loop {
            if let Some(t0) = play_started_at {
                if t0.elapsed() >= Duration::from_secs(max_secs) {
                    println!("Reached --play-secs={max_secs} s; shutting down player.");
                    break;
                }
            } else if Instant::now() >= load_deadline {
                player.shutdown();
                return Err("timed out waiting for playback to start (30 s)".into());
            }

            match events.recv_timeout(Duration::from_millis(150)) {
                Ok(ev) => {
                    print_player_event(&ev);
                    match ev {
                        PlayerEvent::StateChanged(PlaybackState::Playing) => {
                            if play_started_at.is_none() {
                                play_started_at = Some(Instant::now());
                            }
                        }
                        PlayerEvent::TrackEnded {
                            reason: EndReason::Error,
                            ..
                        } => {
                            player.shutdown();
                            return Err("playback ended with an error".into());
                        }
                        PlayerEvent::StateChanged(PlaybackState::Stopped)
                            if play_started_at.is_some() =>
                        {
                            break;
                        }
                        _ => {}
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
    } else {
        println!(
            "Interactive player CLI ready. Commands: p (pause/resume), s <sec>, +/-, v <0-100>, n, b, q"
        );
        let (line_tx, line_rx) = std::sync::mpsc::channel::<String>();
        thread::spawn(move || {
            let stdin = io::stdin();
            for line in stdin.lock().lines().map_while(Result::ok) {
                if line_tx.send(line).is_err() {
                    break;
                }
            }
        });

        loop {
            while let Ok(line) = line_rx.try_recv() {
                if !handle_interactive_line(&line, &player) {
                    player.shutdown();
                    return Ok(());
                }
            }

            match events.recv_timeout(Duration::from_millis(150)) {
                Ok(ev) => {
                    print_player_event(&ev);
                    if matches!(ev, PlayerEvent::Error(_)) {
                        error!("player reported an error");
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
    }

    player.shutdown();
    Ok(())
}

fn default_cli_cache_dir(explicit: Option<PathBuf>) -> PathBuf {
    explicit.unwrap_or_else(|| {
        PathBuf::from("target")
            .join("test-tmp")
            .join("cli-source-cache")
    })
}

fn default_gui_dirs(explicit: Option<PathBuf>) -> (PathBuf, PathBuf) {
    if let Some(dir) = explicit {
        return (dir.clone(), dir);
    }
    match AppPaths::from_env() {
        Ok(paths) => (paths.cache_dir, paths.data_dir),
        Err(_) => (
            PathBuf::from("target").join("cache"),
            PathBuf::from("target").join("data"),
        ),
    }
}

fn run_cli_search(query: &str, cache_dir: PathBuf) -> Result<(), Box<dyn Error>> {
    let client = YtmClient::new(cache_dir);

    let t1 = Instant::now();
    let first = client.search(query)?;
    let d1 = t1.elapsed();
    println!(
        "Search #1: tracks={}, albums={}, artists={}, from_cache={}, network_requests={}, elapsed={} ms",
        first.tracks.len(),
        first.albums.len(),
        first.artists.len(),
        first.from_cache,
        client.network_requests(),
        d1.as_millis()
    );
    for (idx, tr) in first.tracks.iter().take(5).enumerate() {
        let artists = if tr.artists.is_empty() {
            "<unknown>".to_string()
        } else {
            tr.artists.join(", ")
        };
        let dur = tr
            .duration_secs
            .map(|s| format!("{s}s"))
            .unwrap_or_else(|| "?".to_string());
        println!(
            "  {}. {} — {} [id={}, dur={}, thumbs={}]",
            idx + 1,
            tr.title,
            artists,
            tr.id.0,
            dur,
            tr.thumbnails.len()
        );
    }

    let t2 = Instant::now();
    let second = client.search(query)?;
    let d2 = t2.elapsed();
    println!(
        "Search #2 (repeat): tracks={}, from_cache={}, network_requests={}, elapsed={} ms",
        second.tracks.len(),
        second.from_cache,
        client.network_requests(),
        d2.as_millis()
    );

    Ok(())
}

fn run_cli_track(video_id: &str, cache_dir: PathBuf) -> Result<(), Box<dyn Error>> {
    let client = YtmClient::new(cache_dir);
    let detail = client.get_track(&TrackId(video_id.to_string()))?;
    println!(
        "Track: id={}, title={}, artists={}, duration={:?}s, playable={}, thumbs={}, network_requests={}",
        detail.id.0,
        detail.title,
        detail.artists.join(", "),
        detail.duration_secs,
        detail.is_playable,
        detail.thumbnails.len(),
        client.network_requests()
    );
    Ok(())
}

fn run() -> Result<(), Box<dyn Error>> {
    match parse_cli()? {
        CliAction::ShowVersion => {
            println!("{APP_NAME} {}", env!("CARGO_PKG_VERSION"));
        }
        CliAction::ShowHelp => {
            print_help();
        }
        CliAction::PrintDefaultConfig => {
            let text = AppConfig::default().to_toml_string()?;
            print!("{text}");
        }
        CliAction::WriteDefaultConfig(path) => {
            AppConfig::default().save_to_path(&path)?;
            println!("Wrote default configuration to {}", path.display());
        }
        CliAction::Run {
            config_path,
            play_urls,
            play_secs,
            volume_override,
            yt_dlp_override,
            search_query,
            track_id,
            cache_dir,
            gui_play_url,
            gui_now_playing,
            no_gui,
        } => {
            let mut config = match config_path {
                Some(path) => AppConfig::load_from_path(&path)?,
                None => AppConfig::default(),
            };
            if let Some(v) = volume_override {
                config.playback.volume = v;
            }
            let _filter = init_logging(config.general.log_level)?;

            if !play_urls.is_empty() {
                run_cli_playback(
                    &config,
                    play_urls,
                    play_secs,
                    volume_override,
                    yt_dlp_override,
                )?;
            } else if let Some(query) = search_query {
                run_cli_search(&query, default_cli_cache_dir(cache_dir))?;
            } else if let Some(id) = track_id {
                run_cli_track(&id, default_cli_cache_dir(cache_dir))?;
            } else if no_gui {
                println!(
                    "{APP_NAME} CLI ready (default_script={:?})",
                    ScriptKind::Latin
                );
            } else {
                let yt_dlp_path = resolve_yt_dlp_path(yt_dlp_override, &config);
                let (cache_dir, data_dir) = default_gui_dirs(cache_dir);
                let init = UiInitConfig {
                    app_config: config,
                    cache_dir,
                    data_dir,
                    yt_dlp_path,
                    autoplay_url: gui_play_url,
                    start_in_now_playing: gui_now_playing,
                };
                run_gui(init)?;
            }
        }
    }

    Ok(())
}

fn main() {
    if let Err(err) = run() {
        eprintln!("Error: {err}");
        std::process::exit(1);
    }
}
