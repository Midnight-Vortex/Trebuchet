//! Trebuchet, the desktop app.
//!
//! ```text
//! trebuchet [--live | --enhanced [--ptc]] [--theme schatten|licht|system] [--lang de|en] [--panel <name>] [--folded]
//!           [--native-frame]   (title bar of the system instead of the own one)
//!           [--demo]           (sample data; nothing of this PC is read or written)
//!           [--experiment]     (experimental options)   [--catapult]   (start every server instance)
//!           [--restart]        (a self restart: skips the single instance check)
//! trebuchet --send-ctrl-c <pid>   (helper: stops a server console with Ctrl+C)
//! Without an edition switch the edition picker opens.
//! trebuchet --screenshot <file.png> [--size 1440x900] [--scale 2] [--real]   (renders a few frames, saves, exits;
//!           sample data unless --real)
//! ```
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

/// mimalloc instead of the heap of Windows: a frame drawn by the CPU took about a fifth less time with it (1.5 ms
/// instead of 1.9 ms on four threads), for about 60 MB more reserved memory.
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

mod app;
mod crash_window;
mod demo;
mod dialogs;
mod edition_picker;
mod fields;
mod frame;
mod i18n;
mod logo;
mod mod_list;
mod modapi;
mod operations;
mod panels;
mod profile_menu;
mod steam_service;
mod store;
mod theme;
mod thumbs;
mod widgets;
mod window;
mod workshop;

use anyhow::{Context, Result, anyhow};
use app::{Options, PanelId, TrebuchetApp};
use trebuchet_core::GameEdition;

fn main() -> Result<()> {
    // `--send-ctrl-c <pid>`: the helper that stops a server with Ctrl+C; nothing else of Trebuchet runs.
    if let Some(code) = trebuchet_os::ctrl_c::handle_helper_call() {
        std::process::exit(code);
    }
    // Drop the session and installation mutex before starting another event loop in a new process.
    let result = run().or_else(|error| {
        if !error.is::<window::RetrySoftware>() {
            return Err(error);
        }
        restart_with_software().map_err(|e| error.context(format!("Software restart failed: {e}")))
    });
    // The release build has no console on Windows: an error that ends the start would end it without a word (no
    // window, nothing on screen). Scripts that take screenshots get the error on stderr only, a box would block them.
    if let Err(e) = &result
        && !std::env::args().any(|a| a == "--screenshot")
    {
        trebuchet_os::dialog::error_box("Tot!Trebuchet", &format!("{e:#}"));
    }
    result
}

fn restart_with_software() -> Result<()> {
    use trebuchet_support::restart::{current_arguments, software_restart_arguments};
    let exe = std::env::current_exe()?;
    let args = software_restart_arguments(&current_arguments());
    let screenshot = args.iter().any(|arg| arg == "--screenshot");
    if screenshot || args.iter().any(|arg| arg == "--crash-window") {
        // The caller needs the screenshot or keeps the crash payload alive until we return.
        let status = std::process::Command::new(exe).args(args).status()?;
        // A crash window reports its own failure. Only scripts need the exit status.
        anyhow::ensure!(!screenshot || status.success(), "software renderer exited with {status}");
    } else {
        trebuchet_support::crash::handler::spawn_process(&exe, &args)?;
    }
    Ok(())
}

