//! Actual delayed transport races through the shared authorization path.
use super::*;
use crate::{
    auth::{InMemoryCredentialStore, token::Pat},
    data::AccountService,
    domain::{AccountKey, HostId},
    github::GitHubClient,
    network::{
        executor::BackgroundExecutor,
        transport::{HttpRequest, HttpResponse, Transport, TransportError, json_response},
    },
    storage::accounts::AccountDatabaseConfig,
};
use serde_json::json;
use std::{
    pin::Pin,
    sync::{Arc, Mutex},
};
type Gate = (
    tokio::sync::oneshot::Sender<()>,
    tokio::sync::oneshot::Receiver<()>,
    u16,
);
#[derive(Default)]
struct Delayed {
    gate: Mutex<Option<Gate>>,
    search_remaining: Mutex<Option<u32>>,
    search_status: Mutex<u16>,
    retry_after: Mutex<Option<u32>>,
    search_reset: Mutex<Option<u64>>,
    search_requests: Mutex<usize>,
}
impl Transport for Delayed {
    fn execute<'a>(
        &'a self,
        request: HttpRequest,
        _: CancellationToken,
    ) -> Pin<Box<dyn Future<Output = Result<HttpResponse, TransportError>> + Send + 'a>> {
        Box::pin(async move {
            let url = reqwest::Url::parse(&request.url).unwrap();
            if url.path() == "/user" {
                let second = request
                    .headers
                    .iter()
                    .any(|(_, value)| value.ends_with("account-b"));
                return Ok(json_response(200, &json!({"id":if second { 2 } else { 1 },"login":if second { "account-b" } else { "account-a" }}).to_string()));
            }
            *self.search_requests.lock().unwrap() += 1;
            let gate = self.gate.lock().unwrap().take();
            let mut gated = None;
            if let Some((entered, resume, status)) = gate {
                entered.send(()).unwrap();
                resume.await.unwrap();
                gated = Some(status);
            }
            let status = gated.unwrap_or_else(|| match *self.search_status.lock().unwrap() {
                0 => 200,
                status => status,
            });
            let mut response = if status == 200 {
                json_response(
                    200,
                    "{\"total_count\":0,\"incomplete_results\":false,\"items\":[]}",
                )
            } else {
                json_response(status, "{}")
            };
            if let Some(remaining) = *self.search_remaining.lock().unwrap() {
                response
                    .headers
                    .retain(|(name, _)| name != "x-ratelimit-remaining");
                response
                    .headers
                    .push(("x-ratelimit-remaining".into(), remaining.to_string()));
            }
            if let Some(seconds) = *self.retry_after.lock().unwrap() {
                response
                    .headers
                    .push(("retry-after".into(), seconds.to_string()));
            }
            if let Some(reset) = *self.search_reset.lock().unwrap() {
                response
                    .headers
                    .push(("x-ratelimit-reset".into(), reset.to_string()));
            }
            Ok(response)
        })
    }
    fn execute_bounded<'a>(
        &'a self,
        request: HttpRequest,
        cancel: CancellationToken,
        max: usize,
    ) -> Pin<Box<dyn Future<Output = Result<HttpResponse, TransportError>> + Send + 'a>> {
        Box::pin(async move {
            let response = self.execute(request, cancel).await?;
            if response.body.len() > max {
                return Err(TransportError::ResponseTooLarge { limit: max });
            }
            Ok(response)
        })
    }
}
#[tokio::test]
async fn global_search_prefetch_shares_an_account_budget_and_honors_server_capacity() {
    let transport = Arc::new(Delayed::default());
    let service = AccountService::new(
        Arc::new(InMemoryCredentialStore::new()),
        Arc::new(GitHubClient::new(Default::default(), transport.clone())),
        Arc::new(BackgroundExecutor::new(2)),
    );
    service.login(Pat::from_str("account-b")).await.unwrap();
    service.login(Pat::from_str("account-a")).await.unwrap();
    let first = service.repo_service().work_item_session().unwrap();
    let second = service.repo_service().work_item_session().unwrap();
    for session in [&first, &second]
        .into_iter()
        .cycle()
        .take(SPECULATIVE_SEARCHES_PER_MINUTE)
    {
        assert!(session.reserve_prefetch());
    }
    assert!(!first.reserve_prefetch());
    assert!(!second.reserve_prefetch());

    service
        .set_active(AccountKey::new(2, HostId::github()))
        .await
        .unwrap();
    let issues = service.repo_service().work_item_session().unwrap();
    let pulls = service.repo_service().work_item_session().unwrap();
    assert!(pulls.reserve_prefetch());
    *transport.search_remaining.lock().unwrap() = Some(4);
    let query = issues.query(WorkItemKind::Issue, Relation::Assigned, StateFilter::Open);
    issues
        .page(&query, None, &Default::default(), Default::default())
        .await
        .unwrap();
    assert!(!issues.reserve_prefetch());
    assert!(!pulls.reserve_prefetch());
    assert!(
        pulls
            .page(
                &pulls.query(
                    WorkItemKind::PullRequest,
                    Relation::Assigned,
                    StateFilter::Open
                ),
                None,
                &Default::default(),
                Default::default()
            )
            .await
            .is_ok()
    );
}

