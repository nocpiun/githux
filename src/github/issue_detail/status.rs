//! GitHub Issue planning status metadata, duplicate-target resolution, and `setIssueStatus`
//! GraphQL mutation.
//!
//! Uses GitHub's authoritative planning-status GraphQL schema:
//! - `repository.planningStatuses`
//! - `issue.status`, `issue.duplicateOf`, `issue.viewerCanSetStatus`, `viewerCanClose`, `viewerCanReopen`
//! - `mutation setIssueStatus(input: SetIssueStatusInput!)`

use serde::Deserialize;
use serde_json::json;

use crate::auth::token::Pat;
use crate::domain::error::{GitHubError, RateLimitKind, RetryAfter};
use crate::domain::issue_detail::{
    DuplicateIssueRef, IssueDetailError, IssueLocator, IssueState, IssueStateReason,
    IssueStatusCapabilities, IssueStatusMetadata, IssueStatusUpdate, PlanningStatus,
    PlanningStatusCategory,
};
use crate::domain::profile::{GraphqlErrorKind, ProfileError};
use crate::github::{
    client::GitHubClient,
    profile::graphql::{ProfileLimits, run_query},
};
use crate::network::cancel::CancellationToken;

const STATUS_METADATA_QUERY: &str =
    "query IssueStatusMetadata($owner: String!, $name: String!, $number: Int!) {
  repository(owner: $owner, name: $name) {
    planningStatuses(first: 20) {
      nodes {
        id
        name
        category { key }
      }
    }
    issue(number: $number) {
      id
      number
      viewerCanSetStatus
      viewerCanClose
      viewerCanReopen
      status {
        id
        name
        category { key }
      }
      duplicateOf {
        number
        title
        repository {
          owner { login }
          name
        }
      }
    }
  }
}";

const RESOLVE_DUPLICATE_QUERY: &str =
    "query ResolveDuplicateIssue($owner: String!, $name: String!, $number: Int!) {
  repository(owner: $owner, name: $name) {
    issue(number: $number) {
      id
      number
      title
      repository {
        owner { login }
        name
      }
    }
  }
}";

const SET_ISSUE_STATUS_MUTATION: &str = "mutation SetIssueStatus($input: SetIssueStatusInput!) {
  setIssueStatus(input: $input) {
    issue {
      id
      number
      state
      stateReason
      updatedAt
      closedAt
      viewerCanSetStatus
      viewerCanClose
      viewerCanReopen
      status {
        id
        name
        category { key }
      }
      duplicateOf {
        number
        title
        repository {
          owner { login }
          name
        }
      }
    }
  }
}";

#[derive(Deserialize)]
pub(super) struct RawRestPlanningStatus {
    #[serde(default)]
    id: Option<u64>,
    name: String,
    category: String,
}

impl RawRestPlanningStatus {
    pub(super) fn into_domain(self) -> Option<PlanningStatus> {
        let name = self.name.trim().to_string();
        if name.is_empty() {
            return None;
        }
        Some(PlanningStatus {
            id: None,
            rest_id: self.id,
            name,
            category: PlanningStatusCategory::parse(&self.category),
        })
    }
}

#[derive(Deserialize)]
struct RawCategory {
    key: String,
}

#[derive(Deserialize)]
struct RawGraphqlStatus {
    id: Option<String>,
    name: String,
    category: RawCategory,
}

