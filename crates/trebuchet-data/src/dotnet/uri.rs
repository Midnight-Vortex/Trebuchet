//! `Uri.EscapeDataString`, `Uri.UnescapeDataString` and the parts of `new Uri(text)` the profile references use.

/// Port of `Uri.EscapeDataString`: everything but the unreserved characters of RFC 3986 (`A-Z a-z 0-9 - _ . ~`)
/// is written as `%XX` of its UTF-8 bytes, with upper case hex digits.
pub fn escape_data_string(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// Port of `Uri.UnescapeDataString`: `%XX` sequences are decoded as UTF-8. A sequence that is no valid UTF-8 (or an
/// incomplete `%`) stays as it is.
pub fn unescape_data_string(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] != b'%' {
            let next = text[index..].find('%').map_or(bytes.len(), |offset| index + offset);
            out.push_str(&text[index..next]);
            index = next;
            continue;
        }
        // A run of escaped bytes is decoded together: one character can take several of them.
        let start = index;
        let mut decoded = Vec::new();
        while index + 2 < bytes.len() && bytes[index] == b'%' {
            match (hex_value(bytes[index + 1]), hex_value(bytes[index + 2])) {
                (Some(high), Some(low)) => {
                    decoded.push(high * 16 + low);
                    index += 3;
                }
                _ => break,
            }
        }
        if decoded.is_empty() {
            out.push('%');
            index = start + 1;
            continue;
        }
        match String::from_utf8(decoded) {
            Ok(value) => out.push_str(&value),
            Err(_) => out.push_str(&text[start..index]),
        }
    }
    out
}

/// The parts of an absolute URI of the form `scheme://host/segment/segment...` the references are made of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AbsoluteUri {
    /// Scheme in lower case (`Uri.Scheme`).
    pub scheme: String,
    /// Host in lower case without user and port (`Uri.Host`).
    pub host: String,
    /// The path segments, still escaped and without their `/`. `Uri.Segments[i]` is `segments[i - 1]`.
    pub segments: Vec<String>,
}

/// Reads `text` as an absolute hierarchical URI like `new Uri(text)` does for `trebuchet://mods/Name`.
/// `None` for anything else (a plain profile name, a Windows path), where the C# constructor threw or gave
/// a URI without host.
pub fn parse_absolute(text: &str) -> Option<AbsoluteUri> {
    let text = text.trim();
    let colon = text.find(':')?;
    let scheme = &text[..colon];
    let mut scheme_chars = scheme.chars();
    if !scheme_chars.next()?.is_ascii_alphabetic()
        || !scheme_chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
    {
        return None;
    }
    let rest = text[colon + 1..].strip_prefix("//")?;
    let rest = &rest[..rest.find(['?', '#']).unwrap_or(rest.len())];
    let (authority, path) = match rest.find('/') {
        Some(index) => (&rest[..index], &rest[index..]),
        None => (rest, ""),
    };
    let host = authority.rsplit('@').next().unwrap_or_default();
    let host = match host.rfind(':') {
        Some(index) if !host.ends_with(']') => &host[..index],
        _ => host,
    };
    let mut segments: Vec<String> = path.strip_prefix('/').unwrap_or(path).split('/').map(str::to_string).collect();
    if segments.last().is_some_and(String::is_empty) {
        segments.pop();
    }
    Some(AbsoluteUri { scheme: scheme.to_ascii_lowercase(), host: host.to_ascii_lowercase(), segments })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escape_like_dotnet() {
        assert_eq!(escape_data_string("My List (2)"), "My%20List%20%282%29");
        assert_eq!(escape_data_string("Exiles 3.0~_-"), "Exiles%203.0~_-");
        assert_eq!(escape_data_string("Größe"), "Gr%C3%B6%C3%9Fe");
    }

    #[test]
    fn unescape_like_dotnet() {
        assert_eq!(unescape_data_string("My%20List%20%282%29"), "My List (2)");
        assert_eq!(unescape_data_string("Gr%C3%B6%C3%9Fe"), "Größe");
        assert_eq!(unescape_data_string("100%"), "100%");
        assert_eq!(unescape_data_string("%zz%41"), "%zzA");
        assert_eq!(unescape_data_string("%C3"), "%C3");
        for name in ["a b", "ü%", "x/y", "Exiles 3.0"] {
            assert_eq!(unescape_data_string(&escape_data_string(name)), name);
        }
    }

    #[test]
    fn parse_references() {
        let uri = parse_absolute("trebuchet://mods/My%20List").unwrap();
        assert_eq!(uri.scheme, "trebuchet");
        assert_eq!(uri.host, "mods");
        assert_eq!(uri.segments, ["My%20List"]);
        let uri = parse_absolute("TREBUCHET://Sync/Name/Conn/").unwrap();
        assert_eq!((uri.scheme.as_str(), uri.host.as_str()), ("trebuchet", "sync"));
        assert_eq!(uri.segments, ["Name", "Conn"]);
        assert!(parse_absolute("trebuchet://mods").unwrap().segments.is_empty());
        assert!(parse_absolute("trebuchet://mods/").unwrap().segments.is_empty());
        assert_eq!(parse_absolute("Default"), None);
        assert_eq!(parse_absolute(r"C:\Users\x"), None);
        assert_eq!(parse_absolute("http://user@host:80/a?b#c").unwrap().segments, ["a"]);
    }
}
