//! Mods: the mod list editor (`ModListPanel`): the file menu of the mod lists, the mods of the selected one with what
//! Steam knows about them, editing as text, a new list from the last mod mismatch of the game, refreshing the details
//! and downloading the mods. Every change saves the list, as the original does.

use crate::app::{AppEvent, AppState};
use crate::i18n::{Lang, LangExt};
use crate::mod_list::{self, ListAction};
use crate::panels::dashboard;
use crate::profile_menu;
use crate::theme::{self, Palette};
use crate::widgets::{self, Kind, Tone, button, chip};
use egui::{Align, Layout, RichText, Ui};
use egui_phosphor::regular as icon;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use trebuchet_data::files::ProfileKind;
use trebuchet_data::import::{ImportFormat, import_as};
use trebuchet_steam::Steam;

/// The file menu of the mod lists: it stays above the page while the page scrolls (`panels::pinned`).
pub fn pinned(ui: &mut Ui, s: &mut AppState) {
    s.mod_lists.rescan();
    if let Some(action) = profile_menu::show(ui, s.lang, &s.mod_lists) {
        profile_menu::act(s, &s.mod_lists, action);
    }
}

pub fn show(ui: &mut Ui, s: &mut AppState) {
    let l = s.lang;
    let p = Palette::current(ui.ctx());
    s.mod_lists.rescan();
    let workshop = s.store.paths().workshop_folder();
    let Some(profile) = s.mod_lists.profile.as_mut() else {
        if let Some(error) = &s.mod_lists.error {
            widgets::status_card(ui, Tone::Danger.color(p), |ui| {
                ui.label(RichText::new(format!("Failed to load the profile ({error})")).color(p.text));
            });
        }
        return;
    };
    // Lend the list to the editor for this frame instead of copying every path.
    let mut entries = std::mem::take(&mut profile.modlist);
    ensure_details(s, &entries, false);
    let (bytes, outdated) = mod_list::totals(&entries, &s.mod_details, &s.mods_view);

    // Actions of the list.
    let mut start = None;
    // At the right of the row, or in a row of their own in a narrow window.
    let mut actions = |ui: &mut Ui, s: &mut AppState| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            start = start_menu(ui, s);
            let label = format!("{} ({})", l.tr("UpdateMods"), outdated.len());
            let can_update = s.steam.is_some() && !s.busy.load(std::sync::atomic::Ordering::Relaxed);
            if widgets::button_enabled(
                ui,
                Kind::Secondary,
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
    };
    let beside = ui.horizontal(|ui| {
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
        let fits = ui.available_width() >= LIST_ACTIONS_WIDTH;
        if fits {
            actions(ui, s);
        }
        fits
    });
    if !beside.inner {
        ui.horizontal(|ui| actions(ui, s));
    }
    ui.add_space(10.0);
    mod_list::toolbar(ui, l, &mut s.mods_view);
    ui.add_space(12.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        chip(ui, Tone::Neutral, &mod_list::count_label(l, &mut s.mods_view, &entries, &s.mod_details));
        chip(ui, Tone::Neutral, &l.size(bytes)).on_hover_text(l.tr("ModlistSizeTip"));
        if !outdated.is_empty() {
            chip(ui, Tone::Warning, &format!("{} {}", outdated.len(), l.t("zu laden", "to download")));
        }
        if s.details_loading {
            widgets::pill(ui, Tone::Info, l.t("Lade Daten von Steam …", "Loading data from Steam …"), true);
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let hint = if !s.mods_view.is_active() {
                l.t("Ziehen ändert die Ladereihenfolge", "Drag to change the load order")
            } else {
                l.tr("ModViewVisualOnly")
            };
            ui.label(RichText::new(format!("{}  {hint}", icon::INFO)).font(theme::regular(12.0)).color(p.text_faint));
        });
    });
    ui.add_space(10.0);
    let (can_download, progress) = download_state(s);
    // The rows scroll by themselves down to the bottom of the window: the list, the buttons, the search and the
    // counts above stay in place.
    let height = (s.page_bottom - crate::app::PAGE_MARGIN_BOTTOM as f32 - ui.cursor().top()).max(MIN_LIST_HEIGHT);
    let action = egui::ScrollArea::vertical()
        .id_salt("mod-list-rows")
        .max_height(height)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            mod_list::show(
                ui,
                l,
                &mut entries,
                &mut s.mods_view,
                &mod_list::Sources {
                    details: &s.mod_details,
                    workshop: &workshop,
                    thumbs: &s.thumbs,
                    editable: true,
                    can_download,
                    progress: &progress,
                },
            )
        })
        .inner;
    if let Some(profile) = s.mod_lists.profile.as_mut() {
        profile.modlist = entries;
    }
    match action {
        Some(ListAction::Changed) => s.mod_lists.save(),
        Some(ListAction::Update(ids)) => update_mods(s, ids),
        None => {}
    }
    // Last: the list is saved with the changes of this frame.
    if let (Some(start), Some(name)) = (start, s.mod_lists.selected.clone())
        && s.mod_lists.error.is_none()
    {
        dashboard::start_with_list(s, &name, start.client, start.server);
    }
}

