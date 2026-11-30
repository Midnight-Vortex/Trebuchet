//! The file menu of a profile kind (port of `FileMenuViewModel` and `ProfileReferences`): the list of game saves,
//! server saves, mod lists or sync lists, the selected one loaded, and create, import, export, duplicate, rename,
//! delete and open its folder. The list is read again every few seconds (the original watched the folder).
//!
//! The actions that ask run as flows; they report the profile to select as [`AppEvent::ProfileSelect`], and a rename
//! changes the references in the settings ([`trebuchet_data::Config::replace_reference`]). A profile used by a server
//! instance cannot be deleted.

use crate::app::{AppEvent, AppState};
use crate::i18n::{Lang, LangExt};
use crate::theme::Palette;
use crate::widgets::{self, Kind, icon_button};
use egui::{Align, Layout, Ui};
use egui_phosphor::regular as icon;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use trebuchet_data::Config;
use trebuchet_data::files::{NameError, Profile, ProfileKind, ProfileStore, validate_profile_name};

/// How often the list is read again.
const RESCAN: Duration = Duration::from_secs(3);

/// A file menu and the profile selected in it.
pub struct ProfileMenu<T: Profile> {
    /// `None`: sample data, nothing is read or written.
    store: Option<ProfileStore<T>>,
    pub list: Vec<String>,
    pub selected: Option<String>,
    /// The selected profile, loaded.
    pub profile: Option<T>,
    /// Why the selected profile could not be loaded.
    pub error: Option<String>,
    /// No profile needs to exist (sync lists); otherwise a "Default" one is made.
    allow_empty: bool,
    scanned: Instant,
    /// Bytes of the selected save, measured in the background.
    size: Arc<Mutex<Option<(String, u64)>>>,
}

