//! Self-update from GitHub releases (port of `tot-lib/GithubUpdater.cs`, `AppVersion.cs`, `IUpdater.cs` and
//! `Operations.OnBoardingCheckForUpdate`).
//!
//! At the start (Windows only) the releases of the repository are fetched with the `User-Agent`
//! `TotTrebuchet/<version>` and a 10 s timeout. The first release with an asset of content type
//! `application/x-msdownload` is the candidate; its version comes from the release name. If it is newer, the GUI
//! shows the release notes of every newer release; on accept the installer is downloaded into `%TEMP%` with
//! progress and started, and Trebuchet exits. Failures are logged and ignored.
//!
//! The Rust version reads only its own releases (`rust-v<version>` tags, no drafts, no test builds such as
//! `rust-v0.11.0-rc1`; see [`find_rust_update`]). Its setup is a ZIP file: it is downloaded into a new folder of its
//! own in `%TEMP%`, must have the size the release lists, and only its `Trebuchet*Setup*.exe` is unpacked and started.

pub mod github;
pub mod transport;
pub mod version;

pub use github::{
    CHECK_TIMEOUT, DEFAULT_UPDATE_OWNER, DEFAULT_UPDATE_REPO, DOWNLOAD_TIMEOUT, GithubAsset, GithubRelease,
    GithubUpdater, RUST_SETUP_CONTENT_TYPES, RUST_TAG_PREFIX, UPSTREAM_UPDATE_OWNER, UpdateInfo, WINDOWS_MIME_TYPE,
    aggregate_release_notes, default_content_type, find_rust_update, find_update, installer_file_name, parse_releases,
    releases_url, user_agent,
};
pub use transport::{ReqwestTransport, UpdateError, UpdateTransport};
pub use version::AppVersion;

use std::io;
use std::path::Path;

/// Context of the update lines (`ILogger<Operations>`).
pub const OPERATIONS_LOG_TARGET: &str = "Trebuchet.Services.Operations";

/// The first half of `OnBoardingCheckForUpdate` without the platform check: logs "Checking for updates", returns
/// the update when there is one ("Update found" with the property `UpdateName`). A failure is logged ("Could not
/// check for update") and counts as no update.
pub async fn check_for_update<T: UpdateTransport>(
    updater: &GithubUpdater<T>,
    current: AppVersion,
) -> Option<UpdateInfo> {
    tracing::info!(target: OPERATIONS_LOG_TARGET, "Checking for updates");
    match updater.check_for_updates(current).await {
        Ok(Some(update)) => {
            tracing::info!(target: OPERATIONS_LOG_TARGET, UpdateName = update.name.as_str(), "Update found");
            Some(update)
        }
        Ok(None) => None,
        Err(error) => {
            tracing::error!(target: OPERATIONS_LOG_TARGET, exception = error.to_string(), "Could not check for update");
            None
        }
    }
}

/// The check at the start: only on Windows, as in C# (the installer is a Windows program).
pub async fn check_for_update_on_start<T: UpdateTransport>(
    updater: &GithubUpdater<T>,
    current: AppVersion,
) -> Option<UpdateInfo> {
    if !cfg!(windows) {
        return None;
    }
    check_for_update(updater, current).await
}

/// The second half of `OnBoardingCheckForUpdate` after the user accepted: logs "Updating", downloads the installer
/// into `temp_dir` with progress (bytes so far) and starts it. True when the installer runs (the caller exits now);
/// false when it failed ("Update failed" in the log, Trebuchet goes on without the update).
pub async fn download_and_start_installer<T: UpdateTransport>(
    updater: &GithubUpdater<T>,
    update: &UpdateInfo,
    temp_dir: &Path,
    progress: &mut (dyn FnMut(u64) + Send),
) -> bool {
    tracing::info!(target: OPERATIONS_LOG_TARGET, "Updating");
    let started = match updater.download_update(update, temp_dir, progress).await {
        Ok(installer) => start_installer(&installer).map_err(UpdateError::from),
        Err(error) => Err(error),
    };
    match started {
        Ok(()) => true,
        Err(error) => {
            tracing::error!(target: OPERATIONS_LOG_TARGET, exception = error.to_string(), "Update failed");
            false
        }
    }
}

