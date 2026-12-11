//! Controller and GPUI view tests for `IssueDetailView`.

use std::collections::HashMap;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use gpui::{Entity, TestAppContext, VisualContext, VisualTestContext, px, size};
use serde_json::json;

use super::controller::{CommentsRequestMode, IssueOrigin};
use super::*;
use crate::auth::{InMemoryCredentialStore, token::Pat};
use crate::data::AccountService;
use crate::github::GitHubClient;
use crate::network::{
    cancel::CancellationToken,
    executor::BackgroundExecutor,
    transport::{HttpRequest, HttpResponse, Transport, TransportError, json_response},
};
use crate::storage::{
    accounts::AccountDatabaseConfig,
    cache::{CacheConfig, CacheStore},
};

struct FixtureTransport {
    routes: Mutex<HashMap<String, Vec<HttpResponse>>>,
    graphql: Mutex<HashMap<String, Vec<HttpResponse>>>,
    recorded_graphql: Mutex<Vec<serde_json::Value>>,
    recorded_routes: Mutex<Vec<String>>,
    held_route: Mutex<Option<(String, tokio::sync::oneshot::Receiver<()>)>>,
}

impl FixtureTransport {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            routes: Mutex::new(HashMap::new()),
            graphql: Mutex::new(HashMap::new()),
            recorded_graphql: Mutex::new(Vec::new()),
            recorded_routes: Mutex::new(Vec::new()),
            held_route: Mutex::new(None),
        })
    }

    fn set(&self, key: &str, responses: Vec<HttpResponse>) {
        self.routes
            .lock()
            .unwrap()
            .insert(key.to_string(), responses);
    }

    fn set_graphql(&self, operation: &str, responses: Vec<HttpResponse>) {
        self.graphql
            .lock()
            .unwrap()
            .insert(operation.to_string(), responses);
    }

    fn hold_response(&self, path: &str) -> tokio::sync::oneshot::Sender<()> {
        let (release, receiver) = tokio::sync::oneshot::channel();
        *self.held_route.lock().unwrap() = Some((path.to_string(), receiver));
        release
    }

    fn requests(&self, path: &str) -> usize {
        self.recorded_routes
            .lock()
            .unwrap()
            .iter()
            .filter(|key| *key == path)
            .count()
    }

    fn graphql_requests(&self) -> Vec<serde_json::Value> {
        self.recorded_graphql.lock().unwrap().clone()
    }
}

impl Transport for FixtureTransport {
    fn execute<'a>(
        &'a self,
        request: HttpRequest,
        cancel: CancellationToken,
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
            if url.path() == "/graphql" {
                let body: serde_json::Value =
                    serde_json::from_str(request.body.as_deref().unwrap_or("")).unwrap_or_default();
                self.recorded_graphql.lock().unwrap().push(body.clone());
                let query = body["query"].as_str().unwrap_or_default();
                let op = [
                    "IssueStatusMetadata",
                    "ResolveDuplicateIssue",
                    "SetIssueStatus",
                ]
                .into_iter()
                .find(|name| query.contains(name));
                if let Some(op) = op {
                    let mut map = self.graphql.lock().unwrap();
                    if let Some(queue) = map.get_mut(op) {
                        if queue.len() > 1 {
                            return Ok(queue.remove(0));
                        }
                        if let Some(last) = queue.first() {
                            return Ok(last.clone());
                        }
                    }
                }
            }
            let key = match url.query() {
                Some(q) if !q.is_empty() => format!("{}?{q}", url.path()),
                _ => url.path().to_string(),
            };
            self.recorded_routes.lock().unwrap().push(key.clone());
            let gate = {
                let mut held_route = self.held_route.lock().unwrap();
                if held_route.as_ref().is_some_and(|(path, _)| path == &key) {
                    held_route.take().map(|(_, receiver)| receiver)
                } else {
                    None
                }
            };
            if let Some(gate) = gate {
                tokio::select! {
                    _ = cancel.cancelled() => return Err(TransportError::Cancelled),
                    _ = gate => {}
                }
            }
            let mut map = self.routes.lock().unwrap();
            if let Some(queue) = map.get_mut(&key) {
                if queue.len() > 1 {
                    return Ok(queue.remove(0));
                }
                if let Some(last) = queue.first() {
                    return Ok(last.clone());
                }
            }
            if let Some(queue) = map.get_mut(url.path()) {
                if queue.len() > 1 {
                    return Ok(queue.remove(0));
                }
                if let Some(last) = queue.first() {
                    return Ok(last.clone());
                }
            }
            if url.path() == "/repos/acme/widgets" {
                return Ok(json_response(
                    200,
                    r#"{"id": 10, "name": "widgets", "owner": {"login": "acme"}}"#,
                ));
            }
            Ok(json_response(404, "{}"))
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

fn response(status: u16, body: &str, headers: &[(&str, &str)]) -> HttpResponse {
    HttpResponse {
        status,
        headers: headers
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect(),
        body: body.to_string(),
    }
}

struct Harness {
    _temp: tempfile::TempDir,
    runtime: tokio::runtime::Runtime,
    service: AccountService,
    executor: Arc<BackgroundExecutor>,
    transport: Arc<FixtureTransport>,
}

impl Harness {
    fn new(with_cache: bool) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let transport = FixtureTransport::new();
        let executor = Arc::new(BackgroundExecutor::new(4));
        let client = Arc::new(GitHubClient::new(Default::default(), transport.clone()));
        let service = if with_cache {
            let cache = CacheStore::open(CacheConfig::at(temp.path().join("cache"))).unwrap();
            runtime
                .block_on(AccountService::open_with_cache(
                    AccountDatabaseConfig::at(temp.path().join("accounts.sqlite3")),
                    Arc::new(InMemoryCredentialStore::new()),
                    client,
                    executor.clone(),
                    cache,
                ))
                .unwrap()
        } else {
            runtime
                .block_on(AccountService::open(
                    AccountDatabaseConfig::at(temp.path().join("accounts.sqlite3")),
                    Arc::new(InMemoryCredentialStore::new()),
                    client,
                    executor.clone(),
                ))
                .unwrap()
        };
        runtime
            .block_on(service.login(Pat::new("ghp_account-a".to_string())))
            .unwrap();
        Self {
            _temp: temp,
            runtime,
            service,
            executor,
            transport,
        }
    }

    fn mount<'a>(
        &self,
        locator: IssueLocator,
        cx: &'a mut TestAppContext,
    ) -> (Entity<IssueDetailView>, &'a mut VisualTestContext) {
        self.mount_with(self.service.repo_service(), locator, cx)
    }

    /// Mounts on a caller-held service so a test can arm test-only probes on the exact clone the
    /// view uses.
    fn mount_with<'a>(
        &self,
        repos: crate::data::RepoService,
        locator: IssueLocator,
        cx: &'a mut TestAppContext,
    ) -> (Entity<IssueDetailView>, &'a mut VisualTestContext) {
        cx.update(|cx| {
            ely_core::init_for_tests(cx);
            crate::app::theme::install(cx);
        });
        let executor = self.executor.clone();
        let (view, cx) = cx.add_window_view(|window, cx| {
            IssueDetailView::new(repos, executor, locator, PageAvatars::new(None), window, cx)
                .unwrap()
        });
        cx.simulate_resize(size(px(960.0), px(720.0)));
        (view, cx)
    }

    fn settle(&self, cx: &mut VisualTestContext) {
        for _ in 0..12 {
            std::thread::sleep(std::time::Duration::from_millis(10));
            cx.background_executor
                .advance_clock(std::time::Duration::from_millis(20));
            cx.run_until_parked();
        }
    }

    /// Runs frames until `done` observes the view's settled and painted state, within a bounded
    /// number of iterations. The cache read runs on a separate Tokio worker and its drain is
    /// scheduled by GPUI, so a fixed count of wall-clock sleeps is not a settle condition under
    /// load, and entity state alone can settle a frame before the selector is painted.
    fn settle_until(
        &self,
        view: &Entity<IssueDetailView>,
        cx: &mut VisualTestContext,
        mut done: impl FnMut(&mut VisualTestContext, &Entity<IssueDetailView>) -> bool,
    ) {
        for _ in 0..900 {
            std::thread::sleep(std::time::Duration::from_millis(2));
            cx.background_executor
                .advance_clock(std::time::Duration::from_millis(20));
            cx.run_until_parked();
            if done(cx, view) {
                return;
            }
        }
        panic!("the issue view did not reach its settled state");
    }
}

