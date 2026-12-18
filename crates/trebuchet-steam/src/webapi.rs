//! Steam Web API client (port of `SteamWorksWebAPI`): workshop details, collections and the file query.
//!
//! Host `api.steampowered.com`, no API key for the two calls Trebuchet uses. Like the C# client:
//!
//! * POST calls send `application/x-www-form-urlencoded` arguments and time out after 60 s, GET calls after 15 s.
//! * An answer other than HTTP 200, and an answer without `response`, give an empty response.
//! * A transport failure or a body that is no JSON is an error (the callers treat both as "no answer").
//!
//! Property names are matched case-insensitively in C#; Steam writes them in lower case, which is what the
//! models below read. Numbers may come as JSON numbers or strings (`JsonNumberHandling.AllowReadingFromString`).

use async_trait::async_trait;
use serde::de::{self, DeserializeOwned, Deserializer};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::time::Duration;
use trebuchet_core::constants::STEAM_WORKSHOP_URL;

/// `SteamWorks.APIUserHost`.
pub const API_HOST: &str = "api.steampowered.com";
/// `SteamWorks.SteamCommunityHost`.
pub const COMMUNITY_HOST: &str = "steamcommunity.com";
/// Timeout of POST calls (`SteamWorks.PostAsync`).
pub const POST_TIMEOUT: Duration = Duration::from_secs(60);
/// Timeout of GET calls (`SteamWorks.GetAsync`).
pub const GET_TIMEOUT: Duration = Duration::from_secs(15);

/// `SteamWorks.MakeURL`: `https://{host}/{interface}/{method}/v{version}/`.
pub fn make_url(host: &str, interface: &str, method: &str, version: u32) -> String {
    format!("https://{host}/{interface}/{method}/v{version}/")
}

/// Web page of a workshop item (`Constants.SteamWorkshopURL`).
pub fn workshop_page_url(published_file_id: u64) -> String {
    STEAM_WORKSHOP_URL.replace("{0}", &published_file_id.to_string())
}

/// Status and body of an HTTP answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpResponse {
    pub status: u16,
    pub body: Vec<u8>,
}

/// The HTTP layer of the client, replaceable in tests.
#[async_trait]
pub trait HttpTransport: Send + Sync {
    /// POST with form-encoded arguments. `Err` only when no answer came (connection, timeout).
    async fn post_form(&self, url: &str, form: &[(String, String)], timeout: Duration) -> Result<HttpResponse, String>;
    /// GET with query arguments. `Err` only when no answer came (connection, timeout).
    async fn get(&self, url: &str, query: &[(String, String)], timeout: Duration) -> Result<HttpResponse, String>;
}

/// [`HttpTransport`] over reqwest (rustls), the same HTTP stack steamroom uses.
#[derive(Debug, Clone)]
pub struct ReqwestTransport {
    client: reqwest::Client,
}

impl ReqwestTransport {
    /// A client with Trebuchet as user agent (the C# version made a new `HttpClient` per call).
    pub fn new() -> Result<Self, String> {
        let client = reqwest::Client::builder().user_agent("Trebuchet").build().map_err(|e| e.to_string())?;
        Ok(Self { client })
    }
}

#[async_trait]
impl HttpTransport for ReqwestTransport {
    async fn post_form(&self, url: &str, form: &[(String, String)], timeout: Duration) -> Result<HttpResponse, String> {
        let response = self.client.post(url).form(form).timeout(timeout).send().await.map_err(|e| e.to_string())?;
        let status = response.status().as_u16();
        let body = response.bytes().await.map_err(|e| e.to_string())?;
        Ok(HttpResponse { status, body: body.to_vec() })
    }

    async fn get(&self, url: &str, query: &[(String, String)], timeout: Duration) -> Result<HttpResponse, String> {
        let response = self.client.get(url).query(query).timeout(timeout).send().await.map_err(|e| e.to_string())?;
        let status = response.status().as_u16();
        let body = response.bytes().await.map_err(|e| e.to_string())?;
        Ok(HttpResponse { status, body: body.to_vec() })
    }
}

