//! Share disk reads within a tick or a standalone status request. Other launcher jobs stay independent.

use super::{Files, Launcher};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use tracing::debug;
use trebuchet_data::{ProfileRef, ServerProfile};

tokio::task_local! {
    pub(super) static READS: Rc<RefCell<Reads>>;
}

#[derive(Default)]
pub(super) struct Reads {
    files: Option<Rc<Files>>,
    exists: HashMap<String, bool>,
    default_save: Option<Result<String, String>>,
    saves: HashMap<String, Result<Rc<ServerProfile>, String>>,
    lists: HashMap<String, Option<ProfileRef>>,
    contents: HashMap<ProfileRef, Rc<ModContents>>,
}

#[derive(PartialEq, Eq)]
pub(super) struct ModContents {
    pub entries: Option<Vec<String>>,
    pub ids: Vec<u64>,
}

impl Launcher {
    pub(super) fn with_reads<T>(&self, f: impl FnOnce() -> T) -> T {
        if READS.try_with(|_| ()).is_ok() { f() } else { READS.sync_scope(Rc::default(), f) }
    }

    fn reads(&self) -> Option<Rc<RefCell<Reads>>> {
        let reads = READS.try_with(Rc::clone).ok()?;
        let files = self.files();
        if !reads.borrow().files.as_ref().is_some_and(|old| Rc::ptr_eq(old, &files)) {
            reads.replace(Reads { files: Some(files), ..Default::default() });
        }
        Some(reads)
    }

    pub(super) fn save_exists(&self, name: &str) -> bool {
        let exists = || self.files().files.server.exists(name);
        let Some(reads) = self.reads() else { return exists() };
        *reads.borrow_mut().exists.entry(name.into()).or_insert_with(exists)
    }

    pub(super) fn read_save(&self, name: &str) -> Result<Rc<ServerProfile>, String> {
        let load = || self.load_server_profile(name).map_err(|e| e.to_string());
        let Some(reads) = self.reads() else { return load() };
        reads.borrow_mut().saves.entry(name.into()).or_insert_with(load).clone()
    }

    /// Automation also accepts legacy names and falls back to the default save.
    pub(super) fn tick_profile(&self, instance: i32) -> Result<Rc<ServerProfile>, String> {
        let mut name = self.instance_save_name(instance);
        if name.is_empty() {
            name = self.instance_profile_uri(instance);
        }
        if !self.save_exists(&name) {
            let default = || self.files().files.server.default_name().map_err(|e| e.to_string());
            name = match self.reads() {
                Some(reads) => reads.borrow_mut().default_save.get_or_insert_with(default).clone()?,
                None => default()?,
            };
        }
        self.read_save(&name)
    }

    pub(super) fn read_mod_list_ref(&self, instance: i32) -> Option<ProfileRef> {
        let uri = self.instance_modlist_uri(instance);
        let resolve = || {
            self.files()
                .files
                .resolve_mod_list(&uri)
                .inspect_err(|error| {
                    debug!("Could not read the mod list of instance {instance}: {error}");
                })
                .ok()
        };
        let Some(reads) = self.reads() else { return resolve() };
        reads.borrow_mut().lists.entry(uri.clone()).or_insert_with(resolve).clone()
    }

    pub(super) fn read_mod_list(&self, list: &ProfileRef) -> Rc<ModContents> {
        let load = || {
            let entries = self.files().files.mod_list_entries(list);
            let ids = entries.as_deref().map(trebuchet_data::modlist::mods_from_list).unwrap_or_default();
            Rc::new(ModContents { entries, ids })
        };
        let Some(reads) = self.reads() else { return load() };
        reads.borrow_mut().contents.entry(list.clone()).or_insert_with(load).clone()
    }
}
