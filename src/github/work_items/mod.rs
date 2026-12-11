//! One bounded Search page per call, with shared network/error/header primitives.
use crate::auth::token::Pat;
use crate::domain::error::GitHubError;
use crate::domain::work_item::*;
use crate::github::{
    client::GitHubClient,
    error::classify_transport,
    headers::{parse_link_next, parse_link_relation, parse_sso_header},
};
use crate::network::cancel::CancellationToken;
use reqwest::Url;
use serde::Deserialize;
use std::{collections::HashSet, time::SystemTime};

#[derive(Debug, Clone)]
pub struct WorkItemLimits {
    pub per_page: u32,
    pub response_bytes: usize,
}
impl Default for WorkItemLimits {
    fn default() -> Self {
        Self {
            per_page: 30,
            response_bytes: 4 * 1024 * 1024,
        }
    }
}
#[derive(Deserialize)]
struct Response {
    total_count: u64,
    incomplete_results: bool,
    items: Vec<RawItem>,
}
#[derive(Deserialize)]
struct RawItem {
    id: u64,
    number: u64,
    title: String,
    state: String,
    #[serde(default)]
    updated_at: String,
    repository_url: String,
    pull_request: Option<PullRequest>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    state_reason: Option<String>,
    #[serde(flatten)]
    metadata: RowMetadata,
}
#[derive(Deserialize)]
struct PullRequest {
    #[serde(default, deserialize_with = "merge_status")]
    merged_at: MergeStatus,
}
#[derive(Default)]
enum MergeStatus {
    #[default]
    Unknown,
    Unmerged,
    Merged(String),
}
fn merge_status<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<MergeStatus, D::Error> {
    Ok(match Option::<String>::deserialize(deserializer)? {
        Some(value) if !value.trim().is_empty() => MergeStatus::Merged(value),
        Some(_) => MergeStatus::Unknown,
        None => MergeStatus::Unmerged,
    })
}

fn linked_page(
    client: &GitHubClient,
    link: &str,
    source: &Url,
    verify_query: bool,
) -> Result<u32, PartialReason> {
    if !client.url_is_trusted(link) {
        return Err(PartialReason::UntrustedPagination);
    }
    let target = Url::parse(link).map_err(|_| PartialReason::InvalidPagination)?;
    if target.path() != source.path()
        || !target.username().is_empty()
        || target.password().is_some()
        || target.fragment().is_some()
    {
        return Err(PartialReason::InvalidPagination);
    }
    let mut seen = HashSet::new();
    let mut page = None;
    for (name, value) in target.query_pairs() {
        if (name == "page" || verify_query) && !seen.insert(name.clone()) {
            return Err(PartialReason::InvalidPagination);
        }
        if name == "page" {
            page = value.parse::<u32>().ok();
        } else if verify_query
            && !source.query_pairs().any(|(expected_name, expected_value)| {
                name == expected_name && value == expected_value
            })
        {
            return Err(PartialReason::InvalidPagination);
        }
    }
    page.filter(|page| *page > 0)
        .ok_or(PartialReason::InvalidPagination)
}

#[cfg(test)]
pub async fn fetch_page(
    client: &GitHubClient,
    pat: &Pat,
    query: &WorkItemQuery,
    cursor: Option<&WorkItemCursor>,
    limits: &WorkItemLimits,
    cancel: CancellationToken,
) -> Result<WorkItemPage, WorkItemError> {
    fetch_page_with_rate_limit(client, pat, query, cursor, limits, cancel)
        .await
        .map(|(page, _)| page)
}

/// Classify a Search response, honouring the actual quota reset when GitHub sends no explicit
/// `Retry-After`. An explicit `Retry-After` still wins; a low remaining count alone never delays
/// the user's own reads.
fn classify_search_response(
    response: &crate::network::transport::HttpResponse,
) -> Option<GitHubError> {
    let error = super::search::response_error(response)?;
    let GitHubError::RateLimited { retry } = &error else {
        return Some(error);
    };
    if retry.seconds.is_some() || retry.kind != crate::domain::error::RateLimitKind::Primary {
        return Some(error);
    }
    // Only an exhausted primary bucket owns the reset timestamp. A secondary throttle can arrive
    // while the primary bucket still has quota, and its reset must not shorten the server's wait.
    let rate = response.rate_limit();
    if rate.remaining != Some(0) {
        return Some(error);
    }
    let Some(reset) = rate.reset else {
        return Some(error);
    };
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let seconds = u32::try_from(reset.saturating_sub(now))
        .unwrap_or(u32::MAX)
        .max(1);
    Some(GitHubError::RateLimited {
        retry: crate::domain::error::RetryAfter {
            seconds: Some(seconds),
            ..retry.clone()
        },
    })
}

