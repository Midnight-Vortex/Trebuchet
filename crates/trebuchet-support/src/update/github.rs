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
/// Tags of the releases of the Rust version (`rust-v0.10.0`): the Rust app updates from these only.
pub const RUST_TAG_PREFIX: &str = "rust-v";
/// Asset types of the Rust setup: it is published zipped, so that the updater of the C# version (which takes the first
/// release with a `application/x-msdownload` asset) never offers it.
pub const RUST_SETUP_CONTENT_TYPES: [&str; 3] =
    ["application/zip", "application/x-zip-compressed", "application/x-zip"];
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
    /// The tag (`v0.9.39`, `rust-v0.10.0`).
    #[serde(default, deserialize_with = "null_as_default")]
    pub tag_name: String,
    /// Title of the release; the version is read from it. `null` counts as empty.
    #[serde(default, deserialize_with = "null_as_default")]
    pub name: String,
    /// Release notes (markdown).
    #[serde(default, deserialize_with = "null_as_default")]
    pub body: String,
    /// Not published yet (GitHub lists drafts only to those who may edit them): the Rust channel never offers one.
    #[serde(default, deserialize_with = "null_as_default")]
    pub draft: bool,
    /// Marked as pre-release. The Rust channel does not look at it: while the Rust version is a preview, every one of
    /// its releases is a pre-release; a test build is told by its tag instead (see [`find_rust_update`]).
    #[serde(default, deserialize_with = "null_as_default")]
    pub prerelease: bool,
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
    #[serde(default, deserialize_with = "null_as_default")]
    pub name: String,
    /// Download URL.
    #[serde(default, deserialize_with = "null_as_default")]
    pub browser_download_url: String,
    /// Content type given at upload.
    #[serde(default, deserialize_with = "null_as_default")]
    pub content_type: String,
    /// Size in bytes.
    #[serde(default)]
    pub size: u64,
}

fn null_as_default<'de, D: serde::Deserializer<'de>, T: Deserialize<'de> + Default>(
    deserializer: D,
) -> Result<T, D::Error> {
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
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

/// The update of the Rust channel: the newest offered release with a zipped setup, newer than `current`.
///
/// Offered are the releases tagged [`RUST_TAG_PREFIX`] and a plain version of two to four numbers (`rust-v0.10.1`)
/// that are no draft. A tag with more after the numbers (`rust-v0.11.0-rc1`, `rust-v1.0-beta`) is a test build and
/// skipped. GitHub's pre-release flag is not used: while the Rust version is a preview, all its releases carry it.
///
/// The version comes from the tag; the titles carry none, so that the C# version never takes them for an update (and
/// a number in a title must not count). The release notes are those of the offered releases newer than `current`.
pub fn find_rust_update(releases: &[GithubRelease], current: AppVersion) -> Option<UpdateInfo> {
    let rust: Vec<GithubRelease> = releases
        .iter()
        .filter(|r| is_offered_rust_release(r))
        .map(|r| GithubRelease { name: format!("{} {}", r.name, r.tag_name).trim().to_owned(), ..r.clone() })
        .collect();
    let latest =
        rust.iter().find(|r| r.assets.iter().any(|a| RUST_SETUP_CONTENT_TYPES.contains(&a.content_type.as_str())))?;
    let version = rust_tag_version(latest);
    if version <= current {
        return None;
    }
    let asset = latest.assets.iter().find(|a| RUST_SETUP_CONTENT_TYPES.contains(&a.content_type.as_str()))?;
    Some(UpdateInfo {
        name: latest.name.clone(),
        version,
        body: aggregate_notes(current, &rust, rust_tag_version),
        date: latest.published_at.as_deref().and_then(JsonDateTime::parse).map(|date| date.to_utc()),
        url: asset.browser_download_url.clone(),
        size: asset.size,
    })
}

/// A release the Rust channel may offer (see [`find_rust_update`]).
fn is_offered_rust_release(release: &GithubRelease) -> bool {
    let plain_version = |version: &str| {
        (2..=4).contains(&version.split('.').count())
            && version.split('.').all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
    };
    !release.draft && release.tag_name.strip_prefix(RUST_TAG_PREFIX).is_some_and(plain_version)
}

/// The version of a Rust release, from its tag.
fn rust_tag_version(release: &GithubRelease) -> AppVersion {
    AppVersion::parse(release.tag_name.strip_prefix(RUST_TAG_PREFIX).unwrap_or(&release.tag_name))
}

/// True for the installer in the setup archive: `Trebuchet*Setup*.exe`, in any case.
fn is_setup_file_name(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.strip_prefix("trebuchet").and_then(|rest| rest.strip_suffix(".exe")).is_some_and(|rest| rest.contains("setup"))
}

/// The installer of a zipped setup, written into `folder` (made new for this download): the first file of the
/// archive named `Trebuchet*Setup*.exe` (see [`is_setup_file_name`]). Any other program in it is never taken.
fn extract_installer(zip_path: &Path, folder: &Path) -> Result<PathBuf, UpdateError> {
    let invalid = |e: &dyn std::fmt::Display| UpdateError::from(std::io::Error::other(format!("setup archive: {e}")));
    let mut archive = zip::ZipArchive::new(File::open(zip_path)?).map_err(|e| invalid(&e))?;
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).map_err(|e| invalid(&e))?;
        let Some(name) = entry.enclosed_name().and_then(|p| p.file_name().map(PathBuf::from)) else { continue };
        if !entry.is_file() || !name.to_str().is_some_and(is_setup_file_name) {
            continue;
        }
        let target = folder.join(name);
        let mut out = File::create_new(&target)?;
        std::io::copy(&mut entry, &mut out)?;
        out.flush()?;
        return Ok(target);
    }
    Err(invalid(&"no Trebuchet*Setup*.exe in the archive"))
}

