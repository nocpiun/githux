//! `GET /user/repos` with full `Link` pagination.

use crate::auth::token::Pat;
use crate::domain::error::GitHubError;
use crate::domain::repo::{PartialReason, ReposReadiness};
use crate::domain::repo::{RepoOwner, RepoOwnerKind, RepoSummary, RepoVisibility, ReposOutcome};
use crate::github::client::GitHubClient;
use crate::github::error::{classify_status, classify_transport};
use crate::github::headers::{parse_link_next, parse_sso_header};
use crate::network::cancel::CancellationToken;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

mod profile_owned;
pub(crate) use profile_owned::{
    OwnedRepoCursor, OwnedRepoPage, OwnedRepoQuery, fetch_owned_repo_page,
};

const AFFILIATION: &str = "owner,collaborator,organization_member";
const PER_PAGE: u32 = 100;
const MAX_PAGES: usize = 50;

#[derive(Deserialize, Serialize)]
struct RepoResponse {
    id: u64,
    name: String,
    full_name: String,
    #[serde(default)]
    fork: bool,
    #[serde(default)]
    archived: bool,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    default_branch: Option<String>,
    #[serde(default)]
    visibility: Option<String>,
    owner: OwnerResponse,
}

#[derive(Deserialize, Serialize)]
struct OwnerResponse {
    id: u64,
    login: String,
    #[serde(default)]
    avatar_url: Option<String>,
    #[serde(default, rename = "type", skip_serializing_if = "Option::is_none")]
    kind: Option<String>,
}

impl From<OwnerResponse> for RepoOwner {
    fn from(owner: OwnerResponse) -> Self {
        Self {
            id: owner.id,
            login: owner.login,
            avatar_url: owner.avatar_url,
            kind: match owner.kind.as_deref() {
                Some("Organization") => RepoOwnerKind::Organization,
                Some("User") => RepoOwnerKind::User,
                _ => RepoOwnerKind::Unknown,
            },
        }
    }
}

/// Project only the fields consumed by this adapter into a durable response.
/// Invalid data keeps parse-failure semantics without persisting error/proxy
/// text, even when it arrived with a successful HTTP status.
pub(crate) fn snapshot_body(body: &str) -> String {
    serde_json::from_str::<Vec<RepoResponse>>(body)
        .ok()
        .and_then(|repos| serde_json::to_string(&repos).ok())
        .unwrap_or_else(|| "null".into())
}

