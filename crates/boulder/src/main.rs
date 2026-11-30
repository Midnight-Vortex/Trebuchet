//! `boulder`: the command line of Trebuchet (port of `Boulder/`).
//!
//! ```text
//! boulder [--live | --enhanced [--ptc]] [--experiment] lamb client [-m <mod list>] [-s <save>] [-b] [-a <connection>]
//! boulder lamb server [-m <mod list>] [-s <save>] [-i <instance>]
//! boulder kill server [<instance>] | kill client
//! boulder bot      (the Discord bot without the window; Ctrl+C ends it)
//! boulder mods update 880454836 1159180273 [--backend depotdownloader] [--no-fallback]
//! boulder mods status 880454836
//! boulder server install --dir D:\Server [--app 443030] [--branch public] [--validate]
//! ```
//!
//! It logs to `logs\boulder<date>.log` (7 days) and the console, answers the Ctrl+C helper call (`--send-ctrl-c`)
//! like Trebuchet, and refuses to work when the folder of the saves is not there.

mod bot;
mod lamb;
mod modapi;

use anyhow::{Context, Result, bail};
use clap::{Args, Parser, Subcommand};
use std::path::PathBuf;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;
use trebuchet_core::GameEdition;
use trebuchet_core::constants::{APP_ID_LIVE_CLIENT, ARG_ENHANCED, ARG_LIVE, ARG_PTC};
use trebuchet_steam::{
    AppRequest, BackendKind, BackendSettings, ContentDownloader, JobContext, ProgressEvent, UgcStatus, WorkshopItem,
    WorkshopLayout,
};

#[derive(Parser)]
#[command(name = "boulder", version, about = "Trebuchet command line")]
struct Cli {
    /// Legacy edition (the former Live build).
    #[arg(long, global = true)]
    live: bool,
    /// Enhanced edition.
    #[arg(long, global = true)]
    enhanced: bool,
    /// Enhanced public test client.
    #[arg(long, global = true)]
    ptc: bool,
    /// Directory of the downloaded data (default %ProgramData%\totchinuko\trebuchet).
    #[arg(long, global = true)]
    data_dir: Option<PathBuf>,
    /// Experimental options (`--experiment`).
    #[arg(long, global = true)]
    experiment: bool,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Start the game or a server instance and exit.
    #[command(subcommand)]
    Lamb(LambCommand),
    /// Kill the game or a server instance.
    #[command(subcommand)]
    Kill(KillCommand),
    /// Run the Discord bot without the window (with the launcher and its tick, and the Mod API push); Ctrl+C ends it.
    Bot,
    /// The Mod API push (players' launchers read the mod list and the server state there).
    #[command(subcommand)]
    Modapi(ModapiCommand),
    /// Workshop mods.
    #[command(subcommand)]
    Mods(ModsCommand),
    /// Dedicated server files.
    #[command(subcommand)]
    Server(ServerCommand),
}

#[derive(Subcommand)]
enum ModapiCommand {
    /// Show the settings (the key only as set or not).
    Status,
    /// Send once now with the saved settings, also while automatic sending is off.
    Send,
    /// Save the key, read as one line from the standard input (Windows: protected for the current user).
    SetKey,
}

#[derive(Subcommand)]
enum LambCommand {
    /// Start a conan exile client process and exit.
    Client {
        /// Mod list name as seen in Trebuchet.
        #[arg(short = 'm', long = "modlist", default_value = "")]
        modlist: String,
        /// Client save name as seen in Trebuchet.
        #[arg(short = 's', long = "save", default_value = "")]
        save: String,
        /// Start with BattlEye.
        #[arg(short = 'b', long = "battle-eye")]
        battle_eye: bool,
        /// Try to auto connect to a client connection (trebuchet://clients/<save>/<connection>).
        #[arg(short = 'a', long = "auto-connect")]
        auto_connect: Option<String>,
    },
    /// Start a conan exile server process and exit.
    Server {
        /// Mod list name as seen in Trebuchet.
        #[arg(short = 'm', long = "modlist", default_value = "")]
        modlist: String,
        /// Server save name as seen in Trebuchet.
        #[arg(short = 's', long = "save", default_value = "")]
        save: String,
        /// Instance number of your Trebuchet install.
        #[arg(short = 'i', long = "instance", default_value_t = 0)]
        instance: i32,
    },
}

