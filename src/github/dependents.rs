//! Bounded anonymous reads of GitHub's public reverse dependency page.

use super::GitHubClient;
use crate::domain::repository::RepositoryLocator;
use crate::network::{cancel::CancellationToken, transport::HttpRequest};
use reqwest::Url;
use scraper::{ElementRef, Html, Selector};
use std::{collections::HashSet, sync::LazyLock, time::Duration};

const MAX_OWNERS: usize = 5;
const MAX_PAGE_BYTES: usize = 1024 * 1024;
pub(crate) const MAX_AVATAR_BYTES: usize = 128 * 1024;
const READ_TIMEOUT: Duration = Duration::from_secs(5);

pub(crate) struct Dependent {
    pub owner: String,
    pub repository: String,
    pub avatar_url: Url,
}

pub(crate) enum Dependents {
    Unavailable,
    Empty,
    Owners(Vec<(Dependent, Option<Vec<u8>>)>),
}

pub(crate) fn dependents_url(repository: &RepositoryLocator) -> Url {
    let mut url = Url::parse("https://github.com/").expect("GitHub web origin");
    url.path_segments_mut()
        .expect("hierarchical GitHub URL")
        .pop_if_empty()
        .extend([
            repository.owner(),
            repository.name(),
            "network",
            "dependents",
        ]);
    url
}

pub(crate) async fn read(
    client: &GitHubClient,
    repository: &RepositoryLocator,
    cancel: CancellationToken,
) -> Dependents {
    let url = dependents_url(repository);
    let request = HttpRequest::get(url.as_str())
        .with_header("User-Agent", &client.config().user_agent)
        .with_header("Accept", "text/html");
    let response = tokio::time::timeout(
        READ_TIMEOUT,
        client
            .transport()
            .execute_bounded(request, cancel.clone(), MAX_PAGE_BYTES),
    )
    .await;
    let Ok(Ok(response)) = response else {
        return Dependents::Unavailable;
    };
    if response.status != 200 || cancel.is_cancelled() {
        return Dependents::Unavailable;
    }
    let (owners, known_empty) = parse_page(&response.body, url.path());
    if owners.is_empty() {
        return if known_empty {
            Dependents::Empty
        } else {
            Dependents::Unavailable
        };
    }

    let transport = client.transport().clone();
    let user_agent = client.config().user_agent.clone();
    let mut avatars = tokio::task::JoinSet::new();
    for (index, owner) in owners.into_iter().enumerate() {
        let cancel = cancel.clone();
        let transport = transport.clone();
        let request =
            HttpRequest::get(owner.avatar_url.as_str()).with_header("User-Agent", &user_agent);
        avatars.spawn(async move {
            let response = tokio::time::timeout(
                READ_TIMEOUT,
                transport.execute_bytes_bounded(request, cancel, MAX_AVATAR_BYTES),
            )
            .await;
            let bytes = response
                .ok()
                .and_then(Result::ok)
                .filter(|response| response.status == 200)
                .map(|response| response.body);
            (index, owner, bytes)
        });
    }
    let mut owners: Vec<_> = avatars.join_all().await;
    owners.sort_by_key(|(index, _, _)| *index);
    Dependents::Owners(
        owners
            .into_iter()
            .map(|(_, owner, bytes)| (owner, bytes))
            .collect(),
    )
}

fn parse_page(html: &str, expected_path: &str) -> (Vec<Dependent>, bool) {
    static CURRENT: LazyLock<Selector> =
        LazyLock::new(|| selector("#dependents a[aria-current=page]"));
    static ROW: LazyLock<Selector> =
        LazyLock::new(|| selector("#dependents div[data-test-id=dg-repo-pkg-dependent]"));
    static EMPTY: LazyLock<Selector> =
        LazyLock::new(|| selector("#dependents .blankslate-heading"));
    static COUNT: LazyLock<Selector> =
        LazyLock::new(|| selector("#dependents a.btn-link.selected"));
    let document = Html::parse_document(html);
    let current = document.select(&CURRENT).any(|link| {
        link.value()
            .attr("href")
            .is_some_and(|path| path.eq_ignore_ascii_case(expected_path))
    });
    if !current {
        return (Vec::new(), false);
    }
    let mut rows = document.select(&ROW).peekable();
    if rows.peek().is_none() {
        let zero = document.select(&COUNT).any(|link| {
            link.value()
                .attr("href")
                .is_some_and(|href| href == format!("{expected_path}?dependent_type=REPOSITORY"))
                && link
                    .text()
                    .flat_map(str::split_whitespace)
                    .eq(["0", "Repositories"])
        });
        let empty = zero
            && document.select(&EMPTY).any(|heading| {
                heading.text().flat_map(str::split_whitespace).eq([
                    "We",
                    "haven’t",
                    "found",
                    "any",
                    "dependents",
                    "for",
                    "this",
                    "repository",
                    "yet.",
                ])
            });
        return (Vec::new(), empty);
    }
    let mut seen = HashSet::new();
    let owners = rows
        .filter_map(parse_row)
        .filter(|dependent| seen.insert(dependent.owner.to_ascii_lowercase()))
        .take(MAX_OWNERS)
        .collect();
    (owners, false)
}

