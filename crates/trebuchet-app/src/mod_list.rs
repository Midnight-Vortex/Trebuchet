//! The list of mods of a mod list or sync list (`ModListViewModel`, `ModListDisplayViewModel`, the mod file view
//! models): each entry a workshop mod (by id) or a local file, with what Steam says about it (title, size, whether the
//! installed version is current) and whether it is on this PC. Searching and sorting only change the view; the load
//! order changes by dragging (when neither is active) and by removing, as in the original.

use crate::i18n::{Lang, LangExt};
use crate::theme::{self, Palette, tint};
use crate::widgets::{self, Tone, icon_button};
use egui::{Align, CornerRadius, Frame, Layout, Margin, Rect, RichText, Sense, Stroke, Ui, UiBuilder, pos2, vec2};
use egui_phosphor::regular as icon;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use trebuchet_steam::{PublishedMod, UgcStatus};

/// How often the files on disk are looked at again.
const RESCAN: Duration = Duration::from_secs(4);

/// What the view keeps between frames.
#[derive(Default)]
pub struct ModListView {
    pub search: String,
    /// 0 load order, 1 name, 2 size, 3 last update.
    pub sort: usize,
    local: HashMap<String, Option<Local>>,
    scanned: Option<Instant>,
}

/// A mod file on this PC.
#[derive(Debug, Clone)]
struct Local {
    path: PathBuf,
    size: u64,
}

impl ModListView {
    /// Looks at the files of `entries` again soon (after a download or a change of the list).
    pub fn rescan(&mut self) {
        self.scanned = None;
    }

    fn scan(&mut self, entries: &[String], workshop: &Path) {
        if self.scanned.is_some_and(|at| at.elapsed() < RESCAN) {
            return;
        }
        self.scanned = Some(Instant::now());
        self.local = entries
            .iter()
            .map(|entry| {
                let local = trebuchet_data::modlist::resolve_mod_path(workshop, entry).map(PathBuf::from).map(|path| {
                    let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
                    Local { path, size }
                });
                (entry.clone(), local)
            })
            .collect();
    }
}

/// What the user asked for in the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ListAction {
    /// The entries changed (removed, moved, files dropped): save the list.
    Changed,
    /// Download these workshop mods.
    Update(Vec<u64>),
}

/// The state of one entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryState {
    UpToDate,
    Update,
    Missing,
    Corrupted,
    /// A workshop mod Steam does not know (any more).
    Unknown,
    /// A local file that is there.
    LocalFile,
}

/// The state of an entry from the Steam details and the disk.
fn entry_state(id: Option<u64>, details: Option<&PublishedMod>, local: Option<&Local>) -> EntryState {
    match (id, details) {
        (Some(_), Some(d)) if d.creator_app_id == 0 => EntryState::Unknown,
        (Some(_), Some(d)) => match d.status.status {
            UgcStatus::UpToDate => EntryState::UpToDate,
            UgcStatus::Updatable => EntryState::Update,
            UgcStatus::Missing => EntryState::Missing,
            UgcStatus::Corrupted => EntryState::Corrupted,
        },
        (Some(_), None) if local.is_some() => EntryState::UpToDate,
        (Some(_), None) => EntryState::Missing,
        (None, _) if local.is_some() => EntryState::LocalFile,
        (None, _) => EntryState::Missing,
    }
}

fn state_label(l: Lang, state: EntryState) -> (Tone, &'static str) {
    match state {
        EntryState::UpToDate => (Tone::Success, l.t("Aktuell", "Up to date")),
        EntryState::Update => (Tone::Warning, l.t("Update verfügbar", "Update available")),
        EntryState::Missing => (Tone::Danger, l.t("Fehlt", "Missing")),
        EntryState::Corrupted => (Tone::Purple, l.t("Beschädigt", "Corrupted")),
        EntryState::Unknown => (Tone::Neutral, l.t("Nicht im Workshop", "Not on the workshop")),
        EntryState::LocalFile => (Tone::Info, l.t("Lokale Datei", "Local file")),
    }
}

/// Totals of a list: mods, bytes, and the workshop mods that need a download.
pub fn totals(entries: &[String], details: &HashMap<u64, PublishedMod>, view: &ModListView) -> (usize, u64, Vec<u64>) {
    let mut bytes = 0u64;
    let mut outdated = Vec::new();
    for entry in entries {
        let id = trebuchet_data::modlist::try_parse_mod_id(entry);
        let d = id.and_then(|id| details.get(&id));
        let local = view.local.get(entry).and_then(Option::as_ref);
        bytes += d.map(|d| d.file_size.max(0) as u64).or(local.map(|x| x.size)).unwrap_or(0);
        if let Some(id) = id
            && matches!(
                entry_state(Some(id), d, local),
                EntryState::Update | EntryState::Missing | EntryState::Corrupted
            )
        {
            outdated.push(id);
        }
    }
    (entries.len(), bytes, outdated)
}

