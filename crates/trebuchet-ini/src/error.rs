//! Errors of the INI layer.

use std::io;
use std::path::{Path, PathBuf};

/// Everything that can go wrong while reading, editing or writing an INI file.
///
/// The C# code throws in these cases (`ArgumentException` from Yuu.Ini and `ConsoleHotkeySettings`, `IOException` from
/// the file layer); the launch or the save that needed the file then fails. Callers of this crate do the same with
/// the `Err`.
#[derive(Debug, thiserror::Error)]
pub enum IniError {
    /// A line that is neither a section, a parameter nor a comment (Yuu.Ini `IniParser.Parse`, which throws
    /// "The line '…' is not valid format.").
    #[error("line {line_number}: the line '{line}' is not valid format")]
    InvalidLine {
        /// 1-based number of the line.
        line_number: usize,
        /// The line as it was read.
        line: String,
    },
    /// A section name with `[` or `]` (Yuu.Ini `IniSection.Name` with Trebuchet's section regex).
    #[error("the section name '{0}' is not valid")]
    InvalidSectionName(String),
    /// A key without any character other than `;`, `=` and white space (Yuu.Ini `IniParameter.Key`).
    #[error("the parameter key '{0}' is not valid")]
    InvalidKey(String),
    /// A comment that does not start with `;` or `#` and is not blank (Yuu.Ini `IniComment.Value`).
    #[error("the comment '{0}' is not valid")]
    InvalidComment(String),
    /// An insert position behind the end of a section (`List<T>.Insert` throws `ArgumentOutOfRangeException`).
    #[error("index {index} is out of range: the section has {len} lines")]
    IndexOutOfRange {
        /// The requested position.
        index: usize,
        /// The number of lines (parameters and comments) of the section.
        len: usize,
    },
    /// A console hotkey that is not in [`crate::console_hotkey::SUPPORTED_KEYS`] (`ConsoleHotkeySettings.EnsureBinding`).
    #[error("unsupported console hotkey '{0}'")]
    UnsupportedHotkey(String),
    /// Reading, writing or moving a file failed.
    #[error("{}: {}", .path.display(), .source)]
    Io {
        /// The file or folder.
        path: PathBuf,
        /// The error of the operating system.
        source: io::Error,
    },
    /// A file could not be parsed (wraps [`IniError::InvalidLine`] with the path of the file).
    #[error("{}: {}", .path.display(), .source)]
    Parse {
        /// The INI file.
        path: PathBuf,
        /// What was wrong in it.
        source: Box<IniError>,
    },
}

impl IniError {
    /// Wraps an I/O error with the path it happened on.
    pub(crate) fn io(path: &Path, source: io::Error) -> Self {
        Self::Io { path: path.to_path_buf(), source }
    }
}
