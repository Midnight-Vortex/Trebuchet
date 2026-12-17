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

/// A name Windows opens as a device, with any extension (`NUL.txt` is `NUL`, `COM\u{b9}` is a port too).
fn is_device_name(stem: &str) -> bool {
    let upper = stem.to_ascii_uppercase();
    let port = |prefix: &str| {
        upper.strip_prefix(prefix).is_some_and(|n| {
            matches!(n, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "\u{b9}" | "\u{b2}" | "\u{b3}")
        })
    };
    matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$") || port("COM") || port("LPT")
}

/// One file or folder name of the source is safe on every system: not empty, `.` or `..`; no drive (`C:`), stream
/// (`a:b`), separator or control character; no Windows device name; no trailing space or dot (Windows drops them).
fn safe_segment(segment: &str) -> bool {
    if matches!(segment, "" | "." | "..") || segment.ends_with([' ', '.']) {
        return false;
    }
    if segment.chars().any(|c| matches!(c, ':' | '\\' | '/') || c.is_control()) {
        return false;
    }
    !is_device_name(segment.split('.').next().unwrap_or_default().trim_end())
}

/// A file name or path of the source (`/`-separated) is safe: relative, and every name in it is [`safe_segment`].
fn safe(rel: &str) -> Result<()> {
    if rel.split('/').all(safe_segment) { Ok(()) } else { Err(MigrateError::UnsafePath(rel.to_owned())) }
}

