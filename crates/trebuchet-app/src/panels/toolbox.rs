//! Toolbox (`ToolboxPanel`): removes the downloaded mods that no mod list and no sync list uses any more
//! (`Operations.OnBoardingRemoveUnusedMods`).

use crate::app::{AppEvent, AppState};
use crate::theme::{self, Palette};
use crate::widgets::{self, Kind, Tone};
use egui::{RichText, Ui};
use egui_phosphor::regular as icon;
use std::collections::HashSet;
use std::time::{Duration, Instant};
use trebuchet_data::files::{ProfileKind, ProfileStore};
use trebuchet_data::{ModListProfile, SyncProfile};

/// What the panel keeps between frames.
#[derive(Default)]
pub struct ToolboxView {
    /// Unused mods, counted when the panel shows (`DisplayPanel`).
    unused: Option<usize>,
    counted: Option<Instant>,
    /// The count under way: it reads every list and the workshop folder, so not on the window's thread.
    counting: Option<std::sync::mpsc::Receiver<Option<usize>>>,
}

pub fn show(ui: &mut Ui, s: &mut AppState) {
    let l = s.lang;
    let p = Palette::current(ui.ctx());
    if let Some(counting) = &s.toolbox.counting
        && let Ok(unused) = counting.try_recv()
    {
        s.toolbox.unused = unused;
        s.toolbox.counting = None;
    }
    if s.toolbox.counting.is_none() && s.toolbox.counted.is_none_or(|at| at.elapsed() > Duration::from_secs(5)) {
        s.toolbox.counted = Some(Instant::now());
        count_unused(s, ui.ctx());
    }
    let unused = s.toolbox.unused.unwrap_or(0);
    // The first count is under way: no provisional zero.
    let first_count = s.toolbox.unused.is_none() && s.toolbox.counting.is_some();
    widgets::card(ui, |ui| {
        ui.set_width(ui.available_width());
        // Title and button in one row, the explanation below over the whole width (beside the button it ran into it).
        ui.horizontal(|ui| {
            widgets::icon_tile(ui, icon::BROOM, Tone::Warning.color(p), 40.0);
            ui.label(RichText::new(l.tr("TrimUnusedMods")).font(theme::semibold(16.0)).color(p.text));
            if first_count {
                widgets::spinner(ui, 16.0, p.text_muted);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let enabled = unused > 0 && !s.busy.load(std::sync::atomic::Ordering::Relaxed);
                if widgets::button_enabled(ui, Kind::Danger, Some(icon::TRASH), l.tr("TrimUnusedMods"), enabled)
                    .clicked()
                {
                    remove_unused(s);
                }
            });
        });
        if !first_count {
            ui.add_space(2.0);
            ui.add(
                egui::Label::new(
                    RichText::new(l.tf("TrimUnusedModsSub", &[&unused])).font(theme::regular(12.5)).color(p.text_muted),
                )
                .wrap(),
            );
        }
    });
}

/// The workshop mods of every mod list and sync list (`Operations.GetUsedMods`): servers and the game can use sync
/// lists too.
fn used_mods(s: &AppState) -> HashSet<u64> {
    used_mods_in(&s.store.paths())
}

fn used_mods_in(paths: &trebuchet_data::files::AppPaths) -> HashSet<u64> {
    let mut used = HashSet::new();
    let lists: ProfileStore<ModListProfile> = ProfileStore::new(paths.profile_folder(ProfileKind::ModList));
    for name in lists.list() {
        if let Some(list) = lists.try_load(&name) {
            used.extend(list.modlist.iter().filter_map(|e| trebuchet_data::modlist::try_parse_mod_id(e)));
        }
    }
    let syncs: ProfileStore<SyncProfile> = ProfileStore::new(paths.profile_folder(ProfileKind::Sync));
    for name in syncs.list() {
        if let Some(sync) = syncs.try_load(&name) {
            used.extend(sync.modlist.iter().filter_map(|e| e.trim().parse::<u64>().ok()));
        }
    }
    used
}

/// Counts the unused mods on a thread of its own; the panel shows the result when it is there.
fn count_unused(s: &mut AppState, ctx: &egui::Context) {
    if s.sample {
        s.toolbox.unused = Some(4);
        return;
    }
    let Some(steam) = s.steam.clone() else {
        s.toolbox.unused = None;
        return;
    };
    let paths = s.store.paths();
    let (send, receive) = std::sync::mpsc::channel();
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let _ = send.send(Some(steam.unused_mods(&used_mods_in(&paths)).len()));
        ctx.request_repaint();
    });
    s.toolbox.counting = Some(receive);
}

/// `OnBoardingRemoveUnusedMods`: tells when there is nothing to remove, otherwise asks, then removes with progress.
fn remove_unused(s: &AppState) {
    let l = s.lang;
    let Some(steam) = s.steam.clone() else { return };
    let used = used_mods(s);
    let count = steam.unused_mods(&used).len();
    s.spawn(move |dialogs, events| async move {
        if count == 0 {
            dialogs.message(l.tr("OnBoardingNoUnusedMods"), l.tr("OnBoardingNoUnusedModsSub")).await;
            return;
        }
        let text = l.tf("OnBoardingModTrimConfirmSub", &[&count]);
        if !dialogs.confirm_danger(l.tr("OnBoardingModTrimConfirm"), text, l.tr("Delete")).await {
            return;
        }
        tracing::info!("Cleaning unused mods");
        let progress = dialogs.progress(l.tr("OnBoardingModTrimConfirm"), "", None);
        let report = progress.reporter();
        let result = tokio::task::spawn_blocking(move || {
            steam.remove_unused_mods(&used, |done, total| report(done as f64 / total.max(1) as f64))
        })
        .await;
        progress.close();
        match result {
            Ok(Ok(removed)) => {
                for (path, e) in &removed.failed {
                    tracing::warn!("{} could not be deleted: {e}", path.display());
                }
            }
            Ok(Err(e)) => {
                tracing::error!("Failed to remove unused mods: {e}");
                dialogs.error(l.tr("TrimUnusedMods"), e.to_string()).await;
            }
            Err(e) => dialogs.error(l.tr("TrimUnusedMods"), e.to_string()).await,
        }
        let _ = events.send(AppEvent::ModsChanged);
    });
}
