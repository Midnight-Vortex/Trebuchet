//! Reading and writing INI text the way the C# file layer does: byte order mark detection like .NET's
//! `StreamReader`, UTF-8 without BOM on save, and atomic replacement (`Tools.GetFileContent`, `Tools.SetFileContent`).

use crate::error::IniError;
use std::ffi::OsString;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// A text encoding .NET's `StreamReader` tells apart by its byte order mark (`detectEncodingFromByteOrderMarks`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TextEncoding {
    /// UTF-8 without byte order mark (also the guess when there is no mark).
    #[default]
    Utf8,
    /// UTF-8 with `EF BB BF`.
    Utf8Bom,
    /// UTF-16 little endian with `FF FE` (`Encoding.Unicode`, what Unreal writes for non-ASCII INI files).
    Utf16Le,
    /// UTF-16 big endian with `FE FF` (`Encoding.BigEndianUnicode`).
    Utf16Be,
    /// UTF-32 little endian with `FF FE 00 00` (`Encoding.UTF32`).
    Utf32Le,
    /// UTF-32 big endian with `00 00 FE FF`.
    Utf32Be,
}

impl TextEncoding {
    /// Encoding of `bytes` from its byte order mark, in the order of `StreamReader.DetectEncoding`
    /// (`FF FE 00 00` is UTF-32, not UTF-16 followed by a NUL character).
    pub fn detect(bytes: &[u8]) -> Self {
        match bytes {
            [0xFE, 0xFF, ..] => Self::Utf16Be,
            [0xFF, 0xFE, 0, 0, ..] => Self::Utf32Le,
            [0xFF, 0xFE, ..] => Self::Utf16Le,
            [0xEF, 0xBB, 0xBF, ..] => Self::Utf8Bom,
            [0, 0, 0xFE, 0xFF, ..] => Self::Utf32Be,
            _ => Self::Utf8,
        }
    }

    /// The byte order mark written before the text (`Encoding.GetPreamble()`), empty for [`TextEncoding::Utf8`].
    pub fn bom(self) -> &'static [u8] {
        match self {
            Self::Utf8 => &[],
            Self::Utf8Bom => &[0xEF, 0xBB, 0xBF],
            Self::Utf16Le => &[0xFF, 0xFE],
            Self::Utf16Be => &[0xFE, 0xFF],
            Self::Utf32Le => &[0xFF, 0xFE, 0, 0],
            Self::Utf32Be => &[0, 0, 0xFE, 0xFF],
        }
    }

    /// Byte order mark followed by the text (`File.WriteAllText(path, text, encoding)`).
    pub fn encode(self, text: &str) -> Vec<u8> {
        let mut bytes = self.bom().to_vec();
        match self {
            Self::Utf8 | Self::Utf8Bom => bytes.extend_from_slice(text.as_bytes()),
            Self::Utf16Le => bytes.extend(text.encode_utf16().flat_map(u16::to_le_bytes)),
            Self::Utf16Be => bytes.extend(text.encode_utf16().flat_map(u16::to_be_bytes)),
            Self::Utf32Le => bytes.extend(text.chars().flat_map(|c| u32::from(c).to_le_bytes())),
            Self::Utf32Be => bytes.extend(text.chars().flat_map(|c| u32::from(c).to_be_bytes())),
        }
        bytes
    }

    /// Decodes the bytes after the byte order mark; invalid sequences become U+FFFD like the replacement fallback of
    /// .NET's encodings.
    fn decode_lossy(self, body: &[u8]) -> String {
        match self {
            Self::Utf8 | Self::Utf8Bom => String::from_utf8_lossy(body).into_owned(),
            Self::Utf16Le | Self::Utf16Be => {
                let units = body.chunks_exact(2).map(|pair| {
                    let pair = [pair[0], pair[1]];
                    if self == Self::Utf16Le { u16::from_le_bytes(pair) } else { u16::from_be_bytes(pair) }
                });
                let mut text: String =
                    char::decode_utf16(units).map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER)).collect();
                if !body.len().is_multiple_of(2) {
                    text.push(char::REPLACEMENT_CHARACTER);
                }
                text
            }
            Self::Utf32Le | Self::Utf32Be => {
                let mut text: String = body
                    .chunks_exact(4)
                    .map(|quad| {
                        let quad = [quad[0], quad[1], quad[2], quad[3]];
                        let value =
                            if self == Self::Utf32Le { u32::from_le_bytes(quad) } else { u32::from_be_bytes(quad) };
                        char::from_u32(value).unwrap_or(char::REPLACEMENT_CHARACTER)
                    })
                    .collect();
                if !body.len().is_multiple_of(4) {
                    text.push(char::REPLACEMENT_CHARACTER);
                }
                text
            }
        }
    }
}

