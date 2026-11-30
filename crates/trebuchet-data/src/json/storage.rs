//! Crash safe saves and the repair of damaged files (port of `JsonFile<T>` and `JsonFileStorage` in
//! `TrebuchetLib/JsonFile.cs`, with `ConfigFile.LoadConfig`/`ProfileFile.LoadProfile`).

use super::format::to_string_indented;
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// A save is written to this file first, then swapped in (`JsonFileStorage.TempSuffix`).
pub const TEMP_SUFFIX: &str = ".tmp";
/// The previous good version of a file, used when the file itself is damaged (`JsonFileStorage.BackupSuffix`).
pub const BACKUP_SUFFIX: &str = ".bak";
/// A damaged file is renamed to this suffix plus a local time stamp `yyyyMMdd-HHmmss`
/// (`JsonFileStorage.CorruptSuffix`).
pub const CORRUPT_SUFFIX: &str = ".corrupt-";

/// A settings or profile document: written and read as JSON, with defaults for a new file
/// (the C# classes deriving from `JsonFile<T>`).
pub trait JsonDocument: Serialize + DeserializeOwned + Default {}

impl<T: Serialize + DeserializeOwned + Default> JsonDocument for T {}

/// Why a JSON text did not give a value.
#[derive(Debug, thiserror::Error)]
pub enum DeserializeError {
    /// Empty or no valid JSON.
    #[error("invalid JSON: {0}")]
    Syntax(serde_json::Error),
    /// The JSON is `null` (`JsonSerializer.Deserialize` returned null).
    #[error("the JSON contains no data")]
    NoData,
    /// Valid JSON that does not fit the type (a wrong type of a value, an unknown sequence action, ...).
    #[error("{0}")]
    Shape(serde_json::Error),
}