fn parse_row(row: ElementRef<'_>) -> Option<Dependent> {
    static AVATAR: LazyLock<Selector> = LazyLock::new(|| selector("img.avatar[src][alt]"));
    static REPOSITORY: LazyLock<Selector> =
        LazyLock::new(|| selector("a[data-hovercard-type=repository][href]"));
    let avatar = row.select(&AVATAR).next()?.value();
    let owner = avatar.attr("alt")?.strip_prefix('@')?;
    let avatar_url = Url::parse(avatar.attr("src")?).ok()?;
    let id = avatar_url.path().strip_prefix("/u/")?;
    if avatar_url.scheme() != "https"
        || avatar_url.host_str() != Some("avatars.githubusercontent.com")
        || avatar_url.port().is_some()
        || !avatar_url.username().is_empty()
        || avatar_url.password().is_some()
        || avatar_url.fragment().is_some()
        || id.is_empty()
        || !id.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    let href = row.select(&REPOSITORY).next()?.value().attr("href")?;
    let (actual_owner, repository) = href.strip_prefix('/')?.split_once('/')?;
    let plain_segment = |value: &str| {
        !value.is_empty()
            && value != "."
            && value != ".."
            && value
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
    };
    if !owner.eq_ignore_ascii_case(actual_owner)
        || !plain_segment(owner)
        || !plain_segment(repository)
    {
        return None;
    }
    Some(Dependent {
        owner: actual_owner.to_owned(),
        repository: repository.to_owned(),
        avatar_url,
    })
}

fn selector(value: &str) -> Selector {
    Selector::parse(value).expect("valid Dependents selectors")
}

#[cfg(test)]
mod tests {
    use super::*;

    const PATH: &str = "/octo/ledger/network/dependents";
    const NAV: &str = r#"<nav><a aria-current="page" href="/octo/ledger/network/dependents">Dependents</a></nav>"#;

    #[test]
    fn repository_dependents_rejects_unrelated_owner_and_avatar_origins() {
        let html = format!(
            r#"<div id="dependents">{NAV}
            <div data-test-id="dg-repo-pkg-dependent">
              <img class="avatar" alt="@alice" src="https://other.example/u/1">
              <a data-hovercard-type="repository" href="/alice/example">Example</a>
            </div>
            <div data-test-id="dg-repo-pkg-dependent">
              <img class="avatar" alt="@alice" src="https://avatars.githubusercontent.com/u/1">
              <a data-hovercard-type="repository" href="/bob/example">Example</a>
            </div>
            <div data-test-id="dg-repo-pkg-dependent">
              <img class="avatar" alt="@alice" src="https://avatars.githubusercontent.com/u/1">
              <a data-hovercard-type="repository" href="/alice/actual">Actual</a>
            </div>
            <div data-test-id="dg-repo-pkg-dependent">
              <img class="avatar" alt="@Alice" src="https://avatars.githubusercontent.com/u/1">
              <a data-hovercard-type="repository" href="/Alice/another">Another</a>
            </div></div>"#
        );
        let (owners, empty) = parse_page(&html, PATH);
        assert!(!empty);
        assert_eq!(owners.len(), 1);
        assert_eq!(owners[0].owner, "alice");
        assert_eq!(owners[0].repository, "actual");
        assert!(
            parse_page(&html, "/other/repository/network/dependents")
                .0
                .is_empty()
        );
    }

    #[test]
    fn repository_dependents_unrecognized_page_is_unknown_even_with_a_zero_label() {
        let html = format!(
            r#"<div id="dependents">{NAV}
            <a class="btn-link selected" href="{PATH}?dependent_type=REPOSITORY">0 Repositories</a>
        </div>"#
        );
        let (owners, empty) = parse_page(&html, PATH);
        assert!(owners.is_empty() && !empty);
    }
}