#[test]
fn search_cooldown_survives_new_windows_until_the_longest_deadline() {
    let now = Instant::now();
    let mut budget = SearchPrefetchBudget::default();
    budget.defer(now, Duration::from_secs(120), RateLimitKind::Primary);
    budget.defer(
        now + Duration::from_secs(1),
        Duration::from_secs(2),
        RateLimitKind::Secondary,
    );
    assert!(!budget.reserve(now + Duration::from_secs(60)));
    assert!(budget.reserve(now + Duration::from_secs(120)));
}

#[tokio::test]
async fn delayed_success_and_error_are_stale_after_every_account_transition() {
    for change in ["aba", "replace", "remove-readd", "close"] {
        for status in [200, 401] {
            let temp = tempfile::tempdir().unwrap();
            let transport = Arc::new(Delayed::default());
            let service = AccountService::open(
                AccountDatabaseConfig::at(temp.path().join("accounts.sqlite3")),
                Arc::new(InMemoryCredentialStore::new()),
                Arc::new(GitHubClient::new(Default::default(), transport.clone())),
                Arc::new(BackgroundExecutor::new(2)),
            )
            .await
            .unwrap();
            service.login(Pat::from_str("account-b")).await.unwrap();
            service.login(Pat::from_str("account-a")).await.unwrap();
            let session = service.repo_service().work_item_session().unwrap();
            let context = session.context().clone();
            let q = session.query(WorkItemKind::Issue, Relation::Assigned, StateFilter::Open);
            let (entered, ready) = tokio::sync::oneshot::channel();
            let (release, resume) = tokio::sync::oneshot::channel();
            *transport.gate.lock().unwrap() = Some((entered, resume, status));
            let task = tokio::spawn(async move {
                session
                    .page(&q, None, &Default::default(), Default::default())
                    .await
            });
            tokio::time::timeout(std::time::Duration::from_secs(5), ready)
                .await
                .unwrap()
                .unwrap();
            let key = AccountKey::new(1, HostId::github());
            match change {
                "aba" => {
                    service
                        .set_active(AccountKey::new(2, HostId::github()))
                        .await
                        .unwrap();
                    service.set_active(key).await.unwrap();
                }
                "replace" => {
                    service
                        .replace(key, Pat::from_str("account-a-new"))
                        .await
                        .unwrap();
                }
                "remove-readd" => {
                    service.remove_saved(key).await.unwrap();
                    service.login(Pat::from_str("account-a")).await.unwrap();
                }
                "close" => service.close().await.unwrap(),
                _ => unreachable!(),
            }
            release.send(()).unwrap();
            assert_eq!(
                task.await.unwrap(),
                Err(WorkItemError::GitHub(GitHubError::StaleContext)),
                "{change}/{status}"
            );
            assert!(!service.repo_service().is_current(&context));
        }
    }
}

#[tokio::test]
async fn a_server_retry_after_stops_foreground_and_speculative_search() {
    let transport = Arc::new(Delayed::default());
    let service = AccountService::new(
        Arc::new(InMemoryCredentialStore::new()),
        Arc::new(GitHubClient::new(Default::default(), transport.clone())),
        Arc::new(BackgroundExecutor::new(2)),
    );
    service.login(Pat::from_str("account-a")).await.unwrap();
    let session = service.repo_service().work_item_session().unwrap();
    let query = session.query(WorkItemKind::Issue, Relation::Assigned, StateFilter::Open);

    // The server answered the first read with a Retry-After of two minutes.
    *transport.search_status.lock().unwrap() = 403;
    *transport.retry_after.lock().unwrap() = Some(120);
    assert!(matches!(
        session
            .page(&query, None, &Default::default(), Default::default())
            .await,
        Err(WorkItemError::GitHub(GitHubError::RateLimited { retry }))
            if retry.seconds == Some(120)
    ));

    // The user's own refresh and page selection must not send during that window.
    assert!(matches!(
        session
            .page(&query, None, &Default::default(), Default::default())
            .await,
        Err(WorkItemError::GitHub(GitHubError::RateLimited { retry }))
            if retry.seconds.is_some_and(|seconds| seconds <= 120)
    ));
    assert_eq!(*transport.search_requests.lock().unwrap(), 1);
    assert!(!session.reserve_prefetch());
}

