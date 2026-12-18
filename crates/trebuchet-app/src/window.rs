//! Opens a window with a renderer the machine has.
//!
//! With a graphics card the window is drawn with OpenGL (eframe/glow), as before. Windows Server, virtual machines
//! and remote sessions often have no graphics driver: OpenGL is then the "GDI Generic" 1.1 of Windows, where eframe
//! cannot draw, and Trebuchet ended without a window or a word. Direct3D is no way out there either, it is the CPU
//! emulating a GPU (WARP): a frame of this window took about half a CPU second on four cores.
//!
//! So without a usable OpenGL the window is drawn by the CPU itself (`egui_software_backend`, a rasteriser made for
//! egui's meshes that only redraws what changed, shown with softbuffer), the way the old Trebuchet (Avalonia with
//! Skia) did it. Effects that cost many blended pixels and animations rest there ([`low_effects`]).
//!
//! `--renderer opengl|software` (or the environment variable `TREBUCHET_RENDERER`) decides it by hand.

use egui_software_backend::{SoftwareBackend, SoftwareBackendAppConfiguration};
use std::sync::atomic::{AtomicBool, Ordering};
use trebuchet_support::restart::SOFTWARE_FALLBACK_ARG;

/// What a window shows: called for every frame, whatever draws it.
pub trait WindowApp {
    fn ui(&mut self, ui: &mut egui::Ui);

    /// The window closes.
    fn on_exit(&mut self) {}
}

/// The window is drawn by the CPU: every pixel and every frame costs processor time.
static SOFTWARE: AtomicBool = AtomicBool::new(false);

/// Draw plainly and seldom: no shadows and glows, animations at rest. On when the CPU draws the window.
/// `TREBUCHET_EFFECTS=low` or `full` decides it by hand.
pub fn low_effects() -> bool {
    static FORCED: std::sync::OnceLock<Option<bool>> = std::sync::OnceLock::new();
    let forced =
        FORCED.get_or_init(|| match std::env::var("TREBUCHET_EFFECTS").ok()?.trim().to_ascii_lowercase().as_str() {
            "low" | "off" | "0" => Some(true),
            "full" | "on" | "1" => Some(false),
            _ => None,
        });
    forced.unwrap_or_else(|| SOFTWARE.load(Ordering::Relaxed))
}

/// The file of `TREBUCHET_FRAME_STATS`, when frames are to be counted.
fn stats_path() -> Option<&'static std::path::PathBuf> {
    static PATH: std::sync::OnceLock<Option<std::path::PathBuf>> = std::sync::OnceLock::new();
    PATH.get_or_init(|| std::env::var_os("TREBUCHET_FRAME_STATS").map(Into::into)).as_ref()
}

/// Counts the frames drawn into the file named by `TREBUCHET_FRAME_STATS` (written about every second), to measure
/// how often the window is redrawn. `drawn` is how long the frame before took from its start to the window (the CPU
/// renderer measures it); the sum is written as `wall_us`.
fn frame_tick(ctx: &egui::Context, drawn: Option<std::time::Duration>) {
    use std::sync::atomic::AtomicU64;
    static FRAMES: AtomicU64 = AtomicU64::new(0);
    static WALL_US: AtomicU64 = AtomicU64::new(0);
    type Causes = std::collections::BTreeMap<String, u64>;
    static STATE: std::sync::Mutex<(Option<std::time::Instant>, Causes)> = std::sync::Mutex::new((None, Causes::new()));
    let Some(path) = stats_path() else { return };
    let frames = FRAMES.fetch_add(1, Ordering::Relaxed) + 1;
    let drawn = drawn.map_or(0, |d| d.as_micros() as u64);
    let wall = WALL_US.fetch_add(drawn, Ordering::Relaxed) + drawn;
    let mut state = STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    // Why this frame is drawn (who asked for it), counted over the run.
    for cause in ctx.repaint_causes() {
        *state.1.entry(cause.to_string()).or_default() += 1;
    }
    // And the input events of the frame, by kind.
    for event in ctx.input(|i| i.raw.events.clone()) {
        let text = format!("{event:?}");
        let kind = text.split(['(', '{', ' ']).next().unwrap_or_default().to_string();
        *state.1.entry(format!("event {kind}")).or_default() += 1;
    }
    if state.0.is_none_or(|at| at.elapsed() >= std::time::Duration::from_secs(1)) {
        let causes: Vec<String> = state.1.iter().map(|(cause, count)| format!("{count} {cause}")).collect();
        let _ = std::fs::write(path, format!("{frames}\nwall_us {wall}\n{}", causes.join("\n")));
        state.0 = Some(std::time::Instant::now());
    }
}

