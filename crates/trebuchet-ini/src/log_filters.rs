//! The `[Core.Log]` filters Trebuchet writes into Engine.ini (port of `LogFilterRules.cs` and the default lists of
//! `ClientProfile.LogFiltersDefault` and `ServerProfile.LogFiltersDefault`).

/// Log filters of a new client profile (`ClientProfile.LogFiltersDefault`). `LogStreaming` appears twice, as in C#.
pub const CLIENT_LOG_FILTERS_DEFAULT: [&str; 39] = [
    "LogSkinnedMeshComp=NoLogging",
    "NPC=Error",
    "LogLevelActorContainer=NoLogging",
    "LogSkeletalMesh=NoLogging",
    "LogServerStats=NoLogging",
    "LogDataTable=Error",
    "Gamecode_Building=Error",
    "Gamecode_Items=Error",
    "Gamecode_AI=Error",
    "Gamecode_Combat=Error",
    "Gamecode_NPC=Error",
    "Gamecode_Effects=Error",
    "Network=Error",
    "SmokeTest=NoLogging",
    "LogCook=Error",
    "LogSavePackage=Error",
    "LogPackageDependencyInfo=Error",
    "LogTexture=Error",
    "LogStreaming=Error",
    "LogGameMode=Error",
    "HeatmapMetrics=Error",
    "LogUObjectGlobals=Error",
    "AI=Error",
    "ItemInventory=Fatal",
    "LogScript=Error",
    "LogNetPackageMap=Error",
    "LogCharacterMovement=Error",
    "LogAnimMontage=Error",
    "Combat=Error",
    "LogStreaming=Fatal",
    "LogModController=Error",
    "LogPhysics=Error",
    "Persistence=Error",
    "LogAnimation=Error",
    "SpawnTable=Fatal",
    "LogPrimitiveComponent=Error",
    "building=Fatal",
    "ConanSandbox=NoLogging",
    "LogScriptCore=Error",
];

/// Filters every server save carries (`LogFilterRules.RequiredServerFilters`). Without Unreal's voice interface the
/// server asks for it twice per frame and logs an error each time.
pub const REQUIRED_SERVER_FILTERS: [&str; 1] = ["LogOnlineSubsystemFls=Fatal"];

/// Log filters of a new server profile (`ServerProfile.LogFiltersDefault`): the client list plus the required ones.
pub fn server_log_filters_default() -> Vec<String> {
    CLIENT_LOG_FILTERS_DEFAULT.iter().chain(REQUIRED_SERVER_FILTERS.iter()).map(|filter| filter.to_string()).collect()
}

/// `LogFilterRules.NormalizeVerbosity`: trims the level and writes `Critical` (any letter case) as `Fatal`. Unreal
/// does not know `Critical`, ignored it and kept logging errors.
pub fn normalize_verbosity(verbosity: &str) -> &str {
    let value = verbosity.trim();
    if value.eq_ignore_ascii_case("Critical") { "Fatal" } else { value }
}

/// `LogFilterRules.EnsureRequiredServerFilters`: adds a required filter whose category is missing; a category the
/// user already set (any level, any letter case) is kept. Returns true when the list changed.
pub fn ensure_required_server_filters(filters: &mut Vec<String>) -> bool {
    let mut changed = false;
    for required in REQUIRED_SERVER_FILTERS {
        let category = required.split('=').next().unwrap_or(required);
        let present =
            filters.iter().any(|filter| filter.split('=').next().unwrap_or("").trim().eq_ignore_ascii_case(category));
        if !present {
            filters.push(required.to_string());
            changed = true;
        }
    }
    changed
}

/// Category and level of a filter as the INI writers read it: `filter.Split('=', TrimEntries | RemoveEmptyEntries)`,
/// first two entries, `None` with fewer than two (`Foo`, `Foo=`, `=Error`).
pub fn split_filter(filter: &str) -> Option<(&str, &str)> {
    let mut entries = filter.split('=').map(str::trim).filter(|entry| !entry.is_empty());
    Some((entries.next()?, entries.next()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn critical_is_written_as_fatal() {
        assert_eq!(normalize_verbosity(" Critical "), "Fatal");
        assert_eq!(normalize_verbosity("critical"), "Fatal");
        assert_eq!(normalize_verbosity(" Error "), "Error");
        assert_eq!(normalize_verbosity("NoLogging"), "NoLogging");
    }

    #[test]
    fn filters_split_like_csharp() {
        assert_eq!(split_filter("LogA=Error"), Some(("LogA", "Error")));
        assert_eq!(split_filter(" LogA = Error = x"), Some(("LogA", "Error")));
        assert_eq!(split_filter("=LogA==Error"), Some(("LogA", "Error")));
        assert_eq!(split_filter("LogA"), None);
        assert_eq!(split_filter("LogA= "), None);
        assert_eq!(split_filter(""), None);
    }

    #[test]
    fn required_server_filters() {
        let defaults = server_log_filters_default();
        assert_eq!(defaults.len(), 40);
        assert_eq!(defaults.last().map(String::as_str), Some("LogOnlineSubsystemFls=Fatal"));

        let mut filters = vec!["LogA=Error".to_string()];
        assert!(ensure_required_server_filters(&mut filters));
        assert_eq!(filters, ["LogA=Error", "LogOnlineSubsystemFls=Fatal"]);
        assert!(!ensure_required_server_filters(&mut filters));

        let mut own = vec![" logonlinesubsystemfls =Error".to_string()];
        assert!(!ensure_required_server_filters(&mut own), "a category the user set is kept");
        assert_eq!(own.len(), 1);
    }
}
