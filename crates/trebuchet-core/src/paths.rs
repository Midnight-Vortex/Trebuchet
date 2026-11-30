//! Standard folders of Trebuchet (port of `AppSetup.GetAppConfigDirectory` and
//! `AppSetup.GetCommonAppDataDirectoryDefault`, which use `tot-lib` `GetStandardFolder`).

use crate::constants::{COMPANY_FOLDER, PRODUCT_FOLDER};
use std::path::PathBuf;

/// Settings and logs: `%AppData%\totchinuko\trebuchet` on Windows.
pub fn app_config_dir() -> Option<PathBuf> {
    directories::BaseDirs::new().map(|d| d.config_dir().join(COMPANY_FOLDER).join(PRODUCT_FOLDER))
}

/// Default directory of downloaded data (server instances, workshop mods):
/// `%ProgramData%\totchinuko\trebuchet` on Windows. The user can choose another one in the settings.
pub fn default_data_dir() -> Option<PathBuf> {
    common_app_data().map(|d| d.join(COMPANY_FOLDER).join(PRODUCT_FOLDER))
}

#[cfg(windows)]
fn common_app_data() -> Option<PathBuf> {
    std::env::var_os("ProgramData").map(PathBuf::from)
}

/// Not Windows: the game only runs on Windows, this is for development and tests.
#[cfg(not(windows))]
fn common_app_data() -> Option<PathBuf> {
    directories::BaseDirs::new().map(|d| d.data_dir().to_path_buf())
}
