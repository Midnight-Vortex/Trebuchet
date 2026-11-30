//! The GitHub releases updater (port of `tot-lib/GithubUpdater.cs` and `tot-lib/GithubRelease.cs`).

use super::transport::{UpdateError, UpdateTransport};
use super::version::AppVersion;
use crate::dates::JsonDateTime;
use chrono::{DateTime, Utc};
use serde::Deserialize;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Owner of the repository whose releases this fork publishes.
pub const DEFAULT_UPDATE_OWNER: &str = "Midnight-Vortex";
/// Repository of the releases.
pub const DEFAULT_UPDATE_REPO: &str = "Trebuchet";
/// The owner the C# version hard-codes (`AppConstants.GithubOwnerUpdate`): the upstream project.
pub const UPSTREAM_UPDATE_OWNER: &str = "Totchinuko";
/// Content type of the Windows installer asset (`GithubUpdater.WindowsMimeType`).
pub const WINDOWS_MIME_TYPE: &str = "application/x-msdownload";
/// Timeout of the release list request.
pub const CHECK_TIMEOUT: Duration = Duration::from_secs(10);
/// Timeout of the installer download (until the answer, and for each part of the data).
pub const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(15);

/// URL of the releases of a repository (`GithubUpdater.ReleaseUrl`).
pub fn releases_url(owner: &str, repo: &str) -> String {
    format!("https://api.github.com/repos/{owner}/{repo}/releases")
}

/// The asset content type of this platform (`AppConstants.GetUpdateContentType`): the Windows installer on
/// Windows, empty elsewhere.
pub fn default_content_type() -> &'static str {
    if cfg!(windows) { WINDOWS_MIME_TYPE } else { "" }
}

/// `User-Agent` of the requests: `TotTrebuchet/<version>`.
pub fn user_agent(current: AppVersion) -> String {
    format!("TotTrebuchet/{current}")
}

/// A release of the GitHub API (the fields the updater reads).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct GithubRelease {
    /// Title of the release; the version is read from it. `null` counts as empty.
    #[serde(default, deserialize_with = "null_as_empty")]
    pub name: String,
    /// Release notes (markdown).
    #[serde(default, deserialize_with = "null_as_empty")]
    pub body: String,
    /// Publication time.
    #[serde(default)]
    pub published_at: Option<String>,
    /// Files of the release.
    #[serde(default)]
    pub assets: Vec<GithubAsset>,
}

/// A file of a release.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct GithubAsset {
    /// File name.
    #[serde(default, deserialize_with = "null_as_empty")]
    pub name: String,
    /// Download URL.
    #[serde(default, deserialize_with = "null_as_empty")]
    pub browser_download_url: String,
    /// Content type given at upload.
    #[serde(default, deserialize_with = "null_as_empty")]
    pub content_type: String,
    /// Size in bytes.
    #[serde(default)]
    pub size: u64,
}

fn null_as_empty<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    Ok(Option::<String>::deserialize(deserializer)?.unwrap_or_default())
}

/// Reads the answer of the releases API.
pub fn parse_releases(json: &str) -> Result<Vec<GithubRelease>, UpdateError> {
    Ok(serde_json::from_str::<Option<Vec<GithubRelease>>>(json)?.unwrap_or_default())
}

/// A newer version that can be installed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateInfo {
    /// Title of the release (`Name`).
    pub name: String,
    /// Its version.
    pub version: AppVersion,
    /// Release notes of every newer release, as markdown (`Body`).
    pub body: String,
    /// Publication time (`Date`).
    pub date: Option<DateTime<Utc>>,
    /// URL of the installer (`Url`).
    pub url: String,
    /// Size of the installer in bytes (`Size`).
    pub size: u64,
}

/// `CheckForUpdates` without the request: the first release with an asset of `content_type` is the candidate; it
/// is an update when its version (from the name) is newer than `current`.
pub fn find_update(releases: &[GithubRelease], current: AppVersion, content_type: &str) -> Option<UpdateInfo> {
    let latest = releases.iter().find(|release| release.assets.iter().any(|a| a.content_type == content_type))?;
    let version = AppVersion::parse(&latest.name);
    if version <= current {
        return None;
    }
    let asset = latest.assets.iter().find(|a| a.content_type == content_type)?;
    Some(UpdateInfo {
        name: latest.name.clone(),
        version,
        body: aggregate_release_notes(current, releases),
        date: latest.published_at.as_deref().and_then(JsonDateTime::parse).map(|date| date.to_utc()),
        url: asset.browser_download_url.clone(),
        size: asset.size,
    })
}

