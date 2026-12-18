//! Settings (`SettingsPanel` of the original): the same fields, saved to the same files right after a change, plus
//! the choice of the downloader (new) and Move & back up.

use crate::app::AppState;
use crate::fields::{self, Field};
use crate::i18n::{Lang, LangExt};
use crate::operations;
use crate::store::File;
use crate::theme::{self, Palette, ThemeMode};
use crate::widgets::{self, Kind, Tone, button, button_enabled, segmented};
use egui::{RichText, Ui, vec2};
use egui_phosphor::regular as icon;
use std::time::Duration;
use trebuchet_data::config::auto_update_status;
use trebuchet_data::{Config, TimeSpan, UiConfig};
use trebuchet_steam::BackendKind;

pub fn show(ui: &mut Ui, s: &mut AppState) {
    let p = Palette::current(ui.ctx());
    // The gap between the columns; the gaps inside the cards stay those of the theme.
    ui.spacing_mut().item_spacing = vec2(16.0, 8.0);
    problems(ui, s);
    if ui.available_width() > 1180.0 {
        ui.columns(2, |cols| {
            appearance(&mut cols[0], s);
            behaviour(&mut cols[0], s);
            updates(&mut cols[0], s);
            installation(&mut cols[1], s);
            downloads(&mut cols[1], s);
            crate::modapi::card(&mut cols[1], s);
            super::migration::card(&mut cols[1], s);
        });
    } else {
        installation(ui, s);
        appearance(ui, s);
        downloads(ui, s);
        updates(ui, s);
        behaviour(ui, s);
        crate::modapi::card(ui, s);
        super::migration::card(ui, s);
    }
    let l = s.lang;
    let saved = match s.store.path(File::Config) {
        Some(path) => format!("{}  {}", l.t("Gespeichert in", "Saved in"), path.display()),
        None if s.sample => l.t("Beispieldaten: nichts wird gespeichert.", "Sample data: nothing is saved.").into(),
        None => l.t("Diese Einstellungen werden nicht gespeichert.", "These settings are not saved.").into(),
    };
    ui.label(RichText::new(format!("{}  {saved}", icon::FLOPPY_DISK)).font(theme::regular(12.0)).color(p.text_faint));
}

/// Files that could not be read or written.
fn problems(ui: &mut Ui, s: &mut AppState) {
    if s.store.problems.is_empty() {
        return;
    }
    let p = Palette::current(ui.ctx());
    let l = s.lang;
    widgets::status_card(ui, Tone::Danger.color(p), |ui| {
        ui.label(
            RichText::new(l.t("Einstellungsdateien mit Problemen", "Settings files with problems"))
                .font(theme::semibold(14.0))
                .color(p.text),
        );
        for problem in &s.store.problems {
            ui.label(RichText::new(problem).font(theme::regular(12.5)).color(p.text_muted));
        }
        ui.label(
            RichText::new(l.t(
                "Eine Datei einer neueren Version wird nicht überschrieben; es gelten die Standardwerte.",
                "A file of a newer version is not overwritten; the defaults apply.",
            ))
            .font(theme::regular(12.0))
            .color(p.text_faint),
        );
    });
}