impl<T: Profile + Send + 'static> ProfileMenu<T> {
    /// The profiles of `store`, `current` (a reference from the UI settings) selected, or the default one.
    pub fn new(store: ProfileStore<T>, current: &str, allow_empty: bool) -> Self {
        let _ = std::fs::create_dir_all(store.base_folder());
        let mut menu = Self {
            list: store.list(),
            store: Some(store),
            selected: None,
            profile: None,
            error: None,
            allow_empty,
            scanned: Instant::now(),
            size: Arc::default(),
        };
        let selected = menu.store.as_ref().and_then(|store| {
            if allow_empty {
                store.try_resolve(current).or_else(|| menu.list.first().cloned())
            } else {
                store.resolve_reference(current).ok()
            }
        });
        menu.select(selected);
        menu
    }

    /// Sample profiles (`--demo`).
    pub fn sample(names: &[&str]) -> Self {
        let list: Vec<String> = names.iter().map(|x| x.to_string()).collect();
        Self {
            selected: list.first().cloned(),
            profile: Some(T::default()),
            list,
            store: None,
            error: None,
            allow_empty: false,
            scanned: Instant::now(),
            size: Arc::new(Mutex::new(names.first().map(|x| (x.to_string(), 1_800_000_000)))),
        }
    }

    /// The reference of the selected profile (`trebuchet://…`), as the settings keep it.
    pub fn selected_uri(&self) -> Option<String> {
        let store = self.store.as_ref()?;
        self.selected.as_deref().map(|name| store.reference(name).uri())
    }

    /// Selects `name` and loads it.
    pub fn select(&mut self, name: Option<String>) {
        self.list = self.store.as_ref().map_or_else(|| self.list.clone(), ProfileStore::list);
        self.scanned = Instant::now();
        self.selected = name;
        self.error = None;
        let Some(store) = &self.store else { return };
        self.profile = match &self.selected {
            Some(name) => {
                let _ = store.repair_missing_profile_file(name);
                match store.load(name) {
                    Ok(profile) => Some(profile),
                    Err(e) => {
                        tracing::error!("Failed to load the profile {name}: {e}");
                        self.error = Some(e.to_string());
                        None
                    }
                }
            }
            None => None,
        };
        self.measure();
    }

    /// Reads the list again when it is due; a selected profile that is gone gives way to the first or default one.
    pub fn rescan(&mut self) {
        if self.scanned.elapsed() < RESCAN {
            return;
        }
        self.scanned = Instant::now();
        let Some(store) = &self.store else { return };
        self.list = store.list();
        let gone = self.selected.as_ref().is_some_and(|x| !self.list.contains(x));
        if gone || (self.selected.is_none() && !self.allow_empty) {
            let next = self.next_after_delete();
            self.select(next);
        }
    }

    fn next_after_delete(&self) -> Option<String> {
        let store = self.store.as_ref()?;
        let first = store.list().into_iter().next();
        if first.is_some() || self.allow_empty { first } else { store.default_name().ok() }
    }

    /// Saves the selected profile (the original saves after every change of a field).
    pub fn save(&mut self) {
        let (Some(store), Some(name), Some(profile)) = (&self.store, &self.selected, &self.profile) else { return };
        if let Err(e) = store.save(name, profile) {
            tracing::error!("Failed to save the profile {name}: {e}");
            self.error = Some(e.to_string());
        }
    }

    /// Changes the profile `name` and saves it: the selected one in place, another one on disk (a flow that ended
    /// after the user chose another profile still changes the one it was started for).
    pub fn update_named(&mut self, name: &str, change: impl FnOnce(&mut T) -> bool) {
        if self.selected.as_deref() == Some(name) {
            if let Some(profile) = self.profile.as_mut()
                && change(profile)
            {
                self.save();
            }
            return;
        }
        let Some(store) = &self.store else { return };
        match store.load(name) {
            Ok(mut profile) => {
                if change(&mut profile)
                    && let Err(e) = store.save(name, &profile)
                {
                    tracing::error!("Failed to save the profile {name}: {e}");
                }
            }
            Err(e) => tracing::warn!("The profile {name} is gone, nothing changed: {e}"),
        }
    }

    /// Bytes of the selected save, when known.
    pub fn size(&self) -> Option<u64> {
        let size = self.size.lock().ok()?;
        size.as_ref().filter(|(name, _)| Some(name) == self.selected.as_ref()).map(|(_, bytes)| *bytes)
    }

    fn measure(&self) {
        let (Some(store), Some(name)) = (&self.store, &self.selected) else { return };
        if !T::KIND.uses_sub_folders() {
            return;
        }
        let (store, name, size) = (copy_store(store), name.clone(), self.size.clone());
        std::thread::spawn(move || {
            let bytes = store.size(&name);
            if let Ok(mut size) = size.lock() {
                *size = Some((name, bytes));
            }
        });
    }
}

/// Another handle on the same profiles (the store is only a folder).
fn copy_store<T: Profile>(store: &ProfileStore<T>) -> ProfileStore<T> {
    ProfileStore::new(store.base_folder().to_path_buf())
}

/// What the user chose in the menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuAction {
    Select(String),
    Create,
    Import,
    Export,
    Duplicate,
    Rename,
    Delete,
    OpenFolder,
}