#[gpui::test]
fn renders_issue_body_and_paginates_comments_and_recovers_from_append_error(
    cx: &mut TestAppContext,
) {
    let harness = Harness::new(false);
    harness.transport.set(
        "/repos/acme/widgets/issues/42",
        vec![json_response(
            200,
            &json!({
                "id": 9001,
                "number": 42,
                "title": "Add read-only issue detail",
                "state": "open",
                "user": { "id": 7, "login": "octocat" },
                "body": "# Summary\n\nThis is **Markdown** content.",
                "comments": 2,
                "labels": [{ "name": "enhancement" }],
                "created_at": "2026-11-01T10:00:00Z",
                "updated_at": "2026-11-02T10:00:00Z"
            })
            .to_string(),
        )],
    );
    let mut first_page = vec![json!({
        "event": "commented",
        "id": 501,
        "user": { "id": 8, "login": "alice" },
        "body": "First comment body",
        "created_at": "2026-11-01T12:00:00Z",
        "updated_at": "2026-11-01T12:00:00Z",
        "author_association": "MEMBER"
    })];
    first_page.extend((510..522).map(
        |id| json!({"event":"labeled","id":id,"actor":{"login":"alice"},"label":{"name":"bug"}}),
    ));
    let first_timeline = "/repos/acme/widgets/issues/42/timeline?per_page=30&page=1";
    let release_first_timeline = harness.transport.hold_response(first_timeline);
    harness.transport.set(
        first_timeline,
        vec![response(
            200,
            &json!(first_page).to_string(),
            &[(
                "link",
                r#"<https://api.github.com/repos/acme/widgets/issues/42/timeline?per_page=30&page=2>; rel="next""#,
            )],
        )],
    );
    // Page 2 fails once with 503, then succeeds on retry.
    let page_two = "/repos/acme/widgets/issues/42/timeline?per_page=30&page=2";
    harness.transport.set(
        page_two,
        vec![
            json_response(503, "{}"),
            json_response(
                200,
                &json!([{
                    "event": "commented",
                    "id": 502,
                    "user": { "id": 9, "login": "bob" },
                    "body": "Second comment body",
                    "created_at": "2026-11-01T13:00:00Z",
                    "updated_at": "2026-11-01T13:00:00Z"
                }])
                .to_string(),
            ),
        ],
    );

    let locator = IssueLocator::new("acme", "widgets", 42).unwrap();
    let (view, cx) = harness.mount(locator, cx);
    cx.simulate_resize(size(px(960.0), px(240.0)));
    harness.settle_until(&view, cx, |cx, _| {
        cx.debug_bounds("issue-detail-viewport")
            .is_some_and(|viewport| viewport.size.height <= px(240.0))
    });
    // The wide mount can legitimately prefetch after the first page. Release it only after the
    // intended narrow viewport has painted, so the scrollbar drag is what reaches the tail.
    release_first_timeline.send(()).unwrap();
    harness.settle_until(&view, cx, |cx, _| {
        cx.debug_bounds("issue-comment-501").is_some()
    });

    assert!(cx.debug_bounds("issue-detail-title").is_some());
    assert!(cx.debug_bounds("issue-detail-body").is_some());
    assert_eq!(harness.transport.requests(page_two), 0);

    // Drag the shared scrollbar to the end to request the failing page.
    let viewport = cx.debug_bounds("issue-detail-viewport").unwrap();
    cx.simulate_mouse_move(viewport.center(), None, gpui::Modifiers::none());
    harness.settle_until(&view, cx, |cx, _| {
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        cx.debug_bounds("issue-detail-scrollbar-thumb")
            .zip(cx.debug_bounds("issue-detail-scrollbar"))
            .is_some_and(|(thumb, track)| thumb.bottom() <= track.bottom())
    });
    let thumb = cx.debug_bounds("issue-detail-scrollbar-thumb").unwrap();
    let track = cx.debug_bounds("issue-detail-scrollbar").unwrap();
    let start = thumb.center();
    let end = gpui::point(start.x, track.bottom() - px(0.25));
    let reach = view.read_with(cx, |view, _| view.scroll.max_offset().y);
    cx.simulate_mouse_move(start, None, gpui::Modifiers::none());
    cx.simulate_mouse_down(start, gpui::MouseButton::Left, gpui::Modifiers::none());
    for step in 1..=12 {
        cx.simulate_mouse_move(
            start + gpui::point(px(0.0), px(step as f32)),
            Some(gpui::MouseButton::Left),
            gpui::Modifiers::none(),
        );
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
    }
    cx.simulate_mouse_move(end, Some(gpui::MouseButton::Left), gpui::Modifiers::none());
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    cx.simulate_mouse_up(end, gpui::MouseButton::Left, gpui::Modifiers::none());
    assert_eq!(
        view.read_with(cx, |view, _| view.scroll.offset().y),
        -reach,
        "drag to the physical track end: thumb={thumb:?}, track={track:?}"
    );
    harness.settle_until(&view, cx, |cx, _| {
        cx.debug_bounds("issue-detail-comments-append-error")
            .is_some()
    });
    assert_eq!(harness.transport.requests(page_two), 1);

    assert!(
        cx.debug_bounds("issue-detail-body").is_some(),
        "comments append failure must never erase issue body"
    );
    assert!(
        cx.debug_bounds("issue-comment-501").is_some(),
        "comments append failure must preserve previously loaded comments"
    );
    assert!(
        cx.debug_bounds("issue-detail-comments-append-error")
            .is_some()
    );

    cx.update(|window, cx| {
        window.focus(&gpui::Focusable::focus_handle(view.read(cx), cx), cx);
    });
    cx.simulate_keystrokes("end end");
    harness.settle(cx);
    assert_eq!(harness.transport.requests(page_two), 1);

    // Retry at the end of the same viewport, retaining the loaded prefix.
    let retry = cx
        .debug_bounds("issue-detail-comments-append-retry")
        .unwrap();
    cx.simulate_click(retry.center(), gpui::Modifiers::none());
    harness.settle_until(&view, cx, |cx, _| {
        cx.debug_bounds("issue-comment-502").is_some()
    });

    assert!(cx.debug_bounds("issue-comment-501").is_some());
    assert!(cx.debug_bounds("issue-comment-502").is_some());
    assert!(
        cx.debug_bounds("issue-detail-comments-append-error")
            .is_none()
    );
    assert_eq!(harness.transport.requests(page_two), 2);
}

#[gpui::test]
fn distinguishes_empty_body_empty_comments_and_comments_error(cx: &mut TestAppContext) {
    let harness = Harness::new(false);
    harness.transport.set(
        "/repos/acme/widgets/issues/7",
        vec![json_response(
            200,
            &json!({
                "id": 9007,
                "number": 7,
                "title": "Empty issue",
                "state": "closed",
                "state_reason": "completed",
                "user": { "id": 7, "login": "octocat" },
                "body": null,
                "comments": 0,
                "labels": [],
                "created_at": "2026-11-01T10:00:00Z",
                "updated_at": "2026-11-01T11:00:00Z"
            })
            .to_string(),
        )],
    );
    // First page of comments fails once, then returns truly empty [].
    harness.transport.set(
        "/repos/acme/widgets/issues/7/timeline?per_page=30&page=1",
        vec![json_response(503, "{}"), json_response(200, "[]")],
    );

    let locator = IssueLocator::new("acme", "widgets", 7).unwrap();
    let (view, cx) = harness.mount(locator, cx);
    harness.settle(cx);

    assert!(cx.debug_bounds("issue-detail-empty-body").is_some());
    assert!(
        cx.debug_bounds("issue-detail-comments-retry").is_some(),
        "failed comments read must not appear as 'No comments yet.'"
    );
    assert!(cx.debug_bounds("issue-detail-empty-comments").is_none());

    // Retry comments page 1 -> now truly empty.
    view.update(cx, |view, cx| {
        assert!(view.request_comments(CommentsRequestMode::Replace, cx));
    });
    harness.settle(cx);

    assert!(cx.debug_bounds("issue-detail-empty-body").is_some());
    assert!(cx.debug_bounds("issue-detail-comments-retry").is_none());
    assert!(cx.debug_bounds("issue-detail-empty-comments").is_some());
}

#[gpui::test]
fn distinguishes_missing_not_an_issue_and_permission_errors(cx: &mut TestAppContext) {
    let cases = [
        (404, "{}", "issue-detail-error-missing"),
        (410, "{}", "issue-detail-error-missing"),
        (403, "{}", "issue-detail-error-permission"),
        (
            200,
            r#"{"id":1,"number":9,"title":"PR","state":"open","created_at":"2026-11-01T10:00:00Z","updated_at":"2026-11-01T10:00:00Z","pull_request":{"url":"https://api.github.com/repos/acme/widgets/pulls/9"}}"#,
            "issue-detail-error-not-an-issue",
        ),
    ];

    for (status, body, expected_selector) in cases {
        let harness = Harness::new(false);
        harness.transport.set(
            "/repos/acme/widgets/issues/9",
            vec![json_response(status, body)],
        );
        let locator = IssueLocator::new("acme", "widgets", 9).unwrap();
        let (_view, cx) = harness.mount(locator, cx);
        harness.settle(cx);
        assert!(
            cx.debug_bounds(expected_selector).is_some(),
            "status {status} should render {expected_selector}"
        );
    }
}

#[gpui::test]
fn cached_snapshot_survives_transient_error_but_clears_on_missing_or_account_switch(
    cx: &mut TestAppContext,
) {
    let harness = Harness::new(true);
    let locator = IssueLocator::new("acme", "widgets", 42).unwrap();
    harness.transport.set(
        "/repos/acme/widgets/issues/42",
        vec![
            json_response(
                200,
                &json!({
                    "id": 9042,
                    "number": 42,
                    "title": "Cached issue",
                    "state": "open",
                    "user": { "id": 7, "login": "octocat" },
                    "body": "Persisted body",
                    "comments": 0,
                    "labels": [],
                    "created_at": "2026-11-01T10:00:00Z",
                    "updated_at": "2026-11-01T10:00:00Z"
                })
                .to_string(),
            ),
            json_response(503, "{}"),
            json_response(404, "{}"),
        ],
    );
    harness.transport.set(
        "/repos/acme/widgets/issues/42/timeline?per_page=30&page=1",
        vec![json_response(200, "[]")],
    );

    // Seed cache via first live read.
    let session = harness
        .service
        .repo_service()
        .issue_detail_session()
        .unwrap();
    harness
        .runtime
        .block_on(session.refresh_issue(
            &locator,
            &IssueDetailLimits::default(),
            CancellationToken::default(),
        ))
        .result
        .unwrap();

    // Open view when online refresh fails with 503: cached body stays visible with Cached badge!
    let (view, cx) = harness.mount(locator.clone(), cx);
    // Wait on the observable settlement instead of a fixed sleep: the seed above is already in the
    // cache, and the view settles when the cached snapshot is showing, the historical issue is
    // marked Cached and the 503 has finished rather than the read still being in flight.
    harness.settle_until(&view, cx, |cx, view| {
        let settled = view.read_with(cx, |view, _| {
            view.controller
                .issue
                .as_ref()
                .is_some_and(|issue| issue.title == "Cached issue")
                && matches!(view.controller.issue_origin, IssueOrigin::Cached { .. })
                && view.controller.issue_error.is_some()
                && !view.controller.issue_busy
        });
        settled
            && cx.debug_bounds("issue-detail-body").is_some()
            && cx.debug_bounds("issue-detail-cached-badge").is_some()
    });
    assert!(
        cx.debug_bounds("issue-detail-body").is_some(),
        "transient 503 must retain cached issue body"
    );
    assert!(cx.debug_bounds("issue-detail-cached-badge").is_some());

    // Next refresh returns 404: stale cached body MUST be cleared and missing error shown.
    view.update(cx, |view, cx| {
        assert!(view.refresh(cx));
    });
    harness.settle_until(&view, cx, |cx, view| {
        let settled = view.read_with(cx, |view, _| {
            view.controller.issue.is_none()
                && view.controller.issue_error.is_some()
                && !view.controller.issue_busy
        });
        settled
            && cx.debug_bounds("issue-detail-body").is_none()
            && cx.debug_bounds("issue-detail-error-missing").is_some()
    });
    assert!(cx.debug_bounds("issue-detail-body").is_none());
    assert!(cx.debug_bounds("issue-detail-error-missing").is_some());

    // Switch account: view immediately renders Account changed.
    harness
        .runtime
        .block_on(harness.service.login(Pat::new("ghp_account-b".to_string())))
        .unwrap();
    view.update(cx, |_, cx| cx.notify());
    cx.run_until_parked();
    assert!(cx.debug_bounds("issue-detail-account-changed").is_some());
}

