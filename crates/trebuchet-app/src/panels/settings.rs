//! Settings (`SettingsPanel` of the original), with the new choice of the download backend.

use crate::app::AppState;
use crate::i18n::{Lang, LangExt};
use crate::theme::{self, Palette, ThemeMode};
use crate::widgets::{self, Kind, Tone, button, card, chip, field, segmented, toggle_row};
use egui::{Align, Layout, RichText, Ui, vec2};
use egui_phosphor::regular as icon;
use trebuchet_steam::BackendKind;

pub fn show(ui: &mut Ui, s: &mut AppState) {
    let l = s.lang;
    let p = Palette::current(ui.ctx());
    ui.spacing_mut().item_spacing = vec2(16.0, 16.0);
    let wide = ui.available_width() > 1100.0;
    if wide {
        ui.columns(2, |cols| {
            appearance(&mut cols[0], s);
            updates(&mut cols[0], s);
            downloads(&mut cols[1], s);
            folders(&mut cols[1], s);
            super::migration::card(&mut cols[0], s);
        });
    } else {
        appearance(ui, s);
        downloads(ui, s);
        updates(ui, s);
        folders(ui, s);
        super::migration::card(ui, s);
    }
    ui.label(
        RichText::new(format!(
            "{}  {}",
            icon::INFO,
            l.t(
                "Entwurf: Änderungen wirken sofort auf das Aussehen, gespeichert wird ab Phase 1 (settings.*.json wie im Original).",
                "Draft: changes apply to the look at once; saving follows in phase 1 (settings.*.json as in the original)."
            )
        ))
        .font(theme::regular(12.0))
        .color(p.text_faint),
    );
}

fn header(ui: &mut Ui, glyph: &str, tone: Tone, title: &str, sub: &str) {
    let p = Palette::current(ui.ctx());
    ui.horizontal(|ui| {
        widgets::icon_tile(ui, glyph, tone.color(p), 36.0);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            ui.label(RichText::new(title).font(theme::semibold(15.5)).color(p.text));
            ui.label(RichText::new(sub).font(theme::regular(12.0)).color(p.text_muted));
        });
    });
    ui.add_space(4.0);
}

fn appearance(ui: &mut Ui, s: &mut AppState) {
    let l = s.lang;
    card(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 12.0;
        header(
            ui,
            icon::PALETTE,
            Tone::Accent,
            l.t("Darstellung", "Appearance"),
            l.t("Schatten und Licht, Sprache, Menü", "Shadow and light, language, menu"),
        );
        field(ui, "Theme", |ui| {
            let mut selected = match s.theme {
                ThemeMode::Schatten => 0,
                ThemeMode::Licht => 1,
                ThemeMode::System => 2,
            };
            let options = [
                (icon::MOON_STARS, l.t("Schatten", "Shadow")),
                (icon::SUN, l.t("Licht", "Light")),
                (icon::DESKTOP, "System"),
            ];
            if segmented(ui, "settings-theme", &options, &mut selected).changed() {
                s.theme = [ThemeMode::Schatten, ThemeMode::Licht, ThemeMode::System][selected];
            }
        });
        field(ui, l.t("Sprache", "Language"), |ui| {
            const LANGS: [Lang; 3] = [Lang::De, Lang::En, Lang::Fr];
            let mut selected = LANGS.iter().position(|x| *x == s.lang).unwrap_or(0);
            let options: Vec<(&str, &str)> = LANGS.iter().map(|x| ("", x.native_name())).collect();
            if segmented(ui, "settings-lang", &options, &mut selected).changed() {
                s.lang = LANGS[selected];
            }
        });
        toggle_row(
            ui,
            l.t("Auslastung anzeigen", "Show the load"),
            Some(l.t(
                "CPU, Speicher und Laufzeit von Spiel und Servern im Dashboard",
                "CPU, memory and uptime of the game and the servers on the dashboard",
            )),
            &mut s.display_process_performance,
        );
        toggle_row(
            ui,
            l.t("Menü eingeklappt", "Collapsed menu"),
            Some(l.t("Nur Icons in der Navigation", "Icons only in the navigation")),
            &mut s.folded,
        );
    });
}

