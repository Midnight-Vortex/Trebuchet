//! Moving and backing up Trebuchet.
//!
//! On the same PC there is nothing to move: the Rust version reads and writes the files of the C# version where
//! they are (settings in `%APPDATA%\totchinuko\trebuchet`, saves and mod lists in `Documents\totchinuko\trebuchet`
//! or the directory chosen for them, server and mod downloads in `%ProgramData%`). This crate is for everything
//! else:
//!
//! * [`Locations`] and [`inventory`]: where the data of each edition is and what there is (also of the installed
//!   C# version, [`installed_version`]).
//! * [`export`]: settings, Discord bot settings, game saves, server saves, mod lists and sync lists into one ZIP
//!   file, optionally with the game databases of the saves. Downloads (servers, workshop mods) are not included:
//!   they come from Steam again.
//! * [`plan_import`] and [`apply_import`]: such a ZIP file, or a folder copied from another PC, into the places of
//!   this PC, with a preview, a rule for existing files and a backup of everything that gets replaced.
//!
//! * [`profile_move`]: the saves and profiles of an edition to another folder on this PC (Settings › directory for
//!   saves and profiles), with the clean-up at the next start.
//!
//! Secrets (Discord bot token and webhooks) are protected for one Windows user on one PC (DPAPI). They are only
//! exported on request and only help when imported by the same user on the same PC; elsewhere the token is entered
//! again.

mod archive;
mod locations;
mod plan;
pub mod profile_move;

pub use archive::{ExportOptions, ExportSummary, Manifest, export};
pub use locations::{EditionInventory, Installed, Inventory, Locations, installed_version, inventory};
pub use plan::{
    Conflict, ImportPlan, ImportSource, ImportSummary, ItemKind, PlannedItem, Policy, apply_import, plan_import,
};

use std::path::PathBuf;

/// Progress of an export or import: files done, files in total, the current file.
pub type Progress<'a> = &'a mut dyn FnMut(usize, usize, &str);

#[derive(Debug, thiserror::Error)]
pub enum MigrateError {
    #[error("{0}: {1}")]
    Io(PathBuf, std::io::Error),
    #[error("not a Trebuchet export: {0}")]
    NotAnExport(String),
    #[error("unsafe path in the archive: {0}")]
    UnsafePath(String),
    #[error("the archive is damaged: {0}")]
    Zip(String),
    #[error("cancelled")]
    Cancelled,
}

impl MigrateError {
    pub(crate) fn io(path: impl Into<PathBuf>) -> impl FnOnce(std::io::Error) -> Self {
        let path = path.into();
        move |e| Self::Io(path, e)
    }
}

pub type Result<T> = std::result::Result<T, MigrateError>;
