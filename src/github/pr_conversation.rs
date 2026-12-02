//! A single GitHub PR query. The live head ref and historical head name have different lifetimes.

use crate::auth::token::Pat;
use crate::domain::{
    error::{GitHubError, RateLimitKind, RetryAfter},
    issue_detail::IssueLabel,
    pr_conversation::{ConversationReading, SourceBranch, State, Target, access_denied},
    profile::{GraphqlErrorKind, ProfileError},
};
use crate::github::{
    GitHubClient,
    issue_detail::reactions,
    profile::graphql::{ProfileLimits, run_query},
};
use crate::network::cancel::CancellationToken;
use serde::Deserialize;

const QUERY: &str = "query PRConversation($owner: String!, $name: String!, $number: Int!) {
  repository(owner: $owner, name: $name) {
    nameWithOwner databaseId
    pullRequest(number: $number) {
      number title state isDraft createdAt
      mergeCommit { oid }
      author {
        __typename
        login
        avatarUrl
        ... on User { databaseId }
        ... on Bot { databaseId }
        ... on Organization { databaseId }
      }
      body
      reactionGroups { content reactors { totalCount } }
      baseRefName headRefName headRef { name } headRepository { nameWithOwner }
      labels(first: 20) { nodes { name color description } }
      comments { totalCount }
      changedFiles additions deletions
    }
  }
}";

