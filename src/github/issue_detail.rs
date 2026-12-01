//! Read-only GitHub REST adapters for a single Issue and the shared Issue/PR timeline.
//!
//! Endpoints:
//! - `GET /repos/{owner}/{repo}/issues/{issue_number}`
//! - `GET /repos/{owner}/{repo}/issues/{issue_number}/timeline?per_page={n}&page={p}`
//!
//! Every request is validated through `reqwest::Url` and [`GitHubClient::url_is_trusted`] (L007).
//! Pull-request payloads returned by GitHub's issues endpoint (`pull_request: Some(_)`) are
//! rejected as [`IssueDetailError::NotAnIssue`].

pub(crate) mod commit_authors;
mod cross_reference;
pub(crate) mod reactions;
pub(crate) mod status;

use reqwest::Url;
use serde::Deserialize;

use crate::auth::token::Pat;
use crate::domain::error::GitHubError;
use crate::domain::issue_detail::{
    IssueAuthor, IssueComment, IssueCommentsCursor, IssueCommentsPage, IssueDetail,
    IssueDetailError, IssueLabel, IssueLocator, IssueState, IssueStateReason, TimelineCommit,
    TimelineEntry, TimelineEvent, TimelineEventIdentity, TimelineEventObject, extend_timeline,
};
use crate::github::{
    client::GitHubClient,
    error::{classify_status, classify_transport},
    headers::parse_link_next,
};
use crate::network::cancel::CancellationToken;
use crate::network::transport::HttpResponse;

/// Bounded per-request limits for reading an issue and one page of comments.
#[derive(Debug, Clone)]
pub struct IssueDetailLimits {
    pub comments_per_page: u32,
    pub response_bytes: usize,
}

impl Default for IssueDetailLimits {
    fn default() -> Self {
        Self {
            comments_per_page: 30,
            response_bytes: 4 * 1024 * 1024,
        }
    }
}

/// Parsed response alongside HTTP cache directives needed by the data layer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssueResponse<T> {
    pub value: T,
    pub no_store: bool,
}

#[derive(Deserialize)]
struct RawUser {
    id: Option<u64>,
    #[serde(default)]
    login: String,
    avatar_url: Option<String>,
    #[serde(rename = "type", default)]
    user_type: Option<String>,
}

#[derive(Deserialize)]
struct RawLabel {
    name: String,
    color: Option<String>,
    description: Option<String>,
}

#[derive(Deserialize)]
struct RawIssue {
    id: u64,
    number: u64,
    title: String,
    state: String,
    #[serde(default)]
    state_reason: Option<String>,
    #[serde(default)]
    status: Option<status::RawRestPlanningStatus>,
    #[serde(default)]
    user: Option<RawUser>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    reactions: serde_json::Value,
    #[serde(default)]
    comments: u64,
    #[serde(default)]
    labels: Vec<RawLabel>,
    created_at: String,
    updated_at: String,
    #[serde(default)]
    closed_at: Option<String>,
    #[serde(default)]
    html_url: Option<String>,
    #[serde(default)]
    pull_request: Option<serde_json::Value>,
}

#[derive(Deserialize)]
struct RawComment {
    id: u64,
    #[serde(default)]
    user: Option<RawUser>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    reactions: serde_json::Value,
    #[serde(default)]
    created_at: Option<String>,
    #[serde(default)]
    updated_at: Option<String>,
    #[serde(default)]
    author_association: Option<String>,
    #[serde(default)]
    html_url: Option<String>,
}

fn build_issue_url(
    client: &GitHubClient,
    locator: &IssueLocator,
    timeline: bool,
) -> Result<Url, IssueDetailError> {
    let mut url = Url::parse(&client.config().base_url)
        .map_err(|_| IssueDetailError::InvalidInput { field: "API base" })?;
    {
        let mut segments = url
            .path_segments_mut()
            .map_err(|_| IssueDetailError::InvalidInput { field: "API base" })?;
        segments.pop_if_empty();
        segments.push("repos");
        segments.push(locator.owner());
        segments.push(locator.name());
        segments.push("issues");
        segments.push(&locator.number().to_string());
        if timeline {
            segments.push("timeline");
        }
    }
    if !client.url_is_trusted(url.as_str()) {
        return Err(IssueDetailError::InvalidInput {
            field: "API origin",
        });
    }
    Ok(url)
}

fn response_no_store(response: &HttpResponse) -> bool {
    response.header("cache-control").is_some_and(|header| {
        header
            .split(',')
            .any(|directive| directive.trim().eq_ignore_ascii_case("no-store"))
    })
}

fn normalize_body(raw: Option<String>) -> Option<String> {
    raw.filter(|text| !text.trim().is_empty())
}

fn map_author(raw: Option<RawUser>) -> Option<IssueAuthor> {
    raw.and_then(|user| {
        let login = user.login.trim().to_string();
        if login.is_empty() {
            return None;
        }
        let is_bot = match user
            .user_type
            .as_deref()
            .map(str::trim)
            .filter(|kind| !kind.is_empty())
        {
            Some(kind) if kind.eq_ignore_ascii_case("Bot") => Some(true),
            Some(_) if login.ends_with("[bot]") => Some(true),
            Some(_) => Some(false),
            None => None,
        };
        Some(IssueAuthor {
            id: user.id,
            login,
            avatar_url: user.avatar_url.filter(|url| !url.trim().is_empty()),
            is_bot,
        })
    })
}