fn appearance(ui: &mut Ui, s: &mut AppState) {
    let l = s.lang;
    fields::section(ui, icon::PALETTE, Tone::Accent, l.t("Darstellung", "Appearance"), |ui| {
        let f = Field::new(l.tr("SettingPlateformTheme")).text(l.tr("SettingPlateformThemeText"));
        let (changed, reset) = fields::custom(ui, l, f, s.theme == ThemeMode::System, |ui| {
            let mut selected = match s.theme {
                ThemeMode::Schatten => 0,
                ThemeMode::Licht => 1,
                ThemeMode::System => 2,
            };
            let options = [
                (icon::MOON_STARS, l.t("Schatten", "Shadow")),
                (icon::SUN, l.t("Licht", "Light")),
                (icon::DESKTOP, l.tr("SettingPlateformThemeDefault")),
            ];
            let changed = segmented(ui, "settings-theme", &options, &mut selected).changed();
            if changed {
                s.theme = [ThemeMode::Schatten, ThemeMode::Licht, ThemeMode::System][selected];
            }
            changed
        });
        if reset && !changed {
            s.theme = ThemeMode::System;
        }

        let f = Field::new(l.tr("OnBoardingLanguageChange"));
        fields::custom(ui, l, f, true, |ui| {
            const LANGS: [Lang; 3] = [Lang::De, Lang::En, Lang::Fr];
            let mut selected = LANGS.iter().position(|x| *x == s.lang).unwrap_or(0);
            let options: Vec<(&str, &str)> = LANGS.iter().map(|x| ("", x.native_name())).collect();
            let changed = segmented(ui, "settings-lang", &options, &mut selected).changed();
            if changed {
                s.lang = LANGS[selected];
            }
            changed
        });

        let ui_changed = fields::toggle(
            ui,
            l,
            Field::new(l.t("Auslastung anzeigen", "Show the load")).text(l.t(
                "CPU, Speicher und Laufzeit von Spiel und Servern im Dashboard",
                "CPU, memory and uptime of the game and the servers on the dashboard",
            )),
            &mut s.store.ui.display_process_performance,
            UiConfig::DISPLAY_PROCESS_PERFORMANCE_DEFAULT,
        ) | fields::toggle(
            ui,
            l,
            Field::new(l.t("Menü eingeklappt", "Collapsed menu"))
                .text(l.t("Nur Icons in der Navigation (Strg+B)", "Icons only in the navigation (Ctrl+B)")),
            &mut s.folded,
            false,
        ) | fields::toggle(
            ui,
            l,
            Field::new(l.tr("SettingExperiments")).text(l.tr("SettingExperimentsText")).experiment(true),
            &mut s.store.ui.experiments,
            UiConfig::EXPERIMENTS_DEFAULT,
        ) | fields::toggle(
            ui,
            l,
            Field::new(l.tr("SettingDebugMode")).text(l.tr("SettingDebugModeText")),
            &mut s.store.ui.debug_mode,
            UiConfig::DEBUG_MODE_DEFAULT,
        );
        if ui_changed {
            s.store.changed(File::Ui);
        }
    });
}

fn behaviour(ui: &mut Ui, s: &mut AppState) {
    let l = s.lang;
    fields::section(ui, icon::SLIDERS_HORIZONTAL, Tone::Neutral, l.tr("CatMiscellaneous"), |ui| {
        if cfg!(windows) {
            let name = trebuchet_os::autostart::auto_start_name(s.edition);
            let enabled = *s.settings.run_on_logon.get_or_insert_with(|| trebuchet_os::autostart::has_logon_run(name));
            let mut value = enabled;
            let f = Field::new(l.tr("SettingRunOnLogon")).text(l.tr("SettingRunOnLogonText")).enabled(!s.sample);
            if fields::toggle(ui, l, f, &mut value, false) {
                let done = match (value, trebuchet_os::autostart::current_auto_start_value(s.edition)) {
                    (true, Some(data)) => trebuchet_os::autostart::set_logon_run(name, &data),
                    (true, None) => false,
                    (false, _) => trebuchet_os::autostart::remove_logon_run(name),
                };
                s.settings.run_on_logon = Some(if done { value } else { enabled });
            }
        }
        let changed = fields::toggle(
            ui,
            l,
            Field::new(l.tr("SettingAutoRestartAfterCrash")).text(l.tr("SettingAutoRestartAfterCrashText")),
            &mut s.store.ui.auto_restart_after_crash,
            UiConfig::AUTO_RESTART_AFTER_CRASH_DEFAULT,
        ) | fields::toggle(
            ui,
            l,
            Field::new(l.tr("SettingKeepSystemAwake")).text(l.tr("SettingKeepSystemAwakeText")),
            &mut s.store.ui.keep_system_awake,
            UiConfig::KEEP_SYSTEM_AWAKE_DEFAULT,
        ) | fields::toggle(
            ui,
            l,
            Field::new(l.tr("SettingDisplayWarningOnKill")).text(l.tr("SettingDisplayWarningOnKillText")),
            &mut s.store.ui.display_warning_on_kill,
            UiConfig::DISPLAY_WARNING_ON_KILL_DEFAULT,
        );
        if changed {
            s.store.changed(File::Ui);
        }
    });
}

