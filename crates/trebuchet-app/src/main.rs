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
    let result = run();
    // The release build has no console on Windows: an error that ends the start would end it without a word (no
    // window, nothing on screen). Scripts that take screenshots get the error on stderr only, a box would block them.
    if let Err(e) = &result
        && !std::env::args().any(|a| a == "--screenshot")
    {
        trebuchet_os::dialog::error_box("Tot!Trebuchet", &format!("{e:#}"));
    }
    result
}

fn run() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // The crash window of a Trebuchet that crashed (started by its crash handler).
    if let Some(i) = args.iter().position(|a| a == "--crash-window")
        && let Some(file) = args.get(i + 1)
    {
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
        return edition_picker::run(theme, lang, options.screenshot.clone());
    }
    // The stop of servers with Ctrl+C goes through this program in helper mode.
    trebuchet_os::ctrl_c::use_helper(std::env::current_exe().ok());
    // The logs, the crash handler and the session marker of the original (`App.axaml.cs`); sample data logs to the
    // console only.
    let session = if options.demo { console_logging() } else { start_session(options.edition) };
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
    if let Ok(icon) = load_icon() {
        viewport = viewport.with_icon(icon);
    }
    let result = window::run("Trebuchet", viewport, move |ctx| Box::new(TrebuchetApp::new(ctx, options.clone())));
    if let Some(session) = session {
        trebuchet_support::logging::log_closes();
        session.marker.end();
        session.logging.shutdown();
    }
    result
}

/// What lives as long as the window: the logger and the session marker.
struct Session {
    logging: trebuchet_support::logging::AppLogging,
    marker: trebuchet_support::session::SessionMarker,
}

fn console_logging() -> Option<Session> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "warn,trebuchet=info".into()),
        )
        .init();
    None
}

/// The app log (`<app config>\logs\app<date>.log`, debug log in debug mode), the session marker that tells an
/// unclean end of the last session, the crash handler (report, restart after a crash as the settings say) and the
/// first lines of the original.
fn start_session(edition: trebuchet_core::GameEdition) -> Option<Session> {
    use trebuchet_support::{crash, logging, session, update::AppVersion};
    let config_dir = trebuchet_data::files::app_config_dir();
    let ui = trebuchet_data::ui_config::load_edition_ui_config(&config_dir, edition, None).config;
    let log_dir = logging::default_log_dir().unwrap_or_else(|| config_dir.join("logs"));
    let options = logging::AppLogOptions { debug_mode: ui.debug_mode, ..logging::AppLogOptions::new(&log_dir) };
    let app_logging = match logging::init_app_logging(&options) {
        Ok(logging) => logging,
        Err(e) => {
            eprintln!("cannot start the log: {e}");
            return console_logging();
        }
    };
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
