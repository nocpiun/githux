use super::*;
use crate::app::accounts::runtime::open_accounts_with_cache;
use crate::auth::token::Pat;
use crate::network::cancel::CancellationToken;
use crate::storage::cache::{CacheConfig, CacheStore};
use std::sync::atomic::{AtomicU8, AtomicUsize, Ordering};
use tokio::sync::Semaphore;

const ONLINE: u8 = 0;
const OFFLINE: u8 = 1;
const UPDATED: u8 = 2;
const DENIED: u8 = 3;
const NO_STORE_FAILURE: u8 = 4;
const TIMELINE_DENIED: u8 = 5;

fn no_store_failure() -> HttpResponse {
    let mut response = json(503, serde_json::json!({}));
    response
        .headers
        .push(("cache-control".into(), "private, no-store".into()));
    response
}

struct ConversationTransport {
    base: PageTransport,
    mode: AtomicU8,
    page_four_attempts: AtomicUsize,
    release_body: Semaphore,
}

impl ConversationTransport {
    fn new() -> Self {
        Self {
            base: PageTransport::default(),
            mode: AtomicU8::new(ONLINE),
            page_four_attempts: AtomicUsize::new(0),
            release_body: Semaphore::new(0),
        }
    }
}

impl Transport for ConversationTransport {
    fn execute_bounded<'a>(
        &'a self,
        request: HttpRequest,
        cancel: CancellationToken,
        max_body_bytes: usize,
    ) -> std::pin::Pin<Box<dyn Future<Output = Result<HttpResponse, TransportError>> + Send + 'a>>
    {
        Box::pin(async move {
            let response = self.execute(request, cancel).await?;
            if response.body.len() > max_body_bytes {
                return Err(TransportError::ResponseTooLarge {
                    limit: max_body_bytes,
                });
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
            let mode = self.mode.load(Ordering::Acquire);
            let offline = || TransportError::Network {
                message: "synthetic offline".into(),
            };
            if request
                .body
                .as_ref()
                .is_some_and(|body| body.contains("query PRConversation"))
            {
                if matches!(mode, OFFLINE | UPDATED | DENIED) {
                    tokio::select! {
                        permit = self.release_body.acquire() => permit.unwrap().forget(),
                        _ = cancel.cancelled() => return Err(TransportError::Cancelled),
                    }
                }
                return match mode {
                    OFFLINE => Err(offline()),
                    DENIED => Ok(json(403, serde_json::json!({"message": "Forbidden"}))),
                    NO_STORE_FAILURE => Ok(no_store_failure()),
                    _ => {
                        let query: serde_json::Value =
                            serde_json::from_str(request.body.as_deref().unwrap()).unwrap();
                        let variables = &query["variables"];
                        let owner = variables["owner"].as_str().unwrap();
                        let name = variables["name"].as_str().unwrap();
                        let number = variables["number"].as_u64().unwrap();
                        let body = if mode == UPDATED {
                            "Fresh PR body"
                        } else {
                            "Original PR body"
                        };
                        Ok(graphql_ok(serde_json::json!({"repository": {
                            "nameWithOwner": format!("{owner}/{name}"), "databaseId": 10,
                            "pullRequest": {"number": number, "title": "Conversation fixture",
                                "state": if mode == UPDATED { "OPEN" } else { "MERGED" },
                                "mergeCommit": if mode == UPDATED {
                                    serde_json::Value::Null
                                } else {
                                    serde_json::json!({"oid":"72e861d50eee5b205bd2a4a10da2dc621e3422e4"})
                                },
                                "isDraft": false, "author": null, "body": body,
                                "baseRefName": "main", "headRefName": "change", "headRef": null,
                                "headRepository": null,
                                "reactionGroups": if mode == UPDATED {
                                    serde_json::json!(null)
                                } else {
                                    serde_json::json!([
                                        {"content":"HEART","reactors":{"totalCount":23}},
                                        {"content":"THUMBS_DOWN","reactors":{"totalCount":0}},
                                        {"content":"THUMBS_UP","reactors":{"totalCount":u64::MAX}}
                                    ])
                                }}
                        }})))
                    }
                };
            }
            if request
                .body
                .as_deref()
                .is_some_and(|body| body.contains("query TimelineReviewReactions"))
            {
                let query: serde_json::Value =
                    serde_json::from_str(request.body.as_deref().unwrap()).unwrap();
                assert_eq!(
                    query["variables"]["ids"],
                    serde_json::json!(["review-553", "hidden-555"])
                );
                return Ok(json(
                    200,
                    serde_json::json!({
                        "data": {"nodes": [
                            {"id":"review-553","reactionGroups":[{"content":"ROCKET","reactors":{"totalCount":17}}]},
                            null
                        ]},
                        "errors": [{"type":"FORBIDDEN","path":["nodes",1,"reactionGroups"]}]
                    }),
                ));
            }
            if request.url.contains("/repos/alice/demo/issues/5/timeline") {
                if request.url.ends_with("&page=4") {
                    self.page_four_attempts.fetch_add(1, Ordering::Relaxed);
                    return Ok(json(503, serde_json::json!({})));
                }
                if mode == TIMELINE_DENIED {
                    return Ok(json(403, serde_json::json!({"message": "Forbidden"})));
                }
                if mode == OFFLINE {
                    return Err(offline());
                }
                if mode == NO_STORE_FAILURE {
                    return Ok(no_store_failure());
                }
                let second = request.url.ends_with("&page=2");
                let id = if mode == UPDATED {
                    601
                } else if second {
                    502
                } else {
                    501
                };
                let mut items = vec![serde_json::json!({
                    "event": "commented",
                    "id": id, "user": {"login": "bob"}, "body": format!("Comment {id}"),
                    "reactions": if mode == UPDATED { serde_json::json!({}) } else { serde_json::json!({"eyes": if second { 9 } else { 6 }, "laugh": 4}) },
                    "created_at": "2026-10-28T11:00:00Z", "updated_at": "2026-10-28T11:00:00Z"
                })];
                if mode != UPDATED {
                    if second {
                        items.insert(0, serde_json::json!({"event":"committed","sha":"fixture2","author":{"name":"Fixture author"},"committer":{"date":"2026-10-28T10:00:00Z"},"message":"Commit subject"}));
                        items.push(serde_json::json!({"event":"closed","id":556,"actor":{"id":8,"login":"alex"},"created_at":"2026-10-28T11:55:00Z"}));
                        items.push(serde_json::json!({"event":"reopened","id":557,"actor":{"id":8,"login":"alex"},"created_at":"2026-10-28T11:56:00Z"}));
                        items.push(serde_json::json!({"event":"closed","id":560,"actor":{"id":8,"login":"alex"},"created_at":"2026-10-28T11:57:00Z"}));
                        items.push(serde_json::json!({"event":"reopened","id":561,"actor":{"id":8,"login":"alex"},"created_at":"2026-10-28T11:58:00Z"}));
                        // Reproduce #172's REST lifecycle across the page boundary.
                        items.push(serde_json::json!({"event":"merged","id":37894137939u64,"actor":{"id":50199130,"login":"NriotHrreion"},"created_at":"2026-12-01T23:23:56Z","commit_id":"72e861d50eee5b205bd2a4a10da2dc621e3422e4","commit_url":"https://api.github.com/repos/alice/demo/commits/72e861d50eee5b205bd2a4a10da2dc621e3422e4"}));
                    } else {
                        items.push(serde_json::json!({"event":"reviewed","id":553,"node_id":"review-553","user":{"login":"alice"},"submitted_at":"2026-10-28T11:00:00Z","state":"approved","body":"Looks good."}));
                        items.push(serde_json::json!({"event":"reviewed","id":555,"node_id":"hidden-555","user":{"login":"bob"},"state":"commented","body":"Review with unavailable reaction counts."}));
                    }
                }
                if mode == ONLINE && request.url.ends_with("&page=3") {
                    let mut response = json(
                        200,
                        serde_json::json!([
                            {"event":"closed","id":37894138296u64,"actor":{"id":50199130,"login":"NriotHrreion"},"created_at":"2026-12-01T23:23:57Z","commit_id":null,"state_reason":null},
                            {"event":"head_ref_deleted","id":37894195664u64,"actor":{"id":50199130,"login":"NriotHrreion"},"created_at":"2026-12-01T23:24:37Z"}
                        ]),
                    );
                    response.headers.push(("link".into(), "<https://api.github.com/repos/alice/demo/issues/5/timeline?per_page=30&page=4>; rel=\"next\"".into()));
                    return Ok(response);
                }
                let mut response = json(200, serde_json::json!(items));
                if mode == ONLINE {
                    let next = if second { 3 } else { 2 };
                    response.headers.push(("link".into(), format!("<https://api.github.com/repos/alice/demo/issues/5/timeline?per_page=30&page={next}>; rel=\"next\"")));
                }
                return Ok(response);
            }
            if mode == OFFLINE {
                return Err(offline());
            }
            if request.url.ends_with("/user")
                && request.headers.iter().any(|(key, value)| {
                    key.eq_ignore_ascii_case("Authorization")
                        && value.ends_with("synthetic-bob-conversation")
                })
            {
                return Ok(json(200, serde_json::json!({"id": 2, "login": "bob"})));
            }
            self.base.execute(request, cancel).await
        })
    }
}

