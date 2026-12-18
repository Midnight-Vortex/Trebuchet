//! The set-up flows of the settings (port of `Trebuchet/Services/Operations.cs`): find the game, let Trebuchet manage
//! its files (the `Saved` link), the number of server instances, the folder of the downloaded data and the folder of
//! the saves and profiles (moved along).
//!
//! The flows run on the flow runtime and talk to the user through the dialogs; what they change in the settings goes
//! back to the window as [`AppEvent::Config`]. A change of a folder restarts Trebuchet, as in the original.

use crate::app::{AppEvent, AppState};
use crate::dialogs::Dialogs;
use crate::i18n::{Lang, LangExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use tokio_util::sync::CancellationToken;
use trebuchet_core::GameEdition;
use trebuchet_core::constants::{FOLDER_GAME_BINARIES, FOLDER_GAME_SAVE};
use trebuchet_data::Config;
use trebuchet_data::files::{AppFiles, AppPaths, default_data_root, default_profile_root, validate_client_save_name};
use trebuchet_migrate::profile_move::{self, DirectoryCheck, MoveError};

/// A change of the settings, made by the window (the store owns them).
pub type ConfigEdit = Box<dyn FnOnce(&mut Config) + Send>;

/// `Tools.IsClientInstallValid(directory, edition)`: the client of the edition is in the folder.
pub fn is_client_install_valid(directory: &str, edition: GameEdition) -> bool {
    !directory.trim().is_empty() && Path::new(directory).join(FOLDER_GAME_BINARIES).join(edition.client_bin()).is_file()
}

/// What a flow needs to know of the window.
#[derive(Clone)]
struct Context {
    lang: Lang,
    edition: GameEdition,
    config: Config,
    events: Sender<AppEvent>,
    /// The game, a server or a download runs (`TaskBlocker`, `Launcher.IsAnythingRunningOrStarting`).
    busy: Arc<AtomicBool>,
    sample: bool,
    /// Downloads the servers (`None`: no Steam service).
    steam: Option<Arc<trebuchet_steam::Steam>>,
    /// Holds the automatic server starts of the launcher until the update question is answered.
    catapult_hold: Arc<AtomicBool>,
}

impl Context {
    fn of(s: &AppState) -> Self {
        Self {
            lang: s.lang,
            edition: s.edition,
            config: s.store.config.clone(),
            events: s.events.0.clone(),
            busy: s.busy.clone(),
            sample: s.sample,
            steam: s.steam.clone(),
            catapult_hold: s.catapult_hold.clone(),
        }
    }

    fn paths(&self) -> AppPaths {
        AppPaths::from_config(&self.config, self.edition)
    }

    /// Changes the settings in the window (and here, for the rest of the flow).
    fn edit(&mut self, edit: impl Fn(&mut Config) + Send + Clone + 'static) {
        edit(&mut self.config);
        let _ = self.events.send(AppEvent::Config(Box::new(edit)));
    }

    fn restart(&self, elevated: bool) {
        let _ = self.events.send(AppEvent::Restart { elevated });
    }
}

/// `TrebuchetApp.StartActions`: what the original asks once the window is up, in its order: the language at the very
/// first start (`SettingsPanel.StartPanel`), a newer version (`OnBoardingCheckForUpdate`), an old installation to
/// upgrade (`OnBoardingCheckTrebuchet`), how Trebuchet is used when the edition has no settings yet
/// (`OnBoardingFirstLaunch`) and the `Saved` link of the game (`RepairBrokenJunctions`). A cancelled step ends
/// Trebuchet after telling so (`OpenErrorAndExitAsync`).
pub fn start_actions(s: &AppState) {
    let mut cx = Context::of(s);
    let ask_language = s.store.ui.ui_culture.is_empty();
    let first_launch = !s.store.config_existed;
    s.spawn(move |dialogs, events| async move {
        let mut later = None;
        match start_steps(&dialogs, &mut cx, ask_language, first_launch, &mut later).await {
            Ok(true) => watch_for_updates(&dialogs, &cx, later).await,
            Ok(false) => tracing::info!("the start actions ended for a restart or an update"),
            Err(Cancelled) => {
                let l = cx.lang;
                dialogs.error("Trebuchet", l.t("Die Einrichtung wurde abgebrochen.", "OnBoarding was cancelled")).await;
                let _ = events.send(AppEvent::Quit);
            }
        }
    });
}

/// The steps of [`start_actions`]; `Ok(false)`: Trebuchet restarts or updates, stop here.
async fn start_steps(
    dialogs: &Dialogs,
    cx: &mut Context,
    ask_language: bool,
    first_launch: bool,
    later: &mut Option<Declined>,
) -> Flow<bool> {
    if ask_language {
        let lang = dialogs.language(cx.lang).await.ok_or(Cancelled)?;
        tracing::info!(language = lang.code(), "Changing language");
        cx.lang = lang;
        let _ = cx.events.send(AppEvent::Language(lang));
    }
    if update_on_start(dialogs, cx, later).await {
        // The setup runs and Trebuchet closes: the servers that start on their own stay stopped.
        return Ok(false);
    }
    // No update, or "Later": the launcher may start the servers that start on their own.
    cx.catapult_hold.store(false, std::sync::atomic::Ordering::SeqCst);
    if !upgrade_old_installation(dialogs, cx).await? {
        return Ok(false);
    }
    if first_launch {
        usage_choice(dialogs, cx).await?;
    }
    // `RepairBrokenJunctions`.
    if is_client_install_valid(&cx.config.client_path, cx.edition) {
        apply_conan_management(dialogs, cx).await?;
    }
    Ok(true)
}

/// How often a running Trebuchet looks for a newer version (new in Rust: the original looked only at the start).
const UPDATE_CHECK_INTERVAL: std::time::Duration = std::time::Duration::from_secs(60 * 60);
/// After "Later", the same version is offered again only after this time (a newer one at once).
const UPDATE_REMIND_AFTER: std::time::Duration = std::time::Duration::from_secs(12 * 60 * 60);
/// The update question at the start holds the servers that start on their own; unanswered this long, it counts as
/// "Later" and they start (a server PC that restarted at night is not left without servers).
const START_ANSWER_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10 * 60);

/// A version the user put off with "Later", and when.
type Declined = (trebuchet_support::update::AppVersion, std::time::Instant);

/// The updater of the Rust releases and the version that runs.
fn rust_updater() -> (
    trebuchet_support::update::GithubUpdater<trebuchet_support::update::ReqwestTransport>,
    trebuchet_support::update::AppVersion,
) {
    use trebuchet_support::update::{AppVersion, GithubUpdater, ReqwestTransport};
    (GithubUpdater::rust_channel(ReqwestTransport::new()), AppVersion::from_package_version(env!("CARGO_PKG_VERSION")))
}