fn check_http_status(response: &HttpResponse) -> Result<(), IssueDetailError> {
    if response.status == 410 {
        return Err(IssueDetailError::Gone);
    }
    if let Some(error) = classify_status(response) {
        return Err(error.into());
    }
    if response.status != 200 {
        return Err(GitHubError::UnexpectedStatus {
            status: response.status,
        }
        .into());
    }
    Ok(())
}

/// Confirm the Issue route's numeric repository identity for private cache gating.
/// The metadata request only needs the identity, so it uses a small independent byte budget.
pub(crate) async fn fetch_repository_identity(
    client: &GitHubClient,
    pat: &Pat,
    locator: &IssueLocator,
    cancel: CancellationToken,
) -> Result<crate::domain::repository::RepositoryIdentity, crate::domain::repository::RepositoryError>
{
    use crate::domain::repository::{RepositoryIdentity, RepositoryLocator};
    use crate::github::repository::{check_single, endpoint};

    #[derive(Deserialize)]
    struct Identity {
        id: u64,
        name: String,
        owner: RawUser,
    }

    const MAX_BYTES: usize = 256 * 1024;
    let url = endpoint(client, locator.repository(), &[])?;
    let response = client
        .transport()
        .execute_bounded(client.build_get(url.as_str(), pat), cancel, MAX_BYTES)
        .await
        .map_err(classify_transport)?;
    if response.body.len() > MAX_BYTES {
        return Err(GitHubError::ResponseTooLarge { limit: MAX_BYTES }.into());
    }
    check_single(&response)?;
    let raw: Identity =
        serde_json::from_str(&response.body).map_err(|error| GitHubError::Parse {
            message: error.to_string(),
        })?;
    Ok(RepositoryIdentity {
        id: raw.id,
        locator: RepositoryLocator::new(raw.owner.login, raw.name)?,
    })
}

/// Fetch the kind of one work item using GitHub's shared Issue/PR number space.
pub async fn fetch_work_item_kind(
    client: &GitHubClient,
    pat: &Pat,
    locator: &IssueLocator,
    cancel: CancellationToken,
) -> Result<IssueResponse<crate::domain::work_item::WorkItemKind>, IssueDetailError> {
    use crate::domain::work_item::WorkItemKind;

    #[derive(Deserialize)]
    struct KindFields {
        number: u64,
        repository_url: String,
        pull_request: Option<serde_json::Map<String, serde_json::Value>>,
    }

    let response =
        fetch_issue_response(client, pat, locator, &IssueDetailLimits::default(), cancel).await?;
    let fields: KindFields =
        serde_json::from_str(&response.body).map_err(|error| GitHubError::Parse {
            message: error.to_string(),
        })?;
    let repository_path = format!("/repos/{}/{}", locator.owner(), locator.name());
    if fields.number != locator.number()
        || !github_url(&fields.repository_url, "api.github.com")
            .is_some_and(|url| url.path().eq_ignore_ascii_case(&repository_path))
    {
        return Err(IssueDetailError::InvalidResponse {
            message: "work item identity did not match the reference".into(),
        });
    }
    Ok(IssueResponse {
        value: if fields.pull_request.is_some() {
            WorkItemKind::PullRequest
        } else {
            WorkItemKind::Issue
        },
        no_store: response_no_store(&response),
    })
}

async fn fetch_issue_response(
    client: &GitHubClient,
    pat: &Pat,
    locator: &IssueLocator,
    limits: &IssueDetailLimits,
    cancel: CancellationToken,
) -> Result<HttpResponse, IssueDetailError> {
    if limits.response_bytes == 0 {
        return Err(IssueDetailError::InvalidInput {
            field: "response limit",
        });
    }
    let url = build_issue_url(client, locator, false)?;
    if cancel.is_cancelled() {
        return Err(GitHubError::Cancelled.into());
    }
    let response = client
        .transport()
        .execute_bounded(
            client.build_get(url.as_str(), pat),
            cancel.clone(),
            limits.response_bytes,
        )
        .await
        .map_err(classify_transport)?;
    if cancel.is_cancelled() {
        return Err(GitHubError::Cancelled.into());
    }
    if response.body.len() > limits.response_bytes {
        return Err(GitHubError::ResponseTooLarge {
            limit: limits.response_bytes,
        }
        .into());
    }
    check_http_status(&response)?;
    Ok(response)
}

/// Fetch one GitHub Issue by `(owner, repo, number)`.
pub async fn fetch_issue(
    client: &GitHubClient,
    pat: &Pat,
    locator: &IssueLocator,
    limits: &IssueDetailLimits,
    cancel: CancellationToken,
) -> Result<IssueResponse<IssueDetail>, IssueDetailError> {
    let response = fetch_issue_response(client, pat, locator, limits, cancel).await?;
    let raw: RawIssue =
        serde_json::from_str(&response.body).map_err(|error| GitHubError::Parse {
            message: error.to_string(),
        })?;
    if raw.pull_request.is_some() {
        return Err(IssueDetailError::NotAnIssue);
    }
    if raw.number != locator.number() {
        return Err(IssueDetailError::InvalidResponse {
            message: "issue number did not match the requested issue".into(),
        });
    }

    let detail = IssueDetail {
        id: raw.id,
        number: raw.number,
        repository: locator.repository().clone(),
        title: raw.title,
        state: IssueState::parse(&raw.state),
        state_reason: raw
            .state_reason
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(IssueStateReason::parse),
        status: raw
            .status
            .and_then(status::RawRestPlanningStatus::into_domain),
        duplicate_of: None,
        author: map_author(raw.user),
        body: normalize_body(raw.body),
        reactions: reactions::rest(&raw.reactions),
        comments_count: raw.comments,
        labels: raw
            .labels
            .into_iter()
            .filter(|label| !label.name.trim().is_empty())
            .map(|label| IssueLabel {
                name: label.name,
                color: label.color.filter(|c| !c.trim().is_empty()),
                description: label.description.filter(|d| !d.trim().is_empty()),
            })
            .collect(),
        created_at: raw.created_at,
        updated_at: raw.updated_at,
        closed_at: raw.closed_at.filter(|s| !s.trim().is_empty()),
        html_url: raw.html_url.filter(|s| !s.trim().is_empty()),
    };

    Ok(IssueResponse {
        value: detail,
        no_store: response_no_store(&response),
    })
}

