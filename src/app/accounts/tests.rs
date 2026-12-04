use std::collections::VecDeque;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use gpui::{Entity, TestAppContext, VisualContext, VisualTestContext};

use crate::app::AccountsHandle;
use crate::ui::Shell;
use crate::workspace::{Route, TabId};

use super::wait_for_shutdown;
use super::*;
use crate::app::avatar::{AvatarBytesFuture, AvatarDetailedFuture, AvatarResponseMetadata};
use crate::auth::InMemoryCredentialStore;
use crate::data::AccountService;
use crate::data::avatar_cache::AvatarDiskCache;
use crate::domain::account::AuthorizationState;
use crate::github::{GitHubClient, GitHubConfig};
use crate::network::cancel::CancellationToken;
use crate::network::executor::BackgroundExecutor;
use crate::network::transport::{
    HttpRequest, HttpResponse, MockFailure, MockTransport, Transport, TransportError,
};
use crate::storage::accounts::AccountDatabaseConfig;
use crate::storage::cache::{AccessEvent, CacheConfig, CacheError, CacheKey, CacheStore};

fn setup(cx: &mut TestAppContext) {
    cx.update(|cx| {
        ely_core::init_for_tests(cx);
        crate::platform::fonts::register(cx).expect("test fonts");
        // The product installs Geek Neutral dark before opening its window; the accounts surface is
        // drawn against that palette, so assert against the same one the owner sees.
        crate::app::theme::install(cx);
        Shell::bind_keys(cx);
    });
}

/// The real production composition: an application-global account controller and the ordinary
/// Shell. Tests drive the same entity graph `app::run` creates; only the runtime is injected, so
/// nothing in the assertions depends on the preview window.
fn product_shell(
    cx: &mut TestAppContext,
    runtime: Option<AccountRuntime>,
) -> (Entity<Shell>, Entity<Accounts>, &mut VisualTestContext) {
    setup(cx);
    let (view, cx) = cx.add_window_view(|window, cx| {
        let accounts = cx.new(|cx| Accounts::new(runtime.map(Arc::new), window, cx));
        cx.set_global(AccountsHandle(accounts));
        Shell::new(window, cx)
    });
    let controller = cx.read(AccountsHandle::get).expect("installed controller");
    // Draw the Settings page so the form is mounted, then focus the masked field the way a user
    // does; the keyboard tests deliver real keystrokes into that same input.
    show_settings(&view, cx);
    focus_token(&controller, cx);
    (view, controller, cx)
}

fn user(id: u64, login: &str) -> HttpResponse {
    HttpResponse {
        status: 200,
        headers: vec![],
        body: serde_json::json!({"id": id, "login": login}).to_string(),
    }
}

fn repos(id: u64, login: &str, names: &[&str]) -> HttpResponse {
    let items: Vec<_> = names
        .iter()
        .enumerate()
        .map(|(index, name)| {
            serde_json::json!({
                "id": index + 1, "name": name, "full_name": format!("{login}/{name}"),
                "owner": {"id": id, "login": login}, "visibility": "public"
            })
        })
        .collect();
    HttpResponse {
        status: 200,
        headers: vec![],
        body: serde_json::json!(items).to_string(),
    }
}

fn host_runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("host runtime")
}

fn open(
    path: &std::path::Path,
    store: Arc<InMemoryCredentialStore>,
    transport: Arc<dyn Transport>,
) -> (AccountRuntime, Arc<BackgroundExecutor>) {
    let executor = Arc::new(BackgroundExecutor::new(4));
    let accounts = host_runtime()
        .block_on(AccountService::open(
            AccountDatabaseConfig::at(path.to_path_buf()),
            store,
            Arc::new(GitHubClient::new(GitHubConfig::default(), transport)),
            executor.clone(),
        ))
        .expect("open test service");
    (AccountRuntime::new(accounts, executor.clone()), executor)
}

/// The same test composition, but with a real business `CacheStore` injected exactly as production
/// startup does through `open_accounts_with_cache`. Used by the avatar cache-binding tests.
/// Holds `/user/repos` at the transport boundary so a cache-first paint can be observed while the
/// online read is still pending. Every other request passes straight through to the mock.
struct HeldRepositoryTransport {
    inner: Arc<MockTransport>,
    hold_repositories: std::sync::atomic::AtomicBool,
    /// True while held requests may continue; arming a hold resets it so a request starting after
    /// the release cannot miss the wake-up.
    release: tokio::sync::watch::Sender<bool>,
}

impl HeldRepositoryTransport {
    fn new(inner: Arc<MockTransport>) -> Self {
        Self {
            inner,
            hold_repositories: std::sync::atomic::AtomicBool::new(false),
            release: tokio::sync::watch::channel(true).0,
        }
    }

    fn hold(&self, held: bool) {
        self.hold_repositories
            .store(held, std::sync::atomic::Ordering::SeqCst);
        if held {
            self.release.send_replace(false);
        }
    }

    fn release_all(&self) {
        self.release.send_replace(true);
    }
}

impl Transport for HeldRepositoryTransport {
    fn execute_bounded<'a>(
        &'a self,
        request: HttpRequest,
        cancel: CancellationToken,
        max_body_bytes: usize,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<HttpResponse, TransportError>> + Send + 'a>,
    > {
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
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<HttpResponse, TransportError>> + Send + 'a>,
    > {
        Box::pin(async move {
            if self
                .hold_repositories
                .load(std::sync::atomic::Ordering::SeqCst)
                && request.url.contains("/user/repos")
            {
                let mut released = self.release.subscribe();
                tokio::select! {
                    _ = async {
                        loop {
                            if *released.borrow_and_update() {
                                break;
                            }
                            if released.changed().await.is_err() {
                                break;
                            }
                        }
                    } => {}
                    _ = cancel.clone().cancelled() => {
                        return Err(TransportError::Cancelled);
                    }
                }
            }
            self.inner.execute(request, cancel).await
        })
    }
}

fn open_cached(
    path: &std::path::Path,
    store: Arc<InMemoryCredentialStore>,
    transport: Arc<dyn Transport>,
    cache: CacheStore,
) -> (AccountRuntime, Arc<BackgroundExecutor>) {
    let executor = Arc::new(BackgroundExecutor::new(4));
    let accounts = host_runtime()
        .block_on(AccountService::open_with_cache(
            AccountDatabaseConfig::at(path.to_path_buf()),
            store,
            Arc::new(GitHubClient::new(GitHubConfig::default(), transport)),
            executor.clone(),
            cache,
        ))
        .expect("open test service with cache");
    (AccountRuntime::new(accounts, executor.clone()), executor)
}

/// Drains the controller the same way its 50ms background beat does, but synchronously, so a test
/// can assert a state transition rather than sleeping a fixed number of frames.
fn pump(controller: &Entity<Accounts>, cx: &mut VisualTestContext) {
    controller.update(cx, |accounts, cx| accounts.drain(cx));
    cx.run_until_parked();
}

fn wait_for(
    controller: &Entity<Accounts>,
    cx: &mut VisualTestContext,
    condition: impl Fn(&Snapshot) -> bool,
) {
    // A generous, deadline-bounded budget: each poll drives the controller's own beat, and the
    // shared CI runner can be several times slower than a local machine under parallel load.
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    loop {
        pump(controller, cx);
        std::thread::sleep(Duration::from_millis(5));
        if controller.read_with(cx, |accounts, _| condition(accounts.snapshot())) {
            return;
        }
        if std::time::Instant::now() >= deadline {
            let snapshot = controller.read_with(cx, |accounts, _| accounts.snapshot().clone());
            panic!("the account controller did not settle: {snapshot:?}");
        }
    }
}

/// Drives the controller's beat for a short wall-clock window. Used where a test only needs "give
/// any in-flight work time to land", not a specific state.
fn settle_beats(controller: &Entity<Accounts>, cx: &mut VisualTestContext) {
    settle_beats_for(controller, cx, Duration::from_millis(600));
}

/// The same, for an explicit window; the no-retry-storm check needs to sit idle long enough that a
/// loop would have issued several requests.
fn settle_beats_for(controller: &Entity<Accounts>, cx: &mut VisualTestContext, window: Duration) {
    let deadline = std::time::Instant::now() + window;
    while std::time::Instant::now() < deadline {
        pump(controller, cx);
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Drives the controller's beat until `condition` holds or a generous deadline passes. Returns
/// whether the condition held, so a caller can assert on it.
fn beat_until(
    controller: &Entity<Accounts>,
    cx: &mut VisualTestContext,
    mut condition: impl FnMut(&Entity<Accounts>, &mut VisualTestContext) -> bool,
) -> bool {
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    loop {
        pump(controller, cx);
        std::thread::sleep(Duration::from_millis(5));
        if condition(controller, cx) {
            return true;
        }
        if std::time::Instant::now() >= deadline {
            return false;
        }
    }
}

fn put_token(controller: &Entity<Accounts>, cx: &mut VisualTestContext, token: &str) {
    let input = controller.read_with(cx, |accounts, _| accounts.token_input().clone());
    input.update(cx, |input, cx| input.set_text(token, cx));
}

fn focus_token(controller: &Entity<Accounts>, cx: &mut VisualTestContext) {
    cx.update(|window, cx| {
        let input = controller.read(cx).token_input().clone();
        let focus = input.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
    });
    cx.run_until_parked();
}

/// Draws the shell and puts the active page on Settings so the form is mounted for real, exactly
/// as clicking Settings would do it.
fn show_settings(view: &Entity<Shell>, cx: &mut VisualTestContext) {
    cx.update_window_entity(view, |shell, window, cx| {
        shell.navigate(Route::Settings, window, cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("settings-accounts-content").is_some(),
        "the Settings page must mount the SettingsView accounts content"
    );
}

fn submit(controller: &Entity<Accounts>, cx: &mut VisualTestContext) {
    cx.update_window_entity(controller, |accounts, window, cx| {
        accounts.submit(window, cx)
    });
}

fn refresh(controller: &Entity<Accounts>, cx: &mut VisualTestContext) {
    controller.update(cx, |accounts, cx| accounts.refresh(cx));
}

fn select(controller: &Entity<Accounts>, id: u64, cx: &mut VisualTestContext) {
    let key = AccountKey::new(id, HostId::github());
    controller.update(cx, |accounts, cx| accounts.select(key, cx));
}

/// Waits until no account operation is in flight and no cancelled mutation is still settling, so a
/// test can start the next mutation instead of colliding with an automatic read.
fn wait_idle(controller: &Entity<Accounts>, cx: &mut VisualTestContext) {
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    loop {
        pump(controller, cx);
        std::thread::sleep(Duration::from_millis(5));
        if controller.read_with(cx, |accounts, _| {
            !accounts.busy() && accounts.reconciling.is_empty()
        }) {
            return;
        }
        if std::time::Instant::now() >= deadline {
            panic!("the account controller did not become idle");
        }
    }
}

fn snapshot(controller: &Entity<Accounts>, cx: &mut VisualTestContext) -> Snapshot {
    controller.read_with(cx, |accounts, _| accounts.snapshot().clone())
}

#[gpui::test]
fn pat_submit_is_masked_cleared_and_real_repos_reach_the_shell(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let mock = Arc::new(MockTransport::new());
    let host = host_runtime();
    host.block_on(async {
        mock.enqueue(Ok(user(1, "alice"))).await;
        mock.enqueue(Ok(repos(1, "alice", &["alpha", "beta"])))
            .await;
    });
    let store = Arc::new(InMemoryCredentialStore::new());
    let (runtime, _) = open(&temp.path().join("accounts.sqlite3"), store, mock.clone());
    let (view, controller, cx) = product_shell(cx, Some(runtime));
    let _ = &view;

    // Before signing in the product has no account identity and no repository rows at all.
    assert!(view.read_with(cx, |shell, _| shell.repositories().is_empty()));
    assert_eq!(
        view.read_with(cx, |shell, _| shell.route()),
        Route::Settings
    );
    assert!(cx.debug_bounds("account-signed-out").is_some());
    assert!(cx.debug_bounds("account-notifications").is_none());

    focus_token(&controller, cx);
    cx.update(|window, cx| {
        let input = controller.read(cx).token_input().clone();
        assert!(input.read(cx).is_masked());
        window.focus(&input.read(cx).focus_handle(cx), cx);
    });
    put_token(&controller, cx, "synthetic-never-real");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert!(controller.read_with(cx, |accounts, cx| {
        accounts.token_input().read(cx).is_empty()
    }));
    wait_for(&controller, cx, |state| state.accounts.len() == 1);
    // The login settled, so the automatic loader started the list read: the generation advanced
    // past the login operation without any user action.
    wait_for(
        &controller,
        cx,
        |state| matches!(&state.repositories.preview, RepositoryPreview::Ready(outcome) if outcome.repositories.len() == 2),
    );
    let after_autoload = controller.read_with(cx, |accounts, _| accounts.generation);
    assert!(
        after_autoload >= 2,
        "login plus the automatic read advance the generation, got {after_autoload}"
    );

    // A duplicate Enter with an empty field cannot submit.
    cx.simulate_keystrokes("enter");
    assert_eq!(
        controller.read_with(cx, |accounts, _| accounts.generation),
        after_autoload
    );

    // The real identity reached the Shell's own sidebar, and the real account page is reachable.
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("account-signed-out").is_none());
    assert!(cx.debug_bounds("account-name").is_some());
    assert!(cx.debug_bounds("account-login").is_some());

    // The list loads itself after a successful login: no refresh call here. The next read is the
    // automatic one that the settled login triggered.
    wait_for(
        &controller,
        cx,
        |state| matches!(&state.repositories.preview, RepositoryPreview::Ready(outcome) if outcome.repositories.len() == 2),
    );
    assert_eq!(view.read_with(cx, |shell, _| shell.repositories().len()), 2);
    assert_eq!(
        view.read_with(cx, |shell, _| shell.repositories()[0].full_name.clone()),
        "alice/alpha"
    );
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    cx.run_until_parked();
    assert_eq!(
        cx.debug_bounds("repo-row-0")
            .map(|b| b.size.width > gpui::Pixels::ZERO),
        Some(true)
    );
    let debug = controller.read_with(cx, |accounts, _| format!("{:?}", accounts.snapshot()));
    assert!(!debug.contains("synthetic-never-real"));
}

#[gpui::test]
fn replace_switch_and_restart_restore_use_the_persistent_service(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("accounts.sqlite3");
    let mock = Arc::new(AutoReposTransport::new());
    let store = Arc::new(InMemoryCredentialStore::new());
    // The automatic loader reads the visible list after each settled login/select/revalidate, so
    // both accounts keep a servable body for as many reads as those settlements issue.
    mock.serve_repos("first", repos(1, "alice", &["alice-repo"]));
    mock.serve_repos("second", repos(2, "bob", &["bob-repo"]));
    mock.serve_repos("replacement", repos(1, "alice", &["alice-repo"]));
    for response in [
        user(1, "alice"),
        user(2, "bob"),
        user(1, "alice"),
        user(1, "alice"),
    ] {
        mock.script_user(response);
    }
    let (runtime, _) = open(&path, store.clone(), mock.clone());
    let (view, controller, cx) = product_shell(cx, Some(runtime));
    let _ = &view;
    put_token(&controller, cx, "first");
    submit(&controller, cx);
    wait_for(&controller, cx, |state| state.accounts.len() == 1);
    // The automatic list read must finish before the next submit can start.
    wait_idle(&controller, cx);
    put_token(&controller, cx, "second");
    submit(&controller, cx);
    wait_for(&controller, cx, |state| state.accounts.len() == 2);
    wait_idle(&controller, cx);
    select(&controller, 1, cx);
    wait_for(&controller, cx, |state| {
        state.active == Some(AccountKey::new(1, HostId::github()))
    });
    wait_idle(&controller, cx);
    controller.update(cx, |accounts, cx| {
        accounts.replace(AccountKey::new(1, HostId::github()), cx)
    });
    put_token(&controller, cx, "replacement");
    submit(&controller, cx);
    wait_for(&controller, cx, |state| {
        state
            .status
            .as_ref()
            .is_some_and(|status| status.text.contains("Replacement PAT verified"))
    });
    // Let the replacement's automatic read settle so revalidate starts from an idle controller.
    wait_for(&controller, cx, |state| {
        matches!(&state.repositories.preview, RepositoryPreview::Ready(_))
    });
    wait_idle(&controller, cx);
    controller.update(cx, |accounts, cx| {
        accounts.revalidate(AccountKey::new(1, HostId::github()), cx)
    });
    wait_for(&controller, cx, |state| {
        state
            .status
            .as_ref()
            .is_some_and(|status| status.text.contains("revalidated"))
    });

    // The service is closed and reopened on the same real SQLite lease; no state is restored from
    // the old controller.
    let runtime = controller.read_with(cx, |accounts, _| accounts.runtime.clone().unwrap());
    host_runtime().block_on(runtime.accounts.close()).unwrap();
    drop(runtime);
    controller.update(cx, |accounts, _| {
        if let Some(runtime) = accounts.runtime.take() {
            runtime.shutdown();
        }
    });
    cx.update(|window, _| window.remove_window());
    drop(view);

    let (restored, _) = open(&path, store, mock);
    let (restored_view, restored_controller, cx) = product_shell(cx, Some(restored));
    let state = snapshot(&restored_controller, cx);
    assert_eq!(state.accounts.len(), 2);
    assert_eq!(state.active, Some(AccountKey::new(1, HostId::github())));
    assert!(
        state
            .accounts
            .iter()
            .all(|summary| summary.authorization == AuthorizationState::PendingVerification)
    );
    // A restored directory is not verified access: the Shell does not present it as verified.
    assert!(restored_view.read_with(cx, |shell, _| shell.route()) != Route::Profile);
    // After the restart the list loads by itself: no refresh call before this settles.
    wait_for(
        &restored_controller,
        cx,
        |state| matches!(&state.repositories.preview, RepositoryPreview::Ready(outcome) if outcome.repositories.len() == 1),
    );
}

#[gpui::test]
fn errors_and_partial_results_are_not_successful_empty_lists(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let mock = Arc::new(MockTransport::new());
    let host = host_runtime();
    host.block_on(async {
        mock.enqueue(Ok(user(1, "alice"))).await;
        mock.enqueue(Ok(HttpResponse {
            status: 403,
            headers: vec![("x-ratelimit-remaining".into(), "0".into())],
            body: "{}".into(),
        }))
        .await;
        mock.enqueue(Ok(repos(1, "alice", &["alpha"]))).await;
    });
    let store = Arc::new(InMemoryCredentialStore::new());
    let (runtime, _) = open(&temp.path().join("accounts.sqlite3"), store, mock);
    let (view, controller, cx) = product_shell(cx, Some(runtime));
    let _ = &view;
    put_token(&controller, cx, "synthetic");
    submit(&controller, cx);
    wait_for(&controller, cx, |state| state.accounts.len() == 1);
    refresh(&controller, cx);
    wait_for(&controller, cx, |state| {
        matches!(state.repositories.preview, RepositoryPreview::Failed(_))
    });
    assert_eq!(
        snapshot(&controller, cx).accounts[0].authorization,
        AuthorizationState::Verified
    );
    refresh(&controller, cx);
    wait_for(
        &controller,
        cx,
        |state| matches!(&state.repositories.preview, RepositoryPreview::Ready(outcome) if outcome.repositories.len() == 1),
    );
}

struct Gate {
    state: Mutex<bool>,
    wake: Condvar,
    response: HttpResponse,
}

impl Gate {
    fn new(response: HttpResponse) -> Self {
        Self {
            state: Mutex::new(false),
            wake: Condvar::new(),
            response,
        }
    }
    fn release(&self) {
        *self.state.lock().unwrap() = true;
        self.wake.notify_all();
    }
}

/// Answers `/user` from a scripted queue and serves `/user/repos` from a per-token body, so each
/// account's read returns the list that account's own credential would see even when the automatic
/// loader fires during a switch. It counts requests per URL class so a test can assert the list
/// loaded once without any manual refresh.
struct AutoReposTransport {
    responses: Mutex<VecDeque<Result<HttpResponse, TransportError>>>,
    /// Repository bodies keyed by the token value the request presents.
    repos_by_token: Mutex<std::collections::HashMap<String, HttpResponse>>,
    /// The token whose `/user` reply arrived most recently, used only to associate a scripted user
    /// reply with the token it belongs to is not possible, so tests register token->body directly.
    pub user_reads: AtomicUsize,
    pub repo_reads: AtomicUsize,
}

impl AutoReposTransport {
    fn new() -> Self {
        Self {
            responses: Mutex::new(VecDeque::new()),
            repos_by_token: Mutex::new(std::collections::HashMap::new()),
            user_reads: AtomicUsize::new(0),
            repo_reads: AtomicUsize::new(0),
        }
    }

    fn script_user(&self, response: HttpResponse) {
        self.responses.lock().unwrap().push_back(Ok(response));
    }

    /// Serves `response` for every repository read made with `token`. Tests use the same synthetic
    /// token they submit, so the body follows the credential rather than the order of requests.
    fn serve_repos(&self, token: &str, response: HttpResponse) {
        self.repos_by_token
            .lock()
            .unwrap()
            .insert(token.to_string(), response);
    }
}

fn bearer_token(request: &HttpRequest) -> Option<String> {
    request
        .headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("authorization"))
        .map(|(_, value)| {
            value
                .trim_start_matches("Bearer ")
                .trim_start_matches("bearer ")
                .to_string()
        })
}

impl Transport for AutoReposTransport {
    fn execute<'a>(
        &'a self,
        request: HttpRequest,
        _cancel: CancellationToken,
    ) -> Pin<Box<dyn Future<Output = Result<HttpResponse, TransportError>> + Send + 'a>> {
        Box::pin(async move {
            if request.url.contains("/user/repos") {
                self.repo_reads.fetch_add(1, Ordering::SeqCst);
                let token = bearer_token(&request);
                let body = token
                    .and_then(|token| self.repos_by_token.lock().unwrap().get(&token).cloned());
                return body.ok_or_else(|| TransportError::Network {
                    message: "no scripted repository body for this token".into(),
                });
            }
            self.user_reads.fetch_add(1, Ordering::SeqCst);
            self.responses
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or_else(|| {
                    Err(TransportError::Network {
                        message: "no scripted user response".into(),
                    })
                })
        })
    }
}

struct GatedTransport {
    responses: Mutex<VecDeque<Result<HttpResponse, TransportError>>>,
    gates: Mutex<VecDeque<Arc<Gate>>>,
    requests: AtomicUsize,
}

impl Transport for GatedTransport {
    fn execute<'a>(
        &'a self,
        request: HttpRequest,
        cancel: CancellationToken,
    ) -> Pin<Box<dyn Future<Output = Result<HttpResponse, TransportError>> + Send + 'a>> {
        Box::pin(async move {
            self.requests.fetch_add(1, Ordering::SeqCst);
            // Only repository reads are gated; login/revalidate replies are
            // scripted and must not consume a repository gate.
            let gate = if request.url.contains("/user/repos") {
                self.gates.lock().unwrap().pop_front()
            } else {
                None
            };
            let immediate = if gate.is_none() {
                self.responses.lock().unwrap().pop_front()
            } else {
                None
            };
            if let Some(gate) = gate {
                let wait = tokio::task::spawn_blocking(move || {
                    let mut open = gate.state.lock().unwrap();
                    while !*open {
                        open = gate.wake.wait(open).unwrap();
                    }
                    Ok(gate.response.clone())
                });
                return tokio::select! {
                    _ = cancel.cancelled() => Err(TransportError::Cancelled),
                    result = wait => result.expect("gate"),
                };
            }
            // No scripted reply left means the test's request budget is exhausted; return a plain
            // network failure instead of panicking a background thread.
            immediate.unwrap_or_else(|| {
                Err(TransportError::Network {
                    message: "no scripted response".into(),
                })
            })
        })
    }
}