/// What the list shows its entries with.
pub struct Sources<'a> {
    /// What Steam said about the workshop mods.
    pub details: &'a HashMap<u64, PublishedMod>,
    /// `<data>/Workshop`, where the downloaded mods are.
    pub workshop: &'a Path,
    /// The preview pictures.
    pub thumbs: &'a crate::thumbs::Thumbs,
    /// Rows can be removed and moved, `.pak` files can be dropped onto the window.
    pub editable: bool,
}

/// The list.
pub fn show(
    ui: &mut Ui,
    l: Lang,
    entries: &mut Vec<String>,
    view: &mut ModListView,
    sources: &Sources<'_>,
) -> Option<ListAction> {
    let Sources { details, workshop, thumbs, editable } = *sources;
    let p = Palette::current(ui.ctx());
    view.scan(entries, workshop);
    let mut action = None;

    // Files dropped onto the window (`DropFiles`: only .pak files).
    if editable {
        let dropped: Vec<String> = ui.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .filter(|p| !p.as_os_str().is_empty())
                .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("pak")))
                .map(|p| p.display().to_string())
                .collect()
        });
        if !dropped.is_empty() {
            entries.extend(dropped);
            view.rescan();
            action = Some(ListAction::Changed);
        }
    }

    let mut order: Vec<usize> = (0..entries.len()).collect();
    let needle = view.search.trim().to_lowercase();
    let title_of = |i: usize| -> String {
        let entry = &entries[i];
        trebuchet_data::modlist::try_parse_mod_id(entry)
            .and_then(|id| details.get(&id))
            .map(|d| d.title.clone())
            .unwrap_or_else(|| file_title(entry))
    };
    if !needle.is_empty() {
        let pattern = regex::RegexBuilder::new(&needle).case_insensitive(true).build().ok();
        order.retain(|&i| {
            let hay = format!("{} {}", title_of(i), entries[i]);
            match &pattern {
                Some(re) => re.is_match(&hay),
                None => hay.to_lowercase().contains(&needle),
            }
        });
    }
    let size_of = |i: usize| -> u64 {
        let entry = &entries[i];
        trebuchet_data::modlist::try_parse_mod_id(entry)
            .and_then(|id| details.get(&id))
            .map(|d| d.file_size.max(0) as u64)
            .or_else(|| view.local.get(entry).and_then(Option::as_ref).map(|x| x.size))
            .unwrap_or(0)
    };
    let updated_of = |i: usize| -> u64 {
        trebuchet_data::modlist::try_parse_mod_id(&entries[i])
            .and_then(|id| details.get(&id))
            .map_or(0, |d| d.time_updated)
    };
    match view.sort {
        1 => order.sort_by_key(|&i| title_of(i).to_lowercase()),
        2 => order.sort_by_key(|&i| std::cmp::Reverse(size_of(i))),
        3 => order.sort_by_key(|&i| std::cmp::Reverse(updated_of(i))),
        _ => {}
    }
    let can_drag = editable && view.sort == 0 && needle.is_empty();

    let mut remove = None;
    let mut moved: Option<(usize, usize)> = None;
    let mut update = None;
    Frame::new()
        .fill(p.surface)
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(CornerRadius::same(14))
        .inner_margin(Margin::same(6))
        .shadow(p.card_shadow)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 0.0;
            if order.is_empty() {
                let (title, text) = if entries.is_empty() && !editable {
                    (
                        l.t("Keine Mods", "No mods"),
                        l.t(
                            "Noch nichts synchronisiert: „Synchronisieren“ holt die Mods von der Adresse.",
                            "Nothing synchronized yet: “Synchronize” fetches the mods from the address.",
                        ),
                    )
                } else if entries.is_empty() {
                    (
                        l.t("Keine Mods", "No mods"),
                        l.t(
                            "Mods über „Als Text bearbeiten“, den Workshop oder per Drag & Drop von .pak-Dateien hinzufügen.",
                            "Add mods with “Edit as text”, the workshop or by dropping .pak files.",
                        ),
                    )
                } else {
                    (l.t("Nichts gefunden", "Nothing found"), l.t("Kein Mod passt zur Suche.", "No mod matches the search."))
                };
                widgets::empty_state(ui, icon::PUZZLE_PIECE, title, text, &[]);
            }
            let last = order.len().saturating_sub(1);
            for (row, &i) in order.iter().enumerate() {
                let entry = entries[i].clone();
                let id = trebuchet_data::modlist::try_parse_mod_id(&entry);
                let d = id.and_then(|id| details.get(&id));
                let local = view.local.get(&entry).and_then(Option::as_ref).cloned();
                let state = entry_state(id, d, local.as_ref());
                let picture = d.and_then(|d| thumbs.get(ui.ctx(), &d.preview_url));
                let row_data = Row { index: i, entry: &entry, id, details: d, local: local.as_ref(), state, picture };
                let r = mod_row(ui, l, &row_data, row == last, editable, can_drag);
                if r.remove {
                    remove = Some(i);
                }
                if r.update {
                    update = id;
                }
                if let Some(from) = r.dropped_from {
                    moved = Some((from, i));
                }
            }
        });
    if let Some(i) = remove {
        entries.remove(i);
        view.rescan();
        action = Some(ListAction::Changed);
    }
    if let Some((from, to)) = moved
        && from != to
        && from < entries.len()
        && to < entries.len()
    {
        let entry = entries.remove(from);
        entries.insert(to, entry);
        action = Some(ListAction::Changed);
    }
    if let Some(id) = update {
        action = Some(ListAction::Update(vec![id]));
    }
    action
}

