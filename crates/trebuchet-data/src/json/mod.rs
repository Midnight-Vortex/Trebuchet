//! JSON files the way the C# app writes and reads them (port of `TrebuchetLib/JsonFile.cs`, `ConfigFile.cs` and
//! `ProfileFile.cs`).
//!
//! - Property names in PascalCase as in the C# classes, written in their declaration order, indented by two spaces,
//!   with `Environment.NewLine` and the escaping of System.Text.Json ([`format`]).
//! - Reading: case sensitive names, unknown properties ignored, `null` for a text, list or object gives its empty
//!   value ([`null_as_default`]), numbers are never read from strings, enums are numbers.
//! - Saving is atomic with a `.bak` of the last version; damaged files are set aside and repaired ([`storage`]).

pub mod format;
pub mod storage;

pub use format::{NEW_LINE, to_string_compact, to_string_indented};
pub use storage::{
    BACKUP_SUFFIX, CORRUPT_SUFFIX, DeserializeError, JsonDocument, JsonFileError, TEMP_SUFFIX, delete_side_files,
    from_json_str, import_file, is_well_formed_json, load_file, load_file_strict, move_aside, read_text, save_file,
    side_path, write_all_text_atomic,
};

use serde::{Deserialize, Deserializer};

/// Serde helper for texts, lists and objects (`#[serde(deserialize_with = "null_as_default")]`): a JSON `null` gives
/// the empty value. System.Text.Json stores the null in the C# property; the setters of `SyncProfile` and
/// `DiscordBotConfig` turn it into an empty list, the other classes would fail later on it.
pub fn null_as_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de> + Default,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

/// Serde helper for lists (`#[serde(deserialize_with = "null_items_as_default")]`): a `null` list is empty and a
/// `null` entry is the empty value. C# writes null entries itself, for example the instances below a selected one
/// in `SelectedServerModlists` (`Array.Resize`).
pub fn null_items_as_default<'de, D, T>(deserializer: D) -> Result<Vec<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de> + Default,
{
    let items = Option::<Vec<Option<T>>>::deserialize(deserializer)?.unwrap_or_default();
    Ok(items.into_iter().map(Option::unwrap_or_default).collect())
}
