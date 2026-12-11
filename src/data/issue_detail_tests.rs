//! Account isolation, cache snapshot, no-store, revocation/missing invalidation and
//! transient-error retention tests for `IssueDetailSession`.

use std::collections::HashMap;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use serde_json::json;

use super::*;
use crate::auth::{InMemoryCredentialStore, token::Pat};
use crate::data::AccountService;
use crate::domain::{AccountKey, HostId};
use crate::github::GitHubClient;
use crate::network::{
    executor::BackgroundExecutor,
    transport::{HttpRequest, HttpResponse, Transport, TransportError, json_response},
};
use crate::storage::{
    accounts::AccountDatabaseConfig,
    cache::{CacheConfig, CacheStore},
};

#[test]
fn legacy_comment_only_snapshot_stays_readable_and_partial_for_activity() {
    let snapshot: SavedComments = serde_json::from_value(json!({
        "collection": vec![0; 16],
        "last_page": 1,
        "per_page": 30,
        "partial": false,
        "comments": [{
            "id": 71,
            "author": null,
            "body": "Original **Markdown**",
            "created_at": "2026-11-01T12:00:00Z",
            "updated_at": "2026-11-01T12:00:00Z",
            "author_association": null,
            "html_url": null
        }]
    }))
    .unwrap();
    assert!(snapshot.timeline.is_legacy());
    assert!(matches!(
        completeness(Some(&snapshot)),
        CacheCompleteness::Partial { .. }
    ));
    let entries = snapshot.timeline.into_entries();
    assert!(
        matches!(&entries[..], [TimelineEntry::Comment(comment)] if comment.id == 71 && comment.body.as_deref() == Some("Original **Markdown**") && comment.reactions.is_empty())
    );
    let current = SavedTimeline::new(entries.clone());
    let roundtrip: SavedTimeline =
        serde_json::from_value(serde_json::to_value(current).unwrap()).unwrap();
    assert!(!roundtrip.is_legacy());
    assert_eq!(roundtrip.into_entries(), entries);
}

#[test]
fn legacy_mixed_timeline_snapshot_drops_only_notification_events() {
    let legacy_event = |kind: &str, detail: Option<&str>| {
        json!({"Event": {
            "identity": {"Upstream": format!("{kind}:42")},
            "kind": kind, "actor": null, "actor_name": null, "occurred_at": null,
            "detail": detail, "review_state": null, "state_reason": null, "body": null
        }})
    };
    let timeline: SavedTimeline = serde_json::from_value(json!({"activity": [
        legacy_event("mentioned", None),
        legacy_event("unlabeled", Some("bug")),
        legacy_event("subscribed", None),
        legacy_event("unassigned", Some("octocat")),
        legacy_event("cross-referenced", Some("Another work item")),
        legacy_event("unsubscribed", None)
    ]}))
    .unwrap();
    assert!(!timeline.is_legacy());
    let entries = timeline.into_entries();
    assert!(
        matches!(&entries[..], [TimelineEntry::Event(label), TimelineEntry::Event(assignment), TimelineEntry::Event(reference)]
        if label.kind == "unlabeled" && label.detail.as_deref() == Some("bug") && label.object.is_none()
        && assignment.kind == "unassigned" && assignment.detail.as_deref() == Some("octocat") && assignment.object.is_none()
        && reference.kind == "cross-referenced" && reference.detail.as_deref() == Some("Another work item"))
    );
}

#[test]
fn legacy_issue_description_snapshot_defaults_to_unknown_reactions() {
    let dto: IssueSnapshotDto = serde_json::from_value(json!({
        "id": 10, "number": 5, "owner": "alice", "name": "demo", "title": "Cached issue",
        "state": "Open", "body": "Original description", "comments_count": 0, "labels": [],
        "created_at": "2026-11-01T12:00:00Z", "updated_at": "2026-11-01T12:00:00Z"
    }))
    .unwrap();
    let detail = dto.into_detail().unwrap();
    assert_eq!(detail.body.as_deref(), Some("Original description"));
    assert!(detail.reactions.is_empty());
}

struct ScriptedTransport {
    routes: Mutex<HashMap<String, Vec<HttpResponse>>>,
    default_issue_body: Mutex<String>,
    gate: Mutex<
        Option<(
            tokio::sync::oneshot::Sender<()>,
            tokio::sync::oneshot::Receiver<()>,
        )>,
    >,
}