/// Why a Web API call gave nothing (`HttpRequestException` or `JsonException` in C#).
#[derive(Debug, thiserror::Error)]
pub enum WebApiError {
    #[error("Steam Web API request failed: {0}")]
    Http(String),
    #[error("Steam Web API answer could not be read: {0}")]
    Json(#[from] serde_json::Error),
}

/// The `{"response": ...}` envelope (`APIResponse<T>`).
#[derive(Deserialize)]
struct Envelope<T> {
    response: Option<T>,
}

/// Steam Web API client (`SteamRemoteStorage`, `PublishedFileService`).
#[derive(Clone)]
pub struct SteamWebApi {
    http: Arc<dyn HttpTransport>,
}

impl std::fmt::Debug for SteamWebApi {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SteamWebApi").finish_non_exhaustive()
    }
}

impl SteamWebApi {
    /// Client over any HTTP layer.
    pub fn new(http: Arc<dyn HttpTransport>) -> Self {
        Self { http }
    }

    /// Client over [`ReqwestTransport`].
    pub fn with_reqwest() -> Result<Self, String> {
        Ok(Self::new(Arc::new(ReqwestTransport::new()?)))
    }

    /// `ISteamRemoteStorage/GetPublishedFileDetails/v1` (`SteamRemoteStorage.GetPublishedFileDetails`).
    /// Duplicate IDs are sent once (`GetPublishedFileDetailsQuery` keeps them in a set).
    pub async fn get_published_file_details(&self, ids: &[u64]) -> Result<PublishedFilesResponse, WebApiError> {
        let url = make_url(API_HOST, "ISteamRemoteStorage", "GetPublishedFileDetails", 1);
        self.post(&url, &id_form("itemcount", ids)).await
    }

    /// `ISteamRemoteStorage/GetCollectionDetails/v1` (`SteamRemoteStorage.GetCollectionDetails`).
    pub async fn get_collection_details(&self, ids: &[u64]) -> Result<CollectionDetailsResponse, WebApiError> {
        let url = make_url(API_HOST, "ISteamRemoteStorage", "GetCollectionDetails", 1);
        self.post(&url, &id_form("collectioncount", ids)).await
    }

    /// `IPublishedFileService/QueryFiles/v1` (`PublishedFileService.QueryFiles`, GET, needs an API key).
    pub async fn query_files(&self, query: &QueryFilesQuery) -> Result<QueryFilesResponse, WebApiError> {
        let url = make_url(API_HOST, "IPublishedFileService", "QueryFiles", 1);
        let response = self.http.get(&url, &query.arguments(), GET_TIMEOUT).await.map_err(WebApiError::Http)?;
        parse_response(response)
    }

    async fn post<T: DeserializeOwned + Default>(
        &self,
        url: &str,
        form: &[(String, String)],
    ) -> Result<T, WebApiError> {
        let response = self.http.post_form(url, form, POST_TIMEOUT).await.map_err(WebApiError::Http)?;
        parse_response(response)
    }
}

fn parse_response<T: DeserializeOwned + Default>(response: HttpResponse) -> Result<T, WebApiError> {
    if response.status != 200 {
        return Ok(T::default());
    }
    let envelope: Envelope<T> = serde_json::from_slice(&response.body)?;
    Ok(envelope.response.unwrap_or_default())
}

/// `count` + `publishedfileids[i]`, without duplicates, in the order given.
fn id_form(count_name: &str, ids: &[u64]) -> Vec<(String, String)> {
    let mut seen = std::collections::HashSet::new();
    let unique: Vec<u64> = ids.iter().copied().filter(|id| seen.insert(*id)).collect();
    let mut form = vec![(count_name.to_string(), unique.len().to_string())];
    form.extend(unique.iter().enumerate().map(|(i, id)| (format!("publishedfileids[{i}]"), id.to_string())));
    form
}

/// A workshop tag (`SteamTag`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SteamTag {
    #[serde(deserialize_with = "lenient_string")]
    pub tag: String,
}

