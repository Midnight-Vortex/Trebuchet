//! Secondary backend: an external DepotDownloader executable (https://github.com/SteamRE/DepotDownloader).
//!
//! It is started once per job with an anonymous login, like the C# Trebuchet logs on:
//!
//! * workshop item: `-app <consumer app> -pubfile <id> -dir <item folder> -max-downloads <n>`
//! * app (server):  `-app <id> -branch <branch> -dir <install folder> [-validate] -max-downloads <n>`
//!
//! DepotDownloader keeps its own `.DepotDownloader/depot.config` inside `-dir`; the installed manifest is
//! read from there (or from its output) and recorded in the shared store by the caller.

use crate::backend::{
    AppInstall, AppRequest, BackendError, BackendKind, ContentBackend, JobContext, ProgressEvent, UgcInstall,
    WorkshopItem,
};
use crate::depot_config::{CONFIG_DIR, DEPOT_CONFIG, DepotConfigStore};
use async_trait::async_trait;
use std::collections::VecDeque;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tracing::debug;

const KIND: BackendKind = BackendKind::DepotDownloader;
const EXE_NAMES: [&str; 2] = ["DepotDownloader.exe", "DepotDownloader"];

pub struct DepotDownloaderBackend {
    configured: Option<PathBuf>,
}

impl DepotDownloaderBackend {
    /// `path`: the executable; `None` looks next to Trebuchet and in `PATH`.
    pub fn new(path: Option<PathBuf>) -> Self {
        Self { configured: path }
    }

    pub fn locate(&self) -> Result<PathBuf, BackendError> {
        if let Some(path) = &self.configured {
            return if path.is_file() {
                Ok(path.clone())
            } else {
                Err(BackendError::unavailable(KIND, format!("{} does not exist", path.display())))
            };
        }
        let beside = std::env::current_exe().ok().and_then(|exe| exe.parent().map(Path::to_path_buf));
        let path_dirs =
            std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect::<Vec<_>>()).unwrap_or_default();
        beside
            .into_iter()
            .chain(path_dirs)
            .flat_map(|dir| EXE_NAMES.iter().map(move |name| dir.join(name)))
            .find(|candidate| candidate.is_file())
            .ok_or_else(|| {
                BackendError::unavailable(KIND, "DepotDownloader was not found (set its path in the settings)")
            })
    }

    async fn run(&self, args: Vec<OsString>, ctx: &JobContext, label: &str) -> Result<Output, BackendError> {
        let exe = self.locate()?;
        debug!("{} {:?}", exe.display(), args);
        let mut child = Command::new(&exe)
            .args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| BackendError::unavailable(KIND, format!("cannot start {}: {e}", exe.display())))?;

        ctx.report(ProgressEvent::Started { label: label.to_string(), total_bytes: 0 });
        // Raw lines: a file name or message that is not UTF-8 (the console code page) must not end the download.
        let mut stdout = BufReader::new(child.stdout.take().expect("piped"));
        let mut stderr = BufReader::new(child.stderr.take().expect("piped"));
        let (mut out_line, mut err_line) = (Vec::new(), Vec::new());
        let mut output = Output::default();
        let (mut out_open, mut err_open) = (true, true);

        // `read_until` keeps what it read in the buffer when the other branch wins, so no byte is lost.
        while out_open || err_open {
            tokio::select! {
                _ = ctx.cancel.cancelled() => {
                    let _ = child.kill().await;
                    return Err(BackendError::Cancelled);
                }
                read = stdout.read_until(b'\n', &mut out_line), if out_open => {
                    out_open = output.take_raw_line(read?, &mut out_line, ctx);
                }
                read = stderr.read_until(b'\n', &mut err_line), if err_open => {
                    err_open = output.take_raw_line(read?, &mut err_line, ctx);
                }
            }
        }
        let status = tokio::select! {
            _ = ctx.cancel.cancelled() => {
                let _ = child.kill().await;
                return Err(BackendError::Cancelled);
            }
            status = child.wait() => status?,
        };
        if !status.success() {
            return Err(BackendError::failed(
                KIND,
                format!("exit {status}: {}", output.tail.iter().cloned().collect::<Vec<_>>().join(" | ")),
            ));
        }
        ctx.report(ProgressEvent::Finished { label: label.to_string() });
        Ok(output)
    }
}

#[derive(Default)]
struct Output {
    /// "Manifest 1234 (date)" lines in the order they appeared.
    manifests: Vec<u64>,
    /// Last lines, for the error message.
    tail: VecDeque<String>,
}

impl Output {
    /// A line read with `read_until` (`read` bytes in this call); decoded lossily. `false` at the end of the stream.
    fn take_raw_line(&mut self, read: usize, line: &mut Vec<u8>, ctx: &JobContext) -> bool {
        if !line.is_empty() {
            self.take_line(String::from_utf8_lossy(line).into_owned(), ctx);
            line.clear();
        }
        read != 0
    }