/// `OnBoardingCheckForUpdate` (Windows only, as in the original): a newer release of the Rust version is offered with
/// its notes; accepted, the setup is downloaded with progress and started. `true`: Trebuchet closes for it. "Later" is
/// kept in `later`, so the check while running does not ask again at once.
async fn update_on_start(dialogs: &Dialogs, cx: &Context, later: &mut Option<Declined>) -> bool {
    let (updater, current) = rust_updater();
    let Some(update) = trebuchet_support::update::check_for_update_on_start(&updater, current).await else {
        return false;
    };
    let held = cx.catapult_hold.load(std::sync::atomic::Ordering::SeqCst);
    if offer_update(dialogs, cx, &updater, &update, held.then_some(START_ANSWER_TIMEOUT)).await {
        return true;
    }
    *later = Some((update.version, std::time::Instant::now()));
    false
}

/// While Trebuchet runs, it looks for a newer version every hour and offers it as at the start; a version put off
/// with "Later" again after [`UPDATE_REMIND_AFTER`]. Ends when an update is installed. Windows only.
async fn watch_for_updates(dialogs: &Dialogs, cx: &Context, mut later: Option<Declined>) {
    if !cfg!(windows) {
        return;
    }
    let (updater, current) = rust_updater();
    loop {
        tokio::time::sleep(UPDATE_CHECK_INTERVAL).await;
        let Some(update) = trebuchet_support::update::check_for_update(&updater, current).await else { continue };
        if !should_offer(later, update.version, std::time::Instant::now()) {
            continue;
        }
        if offer_update(dialogs, cx, &updater, &update, None).await {
            return;
        }
        later = Some((update.version, std::time::Instant::now()));
    }
}

/// False while `version` is the one put off with "Later" less than [`UPDATE_REMIND_AFTER`] ago.
fn should_offer(
    later: Option<Declined>,
    version: trebuchet_support::update::AppVersion,
    now: std::time::Instant,
) -> bool {
    !later.is_some_and(|(declined, at)| declined == version && now.duration_since(at) < UPDATE_REMIND_AFTER)
}

/// Asks with the notes of `update` ("Install" or "Later"); accepted, downloads the setup with progress and starts it.
/// `true`: the setup runs and Trebuchet closes for it. Unanswered within `answer_within`, the question closes as
/// "Later".
async fn offer_update(
    dialogs: &Dialogs,
    cx: &Context,
    updater: &trebuchet_support::update::GithubUpdater<trebuchet_support::update::ReqwestTransport>,
    update: &trebuchet_support::update::UpdateInfo,
    answer_within: Option<std::time::Duration>,
) -> bool {
    use trebuchet_support::update::download_and_start_installer;
    let l = cx.lang;
    let title = l.tf("OnBoardingUpdate", &[&update.version]);
    // The setup does not start Trebuchet again (see installer/trebuchet.iss); servers keep running and are attached
    // again at the next start.
    let mut text = l
        .t(
            "Trebuchet schließt sich dafür. Laufende Server laufen weiter; starte Trebuchet danach wieder.",
            "Trebuchet closes for it. Running servers keep running; start Trebuchet again afterwards.",
        )
        .to_owned();
    if let Some(within) = answer_within {
        let minutes = within.as_secs() / 60;
        text.push(' ');
        text.push_str(&match l {
            Lang::De => format!(
                "Server mit automatischem Start warten auf die Antwort; ohne Antwort gilt nach {minutes} Minuten „Später“."
            ),
            Lang::En | Lang::Fr => format!(
                "Servers that start on their own wait for the answer; unanswered, it counts as \"Later\" after {minutes} minutes."
            ),
        });
    }
    // In the log of the consoles (next to the starts and stops of the servers) and in the audit channel of the bot.
    let running = env!("CARGO_PKG_VERSION");
    tracing::info!("Trebuchet {} is available (running {running}), asking to install it", update.version);
    let _ = cx.events.send(AppEvent::UpdateOffered { version: update.version.to_string(), running: running.into() });
    let asked = dialogs.update(title.clone(), text, update.body.clone());
    let install = match answer_within {
        Some(within) => tokio::time::timeout(within, asked).await.unwrap_or_else(|_| {
            tracing::info!("No answer to the update question within {} minutes", within.as_secs() / 60);
            false
        }),
        None => asked.await,
    };
    if !install {
        tracing::info!("The update to Trebuchet {} was put off", update.version);
        return false;
    }
    tracing::info!("Installing Trebuchet {}", update.version);
    let progress = dialogs.progress(title, "", None);
    let report = progress.reporter();
    let size = update.size.max(1) as f64;
    let mut on_bytes = move |bytes: u64| report(bytes as f64 / size);
    let started = download_and_start_installer(updater, update, &std::env::temp_dir(), &mut on_bytes).await;
    progress.close();
    if started {
        let _ = cx.events.send(AppEvent::Quit);
    }
    started
}

/// `OnBoardingCheckTrebuchet`: an old Trebuchet kept `Live.Config.json` next to the program and its data in its
/// install folder; it is moved to the places of today, then Trebuchet restarts. `false`: restarting.
async fn upgrade_old_installation(dialogs: &Dialogs, cx: &Context) -> Flow<bool> {
    let Some(app_dir) = std::env::current_exe().ok().and_then(|exe| exe.parent().map(Path::to_path_buf)) else {
        return Ok(true);
    };
    let Some(config) = trebuchet_support::legacy::find_legacy_config(&app_dir) else { return Ok(true) };
    let l = cx.lang;
    tracing::info!("Upgrading old trebuchet");
    let choices = vec![(l.tr("Upgrade").to_string(), l.tr("OnBoardingUpgradeSub").to_string())];
    dialogs.branch(l.tr("Upgrade"), l.tr("OnBoardingUpgrade"), choices).await.ok_or(Cancelled)?;
    if !trebuchet_os::files::is_directory_writable(&app_dir, false) {
        match elevation_request(dialogs, cx, &app_dir).await {
            Ok(true) => {}
            Ok(false) => return Ok(false),
            Err(Stop::Cancelled) => return Err(Cancelled),
            Err(Stop::Error(message)) => {
                dialogs.error(l.tr("Upgrade"), message).await;
                return Err(Cancelled);
            }
        }
    }
    let paths = cx.paths();
    let targets = trebuchet_support::legacy::UpgradeTargets {
        common_data_dir: paths.data_root(),
        profile_dir: paths.profile_root(),
    };
    let settings = trebuchet_data::files::config_path(&trebuchet_data::files::app_config_dir(), GameEdition::Legacy);
    let progress = dialogs.progress(l.tr("Upgrade"), l.tr("OnBoardingUpgradeCopy"), None);
    let mut hooks = UpgradeProgress { report: Box::new(progress.reporter()) };
    let elevated = trebuchet_os::elevation::is_process_elevated();
    let result = blocking(move || {
        trebuchet_support::legacy::upgrade_from_legacy(&config, &app_dir, &settings, &targets, elevated, &mut hooks)
    })
    .await;
    progress.close();
    if let Err(e) = result {
        tracing::error!("Upgrade failed: {e}");
        dialogs.error(l.tr("Upgrade"), e.to_string()).await;
        return Err(Cancelled);
    }
    cx.restart(false);
    Ok(false)
}

/// What the upgrade reports to the window.
struct UpgradeProgress {
    report: Box<dyn Fn(f64) + Send + Sync>,
}

