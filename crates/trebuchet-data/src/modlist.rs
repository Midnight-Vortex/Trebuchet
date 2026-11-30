//! Mod lists, `Modlists/<name>.json` (port of `TrebuchetLib/ModListProfile.cs`, `ModlistExport.cs`,
//! `ModListUtil.cs` and the mod path resolution of `AppFilesEx.TryGetModPath`).

use crate::dotnet::number::{parse_i64, parse_u64};
use crate::dotnet::path;
use crate::json::null_items_as_default;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use trebuchet_core::constants::{APP_ID_LIVE_CLIENT, APP_ID_PTC_CLIENT, FOLDER_WORKSHOP};

/// File extension of a mod (`Constants.PakExt` with its dot).
pub const PAK_EXTENSION: &str = ".pak";

/// Port of `ModListProfile`: `{ "Modlist": [ "<workshop id>" | "<path of a .pak>" ... ] }`, in load order.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ModListProfile {
    /// `Modlist`.
    #[serde(rename = "Modlist", deserialize_with = "null_items_as_default")]
    pub modlist: Vec<String>,
}

impl ModListProfile {
    /// Port of `GetWorkshopMods`: the entries that are workshop IDs (`ulong.TryParse`).
    pub fn workshop_mods(&self) -> Vec<u64> {
        self.modlist.iter().filter_map(|m| parse_u64(m)).collect()
    }
}

/// Port of `ModlistExport`: the JSON form of an exported mod list, `{"Modlist":[...]}`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ModlistExport {
    /// `Modlist`.
    #[serde(rename = "Modlist")]
    pub modlist: Vec<String>,
}

impl ModlistExport {
    /// Port of `GetValues`.
    pub fn from_profile(profile: &ModListProfile) -> Self {
        ModlistExport { modlist: profile.modlist.clone() }
    }

    /// Port of `SetValues`.
    pub fn apply_to(&self, profile: &mut ModListProfile) {
        profile.modlist = self.modlist.clone();
    }
}

/// Port of `ModListUtil.TryParseDirectory2ModId`: the name of the folder, or of its parent, is the workshop ID.
pub fn try_parse_directory_mod_id(folder: &str) -> Option<u64> {
    if let Some(id) = parse_u64(path::file_name(folder)) {
        return Some(id);
    }
    path::directory_name(folder).and_then(|parent| parse_u64(path::file_name(parent)))
}

/// Port of `ModListUtil.TryParseFile2ModId`: the folder of the file is named after the workshop ID.
pub fn try_parse_file_mod_id(file: &str) -> Option<u64> {
    path::directory_name(file).and_then(|folder| parse_u64(path::file_name(folder)))
}

/// Port of `ModListUtil.TryParseModId`: a number, or a `.pak` (exactly this case) whose folder is the ID, or a
/// folder whose name or parent name is the ID.
pub fn try_parse_mod_id(entry: &str) -> Option<u64> {
    if let Some(id) = parse_u64(entry) {
        return Some(id);
    }
    if path::extension(entry) == PAK_EXTENSION {
        try_parse_file_mod_id(entry)
    } else {
        try_parse_directory_mod_id(entry)
    }
}

/// The workshop IDs of a mod list (`AppFilesEx.GetModsFromList`): entries that [`try_parse_mod_id`] understands.
pub fn mods_from_list<S: AsRef<str>>(entries: &[S]) -> Vec<u64> {
    entries.iter().filter_map(|m| try_parse_mod_id(m.as_ref())).collect()
}

/// Files of `folder` whose name matches `matches`, sorted like an NTFS listing.
fn files_in(folder: &Path, matches: impl Fn(&str) -> bool) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(folder) else { return Vec::new() };
    let mut files: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .filter(|e| e.path().is_file())
        .filter(|e| matches(&e.file_name().to_string_lossy()))
        .map(|e| e.path())
        .collect();
    files.sort_by(|a, b| {
        crate::text::cmp_ignore_case(
            &a.file_name().unwrap_or_default().to_string_lossy(),
            &b.file_name().unwrap_or_default().to_string_lossy(),
        )
    });
    files
}

fn has_extension(name: &str, extension: &str) -> bool {
    name.len() > extension.len() && name[name.len() - extension.len()..].eq_ignore_ascii_case(extension)
}

/// Port of `AppFilesEx.ResolveMod` for one app: the file to give the game for `entry`.
fn resolve_mod(workshop_folder: &Path, app_id: u32, entry: &str) -> Option<String> {
    let file = if parse_i64(entry).is_some() {
        workshop_folder.join(app_id.to_string()).join(entry).join("none").to_string_lossy().into_owned()
    } else {
        entry.to_string()
    };
    let folder = path::directory_name(&file)?;
    if parse_i64(path::file_name(folder)).is_none() {
        return Path::new(&file).is_file().then(|| entry.to_string());
    }
    let folder = Path::new(folder);
    if !folder.is_dir() {
        return None;
    }
    // Legacy: *.pak. Enhanced (IoStore): a .ucas and .utoc pair, then any file of the folder.
    if let Some(pak) = files_in(folder, |name| has_extension(name, ".pak")).into_iter().next() {
        return Some(pak.to_string_lossy().into_owned());
    }
    let io_store = !files_in(folder, |name| has_extension(name, ".ucas")).is_empty()
        && !files_in(folder, |name| has_extension(name, ".utoc")).is_empty();
    if !io_store {
        return None;
    }
    files_in(folder, |_| true).into_iter().next().map(|p| p.to_string_lossy().into_owned())
}