/// Starts the downloaded installer without a shell (`UseShellExecute = false`, no arguments). It is the file
/// [`GithubUpdater::download_update`] returned: checked for its size and, from a ZIP setup, only a
/// `Trebuchet*Setup*.exe` unpacked into a new folder.
pub fn start_installer(installer: &Path) -> io::Result<()> {
    std::process::Command::new(installer).spawn().map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use std::time::Duration;

    /// Releases in the shape of `GET /repos/{owner}/{repo}/releases` (newest first, trimmed to the used fields plus
    /// a few others the API sends).
    const RELEASES: &str = r#"[
      {
        "url": "https://api.github.com/repos/Midnight-Vortex/Trebuchet/releases/3",
        "tag_name": "v0.9.41",
        "name": "v0.9.41",
        "draft": false,
        "prerelease": false,
        "published_at": "2026-11-28T10:00:00Z",
        "body": "Fixes for the bot",
        "assets": [
          {"name": "Trebuchet-0.9.41.zip", "content_type": "application/zip", "size": 10,
           "browser_download_url": "https://github.com/Midnight-Vortex/Trebuchet/releases/download/v0.9.41/Trebuchet-0.9.41.zip"}
        ]
      },
      {
        "tag_name": "v0.9.40",
        "name": "v0.9.40",
        "published_at": "2026-11-20T09:30:00Z",
        "body": "Faster mod updates",
        "assets": [
          {"name": "Trebuchet-Setup-0.9.40.exe", "content_type": "application/x-msdownload", "size": 5,
           "browser_download_url": "https://github.com/Midnight-Vortex/Trebuchet/releases/download/v0.9.40/Trebuchet-Setup-0.9.40.exe"},
          {"name": "checksums.txt", "content_type": "text/plain", "size": 64,
           "browser_download_url": "https://github.com/Midnight-Vortex/Trebuchet/releases/download/v0.9.40/checksums.txt"}
        ]
      },
      {
        "tag_name": "v0.9.39",
        "name": "v0.9.39",
        "published_at": "2026-11-01T08:00:00Z",
        "body": "Older",
        "assets": [
          {"name": "Trebuchet-Setup-0.9.39.exe", "content_type": "application/x-msdownload", "size": 4,
           "browser_download_url": "https://github.com/Midnight-Vortex/Trebuchet/releases/download/v0.9.39/Trebuchet-Setup-0.9.39.exe"}
        ]
      }
    ]"#;

    #[derive(Default)]
    struct FakeTransport {
        answer: Option<String>,
        body: Vec<u8>,
        fail_download: bool,
        requests: Mutex<Vec<(String, String, Duration)>>,
    }

    impl UpdateTransport for FakeTransport {
        async fn get_text(&self, url: &str, user_agent: &str, timeout: Duration) -> Result<String, UpdateError> {
            self.requests.lock().unwrap().push((url.to_owned(), user_agent.to_owned(), timeout));
            self.answer.clone().ok_or(UpdateError::Status(403))
        }

        async fn download(
            &self,
            _url: &str,
            _timeout: Duration,
            sink: &mut (dyn FnMut(&[u8]) -> io::Result<()> + Send),
        ) -> Result<(), UpdateError> {
            for chunk in self.body.chunks(2) {
                sink(chunk)?;
            }
            if self.fail_download { Err(UpdateError::Timeout) } else { Ok(()) }
        }
    }

    fn updater(transport: FakeTransport) -> GithubUpdater<FakeTransport> {
        GithubUpdater::new(transport).with_content_type(WINDOWS_MIME_TYPE)
    }

    #[test]
    fn the_first_release_with_an_installer_is_the_candidate() {
        let releases = parse_releases(RELEASES).unwrap();
        let current = AppVersion::from_package_version("0.9.39");
        let update = find_update(&releases, current, WINDOWS_MIME_TYPE).unwrap();
        // v0.9.41 has no installer: v0.9.40 is offered, with the notes of both newer releases.
        assert_eq!(update.name, "v0.9.40");
        assert_eq!(update.version, AppVersion::new(0, 9, 40, -1));
        assert_eq!(update.size, 5);
        assert!(update.url.ends_with("/v0.9.40/Trebuchet-Setup-0.9.40.exe"));
        assert_eq!(update.date.unwrap().to_rfc3339(), "2026-11-20T09:30:00+00:00");
        let nl = if cfg!(windows) { "\r\n" } else { "\n" };
        assert_eq!(
            update.body,
            format!("# v0.9.41{nl}Fixes for the bot{nl}{nl}{nl}# v0.9.40{nl}Faster mod updates{nl}{nl}{nl}")
        );
        assert!(find_update(&releases, AppVersion::new(0, 9, 40, 0), WINDOWS_MIME_TYPE).is_none());
        assert!(find_update(&releases, current, "application/octet-stream").is_none());
        assert!(find_update(&[], current, WINDOWS_MIME_TYPE).is_none());
    }

    #[test]
    fn notes_stop_at_the_first_release_that_is_not_newer() {
        let releases = parse_releases(
            r#"[{"name":"v2.0","body":"two"},{"name":"draft without version","body":"x"},{"name":"v1.5","body":"one"}]"#,
        )
        .unwrap();
        let notes = aggregate_release_notes(AppVersion::new(1, 0, 0, 0), &releases);
        assert!(notes.starts_with("# v2.0") && !notes.contains("v1.5"));
        assert_eq!(parse_releases("null").unwrap(), vec![]);
        let nulls = parse_releases(r#"[{"name":null,"body":null,"published_at":null,"assets":[]}]"#).unwrap();
        assert_eq!(nulls[0].name, "");
        assert!(parse_releases(r#"{"message":"API rate limit exceeded"}"#).is_err());
    }

    #[test]
    fn installer_names_come_from_the_url() {
        assert_eq!(
            installer_file_name("https://github.com/o/r/releases/download/v1/Trebuchet-Setup.exe?x=1").unwrap(),
            "Trebuchet-Setup.exe"
        );
        assert!(installer_file_name("https://github.com/").is_err());
        assert!(installer_file_name("not a url").is_err());
        assert_eq!(
            releases_url("Midnight-Vortex", "Trebuchet"),
            "https://api.github.com/repos/Midnight-Vortex/Trebuchet/releases"
        );
        assert_eq!(user_agent(AppVersion::new(0, 9, 39, 0)), "TotTrebuchet/0.9.39.0");
    }

    #[tokio::test]
    async fn the_check_asks_the_fork_with_the_user_agent() {
        let transport = FakeTransport { answer: Some(RELEASES.to_owned()), ..Default::default() };
        let updater = updater(transport);
        let update = check_for_update(&updater, AppVersion::new(0, 9, 39, 0)).await.unwrap();
        assert_eq!(update.name, "v0.9.40");
        let requests = updater.transport_requests();
        assert_eq!(
            requests,
            [(
                "https://api.github.com/repos/Midnight-Vortex/Trebuchet/releases".to_owned(),
                "TotTrebuchet/0.9.39.0".to_owned(),
                Duration::from_secs(10)
            )]
        );
        let upstream = GithubUpdater::new(FakeTransport::default()).with_repository(UPSTREAM_UPDATE_OWNER, "Trebuchet");
        assert_eq!(upstream.releases_url(), "https://api.github.com/repos/Totchinuko/Trebuchet/releases");
    }

    #[tokio::test]
    async fn failures_are_ignored() {
        let failing = updater(FakeTransport::default());
        assert!(check_for_update(&failing, AppVersion::new(0, 9, 39, 0)).await.is_none());
        let garbage = updater(FakeTransport { answer: Some("<html>".into()), ..Default::default() });
        assert!(check_for_update(&garbage, AppVersion::new(0, 9, 39, 0)).await.is_none());
        if !cfg!(windows) {
            let available = updater(FakeTransport { answer: Some(RELEASES.into()), ..Default::default() });
            assert!(check_for_update_on_start(&available, AppVersion::new(0, 9, 39, 0)).await.is_none());
        }
    }

    #[tokio::test]
    async fn the_installer_is_downloaded_with_progress() {
        let dir = tempfile::tempdir().unwrap();
        let transport = FakeTransport { body: b"MZ12345".to_vec(), ..Default::default() };
        let updater = updater(transport);
        let update = UpdateInfo {
            name: "v0.9.40".into(),
            version: AppVersion::parse("v0.9.40"),
            body: String::new(),
            date: None,
            url: "https://github.com/o/r/releases/download/v0.9.40/Trebuchet-Setup-0.9.40.exe".into(),
            size: 7,
        };
        std::fs::write(dir.path().join("Trebuchet-Setup-0.9.40.exe"), "old download").unwrap();
        let mut reports = Vec::new();
        let path = updater.download_update(&update, dir.path(), &mut |bytes| reports.push(bytes)).await.unwrap();
        assert_eq!(path, dir.path().join("Trebuchet-Setup-0.9.40.exe"));
        assert_eq!(std::fs::read(&path).unwrap(), b"MZ12345");
        assert_eq!(reports, [2, 4, 6, 7]);

        let broken = self::updater(FakeTransport { body: b"MZ".to_vec(), fail_download: true, ..Default::default() });
        assert!(broken.download_update(&update, dir.path(), &mut |_| {}).await.is_err());
        assert!(!path.exists(), "a broken download leaves no file");
        assert!(!download_and_start_installer(&broken, &update, dir.path(), &mut |_| {}).await);
    }

    fn update_from(url: &str, size: u64) -> UpdateInfo {
        UpdateInfo {
            name: "Trebuchet in Rust (Vorschau) rust-v0.10.1".into(),
            version: AppVersion::parse("0.10.1"),
            body: String::new(),
            date: None,
            url: url.into(),
            size,
        }
    }

    fn zip_with(files: &[(&str, &[u8])]) -> Vec<u8> {
        use std::io::Write;
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for (name, content) in files {
            zip.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
            zip.write_all(content).unwrap();
        }
        zip.finish().unwrap().into_inner()
    }

    fn names_in(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> =
            std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        names
    }

    #[tokio::test]
    async fn a_download_of_another_size_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let url = "https://github.com/o/r/releases/download/v0.9.40/Trebuchet-Setup-0.9.40.exe";
        let updater = updater(FakeTransport { body: b"MZ12345".to_vec(), ..Default::default() });
        for size in [8, 6, 0] {
            let result = updater.download_update(&update_from(url, size), dir.path(), &mut |_| {}).await;
            assert!(
                matches!(result, Err(UpdateError::SizeMismatch { expected, received: 7 }) if expected == size),
                "{result:?}"
            );
            assert!(names_in(dir.path()).is_empty(), "nothing is left behind");
        }
        let zipped = zip_with(&[("Trebuchet-Rust-Setup.exe", b"MZ")]);
        let size = zipped.len() as u64 + 1;
        let updater = self::updater(FakeTransport { body: zipped, ..Default::default() });
        let url = "https://github.com/o/r/releases/download/rust-v0.10.1/Trebuchet-Rust-Setup.zip";
        assert!(updater.download_update(&update_from(url, size), dir.path(), &mut |_| {}).await.is_err());
        assert!(names_in(dir.path()).is_empty(), "the folder of the download is removed");
    }

    #[tokio::test]
    async fn the_zipped_setup_is_unpacked_into_a_folder_of_its_own() {
        let dir = tempfile::tempdir().unwrap();
        // Left in the shared folder by someone else: neither used nor touched.
        std::fs::write(dir.path().join("Trebuchet-Rust-Setup.exe"), "planted").unwrap();
        std::fs::write(dir.path().join("Trebuchet-Rust-Setup.zip"), "planted").unwrap();
        let url = "https://github.com/o/r/releases/download/rust-v0.10.1/Trebuchet-Rust-Setup.zip";
        let zipped =
            zip_with(&[("readme.txt", b"x"), ("helper.exe", b"MZhelper"), ("Trebuchet-Rust-Setup.exe", b"MZsetup")]);
        let size = zipped.len() as u64;
        let updater = GithubUpdater::rust_channel(FakeTransport { body: zipped, ..Default::default() });
        let installer = updater.download_update(&update_from(url, size), dir.path(), &mut |_| {}).await.unwrap();
        assert_eq!(installer.file_name().unwrap(), "Trebuchet-Rust-Setup.exe");
        assert_eq!(std::fs::read(&installer).unwrap(), b"MZsetup");
        let run_dir = installer.parent().unwrap();
        assert_eq!(run_dir.parent(), Some(dir.path()));
        assert!(run_dir.file_name().unwrap().to_string_lossy().starts_with("Trebuchet-Update-"));
        assert_eq!(names_in(run_dir), ["Trebuchet-Rust-Setup.exe"], "only the setup, the archive is removed");
        assert_eq!(std::fs::read_to_string(dir.path().join("Trebuchet-Rust-Setup.exe")).unwrap(), "planted");
        assert_eq!(std::fs::read_to_string(dir.path().join("Trebuchet-Rust-Setup.zip")).unwrap(), "planted");

        // An archive without a Trebuchet setup: refused, and its folder is removed again.
        let other = zip_with(&[("Setup.exe", b"MZ"), ("Trebuchet.exe", b"MZ")]);
        let size = other.len() as u64;
        let updater = GithubUpdater::rust_channel(FakeTransport { body: other, ..Default::default() });
        let before = names_in(dir.path());
        assert!(updater.download_update(&update_from(url, size), dir.path(), &mut |_| {}).await.is_err());
        assert_eq!(names_in(dir.path()), before);
    }

    impl GithubUpdater<FakeTransport> {
        fn transport_requests(&self) -> Vec<(String, String, Duration)> {
            self.transport().requests.lock().unwrap().clone()
        }
    }
}