/// One workshop item from `GetPublishedFileDetails` (`SteamWorksWebAPI.PublishedFile`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PublishedFile {
    #[serde(rename = "publishedfileid", deserialize_with = "lenient_u64")]
    pub published_file_id: u64,
    #[serde(deserialize_with = "lenient_u32")]
    pub result: u32,
    #[serde(deserialize_with = "lenient_string")]
    pub creator: String,
    #[serde(deserialize_with = "lenient_u32")]
    pub creator_app_id: u32,
    #[serde(deserialize_with = "lenient_u32")]
    pub consumer_app_id: u32,
    #[serde(deserialize_with = "lenient_string")]
    pub filename: String,
    #[serde(deserialize_with = "lenient_i64")]
    pub file_size: i64,
    #[serde(deserialize_with = "lenient_string")]
    pub file_url: String,
    /// Manifest of the current version, as Steam writes it (a number in a string, empty when none).
    #[serde(deserialize_with = "lenient_string")]
    pub hcontent_file: String,
    #[serde(deserialize_with = "lenient_string")]
    pub preview_url: String,
    #[serde(deserialize_with = "lenient_string")]
    pub hcontent_preview: String,
    #[serde(deserialize_with = "lenient_string")]
    pub title: String,
    #[serde(deserialize_with = "lenient_string")]
    pub description: String,
    #[serde(deserialize_with = "lenient_u64")]
    pub time_created: u64,
    #[serde(deserialize_with = "lenient_u64")]
    pub time_updated: u64,
    #[serde(deserialize_with = "lenient_u8")]
    pub visibility: u8,
    #[serde(deserialize_with = "lenient_u8")]
    pub banned: u8,
    #[serde(deserialize_with = "lenient_string")]
    pub ban_reason: String,
    #[serde(deserialize_with = "lenient_u64")]
    pub subscriptions: u64,
    #[serde(deserialize_with = "lenient_u64")]
    pub favorited: u64,
    #[serde(deserialize_with = "lenient_u64")]
    pub lifetime_subscriptions: u64,
    #[serde(deserialize_with = "lenient_u64")]
    pub lifetime_favorited: u64,
    #[serde(deserialize_with = "lenient_u64")]
    pub views: u64,
    #[serde(deserialize_with = "lenient_tags")]
    pub tags: Vec<SteamTag>,
}

impl PublishedFile {
    /// The manifest of the current version, `None` when Steam sent none (`ulong.TryParse(HcontentFile)`).
    pub fn manifest_id(&self) -> Option<u64> {
        self.hcontent_file.trim().parse().ok()
    }

    /// Tags that are not blank (`PublishedMod.Tags`).
    pub fn tag_names(&self) -> Vec<String> {
        self.tags.iter().map(|t| t.tag.clone()).filter(|t| !t.trim().is_empty()).collect()
    }
}

/// `PublishedFilesResponse`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PublishedFilesResponse {
    #[serde(deserialize_with = "lenient_i32")]
    pub result: i32,
    #[serde(deserialize_with = "lenient_i32")]
    pub resultcount: i32,
    #[serde(deserialize_with = "lenient_vec")]
    pub publishedfiledetails: Vec<PublishedFile>,
}

/// One child of a collection (`CollectionElement`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CollectionElement {
    #[serde(deserialize_with = "lenient_string")]
    pub publishedfileid: String,
    #[serde(deserialize_with = "lenient_i32")]
    pub sortorder: i32,
    /// `PublishedFileType` (0 = item).
    #[serde(deserialize_with = "lenient_i32")]
    pub filetype: i32,
}

/// One collection (`CollectionDetails`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CollectionDetails {
    #[serde(deserialize_with = "lenient_string")]
    pub publishedfileid: String,
    #[serde(deserialize_with = "lenient_i32")]
    pub result: i32,
    #[serde(deserialize_with = "lenient_vec")]
    pub children: Vec<CollectionElement>,
}

impl CollectionDetails {
    /// Keep Steam's order and reject the entire list if any child has no valid ID.
    pub fn child_ids(&self) -> Option<Vec<u64>> {
        self.children.iter().map(|c| c.publishedfileid.trim().parse().ok().filter(|&id| id != 0)).collect()
    }
}

/// `CollectionDetailsResponse`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CollectionDetailsResponse {
    #[serde(deserialize_with = "lenient_i32")]
    pub result: i32,
    #[serde(deserialize_with = "lenient_i32")]
    pub resultcount: i32,
    #[serde(deserialize_with = "lenient_vec")]
    pub collectiondetails: Vec<CollectionDetails>,
}

