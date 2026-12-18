//! Profiles of one kind in their folder: list, load, create, delete, rename, duplicate, import, export and the default
//! profile (port of `Services/AppFilesEx.cs` with `JsonFile`/`ProfileFile` file operations).
//!
//! The C# handlers also keep a cache of loaded profiles; here that is left to the caller, every call works on the
//! files.

use super::paths::AppPaths;
use super::refs::{ProfileKind, ProfileRef};
use crate::client_profile::ClientProfile;
use crate::json::{JsonDocument, JsonFileError, delete_side_files, import_file, load_file, read_text, save_file};
use crate::modlist::ModListProfile;
use crate::server_profile::ServerProfile;
use crate::sync::SyncProfile;
use std::fs;
use std::io;
use std::marker::PhantomData;
use std::path::{Path, PathBuf};
use trebuchet_core::constants::{
    EXAMPLE_SERVER_PROFILE_NAMES, FILE_GAME_LOG, FILE_PROFILE_CONFIG, FOLDER_GAME_SAVE_LOG,
};

/// A profile document and its kind (`ProfileFile<T>` with its file handler).
pub trait Profile: JsonDocument {
    /// The kind of the profile.
    const KIND: ProfileKind;
}

impl Profile for ClientProfile {
    const KIND: ProfileKind = ProfileKind::Client;
}

impl Profile for ServerProfile {
    const KIND: ProfileKind = ProfileKind::Server;
}

impl Profile for ModListProfile {
    const KIND: ProfileKind = ProfileKind::ModList;
}

impl Profile for SyncProfile {
    const KIND: ProfileKind = ProfileKind::Sync;
}

/// Errors of the profile operations.
#[derive(Debug, thiserror::Error)]
pub enum ProfileError {
    /// Loading or saving the profile file failed.
    #[error(transparent)]
    Json(#[from] JsonFileError),
    /// A file operation failed.
    #[error("{path}: {source}")]
    Io {
        /// The file or folder.
        path: PathBuf,
        /// The error of the file system.
        source: io::Error,
    },
    /// The target of a rename or duplicate exists (`Destination profile exists`).
    #[error("Destination profile exists")]
    DestinationExists,
    /// The source of a rename or duplicate does not exist (`Source profile does not exists`).
    #[error("Source profile does not exists")]
    SourceMissing,
    /// The profile to delete is not there.
    #[error("{0} not found")]
    NotFound(PathBuf),
    /// Import and export work on single-file profiles only (mod lists and sync lists).
    #[error("only mod lists and sync lists can be imported and exported")]
    Unsupported,
}

fn io_error(path: &Path) -> impl FnOnce(io::Error) -> ProfileError + '_ {
    move |source| ProfileError::Io { path: path.to_path_buf(), source }
}

/// The profiles of one kind in their folder (`IAppFileHandler<T, TRef>` with the `AppFilesEx` extensions).
#[derive(Debug, Clone)]
pub struct ProfileStore<T: Profile> {
    base_folder: PathBuf,
    _profile: PhantomData<fn() -> T>,
}

impl<T: Profile> ProfileStore<T> {
    /// The profiles in `base_folder`.
    pub fn new(base_folder: impl Into<PathBuf>) -> Self {
        ProfileStore { base_folder: base_folder.into(), _profile: PhantomData }
    }

    /// The profiles of the edition of `paths` (`GetBaseFolder` of the C# handler).
    pub fn for_paths(paths: &AppPaths) -> Self {
        Self::new(paths.profile_folder(T::KIND))
    }

    /// The kind of the profiles.
    pub fn kind(&self) -> ProfileKind {
        T::KIND
    }

    /// `GetBaseFolder`.
    pub fn base_folder(&self) -> &Path {
        &self.base_folder
    }

    /// `Ref(name)`.
    pub fn reference(&self, name: &str) -> ProfileRef {
        ProfileRef::new(T::KIND, name)
    }

