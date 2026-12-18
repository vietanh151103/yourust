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
use yourust_app::stream_backend::build_fast_resolve_backend;
use yourust_app::ui::{run_gui, UiInitConfig};
use yourust_app::updater::{
    check_latest_release, current_yt_dlp_version, download_and_install_update,
};
use yourust_lyrics::{LyricEffectPreset, LyricsService, TrackQuery};
use yourust_platform::{AppPaths, APP_NAME};
use yourust_player::{
    EndReason, MediaMode, PlaybackState, PlayerConfig, PlayerEvent, PlayerHandle, QueueItem,
};
use yourust_source::{MusicSource, TrackId, YtmClient};
use yourust_translit::ScriptKind;

struct CliRunOptions {
    config_path: Option<PathBuf>,
    play_urls: Vec<String>,
    prefetch_urls: Vec<String>,
    start_in_video: bool,
    yt_dlp_only: bool,
    play_secs: Option<u64>,
    volume_override: Option<u8>,
    yt_dlp_override: Option<PathBuf>,
    search_query: Option<String>,
    track_id: Option<String>,
    counterpart_id: Option<String>,
    lyrics_title: Option<String>,
    lyrics_artist: Option<String>,
    lyrics_duration: Option<u32>,
    lyrics_track_id: Option<String>,
    lyrics_provider: Option<String>,
    cache_dir: Option<PathBuf>,
    gui_play_url: Option<String>,
    gui_now_playing: bool,
    gui_preset: Option<LyricEffectPreset>,
    gui_demo_lyrics: bool,
    no_system_integration: bool,
    start_in_tray: bool,
    gui_mini: bool,
    gui_exit_after: Option<u64>,
    no_gui: bool,
}

enum CliAction {
    Run(Box<CliRunOptions>),
    PrintDefaultConfig,
    WriteDefaultConfig(PathBuf),
    CheckYtDlpUpdate,
    UpdateYtDlp(Option<PathBuf>),
    ShowVersion,
    ShowHelp,
}

