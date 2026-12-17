//! Starting, stopping and watching the game and the servers: countdowns, pauses, update rounds, sequences, backups,
//! scripts, notifications, the tick (port of `Launcher.cs` and `Processes`).
//!
//! The launcher runs on a thread of its own ([`spawn_launcher`]); [`LauncherHandle`] is the only way in. Its state
//! is published as a [`LauncherSnapshot`] and its events as [`LauncherEvent`]s.
//!
//! | Module | Contents | C# origin |
//! |---|---|---|
//! | [`handle`] | The launcher thread, the handle | (new: the UI thread of the original) |
//! | [`bot`] | The Discord bot's actions on the launcher | `DiscordBot/LauncherBotActions.cs` |
//! | [`launcher`] | Starts, stops, restarts, countdowns, pauses, update rounds, the tick | `Services/Launcher.cs` |
//! | [`tick_loop`] | The tick every 2 s with its watchdog | `Services/LauncherTickLoop.cs`, `TrebuchetApp.cs` |
//! | [`snapshot`] | Snapshot, status, events | `LauncherServerStatus.cs`, the events of `Launcher.cs` |
//! | [`process`] | Watchers of servers and the client, the stop chain | `Processes/*` |
//! | [`sequence`] | The sequence runner and its actions | `Sequences/*` |
//! | [`schedule`] | The timing rules of automatic restarts | `Launcher.cs` (static helpers) |
//! | [`guards`] | Crash restart limit, server update rounds | `CrashRestartGuard.cs`, `ServerUpdateTracker.cs` |
//! | [`backup`] | Shutdown backups and zip backups | `Services/BackupManager.cs` |
//! | [`scripts`] | User scripts and the programs of sequences | `Services/ScriptRunner.cs`, `SequenceActionExecuteProcess.cs` |
//! | [`settings`] | The shared settings | `AppSetup.Config` |
//! | [`platform`], [`system`] | The world behind traits, and the real implementations | `OsSpecific/*`, `ProcessSafety.cs` ... |
//! | [`game_crash`] | Why the game ended, from its log | (new) |
//! | [`start_analysis`] | Where the start of a server went (Trebuchet and its log) | (new) |
//! | [`clock`], [`state`], [`util`] | Time, small value types, helpers | `ProcessState.cs`, `SequenceProgress.cs` |

pub mod backup;
pub mod bot;
pub mod clock;
pub mod game_crash;
pub mod guards;
pub mod handle;
pub mod launcher;
pub mod platform;
pub mod process;
pub mod schedule;
pub mod scripts;
pub mod sequence;
pub mod settings;
pub mod snapshot;
pub mod start_analysis;
pub mod state;
pub mod system;
pub mod tick_loop;
pub mod util;

#[cfg(test)]
mod testing;

pub use bot::LauncherBotActions;
pub use handle::{LauncherHandle, LauncherThread, spawn_launcher};
pub use launcher::{Launcher, LauncherDeps, LauncherError, LauncherOptions, ModUpdateReport, UpdateCheck};
pub use platform::ModUpdateFailure;
pub use settings::SettingsStore;
pub use snapshot::{ClientSnapshot, LauncherEvent, LauncherSnapshot, ServerSnapshot, ServerStatus};
pub use state::{ProcessState, SequenceProgress};