struct Harness {
    temp: tempfile::TempDir,
    clock: tokio::runtime::Runtime,
    credentials: Arc<InMemoryCredentialStore>,
    store: CacheStore,
    transport: Arc<ConversationTransport>,
}

impl Harness {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        Self {
            store: CacheStore::open(CacheConfig::at(temp.path().join("cache"))).unwrap(),
            temp,
            clock: tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap(),
            credentials: Arc::new(InMemoryCredentialStore::new()),
            transport: Arc::new(ConversationTransport::new()),
        }
    }

    fn service(&self) -> Arc<AccountRuntime> {
        let executor = Arc::new(BackgroundExecutor::new(4));
        let service = self
            .clock
            .block_on(open_accounts_with_cache(
                AccountDatabaseConfig::at(self.temp.path().join("accounts.sqlite3")),
                self.credentials.clone(),
                Arc::new(GitHubClient::new(
                    GitHubConfig::default(),
                    self.transport.clone(),
                )),
                executor.clone(),
                Ok(self.store.clone()),
            ))
            .unwrap();
        Arc::new(AccountRuntime::new(service, executor))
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
    cx.update_window_entity(&shell, |shell, window, cx| {
        shell.navigate(
            Route::PullRequest {
                namespace: "alice".into(),
                name: "demo".into(),
                number: 5,
            },
            window,
            cx,
        );
    });
    (shell, cx)
}