fn print_help() {
    println!(
        "{APP_NAME} ({} v{})\n\
         Usage:\n  \
           yourust [--config <path>] [--cache-dir <dir>] [--gui-now-playing] [--start-in-tray] [--gui-mini] [--no-system-integration]\n  \
           yourust --gui-play <url> [--gui-now-playing] [--gui-preset <full|light|off>] [--gui-demo-lyrics] [--volume <0-100>] [--cache-dir <dir>]\n  \
           yourust --play <url> [--play <url>...] [--prefetch <url>...] [--video] [--yt-dlp-only] [--play-secs <N>] [--volume <0-100>] [--yt-dlp <path>] [--cache-dir <dir>]\n  \
           yourust --search <query> [--cache-dir <dir>]\n  \
           yourust --track <video_id> [--cache-dir <dir>]\n  \
           yourust --counterpart <video_id> [--title <title>] [--artist <artist>] [--duration <secs>] [--cache-dir <dir>]\n  \
           yourust --lyrics-test <title> --artist <artist> [--duration <secs>] [--track-id <video_id>] [--lyrics-provider <name>] [--cache-dir <dir>]\n  \
           yourust --check-yt-dlp-update\n  \
           yourust --update-yt-dlp [--yt-dlp <dest-path>]\n  \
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
    let mut prefetch_urls: Vec<String> = Vec::new();
    let mut start_in_video = false;
    let mut yt_dlp_only = false;
    let mut play_secs: Option<u64> = None;
    let mut volume_override: Option<u8> = None;
    let mut yt_dlp_override: Option<PathBuf> = None;
    let mut search_query: Option<String> = None;
    let mut track_id: Option<String> = None;
    let mut counterpart_id: Option<String> = None;
    let mut lyrics_title: Option<String> = None;
    let mut lyrics_artist: Option<String> = None;
    let mut lyrics_duration: Option<u32> = None;
    let mut lyrics_track_id: Option<String> = None;
    let mut lyrics_provider: Option<String> = None;
    let mut cache_dir: Option<PathBuf> = None;
    let mut gui_play_url: Option<String> = None;
    let mut gui_now_playing = false;
    let mut gui_preset: Option<LyricEffectPreset> = None;
    let mut gui_demo_lyrics = false;
    let mut no_system_integration = false;
    let mut start_in_tray = false;
    let mut gui_mini = false;
    let mut gui_exit_after: Option<u64> = None;
    let mut check_yt_dlp = false;
    let mut update_yt_dlp = false;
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
            "--check-yt-dlp-update" => {
                check_yt_dlp = true;
            }
            "--update-yt-dlp" => {
                update_yt_dlp = true;
            }
            "--config" => {
                let path = args.next().ok_or("missing path argument for --config")?;
                config_path = Some(PathBuf::from(path));
            }
            "--play" => {
                let url = args.next().ok_or("missing URL argument for --play")?;
                play_urls.push(url);
            }
            "--prefetch" => {
                let url = args.next().ok_or("missing URL argument for --prefetch")?;
                prefetch_urls.push(url);
            }
            "--video" => {
                start_in_video = true;
            }
            "--yt-dlp-only" => {
                yt_dlp_only = true;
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
            "--counterpart" => {
                let id = args.next().ok_or("missing video ID for --counterpart")?;
                counterpart_id = Some(id);
            }
            "--title" => {
                let title = args.next().ok_or("missing title for --title")?;
                lyrics_title = Some(title);
            }
            "--lyrics-test" => {
                let title = args.next().ok_or("missing title for --lyrics-test")?;
                lyrics_title = Some(title);
            }
            "--artist" => {
                let artist = args.next().ok_or("missing artist for --artist")?;
                lyrics_artist = Some(artist);
            }
            "--duration" => {
                let raw = args.next().ok_or("missing seconds for --duration")?;
                lyrics_duration = Some(raw.parse::<u32>()?);
            }
            "--track-id" => {
                let id = args.next().ok_or("missing video ID for --track-id")?;
                lyrics_track_id = Some(id);
            }
            "--lyrics-provider" => {
                let name = args
                    .next()
                    .ok_or("missing provider name for --lyrics-provider")?;
                lyrics_provider = Some(name);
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
            "--gui-preset" => {
                let raw = args
                    .next()
                    .ok_or("missing preset value for --gui-preset (expected full|light|off)")?;
                gui_preset = Some(match raw.to_ascii_lowercase().as_str() {
                    "full" => LyricEffectPreset::Full,
                    "light" => LyricEffectPreset::Light,
                    "off" => LyricEffectPreset::Off,
                    _ => {
                        return Err(format!(
                            "invalid --gui-preset `{raw}`; expected full, light, or off"
                        )
                        .into())
                    }
                });
            }
            "--gui-demo-lyrics" => {
                gui_demo_lyrics = true;
            }
            "--no-system-integration" => {
                no_system_integration = true;
            }
            "--start-in-tray" => {
                start_in_tray = true;
            }
            "--gui-mini" => {
                gui_mini = true;
            }
            "--gui-exit-after" => {
                let raw = args
                    .next()
                    .ok_or("missing seconds argument for --gui-exit-after")?;
                gui_exit_after = Some(raw.parse::<u64>()?);
            }
            "--no-gui" => {
                no_gui = true;
            }
            other => {
                return Err(format!("unknown argument `{other}`; run with --help").into());
            }
        }
    }

    if update_yt_dlp {
        return Ok(CliAction::UpdateYtDlp(yt_dlp_override));
    }
    if check_yt_dlp {
        return Ok(CliAction::CheckYtDlpUpdate);
    }

    Ok(CliAction::Run(Box::new(CliRunOptions {
        config_path,
        play_urls,
        prefetch_urls,
        start_in_video,
        yt_dlp_only,
        play_secs,
        volume_override,
        yt_dlp_override,
        search_query,
        track_id,
        counterpart_id,
        lyrics_title,
        lyrics_artist,
        lyrics_duration,
        lyrics_track_id,
        lyrics_provider,
        cache_dir,
        gui_play_url,
        gui_now_playing,
        gui_preset,
        gui_demo_lyrics,
        no_system_integration,
        start_in_tray,
        gui_mini,
        gui_exit_after,
        no_gui,
    })))
}

fn resolve_yt_dlp_from_roots(
    explicit: Option<PathBuf>,
    config: &AppConfig,
    data_dir: Option<&std::path::Path>,
    exe_dir: Option<&std::path::Path>,
    cwd: Option<&std::path::Path>,
) -> Option<PathBuf> {
    if let Some(p) = explicit {
        return Some(p);
    }
    if let Some(ref p) = config.playback.yt_dlp_path {
        return Some(p.clone());
    }
    let mut candidates = Vec::new();
    if let Some(d) = data_dir {
        candidates.push(d.join("bin").join("yt-dlp.exe"));
    }
    if let Some(dir) = exe_dir {
        candidates.push(dir.join("yt-dlp.exe"));
        candidates.push(dir.join("bin").join("yt-dlp.exe"));
    }
    if let Some(dir) = cwd {
        candidates.push(dir.join("bin").join("yt-dlp.exe"));
    }
    candidates.into_iter().find(|p| p.is_file())
}

fn resolve_yt_dlp_path(explicit: Option<PathBuf>, config: &AppConfig) -> Option<PathBuf> {
    let data_dir = AppPaths::from_env().ok().map(|p| p.data_dir);
    let exe_dir = env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|parent| parent.to_path_buf()));
    let cwd = env::current_dir().ok();
    resolve_yt_dlp_from_roots(
        explicit,
        config,
        data_dir.as_deref(),
        exe_dir.as_deref(),
        cwd.as_deref(),
    )
}

