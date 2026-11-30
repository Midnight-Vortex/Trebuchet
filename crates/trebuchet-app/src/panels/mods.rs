//! Mods: the mod list editor (`ModListPanel`): the file menu of the mod lists, the mods of the selected one with what
//! Steam knows about them, editing as text, a new list from the last mod mismatch of the game, refreshing the details
//! and downloading the mods. Every change saves the list, as the original does.

use crate::app::{AppEvent, AppState};
use crate::i18n::{Lang, LangExt};
use crate::mod_list::{self, ListAction};
use crate::profile_menu;
use crate::theme::{self, Palette};
use crate::widgets::{self, Kind, Tone, button, chip, search_field, segmented};
use egui::{Align, Layout, RichText, Ui};
use egui_phosphor::regular as icon;
use std::path::PathBuf;
use std::sync::Arc;
use trebuchet_data::files::ProfileKind;
use trebuchet_data::import::{ImportFormat, import_as};
use trebuchet_steam::Steam;

pub fn show(ui: &mut Ui, s: &mut AppState) {
    let l = s.lang;
    let p = Palette::current(ui.ctx());
    s.mod_lists.rescan();
    ui.horizontal(|ui| {
        if let Some(action) = profile_menu::show(ui, l, &s.mod_lists) {
            profile_menu::act(s, &s.mod_lists, action);
        }
    });
    ui.add_space(10.0);
    let workshop = s.store.paths().workshop_folder();
    let Some(entries) = s.mod_lists.profile.as_ref().map(|x| x.modlist.clone()) else {
        if let Some(error) = &s.mod_lists.error {
            widgets::status_card(ui, Tone::Danger.color(p), |ui| {
                ui.label(RichText::new(format!("Failed to load the profile ({error})")).color(p.text));
            });
        }
        return;
    };
    let mut entries = entries;
    ensure_details(s, &entries, false);
    let (count, bytes, outdated) = mod_list::totals(&entries, &s.mod_details, &s.mods_view);

    // Actions of the list.
    ui.horizontal(|ui| {
        if button(ui, Kind::Secondary, Some(icon::NOTE_PENCIL), l.tr("Edit"))
            .on_hover_text(l.t("Als Text bearbeiten", "Edit as text"))
            .clicked()
        {
            edit_as_text(s, &entries, &workshop);
        }
        if button(ui, Kind::Secondary, Some(icon::FILE_MAGNIFYING_GLASS), l.tr("ModMismatchTitle"))
            .on_hover_text(l.tr("ModMismatchTip"))
            .clicked()
        {
            from_mismatch(s);
        }
        if widgets::button_enabled(
            ui,
            Kind::Secondary,
            Some(icon::STEAM_LOGO),
            l.tr("WorkshopSteam"),
            s.steam.is_some(),
        )
        .clicked()
        {
            crate::workshop::open(s);
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let label = format!("{} ({})", l.tr("UpdateMods"), outdated.len());
            let can_update = s.steam.is_some() && !s.busy.load(std::sync::atomic::Ordering::Relaxed);
            if widgets::button_enabled(
                ui,
                Kind::Primary,
                Some(icon::DOWNLOAD_SIMPLE),
                &label,
                can_update && !entries.is_empty(),
            )
            .clicked()
            {
                let ids: Vec<u64> =
                    entries.iter().filter_map(|e| trebuchet_data::modlist::try_parse_mod_id(e)).collect();
                update_mods(s, ids);
            }
            if button(ui, Kind::Secondary, Some(icon::ARROW_CLOCKWISE), l.tr("RefreshModInfos")).clicked() {
                ensure_details(s, &entries, true);
                s.mods_view.rescan();
            }
        });
    });
    ui.add_space(10.0);
    ui.horizontal(|ui| {
        search_field(ui, &mut s.mods_view.search, l.tr("ModViewSearch"), 340.0);
        ui.add_space(6.0);
        let options = [
            (icon::LIST_BULLETS, l.t("Reihenfolge", "Load order")),
            ("", l.t("Name", "Name")),
            ("", l.t("Größe", "Size")),
            ("", l.t("Aktualisiert", "Updated")),
        ];
        segmented(ui, "mod-sort", &options, &mut s.mods_view.sort);
    });
    ui.add_space(12.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        chip(ui, Tone::Neutral, &format!("{count} Mods"));
        chip(ui, Tone::Neutral, &l.size(bytes)).on_hover_text(l.tr("ModlistSizeTip"));
        if !outdated.is_empty() {
            chip(ui, Tone::Warning, &format!("{} {}", outdated.len(), l.t("zu laden", "to download")));
        }
        if s.details_loading {
            widgets::pill(ui, Tone::Info, l.t("Lade Daten von Steam …", "Loading data from Steam …"), true);
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let hint = if s.mods_view.sort == 0 && s.mods_view.search.is_empty() {
                l.t("Ziehen ändert die Ladereihenfolge", "Drag to change the load order")
            } else {
                l.tr("ModViewVisualOnly")
            };
            ui.label(RichText::new(format!("{}  {hint}", icon::INFO)).font(theme::regular(12.0)).color(p.text_faint));
        });
    });
    ui.add_space(10.0);
    match mod_list::show(
        ui,
        l,
        &mut entries,
        &mut s.mods_view,
        &mod_list::Sources { details: &s.mod_details, workshop: &workshop, thumbs: &s.thumbs, editable: true },
    ) {
        Some(ListAction::Changed) => {
            if let Some(profile) = s.mod_lists.profile.as_mut() {
                profile.modlist = entries;
            }
            s.mod_lists.save();
        }
        Some(ListAction::Update(ids)) => update_mods(s, ids),
        None => {}
    }
}

