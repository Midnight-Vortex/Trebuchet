//! The files of Trebuchet: folder layout, profile stores and the references between settings and profiles (port of
//! `TrebuchetLib/Services/AppFiles.cs`, `AppFilesEx.cs`, `App*Files.cs`, the paths of `AppSetup.cs` and the
//! `*Ref.cs` classes).

pub mod names;
pub mod paths;
pub mod refs;
pub mod store;

pub use names::{NameError, free_profile_name, validate_client_save_name, validate_profile_name};
pub use paths::{
    AppPaths, app_config_dir, config_path, default_data_root, default_profile_root, is_directory_valid_for_data,
};
pub use refs::{
    ProfileKind, ProfileRef, connection_uri, parse_client_connection_ref, parse_connection_ref, parse_mod_list_ref,
};
pub use store::{Profile, ProfileError, ProfileStore};

use crate::client_profile::{ClientConnection, ClientProfile};
use crate::json::JsonFileError;
use crate::modlist::{ModListProfile, mods_from_list};
use crate::server_profile::ServerProfile;
use crate::sync::SyncProfile;
use std::io;
use std::path::Path;

/// The four profile stores of an edition (port of `AppFiles`).
#[derive(Debug, Clone)]
pub struct AppFiles {
    /// Client saves.
    pub client: ProfileStore<ClientProfile>,
    /// Server saves.
    pub server: ProfileStore<ServerProfile>,
    /// Mod lists.
    pub mods: ProfileStore<ModListProfile>,
    /// Sync lists.
    pub sync: ProfileStore<SyncProfile>,
}

impl AppFiles {
    /// The stores of the edition of `paths`.
    pub fn new(paths: &AppPaths) -> Self {
        AppFiles {
            client: ProfileStore::for_paths(paths),
            server: ProfileStore::for_paths(paths),
            mods: ProfileStore::for_paths(paths),
            sync: ProfileStore::for_paths(paths),
        }
    }

    /// Port of `AppFiles.SetupFolders` without the junction: creates the server instance folder, the four profile
    /// folders, the workshop folder and `EmptyGame`. Linking `GameSaved` to `EmptyGame` is left to `trebuchet-os`.
    pub fn setup_folders(&self, paths: &AppPaths) -> io::Result<()> {
        for folder in [
            paths.server_instance_path(),
            self.client.base_folder().to_path_buf(),
            self.server.base_folder().to_path_buf(),
            self.mods.base_folder().to_path_buf(),
            self.sync.base_folder().to_path_buf(),
            paths.workshop_folder(),
            paths.empty_junction(),
        ] {
            std::fs::create_dir_all(folder)?;
        }
        Ok(())
    }

    /// Whether the profile exists in its store (`Exists`, with the repair of save folders).
    pub fn exists(&self, reference: &ProfileRef) -> bool {
        match reference.kind {
            ProfileKind::Client => self.client.exists(&reference.name),
            ProfileKind::Server => self.server.exists(&reference.name),
            ProfileKind::ModList => self.mods.exists(&reference.name),
            ProfileKind::Sync => self.sync.exists(&reference.name),
        }
    }

    /// Port of `AppFilesEx.ResolveModListSelection`: a sync list that was deleted falls back to the first sync list,
    /// else to the default mod list (a stale selection must not recreate it); a missing mod list falls back to the
    /// default mod list; no reference gives the default mod list.
    pub fn resolve_mod_list_selection(&self, reference: Option<&ProfileRef>) -> Result<ProfileRef, JsonFileError> {
        match reference {
            Some(r) if r.kind == ProfileKind::Sync => {
                if self.sync.exists(&r.name) {
                    return Ok(r.clone());
                }
                match self.sync.list().into_iter().next() {
                    Some(first) => Ok(ProfileRef::new(ProfileKind::Sync, first)),
                    None => Ok(ProfileRef::new(ProfileKind::ModList, self.mods.default_name()?)),
                }
            }
            Some(r) if r.kind == ProfileKind::ModList => {
                Ok(ProfileRef::new(ProfileKind::ModList, self.mods.resolve(&r.name)?))
            }
            _ => Ok(ProfileRef::new(ProfileKind::ModList, self.mods.default_name()?)),
        }
    }

