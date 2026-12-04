<!-- Erstellt aus dem Quellcode von master (0.9.39, Commit bf1e7d9). Referenz für FEATURE-PARITY.md: jede Funktion hier muss die Rust-Version auch haben. Bei neuen Funktionen in master hier ergänzen. -->

# Trebuchet: feature inventory for a 1:1 Rust port

Source: branch `master`, version `0.9.39` (root file `VERSION`). Everything below was read from the source and nothing was changed. "DSL" in the comments means Funcom's Dedicated Server Launcher; many behaviours copy it on purpose.

---

## 0. Size and project layout

| Project | .cs files | .cs lines | .axaml (files/lines) | Role |
|---|---|---|---|---|
| `Trebuchet/` | 157 | 24,029 (8,116 of them are the generated `Assets/Resources.Designer.cs`) | 88 / 3,701 | Avalonia GUI (WinExe) |
| `TrebuchetLib/` | 160 | 21,978 | – | Core logic: launcher, Steam, profiles, INI, Discord bot |
| `Boulder/` | 11 | 1,005 | – | CLI (`boulder.exe`) |
| `tot-lib/` | 53 | 3,335 | – | Utilities, CLI builder, GitHub updater, OS layer, junctions, unused Git helpers |
| `tot-gui-lib/` | 35 | 3,433 | 10 / 1,437 | Shared Avalonia controls, crash window, styles |
| `DepotDownloader/` (fork) | 14 | 3,729 | – | SteamKit2 download engine, modified |
| `SteamWorksWebAPI/` | 27 | 907 | – | Small Steam Web API client |
| `Tests/` (2 console harnesses) | 27 | 10,197 | – | Regression checks |
| **Total** | **484** | **~68,600** | 98 / 5,138 | |

- Localization: `Trebuchet/Assets/Resources.resx` (en, 913 strings), `Resources.de.resx` (913), `Resources.fr.resx` (723, so French is incomplete).
- Other assets:
  - `Trebuchet/maps.json` (map presets)
  - `Assets/LogHightlighting.xshd` and `IniHighlighting.xshd` (AvaloniaEdit syntax files)
  - `Hack-Regular.ttf` (console font)
  - `tot-gui-lib/MarkdownHeader{Light,Dark}.html`
- Docs: `docs/plan-discord-bot.md`, `docs/INSTALLME.md` (bot setup, German), `docs/plan-enhanced-support.md`, `docs/plan-stack-upgrade.md`.
- `README.md` is mostly a changelog, 0.9.1 to 0.9.39, and is a good source of behaviour rules.

### NuGet dependencies per csproj

| Project | Packages |
|---|---|
| **Trebuchet** | AsyncImageLoader.Avalonia 4.0.0; Avalonia, Avalonia.Desktop, Avalonia.Themes.Fluent, Avalonia.Fonts.Inter 12.1.4; Avalonia.AvaloniaEdit 12.0.0; Avalonia.HtmlRenderer 12.0.0; ReactiveUI.Avalonia 12.1.6; System.Reactive 7.0.0; DynamicData 9.5.0; AvaloniaUI.DiagnosticsSupport 2.2.3; Cyotek.CircularBuffer 2.0.0; Humanizer 3.0.10; HyperText.Avalonia 2.0.0; Markdig 1.4.1; Microsoft.Extensions.DependencyInjection and .Logging 10.0.13; Optris.Icons.Avalonia.MaterialDesign 12.0.7; Serilog 4.4.0; Serilog.Expressions 5.0.0; Serilog.Extensions.Logging 10.0.0; Serilog.Sinks.File 7.0.0 |
| **TrebuchetLib** | Discord.Net.Webhook 3.20.2; Discord.Net.WebSocket 3.20.2; Microsoft.Extensions.DependencyInjection 10.0.13; Microsoft.Extensions.Logging.Abstractions 10.0.13; System.Management 10.0.13 (WMI); System.Security.Cryptography.ProtectedData 10.0.13 (DPAPI); Yuu.Ini 0.2.0 |
| **Boulder** | Microsoft.Extensions.Logging 10.0.13; Serilog 4.4.0; Serilog.Expressions 5.0.0; Serilog.Extensions.Logging 10.0.0; Serilog.Sinks.Console 6.1.1; Serilog.Sinks.File 7.0.0; System.CommandLine 2.0.13 |
| **tot-lib** | Microsoft.Extensions.DependencyInjection 10.0.13; System.CommandLine 2.0.13 |
| **tot-gui-lib** | Avalonia (same set) 12.1.4; DynamicData 9.5.0; ReactiveUI.Avalonia 12.1.6; System.Reactive 7.0.0; Xaml.Behaviors.Avalonia 12.0.7; Humanizer 3.0.10; Optris.Icons.Avalonia.MaterialDesign 12.0.7 |
| **DepotDownloader** | protobuf-net 3.4.30; SteamKit2 3.4.0 |
| **SteamWorksWebAPI** | none |
| **Tests** | project references only |

Build settings in every project: `TreatWarningsAsErrors`, `Deterministic`. Trebuchet and Boulder are `PublishSingleFile` and `SelfContained` for win-x64. The version comes from `VERSION`.

---

## 1. Editions, command line, single instance, restart

### Editions (`TrebuchetLib/GameEdition.cs`, `Constants.cs`, `Services/AppSetup.cs`)

- **Editions:** `GameEdition { Legacy=0, Enhanced=1, EnhancedPtc=3 }`. Value 2 was removed and must not be reused. Display names: "Legacy", "Enhanced", "Enhanced PTC".
- **App IDs:**
  - Client: Live 440900, PTC 931180.
  - Server: Live 443030, PTC 931580. Legacy and Enhanced share 443030 (a warning is logged for Enhanced); only Enhanced PTC uses 931580.
- **Per-edition folder name** (`GetVersionFolder`): `Live`, `Enhanced`, `EnhancedPTC`.
- **Per-edition settings file:** `settings.live.json`, `settings.enhanced.json`, `settings.enhanced.ptc.json`.
- **Per-edition UI settings file:** `settings.ui.json` (Legacy, which also serves as the shared start-window file), `settings.ui.enhanced.json`, `settings.ui.enhanced.ptc.json`.
- **Client binary:**
  - Legacy: `ConanSandbox\Binaries\Win64\ConanSandbox.exe`.
  - Enhanced and PTC: `ConanSandbox-Win64-Shipping.exe`.
  - With BattlEye: `ConanSandbox_BE.exe`.
  - The client install is validated against the edition-specific binary.
