//! One bounded issue-only connection page, in creation order.
mod legacy;
pub(crate) use legacy::replay as replay_legacy;

use std::collections::HashSet;

use serde::Deserialize;
use serde_json::json;

use crate::auth::token::Pat;
use crate::domain::{
    error::{GitHubError, RateLimitKind, RetryAfter},
    issue_detail::{PlanningStatus, PlanningStatusCategory},
    profile::{GraphqlErrorKind, ProfileError},
    repository::{RepositoryError, RepositoryIdentity},
    work_item::{IssueType, RowAuthor, RowLabel, RowMetadata},
};
use crate::github::{
    client::GitHubClient,
    profile::graphql::{ProfileLimits, run_list_query},
    repository::invalid_response,
};
use crate::network::cancel::CancellationToken;

const PER_PAGE: usize = 30;
const SEARCH_RESULT_CAP: u64 = 1_000;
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
const PREVIOUS_METADATA_QUERY: &str = "query RepositoryIssueList($owner: String!, $name: String!, $states: [IssueState!]!, $first: Int!, $after: String) {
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
const PREVIOUS_BACKWARD_QUERY: &str = "query RepositoryIssueList($owner: String!, $name: String!, $states: [IssueState!]!, $last: Int!, $before: String) {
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
struct IssueListProjection {
    current: &'static str,
    without_issue_type: &'static str,
}

impl IssueListProjection {
    fn select(&self, include_issue_type: bool) -> &'static str {
        if include_issue_type {
            self.current
        } else {
            self.without_issue_type
        }
    }
}

// Offline replay needs the exact query bytes used before the type field was added.
macro_rules! issue_list_projection {
    ($before:literal, $after:literal) => {
        IssueListProjection {
            current: concat!($before, "        issueType { name color }\n", $after),
            without_issue_type: concat!($before, $after),
        }
    };
}

const QUERY: IssueListProjection = issue_list_projection!("query RepositoryIssueList($owner: String!, $name: String!, $states: [IssueState!]!, $first: Int!, $after: String, $activeQuery: String!) {
  repository(owner: $owner, name: $name) {
    fullDatabaseId
    openIssues: issues(states: [OPEN]) { totalCount }
    closedIssues: issues(states: [CLOSED]) { totalCount }
    issues(states: $states, orderBy: {field: CREATED_AT, direction: DESC}, first: $first, after: $after) {
      nodes {
        number title state updatedAt stateReason
        status { id name category { key } }
", "        author { login }
        labels(first: 3) { nodes { name color } totalCount }
        comments { totalCount }
      }
      pageInfo { hasNextPage endCursor }
      totalCount
    }
  }
  activeIssues: search(type: ISSUE_ADVANCED, query: $activeQuery, first: 0) {
    issueCount
  }
}");

const BACKWARD_QUERY: IssueListProjection = issue_list_projection!("query RepositoryIssueList($owner: String!, $name: String!, $states: [IssueState!]!, $last: Int!, $before: String, $activeQuery: String!) {
  repository(owner: $owner, name: $name) {
    fullDatabaseId
    openIssues: issues(states: [OPEN]) { totalCount }
    closedIssues: issues(states: [CLOSED]) { totalCount }
    issues(states: $states, orderBy: {field: CREATED_AT, direction: DESC}, last: $last, before: $before) {
      nodes {
        number title state updatedAt stateReason
        status { id name category { key } }
", "        author { login }
        labels(first: 3) { nodes { name color } totalCount }
        comments { totalCount }
      }
      pageInfo { hasPreviousPage startCursor }
      totalCount
    }
  }
  activeIssues: search(type: ISSUE_ADVANCED, query: $activeQuery, first: 0) {
    issueCount
  }
}");