    fn take_line(&mut self, line: String, ctx: &JobContext) {
        let trimmed = line.trim();
        if let Some(pct) = parse_percent(trimmed) {
            ctx.report(ProgressEvent::Percent(pct));
        } else if !trimmed.is_empty() {
            ctx.report(ProgressEvent::Message(trimmed.to_string()));
        }
        if let Some(id) = parse_manifest(trimmed) {
            self.manifests.push(id);
        }
        if self.tail.len() == 5 {
            self.tail.pop_front();
        }
        self.tail.push_back(trimmed.to_string());
    }
}

/// DepotDownloader prints `" 12.34% path\to\file"` for every file.
fn parse_percent(line: &str) -> Option<f32> {
    let (pct, _) = line.split_once('%')?;
    pct.trim().parse::<f32>().ok().filter(|p| (0.0..=100.0).contains(p))
}

/// DepotDownloader prints `"Manifest 7019387367226640880 (14.11.2026 10:00:00)"` for each depot.
fn parse_manifest(line: &str) -> Option<u64> {
    line.strip_prefix("Manifest ")?.split_whitespace().next()?.parse().ok()
}

fn manifests_in(dir: &Path) -> std::collections::HashMap<u32, u64> {
    DepotConfigStore::load(dir.join(CONFIG_DIR).join(DEPOT_CONFIG)).installed_manifest_ids
}

#[async_trait]
impl ContentBackend for DepotDownloaderBackend {
    fn kind(&self) -> BackendKind {
        KIND
    }

    async fn download_workshop_item(
        &self,
        item: &WorkshopItem,
        dir: &Path,
        ctx: &JobContext,
    ) -> Result<UgcInstall, BackendError> {
        let args: Vec<OsString> = vec![
            "-app".into(),
            item.consumer_app_id.to_string().into(),
            "-pubfile".into(),
            item.published_file_id.to_string().into(),
            "-dir".into(),
            dir.as_os_str().to_owned(),
            "-max-downloads".into(),
            ctx.max_downloads.max(1).to_string().into(),
        ];
        let output = self.run(args, ctx, &format!("workshop item {}", item.published_file_id)).await?;
        let manifest_id = output
            .manifests
            .last()
            .copied()
            .or_else(|| manifests_in(dir).get(&item.consumer_app_id).copied())
            .unwrap_or(item.manifest_id);
        Ok(UgcInstall {
            published_file_id: item.published_file_id,
            consumer_app_id: item.consumer_app_id,
            manifest_id,
            dir: dir.to_path_buf(),
        })
    }

    async fn download_app(&self, request: &AppRequest, ctx: &JobContext) -> Result<AppInstall, BackendError> {
        let mut args: Vec<OsString> = vec![
            "-app".into(),
            request.app_id.to_string().into(),
            "-branch".into(),
            request.branch.clone().into(),
            "-dir".into(),
            request.install_dir.as_os_str().to_owned(),
            "-max-downloads".into(),
            ctx.max_downloads.max(1).to_string().into(),
        ];
        if request.validate {
            args.push("-validate".into());
        }
        self.run(args, ctx, &format!("app {}", request.app_id)).await?;
        let mut depots: Vec<(u32, u64)> = manifests_in(&request.install_dir).into_iter().collect();
        depots.sort_unstable();
        Ok(AppInstall { build_id: None, depots })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_output_lines() {
        assert_eq!(parse_percent("12.34% ConanSandbox\\Mods\\Pippi.pak"), Some(12.34));
        assert_eq!(parse_percent("100.00% x"), Some(100.0));
        assert_eq!(parse_percent("Got depot key for 440900 result: OK"), None);
        assert_eq!(
            parse_manifest("Manifest 7019387367226640880 (11/14/2026 10:00:00 AM)"),
            Some(7_019_387_367_226_640_880)
        );
        assert_eq!(parse_manifest("Manifest for depot 1 is missing"), None);
    }

    /// A line that is not UTF-8 is decoded lossily; the lines after it still count.
    #[cfg(unix)]
    #[tokio::test]
    async fn output_that_is_not_utf8_does_not_end_the_download() {
        let backend = DepotDownloaderBackend::new(Some(PathBuf::from("/bin/sh")));
        let script =
            r"printf ' 50.00%% Mods\\\377\376.pak\nManifest 42 (date)\n'; printf 'caf\351\n' >&2; printf 'last'";
        let events = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut ctx = JobContext::new(tokio_util::sync::CancellationToken::new());
        let sink = events.clone();
        ctx.progress = Some(std::sync::Arc::new(move |event| sink.lock().unwrap().push(event)));
        let output = backend.run(vec!["-c".into(), script.into()], &ctx, "test").await.unwrap();
        assert_eq!(output.manifests, vec![42]);
        assert!(output.tail.iter().any(|line| line == "last"), "a last line without newline: {:?}", output.tail);
        assert!(output.tail.iter().any(|line| line == "caf\u{fffd}"), "{:?}", output.tail);
        let events = events.lock().unwrap();
        assert!(events.iter().any(|e| matches!(e, ProgressEvent::Percent(p) if (*p - 50.0).abs() < 0.01)));
    }

    #[test]
    fn missing_configured_exe_is_unavailable() {
        let backend = DepotDownloaderBackend::new(Some(PathBuf::from("/does/not/exist/DepotDownloader.exe")));
        assert!(matches!(backend.locate(), Err(BackendError::Unavailable { .. })));
    }
}
