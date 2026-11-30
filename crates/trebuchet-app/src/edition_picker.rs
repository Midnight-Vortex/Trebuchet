//! The edition picker (`GameBuildWindow`, `GameBuildViewModel`): Trebuchet started without `--live`, `--enhanced` or
//! `--ptc` asks which game to manage. The choice starts Trebuchet again with the switch (a window event loop exists
//! once per process), so the edition is fixed for the whole session as in the original.

use crate::i18n::{Lang, LangExt};
use crate::theme::{self, Palette, ThemeMode};
use crate::widgets::{self, Tone};
use egui::{RichText, Sense, Ui, vec2};
use egui_phosphor::regular as icon;
use trebuchet_core::GameEdition;

/// Shows the picker; returns when the window closes.
pub fn run(theme_mode: ThemeMode, lang: Lang, screenshot: Option<std::path::PathBuf>) -> anyhow::Result<()> {
    let viewport = egui::ViewportBuilder::default()
        .with_title("Tot!Trebuchet")
        .with_inner_size([760.0, 380.0])
        .with_resizable(false);
    let options = eframe::NativeOptions { viewport, ..Default::default() };
    eframe::run_native(
        "Trebuchet",
        options,
        Box::new(move |cc| {
            theme::install_fonts(&cc.egui_ctx);
            theme::install_styles(&cc.egui_ctx);
            cc.egui_ctx.set_theme(theme_mode.preference());
            Ok(Box::new(Picker { lang, error: None, screenshot, frame: 0 }))
        }),
    )
    .map_err(|e| anyhow::anyhow!("{e}"))
}

struct Picker {
    /// `--screenshot` of the picker.
    screenshot: Option<std::path::PathBuf>,
    frame: u32,
    lang: Lang,
    /// Why starting the chosen edition failed; the picker stays usable.
    error: Option<String>,
}

impl eframe::App for Picker {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let p = Palette::current(ui.ctx());
        let l = self.lang;
        egui::CentralPanel::default().frame(egui::Frame::new().fill(p.bg).inner_margin(28)).show(ui, |ui| {
            ui.horizontal(|ui| {
                crate::logo::flask(ui, 44.0, 0.6, ui.input(|i| i.time) as f32, false);
                ui.vertical(|ui| {
                    ui.label(RichText::new("Trebuchet").font(theme::bold(24.0)).color(p.text));
                    ui.label(
                        RichText::new(
                            l.t("Welches Spiel soll Trebuchet verwalten?", "Which game should Trebuchet manage?"),
                        )
                        .font(theme::regular(13.5))
                        .color(p.text_muted),
                    );
                });
            });
            ui.add_space(24.0);
            let editions = [
                (
                    GameEdition::Legacy,
                    icon::CASTLE_TURRET,
                    l.t("Das ursprüngliche Conan Exiles", "The original Conan Exiles"),
                ),
                (GameEdition::Enhanced, icon::SPARKLE, l.t("Conan Exiles auf Unreal 5", "Conan Exiles on Unreal 5")),
                (GameEdition::EnhancedPtc, icon::FLASK, l.t("Testserver von Enhanced", "Test server of Enhanced")),
            ];
            ui.columns(3, |cols| {
                for (col, (edition, glyph, text)) in cols.iter_mut().zip(editions) {
                    if card(col, glyph, edition.display_name(), text) {
                        self.error = start(edition).err().map(|e| e.to_string());
                        if self.error.is_none() {
                            col.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                    }
                }
            });
            ui.add_space(16.0);
            if let Some(error) = &self.error {
                widgets::pill(ui, Tone::Danger, error, false);
            } else {
                ui.label(
                    RichText::new(l.t(
                        "Tipp: Mit --live, --enhanced oder --ptc startet Trebuchet direkt mit dieser Edition.",
                        "Tip: with --live, --enhanced or --ptc Trebuchet starts with that edition directly.",
                    ))
                    .font(theme::regular(12.0))
                    .color(p.text_faint),
                );
            }
        });
        if let Some(path) = &self.screenshot {
            self.frame += 1;
            crate::app::capture_screenshot(ui, path, self.frame);
        }
    }
}

/// One edition as a large button.
fn card(ui: &mut Ui, glyph: &str, title: &str, text: &str) -> bool {
    let p = Palette::current(ui.ctx());
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 190.0), Sense::click());
    let hovered = response.hovered();
    let fill = if hovered { p.raised } else { p.surface };
    let stroke = if hovered { p.accent } else { p.border };
    ui.painter().rect(rect, 14.0, fill, egui::Stroke::new(1.0, stroke), egui::StrokeKind::Inside);
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink(18.0)));
    child.vertical_centered(|ui| {
        ui.add_space(14.0);
        widgets::icon_tile(ui, glyph, if hovered { p.accent } else { p.text_muted }, 46.0);
        ui.add_space(12.0);
        ui.label(RichText::new(title).font(theme::semibold(17.0)).color(p.text));
        ui.add_space(4.0);
        ui.label(RichText::new(text).font(theme::regular(12.5)).color(p.text_muted));
    });
    response.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

/// Starts Trebuchet for `edition` (`--restart`: this process still holds the single instance mutex).
fn start(edition: GameEdition) -> std::io::Result<()> {
    let exe = std::env::current_exe()?;
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    args.extend(edition.cli_args().iter().map(|a| a.to_string()));
    args.push(trebuchet_os::instance::RESTART_ARG.to_string());
    std::process::Command::new(exe).args(args).spawn().map(drop)
}