/// Asks Steam for the details of the workshop mods of `entries` that are not known yet (all of them with `fresh`).
pub fn ensure_details(s: &mut AppState, entries: &[String], fresh: bool) {
    let Some(steam) = s.steam.clone() else { return };
    let ids: Vec<u64> = entries
        .iter()
        .filter_map(|e| trebuchet_data::modlist::try_parse_mod_id(e))
        .filter(|id| fresh || !s.mod_details.contains_key(id) && !s.details_requested.contains(id))
        .collect();
    if ids.is_empty() || (s.details_loading && !fresh) {
        return;
    }
    s.details_requested.extend(ids.iter().copied());
    s.details_loading = true;
    s.spawn(move |_, events| async move {
        if fresh {
            steam.clear_mod_details_cache();
        }
        let details = steam.request_mod_details(&ids, fresh).await;
        let _ = events.send(AppEvent::ModDetails(details));
    });
}

/// Downloads the workshop mods `ids` (`ModListViewModel.UpdateMods`), with the progress of Steam; then the details
/// are read again. Not while the game or a server runs, as in the original.
pub fn update_mods(s: &mut AppState, ids: Vec<u64>) {
    let Some(steam) = s.steam.clone() else { return };
    if ids.is_empty() {
        return;
    }
    let l = s.lang;
    s.spawn(move |dialogs, events| async move {
        tracing::info!("Updating mods");
        let result = run_with_progress(&dialogs, l, &steam, &ids).await;
        if let Err(e) = result {
            tracing::error!("Failed: {e}");
            dialogs.error(l.tr("UpdateMods"), e).await;
        }
        let details = steam.request_mod_details(&ids, true).await;
        let _ = events.send(AppEvent::ModDetails(details));
        let _ = events.send(AppEvent::ModsChanged);
    });
}

async fn run_with_progress(
    dialogs: &crate::dialogs::Dialogs,
    l: Lang,
    steam: &Arc<Steam>,
    ids: &[u64],
) -> Result<(), String> {
    let token = tokio_util::sync::CancellationToken::new();
    let progress = dialogs.progress(l.tr("UpdateMods"), "", Some(token.clone()));
    let report = progress.reporter();
    let hub = steam.progress().clone();
    let watch = tokio::spawn(async move {
        loop {
            if let Some(fraction) = hub.last().fraction() {
                report(fraction);
            }
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        }
    });
    let cancel = {
        let steam = steam.clone();
        let token = token.clone();
        tokio::spawn(async move {
            token.cancelled().await;
            steam.cancel_operation();
        })
    };
    let result = steam.update_mods(ids).await;
    watch.abort();
    cancel.abort();
    progress.close();
    result.map(|_| ()).map_err(|e| e.to_string())
}

/// `OnEditModListAsText`: the list as text (one mod per line, paths where they are known); a text that cannot be read
/// is shown again with the error.
fn edit_as_text(s: &AppState, entries: &[String], workshop: &std::path::Path) {
    let l = s.lang;
    let text = trebuchet_data::modlist::resolve_mod_paths(workshop, entries, false).unwrap_or_default().join("\n");
    s.spawn(move |dialogs, events| async move {
        let validate = Box::new(|text: &str| import_as(text, ImportFormat::Txt).map(|_| ()).map_err(|e| e.to_string()));
        let Some(edited) = dialogs.text(l.tr("Edit"), "", text, validate).await else { return };
        match import_as(&edited, ImportFormat::Txt) {
            Ok(parsed) => {
                let _ = events.send(AppEvent::ModListEntries(parsed.modlist));
            }
            Err(e) => dialogs.error(l.tr("Edit"), e.to_string()).await,
        }
    });
}

