//! Deterministic HomePage composition with the real page-cache adapter.
//! No GitHub, real credential, or native-window claim is made by these tests.

use crate::data::page_cache::metadata_feed_collection;
use std::sync::Arc;

use gpui::{Entity, TestAppContext, VisualContext, VisualTestContext};

use super::*;
use crate::app::accounts::runtime::AccountRuntime;
use crate::auth::{InMemoryCredentialStore, token::Pat};
use crate::data::AccountService;
use crate::github::{GitHubClient, GitHubConfig};
use crate::network::executor::BackgroundExecutor;
use crate::network::transport::{MockFailure, MockTransport, json_response};
use crate::storage::accounts::AccountDatabaseConfig;
use crate::storage::cache::{CacheConfig, CacheStore};
use crate::ui::home::{FeedAppendState, PanelContent, PanelState};

fn response(status: u16, body: &str) -> crate::network::transport::HttpResponse {
    json_response(status, body)
}

fn home(title: &str) -> String {
    serde_json::json!({
        "total_count": 1, "incomplete_results": false,
        "items": [{"id": 900, "number": 12, "title": title,
            "html_url": "https://github.com/octo/repo/issues/12", "state": "open",
            "updated_at": "2026-10-28T10:00:00Z",
            "repository_url": "https://api.github.com/repos/octo/repo", "pull_request": null}]
    })
    .to_string()
}

fn events(id: &str, next_page: Option<u32>) -> crate::network::transport::HttpResponse {
    starred_events(id, "repo", 10, next_page)
}

fn starred_events(
    id: &str,
    repository: &str,
    repository_id: u64,
    next_page: Option<u32>,
) -> crate::network::transport::HttpResponse {
    let mut response = response(
        200,
        &serde_json::json!([{
            "id": id, "type": "WatchEvent",
            "actor": {"id": 7, "login": "bob", "avatar_url": null},
            "repo": {"id": repository_id, "name": format!("octo/{repository}"),
                "url": format!("https://api.github.com/repos/octo/{repository}")},
            "payload": {"action": "started"}, "created_at": "2026-10-28T06:00:00Z"
        }])
        .to_string(),
    );
    if let Some(next) = next_page {
        response.headers.push((
            "link".into(),
            format!("<https://api.github.com/users/octo/received_events?per_page=100&page={next}>; rel=\"next\""),
        ));
    }
    response
}

