//! Path rules of `System.IO.Path` on Windows, applied to strings.
//!
//! Profile names, mod paths and log lines come from Windows: `\` and `/` both separate folders and `C:` starts a
//! path, on every platform. Only the text is looked at, the file system is never touched.

/// True for `\` and `/` (`PathInternal.IsDirectorySeparator` on Windows).
pub fn is_separator(c: char) -> bool {
    c == '\\' || c == '/'
}

/// Length of the root of `path` (`PathInternal.GetRootLength` on Windows, without device paths):
/// `C:` is 2, `C:\` is 3, `\` is 1, `\\server\share` is the whole server and share.
pub fn root_length(path: &str) -> usize {
    let chars: Vec<char> = path.chars().take(3).collect();
    if chars.len() >= 2 && is_separator(chars[0]) && is_separator(chars[1]) {
        // UNC: \\server\share
        let rest = &path[2..];
        let mut separators = 0;
        for (index, c) in rest.char_indices() {
            if is_separator(c) {
                separators += 1;
                if separators == 2 {
                    return 2 + index;
                }
            }
        }
        return path.len();
    }
    if chars.first().is_some_and(|c| is_separator(*c)) {
        return 1;
    }
    if chars.len() >= 2 && chars[0].is_ascii_alphabetic() && chars[1] == ':' {
        return if chars.len() >= 3 && is_separator(chars[2]) { 3 } else { 2 };
    }
    0
}

/// Port of `Path.GetFileName`: the text after the last separator (or after the root).
pub fn file_name(path: &str) -> &str {
    let root = root_length(path);
    match path[root..].rfind(is_separator) {
        Some(index) => &path[root + index + 1..],
        None => &path[root..],
    }
}

/// Port of `Path.GetDirectoryName` without the separator normalisation: `None` for an empty path or a root,
/// `Some("")` for a bare file name. Separators at the end of the result are removed (`C:\a\\b` gives `C:\a`).
pub fn directory_name(path: &str) -> Option<&str> {
    if path.trim().is_empty() {
        return None;
    }
    let root = root_length(path);
    if path.len() <= root {
        return None;
    }
    let mut end = match path[root..].rfind(is_separator) {
        Some(index) => root + index,
        None => root,
    };
    while end > root && path[..end].ends_with(is_separator) {
        end -= 1;
    }
    Some(&path[..end])
}

/// Port of `Path.GetExtension`: the text from the last `.` of the file name, empty when the name ends with the dot
/// or has none.
pub fn extension(path: &str) -> &str {
    for (index, c) in path.char_indices().rev() {
        if c == '.' {
            return if index == path.len() - 1 { "" } else { &path[index..] };
        }
        if is_separator(c) {
            break;
        }
    }
    ""
}

/// Port of `Path.GetFileNameWithoutExtension`.
pub fn file_name_without_extension(path: &str) -> &str {
    let name = file_name(path);
    match name.rfind('.') {
        Some(index) => &name[..index],
        None => name,
    }
}

/// Characters a file name cannot have on Windows (`Path.GetInvalidFileNameChars()`): `"`, `<`, `>`, `|`, `:`, `*`, `?`,
/// `\`, `/` and the control characters U+0000 to U+001F. The Windows set is used on every platform because the
/// profiles must stay usable on Windows.
pub fn is_invalid_file_name_char(c: char) -> bool {
    matches!(c, '"' | '<' | '>' | '|' | ':' | '*' | '?' | '\\' | '/') || (c as u32) < 32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_and_directory_names() {
        assert_eq!(file_name(r"C:\mods\123\mod.pak"), "mod.pak");
        assert_eq!(file_name("mods/123/mod.pak"), "mod.pak");
        assert_eq!(file_name("C:foo"), "foo");
        assert_eq!(file_name("mod.pak"), "mod.pak");
        assert_eq!(file_name(r"C:\mods\"), "");
        assert_eq!(directory_name(r"C:\mods\123\mod.pak"), Some(r"C:\mods\123"));
        assert_eq!(directory_name(r"a\\b.pak"), Some("a"));
        assert_eq!(directory_name("mod.pak"), Some(""));
        assert_eq!(directory_name(r"C:\"), None);
        assert_eq!(directory_name(r"C:\x"), Some(r"C:\"));
        assert_eq!(directory_name(""), None);
        assert_eq!(directory_name(r"\\server\share\dir\x.pak"), Some(r"\\server\share\dir"));
    }

    #[test]
    fn extensions() {
        assert_eq!(extension("mod.pak"), ".pak");
        assert_eq!(extension("mod.PAK"), ".PAK");
        assert_eq!(extension("mod."), "");
        assert_eq!(extension(r"dir.v2\mod"), "");
        assert_eq!(extension("Exiles 3.0"), ".0");
        assert_eq!(file_name_without_extension(r"C:\a\Default.json"), "Default");
        assert_eq!(file_name_without_extension("a.b.json"), "a.b");
    }

    #[test]
    fn invalid_characters() {
        assert!(is_invalid_file_name_char('/'));
        assert!(is_invalid_file_name_char('\u{1F}'));
        assert!(!is_invalid_file_name_char('-'));
        assert!(!is_invalid_file_name_char(' '));
    }
}