/// The name of a local mod file (`LocalModFile`): the file name without `.pak`.
fn file_title(entry: &str) -> String {
    Path::new(entry).file_stem().map_or_else(|| entry.to_string(), |x| x.to_string_lossy().into_owned())
}

struct RowResult {
    remove: bool,
    update: bool,
    /// Another row was dropped onto this one (its index in the list).
    dropped_from: Option<usize>,
}

/// What a row shows.
struct Row<'a> {
    index: usize,
    entry: &'a str,
    id: Option<u64>,
    details: Option<&'a PublishedMod>,
    local: Option<&'a Local>,
    state: EntryState,
    /// The preview picture from the workshop, when it is loaded.
    picture: Option<egui::TextureHandle>,
}

fn mod_row(ui: &mut Ui, l: Lang, row: &Row<'_>, last: bool, editable: bool, can_drag: bool) -> RowResult {
    let Row { index, entry, id, details, local, state, .. } = *row;
    let p = Palette::current(ui.ctx());
    let mut result = RowResult { remove: false, update: false, dropped_from: None };
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 66.0), Sense::hover());
    let hovered = response.hovered() || ui.rect_contains_pointer(rect);
    let (tone, status) = state_label(l, state);
    let color = tone.color(p);
    let title = details.map(|d| d.title.clone()).filter(|t| !t.is_empty()).unwrap_or_else(|| file_title(entry));

    // Dragging: the handle carries the index, a row takes it when released over it.
    if can_drag && let Some(from) = response.dnd_release_payload::<usize>() {
        result.dropped_from = Some(*from);
    }
    let drag_target = can_drag && egui::DragAndDrop::has_any_payload(ui.ctx()) && hovered;
    let painter = ui.painter();
    if hovered {
        painter.rect_filled(rect, CornerRadius::same(10), tint(p.raised, if p.dark { 0.9 } else { 1.0 }));
    }
    if drag_target {
        painter.line_segment([rect.left_top(), rect.right_top()], Stroke::new(2.0, p.accent));
    }
    let edge =
        Rect::from_min_max(pos2(rect.left() + 4.0, rect.top() + 14.0), pos2(rect.left() + 7.0, rect.bottom() - 14.0));
    painter.rect_filled(edge, CornerRadius::same(2), color);
    if !last {
        painter.line_segment(
            [pos2(rect.left() + 64.0, rect.bottom()), pos2(rect.right() - 12.0, rect.bottom())],
            Stroke::new(1.0, p.border),
        );
    }

    let inner = rect.shrink2(vec2(14.0, 0.0));
    ui.scope_builder(UiBuilder::new().max_rect(inner).layout(Layout::left_to_right(Align::Center)), |ui| {
        ui.spacing_mut().item_spacing.x = 12.0;
        let handle = RichText::new(icon::DOTS_SIX_VERTICAL).size(16.0).color(if hovered && can_drag {
            p.text_muted
        } else {
            p.text_faint
        });
        if can_drag {
            ui.dnd_drag_source(egui::Id::new(("mod-row", index)), index, |ui| {
                ui.label(handle);
            })
            .response
            .on_hover_text(l.t("Ziehen ändert die Ladereihenfolge", "Drag to change the load order"));
        } else {
            ui.label(handle);
        }
        ui.label(RichText::new(format!("{:02}", index + 1)).font(theme::semibold(12.0)).color(p.text_faint));
        match &row.picture {
            Some(texture) => widgets::mod_picture(ui, texture, 42.0),
            None => widgets::mod_thumb(ui, id.unwrap_or(index as u64), &title, 42.0),
        };
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                ui.add(egui::Label::new(RichText::new(&title).font(theme::semibold(14.0)).color(p.text)).truncate());
                if let Some(d) = details {
                    let enhanced = trebuchet_core::workshop::title_implies_enhanced(Some(&d.title))
                        || d.tags.iter().any(|t| t.eq_ignore_ascii_case("Enhanced"));
                    if enhanced {
                        widgets::chip(ui, Tone::Info, "Enhanced");
                    }
                }
            });
            let line = match (id, details) {
                (Some(id), Some(d)) if d.time_updated > 0 => {
                    format!("ID {id}  ·  {} {}", l.t("aktualisiert", "updated"), ago(l, d.time_updated))
                }
                (Some(id), _) => format!("ID {id}"),
                (None, _) => local.map_or_else(|| entry.to_string(), |x| x.path.display().to_string()),
            };
            ui.add(egui::Label::new(RichText::new(line).font(theme::regular(12.0)).color(p.text_muted)).truncate());
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            if hovered {
                if editable && icon_button(ui, icon::TRASH, l.tr("RemoveFromList")).clicked() {
                    result.remove = true;
                }
                if let Some(id) = id
                    && icon_button(ui, icon::ARROW_SQUARE_OUT, l.tr("OpenWorkshopPage")).clicked()
                {
                    ui.ctx().open_url(egui::OpenUrl::new_tab(trebuchet_steam::webapi::workshop_page_url(id)));
                }
                if id.is_some()
                    && matches!(state, EntryState::Update | EntryState::Missing | EntryState::Corrupted)
                    && icon_button(ui, icon::DOWNLOAD_SIMPLE, l.tr("Update")).clicked()
                {
                    result.update = true;
                }
            }
            ui.add_space(8.0);
            let (pill_rect, _) = ui.allocate_exact_size(vec2(150.0, 24.0), Sense::hover());
            let mut pill_ui =
                ui.new_child(UiBuilder::new().max_rect(pill_rect).layout(Layout::right_to_left(Align::Center)));
            widgets::pill(&mut pill_ui, tone, status, false);
            ui.add_space(12.0);
            let size = details.map(|d| d.file_size.max(0) as u64).or(local.map(|x| x.size)).unwrap_or(0);
            if size > 0 {
                ui.label(RichText::new(l.size(size)).font(theme::regular(12.5)).color(p.text_muted));
            }
        });
    });
    result
}