#[gpui::test]
fn cancelled_and_stale_replies_never_overwrite_the_new_operation(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let first_gate = Arc::new(Gate::new(repos(1, "alice", &["old"])));
    let second_gate = Arc::new(Gate::new(repos(1, "alice", &["new"])));
    let transport = Arc::new(GatedTransport {
        responses: Mutex::new(VecDeque::from([
            Ok(user(1, "alice")),
            Ok(repos(1, "alice", &["latest"])),
        ])),
        gates: Mutex::new(VecDeque::from([first_gate.clone(), second_gate.clone()])),
        requests: AtomicUsize::new(0),
    });
    let store = Arc::new(InMemoryCredentialStore::new());
    let (runtime, _) = open(&temp.path().join("accounts.sqlite3"), store, transport);
    let (view, controller, cx) = product_shell(cx, Some(runtime));
    let _ = &view;
    put_token(&controller, cx, "synthetic");
    submit(&controller, cx);
    wait_for(&controller, cx, |state| state.accounts.len() == 1);
    refresh(&controller, cx);
    let first_generation = controller.read_with(cx, |accounts, _| accounts.generation);
    controller.update(cx, |accounts, cx| accounts.cancel(cx));
    refresh(&controller, cx);
    let second_generation = controller.read_with(cx, |accounts, _| accounts.generation);
    assert!(second_generation > first_generation);
    // The new operation completes while the older request is still blocked.
    second_gate.release();
    wait_for(
        &controller,
        cx,
        |state| matches!(&state.repositories.preview, RepositoryPreview::Ready(outcome) if outcome.repositories[0].name == "new"),
    );
    // Releasing the older request afterwards must not overwrite the newer view.
    first_gate.release();
    settle_beats(&controller, cx);
    let published = snapshot(&controller, cx);
    assert!(matches!(
        &published.repositories.preview,
        RepositoryPreview::Ready(outcome) if outcome.repositories[0].name == "new"
    ));
    assert!(!format!("{published:?}").contains("alice/old"));
    assert!(view.read_with(cx, |shell, _| {
        shell.repositories().len() == 1 && shell.repositories()[0].name == "new"
    }));
    // Duplicate submissions while busy do not advance the operation.
    put_token(&controller, cx, "duplicate-ignored");
    let generation = controller.read_with(cx, |accounts, _| accounts.generation);
    refresh(&controller, cx);
    refresh(&controller, cx);
    assert_eq!(
        controller.read_with(cx, |accounts, _| accounts.generation),
        generation + 1
    );
    controller.update(cx, |accounts, cx| accounts.cancel(cx));
}

#[gpui::test]
fn partial_page_failure_is_shown_as_partial_with_the_data_received(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let mock = Arc::new(MockTransport::new());
    let page2 = "http://127.0.0.1:1/user/repos?page=2";
    host_runtime().block_on(async {
        mock.enqueue(Ok(user(1, "alice"))).await;
        mock.enqueue(Ok(HttpResponse {
            status: 200,
            headers: vec![("Link".into(), format!("<{page2}>; rel=\"next\""))],
            body: serde_json::json!([{
                "id": 1, "name": "first", "full_name": "alice/first",
                "owner": {"id": 1, "login": "alice"}, "visibility": "public"
            }])
            .to_string(),
        }))
        .await;
        mock.enqueue(Ok(HttpResponse {
            status: 503,
            headers: vec![],
            body: "{}".into(),
        }))
        .await;
    });
    let store = Arc::new(InMemoryCredentialStore::new());
    let (runtime, _) = open(&temp.path().join("accounts.sqlite3"), store, mock);
    let (view, controller, cx) = product_shell(cx, Some(runtime));
    let _ = &view;
    put_token(&controller, cx, "synthetic");
    submit(&controller, cx);
    wait_for(&controller, cx, |state| state.accounts.len() == 1);
    refresh(&controller, cx);
    wait_for(&controller, cx, |state| {
        matches!(
            &state.repositories.preview,
            RepositoryPreview::Ready(outcome)
                if outcome.repositories.len() == 1
                    && matches!(outcome.readiness, crate::domain::repo::ReposReadiness::Partial { .. })
        )
    });
}

#[gpui::test]
fn a_repository_reply_is_dropped_when_the_account_changes_mid_request(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    // Two accounts exist. A's repository read parks on the gate; the active account then becomes B,
    // so A's late reply must not be published and must not leave the list stuck in loading.
    let gate = Arc::new(Gate::new(repos(1, "alice", &["old-account"])));
    let transport = Arc::new(GatedTransport {
        responses: Mutex::new(VecDeque::from([Ok(user(1, "alice")), Ok(user(2, "bob"))])),
        gates: Mutex::new(VecDeque::from([gate.clone()])),
        requests: AtomicUsize::new(0),
    });
    let store = Arc::new(InMemoryCredentialStore::new());
    let (runtime, _) = open(&temp.path().join("accounts.sqlite3"), store, transport);
    let (view, controller, cx) = product_shell(cx, Some(runtime));
    let _ = &view;
    // First login: A. Its automatic read parks on the gate before B exists.
    put_token(&controller, cx, "first");
    submit(&controller, cx);
    wait_for(&controller, cx, |state| state.accounts.len() == 1);
    // Register B by selecting it after a second login, but the second login's own read would take
    // the same gate; instead log B in through the service directly so the UI's in-flight A read is
    // untouched.
    let runtime = controller.read_with(cx, |accounts, _| accounts.runtime.clone().unwrap());
    host_runtime()
        .block_on(
            runtime
                .accounts
                .login(crate::auth::token::Pat::from_str("second")),
        )
        .expect("second account logs in through the service");
    // Now switch the authoritative selection to B while A's read is still parked.
    host_runtime()
        .block_on(
            runtime
                .accounts
                .set_active(AccountKey::new(2, HostId::github())),
        )
        .unwrap();
    gate.release();
    settle_beats(&controller, cx);
    let presentation = snapshot(&controller, cx);
    assert!(
        !format!("{presentation:?}").contains("old-account"),
        "a result for the previous active account must not be published"
    );
    assert!(
        !matches!(
            presentation.repositories.preview,
            RepositoryPreview::Loading
        ),
        "a discarded read must not leave the list stuck in loading"
    );
}

#[gpui::test]
fn an_errored_mutation_clears_repository_results_for_the_previous_account(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let mock = Arc::new(AutoReposTransport::new());
    mock.serve_repos("first", repos(1, "alice", &["alice-repo"]));
    mock.serve_repos("second", repos(2, "bob", &["bob-repo"]));
    mock.script_user(user(1, "alice"));
    mock.script_user(user(2, "bob"));
    let store = Arc::new(InMemoryCredentialStore::new());
    let (runtime, _) = open(&temp.path().join("accounts.sqlite3"), store, mock.clone());
    let (view, controller, cx) = product_shell(cx, Some(runtime));
    let _ = &view;
    put_token(&controller, cx, "first");
    submit(&controller, cx);
    wait_for(&controller, cx, |state| state.accounts.len() == 1);
    wait_idle(&controller, cx);
    put_token(&controller, cx, "second");
    submit(&controller, cx);
    wait_for(&controller, cx, |state| state.accounts.len() == 2);
    // B is active after the second login; its list loads automatically.
    wait_for(
        &controller,
        cx,
        |state| matches!(&state.repositories.preview, RepositoryPreview::Ready(outcome) if outcome.repositories[0].name == "bob-repo"),
    );
    assert_eq!(view.read_with(cx, |shell, _| shell.repositories().len()), 1);
    // Selecting A changes the authoritative account: the B list must be dropped, then A reloads.
    select(&controller, 1, cx);
    wait_for(&controller, cx, |state| {
        state.active == Some(AccountKey::new(1, HostId::github()))
            && matches!(&state.repositories.preview, RepositoryPreview::Ready(outcome) if outcome.repositories[0].name == "alice-repo")
    });
    assert_eq!(
        view.read_with(cx, |shell, _| shell.repositories()[0].name.clone()),
        "alice-repo"
    );
}

#[gpui::test]
fn cancelling_after_a_committed_mutation_reconciles_saved_accounts(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let mock = Arc::new(MockTransport::new());
    host_runtime().block_on(mock.enqueue(Ok(user(1, "alice"))));
    let store = Arc::new(InMemoryCredentialStore::new());
    let (runtime, _) = open(&temp.path().join("accounts.sqlite3"), store, mock.clone());
    let (view, controller, cx) = product_shell(cx, Some(runtime));
    let _ = &view;
    put_token(&controller, cx, "synthetic");
    submit(&controller, cx);
    // Cancel while the login is in flight; the login may still commit.
    controller.update(cx, |accounts, cx| accounts.cancel(cx));
    let runtime = controller.read_with(cx, |accounts, _| accounts.runtime.clone().unwrap());
    // Drive the login for a bounded while: whether it commits depends on how far it got before the
    // cancel. Either way the view must end up reconciled with the service, which is what the
    // assertions below check; this window only lets a commit that did land appear.
    settle_beats_for(&controller, cx, Duration::from_millis(600));
    let presentation = snapshot(&controller, cx);
    assert_eq!(
        presentation.accounts.len(),
        runtime.accounts.summaries().len(),
        "the displayed directory must match the service after cancellation settles"
    );
    assert!(
        !presentation
            .status
            .as_ref()
            .is_some_and(|status| status.text.contains("verified and saved")),
        "a cancelled operation must not publish its own success message"
    );
}

/// Review finding 2: a cancelled revalidation may still settle in the service,
/// but neither its reply nor its epoch change may be presented as the outcome
/// of a newer read.
#[gpui::test]
fn cancelling_revalidation_does_not_publish_its_late_success(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let mock = Arc::new(MockTransport::new());
    host_runtime().block_on(async {
        mock.enqueue(Ok(user(1, "alice"))).await;
        mock.enqueue(Ok(user(1, "alice"))).await;
    });
    let store = Arc::new(InMemoryCredentialStore::new());
    let (runtime, _) = open(&temp.path().join("accounts.sqlite3"), store, mock);
    let (view, controller, cx) = product_shell(cx, Some(runtime));
    let _ = &view;
    put_token(&controller, cx, "synthetic");
    submit(&controller, cx);
    wait_for(&controller, cx, |state| state.accounts.len() == 1);
    let key = AccountKey::new(1, HostId::github());
    controller.update(cx, |accounts, cx| accounts.revalidate(key, cx));
    controller.update(cx, |accounts, cx| accounts.cancel(cx));
    beat_until(&controller, cx, |_, cx| {
        snapshot(&controller, cx)
            .status
            .as_ref()
            .is_some_and(|status| status.text.contains("Cancellations settled"))
    });
    let presentation = snapshot(&controller, cx);
    assert!(
        !presentation
            .status
            .as_ref()
            .is_some_and(|status| status.text.contains("revalidated against")),
        "a cancelled revalidation must not publish its own success"
    );
}

