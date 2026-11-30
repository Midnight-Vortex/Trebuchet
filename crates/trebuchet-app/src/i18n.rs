//! UI language. The texts sit next to the code as German/English pairs (`lang.t("…", "…")`) until the full
//! resources of the original (en, de, fr: `Trebuchet/Assets/Resources*.resx`) are ported in phase 5.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Lang {
    #[default]
    De,
    En,
}

impl Lang {
    pub fn t(self, de: &'static str, en: &'static str) -> &'static str {
        match self {
            Lang::De => de,
            Lang::En => en,
        }
    }

    /// Bytes as the user reads them: "12,4 GB" in German, "12.4 GB" in English.
    pub fn size(self, bytes: u64) -> String {
        let units = ["B", "KB", "MB", "GB", "TB"];
        let mut value = bytes as f64;
        let mut unit = 0;
        while value >= 1000.0 && unit < units.len() - 1 {
            value /= 1000.0;
            unit += 1;
        }
        let text = if unit == 0 || value >= 100.0 { format!("{value:.0}") } else { format!("{value:.1}") };
        let text = if self == Lang::De { text.replace('.', ",") } else { text };
        format!("{text} {}", units[unit])
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "de" | "deutsch" => Some(Lang::De),
            "en" | "english" => Some(Lang::En),
            _ => None,
        }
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
    }
}