impl trebuchet_support::legacy::UpgradeHooks for UpgradeProgress {
    fn progress(&mut self, value: f64) {
        (self.report)(value);
    }

    fn grant_everyone_access(&mut self, dir: &Path) -> std::io::Result<()> {
        trebuchet_os::files::set_everyone_access(dir)
    }

    fn file_locked(&mut self, path: &Path) -> bool {
        tracing::warn!("{} is used by another program, waiting", path.display());
        true
    }
}

/// `OnBoardingUsageChoice`: play, run servers or mod; presets the settings and finds the game or sets the server
/// instances. The servers are downloaded with the first update.
async fn usage_choice(dialogs: &Dialogs, cx: &mut Context) -> Flow<()> {
    use trebuchet_data::config::auto_update_status::{CHECK_FOR_UPDATES, NEVER};
    let l = cx.lang;
    let choices = vec![
        (l.tr("OnBoardingUsageChoicePlayer").to_string(), l.tr("OnBoardingUsageChoicePlayerSub").to_string()),
        (l.tr("OnBoardingUsageChoiceServer").to_string(), l.tr("OnBoardingUsageChoiceServerSub").to_string()),
        (l.tr("OnBoardingUsageChoiceModder").to_string(), l.tr("OnBoardingUsageChoiceModderSub").to_string()),
    ];
    let choice = dialogs
        .branch(l.tr("OnBoardingUsageChoice"), l.tr("OnBoardingUsageChoiceText"), choices)
        .await
        .ok_or(Cancelled)?;
    tracing::info!(usage_choice = choice, "Making usage choice");
    match choice {
        0 => {
            cx.edit(|c| {
                c.auto_update_status = NEVER;
                c.server_instance_count = 0;
            });
            find_conan_exiles(dialogs, cx, false).await?;
        }
        1 => {
            cx.edit(|c| {
                c.auto_update_status = CHECK_FOR_UPDATES;
                c.server_instance_count = 1;
            });
            let count = dialogs
                .number(l.tr("OnBoardingServerInstanceCount"), l.tr("OnBoardingServerInstanceCountSub"), 1, 6, 1)
                .await
                .ok_or(Cancelled)?;
            tracing::info!(server_instance_count = count, "Changing server instance count");
            let count = count as i32;
            cx.edit(move |c| c.server_instance_count = count);
            server_download(dialogs, cx).await;
        }
        _ => {
            cx.edit(|c| {
                c.auto_update_status = NEVER;
                c.server_instance_count = 1;
            });
            find_conan_exiles(dialogs, cx, false).await?;
            server_download(dialogs, cx).await;
        }
    }
    Ok(())
}

/// `OnBoardingServerDownload`: the servers of the configured instances are downloaded (instance 0 from Steam, the
/// others copied from it) behind a progress dialog. A failure is told; unlike the original it does not end the
/// set-up, the dashboard can update the servers later.
async fn server_download(dialogs: &Dialogs, cx: &Context) -> bool {
    let l = cx.lang;
    let count = cx.config.server_instance_count.max(0) as usize;
    let Some(steam) = cx.steam.clone().filter(|_| !cx.sample && count > 0) else { return false };
    tracing::info!(count, "Downloading the servers");
    let result =
        with_steam_progress(dialogs, l.tr("UpdateServersLabel"), &steam, steam.update_server_instances(count)).await;
    let error = match result {
        Ok(true) => return true,
        Ok(false) => l
            .t(
                "Der Server konnte nicht heruntergeladen werden, siehe Log.",
                "The server could not be downloaded, see the log.",
            )
            .to_string(),
        Err(e) => e.to_string(),
    };
    tracing::error!("Failed to download the servers: {error}");
    dialogs.error(l.tr("UpdateServersLabel"), error).await;
    false
}

/// A Steam operation behind a progress dialog whose cancel button stops it (`SetDownloaderProgress`).
pub async fn with_steam_progress<T>(
    dialogs: &Dialogs,
    title: &str,
    steam: &Arc<trebuchet_steam::Steam>,
    operation: impl std::future::Future<Output = T>,
) -> T {
    let token = CancellationToken::new();
    let progress = dialogs.progress(title, "", Some(token.clone()));
    let report = progress.reporter();
    let hub = steam.progress().clone();
    let watch = tokio::spawn(async move {
        loop {
            if let Some(fraction) = hub.last().fraction() {
                report(fraction);
            }
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        }
    });
    let cancel = {
        let steam = steam.clone();
        let token = token.clone();
        tokio::spawn(async move {
            token.cancelled().await;
            steam.cancel_operation();
        })
    };
    let result = operation.await;
    watch.abort();
    cancel.abort();
    progress.close();
    result
}

/// Opens a folder in the file manager.
pub fn open_folder(path: &Path) {
    if let Err(e) = std::fs::create_dir_all(path).and_then(|()| trebuchet_os::files::open_folder(path)) {
        tracing::warn!("cannot open {}: {e}", path.display());
    }
}

/// `ClientInstallationField.Install`: `OnBoardingFindConanExile(force: true)`.
pub fn find_client(s: &AppState) {
    let mut cx = Context::of(s);
    s.spawn(move |dialogs, _| async move {
        if let Err(Cancelled) = find_conan_exiles(&dialogs, &mut cx, true).await {
            tracing::info!("finding the game was cancelled");
        }
    });
}

/// `ClientInstallationField.Remove`: the game files go back to the game, then the path is cleared.
pub fn remove_client(s: &AppState) {
    let mut cx = Context::of(s);
    s.spawn(move |dialogs, _| async move {
        let previous = cx.config.manage_client;
        cx.config.manage_client = false;
        match apply_conan_management(&dialogs, &mut cx).await {
            Ok(true) => cx.edit(|c| {
                c.manage_client = false;
                c.client_path.clear();
            }),
            Ok(false) | Err(Cancelled) => {
                tracing::info!(manage_client = previous, "the game files were left as they are")
            }
        }
    });
}

/// `ServerInstallationField`: another number of server instances; instances that are not installed yet are
/// downloaded at once (`OnBoardingServerInstanceSelection`).
pub fn change_instance_count(s: &AppState, count: i32) {
    let mut cx = Context::of(s);
    let count = count.clamp(0, 6);
    s.spawn(move |dialogs, _| async move {
        let l = cx.lang;
        if count > cx.config.server_instance_count && cx.busy.load(Ordering::Relaxed) {
            dialogs.error(l.tr("OnBoardingServerInstanceCount"), l.tr("ProfileDirectoryBusy")).await;
            return;
        }
        tracing::info!(server_instance_count = count, "Changing server instance count");
        cx.edit(move |c| c.server_instance_count = count);
        let installed = cx.steam.as_ref().map_or(usize::MAX, |x| x.installed_instances());
        if count as usize > installed {
            server_download(&dialogs, &cx).await;
        }
    });
}

