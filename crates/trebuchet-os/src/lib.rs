//! Operating system services of Trebuchet: the port of the OS layer of the C# version
//! (`tot-lib/OsSpecific`, `TrebuchetLib/OsSpecific`, `ProcessSafety.cs`, `ConsoleControl.cs`, `DirectoryCopy.cs`, …).
//!
//! The game and its dedicated server only run on Windows, so most of this crate is Win32 code. Where the C# version
//! has a Linux fallback (symbolic links instead of junctions, `/proc` for processes, file locks) this crate has one
//! too; everything else returns an [`std::io::ErrorKind::Unsupported`] error or the neutral answer of the C# version
//! (no logon entry, not elevated, …).
//!
//! | Module | Contents | C# origin |
//! |---|---|---|
//! | [`links`] | Junctions, file symlinks, reparse chains, `Saved` switch, `GameSaved` junction | `JunctionPoint.cs`, `OsPlatform*.cs`, `Tools.cs`, `SavedDirectorySwitch.cs`, `AppFiles.SetupFolders` |
//! | [`process`] | Process lookup, real game process search, kill tree, priority, affinity, hang probe, window close, usage | `TrebuchetOs*.cs`, `ProcessData.cs`, `ProcessSafety.cs`, `Launcher.cs` |
//! | [`ctrl_c`] | The `--send-ctrl-c` helper and its caller | `Processes/ConsoleControl.cs` |
//! | [`dpapi`] | DPAPI for the current user, protected files written atomically | `DiscordBot/BotTokenStore.cs`, `BotWebhook.cs` |
//! | [`power`] | Keep the system awake | `Trebuchet/Utils/PowerManagement.cs` |
//! | [`autostart`] | Run at logon | `OsPlatformWindows.cs`, `AppConstants.cs`, `Utils.GetAutoStartValue` |
//! | [`elevation`] | Elevation check, restart (as admin) | `OsPlatformWindows.IsProcessElevated`, `App.RestartProcess` |
//! | [`instance`] | Single instance mutex, focus of the running window, bot token mutex | `Program.cs`, `BotHostCommand.cs`, `BotTokenStore.cs` |
//! | [`files`] | File in use, writability, "Open folder", `SetEveryoneAccess` | `Launcher.CanReplaceModFiles`, `Utils.cs`, `AppFiles.cs` |
//! | [`metrics`] | System CPU and memory load | `CopyConcurrencyController.cs` (`CopySystemLoad`) |
//! | [`copy`] | The copy engine | `DirectoryCopy.cs`, `CopyConcurrencyController.cs`, `Tools.DeepCopyAsync` |
//! | [`path`] | Full paths and directory-boundary-safe comparisons | `Path.GetFullPath` and the checks around it |

pub mod autostart;
pub mod copy;
pub mod ctrl_c;
pub mod dialog;
pub mod dpapi;
pub mod drive;
pub mod elevation;
pub mod files;
pub mod graphics;
pub mod instance;
pub mod links;
pub mod metrics;
pub mod path;
pub mod power;
pub mod process;

mod error;
#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod win;

#[cfg(windows)]
pub(crate) use error::context;
pub use error::os_error_code;
pub(crate) use error::unsupported;
