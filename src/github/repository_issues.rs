//! One bounded issue-only connection page, in creation order.
mod legacy;
pub(crate) use legacy::replay as replay_legacy;

use std::collections::HashSet;

use serde::Deserialize;
use serde_json::json;

use crate::auth::token::Pat;
use crate::domain::{
    error::{GitHubError, RateLimitKind, RetryAfter},
    profile::{GraphqlErrorKind, ProfileError},
    repository::{RepositoryError, RepositoryIdentity},
    work_item::{RowAuthor, RowLabel, RowMetadata},
};
use crate::github::{
    client::GitHubClient,
    profile::graphql::{ProfileLimits, run_query},
    repository::invalid_response,
};
use crate::network::cancel::CancellationToken;

const PER_PAGE: usize = 30;
const PREVIOUS_QUERY: &str = "query RepositoryIssueList($owner: String!, $name: String!, $states: [IssueState!]!, $first: Int!, $after: String) {
  repository(owner: $owner, name: $name) {
    fullDatabaseId
    issues(states: $states, orderBy: {field: CREATED_AT, direction: DESC}, first: $first, after: $after) {
      nodes { number title state updatedAt }
      pageInfo { hasNextPage endCursor }
      totalCount
    }
  }
}";
const QUERY: &str = "query RepositoryIssueList($owner: String!, $name: String!, $states: [IssueState!]!, $first: Int!, $after: String) {
  repository(owner: $owner, name: $name) {
    fullDatabaseId
    issues(states: $states, orderBy: {field: CREATED_AT, direction: DESC}, first: $first, after: $after) {
      nodes {
        number title state updatedAt stateReason author { login }
        labels(first: 3) { nodes { name color } totalCount }
        comments { totalCount }
      }
      pageInfo { hasNextPage endCursor }
      totalCount
    }
  }
}";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum IssueFilter {
    #[default]
    Open,
    Closed,
}