fn github_url(raw: &str, host: &str) -> Option<Url> {
    let url = Url::parse(raw).ok()?;
    (url.scheme() == "https"
        && url.host_str() == Some(host)
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none())
    .then_some(url)
}

fn timeline_text(value: &serde_json::Value) -> Option<String> {
    value
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned)
}

fn timeline_user(value: &serde_json::Value) -> Option<IssueAuthor> {
    serde_json::from_value(value.clone())
        .ok()
        .and_then(map_author)
}

fn timeline_commit_link(raw: &serde_json::Value, oid: &str) -> Option<String> {
    let url = github_url(raw["commit_url"].as_str()?, "api.github.com")?;
    let ["repos", owner, repo, "commits", target] = url.path_segments()?.collect::<Vec<_>>()[..]
    else {
        return None;
    };
    if !target.eq_ignore_ascii_case(oid) {
        return None;
    }
    let repository = crate::domain::repository::RepositoryLocator::new(owner, repo).ok()?;
    Some(format!(
        "https://github.com/{}/{}/commit/{oid}",
        repository.owner(),
        repository.name()
    ))
}

fn timeline_event_object(raw: &serde_json::Value, kind: &str) -> Option<TimelineEventObject> {
    use TimelineEventObject as Object;

    let web_url = |value: &serde_json::Value| {
        github_url(value["html_url"].as_str()?, "github.com").map(String::from)
    };
    match kind {
        "labeled" | "unlabeled" => Some(Object::Label(IssueLabel {
            name: timeline_text(&raw["label"]["name"])?,
            color: timeline_text(&raw["label"]["color"]),
            description: timeline_text(&raw["label"]["description"]),
        })),
        "assigned" | "unassigned" => timeline_user(&raw["assignee"]).map(Object::User),
        "milestoned" | "demilestoned" => Some(Object::Milestone {
            title: timeline_text(&raw["milestone"]["title"])?,
            url: web_url(&raw["milestone"]),
        }),
        "review_requested" | "review_request_removed" => timeline_user(&raw["requested_reviewer"])
            .map(Object::User)
            .or_else(|| {
                let team = &raw["requested_team"];
                Some(Object::Team {
                    slug: timeline_text(&team["slug"])?,
                    url: web_url(team),
                })
            }),
        "renamed" => Some(Object::Rename {
            from: timeline_text(&raw["rename"]["from"]),
            to: timeline_text(&raw["rename"]["to"])?,
        }),
        "referenced" | "closed" | "merged" => {
            let oid = timeline_text(&raw["commit_id"]).filter(|oid| {
                oid.len() == 40 && oid.bytes().all(|byte| byte.is_ascii_hexdigit())
            })?;
            let url = timeline_commit_link(raw, &oid);
            Some(Object::CommitReference { oid, url })
        }
        _ => None,
    }
}

fn timeline_event(raw: &serde_json::Value, kind: &str, page: u32, index: usize) -> TimelineEvent {
    let review = kind == "reviewed";
    let commit = kind == "committed";
    let text = timeline_text;
    let actor = if commit {
        None
    } else {
        timeline_user(&raw[if review { "user" } else { "actor" }])
    };
    let occurred_at = if review {
        text(&raw["submitted_at"])
    } else if commit {
        text(&raw["committer"]["date"])
    } else {
        text(&raw["created_at"])
    };
    let detail = if commit {
        text(&raw["message"])
            .and_then(|message| message.lines().next().map(str::trim).map(str::to_owned))
            .filter(|subject| !subject.is_empty())
    } else {
        None
    };
    let upstream_id = text(&raw["node_id"])
        .map(|node| format!("node:{node}"))
        .or_else(|| raw["id"].as_u64().map(|id| format!("{kind}:{id}")))
        .or_else(|| text(&raw["sha"]).map(|sha| format!("{kind}:{sha}")));
    TimelineEvent {
        identity: upstream_id.map_or(
            TimelineEventIdentity::Position { page, index },
            TimelineEventIdentity::Upstream,
        ),
        kind: kind.to_owned(),
        actor,
        actor_name: if commit {
            text(&raw["author"]["name"])
        } else {
            None
        },
        occurred_at,
        detail,
        object: timeline_event_object(raw, kind).map(Box::new),
        review_state: if review {
            text(&raw["state"]).map(|state| state.to_ascii_lowercase())
        } else {
            None
        },
        state_reason: raw["state_reason"].as_str().map(IssueStateReason::parse),
        body: if review { text(&raw["body"]) } else { None },
        reactions: if review {
            reactions::rest(&raw["reactions"])
        } else {
            Default::default()
        },
        commit: commit.then(|| TimelineCommit {
            oid: text(&raw["sha"]),
            verified: raw["verification"]["verified"].as_bool(),
        }),
        cross_reference: (kind == "cross-referenced")
            .then(|| cross_reference::decode(&raw["source"]))
            .flatten()
            .map(Box::new),
    }
}