fn updates(ui: &mut Ui, s: &mut AppState) {
    let l = s.lang;
    fields::section(ui, icon::ARROWS_CLOCKWISE, Tone::Warning, l.tr("CatUpdates"), |ui| {
        let config = &mut s.store.config;
        let mut status = config.auto_update_status.clamp(0, 2) as usize;
        let options = [
            l.tr("SettingAutoUpdateStatusNever"),
            l.tr("SettingAutoUpdateStatusLaunchOnly"),
            l.tr("SettingAutoUpdateStatusCheck"),
        ];
        let mut changed = fields::combo(
            ui,
            l,
            Field::new(l.tr("SettingAutoUpdateStatus")).text(l.tr("SettingAutoUpdateStatusText")),
            &mut status,
            &options,
            Config::AUTO_UPDATE_STATUS_DEFAULT as usize,
        );
        config.auto_update_status = status as i32;

        changed |= duration(
            ui,
            l,
            Field::new(l.tr("SettingUpdateCheckFrequency"))
                .enabled(config.auto_update_status == auto_update_status::CHECK_FOR_UPDATES),
            &mut config.update_check_frequency,
            Config::UPDATE_CHECK_FREQUENCY_DEFAULT,
            (Duration::from_secs(5 * 60), None),
        );
        changed |= duration(
            ui,
            l,
            Field::new(l.tr("SettingUpdateRestartCountdown")).text(l.tr("SettingUpdateRestartCountdownText")),
            &mut config.update_restart_countdown,
            Config::UPDATE_RESTART_COUNTDOWN_DEFAULT,
            (Duration::ZERO, Config::UPDATE_RESTART_COUNTDOWN_MAXIMUM.to_duration()),
        );
        changed |= fields::toggle(
            ui,
            l,
            Field::new(l.tr("SettingVerifyAll")).text(l.tr("SettingVerifyAllText")),
            &mut config.verify_all,
            false,
        );
        changed |= fields::toggle(
            ui,
            l,
            Field::new(l.tr("SettingBackupZstd")).text(l.tr("SettingBackupZstdText")),
            &mut config.backup_zstd,
            false,
        );
        if changed {
            s.store.changed(File::Config);
        }
    });
}

/// A duration of the settings (`DurationField` with its minimum and maximum).
fn duration(
    ui: &mut Ui,
    l: Lang,
    f: Field<'_>,
    value: &mut TimeSpan,
    default: TimeSpan,
    (min, max): (Duration, Option<Duration>),
) -> bool {
    let mut d = value.to_duration().unwrap_or_default();
    let default = default.to_duration().unwrap_or_default();
    if !fields::duration(ui, l, f, &mut d, default) {
        return false;
    }
    d = d.max(min);
    if let Some(max) = max {
        d = d.min(max);
    }
    let new = TimeSpan::from_duration(d);
    let changed = new != *value;
    *value = new;
    changed
}