fn click(cx: &mut VisualTestContext, selector: &'static str) {
    wait_for_bounds(cx, selector);
    let bounds = cx.debug_bounds(selector).unwrap();
    cx.simulate_click(
        gpui::point(bounds.left() + gpui::px(10.), bounds.center().y),
        gpui::Modifiers::none(),
    );
}

fn body(shell: &Entity<Shell>, cx: &mut VisualTestContext) -> Option<String> {
    shell.read_with(cx, |shell, cx| {
        shell
            .pull_request_summary_for_test(cx)
            .and_then(|pr| pr.body.clone())
    })
}

fn assert_pr_timeline_order(cx: &mut VisualTestContext) {
    let rows = [
        "pr-comment-501",
        "pr-event-reviewed-node:review-553",
        "pr-event-committed-committed:fixture2",
        "pr-comment-502",
        "pr-event-closed-closed:556",
        "pr-event-reopened-reopened:557",
        "pr-event-closed-closed:560",
        "pr-event-reopened-reopened:561",
        "pr-event-merged-merged:37894137939",
        "pr-event-head_ref_deleted-head_ref_deleted:37894195664",
    ];
    assert!(
        cx.debug_bounds("pr-event-closed-closed:37894138296")
            .is_none()
    );
    let merge = cx
        .debug_bounds("pr-event-merged-merged:37894137939-circle")
        .unwrap();
    let deletion = cx
        .debug_bounds("pr-event-head_ref_deleted-head_ref_deleted:37894195664-circle")
        .unwrap();
    assert_eq!(deletion.top() - merge.bottom(), gpui::px(8.));
    let actor = cx
        .debug_bounds("pr-event-merged-merged:37894137939-login")
        .unwrap();
    let action = cx
        .debug_bounds("pr-event-merged-merged:37894137939-action")
        .unwrap();
    let sha = cx
        .debug_bounds("pr-event-merged-merged:37894137939-object")
        .unwrap();
    let time = cx
        .debug_bounds("pr-event-merged-merged:37894137939-time")
        .unwrap();
    let word_gap = action.left() - actor.right();
    assert!(word_gap > gpui::px(0.) && word_gap < gpui::px(8.));
    assert!((sha.left() - action.right() - word_gap).abs() <= gpui::px(1.));
    assert_eq!(time.left() - sha.right(), gpui::px(8.));
    let positions = rows.map(|row| {
        cx.debug_bounds(row)
            .unwrap_or_else(|| panic!("missing {row}"))
            .top()
    });
    assert!(
        positions.windows(2).all(|pair| pair[0] < pair[1]),
        "unexpected PR event order: {positions:?}"
    );
    assert_reaction_order(
        cx,
        &[
            "pr-conversation-body-reaction-thumbs-up",
            "pr-conversation-body-reaction-heart",
        ],
    );
    assert_reaction_order(
        cx,
        &[
            "pr-comment-501-reaction-laugh",
            "pr-comment-501-reaction-eyes",
        ],
    );
    assert_reaction_order(
        cx,
        &[
            "pr-comment-502-reaction-laugh",
            "pr-comment-502-reaction-eyes",
        ],
    );
    assert_reaction_order(cx, &["pr-event-reviewed-node:review-553-reaction-rocket"]);
    assert!(
        cx.debug_bounds("pr-conversation-body-reaction-thumbs-down")
            .is_none()
    );
    assert!(
        cx.debug_bounds("pr-event-reviewed-node:hidden-555-reactions")
            .is_none()
    );
    // Same capsule contract as Issue detail, on the PR body's `u64::MAX`
    // count and an ordinary comment count.
    assert_reaction_pill_layout(
        cx,
        "pr-conversation-body-reaction-thumbs-up",
        "pr-conversation-body-reaction-thumbs-up-emoji",
        "pr-conversation-body-reaction-thumbs-up-count",
    );
    assert_reaction_pill_layout(
        cx,
        "pr-comment-501-reaction-laugh",
        "pr-comment-501-reaction-laugh-emoji",
        "pr-comment-501-reaction-laugh-count",
    );
}

