//! Sync lists, `Sync/<name>.json` (port of `TrebuchetLib/SyncProfile.cs` and the parts of
//! `Services/AppSyncFiles.cs` and `Tools.DownloadModList` that need no network).
//!
//! A sync list follows a URL: a Steam collection (`steamcommunity.com` with `?id=`) gives the mod list, any other URL
//! is a JSON file that replaces the whole sync list.

use crate::client_profile::ClientConnection;
use crate::dotnet::number::parse_u64;
use crate::json::{DeserializeError, from_json_str, null_as_default, null_items_as_default};
use serde::{Deserialize, Serialize};
use std::time::Duration;

/// Port of `SyncProfile`: `{ "SyncURL", "Modlist", "ClientConnections" }`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SyncProfile {
    /// `SyncURL`.
    #[serde(rename = "SyncURL", deserialize_with = "null_as_default")]
    pub sync_url: String,
    /// `Modlist` (a remote file may say `null`: that is an empty list).
    #[serde(rename = "Modlist", deserialize_with = "null_items_as_default")]
    pub modlist: Vec<String>,
    /// `ClientConnections` (`null` is an empty list).
    #[serde(rename = "ClientConnections", deserialize_with = "null_items_as_default")]
    pub client_connections: Vec<ClientConnection>,
}

impl SyncProfile {
    /// The connection with this name (`SyncProfileRef.TryGetConnection`, case sensitive).
    pub fn connection(&self, name: &str) -> Option<&ClientConnection> {
        self.client_connections.iter().find(|c| c.name == name)
    }
}

/// Host of Steam collections (`SteamWorks.SteamCommunityHost`).
pub const STEAM_COMMUNITY_HOST: &str = "steamcommunity.com";
/// Timeout of the download of a JSON sync list (`Tools.DownloadModList`).
pub const SYNC_DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(15);
/// Largest JSON sync list that is accepted: 10 MB (by its `Content-Length`).
pub const SYNC_MAX_CONTENT_LENGTH: u64 = 10 * 1024 * 1024;
/// The only media type accepted for a JSON sync list.
pub const SYNC_CONTENT_TYPE: &str = "application/json";

/// Where a sync list gets its content (`AppSyncFiles.Sync`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SyncSource {
    /// A Steam collection: its children become the mod list (the rest of the sync list stays).
    SteamCollection {
        /// The `id` of the collection URL.
        collection_id: u64,
    },
    /// Any other URL: a JSON sync list downloaded from it replaces the file ([`import_sync_profile`]).
    Json {
        /// The URL to download (`UriBuilder.ToString()`).
        url: String,
    },
}

/// Why a sync URL cannot be used.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SyncUrlError {
    /// Empty, white space only, or no URL at all.
    #[error("Url is invalid")]
    InvalidUrl,
    /// A steamcommunity.com URL without a numeric `id`.
    #[error("Steam Collection URL is invalid")]
    InvalidCollection,
}

/// Port of the decision of `AppSyncFiles.Sync`: a URL without scheme gets `http://` (`UriBuilder`); the host
/// `steamcommunity.com` is a Steam collection whose `id` query value (name without case; several values are joined
/// with a comma and then fail) must be a number, anything else is a JSON file.
pub fn classify_sync_url(text: &str) -> Result<SyncSource, SyncUrlError> {
    if text.trim().is_empty() {
        return Err(SyncUrlError::InvalidUrl);
    }
    let url = match url::Url::parse(text) {
        Ok(url) if url.has_host() || url.cannot_be_a_base() => url,
        _ => url::Url::parse(&format!("http://{text}")).map_err(|_| SyncUrlError::InvalidUrl)?,
    };
    if url.host_str() == Some(STEAM_COMMUNITY_HOST) {
        let values: Vec<String> = url
            .query_pairs()
            .filter(|(key, _)| key.eq_ignore_ascii_case("id"))
            .map(|(_, value)| value.into_owned())
            .collect();
        if values.is_empty() {
            return Err(SyncUrlError::InvalidCollection);
        }
        let collection_id = parse_u64(&values.join(",")).ok_or(SyncUrlError::InvalidCollection)?;
        return Ok(SyncSource::SteamCollection { collection_id });
    }
    Ok(SyncSource::Json { url: url.to_string() })
}

/// Why a downloaded JSON sync list is refused (`Tools.DownloadModList`).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SyncDownloadError {
    /// More than [`SYNC_MAX_CONTENT_LENGTH`].
    #[error("Content was too big.")]
    TooBig,
    /// Not `application/json`.
    #[error("Content was not json.")]
    NotJson,
}