/// The width the buttons at the right of the list's actions take, in the longer language.
const LIST_ACTIONS_WIDTH: f32 = 520.0;

/// What the start menu was asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Start {
    client: bool,
    server: Option<usize>,
}

/// The start button of the list: with the game, a server instance or both, without a way over the dashboard.
fn start_menu(ui: &mut Ui, s: &AppState) -> Option<Start> {
    let l = s.lang;
    let targets = dashboard::start_targets(s);
    let ready = targets.as_ref().is_some_and(|t| t.client || t.servers.iter().any(|x| x.2));
    let saved = s.mod_lists.error.is_none();
    let label = format!("{}  {}", l.tr("Launch"), icon::CARET_DOWN);
    let button = widgets::button_enabled(ui, Kind::Primary, Some(icon::PLAY), &label, ready && saved);
    let Some(targets) = targets else {
        button.on_hover_text(l.t("Steam arbeitet gerade.", "Steam is working."));
        return None;
    };
    if !ready || !saved {
        button.on_hover_text(match &s.mod_lists.error {
            Some(error) => error.clone(),
            None if targets.servers.is_empty() && !s.client_ready() => l
                .t("Weder Spiel noch Server sind eingerichtet.", "Neither the game nor a server is set up.")
                .to_string(),
            None => l.t("Alles Eingerichtete läuft schon.", "Everything set up already runs.").to_string(),
        });
        return None;
    }
    let mut start = None;
    egui::Popup::menu(&button).show(|ui| {
        ui.set_min_width(240.0);
        let mut item = |ui: &mut Ui, glyph: &str, text: &str, enabled: bool, choice: Start| {
            if ui.add_enabled(enabled, egui::Button::new(format!("{glyph}  {text}"))).clicked() {
                start = Some(choice);
                ui.close();
            }
        };
        // Two rows per instance: many of them are higher than the window.
        let height = (ui.ctx().content_rect().height() * 0.6).max(160.0);
        egui::ScrollArea::vertical().max_height(height).show(ui, |ui| {
            let game = l.t("Spiel", "Game");
            item(ui, icon::GAME_CONTROLLER, game, targets.client, Start { client: true, server: None });
            for (both, caption) in [(false, "Server".to_string()), (true, format!("{game} + Server"))] {
                if targets.servers.is_empty() {
                    continue;
                }
                ui.add_space(6.0);
                widgets::caps(ui, &caption);
                for (i, name, can) in &targets.servers {
                    let enabled = *can && (!both || targets.client);
                    let glyph = if both { icon::ROCKET_LAUNCH } else { icon::HARD_DRIVES };
                    item(ui, glyph, name, enabled, Start { client: both, server: Some(*i) });
                }
            }
        });
    });
    start
}

/// The rows keep at least this height in a low window (the page scrolls then).
const MIN_LIST_HEIGHT: f32 = 240.0;