#[gpui::test]
fn attached_image_provider_receives_requests_from_issue_body_and_comments(cx: &mut TestAppContext) {
    struct RecordingProvider {
        requested: Mutex<Vec<String>>,
    }
    impl crate::ui::reader::ImageProvider for RecordingProvider {
        fn start(
            &self,
            request: crate::ui::reader::ImageRequest,
            _sink: crate::ui::reader::ImageSink,
        ) {
            if let crate::ui::reader::ImageTarget::External { url } = request.target {
                self.requested.lock().unwrap().push(url);
            }
        }
        fn cancel(&self, _scope: crate::ui::reader::ImageScope) {}
    }

    let harness = Harness::new(false);
    harness.transport.set(
        "/repos/acme/widgets/issues/77",
        vec![json_response(
            200,
            &json!({
                "id": 9077,
                "number": 77,
                "title": "Issue with screenshots",
                "state": "open",
                "user": { "id": 7, "login": "octocat" },
                "body": "Body screenshot:\n\n![body](https://example.com/body.png)",
                "comments": 1,
                "labels": [],
                "created_at": "2026-11-01T10:00:00Z",
                "updated_at": "2026-11-01T11:00:00Z"
            })
            .to_string(),
        )],
    );
    harness.transport.set(
        "/repos/acme/widgets/issues/77/timeline?per_page=30&page=1",
        vec![json_response(
            200,
            &json!([{
                "event": "commented",
                "id": 7701,
                "user": { "id": 8, "login": "alice" },
                "body": "Comment screenshot:\n\n![comment](https://example.com/comment.png)",
                "created_at": "2026-11-01T12:00:00Z",
                "updated_at": "2026-11-01T12:00:00Z"
            }])
            .to_string(),
        )],
    );

    let provider = Arc::new(RecordingProvider {
        requested: Mutex::new(Vec::new()),
    });
    let locator = IssueLocator::new("acme", "widgets", 77).unwrap();
    let (view, cx) = harness.mount(locator, cx);
    let provider_trait: Arc<dyn crate::ui::reader::ImageProvider> = provider.clone();
    view.update(cx, |view, cx| {
        view.set_image_provider(Some(provider_trait), cx);
    });
    harness.settle(cx);

    let urls = provider.requested.lock().unwrap().clone();
    assert!(
        urls.iter().any(|u| u == "https://example.com/body.png"),
        "issue body reader must request images through the attached provider: {urls:?}"
    );
    assert!(
        urls.iter().any(|u| u == "https://example.com/comment.png"),
        "comment reader must request images through the attached provider: {urls:?}"
    );
    assert!(!view.read_with(cx, |view, _| view.is_refreshing()));
}

#[gpui::test]
fn relative_markdown_link_in_issue_body_resolves_to_github_head_url(cx: &mut TestAppContext) {
    let harness = Harness::new(false);
    harness.transport.set(
        "/repos/acme/widgets/issues/78",
        vec![json_response(
            200,
            &json!({
                "id": 9078,
                "number": 78,
                "title": "Issue with relative link",
                "state": "open",
                "user": { "id": 7, "login": "octocat" },
                "body": "See [details](docs/details.md#sec).",
                "comments": 0,
                "labels": [],
                "created_at": "2026-11-01T10:00:00Z",
                "updated_at": "2026-11-01T11:00:00Z"
            })
            .to_string(),
        )],
    );
    harness.transport.set(
        "/repos/acme/widgets/issues/78/timeline?per_page=30&page=1",
        vec![json_response(200, "[]")],
    );

    let locator = IssueLocator::new("acme", "widgets", 78).unwrap();
    let (view, cx) = harness.mount(locator, cx);
    let emitted = Arc::new(Mutex::new(Vec::<String>::new()));
    let emitted_sink = emitted.clone();
    view.update(cx, |view, _| {
        view.on_action(Rc::new(move |action, _, _| {
            if let IssueDetailAction::External(url) = action {
                emitted_sink.lock().unwrap().push(url);
            }
        }));
    });
    harness.settle(cx);

    let body_reader = view
        .read_with(cx, |view, _| {
            view.body_reader.as_ref().map(|r| r.view.clone())
        })
        .expect("body reader");
    cx.update_window_entity(&body_reader, |reader, window, cx| {
        reader.handle_link("docs/details.md#sec", window, cx);
    });
    cx.run_until_parked();

    assert_eq!(
        emitted.lock().unwrap().as_slice(),
        &["https://github.com/acme/widgets/blob/HEAD/docs/details.md#sec"]
    );
}

#[gpui::test]
fn cached_comments_page_one_does_not_enable_live_append_before_revalidation(
    cx: &mut TestAppContext,
) {
    let harness = Harness::new(true);
    let locator = IssueLocator::new("acme", "widgets", 88).unwrap();
    harness.transport.set(
        "/repos/acme/widgets/issues/88",
        vec![json_response(
            200,
            &json!({
                "id": 9088,
                "number": 88,
                "title": "Cached comments issue",
                "state": "open",
                "user": { "id": 7, "login": "octocat" },
                "body": "Body text",
                "comments": 2,
                "labels": [],
                "created_at": "2026-11-01T10:00:00Z",
                "updated_at": "2026-11-01T11:00:00Z"
            })
            .to_string(),
        )],
    );
    // First call seeds cache with a next-page Link header; second call fails with 503.
    harness.transport.set(
        "/repos/acme/widgets/issues/88/timeline?per_page=30&page=1",
        vec![
            response(
                200,
                &json!([{
                    "event": "commented",
                    "id": 8801,
                    "user": { "id": 8, "login": "alice" },
                    "body": "Cached page 1 comment",
                    "created_at": "2026-11-01T12:00:00Z",
                    "updated_at": "2026-11-01T12:00:00Z"
                }])
                .to_string(),
                &[(
                    "link",
                    r#"<https://api.github.com/repos/acme/widgets/issues/88/timeline?per_page=30&page=2>; rel="next""#,
                )],
            ),
            json_response(503, "{}"),
        ],
    );

    // Seed cache for page 1 (which has next=page 2).
    let session = harness
        .service
        .repo_service()
        .issue_detail_session()
        .unwrap();
    let limits = IssueDetailLimits::default();
    let live = harness
        .runtime
        .block_on(session.refresh_issue(&locator, &limits, CancellationToken::default()))
        .result
        .unwrap();
    let seeded = harness
        .runtime
        .block_on(session.refresh_comments(
            &locator,
            live.scope.as_ref(),
            None,
            None,
            &limits,
            CancellationToken::default(),
            true,
        ))
        .result
        .unwrap();
    assert!(seeded.page.value.next.is_some());

    // Open when online page-one revalidation fails and scroll the cached prefix to its end.
    let (view, cx) = harness.mount(locator, cx);
    harness.settle_until(&view, cx, |cx, _| {
        cx.debug_bounds("issue-detail-comments-cached").is_some()
    });
    cx.update(|window, cx| {
        window.focus(&gpui::Focusable::focus_handle(view.read(cx), cx), cx);
    });
    cx.simulate_keystrokes("end");
    harness.settle(cx);
    assert!(cx.debug_bounds("issue-comment-8801").is_some());
    assert_eq!(
        harness
            .transport
            .requests("/repos/acme/widgets/issues/88/timeline?per_page=30&page=2"),
        0
    );
}

fn all_seven_planning_statuses_json() -> serde_json::Value {
    json!([
        { "id": "IS_kgAC", "name": "Backlog", "category": { "key": "backlog" } },
        { "id": "IS_kgAD", "name": "Todo", "category": { "key": "planned" } },
        { "id": "IS_kgAE", "name": "In progress", "category": { "key": "started" } },
        { "id": "IS_kgAI", "name": "In review", "category": { "key": "started" } },
        { "id": "IS_kgAF", "name": "Done", "category": { "key": "completed" } },
        { "id": "IS_kgAG", "name": "Not planned", "category": { "key": "not_planned" } },
        { "id": "IS_kgAH", "name": "Duplicate", "category": { "key": "duplicate" } }
    ])
}

fn status_metadata_response(
    number: u64,
    status: serde_json::Value,
    can_set: bool,
    can_close: bool,
    can_reopen: bool,
) -> HttpResponse {
    json_response(
        200,
        &json!({
            "data": {
                "repository": {
                    "planningStatuses": { "nodes": all_seven_planning_statuses_json() },
                    "issue": {
                        "id": format!("I_issue_{number}"),
                        "number": number,
                        "viewerCanSetStatus": can_set,
                        "viewerCanClose": can_close,
                        "viewerCanReopen": can_reopen,
                        "status": status,
                        "duplicateOf": null
                    }
                }
            }
        })
        .to_string(),
    )
}

