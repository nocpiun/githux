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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DependentOverflow {
    Repositories(usize),
    ObservedOwners(usize),
}

impl DependentOverflow {
    pub(crate) fn count(self) -> usize {
        match self {
            Self::Repositories(count) | Self::ObservedOwners(count) => count,
        }
    }
}

pub(crate) enum Dependents {
    Unavailable,
    Empty,
    Owners {
        visible: Vec<(Dependent, Option<Vec<u8>>)>,
        overflow: DependentOverflow,
    },
}

enum ParsedPage {
    Unavailable,
    Empty,
    Owners {
        visible: Vec<Dependent>,
        overflow: DependentOverflow,
    },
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
    let (visible, overflow) = match parse_page(&response.body, url.path()) {
        ParsedPage::Unavailable => return Dependents::Unavailable,
        ParsedPage::Empty => return Dependents::Empty,
        ParsedPage::Owners { visible, overflow } => (visible, overflow),
    };

    let transport = client.transport().clone();
    let user_agent = client.config().user_agent.clone();
    let mut avatars = tokio::task::JoinSet::new();
    for (index, owner) in visible.into_iter().enumerate() {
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
    Dependents::Owners {
        visible: owners
            .into_iter()
            .map(|(_, owner, bytes)| (owner, bytes))
            .collect(),
        overflow,
    }
}

fn parse_page(html: &str, expected_path: &str) -> ParsedPage {
    static CURRENT: LazyLock<Selector> =
        LazyLock::new(|| selector("#dependents a[aria-current=page]"));
    static ROW: LazyLock<Selector> =
        LazyLock::new(|| selector("#dependents div[data-test-id=dg-repo-pkg-dependent]"));
    static EMPTY: LazyLock<Selector> =
        LazyLock::new(|| selector("#dependents .blankslate-heading"));
    let document = Html::parse_document(html);
    let current = document.select(&CURRENT).any(|link| {
        link.value()
            .attr("href")
            .is_some_and(|path| path.eq_ignore_ascii_case(expected_path))
    });
    if !current {
        return ParsedPage::Unavailable;
    }
    let count = repository_count(&document, expected_path);
    let mut rows = document.select(&ROW).peekable();
    if rows.peek().is_none() {
        let empty = count.is_some_and(|(total, _)| total == 0)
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
        return if empty {
            ParsedPage::Empty
        } else {
            ParsedPage::Unavailable
        };
    }
    let mut repositories = HashSet::new();
    let mut owners = HashSet::new();
    let mut visible = Vec::new();
    for dependent in rows.filter_map(parse_row) {
        let owner = dependent.owner.to_ascii_lowercase();
        repositories.insert((owner.clone(), dependent.repository.to_ascii_lowercase()));
        if owners.insert(owner) && visible.len() < MAX_OWNERS {
            visible.push(dependent);
        }
    }
    if visible.is_empty() {
        return ParsedPage::Unavailable;
    }
    // Each visible avatar links to one of the observed repositories. Other repositories of the
    // same owner still count towards the total, but the fallback only counts undisplayed owners.
    let overflow = match count {
        Some((total, false)) if total >= repositories.len() => {
            DependentOverflow::Repositories(total - visible.len())
        }
        _ => DependentOverflow::ObservedOwners(owners.len() - visible.len()),
    };
    ParsedPage::Owners { visible, overflow }
}

fn repository_count(document: &Html, expected_path: &str) -> Option<(usize, bool)> {
    static COUNT: LazyLock<Selector> =
        LazyLock::new(|| selector("#dependents a.btn-link.selected"));
    static WARNING: LazyLock<Selector> = LazyLock::new(|| selector(".Popover-message"));
    let mut links = document.select(&COUNT).filter(|link| {
        link.value()
            .attr("href")
            .and_then(|href| href.split_once('?'))
            .is_some_and(|(path, query)| {
                path.eq_ignore_ascii_case(expected_path) && query == "dependent_type=REPOSITORY"
            })
    });
    let link = links.next()?;
    if links.next().is_some() {
        return None;
    }
    let mut tokens = link.text().flat_map(str::split_whitespace);
    let count = parse_count(tokens.next()?)?;
    let noun = tokens.next()?;
    if (noun != "Repositories" && !(count == 1 && noun == "Repository")) || tokens.next().is_some()
    {
        return None;
    }
    let describes_estimate = |text: &str| {
        let text = text.to_ascii_lowercase();
        text.contains("approximate") || text.contains("estimated")
    };
    let approximate = ["title", "aria-label"]
        .into_iter()
        .filter_map(|name| link.value().attr(name))
        .any(describes_estimate)
        || link
            .parent()
            .and_then(ElementRef::wrap)
            .is_some_and(|header| {
                header
                    .select(&WARNING)
                    .any(|note| note.text().any(describes_estimate))
            });
    Some((count, approximate))
}

fn parse_count(text: &str) -> Option<usize> {
    if !text
        .bytes()
        .all(|byte| byte.is_ascii_digit() || byte == b',')
        || (text.starts_with('0') && text != "0")
    {
        return None;
    }
    if let Some((first, rest)) = text.split_once(',')
        && (!(1..=3).contains(&first.len()) || rest.split(',').any(|group| group.len() != 3))
    {
        return None;
    }
    text.replace(',', "").parse().ok()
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
        let ParsedPage::Owners { visible, overflow } = parse_page(&html, PATH) else {
            panic!("expected the valid owner");
        };
        assert_eq!(overflow, DependentOverflow::ObservedOwners(0));
        assert_eq!(visible.len(), 1);
        assert_eq!(visible[0].owner, "alice");
        assert_eq!(visible[0].repository, "actual");
        assert!(matches!(
            parse_page(&html, "/other/repository/network/dependents"),
            ParsedPage::Unavailable
        ));
    }

