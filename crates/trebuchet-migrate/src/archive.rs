//! Export: the data of this PC into one ZIP file.
//!
//! ```text
//! manifest.json
//! appdata/settings.enhanced.json, settings.ui.enhanced.json, discord-bot.enhanced.json, …
//! profiles/<Live|Enhanced|EnhancedPTC>/ClientProfiles/<name>/profile.json (+ the save with "saves")
//! profiles/<…>/ServerProfiles/<name>/profile.json (+ the save with "saves")
//! profiles/<…>/Modlists/<name>.json, profiles/<…>/Sync/<name>.json
//! ```

use crate::locations::{BOT_SECRET_EXTENSIONS, bot_base_name, json_files, subfolders, ui_settings_name};
use crate::{Locations, MigrateError, Progress, Result};
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use trebuchet_core::GameEdition;
use trebuchet_core::constants::{
    FILE_PROFILE_CONFIG, FOLDER_CLIENT_PROFILES, FOLDER_EXTRACTED_MODS, FOLDER_GAME_SAVE_LOG, FOLDER_MODLIST_PROFILES,
    FOLDER_SERVER_PROFILES, FOLDER_SYNC_PROFILES,
};
use zip::write::SimpleFileOptions;

/// Version of the archive layout.
pub const FORMAT: u32 = 1;
pub(crate) const MANIFEST: &str = "manifest.json";

/// What an export contains, written as `manifest.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Manifest {
    pub format: u32,
    /// The Trebuchet that wrote it, e.g. "Trebuchet 0.10.0".
    pub app: String,
    /// Seconds since 1970 (UTC).
    pub created_unix: u64,
    pub includes_saves: bool,
    pub includes_secrets: bool,
    /// Version folders of the editions in it (`Live`, `Enhanced`, `EnhancedPTC`).
    pub editions: Vec<String>,
    pub files: usize,
}

#[derive(Debug, Clone)]
pub struct ExportOptions {
    pub editions: Vec<GameEdition>,
    /// The whole save folders (game and server databases, configs), not only their settings (`profile.json`).
    /// Never included: `ExtractedMods` (the game makes them again), `Logs`, unfinished copies, `.tmp`/`.bak`.
    pub saves: bool,
    /// The DPAPI-protected Discord token and webhooks: only usable by the same Windows user on the same PC.
    pub secrets: bool,
    /// Written into the manifest.
    pub app: String,
    pub cancel: Option<Arc<AtomicBool>>,
}

