//! Details and install state of workshop mods (port of `Steam.RequestModDetails`, `GetPublishedModFiles`,
//! `GetUpdatedUGCFileIDs`, `CheckModsForUpdate`, `EnsureModsCompatibleWithEdition`, `EnrichEmptyTagsFromSteamKit`,
//! `GetLatestModChange`, and of `PublishedMod.cs`, `UGCFileStatus.cs`, `WorkshopChange.cs`).

use crate::cm::SteamCm;
use crate::depot_config::{DepotConfigStore, UgcStatus};
use crate::layout::WorkshopLayout;
use crate::webapi::{PublishedFile, SteamTag, SteamWebApi};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tracing::{debug, info, warn};
use trebuchet_core::GameEdition;
use trebuchet_core::constants::WORKSHOP_CLIENT_APPS;
use trebuchet_core::workshop::{is_mod_compatible, title_implies_enhanced};

/// How long details are kept (`Steam.GetCache`: older than 15 minutes clears the cache).
pub const CACHE_LIFETIME: Duration = Duration::from_secs(15 * 60);
/// Change notes read per mod (`GetChangeHistory(modId, 5)`).
pub const CHANGE_NOTES_COUNT: u32 = 5;

/// Install state of one workshop item (`UGCFileStatus`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct UgcFileStatus {
    pub published_id: u64,
    pub status: UgcStatus,
}

impl UgcFileStatus {
    /// `new UGCFileStatus(publishedId, status)`.
    pub fn new(published_id: u64, status: UgcStatus) -> Self {
        Self { published_id, status }
    }

    /// `UGCFileStatus.Default`: not installed.
    pub fn missing(published_id: u64) -> Self {
        Self::new(published_id, UgcStatus::Missing)
    }
}

/// A workshop mod as the GUI and the update checks see it (`PublishedMod`).
#[derive(Debug, Clone, PartialEq)]
pub struct PublishedMod {
    pub status: UgcFileStatus,
    pub title: String,
    /// The picture of the mod on the workshop (a link), empty when Steam sent none.
    pub preview_url: String,
    pub time_updated: u64,
    /// Steam sent the file of the mod (missing after a Steam error or when it left the workshop).
    pub has_workshop_file: bool,
    /// The version of the file (it changes with every upload of the author), 0 when Steam sent none.
    pub content_id: u64,
    pub published_file_id: u64,
    pub file_size: i64,
    pub creator_app_id: u32,
    pub consumer_app_id: u32,
    pub tags: Vec<String>,
}

impl PublishedMod {
    /// `new PublishedMod(published, status)`.
    pub fn new(file: &PublishedFile, status: UgcFileStatus) -> Self {
        let content = file.manifest_id();
        Self {
            status,
            title: file.title.clone(),
            preview_url: file.preview_url.clone(),
            time_updated: file.time_updated,
            has_workshop_file: content.is_some(),
            content_id: content.unwrap_or(0),
            published_file_id: file.published_file_id,
            file_size: file.file_size,
            creator_app_id: file.creator_app_id,
            consumer_app_id: file.consumer_app_id,
            tags: file.tag_names(),
        }
    }
}

/// The latest change note of a mod (`WorkshopChange`): what its author wrote for an update, in Steam's BBCode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkshopChange {
    pub at_utc: SystemTime,
    pub notes: String,
}

/// Mods that are wrong for the edition (`EnsureModsCompatibleWithEdition` throws this message).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("These workshop mods are not compatible with {}: {}", .edition.display_name(), .titles.join(", "))]
pub struct IncompatibleMods {
    pub edition: GameEdition,
    pub titles: Vec<String>,
}

/// Status of each pair (published file, current manifest) against the store (`Steam.GetUpdatedUGCFileIDs`).
pub fn ugc_statuses(store: &DepotConfigStore, pairs: impl IntoIterator<Item = (u64, u64)>) -> Vec<UgcFileStatus> {
    pairs.into_iter().map(|(id, manifest)| UgcFileStatus::new(id, store.ugc_status(id, manifest))).collect()
}

/// `(id, manifest)` of the files that have a manifest (`Tools.GetManifestKeyValuePairs`).
pub fn manifest_pairs(files: &[PublishedFile]) -> Vec<(u64, u64)> {
    files.iter().filter_map(|f| f.manifest_id().map(|m| (f.published_file_id, m))).collect()
}

