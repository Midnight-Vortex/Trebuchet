//! Workshop search (port of `Steam.QueryWorkshopSearch`, `Steam3Session.QueryPublishedFileSearch` of the
//! DepotDownloader fork, `Trebuchet/ViewModels/WorkshopSearchViewModel.cs` and `WorkshopSearchResult.cs`).
//!
//! The search runs over the Steam connection (`PublishedFile.QueryFiles#1`) for the Live client app, 20 results
//! per page, ranked by text search, with the tags of each result. Steam filters by the required and excluded tags;
//! the results are filtered again here as a safety net, also by the compatibility with the edition.

use crate::cm::{CmError, SteamCm};
use crate::webapi::workshop_page_url;
use steamroom::generated::{CPublishedFileQueryFilesRequest, CPublishedFileQueryFilesResponse, PublishedFileDetails};
use tracing::{info, warn};
use trebuchet_core::GameEdition;
use trebuchet_core::constants::APP_ID_LIVE_CLIENT;
use trebuchet_core::workshop::{excluded_tag, is_mod_compatible};

/// Results per page (`WorkshopSearchViewModel`).
pub const RESULTS_PER_PAGE: u32 = 20;
/// `filetype` of the search: items ready to use (`k_PFI_MatchingFileType_Items_ReadyToUse`).
pub const FILE_TYPE_ITEMS_READY_TO_USE: u32 = 18;
/// `EPublishedFileQueryType.RankedByTextSearch`.
pub const QUERY_RANKED_BY_TEXT_SEARCH: u32 = 12;

/// One search (`QueryWorkshopSearch` arguments).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkshopSearchRequest {
    pub app_id: u32,
    pub search_text: String,
    pub per_page: u32,
    /// First page is 1.
    pub page: u32,
    /// Tags separated by `,` or `;`; every one must be present.
    pub required_tags: Option<String>,
    /// Tags separated by `,` or `;`; none may be present.
    pub excluded_tags: Option<String>,
    /// Drop results that are wrong for this edition (`Constants.IsWorkshopModCompatible`).
    pub edition: Option<GameEdition>,
}

impl WorkshopSearchRequest {
    /// The search of the workshop window for an edition (`WorkshopSearchViewModel.Search`): Live client app,
    /// 20 per page, no required tag, the excluded tag of the edition.
    pub fn for_edition(edition: GameEdition, search_text: impl Into<String>, page: u32) -> Self {
        Self {
            app_id: APP_ID_LIVE_CLIENT,
            search_text: search_text.into(),
            per_page: RESULTS_PER_PAGE,
            page: page.max(1),
            required_tags: None,
            excluded_tags: Some(excluded_tag(edition).to_string()),
            edition: Some(edition),
        }
    }

    /// `CPublishedFile_QueryFiles_Request` as `Steam3Session.QueryPublishedFileSearch` builds it.
    pub fn to_proto(&self) -> CPublishedFileQueryFilesRequest {
        CPublishedFileQueryFilesRequest {
            appid: Some(self.app_id),
            page: Some(self.page),
            filetype: Some(FILE_TYPE_ITEMS_READY_TO_USE),
            numperpage: Some(self.per_page),
            search_text: Some(self.search_text.clone()),
            strip_description_bbcode: Some(true),
            return_details: Some(true),
            return_vote_data: Some(true),
            return_short_description: Some(true),
            return_tags: Some(true),
            match_all_tags: Some(true),
            query_type: Some(QUERY_RANKED_BY_TEXT_SEARCH),
            requiredtags: self.required_tags.as_deref().map(split_tags).unwrap_or_default(),
            excludedtags: self.excluded_tags.as_deref().map(split_tags).unwrap_or_default(),
            ..Default::default()
        }
    }
}

/// One result row (`WorkshopSearchResult`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkshopSearchResult {
    /// `consumer_appid`.
    pub app_id: u32,
    pub creator_id: u64,
    /// `time_updated`, seconds since 1970 (UTC).
    pub last_update: u64,
    pub published_file_id: u64,
    pub short_description: String,
    pub preview_url: String,
    pub size: u64,
    pub subscriptions: u32,
    pub title: String,
    pub votes_down: u32,
    pub votes_up: u32,
    pub tags: Vec<String>,
}