    /// Port of `GetPath`: `<base>/<name>/profile.json` for saves, `<base>/<name>.json` for lists.
    pub fn path(&self, name: &str) -> PathBuf {
        if T::KIND.uses_sub_folders() {
            self.base_folder.join(name).join(FILE_PROFILE_CONFIG)
        } else {
            self.base_folder.join(format!("{name}.json"))
        }
    }

    /// Port of `GetDirectory`: the folder of the profile file (the save folder for client and server saves).
    pub fn directory(&self, name: &str) -> PathBuf {
        self.path(name).parent().map(Path::to_path_buf).unwrap_or_else(|| self.base_folder.clone())
    }

    /// Port of `GetGameLogs`: `<base>/<name>/Logs/ConanSandbox.log` of a save; `None` for lists.
    pub fn game_log(&self, name: &str) -> Option<PathBuf> {
        T::KIND.uses_sub_folders().then(|| self.base_folder.join(name).join(FOLDER_GAME_SAVE_LOG).join(FILE_GAME_LOG))
    }

    /// Port of `GetList`: the folders (saves) or `*.json` files (lists, name without `.json`), sorted like a Windows
    /// listing. Folder names keep their dots ("Exiles 3.0"). Empty when the folder is missing.
    pub fn list(&self) -> Vec<String> {
        let mut names = list_names(&self.base_folder, T::KIND.uses_sub_folders());
        names.sort_by(|a, b| crate::text::cmp_ignore_case(a, b));
        names
    }

    /// Read every list for cleanup. Never repair files or substitute defaults for a missing file or folder.
    pub fn try_for_each_list(&self, mut visit: impl FnMut(T)) -> Result<(), ProfileError> {
        if T::KIND.uses_sub_folders() {
            return Err(ProfileError::Unsupported);
        }
        let folder = self.base_folder();
        let entries = match fs::read_dir(folder) {
            Ok(entries) => entries,
            // No folder of this kind yet (no sync list was ever made): no lists. Only when the profile folder around
            // it is there, though: an unreachable drive must not make every mod look unused.
            Err(e) if e.kind() == io::ErrorKind::NotFound && folder.parent().is_some_and(|parent| parent.is_dir()) => {
                return Ok(());
            }
            Err(e) => return Err(io_error(folder)(e)),
        };
        for entry in entries {
            let entry = entry.map_err(io_error(folder))?;
            if list_stem(&entry.file_name().to_string_lossy()).is_none() {
                continue;
            }
            let path = entry.path();
            if fs::metadata(&path).map_err(io_error(&path))?.is_dir() {
                continue;
            }
            let text = read_text(&path).map_err(io_error(&path))?;
            // Serde also accepts positional arrays for structs, including [] as an empty list.
            if !text.trim_start().starts_with('{') {
                return Err(ProfileError::Io { path, source: io::ErrorKind::InvalidData.into() });
            }
            let profile =
                crate::json::from_json_str(&text).map_err(|source| JsonFileError::Mismatch { path, source })?;
            visit(profile);
        }
        Ok(())
    }

    /// Port of `ProfileFile.RepairMissingProfileFile`: a save folder without `profile.json` gets a default one. Does
    /// nothing for lists, existing files, missing folders and an empty name (C# wrote `profile.json` into the base
    /// folder itself for an empty selection).
    pub fn repair_missing_profile_file(&self, name: &str) -> Result<(), JsonFileError> {
        if !T::KIND.uses_sub_folders() || name.is_empty() {
            return Ok(());
        }
        let path = self.path(name);
        if path.exists() || !self.directory(name).is_dir() {
            return Ok(());
        }
        save_file(&path, &T::default())
    }

    /// Port of `Exists`: the profile file exists (a save folder without file is repaired first; a failing repair is
    /// logged and the save counts as missing, where C# threw).
    pub fn exists(&self, name: &str) -> bool {
        if let Err(error) = self.repair_missing_profile_file(name) {
            tracing::warn!(%error, "Failed to repair broken profile {name}");
        }
        self.path(name).is_file()
    }