/// Mods with their install state (`Steam.GetPublishedModFiles`): a file without manifest counts as missing.
pub fn published_mods(store: &DepotConfigStore, files: &[PublishedFile]) -> Vec<PublishedMod> {
    let statuses: HashMap<u64, UgcFileStatus> =
        ugc_statuses(store, manifest_pairs(files)).into_iter().map(|s| (s.published_id, s)).collect();
    files
        .iter()
        .map(|f| {
            let status = statuses.get(&f.published_file_id).copied();
            PublishedMod::new(f, status.unwrap_or_else(|| UgcFileStatus::missing(f.published_file_id)))
        })
        .collect()
}

/// Status of mods for an update check (`Steam.CheckModsForUpdate`): the state in the store, and missing when the
/// file of the mod cannot be found in the workshop folder although the store lists it.
pub fn check_mods_for_update(layout: &WorkshopLayout, mods: &[(u64, u64)]) -> Vec<UgcFileStatus> {
    let store = layout.load_store();
    ugc_statuses(&store, mods.iter().copied())
        .into_iter()
        .map(|s| {
            if s.status != UgcStatus::Missing && layout.resolve_mod_file(s.published_id).is_none() {
                UgcFileStatus::missing(s.published_id)
            } else {
                s
            }
        })
        .collect()
}

/// The newest of some change notes by their time (`OrderByDescending(timestamp).FirstOrDefault()`).
pub fn latest_change(changes: &[crate::cm::ChangeLog]) -> Option<WorkshopChange> {
    let mut latest: Option<&crate::cm::ChangeLog> = None;
    for change in changes {
        if latest.is_none_or(|l| change.timestamp.unwrap_or(0) > l.timestamp.unwrap_or(0)) {
            latest = Some(change);
        }
    }
    latest.map(|c| WorkshopChange {
        at_utc: UNIX_EPOCH + Duration::from_secs(u64::from(c.timestamp.unwrap_or(0))),
        notes: c.change_description.clone().unwrap_or_default(),
    })
}

/// Source of the current time, replaceable in tests.
pub type Clock = Arc<dyn Fn() -> Instant + Send + Sync>;

#[derive(Default)]
struct Cache {
    files: HashMap<u64, PublishedFile>,
    last_clear: Option<Instant>,
}

/// Workshop details with the 15 minute cache of the C# version, the tag enrichment over the Steam connection and
/// the change notes.
pub struct ModDetails {
    web: SteamWebApi,
    cm: Arc<dyn SteamCm>,
    layout: WorkshopLayout,
    cache: Mutex<Cache>,
    clock: Clock,
    change_notes_failure_logged: AtomicBool,
}

impl std::fmt::Debug for ModDetails {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ModDetails").field("layout", &self.layout).finish_non_exhaustive()
    }
}

fn has_tags(file: &PublishedFile) -> bool {
    file.tags.iter().any(|t| !t.tag.trim().is_empty())
}

impl ModDetails {
    /// Details from `web`, tags and change notes over `cm`, install state from the store of `layout`.
    pub fn new(web: SteamWebApi, cm: Arc<dyn SteamCm>, layout: WorkshopLayout) -> Self {
        Self::with_clock(web, cm, layout, Arc::new(Instant::now))
    }

    /// Like [`ModDetails::new`] with another clock for the cache lifetime (tests).
    pub fn with_clock(web: SteamWebApi, cm: Arc<dyn SteamCm>, layout: WorkshopLayout, clock: Clock) -> Self {
        Self {
            web,
            cm,
            layout,
            cache: Mutex::new(Cache::default()),
            clock,
            change_notes_failure_logged: AtomicBool::new(false),
        }
    }

    /// The workshop folder whose `depot.config` gives the install state.
    pub fn layout(&self) -> &WorkshopLayout {
        &self.layout
    }

    fn cache(&self) -> std::sync::MutexGuard<'_, Cache> {
        self.cache.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Forgets every detail (`Steam.ClearModDetailsCache`).
    pub fn clear_cache(&self) {
        info!("Invalidating mod details cache");
        let now = (self.clock)();
        let mut cache = self.cache();
        cache.files.clear();
        cache.last_clear = Some(now);
    }

