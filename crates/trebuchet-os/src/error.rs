//! Error helpers. The C# version throws `IOException`s with a message and the Win32 error as inner exception; here
//! the message wraps the original [`io::Error`], whose operating system code stays reachable with [`os_error_code`].

use std::fmt;
use std::io;

/// An error with the message of the C# version in front of the original error.
#[derive(Debug)]
struct Context {
    message: String,
    source: io::Error,
}

impl fmt::Display for Context {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", self.message, self.source)
    }
}

impl std::error::Error for Context {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.source)
    }
}

/// Puts `message` in front of `source` and keeps its kind (`new IOException(message, inner)`).
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn context(message: impl Into<String>, source: io::Error) -> io::Error {
    io::Error::new(source.kind(), Context { message: message.into(), source })
}

/// The error for a feature that only exists on Windows (`PlatformNotSupportedException`, `NotImplementedException`).
pub(crate) fn unsupported(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::Unsupported, format!("{what} is not supported on this system"))
}

/// The operating system error code (Win32 error on Windows, `errno` elsewhere) of `error`, also when this crate put a
/// message in front of it.
pub fn os_error_code(error: &io::Error) -> Option<i32> {
    error.raw_os_error().or_else(|| error.get_ref()?.downcast_ref::<Context>()?.source.raw_os_error())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn context_keeps_kind_message_and_code() {
        let error = context("Unable to open reparse point.", io::Error::from_raw_os_error(5));
        assert_eq!(error.kind(), io::Error::from_raw_os_error(5).kind());
        assert!(error.to_string().starts_with("Unable to open reparse point. "));
        assert_eq!(os_error_code(&error), Some(5));
        assert_eq!(os_error_code(&io::Error::other("plain")), None);
    }

    #[test]
    fn unsupported_names_the_feature() {
        let error = unsupported("DPAPI");
        assert_eq!(error.kind(), io::ErrorKind::Unsupported);
        assert_eq!(error.to_string(), "DPAPI is not supported on this system");
    }
}
