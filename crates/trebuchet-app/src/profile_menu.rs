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

const SAVE_DELAY: Duration = Duration::from_secs(1);

/// A file menu and the profile selected in it.
pub struct ProfileMenu<T: Profile + Clone + Send + 'static> {
    /// `None`: sample data, nothing is read or written.
    store: Option<ProfileStore<T>>,
    pub list: Vec<String>,
    pub selected: Option<String>,
    /// The selected profile, loaded.
    pub profile: Option<T>,
    /// Why the selected profile could not be loaded or saved.
    pub error: Option<String>,
    /// No profile needs to exist (sync lists); otherwise a "Default" one is made.
    allow_empty: bool,
    scanned: Instant,
    // One writer per menu. Selection cannot change until the previous write has finished.
    save_due: Option<Instant>,
    writing: Option<std::thread::JoinHandle<Result<(), String>>>,
    save_failed: bool,
    // A rename/delete flow holds the second reference until the file operation ends.
    file_action: Arc<()>,
    /// Bytes of the selected save, measured in the background.
    size: Arc<Mutex<Option<(String, u64)>>>,
}

impl<T: Profile + Clone + Send + 'static> ProfileMenu<T> {
    /// The profiles of `store`, `current` (a reference from the UI settings) selected, or the default one.
    pub fn new(store: ProfileStore<T>, current: &str, allow_empty: bool) -> Self {
        let _ = std::fs::create_dir_all(store.base_folder());
        let list = store.list();
        Self::with_list(store, list, current, allow_empty)
    }

    /// Reuse the startup scan, including for the fallback selection.
    pub fn with_list(store: ProfileStore<T>, mut list: Vec<String>, current: &str, allow_empty: bool) -> Self {
        use trebuchet_core::constants::EXAMPLE_SERVER_PROFILE_NAMES;
        use trebuchet_data::files::ProfileRef;
        use trebuchet_data::text::eq_ignore_case;
        let selected = if allow_empty {
            store.try_resolve(current).or_else(|| list.first().cloned())
        } else {
            let reference = ProfileRef::parse_uri(current).filter(|r| r.kind == T::KIND);
            let name = reference.as_ref().map_or(current, |r| r.name.as_str());
            if store.exists(name) {
                Some(name.to_string())
            } else {
                // Same exclusions as ProfileStore::default_name. Let the store create Default if needed.
                list.iter()
                    .find(|name| {
                        !T::KIND.uses_sub_folders()
                            || !EXAMPLE_SERVER_PROFILE_NAMES.iter().any(|e| eq_ignore_case(e, name))
                    })
                    .filter(|name| !name.is_empty())
                    .cloned()
                    .or_else(|| store.default_name().ok())
            }
        };
        if let Some(name) = &selected
            && !list.iter().any(|item| eq_ignore_case(item, name))
        {
            // Resolving an empty store may have created Default.
            list = store.list();
        }
        let mut menu = Self {
            list,
            store: Some(store),
            selected: None,
            profile: None,
            error: None,
            allow_empty,
            scanned: Instant::now(),
            save_due: None,
            writing: None,
            save_failed: false,
            file_action: Arc::new(()),
            size: Arc::default(),
        };
        menu.load_selection(selected);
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
            save_due: None,
            writing: None,
            save_failed: false,
            file_action: Arc::new(()),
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
        // The edits of the profile left are written first. A write that fails (its folder was moved away) is logged
        // and the choice goes on, as when every change was saved at once: a lost save must never lock the menu.
        self.flush();
        self.list = self.store.as_ref().map_or_else(|| self.list.clone(), ProfileStore::list);
        self.scanned = Instant::now();
        self.load_selection(name);
    }

    fn load_selection(&mut self, name: Option<String>) {
        self.selected = name;
        self.error = None;
        // Pending or failed writes belonged to the profile left.
        self.save_due = None;
        self.save_failed = false;
        let Some(store) = &self.store else { return };
        self.profile = match &self.selected {
            Some(name) => match store.load(name) {
                Ok(profile) => Some(profile),
                Err(e) => {
                    tracing::error!("Failed to load the profile {name}: {e}");
                    self.error = Some(e.to_string());
                    None
                }
            },
            None => None,
        };
        self.measure();
    }

    pub fn busy(&self) -> bool {
        Arc::strong_count(&self.file_action) > 1
    }

    /// Reads the list again when it is due; a selected profile that is gone gives way to the first or default one.
    pub fn rescan(&mut self) {
        if self.busy() || self.scanned.elapsed() < RESCAN {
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

    /// Defer save edits until typing stops. Lists also have writers outside this menu.
    pub fn save(&mut self) {
        let (Some(store), Some(name), Some(profile)) = (&self.store, &self.selected, &self.profile) else { return };
        if T::KIND.uses_sub_folders() {
            self.save_due = Some(Instant::now() + SAVE_DELAY);
        } else {
            self.error = store.save(name, profile).err().map(|e| {
                tracing::error!("Failed to save the profile {name}: {e}");
                e.to_string()
            });
        }
    }

    fn start_write(&mut self) {
        let (Some(store), Some(name), Some(profile)) = (&self.store, &self.selected, &self.profile) else { return };
        let (store, name, profile) = (copy_store(store), name.clone(), profile.clone());
        self.save_due = None;
        self.writing = Some(std::thread::spawn(move || {
            // An external rename or delete must not recreate the old save.
            if !store.directory(&name).is_dir() {
                return Err(format!("Missing profile directory: {name}"));
            }
            store.save(&name, &profile).map_err(|e| e.to_string())
        }));
    }

    fn finish_write(&mut self) {
        let Some(writer) = self.writing.take() else { return };
        let result = writer.join().unwrap_or_else(|_| Err("Profile writer stopped unexpectedly".into()));
        self.save_failed = result.is_err();
        self.error = result.err();
        if let Some(error) = &self.error {
            tracing::error!("Failed to save the profile {:?}: {error}", self.selected);
        }
    }

    /// Check completion without blocking the next edit. Only clone the profile when a write is due.
    pub fn poll_save(&mut self, ctx: &egui::Context, now: Instant) {
        if self.writing.as_ref().is_some_and(|writer| writer.is_finished()) {
            self.finish_write();
        }
        if let Some(due) = self.save_due {
            if now < due {
                ctx.request_repaint_after(due - now);
            } else if self.writing.is_none() {
                self.start_write();
            }
        }
        if self.writing.is_some() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
    }

    /// Wait for both the in-flight snapshot and any edits made since it was taken.
    pub fn flush(&mut self) -> bool {
        self.finish_write();
        if self.save_due.is_some() || self.save_failed {
            self.start_write();
            self.finish_write();
        }
        !self.save_failed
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

impl<T: Profile + Clone + Send + 'static> Drop for ProfileMenu<T> {
    fn drop(&mut self) {
        self.flush();
    }
}

/// Finish edits before the dashboard handles input or the window closes.
pub fn background(ctx: &egui::Context, s: &mut AppState) {
    use crate::app::PanelId;
    let server = &mut s.server_saves;
    let client = &mut s.client_saves;
    let server_dirty = server.save_due.is_some() || server.writing.is_some();
    let client_dirty = client.save_due.is_some() || client.writing.is_some();
    if !server_dirty && !client_dirty {
        return;
    }
    let leaving =
        ctx.input(|i| i.viewport().close_requested() || (i.modifiers.command && i.key_pressed(egui::Key::Num1)));
    if server_dirty && (leaving || s.panel != PanelId::ServerSaves) {
        server.flush();
    }
    if client_dirty && (leaving || s.panel != PanelId::GameSaves) {
        client.flush();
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
pub fn show<T: Profile + Clone + Send + 'static>(ui: &mut Ui, l: Lang, menu: &ProfileMenu<T>) -> Option<MenuAction> {
    let p = Palette::current(ui.ctx());
    if menu.busy() {
        ui.disable();
    }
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
pub fn act<T: Profile + Clone + Send + 'static>(s: &AppState, menu: &ProfileMenu<T>, action: MenuAction) {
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
    let guard = matches!(action, MenuAction::Rename | MenuAction::Delete).then(|| menu.file_action.clone());
    s.spawn(move |dialogs, events| async move {
        let _guard = guard;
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

#[cfg(test)]
mod tests {
    use super::*;
    use trebuchet_data::ServerProfile;

    #[test]
    fn startup_reuses_the_list_but_includes_a_new_default() {
        let dir = tempfile::tempdir().unwrap();
        let store = ProfileStore::<ServerProfile>::new(dir.path());
        let example = trebuchet_core::constants::EXAMPLE_SERVER_PROFILE_NAMES[0];
        store.create(example).unwrap();
        let menu = ProfileMenu::new(store.clone(), "", false);
        assert_eq!(menu.selected.as_deref(), Some("Default"));
        assert!(menu.list.iter().any(|name| name == "Default"));
        let first = store.list();
        store.create("Added later").unwrap();
        let menu = ProfileMenu::with_list(store, first.clone(), "missing", false);
        assert_eq!(menu.list, first);
        assert_eq!(menu.selected.as_deref(), Some("Default"));
    }

    #[test]
    fn saves_coalesce_and_selection_waits_for_the_latest_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        let store = ProfileStore::<ServerProfile>::new(dir.path());
        let original = store.create("A").unwrap();
        store.create("B").unwrap();
        let mut menu = ProfileMenu::new(store.clone(), "A", false);
        let ctx = egui::Context::default();
        for name in ["one", "two"] {
            menu.profile.as_mut().unwrap().server_name = name.into();
            menu.save();
        }
        let due = menu.save_due.unwrap();
        menu.poll_save(&ctx, due - Duration::from_millis(1));
        assert!(menu.writing.is_none());
        assert_eq!(store.load("A").unwrap(), original);
        menu.poll_save(&ctx, due);
        assert!(menu.writing.is_some());
        menu.profile.as_mut().unwrap().server_name = "three".into();
        menu.save();
        menu.select(Some("B".into()));
        assert_eq!(store.load("A").unwrap().server_name, "three");
        assert_eq!(menu.profile.as_ref(), Some(&original));
        menu.profile.as_mut().unwrap().server_name = "last".into();
        menu.save();
        drop(menu);
        assert_eq!(store.load("B").unwrap().server_name, "last");
    }

    #[test]
    fn dashboard_flushes_pending_server_and_client_edits_before_input() {
        use crate::app::{Options, PanelId};
        use trebuchet_data::ClientProfile;
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let ctx = egui::Context::default();
        let mut s = AppState::new(&Options { demo: true, ..Default::default() }, ctx.clone(), rt.handle().clone());
        let dir = tempfile::tempdir().unwrap();
        let servers = ProfileStore::<ServerProfile>::new(dir.path().join("servers"));
        let clients = ProfileStore::<ClientProfile>::new(dir.path().join("clients"));
        s.server_saves = ProfileMenu::new(servers.clone(), "", false);
        s.client_saves = ProfileMenu::new(clients.clone(), "", false);
        s.panel = PanelId::ServerSaves;
        s.server_saves.profile.as_mut().unwrap().server_name = "edited".into();
        s.server_saves.save();
        background(&ctx, &mut s);
        assert!(s.server_saves.save_due.is_some());
        s.client_saves.profile.as_mut().unwrap().log_filters = vec!["client".into()];
        s.client_saves.save();
        s.panel = PanelId::Dashboard;
        background(&ctx, &mut s);
        assert_eq!(servers.load("Default").unwrap().server_name, "edited");
        assert_eq!(clients.load("Default").unwrap().log_filters, ["client"]);
    }

    #[test]
    fn a_save_moved_away_never_locks_the_choice_of_another() {
        let dir = tempfile::tempdir().unwrap();
        let store = ProfileStore::<ServerProfile>::new(dir.path());
        store.create("A").unwrap();
        store.create("C").unwrap();
        let mut menu = ProfileMenu::new(store.clone(), "A", false);
        menu.profile.as_mut().unwrap().server_name = "edited".into();
        menu.save();
        store.rename("A", "B").unwrap();
        menu.select(Some("C".into()));
        assert_eq!(menu.selected.as_deref(), Some("C"));
        assert!(menu.profile.is_some() && menu.error.is_none());
        assert!(!store.directory("A").exists(), "the moved save is not made again");
        assert!(menu.flush(), "nothing of the profile left is pending");
    }

    #[test]
    fn failed_write_is_reported_and_does_not_recreate_a_moved_save() {
        let dir = tempfile::tempdir().unwrap();
        let store = ProfileStore::<ServerProfile>::new(dir.path());
        store.create("A").unwrap();
        let mut menu = ProfileMenu::new(store.clone(), "A", false);
        menu.save();
        store.rename("A", "B").unwrap();
        assert!(!menu.flush());
        assert!(menu.error.is_some());
        assert!(!store.directory("A").exists());
        store.rename("B", "A").unwrap();
        assert!(menu.flush());
        assert!(menu.error.is_none());
    }
}
