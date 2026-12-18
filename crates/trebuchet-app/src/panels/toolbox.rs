//! Toolbox (`ToolboxPanel`): removes the downloaded mods that no mod list and no sync list uses any more
//! (`Operations.OnBoardingRemoveUnusedMods`).

use crate::app::{AppEvent, AppState};
use crate::i18n::{Lang, LangExt};
use crate::theme::{self, Palette};
use crate::widgets::{self, Kind, Tone};
use egui::{RichText, Ui};
use egui_phosphor::regular as icon;
use std::collections::HashSet;
use std::time::{Duration, Instant};
use trebuchet_data::files::{AppPaths, ProfileError, ProfileStore};
use trebuchet_data::{ModListProfile, SyncProfile};

/// What the panel keeps between frames.
#[derive(Default)]
pub struct ToolboxView {
    /// Unused mods, counted when the panel shows (`DisplayPanel`).
    unused: Option<Result<usize, ProfileError>>,
    counted: Option<Instant>,
    /// The count under way: it reads every list and the workshop folder, so not on the window's thread.
    counting: Option<std::sync::mpsc::Receiver<Result<usize, ProfileError>>>,
}

pub fn show(ui: &mut Ui, s: &mut AppState) {
    let l = s.lang;
    let p = Palette::current(ui.ctx());
    if let Some(counting) = &s.toolbox.counting
        && let Ok(unused) = counting.try_recv()
    {
        s.toolbox.unused = Some(unused);
        s.toolbox.counting = None;
    }
    if s.toolbox.counting.is_none() && s.toolbox.counted.is_none_or(|at| at.elapsed() > Duration::from_secs(5)) {
        s.toolbox.counted = Some(Instant::now());
        count_unused(s, ui.ctx());
    }
    let unused = s.toolbox.unused.as_ref().and_then(|result| result.as_ref().ok()).copied().unwrap_or(0);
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
        if let Some(Err(error)) = &s.toolbox.unused {
            widgets::status_card(ui, Tone::Danger.color(p), |ui| {
                ui.label(RichText::new(scan_error(l, error)).color(p.text));
            });
        } else if !first_count {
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

fn scan_error(l: Lang, error: &ProfileError) -> String {
    let message = l.t(
        "Nicht alle Listen konnten gelesen werden. Es werden keine Mods gelöscht.",
        "Some lists could not be read. No mods will be deleted.",
    );
    format!("{message}\n{error}")
}

/// Servers and the game can use either kind of list.
fn scan_lists(paths: &AppPaths) -> Result<HashSet<u64>, ProfileError> {
    let mut used = HashSet::new();
    let mut add = |entries: &[String]| {
        used.extend(entries.iter().filter_map(|e| trebuchet_data::modlist::try_parse_mod_id(e)));
    };
    ProfileStore::<ModListProfile>::for_paths(paths).try_for_each_list(|list| add(&list.modlist))?;
    ProfileStore::<SyncProfile>::for_paths(paths).try_for_each_list(|list| add(&list.modlist))?;
    Ok(used)
}

/// Counts the unused mods on a thread of its own; the panel shows the result when it is there.
fn count_unused(s: &mut AppState, ctx: &egui::Context) {
    if s.sample {
        s.toolbox.unused = Some(Ok(4));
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
        let _ = send.send(scan_lists(&paths).map(|used| steam.unused_mods(&used).len()));
        ctx.request_repaint();
    });
    s.toolbox.counting = Some(receive);
}

/// `OnBoardingRemoveUnusedMods`: tells when there is nothing to remove, otherwise asks, then removes with progress.
fn remove_unused(s: &AppState) {
    let l = s.lang;
    let Some(steam) = s.steam.clone() else { return };
    let paths = s.store.paths();
    s.spawn(move |dialogs, events| async move {
        let mut used = match scan_lists(&paths) {
            Ok(used) => used,
            Err(error) => {
                dialogs.error(l.tr("TrimUnusedMods"), scan_error(l, &error)).await;
                return;
            }
        };
        let count = steam.unused_mods(&used).len();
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
            // Lists can change while the confirmation is open. Protect both snapshots.
            used.extend(scan_lists(&paths).map_err(|error| scan_error(l, &error))?);
            steam
                .remove_unused_mods(&used, |done, total| report(done as f64 / total.max(1) as f64))
                .map_err(|e| e.to_string())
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
                dialogs.error(l.tr("TrimUnusedMods"), e).await;
            }
            Err(e) => dialogs.error(l.tr("TrimUnusedMods"), e.to_string()).await,
        }
        let _ = events.send(AppEvent::ModsChanged);
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn cleanup_requires_both_folders_and_every_list_without_repair() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(trebuchet_core::GameEdition::Enhanced, "", "", dir.path().into(), dir.path().into());
        let mods = ProfileStore::<ModListProfile>::for_paths(&paths);
        let sync = ProfileStore::<SyncProfile>::for_paths(&paths);
        mods.save("good", &ModListProfile { modlist: vec!["7".into()] }).unwrap();
        sync.save("good", &SyncProfile { modlist: vec!["8".into()], ..Default::default() }).unwrap();
        assert_eq!(scan_lists(&paths).unwrap(), HashSet::from([7, 8]));
        for (file, contents) in
            [(mods.path("bad"), "{"), (sync.path("bad"), r#"{"Modlist":42}"#), (mods.path("bad"), "[]")]
        {
            fs::write(&file, contents).unwrap();
            let err = scan_lists(&paths).unwrap_err();
            assert!(err.to_string().contains(&file.display().to_string()));
            assert_eq!(fs::read_to_string(&file).unwrap(), contents);
            fs::remove_file(file).unwrap();
        }
        // Nobody ever made a sync list: its folder is missing, the mod lists still count.
        fs::remove_file(sync.path("good")).unwrap();
        fs::remove_dir(sync.base_folder()).unwrap();
        assert_eq!(scan_lists(&paths).unwrap(), HashSet::from([7]));
        fs::write(sync.base_folder(), "not a directory").unwrap();
        assert!(scan_lists(&paths).is_err());
    }

    // An unreachable profile folder (a drive not there) must not make every mod look unused.
    #[test]
    fn a_missing_profile_folder_blocks_the_cleanup() {
        let dir = tempfile::tempdir().unwrap();
        let gone = dir.path().join("gone");
        let paths = AppPaths::new(trebuchet_core::GameEdition::Enhanced, "", "", gone.clone(), gone);
        assert!(scan_lists(&paths).is_err());
    }
}