const REQUEST_INTERVAL: Duration = Duration::from_secs(60);
const MAX_DETAILS: usize = 1024;

fn needs_details(requested: Option<Instant>, now: Instant) -> bool {
    requested.is_none_or(|at| now.duration_since(at) >= REQUEST_INTERVAL)
}

#[test]
fn known_details_return_to_the_service_after_the_retry_window() {
    let now = Instant::now();
    assert!(needs_details(Some(now - Duration::from_secs(60)), now));
    assert!(!needs_details(Some(now - Duration::from_secs(59)), now));
}

/// Run between frames, while both editors still own their entries.
pub fn prune_details(s: &mut AppState, now: Instant) {
    if s.next_detail_cleanup.is_some_and(|at| at > now) {
        return;
    }
    let mut next = now + REQUEST_INTERVAL;
    s.details_requested.retain(|_, &mut at| {
        if needs_details(Some(at), now) {
            return false;
        }
        next = next.min(at + REQUEST_INTERVAL);
        true
    });
    s.next_detail_cleanup = Some(next);
    if s.details_received.is_empty() {
        return;
    }
    let active: std::collections::HashSet<_> = s
        .mod_lists
        .profile
        .iter()
        .flat_map(|p| &p.modlist)
        .chain(s.sync_lists.profile.iter().flat_map(|p| &p.modlist))
        .filter_map(|entry| trebuchet_data::modlist::try_parse_mod_id(entry))
        .collect();
    s.details_received
        .retain(|id, at| active.contains(id) || now.duration_since(*at) < trebuchet_steam::mod_details::CACHE_LIFETIME);
    if s.details_received.len() > MAX_DETAILS {
        let excess = s.details_received.len() - MAX_DETAILS;
        let mut inactive: Vec<_> =
            s.details_received.iter().filter_map(|(&id, &at)| (!active.contains(&id)).then_some((at, id))).collect();
        inactive.sort_unstable();
        for (_, id) in inactive.into_iter().take(excess) {
            s.details_received.remove(&id);
        }
    }
    s.mod_details.retain(|id, _| s.details_received.contains_key(id));
}

/// Let the service decide when cached workshop data needs refreshing.
pub fn ensure_details(s: &mut AppState, entries: &[String], fresh: bool) {
    let Some(steam) = s.steam.clone() else { return };
    if s.details_loading && !fresh {
        return;
    }
    let now = Instant::now();
    let ids: Vec<u64> = entries
        .iter()
        .filter_map(|e| trebuchet_data::modlist::try_parse_mod_id(e))
        .filter(|id| fresh || needs_details(s.details_requested.get(id).copied(), now))
        .collect();
    if ids.is_empty() {
        return;
    }
    s.details_requested.extend(ids.iter().map(|&id| (id, now)));
    s.details_loading = true;
    s.spawn(move |_, events| async move {
        let details = steam.request_mod_details(&ids, fresh).await;
        let _ = events.send(AppEvent::ModDetails(details));
    });
}

/// Whether mods may be downloaded now (`CanDownloadMods`: Steam is there, no game, server or download runs) and the
/// mods Steam downloads now with their done part (several at the same time; each row shows its own).
pub fn download_state(s: &AppState) -> (bool, std::collections::HashMap<u64, f32>) {
    let Some(steam) = &s.steam else { return (false, Default::default()) };
    let can = !s.busy.load(std::sync::atomic::Ordering::Relaxed);
    let progress = if steam.status() == trebuchet_steam::SteamStatus::StandBy {
        Default::default()
    } else {
        steam.progress().view().active_items().collect()
    };
    (can, progress)
}