/// Errors of loading, saving and importing a document.
#[derive(Debug, thiserror::Error)]
pub enum JsonFileError {
    /// The file could not be read, written or moved. The file is left as it is.
    #[error("{path}: {source}")]
    Io {
        /// The file.
        path: PathBuf,
        /// The error of the file system.
        source: io::Error,
    },
    /// Well formed JSON that does not fit (written by a newer version, for example). The file is left untouched.
    #[error("{path} could not be loaded: {source}")]
    Mismatch {
        /// The file.
        path: PathBuf,
        /// What did not fit.
        source: DeserializeError,
    },
    /// The text is no valid JSON (import) or, for a strict load, the file is damaged; it is left as it is.
    #[error("{path} is damaged (no valid JSON): {source}")]
    Damaged {
        /// The file.
        path: PathBuf,
        /// Why the text is not valid.
        source: DeserializeError,
    },
    /// The value could not be written as JSON.
    #[error("could not write JSON: {0}")]
    Serialize(#[from] serde_json::Error),
}

impl JsonFileError {
    fn io(path: &Path, source: io::Error) -> Self {
        JsonFileError::Io { path: path.to_path_buf(), source }
    }
}

/// `path` with `suffix` appended to its file name (`path + ".bak"` in C#).
pub fn side_path(path: &Path, suffix: &str) -> PathBuf {
    let mut text = OsString::from(path.as_os_str());
    text.push(suffix);
    PathBuf::from(text)
}

/// Text of a file as `File.ReadAllText` decodes it: a UTF-8, UTF-16 or UTF-32 byte order mark selects the encoding
/// (and is removed), otherwise UTF-8; invalid sequences become U+FFFD.
pub fn decode_text(bytes: &[u8]) -> String {
    fn utf16(bytes: &[u8], little: bool) -> String {
        let units: Vec<u16> = bytes
            .chunks(2)
            .map(|pair| match pair {
                [a, b] if little => u16::from_le_bytes([*a, *b]),
                [a, b] => u16::from_be_bytes([*a, *b]),
                _ => 0xFFFD,
            })
            .collect();
        String::from_utf16_lossy(&units)
    }
    fn utf32(bytes: &[u8], little: bool) -> String {
        bytes
            .chunks(4)
            .map(|quad| {
                let value = match quad {
                    [a, b, c, d] if little => u32::from_le_bytes([*a, *b, *c, *d]),
                    [a, b, c, d] => u32::from_be_bytes([*a, *b, *c, *d]),
                    _ => 0xFFFD,
                };
                char::from_u32(value).unwrap_or('\u{FFFD}')
            })
            .collect()
    }
    match bytes {
        [0xFF, 0xFE, 0, 0, rest @ ..] => utf32(rest, true),
        [0, 0, 0xFE, 0xFF, rest @ ..] => utf32(rest, false),
        [0xEF, 0xBB, 0xBF, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        [0xFF, 0xFE, rest @ ..] => utf16(rest, true),
        [0xFE, 0xFF, rest @ ..] => utf16(rest, false),
        _ => String::from_utf8_lossy(bytes).into_owned(),
    }
}

/// Port of `File.ReadAllText(path)` (see [`decode_text`]).
pub fn read_text(path: &Path) -> io::Result<String> {
    Ok(decode_text(&fs::read(path)?))
}

/// Removes `//` and `/* */` comments and commas before `]` or `}` outside of strings. `None` for an unterminated
/// block comment.
fn strip_comments_and_trailing_commas(text: &str) -> Option<String> {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut in_string = false;
    while let Some(c) = chars.next() {
        if in_string {
            out.push(c);
            match c {
                '\\' => out.extend(chars.next()),
                '"' => in_string = false,
                _ => {}
            }
            continue;
        }
        match c {
            '"' => {
                in_string = true;
                out.push(c);
            }
            '/' if chars.peek() == Some(&'/') => {
                for next in chars.by_ref() {
                    if next == '\n' {
                        break;
                    }
                }
                out.push('\n');
            }
            '/' if chars.peek() == Some(&'*') => {
                chars.next();
                let mut previous = '\0';
                let mut closed = false;
                for next in chars.by_ref() {
                    if previous == '*' && next == '/' {
                        closed = true;
                        break;
                    }
                    previous = next;
                }
                if !closed {
                    return None;
                }
                out.push(' ');
            }
            ']' | '}' => {
                let kept = out.trim_end_matches(|c: char| c.is_ascii_whitespace()).len();
                if out[..kept].ends_with(',') {
                    out.remove(kept - 1);
                }
                out.push(c);
            }
            _ => out.push(c),
        }
    }
    Some(out)
}

/// Port of `JsonFile.IsWellFormedJson`: the text is a JSON object; comments and trailing commas are allowed.
/// Empty or white space only is not well formed.
pub fn is_well_formed_json(text: &str) -> bool {
    if text.trim().is_empty() {
        return false;
    }
    let Some(cleaned) = strip_comments_and_trailing_commas(text) else { return false };
    matches!(serde_json::from_str::<serde_json::Value>(&cleaned), Ok(serde_json::Value::Object(_)))
}

/// Reads a value as `JsonSerializer.Deserialize<T>(json, JsonFile._jsonOptions)`: property names are case
/// sensitive, unknown properties are ignored, a repeated property takes its last value, `null` is no data.
pub fn from_json_str<T: DeserializeOwned>(text: &str) -> Result<T, DeserializeError> {
    let value: serde_json::Value = serde_json::from_str(text).map_err(DeserializeError::Syntax)?;
    if value.is_null() {
        return Err(DeserializeError::NoData);
    }
    serde_json::from_value(value).map_err(DeserializeError::Shape)
}

/// Port of `JsonFileStorage.WriteAllTextAtomic`: the text goes to `<path>.tmp` (UTF-8 without byte order mark),
/// is flushed to disk, then replaces the file. With `keep_backup` the replaced version is kept as `<path>.bak`.
/// The swap is tried three times (a scanner can hold a file for a moment); on failure the temporary file is removed.
///
/// `File.Replace` is not available without Win32 calls: the backup is a copy of the old file, made before the
/// rename, so the file itself is never missing. When the backup cannot be written the file is replaced all the
/// same (the C# fallback to a plain move).
pub fn write_all_text_atomic(path: &Path, content: &str, keep_backup: bool) -> io::Result<()> {
    let temp = side_path(path, TEMP_SUFFIX);
    let result = (|| {
        {
            let mut file = File::create(&temp)?;
            file.write_all(content.as_bytes())?;
            // On disk before the rename: after a power loss the file must not be renamed but empty.
            file.sync_all()?;
        }
        let mut attempt = 1;
        loop {
            match swap_in(&temp, path, keep_backup) {
                Ok(()) => return Ok(()),
                Err(_) if attempt < 3 => {
                    std::thread::sleep(Duration::from_millis(50));
                    attempt += 1;
                }
                Err(error) => return Err(error),
            }
        }
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

fn swap_in(temp: &Path, path: &Path, keep_backup: bool) -> io::Result<()> {
    if keep_backup && path.is_file() {
        // A failing backup (locked by another program) does not stop the save.
        let _ = fs::copy(path, side_path(path, BACKUP_SUFFIX));
    }
    fs::rename(temp, path)
}

/// Port of `JsonFileStorage.MoveAside`: renames a damaged file to `<path>.corrupt-yyyyMMdd-HHmmss` (local time),
/// replacing an older one of the same second. Returns the new path, or `None` when it could not be renamed.
pub fn move_aside(path: &Path) -> Option<PathBuf> {
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
    let target = side_path(path, &format!("{CORRUPT_SUFFIX}{stamp}"));
    match fs::rename(path, &target) {
        Ok(()) => Some(target),
        Err(error) => {
            tracing::warn!(%error, "Could not rename the damaged file {}", path.display());
            None
        }
    }
}

/// Port of `JsonFileStorage.DeleteSideFiles`: the backup and temporary file of a deleted or renamed file must not be
/// used for a new one (best effort).
pub fn delete_side_files(path: &Path) {
    for suffix in [BACKUP_SUFFIX, TEMP_SUFFIX] {
        let _ = fs::remove_file(side_path(path, suffix));
    }
}

/// Port of `JsonFile.SaveFile`: writes the value as indented JSON, creating the folder, keeping the old version as
/// `.bak`.
pub fn save_file<T: Serialize + ?Sized>(path: &Path, value: &T) -> Result<(), JsonFileError> {
    save_file_with_backup(path, value, true)
}

fn save_file_with_backup<T: Serialize + ?Sized>(
    path: &Path,
    value: &T,
    keep_backup: bool,
) -> Result<(), JsonFileError> {
    let json = to_string_indented(value)?;
    if let Some(folder) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(folder).map_err(|e| JsonFileError::io(path, e))?;
    }
    write_all_text_atomic(path, &json, keep_backup).map_err(|e| JsonFileError::io(path, e))
}

/// Port of `JsonFile.LoadFile` (`ConfigFile.LoadConfig`, `ProfileFile.LoadProfile`).
///
/// - A missing file gives the defaults (not written).
/// - A file that cannot be read is an error, the file is left alone.
/// - Well formed JSON that does not fit the type is an error ([`JsonFileError::Mismatch`]), the file is left
///   untouched: it may come from a newer version.
/// - Empty or invalid JSON (cut short by a crash or a full disk) is renamed to `<file>.corrupt-yyyyMMdd-HHmmss` and
///   the last good version (`.bak`) or the defaults are used and written back at once. When the damaged file could
///   not be renamed it does not become the new `.bak`.
pub fn load_file<T: JsonDocument>(path: &Path) -> Result<T, JsonFileError> {
    // `File.Exists`: a folder of that name counts as missing too.
    if !path.is_file() {
        return Ok(T::default());
    }
    let json = read_text(path).map_err(|e| JsonFileError::io(path, e))?;
    let error = match from_json_str::<T>(&json) {
        Ok(value) => return Ok(value),
        Err(error) => error,
    };
    if is_well_formed_json(&json) {
        return Err(JsonFileError::Mismatch { path: path.to_path_buf(), source: error });
    }

    let aside = move_aside(path);
    let aside_text = aside.as_ref().map_or_else(|| "-".to_string(), |p| p.display().to_string());
    let backup_path = side_path(path, BACKUP_SUFFIX);
    let backup = if backup_path.exists() {
        match read_text(&backup_path) {
            Ok(text) => Some(text),
            Err(read_error) => {
                tracing::warn!(error = %read_error, "Could not read the backup {}", backup_path.display());
                None
            }
        }
    } else {
        None
    };
    let value = match backup.and_then(|text| from_json_str::<T>(&text).ok()) {
        Some(restored) => {
            tracing::warn!(%error, "{} was damaged and is restored from its backup (damaged file kept as {aside_text})", path.display());
            restored
        }
        None => {
            tracing::warn!(%error, "{} was damaged and is reset to defaults (damaged file kept as {aside_text})", path.display());
            T::default()
        }
    };
    if let Err(save_error) = save_file_with_backup(path, &value, aside.is_some()) {
        tracing::warn!(error = %save_error, "Could not write the repaired {}", path.display());
    }
    Ok(value)
}

/// Load for settings that must not be repaired from an old backup (the rule of `DiscordBotConfig.LoadStrict`): a file
/// that is no well formed JSON is an error and stays as it is; otherwise as [`load_file`].
pub fn load_file_strict<T: JsonDocument>(path: &Path) -> Result<T, JsonFileError> {
    if path.is_file() {
        let json = read_text(path).map_err(|e| JsonFileError::io(path, e))?;
        if !is_well_formed_json(&json) {
            let source = match from_json_str::<serde_json::Value>(&json) {
                Err(error) => error,
                Ok(_) => DeserializeError::NoData,
            };
            return Err(JsonFileError::Damaged { path: path.to_path_buf(), source });
        }
    }
    load_file(path)
}

/// Port of `JsonFile.ImportFile`: reads the JSON (an error when it is invalid or `null`), writes it as a normal file
/// at `path` (keeping the replaced version as `.bak`) and returns the value.
pub fn import_file<T: JsonDocument>(json: &str, path: &Path) -> Result<T, JsonFileError> {
    // The text comes from `File.ReadAllText` or `ReadAsStringAsync`, which both drop a byte order mark.
    let json = json.strip_prefix('\u{FEFF}').unwrap_or(json);
    let value = from_json_str::<T>(json).map_err(|source| match source {
        DeserializeError::Shape(_) => JsonFileError::Mismatch { path: path.to_path_buf(), source },
        _ => JsonFileError::Damaged { path: path.to_path_buf(), source },
    })?;
    save_file(path, &value)?;
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_byte_order_marks() {
        assert_eq!(decode_text(b"\xEF\xBB\xBF{}"), "{}");
        assert_eq!(decode_text(&[0xFF, 0xFE, b'{', 0, b'}', 0]), "{}");
        assert_eq!(decode_text(&[0xFE, 0xFF, 0, b'{', 0, b'}']), "{}");
        assert_eq!(decode_text(&[0xFF, 0xFE, 0, 0, b'a', 0, 0, 0]), "a");
        assert_eq!(decode_text(b"a\xFFb"), "a\u{FFFD}b");
    }

    #[test]
    fn well_formed_json_rules() {
        assert!(is_well_formed_json("{}"));
        assert!(is_well_formed_json("{ \"A\": \"three\" }"));
        assert!(is_well_formed_json("// comment\n{ \"A\": [1, 2,], /* x */ \"B\": \"//not a comment\", }"));
        assert!(!is_well_formed_json(""));
        assert!(!is_well_formed_json("  \n"));
        assert!(!is_well_formed_json("null"));
        assert!(!is_well_formed_json("[]"));
        assert!(!is_well_formed_json("{ half"));
        assert!(!is_well_formed_json("{} /* open"));
        assert!(!is_well_formed_json("{\"ConsoleHotkey\": \"F1"));
    }

    #[test]
    fn deserialize_rules() {
        #[derive(serde::Deserialize, Debug)]
        struct Sample {
            #[serde(rename = "A")]
            a: i32,
        }
        assert_eq!(from_json_str::<Sample>(r#"{"A":1,"A":2,"Other":true}"#).unwrap().a, 2);
        assert!(matches!(from_json_str::<Sample>("null"), Err(DeserializeError::NoData)));
        assert!(matches!(from_json_str::<Sample>("{"), Err(DeserializeError::Syntax(_))));
        assert!(matches!(from_json_str::<Sample>(r#"{"A":"1"}"#), Err(DeserializeError::Shape(_))));
        assert!(matches!(from_json_str::<Sample>(r#"{"a":1}"#), Err(DeserializeError::Shape(_))));
    }

    #[test]
    fn side_paths() {
        assert_eq!(side_path(Path::new("dir/Config.json"), BACKUP_SUFFIX), Path::new("dir/Config.json.bak"));
    }
}