- **Server binaries:** `ConanSandboxServer.exe` (proxy) and `ConanSandbox\Binaries\Win64\ConanSandboxServer-Win64-Shipping.exe` (the real process).
- **Client user INI folder:** Legacy `ConanSandbox\Saved\Config\WindowsNoEditor\`, Enhanced and PTC `...\Config\Windows\`.
- **Enhanced PTC launch:** adds the client argument `-xls=ext`.
- **Workshop tag rules:** see §2.

### Trebuchet command line (`Trebuchet/Program.cs`, `App.axaml.cs`, `Constants.cs`, `Utils/AppConstants.cs`)

- **Edition switches** (`ParseEditionArgs`):
  - `--live` selects Legacy, `--enhanced` selects Enhanced.
  - `--ptc` alone, or `--enhanced --ptc`, selects Enhanced PTC.
  - `--live` combined with `--enhanced` or `--ptc` is a conflict and selects nothing.
  - No switch shows the edition picker window.
- **`--catapult`:** at the first tick, start every server instance that is not running.
- **`--experiment`:** enables experimental options (also on via `UIConfig.Experiments`).
- **`--restart`:** bypasses the single-instance check; added automatically on self-restart.
- **`--send-ctrl-c <pid>`:** helper mode, checked first in `Main`. The process only attaches to that console, sends Ctrl+C and exits with a code: 0 delivered, 2 attach failed, 3 console shared with another server, 4 failed, 5 unsupported (`TrebuchetLib/Processes/ConsoleControl.cs`).
- **Single instance:** named mutex `TotTrebuchet`. A second start focuses the existing window (`FocusWindow` via user32) and exits. The mutex is shared by all editions and by `boulder bot`.
- **Edition picker:** `GameBuildWindow` with Legacy, Enhanced and Enhanced PTC buttons (`ViewModels/GameBuildViewModel.cs`). It stays usable if opening fails.
- **Self-restart** (`App.RestartProcess(asAdmin)`): relaunch with the same arguments plus the edition switches and `--restart`. `asAdmin` uses the `runas` verb (UAC).
- **Run at logon:** `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`, value names `TotTrebuchetLive`, `TotTrebuchetEnhanced`, `TotTrebuchetEnhancedPTC`, value `"<exe>" <edition args>` (`Utils.GetAutoStartValue`).
- **Window title:** `Tot!Trebuchet — <Edition>`.
- **First Enhanced or PTC open:** if that edition's UI file is missing, it is seeded from the Legacy UI file (culture, theme, folded menu, warning on kill, process performance, experiments, debug mode, console filters).

### Boulder CLI (`Boulder/Program.cs`, `Boulder/Commands/*`, `tot-lib/CommandLine/*`)

- **Root options:** `--live`, `--enhanced`, `--ptc`, `--experiment`, recursive, accepted before or after subcommands. `--live` combined with `--enhanced`/`--ptc` fails validation. Unknown options are errors; the removed alias `--testlive` is rejected.
- **`lamb client`:**
  - Options `--modlist/-m`, `--save/-s`, `--battle-eye/-b`, `--auto-connect/-a <trebuchet://clients/<profile>/<conn>>`.
  - Starts the game the same way the GUI does, then Boulder exits.
- **`lamb server`:**
  - Options `--modlist/-m`, `--save/-s`, `--instance/-i`.
  - First attaches to running servers; refuses if the instance already runs (exit 1).
  - Runs the pre-launch update, then starts.
- **`kill server [instance=0]`, `kill client`:** find the process (WMI) and kill it.
- **`bot`** (`Boulder/BotHost.cs`): headless launcher tick plus the Discord bot. Details in §8.
- **Exit codes:** commands return the error code of the exception (`GetErrorCode`).
- **Logging:** `logs/boulder<date>.log` (7 days) plus a coloured console sink.
- **Startup checks:** refuses to start when the profile directory is unavailable (§9). Answers the Ctrl+C helper call the same way Trebuchet does.
- **`tot-lib/CommandLine`:** a fluent builder over System.CommandLine (`CommandBuilder.Create`/`CreateInvokable`, `Options.Create<T>`, `Arguments.Create<T>`, `SetServiceConfiguration`). Each invokable command gets its own DI container.

---

## 2. Steam integration (`TrebuchetLib/Services/Steam.cs`, the DepotDownloader fork, `SteamWorksWebAPI`)

### Session and login

- **Login is anonymous only:** `ContentDownloader.InitializeSteam3(null, null, cellId)` leads to `steamUser.LogOnAnonymous()`. No account, password or guard input in the UI.
- **Session start:** created lazily on first use. `Connected`/`Disconnected` events; the Steam widget has a Connect button.
- **Downloader config:** CellID is always 0 (Config.CellId is unused for downloads). `MaxDownloads` comes from Config (1–16, default 8). `VerifyAll` from Config.
- **Paths:** depot config directory `<DataDir>/Workshop/.DepotDownloader/`; account store `<DataDir>/Workshop/<VersionFolder>/account.config`.
- **Reconnect:** after 3 build-ID lookups in a row return 0 while idle, the stale connection is dropped and the next check reconnects.
- **One operation at a time:** status `StandBy`, `QueryingModDetails`, `UpdatingServers` or `UpdatingMods`. A second operation throws `OperationCanceledException("Operation is already on going")`. `CancelOperation()` cancels the current token (Cancel button in the Steam widget).
- **Progress:** `DepotDownloader.Progress(current, total, publishedId)`; `IsFile` when the published ID is not 0. Forwarded to the global Steam widget and to per-mod rows in mod lists (`Services/Progress.cs`, `ViewModels/SteamWidget.cs`, `ModProgressViewModel.cs`). Progress can be redirected temporarily, for example to onboarding dialogs (`SetTemporaryProgress`/`RestoreProgress`).
- **Steam log lines:** DebugLog and the DepotDownloader console output are redirected into the app log as `[ContentDownloader] ...`.

### Server install and update

- **`UpdateServerInstances`:** downloads instance 0 (`DownloadAppAsync(ServerAppId, branch "public")`) into `<DataDir>/<VersionFolder>/ServerInstances/Instance_0`.
  - On success it writes the build ID into the file `buildid` (plain number) at the instance root, unless Steam reported 0.
  - Instances 1..N-1 are copied from instance 0 only when stale: missing binary, build ID differs, or the marker file `trebuchet-copy-incomplete` is present.
  - Copy procedure: delete the instance, write the marker, deep-copy, delete the marker.
  - A failed instance 0 download leaves the other instances untouched.
- **Build check:** `GetSteamBuildId` forces app info refresh and reads the build of the `public` branch. `GetInstalledInstances` counts instance folders that contain the shipping binary.
- **Saved junctions:** `RemoveAllSymbolicLinks` removes the `Saved` junctions of instances before copying (so junctions are not copied).

### Workshop mods

- **Download:** `DownloadUGCAsync(apps [440900, 931180], ids, "public")` into `<DataDir>/Workshop/<appId>/<modId>/`.
- **Status per mod:** the depot config (`InstalledUGCManifestIDs`, protobuf) is compared with Steam's `hcontent_file`.
  - `Missing`: not installed.
  - `Corrupted`: the stored manifest is `INVALID_MANIFEST_ID`.
  - `Updatable`: manifest differs.
  - `UpToDate`.
- **Mod path resolution** (`AppFilesEx.TryGetModPath`):
  - A mod ID resolves to the first `*.pak` in `Workshop/440900/<id>/`, then in `931180/`.
  - Enhanced IoStore: a `*.ucas` + `*.utoc` pair is accepted, and any file in the folder is then used as the path.
  - Non-numeric entries are local paths and must exist.
- **Mod details:**
  - Source: Steam Web API `ISteamRemoteStorage/GetPublishedFileDetails/v1` (POST, form-encoded).
  - Cache 15 min; `fresh: true` bypasses it.
  - HTTP or JSON failures give no result (an empty list means "no answer").
  - Missing tags are filled through SteamKit `GetPublishedFileDetails` with tags (`EnrichEmptyTagsFromSteamKit`).
- **Change notes:** `GetLatestModChange` reads the SteamKit change history (last 5 entries, newest by time) for the Discord mod-update log.
- **Workshop search** (`ViewModels/WorkshopSearchViewModel.cs`, `Windows/WorkshopSearch.axaml`):
  - SteamKit `QueryPublishedFileSearch(appId 440900, term, 20 per page, page, requiredTags, excludedTags)`, with a client-side tag filter as safety net.
  - Pagination: first, next, previous; max page = ceil(total/20).
  - Each result shows title, preview image, short description, size, subscribers, votes, last update (humanized) and tags.
  - Result actions: "Add to list" and "Open web page" (`https://steamcommunity.com/sharedfiles/filedetails/?id={0}`).
- **Mod compatibility** (`Constants.IsWorkshopModCompatible`):
  - The consumer app ID must be 0, 440900 or 931180.
  - Enhanced and PTC reject only mods tagged `legacy` (case-insensitive).
  - Legacy rejects mods tagged `Enhanced`, or whose title matches `\bEnhanced\b`, `\bUE5\b` or `\bUE\s*5\b`.
  - Search exclusion tag: Legacy excludes `Enhanced`, Enhanced and PTC exclude `legacy`; no tag is ever required.
  - Enforced when a mod is added from search (`ModListViewModel.Add`, error dialog) and before a client launch (`Steam.EnsureModsCompatibleWithEdition` throws with the titles). Server launches are not checked.

### Update checks and file verification (`Launcher.cs`, details in §5)

- **Verify files** (dashboard, with confirmation; only when nothing runs):
  - Deletes the depot config directory, so every mod is re-verified.
  - Deletes `buildid` of instances ≥1 (`InvalidateInstanceCopies`).
  - Clears the mod details cache.
  - Then runs `UpdateServers` and `UpdateMods`.
- **Remove unused mods** (Toolbox): installed UGC IDs that are in no mod list and no sync profile are removed from the depot config and their files deleted. Dialog shows the count, asks for confirmation and shows progress (`Services/Operations.cs`).
- **Mod folder watcher:** a FileSystemWatcher on the Workshop folder (64 KB buffer, restarted on error) rebuilds the matching rows of open mod lists.
- **Steam Web API client** (`SteamWorksWebAPI/`): host `api.steampowered.com`.
  - Used: `ISteamRemoteStorage/GetPublishedFileDetails/v1`, `ISteamRemoteStorage/GetCollectionDetails/v1` (POST, 60 s timeout).
  - Also implemented: `IPublishedFileService/QueryFiles/v1` and `ISteamUser/GetPlayerSummaries/v2`; no API key handling is used.
  - Response models: `PublishedFile` (JSON snake_case: `consumer_app_id`, `creator_app_id`, `file_size`, `hcontent_file`, `preview_url`, `time_updated`, `tags[{tag}]`, ...) and collection details (`children[].publishedfileid`).

---

## 3. Mod lists, sync lists, import/export

### Mod list profile (`TrebuchetLib/ModListProfile.cs`, `ModListProfileRef.cs`)

- **File:** `<ProfileRoot>/<VersionFolder>/Modlists/<name>.json`.
- **Content:** `{ "Modlist": [ "<workshopId>" | "<absolute .pak path>" ... ] }`. Order is the load order.
- **Internal reference:** `trebuchet://mods/<url-escaped name>`.

### Sync profile (`SyncProfile.cs`, `Services/AppSyncFiles.cs`, `ViewModels/Panels/SyncPanel.cs`)

- **File:** `<ProfileRoot>/<VersionFolder>/Sync/<name>.json`.
- **Content:** `{ "SyncURL", "Modlist", "ClientConnections" }`. A `null` from a remote file is read as an empty list.
- **Sync from a Steam collection:** URL host `steamcommunity.com` with `?id=` gives the collection children's IDs as the mod list.
- **Sync from any other URL:**
  - HTTP GET, 15 s timeout, Content-Type must be `application/json`, maximum 10 MB.
  - The body is imported as a full SyncProfile JSON that **replaces** the file. SyncURL is overwritten by the remote value (empty if the remote file has none).
- **UI:** a missing URL is asked for first. Mods and connections are shown read-only. A sync profile can be chosen as the mod list of the client or of server instances.
- **Delete:** with confirmation; an empty list is allowed (no default sync profile is recreated). A deleted sync selection falls back to the first sync profile or the default mod list (`ResolveModListSelection`).
- **Internal reference:** `trebuchet://sync/<name>`; client connections `trebuchet://sync/<name>/<connection>`.

### Import and export formats (`Services/Importer/*`, `ModlistExport.cs`)

- **JSON** (`JsonImporter`): `{ "Modlist": [...] }`, property names case-insensitive. Each entry must be a numeric ID or a `.pak` path (a leading `*` is trimmed); otherwise the import fails.
- **Text** (`PlainTextImporter`):
  - One entry per line (split on `Environment.NewLine`).
  - A number becomes an ID. A `.pak` path whose parent folder name or file name is numeric becomes that ID. Other `.pak` paths are kept as paths. A leading `*` is trimmed.
  - Export writes the resolved absolute path of each mod and fails if one cannot be resolved.
- **Auto-detect:** tries each importer in turn (`ModlistImporter.GetFormat`/`Import`).
- **Edit as text** (Mods panel): opens the resolved paths in a text dialog and parses the result as text, in a loop until it parses or is cancelled.
- **Profile file menu** (all profile types, `ViewModels/FileMenuViewModel.cs`):
  - Create, Import (JSON file picker, into a new name), Delete (with confirmation), Rename, Duplicate, Export (save the JSON file; only single-file profiles: mod lists, sync), Open folder (`explorer.exe`).
  - Name validation: not empty, not taken, no invalid file name characters. Suggestions are made unique with " (2)", " (3)", ...
  - Delete is blocked while a server instance uses the profile (`ProfileInUseByInstances`).
  - Rename updates every `Config` reference (`Config.ReplaceReference`, case-insensitive).

### Mod list editor (`ViewModels/ModListViewModel.cs`, `ModListDisplayViewModel.cs`, `Services/ModFileFactory.cs`, `ModFileBuilder.cs`)

- **Row types:**
  - `WorkshopModFile`: has Steam metadata.
  - `PublishedModFile`: ID only, metadata not loaded yet.
  - `LocalModFile`: a path.
  - `UnknownModFile`: Steam returned `creator_app_id` 0 (deleted or hidden mod).
- **Row information:** title, size, last update, status (Missing / Corrupted / Updatable / UpToDate), download progress.
- **Row actions:** Update (only when downloads are allowed), Remove from list, Open workshop page.
- **Adding mods:**
  - From Workshop search, with the edition check; duplicates are ignored.
  - Dropping `.pak` files onto the list.
  - Drag-and-drop reorder (`tot-gui-lib/ItemDragBehavior.cs`).
- **List-level actions:** "Refresh" re-queries metadata and bypasses the cache. "Update" downloads the mods of the list. The total size is shown.
- **Display-only view** (never changes the stored order):
  - Sort by load order (index 0, direction ignored), Updated (mods without a timestamp go last), Name (culture, case-insensitive) or Size; ascending or descending.
  - Search is a case-insensitive regex over title, exported value (ID or path) and file path. A 100 ms regex timeout and a 200 ms total scan budget lead to the error "timeout". An invalid regex shows an error.
  - Shows "x of y". A Reset command clears sort and search.
  - Reorder is only allowed when no sort or search is active and the list is not read-only.
- **Read-only mode** (sync lists): entries and order are kept; delete is disabled, including delete actions captured earlier.
- **Mod mismatch to new list** (`ModMismatchLog.cs`, `ModListPanel.OnCreateFromMismatch`):
  - Scans the client log folder `ClientPath\ConanSandbox\Saved\Logs` (junctions resolved) for `ConanSandbox*.log`, newest first, at most 10 files, opened with shared read/write.
  - A mismatch is found from one of three line shapes: `from NMT_Failure ModMismatch:`, `FailureDetails = ModMismatch, ErrorString = ... , Driver = `, `Details: ModMismatch Error: '...'`.
  - The server address comes from `NMT_CloseReason: (Server Disconnect Reasons) <addr>` or `LogNet: Browse: <addr>/...`. The time comes from the `[yyyy.MM.dd-HH.mm.ss:fff]` prefix (UTC).
  - Entries `Name (id)`: names may contain brackets and commas. Entries without an ID are listed in the dialog and left out of the list.
  - Of the three lines of one refusal, the longest list is kept.
  - Creates a new mod list with the suggested name "Server <addr>" (or the time).

### Utilities

- `ModListUtil.TryParseModId`: a number, or a `.pak` whose folder name is the ID, or a directory whose name or parent name is the ID.

---

## 4. Client profiles, game launch, INI writing, game file management

### Client profile (`TrebuchetLib/ClientProfile.cs`, `ViewModels/Panels/ClientProfilePanel.cs`)

- **Storage:** folder `<ProfileRoot>/<VersionFolder>/ClientProfiles/<name>/`, file `profile.json`. The folder **is** the game `Saved` folder (databases, Config, Logs). A missing `profile.json` in an existing folder is recreated.
- **Fields and defaults:**

| Field | Default |
|---|---|
| `AddedTexturePool` | 0 (UI slider 0–4000, step 100) |
| `BackgroundSound` | false |
| `EnableConsoleOnHotkey` | false |
| `ConsoleHotkey` | "Insert" |
| `ConfiguredInternetSpeed` | 50000 (experimental) |
| `CPUThreadAffinity` | 0xffffffffffff |
| `EnableAsyncScene` | false (experimental) |
| `Log` | false |
| `LogFilters` | list of 39 entries |
| `MountModsInPlace` | false (Enhanced only) |
| `ProcessPriority` | 0 |
| `RemoveIntroVideo` | false |
| `TotAdminDoNotLoadServerList` | false |
| `UltraAnisotropy` | false |
| `UseAllCores` | false |
| `ClientConnections` | `[ {Name, IpAddress, Port, Password} ]` |

- **Panel:** available only when the client path is valid **and** `ManageClient` is on. Shows the profile size. Connections are edited inline (IP must parse, port 0–65535); every row saves and can be deleted.

### Client launch (`Launcher.CatapultClientProcess`)

1. Refuse if the profile is locked: the game runs and its `Saved` junction points at this profile.
2. Point the junction `<DataDir>/GameSaved` at the profile folder (the game's `Saved` is a junction to `GameSaved`).
3. Write the INI files (below).
4. If auto-connecting: validate IP and port, then write `Game.ini` `[SavedServers] LastConnected=ip:port`, `LastPassword=...` and `[SavedCoopData] StartedListenServerSession=False`.
5. Check mod compatibility with the edition (§2).
6. Write the mod list file `%TEMP%\trebuchet-mods-client-<guid>.txt` (resolved paths, one per line; the previous file is deleted; files older than 30 days are swept at first use).
7. Arguments: `[-xls=ext (PTC)] [-log] [-useallavailablecores] -modlist="<file>" [-continuesession (auto-connect; the original passes `--continuesession`, which Enhanced does not take)]`.
8. Start the binary (BattlEye or plain) with the working directory set to the binary's folder. Then find the real game process: WMI by edition process name, started no earlier than 2 s before the parent, under the client install root (directory-boundary safe), polled for up to 20 s with 25→100 ms backoff.
9. Apply priority and affinity (see §5).

- **Preconditions in the dashboard:** a Steam client process (`steam.exe`) must run, otherwise an error dialog. BattlEye is a per-session toggle and is not saved.
- **Dashboard client card** (`ViewModels/ClientInstanceDashboard.cs`):
  - Select save and mod list (mod lists plus sync lists); the choice is saved in `Config.SelectedClientProfile` and `SelectedClientModlist` as URIs.
  - Launch; Launch & connect (direct if exactly one connection, otherwise a popup); connect to a chosen connection (from the client profile or the sync profile).
  - Kill (confirmation if `DisplayWarningOnKill`); update the mods of the list; update-needed badge; process stats.
- **Attach to a running client:** found by WMI scan (newest matching process).

### Client INI writing (`TrebuchetLib/YuuIni/YuuIniClientFiles.cs`, `IniSettingAttribute.cs`, `IniDocumentExtensions.cs`)

- **Parser:** Yuu.Ini with a custom section regex `\s*[^\[\]]*\s*`, which tolerates empty section names. Duplicate sections are merged before writing.
- **`SetParameter`:** removes every existing key with that name and inserts the new one at index 0.
- **Paths:** Saved paths are resolved through the junction chain (reparse points) to avoid RedirectionGuard error 448.
- **Edits applied at every launch:**

| File | Edit |
|---|---|
| `<Client>\ConanSandbox\Config\DefaultEngine.ini` (install folder) | `[/Game/Mods/TotAdmin/PreLoad/Tot_W_NoServer.Tot_W_NoServer_C] NoServerListAutoRefresh=true\|false` |
| User `GraniteBaking.ini` | `[/script/granitematerialbaker.granitebakingsettings] Quality=High\|Medium` (UltraAnisotropy) |
| `DefaultGame.ini` (install folder), `[/Script/MoviePlayer.MoviePlayerSettings]` | Remove every `+StartupMovies`. If intro is kept, add `StartupUE4`, `StartupNvidia`, `CinematicIntroV2`; otherwise set `bWaitForMoviesToComplete=True`, `bMoviesAreSkippable=True` |
| User `Engine.ini` | `[Audio] UnfocusedVolumeMultiplier=1.0` or `0,0` (literal comma: quirk, keep for parity) |
| User `Engine.ini` | `[Core.Log]` cleared then refilled from LogFilters; `Critical` is written as `Fatal`; the section is removed if the list is empty |
| User `Engine.ini` | `[/script/engine.physicssettings] bEnableAsyncScene` (the profile value only in experiment mode, otherwise the default) |
| User `Engine.ini` | `[SystemSettings] dw.MountModsInPlace=1` (Enhanced and option on); otherwise only that key is removed, and the section is dropped if empty |
| `DefaultScalability.ini` (install folder) | `[TextureQuality@3] r.Streaming.PoolSize=1500+AddedTexturePool`, `r.MaxAnisotropy=16\|8` |
| User `Game.ini` | `[/script/engine.player] ConfiguredInternetSpeed` (the profile value only in experiment mode) |

- **Console hotkey** (`ConsoleHotkeySettings.cs`):
  - Only when enabled; edits `Input.ini` (edition-specific user folder) **textually**: keeps comments, history, encoding (BOM detection) and line endings.
  - Ensures a plain `ConsoleKeys=<Key>` in `[/Script/Engine.InputSettings]` and converts an old `+ConsoleKeys=`/`.ConsoleKeys=` for the same key. `!ConsoleKeys` and `-ConsoleKeys` are respected.
  - Writes atomically (temp file and move) and does not rewrite an unchanged file.
  - Supported keys: Insert, Home, End, PageUp, PageDown, Pause, ScrollLock, Tilde, F1–F12.

### Game file management, the Saved junction (`Services/Operations.cs` `OnBoardingApplyConanManagement`, `SavedDirectorySwitch.cs`, `AppFiles.SetupFolders`)

- **Folders at start:** `SetupFolders` creates ServerInstances, ClientProfiles, ServerProfiles, Modlists, Sync, Workshop and `EmptyGame`. If `GameSaved` is not a link, it is created as a junction to `EmptyGame`.
- **States of `ClientPath\ConanSandbox\Saved`:**
  - Missing: managed creates a junction to `GameSaved`; unmanaged copies a chosen Trebuchet save back into a new real folder.
  - Junction but not managed: remove the junction and copy a chosen save back.
  - Real folder and managed: import the game save into a new client profile (name asked), then replace the folder with a junction.
  - Junction to the wrong target: repaired to `GameSaved`.
  - The import copies to a hidden staging folder `.trebuchet-copy-<guid>` next to the profile folder, moves it into place, and is cancellable with progress. `SavedDirectorySwitch.ReplaceWithLink` renames the original to `Saved.trebuchet-backup-<guid>`, creates the junction, rolls back on failure, then deletes the backup (or keeps it and logs it).
- **Elevation:** if the client folder is not writable, a UAC dialog appears, settings are saved, and Trebuchet restarts elevated.
- **Junction repair:** `RepairBrokenJunctions` runs at every start (after onboarding).

### Copy engine (`DirectoryCopy.cs`, `CopyConcurrencyController.cs`, `Tools.DeepCopyAsync`)

- One copy job at a time (global gate).
- 4 to 8 concurrent file workers. Every second, Windows CPU and memory figures and measured I/O latency adjust the limit:
  - CPU ≥80%, memory ≥85%, free RAM <1 GiB, or I/O ≥40 ms: minus 2 workers (minimum 4).
  - Two quiet samples in a row (CPU ≤60%, memory ≤75%, free RAM ≥1.5 GiB, I/O ≤15 ms): plus 1 worker (maximum 8).
  - Missing metrics: back to 4.
- Shared token bucket of 300,000,000 B/s with a small burst; one 256 KiB buffer per worker.
- Temp files per file; progress throttled to 10 updates per second; cancelling or a failure stops all workers and cleans up.
- Directory junctions are not traversed. An optional skip predicate is used to leave out `ExtractedMods`.

### Profile directory move (`ProfileDirectoryMove.cs`, `Operations.OnBoardingChangeProfileDirectory`, `SettingFields/AppDataDirectoryField.cs`)

- **What moves:** ClientProfiles, ServerProfiles, Modlists, Sync and Backups of the current edition. Legacy backups sit at `<root>/Backups`, the others at `<root>/<Version>/Backups`.
- **Preconditions:** nothing running or starting, Steam idle.
- **Target checks:**
  - Not empty and writable.
  - Not a network path (`\\`).
  - Not inside the current data or the game install, and the current data not inside it (Overlap).
  - Not already holding data (HasData: offer to use the existing data instead, and the old data stays unused).
  - Not holding a `Backups` folder that is not ours (Occupied).
  - No unfinished marker (Unfinished: discard offered).
- **Refused while:** any save folder under the root is a link (`FindLinks`).
- **Flow:**
  1. Measure files and bytes and show them with the free space.
  2. Copy, skipping `ExtractedMods`, with the marker `<target>/<Version>/.trebuchet-move-unfinished`.
  3. Compare file and byte counts; fail if the source changed. On failure or cancel, delete the copy.
  4. Retarget the `Saved` links of the client and of every instance.
  5. Set `Config.ProfileDirectory` and `ProfileDirectoryCleanup`, then save. If saving fails, the values are reverted.
  6. Restart.
- **Next start** (`FinishCleanup`): delete the old folders, but only if the new root holds at least the same bytes; then remove the marker. Nothing is done while the new root is unavailable.
- **Reset:** moves back to Documents the same way.
- **Startup guard:** if `ProfileDirectory` is set and `<it>/<Version>` is missing, startup throws with a message naming the directory and how to go back to Documents (the same check exists in Boulder).

### Data directory (`Config.DataDirectory`)

- The folder for server instances and the Workshop.
- Default: `%PROGRAMDATA%\totchinuko\trebuchet`.
- A custom value must exist and be writable; it is validated once per value and falls back to the default when invalid.
- Change or reset only switches the setting (nothing is moved; data is downloaded again) and then restarts.

---

## 5. Server profiles, instances and automation (`ServerProfile.cs`, `Services/Launcher.cs` ~3000 lines, `ServerMacros.cs`, `ServerUpdateTracker.cs`, `CrashRestartGuard.cs`)

### Server profile (`<ProfileRoot>/<Version>/ServerProfiles/<name>/profile.json`; the folder is the server `Saved` folder)

- **Fields and defaults:**

| Group | Fields (defaults) |
|---|---|
| Server | `ServerName` ("Conan Exiles Dedicated Server"), `ServerPassword`, `AdminPassword`, `MaxPlayers` (30), `ServerRegion` (0..5: Europe, North America, Asia, Australia, South America, Japan), `Map` ("/Game/Maps/ConanSandbox/ConanSandbox"; presets from `maps.json`: Exile Land, Siptah, Savage Wild, Sapphire Exile, MagMell, Wolves Beyond the Border), `VoiceChatMode` (0 unchanged, 1 off, 2 on), `AdditionalArguments`, `SudoSuperAdmins` (Steam IDs), `DisableHighPrecisionMoveTool` |
| Restart behaviour | `KillZombies` (false), `ZombieCheckSeconds` (300, minimum 30 in UI), `RestartWhenDown` (false), `RequiresRestartFileCheck` (true), `AutoRestart` (false), `AutoRestartDailyTime` ([12:00]), `AutoRestartMaxPerDay` (0 = unlimited), `AutoRestartMinUptime` (2 h, minimum 10 min) |
| Warnings and messages | `UseRestartWarnings` (false), `RestartWarnings` ([5 min, 3 min, 1 min] with texts), `RestartEarlyWhenEmpty` (true), `MessageRestarted` ("Restarting the server... Reason: {reason}"), `MessageReady`, `MessageShutdown` |
| Backups and scripts | `BackupOnShutdown`, `BackupDirectory`, `BackupLimitEnabled`, `BackupLimitDays` (7), `ScriptMode` (0 none, 1 before start, 2 at shutdown before backup, 3 at shutdown after backup), `ScriptPath`, `ScriptArguments` |
| Performance | `MaximumTickRate` (30), `UseAllCores` (true), `ProcessPriority` (0 Normal, 1 AboveNormal, 2 High, 3 RealTime, 4 Unchanged), `EnforceProcessSettings`, `CPUThreadAffinity` |
| Network | `GameClientPort` (7777; raw UDP = port+1, display only), `SourceQueryPort` (27015), `EnableMultiHome`, `MultiHomeAddress`, `EnableMultiHomeHttp` (true) |
| RCon | `EnableRCon`, `RConPort` (25575), `RConPassword`, `RConMaxKarma` (60), `RConBroadcastMethod` (0 broadcast, 1 server, 2 totpop) |
| Anti-cheat | `EnableVAC`, `EnableBattleEye` |
| Discord | `DiscordWebHookNotifications` (several URLs split by newline, comma, semicolon or space), `DiscordBotName` (macros allowed), `DiscordTimestamp` (send as an embed with a timestamp), `NotifyExternalIpChange` |
| Other | `Log`, `NoAISpawn`, `ThrallMaxRelevantDistance` (0 = do not write, maximum 100000), `MountModsInPlace` (Enhanced), `LogFilters` (40 defaults including the required `LogOnlineSubsystemFls=Fatal`) |
| Sequences | `StoppingSequence`, `StartingSequence` |

- **Required log filter:** `LogFilterRules.EnsureRequiredServerFilters` adds `LogOnlineSubsystemFls=Fatal` when that category is missing.
- **Localized defaults** (`Trebuchet/Services/LocalizedDefaults.cs`): untouched default texts (in any known language) follow the UI language; texts the user wrote are kept.
- **Example save** (`Services/ExampleServerProfile.cs`): created once, named "Example-All-Options" or "Beispiel-Alle-Optionen", never picked as the default, never overwritten.
  - Starting sequence: main action, wait online, broadcast, Discord webhook (placeholder `hhttps://...` that never sends).
  - Four warnings starting at 15 min; a sample script.
- **Default profile rule** (`GetDefault`): the first folder or file alphabetically (excluding the example names), else "Default" (created if missing).

### Server launch (`CatapultServer`/`CatapultServerProcess`/`StartServerProcess`)

1. Wait for any running shutdown task of the instance (backup).
2. If the save has a StartingSequence, run it; its main action starts the server.
3. Guard against starting the same instance twice; refuse if the profile is locked (another running instance's `Saved` junction points at it).
4. Pre-launch update (`PerformCatapultUpdates`), serialized by a gate:
   - Skipped when AutoUpdate is Never.
   - Check mod updates and download only the outdated mods. If Steam does not answer and no server is busy, update all mods.
   - The server update runs only when no server runs or starts: check the build, record an install attempt, and update if needed or if the instance copies are stale.
   - A failure aborts the start ("Pre-launch update failed").
5. Junction `Instance_N\ConanSandbox\Saved` → profile folder; write the INI files (below); run the script if ScriptMode is "before start".
6. Write the mod list file `%TEMP%\trebuchet-mods-server<N>-<guid>.txt`.
7. Arguments: `<Map> [AdditionalArguments] [-log] [-useallavailablecores] -MaxPlayers=N -modlist="<file>" [-MULTIHOME=ip [-MULTIHOMEHTTP=ip]]`.
8. Start `ConanSandboxServer.exe`, working directory = instance folder, no shell. Then find the shipping child: WMI by name, started no earlier than 2 s before, path matching that instance's binary (case-insensitive on Windows), up to 20 s, still searched after the proxy exits.
9. Priority and affinity: skipped when priority is 4 (Unchanged). The mask is clamped to `Environment.ProcessorCount` bits. `EnforceProcessSettings` re-applies both on every tick if the server changed them.
10. Append the start time to `<DataDir>/<Version>/ServerInstances/start-dates.json` (`[{Instance, Date}]`, last 50 kept); used for the max-restarts-per-day rule.

- **Process watcher** (`ConanProcessBuilder.BuildServer`):
  - A LogReader on the game log (from the beginning for new launches).
  - A SourceQueryReader on 127.0.0.1:QueryPort (1500 ms timeout, every 2000 ms).
  - RCon on 127.0.0.1:RConPort when enabled.
  - Invalid ports are tolerated: no query or RCon then.
- **Automatic retry of a failed automatic start:** after 1 min, subject to the crash guard; stopped by a manual stop or kill. When the guard is exhausted, a crash-loop Discord notice is sent.
- **Attach to servers that already run** (`FindExistingServers`):
  - WMI finds shipping processes; the instance is identified from the executable path.
  - Server info is read from the instance INIs: Engine `[OnlineSubsystem] ServerName`, `[URL] Port`, `[OnlineSubsystemSteam] GameServerQueryPort`; Game `[RconPlugin] RconEnabled/RconPort/RconPassword`.
  - Failures are retried and logged once per minute per instance.
  - At startup, auto-starts wait up to 5 ticks if more server processes exist than were attached (protection against starting twice).
- **First tick:**
  - With `--catapult`, every instance that is not running is started in the background.
  - Otherwise only instances whose save has `RestartWhenDown`.

### Process states (`ProcessState`: NEW, FAILED, RUNNING, ONLINE, CRASHED, STOPPING, STOPPED; `Processes/ConanServerProcess.cs`)

- **Transitions:**
  - NEW → RUNNING when not exited.
  - RUNNING → ONLINE when the source query answers.
  - RUNNING or ONLINE → CRASHED when the process exited.
  - STOPPING → STOPPED when the process exited.
  - FAILED → CRASHED.
- **Hang detection:** a "not responding" probe with a timestamp. After `ZombieCheckSeconds` without a response: CRASHED plus kill when `KillZombies` is on, otherwise only a warning.
- **Stop chain** (`SendShutdown`):
  1. Ctrl+C through the helper process, unless the console is shared with another server; 45 s grace.
  2. RCon `shutdown`; 3 min grace.
  3. Close the main window; 3 min grace.
  4. Kill the process tree.
  - A step that could not be delivered hands over to the next one at once.
- **Restart:** stop with `RequestRestart=true`; after STOPPED the server is started again.
- **Kill:** cancels the sequence and kills the process tree.
- **Stats:** CPU %, memory, peak memory, PID, players/max, status, uptime (`ViewModels/ProcessStatsLight.cs`; shown when `DisplayProcessPerformance` is on).

### Launcher tick (every 2 s; GUI timer in `ViewModels/TrebuchetApp.cs`, headless `Services/LauncherTickLoop.cs`)

- **Stage order** (each stage isolated; an error is logged and the next stage runs):
  1. Clean stopped processes.
  2. Release held starts.
  3. Find client and servers (WMI; every tick while something is missing, otherwise every other tick).
  4. Periodic update check.
  5. Automatic restarts.
  6. RequiresRestart.txt check.
  7. External IP check (async).
  8. Refresh all processes in parallel, then enforce process settings.
- **Watchdogs:**
  - A tick that does not finish in 2 min is skipped until it completes; never two ticks at once.
  - GUI only: a tick hung for more than 10 min triggers a crash-restart, and 30 failed ticks in a row trigger the crash handler.
- **Keep system awake:** while a server runs and `KeepSystemAwake` is on (`SetThreadExecutionState`, `Trebuchet/Utils/PowerManagement.cs`).

### After a server stops (`CleanStoppedProcesses`/`FinishStoppedServer`)

- A process reported as crashed that still exists keeps being killed until it is gone; no new server is started meanwhile.
- Shutdown automation runs outside the tick and the instance shows "shutting down" meanwhile:
  - Script if ScriptMode 2, then backup if `BackupOnShutdown`, then script if ScriptMode 3.
- Then:
  - A restart request starts the server again (held while an update round is waiting for other servers).
  - A crash with `RestartWhenDown` restarts if the crash guard allows: **3 restarts per 15 min per instance**. Otherwise a crash-loop notification is sent.
- Discord notifications: on CRASHED `NotificationServerCrash`; on ONLINE `MessageReady` or `NotificationServerOnline` (`OnServerStateChanged`).

### Scheduled daily restarts (`PerformAutomaticRestarts`, `GetRestartStartTimes`, `GetNextDailyRestart`)

- **Conditions:** the server runs and is not stopping; no sequence; no pending restart; not paused; `AutoRestart` on; uptime ≥ max(MinUptime, 10 min); today's start count < MaxPerDay (if > 0).
- **Timing:** the configured daily time is when the server **goes down**. The countdown starts one warning lead earlier (the longest warning when warnings are on and there is no custom stopping sequence), wrapping around midnight. The tick fires inside a 5-minute window after the start time.
- **Reason:** `NotificationServerAutomatedRestart`.
- **Postponed restart:** when the pause ends, the restart postponed by it runs.

### Restart flows

- **`RestartServerAsync`:**
  - A custom StoppingSequence takes priority.
  - Otherwise, with warnings on, the built-in countdown runs: each warning is broadcast at its time; the countdown ends early when the server empties (if `RestartEarlyWhenEmpty`) or no longer runs. Then `MessageRestarted` (or the stop notification sent to Discord only), then the restart.
  - Otherwise: Discord stop notification, then restart.
- **Timed countdowns** (dashboard, Discord):
  - `CloseServerIn` / `RestartServerIn(delay, reason)`: a first message, then the warnings of the save that fit inside the delay.
  - Stop warnings use `NotificationTimedStop` with `{minutes}`; restart warnings use the save's texts plus `NotificationTimedRestart`.
  - A delay of 0 acts at once.
- **Pause automatic restarts** (`PauseAutomaticRestarts`): pauses schedule, update and RequiresRestart restarts for a duration.
  - A running restart countdown is postponed and players get `NotificationRestartPostponed`. Otherwise the countdown is cancelled and players get `NotificationCountdownCancelled`.
- **`PostponeRestart(shift)`:** new end = max(old end, now) + shift; the pause ends one warning lead before it. If that pause would be under 1 min, a new countdown to the new end is started instead.
- **`PostponeStop(delay)`:** replaces the stop countdown.
- **`ExtendAutomaticRestartsPause`:** extends a running pause.
- **`CancelCountdown`:** an automatic countdown sets a 30-minute hold on automatic restarts (`BotCommands.CancelHoldMinutes`); a manual one just ends.
- **`ResumeAutomaticRestarts`:** a postponed restart goes back to its originally planned time with the warnings that still fit.
- **Notices:** player notices for one instance are serialized in order; callers may skip waiting for them (`waitForNotice:false`).
- **Dashboard dialogs** (`ViewModels/InnerContainer/ServerActionDelayDialogue.cs`):
  - Stop: presets 1, 5, 10, 15, 30, 60 min.
  - Restart: presets 1, 5, 10, 15, 30, 60, 120 min.
  - Both: "now", custom minutes up to 1440, cancel.
  - Pause: presets 30, 60, 120, 180, 240, 360 min, custom default 90. While a countdown runs, the dialog offers "only cancel" or a pause.

### Updates while running (`PerformPeriodicUpdateCheck`, `StartUpdateRound`, `ServerUpdateTracker`)

- **When:** only while Steam is idle. Interval `Config.UpdateCheckFrequency`, clamped to 1 min–365 days (default 5 min). A failed check is retried after 1 min, and nothing restarts on a failed check.
- **Restarts only when** `AutoUpdateStatus == CheckForUpdates (2)`.
- **Mod check:** fresh details for the mods of every instance's effective mod list plus the client list.
  - Outdated = status not UpToDate **and** Steam returned a file (`hcontent_file`).
  - Mod updates that failed are not retried until the set of outdated mods changes.
  - Raises `ModVersionsChecked` (consumed by the Discord mod-update log).
- **Server update:**
  - Missing instances count as needing the update.
  - A Steam build of 0 means no answer.
  - A server is restarted when it started before the last start that could install the update.
  - At most 3 rounds per build.
- **Update round:** every running server that is affected restarts together; their starts are held until all of them stopped, so the first start installs the update. After a 5-minute grace, a server of the round that does not restart releases the others.
  - A round waits while any of its members is paused.
  - Mods used by a non-running listed server are excluded.
  - Mod updates wait while the game client keeps the outdated files open (exclusive-open test).
  - Players get `NotificationModUpdateDetected` with the mod titles (RCon only), then the restart.
  - Countdown length = `Config.UpdateRestartCountdown` (default 15 min, maximum 6 h), only for saves with warnings on and no custom stopping sequence, and only if longer than the save's longest warning.
- **Mods in use:** mods of running or starting servers are never updated (logged).
- **Update scripts:** `ScriptBeforeUpdate`/`ScriptAfterUpdate` (global Config) run around every mod or server update.
- **Steam busy:** waits up to 1 h for the running Steam operation.
- **Manual check** (`CheckForUpdatesNow`): check only, nothing installed; returns `(succeeded, outdatedMods, serverUpdate)`. `PerformUpdatesIfIdle` installs only if nothing is starting or busy.

### RequiresRestart.txt (`PerformRequiresRestartCheck`)

- Looks for `RequiresRestart.txt` in the instance folder or the profile folder.
- Its content (first 200 characters) becomes the restart reason. The file is deleted.
- Files older than the process are ignored as stale.
- Respects pauses (the file stays until the pause ends) and the `RequiresRestartFileCheck` option.

### External IP (`Services/ExternalIpProvider.cs`)

- Endpoints api.ipify.org, checkip.amazonaws.com, icanhazip.com; 6 s timeout; cached 10 min.
- Checked every 10 min while servers run. A change sends `NotificationExternalIpChanged` (with `{old_ip}`) to saves with `NotifyExternalIpChange`.

### Macros (`ServerMacros.cs`)

- Case-insensitive `{token}`; unknown tokens stay as they are.
- Tokens:
  - `{servername}`, `{reason}`
  - `{ip}`: external IP, else the MultiHome address, else 127.0.0.1
  - `{game_port}`, `{steam_port}` (query port), `{rcon_port}`
  - `{server_password}`, `{admin_password}`, `{rcon_password}`
  - `{trebuchet_version}` and `{dsl_version}` (3-part version)
  - `{server_revision}` and `{server_snapshot}` (build ID)
  - `{branch_name}` (edition display name), `{engine_version}` (UE4 or UE5)
  - `{server_pid}`, `{map_name}` (last map path segment)
  - `{date_now_iso}` (UTC), `{date_now_human}` (culture format "f")
  - `{players}`, `{max_players}`, `{instance}`
  - Legacy `{steamconnect}` and `{steamconnect_nopassword}` give `ip:port`
  - Extras: `{count}`, `{minutes}`, `{old_ip}`
- `SequenceArgs.Expand` additionally replaces `{Reason}`.
- Global notification templates use `{serverName}`, `{Reason}`, `{modList}`, `{minutes}`, `{servername}` (see the Config defaults in §12).

### Server INI writing (`YuuIni/YuuIniServerFiles.cs`, at every start)

- **Paths:** paths under `ConanSandbox\Saved\` go directly to the profile folder (RedirectionGuard).
- **Engine.ini (Saved\Config\WindowsServer):**
  - `[/Script/ConanSandbox.SystemSettings] dw.EnableAISpawning` and `dw.EnableInitialAISpawningPass` = 0 or 1 (NoAISpawn).
  - `[OnlineSubsystem] ServerName`, `ServerPassword`.
  - `[URL] Port`.
  - `[OnlineSubsystemSteam] GameServerQueryPort`; removes `bUseBuildIdOverride` and `BuildIdOverride`.
  - `[/Script/OnlineSubsystemUtils.IpNetDriver] NetServerMaxTickRate`.
  - `[Core.Log]` from LogFilters.
  - Voice fully off: `[Voice] bEnabled=False` and `[OnlineSubsystem] bHasVoiceEnabled=False`; otherwise those keys are removed.
  - `[SystemSettings] dw.ThrallMaxRelevantDistance` (only when > 0, else removed); `dw.MountModsInPlace=1` (Enhanced and option on, else removed).
- **Game.ini:** `[/Script/Engine.GameSession] MaxPlayers`; `[RconPlugin] RconEnabled`, `RconPort`, `RconPassword`, `RconMaxKarma`.
- **ServerSettings.ini:** `[ServerSettings] serverRegion`, `AdminPassword`, `IsBattlEyeEnabled`, `IsVACEnabled`; `serverVoiceChat=0|1` only when forced.
- **Instance `ConanSandbox\Config\DefaultEngine.ini`:**
  - `[/Game/Mods/ModAdmin/Auth/EA_MC_Auth.EA_MC_Auth_C] +SuperAdminSteamIDs` (section removed when the list is empty).
  - `[/Game/Mods/TotAdmin/Tot_AC_Buildable_RPC.Tot_AC_Buildable_RPC_C] DisableHighPrecisionMoveTool`.
- **Boolean values:** written with .NET `ToString()`, so "True"/"False".

### Backups (`Services/BackupManager.cs`)

- **Shutdown backup** (DSL style):
  - Target: `BackupDirectory` (environment variables expanded) or `<ProfileRoot>[/<Version> for Enhanced]/Backups/Server.<name>`, then `<yyyy-MM-dd>/<HH-mm-ss>/`.
  - Contents: every `*.db` except names containing "backup" or "upgrade_tags", plus their `-wal`/`-shm` files; `Logs/ConanSandbox.log`; `Config/WindowsServer/{Game,Engine,ServerSettings}.ini`; `blacklist.txt`; `whitelist.txt`.
  - A failed backup is deleted. Optionally only the newest N day folders are kept (default 7).
- **Sequence backup** (`SequenceActionBackupServerData`): zip of the whole profile folder to `<Backups>/Server.<name>.<unixTime>.zip`, written as `.tmp` then renamed; zips older than MaxAge (default 7 days) are deleted. A client equivalent (`Client.<name>`) exists.

### Network helpers (`Services/NetworkTools.cs`, `SettingFields/NetworkInfoField.cs`)

- Lists local IPv4 adapters (name, IP, MAC); "use as MultiHome" button; copy MAC.
- Shows the external IP.
- Port test: tries to bind UDP game, UDP raw (+1), UDP query and, when RCon is on, TCP RCon; reports "Free" or the WinSock error.
- **Copy connection info** text: `Name: ...`, `IP: ip:port`, `Query: ip:queryport`, `Password: ...` (if set), `Version: rev (UE, branch)`.

### Dashboard server cards (`ViewModels/ServerInstanceDashboard.cs`, `Panels/DashboardPanel.cs`)

- **Per instance:**
  - Select save and mod list; saved into `Config.SelectedServerProfiles[i]` and `SelectedServerModlists[i]` as URIs; legacy plain names are still read.
  - Launch, Stop (delay dialog), Restart (delay dialog), Pause/Cancel countdown, Resume, Kill (confirmation), Copy connection info, Update mods.
  - Update-needed indicator, sequence progress bar, process stats.
- **Global:** Close all, Kill all, Launch all, Update servers, Update all mods, Verify files.
- **Download permissions** (`TaskBlocker`):
  - Mods: Steam idle and no server or client running.
  - Server: Steam idle and no server running.
  - Launch: Steam idle.

---

## 6. Sequences (`TrebuchetLib/Sequences/*`, `Trebuchet/ViewModels/Sequences/*`, `Windows/SequenceEditor.axaml`)

### Model and runner

- **Model:** `Sequence { Actions: ISequenceAction[] }`; polymorphic JSON with the discriminator `"ActionType"`. Each save has a `StartingSequence` and a `StoppingSequence`.
- **Runner** (`SequenceRunner`): runs the actions in order, reports progress `(instance, i, count)`, and is cancellable.
  - A `CancelOnFailure` failure throws `OperationCanceledException`, which ends the sequence.
  - A sequence without a `MainAction` runs the main action at the end (with a warning).
  - Only one sequence per instance; a new one cancels the old.
  - Stop or kill cancels the running sequence.

### Action types

| Discriminator | Fields (defaults) | Behaviour |
|---|---|---|
| `MainAction` | – | Runs the start, stop or restart itself |
| `Wait` | `WaitTime` (5 min), `SkipIfNoPlayers` | Waits; ends early when the server is ONLINE with 0 players |
| `WaitOnline` | `TimeOut` (10 min), `CancelOnFailure` | Polls every 500 ms until ONLINE; stops early if the process died |
| `WaitOffline` | `TimeOut` (5 min), `CancelOnFailure` | Waits until the process is no longer running |
| `Broadcast` | `Message`, `SendRCon` (true), `SendDiscord` (true), `CancelOnFailure` | RCon `<method> <expanded text>` and/or the save's Discord webhooks |
| `RConCommand` | `RConCommand`, `CancelOnFailure` | Sends the expanded command over the instance's RCon |
| `DiscordWebhook` | `Message`, `DiscordWebHook` (default "hhttps://discord.com/api/webhooks/..."), `CancelOnFailure` | URL must match the webhook regex; 30 s timeout |
| `ExecuteProcess` | `Filename`, `Arguments` (expanded), `WaitForProcessToExit`, `CancelIfExitCodeIsError`, `CreateNoWindow`, `UseShellExecute`, `CancelOnFailure` | Waits at most 1 h, then kills the process tree and fails |
| `RestRequest` | `Url`, `HttpMethod` (0 GET, 1 POST, 2 PUT, 3 PATCH, 4 TRACE, 5 DELETE), `Body` (expanded), `Headers` ("Name:Value" per line, values expanded, default `Content-Type:application/json`), `TimeOut` (10 s; ≤0 or >5 min becomes 5 min), `CancelOnFailure` | User-Agent `TotTrebuchet/<ver>`; `Content-*` headers go on the content; a non-2xx answer is an error |
| `BackupServer` | `MaxAge` (7 days), `CancelOnFailure` | Zip backup; refused while the server process runs |

- **Internal only, never saved:** `SequenceActionRestartCountdown` (the built-in warnings countdown).
- **Editor:** separate window per sequence; add an action by type (translated labels; internal types hidden); remove; edit fields (Duration control); saved on change to the owning save.

---

## 7. RCon, Source query, logs, console, Discord webhooks

### RCon (`Rcon.cs`, `IRcon.cs`, `RConResponse.cs`)

- Source RCON over TCP to 127.0.0.1; auth packet; 15 s send and receive timeout.
- Kept alive 300 s after the last use, then disconnected automatically.
- Bodies are UTF-8 (the length counts bytes). Packet size must be 10–4096, else "Invalid packet".
- Commands can be queued and flushed together (`Send(IEnumerable)`).
- A failed connect or auth releases the lock so a later attempt can retry.
- One client per server run (disposed with it).
- **Test button** in the save: sends a test message with the broadcast method to every running instance using this save and shows the answers (`Launcher.SendRConTestMessage`).

### Source query (`SourceQueryReader.cs`)

- A2S_INFO (`\xFF\xFF\xFF\xFFTSource Engine Query\0`) over UDP.
- Background thread; null-terminated UTF-8 strings (emoji safe).
- Exposes Online, Players, MaxPlayers, Name, Map, and more. Time tracking uses UTC.

### Game log reader (`LogReader.cs`)

- Tails `ConanSandbox.log` every 500 ms with shared read access.
- Start modes: last 64 KiB (skipping the first partial line), from the beginning, or from the end.
- Tracks byte offsets; handles split UTF-8 and partial lines; resets on truncation; strips the BOM.
- Line pattern `[date][frame]Category: Verbosity: message`. The verbosity is recognised only for Unreal level names (NoLogging, Fatal, Error, Warning, Display, Log, Verbose, VeryVerbose).
- Lines are emitted as log events with property `TrebSource=ServerLog`, instance and file.

### Console panel (`Panels/ConsolePanel.cs`, `MixedConsoleViewModel.cs`, `ConsoleTabs.cs`, `ConsoleWriter.cs`)

- Available only when there is at least one server instance.
- **Server selector:** name, instance and running/online state; the first running instance is selected automatically until the user chooses one. The console manages local Trebuchet servers only (not a remote server the game client joined).
- **Tabs:**

| Tab | Content |
|---|---|
| Console | Mixed: RCon, server log and Trebuchet log, filtered by toggles stored in `UIConfig.ConsoleFilters` (default ServerLog and Trebuchet) |
| Errors | Level ≥ Error, or lines containing "Error:" |
| Players | "Join succeeded" / "Player disconnected", reconciled with RCon `ListPlayers` when the count differs from the query |
| Chat | ChatWindow lines |
| Mods | `LogMod*`, "mod pak", "modlist" |
| Steam | Steam and ContentDownloader events |
| Trebuchet | App log |
| Engine.ini, ServerSettings.ini, Game.ini | Editable text with Reload and Save (Save copies the old file to `.bak` and writes UTF-8 without BOM) |

- **Send box:** raw RCon command, or `broadcast`, `server` (Pippi) or `totpop` message. History of 50 entries saved in `UIConfig.ConsoleHistory`, browsed with the Up and Down keys.
- **Other controls:** auto-scroll toggle; clear; pop-out window per instance (saved as bit 31 of the filter mask).
- **While a server is off:** follows the profile's log file so the tabs keep working.
- **Buffers:** console text capped at 500,000 characters (newest kept, written in chunks). In-memory log ring of the last 100 events (`InternalLogSink`, also used for crash reports).
- Syntax highlighting for logs and INI (AvaloniaEdit + `.xshd` files).

### Discord webhooks (`DiscordWebHooks.cs`, `UserDefinedNotifications.cs`)

- Webhook URL regex: `https://(\w+\.)?discord(app)?\.com/api/webhooks/<id>/<token>`.
- Sends to every webhook of the save; username = `DiscordBotName` with macros expanded; embed with timestamp when `DiscordTimestamp` is on.
- Errors are aggregated and only logged; each notification has a 15 s timeout (it never blocks a stop or restart).
- **Events:** crash, online, stop or shutdown (with `{Reason}`), crash loop, external IP change, broadcasts (sequence and countdown messages), and "script could not run". Mod update detection is announced in-game only.

---

## 8. Discord bot (`TrebuchetLib/DiscordBot/*` ~35 files, `Trebuchet/ViewModels/Panels/DiscordBotPanel.cs`, `ViewModels/DiscordBot/*`, `Services/DiscordBotHost.cs`, `Boulder/BotHost.cs`; design in `docs/plan-discord-bot.md`)

### Connection and service

- Discord.Net WebSocket with the **Guilds intent only**: no privileged intents, no open port.
- Slash commands are registered **for the configured guild only** and are not usable in DMs.
- Leaves every other guild.
- Connect deadline 60 s, login timeout 30 s, role fetch 5 s.
- Lazy acknowledgement: a deferred "thinking" response after 1.5 s; at most 32 interactions in flight.
- Connection states: Starting, SettingsInvalid, TokenMissing, TokenBusy, LoginRejected, LoginUnreachable, GatewayConnected/Disconnected, ReadyVerified, ReadyVerifiedCommandsFailed, GuildMissing, ConnectDeadline, SettingsApplied, Stopping, Stopped, Failed.
- Saved settings are applied to a running bot without a reconnect.
- Discord.Net log lines go to the app log with the token redacted.

### Slash commands and levels

- **Fixed list** (`BotCommand.cs`, `BotInteractionHandler.SlashCommands`):

| Command | Options | Level |
|---|---|---|
| `/status` | `[instance]` | Read |
| `/restart postpone` | `instance`, `minutes` (1–1440), `[reason]` | Manage; acts without a confirmation |
| `/restart resume` | `instance` | Manage |
| `/restart cancel` | `instance` | Manage |
| `/updatecheck` | – | Manage |
| `/restart now` | `instance`, `[delay 0–120]` | Critical, with confirmation |
| `/stop` | `instance`, `[delay 0–60]` | Critical, with confirmation |
| `/start` | `instance` | SuperAdmin, with confirmation |
| `/update` | – | SuperAdmin, with confirmation (`PerformUpdatesIfIdle`) |
| `/bot channel set` | – | SuperAdmin, with confirmation |

- **Instance option:** 0–99 in Discord, validated against the instance count on the server side.
- **Enabled by default:** Status, Postpone, Resume, Cancel, CheckUpdates, SetChannel. The super admin may use every command whatever the switches say.
- **Limited commands** (count against the critical limit): RestartNow, Stop, Start, Update.
- **Deliberately absent:** RCon, scripts, files, mods, settings and permission changes from Discord.

### Permission model (`BotAuthorizer.cs`, `BotPolicy.cs`, `BotGuard.cs`)

- **Checks in order**, the first failure refuses:
  1. In a guild, not a DM.
  2. The guild ID matches.
  3. A real user, not a bot or webhook.
  4. The channel is in the allowed list (empty = any).
  5. Not in cooldown or lockout.
  6. The user ID is allowed (the super admin always is).
  7. The user has **one of the allowed roles** (roles read fresh from the interaction; the super admin needs a role too).
  8. The command is enabled and the level suffices.
  9. Parameters are valid.
  10. Confirmation; every check runs again on the click.
- **Fail-closed:** missing token, guild, super admin or roles means the bot does not start. Any exception during checks refuses.
- One neutral "no permission" answer; the exact reason goes only to the local log.
- **IDs:** 17–20 digits. A role ID equal to the guild ID (@everyone) is rejected.
- **Admin channel:** `/bot channel set` restricts the bot to the current channel; only the launcher panel can widen it again.
- Only the launcher changes rights.

### Rate limits and pending questions (`BotRateLimiter.cs`, `BotPendingActions.cs`, `BotPostponeBudget.cs`)

- Cooldown 3 s per user.
- Critical actions: 10 per server per 10 min (settable up to 50). Files with the old default (3) are upgraded once via `LimitsVersion`.
- Lockout: 5 refusals in 10 min means 10 min of silence.
- Duplicate interaction IDs are dropped. Tracking caps: 5000 users and 2000 interactions.
- **Pending questions:** random nonce tied to user and kind (`BotPendingKind`: confirm, menu, modal). Confirmations live 30 s, the reason modal 5 min; single use; a wrong kind does not consume the nonce; at most 500 entries.
- **Postpone budget:** one chain per server, anchored at its first postponement. Total ≤ `MaxPauseMinutes` (default 360, hard maximum 1440). The chain resets when the server restarts or after 30 min idle. A cancel-hold counts against it. A refused action gives its reservation back.

### Inputs and outputs (`BotInputRules.cs`)

- **Reason:** sanitized to letters, digits, spaces and `. , : - ( ) ?`, at most 100 characters, also at the launcher boundary. An empty reason uses the configured reason.
- **Names:** at most 40 characters, no mentions, links or markdown. Log text is cleaned of control characters.
- **Answers:** `AllowedMentions.None`; ephemeral by default; never paths, IPs, passwords, token or stack traces.

### Status message (`BotStatusMessage.cs`, `BotStatusBoard.cs`, `BotDiscordRenderer.cs`)

- One embed per managed instance in the admin channel. It is edited in place; the message ID is stored in `StatusMessageIds`; reposted if deleted.
- **Content:** server name (`ServerProfile.ServerName`, or the save name if it is the default), instance, state, players (when online), uptime, what is planned ("restart in …", "postponed until …"), time of the last check.
- **Colour:** green online; yellow starting, stopping or pending; blue postponed; red stopped or crashed.
- **Buttons** (always the ones that fit the state; each click goes through the full check):
  - Start (green; grey and disabled while shutting down), Restart (blue), Stop (red).
  - Postpone restart / stop / update (grey, only when something is pending).
  - Cancel restart / stop / update (only while a countdown runs).
  - Release again (when postponed).
  - Check updates (always).
- **Button flows:**
  - Restart and Stop: choose the delay (now, 1, 5, 10, 15, 30 min, 1 h; restart also 2 h), then a reason modal (optional text, ≤100). Submitting acts without another confirmation. The modal is the first response, so these flows use lazy acknowledgement.
  - Postpone: ephemeral menu with `PostponeChoices` (default 15, 30, 60, 120, 180, 360 min), then the reason modal.
  - Start: confirmation.
  - The selected value must be one of that command's offered presets.
- **Custom IDs:** `tb1:a:<start|stop|restart|postpone|resume|cancel|check>:<instance>`, `tb1:ok:<nonce>`, `tb1:no:<nonce>`, `tb1:pp:<nonce>`, `tb1:rs:<nonce>`; at most 100 characters, parsed strictly.
- **Refresh:** on every launcher `ServerStatusChanged` (minimum 2 s between edits), every 5 min as a heartbeat, every 15 s while a server starts or stops. Unmanaged instances get a note without buttons once.
- **Status snapshot:** `LauncherBotActions` reuses it for 400 ms. Every launcher call goes through the launcher thread (UI dispatcher in the GUI, `SerialBotDispatcher` in boulder) with a 30 s dispatch timeout and a 15 s action timeout.

### Audit log (`BotAuditLog.cs`, `BotAuditChannelFeed.cs`, `BotAuditTexts.cs`)

- File `logs/discord-bot-audit-<yyyyMM>.log`, append only; the panel shows the last 200 entries and has an "Open folder" button.
- **Optional audit channel and/or audit webhook** (own name and avatar):
  - Every request, result, refusal and lockout in plain sentences (de or en).
  - Server state changes (reported after they hold for 10 s).
  - Bot notes.
  - Queue of 100 lines, 1.2 s between lines; webhook budget 10 s, falling back to the channel.
  - The audit webhook must belong to the bot's guild (checked with `GET /webhooks/{id}/{token}`).

### Community log (`BotCommunityLog.cs`)

- Its own webhook, which may be on another Discord server, with its own name and avatar.
- **Messages:**
  - ⏰ "restarts/stops in X" at `CommunityLeadMinutes` before (default 30, range 1–60), shown with Discord timestamps `<t:..:t>` and `<t:..:R>`.
  - 🔄 "restarts now" / "stops now".
  - 🟢 "back online" with the offline duration; 🟢 "server is online" after a manual start.
  - ✅ "cancelled".
  - ⏸️ "postponed" with the new time.
- Embed colours orange, red, green, blue. Silent about crashes. The server name is prefixed when there are several servers.
- **Rules:**
  - Each event is announced once; times within 2 min count as the same event.
  - A restart detected late (up to 11 min) still counts. After more than 11 min without looking, old events are not told as "now".
  - "Cancelled" is said only when it is certain (marked by the launcher, or 8 s confirmation).
  - Queue of 50, spacing 1.2 s, budget 15 s.

### Mod update log (`BotModUpdateLog.cs`)

- Its own webhook (any server), name and avatar.
- Message: "🔄 Update for mod: <Title>" linking to the workshop, preview thumbnail, update time, patch notes (BBCode to Markdown; links neutralized to text and domain; at most 700 characters), and a link to all change notes. "The author left no patch notes." when there are none.
- **What counts as an update:** a new `ContentId` (`hcontent_file`), not a new picture or text, that has not been told yet and is either Updatable or changed since the last look and newer.
- **Limits:** the first look only remembers; at most 10 messages per look (then one listing the others); nothing older than 48 h; a note counts only if its time is within 30 min of `TimeUpdated`; at most 500 mods remembered.
- Versions are stored in `.mod-versions`.

### Bot account identity (`BotAccountIdentity.cs`)

- Option `BotTakesCommunityIdentity`: the bot account takes the community log's name (2–32 characters) and avatar.
- Avatar fetch: https on port 443 only, no redirects, no proxy, public IPs only (checked at connect), at most 4 MB, magic bytes PNG, JPEG, GIF or WebP.
- Checked at most every 10 min; retried 1 h after a failure (Discord allows two name changes per hour). The avatar hash is stored in `.identity`.

### Webhook rules (`BotWebhook.cs`)

- Secrets are stored like the token; never logged (`BotLogRedactor`).
- `?thread_id=` in the URL is kept.
- HTTP 429: one retry after `retry_after` (≤10 s).
- Names containing "discord" or "clyde", and names or links that contain a token or webhook URL, are invalid settings.

### Secrets (`BotToken.cs`, `BotTokenStore.cs`)

- Token file `discord-bot.<edition>.token`: DPAPI, current user scope, entropy `"Trebuchet.DiscordBot.Token.v1"`; written as temp then moved.
- Webhook files `.audit-webhook`, `.community-webhook`, `.modupdates-webhook`: protected the same way.
- Without Windows, the token comes only from the environment variable `TREBUCHET_DISCORD_TOKEN`; it is never accepted on the command line.
- One bot per token: global mutex `Global\Trebuchet.DiscordBot.<token fingerprint>`.
- Tokens are redacted from all logs as `[token removed]`.

### Settings (`DiscordBotConfig.cs`)

- **File:** `%APPDATA%\totchinuko\trebuchet\discord-bot.<legacy|enhanced|enhancedptc>.json`.
- **Strict load:** a damaged file is **not** repaired from `.bak`; the bot stays off.
- **Fields:**

| Group | Fields (defaults) |
|---|---|
| General | `AutoStart` (false), `Language` ("de" or "en", default "de") |
| IDs (written as strings) | `GuildId`, `SuperAdminUserId`, `AllowedUserIds`, `AllowedRoleIds`, `AllowedChannelIds`, `AuditChannelId` |
| Audit identity | `AuditName`, `AuditAvatarUrl` |
| Community log | `CommunityEnabled`, `CommunityName`, `CommunityAvatarUrl`, `CommunityLeadMinutes` (30), `BotTakesCommunityIdentity` |
| Mod update log | `ModUpdatesEnabled`, `ModUpdatesName`, `ModUpdatesAvatarUrl` |
| Commands | `EnabledCommands` (names) |
| Limits | `CooldownSeconds` (3), `CriticalLimit` (10), `CriticalWindowMinutes` (10), `LockoutAttempts` (5), `LockoutMinutes` (10), `MaxPauseMinutes` (360), `ActionDelayMinutes` (5, default warning time), `PostponeChoices` |
| Instances | `ManagedInstances` (null = all), `StatusMessageIds` (`{"0":"<msgId>"}`), `LimitsVersion` (3) |

### Panel (`Panels/DiscordBotPanel.cs`, `Templates/DiscordBotPanel.axaml`, `Windows/DiscordBotHelpWindow.axaml`)

- **Sections:** Status (state, bot, server, latency = gateway heartbeat, since; Start, Stop, Reconnect; Start with Trebuchet), Security (super admin with change, apply and cancel; users and roles lists; admin channel with Clear; limits; **Check security** traffic-light list), Connection (token as a write-only secret field, guild ID), Community log, Mod updates, Servers (managed checkbox per instance), Commands (switches), Audit (recent entries, open folder).
- **Editing:** changes go to a copy and are written only by Save, which validates everything; Revert discards. A token pasted into an ID field is dropped.
- **Setup help** window with the setup guide; texts in en, de and fr.
- **Security check items:** Token, Settings, Guild, Roles, EveryoneRole, OtherGuilds, AdministratorPermission, Channel, Connection (`BotSecurityChecks.cs`).
- **Host** (`DiscordBotHost.cs`): the bot is created on first use; auto-start only with valid settings; shutdown waits at most 5 s when Trebuchet exits.

### `boulder bot` (headless; `Boulder/Commands/BotHostCommand.cs`, `Boulder/BotHost.cs`)

- Takes the `TotTrebuchet` mutex, so it never runs together with the window.
- Attaches running servers, ticks the launcher every 2 s with the watchdog, and runs the bot.
- After the bot loses Discord it restarts it with backoff from 30 s up to 5 min; logs a reminder every 10 min while down.
- First Ctrl+C or SIGTERM/SIGQUIT stops cleanly (bot logs out, servers keep running); a second one exits at once.
- Exit codes: 0 stopped, 1 already running, 2 invalid settings, 3 no token, 4 token in use, 5 start failed.
- Not supported headless: keep-awake and the self-restart after hung ticks.

---

## 9. App self-update, crash handling, logging, localization, settings, Windows-specific code

### Self-update (`tot-lib/GithubUpdater.cs`, `AppVersion.cs`, `Operations.OnBoardingCheckForUpdate`)

- Windows only, at startup: `GET https://api.github.com/repos/Totchinuko/Trebuchet/releases`, User-Agent `TotTrebuchet/<ver>`, 10 s timeout.
- Takes the first release that has an asset with content type `application/x-msdownload`; the version is parsed from the release **Name** (`v?X.Y[.Z[.W]]`).
- If newer: dialog with markdown release notes (aggregated over all newer releases, rendered with Markdig and HtmlRenderer).
- On accept: download to `%TEMP%` with progress, start the installer, exit.
- Failures are ignored.
- Note: the owner/repo is hard-coded to upstream `Totchinuko/Trebuchet`, while this fork's CI publishes to its own repository.

### Crash handling (`App.axaml.cs`, `tot-gui-lib/CrashHandler*`, `Utils/SessionMarker.cs`)

- **Handled sources:** unhandled AppDomain and dispatcher exceptions go to `HandleCrash`. Unobserved task exceptions are only logged. ReactiveUI command errors are logged and shown in an error dialog without crashing.
- **Auto-restart after a crash** (`UIConfig.AutoRestartAfterCrash`, default on):
  - At most 3 restarts in 30 min; history in `%APPDATA%\totchinuko\trebuchet\crash-restarts.json` (list of DateTimes, written atomically; a damaged file counts as empty).
  - Writes `logs/crash-<yyyyMMdd-HHmmss>.json` with `Message`, `Exception`, `Version` and `Logs` (last 100 events), relaunches with `--restart`, and exits with code 1. Servers keep running and are attached again.
- **Otherwise:** modal crash window with message, foldable call stack, "Save report" (JSON) and "Send report" (disabled: no report URI is set). Payload: Message, CallStack, OperatingSystem, ProcessPath, RunAs, TrebuchetVersion, Logs.
- **Unclean exit detection:** marker `logs/running.session` (`{Pid, StartedUtc, Version}`). If it is found at the next start and its process is gone, Trebuchet writes `logs/crash-unclean-<time>.json` with the last 60 log lines (keeps 20 reports) and logs a warning. A normal exit deletes the marker.

### Logging (Serilog)

- **App log:** `%APPDATA%\totchinuko\trebuchet\logs\app<date>.log`, rolled daily and at 50 MB, kept 7 days and at most 60 files.
- **Line template:** `yyyy-MM-dd HH:mm:ss.fff zzz [LVL] Context: message (props)`.
- **Server log lines** (`TrebSource=ServerLog` property) are excluded from the file sinks.
- **Debug mode** (`UIConfig.DebugMode`): Debug level plus `debug-<date>.log` in `<install dir>\logs` (falls back to the app log folder), 100 MB, 14 days, 100 files; logs environment info at start.
- **In-memory sink:** batches of 20 or every 500 ms into a ring of 100 events for the console and crash reports.
- **JSON repair reports** (§12) are queued until the logger exists.
- **Lifecycle lines:** "Starting Trebuchet", "Trebuchet off", "Trebuchet closes".

### Localization (`Services/Language/*`, `Assets/Resources*.resx`, `LocalizedDefaults.cs`)

- UI languages en, fr, de (`AppConstants.UICultureList`); the default is en.
- First run with an empty `UICulture` shows a language picker and restarts.
- Changing the language saves it in every edition's UI file and offers a restart (only when idle).
- The bot language is separate: de or en.
- Default notification texts are localized (above).

### Settings files and folder layout

- Base folder name from the TrebuchetLib assembly attributes: `<Company>\<Product>` = `totchinuko\trebuchet`.

| Location | Contents |
|---|---|
| `%APPDATA%\totchinuko\trebuchet\` | `settings.{live,enhanced,enhanced.ptc}.json`; `settings.ui[.enhanced][.ptc].json`; `discord-bot.<edition>.json`, `.token`, `.audit-webhook`, `.community-webhook`, `.modupdates-webhook`, `.mod-versions`, `.identity`; `crash-restarts.json`; `logs\` (`app*.log`, `boulder*.log`, `discord-bot-audit-yyyyMM.log`, `crash-*.json`, `crash-unclean-*.json`, `running.session`) |
| `Documents\totchinuko\trebuchet\` (or `Config.ProfileDirectory`) | `<Live\|Enhanced\|EnhancedPTC>\{ClientProfiles\<name>\profile.json, ServerProfiles\<name>\profile.json, Modlists\<name>.json, Sync\<name>.json, Backups}`; Legacy backups in `Backups\` at the root |
| `%PROGRAMDATA%\totchinuko\trebuchet\` (or `Config.DataDirectory`) | `<Version>\ServerInstances\{Instance_N\(buildid, trebuchet-copy-incomplete, RequiresRestart.txt, ConanSandbox\Saved → junction), start-dates.json}`; `Workshop\{440900\<id>\, 931180\<id>\, .DepotDownloader\depot.config, <Version>\account.config}`; `GameSaved` (junction), `EmptyGame` |
| `%TEMP%` | `trebuchet-mods-*.txt`; downloaded installers |

- **Legacy upgrade path** (`Operations.OnBoardingCheckTrebuchet`): when an old `Live.Config.json` sits next to the exe, the user is asked, and the old install folder's Workshop, instances, data and logs are copied (with elevation if needed; Everyone access set when elevated). The old config is converted into `settings.live.json` and Trebuchet restarts.

### Windows-specific code (replace or abstract in Rust)

- Junctions: `tot-lib/OsSpecific/JunctionPoint.cs` (reparse points, DeviceIoControl); create, delete, read target, exists. File symlinks via `CreateSymbolicLink` with the unprivileged flag. Linux fallback uses symlinks (`OsPlatformLinux.cs`).
- Reparse chain resolution for file access (`Tools.ResolveReparsePointChain`, `ResolveReparsePointsInPath`), needed because of RedirectionGuard error 448. The installer deliberately does not launch the app.
- WMI `Win32_Process` queries with selected fields only and a timeout: by name, child processes, by PID (`TrebuchetOsWindows.cs`, `ProcessData.cs`). Linux has a stub.
- Ctrl+C helper: AttachConsole, GenerateConsoleCtrlEvent, GetConsoleProcessList.
- DPAPI (`ProtectedData`) for secrets.
- `SetThreadExecutionState` keep-awake.
- Registry Run key for logon start.
- `IsProcessElevated` (WindowsPrincipal); `runas` restart.
- `FocusWindow` (user32).
- `SetEveryoneAccess` (ACL change during the legacy upgrade).
- `GetSystemTimes` and `GlobalMemoryStatusEx` for the copy throttling.
- `Process.Responding` probe (SendMessageTimeout) for hang detection.
- `explorer.exe <dir>` for "Open folder".

---

## 10. GUI panels, onboarding, controls, windows

### Main window (`Windows/MainWindow.axaml`, `ViewModels/TrebuchetApp.cs`)

- Left menu, foldable (`UIConfig.FoldedMenu`), plus the Steam widget (connection state, Connect, progress, Cancel).
- **Top panels:** Mods, Game Saves, Synchronize, Server Saves, Server Consoles.
- **Bottom panels:** Dashboard, Discord Bot, Toolbox, Settings.
- A panel is clickable only when it is available (`CanBeOpened`); the initial panel is the first available bottom panel (normally Dashboard).
- Panel interfaces: `IRefreshablePanel`, `ITickingPanel`, `IDisplablePanel`, `IRefreshingPanel`, `IStartingPanel`.

### Panels

| Panel | Availability | Main functions |
|---|---|---|
| **Mods** (`ModListPanel`) | always | File menu; mod list editor; Workshop search window; Edit as text; Refresh; Update; Create list from mod mismatch; drop `.pak` files |
| **Game Saves** (`ClientProfilePanel`) | client install valid and ManageClient on | File menu; groups General (console hotkey, background sound, skip intro), Process performance (all cores, mount mods in place for Enhanced, priority, CPU affinity grid), Graphics (ultra anisotropy, texture pool), Misc (async scene and internet speed only in experiment mode, `-log`, TotAdmin no server list, log filters); connection list; save size |
| **Synchronize** (`SyncPanel`) | always | File menu (empty list allowed); Sync from URL; Edit URL; read-only mods and connections; Refresh; Update mods; explanation when empty |
| **Server Saves** (`ServerProfilePanel`) | instance count > 0 | File menu; groups Server, Restart (sequence editors, zombies, restart when down, RequiresRestart.txt, daily schedule), Restart warnings (list editor, early when empty, restarted message, ready and shutdown messages), Backup & automation (backup and scripts, global before/after-update scripts), Performance, Ports and network info, RCon (method, test), Anti-cheat, Discord, Misc (log, no AI, thrall distance, mount in place, log filters), Notifications for all servers (15 global templates from Config); save size |
| **Server Consoles** (`ConsolePanel`) | instance count > 0 | §7 |
| **Dashboard** (`DashboardPanel`) | client valid or instance count > 0 | Client card, server cards, global buttons (§4, §5); drives the launcher tick |
| **Discord Bot** (`DiscordBotPanel`) | always | §8 |
| **Toolbox** (`ToolboxPanel`) | always | "Remove unused mods" with count (the only tool) |
| **Settings** (`SettingsPanel`) | always | Client installation (find or change folder, management yes/no, remove); server instance count (install or download 1–6 via slider, remove = set 0); data directory (change or reset, restart); saves and profiles directory (move or reset); run at logon; auto-restart after crash; keep system awake; warning on kill; theme (Default, Dark, Light; saved for all editions); experiments (restart); debug mode (restart); auto-update mode (Never, Only on start, Check for updates); update check frequency (≥5 min); update restart countdown (0–6 h); verify all; max downloads (1–16); language; restart Trebuchet (only when idle) |

### Setting field kinds (`ViewModels/SettingFields/*`)

- Title, Toggle, Text, MultiLineText, Password, Secret (write-only), Int (min/max), IntSlider, Float, ComboBox, Duration, DayTime, TimeOfDayList, Map (presets plus custom path), Directory, CPU affinity, RestartWarnings (list of time + message), SequenceEditor, NetworkInfo, ActionButton (shows status and stays usable after a failure), Client and Server installation, AppDataDirectory.
- Every field has a default and a reset; experimental fields are marked; some fields have a hyperlink.

### Onboarding and dialogs (`ViewModels/InnerContainer/*`, `Services/Operations.cs`)

- **Dialog kinds:** Branch (multiple choice with subtitles), Choice, Confirmation, Directory (picker with validation), Error (with optional exit), IntSlider, Language, ListSelection, Message, ModlistImport (text editor), NameSelection (validated), Progress (optionally cancellable), Update (markdown), ServerActionDelay, ValidatedInput.
- **Start sequence** (`TrebuchetApp.StartActions`):
  1. Panel start actions (language choice if unset).
  2. App update check.
  3. Legacy install upgrade check.
  4. First launch, when the edition settings file is missing: usage choice.
     - **Player:** AutoUpdate Never, 0 instances, locate the Conan folder (validated per edition binary), choose game file management.
     - **Server admin:** AutoUpdate CheckForUpdates, 1 instance, choose the instance count (1–6), download the servers.
     - **Modder:** AutoUpdate Never, 1 instance, locate Conan, download the server.
     - Then the settings are saved.
  5. Repair broken junctions.
  6. Refresh panels.
- **Other operations:**
  - Elevation request: UAC dialog, then a restart as admin.
  - File-lock waiting: retries every 1 s with a "process lock" progress dialog.

### Windows

- `GameBuildWindow` (edition picker), `MainWindow`, `WorkshopSearch`, `SequenceEditor`, `ConsolePopup` (pop-out console), `DiscordBotHelpWindow`, `CrashHandlerWindow` (tot-gui-lib).

### tot-gui-lib

- Controls: custom `WindowTitlebar`, `ComboBox`, `Duration`, `Tag`, `TagDisplay`, `TagSearcher`.
- `ItemDragBehavior` for drag reorder; auto-focus and auto-scroll behaviours; TinyMessenger (pub/sub).
- Converters; `GeneralStyles.axaml` (~1085 lines of styling, Material Design icons).

---

## 11. Tests and CI

- **No unit-test framework:** two console harnesses with a `Check(bool, desc)` helper that throw on failure. The design doc reports more than 2300 checks.
- **`Tests/ConsoleHotkeyChecks`** (references Boulder and TrebuchetLib). Coverage:
  - Edition parsing and Boulder CLI flags in any order; `-xls=ext` for PTC only; mod list quoting; mount-in-place INI writes.
  - Workshop compatibility; Input.ini console-key edits (normalisation, idempotence, encoding, preserving mtime and history).
  - `JsonFileChecks`: atomic saves, `.bak` restore, corrupt-file handling.
  - `ModMismatchLogChecks`.
  - `DiscordBotChecks` (security core, ~183 checks), `BotInteractionHandlerChecks` (~155), `LauncherBotActionsChecks`, `DiscordNetLayerChecks` (~184), `CommunityLogChecks`, `ModUpdateChecks`, `BotAccountIdentityChecks`, `BotHostChecks`, `CrashBotChecks`.
  - `ServerIniChecks` (Engine.ini SystemSettings writes).
  - `CrashLauncherChecks` (invalid ports, emoji names), `CrashLeadChecks` (null lists in remote sync), `CrashDataChecks` (Steam, INI and file layer failures).
  - `DirectoryCopyChecks` (concurrency, rate limit, checksums, cancellation, worker failure), `ProfileDirectoryMoveChecks` (~42).
  - `ServerStopChecks` (stop-chain handover), `ServerStabilityChecks` (kill safety, macros, launch arguments, port test), `ServerUpdateChecks` (build 0 is not an update; round limits).
  - An optional real Input.ini path can be passed after `--`.
- **`Tests/ModListDisplayChecks`** (references Trebuchet, drives view models). Coverage:
  - Sort, search, regex, timeout, reset and read-only behaviour of the mod view.
  - `ProfileMenuChecks` (sync delete, empty list, rename).
  - Sequence editor action list and translated labels; console buffer bounds.
  - Localized defaults (German); German resource completeness; ActionButton states; delay dialogue presets; LogReader line parsing (join/disconnect); RCon `ListPlayers` parsing.
  - Example profile creation; required log filter; `DiscordBotPanelChecks`.
  - `--console-checks` mode: `ConsoleChecks` (UI plus I/O, loopback RCon, temporary logs), `CrashUiChecks`, `SessionMarkerChecks`.
- **CI** (`.github/workflows/build.yml`, windows-latest, .NET 10):
  - Runs on every push, pull request and manual run: `dotnet build Trebuchet.sln -c Release -p:SelfContained=false -p:PublishSingleFile=false -m:1`, then both harnesses, plus `ModListDisplayChecks -- --console-checks`.
  - On a `v*` tag or a manual run with "installer": publish Trebuchet and Boulder (win-x64, self-contained), compile the installer with `.tools\InnoSetup6\ISCC.exe build_setup.iss`, copy it to `Deploy/Trebuchet-Setup.exe`, upload the artifact. Optionally run `gh release create v<VERSION> --latest`.
- **Installer** (`build_setup.iss`, Inno Setup):
  - AppId `{969822EF-2BED-42AA-8BD2-232206B94EEC}`, name "Tot!Trebuchet", per-user by default (`{autopf}\Trebuchet`, `PrivilegesRequired=lowest`, can be elevated), x64 only.
  - The install folder and its `logs\` are writable by Users. Optional desktop icon; license `LICENSE.txt`; output `Deploy/trebuchet.exe`.
  - The app is deliberately **not** launched after install (RedirectionGuard).
  - Uninstall asks whether to delete `{commonappdata}\totchinuko\trebuchet` (server and workshop files).

---

## 12. Persisted formats the Rust port must read and write

### General JSON rules (`JsonFile.cs`)

- System.Text.Json with **PascalCase** property names (no naming policy), `WriteIndented`, read-only properties skipped, private constructors allowed. Unknown properties are ignored when reading.
- `TimeSpan` is written as the .NET constant format `"[d.]hh:mm:ss[.fffffff]"`, for example `"00:05:00"` or `"1.00:00:00"`.
- `DateTime` is ISO 8601.
- **Atomic save:** write `<file>.tmp`, flush, then `File.Replace` keeping `<file>.bak` (falls back to a plain move); 3 retries.
- **Damaged JSON** (empty or invalid): renamed to `<file>.corrupt-yyyyMMdd-HHmmss`, then restored from `.bak` or reset to defaults, and saved again.
- Well-formed JSON that does not fit the class (for example from a newer version) throws and the file is left untouched.
- Deleting or renaming a profile also deletes its `.bak` and `.tmp`.
- Profile folders (client and server) are recreated with a default `profile.json` when the folder exists without it.

### Classes whose JSON must round-trip

| Class | Fields |
|---|---|
| `Config` (`settings.<edition>.json`) | `AutoUpdateStatus` (int 0/1/2, default 1), `UpdateCheckFrequency` ("00:05:00"), `UpdateRestartCountdown` ("00:15:00"), `ClientPath`, `ManageClient`, `MaxDownloads` (8), `ServerInstanceCount` (0), `VerifyAll`, `SelectedClientModlist`, `SelectedClientProfile`, `SelectedServerModlists[]`, `SelectedServerProfiles[]` (URIs `trebuchet://mods/<n>`, `trebuchet://sync/<n>`, `trebuchet://clients/<n>`, `trebuchet://servers/<n>`, or legacy plain names), `DataDirectory`, `ProfileDirectory`, `ProfileDirectoryCleanup`, `CellId`, `ScriptBeforeUpdate`, `ScriptAfterUpdate`, 15 notification templates, obsolete `InstallPath` (written only when non-empty) |
| `UIConfig` (`settings.ui*.json`) | `FoldedMenu`, `CurrentClientProfile`, `CurrentModlistProfile`, `CurrentSyncProfile`, `CurrentServerProfile` (URIs), `DisplayProcessPerformance` (true), `DisplayWarningOnKill` (true), `UICulture` (""), `PlateformTheme` (0), `Experiments`, `DebugMode`, `AutoRestartAfterCrash` (true), `KeepSystemAwake` (true), `ExampleServerProfileCreated`, `ConsoleHistory[]`, `ConsoleFilters[]` (one int per instance: bit `1<<source` with RCon=0, ServerLog=1, Trebuchet=2; bit 31 = popped out; default bits 1 and 2) |
| `ClientProfile` | `profile.json`, fields in §4 |
| `ClientConnection` | `Name`, `IpAddress`, `Port`, `Password` |
| `ServerProfile` | `profile.json`, fields in §5 |
| `RestartWarning` | `Before` (TimeSpan), `Message` |
| `Sequence` | `{ "Actions": [ { "ActionType": "<disc>", ... } ] }`; System.Text.Json expects the discriminator **first**; field names in §6 |
| `ModListProfile` / `ModlistExport` | `{"Modlist": []}` |
| `SyncProfile` | `{"SyncURL","Modlist","ClientConnections"}` |
| `DiscordBotConfig` | §8; IDs written as strings and read from numbers or strings; `StatusMessageIds` is an object with int keys as strings and string values |

- **Config notification template keys and defaults:**

| Key | Default |
|---|---|
| `NotificationServerCrash` | "Server {serverName} has crashed" |
| `NotificationServerOnline` | "Server {serverName} is now online" |
| `NotificationServerStop` | "Server Shutdown: {Reason}" |
| `NotificationServerManualStop` | "Manual shutdown requested" |
| `NotificationServerAutomatedRestart` | "Automated Restart" |
| `NotificationServerModUpdate` | "Mod update detected: {modList}" |
| `NotificationServerServerUpdate` | "Game update detected" |
| `NotificationServerManualRestart` | "Manual restart requested" |
| `NotificationExternalIpChanged` | "The external IP address of {servername} changed from {old_ip} to {ip}" |
| `NotificationCrashLoop` | "Server {servername} crashed {count} times within {minutes} minutes, automatic restart is paused. Check the logs and start it manually." |
| `NotificationModUpdateDetected` | "Mod updates found: {modList}. The server restarts to install them." |
| `NotificationTimedRestart` | "{servername} restarts in {minutes} min. Reason: {reason}" |
| `NotificationTimedStop` | "{servername} shuts down in {minutes} min. Reason: {reason}" |
| `NotificationCountdownCancelled` | "The announced restart or shutdown of {servername} is cancelled." |
| `NotificationRestartPostponed` | "The restart of {servername} is postponed by {minutes} minutes." |

### Other persisted files

| File | Format |
|---|---|
| `start-dates.json` | `[{"Instance":0,"Date":"…"}]` |
| `crash-restarts.json` | `["<DateTime>", …]` |
| `running.session` | `{"Pid","StartedUtc","Version"}` |
| `crash-*.json` | `{Message, Exception, Version, Logs[{Properties, Date, LogLevel, Message}]}` |
| `buildid` | plain number |
| `maps.json` | `{display name: map path}` |
| `depot.config`, `account.config` | DepotDownloader protobuf (protobuf-net); needed to keep the installed-mod manifest state |
| Token, webhook, `.mod-versions`, `.identity` | DPAPI blobs or the bot's own stores |
| INI files | Yuu.Ini, section regex `\s*[^\[\]]*\s*` |

---

## 13. Mod API (branch `ModAPI`, commit `7103750`; not in `master`)

Source: `TrebuchetLib/ModApi/*`, `Trebuchet/App.axaml.cs` (`ConfigureModApi`), `SettingsPanel.BuildModApiFields`,
`Tests/ConsoleHotkeyChecks/ModApiChecks.cs`; the PHP side is `ModAPI/` of that branch.

- **Settings** `modapi.<edition>.json` next to `settings.<edition>.json` (`legacy`, `enhanced`, `enhancedptc`):
  `Enabled` (false), `PushUrl` (""), `Instance` (0), `ServerId` ("default"; empty means default), `PublicAddress` ("":
  external IP), `SendPassword` (false). Null in the file means nothing. Unreadable: push off, defaults never saved over
  the file (`<file>.unreadable`).
- **Key** in `modapi.<edition>.key`: DPAPI for the current user, entropy `Trebuchet.ModApi.Key.v1`, temp file and
  swap, registered with the log redactor, never shown again. 32 to 512 characters of `[A-Za-z0-9._~+/=-]`, trimmed.
  Without Windows it can not be saved.
- **Rules:** server ID `^[a-z0-9_-]{1,32}$`; host an IP or a DNS name (≤ 253); push URL https only, http only for
  localhost/127.0.0.1/::1, no user info; the log shows scheme, host, port and path only; texts one line, control
  characters as spaces, cut at 64 (name, password) or 128 (title) UTF-16 units without splitting a pair.
- **Payload v1** (POST JSON, header `X-ModAPI-Key`): `Version`, `Server`, `Name` (status name, else server name of the
  save, else the ID), `Connection{IpAddress, Port, Password}` (an invalid host is sent empty; password only with the
  option), `Modlist` (workshop IDs as text in server order, paths of workshop items become IDs, doubles dropped),
  `LocalMods` (count of other entries), `Mods[{Id, Title, TimeUpdated, NeedsUpdate, Preview}]` (last checked versions,
  only of the list, in its order; `Preview` is the workshop picture as an https address without credentials, at most
  512 characters, else empty; push.php keeps it only from Steam's image servers; older push.php ignore it), `Status{State, Players, MaxPlayers, StartedUtc, Pending, PendingAtUtc, PausedUntilUtc,
  Countdown}` (stopped when unknown), `SentUtc`. Times `yyyy-MM-ddTHH:mm:ssZ`.
- **Publisher:** first push 5 s after start; status changes and checked mod versions are collected for 3 s; a push
  every 60 s otherwise; failures wait 1, 2, 4, 8, then 10 minutes, and a change does not shorten that wait; new
  settings or a new key reset it. Automatic pushes only when enabled; "Send now" always. No redirects followed, 15 s
  per request, 400 shows the API's `error`, 401/403 wrong key, 413 too large, 3xx redirected, else server error or
  unreachable. One log line per change of the outcome.
- **Source:** the mod list of `Config.GetInstanceModlist(i)` resolved like the start, the save of the instance (server
  name, game port, password).
- **Read side** (`index.php`, for players' launchers): JSON in the shape of a sync list (`Modlist`,
  `ClientConnections`) plus `Server`, `Name`, `LocalMods`, `Mods`, `Status`, `UpdatedUtc`, `ModlistChangedUtc`,
  `Stale`; browsers get an HTML status page.

