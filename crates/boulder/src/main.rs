//! `boulder`: the command line of Trebuchet.
//!
//! The C# Boulder has `lamb client|server`, `kill` and `bot` (see docs/rust-port/FEATURE-PARITY.md).
//! This first version holds the commands to try the download backends:
//!
//! ```text
//! boulder [--live | --enhanced [--ptc]] mods update 880454836 1159180273 [--backend depotdownloader] [--no-fallback]
//! boulder mods status 880454836
//! boulder server install --dir D:\Server [--app 443030] [--branch public] [--validate]
//! ```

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
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Workshop mods.
    #[command(subcommand)]
    Mods(ModsCommand),
    /// Dedicated server files.
    #[command(subcommand)]
    Server(ServerCommand),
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

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .init();
    let cli = Cli::parse();
    let edition = edition(&cli)?;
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
    }
    Ok(())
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