/// `AppDataDirectoryField` for `DataDirectory` (`OnBoardingChangeDataDirectory`), then a restart.
pub fn change_data_directory(s: &AppState) {
    let mut cx = Context::of(s);
    s.spawn(move |dialogs, _| async move {
        let l = cx.lang;
        let invalid = l.tr("ErrorInvalidDirectory");
        let validate = Box::new(move |text: &str| {
            if trebuchet_os::files::is_directory_valid_for_data(Path::new(text.trim())) {
                Ok(())
            } else {
                Err(invalid.to_string())
            }
        });
        let current = cx.paths().data_root().display().to_string();
        let Some(dir) = dialogs
            .directory(l.tr("OnBoardingDataDirectory"), l.tr("OnBoardingDataDirectorySub"), current, validate)
            .await
        else {
            return;
        };
        let value = dir.display().to_string();
        tracing::info!(directory = %value, "Changing DataDirectory");
        cx.edit(move |c| c.data_directory = value.clone());
        cx.restart(false);
    });
}

/// The data folder goes back to its default place, then a restart.
pub fn reset_data_directory(s: &AppState) {
    let mut cx = Context::of(s);
    s.spawn(move |dialogs, _| async move {
        let l = cx.lang;
        let text = format!("{}\n{}", l.tr("OnBoardingDataDirectorySub"), default_data_root().display());
        if !dialogs.confirm(l.tr("OnBoardingDataDirectory"), text, l.tr("Reset")).await {
            return;
        }
        cx.edit(|c| c.data_directory.clear());
        cx.restart(false);
    });
}

/// `AppDataDirectoryField.ForProfiles`: the saves and profiles move to another folder (`to_default`: back to
/// Documents), then a restart.
pub fn change_profile_directory(s: &AppState, to_default: bool) {
    let mut cx = Context::of(s);
    s.spawn(move |dialogs, _| async move {
        match move_profiles(&dialogs, &mut cx, to_default).await {
            Ok(()) => cx.restart(false),
            Err(Cancelled) => tracing::info!("moving the saves and profiles was cancelled, nothing was changed"),
        }
    });
}

/// The flow was cancelled or failed after telling the user (`OperationCanceledException`).
#[derive(Debug)]
struct Cancelled;

type Flow<T> = Result<T, Cancelled>;

/// `OnBoardingFindConanExile`.
async fn find_conan_exiles(dialogs: &Dialogs, cx: &mut Context, force: bool) -> Flow<bool> {
    let l = cx.lang;
    let edition = cx.edition;
    if is_client_install_valid(&cx.config.client_path, edition) && !force {
        apply_conan_management(dialogs, cx).await?;
        return Ok(is_client_install_valid(&cx.config.client_path, edition));
    }
    let (empty, wrong) =
        (l.tr("ErrorValueEmpty"), l.tf("ErrorClientWrongEdition", &[&edition.display_name(), &edition.client_bin()]));
    let validate = Box::new(move |text: &str| {
        if text.trim().is_empty() {
            Err(empty.to_string())
        } else if !is_client_install_valid(text.trim(), edition) {
            Err(wrong.clone())
        } else {
            Ok(())
        }
    });
    let dir = dialogs
        .directory(
            l.tr("OnBoardingLocateConan"),
            l.tr("OnBoardingLocateConanText"),
            cx.config.client_path.clone(),
            validate,
        )
        .await
        .ok_or(Cancelled)?;
    let path = dir.display().to_string();
    tracing::info!(client_path = %path, "Changing conan exiles directory");
    cx.edit(move |c| c.client_path = path.clone());
    allow_conan_management(dialogs, cx).await?;
    Ok(is_client_install_valid(&cx.config.client_path, edition))
}

/// `OnBoardingAllowConanManagement`.
async fn allow_conan_management(dialogs: &Dialogs, cx: &mut Context) -> Flow<bool> {
    let l = cx.lang;
    let choices = vec![
        (l.tr("OnBoardingManageConanNo").to_string(), l.tr("OnBoardingManageConanNoSub").to_string()),
        (l.tr("OnBoardingManageConanYes").to_string(), l.tr("OnBoardingManageConanYesSub").to_string()),
    ];
    let choice = dialogs
        .branch(l.tr("OnBoardingManageConan"), l.tr("OnBoardingManageConanText"), choices)
        .await
        .ok_or(Cancelled)?;
    let manage = choice == 1;
    tracing::info!(manage_client = manage, "Change client management");
    let previous = cx.config.manage_client;
    cx.config.manage_client = manage;
    match apply_conan_management(dialogs, cx).await {
        Ok(done) => {
            cx.edit(move |c| c.manage_client = manage);
            Ok(done)
        }
        Err(Cancelled) => {
            cx.config.manage_client = previous;
            Err(Cancelled)
        }
    }
}

/// `OnBoardingApplyConanManagement`: makes the `Saved` folder of the game match `ManageClient` (a link to the
/// Trebuchet save, or a real folder with a save copied back).
async fn apply_conan_management(dialogs: &Dialogs, cx: &mut Context) -> Flow<bool> {
    let l = cx.lang;
    if cx.sample || !is_client_install_valid(&cx.config.client_path, cx.edition) {
        return Ok(false);
    }
    let paths = cx.paths();
    let files = AppFiles::new(&paths);
    let client_dir = trebuchet_os::path::full_path(Path::new(&cx.config.client_path)).map_err(|_| Cancelled)?;
    let saved = client_dir.join(FOLDER_GAME_SAVE);
    let primary = paths.primary_junction();
    let manage = cx.config.manage_client;
    tracing::info!(saved = %saved.display(), "Applying Conan Management");
    let is_link = trebuchet_os::links::is_link(&saved).unwrap_or(false);
    // `false`: Trebuchet restarts as administrator to go on.
    let outcome: Result<bool, Stop> = async {
        if !saved.exists() && !is_link {
            if !elevation_request(dialogs, cx, &client_dir).await? {
                return Ok(false);
            }
            if manage {
                trebuchet_os::links::make_directory_link(&saved, &primary).map_err(|e| e.to_string())?;
            } else if !files.client.list().is_empty() {
                let save = choose_client_save(dialogs, cx, &files).await?;
                std::fs::create_dir_all(&saved).map_err(|e| e.to_string())?;
                copy(&files.client.directory(&save), &saved).await?;
            }
            return Ok(true);
        }
        if is_link && !manage {
            if files.client.list().is_empty() {
                return Ok(true);
            }
            if !elevation_request(dialogs, cx, &client_dir).await? {
                return Ok(false);
            }
            let save = choose_client_save(dialogs, cx, &files).await?;
            trebuchet_os::links::remove_link(&saved).map_err(|e| e.to_string())?;
            std::fs::create_dir_all(&saved).map_err(|e| e.to_string())?;
            copy(&files.client.directory(&save), &saved).await?;
            return Ok(true);
        }
        if !is_link && manage {
            if !elevation_request(dialogs, cx, &client_dir).await? {
                return Ok(false);
            }
            let name = choose_client_save_name(dialogs, cx, &files).await?;
            copy_game_save(dialogs, l, &saved, &files.client.directory(&name), files.client.base_folder()).await?;
            let backup = trebuchet_os::links::replace_with_link(&saved, &primary).map_err(|e| e.to_string())?;
            if let Some(backup) = backup {
                tracing::warn!("Management enabled; original save backup retained at {}", backup.display());
            }
            return Ok(true);
        }
        if is_link {
            let target = trebuchet_os::links::link_target(&saved).ok().flatten();
            let same = target
                .is_some_and(|t| trebuchet_os::path::paths_equal(&t, &primary, trebuchet_os::path::CaseRule::Platform));
            if !same {
                if !elevation_request(dialogs, cx, &client_dir).await? {
                    return Ok(false);
                }
                tracing::warn!("Broken junction found, repairing");
                trebuchet_os::links::make_directory_link(&saved, &primary).map_err(|e| e.to_string())?;
            }
        }
        Ok(true)
    }
    .await;
    match outcome {
        Ok(done) => Ok(done),
        Err(Stop::Cancelled) => Err(Cancelled),
        Err(Stop::Error(message)) => {
            tracing::error!("Could not change game file management: {message}");
            dialogs.error(l.tr("OnBoardingManageConan"), message).await;
            Err(Cancelled)
        }
    }
}

