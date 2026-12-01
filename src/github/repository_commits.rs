//! Bounded REST history requests. Pagination links only confirm that a next page exists.

use reqwest::Url;
use serde::Deserialize;

use super::GitHubClient;
use super::error::classify_transport;
use super::headers::{parse_link_next, parse_sso_header};
use super::repository::{
    RepositoryLimits, check_single, decode, invalid_response, response_metadata,
};
use crate::auth::token::Pat;
use crate::domain::repository::{RepositoryError, RepositoryIdentity, RepositoryResponseMetadata};
use crate::domain::repository_commits::{COMMITS_PER_PAGE, CommitEntry, CommitPage, CommitQuery};
use crate::network::cancel::CancellationToken;

#[derive(Deserialize)]
struct RestEntry {
    sha: String,
    commit: RestCommit,
    parents: Vec<RestParent>,
}

#[derive(Deserialize)]
struct RestCommit {
    message: String,
    author: Option<RestAuthor>,
}

#[derive(Deserialize)]
struct RestAuthor {
    name: Option<String>,
    date: Option<String>,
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
        pairs.append_pair("per_page", &COMMITS_PER_PAGE.to_string());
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
            });
        }
    }
    check_single(response)?;
    let link = response.header("link");
    let has_next = match parse_link_next(link) {
        Some(next) if valid_next(url, &next, sha, query.page()) => true,
        None if link.is_none_or(|header| !header.contains("next")) => false,
        _ => return Err(invalid_response("invalid commit history continuation")),
    };
    let entries = decode::<Vec<RestEntry>>(response, limits)?
        .into_iter()
        .map(|entry| {
            let (author, date) = entry
                .commit
                .author
                .map_or((None, None), |author| (author.name, author.date));
            CommitEntry {
                sha: entry.sha.to_ascii_lowercase(),
                message: entry.commit.message,
                author: author
                    .filter(|name| !name.trim().is_empty())
                    .unwrap_or_else(|| "Unknown author".to_string()),
                date,
                parents: entry
                    .parents
                    .into_iter()
                    .map(|parent| parent.sha.to_ascii_lowercase())
                    .collect(),
            }
        })
        .collect();
    let page = CommitPage { entries, has_next };
    page.validate(query)?;
    Ok(page)
}

fn valid_next(current: &Url, next: &str, sha: Option<&str>, page: u32) -> bool {
    let Ok(next) = current.join(next) else {
        return false;
    };
    if next.origin() != current.origin()
        || !next.username().is_empty()
        || next.password().is_some()
        || next.fragment().is_some()
        || next.path() != current.path()
    {
        return false;
    }
    let mut next_page = None;
    let mut next_sha = None;
    let mut per_page = None;
    for (key, value) in next.query_pairs() {
        match key.as_ref() {
            "page" if next_page.is_none() => next_page = Some(value),
            "sha" if next_sha.is_none() => next_sha = Some(value),
            "per_page" if per_page.is_none() => per_page = Some(value),
            _ => return false,
        }
    }
    next_sha.as_deref() == sha
        && per_page.is_none_or(|size| size.parse::<usize>() == Ok(COMMITS_PER_PAGE))
        && page.checked_add(1).is_some_and(|expected| {
            next_page.is_some_and(|page| page.parse::<u32>() == Ok(expected))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commit_history_continuation_preserves_repository_ref_and_page_size() {
        let url = Url::parse("https://api.github.com/repositories/42/commits").unwrap();
        let sha = Some("refs/heads/feature/a+b");
        let valid = "?sha=refs%2Fheads%2Ffeature%2Fa%2Bb&per_page=30&page=2";
        assert!(valid_next(&url, valid, sha, 1));
        assert!(!valid_next(&url, valid, sha, 2));
        assert!(!valid_next(&url, valid, Some("refs/heads/main"), 1));
        assert!(!valid_next(&url, &valid.replace("30", "100"), sha, 1));
        assert!(!valid_next(
            &url,
            &format!("/repositories/43/commits{valid}"),
            sha,
            1
        ));
        assert!(!valid_next(
            &url,
            &format!("https://example.com/repositories/42/commits{valid}"),
            sha,
            1
        ));
        assert!(!valid_next(&url, &format!("{valid}&page=2"), sha, 1));
    }
}
