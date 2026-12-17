//! The list of mods of a mod list or sync list (`ModListViewModel`, `ModListDisplayViewModel`, the mod file view
//! models): each entry a workshop mod (by id) or a local file, with what Steam says about it (title, size, whether the
//! installed version is current) and whether it is on this PC. Searching and sorting only change the view; the load
//! order changes by dragging (when neither is active) and by removing, as in the original.

use crate::i18n::{Lang, LangExt};
use crate::theme::{self, Palette, tint};
use crate::widgets::{self, Kind, Tone, icon_button};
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
    /// A case-insensitive regex over title, entry and file path.
    pub search: String,
    /// 0 load order, 1 last update, 2 name, 3 size (the order of the original).
    pub sort: usize,
    pub descending: bool,
    local: HashMap<String, Option<Local>>,
    scanned: Option<Instant>,
    /// The look at the files under way (after the first one, on a thread of its own), and whether the entries changed
    /// meanwhile.
    scanning: Option<std::sync::mpsc::Receiver<HashMap<String, Option<Local>>>>,
    rescan_wanted: bool,
    /// The last [`ModListView::filter`] and what it was made of: the list draws and counts every frame.
    cache: Option<(FilterKey, Filtered)>,
}

/// What a filtered view depends on.
#[derive(Debug, Clone, PartialEq, Eq)]
struct FilterKey {
    search: String,
    sort: usize,
    descending: bool,
    entries: u64,
    details: usize,
    scanned: Option<Instant>,
}

/// A mod file on this PC.
#[derive(Debug, Clone)]
struct Local {
    path: PathBuf,
    size: u64,
}

/// The entries a view shows (`ModListDisplayViewModel.Refresh`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Filtered {
    /// Indexes into the entries, in the order shown.
    pub order: Vec<usize>,
    /// Why nothing is shown (translation key): the search is not a valid regex.
    pub error: Option<&'static str>,
}

impl ModListView {
    /// Searching or sorting changes the view (`IsViewActive`): rows cannot be moved then.
    pub fn is_active(&self) -> bool {
        self.sort != 0 || !self.search.trim().is_empty()
    }

    /// `ResetView`: no search, load order.
    pub fn reset(&mut self) {
        self.search.clear();
        self.sort = 0;
        self.descending = false;
    }

    /// The entries to show: those whose title, entry (ID or path) or file path match the search, sorted for the
    /// view only (`Refresh`). The sorts are stable, so equal keys keep the load order; mods without an update time
    /// come last both ways. The regex engine runs in linear time, so the original's 100 ms / 200 ms limits are not
    /// needed; too large a pattern counts as invalid.
    pub fn filter(&self, entries: &[String], details: &HashMap<u64, PublishedMod>) -> Filtered {
        let detail = |i: usize| trebuchet_data::modlist::try_parse_mod_id(&entries[i]).and_then(|id| details.get(&id));
        let title_of = |i: usize| detail(i).map_or_else(|| file_title(&entries[i]), |d| d.title.clone());
        let local = |i: usize| self.local.get(&entries[i]).and_then(Option::as_ref);
        let mut order: Vec<usize> = (0..entries.len()).collect();
        let pattern = self.search.trim();
        if !pattern.is_empty() {
            let Ok(re) = regex::RegexBuilder::new(pattern).case_insensitive(true).size_limit(1 << 20).build() else {
                return Filtered { order: Vec::new(), error: Some("ModViewInvalidRegex") };
            };
            order.retain(|&i| {
                re.is_match(&title_of(i))
                    || re.is_match(&entries[i])
                    || local(i).is_some_and(|x| re.is_match(&x.path.to_string_lossy()))
            });
        }
        let direction = |o: std::cmp::Ordering| if self.descending { o.reverse() } else { o };
        match self.sort {
            1 => {
                let updated = |i: usize| detail(i).map(|d| d.time_updated).filter(|&t| t > 0);
                order.sort_by(|&a, &b| match (updated(a), updated(b)) {
                    (Some(x), Some(y)) => direction(x.cmp(&y)),
                    (x, y) => x.is_none().cmp(&y.is_none()),
                });
            }
            2 => order.sort_by(|&a, &b| direction(title_of(a).to_lowercase().cmp(&title_of(b).to_lowercase()))),
            3 => {
                let size = |i: usize| {
                    detail(i).map(|d| d.file_size.max(0) as u64).or_else(|| local(i).map(|x| x.size)).unwrap_or(0)
                };
                order.sort_by(|&a, &b| direction(size(a).cmp(&size(b))));
            }
            _ => {}
        }
        Filtered { order, error: None }
    }

