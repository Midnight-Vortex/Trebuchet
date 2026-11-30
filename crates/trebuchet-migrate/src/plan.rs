//! Import: an export (ZIP file) or a folder from another PC into the places of this PC.
//!
//! [`plan_import`] reads the source and says for every item (a settings file, a save, a mod list) whether it is new,
//! the same as here, or different. [`apply_import`] then writes it with the chosen [`Policy`]; everything it
//! replaces goes into a backup ZIP first. Nothing is ever deleted: a save imported "settings only" keeps the game
//! databases that are here.

use crate::archive::{MANIFEST, Manifest, skipped};
use crate::locations::{BOT_SECRET_EXTENSIONS, bot_base_name, ui_settings_name};
use crate::{Locations, MigrateError, Progress, Result};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use trebuchet_core::GameEdition;
use trebuchet_core::constants::{
    FOLDER_CLIENT_PROFILES, FOLDER_MODLIST_PROFILES, FOLDER_SERVER_PROFILES, FOLDER_SYNC_PROFILES,
};

/// Where an import comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImportSource {
    /// A ZIP file written by [`crate::export`].
    Archive(PathBuf),
    /// A folder: an unpacked export, a copied `Documents\totchinuko\trebuchet` (with `Live`, `Enhanced`, …), a
    /// copied `%APPDATA%\totchinuko\trebuchet` (with `settings.*.json`), or one folder holding both.
    Folder(PathBuf),
}

/// What an item is.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ItemKind {
    Settings(u8),
    UiSettings(u8),
    BotSettings(u8),
    BotSecret(u8),
    ClientProfile(u8, String),
    ServerProfile(u8, String),
    ModList(u8, String),
    SyncList(u8, String),
}

impl ItemKind {
    pub fn edition(&self) -> GameEdition {
        let code = match self {
            ItemKind::Settings(e)
            | ItemKind::UiSettings(e)
            | ItemKind::BotSettings(e)
            | ItemKind::BotSecret(e)
            | ItemKind::ClientProfile(e, _)
            | ItemKind::ServerProfile(e, _)
            | ItemKind::ModList(e, _)
            | ItemKind::SyncList(e, _) => *e,
        };
        GameEdition::ALL.into_iter().find(|ed| *ed as u8 == code).unwrap_or_default()
    }

    /// The name of a save or list; `None` for settings.
    pub fn name(&self) -> Option<&str> {
        match self {
            ItemKind::ClientProfile(_, n)
            | ItemKind::ServerProfile(_, n)
            | ItemKind::ModList(_, n)
            | ItemKind::SyncList(_, n) => Some(n),
            _ => None,
        }
    }

    fn renamable(&self) -> bool {
        self.name().is_some()
    }
}

/// How an item compares with what is here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Conflict {
    New,
    /// Every file of it is here with the same content.
    Same,
    /// Something of it is here and differs.
    Differs,
}

/// What to do with items that are already here and differ.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Policy {
    /// Replace them (a backup is written first).
    Overwrite,
    /// Leave them and import only what is new.
    Keep,
    /// Import saves and lists under a new name ("Name (2)"); settings are kept.
    Copy,
}

/// One file of an item: its name in the source and where it goes, relative to the item root.
#[derive(Debug, Clone, PartialEq, Eq)]
struct FileRef {
    source: SourceFile,
    /// Path below the item folder (profiles) or the file name (single files).
    rel: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum SourceFile {
    Zip(String),
    Disk(PathBuf),
}

/// An item of the import.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedItem {
    pub kind: ItemKind,
    pub conflict: Conflict,
    /// Where it goes on this PC (a folder for saves, a file otherwise).
    pub target: PathBuf,
    files: Vec<FileRef>,
}

impl PlannedItem {
    pub fn file_count(&self) -> usize {
        self.files.len()
    }
}

