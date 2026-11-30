//! Texts of errors and of the Discord library for the log of Trebuchet (port of `DiscordNetLog.cs`). Errors are never
//! handed to the logger as objects: only their messages, each passed through the redactor, so a token in any of them can
//! not reach a log file.

use crate::token::redactor;
use crate::util::cut_utf16;
use std::error::Error;

const MAX_DEPTH: usize = 6;
const MAX_LENGTH: usize = 2000;

/// The message of an error and of its sources, as one clean line without secrets (`DiscordNetLog.Describe`).
pub fn describe_error(error: &(dyn Error + 'static)) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    let mut depth = 0;
    while let Some(inner) = source {
        if depth >= MAX_DEPTH || text.len() >= MAX_LENGTH {
            break;
        }
        text.push_str(" -> ");
        text.push_str(&inner.to_string());
        source = inner.source();
        depth += 1;
    }
    clean_line(&text)
}

/// A message of the Discord library as one clean line (`DiscordNetLog.Format`): `source: message`.
pub fn format_library_line(source: &str, message: &str) -> String {
    clean_line(&format!("{source}: {message}"))
}

/// Redacted before it is cut: a cut through a token could leave a part the pattern no longer finds.
pub fn clean_line(text: &str) -> String {
    let redacted = redactor::redact(Some(text)).replace("\r\n", " ").replace(['\r', '\n'], " ");
    cut_utf16(&redacted, MAX_LENGTH).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fmt;

    #[derive(Debug)]
    struct Outer(Inner);
    #[derive(Debug)]
    struct Inner(String);

    impl fmt::Display for Outer {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("login failed")
        }
    }
    impl fmt::Display for Inner {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str(&self.0)
        }
    }
    impl Error for Outer {
        fn source(&self) -> Option<&(dyn Error + 'static)> {
            Some(&self.0)
        }
    }
    impl Error for Inner {}

    #[test]
    fn errors_are_one_line_without_token() {
        let token = crate::token::tests::sample_token();
        let error = Outer(Inner(format!("bad token\n{token}")));
        let text = describe_error(&error);
        assert_eq!(text, format!("login failed -> bad token {}", redactor::REPLACEMENT));
        assert!(!format_library_line("Gateway", &format!("x {token}")).contains(&token));
        assert_eq!(clean_line(&"a".repeat(3000)).len(), MAX_LENGTH);
    }
}