/// Downloads the workshop mods `ids` (`ModListViewModel.UpdateMods`), with the progress of Steam; then the details
/// are read again. Not while the game or a server runs, as in the original.
pub fn update_mods(s: &mut AppState, ids: Vec<u64>) {
    let Some(steam) = s.steam.clone() else { return };
    if ids.is_empty() {
        return;
    }
    let l = s.lang;
    let titles: std::collections::HashMap<u64, String> =
        ids.iter().filter_map(|id| s.mod_details.get(id).map(|d| (*id, d.title.clone()))).collect();
    s.spawn(move |dialogs, events| async move {
        tracing::info!("Updating mods");
        let result = run_with_progress(&dialogs, l, &steam, &ids).await;
        let details = steam.request_mod_details(&ids, true).await;
        let _ = events.send(AppEvent::ModDetails(details));
        let _ = events.send(AppEvent::ModsChanged);
        match result {
            Err(e) => {
                tracing::error!("Failed: {e}");
                dialogs.error(l.tr("UpdateMods"), e).await;
            }
            Ok(failed) => {
                let done = trebuchet_launcher::ModUpdateReport { requested: ids, failed, ..Default::default() };
                let (problem, text) = update_summary(l, &done, &titles);
                if problem {
                    dialogs.error(l.tr("UpdateMods"), text).await;
                }
            }
        }
    });
}

/// Downloads with the progress dialog; the mods that failed, with the reason.
async fn run_with_progress(
    dialogs: &crate::dialogs::Dialogs,
    l: Lang,
    steam: &Arc<Steam>,
    ids: &[u64],
) -> Result<Vec<trebuchet_launcher::ModUpdateFailure>, String> {
    let outcomes =
        crate::operations::with_steam_progress(dialogs, l.tr("UpdateMods"), steam, steam.update_mods(ids)).await;
    let outcomes = outcomes.map_err(|e| e.to_string())?;
    Ok(outcomes
        .into_iter()
        .filter_map(|o| {
            let reason = o.result.err()?.to_string();
            Some(trebuchet_launcher::ModUpdateFailure { id: o.published_file_id, reason })
        })
        .collect())
}

/// What an update of mods did, as text: what failed (with the reason), what waits for a server restart or for the
/// game to close, else that the mods are current. `true` when something went wrong.
pub fn update_summary(
    l: Lang,
    done: &trebuchet_launcher::ModUpdateReport,
    titles: &std::collections::HashMap<u64, String>,
) -> (bool, String) {
    let name = |id: u64| match titles.get(&id).filter(|t| !t.is_empty()) {
        Some(title) => format!("{title} ({id})"),
        None => id.to_string(),
    };
    let mut parts: Vec<String> = Vec::new();
    if let Some(error) = &done.error {
        parts.push(format!("{} {error}", l.t("Das Update konnte nicht laufen:", "The update could not run:")));
    }
    if !done.failed.is_empty() {
        let lines: Vec<String> = done.failed.iter().map(|f| format!("• {}: {}", name(f.id), f.reason)).collect();
        parts.push(format!("{}\n{}", l.t("Nicht aktualisiert:", "Not updated:"), lines.join("\n")));
    }
    if !done.skipped_running.is_empty() {
        let lines: Vec<String> = done.skipped_running.iter().map(|&id| format!("• {}", name(id))).collect();
        parts.push(format!(
            "{}\n{}",
            l.t(
                "Von einem laufenden Server benutzt, sie werden bei seinem nächsten Neustart aktualisiert:",
                "Used by a running server, they are updated at its next restart:"
            ),
            lines.join("\n")
        ));
    }
    if !done.skipped_client.is_empty() {
        parts.push(
            l.t(
                "Das Spiel hat die Dateien der Mods offen: sie werden aktualisiert, sobald es beendet ist.",
                "The game keeps the files of the mods open: they are updated once it is closed.",
            )
            .to_string(),
        );
    }
    let problem = done.error.is_some() || !done.failed.is_empty();
    if parts.is_empty() {
        let n = done.requested.len();
        parts.push(match n {
            0 => l.t("Die Listen enthalten keine Workshop-Mods.", "The lists hold no workshop mods.").to_string(),
            _ => l
                .t("{n} Mods geprüft: alle sind auf dem neuesten Stand.", "{n} mods checked: all of them are current.")
                .replace("{n}", &n.to_string()),
        });
    }
    (problem, parts.join("\n\n"))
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
