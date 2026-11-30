//! Rules for the `[Core.Log]` filters Trebuchet writes into Engine.ini (port of `TrebuchetLib/LogFilterRules.cs`).

/// Port of `LogFilterRules.NormalizeVerbosity`: Unreal only knows NoLogging, Fatal, Error, Warning, Display, Log,
/// Verbose and VeryVerbose. "Critical" (any case, used by older default lists) is written as Fatal; other values are
/// only trimmed.
pub fn normalize_verbosity(verbosity: &str) -> String {
    let value = verbosity.trim();
    if crate::text::eq_ignore_case(value, "Critical") { "Fatal".to_string() } else { value.to_string() }
}

/// Port of `LogFilterRules.RequiredServerFilters`: filters every server save carries. Without Unreal's voice
/// interface the server logs an error twice per frame (LogOnlineSubsystemFls).
pub const REQUIRED_SERVER_FILTERS: [&str; 1] = ["LogOnlineSubsystemFls=Fatal"];

/// Port of `LogFilterRules.EnsureRequiredServerFilters`: adds a required filter whose category is missing. A category
/// the user already set (at any level; names compared without case, around `=` trimmed) is kept.
/// Returns true when the list changed.
pub fn ensure_required_server_filters(filters: &mut Vec<String>) -> bool {
    let mut changed = false;
    for required in REQUIRED_SERVER_FILTERS {
        let category = &required[..required.find('=').unwrap_or(required.len())];
        let present = filters.iter().any(|filter| {
            let name = filter.split('=').next().unwrap_or_default().trim();
            crate::text::eq_ignore_case(name, category)
        });
        if !present {
            filters.push(required.to_string());
            changed = true;
        }
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server_profile::{SERVER_LOG_FILTERS_DEFAULT, ServerProfile};

    #[test]
    fn required_voice_filter() {
        // ModListDisplayChecks: "The voice error flood filter is in every server save".
        let mut filters = vec!["LogNet=Error".to_string()];
        assert!(
            ensure_required_server_filters(&mut filters)
                && filters.contains(&"LogOnlineSubsystemFls=Fatal".to_string())
        );
        assert!(!ensure_required_server_filters(&mut filters) && filters.len() == 2);
        let mut custom = vec!["LogOnlineSubsystemFls = Error".to_string()];
        assert!(!ensure_required_server_filters(&mut custom) && custom.len() == 1);
        let mut lower = vec!["logonlinesubsystemfls=Log".to_string()];
        assert!(!ensure_required_server_filters(&mut lower));
        assert!(SERVER_LOG_FILTERS_DEFAULT.contains(&"LogOnlineSubsystemFls=Fatal"));
        assert!(ServerProfile::default().log_filters.iter().any(|f| f == "LogOnlineSubsystemFls=Fatal"));
    }

    #[test]
    fn verbosity() {
        assert_eq!(normalize_verbosity(" critical "), "Fatal");
        assert_eq!(normalize_verbosity("Error "), "Error");
    }
}