/// Ends a step of a flow: cancelled, or an error the user is told about.
enum Stop {
    Cancelled,
    Error(String),
}

impl From<Cancelled> for Stop {
    fn from(_: Cancelled) -> Self {
        Stop::Cancelled
    }
}

impl From<String> for Stop {
    fn from(message: String) -> Self {
        Stop::Error(message)
    }
}

/// `OnBoardingElevationRequest`: the game folder must be writable; otherwise Trebuchet asks to restart as
/// administrator (the settings are saved first). `false`: the restart was asked for, stop here.
async fn elevation_request(dialogs: &Dialogs, cx: &Context, path: &Path) -> Result<bool, Stop> {
    if trebuchet_os::files::is_directory_writable(path, false) {
        return Ok(true);
    }
    let l = cx.lang;
    if trebuchet_os::elevation::is_process_elevated() {
        return Err(Stop::from(format!("Can't write in {}, permission denied", path.display())));
    }
    tracing::info!(path = %path.display(), "Requesting elevation");
    let text = format!("{}\n{}", l.tr("UACDialogText"), l.tr("OnBoardingManageConanUac"));
    let choices = vec![(l.tr("UACDialog").to_string(), l.tr("OnBoardingUpgradeSub").to_string())];
    dialogs.branch(l.tr("UACDialog"), text, choices).await.ok_or(Cancelled)?;
    // The window saves ClientPath and ManageClient before the restart.
    let manage = cx.config.manage_client;
    let _ = cx.events.send(AppEvent::Config(Box::new(move |c: &mut Config| c.manage_client = manage)));
    cx.restart(true);
    Ok(false)
}

/// `OnBoardingChooseClientSave`: the save to copy back into the game.
async fn choose_client_save(dialogs: &Dialogs, cx: &Context, files: &AppFiles) -> Result<String, Stop> {
    let list = files.client.list();
    if list.is_empty() {
        return choose_client_save_name(dialogs, cx, files).await;
    }
    let l = cx.lang;
    let index = dialogs
        .list(l.tr("OnBoardingGameSave"), l.tr("OnBoardingChooseGameSaveText"), list.clone())
        .await
        .ok_or(Cancelled)?;
    list.get(index).cloned().ok_or(Stop::Cancelled)
}

/// `OnBoardingChooseClientSaveName`: the name of a new save for the files of the game.
async fn choose_client_save_name(dialogs: &Dialogs, cx: &Context, files: &AppFiles) -> Result<String, Stop> {
    let l = cx.lang;
    let existing = files.client.list();
    let messages = [l.tr("ErrorNameEmpty"), l.tr("ErrorNameAlreadyTaken"), l.tr("ErrorNameInvalidCharacters")];
    let validate = Box::new(move |name: &str| {
        validate_client_save_name(name, &existing).map_err(|e| match e {
            trebuchet_data::files::NameError::Empty => messages[0].to_string(),
            trebuchet_data::files::NameError::Taken => messages[1].to_string(),
            _ => messages[2].to_string(),
        })
    });
    let name = dialogs
        .input(l.tr("OnBoardingGameSave"), l.tr("OnBoardingNewGameSave"), "", "", validate)
        .await
        .ok_or(Cancelled)?;
    Ok(name.trim().to_string())
}

/// A deep copy (`Tools.DeepCopyAsync`).
async fn copy(from: &Path, to: &Path) -> Result<(), Stop> {
    trebuchet_os::copy::copy_directory(from, to, CancellationToken::new(), Default::default())
        .await
        .map_err(|e| if e.is_cancelled() { Stop::Cancelled } else { Stop::from(e.to_string()) })
}

/// `CopyGameSave`: the `Saved` folder of the game into a new client save, through a staging folder next to the saves
/// so that an incomplete copy never shows up as a save. The original folder is never touched.
async fn copy_game_save(
    dialogs: &Dialogs,
    l: Lang,
    source: &Path,
    destination: &Path,
    profiles: &Path,
) -> Result<(), Stop> {
    let profiles = trebuchet_os::path::full_path(profiles).map_err(|e| Stop::from(e.to_string()))?;
    let destination = trebuchet_os::path::full_path(destination).map_err(|e| Stop::from(e.to_string()))?;
    if destination.parent() != Some(profiles.as_path()) || destination.exists() {
        return Err(Stop::from("A new client profile directory is required for importing saves.".to_string()));
    }
    let parent = profiles.parent().unwrap_or(&profiles).to_path_buf();
    let staging = parent.join(format!(".trebuchet-copy-{}", unique()));
    let token = CancellationToken::new();
    let progress = dialogs.progress(l.tr("OnBoardingManageConan"), l.tr("OnBoardingUpgradeCopy"), Some(token.clone()));
    let options = trebuchet_os::copy::CopyOptions::with_progress(progress.reporter());
    let result = trebuchet_os::copy::copy_directory(source, &staging, token.clone(), options).await;
    let result = match result {
        Ok(()) if token.is_cancelled() => Err(Stop::Cancelled),
        Ok(()) => std::fs::create_dir_all(&profiles)
            .and_then(|()| std::fs::rename(&staging, &destination))
            .map_err(|e| Stop::from(e.to_string())),
        Err(e) if e.is_cancelled() => Err(Stop::Cancelled),
        Err(e) => Err(Stop::from(e.to_string())),
    };
    if staging.exists() {
        let _ = std::fs::remove_dir_all(&staging);
    }
    progress.close();
    result
}

fn unique() -> String {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    format!("{:x}{:x}", nanos, std::process::id())
}

