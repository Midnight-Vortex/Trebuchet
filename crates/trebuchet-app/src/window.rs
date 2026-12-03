//! Opens a window with a renderer the machine has.
//!
//! OpenGL (glow) comes first, as before. Windows Server, virtual machines and remote sessions without a GPU driver
//! often offer only OpenGL 1.1, where eframe cannot make its context: Trebuchet then ended without a window or a
//! message. In that case the window is made again with wgpu (Direct3D 12 or Vulkan), which also takes the software
//! adapter of Windows (WARP, "Microsoft Basic Render Driver") when there is no graphics card. When no renderer works,
//! a message box says why instead of nothing.
//!
//! `--renderer opengl|wgpu|software` (or the environment variable `TREBUCHET_RENDERER`) uses only that one;
//! `software` is wgpu on the CPU adapter alone.

use eframe::egui_wgpu::{WgpuSetup, WgpuSetupCreateNew};
use eframe::wgpu;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// A way to draw the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Renderer {
    /// OpenGL through glow.
    OpenGl,
    /// wgpu on the best adapter there is (a graphics card, else the software adapter).
    Wgpu,
    /// wgpu on the software adapter only.
    Software,
}

impl Renderer {
    fn name(self) -> &'static str {
        match self {
            Self::OpenGl => "OpenGL",
            Self::Wgpu => "Direct3D 12 / Vulkan (wgpu)",
            Self::Software => "software renderer (wgpu, CPU)",
        }
    }

    fn apply(self, native: &mut eframe::NativeOptions) {
        native.renderer = match self {
            Self::OpenGl => eframe::Renderer::Glow,
            Self::Wgpu | Self::Software => eframe::Renderer::Wgpu,
        };
        if self == Self::Software {
            let mut setup = WgpuSetupCreateNew::without_display_handle();
            setup.native_adapter_selector = Some(Arc::new(|adapters, _surface| {
                adapters
                    .iter()
                    .find(|a| a.get_info().device_type == wgpu::DeviceType::Cpu)
                    .cloned()
                    .ok_or_else(|| "this computer has no software graphics adapter".to_string())
            }));
            native.wgpu_options.wgpu_setup = WgpuSetup::CreateNew(setup);
        }
    }
}

/// Which renderer, from `--renderer` of this process or `TREBUCHET_RENDERER` (`None`: OpenGL, then wgpu).
fn forced_renderer() -> Option<Renderer> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    renderer_from(&args, std::env::var("TREBUCHET_RENDERER").ok())
}

fn renderer_from(args: &[String], env: Option<String>) -> Option<Renderer> {
    let from_args = args.iter().position(|a| a == "--renderer").and_then(|i| args.get(i + 1)).cloned();
    let name = from_args.or(env)?;
    match name.trim().to_ascii_lowercase().as_str() {
        "wgpu" | "dx12" | "d3d12" | "directx" | "vulkan" => Some(Renderer::Wgpu),
        "software" | "warp" | "cpu" => Some(Renderer::Software),
        "glow" | "opengl" | "gl" => Some(Renderer::OpenGl),
        _ => None,
    }
}

/// The renderers to try, in order.
fn renderers(forced: Option<Renderer>) -> Vec<Renderer> {
    match forced {
        Some(renderer) => vec![renderer],
        None => vec![Renderer::OpenGl, Renderer::Wgpu],
    }
}

/// Runs the window of `app_name` until it closes. `make` builds the app; it is called again for the next renderer,
/// but only when the window of the one before could not even be made (an app that ran is never started twice).
pub fn run(
    app_name: &str,
    native: eframe::NativeOptions,
    mut make: impl FnMut() -> eframe::AppCreator<'static>,
) -> anyhow::Result<()> {
    let mut errors = Vec::new();
    for renderer in renderers(forced_renderer()) {
        let created = Arc::new(AtomicBool::new(false));
        let creator = {
            let created = created.clone();
            let inner = make();
            Box::new(move |cc: &eframe::CreationContext<'_>| {
                created.store(true, Ordering::SeqCst);
                inner(cc)
            }) as eframe::AppCreator<'static>
        };
        let mut options = native.clone();
        renderer.apply(&mut options);
        match eframe::run_native(app_name, options, creator) {
            Ok(()) => return Ok(()),
            Err(e) if created.load(Ordering::SeqCst) => return Err(anyhow::anyhow!("{e}")),
            Err(e) => {
                tracing::warn!("The window could not be made with {}: {e}", renderer.name());
                errors.push(format!("{}: {e}", renderer.name()));
            }
        }
    }
    let message = format!(
        "Trebuchet could not open its window: no graphics renderer of this computer works.\n\n{}\n\n\
         A graphics driver with OpenGL 2 or Direct3D 12 is needed (the driver of the graphics card or of the virtual \
         machine). Trebuchet can also be started with \"--renderer software\".",
        errors.join("\n")
    );
    // `main` shows it in a message box.
    tracing::error!("{message}");
    Err(anyhow::anyhow!("{message}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opengl_first_then_wgpu_unless_one_is_chosen() {
        assert_eq!(renderers(None), vec![Renderer::OpenGl, Renderer::Wgpu]);
        assert_eq!(renderers(Some(Renderer::Software)), vec![Renderer::Software]);
        let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(renderer_from(&args(&["--renderer", "DX12"]), None), Some(Renderer::Wgpu));
        assert_eq!(renderer_from(&args(&["--renderer", "opengl"]), Some("wgpu".into())), Some(Renderer::OpenGl));
        assert_eq!(renderer_from(&args(&[]), Some("software".into())), Some(Renderer::Software));
        assert_eq!(renderer_from(&args(&[]), Some("nonsense".into())), None);
    }
}