/// `AggregatePastUpdates`: `# <name>` and the notes of each release from the top of the list while it is newer
/// than `current` (the list is newest first), separated by empty lines; lines end with the platform line break.
/// The version of a release comes from its name, as in C#.
pub fn aggregate_release_notes(current: AppVersion, releases: &[GithubRelease]) -> String {
    aggregate_notes(current, releases, |release| AppVersion::parse(&release.name))
}

/// [`aggregate_release_notes`] with the version of a release from `version_of`.
fn aggregate_notes(
    current: AppVersion,
    releases: &[GithubRelease],
    version_of: impl Fn(&GithubRelease) -> AppVersion,
) -> String {
    let new_line = if cfg!(windows) { "\r\n" } else { "\n" };
    let mut notes = String::new();
    for release in releases {
        if version_of(release) <= current {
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
    /// Rust channel: only releases with a tag of [`RUST_TAG_PREFIX`], the version from the tag, zipped setups.
    rust_channel: bool,
    transport: T,
}

impl<T: UpdateTransport> GithubUpdater<T> {
    /// An updater for `Midnight-Vortex/Trebuchet` and the asset type of this platform.
    pub fn new(transport: T) -> Self {
        Self {
            owner: DEFAULT_UPDATE_OWNER.to_owned(),
            repo: DEFAULT_UPDATE_REPO.to_owned(),
            content_type: default_content_type().to_owned(),
            rust_channel: false,
            transport,
        }
    }

    /// The updater of the Rust version: the releases tagged `rust-v<version>` of `Midnight-Vortex/Trebuchet`, whose
    /// setup is a ZIP file with the installer (see [`RUST_SETUP_CONTENT_TYPES`]).
    pub fn rust_channel(transport: T) -> Self {
        Self { rust_channel: true, ..Self::new(transport) }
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
        if self.rust_channel {
            return Ok(find_rust_update(&releases, current));
        }
        Ok(find_update(&releases, current, &self.content_type))
    }

    /// `DownloadUpdate`: downloads the installer and reports the bytes received so far. Returns the path of the
    /// installer; a broken download leaves no file behind.
    ///
    /// The download must have the size the release lists ([`UpdateInfo::size`]), else it is refused (C# did not
    /// check). A plain installer goes into `temp_dir`, replacing a file of the same name, as in C#. A zipped setup
    /// (the Rust channel) goes into a new folder of its own in `temp_dir`, where its `Trebuchet*Setup*.exe` is
    /// unpacked; nothing an older run or another program left in `temp_dir` is opened or started.
    pub async fn download_update(
        &self,
        update: &UpdateInfo,
        temp_dir: &Path,
        progress: &mut (dyn FnMut(u64) + Send),
    ) -> Result<PathBuf, UpdateError> {
        let name = installer_file_name(&update.url)?;
        let zipped = Path::new(&name).extension().is_some_and(|x| x.eq_ignore_ascii_case("zip"));
        // Removed again (with everything in it) when the download or the unpacking fails.
        let run_dir = if zipped {
            Some(tempfile::Builder::new().prefix("Trebuchet-Update-").tempdir_in(temp_dir)?)
        } else {
            None
        };
        let path = run_dir.as_ref().map_or(temp_dir, |dir| dir.path()).join(&name);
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
        let mut result = downloaded.and_then(|()| file.flush().map_err(UpdateError::from));
        if result.is_ok() && received != update.size {
            result = Err(UpdateError::SizeMismatch { expected: update.size, received });
        }
        drop(file);
        if let Err(error) = result {
            let _ = fs::remove_file(&path);
            return Err(error);
        }
        let Some(run_dir) = run_dir else { return Ok(path) };
        let installer = extract_installer(&path, run_dir.path())?;
        let _ = fs::remove_file(&path);
        // The installer runs from there, so the folder stays.
        let _ = run_dir.keep();
        Ok(installer)
    }
}

#[cfg(test)]
mod rust_channel_tests {
    use super::*;

    fn release(tag: &str, name: &str, content_type: &str) -> GithubRelease {
        GithubRelease {
            tag_name: tag.into(),
            name: name.into(),
            body: format!("notes of {tag}"),
            draft: false,
            prerelease: true,
            published_at: None,
            assets: vec![GithubAsset {
                name: "Trebuchet-Setup".into(),
                content_type: content_type.into(),
                browser_download_url: format!("https://example.invalid/{tag}/setup"),
                size: 10,
            }],
        }
    }

    #[test]
    fn the_rust_channel_reads_its_own_tags_and_the_csharp_updater_ignores_them() {
        let releases = vec![
            release("rust-v0.10.1", "Trebuchet in Rust (Vorschau)", "application/x-zip-compressed"),
            release("v0.9.40", "Trebuchet v0.9.40", WINDOWS_MIME_TYPE),
            release("rust-v0.10.0", "Trebuchet in Rust (Vorschau)", "application/zip"),
        ];
        let update = find_rust_update(&releases, AppVersion::parse("0.10.0")).unwrap();
        assert_eq!(update.version, AppVersion::parse("0.10.1"));
        assert!(update.url.contains("rust-v0.10.1"));
        assert!(update.body.contains("notes of rust-v0.10.1") && !update.body.contains("v0.9.40"));
        assert!(find_rust_update(&releases, AppVersion::parse("0.10.1")).is_none());

        // What the C# updater does: the first release with a Windows installer, compared by its title.
        let csharp = find_update(&releases, AppVersion::parse("0.9.39"), WINDOWS_MIME_TYPE).unwrap();
        assert_eq!(csharp.version, AppVersion::parse("0.9.40"));
    }

    #[test]
    fn drafts_and_test_builds_are_skipped_but_preview_prereleases_offered() {
        let zip = "application/zip";
        let draft = GithubRelease { draft: true, ..release("rust-v0.12.0", "Trebuchet in Rust", zip) };
        let releases = vec![
            draft,
            release("rust-v0.11.0-rc1", "Trebuchet in Rust", zip),
            release("rust-v0.11.0-beta", "Trebuchet in Rust", zip),
            release("rust-v0.11.0.", "Trebuchet in Rust", zip),
            release("rust-v0.10.2", "Trebuchet in Rust", zip),
            release("rust-v0.10.1", "Trebuchet in Rust", zip),
        ];
        let update = find_rust_update(&releases, AppVersion::parse("0.10.1")).unwrap();
        assert_eq!(update.version, AppVersion::parse("0.10.2"), "a pre-release without a suffix is offered");
        assert!(update.url.contains("rust-v0.10.2/"));
        assert!(!update.body.contains("rc1") && !update.body.contains("beta") && !update.body.contains("v0.12.0"));
        assert!(find_rust_update(&releases, AppVersion::parse("0.10.2")).is_none());
        let only_test_builds = &releases[..4];
        assert!(find_rust_update(only_test_builds, AppVersion::parse("0.1")).is_none());

        let json = r#"[{"tag_name":"rust-v1.0","draft":true,"prerelease":null},{"tag_name":"rust-v0.9"}]"#;
        let parsed = parse_releases(json).unwrap();
        assert!(parsed[0].draft && !parsed[0].prerelease && !parsed[1].draft);
    }

    #[test]
    fn rust_notes_take_the_version_from_the_tag_not_the_title() {
        let zip = "application/zip";
        let releases = vec![
            release("rust-v0.10.2", "Trebuchet in Rust 0.9 preview", zip),
            release("rust-v0.10.1", "Trebuchet in Rust 1.5", zip),
            release("rust-v0.10.0", "Trebuchet in Rust 2.0", zip),
        ];
        let update = find_rust_update(&releases, AppVersion::parse("0.10.0")).unwrap();
        assert_eq!(update.version, AppVersion::parse("0.10.2"));
        assert_eq!(update.name, "Trebuchet in Rust 0.9 preview rust-v0.10.2");
        assert!(update.body.contains("# Trebuchet in Rust 0.9 preview rust-v0.10.2"));
        assert!(update.body.contains("notes of rust-v0.10.2") && update.body.contains("notes of rust-v0.10.1"));
        assert!(!update.body.contains("notes of rust-v0.10.0"), "{}", update.body);
    }

    #[test]
    fn only_a_trebuchet_setup_is_taken_from_the_archive() {
        for name in ["Trebuchet-Rust-Setup.exe", "trebuchetsetup.EXE", "TREBUCHET 0.10 SETUP x64.exe"] {
            assert!(is_setup_file_name(name), "{name}");
        }
        for name in ["Setup.exe", "Trebuchet.exe", "Trebuchet-Rust-Setup.exe.txt", "other.exe", "Setup-Trebuchet.exe"] {
            assert!(!is_setup_file_name(name), "{name}");
        }
    }
}