const ACTIVE_QUERY: IssueListProjection = issue_list_projection!("query RepositoryActiveIssueList($owner: String!, $name: String!, $activeQuery: String!, $first: Int!, $after: String) {
  repository(owner: $owner, name: $name) {
    fullDatabaseId
    openIssues: issues(states: [OPEN]) { totalCount }
    closedIssues: issues(states: [CLOSED]) { totalCount }
  }
  activeIssues: search(type: ISSUE_ADVANCED, query: $activeQuery, first: $first, after: $after) {
    issueCount
    pageInfo { hasNextPage endCursor }
    nodes {
      ... on Issue {
        number title state updatedAt stateReason
        status { id name category { key } }
", "        author { login }
        labels(first: 3) { nodes { name color } totalCount }
        comments { totalCount }
      }
    }
  }
}");

const BACKWARD_ACTIVE_QUERY: IssueListProjection = issue_list_projection!("query RepositoryActiveIssueList($owner: String!, $name: String!, $activeQuery: String!, $last: Int!, $before: String) {
  repository(owner: $owner, name: $name) {
    fullDatabaseId
    openIssues: issues(states: [OPEN]) { totalCount }
    closedIssues: issues(states: [CLOSED]) { totalCount }
  }
  activeIssues: search(type: ISSUE_ADVANCED, query: $activeQuery, last: $last, before: $before) {
    issueCount
    pageInfo { hasPreviousPage startCursor }
    nodes {
      ... on Issue {
        number title state updatedAt stateReason
        status { id name category { key } }
", "        author { login }
        labels(first: 3) { nodes { name color } totalCount }
        comments { totalCount }
      }
    }
  }
}");

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) enum IssueFilter {
    #[default]
    Open,
    Active,
    Closed,
}

impl IssueFilter {
    pub(crate) fn value(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Active => "active",
            Self::Closed => "closed",
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Open => "Open",
            Self::Active => "Active",
            Self::Closed => "Closed",
        }
    }

    pub(crate) fn state_label(self) -> &'static str {
        match self {
            Self::Open | Self::Active => "open",
            Self::Closed => "closed",
        }
    }

    fn state(self) -> &'static str {
        match self {
            Self::Open | Self::Active => "OPEN",
            Self::Closed => "CLOSED",
        }
    }
}

/// Counts for the repository Issues filter tabs (`Open`, `Active`, `Closed`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct IssueFilterCounts {
    pub open: Option<u64>,
    pub active: Option<u64>,
    pub closed: Option<u64>,
}

impl IssueFilterCounts {
    pub(crate) fn merge(self, newer: Self) -> Self {
        Self {
            open: newer.open.or(self.open),
            active: newer.active.or(self.active),
            closed: newer.closed.or(self.closed),
        }
    }
}

pub(crate) fn active_search_query(repository: &RepositoryIdentity) -> String {
    format!(
        "repo:{}/{} is:issue is:open (status:Todo OR status:\"In progress\" OR status:\"In review\") sort:created-desc",
        repository.locator().owner(),
        repository.locator().name(),
    )
}

#[derive(Clone, Debug, PartialEq, Eq)]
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
    #[serde(skip)]
    pub status: Option<PlanningStatus>,
    #[serde(
        default,
        rename = "type",
        alias = "issueType",
        deserialize_with = "decode_issue_type"
    )]
    pub issue_type: Option<IssueType>,
    #[serde(flatten)]
    pub metadata: RowMetadata,
}

fn decode_issue_type<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<IssueType>, D::Error> {
    #[derive(Deserialize)]
    struct RawIssueType {
        name: Option<String>,
        color: Option<String>,
    }

    Ok(
        Option::<RawIssueType>::deserialize(deserializer)?.and_then(|raw| {
            let name = raw.name?.trim().to_owned();
            if name.is_empty() {
                return None;
            }
            // GraphQL returns uppercase enum values. REST returns the same names in lowercase.
            let color = match raw.color.as_deref().map(str::to_ascii_uppercase).as_deref() {
                Some("GRAY") => Some("6e7781"),
                Some("BLUE") => Some("0969da"),
                Some("GREEN") => Some("1a7f37"),
                Some("YELLOW") => Some("9a6700"),
                Some("ORANGE") => Some("bc4c00"),
                Some("RED") => Some("cf222e"),
                Some("PINK") => Some("bf3989"),
                Some("PURPLE") => Some("8250df"),
                _ => None,
            };
            Some(IssueType { name, color })
        }),
    )
}