fn downloads(ui: &mut Ui, s: &mut AppState) {
    let l = s.lang;
    let p = Palette::current(ui.ctx());
    card(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 12.0;
        header(
            ui,
            icon::CLOUD_ARROW_DOWN,
            Tone::Info,
            l.t("Downloads", "Downloads"),
            l.t("Mods und Server von Steam", "Mods and servers from Steam"),
        );
        field(ui, l.t("Downloader", "Downloader"), |ui| {
            let mut selected = if s.backend.primary == BackendKind::Steamroom { 0 } else { 1 };
            let options = [(icon::LIGHTNING, "steamroom"), (icon::PACKAGE, "DepotDownloader")];
            if segmented(ui, "settings-backend", &options, &mut selected).changed() {
                s.backend.primary = if selected == 0 { BackendKind::Steamroom } else { BackendKind::DepotDownloader };
            }
            let text = match s.backend.primary {
                BackendKind::Steamroom => l.t(
                    "Empfohlen: lädt direkt in Trebuchet, ohne weiteres Programm.",
                    "Recommended: downloads inside Trebuchet, no extra program.",
                ),
                BackendKind::DepotDownloader => l.t(
                    "Startet DepotDownloader als eigenes Programm (Pfad unten).",
                    "Runs DepotDownloader as a separate program (path below).",
                ),
            };
            ui.label(RichText::new(text).font(theme::regular(12.0)).color(p.text_muted));
        });
        let other = widgets::backend_name(s.backend.primary.other());
        let hint = match l {
            Lang::De => format!("Scheitert der Download, versucht es {other}. Nie nach einem Abbruch."),
            Lang::En | Lang::Fr => format!("If a download fails, {other} tries. Never after a cancel."),
        };
        toggle_row(ui, l.t("Automatisch umschalten", "Switch automatically"), Some(&hint), &mut s.backend.fallback);
        field(ui, l.t("Pfad zu DepotDownloader", "Path to DepotDownloader"), |ui| {
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut s.settings.depot_path)
                        .hint_text(l.t("Neben Trebuchet oder im PATH suchen", "Look next to Trebuchet or in PATH"))
                        .desired_width(ui.available_width() - 130.0)
                        .margin(egui::Margin::symmetric(10, 8)),
                );
                button(ui, Kind::Secondary, Some(icon::FOLDER_OPEN), l.t("Wählen", "Browse"));
            });
        });
        field(ui, l.t("Parallele Downloads", "Parallel downloads"), |ui| {
            ui.horizontal(|ui| {
                widgets::slider(ui, &mut s.backend.max_downloads, 1..=16, 220.0);
                chip(ui, Tone::Neutral, &s.backend.max_downloads.to_string());
            });
        });
    });
}

fn updates(ui: &mut Ui, s: &mut AppState) {
    let l = s.lang;
    card(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 12.0;
        header(
            ui,
            icon::ARROWS_CLOCKWISE,
            Tone::Warning,
            l.t("Updates", "Updates"),
            l.t("Wann Trebuchet nach Mod- und Server-Updates sieht", "When Trebuchet looks for mod and server updates"),
        );
        field(ui, l.t("Automatische Updates", "Automatic updates"), |ui| {
            let options = [
                ("", l.t("Nie", "Never")),
                ("", l.t("Beim Start", "On start")),
                ("", l.t("Prüfen und neu starten", "Check and restart")),
            ];
            segmented(ui, "settings-autoupdate", &options, &mut s.settings.auto_update);
        });
        ui.horizontal(|ui| {
            field(ui, l.t("Prüfintervall", "Check interval"), |ui| chip(ui, Tone::Neutral, "5 min"));
            ui.add_space(20.0);
            field(ui, l.t("Warnzeit vor Update-Neustart", "Warning before update restart"), |ui| {
                chip(ui, Tone::Neutral, "15 min")
            });
        });
        toggle_row(
            ui,
            l.t("Nach Absturz neu starten", "Restart after a crash"),
            Some(l.t("Höchstens 3-mal in 30 min", "At most 3 times in 30 min")),
            &mut s.settings.restart_after_crash,
        );
        toggle_row(
            ui,
            l.t("System wach halten", "Keep the system awake"),
            Some(l.t("Solange ein Server läuft", "While a server runs")),
            &mut s.settings.keep_awake,
        );
        toggle_row(ui, l.t("Vor dem Beenden warnen", "Warn before killing"), None, &mut s.settings.warn_on_kill);
    });
}

fn folders(ui: &mut Ui, s: &mut AppState) {
    let l = s.lang;
    let p = Palette::current(ui.ctx());
    card(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 12.0;
        header(
            ui,
            icon::FOLDER,
            Tone::Success,
            l.t("Verzeichnisse", "Folders"),
            l.t("Wo Server, Mods und Saves liegen", "Where servers, mods and saves live"),
        );
        for (label, value) in [
            (l.t("Heruntergeladene Daten", "Downloaded data"), s.settings.data_dir.clone()),
            (l.t("Saves und Profile", "Saves and profiles"), r"C:\Users\…\Documents\totchinuko\trebuchet".to_string()),
        ] {
            field(ui, label, |ui| {
                ui.horizontal(|ui| {
                    egui::Frame::new()
                        .fill(p.well)
                        .stroke(egui::Stroke::new(1.0, p.border))
                        .corner_radius(egui::CornerRadius::same(9))
                        .inner_margin(egui::Margin::symmetric(10, 8))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width() - 250.0);
                            ui.add(
                                egui::Label::new(
                                    RichText::new(value).font(egui::FontId::monospace(12.5)).color(p.text),
                                )
                                .truncate(),
                            );
                        });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        button(ui, Kind::Ghost, Some(icon::ARROW_COUNTER_CLOCKWISE), l.t("Zurücksetzen", "Reset"));
                        button(ui, Kind::Secondary, Some(icon::FOLDER_OPEN), l.t("Ändern", "Change"));
                    });
                });
            });
        }
    });
}