impl ScriptedTransport {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            routes: Mutex::new(HashMap::new()),
            default_issue_body: Mutex::new("Initial body".into()),
            gate: Mutex::new(None),
        })
    }

    fn set_gate(
        &self,
        entered: tokio::sync::oneshot::Sender<()>,
        resume: tokio::sync::oneshot::Receiver<()>,
    ) {
        *self.gate.lock().unwrap() = Some((entered, resume));
    }

    fn push(&self, path: &str, response: HttpResponse) {
        self.routes
            .lock()
            .unwrap()
            .entry(path.to_string())
            .or_default()
            .push(response);
    }

    fn set_default_body(&self, body: &str) {
        *self.default_issue_body.lock().unwrap() = body.to_string();
    }
}

impl Transport for ScriptedTransport {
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
                return Ok(json_response(
                    200,
                    &json!({
                        "id": if second { 2 } else { 1 },
                        "login": if second { "account-b" } else { "account-a" }
                    })
                    .to_string(),
                ));
            }
            if let Some(queue) = self.routes.lock().unwrap().get_mut(url.path())
                && !queue.is_empty()
            {
                return Ok(queue.remove(0));
            }
            let gate = self.gate.lock().unwrap().take();
            if let Some((entered, resume)) = gate {
                let _ = entered.send(());
                let _ = resume.await;
            }
            if url.path().starts_with("/repos/acme/") && !url.path().contains("/issues/") {
                let name = url.path().rsplit('/').next().unwrap();
                let id = match name {
                    "one" => 10,
                    "two" => 20,
                    _ => 30,
                };
                return Ok(json_response(200, &json!({
                    "id": id, "name": name, "owner": {"id": 1, "login": "acme"}, "private": true,
                    "fork": false, "archived": false
                }).to_string()));
            }
            if url.path().ends_with("/timeline") {
                return Ok(json_response(200, "[]"));
            }
            let body = self.default_issue_body.lock().unwrap().clone();
            let number = url
                .path()
                .rsplit('/')
                .next()
                .unwrap()
                .parse::<u64>()
                .unwrap();
            Ok(json_response(
                200,
                &json!({
                    "id": 100,
                    "number": number,
                    "title": "Sample issue",
                    "state": "open",
                    "user": { "id": 1, "login": "account-a" },
                    "body": body,
                    "comments": 0,
                    "labels": [],
                    "created_at": "2026-11-01T10:00:00Z",
                    "updated_at": "2026-11-01T10:00:00Z"
                })
                .to_string(),
            ))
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

fn response_with_headers(status: u16, body: &str, headers: &[(&str, &str)]) -> HttpResponse {
    HttpResponse {
        status,
        headers: headers
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect(),
        body: body.to_string(),
    }
}

async fn open_with_cache(
    temp: &tempfile::TempDir,
    transport: Arc<ScriptedTransport>,
) -> AccountService {
    let cache = CacheStore::open(CacheConfig::at(temp.path().join("cache"))).unwrap();
    let executor = Arc::new(BackgroundExecutor::new(4));
    let client = Arc::new(GitHubClient::new(Default::default(), transport));
    let service = AccountService::open_with_cache(
        AccountDatabaseConfig::at(temp.path().join("accounts.sqlite3")),
        Arc::new(InMemoryCredentialStore::new()),
        client,
        executor,
        cache,
    )
    .await
    .unwrap();
    service
        .login(Pat::new("ghp_account-a".to_string()))
        .await
        .unwrap();
    service
}

async fn read_issue(
    session: &IssueDetailSession,
    locator: &IssueLocator,
) -> Result<LiveIssue, IssueDetailError> {
    session
        .refresh_issue(
            locator,
            &IssueDetailLimits::default(),
            CancellationToken::default(),
        )
        .await
        .result
}

async fn cached(session: &IssueDetailSession, locator: &IssueLocator) -> Option<CachedReading> {
    session
        .cached(
            locator,
            &IssueDetailLimits::default(),
            &CancellationToken::default(),
        )
        .await
}

async fn first_comments(
    session: &IssueDetailSession,
    locator: &IssueLocator,
    live: &LiveIssue,
) -> Refresh<LiveComments> {
    session
        .refresh_comments(
            locator,
            live.scope.as_ref(),
            None,
            None,
            &IssueDetailLimits::default(),
            CancellationToken::default(),
            true,
        )
        .await
}

