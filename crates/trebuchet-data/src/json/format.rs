//! JSON text exactly as System.Text.Json writes it with the options of `JsonFile` (port of the writer side of
//! `JsonFile._jsonOptions`): two spaces of indentation, `Environment.NewLine` between lines, and the escaping of
//! the default `JavaScriptEncoder` (everything outside printable ASCII and the HTML-sensitive characters
//! `" & ' + < > \``` are written as `\uXXXX` with upper case hex digits).

use serde::Serialize;
use serde_json::ser::{CharEscape, Formatter};
use std::io;

/// `Environment.NewLine` of the platform; System.Text.Json uses it between the lines of indented JSON.
pub const NEW_LINE: &str = if cfg!(windows) { "\r\n" } else { "\n" };

/// serde_json formatter with the output of System.Text.Json (indented or compact).
#[derive(Debug, Clone)]
pub struct DotNetFormatter {
    indented: bool,
    current_indent: usize,
    has_value: bool,
}

impl DotNetFormatter {
    /// `WriteIndented = true`, as every settings and profile file is written.
    pub fn indented() -> Self {
        DotNetFormatter { indented: true, current_indent: 0, has_value: false }
    }

    /// Default options (`JsonSerializer.Serialize(value)`), as for start-dates.json and crash-restarts.json.
    pub fn compact() -> Self {
        DotNetFormatter { indented: false, current_indent: 0, has_value: false }
    }

    fn new_line<W: ?Sized + io::Write>(&self, writer: &mut W) -> io::Result<()> {
        writer.write_all(NEW_LINE.as_bytes())?;
        for _ in 0..self.current_indent {
            writer.write_all(b"  ")?;
        }
        Ok(())
    }
}

/// True for characters the default `JavaScriptEncoder` escapes although serde_json would write them as they are.
fn needs_escape(c: char) -> bool {
    !(' '..='~').contains(&c) || matches!(c, '&' | '\'' | '+' | '<' | '>' | '`')
}

fn write_unicode_escape<W: ?Sized + io::Write>(writer: &mut W, c: char) -> io::Result<()> {
    let mut units = [0u16; 2];
    for unit in c.encode_utf16(&mut units) {
        write!(writer, "\\u{unit:04X}")?;
    }
    Ok(())
}

impl Formatter for DotNetFormatter {
    fn write_string_fragment<W: ?Sized + io::Write>(&mut self, writer: &mut W, fragment: &str) -> io::Result<()> {
        let mut start = 0;
        for (index, c) in fragment.char_indices() {
            if needs_escape(c) {
                writer.write_all(&fragment.as_bytes()[start..index])?;
                write_unicode_escape(writer, c)?;
                start = index + c.len_utf8();
            }
        }
        writer.write_all(&fragment.as_bytes()[start..])
    }

    fn write_char_escape<W: ?Sized + io::Write>(&mut self, writer: &mut W, escape: CharEscape) -> io::Result<()> {
        match escape {
            CharEscape::Quote => writer.write_all(b"\\u0022"),
            CharEscape::ReverseSolidus => writer.write_all(b"\\\\"),
            CharEscape::Solidus => writer.write_all(b"/"),
            CharEscape::Backspace => writer.write_all(b"\\b"),
            CharEscape::FormFeed => writer.write_all(b"\\f"),
            CharEscape::LineFeed => writer.write_all(b"\\n"),
            CharEscape::CarriageReturn => writer.write_all(b"\\r"),
            CharEscape::Tab => writer.write_all(b"\\t"),
            CharEscape::AsciiControl(byte) => write!(writer, "\\u{byte:04X}"),
        }
    }

    fn begin_array<W: ?Sized + io::Write>(&mut self, writer: &mut W) -> io::Result<()> {
        self.current_indent += 1;
        self.has_value = false;
        writer.write_all(b"[")
    }

    fn end_array<W: ?Sized + io::Write>(&mut self, writer: &mut W) -> io::Result<()> {
        self.current_indent -= 1;
        if self.indented && self.has_value {
            self.new_line(writer)?;
        }
        writer.write_all(b"]")
    }