/// The menu: the profile list, then the actions (`FileMenuView`). Lists can be exported, saves cannot (as in the
/// original, their folders hold the game databases).
pub fn show<T: Profile + Send + 'static>(ui: &mut Ui, l: Lang, menu: &ProfileMenu<T>) -> Option<MenuAction> {
    let p = Palette::current(ui.ctx());
    let mut action = None;
    let has = menu.selected.is_some();
    ui.horizontal(|ui| {
        let names: Vec<&str> = menu.list.iter().map(String::as_str).collect();
        let mut index = menu.selected.as_ref().and_then(|x| menu.list.iter().position(|y| y == x)).unwrap_or(0);
        let before = index;
        if names.is_empty() {
            ui.label(egui::RichText::new(l.t("Noch keine Einträge", "Nothing here yet")).color(p.text_faint));
        } else {
            crate::panels::dashboard::combo(ui, ("file-menu", T::KIND.folder_name()), &names, &mut index, 260.0, true);
            if index != before
                && let Some(name) = menu.list.get(index)
            {
                action = Some(MenuAction::Select(name.clone()));
            }
        }
        if icon_button(ui, icon::PLUS, l.tr("Create")).clicked() {
            action = Some(MenuAction::Create);
        }
        if icon_button(ui, icon::FILE_ARROW_DOWN, l.tr("Import")).clicked() {
            action = Some(MenuAction::Import);
        }
        ui.add_enabled_ui(has, |ui| {
            if icon_button(ui, icon::COPY, l.tr("Duplicate")).clicked() {
                action = Some(MenuAction::Duplicate);
            }
            if icon_button(ui, icon::NOTE_PENCIL, l.tr("Rename")).clicked() {
                action = Some(MenuAction::Rename);
            }
            if !T::KIND.uses_sub_folders() && icon_button(ui, icon::FILE_ARROW_UP, l.tr("Export")).clicked() {
                action = Some(MenuAction::Export);
            }
            if icon_button(ui, icon::FOLDER_OPEN, l.tr("Open")).clicked() {
                action = Some(MenuAction::OpenFolder);
            }
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if has && widgets::button(ui, Kind::Danger, Some(icon::TRASH), l.tr("Delete")).clicked() {
                action = Some(MenuAction::Delete);
            }
        });
    });
    action
}