/// `PublishedFileQueryType` (`query_type` of `QueryFiles`).
pub mod query_type {
    /// `RankedByVote` (the default).
    pub const RANKED_BY_VOTE: u32 = 0;
    /// `RankedByPublicationDate`.
    pub const RANKED_BY_PUBLICATION_DATE: u32 = 1;
    /// `RankedByTrend`.
    pub const RANKED_BY_TREND: u32 = 3;
    /// `RankedByTotalUniqueSubscriptions`.
    pub const RANKED_BY_TOTAL_UNIQUE_SUBSCRIPTIONS: u32 = 9;
    /// `RankedByTextSearch`.
    pub const RANKED_BY_TEXT_SEARCH: u32 = 12;
    /// `RankedByLastUpdatedDate`.
    pub const RANKED_BY_LAST_UPDATED_DATE: u32 = 21;
}

/// `PublishedFileType` (`filetype` of `QueryFiles`).
pub mod file_type {
    /// `Items` (the default).
    pub const ITEMS: u32 = 0;
    /// `Collections`.
    pub const COLLECTIONS: u32 = 1;
    /// `Items_ReadyToUse`.
    pub const ITEMS_READY_TO_USE: u32 = 18;
}

/// Arguments of `IPublishedFileService/QueryFiles` (`QueryFilesQuery`, same defaults).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueryFilesQuery {
    pub key: String,
    pub app_id: u32,
    pub cache_max_age_seconds: u32,
    pub child_published_file_id: u64,
    pub creator_app_id: u32,
    pub cursor: String,
    pub days: u32,
    pub exclude_tags: String,
    pub file_type: u32,
    pub ids_only: bool,
    pub include_recent_votes_only: bool,
    pub match_all_tags: bool,
    pub num_per_page: u32,
    pub omitted_flags: String,
    pub page: u32,
    pub query_type: u32,
    pub required_flags: String,
    pub required_tags: String,
    pub return_children: bool,
    pub return_details: bool,
    pub return_for_sale_data: bool,
    pub return_kv_tags: bool,
    pub return_metadata: bool,
    pub return_playtime_stats: u32,
    pub return_previews: bool,
    pub return_reactions: bool,
    pub return_short_description: bool,
    pub return_tags: bool,
    pub return_vote_data: bool,
    pub search_text: String,
    pub strip_description_bbcode: bool,
    pub total_only: bool,
}

impl QueryFilesQuery {
    /// Query with an API key and the defaults of `QueryFilesQuery`.
    pub fn new(api_key: impl Into<String>) -> Self {
        Self {
            key: api_key.into(),
            app_id: 0,
            cache_max_age_seconds: 0,
            child_published_file_id: 0,
            creator_app_id: 0,
            cursor: String::new(),
            days: 0,
            exclude_tags: String::new(),
            file_type: file_type::ITEMS,
            ids_only: false,
            include_recent_votes_only: false,
            match_all_tags: false,
            num_per_page: 0,
            omitted_flags: String::new(),
            page: 0,
            query_type: query_type::RANKED_BY_VOTE,
            required_flags: String::new(),
            required_tags: String::new(),
            return_children: false,
            return_details: false,
            return_for_sale_data: false,
            return_kv_tags: false,
            return_metadata: false,
            return_playtime_stats: 0,
            return_previews: false,
            return_reactions: false,
            return_short_description: false,
            return_tags: false,
            return_vote_data: false,
            search_text: String::new(),
            strip_description_bbcode: true,
            total_only: false,
        }
    }

