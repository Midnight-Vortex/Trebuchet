//! Start Trebuchet at logon: a value below `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` per edition
//! (`OsPlatformWindows.TryGetLogonRun`/`SetLogonRun`/`RemoveLogonRun`, `AppConstants.GetAutoStartName`,
//! `Utils.GetAutoStartValue`). Outside Windows there is no logon entry, as in `OsPlatformLinux`.

use std::path::Path;
use trebuchet_core::GameEdition;

/// The `Run` key below `HKEY_CURRENT_USER`.
pub const RUN_KEY: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Run";
/// Value name for Legacy (`AppConstants.AutoStartLive`).
pub const AUTO_START_LIVE: &str = "TotTrebuchetLive";
/// Value name for Enhanced (`AppConstants.AutoStartEnhanced`).
pub const AUTO_START_ENHANCED: &str = "TotTrebuchetEnhanced";
/// Value name for Enhanced PTC (`AppConstants.AutoStartEnhancedPtc`).
pub const AUTO_START_ENHANCED_PTC: &str = "TotTrebuchetEnhancedPTC";

/// `AppConstants.GetAutoStartName`.
pub fn auto_start_name(edition: GameEdition) -> &'static str {
    match edition {
        GameEdition::Enhanced => AUTO_START_ENHANCED,
        GameEdition::EnhancedPtc => AUTO_START_ENHANCED_PTC,
        GameEdition::Legacy => AUTO_START_LIVE,
    }
}

/// `Utils.GetAutoStartValue`: `"<exe>" <edition switches>`, e.g. `"C:\Trebuchet\Trebuchet.exe" --enhanced --ptc`.
pub fn auto_start_value(executable: &Path, edition: GameEdition) -> String {
    format!("\"{}\" {}", executable.display(), edition.cli_args().join(" "))
}

/// [`auto_start_value`] for the running program; `None` when its path is unknown.
pub fn current_auto_start_value(edition: GameEdition) -> Option<String> {
    std::env::current_exe().ok().map(|exe| auto_start_value(&exe, edition))
}

/// `TryGetLogonRun`: the value of the logon entry, `None` when there is none or it cannot be read.
pub fn logon_run(name: &str) -> Option<String> {
    #[cfg(windows)]
    return crate::win::registry::get_string(RUN_KEY, name).ok().flatten();
    #[cfg(not(windows))]
    {
        let _ = name;
        None
    }
}

/// `HasLogonRun`.
pub fn has_logon_run(name: &str) -> bool {
    logon_run(name).is_some()
}

/// `SetLogonRun`: writes the entry; false when that failed (always outside Windows).
pub fn set_logon_run(name: &str, data: &str) -> bool {
    #[cfg(windows)]
    return crate::win::registry::set_string(RUN_KEY, name, data).is_ok();
    #[cfg(not(windows))]
    {
        let _ = (name, data);
        false
    }
}

/// `RemoveLogonRun`: removes the entry (a missing one is fine); false when that failed (always outside Windows).
pub fn remove_logon_run(name: &str) -> bool {
    #[cfg(windows)]
    return crate::win::registry::delete(RUN_KEY, name).is_ok();
    #[cfg(not(windows))]
    {
        let _ = name;
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_values_per_edition() {
        assert_eq!(auto_start_name(GameEdition::Legacy), "TotTrebuchetLive");
        assert_eq!(auto_start_name(GameEdition::Enhanced), "TotTrebuchetEnhanced");
        assert_eq!(auto_start_name(GameEdition::EnhancedPtc), "TotTrebuchetEnhancedPTC");
        let exe = Path::new(r"C:\Program Files\Trebuchet\Trebuchet.exe");
        assert_eq!(auto_start_value(exe, GameEdition::Legacy), r#""C:\Program Files\Trebuchet\Trebuchet.exe" --live"#);
        assert_eq!(
            auto_start_value(exe, GameEdition::Enhanced),
            r#""C:\Program Files\Trebuchet\Trebuchet.exe" --enhanced"#
        );
        assert_eq!(
            auto_start_value(exe, GameEdition::EnhancedPtc),
            r#""C:\Program Files\Trebuchet\Trebuchet.exe" --enhanced --ptc"#
        );
        assert!(current_auto_start_value(GameEdition::Legacy).unwrap().ends_with("\" --live"));
    }

    #[cfg(not(windows))]
    #[test]
    fn no_logon_entries_outside_windows() {
        assert_eq!(logon_run(AUTO_START_LIVE), None);
        assert!(!has_logon_run(AUTO_START_LIVE));
        assert!(!set_logon_run(AUTO_START_LIVE, "x"));
        assert!(!remove_logon_run(AUTO_START_LIVE));
    }

    #[cfg(windows)]
    #[test]
    fn logon_entries_round_trip() {
        let name = format!("TrebuchetOsTest{}", std::process::id());
        assert!(set_logon_run(&name, r#""C:\x.exe" --live"#));
        assert_eq!(logon_run(&name).as_deref(), Some(r#""C:\x.exe" --live"#));
        assert!(remove_logon_run(&name));
        assert!(!has_logon_run(&name));
        assert!(remove_logon_run(&name), "a missing entry is fine");
    }
}