impl Default for ExportOptions {
    fn default() -> Self {
        Self {
            editions: GameEdition::ALL.to_vec(),
            saves: false,
            secrets: false,
            app: format!("Trebuchet {}", env!("CARGO_PKG_VERSION")),
            cancel: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportSummary {
    pub manifest: Manifest,
    pub bytes: u64,
}

/// One file to export: where it is and its name in the archive.
pub(crate) struct Entry {
    pub source: PathBuf,
    pub name: String,
}

/// Every file an export takes, in a stable order.
pub(crate) fn collect(locations: &Locations, options: &ExportOptions) -> Vec<Entry> {
    let mut entries = Vec::new();
    for &edition in &options.editions {
        let app_files = [
            edition.config_file_name().to_owned(),
            ui_settings_name(edition).to_owned(),
            format!("{}.json", bot_base_name(edition)),
        ];
        for name in app_files {
            let source = locations.app_config.join(&name);
            if source.is_file() {
                entries.push(Entry { source, name: format!("appdata/{name}") });
            }
        }
        if options.secrets {
            for ext in BOT_SECRET_EXTENSIONS {
                let name = format!("{}{ext}", bot_base_name(edition));
                let source = locations.app_config.join(&name);
                if source.is_file() {
                    entries.push(Entry { source, name: format!("appdata/{name}") });
                }
            }
        }

        let folder = locations.edition_folder(edition);
        let prefix = format!("profiles/{}", edition.version_folder());
        for kind in [FOLDER_CLIENT_PROFILES, FOLDER_SERVER_PROFILES] {
            for profile in subfolders(&folder.join(kind)) {
                let dir = folder.join(kind).join(&profile);
                let base = format!("{prefix}/{kind}/{profile}");
                if options.saves {
                    walk(&dir, &base, &mut entries);
                } else if dir.join(FILE_PROFILE_CONFIG).is_file() {
                    entries.push(Entry {
                        source: dir.join(FILE_PROFILE_CONFIG),
                        name: format!("{base}/{FILE_PROFILE_CONFIG}"),
                    });
                }
            }
        }
        for kind in [FOLDER_MODLIST_PROFILES, FOLDER_SYNC_PROFILES] {
            for list in json_files(&folder.join(kind)) {
                entries.push(Entry {
                    source: folder.join(kind).join(format!("{list}.json")),
                    name: format!("{prefix}/{kind}/{list}.json"),
                });
            }
        }
    }
    entries
}

/// Files of a save folder, without links (junctions are never followed), extracted mods, logs and leftovers.
fn walk(dir: &Path, base: &str, out: &mut Vec<Entry>) {
    let Ok(read) = fs::read_dir(dir) else { return };
    let mut items: Vec<_> = read.filter_map(|e| e.ok()).collect();
    items.sort_by_key(|e| e.file_name());
    for item in items {
        let Ok(meta) = fs::symlink_metadata(item.path()) else { continue };
        let Ok(name) = item.file_name().into_string() else { continue };
        if meta.file_type().is_symlink() || skipped(&name, meta.is_dir()) {
            continue;
        }
        let rel = format!("{base}/{name}");
        if meta.is_dir() {
            walk(&item.path(), &rel, out);
        } else if meta.is_file() {
            out.push(Entry { source: item.path(), name: rel });
        }
    }
}

pub(crate) fn skipped(name: &str, is_dir: bool) -> bool {
    if is_dir {
        name == FOLDER_EXTRACTED_MODS || name == FOLDER_GAME_SAVE_LOG || name.starts_with(".trebuchet-")
    } else {
        name.ends_with(".tmp") || name.ends_with(".bak") || name.contains(".corrupt-")
    }
}

/// Writes the export to `target` (a temporary file first, so a cancelled or failed export leaves nothing half).
pub fn export(
    locations: &Locations,
    options: &ExportOptions,
    target: &Path,
    progress: Progress<'_>,
) -> Result<ExportSummary> {
    let entries = collect(locations, options);
    let manifest = Manifest {
        format: FORMAT,
        app: options.app.clone(),
        created_unix: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or_default(),
        includes_saves: options.saves,
        includes_secrets: options.secrets,
        editions: options.editions.iter().map(|e| e.version_folder().to_owned()).collect(),
        files: entries.len(),
    };

    let mut tmp_name = target.as_os_str().to_owned();
    tmp_name.push(".part");
    let tmp = PathBuf::from(tmp_name);
    let result = write_archive(&tmp, &manifest, &entries, options.cancel.as_deref(), progress);
    match result {
        Ok(bytes) => {
            fs::rename(&tmp, target).map_err(MigrateError::io(target))?;
            Ok(ExportSummary { manifest, bytes })
        }
        Err(e) => {
            let _ = fs::remove_file(&tmp);
            Err(e)
        }
    }
}

fn write_archive(
    path: &Path,
    manifest: &Manifest,
    entries: &[Entry],
    cancel: Option<&AtomicBool>,
    progress: Progress<'_>,
) -> Result<u64> {
    let file = File::create(path).map_err(MigrateError::io(path))?;
    let mut zip = zip::ZipWriter::new(file);
    let options = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated).large_file(true);
    let zip_err = |e: zip::result::ZipError| MigrateError::Zip(e.to_string());

    zip.start_file(MANIFEST, options).map_err(zip_err)?;
    let json = serde_json::to_vec_pretty(manifest).expect("manifest serialises");
    zip.write_all(&json).map_err(MigrateError::io(path))?;

    let mut bytes = 0u64;
    for (i, entry) in entries.iter().enumerate() {
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            return Err(MigrateError::Cancelled);
        }
        progress(i, entries.len(), &entry.name);
        zip.start_file(entry.name.as_str(), options).map_err(zip_err)?;
        let mut source = File::open(&entry.source).map_err(MigrateError::io(&entry.source))?;
        bytes += io::copy(&mut source, &mut zip).map_err(MigrateError::io(&entry.source))?;
    }
    progress(entries.len(), entries.len(), "");
    let file = zip.finish().map_err(zip_err)?;
    file.sync_all().map_err(MigrateError::io(path))?;
    Ok(bytes)
}

/// A sample PC for the tests of this crate.
#[cfg(test)]
pub(crate) mod tests_support {
    use super::*;

