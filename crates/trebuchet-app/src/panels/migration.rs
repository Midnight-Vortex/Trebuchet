//! Settings › Move & back up: what the installed Trebuchet has, export to a ZIP file, import from a ZIP file or a
//! folder (`trebuchet-migrate`). On this PC the data of the C# version is used in place; this is for another PC,
//! a backup, or data that lies somewhere else.

use crate::app::{AppEvent, AppState};
use crate::dialogs::Dialogs;
use crate::fields::section;
use crate::i18n::{Lang, LangExt};
use crate::theme::{self, Palette};
use crate::widgets::{self, Kind, Tone};
use egui::{RichText, Ui};
use egui_phosphor::regular as icon;
use std::path::PathBuf;
use std::sync::mpsc::Sender;
use trebuchet_migrate::{
    Conflict, ExportOptions, ImportSource, Installed, Inventory, Locations, Policy, apply_import, export, inventory,
    plan_import,
};

/// What the card shows, found once in the background.
#[derive(Debug, Clone)]
pub struct MigrationStatus {
    pub installed: Option<Installed>,
    pub inventory: Inventory,
    pub locations: Option<Locations>,
}

/// Finds the installed version and the data of this PC.
pub fn load_status() -> MigrationStatus {
    let locations = Locations::of_this_pc();
    let inventory = locations.as_ref().and_then(|l| inventory(l).ok()).unwrap_or_default();
    MigrationStatus { installed: trebuchet_migrate::installed_version(), inventory, locations }
}

pub fn card(ui: &mut Ui, s: &mut AppState) {
    let l = s.lang;
    let p = Palette::current(ui.ctx());
    if s.migration.is_none() && !s.migration_loading {
        s.migration_loading = true;
        s.spawn(|_dialogs, events| async move {
            if let Ok(status) = tokio::task::spawn_blocking(load_status).await {
                let _ = events.send(AppEvent::MigrationStatus(Box::new(status)));
            }
        });
    }

    section(ui, icon::TRUCK, Tone::Purple, l.t("Umzug & Sicherung", "Move & back up"), |ui| {
        ui.spacing_mut().item_spacing.y = 8.0;
        ui.add_space(6.0);
        match &s.migration {
            None => {
                ui.label(RichText::new(l.t("Suche die Daten …", "Looking for the data …")).color(p.text_muted));
            }
            Some(status) => {
                if let Some(installed) = &status.installed {
                    let kind =
                        if installed.is_csharp { l.t(" (bisherige C#-Version)", " (previous C# version)") } else { "" };
                    line(
                        ui,
                        icon::PACKAGE,
                        &format!(
                            "{} {}{kind} · {}",
                            l.t("Installiert: Trebuchet", "Installed: Trebuchet"),
                            installed.version,
                            installed.location.display()
                        ),
                    );
                }
                let inv = &status.inventory;
                if inv.is_empty() {
                    line(
                        ui,
                        icon::INFO,
                        l.t(
                            "Noch keine Einstellungen oder Speicherstände auf diesem PC.",
                            "No settings or saves on this PC yet.",
                        ),
                    );
                } else {
                    let editions: Vec<&str> =
                        inv.editions.iter().filter(|e| !e.is_empty()).map(|e| e.edition.display_name()).collect();
                    let text = match l {
                        Lang::De => format!(
                            "Gefunden: {} Spiel-Speicherstände, {} Server-Speicherstände, {} Mod- und Sync-Listen ({})",
                            inv.client_profiles(),
                            inv.server_profiles(),
                            inv.mod_lists(),
                            editions.join(", ")
                        ),
                        _ => format!(
                            "Found: {} game saves, {} server saves, {} mod and sync lists ({})",
                            inv.client_profiles(),
                            inv.server_profiles(),
                            inv.mod_lists(),
                            editions.join(", ")
                        ),
                    };
                    line(ui, icon::CHECK_CIRCLE, &text);
                    ui.label(
                        RichText::new(l.t(
                            "Auf diesem PC nutzt die neue Version diese Daten direkt, es muss nichts kopiert werden. Export und Import sind für einen neuen PC, eine Sicherung oder Daten, die woanders liegen.",
                            "On this PC the new version uses this data directly, nothing has to be copied. Export and import are for a new PC, a backup, or data that lies somewhere else.",
                        ))
                        .font(theme::regular(12.0))
                        .color(p.text_muted),
                    );
                }
            }
        }
        ui.add_space(4.0);
        let ready = s.migration.as_ref().and_then(|m| m.locations.clone());
        ui.horizontal_wrapped(|ui| {
            let enabled = ready.is_some();
            if widgets::button_enabled(ui, Kind::Primary, Some(icon::FILE_ARROW_UP), l.t("Exportieren …", "Export …"), enabled).clicked()
                && let Some(locations) = ready.clone()
            {
                let has_secrets = s.migration.as_ref().is_some_and(|m| m.inventory.editions.iter().any(|e| e.bot_secrets > 0));
                s.spawn(move |dialogs, events| export_flow(dialogs, events, l, locations, has_secrets));
            }
            if widgets::button_enabled(ui, Kind::Secondary, Some(icon::FILE_ARROW_DOWN), l.t("Importieren …", "Import …"), enabled).clicked()
                && let Some(locations) = ready.clone()
            {
                s.spawn(move |dialogs, events| import_flow(dialogs, events, l, locations, false));
            }
            if widgets::button_enabled(ui, Kind::Secondary, Some(icon::FOLDER_OPEN), l.t("Aus Ordner übernehmen …", "Take over from a folder …"), enabled)
                .on_hover_text(l.t(
                    "Ein kopierter Ordner vom alten PC: Dokumente\\totchinuko\\trebuchet, %APPDATA%\\totchinuko\\trebuchet oder ein entpackter Export",
                    "A folder copied from the old PC: Documents\\totchinuko\\trebuchet, %APPDATA%\\totchinuko\\trebuchet or an unpacked export",
                ))
                .clicked()
                && let Some(locations) = ready
            {
                s.spawn(move |dialogs, events| import_flow(dialogs, events, l, locations, true));
            }
        });
    });
}