    fn begin_array_value<W: ?Sized + io::Write>(&mut self, writer: &mut W, first: bool) -> io::Result<()> {
        if !first {
            writer.write_all(b",")?;
        }
        if self.indented { self.new_line(writer) } else { Ok(()) }
    }

    fn end_array_value<W: ?Sized + io::Write>(&mut self, _writer: &mut W) -> io::Result<()> {
        self.has_value = true;
        Ok(())
    }

    fn begin_object<W: ?Sized + io::Write>(&mut self, writer: &mut W) -> io::Result<()> {
        self.current_indent += 1;
        self.has_value = false;
        writer.write_all(b"{")
    }

    fn end_object<W: ?Sized + io::Write>(&mut self, writer: &mut W) -> io::Result<()> {
        self.current_indent -= 1;
        if self.indented && self.has_value {
            self.new_line(writer)?;
        }
        writer.write_all(b"}")
    }

    fn begin_object_key<W: ?Sized + io::Write>(&mut self, writer: &mut W, first: bool) -> io::Result<()> {
        if !first {
            writer.write_all(b",")?;
        }
        if self.indented { self.new_line(writer) } else { Ok(()) }
    }

    fn begin_object_value<W: ?Sized + io::Write>(&mut self, writer: &mut W) -> io::Result<()> {
        writer.write_all(if self.indented { b": " } else { b":" })
    }

    fn end_object_value<W: ?Sized + io::Write>(&mut self, _writer: &mut W) -> io::Result<()> {
        self.has_value = true;
        Ok(())
    }
}

fn write_with<T: Serialize + ?Sized>(value: &T, formatter: DotNetFormatter) -> Result<String, serde_json::Error> {
    let mut out = Vec::with_capacity(512);
    let mut serializer = serde_json::Serializer::with_formatter(&mut out, formatter);
    value.serialize(&mut serializer)?;
    // The formatter only writes valid UTF-8 (escapes are ASCII, the rest is copied from Rust strings).
    Ok(String::from_utf8(out).unwrap_or_default())
}

/// Port of `JsonSerializer.Serialize(value, JsonFile._jsonOptions)`: indented JSON as in every settings and profile
/// file. Without a trailing line break, like System.Text.Json.
pub fn to_string_indented<T: Serialize + ?Sized>(value: &T) -> Result<String, serde_json::Error> {
    write_with(value, DotNetFormatter::indented())
}

/// Port of `JsonSerializer.Serialize(value)` with the default options: compact JSON.
pub fn to_string_compact<T: Serialize + ?Sized>(value: &T) -> Result<String, serde_json::Error> {
    write_with(value, DotNetFormatter::compact())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn indented_like_system_text_json() {
        let value = json!({"A": 1, "B": [], "C": ["x", "y"], "D": {"E": true}, "F": {}});
        let expected = "{\n  \"A\": 1,\n  \"B\": [],\n  \"C\": [\n    \"x\",\n    \"y\"\n  ],\n  \"D\": {\n    \"E\": true\n  },\n  \"F\": {}\n}"
            .replace('\n', NEW_LINE);
        assert_eq!(to_string_indented(&value).unwrap(), expected);
        assert_eq!(to_string_compact(&value).unwrap(), r#"{"A":1,"B":[],"C":["x","y"],"D":{"E":true},"F":{}}"#);
    }

    #[test]
    fn escapes_like_the_default_javascript_encoder() {
        let text = "Server {serverName} ist abgestürzt \"<a & 'b'> + `c`\" \\ \n\t\u{1}\u{7f} 😀 /";
        let written = to_string_compact(text).unwrap();
        assert_eq!(
            written,
            "\"Server {serverName} ist abgest\\u00FCrzt \\u0022\\u003Ca \\u0026 \\u0027b\\u0027\\u003E \\u002B \\u0060c\\u0060\\u0022 \\\\ \\n\\t\\u0001\\u007F \\uD83D\\uDE00 /\""
        );
        assert_eq!(serde_json::from_str::<String>(&written).unwrap(), text);
    }
}
