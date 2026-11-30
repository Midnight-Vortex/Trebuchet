//! The .NET formatting and parsing rules the C# INI code relies on, so values read and written stay identical.

/// `bool.ToString()`: `"True"` or `"False"`, the form the C# code writes into most INI keys.
pub fn bool_str(value: bool) -> &'static str {
    if value { "True" } else { "False" }
}

/// `bool.TryParse`: `true`/`false` in any letter case, surrounding white space and NUL characters ignored.
pub fn parse_bool(text: &str) -> Option<bool> {
    let trimmed = text.trim_matches(|c: char| c.is_whitespace() || c == '\0');
    if trimmed.eq_ignore_ascii_case("true") {
        Some(true)
    } else if trimmed.eq_ignore_ascii_case("false") {
        Some(false)
    } else {
        None
    }
}

/// `int.TryParse` with `NumberStyles.Integer`: optional white space (space, tab to carriage return) around an
/// optional sign and ASCII digits; trailing NUL characters are accepted; values outside `i32` fail.
pub fn parse_int(text: &str) -> Option<i32> {
    let is_white = |c: char| c == ' ' || ('\t'..='\r').contains(&c);
    let text = text.trim_start_matches(is_white);
    let (negative, digits) = match text.as_bytes().first() {
        Some(b'-') => (true, &text[1..]),
        Some(b'+') => (false, &text[1..]),
        _ => (false, text),
    };
    let end = digits.find(|c: char| !c.is_ascii_digit()).unwrap_or(digits.len());
    if end == 0 {
        return None;
    }
    let rest = digits[end..].trim_start_matches(is_white);
    if !rest.chars().all(|c| c == '\0') {
        return None;
    }
    let mut value: i64 = 0;
    for digit in digits[..end].bytes() {
        value = value * 10 + i64::from(digit - b'0');
        if value > i64::from(i32::MAX) + 1 {
            return None;
        }
    }
    i32::try_from(if negative { -value } else { value }).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bool_like_dotnet() {
        assert_eq!(bool_str(true), "True");
        assert_eq!(bool_str(false), "False");
        assert_eq!(parse_bool("True"), Some(true));
        assert_eq!(parse_bool(" false \0"), Some(false));
        assert_eq!(parse_bool("TRUE"), Some(true));
        assert_eq!(parse_bool("1"), None);
        assert_eq!(parse_bool("yes"), None);
        assert_eq!(parse_bool(""), None);
    }

    #[test]
    fn int_like_dotnet() {
        assert_eq!(parse_int("7777"), Some(7777));
        assert_eq!(parse_int(" 7790 "), Some(7790));
        assert_eq!(parse_int("+12"), Some(12));
        assert_eq!(parse_int("-12"), Some(-12));
        assert_eq!(parse_int("270150"), Some(270_150));
        assert_eq!(parse_int("2147483647"), Some(i32::MAX));
        assert_eq!(parse_int("-2147483648"), Some(i32::MIN));
        assert_eq!(parse_int("2147483648"), None);
        assert_eq!(parse_int("0000000000000000012"), Some(12));
        assert_eq!(parse_int("12\0"), Some(12));
        assert_eq!(parse_int("1 2"), None);
        assert_eq!(parse_int("7,777"), None);
        assert_eq!(parse_int("0x10"), None);
        assert_eq!(parse_int("- 1"), None);
        assert_eq!(parse_int(""), None);
        assert_eq!(parse_int("+"), None);
        // Only ASCII digits and ASCII white space, as with the invariant number format.
        assert_eq!(parse_int("\u{00A0}12"), None);
        assert_eq!(parse_int("١٢"), None);
    }
}