/// Fetch one bounded page of the GitHub Issue or PR timeline.
pub async fn fetch_timeline_page(
    client: &GitHubClient,
    pat: &Pat,
    locator: &IssueLocator,
    cursor: Option<&IssueCommentsCursor>,
    limits: &IssueDetailLimits,
    cancel: CancellationToken,
) -> Result<IssueResponse<IssueCommentsPage>, IssueDetailError> {
    if !(1..=100).contains(&limits.comments_per_page) || limits.response_bytes == 0 {
        return Err(IssueDetailError::InvalidInput {
            field: "comments limits",
        });
    }
    let endpoint_url = build_issue_url(client, locator, true)?;
    let origin = endpoint_url.as_str().to_string();
    let page = if let Some(cursor) = cursor {
        if !cursor.locator.same_resource(locator)
            || cursor.per_page != limits.comments_per_page
            || cursor.origin != origin
        {
            return Err(IssueDetailError::InvalidInput {
                field: "comments cursor identity",
            });
        }
        cursor.page
    } else {
        1
    };
    if page == 0 {
        return Err(IssueDetailError::InvalidInput {
            field: "comments page",
        });
    }
    if cancel.is_cancelled() {
        return Err(GitHubError::Cancelled.into());
    }

    let mut url = endpoint_url.clone();
    url.query_pairs_mut()
        .append_pair("per_page", &limits.comments_per_page.to_string())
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
    if cancel.is_cancelled() {
        return Err(GitHubError::Cancelled.into());
    }
    if response.body.len() > limits.response_bytes {
        return Err(GitHubError::ResponseTooLarge {
            limit: limits.response_bytes,
        }
        .into());
    }
    check_http_status(&response)?;

    let raw_items: Vec<serde_json::Value> =
        serde_json::from_str(&response.body).map_err(|error| GitHubError::Parse {
            message: error.to_string(),
        })?;
    if raw_items.len() > limits.comments_per_page as usize {
        return Err(IssueDetailError::InvalidResponse {
            message: "oversized timeline page".into(),
        });
    }

    let mut entries = Vec::with_capacity(raw_items.len());
    for (index, raw) in raw_items.into_iter().enumerate() {
        let kind = raw["event"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| IssueDetailError::InvalidResponse {
                message: "timeline item has no event type".into(),
            })?;
        if kind != "commented" {
            entries.push(TimelineEntry::Event(timeline_event(
                &raw, kind, page, index,
            )));
            continue;
        }
        let raw: RawComment = serde_json::from_value(raw).map_err(|error| GitHubError::Parse {
            message: error.to_string(),
        })?;
        entries.push(TimelineEntry::Comment(IssueComment {
            id: raw.id,
            author: map_author(raw.user),
            body: normalize_body(raw.body),
            reactions: reactions::rest(&raw.reactions),
            created_at: raw.created_at.unwrap_or_default(),
            updated_at: raw.updated_at.unwrap_or_default(),
            author_association: raw
                .author_association
                .filter(|assoc| !assoc.trim().is_empty() && !assoc.eq_ignore_ascii_case("NONE")),
            html_url: raw.html_url.filter(|s| !s.trim().is_empty()),
        }));
    }
    let mut unique_entries = Vec::with_capacity(entries.len());
    extend_timeline(&mut unique_entries, entries);

    let mut next = None;
    if let Some(target) = parse_link_next(response.header("link"))
        && client.url_is_trusted(&target)
        && let Ok(parsed) = Url::parse(&target)
        && timeline_link_path(&parsed, &endpoint_url, locator.number())
        && parsed.username().is_empty()
        && parsed.password().is_none()
        && parsed.fragment().is_none()
    {
        let mut pages = parsed.query_pairs().filter(|(key, _)| key == "page");
        let mut sizes = parsed.query_pairs().filter(|(key, _)| key == "per_page");
        if let Some((_, next_page)) = pages.next()
            && pages.next().is_none()
            && let Some((_, per_page)) = sizes.next()
            && sizes.next().is_none()
            && per_page.parse::<u32>().ok() == Some(limits.comments_per_page)
            && let Ok(next_page) = next_page.parse::<u32>()
            && page.checked_add(1) == Some(next_page)
        {
            next = Some(IssueCommentsCursor {
                locator: locator.clone(),
                page: next_page,
                per_page: limits.comments_per_page,
                origin,
            });
        }
    }

    Ok(IssueResponse {
        value: IssueCommentsPage {
            entries: unique_entries,
            next,
            page,
        },
        no_store: response_no_store(&response),
    })
}

