//! Workshop rules that depend on the edition (port of the workshop helpers of `Constants.cs`).

use crate::GameEdition;
use crate::constants::{APP_ID_LIVE_CLIENT, APP_ID_PTC_CLIENT};
use regex::Regex;
use std::sync::LazyLock;

/// Workshop tag set by the Enhanced modkit uploader.
pub const TAG_ENHANCED: &str = "Enhanced";
/// Workshop tag of Legacy (UE4) mods.
pub const TAG_LEGACY: &str = "legacy";

/// Tag that must not be present in workshop searches and listings of the edition
/// (`Constants.GetWorkshopExcludedTag`). No edition requires a tag of its own.
pub fn excluded_tag(edition: GameEdition) -> &'static str {
    match edition {
        GameEdition::Legacy => TAG_ENHANCED,
        GameEdition::Enhanced | GameEdition::EnhancedPtc => TAG_LEGACY,
    }
}

static TITLE_ENHANCED: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\bEnhanced\b|\bUE5\b|\bUE\s*5\b").expect("valid regex"));

/// True when a workshop title clearly advertises the Enhanced/UE5 build (`Constants.TitleImpliesEnhanced`).
pub fn title_implies_enhanced(title: Option<&str>) -> bool {
    match title {
        Some(t) if !t.trim().is_empty() => TITLE_ENHANCED.is_match(t),
        _ => false,
    }
}

/// False when the mod is wrong for the edition (`Constants.IsWorkshopModCompatible`).
///
/// Enhanced rejects only mods with an explicit `legacy` tag. Legacy rejects Enhanced-tagged mods
/// and titles that imply Enhanced/UE5. Mods of another game (consumer app) are always rejected;
/// a consumer app of 0 means "unknown" and is accepted.
pub fn is_mod_compatible<S: AsRef<str>>(
    edition: GameEdition,
    tags: &[S],
    consumer_app_id: u32,
    title: Option<&str>,
) -> bool {
    if consumer_app_id != 0 && consumer_app_id != APP_ID_LIVE_CLIENT && consumer_app_id != APP_ID_PTC_CLIENT {
        return false;
    }
    let has = |tag: &str| tags.iter().any(|t| t.as_ref().eq_ignore_ascii_case(tag));
    let has_legacy = has(TAG_LEGACY);
    let has_enhanced = has(TAG_ENHANCED) || title_implies_enhanced(title);
    match edition {
        GameEdition::Enhanced | GameEdition::EnhancedPtc => !has_legacy,
        GameEdition::Legacy => !has_enhanced,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: [&str; 0] = [];

    #[test]
    fn title_detection() {
        assert!(title_implies_enhanced(Some("Tot ! Enhanced Module")));
        assert!(title_implies_enhanced(Some("(Enhanced) Chat")));
        assert!(title_implies_enhanced(Some("Better Thralls UE5")));
        assert!(title_implies_enhanced(Some("Better Thralls ue 5")));
        assert!(!title_implies_enhanced(Some("EnhancedChat")));
        assert!(!title_implies_enhanced(Some("Pippi")));
        assert!(!title_implies_enhanced(Some("   ")));
        assert!(!title_implies_enhanced(None));
    }

    #[test]
    fn compatibility() {
        let e = GameEdition::Enhanced;
        let l = GameEdition::Legacy;
        assert!(is_mod_compatible(e, &NONE, 440_900, Some("Pippi")));
        assert!(!is_mod_compatible(e, &["Legacy"], 440_900, None));
        assert!(is_mod_compatible(e, &["Enhanced"], 440_900, None));
        assert!(!is_mod_compatible(l, &["enhanced"], 440_900, None));
        assert!(!is_mod_compatible(l, &NONE, 440_900, Some("Pippi Enhanced")));
        assert!(is_mod_compatible(l, &["legacy"], 0, None));
        assert!(!is_mod_compatible(GameEdition::EnhancedPtc, &NONE, 252_490, None));
        assert!(is_mod_compatible(GameEdition::EnhancedPtc, &NONE, 931_180, None));
    }

    #[test]
    fn excluded_tags() {
        assert_eq!(excluded_tag(GameEdition::Legacy), "Enhanced");
        assert_eq!(excluded_tag(GameEdition::EnhancedPtc), "legacy");
    }
}
