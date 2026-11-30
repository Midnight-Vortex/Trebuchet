//! The crash window (port of `tot-gui-lib/CrashHandlerWindow`): when Trebuchet crashed and does not restart itself,
//! it shows what happened, the call stack (folded) and offers to save the report. A crashed process cannot draw any
//! more, so the crash handler writes the report next to the logs and starts `trebuchet --crash-window <file>`, then
//! waits for it to close before it ends.

use crate::theme::{self, Palette};
use crate::widgets::{self, Kind, Tone};
use egui::{RichText, ScrollArea, Ui};
use egui_phosphor::regular as icon;
use std::path::{Path, PathBuf};
use trebuchet_support::crash::CrashPayload;

/// Registers the window with the crash handler: the payload goes to a file and a new Trebuchet shows it.
pub fn register(handler: &trebuchet_support::crash::handler::CrashHandler, log_dir: PathBuf) {
    handler.set_crash_window(move |payload: &CrashPayload| {
        let file = log_dir.join(format!("crash-window-{}.json", std::process::id()));
        if let Err(e) = payload.save(&file) {
            tracing::error!("cannot write the crash report for the window: {e}");
            return;
        }
        let Ok(exe) = std::env::current_exe() else { return };
        match std::process::Command::new(exe).arg("--crash-window").arg(&file).status() {
            Ok(_) => {}
            Err(e) => tracing::error!("cannot show the crash window: {e}"),
        }
        let _ = std::fs::remove_file(&file);
    });
}

/// `trebuchet --crash-window <file>`: the window alone.
pub fn run(file: &Path) -> anyhow::Result<()> {
    let text = std::fs::read_to_string(file)?;
    let payload: CrashPayload = serde_json::from_str(&text)?;
    let viewport = egui::ViewportBuilder::default()
        .with_title("Tot!Trebuchet — Crash")
        .with_inner_size([720.0, 520.0])
        .with_min_inner_size([520.0, 360.0]);
    let options = eframe::NativeOptions { viewport, ..Default::default() };
    eframe::run_native(
        "Trebuchet crash",
        options,
        Box::new(move |cc| {
            theme::install_fonts(&cc.egui_ctx);
            theme::install_styles(&cc.egui_ctx);
            Ok(Box::new(CrashWindow { payload, folded: true, saved: None }))
        }),
    )
    .map_err(|e| anyhow::anyhow!("{e}"))
}

struct CrashWindow {
    payload: CrashPayload,
    folded: bool,
    saved: Option<Result<PathBuf, String>>,
}

impl eframe::App for CrashWindow {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let p = Palette::current(ui.ctx());
        egui::CentralPanel::default().frame(egui::Frame::new().fill(p.bg).inner_margin(20)).show(ui, |ui| {
            ui.horizontal(|ui| {
                widgets::icon_tile(ui, icon::WARNING_OCTAGON, Tone::Danger.color(p), 40.0);
                ui.vertical(|ui| {
                    ui.label(RichText::new("Trebuchet crashed").font(theme::bold(20.0)).color(p.text));
                    ui.label(
                        RichText::new(format!("Version {}", self.payload.trebuchet_version))
                            .font(theme::regular(12.0))
                            .color(p.text_muted),
                    );
                });
            });
            ui.add_space(12.0);
            ui.label(RichText::new(&self.payload.message).font(theme::regular(14.0)).color(p.text));
            ui.add_space(12.0);
            let glyph = if self.folded { icon::CARET_RIGHT } else { icon::CARET_DOWN };
            if ui.button(format!("{glyph}  Call Stack")).clicked() {
                self.folded = !self.folded;
            }
            if !self.folded {
                widgets::card(ui, |ui| {
                    ScrollArea::vertical().max_height(ui.available_height() - 80.0).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        for line in &self.payload.call_stack {
                            ui.label(RichText::new(line).font(egui::FontId::monospace(11.5)).color(p.text_muted));
                        }
                    });
                });
            }
            ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
                ui.horizontal(|ui| {
                    if widgets::button(ui, Kind::Primary, Some(icon::FLOPPY_DISK), "Save Report").clicked()
                        && let Some(path) = rfd::FileDialog::new()
                            .set_file_name("trebuchet-crash.json")
                            .add_filter("JSON", &["json"])
                            .save_file()
                    {
                        self.saved = Some(self.payload.save(&path).map(|()| path).map_err(|e| e.to_string()));
                    }
                    if widgets::button(ui, Kind::Secondary, Some(icon::SIGN_OUT), "Exit").clicked() {
                        ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                    match &self.saved {
                        Some(Ok(path)) => {
                            widgets::pill(ui, Tone::Success, &format!("Saved: {}", path.display()), false);
                        }
                        Some(Err(e)) => {
                            widgets::pill(ui, Tone::Danger, e, false);
                        }
                        None => {}
                    }
                });
            });
        });
    }
}