impl IssueFilter {
    pub(crate) fn value(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Closed => "closed",
        }
    }

    fn state(self) -> &'static str {
        match self {
            Self::Open => "OPEN",
            Self::Closed => "CLOSED",
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct IssueCursor {
    repository: RepositoryIdentity,
    filter: IssueFilter,
    endpoint: String,
    after: String,
    page: usize,
}

impl IssueCursor {
    pub(crate) fn page(&self) -> usize {
        self.page
    }

    pub(crate) fn after(&self) -> &str {
        &self.after
    }
}

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct IssueRow {
    pub number: u64,
    pub title: String,
    #[serde(default, alias = "updatedAt")]
    pub updated_at: String,
    #[serde(default)]
    pub state_reason: Option<String>,
    #[serde(flatten)]
    pub metadata: RowMetadata,
}

#[derive(Debug)]
pub(crate) struct IssuePage {
    pub rows: Vec<IssueRow>,
    pub next: Option<IssueCursor>,
    pub partial: bool,
    pub total_count: Option<u64>,
}

#[derive(Deserialize)]
struct Response {
    repository: Option<Repository>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Repository {
    full_database_id: String,
    issues: Connection,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Connection {
    nodes: Vec<Node>,
    page_info: PageInfo,
    total_count: u64,
}

#[derive(Deserialize)]
struct Node {
    state: String,
    #[serde(rename = "stateReason")]
    state_reason: Option<String>,
    author: Option<RowAuthor>,
    labels: Option<Labels>,
    comments: Option<Count>,
    #[serde(flatten)]
    row: IssueRow,
}

#[derive(Deserialize)]
struct Labels {
    nodes: Option<Vec<Option<RowLabel>>>,
    #[serde(rename = "totalCount")]
    total_count: Option<u64>,
}

#[derive(Deserialize)]
struct Count {
    #[serde(rename = "totalCount")]
    total_count: Option<u64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PageInfo {
    has_next_page: bool,
    end_cursor: Option<String>,
}

pub(crate) async fn fetch(
    client: &GitHubClient,
    token: &Pat,
    repository: &RepositoryIdentity,
    filter: IssueFilter,
    cursor: Option<&IssueCursor>,
    cancel: CancellationToken,
) -> Result<IssuePage, RepositoryError> {
    fetch_projection(client, token, repository, filter, cursor, QUERY, cancel).await
}

pub(crate) async fn replay_previous(
    client: &GitHubClient,
    token: &Pat,
    repository: &RepositoryIdentity,
    filter: IssueFilter,
    cursor: Option<&IssueCursor>,
    cancel: CancellationToken,
) -> Result<IssuePage, RepositoryError> {
    fetch_projection(
        client,
        token,
        repository,
        filter,
        cursor,
        PREVIOUS_QUERY,
        cancel,
    )
    .await
}

async fn fetch_projection(
    client: &GitHubClient,
    token: &Pat,
    repository: &RepositoryIdentity,
    filter: IssueFilter,
    cursor: Option<&IssueCursor>,
    projection: &str,
    cancel: CancellationToken,
) -> Result<IssuePage, RepositoryError> {
    let endpoint = &client.config().base_url;
    if cursor.is_some_and(|cursor| {
        cursor.repository != *repository || cursor.filter != filter || cursor.endpoint != *endpoint
    }) {
        return Err(RepositoryError::InvalidInput {
            field: "issue cursor identity",
        });
    }
    let after = cursor.map(IssueCursor::after);
    let outcome = run_query(
        client,
        token,
        projection,
        &json!({
            "owner": repository.locator().owner(),
            "name": repository.locator().name(),
            "states": [filter.state()],
            "first": PER_PAGE,
            "after": after,
        }),
        &ProfileLimits {
            response_bytes: 256 * 1024,
            ..Default::default()
        },
        cancel,
    )
    .await
    .map_err(|error| match error {
        ProfileError::GitHub(error) => error.into(),
        ProfileError::LimitExceeded { limit, .. } => GitHubError::ResponseTooLarge { limit }.into(),
        ProfileError::RedirectNotFollowed { status } => {
            GitHubError::UnexpectedStatus { status }.into()
        }
        _ => invalid_response("invalid issues connection response"),
    })?;
    if let Some(first) = outcome.errors.first() {
        let error = outcome
            .errors
            .iter()
            .find(|error| {
                matches!(
                    error.kind,
                    GraphqlErrorKind::Unauthorized
                        | GraphqlErrorKind::Forbidden
                        | GraphqlErrorKind::NotFound
                        | GraphqlErrorKind::SsoRequired { .. }
                )
            })
            .unwrap_or(first);
        return Err(match &error.kind {
            GraphqlErrorKind::Unauthorized => GitHubError::Unauthorized.into(),
            GraphqlErrorKind::Forbidden => GitHubError::Forbidden.into(),
            GraphqlErrorKind::NotFound => GitHubError::NotFound.into(),
            GraphqlErrorKind::SsoRequired { authorization_url } => GitHubError::SsoRequired {
                authorization_url: authorization_url.clone(),
            }
            .into(),
            GraphqlErrorKind::RateLimitPrimary | GraphqlErrorKind::RateLimitSecondary => {
                GitHubError::RateLimited {
                    retry: RetryAfter {
                        kind: if error.kind == GraphqlErrorKind::RateLimitPrimary {
                            RateLimitKind::Primary
                        } else {
                            RateLimitKind::Secondary
                        },
                        seconds: None,
                    },
                }
                .into()
            }
            GraphqlErrorKind::Unknown => invalid_response("incomplete issues connection response"),
        });
    }
    let Response { repository: result } = serde_json::from_value(outcome.data.unwrap_or_default())
        .map_err(|_| invalid_response("invalid issues connection response"))?;
    let result = result.ok_or(GitHubError::NotFound)?;
    if result.full_database_id.parse::<u64>() != Ok(repository.id())
        || result.issues.nodes.len() > PER_PAGE
    {
        return Err(invalid_response(
            "invalid issues connection identity or size",
        ));
    }
    let mut rows = Vec::new();
    let mut seen = HashSet::new();
    for node in result.issues.nodes {
        if node.row.number == 0 || node.state != filter.state() {
            return Err(invalid_response("invalid repository issue number or state"));
        }
        if seen.insert(node.row.number) {
            let mut row = node.row;
            row.state_reason = node.state_reason;
            row.metadata = RowMetadata {
                author: node.author,
                comments: node.comments.and_then(|count| count.total_count),
                label_count: node.labels.as_ref().and_then(|labels| labels.total_count),
                labels: node
                    .labels
                    .and_then(|labels| labels.nodes)
                    .map(|labels| labels.into_iter().flatten().collect()),
            };
            rows.push(row);
        }
    }
    if result.issues.total_count < rows.len() as u64
        || (cursor.is_none() && rows.is_empty() && result.issues.total_count != 0)
    {
        return Err(invalid_response("inconsistent issues connection count"));
    }
    let info = result.issues.page_info;
    let next = if info.has_next_page {
        let after = info
            .end_cursor
            .filter(|value| !value.is_empty() && Some(value.as_str()) != after && !rows.is_empty())
            .ok_or_else(|| invalid_response("invalid issues connection continuation"))?;
        Some(IssueCursor {
            repository: repository.clone(),
            filter,
            endpoint: endpoint.clone(),
            after,
            page: cursor
                .map_or(1, IssueCursor::page)
                .checked_add(1)
                .ok_or_else(|| invalid_response("issue pagination overflow"))?,
        })
    } else {
        None
    };
    Ok(IssuePage {
        rows,
        next,
        partial: false,
        total_count: Some(result.issues.total_count),
    })
}

#[cfg(test)]
mod tests;