#[gpui::test]
fn pr_conversation_reopens_offline_retries_and_clears_on_denial(cx: &mut TestAppContext) {
    setup(cx);
    let harness = Harness::new();
    let original = harness.service();
    harness
        .clock
        .block_on(
            original
                .accounts
                .login(Pat::from_str("synthetic-alice-conversation")),
        )
        .unwrap();
    harness
        .clock
        .block_on(
            original
                .accounts
                .login(Pat::from_str("synthetic-bob-conversation")),
        )
        .unwrap();
    let alice = AccountKey::new(1, HostId::github());
    let bob = AccountKey::new(2, HostId::github());
    harness
        .clock
        .block_on(original.accounts.set_active(alice.clone()))
        .unwrap();
    {
        let (shell, cx) = mount(cx, original.clone());
        wait_for_bounds(cx, "pr-comment-501");
        assert_eq!(body(&shell, cx).as_deref(), Some("Original PR body"));
        scroll_detail(cx, "pr-conversation-viewport", -10_000.0);
        wait_for_bounds(cx, "pr-comment-502");
        assert!(
            cx.debug_bounds("pr-event-merged-merged:37894137939")
                .is_some()
        );
        scroll_detail(cx, "pr-conversation-viewport", -10_000.0);
        wait_for_bounds(cx, "pr-event-head_ref_deleted-head_ref_deleted:37894195664");
        assert_pr_timeline_order(cx);
    }
    let online_page_four_attempts = harness.transport.page_four_attempts.load(Ordering::Relaxed);
    harness.clock.block_on(original.accounts.close()).unwrap();
    harness.transport.mode.store(OFFLINE, Ordering::Release);
    let other_account = harness.service();
    harness
        .clock
        .block_on(other_account.accounts.set_active(bob))
        .unwrap();
    {
        let (shell, cx) = mount(cx, other_account.clone());
        wait_for_bounds(cx, "compact-loading-Loading pull request");
        assert!(body(&shell, cx).is_none());
        assert!(cx.debug_bounds("pr-comment-502").is_none());
        assert!(
            cx.debug_bounds("pr-event-merged-merged:37894137939")
                .is_none()
        );
        harness.transport.release_body.add_permits(1);
        wait_for_bounds(cx, "compact-failed-Could not read this pull request");
    }
    harness
        .clock
        .block_on(other_account.accounts.close())
        .unwrap();
    let reopened = harness.service();
    harness
        .clock
        .block_on(reopened.accounts.set_active(alice))
        .unwrap();
    {
        let (shell, cx) = mount(cx, reopened.clone());
        wait_for_bounds(cx, "pr-comment-502");
        assert_pr_timeline_order(cx);
        assert_eq!(body(&shell, cx).as_deref(), Some("Original PR body"));
        assert!(cx.debug_bounds("pr-comment-501").is_some());
        assert!(cx.debug_bounds("pr-comments-partial").is_none());
        assert!(cx.debug_bounds("pr-comments-empty").is_none());
        scroll_detail(cx, "pr-conversation-viewport", -10_000.0);
        assert!(
            cx.debug_bounds("compact-failed-Cached · Pull request refresh failed")
                .is_none()
        );
        assert!(cx.debug_bounds("pr-comments-retry").is_none());

        harness.transport.release_body.add_permits(1);
        wait_for_bounds(cx, "compact-failed-Cached · Pull request refresh failed");
        wait_for_bounds(cx, "pr-comments-retry");
        assert!(cx.debug_bounds("pr-comments-partial").is_some());
        assert!(cx.debug_bounds("pr-comment-502").is_some());
        assert_eq!(
            harness.transport.page_four_attempts.load(Ordering::Relaxed),
            online_page_four_attempts,
            "the offline replay must never request its unread continuation",
        );
        harness.transport.mode.store(UPDATED, Ordering::Release);
        click(cx, "compact-failed-Cached · Pull request refresh failed");
        cx.run_until_parked();
        assert_eq!(body(&shell, cx).as_deref(), Some("Original PR body"));
        assert!(cx.debug_bounds("pr-comment-502").is_some());
        assert!(
            cx.debug_bounds("compact-failed-Cached · Pull request refresh failed")
                .is_none()
        );
        assert!(cx.debug_bounds("pr-comments-retry").is_none());

        harness.transport.release_body.add_permits(1);
        wait_for_bounds(cx, "pr-comment-601");
        assert_eq!(body(&shell, cx).as_deref(), Some("Fresh PR body"));
        assert!(cx.debug_bounds("pr-conversation-body-reactions").is_none());
        assert!(cx.debug_bounds("pr-comment-601-reactions").is_none());
        assert!(cx.debug_bounds("pr-comment-501").is_none());
        assert!(cx.debug_bounds("pr-comment-502").is_none());
        assert!(
            cx.debug_bounds("pr-event-merged-merged:37894137939")
                .is_none()
        );
        assert!(cx.debug_bounds("pr-comments-partial").is_none());

        harness.transport.mode.store(DENIED, Ordering::Release);
        assert!(cx.update_window_entity(&shell, |shell, window, cx| {
            shell.refresh_active_page(window, cx)
        }));
        harness.transport.release_body.add_permits(1);
        wait_for_bounds(cx, "compact-failed-Could not read this pull request");
        assert!(body(&shell, cx).is_none());
        assert!(cx.debug_bounds("pr-comment-601").is_none());
    }
    harness.clock.block_on(reopened.accounts.close()).unwrap();
    harness.transport.mode.store(OFFLINE, Ordering::Release);
    let denied = harness.service();
    {
        let (shell, cx) = mount(cx, denied.clone());
        harness.transport.release_body.add_permits(1);
        wait_for_bounds(cx, "compact-failed-Could not read this pull request");
        assert!(body(&shell, cx).is_none());
    }
    harness.clock.block_on(denied.accounts.close()).unwrap();
}