fn line(ui: &mut Ui, glyph: &str, text: &str) {
    let p = Palette::current(ui.ctx());
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(glyph).color(p.accent));
        ui.label(RichText::new(text).font(theme::regular(13.0)).color(p.text));
    });
}

async fn export_flow(dialogs: Dialogs, events: Sender<AppEvent>, l: Lang, locations: Locations, has_secrets: bool) {
    let choices = vec![
        (
            l.t("Nur Einstellungen", "Settings only").to_owned(),
            l.t(
                "Einstellungen, Discord-Bot, Einstellungen der Speicherstände, Mod- und Sync-Listen. Klein.",
                "Settings, Discord bot, settings of the saves, mod and sync lists. Small.",
            )
            .to_owned(),
        ),
        (
            l.t("Mit Spielständen", "With the game data").to_owned(),
            l.t(
                "Zusätzlich die Datenbanken der Spiel- und Server-Speicherstände. Kann groß sein.",
                "Also the databases of the game and server saves. Can be large.",
            )
            .to_owned(),
        ),
    ];
    let Some(choice) = dialogs
        .branch(l.t("Exportieren", "Export"), l.t("Was soll in die Datei?", "What goes into the file?"), choices)
        .await
    else {
        return;
    };
    let secrets = has_secrets
        && dialogs
            .confirm(
                l.t("Discord-Geheimnisse mitnehmen?", "Take the Discord secrets?"),
                l.t(
                    "Token und Webhooks sind für diesen Windows-Benutzer auf diesem PC verschlüsselt. Sie helfen nur bei einer Wiederherstellung hier; auf einem anderen PC wird der Token neu eingegeben.",
                    "Token and webhooks are encrypted for this Windows user on this PC. They only help when restoring here; on another PC the token is entered again.",
                ),
                l.t("Mitnehmen", "Take them"),
            )
            .await;
    let date = today();
    let Some(target) = tokio::task::spawn_blocking(move || {
        rfd::FileDialog::new()
            .set_file_name(format!("Trebuchet-Export-{date}.zip"))
            .add_filter("ZIP", &["zip"])
            .save_file()
    })
    .await
    .ok()
    .flatten() else {
        return;
    };

    let cancel = tokio_util::sync::CancellationToken::new();
    let progress = dialogs.progress(l.t("Exportieren", "Export"), target.display().to_string(), Some(cancel.clone()));
    let flag = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let options = ExportOptions { saves: choice == 1, secrets, cancel: Some(flag.clone()), ..Default::default() };
    let watcher = {
        let flag = flag.clone();
        let cancel = cancel.clone();
        tokio::spawn(async move {
            cancel.cancelled().await;
            flag.store(true, std::sync::atomic::Ordering::Relaxed);
        })
    };
    let target2 = target.clone();
    let result = tokio::task::spawn_blocking(move || {
        export(&locations, &options, &target2, &mut |done, total, name| {
            progress.set(done as f64, total as f64);
            progress.detail(name);
        })
    })
    .await;
    watcher.abort();
    match result {
        Ok(Ok(summary)) => {
            let text = match l {
                Lang::De => {
                    format!("{} Dateien, {} in {}", summary.manifest.files, l.size(summary.bytes), target.display())
                }
                _ => format!("{} files, {} in {}", summary.manifest.files, l.size(summary.bytes), target.display()),
            };
            dialogs.message(l.t("Export fertig", "Export done"), text).await;
        }
        Ok(Err(trebuchet_migrate::MigrateError::Cancelled)) => {}
        Ok(Err(e)) => dialogs.error(l.t("Export fehlgeschlagen", "Export failed"), e.to_string()).await,
        Err(e) => dialogs.error(l.t("Export fehlgeschlagen", "Export failed"), e.to_string()).await,
    }
    let _ = events.send(AppEvent::MigrationRefresh);
}