/// Fetch all visible repositories across `owner`, `collaborator`, and
/// `organization_member` affiliations, following the `Link` header fully.
///
/// Non-authorization failures after a successful page and SSO `partial-results` preserve the
/// retrieved prefix. A credential rejection on any page invalidates the whole read.
pub async fn fetch_user_repos(
    client: &GitHubClient,
    token: &Pat,
    cancel: CancellationToken,
) -> Result<ReposOutcome, GitHubError> {
    let initial_url = format!(
        "{}user/repos?affiliation={}&per_page={}&sort=pushed",
        client.config().base_url,
        AFFILIATION,
        PER_PAGE
    );

    let mut url = initial_url;
    let mut all_repos: Vec<RepoSummary> = Vec::new();
    let mut seen = HashSet::new();
    let mut partial_reason: Option<PartialReason> = None;
    let mut page = 0usize;

    loop {
        page += 1;
        if page > MAX_PAGES {
            partial_reason = Some(PartialReason::PageFailed {
                message: format!("pagination limit ({MAX_PAGES}) exceeded"),
            });
            break;
        }

        let request = client.build_get(&url, token);
        let response = match client.transport().execute(request, cancel.clone()).await {
            Ok(response) => response,
            Err(transport_error) => {
                let err = classify_transport(transport_error);
                // Cancellation is always a hard cancellation, regardless of how
                // many pages were already parsed: the caller explicitly asked to
                // stop, so it must not receive data from a cancelled request.
                if matches!(err, GitHubError::Cancelled) {
                    return Err(err);
                }
                if all_repos.is_empty() {
                    return Err(err);
                }
                // A transport failure on page 2+ must not throw away the pages
                // already parsed; it is a partial result like a later HTTP
                // failure, never a completed empty list.
                if partial_reason.is_none() {
                    partial_reason = Some(PartialReason::PageFailed {
                        message: err.to_string(),
                    });
                }
                break;
            }
        };

        // Check SSO partial-results on any page.
        if let Some(orgs) = parse_sso_header(response.header("x-github-sso"))
            && partial_reason.is_none()
        {
            partial_reason = Some(PartialReason::SsoPartial {
                organizations: orgs,
            });
        }

        if let Some(err) = classify_status(&response) {
            if matches!(err, GitHubError::Unauthorized) || all_repos.is_empty() {
                return Err(err);
            }
            // Keep the authorized prefix when another kind of failure stops pagination.
            if partial_reason.is_none() {
                partial_reason = Some(PartialReason::PageFailed {
                    message: format!("{err}"),
                });
            }
            break;
        }

        let page_repos: Vec<RepoResponse> = match serde_json::from_str(&response.body) {
            Ok(page_repos) => page_repos,
            Err(e) => {
                // A parse failure on page 2+ keeps earlier pages as partial data;
                // only a first-page parse failure is a hard error.
                if all_repos.is_empty() {
                    return Err(GitHubError::Parse {
                        message: e.to_string(),
                    });
                }
                if partial_reason.is_none() {
                    partial_reason = Some(PartialReason::PageFailed {
                        message: format!("failed to parse page {page}: {e}"),
                    });
                }
                break;
            }
        };

        for r in page_repos.into_iter().filter(|repo| seen.insert(repo.id)) {
            all_repos.push(RepoSummary {
                id: r.id,
                full_name: r.full_name,
                name: r.name,
                owner: r.owner.into(),
                visibility: classify_visibility(r.visibility.as_deref()),
                fork: r.fork,
                archived: r.archived,
                description: r.description,
                default_branch: r.default_branch,
            });
        }

        match parse_link_next(response.header("link")) {
            Some(next_url) if client.url_is_trusted(&next_url) => {
                url = next_url;
            }
            Some(_untrusted) => {
                // Refuse to follow a next link to an untrusted host.
                if partial_reason.is_none() {
                    partial_reason = Some(PartialReason::PageFailed {
                        message: "pagination link targets untrusted host".to_string(),
                    });
                }
                break;
            }
            None => break, // complete
        }
    }

    let readiness = match partial_reason {
        Some(reason) => ReposReadiness::Partial { reason },
        None => ReposReadiness::Complete,
    };

    Ok(ReposOutcome {
        repositories: all_repos,
        readiness,
    })
}