// The numeric route in GitHub's Link is only a pagination hint. The cursor retains
// the original named endpoint, and subsequent requests always rebuild its URL.
fn timeline_link_path(parsed: &Url, endpoint: &Url, number: u64) -> bool {
    if parsed.path() == endpoint.path() {
        return true;
    }
    let Some((base, _)) = endpoint.path().rsplit_once("/repos/") else {
        return false;
    };
    parsed
        .path()
        .strip_prefix(base)
        .and_then(|path| path.strip_prefix("/repositories/"))
        .and_then(|path| path.split_once('/'))
        .is_some_and(|(id, tail)| {
            id.parse::<u64>().is_ok_and(|id| id > 0) && tail == format!("issues/{number}/timeline")
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::github::client::GitHubConfig;
    use crate::network::transport::{HttpRequest, HttpResponse, Transport, TransportError};
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};

    struct MockTransport {
        responses: Mutex<VecDeque<Result<HttpResponse, TransportError>>>,
        requests: Mutex<Vec<HttpRequest>>,
    }

    impl MockTransport {
        fn new(responses: Vec<Result<HttpResponse, TransportError>>) -> Arc<Self> {
            Arc::new(Self {
                responses: Mutex::new(responses.into()),
                requests: Mutex::new(Vec::new()),
            })
        }

        fn recorded(&self) -> Vec<HttpRequest> {
            self.requests.lock().unwrap().clone()
        }
    }

    impl Transport for MockTransport {
        fn execute(
            &self,
            request: HttpRequest,
            _cancel: CancellationToken,
        ) -> std::pin::Pin<
            Box<dyn std::future::Future<Output = Result<HttpResponse, TransportError>> + Send + '_>,
        > {
            self.requests.lock().unwrap().push(request);
            let next = self
                .responses
                .lock()
                .unwrap()
                .pop_front()
                .expect("mock response");
            Box::pin(async move { next })
        }

        fn execute_bounded(
            &self,
            request: HttpRequest,
            cancel: CancellationToken,
            _max_bytes: usize,
        ) -> std::pin::Pin<
            Box<dyn std::future::Future<Output = Result<HttpResponse, TransportError>> + Send + '_>,
        > {
            self.execute(request, cancel)
        }
    }

    fn client(transport: Arc<MockTransport>) -> GitHubClient {
        GitHubClient::new(GitHubConfig::default(), transport)
    }

    fn pat() -> Pat {
        Pat::new("ghp_test_token_1234567890".to_string())
    }

    fn json_response(status: u16, body: &str, headers: &[(&str, &str)]) -> HttpResponse {
        HttpResponse {
            status,
            headers: headers
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
            body: body.to_string(),
        }
    }

    #[tokio::test]
    async fn fetches_issue_with_body_author_labels_and_cache_headers() {
        let transport = MockTransport::new(vec![Ok(json_response(
            200,
            r#"{
                "id": 9001,
                "number": 42,
                "title": "Render issue detail",
                "state": "open",
                "state_reason": null,
                "user": { "id": 7, "login": "octocat", "avatar_url": "https://avatars.githubusercontent.com/u/7" },
                "body": "Hello **markdown**",
                "reactions": {"eyes": 2, "+1": 18446744073709551615, "-1": 0,
                              "heart": null, "rocket": -1, "future": 88, "total_count": 30},
                "comments": 2,
                "labels": [{ "name": "bug", "color": "d73a4a", "description": "Something is broken" }],
                "created_at": "2026-11-01T10:00:00Z",
                "updated_at": "2026-11-02T12:00:00Z",
                "closed_at": null,
                "html_url": "https://github.com/acme/widgets/issues/42"
            }"#,
            &[("etag", "\"abc\""), ("cache-control", "private, no-store")],
        ))]);
        let locator = IssueLocator::new("acme", "widgets", 42).unwrap();
        let response = fetch_issue(
            &client(transport.clone()),
            &pat(),
            &locator,
            &IssueDetailLimits::default(),
            CancellationToken::default(),
        )
        .await
        .unwrap();

        assert!(response.no_store);
        assert_eq!(response.value.number, 42);
        assert_eq!(response.value.title, "Render issue detail");
        assert_eq!(response.value.state, IssueState::Open);
        assert_eq!(
            response.value.author.as_ref().map(|a| a.login.as_str()),
            Some("octocat")
        );
        assert_eq!(response.value.body.as_deref(), Some("Hello **markdown**"));
        use crate::domain::reactions::Reaction;
        assert_eq!(
            response.value.reactions.into_iter().collect::<Vec<_>>(),
            [
                (Reaction::ThumbsUp, u64::MAX),
                (Reaction::ThumbsDown, 0),
                (Reaction::Eyes, 2)
            ]
        );
        assert_eq!(response.value.labels.len(), 1);
        assert_eq!(
            transport.recorded()[0].url,
            "https://api.github.com/repos/acme/widgets/issues/42"
        );
    }

    #[tokio::test]
    async fn normalizes_empty_body_and_handles_deleted_author() {
        let transport = MockTransport::new(vec![Ok(json_response(
            200,
            r#"{
                "id": 9002,
                "number": 7,
                "title": "No body issue",
                "state": "closed",
                "state_reason": "not_planned",
                "user": null,
                "body": "   \n  ",
                "comments": 0,
                "labels": [],
                "created_at": "2026-11-01T10:00:00Z",
                "updated_at": "2026-11-01T11:00:00Z",
                "closed_at": "2026-11-01T11:00:00Z"
            }"#,
            &[],
        ))]);
        let locator = IssueLocator::new("acme", "widgets", 7).unwrap();
        let response = fetch_issue(
            &client(transport),
            &pat(),
            &locator,
            &IssueDetailLimits::default(),
            CancellationToken::default(),
        )
        .await
        .unwrap();

        assert_eq!(response.value.body, None);
        assert!(!response.value.has_body());
        assert_eq!(response.value.author, None);
        assert_eq!(response.value.state, IssueState::Closed);
        assert_eq!(
            response.value.state_reason,
            Some(IssueStateReason::NotPlanned)
        );
    }

    #[tokio::test]
    async fn rejects_pull_request_payload_as_not_an_issue() {
        let transport = MockTransport::new(vec![Ok(json_response(
            200,
            r#"{
                "id": 9003,
                "number": 42,
                "title": "Actually a PR",
                "state": "open",
                "user": { "id": 7, "login": "octocat" },
                "body": "PR body",
                "comments": 0,
                "created_at": "2026-11-01T10:00:00Z",
                "updated_at": "2026-11-01T10:00:00Z",
                "pull_request": { "url": "https://api.github.com/repos/acme/widgets/pulls/42" }
            }"#,
            &[],
        ))]);
        let locator = IssueLocator::new("acme", "widgets", 42).unwrap();
        let err = fetch_issue(
            &client(transport),
            &pat(),
            &locator,
            &IssueDetailLimits::default(),
            CancellationToken::default(),
        )
        .await
        .unwrap_err();
        assert_eq!(err, IssueDetailError::NotAnIssue);
    }

    #[tokio::test]
    async fn classifies_missing_gone_and_permission_statuses() {
        for (status, expected) in [
            (404, IssueDetailError::GitHub(GitHubError::NotFound)),
            (410, IssueDetailError::Gone),
            (401, IssueDetailError::GitHub(GitHubError::Unauthorized)),
            (403, IssueDetailError::GitHub(GitHubError::Forbidden)),
        ] {
            let transport = MockTransport::new(vec![Ok(json_response(status, "{}", &[]))]);
            let locator = IssueLocator::new("acme", "widgets", 5).unwrap();
            let err = fetch_issue(
                &client(transport),
                &pat(),
                &locator,
                &IssueDetailLimits::default(),
                CancellationToken::default(),
            )
            .await
            .unwrap_err();
            assert_eq!(err, expected, "status {status}");
        }
    }

    #[tokio::test]
    async fn keeps_mixed_source_order_and_distinct_anonymous_events_across_pages() {
        let first = r#"[
          {"event":"labeled","id":101,"created_at":"2026-11-01T12:00:00Z","actor":{"login":"maintainer"},"label":{"name":"bug","color":"d73a4a"}},
          {"event":"commented","id":101,"created_at":"2026-11-01T12:00:00Z","user":{"login":"reporter"},"body":"first"},
          {"event":"cross-referenced","created_at":"2026-11-01T12:00:00Z","source":{"type":"issue","issue":{"id":77,"number":3956,"title":"Reference A","state":"closed","state_reason":"completed","html_url":"https://github.com/cloudflare/vinext/issues/3956"}}},
          {"event":"committed","sha":"abc","author":{"name":"Git author"},"committer":{"date":"2026-10-31T12:00:00Z"},"message":"Commit subject\nBody"}
        ]"#;
        let second = r#"[
          {"event":"commented","id":101,"created_at":"2026-11-01T12:00:00Z","user":{"login":"reporter"},"body":"first"},
          {"event":"cross-referenced","created_at":"2026-11-01T12:00:00Z","source":{"type":"issue","issue":{"id":77,"number":3956,"title":"Reference A","state":"closed","state_reason":"completed","html_url":"https://github.com/cloudflare/vinext/issues/3956"}}},
          {"event":"cross-referenced","created_at":"2026-11-01T12:00:00Z","source":{"type":"issue","issue":{"id":78,"number":3226,"title":"Reference B","state":"open","pull_request":{"merged_at":null},"repository_url":"https://api.github.com/repos/cloudflare/vinext"}}},
          {"event":"future_event","actor":null},
          {"event":"reviewed","id":203,"user":{"login":"reviewer"},"state":"APPROVED","submitted_at":"2026-11-01T12:00:01Z","body":"Looks **good**"},
          {"event":"merged","id":304,"actor":{"login":"merger"},"created_at":"2026-11-01T12:00:02Z"},
          {"event":"merged","id":304,"actor":{"login":"merger"},"created_at":"2026-11-01T12:00:02Z"},
          {"event":"commented","id":102,"user":null,"created_at":null}
        ]"#;
        let gh = client(MockTransport::new(vec![
            Ok(json_response(
                200,
                first,
                &[(
                    "link",
                    r#"<https://api.github.com/repositories/10/issues/42/timeline?per_page=8&page=2>; rel="next""#,
                )],
            )),
            Ok(json_response(200, second, &[])),
        ]));
        let limits = IssueDetailLimits {
            comments_per_page: 8,
            ..Default::default()
        };
        let locator = IssueLocator::new("acme", "widgets", 42).unwrap();
        let mut first = fetch_timeline_page(
            &gh,
            &pat(),
            &locator,
            None,
            &limits,
            CancellationToken::default(),
        )
        .await
        .unwrap()
        .value;
        let second = fetch_timeline_page(
            &gh,
            &pat(),
            &locator,
            first.next.as_ref(),
            &limits,
            CancellationToken::default(),
        )
        .await
        .unwrap()
        .value;
        extend_timeline(&mut first.entries, second.entries);
        let [
            TimelineEntry::Event(label),
            TimelineEntry::Comment(comment),
            TimelineEntry::Event(ref_a),
            TimelineEntry::Event(commit),
            TimelineEntry::Event(ref_a_again),
            TimelineEntry::Event(ref_b),
            TimelineEntry::Event(unknown),
            TimelineEntry::Event(review),
            TimelineEntry::Event(merge),
            TimelineEntry::Comment(ghost),
        ] = &first.entries[..]
        else {
            panic!("unexpected source order: {:?}", first.entries);
        };
        assert_eq!(label.kind, "labeled");
        let saved_label: TimelineEvent =
            serde_json::from_value(serde_json::to_value(label).unwrap()).unwrap();
        assert!(
            matches!(saved_label.object.as_deref(), Some(TimelineEventObject::Label(label))
            if label.name == "bug" && label.color.as_deref() == Some("d73a4a"))
        );
        assert_eq!(comment.author.as_ref().unwrap().login, "reporter");
        let issue = ref_a.cross_reference.as_ref().unwrap();
        assert_eq!(issue.title, "Reference A");
        assert_eq!(issue.target.number, 3956);
        assert!(!issue.target.pull_request);
        assert_eq!(
            issue.state,
            crate::domain::issue_detail::TimelineReferenceState::Issue(
                IssueState::Closed,
                Some(IssueStateReason::Completed)
            )
        );
        assert_ne!(ref_a.identity, ref_a_again.identity);
        assert_eq!(ref_a_again.cross_reference, ref_a.cross_reference);
        let pr = ref_b.cross_reference.as_ref().unwrap();
        assert_eq!(pr.title, "Reference B");
        assert_eq!(pr.target.number, 3226);
        assert_eq!(pr.target.owner, "cloudflare");
        assert_eq!(pr.target.repository, "vinext");
        assert!(pr.target.pull_request);
        assert_eq!(
            pr.state,
            crate::domain::issue_detail::TimelineReferenceState::PullRequest(
                crate::domain::pr_conversation::State::Open,
                false
            )
        );
        let cached: TimelineEvent =
            serde_json::from_value(serde_json::to_value(ref_b).unwrap()).unwrap();
        assert_eq!(&cached, ref_b);
        let mut legacy = serde_json::to_value(ref_b).unwrap();
        legacy.as_object_mut().unwrap().remove("cross_reference");
        legacy["detail"] = serde_json::json!("Legacy reference title");
        let legacy: TimelineEvent = serde_json::from_value(legacy).unwrap();
        assert!(legacy.cross_reference.is_none());
        assert_eq!(legacy.detail.as_deref(), Some("Legacy reference title"));
        assert_eq!(commit.occurred_at.as_deref(), Some("2026-10-31T12:00:00Z"));
        assert_eq!(commit.actor_name.as_deref(), Some("Git author"));
        assert_eq!(commit.detail.as_deref(), Some("Commit subject"));
        assert_eq!(commit.commit.as_ref().unwrap().verified, None);
        let mut legacy = serde_json::to_value(commit).unwrap();
        legacy.as_object_mut().unwrap().remove("commit");
        let legacy: TimelineEvent = serde_json::from_value(legacy).unwrap();
        assert!(legacy.commit.is_none());
        assert_eq!(legacy.actor_name, commit.actor_name);
        assert_eq!(legacy.detail, commit.detail);
        assert!(unknown.occurred_at.is_none());
        assert_eq!(review.actor.as_ref().unwrap().login, "reviewer");
        assert_eq!(review.review_state.as_deref(), Some("approved"));
        assert_eq!(review.body.as_deref(), Some("Looks **good**"));
        assert_eq!(merge.actor.as_ref().unwrap().login, "merger");
        assert!(ghost.author.is_none() && ghost.created_at.is_empty());
        assert!(second.next.is_none());
    }

    #[test]
    fn timeline_commit_reference_uses_only_a_matching_upstream_target() {
        let oid = "1234567890abcdef1234567890abcdef12345678";
        let mut event = serde_json::json!({
            "commit_id": oid,
            "commit_url": format!("https://api.github.com/repos/fork/widgets/commits/{oid}")
        });
        assert_eq!(
            timeline_event_object(&event, "referenced"),
            Some(TimelineEventObject::CommitReference {
                oid: oid.into(),
                url: Some(format!("https://github.com/fork/widgets/commit/{oid}")),
            })
        );
        event["commit_url"] =
            serde_json::json!("https://api.github.com/repos/fork/widgets/commits/another-object");
        assert_eq!(
            timeline_event_object(&event, "referenced"),
            Some(TimelineEventObject::CommitReference {
                oid: oid.into(),
                url: None
            })
        );
    }

    #[tokio::test]
    async fn attaches_linked_authors_only_to_matching_commits_in_the_batch() {
        const SHA: &str = "71184f0db25036a80ad080bf4564b3e728486fe2";
        let requests: Vec<_> = ["exact", "wrong-oid", "denied", "unlinked"]
            .into_iter()
            .map(|id| {
                let raw =
                    serde_json::json!({"node_id": id, "sha": SHA, "author": {"name": "Git name"}});
                commit_authors::CommitIdentity::from_event(&timeline_event(&raw, "committed", 1, 0))
                    .unwrap()
            })
            .collect();
        let author = serde_json::json!({"user": {
            "login": "github-actions[bot]", "databaseId": 41898282,
            "avatarUrl": "https://avatars.githubusercontent.com/in/15368?v=4"
        }});
        let reply = serde_json::json!({
            "data": {"nodes": [
                {"id": "exact", "oid": SHA, "author": author},
                {"id": "wrong-oid", "oid": "1111111111111111111111111111111111111111", "author": author},
                {"id": "denied", "oid": SHA, "author": author},
                {"id": "unlinked", "oid": SHA, "author": {"user": null}}
            ]},
            "errors": [{"type": "FORBIDDEN", "path": ["nodes", 2, "author"]}]
        });
        let gh = client(MockTransport::new(vec![Ok(json_response(
            200,
            &reply.to_string(),
            &[],
        ))]));
        let authors = commit_authors::fetch(&gh, &pat(), requests, CancellationToken::default())
            .await
            .unwrap();
        assert_eq!(authors.len(), 1);
        let author = authors.values().next().unwrap();
        assert_eq!(author.id, Some(41898282));
        assert_eq!(author.login, "github-actions[bot]");
        assert_eq!(
            author.avatar_url.as_deref(),
            Some("https://avatars.githubusercontent.com/in/15368?v=4")
        );
    }

    #[tokio::test]
    async fn paginates_timeline_and_rejects_mismatched_cursor_or_untrusted_link() {
        let transport = MockTransport::new(vec![
            Ok(json_response(
                200,
                r#"[{
                    "event": "commented",
                    "id": 101,
                    "user": { "id": 8, "login": "alice" },
                    "body": "First comment",
                    "created_at": "2026-11-01T12:00:00Z",
                    "updated_at": "2026-11-01T12:00:00Z",
                    "author_association": "CONTRIBUTOR"
                }]"#,
                &[(
                    "link",
                    r#"<https://api.github.com/repositories/12345/issues/42/timeline?per_page=1&page=2>; rel="next""#,
                )],
            )),
            Ok(json_response(
                200,
                r#"[{
                    "event": "commented",
                    "id": 102,
                    "user": { "id": 9, "login": "bob" },
                    "body": "Second comment",
                    "created_at": "2026-11-01T13:00:00Z",
                    "updated_at": "2026-11-01T13:00:00Z",
                    "author_association": "NONE"
                }]"#,
                &[(
                    "link",
                    r#"<https://evil.example/repos/acme/widgets/issues/42/timeline?per_page=1&page=3>; rel="next""#,
                )],
            )),
        ]);
        let locator = IssueLocator::new("acme", "widgets", 42).unwrap();
        let other = IssueLocator::new("acme", "other", 42).unwrap();
        let limits = IssueDetailLimits {
            comments_per_page: 1,
            response_bytes: 1024 * 1024,
        };
        let gh = client(transport.clone());

        let page1 = fetch_timeline_page(
            &gh,
            &pat(),
            &locator,
            None,
            &limits,
            CancellationToken::default(),
        )
        .await
        .unwrap();
        let [TimelineEntry::Comment(comment)] = &page1.value.entries[..] else {
            panic!("expected one comment")
        };
        assert_eq!(comment.author_association.as_deref(), Some("CONTRIBUTOR"));
        let cursor = page1.value.next.clone().expect("page 2 cursor");
        assert_eq!(cursor.page(), 2);

        // Cursor from acme/widgets #42 cannot be used on acme/other #42.
        let mismatch = fetch_timeline_page(
            &gh,
            &pat(),
            &other,
            Some(&cursor),
            &limits,
            CancellationToken::default(),
        )
        .await
        .unwrap_err();
        assert_eq!(
            mismatch,
            IssueDetailError::InvalidInput {
                field: "comments cursor identity"
            }
        );

        let page2 = fetch_timeline_page(
            &gh,
            &pat(),
            &locator,
            Some(&cursor),
            &limits,
            CancellationToken::default(),
        )
        .await
        .unwrap();
        let [TimelineEntry::Comment(comment)] = &page2.value.entries[..] else {
            panic!("expected one comment")
        };
        assert_eq!(comment.author_association, None);
        assert_eq!(
            transport.recorded()[1].url,
            "https://api.github.com/repos/acme/widgets/issues/42/timeline?per_page=1&page=2"
        );
        assert!(
            page2.value.next.is_none(),
            "untrusted host next link must be ignored"
        );
    }

    #[tokio::test]
    async fn timeline_classifies_rest_bot_and_human_authors_from_user_type() {
        let transport = MockTransport::new(vec![Ok(json_response(
            200,
            r#"[
                {
                    "event": "commented",
                    "id": 901,
                    "user": {
                        "id": 167837488,
                        "login": "pkg-pr-new[bot]",
                        "type": "Bot",
                        "avatar_url": "https://avatars.githubusercontent.com/in/883463?v=4"
                    },
                    "body": "Preview build ready.",
                    "created_at": "2026-11-21T10:00:00Z",
                    "updated_at": "2026-11-21T10:00:00Z"
                },
                {
                    "event": "commented",
                    "id": 902,
                    "user": {
                        "id": 199175422,
                        "login": "chatgpt-codex-connector[bot]",
                        "type": "Bot",
                        "avatar_url": "https://avatars.githubusercontent.com/in/1144995?v=4"
                    },
                    "body": "Codex Review Summary: Completed",
                    "created_at": "2026-11-21T10:05:00Z",
                    "updated_at": "2026-11-21T10:05:00Z"
                },
                {
                    "event": "commented",
                    "id": 903,
                    "user": {
                        "id": 8,
                        "login": "alice",
                        "type": "User",
                        "avatar_url": "https://avatars.githubusercontent.com/u/8"
                    },
                    "body": "Looks good.",
                    "created_at": "2026-11-21T10:10:00Z",
                    "updated_at": "2026-11-21T10:10:00Z"
                }
            ]"#,
            &[],
        ))]);
        let locator = IssueLocator::new("cloudflare", "vinext", 3768).unwrap();
        let page = fetch_timeline_page(
            &client(transport),
            &pat(),
            &locator,
            None,
            &IssueDetailLimits::default(),
            CancellationToken::default(),
        )
        .await
        .unwrap()
        .value;
        let [
            TimelineEntry::Comment(pkg_pr_new),
            TimelineEntry::Comment(codex),
            TimelineEntry::Comment(human),
        ] = &page.entries[..]
        else {
            panic!("expected 3 comments");
        };
        let pkg_author = pkg_pr_new.author.as_ref().unwrap();
        assert_eq!(pkg_author.is_bot, Some(true));
        assert!(pkg_author.is_bot());

        let codex_author = codex.author.as_ref().unwrap();
        assert_eq!(codex_author.is_bot, Some(true));
        assert!(codex_author.is_bot());

        let human_author = human.author.as_ref().unwrap();
        assert_eq!(human_author.is_bot, Some(false));
        assert!(!human_author.is_bot());
    }
}
