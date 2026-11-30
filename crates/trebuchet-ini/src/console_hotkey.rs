//! Console key of the game client in `Input.ini` (port of `ConsoleHotkeySettings.cs`).
//!
//! The file is edited as text, not through [`crate::IniDocument`]: key mappings, comments, the console history and
//! the encoding of the file (byte order mark) stay exactly as they are, and so do its line endings.

use crate::error::IniError;
use crate::text::{self, TextEncoding};
use std::collections::hash_map::RandomState;
use std::fs;
use std::hash::{BuildHasher, Hasher};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// Keys the console can be bound to (`ConsoleHotkeySettings.SupportedKeys`), in the order of the C# list.
pub const SUPPORTED_KEYS: [&str; 20] = [
    "Insert",
    "Home",
    "End",
    "PageUp",
    "PageDown",
    "Pause",
    "ScrollLock",
    "Tilde",
    "F1",
    "F2",
    "F3",
    "F4",
    "F5",
    "F6",
    "F7",
    "F8",
    "F9",
    "F10",
    "F11",
    "F12",
];

/// Default console key of a client profile (`ClientProfile.ConsoleHotkeyDefault`).
pub const DEFAULT_HOTKEY: &str = "Insert";

/// The section that holds the console keys.
const SECTION: &str = "[/Script/Engine.InputSettings]";

/// The supported key matching `hotkey` in any letter case, in its canonical spelling (`Insert` for `insert`).
pub fn supported_key(hotkey: &str) -> Option<&'static str> {
    SUPPORTED_KEYS.iter().copied().find(|key| key.eq_ignore_ascii_case(hotkey))
}

/// Ensures `ConsoleKeys=<key>` is in effect in `[/Script/Engine.InputSettings]` (`ConsoleHotkeySettings.EnsureBinding`).
///
/// * A binding that is in effect (`ConsoleKeys=<key>`, quotes and letter case ignored) leaves the text unchanged.
/// * `+ConsoleKeys=<key>` and `.ConsoleKeys=<key>` of earlier versions count as the binding; their operator is
///   removed, so they become plain assignments.
/// * A later `!ConsoleKeys`, `-ConsoleKeys=<key>` or `ConsoleKeys=<other>` cancels the binding: `ConsoleKeys=<key>` is
///   then added at the end of the last such section (or a new section at the end of the text).
/// * Only that section counts; comments (`;`) are skipped. Added lines use `\r\n` if the text has any, else `\n`.
///
/// An unsupported key is an error, so nothing else can be written into the file.
pub fn ensure_binding(content: &str, hotkey: &str) -> Result<String, IniError> {
    let key = supported_key(hotkey).ok_or_else(|| IniError::UnsupportedHotkey(hotkey.to_string()))?;
    let mut in_section = false;
    let mut found_section = false;
    let mut has_key = false;
    let mut operators_to_remove = Vec::new();
    let mut insertion_index = content.len();
    let newline = if content.contains("\r\n") { "\r\n" } else { "\n" };

    // Regex.Matches(content, "^.*$", Multiline): every line, a '\r' before the '\n' included.
    let mut line_index = 0;
    for line in content.split('\n') {
        let index = line_index;
        line_index += line.len() + 1;
        let text = line.trim();
        if text.is_empty() || text.starts_with(';') {
            continue;
        }
        if text.starts_with('[') {
            if in_section {
                insertion_index = index;
            }
            in_section = text.eq_ignore_ascii_case(SECTION);
            if in_section {
                found_section = true;
                insertion_index = content.len();
            }
            continue;
        }
        if !in_section {
            continue;
        }
        let Some(equals) = text.find('=') else { continue };
        let name = text[..equals].trim();
        let value = text[equals + 1..].trim().trim_matches('"');
        let matches_key = value.eq_ignore_ascii_case(key);
        // `!ConsoleKeys` clears the array, `-ConsoleKeys=<key>` removes the key.
        if name.eq_ignore_ascii_case("!ConsoleKeys") || (name.eq_ignore_ascii_case("-ConsoleKeys") && matches_key) {
            has_key = false;
        } else if name.eq_ignore_ascii_case("ConsoleKeys") {
            has_key = matches_key;
        } else if (name.eq_ignore_ascii_case("+ConsoleKeys") || name.eq_ignore_ascii_case(".ConsoleKeys"))
            && matches_key
        {
            has_key = true;
            let operator = name.chars().next().and_then(|first| line.find(first)).unwrap_or(0);
            operators_to_remove.push(index + operator);
        }
    }

    if has_key && operators_to_remove.is_empty() {
        return Ok(content.to_string());
    }
    let mut updated = content.to_string();
    if !has_key {
        let prefix = if insertion_index > 0 && content.as_bytes()[insertion_index - 1] != b'\n' { newline } else { "" };
        let header = if found_section { String::new() } else { format!("{SECTION}{newline}") };
        updated.insert_str(insertion_index, &format!("{prefix}{header}ConsoleKeys={key}{newline}"));
    }
    // Repairs bindings written by earlier versions. Every operator lies before the insertion point.
    for &operator in operators_to_remove.iter().rev() {
        updated.remove(operator);
    }
    Ok(updated)
}

