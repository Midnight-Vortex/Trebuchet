//! PICS app info of an app (the dedicated server): build of a branch, depots and their manifests.
//!
//! Port of the app info helpers of the DepotDownloader fork (`ContentDownloader.GetSteam3AppSection`,
//! `GetSteam3AppBuildNumber`, `GetSteam3DepotProxyAppId`, `GetSteam3DepotManifest` and the depot selection of
//! `DownloadAppAsync`). Keys are looked up case-insensitively like SteamKit's `KeyValue` indexer.

use steamroom::types::key_value::{self, KeyValue, KvValue};

/// `ContentDownloader.DEFAULT_BRANCH`.
pub const DEFAULT_BRANCH: &str = "public";

/// App info as PICS sends it (the `appinfo` key values).
#[derive(Debug, Clone)]
pub struct AppInfo {
    app_id: u32,
    root: KeyValue,
}

/// Where the manifest of a depot is (`GetSteam3DepotManifest`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ManifestLookup {
    /// The manifest of the branch.
    Found(u64),
    /// The depot has no manifests of its own; they are in the app info of this app (`depotfromapp`).
    FromApp(u32),
    /// The depot or its branch has no manifest (`INVALID_MANIFEST_ID`).
    Missing,
}

/// Which depots of an app are downloaded (`os`, `arch`, `language`, `lv` of `DownloadAppAsync`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DepotFilter {
    pub os: String,
    pub arch: String,
    pub language: String,
    pub low_violence: bool,
}

impl DepotFilter {
    /// The dedicated server runs on Windows: `windows`, 64 bit, English, no low-violence depots.
    pub fn windows() -> Self {
        Self { os: "windows".into(), arch: "64".into(), language: "english".into(), low_violence: false }
    }
}

impl Default for DepotFilter {
    fn default() -> Self {
        Self::windows()
    }
}

impl AppInfo {
    /// Wraps parsed key values (the `appinfo` root).
    pub fn new(app_id: u32, root: KeyValue) -> Self {
        Self { app_id, root }
    }

    /// Parses the `buffer` of a PICS product info answer: binary key values when it starts with 0, text otherwise.
    pub fn parse(app_id: u32, data: &[u8]) -> Result<Self, String> {
        let root = if data.first() == Some(&0) {
            key_value::parse_binary_kv(data).map_err(|e| e.to_string())?
        } else {
            let text = String::from_utf8_lossy(data);
            key_value::parse_text_kv(text.trim_start_matches('\0')).map_err(|e| e.to_string())?
        };
        Ok(Self::new(app_id, root))
    }

    /// The app this info belongs to.
    pub fn app_id(&self) -> u32 {
        self.app_id
    }

    /// The raw key values (`SteamApps.PICSProductInfo.KeyValues`).
    pub fn root(&self) -> &KeyValue {
        &self.root
    }

    /// `common/name` (`ContentDownloader.GetAppName`).
    pub fn name(&self) -> Option<&str> {
        match &child(&self.root, "common").and_then(|c| child(c, "name"))?.value {
            KvValue::String(name) => Some(name),
            _ => None,
        }
    }

    /// `common/FreeToDownload`.
    pub fn free_to_download(&self) -> bool {
        child(&self.root, "common").and_then(|c| child(c, "FreeToDownload")).is_some_and(as_bool)
    }

    /// Build of a branch (`GetSteam3AppBuildNumber`): `depots/branches/<branch>/buildid`, 0 when there is none
    /// or it is no number.
    pub fn build_id(&self, branch: &str) -> u32 {
        self.depots()
            .and_then(|d| child(d, "branches"))
            .and_then(|b| child(b, branch))
            .and_then(|b| child(b, "buildid"))
            .and_then(as_text)
            .and_then(|v| v.trim().parse().ok())
            .unwrap_or(0)
    }

    /// `depotfromapp` of a depot (`GetSteam3DepotProxyAppId`).
    pub fn depot_proxy_app(&self, depot_id: u32) -> Option<u32> {
        self.depot(depot_id)
            .and_then(|d| child(d, "depotfromapp"))
            .and_then(as_text)
            .and_then(|v| v.trim().parse().ok())
    }

    /// The app that holds a depot for its manifest request code: the `depotfromapp` app, unless this app is free
    /// to download (`GetDepotInfo`).
    pub fn containing_app(&self, depot_id: u32) -> u32 {
        match self.depot_proxy_app(depot_id) {
            Some(proxy) if !self.free_to_download() => proxy,
            _ => self.app_id,
        }
    }

    /// Manifest of a depot in a branch (`GetSteam3DepotManifest`, without beta passwords).
    pub fn depot_manifest(&self, depot_id: u32, branch: &str) -> ManifestLookup {
        let Some(depot) = self.depot(depot_id) else {
            return ManifestLookup::Missing;
        };
        let manifests = child(depot, "manifests");
        if manifests.is_none()
            && let Some(other) = self.depot_proxy_app(depot_id)
        {
            // A depot of another app (shared redistributables): its manifests are in that app's info.
            return if other == self.app_id { ManifestLookup::Missing } else { ManifestLookup::FromApp(other) };
        }
        let Some(branch_node) = manifests.filter(|m| has_children(m)).and_then(|m| child(m, branch)) else {
            return ManifestLookup::Missing;
        };
        // `manifests/<branch>/gid`; older app info had the manifest directly as the value of the branch.
        child(branch_node, "gid")
            .and_then(as_text)
            .or_else(|| as_text(branch_node))
            .and_then(|v| v.trim().parse().ok())
            .map_or(ManifestLookup::Missing, ManifestLookup::Found)
    }