/// The web pages the frame asked for (`Context::open_url`, a clicked link), taken out of the frame.
fn take_links(ctx: &egui::Context) -> Vec<String> {
    ctx.output_mut(|output| {
        let mut urls = Vec::new();
        output.commands.retain(|command| match command {
            egui::OutputCommand::OpenUrl(open) => {
                urls.push(open.url.clone());
                false
            }
            _ => true,
        });
        urls
    })
}

/// Opens the web pages the frame asked for in the browser. eframe and egui-winit would do it with their `links`
/// feature, which is off here: the requests are taken out of the frame, so every button and link works the same with
/// either renderer.
fn open_links(ctx: &egui::Context) {
    for url in take_links(ctx) {
        match trebuchet_os::files::open_web(&url) {
            Ok(()) => tracing::info!("Opened in the browser: {url}"),
            Err(e) => tracing::warn!("The web page {url} could not be opened: {e}"),
        }
    }
}

/// A way to draw the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Renderer {
    /// OpenGL through eframe/glow (a graphics card).
    OpenGl,
    /// The CPU rasteriser, straight into the window.
    Software,
}

fn parse_renderer(name: &str) -> Option<Renderer> {
    match name.trim().to_ascii_lowercase().as_str() {
        "software" | "cpu" | "soft" => Some(Renderer::Software),
        "glow" | "opengl" | "gl" => Some(Renderer::OpenGl),
        _ => None,
    }
}

/// A valid command-line choice takes priority over the environment.
fn renderer_from(args: &[String], env: Option<&str>) -> Option<(Renderer, &'static str)> {
    let value = args.iter().position(|a| a == "--renderer").and_then(|i| args.get(i + 1));
    if let Some(renderer) = value.and_then(|name| parse_renderer(name)) {
        return Some((renderer, "--renderer"));
    }
    Some((parse_renderer(env?)?, "TREBUCHET_RENDERER"))
}

/// Passed through the window callers so main can end the session before spawning the child.
#[derive(Debug)]
pub(crate) struct RetrySoftware;

impl std::fmt::Display for RetrySoftware {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Automatic OpenGL startup failed")
    }
}

fn retry_glow_error(forced: Option<Renderer>, app_created: bool, already_retried: bool) -> bool {
    forced.is_none() && !app_created && !already_retried
}

/// The renderer of this start: the one asked for, else OpenGL when the computer has a usable one, else the CPU.
fn choose(forced: Option<Renderer>, opengl_usable: impl FnOnce() -> bool) -> Renderer {
    forced.unwrap_or_else(|| if opengl_usable() { Renderer::OpenGl } else { Renderer::Software })
}

struct EframeApp(Box<dyn WindowApp>);

impl eframe::App for EframeApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        frame_tick(ui.ctx(), None);
        self.0.ui(ui);
        open_links(ui.ctx());
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.0.on_exit();
    }
}

struct SoftwareApp(Box<dyn WindowApp>);

impl egui_software_backend::App for SoftwareApp {
    fn ui(&mut self, ui: &mut egui::Ui, backend: &mut SoftwareBackend) {
        if stats_path().is_some() {
            backend.set_capture_frame_time(true);
        }
        frame_tick(ui.ctx(), backend.last_frame_time());
        self.0.ui(ui);
        open_links(ui.ctx());
    }

    fn on_exit(&mut self, _ctx: &egui::Context) {
        self.0.on_exit();
    }
}