/// Applies [`ensure_binding`] to the file at `path` (`ConsoleHotkeySettings.EnsureFile`). Returns whether the file
/// was written.
///
/// * The encoding is detected from the byte order mark and kept; text without one must be valid UTF-8.
/// * A missing file is created (UTF-8 without BOM), its folder too.
/// * An unchanged text is not written at all, so the modification time stays.
/// * The new text goes into `<path>.<random>.tmp`, which is then moved over the file; the temporary file never stays.
pub fn ensure_file(path: &Path, hotkey: &str) -> Result<bool, IniError> {
    let (content, encoding) = if path.is_file() {
        let bytes = fs::read(path).map_err(|e| IniError::io(path, e))?;
        text::decode_strict(&bytes)
            .map_err(|e| IniError::io(path, std::io::Error::new(std::io::ErrorKind::InvalidData, e)))?
    } else {
        (String::new(), TextEncoding::Utf8)
    };

    let updated = ensure_binding(&content, hotkey)?;
    if updated == content {
        return Ok(false);
    }

    let full = std::path::absolute(path).map_err(|e| IniError::io(path, e))?;
    if let Some(folder) = full.parent() {
        fs::create_dir_all(folder).map_err(|e| IniError::io(folder, e))?;
    }
    text::replace_file(path, &temporary_path(path), &encoding.encode(&updated), false)?;
    Ok(true)
}

