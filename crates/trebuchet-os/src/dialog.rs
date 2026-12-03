//! Messages of a program that has no window to show them in (yet, or any more).

/// An error the user must see: a message box on Windows, a line on stderr elsewhere. Returns when it was read.
pub fn error_box(title: &str, text: &str) {
    #[cfg(windows)]
    crate::win::window::error_box(title, text);
    #[cfg(not(windows))]
    eprintln!("{title}: {text}");
}
