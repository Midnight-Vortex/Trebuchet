//! INI document that behaves like Yuu.Ini 0.2.0 configured the way Trebuchet configures it.
//!
//! Port of the NuGet package Yuu.Ini 0.2.0 (`IniParser`, `IniDocument`, `IniSection`, `IniParameter`, `IniComment`)
//! plus Trebuchet's `IniDocumentExtensions`. Behaviour that matters for files Trebuchet writes:
//!
//! * The section regex is Trebuchet's `\s*[^\[\]]*\s*`, so `[]` (an empty name Funcom sometimes writes) parses.
//!   Sections without a name lose their header on output and come first, merged with the lines before the first
//!   header (Yuu.Ini orders unnamed sections first and never writes `[]`).
//! * Parameters are written as `Key = Value` (the parameter spacer of Yuu.Ini), the whole line trimmed.
//! * Output uses `\n` line endings and ends with one `\n`; a last line of white space only is dropped on reading.
//! * A line that is no section, no `Key=Value` and no comment (`;`/`#` at the start of the line, or blank) is an
//!   error, like the `ArgumentException` of Yuu.Ini.
//! * Keys and section names compare case-sensitively (ordinal), as in Yuu.Ini.
//! * `+Key`, `-Key`, `!Key` and `.Key` are plain keys: they are kept exactly as written.

use crate::dotnet;
use crate::error::IniError;
use regex::Regex;
use std::fmt;
use std::sync::LazyLock;

/// Section name pattern Trebuchet gives the Yuu.Ini parser (`IniParserConfiguration.SectionNameRegex`). The default
/// of Yuu.Ini (`\s*[^\[\]]+\s*`) throws on the empty section names Funcom writes.
pub const SECTION_NAME_REGEX: &str = r"\s*[^\[\]]*\s*";

/// `IniParserConfiguration.SectionLineRegex` with Trebuchet's section name pattern.
static SECTION_LINE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(&format!(r"^\s*\[(?P<name>{SECTION_NAME_REGEX})\]\s*$")).expect("valid section regex"));

/// `IniParserConfiguration.ParameterLineRegex` (key regex `[^;=\r\n]*[^;=\r\n\s]+`, spacer `" "`, delimiter `=`,
/// value regex `[^\r\n]*`). The value keeps trailing white space, as in Yuu.Ini.
static PARAMETER_LINE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\s*(?P<key>[^;=\r\n]*[^;=\r\n\s]+)( )*=( )*(?P<value>[^\r\n]*)\s*$").expect("valid parameter regex")
});

/// `IniParserConfiguration.CommentLineRegex`: a blank line, or `;`/`#` in the first column.
static COMMENT_LINE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(\s*|(;|#)[^\r\n]*)$").expect("valid comment regex"));

/// Line separator of the output (`IniParserConfiguration.NewLine`).
const NEW_LINE: &str = "\n";

/// A `Key = Value` line of a section (Yuu.Ini `IniParameter`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IniParameter {
    key: String,
    value: String,
}

impl IniParameter {
    /// Creates a parameter. The key must contain at least one character other than `;`, `=` and white space
    /// (`IniParameter.Key` checks `[^;=\r\n]*[^;=\r\n\s]+` unanchored); the value is not checked (Yuu.Ini's value
    /// pattern matches anything).
    pub fn new(key: impl Into<String>, value: impl Into<String>) -> Result<Self, IniError> {
        let key = key.into();
        if !is_valid_key(&key) {
            return Err(IniError::InvalidKey(key));
        }
        Ok(Self { key, value: value.into() })
    }

    /// The key as written (`IniParameter.Key`), e.g. `+StartupMovies`.
    pub fn key(&self) -> &str {
        &self.key
    }

    /// The value as read, trailing white space included (`IniParameter.Value`).
    pub fn value(&self) -> &str {
        &self.value
    }

    /// Replaces the value (`IniParameter.Value` setter).
    pub fn set_value(&mut self, value: impl Into<String>) {
        self.value = value.into();
    }
}

impl fmt::Display for IniParameter {
    /// `IniParameter.ToString`: `Key = Value`, the whole line trimmed (an empty value gives `Key =`).
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(format!("{} = {}", self.key, self.value).trim())
    }
}