#[tokio::test]
async fn a_low_search_quota_reserve_only_stops_speculative_prefetch() {
    let transport = Arc::new(Delayed::default());
    let service = AccountService::new(
        Arc::new(InMemoryCredentialStore::new()),
        Arc::new(GitHubClient::new(Default::default(), transport.clone())),
        Arc::new(BackgroundExecutor::new(2)),
    );
    service.login(Pat::from_str("account-a")).await.unwrap();
    let session = service.repo_service().work_item_session().unwrap();
    let query = session.query(WorkItemKind::Issue, Relation::Assigned, StateFilter::Open);

    // A successful read reports only four remaining calls: the reserve is not a server wait.
    *transport.search_remaining.lock().unwrap() = Some(4);
    session
        .page(&query, None, &Default::default(), Default::default())
        .await
        .unwrap();
    assert!(!session.reserve_prefetch());
    session
        .page(&query, None, &Default::default(), Default::default())
        .await
        .expect("the foreground search stays available inside the low-quota reserve");
    assert_eq!(*transport.search_requests.lock().unwrap(), 2);
}

#[tokio::test]
async fn a_confirmed_search_401_retires_the_captured_credential_for_every_reader() {
    let temp = tempfile::tempdir().unwrap();
    let transport = Arc::new(Delayed::default());
    let service = AccountService::open(
        AccountDatabaseConfig::at(temp.path().join("accounts.sqlite3")),
        Arc::new(InMemoryCredentialStore::new()),
        Arc::new(GitHubClient::new(Default::default(), transport.clone())),
        Arc::new(BackgroundExecutor::new(2)),
    )
    .await
    .unwrap();
    service.login(Pat::from_str("account-a")).await.unwrap();
    let rejected = service.repo_service().work_item_session().unwrap();
    let sibling = service.repo_service().work_item_session().unwrap();
    let context = rejected.context().clone();
    let query = rejected.query(WorkItemKind::Issue, Relation::Assigned, StateFilter::Open);

    *transport.search_status.lock().unwrap() = 401;
    assert_eq!(
        rejected
            .page(&query, None, &Default::default(), Default::default())
            .await,
        Err(WorkItemError::GitHub(GitHubError::Unauthorized))
    );
    // The rejection is recorded in the data layer, so a dropped reply cannot keep rows eligible.
    assert!(!service.repo_service().can_publish_repository_list(&context));
    assert!(
        !sibling.can_publish(),
        "a reader captured before the rejection must stop publishing rows"
    );
    assert!(!sibling.reserve_prefetch());

    // A read that only lost repository access stays resource-scoped.
    let transport = Arc::new(Delayed::default());
    let service = AccountService::open(
        AccountDatabaseConfig::at(temp.path().join("denied.sqlite3")),
        Arc::new(InMemoryCredentialStore::new()),
        Arc::new(GitHubClient::new(Default::default(), transport.clone())),
        Arc::new(BackgroundExecutor::new(2)),
    )
    .await
    .unwrap();
    service.login(Pat::from_str("account-a")).await.unwrap();
    let denied = service.repo_service().work_item_session().unwrap();
    let sibling = service.repo_service().work_item_session().unwrap();
    let query = denied.query(WorkItemKind::Issue, Relation::Assigned, StateFilter::Open);
    *transport.search_status.lock().unwrap() = 403;
    assert_eq!(
        denied
            .page(&query, None, &Default::default(), Default::default())
            .await,
        Err(WorkItemError::GitHub(GitHubError::Forbidden))
    );
    assert!(sibling.can_publish());
}