impl RawGraphqlStatus {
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
struct RawOwner {
    login: String,
}

#[derive(Deserialize)]
struct RawRepoName {
    owner: RawOwner,
    name: String,
}

#[derive(Deserialize)]
struct RawDuplicateOf {
    number: u64,
    #[serde(default)]
    title: Option<String>,
    repository: RawRepoName,
}

impl RawDuplicateOf {
    fn into_domain(self) -> Option<DuplicateIssueRef> {
        let owner = self.repository.owner.login.trim().to_string();
        let repository = self.repository.name.trim().to_string();
        if owner.is_empty() || repository.is_empty() || self.number == 0 {
            return None;
        }
        Some(DuplicateIssueRef {
            owner,
            repository,
            number: self.number,
            title: self.title.filter(|title| !title.trim().is_empty()),
        })
    }
}

#[derive(Deserialize)]
struct RawPlanningStatuses {
    #[serde(default)]
    nodes: Vec<Option<RawGraphqlStatus>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MetadataResponse {
    repository: Option<MetadataRepository>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MetadataRepository {
    #[serde(default)]
    planning_statuses: Option<RawPlanningStatuses>,
    issue: Option<MetadataIssue>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MetadataIssue {
    id: String,
    number: u64,
    #[serde(default)]
    viewer_can_set_status: bool,
    #[serde(default)]
    viewer_can_close: bool,
    #[serde(default)]
    viewer_can_reopen: bool,
    #[serde(default)]
    status: Option<RawGraphqlStatus>,
    #[serde(default)]
    duplicate_of: Option<RawDuplicateOf>,
}

#[derive(Deserialize)]
struct ResolveResponse {
    repository: Option<ResolveRepository>,
}

#[derive(Deserialize)]
struct ResolveRepository {
    issue: Option<ResolvedIssue>,
}

#[derive(Deserialize)]
struct ResolvedIssue {
    id: String,
    number: u64,
    #[serde(default)]
    title: Option<String>,
    repository: RawRepoName,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SetStatusResponse {
    set_issue_status: Option<SetStatusPayload>,
}

#[derive(Deserialize)]
struct SetStatusPayload {
    issue: Option<MutatedIssue>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MutatedIssue {
    id: String,
    number: u64,
    state: String,
    #[serde(default)]
    state_reason: Option<String>,
    #[serde(default)]
    updated_at: Option<String>,
    #[serde(default)]
    closed_at: Option<String>,
    #[serde(default)]
    viewer_can_set_status: Option<bool>,
    #[serde(default)]
    viewer_can_close: Option<bool>,
    #[serde(default)]
    viewer_can_reopen: Option<bool>,
    #[serde(default)]
    status: Option<RawGraphqlStatus>,
    #[serde(default)]
    duplicate_of: Option<RawDuplicateOf>,
}

fn map_profile_error(error: ProfileError, context: &str) -> IssueDetailError {
    match error {
        ProfileError::GitHub(error) => error.into(),
        ProfileError::LimitExceeded { limit, .. } => GitHubError::ResponseTooLarge { limit }.into(),
        ProfileError::RedirectNotFollowed { status } => {
            GitHubError::UnexpectedStatus { status }.into()
        }
        _ => IssueDetailError::InvalidResponse {
            message: context.into(),
        },
    }
}

fn map_graphql_errors(
    errors: &[crate::domain::profile::ProfileGraphqlError],
    fallback: &str,
) -> IssueDetailError {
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
        GraphqlErrorKind::Unknown => IssueDetailError::InvalidResponse {
            message: fallback.into(),
        },
    }
}

/// Fetch live planning status options, current status, duplicate reference and viewer capabilities.
pub(crate) async fn fetch_metadata(
    client: &GitHubClient,
    pat: &Pat,
    locator: &IssueLocator,
    cancel: CancellationToken,
) -> Result<IssueStatusMetadata, IssueDetailError> {
    let number = i64::try_from(locator.number()).map_err(|_| IssueDetailError::InvalidInput {
        field: "issue number",
    })?;
    let outcome = run_query(
        client,
        pat,
        STATUS_METADATA_QUERY,
        &json!({
            "owner": locator.owner(),
            "name": locator.name(),
            "number": number,
        }),
        &ProfileLimits {
            response_bytes: 64 * 1024,
            ..Default::default()
        },
        cancel,
    )
    .await
    .map_err(|error| map_profile_error(error, "invalid issue status metadata response"))?;
    if !outcome.errors.is_empty() {
        return Err(map_graphql_errors(
            &outcome.errors,
            "GitHub rejected the issue status metadata request",
        ));
    }
    let response: MetadataResponse = serde_json::from_value(outcome.data.unwrap_or_default())
        .map_err(|_| IssueDetailError::InvalidResponse {
            message: "invalid issue status metadata response".into(),
        })?;
    let repository = response.repository.ok_or(GitHubError::NotFound)?;
    let issue = repository.issue.ok_or(GitHubError::NotFound)?;
    if issue.number != locator.number() || issue.id.trim().is_empty() {
        return Err(IssueDetailError::InvalidResponse {
            message: "issue status metadata did not match the requested issue".into(),
        });
    }
    let available_statuses = repository
        .planning_statuses
        .map(|conn| {
            conn.nodes
                .into_iter()
                .flatten()
                .filter_map(RawGraphqlStatus::into_domain)
                .collect()
        })
        .unwrap_or_default();
    Ok(IssueStatusMetadata {
        status: issue.status.and_then(RawGraphqlStatus::into_domain),
        duplicate_of: issue.duplicate_of.and_then(RawDuplicateOf::into_domain),
        capabilities: IssueStatusCapabilities {
            issue_node_id: Some(issue.id),
            viewer_can_set_status: issue.viewer_can_set_status,
            viewer_can_close: issue.viewer_can_close,
            viewer_can_reopen: issue.viewer_can_reopen,
            available_statuses,
        },
    })
}

/// Resolve a duplicate target issue locator to its GraphQL node ID and display reference.
pub(crate) async fn resolve_duplicate_target(
    client: &GitHubClient,
    pat: &Pat,
    target: &IssueLocator,
    cancel: CancellationToken,
) -> Result<(String, DuplicateIssueRef), IssueDetailError> {
    let number = i64::try_from(target.number()).map_err(|_| IssueDetailError::InvalidInput {
        field: "duplicate target issue number",
    })?;
    let outcome = run_query(
        client,
        pat,
        RESOLVE_DUPLICATE_QUERY,
        &json!({
            "owner": target.owner(),
            "name": target.name(),
            "number": number,
        }),
        &ProfileLimits {
            response_bytes: 64 * 1024,
            ..Default::default()
        },
        cancel,
    )
    .await
    .map_err(|error| map_profile_error(error, "invalid duplicate target issue response"))?;
    if !outcome.errors.is_empty() {
        return Err(map_graphql_errors(
            &outcome.errors,
            "Target issue could not be resolved",
        ));
    }
    let response: ResolveResponse = serde_json::from_value(outcome.data.unwrap_or_default())
        .map_err(|_| IssueDetailError::InvalidResponse {
            message: "invalid duplicate target issue response".into(),
        })?;
    let issue = response
        .repository
        .and_then(|repo| repo.issue)
        .ok_or(GitHubError::NotFound)?;
    if issue.number != target.number() || issue.id.trim().is_empty() {
        return Err(IssueDetailError::InvalidResponse {
            message: "resolved duplicate target did not match requested issue".into(),
        });
    }
    let owner = issue.repository.owner.login.trim().to_string();
    let repository = issue.repository.name.trim().to_string();
    if owner.is_empty() || repository.is_empty() {
        return Err(IssueDetailError::InvalidResponse {
            message: "resolved duplicate target was missing repository identity".into(),
        });
    }
    Ok((
        issue.id,
        DuplicateIssueRef {
            owner,
            repository,
            number: issue.number,
            title: issue.title.filter(|title| !title.trim().is_empty()),
        },
    ))
}

/// Execute GitHub's `setIssueStatus` GraphQL mutation and return the server-confirmed issue state.
pub(crate) async fn set_issue_status(
    client: &GitHubClient,
    pat: &Pat,
    expected_number: u64,
    issue_node_id: &str,
    status_id: &str,
    duplicate_issue_id: Option<&str>,
    cancel: CancellationToken,
) -> Result<IssueStatusUpdate, IssueDetailError> {
    if issue_node_id.trim().is_empty() {
        return Err(IssueDetailError::InvalidInput { field: "issue ID" });
    }
    if status_id.trim().is_empty() {
        return Err(IssueDetailError::InvalidInput { field: "status ID" });
    }
    let mut input = json!({
        "issueId": issue_node_id,
        "statusId": status_id,
    });
    if let Some(duplicate_id) = duplicate_issue_id {
        if duplicate_id.trim().is_empty() || duplicate_id == issue_node_id {
            return Err(IssueDetailError::InvalidInput {
                field: "duplicate target issue ID",
            });
        }
        input["duplicateIssueId"] = json!(duplicate_id);
    }
    let outcome = run_query(
        client,
        pat,
        SET_ISSUE_STATUS_MUTATION,
        &json!({ "input": input }),
        &ProfileLimits {
            response_bytes: 64 * 1024,
            ..Default::default()
        },
        cancel,
    )
    .await
    .map_err(|error| map_profile_error(error, "invalid setIssueStatus response"))?;
    if !outcome.errors.is_empty() {
        return Err(map_graphql_errors(
            &outcome.errors,
            "GitHub rejected the issue status update",
        ));
    }
    let response: SetStatusResponse = serde_json::from_value(outcome.data.unwrap_or_default())
        .map_err(|_| IssueDetailError::InvalidResponse {
            message: "invalid setIssueStatus response".into(),
        })?;
    let issue = response
        .set_issue_status
        .and_then(|payload| payload.issue)
        .ok_or_else(|| IssueDetailError::InvalidResponse {
            message: "setIssueStatus returned no updated issue".into(),
        })?;
    if issue.number != expected_number || issue.id != issue_node_id {
        return Err(IssueDetailError::InvalidResponse {
            message: "setIssueStatus returned a mismatched issue".into(),
        });
    }
    Ok(IssueStatusUpdate {
        state: IssueState::parse(&issue.state),
        state_reason: issue
            .state_reason
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(IssueStateReason::parse),
        status: issue.status.and_then(RawGraphqlStatus::into_domain),
        duplicate_of: issue.duplicate_of.and_then(RawDuplicateOf::into_domain),
        updated_at: issue.updated_at.filter(|s| !s.trim().is_empty()),
        closed_at: issue.closed_at.filter(|s| !s.trim().is_empty()),
        viewer_can_set_status: issue.viewer_can_set_status,
        viewer_can_close: issue.viewer_can_close,
        viewer_can_reopen: issue.viewer_can_reopen,
    })
}