/// One line of a section: a parameter or a comment, blank lines included (Yuu.Ini child nodes of `IniSection`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IniNode {
    /// A `Key = Value` line.
    Parameter(IniParameter),
    /// A comment (`;` or `#` in the first column) or a blank line, kept as read.
    Comment(String),
}

impl fmt::Display for IniNode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Parameter(parameter) => parameter.fmt(f),
            Self::Comment(comment) => f.write_str(comment),
        }
    }
}

/// A section with its lines (Yuu.Ini `IniSection` plus Trebuchet's `IniDocumentExtensions`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IniSection {
    name: String,
    nodes: Vec<IniNode>,
}

impl IniSection {
    /// Creates an empty section. The name must not contain `[` or `]` (Trebuchet's section regex); it may be empty.
    pub fn new(name: impl Into<String>) -> Result<Self, IniError> {
        let name = name.into();
        if name.contains(['[', ']']) {
            return Err(IniError::InvalidSectionName(name));
        }
        Ok(Self { name, nodes: Vec::new() })
    }

    /// The name between the brackets, white space included (`IniSection.Name`).
    pub fn name(&self) -> &str {
        &self.name
    }

    /// False for the section of the lines before the first header and for `[]` (`IniSection.IsNamedSection`).
    pub fn is_named(&self) -> bool {
        !self.name.is_empty()
    }

    /// Every line of the section in order (`IniSection.ChildNodes`).
    pub fn nodes(&self) -> &[IniNode] {
        &self.nodes
    }

    /// The parameters in order (`IniSection.GetParameters()`).
    pub fn parameters(&self) -> impl Iterator<Item = &IniParameter> {
        self.nodes.iter().filter_map(|node| match node {
            IniNode::Parameter(parameter) => Some(parameter),
            IniNode::Comment(_) => None,
        })
    }

