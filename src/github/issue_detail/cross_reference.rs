use reqwest::Url;
use serde_json::Value;

use crate::domain::{
    issue_detail::{
        IssueState, IssueStateReason, TimelineCrossReference, TimelineReferenceState,
        TimelineReferenceTarget,
    },
    pr_conversation::State,
    repository::RepositoryLocator,
};

fn github_url(raw: &str, host: &str) -> Option<Url> {
    let url = Url::parse(raw).ok()?;
    (url.scheme() == "https"
        && url.host_str() == Some(host)
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none())
    .then_some(url)
}

pub(super) fn decode(source: &Value) -> Option<TimelineCrossReference> {
    if source["type"].as_str()? != "issue" {
        return None;
    }
    let issue = &source["issue"];
    let title = issue["title"].as_str()?.trim();
    let number = issue["number"].as_u64().filter(|&number| number != 0)?;
    if title.is_empty() {
        return None;
    }
    // REST uses source.type=issue for both issues and pull requests.
    let marker = &issue["pull_request"];
    let pull_request = marker.is_object();
    if !pull_request && !marker.is_null() {
        return None;
    }
    let repository = if let Some(raw) = issue["html_url"].as_str() {
        let url = github_url(raw, "github.com")?;
        let [owner, repo, kind, item] = url.path_segments()?.collect::<Vec<_>>()[..] else {
            return None;
        };
        let expected = if pull_request { "pull" } else { "issues" };
        if kind != expected || item.parse::<u64>().ok()? != number {
            return None;
        }
        RepositoryLocator::new(owner, repo).ok()?
    } else {
        let url = github_url(issue["repository_url"].as_str()?, "api.github.com")?;
        let ["repos", owner, repo] = url.path_segments()?.collect::<Vec<_>>()[..] else {
            return None;
        };
        RepositoryLocator::new(owner, repo).ok()?
    };
    let state = match (pull_request, issue["state"].as_str()) {
        (true, Some("open")) => {
            TimelineReferenceState::PullRequest(State::Open, issue["draft"].as_bool() == Some(true))
        }
        (true, Some("closed")) => {
            let state = if marker["merged_at"]
                .as_str()
                .is_some_and(|at| !at.trim().is_empty())
            {
                State::Merged
            } else {
                State::Closed
            };
            TimelineReferenceState::PullRequest(state, false)
        }
        (false, Some(state @ ("open" | "closed"))) => TimelineReferenceState::Issue(
            IssueState::parse(state),
            issue["state_reason"].as_str().map(IssueStateReason::parse),
        ),
        _ => TimelineReferenceState::Unknown,
    };
    Some(TimelineCrossReference {
        target: TimelineReferenceTarget {
            owner: repository.owner().to_owned(),
            repository: repository.name().to_owned(),
            number,
            pull_request,
        },
        title: title.to_owned(),
        state,
    })
}