async fn import_flow(dialogs: Dialogs, events: Sender<AppEvent>, l: Lang, locations: Locations, folder: bool) {
    let picked: Option<PathBuf> = tokio::task::spawn_blocking(move || {
        if folder {
            rfd::FileDialog::new().pick_folder()
        } else {
            rfd::FileDialog::new().add_filter("ZIP", &["zip"]).pick_file()
        }
    })
    .await
    .ok()
    .flatten();
    let Some(path) = picked else { return };
    let source = if folder { ImportSource::Folder(path.clone()) } else { ImportSource::Archive(path.clone()) };
    let locations2 = locations.clone();
    let plan = match tokio::task::spawn_blocking(move || plan_import(&locations2, source)).await {
        Ok(Ok(plan)) => plan,
        Ok(Err(e)) => return dialogs.error(l.t("Import nicht möglich", "Cannot import"), e.to_string()).await,
        Err(e) => return dialogs.error(l.t("Import nicht möglich", "Cannot import"), e.to_string()).await,
    };
    if plan.is_empty() {
        return dialogs
            .message(
                l.t("Nichts zu importieren", "Nothing to import"),
                l.t(
                    "In der Auswahl wurden keine Einstellungen, Speicherstände oder Listen von Trebuchet gefunden.",
                    "No Trebuchet settings, saves or lists were found in the selection.",
                ),
            )
            .await;
    }
    let (new, same, differs) = (plan.count(Conflict::New), plan.count(Conflict::Same), plan.count(Conflict::Differs));
    let overview = match l {
        Lang::De => format!(
            "{}\n{new} neu, {same} schon gleich vorhanden, {differs} vorhanden und anders. Pfade dieses PCs (Spielordner, Datenverzeichnis) bleiben erhalten.",
            path.display()
        ),
        _ => format!(
            "{}\n{new} new, {same} already the same, {differs} present and different. The paths of this PC (game folder, data directory) are kept.",
            path.display()
        ),
    };
    let policy = if differs > 0 {
        let choices = vec![
            (
                l.t("Überschreiben", "Overwrite").to_owned(),
                l.t(
                    "Vorhandenes wird ersetzt, vorher wird eine Sicherung angelegt.",
                    "What is here is replaced; a backup is written first.",
                )
                .to_owned(),
            ),
            (
                l.t("Vorhandenes behalten", "Keep what is here").to_owned(),
                l.t("Nur Neues wird importiert.", "Only new items are imported.").to_owned(),
            ),
            (
                l.t("Als Kopie importieren", "Import as a copy").to_owned(),
                l.t(
                    "Speicherstände und Listen bekommen einen neuen Namen, z. B. „Name (2)“.",
                    "Saves and lists get a new name, e.g. \"Name (2)\".",
                )
                .to_owned(),
            ),
        ];
        match dialogs.branch(l.t("Importieren", "Import"), overview, choices).await {
            Some(0) => Policy::Overwrite,
            Some(1) => Policy::Keep,
            Some(_) => Policy::Copy,
            None => return,
        }
    } else {
        if !dialogs.confirm(l.t("Importieren", "Import"), overview, l.t("Importieren", "Import")).await {
            return;
        }
        Policy::Keep
    };

    let progress = dialogs.progress(l.t("Importieren", "Import"), path.display().to_string(), None);
    let result = tokio::task::spawn_blocking(move || {
        apply_import(&locations, &plan, policy, true, None, &mut |done, total, name| {
            progress.set(done as f64, total as f64);
            progress.detail(name);
        })
    })
    .await;
    match result {
        Ok(Ok(summary)) => {
            let backup = summary
                .backup
                .map(|b| format!("\n{} {}", l.t("Sicherung:", "Backup:"), b.display()))
                .unwrap_or_default();
            let text = match l {
                Lang::De => format!(
                    "{} übernommen, {} als Kopie, {} übersprungen ({} Dateien).{backup}\nTrebuchet neu starten, damit die Einstellungen geladen werden.",
                    summary.imported, summary.renamed, summary.skipped, summary.files
                ),
                _ => format!(
                    "{} imported, {} as a copy, {} skipped ({} files).{backup}\nRestart Trebuchet to load the settings.",
                    summary.imported, summary.renamed, summary.skipped, summary.files
                ),
            };
            dialogs.message(l.t("Import fertig", "Import done"), text).await;
        }
        Ok(Err(e)) => dialogs.error(l.t("Import fehlgeschlagen", "Import failed"), e.to_string()).await,
        Err(e) => dialogs.error(l.t("Import fehlgeschlagen", "Import failed"), e.to_string()).await,
    }
    let _ = events.send(AppEvent::MigrationRefresh);
}

/// "2026-11-30" for the file name (UTC; no time crate needed for a date).
fn today() -> String {
    let days = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() / 86_400)
        .unwrap_or_default() as i64;
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

#[cfg(test)]
mod tests {
    #[test]
    fn date_format() {
        let d = super::today();
        assert_eq!(d.len(), 10);
        assert_eq!(&d[4..5], "-");
        assert!(d.starts_with("20"));
    }
}