/// `OnBoardingChangeProfileDirectory`.
async fn move_profiles(dialogs: &Dialogs, cx: &mut Context, to_default: bool) -> Flow<()> {
    let l = cx.lang;
    let title = l.tr("SettingProfileDirectory");
    if cx.sample || cx.busy.load(Ordering::Relaxed) {
        dialogs.error(title, l.tr("ProfileDirectoryBusy")).await;
        return Err(Cancelled);
    }
    let edition = cx.edition;
    let paths = cx.paths();
    let source = paths.profile_root();
    let forbidden = vec![
        PathBuf::from(&cx.config.client_path),
        paths.workshop_folder(),
        paths.server_instance_path(),
        paths.primary_junction(),
    ];
    let target = if to_default {
        let target = default_profile_root();
        let _ = std::fs::create_dir_all(&target);
        target
    } else {
        let (src, forb) = (source.clone(), forbidden.clone());
        let invalid = l.tr("ErrorInvalidDirectory");
        let validate = Box::new(move |text: &str| {
            if text.trim().is_empty() {
                return Err(invalid.to_string());
            }
            match profile_move::check(&src, Path::new(text.trim()), edition, &forb) {
                DirectoryCheck::Ok | DirectoryCheck::HasData | DirectoryCheck::Unfinished => Ok(()),
                other => Err(check_error(l, other).to_string()),
            }
        });
        let dir = dialogs.directory(title, l.tr("SettingProfileDirectoryText"), "", validate).await.ok_or(Cancelled)?;
        trebuchet_os::path::full_path(&dir).unwrap_or(dir)
    };

    let mut check = blocking({
        let (s, t, f) = (source.clone(), target.clone(), forbidden.clone());
        move || profile_move::check(&s, &t, edition, &f)
    })
    .await;
    if check == DirectoryCheck::Unfinished {
        // What a move that did not finish (crash, power loss) left there was never in use: it goes before a new copy.
        tracing::info!("Removing what an unfinished move left in {}", target.display());
        check = blocking({
            let (s, t, f) = (source.clone(), target.clone(), forbidden.clone());
            move || {
                profile_move::discard(&t, edition);
                profile_move::check(&s, &t, edition, &f)
            }
        })
        .await;
    }
    let directory = if to_default { String::new() } else { target.display().to_string() };
    if check == DirectoryCheck::HasData {
        let text = l.tf("ProfileDirectoryUseExisting", &[&target.display(), &source.display()]);
        if !dialogs.confirm(title, text, l.tr("Yes")).await {
            return Err(Cancelled);
        }
        tracing::info!(
            "Saves and profiles: using the ones in {}, the ones in {} stay",
            target.display(),
            source.display()
        );
        let _ = std::fs::create_dir_all(target.join(edition.version_folder()));
        return switch_profile_directory(dialogs, cx, directory, String::new()).await;
    }
    if check != DirectoryCheck::Ok {
        dialogs.error(title, check_error(l, check)).await;
        return Err(Cancelled);
    }

    let token = CancellationToken::new();
    let links = blocking({
        let (s, t) = (source.clone(), token.clone());
        move || profile_move::find_links(&s, edition, &t)
    })
    .await;
    match links {
        Ok(links) if !links.is_empty() => {
            let list: Vec<String> = links.iter().map(|x| x.display().to_string()).collect();
            let text = l.tf("ProfileDirectoryLinks", &[&list.join("\n")]);
            dialogs.error(title, text).await;
            return Err(Cancelled);
        }
        Ok(_) => {}
        Err(e) => {
            let text = l.tf("ProfileDirectoryFailed", &[&e]);
            dialogs.error(title, text).await;
            return Err(Cancelled);
        }
    }
    let size = blocking({
        let s = source.clone();
        move || profile_move::measure(&s, edition, None)
    })
    .await
    .unwrap_or((0, 0));
    if let Some(free) = trebuchet_os::drive::free_space(&target)
        && free < size.1 + 256 * 1024 * 1024
    {
        let text = l.tf("ProfileDirectoryNoSpace", &[&format_size(size.1), &format_size(free)]);
        dialogs.error(title, text).await;
        return Err(Cancelled);
    }
    let text = l.tf("ProfileDirectoryConfirm", &[&source.display(), &target.display(), &size.0, &format_size(size.1)]);
    if !dialogs.confirm(title, text, l.tr("Yes")).await {
        return Err(Cancelled);
    }

    tracing::info!(
        "Moving saves and profiles from {} to {} ({} files, {} bytes)",
        source.display(),
        target.display(),
        size.0,
        size.1
    );
    let progress = dialogs.progress(l.tr("ProfileDirectoryMoving"), target.display().to_string(), Some(token.clone()));
    let report = progress.reporter();
    let busy = cx.busy.clone();
    let copied = blocking({
        let (s, t, token) = (source.clone(), target.clone(), token.clone());
        move || {
            profile_move::copy(&s, &t, edition, Some(Arc::new(report)), &token)?;
            // A start during the copy (the bot, the schedule) uses the old saves: the copy may miss what it wrote.
            if busy.load(Ordering::Relaxed) {
                profile_move::discard(&t, edition);
                return Err(MoveError::Failed("busy".into()));
            }
            Ok(())
        }
    })
    .await;
    progress.close();
    match copied {
        Ok(()) => {}
        Err(MoveError::Cancelled) => return Err(Cancelled),
        Err(MoveError::Failed(message)) => {
            let message = if message == "busy" { l.tr("ProfileDirectoryBusy").to_string() } else { message };
            tracing::error!("Moving saves and profiles failed, nothing was changed: {message}");
            let text = l.tf("ProfileDirectoryFailed", &[&message]);
            dialogs.error(title, text).await;
            return Err(Cancelled);
        }
    }

    retarget_save_links(&cx.config, &paths, &source, &target, edition);
    match switch_profile_directory(dialogs, cx, directory, source.display().to_string()).await {
        Ok(()) => Ok(()),
        Err(Cancelled) => {
            // The settings still name the old directory: the links go back and the copy, which is not in use, goes.
            retarget_save_links(&cx.config, &paths, &target, &source, edition);
            blocking(move || profile_move::discard(&target, edition)).await;
            Err(Cancelled)
        }
    }
}

/// `SwitchProfileDirectory`: the window writes the directory (and the old one to clean up) into the settings and
/// saves them at once; when that fails, the values go back and the user is told.
async fn switch_profile_directory(dialogs: &Dialogs, cx: &Context, directory: String, cleanup: String) -> Flow<()> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let _ = cx.events.send(AppEvent::SwitchProfileDirectory { directory, cleanup, reply: tx });
    match rx.await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(message)) => {
            let l = cx.lang;
            tracing::error!("The directory for saves and profiles could not be saved, nothing was changed: {message}");
            let text = l.tf("ProfileDirectoryFailed", &[&message]);
            dialogs.error(l.tr("SettingProfileDirectory"), text).await;
            Err(Cancelled)
        }
        Err(_) => Err(Cancelled),
    }
}

/// `RetargetSaveLinks`: the `Saved` links of the game and of the server instances follow the move right away.
fn retarget_save_links(config: &Config, paths: &AppPaths, source: &Path, target: &Path, edition: GameEdition) {
    let mut links = vec![paths.primary_junction()];
    for i in 0..config.server_instance_count.max(0) as usize {
        links.push(paths.instance_path(i).join(FOLDER_GAME_SAVE));
    }
    for link in links {
        if !trebuchet_os::links::is_link(&link).unwrap_or(false) {
            continue;
        }
        let Ok(Some(current)) = trebuchet_os::links::link_target(&link) else { continue };
        let Some(mapped) = profile_move::map_path(&current, source, target, edition) else { continue };
        if !mapped.is_dir() {
            continue;
        }
        match trebuchet_os::links::make_directory_link(&link, &mapped) {
            Ok(()) => tracing::info!("Saved link {} now points to {}", link.display(), mapped.display()),
            Err(e) => tracing::warn!(
                "Saved link {} was not changed, the next start of the game or server sets it: {e}",
                link.display()
            ),
        }
    }
}