impl WorkshopSearchResult {
    /// The row of a search result (`new WorkshopSearchResult(PublishedFileDetails)`).
    pub fn from_details(file: &PublishedFileDetails) -> Self {
        let (votes_up, votes_down) =
            file.vote_data.as_ref().map_or((0, 0), |v| (v.votes_up.unwrap_or(0), v.votes_down.unwrap_or(0)));
        Self {
            app_id: file.consumer_appid.unwrap_or(0),
            creator_id: file.creator.unwrap_or(0),
            last_update: u64::from(file.time_updated.unwrap_or(0)),
            published_file_id: file.publishedfileid.unwrap_or(0),
            short_description: file.short_description.clone().unwrap_or_default(),
            preview_url: file.preview_url.clone().unwrap_or_default(),
            size: file.file_size.unwrap_or(0),
            subscriptions: file.subscriptions.unwrap_or(0),
            title: file.title.clone().unwrap_or_default(),
            votes_down,
            votes_up,
            tags: tag_names(file),
        }
    }

    /// "Open web page" (`Constants.SteamWorkshopURL`).
    pub fn web_url(&self) -> String {
        workshop_page_url(self.published_file_id)
    }
}

/// One page of results.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkshopSearchPage {
    pub page: u32,
    /// Number of matches Steam reported (before the filters here).
    pub total: u32,
    /// `max(ceil(total / per page), 1)`.
    pub max_page: u32,
    pub results: Vec<WorkshopSearchResult>,
    /// Results dropped by the tag filter or the edition check.
    pub filtered_out: usize,
}

/// `SplitWorkshopTags`: separated by `,` or `;`, trimmed, without empty entries.
pub fn split_tags(tags: &str) -> Vec<String> {
    tags.split([',', ';']).map(str::trim).filter(|t| !t.is_empty()).map(String::from).collect()
}

/// `WorkshopSearchViewModel`: `Math.Max((int)Math.Ceiling(total / 20.0), 1)`.
pub fn max_page(total: u32, per_page: u32) -> u32 {
    total.div_ceil(per_page.max(1)).max(1)
}

fn tag_names(file: &PublishedFileDetails) -> Vec<String> {
    file.tags.iter().filter_map(|t| t.tag.clone()).filter(|t| !t.trim().is_empty()).collect()
}

/// `WorkshopFilePassesTagFilter`: rows without tags pass (Steam filtered them already); otherwise the required tag
/// must be one of the tags and the excluded tag none of them (case-insensitive).
pub fn passes_tag_filter(file: &PublishedFileDetails, required: Option<&str>, excluded: Option<&str>) -> bool {
    if file.tags.is_empty() {
        return true;
    }
    let has = |wanted: &str| file.tags.iter().any(|t| t.tag.as_deref().is_some_and(|t| t.eq_ignore_ascii_case(wanted)));
    if let Some(required) = required.filter(|r| !r.is_empty())
        && !has(required)
    {
        return false;
    }
    if let Some(excluded) = excluded.filter(|e| !e.is_empty())
        && has(excluded)
    {
        return false;
    }
    true
}

/// Filters a Steam answer and turns it into a page.
pub fn page_from_response(
    request: &WorkshopSearchRequest,
    response: CPublishedFileQueryFilesResponse,
) -> WorkshopSearchPage {
    let total = response.total.unwrap_or(0);
    let before = response.publishedfiledetails.len();
    let results: Vec<WorkshopSearchResult> = response
        .publishedfiledetails
        .iter()
        .filter(|f| passes_tag_filter(f, request.required_tags.as_deref(), request.excluded_tags.as_deref()))
        .filter(|f| {
            request.edition.is_none_or(|edition| {
                is_mod_compatible(edition, &tag_names(f), f.consumer_appid.unwrap_or(0), f.title.as_deref())
            })
        })
        .map(WorkshopSearchResult::from_details)
        .collect();
    let filtered_out = before - results.len();
    if filtered_out > 0 {
        info!(
            "Filtered {filtered_out} workshop results by tags (required={}, excluded={})",
            request.required_tags.as_deref().unwrap_or("-"),
            request.excluded_tags.as_deref().unwrap_or("-")
        );
    }
    WorkshopSearchPage { page: request.page, total, max_page: max_page(total, request.per_page), results, filtered_out }
}