    /// Cached details of `ids` (`Steam.GetCache`); clears the cache first when it is older than 15 minutes.
    fn take_cached(&self, ids: &[u64], fresh: bool) -> HashMap<u64, PublishedFile> {
        let now = (self.clock)();
        let mut cache = self.cache();
        if cache.last_clear.is_none_or(|last| now.saturating_duration_since(last) > CACHE_LIFETIME) {
            cache.files.clear();
            cache.last_clear = Some(now);
        }
        if fresh {
            return HashMap::new();
        }
        ids.iter().filter_map(|id| cache.files.get(id).map(|f| (*id, f.clone()))).collect()
    }

    /// Details and install state of mods (`Steam.RequestModDetails`).
    ///
    /// `fresh` asks Steam even for cached mods (update checks must see a new version right away). An empty list
    /// means Steam gave no answer. The result follows the order of `ids`, each mod once.
    pub async fn request(&self, ids: &[u64], fresh: bool) -> Vec<PublishedMod> {
        let mut seen = HashSet::new();
        let ids: Vec<u64> = ids.iter().copied().filter(|id| seen.insert(*id)).collect();
        let mut found = self.take_cached(&ids, fresh);
        let pending: Vec<u64> = ids.iter().copied().filter(|id| !found.contains_key(id)).collect();
        if !pending.is_empty() {
            info!(mods = ?pending, "Seeking mod details");
            match self.web.get_published_file_details(&pending).await {
                Ok(response) => {
                    let mut cache = self.cache();
                    for file in response.publishedfiledetails {
                        cache.files.insert(file.published_file_id, file.clone());
                        found.insert(file.published_file_id, file);
                    }
                }
                Err(e) => warn!("Could not download mod infos: {e}"),
            }
        }

        let mut files: Vec<PublishedFile> = ids.iter().filter_map(|id| found.remove(id)).collect();
        self.enrich_empty_tags(&mut files).await;
        published_mods(&self.layout.load_store(), &files)
    }

    /// Fills the tags that the Web API left out through the Steam connection (`EnrichEmptyTagsFromSteamKit`):
    /// `PublishedFile.GetDetails` with tags, for the Live app first and then for the PTC app.
    async fn enrich_empty_tags(&self, files: &mut [PublishedFile]) {
        let mut seen = HashSet::new();
        let needing: Vec<u64> =
            files.iter().filter(|f| !has_tags(f)).map(|f| f.published_file_id).filter(|id| seen.insert(*id)).collect();
        if needing.is_empty() {
            return;
        }
        if !self.cm.is_connected()
            && let Err(e) = self.cm.connect().await
        {
            warn!("Cannot enrich workshop tags: not connected to Steam ({e})");
            return;
        }

        let mut failed = false;
        for app_id in WORKSHOP_CLIENT_APPS {
            let still_needing: Vec<u64> = {
                let cache = self.cache();
                needing.iter().copied().filter(|id| cache.files.get(id).is_some_and(|f| !has_tags(f))).collect()
            };
            if still_needing.is_empty() {
                break;
            }
            let details = match self.cm.published_file_details(app_id, &still_needing).await {
                Ok(details) => details,
                Err(e) => {
                    warn!("Could not enrich workshop tags from Steam session: {e}");
                    failed = true;
                    break;
                }
            };
            let mut cache = self.cache();
            for detail in details {
                let tags: Vec<SteamTag> = detail
                    .tags
                    .iter()
                    .filter_map(|t| t.tag.clone())
                    .filter(|t| !t.trim().is_empty())
                    .map(|tag| SteamTag { tag })
                    .collect();
                if tags.is_empty() {
                    continue;
                }
                let id = detail.publishedfileid.unwrap_or(0);
                if let Some(file) = cache.files.get_mut(&id) {
                    file.tags = tags;
                }
            }
        }

        // The C# version filled the cached objects, which are the ones it returns: copy the tags back.
        let cache = self.cache();
        for file in files.iter_mut().filter(|f| !has_tags(f)) {
            match cache.files.get(&file.published_file_id) {
                Some(cached) if has_tags(cached) => file.tags = cached.tags.clone(),
                _ if !failed => {
                    warn!("Workshop mod {} still has no tags after Steam enrichment", file.published_file_id)
                }
                _ => {}
            }
        }
    }