pub(crate) async fn fetch_page_with_rate_limit(
    client: &GitHubClient,
    pat: &Pat,
    query: &WorkItemQuery,
    cursor: Option<&WorkItemCursor>,
    limits: &WorkItemLimits,
    cancel: CancellationToken,
) -> Result<(WorkItemPage, crate::network::transport::RateLimitHeaders), WorkItemError> {
    if !(1..=100).contains(&limits.per_page) || limits.response_bytes == 0 {
        return Err(WorkItemError::InvalidInput {
            field: "search limits",
        });
    }
    let endpoint = format!("{}search/issues", client.config().base_url);
    let mut url =
        Url::parse(&endpoint).map_err(|_| WorkItemError::InvalidInput { field: "API base" })?;
    if !client.url_is_trusted(url.as_str()) {
        return Err(WorkItemError::InvalidInput {
            field: "API origin",
        });
    }
    let page = if let Some(cursor) = cursor {
        if cursor.query != *query || cursor.per_page != limits.per_page || cursor.origin != endpoint
        {
            return Err(WorkItemError::InvalidInput {
                field: "cursor identity",
            });
        }
        cursor.page
    } else {
        1
    };
    if page == 0 || u64::from(page - 1) * u64::from(limits.per_page) >= 1000 {
        return Err(WorkItemError::InvalidInput {
            field: "search result limit",
        });
    }
    if cancel.is_cancelled() {
        return Err(GitHubError::Cancelled.into());
    }
    url.query_pairs_mut()
        .append_pair("q", &query.expression())
        .append_pair("sort", "updated")
        .append_pair("order", "desc")
        .append_pair("per_page", &limits.per_page.to_string())
        .append_pair("page", &page.to_string());
    let response = client
        .transport()
        .execute_bounded(
            client.build_get(url.as_str(), pat),
            cancel.clone(),
            limits.response_bytes,
        )
        .await
        .map_err(classify_transport)?;
    let classified = classify_search_response(&response);
    if cancel.is_cancelled() {
        return Err(GitHubError::Cancelled.into());
    }
    if response.body.len() > limits.response_bytes {
        return Err(GitHubError::ResponseTooLarge {
            limit: limits.response_bytes,
        }
        .into());
    }
    if let Some(error) = classified {
        return Err(error.into());
    }
    if response.status != 200 {
        return Err(GitHubError::UnexpectedStatus {
            status: response.status,
        }
        .into());
    }
    let raw: Response =
        serde_json::from_str(&response.body).map_err(|error| GitHubError::Parse {
            message: error.to_string(),
        })?;
    if raw.items.len() > limits.per_page as usize {
        return Err(WorkItemError::InvalidResponse {
            message: "oversized search page".into(),
        });
    }
    let mut partial = Vec::new();
    if raw.incomplete_results {
        partial.push(PartialReason::IncompleteResults);
    }
    if raw.total_count > 1000 {
        partial.push(PartialReason::ResultLimit);
    }
    if let Some(organizations) = parse_sso_header(response.header("x-github-sso")) {
        partial.push(PartialReason::SsoPartial { organizations });
    }
    let link = response.header("link");
    let cursor = |page| WorkItemCursor {
        query: query.clone(),
        page,
        per_page: limits.per_page,
        origin: endpoint.clone(),
    };
    let search_pages = 1000_u32.div_ceil(limits.per_page);
    let next = match parse_link_next(link) {
        Some(target) => match linked_page(client, &target, &url, false) {
            Ok(next) if next <= page => {
                partial.push(PartialReason::PaginationCycle);
                None
            }
            Ok(next) if next != page + 1 => {
                partial.push(PartialReason::InvalidPagination);
                None
            }
            Ok(next) if next > search_pages => {
                if !partial.contains(&PartialReason::ResultLimit) {
                    partial.push(PartialReason::ResultLimit);
                }
                None
            }
            Ok(next) => Some(cursor(next)),
            Err(error) => {
                partial.push(error);
                None
            }
        },
        None => {
            if link.is_some_and(|header| header.contains("next")) {
                partial.push(PartialReason::InvalidPagination);
            }
            None
        }
    };
    let last = parse_link_relation(link, "last").and_then(|target| {
        match linked_page(client, &target, &url, true) {
            Ok(last)
                if next.as_ref().is_some_and(|next| last >= next.page())
                    && u64::from(last) <= raw.total_count.div_ceil(u64::from(limits.per_page)) =>
            {
                Some(cursor(last.min(search_pages)))
            }
            // A capped search can send a next/last link beyond its reachable window.
            Ok(last)
                if page == search_pages
                    && last >= page
                    && partial.contains(&PartialReason::ResultLimit) =>
            {
                None
            }
            Ok(_) => {
                partial.push(PartialReason::InvalidPagination);
                None
            }
            Err(error) => {
                partial.push(error);
                None
            }
        }
    });
    if next.is_none()
        && ((raw.items.is_empty() && raw.total_count > 0)
            || (raw.total_count.min(1000) > u64::from(page) * u64::from(limits.per_page)))
        && !partial.contains(&PartialReason::ResultLimit)
        && !partial.contains(&PartialReason::IncompleteResults)
    {
        partial.push(PartialReason::InvalidPagination);
    }
    let mut seen = HashSet::new();
    let mut items = Vec::new();
    let remaining = (1000 - (page - 1) * limits.per_page) as usize;
    if raw.items.len() > remaining && !partial.contains(&PartialReason::ResultLimit) {
        partial.push(PartialReason::ResultLimit);
    }
    for raw in raw.items.into_iter().take(remaining) {
        let kind = if raw.pull_request.is_some() {
            WorkItemKind::PullRequest
        } else {
            WorkItemKind::Issue
        };
        if kind != query.kind {
            return Err(WorkItemError::InvalidResponse {
                message: "search item kind differs from query".into(),
            });
        }
        let repo = Url::parse(&raw.repository_url).map_err(|_| WorkItemError::InvalidResponse {
            message: "repository URL".into(),
        })?;
        let base = Url::parse(&client.config().base_url)
            .map_err(|_| WorkItemError::InvalidInput { field: "API base" })?;
        let prefix = format!("{}repos/", base.path());
        let parts: Vec<_> = repo
            .path()
            .strip_prefix(&prefix)
            .unwrap_or("")
            .split('/')
            .collect();
        if !client.url_is_trusted(repo.as_str())
            || !repo.username().is_empty()
            || repo.password().is_some()
            || repo.query().is_some()
            || repo.fragment().is_some()
            || parts.len() != 2
            || parts.iter().any(|part| {
                part.is_empty()
                    || !part
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
                    || *part == "."
                    || *part == ".."
            })
        {
            return Err(WorkItemError::InvalidResponse {
                message: "untrusted repository identity".into(),
            });
        }
        let state = match raw.state.as_str() {
            "open" => ItemState::Open,
            "closed" => match raw.pull_request.as_ref().map(|pr| &pr.merged_at) {
                Some(MergeStatus::Merged(_)) => ItemState::Merged,
                Some(MergeStatus::Unknown) => ItemState::Unknown,
                Some(MergeStatus::Unmerged) | None => ItemState::Closed,
            },
            _ => ItemState::Unknown,
        };
        if seen.insert(raw.id) {
            items.push(WorkItem {
                id: raw.id,
                kind,
                number: raw.number,
                title: raw.title,
                repository: WorkRepository {
                    host: match base.host_str() {
                        Some("api.github.com") => "github.com",
                        other => other.unwrap_or_default(),
                    }
                    .into(),
                    owner: parts[0].into(),
                    name: parts[1].into(),
                },
                state,
                updated_at: raw.updated_at,
                draft: raw.draft,
                state_reason: raw.state_reason,
                merged_at: raw.pull_request.and_then(|pull| match pull.merged_at {
                    MergeStatus::Merged(time) => Some(time),
                    _ => None,
                }),
                metadata: raw.metadata,
            });
        }
    }
    Ok((
        WorkItemPage {
            query: query.clone(),
            page,
            items,
            total_count: raw.total_count,
            next,
            last: last.filter(|_| {
                partial
                    .iter()
                    .all(|reason| *reason == PartialReason::ResultLimit)
            }),
            partial,
            reusable: !response.prohibits_storage(),
        },
        response.rate_limit(),
    ))
}

#[cfg(test)]
mod tests;