#[tokio::test]
async fn caches_complete_comments_and_isolates_account_repository_and_selection() {
    let temp = tempfile::tempdir().unwrap();
    let transport = ScriptedTransport::new();
    let service = open_with_cache(&temp, transport.clone()).await;
    let repos = service.repo_service();
    let session = repos.issue_detail_session().unwrap();
    let one = IssueLocator::new("acme", "one", 42).unwrap();
    let two = IssueLocator::new("acme", "two", 42).unwrap();
    let alias = IssueLocator::new("ACME", "ONE", 42).unwrap();

    let live = read_issue(&session, &one).await.unwrap();
    let saved = cached(&session, &alias).await.unwrap();
    assert_eq!(saved.scope.repository, 10);
    assert_eq!(saved.issue.body.as_deref(), Some("Initial body"));
    assert!(cached(&session, &two).await.is_none());
    first_comments(&session, &one, &live).await.result.unwrap();
    let empty = cached(&session, &one).await.unwrap().comments.unwrap();
    assert!(empty.timeline.into_entries().is_empty());
    assert!(!empty.partial);

    service
        .login(Pat::from_str("synthetic-account-b"))
        .await
        .unwrap();
    assert!(!session.verify());
    assert!(
        cached(&repos.issue_detail_session().unwrap(), &one)
            .await
            .is_none()
    );
    service
        .set_active(AccountKey::new(1, HostId::github()))
        .await
        .unwrap();
    assert!(
        !session.verify(),
        "switching back must not revive the old session"
    );
    assert!(
        cached(&repos.issue_detail_session().unwrap(), &one)
            .await
            .is_some()
    );
}

#[tokio::test]
async fn issue_and_comments_no_store_and_denial_invalidate_the_corresponding_snapshot() {
    let temp = tempfile::tempdir().unwrap();
    let transport = ScriptedTransport::new();
    let service = open_with_cache(&temp, transport.clone()).await;
    let session = service.repo_service().issue_detail_session().unwrap();
    let target = IssueLocator::new("acme", "widgets", 42).unwrap();
    let path = "/repos/acme/widgets/issues/42";
    let comments = "/repos/acme/widgets/issues/42/timeline";

    let live = read_issue(&session, &target).await.unwrap();
    first_comments(&session, &target, &live)
        .await
        .result
        .unwrap();
    transport.push(path, json_response(503, "{}"));
    assert!(
        read_issue(&session, &target)
            .await
            .unwrap_err()
            .is_transient()
    );
    assert!(cached(&session, &target).await.unwrap().comments.is_some());

    transport.push(
        comments,
        response_with_headers(503, "{}", &[("cache-control", "no-store")]),
    );
    let attempt = first_comments(&session, &target, &live).await;
    assert!(attempt.no_store && attempt.result.unwrap_err().is_transient());
    assert!(cached(&session, &target).await.unwrap().comments.is_none());

    first_comments(&session, &target, &live)
        .await
        .result
        .unwrap();
    transport.push(
        path,
        response_with_headers(503, "{}", &[("cache-control", "no-store")]),
    );
    assert!(
        read_issue(&session, &target)
            .await
            .unwrap_err()
            .is_transient()
    );
    assert!(cached(&session, &target).await.is_none());

    let live = read_issue(&session, &target).await.unwrap();
    transport.push(comments, json_response(403, "{}"));
    assert!(
        first_comments(&session, &target, &live)
            .await
            .result
            .unwrap_err()
            .is_auth_or_permission()
    );
    assert!(cached(&session, &target).await.is_none());

    read_issue(&session, &target).await.unwrap();
    transport.push(
        path,
        response_with_headers(
            200,
            &json!({
                "id": 100, "number": 42, "title": "Sample issue", "state": "open",
                "body": "Do not retain", "created_at": "", "updated_at": ""
            })
            .to_string(),
            &[("cache-control", "no-store")],
        ),
    );
    let live = read_issue(&session, &target).await.unwrap();
    assert_eq!(live.issue.body.as_deref(), Some("Do not retain"));
    assert!(live.scope.is_none());
    assert!(cached(&session, &target).await.is_none());
}

#[tokio::test]
async fn confirmed_issue_denial_is_persisted_after_the_reader_leaves() {
    let temp = tempfile::tempdir().unwrap();
    let transport = ScriptedTransport::new();
    let service = open_with_cache(&temp, transport.clone()).await;
    let repos = service.repo_service();
    let session = repos.issue_detail_session().unwrap();
    let target = IssueLocator::new("acme", "widgets", 42).unwrap();
    let unrelated = IssueLocator::new("acme", "widgets", 43).unwrap();
    read_issue(&session, &target).await.unwrap();
    read_issue(&session, &unrelated).await.unwrap();
    assert!(cached(&session, &target).await.is_some());

    transport.push("/repos/acme/widgets/issues/42", json_response(403, "{}"));
    let (entered, release) = repos.pause_reading_cleanup();
    let (cancel, source) = CancellationToken::new();
    let pending = tokio::spawn({
        let session = session.clone();
        let target = target.clone();
        async move {
            session
                .refresh_issue(&target, &IssueDetailLimits::default(), cancel)
                .await
                .result
        }
    });
    entered.await.unwrap();
    source.cancel();
    release.send(()).unwrap();
    assert!(pending.await.unwrap().unwrap_err().is_cancelled());
    assert!(
        cached(&session, &target).await.is_none(),
        "the denied issue must not replay after the reader switched away"
    );
    let survivor = cached(&session, &unrelated).await.unwrap();
    assert_eq!(survivor.issue.body.as_deref(), Some("Initial body"));
}

