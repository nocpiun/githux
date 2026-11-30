use serde::Deserialize;
use serde::de::value::{Error, StrDeserializer};
use serde_json::{Value, json};

use crate::auth::token::Pat;
use crate::domain::issue_detail::{IssueCommentsPage, TimelineEntry, TimelineEventIdentity};
use crate::domain::reactions::{Reaction, Reactions};
use crate::github::GitHubClient;
use crate::github::profile::graphql::{ProfileLimits, run_query};
use crate::network::cancel::CancellationToken;

fn kind(name: &str) -> Option<Reaction> {
    Reaction::deserialize(StrDeserializer::<Error>::new(name)).ok()
}

pub(crate) fn rest(value: &Value) -> Reactions {
    value
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(name, count)| Some((kind(name)?, count.as_u64()?)))
        .collect()
}

pub(crate) fn graphql(groups: &Value) -> Reactions {
    groups
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|group| {
            Some((
                kind(group["content"].as_str()?)?,
                group["reactors"]["totalCount"].as_u64()?,
            ))
        })
        .collect()
}

const REVIEW_QUERY: &str = "query TimelineReviewReactions($ids: [ID!]!) {
    nodes(ids: $ids) {
        ... on PullRequestReview { id reactionGroups { content reactors { totalCount } } }
    }
}";

/// The REST timeline can omit aggregates on reviews. Hydrate visible review bodies
/// in one bounded query for this page, using only IDs returned by its REST read.
pub(crate) async fn enrich_reviews(
    client: &GitHubClient,
    pat: &Pat,
    page: &mut IssueCommentsPage,
    cancel: CancellationToken,
) {
    let reviews: Vec<_> = page
        .entries
        .iter_mut()
        .filter_map(|entry| {
            let TimelineEntry::Event(event) = entry else {
                return None;
            };
            let TimelineEventIdentity::Upstream(identity) = &event.identity else {
                return None;
            };
            let id = identity.strip_prefix("node:")?;
            (event.kind == "reviewed"
                && event.body.is_some()
                && event.reactions.is_empty()
                && (1..=256).contains(&id.len()))
            .then_some((id, &mut event.reactions))
        })
        .collect();
    if reviews.is_empty() {
        return;
    }
    let ids: Vec<_> = reviews.iter().map(|(id, _)| *id).collect();
    let Ok(outcome) = run_query(
        client,
        pat,
        REVIEW_QUERY,
        &json!({"ids": ids}),
        &ProfileLimits {
            response_bytes: 128 * 1024,
            ..ProfileLimits::default()
        },
        cancel,
    )
    .await
    else {
        return;
    };
    let Some(nodes) = outcome
        .data
        .as_ref()
        .and_then(|data| data["nodes"].as_array())
        .filter(|nodes| nodes.len() == reviews.len())
    else {
        return;
    };
    for (index, ((id, reactions), node)) in reviews.into_iter().zip(nodes).enumerate() {
        let index = index.to_string();
        if node["id"].as_str() == Some(id)
            && outcome.errors.iter().all(|error| {
                matches!(error.path.as_slice(), [field, other, ..] if field == "nodes" && other != &index)
            })
        {
            *reactions = graphql(&node["reactionGroups"]);
        }
    }
}