/// `path + "." + Guid.NewGuid().ToString("N") + ".tmp"`: 32 random hexadecimal digits.
fn temporary_path(path: &Path) -> PathBuf {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let mut parts = [0u64; 2];
    for part in &mut parts {
        let mut hasher = RandomState::new().build_hasher();
        hasher.write_u64(COUNTER.fetch_add(1, Ordering::Relaxed));
        hasher.write_u128(SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or_default());
        hasher.write_u32(std::process::id());
        *part = hasher.finish();
    }
    text::with_suffix(path, &format!(".{:016x}{:016x}.tmp", parts[0], parts[1]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    const MAPPINGS: &str = ";METADATA=(Diff=true, UseCommands=true)\r\n[/Script/Engine.InputSettings]\r\nActionMappings=(Key=E)\r\nConsoleKeys=Tilde\r\n";
    const HISTORY: &str = "[/Script/Engine.Console]\r\nHistoryBuffer=test\r\n";

    fn ensure(content: &str, hotkey: &str) -> String {
        ensure_binding(content, hotkey).expect("supported key")
    }

    #[test]
    fn existing_bindings_are_normalized_without_touching_the_rest() {
        for binding in
            ["ConsoleKeys=Insert", "+ConsoleKeys=Insert", ".ConsoleKeys=Insert", " +consolekeys = \"insert\" "]
        {
            let original = format!("{SECTION}\r\n{binding}\r\n[/Script/Engine.Console]\r\nHistoryBuffer=test\r\n");
            let expected = original
                .replace("+consolekeys", "consolekeys")
                .replace("+ConsoleKeys", "ConsoleKeys")
                .replace(".ConsoleKeys", "ConsoleKeys");
            let normalized = ensure(&original, "Insert");
            assert_eq!(normalized, expected, "Normalize existing binding without changing surrounding content");
            assert_eq!(ensure(&normalized, "Insert"), normalized, "Converted bindings stay unchanged");
        }
    }

    #[test]
    fn only_the_selected_key_in_input_settings_is_normalized() {
        let other_keys = format!("{SECTION}\n+ConsoleKeys=F1\n+ConsoleKeys=Insert\n[Other]\n+ConsoleKeys=Insert\n");
        assert_eq!(
            ensure(&other_keys, "Insert"),
            format!("{SECTION}\n+ConsoleKeys=F1\nConsoleKeys=Insert\n[Other]\n+ConsoleKeys=Insert\n")
        );
    }

    #[test]
    fn mappings_metadata_and_history_are_preserved() {
        let updated = ensure(&format!("{MAPPINGS}{HISTORY}"), "Insert");
        assert_eq!(updated, format!("{MAPPINGS}ConsoleKeys=Insert\r\n{HISTORY}"));
        assert_eq!(ensure(&updated, "Insert"), updated, "Repeated launches must not duplicate keys");
    }

    #[test]
    fn missing_section_and_final_newline() {
        assert_eq!(ensure("", "Insert"), format!("{SECTION}\nConsoleKeys=Insert\n"), "Create missing section");
        assert_eq!(
            ensure("[Other]\nConsoleKeys=Insert", "Insert"),
            format!("[Other]\nConsoleKeys=Insert\n{SECTION}\nConsoleKeys=Insert\n"),
            "Ignore matching keys in other sections"
        );
        assert!(
            ensure(&format!("{SECTION}\n;ConsoleKeys=Insert"), "Insert").ends_with("\nConsoleKeys=Insert\n"),
            "Ignore commented binding and handle missing final newline"
        );
    }

    #[test]
    fn later_removal_or_reset_is_respected() {
        for removal in ["-ConsoleKeys=Insert", "!ConsoleKeys=ClearArray", "ConsoleKeys=F1"] {
            let original = format!("{SECTION}\n+ConsoleKeys=Insert\n{removal}\n");
            assert_eq!(
                ensure(&original, "Insert"),
                format!("{}ConsoleKeys=Insert\n", original.replace("+ConsoleKeys", "ConsoleKeys")),
                "Respect later removal/reset: {removal}"
            );
        }
        let repeated = format!("{SECTION}\n+ConsoleKeys=Insert\n[Other]\nx=1\n{SECTION}\n!ConsoleKeys=ClearArray\n");
        assert_eq!(
            ensure(&repeated, "Insert"),
            format!("{}ConsoleKeys=Insert\n", repeated.replace("+ConsoleKeys", "ConsoleKeys")),
            "Repair after last repeated section"
        );
    }

    #[test]
    fn insertion_goes_before_the_next_section() {
        let content = format!("{SECTION}\nConsoleKeys=Tilde\n  [/Script/Engine.Console]\nHistoryBuffer=x\n");
        assert_eq!(
            ensure(&content, "f10"),
            format!("{SECTION}\nConsoleKeys=Tilde\nConsoleKeys=F10\n  [/Script/Engine.Console]\nHistoryBuffer=x\n")
        );
    }

    #[test]
    fn unsupported_keys_are_rejected() {
        assert!(matches!(ensure_binding("", "Insert\nInjected=1"), Err(IniError::UnsupportedHotkey(_))));
        assert!(matches!(ensure_binding("", "A"), Err(IniError::UnsupportedHotkey(_))));
        assert_eq!(supported_key("scrolllock"), Some("ScrollLock"));
        assert_eq!(SUPPORTED_KEYS.len(), 20);
        assert_eq!(DEFAULT_HOTKEY, SUPPORTED_KEYS[0]);
    }

    #[test]
    fn file_encoding_content_and_mtime_are_preserved() {
        let dir = tempfile::tempdir().expect("temp dir");
        let updated = ensure(&format!("{MAPPINGS}{HISTORY}"), "Insert");
        for encoding in [TextEncoding::Utf8, TextEncoding::Utf8Bom, TextEncoding::Utf16Le, TextEncoding::Utf16Be] {
            let path = dir.path().join("Input.ini");
            fs::write(&path, encoding.encode(&format!("{MAPPINGS}{HISTORY}"))).expect("write");
            assert!(ensure_file(&path, "Insert").expect("ensure"));
            assert_eq!(fs::read(&path).expect("read"), encoding.encode(&updated), "Preserve encoding: {encoding:?}");

            let old = UNIX_EPOCH + Duration::from_secs(1_577_836_800); // 2020-01-01
            fs::File::options().write(true).open(&path).expect("open").set_modified(old).expect("mtime");
            assert!(!ensure_file(&path, "Insert").expect("ensure"));
            assert_eq!(fs::metadata(&path).expect("meta").modified().expect("mtime"), old, "No rewrite");
        }
        let leftovers: Vec<_> = fs::read_dir(dir.path())
            .expect("list")
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "no temporary file stays");
    }

    #[test]
    fn missing_file_and_folder_are_created() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("Saved").join("Config").join("Windows").join("Input.ini");
        assert!(ensure_file(&path, "F10").expect("created"));
        assert_eq!(fs::read_to_string(&path).expect("read"), format!("{SECTION}\nConsoleKeys=F10\n"));
    }

    #[test]
    fn invalid_utf8_without_bom_is_an_error_and_untouched() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("Input.ini");
        fs::write(&path, b"[X]\nk=\xFF\n").expect("write");
        assert!(matches!(ensure_file(&path, "Insert"), Err(IniError::Io { .. })));
        assert_eq!(fs::read(&path).expect("read"), b"[X]\nk=\xFF\n");
        // The file is read before the key is checked, as in C#.
        assert!(matches!(ensure_file(&path, "Nope"), Err(IniError::Io { .. })));
    }

    #[test]
    fn temporary_names_differ() {
        let path = Path::new("Input.ini");
        let (a, b) = (temporary_path(path), temporary_path(path));
        assert_ne!(a, b);
        let name = a.to_string_lossy().into_owned();
        assert!(name.starts_with("Input.ini.") && name.ends_with(".tmp") && name.len() == "Input.ini.".len() + 36);
    }
}
