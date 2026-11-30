//! Resolve GitHub-linked authors in one GraphQL read per REST timeline page.

use std::collections::HashMap;

use serde::Deserialize;
use serde_json::json;

use crate::auth::token::Pat;
use crate::domain::issue_detail::{IssueAuthor, TimelineEvent, TimelineEventIdentity};
use crate::domain::profile::ProfileError;
use crate::github::client::GitHubClient;
use crate::github::profile::graphql::{ProfileLimits, run_query};
use crate::network::cancel::CancellationToken;

use super::{RawUser, map_author};

const QUERY: &str = "query TimelineCommitAuthors($ids: [ID!]!) {
    nodes(ids: $ids) {
        ... on Commit { id oid author { user { __typename databaseId login avatarUrl } } }
    }
}";

#[derive(Debug, PartialEq, Eq, Hash)]
pub(crate) struct CommitIdentity {
    node: String,
    oid: String,
}

impl CommitIdentity {
    pub(crate) fn from_event(event: &TimelineEvent) -> Option<Self> {
        let TimelineEventIdentity::Upstream(id) = &event.identity else {
            return None;
        };
        let node = id.strip_prefix("node:")?;
        let oid = event.commit.as_ref()?.oid.as_deref()?;
        if !(1..=256).contains(&node.len())
            || oid.len() != 40
            || !oid.bytes().all(|byte| byte.is_ascii_hexdigit())
        {
            return None;
        }
        Some(Self {
            node: node.to_owned(),
            oid: oid.to_owned(),
        })
    }
}

pub(crate) type CommitAuthors = HashMap<CommitIdentity, IssueAuthor>;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LinkedAuthor {
    #[serde(rename = "__typename", default)]
    kind: Option<String>,
    database_id: Option<u64>,
    login: String,
    avatar_url: Option<String>,
}

pub(crate) async fn fetch(
    client: &GitHubClient,
    pat: &Pat,
    commits: Vec<CommitIdentity>,
    cancel: CancellationToken,
) -> Result<CommitAuthors, ProfileError> {
    // The REST timeline adapter caps a page at 100 entries.
    if commits.is_empty() || commits.len() > 100 {
        return Ok(HashMap::new());
    }
    let ids: Vec<_> = commits.iter().map(|commit| &commit.node).collect();
    let outcome = run_query(
        client,
        pat,
        QUERY,
        &json!({"ids": ids}),
        &ProfileLimits {
            response_bytes: 128 * 1024,
            ..ProfileLimits::default()
        },
        cancel,
    )
    .await?;
    let Some(nodes) = outcome
        .data
        .as_ref()
        .and_then(|data| data["nodes"].as_array())
        .filter(|nodes| nodes.len() == commits.len())
    else {
        return Ok(HashMap::new());
    };
    let mut authors = HashMap::new();
    for (index, (commit, node)) in commits.into_iter().zip(nodes).enumerate() {
        let index = index.to_string();
        if outcome.errors.iter().any(|error| {
            !matches!(error.path.as_slice(), [field, other, ..] if field == "nodes" && other != &index)
        }) || node["id"].as_str() != Some(commit.node.as_str())
            || node["oid"].as_str() != Some(commit.oid.as_str())
        {
            continue;
        }
        if let Ok(user) = LinkedAuthor::deserialize(&node["author"]["user"])
            && let Some(author) = map_author(Some(RawUser {
                id: user.database_id.filter(|id| *id != 0),
                login: user.login,
                avatar_url: user.avatar_url,
                user_type: user.kind,
            }))
        {
            authors.insert(commit, author);
        }
    }
    Ok(authors)
}