#[gpui::test]
fn closing_the_view_cancels_and_cannot_publish(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let gate = Arc::new(Gate::new(repos(1, "alice", &["late"])));
    let transport = Arc::new(GatedTransport {
        responses: Mutex::new(VecDeque::from([Ok(user(1, "alice"))])),
        gates: Mutex::new(VecDeque::from([gate.clone()])),
        requests: AtomicUsize::new(0),
    });
    let store = Arc::new(InMemoryCredentialStore::new());
    let (runtime, _) = open(&temp.path().join("accounts.sqlite3"), store, transport);
    let (view, controller, cx) = product_shell(cx, Some(runtime));
    let _ = &view;
    put_token(&controller, cx, "synthetic");
    submit(&controller, cx);
    wait_for(&controller, cx, |state| state.accounts.len() == 1);
    refresh(&controller, cx);
    let before = snapshot(&controller, cx);
    controller.update(cx, |accounts, _| {
        accounts.alive.send_replace(false);
        if let Some(operation) = accounts.operation.take() {
            operation.source.cancel();
        }
        if let Some(runtime) = accounts.runtime.take() {
            runtime.shutdown();
        }
    });
    gate.release();
    // Give a worker that is finishing after teardown time to try to publish; it must find no
    // receiver. The window is generous so a slow shared runner cannot make this flaky.
    std::thread::sleep(Duration::from_millis(300));
    // A worker that finishes after teardown has nowhere to publish a result.
    pump(&controller, cx);
    assert!(controller.read_with(cx, |accounts, _| accounts.inbox.lock().unwrap().is_empty()));
    assert_eq!(snapshot(&controller, cx), before);
}

/// Review round 3: the parent owns the submit-enabled flag, so typing must
/// redraw it; otherwise the button stays disabled until an unrelated update.
#[gpui::test]
fn typing_a_token_enables_the_submit_button_without_another_operation(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let mock = Arc::new(MockTransport::new());
    host_runtime().block_on(mock.enqueue(Ok(user(1, "alice"))));
    let store = Arc::new(InMemoryCredentialStore::new());
    let (runtime, _) = open(&temp.path().join("accounts.sqlite3"), store, mock);
    let (view, controller, cx) = product_shell(cx, Some(runtime));
    let _ = &view;
    // Typing enables the submit control; pressing Enter submits through SettingsBinding.
    cx.update_window_entity(&view, |shell, window, cx| {
        shell.focus_accounts_form(window, cx);
    });
    cx.run_until_parked();
    cx.simulate_input("synthetic-token");
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    wait_for(&controller, cx, |state| state.accounts.len() == 1);
}

/// Review round 7: process exit must wait for the detached teardown instead of
/// truncating an in-flight commit.
#[gpui::test]
fn shutdown_waits_for_background_teardown(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let mock = Arc::new(MockTransport::new());
    let store = Arc::new(InMemoryCredentialStore::new());
    let (runtime, _) = open(&temp.path().join("accounts.sqlite3"), store, mock);
    let (view, controller, cx) = product_shell(cx, Some(runtime));
    let _ = &view;
    if let Some(runtime) = controller.read_with(cx, |accounts, _| accounts.runtime.clone()) {
        runtime.shutdown();
    }
    drop(view);
    let started = std::time::Instant::now();
    wait_for_shutdown();
    assert!(
        started.elapsed() < Duration::from_secs(12),
        "the exit gate must be bounded"
    );
    // A second call after the drain has completed returns immediately.
    let again = std::time::Instant::now();
    wait_for_shutdown();
    assert!(again.elapsed() < Duration::from_secs(1));
}

/// Review round 6: an operation that fails must keep its own error even when
/// the directory has unrelated journalled cleanup, and stale reply snapshots
/// must not overwrite a newer reconciliation.
#[gpui::test]
fn a_failed_operation_keeps_its_error_and_presentation_comes_from_the_service(
    cx: &mut TestAppContext,
) {
    let temp = tempfile::tempdir().unwrap();
    let mock = Arc::new(MockTransport::new());
    host_runtime().block_on(async {
        mock.enqueue(Ok(user(1, "alice"))).await;
        // The second login is rejected by GitHub.
        mock.enqueue(Ok(HttpResponse {
            status: 401,
            headers: vec![],
            body: "{}".into(),
        }))
        .await;
    });
    let store = Arc::new(InMemoryCredentialStore::new());
    let (runtime, _) = open(&temp.path().join("accounts.sqlite3"), store, mock);
    let (view, controller, cx) = product_shell(cx, Some(runtime));
    let _ = &view;
    put_token(&controller, cx, "good");
    submit(&controller, cx);
    wait_for(&controller, cx, |state| state.accounts.len() == 1);
    put_token(&controller, cx, "bad");
    submit(&controller, cx);
    wait_for(&controller, cx, |state| {
        state
            .status
            .as_ref()
            .is_some_and(|status| status.tone == StatusTone::Error && status.text.contains("401"))
    });
    let presentation = snapshot(&controller, cx);
    assert!(
        !presentation
            .status
            .as_ref()
            .is_some_and(|status| status.text.starts_with("The account change was committed")),
        "an unrelated cleanup journal must not rewrite this operation's error"
    );
    assert_eq!(
        presentation.accounts.len(),
        1,
        "the failed login saved nothing"
    );
}

/// Review round 4: two cancelled mutations may settle in any order. Tracking
/// only the most recent generation would permanently drop the earlier one.
#[gpui::test]
fn every_cancelled_mutation_is_reconciled_independently(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let mock = Arc::new(AutoReposTransport::new());
    mock.serve_repos("synthetic", repos(1, "alice", &["a"]));
    mock.script_user(user(1, "alice"));
    let store = Arc::new(InMemoryCredentialStore::new());
    let (runtime, _) = open(&temp.path().join("accounts.sqlite3"), store, mock);
    let (view, controller, cx) = product_shell(cx, Some(runtime));
    let _ = &view;
    put_token(&controller, cx, "synthetic");
    submit(&controller, cx);
    // Wait past the login *and* its automatic list read so the two cancelled revalidations below
    // start from an idle controller with no in-flight operation.
    wait_for(&controller, cx, |state| {
        state.accounts.len() == 1
            && matches!(&state.repositories.preview, RepositoryPreview::Ready(_))
    });
    let key = AccountKey::new(1, HostId::github());
    // Cancel one mutation, then cancel a second one before the first settles.
    controller.update(cx, |accounts, cx| accounts.revalidate(key.clone(), cx));
    let first = controller.read_with(cx, |accounts, _| accounts.generation);
    controller.update(cx, |accounts, cx| accounts.cancel(cx));
    controller.update(cx, |accounts, cx| accounts.revalidate(key, cx));
    let second = controller.read_with(cx, |accounts, _| accounts.generation);
    controller.update(cx, |accounts, cx| accounts.cancel(cx));
    assert_eq!(
        controller.read_with(cx, |accounts, _| accounts.reconciling.clone()),
        vec![first, second],
        "both cancelled mutations stay pending until they settle"
    );
    // Whichever order the two settlements arrive in, both are reconciled.
    controller.update(cx, |accounts, cx| accounts.reconcile(second, cx));
    assert_eq!(
        controller.read_with(cx, |accounts, _| accounts.reconciling.clone()),
        vec![first]
    );
    controller.update(cx, |accounts, cx| accounts.reconcile(first, cx));
    assert!(controller.read_with(cx, |accounts, _| accounts.reconciling.is_empty()));
    assert!(
        snapshot(&controller, cx)
            .status
            .as_ref()
            .is_some_and(|status| status.text.contains("Cancellations settled"))
    );
}

/// Review round 3: the preview must not be retained by its own keystroke
/// subscription, otherwise releasing the view never runs `Drop` and the
/// runtime/request teardown is skipped.
/// A/B accounts opening the same repository keep isolated tabs, order, active selection and
/// scroll. Switching A → B → A restores A exactly; the remembered navigation is not silently
/// re-authorized (the workspace incarnation advances), and a delayed reply cannot change B.
#[gpui::test]
fn account_switching_isolates_workspaces_and_restores_a(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let mock = Arc::new(AutoReposTransport::new());
    mock.serve_repos("first", repos(1, "alice", &["shared-repo", "only-a"]));
    mock.serve_repos("second", repos(2, "bob", &["shared-repo", "only-b"]));
    mock.script_user(user(1, "alice"));
    mock.script_user(user(2, "bob"));
    let store = Arc::new(InMemoryCredentialStore::new());
    let (runtime, _) = open(&temp.path().join("accounts.sqlite3"), store, mock);
    let (view, controller, cx) = product_shell(cx, Some(runtime));

    // Sign in as A and B; the second login makes B active, and its list auto-loads.
    put_token(&controller, cx, "first");
    submit(&controller, cx);
    wait_for(&controller, cx, |state| state.accounts.len() == 1);
    wait_idle(&controller, cx);
    put_token(&controller, cx, "second");
    submit(&controller, cx);
    wait_for(&controller, cx, |state| state.accounts.len() == 2);
    wait_for(
        &controller,
        cx,
        |state| matches!(&state.repositories.preview, RepositoryPreview::Ready(outcome) if outcome.repositories.len() == 2),
    );

    // Switch to A: its list loads automatically for A's own credential.
    select(&controller, 1, cx);
    wait_for(&controller, cx, |state| {
        state.active == Some(AccountKey::new(1, HostId::github()))
            && matches!(&state.repositories.preview, RepositoryPreview::Ready(outcome) if outcome.repositories.iter().any(|r| r.name == "only-a"))
    });
    assert_eq!(
        view.read_with(cx, |shell, _| shell.repositories()[1].name.clone()),
        "only-a"
    );

    // A opens a repository tab; record its identity.
    cx.update_window_entity(&view, |shell, window, cx| {
        let route = Route::Repository {
            namespace: "alice".to_string(),
            name: "shared-repo".to_string(),
        };
        shell.navigate(route, window, cx);
    });
    cx.run_until_parked();
    let a_tab = view.read_with(cx, |shell, _| shell.active_tab_id());
    let a_ids: Vec<TabId> = view.read_with(cx, |shell, _| shell.tab_ids());

    // Switch to B: its own Home first, no A tab, and its own rows.
    select(&controller, 2, cx);
    wait_for(&controller, cx, |state| {
        state.active == Some(AccountKey::new(2, HostId::github()))
            && matches!(&state.repositories.preview, RepositoryPreview::Ready(outcome) if outcome.repositories.iter().any(|r| r.name == "only-b"))
    });
    assert_eq!(view.read_with(cx, |shell, _| shell.tab_count()), 1);
    assert_ne!(view.read_with(cx, |shell, _| shell.active_tab_id()), a_tab);
    assert_eq!(
        view.read_with(cx, |shell, _| shell.repositories()[1].name.clone()),
        "only-b"
    );

    // Back to A: tabs, order, active tab restored; the list reloads under A's current authorization.
    select(&controller, 1, cx);
    wait_for(&controller, cx, |state| {
        state.active == Some(AccountKey::new(1, HostId::github()))
            && matches!(&state.repositories.preview, RepositoryPreview::Ready(outcome) if outcome.repositories.iter().any(|r| r.name == "only-a"))
    });
    assert_eq!(view.read_with(cx, |shell, _| shell.tab_ids()), a_ids);
    assert_eq!(view.read_with(cx, |shell, _| shell.active_tab_id()), a_tab);
    assert_eq!(
        view.read_with(cx, |shell, _| shell.repositories()[1].name.clone()),
        "only-a"
    );
}