    /// The query arguments with the names of `Query.GetQueryArguments` (lower-case property names or the
    /// `JsonPropertyName`). Booleans are written `true`/`false` and enums as numbers.
    pub fn arguments(&self) -> Vec<(String, String)> {
        let b = |v: bool| if v { "true".to_string() } else { "false".to_string() };
        [
            ("appid", self.app_id.to_string()),
            ("cache_max_age_seconds", self.cache_max_age_seconds.to_string()),
            ("child_publishedfileid", self.child_published_file_id.to_string()),
            ("creator_appid", self.creator_app_id.to_string()),
            ("cursor", self.cursor.clone()),
            ("days", self.days.to_string()),
            ("excludetags", self.exclude_tags.clone()),
            ("filetype", self.file_type.to_string()),
            ("ids_only", b(self.ids_only)),
            ("include_recent_votes_only", b(self.include_recent_votes_only)),
            ("key", self.key.clone()),
            ("match_all_tags", b(self.match_all_tags)),
            ("numperpage", self.num_per_page.to_string()),
            ("omitted_flags", self.omitted_flags.clone()),
            ("page", self.page.to_string()),
            ("query_type", self.query_type.to_string()),
            ("required_flags", self.required_flags.clone()),
            ("requiredtags", self.required_tags.clone()),
            ("return_children", b(self.return_children)),
            ("return_details", b(self.return_details)),
            ("return_for_sale_data", b(self.return_for_sale_data)),
            ("return_kv_tags", b(self.return_kv_tags)),
            ("return_metadata", b(self.return_metadata)),
            ("return_playtime_stats", self.return_playtime_stats.to_string()),
            ("return_previews", b(self.return_previews)),
            ("return_reactions", b(self.return_reactions)),
            ("return_short_description", b(self.return_short_description)),
            ("return_tags", b(self.return_tags)),
            ("return_vote_data", b(self.return_vote_data)),
            ("search_text", self.search_text.clone()),
            ("strip_description_bbcode", b(self.strip_description_bbcode)),
            ("totalonly", b(self.total_only)),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect()
    }
}

/// `VoteData`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VoteData {
    #[serde(deserialize_with = "lenient_f64")]
    pub score: f64,
    #[serde(deserialize_with = "lenient_u32")]
    pub votes_down: u32,
    #[serde(deserialize_with = "lenient_u32")]
    pub votes_up: u32,
}

/// One result of `QueryFiles` (`QueriedPublishedFile`; `tags` added, Steam sends them with `return_tags`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct QueriedPublishedFile {
    #[serde(deserialize_with = "lenient_string")]
    pub app_name: String,
    #[serde(deserialize_with = "lenient_bool")]
    pub banned: bool,
    #[serde(deserialize_with = "lenient_string")]
    pub banner: String,
    #[serde(deserialize_with = "lenient_string")]
    pub ban_reason: String,
    #[serde(deserialize_with = "lenient_i32")]
    pub ban_text_check_result: i32,
    #[serde(deserialize_with = "lenient_bool")]
    pub can_be_deleted: bool,
    #[serde(deserialize_with = "lenient_bool")]
    pub can_subscribe: bool,
    #[serde(deserialize_with = "lenient_u32")]
    pub consumer_appid: u32,
    #[serde(deserialize_with = "lenient_i32")]
    pub consumer_shortcutid: i32,
    #[serde(deserialize_with = "lenient_string")]
    pub creator: String,
    #[serde(deserialize_with = "lenient_u32")]
    pub creator_appid: u32,
    #[serde(deserialize_with = "lenient_u32")]
    pub favorited: u32,
    #[serde(deserialize_with = "lenient_string")]
    pub file_description: String,
    #[serde(deserialize_with = "lenient_string")]
    pub filename: String,
    #[serde(deserialize_with = "lenient_i64")]
    pub file_size: i64,
    #[serde(deserialize_with = "lenient_i32")]
    pub file_type: i32,
    #[serde(deserialize_with = "lenient_i32")]
    pub flags: i32,
    #[serde(deserialize_with = "lenient_u32")]
    pub followers: u32,
    #[serde(deserialize_with = "lenient_string")]
    pub hcontent_file: String,
    #[serde(deserialize_with = "lenient_string")]
    pub hcontent_preview: String,
    #[serde(deserialize_with = "lenient_i32")]
    pub language: i32,
    #[serde(deserialize_with = "lenient_u32")]
    pub lifetime_favorited: u32,
    #[serde(deserialize_with = "lenient_u32")]
    pub lifetime_followers: u32,
    #[serde(deserialize_with = "lenient_u64")]
    pub lifetime_playtime: u64,
    #[serde(deserialize_with = "lenient_u64")]
    pub lifetime_playtime_sessions: u64,
    #[serde(deserialize_with = "lenient_u32")]
    pub lifetime_subscriptions: u32,
    #[serde(deserialize_with = "lenient_bool")]
    pub maybe_inappropriate_sex: bool,
    #[serde(deserialize_with = "lenient_bool")]
    pub maybe_inappropriate_violence: bool,
    #[serde(deserialize_with = "lenient_u32")]
    pub num_children: u32,
    #[serde(deserialize_with = "lenient_u32")]
    pub num_comments_public: u32,
    #[serde(deserialize_with = "lenient_u32")]
    pub num_reports: u32,
    #[serde(deserialize_with = "lenient_u64")]
    pub preview_file_size: u64,
    #[serde(deserialize_with = "lenient_string")]
    pub preview_url: String,
    #[serde(deserialize_with = "lenient_u64")]
    pub publishedfileid: u64,
    #[serde(deserialize_with = "lenient_i32")]
    pub result: i32,
    #[serde(deserialize_with = "lenient_i32")]
    pub revision: i32,
    #[serde(deserialize_with = "lenient_u64")]
    pub revision_change_number: u64,
    #[serde(deserialize_with = "lenient_string")]
    pub short_description: String,
    #[serde(deserialize_with = "lenient_bool")]
    pub show_subscribe_all: bool,
    #[serde(deserialize_with = "lenient_u32")]
    pub subscriptions: u32,
    #[serde(deserialize_with = "lenient_u64")]
    pub time_created: u64,
    #[serde(deserialize_with = "lenient_u64")]
    pub time_updated: u64,
    #[serde(deserialize_with = "lenient_string")]
    pub title: String,
    #[serde(deserialize_with = "lenient_string")]
    pub url: String,
    #[serde(deserialize_with = "lenient_u32")]
    pub views: u32,
    #[serde(deserialize_with = "lenient_i32")]
    pub visibility: i32,
    pub vote_data: VoteData,
    #[serde(deserialize_with = "lenient_bool")]
    pub workshop_accepted: bool,
    #[serde(deserialize_with = "lenient_bool")]
    pub workshop_file: bool,
    #[serde(deserialize_with = "lenient_tags")]
    pub tags: Vec<SteamTag>,
}