    /// The parameters with exactly this key, case-sensitive (`IniSection.GetParameters(key)`).
    pub fn parameters_named<'a>(&'a self, key: &str) -> impl Iterator<Item = &'a IniParameter> {
        self.parameters().filter(move |parameter| parameter.key == key)
    }

    /// Number of parameters, comments not counted (`GetParameters().Count`).
    pub fn parameter_count(&self) -> usize {
        self.parameters().count()
    }

    /// The comments and blank lines in order (`IniSection.GetComments()`).
    pub fn comments(&self) -> impl Iterator<Item = &str> {
        self.nodes.iter().filter_map(|node| match node {
            IniNode::Comment(comment) => Some(comment.as_str()),
            IniNode::Parameter(_) => None,
        })
    }

    /// Appends a parameter (`IniSection.AddParameter`).
    pub fn add_parameter(&mut self, key: impl Into<String>, value: impl Into<String>) -> Result<(), IniError> {
        self.nodes.push(IniNode::Parameter(IniParameter::new(key, value)?));
        Ok(())
    }

    /// Inserts a parameter before the line at `index`, comments counted (`IniSection.InsertParameter`).
    pub fn insert_parameter(
        &mut self,
        index: usize,
        key: impl Into<String>,
        value: impl Into<String>,
    ) -> Result<(), IniError> {
        let parameter = IniParameter::new(key, value)?;
        self.insert_node(index, IniNode::Parameter(parameter))
    }

    /// Appends a comment or a blank line (`IniSection.AddComment`).
    pub fn add_comment(&mut self, comment: impl Into<String>) -> Result<(), IniError> {
        let comment = valid_comment(comment.into())?;
        self.nodes.push(IniNode::Comment(comment));
        Ok(())
    }

    /// Inserts a comment or a blank line before the line at `index` (`IniSection.InsertComment`).
    pub fn insert_comment(&mut self, index: usize, comment: impl Into<String>) -> Result<(), IniError> {
        let comment = valid_comment(comment.into())?;
        self.insert_node(index, IniNode::Comment(comment))
    }

    fn insert_node(&mut self, index: usize, node: IniNode) -> Result<(), IniError> {
        if index > self.nodes.len() {
            return Err(IniError::IndexOutOfRange { index, len: self.nodes.len() });
        }
        self.nodes.insert(index, node);
        Ok(())
    }

    /// Removes every parameter with this key and returns how many there were
    /// (`section.GetParameters(key).ForEach(section.Remove)`).
    pub fn remove_parameters(&mut self, key: &str) -> usize {
        let before = self.nodes.len();
        self.nodes.retain(|node| !matches!(node, IniNode::Parameter(parameter) if parameter.key == key));
        before - self.nodes.len()
    }

    /// Removes every parameter and keeps the comments (`section.GetParameters().ForEach(section.Remove)`).
    pub fn clear_parameters(&mut self) -> usize {
        let before = self.nodes.len();
        self.nodes.retain(|node| matches!(node, IniNode::Comment(_)));
        before - self.nodes.len()
    }

    /// Removes every parameter with this key and inserts the new one as the first line of the section
    /// (`IniDocumentExtensions.SetParameter`).
    pub fn set_parameter(&mut self, key: &str, value: impl Into<String>) -> Result<(), IniError> {
        let parameter = IniParameter::new(key, value)?;
        self.remove_parameters(key);
        self.nodes.insert(0, IniNode::Parameter(parameter));
        Ok(())
    }

    /// The value of the last parameter with this key (`IniDocumentExtensions.TryGetValue`).
    pub fn value(&self, key: &str) -> Option<&str> {
        self.parameters_named(key).last().map(IniParameter::value)
    }

    /// The value of the last parameter with this key, or `default` (`IniDocumentExtensions.GetValue(string)`).
    pub fn value_or<'a>(&'a self, key: &str, default: &'a str) -> &'a str {
        self.value(key).unwrap_or(default)
    }

    /// The value parsed with `bool.TryParse`, or `default` if missing or not a bool
    /// (`IniDocumentExtensions.GetValue(bool)`).
    pub fn bool_or(&self, key: &str, default: bool) -> bool {
        self.value(key).and_then(dotnet::parse_bool).unwrap_or(default)
    }

    /// The value parsed with `int.TryParse`, or `default` if missing or not a number
    /// (`IniDocumentExtensions.GetValue(int)`).
    pub fn int_or(&self, key: &str, default: i32) -> i32 {
        self.value(key).and_then(dotnet::parse_int).unwrap_or(default)
    }

    /// `IniSection.ToString`: the header (named sections only) and the lines; `None` for an unnamed empty section.
    fn render(&self) -> Option<String> {
        let mut contents = Vec::with_capacity(2);
        if self.is_named() {
            contents.push(format!("[{}]", self.name));
        }
        if !self.nodes.is_empty() {
            contents.push(self.nodes.iter().map(IniNode::to_string).collect::<Vec<_>>().join(NEW_LINE));
        }
        (!contents.is_empty()).then(|| contents.join(NEW_LINE))
    }
}

/// An INI file (Yuu.Ini `IniDocument` parsed with Trebuchet's `IniParserConfiguration`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IniDocument {
    sections: Vec<IniSection>,
}

impl Default for IniDocument {
    fn default() -> Self {
        Self::new()
    }
}

impl IniDocument {
    /// An empty document: one unnamed section for the lines before the first header (`new IniDocument()`).
    pub fn new() -> Self {
        Self { sections: vec![IniSection { name: String::new(), nodes: Vec::new() }] }
    }

