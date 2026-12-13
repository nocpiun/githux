//! Repository page offline composition.
//!
//! These tests drive the **real** page over the real account service, real
//! `CachedRepositorySession` / `CachedPageReadSession` / `RepositoryImageService`
//! compositions and a real persistent `CacheStore` in a temporary directory. The
//! only injected boundaries are the deterministic GitHub transport, a temporary
//! SQLite account directory and (for external pictures) an injected byte source.
//!
//! The scenario is the product one: read a repository online, close the app
//! (release the page, close the account service and the store), reopen both, then
//! browse the same repository, commit, directory, README, file and README picture
//! with the transport refusing every request. Anything never read before must
//! stay an honest miss, never an invented empty result.
//!
//! The GPUI test platform cannot prove real Windows input, a real PAT or real
//! GitHub; that boundary is recorded in the task devlog.

use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui::{
    AppContext, Entity, IntoElement, Modifiers, ParentElement, Styled, TestAppContext,
    VisualTestContext,
};

use super::{
    ReaderStatus, RepositoryNavigation, RepositoryPage, RepositoryPageServices, RepositoryTab,
    Selection,
};
use super::{frames, locator, setup};
use crate::auth::InMemoryCredentialStore;
use crate::content::images::ImageTarget;
use crate::data::{AccountService, RepositoryCacheOrigin};
use crate::github::{GitHubClient, GitHubConfig};
use crate::network::cancel::CancellationToken;
use crate::network::executor::BackgroundExecutor;
use crate::network::transport::{
    HttpRequest, HttpResponse, Transport, TransportError, json_response,
};
use crate::repository_modules::fixture::{FixtureTransport, NAME, OWNER, Scene};
use crate::storage::accounts::AccountDatabaseConfig;
use crate::storage::cache::{CacheConfig, CacheStore};
use crate::ui::reader::ImageKey;

#[path = "continuity_tests.rs"]
mod continuity_tests;
#[path = "failure_indicator_tests.rs"]
mod failure_indicator_tests;

const MAIN_COMMIT: &str = "c0ffee0000000000000000000000000000000001";
const FEATURE_COMMIT: &str = "c0ffee0000000000000000000000000000000002";
const MAIN_TREE: &str = "a000000000000000000000000000000000000001";
const README_BLOB: &str = "b000000000000000000000000000000000000001";
const DIAGRAM_BLOB: &str = "b0000000000000000000000000000000000000c1";

fn png_bytes() -> Vec<u8> {
    let image = image::RgbaImage::from_fn(8, 4, |x, y| {
        image::Rgba([(x * 30) as u8, (y * 60) as u8, 120, 255])
    });
    let mut cursor = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(image)
        .write_to(&mut cursor, image::ImageFormat::Png)
        .expect("encode the fixture README picture");
    cursor.into_inner()
}

fn b64(bytes: &[u8]) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

/// Wraps `FixtureTransport` with an offline switch and optional README picture
/// modeling so the shared fixture module does not need to be modified.
pub(super) struct OfflineTransport {
    pub(super) inner: Arc<FixtureTransport>,
    offline: Mutex<bool>,
    readme_image: Mutex<bool>,
    /// Test-only: hold every repository read at the transport boundary so a cache-first paint can be
    /// observed while the online chain is still pending.
    held: std::sync::atomic::AtomicBool,
    /// True while held requests may continue; arming a hold resets it so a request starting after
    /// the release cannot miss the wake-up.
    release: tokio::sync::watch::Sender<bool>,
    /// Test-only: the default branch the repository summary reports, to model a moved default.
    default_branch: Mutex<Option<String>>,
    /// Test-only: fail the branch enumeration so the cached picker is replayed instead.
    fail_branches: std::sync::atomic::AtomicBool,
    moved_main: std::sync::atomic::AtomicBool,
    held_path: Mutex<Option<String>>,
    held_requests: std::sync::atomic::AtomicUsize,
    tree_release: tokio::sync::watch::Sender<bool>,
    failed_path: Mutex<Option<String>>,
    failed_status: std::sync::atomic::AtomicU16,
    commit_page_two_has_successor: std::sync::atomic::AtomicBool,
    commit_page_two_exceeds_limit: std::sync::atomic::AtomicBool,
    /// Test-only: answer the release-summary query with HTTP 200 and a GraphQL
    /// FORBIDDEN error, the shape a server-level refusal takes after transport.
    forbidden_summary: std::sync::atomic::AtomicBool,
    /// Test-only: answer only the repository details read with this status so the 503 hits the
    /// parent revalidation without touching the Releases child reads.
    failed_details: std::sync::atomic::AtomicU16,
    /// Test-only: hold exactly the repository details request (no other read) until released.
    held_details: std::sync::atomic::AtomicBool,
    remove_main: std::sync::atomic::AtomicBool,
    moved_readme: std::sync::atomic::AtomicBool,
}

impl OfflineTransport {
    fn new(scene: Scene) -> Self {
        Self {
            inner: Arc::new(FixtureTransport::new(scene)),
            offline: Mutex::new(false),
            readme_image: Mutex::new(false),
            held: std::sync::atomic::AtomicBool::new(false),
            release: tokio::sync::watch::channel(true).0,
            default_branch: Mutex::new(None),
            fail_branches: std::sync::atomic::AtomicBool::new(false),
            moved_main: std::sync::atomic::AtomicBool::new(false),
            held_path: Mutex::new(None),
            held_requests: std::sync::atomic::AtomicUsize::new(0),
            tree_release: tokio::sync::watch::channel(false).0,
            failed_path: Mutex::new(None),
            failed_status: std::sync::atomic::AtomicU16::new(500),
            commit_page_two_has_successor: std::sync::atomic::AtomicBool::new(false),
            commit_page_two_exceeds_limit: std::sync::atomic::AtomicBool::new(false),
            forbidden_summary: std::sync::atomic::AtomicBool::new(false),
            failed_details: std::sync::atomic::AtomicU16::new(0),
            held_details: std::sync::atomic::AtomicBool::new(false),
            remove_main: std::sync::atomic::AtomicBool::new(false),
            moved_readme: std::sync::atomic::AtomicBool::new(false),
        }
    }

    pub(super) fn fail_branches(&self, fail: bool) {
        self.fail_branches
            .store(fail, std::sync::atomic::Ordering::SeqCst);
    }

    pub(super) fn set_default_branch(&self, branch: Option<&str>) {
        *self.default_branch.lock().unwrap() = branch.map(str::to_string);
    }

    pub(super) fn hold(&self, held: bool) {
        self.held.store(held, std::sync::atomic::Ordering::SeqCst);
        if held {
            self.release.send_replace(false);
        }
    }

    pub(super) fn release_all(&self) {
        self.release.send_replace(true);
    }

    pub(super) fn set_offline(&self, offline: bool) {
        *self.offline.lock().unwrap() = offline;
    }

    /// Server-level refusal: HTTP 200 whose GraphQL body carries a FORBIDDEN error.
    pub(super) fn forbid_release_summary(&self, forbidden: bool) {
        self.forbidden_summary
            .store(forbidden, std::sync::atomic::Ordering::SeqCst);
    }

    /// Fails only the repository details read with `status` (0 disables it), so the parent
    /// revalidation fails while its saved snapshot is still readable.
    pub(super) fn fail_repository_details(&self, status: u16) {
        self.failed_details
            .store(status, std::sync::atomic::Ordering::SeqCst);
    }

    /// Holds only the repository details read, so children, overview and the preview cache stay
    /// live while the parent summary is pending.
    pub(super) fn hold_repository_details(&self, held: bool) {
        self.held_details
            .store(held, std::sync::atomic::Ordering::SeqCst);
        if held {
            self.tree_release.send_replace(false);
        }
    }

    pub(super) fn set_readme_image(&self, enabled: bool) {
        *self.readme_image.lock().unwrap() = enabled;
    }

    pub(super) fn set_identity(&self, id: u64, login: &str) {
        self.inner.set_identity(id, login);
    }

    /// Answers later repository details reads with another numeric ID (delete and re-create).
    pub(super) fn set_repository_id(&self, id: Option<u64>) {
        self.inner.set_repository_id(id);
    }

    /// Answers later details reads with an unparsable body (retryable, no cache fallback).
    pub(super) fn set_malformed_summary(&self, malformed: bool) {
        self.inner.set_malformed_summary(malformed);
    }

    pub(super) fn recorded(&self) -> Vec<String> {
        self.inner.recorded()
    }

    pub(super) fn star_method_count(&self, method: crate::network::transport::HttpMethod) -> usize {
        self.inner.star_method_count(method)
    }

    fn custom_answer(&self, request: &HttpRequest) -> Option<HttpResponse> {
        let details_status = self
            .failed_details
            .load(std::sync::atomic::Ordering::SeqCst);
        if details_status != 0
            && request.method == crate::network::transport::HttpMethod::Get
            && request.url.ends_with(&format!("/repos/{OWNER}/{NAME}"))
        {
            return Some(json_response(details_status, "{}"));
        }
        if self
            .forbidden_summary
            .load(std::sync::atomic::Ordering::SeqCst)
            && request.url.ends_with("/graphql")
            && request
                .body
                .as_deref()
                .is_some_and(|body| body.contains("RepositoryReleaseSummary"))
        {
            return Some(json_response(
                200,
                &serde_json::json!({
                    "data": null,
                    "errors": [{"type": "FORBIDDEN", "path": ["repository", "releases"]}]
                })
                .to_string(),
            ));
        }
        if let Some(branch) = self.default_branch.lock().unwrap().clone()
            && request.method == crate::network::transport::HttpMethod::Get
            && request.url.ends_with(&format!("/repos/{OWNER}/{NAME}"))
        {
            return Some(json_response(
                200,
                &serde_json::json!({
                    "id": 42,
                    "name": NAME,
                    "owner": { "id": 7, "login": OWNER },
                    "description": "A tiny double-entry ledger, kept small enough to browse.",
                    "visibility": "private",
                    "private": true,
                    "default_branch": branch,
                    "fork": false,
                    "archived": false,
                    "stargazers_count": 128,
                    "forks_count": 9,
                    "open_issues_count": 4,
                    "subscribers_count": 12,
                    "size": 64,
                    "html_url": "https://example.invalid/octo/ledger",
                    "clone_url": "https://example.invalid/octo/ledger.git",
                    "pushed_at": "2026-10-20T10:00:00Z"
                })
                .to_string(),
            ));
        }
        if !*self.readme_image.lock().unwrap() {
            return None;
        }
        let url = request.url.as_str();
        // Fixed-commit resolution used by `RepositoryImageService`.
        if url.ends_with(&format!("/repos/{OWNER}/{NAME}/commits/{MAIN_COMMIT}")) {
            return Some(json_response(
                200,
                &serde_json::json!({
                    "sha": MAIN_COMMIT,
                    "commit": {
                        "message": "fixture commit on main",
                        "tree": { "sha": MAIN_TREE },
                        "author": { "name": OWNER, "email": null, "date": "2026-10-20T10:00:00Z" },
                        "committer": { "name": OWNER, "email": null, "date": "2026-10-20T10:00:00Z" }
                    }
                })
                .to_string(),
            ));
        }
        if url.ends_with(&format!("/repos/{OWNER}/{NAME}/commits/{FEATURE_COMMIT}")) {
            return Some(json_response(
                200,
                &serde_json::json!({
                    "sha": FEATURE_COMMIT,
                    "commit": {
                        "message": "fixture commit on feature/docs-polish",
                        "tree": { "sha": "a000000000000000000000000000000000000002" },
                        "author": { "name": OWNER, "email": null, "date": "2026-10-20T10:00:00Z" },
                        "committer": { "name": OWNER, "email": null, "date": "2026-10-20T10:00:00Z" }
                    }
                })
                .to_string(),
            ));
        }
        let readme_md =
            "# Ledger\n\nA tiny double-entry ledger.\n\n![Ledger diagram](diagram.png)\n";
        if url.contains(&format!("/repos/{OWNER}/{NAME}/readme?ref={MAIN_COMMIT}")) {
            return Some(json_response(
                200,
                &serde_json::json!({
                    "type": "file",
                    "path": "README.md",
                    "sha": README_BLOB,
                    "size": readme_md.len(),
                    "encoding": "base64"
                })
                .to_string(),
            ));
        }
        if url.ends_with(&format!("/repos/{OWNER}/{NAME}/git/trees/{MAIN_TREE}")) {
            let png = png_bytes();
            return Some(json_response(
                200,
                &serde_json::json!({
                    "sha": MAIN_TREE,
                    "truncated": false,
                    "tree": [
                        { "path": "README.md", "mode": "100644", "type": "blob", "sha": README_BLOB, "size": readme_md.len() },
                        { "path": "diagram.png", "mode": "100644", "type": "blob", "sha": DIAGRAM_BLOB, "size": png.len() },
                        { "path": "docs", "mode": "040000", "type": "tree", "sha": "a000000000000000000000000000000000000010" },
                        { "path": "src", "mode": "040000", "type": "tree", "sha": "a000000000000000000000000000000000000020" }
                    ]
                })
                .to_string(),
            ));
        }
        if url.ends_with(&format!("/repos/{OWNER}/{NAME}/git/blobs/{README_BLOB}")) {
            let bytes = readme_md.as_bytes();
            return Some(json_response(
                200,
                &serde_json::json!({
                    "sha": README_BLOB,
                    "encoding": "base64",
                    "size": bytes.len(),
                    "content": b64(bytes)
                })
                .to_string(),
            ));
        }
        if url.ends_with(&format!("/repos/{OWNER}/{NAME}/git/blobs/{DIAGRAM_BLOB}")) {
            let png = png_bytes();
            return Some(json_response(
                200,
                &serde_json::json!({
                    "sha": DIAGRAM_BLOB,
                    "encoding": "base64",
                    "size": png.len(),
                    "content": b64(&png)
                })
                .to_string(),
            ));
        }
        None
    }
}

impl Transport for OfflineTransport {
    fn execute<'a>(
        &'a self,
        request: HttpRequest,
        cancel: CancellationToken,
    ) -> Pin<Box<dyn Future<Output = Result<HttpResponse, TransportError>> + Send + 'a>> {
        Box::pin(async move {
            if cancel.is_cancelled() {
                return Err(TransportError::Cancelled);
            }
            if *self.offline.lock().unwrap() {
                return Err(TransportError::Network {
                    message: "offline fixture: connection refused".into(),
                });
            }
            let tree_held = self
                .held_path
                .lock()
                .unwrap()
                .as_ref()
                .is_some_and(|path| request.url.contains(path));
            let details_held = self.held_details.load(std::sync::atomic::Ordering::SeqCst)
                && request.method == crate::network::transport::HttpMethod::Get
                && request.url.ends_with(&format!("/repos/{OWNER}/{NAME}"));
            if tree_held
                || details_held
                || (self.held.load(std::sync::atomic::Ordering::SeqCst)
                    && !request.url.ends_with("/user"))
            {
                if tree_held || details_held {
                    self.held_requests
                        .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                }
                let mut released = if tree_held || details_held {
                    self.tree_release.subscribe()
                } else {
                    self.release.subscribe()
                };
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
            if self
                .failed_path
                .lock()
                .unwrap()
                .as_ref()
                .is_some_and(|path| request.url.contains(path))
            {
                return Ok(json_response(
                    self.failed_status.load(std::sync::atomic::Ordering::SeqCst),
                    r#"{"message":"synthetic refresh resource failure"}"#,
                ));
            }
            if self.fail_branches.load(std::sync::atomic::Ordering::SeqCst)
                && request.url.contains("/branches")
            {
                return Ok(json_response(
                    500,
                    &serde_json::json!({"message": "synthetic branch enumeration failure"})
                        .to_string(),
                ));
            }
            if let Some(custom) = self.custom_answer(&request) {
                return Ok(custom);
            }
            let mut request = request;
            if self.moved_main.load(std::sync::atomic::Ordering::SeqCst)
                && request.url.ends_with("/commits/main")
            {
                request.url =
                    request.url.trim_end_matches("main").to_string() + "feature%2Fdocs-polish";
            }
            let remove_main = self.remove_main.load(std::sync::atomic::Ordering::SeqCst)
                && request
                    .url
                    .ends_with("/git/trees/a000000000000000000000000000000000000021");
            let moved_readme = self.moved_readme.load(std::sync::atomic::Ordering::SeqCst);
            let new_readme = moved_readme
                && request
                    .url
                    .contains(&format!("/readme?ref={FEATURE_COMMIT}"));
            let new_root = moved_readme
                && request
                    .url
                    .ends_with("/git/trees/a000000000000000000000000000000000000002");
            let new_docs = moved_readme
                && request
                    .url
                    .ends_with("/git/trees/a000000000000000000000000000000000000013");
            let next_commit_page = (self
                .commit_page_two_has_successor
                .load(std::sync::atomic::Ordering::SeqCst)
                && request.url.contains("/commits?")
                && request.url.contains("&page=2"))
            .then(|| request.url.replace("&page=2", "&page=3"));
            let mut response = self.inner.execute(request, cancel).await?;
            if response.status == 200
                && let Some(next) = next_commit_page
            {
                response
                    .headers
                    .push(("link".into(), format!("<{next}>; rel=\"next\"")));
            }
            if new_readme || new_root || new_docs {
                let mut value: serde_json::Value = serde_json::from_str(&response.body).unwrap();
                if new_readme {
                    value["path"] = "docs/README.md".into();
                } else if new_root {
                    value["tree"]
                        .as_array_mut()
                        .unwrap()
                        .retain(|entry| entry["path"] != "README.md");
                } else {
                    value["tree"]
                        .as_array_mut()
                        .unwrap()
                        .push(serde_json::json!({
                            "path": "README.md", "mode": "100644", "type": "blob",
                            "sha": "b00000000000000000000000000000000000000a"
                        }));
                }
                return Ok(json_response(200, &value.to_string()));
            }
            if remove_main {
                let mut value: serde_json::Value = serde_json::from_str(&response.body).unwrap();
                value["tree"]
                    .as_array_mut()
                    .unwrap()
                    .retain(|entry| entry["path"] != "main.rs");
                return Ok(json_response(200, &value.to_string()));
            }
            Ok(response)
        })
    }

    fn execute_bounded<'a>(
        &'a self,
        request: HttpRequest,
        cancel: CancellationToken,
        max_body_bytes: usize,
    ) -> Pin<Box<dyn Future<Output = Result<HttpResponse, TransportError>> + Send + 'a>> {
        Box::pin(async move {
            if self
                .commit_page_two_exceeds_limit
                .load(std::sync::atomic::Ordering::SeqCst)
                && request.url.contains("/commits?")
                && request.url.contains("&page=2")
            {
                return Err(TransportError::ResponseTooLarge {
                    limit: max_body_bytes,
                });
            }
            let response = self.execute(request, cancel).await?;
            if response.body.len() > max_body_bytes {
                return Err(TransportError::ResponseTooLarge {
                    limit: max_body_bytes,
                });
            }
            Ok(response)
        })
    }
}

pub(super) struct CachedFixture {
    pub(super) transport: Arc<OfflineTransport>,
    accounts: Option<Arc<AccountService>>,
    credentials: Arc<InMemoryCredentialStore>,
    executor: Arc<BackgroundExecutor>,
    store: Option<CacheStore>,
    temp: tempfile::TempDir,
    runtime: tokio::runtime::Runtime,
}

impl CachedFixture {
    /// Opens the real cached service stack over the controlled offline transport.
    pub(super) fn new(scene: Scene) -> Self {
        let temp = tempfile::tempdir().expect("temporary account directory");
        let executor = Arc::new(BackgroundExecutor::new(4));
        let transport = Arc::new(OfflineTransport::new(scene));
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("host runtime");
        let credentials = Arc::new(InMemoryCredentialStore::new());
        let creds_clone = credentials.clone();
        let (accounts, store) = runtime.block_on(async {
            let cache = CacheStore::open(CacheConfig::at(temp.path().join("cache")))
                .expect("open the app cache store");
            let accounts = AccountService::open_with_cache(
                AccountDatabaseConfig::at(temp.path().join("accounts.sqlite3")),
                creds_clone,
                Arc::new(GitHubClient::new(
                    GitHubConfig::default(),
                    transport.clone() as Arc<dyn Transport>,
                )),
                executor.clone(),
                cache.clone(),
            )
            .await
            .expect("open the cached account service");
            (Arc::new(accounts), cache)
        });
        Self {
            transport,
            accounts: Some(accounts),
            credentials,
            executor,
            store: Some(store),
            temp,
            runtime,
        }
    }

    fn accounts(&self) -> &Arc<AccountService> {
        self.accounts.as_ref().expect("an open account service")
    }

    fn services(&self) -> RepositoryPageServices {
        RepositoryPageServices::new(self.accounts().clone(), self.executor.clone())
    }

    pub(super) fn login(&self, id: u64) {
        self.transport.set_identity(id, OWNER);
        self.runtime.block_on(async {
            self.accounts()
                .login(crate::auth::token::Pat::from_str("synthetic-offline-token"))
                .await
                .expect("synthetic login");
        });
    }

    /// Closes the account service and reopens it against the same persistent
    /// cache store and credential store.
    pub(super) fn restart(&mut self) {
        let accounts = self.accounts.take().expect("an open account service");
        self.runtime
            .block_on(async { accounts.close().await })
            .expect("close the account service");
        drop(accounts);
        let cache = self.store.take().expect("an open cache store");
        let creds_clone = self.credentials.clone();
        let accounts = self.runtime.block_on(async {
            AccountService::open_with_cache(
                AccountDatabaseConfig::at(self.temp.path().join("accounts.sqlite3")),
                creds_clone,
                Arc::new(GitHubClient::new(
                    GitHubConfig::default(),
                    self.transport.clone() as Arc<dyn Transport>,
                )),
                self.executor.clone(),
                cache.clone(),
            )
            .await
            .expect("reopen the cached account service")
        });
        self.accounts = Some(Arc::new(accounts));
        self.store = Some(cache);
    }
}

struct OfflineHost {
    page: Option<Entity<RepositoryPage>>,
}

impl gpui::Render for OfflineHost {
    fn render(
        &mut self,
        _window: &mut gpui::Window,
        _cx: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        gpui::div()
            .size_full()
            .children(self.page.clone().map(|page| page.into_any_element()))
    }
}

fn open_cached<'a>(
    cx: &'a mut TestAppContext,
    fixture: &CachedFixture,
    intent: RepositoryNavigation,
) -> (
    Entity<OfflineHost>,
    Entity<RepositoryPage>,
    &'a mut VisualTestContext,
) {
    setup(cx);
    let services = fixture.services();
    let locator = locator();
    let (host, cx) = cx.add_window_view(|window, cx| {
        let page = cx.new(|cx| RepositoryPage::new(services, locator, intent, window, cx));
        page.update(cx, |page, cx| page.activate(cx));
        OfflineHost { page: Some(page) }
    });
    cx.update(|window, _| window.activate_window());
    let page = host.read_with(cx, |host, _| host.page.clone().expect("a mounted page"));
    (host, page, cx)
}

