//! Game editions (port of `GameEdition.cs` and the edition helpers of `Constants.cs`).

use crate::constants::*;
use std::fmt;

/// Selected Conan Exiles build for a Trebuchet session.
///
/// The discriminants are the ones of the C# enum (`EnhancedPtc = 3`, the obsolete value 2 is gone).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[repr(u8)]
pub enum GameEdition {
    /// The former "Live" (UE4) build.
    #[default]
    Legacy = 0,
    /// The UE5 build.
    Enhanced = 1,
    /// The public test client of the UE5 build.
    EnhancedPtc = 3,
}

impl GameEdition {
    pub const ALL: [GameEdition; 3] = [Self::Legacy, Self::Enhanced, Self::EnhancedPtc];

    pub fn is_enhanced(self) -> bool {
        matches!(self, Self::Enhanced | Self::EnhancedPtc)
    }

    /// File name of the settings of this edition (`Constants.GetConfigPath`, without the folder).
    pub fn config_file_name(self) -> &'static str {
        match self {
            Self::Enhanced => FILE_ENHANCED_CONFIG,
            Self::EnhancedPtc => FILE_ENHANCED_PTC_CONFIG,
            Self::Legacy => FILE_LIVE_CONFIG,
        }
    }

    /// Command line switches that select this edition (`Constants.GetCliArg`).
    pub fn cli_args(self) -> &'static [&'static str] {
        match self {
            Self::Enhanced => &[ARG_ENHANCED],
            Self::EnhancedPtc => &[ARG_ENHANCED, ARG_PTC],
            Self::Legacy => &[ARG_LIVE],
        }
    }

    /// Folder of this edition below Documents and the data directory (`Constants.GetVersionFolder`).
    /// The workshop folder and `GameSaved` stay shared between the editions.
    pub fn version_folder(self) -> &'static str {
        match self {
            Self::Enhanced => FOLDER_ENHANCED,
            Self::EnhancedPtc => FOLDER_ENHANCED_PTC,
            Self::Legacy => FOLDER_LIVE,
        }
    }

    /// Template of the user INI path of the client (`Constants.GetFileIniUser`).
    pub fn file_ini_user(self) -> &'static str {
        if self.is_enhanced() { FILE_INI_USER_ENHANCED } else { FILE_INI_USER }
    }

    /// Executable of the client (`Constants.GetClientBin`).
    pub fn client_bin(self) -> &'static str {
        if self.is_enhanced() { FILE_CLIENT_ENHANCED_BIN } else { FILE_CLIENT_BIN }
    }

    /// Steam app ID of the dedicated server. Enhanced uses the shared Live server app.
    pub fn server_app_id(self) -> u32 {
        match self {
            Self::EnhancedPtc => APP_ID_PTC_SERVER,
            _ => APP_ID_LIVE_SERVER,
        }
    }

    /// Steam app ID of the client.
    pub fn client_app_id(self) -> u32 {
        match self {
            Self::EnhancedPtc => APP_ID_PTC_CLIENT,
            _ => APP_ID_LIVE_CLIENT,
        }
    }

    /// Name shown to the user (`Constants.GetEditionDisplayName`).
    pub fn display_name(self) -> &'static str {
        match self {
            Self::Enhanced => "Enhanced",
            Self::EnhancedPtc => "Enhanced PTC",
            Self::Legacy => "Legacy",
        }
    }

    /// Reads the edition switches of a command line (`Constants.ParseEditionArgs`).
    ///
    /// Returns `None` when no edition is given and also when the switches contradict each other
    /// (`--live` together with `--enhanced` or `--ptc`), exactly like the C# version.
    /// `--ptc` alone selects Enhanced PTC.
    pub fn parse_args<I, S>(args: I) -> Option<GameEdition>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let (mut live, mut enhanced, mut ptc) = (false, false, false);
        for arg in args {
            match arg.as_ref() {
                ARG_LIVE => live = true,
                ARG_ENHANCED => enhanced = true,
                ARG_PTC => ptc = true,
                _ => {}
            }
        }
        if live && (ptc || enhanced) {
            return None;
        }
        if enhanced || ptc {
            return Some(if ptc { Self::EnhancedPtc } else { Self::Enhanced });
        }
        live.then_some(Self::Legacy)
    }
}

impl fmt::Display for GameEdition {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.display_name())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_args_matches_csharp_rules() {
        assert_eq!(GameEdition::parse_args(["--live"]), Some(GameEdition::Legacy));
        assert_eq!(GameEdition::parse_args(["--enhanced"]), Some(GameEdition::Enhanced));
        assert_eq!(GameEdition::parse_args(["--ptc"]), Some(GameEdition::EnhancedPtc));
        assert_eq!(GameEdition::parse_args(["--enhanced", "--ptc"]), Some(GameEdition::EnhancedPtc));
        assert_eq!(GameEdition::parse_args(["--ptc", "lamb", "--enhanced"]), Some(GameEdition::EnhancedPtc));
        assert_eq!(GameEdition::parse_args(["--live", "--enhanced"]), None);
        assert_eq!(GameEdition::parse_args(["--live", "--ptc"]), None);
        assert_eq!(GameEdition::parse_args(["lamb", "server"]), None);
        // Switches are case sensitive (StringComparer.Ordinal).
        assert_eq!(GameEdition::parse_args(["--Enhanced"]), None);
    }

    #[test]
    fn cli_args_round_trip() {
        for edition in GameEdition::ALL {
            assert_eq!(GameEdition::parse_args(edition.cli_args()), Some(edition));
        }
    }

    #[test]
    fn folders_and_files() {
        assert_eq!(GameEdition::Legacy.version_folder(), "Live");
        assert_eq!(GameEdition::EnhancedPtc.version_folder(), "EnhancedPTC");
        assert_eq!(GameEdition::Enhanced.config_file_name(), "settings.enhanced.json");
        assert_eq!(GameEdition::EnhancedPtc.client_bin(), "ConanSandbox-Win64-Shipping.exe");
        assert_eq!(GameEdition::Legacy.client_bin(), "ConanSandbox.exe");
        assert_eq!(GameEdition::Enhanced.server_app_id(), 443_030);
        assert_eq!(GameEdition::EnhancedPtc.server_app_id(), 931_580);
        assert_eq!(GameEdition::EnhancedPtc as u8, 3);
    }
}