    /// Parses INI text like `IniParser.Parse(content, configuration)` with Trebuchet's section regex.
    ///
    /// Lines end at `\r\n`, `\r` or `\n`. A last line of white space only is dropped. Each line is a section header,
    /// a `Key=Value` parameter or a comment, tried in this order; anything else is [`IniError::InvalidLine`].
    pub fn parse(content: &str) -> Result<Self, IniError> {
        let mut document = Self::new();
        let mut lines = split_lines(content);
        if lines.last().is_some_and(|line| line.chars().all(char::is_whitespace)) {
            lines.pop();
        }
        for (number, line) in lines.into_iter().enumerate() {
            if let Some(captures) = SECTION_LINE.captures(line) {
                document.sections.push(IniSection { name: captures["name"].to_string(), nodes: Vec::new() });
                continue;
            }
            let node = if let Some(captures) = PARAMETER_LINE.captures(line) {
                IniNode::Parameter(IniParameter {
                    key: captures["key"].to_string(),
                    value: captures["value"].to_string(),
                })
            } else if COMMENT_LINE.is_match(line) {
                IniNode::Comment(line.to_string())
            } else {
                return Err(IniError::InvalidLine { line_number: number + 1, line: line.to_string() });
            };
            match document.sections.last_mut() {
                Some(section) => section.nodes.push(node),
                None => unreachable!("a parsed document always has its unnamed first section"),
            }
        }
        Ok(document)
    }

    /// Every section in file order (`IniDocument.GetSections()`).
    pub fn sections(&self) -> &[IniSection] {
        &self.sections
    }

    /// The sections with exactly this name, case-sensitive (`IniDocument.GetSections(name)`).
    pub fn sections_named<'a>(&'a self, name: &str) -> impl Iterator<Item = &'a IniSection> {
        self.sections.iter().filter(move |section| section.name == name)
    }

    /// True if a section has this name (`IniDocumentExtensions.HasSection`).
    pub fn has_section(&self, name: &str) -> bool {
        self.sections.iter().any(|section| section.name == name)
    }

    /// The first section with this name, without creating it (read-only `GetSection`).
    pub fn section(&self, name: &str) -> Option<&IniSection> {
        self.sections.iter().find(|section| section.name == name)
    }

    /// The first section with this name, mutable, without creating it.
    pub fn section_mut(&mut self, name: &str) -> Option<&mut IniSection> {
        self.sections.iter_mut().find(|section| section.name == name)
    }

    /// The first section with this name; appended at the end of the document when missing
    /// (`IniDocumentExtensions.GetSection`).
    pub fn get_or_add_section(&mut self, name: &str) -> Result<&mut IniSection, IniError> {
        match self.sections.iter().position(|section| section.name == name) {
            Some(index) => Ok(&mut self.sections[index]),
            None => self.add_section(name),
        }
    }

    /// Appends a new section, even if one with this name exists (`IniDocument.AddSection`).
    pub fn add_section(&mut self, name: &str) -> Result<&mut IniSection, IniError> {
        let index = self.sections.len();
        self.sections.push(IniSection::new(name)?);
        Ok(&mut self.sections[index])
    }

    /// Removes the first section with this name, its comments included (`document.Remove(GetSection(name))`).
    /// Returns false if there was none.
    pub fn remove_section(&mut self, name: &str) -> bool {
        match self.sections.iter().position(|section| section.name == name) {
            Some(index) => {
                self.sections.remove(index);
                true
            }
            None => false,
        }
    }

    /// Moves the lines of every later section with the same name to the end of the first one and removes the later
    /// ones (`IniDocument.MergeDuplicateSections`). Unnamed sections (`[]`) join the lines before the first header.
    pub fn merge_duplicate_sections(&mut self) {
        let mut first = 0;
        while first < self.sections.len() {
            let mut later = first + 1;
            while later < self.sections.len() {
                if self.sections[later].name == self.sections[first].name {
                    let duplicate = self.sections.remove(later);
                    self.sections[first].nodes.extend(duplicate.nodes);
                } else {
                    later += 1;
                }
            }
            first += 1;
        }
    }
}