/// Decodes file bytes like `File.ReadAllText`: byte order mark detection, UTF-8 otherwise, invalid bytes replaced.
pub fn decode(bytes: &[u8]) -> (String, TextEncoding) {
    let encoding = TextEncoding::detect(bytes);
    (encoding.decode_lossy(&bytes[encoding.bom().len()..]), encoding)
}

/// Decodes file bytes like `new StreamReader(path, new UTF8Encoding(false, true), true)` in
/// `ConsoleHotkeySettings.EnsureFile`: like [`decode`], but text without byte order mark must be valid UTF-8.
pub fn decode_strict(bytes: &[u8]) -> Result<(String, TextEncoding), std::str::Utf8Error> {
    match TextEncoding::detect(bytes) {
        TextEncoding::Utf8 => Ok((std::str::from_utf8(bytes)?.to_string(), TextEncoding::Utf8)),
        _ => Ok(decode(bytes)),
    }
}

/// Text of an INI file, or an empty string when the file does not exist (`Tools.GetFileContent`).
pub fn read_ini_text(path: &Path) -> Result<String, IniError> {
    if !path.is_file() {
        return Ok(String::new());
    }
    let bytes = fs::read(path).map_err(|e| IniError::io(path, e))?;
    Ok(decode(&bytes).0)
}

/// Writes an INI file as `Tools.SetFileContent` does: the folder is created, the text goes as UTF-8 without byte
/// order mark into `<path>.tmp`, is flushed to disk and then moved over the file. A crash mid-write leaves the old
/// file, never an empty one. The temporary file is removed on failure.
pub fn write_ini_text(path: &Path, content: &str) -> Result<(), IniError> {
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder).map_err(|e| IniError::io(folder, e))?;
    }
    replace_file(path, &with_suffix(path, ".tmp"), content.as_bytes(), true)
}

/// `<path><suffix>`, e.g. `Engine.ini.tmp` (the C# code appends to the path string).
pub(crate) fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = OsString::from(path.as_os_str());
    name.push(suffix);
    PathBuf::from(name)
}

/// Writes `bytes` to `temporary` (optionally flushed to disk) and moves it over `path`; removes `temporary` if
/// anything fails.
pub(crate) fn replace_file(path: &Path, temporary: &Path, bytes: &[u8], flush: bool) -> Result<(), IniError> {
    let result = write_file(temporary, bytes, flush)
        .map_err(|e| IniError::io(temporary, e))
        .and_then(|()| fs::rename(temporary, path).map_err(|e| IniError::io(path, e)));
    if result.is_err() && temporary.exists() {
        // Best effort, like the C# catch block: the original error is what matters.
        let _ = fs::remove_file(temporary);
    }
    result
}