    /// Fails with the titles of the mods that are wrong for the edition (`Steam.EnsureModsCompatibleWithEdition`).
    /// Mods Steam knows nothing about pass, so does everything when Steam does not answer.
    pub async fn ensure_compatible(&self, edition: GameEdition, ids: &[u64]) -> Result<(), IncompatibleMods> {
        if ids.is_empty() {
            return Ok(());
        }
        let details = self.request(ids, false).await;
        for m in details.iter().filter(|m| m.tags.is_empty()) {
            warn!(
                "Workshop mod {} ({}) has no Steam tags; using title fallback for edition check (impliesEnhanced={})",
                m.title,
                m.published_file_id,
                title_implies_enhanced(Some(&m.title))
            );
        }
        let titles: Vec<String> = details
            .iter()
            .filter(|m| !is_mod_compatible(edition, &m.tags, m.consumer_app_id, Some(&m.title)))
            .map(|m| m.title.clone())
            .collect();
        if titles.is_empty() { Ok(()) } else { Err(IncompatibleMods { edition, titles }) }
    }

    /// The latest change note of a mod (`Steam.GetLatestModChange`), `None` when there is none or Steam cannot be
    /// asked: the note is a nicety, nothing waits for it.
    pub async fn latest_change(&self, mod_id: u64) -> Option<WorkshopChange> {
        if self.cm.connect().await.is_err() {
            return None;
        }
        match self.cm.change_history(mod_id, CHANGE_NOTES_COUNT).await {
            Ok(changes) => latest_change(&changes),
            Err(e) => {
                // Once: that the notes cannot be had is worth a line, one per mod is not.
                if !self.change_notes_failure_logged.swap(true, Ordering::Relaxed) {
                    info!("The change notes of the mods can not be read from Steam: {e}");
                }
                debug!("Could not read the change notes of mod {mod_id}: {e}");
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cm::fake::{FakeCm, details};
    use crate::webapi::{HttpResponse, HttpTransport};
    use async_trait::async_trait;
    use std::sync::atomic::AtomicUsize;

    /// Web API that answers from a list of files and counts the requested IDs.
    #[derive(Default)]
    struct FakeWeb {
        files: Mutex<Vec<PublishedFile>>,
        down: AtomicBool,
        requests: Mutex<Vec<Vec<u64>>>,
        calls: AtomicUsize,
    }

    #[async_trait]
    impl HttpTransport for FakeWeb {
        async fn post_form(
            &self,
            _url: &str,
            form: &[(String, String)],
            _timeout: Duration,
        ) -> Result<HttpResponse, String> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            if self.down.load(Ordering::SeqCst) {
                return Err("connection refused".into());
            }
            let ids: Vec<u64> = form.iter().skip(1).map(|(_, v)| v.parse().unwrap()).collect();
            self.requests.lock().unwrap().push(ids.clone());
            let files: Vec<serde_json::Value> = self
                .files
                .lock()
                .unwrap()
                .iter()
                .filter(|f| ids.contains(&f.published_file_id))
                .map(|f| serde_json::to_value(f).unwrap())
                .collect();
            let body = serde_json::json!({"response": {"result": 1, "resultcount": files.len(), "publishedfiledetails": files}});
            Ok(HttpResponse { status: 200, body: body.to_string().into_bytes() })
        }

        async fn get(&self, _: &str, _: &[(String, String)], _: Duration) -> Result<HttpResponse, String> {
            unreachable!()
        }
    }

    fn file(id: u64, title: &str, manifest: &str, tags: &[&str]) -> PublishedFile {
        PublishedFile {
            published_file_id: id,
            result: 1,
            title: title.into(),
            consumer_app_id: 440_900,
            creator_app_id: 440_900,
            hcontent_file: manifest.into(),
            tags: tags.iter().map(|t| SteamTag { tag: t.to_string() }).collect(),
            ..Default::default()
        }
    }

    struct Setup {
        web: Arc<FakeWeb>,
        cm: Arc<FakeCm>,
        now: Arc<Mutex<Instant>>,
        details: ModDetails,
        _dir: tempfile::TempDir,
    }

    fn setup(files: Vec<PublishedFile>) -> Setup {
        let dir = tempfile::tempdir().unwrap();
        let web = Arc::new(FakeWeb::default());
        *web.files.lock().unwrap() = files;
        let cm = Arc::new(FakeCm::online());
        let now = Arc::new(Mutex::new(Instant::now()));
        let clock_now = now.clone();
        let details = ModDetails::with_clock(
            SteamWebApi::new(web.clone()),
            cm.clone(),
            WorkshopLayout::new(dir.path()),
            Arc::new(move || *clock_now.lock().unwrap()),
        );
        Setup { web, cm, now, details, _dir: dir }
    }

    #[tokio::test]
    async fn first_fresh_request_populates_the_service_cache() {
        let s = setup(vec![file(1, "A", "11", &["legacy"])]);
        s.details.request(&[1], true).await;
        *s.now.lock().unwrap() += Duration::from_secs(60);
        s.details.request(&[1], false).await;
        assert_eq!(s.web.calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn cache_fifteen_minutes_and_fresh() {
        let s = setup(vec![file(1, "A", "11", &["legacy"]), file(2, "B", "", &["legacy"])]);
        let mods = s.details.request(&[2, 1, 2], false).await;
        assert_eq!(mods.iter().map(|m| m.published_file_id).collect::<Vec<_>>(), [2, 1]);
        assert_eq!(*s.web.requests.lock().unwrap(), [vec![2, 1]]);
        assert!(!mods[0].has_workshop_file);
        assert_eq!(mods[1].content_id, 11);
        assert_eq!(mods[1].status.status, UgcStatus::Missing);

        // Cached: no request.
        s.details.request(&[1, 2], false).await;
        assert_eq!(s.web.calls.load(Ordering::SeqCst), 1);
        // Fresh: asks Steam again.
        s.details.request(&[1], true).await;
        assert_eq!(s.web.calls.load(Ordering::SeqCst), 2);
        // 15 minutes are still fine, a moment later the cache is cleared.
        *s.now.lock().unwrap() += CACHE_LIFETIME;
        s.details.request(&[1], false).await;
        assert_eq!(s.web.calls.load(Ordering::SeqCst), 2);
        *s.now.lock().unwrap() += Duration::from_secs(1);
        s.details.request(&[1], false).await;
        assert_eq!(s.web.calls.load(Ordering::SeqCst), 3);
        // Cleared by hand.
        s.details.clear_cache();
        s.details.request(&[2], false).await;
        assert_eq!(s.web.calls.load(Ordering::SeqCst), 4);
    }

    #[tokio::test]
    async fn no_answer_is_an_empty_list() {
        let s = setup(vec![file(1, "A", "11", &["legacy"])]);
        s.web.down.store(true, Ordering::SeqCst);
        assert!(s.details.request(&[1], true).await.is_empty());
        assert!(s.details.request(&[], false).await.is_empty());
        assert_eq!(s.web.calls.load(Ordering::SeqCst), 1, "no request for no mods");
    }

    #[tokio::test]
    async fn status_against_the_store() {
        let s = setup(vec![file(1, "A", "11", &["x"]), file(2, "B", "22", &["x"]), file(3, "C", "33", &["x"])]);
        let mut store = s.details.layout().load_store();
        store.set_ugc_manifest(1, 11);
        store.set_ugc_manifest(2, 21);
        store.mark_ugc_started(3);
        store.save().unwrap();
        let mods = s.details.request(&[1, 2, 3, 4], false).await;
        let statuses: Vec<UgcStatus> = mods.iter().map(|m| m.status.status).collect();
        assert_eq!(statuses, [UgcStatus::UpToDate, UgcStatus::Updatable, UgcStatus::Corrupted]);
    }

    #[tokio::test]
    async fn empty_tags_are_filled_from_the_steam_connection() {
        let s = setup(vec![file(1, "A", "11", &[]), file(2, "B", "22", &[" "]), file(3, "C", "33", &["legacy"])]);
        s.cm.details.lock().unwrap().insert(440_900, vec![details(1, &["Enhanced"]), details(2, &[])]);
        s.cm.details.lock().unwrap().insert(931_180, vec![details(2, &["legacy"])]);
        let mods = s.details.request(&[1, 2, 3], false).await;
        assert_eq!(mods[0].tags, ["Enhanced"]);
        assert_eq!(mods[1].tags, ["legacy"]);
        assert_eq!(mods[2].tags, ["legacy"]);
        assert_eq!(*s.cm.details_calls.lock().unwrap(), [(440_900, vec![1, 2]), (931_180, vec![2])]);

        // The cache keeps the filled tags: no second enrichment.
        s.details.request(&[1, 2], false).await;
        assert_eq!(s.cm.details_calls.lock().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn enrichment_without_connection_keeps_the_details() {
        let mut s = setup(vec![file(1, "A", "11", &[])]);
        let cm = Arc::new(FakeCm::offline());
        s.details.cm = cm.clone();
        let mods = s.details.request(&[1], false).await;
        assert_eq!(mods.len(), 1);
        assert!(mods[0].tags.is_empty());
        assert!(cm.details_calls.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn edition_compatibility() {
        let s = setup(vec![
            file(1, "Pippi", "11", &["legacy"]),
            file(2, "Better Thralls UE5", "22", &[]),
            file(3, "Emberlight", "33", &["Enhanced"]),
        ]);
        assert_eq!(s.details.ensure_compatible(GameEdition::Enhanced, &[]).await, Ok(()));
        let err = s.details.ensure_compatible(GameEdition::Enhanced, &[1, 2, 3]).await.unwrap_err();
        assert_eq!(err.titles, ["Pippi"]);
        assert_eq!(err.to_string(), "These workshop mods are not compatible with Enhanced: Pippi");
        let err = s.details.ensure_compatible(GameEdition::Legacy, &[1, 2, 3, 2]).await.unwrap_err();
        assert_eq!(err.titles, ["Better Thralls UE5", "Emberlight"]);
        assert_eq!(s.details.ensure_compatible(GameEdition::Legacy, &[1]).await, Ok(()));
    }

    #[tokio::test]
    async fn latest_change_note() {
        let s = setup(Vec::new());
        let change = |t: u32, text: &str| crate::cm::ChangeLog {
            timestamp: Some(t),
            change_description: Some(text.into()),
            ..Default::default()
        };
        *s.cm.changes.lock().unwrap() = Ok(vec![change(100, "old"), change(300, "newest"), change(200, "middle")]);
        let latest = s.details.latest_change(42).await.unwrap();
        assert_eq!(latest.notes, "newest");
        assert_eq!(latest.at_utc, UNIX_EPOCH + Duration::from_secs(300));
        assert_eq!(*s.cm.change_calls.lock().unwrap(), [(42, 5)]);

        *s.cm.changes.lock().unwrap() = Ok(Vec::new());
        assert_eq!(s.details.latest_change(42).await, None);
        *s.cm.changes.lock().unwrap() =
            Err(crate::cm::CmError::Refused { request: "changes".into(), reason: "AccessDenied".into() });
        assert_eq!(s.details.latest_change(42).await, None);
        assert_eq!(s.details.latest_change(43).await, None);
        assert!(s.details.change_notes_failure_logged.load(Ordering::Relaxed));

        let mut offline = setup(Vec::new());
        offline.details.cm = Arc::new(FakeCm::offline());
        assert_eq!(offline.details.latest_change(42).await, None);
    }

    #[test]
    fn update_check_reports_missing_files() {
        let dir = tempfile::tempdir().unwrap();
        let layout = WorkshopLayout::new(dir.path());
        let mut store = layout.load_store();
        store.set_ugc_manifest(1, 11);
        store.set_ugc_manifest(2, 22);
        store.save().unwrap();
        let folder = layout.item_dir(440_900, 1);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("A.pak"), b"").unwrap();

        let statuses = check_mods_for_update(&layout, &[(1, 11), (2, 22), (3, 33), (1, 12)]);
        assert_eq!(
            statuses,
            [
                UgcFileStatus::new(1, UgcStatus::UpToDate),
                UgcFileStatus::new(2, UgcStatus::Missing),
                UgcFileStatus::new(3, UgcStatus::Missing),
                UgcFileStatus::new(1, UgcStatus::Updatable),
            ]
        );
    }
}