    /// Port of `Get` without the cache: repairs a save folder without file, then loads the file (a missing file gives
    /// the defaults, a damaged one is repaired, see [`load_file`]).
    pub fn load(&self, name: &str) -> Result<T, JsonFileError> {
        self.repair_missing_profile_file(name)?;
        load_file(&self.path(name))
    }

    /// Port of `TryGet`: the profile when it exists and loads.
    pub fn try_load(&self, name: &str) -> Option<T> {
        if !self.exists(name) {
            return None;
        }
        self.load(name).ok()
    }

    /// Port of `SaveFile` for a profile of this store.
    pub fn save(&self, name: &str, profile: &T) -> Result<(), JsonFileError> {
        save_file(&self.path(name), profile)
    }

    /// Port of `Create` without the cache: a profile with the defaults, saved at once (over an existing file, whose
    /// last version stays as `.bak`; the menus check the name first).
    pub fn create(&self, name: &str) -> Result<T, JsonFileError> {
        let profile = T::default();
        self.save(name, &profile)?;
        Ok(profile)
    }

    /// Port of `Delete`: a save loses its whole folder; a list loses its file with `.bak` and `.tmp`. Unlike C#, which
    /// loaded the profile first, a profile that does not load (written by a newer version) can be deleted too.
    pub fn delete(&self, name: &str) -> Result<(), ProfileError> {
        if T::KIND.uses_sub_folders() {
            let folder = self.directory(name);
            if !folder.is_dir() {
                return Err(ProfileError::NotFound(folder));
            }
            fs::remove_dir_all(&folder).map_err(io_error(&folder))
        } else {
            let path = self.path(name);
            if !path.is_file() {
                return Err(ProfileError::NotFound(path));
            }
            fs::remove_file(&path).map_err(io_error(&path))?;
            delete_side_files(&path);
            Ok(())
        }
    }

    fn check_source_and_destination(&self, from: &str, to: &str) -> Result<(), ProfileError> {
        if self.exists(to) {
            return Err(ProfileError::DestinationExists);
        }
        if !self.exists(from) {
            return Err(ProfileError::SourceMissing);
        }
        Ok(())
    }

    /// Port of `Rename`: moves the save folder (`MoveFolderTo`) or the list file (`MoveFileTo`, which removes the
    /// `.bak` and `.tmp` of the old name), then loads the profile under its new name. The settings references are
    /// updated by the caller (`Config::replace_reference`).
    pub fn rename(&self, from: &str, to: &str) -> Result<T, ProfileError> {
        self.check_source_and_destination(from, to)?;
        // C# loads the profile first (`Get`): one that does not load (a newer version) is not moved.
        self.load(from)?;
        let target = self.path(to);
        if T::KIND.uses_sub_folders() {
            let source_folder = self.directory(from);
            let target_folder = self.directory(to);
            if target.exists() || target_folder.exists() {
                return Err(ProfileError::DestinationExists);
            }
            fs::rename(&source_folder, &target_folder).map_err(io_error(&source_folder))?;
        } else {
            let source = self.path(from);
            if target.exists() {
                return Err(ProfileError::DestinationExists);
            }
            fs::rename(&source, &target).map_err(io_error(&source))?;
            delete_side_files(&source);
        }
        Ok(self.load(to)?)
    }

    /// Port of `Duplicate`: copies the save folder with everything in it (`CopyFolderTo`; folder links are not
    /// followed) or the list file (`CopyFileTo`), then loads the copy.
    pub fn duplicate(&self, from: &str, to: &str) -> Result<T, ProfileError> {
        self.check_source_and_destination(from, to)?;
        self.load(from)?;
        let target = self.path(to);
        if T::KIND.uses_sub_folders() {
            let target_folder = self.directory(to);
            if target.exists() || target_folder.exists() {
                return Err(ProfileError::DestinationExists);
            }
            copy_dir_all(&self.directory(from), &target_folder)?;
        } else {
            if target.exists() {
                return Err(ProfileError::DestinationExists);
            }
            let source = self.path(from);
            fs::copy(&source, &target).map_err(io_error(&source))?;
        }
        Ok(self.load(to)?)
    }