#[derive(Deserialize)]
struct Response {
    repository: Option<Repository>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Repository {
    name_with_owner: String,
    database_id: Option<u64>,
    pull_request: Option<PullRequest>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PullRequest {
    number: i32,
    title: String,
    state: State,
    is_draft: bool,
    #[serde(default)]
    created_at: Option<String>,
    merge_commit: Option<MergeCommit>,
    author: Option<Author>,
    body: String,
    #[serde(default)]
    reaction_groups: serde_json::Value,
    base_ref_name: String,
    head_ref_name: String,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    head_ref: Option<HeadRef>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    head_repository: Option<HeadRepository>,
    #[serde(default)]
    labels: Option<LabelConnection>,
    #[serde(default)]
    comments: Option<CountConnection>,
    #[serde(default)]
    changed_files: Option<u64>,
    #[serde(default)]
    additions: Option<u64>,
    #[serde(default)]
    deletions: Option<u64>,
}

#[derive(Deserialize)]
struct MergeCommit {
    oid: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Author {
    #[serde(rename = "__typename", default)]
    kind: Option<String>,
    login: String,
    #[serde(default)]
    avatar_url: Option<String>,
    #[serde(default)]
    database_id: Option<u64>,
}

#[derive(Deserialize)]
struct LabelConnection {
    #[serde(default)]
    nodes: Option<Vec<Option<GraphqlLabel>>>,
}

#[derive(Deserialize)]
struct GraphqlLabel {
    name: String,
    #[serde(default)]
    color: Option<String>,
    #[serde(default)]
    description: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CountConnection {
    total_count: u64,
}

#[derive(Deserialize)]
struct HeadRef {
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct HeadRepository {
    name_with_owner: String,
}

pub(crate) async fn fetch(
    client: &GitHubClient,
    pat: &Pat,
    target: Target,
    cancel: CancellationToken,
) -> Result<(Option<u64>, ConversationReading), GitHubError> {
    let variables = serde_json::json!({
        "owner": target.repository.owner(),
        "name": target.repository.name(),
        "number": target.number(),
    });
    let limits = ProfileLimits {
        response_bytes: 1024 * 1024,
        ..ProfileLimits::default()
    };
    let outcome = run_query(client, pat, QUERY, &variables, &limits, cancel)
        .await
        .map_err(query_error)?;
    // Keep the rest of the reading when an optional projection fails.
    let mut data = outcome.data;
    let mut errors = outcome.errors.into_iter().filter_map(|error| {
        if let [repository, pr, projection, ..] = error.path.as_slice()
            && repository == "repository"
            && pr == "pullRequest"
            && matches!(projection.as_str(), "reactionGroups" | "mergeCommit")
        {
            if let Some(pr) = data
                .as_mut()
                .and_then(|data| data.pointer_mut("/repository/pullRequest")?.as_object_mut())
            {
                pr.remove(projection);
            }
            None
        } else {
            Some(graphql_error(error.kind))
        }
    });
    if let Some(first) = errors.next() {
        return Err(if access_denied(&first) {
            first
        } else {
            errors.find(access_denied).unwrap_or(first)
        });
    }
    decode(target, data.ok_or_else(invalid_response)?)
}

fn decode(
    target: Target,
    data: serde_json::Value,
) -> Result<(Option<u64>, ConversationReading), GitHubError> {
    let response: Response = serde_json::from_value(data).map_err(|_| invalid_response())?;
    let repository = response.repository.ok_or(GitHubError::NotFound)?;
    let expected = format!("{}/{}", target.repository.owner(), target.repository.name());
    if !repository.name_with_owner.eq_ignore_ascii_case(&expected) {
        return Err(invalid_response());
    }
    let pr = repository.pull_request.ok_or(GitHubError::NotFound)?;
    if pr.number != target.number()
        || pr.title.trim().is_empty()
        || pr.base_ref_name.is_empty()
        || pr.head_ref_name.is_empty()
    {
        return Err(invalid_response());
    }
    let source_branch = match (pr.head_repository, pr.head_ref) {
        (Some(repo), Some(head)) if head.name == pr.head_ref_name => SourceBranch::Present {
            repository: repo.name_with_owner,
        },
        (Some(repo), None) => SourceBranch::Deleted {
            repository: repo.name_with_owner,
        },
        (None, _) => SourceBranch::Unavailable,
        _ => return Err(invalid_response()),
    };
    let (author, author_id, author_avatar_url, author_is_bot) = match pr.author {
        Some(author) if !author.login.trim().is_empty() => {
            let is_bot = match author
                .kind
                .as_deref()
                .map(str::trim)
                .filter(|kind| !kind.is_empty())
            {
                Some(kind) if kind.eq_ignore_ascii_case("Bot") => Some(true),
                Some(_) if author.login.ends_with("[bot]") => Some(true),
                Some(_) => Some(false),
                None => None,
            };
            (
                Some(author.login),
                author.database_id.filter(|id| *id > 0),
                author.avatar_url.filter(|url| !url.trim().is_empty()),
                is_bot,
            )
        }
        _ => (None, None, None, None),
    };
    let labels = pr
        .labels
        .and_then(|conn| conn.nodes)
        .unwrap_or_default()
        .into_iter()
        .flatten()
        .filter(|label| !label.name.trim().is_empty())
        .map(|label| IssueLabel {
            name: label.name,
            color: label.color.filter(|c| !c.trim().is_empty()),
            description: label.description.filter(|d| !d.trim().is_empty()),
        })
        .collect();
    Ok((
        repository.database_id.filter(|id| *id > 0),
        ConversationReading {
            title: pr.title,
            state: pr.state,
            merge_commit_oid: pr
                .merge_commit
                .map(|commit| commit.oid)
                .filter(|oid| oid.len() == 40 && oid.bytes().all(|byte| byte.is_ascii_hexdigit())),
            draft: pr.is_draft,
            author,
            author_id,
            author_avatar_url,
            author_is_bot,
            created_at: pr.created_at.filter(|ts| !ts.trim().is_empty()),
            labels,
            comments_count: pr.comments.map(|c| c.total_count),
            changed_files: pr.changed_files,
            additions: pr.additions,
            deletions: pr.deletions,
            body: (!pr.body.trim().is_empty()).then_some(pr.body),
            reactions: reactions::graphql(&pr.reaction_groups),
            base_branch: pr.base_ref_name,
            head_branch: pr.head_ref_name,
            source_branch,
        },
    ))
}

fn invalid_response() -> GitHubError {
    GitHubError::Parse {
        message: "invalid pull request response".into(),
    }
}

fn query_error(error: ProfileError) -> GitHubError {
    match error {
        ProfileError::GitHub(error) => error,
        ProfileError::LimitExceeded { limit, .. } => GitHubError::ResponseTooLarge { limit },
        ProfileError::RedirectNotFollowed { status } => GitHubError::UnexpectedStatus { status },
        _ => invalid_response(),
    }
}

fn graphql_error(kind: GraphqlErrorKind) -> GitHubError {
    let rate_limit = |kind| GitHubError::RateLimited {
        retry: RetryAfter {
            kind,
            seconds: None,
        },
    };
    match kind {
        GraphqlErrorKind::NotFound => GitHubError::NotFound,
        GraphqlErrorKind::Unauthorized => GitHubError::Unauthorized,
        GraphqlErrorKind::Forbidden => GitHubError::Forbidden,
        GraphqlErrorKind::SsoRequired { authorization_url } => {
            GitHubError::SsoRequired { authorization_url }
        }
        GraphqlErrorKind::RateLimitPrimary => rate_limit(RateLimitKind::Primary),
        GraphqlErrorKind::RateLimitSecondary => rate_limit(RateLimitKind::Secondary),
        GraphqlErrorKind::Unknown => invalid_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::repository::RepositoryLocator;

    fn target() -> Target {
        Target::new(RepositoryLocator::new("alice", "demo").unwrap(), 5).unwrap()
    }

    #[test]
    fn decode_populates_metadata_labels_and_diff_totals() {
        use crate::domain::reactions::Reaction;

        let data = serde_json::json!({
            "repository": {
                "nameWithOwner": "alice/demo",
                "databaseId": 10,
                "pullRequest": {
                    "number": 5,
                    "title": "Stream the index",
                    "state": "MERGED",
                    "mergeCommit": {"oid": "72e861d50eee5b205bd2a4a10da2dc621e3422e4"},
                    "isDraft": false,
                    "createdAt": "2026-11-20T09:30:00Z",
                    "author": {
                        "__typename": "User",
                        "login": "bob",
                        "avatarUrl": "https://avatars.githubusercontent.com/u/42",
                        "databaseId": 42
                    },
                    "body": "## Overview\n\nBody text.",
                    "reactionGroups": [
                        {"content":"HEART", "reactors":{"totalCount": 1}, "users":{"totalCount": 0}},
                        {"content":"THUMBS_UP", "reactors":{"totalCount": u64::MAX}},
                        {"content":"EYES", "reactors":null},
                        {"content":"CONFUSED", "reactors":{"totalCount":0}},
                        {"content":"FUTURE_TYPE", "reactors":{"totalCount":9}}
                    ],
                    "baseRefName": "main",
                    "headRefName": "feature/stream",
                    "headRef": null,
                    "headRepository": { "nameWithOwner": "bob/demo" },
                    "labels": {
                        "nodes": [
                            { "name": "enhancement", "color": "0075ca", "description": "New feature" },
                            null
                        ]
                    },
                    "comments": { "totalCount": 7 },
                    "changedFiles": 12,
                    "additions": 340,
                    "deletions": 85
                }
            }
        });
        let (repo_id, reading) = decode(target(), data).unwrap();
        assert_eq!(repo_id, Some(10));
        assert_eq!(reading.state, State::Merged);
        assert_eq!(
            reading.merge_commit_oid.as_deref(),
            Some("72e861d50eee5b205bd2a4a10da2dc621e3422e4")
        );
        assert_eq!(reading.author.as_deref(), Some("bob"));
        assert_eq!(reading.author_id, Some(42));
        assert_eq!(reading.author_is_bot, Some(false));
        assert!(!reading.issue_author().unwrap().is_bot());
        assert_eq!(
            reading.author_avatar_url.as_deref(),
            Some("https://avatars.githubusercontent.com/u/42")
        );
        assert_eq!(reading.created_at.as_deref(), Some("2026-11-20T09:30:00Z"));
        assert_eq!(reading.labels.len(), 1);
        assert_eq!(reading.labels[0].name, "enhancement");
        assert_eq!(reading.labels[0].color.as_deref(), Some("0075ca"));
        assert_eq!(reading.comments_count, Some(7));
        assert_eq!(reading.changed_files, Some(12));
        assert_eq!(reading.additions, Some(340));
        assert_eq!(reading.deletions, Some(85));
        let expected = [
            (Reaction::ThumbsUp, u64::MAX),
            (Reaction::Confused, 0),
            (Reaction::Heart, 1),
        ];
        assert_eq!(
            reading
                .reactions
                .iter()
                .map(|(kind, count)| (*kind, *count))
                .collect::<Vec<_>>(),
            expected
        );
    }

    #[test]
    fn decode_preserves_unknown_state_and_omits_missing_optional_fields() {
        let data = serde_json::json!({
            "repository": {
                "nameWithOwner": "alice/demo",
                "databaseId": 10,
                "pullRequest": {
                    "number": 5,
                    "title": "Minimal PR",
                    "state": "UNRECOGNIZED",
                    "isDraft": false,
                    "author": { "login": "bob" },
                    "body": "   ",
                    "baseRefName": "main",
                    "headRefName": "feat",
                    "headRef": null,
                    "headRepository": null
                }
            }
        });
        let (_, reading) = decode(target(), data).unwrap();
        assert_eq!(reading.state, State::Unknown);
        assert_eq!(reading.body, None);
        assert_eq!(reading.created_at, None);
        assert!(reading.labels.is_empty());
        assert_eq!(reading.comments_count, None);
        assert_eq!(reading.changed_files, None);
        assert_eq!(reading.additions, None);
        assert_eq!(reading.deletions, None);
    }

    #[test]
    fn decode_identifies_graphql_bot_author_even_without_bot_suffix() {
        let data = serde_json::json!({
            "repository": {
                "nameWithOwner": "alice/demo",
                "databaseId": 10,
                "pullRequest": {
                    "number": 5,
                    "title": "Automated release PR",
                    "state": "OPEN",
                    "isDraft": false,
                    "author": {
                        "__typename": "Bot",
                        "login": "chatgpt-codex-connector",
                        "avatarUrl": "https://avatars.githubusercontent.com/in/1144995?v=4",
                        "databaseId": 199175422
                    },
                    "body": "Automated update.",
                    "baseRefName": "main",
                    "headRefName": "bot/update",
                    "headRef": null,
                    "headRepository": null
                }
            }
        });
        let (_, reading) = decode(target(), data).unwrap();
        assert_eq!(reading.author_is_bot, Some(true));
        let author = reading.issue_author().unwrap();
        assert_eq!(author.login, "chatgpt-codex-connector");
        assert!(author.is_bot());
    }
}
