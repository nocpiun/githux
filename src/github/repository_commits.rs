//! Bounded REST history and commit totals for a repository ref.

use reqwest::Url;
use serde::Deserialize;

use super::GitHubClient;
use super::error::classify_transport;
use super::headers::{parse_link_relation, parse_sso_header};
use super::repository::{
    RepositoryLimits, check_single, decode, invalid_response, response_metadata,
};
use crate::auth::token::Pat;
use crate::domain::repository::{RepositoryError, RepositoryIdentity, RepositoryResponseMetadata};
use crate::domain::repository_commits::{CommitEntry, CommitPage, CommitQuery};
use crate::network::cancel::CancellationToken;

#[derive(Deserialize)]
struct RestEntry {
    sha: String,
    commit: RestCommit,
    #[serde(default)]
    author: Option<RestGitHubAuthor>,
    parents: Vec<RestParent>,
}

#[derive(Deserialize)]
struct RestCommit {
    message: String,
    author: Option<RestAuthor>,
    #[serde(default)]
    committer: Option<RestAuthor>,
    #[serde(default)]
    verification: Option<RestVerification>,
}

#[derive(Deserialize)]
struct RestAuthor {
    name: Option<String>,
    date: Option<String>,
}

#[derive(Deserialize)]
struct RestVerification {
    #[serde(default)]
    verified: bool,
}

#[derive(Deserialize)]
struct RestGitHubAuthor {
    id: Option<u64>,
    #[serde(default)]
    login: Option<String>,
    #[serde(default)]
    avatar_url: Option<String>,
    #[serde(rename = "type", default)]
    user_type: Option<String>,
}

#[derive(Deserialize)]
struct RestParent {
    sha: String,
}

pub(crate) struct CommitResponse {
    pub(crate) page: Result<CommitPage, RepositoryError>,
    pub(crate) metadata: RepositoryResponseMetadata,
}

pub(crate) async fn fetch(
    client: &GitHubClient,
    pat: &Pat,
    repository: &RepositoryIdentity,
    query: &CommitQuery,
    limits: &RepositoryLimits,
    cancel: CancellationToken,
) -> Result<CommitResponse, RepositoryError> {
    let mut url =
        Url::parse(&client.config().base_url).map_err(|_| RepositoryError::InvalidInput {
            field: "API base URL",
        })?;
    if url.query().is_some() || url.fragment().is_some() {
        return Err(RepositoryError::InvalidInput {
            field: "API base URL",
        });
    }
    // GitHub advertises this numeric collection in Link. Request it directly so a
    // deleted repository's locator cannot address a replacement repository.
    url.path_segments_mut()
        .map_err(|_| RepositoryError::InvalidInput {
            field: "API base URL",
        })?
        .pop_if_empty()
        .extend(["repositories", &repository.id().to_string(), "commits"]);
    let sha = query.sha_parameter();
    {
        let mut pairs = url.query_pairs_mut();
        if let Some(sha) = &sha {
            pairs.append_pair("sha", sha);
        }
        pairs.append_pair("per_page", &query.per_page().to_string());
        pairs.append_pair("page", &query.page().to_string());
    }
    if !client.url_is_trusted(url.as_str()) {
        return Err(RepositoryError::InvalidInput {
            field: "API origin",
        });
    }
    let response = client
        .transport()
        .execute_bounded(
            client.build_get(url.as_str(), pat),
            cancel,
            limits.response_bytes,
        )
        .await
        .map_err(classify_transport)?;
    Ok(CommitResponse {
        page: parse_page(&response, &url, sha.as_deref(), query, limits),
        metadata: response_metadata(&response),
    })
}

