#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(windows)]
core::arch::global_asm!(include_str!(concat!(env!("OUT_DIR"), "/windows_icon.s")));

#[macro_use]
mod i18n;
mod appicon;
mod art;
mod audio;
mod autostart;
mod awake;
mod backdrop;
mod backend;
mod bidi;
mod cache;
mod canvas;
mod deeplink;
mod destination;
mod discord;
#[cfg(target_os = "macos")]
mod dock_icon;
mod downloads;
mod fullscreen;
mod hotkeys;
mod images;
mod innertube;
mod jam;
mod lastfm;
mod link;
mod listenbrainz;
mod locale;
mod log_file;
mod login;
mod lyrics;
#[cfg(target_os = "macos")]
mod macos;
mod media;
mod model;
mod notify;
mod open;
mod preset;
mod proxy;
mod recognize;
mod remote;
mod renderer;
mod rtss;
mod shader;
mod sponsorblock;
mod stream;
mod theme;
mod transfer;
mod translate;
mod tray;
mod trim;
mod ui;
mod update;
mod video;
mod ytm;
mod ytmapi;

use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use crossbeam_channel::unbounded;

pub const DEFAULT_SIZE: [f32; 2] = [1200.0, 780.0];
pub const MIN_SIZE: [f32; 2] = [760.0, 480.0];

struct AppWrapper {
    inner: ui::App,
    exit_after: Option<Duration>,
    started: Instant,
    closed: bool,
}

impl eframe::App for AppWrapper {
    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        self.inner.logic(ctx, frame);
        if let Some(limit) = self.exit_after
            && !self.closed
        {
            let elapsed = self.started.elapsed();
            if elapsed >= limit {
                self.closed = true;
                self.inner.quit(ctx);
            } else {
                ctx.request_repaint_after(limit - elapsed);
            }
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        self.inner.ui(ui, frame);
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        self.inner.save(storage);
    }

    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        self.inner.clear_color(visuals)
    }

    fn persist_egui_memory(&self) -> bool {
        self.inner.persist_egui_memory()
    }

    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        self.inner.raw_input_hook(ctx, raw);
    }

    fn auto_save_interval(&self) -> Duration {
        self.inner.auto_save_interval()
    }

    fn on_exit(&mut self, gl: Option<&eframe::glow::Context>) {
        self.inner.on_exit(gl);
    }
}

fn parse_exit_after() -> Option<Duration> {
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--exit-after"
            && let Some(secs) = args.next().and_then(|s| s.parse::<f64>().ok())
        {
            return Some(Duration::from_secs_f64(secs.max(0.1)));
        }
    }
    None
}

fn cli_info_output(args: impl IntoIterator<Item = String>) -> Option<String> {
    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        if arg == "--" {
            break;
        }
        if arg == "--exit-after" {
            let _ = iter.next();
            continue;
        }
        if arg == "--version" || arg == "-V" {
            return Some(format!("yourust {}\n", env!("CARGO_PKG_VERSION")));
        }
        if arg == "--help" || arg == "-h" {
            return Some(format!(
                "YouRust {}\nUsage: yourust [OPTIONS] [URL]\n\nOptions:\n  -V, --version           Print version information and exit\n  -h, --help              Print this help message and exit\n  --exit-after <SECONDS>  Exit automatically after the given duration\n",
                env!("CARGO_PKG_VERSION")
            ));
        }
    }
    None
}