    /// Port of `AppFilesEx.ResolveModList`: the mod list of a stored selection (`trebuchet://mods/...`,
    /// `trebuchet://sync/...`, a legacy plain mod list name, or empty).
    pub fn resolve_mod_list(&self, selection: &str) -> Result<ProfileRef, JsonFileError> {
        match parse_mod_list_ref(selection) {
            Some(reference) => self.resolve_mod_list_selection(Some(&reference)),
            None => Ok(ProfileRef::new(ProfileKind::ModList, self.mods.resolve_reference(selection)?)),
        }
    }

    /// Port of `AppFilesEx.ResolveClientConnectionSource`: a `trebuchet://sync/...` or `trebuchet://clients/...`
    /// reference as it is, anything else resolved as a client save.
    pub fn resolve_client_connection_source(&self, selection: &str) -> Result<ProfileRef, JsonFileError> {
        match parse_connection_ref(selection) {
            Some(reference) => Ok(reference),
            None => Ok(ProfileRef::new(ProfileKind::Client, self.client.resolve_reference(selection)?)),
        }
    }

    /// Port of `TryGetModList` of mod list and sync list references: the entries when the list exists and loads.
    pub fn mod_list_entries(&self, reference: &ProfileRef) -> Option<Vec<String>> {
        match reference.kind {
            ProfileKind::ModList => self.mods.try_load(&reference.name).map(|p| p.modlist),
            ProfileKind::Sync => self.sync.try_load(&reference.name).map(|p| p.modlist),
            _ => None,
        }
    }

    /// Port of `AppFilesEx.GetModsFromList`: the workshop IDs of a mod list or sync list.
    pub fn mods_from_list(&self, reference: &ProfileRef) -> Vec<u64> {
        self.mod_list_entries(reference).map(|entries| mods_from_list(&entries)).unwrap_or_default()
    }

    /// The workshop IDs of every mod list and sync list, each once, in the order of the lists ("Update all mods").
    pub fn mods_of_every_list(&self) -> Vec<u64> {
        let lists = self.mods.list().into_iter().map(|name| self.mods.reference(&name));
        let syncs = self.sync.list().into_iter().map(|name| self.sync.reference(&name));
        let mut seen = std::collections::HashSet::new();
        lists.chain(syncs).flat_map(|list| self.mods_from_list(&list)).filter(|id| seen.insert(*id)).collect()
    }

    /// Port of `GetConnections` of client save and sync list references.
    pub fn connections(&self, reference: &ProfileRef) -> Result<Vec<ClientConnection>, JsonFileError> {
        Ok(match reference.kind {
            ProfileKind::Client => self.client.load(&reference.name)?.client_connections,
            ProfileKind::Sync => self.sync.load(&reference.name)?.client_connections,
            _ => Vec::new(),
        })
    }

    /// Port of `TryGetConnection`: the connection with this name (case sensitive).
    pub fn connection(&self, reference: &ProfileRef, name: &str) -> Option<ClientConnection> {
        self.connections(reference).ok()?.into_iter().find(|c| c.name == name)
    }
}