#[test]
fn conversation_denial_is_persisted_after_the_reader_switches_away() {
    use crate::data::pr_conversation::ConversationSession;
    use crate::domain::{
        error::GitHubError, issue_detail::IssueLocator, pr_conversation::Target,
        repository::RepositoryLocator,
    };
    use crate::github::issue_detail::IssueDetailLimits;

    let harness = Harness::new();
    let runtime = harness.service();
    harness.clock.block_on(async {
        runtime
            .accounts
            .login(Pat::from_str("synthetic-alice-conversation"))
            .await
            .unwrap();
        let repos = runtime.accounts.repo_service();
        let session = repos.session().unwrap();
        let repository = RepositoryLocator::new("alice", "demo").unwrap();
        let target = |number| Target::new(repository.clone(), number).unwrap();
        let locator = |number| IssueLocator::from_repository(repository.clone(), number).unwrap();
        let limits = IssueDetailLimits::default();
        let denied = ConversationSession::new(session.clone(), target(5), locator(5));
        let unrelated = ConversationSession::new(session, target(6), locator(6));
        for reader in [&denied, &unrelated] {
            assert!(
                reader
                    .refresh(CancellationToken::default())
                    .await
                    .result
                    .is_ok()
            );
            assert!(
                reader
                    .cached(limits.clone(), CancellationToken::default())
                    .await
                    .is_some()
            );
        }

        // Let the denial reach the reader, then leave the page while its cleanup is
        // still running. A cancelled read must not make the denied snapshot replayable.
        let (entered, release) = repos.pause_reading_cleanup();
        harness.transport.mode.store(DENIED, Ordering::Release);
        harness.transport.release_body.add_permits(1);
        let (cancel, source) = CancellationToken::new();
        let token = cancel.clone();
        let reader = denied.clone();
        let refresh = tokio::spawn(async move { reader.refresh(token).await.result });
        entered.await.unwrap();
        source.cancel();
        release.send(()).unwrap();
        let result = refresh.await.unwrap();
        assert!(
            matches!(result, Err(GitHubError::Cancelled)),
            "a cancelled refresh reports cancellation"
        );
        assert!(
            denied
                .cached(limits.clone(), CancellationToken::default())
                .await
                .is_none(),
            "the denied body and route must not replay after the reader switched away"
        );
        let survivor = unrelated
            .cached(limits, CancellationToken::default())
            .await
            .expect("an unrelated authorized reading stays replayable");
        assert_eq!(survivor.reading.body.as_deref(), Some("Original PR body"));
    });
}