fn run() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // The crash window of a Trebuchet that crashed (started by its crash handler).
    if let Some(i) = args.iter().position(|a| a == "--crash-window")
        && let Some(file) = args.get(i + 1)
    {
        console_logging();
        return crash_window::run(std::path::Path::new(file));
    }
    let chosen = GameEdition::parse_args(&args);
    let mut options = Options { edition: chosen.unwrap_or(GameEdition::Enhanced), scale: 1.0, ..Default::default() };
    let mut size = [1440.0f32, 900.0];
    let mut real = false;
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        let mut value = |name: &str| it.next().cloned().ok_or_else(|| anyhow!("{name} needs a value"));
        match arg.as_str() {
            "--theme" => {
                options.theme =
                    Some(theme::ThemeMode::parse(&value("--theme")?).context("--theme: schatten, licht or system")?)
            }
            "--lang" => options.lang = Some(i18n::parse(&value("--lang")?).context("--lang: de, en or fr")?),
            "--panel" => options.panel = Some(PanelId::parse(&value("--panel")?).context("--panel: unknown panel")?),
            "--folded" => options.folded = true,
            "--experiment" => options.experiment = true,
            "--catapult" => options.catapult = true,
            "--demo" => options.demo = true,
            "--demo-client-running" => options.demo_client_running = true,
            "--native-frame" => options.native_frame = true,
            "--demo-dialog" => options.demo_dialog = Some(value("--demo-dialog")?),
            "--screenshot" => options.screenshot = Some(value("--screenshot")?.into()),
            "--real" => real = true,
            "--scale" => options.scale = value("--scale")?.parse().context("--scale: a number")?,
            "--size" => {
                let v = value("--size")?;
                let (w, h) = v.split_once('x').context("--size: WIDTHxHEIGHT")?;
                size = [w.parse()?, h.parse()?];
            }
            _ => {}
        }
    }

    // Screenshots show sample data, unless `--real` asks for the data of this PC.
    if options.screenshot.is_some() && !real {
        options.demo = true;
    }
    // One Trebuchet per installation (`Program.Main`): a second start brings the running window to the front. A
    // self restart (`--restart`) may start while the old process still holds the mutex.
    let _instance = if options.demo {
        None
    } else {
        match trebuchet_os::instance::NamedMutex::try_acquire(trebuchet_os::instance::INSTALLATION_MUTEX_NAME) {
            Ok(Some(mutex)) => Some(mutex),
            held => {
                if !trebuchet_os::instance::may_start(false, &args) {
                    if let Err(e) = held {
                        eprintln!("single instance check: {e}");
                    }
                    trebuchet_os::instance::focus_running_instance();
                    return Ok(());
                }
                None
            }
        }
    };
    // No edition switch (or a conflict): the edition picker, with the theme and language of the shared settings.
    if chosen.is_none() && (!options.demo || args.iter().any(|a| a == "--picker")) {
        let ui = trebuchet_data::ui_config::load_ui_config(&trebuchet_data::ui_config::ui_config_path(
            &trebuchet_data::files::app_config_dir(),
            GameEdition::Legacy,
        ))
        .config;
        let theme = options.theme.unwrap_or(theme::ThemeMode::from_plateform_theme(ui.plateform_theme));
        let lang = options.lang.unwrap_or_else(|| i18n::Lang::from_code(&ui.ui_culture));
        let log = if options.demo { None } else { trebuchet_support::logging::default_log_dir() };
        let logging = log.and_then(|dir| init_logging(&dir, ui.debug_mode));
        if logging.is_none() {
            console_logging();
        }
        let result = edition_picker::run(theme, lang, options.screenshot.clone());
        if let Some(logging) = logging {
            logging.shutdown();
        }
        return result;
    }
    // The stop of servers with Ctrl+C goes through this program in helper mode.
    trebuchet_os::ctrl_c::use_helper(std::env::current_exe().ok());
    // The logs, the crash handler and the session marker of the original (`App.axaml.cs`); sample data logs to the
    // console only.
    if !options.demo {
        options.startup_ui = Some(trebuchet_data::ui_config::load_edition_ui_config(
            &trebuchet_data::files::app_config_dir(),
            options.edition,
            None,
        ));
    }
    let session = options.startup_ui.as_ref().and_then(|ui| start_session(options.edition, &ui.config));
    if session.is_none() {
        console_logging();
    }
    options.memory_log = session.as_ref().map(|s| s.logging.memory.clone());
    let title = format!("Tot!Trebuchet — {}", options.edition.display_name());
    let scale = options.scale.max(0.5);
    let mut viewport = egui::ViewportBuilder::default()
        .with_title(&title)
        .with_inner_size([size[0] * scale, size[1] * scale])
        .with_min_inner_size([960.0, 640.0])
        .with_decorations(options.native_frame)
        .with_resizable(true)
        .with_app_id("trebuchet");
    if options.screenshot.is_none()
        && let Some(area) = trebuchet_os::graphics::work_area()
    {
        viewport = fit_to_work_area(viewport, area);
    }
    if let Ok(icon) = load_icon() {
        viewport = viewport.with_icon(icon);
    }
    let result = window::run("Trebuchet", viewport, move |ctx| Box::new(TrebuchetApp::new(ctx, &options)));
    if let Some(session) = session {
        trebuchet_support::logging::log_closes();
        session.marker.end();
        session.logging.shutdown();
    }
    result
}

/// Limit only the initial window and its minimum, leaving later resizing unrestricted.
fn fit_to_work_area(
    mut viewport: egui::ViewportBuilder,
    area: trebuchet_os::graphics::WorkArea,
) -> egui::ViewportBuilder {
    let Some(requested) = viewport.inner_size else { return viewport };
    // Reserve room for the Windows title bar and resize borders only with a native frame.
    let frame = if viewport.decorations == Some(false) { egui::Vec2::ZERO } else { egui::vec2(20.0, 48.0) };
    let available = (egui::Vec2::from(area.size) - frame).max(egui::Vec2::splat(1.0));
    let minimum = viewport.min_inner_size.unwrap_or_default().min(available);
    let size = requested.max(minimum).min(available);
    if size.x == available.x || size.y == available.y {
        // A cascaded default position could put the lower edge outside the desktop.
        viewport = viewport.with_position(egui::Pos2::from(area.origin) + ((available - size) * 0.5).floor());
    }
    viewport.with_inner_size(size).with_min_inner_size(minimum)
}

