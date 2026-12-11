//! Typed, account-scoped search across GitHub's REST search endpoints.

use reqwest::Url;
use serde::Deserialize;
use serde_json::Value;

use crate::auth::token::Pat;
use crate::domain::error::{GitHubError, RateLimitKind, RetryAfter};
use crate::domain::home::Login;
use crate::domain::repository::{ObjectSha, RepositoryLocator, RepositoryPath};
use crate::github::client::GitHubClient;
use crate::github::error::{classify_status, classify_transport};
use crate::github::headers::{parse_link_next, parse_sso_header};
use crate::network::cancel::CancellationToken;
use crate::network::transport::HttpResponse;

#[cfg(test)]
#[path = "search/tests.rs"]
mod palette_api_tests;

const PER_PAGE: u32 = 20;
const RESULT_LIMIT: u32 = 1_000;
const RESPONSE_BYTES: usize = 4 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Category {
    Repositories,
    People,
    Issues,
    PullRequests,
    Code,
    Commits,
}

impl Category {
    pub(crate) const ALL: [Self; 6] = [
        Self::Repositories,
        Self::People,
        Self::Issues,
        Self::PullRequests,
        Self::Code,
        Self::Commits,
    ];

    fn endpoint(self) -> &'static str {
        match self {
            Self::Repositories => "search/repositories",
            Self::People => "search/users",
            Self::Issues | Self::PullRequests => "search/issues",
            Self::Code => "search/code",
            Self::Commits => "search/commits",
        }
    }

    fn query(self, query: &str) -> String {
        match self {
            Self::Issues => format!("{query} is:issue"),
            Self::PullRequests => format!("{query} is:pull-request"),
            _ => query.to_owned(),
        }
    }

    pub(crate) fn rate_bucket(self) -> usize {
        match self {
            Self::People => 0,
            Self::Code => 1,
            _ => 2,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Target {
    Repository(RepositoryLocator),
    User(String),
    Organization(Url),
    Issue(RepositoryLocator, u64),
    PullRequest(RepositoryLocator, u64),
    Code(Url),
    Commit(Url),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Hit {
    pub label: String,
    pub target: Target,
}

pub(crate) struct Page {
    pub hits: Vec<Hit>,
    pub next: Option<u32>,
    pub incomplete: bool,
    pub capped: bool,
}

#[derive(Deserialize)]
struct Envelope {
    total_count: u64,
    incomplete_results: bool,
    items: Vec<Value>,
}

#[derive(Deserialize)]
struct Repository {
    full_name: String,
}

#[derive(Deserialize)]
struct Person {
    login: String,
    #[serde(rename = "type")]
    kind: String,
}

#[derive(Deserialize)]
struct Item {
    repository_url: String,
    number: u64,
    title: String,
    pull_request: Option<Value>,
}

#[derive(Deserialize)]
struct Code {
    path: String,
    html_url: String,
    repository: Repository,
}

#[derive(Deserialize)]
struct Commit {
    sha: String,
    repository: Repository,
    commit: CommitDetails,
}

#[derive(Deserialize)]
struct CommitDetails {
    message: String,
}

pub(crate) fn repository_locator(text: &str) -> Option<RepositoryLocator> {
    let (owner, name) = text.trim().split_once('/')?;
    Login::new(owner).ok()?;
    if name.len() > 100
        || !name
            .bytes()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, b'.' | b'-' | b'_'))
    {
        return None;
    }
    RepositoryLocator::new(owner, name).ok()
}

fn trusted_url(raw: &str, host: &str) -> Option<Url> {
    let url = Url::parse(raw).ok()?;
    (url.scheme() == "https"
        && url.host_str() == Some(host)
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none())
    .then_some(url)
}

fn web_url(parts: impl IntoIterator<Item = impl AsRef<str>>) -> Url {
    let mut url = Url::parse("https://github.com/").expect("fixed GitHub web origin");
    url.path_segments_mut()
        .expect("hierarchical URL")
        .pop_if_empty()
        .extend(parts);
    url
}

fn full_name(repo: &RepositoryLocator) -> String {
    format!("{}/{}", repo.owner(), repo.name())
}

fn parse_hit(category: Category, value: Value) -> Option<Hit> {
    let (label, target) = match category {
        Category::Repositories => {
            let raw: Repository = serde_json::from_value(value).ok()?;
            let repo = repository_locator(&raw.full_name)?;
            (raw.full_name, Target::Repository(repo))
        }
        Category::People => {
            let Person { login, kind } = serde_json::from_value(value).ok()?;
            Login::new(&login).ok()?;
            match kind.as_str() {
                "User" => (format!("{login} · User"), Target::User(login)),
                "Organization" => {
                    let url = web_url([&login]);
                    (format!("{login} · Organization"), Target::Organization(url))
                }
                _ => return None,
            }
        }
        Category::Issues | Category::PullRequests => {
            let raw: Item = serde_json::from_value(value).ok()?;
            let url = trusted_url(&raw.repository_url, "api.github.com")?;
            let repo = repository_locator(url.path().strip_prefix("/repos/")?)?;
            let is_pr = match raw.pull_request {
                Some(Value::Object(_)) => true,
                None => false,
                _ => return None,
            };
            if raw.number == 0 || is_pr != (category == Category::PullRequests) {
                return None;
            }
            let label = format!("{} #{} · {}", full_name(&repo), raw.number, raw.title);
            let target = if is_pr {
                Target::PullRequest(repo, raw.number)
            } else {
                Target::Issue(repo, raw.number)
            };
            (label, target)
        }
        Category::Code => {
            let raw: Code = serde_json::from_value(value).ok()?;
            let repo = repository_locator(&raw.repository.full_name)?;
            let path = RepositoryPath::new(raw.path).ok()?;
            let source = trusted_url(&raw.html_url, "github.com")?;
            let mut parts = source.path_segments()?;
            if !parts.next()?.eq_ignore_ascii_case(repo.owner())
                || !parts.next()?.eq_ignore_ascii_case(repo.name())
                || parts.next()? != "blob"
            {
                return None;
            }
            // The HTML result carries a commit SHA; the outer `sha` is the blob's identity.
            let revision = ObjectSha::new(parts.next()?).ok()?;
            let url = web_url(
                [repo.owner(), repo.name(), "blob", revision.as_str()]
                    .into_iter()
                    .chain(path.as_str().split('/')),
            );
            (
                format!("{} · {}", path.as_str(), full_name(&repo)),
                Target::Code(url),
            )
        }
        Category::Commits => {
            let raw: Commit = serde_json::from_value(value).ok()?;
            let repo = repository_locator(&raw.repository.full_name)?;
            let sha = ObjectSha::new(raw.sha).ok()?;
            let url = web_url([repo.owner(), repo.name(), "commit", sha.as_str()]);
            let subject = raw.commit.message.lines().next().unwrap_or_default();
            let short = &sha.as_str()[..7];
            (
                format!("{} {short} · {subject}", full_name(&repo)),
                Target::Commit(url),
            )
        }
    };
    Some(Hit { label, target })
}

pub(crate) fn response_error(response: &HttpResponse) -> Option<GitHubError> {
    let mut error = classify_status(response)?;
    if error == GitHubError::Forbidden
        && serde_json::from_str::<Value>(&response.body).is_ok_and(|body| {
            body["message"]
                .as_str()
                .is_some_and(|message| message.contains("secondary rate limit"))
        })
    {
        return Some(GitHubError::RateLimited {
            retry: RetryAfter {
                kind: RateLimitKind::Secondary,
                seconds: None,
            },
        });
    }
    if let GitHubError::RateLimited { retry } = &mut error
        && retry.seconds.is_none()
        && retry.kind == RateLimitKind::Primary
    {
        let now = std::time::UNIX_EPOCH
            .elapsed()
            .unwrap_or_default()
            .as_secs();
        retry.seconds = response
            .rate_limit()
            .reset
            .and_then(|reset| u32::try_from(reset.saturating_sub(now)).ok());
    }
    Some(error)
}

pub(crate) async fn fetch(
    client: &GitHubClient,
    pat: &Pat,
    category: Category,
    query: &str,
    page: u32,
    cancel: CancellationToken,
) -> Result<Page, GitHubError> {
    if query.trim().is_empty() || !(1..=RESULT_LIMIT / PER_PAGE).contains(&page) {
        return Err(GitHubError::UnexpectedStatus { status: 422 });
    }
    let mut url = Url::parse(&client.config().base_url)
        .and_then(|base| base.join(category.endpoint()))
        .map_err(|_| GitHubError::Parse {
            message: "invalid search endpoint".into(),
        })?;
    url.query_pairs_mut()
        .append_pair("q", &category.query(query.trim()))
        .append_pair("per_page", &PER_PAGE.to_string())
        .append_pair("page", &page.to_string());
    let mut request = client.build_get(url.as_str(), pat);
    // The users index is public and its documented search endpoint does not accept authentication.
    if category == Category::People {
        request
            .headers
            .retain(|(name, _)| !name.eq_ignore_ascii_case("authorization"));
    }
    let response = client
        .transport()
        .execute_bounded(request, cancel.clone(), RESPONSE_BYTES)
        .await
        .map_err(classify_transport)?;
    if cancel.is_cancelled() {
        return Err(GitHubError::Cancelled);
    }
    if response.body.len() > RESPONSE_BYTES {
        return Err(GitHubError::ResponseTooLarge {
            limit: RESPONSE_BYTES,
        });
    }
    if let Some(error) = response_error(&response) {
        return Err(error);
    }
    let parsed: Envelope =
        serde_json::from_str(&response.body).map_err(|error| GitHubError::Parse {
            message: error.to_string(),
        })?;
    // GitHub's Link is an availability signal. Rebuild the next URL from the same query and page
    // counter, so a server-supplied URL cannot move credentials or change the search's scope.
    let next = ((page * PER_PAGE) < RESULT_LIMIT
        && parse_link_next(response.header("link")).is_some())
    .then_some(page + 1);
    let mut incomplete =
        parsed.incomplete_results || parse_sso_header(response.header("x-github-sso")).is_some();
    incomplete |= parsed.items.len() > PER_PAGE as usize;
    let mut hits = Vec::new();
    for item in parsed.items.into_iter().take(PER_PAGE as usize) {
        if let Some(hit) = parse_hit(category, item) {
            hits.push(hit);
        } else {
            incomplete = true;
        }
    }
    Ok(Page {
        hits,
        next,
        incomplete,
        capped: parsed.total_count > u64::from(RESULT_LIMIT),
    })
}