#[gpui::test]
fn issue_detail_status_picker_reads_mutates_and_invalidates_caches(cx: &mut TestAppContext) {
    use crate::domain::issue_detail::{IssueState, PlanningStatusKind};

    let harness = Harness::new(true);
    let locator = IssueLocator::new("acme", "widgets", 42).unwrap();
    harness.transport.set(
        "/repos/acme/widgets/issues/42",
        vec![json_response(
            200,
            &json!({
                "id": 9001,
                "number": 42,
                "title": "Planning status issue",
                "state": "open",
                "state_reason": null,
                "status": { "id": 3, "name": "Todo", "category": "planned" },
                "user": { "id": 10, "login": "octocat", "avatar_url": null },
                "body": "Body",
                "comments": 0,
                "labels": [],
                "created_at": "2026-11-01T10:00:00Z",
                "updated_at": "2026-11-01T12:00:00Z",
                "closed_at": null,
                "html_url": "https://github.com/acme/widgets/issues/42"
            })
            .to_string(),
        )],
    );
    harness.transport.set(
        "/repos/acme/widgets/issues/42/timeline?per_page=30&page=1",
        vec![json_response(200, "[]")],
    );
    harness.transport.set_graphql(
        "IssueStatusMetadata",
        vec![status_metadata_response(
            42,
            json!({ "id": "IS_kgAD", "name": "Todo", "category": { "key": "planned" } }),
            true,
            true,
            true,
        )],
    );
    harness.transport.set_graphql(
        "SetIssueStatus",
        vec![json_response(
            200,
            &json!({
                "data": {
                    "setIssueStatus": {
                        "issue": {
                            "id": "I_issue_42",
                            "number": 42,
                            "state": "OPEN",
                            "stateReason": null,
                            "updatedAt": "2026-11-01T13:00:00Z",
                            "closedAt": null,
                            "viewerCanSetStatus": true,
                            "viewerCanClose": true,
                            "viewerCanReopen": true,
                            "status": { "id": "IS_kgAE", "name": "In progress", "category": { "key": "started" } },
                            "duplicateOf": null
                        }
                    }
                }
            })
            .to_string(),
        )],
    );

    let (view, cx) = harness.mount(locator.clone(), cx);
    let repo_clicks = Rc::new(std::cell::Cell::new(0));
    view.update(cx, |view, _| {
        let repo_clicks = repo_clicks.clone();
        view.on_action(Rc::new(move |action, _, _| {
            if matches!(action, IssueDetailAction::Repository { .. }) {
                repo_clicks.set(repo_clicks.get() + 1);
            }
        }));
    });
    harness.settle_until(&view, cx, |cx, view| {
        view.read_with(cx, |view, _| {
            view.controller
                .status_capabilities
                .as_ref()
                .is_some_and(|caps| caps.can_edit())
        }) && cx.debug_bounds("issue-detail-state").is_some()
    });

    // Seed an open repository-issues cache entry so we can verify invalidation on status write.
    let repo_keys = crate::data::page_cache::repository_issues::repository_issues_first_page_keys(
        10,
        "acme",
        "widgets",
        "account-a",
        &crate::github::GitHubConfig::default(),
    );
    let repos = harness.service.repo_service();
    let session = repos.issue_detail_session().unwrap();
    let cache = repos.cache(session.context()).unwrap();
    let ticket = cache
        .store()
        .begin_write(cache.scope(), &repo_keys[0])
        .unwrap();
    cache
        .store()
        .put(
            ticket,
            b"stale-repo-issues",
            crate::domain::cache::CacheMetadata {
                representation_version: 1,
                fetched_at_ms: 1,
                verified_at_ms: 1,
                completeness: crate::domain::cache::CacheCompleteness::Complete,
                etag: None,
                last_modified: None,
                cache_control: None,
            },
        )
        .unwrap();

    // Trigger opens the menu with all 7 GitHub statuses.
    let trigger = cx
        .debug_bounds("issue-detail-state")
        .expect("status trigger");
    cx.simulate_click(trigger.center(), gpui::Modifiers::none());
    cx.run_until_parked();
    let panel = cx.debug_bounds("issue-detail-status-menu").unwrap();
    let gap = cx.update(|window, _| window.rem_size() * 0.25);
    assert!(
        (panel.top() - trigger.bottom() - gap).abs() <= px(1.),
        "{panel:?} must open below {trigger:?} by {gap:?}"
    );
    assert!((panel.left() - trigger.left()).abs() <= px(1.));
    for selector in [
        "issue-detail-status-option-backlog",
        "issue-detail-status-option-todo",
        "issue-detail-status-option-in-progress",
        "issue-detail-status-option-in-review",
        "issue-detail-status-option-done",
        "issue-detail-status-option-not-planned",
        "issue-detail-status-option-duplicate",
    ] {
        assert!(
            cx.debug_bounds(selector).is_some(),
            "missing status option {selector}"
        );
    }

    let click = |cx: &mut VisualTestContext, position| {
        cx.simulate_click(position, gpui::Modifiers::none());
        cx.run_until_parked();
    };
    click(cx, panel.origin + gpui::point(px(2.), px(2.)));
    assert!(cx.debug_bounds("issue-detail-status-menu").is_some());
    click(cx, gpui::point(px(900.), px(300.)));
    assert!(cx.debug_bounds("issue-detail-status-menu").is_none());

    click(cx, trigger.center());
    let repo_link = cx.debug_bounds("issue-detail-repo-link").unwrap();
    click(cx, repo_link.center());
    assert_eq!(
        repo_clicks.get(),
        1,
        "the outside link also receives its click"
    );
    assert!(cx.debug_bounds("issue-detail-status-menu").is_none());

    click(cx, trigger.center());
    click(cx, trigger.center());
    assert!(cx.debug_bounds("issue-detail-status-menu").is_none());
    cx.simulate_keystrokes("space");
    cx.run_until_parked();
    assert!(cx.debug_bounds("issue-detail-status-menu").is_some());

    let edge_size = size(px(244.), px(265.));
    cx.simulate_resize(edge_size);
    cx.run_until_parked();
    let panel = cx.debug_bounds("issue-detail-status-menu").unwrap();
    assert!(
        panel.left() >= px(7.) && panel.right() <= edge_size.width - px(7.),
        "{panel:?}"
    );
    assert!(
        panel.top() >= px(7.) && panel.bottom() <= edge_size.height - px(7.),
        "{panel:?}"
    );
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(cx.debug_bounds("issue-detail-status-menu").is_none());
    cx.update(|window, cx| assert!(view.read(cx).status_trigger_focus.is_focused(window)));
    cx.simulate_resize(size(px(960.), px(720.)));
    cx.run_until_parked();

    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let todo = cx.debug_bounds("issue-detail-status-option-todo").unwrap();
    click(cx, todo.center());
    assert!(cx.debug_bounds("issue-detail-status-menu").is_none());
    assert!(!harness.transport.graphql_requests().iter().any(|body| {
        body["query"]
            .as_str()
            .is_some_and(|q| q.contains("SetIssueStatus"))
    }));
    click(cx, trigger.center());

    // Choose "In progress" and verify server-confirmed update + cache invalidation.
    let in_progress = cx
        .debug_bounds("issue-detail-status-option-in-progress")
        .expect("in-progress option");
    cx.simulate_click(in_progress.center(), gpui::Modifiers::none());
    harness.settle_until(&view, cx, |cx, view| {
        view.read_with(cx, |view, _| {
            !view.controller.status_mutation_busy && !view.status_menu_open
        })
    });

    view.read_with(cx, |view, _| {
        let issue = view.controller.issue.as_ref().expect("issue");
        assert_eq!(issue.state, IssueState::Open);
        assert_eq!(
            issue.status.as_ref().map(|s| s.kind()),
            Some(PlanningStatusKind::InProgress)
        );
        assert!(view.controller.status_mutation_error.is_none());
    });
    assert!(cx.debug_bounds("issue-detail-status-menu").is_none());

    // Confirm the GraphQL mutation sent the exact issueId + statusId.
    let mut_req = harness
        .transport
        .graphql_requests()
        .into_iter()
        .find(|body| {
            body["query"]
                .as_str()
                .is_some_and(|q| q.contains("SetIssueStatus"))
        })
        .expect("SetIssueStatus request");
    assert_eq!(mut_req["variables"]["input"]["issueId"], "I_issue_42");
    assert_eq!(mut_req["variables"]["input"]["statusId"], "IS_kgAE");
    assert!(mut_req["variables"]["input"]["duplicateIssueId"].is_null());

    // Both the issue reading cache and the repository issues cache must be invalidated.
    let cached_issue = harness.runtime.block_on(session.cached(
        &locator,
        &IssueDetailLimits::default(),
        &CancellationToken::default(),
    ));
    assert!(
        cached_issue.is_none(),
        "issue detail cache must be invalidated after confirmed status write"
    );
    assert!(
        matches!(
            cache.store().read(cache.scope(), &repo_keys[0]).unwrap(),
            crate::storage::cache::CacheRead::Miss(_)
        ),
        "repository issues cache must be invalidated after confirmed status write"
    );
}