fn parse_page(
    response: &crate::network::transport::HttpResponse,
    url: &Url,
    sha: Option<&str>,
    query: &CommitQuery,
    limits: &RepositoryLimits,
) -> Result<CommitPage, RepositoryError> {
    let summary = matches!(query, CommitQuery::Summary(_));
    if response.status == 409 && query.page() == 1 {
        #[derive(Deserialize)]
        struct Conflict {
            message: String,
        }
        if parse_sso_header(response.header("x-github-sso")).is_none()
            && decode::<Conflict>(response, limits)
                .is_ok_and(|body| body.message.trim_end_matches('.') == "Git Repository is empty")
        {
            return Ok(CommitPage {
                entries: Vec::new(),
                has_next: false,
                total_count: summary.then_some(0),
            });
        }
    }
    check_single(response)?;
    let link = response.header("link");
    let has_next = match parse_link_relation(link, "next") {
        Some(next) if valid_next(url, &next, sha, query.page(), query.per_page()) => true,
        None if link.is_none_or(|header| !header.contains("next")) => false,
        _ => return Err(invalid_response("invalid commit history continuation")),
    };
    let entries: Vec<_> = decode::<Vec<RestEntry>>(response, limits)?
        .into_iter()
        .map(|entry| {
            let (git_author, author_date) = entry
                .commit
                .author
                .map_or((None, None), |author| (author.name, author.date));
            let date =
                author_date.or_else(|| entry.commit.committer.and_then(|committer| committer.date));
            let (author_login, author_id, author_avatar_url, author_is_bot) = match entry.author {
                Some(user) => {
                    let login = user
                        .login
                        .as_deref()
                        .map(str::trim)
                        .filter(|value| !value.is_empty())
                        .map(str::to_owned);
                    let is_bot = user
                        .user_type
                        .as_deref()
                        .map(str::trim)
                        .is_some_and(|kind| kind.eq_ignore_ascii_case("Bot"))
                        || login
                            .as_deref()
                            .is_some_and(|value| value.ends_with("[bot]"));
                    let avatar_url = user
                        .avatar_url
                        .as_deref()
                        .map(str::trim)
                        .filter(|value| !value.is_empty())
                        .map(str::to_owned);
                    (login, user.id.filter(|id| *id != 0), avatar_url, is_bot)
                }
                None => (None, None, None, false),
            };
            let verified = entry
                .commit
                .verification
                .is_some_and(|verification| verification.verified);
            CommitEntry {
                sha: entry.sha.to_ascii_lowercase(),
                message: entry.commit.message,
                author: git_author
                    .filter(|name| !name.trim().is_empty())
                    .or_else(|| author_login.clone())
                    .unwrap_or_else(|| "Unknown author".to_string()),
                author_login,
                author_id,
                author_avatar_url,
                author_is_bot,
                date,
                verified,
                parents: entry
                    .parents
                    .into_iter()
                    .map(|parent| parent.sha.to_ascii_lowercase())
                    .collect(),
            }
        })
        .collect();
    let total_count = match (summary, has_next) {
        (false, _) => None,
        (true, true) => parse_link_relation(link, "last")
            .and_then(|last| linked_page(url, &last, sha, 1))
            .filter(|last| *last >= 2),
        (true, false) if link.is_none_or(str::is_empty) => Some(entries.len() as u32),
        (true, false) => return Err(invalid_response("unconfirmed end of commit history")),
    };
    let page = CommitPage {
        entries,
        has_next,
        total_count,
    };
    page.validate(query)?;
    Ok(page)
}

fn valid_next(current: &Url, target: &str, sha: Option<&str>, page: u32, size: usize) -> bool {
    linked_page(current, target, sha, size).is_some_and(|next| Some(next) == page.checked_add(1))
}

