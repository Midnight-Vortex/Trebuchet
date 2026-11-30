//! The setup help in a window of its own (port of `DiscordBotHelpWindow` and `DiscordBotHelpViewModel`): what to click
//! in the Discord developer portal, in Discord and here, step by step. Plain: no settings, no token, nothing from the
//! bot. Without a second native window (some systems) it shows as a window inside Trebuchet.

use super::texts::{self, SETUP_GUIDE_URL};
use super::view::callout;
use crate::i18n::Lang;
use crate::theme::{self, Palette};
use crate::widgets::{self, Kind, Tone};
use egui::{Align, Align2, CornerRadius, Frame, Layout, Margin, RichText, Ui, ViewportId, vec2};
use egui_phosphor::regular as icon;

pub fn viewport_id() -> ViewportId {
    ViewportId::from_hash_of("trebuchet-discord-bot-help")
}

/// Draws the help window while `open`; closing it clears `open`.
pub fn show(ctx: &egui::Context, l: Lang, open: &mut bool) {
    let builder = egui::ViewportBuilder::default()
        .with_title(l.tr("DiscordBotHelpTitle"))
        .with_inner_size([900.0, 760.0])
        .with_min_inner_size([640.0, 480.0]);
    ctx.show_viewport_immediate(viewport_id(), builder, |ui, _class| {
        let p = Palette::current(ui.ctx());
        let mut close = false;
        egui::Panel::bottom("discord-bot-help-actions")
            .show_separator_line(false)
            .frame(Frame::new().fill(p.sidebar).inner_margin(Margin::symmetric(18, 10)))
            .show(ui, |ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    close = widgets::button(ui, Kind::Secondary, Some(icon::X), l.tr("DiscordBotHelpClose")).clicked();
                    if widgets::button(ui, Kind::Primary, Some(icon::ARROW_SQUARE_OUT), l.tr("DiscordBotHelpOpenGuide"))
                        .clicked()
                    {
                        ui.ctx().open_url(egui::OpenUrl::new_tab(SETUP_GUIDE_URL));
                    }
                });
            });
        egui::CentralPanel::default().frame(Frame::new().fill(p.bg)).show(ui, |ui| {
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                Frame::new().inner_margin(Margin::symmetric(28, 20)).show(ui, |ui| {
                    ui.set_max_width(820.0);
                    content(ui, l);
                });
            });
        });
        if close || ui.input(|i| i.viewport().close_requested()) {
            *open = false;
        }
    });
}

fn content(ui: &mut Ui, l: Lang) {
    let p = Palette::current(ui.ctx());
    ui.label(RichText::new(l.tr("DiscordBotHelpTitle")).font(theme::bold(24.0)).color(p.text));
    ui.add_space(12.0);
    // What this is about and what is needed.
    callout(ui, Tone::Info, icon::ROBOT, None, &texts::help_intro(l).join("\n\n"));
    ui.add_space(14.0);
    for step in texts::help_steps(l) {
        widgets::card(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let (rect, _) = ui.allocate_exact_size(vec2(34.0, 34.0), egui::Sense::hover());
                ui.painter().circle_filled(rect.center(), 17.0, p.soft(p.info));
                ui.painter().text(rect.center(), Align2::CENTER_CENTER, step.number, theme::bold(15.0), p.info);
                ui.add_space(6.0);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    widgets::caps(ui, &step.label(l));
                    ui.add(
                        egui::Label::new(RichText::new(step.title).font(theme::semibold(17.0)).color(p.text)).wrap(),
                    );
                });
            });
            ui.add_space(8.0);
            for paragraph in &step.paragraphs {
                ui.horizontal_top(|ui| {
                    ui.label(RichText::new(icon::CARET_RIGHT).color(p.text_muted));
                    ui.add(egui::Label::new(RichText::new(*paragraph).color(p.text)).wrap().selectable(true));
                });
            }
            if !step.hint.is_empty() {
                ui.add_space(6.0);
                Frame::new()
                    .fill(p.soft(p.warning))
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(Margin::same(10))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal_top(|ui| {
                            ui.label(RichText::new(icon::LIGHTBULB).color(p.warning));
                            ui.label(
                                RichText::new(l.tr("DiscordBotHelpHintLabel"))
                                    .font(theme::semibold(13.5))
                                    .color(p.text),
                            );
                            ui.add(egui::Label::new(RichText::new(step.hint).color(p.text)).wrap().selectable(true));
                        });
                    });
            }
        });
        ui.add_space(12.0);
    }
}