    /// Port of `Import(json, name)`: a mod list or sync list from JSON text (an error when it is invalid or does not
    /// fit), written as the profile `name` (an existing one is replaced, its last version kept as `.bak`).
    pub fn import_json(&self, json: &str, name: &str) -> Result<T, ProfileError> {
        if T::KIND.uses_sub_folders() {
            return Err(ProfileError::Unsupported);
        }
        Ok(import_file(json, &self.path(name))?)
    }

    /// Port of `Import(FileInfo, name)`: [`ProfileStore::import_json`] with the text of a file.
    pub fn import_file(&self, file: &Path, name: &str) -> Result<T, ProfileError> {
        if T::KIND.uses_sub_folders() {
            return Err(ProfileError::Unsupported);
        }
        let json = read_text(file).map_err(io_error(file))?;
        self.import_json(&json, name)
    }

    /// Port of `Export`: copies the file of a mod list or sync list to `target` (replacing it).
    pub fn export(&self, name: &str, target: &Path) -> Result<(), ProfileError> {
        if T::KIND.uses_sub_folders() {
            return Err(ProfileError::Unsupported);
        }
        let source = self.path(name);
        fs::copy(&source, target).map(|_| ()).map_err(io_error(&source))
    }

    /// Port of `GetDefault`: the first save folder (without the example saves, compared without case) or list file
    /// in Windows order; without one "Default", whose file is created when it is missing.
    pub fn default_name(&self) -> Result<String, JsonFileError> {
        let first = self.list().into_iter().find(|name| {
            !T::KIND.uses_sub_folders()
                || !EXAMPLE_SERVER_PROFILE_NAMES.iter().any(|example| crate::text::eq_ignore_case(example, name))
        });
        if let Some(name) = first.filter(|name| !name.is_empty()) {
            return Ok(name);
        }
        let name = "Default".to_string();
        if !self.path(&name).is_file() {
            self.create(&name)?;
        }
        Ok(name)
    }

    /// Port of `Resolve(reference)`: the name when the profile exists, else [`ProfileStore::default_name`].
    pub fn resolve(&self, name: &str) -> Result<String, JsonFileError> {
        if self.exists(name) { Ok(name.to_string()) } else { self.default_name() }
    }

    /// Port of `Resolve(string)`: a stored reference (a URI of this kind, or a legacy plain name) resolved to an
    /// existing profile or the default one.
    pub fn resolve_reference(&self, data: &str) -> Result<String, JsonFileError> {
        match ProfileRef::parse_uri(data).filter(|reference| reference.kind == T::KIND) {
            Some(reference) => self.resolve(&reference.name),
            None => self.resolve(data),
        }
    }

    /// Port of `TryResolve`: the name of an existing profile a URI of this kind points to (no plain names).
    pub fn try_resolve(&self, data: &str) -> Option<String> {
        let reference = ProfileRef::parse_uri(data).filter(|reference| reference.kind == T::KIND)?;
        self.exists(&reference.name).then_some(reference.name)
    }

    /// Port of `GetSize`: bytes of a save folder (folder links are not followed); 0 for lists.
    pub fn size(&self, name: &str) -> u64 {
        if !T::KIND.uses_sub_folders() {
            return 0;
        }
        directory_size(&self.directory(name))
    }
}

