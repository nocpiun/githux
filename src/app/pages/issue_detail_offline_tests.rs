use super::*;
use crate::app::accounts::runtime::open_accounts_with_cache;
use crate::auth::token::Pat;
use crate::network::cancel::CancellationToken;
use crate::storage::cache::{CacheConfig, CacheStore};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use tokio::sync::Semaphore;

struct IssueTransport {
    base: PageTransport,
    offline: AtomicBool,
    refreshed: AtomicBool,
    hold_body: AtomicBool,
    hold_timeline: AtomicBool,
    page_three_attempts: AtomicUsize,
    release: Semaphore,
    release_timeline: Semaphore,
}

impl IssueTransport {
    fn new() -> Self {
        Self {
            base: PageTransport::default(),
            offline: AtomicBool::new(false),
            refreshed: AtomicBool::new(false),
            hold_body: AtomicBool::new(false),
            hold_timeline: AtomicBool::new(false),
            page_three_attempts: AtomicUsize::new(0),
            release: Semaphore::new(0),
            release_timeline: Semaphore::new(0),
        }
    }
}

impl Transport for IssueTransport {
    fn execute_bounded<'a>(
        &'a self,
        request: HttpRequest,
        cancel: CancellationToken,
        max: usize,
    ) -> std::pin::Pin<Box<dyn Future<Output = Result<HttpResponse, TransportError>> + Send + 'a>>
    {
        Box::pin(async move {
            let response = self.execute(request, cancel).await?;
            if response.body.len() > max {
                return Err(TransportError::ResponseTooLarge { limit: max });
            }
            Ok(response)
        })
    }

    fn execute<'a>(
        &'a self,
        request: HttpRequest,
        cancel: CancellationToken,
    ) -> std::pin::Pin<Box<dyn Future<Output = Result<HttpResponse, TransportError>> + Send + 'a>>
    {
        Box::pin(async move {
            let url = request.url.clone();
            if url.contains("/demo/issues/21/timeline?per_page=30&page=3") {
                self.page_three_attempts.fetch_add(1, Ordering::Relaxed);
                return Ok(json(503, serde_json::json!({})));
            }
            if self.hold_body.load(Ordering::Acquire) && url.ends_with("/demo/issues/21") {
                tokio::select! {
                    permit = self.release.acquire() => permit.unwrap().forget(),
                    _ = cancel.clone().cancelled() => return Err(TransportError::Cancelled),
                }
            }
            if self.offline.load(Ordering::Acquire) {
                return Err(TransportError::Network {
                    message: "synthetic offline".into(),
                });
            }
            if url.ends_with("/graphql")
                && request
                    .body
                    .as_deref()
                    .is_some_and(|body| body.contains("query IssueStatusMetadata"))
            {
                let status = serde_json::json!({ "id": "IS_todo", "name": "Todo", "category": { "key": "planned" } });
                return Ok(json(
                    200,
                    serde_json::json!({"data":{"repository":{
                        "planningStatuses": { "nodes": [status] },
                        "issue": { "id": "I_issue_21", "number": 21, "status": status,
                            "viewerCanSetStatus": true, "viewerCanClose": false, "viewerCanReopen": false }
                    }}}),
                ));
            }
            if url.contains("/demo/issues/21/timeline")
                && self.hold_timeline.load(Ordering::Acquire)
            {
                tokio::select! {
                    permit = self.release_timeline.acquire() => permit.unwrap().forget(),
                    _ = cancel.clone().cancelled() => return Err(TransportError::Cancelled),
                }
            }
            if self.refreshed.load(Ordering::Acquire) && url.contains("/demo/issues/21/timeline") {
                assert!(url.ends_with("&page=1"));
                return Ok(json(
                    200,
                    serde_json::json!([{
                        "event": "commented",
                        "id": 401, "body": "Replacement comment", "created_at": "2026-11-20T00:00:00Z",
                        "updated_at": "2026-11-20T00:00:00Z"
                    }]),
                ));
            }
            let mut response = self.base.execute(request, cancel).await?;
            if url.contains("/demo/issues/21/timeline") && url.ends_with("&page=2") {
                response.headers.push(("link".into(), "<https://api.github.com/repos/alice/demo/issues/21/timeline?per_page=30&page=3>; rel=\"next\"".into()));
            }
            Ok(response)
        })
    }
}

fn mount(
    cx: &mut TestAppContext,
    runtime: Arc<AccountRuntime>,
) -> (Entity<Shell>, &mut VisualTestContext) {
    let (shell, cx) = cx.add_window_view(|window, cx| {
        let controller = cx.new(|cx| Accounts::new(Some(runtime), window, cx));
        cx.set_global(AccountsHandle(controller));
        Shell::new(window, cx)
    });
    cx.simulate_resize(gpui::size(gpui::px(1400.), gpui::px(1100.)));
    let controller = cx.read(AccountsHandle::get).unwrap();
    wait_until(&controller, cx, |accounts| {
        accounts.snapshot().active.is_some()
    });
    navigate(&shell, cx, "demo");
    (shell, cx)
}