/// `QueryFilesResponse`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct QueryFilesResponse {
    #[serde(deserialize_with = "lenient_i32")]
    pub total: i32,
    #[serde(deserialize_with = "lenient_vec")]
    pub publishedfiledetails: Vec<QueriedPublishedFile>,
}

// Lenient readers: numbers or numbers in strings, `null` as the default value.

fn number_text<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    let value = serde_json::Value::deserialize(d)?;
    match value {
        serde_json::Value::Null => Ok(None),
        serde_json::Value::Number(n) => Ok(Some(n.to_string())),
        serde_json::Value::String(s) if s.trim().is_empty() => Ok(None),
        serde_json::Value::String(s) => Ok(Some(s.trim().to_string())),
        serde_json::Value::Bool(b) => Ok(Some(if b { "1" } else { "0" }.to_string())),
        other => Err(de::Error::custom(format!("expected a number, got {other}"))),
    }
}

macro_rules! lenient_number {
    ($name:ident, $ty:ty) => {
        fn $name<'de, D: Deserializer<'de>>(d: D) -> Result<$ty, D::Error> {
            match number_text(d)? {
                None => Ok(<$ty>::default()),
                Some(text) => text.parse::<$ty>().map_err(|e| de::Error::custom(format!("{text}: {e}"))),
            }
        }
    };
}

lenient_number!(lenient_u8, u8);
lenient_number!(lenient_u32, u32);
lenient_number!(lenient_u64, u64);
lenient_number!(lenient_i32, i32);
lenient_number!(lenient_i64, i64);
lenient_number!(lenient_f64, f64);

fn lenient_bool<'de, D: Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    match serde_json::Value::deserialize(d)? {
        serde_json::Value::Null => Ok(false),
        serde_json::Value::Bool(b) => Ok(b),
        serde_json::Value::Number(n) => Ok(n.as_f64().is_some_and(|v| v != 0.0)),
        serde_json::Value::String(s) => {
            Ok(s.eq_ignore_ascii_case("true") || s.trim().parse::<i64>().is_ok_and(|v| v != 0))
        }
        other => Err(de::Error::custom(format!("expected a boolean, got {other}"))),
    }
}

fn lenient_string<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    match serde_json::Value::deserialize(d)? {
        serde_json::Value::Null => Ok(String::new()),
        serde_json::Value::String(s) => Ok(s),
        serde_json::Value::Number(n) => Ok(n.to_string()),
        serde_json::Value::Bool(b) => Ok(b.to_string()),
        other => Err(de::Error::custom(format!("expected a string, got {other}"))),
    }
}