#[test]
fn conversation_activity_denial_is_persisted_after_the_reader_switches_away() {
    use crate::data::pr_conversation::ConversationSession;
    use crate::domain::{
        issue_detail::IssueLocator, pr_conversation::Target, repository::RepositoryLocator,
    };
    use crate::github::issue_detail::IssueDetailLimits;

    let harness = Harness::new();
    let runtime = harness.service();
    harness.clock.block_on(async {
        runtime
            .accounts
            .login(Pat::from_str("synthetic-alice-conversation"))
            .await
            .unwrap();
        let repos = runtime.accounts.repo_service();
        let session = repos.session().unwrap();
        let repository = RepositoryLocator::new("alice", "demo").unwrap();
        let locator = IssueLocator::from_repository(repository.clone(), 5).unwrap();
        let target = Target::new(repository, 5).unwrap();
        let conversation = ConversationSession::new(session, target, locator);
        let limits = IssueDetailLimits::default();
        let scope = conversation
            .refresh(CancellationToken::default())
            .await
            .result
            .unwrap()
            .cache_scope;
        assert!(
            conversation
                .refresh_comments(
                    scope.clone(),
                    None,
                    None,
                    limits.clone(),
                    CancellationToken::default(),
                    true
                )
                .await
                .result
                .is_ok()
        );
        assert!(
            conversation
                .cached(limits.clone(), CancellationToken::default())
                .await
                .unwrap()
                .comments
                .is_some()
        );

        let (entered, release) = repos.pause_reading_cleanup();
        harness
            .transport
            .mode
            .store(TIMELINE_DENIED, Ordering::Release);
        let (cancel, source) = CancellationToken::new();
        let reader = conversation.clone();
        let pending = tokio::spawn(async move {
            reader
                .refresh_comments(scope, None, None, limits, cancel, true)
                .await
                .result
        });
        entered.await.unwrap();
        source.cancel();
        release.send(()).unwrap();
        let result = pending.await.unwrap();
        assert!(
            matches!(result, Err(err) if err.is_cancelled()),
            "a cancelled activity refresh reports cancellation"
        );
        assert!(
            conversation
                .cached(IssueDetailLimits::default(), CancellationToken::default())
                .await
                .is_none(),
            "denied activity must not replay its route after the reader switched away"
        );
    });
}