fn navigate(shell: &Entity<Shell>, cx: &mut VisualTestContext, repo: &str) {
    cx.update_window_entity(shell, |shell, window, cx| {
        shell.navigate(
            Route::Issue {
                namespace: "alice".into(),
                name: repo.into(),
                number: 21,
            },
            window,
            cx,
        );
    });
}

fn assert_page_order(view: &mut VisualTestContext) {
    let rows = [
        "issue-event-labeled-labeled:311",
        "issue-comment-301",
        "issue-event-cross-referenced-page-1-2",
        "issue-event-assigned-assigned:312",
        "issue-comment-302",
    ];
    let positions = rows.map(|row| {
        view.debug_bounds(row)
            .unwrap_or_else(|| panic!("missing {row}"))
            .top()
    });
    assert!(
        positions.windows(2).all(|pair| pair[0] < pair[1]),
        "unexpected event order: {positions:?}"
    );
    assert_reaction_order(
        view,
        &[
            "issue-detail-body-reaction-thumbs-up",
            "issue-detail-body-reaction-thumbs-down",
            "issue-detail-body-reaction-laugh",
            "issue-detail-body-reaction-hooray",
            "issue-detail-body-reaction-confused",
            "issue-detail-body-reaction-heart",
            "issue-detail-body-reaction-rocket",
            "issue-detail-body-reaction-eyes",
        ],
    );
    assert_reaction_order(
        view,
        &[
            "issue-comment-301-reaction-laugh",
            "issue-comment-301-reaction-heart",
        ],
    );
    assert_reaction_order(
        view,
        &[
            "issue-comment-302-reaction-thumbs-up",
            "issue-comment-302-reaction-rocket",
        ],
    );
    assert!(
        view.debug_bounds("issue-comment-301-login").is_some(),
        "the original user remains on a repeated comment ID"
    );
    // The shared capsule geometry is verified where readers see it: a small
    // comment count and the body's `u64::MAX` count both keep the emoji and
    // number inside one centred pill.
    assert_reaction_pill_layout(
        view,
        "issue-comment-301-reaction-heart",
        "issue-comment-301-reaction-heart-emoji",
        "issue-comment-301-reaction-heart-count",
    );
    assert_reaction_pill_layout(
        view,
        "issue-detail-body-reaction-thumbs-up",
        "issue-detail-body-reaction-thumbs-up-emoji",
        "issue-detail-body-reaction-thumbs-up-count",
    );
}

fn assert_activity_loader(view: &mut VisualTestContext, last: &'static str, loader: &'static str) {
    wait_for_bounds(view, loader);
    let spinner = view.debug_bounds(loader).unwrap();
    let last = view.debug_bounds(last).unwrap();
    assert!(
        spinner.top() > last.bottom(),
        "{spinner:?} must follow {last:?}"
    );
    let divider = view.debug_bounds("detail-timeline-separator").unwrap();
    let rail = view
        .debug_bounds("issue-event-labeled-labeled:311-rail-top")
        .unwrap();
    assert!(
        (rail.top() - divider.bottom()).abs() <= gpui::px(1.),
        "{rail:?} must attach to {divider:?}"
    );
}