    /// [`ModListView::filter`], made again only when the search, the sort, the entries, the Steam details or the files
    /// on disk changed.
    pub fn filtered(&mut self, entries: &[String], details: &HashMap<u64, PublishedMod>) -> Filtered {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        entries.hash(&mut hasher);
        let key = FilterKey {
            search: self.search.clone(),
            sort: self.sort,
            descending: self.descending,
            entries: hasher.finish(),
            details: details.len(),
            scanned: self.scanned,
        };
        if let Some((cached, filtered)) = &self.cache
            && *cached == key
        {
            return filtered.clone();
        }
        let filtered = self.filter(entries, details);
        self.cache = Some((key, filtered.clone()));
        filtered
    }

    /// Looks at the files of `entries` again soon (after a download or a change of the list).
    pub fn rescan(&mut self) {
        self.rescan_wanted = true;
    }

    /// Looks at the files: new entries at once (so nothing shows as missing for a frame), the refresh every few
    /// seconds and after a download on a thread of its own (hundreds of mods on a slow disk must not stall the
    /// window).
    fn scan(&mut self, entries: &[String], workshop: &Path, ctx: &egui::Context) {
        // New entries (another list, added mods) are looked at at once; only the refresh of known ones waits.
        if self.scanned.is_none() || entries.iter().any(|e| !self.local.contains_key(e)) {
            self.local = look_at_files(entries, workshop);
            self.scanned = Some(Instant::now());
            self.rescan_wanted = false;
            self.scanning = None;
            return;
        }
        if let Some(scanning) = &self.scanning {
            match scanning.try_recv() {
                Ok(local) => {
                    self.local = local;
                    self.scanned = Some(Instant::now());
                    self.scanning = None;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => return,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => self.scanning = None,
            }
        }
        if !self.rescan_wanted && self.scanned.is_some_and(|at| at.elapsed() < RESCAN) {
            return;
        }
        self.rescan_wanted = false;
        let (entries, workshop, ctx) = (entries.to_vec(), workshop.to_path_buf(), ctx.clone());
        let (send, receive) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = send.send(look_at_files(&entries, &workshop));
            ctx.request_repaint();
        });
        self.scanning = Some(receive);
    }
}