#[tokio::test]
async fn confirmed_activity_denial_is_persisted_after_the_reader_leaves() {
    let temp = tempfile::tempdir().unwrap();
    let transport = ScriptedTransport::new();
    let service = open_with_cache(&temp, transport.clone()).await;
    let repos = service.repo_service();
    let session = repos.issue_detail_session().unwrap();
    let target = IssueLocator::new("acme", "widgets", 42).unwrap();
    let live = read_issue(&session, &target).await.unwrap();
    first_comments(&session, &target, &live)
        .await
        .result
        .unwrap();
    assert!(cached(&session, &target).await.unwrap().comments.is_some());

    transport.push(
        "/repos/acme/widgets/issues/42/timeline",
        json_response(403, "{}"),
    );
    let (entered, release) = repos.pause_reading_cleanup();
    let (cancel, source) = CancellationToken::new();
    let pending = tokio::spawn({
        let session = session.clone();
        let target = target.clone();
        async move {
            let limits = IssueDetailLimits::default();
            session
                .refresh_comments(
                    &target,
                    live.scope.as_ref(),
                    None,
                    None,
                    &limits,
                    cancel,
                    true,
                )
                .await
                .result
        }
    });
    entered.await.unwrap();
    source.cancel();
    release.send(()).unwrap();
    assert!(pending.await.unwrap().unwrap_err().is_cancelled());
    assert!(
        cached(&session, &target).await.is_none(),
        "denied activity must not replay its route after the reader switched away"
    );
}

#[tokio::test]
async fn cancelled_no_store_activity_refresh_still_clears_saved_comments() {
    let temp = tempfile::tempdir().unwrap();
    let transport = ScriptedTransport::new();
    let service = open_with_cache(&temp, transport.clone()).await;
    let repos = service.repo_service();
    let session = repos.issue_detail_session().unwrap();
    let target = IssueLocator::new("acme", "widgets", 42).unwrap();
    let live = read_issue(&session, &target).await.unwrap();
    first_comments(&session, &target, &live)
        .await
        .result
        .unwrap();
    assert!(cached(&session, &target).await.unwrap().comments.is_some());

    transport.push(
        "/repos/acme/widgets/issues/42/timeline",
        response_with_headers(503, "{}", &[("cache-control", "no-store")]),
    );
    let (entered, release) = repos.pause_reading_cleanup();
    let (cancel, source) = CancellationToken::new();
    let pending = tokio::spawn({
        let session = session.clone();
        let target = target.clone();
        async move {
            let limits = IssueDetailLimits::default();
            session
                .refresh_comments(
                    &target,
                    live.scope.as_ref(),
                    None,
                    None,
                    &limits,
                    cancel,
                    true,
                )
                .await
        }
    });
    entered.await.unwrap();
    source.cancel();
    release.send(()).unwrap();
    let refresh = pending.await.unwrap();
    assert!(refresh.no_store && refresh.result.unwrap_err().is_cancelled());
    assert!(
        refresh.retired,
        "a cancelled no-store activity reply reports the saved activity retired"
    );
    let retained = cached(&session, &target).await.unwrap();
    assert!(
        retained.comments.is_none(),
        "a cancelled no-store activity reply must still clear the saved activity"
    );
    assert_eq!(retained.issue.body.as_deref(), Some("Initial body"));
}

