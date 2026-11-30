//! Trebuchet, the desktop app.
//!
//! ```text
//! trebuchet [--live | --enhanced [--ptc]] [--theme schatten|licht|system] [--lang de|en] [--panel <name>] [--folded]
//!           [--native-frame]   (title bar of the system instead of the own one)
//!           [--demo]           (sample data; nothing of this PC is read or written)
//! trebuchet --screenshot <file.png> [--size 1440x900] [--scale 2] [--real]   (renders a few frames, saves, exits;
//!           sample data unless --real)
//! ```
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod demo;
mod dialogs;
mod fields;
mod frame;
mod i18n;
mod logo;
mod operations;
mod panels;
mod profile_menu;
mod store;
mod theme;
mod widgets;

use anyhow::{Context, Result, anyhow};
use app::{Options, PanelId, TrebuchetApp};
use trebuchet_core::GameEdition;

fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "warn,trebuchet=info".into()),
        )
        .init();

    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut options = Options {
        edition: GameEdition::parse_args(&args).unwrap_or(GameEdition::Enhanced),
        scale: 1.0,
        ..Default::default()
    };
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
    let native = eframe::NativeOptions { viewport, ..Default::default() };
    eframe::run_native("Trebuchet", native, Box::new(move |cc| Ok(Box::new(TrebuchetApp::new(cc, options)))))
        .map_err(|e| anyhow!("{e}"))
}

/// The window icon: the elixir, redrawn (`assets/icon/trebuchet.svg`, rendered by `examples/render_icon.rs`).
fn load_icon() -> Result<egui::IconData> {
    let image = image::load_from_memory(include_bytes!("../assets/icon/trebuchet-256.png"))?.into_rgba8();
    let (width, height) = image.dimensions();
    Ok(egui::IconData { rgba: image.into_raw(), width, height })
}
