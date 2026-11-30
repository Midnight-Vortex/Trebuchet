//! Server consoles (`ConsolePanel`, `MixedConsoleViewModel` of the original): server selector, tabs, source filters,
//! the mixed log in Hack, and the send box with the broadcast method.

use crate::app::AppState;
use crate::demo::{Level, Source};
use crate::i18n::LangExt;
use crate::theme::{self, Palette, tint};
use crate::widgets::{self, Kind, Tone, button, icon_button, segmented};
use egui::{Align, Color32, CornerRadius, Frame, Layout, Margin, RichText, Sense, Stroke, Ui, text::LayoutJob, vec2};
use egui_phosphor::regular as icon;

/// What the console keeps between frames.
pub struct ConsoleView {
    pub server: usize,
    pub tab: usize,
    pub input: String,
    pub method: usize,
    pub filters: [bool; 3],
    pub autoscroll: bool,
}

impl Default for ConsoleView {
    fn default() -> Self {
        Self { server: 0, tab: 0, input: String::new(), method: 1, filters: [true, true, true], autoscroll: true }
    }
}

pub fn show(ui: &mut Ui, s: &mut AppState) {
    let l = s.lang;
    let p = Palette::current(ui.ctx());
    let names: Vec<String> =
        s.demo.servers.iter().map(|x| format!("{} {} · {}", l.t("Instanz", "Instance"), x.instance, x.name)).collect();
    let names_ref: Vec<&str> = names.iter().map(String::as_str).collect();

    ui.horizontal(|ui| {
        super::dashboard::combo(ui, "console-server", &names_ref, &mut s.console.server, 300.0, true);
        widgets::pill(ui, Tone::Success, "Online · RCon", false);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            icon_button(ui, icon::ARROWS_OUT_SIMPLE, l.t("In eigenem Fenster", "Pop out"));
            icon_button(ui, icon::ERASER, l.t("Leeren", "Clear"));
            let label = l.t("Auto-Scroll", "Auto scroll");
            ui.label(RichText::new(label).font(theme::regular(12.5)).color(p.text_muted));
            widgets::toggle(ui, &mut s.console.autoscroll);
        });
    });
    ui.add_space(12.0);

    // Tabs as in the original.
    let tabs = [
        (icon::TERMINAL_WINDOW, l.t("Konsole", "Console")),
        (icon::WARNING_CIRCLE, l.t("Fehler", "Errors")),
        (icon::USERS, l.t("Spieler", "Players")),
        (icon::CHATS, "Chat"),
        (icon::PUZZLE_PIECE, "Mods"),
        (icon::STEAM_LOGO, "Steam"),
        (icon::FLASK, "Trebuchet"),
        (icon::NOTE_PENCIL, "Engine.ini"),
        (icon::NOTE_PENCIL, "ServerSettings.ini"),
        (icon::NOTE_PENCIL, "Game.ini"),
    ];
    // The tabs wrap in a narrow window.
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        for (i, (glyph, label)) in tabs.iter().enumerate() {
            if tab(ui, glyph, label, s.console.tab == i).clicked() {
                s.console.tab = i;
            }
        }
    });
    let y = ui.cursor().top();
    ui.painter().line_segment(
        [egui::pos2(ui.max_rect().left(), y), egui::pos2(ui.max_rect().right(), y)],
        Stroke::new(1.0, p.border),
    );
    ui.add_space(14.0);

    // Source filters (RCon, server log, Trebuchet), saved per instance in the original.
    ui.horizontal(|ui| {
        widgets::caps(ui, l.t("Quellen", "Sources"));
        let names = ["RCon", l.t("Server-Log", "Server log"), "Trebuchet"];
        let colors = [p.info, p.text_muted, p.accent];
        for i in 0..3 {
            if filter_chip(ui, names[i], colors[i], s.console.filters[i]).clicked() {
                s.console.filters[i] = !s.console.filters[i];
            }
        }
    });
    ui.add_space(8.0);

    // The log.
    Frame::new()
        .fill(p.console_bg)
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::symmetric(16, 14))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.set_min_height(380.0);
            ui.spacing_mut().item_spacing.y = 5.0;
            for line in &s.demo.console {
                let shown = match line.source {
                    Source::Rcon => s.console.filters[0],
                    Source::Server => s.console.filters[1],
                    Source::Trebuchet => s.console.filters[2],
                };
                let in_tab = match s.console.tab {
                    1 => line.level == Level::Error || line.level == Level::Warning,
                    2 => line.text.contains("Join") || line.text.contains("disconnected"),
                    3 => line.level == Level::Chat,
                    4 => line.category == "LogMods",
                    6 => line.source == Source::Trebuchet,
                    0 => true,
                    _ => false,
                };
                if !(shown && in_tab) {
                    continue;
                }
                let mut job = LayoutJob::default();
                // Long lines wrap inside the console instead of running out of it.
                job.wrap.max_width = ui.available_width();
                let mono = egui::FontId::monospace(12.5);
                let fmt = |color: Color32| egui::TextFormat { font_id: mono.clone(), color, ..Default::default() };
                job.append(line.time, 0.0, fmt(p.text_faint));
                let (cat_color, text_color) = match (line.source, line.level) {
                    (_, Level::Error) => (p.danger, p.danger),
                    (_, Level::Warning) => (p.warning, p.warning),
                    (_, Level::Chat) => (p.purple, p.text),
                    (Source::Rcon, _) => (p.info, p.info),
                    (Source::Trebuchet, _) => (p.accent, p.text),
                    _ => (p.text_muted, p.text),
                };
                job.append(&format!("{:<15}", line.category), 14.0, fmt(cat_color));
                job.append(line.text, 10.0, fmt(text_color));
                ui.label(job);
            }
            if s.console.tab >= 7 {
                ui.label(
                    RichText::new("[ServerSettings]\nserverRegion=0\nAdminPassword=••••••\nIsBattlEyeEnabled=False\nIsVACEnabled=True")
                        .font(egui::FontId::monospace(12.5))
                        .color(p.text),
                );
            }
        });
    ui.add_space(10.0);

    // Send box.
    Frame::new()
        .fill(p.surface)
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::same(8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let methods = [("", "RCon"), ("", "broadcast"), ("", "server"), ("", "totpop")];
                segmented(ui, "console-method", &methods, &mut s.console.method);
                let width = ui.available_width() - 110.0;
                ui.add(
                    egui::TextEdit::singleline(&mut s.console.input)
                        .hint_text(
                            l.t(
                                "Nachricht an alle Spieler …  (↑ ↓ Verlauf)",
                                "Message to all players …  (↑ ↓ history)",
                            ),
                        )
                        .desired_width(width)
                        .margin(Margin::symmetric(10, 8)),
                );
                button(ui, Kind::Primary, Some(icon::PAPER_PLANE_RIGHT), l.t("Senden", "Send"));
            });
        });
}