fn check_error(l: Lang, check: DirectoryCheck) -> &'static str {
    match check {
        DirectoryCheck::Same => l.tr("ProfileDirectorySame"),
        DirectoryCheck::Network => l.tr("ProfileDirectoryNetwork"),
        DirectoryCheck::Overlap => l.tr("ProfileDirectoryOverlap"),
        DirectoryCheck::Occupied => l.tr("ProfileDirectoryOccupied"),
        _ => l.tr("ErrorInvalidDirectory"),
    }
}

/// `FormatSize` of the original: MB below a gigabyte (at least 0.1), GB above.
fn format_size(bytes: u64) -> String {
    const MB: f64 = 1024.0 * 1024.0;
    let bytes = bytes as f64;
    if bytes >= 1024.0 * MB {
        format!("{:.1} GB", bytes / (1024.0 * MB))
    } else {
        format!("{:.1} MB", (bytes / MB).max(0.1))
    }
}

/// Runs blocking file work off the flow runtime's workers.
async fn blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
    match tokio::task::spawn_blocking(work).await {
        Ok(value) => value,
        Err(e) => std::panic::resume_unwind(e.into_panic()),
    }
}

/// The text of the message about a crash of the game: what its log says and what to do about it.
pub fn game_crash_text(l: Lang, crash: &trebuchet_launcher::game_crash::GameCrash) -> String {
    use trebuchet_launcher::game_crash::CrashKind;
    let advice = match crash.kind {
        CrashKind::DataMismatch => l.t(
            "Das Spiel hat Daten gelesen, die nicht zu seiner Version passen. Meist ist ein Mod noch für eine ältere \
             Spielversion gebaut (sein Autor muss ihn neu bauen); seltener sind Spieldateien beschädigt (in Steam \
             „Dateien auf Fehler überprüfen“). Ein Start ohne Mods zeigt, was davon zutrifft.",
            "The game read data that does not match its version. Most often a mod was built for an older version of \
             the game (its author has to rebuild it); less often game files are damaged (\"Verify integrity of game \
             files\" in Steam). Starting once without mods tells which.",
        ),
        CrashKind::Other => l.t(
            "Startet das Spiel ohne Mods, liegt es an einem Mod der Liste; sonst in Steam die Spieldateien prüfen.",
            "If the game starts without mods, a mod of the list causes it; otherwise verify the game files in Steam.",
        ),
    };
    format!(
        "{}\n\n{}\n\n{advice}\n\n{} {}",
        l.t("Conan Exiles hat sich mit diesem Fehler beendet:", "Conan Exiles ended with this error:"),
        crash.reason.join("\n"),
        l.t("Log:", "Log:"),
        crash.log.display()
    )
}

/// Tells about a crash of the game; the folder of its log opens on request.
pub fn show_game_crash(s: &AppState, crash: std::sync::Arc<trebuchet_launcher::game_crash::GameCrash>) {
    let l = s.lang;
    let text = game_crash_text(l, &crash);
    s.spawn(move |dialogs, _| async move {
        let title = l.t("Das Spiel ist abgestürzt", "The game crashed");
        if dialogs.confirm(title, text, l.t("Log-Ordner öffnen", "Open log folder")).await
            && let Some(folder) = crash.log.parent()
        {
            open_folder(folder);
        }
    });
}
/// At most this many mods are named per kind of difference; the rest is counted.
const MISMATCH_LINES: usize = 12;

/// Whether the list of the server can replace the list the game was started with: a mod list (a sync list comes from
/// its address) and every mod of the server has a workshop ID. A name with ", " may hide a mod without one in front
/// of it ("Local, Name (id)" reads as one mod): then the list is only shown.
fn mismatch_adoptable(mismatch: &trebuchet_launcher::game_crash::ClientModMismatch) -> bool {
    mismatch.list.kind == trebuchet_data::files::ProfileKind::ModList
        && mismatch.report.entries_without_id().is_empty()
        && !mismatch.report.modlist().is_empty()
        && !mismatch.report.mods.iter().any(|m| m.name.contains(", "))
}

/// What a refusal for mods means for the list: which mods stand elsewhere, which are missing and which the server
/// does not have. `title` names an entry of the list (a workshop ID or a path).
pub fn mod_mismatch_text(
    l: Lang,
    mismatch: &trebuchet_launcher::game_crash::ClientModMismatch,
    title: &dyn Fn(&str) -> Option<String>,
) -> String {
    fn section<T>(out: &mut String, l: Lang, heading: &str, items: &[T], line: impl Fn(&T) -> String) {
        if items.is_empty() {
            return;
        }
        out.push_str("\n\n");
        out.push_str(heading);
        for item in items.iter().take(MISMATCH_LINES) {
            out.push_str("\n• ");
            out.push_str(&line(item));
        }
        if items.len() > MISMATCH_LINES {
            let more = (items.len() - MISMATCH_LINES).to_string();
            out.push_str("\n• ");
            out.push_str(&l.t("… und {n} weitere", "… and {n} more").replace("{n}", &more));
        }
    }
    let d = &mismatch.difference;
    let server = if mismatch.report.server.trim().is_empty() {
        l.t("Der Server", "The server").to_string()
    } else {
        l.t("Der Server {s}", "The server {s}").replace("{s}", &mismatch.report.server)
    };
    let mut text = l
        .t(
            "{server} hat das Spiel abgelehnt, weil die Mods nicht passen. Verglichen mit deiner Liste „{list}“:",
            "{server} refused the game because the mods do not match. Compared with your list “{list}”:",
        )
        .replace("{server}", &server)
        .replace("{list}", &mismatch.list.name);
    section(
        &mut text,
        l,
        l.t(
            "An anderer Stelle (der Server verlangt genau seine Reihenfolge):",
            "At another place (the server wants exactly its order):",
        ),
        &d.moved,
        |(m, here, there)| {
            l.t(
                "{name}: bei dir Stelle {here}, beim Server Stelle {there}",
                "{name}: place {here} here, {there} at the server",
            )
            .replace("{name}", &m.name)
            .replace("{here}", &here.to_string())
            .replace("{there}", &there.to_string())
        },
    );
    section(&mut text, l, l.t("Fehlen in deiner Liste:", "Missing from your list:"), &d.missing, |(place, m)| {
        let id = if m.workshop_id == 0 { String::new() } else { format!(" ({})", m.workshop_id) };
        l.t("{name}{id}, beim Server Stelle {place}", "{name}{id}, place {place} at the server")
            .replace("{name}", &m.name)
            .replace("{id}", &id)
            .replace("{place}", &place.to_string())
    });
    section(&mut text, l, l.t("Hat der Server nicht:", "Not on the server:"), &d.extra, |(place, entry)| {
        let name = title(entry).map_or_else(|| entry.clone(), |t| format!("{t} ({entry})"));
        l.t("{name}, bei dir Stelle {place}", "{name}, place {place} here")
            .replace("{name}", &name)
            .replace("{place}", &place.to_string())
    });
    text.push_str("\n\n");
    let update = l.tr("UpdateMods");
    if d.is_empty() {
        text.push_str(&l.t(
            "Die Liste hat dieselben Mods in derselben Reihenfolge wie der Server: wahrscheinlich hat eine Mod eine andere Version. „{update}“ ausführen; hat der Server die neue Version noch nicht, muss er neu starten.",
            "The list has the same mods in the same order as the server: most likely a mod has another version. Run “{update}”; when the server does not have the new version yet, it has to restart.",
        ).replace("{update}", update));
    } else if mismatch_adoptable(mismatch) {
        text.push_str(&l.t(
            "„Liste des Servers übernehmen“ setzt deine Liste genau auf die des Servers. Fehlende Mods lädt danach „{update}“ herunter.",
            "“Take the list of the server” sets your list to exactly the one of the server. Missing mods are then downloaded by “{update}”.",
        ).replace("{update}", update));
    } else if mismatch.list.kind == trebuchet_data::files::ProfileKind::Sync {
        text.push_str(l.t(
            "Das ist eine Sync-Liste: ihre Quelle (Sammlung oder Adresse) muss angepasst werden.",
            "This is a sync list: its source (collection or address) has to be changed.",
        ));
    }
    text
}

