//! Profile names (port of `FileMenuViewModel.ValidateName`/`GetFreeName` and `Operations.ValidateClientSaveName`).

use crate::dotnet::path::is_invalid_file_name_char;

/// Why a profile name is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum NameError {
    /// Empty or white space only (`ErrorNameEmpty`).
    #[error("The name is empty")]
    Empty,
    /// Another profile of the list has this name (`ErrorNameAlreadyTaken`).
    #[error("The name is already taken")]
    Taken,
    /// No usable file name (`ErrorNameInvalidCharacters`): a character a file name cannot have, or a name Windows
    /// would change or treats as a device, see [`is_usable_file_name`].
    #[error("The name contains characters a file name cannot have or is reserved by Windows")]
    InvalidCharacters,
}

/// True when the (trimmed) `name` is stored under exactly this name on Windows too: not `.` or `..`, no dot or space
/// at the end (Windows drops them, so `Mods.` would become `Mods`), and no device name such as `CON`, `NUL`, `COM1` or
/// `LPT¹`, also not before an extension (`nul.backup`). The C# version accepted these names; `..` put the file into
/// the folder above the profiles.
fn is_usable_file_name(name: &str) -> bool {
    if name.ends_with(['.', ' ']) {
        return false;
    }
    let stem = name.split('.').next().unwrap_or(name).trim_end_matches(' ');
    !is_reserved_device_name(stem)
}

/// The device names of Windows (in any case): `CON`, `PRN`, `AUX`, `NUL`, `CONIN$`, `CONOUT$`, `COM0`-`COM9` and
/// `LPT0`-`LPT9`, also with a superscript 1, 2 or 3.
fn is_reserved_device_name(stem: &str) -> bool {
    let upper = stem.to_uppercase();
    if matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$") {
        return true;
    }
    let Some(number) = upper.strip_prefix("COM").or_else(|| upper.strip_prefix("LPT")) else { return false };
    let mut chars = number.chars();
    matches!((chars.next(), chars.next()), (Some('0'..='9' | '\u{b9}' | '\u{b2}' | '\u{b3}'), None))
}

/// Port of `FileMenuViewModel.ValidateName`: not empty, not the name of a profile of `existing` (trimmed, without
/// case), and no character a Windows file name cannot have. Unlike C#, a name Windows would change or reserves is
/// refused too (see [`is_usable_file_name`]); the name is checked trimmed, as the callers use it.
pub fn validate_profile_name<S: AsRef<str>>(name: &str, existing: &[S]) -> Result<(), NameError> {
    if name.trim().is_empty() {
        return Err(NameError::Empty);
    }
    let name = name.trim().to_lowercase();
    if existing.iter().any(|other| other.as_ref().to_lowercase() == name) {
        return Err(NameError::Taken);
    }
    if name.chars().any(is_invalid_file_name_char) || !is_usable_file_name(&name) {
        return Err(NameError::InvalidCharacters);
    }
    Ok(())
}

/// Port of `FileMenuViewModel.GetFreeName`: `suggestion` with every invalid character replaced by `-` and trimmed,
/// then " (2)", " (3)" ... (up to 999) appended while the name is taken.
pub fn free_profile_name<S: AsRef<str>>(suggestion: &str, existing: &[S]) -> String {
    let name: String = suggestion.chars().map(|c| if is_invalid_file_name_char(c) { '-' } else { c }).collect();
    let name = name.trim().to_string();
    if name.is_empty() || validate_profile_name(&name, existing).is_ok() {
        return name;
    }
    (2..1000)
        .map(|i| format!("{name} ({i})"))
        .find(|candidate| validate_profile_name(candidate, existing).is_ok())
        .unwrap_or(name)
}

/// Port of `Operations.ValidateClientSaveName` (onboarding): not empty, not an existing client save (exact name),
/// no invalid character. Unlike the profile menu the name is neither trimmed nor compared without case. Unlike C#, a
/// name Windows would change or reserves is refused too, checked trimmed as the caller stores it.
pub fn validate_client_save_name<S: AsRef<str>>(name: &str, existing: &[S]) -> Result<(), NameError> {
    if name.trim().is_empty() {
        return Err(NameError::Empty);
    }
    if existing.iter().any(|other| other.as_ref() == name) {
        return Err(NameError::Taken);
    }
    if name.chars().any(is_invalid_file_name_char) || !is_usable_file_name(name.trim()) {
        return Err(NameError::InvalidCharacters);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validation() {
        let existing = ["Default", "Server a-b"];
        assert_eq!(validate_profile_name("  ", &existing), Err(NameError::Empty));
        assert_eq!(validate_profile_name(" default ", &existing), Err(NameError::Taken));
        assert_eq!(validate_profile_name("a/b", &existing), Err(NameError::InvalidCharacters));
        assert_eq!(validate_profile_name("a:b", &existing), Err(NameError::InvalidCharacters));
        assert_eq!(validate_profile_name("Exiles 3.0", &existing), Ok(()));
        assert_eq!(validate_client_save_name("default", &existing), Ok(()));
        assert_eq!(validate_client_save_name("Default", &existing), Err(NameError::Taken));
    }

    #[test]
    fn free_names() {
        // ProfileMenuChecks: "The name dialog suggests a valid free name".
        assert_eq!(free_profile_name("Server a/b", &["Server a-b"]), "Server a-b (2)");
        assert_eq!(free_profile_name("Server a/b", &["Server a-b", "server A-B (2)"]), "Server a-b (3)");
        assert_eq!(free_profile_name(" New ", &["Other"]), "New");
        assert_eq!(free_profile_name("Server 1.2.3.4:7777", &[] as &[&str]), "Server 1.2.3.4-7777");
        assert_eq!(free_profile_name("///", &["---"]), "--- (2)");
        assert_eq!(free_profile_name("", &["x"]), "");
        // A name Windows would change or reserves gets a number, which makes it usable.
        assert_eq!(free_profile_name("CON", &[] as &[&str]), "CON (2)");
        assert_eq!(free_profile_name("Mods.", &[] as &[&str]), "Mods. (2)");
    }

    #[test]
    fn names_windows_would_change_or_reserves_are_refused() {
        let none: [&str; 0] = [];
        for name in [".", "..", " .. ", "...", "Mods.", "Mods. ", "con", "NUL", "Aux", "prn", "COM1", "lpt9", "COM0"] {
            assert_eq!(validate_profile_name(name, &none), Err(NameError::InvalidCharacters), "{name:?}");
        }
        for name in ["nul.backup", "CON .x", "com\u{b9}", "LPT\u{b3}", "CONIN$", "conout$"] {
            assert_eq!(validate_profile_name(name, &none), Err(NameError::InvalidCharacters), "{name:?}");
        }
        for name in ["..", "Save.", "CON", "com3"] {
            assert_eq!(validate_client_save_name(name, &none), Err(NameError::InvalidCharacters), "{name:?}");
        }
        // Not reserved: a device name inside a longer name, other numbers, dots inside the name.
        for name in ["Console", "CON (2)", "COM10", "LPT", "NULL", "My.Mods", ".hidden", " Mods ", "Exiles 3.0"] {
            assert_eq!(validate_profile_name(name, &none), Ok(()), "{name:?}");
        }
        assert_eq!(validate_client_save_name("Save ", &none), Ok(()), "the caller trims the name");
    }
}