/// What lives as long as the window: the logger and the session marker.
struct Session {
    logging: trebuchet_support::logging::AppLogging,
    marker: trebuchet_support::session::SessionMarker,
}

fn console_logging() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "warn,trebuchet=info".into()),
        )
        .init();
}

fn init_logging(log_dir: &std::path::Path, debug_mode: bool) -> Option<trebuchet_support::logging::AppLogging> {
    use trebuchet_support::logging;
    let options = logging::AppLogOptions { debug_mode, ..logging::AppLogOptions::new(log_dir) };
    logging::init_app_logging(&options).map_err(|e| eprintln!("cannot start the log: {e}")).ok()
}

/// The app log (`<app config>\logs\app<date>.log`, debug log in debug mode), the session marker that tells an
/// unclean end of the last session, the crash handler (report, restart after a crash as the settings say) and the
/// first lines of the original.
fn start_session(edition: GameEdition, ui: &trebuchet_data::UiConfig) -> Option<Session> {
    use trebuchet_support::{crash, logging, session, update::AppVersion};
    let config_dir = trebuchet_data::files::app_config_dir();
    let log_dir = logging::default_log_dir().unwrap_or_else(|| config_dir.join("logs"));
    let app_logging = init_logging(&log_dir, ui.debug_mode)?;
    let version = AppVersion::from_package_version(env!("CARGO_PKG_VERSION"));
    let marker = session::SessionMarker::begin(&log_dir, &version.to_string());
    let history =
        crash::history::crash_restart_history_path().unwrap_or_else(|| config_dir.join("crash-restarts.json"));
    let mut config = crash::handler::CrashHandlerConfig::for_current_process(&log_dir, history, version);
    let elevated = trebuchet_os::elevation::is_process_elevated();
    config.run_as = elevated;
    let handler = crash::handler::CrashHandler::new(config).with_memory_log(app_logging.memory.clone());
    handler.set_auto_restart(ui.auto_restart_after_crash);
    handler.set_edition(edition);
    handler.set_session_marker(marker.clone());
    crash_window::register(&handler, log_dir.clone());
    crash::handler::install_panic_hook(std::sync::Arc::new(handler));

    logging::log_starting();
    if let Some(report) = marker.previous_report() {
        logging::log_unclean_previous_session(report);
    }
    logging::log_selected_edition(edition, elevated);
    Some(Session { logging: app_logging, marker })
}

/// The window icon: the elixir, redrawn (`assets/icon/trebuchet.svg`, rendered by `examples/render_icon.rs`).
fn load_icon() -> Result<egui::IconData> {
    let image = image::load_from_memory(include_bytes!("../assets/icon/trebuchet-256.png"))?.into_rgba8();
    let (width, height) = image.dimensions();
    Ok(egui::IconData { rgba: image.into_raw(), width, height })
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{pos2, vec2};
    use trebuchet_os::graphics::WorkArea;

    fn viewport() -> egui::ViewportBuilder {
        egui::ViewportBuilder::default()
            .with_inner_size([1440.0, 900.0])
            .with_min_inner_size([960.0, 640.0])
            .with_decorations(false)
    }

    #[test]
    fn a_large_desktop_keeps_the_requested_size_and_default_position() {
        let large = fit_to_work_area(viewport(), WorkArea { origin: [0.0; 2], size: [1920.0, 1040.0] });
        assert_eq!(large.inner_size, Some(vec2(1440.0, 900.0)));
        assert_eq!(large.min_inner_size, Some(vec2(960.0, 640.0)));
        assert_eq!(large.position, None);
    }

    #[test]
    fn rdp_reduces_only_the_minimum_dimensions_that_do_not_fit() {
        let area = WorkArea { origin: [0.0, 32.0], size: [1024.0, 544.0] };
        let small = fit_to_work_area(viewport(), area);
        assert_eq!(small.inner_size, Some(vec2(1024.0, 544.0)));
        assert_eq!(small.min_inner_size, Some(vec2(960.0, 544.0)));
        assert_eq!(small.position, Some(pos2(0.0, 32.0)));
        assert_eq!(small.max_inner_size, None);
        let native = fit_to_work_area(viewport().with_decorations(true), area);
        assert_eq!(native.inner_size, Some(vec2(1004.0, 496.0)));
        assert_eq!(native.min_inner_size, Some(vec2(960.0, 496.0)));
    }

    #[test]
    fn a_narrow_desktop_does_not_force_a_taller_window() {
        let narrow = fit_to_work_area(viewport(), WorkArea { origin: [40.0, 0.0], size: [840.0, 1200.0] });
        assert_eq!(narrow.inner_size, Some(vec2(840.0, 900.0)));
        assert_eq!(narrow.min_inner_size, Some(vec2(840.0, 640.0)));
        assert_eq!(narrow.position, Some(pos2(40.0, 150.0)));
    }
}
