//! Import and export of mod lists as JSON or text (port of `TrebuchetLib/Services/Importer/*`).

use crate::dotnet::number::parse_u64;
use crate::dotnet::path;
use crate::json::{NEW_LINE, to_string_compact};
use crate::modlist::{ModListProfile, ModlistExport, PAK_EXTENSION};

/// Port of `ImportFormats`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ImportFormat {
    /// Nothing could read the data.
    Invalid,
    /// `{"Modlist": [...]}`.
    Json,
    /// One entry per line.
    Txt,
}

/// Why an import or export failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ImportError {
    /// The JSON is invalid, `null`, or its `Modlist` is not a list of texts.
    #[error("Imported data is invalid: {0}")]
    InvalidJson(String),
    /// An entry is neither a workshop ID nor a `.pak` file (`modlist file contain unsupported format ...`).
    #[error("modlist file contain unsupported format {0}")]
    UnsupportedEntry(String),
    /// No importer could read the data.
    #[error("Could not import the provided data with any importers")]
    NoImporter,
    /// A mod of the list could not be resolved to a file for the text export.
    #[error("Could not resolve mod {0}")]
    UnresolvedMod(String),
}

/// Port of `JsonImporter.ParseMod`: a number is written as its normalised number, anything else must be a `.pak`
/// (after trimming and removing one leading `*`) and is kept as that path.
fn parse_json_entry(entry: &str) -> Result<String, ImportError> {
    if let Some(id) = parse_u64(entry) {
        return Ok(id.to_string());
    }
    let file = entry.trim();
    let file = file.strip_prefix('*').unwrap_or(file);
    if path::extension(file) != PAK_EXTENSION {
        return Err(ImportError::UnsupportedEntry(file.to_string()));
    }
    Ok(file.to_string())
}

/// Port of `PlainTextImporter.ParseLine`: a number is an ID; a `.pak` whose folder or file name is a number gives
/// that ID; other `.pak` paths are kept; everything else fails.
fn parse_text_line(line: &str) -> Result<String, ImportError> {
    if let Some(id) = parse_u64(line) {
        return Ok(id.to_string());
    }
    let file = line.trim();
    let file = file.strip_prefix('*').unwrap_or(file);
    if path::extension(file) != PAK_EXTENSION {
        return Err(ImportError::UnsupportedEntry(file.to_string()));
    }
    let parent = path::directory_name(file).map(path::file_name).unwrap_or_default();
    if let Some(id) = parse_u64(parent) {
        return Ok(id.to_string());
    }
    if let Some(id) = parse_u64(path::file_name_without_extension(file)) {
        return Ok(id.to_string());
    }
    Ok(file.to_string())
}

/// Port of `JsonImporter.ParseImport`: `{"Modlist": [...]}` with the property name in any case (the source generated
/// context is case insensitive), unknown properties ignored, every entry checked.
pub fn parse_json_import(data: &str) -> Result<ModlistExport, ImportError> {
    let value: serde_json::Value = serde_json::from_str(data).map_err(|e| ImportError::InvalidJson(e.to_string()))?;
    let object = match value {
        serde_json::Value::Object(object) => object,
        serde_json::Value::Null => return Err(ImportError::InvalidJson("Imported data is invalid".into())),
        other => return Err(ImportError::InvalidJson(format!("expected an object, found {other}"))),
    };
    let mut modlist = Vec::new();
    // One matching property is used (System.Text.Json takes the last one of the text).
    if let Some((_, list)) = object.iter().rfind(|(key, _)| crate::text::eq_ignore_case(key, "Modlist")) {
        let entries = list.as_array().ok_or_else(|| ImportError::InvalidJson("Modlist is not a list".into()))?;
        for entry in entries {
            let text =
                entry.as_str().ok_or_else(|| ImportError::InvalidJson("Modlist entries must be texts".into()))?;
            modlist.push(parse_json_entry(text)?);
        }
    }
    Ok(ModlistExport { modlist })
}

/// Splits text into lines like `import.Split(Environment.NewLine, RemoveEmptyEntries)`. Both `\r\n` and `\n` end a
/// line here: text fields of the Rust GUI write `\n` on every platform.
fn split_lines(data: &str) -> impl Iterator<Item = &str> {
    data.split('\n').map(|line| line.strip_suffix('\r').unwrap_or(line)).filter(|line| !line.is_empty())
}

/// Port of `PlainTextImporter.ParseImport`: one entry per line (empty lines are skipped).
pub fn parse_text_import(data: &str) -> Result<ModlistExport, ImportError> {
    Ok(ModlistExport { modlist: split_lines(data).map(parse_text_line).collect::<Result<_, _>>()? })
}

/// Port of `ModlistImporter.GetFormat`: the first importer (JSON, then text) that reads the data.
pub fn detect_format(data: &str) -> ImportFormat {
    if parse_json_import(data).is_ok() {
        ImportFormat::Json
    } else if parse_text_import(data).is_ok() {
        ImportFormat::Txt
    } else {
        ImportFormat::Invalid
    }
}

/// Port of `ModlistImporter.Import(data)`: tries JSON, then text.
pub fn import_auto(data: &str) -> Result<ModlistExport, ImportError> {
    parse_json_import(data).or_else(|_| parse_text_import(data)).map_err(|_| ImportError::NoImporter)
}