/// `dest` lies below `root` and every name between them is safe: a file of an item never lands outside its folder
/// (`Path::join` with a drive or a root would replace the folder).
fn check_inside(root: &Path, dest: &Path) -> Result<()> {
    let ok = dest.strip_prefix(root).is_ok_and(|rest| {
        !rest.as_os_str().is_empty()
            && rest
                .components()
                .all(|c| matches!(c, Component::Normal(name) if name.to_str().is_some_and(safe_segment)))
    });
    if ok { Ok(()) } else { Err(MigrateError::UnsafePath(dest.display().to_string())) }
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
                names.push(entry.name().map_err(|e| MigrateError::Zip(e.to_string()))?.into_owned());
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
                // A name that is fine on another system (a `:` on Linux) is left out rather than refused.
                if safe(&rel).is_err() {
                    tracing::warn!("Not importing {}: the name is not safe on Windows", path.display());
                    continue;
                }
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
        let root = item_root(locations, &kind);
        for f in &files {
            check_inside(&root, &file_target(&kind, &target, &f.rel))?;
        }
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

/// The folder every file of an item stays in.
fn item_root(locations: &Locations, kind: &ItemKind) -> PathBuf {
    let folder = locations.edition_folder(kind.edition());
    match kind {
        ItemKind::ClientProfile(..) => folder.join(FOLDER_CLIENT_PROFILES),
        ItemKind::ServerProfile(..) => folder.join(FOLDER_SERVER_PROFILES),
        ItemKind::ModList(..) => folder.join(FOLDER_MODLIST_PROFILES),
        ItemKind::SyncList(..) => folder.join(FOLDER_SYNC_PROFILES),
        ItemKind::BotSecret(_) => locations.app_config.clone(),
        settings => target_of(locations, settings).parent().map(Path::to_path_buf).unwrap_or_default(),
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
        let (backup, file) = create_backup_file(&locations.app_config, stamp)?;
        if let Err(e) = write_backup(file, &backup, &replaced) {
            let _ = fs::remove_file(&backup);
            return Err(e);
        }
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
            check_inside(&item_root(locations, &kind), &dest)?;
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

/// A new, empty backup file `migration-backup-<stamp>.zip` (`-<stamp>-2.zip`, … when that exists): an earlier
/// backup is never overwritten.
fn create_backup_file(dir: &Path, stamp: u64) -> Result<(PathBuf, File)> {
    for n in 1..=1000u32 {
        let name =
            if n == 1 { format!("migration-backup-{stamp}.zip") } else { format!("migration-backup-{stamp}-{n}.zip") };
        let path = dir.join(name);
        match fs::OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => return Ok((path, file)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(MigrateError::Io(path, e)),
        }
    }
    let path = dir.join(format!("migration-backup-{stamp}.zip"));
    Err(MigrateError::Io(path, std::io::Error::new(std::io::ErrorKind::AlreadyExists, "no free backup name")))
}

/// The current files of the items that get replaced, into `file` (at `path`), on the disk before anything is
/// replaced.
fn write_backup(file: File, path: &Path, items: &[&PlannedItem]) -> Result<()> {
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
    let file = zip.finish().map_err(|e| MigrateError::Zip(e.to_string()))?;
    file.sync_all().map_err(MigrateError::io(path))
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
        let mut archive = zip::ZipArchive::new(File::open(&backup).unwrap()).unwrap();
        let mut found = false;
        for i in 0..archive.len() {
            found |= archive.by_index(i).unwrap().name().unwrap().ends_with("Modlists/Main.json");
        }
        assert!(found, "the replaced list is in the backup");

        // A second import in the same second writes a second backup next to the first.
        fs::write(&list, r#"{"Modlist":["998"]}"#).unwrap();
        let plan = plan_import(&pc2, ImportSource::Archive(zip)).unwrap();
        let again = apply_import(&pc2, &plan, Policy::Overwrite, true, None, &mut |_, _, _| {}).unwrap();
        let second = again.backup.expect("second backup written");
        assert_ne!(second, backup);
        assert_eq!(zip::ZipArchive::new(File::open(&backup).unwrap()).unwrap().len(), archive.len());
        assert!(zip::ZipArchive::new(File::open(second).unwrap()).is_ok());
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
        assert!(safe("profiles/Enhanced/ClientProfiles/Console/Saved/my.save.db").is_ok());
        for bad in [
            "../evil",
            "/abs",
            "profiles\\..\\x",
            "",
            "a//b",
            "a/./b",
            // A drive in the middle: `Path::join` on Windows would replace the save folder with it.
            "profiles/Enhanced/ClientProfiles/C:/Windows/x.dll",
            "profiles/Enhanced/ClientProfiles/Main/C:evil",
            // An NTFS stream.
            "profiles/Enhanced/ClientProfiles/Main/game.db:hidden",
            "profiles/Enhanced/ClientProfiles/Main/sub\\x",
            // Devices, with or without an extension or trailing space.
            "profiles/Enhanced/ClientProfiles/CON/x",
            "profiles/Enhanced/Modlists/aux.json",
            "profiles/Enhanced/Modlists/Lpt1 .json",
            "profiles/Enhanced/ClientProfiles/Main/com\u{b9}.txt",
            // Windows drops trailing dots and spaces.
            "profiles/Enhanced/ClientProfiles/Main./x",
            "profiles/Enhanced/ClientProfiles/Main /x",
            "profiles/Enhanced/ClientProfiles/Main/a\0b",
        ] {
            assert!(safe(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn files_stay_below_their_item_folder() {
        let root = Path::new("data").join("Enhanced").join("ClientProfiles");
        assert!(check_inside(&root, &root.join("Main").join("game.db")).is_ok());
        assert!(check_inside(&root, &root).is_err());
        assert!(check_inside(&root, &root.join("Main").join("..").join("..").join("x")).is_err());
        assert!(check_inside(&root, Path::new("elsewhere/x")).is_err());
        // `join` with a rooted path replaces the folder.
        let rooted = Path::new("/etc/passwd");
        assert!(check_inside(&root, &root.join(rooted)).is_err());
        assert!(check_inside(&root, &root.join("Main").join("game.db:hidden")).is_err());
    }

    #[test]
    fn crafted_archive_entries_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let pc1 = sample(dir.path());
        let good = dir.path().join("good.zip");
        export(&pc1, &ExportOptions::default(), &good, &mut |_, _, _| {}).unwrap();
        let mut manifest = String::new();
        zip::ZipArchive::new(File::open(&good).unwrap())
            .unwrap()
            .by_name(MANIFEST)
            .unwrap()
            .read_to_string(&mut manifest)
            .unwrap();
        let pc2 = other_pc(dir.path());
        let crafted = [
            "profiles/Enhanced/ClientProfiles/C:/Windows/evil.dll",
            "profiles/Enhanced/ClientProfiles/Main/C:evil.dll",
            "profiles/Enhanced/ClientProfiles/Main/game.db:hidden",
            "profiles/Enhanced/ClientProfiles/Main/..\\..\\..\\evil.dll",
            "profiles/Enhanced/ServerProfiles/NUL/profile.json",
            "profiles/Enhanced/Modlists/C:evil.json",
            "profiles/Enhanced/ClientProfiles/Main./profile.json",
        ];
        for (i, name) in crafted.into_iter().enumerate() {
            let path = dir.path().join(format!("crafted-{i}.zip"));
            let mut zip = zip::ZipWriter::new(File::create(&path).unwrap());
            let options = zip::write::SimpleFileOptions::default();
            zip.start_file(MANIFEST, options).unwrap();
            zip.write_all(manifest.as_bytes()).unwrap();
            zip.start_file(name, options).unwrap();
            zip.write_all(b"evil").unwrap();
            zip.finish().unwrap();
            let result = plan_import(&pc2, ImportSource::Archive(path));
            assert!(matches!(result, Err(MigrateError::UnsafePath(_))), "{name}: {result:?}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn folder_files_with_unsafe_names_are_left_out() {
        let dir = tempfile::tempdir().unwrap();
        let pc1 = sample(dir.path());
        let bad = pc1.edition_folder(GameEdition::Enhanced).join("ClientProfiles").join("C:");
        fs::create_dir_all(&bad).unwrap();
        fs::write(bad.join("profile.json"), "{}").unwrap();
        let pc2 = other_pc(dir.path());
        let plan = plan_import(&pc2, ImportSource::Folder(pc1.default_profiles.clone())).unwrap();
        assert!(plan.items.iter().any(|i| matches!(&i.kind, ItemKind::ClientProfile(_, n) if n == "Main")));
        assert!(!plan.items.iter().any(|i| i.kind.name() == Some("C:")));
    }

    #[test]
    fn backups_never_overwrite_each_other() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("migration-backup-7.zip"), "older backup").unwrap();
        let (second, _) = create_backup_file(dir.path(), 7).unwrap();
        assert_eq!(second, dir.path().join("migration-backup-7-2.zip"));
        let (third, _) = create_backup_file(dir.path(), 7).unwrap();
        assert_eq!(third, dir.path().join("migration-backup-7-3.zip"));
        assert_eq!(fs::read_to_string(dir.path().join("migration-backup-7.zip")).unwrap(), "older backup");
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
