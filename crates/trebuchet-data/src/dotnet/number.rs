//! Number parsing as `ulong.TryParse(string)` / `long.TryParse(string)` do it (`NumberStyles.Integer`).

/// White space `NumberStyles.AllowLeadingWhite`/`AllowTrailingWhite` accept: U+0009 to U+000D and U+0020.
fn is_number_white(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\u{0B}' | '\u{0C}' | '\r' | ' ')
}

/// Splits sign and digits; `None` when the text is not `[ws][+|-]digits[ws]` with ASCII digits.
fn split_integer(text: &str) -> Option<(bool, &str)> {
    let trimmed = text.trim_matches(is_number_white);
    let (negative, digits) = match trimmed.as_bytes().first() {
        Some(b'+') => (false, &trimmed[1..]),
        Some(b'-') => (true, &trimmed[1..]),
        _ => (false, trimmed),
    };
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some((negative, digits))
}

/// Port of `ulong.TryParse(text, out id)`: surrounding white space and a sign are allowed, `-0` is 0, any other
/// negative number and overflow fail.
pub fn parse_u64(text: &str) -> Option<u64> {
    let (negative, digits) = split_integer(text)?;
    let value: u64 = digits.parse().ok()?;
    if negative && value != 0 { None } else { Some(value) }
}

/// Port of `long.TryParse(text, out value)` (`NumberStyles.Integer`).
pub fn parse_i64(text: &str) -> Option<i64> {
    let (negative, digits) = split_integer(text)?;
    if negative {
        let magnitude: u64 = digits.parse().ok()?;
        if magnitude == 1u64 << 63 { Some(i64::MIN) } else { i64::try_from(magnitude).ok().map(|v| -v) }
    } else {
        digits.parse().ok()
    }
}

/// Port of `ulong.TryParse(text, NumberStyles.None, CultureInfo.InvariantCulture, out id)`: ASCII digits only.
pub fn parse_u64_digits(text: &str) -> Option<u64> {
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ulong_try_parse_rules() {
        assert_eq!(parse_u64("123"), Some(123));
        assert_eq!(parse_u64(" 0123\r"), Some(123));
        assert_eq!(parse_u64("+5"), Some(5));
        assert_eq!(parse_u64("-0"), Some(0));
        assert_eq!(parse_u64("-1"), None);
        assert_eq!(parse_u64("18446744073709551616"), None);
        assert_eq!(parse_u64("1 2"), None);
        assert_eq!(parse_u64(""), None);
        assert_eq!(parse_u64("+"), None);
        assert_eq!(parse_u64("١٢"), None);
        assert_eq!(parse_i64("-9223372036854775808"), Some(i64::MIN));
        assert_eq!(parse_i64("-12"), Some(-12));
        assert_eq!(parse_i64("9223372036854775808"), None);
        assert_eq!(parse_u64_digits("+1"), None);
        assert_eq!(parse_u64_digits("42"), Some(42));
    }
}