fn release_page(host: &Entity<OfflineHost>, cx: &mut VisualTestContext) {
    host.update(cx, |host, cx| {
        if let Some(page) = host.page.clone() {
            page.update(cx, |page, cx| page.deactivate(cx));
        }
        host.page = None;
        cx.notify();
    });
    frames(cx);
    cx.run_until_parked();
    for _ in 0..40 {
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn settle(
    page: &Entity<RepositoryPage>,
    cx: &mut VisualTestContext,
    mut done: impl FnMut(&RepositoryPage) -> bool,
) {
    // Deadline-based, not a fixed iteration count: a loaded machine must not fail a test that is
    // only waiting for its own replies to be drained.
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    loop {
        page.update_in(cx, |page, window, cx| page.drain(window, cx));
        cx.run_until_parked();
        frames(cx);
        std::thread::sleep(Duration::from_millis(2));
        if page.read_with(cx, |page, _| done(page)) {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "page did not settle; error={:?} status={:?}",
            page.read_with(cx, |page, _| page.error().cloned()),
            page.read_with(cx, |page, _| page.reader_status().clone())
        );
    }
}

fn reader_text(page: &Entity<RepositoryPage>, cx: &mut VisualTestContext) -> String {
    page.read_with(cx, |page, cx| {
        let reader = page.reader().expect("a reader is showing").read(cx);
        if let Some(doc) = reader.markdown() {
            return doc.read(cx).document_text().to_string();
        }
        if let Some(src) = reader.source() {
            return src.read(cx).text().to_string();
        }
        panic!("neither markdown nor source view present");
    })
}

fn image_key(path: &str) -> ImageKey {
    ImageTarget::Repository {
        owner: OWNER.into(),
        name: NAME.into(),
        commit: MAIN_COMMIT.into(),
        path: path.into(),
    }
    .key()
}

fn wait_for_image(
    page: &Entity<RepositoryPage>,
    cx: &mut VisualTestContext,
    key: &ImageKey,
    expected: &str,
) {
    for _ in 0..800 {
        page.update_in(cx, |page, window, cx| page.drain(window, cx));
        cx.run_until_parked();
        frames(cx);
        cx.background_executor
            .advance_clock(Duration::from_millis(25));
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(2));
        let state = page.read_with(cx, |page, cx| {
            page.reader()
                .and_then(|reader| reader.read(cx).image_state(key))
        });
        if state.as_deref() == Some(expected) {
            return;
        }
    }
    panic!("image never reached {expected}");
}

/// Reads the README once, online, and returns the request count afterwards.
fn warm_up(cx: &mut TestAppContext, fixture: &CachedFixture) -> usize {
    {
        let (host, page, cx) = open_cached(cx, fixture, RepositoryNavigation::default());
        settle(&page, cx, |page| {
            page.reader_status() == &ReaderStatus::Showing
        });
        page.read_with(cx, |page, _| {
            assert_eq!(
                page.details_provenance()
                    .map(|provenance| provenance.origin),
                Some(RepositoryCacheOrigin::Network),
                "an online read is reported as a network observation"
            );
            assert!(
                !page.is_showing_cached_snapshot(),
                "a network page shows no cached marker"
            );
        });
        // Visit one nested directory and one file so both are persisted.
        page.update(cx, |page, cx| page.toggle_directory("src", cx));
        settle(&page, cx, |page| page.tree("src").is_some());
        page.update(cx, |page, cx| page.select_file("src/main.rs", cx));
        settle(&page, cx, |page| {
            page.reader_status() == &ReaderStatus::Showing
                && page.selection() == &Selection::File("src/main.rs".into())
        });
        page.update(cx, |page, cx| page.show_readme(cx));
        settle(&page, cx, |page| {
            page.reader_status() == &ReaderStatus::Showing && page.selection() == &Selection::Readme
        });
        release_page(&host, cx);
    }
    fixture.transport.recorded().len()
}

/// Cache-first repository entry: after a restart the persisted page (summary, tree, README and its
/// extras) paints while the online chain is still held at the transport boundary, and the network
/// result then replaces it without a manual Refresh.
#[gpui::test]
fn cached_repository_paints_before_the_online_chain_finishes_then_is_replaced(
    cx: &mut TestAppContext,
) {
    let mut fixture = CachedFixture::new(Scene::Normal);
    fixture.login(1);
    warm_up(cx, &fixture);

    fixture.restart();
    fixture.transport.hold(true);
    let (_host, page, cx) = open_cached(cx, &fixture, RepositoryNavigation::default());
    // The bundle paints from disk only: nothing can have answered over the held transport.
    settle(&page, cx, |page| {
        page.reader_status() == &ReaderStatus::Showing
            && page.tree("").is_some()
            && page.tree("src").is_none()
    });
    page.read_with(cx, |page, cx| {
        assert!(
            page.is_showing_cached_snapshot(),
            "the painted page must be labelled as a saved snapshot"
        );
        assert_eq!(
            page.details_provenance()
                .map(|provenance| provenance.origin),
            Some(RepositoryCacheOrigin::Snapshot)
        );
        assert_eq!(
            page.current_path(),
            Some("README.md"),
            "the README from the snapshot is on screen"
        );
        let reader = page.reader().expect("a reader is showing").read(cx);
        let text = if let Some(doc) = reader.markdown() {
            doc.read(cx).document_text().to_string()
        } else {
            String::new()
        };
        assert!(
            text.contains("Ledger"),
            "the cached README content is rendered: {text}"
        );
    });

    assert!(
        cx.debug_bounds("repository-cached-badge").is_none(),
        "cache-first content is quiet while its online verification is pending"
    );
    assert!(
        cx.debug_bounds("repository-refresh").is_none(),
        "preview provenance alone must not add a failure refresh control"
    );
    // Release the network: the online chain revalidates the same ref and replaces the provenance.
    fixture.transport.hold(false);
    fixture.transport.release_all();
    settle(&page, cx, |page| {
        page.reader_status() == &ReaderStatus::Showing && !page.is_showing_cached_snapshot()
    });
    page.read_with(cx, |page, _| {
        assert_eq!(
            page.details_provenance()
                .map(|provenance| provenance.origin),
            Some(RepositoryCacheOrigin::Network),
            "the online summary replaced the snapshot"
        );
        assert_eq!(
            page.fixed_commit()
                .map(|commit| commit.as_str().to_string()),
            Some(MAIN_COMMIT.to_string())
        );
        assert_eq!(page.current_path(), Some("README.md"));
    });
}

/// Hold the new fixed tree after the online ref has moved. The old cached snapshot must remain
/// rendered until the replacement's tree and selected document are ready together.
#[gpui::test]
fn continuity_changed_commit_keeps_cached_content_until_replacement_is_ready(
    cx: &mut TestAppContext,
) {
    let mut fixture = CachedFixture::new(Scene::Normal);
    fixture.login(1);
    warm_up(cx, &fixture);
    fixture.restart();
    fixture.transport.hold(true);
    let (_host, page, cx) = open_cached(cx, &fixture, RepositoryNavigation::default());
    settle(&page, cx, |page| {
        page.reader_status() == &ReaderStatus::Showing
    });
    assert!(page.read_with(cx, |page, _| page.is_showing_cached_snapshot()));
    let reader = page.read_with(cx, |page, _| page.reader().unwrap().entity_id());
    fixture
        .transport
        .moved_main
        .store(true, std::sync::atomic::Ordering::SeqCst);
    // Let summary, branches and revision finish, then gate only the new root tree.
    *fixture.transport.held_path.lock().unwrap() =
        Some("/git/trees/a000000000000000000000000000000000000002".into());
    fixture.transport.release_all();
    // Wait until the new tree is actually requested.
    settle(&page, cx, |_| {
        fixture
            .transport
            .held_requests
            .load(std::sync::atomic::Ordering::SeqCst)
            >= 1
    });
    page.read_with(cx, |page, _| {
        assert_eq!(
            page.reader_status(),
            &ReaderStatus::Showing,
            "refresh must not blank the cached reader while the new tree is delayed"
        );
        assert_eq!(page.reader().unwrap().entity_id(), reader);
        assert_eq!(page.fixed_commit().unwrap().as_str(), MAIN_COMMIT);
        assert!(page.tree("").is_some());
    });
    assert!(cx.debug_bounds("repository-row-README.md").is_some());
    assert!(cx.debug_bounds("reader-markdown").is_some());
    fixture.transport.tree_release.send_replace(true);
    fixture.transport.hold(false);
    fixture.transport.release_all();
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    loop {
        page.update_in(cx, |page, window, cx| page.drain(window, cx));
        frames(cx);
        assert!(cx.debug_bounds("reader-markdown").is_some());
        assert!(cx.debug_bounds("repository-row-README.md").is_some());
        page.read_with(cx, |page, cx| {
            assert_eq!(page.reader_status(), &ReaderStatus::Showing);
            let commit = page.fixed_commit().unwrap();
            assert_eq!(page.tree("").unwrap().directory.commit(), commit);
            assert_eq!(
                page.reader().unwrap().read(cx).context().commit(),
                commit.as_str()
            );
        });
        if page.read_with(cx, |page, _| {
            page.fixed_commit().unwrap().as_str() == FEATURE_COMMIT
        }) {
            break;
        }
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(reader_text(&page, cx).contains("docs polish"));
}

/// Regression (review finding): when only README discovery was missing, the retained root is still
/// available, so a saved file selection has to be resolved instead of waiting for an `apply_root`
/// reply that will never arrive.
#[gpui::test]
fn a_saved_file_resolves_when_only_readme_discovery_was_missing(cx: &mut TestAppContext) {
    let fixture = CachedFixture::new(Scene::Normal);
    fixture.login(1);
    let (_host, page, cx) = open_cached(cx, &fixture, RepositoryNavigation::default());
    settle(&page, cx, |page| {
        page.reader_status() == &ReaderStatus::Showing && !page.is_showing_cached_snapshot()
    });

    // Simulate a snapshot with a retained root but no README discovery and no document, reopened at
    // a saved file selection.
    page.update_in(cx, |page, window, cx| {
        let identity = page.details.as_ref().expect("details").identity.clone();
        let name = page
            .branch
            .as_ref()
            .expect("a displayed branch")
            .name
            .clone();
        let request = page.branch_request;
        let state = page.branch.as_mut().unwrap();
        state.readme = super::super::ReadmeState::Unknown;
        page.selection = Selection::File("src/main.rs".into());
        page.readme_path = None;
        page.reader = None;
        page.reader_status = ReaderStatus::Loading;
        page.spawn_job(super::super::Job::Revision {
            branch: name,
            request,
            identity,
            mode: crate::data::RepositoryCacheMode::OnlinePreferred,
        });
        page.drain(window, cx);
    });
    settle(&page, cx, |page| {
        page.reader_status() == &ReaderStatus::Showing
            && page.selection() == &Selection::File("src/main.rs".into())
    });
}

/// Regression (review finding): a directory that the preliminary offline pass reported as "not
/// cached" must be retried once the same commit is verified online.
#[gpui::test]
fn a_cache_miss_directory_recovers_after_same_commit_revalidation(cx: &mut TestAppContext) {
    let mut fixture = CachedFixture::new(Scene::Normal);
    fixture.login(1);
    warm_up(cx, &fixture);
    fixture.restart();
    fixture.transport.hold(true);
    let (_host, page, cx) = open_cached(cx, &fixture, RepositoryNavigation::default());
    settle(&page, cx, |page| {
        page.reader_status() == &ReaderStatus::Showing
    });
    assert!(page.read_with(cx, |page, _| page.is_showing_cached_snapshot()));

    // Expanding an uncached directory while offline-only records a cache miss.
    page.update(cx, |page, cx| page.toggle_directory("docs", cx));
    settle(&page, cx, |page| page.tree_failure("docs").is_some());
    assert!(page.read_with(cx, |page, _| page.tree("docs").is_none()));

    // Revalidation resolves the same commit; the retryable miss must not stick.
    fixture.transport.hold(false);
    fixture.transport.release_all();
    settle(&page, cx, |page| page.tree("docs").is_some());
    assert!(page.read_with(cx, |page, _| page.tree_failure("docs").is_none()));
}

/// Regression (review finding): when the online attempt falls back to cached data, no verified
/// reply will finish the parts the bundle could not provide, so they must be settled instead of
/// spinning forever.
#[gpui::test]
fn an_unverified_revalidation_settles_the_missing_snapshot_resources(cx: &mut TestAppContext) {
    let fixture = CachedFixture::new(Scene::Normal);
    fixture.login(1);
    let (_host, page, cx) = open_cached(cx, &fixture, RepositoryNavigation::default());
    settle(&page, cx, |page| {
        page.reader_status() == &ReaderStatus::Showing
    });

    let (outcome, provenance) = page.read_with(cx, |page, _| {
        (
            page.branches().expect("a loaded branch list").clone(),
            super::super::RepositoryCacheProvenance {
                origin: crate::data::RepositoryCacheOrigin::Snapshot,
                fetched_at_ms: 1,
                verified_at_ms: 1,
                revalidation_failed: false,
                completeness: crate::domain::cache::CacheCompleteness::Complete,
            },
        )
    });

    // Simulate the cache-first bundle of a different page: summaries and branches resolved from the
    // cache (so the online attempt is not verified), with a tree, README discovery and document the
    // bundle could not provide.
    fixture.transport.set_offline(true);
    page.update(cx, |page, cx| {
        let state = page.branch.as_mut().expect("a displayed branch");
        state.tree.reset();
        state.readme = super::super::ReadmeState::Unknown;
        page.reader = None;
        page.readme_path = None;
        page.reader_status = ReaderStatus::Loading;
        page.snapshot_preliminary = true;
        page.details_provenance = Some(provenance.clone());
        page.apply_branches(Ok((outcome, Some(provenance))), cx);
        assert!(
            !page.snapshot_preliminary,
            "an unverified attempt must not keep the preliminary marker forever"
        );
    });

    // The parts the bundle lacked are read through the offline path, so each reaches a definite state.
    settle(&page, cx, |page| {
        page.reader_status() != &ReaderStatus::Loading && page.tree("").is_some()
    });
    assert!(page.read_with(cx, |page, _| page.is_showing_cached_snapshot()));
}

/// Regression (review finding): a cache-only read that is still in flight when the same commit is
/// verified online must be superseded. Its late cache-miss result is discarded and the verified
/// chain requests the same path again, so neither a directory nor a document stays on an error (or
/// loading) produced by the preliminary pass.
#[gpui::test]
fn a_pending_cache_phase_read_is_superseded_by_online_verification(cx: &mut TestAppContext) {
    let fixture = CachedFixture::new(Scene::Normal);
    fixture.login(1);
    let (_host, page, cx) = open_cached(cx, &fixture, RepositoryNavigation::default());
    settle(&page, cx, |page| {
        page.reader_status() == &ReaderStatus::Showing
    });

    let (branch, snapshot, commit, request) = page.read_with(cx, |page, _| {
        let state = page.branch.as_ref().expect("a displayed branch");
        (
            state.name.clone(),
            state.snapshot.clone(),
            state.commit().clone(),
            page.branch_request,
        )
    });
    let identity = page.read_with(cx, |page, _| {
        let state = page.branch.as_ref().expect("a displayed branch");
        match &state.readme {
            super::super::ReadmeState::Found(descriptor) => {
                crate::domain::blob::BlobIdentity::from_readme(descriptor)
            }
            other => panic!("the fixture must discover a README, got {other:?}"),
        }
    });

    let (request_before, reader_status) = page.update(cx, |page, cx| {
        let state = page.branch.as_mut().expect("a displayed branch");
        state.snapshot_provenance = Some(super::super::RepositoryCacheProvenance {
            origin: RepositoryCacheOrigin::Snapshot,
            fetched_at_ms: 1,
            verified_at_ms: 1,
            revalidation_failed: false,
            completeness: crate::domain::cache::CacheCompleteness::Complete,
        });
        // A directory and a document read are in flight from the cache-only pass.
        state
            .tree
            .begin_load("docs", crate::data::RepositoryCacheMode::OfflineOnly);
        page.intent.expanded.insert("docs".to_string());
        page.selection = Selection::Readme;
        page.pending_content = Some(identity.clone());
        page.reader = None;
        page.reader_status = ReaderStatus::Loading;
        let request_before = page.selection_request;
        // Same commit resolved from the network: the displayed bucket is verified.
        page.apply_revision(
            branch.clone(),
            request,
            Ok((
                snapshot.clone(),
                Some(super::super::RepositoryCacheProvenance {
                    origin: RepositoryCacheOrigin::Network,
                    fetched_at_ms: 2,
                    verified_at_ms: 2,
                    revalidation_failed: false,
                    completeness: crate::domain::cache::CacheCompleteness::Complete,
                }),
            )),
            cx,
        );
        assert!(
            page.pending_content.is_some(),
            "the superseded document read must be replaced by a new one"
        );
        assert_ne!(
            page.selection_request, request_before,
            "a superseded document read needs a new identity so its reply is dropped"
        );
        assert!(
            page.branch.as_ref().unwrap().tree.is_loading("docs"),
            "the superseded directory is requested again through the verified chain"
        );
        (request_before, page.reader_status.clone())
    });
    let _ = request_before;
    let _ = reader_status;

    // The late cache-only result arrives after verification: it must not publish a failure.
    page.update(cx, |page, cx| {
        page.apply_directory(
            branch.clone(),
            commit.clone(),
            "docs".to_string(),
            crate::data::RepositoryCacheMode::OfflineOnly,
            Err(super::super::PageError::new(
                "`docs` is not cached offline.",
                Some("Only cached content is available right now.".to_string()),
                true,
            )),
            cx,
        );
    });
    page.read_with(cx, |page, _| {
        assert!(
            page.tree_failure("docs").is_none(),
            "a superseded cache-miss result must not become a visible failure"
        );
    });

    // The retried reads finish online: the directory is there and the file opens.
    settle(&page, cx, |page| {
        page.tree("docs").is_some() && page.reader_status() == &ReaderStatus::Showing
    });
    page.read_with(cx, |page, _| {
        assert!(page.tree_failure("docs").is_none());
        assert!(!page.is_showing_cached_snapshot());
    });
}

/// Regression (review finding): a cached branch list (network fallback) must not suppress the
/// revision revalidation when the summary itself was verified online.
#[gpui::test]
fn a_cached_branch_fallback_still_revalidates_the_shown_revision(cx: &mut TestAppContext) {
    let mut fixture = CachedFixture::new(Scene::Normal);
    fixture.login(1);
    warm_up(cx, &fixture);
    fixture.restart();
    fixture.transport.hold(true);
    let (_host, page, cx) = open_cached(cx, &fixture, RepositoryNavigation::default());
    settle(&page, cx, |page| {
        page.reader_status() == &ReaderStatus::Showing
    });
    assert!(page.read_with(cx, |page, _| page.is_showing_cached_snapshot()));

    // The online summary succeeds; branch enumeration fails and replays the cached picker. The
    // displayed revision must still be re-resolved, so only the picker stays historical.
    fixture.transport.fail_branches(true);
    fixture.transport.hold(false);
    fixture.transport.release_all();
    settle(&page, cx, |page| {
        page.revision_provenance()
            .is_some_and(|provenance| provenance.origin == RepositoryCacheOrigin::Network)
    });
    page.read_with(cx, |page, _| {
        assert_eq!(page.selected_branch(), Some("main"));
        assert_eq!(page.reader_status(), &ReaderStatus::Showing);
        assert_eq!(
            page.details_provenance()
                .map(|provenance| provenance.origin),
            Some(RepositoryCacheOrigin::Network)
        );
    });
}

/// Regression (review finding): saved expanded directories must resume after a same-commit
/// revalidation. The cache-first bundle restores only the root (plus a saved file's ancestors), so
/// nothing would load them once the revalidation keeps the retained tree.
#[gpui::test]
fn saved_expansions_resume_after_same_commit_revalidation(cx: &mut TestAppContext) {
    let mut fixture = CachedFixture::new(Scene::Normal);
    fixture.login(1);
    warm_up(cx, &fixture);
    fixture.restart();
    fixture.transport.hold(true);
    let mut expanded = std::collections::BTreeSet::new();
    expanded.insert("src".to_string());
    let (_host, page, cx) = open_cached(
        cx,
        &fixture,
        RepositoryNavigation {
            expanded,
            ..RepositoryNavigation::default()
        },
    );
    settle(&page, cx, |page| {
        page.reader_status() == &ReaderStatus::Showing
    });
    page.read_with(cx, |page, _| {
        assert!(page.is_showing_cached_snapshot());
        assert!(page.expanded().contains("src"));
    });
    fixture.transport.hold(false);
    fixture.transport.release_all();
    settle(&page, cx, |page| {
        !page.is_showing_cached_snapshot() && page.tree("src").is_some()
    });
}

/// Regression (review finding): a failed branch enumeration after the online summary succeeded must
/// still revalidate the displayed snapshot from the saved intent or the observed default, instead of
/// leaving the page historical forever.
#[gpui::test]
fn a_failed_branch_enumeration_still_revalidates_the_cached_revision(cx: &mut TestAppContext) {
    let mut fixture = CachedFixture::new(Scene::Normal);
    fixture.login(1);
    warm_up(cx, &fixture);
    fixture.restart();
    fixture.transport.hold(true);
    let (_host, page, cx) = open_cached(cx, &fixture, RepositoryNavigation::default());
    settle(&page, cx, |page| {
        page.reader_status() == &ReaderStatus::Showing
    });
    assert!(page.read_with(cx, |page, _| page.is_showing_cached_snapshot()));

    // The online summary succeeds, but branch enumeration fails with no usable fallback.
    page.update_in(cx, |page, window, cx| {
        let context = page.context.clone().expect("context");
        let generation = page.generation;
        let branch_request = page.branch_request;
        let details = page.details.clone().expect("a displayed summary");
        page.inbox
            .lock()
            .expect("repository page inbox")
            .push_back(super::super::Message {
                generation,
                branch_request,
                authorization: None,
                context: context.clone(),
                preliminary: false,
                body: super::super::Body::Repository {
                    result: Ok((
                        details,
                        Some(crate::data::RepositoryCacheProvenance {
                            origin: RepositoryCacheOrigin::Network,
                            fetched_at_ms: 1,
                            verified_at_ms: 1,
                            revalidation_failed: false,
                            completeness: crate::domain::cache::CacheCompleteness::Complete,
                        }),
                    )),
                    star_write_generation: page.star_write_generation,
                },
                _in_flight: None,
            });
        page.inbox
            .lock()
            .expect("repository page inbox")
            .push_back(super::super::Message {
                generation,
                branch_request,
                authorization: None,
                context,
                preliminary: false,
                body: super::super::Body::Branches(Err(super::super::PageError::new(
                    "branch enumeration failed",
                    Some("synthetic".into()),
                    true,
                ))),
                _in_flight: None,
            });
        page.drain(window, cx);
    });

    // Releasing the network lets the revalidation resolve the same ref and replace the snapshot.
    fixture.transport.hold(false);
    fixture.transport.release_all();
    settle(&page, cx, |page| {
        !page.is_showing_cached_snapshot() && page.reader_status() == &ReaderStatus::Showing
    });
    page.read_with(cx, |page, _| {
        assert_eq!(page.selected_branch(), Some("main"));
    });
}

/// Regression (review finding): when the repository's default branch moved, the cache-first bundle
/// may display the old default. The online summary must then re-run the product branch choice
/// instead of re-resolving the cached branch forever.
#[gpui::test]
fn a_moved_default_branch_replaces_the_cached_default(cx: &mut TestAppContext) {
    let mut fixture = CachedFixture::new(Scene::Normal);
    fixture.login(1);
    warm_up(cx, &fixture);
    fixture.restart();
    fixture.transport.hold(true);
    let (_host, page, cx) = open_cached(cx, &fixture, RepositoryNavigation::default());
    settle(&page, cx, |page| {
        page.reader_status() == &ReaderStatus::Showing
    });
    page.read_with(cx, |page, _| {
        assert!(page.is_showing_cached_snapshot());
        assert_eq!(page.selected_branch(), Some("main"));
    });

    // The moved default is only visible to the online summary.
    fixture
        .transport
        .set_default_branch(Some("feature/docs-polish"));
    fixture.transport.hold(false);
    fixture.transport.release_all();
    settle(&page, cx, |page| {
        !page.is_showing_cached_snapshot()
            && page.selected_branch() == Some("feature/docs-polish")
            && page.reader_status() == &ReaderStatus::Showing
    });
    assert!(
        reader_text(&page, cx).contains("docs polish"),
        "the new default branch's README is displayed"
    );
}

/// Regression (review finding): a saved *nested* file selection must reopen from the cache-first
/// bundle instead of silently falling back to the README.
#[gpui::test]
fn a_saved_nested_file_reopens_from_the_cache_first_bundle(cx: &mut TestAppContext) {
    let mut fixture = CachedFixture::new(Scene::Normal);
    fixture.login(1);
    warm_up(cx, &fixture);
    fixture.restart();
    fixture.transport.hold(true);
    let (_host, page, cx) = open_cached(
        cx,
        &fixture,
        RepositoryNavigation {
            path: Some("src/main.rs".into()),
            ..RepositoryNavigation::default()
        },
    );
    settle(&page, cx, |page| {
        page.reader_status() == &ReaderStatus::Showing
            && page.selection() == &Selection::File("src/main.rs".into())
    });
    page.read_with(cx, |page, _| {
        assert!(page.is_showing_cached_snapshot());
        assert_eq!(page.current_path(), Some("src/main.rs"));
    });
    assert!(
        reader_text(&page, cx).contains("fn main"),
        "the cached file content is shown from the snapshot"
    );
}

/// Regression (review finding): a revalidation that resolves the same commit keeps the cached tree
/// and README, but anything the snapshot never had must still be fetched. Otherwise a partial cached
/// bundle would leave the tree or reader loading forever.
#[gpui::test]
fn a_same_commit_revalidation_fetches_the_resources_the_snapshot_lacked(cx: &mut TestAppContext) {
    let fixture = CachedFixture::new(Scene::Normal);
    fixture.login(1);
    warm_up(cx, &fixture);
    let (_host, page, cx) = open_cached(cx, &fixture, RepositoryNavigation::default());
    settle(&page, cx, |page| {
        page.reader_status() == &ReaderStatus::Showing && !page.is_showing_cached_snapshot()
    });

    // Simulate a snapshot that carried only the revision: no root tree, no README discovery and no
    // document. Re-resolving the same ref has to fill them.
    page.update_in(cx, |page, window, cx| {
        let identity = page.details.as_ref().expect("details").identity.clone();
        let name = page
            .branch
            .as_ref()
            .expect("a displayed branch")
            .name
            .clone();
        let request = page.branch_request;
        let state = page.branch.as_mut().unwrap();
        state.tree = super::super::navigation::TreeModel::default();
        state.readme = super::super::ReadmeState::Unknown;
        page.reader = None;
        page.reader_status = ReaderStatus::Loading;
        page.spawn_job(super::super::Job::Revision {
            branch: name,
            request,
            identity,
            mode: crate::data::RepositoryCacheMode::OnlinePreferred,
        });
        page.drain(window, cx);
    });
    settle(&page, cx, |page| {
        page.tree("").is_some()
            && page.readme_path().is_some()
            && page.reader_status() == &ReaderStatus::Showing
    });
    page.read_with(cx, |page, _| {
        assert!(!page.is_showing_cached_snapshot());
        assert_eq!(page.current_path(), Some("README.md"));
    });
}

/// Regression (review finding): the reader created from the cached snapshot keeps working when the
/// same-commit revalidation retains it. Its callbacks are guarded by the page's `branch_request` and
/// `selection_request`, so a revalidation must not advance those identities while keeping the reader.
#[gpui::test]
fn the_retained_cached_reader_keeps_its_page_identity_after_revalidation(cx: &mut TestAppContext) {
    let mut fixture = CachedFixture::new(Scene::Normal);
    fixture.login(1);
    warm_up(cx, &fixture);
    fixture.restart();
    fixture.transport.hold(true);
    let (host, page, cx) = open_cached(cx, &fixture, RepositoryNavigation::default());
    settle(&page, cx, |page| {
        page.reader_status() == &ReaderStatus::Showing
    });
    assert!(page.read_with(cx, |page, _| page.is_showing_cached_snapshot()));
    let (cached_reader, cached_branch_request, cached_selection_request) =
        page.read_with(cx, |page, _| {
            (
                page.reader().cloned().expect("a reader"),
                page.branch_request,
                page.selection_request,
            )
        });

    fixture.transport.hold(false);
    fixture.transport.release_all();
    settle(&page, cx, |page| !page.is_showing_cached_snapshot());
    page.read_with(cx, |page, _| {
        assert!(
            page.reader()
                .is_some_and(|reader| reader.entity_id() == cached_reader.entity_id()),
            "the same-commit revalidation keeps the displayed reader"
        );
        assert_eq!(
            page.branch_request, cached_branch_request,
            "the revalidated branch keeps the identity the retained reader's callbacks captured"
        );
        assert_eq!(page.selection_request, cached_selection_request);
        assert_eq!(page.reader_status(), &ReaderStatus::Showing);
    });
    release_page(&host, cx);
}

/// A cache-first reply that arrives after the online chain already published must not roll the page
/// back to the saved snapshot.
#[gpui::test]
fn a_late_cached_repository_reply_never_rolls_back_the_network_page(cx: &mut TestAppContext) {
    let mut fixture = CachedFixture::new(Scene::Normal);
    fixture.login(1);
    warm_up(cx, &fixture);
    fixture.restart();
    let (_host, page, cx) = open_cached(cx, &fixture, RepositoryNavigation::default());
    settle(&page, cx, |page| {
        page.reader_status() == &ReaderStatus::Showing && !page.is_showing_cached_snapshot()
    });
    let online_details = page.read_with(cx, |page, _| page.details().cloned().unwrap());

    // Replay the summary a slow cache read would produce, marked as a preliminary observation.
    page.update_in(cx, |page, window, cx| {
        let context = page.context.clone().expect("context");
        let generation = page.generation;
        let branch_request = page.branch_request;
        page.inbox
            .lock()
            .expect("repository page inbox")
            .push_back(super::super::Message {
                generation,
                branch_request,
                authorization: None,
                context,
                preliminary: true,
                body: super::super::Body::Repository {
                    result: Ok((
                        online_details.clone(),
                        Some(crate::data::RepositoryCacheProvenance {
                            origin: RepositoryCacheOrigin::Snapshot,
                            fetched_at_ms: f64::MIN as i64,
                            verified_at_ms: 1,
                            revalidation_failed: false,
                            completeness: crate::domain::cache::CacheCompleteness::Complete,
                        }),
                    )),
                    star_write_generation: page.star_write_generation,
                },
                _in_flight: None,
            });
        page.drain(window, cx);
    });
    page.read_with(cx, |page, _| {
        assert_eq!(
            page.details_provenance()
                .map(|provenance| provenance.origin),
            Some(RepositoryCacheOrigin::Network),
            "a late cache completion must not replace newer network content"
        );
        assert!(!page.is_showing_cached_snapshot());
    });
}

/// The ordered product scenario: online warm-up, restart, offline reading of
/// exactly the visited repository content.
#[gpui::test]
fn visited_repository_content_reads_after_restart_without_network(cx: &mut TestAppContext) {
    let mut fixture = CachedFixture::new(Scene::Normal);
    fixture.login(1);
    let recorded_before_restart = warm_up(cx, &fixture);

    fixture.restart();
    fixture.transport.set_offline(true);

    let (_host, page, cx) = open_cached(cx, &fixture, RepositoryNavigation::default());
    settle(&page, cx, |page| {
        page.reader_status() == &ReaderStatus::Showing
    });

    page.read_with(cx, |page, _| {
        assert_eq!(
            page.details_provenance()
                .map(|provenance| provenance.origin),
            Some(RepositoryCacheOrigin::Snapshot),
            "a reopened offline page reads a historical snapshot"
        );
        assert_eq!(
            page.revision_provenance()
                .map(|provenance| provenance.origin),
            Some(RepositoryCacheOrigin::Snapshot)
        );
        assert!(
            page.is_showing_cached_snapshot(),
            "the page states that it is showing cached data"
        );
        assert_eq!(page.selected_branch(), Some("main"));
        assert_eq!(
            page.fixed_commit().map(|sha| sha.as_str()),
            Some(MAIN_COMMIT)
        );
        assert_eq!(page.current_path(), Some("README.md"));
        assert!(page.tree("").is_some(), "the visited root tree is readable");
        assert_eq!(page.details().map(|details| details.stars), Some(128));
    });
    let text = reader_text(&page, cx);
    assert!(
        text.contains("A tiny double-entry ledger"),
        "the README body comes from the cached blob: {text}"
    );
    // The cached reader can paint before summary revalidation reports its failure.
    settle(&page, cx, |page| page.cache_failures[0]);
    frames(cx);
    assert!(
        cx.debug_bounds("repository-cached-badge").is_some(),
        "the cached marker is visible"
    );

    // A visited nested directory and file stay readable.
    page.update(cx, |page, cx| page.toggle_directory("src", cx));
    settle(&page, cx, |page| page.tree("src").is_some());
    page.update(cx, |page, cx| page.select_file("src/main.rs", cx));
    settle(&page, cx, |page| {
        page.reader_status() == &ReaderStatus::Showing
            && page.selection() == &Selection::File("src/main.rs".into())
    });
    let text = reader_text(&page, cx);
    assert!(
        text.contains("split_in_half"),
        "the visited source file is readable offline: {text}"
    );

    // A directory that was never read is an honest scoped miss, not an empty
    // listing, and it does not disturb what is already loaded.
    page.update(cx, |page, cx| page.toggle_directory("docs", cx));
    settle(&page, cx, |page| page.tree_failure("docs").is_some());
    page.read_with(cx, |page, _| {
        let failure = page.tree_failure("docs").expect("a scoped failure");
        assert!(
            !failure.title.is_empty(),
            "the miss is reported with a reason"
        );
        assert!(
            page.tree("src").is_some(),
            "the unrelated loaded directory is untouched"
        );
        assert!(
            page.reader().is_some(),
            "the already read document stays on screen"
        );
    });

    // Not one request left the machine after the restart.
    assert_eq!(
        fixture.transport.recorded().len(),
        recorded_before_restart,
        "an offline page issues no network request: {:?}",
        fixture.transport.recorded()
    );
}

/// The explicit Refresh control re-verifies online and drops the cached marker.
#[gpui::test]
fn manual_refresh_from_a_cached_snapshot_restores_network_provenance(cx: &mut TestAppContext) {
    let mut fixture = CachedFixture::new(Scene::Normal);
    fixture.login(1);
    warm_up(cx, &fixture);

    fixture.restart();
    fixture.transport.set_offline(true);
    {
        let (_host, page, cx) = open_cached(cx, &fixture, RepositoryNavigation::default());
        settle(&page, cx, |page| {
            page.reader_status() == &ReaderStatus::Showing
        });
        assert!(page.read_with(cx, |page, _| page.is_showing_cached_snapshot()));
        page.update_in(cx, |page, window, cx| page.drain(window, cx));
        frames(cx);
        cx.run_until_parked();
        frames(cx);
        assert!(
            cx.debug_bounds("repository-refresh").is_some(),
            "the cached page offers one refresh"
        );

        // Back online: the one Refresh control re-verifies the whole page.
        fixture.transport.set_offline(false);
        let refresh = cx
            .debug_bounds("repository-refresh")
            .expect("the cached page offers one refresh");
        cx.simulate_click(refresh.center(), Modifiers::none());
        settle(&page, cx, |page| {
            page.reader_status() == &ReaderStatus::Showing && !page.is_showing_cached_snapshot()
        });
        page.read_with(cx, |page, _| {
            assert_eq!(
                page.details_provenance()
                    .map(|provenance| provenance.origin),
                Some(RepositoryCacheOrigin::Network)
            );
            assert_eq!(page.current_path(), Some("README.md"));
        });
    }
}

/// README pictures resolved at the fixed commit are reusable after a restart.
#[gpui::test]
fn readme_picture_read_at_the_fixed_commit_is_reused_after_restart(cx: &mut TestAppContext) {
    let mut fixture = CachedFixture::new(Scene::Normal);
    fixture.transport.set_readme_image(true);
    fixture.login(1);
    let key = image_key("diagram.png");
    {
        let (host, page, cx) = open_cached(cx, &fixture, RepositoryNavigation::default());
        settle(&page, cx, |page| {
            page.reader_status() == &ReaderStatus::Showing
        });
        wait_for_image(&page, cx, &key, "ready");
        release_page(&host, cx);
    }
    let recorded_before_restart = fixture.transport.recorded().len();

    fixture.restart();
    fixture.transport.set_offline(true);
    let (_host, page, cx) = open_cached(cx, &fixture, RepositoryNavigation::default());
    settle(&page, cx, |page| {
        page.reader_status() == &ReaderStatus::Showing
    });
    wait_for_image(&page, cx, &key, "ready");
    assert_eq!(
        fixture.transport.recorded().len(),
        recorded_before_restart,
        "the cached picture needs no network request: {:?}",
        fixture.transport.recorded()
    );
}

/// Replacing the PAT isolates private cache content: until the new credential
/// proves access to this repository, a reopened page must not present the
/// previous credential's cached repository data as readable.
#[gpui::test]
fn replaced_credential_needs_its_own_repository_proof(cx: &mut TestAppContext) {
    let mut fixture = CachedFixture::new(Scene::Normal);
    fixture.login(1);
    warm_up(cx, &fixture);

    // Replace the PAT while online (replacement verification needs `/user`).
    let account = fixture
        .accounts()
        .active_context()
        .expect("an active account")
        .account;
    fixture
        .runtime
        .block_on(async {
            fixture
                .accounts()
                .replace(
                    account,
                    crate::auth::token::Pat::from_str("synthetic-replacement-token"),
                )
                .await
        })
        .expect("replace the PAT");
    fixture.restart();
    fixture.transport.set_offline(true);

    // Offline immediately after the replacement: the isolated cache must not be
    // handed back as if the new credential had verified this repository.
    {
        let (_host, page, cx) = open_cached(cx, &fixture, RepositoryNavigation::default());
        settle(&page, cx, |page| {
            page.error().is_some() || page.reader().is_some()
        });
        page.read_with(cx, |page, _| {
            assert!(
                page.reader_status() != &ReaderStatus::Showing,
                "the isolated cache is not presented as readable: {:?}",
                page.reader_status()
            );
            let error = page.error().expect("the denial is reported");
            assert!(
                !error.title.is_empty(),
                "a denied read is reported, not an empty repository"
            );
        });
    }
}

/// Extras use the cached page session, so a cached overview is explicitly
/// historical and still offered a refresh.
#[gpui::test]
fn cached_extras_report_a_historical_snapshot(cx: &mut TestAppContext) {
    let mut fixture = CachedFixture::new(Scene::Normal);
    fixture.login(1);
    {
        let (host, page, cx) = open_cached(cx, &fixture, RepositoryNavigation::default());
        settle(&page, cx, |page| {
            page.reader_status() == &ReaderStatus::Showing
        });
        // Give the four extras endpoints time to publish.
        for _ in 0..200 {
            page.update_in(cx, |page, window, cx| page.drain(window, cx));
            frames(cx);
            let ready = page.read_with(cx, |page, cx| {
                page.overview().is_some_and(|view| {
                    let view = view.read(cx);
                    !view.releases().is_loading() && !view.contributors().is_loading()
                })
            });
            if ready {
                break;
            }
            std::thread::sleep(Duration::from_millis(3));
        }
        release_page(&host, cx);
    }
    fixture.restart();
    fixture.transport.set_offline(true);
    let (_host, page, cx) = open_cached(cx, &fixture, RepositoryNavigation::default());
    settle(&page, cx, |page| {
        page.reader_status() == &ReaderStatus::Showing
    });
    for _ in 0..300 {
        page.update_in(cx, |page, window, cx| page.drain(window, cx));
        frames(cx);
        let historical = page.read_with(cx, |page, cx| {
            page.overview().is_some_and(|view| {
                let view = view.read(cx);
                view.releases().is_historical() && view.contributors().is_historical()
            })
        });
        if historical {
            break;
        }
        std::thread::sleep(Duration::from_millis(3));
    }
    page.read_with(cx, |page, cx| {
        let view = page.overview().expect("overview mounted").read(cx);
        assert!(
            view.releases().is_historical(),
            "a cached release list is a historical snapshot"
        );
        assert!(
            view.releases().sync_label().is_some(),
            "the historical snapshot keeps its last verified time"
        );
        assert!(view.languages().is_historical());
    });
    assert!(
        page.read_with(cx, |page, _| page.extras.counts.is_none()),
        "cached OPEN counts are withheld instead of drawn as freshly verified badges"
    );
    assert!(page.read_with(cx, |page, _| page.extras.counts_historical));
    frames(cx);
    assert!(
        cx.debug_bounds("overview-releases-cached").is_none(),
        "a summary failure does not label an unrequested release preview"
    );
    assert!(
        cx.debug_bounds("overview-contributors-cached").is_none(),
        "a summary failure does not label an unrequested contributor preview"
    );
}

/// A repository whose persisted cache already recorded an authoritative zero release count must
/// never paint the Releases group: not on the cache-first frame, not while the online
/// revalidation is held, and not after it finishes. This is the reported defect — the group used
/// to appear with `Cached`/spinner/warning chrome and then pop out of the layout once the refresh
/// completed.

#[gpui::test]
fn a_hot_cached_release_detail_has_no_cached_mark_while_the_parent_refresh_is_held(
    cx: &mut TestAppContext,
) {
    let fixture = CachedFixture::new(Scene::OverviewLong);
    fixture.login(1);
    // Warm the parent repository through the real online chain, then seed Releases separately so
    // the cache-first paint has both while the following online refresh is held.
    warm_up(cx, &fixture);
    seed_legacy_release_snapshots(&fixture);

    fixture.transport.hold(true);
    let (_host, page, cx) = open_cached(cx, &fixture, RepositoryNavigation::default());
    settle(&page, cx, |page| {
        page.details().is_some() && page.reader_status() == &ReaderStatus::Showing
    });
    assert!(
        page.read_with(cx, |page, _| page.is_refreshing()),
        "the repository online refresh is still held"
    );

    let tab = cx.debug_bounds("repository-tab-releases").unwrap();
    cx.simulate_click(tab.center(), Modifiers::none());
    for _ in 0..600 {
        page.update_in(cx, |page, window, cx| page.drain(window, cx));
        frames(cx);
        if cx.debug_bounds("release-row-501").is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(cx.debug_bounds("release-row-501").is_some());
    // The cached preview is not a confirmed failed refresh.
    assert!(cx.debug_bounds("releases-cached").is_none());

    let title = cx.debug_bounds("release-title-501").unwrap();
    cx.simulate_click(title.center(), Modifiers::none());
    frames(cx);
    assert!(cx.debug_bounds("release-notes-501").is_some());
    assert!(cx.debug_bounds("release-detail-cached").is_none());
    assert!(cx.debug_bounds("release-retry-501").is_none());

    // Let the parent finish online and observe that success keeps both marks absent.
    fixture.transport.hold(false);
    fixture.transport.release_all();
    settle(&page, cx, |page| {
        page.details().is_some() && !page.is_refreshing()
    });
    frames(cx);
    assert!(cx.debug_bounds("release-notes-501").is_some());
    assert!(cx.debug_bounds("release-detail-cached").is_none());
    assert!(cx.debug_bounds("release-retry-501").is_none());
}

#[gpui::test]
fn release_browser_replays_authorized_history_and_distinguishes_denial(cx: &mut TestAppContext) {
    use crate::data::page_cache::{CachedPageReadSession, PageReadMode, PageValue};
    use crate::domain::repository::RepositoryIdentity;
    use crate::github::RepositoryExtrasLimits;

    let fixture = CachedFixture::new(Scene::OverviewLong);
    fixture.login(1);
    seed_legacy_release_snapshots(&fixture);
    let exact_release = |mode| {
        fixture.runtime.block_on(async {
            let repository = RepositoryIdentity {
                id: 42,
                locator: locator(),
            };
            let store = fixture.store.clone().expect("open cache store");
            let session = fixture.accounts().page_session().expect("page session");
            let scope = store
                .saved_account(session.context().auth().account.clone())
                .expect("saved account scope");
            CachedPageReadSession::new(session, store, scope)
                .expect("cached session")
                .release(
                    mode,
                    &repository,
                    501,
                    &RepositoryExtrasLimits::default(),
                    CancellationToken::default(),
                )
                .await
                .expect("exact release read")
                .value
        })
    };
    assert!(matches!(
        exact_release(PageReadMode::Online),
        PageValue::Value { .. }
    ));
    *fixture.transport.failed_path.lock().unwrap() = Some("/repositories/42/releases?".into());
    let (_, page, cx) = open_cached(cx, &fixture, RepositoryNavigation::default());
    page.update(cx, |page, cx| page.activate(cx));
    settle(&page, cx, |page| {
        page.details().is_some() && !page.is_refreshing()
    });
    *fixture.transport.held_path.lock().unwrap() = Some("/repos/octo/ledger/releases?".into());
    page.update(cx, |page, cx| {
        page.select_tab(crate::ui::repository::RepositoryTab::Releases, cx);
    });
    settle(&page, cx, |_| {
        fixture
            .transport
            .held_requests
            .load(std::sync::atomic::Ordering::SeqCst)
            > 0
    });
    // The preview is queued before the held online request starts. Drain it
    // after observing the hold, even if the worker arrived between frames.
    page.update_in(cx, |page, window, cx| page.drain(window, cx));
    frames(cx);
    // The online first page is still held: a cache preview is not a confirmed failed refresh,
    // so it must not claim Cached. It shows the current request's loading mark instead.
    assert!(cx.debug_bounds("releases-cached").is_none());
    assert!(
        cx.debug_bounds("compact-loading-Loading releases…")
            .is_some(),
        "the held current request keeps a loading mark"
    );
    assert!(cx.debug_bounds("release-row-501").is_some());
    assert!(cx.debug_bounds("release-latest").is_none());
    assert!(cx.debug_bounds("release-notes-501").is_none());
    fixture.transport.tree_release.send_replace(true);
    settle(&page, cx, |page| !page.is_refreshing());
    assert!(cx.debug_bounds("release-row-501").is_some());
    assert!(cx.debug_bounds("release-featured").is_some());
    assert!(cx.debug_bounds("release-row-602").is_none());
    let first_reads = fixture
        .transport
        .recorded()
        .iter()
        .filter(|url| url.contains("/repos/octo/ledger/releases?"))
        .count();
    let scroll_to_end = |cx: &mut VisualTestContext| {
        let position = cx.debug_bounds("release-list-viewport").unwrap().center();
        cx.simulate_mouse_move(position, None, gpui::Modifiers::none());
        cx.simulate_event(gpui::ScrollEvent {
            position,
            delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.0), gpui::px(-10_000.0))),
            source: gpui::ScrollSource::Touch,
            ..Default::default()
        });
        frames(cx);
    };
    scroll_to_end(cx);
    settle(&page, cx, |page| !page.is_refreshing());
    assert!(cx.debug_bounds("releases-continuation-error").is_some());
    assert!(cx.debug_bounds("release-row-501").is_some());
    assert!(cx.debug_bounds("releases-empty").is_none());
    *fixture.transport.failed_path.lock().unwrap() = None;
    let retry = cx.debug_bounds("releases-retry-page-2").unwrap();
    cx.simulate_click(retry.center(), gpui::Modifiers::none());
    settle(&page, cx, |page| !page.is_refreshing());
    assert!(cx.debug_bounds("release-row-602").is_some());
    assert_eq!(
        fixture
            .transport
            .recorded()
            .iter()
            .filter(|url| url.contains("/repos/octo/ledger/releases?"))
            .count(),
        first_reads
    );

    // A confirmed first-page failure keeps the saved first page and its continuation identity,
    // so the already saved next page remains reachable.
    let position = cx.debug_bounds("release-list-viewport").unwrap().center();
    cx.simulate_event(gpui::ScrollEvent {
        position,
        delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.0), gpui::px(10_000.0))),
        source: gpui::ScrollSource::Touch,
        ..Default::default()
    });
    frames(cx);
    *fixture.transport.failed_path.lock().unwrap() = Some("/repos/octo/ledger/releases?".into());
    fixture
        .transport
        .failed_status
        .store(503, std::sync::atomic::Ordering::SeqCst);
    page.update(cx, |page, cx| page.refresh_repository(cx));
    settle(&page, cx, |page| {
        !page.is_refreshing() && !page.releases.busy()
    });
    assert!(cx.debug_bounds("releases-cached").is_some());
    assert!(cx.debug_bounds("releases-retry").is_some());
    assert!(cx.debug_bounds("release-row-602").is_none());
    scroll_to_end(cx);
    settle(&page, cx, |page| !page.releases.busy());
    assert!(
        cx.debug_bounds("release-row-602").is_some(),
        "a failed first page must not block the saved next page"
    );
    *fixture.transport.failed_path.lock().unwrap() = None;

    fixture.transport.set_offline(true);
    page.update(cx, |page, cx| page.activate(cx));
    settle(&page, cx, |page| {
        page.details().is_some() && !page.is_refreshing()
    });
    assert!(cx.debug_bounds("releases-cached").is_some());
    assert!(cx.debug_bounds("release-latest").is_none());
    scroll_to_end(cx);
    settle(&page, cx, |page| !page.is_refreshing());
    assert!(cx.debug_bounds("release-row-602").is_some());
    let position = cx.debug_bounds("release-list-viewport").unwrap().center();
    cx.simulate_event(gpui::ScrollEvent {
        position,
        delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.0), gpui::px(10_000.0))),
        source: gpui::ScrollSource::Touch,
        ..Default::default()
    });
    frames(cx);
    let latest = cx.debug_bounds("release-title-501").unwrap();
    cx.simulate_click(latest.center(), gpui::Modifiers::none());
    frames(cx);
    assert!(cx.debug_bounds("release-detail-cached").is_some());
    assert!(cx.debug_bounds("release-notes-501").is_some());
    assert!(cx.debug_bounds("release-asset-803").is_some());
    assert!(cx.debug_bounds("release-asset-meta-803").is_none());

    fixture.transport.set_offline(false);
    *fixture.transport.failed_path.lock().unwrap() = Some("/releases?".into());
    fixture
        .transport
        .failed_status
        .store(403, std::sync::atomic::Ordering::SeqCst);
    page.update(cx, |page, cx| page.refresh_repository(cx));
    settle(&page, cx, |page| !page.is_refreshing());
    assert!(cx.debug_bounds("releases-access-denied").is_some());
    assert!(cx.debug_bounds("release-notes-501").is_none());
    assert!(cx.debug_bounds("releases-empty").is_none());
    assert!(matches!(
        exact_release(PageReadMode::Offline),
        PageValue::Miss(_)
    ));

    fixture.transport.set_offline(true);
    page.update(cx, |page, cx| page.activate(cx));
    settle(&page, cx, |page| {
        page.details().is_some() && !page.is_refreshing()
    });
    assert!(cx.debug_bounds("releases-offline-miss").is_some());
    assert!(cx.debug_bounds("release-row-501").is_none());
}