/// `OnCreateFromMismatch`: a new mod list from the last mod mismatch in the logs of the game client.
fn from_mismatch(s: &AppState) {
    let l = s.lang;
    let client = s.store.config.client_path.clone();
    let list = s.mod_lists.list.clone();
    let store = s.store.paths().profile_folder(ProfileKind::ModList);
    s.spawn(move |dialogs, events| async move {
        let title = l.tr("ModMismatchTitle");
        if client.trim().is_empty() || !std::path::Path::new(&client).is_dir() {
            dialogs.error(title, l.tr("ModMismatchNoClient")).await;
            return;
        }
        let folder = trebuchet_data::mismatch::client_log_folder(std::path::Path::new(&client));
        let scan = {
            let folder = folder.clone();
            tokio::task::spawn_blocking(move || trebuchet_data::mismatch::find_newest(&folder, 10, &|| false)).await
        };
        let report = match scan {
            Ok(Ok(report)) => report,
            Ok(Err(e)) => {
                tracing::error!("Failed to read the client logs in {}: {e}", folder.display());
                dialogs.error(title, e.to_string()).await;
                return;
            }
            Err(e) => {
                dialogs.error(title, e.to_string()).await;
                return;
            }
        };
        let modlist = report.as_ref().map(|r| r.modlist()).unwrap_or_default();
        let Some(report) = report.filter(|_| !modlist.is_empty()) else {
            tracing::info!("No mod mismatch with workshop mods in the client logs in {}", folder.display());
            let text = l.tf("ModMismatchNotFound", &[&folder.display()]);
            dialogs.message(title, text).await;
            return;
        };
        let server = if report.server.trim().is_empty() {
            l.tr("ModMismatchUnknownServer").to_string()
        } else {
            report.server.clone()
        };
        let time = report.local_time_text();
        let file =
            PathBuf::from(&report.log_file).file_name().map(|x| x.to_string_lossy().into_owned()).unwrap_or_default();
        let mut description = l.tf("ModMismatchFound", &[&server, &time, &modlist.len(), &file, &l.tr("Update")]);
        let without = report.entries_without_id();
        if !without.is_empty() {
            description.push('\n');
            description.push_str(&l.tf("ModMismatchNoId", &[&without.len(), &without.join(", ")]));
        }
        description.push('\n');
        description.push_str(l.tr("ModMismatchName"));
        let suggestion = l.tf(
            "ModMismatchListName",
            &[&if report.server.trim().is_empty() { time.clone() } else { report.server.clone() }],
        );
        let suggestion = trebuchet_data::files::free_profile_name(&suggestion, &list);
        let messages = [l.tr("ErrorNameEmpty"), l.tr("ErrorNameAlreadyTaken"), l.tr("ErrorNameInvalidCharacters")];
        let existing = list.clone();
        let validate = Box::new(move |name: &str| {
            trebuchet_data::files::validate_profile_name(name, &existing).map_err(|e| {
                match e {
                    trebuchet_data::files::NameError::Empty => messages[0],
                    trebuchet_data::files::NameError::Taken => messages[1],
                    trebuchet_data::files::NameError::InvalidCharacters => messages[2],
                }
                .to_string()
            })
        });
        let Some(name) = dialogs.input(title, description, suggestion, "", validate).await else { return };
        let name = name.trim().to_string();
        let lists: trebuchet_data::files::ProfileStore<trebuchet_data::ModListProfile> =
            trebuchet_data::files::ProfileStore::new(store);
        let created = lists.create(&name).and_then(|mut profile| {
            profile.modlist = modlist.clone();
            lists.save(&name, &profile)
        });
        match created {
            Ok(()) => {
                tracing::info!(
                    "Mod list {name} made from the mod mismatch of {} in {} ({} mods)",
                    report.server,
                    report.log_file,
                    modlist.len()
                );
                let _ = events.send(AppEvent::ProfileSelect { kind: ProfileKind::ModList, name: Some(name) });
            }
            Err(e) => {
                tracing::error!("Failed to create {name}: {e}");
                dialogs.error(title, format!("Failed to create the profile ({e})")).await;
            }
        }
    });
}