#[gpui::test]
fn issue_detail_duplicate_validates_target_resolves_id_and_renders_link(cx: &mut TestAppContext) {
    use crate::domain::issue_detail::{IssueState, IssueStateReason, PlanningStatusKind};

    let harness = Harness::new(false);
    let locator = IssueLocator::new("acme", "widgets", 42).unwrap();
    harness.transport.set(
        "/repos/acme/widgets/issues/42",
        vec![json_response(
            200,
            &json!({
                "id": 9001,
                "number": 42,
                "title": "Old no-status issue",
                "state": "open",
                "state_reason": null,
                "user": { "id": 10, "login": "octocat", "avatar_url": null },
                "body": "Scrollable issue description.\n\n".repeat(32),
                "comments": 0,
                "labels": [],
                "created_at": "2024-01-01T10:00:00Z",
                "updated_at": "2024-01-01T12:00:00Z",
                "closed_at": null,
                "html_url": "https://github.com/acme/widgets/issues/42"
            })
            .to_string(),
        )],
    );
    harness.transport.set(
        "/repos/acme/widgets/issues/42/timeline?per_page=30&page=1",
        vec![json_response(200, "[]")],
    );
    harness.transport.set_graphql(
        "IssueStatusMetadata",
        vec![status_metadata_response(
            42,
            serde_json::Value::Null,
            true,
            true,
            true,
        )],
    );
    harness.transport.set_graphql(
        "ResolveDuplicateIssue",
        vec![json_response(
            200,
            &json!({
                "data": {
                    "repository": {
                        "issue": {
                            "id": "I_target_12",
                            "number": 12,
                            "title": "Canonical issue",
                            "repository": { "owner": { "login": "acme" }, "name": "widgets" }
                        }
                    }
                }
            })
            .to_string(),
        )],
    );
    harness.transport.set_graphql(
        "SetIssueStatus",
        vec![json_response(
            200,
            &json!({
                "data": {
                    "setIssueStatus": {
                        "issue": {
                            "id": "I_issue_42",
                            "number": 42,
                            "state": "CLOSED",
                            "stateReason": "DUPLICATE",
                            "updatedAt": "2026-11-01T14:00:00Z",
                            "closedAt": "2026-11-01T14:00:00Z",
                            "viewerCanSetStatus": true,
                            "viewerCanClose": true,
                            "viewerCanReopen": true,
                            "status": { "id": "IS_kgAH", "name": "Duplicate", "category": { "key": "duplicate" } },
                            "duplicateOf": {
                                "number": 12,
                                "title": "Canonical issue",
                                "repository": { "owner": { "login": "acme" }, "name": "widgets" }
                            }
                        }
                    }
                }
            })
            .to_string(),
        )],
    );

    let (view, cx) = harness.mount(locator, cx);
    harness.settle(cx);

    // Old no-status issue starts with status = None and can still open the picker when permitted.
    view.read_with(cx, |view, _| {
        assert_eq!(view.controller.issue.as_ref().unwrap().status, None);
    });
    let trigger = cx
        .debug_bounds("issue-detail-state")
        .expect("status trigger");
    let click = |cx: &mut VisualTestContext, position| {
        cx.simulate_click(position, gpui::Modifiers::none());
        cx.run_until_parked();
    };
    click(cx, trigger.center());
    let dup = cx
        .debug_bounds("issue-detail-status-option-duplicate")
        .expect("duplicate option");
    cx.simulate_keystrokes("end");
    harness.settle(cx);
    let viewport = cx.debug_bounds("issue-detail-viewport").unwrap();
    let scrolled_trigger = cx.debug_bounds("issue-detail-state").unwrap();
    assert!(scrolled_trigger.bottom() < viewport.top());
    assert!(cx.debug_bounds("issue-detail-status-menu").is_none());
    cx.simulate_keystrokes("home");
    harness.settle(cx);
    assert!(cx.debug_bounds("issue-detail-status-menu").is_none());

    click(cx, trigger.center());
    click(cx, dup.center());
    assert!(cx.debug_bounds("issue-detail-duplicate-form").is_some());

    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(cx.debug_bounds("issue-detail-status-menu").is_none());
    cx.update(|window, cx| assert!(view.read(cx).status_trigger_focus.is_focused(window)));
    click(cx, trigger.center());
    click(cx, dup.center());

    // Home and End move the caret in the duplicate target while a scroll range exists.
    let input = view.read_with(cx, |view, _| {
        assert!(view.scroll.max_offset().y > px(0.0));
        view.duplicate_prompt.as_ref().unwrap().input.clone()
    });
    input.update(cx, |field, cx| field.set_text("#4", cx));
    cx.update(|window, cx| assert!(input.read(cx).focus_handle(cx).is_focused(window)));
    let offset = view.read_with(cx, |view, _| view.scroll.offset());
    cx.simulate_keystrokes("home end");
    cx.simulate_input("2");
    assert_eq!(
        input.read_with(cx, |field, _| field.text().to_string()),
        "#42"
    );
    assert_eq!(view.read_with(cx, |view, _| view.scroll.offset()), offset);

    // Self-duplicate must be rejected locally without sending any mutation.
    cx.run_until_parked();
    let submit = cx
        .debug_bounds("issue-detail-duplicate-submit")
        .expect("duplicate submit button");
    cx.simulate_click(submit.center(), gpui::Modifiers::none());
    cx.run_until_parked();
    assert!(cx.debug_bounds("issue-detail-duplicate-error").is_some());
    assert!(!harness.transport.graphql_requests().iter().any(|body| {
        body["query"]
            .as_str()
            .is_some_and(|q| q.contains("SetIssueStatus"))
    }));

    // Valid target "#12" resolves target ID and executes SetIssueStatus with duplicateIssueId.
    input.update(cx, |field, cx| field.set_text("#12", cx));
    cx.update(|window, cx| window.focus(&input.read(cx).focus_handle(cx), cx));
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");
    harness.settle(cx);
    cx.update(|window, cx| assert!(view.read(cx).status_trigger_focus.is_focused(window)));

    view.read_with(cx, |view, _| {
        let issue = view.controller.issue.as_ref().unwrap();
        assert_eq!(issue.state, IssueState::Closed);
        assert_eq!(issue.state_reason, Some(IssueStateReason::Duplicate));
        assert_eq!(
            issue.status.as_ref().map(|s| s.kind()),
            Some(PlanningStatusKind::Duplicate)
        );
        assert_eq!(issue.duplicate_of.as_ref().map(|d| d.number), Some(12));
    });
    assert!(cx.debug_bounds("issue-detail-duplicate-of").is_some());

    let mut_req = harness
        .transport
        .graphql_requests()
        .into_iter()
        .find(|body| {
            body["query"]
                .as_str()
                .is_some_and(|q| q.contains("SetIssueStatus"))
        })
        .expect("SetIssueStatus request");
    assert_eq!(mut_req["variables"]["input"]["statusId"], "IS_kgAH");
    assert_eq!(
        mut_req["variables"]["input"]["duplicateIssueId"],
        "I_target_12"
    );
}

#[gpui::test]
fn issue_detail_status_failure_never_fakes_success_and_readonly_viewer_cannot_edit(
    cx: &mut TestAppContext,
) {
    use crate::domain::issue_detail::PlanningStatusKind;

    let harness = Harness::new(false);
    let locator = IssueLocator::new("acme", "widgets", 42).unwrap();
    harness.transport.set(
        "/repos/acme/widgets/issues/42",
        vec![json_response(
            200,
            &json!({
                "id": 9001,
                "number": 42,
                "title": "Permission test",
                "state": "open",
                "state_reason": null,
                "status": { "id": 3, "name": "Todo", "category": "planned" },
                "user": { "id": 10, "login": "octocat", "avatar_url": null },
                "body": "Body",
                "comments": 0,
                "labels": [],
                "created_at": "2026-11-01T10:00:00Z",
                "updated_at": "2026-11-01T12:00:00Z",
                "closed_at": null,
                "html_url": "https://github.com/acme/widgets/issues/42"
            })
            .to_string(),
        )],
    );
    harness.transport.set(
        "/repos/acme/widgets/issues/42/timeline?per_page=30&page=1",
        vec![json_response(200, "[]")],
    );
    // Start with read-only viewer (viewerCanSetStatus: false).
    harness.transport.set_graphql(
        "IssueStatusMetadata",
        vec![status_metadata_response(
            42,
            json!({ "id": "IS_kgAD", "name": "Todo", "category": { "key": "planned" } }),
            false,
            false,
            false,
        )],
    );

    let (view, cx) = harness.mount(locator.clone(), cx);
    harness.settle(cx);

    let chip = cx
        .debug_bounds("issue-detail-state")
        .expect("read-only chip");
    cx.simulate_click(chip.center(), gpui::Modifiers::none());
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("issue-detail-status-menu").is_none(),
        "read-only viewer must never open the status picker"
    );

    // Now test a 403 mutation failure: previous status must stay intact and capabilities cleared.
    harness.transport.set_graphql(
        "IssueStatusMetadata",
        vec![status_metadata_response(
            42,
            json!({ "id": "IS_kgAD", "name": "Todo", "category": { "key": "planned" } }),
            true,
            true,
            true,
        )],
    );
    harness.transport.set_graphql(
        "SetIssueStatus",
        vec![json_response(
            200,
            &json!({
                "data": { "setIssueStatus": null },
                "errors": [{ "type": "FORBIDDEN", "path": ["setIssueStatus"], "message": "Forbidden" }]
            })
            .to_string(),
        )],
    );
    view.update(cx, |view, cx| {
        view.request_status_metadata(cx);
    });
    harness.settle(cx);

    let trigger = cx
        .debug_bounds("issue-detail-state")
        .expect("writable trigger");
    cx.simulate_click(trigger.center(), gpui::Modifiers::none());
    cx.run_until_parked();
    let done = cx
        .debug_bounds("issue-detail-status-option-done")
        .expect("done option");
    cx.simulate_click(done.center(), gpui::Modifiers::none());
    harness.settle(cx);

    view.read_with(cx, |view, _| {
        let issue = view.controller.issue.as_ref().unwrap();
        assert_eq!(
            issue.status.as_ref().map(|s| s.kind()),
            Some(PlanningStatusKind::Todo),
            "failed mutation must not fake success"
        );
        assert!(view.controller.status_mutation_error.is_some());
        assert!(
            view.controller.status_capabilities.is_none(),
            "403 mutation failure must revoke write capabilities"
        );
    });
    assert!(cx.debug_bounds("issue-detail-status-error").is_some());
}