/// Names of the profiles of a folder: sub folders, or `*.json` files without the extension (`.json` without case on
/// Windows, as the Windows file search).
fn list_names(folder: &Path, sub_folders: bool) -> Vec<String> {
    let Ok(entries) = fs::read_dir(folder) else { return Vec::new() };
    entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            let path = entry.path();
            if sub_folders {
                return path.is_dir().then_some(name);
            }
            let stem = list_stem(&name)?;
            path.is_file().then(|| stem.to_string())
        })
        .collect()
}

fn list_stem(name: &str) -> Option<&str> {
    let (stem, extension) = name.rsplit_once('.')?;
    let matches = if cfg!(windows) { extension.eq_ignore_ascii_case("json") } else { extension == "json" };
    (matches && !stem.is_empty()).then_some(stem)
}

/// Port of `Tools.DirectorySize`: sum of the file sizes; folder links (junctions, symbolic links) are not followed.
pub fn directory_size(folder: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(folder) else { return 0 };
    entries
        .filter_map(Result::ok)
        .map(|entry| {
            let Ok(metadata) = fs::symlink_metadata(entry.path()) else { return 0 };
            if metadata.is_dir() {
                directory_size(&entry.path())
            } else if metadata.file_type().is_symlink() {
                if entry.path().is_dir() { 0 } else { fs::metadata(entry.path()).map_or(0, |m| m.len()) }
            } else {
                metadata.len()
            }
        })
        .sum()
}

