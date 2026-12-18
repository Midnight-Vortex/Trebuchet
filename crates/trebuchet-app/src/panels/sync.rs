//! Synchronize (`SyncPanel`): sync lists follow a Steam collection or a JSON file on the web (a Trebuchet export):
//! the file menu, the address, the synchronization, and the mods and server connections of the list (read only).

use crate::app::{AppEvent, AppState};
use crate::i18n::{Lang, LangExt};
use crate::mod_list;
use crate::profile_menu;
use crate::theme::{self, Palette};
use crate::widgets::{self, Kind, Tone, button, chip};
use egui::{Align, Layout, RichText, Ui};
use egui_phosphor::regular as icon;
use trebuchet_data::SyncProfile;
use trebuchet_data::sync::{
    SYNC_DOWNLOAD_TIMEOUT, SYNC_MAX_CONTENT_LENGTH, SyncSource, check_sync_response, classify_sync_url,
    import_sync_profile,
};

/// The file menu of the sync lists: it stays above the page while the page scrolls (`panels::pinned`).
pub fn pinned(ui: &mut Ui, s: &mut AppState) {
    s.sync_lists.rescan();
    if let Some(action) = profile_menu::show(ui, s.lang, &s.sync_lists) {
        profile_menu::act(s, &s.sync_lists, action);
    }
}

pub fn show(ui: &mut Ui, s: &mut AppState) {
    let l = s.lang;
    let p = Palette::current(ui.ctx());
    s.sync_lists.rescan();
    let Some(profile) = s.sync_lists.profile.as_mut() else {
        if let Some(error) = &s.sync_lists.error {
            widgets::status_card(ui, Tone::Danger.color(p), |ui| {
                ui.label(RichText::new(format!("Failed to load the profile ({error})")).color(p.text));
            });
        } else {
            widgets::empty_state(ui, icon::ARROWS_CLOCKWISE, l.tr("PanelSync"), l.tr("NoSyncProfile"), &[]);
        }
        return;
    };
    let mut entries = std::mem::take(&mut profile.modlist);
    let url = profile.sync_url.clone();
    let mut sync_request = None;
    super::mods::ensure_details(s, &entries, false);
    let workshop = s.store.paths().workshop_folder();
    let (bytes, outdated) = mod_list::totals(&entries, &s.mod_details, &s.sync_view);

    widgets::card(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            widgets::icon_tile(ui, icon::LINK, Tone::Info.color(p), 36.0);
            ui.vertical(|ui| {
                ui.label(RichText::new(l.tr("Sync")).font(theme::semibold(15.0)).color(p.text));
                let url = if url.is_empty() { l.t("Keine Adresse", "No address") } else { url.as_str() };
                ui.add(
                    egui::Label::new(RichText::new(url).font(egui::FontId::monospace(12.5)).color(p.text_muted))
                        .truncate(),
                );
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if button(ui, Kind::Primary, Some(icon::ARROWS_CLOCKWISE), l.tr("Sync")).clicked() {
                    sync_request = Some(false);
                }
                if button(ui, Kind::Secondary, Some(icon::NOTE_PENCIL), l.tr("Edit")).clicked() {
                    sync_request = Some(true);
                }
            });
        });
    });
    ui.add_space(12.0);
    mod_list::toolbar(ui, l, &mut s.sync_view);
    ui.add_space(12.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        chip(ui, Tone::Neutral, &mod_list::count_label(l, &mut s.sync_view, &entries, &s.mod_details));
        chip(ui, Tone::Neutral, &l.size(bytes)).on_hover_text(l.tr("ModlistSizeTip"));
        if s.details_loading {
            widgets::pill(ui, Tone::Info, l.t("Lade Daten von Steam …", "Loading data from Steam …"), true);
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
                super::mods::update_mods(s, ids);
            }
            if button(ui, Kind::Secondary, Some(icon::ARROW_CLOCKWISE), l.tr("RefreshModInfos")).clicked() {
                super::mods::ensure_details(s, &entries, true);
                s.sync_view.rescan();
            }
        });
    });
    if s.sync_view.is_active() {
        ui.add_space(6.0);
        ui.label(
            RichText::new(format!("{}  {}", icon::INFO, l.tr("ModViewVisualOnly")))
                .font(theme::regular(12.0))
                .color(p.text_faint),
        );
    }
    ui.add_space(10.0);
    let (can_download, progress) = super::mods::download_state(s);
    if let Some(mod_list::ListAction::Update(ids)) = mod_list::show(
        ui,
        l,
        &mut entries,
        &mut s.sync_view,
        &mod_list::Sources {
            details: &s.mod_details,
            workshop: &workshop,
            thumbs: &s.thumbs,
            editable: false,
            can_download,
            progress: &progress,
        },
    ) {
        super::mods::update_mods(s, ids);
    }
    ui.add_space(16.0);
    if let Some(profile) = s.sync_lists.profile.as_mut() {
        profile.modlist = entries;
        connections(ui, l, profile);
    }
    if let Some(edit) = sync_request {
        sync(s, edit);
    }
}

