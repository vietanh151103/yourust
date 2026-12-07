use log::info;
use std::env;
use std::error::Error;
use std::path::PathBuf;
use yourust_app::config::AppConfig;
use yourust_app::logging::init_logging;
use yourust_platform::{AppPaths, APP_NAME};
use yourust_player::PlaybackState;
use yourust_source::{TrackId, TrackSummary};
use yourust_translit::ScriptKind;

enum CliAction {
    Run { config_path: Option<PathBuf> },
    PrintDefaultConfig,
    WriteDefaultConfig(PathBuf),
    ShowVersion,
    ShowHelp,
}

fn print_help() {
    println!(
        "{APP_NAME} ({} v{})\n\
         Usage:\n  \
           yourust [--config <path>]\n  \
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
            other => {
                return Err(format!("unknown argument `{other}`; run with --help").into());
            }
        }
    }

    Ok(CliAction::Run { config_path })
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
        CliAction::Run { config_path } => {
            let config = match config_path {
                Some(path) => AppConfig::load_from_path(&path)?,
                None => AppConfig::default(),
            };
            let filter = init_logging(config.general.log_level)?;
            let paths_ok = AppPaths::from_env().is_ok();
            let playback_state = PlaybackState::default();
            let sample_script = ScriptKind::Latin;
            let _placeholder_track = TrackSummary {
                id: TrackId(String::new()),
                title: String::new(),
                artists: Vec::new(),
                duration_secs: None,
            };

            info!(
                "Initialized {APP_NAME} v{} (log_filter={}, paths_resolved={}, player={:?}, script={:?})",
                env!("CARGO_PKG_VERSION"),
                filter,
                paths_ok,
                playback_state,
                sample_script
            );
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