/// Port of `ModlistImporter.Import(data, format)`.
pub fn import_as(data: &str, format: ImportFormat) -> Result<ModlistExport, ImportError> {
    match format {
        ImportFormat::Json => parse_json_import(data),
        ImportFormat::Txt => parse_text_import(data),
        ImportFormat::Invalid => Err(ImportError::NoImporter),
    }
}

/// Port of `JsonImporter.Export`: compact `{"Modlist":[...]}`.
pub fn export_json(profile: &ModListProfile) -> String {
    to_string_compact(&ModlistExport::from_profile(profile)).unwrap_or_default()
}

/// Port of `PlainTextImporter.Export`: the resolved file of every mod, one per line (each followed by
/// `Environment.NewLine`). `resolve` is `modlist::resolve_mod_path` with the workshop folder; a mod it cannot resolve
/// fails the export.
pub fn export_text(profile: &ModListProfile, resolve: impl Fn(&str) -> Option<String>) -> Result<String, ImportError> {
    let mut out = String::new();
    for entry in &profile.modlist {
        let path = resolve(entry).ok_or_else(|| ImportError::UnresolvedMod(entry.clone()))?;
        out.push_str(&path);
        out.push_str(NEW_LINE);
    }
    Ok(out)
}

/// Port of `ModlistImporter.Export(profile, format)`.
pub fn export_as(
    profile: &ModListProfile,
    format: ImportFormat,
    resolve: impl Fn(&str) -> Option<String>,
) -> Result<String, ImportError> {
    match format {
        ImportFormat::Json => Ok(export_json(profile)),
        ImportFormat::Txt => export_text(profile, resolve),
        ImportFormat::Invalid => Err(ImportError::NoImporter),
    }
}

/// "Edit as text" of the mod list panel: the text the dialog shows (the resolved file of every mod, or the entry
/// itself when it cannot be resolved) and the parse of the edited text (`parse_text_import`, repeated by the GUI until
/// it parses or the user cancels).
pub fn edit_text(profile: &ModListProfile, resolve: impl Fn(&str) -> Option<String>) -> String {
    profile
        .modlist
        .iter()
        .map(|entry| resolve(entry).unwrap_or_else(|| entry.clone()))
        .collect::<Vec<_>>()
        .join(NEW_LINE)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_import() {
        let data = r#"{"modlist":["0123"," 456 ","*C:\\mods\\x.pak","  *mods/y.pak  "],"Other":1}"#;
        assert_eq!(parse_json_import(data).unwrap().modlist, ["123", "456", r"C:\mods\x.pak", "mods/y.pak"]);
        assert_eq!(parse_json_import(r#"{"MODLIST":[]}"#).unwrap().modlist, Vec::<String>::new());
        assert_eq!(parse_json_import("{}").unwrap().modlist, Vec::<String>::new());
        assert!(matches!(parse_json_import(r#"{"Modlist":["readme.txt"]}"#), Err(ImportError::UnsupportedEntry(_))));
        assert!(parse_json_import(r#"{"Modlist":null}"#).is_err());
        assert!(parse_json_import("null").is_err());
        assert!(parse_json_import("123").is_err());
        assert!(parse_json_import(r#"{"Modlist":[1]}"#).is_err());
    }

    #[test]
    fn text_import() {
        let data = "123\r\n*C:\\Workshop\\440900\\456\\mod.pak\nC:\\Mods\\789.pak\r\n\r\nC:\\Mods\\local.pak\n";
        assert_eq!(parse_text_import(data).unwrap().modlist, ["123", "456", "789", r"C:\Mods\local.pak"]);
        assert!(parse_text_import("123\n  \n").is_err(), "a line of spaces is no mod");
        assert!(parse_text_import("notes.txt").is_err());
        assert_eq!(parse_text_import("").unwrap().modlist, Vec::<String>::new());
    }

    #[test]
    fn detection() {
        assert_eq!(detect_format(r#"{"Modlist":["1"]}"#), ImportFormat::Json);
        assert_eq!(detect_format("1\n2"), ImportFormat::Txt);
        assert_eq!(detect_format(""), ImportFormat::Txt);
        assert_eq!(detect_format("hello"), ImportFormat::Invalid);
        assert_eq!(import_auto("1\n2").unwrap().modlist, ["1", "2"]);
        assert_eq!(import_auto("hello"), Err(ImportError::NoImporter));
        assert!(import_as("1", ImportFormat::Json).is_err());
    }

    #[test]
    fn exports() {
        let profile = ModListProfile { modlist: vec!["1".into(), "2".into()] };
        assert_eq!(export_json(&profile), r#"{"Modlist":["1","2"]}"#);
        let resolve = |m: &str| (m == "1").then(|| r"C:\W\1\a.pak".to_string());
        assert_eq!(export_text(&profile, resolve), Err(ImportError::UnresolvedMod("2".into())));
        let all = |m: &str| Some(format!("{m}.pak"));
        assert_eq!(export_text(&profile, all).unwrap(), format!("1.pak{NEW_LINE}2.pak{NEW_LINE}"));
        assert_eq!(edit_text(&profile, resolve), format!(r"C:\W\1\a.pak{NEW_LINE}2"));
        assert_eq!(parse_text_import(&edit_text(&profile, resolve)).unwrap().modlist, ["1", "2"]);
    }
}