fn installation(ui: &mut Ui, s: &mut AppState) {
    let l = s.lang;
    let p = Palette::current(ui.ctx());
    fields::section(ui, icon::HARD_DRIVES, Tone::Success, l.tr("OnBoardingUsageChoice"), |ui| {
        // The game: where it is, and whether Trebuchet manages its files.
        let valid = s.client_install_valid();
        let f = Field::new(l.tr("SettingClientInstallation")).text(l.tr("SettingClientInstallationText"));
        fields::custom(ui, l, f, true, |ui| {
            ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    path_line(ui, &s.store.config.client_path, l.t("Nicht gesetzt", "Not set"), 250.0);
                    let label = if valid { l.tr("Change") } else { l.tr("Find") };
                    if button(ui, Kind::Secondary, Some(icon::MAGNIFYING_GLASS), label).clicked() {
                        operations::find_client(s);
                    }
                    if valid && button(ui, Kind::Ghost, Some(icon::TRASH), l.tr("Remove")).clicked() {
                        operations::remove_client(s);
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    if valid {
                        widgets::pill(ui, Tone::Success, l.t("Gefunden", "Found"), false);
                    } else if !s.store.config.client_path.is_empty() {
                        widgets::pill(
                            ui,
                            Tone::Danger,
                            l.t("Kein Spiel in diesem Ordner", "No game in this folder"),
                            false,
                        );
                    }
                    if valid {
                        let managed = if s.store.config.manage_client { l.tr("Yes") } else { l.tr("No") };
                        widgets::chip(ui, Tone::Neutral, &format!("{}: {managed}", l.tr("SettingManageClient")));
                    }
                });
            });
            false
        });

        // The servers: how many instances this Trebuchet runs.
        let count = s.store.config.server_instance_count.max(0);
        let f = Field::new(l.tr("SettingServerInstanceCount")).text(l.tr("SettingServerInstanceCountText"));
        fields::custom(ui, l, f, count == 0, |ui| {
            ui.horizontal(|ui| {
                widgets::chip(ui, if count > 0 { Tone::Accent } else { Tone::Neutral }, &count.to_string());
                if button(ui, Kind::Secondary, Some(icon::MINUS), "").clicked() && count > 0 {
                    operations::change_instance_count(s, count - 1);
                }
                if button(ui, Kind::Secondary, Some(icon::PLUS), "").clicked() && count < 6 {
                    operations::change_instance_count(s, count + 1);
                }
            });
            false
        });

        // Folders: downloads (servers and mods) and the saves.
        let data = s.store.paths().data_root();
        let f = Field::new(l.tr("OnBoardingDataDirectory")).text(l.tr("OnBoardingDataDirectorySub"));
        fields::custom(ui, l, f, s.store.config.data_directory.is_empty(), |ui| {
            path_line(ui, &data.display().to_string(), "", 330.0);
            ui.horizontal(|ui| {
                if button(ui, Kind::Secondary, Some(icon::FOLDER_OPEN), l.tr("Change")).clicked() {
                    operations::change_data_directory(s);
                }
                if !s.store.config.data_directory.is_empty()
                    && button(ui, Kind::Ghost, Some(icon::ARROW_COUNTER_CLOCKWISE), l.tr("Reset")).clicked()
                {
                    operations::reset_data_directory(s);
                }
                // Sample data opens nothing: opening creates the folder.
                if button_enabled(ui, Kind::Ghost, Some(icon::ARROW_SQUARE_OUT), l.t("Öffnen", "Open"), !s.sample)
                    .clicked()
                {
                    operations::open_folder(&data);
                }
            });
            false
        });
        let profiles = s.store.paths().profile_root();
        let f = Field::new(l.tr("SettingProfileDirectory")).text(l.tr("SettingProfileDirectoryText"));
        fields::custom(ui, l, f, s.store.config.profile_directory.is_empty(), |ui| {
            path_line(ui, &profiles.display().to_string(), "", 330.0);
            ui.horizontal(|ui| {
                if button(ui, Kind::Secondary, Some(icon::FOLDER_OPEN), l.tr("Change")).clicked() {
                    operations::change_profile_directory(s, false);
                }
                if !s.store.config.profile_directory.is_empty()
                    && button(ui, Kind::Ghost, Some(icon::ARROW_COUNTER_CLOCKWISE), l.tr("Reset")).clicked()
                {
                    operations::change_profile_directory(s, true);
                }
                // Sample data opens nothing: opening creates the folder.
                if button_enabled(ui, Kind::Ghost, Some(icon::ARROW_SQUARE_OUT), l.t("Öffnen", "Open"), !s.sample)
                    .clicked()
                {
                    operations::open_folder(&profiles);
                }
            });
            false
        });
        let _ = p;
    });
}