impl fmt::Display for IniDocument {
    /// `IniDocument.ToString`: unnamed sections first, then the named ones in order, joined by `\n`, with a final
    /// `\n`. A document without any line gives an empty string.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let unnamed = self.sections.iter().filter(|section| !section.is_named());
        let named = self.sections.iter().filter(|section| section.is_named());
        let mut contents: Vec<String> = unnamed.chain(named).filter_map(IniSection::render).collect();
        contents.push(String::new());
        f.write_str(&contents.join(NEW_LINE))
    }
}

/// `Regex.Split(contents, @"\r\n|\r|\n")`.
fn split_lines(content: &str) -> Vec<&str> {
    let bytes = content.as_bytes();
    let mut lines = Vec::new();
    let (mut start, mut index) = (0, 0);
    while index < bytes.len() {
        match bytes[index] {
            b'\r' => {
                lines.push(&content[start..index]);
                index += if bytes.get(index + 1) == Some(&b'\n') { 2 } else { 1 };
                start = index;
            }
            b'\n' => {
                lines.push(&content[start..index]);
                index += 1;
                start = index;
            }
            _ => index += 1,
        }
    }
    lines.push(&content[start..]);
    lines
}

/// `Regex.IsMatch(key, "[^;=\r\n]*[^;=\r\n\s]+")`: one character that is neither `;`, `=` nor white space suffices.
fn is_valid_key(key: &str) -> bool {
    key.chars().any(|c| !matches!(c, ';' | '=') && !c.is_whitespace())
}