#[tokio::test]
async fn a_no_store_activity_reply_still_clears_activity_a_newer_read_reserved_but_did_not_publish()
{
    let temp = tempfile::tempdir().unwrap();
    let transport = ScriptedTransport::new();
    let service = open_with_cache(&temp, transport.clone()).await;
    let repos = service.repo_service();
    let session = repos.issue_detail_session().unwrap();
    let target = IssueLocator::new("acme", "widgets", 42).unwrap();
    let live = read_issue(&session, &target).await.unwrap();
    first_comments(&session, &target, &live)
        .await
        .result
        .unwrap();
    assert!(cached(&session, &target).await.unwrap().comments.is_some());

    transport.push(
        "/repos/acme/widgets/issues/42/timeline",
        response_with_headers(503, "{}", &[("cache-control", "no-store")]),
    );
    let (entered, release) = repos.pause_reading_cleanup();
    let (cancel, source) = CancellationToken::new();
    let slow = tokio::spawn({
        let session = session.clone();
        let target = target.clone();
        let scope = live.scope.clone();
        async move {
            session
                .refresh_comments(
                    &target,
                    scope.as_ref(),
                    None,
                    None,
                    &IssueDetailLimits::default(),
                    cancel,
                    true,
                )
                .await
        }
    });
    entered.await.unwrap();

    // A newer read reserves the same activity slot, then ends before publishing.
    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
    let (resume_tx, resume_rx) = tokio::sync::oneshot::channel();
    transport.set_gate(entered_tx, resume_rx);
    let newer = tokio::spawn({
        let session = session.clone();
        let target = target.clone();
        let scope = live.scope.clone();
        async move {
            let (cancel, source) = CancellationToken::new();
            let read = tokio::spawn(async move {
                session
                    .refresh_comments(
                        &target,
                        scope.as_ref(),
                        None,
                        None,
                        &IssueDetailLimits::default(),
                        cancel,
                        true,
                    )
                    .await
            });
            let _ = tokio::time::timeout(std::time::Duration::from_secs(3), entered_rx).await;
            source.cancel();
            drop(resume_tx);
            read.await.unwrap()
        }
    });
    let abandoned = newer.await.unwrap();
    assert!(
        abandoned.result.is_err(),
        "the newer read published nothing"
    );
    assert!(
        cached(&session, &target).await.unwrap().comments.is_some(),
        "the saved activity is still the old one"
    );

    source.cancel();
    release.send(()).unwrap();
    let stale = slow.await.unwrap();
    assert!(
        stale.retired,
        "the cleanup still retires the activity it observed"
    );
    let retained = cached(&session, &target).await.unwrap();
    assert!(
        retained.comments.is_none(),
        "a read that only reserved the slot must not keep the retired activity replayable"
    );
    assert_eq!(retained.issue.body.as_deref(), Some("Initial body"));
}

/// Contract coverage for the carried-forward ordering: a body refresh republishes the entry with
/// the same activity while an older no-store activity cleanup is paused. The saved activity is
/// still not storable, so it must be dropped and the body kept. Both the ticket discard and the
/// activity-identity discard satisfy this fixture, so it pins the outcome rather than isolating
/// which cleanup ran; `a_no_store_activity_reply_still_clears_activity_a_newer_read_reserved_but_did_not_publish`
/// isolates the case a lost ticket alone would miss.
#[tokio::test]
async fn a_no_store_activity_reply_clears_activity_a_body_refresh_carried_forward() {
    let temp = tempfile::tempdir().unwrap();
    let transport = ScriptedTransport::new();
    let service = open_with_cache(&temp, transport.clone()).await;
    let repos = service.repo_service();
    let session = repos.issue_detail_session().unwrap();
    let target = IssueLocator::new("acme", "widgets", 42).unwrap();
    let live = read_issue(&session, &target).await.unwrap();
    first_comments(&session, &target, &live)
        .await
        .result
        .unwrap();
    assert!(cached(&session, &target).await.unwrap().comments.is_some());

    transport.push(
        "/repos/acme/widgets/issues/42/timeline",
        response_with_headers(503, "{}", &[("cache-control", "no-store")]),
    );
    let (entered, release) = repos.pause_reading_cleanup();
    let (cancel, source) = CancellationToken::new();
    let slow = tokio::spawn({
        let session = session.clone();
        let target = target.clone();
        let scope = live.scope.clone();
        async move {
            session
                .refresh_comments(
                    &target,
                    scope.as_ref(),
                    None,
                    None,
                    &IssueDetailLimits::default(),
                    cancel,
                    true,
                )
                .await
        }
    });
    entered.await.unwrap();

    // A body refresh republishes the same activity underneath the paused activity cleanup.
    let body_refresh = read_issue(&session, &target).await.unwrap();
    assert_eq!(body_refresh.issue.body.as_deref(), Some("Initial body"));
    assert!(cached(&session, &target).await.unwrap().comments.is_some());

    source.cancel();
    release.send(()).unwrap();
    let stale = slow.await.unwrap();
    assert!(
        stale.retired,
        "the no-store activity reply retires the activity it observed"
    );
    let retained = cached(&session, &target).await.unwrap();
    assert!(
        retained.comments.is_none(),
        "a body refresh that carried the activity forward must not keep it replayable"
    );
    assert_eq!(retained.issue.body.as_deref(), Some("Initial body"));
}