#[derive(Debug)]
pub(crate) struct IssuePage {
    pub rows: Vec<IssueRow>,
    pub next: Option<IssueCursor>,
    pub previous: Option<IssueCursor>,
    pub tail: Option<IssueCursor>,
    pub partial: bool,
    pub total_count: Option<u64>,
    pub counts: IssueFilterCounts,
    pub(crate) reusable: bool,
}

impl IssuePage {
    pub(crate) fn matches_count(&self, expected: Option<u64>) -> bool {
        expected.is_none_or(|count| self.total_count == Some(count))
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Response {
    repository: Option<Repository>,
    active_issues: Option<SearchConnection>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Repository {
    full_database_id: String,
    open_issues: Option<Count>,
    closed_issues: Option<Count>,
    issues: Option<Connection>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Connection {
    nodes: Vec<Node>,
    page_info: PageInfo,
    total_count: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SearchConnection {
    issue_count: u64,
    #[serde(default)]
    nodes: Vec<Option<Node>>,
    page_info: Option<PageInfo>,
}

#[derive(Deserialize)]
struct RawPlanningStatusCategory {
    key: String,
}

#[derive(Deserialize)]
struct RawPlanningStatus {
    id: Option<String>,
    name: String,
    category: RawPlanningStatusCategory,
}

impl RawPlanningStatus {
    fn into_domain(self) -> Option<PlanningStatus> {
        let name = self.name.trim().to_string();
        if name.is_empty() {
            return None;
        }
        Some(PlanningStatus {
            id: self.id.filter(|id| !id.trim().is_empty()),
            rest_id: None,
            name,
            category: PlanningStatusCategory::parse(&self.category.key),
        })
    }
}

#[derive(Deserialize)]
struct Node {
    state: String,
    #[serde(rename = "stateReason")]
    state_reason: Option<String>,
    #[serde(default)]
    status: Option<RawPlanningStatus>,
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
    fetch_with_issue_type(client, token, repository, filter, cursor, true, cancel).await
}

async fn fetch_with_issue_type(
    client: &GitHubClient,
    token: &Pat,
    repository: &RepositoryIdentity,
    filter: IssueFilter,
    cursor: Option<&IssueCursor>,
    include_issue_type: bool,
    cancel: CancellationToken,
) -> Result<IssuePage, RepositoryError> {
    if filter == IssueFilter::Active {
        return fetch_active(
            client,
            token,
            repository,
            cursor,
            include_issue_type,
            cancel,
        )
        .await;
    }
    fetch_projection(
        client,
        token,
        repository,
        filter,
        cursor,
        QUERY.select(include_issue_type),
        BACKWARD_QUERY.select(include_issue_type),
        true,
        cancel,
    )
    .await
}

pub(crate) async fn replay_previous(
    client: &GitHubClient,
    token: &Pat,
    repository: &RepositoryIdentity,
    filter: IssueFilter,
    cursor: Option<&IssueCursor>,
    cancel: CancellationToken,
) -> Result<IssuePage, RepositoryError> {
    // Cache replay keys GraphQL responses by the exact request body. Try the
    // planning-status projection from before Issue Type was added first.
    let result = fetch_with_issue_type(
        client,
        token,
        repository,
        filter,
        cursor,
        false,
        cancel.clone(),
    )
    .await;
    if filter == IssueFilter::Active
        || !matches!(
            &result,
            Err(RepositoryError::GitHub(GitHubError::Network { .. }))
        )
    {
        return result;
    }
    let result = fetch_projection(
        client,
        token,
        repository,
        filter,
        cursor,
        PREVIOUS_METADATA_QUERY,
        PREVIOUS_BACKWARD_QUERY,
        false,
        cancel.clone(),
    )
    .await;
    if matches!(
        &result,
        Err(RepositoryError::GitHub(GitHubError::Network { .. }))
    ) {
        return fetch_projection(
            client,
            token,
            repository,
            filter,
            cursor,
            PREVIOUS_QUERY,
            PREVIOUS_BACKWARD_QUERY,
            false,
            cancel,
        )
        .await;
    }
    result
}

fn map_graphql_error(errors: &[crate::domain::profile::ProfileGraphqlError]) -> RepositoryError {
    let first = &errors[0];
    let error = errors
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
    match &error.kind {
        // A GraphQL field refusal concerns this list. HTTP 401 is classified before
        // GraphQL errors reach this adapter.
        GraphqlErrorKind::Unauthorized | GraphqlErrorKind::Forbidden => {
            GitHubError::Forbidden.into()
        }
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
    }
}

fn decode_rows(
    nodes: impl IntoIterator<Item = Node>,
    filter: IssueFilter,
) -> Result<Vec<IssueRow>, RepositoryError> {
    let mut rows = Vec::new();
    let mut seen = HashSet::new();
    for node in nodes {
        let status = node.status.and_then(RawPlanningStatus::into_domain);
        if node.row.number == 0 || node.state != filter.state() {
            return Err(invalid_response("invalid repository issue number or state"));
        }
        if filter == IssueFilter::Active && !status.as_ref().is_some_and(PlanningStatus::is_active)
        {
            return Err(invalid_response("non-active issue in active issue list"));
        }
        if seen.insert(node.row.number) {
            let mut row = node.row;
            row.state_reason = node.state_reason;
            row.status = status;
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
    Ok(rows)
}

#[allow(clippy::too_many_arguments)]
async fn fetch_projection(
    client: &GitHubClient,
    token: &Pat,
    repository: &RepositoryIdentity,
    filter: IssueFilter,
    cursor: Option<&IssueCursor>,
    forward_projection: &str,
    backward_projection: &str,
    include_active_query: bool,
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
    if include_active_query {
        variables["activeQuery"] = json!(active_search_query(repository));
    }
    let projection = if backward {
        variables["last"] = json!(size);
        variables["before"] = json!(before);
        backward_projection
    } else {
        variables["first"] = json!(size);
        variables["after"] = json!(after);
        forward_projection
    };
    let outcome = run_list_query(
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
    let active_count_errored = outcome
        .errors
        .iter()
        .any(|error| error.path.first().map(String::as_str) == Some("activeIssues"));
    let blocking_errors: Vec<_> = outcome
        .errors
        .iter()
        .filter(|error| error.path.first().map(String::as_str) != Some("activeIssues"))
        .cloned()
        .collect();
    if !blocking_errors.is_empty() {
        return Err(map_graphql_error(&blocking_errors));
    }
    let Response {
        repository: result,
        active_issues,
    } = serde_json::from_value(outcome.data.unwrap_or_default())
        .map_err(|_| invalid_response("invalid issues connection response"))?;
    let result = result.ok_or(GitHubError::NotFound)?;
    let issues = result
        .issues
        .ok_or_else(|| invalid_response("missing repository issues connection"))?;
    if result.full_database_id.parse::<u64>() != Ok(repository.id()) || issues.nodes.len() > size {
        return Err(invalid_response(
            "invalid issues connection identity or size",
        ));
    }
    if expected_count.is_some_and(|expected| expected != issues.total_count)
        || (backward && issues.nodes.len() != size)
    {
        return Err(RepositoryError::InvalidInput {
            field: "changed issue count",
        });
    }
    let rows = decode_rows(issues.nodes, filter)?;
    if issues.total_count < rows.len() as u64
        || (cursor.is_none() && rows.is_empty() && issues.total_count != 0)
    {
        return Err(invalid_response("inconsistent issues connection count"));
    }
    let total = issues.total_count;
    let counts = IssueFilterCounts {
        open: result
            .open_issues
            .and_then(|count| count.total_count)
            .or_else(|| (filter == IssueFilter::Open).then_some(total)),
        active: (!active_count_errored)
            .then(|| active_issues.map(|search| search.issue_count))
            .flatten(),
        closed: result
            .closed_issues
            .and_then(|count| count.total_count)
            .or_else(|| (filter == IssueFilter::Closed).then_some(total)),
    };
    build_page(
        repository,
        filter,
        endpoint,
        cursor,
        backward,
        after,
        before,
        rows,
        issues.page_info,
        total,
        counts,
        true,
    )
}

async fn fetch_active(
    client: &GitHubClient,
    token: &Pat,
    repository: &RepositoryIdentity,
    cursor: Option<&IssueCursor>,
    include_issue_type: bool,
    cancel: CancellationToken,
) -> Result<IssuePage, RepositoryError> {
    let endpoint = &client.config().base_url;
    if cursor.is_some_and(|cursor| {
        cursor.repository != *repository
            || cursor.filter != IssueFilter::Active
            || cursor.endpoint != *endpoint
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
        "activeQuery": active_search_query(repository),
    });
    let projection = if backward {
        variables["last"] = json!(size);
        variables["before"] = json!(before);
        BACKWARD_ACTIVE_QUERY
    } else {
        variables["first"] = json!(size);
        variables["after"] = json!(after);
        ACTIVE_QUERY
    };
    let outcome = run_list_query(
        client,
        token,
        projection.select(include_issue_type),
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
        _ => invalid_response("invalid active issues response"),
    })?;
    if !outcome.errors.is_empty() {
        return Err(map_graphql_error(&outcome.errors));
    }
    let Response {
        repository: result,
        active_issues,
    } = serde_json::from_value(outcome.data.unwrap_or_default())
        .map_err(|_| invalid_response("invalid active issues response"))?;
    let result = result.ok_or(GitHubError::NotFound)?;
    if result.full_database_id.parse::<u64>() != Ok(repository.id()) {
        return Err(invalid_response(
            "invalid active issues repository identity",
        ));
    }
    let active = active_issues.ok_or_else(|| invalid_response("missing active issues search"))?;
    let page_info = active
        .page_info
        .ok_or_else(|| invalid_response("missing active issues pageInfo"))?;
    let nodes: Vec<Node> = active.nodes.into_iter().flatten().collect();
    if nodes.len() > size {
        return Err(invalid_response("invalid active issues page size"));
    }
    if expected_count.is_some_and(|expected| expected != active.issue_count)
        || (backward && nodes.len() != size)
    {
        return Err(RepositoryError::InvalidInput {
            field: "changed issue count",
        });
    }
    let rows = decode_rows(nodes, IssueFilter::Active)?;
    if active.issue_count < rows.len() as u64
        || (cursor.is_none() && rows.is_empty() && active.issue_count != 0)
    {
        return Err(invalid_response("inconsistent active issues count"));
    }
    let total = active.issue_count;
    let counts = IssueFilterCounts {
        open: result.open_issues.and_then(|count| count.total_count),
        active: Some(total),
        closed: result.closed_issues.and_then(|count| count.total_count),
    };
    build_page(
        repository,
        IssueFilter::Active,
        endpoint,
        cursor,
        backward,
        after,
        before,
        rows,
        page_info,
        total,
        counts,
        total <= SEARCH_RESULT_CAP,
    )
}

#[allow(clippy::too_many_arguments)]
fn build_page(
    repository: &RepositoryIdentity,
    filter: IssueFilter,
    endpoint: &str,
    cursor: Option<&IssueCursor>,
    backward: bool,
    after: Option<&str>,
    before: Option<&str>,
    rows: Vec<IssueRow>,
    info: PageInfo,
    total: u64,
    counts: IssueFilterCounts,
    allow_tail: bool,
) -> Result<IssuePage, RepositoryError> {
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
            endpoint: endpoint.to_string(),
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
        .filter(|_| cursor.is_none() && allow_tail)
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
        counts,
        reusable: true,
    })
}

#[cfg(test)]
mod tests;