fn tab(ui: &mut Ui, glyph: &str, label: &str, active: bool) -> egui::Response {
    let p = Palette::current(ui.ctx());
    let text = format!("{glyph}  {label}");
    let font = if active { theme::semibold(13.0) } else { theme::regular(13.0) };
    let galley = ui.painter().layout_no_wrap(text, font, Color32::PLACEHOLDER);
    let (rect, response) = ui.allocate_exact_size(galley.size() + vec2(20.0, 18.0), Sense::click());
    let color = if active || response.hovered() { p.text } else { p.text_muted };
    if response.hovered() && !active {
        ui.painter().rect_filled(rect.shrink2(vec2(0.0, 3.0)), CornerRadius::same(8), p.raised);
    }
    ui.painter().galley(rect.center() - galley.size() / 2.0, galley, color);
    if active {
        let bar = egui::Rect::from_min_max(
            egui::pos2(rect.left() + 8.0, rect.bottom() - 2.5),
            egui::pos2(rect.right() - 8.0, rect.bottom()),
        );
        ui.painter().rect_filled(bar, CornerRadius::same(2), p.accent);
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn filter_chip(ui: &mut Ui, label: &str, color: Color32, on: bool) -> egui::Response {
    let p = Palette::current(ui.ctx());
    let galley = ui.painter().layout_no_wrap(label.to_owned(), theme::semibold(12.0), Color32::PLACEHOLDER);
    let (rect, response) = ui.allocate_exact_size(galley.size() + vec2(34.0, 10.0), Sense::click());
    let (fill, stroke, fg) = if on {
        (p.soft(color), Stroke::new(1.0, tint(color, 0.45)), p.text)
    } else {
        (Color32::TRANSPARENT, Stroke::new(1.0, p.border), p.text_faint)
    };
    ui.painter().rect(rect, CornerRadius::same(13), fill, stroke, egui::StrokeKind::Inside);
    ui.painter().circle_filled(
        egui::pos2(rect.left() + 13.0, rect.center().y),
        3.5,
        if on { color } else { p.text_faint },
    );
    ui.painter().galley(egui::pos2(rect.left() + 23.0, rect.center().y - galley.size().y / 2.0), galley, fg);
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}
