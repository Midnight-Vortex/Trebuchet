//! Path rules of the C# version: `Path.GetFullPath`, `Path.TrimEndingDirectorySeparator` and the
//! directory-boundary-safe prefix tests (`Launcher.IsProcessUnderClientInstall`, `AppSetup.TryGetInstanceIndexFromPath`,
//! the overlap check of `DirectoryCopy`).

use std::io;
use std::path::{Component, Path, PathBuf};

/// How two paths are compared.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaseRule {
    /// Case-insensitive on Windows, exact elsewhere (`OperatingSystem.IsWindows() ? OrdinalIgnoreCase : Ordinal`).
    Platform,
    /// Always case-insensitive (`StringComparison.OrdinalIgnoreCase`).
    IgnoreCase,
    /// Always exact (`StringComparison.Ordinal`).
    Exact,
}

impl CaseRule {
    fn ignores_case(self) -> bool {
        match self {
            Self::Platform => cfg!(windows),
            Self::IgnoreCase => true,
            Self::Exact => false,
        }
    }
}

/// Absolute path without `.` and `..` and without trailing separator, built without touching the file system
/// (`Path.GetFullPath` followed by `TrimEndingDirectorySeparator`): links are not resolved, a relative path is taken
/// from the current directory.
pub fn full_path(path: &Path) -> io::Result<PathBuf> {
    let absolute = std::path::absolute(path)?;
    let mut normalized = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if matches!(normalized.components().next_back(), Some(Component::Normal(_))) {
                    normalized.pop();
                }
            }
            other => normalized.push(other.as_os_str()),
        }
    }
    Ok(normalized)
}

/// Both paths name the same entry (full paths compared with `rule`).
pub fn paths_equal(a: &Path, b: &Path, rule: CaseRule) -> bool {
    match (full_path(a), full_path(b)) {
        (Ok(a), Ok(b)) => text_eq(&path_text(&a), &path_text(&b), rule),
        _ => false,
    }
}

/// `path` is `root` or lies below it, on a directory boundary: `C:\Games\Conan Exiles UE4` is not below
/// `C:\Games\Conan Exiles` (`Launcher.IsProcessUnderClientInstall`). Unusable paths are never below anything.
pub fn is_same_or_under(path: &Path, root: &Path, rule: CaseRule) -> bool {
    let (Ok(path), Ok(root)) = (full_path(path), full_path(root)) else {
        return false;
    };
    let path = path_text(&path);
    let root = path_text(&root);
    let root = trim_separators(&root);
    if text_eq(&path, root, rule) {
        return true;
    }
    let prefix = format!("{root}{}", std::path::MAIN_SEPARATOR);
    text_starts_with(&path, &prefix, rule)
}

/// The two folders are the same or one contains the other (the overlap check of `DirectoryCopy.CopyCore`, case-
/// insensitive on Windows only).
pub fn overlaps(a: &Path, b: &Path) -> bool {
    is_same_or_under(a, b, CaseRule::Platform) || is_same_or_under(b, a, CaseRule::Platform)
}

fn path_text(path: &Path) -> String {
    path.as_os_str().to_string_lossy().into_owned()
}

/// `TrimEnd('\\', '/')` that keeps a root such as `/` (it becomes empty only for the root itself, as in C#).
fn trim_separators(text: &str) -> &str {
    text.trim_end_matches(['\\', '/'])
}

/// One character of `StringComparison.OrdinalIgnoreCase`: a simple, one-to-one upper-case mapping.
fn fold(c: char) -> char {
    let mut upper = c.to_uppercase();
    match (upper.next(), upper.next()) {
        (Some(single), None) => single,
        _ => c,
    }
}

fn text_eq(a: &str, b: &str, rule: CaseRule) -> bool {
    if !rule.ignores_case() {
        return a == b;
    }
    a.chars().map(fold).eq(b.chars().map(fold))
}

fn text_starts_with(text: &str, prefix: &str, rule: CaseRule) -> bool {
    if !rule.ignores_case() {
        return text.starts_with(prefix);
    }
    let mut chars = text.chars();
    prefix.chars().all(|p| chars.next().is_some_and(|c| fold(c) == fold(p)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root() -> PathBuf {
        if cfg!(windows) { PathBuf::from(r"C:\Games") } else { PathBuf::from("/games") }
    }

    #[test]
    fn full_path_removes_dots_and_trailing_separators() {
        let base = root();
        let messy = base.join("a").join(".").join("b").join("..").join("c");
        assert_eq!(full_path(&messy).unwrap(), base.join("a").join("c"));
        let trailing = PathBuf::from(format!("{}{}", base.join("a").display(), std::path::MAIN_SEPARATOR));
        assert_eq!(full_path(&trailing).unwrap(), base.join("a"));
        assert!(full_path(Path::new("relative")).unwrap().is_absolute());
    }

    #[test]
    fn under_root_respects_directory_boundaries() {
        let client = root().join("Conan Exiles");
        let rule = CaseRule::IgnoreCase;
        assert!(is_same_or_under(&client, &client, rule));
        assert!(is_same_or_under(&client.join("ConanSandbox").join("Binaries"), &client, rule));
        assert!(!is_same_or_under(&root().join("Conan Exiles UE4").join("x.exe"), &client, rule));
        assert!(!is_same_or_under(&root(), &client, rule));
        assert!(is_same_or_under(&client.join("..").join("Conan Exiles").join("a"), &client, rule));
    }

    #[test]
    fn case_rules() {
        let client = root().join("Conan Exiles");
        let upper = root().join("CONAN EXILES").join("bin.exe");
        assert!(is_same_or_under(&upper, &client, CaseRule::IgnoreCase));
        assert!(!is_same_or_under(&upper, &client, CaseRule::Exact));
        assert_eq!(is_same_or_under(&upper, &client, CaseRule::Platform), cfg!(windows));
        assert!(paths_equal(&client.join("A.EXE"), &client.join("a.exe"), CaseRule::IgnoreCase));
        assert!(!paths_equal(&client.join("A.EXE"), &client.join("a.exe"), CaseRule::Exact));
        // Ordinal ignore case maps one character to one character: "ß" stays "ß".
        assert!(text_eq("straße", "STRAßE", CaseRule::IgnoreCase));
        assert!(!text_eq("strasse", "STRAßE", CaseRule::IgnoreCase));
    }

    #[test]
    fn overlap_in_both_directions() {
        let source = root().join("source");
        assert!(overlaps(&source, &source));
        assert!(overlaps(&source, &source.join("child")));
        assert!(overlaps(&source, &root()));
        assert!(!overlaps(&source, &root().join("source-copy")));
        assert!(!overlaps(&source, &root().join("target")));
    }

    #[test]
    fn root_folder_contains_everything() {
        let top = if cfg!(windows) { PathBuf::from(r"C:\") } else { PathBuf::from("/") };
        assert!(is_same_or_under(&root().join("x"), &top, CaseRule::Platform));
    }
}