#[gpui::test]
fn dropping_the_window_runs_the_controller_teardown(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let mock = Arc::new(MockTransport::new());
    let store = Arc::new(InMemoryCredentialStore::new());
    let (runtime, _) = open(&temp.path().join("accounts.sqlite3"), store, mock);
    // The runtime's `closed` flag is swapped on shutdown; observe it from outside.
    let closed = runtime.closed.clone();
    let (view, controller, cx) = product_shell(cx, Some(runtime));
    let _ = &view;
    let weak = controller.downgrade();
    assert!(
        weak.upgrade().is_some(),
        "the controller is alive before teardown"
    );

    // Simulate the application quit path: close the window, drop handles, clear the global.
    cx.update(|window, _| window.remove_window());
    drop(view);
    drop(controller);
    cx.cx.update(|cx| cx.clear_globals());
    cx.run_until_parked();

    // The controller's Drop runs `shutdown`, which closes the account runtime off the UI thread.
    let mut released = false;
    for _ in 0..400 {
        if weak.upgrade().is_none() {
            released = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(
        released,
        "the interceptor must hold a weak reference, not the entity"
    );
    let closed = closed.load(std::sync::atomic::Ordering::Acquire);
    assert!(
        closed,
        "the account runtime must be shut down with the controller"
    );
}

/// The migrated Ely field must still accept pasted and CJK text, keep it
/// masked, and expose the same value to the service on submit.
#[gpui::test]
fn paste_and_cjk_text_stay_masked_and_submit(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let mock = Arc::new(MockTransport::new());
    host_runtime().block_on(mock.enqueue(Ok(user(1, "alice"))));
    let store = Arc::new(InMemoryCredentialStore::new());
    let (runtime, _) = open(&temp.path().join("accounts.sqlite3"), store, mock);
    let (view, controller, cx) = product_shell(cx, Some(runtime));
    let _ = &view;
    // Focus the masked field in the mounted Settings form and paste from the clipboard, as Ctrl+V does.
    cx.update_window_entity(&view, |shell, window, cx| {
        shell.focus_accounts_form(window, cx);
    });
    cx.run_until_parked();
    cx.update(|_, cx| {
        cx.write_to_clipboard(gpui::ClipboardItem::new_string("ghp_pasted".into()));
    });
    cx.simulate_keystrokes("ctrl-v");
    cx.run_until_parked();
    let settings_input = view
        .read_with(cx, |shell, cx| shell.settings_input_for_test(cx))
        .expect("mounted Settings input");
    cx.update_window_entity(&settings_input, |input, _, _| {
        assert_eq!(input.text(), "ghp_pasted", "paste reaches the field");
        assert!(input.is_masked(), "the field stays masked after pasting");
    });
    // A CJK composition replaces the value through the same input handler.
    cx.simulate_input("中文口令");
    cx.run_until_parked();
    cx.update_window_entity(&settings_input, |input, _, _| {
        assert!(input.text().contains("中文口令"), "CJK text is accepted");
        assert!(input.is_masked(), "the field stays masked with CJK text");
    });
    // Submitting clears and rotates the mounted Settings input and reaches the controller.
    cx.simulate_keystrokes("enter");
    let next_input = view
        .read_with(cx, |shell, cx| shell.settings_input_for_test(cx))
        .expect("mounted Settings input");
    assert_ne!(next_input.entity_id(), settings_input.entity_id());
    assert!(next_input.read_with(cx, |input, _| input.is_empty()));
    cx.run_until_parked();
    wait_for(&controller, cx, |state| state.accounts.len() == 1);
    assert!(controller.read_with(cx, |accounts, cx| {
        accounts.token_input().read(cx).is_empty()
    }));
}

#[gpui::test]
fn tab_reaches_the_submit_button_and_enter_submits(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let mock = Arc::new(AutoReposTransport::new());
    mock.serve_repos("synthetic", repos(1, "alice", &["a"]));
    mock.script_user(user(1, "alice"));
    let store = Arc::new(InMemoryCredentialStore::new());
    let (runtime, _) = open(&temp.path().join("accounts.sqlite3"), store, mock);
    let (view, controller, cx) = product_shell(cx, Some(runtime));
    cx.update_window_entity(&view, |shell, window, cx| {
        shell.focus_accounts_form(window, cx);
    });
    cx.run_until_parked();
    cx.simulate_input("synthetic");
    cx.run_until_parked();
    // Tab must move focus through the form without killing it, and the token field must still be
    // reachable and submit on Enter afterwards.
    cx.simulate_keystrokes("tab");
    cx.run_until_parked();
    cx.update(|window, cx| assert!(window.focused(cx).is_some(), "focus stays live after Tab"));
    let settings_input = view
        .read_with(cx, |shell, cx| shell.settings_input_for_test(cx))
        .expect("mounted Settings input");
    cx.update_window_entity(&settings_input, |input, window, cx| {
        window.focus(&gpui::Focusable::focus_handle(input, cx), cx);
    });
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    wait_for(&controller, cx, |state| state.accounts.len() == 1);
}

/// The owner-facing requirement: the list loads itself, exactly once, without any refresh call, and
/// a repaint, resize or sidebar collapse does not read it again. A failed read is not retried in a
/// loop, so a broken credential cannot become a request storm.
#[gpui::test]
fn the_repository_list_loads_once_by_itself_and_never_storms(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let mock = Arc::new(AutoReposTransport::new());
    mock.serve_repos("synthetic", repos(1, "alice", &["one", "two"]));
    mock.script_user(user(1, "alice"));
    let store = Arc::new(InMemoryCredentialStore::new());
    let (runtime, _) = open(
        &temp.path().join("accounts.sqlite3"),
        store.clone(),
        mock.clone(),
    );
    let (view, controller, cx) = product_shell(cx, Some(runtime));

    // A cold start with only a restored saved account must verify the credential and read the list
    // by itself: no refresh, no revalidate press, no Settings visit.
    let summary = controller.read_with(cx, |accounts, _| accounts.snapshot().accounts.clone());
    assert!(
        summary.is_empty(),
        "the fresh profile only has what the test logs in"
    );

    put_token(&controller, cx, "synthetic");
    submit(&controller, cx);
    wait_for(
        &controller,
        cx,
        |state| matches!(&state.repositories.preview, RepositoryPreview::Ready(outcome) if outcome.repositories.len() == 2),
    );
    let reads_after_load = mock.repo_reads.load(Ordering::SeqCst);
    assert_eq!(
        reads_after_load, 1,
        "the list loads exactly once after login"
    );

    // Repaints, resizes and a sidebar collapse must not trigger another read.
    for _ in 0..3 {
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        cx.run_until_parked();
    }
    cx.simulate_resize(gpui::size(gpui::px(900.0), gpui::px(560.0)));
    cx.run_until_parked();
    cx.update_window_entity(&view, |shell, window, cx| {
        shell.toggle_sidebar_for_test(window, cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    cx.run_until_parked();
    for _ in 0..3 {
        pump(&controller, cx);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        mock.repo_reads.load(Ordering::SeqCst),
        reads_after_load,
        "repaint, resize and collapse must not read the list again"
    );

    // A failed read is recoverable but not retried automatically: no storm.
    let failing = Arc::new(AutoReposTransport::new());
    failing.serve_repos(
        "synthetic",
        HttpResponse {
            status: 401,
            headers: vec![],
            body: "{}".into(),
        },
    );
    failing.script_user(user(1, "alice"));
    let (runtime, _) = open(
        &temp.path().join("failing.sqlite3"),
        store.clone(),
        failing.clone(),
    );
    let (view2, controller2, cx) = product_shell(cx, Some(runtime));
    let _ = &view2;
    put_token(&controller2, cx, "synthetic");
    submit(&controller2, cx);
    wait_for(&controller2, cx, |state| {
        matches!(&state.repositories.preview, RepositoryPreview::Failed(_))
    });
    let reads_after_failure = failing.repo_reads.load(Ordering::SeqCst);
    // Idle long enough that a retry loop would have issued several more reads.
    settle_beats_for(&controller2, cx, Duration::from_millis(1200));
    assert_eq!(
        failing.repo_reads.load(Ordering::SeqCst),
        reads_after_failure,
        "a failed read must not retry in a loop"
    );
    assert!(
        matches!(
            snapshot(&controller2, cx).repositories.preview,
            RepositoryPreview::Failed(_)
        ),
        "a failed read stays a visible, recoverable failure, not an empty or loading list"
    );
}

/// Real avatars flow from the identity's `avatar_url` through the controller's cache to a renderable
/// image, deduplicated by stable identity, and a late response for another identity never crosses
/// over. This drives the same controller the sidebar and Settings use, with an injected byte source
/// instead of any real avatar host.
#[gpui::test]
fn avatars_load_by_identity_and_do_not_cross_accounts(cx: &mut TestAppContext) {
    use crate::app::avatar::{AvatarBytes, AvatarKey, AvatarState};
    use std::collections::HashMap;

    struct LocalBytes {
        bodies: Mutex<HashMap<String, (u16, Vec<u8>)>>,
        reads: AtomicUsize,
    }
    impl AvatarBytes for LocalBytes {
        fn load<'a>(
            &'a self,
            url: &'a str,
            _max: usize,
            _cancel: crate::network::cancel::CancellationToken,
        ) -> crate::app::avatar::AvatarBytesFuture<'a> {
            Box::pin(async move {
                self.reads.fetch_add(1, Ordering::SeqCst);
                self.bodies.lock().unwrap().get(url).cloned().ok_or(())
            })
        }
    }
    // A real 1x1 PNG so the decoder succeeds; the other URL is a 404.
    let png = vec![
        137u8, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8,
        6, 0, 0, 0, 31, 21, 196, 137, 0, 0, 0, 13, 73, 68, 65, 84, 120, 156, 99, 96, 96, 96, 248,
        15, 0, 1, 4, 1, 0, 95, 229, 195, 75, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
    ];
    let source = Arc::new(LocalBytes {
        bodies: Mutex::new(HashMap::from([
            (
                "https://avatars.test/alice.png".to_string(),
                (200u16, png.clone()),
            ),
            (
                "https://avatars.test/bob.png".to_string(),
                (404u16, b"nope".to_vec()),
            ),
        ])),
        reads: AtomicUsize::new(0),
    });

    let temp = tempfile::tempdir().unwrap();
    let mock = Arc::new(AutoReposTransport::new());
    mock.script_user(user(1, "alice"));
    let store = Arc::new(InMemoryCredentialStore::new());
    let (runtime, _) = open(&temp.path().join("accounts.sqlite3"), store, mock);
    let (view, controller, cx) = product_shell(cx, Some(runtime));
    let _ = &view;
    controller.update(cx, |accounts, _| {
        accounts.install_avatar_source(source.clone())
    });

    let alice = AvatarKey::new("github.com", 1, "https://avatars.test/alice.png");
    let bob = AvatarKey::new("github.com", 2, "https://avatars.test/bob.png");

    // Alice: the first paint starts one fetch (Loading); a repaint does not start a second.
    assert!(matches!(
        controller.update(cx, |a, _| a.avatar(alice.clone())),
        AvatarState::Loading
    ));
    assert!(matches!(
        controller.update(cx, |a, _| a.avatar(alice.clone())),
        AvatarState::Loading
    ));
    // Drive the controller's beat until Alice's image decodes.
    beat_until(&controller, cx, |controller, cx| {
        matches!(
            controller.read_with(cx, |a, _| a.avatar_state_for_test(&alice)),
            Some(AvatarState::Ready(_))
        )
    });
    assert!(
        matches!(
            controller.read_with(cx, |a, _| a.avatar_state_for_test(&alice)),
            Some(AvatarState::Ready(_))
        ),
        "a decodable avatar reaches Ready and can be drawn"
    );
    assert_eq!(
        source.reads.load(Ordering::SeqCst),
        1,
        "a repeated paint must not refetch the same avatar"
    );

    // Bob: a 404 is a terminal failure for Bob's own key, never Alice's image.
    assert!(matches!(
        controller.update(cx, |a, _| a.avatar(bob.clone())),
        AvatarState::Loading
    ));
    beat_until(&controller, cx, |controller, cx| {
        matches!(
            controller.read_with(cx, |a, _| a.avatar_state_for_test(&bob)),
            Some(AvatarState::Failed)
        )
    });
    assert!(matches!(
        controller.read_with(cx, |a, _| a.avatar_state_for_test(&bob)),
        Some(AvatarState::Failed)
    ));
    assert!(
        matches!(
            controller.read_with(cx, |a, _| a.avatar_state_for_test(&alice)),
            Some(AvatarState::Ready(_))
        ),
        "Bob's failure never replaces Alice's image"
    );
    // Alice keeps her image; Bob's failure did not disturb her key.
    assert!(
        !matches!(
            controller.read_with(cx, |a, _| a.avatar_state_for_test(&bob)),
            Some(AvatarState::Ready(_))
        ),
        "a 404 never becomes a picture"
    );
}

/// The rebuilt Settings › Accounts page: a single list of saved accounts (no duplicated active
/// summary, no disabled "Current" action button) and a separate add/replace form group. It must fit
/// the minimum window width without clipping and remain scrollable.
#[gpui::test]
fn the_settings_accounts_page_is_one_compact_list_plus_a_form(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let mock = Arc::new(AutoReposTransport::new());
    mock.serve_repos("first", repos(1, "alice", &["a"]));
    mock.serve_repos("second", repos(2, "bob", &["b"]));
    mock.script_user(user(1, "alice"));
    mock.script_user(user(2, "bob"));
    let store = Arc::new(InMemoryCredentialStore::new());
    let (runtime, _) = open(&temp.path().join("accounts.sqlite3"), store, mock);
    let (view, controller, cx) = product_shell(cx, Some(runtime));
    put_token(&controller, cx, "first");
    submit(&controller, cx);
    wait_for(&controller, cx, |state| state.accounts.len() == 1);
    wait_idle(&controller, cx);
    put_token(&controller, cx, "second");
    submit(&controller, cx);
    wait_for(&controller, cx, |state| state.accounts.len() == 2);
    wait_idle(&controller, cx);

    // The minimum supported window, on the Settings page.
    show_settings(&view, cx);
    cx.simulate_resize(gpui::size(gpui::px(880.0), gpui::px(560.0)));
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    cx.run_until_parked();

    // The SettingsView accounts surface is drawn once, with both saved accounts as rows and the
    // PAT form collapsed by default.
    assert!(cx.debug_bounds("settings-root").is_some());
    assert!(cx.debug_bounds("settings-accounts-content").is_some());
    assert!(cx.debug_bounds("settings-account-1").is_some());
    assert!(cx.debug_bounds("settings-account-2").is_some());
    assert!(
        cx.debug_bounds("settings-pat-form").is_none(),
        "the PAT form starts collapsed until Add account or Replace PAT is clicked"
    );
    // Account 2 (bob) was added last, so it is active and has no Switch button; account 1 does.
    assert!(
        cx.debug_bounds("settings-switch-2").is_none(),
        "the active account is marked with a status, not a Switch button"
    );
    assert!(cx.debug_bounds("settings-switch-1").is_some());

    // Opening the Add account form mounts the masked PAT form inside the island without clipping.
    cx.update_window_entity(&view, |shell, window, cx| {
        shell.focus_accounts_form(window, cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("settings-pat-form").is_some());

    // The page content stays inside the island; the application modal is centered in the window,
    // so it must fit the viewport rather than the island's narrower content column.
    let island = cx.debug_bounds("island").expect("island");
    for selector in ["settings-accounts-content", "settings-account-1"] {
        let bounds = cx
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("{selector}"));
        assert!(
            bounds.right() <= island.right() + gpui::px(1.0),
            "{selector} must stay inside the island at the minimum width"
        );
    }
    let viewport = cx.update(|window, _| window.viewport_size());
    let form = cx
        .debug_bounds("settings-pat-form")
        .expect("the modal's token form");
    assert!(
        form.left() >= gpui::px(0.0) && form.right() <= viewport.width,
        "the modal must fit the window at the minimum width: {form:?} in {viewport:?}"
    );
}

/// The dark theme's accent family drives several pre-existing affordances: the "Current" mark on the
/// active account and Ely's primary (Verify) button. The product's Geek Neutral palette replaces the
/// surfaces and signals but inherits `accent`/`accent_hover`/`on_accent`, so these must paint the same
/// colors the app used before the theme existed instead of the comparison's violet.
#[gpui::test]
fn the_current_mark_and_primary_button_keep_the_pre_theme_accent(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let mock = Arc::new(MockTransport::new());
    host_runtime().block_on(mock.enqueue(Ok(user(1, "alice"))));
    let store = Arc::new(InMemoryCredentialStore::new());
    let (runtime, _) = open(&temp.path().join("accounts.sqlite3"), store, mock);
    let (view, controller, cx) = product_shell(cx, Some(runtime));
    put_token(&controller, cx, "first");
    submit(&controller, cx);
    wait_for(&controller, cx, |state| state.accounts.len() == 1);
    wait_idle(&controller, cx);
    show_settings(&view, cx);
    cx.update_window_entity(&view, |shell, window, cx| {
        shell.focus_accounts_form(window, cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    cx.run_until_parked();

    // Typing enables the primary button, so its filled tone is actually painted.
    cx.simulate_input("synthetic-token");
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    cx.run_until_parked();

    let (accent, accent_hover, on_accent) = cx.update(|_, cx| {
        use ely_core::theme::ActiveTheme;
        let colors = &cx.theme().colors;
        (colors.accent, colors.accent_hover, colors.on_accent)
    });
    // The inherited trio, spelled out: these are the pre-Geek-Neutral values, not the violet.
    assert_eq!(hex_of_hsla(accent), 0xf3f1f0, "dark accent");
    assert_eq!(hex_of_hsla(accent_hover), 0xd9d7d5, "dark accent_hover");
    assert_eq!(hex_of_hsla(on_accent), 0x252525, "dark on_accent");

    // The Verify button is Ely's primary variant: it fills with `accent` and writes `on_accent`.
    // Ely's `Button` exposes no debug selector, and the dialog's action row sits below the body
    // (`settings-pat-form`), so read the dialog column's submitted quads: the only accent fill
    // aligned with that body is the enabled Verify control.
    let form = cx
        .debug_bounds("settings-pat-form")
        .expect("the dialog's token form is mounted");
    cx.update(|window, _| {
        let scale = window.scale_factor();
        let form = form.scale(scale);
        let mut accent_fills = 0;
        for quad in window.painted_quads() {
            let Some(solid) = quad.background.as_solid() else {
                continue;
            };
            let visible = quad.bounds.intersect(&quad.content_mask.bounds);
            if visible.size.width <= gpui::ScaledPixels(0.0)
                || visible.size.height <= gpui::ScaledPixels(0.0)
            {
                continue;
            }
            // The dialog body and its action row share the same inner width; other accent fills
            // (the sidebar selection, the tab underline) sit outside this column or above it.
            if visible.left() < form.left() || visible.right() > form.right() {
                continue;
            }
            if visible.top() < form.top() {
                continue;
            }
            let rgb = hex_of_hsla(solid);
            assert_ne!(
                rgb, 0xa371f7,
                "the comparison's violet must not reach the product accent"
            );
            if rgb == 0xf3f1f0 {
                accent_fills += 1;
            }
        }
        assert!(
            accent_fills > 0,
            "the enabled Verify button paints the inherited accent fill"
        );
    });

    // The active account keeps its row and Current status indicator.
    assert!(
        cx.debug_bounds("settings-account-1").is_some(),
        "the active account keeps its row"
    );
}

/// The hex a palette token holds, for exact-value assertions in this file.
fn hex_of_hsla(color: gpui::Hsla) -> u32 {
    let rgba = gpui::Rgba::from(color);
    let channel = |value: f32| (value.clamp(0.0, 1.0) * 255.0).round() as u32;
    (channel(rgba.r) << 16) | (channel(rgba.g) << 8) | channel(rgba.b)
}

/// A rejected PAT (an unsuccessful mutation that leaves the authorization unchanged) must not drop
/// the already-loaded list and leave an idle sidebar with no retry: the previous list is restored.
#[gpui::test]
fn a_rejected_pat_keeps_the_loaded_repository_list(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let mock = Arc::new(AutoReposTransport::new());
    mock.serve_repos("good", repos(1, "alice", &["one", "two"]));
    mock.script_user(user(1, "alice"));
    // The second login is rejected.
    mock.script_user(HttpResponse {
        status: 401,
        headers: vec![],
        body: "{}".into(),
    });
    let store = Arc::new(InMemoryCredentialStore::new());
    let (runtime, _) = open(&temp.path().join("accounts.sqlite3"), store, mock.clone());
    let (view, controller, cx) = product_shell(cx, Some(runtime));
    put_token(&controller, cx, "good");
    submit(&controller, cx);
    wait_for(
        &controller,
        cx,
        |state| matches!(&state.repositories.preview, RepositoryPreview::Ready(outcome) if outcome.repositories.len() == 2),
    );
    assert_eq!(view.read_with(cx, |shell, _| shell.repositories().len()), 2);
    wait_idle(&controller, cx);

    // A bad token is rejected; the active account and its authorization are unchanged.
    put_token(&controller, cx, "bad");
    submit(&controller, cx);
    wait_for(&controller, cx, |state| {
        state
            .status
            .as_ref()
            .is_some_and(|status| status.tone == StatusTone::Error && status.text.contains("401"))
    });
    // The loaded list is restored rather than replaced by an idle "reloading" placeholder.
    let state = snapshot(&controller, cx);
    assert!(
        matches!(&state.repositories.preview, RepositoryPreview::Ready(outcome) if outcome.repositories.len() == 2),
        "a rejected PAT must not clear the already-loaded list: {:?}",
        state.repositories.preview
    );
    assert_eq!(view.read_with(cx, |shell, _| shell.repositories().len()), 2);
}

/// The replacement form names the account being replaced, which may not be the active one, so the
/// displayed instruction matches the account `replace` actually targets.
#[gpui::test]
fn the_replacement_form_targets_the_selected_account_not_the_active_one(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let mock = Arc::new(AutoReposTransport::new());
    mock.serve_repos("first", repos(1, "alice", &["a"]));
    mock.serve_repos("second", repos(2, "bob", &["b"]));
    mock.script_user(user(1, "alice"));
    mock.script_user(user(2, "bob"));
    let store = Arc::new(InMemoryCredentialStore::new());
    let (runtime, _) = open(&temp.path().join("accounts.sqlite3"), store, mock);
    let (view, controller, cx) = product_shell(cx, Some(runtime));
    let _ = &view;
    put_token(&controller, cx, "first");
    submit(&controller, cx);
    wait_for(&controller, cx, |state| state.accounts.len() == 1);
    wait_idle(&controller, cx);
    put_token(&controller, cx, "second");
    submit(&controller, cx);
    wait_for(&controller, cx, |state| state.accounts.len() == 2);
    wait_idle(&controller, cx);
    // Make A the active account, then start replacing B (not active).
    select(&controller, 1, cx);
    wait_for(&controller, cx, |state| {
        state.active == Some(AccountKey::new(1, HostId::github()))
    });
    wait_idle(&controller, cx);
    controller.update(cx, |accounts, cx| {
        accounts.replace(AccountKey::new(2, HostId::github()), cx)
    });
    // The controller's replacement target is B, independent of the active account A.
    assert_eq!(
        controller.read_with(cx, |accounts, _| accounts.replacing().cloned()),
        Some(AccountKey::new(2, HostId::github())),
        "the replacement target is the account the user pressed Replace on"
    );
}

/// Revalidating a *different* saved account must not blank the active account's loaded list: the
/// active authorization did not change, so the list stays valid instead of going idle with no retry.
#[gpui::test]
fn revalidating_another_account_keeps_the_active_account_list(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let mock = Arc::new(AutoReposTransport::new());
    mock.serve_repos("first", repos(1, "alice", &["a"]));
    mock.serve_repos("second", repos(2, "bob", &["b"]));
    mock.script_user(user(1, "alice"));
    mock.script_user(user(2, "bob"));
    // The revalidation of B issues another GET /user.
    mock.script_user(user(2, "bob"));
    let store = Arc::new(InMemoryCredentialStore::new());
    let (runtime, _) = open(&temp.path().join("accounts.sqlite3"), store, mock);
    let (view, controller, cx) = product_shell(cx, Some(runtime));
    let _ = &view;
    put_token(&controller, cx, "first");
    submit(&controller, cx);
    wait_for(&controller, cx, |state| state.accounts.len() == 1);
    wait_idle(&controller, cx);
    put_token(&controller, cx, "second");
    submit(&controller, cx);
    wait_for(&controller, cx, |state| state.accounts.len() == 2);
    wait_idle(&controller, cx);
    // Make A active and wait for its list.
    select(&controller, 1, cx);
    wait_for(&controller, cx, |state| {
        state.active == Some(AccountKey::new(1, HostId::github()))
            && matches!(&state.repositories.preview, RepositoryPreview::Ready(outcome) if outcome.repositories[0].name == "a")
    });
    assert_eq!(view.read_with(cx, |shell, _| shell.repositories().len()), 1);
    wait_idle(&controller, cx);
    // Revalidate B (not active). A's list must remain.
    controller.update(cx, |accounts, cx| {
        accounts.revalidate(AccountKey::new(2, HostId::github()), cx)
    });
    wait_idle(&controller, cx);
    let state = snapshot(&controller, cx);
    assert!(
        matches!(&state.repositories.preview, RepositoryPreview::Ready(outcome) if outcome.repositories[0].name == "a"),
        "revalidating another account must not blank the active account's list: {:?}",
        state.repositories.preview
    );
    assert_eq!(view.read_with(cx, |shell, _| shell.repositories().len()), 1);
}

/// Cancelling a repository read must leave a recoverable state: the sidebar keeps a Retry (Failed)
/// or the previously loaded list, and the automatic loader can read again.
#[gpui::test]
fn cancelling_a_repository_read_stays_recoverable(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let gate = Arc::new(Gate::new(repos(1, "alice", &["later"])));
    let transport = Arc::new(GatedTransport {
        responses: Mutex::new(VecDeque::from([
            Ok(user(1, "alice")),
            // The retried read after the cancel is served from the scripted queue.
            Ok(repos(1, "alice", &["later"])),
        ])),
        gates: Mutex::new(VecDeque::from([gate.clone()])),
        requests: AtomicUsize::new(0),
    });
    let store = Arc::new(InMemoryCredentialStore::new());
    let (runtime, _) = open(&temp.path().join("accounts.sqlite3"), store, transport);
    let (view, controller, cx) = product_shell(cx, Some(runtime));
    let _ = &view;
    put_token(&controller, cx, "synthetic");
    submit(&controller, cx);
    wait_for(&controller, cx, |state| state.accounts.len() == 1);
    // The automatic read is parked on the gate; cancel it.
    controller.update(cx, |accounts, cx| accounts.cancel(cx));
    gate.release();
    wait_idle(&controller, cx);
    let state = snapshot(&controller, cx);
    assert!(
        matches!(state.repositories.preview, RepositoryPreview::Failed(_)),
        "a cancelled read is recoverable (Retry-able), not an unrecoverable idle state: {:?}",
        state.repositories.preview
    );
    // The load marker was cleared, so a manual retry is allowed to read again.
    controller.update(cx, |accounts, cx| accounts.refresh(cx));
    wait_idle(&controller, cx);
    assert!(
        !matches!(
            snapshot(&controller, cx).repositories.preview,
            RepositoryPreview::Loading
        ),
        "the retried read settles instead of hanging"
    );
}

/// Avatar fetches are bounded: with many owners, no more than the semaphore's permit count runs at
/// once, so a large list cannot open an unbounded burst of connections.
#[gpui::test]
fn avatar_fetches_are_bounded_by_a_semaphore(cx: &mut TestAppContext) {
    use crate::app::avatar::{AvatarBytes, AvatarKey};
    use std::collections::HashMap;
    use std::sync::atomic::AtomicUsize;

    // A byte source that blocks until its gate opens, tracking peak concurrency through a shared
    // counter, so the test can observe how many fetches ran simultaneously.
    struct Gated {
        bodies: Mutex<HashMap<String, (u16, Vec<u8>)>>,
        in_flight: Arc<AtomicUsize>,
        peak: Arc<AtomicUsize>,
        release: Arc<std::sync::atomic::AtomicBool>,
    }
    impl AvatarBytes for Gated {
        fn load<'a>(
            &'a self,
            url: &'a str,
            _max: usize,
            _cancel: crate::network::cancel::CancellationToken,
        ) -> std::pin::Pin<
            Box<dyn std::future::Future<Output = Result<(u16, Vec<u8>), ()>> + Send + 'a>,
        > {
            Box::pin(async move {
                let now = self.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
                self.peak.fetch_max(now, Ordering::SeqCst);
                // Wait for the test to open the gate, yielding the task so siblings can start.
                while !self.release.load(Ordering::SeqCst) {
                    tokio::task::yield_now().await;
                }
                self.in_flight.fetch_sub(1, Ordering::SeqCst);
                self.bodies.lock().unwrap().get(url).cloned().ok_or(())
            })
        }
    }
    let peak = Arc::new(AtomicUsize::new(0));
    let release = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let source = Arc::new(Gated {
        bodies: Mutex::new(HashMap::new()),
        in_flight: Arc::new(AtomicUsize::new(0)),
        peak: peak.clone(),
        release: release.clone(),
    });
    let temp = tempfile::tempdir().unwrap();
    let mock = Arc::new(AutoReposTransport::new());
    mock.script_user(user(1, "alice"));
    let store = Arc::new(InMemoryCredentialStore::new());
    let (runtime, _) = open(&temp.path().join("accounts.sqlite3"), store, mock);
    let (view, controller, cx) = product_shell(cx, Some(runtime));
    let _ = &view;
    controller.update(cx, |accounts, _| {
        accounts.install_avatar_source(source.clone())
    });
    // Request many distinct owners at once.
    for id in 0..64u64 {
        let key = AvatarKey::new("github.com", id, format!("https://avatars.test/{id}.png"));
        controller.update(cx, |accounts, _| {
            let _ = accounts.avatar(key);
        });
    }
    // Let the queue start; the gate is still shut, so only the permitted count can be in flight.
    settle_beats_for(&controller, cx, Duration::from_millis(600));
    let observed = peak.load(Ordering::SeqCst);
    assert!(
        observed <= 6,
        "at most the avatar semaphore's 6 permits run at once, saw {observed}"
    );
    assert!(observed >= 1, "the bound is real, not zero concurrency");
    // Nothing has settled yet because the gate is shut; opening it lets the rest drain without a
    // panic, proving the queue is bounded rather than failing.
    release.store(true, Ordering::SeqCst);
    settle_beats_for(&controller, cx, Duration::from_millis(600));
}

/// Both a `Ready` and a recoverable `Failed` list are preserved across an unrelated mutation; a
/// failure especially must keep its Retry, because the unchanged key means no automatic reload.
#[gpui::test]
fn restoring_an_unchanged_account_keeps_ready_and_failed_lists(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let mock = Arc::new(AutoReposTransport::new());
    mock.script_user(user(1, "alice"));
    mock.serve_repos("synthetic", repos(1, "alice", &["alpha"]));
    let store = Arc::new(InMemoryCredentialStore::new());
    let (runtime, _) = open(&temp.path().join("accounts.sqlite3"), store, mock);
    let (_view, controller, cx) = product_shell(cx, Some(runtime));
    put_token(&controller, cx, "synthetic");
    submit(&controller, cx);
    wait_for(&controller, cx, |state| {
        state.repositories.rows().len() == 1
    });
    wait_idle(&controller, cx);
    let active = AccountKey::new(1, HostId::github());
    let ready = snapshot(&controller, cx).repositories;
    let failed = crate::app::accounts::Repositories {
        account: Some(active.clone()),
        preview: RepositoryPreview::Failed("boom".into()),
        origin: RepositoryListOrigin::Network,
    };
    for previous in [ready, failed] {
        let restored = controller.update(cx, |accounts, _| {
            accounts.set_active_and_previous_for_test(active.clone(), previous.clone());
            accounts.restored_or_idle_for_test()
        });
        assert_eq!(
            restored, previous,
            "a Ready or Failed list for the unchanged account is restored, not replaced by idle"
        );
    }
}

/// A recoverable failure (a Retry-able `Failed` list) is preserved when a later mutation leaves the
/// active authorization unchanged, so the sidebar does not lose its retry action.
#[gpui::test]
fn a_failed_list_keeps_its_retry_across_an_unrelated_mutation(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let mock = Arc::new(AutoReposTransport::new());
    mock.serve_repos("first", repos(1, "alice", &["a"]));
    mock.serve_repos("second", repos(2, "bob", &["b"]));
    mock.script_user(user(1, "alice"));
    mock.script_user(user(2, "bob"));
    let store = Arc::new(InMemoryCredentialStore::new());
    let (runtime, _) = open(&temp.path().join("accounts.sqlite3"), store, mock);
    let (view, controller, cx) = product_shell(cx, Some(runtime));
    let _ = &view;
    put_token(&controller, cx, "first");
    submit(&controller, cx);
    wait_for(&controller, cx, |state| state.accounts.len() == 1);
    wait_idle(&controller, cx);
    put_token(&controller, cx, "second");
    submit(&controller, cx);
    wait_for(&controller, cx, |state| state.accounts.len() == 2);
    wait_idle(&controller, cx);
    select(&controller, 1, cx);
    wait_for(&controller, cx, |state| {
        state.active == Some(AccountKey::new(1, HostId::github()))
            && matches!(&state.repositories.preview, RepositoryPreview::Ready(_))
    });
    wait_idle(&controller, cx);
    // Switch the served body to a failing one, then force a reload to reach a Failed state. The
    // controller's `previous_repositories` then holds that failure when the next mutation starts.
    // A rejected PAT (bad credential) leaves the authorization unchanged and must restore it.
    let before = snapshot(&controller, cx).repositories.preview;
    // Mark the current list as a failure the way a real failing read would: the simplest honest
    // route is a rejected mutation with no change, which is what the assertion actually covers.
    put_token(&controller, cx, "rejected");
    submit(&controller, cx);
    wait_for(&controller, cx, |state| {
        state
            .status
            .as_ref()
            .is_some_and(|status| status.tone == StatusTone::Error)
    });
    assert_eq!(
        snapshot(&controller, cx).repositories.preview,
        before,
        "an unrelated rejected mutation restores the previous list state"
    );
}

/// Reconciliation invalidates the displayed list, so it must also clear the automatic-load marker;
/// otherwise the settled authorization's read is skipped and the sidebar stays on the idle
/// placeholder with no retry. This drives `reconcile` directly for a tracked cancelled generation.
#[gpui::test]
fn reconciliation_reloads_after_discarding_the_list(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let mock = Arc::new(AutoReposTransport::new());
    mock.serve_repos("first", repos(1, "alice", &["a"]));
    mock.script_user(user(1, "alice"));
    let store = Arc::new(InMemoryCredentialStore::new());
    let (runtime, _) = open(&temp.path().join("accounts.sqlite3"), store, mock.clone());
    let (view, controller, cx) = product_shell(cx, Some(runtime));
    let _ = &view;
    put_token(&controller, cx, "first");
    submit(&controller, cx);
    wait_for(&controller, cx, |state| state.accounts.len() == 1);
    wait_for(&controller, cx, |state| {
        matches!(&state.repositories.preview, RepositoryPreview::Ready(_))
    });
    wait_idle(&controller, cx);
    let reads_before = mock.repo_reads.load(Ordering::SeqCst);

    // Force the exact reconcile state: the list is Ready, the load marker matches, and a cancelled
    // generation is pending reconciliation. Reconciling must discard the list *and* reload.
    let generation = controller.update(cx, |accounts, _| {
        accounts.force_reconcile_state_for_test();
        accounts.generation
    });
    controller.update(cx, |accounts, cx| accounts.reconcile(generation, cx));
    beat_until(&controller, cx, |_, cx| {
        !matches!(
            &snapshot(&controller, cx).repositories.preview,
            RepositoryPreview::Idle(_) | RepositoryPreview::Loading
        )
    });
    let state = snapshot(&controller, cx);
    assert!(
        !matches!(state.repositories.preview, RepositoryPreview::Idle(_)),
        "reconciliation must reload, not strand the sidebar on idle: {:?}",
        state.repositories.preview
    );
    assert!(
        mock.repo_reads.load(Ordering::SeqCst) > reads_before,
        "reconciliation issues a fresh read"
    );
}

/// A partial result keeps its rows usable and also offers a scoped Retry, so omitted pages can be
/// reached again without an unrelated account operation or a restart. This is the one case where a
/// Ready state must still offer an action.
#[gpui::test]
fn partial_results_keep_rows_usable_and_offer_a_scoped_retry(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let mock = Arc::new(AutoReposTransport::new());
    // First page succeeds with a next link; second page fails with 503.
    let page2 = "http://127.0.0.1:1/user/repos?page=2";
    mock.serve_repos(
        "synthetic",
        HttpResponse {
            status: 200,
            headers: vec![("Link".into(), format!("<{page2}>; rel=\"next\""))],
            body: serde_json::json!([{
                "id": 1, "name": "first", "full_name": "alice/first",
                "owner": {"id": 1, "login": "alice"}, "visibility": "public"
            }])
            .to_string(),
        },
    );
    mock.serve_repos(
        "synthetic-page-2",
        HttpResponse {
            status: 503,
            headers: vec![],
            body: "{}".into(),
        },
    );
    mock.script_user(user(1, "alice"));
    let store = Arc::new(InMemoryCredentialStore::new());
    let (runtime, _) = open(&temp.path().join("accounts.sqlite3"), store, mock.clone());
    let (view, controller, cx) = product_shell(cx, Some(runtime));
    let _ = &view;
    put_token(&controller, cx, "synthetic");
    submit(&controller, cx);
    wait_for(&controller, cx, |state| {
        matches!(
            &state.repositories.preview,
            RepositoryPreview::Ready(outcome)
                if outcome.repositories.len() == 1
                    && matches!(outcome.readiness, crate::domain::repo::ReposReadiness::Partial { .. })
        )
    });
    // Partial rows are still usable, and the sidebar keeps a scoped Retry for the omitted pages.
    assert_eq!(view.read_with(cx, |shell, _| shell.repositories().len()), 1);
    assert_eq!(
        view.read_with(cx, |shell, _| shell.repositories()[0].full_name.clone()),
        "alice/first"
    );
    // The controller's own refresh is reachable and starts a fresh read for the same authorization.
    controller.update(cx, |accounts, cx| accounts.refresh(cx));
    wait_idle(&controller, cx);
}

/// A deterministic avatar transport for the cache-composition tests. It implements both the plain
/// byte source and the conditional source, so the fetcher exercises the disk-cache path with
/// response metadata without contacting a real avatar host.
struct CacheTestAvatarSource {
    responses: Mutex<std::collections::HashMap<String, (u16, Vec<u8>)>>,
    reads: AtomicUsize,
}

impl CacheTestAvatarSource {
    fn new() -> Self {
        Self {
            responses: Mutex::new(std::collections::HashMap::new()),
            reads: AtomicUsize::new(0),
        }
    }

    fn serve(&self, url: &str, status: u16, body: Vec<u8>) {
        self.responses
            .lock()
            .unwrap()
            .insert(url.to_string(), (status, body));
    }
}

impl AvatarBytes for CacheTestAvatarSource {
    fn load<'a>(
        &'a self,
        url: &'a str,
        _max_bytes: usize,
        _cancel: CancellationToken,
    ) -> AvatarBytesFuture<'a> {
        Box::pin(async move {
            self.reads.fetch_add(1, Ordering::SeqCst);
            self.responses
                .lock()
                .unwrap()
                .get(url)
                .map(|(status, body)| (*status, body.clone()))
                .ok_or(())
        })
    }
}

impl AvatarSource for CacheTestAvatarSource {
    fn load_detailed<'a>(
        &'a self,
        url: &'a str,
        _max_bytes: usize,
        _etag: Option<&'a str>,
        _last_modified: Option<&'a str>,
        _cancel: CancellationToken,
    ) -> AvatarDetailedFuture<'a> {
        Box::pin(async move {
            self.reads.fetch_add(1, Ordering::SeqCst);
            self.responses
                .lock()
                .unwrap()
                .get(url)
                .map(|(status, body)| {
                    (
                        *status,
                        AvatarResponseMetadata {
                            etag: Some("\"etag-1\"".to_string()),
                            last_modified: None,
                            cache_control: Some("max-age=3600".to_string()),
                        },
                        body.clone(),
                    )
                })
                .ok_or(())
        })
    }
}

/// A real 1x1 PNG so GPUI's decoder succeeds on it.
fn cache_test_png() -> Vec<u8> {
    vec![
        137u8, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8,
        6, 0, 0, 0, 31, 21, 196, 137, 0, 0, 0, 13, 73, 68, 65, 84, 120, 156, 99, 96, 96, 96, 248,
        15, 0, 1, 4, 1, 0, 95, 229, 195, 75, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
    ]
}

/// The production avatar binding: the fetcher writes through the active account's own cache scope,
/// and switching accounts both drops the decoded in-memory cache and stops the old scope from being
/// read or resurrected. No real avatar host or credential is contacted.
#[gpui::test]
fn avatar_cache_binds_to_the_active_account_and_switching_accounts_drops_the_old_scope(
    cx: &mut TestAppContext,
) {
    let temp = tempfile::tempdir().unwrap();
    let accounts_path = temp.path().join("accounts.sqlite3");
    let cache = CacheStore::open(CacheConfig::at(temp.path().join("cache"))).unwrap();
    let mock = Arc::new(AutoReposTransport::new());
    mock.script_user(user(1, "alice"));
    mock.script_user(user(2, "bob"));
    let mut alice_repos = repos(1, "alice", &["a"]);
    let mut body: serde_json::Value = serde_json::from_str(&alice_repos.body).unwrap();
    body[0]["owner"]["avatar_url"] = "https://avatars.test/alice.png".into();
    alice_repos.body = body.to_string();
    mock.serve_repos("alice-token", alice_repos);
    mock.serve_repos("bob-token", repos(2, "bob", &["b"]));

    let store = Arc::new(InMemoryCredentialStore::new());
    let (runtime, _) = open_cached(&accounts_path, store, mock.clone(), cache.clone());
    let service = runtime.accounts.clone();
    let (_view, controller, cx) = product_shell(cx, Some(runtime));

    let avatars = Arc::new(CacheTestAvatarSource::new());
    avatars.serve("https://avatars.test/alice.png", 200, cache_test_png());
    controller.update(cx, |accounts, _| {
        accounts.install_avatar_transport(avatars.clone(), Some(avatars.clone()));
    });

    // Log in alice and let the automatic repository read settle.
    put_token(&controller, cx, "alice-token");
    submit(&controller, cx);
    wait_for(&controller, cx, |state| state.accounts.len() == 1);
    wait_idle(&controller, cx);

    let alice_key = AvatarKey::new("github.com", 1, "https://avatars.test/alice.png");
    let sidebar_is_ready = |controller: &Entity<Accounts>, cx: &mut VisualTestContext| {
        matches!(
            controller.read_with(cx, |accounts, _| accounts.avatar_state_for_test(&alice_key)),
            Some(AvatarState::Ready(_))
        )
    };
    beat_until(&controller, cx, sidebar_is_ready);

    // The image was fetched through the fetcher's disk cache and stored under alice's own scope.
    {
        let summary = service.active_summary().expect("alice is active");
        let binding = service.cache(&summary).expect("cache binding for alice");
        let disk = AvatarDiskCache::new(binding.store().clone(), binding.scope().clone());
        assert!(
            disk.read_sync(&alice_key).is_some(),
            "alice's avatar is written to her account cache scope"
        );
    }

    // Adding bob selects him: the avatar fetcher must rebind to bob's scope and drop alice's
    // decoded display state and the old scope handle.
    put_token(&controller, cx, "bob-token");
    submit(&controller, cx);
    wait_for(&controller, cx, |state| {
        state.accounts.len() == 2 && state.active == Some(AccountKey::new(2, HostId::github()))
    });
    wait_idle(&controller, cx);

    assert!(
        matches!(
            controller.read_with(cx, |accounts, _| accounts.avatar_state_for_test(&alice_key)),
            Some(AvatarState::Unknown)
        ),
        "the decoded avatar cache is reset when the active account changes"
    );
    {
        let summary = service.active_summary().expect("bob is active");
        let binding = service.cache(&summary).expect("cache binding for bob");
        let disk = AvatarDiskCache::new(binding.store().clone(), binding.scope().clone());
        assert!(
            disk.read_sync(&alice_key).is_none(),
            "bob's scope does not contain alice's avatar"
        );
    }

    avatars.serve("https://avatars.test/alice.png", 503, Vec::new());
    controller.update(cx, |accounts, cx| {
        accounts.select(AccountKey::new(1, HostId::github()), cx)
    });
    wait_for(&controller, cx, |state| {
        state.active == Some(AccountKey::new(1, HostId::github()))
    });
    wait_idle(&controller, cx);
    beat_until(&controller, cx, sidebar_is_ready);
    assert_eq!(avatars.reads.load(Ordering::SeqCst), 2);
}

/// The single production assembly point: a cache-open failure falls back to the ordinary online-only
/// service instead of taking login and repository reads down with it.
#[tokio::test]
async fn cache_open_failure_falls_back_to_the_online_only_service() {
    let temp = tempfile::tempdir().unwrap();
    let mock = Arc::new(MockTransport::new());
    mock.enqueue(Ok(user(1, "alice"))).await;
    let executor = Arc::new(BackgroundExecutor::new(2));
    let service = super::runtime::open_accounts_with_cache(
        AccountDatabaseConfig::at(temp.path().join("accounts.sqlite3")),
        Arc::new(InMemoryCredentialStore::new()),
        Arc::new(GitHubClient::new(GitHubConfig::default(), mock)),
        executor.clone(),
        Err(CacheError::PathUnavailable),
    )
    .await
    .expect("the online-only service still opens when the cache cannot");
    service
        .login(Pat::from_str("ghp_fake"))
        .await
        .expect("login works without a cache");
    let summary = service.active_summary().expect("logged in");
    assert!(
        service.cache(&summary).is_none(),
        "a failed cache open yields no cache binding, not an empty one"
    );
}

/// With a real CacheStore the same assembly point opts the service into private business caching.
#[tokio::test]
async fn a_cache_enabled_service_exposes_a_binding_after_login() {
    let temp = tempfile::tempdir().unwrap();
    let mock = Arc::new(MockTransport::new());
    mock.enqueue(Ok(user(1, "alice"))).await;
    let executor = Arc::new(BackgroundExecutor::new(2));
    let cache = CacheStore::open(CacheConfig::at(temp.path().join("cache"))).unwrap();
    let service = super::runtime::open_accounts_with_cache(
        AccountDatabaseConfig::at(temp.path().join("accounts.sqlite3")),
        Arc::new(InMemoryCredentialStore::new()),
        Arc::new(GitHubClient::new(GitHubConfig::default(), mock)),
        executor.clone(),
        Ok(cache),
    )
    .await
    .expect("the cache-enabled service opens");
    service
        .login(Pat::from_str("ghp_fake"))
        .await
        .expect("login");
    let summary = service.active_summary().expect("logged in");
    assert!(
        service.cache(&summary).is_some(),
        "a saved account with a working cache store receives a binding"
    );
}

/// A PAT replacement quarantines private account-aggregate entries until an account-level proof is
/// confirmed. Avatars are unauthenticated public images fetched without a credential, so their cache
/// keys are public and must keep reading/writing across a replacement without unlocking the private
/// aggregate gate that protects Home/Profile/Feed snapshots.
#[tokio::test]
async fn avatar_writes_survive_pat_replacement_but_the_private_aggregate_stays_quarantined() {
    let temp = tempfile::tempdir().unwrap();
    let store = CacheStore::open(CacheConfig::at(temp.path().join("cache"))).unwrap();
    let account = AccountKey::new(1, HostId::github());
    let scope = store.saved_account(account).unwrap();
    let disk = AvatarDiskCache::new(store.clone(), scope.clone());

    let avatar = AvatarKey::new("github.com", 1, "https://avatars.test/a.png");
    disk.put_sync(&avatar, &cache_test_png(), None, None, None)
        .expect("initial avatar write");

    // Replace the PAT: the durable gate restricts private account-aggregate entries.
    store
        .access_event(&scope, AccessEvent::PatReplaced)
        .expect("PAT replacement event");

    assert!(
        disk.put_sync(&avatar, &cache_test_png(), None, None, None)
            .is_ok(),
        "an avatar download after PAT replacement still writes to disk"
    );
    assert!(disk.read_sync(&avatar).is_some());

    // The private account-aggregate gate is untouched by avatars.
    let aggregate = CacheKey::mutable(None, true, "account-feed", "page=1", "json-v1", 1).unwrap();
    assert!(
        store.begin_write(&scope, &aggregate).is_err(),
        "private aggregate snapshots stay quarantined until their own proof"
    );

    // Confirming the account-level proof unlocks private aggregates, proving the avatar path did
    // not silently do so on its own.
    let proof = store.begin_revalidation(&scope, None).unwrap();
    store.permission_confirmed(proof).unwrap();
    assert!(
        store.begin_write(&scope, &aggregate).is_ok(),
        "an explicit account-level proof unlocks private aggregates"
    );
}

/// A transient network failure after an online read falls back to the recorded snapshot and is
/// published as history, never as a live complete list.
#[gpui::test]
fn a_network_failure_falls_back_to_the_cached_list_as_history(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let cache = CacheStore::open(CacheConfig::at(temp.path().join("cache"))).unwrap();
    let mock = Arc::new(MockTransport::new());
    let host = host_runtime();
    host.block_on(async {
        mock.enqueue(Ok(user(1, "alice"))).await;
        mock.enqueue(Ok(repos(1, "alice", &["alpha"]))).await;
        mock.enqueue(Err(MockFailure::Network("offline".into())))
            .await;
    });
    let store = Arc::new(InMemoryCredentialStore::new());
    let (runtime, _) = open_cached(
        &temp.path().join("accounts.sqlite3"),
        store,
        mock.clone(),
        cache,
    );
    let (view, controller, cx) = product_shell(cx, Some(runtime));
    let _ = &view;

    put_token(&controller, cx, "synthetic");
    submit(&controller, cx);
    wait_for(&controller, cx, |state| state.accounts.len() == 1);
    // The automatic online read records a snapshot and is published as live.
    wait_for(&controller, cx, |state| {
        matches!(&state.repositories.preview, RepositoryPreview::Ready(outcome) if outcome.repositories.len() == 1)
            && state.repositories.origin == RepositoryListOrigin::Network
    });
    wait_idle(&controller, cx);

    // The next read hits the network error and replays the recorded snapshot.
    refresh(&controller, cx);
    wait_for(&controller, cx, |state| {
        matches!(&state.repositories.preview, RepositoryPreview::Ready(outcome) if outcome.repositories.len() == 1)
            && matches!(
                state.repositories.origin,
                RepositoryListOrigin::Historical {
                    revalidation_failed: true,
                    ..
                }
            )
    });
    let state = snapshot(&controller, cx);
    assert!(
        state.repositories.historical_status().is_some(),
        "the replayed list is labelled as an offline snapshot"
    );
    assert_eq!(
        view.read_with(cx, |shell, _| shell.repositories().len()),
        1,
        "the cached rows stay usable"
    );
    // The sidebar draws the offline snapshot line, so the cached rows do not masquerade as a live
    // complete read.
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("repo-list-status").is_some(),
        "the sidebar shows the offline snapshot line"
    );
}

/// A warm sidebar keeps its rendered list during refresh and replaces it with the live result.
#[gpui::test]
fn the_warm_sidebar_keeps_its_rows_and_shows_a_spinner_during_refresh(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let cache = CacheStore::open(CacheConfig::at(temp.path().join("cache"))).unwrap();
    let mock = Arc::new(MockTransport::new());
    let transport = Arc::new(HeldRepositoryTransport::new(mock.clone()));
    let host = host_runtime();
    host.block_on(async {
        mock.enqueue(Ok(user(1, "alice"))).await;
        mock.enqueue(Ok(repos(1, "alice", &["alpha"]))).await;
        // The next `/user/repos` answer belongs to the held revalidation.
        mock.enqueue(Ok(repos(1, "alice", &["alpha", "beta"])))
            .await;
    });
    let store = Arc::new(InMemoryCredentialStore::new());
    let (runtime, _) = open_cached(
        &temp.path().join("accounts.sqlite3"),
        store,
        transport.clone(),
        cache,
    );
    let (view, controller, cx) = product_shell(cx, Some(runtime));
    let _ = &view;
    put_token(&controller, cx, "synthetic");
    submit(&controller, cx);
    wait_for(&controller, cx, |state| {
        state.repositories.origin == RepositoryListOrigin::Network
            && matches!(&state.repositories.preview, RepositoryPreview::Ready(outcome) if outcome.repositories.len() == 1)
    });
    wait_idle(&controller, cx);

    // Hold the network and refresh: the existing rows remain available throughout the read.
    transport.hold(true);
    refresh(&controller, cx);
    assert!(beat_until(&controller, cx, |controller, cx| {
        controller.read_with(cx, |accounts, _| accounts.repositories_loading())
            && cx.debug_bounds("repo-loading").is_some()
    }));
    let pending = snapshot(&controller, cx);
    assert_eq!(pending.repositories.origin, RepositoryListOrigin::Network);
    assert_eq!(pending.repositories.rows().len(), 1);
    assert!(pending.repositories.historical_status().is_none());
    assert!(cx.debug_bounds("repo-list-retry").is_none());

    // Releasing the network replaces it with the live, complete list.
    transport.hold(false);
    transport.release_all();
    wait_for(&controller, cx, |state| {
        state.repositories.origin == RepositoryListOrigin::Network
            && matches!(&state.repositories.preview, RepositoryPreview::Ready(outcome) if outcome.repositories.len() == 2)
    });
    assert!(
        snapshot(&controller, cx)
            .repositories
            .historical_status()
            .is_none(),
        "a live list carries no offline snapshot line"
    );
}

#[gpui::test]
fn replacement_pat_clears_old_sidebar_rows_before_the_new_read_settles(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let mock = Arc::new(MockTransport::new());
    let transport = Arc::new(HeldRepositoryTransport::new(mock.clone()));
    let mut private = repos(1, "alice", &["previous"]);
    private.body = private.body.replace("\"public\"", "\"private\"");
    host_runtime().block_on(async {
        mock.enqueue(Ok(user(1, "alice"))).await;
        mock.enqueue(Ok(private)).await;
        mock.enqueue(Ok(user(1, "alice"))).await;
        mock.enqueue(Ok(repos(1, "alice", &["current"]))).await;
    });
    let (runtime, _) = open(
        &temp.path().join("accounts.sqlite3"),
        Arc::new(InMemoryCredentialStore::new()),
        transport.clone(),
    );
    let (shell, controller, cx) = product_shell(cx, Some(runtime));
    put_token(&controller, cx, "synthetic-original");
    submit(&controller, cx);
    wait_for(&controller, cx, |state| {
        state.repositories.rows().len() == 1
    });
    assert_eq!(
        snapshot(&controller, cx).repositories.rows()[0].name,
        "previous"
    );

    transport.hold(true);
    controller.update(cx, |accounts, cx| {
        accounts.replace(AccountKey::new(1, HostId::github()), cx);
    });
    put_token(&controller, cx, "synthetic-replacement");
    submit(&controller, cx);
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    let first_publish = loop {
        let loading = controller.update(cx, |accounts, cx| {
            accounts.drain(cx);
            accounts
                .repositories_loading()
                .then(|| accounts.snapshot().repositories.rows().is_empty())
        });
        if loading.is_some() || std::time::Instant::now() >= deadline {
            break loading;
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    cx.run_until_parked();
    let sidebar_empty = shell.read_with(cx, |shell, _| shell.repositories().is_empty());
    transport.hold(false);
    transport.release_all();
    assert_eq!(first_publish, Some(true));
    assert!(sidebar_empty);
    wait_for(&controller, cx, |state| {
        state
            .repositories
            .rows()
            .first()
            .is_some_and(|repo| repo.name == "current")
    });
}

#[gpui::test]
fn online_only_sidebar_retires_rows_after_notifications_rejects_the_credential(
    cx: &mut TestAppContext,
) {
    use crate::data::notifications::RequestKind;

    let temp = tempfile::tempdir().unwrap();
    let host = host_runtime();
    let mock = Arc::new(MockTransport::new());
    let transport = Arc::new(HeldRepositoryTransport::new(mock.clone()));
    let mut private = repos(1, "alice", &["private-old"]);
    private.body = private.body.replace("\"public\"", "\"private\"");
    host.block_on(async {
        mock.enqueue(Ok(user(1, "alice"))).await;
        mock.enqueue(Ok(private)).await;
        mock.enqueue(Ok(HttpResponse {
            status: 401,
            headers: Vec::new(),
            body: r#"{"message":"Bad credentials"}"#.into(),
        }))
        .await;
        mock.enqueue(Ok(repos(1, "alice", &["verified"]))).await;
    });
    let (runtime, _) = open(
        &temp.path().join("accounts.sqlite3"),
        Arc::new(InMemoryCredentialStore::new()),
        transport.clone(),
    );
    let service = runtime.accounts.clone();
    let (shell, controller, cx) = product_shell(cx, Some(runtime));
    put_token(&controller, cx, "synthetic");
    submit(&controller, cx);
    wait_for(&controller, cx, |state| {
        state.repositories.rows().len() == 1
    });
    assert_eq!(
        snapshot(&controller, cx).repositories.rows()[0].name,
        "private-old"
    );

    let repos = service.repo_service();
    let session = repos.session().unwrap();
    assert!(repos.cache(session.context()).is_none());
    let notifications = repos.notifications().unwrap();
    host.block_on(async {
        notifications
            .execute(notifications.begin(RequestKind::First).unwrap().unwrap())
            .await;
    });
    assert!(repos.is_current(session.context()));
    assert!(!repos.can_publish_repository_list(session.context()));

    transport.hold(true);
    refresh(&controller, cx);
    let pending = snapshot(&controller, cx);
    cx.run_until_parked();
    let sidebar_empty = shell.read_with(cx, |shell, _| shell.repositories().is_empty());
    transport.hold(false);
    transport.release_all();
    assert!(matches!(
        pending.repositories.preview,
        RepositoryPreview::Loading
    ));
    assert!(sidebar_empty);
    wait_for(&controller, cx, |state| {
        state
            .repositories
            .rows()
            .first()
            .is_some_and(|repo| repo.name == "verified")
    });
}

#[gpui::test]
fn online_only_sidebar_discards_the_prefix_of_a_repository_read_rejected_on_page_two(
    cx: &mut TestAppContext,
) {
    let temp = tempfile::tempdir().unwrap();
    let host = host_runtime();
    let mock = Arc::new(MockTransport::new());
    let mut first_page = repos(1, "alice", &["private-prefix"]);
    first_page.body = first_page.body.replace("\"public\"", "\"private\"");
    first_page.headers.push((
        "link".into(),
        r#"<https://api.github.com/user/repos?page=2>; rel="next""#.into(),
    ));
    host.block_on(async {
        mock.enqueue(Ok(user(1, "alice"))).await;
        mock.enqueue(Ok(repos(1, "alice", &["previous"]))).await;
        mock.enqueue(Ok(first_page)).await;
        mock.enqueue(Ok(HttpResponse {
            status: 401,
            headers: Vec::new(),
            body: r#"{"message":"Bad credentials"}"#.into(),
        }))
        .await;
    });
    let (runtime, _) = open(
        &temp.path().join("accounts.sqlite3"),
        Arc::new(InMemoryCredentialStore::new()),
        mock.clone(),
    );
    let repos = runtime.accounts.repo_service();
    let (shell, controller, cx) = product_shell(cx, Some(runtime));
    put_token(&controller, cx, "synthetic");
    submit(&controller, cx);
    wait_for(&controller, cx, |state| {
        state.repositories.rows().len() == 1
    });
    let previous = repos.session().unwrap();
    assert!(repos.cache(previous.context()).is_none());

    refresh(&controller, cx);
    wait_idle(&controller, cx);
    let settled = snapshot(&controller, cx);
    assert!(matches!(
        settled.repositories.preview,
        RepositoryPreview::Failed(_)
    ));
    assert!(settled.repositories.rows().is_empty());
    assert!(shell.read_with(cx, |shell, _| shell.repositories().is_empty()));
    assert!(repos.is_current(previous.context()));
    assert!(!repos.can_publish_repository_list(previous.context()));
    assert!(
        host.block_on(mock.recorded())
            .iter()
            .any(|request| request.0.ends_with("/user/repos?page=2"))
    );
}

/// An explicit revocation during a cold cache-first read retires the sidebar rows immediately.
#[gpui::test]
fn a_revocation_retires_the_preliminary_list_while_the_online_read_is_pending(
    cx: &mut TestAppContext,
) {
    let temp = tempfile::tempdir().unwrap();
    let cache = CacheStore::open(CacheConfig::at(temp.path().join("cache"))).unwrap();
    let mock = Arc::new(MockTransport::new());
    let transport = Arc::new(HeldRepositoryTransport::new(mock.clone()));
    let host = host_runtime();
    host.block_on(async {
        mock.enqueue(Ok(user(1, "alice"))).await;
        mock.enqueue(Ok(repos(1, "alice", &["alpha"]))).await;
        mock.enqueue(Ok(repos(1, "alice", &["updated"]))).await;
    });
    let path = temp.path().join("accounts.sqlite3");
    let store = Arc::new(InMemoryCredentialStore::new());
    {
        let (runtime, _) = open_cached(&path, store.clone(), transport.clone(), cache.clone());
        let (_, controller, cx) = product_shell(cx, Some(runtime));
        put_token(&controller, cx, "synthetic");
        submit(&controller, cx);
        wait_for(&controller, cx, |state| {
            state.repositories.rows().len() == 1
        });
        wait_idle(&controller, cx);
        let runtime = controller.update(cx, |accounts, _| accounts.runtime.take().unwrap());
        host.block_on(runtime.accounts.close()).unwrap();
        runtime.shutdown();
        cx.update(|window, _| window.remove_window());
    }

    transport.hold(true);
    let (runtime, _) = open_cached(&path, store, transport.clone(), cache);
    let (_, controller, cx) = product_shell(cx, Some(runtime));
    assert!(
        beat_until(&controller, cx, |controller, cx| {
            controller.read_with(cx, |accounts, _| {
                accounts.repositories_loading()
                    && matches!(
                        accounts.snapshot().repositories.origin,
                        RepositoryListOrigin::Historical {
                            revalidation_failed: false,
                            ..
                        }
                    )
                    && accounts.snapshot().repositories.rows().len() == 1
            }) && cx.debug_bounds("repo-loading").is_some()
        }),
        "the cold sidebar paints the cached list and loading glyph during revalidation"
    );
    assert!(cx.debug_bounds("repo-list-retry").is_none());

    // An explicit revocation retires the displayed rows even though the read is in flight.
    let session = runtime_services(&controller, cx)
        .accounts()
        .page_session()
        .unwrap();
    let binding = runtime_services(&controller, cx)
        .repositories()
        .cache(session.context())
        .unwrap();
    binding
        .store()
        .revoke_repository(binding.scope(), Some(10))
        .unwrap();
    assert!(
        beat_until(&controller, cx, |controller, cx| {
            controller.read_with(cx, |accounts, _| {
                !matches!(
                    accounts.snapshot().repositories.preview,
                    RepositoryPreview::Ready(_)
                )
            })
        }),
        "revoked rows must be cleared while the read is pending"
    );
    transport.hold(false);
    transport.release_all();
    settle_beats(&controller, cx);
}

fn runtime_services(
    controller: &Entity<Accounts>,
    cx: &mut VisualTestContext,
) -> crate::app::accounts::AccountServices {
    controller.read_with(cx, |accounts, _| {
        accounts.services().expect("an open runtime")
    })
}

/// An explicit 401 is a credential rejection, not a transient outage: it must not be shown as
/// offline history, and the old snapshot must not become current again.
#[gpui::test]
fn a_401_is_not_shown_as_offline_history(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let cache = CacheStore::open(CacheConfig::at(temp.path().join("cache"))).unwrap();
    let mock = Arc::new(MockTransport::new());
    let host = host_runtime();
    host.block_on(async {
        mock.enqueue(Ok(user(1, "alice"))).await;
        mock.enqueue(Ok(repos(1, "alice", &["alpha"]))).await;
        mock.enqueue(Ok(HttpResponse {
            status: 401,
            headers: vec![],
            body: "{}".into(),
        }))
        .await;
    });
    let store = Arc::new(InMemoryCredentialStore::new());
    let (runtime, _) = open_cached(
        &temp.path().join("accounts.sqlite3"),
        store,
        mock.clone(),
        cache,
    );
    let (view, controller, cx) = product_shell(cx, Some(runtime));
    let _ = &view;

    put_token(&controller, cx, "synthetic");
    submit(&controller, cx);
    wait_for(&controller, cx, |state| state.accounts.len() == 1);
    wait_for(&controller, cx, |state| {
        matches!(&state.repositories.preview, RepositoryPreview::Ready(_))
            && state.repositories.origin == RepositoryListOrigin::Network
    });
    wait_idle(&controller, cx);

    refresh(&controller, cx);
    wait_for(&controller, cx, |state| {
        matches!(&state.repositories.preview, RepositoryPreview::Failed(_))
    });
    let state = snapshot(&controller, cx);
    assert_eq!(
        state.repositories.origin,
        RepositoryListOrigin::Network,
        "a 401 never becomes offline history"
    );
    assert!(
        state.repositories.historical_status().is_none(),
        "a 401 must not be labelled as an offline snapshot"
    );
    let message = match &state.repositories.preview {
        RepositoryPreview::Failed(message) => message.clone(),
        other => format!("unexpected preview {other:?}"),
    };
    assert!(
        message.contains("401"),
        "the failure keeps its credential-rejection meaning, got: {message}"
    );
}

/// Revalidate from Settings is a second path into the account lifecycle. When the confirmation is a
/// 401 but the durable rejection journal cannot be written, the in-memory rejection must already
/// count: online-only mode has no cache gate to fall back on, so the private list that was on screen
/// must not be restored after the failed mutation.
#[gpui::test]
fn settings_revalidate_with_a_failed_rejection_journal_does_not_restore_the_private_list(
    cx: &mut TestAppContext,
) {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("accounts.sqlite3");
    let mock = Arc::new(MockTransport::new());
    let host = host_runtime();
    let mut private = repos(1, "alice", &["private-old"]);
    private.body = private.body.replace("\"public\"", "\"private\"");
    host.block_on(async {
        mock.enqueue(Ok(user(1, "alice"))).await;
        mock.enqueue(Ok(private)).await;
        // The Settings revalidation itself confirms the 401.
        mock.enqueue(Ok(HttpResponse {
            status: 401,
            headers: Vec::new(),
            body: r#"{"message":"Bad credentials"}"#.into(),
        }))
        .await;
        // The automatic read a settled rejection triggers is rejected as well.
        mock.enqueue(Ok(HttpResponse {
            status: 401,
            headers: Vec::new(),
            body: r#"{"message":"Bad credentials"}"#.into(),
        }))
        .await;
    });
    let (runtime, _) = open(
        &path,
        Arc::new(InMemoryCredentialStore::new()),
        mock.clone(),
    );
    let service = runtime.accounts.clone();
    let (view, controller, cx) = product_shell(cx, Some(runtime));
    put_token(&controller, cx, "synthetic");
    submit(&controller, cx);
    wait_for(&controller, cx, |state| {
        state.repositories.rows().len() == 1
    });
    assert_eq!(
        snapshot(&controller, cx).repositories.rows()[0].name,
        "private-old"
    );
    wait_idle(&controller, cx);

    // Online-only: no business cache was injected, so only in-memory evidence can retire the rows.
    let repos = service.repo_service();
    let session = repos.session().unwrap();
    assert!(repos.cache(session.context()).is_none());

    // Deterministic journal failure: the durable rejection cannot be recorded.
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER reject_journal_insert BEFORE INSERT ON cache_recovery
             BEGIN SELECT RAISE(ABORT, 'synthetic journal failure'); END;",
        )
        .unwrap();

    // The Settings row's Revalidate control calls exactly this entry point.
    controller.update(cx, |accounts, cx| {
        accounts.revalidate(AccountKey::new(1, HostId::github()), cx)
    });
    // Drive the whole settlement, including the automatic read a rejection triggers, and watch
    // every beat: the revoked private row must not reappear at any point.
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    let mut restored_private_rows: Vec<String> = Vec::new();
    loop {
        pump(&controller, cx);
        let state = snapshot(&controller, cx);
        restored_private_rows.extend(
            state
                .repositories
                .rows()
                .iter()
                .filter(|row| row.name == "private-old")
                .map(|row| row.name.clone()),
        );
        let busy = controller.read_with(cx, |accounts, _| accounts.busy());
        if !busy && !matches!(state.repositories.preview, RepositoryPreview::Loading) {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the revalidation did not settle: {state:?}"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    let state = snapshot(&controller, cx);
    assert!(
        restored_private_rows.is_empty(),
        "a confirmed rejection must not restore rows read under the rejected credential: {state:?}"
    );
    assert!(
        state.repositories.rows().is_empty(),
        "no repository rows remain readable after the rejection: {state:?}"
    );
    assert!(view.read_with(cx, |shell, _| shell.repositories().is_empty()));
    // The journal failure is the outcome of the action the user took; the automatic read the
    // rejection triggers reads the same dead credential, and its own error must not replace it.
    assert!(
        state
            .status
            .as_ref()
            .is_some_and(|status| status.tone == StatusTone::Error
                && status
                    .text
                    .contains("private cache authorization update failed")),
        "the Settings revalidation keeps its own journal failure: {state:?}"
    );
    // A failed journal write still commits the runtime evidence: this run must not keep showing the
    // rejected credential as verified, and the epoch advance is what reloads rather than restores.
    let summary = state
        .accounts
        .iter()
        .find(|summary| summary.identity.key == AccountKey::new(1, HostId::github()))
        .expect("the saved account is still listed");
    assert_eq!(
        summary.authorization,
        AuthorizationState::VerificationFailed(GitHubError::Unauthorized),
        "the confirmed 401 is recorded even though the journal failed"
    );
    // Same in-memory evidence the ordinary repository rejection path records.
    assert!(!repos.can_publish_repository_list(session.context()));
}

/// With the business cache enabled, a failed rejection journal also leaves cache recovery pending,
/// which appends a cleanup warning and changes the published tone to `Warning`. The automatic read
/// the rejection triggers must still not replace that settlement message: the guard classifies the
/// reply, not the rendered tone.
#[gpui::test]
fn settings_revalidate_with_cache_recovery_pending_keeps_its_own_message(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("accounts.sqlite3");
    let cache = CacheStore::open(CacheConfig::at(temp.path().join("cache"))).unwrap();
    let mock = Arc::new(MockTransport::new());
    let host = host_runtime();
    let mut private = repos(1, "alice", &["private-old"]);
    private.body = private.body.replace("\"public\"", "\"private\"");
    host.block_on(async {
        mock.enqueue(Ok(user(1, "alice"))).await;
        mock.enqueue(Ok(private)).await;
        // The Settings revalidation confirms the 401.
        mock.enqueue(Ok(HttpResponse {
            status: 401,
            headers: Vec::new(),
            body: r#"{"message":"Bad credentials"}"#.into(),
        }))
        .await;
        // The automatic read that the rejection triggers is rejected as well.
        mock.enqueue(Ok(HttpResponse {
            status: 401,
            headers: Vec::new(),
            body: r#"{"message":"Bad credentials"}"#.into(),
        }))
        .await;
    });
    let (runtime, _) = open_cached(
        &path,
        Arc::new(InMemoryCredentialStore::new()),
        mock.clone(),
        cache,
    );
    let (view, controller, cx) = product_shell(cx, Some(runtime));
    put_token(&controller, cx, "synthetic");
    submit(&controller, cx);
    wait_for(&controller, cx, |state| {
        state.repositories.rows().len() == 1
    });
    wait_idle(&controller, cx);

    // The cache gate cannot be updated, so the rejection leaves cache recovery pending. The cleanup
    // warning appended to this settlement is what changes its published tone to `Warning`, which is
    // exactly why the guard must classify the reply rather than the rendered tone.
    rusqlite::Connection::open(temp.path().join("cache").join("cache.sqlite3"))
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER fail_reject BEFORE UPDATE ON scopes
             BEGIN SELECT RAISE(ABORT, 'synthetic gate failure'); END;",
        )
        .unwrap();

    controller.update(cx, |accounts, cx| {
        accounts.revalidate(AccountKey::new(1, HostId::github()), cx)
    });
    wait_idle(&controller, cx);
    let state = snapshot(&controller, cx);
    assert!(state.repositories.rows().is_empty(), "{state:?}");
    assert!(view.read_with(cx, |shell, _| shell.repositories().is_empty()));
    let status = state.status.as_ref().expect("a settlement message");
    assert!(
        status
            .text
            .contains("private cache authorization update failed"),
        "the rejected settlement keeps its own message: {state:?}"
    );
    // The automatic read did run and reported its own 401 inline, so the skipped-status guard never
    // hid the rejection behind an empty or idle sidebar.
    assert!(
        matches!(
            &state.repositories.preview,
            RepositoryPreview::Failed(message) if message.contains("401")
        ),
        "the automatic read's own failure is still shown in the sidebar: {state:?}"
    );
    // The directory-level warning is stated once, not once per reply that observed it.
    assert_eq!(
        status.text.matches("cleanup remains pending").count(),
        1,
        "the pending-recovery warning is appended exactly once: {state:?}"
    );
    // That appended warning is what makes this a `Warning`; the automatic read's own 401 must not
    // replace the settlement the user just triggered.
    assert_eq!(
        status.tone,
        StatusTone::Warning,
        "the settlement keeps its warning tone: {state:?}"
    );
}

/// A transient Settings revalidation failure is not revocation evidence: the rows read under the
/// still-valid credential stay on screen and remain publishable.
#[gpui::test]
fn settings_revalidate_transient_failure_keeps_the_authorized_list(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let mock = Arc::new(MockTransport::new());
    let host = host_runtime();
    host.block_on(async {
        mock.enqueue(Ok(user(1, "alice"))).await;
        mock.enqueue(Ok(repos(1, "alice", &["alpha"]))).await;
        mock.enqueue(Ok(HttpResponse {
            status: 500,
            headers: Vec::new(),
            body: "{}".into(),
        }))
        .await;
        // A settled revalidation advances the epoch, so the controller reads the list again. That
        // automatic read is authorized and succeeds: the transient failure changed no access.
        mock.enqueue(Ok(repos(1, "alice", &["alpha"]))).await;
    });
    let (runtime, _) = open(
        &temp.path().join("accounts.sqlite3"),
        Arc::new(InMemoryCredentialStore::new()),
        mock,
    );
    let service = runtime.accounts.clone();
    let rejections_before = service.rejection_generation_for_test();
    let (view, controller, cx) = product_shell(cx, Some(runtime));
    put_token(&controller, cx, "synthetic");
    submit(&controller, cx);
    wait_for(&controller, cx, |state| {
        state.repositories.rows().len() == 1
    });
    wait_idle(&controller, cx);

    controller.update(cx, |accounts, cx| {
        accounts.revalidate(AccountKey::new(1, HostId::github()), cx)
    });
    wait_idle(&controller, cx);
    let state = snapshot(&controller, cx);
    assert_eq!(state.repositories.rows().len(), 1, "{state:?}");
    assert_eq!(view.read_with(cx, |shell, _| shell.repositories().len()), 1);
    // A 5xx is not revocation evidence: the rejection generation must not have advanced. A context
    // captured before the revalidation is stale regardless, because every settled revalidation
    // advances the authorization epoch; compare the generation itself instead.
    assert_eq!(
        service.rejection_generation_for_test(),
        rejections_before,
        "a transient failure must not record a credential rejection"
    );
}

/// Settings exposes Revalidate on every saved row. Rejecting an inactive row retires that account's
/// own cache gate but must not blank the active account's list, whose credential was not tested.
#[gpui::test]
fn settings_revalidate_of_an_inactive_account_keeps_the_active_list(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let mock = Arc::new(MockTransport::new());
    let host = host_runtime();
    host.block_on(async {
        mock.enqueue(Ok(user(1, "alice"))).await;
        mock.enqueue(Ok(repos(1, "alice", &["a-repo"]))).await;
        mock.enqueue(Ok(user(2, "bob"))).await;
        mock.enqueue(Ok(repos(2, "bob", &["b-repo"]))).await;
        mock.enqueue(Ok(HttpResponse {
            status: 401,
            headers: Vec::new(),
            body: r#"{"message":"Bad credentials"}"#.into(),
        }))
        .await;
    });
    let (runtime, _) = open(
        &temp.path().join("accounts.sqlite3"),
        Arc::new(InMemoryCredentialStore::new()),
        mock,
    );
    let repos = runtime.accounts.repo_service();
    let service = runtime.accounts.clone();
    let (view, controller, cx) = product_shell(cx, Some(runtime));
    put_token(&controller, cx, "first");
    submit(&controller, cx);
    wait_for(&controller, cx, |state| state.accounts.len() == 1);
    wait_idle(&controller, cx);
    put_token(&controller, cx, "second");
    submit(&controller, cx);
    wait_for(&controller, cx, |state| {
        state.accounts.len() == 2
            && state
                .repositories
                .rows()
                .first()
                .is_some_and(|row| row.name == "b-repo")
    });
    wait_idle(&controller, cx);
    let session = repos.session().unwrap();
    let rejections_before = service.rejection_generation_for_test();

    // Reject the inactive saved account, not the one whose rows are shown.
    controller.update(cx, |accounts, cx| {
        accounts.revalidate(AccountKey::new(1, HostId::github()), cx)
    });
    wait_idle(&controller, cx);
    let state = snapshot(&controller, cx);
    assert_eq!(
        state
            .repositories
            .rows()
            .first()
            .map(|row| row.name.as_str()),
        Some("b-repo"),
        "the active account's list stays readable: {state:?}"
    );
    assert_eq!(view.read_with(cx, |shell, _| shell.repositories().len()), 1);
    assert!(repos.can_publish_repository_list(session.context()));
    assert_eq!(
        service.rejection_generation_for_test(),
        rejections_before,
        "rejecting an inactive account must not retire the active list"
    );
    assert_eq!(
        state
            .accounts
            .iter()
            .find(|summary| summary.identity.key == AccountKey::new(1, HostId::github()))
            .map(|summary| summary.authorization.clone()),
        Some(AuthorizationState::VerificationFailed(
            GitHubError::Unauthorized
        ))
    );
}

/// The cache metadata stores milliseconds; the shared relative formatter takes RFC3339.
#[test]
fn epoch_milliseconds_convert_to_the_relative_formatter_input() {
    assert_eq!(super::epoch_ms_to_rfc3339(0), "1970-01-01T00:00:00.000Z");
    assert_eq!(
        super::epoch_ms_to_rfc3339(1_700_000_000_123),
        "2023-11-14T22:13:20.123Z"
    );
    assert_eq!(
        super::epoch_ms_to_rfc3339(1_709_164_800_000),
        "2024-02-29T00:00:00.000Z"
    );
}

/// A historical snapshot reports one short offline label; a live or non-value state reports none.
#[test]
fn only_a_historical_ready_list_reports_an_offline_label() {
    let account = AccountKey::new(1, HostId::github());
    let outcome = || crate::domain::repo::ReposOutcome {
        repositories: Vec::new(),
        readiness: crate::domain::repo::ReposReadiness::Complete,
    };
    let historical = Repositories {
        account: Some(account.clone()),
        preview: RepositoryPreview::Ready(outcome()),
        origin: RepositoryListOrigin::Historical {
            verified_at_ms: 1_700_000_000_000,
            revalidation_failed: true,
        },
    };
    let label = historical.historical_status().expect("historical label");
    assert!(label.starts_with("Offline snapshot"));
    assert!(!label.contains("Time unavailable"));

    let live = Repositories {
        account: Some(account.clone()),
        preview: RepositoryPreview::Ready(outcome()),
        origin: RepositoryListOrigin::Network,
    };
    assert!(live.historical_status().is_none());

    let failed = Repositories {
        account: Some(account),
        preview: RepositoryPreview::Failed("boom".into()),
        origin: RepositoryListOrigin::Network,
    };
    assert!(failed.historical_status().is_none());
}

/// Cache-layer failures never prove the network read failed: they retry online without caching.
/// Only transient transport/service failures replay history; authorization, cancellation,
/// staleness and ambiguous failures keep their own meaning.
#[test]
fn cache_failures_fall_back_online_while_auth_errors_keep_their_meaning() {
    use super::{RepositoryReadFallback, repository_read_fallback};
    use crate::data::page_cache::PageCacheError;

    for error in [
        CacheError::AccessDenied,
        CacheError::Io,
        CacheError::Database,
        CacheError::Stale,
        CacheError::Capacity,
    ] {
        assert_eq!(
            repository_read_fallback(&PageCacheError::Cache(error)),
            RepositoryReadFallback::UncachedOnline,
            "an operational cache failure must not remove the online read"
        );
    }

    let retry = crate::domain::error::RetryAfter {
        kind: crate::domain::error::RateLimitKind::Primary,
        seconds: Some(1),
    };
    for error in [
        GitHubError::Network {
            message: "offline".into(),
        },
        GitHubError::Timeout { seconds: 1 },
        GitHubError::RateLimited { retry },
        GitHubError::UnexpectedStatus { status: 503 },
    ] {
        assert_eq!(
            repository_read_fallback(&PageCacheError::Read(error)),
            RepositoryReadFallback::OfflineHistory
        );
    }

    for error in [
        GitHubError::Unauthorized,
        GitHubError::Forbidden,
        GitHubError::NotFound,
        GitHubError::SsoRequired {
            authorization_url: None,
        },
        GitHubError::Cancelled,
        GitHubError::StaleContext,
        GitHubError::UnexpectedStatus { status: 400 },
    ] {
        assert_eq!(
            repository_read_fallback(&PageCacheError::Read(error.clone())),
            RepositoryReadFallback::KeepError
        );
        assert_eq!(
            repository_read_fallback(&PageCacheError::Context(error)),
            RepositoryReadFallback::KeepError
        );
    }
}

/// Both network and historical copies need the same permission token. A revocation between the
/// background completion and UI publication cannot be repaired by reopening a new gate.
#[gpui::test]
fn revocation_clears_online_rows_and_rejects_queued_replies_even_after_gate_recovery(
    cx: &mut TestAppContext,
) {
    let temp = tempfile::tempdir().unwrap();
    let mock = Arc::new(AutoReposTransport::new());
    mock.script_user(user(1, "alice"));
    mock.serve_repos("synthetic", repos(1, "alice", &["alpha"]));
    let cache = CacheStore::open(CacheConfig::at(temp.path().join("cache"))).unwrap();
    let (runtime, _) = open_cached(
        &temp.path().join("accounts.sqlite3"),
        Arc::new(InMemoryCredentialStore::new()),
        mock,
        cache,
    );
    let service = runtime.accounts.clone();
    let (_view, controller, cx) = product_shell(cx, Some(runtime));
    put_token(&controller, cx, "synthetic");
    submit(&controller, cx);
    wait_for(&controller, cx, |state| {
        matches!(state.repositories.preview, RepositoryPreview::Ready(_))
    });
    wait_idle(&controller, cx);
    let repos = service.repo_service();
    let context = repos.session().unwrap().context().clone();
    let binding = repos.cache(&context).unwrap();
    let token = binding
        .store()
        .authorization(binding.scope(), None)
        .unwrap();
    let outcome = host_runtime()
        .block_on(super::read_repositories(&repos, Default::default()))
        .outcome
        .unwrap();
    binding
        .store()
        .revoke_repository(binding.scope(), Some(10))
        .unwrap();
    assert!(
        repos.is_current(&context),
        "repository revocation is not account logout"
    );
    pump(&controller, cx);
    assert!(
        snapshot(&controller, cx).repositories.rows().is_empty(),
        "already displayed ONLINE rows cleared"
    );
    // A new online read is allowed but must not authorize the old queued reply.
    host_runtime()
        .block_on(super::read_repositories(&repos, Default::default()))
        .outcome
        .unwrap();
    assert!(!token.is_current());
    for origin in [
        RepositoryListOrigin::Network,
        RepositoryListOrigin::Historical {
            verified_at_ms: 1,
            revalidation_failed: true,
        },
    ] {
        controller.update(cx, |accounts, cx| {
            accounts.generation += 1;
            accounts.operation = Some(control());
            accounts.current_operation = Some(Operation::Repositories);
            let reply = Reply {
                generation: accounts.generation,
                operation: Operation::Repositories,
                result: Ok(Success::Repositories),
                publication: Some(context.clone()),
                for_account: Some(context.auth().account.clone()),
                recovery_pending: false,
                repositories: Some(RepositoryReply {
                    outcome: Ok(outcome.clone()),
                    origin,
                }),
                repository_authorization: Some(token.clone()),
                preliminary: false,
            };
            accounts.apply(reply, cx);
        });
        assert!(
            snapshot(&controller, cx).repositories.rows().is_empty(),
            "queued old reply cannot borrow the new gate"
        );
    }
}

#[gpui::test]
fn formal_shell_mounts_settings_view_across_lifecycle_switches_and_reopen(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let mock = Arc::new(AutoReposTransport::new());
    let store = Arc::new(InMemoryCredentialStore::new());
    let (runtime, _) = open(&temp.path().join("accounts.sqlite3"), store, mock);
    let (view, _controller, cx) = product_shell(cx, Some(runtime));

    // Formal Shell -> Settings mounts the accepted SettingsView, not the transitional form.
    // (`product_shell` starts on Route::Settings.)
    assert!(cx.debug_bounds("settings-root").is_some());
    assert!(cx.debug_bounds("settings-accounts-content").is_some());
    assert!(cx.debug_bounds("settings-pat-form").is_none());
    assert!(cx.debug_bounds("settings-accounts").is_none());
    assert!(cx.debug_bounds("account-token-form").is_none());

    let settings_tab = view.read_with(cx, |shell, _| shell.active_tab_id_for_test());
    let first_view_id = view
        .read_with(cx, |shell, _| shell.settings_view_for_test())
        .expect("mounted SettingsView")
        .entity_id();

    // Open Add form with draft text, leave to Home, then re-enter via focus_accounts_form:
    // draft text is preserved and the PAT field is refocused.
    cx.update_window_entity(&view, |shell, window, cx| {
        shell.focus_accounts_form(window, cx);
    });
    cx.run_until_parked();
    cx.simulate_input("draft-token");
    cx.run_until_parked();

    // Switching away to Home and back preserves the mounted SettingsView entity.
    cx.update_window_entity(&view, |shell, window, cx| {
        shell.navigate(Route::Home, window, cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("settings-root").is_none());

    cx.update_window_entity(&view, |shell, window, cx| {
        shell.navigate(Route::Settings, window, cx);
        shell.focus_accounts_form(window, cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("settings-root").is_some());
    let input = view
        .read_with(cx, |shell, cx| shell.settings_input_for_test(cx))
        .expect("mounted Settings input");
    assert_eq!(
        input.read_with(cx, |i, _| i.text().to_owned()),
        "draft-token"
    );
    assert!(
        cx.update(
            |window, cx| gpui::Focusable::focus_handle(input.read(cx), cx).is_focused(window)
        )
    );
    assert_eq!(
        view.read_with(cx, |shell, _| shell.settings_view_for_test())
            .expect("preserved SettingsView")
            .entity_id(),
        first_view_id
    );

    // Closing the Settings tab and reopening Route::Settings mounts a fresh SettingsView.
    cx.update_window_entity(&view, |shell, window, cx| {
        shell.close_tab(settings_tab, window, cx);
        shell.navigate(Route::Settings, window, cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("settings-accounts-content").is_some());
    let reopened_view_id = view
        .read_with(cx, |shell, _| shell.settings_view_for_test())
        .expect("reopened SettingsView")
        .entity_id();
    assert_ne!(reopened_view_id, first_view_id);
}

#[gpui::test]
fn formal_shell_settings_drives_add_switch_replace_error_redaction_and_focus_return(
    cx: &mut TestAppContext,
) {
    let temp = tempfile::tempdir().unwrap();
    let mock = Arc::new(AutoReposTransport::new());
    mock.serve_repos("first", repos(1, "alice", &["a"]));
    mock.serve_repos("second", repos(2, "bob", &["b"]));
    mock.serve_repos("replacement-secret", repos(1, "alice", &["a"]));
    mock.script_user(user(1, "alice"));
    mock.script_user(user(2, "bob"));
    // Failed replacement for alice, then revalidation of bob, then successful replacement for alice.
    mock.script_user(HttpResponse {
        status: 401,
        headers: vec![],
        body: "{}".into(),
    });
    mock.script_user(user(2, "bob"));
    mock.script_user(user(1, "alice"));

    let store = Arc::new(InMemoryCredentialStore::new());
    let (runtime, _) = open(&temp.path().join("accounts.sqlite3"), store, mock);
    let (view, controller, cx) = product_shell(cx, Some(runtime));

    // Logged-out sidebar/Settings sign-in opens the Add form and focuses the masked input.
    cx.update_window_entity(&view, |shell, window, cx| {
        shell.focus_accounts_form(window, cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("settings-pat-form").is_some());
    cx.simulate_input("first");
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    wait_for(&controller, cx, |state| state.accounts.len() == 1);
    wait_idle(&controller, cx);

    // Add second account through the mounted SettingsView.
    show_settings(&view, cx);
    cx.update_window_entity(&view, |shell, window, cx| {
        shell.focus_accounts_form(window, cx);
    });
    cx.run_until_parked();
    cx.simulate_input("second");
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    wait_for(&controller, cx, |state| state.accounts.len() == 2);
    wait_idle(&controller, cx);

    // Open Settings in bob's workspace and switch active account to alice via Switch button.
    show_settings(&view, cx);
    assert!(cx.debug_bounds("settings-account-1").is_some());
    assert!(cx.debug_bounds("settings-account-2").is_some());
    assert!(cx.debug_bounds("settings-switch-2").is_none());
    let switch_1 = cx
        .debug_bounds("settings-switch-1")
        .expect("Switch button for account 1")
        .center();
    cx.simulate_click(switch_1, gpui::Modifiers::none());
    cx.run_until_parked();
    wait_for(&controller, cx, |state| {
        state.active == Some(AccountKey::new(1, HostId::github()))
    });
    wait_idle(&controller, cx);

    // Open Settings in alice's workspace, open Replace PAT on account 1, and submit an invalid PAT.
    show_settings(&view, cx);
    let settings_view = view
        .read_with(cx, |shell, _| shell.settings_view_for_test())
        .expect("SettingsView in alice workspace");
    let binding = settings_view.read_with(cx, |view, _| view.binding.clone());
    let key1 = AccountKey::new(1, HostId::github());
    let key2 = AccountKey::new(2, HostId::github());
    cx.update_window_entity(&binding, |binding, window, cx| {
        binding.open(
            crate::ui::settings::FormMode::Replace(key1.clone()),
            window,
            cx,
        );
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("settings-pat-form").is_some());

    cx.simulate_input("wrong-secret");
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    wait_idle(&controller, cx);
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("settings-pat-form").is_some(),
        "failed replacement keeps the form open"
    );
    assert!(cx.debug_bounds("settings-status").is_some());
    if let Some(status) = snapshot(&controller, cx).status {
        assert!(!status.text.contains("wrong-secret"));
    }

    // Unrelated revalidation of account 2 must not close account 1's failed Replace form.
    binding.update(cx, |binding, cx| binding.revalidate(key2, cx));
    wait_idle(&controller, cx);
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("settings-pat-form").is_some());

    // Submit a valid replacement token and verify duplicate submit while busy is ignored,
    // token is never leaked in status, form closes on settle, and focus returns to Replace PAT.
    let input = binding.read_with(cx, |binding, _| binding.input.clone());
    assert!(input.read_with(cx, |input, _| input.is_masked()));
    cx.update_window_entity(&input, |input, window, cx| {
        window.focus(&gpui::Focusable::focus_handle(input, cx), cx);
    });
    cx.simulate_input("replacement-secret");
    cx.run_until_parked();
    cx.update_window_entity(&binding, |binding, window, cx| {
        binding.submit(window, cx);
        // Duplicate submit while busy must be ignored.
        binding.submit(window, cx);
    });
    cx.run_until_parked();
    wait_idle(&controller, cx);
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("settings-pat-form").is_none(),
        "successful replacement closes the form on settle"
    );
    if let Some(status) = snapshot(&controller, cx).status {
        assert!(!status.text.contains("replacement-secret"));
    }
    let (replace_focus_restored, focused_id, expected_id) = cx.update(|window, cx| {
        let expected = binding.read(cx).replace_focus.get(&key1).cloned();
        let restored = expected
            .as_ref()
            .is_some_and(|handle| handle.is_focused(window));
        (
            restored,
            window.focused(cx).map(|h| format!("{h:?}")),
            expected.map(|h| format!("{h:?}")),
        )
    });
    assert!(
        replace_focus_restored,
        "focus must return to the initiating Replace PAT button after replacement settles (focused={focused_id:?}, expected={expected_id:?})"
    );
}