/// Runs the window of `app_name` until it closes. `make` builds what it shows.
pub fn run(
    app_name: &str,
    viewport: egui::ViewportBuilder,
    mut make: impl FnMut(&egui::Context) -> Box<dyn WindowApp>,
) -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let retried = args.iter().any(|arg| arg == SOFTWARE_FALLBACK_ARG);
    let choice = renderer_from(&args, std::env::var("TREBUCHET_RENDERER").ok().as_deref());
    let forced = choice.map(|(renderer, _)| renderer);
    let renderer = choose(forced, || {
        let opengl = trebuchet_os::graphics::opengl();
        tracing::info!("Automatic renderer probe: {opengl}");
        opengl.usable()
    });
    let reason = match (choice, renderer) {
        (Some(_), Renderer::Software) if retried => "retry after automatic OpenGL startup failed",
        (Some((_, source)), _) => source,
        (None, Renderer::OpenGl) => "usable OpenGL",
        (None, Renderer::Software) => "no usable OpenGL",
    };
    tracing::info!("Renderer for {app_name}: {renderer:?} ({reason})");
    match renderer {
        Renderer::OpenGl => {
            let native = eframe::NativeOptions { viewport, renderer: eframe::Renderer::Glow, ..Default::default() };
            let mut app_created = false;
            let result = eframe::run_native(
                app_name,
                native,
                Box::new(|cc| {
                    // The window and GL context exist now. Building the app may already start servers.
                    app_created = true;
                    Ok(Box::new(EframeApp(make(&cc.egui_ctx))))
                }),
            );
            result.map_err(|e| {
                let error = anyhow::anyhow!(
                    "Trebuchet could not open its window with OpenGL: {e}\n\nStart it with \"--renderer \
                     software\" to draw without a graphics card."
                );
                if retry_glow_error(forced, app_created, retried) {
                    tracing::warn!("OpenGL startup failed, retrying once with software rendering: {e}");
                    error.context(RetrySoftware)
                } else {
                    tracing::error!("OpenGL window failed: {e}");
                    error
                }
            })
        }
        Renderer::Software => {
            SOFTWARE.store(true, Ordering::Relaxed);
            let cores = std::thread::available_parallelism().map_or(1, usize::from);
            tracing::info!("Software rendering on {cores} cores, reduced effects: {}", low_effects());
            let config = SoftwareBackendAppConfiguration::new().viewport_builder(viewport);
            egui_software_backend::run_app_with_software_backend(config, |ctx| SoftwareApp(make(&ctx)))
                .map_err(|e| anyhow::anyhow!("Trebuchet could not open its window (drawn by the CPU): {e}"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opengl_when_usable_else_the_cpu_unless_one_is_chosen() {
        assert_eq!(choose(None, || true), Renderer::OpenGl);
        assert_eq!(choose(None, || false), Renderer::Software);
        // Asked for: the computer is not looked at.
        assert_eq!(choose(Some(Renderer::Software), || panic!("not probed")), Renderer::Software);
        assert_eq!(choose(Some(Renderer::OpenGl), || panic!("not probed")), Renderer::OpenGl);
        let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(renderer_from(&args(&["--renderer", "Software"]), None), Some((Renderer::Software, "--renderer")));
        assert_eq!(
            renderer_from(&args(&["--renderer", "opengl"]), Some("software")),
            Some((Renderer::OpenGl, "--renderer"))
        );
        assert_eq!(renderer_from(&[], Some("cpu")), Some((Renderer::Software, "TREBUCHET_RENDERER")));
        assert_eq!(renderer_from(&[], Some("nonsense")), None);
    }

    #[test]
    fn only_a_first_automatic_glow_startup_error_is_retried() {
        assert!(retry_glow_error(None, false, false));
        assert!(!retry_glow_error(None, true, false));
        assert!(!retry_glow_error(None, false, true));
        let cli = ["--renderer", "gl"].map(String::from);
        let invalid = ["--renderer", "unknown"].map(String::from);
        for (args, env) in [(&cli[..], None), (&[][..], Some("opengl")), (&invalid[..], Some("glow"))] {
            let (forced, _) = renderer_from(args, env).unwrap();
            assert_eq!(forced, Renderer::OpenGl);
            assert!(!retry_glow_error(Some(forced), false, false));
        }
        let retry = trebuchet_support::restart::software_restart_arguments(&invalid);
        assert_eq!(renderer_from(&retry, None), Some((Renderer::Software, "--renderer")));
        assert!(!retry_glow_error(Some(Renderer::Software), false, true));
    }

    #[test]
    fn a_page_asked_for_in_a_frame_is_taken_out_and_the_rest_stays() {
        let ctx = egui::Context::default();
        let mut taken = Vec::new();
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            ui.ctx().open_url(egui::OpenUrl::new_tab("https://example.org/?id=1"));
            ui.ctx().copy_text("kept".into());
            taken = take_links(ui.ctx());
        });
        output.textures_delta.clear();
        assert_eq!(taken, ["https://example.org/?id=1"]);
        assert_eq!(output.platform_output.commands, [egui::OutputCommand::CopyText("kept".into())]);
    }
}