/// Port of the checks of `Tools.DownloadModList` on the response headers: the `Content-Length` (when given) must
/// be at most 10 MB and the media type (without parameters, compared exactly) `application/json`.
pub fn check_sync_response(content_length: Option<u64>, media_type: Option<&str>) -> Result<(), SyncDownloadError> {
    if content_length.is_some_and(|length| length > SYNC_MAX_CONTENT_LENGTH) {
        return Err(SyncDownloadError::TooBig);
    }
    let media_type = media_type.map(|value| value.split(';').next().unwrap_or_default().trim());
    if media_type != Some(SYNC_CONTENT_TYPE) {
        return Err(SyncDownloadError::NotJson);
    }
    Ok(())
}

/// Port of the parsing of `AppSyncFiles.SyncJson` (`ImportFile`): the downloaded body as a whole sync list, with the
/// file rules (case sensitive names). Null lists are empty, `SyncURL` is the remote value (empty when it has none).
/// Write it with `ProfileStore::import_json`, which also replaces the file.
pub fn import_sync_profile(body: &str) -> Result<SyncProfile, DeserializeError> {
    // `ReadAsStringAsync` drops a byte order mark of the body.
    from_json_str(body.strip_prefix('\u{FEFF}').unwrap_or(body))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_urls() {
        assert_eq!(
            classify_sync_url("https://steamcommunity.com/sharedfiles/filedetails/?id=3123456789"),
            Ok(SyncSource::SteamCollection { collection_id: 3123456789 })
        );
        assert_eq!(
            classify_sync_url("steamcommunity.com/sharedfiles/filedetails/?ID=42&x=1"),
            Ok(SyncSource::SteamCollection { collection_id: 42 })
        );
        assert_eq!(
            classify_sync_url("https://STEAMCOMMUNITY.com/sharedfiles/filedetails/?id=+42"),
            Ok(SyncSource::SteamCollection { collection_id: 42 })
        );
        assert_eq!(classify_sync_url("https://steamcommunity.com/x?id=abc"), Err(SyncUrlError::InvalidCollection));
        assert_eq!(classify_sync_url("https://steamcommunity.com/x"), Err(SyncUrlError::InvalidCollection));
        assert_eq!(classify_sync_url("https://steamcommunity.com/x?id=1&id=2"), Err(SyncUrlError::InvalidCollection));
        assert_eq!(classify_sync_url("  "), Err(SyncUrlError::InvalidUrl));
        assert_eq!(
            classify_sync_url("https://example.com/mods.json"),
            Ok(SyncSource::Json { url: "https://example.com/mods.json".into() })
        );
        assert_eq!(
            classify_sync_url("example.com/mods.json"),
            Ok(SyncSource::Json { url: "http://example.com/mods.json".into() })
        );
        assert_eq!(
            classify_sync_url("https://www.steamcommunity.com/x?id=1"),
            Ok(SyncSource::Json { url: "https://www.steamcommunity.com/x?id=1".into() })
        );
    }

    #[test]
    fn response_checks() {
        assert_eq!(check_sync_response(Some(10), Some("application/json")), Ok(()));
        assert_eq!(check_sync_response(None, Some("application/json; charset=utf-8")), Ok(()));
        assert_eq!(
            check_sync_response(Some(SYNC_MAX_CONTENT_LENGTH + 1), Some("application/json")),
            Err(SyncDownloadError::TooBig)
        );
        assert_eq!(check_sync_response(Some(1), Some("text/plain")), Err(SyncDownloadError::NotJson));
        assert_eq!(check_sync_response(Some(1), None), Err(SyncDownloadError::NotJson));
    }

    #[test]
    fn imports_remote_body() {
        let profile = import_sync_profile(r#"{"SyncURL":null,"Modlist":null,"ClientConnections":null}"#).unwrap();
        assert_eq!(profile, SyncProfile::default());
        let profile = import_sync_profile(
            r#"{"SyncURL":"https://x/y.json","Modlist":["1","2"],"ClientConnections":[{"Name":"A","IpAddress":"1.2.3.4","Port":7777}]}"#,
        )
        .unwrap();
        assert_eq!(profile.sync_url, "https://x/y.json");
        assert_eq!(profile.modlist, ["1", "2"]);
        assert_eq!(profile.connection("A").map(|c| c.port), Some(7777));
        assert!(import_sync_profile("null").is_err());
        assert_eq!(import_sync_profile("\u{FEFF}{\"Modlist\":[\"3\"]}").unwrap().modlist, ["3"]);
        assert!(import_sync_profile("<html>").is_err());
        assert_eq!(import_sync_profile(r#"{"modlist":["1"]}"#).unwrap().modlist, Vec::<String>::new());
    }
}