#[tokio::test]
async fn a_stale_identity_no_store_discard_does_not_report_the_newer_reading_retired() {
    let temp = tempfile::tempdir().unwrap();
    let transport = ScriptedTransport::new();
    let service = open_with_cache(&temp, transport.clone()).await;
    let repos = service.repo_service();
    let session = repos.issue_detail_session().unwrap();
    let target = IssueLocator::new("acme", "widgets", 42).unwrap();
    let live = read_issue(&session, &target).await.unwrap();
    first_comments(&session, &target, &live)
        .await
        .result
        .unwrap();

    // The first identity reply says not to store and pauses in its cleanup; a second refresh
    // then republishes the reading before that cleanup can discard anything.
    transport.push(
        "/repos/acme/widgets",
        response_with_headers(
            200,
            &json!({
                "id": 30, "name": "widgets", "owner": {"id": 1, "login": "acme"},
                "private": true, "fork": false, "archived": false
            })
            .to_string(),
            &[("cache-control", "no-store")],
        ),
    );
    let (entered, release) = repos.pause_reading_cleanup();
    let (cancel, source) = CancellationToken::new();
    let slow = tokio::spawn({
        let session = session.clone();
        let target = target.clone();
        async move {
            session
                .refresh_issue(&target, &IssueDetailLimits::default(), cancel)
                .await
        }
    });
    entered.await.unwrap();

    // While the slow cleanup is paused, a newer read replaces both tickets and publishes.
    // Publish a distinct body so the replay below proves it is the newer representation.
    transport
        .default_issue_body
        .lock()
        .unwrap()
        .push_str(" republished");
    let newer = read_issue(&session, &target).await.unwrap();
    assert_eq!(
        newer.issue.body.as_deref(),
        Some("Initial body republished")
    );

    source.cancel();
    release.send(()).unwrap();
    let stale = slow.await.unwrap();
    // The newer reading published over the same entry, so the observed entry no longer exists and
    // nothing this reply could retire is left: neither the entry nor the ticket names it.
    assert!(
        !stale.retired,
        "the newer reading is not reported as retired"
    );
    let replayable = cached(&session, &target)
        .await
        .expect("the newer reading stays replayable");
    assert_eq!(
        replayable.issue.body.as_deref(),
        Some("Initial body republished"),
        "the newer published reading is the one that survives"
    );
}

#[tokio::test]
async fn a_cleanup_still_retires_the_reading_a_newer_read_reserved_but_never_published() {
    let temp = tempfile::tempdir().unwrap();
    let transport = ScriptedTransport::new();
    let service = open_with_cache(&temp, transport.clone()).await;
    let repos = service.repo_service();
    let session = repos.issue_detail_session().unwrap();
    let target = IssueLocator::new("acme", "widgets", 42).unwrap();
    let live = read_issue(&session, &target).await.unwrap();
    first_comments(&session, &target, &live)
        .await
        .result
        .unwrap();

    // An identity reply says not to store and pauses in its cleanup.
    transport.push(
        "/repos/acme/widgets",
        response_with_headers(
            200,
            &json!({
                "id": 30, "name": "widgets", "owner": {"id": 1, "login": "acme"},
                "private": true, "fork": false, "archived": false
            })
            .to_string(),
            &[("cache-control", "no-store")],
        ),
    );
    let (entered, release) = repos.pause_reading_cleanup();
    let (cancel, source) = CancellationToken::new();
    let slow = tokio::spawn({
        let session = session.clone();
        let target = target.clone();
        async move {
            session
                .refresh_issue(&target, &IssueDetailLimits::default(), cancel)
                .await
        }
    });
    entered.await.unwrap();

    // A newer read reserves both write tickets, is held inside its request, then ends without
    // publishing. Only the reservation happened; the saved reading is still the old one.
    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
    let (resume_tx, resume_rx) = tokio::sync::oneshot::channel();
    transport.set_gate(entered_tx, resume_rx);
    let newer = tokio::spawn({
        let session = session.clone();
        let target = target.clone();
        async move {
            let (cancel, source) = CancellationToken::new();
            let read = tokio::spawn(async move {
                session
                    .refresh_issue(&target, &IssueDetailLimits::default(), cancel)
                    .await
            });
            let _ = tokio::time::timeout(std::time::Duration::from_secs(3), entered_rx).await;
            source.cancel();
            drop(resume_tx);
            read.await.unwrap()
        }
    });
    let abandoned = newer.await.unwrap();
    assert!(
        abandoned.result.is_err(),
        "the newer read published nothing"
    );
    assert!(
        cached(&session, &target)
            .await
            .is_some_and(|reading| reading.issue.body.as_deref() == Some("Initial body")),
        "the old reading is still the saved one"
    );

    source.cancel();
    release.send(()).unwrap();
    let stale = slow.await.unwrap();
    assert!(
        stale.retired,
        "the cleanup still retires the representation it observed"
    );
    assert!(
        cached(&session, &target).await.is_none(),
        "a read that only reserved tickets must not keep the retired reading replayable"
    );
}

