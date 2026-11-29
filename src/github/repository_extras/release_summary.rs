use super::*;
use crate::domain::error::GitHubError;
use crate::domain::profile::GraphqlErrorKind;
use crate::domain::repository_extras::{ReleaseSummary, ReleaseSummaryOutcome};
use crate::github::profile::graphql::{ProfileLimits, run_query};

/// Receive-time budget for the metadata-only summary. The query names a count
/// and one release's scalar fields, so a few hundred bytes answer it; the bound
/// only exists so a broken or hostile response cannot grow without limit.
pub const RELEASE_SUMMARY_RESPONSE_BYTES: usize = 128 * 1024;

/// Metadata-only release summary: GitHub's own count of the visible releases and
/// its `latestRelease` selection, with no bodies, assets or raw objects.
///
/// This is the repository overview's normal Releases read. The overview needs a
/// count and one version, not release bodies, so asking for exactly those keeps
/// every refresh small enough to finish even when a single release body would
/// exceed the REST page bound; reopen and refresh therefore never repeat a
/// transfer that is already known to be too large. The query is read-only and
/// carries no mutation, redirect or asset URL.
///
/// [`fetch_releases`](super::fetch_releases) and
/// [`fetch_latest_release`](super::fetch_latest_release) keep their full, raw REST
/// contracts for their own callers; this projection does not weaken them.
///
/// `fullDatabaseId` is the repository identity contract the other repository GraphQL
/// reads already use: GitHub types it as a BigInt and sends it as a string, so it
/// stays exact above `i32::MAX`. `Release` itself has no `fullDatabaseId` in the
/// schema, so the release is identified by its own numeric `databaseId`.
const SUMMARY_QUERY: &str = "query RepositoryReleaseSummary($owner: String!, $name: String!) { repository(owner: $owner, name: $name) { fullDatabaseId releases(first: 1) { totalCount } latestRelease { databaseId tagName name url isDraft isPrerelease createdAt publishedAt } } }";

pub async fn fetch_release_summary(
    client: &GitHubClient,
    token: &Pat,
    repository: &RepositoryIdentity,
    cancel: CancellationToken,
) -> Result<ReleaseSummaryOutcome, RepositoryExtrasError> {
    let limits = ProfileLimits {
        response_bytes: RELEASE_SUMMARY_RESPONSE_BYTES,
        ..Default::default()
    };
    let outcome = run_query(
        client,
        token,
        SUMMARY_QUERY,
        &serde_json::json!({
            "owner": repository.locator().owner(),
            "name": repository.locator().name(),
        }),
        &limits,
        cancel,
    )
    .await?;
    decode(repository, outcome)
}

fn decode(
    repository: &RepositoryIdentity,
    outcome: crate::github::profile::graphql::GraphQlOutcome,
) -> Result<ReleaseSummaryOutcome, RepositoryExtrasError> {
    // Any GraphQL error leaves at least one selected field untrustworthy. The
    // count and the latest release are reported together, so a partial answer is
    // not published as if it were the whole observation. The kinds are classified
    // like the repository issue list: an authoritative refusal stays a typed
    // GitHub error so the caller can tell it apart from a retryable failure.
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
                    retry: crate::domain::error::RetryAfter {
                        kind: if error.kind == GraphqlErrorKind::RateLimitPrimary {
                            crate::domain::error::RateLimitKind::Primary
                        } else {
                            crate::domain::error::RateLimitKind::Secondary
                        },
                        seconds: None,
                    },
                }
                .into()
            }
            GraphqlErrorKind::Unknown => RepositoryExtrasError::InvalidResponse {
                message: "unclassified release summary GraphQL error",
            },
        });
    }
    let value = outcome
        .data
        .as_ref()
        .and_then(|data| data.get("repository"))
        .filter(|value| !value.is_null())
        .ok_or(RepositoryExtrasError::InvalidResponse {
            message: "release summary repository is unavailable",
        })?;
    // Same contract as the repository issue list: a BigInt string, parsed exactly.
    // A missing or unparsable value is an invalid answer, never a silent match.
    if value
        .get("fullDatabaseId")
        .and_then(serde_json::Value::as_str)
        .and_then(|id| id.parse::<u64>().ok())
        != Some(repository.id())
    {
        return Err(RepositoryExtrasError::InvalidResponse {
            message: "release summary repository identity mismatch",
        });
    }
    // `totalCount` is the count of releases this authorization can see; it is
    // reported by GitHub itself and is not inferred from a page of the list.
    let total_count = value
        .get("releases")
        .and_then(|releases| releases.get("totalCount"))
        .and_then(serde_json::Value::as_u64)
        .ok_or(RepositoryExtrasError::InvalidResponse {
            message: "release summary count is missing",
        })?;
    let latest = match value.get("latestRelease") {
        None | Some(serde_json::Value::Null) => None,
        Some(node) => Some(
            decode_latest(node).ok_or(RepositoryExtrasError::InvalidResponse {
                message: "invalid latest release summary",
            })?,
        ),
    };
    Ok(ReleaseSummaryOutcome {
        repository: repository.clone(),
        total_count,
        latest,
    })
}

fn decode_latest(node: &serde_json::Value) -> Option<ReleaseSummary> {
    Some(ReleaseSummary {
        id: node.get("databaseId")?.as_u64()?,
        tag_name: node.get("tagName")?.as_str()?.to_owned(),
        name: node
            .get("name")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned),
        html_url: node
            .get("url")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned),
        created_at: node
            .get("createdAt")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned),
        published_at: node
            .get("publishedAt")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned),
        draft: node
            .get("isDraft")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false),
        prerelease: node
            .get("isPrerelease")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false),
    })
}
