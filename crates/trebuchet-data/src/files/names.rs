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
    /// A character a file name cannot have (`ErrorNameInvalidCharacters`).
    #[error("The name contains characters a file name cannot have")]
    InvalidCharacters,
}

/// Port of `FileMenuViewModel.ValidateName`: not empty, not the name of a profile of `existing` (trimmed, without
/// case), and no character a Windows file name cannot have.
pub fn validate_profile_name<S: AsRef<str>>(name: &str, existing: &[S]) -> Result<(), NameError> {
    if name.trim().is_empty() {
        return Err(NameError::Empty);
    }
    let name = name.trim().to_lowercase();
    if existing.iter().any(|other| other.as_ref().to_lowercase() == name) {
        return Err(NameError::Taken);
    }
    if name.chars().any(is_invalid_file_name_char) {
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
/// no invalid character. Unlike the profile menu the name is neither trimmed nor compared without case.
pub fn validate_client_save_name<S: AsRef<str>>(name: &str, existing: &[S]) -> Result<(), NameError> {
    if name.trim().is_empty() {
        return Err(NameError::Empty);
    }
    if existing.iter().any(|other| other.as_ref() == name) {
        return Err(NameError::Taken);
    }
    if name.chars().any(is_invalid_file_name_char) {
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
    }
}