fn linked_page(current: &Url, target: &str, sha: Option<&str>, size: usize) -> Option<u32> {
    let next = current.join(target).ok()?;
    if next.origin() != current.origin()
        || !next.username().is_empty()
        || next.password().is_some()
        || next.fragment().is_some()
        || next.path() != current.path()
    {
        return None;
    }
    let mut next_page = None;
    let mut next_sha = None;
    let mut per_page = None;
    for (key, value) in next.query_pairs() {
        match key.as_ref() {
            "page" if next_page.is_none() => next_page = Some(value),
            "sha" if next_sha.is_none() => next_sha = Some(value),
            "per_page" if per_page.is_none() => per_page = Some(value),
            _ => return None,
        }
    }
    let page_size = per_page
        .as_deref()
        .and_then(|value| value.parse::<usize>().ok());
    if next_sha.as_deref() != sha || page_size != Some(size) {
        return None;
    }
    next_page?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::network::transport::{HttpResponse, json_response};

    #[test]
    fn commit_history_count_uses_only_a_matching_last_page_or_confirmed_end() {
        let url =
            Url::parse("https://api.github.com/repositories/42/commits?per_page=1&page=1").unwrap();
        let query = CommitQuery::Summary(None);
        let limits = RepositoryLimits::default();
        let mut response = json_response(
            200,
            r#"[{"sha":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","commit":{"message":"tip"},"parents":[]}]"#,
        );
        let count = |response: &HttpResponse| {
            parse_page(response, &url, None, &query, &limits)
                .unwrap()
                .total_count
        };
        assert_eq!(count(&response), Some(1));
        let last = "<?per_page=1&page=2381>; rel=\"last\"";
        let next = "<?per_page=1&page=2>; rel=\"next\"";
        response
            .headers
            .push(("link".into(), format!("{next}, {last}")));
        assert_eq!(count(&response), Some(2381));
        let header = response.headers.last_mut().unwrap();
        header.1 = format!("{next}, </repositories/43/commits?per_page=1&page=2381>; rel=\"last\"");
        assert_eq!(count(&response), None);
        assert_eq!(
            count(&json_response(
                409,
                r#"{"message":"Git Repository is empty."}"#
            )),
            Some(0)
        );
    }

    #[test]
    fn commit_history_continuation_preserves_repository_ref_and_page_size() {
        let url = Url::parse("https://api.github.com/repositories/42/commits").unwrap();
        let sha = Some("refs/heads/feature/a+b");
        let valid = "?sha=refs%2Fheads%2Ffeature%2Fa%2Bb&per_page=30&page=2";
        let valid_page =
            |url: &Url, target: &str, sha, page| valid_next(url, target, sha, page, 30);
        assert!(valid_page(&url, valid, sha, 1));
        assert!(!valid_page(&url, valid, sha, 2));
        assert!(!valid_page(&url, valid, Some("refs/heads/main"), 1));
        assert!(!valid_page(&url, &valid.replace("30", "100"), sha, 1));
        assert!(!valid_next(&url, valid, sha, 1, 1));
        assert!(!valid_page(
            &url,
            &format!("/repositories/43/commits{valid}"),
            sha,
            1
        ));
        assert!(!valid_page(
            &url,
            &format!("https://example.com/repositories/42/commits{valid}"),
            sha,
            1
        ));
        assert!(!valid_page(&url, &format!("{valid}&page=2"), sha, 1));
    }

    #[test]
    fn commit_entry_parses_linked_author_bot_verification_body_and_legacy_cache() {
        let url = Url::parse("https://api.github.com/repositories/42/commits?per_page=30&page=1")
            .unwrap();
        let query = CommitQuery::First(None);
        let limits = RepositoryLimits::default();
        let response = json_response(
            200,
            r#"[
                {
                    "sha": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                    "commit": {
                        "message": "feat(ui): 优化提交列表\n\nBody line 1\n  indented line 2",
                        "author": {"name": "Octo Cat", "date": "2026-11-25T16:40:00Z"},
                        "verification": {"verified": true}
                    },
                    "author": {
                        "id": 101,
                        "login": "octo",
                        "avatar_url": "https://avatars.githubusercontent.com/u/101?v=4",
                        "type": "User"
                    },
                    "parents": [{"sha": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"}]
                },
                {
                    "sha": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
                    "commit": {
                        "message": "chore(deps): bump crate",
                        "author": {"name": "dependabot[bot]"},
                        "committer": {"name": "GitHub", "date": "2026-11-24T10:00:00Z"},
                        "verification": {"verified": false}
                    },
                    "author": {
                        "id": 49699333,
                        "login": "dependabot[bot]",
                        "avatar_url": "https://avatars.githubusercontent.com/in/29110?v=4",
                        "type": "Bot"
                    },
                    "parents": []
                },
                {
                    "sha": "cccccccccccccccccccccccccccccccccccccccc",
                    "commit": {
                        "message": "Unlinked git commit",
                        "author": {"name": "Alex Rivera", "date": "2026-11-23T08:00:00Z"}
                    },
                    "author": null,
                    "parents": []
                }
            ]"#,
        );
        let page = parse_page(&response, &url, None, &query, &limits).unwrap();
        assert_eq!(page.entries.len(), 3);

        let first = &page.entries[0];
        assert_eq!(first.subject(), "feat(ui): 优化提交列表");
        assert_eq!(first.body(), Some("Body line 1\n  indented line 2"));
        assert_eq!(first.display_author(), "octo");
        assert_eq!(first.author, "Octo Cat");
        assert_eq!(first.author_id, Some(101));
        assert_eq!(
            first.author_avatar_url.as_deref(),
            Some("https://avatars.githubusercontent.com/u/101?v=4")
        );
        assert!(!first.author_is_bot);
        assert!(first.verified);

        let bot = &page.entries[1];
        assert_eq!(bot.body(), None);
        assert!(bot.author_is_bot);
        assert!(!bot.verified);
        assert_eq!(bot.date.as_deref(), Some("2026-11-24T10:00:00Z"));

        let unlinked = &page.entries[2];
        assert_eq!(unlinked.display_author(), "Alex Rivera");
        assert_eq!(unlinked.author_login, None);
        assert_eq!(unlinked.author_id, None);
        assert!(!unlinked.author_is_bot);

        // Older persisted CommitPage JSON without the new fields still decodes cleanly.
        let legacy: CommitPage = serde_json::from_str(
            r#"{"entries":[{"sha":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","message":"Old","author":"Octo","date":null,"parents":[]}],"has_next":false}"#,
        )
        .unwrap();
        assert_eq!(legacy.entries[0].display_author(), "Octo");
        assert!(!legacy.entries[0].verified);
        assert!(!legacy.entries[0].author_is_bot);
    }
}
