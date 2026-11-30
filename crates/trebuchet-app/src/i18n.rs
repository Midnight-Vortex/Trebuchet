//! UI language: the texts of the original come from `trebuchet-i18n` (`lang.tr("Key")`, en/de/fr). Texts that are
//! new in the Rust version sit next to the code as German/English pairs (`lang.t("…", "…")`; French falls back to
//! English, as missing French resources do in the original) until they get keys of their own.

pub use trebuchet_i18n::Lang;

/// Helpers on the UI language.
pub trait LangExt: Copy {
    /// A text new in the Rust version: German or English (French shows English).
    fn t(self, de: &'static str, en: &'static str) -> &'static str;
    /// Bytes as the user reads them: "12,4 GB" in German and French, "12.4 GB" in English.
    fn size(self, bytes: u64) -> String;
}

impl LangExt for Lang {
    fn t(self, de: &'static str, en: &'static str) -> &'static str {
        match self {
            Lang::De => de,
            Lang::En | Lang::Fr => en,
        }
    }

    fn size(self, bytes: u64) -> String {
        let units = ["B", "KB", "MB", "GB", "TB"];
        let mut value = bytes as f64;
        let mut unit = 0;
        while value >= 1000.0 && unit < units.len() - 1 {
            value /= 1000.0;
            unit += 1;
        }
        let text = if unit == 0 || value >= 100.0 { format!("{value:.0}") } else { format!("{value:.1}") };
        let text = if self == Lang::En { text } else { text.replace('.', ",") };
        format!("{text} {}", units[unit])
    }
}

/// `--lang de|en|fr`.
pub fn parse(s: &str) -> Option<Lang> {
    match s.to_ascii_lowercase().as_str() {
        "de" | "deutsch" => Some(Lang::De),
        "en" | "english" => Some(Lang::En),
        "fr" | "français" | "francais" => Some(Lang::Fr),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        assert_eq!(Lang::De.size(12_400_000_000), "12,4 GB");
        assert_eq!(Lang::En.size(412_000_000), "412 MB");
        assert_eq!(Lang::En.size(999), "999 B");
        assert_eq!(Lang::Fr.size(1_500), "1,5 KB");
    }

    #[test]
    fn pairs_and_resources() {
        assert_eq!(Lang::Fr.t("Ja", "Yes"), "Yes");
        assert_eq!(Lang::De.tr("Yes"), "Ja");
        assert_eq!(parse("FR"), Some(Lang::Fr));
    }
}