#[test]
fn account_selection_change_keeps_the_previous_partition_reading() {
    use crate::data::pr_conversation::ConversationSession;
    use crate::domain::{
        AccountKey, HostId, issue_detail::IssueLocator, pr_conversation::Target,
        repository::RepositoryLocator,
    };
    use crate::github::issue_detail::IssueDetailLimits;

    let harness = Harness::new();
    let runtime = harness.service();
    harness.clock.block_on(async {
        runtime
            .accounts
            .login(Pat::from_str("synthetic-alice-conversation"))
            .await
            .unwrap();
        runtime
            .accounts
            .login(Pat::from_str("synthetic-bob-conversation"))
            .await
            .unwrap();
        let alice = AccountKey::new(1, HostId::github());
        let bob = AccountKey::new(2, HostId::github());
        runtime.accounts.set_active(alice.clone()).await.unwrap();
        let repos = runtime.accounts.repo_service();
        let session = repos.session().unwrap();
        let repository = RepositoryLocator::new("alice", "demo").unwrap();
        let locator = IssueLocator::from_repository(repository.clone(), 5).unwrap();
        let target = Target::new(repository, 5).unwrap();
        let conversation = ConversationSession::new(session, target.clone(), locator.clone());
        let limits = IssueDetailLimits::default();
        let scope = conversation
            .refresh(CancellationToken::default())
            .await
            .result
            .unwrap()
            .cache_scope;
        assert!(
            conversation
                .refresh_comments(
                    scope.clone(),
                    None,
                    None,
                    limits.clone(),
                    CancellationToken::default(),
                    true
                )
                .await
                .result
                .is_ok()
        );

        // The denial was classified for Alice, but a plain account selection change is not
        // evidence about her resource. The old partition stays authorized, so its route
        // must survive for when she is selected again.
        let (entered, release) = repos.pause_reading_cleanup();
        harness
            .transport
            .mode
            .store(TIMELINE_DENIED, Ordering::Release);
        let (cancel, _source) = CancellationToken::new();
        let reader = conversation.clone();
        let pending = tokio::spawn(async move {
            reader
                .refresh_comments(scope, None, None, limits, cancel, true)
                .await
                .result
        });
        entered.await.unwrap();
        runtime.accounts.set_active(bob).await.unwrap();
        release.send(()).unwrap();
        assert!(pending.await.unwrap().is_err());
        runtime.accounts.set_active(alice).await.unwrap();
        // A selection change advances the session authorization context, so reopen the
        // reader with a fresh session for the same saved account.
        let reopened = ConversationSession::new(repos.session().unwrap(), target, locator);
        let retained = reopened
            .cached(IssueDetailLimits::default(), CancellationToken::default())
            .await
            .expect("the previous account partition must stay replayable");
        assert_eq!(retained.reading.body.as_deref(), Some("Original PR body"));
        assert!(retained.comments.is_some());
    });
}