fn main() -> eframe::Result {
    if let Some(info) = cli_info_output(std::env::args().skip(1)) {
        print!("{info}");
        return Ok(());
    }
    let exit_after = parse_exit_after();
    if exit_after.is_none() {
        if let Some((link, msg)) = deeplink::from_args() {
            if deeplink::forward_to_running(&msg) {
                return Ok(());
            }
            deeplink::push(link);
        } else if deeplink::forward_show() {
            return Ok(());
        }
    }

    log_file::init(&data_dir());
    rtss::init(&data_dir());
    log::info!("YouRust {} starting", env!("CARGO_PKG_VERSION"));

    let background = std::env::var_os("YTM_BACKGROUND").is_some();
    ui::init_titlebar(&data_dir());

    let mut viewport = egui::ViewportBuilder::default()
        .with_title("YouRust")
        .with_app_id("yourust")
        .with_inner_size(DEFAULT_SIZE)
        .with_min_inner_size(MIN_SIZE)
        .with_decorations(!ui::custom_titlebar())
        .with_icon(
            appicon::get(appicon::load(&data_dir()))
                .icon_data()
                .expect("bundled icons are valid PNGs"),
        );

    if background {
        viewport = viewport
            .with_position([-4000.0, 0.0])
            .with_inner_size([1200.0, 780.0])
            .with_active(false)
            .with_taskbar(false);
    }

    let renderer = renderer::init(&data_dir());
    if backdrop::init(&data_dir(), renderer) | ui::init_pill(&data_dir(), renderer) {
        viewport = viewport.with_transparent(true);
    }

    let options = eframe::NativeOptions {
        viewport,
        renderer: match renderer {
            renderer::Renderer::OpenGl => eframe::Renderer::Glow,
            renderer::Renderer::Wgpu => eframe::Renderer::Wgpu,
        },
        persist_window: !background,
        persistence_path: Some(data_dir().join("app.ron")),
        multisampling: 0,
        depth_buffer: 0,
        stencil_buffer: 0,
        glow_options: eframe::egui_glow::GlowConfiguration {
            vsync: std::env::var_os("YTM_FPS").is_none()
                && std::env::var_os("YTM_NO_VSYNC").is_none(),
            ..Default::default()
        },
        wgpu_options: renderer::wgpu_options(),
        ..Default::default()
    };

    eframe::run_native(
        "yourust",
        options,
        Box::new(move |cc| {
            let language = cc
                .storage
                .and_then(|storage| storage.get_string("language"))
                .filter(|l| !l.is_empty());
            i18n::init(language.as_deref());

            let ctx = cc.egui_ctx.clone();
            theme::install_style(&ctx);
            theme::install_fonts(&ctx, "inter", &[]);

            static CTX: OnceLock<egui::Context> = OnceLock::new();
            let _ = CTX.set(ctx.clone());
            let wake = || {
                if let Some(c) = CTX.get() {
                    c.request_repaint();
                }
            };
            if exit_after.is_none() {
                deeplink::listen(wake);
            }

            let volume = cc
                .storage
                .and_then(|s| s.get_string("volume"))
                .and_then(|v| v.parse().ok())
                .unwrap_or(0.8f32);
            let log_setting = cc.storage.and_then(|s| s.get_string("log_volume"));
            let log_volume = log_setting.as_deref().is_none_or(|v| v == "1");
            let volume = if log_setting.is_none() {
                volume.cbrt()
            } else {
                volume
            };
            let volume = if std::env::var_os("YTM_MUTE").is_some() {
                0.0
            } else {
                volume
            };

            let device = destination::Destination::parse(
                &cc.storage
                    .and_then(|s| s.get_string("output_device"))
                    .unwrap_or_default(),
            );

            let (audio_tx, audio_rx) = unbounded();
            let audio = audio::spawn(volume, log_volume, device, audio_tx, wake);

            let dir = data_dir();
            let (resp_tx, resp_rx) = unbounded();
            let backend = backend::Backend::new(dir, resp_tx, audio.clone(), Arc::new(wake))?;

            egui_extras::install_image_loaders(&ctx);
            ctx.add_bytes_loader(Arc::new(images::HttpImages::new(backend.clone())));
            ctx.add_image_loader(Arc::new(images::AsyncImageDecoder::new(backend.clone())));

            let gl_vendor = cc.gl.as_ref().map(|gl| {
                use eframe::glow::HasContext;
                let (vendor, renderer, version) = unsafe {
                    (
                        gl.get_parameter_string(eframe::glow::VENDOR),
                        gl.get_parameter_string(eframe::glow::RENDERER),
                        gl.get_parameter_string(eframe::glow::VERSION),
                    )
                };
                format!("{renderer} ({vendor}, {version})")
            });

            let (media_tx, media_rx) = unbounded();
            if let Some(h) = hwnd(cc) {
                appicon::set_hwnd(h);
                fullscreen::set_hwnd(h);
                if let Some(window) = cc.winit_window().map(Arc::downgrade) {
                    fullscreen::set_drag(move || {
                        window
                            .upgrade()
                            .is_some_and(|w| w.has_focus() && w.drag_window().is_ok())
                    });
                }
                ui::set_titlebar_hwnd(h, gl_vendor.as_deref());
                ui::set_mini_hwnd(h);
                backdrop::prepare(h);
                appicon::set_window_icon(appicon::get(appicon::load(backend.data_dir())));
            }

            let media = Some(media::Media::new(
                hwnd(cc),
                media_tx,
                media::Direct::new(audio.clone()),
                wake,
            ));

            let shader = std::env::var_os("YTM_NO_SHADER").is_none();
            if let Some(gl) = &cc.gl {
                shader::install_glass(gl);
            }
            let bg = match (&cc.gl, &cc.wgpu_render_state) {
                (Some(gl), _) if shader => shader::Background::new(gl)
                    .map_err(|e| log::warn!("background shader unavailable: {e:#}"))
                    .ok(),
                (_, Some(rs)) if shader => Some(shader::Background::new_wgpu(rs)),
                _ => None,
            };

            let inner = ui::App::new(
                backend,
                audio,
                ui::Channels {
                    resp_rx,
                    audio_rx,
                    media_rx,
                },
                media,
                bg,
                cc.storage,
                language,
            );

            if exit_after.is_none() {
                Ok(Box::new(inner))
            } else {
                Ok(Box::new(AppWrapper {
                    inner,
                    exit_after,
                    started: Instant::now(),
                    closed: false,
                }))
            }
        }),
    )
}