/// Tells why the server refused the game and offers to take its list.
pub fn show_mod_mismatch(s: &AppState, mismatch: std::sync::Arc<trebuchet_launcher::game_crash::ClientModMismatch>) {
    let l = s.lang;
    let titles: std::collections::HashMap<String, String> =
        s.mod_details.iter().map(|(id, d)| (id.to_string(), d.title.clone())).collect();
    let text = mod_mismatch_text(l, &mismatch, &|entry| titles.get(entry).cloned());
    let adoptable = mismatch_adoptable(&mismatch) && !mismatch.difference.is_empty();
    s.spawn(move |dialogs, events| async move {
        let title = l.t("Mods passen nicht zum Server", "The mods do not match the server");
        if !adoptable {
            dialogs.message(title, text).await;
            return;
        }
        if dialogs.confirm(title, text, l.t("Liste des Servers übernehmen", "Take the list of the server")).await {
            let _ = events.send(AppEvent::ModListReplace {
                list: mismatch.list.name.clone(),
                expected: mismatch.entries.clone(),
                entries: mismatch.report.modlist(),
            });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refusal_for_mods_names_the_mod_at_the_wrong_place() {
        use trebuchet_data::files::{ProfileKind, ProfileRef};
        use trebuchet_data::mismatch::{ModMismatchEntry, ModMismatchReport, compare_with_server};
        let ids: Vec<u64> = (1..=69).collect();
        let report = ModMismatchReport {
            log_file: String::new(),
            time_utc: None,
            server: "54.38.92.192".into(),
            mods: ids.iter().map(|id| ModMismatchEntry::new(format!("Mod {id}"), *id)).collect(),
        };
        let mut list: Vec<String> = (1..=68).map(|id: u64| id.to_string()).collect();
        list.insert(62, "69".into());
        list.push("777".into());
        let difference = compare_with_server(&report, &list);
        let mismatch = trebuchet_launcher::game_crash::ClientModMismatch {
            report,
            list: ProfileRef { kind: ProfileKind::ModList, name: "SchattenundLicht".into() },
            difference,
            entries: list,
        };
        let text = mod_mismatch_text(Lang::De, &mismatch, &|e| (e == "777").then(|| "Extra".to_string()));
        assert!(text.contains("Mod 69: bei dir Stelle 63, beim Server Stelle 69"), "{text}");
        assert!(text.contains("Extra (777), bei dir Stelle 70"), "{text}");
        assert!(text.contains("„SchattenundLicht“") && text.contains("54.38.92.192"), "{text}");
        assert!(mismatch_adoptable(&mismatch));
        assert!(text.contains(Lang::De.tr("UpdateMods")), "{text}");
        let mut unclear = mismatch.clone();
        unclear.report.mods[0].name = "Local, Mod 1".into();
        assert!(!mismatch_adoptable(&unclear), "a name with a comma may hide a mod without ID");
        let sync = trebuchet_launcher::game_crash::ClientModMismatch {
            list: ProfileRef { kind: ProfileKind::Sync, name: "S".into() },
            ..mismatch
        };
        assert!(!mismatch_adoptable(&sync) && mod_mismatch_text(Lang::En, &sync, &|_| None).contains("sync list"));
    }

    #[test]
    fn a_version_put_off_is_offered_again_after_twelve_hours_and_a_newer_one_at_once() {
        use trebuchet_support::update::AppVersion;
        let start = std::time::Instant::now();
        let v13 = AppVersion::parse("0.10.13");
        assert!(should_offer(None, v13, start), "nothing put off");
        let later = Some((v13, start));
        assert!(!should_offer(later, v13, start + std::time::Duration::from_secs(3600)), "an hour after Later");
        assert!(should_offer(later, v13, start + UPDATE_REMIND_AFTER), "twelve hours after Later");
        assert!(should_offer(later, AppVersion::parse("0.10.14"), start), "a newer version at once");
    }

    #[test]
    fn sizes_read_like_the_original() {
        assert_eq!(format_size(0), "0.1 MB");
        assert_eq!(format_size(5 * 1024 * 1024), "5.0 MB");
        assert_eq!(format_size(3 * 1024 * 1024 * 1024 / 2), "1.5 GB");
    }

    #[test]
    fn a_client_install_needs_the_client_of_the_edition() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().display().to_string();
        assert!(!is_client_install_valid(&root, GameEdition::Enhanced));
        assert!(!is_client_install_valid("", GameEdition::Enhanced));
        let bin = dir.path().join(FOLDER_GAME_BINARIES);
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join(GameEdition::Enhanced.client_bin()), "").unwrap();
        assert!(is_client_install_valid(&root, GameEdition::Enhanced));
        assert!(!is_client_install_valid(&root, GameEdition::Legacy));
    }

    #[test]
    fn the_crash_message_names_the_error_the_advice_and_the_log() {
        use trebuchet_launcher::game_crash::{CrashKind, GameCrash};
        let crash = GameCrash {
            reason: vec!["ObjectSerializationError: Serial size mismatch".into()],
            kind: CrashKind::DataMismatch,
            log: std::path::PathBuf::from(r"D:\Conan\ConanSandbox\Saved\Logs\ConanSandbox.log"),
        };
        let text = game_crash_text(Lang::De, &crash);
        assert!(text.starts_with("Conan Exiles hat sich mit diesem Fehler beendet:\n\nObjectSerializationError"));
        assert!(text.contains("Ein Start ohne Mods zeigt"));
        assert!(text.ends_with(r"Log: D:\Conan\ConanSandbox\Saved\Logs\ConanSandbox.log"));
        let other = GameCrash { kind: CrashKind::Other, ..crash };
        assert!(game_crash_text(Lang::En, &other).contains("If the game starts without mods"));
    }
}