/// "3 days ago" from a unix time.
fn ago(l: Lang, unix: u64) -> String {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let days = now.saturating_sub(unix) / 86_400;
    match (l, days) {
        (Lang::De, 0) => "heute".into(),
        (Lang::De, 1) => "gestern".into(),
        (Lang::De, n) => format!("vor {n} Tagen"),
        (_, 0) => "today".into(),
        (_, 1) => "yesterday".into(),
        (_, n) => format!("{n} days ago"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use trebuchet_steam::UgcFileStatus;

    fn published(id: u64, status: UgcStatus, creator: u32) -> PublishedMod {
        PublishedMod {
            status: UgcFileStatus::new(id, status),
            title: format!("Mod {id}"),
            preview_url: String::new(),
            time_updated: 0,
            has_workshop_file: true,
            content_id: 1,
            published_file_id: id,
            file_size: 100,
            creator_app_id: creator,
            consumer_app_id: 440_900,
            tags: Vec::new(),
        }
    }

    #[test]
    fn states_follow_steam_then_the_disk() {
        let local = Local { path: "x.pak".into(), size: 5 };
        assert_eq!(entry_state(Some(1), Some(&published(1, UgcStatus::Updatable, 440_900)), None), EntryState::Update);
        assert_eq!(entry_state(Some(1), Some(&published(1, UgcStatus::UpToDate, 0)), None), EntryState::Unknown);
        assert_eq!(entry_state(Some(1), None, Some(&local)), EntryState::UpToDate);
        assert_eq!(entry_state(Some(1), None, None), EntryState::Missing);
        assert_eq!(entry_state(None, None, Some(&local)), EntryState::LocalFile);
        assert_eq!(file_title("/mods/Better Thralls.pak"), "Better Thralls");
    }
}