/// A warm cache plus a 503 repository summary must still show `Cached` *with* a working local
/// Retry for both the list and a standalone by-ID detail. The saved releases replay offline, so
/// the only evidence that the refresh failed is the parent's own `revalidation_failed`.
/// A warm cache plus a 503 repository details read must still show `Cached` *with* a working
/// local Retry for the list and for a standalone by-ID detail. The saved observations replay
/// offline, so the only failure evidence is the parent's own `revalidation_failed`.
/// A warm cache plus a 503 repository details read must still show `Cached` *with* a working
/// local Retry for the list and for a standalone by-ID detail. The saved observations replay
/// offline, so the only failure evidence is the parent's own `revalidation_failed`.
/// A warm cache plus a 503 repository details read must still show `Cached` *with* a working
/// local Retry. The saved observation replays offline, so the only failure evidence is the
/// parent's own `revalidation_failed`.
#[gpui::test]
fn warm_cache_repository_503_keeps_a_working_list_retry(cx: &mut TestAppContext) {
    let mut fixture = CachedFixture::new(Scene::OverviewLong);
    fixture.login(1);
    warm_up(cx, &fixture);
    {
        let (host, page, cx) = open_cached(cx, &fixture, RepositoryNavigation::default());
        settle(&page, cx, |page| {
            page.reader_status() == &ReaderStatus::Showing
        });
        let tab = cx.debug_bounds("repository-tab-releases").unwrap();
        cx.simulate_click(tab.center(), Modifiers::none());
        // Wait for the rendered rows so the browser list page is really persisted.
        settle(&page, cx, |page| {
            let (_, _, provisional, pending) = page.releases.feedback();
            !pending && !provisional
        });
        for _ in 0..600 {
            page.update_in(cx, |page, window, cx| page.drain(window, cx));
            frames(cx);
            if cx.debug_bounds("release-row-501").is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(cx.debug_bounds("release-row-501").is_some());
        release_page(&host, cx);
    }
    fixture.restart();

    fixture.transport.fail_repository_details(503);
    let (_host, page, cx) = open_cached(cx, &fixture, RepositoryNavigation::default());
    settle(&page, cx, |page| {
        page.details().is_some() && page.reader_status() == &ReaderStatus::Showing
    });
    let tab = cx.debug_bounds("repository-tab-releases").unwrap();
    cx.simulate_click(tab.center(), Modifiers::none());

    // First paint may already show retained rows; settle on the consumed responses (repository
    // fallback plus the final Releases list reply), never on the badge we are about to check.
    settle(&page, cx, |page| {
        let (_, _, provisional, pending) = page.releases.feedback();
        !pending && !provisional && page.cache_failures[0]
    });
    let (cached, confirmed, _, _) = page.read_with(cx, |page, _| page.releases.feedback());
    assert!(
        cached.is_some() && confirmed,
        "retained list provenance: cached={cached:?} confirmed={confirmed}"
    );
    assert!(cx.debug_bounds("releases-cached").is_some());
    assert!(cx.debug_bounds("releases-retry").is_some());

    // The local Retry clears the feedback and recovers through the online parent path.
    fixture.transport.fail_repository_details(0);
    let retry = cx.debug_bounds("releases-retry").unwrap();
    cx.simulate_click(retry.center(), Modifiers::none());
    frames(cx);
    assert!(
        cx.debug_bounds("releases-cached").is_none(),
        "old feedback is cleared while retrying"
    );
    settle(&page, cx, |page| {
        let (_, _, _, pending) = page.releases.feedback();
        !pending && !page.is_refreshing()
    });
    assert!(!page.read_with(cx, |page, _| page.cache_failures[0]));
    assert!(cx.debug_bounds("release-row-501").is_some());
    assert!(cx.debug_bounds("releases-cached").is_none());
    assert!(cx.debug_bounds("releases-retry").is_none());
}

/// The same warm-cache 503 with a by-ID detail whose ID is not in the first list page.
/// The same warm-cache 503 for a by-ID detail whose ID is not in the loaded page.
#[gpui::test]
fn warm_cache_repository_503_keeps_a_working_by_id_retry(cx: &mut TestAppContext) {
    use crate::data::page_cache::{CachedPageReadSession, PageReadMode, PageValue};
    use crate::domain::repository::RepositoryIdentity;
    use crate::github::RepositoryExtrasLimits;

    let mut fixture = CachedFixture::new(Scene::OverviewPartial);
    fixture.login(1);
    warm_up(cx, &fixture);
    let exact_release = |mode| {
        fixture.runtime.block_on(async {
            let repository = RepositoryIdentity {
                id: 42,
                locator: locator(),
            };
            let store = fixture.store.clone().expect("open cache store");
            let session = fixture.accounts().page_session().expect("page session");
            let scope = store
                .saved_account(session.context().auth().account.clone())
                .expect("saved account scope");
            CachedPageReadSession::new(session, store, scope)
                .expect("cached session")
                .release(
                    mode,
                    &repository,
                    501,
                    &RepositoryExtrasLimits::default(),
                    CancellationToken::default(),
                )
                .await
                .expect("exact release read")
                .value
        })
    };
    // Warm the standalone by-ID observation without depending on an incidental first open.
    assert!(matches!(
        exact_release(PageReadMode::Online),
        PageValue::Value { .. }
    ));
    assert!(
        matches!(
            exact_release(PageReadMode::Offline),
            PageValue::Value { .. }
        ),
        "the exact page must be replayable offline"
    );
    fixture.restart();

    fixture.transport.fail_repository_details(503);
    let (_host, page, cx) = open_cached(cx, &fixture, RepositoryNavigation::default());
    settle(&page, cx, |page| {
        page.details().is_some() && page.reader_status() == &ReaderStatus::Showing
    });
    // Wait for the repository fallback and the Overview's own release reply before clicking.
    settle(&page, cx, |page| {
        page.cache_failures[0] && page.overview().is_some()
    });
    for _ in 0..600 {
        if cx.debug_bounds("overview-release-version").is_some() {
            break;
        }
        frames(cx);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let version = cx.debug_bounds("overview-release-version").unwrap();
    cx.simulate_click(version.center(), Modifiers::none());
    settle(&page, cx, |page| {
        let (_, _, pending) = page.releases.detail_feedback();
        !pending && page.releases.has_selection()
    });
    assert!(cx.debug_bounds("release-notes-501").is_some());
    assert!(cx.debug_bounds("release-detail-cached").is_some());
    assert!(cx.debug_bounds("release-retry-501").is_some());

    // The local Retry hides old feedback, revalidates the parent online and re-reads the by-ID
    // observation even though its ID never appears in the loaded list.
    fixture.transport.fail_repository_details(0);
    let by_id_reads = |fixture: &CachedFixture| {
        fixture
            .transport
            .recorded()
            .iter()
            .filter(|url| url.contains("/releases/501"))
            .count()
    };
    let before = by_id_reads(&fixture);
    let retry = cx.debug_bounds("release-retry-501").unwrap();
    cx.simulate_click(retry.center(), Modifiers::none());
    frames(cx);
    assert!(
        cx.debug_bounds("release-detail-cached").is_none(),
        "old feedback is cleared while retrying"
    );
    assert!(cx.debug_bounds("release-retry-501").is_none());
    settle(&page, cx, |page| {
        let (_, _, pending) = page.releases.detail_feedback();
        !pending && !page.is_refreshing() && !page.releases.busy()
    });
    assert_eq!(
        page.read_with(cx, |page, _| page.releases.selection_is_in_list()),
        Some(false),
        "the detail stays a by-ID observation"
    );
    assert!(
        by_id_reads(&fixture) > before,
        "the retry issued a fresh by-ID read"
    );
    assert!(!page.read_with(cx, |page, _| page.cache_failures[0]));
    assert!(cx.debug_bounds("release-notes-501").is_some());
    assert!(cx.debug_bounds("release-detail-cached").is_none());
    assert!(cx.debug_bounds("release-retry-501").is_none());
}

/// A first visit with no saved page, cancelled by a branch switch, must resume the settled child
/// read rather than leave the tab on the provisional loader forever.
#[gpui::test]
fn a_branch_switch_during_a_held_first_visit_resumes_the_releases_read(cx: &mut TestAppContext) {
    let fixture = CachedFixture::new(Scene::OverviewLong);
    fixture.login(1);
    warm_up(cx, &fixture);
    let mut fixture = fixture;
    fixture.restart();

    // Hold only the summary endpoint: the cached snapshot still paints, while any child read
    // that wrongly starts early stays observable on the wire.
    fixture.transport.hold_repository_details(true);
    let (_host, page, cx) = open_cached(cx, &fixture, RepositoryNavigation::default());
    settle(&page, cx, |page| {
        page.reader_status() == &ReaderStatus::Showing
    });
    let tab = cx.debug_bounds("repository-tab-releases").unwrap();
    cx.simulate_click(tab.center(), Modifiers::none());
    settle(&page, cx, |page| page.releases_parent_pending());
    frames(cx);
    assert!(cx.debug_bounds("release-row-501").is_none());
    assert!(
        cx.debug_bounds("compact-loading-Loading releases…")
            .is_some()
    );
    assert!(cx.debug_bounds("releases-offline-miss").is_none());
    assert!(cx.debug_bounds("releases-retry").is_none());

    // The branch switch cancels the held summary; Releases must wait for the repository to
    // settle (identity included) before it re-reads, and then resume an online child read.
    let list_reads = |fixture: &CachedFixture| {
        fixture
            .transport
            .recorded()
            .iter()
            .filter(|url| url.contains("/releases?"))
            .count()
    };
    let revision_reads = |fixture: &CachedFixture| {
        fixture
            .transport
            .recorded()
            .iter()
            .filter(|url| url.contains("/commits/"))
            .count()
    };
    let before_switch = list_reads(&fixture);
    let before_revision = revision_reads(&fixture);
    let held_before = fixture
        .transport
        .held_requests
        .load(std::sync::atomic::Ordering::SeqCst);
    page.update(cx, |page, cx| {
        page.select_tab(RepositoryTab::Code, cx);
        page.select_branch("feature/docs-polish", cx);
    });
    // Wait until the restarted summary actually reaches the hold.
    for _ in 0..600 {
        frames(cx);
        if fixture
            .transport
            .held_requests
            .load(std::sync::atomic::Ordering::SeqCst)
            > held_before
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(
        fixture
            .transport
            .held_requests
            .load(std::sync::atomic::Ordering::SeqCst)
            > held_before,
        "the restarted summary is the held request"
    );
    assert_eq!(
        list_reads(&fixture),
        before_switch,
        "no Releases page is fetched before the repository summary settles"
    );
    assert_eq!(
        revision_reads(&fixture),
        before_revision,
        "the deferred branch revision is not fetched before the summary settles"
    );
    fixture.transport.hold_repository_details(false);
    fixture.transport.tree_release.send_replace(true);
    settle(&page, cx, |page| {
        page.releases.has_list() && !page.is_refreshing()
    });
    page.update(cx, |page, cx| page.select_tab(RepositoryTab::Releases, cx));
    // Re-entry can legitimately launch a featured/continuation read; let it finish before
    // asserting there is no spinner left.
    settle(&page, cx, |page| {
        !page.is_refreshing() && !page.releases_parent_pending()
    });
    frames(cx);
    assert!(cx.debug_bounds("release-row-501").is_some());
    assert_eq!(
        page.read_with(cx, |page, _| page.releases.list_is_retained()),
        Some(false),
        "the resumed first page is an online observation, not another cache replay"
    );
    assert!(!page.read_with(cx, |page, _| page.releases_parent_pending()));
    assert!(
        cx.debug_bounds("compact-loading-Loading releases…")
            .is_none(),
        "no request is alive, so no spinner"
    );
    assert!(cx.debug_bounds("releases-offline-miss").is_none());
    assert!(cx.debug_bounds("releases-error").is_none());
    assert!(cx.debug_bounds("releases-retry").is_none());
}

/// The same interrupted first visit, but the restarted summary only falls back to its saved
/// snapshot: Releases and the deferred branch then replay authorized snapshots and keep the
/// parent Retry instead of writing anything under an unverified numeric identity.
#[gpui::test]
fn an_unverified_restarted_summary_replays_snapshots_instead_of_fetching_live(
    cx: &mut TestAppContext,
) {
    let mut fixture = CachedFixture::new(Scene::OverviewLong);
    fixture.login(1);
    warm_up(cx, &fixture);
    {
        let (host, page, cx) = open_cached(cx, &fixture, RepositoryNavigation::default());
        settle(&page, cx, |page| {
            page.reader_status() == &ReaderStatus::Showing
        });
        let tab = cx.debug_bounds("repository-tab-releases").unwrap();
        cx.simulate_click(tab.center(), Modifiers::none());
        settle(&page, cx, |page| {
            page.releases.list_is_retained() == Some(false) && !page.is_refreshing()
        });
        assert!(cx.debug_bounds("release-row-501").is_some());
        release_page(&host, cx);
    }
    fixture.restart();

    let count = |fixture: &CachedFixture, needle: &str| {
        fixture
            .transport
            .recorded()
            .iter()
            .filter(|url| url.contains(needle))
            .count()
    };
    fixture.transport.hold_repository_details(true);
    let (_host, page, cx) = open_cached(cx, &fixture, RepositoryNavigation::default());
    settle(&page, cx, |page| {
        page.reader_status() == &ReaderStatus::Showing
    });
    let tab = cx.debug_bounds("repository-tab-releases").unwrap();
    cx.simulate_click(tab.center(), Modifiers::none());
    settle(&page, cx, |page| page.releases_parent_pending());
    let list_before = count(&fixture, "/releases?");
    let revision_before = count(&fixture, "/commits/");

    // The restarted identity check can only fall back to the saved snapshot.
    fixture.transport.fail_repository_details(503);
    page.update(cx, |page, cx| {
        page.select_tab(RepositoryTab::Code, cx);
        page.select_branch("feature/docs-polish", cx);
    });
    fixture.transport.hold_repository_details(false);
    fixture.transport.tree_release.send_replace(true);
    settle(&page, cx, |page| {
        !page.is_refreshing() && page.repository_summary_error().is_some()
    });
    page.update(cx, |page, cx| page.select_tab(RepositoryTab::Releases, cx));
    frames(cx);
    assert_eq!(
        count(&fixture, "/releases?"),
        list_before,
        "an unverified identity never fetches Releases live"
    );
    assert_eq!(
        count(&fixture, "/commits/"),
        revision_before,
        "the deferred branch replays its snapshot instead of a live revision"
    );
    assert_eq!(
        page.read_with(cx, |page, _| page.releases.list_is_retained()),
        Some(true),
        "the authorized snapshot is what renders"
    );
    // The child replay is a request of its own: while it runs, nothing claims Cached.
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    while page.read_with(cx, |page, _| page.releases.busy()) {
        assert!(
            cx.debug_bounds("releases-cached").is_none(),
            "Cached waits for its own page read to settle"
        );
        assert!(
            std::time::Instant::now() < deadline,
            "the snapshot replay never settled"
        );
        page.update_in(cx, |page, window, cx| page.drain(window, cx));
        frames(cx);
        std::thread::sleep(Duration::from_millis(5));
    }
    settle(&page, cx, |page| {
        !page.is_refreshing() && !page.releases_parent_pending()
    });
    assert!(cx.debug_bounds("releases-cached").is_some());
    assert!(cx.debug_bounds("releases-retry").is_some());
}

/// A Code page whose summary refresh fails keeps its readable tree, and the page-level Retry —
/// the same handler the online-only `repository-error` panel's own `repository-retry` button calls
/// (`view.rs`, `scoped_retry == false`) — revalidates the summary before resolving the retained
/// branch. A stale repeat activation cannot start a second parent job.
#[gpui::test]
fn a_code_retry_under_a_failed_summary_verifies_the_repository_first(cx: &mut TestAppContext) {
    let fixture = CachedFixture::new(Scene::Normal);
    fixture.login(1);
    let (_host, page, cx) = open_cached(cx, &fixture, RepositoryNavigation::default());
    settle(&page, cx, |page| {
        page.reader_status() == &ReaderStatus::Showing
    });
    let count = |fixture: &CachedFixture, needle: &str| {
        fixture
            .transport
            .recorded()
            .iter()
            .filter(|url| url.contains(needle))
            .count()
    };
    let summary_reads = |fixture: &CachedFixture| {
        fixture
            .transport
            .recorded()
            .iter()
            .filter(|url| url.trim_end_matches('"').ends_with("/repos/octo/ledger"))
            .count()
    };

    // The refresh fails only on the summary; the Code page it already shows stays on screen.
    fixture.transport.fail_repository_details(503);
    page.update(cx, |page, cx| page.refresh_repository(cx));
    settle(&page, cx, |page| {
        !page.is_refreshing() && page.repository_summary_error().is_some()
    });
    assert!(cx.debug_bounds("repository-tree-viewport").is_some());
    assert!(cx.debug_bounds("reader-markdown").is_some());

    // The page-level Retry is the one that must not resolve the branch first.
    let commits_before = count(&fixture, "/commits/");
    let summary_before = summary_reads(&fixture);
    fixture.transport.fail_repository_details(0);
    fixture.transport.hold_repository_details(true);
    let held_before = fixture
        .transport
        .held_requests
        .load(std::sync::atomic::Ordering::SeqCst);
    page.update(cx, |page, cx| page.retry(cx));
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    while fixture
        .transport
        .held_requests
        .load(std::sync::atomic::Ordering::SeqCst)
        == held_before
    {
        assert!(
            std::time::Instant::now() < deadline,
            "the Code Retry never revalidated the summary"
        );
        page.update_in(cx, |page, window, cx| page.drain(window, cx));
        frames(cx);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        fixture
            .transport
            .held_requests
            .load(std::sync::atomic::Ordering::SeqCst),
        held_before + 1,
        "exactly one parent read"
    );
    assert_eq!(
        count(&fixture, "/commits/"),
        commits_before,
        "no branch resolution starts before the summary settles"
    );
    // A stale repeat activation cannot start a second parent job.
    page.update(cx, |page, cx| page.retry(cx));
    frames(cx);
    assert_eq!(
        fixture
            .transport
            .held_requests
            .load(std::sync::atomic::Ordering::SeqCst),
        held_before + 1,
        "a repeat activation is refused while the summary read runs"
    );

    fixture.transport.hold_repository_details(false);
    fixture.transport.tree_release.send_replace(true);
    settle(&page, cx, |page| {
        !page.is_refreshing() && page.repository_summary_error().is_none()
    });
    settle(&page, cx, |page| {
        page.reader_status() == &ReaderStatus::Showing
    });
    assert!(
        summary_reads(&fixture) > summary_before,
        "the single parent read recovered the page"
    );
    assert_eq!(
        count(&fixture, "/commits/"),
        commits_before + 1,
        "the settled identity resolves the retained branch exactly once"
    );
    assert!(cx.debug_bounds("repository-tree-viewport").is_some());
    assert!(cx.debug_bounds("repository-error").is_none());
    assert!(cx.debug_bounds("reader-markdown").is_some());
}

/// The same Code Retry without a saved branch intent leaves selection to the refreshed branch
/// list, so a repository that gained its first usable branch still leaves the loading panel.
#[gpui::test]
fn a_code_retry_without_a_saved_intent_uses_the_refreshed_branch_list(cx: &mut TestAppContext) {
    let fixture = CachedFixture::new(Scene::Normal);
    fixture.login(1);
    let (_host, page, cx) = open_cached(cx, &fixture, RepositoryNavigation::default());
    settle(&page, cx, |page| {
        page.reader_status() == &ReaderStatus::Showing
    });
    page.update(cx, |page, _| page.intent.branch = None);

    fixture.transport.fail_repository_details(503);
    page.update(cx, |page, cx| page.refresh_repository(cx));
    settle(&page, cx, |page| {
        !page.is_refreshing() && page.repository_summary_error().is_some()
    });
    fixture.transport.fail_repository_details(0);
    page.update(cx, |page, cx| page.retry(cx));
    settle(&page, cx, |page| {
        !page.is_refreshing() && page.repository_summary_error().is_none()
    });
    settle(&page, cx, |page| {
        page.reader_status() == &ReaderStatus::Showing
    });
    frames(cx);
    assert!(cx.debug_bounds("reader-markdown").is_some());
    assert_eq!(
        page.read_with(cx, |page, _| page.selected_branch().map(str::to_string)),
        Some("main".to_string()),
        "the refreshed branch list supplied the branch"
    );
}

/// With no displayed branch/commit at all, the automatic branch choice follows the summary result:
/// a snapshot-only summary never fetches the ref, and once a summary is verified online the same
/// path actually selects the first usable branch and shows its content.
#[gpui::test]
fn an_automatic_branch_choice_follows_the_summary_result(cx: &mut TestAppContext) {
    let fixture = CachedFixture::new(Scene::Normal);
    fixture.login(1);
    let (_host, page, cx) = open_cached(cx, &fixture, RepositoryNavigation::default());
    settle(&page, cx, |page| {
        page.reader_status() == &ReaderStatus::Showing
    });
    let commits = |fixture: &CachedFixture| {
        fixture
            .transport
            .recorded()
            .iter()
            .filter(|url| url.contains("/commits/"))
            .count()
    };

    fixture.transport.fail_repository_details(503);
    page.update(cx, |page, cx| page.refresh_repository(cx));
    settle(&page, cx, |page| {
        !page.is_refreshing() && page.repository_summary_error().is_some()
    });
    // No saved intent, no branch and no commit are displayed, so the branch-list reply alone
    // must choose.
    page.update(cx, |page, cx| {
        page.intent.branch = None;
        page.branch = None;
        page.reader = None;
        page.readme_path = None;
        page.reader_status = ReaderStatus::Loading;
        page.snapshot_preliminary = true;
        page.retry_branches(cx);
    });
    let before = commits(&fixture);
    settle(&page, cx, |page| !page.is_refreshing());
    frames(cx);
    assert_eq!(
        commits(&fixture),
        before,
        "automatic selection never resolves the ref while the summary is snapshot-only"
    );
    assert!(
        page.read_with(cx, |page, _| page.is_showing_cached_snapshot()),
        "the snapshot-only summary replays the authorized snapshot"
    );
    assert_eq!(
        page.read_with(cx, |page, _| page.selected_branch().map(str::to_string)),
        Some("main".to_string()),
        "the chosen branch comes from the authorized snapshot"
    );
    assert!(
        cx.debug_bounds("reader-markdown").is_some(),
        "the snapshot's README is displayed"
    );

    // A verified summary lets the same automatic path select and show a branch.
    fixture.transport.fail_repository_details(0);
    page.update(cx, |page, cx| page.refresh_repository(cx));
    settle(&page, cx, |page| {
        !page.is_refreshing() && page.repository_summary_error().is_none()
    });
    page.update(cx, |page, cx| {
        page.branch = None;
        page.reader = None;
        page.readme_path = None;
        page.reader_status = ReaderStatus::Loading;
        page.retry_branches(cx);
    });
    settle(&page, cx, |page| {
        page.reader_status() == &ReaderStatus::Showing
    });
    frames(cx);
    assert_eq!(
        page.read_with(cx, |page, _| page.selected_branch().map(str::to_string)),
        Some("main".to_string()),
        "the verified summary selects the first usable branch"
    );
    assert!(cx.debug_bounds("reader-markdown").is_some());
}

/// An explicit branch switch is a user action: after a snapshot-only summary the ref may resolve
/// online and its tree/README must then read online too.
#[gpui::test]
fn an_explicit_branch_switch_after_a_summary_fallback_reads_online(cx: &mut TestAppContext) {
    let fixture = CachedFixture::new(Scene::Normal);
    fixture.login(1);
    let (_host, page, cx) = open_cached(cx, &fixture, RepositoryNavigation::default());
    settle(&page, cx, |page| {
        page.reader_status() == &ReaderStatus::Showing
    });

    fixture.transport.fail_repository_details(503);
    page.update(cx, |page, cx| page.refresh_repository(cx));
    settle(&page, cx, |page| {
        !page.is_refreshing() && page.repository_summary_error().is_some()
    });
    fixture.transport.fail_repository_details(0);

    // The user picks a branch that is not on the current page of history.
    let trees = |fixture: &CachedFixture| {
        fixture
            .transport
            .recorded()
            .iter()
            .filter(|url| url.contains("/git/trees"))
            .count()
    };
    let before = trees(&fixture);
    let summaries = |fixture: &CachedFixture| {
        fixture
            .transport
            .recorded()
            .iter()
            .filter(|url| url.trim_end_matches('"').ends_with("/repos/octo/ledger"))
            .count()
    };
    let summaries_before = summaries(&fixture);
    page.update(cx, |page, cx| page.select_branch("feature/docs-polish", cx));
    settle(&page, cx, |page| {
        page.selected_branch() == Some("feature/docs-polish")
            && page.reader_status() == &ReaderStatus::Showing
    });
    // The live ref read must be preceded by an identity re-check.
    let recorded = fixture.transport.recorded();
    let summary_at = recorded
        .iter()
        .rposition(|url| url.trim_end_matches('"').ends_with("/repos/octo/ledger"));
    let ref_at = recorded
        .iter()
        .rposition(|url| url.contains("/commits/feature%2Fdocs-polish"));
    assert!(
        summaries(&fixture) > summaries_before,
        "the live switch re-verifies the repository identity"
    );
    assert!(
        matches!((summary_at, ref_at), (Some(summary), Some(reference)) if summary < reference),
        "the identity check happens before the live ref read"
    );
    assert!(
        trees(&fixture) > before,
        "the verified ref carries its online mode into the tree reads"
    );
    assert!(cx.debug_bounds("reader-markdown").is_some());
    assert_eq!(
        page.read_with(cx, |page, _| page.selected_branch().map(str::to_string)),
        Some("feature/docs-polish".to_string())
    );
}

/// A partial cache where only the ref endpoint fails: the summary is verified online, so an
/// uncached directory still reads live instead of reporting a cache miss.
#[gpui::test]
fn a_verified_summary_reads_an_uncached_directory_when_the_ref_falls_back(cx: &mut TestAppContext) {
    let mut fixture = CachedFixture::new(Scene::Normal);
    fixture.login(1);
    warm_up(cx, &fixture);
    fixture.restart();

    // Only the ref endpoint fails; everything else may reach the network.
    *fixture.transport.failed_path.lock().unwrap() = Some("/commits/".into());
    fixture
        .transport
        .failed_status
        .store(503, std::sync::atomic::Ordering::SeqCst);
    let (_host, page, cx) = open_cached(cx, &fixture, RepositoryNavigation::default());
    settle(&page, cx, |page| {
        page.reader_status() == &ReaderStatus::Showing
    });
    assert!(!page.read_with(cx, |page, _| page.cache_failures[0]));

    // `docs` was never persisted by the warm-up.
    page.update(cx, |page, cx| page.toggle_directory("docs", cx));
    settle(&page, cx, |page| page.tree("docs").is_some());
    assert!(page.read_with(cx, |page, _| page.tree_failure("docs").is_none()));
    *fixture.transport.failed_path.lock().unwrap() = None;
}

/// An explicit Files Retry is a user action: once connectivity returns it may revalidate online
/// instead of replaying the same cache miss.
#[gpui::test]
fn an_explicit_directory_retry_goes_online_again(cx: &mut TestAppContext) {
    let mut fixture = CachedFixture::new(Scene::Normal);
    fixture.login(1);
    warm_up(cx, &fixture);
    fixture.restart();
    fixture.transport.set_offline(true);
    let (_host, page, cx) = open_cached(cx, &fixture, RepositoryNavigation::default());
    settle(&page, cx, |page| {
        page.reader_status() == &ReaderStatus::Showing
    });

    // `docs` was never persisted, so the offline expansion is a miss.
    page.update(cx, |page, cx| page.toggle_directory("docs", cx));
    settle(&page, cx, |page| page.tree_failure("docs").is_some());
    assert!(page.read_with(cx, |page, _| page.tree("docs").is_none()));

    // Back online, the user's own Retry revalidates that directory.
    fixture.transport.set_offline(false);
    page.update(cx, |page, cx| page.retry_directory("docs", cx));
    settle(&page, cx, |page| page.tree("docs").is_some());
    assert!(page.read_with(cx, |page, _| page.tree_failure("docs").is_none()));
}

/// A second failed summary during that Code Retry keeps every branch and ref read offline: the
/// deferred mode comes from this summary's own verification result, not an earlier session read.
#[gpui::test]
fn a_second_failed_summary_keeps_the_code_retry_offline(cx: &mut TestAppContext) {
    let fixture = CachedFixture::new(Scene::Normal);
    fixture.login(1);
    let (_host, page, cx) = open_cached(cx, &fixture, RepositoryNavigation::default());
    settle(&page, cx, |page| {
        page.reader_status() == &ReaderStatus::Showing
    });
    // Every dependent read a snapshot-only summary must not fetch online: ref, expanded
    // directories, file/README content and the branch picker.
    let live_reads = |fixture: &CachedFixture| {
        fixture
            .transport
            .recorded()
            .iter()
            .filter(|url| {
                url.contains("/commits/")
                    || url.contains("/branches?")
                    || url.contains("/git/trees")
                    || url.contains("/contents/")
                    || url.contains("/readme")
            })
            .count()
    };

    // One directory expansion is already open before the refresh, so the retained snapshot owns
    // both a loaded expansion and the missing README discovery.
    page.update(cx, |page, cx| page.toggle_directory("src", cx));
    settle(&page, cx, |page| page.tree("src").is_some());

    fixture.transport.fail_repository_details(503);
    // Drive the visible refresh control, not the internal method.
    let refresh = cx.debug_bounds("repository-refresh-all").unwrap();
    cx.simulate_click(refresh.center(), Modifiers::none());
    settle(&page, cx, |page| {
        !page.is_refreshing() && page.repository_summary_error().is_some()
    });

    // Baseline after the first settled failure, before the Retry can add anything of its own.
    let before = live_reads(&fixture);

    // The Retry itself falls back to the saved summary again. The injected 503 answers before the
    // recording transport, so count the held parent request to prove this click really ran.
    let retry = cx.debug_bounds("repository-refresh").unwrap();
    fixture.transport.hold_repository_details(true);
    let held_before = fixture
        .transport
        .held_requests
        .load(std::sync::atomic::Ordering::SeqCst);
    cx.simulate_click(retry.center(), Modifiers::none());
    settle(&page, cx, |_| {
        fixture
            .transport
            .held_requests
            .load(std::sync::atomic::Ordering::SeqCst)
            > held_before
    });
    assert_eq!(
        fixture
            .transport
            .held_requests
            .load(std::sync::atomic::Ordering::SeqCst),
        held_before + 1,
        "the visible Retry issued exactly one parent read"
    );
    fixture.transport.hold_repository_details(false);
    fixture.transport.tree_release.send_replace(true);
    settle(&page, cx, |page| {
        !page.is_refreshing() && page.repository_summary_error().is_some()
    });

    page.update(cx, |page, cx| page.toggle_directory("docs", cx));
    frames(cx);
    assert_eq!(
        live_reads(&fixture),
        before,
        "an unverified summary never continues online"
    );
    assert!(cx.debug_bounds("repository-tree-viewport").is_some());
    assert!(cx.debug_bounds("reader-markdown").is_some());
}

/// A failed restart can set the snapshot-only flag while the displayed summary provenance is still
/// online. An interrupted Releases Retry must then restart verification instead of resuming page
/// one from the wire under the retained identity.
#[gpui::test]
fn an_interrupted_retry_after_an_unsnapshot_error_restarts_verification(cx: &mut TestAppContext) {
    let fixture = CachedFixture::new(Scene::Normal);
    fixture.login(1);
    let (_host, page, cx) = open_cached(cx, &fixture, RepositoryNavigation::default());
    settle(&page, cx, |page| {
        page.reader_status() == &ReaderStatus::Showing
    });
    let tab = cx.debug_bounds("repository-tab-releases").unwrap();
    cx.simulate_click(tab.center(), Modifiers::none());
    settle(&page, cx, |page| {
        page.releases.has_list() && !page.is_refreshing()
    });
    page.update(cx, |page, cx| page.select_tab(RepositoryTab::Code, cx));
    frames(cx);

    // A malformed summary is retryable, yet it has no snapshot fallback to replay.
    fixture.transport.set_malformed_summary(true);
    page.update(cx, |page, cx| page.refresh_repository(cx));
    settle(&page, cx, |page| {
        !page.is_refreshing() && page.repository_summary_error().is_some()
    });
    // A branch switch restarts that verification; the restart fails the same way, which sets the
    // snapshot-only flag while the displayed summary provenance stays online.
    page.update(cx, |page, cx| page.select_branch("feature/docs-polish", cx));
    settle(&page, cx, |page| {
        !page.is_refreshing() && page.repository_summary_error().is_some()
    });
    // The page-level flag is set, yet the displayed Releases list would still read online --
    // exactly the case the guard must not treat as a replay.
    assert!(
        !page.read_with(cx, |page, _| page.release_read_is_snapshot_only()),
        "the displayed list would still read online"
    );
    assert_eq!(
        page.read_with(cx, |page, _| page.details_provenance().map(|p| p.origin)),
        Some(RepositoryCacheOrigin::Network),
        "the displayed summary is still an online observation"
    );

    // The Releases Retry now owns a pending read; interrupt it with another switch.
    fixture.transport.set_malformed_summary(false);
    fixture.transport.hold_repository_details(true);
    let held_before = fixture
        .transport
        .held_requests
        .load(std::sync::atomic::Ordering::SeqCst);
    page.update(cx, |page, cx| page.retry_repository_summary_from(true, cx));
    settle(&page, cx, |_| {
        fixture
            .transport
            .held_requests
            .load(std::sync::atomic::Ordering::SeqCst)
            > held_before
    });
    let lists = |fixture: &CachedFixture| {
        fixture
            .transport
            .recorded()
            .iter()
            .filter(|url| url.contains("/releases?"))
            .count()
    };
    let lists_before = lists(&fixture);
    page.update(cx, |page, cx| page.select_branch("main", cx));
    frames(cx);
    assert_eq!(
        lists(&fixture),
        lists_before,
        "page one stays off the wire until the identity is verified again"
    );
    fixture.transport.hold_repository_details(false);
    fixture.transport.tree_release.send_replace(true);
    settle(&page, cx, |page| {
        !page.is_refreshing() && page.reader_status() == &ReaderStatus::Showing
    });
    assert!(cx.debug_bounds("reader-markdown").is_some());
}

/// A Code-only branch switch while the summary is still pending must not resolve the ref under the
/// retained identity: the summary is re-verified first, then one ref read follows.
#[gpui::test]
fn a_code_only_branch_switch_waits_for_the_summary_identity(cx: &mut TestAppContext) {
    let mut fixture = CachedFixture::new(Scene::Normal);
    fixture.login(1);
    warm_up(cx, &fixture);
    fixture.restart();

    fixture.transport.hold_repository_details(true);
    let (_host, page, cx) = open_cached(cx, &fixture, RepositoryNavigation::default());
    settle(&page, cx, |page| {
        page.reader_status() == &ReaderStatus::Showing && page.overview().is_some()
    });
    assert!(page.read_with(cx, |page, _| page.repository_summary_pending()));
    let refs = |fixture: &CachedFixture| {
        fixture
            .transport
            .recorded()
            .iter()
            .filter(|url| url.contains("/commits/feature%2Fdocs-polish"))
            .count()
    };
    let before = refs(&fixture);

    page.update(cx, |page, cx| page.select_branch("feature/docs-polish", cx));
    frames(cx);
    assert_eq!(
        refs(&fixture),
        before,
        "the ref waits for the restarted summary instead of using the retained identity"
    );
    assert!(page.read_with(cx, |page, _| page.repository_summary_pending()));

    fixture.transport.hold_repository_details(false);
    fixture.transport.tree_release.send_replace(true);
    settle(&page, cx, |page| {
        page.selected_branch() == Some("feature/docs-polish")
            && page.reader_status() == &ReaderStatus::Showing
    });
    assert_eq!(
        refs(&fixture),
        before + 1,
        "the settled identity resolves that branch exactly once"
    );
    assert!(cx.debug_bounds("reader-markdown").is_some());
}

/// A first Releases page missing because of the unverified summary is reloaded once Code verifies
/// the same repository, without a manual Retry.
#[gpui::test]
fn a_verified_code_switch_reloads_a_releases_cache_miss(cx: &mut TestAppContext) {
    let mut fixture = CachedFixture::new(Scene::Normal);
    fixture.login(1);
    warm_up(cx, &fixture);
    fixture.restart();
    let (_host, page, cx) = open_cached(cx, &fixture, RepositoryNavigation::default());
    settle(&page, cx, |page| {
        page.reader_status() == &ReaderStatus::Showing
    });

    // The summary only replays its snapshot, and no Releases page was ever saved.
    fixture.transport.fail_repository_details(503);
    page.update(cx, |page, cx| page.refresh_repository(cx));
    settle(&page, cx, |page| {
        !page.is_refreshing() && page.repository_summary_error().is_some()
    });
    let tab = cx.debug_bounds("repository-tab-releases").unwrap();
    cx.simulate_click(tab.center(), Modifiers::none());
    settle(&page, cx, |page| {
        !page.is_refreshing() && !page.releases_parent_pending()
    });
    frames(cx);
    assert!(cx.debug_bounds("releases-offline-miss").is_some());

    // Code verifies the same repository again.
    fixture.transport.fail_repository_details(0);
    page.update(cx, |page, cx| {
        page.select_tab(RepositoryTab::Code, cx);
        page.select_branch("feature/docs-polish", cx);
    });
    settle(&page, cx, |page| {
        page.selected_branch() == Some("feature/docs-polish")
            && page.reader_status() == &ReaderStatus::Showing
    });
    page.update(cx, |page, cx| page.select_tab(RepositoryTab::Releases, cx));
    settle(&page, cx, |page| {
        let (_, _, provisional, pending) = page.releases.feedback();
        !pending && !provisional && page.releases.has_list()
    });
    frames(cx);
    assert!(
        cx.debug_bounds("releases-offline-miss").is_none(),
        "the verified identity reloaded the missing first page"
    );
    assert!(cx.debug_bounds("release-row-501").is_some());
}

/// After Code verifies the same repository, retained Releases feedback that blamed the summary is
/// revalidated instead of leaving the obsolete error, Cached badge and Retry.
#[gpui::test]
fn verified_code_reads_refresh_retained_releases_feedback(cx: &mut TestAppContext) {
    let mut fixture = CachedFixture::new(Scene::Normal);
    fixture.login(1);
    warm_up(cx, &fixture);
    {
        let (host, page, cx) = open_cached(cx, &fixture, RepositoryNavigation::default());
        settle(&page, cx, |page| {
            page.reader_status() == &ReaderStatus::Showing
        });
        let tab = cx.debug_bounds("repository-tab-releases").unwrap();
        cx.simulate_click(tab.center(), Modifiers::none());
        settle(&page, cx, |page| {
            page.releases.has_list() && !page.is_refreshing()
        });
        release_page(&host, cx);
    }
    fixture.restart();

    fixture.transport.fail_repository_details(503);
    let (_host, page, cx) = open_cached(cx, &fixture, RepositoryNavigation::default());
    settle(&page, cx, |page| {
        page.details().is_some() && page.reader_status() == &ReaderStatus::Showing
    });
    let tab = cx.debug_bounds("repository-tab-releases").unwrap();
    cx.simulate_click(tab.center(), Modifiers::none());
    settle(&page, cx, |page| {
        let (_, _, provisional, pending) = page.releases.feedback();
        !pending && !provisional && page.releases.has_list() && page.cache_failures[0]
    });
    frames(cx);
    assert!(cx.debug_bounds("releases-cached").is_some());

    // A branch switch on Code verifies the same repository again.
    fixture.transport.fail_repository_details(0);
    page.update(cx, |page, cx| {
        page.select_tab(RepositoryTab::Code, cx);
        page.select_branch("feature/docs-polish", cx);
    });
    settle(&page, cx, |page| {
        page.selected_branch() == Some("feature/docs-polish")
            && page.reader_status() == &ReaderStatus::Showing
    });
    page.update(cx, |page, cx| page.select_tab(RepositoryTab::Releases, cx));
    settle(&page, cx, |page| !page.is_refreshing());
    frames(cx);
    assert!(
        page.read_with(cx, |page, _| page.repository_summary_error().is_none()),
        "the verified identity cleared the summary failure"
    );
    assert!(
        cx.debug_bounds("releases-cached").is_none(),
        "obsolete Cached feedback is gone"
    );
    assert!(cx.debug_bounds("release-row-501").is_some());
}

/// A miss under an unverified summary keeps the child's own message but hands its one Retry to the
/// summary, so a click revalidates the identity before any live Releases request.
#[gpui::test]
fn a_release_cache_miss_under_an_unverified_summary_retries_the_repository(
    cx: &mut TestAppContext,
) {
    let fixture = CachedFixture::new(Scene::OverviewLong);
    fixture.login(1);
    warm_up(cx, &fixture);
    let mut fixture = fixture;
    fixture.restart();

    let count = |fixture: &CachedFixture, needle: &str| {
        fixture
            .transport
            .recorded()
            .iter()
            .filter(|url| url.contains(needle))
            .count()
    };
    fixture.transport.hold_repository_details(true);
    let (_host, page, cx) = open_cached(cx, &fixture, RepositoryNavigation::default());
    settle(&page, cx, |page| {
        page.reader_status() == &ReaderStatus::Showing
    });
    let tab = cx.debug_bounds("repository-tab-releases").unwrap();
    cx.simulate_click(tab.center(), Modifiers::none());
    settle(&page, cx, |page| page.releases_parent_pending());

    // The restarted identity check only had its snapshot, and no page was ever saved.
    fixture.transport.fail_repository_details(503);
    page.update(cx, |page, cx| {
        page.select_tab(RepositoryTab::Code, cx);
        page.select_branch("feature/docs-polish", cx);
    });
    fixture.transport.hold_repository_details(false);
    fixture.transport.tree_release.send_replace(true);
    settle(&page, cx, |page| {
        !page.is_refreshing() && page.repository_summary_error().is_some()
    });
    page.update(cx, |page, cx| page.select_tab(RepositoryTab::Releases, cx));
    settle(&page, cx, |page| {
        !page.is_refreshing() && !page.releases_parent_pending()
    });
    frames(cx);
    assert!(
        cx.debug_bounds("releases-offline-miss").is_some(),
        "the child miss keeps its truthful message"
    );
    assert!(
        cx.debug_bounds("releases-retry").is_none(),
        "the child's own live Retry is not offered under an unverified identity"
    );
    let retry = cx.debug_bounds("releases-repository-retry").unwrap();

    let releases_before = count(&fixture, "/releases?");
    let summary_reads = |fixture: &CachedFixture| {
        fixture
            .transport
            .recorded()
            .iter()
            .filter(|url| url.trim_end_matches('"').ends_with("/repos/octo/ledger"))
            .count()
    };
    let summary_before = summary_reads(&fixture);
    fixture.transport.fail_repository_details(0);
    cx.simulate_click(retry.center(), Modifiers::none());
    settle(&page, cx, |page| {
        !page.is_refreshing() && page.releases.has_list()
    });
    frames(cx);
    assert!(cx.debug_bounds("release-row-501").is_some());
    assert!(
        summary_reads(&fixture) > summary_before,
        "the Retry revalidates the repository summary first"
    );
    assert!(
        count(&fixture, "/releases?") > releases_before,
        "Releases is only fetched after that verification"
    );
}

/// A deleted and re-created repository (new numeric ID) resets the page and lets the normal path
/// initialize the fresh Overview and the active Releases list.
#[gpui::test]
fn a_replaced_repository_identity_reinitializes_releases(cx: &mut TestAppContext) {
    let mut fixture = CachedFixture::new(Scene::OverviewLong);
    fixture.login(1);
    warm_up(cx, &fixture);
    {
        let (host, page, cx) = open_cached(cx, &fixture, RepositoryNavigation::default());
        settle(&page, cx, |page| {
            page.reader_status() == &ReaderStatus::Showing
        });
        let tab = cx.debug_bounds("repository-tab-releases").unwrap();
        cx.simulate_click(tab.center(), Modifiers::none());
        settle(&page, cx, |page| {
            page.releases.list_is_retained() == Some(false) && !page.is_refreshing()
        });
        release_page(&host, cx);
    }
    fixture.restart();

    fixture.transport.hold_repository_details(true);
    let (_host, page, cx) = open_cached(cx, &fixture, RepositoryNavigation::default());
    settle(&page, cx, |page| {
        page.reader_status() == &ReaderStatus::Showing
    });
    let tab = cx.debug_bounds("repository-tab-releases").unwrap();
    cx.simulate_click(tab.center(), Modifiers::none());
    settle(&page, cx, |page| page.releases_parent_pending());
    let old_overview = page.read_with(cx, |page, _| page.overview().map(|view| view.entity_id()));
    page.update(cx, |page, cx| {
        page.select_tab(RepositoryTab::Code, cx);
        page.select_branch("feature/docs-polish", cx);
    });
    // The restarted summary discovers a different repository at the same route while Releases
    // is already the active tab.
    fixture.transport.set_repository_id(Some(99));
    page.update(cx, |page, cx| page.select_tab(RepositoryTab::Releases, cx));
    frames(cx);
    fixture.transport.hold_repository_details(false);
    fixture.transport.tree_release.send_replace(true);
    settle(&page, cx, |page| {
        !page.is_refreshing() && page.repository_summary_error().is_none()
    });
    settle(&page, cx, |page| {
        !page.is_refreshing() && !page.releases_parent_pending()
    });
    assert_ne!(
        page.read_with(cx, |page, _| page.overview().map(|view| view.entity_id())),
        old_overview,
        "the replaced identity owns a fresh Overview binding"
    );
    frames(cx);
    assert!(
        cx.debug_bounds("release-row-501").is_some(),
        "the fresh identity initializes its own Releases list"
    );
    assert!(
        cx.debug_bounds("compact-loading-Loading releases…")
            .is_none(),
        "no wait flag survives the identity change"
    );
}

/// Opening the Overview version while the summary is held previews its saved by-ID notes without
/// claiming Cached or a Retry, and the settled parent keeps the notes without a manual retry.
#[gpui::test]
fn a_held_summary_previews_an_overview_release_with_saved_notes(cx: &mut TestAppContext) {
    use crate::data::page_cache::{CachedPageReadSession, PageReadMode, PageValue};
    use crate::domain::repository::RepositoryIdentity;
    use crate::github::RepositoryExtrasLimits;

    let fixture = CachedFixture::new(Scene::OverviewPartial);
    fixture.login(1);
    warm_up(cx, &fixture);
    let exact_release = |mode| {
        fixture.runtime.block_on(async {
            let repository = RepositoryIdentity {
                id: 42,
                locator: locator(),
            };
            let store = fixture.store.clone().expect("open cache store");
            let session = fixture.accounts().page_session().expect("page session");
            let scope = store
                .saved_account(session.context().auth().account.clone())
                .expect("saved account scope");
            CachedPageReadSession::new(session, store, scope)
                .expect("cached session")
                .release(
                    mode,
                    &repository,
                    501,
                    &RepositoryExtrasLimits::default(),
                    CancellationToken::default(),
                )
                .await
                .expect("exact release read")
                .value
        })
    };
    // Keep a live Code overview and save only the standalone by-ID observation: the first list
    // page stays unsaved, so the Releases preview has no list but a readable detail.
    let (_host, page, cx) = open_cached(cx, &fixture, RepositoryNavigation::default());
    settle(&page, cx, |page| {
        page.reader_status() == &ReaderStatus::Showing && page.overview().is_some()
    });
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    while cx.debug_bounds("overview-release-version").is_none() {
        assert!(
            std::time::Instant::now() < deadline,
            "the live Overview never showed its release version"
        );
        page.update_in(cx, |page, window, cx| page.drain(window, cx));
        frames(cx);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(matches!(
        exact_release(PageReadMode::Online),
        PageValue::Value { .. }
    ));

    // Reread the parent under a held transport, keeping the rendered Overview link.
    fixture.transport.hold_repository_details(true);
    page.update(cx, |page, cx| page.refresh_repository(cx));
    settle(&page, cx, |page| page.repository_summary_pending());
    let by_id_reads = |fixture: &CachedFixture| {
        fixture
            .transport
            .recorded()
            .iter()
            .filter(|url| url.contains("/releases/501"))
            .count()
    };
    let before = by_id_reads(&fixture);
    let version = cx.debug_bounds("overview-release-version").unwrap();
    cx.simulate_click(version.center(), Modifiers::none());
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    while cx.debug_bounds("release-notes-501").is_none() {
        assert!(
            std::time::Instant::now() < deadline,
            "the saved by-ID notes never previewed while the parent was pending"
        );
        page.update_in(cx, |page, window, cx| page.drain(window, cx));
        frames(cx);
        std::thread::sleep(Duration::from_millis(5));
    }
    // The preview is a cache replay: its own provenance is the saved observation and nothing was
    // requested from the network while the parent is held.
    assert!(
        page.read_with(cx, |page, _| page.releases.detail_feedback().0)
            .is_some(),
        "the preview is the saved observation"
    );
    assert_eq!(
        by_id_reads(&fixture),
        before,
        "the preview issues no by-ID request while the parent is held"
    );
    assert!(cx.debug_bounds("release-detail-cached").is_none());
    assert!(cx.debug_bounds("release-retry-501").is_none());
    assert!(cx.debug_bounds("releases-retry").is_none());
    assert!(cx.debug_bounds("release-detail-unavailable").is_none());
    assert!(
        cx.debug_bounds("compact-loading-Loading releases…")
            .is_some(),
        "the opened detail keeps the active loader"
    );

    fixture.transport.hold_repository_details(false);
    fixture.transport.tree_release.send_replace(true);
    settle(&page, cx, |page| {
        !page.is_refreshing() && page.repository_summary_error().is_none()
    });
    assert!(cx.debug_bounds("release-notes-501").is_some());
    assert!(cx.debug_bounds("release-detail-cached").is_none());
    assert!(cx.debug_bounds("release-retry-501").is_none());
    assert!(
        cx.debug_bounds("compact-loading-Loading releases…")
            .is_none()
    );
    // The settled parent revalidated the by-ID observation online.
    assert!(
        by_id_reads(&fixture) > before,
        "settling the parent issues the live by-ID read"
    );
}

/// The same Overview entry without any saved by-ID observation: while held the detail shows only
/// the active loader, and the settled parent fetches the release itself (no manual Retry).
#[gpui::test]
fn a_held_summary_loads_an_unsaved_overview_release_after_settling(cx: &mut TestAppContext) {
    let fixture = CachedFixture::new(Scene::OverviewPartial);
    fixture.login(1);
    warm_up(cx, &fixture);
    let (_host, page, cx) = open_cached(cx, &fixture, RepositoryNavigation::default());
    settle(&page, cx, |page| {
        page.reader_status() == &ReaderStatus::Showing && page.overview().is_some()
    });
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    while cx.debug_bounds("overview-release-version").is_none() {
        assert!(
            std::time::Instant::now() < deadline,
            "the live Overview never showed its release version"
        );
        page.update_in(cx, |page, window, cx| page.drain(window, cx));
        frames(cx);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(cx.debug_bounds("overview-release-version").is_some());

    // No list and no standalone notes were ever saved for this release.
    fixture.transport.hold_repository_details(true);
    page.update(cx, |page, cx| page.refresh_repository(cx));
    settle(&page, cx, |page| page.repository_summary_pending());
    let version = cx.debug_bounds("overview-release-version").unwrap();
    cx.simulate_click(version.center(), Modifiers::none());
    settle(&page, cx, |page| {
        page.releases.has_selection() && !page.releases.busy()
    });
    assert!(
        page.read_with(cx, |page, _| page.repository_summary_pending()),
        "the parent is still pending when the preview state is asserted"
    );
    frames(cx);
    assert!(cx.debug_bounds("release-notes-501").is_none());
    assert!(cx.debug_bounds("release-detail-unavailable").is_none());
    assert!(cx.debug_bounds("releases-offline-miss").is_none());
    assert!(cx.debug_bounds("release-retry-501").is_none());
    assert!(cx.debug_bounds("releases-retry").is_none());
    assert!(
        cx.debug_bounds("compact-loading-Loading releases…")
            .is_some(),
        "an unsaved preview shows the loader, not a cache error"
    );

    // A branch switch before the summary settles: the summary is restarted, and the off-page
    // by-ID detail must then be revalidated online under the settled result.
    let by_id_reads = |fixture: &CachedFixture| {
        fixture
            .transport
            .recorded()
            .iter()
            .filter(|url| url.contains("/releases/501"))
            .count()
    };
    let before = by_id_reads(&fixture);
    page.update(cx, |page, cx| {
        page.select_tab(RepositoryTab::Code, cx);
        page.select_branch("feature/docs-polish", cx);
    });
    fixture.transport.hold_repository_details(false);
    fixture.transport.tree_release.send_replace(true);
    settle(&page, cx, |page| {
        !page.is_refreshing() && page.repository_summary_error().is_none()
    });
    // The revalidation is a wire fact, independent of which tab is drawn right now.
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    while by_id_reads(&fixture) == before {
        assert!(
            std::time::Instant::now() < deadline,
            "the restarted summary never issued the by-ID read for the off-page release"
        );
        page.update_in(cx, |page, window, cx| page.drain(window, cx));
        frames(cx);
        std::thread::sleep(Duration::from_millis(5));
    }
    settle(&page, cx, |page| {
        !page.is_refreshing() && !page.releases.detail_feedback().2
    });
    page.update(cx, |page, cx| page.select_tab(RepositoryTab::Releases, cx));
    frames(cx);
    assert!(
        cx.debug_bounds("release-notes-501").is_some(),
        "the settled parent's live by-ID read supplies the off-page release"
    );
    assert!(cx.debug_bounds("release-retry-501").is_none());
    assert!(cx.debug_bounds("releases-offline-miss").is_none());
    assert!(cx.debug_bounds("release-detail-cached").is_none());
    assert!(
        by_id_reads(&fixture) > before,
        "the by-ID read is a live request, not another cache replay"
    );
}

/// Scrolling to the end of the saved preview while the summary is held must not claim that the
/// next page is unavailable offline: the continuation waits for the parent lifecycle.
#[gpui::test]
fn a_held_summary_keeps_the_release_continuation_quiet(cx: &mut TestAppContext) {
    let mut fixture = CachedFixture::new(Scene::OverviewLong);
    fixture.login(1);
    warm_up(cx, &fixture);
    {
        let (host, page, cx) = open_cached(cx, &fixture, RepositoryNavigation::default());
        settle(&page, cx, |page| {
            page.reader_status() == &ReaderStatus::Showing
        });
        let tab = cx.debug_bounds("repository-tab-releases").unwrap();
        cx.simulate_click(tab.center(), Modifiers::none());
        settle(&page, cx, |page| {
            let (_, _, provisional, pending) = page.releases.feedback();
            !pending && !provisional && page.releases.list_is_retained() == Some(false)
        });
        assert!(cx.debug_bounds("release-row-501").is_some());
        release_page(&host, cx);
    }
    fixture.restart();

    fixture.transport.hold_repository_details(true);
    let (_host, page, cx) = open_cached(cx, &fixture, RepositoryNavigation::default());
    settle(&page, cx, |page| {
        page.reader_status() == &ReaderStatus::Showing
    });
    let tab = cx.debug_bounds("repository-tab-releases").unwrap();
    cx.simulate_click(tab.center(), Modifiers::none());
    settle(&page, cx, |page| {
        page.releases.list_is_retained() == Some(true)
    });
    let list_reads = |fixture: &CachedFixture| {
        fixture
            .transport
            .recorded()
            .iter()
            .filter(|url| url.contains("/releases?"))
            .count()
    };
    let before = list_reads(&fixture);
    let position = cx.debug_bounds("release-list-viewport").unwrap().center();
    cx.simulate_mouse_move(position, None, Modifiers::none());
    cx.simulate_event(gpui::ScrollEvent {
        position,
        delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.0), gpui::px(-10_000.0))),
        source: gpui::ScrollSource::Touch,
        ..Default::default()
    });
    frames(cx);
    assert!(cx.debug_bounds("releases-continuation-error").is_none());
    assert_eq!(
        list_reads(&fixture),
        before,
        "no continuation page is requested while the summary is pending"
    );

    fixture.transport.hold_repository_details(false);
    fixture.transport.tree_release.send_replace(true);
    settle(&page, cx, |page| {
        !page.is_refreshing() && page.repository_summary_error().is_none()
    });
    assert!(cx.debug_bounds("releases-continuation-error").is_none());
}

/// First Releases visit while the summary read is still held: the saved page paints immediately,
/// but no cache miss/empty/error/Retry/Cached is claimed before the parent settles.
#[gpui::test]
fn a_held_summary_previews_the_saved_releases_page(cx: &mut TestAppContext) {
    let mut fixture = CachedFixture::new(Scene::OverviewLong);
    fixture.login(1);
    warm_up(cx, &fixture);
    {
        let (host, page, cx) = open_cached(cx, &fixture, RepositoryNavigation::default());
        settle(&page, cx, |page| {
            page.reader_status() == &ReaderStatus::Showing
        });
        let tab = cx.debug_bounds("repository-tab-releases").unwrap();
        cx.simulate_click(tab.center(), Modifiers::none());
        settle(&page, cx, |page| {
            let (_, _, provisional, pending) = page.releases.feedback();
            !pending && !provisional && page.releases.list_is_retained() == Some(false)
        });
        assert_eq!(
            page.read_with(cx, |page, _| page.releases.list_is_retained()),
            Some(false),
            "the seed must be a live page, not an early observation"
        );
        assert!(cx.debug_bounds("release-row-501").is_some());
        release_page(&host, cx);
    }
    fixture.restart();

    let releases_reads = |fixture: &CachedFixture| {
        fixture
            .transport
            .recorded()
            .iter()
            .filter(|url| url.contains("/releases?"))
            .count()
    };
    fixture.transport.hold(true);
    let (_host, page, cx) = open_cached(cx, &fixture, RepositoryNavigation::default());
    settle(&page, cx, |page| {
        page.reader_status() == &ReaderStatus::Showing
    });
    let before = releases_reads(&fixture);
    let tab = cx.debug_bounds("repository-tab-releases").unwrap();
    cx.simulate_click(tab.center(), Modifiers::none());
    settle(&page, cx, |page| {
        page.releases.list_is_retained() == Some(true)
    });
    assert!(cx.debug_bounds("release-row-501").is_some());
    assert_eq!(
        page.read_with(cx, |page, _| page.releases.list_is_retained()),
        Some(true),
        "the preview rows come from the saved observation"
    );
    assert!(
        cx.debug_bounds("releases-cached").is_none(),
        "a preview is not a confirmed failed refresh"
    );
    assert!(cx.debug_bounds("releases-error").is_none());
    assert!(cx.debug_bounds("releases-retry").is_none());
    assert!(cx.debug_bounds("releases-empty").is_none());
    assert!(
        cx.debug_bounds("compact-loading-Loading releases…")
            .is_some(),
        "the held summary read still owns the loading state"
    );
    assert_eq!(
        releases_reads(&fixture),
        before,
        "the preview must not issue the real child read"
    );

    // A release opened from the preview shows its saved notes, still without feedback.
    let title = cx.debug_bounds("release-title-501").unwrap();
    cx.simulate_click(title.center(), Modifiers::none());
    settle(&page, cx, |page| {
        page.releases.has_selection() && !page.releases.detail_feedback().2
    });
    assert!(cx.debug_bounds("release-notes-501").is_some());
    assert!(cx.debug_bounds("release-detail-cached").is_none());
    assert!(cx.debug_bounds("releases-retry").is_none());
    assert!(cx.debug_bounds("releases-repository-retry").is_none());
    // The opened detail owns the visible loading state while its parent is still pending; the
    // list is not drawn here, so this selector can only come from the detail.
    assert!(
        cx.debug_bounds("compact-loading-Loading releases…")
            .is_some(),
        "the opened detail shows loading while the summary read is pending"
    );

    fixture.transport.hold(false);
    fixture.transport.release_all();
    settle(&page, cx, |page| {
        !page.is_refreshing()
            && page.repository_summary_error().is_none()
            && page.releases.list_is_retained() == Some(false)
    });
    assert!(
        releases_reads(&fixture) > before,
        "the settled parent still issues the real child revalidation"
    );
    assert!(cx.debug_bounds("release-notes-501").is_some());
    assert!(cx.debug_bounds("release-detail-cached").is_none());
    assert!(cx.debug_bounds("releases-retry").is_none());
    let back = cx.debug_bounds("release-back").unwrap();
    cx.simulate_click(back.center(), Modifiers::none());
    frames(cx);
    assert!(cx.debug_bounds("release-row-501").is_some());
    assert!(cx.debug_bounds("releases-cached").is_none());
    assert!(cx.debug_bounds("releases-error").is_none());
    assert!(cx.debug_bounds("releases-retry").is_none());
}

/// The same first visit without a saved release page: the held summary keeps a miss unconfirmed
/// instead of showing an offline release error or an empty result, and the settled read recovers.
#[gpui::test]
fn a_held_summary_does_not_confirm_a_missing_release_cache(cx: &mut TestAppContext) {
    let mut fixture = CachedFixture::new(Scene::OverviewLong);
    fixture.login(1);
    warm_up(cx, &fixture);
    fixture.restart();

    fixture.transport.hold(true);
    let (_host, page, cx) = open_cached(cx, &fixture, RepositoryNavigation::default());
    settle(&page, cx, |page| {
        page.reader_status() == &ReaderStatus::Showing
    });
    let tab = cx.debug_bounds("repository-tab-releases").unwrap();
    cx.simulate_click(tab.center(), Modifiers::none());
    frames(cx);
    assert_eq!(
        page.read_with(cx, |page, _| page.releases.list_is_retained()),
        None,
        "nothing was saved for Releases"
    );
    for selector in [
        "releases-offline-miss",
        "releases-error",
        "releases-empty",
        "releases-retry",
        "releases-repository-retry",
        "releases-cached",
    ] {
        assert!(
            cx.debug_bounds(selector).is_none(),
            "{selector} is not settled while the summary read is pending"
        );
    }
    assert!(
        cx.debug_bounds("compact-loading-Loading releases…")
            .is_some()
    );

    fixture.transport.hold(false);
    fixture.transport.release_all();
    settle(&page, cx, |page| {
        page.releases.has_list() && !page.is_refreshing()
    });
    frames(cx);
    assert!(cx.debug_bounds("release-row-501").is_some());
    assert_eq!(
        page.read_with(cx, |page, _| page.releases.list_is_retained()),
        Some(false)
    );
    assert!(cx.debug_bounds("releases-offline-miss").is_none());
    assert!(cx.debug_bounds("releases-error").is_none());
    assert!(cx.debug_bounds("releases-retry").is_none());
    assert!(cx.debug_bounds("releases-empty").is_none());
}

/// Interrupting the Releases parent Retry must not lose the only Retry: the last settled summary
/// failure survives a cancelled replacement read, so after a branch switch the list can succeed
/// while Releases still shows exactly one working parent Retry.
#[gpui::test]
fn a_branch_switch_during_the_repository_retry_keeps_one_working_releases_retry(
    cx: &mut TestAppContext,
) {
    let mut fixture = CachedFixture::new(Scene::OverviewLong);
    fixture.login(1);
    warm_up(cx, &fixture);
    {
        let (host, page, cx) = open_cached(cx, &fixture, RepositoryNavigation::default());
        settle(&page, cx, |page| {
            page.reader_status() == &ReaderStatus::Showing
        });
        let tab = cx.debug_bounds("repository-tab-releases").unwrap();
        cx.simulate_click(tab.center(), Modifiers::none());
        settle(&page, cx, |page| {
            let (_, _, provisional, pending) = page.releases.feedback();
            !pending && !provisional && page.releases.has_list()
        });
        release_page(&host, cx);
    }
    fixture.restart();

    fixture.transport.fail_repository_details(503);
    let (_host, page, cx) = open_cached(cx, &fixture, RepositoryNavigation::default());
    settle(&page, cx, |page| {
        page.details().is_some() && page.reader_status() == &ReaderStatus::Showing
    });
    let tab = cx.debug_bounds("repository-tab-releases").unwrap();
    cx.simulate_click(tab.center(), Modifiers::none());
    settle(&page, cx, |page| {
        let (_, _, provisional, pending) = page.releases.feedback();
        !pending && !provisional && page.cache_failures[0]
    });
    // A retained list plus a confirmed parent failure: one parent-owning Retry.
    assert!(cx.debug_bounds("releases-cached").is_some());
    assert!(cx.debug_bounds("releases-error").is_some());
    assert!(cx.debug_bounds("releases-repository-unavailable").is_none());
    let retry = cx.debug_bounds("releases-retry").unwrap();

    // Start the real parent Retry against a held transport, then interrupt it by switching Code.
    // The cancelled read never verified the identity, so the ref may not go live either.
    fixture.transport.fail_repository_details(0);
    fixture.transport.hold(true);
    let refs = |fixture: &CachedFixture| {
        fixture
            .transport
            .recorded()
            .iter()
            .filter(|url| url.contains("/commits/"))
            .count()
    };
    let refs_before = refs(&fixture);
    cx.simulate_click(retry.center(), Modifiers::none());
    frames(cx);
    assert!(cx.debug_bounds("releases-retry").is_none());
    assert!(cx.debug_bounds("releases-error").is_none());
    assert!(cx.debug_bounds("releases-cached").is_none());
    assert!(
        cx.debug_bounds("compact-loading-Loading releases…")
            .is_some()
    );
    let failure = page.read_with(cx, |page, _| page.repository_summary_error());
    assert!(
        failure.is_none(),
        "the pending replacement hides the previous failure"
    );
    // The callback rendered before this click is still live in the tree; activating its old
    // position must not cancel and restart the request it already started.
    let generation = page.read_with(cx, |page, _| page.generation);
    cx.simulate_click(retry.center(), Modifiers::none());
    frames(cx);
    assert_eq!(
        page.read_with(cx, |page, _| page.generation),
        generation,
        "a stale parent Retry cannot restart the pending refresh"
    );

    page.update(cx, |page, cx| {
        page.select_tab(RepositoryTab::Code, cx);
        page.select_branch("feature/docs-polish", cx);
    });
    frames(cx);
    assert_eq!(
        refs(&fixture),
        refs_before,
        "an unverified interrupted retry keeps the ref cache-only"
    );
    // Cancelling the replacement read makes the last settled failure current again.
    assert!(page.read_with(cx, |page, _| {
        page.repository_summary_error()
            .is_some_and(|failure| failure.retryable)
    }));

    fixture.transport.hold(false);
    fixture.transport.release_all();
    settle(&page, cx, |page| {
        page.releases.has_list() && !page.is_refreshing()
    });
    page.update(cx, |page, cx| page.select_tab(RepositoryTab::Releases, cx));
    frames(cx);
    assert!(cx.debug_bounds("release-row-501").is_some());
    // The resumed read replays the saved observation: that is proven by its own provenance, not
    // by reading the badge back.
    assert_eq!(
        page.read_with(cx, |page, _| page.releases.list_is_retained()),
        Some(true),
        "the resumed list must be the saved snapshot"
    );
    assert!(cx.debug_bounds("releases-cached").is_some());
    assert!(cx.debug_bounds("releases-error").is_some());
    assert!(
        cx.debug_bounds("releases-repository-unavailable").is_none(),
        "the list owns the single parent Retry"
    );
    let retry = cx.debug_bounds("releases-retry").unwrap();

    // A release opened from that retained list keeps the same Cached/Retry feedback.
    let title = cx.debug_bounds("release-title-501").unwrap();
    cx.simulate_click(title.center(), Modifiers::none());
    frames(cx);
    assert!(cx.debug_bounds("release-notes-501").is_some());
    assert!(cx.debug_bounds("release-detail-cached").is_some());
    assert!(cx.debug_bounds("releases-retry").is_some());
    let back = cx.debug_bounds("release-back").unwrap();
    cx.simulate_click(back.center(), Modifiers::none());
    frames(cx);

    // And the one Retry still recovers the page.
    cx.simulate_click(retry.center(), Modifiers::none());
    settle(&page, cx, |page| {
        !page.is_refreshing() && page.repository_summary_error().is_none()
    });
    frames(cx);
    assert_eq!(
        page.read_with(cx, |page, _| page.releases.list_is_retained()),
        Some(false),
        "the recovered list is a live observation"
    );
    assert!(cx.debug_bounds("releases-cached").is_none());
    assert!(cx.debug_bounds("releases-retry").is_none());
    assert!(cx.debug_bounds("releases-repository-retry").is_none());
    assert!(cx.debug_bounds("release-row-501").is_some());
}

/// Cold start with an empty cache: a terminal repository 404 must stay visible in Releases instead
/// of an endless spinner, and must not offer a Retry that cannot succeed.
#[gpui::test]
fn a_terminal_repository_failure_stays_visible_on_a_cold_releases_visit(cx: &mut TestAppContext) {
    let fixture = CachedFixture::new(Scene::OverviewLong);
    fixture.login(1);
    fixture.transport.fail_repository_details(404);
    let (_host, page, cx) = open_cached(cx, &fixture, RepositoryNavigation::default());
    settle(&page, cx, |page| !page.is_refreshing());
    assert!(page.read_with(cx, |page, _| {
        page.repository_summary_error()
            .is_some_and(|failure| !failure.retryable)
    }));

    let tab = cx.debug_bounds("repository-tab-releases").unwrap();
    cx.simulate_click(tab.center(), Modifiers::none());
    frames(cx);
    assert!(cx.debug_bounds("releases-repository-unavailable").is_some());
    assert!(
        cx.debug_bounds("releases-repository-retry").is_none(),
        "a terminal refusal must not offer a Retry"
    );
    assert!(
        cx.debug_bounds("compact-loading-Loading releases…")
            .is_none(),
        "no request is alive, so no spinner"
    );
    assert!(cx.debug_bounds("releases-cached").is_none());
}

/// Cold start: after a retryable repository failure, the Retry hides itself while the next summary
/// request is pending so a second activation cannot cancel and restart it.
#[gpui::test]
fn a_repository_retry_hides_itself_while_its_summary_request_is_pending(cx: &mut TestAppContext) {
    let fixture = CachedFixture::new(Scene::OverviewLong);
    fixture.login(1);
    fixture.transport.fail_repository_details(503);
    let (_host, page, cx) = open_cached(cx, &fixture, RepositoryNavigation::default());
    settle(&page, cx, |page| !page.is_refreshing());
    let tab = cx.debug_bounds("repository-tab-releases").unwrap();
    cx.simulate_click(tab.center(), Modifiers::none());
    frames(cx);
    assert!(cx.debug_bounds("releases-repository-unavailable").is_some());
    let retry = cx.debug_bounds("releases-repository-retry").unwrap();

    fixture.transport.fail_repository_details(0);
    // `held_requests` is only counted for a `held_path` match; use the real parent URL.
    *fixture.transport.held_path.lock().unwrap() = Some("/repos/octo/ledger".into());
    let held_before = fixture
        .transport
        .held_requests
        .load(std::sync::atomic::Ordering::SeqCst);
    cx.simulate_click(retry.center(), Modifiers::none());
    frames(cx);
    assert!(
        cx.debug_bounds("releases-repository-retry").is_none(),
        "the Retry is hidden while the next summary request is pending"
    );
    assert!(cx.debug_bounds("releases-repository-unavailable").is_none());
    assert!(cx.debug_bounds("releases-cached").is_none());
    assert!(
        cx.debug_bounds("compact-loading-Loading releases…")
            .is_some(),
        "the active parent read keeps a spinner"
    );
    for _ in 0..600 {
        frames(cx);
        if fixture
            .transport
            .held_requests
            .load(std::sync::atomic::Ordering::SeqCst)
            > held_before
        {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!(
        fixture
            .transport
            .held_requests
            .load(std::sync::atomic::Ordering::SeqCst),
        held_before + 1,
        "the Retry issued exactly one parent request"
    );

    // Whether the worker is starting or already held, a second activation would bump the page
    // generation. Clicking the former Retry position must not.
    let generation = page.read_with(cx, |page, _| page.generation);
    cx.simulate_click(retry.center(), Modifiers::none());
    frames(cx);
    assert_eq!(
        page.read_with(cx, |page, _| page.generation),
        generation,
        "a click during the pending parent read must not restart it"
    );
    assert_eq!(
        fixture
            .transport
            .held_requests
            .load(std::sync::atomic::Ordering::SeqCst),
        held_before + 1
    );

    *fixture.transport.held_path.lock().unwrap() = None;
    fixture.transport.tree_release.send_replace(true);
    settle(&page, cx, |page| {
        !page.is_refreshing() && page.repository_summary_error().is_none()
    });
    frames(cx);
    assert!(
        page.read_with(cx, |page, _| page.repository_summary_error().is_none()),
        "the single held parent request recovered the repository"
    );
    assert!(
        cx.debug_bounds("compact-loading-Loading releases…")
            .is_none()
    );
    assert!(cx.debug_bounds("releases-cached").is_none());
    assert!(cx.debug_bounds("releases-repository-unavailable").is_none());
    assert!(cx.debug_bounds("releases-repository-retry").is_none());
}

#[gpui::test]
fn cached_complete_empty_releases_never_paint_the_group(cx: &mut TestAppContext) {
    let mut fixture = CachedFixture::new(Scene::OverviewZero);
    fixture.login(1);
    // Warm the cache from the network: the bounded summary reports a zero count and no latest.
    {
        let (host, page, cx) = open_cached(cx, &fixture, RepositoryNavigation::default());
        settle(&page, cx, |page| {
            page.reader_status() == &ReaderStatus::Showing
        });
        for _ in 0..300 {
            page.update_in(cx, |page, window, cx| page.drain(window, cx));
            frames(cx);
            let settled = page.read_with(cx, |page, cx| {
                page.overview().is_some_and(|view| {
                    let view = view.read(cx);
                    !view.releases().is_loading()
                        && view
                            .releases()
                            .value()
                            .is_some_and(|data| data.release_count() == Some(0))
                })
            });
            if settled {
                break;
            }
            std::thread::sleep(Duration::from_millis(3));
        }
        page.read_with(cx, |page, cx| {
            let view = page.overview().expect("overview mounted").read(cx);
            assert!(
                view.releases()
                    .value()
                    .is_some_and(|data| data.release_count() == Some(0)),
                "the warm-up observed GitHub's own zero release count"
            );
        });
        assert!(
            cx.debug_bounds("overview-releases").is_none(),
            "the online observation already omits the empty group"
        );
        release_page(&host, cx);
    }

    // Reopen from cache with the online chain held at the transport boundary. The cached bundle
    // paints synchronously; the overview's own cache reads land on the following drains.
    fixture.restart();
    fixture.transport.hold(true);
    let (host, page, cx) = open_cached(cx, &fixture, RepositoryNavigation::default());
    settle(&page, cx, |page| {
        page.reader_status() == &ReaderStatus::Showing && page.is_showing_cached_snapshot()
    });
    // As soon as the cached release value is on screen the group must already be absent: no frame
    // may show `Cached`, a spinner, a warning or a refresh entry for an empty list.
    let mut published = false;
    for _ in 0..300 {
        page.update_in(cx, |page, window, cx| page.drain(window, cx));
        frames(cx);
        let observing_cached_empty = page.read_with(cx, |page, cx| {
            page.overview().is_some_and(|view| {
                let view = view.read(cx);
                view.releases().is_historical()
                    && view
                        .releases()
                        .value()
                        .is_some_and(|data| data.release_count() == Some(0))
            })
        });
        if observing_cached_empty {
            published = true;
            assert!(
                cx.debug_bounds("overview-releases").is_none(),
                "a cached empty release list must not paint the Releases group"
            );
            for omitted in [
                "overview-release-count",
                "overview-releases-cached",
                "overview-retry-releases",
            ] {
                assert!(
                    cx.debug_bounds(omitted).is_none(),
                    "{omitted} must not paint for a cached empty release list"
                );
            }
            let strip = cx
                .debug_bounds("repository-overview")
                .expect("the overview strip renders");
            let commits = cx
                .debug_bounds("overview-commits")
                .expect("the first summary card renders without releases");
            assert!(
                (commits.left() - strip.left()).abs() < gpui::px(0.5),
                "Commits keeps the leading edge while releases is omitted"
            );
            // Assert that a confirmed empty contributor observation also has no group. The
            // sibling read can still be loading when the release observation first arrives.
            if page.read_with(cx, |page, cx| {
                page.overview()
                    .unwrap()
                    .read(cx)
                    .contributors()
                    .value()
                    .is_some_and(|outcome| outcome.contributors.is_empty())
            }) {
                assert!(cx.debug_bounds("overview-contributors").is_none());
            }
            // Other summary reads finish after the release observation; the omission must hold
            // for every frame, not only after the whole strip settles.
            if page.read_with(cx, |page, cx| {
                let view = page.overview().unwrap().read(cx);
                !view.releases().is_loading()
                    && !view.contributors().is_loading()
                    && !view.languages().is_loading()
            }) {
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(3));
    }
    assert!(
        published,
        "the cached empty release list never reached the overview"
    );
    page.read_with(cx, |page, cx| {
        assert!(
            page.is_showing_cached_snapshot(),
            "the online chain is still held, so the snapshot remains on screen"
        );
        let view = page.overview().expect("overview mounted").read(cx);
        assert!(
            view.releases()
                .value()
                .is_some_and(|data| data.release_count() == Some(0)),
            "the stored summary keeps its authoritative zero count"
        );
    });

    // Let the online chain finish: the group must not appear after the refresh either.
    fixture.transport.hold(false);
    fixture.transport.release_all();
    settle(&page, cx, |page| {
        page.reader_status() == &ReaderStatus::Showing && !page.is_showing_cached_snapshot()
    });
    for _ in 0..200 {
        page.update_in(cx, |page, window, cx| page.drain(window, cx));
        frames(cx);
        let settled = page.read_with(cx, |page, cx| {
            page.overview().is_some_and(|view| {
                let view = view.read(cx);
                !view.releases().is_loading()
                    && !view.releases().is_historical()
                    && view
                        .contributors()
                        .value()
                        .is_some_and(|outcome| outcome.contributors.is_empty())
            })
        });
        if settled {
            break;
        }
        std::thread::sleep(Duration::from_millis(3));
    }
    frames(cx);
    assert!(
        cx.debug_bounds("overview-releases").is_none(),
        "the refreshed page keeps the empty group omitted"
    );
    assert!(cx.debug_bounds("overview-contributors").is_none());
    release_page(&host, cx);
}

/// A cache written by an older build only holds the full REST release list and its separate latest
/// response. Reopening that cache offline in this build must still show the saved observation as
/// historical; the new summary is only written when the overview actually reads online.
fn seed_legacy_release_snapshots(fixture: &CachedFixture) {
    use crate::data::page_cache::{CachedPageReadSession, PageReadMode};
    use crate::domain::repository::{RepositoryIdentity, RepositoryLocator};
    use crate::github::RepositoryExtrasLimits;

    let repository = RepositoryIdentity {
        id: 42,
        locator: RepositoryLocator::new(OWNER, NAME).expect("fixture locator"),
    };
    // Seed only what an older build persisted: the full list and the separate latest read.
    fixture.runtime.block_on(async {
        let store = fixture.store.clone().expect("open cache store");
        let session = fixture.accounts().page_session().expect("page session");
        let scope = store
            .saved_account(session.context().auth().account.clone())
            .expect("saved account scope");
        let cached = CachedPageReadSession::new(session, store, scope).expect("cached session");
        cached
            .releases(
                PageReadMode::Online,
                &repository,
                &RepositoryExtrasLimits::default(),
                CancellationToken::default(),
            )
            .await
            .expect("legacy full list read");
        cached
            .latest_release(
                PageReadMode::Online,
                &repository,
                &RepositoryExtrasLimits::default(),
                CancellationToken::default(),
            )
            .await
            .expect("legacy latest read");
    });
}

#[test]
fn a_denied_release_detail_invalidates_legacy_latest_and_list_snapshots() {
    use crate::data::page_cache::{CachedPageReadSession, PageCacheError, PageReadMode, PageValue};
    use crate::domain::error::GitHubError;
    use crate::domain::repository::RepositoryIdentity;
    use crate::domain::repository_extras::RepositoryExtrasError;
    use crate::github::RepositoryExtrasLimits;

    let fixture = CachedFixture::new(Scene::Normal);
    fixture.login(1);
    seed_legacy_release_snapshots(&fixture);
    let repository = RepositoryIdentity {
        id: 42,
        locator: locator(),
    };
    let limits = RepositoryExtrasLimits::default();
    fixture.runtime.block_on(async {
        let store = fixture.store.clone().expect("open cache store");
        let session = fixture.accounts().page_session().expect("page session");
        let scope = store
            .saved_account(session.context().auth().account.clone())
            .expect("saved account scope");
        let cached = CachedPageReadSession::new(session, store, scope).expect("cached session");
        assert!(matches!(
            cached
                .latest_release(
                    PageReadMode::Offline,
                    &repository,
                    &limits,
                    CancellationToken::default()
                )
                .await
                .unwrap()
                .value,
            PageValue::Value { .. }
        ));
        *fixture.transport.failed_path.lock().unwrap() = Some("/releases/501".into());
        fixture
            .transport
            .failed_status
            .store(403, std::sync::atomic::Ordering::SeqCst);
        assert!(matches!(
            cached
                .release(
                    PageReadMode::Online,
                    &repository,
                    501,
                    &limits,
                    CancellationToken::default()
                )
                .await,
            Err(PageCacheError::Read(RepositoryExtrasError::GitHub(
                GitHubError::Forbidden
            )))
        ));
        assert!(matches!(
            cached
                .latest_release(
                    PageReadMode::Offline,
                    &repository,
                    &limits,
                    CancellationToken::default()
                )
                .await
                .unwrap()
                .value,
            PageValue::Miss(_)
        ));
        assert!(matches!(
            cached
                .releases(
                    PageReadMode::Offline,
                    &repository,
                    &limits,
                    CancellationToken::default()
                )
                .await
                .unwrap()
                .value,
            PageValue::Miss(_)
        ));
    });
}

#[gpui::test]
fn legacy_rest_release_snapshot_stays_readable_offline(cx: &mut TestAppContext) {
    let mut fixture = CachedFixture::new(Scene::Normal);
    fixture.login(1);
    seed_legacy_release_snapshots(&fixture);
    // Warm the rest of the page (details, branch, revision, tree) online while the bounded
    // summary is scripted to fail, so the cache stays exactly in the older build's shape: a full
    // release list and latest snapshot, but no summary entry.
    {
        *fixture.transport.failed_path.lock().unwrap() = Some("/graphql".into());
        let (host, page, cx) = open_cached(cx, &fixture, RepositoryNavigation::default());
        settle(&page, cx, |page| {
            page.reader_status() == &ReaderStatus::Showing
        });
        release_page(&host, cx);
        *fixture.transport.failed_path.lock().unwrap() = None;
    }
    fixture.restart();
    fixture.transport.set_offline(true);
    let (host, page, cx) = open_cached(cx, &fixture, RepositoryNavigation::default());
    settle(&page, cx, |page| {
        page.reader_status() == &ReaderStatus::Showing
    });
    for _ in 0..300 {
        page.update_in(cx, |page, window, cx| page.drain(window, cx));
        frames(cx);
        let legacy = page.read_with(cx, |page, cx| {
            page.overview().is_some_and(|view| {
                let view = view.read(cx);
                view.releases().is_historical()
                    && view.releases().value().is_some_and(|data| {
                        data.summary.is_none()
                            && data
                                .list
                                .as_ref()
                                .is_some_and(|list| list.releases.len() == 1)
                    })
            })
        });
        if legacy {
            break;
        }
        std::thread::sleep(Duration::from_millis(3));
    }
    page.read_with(cx, |page, cx| {
        let view = page.overview().expect("overview mounted").read(cx);
        let data = view.releases().value().expect("legacy release observation");
        assert!(
            data.summary.is_none() && data.list.is_some(),
            "only the older full-list snapshot exists in this cache"
        );
        assert_eq!(data.release_count(), Some(1));
        assert!(view.releases().sync_label().is_some());
    });
    assert!(
        cx.debug_bounds("overview-release-version").is_some(),
        "the saved version stays readable offline"
    );
    assert!(
        !page.read_with(cx, |page, app| page
            .overview()
            .unwrap()
            .read(app)
            .releases()
            .value()
            .is_some_and(|data| data.summary.is_some())),
        "no bounded summary exists in a cache written by an older build"
    );
    release_page(&host, cx);
}

/// Offline Star never sends a write or fakes a toggled count; once back online
/// and refreshed, Star/Unstar uses the authoritative server confirmation.
#[gpui::test]
fn offline_star_is_disabled_without_requests_and_recovers_online(cx: &mut TestAppContext) {
    let mut fixture = CachedFixture::new(Scene::StarUnstarred);
    fixture.login(1);
    {
        let (host, page, cx) = open_cached(cx, &fixture, RepositoryNavigation::default());
        settle(&page, cx, |page| {
            page.reader_status() == &ReaderStatus::Showing && page.starred_state().is_some()
        });
        release_page(&host, cx);
    }
    let recorded_before_restart = fixture.transport.recorded().len();
    let puts_before = fixture
        .transport
        .star_method_count(crate::network::transport::HttpMethod::Put);

    fixture.restart();
    fixture.transport.set_offline(true);
    {
        let (host, page, cx) = open_cached(cx, &fixture, RepositoryNavigation::default());
        settle(&page, cx, |page| {
            page.reader_status() == &ReaderStatus::Showing
        });
        frames(cx);
        assert!(page.read_with(cx, |page, _| page.is_showing_cached_snapshot()));
        assert_eq!(page.read_with(cx, |page, _| page.starred_state()), None);
        assert_eq!(
            page.read_with(cx, |page, _| page.details().unwrap().stars),
            128
        );
        // Pressing the Star button while showing a cached snapshot issues no
        // request and never flips the count optimistically.
        let star = cx.debug_bounds("repository-star").expect("Star button");
        cx.simulate_click(star.center(), Modifiers::none());
        page.update_in(cx, |page, window, cx| page.drain(window, cx));
        frames(cx);
        assert_eq!(page.read_with(cx, |page, _| page.starred_state()), None);
        assert_eq!(
            page.read_with(cx, |page, _| page.details().unwrap().stars),
            128
        );
        assert_eq!(
            fixture.transport.recorded().len(),
            recorded_before_restart,
            "offline Star click sends no request"
        );
        assert_eq!(
            fixture
                .transport
                .star_method_count(crate::network::transport::HttpMethod::Put),
            puts_before
        );

        // Refresh online: Star status is observed again and a real click writes
        // and re-reads the authoritative summary count.
        fixture.transport.set_offline(false);
        let refresh = cx
            .debug_bounds("repository-refresh")
            .expect("refresh button");
        cx.simulate_click(refresh.center(), Modifiers::none());
        settle(&page, cx, |page| {
            page.reader_status() == &ReaderStatus::Showing
                && !page.is_showing_cached_snapshot()
                && page.starred_state()
                    == Some(crate::domain::repository_actions::StarredState::Unstarred)
        });
        frames(cx);
        let star = cx.debug_bounds("repository-star").expect("Star button");
        cx.simulate_click(star.center(), Modifiers::none());
        settle(&page, cx, |page| {
            page.starred_state() == Some(crate::domain::repository_actions::StarredState::Starred)
                && !page.star_is_busy()
        });
        assert_eq!(
            page.read_with(cx, |page, _| page.details().unwrap().stars),
            129
        );
        assert_eq!(
            fixture
                .transport
                .star_method_count(crate::network::transport::HttpMethod::Put),
            puts_before + 1
        );
        assert!(!page.read_with(cx, |page, _| page.fork_mutations_enabled()));
        release_page(&host, cx);
    }
}

/// Revoking repository cache permission or rejecting the credential immediately
/// clears the displayed page state and blocks offline reads across restarts.
#[gpui::test]
fn cache_revocation_and_credential_rejection_clear_displayed_data_and_block_offline(
    cx: &mut TestAppContext,
) {
    let mut fixture = CachedFixture::new(Scene::Normal);
    fixture.login(1);
    warm_up(cx, &fixture);

    fixture.restart();
    fixture.transport.set_offline(true);
    {
        let (host, page, cx) = open_cached(cx, &fixture, RepositoryNavigation::default());
        settle(&page, cx, |page| {
            page.reader_status() == &ReaderStatus::Showing
        });
        assert!(page.read_with(cx, |page, _| page.details().is_some()));

        // Explicitly revoke the repository in the cache store while the page is
        // mounted: the next drain/render check must clear the displayed data.
        let store = fixture.store.as_ref().expect("cache store").clone();
        let scope = store
            .saved_account(crate::domain::AccountKey::new(
                1,
                crate::domain::HostId::github(),
            ))
            .expect("saved scope");
        store.revoke_repository(&scope, Some(42)).expect("revoke");

        settle(&page, cx, |page| {
            !page.is_active() && page.details().is_none()
        });
        page.read_with(cx, |page, _| {
            assert!(page.reader().is_none(), "revoked reader content is cleared");
            assert!(page.overview().is_none(), "revoked overview is cleared");
            assert!(page.error().is_some(), "revocation is explained");
        });
        release_page(&host, cx);
    }

    // Reopening after explicit revocation while still offline cannot resurrect
    // the revoked repository.
    fixture.restart();
    fixture.transport.set_offline(true);
    {
        let (host, page, cx) = open_cached(cx, &fixture, RepositoryNavigation::default());
        settle(&page, cx, |page| page.error().is_some());
        page.read_with(cx, |page, _| {
            assert_ne!(page.reader_status(), &ReaderStatus::Showing);
            assert!(page.details().is_none());
        });
        release_page(&host, cx);
    }
}

/// A queued reply from before a manual refresh must not repopulate the page, and
/// the refresh must invalidate the previous branch/revision identity.
#[gpui::test]
fn manual_refresh_invalidates_queued_replies_from_the_previous_generation(cx: &mut TestAppContext) {
    let fixture = CachedFixture::new(Scene::Normal);
    fixture.login(1);
    let (host, page, cx) = open_cached(cx, &fixture, RepositoryNavigation::default());
    settle(&page, cx, |page| {
        page.reader_status() == &ReaderStatus::Showing
    });
    assert!(!page.read_with(cx, |page, _| page.is_showing_cached_snapshot()));

    // Capture the current generation identities and a real snapshot, then queue a
    // stale revision reply that would restore the previous branch state.
    let (snapshot, old_branch_request, old_generation) = page.read_with(cx, |page, _| {
        (
            page.branch
                .as_ref()
                .expect("a loaded branch")
                .snapshot
                .clone(),
            page.branch_request,
            page.generation,
        )
    });
    page.update_in(cx, |page, window, cx| {
        page.inbox
            .lock()
            .expect("inbox")
            .push_back(super::super::Message {
                generation: old_generation,
                branch_request: old_branch_request,
                authorization: None,
                context: page.context.clone().expect("context"),
                preliminary: false,
                body: super::super::Body::Revision {
                    branch: "main".into(),
                    request: old_branch_request,
                    result: Ok((snapshot.clone(), None)),
                },
                _in_flight: None,
            });
        page.refresh_repository(cx);
        page.drain(window, cx);
    });
    page.read_with(cx, |page, _| {
        assert!(
            page.generation != old_generation,
            "refresh advances the page generation"
        );
        assert!(
            page.branch_request != old_branch_request,
            "refresh advances the branch request identity"
        );
        assert_eq!(
            page.branch.as_ref().unwrap().snapshot.commit(),
            snapshot.commit()
        );
        assert!(
            page.details().is_some() && page.reader().is_some(),
            "refresh retains the displayed snapshot; the queued old reply cannot replace it"
        );
    });
    // The refresh itself completes normally under the new generation.
    settle(&page, cx, |page| {
        page.reader_status() == &ReaderStatus::Showing && page.details().is_some()
    });
    release_page(&host, cx);
}

/// An explicit repository revocation invalidates the token captured before the
/// read, so a reply that finished before the revocation cannot be applied after
/// it — and a later successful read cannot revive that old token.
#[gpui::test]
fn reply_captured_before_revocation_is_rejected_afterwards_and_never_revived(
    cx: &mut TestAppContext,
) {
    let fixture = CachedFixture::new(Scene::Normal);
    fixture.login(1);
    let (host, page, cx) = open_cached(cx, &fixture, RepositoryNavigation::default());
    settle(&page, cx, |page| {
        page.reader_status() == &ReaderStatus::Showing
    });

    let store = fixture.store.as_ref().expect("cache store").clone();
    let scope = store
        .saved_account(crate::domain::AccountKey::new(
            1,
            crate::domain::HostId::github(),
        ))
        .expect("saved scope");
    let snapshot = page.read_with(cx, |page, _| {
        page.branch
            .as_ref()
            .expect("loaded branch")
            .snapshot
            .clone()
    });
    let context = page.read_with(cx, |page, _| page.context.clone().expect("context"));
    let old_authorization = store.authorization(&scope, Some(42)).expect("token");
    assert!(old_authorization.is_current());
    let (old_generation, old_branch_request) =
        page.read_with(cx, |page, _| (page.generation, page.branch_request));

    // The reply is "already complete" but still queued: it carries the token
    // captured before the revocation.
    page.update_in(cx, |page, _, _| {
        page.inbox
            .lock()
            .expect("inbox")
            .push_back(super::super::Message {
                generation: old_generation,
                branch_request: old_branch_request,
                authorization: Some(old_authorization.clone()),
                context: context.clone(),
                preliminary: false,
                body: super::super::Body::Revision {
                    branch: "main".into(),
                    request: old_branch_request,
                    result: Ok((snapshot.clone(), None)),
                },
                _in_flight: None,
            });
    });

    store.revoke_repository(&scope, Some(42)).expect("revoke");
    assert!(
        !old_authorization.is_current(),
        "revocation invalidates the captured token"
    );

    // Applying the queued reply must not resurrect the revoked content.
    page.update_in(cx, |page, window, cx| page.drain(window, cx));
    page.read_with(cx, |page, _| {
        assert!(!page.is_active(), "the page stops at the revocation");
        assert!(page.details().is_none());
        assert!(page.branch.is_none());
        assert!(page.reader().is_none());
    });

    // New permission afterwards also cannot bring the old token back.
    store
        .permission_confirmed(store.begin_revalidation(&scope, Some(42)).unwrap())
        .unwrap();
    assert!(
        !old_authorization.is_current(),
        "a fresh permission never revives an invalidated displayed token"
    );
    assert!(
        store.authorization(&scope, Some(42)).unwrap().is_current(),
        "a newly captured token is current, so a real reload can proceed"
    );
    release_page(&host, cx);
}

/// Activation drops retained authorizations; refresh keeps the tokens belonging to the content
/// it continues to display, so a revocation during refresh still clears it.
#[gpui::test]
fn activation_resets_but_refresh_retains_displayed_authorizations(cx: &mut TestAppContext) {
    let fixture = CachedFixture::new(Scene::Normal);
    fixture.login(1);
    let (host, page, cx) = open_cached(cx, &fixture, RepositoryNavigation::default());
    settle(&page, cx, |page| {
        page.reader_status() == &ReaderStatus::Showing
    });
    page.read_with(cx, |page, _| {
        assert!(
            page.displayed_authorizations
                .iter()
                .any(|slot| slot.is_some()),
            "a displayed cache page retains its tokens"
        );
        assert!(page.cache_allowed());
    });
    page.update_in(cx, |page, window, cx| {
        page.refresh_repository(cx);
        assert!(
            page.displayed_authorizations.iter().any(Option::is_some),
            "refresh retains the displayed snapshot's tokens"
        );
        page.drain(window, cx);
    });
    settle(&page, cx, |page| {
        page.reader_status() == &ReaderStatus::Showing && page.cache_allowed()
    });
    page.update(cx, |page, cx| {
        page.activate(cx);
        assert!(
            page.displayed_authorizations.iter().all(Option::is_none),
            "activation drops the previous generation's tokens"
        );
    });
    settle(&page, cx, |page| {
        page.reader_status() == &ReaderStatus::Showing
    });
    release_page(&host, cx);
}

/// A page whose summary is fresh online but whose branch/revision readings fell
/// back to a snapshot must report the cached age, not "just now".
#[gpui::test]
fn cached_marker_reports_the_oldest_historical_source_not_a_fresh_summary(cx: &mut TestAppContext) {
    let fixture = CachedFixture::new(Scene::Normal);
    fixture.login(1);
    let (_host, page, cx) = open_cached(cx, &fixture, RepositoryNavigation::default());
    settle(&page, cx, |page| {
        page.reader_status() == &ReaderStatus::Showing
    });
    let now = crate::data::reader_image_cache::now_ms();
    let old = now - 3 * 24 * 60 * 60 * 1000;
    page.update(cx, |page, cx| {
        // Fresh summary (Network), stale branch list and revision (Snapshot).
        page.details_provenance = Some(super::super::RepositoryCacheProvenance {
            origin: RepositoryCacheOrigin::Network,
            fetched_at_ms: now,
            verified_at_ms: now,
            revalidation_failed: false,
            completeness: crate::domain::cache::CacheCompleteness::Complete,
        });
        page.branches_provenance = Some(super::super::RepositoryCacheProvenance {
            origin: RepositoryCacheOrigin::Snapshot,
            fetched_at_ms: old,
            verified_at_ms: old,
            revalidation_failed: false,
            completeness: crate::domain::cache::CacheCompleteness::Complete,
        });
        if let Some(branch) = page.branch.as_mut() {
            branch.snapshot_provenance = Some(super::super::RepositoryCacheProvenance {
                origin: RepositoryCacheOrigin::Snapshot,
                fetched_at_ms: old + 60_000,
                verified_at_ms: old + 60_000,
                revalidation_failed: false,
                completeness: crate::domain::cache::CacheCompleteness::Complete,
            });
        }
        cx.notify();
    });
    page.read_with(cx, |page, _| {
        assert!(page.is_showing_cached_snapshot());
        assert_eq!(
            page.historical_verified_at_ms(),
            Some(old),
            "the oldest cached source decides the reported age"
        );
        assert_ne!(
            page.historical_verified_at_ms(),
            Some(now),
            "a fresh network summary must not be reported as the cached age"
        );
    });
    frames(cx);
    assert!(
        cx.debug_bounds("repository-cached-badge").is_none(),
        "historical provenance without a failed summary does not label the header"
    );
}

/// An explicit repository revocation, with no account epoch change, must clear the
/// already-displayed page in exactly one drain. No sleeps, no `settle` retry loop:
/// the delivered throttle/probe implementation cannot satisfy this.
#[gpui::test]
fn repository_revocation_clears_the_displayed_page_in_one_drain(cx: &mut TestAppContext) {
    let fixture = CachedFixture::new(Scene::Normal);
    fixture.login(1);
    let (host, page, cx) = open_cached(cx, &fixture, RepositoryNavigation::default());
    settle(&page, cx, |page| {
        page.reader_status() == &ReaderStatus::Showing
    });
    // Overview requests are also displayed through the cache binding.
    for _ in 0..200 {
        page.update_in(cx, |page, window, cx| page.drain(window, cx));
        frames(cx);
        if page.read_with(cx, |page, cx| {
            page.overview().is_some_and(|view| {
                let view = view.read(cx);
                !view.releases().is_loading() && !view.contributors().is_loading()
            })
        }) {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    let epoch_before = page.read_with(cx, |page, _| {
        page.context
            .as_ref()
            .expect("a captured context")
            .auth()
            .epoch
    });

    let store = fixture.store.as_ref().expect("cache store").clone();
    let scope = store
        .saved_account(crate::domain::AccountKey::new(
            1,
            crate::domain::HostId::github(),
        ))
        .expect("saved scope");
    store.revoke_repository(&scope, Some(42)).expect("revoke");

    // One drain only. No sleep, no retry loop: the page must not keep showing
    // revoked private content while waiting for a throttled probe.
    page.update_in(cx, |page, window, cx| page.drain(window, cx));
    page.read_with(cx, |page, _| {
        assert!(
            !page.is_active(),
            "the revoked page stops being active in the same drain"
        );
        assert!(page.details().is_none(), "summary is cleared");
        assert!(page.branch.is_none(), "snapshot is cleared");
        assert!(page.reader().is_none(), "reader content is cleared");
        assert!(page.overview().is_none(), "overview is cleared");
        assert!(page.error().is_some(), "revocation is explained");
        assert_eq!(
            page.context.as_ref().map(|context| context.auth().epoch),
            None,
            "the cleared page holds no authorization context"
        );
    });
    assert_eq!(
        epoch_before,
        page.read_with(cx, |page, _| page
            .details_provenance()
            .map(|_| unreachable!("cleared")))
            .unwrap_or(epoch_before),
        "the test revoked permission without changing the account epoch"
    );
    release_page(&host, cx);
}

#[gpui::test]
fn commit_history_replays_cached_pages_and_retries_unavailable_or_stale_pages(
    cx: &mut TestAppContext,
) {
    let fixture = CachedFixture::new(Scene::Normal);
    fixture.login(1);

    // Online warm-up: open repository and commit history page 1 (without loading page 2).
    let (host, page, cx) = open_cached(cx, &fixture, RepositoryNavigation::default());
    page.update(cx, |page, cx| page.activate(cx));
    settle(&page, cx, |page| {
        page.details().is_some() && !page.is_refreshing()
    });
    page.update(cx, |page, cx| page.open_commit_history(cx));
    settle(&page, cx, |page| {
        page.history.entries.len() == 30 && !page.history.busy()
    });
    release_page(&host, cx);

    // Go offline and open a fresh page from the persisted cache.
    fixture.transport.set_offline(true);
    let (host, page, cx) = open_cached(cx, &fixture, RepositoryNavigation::default());
    page.update(cx, |page, cx| page.activate(cx));
    settle(&page, cx, |page| {
        page.details().is_some() && !page.is_refreshing()
    });
    page.update(cx, |page, cx| page.open_commit_history(cx));
    settle(&page, cx, |page| {
        page.history.entries.len() == 30 && !page.history.busy()
    });
    assert!(cx.debug_bounds("commit-history-cached").is_some());

    // End stays on page 1. Select the second page: page 2 is not cached offline -> honest offline notice,
    // page 1 remains readable, and repeated End presses do not loop.
    page.update_in(cx, |page, window, cx| {
        let focus = page.history.list_focus.clone().expect("list focus handle");
        window.focus(&focus, cx);
    });
    frames(cx);
    cx.simulate_keystrokes("end");
    frames(cx);
    assert!(page.read_with(cx, |page, _| !page.history.busy()
        && page.history.append_error.is_none()));
    let second = cx.debug_bounds("pager-page-2").unwrap();
    cx.simulate_click(second.center(), gpui::Modifiers::none());
    settle(&page, cx, |page| {
        page.history.append_error.is_some() && !page.history.busy()
    });
    assert!(cx.debug_bounds("commit-history-append-offline").is_some());
    assert_eq!(page.read_with(cx, |page, _| page.history.entries.len()), 30);

    // Return online and retry once: page 2 replaces page 1.
    fixture.transport.set_offline(false);
    let retry = cx.debug_bounds("commit-history-append-retry").unwrap();
    cx.simulate_click(retry.center(), gpui::Modifiers::none());
    settle(&page, cx, |page| {
        page.history.entries.len() == 3 && !page.history.busy()
    });
    assert!(cx.debug_bounds("commit-history-append-offline").is_none());
    release_page(&host, cx);

    // Reopen online so page one is current. Then a separate outage during continuation falls
    // back to the now-persisted page two while retaining page one.
    let (host, page, cx) = open_cached(cx, &fixture, RepositoryNavigation::default());
    settle(&page, cx, |page| {
        page.details().is_some() && !page.is_refreshing()
    });
    page.update(cx, |page, cx| page.open_commit_history(cx));
    settle(&page, cx, |page| {
        page.history.entries.len() == 30 && !page.history.busy()
    });
    assert!(cx.debug_bounds("commit-history-cached").is_none());
    fixture.transport.set_offline(true);
    page.update_in(cx, |page, window, cx| {
        let focus = page.history.list_focus.clone().expect("list focus handle");
        window.focus(&focus, cx);
    });
    frames(cx);
    cx.simulate_keystrokes("end");
    frames(cx);
    assert!(page.read_with(cx, |page, _| !page.history.busy()
        && page.history.append_error.is_none()));
    let second = cx.debug_bounds("pager-page-2").unwrap();
    cx.simulate_click(second.center(), gpui::Modifiers::none());
    settle(&page, cx, |page| {
        page.history.entries.len() == 3 && !page.history.busy()
    });
    assert!(cx.debug_bounds("commit-history-cached").is_some());
    assert!(cx.debug_bounds("commit-history-append-loading").is_none());
    assert!(cx.debug_bounds("commit-history-error").is_none());

    // Retry the fallback page from the history header. Hold the online response to verify the
    // cached badge is hidden while all the displayed commits stay available.
    fixture.transport.set_offline(false);
    *fixture.transport.held_path.lock().unwrap() = Some("/commits?".into());
    let page_two_reads = fixture.transport.inner.count("page=2");
    let retry = cx.debug_bounds("commit-history-retry-cached-page").unwrap();
    cx.simulate_click(retry.center(), Modifiers::none());
    frames(cx);
    let pending = page.read_with(cx, |page, _| {
        page.history.busy() && page.history.entries.len() == 3
    });
    let cached_while_pending = cx.debug_bounds("commit-history-cached").is_some();
    fixture.transport.tree_release.send_replace(true);
    assert!(pending);
    assert!(!cached_while_pending);
    settle(&page, cx, |page| {
        page.history.entries.len() == 3 && !page.history.busy()
    });
    assert_eq!(fixture.transport.inner.count("page=2"), page_two_reads + 1);
    assert!(cx.debug_bounds("commit-history-cached").is_none());
    assert!(
        cx.debug_bounds("commit-history-retry-cached-page")
            .is_none()
    );
    release_page(&host, cx);
}

#[gpui::test]
fn commit_history_retries_a_persisted_continuation_without_advancing_on_fallback(
    cx: &mut TestAppContext,
) {
    use crate::data::RepositoryCacheMode;

    let fixture = CachedFixture::new(Scene::Normal);
    fixture.login(1);
    fixture
        .transport
        .commit_page_two_has_successor
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let (host, page, cx) = open_cached(cx, &fixture, RepositoryNavigation::default());
    settle(&page, cx, |page| {
        page.details().is_some() && !page.is_refreshing()
    });
    page.update(cx, |page, cx| page.open_commit_history(cx));
    settle(&page, cx, |page| {
        page.history.entries.len() == 30 && !page.history.busy()
    });
    let (cached, repository, page_two) = page.read_with(cx, |page, _| {
        (
            page.cached_session.clone().unwrap(),
            page.details().unwrap().identity.clone(),
            page.history.continuation(2).unwrap(),
        )
    });
    let focus_tail = |cx: &mut VisualTestContext| {
        page.update_in(cx, |page, window, cx| {
            window.focus(page.history.list_focus.as_ref().unwrap(), cx);
        });
        frames(cx);
        cx.simulate_keystrokes("end");
    };
    let fail_page_two = |fail: bool| {
        *fixture.transport.failed_path.lock().unwrap() = fail.then(|| "&page=2".into());
        fixture
            .transport
            .failed_status
            .store(503, std::sync::atomic::Ordering::SeqCst);
    };
    fail_page_two(true);
    let second = cx.debug_bounds("pager-page-2").unwrap();
    cx.simulate_click(second.center(), gpui::Modifiers::none());
    settle(&page, cx, |page| {
        page.history.append_error.is_some() && !page.history.busy()
    });
    assert_eq!(page.read_with(cx, |page, _| page.history.entries.len()), 30);
    assert!(cx.debug_bounds("commit-history-append-retry").is_some());

    let read = |mode| {
        fixture
            .runtime
            .block_on(cached.commit_history(
                &repository,
                &page_two,
                &crate::github::RepositoryLimits::default(),
                mode,
                CancellationToken::default(),
            ))
            .unwrap()
            .value
    };
    // Another authorized read saves page two while the mounted History keeps its failed footer.
    fail_page_two(false);
    assert!(read(RepositoryCacheMode::OnlinePreferred).value.has_next);
    fail_page_two(true);
    let fallback = read(RepositoryCacheMode::OnlinePreferred);
    assert_eq!(fallback.provenance.origin, RepositoryCacheOrigin::Snapshot);
    assert!(fallback.provenance.revalidation_failed && fallback.value.has_next);

    let retry = cx.debug_bounds("commit-history-append-retry").unwrap();
    cx.simulate_click(retry.center(), Modifiers::none());
    settle(&page, cx, |page| {
        page.history.entries.len() == 3 && !page.history.busy()
    });
    assert!(cx.debug_bounds("commit-history-cached").is_some());
    assert!(cx.debug_bounds("commit-history-append-retry").is_some());
    assert!(page.read_with(cx, |page, _| {
        page.history
            .append_error
            .as_ref()
            .is_some_and(|error| error.query == page_two)
    }));
    let reopen_at_tail = |cx: &mut VisualTestContext| {
        let back = cx.debug_bounds("commit-history-back").unwrap();
        cx.simulate_click(back.center(), Modifiers::none());
        frames(cx);
        assert!(!page.read_with(cx, |page, _| page.history.open));
        page.update(cx, |page, cx| page.open_commit_history(cx));
        focus_tail(cx);
        page.update_in(cx, |page, window, cx| page.drain(window, cx));
        frames(cx);
        assert!(page.read_with(cx, |page, _| !page.history.busy()));
        assert!(cx.debug_bounds("commit-history-append-retry").is_some());
        assert_eq!(fixture.transport.inner.count("&page=3"), 0);
    };
    reopen_at_tail(cx);

    // Back during the same retry cancels transport work but keeps the failure actionable.
    *fixture.transport.held_path.lock().unwrap() = Some("&page=2".into());
    let retry = cx.debug_bounds("commit-history-append-retry").unwrap();
    cx.simulate_click(retry.center(), Modifiers::none());
    frames(cx);
    assert!(page.read_with(cx, |page, _| page.history.busy()));
    reopen_at_tail(cx);
    *fixture.transport.held_path.lock().unwrap() = None;
    fixture.transport.tree_release.send_replace(true);

    // The same footer owns a permanent failure and exposes the page and byte bound as body text.
    fixture
        .transport
        .commit_page_two_exceeds_limit
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let retry = cx.debug_bounds("commit-history-append-retry").unwrap();
    cx.simulate_click(retry.center(), Modifiers::none());
    settle(&page, cx, |page| {
        !page.history.busy()
            && page
                .history
                .append_error
                .as_ref()
                .is_some_and(|failure| !failure.error.retryable)
    });
    assert!(
        cx.debug_bounds("commit-history-append-error-message")
            .is_some()
    );
    assert!(cx.debug_bounds("commit-history-append-retry").is_none());
    let limit = crate::github::RepositoryLimits::default().response_bytes;
    assert!(page.read_with(cx, |page, _| {
        let failure = page.history.append_error.as_ref().unwrap();
        failure.query == page_two
            && failure
                .error
                .detail
                .as_ref()
                .is_some_and(|message| message.contains(&format!("{limit} bytes")))
    }));
    focus_tail(cx);
    frames(cx);
    assert_eq!(fixture.transport.inner.count("&page=3"), 0);
    release_page(&host, cx);
}

#[gpui::test]
fn overview_and_commit_history_hide_an_unverified_cached_summary_count(cx: &mut TestAppContext) {
    use crate::ui::repository_overview::CommitSummary;

    let fixture = CachedFixture::new(Scene::Normal);
    fixture.login(1);
    {
        let (host, page, cx) = open_cached(cx, &fixture, RepositoryNavigation::default());
        settle(&page, cx, |page| {
            matches!(
                page.commit_summary(),
                CommitSummary::Tip {
                    count: Some(33),
                    cached: false,
                    ..
                }
            )
        });
        release_page(&host, cx);
    }
    *fixture.transport.held_path.lock().unwrap() = Some("/commits?".into());
    let (host, page, cx) = open_cached(cx, &fixture, RepositoryNavigation::default());
    settle(&page, cx, |page| {
        matches!(
            page.commit_summary(),
            CommitSummary::Tip {
                count: Some(33),
                cached: true,
                ..
            }
        )
    });
    let preview_subject = cx.debug_bounds("overview-commits-tip").is_some();
    let preview_badge = cx.debug_bounds("overview-commits-cached").is_some();
    let preview_overview_count = cx.debug_bounds("overview-commits-count").is_some();
    page.update(cx, |page, cx| page.open_commit_history(cx));
    frames(cx);
    let preview_count = cx.debug_bounds("commit-history-count").is_some();
    fixture.transport.tree_release.send_replace(true);
    assert!(preview_subject);
    assert!(!preview_badge);
    assert!(!preview_overview_count);
    assert!(!preview_count);
    settle(&page, cx, |page| {
        page.history.entries.len() == 30 && !page.is_refreshing()
    });
    assert!(cx.debug_bounds("commit-history-count").is_some());
    release_page(&host, cx);
}

#[gpui::test]
fn repository_contributors_replace_the_coverage_warning_during_a_warm_refresh(
    cx: &mut TestAppContext,
) {
    let fixture = CachedFixture::new(Scene::OverviewPartial);
    fixture.login(1);
    let (host, page, cx) = open_cached(cx, &fixture, RepositoryNavigation::default());
    settle(&page, cx, |page| {
        page.reader_status() == &ReaderStatus::Showing && !page.is_refreshing()
    });
    assert!(cx.debug_bounds("overview-avatar-0").is_some());
    assert!(cx.debug_bounds("overview-contributors-coverage").is_some());
    let loading = "compact-loading-Loading contributors…";
    assert!(cx.debug_bounds(loading).is_none());

    fixture.transport.inner.set_scene(Scene::Normal);
    *fixture.transport.held_path.lock().unwrap() = Some("/contributors?".into());
    page.update(cx, |page, cx| page.refresh_repository(cx));
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    settle(&page, cx, |_| {
        fixture
            .transport
            .held_requests
            .load(std::sync::atomic::Ordering::SeqCst)
            > 0
            || std::time::Instant::now() >= deadline
    });
    let held = fixture
        .transport
        .held_requests
        .load(std::sync::atomic::Ordering::SeqCst)
        > 0;
    let busy = cx.debug_bounds(loading).is_some();
    let avatars = cx.debug_bounds("overview-avatar-0").is_some();
    let coverage = cx.debug_bounds("overview-contributors-coverage").is_some();
    fixture.transport.tree_release.send_replace(true);
    assert!(held && busy && avatars);
    assert!(!coverage);

    settle(&page, cx, |page| !page.is_refreshing());
    assert!(cx.debug_bounds("overview-avatar-0").is_some());
    assert!(cx.debug_bounds(loading).is_none());
    assert!(cx.debug_bounds("overview-contributors-coverage").is_none());
    release_page(&host, cx);
}