/// Runs a search (`Steam.QueryWorkshopSearch`).
pub async fn search(cm: &dyn SteamCm, request: &WorkshopSearchRequest) -> Result<WorkshopSearchPage, CmError> {
    info!(
        search = %request.search_text,
        page = request.page,
        per_page = request.per_page,
        required = request.required_tags.as_deref().unwrap_or(""),
        excluded = request.excluded_tags.as_deref().unwrap_or(""),
        "Begin workshop search"
    );
    match cm.query_files(request.to_proto()).await {
        Ok(response) => Ok(page_from_response(request, response)),
        Err(e) => {
            warn!("Workshop search failed: {e}");
            Err(e)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cm::fake::{FakeCm, details};

    fn row(id: u64, title: &str, tags: &[&str]) -> PublishedFileDetails {
        PublishedFileDetails {
            title: Some(title.into()),
            consumer_appid: Some(440_900),
            time_updated: Some(1_700_000_000),
            file_size: Some(1234),
            subscriptions: Some(9),
            vote_data: Some(steamroom::generated::published_file_details::VoteData {
                votes_up: Some(5),
                votes_down: Some(1),
                ..Default::default()
            }),
            ..details(id, tags)
        }
    }

    #[test]
    fn request_like_the_fork() {
        let request = WorkshopSearchRequest::for_edition(GameEdition::Enhanced, "thralls", 0);
        assert_eq!(request.page, 1);
        let proto = request.to_proto();
        assert_eq!(proto.appid, Some(440_900));
        assert_eq!(proto.numperpage, Some(20));
        assert_eq!(proto.filetype, Some(18));
        assert_eq!(proto.query_type, Some(12));
        assert_eq!(proto.search_text.as_deref(), Some("thralls"));
        assert_eq!(proto.return_tags, Some(true));
        assert_eq!(proto.match_all_tags, Some(true));
        assert!(proto.requiredtags.is_empty());
        assert_eq!(proto.excludedtags, ["legacy"]);
        let legacy = WorkshopSearchRequest::for_edition(GameEdition::Legacy, "", 3).to_proto();
        assert_eq!(legacy.excludedtags, ["Enhanced"]);
        assert_eq!(legacy.page, Some(3));
        assert_eq!(split_tags(" a, b;;c ,"), ["a", "b", "c"]);
    }

    #[test]
    fn pages() {
        assert_eq!(max_page(0, 20), 1);
        assert_eq!(max_page(20, 20), 1);
        assert_eq!(max_page(21, 20), 2);
        assert_eq!(max_page(5, 0), 5);
    }

    #[tokio::test]
    async fn filters_by_tags_and_edition() {
        let cm = FakeCm::online();
        *cm.query.lock().unwrap() = Some(Ok(CPublishedFileQueryFilesResponse {
            total: Some(41),
            publishedfiledetails: vec![
                row(1, "Pippi", &["legacy"]),
                row(2, "Emberlight", &["Enhanced", "Building"]),
                row(3, "Untagged Enhanced port", &[]),
                row(4, "Untagged", &[]),
            ],
            next_cursor: None,
        }));

        let enhanced = WorkshopSearchRequest::for_edition(GameEdition::Enhanced, "x", 2);
        let page = search(&cm, &enhanced).await.unwrap();
        assert_eq!(page.results.iter().map(|r| r.published_file_id).collect::<Vec<_>>(), [2, 3, 4]);
        assert_eq!((page.total, page.max_page, page.page, page.filtered_out), (41, 3, 2, 1));
        let first = &page.results[0];
        assert_eq!(first.tags, ["Enhanced", "Building"]);
        assert_eq!((first.votes_up, first.votes_down, first.size, first.subscriptions), (5, 1, 1234, 9));
        assert_eq!(first.web_url(), "https://steamcommunity.com/sharedfiles/filedetails/?id=2");

        let legacy = WorkshopSearchRequest::for_edition(GameEdition::Legacy, "x", 1);
        let page = search(&cm, &legacy).await.unwrap();
        // Emberlight is tagged Enhanced, the untagged port says so in its title.
        assert_eq!(page.results.iter().map(|r| r.published_file_id).collect::<Vec<_>>(), [1, 4]);

        let plain = WorkshopSearchRequest { edition: None, excluded_tags: None, ..legacy.clone() };
        assert_eq!(search(&cm, &plain).await.unwrap().results.len(), 4);
        let required = WorkshopSearchRequest { required_tags: Some("building".into()), ..plain };
        let ids: Vec<u64> = search(&cm, &required).await.unwrap().results.iter().map(|r| r.published_file_id).collect();
        assert_eq!(ids, [2, 3, 4], "untagged rows are trusted to the server-side filter");

        assert_eq!(cm.query_calls.lock().unwrap().len(), 4);
        *cm.query.lock().unwrap() = Some(Err(CmError::Failed { request: "q".into(), reason: "down".into() }));
        assert!(search(&cm, &legacy).await.is_err());
    }
}