fn write_file(path: &Path, bytes: &[u8], flush: bool) -> io::Result<()> {
    let mut file = fs::File::create(path)?;
    file.write_all(bytes)?;
    if flush {
        file.sync_all()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "[S]\nName=Sérveur 🐉\n";

    #[test]
    fn every_bom_round_trips() {
        for encoding in [
            TextEncoding::Utf8,
            TextEncoding::Utf8Bom,
            TextEncoding::Utf16Le,
            TextEncoding::Utf16Be,
            TextEncoding::Utf32Le,
            TextEncoding::Utf32Be,
        ] {
            let bytes = encoding.encode(SAMPLE);
            assert!(bytes.starts_with(encoding.bom()));
            assert_eq!(TextEncoding::detect(&bytes), encoding, "{encoding:?}");
            assert_eq!(decode(&bytes), (SAMPLE.to_string(), encoding), "{encoding:?}");
            assert_eq!(decode_strict(&bytes).expect("valid"), (SAMPLE.to_string(), encoding));
        }
    }

    #[test]
    fn invalid_bytes_are_replaced_or_rejected() {
        let bytes = b"[S]\nk=\xFF\n";
        assert_eq!(decode(bytes).0, "[S]\nk=\u{FFFD}\n");
        assert!(decode_strict(bytes).is_err(), "UTF-8 without BOM is read strictly by the console hotkey");
        // With a BOM the replacement fallback of Encoding.UTF8 applies.
        let mut with_bom = TextEncoding::Utf8Bom.bom().to_vec();
        with_bom.extend_from_slice(bytes);
        assert_eq!(decode_strict(&with_bom).expect("lossy").0, "[S]\nk=\u{FFFD}\n");
        // An odd byte at the end of UTF-16 text and a lone surrogate.
        assert_eq!(decode(&[0xFF, 0xFE, b'a', 0, b'b']).0, "a\u{FFFD}");
        assert_eq!(decode(&[0xFF, 0xFE, 0x00, 0xD8, b'a', 0]).0, "\u{FFFD}a");
        assert_eq!(decode(&[0, 0, 0xFE, 0xFF, 0, 0x11, 0, 0]).0, "\u{FFFD}");
    }

    #[test]
    fn missing_file_reads_as_empty_text() {
        let dir = tempfile::tempdir().expect("temp dir");
        assert_eq!(read_ini_text(&dir.path().join("missing.ini")).expect("empty"), "");
        // A folder is no file either (File.Exists is false).
        assert_eq!(read_ini_text(dir.path()).expect("empty"), "");
    }

    /// CrashDataChecks.IniWritesReplaceTheFile.
    #[test]
    fn ini_writes_replace_the_file_without_bom_or_leftover() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("Config").join("ServerSettings.ini");
        write_ini_text(&path, "[ServerSettings]\nAdminPassword=a\n").expect("first write");
        write_ini_text(&path, "[ServerSettings]\nAdminPassword=b\n").expect("second write");
        assert_eq!(read_ini_text(&path).expect("read"), "[ServerSettings]\nAdminPassword=b\n");
        assert!(!with_suffix(&path, ".tmp").exists(), "no temporary file stays");
        let bytes = fs::read(&path).expect("bytes");
        assert_eq!(bytes[0], b'[', "INI files are written without a byte order mark");
    }

    #[test]
    fn failed_write_removes_the_temporary_file() {
        let dir = tempfile::tempdir().expect("temp dir");
        // The target is a folder: the move fails after the temporary file was written.
        let path = dir.path().join("Engine.ini");
        fs::create_dir(&path).expect("folder");
        fs::write(path.join("keep"), "x").expect("content");
        assert!(write_ini_text(&path, "[A]\n").is_err());
        assert!(!with_suffix(&path, ".tmp").exists());
    }

    #[test]
    fn bom_files_are_read_and_rewritten_as_plain_utf8() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("Game.ini");
        fs::write(&path, TextEncoding::Utf16Le.encode(SAMPLE)).expect("write");
        let text = read_ini_text(&path).expect("read");
        assert_eq!(text, SAMPLE);
        write_ini_text(&path, &text).expect("write");
        assert_eq!(fs::read(&path).expect("bytes"), SAMPLE.as_bytes());
    }
}