/// Where each entry is on this PC and how big it is.
fn look_at_files(entries: &[String], workshop: &Path) -> HashMap<String, Option<Local>> {
    entries
        .iter()
        .map(|entry| {
            let local = trebuchet_data::modlist::resolve_mod_path(workshop, entry).map(PathBuf::from).map(|path| {
                let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
                Local { path, size }
            });
            (entry.clone(), local)
        })
        .collect()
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

/// Totals of a list: bytes, and the workshop mods that need a download.
pub fn totals(entries: &[String], details: &HashMap<u64, PublishedMod>, view: &ModListView) -> (u64, Vec<u64>) {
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
    (bytes, outdated)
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
    /// Downloads are allowed (`CanDownloadMods`): the update button of a row.
    pub can_download: bool,
    /// The mods Steam downloads now, with their done part (several at the same time).
    pub progress: &'a HashMap<u64, f32>,
}

/// Search, sort, direction and reset of the view (`ModListView.axaml`, top row).
pub fn toolbar(ui: &mut Ui, l: Lang, view: &mut ModListView) {
    ui.horizontal_wrapped(|ui| {
        widgets::search_field(ui, &mut view.search, l.tr("ModViewSearch"), 320.0)
            .on_hover_text(l.tr("ModViewSearchTip"));
        ui.add_space(6.0);
        let sorts = [
            (icon::LIST_NUMBERS, l.tr("ModViewLoadOrder")),
            ("", l.tr("ModViewUpdated")),
            ("", l.tr("ModViewName")),
            ("", l.tr("ModViewSize")),
        ];
        widgets::segmented(ui, "mod-sort", &sorts, &mut view.sort).on_hover_text(l.tr("ModViewSort"));
        if view.sort != 0 {
            let mut direction = usize::from(view.descending);
            let directions =
                [(icon::SORT_ASCENDING, l.tr("ModViewAscending")), (icon::SORT_DESCENDING, l.tr("ModViewDescending"))];
            widgets::segmented(ui, "mod-direction", &directions, &mut direction);
            view.descending = direction == 1;
        }
        if view.is_active() && widgets::button(ui, Kind::Ghost, Some(icon::X), l.tr("ModViewReset")).clicked() {
            view.reset();
        }
    });
}

/// The count of the list: "n Mods", or "shown / all mods" while the view is searched or sorted (`ResultCount`).
pub fn count_label(
    l: Lang,
    view: &mut ModListView,
    entries: &[String],
    details: &HashMap<u64, PublishedMod>,
) -> String {
    if view.is_active() {
        let shown = view.filtered(entries, details).order.len();
        l.tf("ModViewCount", &[&shown, &entries.len()])
    } else {
        format!("{} Mods", entries.len())
    }
}

/// The list.
pub fn show(
    ui: &mut Ui,
    l: Lang,
    entries: &mut Vec<String>,
    view: &mut ModListView,
    sources: &Sources<'_>,
) -> Option<ListAction> {
    let Sources { details, workshop, thumbs, editable, can_download, progress } = *sources;
    let p = Palette::current(ui.ctx());
    view.scan(entries, workshop, ui.ctx());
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

    let filtered = view.filtered(entries, details);
    let order = filtered.order;
    let can_drag = editable && !view.is_active();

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
                } else if let Some(error) = filtered.error {
                    (l.t("Suche ungültig", "Invalid search"), l.tr(error))
                } else {
                    (l.t("Nichts gefunden", "Nothing found"), l.tr("ModViewNoMatches"))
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
                let downloading = id.and_then(|id| progress.get(&id).copied());
                let row_data = Row {
                    index: i,
                    entry: &entry,
                    id,
                    details: d,
                    local: local.as_ref(),
                    state,
                    picture,
                    downloading,
                };
                let r = mod_row(ui, l, &row_data, row == last, (editable, can_drag, can_download));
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
    /// Steam downloads this mod now: the done part.
    downloading: Option<f32>,
}

/// `allowed`: the row can be removed, moved, updated.
fn mod_row(ui: &mut Ui, l: Lang, row: &Row<'_>, last: bool, allowed: (bool, bool, bool)) -> RowResult {
    let (editable, can_drag, can_download) = allowed;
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
            ui.dnd_drag_source(egui::Id::unique(("mod-row", index)), index, |ui| {
                ui.label(handle);
            })
            .response
            .on_hover_text(l.t("Ziehen ändert die Ladereihenfolge", "Drag to change the load order"));
        } else if editable {
            // Searched or sorted: the handle stays faint, moving waits for the load order view.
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
                    && can_download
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
            match row.downloading {
                Some(done) => {
                    pill_ui.label(
                        RichText::new(format!("{:.0} %", done * 100.0)).font(theme::semibold(12.0)).color(p.text),
                    );
                    widgets::progress(&mut pill_ui, done, p.accent, 96.0);
                }
                None => {
                    widgets::pill(&mut pill_ui, tone, status, false);
                }
            }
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

    // ModListDisplayChecks: sort, search, regex, reset; the stored order never changes.
    #[test]
    fn the_view_sorts_and_searches_without_touching_the_list() {
        let mut details = HashMap::new();
        for (id, title, updated, size) in
            [(1, "beta Walls", 300, 50), (2, "Alpha Decor", 0, 500), (3, "Gamma Building", 100, 5)]
        {
            let mut d = published(id, UgcStatus::UpToDate, 440_900);
            d.title = title.into();
            d.time_updated = updated;
            d.file_size = size;
            details.insert(id, d);
        }
        let entries: Vec<String> = ["1", "2", "3", "/mods/Local Torches.pak"].map(String::from).to_vec();
        let mut view = ModListView::default();
        view.local.insert(entries[3].clone(), Some(Local { path: "/mods/Local Torches.pak".into(), size: 70 }));
        let order = |view: &ModListView| view.filter(&entries, &details).order;
        assert!(!view.is_active());
        assert_eq!(order(&view), [0, 1, 2, 3], "load order");

        view.sort = 1;
        assert_eq!(order(&view), [2, 0, 1, 3], "updated: without a time last");
        view.descending = true;
        assert_eq!(order(&view), [0, 2, 1, 3], "descending: still last");
        view.sort = 2;
        view.descending = false;
        assert_eq!(order(&view), [1, 0, 2, 3], "name without case");
        view.sort = 3;
        view.descending = true;
        assert_eq!(order(&view), [1, 3, 0, 2], "size, local files by their size");

        view.sort = 0;
        view.descending = false;
        view.search = "build|DECOR".into();
        assert_eq!(order(&view), [1, 2], "regex without case over the title");
        view.search = "^3$".into();
        assert_eq!(order(&view), [2], "the entry (workshop ID)");
        view.search = "torch".into();
        assert_eq!(order(&view), [3], "the file path");
        assert!(view.is_active());
        view.search = "(".into();
        let filtered = view.filter(&entries, &details);
        assert!(filtered.order.is_empty() && filtered.error == Some("ModViewInvalidRegex"));
        assert_eq!(count_label(Lang::En, &mut view, &entries, &details), "0 / 4 mods");
        view.sort = 2;
        view.reset();
        assert!(!view.is_active() && view.search.is_empty() && view.sort == 0);
        assert_eq!(count_label(Lang::En, &mut view, &entries, &details), "4 Mods");
        view.search = "torch".into();
        let first = view.filtered(&entries, &details);
        assert_eq!(view.filtered(&entries, &details), first, "the same view comes from the cache");
        view.search = "first".into();
        assert_ne!(view.filtered(&entries, &details), first, "a new search is filtered again");
    }
}
