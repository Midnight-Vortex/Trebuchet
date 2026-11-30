//! Versions of Trebuchet (port of `tot-lib/AppVersion.cs` and `ProcessUtil.GetStringVersion`).

use regex::Regex;
use std::cmp::Ordering;
use std::fmt;
use std::sync::LazyLock;

/// A four part version. A part missing from a release name is `-1`, so `0.9.39` is older than `0.9.39.0`; the
/// version of the running program always has four parts (missing ones are 0, like a Windows file version).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AppVersion {
    /// First number.
    pub major: i32,
    /// Second number.
    pub minor: i32,
    /// Third number, `-1` when missing.
    pub build: i32,
    /// Fourth number, `-1` when missing.
    pub revision: i32,
}

impl AppVersion {
    /// `AppVersion.Default`: 1.0.0.0.
    pub const DEFAULT: AppVersion = AppVersion::new(1, 0, 0, 0);

    /// A version from its four parts.
    pub const fn new(major: i32, minor: i32, build: i32, revision: i32) -> Self {
        Self { major, minor, build, revision }
    }

    /// Reads a version out of a label such as a release name (`new AppVersion(string)`): the first match of
    /// `v?X.Y[.Z[.W]]` anywhere in the text. Missing or unreadable parts are `-1`.
    pub fn parse(label: &str) -> Self {
        static PATTERN: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"[vV]?([0-9]+)\.([0-9]+)(?:\.([0-9]+))?(?:\.([0-9]+))?").expect("valid version pattern")
        });
        let Some(captures) = PATTERN.captures(label) else { return Self::new(-1, -1, -1, -1) };
        let part = |index: usize| captures.get(index).and_then(|m| m.as_str().parse::<i32>().ok()).unwrap_or(-1);
        Self::new(part(1), part(2), part(3), part(4))
    }

    /// The version of a program from its package version (`0.9.39` → 0.9.39.0): missing parts are 0, like the
    /// Windows file version the C# version reads (`ProcessUtil.GetAppVersion`).
    pub fn from_package_version(version: &str) -> Self {
        let parsed = Self::parse(version);
        Self::new(parsed.major.max(0), parsed.minor.max(0), parsed.build.max(0), parsed.revision.max(0))
    }

    /// `ProcessUtil.GetStringVersion` (`TrebuchetApp.VersionHeader`): the four numbers, plus ` [Dev]` in debug builds.
    pub fn to_header(&self) -> String {
        let tag = if cfg!(debug_assertions) { " [Dev]" } else { "" };
        format!("{self}{tag}")
    }
}

impl Default for AppVersion {
    fn default() -> Self {
        Self::DEFAULT
    }
}

impl Ord for AppVersion {
    /// `CompareTo`: part by part, `-1` (missing) before 0.
    fn cmp(&self, other: &Self) -> Ordering {
        (self.major, self.minor, self.build, self.revision).cmp(&(
            other.major,
            other.minor,
            other.build,
            other.revision,
        ))
    }
}

impl PartialOrd for AppVersion {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl fmt::Display for AppVersion {
    /// Four numbers, missing parts as 0 (`ToString`).
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}.{}", self.major.max(0), self.minor.max(0), self.build.max(0), self.revision.max(0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_names_are_read_like_csharp() {
        assert_eq!(AppVersion::parse("v0.9.40"), AppVersion::new(0, 9, 40, -1));
        assert_eq!(AppVersion::parse("Trebuchet 1.2"), AppVersion::new(1, 2, -1, -1));
        assert_eq!(AppVersion::parse("V2.0.1.7 beta"), AppVersion::new(2, 0, 1, 7));
        assert_eq!(AppVersion::parse("no version"), AppVersion::new(-1, -1, -1, -1));
        assert_eq!(AppVersion::parse(""), AppVersion::new(-1, -1, -1, -1));
        // Too large for an int: that part is -1 (int.TryParse).
        assert_eq!(AppVersion::parse("v1.99999999999"), AppVersion::new(1, -1, -1, -1));
    }

    #[test]
    fn comparison_is_part_by_part() {
        let current = AppVersion::from_package_version("0.9.39");
        assert_eq!(current, AppVersion::new(0, 9, 39, 0));
        assert!(AppVersion::parse("v0.9.40") > current);
        assert!(AppVersion::parse("v0.9.39") < current, "a missing part counts as -1");
        assert!(AppVersion::parse("v0.9.39.1") > current);
        assert!(AppVersion::parse("v0.10") > current);
        assert!(AppVersion::parse("v0.9.38.9") < current);
        assert!(AppVersion::parse("garbage") < current);
    }

    #[test]
    fn versions_print_four_numbers() {
        assert_eq!(AppVersion::parse("v0.9").to_string(), "0.9.0.0");
        assert_eq!(AppVersion::DEFAULT.to_string(), "1.0.0.0");
        assert!(AppVersion::new(0, 9, 39, 0).to_header().starts_with("0.9.39.0"));
    }
}