/// Port of `AppFilesEx.TryGetModPath`: the file of a mod list entry. A workshop ID is looked up in
/// `<data>/Workshop/440900/<id>` then `<data>/Workshop/931180/<id>` (first `.pak`, else the first file of an IoStore
/// mod); a path in a numbered folder is resolved the same way; any other path must exist.
/// `workshop_folder` is `AppPaths::workshop_folder` (`<data directory>/Workshop`).
pub fn resolve_mod_path(workshop_folder: &Path, entry: &str) -> Option<String> {
    resolve_mod(workshop_folder, APP_ID_LIVE_CLIENT, entry)
        .or_else(|| resolve_mod(workshop_folder, APP_ID_PTC_CLIENT, entry))
}

/// The workshop folder below a data directory (`AppSetup.GetWorkshopFolder`).
pub fn workshop_folder(data_directory: &Path) -> PathBuf {
    data_directory.join(FOLDER_WORKSHOP)
}

/// Port of `AppFilesEx.GetModsPath`: the file of every entry. With `fail_on_missing` an entry that cannot be
/// resolved is an error (`Could not resolve mod ...`), otherwise the entry itself is used.
pub fn resolve_mod_paths<S: AsRef<str>>(
    workshop_folder: &Path,
    entries: &[S],
    fail_on_missing: bool,
) -> Result<Vec<String>, String> {
    entries
        .iter()
        .map(|entry| match resolve_mod_path(workshop_folder, entry.as_ref()) {
            Some(path) => Ok(path),
            None if fail_on_missing => Err(format!("Could not resolve mod {}.", entry.as_ref())),
            None => Ok(entry.as_ref().to_string()),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json::{from_json_str, to_string_indented};

    #[test]
    fn mod_ids() {
        assert_eq!(try_parse_mod_id("3722388367"), Some(3722388367));
        assert_eq!(try_parse_mod_id(" 42 "), Some(42));
        assert_eq!(try_parse_mod_id(r"C:\Workshop\440900\123\mod.pak"), Some(123));
        assert_eq!(try_parse_mod_id(r"C:\Workshop\440900\124\mod.PAK"), Some(124), "not .pak: folder rule");
        assert_eq!(try_parse_mod_id(r"C:\Mods\mod.pak"), None);
        assert_eq!(try_parse_mod_id(r"C:\Workshop\440900\456"), Some(456));
        assert_eq!(try_parse_mod_id(r"C:\Workshop\789\content"), Some(789));
        assert_eq!(try_parse_mod_id("mods/321/x.pak"), Some(321));
        assert_eq!(try_parse_mod_id("readme"), None);
        assert_eq!(mods_from_list(&["1", "x", r"a\2\b.pak"]), [1, 2]);
    }

    #[test]
    fn profile_json() {
        let profile = ModListProfile { modlist: vec!["123".into(), r"C:\mods\x.pak".into()] };
        let json = to_string_indented(&profile).unwrap();
        assert_eq!(
            json,
            "{\n  \"Modlist\": [\n    \"123\",\n    \"C:\\\\mods\\\\x.pak\"\n  ]\n}"
                .replace('\n', crate::json::NEW_LINE)
        );
        assert_eq!(from_json_str::<ModListProfile>(&json).unwrap(), profile);
        assert_eq!(profile.workshop_mods(), [123]);
        assert_eq!(from_json_str::<ModListProfile>(r#"{"Modlist":null}"#).unwrap(), ModListProfile::default());
    }

    #[test]
    fn resolves_workshop_and_local_mods() {
        let dir = tempfile::tempdir().unwrap();
        let workshop = workshop_folder(dir.path());
        let legacy = workshop.join("440900").join("111");
        fs::create_dir_all(&legacy).unwrap();
        fs::write(legacy.join("b.pak"), "").unwrap();
        fs::write(legacy.join("A.pak"), "").unwrap();
        let ptc = workshop.join("931180").join("222");
        fs::create_dir_all(&ptc).unwrap();
        fs::write(ptc.join("x.utoc"), "").unwrap();
        fs::write(ptc.join("x.ucas"), "").unwrap();
        let local = dir.path().join("local.pak");
        fs::write(&local, "").unwrap();
        let local_text = local.to_string_lossy().into_owned();

        assert_eq!(resolve_mod_path(&workshop, "111"), Some(legacy.join("A.pak").to_string_lossy().into_owned()));
        assert_eq!(resolve_mod_path(&workshop, "222"), Some(ptc.join("x.ucas").to_string_lossy().into_owned()));
        assert_eq!(resolve_mod_path(&workshop, "333"), None);
        assert_eq!(resolve_mod_path(&workshop, &local_text), Some(local_text.clone()));
        assert_eq!(resolve_mod_path(&workshop, "missing.pak"), None);
        let in_numbered = legacy.join("other.pak").to_string_lossy().into_owned();
        assert_eq!(
            resolve_mod_path(&workshop, &in_numbered),
            Some(legacy.join("A.pak").to_string_lossy().into_owned())
        );
        assert!(resolve_mod_paths(&workshop, &["111", "333"], true).is_err());
        assert_eq!(resolve_mod_paths(&workshop, &["333"], false).unwrap(), ["333"]);
    }
}