/// The preview of an import.
#[derive(Debug, Clone)]
pub struct ImportPlan {
    pub source: ImportSource,
    /// The manifest of an export; `None` for a plain folder.
    pub manifest: Option<Manifest>,
    pub items: Vec<PlannedItem>,
}

impl ImportPlan {
    pub fn count(&self, conflict: Conflict) -> usize {
        self.items.iter().filter(|i| i.conflict == conflict).count()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImportSummary {
    pub imported: usize,
    pub renamed: usize,
    pub skipped: usize,
    pub files: usize,
    /// The backup of what was replaced, when something was.
    pub backup: Option<PathBuf>,
}

/// A file name or path of the source is safe: relative, no `..`, no drive or root.
fn safe(rel: &str) -> Result<()> {
    let path = Path::new(rel);
    let ok = !rel.is_empty() && !rel.contains('\\') && path.components().all(|c| matches!(c, Component::Normal(_)));
    if ok { Ok(()) } else { Err(MigrateError::UnsafePath(rel.to_owned())) }
}

fn edition_of_folder(name: &str) -> Option<GameEdition> {
    GameEdition::ALL.into_iter().find(|e| e.version_folder().eq_ignore_ascii_case(name))
}

/// Sorts a file of the source (relative to the layout root, `/`-separated) into an item.
fn classify(rel: &str, source: SourceFile, items: &mut BTreeMap<ItemKind, Vec<FileRef>>) {
    let parts: Vec<&str> = rel.split('/').collect();
    match parts.as_slice() {
        ["appdata", name] => {
            for edition in GameEdition::ALL {
                let e = edition as u8;
                let kind = if *name == edition.config_file_name() {
                    Some(ItemKind::Settings(e))
                } else if *name == ui_settings_name(edition) {
                    Some(ItemKind::UiSettings(e))
                } else if *name == format!("{}.json", bot_base_name(edition)) {
                    Some(ItemKind::BotSettings(e))
                } else if BOT_SECRET_EXTENSIONS.iter().any(|ext| *name == format!("{}{ext}", bot_base_name(edition))) {
                    // The token, webhooks and stores of a bot go together, each file to its own name.
                    Some(ItemKind::BotSecret(e))
                } else {
                    None
                };
                if let Some(kind) = kind {
                    items.entry(kind).or_default().push(FileRef { source, rel: (*name).to_owned() });
                    return;
                }
            }
        }
        ["profiles", version, kind, name, rest @ ..] => {
            let Some(edition) = edition_of_folder(version) else { return };
            let e = edition as u8;
            let item = match (*kind, rest) {
                (FOLDER_CLIENT_PROFILES, [_, ..]) => ItemKind::ClientProfile(e, (*name).to_owned()),
                (FOLDER_SERVER_PROFILES, [_, ..]) => ItemKind::ServerProfile(e, (*name).to_owned()),
                (FOLDER_MODLIST_PROFILES, []) if name.ends_with(".json") => {
                    ItemKind::ModList(e, name.trim_end_matches(".json").to_owned())
                }
                (FOLDER_SYNC_PROFILES, []) if name.ends_with(".json") => {
                    ItemKind::SyncList(e, name.trim_end_matches(".json").to_owned())
                }
                _ => return,
            };
            // Leftovers are never imported.
            if rest.iter().enumerate().any(|(i, part)| skipped(part, i + 1 < rest.len())) {
                return;
            }
            let rel = if rest.is_empty() { (*name).to_owned() } else { rest.join("/") };
            items.entry(item).or_default().push(FileRef { source, rel });
        }
        _ => {}
    }
}

/// Reads the source and compares every item with this PC.
pub fn plan_import(locations: &Locations, source: ImportSource) -> Result<ImportPlan> {
    let mut items: BTreeMap<ItemKind, Vec<FileRef>> = BTreeMap::new();
    let mut manifest = None;
    match &source {
        ImportSource::Archive(path) => {
            let file = File::open(path).map_err(MigrateError::io(path))?;
            let mut zip = zip::ZipArchive::new(file).map_err(|e| MigrateError::Zip(e.to_string()))?;
            let mut names = Vec::new();
            for i in 0..zip.len() {
                let entry = zip.by_index(i).map_err(|e| MigrateError::Zip(e.to_string()))?;
                if entry.is_dir() {
                    continue;
                }
                names.push(entry.name().to_owned());
            }
            if !names.iter().any(|n| n == MANIFEST) {
                return Err(MigrateError::NotAnExport(path.display().to_string()));
            }
            let m: Manifest =
                serde_json::from_reader(zip.by_name(MANIFEST).map_err(|e| MigrateError::Zip(e.to_string()))?)
                    .map_err(|e| MigrateError::NotAnExport(e.to_string()))?;
            manifest = Some(m);
            for name in names.into_iter().filter(|n| n != MANIFEST) {
                safe(&name)?;
                classify(&name, SourceFile::Zip(name.clone()), &mut items);
            }
        }
        ImportSource::Folder(root) => {
            for (rel, path) in folder_files(root)? {
                classify(&rel, SourceFile::Disk(path), &mut items);
            }
            if let Ok(text) = fs::read_to_string(root.join(MANIFEST)) {
                manifest = serde_json::from_str(&text).ok();
            }
        }
    }

    let mut planned = Vec::new();
    for (kind, files) in items {
        let target = target_of(locations, &kind);
        let conflict = compare(&source, &kind, &target, &files)?;
        planned.push(PlannedItem { kind, conflict, target, files });
    }
    Ok(ImportPlan { source, manifest, items: planned })
}

/// Files of a folder source, named as in an export (`appdata/…`, `profiles/…`), whatever layout the folder has.
fn folder_files(root: &Path) -> Result<Vec<(String, PathBuf)>> {
    let mut out = Vec::new();
    // An unpacked export.
    if root.join("appdata").is_dir() || root.join("profiles").is_dir() {
        collect_tree(&root.join("appdata"), "appdata", &mut out);
        collect_tree(&root.join("profiles"), "profiles", &mut out);
        return Ok(out);
    }
    // A copied AppData folder: settings files in the root.
    let has_settings = GameEdition::ALL.iter().any(|e| root.join(e.config_file_name()).is_file());
    if has_settings {
        for entry in fs::read_dir(root).map_err(MigrateError::io(root))?.flatten() {
            if entry.path().is_file()
                && let Ok(name) = entry.file_name().into_string()
            {
                out.push((format!("appdata/{name}"), entry.path()));
            }
        }
    }
    // A copied profiles root: edition folders in the root.
    for edition in GameEdition::ALL {
        let dir = root.join(edition.version_folder());
        if dir.is_dir() {
            collect_tree(&dir, &format!("profiles/{}", edition.version_folder()), &mut out);
        }
    }
    Ok(out)
}

fn collect_tree(dir: &Path, prefix: &str, out: &mut Vec<(String, PathBuf)>) {
    let Ok(read) = fs::read_dir(dir) else { return };
    for entry in read.flatten() {
        let Ok(meta) = fs::symlink_metadata(entry.path()) else { continue };
        let Ok(name) = entry.file_name().into_string() else { continue };
        if meta.file_type().is_symlink() {
            continue;
        }
        let rel = format!("{prefix}/{name}");
        if meta.is_dir() {
            collect_tree(&entry.path(), &rel, out);
        } else if meta.is_file() {
            out.push((rel, entry.path()));
        }
    }
}

fn target_of(locations: &Locations, kind: &ItemKind) -> PathBuf {
    let edition = kind.edition();
    let folder = locations.edition_folder(edition);
    match kind {
        ItemKind::Settings(_) => locations.settings_file(edition),
        ItemKind::UiSettings(_) => locations.ui_settings_file(edition),
        ItemKind::BotSettings(_) => locations.bot_settings_file(edition),
        ItemKind::BotSecret(_) => locations.app_config.clone(),
        ItemKind::ClientProfile(_, n) => folder.join(FOLDER_CLIENT_PROFILES).join(n),
        ItemKind::ServerProfile(_, n) => folder.join(FOLDER_SERVER_PROFILES).join(n),
        ItemKind::ModList(_, n) => folder.join(FOLDER_MODLIST_PROFILES).join(format!("{n}.json")),
        ItemKind::SyncList(_, n) => folder.join(FOLDER_SYNC_PROFILES).join(format!("{n}.json")),
    }
}

/// Where one file of an item goes.
fn file_target(kind: &ItemKind, target: &Path, rel: &str) -> PathBuf {
    match kind {
        ItemKind::ClientProfile(..) | ItemKind::ServerProfile(..) => target.join(rel),
        ItemKind::BotSecret(_) => target.join(rel),
        _ => target.to_path_buf(),
    }
}

fn read_source(source: &ImportSource, file: &SourceFile) -> Result<Vec<u8>> {
    match (source, file) {
        (ImportSource::Archive(path), SourceFile::Zip(name)) => {
            let f = File::open(path).map_err(MigrateError::io(path))?;
            let mut zip = zip::ZipArchive::new(f).map_err(|e| MigrateError::Zip(e.to_string()))?;
            let mut entry = zip.by_name(name).map_err(|e| MigrateError::Zip(e.to_string()))?;
            let mut buf = Vec::with_capacity(entry.size() as usize);
            entry.read_to_end(&mut buf).map_err(MigrateError::io(path))?;
            Ok(buf)
        }
        (_, SourceFile::Disk(path)) => fs::read(path).map_err(MigrateError::io(path)),
        (ImportSource::Folder(root), SourceFile::Zip(name)) => {
            Err(MigrateError::NotAnExport(format!("{}: {name}", root.display())))
        }
    }
}

fn compare(source: &ImportSource, kind: &ItemKind, target: &Path, files: &[FileRef]) -> Result<Conflict> {
    let mut any_here = false;
    let mut all_same = true;
    for f in files {
        let dest = file_target(kind, target, &f.rel);
        match fs::read(&dest) {
            Ok(here) => {
                any_here = true;
                if here != read_source(source, &f.source)? {
                    all_same = false;
                }
            }
            Err(_) => all_same = false,
        }
    }
    // A save folder that exists counts as there, even when the import only brings its profile.json.
    if matches!(kind, ItemKind::ClientProfile(..) | ItemKind::ServerProfile(..)) && target.is_dir() {
        any_here = true;
    }
    Ok(match (any_here, all_same) {
        (false, _) => Conflict::New,
        (true, true) => Conflict::Same,
        (true, false) => Conflict::Differs,
    })
}

/// Paths in the settings that belong to a PC: kept from this PC when the imported settings replace them.
const LOCAL_PATH_KEYS: [&str; 5] =
    ["ClientPath", "DataDirectory", "ProfileDirectory", "ProfileDirectoryCleanup", "InstallPath"];

/// The imported settings with the paths of this PC (`keep_local_paths`).
fn merge_settings(imported: &[u8], local: Option<&[u8]>) -> Vec<u8> {
    let Some(local) = local else { return imported.to_vec() };
    let strip = |b: &[u8]| String::from_utf8_lossy(b).trim_start_matches('\u{feff}').to_owned();
    let (Ok(mut new), Ok(here)) = (
        serde_json::from_str::<serde_json::Value>(&strip(imported)),
        serde_json::from_str::<serde_json::Value>(&strip(local)),
    ) else {
        return imported.to_vec();
    };
    if let (Some(new_obj), Some(here_obj)) = (new.as_object_mut(), here.as_object()) {
        for key in LOCAL_PATH_KEYS {
            match here_obj.get(key) {
                Some(value) => {
                    new_obj.insert(key.to_owned(), value.clone());
                }
                None => {
                    new_obj.remove(key);
                }
            }
        }
    }
    serde_json::to_vec_pretty(&new).unwrap_or_else(|_| imported.to_vec())
}

/// "Name (2)", "Name (3)" … that does not exist yet (as the profile menus suggest names).
fn free_name(kind: &ItemKind, locations: &Locations) -> ItemKind {
    let base = kind.name().unwrap_or_default().to_owned();
    for n in 2.. {
        let name = format!("{base} ({n})");
        let candidate = match kind {
            ItemKind::ClientProfile(e, _) => ItemKind::ClientProfile(*e, name),
            ItemKind::ServerProfile(e, _) => ItemKind::ServerProfile(*e, name),
            ItemKind::ModList(e, _) => ItemKind::ModList(*e, name),
            ItemKind::SyncList(e, _) => ItemKind::SyncList(*e, name),
            other => return other.clone(),
        };
        if !target_of(locations, &candidate).exists() {
            return candidate;
        }
    }
    unreachable!("an unused name always exists")
}

/// Writes the plan. `keep_local_paths` keeps the folders of this PC (game, data, saves) in imported settings.
pub fn apply_import(
    locations: &Locations,
    plan: &ImportPlan,
    policy: Policy,
    keep_local_paths: bool,
    cancel: Option<Arc<AtomicBool>>,
    progress: Progress<'_>,
) -> Result<ImportSummary> {
    let mut summary = ImportSummary::default();
    let total: usize = plan.items.iter().map(|i| i.files.len()).sum();
    let mut done = 0usize;

    // 1. Back up everything that will be replaced.
    let replaced: Vec<&PlannedItem> =
        plan.items.iter().filter(|i| i.conflict == Conflict::Differs && policy == Policy::Overwrite).collect();
    if !replaced.is_empty() {
        let stamp =
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or_default();
        fs::create_dir_all(&locations.app_config).map_err(MigrateError::io(&locations.app_config))?;
        let backup = locations.app_config.join(format!("migration-backup-{stamp}.zip"));
        write_backup(&backup, &replaced)?;
        summary.backup = Some(backup);
    }

    // 2. Write.
    for item in &plan.items {
        if cancel.as_deref().is_some_and(|c| c.load(Ordering::Relaxed)) {
            return Err(MigrateError::Cancelled);
        }
        let (kind, target) = match (item.conflict, policy) {
            (Conflict::Same, _) => {
                summary.skipped += 1;
                done += item.files.len();
                continue;
            }
            (Conflict::Differs, Policy::Keep) => {
                summary.skipped += 1;
                done += item.files.len();
                continue;
            }
            (Conflict::Differs, Policy::Copy) if item.kind.renamable() => {
                let kind = free_name(&item.kind, locations);
                let target = target_of(locations, &kind);
                summary.renamed += 1;
                (kind, target)
            }
            (Conflict::Differs, Policy::Copy) => {
                // Settings have no second name: they stay as they are.
                summary.skipped += 1;
                done += item.files.len();
                continue;
            }
            _ => (item.kind.clone(), item.target.clone()),
        };
        for f in &item.files {
            progress(done, total, &f.rel);
            let dest = file_target(&kind, &target, &f.rel);
            let mut bytes = read_source(&plan.source, &f.source)?;
            if keep_local_paths && matches!(kind, ItemKind::Settings(_)) {
                let local = fs::read(&dest).ok();
                bytes = merge_settings(&bytes, local.as_deref());
            }
            write_file(&dest, &bytes)?;
            summary.files += 1;
            done += 1;
        }
        summary.imported += 1;
    }
    progress(total, total, "");
    Ok(summary)
}

/// Temp file and rename, so a failed write never leaves half a file.
fn write_file(dest: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(dir) = dest.parent() {
        fs::create_dir_all(dir).map_err(MigrateError::io(dir))?;
    }
    let mut tmp_name = dest.as_os_str().to_owned();
    tmp_name.push(".tmp");
    let tmp = PathBuf::from(tmp_name);
    {
        let mut f = File::create(&tmp).map_err(MigrateError::io(&tmp))?;
        f.write_all(bytes).map_err(MigrateError::io(&tmp))?;
        f.sync_all().map_err(MigrateError::io(&tmp))?;
    }
    fs::rename(&tmp, dest).map_err(MigrateError::io(dest))
}

/// The current files of the items that get replaced.
fn write_backup(path: &Path, items: &[&PlannedItem]) -> Result<()> {
    let file = File::create(path).map_err(MigrateError::io(path))?;
    let mut zip = zip::ZipWriter::new(file);
    let options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    let mut seen = std::collections::HashSet::new();
    for item in items {
        for f in &item.files {
            let dest = file_target(&item.kind, &item.target, &f.rel);
            if !dest.is_file() || !seen.insert(dest.clone()) {
                continue;
            }
            let name = backup_name(&dest);
            zip.start_file(name, options).map_err(|e| MigrateError::Zip(e.to_string()))?;
            let bytes = fs::read(&dest).map_err(MigrateError::io(&dest))?;
            zip.write_all(&bytes).map_err(MigrateError::io(path))?;
        }
    }
    zip.finish().map_err(|e| MigrateError::Zip(e.to_string()))?;
    Ok(())
}

/// The full path as a name inside the backup (drive letter and separators made safe).
fn backup_name(path: &Path) -> String {
    path.components()
        .filter_map(|c| match c {
            Component::Normal(s) => Some(s.to_string_lossy().into_owned()),
            Component::Prefix(p) => Some(p.as_os_str().to_string_lossy().replace(':', "")),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ExportOptions, export};

    fn sample(root: &Path) -> Locations {
        crate::archive::tests_support::sample(root)
    }

    fn other_pc(root: &Path) -> Locations {
        let l = Locations { app_config: root.join("pc2-appdata"), default_profiles: root.join("pc2-documents") };
        fs::create_dir_all(&l.app_config).unwrap();
        l
    }

    #[test]
    fn export_then_import_on_another_pc() {
        let dir = tempfile::tempdir().unwrap();
        let pc1 = sample(dir.path());
        let zip = dir.path().join("move.zip");
        export(&pc1, &ExportOptions { saves: true, ..Default::default() }, &zip, &mut |_, _, _| {}).unwrap();

        let pc2 = other_pc(dir.path());
        let plan = plan_import(&pc2, ImportSource::Archive(zip)).unwrap();
        assert_eq!(plan.count(Conflict::New), plan.items.len());
        assert!(plan.manifest.as_ref().unwrap().includes_saves);
        let summary = apply_import(&pc2, &plan, Policy::Overwrite, true, None, &mut |_, _, _| {}).unwrap();
        assert!(summary.backup.is_none(), "nothing was replaced");
        let save = pc2.edition_folder(GameEdition::Enhanced).join("ClientProfiles/Main");
        assert_eq!(fs::read(save.join("game.db")).unwrap().len(), 4096);
        assert!(!save.join("ExtractedMods").exists());
        assert!(pc2.edition_folder(GameEdition::Enhanced).join("Modlists/Main.json").is_file());
        assert!(pc2.settings_file(GameEdition::Enhanced).is_file());

        // A second import finds everything the same.
        let again = plan_import(&pc2, ImportSource::Archive(dir.path().join("move.zip"))).unwrap();
        assert_eq!(again.count(Conflict::Same), again.items.len());
    }

    #[test]
    fn policies_for_differing_items() {
        let dir = tempfile::tempdir().unwrap();
        let pc1 = sample(dir.path());
        let zip = dir.path().join("move.zip");
        export(&pc1, &ExportOptions::default(), &zip, &mut |_, _, _| {}).unwrap();
        let pc2 = other_pc(dir.path());
        let list = pc2.edition_folder(GameEdition::Enhanced).join("Modlists/Main.json");
        fs::create_dir_all(list.parent().unwrap()).unwrap();
        fs::write(&list, r#"{"Modlist":["999"]}"#).unwrap();

        let plan = plan_import(&pc2, ImportSource::Archive(zip.clone())).unwrap();
        let item = plan.items.iter().find(|i| matches!(&i.kind, ItemKind::ModList(_, n) if n == "Main")).unwrap();
        assert_eq!(item.conflict, Conflict::Differs);

        let s = apply_import(&pc2, &plan, Policy::Keep, true, None, &mut |_, _, _| {}).unwrap();
        assert_eq!(fs::read_to_string(&list).unwrap(), r#"{"Modlist":["999"]}"#);
        assert!(s.skipped >= 1);

        let s = apply_import(&pc2, &plan, Policy::Copy, true, None, &mut |_, _, _| {}).unwrap();
        assert_eq!(s.renamed, 1);
        assert!(list.with_file_name("Main (2).json").is_file());

        let s = apply_import(&pc2, &plan, Policy::Overwrite, true, None, &mut |_, _, _| {}).unwrap();
        assert!(fs::read_to_string(&list).unwrap().contains("123"));
        let backup = s.backup.expect("backup written");
        let mut zip = zip::ZipArchive::new(File::open(backup).unwrap()).unwrap();
        let mut found = false;
        for i in 0..zip.len() {
            found |= zip.by_index(i).unwrap().name().ends_with("Modlists/Main.json");
        }
        assert!(found, "the replaced list is in the backup");
    }

    #[test]
    fn imported_settings_keep_the_paths_of_this_pc() {
        let merged = merge_settings(
            br#"{"ClientPath":"C:\\Old","ServerInstanceCount":3,"DataDirectory":"E:\\Data"}"#,
            Some(br#"{"ClientPath":"D:\\Conan","ServerInstanceCount":1}"#),
        );
        let v: serde_json::Value = serde_json::from_slice(&merged).unwrap();
        assert_eq!(v["ClientPath"], "D:\\Conan");
        assert_eq!(v["ServerInstanceCount"], 3);
        assert!(v.get("DataDirectory").is_none(), "a path this PC does not have is not taken");
    }

    #[test]
    fn folder_sources() {
        let dir = tempfile::tempdir().unwrap();
        let pc1 = sample(dir.path());
        let pc2 = other_pc(dir.path());
        // A copied Documents folder and a copied AppData folder.
        let plan = plan_import(&pc2, ImportSource::Folder(pc1.default_profiles.clone())).unwrap();
        assert!(plan.items.iter().any(|i| matches!(i.kind, ItemKind::ServerProfile(_, _))));
        let plan = plan_import(&pc2, ImportSource::Folder(pc1.app_config.clone())).unwrap();
        assert!(plan.items.iter().any(|i| matches!(i.kind, ItemKind::Settings(_))));
        assert!(plan.items.iter().any(|i| matches!(i.kind, ItemKind::BotSecret(_))));
    }

    #[test]
    fn unsafe_names_are_refused() {
        assert!(safe("profiles/Live/Modlists/a.json").is_ok());
        assert!(safe("../evil").is_err());
        assert!(safe("/abs").is_err());
        assert!(safe("profiles\\..\\x").is_err());
        assert!(safe("").is_err());
    }

    #[test]
    fn zip_without_manifest_is_not_an_export() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("x.zip");
        let mut zip = zip::ZipWriter::new(File::create(&path).unwrap());
        zip.start_file("hello.txt", zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(b"hi").unwrap();
        zip.finish().unwrap();
        let pc = other_pc(dir.path());
        assert!(matches!(plan_import(&pc, ImportSource::Archive(path)), Err(MigrateError::NotAnExport(_))));
    }
}