#[gpui::test]
fn issue_detail_reopens_two_read_pages_and_retries_from_page_one(cx: &mut TestAppContext) {
    setup(cx);
    let temp = tempfile::tempdir().unwrap();
    let clock = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let credentials = Arc::new(InMemoryCredentialStore::new());
    let transport = Arc::new(IssueTransport::new());
    let store = CacheStore::open(CacheConfig::at(temp.path().join("cache"))).unwrap();
    let open = || {
        let executor = Arc::new(BackgroundExecutor::new(4));
        let accounts = clock
            .block_on(open_accounts_with_cache(
                AccountDatabaseConfig::at(temp.path().join("accounts.sqlite3")),
                credentials.clone(),
                Arc::new(GitHubClient::new(
                    GitHubConfig::default(),
                    transport.clone(),
                )),
                executor.clone(),
                Ok(store.clone()),
            ))
            .unwrap();
        Arc::new(AccountRuntime::new(accounts, executor))
    };
    let online = open();
    clock
        .block_on(
            online
                .accounts
                .login(Pat::from_str("synthetic-issue-reader")),
        )
        .unwrap();
    transport.hold_timeline.store(true, Ordering::Release);
    let (shell, view) = mount(cx, online.clone());
    view.simulate_resize(gpui::size(gpui::px(1400.), gpui::px(420.)));
    wait_for_bounds(view, "compact-loading-Loading activity");
    assert!(view.debug_bounds("issue-comment-301").is_none());
    assert!(view.debug_bounds("issue-detail-empty-comments").is_none());

    view.update(|window, _| window.activate_window());
    wait_for_bounds(view, "issue-detail-status-trigger");
    let trigger = view.debug_bounds("issue-detail-state").unwrap();
    view.simulate_click(trigger.center(), gpui::Modifiers::none());
    wait_for_bounds(view, "issue-detail-status-menu");
    view.simulate_keystrokes("secondary-k");
    view.run_until_parked();
    assert!(shell.read_with(view, |shell, _| shell.palette_open()));
    view.simulate_keystrokes("escape");
    view.run_until_parked();
    assert!(!shell.read_with(view, |shell, _| shell.palette_open()));
    assert!(view.debug_bounds("issue-detail-status-menu").is_none());

    transport.release_timeline.add_permits(1);
    wait_for_bounds(view, "issue-comment-301");
    scroll_detail(view, "issue-detail-viewport", -10_000.0);
    assert_activity_loader(
        view,
        "issue-event-cross-referenced-page-1-2",
        "compact-loading-Loading more activity",
    );
    transport.release_timeline.add_permits(1);
    wait_for_bounds(view, "issue-comment-302");
    transport.hold_timeline.store(false, Ordering::Release);
    assert_page_order(view);
    view.update_window_entity(&shell, |_, window, _| window.remove_window());
    clock.block_on(online.accounts.close()).unwrap();
    drop(online);

    transport.offline.store(true, Ordering::Release);
    transport.hold_body.store(true, Ordering::Release);
    let reopened = open();
    let (shell, view) = mount(cx, reopened.clone());
    wait_for_bounds(view, "issue-detail-body");
    wait_for_bounds(view, "issue-comment-302");
    assert_page_order(view);
    assert!(view.debug_bounds("issue-comment-301").is_some());
    scroll_detail(view, "issue-detail-viewport", -10_000.0);
    assert!(view.debug_bounds("issue-detail-comments-partial").is_none());
    assert!(view.debug_bounds("issue-detail-comments-cached").is_none());
    assert!(view.debug_bounds("issue-detail-cached-badge").is_none());
    transport.release.add_permits(1);
    wait_for_bounds(view, "issue-detail-cached-badge");
    wait_for_bounds(view, "issue-detail-comments-cached");
    assert!(view.debug_bounds("issue-detail-comments-partial").is_some());
    assert!(view.debug_bounds("issue-comment-302").is_some());

    for width in [760.0, 1200.0] {
        view.simulate_resize(gpui::size(gpui::px(width), gpui::px(800.0)));
        wait_for_bounds(view, "tab-refresh");
        let summary_retry = view.debug_bounds("issue-detail-cache-retry").unwrap();
        let comments_retry = view.debug_bounds("issue-detail-comments-retry").unwrap();
        assert!(summary_retry.right() <= gpui::px(width));
        assert!(comments_retry.right() <= gpui::px(width));
    }

    assert_eq!(transport.page_three_attempts.load(Ordering::Relaxed), 0);
    transport.refreshed.store(true, Ordering::Release);
    transport.hold_timeline.store(true, Ordering::Release);
    transport.offline.store(false, Ordering::Release);
    let retry = view.debug_bounds("issue-detail-cache-retry").unwrap();
    view.simulate_click(retry.center(), gpui::Modifiers::none());
    wait_for_bounds(view, "issue-detail-refreshing");
    assert!(view.debug_bounds("issue-detail-body").is_some());
    assert!(view.debug_bounds("issue-comment-302").is_some());
    assert!(view.debug_bounds("issue-detail-comments-cached").is_none());
    assert!(view.debug_bounds("issue-detail-cached-badge").is_none());
    transport.release.add_permits(1);
    assert_activity_loader(
        view,
        "issue-comment-302",
        "compact-loading-Loading activity",
    );
    assert!(view.debug_bounds("issue-detail-refreshing").is_none());
    transport.release_timeline.add_permits(1);
    wait_for_bounds(view, "issue-comment-401");
    transport.hold_timeline.store(false, Ordering::Release);
    assert!(
        view.debug_bounds("compact-loading-Loading activity")
            .is_none()
    );
    assert!(view.debug_bounds("issue-comment-301").is_none());
    assert!(view.debug_bounds("issue-comment-302").is_none());
    assert!(
        view.debug_bounds("issue-event-assigned-assigned:312")
            .is_none()
    );
    assert!(view.debug_bounds("issue-comment-401-reactions").is_none());
    assert!(view.debug_bounds("issue-detail-comments-partial").is_none());

    transport.offline.store(true, Ordering::Release);
    navigate(&shell, view, "other");
    wait_for_bounds(view, "issue-detail-error-failed");
    assert!(view.debug_bounds("issue-detail-body").is_none());
    assert!(view.debug_bounds("issue-comment-401").is_none());

    navigate(&shell, view, "demo");
    wait_for_bounds(view, "issue-comment-401");
    let repos = reopened.accounts.repo_service();
    let cache = repos.cache(repos.session().unwrap().context()).unwrap();
    cache
        .store()
        .revoke_repository(cache.scope(), Some(10))
        .unwrap();
    wait_for_bounds(view, "issue-detail-error-permission");
    assert!(view.debug_bounds("issue-detail-body").is_none());
    assert!(view.debug_bounds("issue-comment-401").is_none());
    clock.block_on(reopened.accounts.close()).unwrap();
}