#[derive(Subcommand)]
enum KillCommand {
    /// Kill the server process of an instance.
    Server {
        /// Instance number.
        #[arg(default_value_t = 0)]
        instance: i32,
    },
    /// Kill the game.
    Client,
}

#[derive(Subcommand)]
enum ModsCommand {
    /// Download or update workshop items.
    Update {
        /// Published file IDs.
        #[arg(required = true)]
        ids: Vec<u64>,
        /// App the items belong to.
        #[arg(long, default_value_t = APP_ID_LIVE_CLIENT)]
        app: u32,
        #[command(flatten)]
        backend: BackendArgs,
    },
    /// Show what is installed.
    Status {
        #[arg(required = true)]
        ids: Vec<u64>,
    },
}

#[derive(Subcommand)]
enum ServerCommand {
    /// Install or update the dedicated server into a directory.
    Install {
        #[arg(long)]
        dir: PathBuf,
        /// Default: the server app of the edition.
        #[arg(long)]
        app: Option<u32>,
        #[arg(long, default_value = "public")]
        branch: String,
        #[arg(long)]
        validate: bool,
        #[command(flatten)]
        backend: BackendArgs,
    },
}

#[derive(Args)]
struct BackendArgs {
    /// Backend tried first: steamroom (default) or depotdownloader.
    #[arg(long, default_value_t = BackendKind::Steamroom)]
    backend: BackendKind,
    /// Do not try the other backend when the first one fails.
    #[arg(long)]
    no_fallback: bool,
    /// Path of DepotDownloader(.exe).
    #[arg(long)]
    depot_downloader: Option<PathBuf>,
    /// Parallel chunk downloads.
    #[arg(long, default_value_t = 8)]
    max_downloads: usize,
}

impl BackendArgs {
    fn settings(&self) -> BackendSettings {
        BackendSettings {
            primary: self.backend,
            fallback: !self.no_fallback,
            depot_downloader_path: self.depot_downloader.clone(),
            max_downloads: self.max_downloads,
        }
    }
}

fn main() -> Result<()> {
    // `--send-ctrl-c <pid>`: the helper that stops a server with Ctrl+C, as in Trebuchet.
    if let Some(code) = trebuchet_os::ctrl_c::handle_helper_call() {
        std::process::exit(code);
    }
    let cli = Cli::parse();
    match trebuchet_support::logging::default_log_dir() {
        Some(dir) => {
            if let Err(e) = trebuchet_support::logging::init_boulder_logging(&dir) {
                eprintln!("cannot start the log: {e}");
            }
        }
        None => tracing_subscriber::fmt()
            .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
            .init(),
    }
    trebuchet_os::ctrl_c::use_helper(std::env::current_exe().ok());
    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;
    let code = runtime.block_on(run(cli))?;
    std::process::exit(code);
}

