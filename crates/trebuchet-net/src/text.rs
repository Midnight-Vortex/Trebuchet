//! Small text helpers that reproduce .NET string semantics the C# code relies on (UTF-16 lengths, ordinal
//! case-insensitive comparisons).

use std::cmp::Ordering;

/// Length in UTF-16 code units, like .NET `string.Length`.
pub(crate) fn utf16_len(text: &str) -> usize {
    text.chars().map(char::len_utf16).sum()
}

/// Byte index of the first ASCII case-insensitive occurrence of `needle` (ASCII only) in `haystack`, like
/// `IndexOf(needle, StringComparison.OrdinalIgnoreCase)` for the ASCII needles the C# code uses.
pub(crate) fn find_ascii_ignore_case(haystack: &str, needle: &str) -> Option<usize> {
    let (hay, pattern) = (haystack.as_bytes(), needle.as_bytes());
    if pattern.is_empty() {
        return Some(0);
    }
    if pattern.len() > hay.len() {
        return None;
    }
    // A match starts on an ASCII byte (the needle is ASCII), so the index is always a char boundary.
    (0..=hay.len() - pattern.len()).find(|&start| hay[start..start + pattern.len()].eq_ignore_ascii_case(pattern))
}

/// `Contains(needle, StringComparison.OrdinalIgnoreCase)` for an ASCII needle.
pub(crate) fn contains_ascii_ignore_case(haystack: &str, needle: &str) -> bool {
    find_ascii_ignore_case(haystack, needle).is_some()
}

/// `StartsWith(prefix, StringComparison.OrdinalIgnoreCase)` for an ASCII prefix.
pub(crate) fn starts_with_ascii_ignore_case(text: &str, prefix: &str) -> bool {
    text.len() >= prefix.len() && text.as_bytes()[..prefix.len()].eq_ignore_ascii_case(prefix.as_bytes())
}

/// Key for `StringComparer.OrdinalIgnoreCase`: every character mapped to its simple upper case (a character whose
/// upper case has several characters, like 'ß', stays as it is, as in .NET).
pub(crate) fn fold_ignore_case(text: &str) -> String {
    text.chars()
        .map(|c| {
            let mut upper = c.to_uppercase();
            match (upper.next(), upper.next()) {
                (Some(single), None) => single,
                _ => c,
            }
        })
        .collect()
}

/// `StringComparer.OrdinalIgnoreCase.Compare`: folded strings compared by UTF-16 code units.
pub(crate) fn cmp_ordinal_ignore_case(a: &str, b: &str) -> Ordering {
    fold_ignore_case(a).encode_utf16().cmp(fold_ignore_case(b).encode_utf16())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf16_length_counts_surrogate_pairs() {
        assert_eq!(utf16_len("abc"), 3);
        assert_eq!(utf16_len("Grüße"), 5);
        assert_eq!(utf16_len("😀"), 2);
    }

    #[test]
    fn ascii_ignore_case_search() {
        assert_eq!(find_ascii_ignore_case("xx JOIN Succeeded: a", "join succeeded:"), Some(3));
        assert_eq!(find_ascii_ignore_case("Grüße join succeeded:", "Join succeeded:"), Some(8));
        assert_eq!(find_ascii_ignore_case("short", "longer needle"), None);
        assert!(contains_ascii_ignore_case("Mounting MOD PAK file", "mod pak"));
        assert!(starts_with_ascii_ignore_case("logmodmanager", "LogMod"));
        assert!(!starts_with_ascii_ignore_case("Log", "LogMod"));
    }

    #[test]
    fn ordinal_ignore_case() {
        assert_eq!(fold_ignore_case("Grüße"), "GRÜßE");
        assert_eq!(cmp_ordinal_ignore_case("alpha", "BETA"), Ordering::Less);
        assert_eq!(cmp_ordinal_ignore_case("Conan", "conan"), Ordering::Equal);
    }
}