#[tokio::test]
async fn identity_no_store_clears_the_reading_after_the_reader_leaves() {
    let temp = tempfile::tempdir().unwrap();
    let transport = ScriptedTransport::new();
    let service = open_with_cache(&temp, transport.clone()).await;
    let repos = service.repo_service();
    let session = repos.issue_detail_session().unwrap();
    let target = IssueLocator::new("acme", "widgets", 42).unwrap();
    let live = read_issue(&session, &target).await.unwrap();
    first_comments(&session, &target, &live)
        .await
        .result
        .unwrap();
    assert!(cached(&session, &target).await.unwrap().comments.is_some());

    transport.push(
        "/repos/acme/widgets",
        response_with_headers(
            200,
            &json!({
                "id": 30, "name": "widgets", "owner": {"id": 1, "login": "acme"},
                "private": true, "fork": false, "archived": false
            })
            .to_string(),
            &[("cache-control", "no-store")],
        ),
    );
    let (entered, release) = repos.pause_reading_cleanup();
    let (cancel, source) = CancellationToken::new();
    let pending = tokio::spawn({
        let session = session.clone();
        let target = target.clone();
        async move {
            session
                .refresh_issue(&target, &IssueDetailLimits::default(), cancel)
                .await
        }
    });
    entered.await.unwrap();
    source.cancel();
    release.send(()).unwrap();
    let refresh = pending.await.unwrap();
    assert!(refresh.result.unwrap_err().is_cancelled());
    assert!(
        refresh.retired,
        "an identity no-store reading reports that it retired the stored reading"
    );
    assert!(
        cached(&session, &target).await.is_none(),
        "an identity no-store reading must not stay offline after the reader leaves"
    );
}

#[tokio::test]
async fn identity_no_store_with_stale_account_does_not_report_retirement() {
    let temp = tempfile::tempdir().unwrap();
    let transport = ScriptedTransport::new();
    let service = open_with_cache(&temp, transport.clone()).await;
    let repos = service.repo_service();
    let session = repos.issue_detail_session().unwrap();
    let target = IssueLocator::new("acme", "widgets", 42).unwrap();
    read_issue(&session, &target).await.unwrap();

    transport.push(
        "/repos/acme/widgets",
        response_with_headers(
            200,
            &json!({
                "id": 30, "name": "widgets", "owner": {"id": 1, "login": "acme"},
                "private": true, "fork": false, "archived": false
            })
            .to_string(),
            &[("cache-control", "no-store")],
        ),
    );
    let (entered, release) = repos.pause_reading_cleanup();
    let (cancel, source) = CancellationToken::new();
    let pending = tokio::spawn({
        let session = session.clone();
        let target = target.clone();
        async move {
            session
                .refresh_issue(&target, &IssueDetailLimits::default(), cancel)
                .await
        }
    });
    entered.await.unwrap();
    service
        .replace(
            AccountKey::new(1, HostId::github()),
            Pat::from_str("synthetic-account-replacement"),
        )
        .await
        .unwrap();
    source.cancel();
    release.send(()).unwrap();
    let refresh = pending.await.unwrap();
    assert!(matches!(
        refresh.result,
        Err(IssueDetailError::GitHub(GitHubError::StaleContext))
    ));
    assert!(!refresh.retired);
}