/// The online-only composition starts independent Home and Feed jobs. Route by
/// request identity rather than letting those jobs compete for a shared FIFO.
fn online_response(
    request: &crate::network::transport::HttpRequest,
    refreshed: bool,
) -> crate::network::transport::HttpResponse {
    let url = reqwest::Url::parse(&request.url).expect("fixture request URL");
    assert_eq!(url.host_str(), Some("api.github.com"));
    assert_eq!(request.method, crate::network::transport::HttpMethod::Get);
    match url.path() {
        "/user" => response(200, r#"{"id":1,"login":"octo"}"#),
        "/user/repos" => response(
            200,
            r#"[{"id":10,"name":"repo","owner":{"id":1,"login":"octo"},"visibility":"public","private":false,"default_branch":"main","fork":false,"archived":false,"stargazers_count":0,"forks_count":0,"open_issues_count":0,"size":1,"html_url":"https://github.com/octo/repo"}]"#,
        ),
        "/search/issues" => response(
            200,
            &home(if refreshed {
                "online refreshed"
            } else {
                "online only"
            }),
        ),
        "/users/octo/received_events" => events("online", None),
        "/user/following" => response(200, r#"[{"id":7,"login":"bob"}]"#),
        "/repos/octo/repo" => repository_description("repo", 10, "online description"),
        _ => panic!("unmodelled Home fixture request: {}", request.url),
    }
}

fn repository_description(
    name: &str,
    id: u64,
    description: &str,
) -> crate::network::transport::HttpResponse {
    response(
        200,
        &serde_json::json!({
            "id": id, "name": name, "owner": {"id": 1, "login": "octo"},
            "visibility": "public", "private": false, "default_branch": "main",
            "fork": false, "archived": false, "stargazers_count": 0,
            "forks_count": 0, "open_issues_count": 0, "size": 1,
            "description": description, "html_url": format!("https://github.com/octo/{name}")
        })
        .to_string(),
    )
}

fn setup(cx: &mut TestAppContext) {
    cx.update(|cx| {
        ely_core::init_for_tests(cx);
        crate::platform::fonts::register(cx).unwrap();
        crate::ui::Shell::bind_keys(cx);
    });
}

/// Deterministic Home list for the Host navigation tests.
///
/// Four open rows: Issue #7 and Pull request #7 in the same repository (same number, different
/// kind), Issue #7 in another repository (same number, different repository), and Issue #8. Nothing
/// here is derived from a displayed title, so a wrong destination cannot be blamed on the fixture.
fn work_item_list_response(
    request: &crate::network::transport::HttpRequest,
) -> crate::network::transport::HttpResponse {
    let url = reqwest::Url::parse(&request.url).expect("fixture request URL");
    match url.path() {
        "/user" => response(200, r#"{"id":1,"login":"octo"}"#),
        "/user/repos" => response(
            200,
            r#"[{"id":10,"name":"repo","owner":{"id":1,"login":"octo"},"visibility":"public","private":false,"default_branch":"main","fork":false,"archived":false,"stargazers_count":0,"forks_count":0,"open_issues_count":0,"size":1,"html_url":"https://github.com/octo/repo"}]"#,
        ),
        "/search/issues" => response(
            200,
            &serde_json::json!({
                "total_count": 4, "incomplete_results": false,
                "items": [
                    {
                        "id": 9001, "number": 7, "title": "Issue seven in repo",
                        "html_url": "https://github.com/octo/repo/issues/7", "state": "open",
                        "updated_at": "2026-10-28T10:00:00Z",
                        "repository_url": "https://api.github.com/repos/octo/repo",
                        "pull_request": null
                    },
                    {
                        "id": 9002, "number": 7, "title": "Issue seven in repo",
                        "html_url": "https://github.com/octo/repo/pull/7", "state": "open",
                        "updated_at": "2026-10-28T09:00:00Z",
                        "repository_url": "https://api.github.com/repos/octo/repo",
                        "pull_request": {"merged_at": null}
                    },
                    {
                        "id": 9003, "number": 7, "title": "Issue seven in other",
                        "html_url": "https://github.com/other/repo/issues/7", "state": "open",
                        "updated_at": "2026-10-28T08:00:00Z",
                        "repository_url": "https://api.github.com/repos/other/repo",
                        "pull_request": null
                    },
                    {
                        "id": 9004, "number": 8, "title": "Issue eight in repo",
                        "html_url": "https://github.com/octo/repo/issues/8", "state": "open",
                        "updated_at": "2026-10-28T07:00:00Z",
                        "repository_url": "https://api.github.com/repos/octo/repo",
                        "pull_request": null
                    }
                ]
            })
            .to_string(),
        ),
        "/users/octo/received_events" => events("online", None),
        "/user/following" => response(200, r#"[{"id":7,"login":"bob"}]"#),
        "/repos/octo/repo" => response(
            200,
            &serde_json::json!({
                "id": 10, "name": "repo", "owner": {"id": 1, "login": "octo"},
                "visibility": "public", "private": false, "default_branch": "main",
                "fork": false, "archived": false, "stargazers_count": 0,
                "forks_count": 0, "open_issues_count": 0, "size": 1,
                "description": "online description", "html_url": "https://github.com/octo/repo"
            })
            .to_string(),
        ),
        _ => panic!("unmodelled work-item fixture request: {}", request.url),
    }
}
#[derive(Default)]
struct DelayedDescriptions {
    entered: std::sync::atomic::AtomicBool,
    release_first: tokio::sync::Notify,
    release_append: tokio::sync::Notify,
    release_refreshed: tokio::sync::Notify,
}

impl DelayedDescriptions {
    async fn execute(
        &self,
        request: &crate::network::transport::HttpRequest,
        cancel: CancellationToken,
        refreshed: bool,
    ) -> Result<crate::network::transport::HttpResponse, crate::network::transport::TransportError>
    {
        use std::sync::atomic::Ordering::SeqCst;

        let url = reqwest::Url::parse(&request.url).expect("description fixture request URL");
        assert_eq!(url.host_str(), Some("api.github.com"), "{url}");
        assert_eq!(
            request.method,
            crate::network::transport::HttpMethod::Get,
            "{url}"
        );
        let (reply, release) = match url.path() {
            "/users/octo/received_events" => {
                let page = url
                    .query_pairs()
                    .find(|(name, _)| name == "page")
                    .map(|(_, page)| page);
                match (page.as_deref(), refreshed) {
                    (Some("1"), false) => (events("first", Some(2)), None),
                    (Some("2"), false) => (
                        starred_events("second", "later", 11, None),
                        Some(&self.release_append),
                    ),
                    (Some("1"), true) => (events("refreshed", None), None),
                    _ => panic!(
                        "unexpected description fixture Feed page: {url}, refreshed={refreshed}"
                    ),
                }
            }
            "/repos/octo/repo" if refreshed => (
                repository_description("repo", 10, "refreshed description"),
                Some(&self.release_refreshed),
            ),
            "/repos/octo/repo" => {
                self.entered.store(true, SeqCst);
                (
                    repository_description("repo", 10, "first description"),
                    Some(&self.release_first),
                )
            }
            "/repos/octo/later" => (
                repository_description("later", 11, "appended description"),
                None,
            ),
            _ => (online_response(request, refreshed), None),
        };
        if let Some(release) = release {
            tokio::select! {
                _ = release.notified() => {},
                _ = cancel.cancelled() => return Err(crate::network::transport::TransportError::Cancelled),
            }
        }
        Ok(reply)
    }
}

#[derive(Default)]
struct DescriptionGate {
    delayed_descriptions: std::sync::OnceLock<DelayedDescriptions>,
    release_search: tokio::sync::Notify,
    release_events: tokio::sync::Notify,
    pause_search: std::sync::atomic::AtomicBool,
    pause_events: std::sync::atomic::AtomicBool,
    online_responses: std::sync::atomic::AtomicBool,
    /// Test-only: makes the modelled online Home result differ from the first round so a second
    /// refresh is observably a new value.
    refreshed: std::sync::atomic::AtomicBool,
    search_entered: std::sync::atomic::AtomicBool,
    events_entered: std::sync::atomic::AtomicBool,
    /// Serves a small Home list that distinguishes Issue vs Pull request in the same repository and
    /// the same number in another repository, so Host navigation can be exercised deterministically.
    work_item_list: std::sync::atomic::AtomicBool,
}

impl DescriptionGate {
    fn release_columns(&self) {
        // Each column keeps its own permit if its request has yet to reach the transport.
        self.release_search.notify_one();
        self.release_events.notify_one();
    }
}

struct ControlledTransport {
    mock: Arc<MockTransport>,
    gate: Arc<DescriptionGate>,
}

impl crate::network::transport::Transport for ControlledTransport {
    fn execute<'a>(
        &'a self,
        request: crate::network::transport::HttpRequest,
        cancel: CancellationToken,
    ) -> std::pin::Pin<
        Box<
            dyn Future<
                    Output = Result<
                        crate::network::transport::HttpResponse,
                        crate::network::transport::TransportError,
                    >,
                > + Send
                + 'a,
        >,
    > {
        Box::pin(async move {
            use std::sync::atomic::Ordering::SeqCst;
            if self.gate.pause_search.load(SeqCst) && request.url.contains("/search/issues") {
                self.gate.search_entered.store(true, SeqCst);
                tokio::select! {
                    _ = self.gate.release_search.notified() => {},
                    _ = cancel.clone().cancelled() => return Err(crate::network::transport::TransportError::Cancelled),
                }
            }
            if self.gate.pause_events.load(SeqCst)
                && request.url.contains("/users/octo/received_events")
            {
                self.gate.events_entered.store(true, SeqCst);
                tokio::select! {
                    _ = self.gate.release_events.notified() => {},
                    _ = cancel.clone().cancelled() => return Err(crate::network::transport::TransportError::Cancelled),
                }
            }
            if self.gate.online_responses.load(SeqCst) {
                if self.gate.work_item_list.load(SeqCst) {
                    return Ok(work_item_list_response(&request));
                }
                return Ok(online_response(&request, self.gate.refreshed.load(SeqCst)));
            }
            if let Some(descriptions) = self.gate.delayed_descriptions.get() {
                return descriptions
                    .execute(&request, cancel, self.gate.refreshed.load(SeqCst))
                    .await;
            }
            self.mock.execute(request, cancel).await
        })
    }

    fn execute_bounded<'a>(
        &'a self,
        request: crate::network::transport::HttpRequest,
        cancel: CancellationToken,
        max_body_bytes: usize,
    ) -> std::pin::Pin<
        Box<
            dyn Future<
                    Output = Result<
                        crate::network::transport::HttpResponse,
                        crate::network::transport::TransportError,
                    >,
                > + Send
                + 'a,
        >,
    > {
        Box::pin(async move {
            let value = self.execute(request, cancel).await?;
            if value.body.len() > max_body_bytes {
                return Err(
                    crate::network::transport::TransportError::ResponseTooLarge {
                        limit: max_body_bytes,
                    },
                );
            }
            Ok(value)
        })
    }
}

struct Fixture {
    service: Option<AccountService>,
    executor: Arc<BackgroundExecutor>,
    mock: Arc<MockTransport>,
    gate: Arc<DescriptionGate>,
    directory: tempfile::TempDir,
    cache_directory: tempfile::TempDir,
    store: Option<CacheStore>,
    credentials: Arc<InMemoryCredentialStore>,
    account: crate::domain::AccountKey,
}

impl Fixture {
    async fn new(with_cache: bool) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let cache_directory = tempfile::tempdir().unwrap();
        let credentials = Arc::new(InMemoryCredentialStore::new());
        let cache = if with_cache {
            Some(CacheStore::open(CacheConfig::at(cache_directory.path().to_path_buf())).unwrap())
        } else {
            None
        };
        Self::at(directory, cache_directory, cache, credentials).await
    }

    async fn at(
        directory: tempfile::TempDir,
        cache_directory: tempfile::TempDir,
        cache: Option<CacheStore>,
        credentials: Arc<InMemoryCredentialStore>,
    ) -> Self {
        let mock = Arc::new(MockTransport::new());
        let executor = Arc::new(BackgroundExecutor::new(4));
        let gate = Arc::new(DescriptionGate::default());
        let client = Arc::new(GitHubClient::new(
            GitHubConfig::default(),
            Arc::new(ControlledTransport {
                mock: mock.clone(),
                gate: gate.clone(),
            }),
        ));
        let store = cache.clone();
        let service = if let Some(cache) = cache {
            AccountService::open_with_cache(
                AccountDatabaseConfig::at(directory.path().join("accounts.sqlite3")),
                credentials.clone(),
                client,
                executor.clone(),
                cache,
            )
            .await
        } else {
            AccountService::open(
                AccountDatabaseConfig::at(directory.path().join("accounts.sqlite3")),
                credentials.clone(),
                client,
                executor.clone(),
            )
            .await
        }
        .unwrap();
        if service.active_summary().is_none() {
            mock.enqueue(Ok(response(200, r#"{"id":1,"login":"octo"}"#)))
                .await;
            service
                .login(Pat::from_str("synthetic-home-cache"))
                .await
                .unwrap();
        } else {
            let active = service.registry_handle().lock().unwrap().summaries()[0]
                .identity
                .key
                .clone();
            mock.enqueue(Ok(response(200, r#"{"id":1,"login":"octo"}"#)))
                .await;
            let _ = service.revalidate(active).await;
        }
        let account = service.active_summary().unwrap().identity.key;
        Self {
            service: Some(service),
            executor,
            mock,
            gate,
            directory,
            cache_directory,
            store,
            credentials,
            account,
        }
    }

    fn store(&self) -> CacheStore {
        self.store
            .as_ref()
            .expect("fixture opened without cache")
            .clone()
    }

    async fn warm(&self) {
        self.warm_with_feed_pages(&[("second", Some(3))]).await;
    }

    async fn warm_with_feed_pages(&self, older_pages: &[(&str, Option<u32>)]) {
        self.mock
            .enqueue(Ok(response(200, &home("cached home"))))
            .await;
        let store = self.store();
        let scope = store.saved_account(self.account.clone()).unwrap();
        let session = CachedPageReadSession::new(
            self.service.as_ref().unwrap().page_session().unwrap(),
            store,
            scope,
        )
        .unwrap();
        session
            .home(
                PageReadMode::Online,
                None,
                &HomeSearchLimits::default(),
                Default::default(),
            )
            .await
            .unwrap();
        self.mock.enqueue(Ok(events("first", Some(2)))).await;
        self.mock
            .enqueue(Ok(response(200, r#"[{"id":7,"login":"bob"}]"#)))
            .await;
        let first = session
            .feed(
                PageReadMode::Online,
                &FeedLimits::default(),
                &FollowingLimits::default(),
                &PullRequestDetailLimits::default(),
                30,
                Default::default(),
            )
            .await
            .unwrap();
        let collection = match &first.value {
            PageValue::Value { metadata, .. } => metadata_feed_collection(metadata),
            _ => None,
        };
        for (index, &(id, next)) in older_pages.iter().enumerate() {
            self.mock.enqueue(Ok(events(id, next))).await;
            self.mock
                .enqueue(Ok(response(200, r#"[{"id":7,"login":"bob"}]"#)))
                .await;
            session
                .feed_page(
                    PageReadMode::Online,
                    crate::domain::home::FeedSourceCursor {
                        page: index as u32 + 2,
                    },
                    collection,
                    &FeedLimits::default(),
                    &FollowingLimits::default(),
                    &PullRequestDetailLimits::default(),
                    30,
                    &mut Default::default(),
                    Default::default(),
                )
                .await
                .unwrap();
        }
        self.mock.enqueue(Ok(response(200, r#"{"id":10,"name":"repo","owner":{"id":1,"login":"octo"},"visibility":"public","private":false,"default_branch":"main","fork":false,"archived":false,"stargazers_count":0,"forks_count":0,"open_issues_count":0,"size":1,"description":"saved description","html_url":"https://github.com/octo/repo"}"#))).await;
        session
            .repository_descriptions(
                PageReadMode::Online,
                vec![("octo".into(), "repo".into())],
                20,
                Default::default(),
            )
            .await
            .unwrap();
    }

    async fn network_error(&self) {
        self.mock
            .enqueue(Err(MockFailure::Network("offline fixture".into())))
            .await;
    }
}

fn pump(controller: &Entity<crate::app::accounts::Accounts>, cx: &mut VisualTestContext) {
    controller.update(cx, |accounts, cx| accounts.drain_for_test(cx));
    cx.run_until_parked();
}

struct AccountsHolder {
    accounts: Entity<crate::app::accounts::Accounts>,
    page: Option<Entity<HomePage>>,
}

impl gpui::Render for AccountsHolder {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl gpui::IntoElement {
        match &self.page {
            Some(page) => page.clone().into_any_element(),
            None => gpui::div().into_any_element(),
        }
    }
}

fn open_page<'a>(
    fixture: &mut Fixture,
    cx: &'a mut TestAppContext,
) -> (Entity<HomePage>, &'a mut VisualTestContext) {
    open_page_with_navigation(fixture, std::rc::Rc::new(|_, _, _| {}), cx)
}

fn open_page_with_navigation<'a>(
    fixture: &mut Fixture,
    navigation: NavigationSink,
    cx: &'a mut TestAppContext,
) -> (Entity<HomePage>, &'a mut VisualTestContext) {
    setup(cx);
    let runtime = AccountRuntime::new(
        fixture
            .service
            .take()
            .expect("mount consumes the fixture service"),
        fixture.executor.clone(),
    );
    let (holder, cx) = cx.add_window_view(|window, cx| {
        let accounts =
            cx.new(|cx| crate::app::accounts::Accounts::new(Some(Arc::new(runtime)), window, cx));
        cx.set_global(crate::app::AccountsHandle(accounts.clone()));
        AccountsHolder {
            accounts,
            page: None,
        }
    });
    let controller = holder.read_with(cx, |h, _| h.accounts.clone());
    for _ in 0..400 {
        pump(&controller, cx);
        std::thread::sleep(Duration::from_millis(2));
        if cx.update(|_, cx| crate::app::AccountsHandle::services(cx).is_some()) {
            break;
        }
    }
    let page = cx.update_window_entity(&holder, |holder, window, cx| {
        let services = crate::app::AccountsHandle::services(cx);
        let workspace = crate::workspace::Workspace::new(cx);
        let page = cx.new(|cx| {
            HomePage::new(
                workspace.active_id(),
                services,
                1,
                navigation,
                PageAvatars::new(None),
                window,
                cx,
            )
        });
        holder.page = Some(page.clone());
        cx.notify();
        page
    });
    (page, cx)
}

/// Pump the page until `done` holds or a generous deadline passes.
///
/// A wall-clock deadline rather than a fixed iteration count: the shared test binary runs many
/// suites in parallel, so background reads can be starved for a while and a fixed budget would fail
/// a test that is only waiting for its own replies.
fn pump_until(
    page: &Entity<HomePage>,
    cx: &mut VisualTestContext,
    mut done: impl FnMut(&Entity<HomePage>, &mut VisualTestContext) -> bool,
) {
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    loop {
        page.update(cx, |page, cx| page.drain_for_test(cx));
        cx.run_until_parked();
        cx.update(|window, _| window.refresh());
        if done(page, cx) {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the Home page did not reach the expected state: home={:?} feed={:?}",
            page.read_with(cx, |page, cx| page.view.read(cx).home_state().clone()),
            page.read_with(cx, |page, cx| page.view.read(cx).feed_state().clone()),
        );
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn settle(page: &Entity<HomePage>, cx: &mut VisualTestContext) {
    // Deadline-based, not a fixed iteration count: a loaded machine must not fail a test that is
    // only waiting for its own reads to be drained.
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    loop {
        cx.run_until_parked();
        page.update(cx, |page, cx| page.drain_for_test(cx));
        cx.update(|window, _| window.refresh());
        std::thread::sleep(Duration::from_millis(2));
        if page.read_with(cx, |page, cx| page.is_ready_for_test(cx)) {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "HomePage did not settle: home={:?}, feed={:?}",
            page.read_with(cx, |page, cx| page.view.read(cx).home_state().clone()),
            page.read_with(cx, |page, cx| page.view.read(cx).feed_state().clone()),
        );
    }
}

/// Drives the page's drain until `done` holds or a generous deadline passes, so a test waits for a
/// specific state instead of racing a fixed iteration budget on a loaded machine.
fn drive_until(
    page: &Entity<HomePage>,
    cx: &mut VisualTestContext,
    mut done: impl FnMut(&Entity<HomePage>, &mut VisualTestContext) -> bool,
) {
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    loop {
        page.update(cx, |page, cx| page.drain_for_test(cx));
        cx.run_until_parked();
        if done(page, cx) {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the Home page did not reach the expected state: home={:?} feed={:?}",
            page.read_with(cx, |page, cx| page.view.read(cx).home_state().clone()),
            page.read_with(cx, |page, cx| page.view.read(cx).feed_state().clone()),
        );
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn home_title(page: &Entity<HomePage>, cx: &VisualTestContext) -> Option<String> {
    page.read_with(cx, |page, cx| match page.view.read(cx).home_state() {
        PanelState::Ready {
            content: PanelContent::Ready(outcome),
            ..
        } => outcome.items.first().map(|item| item.title.clone()),
        _ => None,
    })
}

fn feed_ids(page: &Entity<HomePage>, cx: &VisualTestContext) -> Vec<String> {
    page.read_with(cx, |page, cx| match page.view.read(cx).feed_state() {
        PanelState::Ready {
            content: PanelContent::Ready(outcome),
            ..
        } => outcome
            .activities
            .iter()
            .map(|item| item.event.id.clone())
            .collect(),
        _ => vec![],
    })
}

/// The Feed ids an offline first-screen read may legitimately settle on.
///
/// A one-item first Feed page is a "short initial page": Home may auto-prefetch the cached
/// continuation page before `settle` returns, so both `["first"]` and `["first", "second"]` are
/// legal results of the same read (LESSONS L015). Anything else — a different order, a duplicate,
/// a foreign id or an extra page — is still a failure. Use [`require_cached_continuation`] when a
/// test needs the continuation to be present.
fn assert_cached_feed_prefix(page: &Entity<HomePage>, cx: &VisualTestContext) {
    let ids = feed_ids(page, cx);
    assert!(
        is_legal_cached_feed_prefix(&ids),
        "an offline first screen may only be a legal ordered prefix, got {ids:?}"
    );
}

/// The shape rule behind [`assert_cached_feed_prefix`], kept pure so it can be unit-tested: only the
/// cached collection's own ordered prefix is legal, and no id may repeat.
fn is_legal_cached_feed_prefix(ids: &[String]) -> bool {
    const CACHED: [&str; 2] = ["first", "second"];
    if ids.is_empty() || ids.len() > CACHED.len() {
        return false;
    }
    if ids.iter().zip(CACHED).any(|(id, expected)| id != expected) {
        return false;
    }
    let mut unique = ids.to_vec();
    unique.sort_unstable();
    unique.dedup();
    unique.len() == ids.len()
}

/// Drives the cached continuation page in when the automatic short-page prefetch has not already
/// delivered it, and returns the settled ids. The final order is still asserted by the caller.
fn require_cached_continuation(page: &Entity<HomePage>, cx: &mut VisualTestContext) -> Vec<String> {
    if feed_ids(page, cx) == ["first"] {
        cx.update_window_entity(page, |page, window, cx| page.load_more_for_test(window, cx));
        pump_until(page, cx, |page, cx| {
            feed_ids(page, cx) == ["first", "second"]
        });
    }
    feed_ids(page, cx)
}

/// The rule must accept exactly the two legal short-page shapes and nothing else, so widening it
/// (or dropping the duplicate check) fails here rather than hiding in a slower integration run.
#[test]
fn only_the_cached_ordered_prefix_is_a_legal_offline_first_screen() {
    let ids = |values: &[&str]| values.iter().map(|v| v.to_string()).collect::<Vec<_>>();
    for legal in [ids(&["first"]), ids(&["first", "second"])] {
        assert!(
            is_legal_cached_feed_prefix(&legal),
            "{legal:?} must be legal"
        );
    }
    for illegal in [
        // An empty Feed is a failed read, not a legal prefix of the cached collection.
        vec![],
        ids(&["second"]),
        ids(&["second", "first"]),
        ids(&["first", "first"]),
        ids(&["first", "second", "third"]),
        ids(&["first", "other"]),
        ids(&["fresh"]),
    ] {
        assert!(
            !is_legal_cached_feed_prefix(&illegal),
            "{illegal:?} must be rejected"
        );
    }
}

#[gpui::test]
fn online_cache_reopens_and_offline_reads_the_same_home_feed_and_older_page(
    cx: &mut TestAppContext,
) {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let mut fixture = runtime.block_on(Fixture::new(true));
    runtime.block_on(fixture.warm());
    let credentials = fixture.credentials.clone();
    let service = fixture.service.take().unwrap();
    let executor = fixture.executor.clone();
    runtime.block_on(async move {
        let _ = service.close().await;
        drop(executor);
    });
    let accounts_directory =
        std::mem::replace(&mut fixture.directory, tempfile::tempdir().unwrap());
    let cache_directory =
        std::mem::replace(&mut fixture.cache_directory, tempfile::tempdir().unwrap());
    drop(fixture);
    // A genuinely reopened account service/cache store replays the persisted pages.
    let store = CacheStore::open(CacheConfig::at(cache_directory.path().to_path_buf())).unwrap();
    let mut fixture = runtime.block_on(Fixture::at(
        accounts_directory,
        cache_directory,
        Some(store),
        credentials,
    ));
    runtime.block_on(async {
        fixture.network_error().await;
        fixture.network_error().await;
    });
    let (page, cx) = open_page(&mut fixture, cx);
    settle(&page, cx);
    for width in [720.0, 1200.0] {
        cx.simulate_resize(gpui::size(gpui::px(width), gpui::px(800.0)));
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        for (panel, historical, retry, slot) in [
            (
                "home-panel",
                "home-historical",
                "home-retry",
                "home-refresh-slot",
            ),
            (
                "feed-panel",
                "feed-historical",
                "feed-retry",
                "feed-refresh-slot",
            ),
        ] {
            let panel = cx.debug_bounds(panel).unwrap();
            let historical = cx.debug_bounds(historical).unwrap();
            let retry = cx.debug_bounds(retry).unwrap();
            assert!(panel.contains(&historical.center()));
            assert!(panel.contains(&retry.center()));
            assert!(cx.debug_bounds(slot).is_none());
        }
    }
    assert_eq!(
        home_title(&page, cx).as_deref(),
        Some("cached home"),
        "home={:?}",
        page.read_with(cx, |page, cx| page.view.read(cx).home_state().clone())
    );
    // The first screen is an ordered prefix of the cached collection; the one-item short page may
    // already have auto-prefetched the cached continuation (LESSONS L015).
    assert_cached_feed_prefix(&page, cx);
    assert!(page.read_with(cx, |page, cx| page.cached_enabled_for_test()
        && page.view.read(cx).provenance(Column::Home).is_some()));
    // The continuation is required here, whether it arrived by prefetch or by this explicit read.
    assert_eq!(require_cached_continuation(&page, cx), ["first", "second"]);
    assert!(page.read_with(cx, |page, cx| {
        page.view.read(cx).provenance(Column::Feed).is_some()
    }));
    assert!(page.read_with(cx, |page, _cx| {
        page.description_for_test("octo/repo").as_deref() == Some("saved description")
    }));
}

#[gpui::test]
fn offline_miss_partial_and_refresh_replacement_are_distinct(cx: &mut TestAppContext) {
    use std::sync::atomic::Ordering::SeqCst;

    let runtime = tokio::runtime::Runtime::new().unwrap();
    let mut fixture = runtime.block_on(Fixture::new(true));
    runtime.block_on(fixture.warm());
    runtime.block_on(async {
        fixture.network_error().await;
        fixture.network_error().await;
    });
    let (page, cx) = open_page(&mut fixture, cx);
    settle(&page, cx);
    // Cached first page remains historical; an uncached page never looks like a normal end.
    // The second page is cached and loads; the third page is missing.
    cx.update_window_entity(&page, |page, window, cx| {
        page.load_more_for_test(window, cx)
    });
    pump_until(&page, cx, |page, cx| {
        feed_ids(page, cx) == ["first", "second"]
    });
    cx.update_window_entity(&page, |page, window, cx| {
        page.load_more_for_test(window, cx)
    });
    pump_until(&page, cx, |page, cx| {
        page.read_with(cx, |page, cx| {
            matches!(
                page.view.read(cx).feed_append_state(),
                FeedAppendState::NotCached { page: 3 }
            )
        })
    });
    assert!(
        page.read_with(cx, |page, cx| matches!(
            page.view.read(cx).feed_append_state(),
            FeedAppendState::NotCached { page: 3 }
        )),
        "actual_state={:?}",
        page.read_with(cx, |page, cx| page
            .view
            .read(cx)
            .feed_append_state()
            .clone())
    );
    // Feed description enrichment can still reach the transport after the Feed retry settles.
    // Hold the next Home search until enrichment returns to exercise this ordering every time.
    fixture.gate.online_responses.store(true, SeqCst);
    fixture.gate.pause_search.store(true, SeqCst);
    let [home_request, feed_request] = page.read_with(cx, |page, _| page.requests);
    cx.update_window_entity(&page, |page, _, cx| page.expire_feed_cooldown_for_test(cx));
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    let retry_feed = cx.debug_bounds("feed-retry").unwrap();
    cx.simulate_click(retry_feed.center(), gpui::Modifiers::none());
    assert_eq!(
        page.read_with(cx, |page, _| page.requests),
        [home_request, feed_request + 1],
        "the Feed retry click must start only a Feed read"
    );
    settle(&page, cx);
    assert_eq!(home_title(&page, cx).as_deref(), Some("cached home"));
    assert_eq!(feed_ids(&page, cx), ["online"]);
    assert!(page.read_with(cx, |page, cx| {
        let view = page.view.read(cx);
        view.provenance(Column::Home).is_some() && view.provenance(Column::Feed).is_none()
    }));

    let retry_home = cx.debug_bounds("home-retry").unwrap();
    cx.simulate_click(retry_home.center(), gpui::Modifiers::none());
    assert_eq!(
        page.read_with(cx, |page, _| page.requests),
        [home_request + 1, feed_request + 1],
        "the Home retry click must start only a Home read"
    );
    pump_until(&page, cx, |page, cx| {
        fixture.gate.search_entered.load(SeqCst)
            && page.read_with(cx, |page, _| {
                page.description_for_test("octo/repo").as_deref() == Some("online description")
            })
    });
    assert_eq!(home_title(&page, cx).as_deref(), Some("cached home"));
    assert_eq!(feed_ids(&page, cx), ["online"]);
    fixture.gate.release_search.notify_one();
    settle(&page, cx);
    assert_eq!(home_title(&page, cx).as_deref(), Some("online only"));
    assert_eq!(feed_ids(&page, cx), ["online"]);
    assert!(page.read_with(cx, |page, cx| {
        let view = page.view.read(cx);
        view.provenance(Column::Home).is_none() && view.provenance(Column::Feed).is_none()
    }));
}

#[gpui::test]
fn authentication_failure_cancellation_and_uncached_pages_are_not_historical_success(
    cx: &mut TestAppContext,
) {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let mut fixture = runtime.block_on(Fixture::new(true));
    runtime.block_on(fixture.warm());
    runtime.block_on(async {
        fixture.mock.enqueue(Ok(response(401, "{}"))).await;
        fixture.mock.enqueue(Ok(response(401, "{}"))).await;
    });
    let (page, cx) = open_page(&mut fixture, cx);
    drive_until(&page, cx, |page, cx| {
        page.read_with(cx, |page, cx| {
            matches!(
                page.view.read(cx).home_state(),
                PanelState::Ready {
                    content: PanelContent::Unavailable { .. },
                    ..
                }
            )
        })
    });
    assert_eq!(home_title(&page, cx), None);
    assert!(
        page.read_with(cx, |page, cx| matches!(
            page.view.read(cx).home_state(),
            PanelState::Ready {
                content: PanelContent::Unavailable { .. },
                ..
            }
        )),
        "state={:?}",
        page.read_with(cx, |page, cx| page.view.read(cx).home_state().clone())
    );

    let mut fixture = runtime.block_on(Fixture::new(true));
    let (page, cx) = open_page(&mut fixture, cx);
    settle(&page, cx);
    assert!(page.read_with(cx, |page, cx| matches!(
        page.view.read(cx).home_state(),
        PanelState::Ready {
            content: PanelContent::Unavailable { message },
            ..
        } if message.contains("not available offline")
    )));

    let mut fixture = runtime.block_on(Fixture::new(true));
    runtime.block_on(fixture.warm());
    let gate = fixture.gate.clone();
    gate.pause_search
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let (page, cx) = open_page(&mut fixture, cx);
    for _ in 0..300 {
        if gate
            .search_entered
            .load(std::sync::atomic::Ordering::SeqCst)
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    page.update(cx, |page, _| {
        if let Some(work) = page.work[0].as_ref() {
            work.source.cancel();
        }
    });
    drive_until(&page, cx, |page, cx| {
        page.read_with(cx, |page, cx| {
            matches!(
                page.view.read(cx).home_state(),
                PanelState::Ready {
                    content: PanelContent::Error(HomeError::GitHub(GitHubError::Cancelled)),
                    ..
                }
            )
        })
    });
    assert_eq!(
        home_title(&page, cx),
        None,
        "cancellation must not fall back to saved Home"
    );
    assert!(page.read_with(cx, |page, cx| matches!(
        page.view.read(cx).home_state(),
        PanelState::Ready {
            content: PanelContent::Error(HomeError::GitHub(GitHubError::Cancelled)),
            ..
        }
    )));

    let mut fixture = runtime.block_on(Fixture::new(true));
    runtime.block_on(fixture.warm());
    let account = fixture.account.clone();
    let (page, cx) = open_page(&mut fixture, cx);
    settle(&page, cx);
    assert_eq!(home_title(&page, cx).as_deref(), Some("cached home"));
    let services = cx
        .update(|_, cx| crate::app::AccountsHandle::services(cx))
        .unwrap();
    runtime
        .block_on(services.accounts().remove_saved(account))
        .unwrap();
    page.update(cx, |page, cx| page.drain_for_test(cx));
    assert_eq!(
        home_title(&page, cx),
        None,
        "account removal clears the displayed copy"
    );
    assert!(page.read_with(cx, |page, cx| matches!(
        page.view.read(cx).home_state(),
        PanelState::Ready {
            content: PanelContent::Unavailable { .. },
            ..
        }
    )));
}

fn open_with_delayed_description<'a>(
    fixture: &mut Fixture,
    cx: &'a mut TestAppContext,
) -> (Entity<HomePage>, &'a mut VisualTestContext) {
    use std::sync::atomic::Ordering::SeqCst;

    let gate = fixture.gate.clone();
    let descriptions = gate.delayed_descriptions.get_or_init(Default::default);
    let (page, cx) = open_page(fixture, cx);
    pump_until(&page, cx, |page, cx| {
        page.read_with(cx, |page, cx| {
            if let PanelState::Ready { content, .. } = page.view.read(cx).feed_state() {
                assert!(
                    matches!(content, PanelContent::Ready(feed) if feed.activities.len() == 1
                        && feed.activities[0].event.id == "first"),
                    "expected the first WatchEvent to demand GET /repos/octo/repo, got {content:?}"
                );
            }
        });
        descriptions.entered.load(SeqCst)
    });
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    assert!(
        cx.debug_bounds("feed-card-0").is_some(),
        "first card is visible"
    );
    assert!(cx.debug_bounds("feed-card-1").is_none(), "page 2 is held");
    assert!(
        cx.debug_bounds("feed-repo-description-0").is_none(),
        "first description is held"
    );
    (page, cx)
}

#[gpui::test]
fn append_keeps_a_delayed_first_page_description(cx: &mut TestAppContext) {
    use std::sync::atomic::Ordering::SeqCst;

    let runtime = tokio::runtime::Runtime::new().unwrap();
    let mut fixture = runtime.block_on(Fixture::new(false));
    let gate = fixture.gate.clone();
    // Force the order that puts Feed ahead of Home at the old FIFO boundary.
    gate.pause_search.store(true, SeqCst);
    let (page, cx) = open_with_delayed_description(&mut fixture, cx);
    page.read_with(cx, |page, cx| {
        assert!(matches!(
            page.view.read(cx).home_state(),
            PanelState::Loading
        ));
    });
    gate.release_search.notify_one();
    let descriptions = gate.delayed_descriptions.get().unwrap();
    descriptions.release_append.notify_one();
    pump_until(&page, cx, |page, cx| {
        home_title(page, cx).as_deref() == Some("online only")
            && page.read_with(cx, |page, _| {
                page.description_for_test("octo/later").is_some()
            })
    });
    assert_eq!(feed_ids(&page, cx), ["first", "second"]);
    page.read_with(cx, |page, _| {
        assert_eq!(
            page.description_for_test("octo/later").as_deref(),
            Some("appended description")
        );
        assert_eq!(page.description_for_test("octo/repo"), None);
        assert!(
            page.feed_enrich_work.values().any(|job| {
                job.repositories.contains("octo/repo") && !job.work.token.is_cancelled()
            }),
            "append must keep the first description batch in flight"
        );
    });
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    assert!(
        cx.debug_bounds("feed-card-1").is_some(),
        "appended card is visible"
    );
    assert!(
        cx.debug_bounds("feed-repo-description-1").is_some(),
        "appended description is visible"
    );
    assert!(
        cx.debug_bounds("feed-repo-description-0").is_none(),
        "first description is still held"
    );

    descriptions.release_first.notify_one();
    pump_until(&page, cx, |page, cx| {
        page.read_with(cx, |page, _| {
            page.description_for_test("octo/repo").is_some()
        })
    });
    assert_eq!(
        page.read_with(cx, |page, _| page.description_for_test("octo/repo"))
            .as_deref(),
        Some("first description")
    );
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    assert!(
        cx.debug_bounds("feed-repo-description-0").is_some(),
        "first description paints after release"
    );
    assert!(
        cx.debug_bounds("feed-repo-description-1").is_some(),
        "appended description remains visible"
    );
}

#[gpui::test]
fn refresh_rejects_a_queued_description_from_the_old_feed(cx: &mut TestAppContext) {
    use std::sync::atomic::Ordering::SeqCst;

    let runtime = tokio::runtime::Runtime::new().unwrap();
    let mut fixture = runtime.block_on(Fixture::new(false));
    let gate = fixture.gate.clone();
    let (page, cx) = open_with_delayed_description(&mut fixture, cx);
    let descriptions = gate.delayed_descriptions.get().unwrap();
    let (inbox, old_epoch) = page.read_with(cx, |page, _| {
        (page.enrich_inbox.clone(), page.feed_append_epoch)
    });
    descriptions.release_first.notify_one();
    // Let the real background reply cross the transport boundary, but keep it queued until
    // refresh has changed the collection. A cancelled transport read wouldn't exercise drain.
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    loop {
        if let Some(reply) = inbox.lock().unwrap().front() {
            assert_eq!(reply.append_epoch, old_epoch);
            let result = reply
                .result
                .as_ref()
                .expect("released description must reach the inbox");
            assert_eq!(
                result
                    .descriptions
                    .get("octo/repo")
                    .and_then(|value| value.as_deref()),
                Some("first description")
            );
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "released GET /repos/octo/repo did not enqueue a reply before refresh"
        );
        std::thread::sleep(Duration::from_millis(2));
    }

    gate.refreshed.store(true, SeqCst);
    cx.update_window_entity(&page, |page, window, cx| {
        page.refresh_for_test(Column::Feed, window, cx)
    });
    cx.run_until_parked();
    page.update(cx, |page, cx| {
        assert_ne!(
            page.feed_append_epoch, old_epoch,
            "refresh must replace the Feed collection"
        );
        page.drain_for_test(cx);
        assert!(
            inbox.lock().unwrap().is_empty(),
            "drain must consume the queued old batch"
        );
        assert_eq!(
            page.description_for_test("octo/repo"),
            None,
            "refresh must reject the consumed old batch"
        );
    });
    pump_until(&page, cx, |page, cx| feed_ids(page, cx) == ["refreshed"]);
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    assert!(
        cx.debug_bounds("feed-card-0").is_some(),
        "replacement card is visible"
    );
    assert!(
        cx.debug_bounds("feed-repo-description-0").is_none(),
        "replacement card cannot show the old description"
    );

    descriptions.release_refreshed.notify_one();
    pump_until(&page, cx, |page, cx| {
        page.read_with(cx, |page, _| {
            page.description_for_test("octo/repo").is_some()
        })
    });
    assert_eq!(
        page.read_with(cx, |page, _| page.description_for_test("octo/repo"))
            .as_deref(),
        Some("refreshed description")
    );
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    assert!(
        cx.debug_bounds("feed-repo-description-0").is_some(),
        "replacement description paints after release"
    );
}

#[gpui::test]
fn offline_filtered_empty_first_page_continues_to_merged_pr_and_read_more_routes_internally(
    cx: &mut TestAppContext,
) {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let mut fixture = runtime.block_on(Fixture::new(true));
    let long_body = "Detailed offline summary word ".repeat(12);
    runtime.block_on(async {
        let store = fixture.store();
        let scope = store.saved_account(fixture.account.clone()).unwrap();
        let session = CachedPageReadSession::new(fixture.service.as_ref().unwrap().page_session().unwrap(), store, scope).unwrap();
        fixture.mock.enqueue(Ok(response(200, &home("partial home")))).await;
        session.home(PageReadMode::Online, None, &HomeSearchLimits::default(), Default::default()).await.unwrap();
        let mut empty = response(200, &serde_json::json!([{
            "id": "noise", "type": "PushEvent",
            "actor": {"id": 7, "login": "bob", "avatar_url": null},
            "repo": {"id": 10, "name": "octo/repo", "url": "https://api.github.com/repos/octo/repo"},
            "payload": {"ref": "refs/heads/main", "before": "a", "head": "b", "size": 1},
            "created_at": "2026-10-28T09:00:00Z"
        }]).to_string());
        empty.headers.push(("link".into(), "<https://api.github.com/users/octo/received_events?per_page=100&page=2>; rel=\"next\"".into()));
        fixture.mock.enqueue(Ok(empty)).await;
        fixture.mock.enqueue(Ok(response(200, r#"[{"id":7,"login":"bob"},{"id":8,"login":"carol"}]"#))).await;
        let first = session.feed(PageReadMode::Online, &FeedLimits::default(), &FollowingLimits::default(), &PullRequestDetailLimits::default(), 30, Default::default()).await.unwrap();
        let collection = match &first.value {
            PageValue::Value { metadata, .. } => metadata_feed_collection(metadata),
            _ => None,
        };
        fixture.mock.enqueue(Ok(response(200, &serde_json::json!([{
            "id": "merged-pr", "type": "PullRequestEvent",
            "actor": {"id": 7, "login": "bob", "avatar_url": null},
            "repo": {"id": 10, "name": "octo/repo", "url": "https://api.github.com/repos/octo/repo"},
            "payload": {"action": "merged", "number": 44, "pull_request": {"url": "https://api.github.com/repos/octo/repo/pulls/44", "id": 500, "number": 44, "head": {"ref": "f", "sha": "1"}, "base": {"ref": "main", "sha": "2"}}},
            "created_at": "2026-10-28T08:00:00Z"
        }]).to_string()))).await;
        fixture.mock.enqueue(Ok(response(200, r#"[{"id":7,"login":"bob"},{"id":8,"login":"carol"}]"#))).await;
        fixture.mock.enqueue(Ok(response(200, &serde_json::json!({
            "id": 500, "number": 44, "state": "closed", "merged": true,
            "title": "Offline merged pull request", "html_url": "https://github.com/octo/repo/pull/44",
            "user": {"id": 8, "login": "carol", "avatar_url": null}, "body": long_body
        }).to_string()))).await;
        session.feed_page(PageReadMode::Online, crate::domain::home::FeedSourceCursor { page: 2 }, collection, &FeedLimits::default(), &FollowingLimits::default(), &PullRequestDetailLimits::default(), 30, &mut Default::default(), Default::default()).await.unwrap();
    });
    let navigated = Arc::new(std::sync::Mutex::new(Vec::new()));
    let sink_routes = navigated.clone();
    let (page, cx) = open_page_with_navigation(
        &mut fixture,
        std::rc::Rc::new(move |action, _, _| {
            if let PageNavigation::Open(route) = action {
                sink_routes.lock().unwrap().push(route);
            }
        }),
        cx,
    );
    settle(&page, cx);
    pump_until(&page, cx, |page, cx| feed_ids(page, cx) == ["merged-pr"]);
    assert_eq!(
        feed_ids(&page, cx),
        ["merged-pr"],
        "filtered-empty page automatically loads page 2"
    );
    assert!(page.read_with(cx, |page, cx| {
        page.view.read(cx).provenance(Column::Feed).is_some()
    }));
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let read_more = cx
        .debug_bounds("feed-pr-read-more-0")
        .expect("offline merged PR Read more control");
    cx.simulate_click(read_more.center(), gpui::Modifiers::none());
    cx.run_until_parked();
    assert_eq!(
        *navigated.lock().unwrap(),
        vec![Route::PullRequest {
            namespace: "octo".into(),
            name: "repo".into(),
            number: 44
        }]
    );
}

// Coordinator acceptance: exercise current credentials with a quarantined private cache.
#[tokio::test]
async fn acceptance_valid_replacement_pat_keeps_home_online() {
    let fixture = Fixture::new(true).await;
    let service = fixture.service.as_ref().unwrap();
    fixture
        .mock
        .enqueue(Ok(response(200, r#"{"id":1,"login":"octo"}"#)))
        .await;
    service
        .replace(
            fixture.account.clone(),
            Pat::from_str("synthetic-replacement"),
        )
        .await
        .unwrap();
    let session = service.page_session().unwrap();
    assert!(session.verify());
    let store = fixture.store();
    let scope = store.saved_account(fixture.account.clone()).unwrap();
    let cached = CachedPageReadSession::new(session.clone(), store, scope).unwrap();
    fixture
        .mock
        .enqueue(Ok(response(200, &home("fresh after PAT replacement"))))
        .await;
    let result = read_home(
        session.clone(),
        Some(cached),
        "acceptance".into(),
        Default::default(),
    )
    .await;
    // A control read proves this is cache quarantine, not an expired credential/network failure.
    if result.is_err() {
        let online = session
            .home(None, &HomeSearchLimits::default(), Default::default())
            .await
            .unwrap();
        assert_eq!(online.value.items[0].title, "fresh after PAT replacement");
    }
    assert!(
        result.is_ok(),
        "current verified PAT must retain online Home access; actual={:?}",
        result.err()
    );
}

#[tokio::test]
async fn acceptance_valid_replacement_pat_keeps_feed_online() {
    let fixture = Fixture::new(true).await;
    let service = fixture.service.as_ref().unwrap();
    fixture
        .mock
        .enqueue(Ok(response(200, r#"{"id":1,"login":"octo"}"#)))
        .await;
    service
        .replace(
            fixture.account.clone(),
            Pat::from_str("synthetic-replacement"),
        )
        .await
        .unwrap();
    let session = service.page_session().unwrap();
    let store = fixture.store();
    let scope = store.saved_account(fixture.account.clone()).unwrap();
    let cached = CachedPageReadSession::new(session.clone(), store, scope).unwrap();
    fixture
        .mock
        .enqueue(Ok(events("fresh after replacement", None)))
        .await;
    fixture
        .mock
        .enqueue(Ok(response(200, r#"[{"id":7,"login":"bob"}]"#)))
        .await;
    let result = read_feed(
        session.clone(),
        Some(cached),
        "acceptance".into(),
        Default::default(),
    )
    .await;
    if result.is_err() {
        let online = session
            .feed(
                &FeedLimits::default(),
                &FollowingLimits::default(),
                &PullRequestDetailLimits::default(),
                30,
                Default::default(),
            )
            .await
            .unwrap();
        assert_eq!(online.value.activities.len(), 1);
    }
    assert!(
        result.is_ok(),
        "current verified PAT must retain online Feed access; actual={:?}",
        result.err()
    );
}

#[tokio::test]
async fn online_feed_continuation_survives_cache_failure_after_replacement() {
    let fixture = Fixture::new(true).await;
    fixture.warm().await;
    let service = fixture.service.as_ref().unwrap();
    fixture
        .mock
        .enqueue(Ok(response(200, r#"{"id":1,"login":"octo"}"#)))
        .await;
    service
        .replace(
            fixture.account.clone(),
            Pat::from_str("synthetic-replacement"),
        )
        .await
        .unwrap();
    let session = service.page_session().unwrap();
    let store = fixture.store();
    let scope = store.saved_account(fixture.account.clone()).unwrap();
    let cached = CachedPageReadSession::new(session.clone(), store, scope).unwrap();
    fixture.mock.enqueue(Ok(events("first", Some(2)))).await;
    fixture
        .mock
        .enqueue(Ok(response(200, r#"[{"id":7,"login":"bob"}]"#)))
        .await;
    let first = read_feed(
        session.clone(),
        Some(cached.clone()),
        "continuation".into(),
        Default::default(),
    )
    .await
    .unwrap()
    .unwrap();
    let next = first.value.next_page.unwrap();
    fixture.mock.enqueue(Ok(events("second", None))).await;
    fixture
        .mock
        .enqueue(Ok(response(200, r#"[{"id":7,"login":"bob"}]"#)))
        .await;
    let mut seen = Default::default();
    let page = session
        .feed_page(
            next,
            &FeedLimits::default(),
            &FollowingLimits::default(),
            &PullRequestDetailLimits::default(),
            30,
            &mut seen,
            Default::default(),
        )
        .await
        .unwrap();
    assert_eq!(page.value.activities.len(), 1);
    assert_eq!(page.value.activities[0].event.id, "second");
}

#[gpui::test]
fn acceptance_confirmed_revocation_clears_already_rendered_home(cx: &mut TestAppContext) {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let mut fixture = runtime.block_on(Fixture::new(true));
    runtime.block_on(fixture.warm());
    runtime.block_on(async {
        // Exactly one failed first-page read per column; extra scripted failures
        // would otherwise be consumed by the recovery refresh below.
        fixture.network_error().await;
        fixture.network_error().await;
    });
    let store = fixture.store();
    let scope = store.saved_account(fixture.account.clone()).unwrap();
    let (page, cx) = open_page(&mut fixture, cx);
    settle(&page, cx);
    assert_eq!(home_title(&page, cx).as_deref(), Some("cached home"));
    // The cached collection also contains its continuation; a loaded executor
    // can restore it before this sample. Both cached items must be revocable.
    let rendered = feed_ids(&page, cx);
    assert!(
        rendered == ["first"] || rendered == ["first", "second"],
        "only the warmed collection may render: {rendered:?}"
    );
    let context = page.read_with(cx, |page, _| {
        page.session.as_ref().unwrap().context().clone()
    });
    let (generation, selection, authorization) = page.read_with(cx, |page, _| {
        (
            page.generation,
            page.selection,
            page.cache_authorization.clone(),
        )
    });
    store.revoke_repository(&scope, Some(10)).unwrap();
    assert!(
        page.read_with(cx, |page, _| page.session.as_ref().unwrap().verify()),
        "repository revocation does not revoke the whole account"
    );
    for _ in 0..5 {
        page.update(cx, |page, cx| page.drain_for_test(cx));
        cx.run_until_parked();
    }
    assert_eq!(
        home_title(&page, cx),
        None,
        "the existing rendered aggregate must be cleared after confirmed repository revocation"
    );
    assert!(feed_ids(&page, cx).is_empty());
    assert!(page.read_with(cx, |page, _| page.feed_repo_descriptions.is_empty()));
    assert!(page.read_with(cx, |page, _| {
        page.cache_authorization
            .as_ref()
            .is_none_or(|authorization| !authorization.is_current())
    }));
    page.update(cx, |page, cx| page.drain_for_test(cx));
    assert_eq!(home_title(&page, cx), None);
    page.update(cx, |page, cx| {
        let auth = authorization.clone();
        page.apply_append(
            AppendReply {
                generation,
                append_epoch: page.feed_append_epoch,
                selection,
                authorization: auth.clone(),
                context: context.clone(),
                result: Ok((
                    FeedOutcome {
                        activities: Vec::new(),
                        etag: None,
                        poll_interval_seconds: None,
                        next_page: None,
                        readiness: crate::domain::home::FeedReadiness::Complete,
                    },
                    Default::default(),
                    ReadSource::Historical {
                        partition: scope.partition().to_string(),
                        collection: None,
                    },
                )),
            },
            cx,
        );
        page.apply_enrichment(
            EnrichReply {
                generation,
                append_epoch: page.feed_append_epoch,
                selection,
                authorization,
                context,
                request: 1,
                result: Ok(EnrichmentResult {
                    descriptions: [("octo/repo".into(), Some("revoked description".into()))].into(),
                    cache_partition: Some(scope.partition().to_string()),
                }),
            },
            cx,
        );
    });
    assert_eq!(home_title(&page, cx), None);
    assert!(feed_ids(&page, cx).is_empty());
    assert_eq!(
        page.read_with(cx, |page, _| page.description_for_test("octo/repo")),
        None,
        "late append and enrichment must not resurrect revoked content"
    );
    runtime.block_on(async {
        fixture
            .mock
            .enqueue(Ok(response(200, &home("recovered online"))))
            .await;
        fixture.mock.enqueue(Ok(events("recovered", None))).await;
        fixture
            .mock
            .enqueue(Ok(response(200, r#"[{"id":7,"login":"bob"}]"#)))
            .await;
    });
    cx.update_window_entity(&page, |page, window, cx| {
        page.refresh_for_test(Column::Home, window, cx);
    });
    cx.run_until_parked();
    settle(&page, cx);
    assert_eq!(
        home_title(&page, cx).as_deref(),
        Some("recovered online"),
        "cache-only invalidation must keep an online recovery path"
    );
    assert!(page.read_with(cx, |page, cx| {
        page.view.read(cx).provenance(Column::Home).is_none()
    }));
}

#[tokio::test]
async fn operational_cache_failure_degrades_to_online_without_unlocking_old_snapshots() {
    let fixture = Fixture::new(true).await;
    // Simulate the failure at the existing cache boundary, not by deleting a
    // live SQLite database (Windows correctly locks it against that deletion).
    assert!(matches!(
        cache_failure(PageCacheError::Cache(crate::storage::cache::CacheError::Io)),
        CachedReadFailure::UncachedOnline
    ));
    let store = fixture.store();
    let scope = store.saved_account(fixture.account.clone()).unwrap();
    let session = fixture.service.as_ref().unwrap().page_session().unwrap();
    let cached = CachedPageReadSession::new(session.clone(), store, scope).unwrap();
    fixture
        .mock
        .enqueue(Ok(response(200, &home("cache failed but online works"))))
        .await;
    let result = read_home(
        session,
        Some(cached),
        "operational-failure".into(),
        Default::default(),
    )
    .await
    .unwrap();
    assert_eq!(
        result.unwrap().value.items[0].title,
        "cache failed but online works"
    );
}

#[tokio::test]
async fn replacement_pat_rejection_never_replays_the_quarantined_snapshot() {
    let fixture = Fixture::new(true).await;
    fixture.warm().await;
    let service = fixture.service.as_ref().unwrap();
    fixture
        .mock
        .enqueue(Ok(response(200, r#"{"id":1,"login":"octo"}"#)))
        .await;
    service
        .replace(
            fixture.account.clone(),
            Pat::from_str("synthetic-replacement"),
        )
        .await
        .unwrap();
    let session = service.page_session().unwrap();
    let store = fixture.store();
    let scope = store.saved_account(fixture.account.clone()).unwrap();
    let cached = CachedPageReadSession::new(session.clone(), store, scope).unwrap();
    fixture.mock.enqueue(Ok(response(401, "{}"))).await;
    let result = read_home(
        session,
        Some(cached),
        "rejected-replacement".into(),
        Default::default(),
    )
    .await;
    assert!(matches!(
        result,
        Err(HomeError::GitHub(GitHubError::Unauthorized))
    ));
}

#[gpui::test]
fn acceptance_cold_start_without_network_revalidation_replays_saved_home(cx: &mut TestAppContext) {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let mut fixture = runtime.block_on(Fixture::new(true));
    runtime.block_on(fixture.warm());
    runtime.block_on(async {
        let old = fixture.service.take().unwrap();
        old.close().await.unwrap();
        drop(old);
        let store = fixture.store.take().unwrap();
        drop(store);
        let reopened_store = CacheStore::open(CacheConfig::at(
            fixture.cache_directory.path().to_path_buf(),
        ))
        .unwrap();
        let client = Arc::new(GitHubClient::new(
            GitHubConfig::default(),
            fixture.mock.clone(),
        ));
        let reopened = AccountService::open_with_cache(
            AccountDatabaseConfig::at(fixture.directory.path().join("accounts.sqlite3")),
            fixture.credentials.clone(),
            client,
            fixture.executor.clone(),
            reopened_store.clone(),
        )
        .await
        .unwrap();
        assert_eq!(
            reopened.active_summary().unwrap().authorization,
            crate::domain::account::AuthorizationState::PendingVerification
        );
        fixture.service = Some(reopened);
        fixture.store = Some(reopened_store);
        for _ in 0..6 {
            fixture.network_error().await;
        }
    });
    let (page, cx) = open_page(&mut fixture, cx);
    settle(&page, cx);
    assert_eq!(home_title(&page, cx).as_deref(), Some("cached home"));
    // Same offline first-screen shape as the reopened-cache test: a legal ordered prefix, never a
    // repeat or a foreign order.
    assert_cached_feed_prefix(&page, cx);
    assert!(page.read_with(cx, |page, cx| {
        page.view.read(cx).provenance(Column::Home).is_some()
    }));
}

#[gpui::test]
fn acceptance_replaced_first_page_never_appends_older_generation_continuation_offline(
    cx: &mut TestAppContext,
) {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let mut fixture = runtime.block_on(Fixture::new(true));
    // 1. Warm two pages under generation A
    runtime.block_on(fixture.warm());
    // 2. Online: replace only page one with a fresh snapshot (starts generation B)
    runtime.block_on(async {
        let store = fixture.store();
        let scope = store.saved_account(fixture.account.clone()).unwrap();
        let session = CachedPageReadSession::new(
            fixture.service.as_ref().unwrap().page_session().unwrap(),
            store,
            scope,
        )
        .unwrap();
        fixture
            .mock
            .enqueue(Ok(events("fresh-first-b", Some(2))))
            .await;
        fixture
            .mock
            .enqueue(Ok(response(200, r#"[{"id":7,"login":"bob"}]"#)))
            .await;
        session
            .feed(
                PageReadMode::Online,
                &FeedLimits::default(),
                &FollowingLimits::default(),
                &PullRequestDetailLimits::default(),
                30,
                Default::default(),
            )
            .await
            .unwrap();
    });
    // 3. Reopen account service + cache store offline without network
    runtime.block_on(async {
        let old = fixture.service.take().unwrap();
        old.close().await.unwrap();
        drop(old);
        let store = fixture.store.take().unwrap();
        drop(store);
        let reopened_store = CacheStore::open(CacheConfig::at(
            fixture.cache_directory.path().to_path_buf(),
        ))
        .unwrap();
        let client = Arc::new(GitHubClient::new(
            GitHubConfig::default(),
            fixture.mock.clone(),
        ));
        let reopened = AccountService::open_with_cache(
            AccountDatabaseConfig::at(fixture.directory.path().join("accounts.sqlite3")),
            fixture.credentials.clone(),
            client,
            fixture.executor.clone(),
            reopened_store.clone(),
        )
        .await
        .unwrap();
        fixture.service = Some(reopened);
        fixture.store = Some(reopened_store);
        for _ in 0..6 {
            fixture.network_error().await;
        }
    });
    // 4. Mount HomePage offline: page 1 shows fresh-first-b (generation B)
    let (page, cx) = open_page(&mut fixture, cx);
    settle(&page, cx);
    assert_eq!(feed_ids(&page, cx), ["fresh-first-b"]);
    // 5. Append page 2: the cached page 2 belonged to generation A, not B.
    // It must NOT append "second" (from generation A) to "fresh-first-b"!
    cx.update_window_entity(&page, |page, window, cx| {
        page.load_more_for_test(window, cx);
    });
    pump_until(&page, cx, |page, cx| {
        page.read_with(cx, |page, cx| {
            matches!(
                page.view.read(cx).feed_append_state(),
                FeedAppendState::NotCached { page: 2 }
            )
        })
    });
    assert_eq!(
        feed_ids(&page, cx),
        ["fresh-first-b"],
        "older generation continuation must never be appended to replaced first page"
    );
    assert!(
        page.read_with(cx, |page, cx| matches!(
            page.view.read(cx).feed_append_state(),
            FeedAppendState::NotCached { page: 2 }
        )),
        "incompatible continuation must be reported as not cached, actual={:?}",
        page.read_with(cx, |page, cx| page
            .view
            .read(cx)
            .feed_append_state()
            .clone())
    );
}

#[gpui::test]
fn no_cache_binding_keeps_the_original_online_path(cx: &mut TestAppContext) {
    assert_no_cache_online_path(cx, false);
}

#[gpui::test]
fn no_cache_binding_reads_feed_before_home(cx: &mut TestAppContext) {
    assert_no_cache_online_path(cx, true);
}

fn assert_no_cache_online_path(cx: &mut TestAppContext, feed_first: bool) {
    use std::sync::atomic::Ordering::SeqCst;

    let runtime = tokio::runtime::Runtime::new().unwrap();
    let mut fixture = runtime.block_on(Fixture::new(false));
    fixture.gate.online_responses.store(true, SeqCst);
    fixture.gate.pause_search.store(feed_first, SeqCst);
    fixture.gate.pause_events.store(!feed_first, SeqCst);
    let (page, cx) = open_page(&mut fixture, cx);
    // Complete one column while the other is held at its transport boundary.
    // Both orders use the real concurrent HomePage with no cache binding.
    for _ in 0..400 {
        cx.run_until_parked();
        page.update(cx, |page, cx| page.drain_for_test(cx));
        if page.read_with(cx, |page, cx| {
            let view = page.view.read(cx);
            if feed_first {
                matches!(view.feed_state(), PanelState::Ready { .. })
            } else {
                matches!(view.home_state(), PanelState::Ready { .. })
            }
        }) {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    page.read_with(cx, |page, cx| {
        let view = page.view.read(cx);
        if feed_first {
            assert!(matches!(view.feed_state(), PanelState::Ready { .. }));
            assert!(matches!(view.home_state(), PanelState::Loading));
        } else {
            assert!(matches!(view.home_state(), PanelState::Ready { .. }));
            assert!(matches!(view.feed_state(), PanelState::Loading));
        }
    });
    fixture.gate.release_columns();
    settle(&page, cx);
    assert_eq!(
        home_title(&page, cx).as_deref(),
        Some("online only"),
        "state={:?}",
        page.read_with(cx, |page, cx| page.view.read(cx).home_state().clone())
    );
    assert_eq!(feed_ids(&page, cx), ["online"]);
    assert!(!page.read_with(cx, |page, _| page.cached_enabled_for_test()));
}

/// Cache-first Home/Feed: a readable persisted snapshot paints before the online read finishes, and
/// then the network result replaces it. Both columns are held at their transport boundary, so the
/// displayed activity can only have come from the snapshot.
#[gpui::test]
fn cached_home_and_feed_paint_before_the_network_read_finishes_then_are_replaced(
    cx: &mut TestAppContext,
) {
    use std::sync::atomic::Ordering::SeqCst;

    let runtime = tokio::runtime::Runtime::new().unwrap();
    let mut fixture = runtime.block_on(Fixture::new(true));
    runtime.block_on(fixture.warm());
    // Genuinely reopen the account service and the store: the paint may only come from disk.
    let credentials = fixture.credentials.clone();
    let service = fixture.service.take().unwrap();
    let executor = fixture.executor.clone();
    runtime.block_on(async move {
        let _ = service.close().await;
        drop(executor);
    });
    let accounts_directory =
        std::mem::replace(&mut fixture.directory, tempfile::tempdir().unwrap());
    let cache_directory =
        std::mem::replace(&mut fixture.cache_directory, tempfile::tempdir().unwrap());
    drop(fixture);
    let store = CacheStore::open(CacheConfig::at(cache_directory.path().to_path_buf())).unwrap();
    let mut fixture = runtime.block_on(Fixture::at(
        accounts_directory,
        cache_directory,
        Some(store),
        credentials,
    ));
    // Both network reads are held before their response, so neither can complete yet.
    fixture.gate.online_responses.store(true, SeqCst);
    fixture.gate.pause_search.store(true, SeqCst);
    fixture.gate.pause_events.store(true, SeqCst);
    let (page, cx) = open_page(&mut fixture, cx);

    // Drain only the snapshot half: content must appear with the online read still pending.
    drive_until(&page, cx, |page, cx| {
        home_title(page, cx).as_deref() == Some("cached home") && feed_ids(page, cx) == ["first"]
    });
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    assert!(cx.debug_bounds("home-historical").is_none());
    assert!(cx.debug_bounds("feed-historical").is_none());
    assert!(cx.debug_bounds("home-refresh-spinner").is_some());
    assert!(cx.debug_bounds("feed-refresh-spinner").is_some());
    assert!(cx.debug_bounds("feed-append-loading").is_none());
    page.read_with(cx, |page, cx| {
        let view = page.view.read(cx);
        assert!(view.provenance(Column::Home).is_some());
        assert!(view.provenance(Column::Feed).is_some());
        assert!(page.feed_next_page.is_some());
        assert!(!view.feed_can_load_more());
        assert_eq!(view.feed_append_state(), &FeedAppendState::Idle);
        assert!(
            page.work[0].is_some() && page.work[1].is_some(),
            "the online reads still own their columns"
        );
    });

    // Release the network: the fresh result replaces the snapshot in both columns.
    fixture.gate.release_columns();
    settle(&page, cx);
    assert!(cx.debug_bounds("home-refresh-spinner").is_none());
    assert!(cx.debug_bounds("feed-refresh-spinner").is_none());
    assert_eq!(
        home_title(&page, cx).as_deref(),
        Some("online only"),
        "state={:?}",
        page.read_with(cx, |page, cx| page.view.read(cx).home_state().clone())
    );
    assert_eq!(feed_ids(&page, cx), ["online"]);
    page.read_with(cx, |page, cx| {
        assert!(page.view.read(cx).provenance(Column::Home).is_none());
        assert!(page.view.read(cx).provenance(Column::Feed).is_none());
    });
}

/// Cache-first ordering: a cache reply that arrives after the network already published must never
/// roll the column back, even when both belong to the same request.
#[gpui::test]
fn a_late_cached_reply_never_rolls_back_a_newer_network_value(cx: &mut TestAppContext) {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let mut fixture = runtime.block_on(Fixture::new(true));
    runtime.block_on(fixture.warm());
    fixture
        .gate
        .online_responses
        .store(true, std::sync::atomic::Ordering::SeqCst);
    // Build the very snapshot a slow cache read would have produced for this request, before the
    // page consumes the fixture's service handle.
    let (cached_value, cached_metadata, partition) = runtime.block_on(async {
        let store = fixture.store();
        let scope = store.saved_account(fixture.account.clone()).unwrap();
        let partition = scope.partition().to_string();
        let session = CachedPageReadSession::new(
            fixture.service.as_ref().unwrap().page_session().unwrap(),
            store,
            scope,
        )
        .unwrap();
        let cached = session
            .home(
                PageReadMode::Offline,
                None,
                &HomeSearchLimits::default(),
                Default::default(),
            )
            .await
            .unwrap();
        match cached.value {
            PageValue::Value {
                value,
                metadata,
                origin,
            } => {
                assert_eq!(origin, PageOrigin::HistoricalSnapshot);
                (value, metadata, partition)
            }
            PageValue::Miss(reason) => panic!("the warmed snapshot must be readable: {reason:?}"),
        }
    });
    let read = CachedRead {
        value: cached_value,
        source: ReadSource::Historical {
            partition,
            collection: None,
        },
        metadata: Some(cached_metadata),
    };
    let (page, cx) = open_page(&mut fixture, cx);
    settle(&page, cx);
    assert_eq!(home_title(&page, cx).as_deref(), Some("online only"));
    assert_eq!(feed_ids(&page, cx), ["online"]);
    page.update(cx, |page, cx| {
        let context = page.session.as_ref().unwrap().context().clone();
        let request = page.requests[0];
        page.inbox.lock().expect("home inbox").push_back(Reply {
            generation: page.generation,
            column: Column::Home,
            request,
            selection: page.selection,
            authorization: page.cache_authorization.clone(),
            context,
            preliminary: true,
            result: ColumnResult::Home(Ok(Some(read))),
        });
        page.drain_for_test(cx);
    });
    assert_eq!(
        home_title(&page, cx).as_deref(),
        Some("online only"),
        "a late cache completion must not replace newer network content"
    );
    page.read_with(cx, |page, cx| {
        assert!(page.view.read(cx).provenance(Column::Home).is_none());
    });
}

/// Regression (review finding): two successful network reads both carry the same ordering mark, so a
/// later refresh must still reach the view. Suppressing it would freeze Home on the first online
/// result until the page is rebound.
#[gpui::test]
fn a_second_network_refresh_replaces_the_first_network_result(cx: &mut TestAppContext) {
    use std::sync::atomic::Ordering::SeqCst;

    let runtime = tokio::runtime::Runtime::new().unwrap();
    let mut fixture = runtime.block_on(Fixture::new(true));
    fixture.gate.online_responses.store(true, SeqCst);
    let (page, cx) = open_page(&mut fixture, cx);
    settle(&page, cx);
    assert_eq!(home_title(&page, cx).as_deref(), Some("online only"));

    // A second online read with different content, still from the network.
    fixture.gate.refreshed.store(true, SeqCst);
    cx.update_window_entity(&page, |page, window, cx| {
        page.refresh_for_test(Column::Home, window, cx)
    });
    drive_until(&page, cx, |page, cx| {
        home_title(page, cx).as_deref() == Some("online refreshed")
    });
}

#[gpui::test]
fn offline_feed_refresh_releases_the_cancelled_append(cx: &mut TestAppContext) {
    use std::sync::atomic::Ordering::SeqCst;

    let runtime = tokio::runtime::Runtime::new().unwrap();
    let mut fixture = runtime.block_on(Fixture::new(true));
    runtime.block_on(async {
        fixture
            .warm_with_feed_pages(&[("second", Some(3)), ("third", None)])
            .await;
        fixture.network_error().await;
        fixture.network_error().await;
    });
    let (page, cx) = open_page(&mut fixture, cx);
    cx.simulate_resize(gpui::size(gpui::px(800.0), gpui::px(180.0)));
    // Step the reads independently so a drain never consumes the held page-three reply.
    drive_until(&page, cx, |page, cx| {
        feed_ids(page, cx) == ["first"] && page.read_with(cx, |page, _| page.work[1].is_none())
    });
    cx.update_window_entity(&page, |page, window, cx| {
        page.load_more_for_test(window, cx);
    });
    drive_until(&page, cx, |page, cx| {
        feed_ids(page, cx) == ["first", "second"]
    });
    let (inbox, token, published, refresh_inbox) =
        cx.update_window_entity(&page, |page, window, cx| {
            page.load_more_for_test(window, cx);
            page.view
                .update(cx, |view, cx| view.select(Column::Feed, 1, window, cx));
            (
                page.append_inbox.clone(),
                page.feed_append.as_ref().unwrap().token.clone(),
                page.published[1].clone(),
                page.inbox.clone(),
            )
        });
    assert!(matches!(published, PublishMark::Historical { .. }));
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    assert!(cx.debug_bounds("feed-append-loading").is_some());
    let offset = page.read_with(cx, |page, cx| page.view.read(cx).offset(Column::Feed));
    assert!(
        offset.y < gpui::px(0.0),
        "the reader is scrolled into the Feed"
    );
    // Keep the successful cache read pending at the foreground boundary, as a response could
    // already be queued when refresh cancels its owner. Deliver it after the next append starts.
    let deadline = Instant::now() + Duration::from_secs(30);
    let late_reply = loop {
        if let Some(reply) = inbox.lock().unwrap().pop_front() {
            break reply;
        }
        assert!(Instant::now() < deadline, "page three did not reply");
        std::thread::sleep(Duration::from_millis(2));
    };
    assert!(late_reply.result.is_ok());

    fixture.gate.pause_events.store(true, SeqCst);
    runtime.block_on(fixture.network_error());
    cx.update_window_entity(&page, |page, window, cx| {
        page.refresh_for_test(Column::Feed, window, cx);
    });
    drive_until(&page, cx, |_, _| fixture.gate.events_entered.load(SeqCst));
    assert!(token.is_cancelled());
    assert_eq!(feed_ids(&page, cx), ["first", "second"]);
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    assert!(cx.debug_bounds("feed-append-loading").is_none());
    fixture.gate.release_events.notify_one();
    let deadline = Instant::now() + Duration::from_secs(30);
    while !refresh_inbox
        .lock()
        .unwrap()
        .iter()
        .any(|reply| reply.column == Column::Feed && !reply.preliminary)
    {
        assert!(Instant::now() < deadline, "Feed refresh did not reply");
        std::thread::sleep(Duration::from_millis(2));
    }
    // Check the settled fallback before the next render can start a new append.
    page.update(cx, |page, cx| {
        page.drain_for_test(cx);
        let view = page.view.read(cx);
        assert_eq!(page.published[1], published);
        assert_eq!(page.feed_next_page.map(|cursor| cursor.page), Some(3));
        assert!(
            view.feed_can_load_more(),
            "cancelled append must release the footer"
        );
        assert_eq!(view.offset(Column::Feed), offset);
        assert_eq!(view.selected(Column::Feed), Some(1));
    });
    assert_eq!(feed_ids(&page, cx), ["first", "second"]);

    // A real render emits the continuation. An old reply must leave its work slot and loading
    // state alone, and the current reply must add the retained cursor's page exactly once.
    cx.update(|window, cx| {
        let _ = window.draw(cx);
        let _ = window.draw(cx);
    });
    cx.run_until_parked();
    page.update(cx, |page, cx| {
        assert!(page.feed_append.is_some());
        page.apply_append(late_reply, cx);
        assert!(page.feed_append.is_some());
        assert_eq!(
            page.view.read(cx).feed_append_state(),
            &FeedAppendState::Loading
        );
    });
    let deadline = Instant::now() + Duration::from_secs(30);
    while fixture.executor.in_flight() != 0 {
        assert!(
            Instant::now() < deadline,
            "replacement append did not finish"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(inbox.lock().unwrap().len(), 1, "one new append completed");
    page.update(cx, |page, cx| page.drain_for_test(cx));
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    assert!(cx.debug_bounds("feed-append-loading").is_none());
    assert_eq!(feed_ids(&page, cx), ["first", "second", "third"]);
    page.read_with(cx, |page, cx| {
        assert!(page.feed_append.is_none());
        assert!(page.feed_next_page.is_none());
        assert!(!page.view.read(cx).feed_can_load_more());
    });
}

/// A network failure after the snapshot painted keeps the readable cached content with its honest
/// saved marker instead of turning into an empty or failed column.
#[gpui::test]
fn network_failure_after_the_cached_paint_keeps_the_readable_snapshot(cx: &mut TestAppContext) {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let mut fixture = runtime.block_on(Fixture::new(true));
    runtime.block_on(fixture.warm());
    runtime.block_on(async {
        fixture.network_error().await;
        fixture.network_error().await;
    });
    let (page, cx) = open_page(&mut fixture, cx);
    settle(&page, cx);
    assert_eq!(
        home_title(&page, cx).as_deref(),
        Some("cached home"),
        "state={:?}",
        page.read_with(cx, |page, cx| page.view.read(cx).home_state().clone())
    );
    assert_cached_feed_prefix(&page, cx);
    page.read_with(cx, |page, cx| {
        assert!(page.view.read(cx).provenance(Column::Home).is_some());
        assert!(page.view.read(cx).provenance(Column::Feed).is_some());
        assert!(page.work[0].is_none() && page.work[1].is_none());
    });
}

/// A cache miss preserves ordinary online loading: nothing is published from the cache half and the
/// column only becomes Ready when the network answers.
#[gpui::test]
fn a_cache_miss_keeps_the_ordinary_online_loading_path(cx: &mut TestAppContext) {
    use std::sync::atomic::Ordering::SeqCst;

    let runtime = tokio::runtime::Runtime::new().unwrap();
    let mut fixture = runtime.block_on(Fixture::new(true));
    fixture.gate.online_responses.store(true, SeqCst);
    fixture.gate.pause_search.store(true, SeqCst);
    fixture.gate.pause_events.store(true, SeqCst);
    let (page, cx) = open_page(&mut fixture, cx);
    drive_until(&page, cx, |_, _| {
        fixture.gate.search_entered.load(SeqCst) && fixture.gate.events_entered.load(SeqCst)
    });
    page.read_with(cx, |page, cx| {
        assert!(matches!(
            page.view.read(cx).home_state(),
            PanelState::Loading
        ));
        assert!(matches!(
            page.view.read(cx).feed_state(),
            PanelState::Loading
        ));
    });
    fixture.gate.release_columns();
    settle(&page, cx);
    assert_eq!(home_title(&page, cx).as_deref(), Some("online only"));
    assert_eq!(feed_ids(&page, cx), ["online"]);
}

/// A corrupt snapshot is not a successful empty page: the cache half stays silent and the online
/// read still fills the columns.
#[gpui::test]
fn a_corrupt_snapshot_does_not_fabricate_an_empty_page(cx: &mut TestAppContext) {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let mut fixture = runtime.block_on(Fixture::new(true));
    runtime.block_on(fixture.warm());
    // Replace the stored Home representation with bytes that cannot be decoded.
    runtime.block_on(async {
        let store = fixture.store();
        let scope = store.saved_account(fixture.account.clone()).unwrap();
        let config = GitHubConfig::default();
        let key = crate::storage::cache::CacheKey::mutable(
            None,
            true,
            "home-open-involves",
            &serde_json::json!({
                "login": "octo",
                "parameters": ["None", format!("{:?}", HomeSearchLimits::default())],
                "base": config.base_url,
                "accept": config.accept,
                "api": config.api_version,
                "partial": false,
            })
            .to_string(),
            "page-response-set-v1",
            1,
        )
        .unwrap();
        let ticket = store.begin_write(&scope, &key).unwrap();
        store
            .put(
                ticket,
                b"{not a snapshot",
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
    });
    fixture
        .gate
        .online_responses
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let (page, cx) = open_page(&mut fixture, cx);
    settle(&page, cx);
    assert_eq!(home_title(&page, cx).as_deref(), Some("online only"));
    assert_eq!(feed_ids(&page, cx), ["online"]);
    page.read_with(cx, |page, cx| {
        assert!(page.view.read(cx).provenance(Column::Home).is_none());
        assert!(page.view.read(cx).provenance(Column::Feed).is_none());
    });
}

/// Host-level Home Issue/PR navigation: the row identity, not its title, decides the destination.
///
/// Four rows share the same pull-request/issue numbering on purpose: Issue #7 and Pull request #7 in
/// `octo/repo`, Issue #7 in `other/repo`, and Issue #8. Each activation must address exactly its own
/// row, and the same target must reuse one tab instead of opening duplicates.
#[gpui::test]
fn home_work_item_rows_navigate_by_identity_and_reuse_one_tab(cx: &mut TestAppContext) {
    use std::sync::atomic::Ordering::SeqCst;

    let runtime = tokio::runtime::Runtime::new().unwrap();
    let mut fixture = runtime.block_on(Fixture::new(false));
    fixture.gate.online_responses.store(true, SeqCst);
    fixture.gate.work_item_list.store(true, SeqCst);
    let navigated = Arc::new(std::sync::Mutex::new(Vec::new()));
    let sink_routes = navigated.clone();
    let (page, cx) = open_page_with_navigation(
        &mut fixture,
        std::rc::Rc::new(move |action, _, _| {
            if let PageNavigation::Open(route) = action {
                sink_routes.lock().unwrap().push(route);
            }
        }),
        cx,
    );
    settle(&page, cx);
    let items = page.read_with(cx, |page, cx| match page.view.read(cx).home_state() {
        PanelState::Ready {
            content: PanelContent::Ready(outcome),
            ..
        } => outcome
            .items
            .iter()
            .map(|item| (item.title.clone(), item.id))
            .collect::<Vec<_>>(),
        other => panic!("expected a ready Home outcome, got {other:?}"),
    });
    assert_eq!(
        items
            .iter()
            .map(|(title, _)| title.as_str())
            .collect::<Vec<_>>(),
        [
            "Issue seven in repo",
            // Deliberately the same text as the issue above: the displayed title cannot be what
            // separates the two destinations.
            "Issue seven in repo",
            "Issue seven in other",
            "Issue eight in repo",
        ]
    );
    // The rows are still four different work items: the identical titles do not collapse them.
    let ids: Vec<u64> = items.iter().map(|(_, id)| *id).collect();
    assert_eq!(ids.len(), 4);
    let mut unique = ids.clone();
    unique.sort_unstable();
    unique.dedup();
    assert_eq!(unique.len(), 4, "each row keeps its own stable id: {ids:?}");

    // Activate rows by addressable identity, the same action the row's title, icon and number
    // emit. The two kinds share the same pull-request/issue number on purpose.
    for index in 0..4 {
        let action = page.read_with(cx, |page, cx| page.view.read(cx).work_item_action(index));
        let action = action.expect("a row identity for the requested index");
        cx.update_window_entity(&page, |page, window, cx| {
            page.action(action, window, cx);
        });
        cx.run_until_parked();
    }
    assert_eq!(
        *navigated.lock().unwrap(),
        vec![
            Route::Issue {
                namespace: "octo".into(),
                name: "repo".into(),
                number: 7,
            },
            Route::PullRequest {
                namespace: "octo".into(),
                name: "repo".into(),
                number: 7,
            },
            Route::Issue {
                namespace: "other".into(),
                name: "repo".into(),
                number: 7,
            },
            Route::Issue {
                namespace: "octo".into(),
                name: "repo".into(),
                number: 8,
            },
        ],
        "each row opens its own kind, repository and number; nothing shares one tab"
    );
}

/// The same target is one destination: activating the pull request row twice must not produce two
/// different routes or drop the repository/kind distinction. The workspace reuse itself is covered
/// by the Shell composition suite; here we pin the route a repeated activation asks for.
#[gpui::test]
fn repeated_home_work_item_activation_requests_the_same_route(cx: &mut TestAppContext) {
    use std::sync::atomic::Ordering::SeqCst;

    let runtime = tokio::runtime::Runtime::new().unwrap();
    let mut fixture = runtime.block_on(Fixture::new(false));
    fixture.gate.online_responses.store(true, SeqCst);
    fixture.gate.work_item_list.store(true, SeqCst);
    let navigated = Arc::new(std::sync::Mutex::new(Vec::new()));
    let sink_routes = navigated.clone();
    let (page, cx) = open_page_with_navigation(
        &mut fixture,
        std::rc::Rc::new(move |action, _, _| {
            if let PageNavigation::Open(route) = action {
                sink_routes.lock().unwrap().push(route);
            }
        }),
        cx,
    );
    settle(&page, cx);
    let pull_request = page
        .read_with(cx, |page, cx| page.view.read(cx).work_item_action(1))
        .expect("the pull request row");
    for _ in 0..2 {
        cx.update_window_entity(&page, |page, window, cx| {
            page.action(pull_request.clone(), window, cx);
        });
        cx.run_until_parked();
    }
    let routes = navigated.lock().unwrap().clone();
    assert_eq!(routes.len(), 2);
    assert_eq!(routes[0], routes[1]);
    assert_eq!(
        routes[0],
        Route::PullRequest {
            namespace: "octo".into(),
            name: "repo".into(),
            number: 7,
        }
    );
}

/// A hidden Home must not navigate for a deferred row activation: closing or switching away from the
/// tab retires the page, and the action can still be delivered after that.
#[gpui::test]
fn a_hidden_home_drops_work_item_navigation(cx: &mut TestAppContext) {
    use std::sync::atomic::Ordering::SeqCst;

    let runtime = tokio::runtime::Runtime::new().unwrap();
    let mut fixture = runtime.block_on(Fixture::new(false));
    fixture.gate.online_responses.store(true, SeqCst);
    fixture.gate.work_item_list.store(true, SeqCst);
    let navigated = Arc::new(std::sync::Mutex::new(Vec::new()));
    let sink_routes = navigated.clone();
    let (page, cx) = open_page_with_navigation(
        &mut fixture,
        std::rc::Rc::new(move |action, _, _| {
            if let PageNavigation::Open(route) = action {
                sink_routes.lock().unwrap().push(route);
            }
        }),
        cx,
    );
    settle(&page, cx);
    let pull_request = page
        .read_with(cx, |page, cx| page.view.read(cx).work_item_action(1))
        .expect("the pull request row");
    page.update(cx, |page, cx| page.set_active(false, cx));
    cx.update_window_entity(&page, |page, window, cx| {
        page.action(pull_request, window, cx);
    });
    cx.run_until_parked();
    assert!(
        navigated.lock().unwrap().is_empty(),
        "an inactive Home must not navigate"
    );
}

/// An action emitted from a row the page no longer shows (a replaced snapshot) must not navigate.
#[gpui::test]
fn a_stale_home_row_does_not_navigate(cx: &mut TestAppContext) {
    use std::sync::atomic::Ordering::SeqCst;

    let runtime = tokio::runtime::Runtime::new().unwrap();
    let mut fixture = runtime.block_on(Fixture::new(false));
    fixture.gate.online_responses.store(true, SeqCst);
    fixture.gate.work_item_list.store(true, SeqCst);
    let navigated = Arc::new(std::sync::Mutex::new(Vec::new()));
    let sink_routes = navigated.clone();
    let (page, cx) = open_page_with_navigation(
        &mut fixture,
        std::rc::Rc::new(move |action, _, _| {
            if let PageNavigation::Open(route) = action {
                sink_routes.lock().unwrap().push(route);
            }
        }),
        cx,
    );
    settle(&page, cx);
    let pull_request = page
        .read_with(cx, |page, cx| page.view.read(cx).work_item_action(1))
        .expect("the pull request row");

    // Publish a replacement Home snapshot that no longer contains that row.
    let binding = page.read_with(cx, |page, _| page.binding.clone());
    let generation = page.read_with(cx, |page, _| page.generation);
    let replacement = crate::domain::home::HomeSearchOutcome {
        items: vec![crate::domain::home::HomeItem {
            id: 9100,
            draft: false,
            metadata: Default::default(),
            kind: crate::domain::home::HomeItemKind::Issue,
            number: 100,
            title: "Replacement issue".into(),
            html_url: String::new(),
            state: "open".into(),
            updated_at: "2026-10-29T00:00:00Z".into(),
            repository: crate::domain::home::HomeRepositoryRef {
                owner: "octo".into(),
                name: "repo".into(),
            },
        }],
        total_count: 1,
        incomplete_results: false,
        readiness: crate::domain::home::HomeReadiness::Complete,
    };
    page.update(cx, |page, cx| {
        assert!(page.view.update(cx, |view, cx| view.apply_home(
            &binding,
            generation,
            replacement,
            cx
        )));
    });
    cx.run_until_parked();

    cx.update_window_entity(&page, |page, window, cx| {
        page.action(pull_request, window, cx);
    });
    cx.run_until_parked();
    assert!(
        navigated.lock().unwrap().is_empty(),
        "a row missing from the current snapshot must not navigate"
    );
}

/// The route Home emits for a row is the same resource identity the workspace reuses. Opening it
/// twice keeps one Issue/PR tab, and the same number in another repository or the other kind stays a
/// separate destination.
#[gpui::test]
fn the_emitted_work_item_route_reuses_one_workspace_tab(cx: &mut TestAppContext) {
    cx.update(|cx| {
        let mut workspace = crate::workspace::Workspace::new(cx);
        let pull_request = Route::PullRequest {
            namespace: "octo".into(),
            name: "repo".into(),
            number: 7,
        };
        let first = match workspace.open(pull_request.clone(), cx) {
            crate::workspace::OpenResult::Opened(id) => id,
            other => panic!("expected a new tab, got {other:?}"),
        };
        assert_eq!(
            workspace.open(pull_request, cx),
            crate::workspace::OpenResult::Activated(first)
        );
        // Same number, different repository and different kind: neither may collide with the PR tab.
        let other_repository = workspace.open(
            Route::PullRequest {
                namespace: "other".into(),
                name: "repo".into(),
                number: 7,
            },
            cx,
        );
        assert!(matches!(
            other_repository,
            crate::workspace::OpenResult::Opened(_)
        ));
        // A case-only alias of the same repository is the same resource.
        let alias = workspace.open(
            Route::PullRequest {
                namespace: "Octo".into(),
                name: "REPO".into(),
                number: 7,
            },
            cx,
        );
        assert_eq!(alias, crate::workspace::OpenResult::Activated(first));
        assert_eq!(
            workspace.sessions().len(),
            3,
            "Home + octo/repo #7 + other/repo #7"
        );
    });
}

/// Leaving Home and returning keeps the same page instance's selection and scroll, and the row it
/// shows can still navigate: an ordinary tab switch is not a rebind.
#[gpui::test]
fn returning_to_home_keeps_the_selected_row_navigable(cx: &mut TestAppContext) {
    use std::sync::atomic::Ordering::SeqCst;

    let runtime = tokio::runtime::Runtime::new().unwrap();
    let mut fixture = runtime.block_on(Fixture::new(false));
    fixture.gate.online_responses.store(true, SeqCst);
    fixture.gate.work_item_list.store(true, SeqCst);
    let navigated = Arc::new(std::sync::Mutex::new(Vec::new()));
    let sink_routes = navigated.clone();
    let (page, cx) = open_page_with_navigation(
        &mut fixture,
        std::rc::Rc::new(move |action, _, _| {
            if let PageNavigation::Open(route) = action {
                sink_routes.lock().unwrap().push(route);
            }
        }),
        cx,
    );
    settle(&page, cx);
    // Select the pull-request row through the real pointer/keyboard selection path.
    cx.update_window_entity(&page, |page, window, cx| {
        page.view
            .update(cx, |view, cx| view.select(Column::Home, 1, window, cx));
    });
    cx.run_until_parked();
    let before = page.read_with(cx, |page, cx| {
        (
            page.view.read(cx).selected(Column::Home),
            page.view.read(cx).offset(Column::Home),
        )
    });
    assert_eq!(before.0, Some(1));

    page.update(cx, |page, cx| page.set_active(false, cx));
    page.update(cx, |page, cx| page.set_active(true, cx));
    cx.run_until_parked();
    let after = page.read_with(cx, |page, cx| {
        (
            page.view.read(cx).is_active(),
            page.view.read(cx).selected(Column::Home),
            page.view.read(cx).offset(Column::Home),
        )
    });
    assert!(after.0, "returning marks the page active again");
    assert_eq!(after.1, before.0, "returning keeps the selected row");
    assert_eq!(after.2, before.1, "returning keeps the scroll offset");

    let pull_request = page
        .read_with(cx, |page, cx| page.view.read(cx).work_item_action(1))
        .expect("the pull request row");
    cx.update_window_entity(&page, |page, window, cx| {
        page.action(pull_request, window, cx);
    });
    cx.run_until_parked();
    assert_eq!(
        *navigated.lock().unwrap(),
        vec![Route::PullRequest {
            namespace: "octo".into(),
            name: "repo".into(),
            number: 7,
        }],
        "the retained row still addresses its own resource after a tab switch"
    );
}

/// Keyboard activation from the focused Home list goes through the same host mapping: Down selects
/// the Pull request row and Enter emits exactly that row's destination. This is the real list
/// keyboard path (focus handle + native key events), not a synthetic click on the title control.
#[gpui::test]
fn keyboard_activation_opens_the_rows_own_destination(cx: &mut TestAppContext) {
    use std::sync::atomic::Ordering::SeqCst;

    let runtime = tokio::runtime::Runtime::new().unwrap();
    let mut fixture = runtime.block_on(Fixture::new(false));
    fixture.gate.online_responses.store(true, SeqCst);
    fixture.gate.work_item_list.store(true, SeqCst);
    let navigated = Arc::new(std::sync::Mutex::new(Vec::new()));
    let sink_routes = navigated.clone();
    let (page, cx) = open_page_with_navigation(
        &mut fixture,
        std::rc::Rc::new(move |action, _, _| {
            if let PageNavigation::Open(route) = action {
                sink_routes.lock().unwrap().push(route);
            }
        }),
        cx,
    );
    settle(&page, cx);
    cx.update_window_entity(&page, |page, window, cx| {
        page.view
            .update(cx, |view, cx| view.select(Column::Home, 0, window, cx));
    });
    cx.run_until_parked();
    // "down" moves from the Issue to the Pull request that shares its title, repository and number.
    cx.simulate_keystrokes("down");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(
        *navigated.lock().unwrap(),
        vec![Route::PullRequest {
            namespace: "octo".into(),
            name: "repo".into(),
            number: 7,
        }],
        "Enter on the selected Pull request row opens its own destination once"
    );
    assert_eq!(
        page.read_with(cx, |page, cx| page.view.read(cx).selected(Column::Home)),
        Some(1),
        "the keyboard selection stayed on the activated row"
    );
}