fn classify_visibility(raw: Option<&str>) -> RepoVisibility {
    match raw {
        Some("private") => RepoVisibility::Private,
        Some("internal") => RepoVisibility::Internal,
        _ => RepoVisibility::Public,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::network::transport::{HttpResponse, MockTransport};
    use std::sync::Arc;

    #[test]
    fn repository_owner_type_survives_snapshot_projection_and_legacy_rows_stay_unknown() {
        let body = r#"[
            {"id":1,"name":"org","full_name":"studio/org","owner":{"id":1,"login":"studio","type":"Organization"}},
            {"id":2,"name":"own","full_name":"alice/own","owner":{"id":2,"login":"alice","type":"User"}},
            {"id":3,"name":"old","full_name":"friend/old","owner":{"id":3,"login":"friend"}},
            {"id":4,"name":"new","full_name":"other/new","owner":{"id":4,"login":"other","type":"FutureOwner"}}
        ]"#;
        let projected = snapshot_body(body);
        let repos: Vec<RepoResponse> = serde_json::from_str(&projected).unwrap();
        let kinds: Vec<_> = repos
            .into_iter()
            .map(|repo| RepoOwner::from(repo.owner).kind)
            .collect();
        assert_eq!(
            kinds,
            [
                RepoOwnerKind::Organization,
                RepoOwnerKind::User,
                RepoOwnerKind::Unknown,
                RepoOwnerKind::Unknown
            ]
        );
    }

    fn page_body(repos: &[(u64, &str)]) -> String {
        let arr: Vec<_> = repos
            .iter()
            .map(|(id, name)| {
                serde_json::json!({
                    "id": id,
                    "name": name,
                    "full_name": format!("octocat/{name}"),
                    "owner": {"id": 1, "login": "octocat"},
                    "visibility": "public",
                    "fork": false,
                    "archived": false
                })
            })
            .collect();
        serde_json::json!(arr).to_string()
    }

    #[tokio::test]
    async fn merges_two_pages() {
        let mock = Arc::new(MockTransport::new());
        mock.enqueue(Ok(HttpResponse {
            status: 200,
            headers: vec![
                (
                    "link".to_string(),
                    r#"<https://api.github.com/user/repos?page=2>; rel="next""#.to_string(),
                ),
                ("x-ratelimit-remaining".to_string(), "4998".to_string()),
            ],
            body: page_body(&[(1, "alpha"), (2, "beta")]),
        }))
        .await;
        mock.enqueue(Ok(HttpResponse {
            status: 200,
            headers: vec![],
            body: page_body(&[(2, "beta"), (3, "gamma")]),
        }))
        .await;

        let client = GitHubClient::new(Default::default(), mock.clone());
        let token = Pat::from_str("ghp_test");
        let outcome = fetch_user_repos(&client, &token, CancellationToken::default())
            .await
            .expect("ok");
        assert_eq!(outcome.repositories.len(), 3);
        assert_eq!(outcome.readiness, ReposReadiness::Complete);
    }

    #[tokio::test]
    async fn partial_on_mid_page_failure() {
        let mock = Arc::new(MockTransport::new());
        mock.enqueue(Ok(HttpResponse {
            status: 200,
            headers: vec![(
                "link".to_string(),
                r#"<https://api.github.com/user/repos?page=2>; rel="next""#.to_string(),
            )],
            body: page_body(&[(1, "alpha")]),
        }))
        .await;
        mock.enqueue(Ok(HttpResponse {
            status: 503,
            headers: vec![],
            body: "{}".to_string(),
        }))
        .await;

        let client = GitHubClient::new(Default::default(), mock.clone());
        let token = Pat::from_str("ghp_test");
        let outcome = fetch_user_repos(&client, &token, CancellationToken::default())
            .await
            .expect("partial returns outcome");
        assert_eq!(outcome.repositories.len(), 1);
        assert!(matches!(outcome.readiness, ReposReadiness::Partial { .. }));
    }

    #[tokio::test]
    async fn sso_partial_results() {
        let mock = Arc::new(MockTransport::new());
        mock.enqueue(Ok(HttpResponse {
            status: 200,
            headers: vec![
                (
                    "x-github-sso".to_string(),
                    "partial-results; organizations=acme".to_string(),
                ),
                ("x-ratelimit-remaining".to_string(), "4999".to_string()),
            ],
            body: page_body(&[(1, "alpha")]),
        }))
        .await;

        let client = GitHubClient::new(Default::default(), mock.clone());
        let token = Pat::from_str("ghp_test");
        let outcome = fetch_user_repos(&client, &token, CancellationToken::default())
            .await
            .expect("ok");
        assert_eq!(outcome.repositories.len(), 1);
        assert!(matches!(
            outcome.readiness,
            ReposReadiness::Partial {
                reason: PartialReason::SsoPartial { .. }
            }
        ));
    }

    #[tokio::test]
    async fn first_page_failure_returns_error() {
        let mock = Arc::new(MockTransport::new());
        mock.enqueue(Ok(HttpResponse {
            status: 401,
            headers: vec![],
            body: "{}".to_string(),
        }))
        .await;

        let client = GitHubClient::new(Default::default(), mock.clone());
        let token = Pat::from_str("ghp_test");
        let result = fetch_user_repos(&client, &token, CancellationToken::default()).await;
        assert!(matches!(result, Err(GitHubError::Unauthorized)));
    }

    /// End-to-end regression: a `Link: rel="next"` whose own URL contains the
    /// comma-separated `affiliation` filter (exactly what this client sends) must
    /// still be followed. The old comma-splitting parser returned `None`, stopped
    /// after page 1, and reported `Complete` — silently dropping repositories.
    #[tokio::test]
    async fn pagination_follows_a_next_link_with_commas_in_its_query() {
        let mock = Arc::new(MockTransport::new());
        let page2 = "https://api.github.com/user/repos?affiliation=owner,collaborator,organization_member&page=2";
        mock.enqueue(Ok(HttpResponse {
            status: 200,
            headers: vec![("link".to_string(), format!(r#"<{page2}>; rel="next""#))],
            body: page_body(&[(1, "alpha"), (2, "beta")]),
        }))
        .await;
        mock.enqueue(Ok(HttpResponse {
            status: 200,
            headers: vec![],
            body: page_body(&[(3, "gamma")]),
        }))
        .await;

        let client = GitHubClient::new(Default::default(), mock.clone());
        let token = Pat::from_str("ghp_test");
        let outcome = fetch_user_repos(&client, &token, CancellationToken::default())
            .await
            .expect("ok");

        assert_eq!(
            outcome.repositories.len(),
            3,
            "page 2 must be fetched, not silently skipped"
        );
        assert_eq!(outcome.readiness, ReposReadiness::Complete);

        // The second request really hit the page-2 URL.
        let recorded = mock.recorded().await;
        assert_eq!(recorded.len(), 2);
        assert!(
            recorded[1].0.contains("page=2"),
            "second request should be page 2, got {}",
            recorded[1].0
        );
    }

    /// Regression: a transport failure on page 2+ keeps the pages already
    /// parsed and reports a partial result instead of discarding them.
    #[tokio::test]
    async fn transport_failure_on_later_page_keeps_earlier_pages() {
        let mock = Arc::new(MockTransport::new());
        mock.enqueue(Ok(HttpResponse {
            status: 200,
            headers: vec![(
                "link".to_string(),
                r#"<https://api.github.com/user/repos?page=2>; rel="next""#.to_string(),
            )],
            body: page_body(&[(1, "alpha"), (2, "beta")]),
        }))
        .await;
        mock.enqueue(Err(crate::network::transport::MockFailure::Timeout))
            .await;

        let client = GitHubClient::new(Default::default(), mock.clone());
        let token = Pat::from_str("ghp_test");
        let outcome = fetch_user_repos(&client, &token, CancellationToken::default())
            .await
            .expect("partial outcome");
        assert_eq!(outcome.repositories.len(), 2);
        assert!(matches!(
            outcome.readiness,
            ReposReadiness::Partial {
                reason: PartialReason::PageFailed { .. }
            }
        ));
    }

    /// A parse failure on page 2+ also keeps earlier pages.
    #[tokio::test]
    async fn parse_failure_on_later_page_keeps_earlier_pages() {
        let mock = Arc::new(MockTransport::new());
        mock.enqueue(Ok(HttpResponse {
            status: 200,
            headers: vec![(
                "link".to_string(),
                r#"<https://api.github.com/user/repos?page=2>; rel="next""#.to_string(),
            )],
            body: page_body(&[(1, "alpha")]),
        }))
        .await;
        mock.enqueue(Ok(HttpResponse {
            status: 200,
            headers: vec![],
            body: "not json".to_string(),
        }))
        .await;

        let client = GitHubClient::new(Default::default(), mock.clone());
        let token = Pat::from_str("ghp_test");
        let outcome = fetch_user_repos(&client, &token, CancellationToken::default())
            .await
            .expect("partial outcome");
        assert_eq!(outcome.repositories.len(), 1);
        assert!(matches!(outcome.readiness, ReposReadiness::Partial { .. }));
    }

    /// Regression: cancelling while fetching page 2+ must stay a hard
    /// cancellation even though earlier pages were parsed. The caller asked to
    /// stop, so it must not receive a `Partial` result from that request.
    #[tokio::test]
    async fn cancellation_on_later_page_is_not_a_partial_result() {
        use crate::network::transport::{HttpRequest, Transport, TransportError};
        use std::pin::Pin;
        use std::sync::atomic::{AtomicUsize, Ordering};

        /// Serves page 1, then cancels the token and reports `Cancelled` for the
        /// next request, modelling a cancel that lands between pages.
        struct CancelAfterFirstPage {
            cancel_source: crate::network::cancel::CancellationTokenSource,
            calls: Arc<AtomicUsize>,
        }

        impl Transport for CancelAfterFirstPage {
            fn execute<'a>(
                &'a self,
                _request: HttpRequest,
                _cancel: CancellationToken,
            ) -> Pin<Box<dyn Future<Output = Result<HttpResponse, TransportError>> + Send + 'a>>
            {
                Box::pin(async move {
                    let call = self.calls.fetch_add(1, Ordering::SeqCst);
                    if call == 0 {
                        Ok(HttpResponse {
                            status: 200,
                            headers: vec![(
                                "link".to_string(),
                                r#"<https://api.github.com/user/repos?page=2>; rel="next""#
                                    .to_string(),
                            )],
                            body: page_body(&[(1, "alpha"), (2, "beta")]),
                        })
                    } else {
                        // The user cancelled while page 1 was being processed.
                        self.cancel_source.cancel();
                        Err(TransportError::Cancelled)
                    }
                })
            }
        }

        let (cancel, source) = CancellationToken::new();
        let transport = Arc::new(CancelAfterFirstPage {
            cancel_source: source,
            calls: Arc::new(AtomicUsize::new(0)),
        });
        let client = GitHubClient::new(Default::default(), transport);
        let token = Pat::from_str("ghp_test");
        let result = fetch_user_repos(&client, &token, cancel).await;
        assert!(
            matches!(result, Err(GitHubError::Cancelled)),
            "expected Cancelled, got {result:?}"
        );
    }

    /// A first-page transport failure is still a hard error, not an empty list.
    #[tokio::test]
    async fn transport_failure_on_first_page_is_an_error() {
        let mock = Arc::new(MockTransport::new());
        mock.enqueue(Err(crate::network::transport::MockFailure::Network(
            "offline".to_string(),
        )))
        .await;

        let client = GitHubClient::new(Default::default(), mock.clone());
        let token = Pat::from_str("ghp_test");
        let result = fetch_user_repos(&client, &token, CancellationToken::default()).await;
        assert!(matches!(result, Err(GitHubError::Network { .. })));
    }

    #[tokio::test]
    async fn rejects_untrusted_pagination_link() {
        let mock = Arc::new(MockTransport::new());
        mock.enqueue(Ok(HttpResponse {
            status: 200,
            headers: vec![(
                "link".to_string(),
                r#"<https://evil.com/user/repos?page=2>; rel="next""#.to_string(),
            )],
            body: page_body(&[(1, "alpha")]),
        }))
        .await;

        let client = GitHubClient::new(Default::default(), mock.clone());
        let token = Pat::from_str("ghp_test");
        let outcome = fetch_user_repos(&client, &token, CancellationToken::default())
            .await
            .expect("returns partial");
        assert!(matches!(outcome.readiness, ReposReadiness::Partial { .. }));
    }

    #[tokio::test]
    async fn cancellation_produces_cancelled_error() {
        let mock = Arc::new(MockTransport::new());
        mock.enqueue(Err(crate::network::transport::MockFailure::Timeout))
            .await;

        let client = GitHubClient::new(Default::default(), mock.clone());
        let token = Pat::from_str("ghp_test");
        let (cancel, source) = CancellationToken::new();
        source.cancel();
        let result = fetch_user_repos(&client, &token, cancel).await;
        assert!(matches!(result, Err(GitHubError::Cancelled)));
    }
}