fn load_effective_config(
    explicit_path: Option<PathBuf>,
) -> Result<(AppConfig, Option<PathBuf>), Box<dyn Error>> {
    if let Some(path) = explicit_path {
        return Ok((AppConfig::load_from_path(&path)?, Some(path)));
    }
    if let Some(exe_dir) = env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
    {
        let portable_cfg = exe_dir.join("config.toml");
        if portable_cfg.is_file() {
            return Ok((
                AppConfig::load_from_path(&portable_cfg)?,
                Some(portable_cfg),
            ));
        }
    }
    if let Ok(paths) = AppPaths::from_env() {
        let user_cfg = paths.config_file();
        if user_cfg.is_file() {
            return Ok((AppConfig::load_from_path(&user_cfg)?, Some(user_cfg)));
        }
        return Ok((AppConfig::default(), Some(user_cfg)));
    }
    Ok((AppConfig::default(), None))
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
        PlayerEvent::QueueChanged {
            len, current_index, ..
        } => {
            println!("[event] QueueChanged: len={len}, current={current_index:?}");
        }
        PlayerEvent::RepeatOnceConsumed => {}
        PlayerEvent::QueueRetained { .. } => {}
        PlayerEvent::TrackEnded { item, reason } => {
            let title = item
                .as_ref()
                .and_then(|i| i.title.as_deref())
                .unwrap_or("<none>");
            println!("[event] TrackEnded: {title} ({reason:?})");
        }
        PlayerEvent::StreamResolved {
            via,
            elapsed_ms,
            from_cache,
        } => {
            println!(
                "[metric] StreamResolved: via={via} elapsed={elapsed_ms} ms cache={from_cache}"
            );
        }
        PlayerEvent::MediaModeChanged(mode) => {
            println!("[event] MediaModeChanged: {mode:?}");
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

struct CliPlaybackArgs {
    play_urls: Vec<String>,
    prefetch_urls: Vec<String>,
    start_in_video: bool,
    yt_dlp_only: bool,
    play_secs: Option<u64>,
    volume_override: Option<u8>,
    yt_dlp_override: Option<PathBuf>,
    cache_dir: PathBuf,
}

fn run_cli_playback(config: &AppConfig, args: CliPlaybackArgs) -> Result<(), Box<dyn Error>> {
    let CliPlaybackArgs {
        play_urls,
        prefetch_urls,
        start_in_video,
        yt_dlp_only,
        play_secs,
        volume_override,
        yt_dlp_override,
        cache_dir,
    } = args;
    let player_cfg = PlayerConfig {
        initial_volume: volume_override.unwrap_or(config.playback.volume),
        yt_dlp_path: resolve_yt_dlp_path(yt_dlp_override, config),
        js_runtime: config.playback.js_runtime.clone(),
        cookie_file: None,
        audio_device_null: false,
        audio_only: false,
        initial_audio_device: None,
        cache_dir: Some(cache_dir),
        enable_prefetch: true,
        high_quality: true,
    };

    let (mut player, events) = if yt_dlp_only {
        PlayerHandle::spawn(player_cfg)?
    } else {
        PlayerHandle::spawn_with_backend(
            player_cfg.clone(),
            build_fast_resolve_backend(&player_cfg),
        )?
    };
    let mut current_mode = if start_in_video {
        player.set_media_mode(MediaMode::Video)?;
        MediaMode::Video
    } else {
        MediaMode::Audio
    };
    if !prefetch_urls.is_empty() {
        player.prefetch_urls(prefetch_urls)?;
        thread::sleep(Duration::from_millis(150));
    }
    let items: Vec<QueueItem> = play_urls.into_iter().map(QueueItem::from_url).collect();
    let mut track_load_t0 = Some(Instant::now());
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
                            if let Some(load_t0) = track_load_t0.take() {
                                println!(
                                    "[metric] Track playback started in {} ms",
                                    load_t0.elapsed().as_millis()
                                );
                            }
                            if play_started_at.is_none() {
                                play_started_at = Some(Instant::now());
                            }
                        }
                        PlayerEvent::TrackEnded {
                            reason: EndReason::Eof,
                            ..
                        } => {
                            track_load_t0 = Some(Instant::now());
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
            "Interactive player CLI ready. Commands: p (pause/resume), s <sec>, +/-, v <0-100>, m (audio/video), n, b, q"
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
                let cmd = line.trim();
                if cmd == "n" || cmd == "next" || cmd == "b" || cmd == "prev" {
                    track_load_t0 = Some(Instant::now());
                } else if cmd == "m" || cmd == "mode" {
                    let next = match current_mode {
                        MediaMode::Audio => MediaMode::Video,
                        MediaMode::Video => MediaMode::Audio,
                    };
                    current_mode = next;
                    track_load_t0 = Some(Instant::now());
                    if let Err(err) = player.set_media_mode(next) {
                        warn!("set_media_mode failed: {err}");
                    }
                    continue;
                }
                if !handle_interactive_line(&line, &player) {
                    player.shutdown();
                    return Ok(());
                }
            }

            match events.recv_timeout(Duration::from_millis(150)) {
                Ok(ev) => {
                    print_player_event(&ev);
                    match ev {
                        PlayerEvent::StateChanged(PlaybackState::Playing) => {
                            if let Some(load_t0) = track_load_t0.take() {
                                println!(
                                    "[metric] Track playback started in {} ms",
                                    load_t0.elapsed().as_millis()
                                );
                            }
                        }
                        PlayerEvent::MediaModeChanged(mode) => {
                            current_mode = mode;
                        }
                        PlayerEvent::TrackEnded {
                            reason: EndReason::Eof,
                            ..
                        } => {
                            track_load_t0 = Some(Instant::now());
                        }
                        PlayerEvent::Error(_) => {
                            error!("player reported an error");
                        }
                        _ => {}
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

fn run_cli_counterpart(
    video_id: &str,
    title: Option<&str>,
    artist: Option<&str>,
    duration_secs: Option<u32>,
    cache_dir: PathBuf,
) -> Result<(), Box<dyn Error>> {
    let client = YtmClient::new(cache_dir);
    let t1 = Instant::now();
    let first =
        client.resolve_counterpart(&TrackId(video_id.to_string()), title, artist, duration_secs)?;
    let d1 = t1.elapsed().as_millis();
    match &first {
        Some(cp) => println!(
            "Counterpart #1: source_id={}, video_id={:?}, audio_id={:?}, via={}, network_requests={}, elapsed={} ms",
            cp.source_id,
            cp.video_id,
            cp.audio_id,
            cp.via,
            client.network_requests(),
            d1
        ),
        None => println!(
            "Counterpart #1: source_id={video_id}, match=none, network_requests={}, elapsed={} ms",
            client.network_requests(),
            d1
        ),
    }

    let t2 = Instant::now();
    let second =
        client.resolve_counterpart(&TrackId(video_id.to_string()), title, artist, duration_secs)?;
    let d2 = t2.elapsed().as_millis();
    println!(
        "Counterpart #2 (cache): matched={}, video_id={:?}, network_requests={}, elapsed={} ms",
        second.is_some(),
        second.as_ref().and_then(|c| c.video_id.as_deref()),
        client.network_requests(),
        d2
    );
    Ok(())
}

fn run_cli_lyrics(
    title: &str,
    artist: &str,
    duration_secs: Option<u32>,
    track_id: Option<String>,
    provider: Option<String>,
    cache_dir: PathBuf,
) -> Result<(), Box<dyn Error>> {
    let service = LyricsService::with_default_providers(cache_dir.join("lyrics"));
    let query = TrackQuery {
        title: title.to_string(),
        artist: artist.to_string(),
        album: None,
        duration_secs,
        track_id,
    };
    let t1 = Instant::now();
    let res1 = match provider
        .as_deref()
        .map(str::trim)
        .filter(|p| !p.is_empty() && !p.eq_ignore_ascii_case("auto"))
    {
        Some(name) => service.fetch_from_provider(&query, name)?,
        None => service.fetch(&query)?,
    };
    let d1 = t1.elapsed().as_millis();
    match res1 {
        Some(doc) => {
            println!(
                "Lyrics #1: provider={}, format={:?}, lines={}, attribution={:?}, elapsed={} ms",
                doc.provider,
                doc.format,
                doc.lines.len(),
                doc.attribution,
                d1
            );
            for line in doc.lines.iter().take(4) {
                println!("  [{:>6} ms] {}", line.start_ms, line.text);
            }
            let t2 = Instant::now();
            let res2 = service.fetch(&query)?;
            let d2 = t2.elapsed().as_millis();
            println!(
                "Lyrics #2 (cache): present={}, lines={}, elapsed={} ms",
                res2.is_some(),
                res2.map(|d| d.lines.len()).unwrap_or(0),
                d2
            );
        }
        None => println!("No lyrics matched in {d1} ms."),
    }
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
        CliAction::CheckYtDlpUpdate => {
            let info = check_latest_release()?;
            let current = resolve_yt_dlp_path(None, &AppConfig::default())
                .and_then(|p| current_yt_dlp_version(&p).ok())
                .unwrap_or_else(|| "not installed locally".to_string());
            println!(
                "Current yt-dlp: {current}\nLatest GitHub release: {} ({} bytes)\nAsset: {}",
                info.tag, info.exe_size, info.exe_url
            );
        }
        CliAction::UpdateYtDlp(explicit_dest) => {
            let dest = if let Some(p) = explicit_dest {
                p
            } else {
                AppPaths::from_env()?
                    .data_dir
                    .join("bin")
                    .join("yt-dlp.exe")
            };
            let info = check_latest_release()?;
            println!(
                "Downloading yt-dlp {} ({} bytes) with SHA-256 verification...",
                info.tag, info.exe_size
            );
            let sha = download_and_install_update(&info, &dest)?;
            println!("Updated {} (SHA-256: {sha})", dest.display());
        }
        CliAction::Run(opts) => {
            let CliRunOptions {
                config_path,
                play_urls,
                prefetch_urls,
                start_in_video,
                yt_dlp_only,
                play_secs,
                volume_override,
                yt_dlp_override,
                search_query,
                track_id,
                counterpart_id,
                lyrics_title,
                lyrics_artist,
                lyrics_duration,
                lyrics_track_id,
                lyrics_provider,
                cache_dir,
                gui_play_url,
                gui_now_playing,
                gui_preset,
                gui_demo_lyrics,
                no_system_integration,
                start_in_tray,
                gui_mini,
                gui_exit_after,
                no_gui,
            } = *opts;
            let (mut config, config_file) = load_effective_config(config_path)?;
            if let Some(v) = volume_override {
                config.playback.volume = v;
            }
            if let Some(preset) = gui_preset {
                config.lyrics.effect_preset = preset;
            }
            let _filter = init_logging(config.general.log_level)?;

            if !play_urls.is_empty() {
                run_cli_playback(
                    &config,
                    CliPlaybackArgs {
                        play_urls,
                        prefetch_urls,
                        start_in_video,
                        yt_dlp_only,
                        play_secs,
                        volume_override,
                        yt_dlp_override,
                        cache_dir: default_cli_cache_dir(cache_dir),
                    },
                )?;
            } else if let Some(query) = search_query {
                run_cli_search(&query, default_cli_cache_dir(cache_dir))?;
            } else if let Some(id) = track_id {
                run_cli_track(&id, default_cli_cache_dir(cache_dir))?;
            } else if let Some(id) = counterpart_id {
                run_cli_counterpart(
                    &id,
                    lyrics_title.as_deref(),
                    lyrics_artist.as_deref(),
                    lyrics_duration,
                    default_cli_cache_dir(cache_dir),
                )?;
            } else if let Some(title) = lyrics_title {
                let artist = lyrics_artist.ok_or("--lyrics-test requires --artist <name>")?;
                run_cli_lyrics(
                    &title,
                    &artist,
                    lyrics_duration,
                    lyrics_track_id,
                    lyrics_provider,
                    default_cli_cache_dir(cache_dir),
                )?;
            } else if no_gui {
                println!(
                    "{APP_NAME} CLI ready (default_script={:?})",
                    ScriptKind::Latin
                );
            } else {
                #[cfg(windows)]
                let _instance_guard = if !no_system_integration && config.platform.single_instance {
                    match yourust_platform::acquire_single_instance() {
                        Some(yourust_platform::InstanceStatus::AlreadyRunning { signaled }) => {
                            if signaled {
                                println!("YouRust đang chạy; đã yêu cầu mở cửa sổ hiện có.");
                            } else {
                                println!("YouRust đang chạy ở một phiên khác.");
                            }
                            return Ok(());
                        }
                        Some(yourust_platform::InstanceStatus::Primary(guard)) => Some(guard),
                        None => None,
                    }
                } else {
                    None
                };

                let yt_dlp_path = resolve_yt_dlp_path(yt_dlp_override, &config);
                let (cache_dir, data_dir) = default_gui_dirs(cache_dir);
                let init = UiInitConfig {
                    app_config: config,
                    cache_dir,
                    data_dir,
                    yt_dlp_path,
                    autoplay_url: gui_play_url,
                    start_in_now_playing: gui_now_playing,
                    demo_lyrics: gui_demo_lyrics,
                    system_integration: !no_system_integration,
                    start_in_tray,
                    start_in_mini: gui_mini,
                    exit_after_secs: gui_exit_after,
                };
                run_gui(init, config_file)?;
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn resolve_yt_dlp_prefers_data_then_exe_dir_then_cwd() {
        let root = PathBuf::from("target")
            .join("test-tmp")
            .join("main-ytdlp-res");
        let _ = fs::remove_dir_all(&root);
        let data_dir = root.join("data");
        let exe_dir = root.join("exe");
        let cwd = root.join("cwd");
        fs::create_dir_all(data_dir.join("bin")).expect("mkdir data/bin");
        fs::create_dir_all(&exe_dir).expect("mkdir exe");
        fs::create_dir_all(cwd.join("bin")).expect("mkdir cwd/bin");

        let cwd_yt = cwd.join("bin").join("yt-dlp.exe");
        let exe_yt = exe_dir.join("yt-dlp.exe");
        let data_yt = data_dir.join("bin").join("yt-dlp.exe");

        fs::write(&cwd_yt, b"cwd").expect("write cwd yt-dlp");
        assert_eq!(
            resolve_yt_dlp_from_roots(
                None,
                &AppConfig::default(),
                Some(&data_dir),
                Some(&exe_dir),
                Some(&cwd),
            ),
            Some(cwd_yt)
        );

        fs::write(&exe_yt, b"exe").expect("write exe yt-dlp");
        assert_eq!(
            resolve_yt_dlp_from_roots(
                None,
                &AppConfig::default(),
                Some(&data_dir),
                Some(&exe_dir),
                Some(&cwd),
            ),
            Some(exe_yt)
        );

        fs::write(&data_yt, b"data").expect("write data yt-dlp");
        assert_eq!(
            resolve_yt_dlp_from_roots(
                None,
                &AppConfig::default(),
                Some(&data_dir),
                Some(&exe_dir),
                Some(&cwd),
            ),
            Some(data_yt)
        );

        let _ = fs::remove_dir_all(&root);
    }
}