    pub fn sample(root: &Path) -> Locations {
        let l = Locations { app_config: root.join("appdata"), default_profiles: root.join("documents") };
        fs::create_dir_all(&l.app_config).unwrap();
        fs::write(
            l.settings_file(GameEdition::Enhanced),
            r#"{"ClientPath":"C:\\Games\\Conan","ServerInstanceCount":2}"#,
        )
        .unwrap();
        fs::write(l.ui_settings_file(GameEdition::Enhanced), r#"{"UICulture":"de"}"#).unwrap();
        fs::write(l.app_config.join("discord-bot.enhanced.json"), "{}").unwrap();
        fs::write(l.app_config.join("discord-bot.enhanced.token"), b"\x01\x02secret").unwrap();
        let ed = l.edition_folder(GameEdition::Enhanced);
        let client = ed.join("ClientProfiles/Main");
        fs::create_dir_all(client.join("ExtractedMods")).unwrap();
        fs::create_dir_all(client.join("Logs")).unwrap();
        fs::write(client.join("profile.json"), r#"{"Log":true}"#).unwrap();
        fs::write(client.join("game.db"), vec![7u8; 4096]).unwrap();
        fs::write(client.join("ExtractedMods/big.pak"), b"x").unwrap();
        fs::write(client.join("Logs/ConanSandbox.log"), b"log").unwrap();
        let server = ed.join("ServerProfiles/PvE");
        fs::create_dir_all(&server).unwrap();
        fs::write(server.join("profile.json"), r#"{"ServerName":"PvE"}"#).unwrap();
        fs::create_dir_all(ed.join("Modlists")).unwrap();
        fs::write(ed.join("Modlists/Main.json"), r#"{"Modlist":["123"]}"#).unwrap();
        fs::write(ed.join("Modlists/Main.json.bak"), "{}").unwrap();
        l
    }
}

#[cfg(test)]
mod tests {
    use super::tests_support::sample;
    use super::*;

    #[test]
    fn settings_only_export() {
        let dir = tempfile::tempdir().unwrap();
        let l = sample(dir.path());
        let names: Vec<String> = collect(&l, &ExportOptions::default()).into_iter().map(|e| e.name).collect();
        assert_eq!(
            names,
            [
                "appdata/settings.enhanced.json",
                "appdata/settings.ui.enhanced.json",
                "appdata/discord-bot.enhanced.json",
                "profiles/Enhanced/ClientProfiles/Main/profile.json",
                "profiles/Enhanced/ServerProfiles/PvE/profile.json",
                "profiles/Enhanced/Modlists/Main.json",
            ]
        );
    }

    #[test]
    fn saves_without_extracted_mods_and_logs_and_secrets_on_request() {
        let dir = tempfile::tempdir().unwrap();
        let l = sample(dir.path());
        let options = ExportOptions { saves: true, secrets: true, ..Default::default() };
        let names: Vec<String> = collect(&l, &options).into_iter().map(|e| e.name).collect();
        assert!(names.contains(&"profiles/Enhanced/ClientProfiles/Main/game.db".to_owned()));
        assert!(names.contains(&"appdata/discord-bot.enhanced.token".to_owned()));
        assert!(!names.iter().any(|n| n.contains("ExtractedMods") || n.contains("/Logs/") || n.ends_with(".bak")));
    }

    #[test]
    fn export_writes_a_zip_with_manifest() {
        let dir = tempfile::tempdir().unwrap();
        let l = sample(dir.path());
        let target = dir.path().join("export.zip");
        let mut calls = 0;
        let summary =
            export(&l, &ExportOptions { saves: true, ..Default::default() }, &target, &mut |_, _, _| calls += 1)
                .unwrap();
        assert!(target.is_file());
        assert!(!dir.path().join("export.zip.part").exists());
        assert_eq!(summary.manifest.files, 7);
        assert!(summary.bytes >= 4096);
        assert!(calls > 1);
        let mut zip = zip::ZipArchive::new(File::open(&target).unwrap()).unwrap();
        let manifest: Manifest = serde_json::from_reader(zip.by_name(MANIFEST).unwrap()).unwrap();
        assert_eq!(manifest.format, FORMAT);
        assert!(manifest.includes_saves);
    }

    #[test]
    fn cancelled_export_leaves_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let l = sample(dir.path());
        let cancel = Arc::new(AtomicBool::new(true));
        let target = dir.path().join("export.zip");
        let options = ExportOptions { cancel: Some(cancel), ..Default::default() };
        assert!(matches!(export(&l, &options, &target, &mut |_, _, _| {}), Err(MigrateError::Cancelled)));
        assert!(!target.exists());
        assert!(!dir.path().join("export.zip.part").exists());
    }
}
