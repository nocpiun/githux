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

const BACKWARD_QUERY: &str = "query RepositoryIssueList($owner: String!, $name: String!, $states: [IssueState!]!, $last: Int!, $before: String) {
  repository(owner: $owner, name: $name) {
    fullDatabaseId
    issues(states: $states, orderBy: {field: CREATED_AT, direction: DESC}, last: $last, before: $before) {
      nodes {
        number title state updatedAt stateReason author { login }
        labels(first: 3) { nodes { name color } totalCount }
        comments { totalCount }
      }
      pageInfo { hasPreviousPage startCursor }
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
    position: IssuePosition,
    page: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, serde::Serialize)]
pub(crate) enum IssuePosition {
    After(String),
    Before { cursor: String, count: u64 },
    Tail(u64),
}

impl IssueCursor {
    pub(crate) fn page(&self) -> usize {
        self.page
    }

    pub(crate) fn position(&self) -> &IssuePosition {
        &self.position
    }

    pub(crate) fn is_backward(&self) -> bool {
        !matches!(self.position, IssuePosition::After(_))
    }

    fn at(&self, page: usize, position: IssuePosition) -> Self {
        Self {
            page,
            position,
            ..self.clone()
        }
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
    pub previous: Option<IssueCursor>,
    pub tail: Option<IssueCursor>,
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
    has_next_page: Option<bool>,
    end_cursor: Option<String>,
    has_previous_page: Option<bool>,
    start_cursor: Option<String>,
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
    let (after, before, expected_count, size) = match cursor.map(IssueCursor::position) {
        Some(IssuePosition::After(after)) => (Some(after.as_str()), None, None, PER_PAGE),
        Some(IssuePosition::Before { cursor, count }) => {
            (None, Some(cursor.as_str()), Some(*count), PER_PAGE)
        }
        Some(IssuePosition::Tail(count)) => {
            let size = ((*count - 1) % PER_PAGE as u64 + 1) as usize;
            (None, None, Some(*count), size)
        }
        None => (None, None, None, PER_PAGE),
    };
    let backward = cursor.is_some_and(IssueCursor::is_backward);
    let mut variables = json!({
        "owner": repository.locator().owner(),
        "name": repository.locator().name(),
        "states": [filter.state()],
    });
    let projection = if backward {
        variables["last"] = json!(size);
        variables["before"] = json!(before);
        BACKWARD_QUERY
    } else {
        variables["first"] = json!(size);
        variables["after"] = json!(after);
        projection
    };
    let outcome = run_query(
        client,
        token,
        projection,
        &variables,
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
        || result.issues.nodes.len() > size
    {
        return Err(invalid_response(
            "invalid issues connection identity or size",
        ));
    }
    if expected_count.is_some_and(|expected| expected != result.issues.total_count)
        || (backward && result.issues.nodes.len() != size)
    {
        return Err(RepositoryError::InvalidInput {
            field: "changed issue count",
        });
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
    let total = result.issues.total_count;
    let page = cursor.map_or(1, IssueCursor::page);
    let has_next = if backward {
        false
    } else {
        info.has_next_page
            .ok_or_else(|| invalid_response("missing issue continuation status"))?
    };
    let next = if has_next {
        let after = info
            .end_cursor
            .filter(|value| !value.is_empty() && Some(value.as_str()) != after && !rows.is_empty())
            .ok_or_else(|| invalid_response("invalid issues connection continuation"))?;
        Some(IssueCursor {
            repository: repository.clone(),
            filter,
            endpoint: endpoint.clone(),
            position: IssuePosition::After(after),
            page: page
                .checked_add(1)
                .ok_or_else(|| invalid_response("issue pagination overflow"))?,
        })
    } else {
        None
    };
    let previous = if let Some(cursor) = cursor.filter(|_| backward) {
        // Page one has a canonical first request, so only keep reverse cursors for page 2 onward.
        if page > 2 {
            let start = info
                .start_cursor
                .filter(|value| {
                    info.has_previous_page == Some(true)
                        && !value.is_empty()
                        && Some(value.as_str()) != before
                })
                .ok_or_else(|| invalid_response("invalid reverse issues continuation"))?;
            Some(cursor.at(
                page - 1,
                IssuePosition::Before {
                    cursor: start,
                    count: total,
                },
            ))
        } else {
            None
        }
    } else {
        None
    };
    let tail = next
        .as_ref()
        .filter(|_| cursor.is_none())
        .and_then(|cursor| {
            let last = usize::try_from(total.div_ceil(PER_PAGE as u64)).ok()?;
            (last >= 2).then(|| cursor.at(last, IssuePosition::Tail(total)))
        });
    Ok(IssuePage {
        rows,
        next,
        previous,
        tail,
        partial: false,
        total_count: Some(total),
    })
}

#[cfg(test)]
mod tests;
