//! String comparisons of .NET the profile rules rely on.

use std::cmp::Ordering;

/// Upper case of one character when it maps to exactly one character (the simple case mapping .NET uses for
/// `OrdinalIgnoreCase`), else the character itself.
fn simple_upper(c: char) -> char {
    let mut upper = c.to_uppercase();
    match (upper.next(), upper.next()) {
        (Some(u), None) => u,
        _ => c,
    }
}

/// `string.Equals(a, b, StringComparison.OrdinalIgnoreCase)`.
pub fn eq_ignore_case(a: &str, b: &str) -> bool {
    a.chars().map(simple_upper).eq(b.chars().map(simple_upper))
}

/// Order of names in a folder listing on Windows (NTFS sorts by the upper case of the names). Used where the C#
/// code took the first entry of `Directory.GetDirectories`/`GetFiles`.
pub fn cmp_ignore_case(a: &str, b: &str) -> Ordering {
    a.chars().map(simple_upper).cmp(b.chars().map(simple_upper)).then_with(|| a.cmp(b))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ordinal_ignore_case() {
        assert!(eq_ignore_case("trebuchet://mods/Größe", "TREBUCHET://MODS/GRÖßE"));
        assert!(!eq_ignore_case("a", "ab"));
        let mut names = vec!["beta", "Alpha", "_x", "alpha2"];
        names.sort_by(|a, b| cmp_ignore_case(a, b));
        assert_eq!(names, ["Alpha", "alpha2", "beta", "_x"]);
    }
}