async fn run(cli: Cli) -> Result<i32> {
    let edition = edition(&cli)?;
    match cli.command {
        Command::Lamb(LambCommand::Client { modlist, save, battle_eye, auto_connect }) => {
            return Ok(lamb::lamb_client(edition, cli.experiment, &save, &modlist, battle_eye, auto_connect).await);
        }
        Command::Lamb(LambCommand::Server { modlist, save, instance }) => {
            return Ok(lamb::lamb_server(edition, cli.experiment, &save, &modlist, instance).await);
        }
        Command::Kill(KillCommand::Server { instance }) => return Ok(lamb::kill_server(edition, instance).await),
        Command::Kill(KillCommand::Client) => return Ok(lamb::kill_client(edition).await),
        Command::Bot => return Ok(bot::run(edition, cli.experiment).await),
        Command::Modapi(ModapiCommand::Status) => return Ok(modapi::status(edition)),
        Command::Modapi(ModapiCommand::SetKey) => return Ok(modapi::set_key(edition)),
        Command::Modapi(ModapiCommand::Send) => return Ok(modapi::send(edition, cli.experiment).await),
        _ => {}
    }
    let data_dir = match &cli.data_dir {
        Some(dir) => dir.clone(),
        None => trebuchet_core::paths::default_data_dir().context("no data directory, use --data-dir")?,
    };
    let layout = WorkshopLayout::in_data_dir(&data_dir);

    let cancel = CancellationToken::new();
    let ctrl_c = cancel.clone();
    tokio::spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            ctrl_c.cancel();
        }
    });

    match cli.command {
        Command::Mods(ModsCommand::Status { ids }) => {
            let store = layout.load_store();
            for id in ids {
                let installed = store.installed_ugc_manifest_ids.get(&id).copied();
                let state = match installed {
                    None => UgcStatus::Missing,
                    Some(m) => store.ugc_status(id, m),
                };
                let file = layout.resolve_mod_file(id).map(|p| p.display().to_string()).unwrap_or_default();
                println!(
                    "{id}\t{state:?}\tmanifest {}\t{file}",
                    installed.map(|m| m.to_string()).unwrap_or("-".into())
                );
            }
        }
        Command::Mods(ModsCommand::Update { ids, app, backend }) => {
            let settings = backend.settings();
            let downloader = ContentDownloader::from_settings(&settings);
            let items: Vec<WorkshopItem> = ids
                .iter()
                .map(|&id| WorkshopItem { published_file_id: id, consumer_app_id: app, manifest_id: 0 })
                .collect();
            let ctx = context(cancel, &settings);
            let mut failed = 0;
            for outcome in downloader.update_workshop_items(&layout, &items, &ctx).await {
                match outcome.result {
                    Ok((kind, install)) => println!(
                        "{}\tinstalled with {kind}\tmanifest {}\t{}",
                        outcome.published_file_id,
                        install.manifest_id,
                        install.dir.display()
                    ),
                    Err(e) => {
                        failed += 1;
                        eprintln!("{}\tfailed: {e}", outcome.published_file_id);
                    }
                }
            }
            if failed > 0 {
                bail!("{failed} of {} items failed", items.len());
            }
        }
        Command::Server(ServerCommand::Install { dir, app, branch, validate, backend }) => {
            let settings = backend.settings();
            let downloader = ContentDownloader::from_settings(&settings);
            let request =
                AppRequest { app_id: app.unwrap_or(edition.server_app_id()), branch, install_dir: dir, validate };
            let (kind, install) = downloader.download_app(&request, &context(cancel, &settings)).await?;
            println!("app {} installed with {kind}: {:?}", request.app_id, install.depots);
        }
        Command::Lamb(_) | Command::Kill(_) | Command::Bot | Command::Modapi(_) => {}
    }
    Ok(0)
}

/// Same rules as `Constants.ParseEditionArgs`: `--live` together with `--enhanced` or `--ptc` is refused.
fn edition(cli: &Cli) -> Result<GameEdition> {
    let args = [(cli.live, ARG_LIVE), (cli.enhanced, ARG_ENHANCED), (cli.ptc, ARG_PTC)]
        .into_iter()
        .filter_map(|(set, arg)| set.then_some(arg));
    if cli.live && (cli.enhanced || cli.ptc) {
        bail!("--live cannot be combined with --enhanced or --ptc");
    }
    Ok(GameEdition::parse_args(args).unwrap_or_default())
}

fn context(cancel: CancellationToken, settings: &BackendSettings) -> JobContext {
    let mut ctx = JobContext::new(cancel);
    ctx.max_downloads = settings.max_downloads;
    ctx.progress = Some(Arc::new(|event| match event {
        ProgressEvent::Started { label, total_bytes } => tracing::info!("{label}: {total_bytes} bytes"),
        ProgressEvent::Finished { label } => tracing::info!("{label}: done"),
        ProgressEvent::Message(line) => tracing::debug!("{line}"),
        ProgressEvent::Bytes { .. } | ProgressEvent::Percent(_) => {}
    }));
    ctx
}