/// A path in a well, cut off at the end when it is too long; `room`: width left for the buttons beside it.
fn path_line(ui: &mut Ui, path: &str, empty: &str, room: f32) {
    let p = Palette::current(ui.ctx());
    egui::Frame::new()
        .fill(p.well)
        .stroke(egui::Stroke::new(1.0, p.border))
        .corner_radius(egui::CornerRadius::same(9))
        .inner_margin(egui::Margin::symmetric(10, 7))
        .show(ui, |ui| {
            ui.set_width((ui.available_width() - room).clamp(160.0, 560.0));
            let (text, color) = if path.is_empty() { (empty, p.text_faint) } else { (path, p.text) };
            ui.add(egui::Label::new(RichText::new(text).font(egui::FontId::monospace(12.5)).color(color)).truncate())
                .on_hover_text(path);
        });
}

fn downloads(ui: &mut Ui, s: &mut AppState) {
    let l = s.lang;
    let p = Palette::current(ui.ctx());
    fields::section(ui, icon::CLOUD_ARROW_DOWN, Tone::Info, l.t("Downloads", "Downloads"), |ui| {
        let backend = &mut s.store.backend;
        let f = Field::new(l.t("Downloader", "Downloader")).text(match backend.primary {
            BackendKind::Steamroom => l.t(
                "Empfohlen: lädt direkt in Trebuchet, ohne weiteres Programm.",
                "Recommended: downloads inside Trebuchet, no extra program.",
            ),
            BackendKind::DepotDownloader => l.t(
                "Startet DepotDownloader als eigenes Programm (Pfad unten).",
                "Runs DepotDownloader as a separate program (path below).",
            ),
        });
        let (mut changed, reset) = fields::custom(ui, l, f, backend.primary == BackendKind::Steamroom, |ui| {
            let mut selected = if backend.primary == BackendKind::Steamroom { 0 } else { 1 };
            let options = [(icon::LIGHTNING, "steamroom"), (icon::PACKAGE, "DepotDownloader")];
            let changed = segmented(ui, "settings-backend", &options, &mut selected).changed();
            if changed {
                backend.primary = if selected == 0 { BackendKind::Steamroom } else { BackendKind::DepotDownloader };
            }
            changed
        });
        if reset && backend.primary != BackendKind::Steamroom {
            backend.primary = BackendKind::Steamroom;
            changed = true;
        }

        let other = widgets::backend_name(backend.primary.other());
        let hint = match l {
            Lang::De => format!("Scheitert der Download, versucht es {other}. Nie nach einem Abbruch."),
            Lang::En | Lang::Fr => format!("If a download fails, {other} tries. Never after a cancel."),
        };
        changed |= fields::toggle(
            ui,
            l,
            Field::new(l.t("Automatisch umschalten", "Switch automatically")).text(&hint),
            &mut backend.fallback,
            true,
        );

        let exe: &[&str] = if cfg!(windows) { &["exe"] } else { &["*"] };
        if fields::file(
            ui,
            l,
            Field::new(l.t("Pfad zu DepotDownloader", "Path to DepotDownloader"))
                .text(l.t("Leer: neben Trebuchet oder im PATH suchen.", "Empty: look next to Trebuchet or in PATH.")),
            &mut s.settings.depot_path,
            "",
            ("DepotDownloader", exe),
        ) {
            let text = s.settings.depot_path.trim();
            backend.depot_downloader_path = (!text.is_empty()).then(|| text.into());
            changed = true;
        }

        let mut max = backend.max_downloads as i64;
        if fields::int_slider(
            ui,
            l,
            Field::new(l.tr("SettingMaxDownloads")).text(l.tr("SettingMaxDownloadsText")),
            &mut max,
            1,
            16,
            1,
            Config::MAX_DOWNLOADS_DEFAULT as i64,
        ) {
            backend.max_downloads = max.clamp(1, 16) as usize;
            changed = true;
        }
        if changed {
            s.store.changed(File::Downloads);
        }
        let _ = p;
    });
}