#[cfg(windows)]
fn hwnd(cc: &eframe::CreationContext) -> Option<*mut std::ffi::c_void> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match cc.window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(h) => Some(h.hwnd.get() as *mut std::ffi::c_void),
        _ => None,
    }
}

#[cfg(not(windows))]
fn hwnd(_: &eframe::CreationContext) -> Option<*mut std::ffi::c_void> {
    None
}

pub fn wayland_session() -> bool {
    false
}

pub fn wayland_window() -> bool {
    false
}

pub fn unix_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

pub fn unix_secs() -> u64 {
    unix_ms() / 1000
}

pub fn data_dir() -> std::path::PathBuf {
    if let Some(d) = std::env::var_os("YTM_DATA_DIR") {
        return d.into();
    }
    #[cfg(windows)]
    if let Ok(paths) = yourust_platform::AppPaths::from_env() {
        return paths.data_dir.join("egui-ui");
    }
    directories::ProjectDirs::from("", "", "yourust")
        .map(|d| d.data_dir().to_path_buf())
        .unwrap_or_else(|| std::path::PathBuf::from("data"))
}

#[cfg(test)]
mod cli_tests {
    use super::cli_info_output;

    fn args(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn prints_version_for_long_and_short_flags() {
        let expected = format!("yourust {}\n", env!("CARGO_PKG_VERSION"));
        assert_eq!(
            cli_info_output(args(&["--version"])),
            Some(expected.clone())
        );
        assert_eq!(cli_info_output(args(&["-V"])), Some(expected));
    }

    #[test]
    fn prints_help_for_long_and_short_flags() {
        let long = cli_info_output(args(&["--help"])).expect("help output");
        let short = cli_info_output(args(&["-h"])).expect("short help output");
        assert!(long.contains("Usage: yourust"));
        assert_eq!(long, short);
    }

    #[test]
    fn ignores_non_info_arguments_and_double_dash() {
        assert_eq!(cli_info_output(args(&["--exit-after", "3"])), None);
        assert_eq!(cli_info_output(args(&["yourust://jam/ABC123"])), None);
        assert_eq!(cli_info_output(args(&["--", "--version"])), None);
    }
}