#[tokio::test]
async fn identity_no_store_with_stale_authorization_does_not_report_retirement() {
    let temp = tempfile::tempdir().unwrap();
    let transport = ScriptedTransport::new();
    let service = open_with_cache(&temp, transport.clone()).await;
    let repos = service.repo_service();
    let session = repos.issue_detail_session().unwrap();
    let target = IssueLocator::new("acme", "widgets", 42).unwrap();
    read_issue(&session, &target).await.unwrap();

    transport.push(
        "/repos/acme/widgets",
        response_with_headers(
            200,
            &json!({
                "id": 30, "name": "widgets", "owner": {"id": 1, "login": "acme"},
                "private": true, "fork": false, "archived": false
            })
            .to_string(),
            &[("cache-control", "no-store")],
        ),
    );
    let (entered, release) = repos.pause_reading_cleanup();
    let (cancel, source) = CancellationToken::new();
    let pending = tokio::spawn({
        let session = session.clone();
        let target = target.clone();
        async move {
            session
                .refresh_issue(&target, &IssueDetailLimits::default(), cancel)
                .await
        }
    });
    entered.await.unwrap();
    let cache = repos.cache(session.context()).unwrap();
    cache
        .store()
        .revoke_repository(cache.scope(), Some(30))
        .unwrap();
    source.cancel();
    release.send(()).unwrap();
    let refresh = pending.await.unwrap();
    assert!(matches!(
        refresh.result,
        Err(IssueDetailError::GitHub(GitHubError::StaleContext))
    ));
    assert!(!refresh.retired);
}

#[tokio::test]
async fn in_flight_issue_cannot_restore_a_snapshot_after_concurrent_denial() {
    let temp = tempfile::tempdir().unwrap();
    let transport = ScriptedTransport::new();
    let service = open_with_cache(&temp, transport.clone()).await;
    let session = service.repo_service().issue_detail_session().unwrap();
    let locator = IssueLocator::new("acme", "widgets", 99).unwrap();
    read_issue(&session, &locator).await.unwrap();

    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
    let (resume_tx, resume_rx) = tokio::sync::oneshot::channel();
    transport.set_gate(entered_tx, resume_rx);
    let pending = tokio::spawn({
        let session = session.clone();
        let locator = locator.clone();
        async move { read_issue(&session, &locator).await }
    });
    tokio::time::timeout(std::time::Duration::from_secs(3), entered_rx)
        .await
        .unwrap()
        .unwrap();
    transport.push("/repos/acme/widgets/issues/99", json_response(404, "{}"));
    assert!(
        read_issue(&session, &locator)
            .await
            .unwrap_err()
            .is_missing()
    );
    resume_tx.send(()).unwrap();
    pending.await.unwrap().unwrap();
    assert!(cached(&session, &locator).await.is_none());
}

#[tokio::test]
async fn repository_revocation_and_credential_rotation_require_fresh_authorized_reads() {
    let temp = tempfile::tempdir().unwrap();
    let transport = ScriptedTransport::new();
    let service = open_with_cache(&temp, transport.clone()).await;
    let repos = service.repo_service();
    let session = repos.issue_detail_session().unwrap();
    let target = IssueLocator::new("acme", "two", 2).unwrap();
    read_issue(&session, &target).await.unwrap();
    let old = cached(&session, &target).await.unwrap();
    let cache = repos.cache(session.context()).unwrap();
    cache
        .store()
        .revoke_repository(cache.scope(), Some(20))
        .unwrap();
    assert!(!old.authorization.is_current());
    assert!(cached(&session, &target).await.is_none());
    read_issue(&session, &target).await.unwrap();
    let before_rotation = cached(&session, &target).await.unwrap();

    service
        .replace(
            AccountKey::new(1, HostId::github()),
            Pat::from_str("synthetic-issue-replacement"),
        )
        .await
        .unwrap();
    let replacement = repos.issue_detail_session().unwrap();
    assert!(!session.verify());
    assert!(!before_rotation.authorization.is_current());
    assert!(cached(&replacement, &target).await.is_none());
    transport.push("/repos/acme/two", json_response(503, "{}"));
    assert!(
        read_issue(&replacement, &target)
            .await
            .unwrap()
            .scope
            .is_none()
    );
    assert!(cached(&replacement, &target).await.is_none());
    transport.set_default_body("Read under replacement credentials");
    let live = read_issue(&replacement, &target).await.unwrap();
    assert!(
        live.scope.is_some(),
        "fresh metadata must unlock the numeric repository gate"
    );
    first_comments(&replacement, &target, &live)
        .await
        .result
        .unwrap();
    let saved = cached(&replacement, &target).await.unwrap();
    assert_eq!(
        saved.issue.body.as_deref(),
        Some("Read under replacement credentials")
    );
    assert!(saved.comments.is_some());

    transport.push("/repos/acme/one/issues/1", json_response(401, "{}"));
    let other = IssueLocator::new("acme", "one", 1).unwrap();
    assert_eq!(
        read_issue(&replacement, &other).await.unwrap_err(),
        GitHubError::Unauthorized.into()
    );
    assert!(!saved.authorization.is_current());
    assert!(cached(&replacement, &target).await.is_none());
}