#[gpui::test]
fn issue_detail_status_write_rejects_stale_prewrite_metadata_and_account_switch(
    cx: &mut TestAppContext,
) {
    use crate::domain::issue_detail::{
        IssueStatusMetadata, IssueStatusUpdate, PlanningStatus, PlanningStatusCategory,
        PlanningStatusKind,
    };

    let harness = Harness::new(false);
    let locator = IssueLocator::new("acme", "widgets", 42).unwrap();
    harness.transport.set(
        "/repos/acme/widgets/issues/42",
        vec![json_response(
            200,
            &json!({
                "id": 9001,
                "number": 42,
                "title": "Generation guard test",
                "state": "open",
                "state_reason": null,
                "status": { "id": 3, "name": "Todo", "category": "planned" },
                "user": { "id": 10, "login": "octocat", "avatar_url": null },
                "body": "Body",
                "comments": 0,
                "labels": [],
                "created_at": "2026-11-01T10:00:00Z",
                "updated_at": "2026-11-01T12:00:00Z",
                "closed_at": null,
                "html_url": "https://github.com/acme/widgets/issues/42"
            })
            .to_string(),
        )],
    );
    harness.transport.set(
        "/repos/acme/widgets/issues/42/timeline?per_page=30&page=1",
        vec![json_response(200, "[]")],
    );
    harness.transport.set_graphql(
        "IssueStatusMetadata",
        vec![status_metadata_response(
            42,
            json!({ "id": "IS_kgAD", "name": "Todo", "category": { "key": "planned" } }),
            true,
            true,
            true,
        )],
    );

    let (view, cx) = harness.mount(locator, cx);
    harness.settle(cx);

    let in_review = PlanningStatus {
        id: Some("IS_kgAI".into()),
        rest_id: Some(8),
        name: "In review".into(),
        category: PlanningStatusCategory::Started,
    };
    let stale_todo = PlanningStatus {
        id: Some("IS_kgAD".into()),
        rest_id: Some(3),
        name: "Todo".into(),
        category: PlanningStatusCategory::Planned,
    };

    // Start a metadata read before a write, then start + finish the write, then deliver the
    // older metadata read: write-intent generation must discard the stale read (L019).
    view.update(cx, |view, _| {
        let stale_meta_req = view.controller.begin_status_metadata().unwrap();
        let write_req = view
            .controller
            .begin_status_mutation(&in_review, None)
            .unwrap();
        assert!(view.controller.status_mutation_busy);
        // While pending, the previous confirmed status ("Todo") stays visible.
        assert_eq!(
            view.controller
                .issue
                .as_ref()
                .unwrap()
                .status
                .as_ref()
                .map(|s| s.kind()),
            Some(PlanningStatusKind::Todo)
        );
        let (changed, succeeded) = view.controller.finish_status_mutation(
            &write_req,
            Ok(IssueStatusUpdate {
                state: crate::domain::issue_detail::IssueState::Open,
                state_reason: None,
                status: Some(in_review.clone()),
                duplicate_of: None,
                updated_at: Some("2026-11-01T15:00:00Z".into()),
                closed_at: None,
                viewer_can_set_status: Some(true),
                viewer_can_close: Some(true),
                viewer_can_reopen: Some(true),
            }),
        );
        assert!(changed && succeeded);
        assert!(
            !view.controller.finish_status_metadata(
                &stale_meta_req,
                Ok(IssueStatusMetadata {
                    status: Some(stale_todo.clone()),
                    duplicate_of: None,
                    capabilities: view.controller.status_capabilities.clone().unwrap(),
                }),
            ),
            "stale pre-write metadata must be rejected after a confirmed write"
        );
        assert_eq!(
            view.controller
                .issue
                .as_ref()
                .unwrap()
                .status
                .as_ref()
                .map(|s| s.kind()),
            Some(PlanningStatusKind::InReview)
        );

        // Now start another write and switch accounts before it returns: reply must be discarded.
        let account_write_req = view
            .controller
            .begin_status_mutation(&stale_todo, None)
            .unwrap();
        harness
            .runtime
            .block_on(harness.service.login(Pat::from_str("pat-account-b")))
            .unwrap();
        let (changed, succeeded) = view.controller.finish_status_mutation(
            &account_write_req,
            Ok(IssueStatusUpdate {
                state: crate::domain::issue_detail::IssueState::Open,
                state_reason: None,
                status: Some(stale_todo),
                duplicate_of: None,
                updated_at: None,
                closed_at: None,
                viewer_can_set_status: Some(true),
                viewer_can_close: Some(true),
                viewer_can_reopen: Some(true),
            }),
        );
        assert!(
            !changed && !succeeded,
            "stale account must discard mutation reply"
        );
    });
}

#[gpui::test]
fn issue_detail_status_write_clears_inflight_issue_and_timeline_and_tab_resume_restarts_metadata(
    cx: &mut TestAppContext,
) {
    use crate::domain::issue_detail::{
        IssueStatusUpdate, PlanningStatus, PlanningStatusCategory, PlanningStatusKind,
    };

    let harness = Harness::new(false);
    let locator = IssueLocator::new("acme", "widgets", 42).unwrap();
    harness.transport.set(
        "/repos/acme/widgets/issues/42",
        vec![json_response(
            200,
            &json!({
                "id": 9001,
                "number": 42,
                "title": "Concurrency regression test",
                "state": "open",
                "state_reason": null,
                "status": { "id": 3, "name": "Todo", "category": "planned" },
                "user": { "id": 10, "login": "octocat", "avatar_url": null },
                "body": "Body",
                "comments": 0,
                "labels": [],
                "created_at": "2026-11-01T10:00:00Z",
                "updated_at": "2026-11-01T12:00:00Z",
                "closed_at": null,
                "html_url": "https://github.com/acme/widgets/issues/42"
            })
            .to_string(),
        )],
    );
    harness.transport.set(
        "/repos/acme/widgets/issues/42/timeline?per_page=30&page=1",
        vec![json_response(200, "[]")],
    );
    harness.transport.set_graphql(
        "IssueStatusMetadata",
        vec![status_metadata_response(
            42,
            json!({ "id": "IS_kgAD", "name": "Todo", "category": { "key": "planned" } }),
            true,
            true,
            true,
        )],
    );

    let (view, cx) = harness.mount(locator, cx);
    harness.settle(cx);

    let in_progress = PlanningStatus {
        id: Some("IS_kgAE".into()),
        rest_id: Some(4),
        name: "In progress".into(),
        category: PlanningStatusCategory::Started,
    };

    // 1) In-flight IssueRequest and CommentsRequestMode::Replace are canceled and cleared when
    //    starting/completing a status mutation so neither `issue_busy` nor `comments_busy` blocks
    //    the post-write timeline refresh.
    view.update(cx, |view, _| {
        let stale_issue_req = view.controller.begin_issue().unwrap();
        assert!(view.controller.issue_busy);
        let stale_comments_req = view
            .controller
            .begin_comments(CommentsRequestMode::Replace)
            .unwrap();
        assert_eq!(
            view.controller.comments_busy,
            Some(CommentsRequestMode::Replace)
        );

        let write_req = view
            .controller
            .begin_status_mutation(&in_progress, None)
            .unwrap();
        assert!(
            !view.controller.issue_busy,
            "begin_status_mutation must clear superseded issue_busy"
        );
        assert!(
            view.controller.begin_issue().is_none(),
            "begin_issue must be blocked while a status mutation is pending"
        );
        assert!(stale_issue_req.cancel.is_cancelled());
        assert!(stale_comments_req.cancel.is_cancelled());
        assert!(view.controller.comments_busy.is_none());

        // Even if another timeline read started mid-mutation, completing the write cancels it so
        // the post-write replacement read is never rejected.
        let mid_comments_req = view
            .controller
            .begin_comments(CommentsRequestMode::Replace)
            .unwrap();
        let (changed, succeeded) = view.controller.finish_status_mutation(
            &write_req,
            Ok(IssueStatusUpdate {
                state: crate::domain::issue_detail::IssueState::Open,
                state_reason: None,
                status: Some(in_progress.clone()),
                duplicate_of: None,
                updated_at: Some("2026-11-01T16:00:00Z".into()),
                closed_at: None,
                viewer_can_set_status: Some(true),
                viewer_can_close: Some(true),
                viewer_can_reopen: Some(true),
            }),
        );
        assert!(changed && succeeded);
        assert!(mid_comments_req.cancel.is_cancelled());
        assert!(view.controller.comments_busy.is_none());
        assert!(!view.controller.matches_comments(&mid_comments_req));
        assert!(
            view.controller
                .begin_comments(CommentsRequestMode::Replace)
                .is_some(),
            "post-write timeline replacement must succeed"
        );
        assert_eq!(
            view.controller
                .issue
                .as_ref()
                .unwrap()
                .status
                .as_ref()
                .map(|s| s.kind()),
            Some(PlanningStatusKind::InProgress)
        );
    });

    // 2) Simulating a tab switch that canceled IssueStatusMetadata before it settled: returning
    //    to the tab must restart status metadata and restore edit capabilities.
    view.update(cx, |view, cx| {
        view.controller.status_capabilities = None;
        view.controller.status_metadata_loaded = false;
        view.set_active(false, cx);
        view.set_active(true, cx);
    });
    harness.settle(cx);
    view.read_with(cx, |view, _| {
        assert!(view.controller.status_metadata_loaded);
        assert!(
            view.controller
                .status_capabilities
                .as_ref()
                .is_some_and(|caps| caps.can_edit()),
            "reactivating tab must restart canceled status metadata read"
        );
    });

    // 3) If a status mutation interrupts an unloaded initial activity read and then fails,
    //    activity loading must resume automatically instead of staying unloaded.
    harness.transport.set_graphql(
        "SetIssueStatus",
        vec![json_response(
            500,
            &json!({ "message": "upstream failure" }).to_string(),
        )],
    );
    cx.update_window_entity(&view, |view, window, cx| {
        view.controller.comments_loaded = false;
        view.controller.comments_error = None;
        view.controller.comments_busy = None;
        let todo = PlanningStatus {
            id: Some("IS_kgAD".into()),
            rest_id: Some(3),
            name: "Todo".into(),
            category: PlanningStatusCategory::Planned,
        };
        view.submit_status_mutation(todo, None, window, cx);
    });
    harness.settle(cx);
    view.read_with(cx, |view, _| {
        assert!(view.controller.status_mutation_error.is_some());
        assert!(
            view.controller.comments_loaded,
            "failed status mutation must resume an interrupted initial activity read"
        );
    });

    // 4) Deactivating a tab while a status mutation is in flight must mark the issue for
    //    revalidation on reactivation instead of keeping pre-write state indefinitely.
    view.update(cx, |view, cx| {
        let todo = PlanningStatus {
            id: Some("IS_kgAD".into()),
            rest_id: Some(3),
            name: "Todo".into(),
            category: PlanningStatusCategory::Planned,
        };
        let _pending = view.controller.begin_status_mutation(&todo, None).unwrap();
        assert!(view.controller.status_mutation_busy);
        view.set_active(false, cx);
        assert!(!view.controller.status_mutation_busy);
        assert!(
            !view.controller.issue_loaded && !view.controller.status_metadata_loaded,
            "canceling an in-flight status mutation must schedule revalidation on reactivation"
        );
    });
}