/// Copies a folder with its content (`Tools.DeepCopyAsync` without the throttling of the copy engine): folder links are
/// left out, file contents are copied. The target must not exist inside the source.
pub fn copy_dir_all(source: &Path, target: &Path) -> Result<(), ProfileError> {
    fs::create_dir_all(target).map_err(io_error(target))?;
    for entry in fs::read_dir(source).map_err(io_error(source))? {
        let entry = entry.map_err(io_error(source))?;
        let path = entry.path();
        let metadata = fs::symlink_metadata(&path).map_err(io_error(&path))?;
        let destination = target.join(entry.file_name());
        if metadata.is_dir() {
            copy_dir_all(&path, &destination)?;
        } else if metadata.file_type().is_symlink() {
            if path.is_file() {
                fs::copy(&path, &destination).map_err(io_error(&path))?;
            }
        } else {
            fs::copy(&path, &destination).map_err(io_error(&path))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json::{BACKUP_SUFFIX, TEMP_SUFFIX, side_path};

    #[test]
    fn list_handles_non_ascii_names_before_checking_the_extension() {
        let dir = tempfile::tempdir().unwrap();
        let lists = ProfileStore::<ModListProfile>::new(dir.path());
        fs::write(dir.path().join("aä.txt"), "").unwrap();
        fs::write(dir.path().join("Ä.JSON"), "{}").unwrap();
        fs::write(dir.path().join("Ö.json"), "{}").unwrap();
        if cfg!(windows) {
            assert_eq!(lists.list(), ["Ä", "Ö"]);
        } else {
            assert_eq!(lists.list(), ["Ö"]);
        }
    }

    #[test]
    fn list_files_and_default() {
        let dir = tempfile::tempdir().unwrap();
        let mods = ProfileStore::<ModListProfile>::new(dir.path().join("Modlists"));
        assert!(mods.list().is_empty());
        assert_eq!(mods.default_name().unwrap(), "Default");
        assert!(mods.path("Default").is_file(), "the default list is created");

        let lists = ProfileStore::<SyncProfile>::new(dir.path().join("Sync"));
        lists.create("b").unwrap();
        lists.create("A").unwrap();
        lists.save("b", &SyncProfile { sync_url: "x".into(), ..Default::default() }).unwrap();
        fs::write(lists.base_folder().join("notes.txt"), "").unwrap();
        assert!(side_path(&lists.path("b"), BACKUP_SUFFIX).exists());
        assert_eq!(lists.list(), ["A", "b"], "no .bak, no other files");
        assert_eq!(lists.default_name().unwrap(), "A");
        assert_eq!(lists.reference("A").uri(), "trebuchet://sync/A");
        assert_eq!(lists.game_log("A"), None);
        assert_eq!(lists.size("A"), 0);
    }

    #[test]
    fn saves_skip_examples_for_the_default_and_repair_missing_files() {
        let dir = tempfile::tempdir().unwrap();
        let servers = ProfileStore::<ServerProfile>::new(dir.path());
        fs::create_dir_all(dir.path().join("Beispiel-Alle-Optionen")).unwrap();
        fs::create_dir_all(dir.path().join("EXAMPLE-all-options")).unwrap();
        assert_eq!(servers.default_name().unwrap(), "Default", "the example save is never the default");
        fs::create_dir_all(dir.path().join("Exiles 3.0")).unwrap();
        assert_eq!(servers.list(), ["Beispiel-Alle-Optionen", "Default", "EXAMPLE-all-options", "Exiles 3.0"]);
        assert_eq!(servers.default_name().unwrap(), "Default");

        assert!(!servers.path("Exiles 3.0").exists());
        assert!(servers.exists("Exiles 3.0"), "a save folder without profile.json gets one");
        assert!(servers.path("Exiles 3.0").is_file());
        assert!(!servers.exists("Missing"));
        assert!(!dir.path().join("Missing").exists(), "no folder is made for a missing save");
        assert!(!servers.exists("") && !dir.path().join("profile.json").exists(), "an empty name is no save");
        assert_eq!(
            servers.game_log("Exiles 3.0"),
            Some(dir.path().join("Exiles 3.0").join("Logs").join("ConanSandbox.log"))
        );
        assert_eq!(servers.load("Exiles 3.0").unwrap(), ServerProfile::default());
        assert!(servers.size("Exiles 3.0") > 0);
        assert_eq!(servers.resolve("Missing").unwrap(), "Default");
        assert_eq!(servers.resolve_reference("trebuchet://servers/Exiles%203.0").unwrap(), "Exiles 3.0");
        assert_eq!(servers.resolve_reference("Exiles 3.0").unwrap(), "Exiles 3.0", "legacy plain name");
        assert_eq!(servers.resolve_reference("trebuchet://mods/Exiles%203.0").unwrap(), "Default");
        assert_eq!(servers.try_resolve("trebuchet://servers/Exiles%203.0").as_deref(), Some("Exiles 3.0"));
        assert_eq!(servers.try_resolve("Exiles 3.0"), None);
    }

    #[test]
    fn profile_menu_rules() {
        // ProfileMenuChecks: deleting the last sync list leaves the list empty and listing does not recreate
        // "Default"; menus that need a profile get a new "Default" from `default_name`.
        let dir = tempfile::tempdir().unwrap();
        let sync = ProfileStore::<SyncProfile>::new(dir.path());
        sync.save(
            "Default",
            &SyncProfile { sync_url: "https://example.invalid/mods.json".into(), ..Default::default() },
        )
        .unwrap();
        sync.delete("Default").unwrap();
        assert!(sync.list().is_empty() && !sync.exists("Default"));
        assert!(sync.list().is_empty(), "listing an empty folder creates nothing");
        assert_eq!(sync.default_name().unwrap(), "Default");
        assert_eq!(sync.load("Default").unwrap(), SyncProfile::default(), "the required default is a new profile");

        // The profile made with content (mod list from a mod mismatch) gets a free name and is saved with it.
        sync.create("Server a-b").unwrap();
        let name = crate::files::free_profile_name("Server a/b", &sync.list());
        assert_eq!(name, "Server a-b (2)");
        let mut made = sync.create(&name).unwrap();
        made.modlist = vec!["2".into(), "1".into()];
        sync.save(&name, &made).unwrap();
        let text = fs::read_to_string(sync.path(&name)).unwrap().replace([' ', '\r', '\n'], "");
        assert!(text.contains(r#"["2","1"]"#));

        // A list from a newer version (well formed, does not fit) is neither renamed nor duplicated.
        fs::write(sync.path("Newer"), r#"{"Modlist": 5}"#).unwrap();
        assert!(matches!(sync.rename("Newer", "Renamed"), Err(ProfileError::Json(JsonFileError::Mismatch { .. }))));
        assert!(sync.path("Newer").is_file() && !sync.path("Renamed").exists());
        assert!(sync.duplicate("Newer", "Copy").is_err() && !sync.path("Copy").exists());
        sync.delete("Newer").unwrap();
    }

    #[test]
    fn rename_duplicate_delete_saves() {
        let dir = tempfile::tempdir().unwrap();
        let clients = ProfileStore::<ClientProfile>::new(dir.path());
        clients.save("A", &ClientProfile { console_hotkey: "F1".into(), ..Default::default() }).unwrap();
        fs::create_dir_all(dir.path().join("A").join("SaveGames")).unwrap();
        fs::write(dir.path().join("A").join("SaveGames").join("game.db"), "data").unwrap();

        let copy = clients.duplicate("A", "B").unwrap();
        assert_eq!(copy.console_hotkey, "F1");
        assert!(dir.path().join("B").join("SaveGames").join("game.db").is_file());
        assert!(matches!(clients.duplicate("A", "B"), Err(ProfileError::DestinationExists)));
        assert!(matches!(clients.duplicate("Missing", "C"), Err(ProfileError::SourceMissing)));

        let renamed = clients.rename("B", "C").unwrap();
        assert_eq!(renamed.console_hotkey, "F1");
        assert!(!dir.path().join("B").exists() && dir.path().join("C").join("SaveGames").join("game.db").is_file());
        assert!(matches!(clients.import_json("{}", "D"), Err(ProfileError::Unsupported)));

        clients.delete("C").unwrap();
        assert!(!dir.path().join("C").exists());
        assert!(matches!(clients.delete("C"), Err(ProfileError::NotFound(_))));
    }

    #[test]
    fn rename_duplicate_delete_import_export_lists() {
        // JsonFileChecks: "Deleting a profile removes its backup".
        let dir = tempfile::tempdir().unwrap();
        let mods = ProfileStore::<ModListProfile>::new(dir.path());
        mods.save("A", &ModListProfile { modlist: vec!["1".into()] }).unwrap();
        mods.save("A", &ModListProfile { modlist: vec!["1".into(), "2".into()] }).unwrap();
        fs::write(side_path(&mods.path("A"), TEMP_SUFFIX), "{ half").unwrap();
        assert!(side_path(&mods.path("A"), BACKUP_SUFFIX).exists());

        let renamed = mods.rename("A", "B").unwrap();
        assert_eq!(renamed.modlist, ["1", "2"]);
        assert!(!side_path(&mods.path("A"), BACKUP_SUFFIX).exists(), "the old backup goes with a rename");
        assert!(!side_path(&mods.path("A"), TEMP_SUFFIX).exists());
        mods.duplicate("B", "C").unwrap();
        assert_eq!(mods.list(), ["B", "C"]);

        let export = dir.path().join("export.json");
        mods.export("C", &export).unwrap();
        let imported = mods.import_file(&export, "D").unwrap();
        assert_eq!(imported.modlist, ["1", "2"]);
        assert!(matches!(
            mods.import_json("{\"Modlist\": 5}", "E"),
            Err(ProfileError::Json(JsonFileError::Mismatch { .. }))
        ));
        assert!(matches!(mods.import_json("null", "E"), Err(ProfileError::Json(_))));
        assert!(!mods.path("E").exists());

        mods.save("D", &ModListProfile::default()).unwrap();
        assert!(side_path(&mods.path("D"), BACKUP_SUFFIX).exists());
        mods.delete("D").unwrap();
        assert!(!mods.path("D").exists() && !side_path(&mods.path("D"), BACKUP_SUFFIX).exists());
        assert!(matches!(mods.delete("D"), Err(ProfileError::NotFound(_))));
    }
}