fn lenient_vec<'de, D: Deserializer<'de>, T: DeserializeOwned>(d: D) -> Result<Vec<T>, D::Error> {
    Ok(Option::<Vec<T>>::deserialize(d)?.unwrap_or_default())
}

/// Tags as objects (`{"tag": "x"}`), plain strings are accepted too.
fn lenient_tags<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<SteamTag>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum TagValue {
        Object(SteamTag),
        Text(String),
    }
    let values = Option::<Vec<TagValue>>::deserialize(d)?.unwrap_or_default();
    Ok(values
        .into_iter()
        .map(|v| match v {
            TagValue::Object(tag) => tag,
            TagValue::Text(tag) => SteamTag { tag },
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// URL, arguments and timeout of one request.
    type Request = (String, Vec<(String, String)>, Duration);

    /// Answers every request with the same response and remembers the requests.
    struct FakeHttp {
        answer: Result<HttpResponse, String>,
        requests: Mutex<Vec<Request>>,
    }

    impl FakeHttp {
        fn new(answer: Result<HttpResponse, String>) -> Arc<Self> {
            Arc::new(Self { answer, requests: Mutex::new(Vec::new()) })
        }
        fn ok(body: &str) -> Arc<Self> {
            Self::new(Ok(HttpResponse { status: 200, body: body.as_bytes().to_vec() }))
        }
    }

    #[async_trait]
    impl HttpTransport for FakeHttp {
        async fn post_form(
            &self,
            url: &str,
            form: &[(String, String)],
            timeout: Duration,
        ) -> Result<HttpResponse, String> {
            self.requests.lock().unwrap().push((url.to_string(), form.to_vec(), timeout));
            self.answer.clone()
        }

        async fn get(&self, url: &str, query: &[(String, String)], timeout: Duration) -> Result<HttpResponse, String> {
            self.requests.lock().unwrap().push((url.to_string(), query.to_vec(), timeout));
            self.answer.clone()
        }
    }

    const DETAILS: &str = include_str!("../fixtures/get_published_file_details.json");
    const COLLECTION: &str = include_str!("../fixtures/get_collection_details.json");
    const QUERY: &str = include_str!("../fixtures/query_files.json");

    #[tokio::test]
    async fn published_file_details_request_and_models() {
        let http = FakeHttp::ok(DETAILS);
        let api = SteamWebApi::new(http.clone());
        let response = api.get_published_file_details(&[880_454_836, 2_886_779_102, 880_454_836, 1]).await.unwrap();

        let requests = http.requests.lock().unwrap();
        let (url, form, timeout) = &requests[0];
        assert_eq!(url, "https://api.steampowered.com/ISteamRemoteStorage/GetPublishedFileDetails/v1/");
        assert_eq!(*timeout, Duration::from_secs(60));
        let form: Vec<(&str, &str)> = form.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        assert_eq!(
            form,
            [
                ("itemcount", "3"),
                ("publishedfileids[0]", "880454836"),
                ("publishedfileids[1]", "2886779102"),
                ("publishedfileids[2]", "1"),
            ]
        );

        assert_eq!(response.result, 1);
        assert_eq!(response.resultcount, 3);
        let pippi = &response.publishedfiledetails[0];
        assert_eq!(pippi.published_file_id, 880_454_836);
        assert_eq!(pippi.consumer_app_id, 440_900);
        assert_eq!(pippi.creator_app_id, 440_900);
        assert_eq!(pippi.file_size, 12_345_678);
        assert_eq!(pippi.manifest_id(), Some(4_428_164_934_190_553_021));
        assert_eq!(pippi.title, "Pippi - User & Server Management");
        assert_eq!(pippi.time_updated, 1_763_000_000);
        assert_eq!(pippi.preview_url, "https://images.steamusercontent.com/ugc/pippi.png");
        assert_eq!(pippi.tag_names(), ["legacy"]);
        assert_eq!(pippi.lifetime_subscriptions, 401_234);

        let enhanced = &response.publishedfiledetails[1];
        assert_eq!(enhanced.file_size, 2048, "file_size as a number works too");
        assert_eq!(enhanced.tag_names(), ["Enhanced"], "blank tags are left out");

        let gone = &response.publishedfiledetails[2];
        assert_eq!(gone.published_file_id, 1);
        assert_eq!(gone.result, 9);
        assert_eq!(gone.manifest_id(), None);
        assert!(gone.title.is_empty());
    }

    #[tokio::test]
    async fn failures_give_no_result() {
        let not_ok = FakeHttp::new(Ok(HttpResponse { status: 503, body: b"<html>busy</html>".to_vec() }));
        let response = SteamWebApi::new(not_ok).get_published_file_details(&[1]).await.unwrap();
        assert!(response.publishedfiledetails.is_empty());

        let no_response = FakeHttp::ok(r#"{"response": null}"#);
        assert_eq!(
            SteamWebApi::new(no_response).get_published_file_details(&[1]).await.unwrap(),
            PublishedFilesResponse::default()
        );

        let html = FakeHttp::ok("<html>maintenance</html>");
        let err = SteamWebApi::new(html).get_published_file_details(&[1]).await.unwrap_err();
        assert!(matches!(err, WebApiError::Json(_)));

        let down = FakeHttp::new(Err("timed out".into()));
        let err = SteamWebApi::new(down).get_published_file_details(&[1]).await.unwrap_err();
        assert!(matches!(err, WebApiError::Http(_)));
    }

    #[tokio::test]
    async fn collection_details() {
        let http = FakeHttp::ok(COLLECTION);
        let response = SteamWebApi::new(http.clone()).get_collection_details(&[3_000_000_001]).await.unwrap();
        let requests = http.requests.lock().unwrap();
        assert_eq!(requests[0].0, "https://api.steampowered.com/ISteamRemoteStorage/GetCollectionDetails/v1/");
        assert_eq!(requests[0].1[0], ("collectioncount".to_string(), "1".to_string()));
        assert_eq!(requests[0].1[1], ("publishedfileids[0]".to_string(), "3000000001".to_string()));
        assert_eq!(response.collectiondetails.len(), 1);
        let collection = &response.collectiondetails[0];
        assert_eq!(collection.publishedfileid, "3000000001");
        assert_eq!(collection.child_ids().unwrap(), [880_454_836, 2_886_779_102]);
        assert_eq!(collection.children[0].sortorder, 1);
    }

    #[tokio::test]
    async fn query_files_arguments_and_models() {
        let http = FakeHttp::ok(QUERY);
        let mut query = QueryFilesQuery::new("KEY");
        query.app_id = 440_900;
        query.search_text = "pippi".into();
        query.num_per_page = 20;
        query.page = 1;
        query.return_tags = true;
        query.query_type = query_type::RANKED_BY_TEXT_SEARCH;
        let response = SteamWebApi::new(http.clone()).query_files(&query).await.unwrap();

        let requests = http.requests.lock().unwrap();
        assert_eq!(requests[0].0, "https://api.steampowered.com/IPublishedFileService/QueryFiles/v1/");
        assert_eq!(requests[0].2, Duration::from_secs(15));
        let args: std::collections::HashMap<_, _> = requests[0].1.iter().cloned().collect();
        assert_eq!(args["key"], "KEY");
        assert_eq!(args["appid"], "440900");
        assert_eq!(args["search_text"], "pippi");
        assert_eq!(args["numperpage"], "20");
        assert_eq!(args["query_type"], "12");
        assert_eq!(args["return_tags"], "true");
        assert_eq!(args["strip_description_bbcode"], "true");
        assert_eq!(args["filetype"], "0");

        assert_eq!(response.total, 42);
        let first = &response.publishedfiledetails[0];
        assert_eq!(first.publishedfileid, 880_454_836);
        assert_eq!(first.consumer_appid, 440_900);
        assert_eq!(first.vote_data.votes_up, 1500);
        assert_eq!(first.file_size, 12_345_678);
        assert!(first.can_subscribe);
        assert_eq!(first.tags[0].tag, "legacy");
    }

    #[test]
    fn urls() {
        assert_eq!(make_url("h", "I", "M", 2), "https://h/I/M/v2/");
        assert_eq!(workshop_page_url(42), "https://steamcommunity.com/sharedfiles/filedetails/?id=42");
    }
}