/// The profile lock rule of `Launcher.IsClientProfileLocked`/`IsServerProfileLocked` as a pure function: a save is in
/// use when the `Saved` junction of the running game (or of a running server instance) points at its folder. Empty
/// targets (a `Saved` folder that is no junction of Trebuchet) are ignored; full paths are compared exactly.
pub fn is_profile_locked<I, S>(profile_folder: &Path, junction_targets: I) -> bool
where
    I: IntoIterator<Item = S>,
    S: AsRef<Path>,
{
    let Ok(profile) = std::path::absolute(profile_folder) else { return false };
    junction_targets.into_iter().any(|target| {
        let target = target.as_ref();
        !target.as_os_str().is_empty() && std::path::absolute(target).is_ok_and(|full| full == profile)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use trebuchet_core::GameEdition;

    fn files(root: &Path) -> (AppPaths, AppFiles) {
        let paths = AppPaths::new(GameEdition::Enhanced, "", "", root.join("docs"), root.join("data"));
        let files = AppFiles::new(&paths);
        (paths, files)
    }

    #[test]
    fn setup_creates_the_layout() {
        let dir = tempfile::tempdir().unwrap();
        let (paths, files) = files(dir.path());
        files.setup_folders(&paths).unwrap();
        for folder in ["ClientProfiles", "ServerProfiles", "Modlists", "Sync"] {
            assert!(dir.path().join("docs").join("Enhanced").join(folder).is_dir(), "{folder}");
        }
        assert!(dir.path().join("data").join("Enhanced").join("ServerInstances").is_dir());
        assert!(dir.path().join("data").join("Workshop").is_dir());
        assert!(dir.path().join("data").join("EmptyGame").is_dir());
    }

    #[test]
    fn mod_list_selection_fallbacks() {
        let dir = tempfile::tempdir().unwrap();
        let (_, files) = files(dir.path());
        files
            .mods
            .save("Alpha", &ModListProfile { modlist: vec!["1".into(), r"x\2\m.pak".into(), "y".into()] })
            .unwrap();
        let alpha = ProfileRef::new(ProfileKind::ModList, "Alpha");

        assert_eq!(files.resolve_mod_list("trebuchet://mods/Alpha").unwrap(), alpha);
        assert_eq!(files.resolve_mod_list("Alpha").unwrap(), alpha, "legacy plain name");
        assert_eq!(files.resolve_mod_list("").unwrap(), alpha, "the first mod list is the default");
        assert_eq!(files.resolve_mod_list("trebuchet://mods/Gone").unwrap(), alpha);
        assert_eq!(
            files.resolve_mod_list("trebuchet://sync/Gone").unwrap(),
            alpha,
            "no sync list: the default mod list"
        );
        assert!(files.sync.list().is_empty(), "a deleted sync list is not recreated");

        files.sync.save("Second", &SyncProfile { modlist: vec!["7".into()], ..Default::default() }).unwrap();
        files.sync.save("First", &SyncProfile::default()).unwrap();
        let first = ProfileRef::new(ProfileKind::Sync, "First");
        assert_eq!(files.resolve_mod_list("trebuchet://sync/Gone").unwrap(), first);
        let second = ProfileRef::new(ProfileKind::Sync, "Second");
        assert_eq!(files.resolve_mod_list(&second.uri()).unwrap(), second);
        assert_eq!(files.mods_from_list(&second), [7]);
        assert_eq!(files.mods_from_list(&alpha), [1, 2]);
        assert_eq!(files.mod_list_entries(&ProfileRef::new(ProfileKind::ModList, "Gone")), None);
        assert_eq!(files.resolve_mod_list_selection(None).unwrap(), alpha);

        // "Update all mods": every mod list and sync list, each mod once.
        files.mods.save("Beta", &ModListProfile { modlist: vec!["7".into(), "1".into(), "9".into()] }).unwrap();
        assert_eq!(files.mods_of_every_list(), [1, 2, 7, 9]);
    }

    #[test]
    fn connection_sources() {
        let dir = tempfile::tempdir().unwrap();
        let (_, files) = files(dir.path());
        let connection =
            ClientConnection { name: "Home".into(), ip_address: "1.2.3.4".into(), port: 7777, password: String::new() };
        files
            .client
            .save("Me", &ClientProfile { client_connections: vec![connection.clone()], ..Default::default() })
            .unwrap();
        let me = files.resolve_client_connection_source("trebuchet://clients/Me").unwrap();
        assert_eq!(me, ProfileRef::new(ProfileKind::Client, "Me"));
        assert_eq!(files.connection(&me, "Home"), Some(connection));
        assert_eq!(files.connection(&me, "home"), None);
        assert_eq!(files.resolve_client_connection_source("Me").unwrap(), me);
        assert_eq!(files.resolve_client_connection_source("").unwrap(), me);
        assert_eq!(
            files.resolve_client_connection_source("trebuchet://sync/S").unwrap(),
            ProfileRef::new(ProfileKind::Sync, "S")
        );
    }

    #[test]
    fn profile_lock() {
        let folder = PathBuf::from("saves").join("A");
        assert!(is_profile_locked(&folder, [PathBuf::from("saves").join("A")]));
        assert!(!is_profile_locked(&folder, [PathBuf::new(), PathBuf::from("saves").join("B")]));
        assert!(!is_profile_locked(&folder, Vec::<PathBuf>::new()));
    }
}