#[test]
fn pr_conversation_replaces_and_invalidates_snapshots_under_the_replay_key() {
    use crate::data::pr_conversation::ConversationSession;
    use crate::domain::{
        issue_detail::{IssueLocator, TimelineEntry},
        pr_conversation::Target,
        reactions::Reaction,
        repository::RepositoryLocator,
    };
    use crate::github::issue_detail::IssueDetailLimits;

    let harness = Harness::new();
    let runtime = harness.service();
    harness.clock.block_on(async {
        runtime
            .accounts
            .login(Pat::from_str("synthetic-alice-conversation"))
            .await
            .unwrap();
        let repos = runtime.accounts.repo_service();
        let session = repos.session().unwrap();
        let cache = repos.cache(session.context()).unwrap();
        let repository = RepositoryLocator::new("alice", "demo").unwrap();
        let locator = IssueLocator::from_repository(repository.clone(), 5).unwrap();
        let target = Target::new(repository, 5).unwrap();
        let conversation = ConversationSession::new(session, target.clone(), locator.clone());
        let cached =
            || conversation.cached(IssueDetailLimits::default(), CancellationToken::default());
        let refresh = || conversation.refresh(CancellationToken::default());

        let scope = refresh().await.result.unwrap().cache_scope;
        let refresh_comments = |collection| {
            conversation.refresh_comments(
                scope.clone(),
                collection,
                None,
                IssueDetailLimits::default(),
                CancellationToken::default(),
                true,
            )
        };
        let first = refresh_comments(None).await.result.unwrap();
        let assert_first_page = |entries: &[TimelineEntry]| {
            let [
                TimelineEntry::Comment(comment),
                TimelineEntry::Event(review),
                TimelineEntry::Event(unavailable),
            ] = entries
            else {
                panic!("unexpected first-page activity: {entries:?}");
            };
            assert_eq!(comment.id, 501);
            assert_eq!(comment.reactions[&Reaction::Eyes], 6);
            assert_eq!(review.reactions[&Reaction::Rocket], 17);
            assert!(unavailable.reactions.is_empty());
        };
        assert_first_page(&cached().await.unwrap().comments.unwrap().entries);

        let continuation = |mode| {
            harness.transport.mode.store(mode, Ordering::Release);
            conversation.refresh_comments(
                scope.clone(),
                first.collection,
                first.page.value.next.clone(),
                IssueDetailLimits::default(),
                CancellationToken::default(),
                true,
            )
        };
        let second = continuation(ONLINE).await.result.unwrap();
        assert_eq!(
            cached().await.unwrap().comments.unwrap().entries.len(),
            first.page.value.entries.len() + second.page.value.entries.len()
        );
        let no_store_append = continuation(NO_STORE_FAILURE).await;
        assert!(no_store_append.no_store && no_store_append.result.is_err());
        let retained = cached().await.unwrap().comments.unwrap();
        assert!(retained.partial);
        assert_first_page(&retained.entries);

        harness.transport.mode.store(UPDATED, Ordering::Release);
        let replacement = refresh_comments(first.collection).await.result.unwrap();
        let saved = cached().await.unwrap().comments.unwrap();
        assert_eq!(
            saved
                .entries
                .iter()
                .filter_map(|entry| match entry {
                    TimelineEntry::Comment(comment) => Some(comment.id),
                    _ => None,
                })
                .collect::<Vec<_>>(),
            [601]
        );
        assert!(!saved.partial);

        harness
            .transport
            .mode
            .store(NO_STORE_FAILURE, Ordering::Release);
        let failed_comments = refresh_comments(replacement.collection).await;
        assert!(failed_comments.no_store && failed_comments.result.is_err());
        assert!(cached().await.unwrap().comments.is_none());
        let failed = refresh().await;
        assert!(failed.no_store && failed.result.is_err());
        assert!(cached().await.is_none());

        harness.transport.mode.store(ONLINE, Ordering::Release);
        assert!(refresh().await.result.is_ok());
        let copied = cached().await.unwrap();
        cache
            .store()
            .revoke_repository(cache.scope(), Some(10))
            .unwrap();
        assert!(!copied.authorization.is_current());
        assert!(cached().await.is_none());
        assert!(
            refresh().await.result.is_ok(),
            "cache denial preserves the live read path"
        );

        runtime
            .accounts
            .replace(
                AccountKey::new(1, HostId::github()),
                Pat::from_str("synthetic-replacement-conversation"),
            )
            .await
            .unwrap();
        let conversation = ConversationSession::new(repos.session().unwrap(), target, locator);
        let cancel = CancellationToken::default();
        let limits = IssueDetailLimits::default();
        assert!(
            conversation
                .cached(limits.clone(), cancel.clone())
                .await
                .is_none()
        );
        let scope = conversation
            .refresh(cancel.clone())
            .await
            .result
            .unwrap()
            .cache_scope;
        assert!(
            scope.is_some(),
            "a successful Conversation read must restore repository caching after PAT replacement"
        );
        assert!(
            conversation
                .refresh_comments(scope, None, None, limits.clone(), cancel.clone(), true)
                .await
                .result
                .is_ok()
        );
        let restored = conversation.cached(limits, cancel).await.unwrap();
        assert_eq!(restored.reading.body.as_deref(), Some("Original PR body"));
        assert_first_page(&restored.comments.unwrap().entries);
    });
}
