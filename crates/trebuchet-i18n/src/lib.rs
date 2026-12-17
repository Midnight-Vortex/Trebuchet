//! Texts of Trebuchet in English, German and French.
//!
//! Port of the resources of the C# app (`Trebuchet/Assets/Resources*.resx`, 913 English and German texts,
//! 723 French ones) and of `LanguageManager` (`en`, `fr`, `de`; English is the default). A text missing in a
//! language falls back to English, a key missing everywhere to the key itself, as .NET resources do.

use std::collections::HashMap;
use std::fmt::Display;
use std::sync::LazyLock;

/// A language of the user interface (`AppConstants.UICultureList`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Lang {
    #[default]
    En,
    De,
    Fr,
}

impl Lang {
    /// In the order of `AppConstants.UICultureList`.
    pub const ALL: [Lang; 3] = [Lang::En, Lang::Fr, Lang::De];

    /// Two-letter code as stored in `UIConfig.UICulture`.
    pub fn code(self) -> &'static str {
        match self {
            Lang::En => "en",
            Lang::De => "de",
            Lang::Fr => "fr",
        }
    }

    /// `UIConfig.UICulture` to a language: unknown or empty values give English (`LanguageManager.SetLanguage`).
    pub fn from_code(code: &str) -> Lang {
        let code = code.trim().to_ascii_lowercase();
        match code.split(['-', '_']).next().unwrap_or("") {
            "de" => Lang::De,
            "fr" => Lang::Fr,
            _ => Lang::En,
        }
    }

    /// The name of the language in itself, for the language picker.
    pub fn native_name(self) -> &'static str {
        match self {
            Lang::En => "English",
            Lang::De => "Deutsch",
            Lang::Fr => "Français",
        }
    }

    /// The text of `key` in this language.
    pub fn tr(self, key: &str) -> &'static str {
        tr(self, key)
    }

    /// The text of `key` with `{0}`, `{1}` … replaced by `args`.
    pub fn tf(self, key: &str, args: &[&dyn Display]) -> String {
        format(tr(self, key), args)
    }
}

type Table = HashMap<&'static str, &'static str>;

fn load(json: &'static str) -> Table {
    let parsed: HashMap<String, String> = serde_json::from_str(json).expect("valid text table");
    parsed.into_iter().map(|(k, v)| (&*Box::leak(k.into_boxed_str()), &*Box::leak(v.into_boxed_str()))).collect()
}

static EN: LazyLock<Table> = LazyLock::new(|| load(include_str!("../strings/en.json")));
static DE: LazyLock<Table> = LazyLock::new(|| load(include_str!("../strings/de.json")));
static FR: LazyLock<Table> = LazyLock::new(|| load(include_str!("../strings/fr.json")));

fn table(lang: Lang) -> &'static Table {
    match lang {
        Lang::En => &EN,
        Lang::De => &DE,
        Lang::Fr => &FR,
    }
}

/// The text of `key` in `lang`; English when the language lacks it; the key itself when nobody has it.
pub fn tr(lang: Lang, key: &str) -> &'static str {
    if let Some(text) = table(lang).get(key) {
        return text;
    }
    if let Some(text) = EN.get(key) {
        return text;
    }
    // Unknown keys are rare (a typo); keep them visible instead of failing.
    Box::leak(key.to_owned().into_boxed_str())
}

/// Whether a language has its own text for `key` (no fallback).
pub fn has(lang: Lang, key: &str) -> bool {
    table(lang).contains_key(key)
}

/// All keys (the English table is complete).
pub fn keys() -> impl Iterator<Item = &'static str> {
    EN.keys().copied()
}

/// .NET composite format for the placeholders the resources use: `{0}`, `{1}` …; `{{` and `}}` are braces.
pub fn format(template: &str, args: &[&dyn Display]) -> String {
    let mut out = String::with_capacity(template.len() + 16);
    let mut chars = template.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '{' if chars.peek() == Some(&'{') => {
                chars.next();
                out.push('{');
            }
            '}' if chars.peek() == Some(&'}') => {
                chars.next();
                out.push('}');
            }
            '{' => {
                let mut spec = String::new();
                for d in chars.by_ref() {
                    if d == '}' {
                        break;
                    }
                    spec.push(d);
                }
                // `{0}` or `{0:format}`: the format part is not used by the resources and ignored.
                let index = spec.split([':', ',']).next().and_then(|i| i.trim().parse::<usize>().ok());
                match index.and_then(|i| args.get(i)) {
                    Some(arg) => out.push_str(&arg.to_string()),
                    None => {
                        out.push('{');
                        out.push_str(&spec);
                        out.push('}');
                    }
                }
            }
            _ => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn placeholders(text: &str) -> Vec<usize> {
        let mut found: Vec<usize> = regex_lite(text);
        found.sort_unstable();
        found.dedup();
        found
    }

    /// `{n}` indexes without pulling in a regex crate.
    fn regex_lite(text: &str) -> Vec<usize> {
        let mut out = Vec::new();
        let bytes = text.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'{' {
                let start = i + 1;
                let mut j = start;
                while j < bytes.len() && bytes[j].is_ascii_digit() {
                    j += 1;
                }
                if j > start && j < bytes.len() && (bytes[j] == b'}' || bytes[j] == b':' || bytes[j] == b',') {
                    out.push(text[start..j].parse().unwrap());
                }
                i = j.max(i + 1);
            } else {
                i += 1;
            }
        }
        out
    }

    #[test]
    fn tables_load_with_the_counts_of_the_resx_files() {
        // 0.9.39 had 913; the Mod API of the branch `ModAPI` added 38 (en, de), the Zstandard backups 2 (en, de, fr).
        assert_eq!(EN.len(), 953);
        assert_eq!(DE.len(), 953);
        assert_eq!(FR.len(), 725);
    }

    #[test]
    fn german_is_complete_and_nothing_is_extra() {
        // ModListDisplayChecks: German resource completeness.
        for key in keys() {
            assert!(has(Lang::De, key), "German text missing: {key}");
        }
        for lang in [Lang::De, Lang::Fr] {
            for key in table(lang).keys() {
                assert!(EN.contains_key(key), "{key} exists in {lang:?} but not in English");
            }
        }
    }

    #[test]
    fn translations_keep_the_placeholders() {
        for lang in [Lang::De, Lang::Fr] {
            for (key, text) in table(lang).iter() {
                assert_eq!(placeholders(text), placeholders(EN[key]), "{lang:?} {key}");
            }
        }
    }

    #[test]
    fn lookup_and_fallbacks() {
        assert_eq!(tr(Lang::De, "PanelToolbox"), "Werkzeugkiste");
        assert_eq!(tr(Lang::En, "PanelToolbox"), "Toolbox");
        let only_en = keys().find(|k| !has(Lang::Fr, k)).expect("French is incomplete");
        assert_eq!(tr(Lang::Fr, only_en), tr(Lang::En, only_en));
        assert_eq!(tr(Lang::De, "NoSuchKey"), "NoSuchKey");
    }

    #[test]
    fn codes() {
        assert_eq!(Lang::from_code("de-DE"), Lang::De);
        assert_eq!(Lang::from_code(""), Lang::En);
        assert_eq!(Lang::from_code("es"), Lang::En);
        assert_eq!(Lang::Fr.code(), "fr");
    }

    #[test]
    fn composite_format() {
        assert_eq!(format("{0} of {1}", &[&3, &"five"]), "3 of five");
        assert_eq!(format("{{literal}} {0}", &[&1]), "{literal} 1");
        assert_eq!(format("{2} missing", &[&1]), "{2} missing");
    }
}