/// `AggregatePastUpdates`: `# <name>` and the notes of each release from the top of the list while it is newer
/// than `current` (the list is newest first), separated by empty lines; lines end with the platform line break.
pub fn aggregate_release_notes(current: AppVersion, releases: &[GithubRelease]) -> String {
    let new_line = if cfg!(windows) { "\r\n" } else { "\n" };
    let mut notes = String::new();
    for release in releases {
        if AppVersion::parse(&release.name) <= current {
            break;
        }
        notes.push_str(&format!("# {}{new_line}{}{new_line}{new_line}{new_line}", release.name, release.body));
    }
    notes
}

/// File name of the download: the last segment of the URL path (`Uri.Segments.Last()`), never a path.
pub fn installer_file_name(url: &str) -> Result<String, UpdateError> {
    let parsed = reqwest::Url::parse(url).map_err(|_| UpdateError::InvalidUrl(url.to_owned()))?;
    let name = parsed.path_segments().and_then(|mut segments| segments.next_back()).unwrap_or_default();
    if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\\', ':']) {
        return Err(UpdateError::InvalidUrl(url.to_owned()));
    }
    Ok(name.to_owned())
}

/// The updater (`GithubUpdater`): checks the releases of a repository and downloads the installer.
///
/// The C# version hard-codes the upstream repository `Totchinuko/Trebuchet`, although this fork publishes its own
/// releases; the repository is a parameter here and defaults to [`DEFAULT_UPDATE_OWNER`]/[`DEFAULT_UPDATE_REPO`]
/// (`Midnight-Vortex/Trebuchet`).
#[derive(Debug, Clone)]
pub struct GithubUpdater<T> {
    owner: String,
    repo: String,
    content_type: String,
    transport: T,
}

impl<T: UpdateTransport> GithubUpdater<T> {
    /// An updater for `Midnight-Vortex/Trebuchet` and the asset type of this platform.
    pub fn new(transport: T) -> Self {
        Self {
            owner: DEFAULT_UPDATE_OWNER.to_owned(),
            repo: DEFAULT_UPDATE_REPO.to_owned(),
            content_type: default_content_type().to_owned(),
            transport,
        }
    }

    /// Another repository (e.g. the upstream [`UPSTREAM_UPDATE_OWNER`]).
    pub fn with_repository(mut self, owner: impl Into<String>, repo: impl Into<String>) -> Self {
        self.owner = owner.into();
        self.repo = repo.into();
        self
    }

    /// Another asset content type.
    pub fn with_content_type(mut self, content_type: impl Into<String>) -> Self {
        self.content_type = content_type.into();
        self
    }

    /// The transport.
    pub fn transport(&self) -> &T {
        &self.transport
    }

    /// The releases URL of the repository.
    pub fn releases_url(&self) -> String {
        releases_url(&self.owner, &self.repo)
    }

    /// `CheckForUpdates`: `Some` when a newer release with an installer exists.
    pub async fn check_for_updates(&self, current: AppVersion) -> Result<Option<UpdateInfo>, UpdateError> {
        let json = self.transport.get_text(&self.releases_url(), &user_agent(current), CHECK_TIMEOUT).await?;
        let releases = parse_releases(&json)?;
        Ok(find_update(&releases, current, &self.content_type))
    }

    /// `DownloadUpdate`: downloads the installer into `temp_dir` (a file of the same name is replaced) and reports
    /// the bytes received so far. Returns the path of the file; a broken download leaves no file behind.
    pub async fn download_update(
        &self,
        update: &UpdateInfo,
        temp_dir: &Path,
        progress: &mut (dyn FnMut(u64) + Send),
    ) -> Result<PathBuf, UpdateError> {
        let path = temp_dir.join(installer_file_name(&update.url)?);
        if path.exists() {
            fs::remove_file(&path)?;
        }
        let mut file = File::create(&path)?;
        let mut received = 0u64;
        let mut write = |chunk: &[u8]| {
            file.write_all(chunk)?;
            received += chunk.len() as u64;
            progress(received);
            Ok(())
        };
        let downloaded = self.transport.download(&update.url, DOWNLOAD_TIMEOUT, &mut write).await;
        let result = downloaded.and_then(|()| file.flush().map_err(UpdateError::from));
        drop(file);
        if let Err(error) = result {
            let _ = fs::remove_file(&path);
            return Err(error);
        }
        Ok(path)
    }
}