const RESUME_BODY: &str = "/repos/acme/widgets/issues/42";
const RESUME_TIMELINE: &str = "/repos/acme/widgets/issues/42/timeline?per_page=30&page=1";

fn resume_issue_json(body: &str) -> serde_json::Value {
    json!({
        "id": 9042,
        "number": 42,
        "title": "Reading across a tab change",
        "state": "open",
        "user": { "id": 7, "login": "octocat" },
        "body": body,
        "comments": 1,
        "labels": [],
        "created_at": "2026-11-01T10:00:00Z",
        "updated_at": "2026-11-01T10:00:00Z"
    })
}

fn resume_timeline_json(comment: &str) -> serde_json::Value {
    json!([{
        "event": "commented",
        "id": 7001,
        "user": { "id": 8, "login": "alice" },
        "body": comment,
        "created_at": "2026-11-01T12:00:00Z",
        "updated_at": "2026-11-01T12:00:00Z"
    }])
}

/// Seeds an authorized body and first activity page in the cache through the real session.
fn seed_issue_reading(harness: &Harness, body: &str, comment: &str) -> IssueLocator {
    harness.transport.set(
        RESUME_BODY,
        vec![json_response(200, &resume_issue_json(body).to_string())],
    );
    harness.transport.set(
        RESUME_TIMELINE,
        vec![json_response(
            200,
            &resume_timeline_json(comment).to_string(),
        )],
    );
    let locator = IssueLocator::new("acme", "widgets", 42).unwrap();
    let session = harness
        .service
        .repo_service()
        .issue_detail_session()
        .unwrap();
    let limits = IssueDetailLimits::default();
    let live = harness
        .runtime
        .block_on(session.refresh_issue(&locator, &limits, CancellationToken::default()))
        .result
        .unwrap();
    harness.runtime.block_on(session.refresh_comments(
        &locator,
        live.scope.as_ref(),
        None,
        None,
        &limits,
        CancellationToken::default(),
        true,
    ));
    locator
}

#[gpui::test]
fn a_settled_reading_is_revisited_without_repeating_the_online_read(cx: &mut TestAppContext) {
    let harness = Harness::new(true);
    let locator = seed_issue_reading(&harness, "Settled body", "Settled comment");
    let (view, cx) = harness.mount(locator, cx);
    harness.settle_until(&view, cx, |cx, view| {
        let settled = view.read_with(cx, |view, _| {
            view.controller.issue_loaded && !view.controller.is_busy()
        });
        settled
            && cx.debug_bounds("issue-detail-body").is_some()
            && cx.debug_bounds("issue-comment-7001").is_some()
    });
    let body_reads = harness.transport.requests(RESUME_BODY);
    let activity_reads = harness.transport.requests(RESUME_TIMELINE);

    view.update(cx, |view, cx| {
        view.set_active(false, cx);
        view.set_active(true, cx);
    });
    harness.settle(cx);

    assert!(cx.debug_bounds("issue-detail-body").is_some());
    assert!(cx.debug_bounds("issue-comment-7001").is_some());
    assert_eq!(
        harness.transport.requests(RESUME_BODY),
        body_reads,
        "a settled reading is revisited from the retained view"
    );
    assert_eq!(harness.transport.requests(RESUME_TIMELINE), activity_reads);
}

/// True once this view has observed, or is holding undispatched, the retired body reply of the
/// refresh that the denial answer belongs to.
fn retired_body_reply_seen(view: &Entity<IssueDetailView>, cx: &mut VisualTestContext) -> bool {
    view.read_with(cx, |view, _| {
        view.controller.needs_revalidation()
            || view
                .inbox
                .lock()
                .expect("issue detail inbox")
                .iter()
                .any(|reply| matches!(reply, Reply::Issue { refresh, .. } if refresh.retired))
    })
}

