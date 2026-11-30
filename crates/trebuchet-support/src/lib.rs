//! Logging, crash reports, session marker, self-update and the upgrade from old installations.
//!
//! Port of the support code of the C# Trebuchet:
//!
//! * [`logging`]: the Serilog setup of `Trebuchet/App.axaml.cs` and `Boulder/Program.cs`, the in-memory log of
//!   `Trebuchet/InternalLogSink.cs` and the report queue of `JsonFileStorage` (rolling files with the same names,
//!   limits and line format).
//! * [`crash`]: crash reports, the automatic restart after a crash (`App.TryRestartAfterCrash`), the payload of the
//!   crash window (`tot-gui-lib/CrashHandler*.cs`) and a panic hook.
//! * [`session`]: the marker of the running session that turns a hard end into a report at the next start
//!   (`Trebuchet/Utils/SessionMarker.cs`).
//! * [`update`]: the self-update from GitHub releases (`tot-lib/GithubUpdater.cs`, `AppVersion.cs`,
//!   `Operations.OnBoardingCheckForUpdate`).
//! * [`restart`]: the command line of a self-restart (`App.RestartProcess`).
//! * [`legacy`]: the upgrade from an old installation with `Live.Config.json` (`Operations.OnBoardingCheckTrebuchet`).
//! * [`dates`]: dates and durations in the JSON formats of the C# version.

pub mod crash;
pub mod dates;
mod fsutil;
pub mod legacy;
pub mod logging;
pub mod restart;
pub mod session;
pub mod update;

pub use fsutil::{BACKUP_SUFFIX, TEMP_SUFFIX, write_atomic};