    /// Depots to download, in the order of the app info (the selection of `DownloadAppAsync` when no depot is
    /// given): numeric sections with children whose `config` matches the filter.
    pub fn select_depots(&self, filter: &DepotFilter) -> Vec<u32> {
        let Some(KvValue::Children(sections)) = self.depots().map(|d| &d.value) else {
            return Vec::new();
        };
        sections
            .values()
            .filter(|section| has_children(section))
            .filter_map(|section| section.key.parse::<u32>().ok().map(|id| (id, section)))
            .filter(|(_, section)| match child(section, "config") {
                Some(config) => config_matches(config, filter),
                None => true,
            })
            .map(|(id, _)| id)
            .collect()
    }

    fn depots(&self) -> Option<&KeyValue> {
        child(&self.root, "depots")
    }

    fn depot(&self, depot_id: u32) -> Option<&KeyValue> {
        self.depots().and_then(|d| child(d, &depot_id.to_string()))
    }
}

fn config_matches(config: &KeyValue, filter: &DepotFilter) -> bool {
    let value = |key: &str| child(config, key).and_then(as_text).filter(|v| !v.trim().is_empty());
    if let Some(oslist) = value("oslist")
        && !oslist.split(',').any(|os| os == filter.os)
    {
        return false;
    }
    if let Some(arch) = value("osarch")
        && arch != filter.arch
    {
        return false;
    }
    if let Some(language) = value("language")
        && language != filter.language
    {
        return false;
    }
    if !filter.low_violence && child(config, "lowviolence").is_some_and(as_bool) {
        return false;
    }
    true
}

/// Child by name, case-insensitive like SteamKit's `KeyValue[string]`.
fn child<'a>(kv: &'a KeyValue, key: &str) -> Option<&'a KeyValue> {
    match &kv.value {
        KvValue::Children(map) => map.get(key).or_else(|| map.values().find(|c| c.key.eq_ignore_ascii_case(key))),
        _ => None,
    }
}

fn has_children(kv: &KeyValue) -> bool {
    matches!(&kv.value, KvValue::Children(map) if !map.is_empty())
}

/// The value as text (binary key values can hold numbers).
fn as_text(kv: &KeyValue) -> Option<std::borrow::Cow<'_, str>> {
    use std::borrow::Cow;
    match &kv.value {
        KvValue::String(s) => Some(Cow::Borrowed(s.as_str())),
        KvValue::Int32(v) | KvValue::Color(v) | KvValue::Pointer(v) => Some(Cow::Owned(v.to_string())),
        KvValue::UInt64(v) => Some(Cow::Owned(v.to_string())),
        KvValue::Int64(v) => Some(Cow::Owned(v.to_string())),
        KvValue::Float32(v) => Some(Cow::Owned(v.to_string())),
        KvValue::Children(_) => None,
    }
}

/// SteamKit `KeyValue.AsBoolean`: a number other than 0, or `true`.
fn as_bool(kv: &KeyValue) -> bool {
    as_text(kv).is_some_and(|v| {
        let v = v.trim();
        v.parse::<i64>().map(|n| n != 0).unwrap_or_else(|_| v.eq_ignore_ascii_case("true"))
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) const SERVER_APP_INFO: &str = include_str!("../fixtures/appinfo_443030.vdf");
    pub(crate) const REDIST_APP_INFO: &str = include_str!("../fixtures/appinfo_228980.vdf");

    pub(crate) fn server_info() -> AppInfo {
        // PICS sends the text with a trailing NUL.
        let mut data = SERVER_APP_INFO.as_bytes().to_vec();
        data.push(0);
        AppInfo::parse(443_030, &data).unwrap()
    }

    pub(crate) fn redist_info() -> AppInfo {
        AppInfo::parse(228_980, REDIST_APP_INFO.as_bytes()).unwrap()
    }

    #[test]
    fn build_ids() {
        let info = server_info();
        assert_eq!(info.name(), Some("Conan Exiles Dedicated Server"));
        assert_eq!(info.build_id("public"), 20_512_345);
        assert_eq!(info.build_id("PUBLIC"), 20_512_345, "keys are case-insensitive");
        assert_eq!(info.build_id("testlive"), 20_600_000);
        assert_eq!(info.build_id("nosuchbranch"), 0);
        assert_eq!(info.build_id("broken"), 0, "no number");
        assert!(!info.free_to_download());
    }

    #[test]
    fn depot_selection_for_windows() {
        let info = server_info();
        // 443032 is Linux only, 443033 is low violence, 443034 is German, 443035 is 32 bit, 443036 has no children.
        assert_eq!(info.select_depots(&DepotFilter::windows()), [228_989, 443_031, 443_037]);
        let linux = DepotFilter { os: "linux".into(), ..DepotFilter::windows() };
        assert_eq!(info.select_depots(&linux), [443_032, 443_037]);
    }

    #[test]
    fn depot_manifests() {
        let info = server_info();
        assert_eq!(info.depot_manifest(443_031, "public"), ManifestLookup::Found(4_096_371_402_424_113_497));
        assert_eq!(info.depot_manifest(443_037, "public"), ManifestLookup::Found(1_111), "old plain value");
        assert_eq!(info.depot_manifest(443_031, "testlive"), ManifestLookup::Missing);
        assert_eq!(info.depot_manifest(228_989, "public"), ManifestLookup::FromApp(228_980));
        assert_eq!(info.depot_manifest(1, "public"), ManifestLookup::Missing);
        assert_eq!(info.depot_proxy_app(228_989), Some(228_980));
        assert_eq!(info.containing_app(228_989), 228_980);
        assert_eq!(info.containing_app(443_031), 443_030);

        let redist = redist_info();
        assert_eq!(redist.depot_manifest(228_989, "public"), ManifestLookup::Found(3_514_306_556_860_204_959));
        assert!(redist.free_to_download());
    }
}