fn wait_for_retired_body_reply(view: &Entity<IssueDetailView>, cx: &mut VisualTestContext) -> bool {
    for _ in 0..900 {
        if retired_body_reply_seen(view, cx) {
            return true;
        }
        // Only wall time passes: the view's drain timer needs the test clock to advance, so an
        // undispatched reply stays queued here.
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    false
}

#[gpui::test]
fn a_body_denied_while_the_reader_was_away_never_reappears_on_return(cx: &mut TestAppContext) {
    let harness = Harness::new(true);
    let locator = seed_issue_reading(&harness, "Body about to be denied", "First comment");
    let repos = harness.service.repo_service();
    let (view, cx) = harness.mount_with(repos.clone(), locator, cx);
    harness.settle_until(&view, cx, |cx, view| {
        let settled = view.read_with(cx, |view, _| {
            view.controller.issue_loaded && !view.controller.is_busy()
        });
        settled
            && cx.debug_bounds("issue-detail-body").is_some()
            && cx.debug_bounds("issue-comment-7001").is_some()
    });

    // The refresh is denied and its cache cleanup is still running when the reader leaves, so the
    // reply settles while the tab is hidden. PR #204 persists that discard even though this view
    // can no longer apply the reply.
    let (entered, release) = repos.pause_reading_cleanup();
    harness
        .transport
        .set(RESUME_BODY, vec![json_response(403, "{}")]);
    view.update(cx, |view, cx| assert!(view.refresh(cx)));
    harness
        .runtime
        .block_on(async { entered.await.expect("denial reached the cleanup worker") });
    view.update(cx, |view, cx| view.set_active(false, cx));
    release.send(()).unwrap();
    assert!(
        wait_for_retired_body_reply(&view, cx),
        "the denied body reply settles while the reader is away"
    );

    // Hold the read that the return starts so the revalidating view is observable.
    let revalidation = harness.transport.hold_response(RESUME_BODY);
    view.update(cx, |view, cx| view.set_active(true, cx));
    harness.settle(cx);
    assert!(
        cx.debug_bounds("issue-detail-loading").is_some(),
        "the retired reading is replaced by the revalidating view"
    );
    assert!(
        cx.debug_bounds("issue-detail-body").is_none(),
        "a reading retired while the reader was away must not reappear"
    );
    assert!(cx.debug_bounds("issue-comment-7001").is_none());

    revalidation.send(()).unwrap();
    harness.settle_until(&view, cx, |cx, _| {
        cx.debug_bounds("issue-detail-error-permission").is_some()
    });
    assert!(cx.debug_bounds("issue-detail-body").is_none());
    assert!(cx.debug_bounds("issue-comment-7001").is_none());
}

#[gpui::test]
fn a_denial_queued_before_leaving_still_retires_the_reading_on_return(cx: &mut TestAppContext) {
    let harness = Harness::new(true);
    let locator = seed_issue_reading(&harness, "Body denied before leaving", "First comment");
    let repos = harness.service.repo_service();
    let (view, cx) = harness.mount_with(repos.clone(), locator, cx);
    harness.settle_until(&view, cx, |cx, view| {
        let settled = view.read_with(cx, |view, _| {
            view.controller.issue_loaded && !view.controller.is_busy()
        });
        settled
            && cx.debug_bounds("issue-detail-body").is_some()
            && cx.debug_bounds("issue-comment-7001").is_some()
    });

    // Pause the reply after its denial was classified: it is queued in the view's inbox but has
    // not been dispatched yet when the reader leaves.
    let (entered, release) = repos.pause_reading_cleanup();
    harness
        .transport
        .set(RESUME_BODY, vec![json_response(403, "{}")]);
    view.update(cx, |view, cx| assert!(view.refresh(cx)));
    harness
        .runtime
        .block_on(async { entered.await.expect("denial reached the cleanup worker") });
    release.send(()).unwrap();
    // Wait for the exact reply of this refresh: a retired body reply. Only wall time passes here,
    // because the view's drain timer needs the test clock to advance, so the reply is still
    // undispatched when the reader leaves.
    assert!(
        wait_for_retired_body_reply(&view, cx),
        "the retired body reply is queued before the reader leaves"
    );
    assert!(
        view.read_with(cx, |view, _| {
            view.inbox
                .lock()
                .expect("issue detail inbox")
                .iter()
                .any(|reply| matches!(reply, Reply::Issue { refresh, .. } if refresh.retired))
        }),
        "the reply is still undispatched when the reader leaves"
    );

    view.update(cx, |view, cx| view.set_active(false, cx));
    assert!(
        view.read_with(cx, |view, _| view.controller.issue.is_none()),
        "leaving must settle the queued denial instead of dropping it"
    );

    view.update(cx, |view, cx| view.set_active(true, cx));
    harness.settle_until(&view, cx, |cx, _| {
        cx.debug_bounds("issue-detail-error-permission").is_some()
    });
    assert!(cx.debug_bounds("issue-detail-body").is_none());
    assert!(cx.debug_bounds("issue-comment-7001").is_none());
}

#[gpui::test]
fn a_denial_that_lands_after_a_fast_return_still_retires_the_reading(cx: &mut TestAppContext) {
    let harness = Harness::new(true);
    let locator = seed_issue_reading(&harness, "Body denied after returning", "First comment");
    let repos = harness.service.repo_service();
    let (view, cx) = harness.mount_with(repos.clone(), locator, cx);
    harness.settle_until(&view, cx, |cx, view| {
        let settled = view.read_with(cx, |view, _| {
            view.controller.issue_loaded && !view.controller.is_busy()
        });
        settled
            && cx.debug_bounds("issue-detail-body").is_some()
            && cx.debug_bounds("issue-comment-7001").is_some()
    });

    // Leave and return while the denied refresh is still settling. On return the inbox is empty
    // and the tab starts no new read, so only the drain kept for the superseded read can deliver
    // the retirement and repaint.
    let (entered, release) = repos.pause_reading_cleanup();
    harness
        .transport
        .set(RESUME_BODY, vec![json_response(403, "{}")]);
    view.update(cx, |view, cx| assert!(view.refresh(cx)));
    harness
        .runtime
        .block_on(async { entered.await.expect("denial reached the cleanup worker") });
    view.update(cx, |view, cx| view.set_active(false, cx));
    view.update(cx, |view, cx| view.set_active(true, cx));
    assert!(cx.debug_bounds("issue-detail-body").is_some());

    // Hold the revalidating read so the revalidating view is observable once the denial lands.
    let revalidation = harness.transport.hold_response(RESUME_BODY);
    release.send(()).unwrap();

    // The denial settles after the return with no further user action: the view's own drain must
    // deliver it and repaint the revalidating view.
    let mut retired = false;
    for _ in 0..900 {
        if cx.debug_bounds("issue-detail-loading").is_some()
            && cx.debug_bounds("issue-detail-body").is_none()
        {
            retired = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
        cx.background_executor
            .advance_clock(std::time::Duration::from_millis(20));
        cx.run_until_parked();
    }
    assert!(
        retired,
        "a denial that lands after a fast return must drop the retired reading"
    );
    assert!(cx.debug_bounds("issue-comment-7001").is_none());

    revalidation.send(()).unwrap();
    harness.settle_until(&view, cx, |cx, _| {
        cx.debug_bounds("issue-detail-error-permission").is_some()
    });
    assert!(cx.debug_bounds("issue-detail-body").is_none());
    assert!(cx.debug_bounds("issue-comment-7001").is_none());
}

#[gpui::test]
fn an_online_only_denial_after_leaving_clears_the_displayed_reading(cx: &mut TestAppContext) {
    let harness = Harness::new(false);
    let locator = IssueLocator::new("acme", "widgets", 42).unwrap();
    harness.transport.set(
        RESUME_BODY,
        vec![
            json_response(200, &resume_issue_json("Online-only body").to_string()),
            json_response(403, "{}"),
        ],
    );
    let repos = harness.service.repo_service();
    let mut controller = Controller::new(repos.issue_detail_session().unwrap(), locator);
    let initial = controller.begin_issue().unwrap();
    let initial_refresh = harness
        .runtime
        .block_on(initial.execute_online(&IssueDetailLimits::default()));
    controller.finish_issue(&initial, initial_refresh);
    assert!(controller.issue_loaded);

    let denied = controller.begin_issue().unwrap();
    let refresh = harness
        .runtime
        .block_on(denied.execute_online(&IssueDetailLimits::default()));
    controller.cancel_all();
    controller.finish_issue(&denied, refresh);
    assert!(controller.needs_revalidation());
    assert!(controller.prepare_resume());
    assert!(controller.issue.is_none());
    let _ = cx;
}

#[gpui::test]
fn an_online_only_newer_reading_survives_a_late_denial(cx: &mut TestAppContext) {
    let harness = Harness::new(false);
    let locator = IssueLocator::new("acme", "widgets", 42).unwrap();
    harness.transport.set(
        RESUME_BODY,
        vec![
            json_response(200, &resume_issue_json("Initial").to_string()),
            json_response(403, "{}"),
            json_response(200, &resume_issue_json("Replacement").to_string()),
        ],
    );
    let repos = harness.service.repo_service();
    let mut controller = Controller::new(repos.issue_detail_session().unwrap(), locator);
    let initial = controller.begin_issue().unwrap();
    let refresh = harness
        .runtime
        .block_on(initial.execute_online(&IssueDetailLimits::default()));
    controller.finish_issue(&initial, refresh);
    let denied = controller.begin_issue().unwrap();
    let denied_refresh = harness
        .runtime
        .block_on(denied.execute_online(&IssueDetailLimits::default()));
    controller.cancel_all();
    let replacement = controller.begin_issue().unwrap();
    let replacement_refresh = harness
        .runtime
        .block_on(replacement.execute_online(&IssueDetailLimits::default()));
    controller.finish_issue(&replacement, replacement_refresh);
    controller.finish_issue(&denied, denied_refresh);
    assert_eq!(
        controller.issue.as_ref().unwrap().body.as_deref(),
        Some("Replacement")
    );
    assert!(!controller.needs_revalidation());
    let _ = cx;
}

#[gpui::test]
fn a_retired_reading_blocked_by_a_write_does_not_repaint_every_frame(cx: &mut TestAppContext) {
    let harness = Harness::new(true);
    let locator = seed_issue_reading(&harness, "Body retired behind a write", "First comment");
    let repos = harness.service.repo_service();
    let mut controller = Controller::new(repos.clone().issue_detail_session().unwrap(), locator);
    let issue = controller.begin_issue().unwrap();
    let cached = harness
        .runtime
        .block_on(issue.execute_cache(&IssueDetailLimits::default()))
        .unwrap();
    assert!(controller.apply_cached_reading(&issue, cached));
    harness.runtime.block_on(async {
        let refresh = issue.execute_online(&IssueDetailLimits::default()).await;
        controller.finish_issue(&issue, refresh);
    });
    assert!(controller.issue_loaded);

    // A refresh is in flight, then a status write supersedes it and a denial retires the reading.
    let start = crate::domain::issue_detail::PlanningStatus {
        id: Some("IS_progress".into()),
        rest_id: Some(4),
        name: "In progress".into(),
        category: crate::domain::issue_detail::PlanningStatusCategory::Started,
    };
    controller.status_capabilities = Some(crate::domain::issue_detail::IssueStatusCapabilities {
        issue_node_id: Some("I_issue_42".into()),
        viewer_can_set_status: true,
        viewer_can_close: true,
        viewer_can_reopen: true,
        available_statuses: vec![start.clone()],
    });
    let superseded = controller.begin_issue().unwrap();
    let (entered, release) = repos.pause_reading_cleanup();
    harness
        .transport
        .set(RESUME_BODY, vec![json_response(403, "{}")]);
    let deny = {
        let session = repos.issue_detail_session().unwrap();
        let target = controller.locator.clone();
        let cancel = superseded.cancel.clone();
        harness.runtime.spawn(async move {
            session
                .refresh_issue(&target, &IssueDetailLimits::default(), cancel)
                .await
        })
    };
    harness
        .runtime
        .block_on(async { entered.await.expect("denial reached the cleanup worker") });
    let mutation = controller.begin_status_mutation(&start, None).unwrap();
    release.send(()).unwrap();
    let refresh = harness
        .runtime
        .block_on(deny)
        .expect("the denied read settles");
    assert!(refresh.retired);
    // The write advanced the generation, so the reply is superseded and only recorded.
    controller.finish_issue(&superseded, refresh);
    assert!(controller.needs_revalidation());
    assert!(
        !controller.can_begin_issue(),
        "the write owns the issue read"
    );

    // Dropping the content reports the drop once; a blocked reload cannot repaint every frame.
    assert!(controller.prepare_resume());
    assert!(controller.issue.is_none());
    assert!(!controller.prepare_resume());
    assert!(
        controller.needs_revalidation(),
        "a blocked reload keeps the retirement pending"
    );

    // When the write settles the reload is accepted and owns the retirement.
    harness.transport.set(
        RESUME_BODY,
        vec![json_response(
            200,
            &resume_issue_json("Body reloaded after the write").to_string(),
        )],
    );
    let (changed, succeeded) = controller.finish_status_mutation(
        &mutation,
        Ok(crate::domain::issue_detail::IssueStatusUpdate {
            state: crate::domain::issue_detail::IssueState::Open,
            state_reason: None,
            status: None,
            duplicate_of: None,
            updated_at: Some("2026-11-01T16:00:00Z".into()),
            closed_at: None,
            viewer_can_set_status: Some(true),
            viewer_can_close: Some(false),
            viewer_can_reopen: Some(false),
        }),
    );
    assert!(changed && succeeded);
    assert!(controller.can_begin_issue());
    let reload = controller.begin_issue().expect("the reload is accepted");
    assert!(!controller.needs_revalidation());
    harness.runtime.block_on(async {
        let refresh = reload.execute_online(&IssueDetailLimits::default()).await;
        controller.finish_issue(&reload, refresh);
    });
    assert!(controller.issue_loaded);
    let _ = cx;
}

#[gpui::test]
fn a_transient_refresh_failure_keeps_the_cached_reading_across_a_tab_change(
    cx: &mut TestAppContext,
) {
    let harness = Harness::new(true);
    let locator = seed_issue_reading(&harness, "Cached body survives", "Cached comment");
    harness
        .transport
        .set(RESUME_BODY, vec![json_response(503, "{}")]);
    let (view, cx) = harness.mount(locator, cx);
    harness.settle_until(&view, cx, |cx, _| {
        cx.debug_bounds("issue-detail-body").is_some()
            && cx.debug_bounds("issue-detail-cached-badge").is_some()
    });

    view.update(cx, |view, cx| {
        view.set_active(false, cx);
        view.set_active(true, cx);
    });
    harness.settle(cx);

    assert!(
        cx.debug_bounds("issue-detail-body").is_some(),
        "a transient failure keeps the authorized cached reading"
    );
    assert!(cx.debug_bounds("issue-comment-7001").is_some());
    assert!(cx.debug_bounds("issue-detail-error-missing").is_none());
    assert!(cx.debug_bounds("issue-detail-error-permission").is_none());
}