/// The server connections of the list (read only).
fn connections(ui: &mut Ui, l: Lang, profile: &SyncProfile) {
    let p = Palette::current(ui.ctx());
    crate::fields::section(ui, icon::PLUGS_CONNECTED, Tone::Purple, l.tr("PanelClientConnections"), |ui| {
        ui.add_space(8.0);
        if profile.client_connections.is_empty() {
            ui.label(
                RichText::new(l.t("Keine Verbindungen in dieser Liste.", "No connections in this list."))
                    .color(p.text_muted),
            );
        }
        egui::Grid::new("sync-connections").num_columns(3).spacing([18.0, 8.0]).show(ui, |ui| {
            for c in &profile.client_connections {
                ui.label(RichText::new(&c.name).font(theme::semibold(13.0)).color(p.text));
                ui.label(
                    RichText::new(format!("{}:{}", c.ip_address, c.port))
                        .font(egui::FontId::monospace(12.5))
                        .color(p.text_muted),
                );
                if !c.password.is_empty() {
                    widgets::chip(ui, Tone::Neutral, l.t("mit Passwort", "with password"));
                }
                ui.end_row();
            }
        });
        ui.add_space(6.0);
    });
}

/// `OnSync` (and `OnSyncEdit` with `edit`): asks for the address when there is none (or to edit it), then fetches
/// the collection or the JSON file and writes the list.
fn sync(s: &AppState, edit: bool) {
    let l = s.lang;
    let (Some(name), Some(profile)) = (s.sync_lists.selected.clone(), s.sync_lists.profile.clone()) else { return };
    let folder = s.store.paths().profile_folder(trebuchet_data::files::ProfileKind::Sync);
    let sample = s.sample;
    s.spawn(move |dialogs, events| async move {
        let mut profile = profile;
        if edit || profile.sync_url.trim().is_empty() {
            let validate = Box::new(|text: &str| if text.trim().is_empty() { Err(String::new()) } else { Ok(()) });
            let Some(url) =
                dialogs.input(l.tr("Sync"), l.tr("SyncText"), profile.sync_url.clone(), "https://", validate).await
            else {
                return;
            };
            profile.sync_url = url.trim().to_string();
            if !sample {
                let store: trebuchet_data::files::ProfileStore<SyncProfile> =
                    trebuchet_data::files::ProfileStore::new(&folder);
                if let Err(e) = store.save(&name, &profile) {
                    dialogs.error(l.tr("Sync"), e.to_string()).await;
                    return;
                }
            }
            if edit {
                let _ = events
                    .send(AppEvent::ProfileSelect { kind: trebuchet_data::files::ProfileKind::Sync, name: Some(name) });
                return;
            }
        }
        if sample {
            return;
        }
        tracing::info!("Sync modList");
        match fetch(&profile).await {
            Ok(synced) => {
                let store: trebuchet_data::files::ProfileStore<SyncProfile> =
                    trebuchet_data::files::ProfileStore::new(&folder);
                if let Err(e) = store.save(&name, &synced) {
                    dialogs.error(l.tr("Sync"), e.to_string()).await;
                    return;
                }
                let _ = events
                    .send(AppEvent::ProfileSelect { kind: trebuchet_data::files::ProfileKind::Sync, name: Some(name) });
            }
            Err(e) => {
                tracing::warn!("Failed: {e}");
                dialogs.error(l.tr("Sync"), format!("{}\n{e}", l.tr("InvalidURL"))).await;
            }
        }
    });
}

/// `AppSyncFiles.Sync`: a Steam collection gives the mod list (the rest of the list stays); a JSON file replaces the
/// list (with its address kept).
async fn fetch(profile: &SyncProfile) -> Result<SyncProfile, String> {
    match classify_sync_url(&profile.sync_url).map_err(|e| e.to_string())? {
        SyncSource::SteamCollection { collection_id } => {
            let api = trebuchet_steam::SteamWebApi::with_reqwest()?;
            let details = api.get_collection_details(&[collection_id]).await.map_err(|e| e.to_string())?;
            let first = details.collectiondetails.first().ok_or("Steam Collection is empty")?;
            let mut synced = profile.clone();
            synced.modlist = first.child_ids().iter().map(u64::to_string).collect();
            Ok(synced)
        }
        SyncSource::Json { url } => {
            let client =
                reqwest::Client::builder().timeout(SYNC_DOWNLOAD_TIMEOUT).build().map_err(|e| e.to_string())?;
            let response = client
                .get(&url)
                .send()
                .await
                .map_err(|e| e.to_string())?
                .error_for_status()
                .map_err(|e| e.to_string())?;
            let media =
                response.headers().get(reqwest::header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).map(String::from);
            check_sync_response(response.content_length(), media.as_deref()).map_err(|e| e.to_string())?;
            let body = response.bytes().await.map_err(|e| e.to_string())?;
            if body.len() as u64 > SYNC_MAX_CONTENT_LENGTH {
                return Err("Content was too big.".into());
            }
            let text = String::from_utf8_lossy(&body);
            let mut synced = import_sync_profile(&text).map_err(|e| e.to_string())?;
            if synced.sync_url.trim().is_empty() {
                synced.sync_url = profile.sync_url.clone();
            }
            Ok(synced)
        }
    }
}