/// Runs `action` of `menu`: selections at once, the rest as a flow.
pub fn act<T: Profile + Send + 'static>(s: &AppState, menu: &ProfileMenu<T>, action: MenuAction) {
    let kind = T::KIND;
    let events = s.events.0.clone();
    if let MenuAction::Select(name) = action {
        let _ = events.send(AppEvent::ProfileSelect { kind, name: Some(name) });
        return;
    }
    let Some(store) = menu.store.as_ref().map(copy_store) else {
        // Sample data: the actions only show their dialogs' look in the real app.
        tracing::info!("sample data: {action:?} is not run");
        return;
    };
    if action == MenuAction::OpenFolder {
        if let Some(name) = &menu.selected {
            crate::operations::open_folder(&store.directory(name));
        }
        return;
    }
    let l = s.lang;
    let list = menu.list.clone();
    let selected = menu.selected.clone();
    let allow_empty = menu.allow_empty;
    let config = s.store.config.clone();
    s.spawn(move |dialogs, events| async move {
        let flow = Flow { l, store, list, events, kind };
        match action {
            MenuAction::Create => {
                let Some(name) = flow.ask_name(&dialogs, "").await else { return };
                tracing::info!("Create {name}");
                if let Err(e) = flow.store.create(&name) {
                    dialogs.error(l.tr("Error"), format!("Failed to create the profile ({e})")).await;
                    return;
                }
                flow.select(Some(name));
            }
            MenuAction::Import => {
                let picked = rfd::AsyncFileDialog::new()
                    .set_title(l.tr("ImportTxt"))
                    .add_filter("JSON", &["json"])
                    .pick_file()
                    .await;
                let Some(file) = picked else { return };
                let path: PathBuf = file.path().to_path_buf();
                let Some(name) = flow.ask_name(&dialogs, "").await else { return };
                tracing::info!("Importing {} into {name}", path.display());
                if let Err(e) = flow.store.import_file(&path, &name) {
                    dialogs.error(l.tr("Error"), format!("Failed to import the file ({e})")).await;
                    return;
                }
                flow.select(Some(name));
            }
            MenuAction::Export => {
                let Some(from) = selected else { return };
                let picked = rfd::AsyncFileDialog::new()
                    .set_title(l.tr("SaveFile"))
                    .set_file_name(format!("{from}.json"))
                    .add_filter("JSON", &["json"])
                    .save_file()
                    .await;
                let Some(file) = picked else { return };
                tracing::info!("Exporting {from} into {}", file.path().display());
                if let Err(e) = flow.store.export(&from, file.path()) {
                    dialogs.error(l.tr("Error"), format!("Failed to export the file ({e})")).await;
                }
            }
            MenuAction::Duplicate => {
                let Some(from) = selected else { return };
                let Some(name) = flow.ask_name(&dialogs, "").await else { return };
                tracing::info!("Duplicating {from} into {name}");
                let store = copy_store(&flow.store);
                let (a, b) = (from.clone(), name.clone());
                match tokio::task::spawn_blocking(move || store.duplicate(&a, &b).map(|_| ())).await {
                    Ok(Ok(())) => flow.select(Some(name)),
                    Ok(Err(e)) => dialogs.error(l.tr("Error"), format!("Failed to duplicate the file ({e})")).await,
                    Err(e) => dialogs.error(l.tr("Error"), format!("Failed to duplicate the file ({e})")).await,
                }
            }
            MenuAction::Rename => {
                let Some(from) = selected else { return };
                let Some(name) = flow.ask_name(&dialogs, &from).await else { return };
                tracing::info!("Renaming {from} into {name}");
                match flow.store.rename(&from, &name) {
                    Ok(_) => {
                        let (old, new) = (flow.store.reference(&from).uri(), flow.store.reference(&name).uri());
                        let edit = move |c: &mut Config| {
                            c.replace_reference(&old, &new);
                        };
                        let _ = flow.events.send(AppEvent::Config(Box::new(edit)));
                        flow.select(Some(name));
                    }
                    Err(e) => dialogs.error(l.tr("Error"), format!("Failed to rename the file ({e})")).await,
                }
            }
            MenuAction::Delete => {
                let Some(name) = selected else { return };
                let instances = config.instances_using(&flow.store.reference(&name).uri());
                if !instances.is_empty() {
                    let list: Vec<String> = instances.iter().map(ToString::to_string).collect();
                    let text = l.tf("ProfileInUseByInstances", &[&list.join(", ")]);
                    dialogs.error(l.tr("Error"), format!("Failed to delete the file ({text})")).await;
                    return;
                }
                let text = l.tf("DeletionText", &[&name]);
                if !dialogs.confirm_danger(l.tr("Deletion"), text, l.tr("Delete")).await {
                    return;
                }
                tracing::info!("Delete {name}");
                if let Err(e) = flow.store.delete(&name) {
                    dialogs.error(l.tr("Error"), format!("Failed to delete the file ({e})")).await;
                    return;
                }
                let first = flow.store.list().into_iter().next();
                let next = if first.is_some() || allow_empty { first } else { flow.store.default_name().ok() };
                flow.select(next);
            }
            MenuAction::Select(_) | MenuAction::OpenFolder => {}
        }
    });
}

struct Flow<T: Profile> {
    l: Lang,
    store: ProfileStore<T>,
    list: Vec<String>,
    events: std::sync::mpsc::Sender<AppEvent>,
    kind: ProfileKind,
}

impl<T: Profile> Flow<T> {
    /// `GetNewProfileName`: a free, valid name (`ValidateName`).
    async fn ask_name(&self, dialogs: &crate::dialogs::Dialogs, initial: &str) -> Option<String> {
        let l = self.l;
        let existing = self.list.clone();
        let messages = [l.tr("ErrorNameEmpty"), l.tr("ErrorNameAlreadyTaken"), l.tr("ErrorNameInvalidCharacters")];
        let validate = Box::new(move |name: &str| {
            validate_profile_name(name, &existing).map_err(|e| {
                match e {
                    NameError::Empty => messages[0],
                    NameError::Taken => messages[1],
                    NameError::InvalidCharacters => messages[2],
                }
                .to_string()
            })
        });
        let name = dialogs.input(l.tr("Create"), "", initial, "", validate).await?;
        Some(name.trim().to_string())
    }

    fn select(&self, name: Option<String>) {
        let _ = self.events.send(AppEvent::ProfileSelect { kind: self.kind, name });
    }
}