    #[test]
    fn repository_dependents_unrecognized_page_is_unknown_even_with_a_zero_label() {
        let html = format!(
            r#"<div id="dependents">{NAV}
            <a class="btn-link selected" href="{PATH}?dependent_type=REPOSITORY">0 Repositories</a>
        </div>"#
        );
        assert!(matches!(parse_page(&html, PATH), ParsedPage::Unavailable));

        let empty = html.replace("0 Repositories</a>", concat!(
            "0 Repositories</a>",
            r#"<h2 class="blankslate-heading">We haven’t found any dependents for this repository yet.</h2>"#,
        ));
        assert!(matches!(parse_page(&empty, PATH), ParsedPage::Empty));
        let missing_count = empty.replace("0 Repositories", "Repositories");
        assert!(matches!(
            parse_page(&missing_count, PATH),
            ParsedPage::Unavailable
        ));
    }

    #[test]
    fn repository_dependents_uses_only_a_reliable_repository_total() {
        // The selected switch and adjacent warning use the public GitHub header structure.
        let rows: String = (0..7).map(|index| {
            let owner = index.min(5);
            format!(r#"<div data-test-id="dg-repo-pkg-dependent">
                <img class="avatar" alt="@owner{owner}" src="https://avatars.githubusercontent.com/u/{owner}">
                <a data-hovercard-type="repository" href="/owner{owner}/repo{index}">repo{index}</a>
            </div>"#)
        }).collect();
        let repository_link = |count| {
            format!(
                r#"
            <a class="btn-link selected" href="{PATH}?dependent_type=REPOSITORY">
              <svg aria-hidden="true"></svg>
              {count}
              Repositories
            </a>"#
            )
        };
        let overflow = |repository: &str, warning| {
            let html = format!(
                r#"<div id="dependents">{NAV}
                <div role="status" class="table-list-header-toggle states flex-auto pl-0">
                  {repository}
                  <a class="btn-link selected" href="{PATH}?dependent_type=PACKAGE">3,835 Packages</a>
                  {warning}
                </div>{rows}</div>"#
            );
            let ParsedPage::Owners { visible, overflow } = parse_page(&html, PATH) else {
                panic!("expected observed owners");
            };
            assert_eq!(visible.len(), 5);
            overflow
        };
        let exact = repository_link("257,910");
        assert_eq!(
            overflow(&exact, ""),
            DependentOverflow::Repositories(257_905)
        );
        let approximate = r#"<details><summary aria-label="Warning"></summary>
            <div class="Popover-message">These counts are approximate and may not exactly match the dependents shown below.</div>
        </details>"#;
        assert_eq!(
            overflow(&exact, approximate),
            DependentOverflow::ObservedOwners(1)
        );
        assert_eq!(overflow("", ""), DependentOverflow::ObservedOwners(1));
        let ambiguous = format!("{exact}{exact}");
        assert_eq!(
            overflow(&ambiguous, ""),
            DependentOverflow::ObservedOwners(1)
        );
        let wrong_repo = exact.replace("/octo/ledger/", "/octo/another/");
        assert_eq!(
            overflow(&wrong_repo, ""),
            DependentOverflow::ObservedOwners(1)
        );
        for unreliable in [
            "0",
            "6",
            "~257,910",
            "257K",
            "257,91",
            "9,999,999,999,999,999,999,999",
        ] {
            assert_eq!(
                overflow(&repository_link(unreliable), ""),
                DependentOverflow::ObservedOwners(1),
                "{unreliable}"
            );
        }
    }
}
