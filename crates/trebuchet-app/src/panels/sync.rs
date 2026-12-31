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
            // The buttons first: the address takes what is left of the row and never lies under them.
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if button(ui, Kind::Primary, Some(icon::ARROWS_CLOCKWISE), l.tr("Sync")).clicked() {
                    sync_request = Some(false);
                }
                if button(ui, Kind::Secondary, Some(icon::NOTE_PENCIL), l.tr("Edit")).clicked() {
                    sync_request = Some(true);
                }
                ui.with_layout(Layout::top_down(Align::Min), |ui| {
                    ui.label(RichText::new(l.tr("Sync")).font(theme::semibold(15.0)).color(p.text));
                    let url = if url.is_empty() { l.t("Keine Adresse", "No address") } else { url.as_str() };
                    ui.add(
                        egui::Label::new(RichText::new(url).font(egui::FontId::monospace(12.5)).color(p.text_muted))
                            .truncate(),
                    );
                });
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
            if edit && !sample {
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
        match fetch(&profile, l).await {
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
                dialogs.error(l.tr("Sync"), e).await;
            }
        }
    });
}

/// `AppSyncFiles.Sync`: a Steam collection gives the mod list (the rest of the list stays); a JSON file replaces the
/// list (with its address kept).
async fn fetch(profile: &SyncProfile, l: Lang) -> Result<SyncProfile, String> {
    match classify_sync_url(&profile.sync_url).map_err(|e| format!("{}\n{e}", l.tr("InvalidURL")))? {
        SyncSource::SteamCollection { collection_id } => {
            let api = trebuchet_steam::SteamWebApi::with_reqwest()?;
            let details = api.get_collection_details(&[collection_id]).await.map_err(|e| e.to_string())?;
            apply_collection(profile, collection_id, &details, l)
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

fn apply_collection(
    profile: &SyncProfile,
    id: u64,
    details: &trebuchet_steam::webapi::CollectionDetailsResponse,
    l: Lang,
) -> Result<SyncProfile, String> {
    let failed = |code| {
        format!(
            "{} ({code})",
            l.t(
                "Steam konnte die Sammlung nicht laden. Die Liste bleibt unverändert.",
                "Steam could not load the collection. The list remains unchanged.",
            )
        )
    };
    if details.result != 1 {
        return Err(failed(details.result));
    }
    let [collection] = details.collectiondetails.as_slice() else {
        return Err(l.t("Keine eindeutige Sammlung erhalten.", "Steam did not return exactly one collection.").into());
    };
    if collection.result != 1 {
        return Err(failed(collection.result));
    }
    if id == 0 || collection.publishedfileid.trim().parse::<u64>() != Ok(id) {
        return Err(l.t("Die Sammlungs-ID stimmt nicht überein.", "The collection ID does not match.").into());
    }
    let children = collection.child_ids().ok_or_else(|| {
        l.t(
            "Die Sammlung enthält eine ungültige Mod-ID. Die Liste bleibt unverändert.",
            "The collection contains an invalid mod ID. The list remains unchanged.",
        )
    })?;
    if children.is_empty() && !profile.modlist.is_empty() {
        return Err(l
            .t(
                "Die Sammlung ist leer; die Liste bleibt unverändert",
                "The collection is empty. The list remains unchanged.",
            )
            .into());
    }
    let mut synced = profile.clone();
    synced.modlist = children.iter().map(u64::to_string).collect();
    Ok(synced)
}

#[cfg(test)]
mod tests {
    use super::*;
    use trebuchet_steam::webapi::{CollectionDetails, CollectionDetailsResponse, CollectionElement};

    #[test]
    fn sync_rejects_failed_wrong_or_partial_collections() {
        let profile = SyncProfile { modlist: vec!["7".into()], sync_url: "url".into(), ..Default::default() };
        let child = |id: &str| CollectionElement { publishedfileid: id.into(), ..Default::default() };
        let mut reply = CollectionDetailsResponse {
            result: 1,
            resultcount: 1,
            collectiondetails: vec![CollectionDetails {
                publishedfileid: "4".into(),
                result: 1,
                children: vec![child("9"), child("8")],
            }],
        };
        let apply = |reply: &CollectionDetailsResponse| apply_collection(&profile, 4, reply, Lang::En);
        let synced = apply(&reply).unwrap();
        assert_eq!(synced.modlist, ["9", "8"]);
        assert_eq!(synced.sync_url, profile.sync_url);
        reply.result = 2;
        assert!(apply(&reply).is_err());
        reply.result = 1;
        reply.collectiondetails[0].result = 9;
        assert!(apply(&reply).is_err());
        reply.collectiondetails[0].result = 1;
        assert!(apply_collection(&profile, 5, &reply, Lang::En).is_err());
        for id in ["bad", "0", "", "18446744073709551616"] {
            reply.collectiondetails[0].children[1] = child(id);
            assert!(apply(&reply).is_err());
        }
        reply.collectiondetails.clear();
        assert!(apply(&reply).is_err());
    }

    #[test]
    fn sync_keeps_list_for_empty_collection() {
        let profile = SyncProfile { modlist: vec!["7".into()], ..Default::default() };
        let reply = CollectionDetailsResponse {
            result: 1,
            resultcount: 1,
            collectiondetails: vec![CollectionDetails { publishedfileid: "4".into(), result: 1, children: vec![] }],
        };
        assert_eq!(
            apply_collection(&profile, 4, &reply, Lang::De).unwrap_err(),
            "Die Sammlung ist leer; die Liste bleibt unverändert"
        );
        assert_eq!(
            apply_collection(&profile, 4, &reply, Lang::En).unwrap_err(),
            "The collection is empty. The list remains unchanged."
        );
    }
}