/// `IniComment.Value` check. .NET's `$` also matches before a final `\n`, hence the strip.
fn valid_comment(comment: String) -> Result<String, IniError> {
    let probe = comment.strip_suffix('\n').unwrap_or(&comment);
    if COMMENT_LINE.is_match(probe) { Ok(comment) } else { Err(IniError::InvalidComment(comment)) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> IniDocument {
        IniDocument::parse(text).expect("valid ini")
    }

    #[test]
    fn writes_key_spacer_and_final_newline() {
        let document = parse("[OnlineSubsystem]\nServerName=Test\nServerPassword=\n");
        assert_eq!(document.to_string(), "[OnlineSubsystem]\nServerName = Test\nServerPassword =\n");
    }

    #[test]
    fn spaces_around_the_delimiter_are_read_and_rewritten() {
        let document = parse("[A]\n  Key   =   Value with spaces  \nOther=x\n");
        let section = document.section("A").expect("section");
        // The value keeps trailing white space (Yuu.Ini's value pattern is greedy), the output line is trimmed.
        assert_eq!(section.value("Key"), Some("Value with spaces  "));
        assert_eq!(document.to_string(), "[A]\nKey = Value with spaces\nOther = x\n");
    }

    #[test]
    fn line_endings_become_lf_and_blank_lines_stay() {
        let document = parse("; head\r\n[A]\r\nk=1\r\n\r\n[B]\rx=2\r\n\r\n");
        assert_eq!(document.to_string(), "; head\n[A]\nk = 1\n\n[B]\nx = 2\n\n");
    }

    #[test]
    fn only_one_trailing_blank_line_is_dropped() {
        assert_eq!(parse("[A]\nk=1").to_string(), "[A]\nk = 1\n");
        assert_eq!(parse("[A]\nk=1\n   ").to_string(), "[A]\nk = 1\n");
        assert_eq!(parse("").to_string(), "");
        assert_eq!(parse("\n").to_string(), "\n");
        assert_eq!(parse("[A]\n").to_string(), "[A]\n");
    }

    #[test]
    fn empty_section_names_are_tolerated_and_move_to_the_top() {
        let mut document = parse("top=0\n[URL]\nPort=7790\n[]\nStray=1\n");
        assert_eq!(document.sections().len(), 3);
        assert_eq!(document.section("URL").expect("url").int_or("Port", 7777), 7790);
        // Yuu.Ini writes unnamed sections first and without header.
        assert_eq!(document.to_string(), "top = 0\nStray = 1\n[URL]\nPort = 7790\n");
        document.merge_duplicate_sections();
        assert_eq!(document.sections().len(), 2);
        assert_eq!(document.to_string(), "top = 0\nStray = 1\n[URL]\nPort = 7790\n");
    }

    #[test]
    fn section_names_keep_inner_white_space() {
        let document = parse("[ Spaced ]\nk=v\n");
        assert!(document.has_section(" Spaced "));
        assert!(!document.has_section("Spaced"));
        assert_eq!(document.to_string(), "[ Spaced ]\nk = v\n");
    }

    #[test]
    fn duplicate_sections_merge_into_the_first() {
        let mut document = parse("[A]\na=1\n[B]\nb=1\n[A]\na=2\n; tail\n[B]\nb=2\n");
        document.merge_duplicate_sections();
        assert_eq!(document.to_string(), "[A]\na = 1\na = 2\n; tail\n[B]\nb = 1\nb = 2\n");
    }

    #[test]
    fn set_parameter_replaces_every_occurrence_at_the_top() {
        let mut document = parse("[A]\n; comment\nx=1\nk=1\nk=2\n");
        document.get_or_add_section("A").expect("section").set_parameter("k", "3").expect("valid");
        assert_eq!(document.to_string(), "[A]\nk = 3\n; comment\nx = 1\n");
        assert_eq!(document.section("A").expect("section").value("k"), Some("3"));
    }

    #[test]
    fn get_or_add_section_appends_and_is_case_sensitive() {
        let mut document = parse("[audio]\nx=1\n");
        document.get_or_add_section("Audio").expect("valid").add_parameter("y", "2").expect("valid");
        assert_eq!(document.to_string(), "[audio]\nx = 1\n[Audio]\ny = 2\n");
        assert!(matches!(document.get_or_add_section("A]"), Err(IniError::InvalidSectionName(_))));
    }

    #[test]
    fn array_operators_are_plain_keys() {
        let text = "[S]\n+ConsoleKeys=Tilde\n-ConsoleKeys=Insert\n!ConsoleKeys=ClearArray\n.ConsoleKeys=F1\n";
        let mut document = parse(text);
        let section = document.section("S").expect("section");
        assert_eq!(
            section.parameters().map(IniParameter::key).collect::<Vec<_>>(),
            ["+ConsoleKeys", "-ConsoleKeys", "!ConsoleKeys", ".ConsoleKeys"]
        );
        assert_eq!(
            document.to_string(),
            "[S]\n+ConsoleKeys = Tilde\n-ConsoleKeys = Insert\n!ConsoleKeys = ClearArray\n.ConsoleKeys = F1\n"
        );
        let section = document.section_mut("S").expect("section");
        assert_eq!(section.remove_parameters("+ConsoleKeys"), 1);
        assert_eq!(section.parameter_count(), 3);
    }

    #[test]
    fn comments_and_invalid_lines() {
        // `#` starts a comment only when the line is no parameter: `#Key=Value` is a parameter in Yuu.Ini.
        let document = parse("; one\n# two\n#Key=Value\n\t\n[A]\n;x=1\n");
        let root = &document.sections()[0];
        assert_eq!(root.comments().collect::<Vec<_>>(), ["; one", "# two", "\t"]);
        assert_eq!(root.value("#Key"), Some("Value"));
        assert_eq!(document.to_string(), "; one\n# two\n#Key = Value\n\t\n[A]\n;x=1\n");

        for invalid in ["garbage", "  ; indented comment", "=value", "Key\t= value", "[A]b"] {
            match IniDocument::parse(&format!("[S]\nk=1\n{invalid}\n")) {
                Err(IniError::InvalidLine { line_number, line }) => {
                    assert_eq!(line_number, 3);
                    assert_eq!(line, invalid);
                }
                other => panic!("{invalid:?} must be rejected: {other:?}"),
            }
        }
    }

    #[test]
    fn values_and_keys_are_validated_like_yuu() {
        let mut section = IniSection::new("S").expect("valid");
        assert!(matches!(section.add_parameter("", "v"), Err(IniError::InvalidKey(_))));
        assert!(matches!(section.add_parameter(" ; ", "v"), Err(IniError::InvalidKey(_))));
        // The key pattern is not anchored: one usable character is enough.
        section.add_parameter("a;b", "v").expect("accepted like Yuu.Ini");
        section.add_comment("; fine").expect("comment");
        section.add_comment("").expect("blank line");
        assert!(matches!(section.add_comment("no marker"), Err(IniError::InvalidComment(_))));
        assert!(matches!(section.insert_parameter(9, "k", "v"), Err(IniError::IndexOutOfRange { index: 9, len: 3 })));
        section.insert_parameter(3, "k", "v").expect("at the end");
        assert_eq!(section.nodes().len(), 4);
    }

    #[test]
    fn typed_values_take_the_last_occurrence() {
        let document = parse("[R]\nRconEnabled=false\nRconEnabled= True \nRconPort=25600\nRconPort=x\nName=\n");
        let section = document.section("R").expect("section");
        assert!(section.bool_or("RconEnabled", false));
        // The last RconPort is no number: the default, not the earlier valid value.
        assert_eq!(section.int_or("RconPort", 25575), 25575);
        assert_eq!(section.value_or("Name", "default"), "");
        assert_eq!(section.value_or("Missing", "default"), "default");
    }

    #[test]
    fn clear_parameters_keeps_comments_and_remove_section_takes_them() {
        let mut document = parse("[Core.Log]\n; mine\nLogA=Error\n[X]\nx=1\n");
        let section = document.get_or_add_section("Core.Log").expect("valid");
        assert_eq!(section.clear_parameters(), 1);
        assert_eq!(document.to_string(), "[Core.Log]\n; mine\n[X]\nx = 1\n");
        assert!(document.remove_section("Core.Log"));
        assert!(!document.remove_section("Core.Log"));
        assert_eq!(document.to_string(), "[X]\nx = 1\n");
    }

    #[test]
    fn non_ascii_text_survives() {
        let text = "[OnlineSubsystem]\nServerName=Sérveur 🐉 ünïcode\n";
        let document = parse(text);
        assert_eq!(document.section("OnlineSubsystem").expect("s").value("ServerName"), Some("Sérveur 🐉 ünïcode"));
        assert_eq!(document.to_string(), "[OnlineSubsystem]\nServerName = Sérveur 🐉 ünïcode\n");
    }

    #[test]
    fn key_and_value_split_like_the_yuu_regex() {
        let document = parse("[S]\nMy Key = v\nKey==v\nTab=\tv\n Paths=../../Content\nEmpty =\n[]=x\n");
        let section = document.section("S").expect("section");
        let pairs: Vec<_> = section.parameters().map(|p| (p.key(), p.value())).collect();
        assert_eq!(
            pairs,
            [("My Key", "v"), ("Key", "=v"), ("Tab", "\tv"), ("Paths", "../../Content"), ("Empty", ""), ("[]", "x")]
        );
        assert_eq!(
            document.to_string(),
            "[S]\nMy Key = v\nKey = =v\nTab = \tv\nPaths = ../../Content\nEmpty =\n[] = x\n"
        );
        // Written back and read again, the values stay the same.
        assert_eq!(IniDocument::parse(&document.to_string()).expect("reparse"), document);
    }

    #[test]
    fn edits_survive_a_write_read_cycle() {
        let mut document = parse("; Funcom\r\n[]\r\n[A]\r\nk=1\r\n");
        let section = document.get_or_add_section("B").expect("valid");
        section.add_parameter("+Arr", "1").expect("valid");
        section.add_parameter("-Arr", "2").expect("valid");
        document.merge_duplicate_sections();
        let written = document.to_string();
        assert_eq!(written, "; Funcom\n[A]\nk = 1\n[B]\n+Arr = 1\n-Arr = 2\n");
        let mut again = parse(&written);
        again.merge_duplicate_sections();
        assert_eq!(again.to_string(), written, "a second launch writes the same file");
    }
}