// Two workers: the queued read runs on another thread, which is the interleaving that can acquire
// the permit before the first read publishes its `Retry-After`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_queued_search_rechecks_the_account_cooldown_before_sending() {
    let transport = Arc::new(Delayed::default());
    // A single permit: the second read can only reach the wire after the first finishes.
    let service = AccountService::new(
        Arc::new(InMemoryCredentialStore::new()),
        Arc::new(GitHubClient::new(Default::default(), transport.clone())),
        Arc::new(BackgroundExecutor::new(1)),
    );
    service.login(Pat::from_str("account-a")).await.unwrap();
    let first = service.repo_service().work_item_session().unwrap();
    let queued = service.repo_service().work_item_session().unwrap();
    let budget_account = queued.context().auth().account.clone();
    let budget_session = queued.clone();
    let query = first.query(WorkItemKind::Issue, Relation::Assigned, StateFilter::Open);
    let queued_query = queued.query(WorkItemKind::Issue, Relation::Assigned, StateFilter::Open);

    let (entered, ready) = tokio::sync::oneshot::channel();
    let (release, resume) = tokio::sync::oneshot::channel();
    *transport.gate.lock().unwrap() = Some((entered, resume, 429));
    *transport.retry_after.lock().unwrap() = Some(90);
    let blocking = tokio::spawn({
        let query = query.clone();
        async move {
            first
                .page(&query, None, &Default::default(), Default::default())
                .await
        }
    });
    tokio::time::timeout(std::time::Duration::from_secs(5), ready)
        .await
        .unwrap()
        .unwrap();

    let waiting = tokio::spawn(async move {
        queued
            .page(&queued_query, None, &Default::default(), Default::default())
            .await
    });
    // Give the queued read time to block on the single permit.
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    assert_eq!(*transport.search_requests.lock().unwrap(), 1);

    release.send(()).unwrap();
    assert!(matches!(
        blocking.await.unwrap(),
        Err(WorkItemError::GitHub(GitHubError::RateLimited { retry }))
            if retry.seconds == Some(90)
    ));
    assert!(matches!(
        waiting.await.unwrap(),
        Err(WorkItemError::GitHub(GitHubError::RateLimited { retry }))
            if retry.seconds.is_some_and(|seconds| seconds <= 90)
    ));
    assert_eq!(
        *transport.search_requests.lock().unwrap(),
        1,
        "an already queued read must not send inside the server's wait window"
    );
    // The blocked read reports the remaining wait without extending the recorded deadline.
    let (deadline, kind) = cooldown_for(
        &budget_session.prefetch_budgets,
        &budget_account,
        Instant::now(),
    )
    .expect("the server deadline is still recorded");
    assert!(
        deadline <= Duration::from_secs(90),
        "a locally blocked read must not extend the server's cooldown, got {deadline:?}"
    );
    assert_eq!(kind, RateLimitKind::Secondary);
}

#[tokio::test]
async fn a_secondary_limit_does_not_borrow_the_primary_reset_for_foreground_reads() {
    let transport = Arc::new(Delayed::default());
    let service = AccountService::new(
        Arc::new(InMemoryCredentialStore::new()),
        Arc::new(GitHubClient::new(Default::default(), transport.clone())),
        Arc::new(BackgroundExecutor::new(2)),
    );
    service.login(Pat::from_str("account-a")).await.unwrap();
    let session = service.repo_service().work_item_session().unwrap();
    let query = session.query(WorkItemKind::Issue, Relation::Assigned, StateFilter::Open);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    *transport.search_status.lock().unwrap() = 429;
    *transport.search_remaining.lock().unwrap() = Some(0);
    *transport.search_reset.lock().unwrap() = Some(now + 600);

    assert!(matches!(
        session
            .page(&query, None, &Default::default(), Default::default())
            .await,
        Err(WorkItemError::GitHub(GitHubError::RateLimited { retry }))
            if retry.kind == RateLimitKind::Secondary && retry.seconds.is_none()
    ));
    let requests = *transport.search_requests.lock().unwrap();
    assert!(matches!(
        session
            .page(&query, None, &Default::default(), Default::default())
            .await,
        Err(WorkItemError::GitHub(GitHubError::RateLimited { retry }))
            if retry.kind == RateLimitKind::Secondary
                && retry.seconds.is_some_and(|seconds| seconds <= 60)
    ));
    assert_eq!(*transport.search_requests.lock().unwrap(), requests);
}

#[tokio::test]
async fn an_exhausted_quota_without_retry_after_uses_the_actual_reset() {
    let transport = Arc::new(Delayed::default());
    let service = AccountService::new(
        Arc::new(InMemoryCredentialStore::new()),
        Arc::new(GitHubClient::new(Default::default(), transport.clone())),
        Arc::new(BackgroundExecutor::new(2)),
    );
    service.login(Pat::from_str("account-a")).await.unwrap();
    let session = service.repo_service().work_item_session().unwrap();
    let query = session.query(WorkItemKind::Issue, Relation::Assigned, StateFilter::Open);

    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    *transport.search_status.lock().unwrap() = 403;
    *transport.search_remaining.lock().unwrap() = Some(0);
    *transport.search_reset.lock().unwrap() = Some(now + 170);
    assert!(matches!(
        session
            .page(&query, None, &Default::default(), Default::default())
            .await,
        Err(WorkItemError::GitHub(GitHubError::RateLimited { retry }))
            if retry.kind == RateLimitKind::Primary
                && retry.seconds.is_some_and(|seconds| (160..=170).contains(&seconds))
    ));
    let before = *transport.search_requests.lock().unwrap();
    assert!(matches!(
        session
            .page(&query, None, &Default::default(), Default::default())
            .await,
        Err(WorkItemError::GitHub(GitHubError::RateLimited { retry }))
            if retry.kind == RateLimitKind::Primary
                && retry.seconds.is_some_and(|seconds| seconds <= 170)
    ));
    assert_eq!(*transport.search_requests.lock().unwrap(), before);
}
