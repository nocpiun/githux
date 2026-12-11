//! A reusable, real-data repository browsing page.
//!
//! The page owns one browsing generation at a time: a verified
//! [`RepositorySession`] captured from the host's [`AccountService`], the
//! repository summary, the branch list, one fixed-commit snapshot, the lazily
//! expanded directory tree and the reader showing the README or a selected file.
//!
//! ## Integration boundary
//!
//! ```ignore
//! let services = RepositoryPageServices::new(accounts.clone(), executor.clone());
//! let page = cx.new(|cx| {
//!     let mut page = RepositoryPage::new(services, locator, saved_navigation, window, cx);
//!     page.activate(cx);          // opens a fresh, verified repository session
//!     page
//! });
//! // Teardown: `deactivate` cancels reads and keeps navigation intent;
//! // `rebind(new_services)` restores that intent under new authorization.
//! ```
//!
//! The host supplies only capabilities that already exist: `Arc<AccountService>`,
//! `Arc<BackgroundExecutor>` and a `RepositoryLocator`. The page never opens a
//! database, reads a credential or fetches a PAT itself; every read goes through
//! `AccountService::repo_service()`.
//!
//! The page is mounted by the product Shell and is also exercised by its standalone preview/test
//! assembly. Its public lifecycle/accessor surface is intentionally wider than the one Shell path
//! (for embedders and the suite); the allowance is scoped to this module rather than the crate.
//!
//! ## Publication
//!
//! Every background result is checked before it can change anything: the page
//! generation, the captured authorization context, the fixed commit, and the
//! resource identity the result belongs to. A stale success and a stale error
//! are discarded the same way, so switching branch, account (A→B→A), replacing
//! the PAT or hiding the page can never paste an old result over a new one.

#![allow(dead_code)]

mod dependents;
mod extras;
mod history;
mod issues;
mod locator_index;
mod metadata;
mod navigation;
mod page_tabs;
mod pulls;
mod refresh;
mod releases;
#[cfg(test)]
mod tests;
mod view;

use page_tabs::RepositoryTab;

use std::collections::{BTreeSet, VecDeque};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui::{
    App, Context, Entity, FocusHandle, Focusable, InteractiveElement, IntoElement, KeyDownEvent,
    ParentElement, Render, Styled, Subscription, Task, UniformListScrollHandle, WeakEntity, Window,
    div, prelude::*,
};
use tokio::sync::watch;

use crate::content::PreparedContent;
use crate::data::reader_images::RepositoryImageService;
use crate::data::repository_actions::RepositoryActionService;
use crate::data::{
    AccountCache, AccountService, CachedRepositorySession, RepositoryCacheError,
    RepositoryCacheMode, RepositoryCacheOrigin, RepositoryCacheProvenance, RepositoryReadContext,
    RepositorySession, Scoped,
};
use crate::domain::blob::{BlobIdentity, BlobLimits};
use crate::domain::repo::RepoVisibility;
use crate::domain::repository::{
    BranchesOutcome, DirectoryTree, DynamicRef, ObjectSha, RepoSnapshot, RepositoryDetails,
    RepositoryError, RepositoryIdentity, RepositoryLocator, RevisionSpec, SnapshotDirectory,
    TreeEntryKind,
};
use crate::domain::repository_actions::{RepositoryActionError, StarActionOutcome, StarredState};
use crate::github::RepositoryLimits;
use crate::network::cancel::{CancellationToken, CancellationTokenSource};
use crate::network::executor::BackgroundExecutor;
use crate::network::reader_images::{ExternalImageBytes, ReqwestExternalImages};
use crate::storage::cache::{CacheAuthorization, CacheScope, CacheStore};
use crate::ui::reader::{
    DocumentKind, ImageLimits, ImageProvider, LinkTarget, ReaderAction, ReaderView,
};

use navigation::{BranchChoice, RowState, TreeModel, branch_choice};
pub use navigation::{PageError, ReadmeState, RepositoryNavigation, TreeRow, TreeRowKind};

/// Width of the bounded file tree column.
pub const TREE_WIDTH: f32 = 268.0;

/// Height of one file-tree row.
pub const TREE_ROW_HEIGHT: f32 = 26.0;

/// One cache-authorization slot per resource this page displays itself. Each
/// slot keeps the token captured before that resource's read, so invalidating
/// one resource (an explicit repository revocation) cannot be masked by another
/// resource's later, still-valid token. The overview keeps its own token inside
/// `extras.rs` and is checked there.
const AUTH_SLOTS: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AuthSlot {
    Repository = 0,
    Branches = 1,
    Revision = 2,
    Content = 3,
}

impl AuthSlot {
    fn index(self) -> usize {
        self as usize
    }
}

/// The capabilities a host injects. They are the only way this page reaches
/// GitHub; nothing here opens storage or credentials on its own.
#[derive(Clone)]
pub struct RepositoryPageServices {
    accounts: Arc<AccountService>,
    executor: Arc<BackgroundExecutor>,
    limits: PageLimits,
    external_images: Option<Arc<dyn ExternalImageBytes>>,
    image_limits: ImageLimits,
}

/// Engineering limits, overridable by tests and previews.
#[derive(Clone, Debug, Default)]
pub struct PageLimits {
    pub repository: RepositoryLimits,
    pub blob: BlobLimits,
}

impl RepositoryPageServices {
    pub fn new(accounts: Arc<AccountService>, executor: Arc<BackgroundExecutor>) -> Self {
        Self {
            accounts,
            executor,
            limits: PageLimits::default(),
            external_images: None,
            image_limits: ImageLimits::default(),
        }
    }

    pub fn with_limits(mut self, limits: PageLimits) -> Self {
        self.limits = limits;
        self
    }

    pub fn with_external_images(mut self, external: Arc<dyn ExternalImageBytes>) -> Self {
        self.external_images = Some(external);
        self
    }

    pub fn with_image_limits(mut self, limits: ImageLimits) -> Self {
        self.image_limits = limits;
        self
    }

    pub fn accounts(&self) -> &Arc<AccountService> {
        &self.accounts
    }
}

/// What the page asks the host to do on its behalf.
#[derive(Clone, Debug, PartialEq)]
pub enum PageAction {
    StarRequested {
        binding: crate::ui::repository_overview::OverviewBinding,
    },
    ForkRequested {
        binding: crate::ui::repository_overview::OverviewBinding,
    },
    /// Validated repository-scoped contributor navigation.
    Overview(crate::ui::repository_overview::OverviewAction),
    /// Open a numbered issue using the verified repository and account.
    OpenIssue {
        context: RepositoryReadContext,
        locator: RepositoryLocator,
        number: u64,
    },
    /// Open a numbered pull request of this repository. Carries the identity and
    /// account context it was listed under, because a PR number is only unique
    /// inside one repository.
    OpenPullRequest {
        context: RepositoryReadContext,
        locator: RepositoryLocator,
        number: u64,
    },
    /// Open the profile of a work-item author under the captured account.
    OpenWorkItemAuthor {
        context: RepositoryReadContext,
        login: String,
    },
    OpenWorkReference {
        context: RepositoryReadContext,
        locator: crate::domain::issue_detail::IssueLocator,
    },
    /// An absolute `http(s)` URL the user pressed. The page never opens it.
    OpenExternal(String),
    /// A repository link that this page generation did not follow.
    LinkNotFollowed { path: String, reason: String },
}

pub type OnPageAction = Rc<dyn Fn(PageAction, &mut Window, &mut App)>;

/// Which document the reader shows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Selection {
    /// The repository's README at the fixed commit, as identified by the
    /// descriptor's own path (root, `docs/`, `.github/`, …).
    #[default]
    Readme,
    /// A file at the fixed commit.
    File(String),
}

impl Selection {
    pub fn path(&self) -> Option<&str> {
        match self {
            Self::Readme => None,
            Self::File(path) => Some(path),
        }
    }
}

/// The reader's current presentation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReaderStatus {
    /// A content request is in flight.
    Loading,
    /// A [`ReaderView`] is on screen.
    Showing,
    /// A complete empty root tree proved there is no README.
    NoReadme,
    /// A 404 that cannot distinguish absence from lost visibility.
    ReadmeUncertain,
    /// README discovery failed.
    ReadmeUnavailable(PageError),
    /// The selected path is not a readable file at this commit.
    SelectionUnavailable { reason: String },
    /// Reading the selected document failed.
    ContentFailed(PageError),
}

impl ReaderStatus {
    pub fn tag(&self) -> &'static str {
        match self {
            Self::Loading => "loading",
            Self::Showing => "showing",
            Self::NoReadme => "no-readme",
            Self::ReadmeUncertain => "readme-uncertain",
            Self::ReadmeUnavailable(_) => "readme-unavailable",
            Self::SelectionUnavailable { .. } => "selection-unavailable",
            Self::ContentFailed(_) => "content-failed",
        }
    }
}

/// The current account's observed starred state and its independent UI phase.
#[derive(Clone, Debug, Default)]
pub struct StarState {
    observed: Option<StarredState>,
    phase: StarPhase,
}

#[derive(Clone, Debug, Default)]
enum StarPhase {
    #[default]
    Idle,
    Loading,
    Ready,
    Writing {
        desired: StarredState,
    },
    Failed {
        message: String,
    },
}

struct StarWork {
    service: RepositoryActionService,
    work: Work,
    binding: crate::ui::repository_overview::OverviewBinding,
    request: u64,
}

#[derive(Clone, Copy)]
enum StarSubmission {
    Observe,
    Write(StarredState),
}

struct StarReply {
    binding: crate::ui::repository_overview::OverviewBinding,
    context: RepositoryReadContext,
    request: u64,
    body: StarReplyBody,
}

enum StarReplyBody {
    Changed(Box<Result<StarActionOutcome, RepositoryActionError>>),
}

/// One fixed-commit browsing snapshot plus its lazily loaded tree.
struct BranchState {
    name: String,
    snapshot: RepoSnapshot,
    snapshot_provenance: Option<RepositoryCacheProvenance>,
    tree: TreeModel,
    readme: ReadmeState,
}

impl BranchState {
    fn commit(&self) -> &ObjectSha {
        self.snapshot.commit()
    }
}

/// RAII guard for one non-preliminary background job owned by a [`Work`] instance.
///
/// Carried from `spawn_job` through the Tokio task into [`Message`] and dropped only after
/// `apply` finishes (after any chained follow-up jobs like Branches, Revision, Replacement or
/// Overview have already been spawned), so `is_refreshing()` never transiently drops to false
/// between chained stages.
struct InFlightJob(Arc<std::sync::atomic::AtomicUsize>);

impl Drop for InFlightJob {
    fn drop(&mut self) {
        self.0.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
    }
}

/// One browsing generation's in-flight work.
struct Work {
    token: CancellationToken,
    source: CancellationTokenSource,
    in_flight: Arc<std::sync::atomic::AtomicUsize>,
}

impl Work {
    fn new() -> Self {
        let (token, source) = CancellationToken::new();
        Self {
            token,
            source,
            in_flight: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        }
    }

    fn token(&self) -> CancellationToken {
        self.token.clone()
    }

    fn track_job(&self) -> InFlightJob {
        self.in_flight
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        InFlightJob(self.in_flight.clone())
    }

    fn has_in_flight(&self) -> bool {
        self.in_flight.load(std::sync::atomic::Ordering::Acquire) > 0
    }
}

/// A background result. Every message carries the page generation, the
/// authorization context captured when the request started and the shared
/// [`CacheAuthorization`] captured before its read.
struct Message {
    generation: u64,
    branch_request: u64,
    /// In-process cache invalidation token captured before the read. Once a
    /// revocation/PAT replacement/rejection invalidates it, it never becomes
    /// valid again, so a reply that finished before that event cannot be applied
    /// afterwards even if a later read restored access.
    authorization: Option<CacheAuthorization>,
    context: RepositoryReadContext,
    /// A cache-first observation published while the online chain is still running. It may fill an
    /// empty page but never ends or overrides the online read that owns the same resource.
    preliminary: bool,
    body: Body,
    _in_flight: Option<InFlightJob>,
}

enum Body {
    Repository {
        result: Result<(RepositoryDetails, Option<RepositoryCacheProvenance>), PageError>,
        star_write_generation: u64,
    },
    Branches(Result<(BranchesOutcome, Option<RepositoryCacheProvenance>), PageError>),
    Revision {
        branch: String,
        request: u64,
        result: Result<(RepoSnapshot, Option<RepositoryCacheProvenance>), PageError>,
    },
    Root {
        branch: String,
        commit: ObjectSha,
        result: Result<DirectoryTree, PageError>,
    },
    Readme {
        branch: String,
        commit: ObjectSha,
        result: Result<ReadmeState, PageError>,
    },
    Directory {
        branch: String,
        commit: ObjectSha,
        path: String,
        mode: RepositoryCacheMode,
        result: Result<DirectoryTree, PageError>,
    },
    Content(ContentReply),
    /// One complete cache-first read of the repository entry: summary, branch list, fixed revision,
    /// root tree, README discovery and the initial document. Published as a single message so the
    /// header, tree and reader can never disagree about which commit they describe.
    Snapshot(Box<SnapshotBundle>),
    Replacement(Box<ReplacementReply>),
}

struct ReplacementReply {
    branch: String,
    target: refresh::Target,
    selection_request: u64,
    result: Result<refresh::Replacement, PageError>,
}

/// Everything one cache-first read found, or nothing where the snapshot could not answer.
///
/// All fields come from the same persisted account partition and the same fixed commit, so the
/// header, tree and reader can never describe different versions. A missing field means "the
/// snapshot cannot answer this", which leaves that part of the page to the online chain.
#[derive(Default)]
struct SnapshotBundle {
    details: Option<(RepositoryDetails, RepositoryCacheProvenance)>,
    branches: Option<(BranchesOutcome, RepositoryCacheProvenance)>,
    branch: Option<String>,
    snapshot: Option<(RepoSnapshot, RepositoryCacheProvenance)>,
    root: Option<DirectoryTree>,
    /// Directories below the root that were read to resolve a saved nested file selection.
    children: Vec<DirectoryTree>,
    readme: Option<ReadmeState>,
    /// The document the saved navigation pointed at, already prepared for the reader.
    content: Option<PreparedContent>,
    selection: Selection,
}

impl SnapshotBundle {
    fn empty() -> Self {
        Self::default()
    }
}

/// The tree index of an ordinary file named `name` (`None` when it is not one).
fn file_entry(tree: &DirectoryTree, name: &str) -> Option<usize> {
    tree.entries.iter().position(|entry| {
        entry.path.as_str() == name && matches!(entry.kind, TreeEntryKind::File { .. })
    })
}

/// One content reply, bundled so the publication check reads as one step.
struct ContentReply {
    branch: String,
    commit: ObjectSha,
    role: Role,
    selection_request: u64,
    path: String,
    result: Result<PreparedContent, PageError>,
}

/// Which document a content request answers.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Role {
    Readme,
    File(String),
}

impl Role {
    fn matches(&self, selection: &Selection) -> bool {
        match (self, selection) {
            (Self::Readme, Selection::Readme) => true,
            (Self::File(role), Selection::File(path)) => role == path,
            _ => false,
        }
    }
}

/// One progress mark per read: which control draws the active list's in-flight work.
#[derive(Clone, Copy)]
struct ListProgress {
    /// The Shell's explicit refresh started this read, so its toolbar reports it.
    from_toolbar: bool,
}

/// The page view.
/// A settled repository-summary failure, kept separately from Code's own `PageError` writes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct RepositorySummaryFailure {
    pub title: String,
    pub retryable: bool,
}

pub struct RepositoryPage {
    services: RepositoryPageServices,
    extras: extras::Extras,
    releases: releases::State,
    locator: RepositoryLocator,
    generation: u64,
    session: Option<RepositorySession>,
    cached_session: Option<CachedRepositorySession>,
    cache_binding: Option<AccountCache>,
    context: Option<RepositoryReadContext>,
    work: Option<Work>,
    /// Navigation intent: branch, selected path and expanded directories. This
    /// is the only thing a host is expected to save, and the only thing a
    /// rebind keeps.
    intent: RepositoryNavigation,
    details: Option<RepositoryDetails>,
    details_provenance: Option<RepositoryCacheProvenance>,
    /// Current activation's summary, branch-list and code-snapshot request failures.
    cache_failures: [bool; 3],
    /// The last *settled* repository-summary failure. Releases uses this — not the shared
    /// `error`, which Code also writes for its own selection failures — to offer its parent
    /// retry. It outlives a replacement read: only an actual success clears it and only an actual
    /// failure replaces it, so interrupting that read (for example by switching Code's branch)
    /// reveals the same failure instead of losing the only Retry.
    repository_summary_error: Option<RepositorySummaryFailure>,
    /// Whether the replacement summary read that would settle `repository_summary_error` is
    /// actually in flight. A cancelled job is dropped with its `Work`, so `stop_work` clears this
    /// together with the cancelled request.
    repository_summary_pending: bool,
    /// This summary read exists only to re-settle the repository identity after a branch switch
    /// interrupted it. Its success resumes Releases instead of re-opening the Overview sections
    /// the switch already settled.
    repository_summary_resumes_releases: bool,
    /// The branch a switch selected while that identity check was still running. Its revision
    /// read is deferred to one continuation owned by the settled summary.
    pending_branch: Option<String>,
    /// That continuation already owns the explicit branch resolution, so a branch-list reply may
    /// only update the picker instead of starting a second revision read.
    branch_owned_by_summary: bool,
    /// A Code Retry is revalidating the summary. Its settled result must resolve the branch even
    /// when no explicit `pending_branch` was claimed, so the Code pane leaves its loader.
    code_retry_pending: bool,
    /// The pending summary read was started by the Releases parent Retry. Only that action may
    /// replay its snapshot when a branch switch interrupts it; a Code/refresh Retry must instead
    /// re-verify so it can recover online.
    releases_retry_pending: bool,
    /// Set while the current summary only replayed its authorized snapshot. Every dependent read
    /// then stays on snapshots until a later summary is genuinely verified online.
    repository_reads_snapshot_only: bool,
    /// This generation's repository summary was verified against the network. Code follow-ups
    /// (root/README recovery, expansions, documents) belong to that same verified identity even
    /// when the ref itself could only fall back to its cached commit.
    summary_verified_online: bool,
    shell_refresh: bool,
    branches: Option<BranchesOutcome>,
    branches_provenance: Option<RepositoryCacheProvenance>,
    branches_error: Option<PageError>,
    /// True while the displayed branch/tree/reader came from the cache-first bundle and the online
    /// chain has not yet re-resolved that branch. It makes the online chain replace the snapshot
    /// (instead of treating it as an already-loaded branch) exactly once.
    snapshot_preliminary: bool,
    /// True once this generation resolved its revision from the network. Reads the user starts
    /// afterwards (expanding a directory, opening a file) then prefer the network even if the
    /// summary or branch list was still served from the cache, so a cache-phase "not cached" result
    /// cannot stick after the commit is verified.
    online_verified: bool,
    branch: Option<BranchState>,
    /// A different commit being prepared while the displayed fixed snapshot stays usable.
    replacement: Option<(String, refresh::Target)>,
    /// Monotonic identity of the newest branch resolution. A → B → A shares the
    /// page generation, so a branch name alone cannot tell an older A reply from
    /// the current one; this does.
    branch_request: u64,
    branches_loading: bool,
    selection_request: u64,
    pending_content: Option<BlobIdentity>,
    selection: Selection,
    /// The README's own descriptor path, once discovery found one.
    readme_path: Option<String>,
    reader: Option<Entity<ReaderView>>,
    reader_status: ReaderStatus,
    /// A page-level failure (repository summary, branch list, revision).
    error: Option<PageError>,
    /// The in-page content tab.
    tab: RepositoryTab,
    issues: issues::Issues,
    pulls: pulls::Pulls,
    history: history::History,
    commit_overview: history::CommitOverview,
    /// True while a browsing generation is running.
    active: bool,
    /// Set while the Shell's explicit refresh pass starts its page reads, so those reads can
    /// report in the toolbar that asked for them instead of in the list controls.
    refresh_pass_running: bool,
    numbered_prefetch_suspended: bool,
    /// Set when authorization changed under a running generation.
    authorization_lost: bool,
    /// Shared in-process invalidation tokens retained for the data currently on
    /// screen, one per displayed resource (summary, branches, revision, reader
    /// content, overview/counts). Checking them is a lock-free atomic load, so
    /// render and the receiver beat never touch SQLite or the store's state
    /// mutex. A slot is only replaced by a reply that already passed its own
    /// carried-token check, so an older displayed value can never be
    /// re-authorized by a newer reply's token.
    displayed_authorizations: [Option<CacheAuthorization>; AUTH_SLOTS],
    tree_scroll: UniformListScrollHandle,
    tree_motion: crate::ui::scroll::Motion<gpui::ScrollHandle>,
    tree_bars: crate::ui::scroll::Bars,
    /// Flattened visible rows, rebuilt only when the tree or expansion changes.
    rows: Rc<Vec<TreeRow>>,
    rows_dirty: bool,
    rows_capped: bool,
    /// The keyboard's row, as a stable path rather than an index.
    cursor: Option<String>,
    tree_focus: FocusHandle,
    star_focus: FocusHandle,
    fork_focus: FocusHandle,
    /// Only Star is implemented. Fork deliberately has a separate, false
    /// capability so enabling Star can never accidentally enable Fork.
    mutations_enabled: bool,
    fork_mutations_enabled: bool,
    star: StarState,
    star_work: Option<StarWork>,
    star_request: u64,
    /// Monotonic user-write intent. A repository summary captured before this
    /// changes cannot replace the post-write authoritative summary.
    star_write_generation: u64,
    star_inbox: Arc<Mutex<VecDeque<StarReply>>>,
    clock: std::time::Instant,
    /// The shared active-tab band of this page's content tabs.
    tab_underline: crate::ui::tab_underline::TabUnderline,
    /// One tab stop per content tab, kept here so keyboard focus survives re-renders.
    tab_focus: Vec<FocusHandle>,
    /// The page's own measured width, used only to pick the compact branch control. Zero until the
    /// first layout reports it, at which point the viewport width stands in.
    width: f32,
    #[cfg(test)]
    pinned_clock: Option<u64>,
    _window_activation: Subscription,
    inbox: Arc<Mutex<VecDeque<Message>>>,
    alive: Arc<watch::Sender<bool>>,
    receiver: Option<Task<()>>,
    on_action: Option<OnPageAction>,
}

impl RepositoryPage {
    /// Builds an inactive page. Call [`RepositoryPage::activate`] once the host
    /// is ready for the page to read.
    pub fn new(
        services: RepositoryPageServices,
        locator: RepositoryLocator,
        intent: RepositoryNavigation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (alive, _) = watch::channel(true);
        let inbox = Arc::new(Mutex::new(VecDeque::new()));
        let tree_scroll = UniformListScrollHandle::new();
        let base = tree_scroll.0.borrow().base_handle.clone();
        let mut page = Self {
            services,
            extras: extras::Extras::default(),
            releases: releases::State::default(),
            locator,
            generation: 0,
            session: None,
            cached_session: None,
            cache_binding: None,
            context: None,
            work: None,
            selection: match &intent.path {
                Some(path) => Selection::File(path.clone()),
                None => Selection::Readme,
            },
            intent,
            details: None,
            details_provenance: None,
            cache_failures: [false; 3],
            repository_summary_error: None,
            repository_summary_pending: false,
            repository_summary_resumes_releases: false,
            pending_branch: None,
            branch_owned_by_summary: false,
            code_retry_pending: false,
            releases_retry_pending: false,
            repository_reads_snapshot_only: false,
            summary_verified_online: false,
            shell_refresh: false,
            branches: None,
            branches_provenance: None,
            branches_error: None,
            snapshot_preliminary: false,
            branch: None,
            replacement: None,
            branch_request: 0,
            online_verified: false,
            branches_loading: false,
            selection_request: 0,
            pending_content: None,
            readme_path: None,
            reader: None,
            reader_status: ReaderStatus::Loading,
            error: None,
            tab: RepositoryTab::Code,
            issues: issues::Issues::new(cx.focus_handle().tab_stop(true)),
            pulls: pulls::Pulls::new(cx.focus_handle().tab_stop(true)),
            history: history::History::default(),
            commit_overview: history::CommitOverview::default(),
            active: false,
            refresh_pass_running: false,
            numbered_prefetch_suspended: false,
            authorization_lost: false,
            displayed_authorizations: Default::default(),
            tree_scroll,
            tree_motion: crate::ui::scroll::Motion::new(base),
            tree_bars: crate::ui::scroll::Bars::new(),
            rows: Rc::new(Vec::new()),
            rows_dirty: false,
            rows_capped: false,
            cursor: None,
            tree_focus: cx.focus_handle().tab_stop(true),
            star_focus: cx.focus_handle().tab_stop(true),
            fork_focus: cx.focus_handle().tab_stop(true),
            mutations_enabled: true,
            fork_mutations_enabled: false,
            star: StarState::default(),
            star_work: None,
            star_request: 0,
            star_write_generation: 0,
            star_inbox: Arc::new(Mutex::new(VecDeque::new())),
            clock: std::time::Instant::now(),
            tab_underline: crate::ui::tab_underline::TabUnderline::new(),
            tab_focus: RepositoryTab::ALL
                .iter()
                .map(|_| cx.focus_handle().tab_stop(true))
                .collect(),
            width: 0.0,
            #[cfg(test)]
            pinned_clock: None,
            _window_activation: cx.observe_window_activation(window, |page, window, cx| {
                if !window.is_window_active() {
                    page.cancel_scroll(cx);
                }
            }),
            inbox: inbox.clone(),
            alive: Arc::new(alive),
            receiver: None,
            on_action: None,
        };
        page.start_receiver(cx);
        page
    }

    /// The navigation intent a host may save and restore.
    pub fn navigation(&self) -> RepositoryNavigation {
        self.intent.clone()
    }

    /// Takes page actions (external links and unfollowed repository links).
    pub fn on_action(&mut self, handler: OnPageAction) {
        self.on_action = Some(handler);
    }

    /// Controls only the real Star capability, used by focused component tests.
    /// Fork remains disabled and has its own independent capability bit.
    pub fn enable_mutations(&mut self, enabled: bool) {
        self.mutations_enabled = enabled;
    }

    pub fn mutations_enabled(&self) -> bool {
        self.mutations_enabled
    }

    pub fn fork_mutations_enabled(&self) -> bool {
        self.fork_mutations_enabled
    }

    pub fn starred_state(&self) -> Option<StarredState> {
        self.star.observed
    }

    pub fn star_is_busy(&self) -> bool {
        matches!(
            self.star.phase,
            StarPhase::Loading | StarPhase::Writing { .. }
        )
    }

    /// Whether a browsing generation is running.
    pub fn is_active(&self) -> bool {
        self.active
    }

    /// Closes any retained cache store / session handles so dropping or
    /// deactivating the page leaves no open references to the cache directory.
    pub fn release_cache(&mut self) {
        self.cached_session = None;
        self.cache_binding = None;
    }

    /// Starts (or restarts) reading under a freshly captured session.
    ///
    /// A new session is always created; a saved branch or file is restored
    /// against that new authorization and re-resolved to a fixed commit.
    pub fn activate(&mut self, cx: &mut Context<Self>) {
        self.stop_star();
        self.extras.stop();
        self.branches_loading = false;
        self.cancel_reader_interactions(cx);
        self.stop_work();
        self.pending_content = None;
        self.selection_request = self.selection_request.wrapping_add(1);
        self.generation = self.generation.wrapping_add(1);
        // A fresh activation is a new authorization and repository binding, so
        // every retained cache-authorization token belongs to the old generation.
        self.reset_authorization();
        self.authorization_lost = false;
        // Clear every authorization-bound value *before* capturing a session:
        // acquiring one can fail (for example the active account was removed),
        // and the previous account's summary/tree/reader must not survive that
        // early return.
        self.active = false;
        self.session = None;
        self.cached_session = None;
        self.cache_binding = None;
        self.context = None;
        self.details = None;
        self.details_provenance = None;
        self.branches = None;
        self.branches_provenance = None;
        self.branches_error = None;
        self.snapshot_preliminary = false;
        self.online_verified = false;
        self.branch = None;
        self.reader = None;
        self.readme_path = None;
        self.reader_status = ReaderStatus::Loading;
        self.repository_summary_error = None;
        self.repository_summary_pending = false;
        self.releases_retry_pending = false;
        self.repository_reads_snapshot_only = false;
        self.summary_verified_online = false;
        self.pending_branch = None;
        self.branch_owned_by_summary = false;
        self.cursor = None;
        self.invalidate_rows();
        let repo_service = self.services.accounts.repo_service();
        let session = match repo_service.session() {
            Ok(session) => session,
            Err(error) => {
                self.error = Some(PageError::from_repository(&error));
                cx.notify();
                return;
            }
        };
        let cache_binding = repo_service.cache(session.context());
        let cached_session = cache_binding.as_ref().and_then(|binding| {
            let (store, scope) = binding.clone().into_parts();
            CachedRepositorySession::new(session.clone(), store, scope).ok()
        });
        self.context = Some(session.context().clone());
        self.cache_binding = cache_binding;
        self.cached_session = cached_session;
        self.session = Some(session);
        self.active = true;
        self.error = None;
        self.work = Some(Work::new());
        self.spawn_snapshot();
        self.repository_summary_pending = true;
        self.spawn_job(Job::Repository {
            locator: self.locator.clone(),
            star_write_generation: self.star_write_generation,
            mode: RepositoryCacheMode::OnlinePreferred,
            hint: self.cache_hint(),
        });
        cx.notify();
    }

    /// Cancels in-flight work and keeps only navigation intent.
    ///
    /// Nothing that finishes later can replace the page's content, because the
    /// generation has already moved on.
    pub fn deactivate(&mut self, cx: &mut Context<Self>) {
        self.stop_star();
        self.extras.stop();
        self.cancel_reader_interactions(cx);
        if let Some(reader) = self.reader.take() {
            reader.update(cx, |reader, cx| {
                reader.set_image_provider(None, cx);
            });
        }
        self.stop_work();
        self.generation = self.generation.wrapping_add(1);
        self.reset_authorization();
        self.active = false;
        self.session = None;
        self.cached_session = None;
        self.cache_binding = None;
        self.context = None;
        if self.details.is_some() || self.error.is_some() || self.branch.is_some() {
            self.error = Some(PageError::deactivated());
        }
        cx.notify();
    }

    /// Suspend only background UI interactions for an ordinary workspace-tab switch. Valid,
    /// already verified content stays available; unlike `deactivate`, this is not an authorization
    /// invalidation and does not force a network re-read on reactivation.
    pub fn suspend(&mut self, cx: &mut Context<Self>) {
        self.numbered_prefetch_suspended = true;
        self.suspend_interactions(cx);
    }

    fn suspend_interactions(&mut self, cx: &mut Context<Self>) {
        self.suspend_issue_pages(cx);
        self.suspend_pull_pages(cx);
        self.releases.cancel_interactions(cx);
        self.history.cancel_interactions();
        self.cancel_scroll(cx);
        self.cancel_reader_interactions(cx);
    }

    pub(crate) fn resume_numbered_prefetch(&mut self, cx: &mut Context<Self>) {
        self.numbered_prefetch_suspended = false;
        self.plan_numbered_prefetch(cx);
    }

    fn plan_numbered_prefetch(&mut self, cx: &mut Context<Self>) {
        match self.tab {
            RepositoryTab::Issues => self.plan_issue_prefetch(),
            RepositoryTab::PullRequests => self.plan_pull_prefetch(cx),
            _ => {}
        }
    }

    /// Replaces the injected capabilities and re-reads the saved navigation
    /// under a new session.
    pub fn rebind(&mut self, services: RepositoryPageServices, cx: &mut Context<Self>) {
        self.stop_star();
        self.cancel_reader_interactions(cx);
        self.stop_work();
        self.generation = self.generation.wrapping_add(1);
        self.active = false;
        self.session = None;
        self.cached_session = None;
        self.cache_binding = None;
        self.context = None;
        // Data read under the previous authorization must not stay visible.
        self.details = None;
        self.details_provenance = None;
        self.branches = None;
        self.branches_provenance = None;
        self.branches_error = None;
        self.snapshot_preliminary = false;
        self.online_verified = false;
        self.branch = None;
        self.reader = None;
        self.readme_path = None;
        self.reader_status = ReaderStatus::Loading;
        self.error = None;
        self.repository_summary_error = None;
        self.repository_summary_pending = false;
        self.repository_reads_snapshot_only = false;
        self.summary_verified_online = false;
        self.pending_branch = None;
        self.branch_owned_by_summary = false;
        self.authorization_lost = false;
        self.reset_authorization();
        self.cursor = None;
        self.invalidate_rows();
        self.services = services;
        self.activate(cx);
    }

    /// One user-initiated retry of the failed step. There is no automatic retry
    /// loop; each press starts a new bounded attempt of that step only.
    pub fn retry(&mut self, cx: &mut Context<Self>) {
        if !self.active || self.authorization_lost || self.details.is_none() {
            self.activate(cx);
            return;
        }
        if self.repository_summary_error.is_some() {
            // This panel shows the repository's own settled failure. Revalidate that summary
            // through its one owner and let its continuation resolve the retained branch intent,
            // so a reused owner/name cannot attach the replacement's commit to the old identity.
            // `retry_repository_summary` already refuses a second activation while the read runs.
            // Only a saved intent is queued here. Without one the branch list is the authority,
            // so `apply_branches` chooses from the refreshed summary instead of guessing the old
            // default (which may no longer exist).
            let intent = self.intent.branch.clone();
            self.retry_repository_summary(cx);
            if self.repository_summary_pending {
                self.code_retry_pending = true;
            }
            if self.repository_summary_pending
                && let Some(branch) = intent
            {
                // The refresh cancelled pending work before it started, so claim the deferred
                // branch afterwards; the settled summary owns its single resolution.
                self.pending_branch = Some(branch);
                self.branch_owned_by_summary = true;
            }
            return;
        }
        let Some(branch) = self.branch.as_ref().map(|branch| branch.name.clone()) else {
            if self.branches.is_some()
                && let Some(name) = self.intent.branch.clone()
            {
                self.begin_branch(name, cx);
                return;
            }
            if let Some(details) = self.details.clone() {
                self.spawn_job(Job::Branches {
                    identity: details.identity,
                    mode: RepositoryCacheMode::OnlinePreferred,
                });
            }
            cx.notify();
            return;
        };
        self.begin_branch(branch, cx);
    }

    /// Refreshes branch enumeration without replacing the displayed snapshot.
    pub fn retry_branches(&mut self, cx: &mut Context<Self>) {
        if self.branches_loading {
            return;
        }
        self.branches_loading = true;
        self.cache_failures[1] = false;
        if let Some(details) = &self.details {
            self.spawn_job(Job::Branches {
                identity: details.identity.clone(),
                mode: RepositoryCacheMode::OnlinePreferred,
            });
            cx.notify();
        }
    }

    /// Whether this repository page has an active, verified session eligible for revalidation.
    pub fn can_refresh(&self) -> bool {
        self.active
            && !self.authorization_lost
            && self.session.as_ref().is_some_and(RepositorySession::verify)
            && self
                .context
                .as_ref()
                .is_some_and(|ctx| self.services.accounts.repo_service().is_current(ctx))
    }

    /// Whether any non-preliminary repository read (summary, branches, revision, tree/file
    /// replacement, overview sections, or OPEN counts) is currently in flight.
    pub fn is_refreshing(&self) -> bool {
        self.work.as_ref().is_some_and(Work::has_in_flight)
            || self.extras.has_in_flight()
            || self.releases.busy()
            || self.issues.busy()
            || self.pulls.busy()
            || self.history.busy()
            || self.commit_overview.busy()
    }

    pub(crate) fn use_shell_refresh(&mut self) {
        self.shell_refresh = true;
    }

    /// Page-level reads this page has no other control for: summary, branches, the fixed
    /// snapshot, overview sections, releases, OPEN counts and commit history.
    fn page_work_in_flight(&self) -> bool {
        self.work.as_ref().is_some_and(Work::has_in_flight)
            || self.extras.has_in_flight()
            || self.releases.busy()
            || self.history.busy()
            || self.commit_overview.busy()
    }

    /// Every foreground list read in flight, with the tab that owns it. A hidden list read still
    /// blocks the toolbar refresh, so the toolbar must not claim it can start one.
    fn list_reads(&self) -> impl Iterator<Item = (RepositoryTab, ListProgress)> + '_ {
        [
            (
                RepositoryTab::Issues,
                self.issues.busy().then(|| ListProgress {
                    from_toolbar: self.issues.started_by_toolbar(),
                }),
            ),
            (
                RepositoryTab::PullRequests,
                self.pulls.busy().then(|| ListProgress {
                    from_toolbar: self.pulls.started_by_toolbar(),
                }),
            ),
        ]
        .into_iter()
        .filter_map(|(tab, progress)| progress.map(|progress| (tab, progress)))
    }

    /// The active list's foreground read, if it has one. Only that list draws on screen.
    fn list_progress(&self) -> Option<ListProgress> {
        self.list_reads()
            .find(|(tab, _)| *tab == self.tab)
            .map(|(_, progress)| progress)
    }

    /// A refresh pass records itself for the page reads it is about to start.
    fn begin_refresh_pass(&mut self) {
        self.refresh_pass_running = true;
    }

    fn end_refresh_pass(&mut self) {
        self.refresh_pass_running = false;
    }

    /// Runs the list requests one Shell refresh pass starts, attributing exactly those reads to
    /// the toolbar. The flag is cleared again immediately, so a later navigation is never
    /// mistaken for the refresh the reader asked for.
    fn start_refresh_pass_list_reads(&mut self, cx: &mut Context<Self>) {
        self.begin_refresh_pass();
        self.request_issues(cx);
        self.request_pulls(true, cx);
        self.end_refresh_pass();
    }

    pub(super) fn issue_read_from_toolbar(&self) -> bool {
        self.refresh_pass_running
    }

    pub(super) fn pull_read_from_toolbar(&self) -> bool {
        self.refresh_pass_running
    }

    /// Whether the toolbar refresh control shows progress.
    ///
    /// Exactly one control reports a read. Page-level work has only the toolbar, and so does a
    /// list read the toolbar itself started. Every other list read belongs to the list.
    pub(crate) fn toolbar_is_refreshing(&self) -> bool {
        if !self.shell_refresh {
            return self.is_refreshing();
        }
        self.page_work_in_flight()
            || self
                .list_progress()
                .is_some_and(|progress| progress.from_toolbar)
    }

    /// A foreground list read the toolbar did not start is in flight. The list draws it, and
    /// `refresh_if_idle` refuses to start anything else, so the toolbar must stay disabled — also
    /// when the reading list is the hidden one after a tab switch.
    pub(crate) fn list_owns_progress(&self) -> bool {
        self.shell_refresh
            && self
                .list_reads()
                .any(|(_, progress)| !progress.from_toolbar)
    }

    /// Page-level work the toolbar reports and no list control can: the summary, the fixed
    /// snapshot, overview sections, releases, counts and commit history.
    pub(crate) fn toolbar_reports_page_work(&self) -> bool {
        self.shell_refresh && self.page_work_in_flight()
    }

    /// The pager and header must stay quiet because the toolbar already reports this list read,
    /// so the reader sees one progress mark for one request.
    pub(crate) fn list_progress_is_in_toolbar(&self) -> bool {
        self.shell_refresh
            && self
                .list_progress()
                .is_some_and(|progress| progress.from_toolbar)
    }

    /// Revalidates this repository page only when idle and authorized, coalescing duplicate
    /// refresh triggers while a refresh pass is already in flight.
    pub fn refresh_if_idle(&mut self, cx: &mut Context<Self>) -> bool {
        self.check_authorization(cx);
        if !self.can_refresh() || self.is_refreshing() {
            return false;
        }
        self.refresh_repository(cx);
        self.is_refreshing()
    }

    /// Revalidates repository summary, branches, revision and overview online.
    ///
    /// The new request generation rejects queued replies without discarding valid displayed data.
    /// Retained content keeps its original authorization tokens until it is actually replaced.
    pub fn refresh_repository(&mut self, cx: &mut Context<Self>) {
        self.check_authorization(cx);
        if !self.active || self.authorization_lost {
            self.activate(cx);
            return;
        }
        self.refresh_commit_history(cx);
        self.sync_commit_summary(true, cx);
        self.start_refresh_pass_list_reads(cx);
        self.stop_star();
        self.extras.cancel_reads();
        self.invalidate_release_refresh();
        if let Some(view) = &self.extras.view {
            view.update(cx, |view, cx| view.clear_refresh_failures(cx));
        }
        self.cache_failures = [false; 3];
        self.cancel_reader_interactions(cx);
        self.stop_work();
        self.generation = self.generation.wrapping_add(1);
        self.branch_request = self.branch_request.wrapping_add(1);
        self.inbox.lock().expect("repository page inbox").clear();
        self.work = Some(Work::new());
        self.pending_content = None;
        self.selection_request = self.selection_request.wrapping_add(1);
        if let Some(state) = self.branch.as_mut() {
            state.tree.supersede_pending_loads();
        }
        self.snapshot_preliminary = self.branch.is_some();
        self.branches_loading = true;
        self.branches_error = None;
        // The previous summary failure stays as the last settled outcome: an actual success
        // below clears it and an actual failure replaces it, while an interrupted read reveals it
        // again. `pending` is what hides the Retry (and a repeat activation) meanwhile.
        self.repository_summary_pending = true;
        self.error = None;
        if let Some(reader) = self.reader.clone() {
            self.bind_reader_actions(&reader, cx);
        }
        if self.details.is_none() {
            self.spawn_snapshot();
        }
        self.spawn_job(Job::Repository {
            locator: self.locator.clone(),
            star_write_generation: self.star_write_generation,
            mode: RepositoryCacheMode::OnlinePreferred,
            hint: self.cache_hint(),
        });
        cx.notify();
    }

    /// Retries the displayed fixed-code snapshot without refreshing successful overview sections.
    pub fn retry_code_snapshot(&mut self, cx: &mut Context<Self>) {
        self.check_authorization(cx);
        if !self.active || self.authorization_lost {
            return;
        }
        let Some((branch, identity)) = self
            .branch
            .as_ref()
            .map(|b| b.name.clone())
            .zip(self.details.as_ref().map(|d| d.identity.clone()))
        else {
            return;
        };
        self.stop_work();
        self.work = Some(Work::new());
        self.branch_request = self.branch_request.wrapping_add(1);
        self.selection_request = self.selection_request.wrapping_add(1);
        self.pending_content = None;
        self.cache_failures[2] = false;
        self.error = None;
        self.snapshot_preliminary = false;
        if let Some(state) = &mut self.branch {
            state.tree.supersede_pending_loads();
        }
        if let Some(reader) = self.reader.clone() {
            self.bind_reader_actions(&reader, cx);
        }
        self.spawn_job(Job::Revision {
            branch,
            request: self.branch_request,
            identity,
            mode: RepositoryCacheMode::OnlinePreferred,
        });
        cx.notify();
    }

    /// Switches to `name`, re-resolving it to a new fixed commit. Old tree and
    /// reader content are dropped immediately.
    pub fn select_branch(&mut self, name: &str, cx: &mut Context<Self>) {
        if !self.active || self.authorization_lost {
            return;
        }
        if let Ok(branch) = DynamicRef::new(name) {
            self.begin_branch(branch.as_str().to_string(), cx);
        }
    }

    /// Switches the in-page content tab.
    ///
    /// Leaving Code stops drawing the tree and reader for that tab but keeps the
    /// navigation intent, so returning restores it under the still-valid session.
    pub fn select_tab(&mut self, tab: RepositoryTab, cx: &mut Context<Self>) {
        if self.tab == tab {
            return;
        }
        self.tree_bars.cancel(&self.tree_motion);
        self.suspend_issue_pages(cx);
        self.suspend_pull_pages(cx);
        self.issues.cancel_scroll();
        self.releases.cancel_interactions(cx);
        self.tab = tab;
        self.enter_releases(cx);
        self.sync_issues(cx);
        self.sync_pulls(cx);
        self.plan_numbered_prefetch(cx);
        if tab != RepositoryTab::Code {
            // Hidden content must not keep a gesture alive.
            self.cancel_reader_interactions(cx);
        } else {
            // Returning to Code: if authorization was lost while hidden, the page
            // must re-verify rather than show data from an old session.
            self.check_authorization(cx);
        }
        cx.notify();
    }

    pub fn tab(&self) -> RepositoryTab {
        self.tab
    }

    /// Expands or collapses a directory, loading it the first time it opens.
    pub fn toggle_directory(&mut self, path: &str, cx: &mut Context<Self>) {
        if self.intent.expanded.remove(path) {
            self.invalidate_rows();
        } else {
            self.intent.expanded.insert(path.to_string());
            self.invalidate_rows();
            self.load_directory(path, cx);
        }
        cx.notify();
    }

    /// Expands a directory (no-op when already open), loading it if needed.
    fn expand_directory(&mut self, path: &str, cx: &mut Context<Self>) {
        if self.intent.expanded.insert(path.to_string()) {
            self.invalidate_rows();
            self.load_directory(path, cx);
            cx.notify();
        }
    }

    fn collapse_directory(&mut self, path: &str, cx: &mut Context<Self>) {
        if self.intent.expanded.remove(path) {
            self.invalidate_rows();
            cx.notify();
        }
    }

    /// Selects a file at the current fixed commit.
    pub fn select_file(&mut self, path: &str, cx: &mut Context<Self>) {
        if self.branch.is_none() {
            return;
        }
        self.cancel_reader_interactions(cx);
        self.selection_request = self.selection_request.wrapping_add(1);
        self.pending_content = None;
        self.intent.path = Some(path.to_string());
        self.selection = Selection::File(path.to_string());
        self.reader = None;
        self.reader_status = ReaderStatus::Loading;
        self.cursor = Some(path.to_string());
        self.resolve_selection(cx);
        cx.notify();
    }

    /// Returns the reader to the repository README (its real path, wherever it is).
    pub fn show_readme(&mut self, cx: &mut Context<Self>) {
        if self.branch.is_none() {
            return;
        }
        self.cancel_reader_interactions(cx);
        self.selection_request = self.selection_request.wrapping_add(1);
        self.pending_content = None;
        self.intent.path = None;
        self.selection = Selection::Readme;
        self.reader = None;
        self.reader_status = ReaderStatus::Loading;
        if let Some(path) = self.readme_path.clone() {
            self.cursor = Some(path);
        }
        self.resolve_selection(cx);
        cx.notify();
    }

    /// Re-reads README discovery after a failed or uncertain attempt.
    pub fn retry_readme(&mut self, cx: &mut Context<Self>) {
        let Some(branch) = self.branch.as_ref() else {
            return;
        };
        let snapshot = branch.snapshot.clone();
        let name = branch.name.clone();
        self.selection_request = self.selection_request.wrapping_add(1);
        self.pending_content = None;
        if let Some(state) = self.branch.as_mut() {
            state.readme = ReadmeState::Unknown;
        }
        self.reader = None;
        self.readme_path = None;
        self.reader_status = ReaderStatus::Loading;
        self.spawn_job(Job::Readme {
            branch: name,
            snapshot,
            mode: RepositoryCacheMode::OnlinePreferred,
        });
        cx.notify();
    }

    /// Retries one failed directory only.
    pub fn retry_directory(&mut self, path: &str, cx: &mut Context<Self>) {
        // An explicit retry of a failed directory may revalidate online even while automatic
        // dependent reads stay on the authorized snapshot.
        let mode = RepositoryCacheMode::OnlinePreferred;
        let Some(branch) = self.branch.as_mut() else {
            return;
        };
        let handle = if path.is_empty() {
            Ok(SnapshotDirectory::root(&branch.snapshot))
        } else {
            branch.tree.child_directory(path)
        };
        let branch_name = branch.name.clone();
        let commit = branch.commit().clone();
        let handle = match handle {
            Ok(handle) => handle,
            Err(_) => {
                // The parent is not loaded; the expansion replays when it is.
                self.invalidate_rows();
                cx.notify();
                return;
            }
        };
        branch.tree.begin_load(path, mode);
        self.invalidate_rows();
        self.spawn_job(Job::Directory {
            branch: branch_name,
            commit,
            path: path.to_string(),
            handle,
            mode,
        });
        cx.notify();
    }

    /// Retries only the currently selected document (README or file).
    pub fn retry_reader(&mut self, cx: &mut Context<Self>) {
        if self.selection == Selection::Readme
            && self.branch.as_ref().is_some_and(|branch| {
                matches!(
                    branch.readme,
                    ReadmeState::Failed(_) | ReadmeState::Unknown | ReadmeState::Uncertain
                )
            })
        {
            self.retry_readme(cx);
            return;
        }
        self.selection_request = self.selection_request.wrapping_add(1);
        self.pending_content = None;
        self.reader = None;
        self.reader_status = ReaderStatus::Loading;
        if let Some(path) = self.current_path().map(str::to_string) {
            for ancestor in RepositoryNavigation::ancestors(&path) {
                if self.tree_failure(&ancestor).is_some() {
                    self.retry_directory(&ancestor, cx);
                    return;
                }
            }
        }
        self.resolve_selection(cx);
        cx.notify();
    }

    // ---- accessors used by the view, the preview and the tests ----

    pub fn locator(&self) -> &RepositoryLocator {
        &self.locator
    }

    pub fn details(&self) -> Option<&RepositoryDetails> {
        self.details.as_ref()
    }

    pub fn details_provenance(&self) -> Option<&RepositoryCacheProvenance> {
        self.details_provenance.as_ref()
    }

    /// The repository-summary failure that should own Releases' parent Retry, if any. Code's own
    /// selection errors deliberately do not appear here.
    pub(super) fn repository_summary_error(&self) -> Option<RepositorySummaryFailure> {
        (!self.repository_summary_pending)
            .then(|| self.repository_summary_error.clone())
            .flatten()
    }

    /// Whether the repository summary read that would settle Releases' parent state is actually
    /// in flight. A first Releases visit while it runs may only preview the saved observation.
    pub(super) fn repository_summary_pending(&self) -> bool {
        self.repository_summary_pending
    }

    /// The one parent lifecycle Releases depends on: a child read is either waiting for the
    /// summary to settle/cancel, or the summary read itself is live. Entering the tab, resuming
    /// after a cancellation, rendering missing list/detail states and scheduling continuations
    /// all use this instead of one flag at a time.
    pub(super) fn releases_parent_pending(&self) -> bool {
        self.repository_summary_pending || self.releases.awaiting_parent()
    }

    /// The settled parent-summary failure that may confirm a *retained* Releases observation as a
    /// failed refresh. `retained` is the observation's own provenance, so a live child never
    /// borrows it. `repository_summary_error()` is already empty while a replacement read is
    /// pending, and a terminal (non-retryable) refusal is not a `Cached` refresh failure.
    pub(super) fn retained_parent_failure(
        &self,
        retained: bool,
    ) -> Option<RepositorySummaryFailure> {
        retained
            .then(|| self.repository_summary_error())
            .flatten()
            .filter(|failure| failure.retryable)
    }

    /// The Releases parent Retry. A repeat activation is refused at the callback, so a stale row
    /// cannot cancel and restart the request it is already waiting for.
    pub(super) fn retry_repository_summary(&mut self, cx: &mut Context<Self>) {
        self.retry_repository_summary_from(false, cx);
    }

    /// The one summary owner. `from_releases` marks the Releases parent callback, the only action
    /// that may replay its snapshot if a branch switch later interrupts this read.
    pub(super) fn retry_repository_summary_from(
        &mut self,
        from_releases: bool,
        cx: &mut Context<Self>,
    ) {
        if self.repository_summary_pending || !self.active {
            return;
        }
        self.clear_release_feedback();
        self.refresh_repository(cx);
        if self.repository_summary_pending && from_releases {
            self.releases_retry_pending = true;
        }
    }

    pub fn branches(&self) -> Option<&BranchesOutcome> {
        self.branches.as_ref()
    }

    pub fn branches_provenance(&self) -> Option<&RepositoryCacheProvenance> {
        self.branches_provenance.as_ref()
    }

    pub fn revision_provenance(&self) -> Option<&RepositoryCacheProvenance> {
        self.branch
            .as_ref()
            .and_then(|branch| branch.snapshot_provenance.as_ref())
    }

    pub fn is_showing_cached_snapshot(&self) -> bool {
        self.historical_verified_at_ms().is_some()
    }

    /// The oldest verification time among the currently displayed sources that
    /// actually came from the persistent cache, or `None` when every displayed
    /// source was verified online.
    ///
    /// A mixed page (fresh summary, cached branch list or revision) must report
    /// the cached part's age, not the fresh part's "just now".
    pub fn historical_verified_at_ms(&self) -> Option<i64> {
        [
            self.details_provenance.as_ref(),
            self.branches_provenance.as_ref(),
            self.revision_provenance(),
        ]
        .into_iter()
        .flatten()
        .filter(|provenance| provenance.origin == RepositoryCacheOrigin::Snapshot)
        .map(|provenance| provenance.verified_at_ms)
        .min()
    }

    pub fn branches_error(&self) -> Option<&PageError> {
        self.branches_error.as_ref()
    }

    pub fn selected_branch(&self) -> Option<&str> {
        self.branch.as_ref().map(|branch| branch.name.as_str())
    }

    pub fn fixed_commit(&self) -> Option<&ObjectSha> {
        self.branch.as_ref().map(BranchState::commit)
    }

    pub fn expanded(&self) -> &BTreeSet<String> {
        &self.intent.expanded
    }

    pub fn selection(&self) -> &Selection {
        &self.selection
    }

    pub fn reader(&self) -> Option<&Entity<ReaderView>> {
        self.reader.as_ref()
    }

    pub fn reader_status(&self) -> &ReaderStatus {
        &self.reader_status
    }

    pub fn error(&self) -> Option<&PageError> {
        self.error.as_ref()
    }

    pub fn readme_state(&self) -> Option<&ReadmeState> {
        self.branch.as_ref().map(|branch| &branch.readme)
    }

    pub fn readme_path(&self) -> Option<&str> {
        self.readme_path.as_deref()
    }

    /// The repository-relative path of the document on screen, once known.
    pub fn current_path(&self) -> Option<&str> {
        match &self.selection {
            Selection::Readme => self.readme_path.as_deref(),
            Selection::File(path) => Some(path.as_str()),
        }
    }

    /// A directory load failure for `path` (`""` is the root).
    pub fn tree_failure(&self, path: &str) -> Option<&PageError> {
        self.branch.as_ref()?.tree.failure(path)
    }

    /// The visible tree rows as of the last flatten.
    pub fn rows(&self) -> &[TreeRow] {
        &self.rows
    }

    /// Rebuilds the flattened rows if the tree or the expanded set changed.
    pub fn refresh_rows(&mut self) -> Rc<Vec<TreeRow>> {
        if self.rows_dirty {
            self.rows_dirty = false;
            match self.branch.as_mut() {
                Some(branch) => {
                    let rows = branch.tree.rows(&self.intent.expanded);
                    self.rows_capped = branch.tree.capped();
                    self.rows = Rc::new(rows);
                }
                None => {
                    self.rows_capped = false;
                    self.rows = Rc::new(Vec::new());
                }
            }
        }
        self.rows.clone()
    }

    /// Whether the flattened tree stopped at the row cap.
    pub fn tree_capped(&self) -> bool {
        self.rows_capped
    }

    /// The loaded tree for `path`, for tests and the preview.
    pub fn tree(&self, path: &str) -> Option<&DirectoryTree> {
        self.branch.as_ref()?.tree.tree(path)
    }

    /// The keyboard's current row path.
    pub fn cursor(&self) -> Option<&str> {
        self.cursor.as_deref()
    }

    /// Moves the keyboard cursor to `path` (a tree row).
    pub fn focus_row(&mut self, path: &str, cx: &mut Context<Self>) {
        self.cursor = Some(path.to_string());
        cx.notify();
    }

    // ---- internals ----

    fn invalidate_rows(&mut self) {
        self.rows_dirty = true;
    }

    fn cancel_scroll(&mut self, cx: &mut Context<Self>) {
        self.issues.cancel_scroll();
        self.pulls.cancel_scroll();
        self.tree_bars.cancel(&self.tree_motion);
        cx.notify();
    }

    /// Ends the reader's own selection/scroll gesture before the page hides or
    /// invalidates the content it belongs to. Uses the reader's public API.
    fn cancel_reader_interactions(&mut self, cx: &mut Context<Self>) {
        if let Some(reader) = self.reader.clone() {
            reader.update(cx, |reader, cx| reader.cancel_interactions(cx));
        }
    }

    fn load_directory(&mut self, path: &str, cx: &mut Context<Self>) {
        let mode = self.current_read_mode();
        let Some(branch) = self.branch.as_mut() else {
            return;
        };
        if branch.tree.tree(path).is_some() || branch.tree.is_loading(path) {
            return;
        }
        let handle = match branch.tree.child_directory(path) {
            Ok(handle) => handle,
            Err(_) => {
                // The parent tree is not loaded (yet), so there is nothing to
                // fail: the expansion is replayed when the parent arrives.
                return;
            }
        };
        let branch_name = branch.name.clone();
        let commit = branch.commit().clone();
        branch.tree.begin_load(path, mode);
        self.invalidate_rows();
        self.spawn_job(Job::Directory {
            branch: branch_name,
            commit,
            path: path.to_string(),
            handle,
            mode,
        });
        cx.notify();
    }

    /// Replays the user's expanded directories that are still waiting for a
    /// parent tree. Each path is fetched at most once; a directory that was
    /// never expanded is never requested.
    fn load_expanded(&mut self, cx: &mut Context<Self>) {
        let pending: Vec<String> = {
            let Some(branch) = self.branch.as_ref() else {
                return;
            };
            let mut paths: Vec<&String> = self.intent.expanded.iter().collect();
            // Parents first, so a nested expansion can resolve immediately after.
            paths.sort();
            paths
                .into_iter()
                .filter(|path| {
                    branch.tree.tree(path).is_none()
                        && !branch.tree.is_loading(path)
                        && branch.tree.failure(path).is_none()
                })
                .cloned()
                .collect()
        };
        for path in pending {
            self.load_directory(&path, cx);
        }
    }

    /// Applies the current selection: README content, or the selected file once
    /// its ancestor directories are loaded.
    ///
    /// An already displayed document for this exact selection is kept as is: an
    /// unrelated directory that finishes loading must not turn the reader back
    /// into Loading, re-download the same blob and throw away the reader's
    /// scroll position and selection.
    fn resolve_selection(&mut self, cx: &mut Context<Self>) {
        if matches!(self.reader_status, ReaderStatus::ContentFailed(_)) {
            return;
        }
        if self.reader_status == ReaderStatus::Showing
            && self.reader.as_ref().is_some_and(|reader| {
                reader.read(cx).context().path() == self.current_path().unwrap_or_default()
            })
        {
            return;
        }
        match self.selection.clone() {
            Selection::Readme => self.request_readme_content(cx),
            Selection::File(path) => self.resolve_path(&path, cx),
        }
    }

    /// Walks the ancestors of `path`, loading only the directories on the way.
    fn resolve_path(&mut self, path: &str, cx: &mut Context<Self>) {
        if self
            .branch
            .as_ref()
            .is_none_or(|branch| branch.tree.root().is_none())
        {
            // The root request will resume this selection, including saved paths.
            return;
        }
        for ancestor in RepositoryNavigation::ancestors(path) {
            self.intent.expanded.insert(ancestor);
        }
        self.invalidate_rows();
        let ancestors = RepositoryNavigation::ancestors(path);
        for ancestor in &ancestors {
            let Some(branch) = self.branch.as_ref() else {
                return;
            };
            if branch.tree.tree(ancestor).is_some() {
                continue;
            }
            if branch.tree.is_loading(ancestor) {
                // The pending directory result resumes this walk.
                return;
            }
            if let Some(error) = branch.tree.failure(ancestor) {
                self.reader = None;
                self.reader_status = ReaderStatus::ContentFailed(PageError::new(
                    "A parent directory could not be read.",
                    Some(format!("`{ancestor}`: {}", error.title)),
                    error.retryable,
                ));
                return;
            }
            if let Err(error) = branch.tree.child_directory(ancestor) {
                // The parent *is* loaded but has no such directory entry (or the
                // entry is a file). No request can ever arrive for it, so publish
                // a terminal status instead of waiting forever.
                let error = PageError::from_repository(&error);
                self.reader = None;
                self.reader_status = ReaderStatus::ContentFailed(PageError::new(
                    "A parent directory is not available at this commit.",
                    Some(format!("`{ancestor}`: {}", error.title)),
                    false,
                ));
                return;
            }
            self.load_directory(ancestor, cx);
            return;
        }
        let Some(branch) = self.branch.as_mut() else {
            return;
        };
        // Following a link to a directory opens it instead of failing.
        if branch.tree.entry_kind(path) == Some(TreeRowKind::Directory { expanded: false }) {
            self.intent.expanded.insert(path.to_string());
            self.intent.path = None;
            self.selection = Selection::Readme;
            self.invalidate_rows();
            self.load_directory(path, cx);
            self.request_readme_content(cx);
            return;
        }
        match branch.tree.locate_file(path) {
            Some((tree, index)) => match BlobIdentity::from_file(tree, index) {
                Ok(identity) => {
                    if self.pending_content.as_ref() == Some(&identity) {
                        return;
                    }
                    self.reader_status = ReaderStatus::Loading;
                    let commit = branch.commit().clone();
                    let branch_name = branch.name.clone();
                    let mode = self.current_read_mode();
                    self.pending_content = Some(identity.clone());
                    self.spawn_job(Job::Content {
                        branch: branch_name,
                        commit,
                        role: Role::File(path.to_string()),
                        selection_request: self.selection_request,
                        identity,
                        mode,
                    });
                }
                Err(error) => {
                    self.reader = None;
                    self.reader_status = ReaderStatus::SelectionUnavailable {
                        reason: PageError::from_repository(&error).title,
                    };
                }
            },
            None => {
                self.reader = None;
                self.reader_status = ReaderStatus::SelectionUnavailable {
                    reason: format!(
                        "`{path}` is not an ordinary file at this commit. Symbolic links, submodules and unknown Git types are not opened as text."
                    ),
                };
            }
        }
    }

    fn request_readme_content(&mut self, _cx: &mut Context<Self>) {
        let Some(branch) = self.branch.as_mut() else {
            return;
        };
        match branch.readme.clone() {
            ReadmeState::Found(descriptor) => {
                let path = descriptor.path.as_str().to_string();
                // Expanding an unrelated directory re-applies the selection;
                // the README already on screen is not fetched again.
                if self.reader_status == ReaderStatus::Showing
                    && self.selection == Selection::Readme
                    && self.readme_path.as_deref() == Some(path.as_str())
                {
                    return;
                }
                let identity = BlobIdentity::from_readme(&descriptor);
                let branch_name = branch.name.clone();
                let commit = branch.commit().clone();
                self.readme_path = Some(path.clone());
                for ancestor in RepositoryNavigation::ancestors(&path) {
                    self.intent.expanded.insert(ancestor);
                }
                self.invalidate_rows();
                self.load_expanded(_cx);
                if self.pending_content.as_ref() == Some(&identity) {
                    return;
                }
                let mode = self.current_read_mode();
                self.pending_content = Some(identity.clone());
                self.reader_status = ReaderStatus::Loading;
                self.spawn_job(Job::Content {
                    branch: branch_name,
                    commit,
                    role: Role::Readme,
                    selection_request: self.selection_request,
                    identity,
                    mode,
                });
            }
            ReadmeState::Absent => {
                self.reader = None;
                self.readme_path = None;
                self.reader_status = ReaderStatus::NoReadme;
            }
            ReadmeState::Uncertain => {
                self.reader = None;
                self.readme_path = None;
                self.reader_status = ReaderStatus::ReadmeUncertain;
            }
            ReadmeState::Failed(error) => {
                self.reader = None;
                self.readme_path = None;
                self.reader_status = ReaderStatus::ReadmeUnavailable(error);
            }
            ReadmeState::Unknown => {
                self.reader = None;
                self.readme_path = None;
                self.reader_status = ReaderStatus::Loading;
            }
        }
    }

    fn begin_branch(&mut self, name: String, cx: &mut Context<Self>) {
        // A user-initiated switch expects a live resolution.
        self.begin_branch_with_mode(name, RepositoryCacheMode::OnlinePreferred, cx);
    }

    fn begin_branch_with_mode(
        &mut self,
        name: String,
        mode: RepositoryCacheMode,
        cx: &mut Context<Self>,
    ) {
        if !self.active || self.authorization_lost {
            return;
        }
        let Some(details) = self.details.clone() else {
            return;
        };
        self.cancel_reader_interactions(cx);
        // `stop_work` cancels a pending summary read and clears its pending flag, so capture
        // whether this switch interrupted one that had not settled any parent outcome yet: its
        // preview is not an observation. The summary is restarted instead, so no Releases read is
        // fetched from a possibly stale identity; it resumes once the new result settles. With a
        // previously settled failure (the warm 503 path) the interrupted retry's preview is still
        // the retained observation to replay.
        // A switch that will read the ref live must verify the repository identity first: the ref
        // is resolved by owner/name and its result is cached under the retained numeric ID. A
        // cache-only ref read needs no re-verification, so no extra summary is started for it.
        // A Retry of an already settled summary failure can replay the authorized snapshot when a
        // cache adapter exists: the ref read stays cache-only and the failure stays visible. That
        // is the only case where cancelling the pending read needs no identity re-check.
        // Only a Releases Retry confirmation (which kept its wait flag) intentionally replays the
        // snapshot. A user's own branch switch always re-verifies so it can read live.
        let retained_failure = self.repository_summary_error.is_some();
        // The exception only holds when the *Releases* read would replay too: that requires the
        // last summary to have kept its authorized snapshot (a settled retryable failure without a
        // snapshot fallback leaves the online provenance in place).
        // The exception only holds when *both* resumed reads really replay: the ref needs the
        // snapshot-only summary, and the Releases list needs the displayed snapshot provenance (a
        // failed restart can set the flag while the online provenance is still on screen).
        let cache_replay = retained_failure
            && self.repository_summary_pending
            && self.cached_session.is_some()
            && self.releases_retry_pending
            && self.repository_reads_snapshot_only
            && self.release_read_is_snapshot_only();
        // Otherwise any pending summary read this switch cancels leaves its ref read unverified.
        // A retained failure that can replay its snapshot reads the ref cache-only, so that case
        // needs no re-verification even though the caller asked for an online switch.
        let effective_mode = if cache_replay {
            RepositoryCacheMode::OfflineOnly
        } else {
            mode
        };
        let ref_would_go_online =
            self.cached_session.is_none() || effective_mode != RepositoryCacheMode::OfflineOnly;
        // A live ref read otherwise needs a settled, verified identity: a summary read that never
        // settled any outcome, a summary that only replayed its snapshot, or a cache-only state.
        // A pure cache-only switch and a Releases visit already waiting for its own summary start
        // no extra parent read.
        // Any live switch under a settled summary failure needs a fresh verification as well: a
        // retryable error without a snapshot fallback (a malformed response) leaves the
        // snapshot-only flag clear, yet the identity is still unconfirmed.
        // A cache-only ref replay must not resume Releases online either: the cancelled summary
        // never verified the identity, and a list read would resolve and cache by owner/name under
        // the retained numeric ID. Only a fully verified summary may read Releases live.
        let interrupted_summary = (self.repository_summary_pending
            && (ref_would_go_online || (self.releases.awaiting_parent() && !cache_replay)))
            || (ref_would_go_online && (self.repository_reads_snapshot_only || retained_failure));
        self.stop_work();
        self.branches_loading = false;
        self.snapshot_preliminary = false;
        self.interrupt_overview_refresh(cx);
        if !interrupted_summary {
            self.resume_interrupted_release_refresh(false, cx);
        }
        self.work = Some(Work::new());
        self.pending_content = None;
        self.selection_request = self.selection_request.wrapping_add(1);
        self.intent.branch = Some(name.clone());
        self.cache_failures[2] = false;
        self.branch = None;
        self.reader = None;
        self.readme_path = None;
        self.reader_status = ReaderStatus::Loading;
        self.error = None;
        self.sync_commit_summary(false, cx);
        self.cursor = None;
        self.invalidate_rows();
        // Every resolution gets its own identity, so a slower reply for an
        // earlier request can never be mistaken for the current one even when
        // both name the same branch (A → B → A).
        self.branch_request = self.branch_request.wrapping_add(1);
        if interrupted_summary {
            // Re-read the summary first: a delete/recreate at the same path must settle the new
            // numeric identity before the branch revision or Releases write anything under it.
            // The revision is deferred to one continuation owned by that settled result.
            self.repository_summary_pending = true;
            // Only the Releases Retry action may keep a cache-only replay across this restart.
            self.releases_retry_pending = cache_replay;
            // No cache-first bundle here: it would re-open the Overview's sections and turn their
            // settled cancellation into a fresh loading state.
            self.repository_summary_resumes_releases = true;
            self.pending_branch = Some(name);
            self.branch_owned_by_summary = true;
            self.spawn_job(Job::Repository {
                locator: self.locator.clone(),
                star_write_generation: self.star_write_generation,
                mode: RepositoryCacheMode::OnlinePreferred,
                hint: self.cache_hint(),
            });
        } else {
            let request = self.branch_request;
            // Cancelling an unverified retry leaves the ref cache-only until a summary settles.
            // A retained failure that can replay its snapshot keeps that cache-only read.
            let mode = if cache_replay {
                RepositoryCacheMode::OfflineOnly
            } else {
                mode
            };
            self.spawn_job(Job::Revision {
                branch: name,
                request,
                identity: details.identity,
                mode,
            });
        }
        cx.notify();
    }

    pub(super) fn current_read_mode(&self) -> RepositoryCacheMode {
        if self.repository_reads_snapshot_only {
            // The summary only had its authorized snapshot, so later dependent reads (missing
            // root/README, expanded directories, content, revision) stay on those snapshots until a
            // later summary is genuinely verified online.
            return RepositoryCacheMode::OfflineOnly;
        }
        if self.online_verified || self.summary_verified_online {
            // The commit on screen was verified online, so a read the user starts now prefers the
            // network rather than repeating the cache-only pass.
            return RepositoryCacheMode::OnlinePreferred;
        }
        if self
            .branch
            .as_ref()
            .and_then(|branch| branch.snapshot_provenance.as_ref())
            .is_some_and(|prov| prov.origin == RepositoryCacheOrigin::Snapshot)
            || self
                .details_provenance
                .as_ref()
                .is_some_and(|prov| prov.origin == RepositoryCacheOrigin::Snapshot)
        {
            RepositoryCacheMode::OfflineOnly
        } else {
            RepositoryCacheMode::OnlinePreferred
        }
    }

    /// Captures the shared cache authorization token for the current session and
    /// (when known) repository.
    ///
    /// This takes only the store's dedicated in-memory authorizations mutex; it
    /// never waits for SQLite/files and is safe outside the UI thread. `None`
    /// means there is no cache binding at all (plain online page), not that
    /// access was denied.
    pub(super) fn capture_authorization(
        store: &CacheStore,
        scope: &CacheScope,
        repository_id: Option<u64>,
    ) -> Option<CacheAuthorization> {
        store.authorization(scope, repository_id)
    }

    /// Cheap, non-blocking publication/display check.
    ///
    /// Lock-free atomic loads only: the session verifies in memory and the
    /// retained token reports whether any revocation, PAT replacement,
    /// credential rejection, retirement or clear happened after it was captured.
    /// A token never becomes valid again, so a reply queued before the event
    /// cannot be resurrected by a later successful read.
    pub(super) fn cache_allowed(&self) -> bool {
        if self.cache_binding.is_none() {
            return true;
        }
        if self.context.is_none() {
            return false;
        }
        // No token yet means nothing cache-derived is displayed. As soon as a
        // resource is published its token must stay current. The embedded
        // overview keeps its own token; it is checked here too because the page
        // renders its release/contributor/language states.
        self.extras.authorization_current()
            && self.releases.current()
            && self.issues.current()
            && self.pulls.current()
            && self.history.current()
            && self.commit_overview.current()
            && self
                .displayed_authorizations
                .iter()
                .flatten()
                .all(CacheAuthorization::is_current)
    }

    /// Whether this exact token is still current, used at publication time.
    pub(super) fn authorization_current(authorization: &Option<CacheAuthorization>) -> bool {
        authorization
            .as_ref()
            .is_none_or(CacheAuthorization::is_current)
    }

    /// Drops every cache-authorization binding held for the current generation.
    fn reset_authorization(&mut self) {
        self.issues.clear();
        self.pulls.clear();
        self.history.clear();
        self.releases.clear();
        self.commit_overview = Default::default();
        self.cache_failures = [false; 3];
        self.displayed_authorizations = Default::default();
    }

    /// Whether the resource behind `slot` is currently on screen, so a reply's
    /// token may become the token that gates it.
    fn slot_is_displayed(&self, slot: AuthSlot) -> bool {
        match slot {
            AuthSlot::Repository => self.details.is_some(),
            AuthSlot::Branches => self.branches.is_some(),
            AuthSlot::Revision => self.branch.is_some(),
            AuthSlot::Content => self.reader.is_some(),
        }
    }

    /// Records the token that authorizes one displayed resource. Only the slot
    /// that produced the reply is replaced; another resource's older (possibly
    /// invalidated) token keeps gating the page.
    fn adopt_authorization(&mut self, slot: AuthSlot, authorization: &Option<CacheAuthorization>) {
        self.displayed_authorizations[slot.index()] = authorization.clone();
    }

    fn stop_work(&mut self) {
        // Cancelling this generation's jobs cancels the summary read too, so it can no longer
        // settle: the last settled failure (if any) is current again.
        self.repository_summary_pending = false;
        self.releases_retry_pending = false;
        self.repository_summary_resumes_releases = false;
        self.branch_owned_by_summary = false;
        self.code_retry_pending = false;
        self.replacement = None;
        if let Some(work) = self.work.take() {
            work.source.cancel();
        }
        self.tree_bars.cancel(&self.tree_motion);
    }

    fn stop_star(&mut self) {
        if let Some(star) = self.star_work.take() {
            star.work.source.cancel();
        }
        self.star_request = self.star_request.wrapping_add(1);
        self.star_inbox.lock().expect("star inbox").clear();
        self.star = StarState::default();
    }

    fn now_ms(&self) -> u64 {
        #[cfg(test)]
        if let Some(ms) = self.pinned_clock {
            return ms;
        }
        self.clock.elapsed().as_millis() as u64
    }

    /// Pins the page clock so a tab change can be stepped frame by frame without sleeping.
    #[cfg(test)]
    pub(crate) fn pin_clock(&mut self, ms: u64) {
        self.pinned_clock = Some(ms);
    }

    /// The band painted on the last frame, in window coordinates.
    #[cfg(test)]
    pub(crate) fn tab_underline_rect(&self) -> Option<gpui::Bounds<gpui::Pixels>> {
        self.tab_underline.painted()
    }

    /// Whether the band still has frames to draw at `now_ms`.
    #[cfg(test)]
    pub(crate) fn tab_underline_is_animating(&self, now_ms: u64) -> bool {
        self.tab_underline.is_animating(now_ms)
    }

    /// The box one tab's underline probe last measured.
    #[cfg(test)]
    pub(crate) fn tab_probe_rect(&self, index: usize) -> Option<gpui::Bounds<gpui::Pixels>> {
        self.tab_underline.measured(index)
    }

    /// The page's measured width, or the window viewport before the first layout reports it.
    fn page_width(&self, window: &Window) -> f32 {
        if self.width > 0.0 {
            self.width
        } else {
            f32::from(window.viewport_size().width)
        }
    }

    /// Whether the section tabs are narrow enough that the branch selector must be compact.
    ///
    /// The selector scopes only Code, so it is trailing in the section tabs row; below this width
    /// a full-width selector would squeeze the five tab labels into unreadable ellipses.
    fn tabs_are_narrow(&self, window: &Window) -> bool {
        self.page_width(window) < view::NARROW_SECTION_TABS
    }

    /// The receiver drains background results on a light GPUI-side cadence,
    /// exactly like the account bridge: no `block_on`, no I/O in render.
    fn start_receiver(&mut self, cx: &mut Context<Self>) {
        self.receiver = Some(cx.spawn(async |this: WeakEntity<Self>, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(30))
                    .await;
                let alive = this
                    .update(cx, |page, _| *page.alive.borrow())
                    .unwrap_or(false);
                if !alive {
                    break;
                }
                let _ = this.update_in(cx, |page, window, cx| page.drain(window, cx));
            }
        }));
    }

    /// Drains the result queue, then re-checks that the session is still the
    /// active, verified one.
    fn drain(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let was_refreshing = self.is_refreshing();
        let messages: Vec<Message> = {
            let mut inbox = self.inbox.lock().expect("repository page inbox");
            inbox.drain(..).collect()
        };
        self.check_authorization(cx);
        for message in messages {
            self.apply(message, window, cx);
        }
        self.drain_commit_summary(cx);
        self.drain_overview(cx);
        self.drain_releases(cx);
        self.drain_star(cx);
        self.drain_issues(cx);
        self.drain_pulls(cx);
        self.drain_history(cx);
        if was_refreshing != self.is_refreshing() {
            cx.notify();
        }
    }

    /// Detects an account/authorization change (including cache gate revocation
    /// or credential rejection) even when no message is pending, so data read
    /// under a previous or revoked authorization cannot stay on screen.
    fn check_authorization(&mut self, cx: &mut Context<Self>) {
        if !self.active || self.authorization_lost {
            return;
        }
        // Both checks are non-blocking: the session verifies in memory and every
        // retained `CacheAuthorization` token is a lock-free atomic load. Storage
        // I/O is never performed here.
        if self.session.as_ref().is_some_and(RepositorySession::verify) && self.cache_allowed() {
            return;
        }
        self.stop_star();
        self.cancel_reader_interactions(cx);
        if let Some(reader) = self.reader.take() {
            reader.update(cx, |reader, cx| {
                reader.set_image_provider(None, cx);
            });
        }
        self.extras.stop();
        self.authorization_lost = true;
        self.active = false;
        self.stop_work();
        self.reset_authorization();
        self.session = None;
        self.cached_session = None;
        self.cache_binding = None;
        self.context = None;
        self.details = None;
        self.details_provenance = None;
        self.branches = None;
        self.branches_provenance = None;
        self.branches_error = None;
        self.snapshot_preliminary = false;
        self.online_verified = false;
        self.branch = None;
        self.reader = None;
        self.readme_path = None;
        self.reader_status = ReaderStatus::Loading;
        self.repository_summary_error = None;
        self.repository_summary_pending = false;
        self.repository_reads_snapshot_only = false;
        self.summary_verified_online = false;
        self.pending_branch = None;
        self.branch_owned_by_summary = false;
        self.cursor = None;
        self.invalidate_rows();
        self.error = Some(PageError::new(
            "The account or authorization changed.",
            Some(
                "Data read under the previous authorization was cleared. Activate the page to read this repository under the current account."
                    .to_string(),
            ),
            true,
        ));
        cx.notify();
    }

    fn apply(&mut self, message: Message, window: &mut Window, cx: &mut Context<Self>) {
        if message.generation != self.generation || !self.active {
            return;
        }
        if self.context.as_ref() != Some(&message.context)
            || !self
                .services
                .accounts
                .repo_service()
                .is_current(&message.context)
            || !Self::authorization_current(&message.authorization)
            || (message.branch_request != self.branch_request
                && !matches!(&message.body, Body::Branches(_) | Body::Snapshot(_)))
        {
            return;
        }
        // A cache-first bundle may only fill a page that no online result has written yet. Once any
        // part of the online chain has published, its values own the page until an explicit Refresh.
        if message.preliminary && self.details.is_some() {
            return;
        }
        let slot = match &message.body {
            Body::Repository { .. } | Body::Snapshot(_) => AuthSlot::Repository,
            Body::Branches(_) => AuthSlot::Branches,
            Body::Revision { .. }
            | Body::Root { .. }
            | Body::Readme { .. }
            | Body::Replacement(_) => AuthSlot::Revision,
            Body::Directory { .. } | Body::Content(_) => AuthSlot::Content,
        };
        match message.body {
            Body::Repository {
                result,
                star_write_generation,
            } => self.apply_repository(result, star_write_generation, window, cx),
            Body::Branches(result) => self.apply_branches(result, cx),
            Body::Revision {
                branch,
                request,
                result,
            } => self.apply_revision(branch, request, result, cx),
            Body::Root {
                branch,
                commit,
                result,
            } => self.apply_root(branch, commit, result, cx),
            Body::Readme {
                branch,
                commit,
                result,
            } => self.apply_readme(branch, commit, result, cx),
            Body::Directory {
                branch,
                commit,
                path,
                mode,
                result,
            } => self.apply_directory(branch, commit, path, mode, result, cx),
            Body::Content(content) => self.apply_content(content, window, cx),
            Body::Snapshot(bundle) => self.apply_snapshot(*bundle, window, cx),
            Body::Replacement(reply) => self.apply_replacement(*reply, window, cx),
        }
        // Only a reply that passed its own carried-token check above may replace
        // the displayed token, and only for the resource it produced. Other
        // slots keep their older (possibly invalidated) tokens, so a fresh read
        // of one resource can never re-authorize another.
        if let Some(authorization) = &message.authorization
            && self.slot_is_displayed(slot)
        {
            self.adopt_authorization(slot, &Some(authorization.clone()));
        }
    }

    /// Publishes a whole cache-first page read.
    ///
    /// The bundle is applied as one unit so the summary, branch list, fixed revision, tree and
    /// reader all describe the same commit. Its parts keep `RepositoryCacheOrigin::Snapshot`
    /// provenance. Preview provenance alone never draws failure UI; request outcomes do.
    /// The online chain replaces them as its
    /// results arrive. Nothing here starts follow-up jobs: the online chain already owns them, and a
    /// cached read must not suppress or duplicate that revalidation.
    fn apply_snapshot(
        &mut self,
        bundle: SnapshotBundle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let SnapshotBundle {
            details,
            branches,
            branch,
            snapshot,
            root,
            children,
            readme,
            content,
            selection,
        } = bundle;
        let Some((details, details_provenance)) = details else {
            return;
        };
        let identity = details.identity.clone();
        self.details = Some(details);
        self.details_provenance = Some(details_provenance);
        if let Some((outcome, provenance)) = branches {
            // The picker only; the revision below is authoritative for the fixed commit.
            self.branches = Some(outcome);
            self.branches_provenance = Some(provenance);
        }
        if let (Some(branch), Some((snapshot, provenance))) = (branch, snapshot) {
            // The bundle's branch is only what the snapshot displayed. It is deliberately not written
            // into the navigation intent: when no branch was saved, the online summary may report a
            // different default and the intent must stay free to follow it.
            self.snapshot_preliminary = true;
            let mut tree = TreeModel::default();
            if let Some(root) = root {
                tree.set_root(root);
            }
            for child in children {
                tree.set_children(child);
            }
            self.branch = Some(BranchState {
                name: branch,
                snapshot,
                snapshot_provenance: Some(provenance),
                tree,
                readme: readme.clone().unwrap_or(ReadmeState::Unknown),
            });
            // A saved file selection (including a nested one) is kept even when the snapshot could
            // not read it: the online chain then resolves the same path instead of reopening the
            // README.
            if matches!(selection, Selection::File(_)) {
                for ancestor in
                    RepositoryNavigation::ancestors(selection.path().unwrap_or_default())
                {
                    self.intent.expanded.insert(ancestor);
                }
            }
            self.selection = selection;
            self.readme_path = match &readme {
                Some(ReadmeState::Found(descriptor)) if self.selection == Selection::Readme => {
                    Some(descriptor.path.as_str().to_string())
                }
                _ => None,
            };
            self.cursor = self.current_path().map(str::to_string);
            self.reader_status = match (readme, content) {
                (_, Some(content)) => {
                    self.install_cached_reader(content, None, window, cx);
                    ReaderStatus::Showing
                }
                (_, None) if matches!(self.selection, Selection::File(_)) => ReaderStatus::Loading,
                (Some(ReadmeState::Absent), _) => ReaderStatus::NoReadme,
                (Some(ReadmeState::Uncertain), _) => ReaderStatus::ReadmeUncertain,
                (Some(ReadmeState::Failed(error)), _) => ReaderStatus::ReadmeUnavailable(error),
                _ => ReaderStatus::Loading,
            };
        }
        self.invalidate_rows();
        self.start_overview(identity, true, window, cx);
        // The cached summary means the network was not verified for this page, so no Star status
        // request runs while the snapshot is on screen (see `start_star_read`).
        cx.notify();
    }

    fn apply_repository(
        &mut self,
        result: Result<(RepositoryDetails, Option<RepositoryCacheProvenance>), PageError>,
        star_write_generation: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // This reply is the replacement read; whether it is applied or discarded below, it is no
        // longer pending, so a retained failure becomes current again.
        self.repository_summary_pending = false;
        if star_write_generation != self.star_write_generation && self.details.is_some() {
            return;
        }
        // Deferred continuations belong to this reply: take them before the identity-reset path
        // below stops work (which would otherwise drop them).
        let resume_releases = std::mem::take(&mut self.repository_summary_resumes_releases);
        self.code_retry_pending = false;
        self.releases_retry_pending = false;
        let pending_branch = self.pending_branch.take();
        match result {
            Ok((details, provenance)) => {
                // An older summary response cannot roll back a newer Star
                // observation or its authoritative count refresh.
                let star_request = self.star_request;
                let identity = details.identity.clone();
                let identity_changed = self
                    .details
                    .as_ref()
                    .is_some_and(|shown| shown.identity != identity);
                if identity_changed {
                    // A locator can be reused for another numeric repository. Continuity only
                    // applies to the same identity, never to content at a recycled route.
                    self.stop_work();
                    self.work = Some(Work::new());
                    self.extras.stop();
                    self.generation = self.generation.wrapping_add(1);
                    self.branch_request = self.branch_request.wrapping_add(1);
                    self.selection_request = self.selection_request.wrapping_add(1);
                    self.pending_content = None;
                    self.branch = None;
                    self.reader = None;
                    self.readme_path = None;
                    self.reader_status = ReaderStatus::Loading;
                    self.branches = None;
                    self.branches_provenance = None;
                    self.snapshot_preliminary = false;
                    self.online_verified = false;
                    self.cursor = None;
                    self.reset_authorization();
                    self.invalidate_rows();
                }
                self.details = Some(details);
                let revalidation_failed =
                    provenance.as_ref().is_some_and(|p| p.revalidation_failed);
                self.cache_failures[0] = revalidation_failed;
                // A cache fallback after a failed live read is a failure with a retained value,
                // not a success: Releases must still be able to offer its one parent Retry after
                // an interrupted replacement. Only a genuinely observed summary clears it. The
                // provenance reports the failure without its message, and `error` is not a
                // substitute — Code writes its own selection failures there — so the neutral
                // repository refresh message is used.
                self.repository_summary_error =
                    revalidation_failed.then(|| RepositorySummaryFailure {
                        title: "Could not refresh this repository.".to_string(),
                        retryable: true,
                    });
                self.error = None;
                // Provenance is applied *before* choosing the next read mode, so a page that was
                // showing a cached snapshot switches back to `OnlinePreferred` for the dependent
                // branches/revision reads. A summary this pass read from the network proves the
                // network is reachable even when the branch list and revision on screen are still
                // snapshots, so those are revalidated online rather than staying offline-only.
                let network_verified = provenance
                    .as_ref()
                    .is_none_or(|value| value.origin == RepositoryCacheOrigin::Network);
                self.details_provenance = provenance;
                // A summary that attempted the network and only kept its authorized snapshot
                // leaves every dependent read on snapshots until a later summary is verified.
                // This one fact covers plain refreshes, deferred resumes and Code retries alike.
                self.repository_reads_snapshot_only = revalidation_failed || !network_verified;
                self.summary_verified_online = network_verified;
                // This pass's own result decides its dependent jobs; the persistent flag below
                // governs reads started later.
                let mode = if network_verified {
                    RepositoryCacheMode::OnlinePreferred
                } else {
                    RepositoryCacheMode::OfflineOnly
                };
                self.spawn_job(Job::Branches {
                    identity: identity.clone(),
                    mode,
                });
                if network_verified && resume_releases && !identity_changed {
                    // The continuation below skips Overview, so it must also schedule the one
                    // first-page read that Overview would otherwise start. A plain refresh leaves
                    // that read to `start_overview` and must not issue a second one here.
                    self.refresh_release_feedback_after_verification(cx);
                }
                if resume_releases && !identity_changed {
                    // Only the identity was in question: leave the already settled Overview
                    // sections alone. A cached fallback replays authorized snapshots instead of
                    // writing under a numeric identity this summary did not verify.
                    self.resume_interrupted_release_refresh(network_verified, cx);
                } else {
                    // A changed numeric identity was reset above: the normal path initializes the
                    // fresh Overview and, when Releases is active, its first list again.
                    self.start_overview(identity.clone(), false, window, cx);
                }
                // A Code Retry without a saved intent leaves selection to the branch list, so
                // nothing is queued and the normal picker path runs (its mode is already settled).
                let branch = pending_branch;
                if let Some(branch) = branch {
                    // One continuation, with the identity and mode this summary actually settled.
                    self.branch_owned_by_summary = true;
                    self.spawn_job(Job::Revision {
                        branch,
                        request: self.branch_request,
                        identity,
                        mode,
                    });
                }
                if star_request == self.star_request {
                    self.start_star_read(cx);
                }
            }
            Err(error) => {
                // An `OfflineOnly` revision still resolves the ref online when no cache adapter
                // exists, so replay only when this page really has one and the failure allows it.
                // A failed summary cannot verify this repository. A hard refusal already owns the
                // page's failure state; a deferred continuation (first-visit resume / Code Retry)
                // additionally keeps its dependent reads on the authorized snapshots.
                self.summary_verified_online = false;
                if resume_releases || pending_branch.is_some() {
                    self.repository_reads_snapshot_only = true;
                }
                let replayable = self.cached_session.is_some() && !error.denied;
                if let Some(branch) = pending_branch
                    && replayable
                    && let Some(identity) = self
                        .details
                        .as_ref()
                        .map(|details| details.identity.clone())
                {
                    // The identity check failed outright: the deferred branch replays only its
                    // authorized snapshot, and Releases settles on the failure below.
                    self.branch_owned_by_summary = true;
                    self.spawn_job(Job::Revision {
                        branch,
                        request: self.branch_request,
                        identity,
                        mode: RepositoryCacheMode::OfflineOnly,
                    });
                }
                // No branch reply will arrive to release the manual-refresh loading gate.
                self.cache_failures[0] = true;
                self.repository_summary_error = Some(RepositorySummaryFailure {
                    title: error.title.clone(),
                    retryable: error.retryable,
                });
                self.branches_loading = false;
                self.settle_releases_after_repository_error(&error);
                self.settle_after_refresh_error(&error, cx);
                self.error = Some(error);
            }
        }
        cx.notify();
    }

    fn apply_branches(
        &mut self,
        result: Result<(BranchesOutcome, Option<RepositoryCacheProvenance>), PageError>,
        cx: &mut Context<Self>,
    ) {
        self.branches_loading = false;
        let Some(details) = self.details.clone() else {
            return;
        };
        let (outcome, provenance, error) = match result {
            Ok((outcome, provenance)) => (Some(outcome), provenance, None),
            Err(error) => (None, None, Some(error)),
        };
        self.cache_failures[1] =
            error.is_some() || provenance.as_ref().is_some_and(|p| p.revalidation_failed);
        self.branches_error = error;
        // A summary or branch list this pass read from the network proves the network is reachable,
        // so a still-cached revision is revalidated instead of staying offline-only. The branch list
        // may itself have fallen back to a cached picker while the summary was verified online.
        // `provenance == None` means this branch read failed, not that it reached the network, and
        // the summary that owns the identity may itself have only replayed its snapshot. In that
        // case this reply must not turn into a live revision request either.
        let network_verified = !self.repository_reads_snapshot_only
            && (provenance
                .as_ref()
                .is_none_or(|value| value.origin == RepositoryCacheOrigin::Network)
                || self
                    .details_provenance
                    .as_ref()
                    .is_some_and(|value| value.origin == RepositoryCacheOrigin::Network));
        if outcome.is_some() {
            self.branches_provenance = provenance;
            self.branches = outcome.clone();
        }
        if self.branch_owned_by_summary {
            // The settled-summary continuation already resolves the branch this switch selected
            // (including an already loaded snapshot), so this reply only refreshed the picker and
            // must not queue a second resolution of the same ref.
            self.snapshot_preliminary = false;
            cx.notify();
            return;
        }
        if self.branch.is_some() {
            // Retrying enumeration updates only the picker, never the loaded snapshot.
            //
            // The one exception is a branch that was painted from the cache-first bundle: the online
            // chain must still re-resolve it, or the page would keep its historical tree and reader
            // forever. The previously displayed commit stays on screen until that reply arrives.
            if self.snapshot_preliminary && network_verified {
                // Re-run the product branch choice against the freshly observed default: the snapshot
                // may have displayed an old default (or a branch that no longer exists). A failed
                // branch enumeration is not a reason to give up — the saved intent or the observed
                // default is still a valid ref to revalidate.
                let chosen = match outcome.as_ref() {
                    Some(outcome) => {
                        match branch_choice(
                            outcome,
                            details.default_branch.as_ref(),
                            self.intent.branch.as_deref(),
                        ) {
                            BranchChoice::Selected(branch) => Some(branch.as_str().to_string()),
                            BranchChoice::None { .. } => None,
                        }
                    }
                    None => self.intent.branch.clone().or_else(|| {
                        details
                            .default_branch
                            .as_ref()
                            .map(|reference| reference.as_str().to_string())
                    }),
                };
                if let Some(chosen) = chosen {
                    self.snapshot_preliminary = false;
                    let displayed = self.branch.as_ref().map(|branch| branch.name.clone());
                    match displayed {
                        // Same branch: keep the displayed commit, tree and reader (and their
                        // identities, so the reader's callbacks stay valid) while it revalidates.
                        Some(displayed) if chosen == displayed => {
                            self.intent.branch = Some(displayed);
                            // This reply is itself the verified online confirmation that the
                            // displayed commit must now be re-resolved; do not re-derive the mode
                            // from the old snapshot provenance.
                            self.spawn_job(Job::Revision {
                                branch: chosen,
                                request: self.branch_request,
                                identity: details.identity,
                                mode: RepositoryCacheMode::OnlinePreferred,
                            });
                        }
                        // A different default than the snapshot showed: resolve it from scratch.
                        // Automatic, so it follows this summary's result.
                        _ => {
                            self.branch = None;
                            self.reader = None;
                            self.readme_path = None;
                            self.reader_status = ReaderStatus::Loading;
                            self.invalidate_rows();
                            let mode = self.current_read_mode();
                            self.begin_branch_with_mode(chosen, mode, cx);
                        }
                    }
                }
                // Nothing identifiable to resolve yet: keep the marker so a later successful branch
                // list retry still revalidates the displayed snapshot.
            } else if self.snapshot_preliminary {
                // The online attempt fell back to cached data, so no verified reply will finish the
                // parts the bundle could not provide. Settle them through the offline path, which
                // also reaches a definite "not cached" state, instead of leaving spinners behind.
                self.snapshot_preliminary = false;
                self.settle_snapshot_offline(cx);
            }
            cx.notify();
            return;
        }
        let choice = match &outcome {
            Some(outcome) => branch_choice(
                outcome,
                details.default_branch.as_ref(),
                self.intent.branch.as_deref(),
            ),
            // Without a branch list the repository's observed default branch is
            // still a valid ref; a failed list is not an empty repository.
            None => match self
                .intent
                .branch
                .as_deref()
                .and_then(|name| DynamicRef::new(name).ok())
                .or_else(|| details.default_branch.clone())
            {
                Some(reference) => BranchChoice::Selected(reference),
                None => BranchChoice::None { empty: false },
            },
        };
        match choice {
            BranchChoice::Selected(branch) => {
                // Automatic selection: follow this summary's result, so a snapshot-only summary
                // never resolves the ref online.
                let mode = self.current_read_mode();
                self.begin_branch_with_mode(branch.as_str().to_string(), mode, cx);
            }
            BranchChoice::None { empty } => {
                self.error = Some(PageError::new(
                    "No branch could be selected.",
                    Some(if empty {
                        "GitHub returned a complete, empty branch list, so there is no commit to browse."
                            .to_string()
                    } else {
                        "The branch list is incomplete and no default branch was observed. This is not a confirmed empty repository."
                            .to_string()
                    }),
                    true,
                ));
            }
        }
        cx.notify();
    }

    /// Finishes the parts a cache-first bundle could not provide when the online attempt fell back
    /// to cached data.
    ///
    /// The readable snapshot stays on screen with its historical marker; the missing root tree,
    /// README discovery and document are read through the offline path so each resource reaches a
    /// definite state (content, "not cached" error with retry, or a plain network failure) rather
    /// than an endless loading spinner.
    fn settle_snapshot_offline(&mut self, cx: &mut Context<Self>) {
        let Some(state) = self.branch.as_ref() else {
            return;
        };
        let missing_root = state.tree.root().is_none();
        let missing_readme = matches!(
            state.readme,
            ReadmeState::Unknown | ReadmeState::Uncertain | ReadmeState::Failed(_)
        );
        let name = state.name.clone();
        let snapshot = state.snapshot.clone();
        let mode = RepositoryCacheMode::OfflineOnly;
        if missing_root {
            self.spawn_job(Job::Root {
                branch: name.clone(),
                snapshot: snapshot.clone(),
                mode,
            });
        }
        if missing_readme {
            self.spawn_job(Job::Readme {
                branch: name,
                snapshot,
                mode,
            });
        }
        if !missing_root {
            // The root is already available, so no `apply_root` reply will resume this work.
            self.load_expanded(cx);
            self.resolve_selection(cx);
        }
    }

    fn apply_revision(
        &mut self,
        branch: String,
        request: u64,
        result: Result<(RepoSnapshot, Option<RepositoryCacheProvenance>), PageError>,
        cx: &mut Context<Self>,
    ) {
        // A superseded resolution is discarded whether it succeeded or failed.
        if request != self.branch_request || self.intent.branch.as_deref() != Some(branch.as_str())
        {
            return;
        }
        self.cache_failures[2] = match &result {
            Ok((_, provenance)) => provenance.as_ref().is_some_and(|p| p.revalidation_failed),
            Err(_) => true,
        };
        match result {
            // Re-resolving the same ref can legitimately resolve to the same commit (the usual case:
            // the branch has not moved). The tree, README and reader are addressed by that commit, so
            // they stay valid and are kept, which also preserves the reader's scroll position instead
            // of reloading identical bytes.
            Ok((snapshot, provenance))
                if self.branch.as_ref().is_some_and(|state| {
                    state.name == branch && state.commit() == snapshot.commit()
                }) =>
            {
                // A displayed revision that still carries snapshot provenance came from the
                // cache-first bundle, so its tree and reader may hold errors produced by
                // `OfflineOnly` reads that this online verification can now retry.
                let cache_painted = self.branch.as_ref().is_some_and(|state| {
                    state
                        .snapshot_provenance
                        .as_ref()
                        .is_some_and(|provenance| {
                            provenance.origin == RepositoryCacheOrigin::Snapshot
                        })
                });
                // A cache-first bundle can display the revision while the tree, README discovery or
                // the document itself was never cached. The commit is unchanged, so the already
                // loaded parts stay, but anything still missing has to be fetched now.
                let missing = self.branch.as_ref().map(|state| {
                    (
                        state.tree.root().is_none(),
                        matches!(
                            state.readme,
                            ReadmeState::Unknown | ReadmeState::Uncertain | ReadmeState::Failed(_)
                        ),
                    )
                });
                let verified_online = provenance
                    .as_ref()
                    .is_some_and(|value| value.origin == RepositoryCacheOrigin::Network);
                if let Some(state) = self.branch.as_mut() {
                    state.snapshot = snapshot.clone();
                    state.snapshot_provenance = provenance;
                }
                self.error = None;
                // The revision this page displays is now verified against the network, so reads the
                // user starts from here on prefer the network over another cache-only pass.
                if verified_online {
                    // An explicit ref lookup (a user branch switch) verified this commit against
                    // the network, so its Code continuations may read online even though the last
                    // summary fell back to its snapshot.
                    self.online_verified = true;
                    self.repository_reads_snapshot_only = false;
                }
                // Revalidating the same commit retries failed resources from either an online
                // read or a preliminary cache read. Successfully displayed content stays intact.
                if let Some(state) = self.branch.as_mut() {
                    state.tree.clear_failures();
                }
                if cache_painted {
                    // In-flight cache-only reads also need new identities before online retries.
                    if let Some(state) = self.branch.as_mut() {
                        let _superseded = state.tree.supersede_pending_loads();
                    }
                    if self.pending_content.take().is_some() {
                        // A new selection identity drops the pending reply in `apply_content`.
                        self.selection_request = self.selection_request.wrapping_add(1);
                    }
                }
                if matches!(
                    self.reader_status,
                    ReaderStatus::ContentFailed(_) | ReaderStatus::SelectionUnavailable { .. }
                ) {
                    self.reader = None;
                    self.reader_status = ReaderStatus::Loading;
                }
                if let Some((missing_root, missing_readme)) = missing {
                    // Only a summary that itself only replayed its snapshot keeps this recovery
                    // offline. When the summary was verified online and merely the ref fell back,
                    // GitHub may well serve the missing parts, so retry them live.
                    let mode = if self.repository_reads_snapshot_only {
                        RepositoryCacheMode::OfflineOnly
                    } else {
                        RepositoryCacheMode::OnlinePreferred
                    };
                    if missing_root {
                        self.spawn_job(Job::Root {
                            branch: branch.clone(),
                            snapshot: snapshot.clone(),
                            mode,
                        });
                    }
                    if missing_readme {
                        self.spawn_job(Job::Readme {
                            branch: branch.clone(),
                            snapshot,
                            mode,
                        });
                    }
                    if !missing_root {
                        // The root tree is already available, so no `apply_root` reply will arrive to
                        // resume saved directory expansions or a saved selection. README discovery
                        // does not do that either (`apply_readme` only requests README content), so
                        // resume that work here.
                        self.load_expanded(cx);
                        self.resolve_selection(cx);
                    }
                } else {
                    self.load_expanded(cx);
                    self.resolve_selection(cx);
                }
                cx.notify();
                return;
            }
            Ok((snapshot, provenance))
                if self.branch.as_ref().is_some_and(|state| {
                    state.name == branch && state.snapshot.repository == snapshot.repository
                }) =>
            {
                self.replacement = Some((
                    branch,
                    refresh::Target {
                        snapshot,
                        provenance,
                    },
                ));
                self.spawn_replacement();
            }
            Ok((snapshot, provenance)) => {
                let verified_online = provenance
                    .as_ref()
                    .is_some_and(|value| value.origin == RepositoryCacheOrigin::Network);
                self.branch = Some(BranchState {
                    name: branch.clone(),
                    snapshot: snapshot.clone(),
                    snapshot_provenance: provenance,
                    tree: TreeModel::default(),
                    readme: ReadmeState::Unknown,
                });
                self.online_verified = verified_online;
                if verified_online {
                    // This explicit ref lookup verified the commit against the network, so its
                    // tree/README continuations read online even after a summary fallback.
                    self.repository_reads_snapshot_only = false;
                }
                self.error = None;
                self.reader = None;
                self.readme_path = None;
                self.reader_status = ReaderStatus::Loading;
                self.invalidate_rows();
                let mode = self.current_read_mode();
                self.spawn_job(Job::Root {
                    branch: branch.clone(),
                    snapshot: snapshot.clone(),
                    mode,
                });
                self.spawn_job(Job::Readme {
                    branch,
                    snapshot,
                    mode,
                });
            }
            Err(error) => {
                // Failure to resolve a ref is not proof that the still-authorized displayed
                // snapshot disappeared. A real ref/account change cleared it before this read.
                self.settle_after_refresh_error(&error, cx);
                self.error = Some(error);
            }
        }
        cx.notify();
    }

    /// Revision success resumes canceled reads. If it cannot be reached, settle only missing
    /// resources with no current owner; displayed observations and newer requests remain intact.
    fn settle_after_refresh_error(&mut self, error: &PageError, cx: &mut Context<Self>) {
        if self.branch.is_some()
            && self.reader_status == ReaderStatus::Loading
            && self.pending_content.is_none()
        {
            self.reader = None;
            self.reader_status = ReaderStatus::ContentFailed(PageError::new(
                "Document loading was interrupted.",
                Some(error.title.clone()),
                true,
            ));
        }
        let mut tree_changed = false;
        if let Some(state) = self.branch.as_mut() {
            let interrupted = || {
                PageError::new(
                    "Directory loading was interrupted.",
                    Some(error.title.clone()),
                    true,
                )
            };
            if state.tree.root().is_none()
                && state.tree.failure("").is_none()
                && !state.tree.is_loading("")
            {
                state.tree.fail_load("", interrupted());
                tree_changed = true;
            }
            for path in &self.intent.expanded {
                if state.tree.tree(path).is_none()
                    && state.tree.failure(path).is_none()
                    && !state.tree.is_loading(path)
                    && state.tree.child_directory(path).is_ok()
                {
                    state.tree.fail_load(path, interrupted());
                    tree_changed = true;
                }
            }
        }
        if tree_changed {
            self.invalidate_rows();
        }
        self.settle_overview_after_refresh_error(error, cx);
    }

    fn spawn_replacement(&mut self) {
        let Some((branch, target)) = self.replacement.clone() else {
            return;
        };
        self.spawn_job(Job::Replacement {
            branch,
            target,
            intent: self.intent.clone(),
            selection: self.selection.clone(),
            selection_request: self.selection_request,
        });
    }

    fn apply_replacement(
        &mut self,
        reply: ReplacementReply,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((branch, target)) = self.replacement.as_ref() else {
            return;
        };
        if *branch != reply.branch || target.snapshot.commit() != reply.target.snapshot.commit() {
            return;
        }
        // The user may keep browsing the old snapshot while this one prepares. Resolve the newest
        // selection before publishing; never restore an earlier selection from the captured intent.
        if reply.selection_request != self.selection_request {
            self.spawn_replacement();
            return;
        }
        let prepared = match reply.result {
            Ok(prepared) => prepared,
            Err(error) => {
                self.replacement = None;
                self.cache_failures[2] = true;
                self.settle_after_refresh_error(&error, cx);
                self.error = Some(error);
                cx.notify();
                return;
            }
        };
        self.cancel_reader_interactions(cx);
        self.stop_work();
        self.work = Some(Work::new());
        self.branch_request = self.branch_request.wrapping_add(1);
        self.selection_request = self.selection_request.wrapping_add(1);
        self.pending_content = None;
        self.online_verified = reply
            .target
            .provenance
            .as_ref()
            .is_none_or(|p| p.origin == RepositoryCacheOrigin::Network);
        self.branch = Some(BranchState {
            name: reply.branch,
            snapshot: reply.target.snapshot,
            snapshot_provenance: reply.target.provenance,
            tree: prepared.tree,
            readme: prepared.readme,
        });
        self.readme_path = match &self.branch.as_ref().unwrap().readme {
            ReadmeState::Found(descriptor) if self.selection == Selection::Readme => {
                Some(descriptor.path.as_str().to_string())
            }
            _ => None,
        };
        if let Some(path) = self.current_path().map(str::to_string) {
            self.intent
                .expanded
                .extend(RepositoryNavigation::ancestors(&path));
        }
        self.reader = None;
        if let Some(content) = prepared.content {
            self.install_cached_reader(content, None, window, cx);
        }
        self.reader_status = prepared.status;
        self.error = None;
        // Keep the tree's scroll handle, expansion intent and valid cursor; missing paths have no
        // selected row in the new tree and an explicit reader terminal state.
        if self.cursor.as_ref().is_some_and(|path| {
            self.branch
                .as_ref()
                .unwrap()
                .tree
                .entry_kind(path)
                .is_none()
        }) {
            self.cursor = self
                .current_path()
                .filter(|path| {
                    self.branch
                        .as_ref()
                        .unwrap()
                        .tree
                        .entry_kind(path)
                        .is_some()
                })
                .map(str::to_string);
        }
        self.invalidate_rows();
        self.load_expanded(cx);
        cx.notify();
    }

    fn apply_root(
        &mut self,
        branch: String,
        commit: ObjectSha,
        result: Result<DirectoryTree, PageError>,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = self.branch.as_mut() else {
            return;
        };
        if state.name != branch || state.commit() != &commit {
            return;
        }
        match result {
            Ok(tree) => {
                state.tree.set_root(tree);
                self.invalidate_rows();
                self.load_expanded(cx);
                self.resolve_selection(cx);
            }
            Err(error) => {
                state.tree.fail_load("", error.clone());
                self.invalidate_rows();
                self.settle_after_refresh_error(&error, cx);
                self.error = Some(error);
            }
        }
        cx.notify();
    }

    fn apply_readme(
        &mut self,
        branch: String,
        commit: ObjectSha,
        result: Result<ReadmeState, PageError>,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = self.branch.as_mut() else {
            return;
        };
        if state.name != branch || state.commit() != &commit {
            return;
        }
        state.readme = match result {
            Ok(readme) => readme,
            Err(error) => ReadmeState::Failed(error),
        };
        if self.selection == Selection::Readme {
            self.request_readme_content(cx);
        }
        cx.notify();
    }

    fn apply_directory(
        &mut self,
        branch: String,
        commit: ObjectSha,
        path: String,
        mode: RepositoryCacheMode,
        result: Result<DirectoryTree, PageError>,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = self.branch.as_mut() else {
            return;
        };
        if state.name != branch || state.commit() != &commit {
            return;
        }
        // A result for a read this page has already superseded (a cache-only pass replaced by the
        // verified online chain) must not publish content or a failure the retry owns.
        if !state.tree.matches_pending(&path, mode) {
            return;
        }
        match result {
            Ok(tree) if path.is_empty() => {
                state.tree.set_root(tree);
                self.error = None;
            }
            Ok(tree) => state.tree.set_children(tree),
            Err(error) => state.tree.fail_load(&path, error),
        }
        let failure = state.tree.failure(&path).cloned();
        // Every saved file depends on the root, including root-level files with no named ancestors.
        let selection_depends_on_directory = self.selection.path().is_some_and(|selected| {
            path.is_empty() || RepositoryNavigation::ancestors(selected).contains(&path)
        });
        if failure.is_none()
            && matches!(self.reader_status, ReaderStatus::ContentFailed(_))
            && selection_depends_on_directory
        {
            self.reader_status = ReaderStatus::Loading;
        }
        self.invalidate_rows();
        // A selection waiting on *this* directory has to end in a terminal state
        // rather than stay Loading; others keep what they were showing.
        if let Some(error) = failure
            && selection_depends_on_directory
        {
            self.reader = None;
            self.reader_status = ReaderStatus::ContentFailed(PageError::new(
                "A parent directory could not be read.",
                Some(format!("`{path}`: {}", error.title)),
                error.retryable,
            ));
        }
        // A pending selection or a deeper expanded directory may have been
        // waiting for this tree.
        self.load_expanded(cx);
        self.resolve_selection(cx);
        cx.notify();
    }

    fn apply_content(
        &mut self,
        content: ContentReply,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ContentReply {
            branch,
            commit,
            role,
            selection_request,
            path,
            result,
        } = content;
        let Some(state) = self.branch.as_ref() else {
            return;
        };
        if state.name != branch || state.commit() != &commit {
            return;
        }
        // A result for a document the user has already moved away from must not
        // replace the current one.
        if selection_request != self.selection_request || !role.matches(&self.selection) {
            return;
        }
        self.pending_content = None;
        match result {
            Ok(content) => {
                if content.identity.path().as_str() != path {
                    return;
                }
                let provider = self.image_provider_for(&content);
                self.install_cached_reader(content, provider, window, cx);
                self.reader_status = ReaderStatus::Showing;
            }
            Err(error) => {
                self.reader = None;
                self.reader_status = ReaderStatus::ContentFailed(error);
            }
        }
        cx.notify();
    }

    /// Installs one prepared document as the reader for the current fixed commit and selection.
    ///
    /// The reader keeps its own link, image and selection lifecycle, so both the online content job
    /// and the cache-first bundle must create it the same way.
    fn install_cached_reader(
        &mut self,
        content: PreparedContent,
        provider: Option<Arc<dyn ImageProvider>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let path = content.identity.path().as_str().to_string();
        let kind = DocumentKind::for_path(&path);
        let provider = provider.or_else(|| self.image_provider_for(&content));
        let reader = cx.new(|cx| {
            let mut reader = ReaderView::from_prepared(content, kind, window, cx);
            reader.set_markdown_layout(crate::ui::reader::MarkdownLayout::Repository, cx);
            reader.set_image_limits(self.services.image_limits.clone(), cx);
            reader.set_image_provider(provider, cx);
            reader
        });
        self.bind_reader_actions(&reader, cx);
        self.reader = Some(reader);
    }

    /// A retained reader keeps its selection/scroll but its callbacks must follow request identity.
    fn bind_reader_actions(&self, reader: &Entity<ReaderView>, cx: &mut Context<Self>) {
        let page = cx.entity().downgrade();
        let generation = self.generation;
        let branch_request = self.branch_request;
        let selected_request = self.selection_request;
        reader.update(cx, |reader, _| {
            reader.on_action(Rc::new(move |action, window, cx| {
                // The callback runs inside ReaderView::update. Defer the host action so
                // cancelling/replacing that reader cannot re-enter the entity currently
                // dispatching the link.
                let page = page.clone();
                window.defer(cx, move |window, cx| {
                    let _ = page.update(cx, |page, cx| {
                        if page.active
                            && page.generation == generation
                            && page.branch_request == branch_request
                            && page.selection_request == selected_request
                            && page.session.as_ref().is_some_and(RepositorySession::verify)
                        {
                            page.on_reader_action(action, window, cx);
                        }
                    });
                });
            }));
        });
    }

    /// Routes a reader link press. External URLs are handed to the host; a
    /// same-repository, same-commit relative link is followed inside this page
    /// generation, so the fixed commit and authorization stay identical.
    fn on_reader_action(
        &mut self,
        action: ReaderAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.active
            || !self.session.as_ref().is_some_and(RepositorySession::verify)
            || !self.cache_allowed()
        {
            self.check_authorization(cx);
            return;
        }
        let ReaderAction::Link(target) = action;
        match target {
            LinkTarget::External { url } => self.emit(PageAction::OpenExternal(url), window, cx),
            LinkTarget::Repository(link) => {
                let Some(branch) = self.branch.as_ref() else {
                    return;
                };
                let commit = branch.commit().as_str().to_string();
                let same_repository = self
                    .details
                    .as_ref()
                    .map(|details| {
                        details
                            .identity
                            .locator()
                            .owner()
                            .eq_ignore_ascii_case(&link.owner)
                            && details
                                .identity
                                .locator()
                                .name()
                                .eq_ignore_ascii_case(&link.name)
                    })
                    .unwrap_or(false);
                if !same_repository {
                    self.emit(
                        PageAction::LinkNotFollowed {
                            path: link.path,
                            reason: "The link points at a different repository; this page keeps its own authorization and commit."
                                .to_string(),
                        },
                        window,
                        cx,
                    );
                    return;
                }
                if link.commit != commit {
                    self.emit(
                        PageAction::LinkNotFollowed {
                            path: link.path,
                            reason: "The link names a different commit than the one on screen."
                                .to_string(),
                        },
                        window,
                        cx,
                    );
                    return;
                }
                self.select_file(&link.path, cx);
            }
            LinkTarget::Anchor { .. } | LinkTarget::Refused { .. } => {}
            LinkTarget::WorkReference(locator) => {
                if let Some(context) = self.context.clone() {
                    self.emit(
                        PageAction::OpenWorkReference { context, locator },
                        window,
                        cx,
                    );
                }
            }
            LinkTarget::User { login } => {
                // A README mention navigates through the same validated profile
                // route as a work-item author.
                if let Some(context) = self.context.clone() {
                    self.emit(
                        PageAction::OpenWorkItemAuthor { context, login },
                        window,
                        cx,
                    );
                }
            }
        }
    }

    pub(super) fn repository_action(
        &mut self,
        star: bool,
        binding: crate::ui::repository_overview::OverviewBinding,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.repository_binding().as_ref() != Some(&binding) {
            return;
        }
        if star {
            self.press_star(cx);
            return;
        }
        if self.fork_mutations_enabled {
            self.emit(PageAction::ForkRequested { binding }, window, cx);
        }
    }

    fn star_binding(&self) -> Option<crate::ui::repository_overview::OverviewBinding> {
        let repository = self.details.as_ref()?.identity.clone();
        let account = self.context.as_ref()?.auth().account.clone();
        let binding = crate::ui::repository_overview::OverviewBinding::new(
            account,
            repository,
            self.generation,
        );
        (self.active && self.session.as_ref().is_some_and(RepositorySession::verify))
            .then_some(binding)
    }

    fn star_service(&mut self) -> Option<RepositoryActionService> {
        let session = self.session.clone()?;
        let service = RepositoryActionService::new(&session, &self.services.accounts).ok()?;
        if Some(service.context()) == self.context.as_ref() && service.verify() {
            Some(service)
        } else {
            None
        }
    }

    fn start_star_read(&mut self, cx: &mut Context<Self>) {
        if self.star_work.is_some() || !self.mutations_enabled {
            return;
        }
        // A repository summary loaded from the offline cache means the network
        // was unreachable; do not send a follow-up Star status request until
        // the page is refreshed online.
        if self
            .details_provenance
            .as_ref()
            .is_some_and(|prov| prov.origin == RepositoryCacheOrigin::Snapshot)
        {
            self.star.observed = None;
            self.star.phase = StarPhase::Idle;
            return;
        }
        let Some(binding) = self.star_binding() else {
            return;
        };
        let Some(service) = self.star_service() else {
            self.check_authorization(cx);
            return;
        };
        self.star.phase = StarPhase::Loading;
        self.submit_star(binding, service, StarSubmission::Observe);
        cx.notify();
    }

    /// Reconcile again after an unknown transport result. This starts a new
    /// GET only; it never reconstructs or replays the uncertain PUT/DELETE.
    pub fn retry_star(&mut self, cx: &mut Context<Self>) {
        if self.star_work.is_some() {
            return;
        }
        self.star_request = self.star_request.wrapping_add(1);
        self.start_star_read(cx);
    }

    fn press_star(&mut self, cx: &mut Context<Self>) {
        if !self.mutations_enabled || self.star_work.is_some() || self.is_showing_cached_snapshot()
        {
            return;
        }
        let Some(observed) = self.star.observed else {
            // No optimistic toggle before the first status response exists.
            self.start_star_read(cx);
            return;
        };
        let Some(binding) = self.star_binding() else {
            return;
        };
        let Some(service) = self.star_service() else {
            self.check_authorization(cx);
            return;
        };
        let desired = observed.toggled();
        self.star_write_generation = self.star_write_generation.wrapping_add(1);
        self.star.phase = StarPhase::Writing { desired };
        self.submit_star(binding, service, StarSubmission::Write(desired));
        cx.notify();
    }

    fn submit_star(
        &mut self,
        binding: crate::ui::repository_overview::OverviewBinding,
        service: RepositoryActionService,
        submission: StarSubmission,
    ) {
        self.star_request = self.star_request.wrapping_add(1);
        let request = self.star_request;
        let work = Work::new();
        let cancel = work.token();
        let context = service.context().clone();
        let inbox = self.star_inbox.clone();
        let alive = self.alive.clone();
        let repository = binding.repository.clone();
        let limits = self.services.limits.repository.clone();
        self.star_work = Some(StarWork {
            service: service.clone(),
            work,
            binding: binding.clone(),
            request,
        });
        self.star_request = request;
        let spawned = self.services.executor.handle().spawn(async move {
            let result = match submission {
                StarSubmission::Observe => {
                    service.refresh_starred(&repository, &limits, cancel).await
                }
                StarSubmission::Write(desired) => {
                    service
                        .set_starred(&repository, desired, &limits, cancel)
                        .await
                }
            };
            let body = StarReplyBody::Changed(Box::new(result.map(|scoped| scoped.value)));
            if *alive.borrow() {
                inbox.lock().expect("star inbox").push_back(StarReply {
                    binding,
                    context,
                    request,
                    body,
                });
            }
        });
        if spawned.is_err() {
            self.star_work = None;
            self.star.phase = StarPhase::Failed {
                message: "Background services are closing; the Star action was not submitted."
                    .into(),
            };
        }
    }

    fn star_accepts(
        &self,
        binding: &crate::ui::repository_overview::OverviewBinding,
        request: u64,
    ) -> bool {
        self.active
            && self.star_request == request
            && self.star_work.as_ref().is_some_and(|work| {
                work.request == request && work.binding == *binding && work.service.verify()
            })
            && self.star_binding().as_ref() == Some(binding)
    }

    fn drain_star(&mut self, cx: &mut Context<Self>) {
        let mut accepted = false;
        let replies: Vec<StarReply> = self
            .star_inbox
            .lock()
            .expect("star inbox")
            .drain(..)
            .collect();
        for reply in replies {
            if !self.star_accepts(&reply.binding, reply.request)
                || self.context.as_ref() != Some(&reply.context)
                || !self
                    .services
                    .accounts
                    .repo_service()
                    .is_current(&reply.context)
            {
                continue;
            }
            self.star_work = None;
            accepted = true;
            match reply.body {
                StarReplyBody::Changed(result) if result.is_ok() => {
                    let outcome = result.expect("checked Ok");
                    self.star.observed = Some(outcome.observation.state);
                    match outcome.summary {
                        Ok(mut details) => {
                            if let Some(previous) = &mut self.details
                                && previous.identity == details.identity
                            {
                                // Star refreshes the ordinary summary. Overview metadata has
                                // its own read lifecycle, including the license resource.
                                details.metadata = previous.metadata.take();
                            }
                            self.details = Some(details);
                            self.star.phase = StarPhase::Ready;
                        }
                        Err(error) => {
                            self.star.phase = StarPhase::Failed {
                                message: format!(
                                    "The starred state was observed, but the repository summary could not be refreshed: {error}"
                                ),
                            };
                        }
                    }
                }
                StarReplyBody::Changed(result) => {
                    self.apply_star_error(result.expect_err("Ok handled above"));
                }
            }
        }
        if accepted {
            cx.notify();
        }
    }

    fn apply_star_error(&mut self, error: RepositoryActionError) {
        if matches!(
            error,
            RepositoryActionError::GitHub(crate::domain::GitHubError::StaleContext)
        ) {
            return;
        }
        // Keep the last actual server observation; never flip it
        // optimistically or replace it with a desired local state.
        self.star.phase = StarPhase::Failed {
            message: error.to_string(),
        };
    }

    fn work_item_author_action(
        &self,
        metadata: &crate::domain::work_item::RowMetadata,
        cx: &Context<Self>,
    ) -> Option<crate::ui::work_item_row::RowAction> {
        let login = metadata.author_login()?.to_string();
        self.on_action.as_ref()?;
        let context = self.context.clone()?;
        let tab = self.tab;
        let generation = self.generation;
        let weak = cx.weak_entity();
        Some(Rc::new(move |window, cx| {
            let _ = weak.update(cx, |page, cx| {
                page.check_authorization(cx);
                if page.active
                    && page.generation == generation
                    && page.tab == tab
                    && page.context.as_ref() == Some(&context)
                {
                    page.emit(
                        PageAction::OpenWorkItemAuthor {
                            context: context.clone(),
                            login: login.clone(),
                        },
                        window,
                        cx,
                    );
                }
            });
        }))
    }

    fn emit(&mut self, action: PageAction, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(handler) = self.on_action.clone() {
            handler(action, window, cx);
        }
    }

    // ---- tree keyboard navigation ----

    /// Moves the tree cursor by `delta` visible rows.
    fn move_cursor(&mut self, delta: isize, cx: &mut Context<Self>) {
        let rows = self.refresh_rows();
        if rows.is_empty() {
            return;
        }
        let current = self
            .cursor
            .as_deref()
            .and_then(|path| rows.iter().position(|row| row.path == path));
        let next = match current {
            Some(index) => {
                let target = index as isize + delta;
                target.clamp(0, rows.len() as isize - 1) as usize
            }
            None => 0,
        };
        let path = rows[next].path.clone();
        self.cursor = Some(path.clone());
        self.reveal_row(&path, cx);
        cx.notify();
    }

    /// Enters the tree, starting at the current selection or the first row.
    fn focus_cursor(&mut self, cx: &mut Context<Self>) {
        if self.cursor.is_none() {
            self.cursor = self
                .current_path()
                .map(str::to_string)
                .or_else(|| self.rows.first().map(|row| row.path.clone()));
        }
        cx.notify();
    }

    /// Left: collapse the current directory, or climb to its parent.
    fn cursor_left(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.cursor.clone() else {
            return;
        };
        let rows = self.refresh_rows();
        let Some(row) = rows.iter().find(|row| row.path == path) else {
            return;
        };
        if row.kind == (TreeRowKind::Directory { expanded: true }) {
            self.collapse_directory(&path, cx);
            return;
        }
        let parent = row.parent.clone();
        if !parent.is_empty() {
            self.cursor = Some(parent);
            self.reveal_row(&self.cursor.clone().unwrap_or_default(), cx);
            cx.notify();
        }
    }

    /// Right: expand the current directory, or step into its first child.
    fn cursor_right(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.cursor.clone() else {
            return;
        };
        let rows = self.refresh_rows();
        let Some(row) = rows.iter().find(|row| row.path == path) else {
            return;
        };
        match row.kind {
            TreeRowKind::Directory { expanded: false } => {
                self.expand_directory(&path, cx);
            }
            TreeRowKind::Directory { expanded: true } => {
                if let Some(index) = rows.iter().position(|row| row.path == path)
                    && let Some(child) = rows.get(index + 1)
                    && child.depth > row.depth
                {
                    let child = child.path.clone();
                    self.cursor = Some(child.clone());
                    self.reveal_row(&child, cx);
                    cx.notify();
                }
            }
            _ => {}
        }
    }

    /// Enter: activate the current row (toggle a directory, open a file).
    fn cursor_activate(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.cursor.clone() else {
            return;
        };
        let rows = self.refresh_rows();
        let Some(row) = rows.iter().find(|row| row.path == path) else {
            return;
        };
        match row.kind {
            TreeRowKind::Directory { .. } => self.toggle_directory(&path, cx),
            TreeRowKind::File => self.select_file(&path, cx),
            TreeRowKind::Symlink | TreeRowKind::Submodule | TreeRowKind::Unknown => {
                self.select_file(&path, cx)
            }
        }
    }

    /// Scrolls a row into view through the list's own scroll target.
    fn reveal_row(&mut self, path: &str, cx: &mut Context<Self>) {
        let rows = self.refresh_rows();
        let Some(index) = rows.iter().position(|row| row.path == path) else {
            return;
        };
        self.tree_motion.cancel();
        self.tree_scroll
            .scroll_to_item(index, gpui::ScrollStrategy::Nearest);
        cx.notify();
    }

    /// The tree's key handler, exposed to the view. Only plain navigation keys
    /// are consumed so the platform, IME and the reader's text selection keep
    /// their own events.
    pub(crate) fn press_tree_key_event(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.on_tree_key(event, window, cx)
    }

    fn on_tree_key(&mut self, event: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        // Only plain navigation keys; modified keys belong to the platform, the
        // reader's selection and IME.
        if event.keystroke.modifiers.modified() {
            return;
        }
        match key {
            "down" => self.move_cursor(1, cx),
            "up" => self.move_cursor(-1, cx),
            "left" => self.cursor_left(cx),
            "right" => self.cursor_right(cx),
            "home" => {
                if let Some(path) = self.refresh_rows().first().map(|row| row.path.clone()) {
                    self.cursor = Some(path.clone());
                    self.reveal_row(&path, cx);
                    cx.notify();
                }
            }
            "end" => {
                if let Some(path) = self.refresh_rows().last().map(|row| row.path.clone()) {
                    self.cursor = Some(path.clone());
                    self.reveal_row(&path, cx);
                    cx.notify();
                }
            }
            "enter" | "space" => self.cursor_activate(cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    // ---- background work ----

    /// Builds the README picture provider for one document generation.
    ///
    /// Repository pictures are read at the document's fixed commit through this
    /// page's own authorized session and, when the account has a persistent cache
    /// binding, through `RepositoryImageService::with_cache`. External images keep
    /// their credential-free HTTPS path. Without a usable external fetcher the
    /// provider is omitted and the reader keeps its honest placeholders.
    fn image_provider_for(&self, content: &PreparedContent) -> Option<Arc<dyn ImageProvider>> {
        let details = self.details.as_ref()?;
        let identity = details.identity.clone();
        // The reader document must belong to the repository this page authorized.
        if !content
            .identity
            .repository()
            .locator()
            .owner()
            .eq_ignore_ascii_case(identity.locator().owner())
            || !content
                .identity
                .repository()
                .locator()
                .name()
                .eq_ignore_ascii_case(identity.locator().name())
        {
            return None;
        }
        let session = self.session.clone()?;
        let external = match &self.services.external_images {
            Some(external) => external.clone(),
            None => match ReqwestExternalImages::new() {
                Ok(client) => Arc::new(client) as Arc<dyn ExternalImageBytes>,
                Err(_) => return None,
            },
        };
        let cache = self.cache_binding.as_ref().map(|binding| {
            (
                binding.store().clone(),
                binding.scope().clone(),
                details.visibility == RepoVisibility::Private,
            )
        });
        let service = RepositoryImageService::with_cache(
            session,
            identity,
            self.services.executor.clone(),
            external,
            self.services.image_limits.clone(),
            cache,
        );
        Some(Arc::new(service) as Arc<dyn ImageProvider>)
    }

    /// The numeric repository identity the job's read belongs to, when the page
    /// already knows it. The repository summary job resolves it, so it has none.
    fn job_repository_id(&self, job: &Job) -> Option<u64> {
        match job {
            Job::Repository { .. } | Job::Snapshot { .. } => None,
            Job::Branches { identity, .. }
            | Job::Revision { identity, .. }
            | Job::Root {
                snapshot:
                    RepoSnapshot {
                        repository: identity,
                        ..
                    },
                ..
            }
            | Job::Readme {
                snapshot:
                    RepoSnapshot {
                        repository: identity,
                        ..
                    },
                ..
            } => Some(identity.id()),
            Job::Directory { handle, .. } => Some(handle.repository().id()),
            Job::Replacement { target, .. } => Some(target.snapshot.repository.id()),
            Job::Content { identity, .. } => Some(identity.repository().id()),
        }
    }

    /// The displayed resource a job's result will replace.
    fn job_slot(job: &Job) -> AuthSlot {
        match job {
            Job::Repository { .. } | Job::Snapshot { .. } => AuthSlot::Repository,
            Job::Branches { .. } => AuthSlot::Branches,
            Job::Revision { .. }
            | Job::Root { .. }
            | Job::Readme { .. }
            | Job::Replacement { .. } => AuthSlot::Revision,
            Job::Directory { .. } | Job::Content { .. } => AuthSlot::Content,
        }
    }

    fn cache_hint(&self) -> Option<CacheHint> {
        let binding = self.cache_binding.as_ref()?;
        Some(CacheHint {
            store: binding.store().clone(),
            scope: binding.scope().clone(),
        })
    }

    /// Starts the cache-first pass for this generation.
    ///
    /// It runs beside the ordinary online chain (never in front of it, and never instead of it), so a
    /// pending network request is not gated on cache I/O. Its single reply may only fill a page that
    /// is still empty; the online chain replaces it as its own results arrive.
    fn spawn_snapshot(&mut self) {
        let (Some(session), Some(context)) = (self.session.clone(), self.context.clone()) else {
            return;
        };
        let Some(cancel) = self.work.as_ref().map(Work::token) else {
            return;
        };
        let Some(cached) = self.cached_session.clone() else {
            return;
        };
        let authorization = self.cache_binding.as_ref().and_then(|binding| {
            Self::capture_authorization(binding.store(), binding.scope(), None)
        });
        let inbox = self.inbox.clone();
        let alive = self.alive.clone();
        let generation = self.generation;
        let branch_request = self.branch_request;
        let limits = self.services.limits.clone();
        let job = Job::Snapshot {
            locator: self.locator.clone(),
            hint: self.cache_hint(),
            intent: self.intent.clone(),
        };
        let spawned = self.services.executor.handle().spawn(async move {
            let body = run_job(Some(&cached), &session, job, &limits, cancel).await;
            if *alive.borrow() {
                inbox
                    .lock()
                    .expect("repository page inbox")
                    .push_back(Message {
                        generation,
                        branch_request,
                        authorization,
                        context,
                        preliminary: true,
                        body,
                        _in_flight: None,
                    });
            }
        });
        let _ = spawned;
    }

    fn spawn_job(&mut self, job: Job) {
        let Some(session) = self.session.clone() else {
            return;
        };
        let Some(context) = self.context.clone() else {
            return;
        };
        let Some((cancel, in_flight)) = self
            .work
            .as_ref()
            .map(|work| (work.token(), work.track_job()))
        else {
            return;
        };
        let cached = self.cached_session.clone();
        // Capture the in-process invalidation token *before* the read starts and
        // carry it with the reply. A revocation/PAT replacement/rejection that
        // happens while the read runs therefore invalidates the reply itself; a
        // later successful read cannot revive it.
        let repository_id = self.job_repository_id(&job);
        let authorization = self.cache_binding.as_ref().and_then(|binding| {
            Self::capture_authorization(binding.store(), binding.scope(), repository_id)
        });
        let inbox = self.inbox.clone();
        let alive = self.alive.clone();
        let generation = self.generation;
        let branch_request = self.branch_request;
        let limits = self.services.limits.clone();
        let spawned = self.services.executor.handle().spawn(async move {
            let body = run_job(cached.as_ref(), &session, job, &limits, cancel).await;
            if *alive.borrow() {
                inbox
                    .lock()
                    .expect("repository page inbox")
                    .push_back(Message {
                        generation,
                        branch_request,
                        authorization,
                        context,
                        preliminary: false,
                        body,
                        _in_flight: Some(in_flight),
                    });
            }
        });
        if spawned.is_err() {
            // A submit failure leaves no live request to settle the retained summary outcome.
            self.repository_summary_pending = false;
            self.error = Some(PageError::new(
                "Background services are closing.",
                Some(
                    "The read was not submitted because the network executor is shutting down."
                        .to_string(),
                ),
                true,
            ));
        }
    }

    pub(crate) fn tree_base_handle(&self) -> gpui::ScrollHandle {
        self.tree_scroll.0.borrow().base_handle.clone()
    }
}

impl Focusable for RepositoryPage {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.tree_focus.clone()
    }
}

enum Job {
    Repository {
        locator: RepositoryLocator,
        star_write_generation: u64,
        mode: RepositoryCacheMode,
        hint: Option<CacheHint>,
    },
    /// Reads everything the page needs from the persisted snapshot, without the network.
    Snapshot {
        locator: RepositoryLocator,
        hint: Option<CacheHint>,
        intent: RepositoryNavigation,
    },
    Replacement {
        branch: String,
        target: refresh::Target,
        intent: RepositoryNavigation,
        selection: Selection,
        selection_request: u64,
    },
    Branches {
        identity: RepositoryIdentity,
        mode: RepositoryCacheMode,
    },
    Revision {
        branch: String,
        request: u64,
        identity: RepositoryIdentity,
        mode: RepositoryCacheMode,
    },
    Root {
        branch: String,
        snapshot: RepoSnapshot,
        mode: RepositoryCacheMode,
    },
    Readme {
        branch: String,
        snapshot: RepoSnapshot,
        mode: RepositoryCacheMode,
    },
    Directory {
        branch: String,
        commit: ObjectSha,
        path: String,
        handle: SnapshotDirectory,
        mode: RepositoryCacheMode,
    },
    Content {
        branch: String,
        commit: ObjectSha,
        role: Role,
        selection_request: u64,
        identity: BlobIdentity,
        mode: RepositoryCacheMode,
    },
}

/// Runs exactly one service call. Sequencing stays in the foreground so every
/// result is checked before the next step is requested. A missing cache binding
/// keeps the original online path; an available binding adds snapshot provenance
/// and the explicit offline fallback.
async fn run_job(
    session: Option<&CachedRepositorySession>,
    plain: &RepositorySession,
    job: Job,
    limits: &PageLimits,
    cancel: CancellationToken,
) -> Body {
    match job {
        Job::Repository {
            locator,
            star_write_generation,
            mode,
            hint,
        } => {
            let known = match &hint {
                Some(hint) => read_identity(hint, &locator).await,
                None => None,
            };
            let result = match (session, known) {
                (Some(cached), Some(identity)) => {
                    match cached
                        .repository(&identity, &limits.repository, mode, cancel.clone())
                        .await
                    {
                        Ok(scoped) => Ok((scoped.value.value, Some(scoped.value.provenance))),
                        // A live read may legitimately discover a different
                        // numeric repository behind the same name (delete and
                        // re-create). The online path stays authoritative and the
                        // refreshed identity replaces the stale hint below.
                        Err(RepositoryCacheError::Online(RepositoryError::InvalidResponse {
                            ..
                        })) if mode != RepositoryCacheMode::OfflineOnly => plain
                            .repository_summary(locator.clone(), &limits.repository, cancel)
                            .await
                            .map(|Scoped { value, .. }| (value, None))
                            .map_err(|error| PageError::from_repository(&error)),
                        Err(error) => Err(PageError::from(error)),
                    }
                }
                // The numeric id is not known yet (first activation after a
                // restart without an index entry, or after a cache clear).
                // Resolve it with the ordinary authorized read, remember it for
                // later activations, and publish through the cached adapter so
                // the summary itself is persisted too.
                (Some(cached), None) if mode != RepositoryCacheMode::OfflineOnly => match plain
                    .repository(locator.clone(), &limits.repository, cancel.clone())
                    .await
                {
                    Ok(Scoped { value, .. }) => {
                        let identity = value.identity.clone();
                        match cached
                            .repository(
                                &identity,
                                &limits.repository,
                                RepositoryCacheMode::OnlinePreferred,
                                cancel,
                            )
                            .await
                        {
                            Ok(scoped) => Ok((scoped.value.value, Some(scoped.value.provenance))),
                            Err(_) => Ok((value, None)),
                        }
                    }
                    Err(error) => Err(PageError::from_repository(&error)),
                },
                _ => plain
                    .repository_summary(locator.clone(), &limits.repository, cancel)
                    .await
                    .map(|Scoped { value, .. }| (value, None))
                    .map_err(|error| PageError::from_repository(&error)),
            };
            if let (Some(hint), Ok((details, _))) = (hint, &result) {
                write_identity(hint.clone(), details.identity.clone()).await;
            }
            Body::Repository {
                result,
                star_write_generation,
            }
        }
        // The cache-first pass deliberately reads through `OfflineOnly` only: it must never turn
        // into a hidden network request, and every part of the bundle comes from the same persisted
        // account partition. Anything missing simply leaves that part of the page to the online
        // chain, so a partial snapshot never fabricates an empty tree or README.
        Job::Snapshot {
            locator,
            hint,
            intent,
        } => {
            let Some(cached) = session else {
                return Body::Snapshot(Box::new(SnapshotBundle::empty()));
            };
            let known = match &hint {
                Some(hint) => read_identity(hint, &locator).await,
                None => None,
            };
            let Some(identity) = known else {
                return Body::Snapshot(Box::new(SnapshotBundle::empty()));
            };
            let details = cached
                .repository(
                    &identity,
                    &limits.repository,
                    RepositoryCacheMode::OfflineOnly,
                    cancel.clone(),
                )
                .await
                .ok()
                .map(|scoped| (scoped.value.value, scoped.value.provenance));
            let Some((details, details_provenance)) = details else {
                return Body::Snapshot(Box::new(SnapshotBundle::empty()));
            };
            let branches = cached
                .branches(
                    &identity,
                    &limits.repository,
                    RepositoryCacheMode::OfflineOnly,
                    cancel.clone(),
                )
                .await
                .ok()
                .map(|scoped| (scoped.value.value, scoped.value.provenance));
            let chosen = match &branches {
                Some((outcome, _)) => match branch_choice(
                    outcome,
                    details.default_branch.as_ref(),
                    intent.branch.as_deref(),
                ) {
                    BranchChoice::Selected(branch) => Some(branch.as_str().to_string()),
                    BranchChoice::None { .. } => None,
                },
                None => intent
                    .branch
                    .as_deref()
                    .and_then(|name| DynamicRef::new(name).ok())
                    .or_else(|| details.default_branch.clone())
                    .map(|reference| reference.as_str().to_string()),
            };
            let Some(branch) = chosen else {
                return Body::Snapshot(Box::new(SnapshotBundle {
                    details: Some((details, details_provenance)),
                    branches,
                    ..SnapshotBundle::empty()
                }));
            };
            let spec = RevisionSpec::Ref(DynamicRef::new(branch.clone()).expect("validated ref"));
            let revision = cached
                .revision(
                    &identity,
                    spec,
                    &limits.repository,
                    RepositoryCacheMode::OfflineOnly,
                    cancel.clone(),
                )
                .await
                .ok()
                .map(|scoped| (scoped.value.value, scoped.value.provenance));
            let Some((snapshot, revision_provenance)) = revision else {
                return Body::Snapshot(Box::new(SnapshotBundle {
                    details: Some((details, details_provenance)),
                    branches,
                    ..SnapshotBundle::empty()
                }));
            };
            let root = cached
                .directory(
                    &SnapshotDirectory::root(&snapshot),
                    &limits.repository,
                    RepositoryCacheMode::OfflineOnly,
                    cancel.clone(),
                )
                .await
                .ok()
                .map(|scoped| scoped.value.value);
            let readme = cached
                .readme(
                    &snapshot,
                    &limits.repository,
                    RepositoryCacheMode::OfflineOnly,
                    cancel.clone(),
                )
                .await
                .ok()
                .map(|scoped| ReadmeState::from_discovery(Ok(scoped.value.value)));
            // Resolve a saved file selection the same way the page does: walk its ancestors so a
            // nested file (`src/main.rs`) still reopens from the snapshot instead of silently
            // falling back to the README. Every read stays offline; anything missing leaves the
            // selection to the online chain.
            let mut children = Vec::new();
            let mut resolved = None;
            if let (Some(path), Some(root_tree)) = (intent.path.as_deref(), root.as_ref()) {
                let mut loaded: std::collections::BTreeMap<String, DirectoryTree> =
                    std::collections::BTreeMap::new();
                loaded.insert(String::new(), root_tree.clone());
                let mut complete = true;
                for ancestor in RepositoryNavigation::ancestors(path) {
                    let parent = RepositoryNavigation::parent(&ancestor);
                    let name = RepositoryNavigation::name(&ancestor);
                    let Some(parent_tree) = loaded.get(parent) else {
                        complete = false;
                        break;
                    };
                    let Some(index) = parent_tree.entries.iter().position(|entry| {
                        entry.path.as_str() == name
                            && matches!(entry.kind, TreeEntryKind::Directory)
                    }) else {
                        complete = false;
                        break;
                    };
                    let Ok(handle) = parent_tree.child_directory(index) else {
                        complete = false;
                        break;
                    };
                    match cached
                        .directory(
                            &handle,
                            &limits.repository,
                            RepositoryCacheMode::OfflineOnly,
                            cancel.clone(),
                        )
                        .await
                    {
                        Ok(scoped) => {
                            let tree = scoped.value.value;
                            loaded.insert(ancestor.clone(), tree.clone());
                            children.push(tree);
                        }
                        Err(_) => {
                            complete = false;
                            break;
                        }
                    }
                }
                if complete {
                    let parent = RepositoryNavigation::parent(path);
                    let name = RepositoryNavigation::name(path);
                    if let Some(parent_tree) = loaded.get(parent)
                        && let Some(index) = file_entry(parent_tree, name)
                        && let Ok(identity) = BlobIdentity::from_file(parent_tree, index)
                    {
                        let content = cached
                            .content(
                                &identity,
                                &limits.blob,
                                RepositoryCacheMode::OfflineOnly,
                                cancel.clone(),
                            )
                            .await
                            .ok()
                            .map(|scoped| scoped.value.value);
                        resolved = Some((Selection::File(path.to_string()), content));
                    }
                }
            }
            let (selection, content) = match resolved {
                Some(found) => found,
                // The snapshot could not resolve the saved file. Keep the file selected so the
                // online chain restores it instead of the page silently returning to the README.
                None if intent.path.is_some() => (
                    Selection::File(intent.path.clone().unwrap_or_default()),
                    None,
                ),
                None => {
                    let content = match &readme {
                        Some(ReadmeState::Found(descriptor)) => {
                            let identity = BlobIdentity::from_readme(descriptor);
                            cached
                                .content(
                                    &identity,
                                    &limits.blob,
                                    RepositoryCacheMode::OfflineOnly,
                                    cancel.clone(),
                                )
                                .await
                                .ok()
                                .map(|scoped| scoped.value.value)
                        }
                        _ => None,
                    };
                    (Selection::Readme, content)
                }
            };
            Body::Snapshot(Box::new(SnapshotBundle {
                details: Some((details, details_provenance)),
                branches,
                branch: Some(branch),
                snapshot: Some((snapshot, revision_provenance)),
                root,
                children,
                readme,
                content,
                selection,
            }))
        }
        Job::Replacement {
            branch,
            target,
            intent,
            selection,
            selection_request,
        } => {
            let result = refresh::prepare(
                session,
                plain,
                &target.snapshot,
                intent,
                selection,
                limits,
                cancel,
            )
            .await;
            Body::Replacement(Box::new(ReplacementReply {
                branch,
                target,
                selection_request,
                result,
            }))
        }
        Job::Branches { identity, mode } => Body::Branches(match session {
            Some(cached) => cached
                .branches(&identity, &limits.repository, mode, cancel)
                .await
                .map(|Scoped { value, .. }| (value.value, Some(value.provenance)))
                .map_err(PageError::from),
            None => plain
                .branches(&identity, &limits.repository, cancel)
                .await
                .map(|Scoped { value, .. }| (value, None))
                .map_err(|error| PageError::from_repository(&error)),
        }),
        Job::Revision {
            branch,
            request,
            identity,
            mode,
        } => {
            // `branch` was validated as a ref before the job was created.
            let spec = RevisionSpec::Ref(DynamicRef::new(branch.clone()).expect("validated ref"));
            let result = match session {
                Some(cached) => cached
                    .revision(&identity, spec, &limits.repository, mode, cancel)
                    .await
                    .map(|Scoped { value, .. }| (value.value, Some(value.provenance)))
                    .map_err(PageError::from),
                None => plain
                    .revision(&identity, spec, &limits.repository, cancel)
                    .await
                    .map(|Scoped { value, .. }| (value, None))
                    .map_err(|error| PageError::from_repository(&error)),
            };
            Body::Revision {
                branch,
                request,
                result,
            }
        }
        Job::Root {
            branch,
            snapshot,
            mode,
        } => {
            let commit = snapshot.commit().clone();
            let root = SnapshotDirectory::root(&snapshot);
            let result = match session {
                Some(cached) => cached
                    .directory(&root, &limits.repository, mode, cancel)
                    .await
                    .map(|Scoped { value, .. }| value.value)
                    .map_err(PageError::from),
                None => plain
                    .directory(&root, &limits.repository, cancel)
                    .await
                    .map(|Scoped { value, .. }| value)
                    .map_err(|error| PageError::from_repository(&error)),
            };
            Body::Root {
                branch,
                commit,
                result,
            }
        }
        Job::Readme {
            branch,
            snapshot,
            mode,
        } => {
            let commit = snapshot.commit().clone();
            let result = match session {
                Some(cached) => cached
                    .readme(&snapshot, &limits.repository, mode, cancel)
                    .await
                    .map(|Scoped { value, .. }| ReadmeState::from_discovery(Ok(value.value)))
                    .map_err(PageError::from),
                None => plain
                    .readme(&snapshot, &limits.repository, cancel)
                    .await
                    .map(|Scoped { value, .. }| ReadmeState::from_discovery(Ok(value)))
                    .map_err(|error| PageError::from_repository(&error)),
            };
            Body::Readme {
                branch,
                commit,
                result,
            }
        }
        Job::Directory {
            branch,
            commit,
            path,
            handle,
            mode,
        } => {
            let result = match session {
                Some(cached) => cached
                    .directory(&handle, &limits.repository, mode, cancel)
                    .await
                    .map(|Scoped { value, .. }| value.value)
                    .map_err(PageError::from),
                None => plain
                    .directory(&handle, &limits.repository, cancel)
                    .await
                    .map(|Scoped { value, .. }| value)
                    .map_err(|error| PageError::from_repository(&error)),
            };
            Body::Directory {
                branch,
                commit,
                path,
                mode,
                result,
            }
        }
        Job::Content {
            branch,
            commit,
            role,
            selection_request,
            identity,
            mode,
        } => {
            let path = identity.path().as_str().to_string();
            let result = match session {
                Some(cached) => cached
                    .content(&identity, &limits.blob, mode, cancel)
                    .await
                    .map(|Scoped { value, .. }| value.value)
                    .map_err(PageError::from),
                None => plain
                    .content(&identity, &limits.blob, cancel)
                    .await
                    .map(|Scoped { value, .. }| value)
                    .map_err(|error| PageError::from_repository(&error)),
            };
            Body::Content(ContentReply {
                branch,
                commit,
                role,
                selection_request,
                path,
                result,
            })
        }
    }
}

/// One account-scoped cache handle handed to a background job so the locator
/// index can be read and refreshed off the UI thread.
#[derive(Clone)]
struct CacheHint {
    store: CacheStore,
    scope: CacheScope,
}

async fn read_identity(
    hint: &CacheHint,
    locator: &RepositoryLocator,
) -> Option<RepositoryIdentity> {
    let store = hint.store.clone();
    let scope = hint.scope.clone();
    let locator = locator.clone();
    tokio::task::spawn_blocking(move || locator_index::read(&store, &scope, &locator))
        .await
        .ok()
        .flatten()
}

async fn write_identity(hint: CacheHint, identity: RepositoryIdentity) {
    let CacheHint { store, scope } = hint;
    let _ =
        tokio::task::spawn_blocking(move || locator_index::write(&store, &scope, &identity)).await;
}

/// A short, human-readable "synced N ago" label for an explicit historical
/// snapshot. This never presents cached data as freshly verified. Near-time copy
/// stays short, while month/year boundaries and plurals come from the shared
/// [`crate::ui::relative_time::compact`] formatter instead of a second ladder.
pub(crate) fn format_sync_age(verified_at_ms: i64) -> String {
    let now = crate::data::reader_image_cache::now_ms();
    // A future or malformed stamp must not panic or fabricate a negative age.
    let seconds = now.saturating_sub(verified_at_ms).max(0) as u128 / 1000;
    crate::ui::relative_time::compact(seconds)
}

impl Render for RepositoryPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Non-blocking: the session and the retained `CacheAuthorization` token
        // are in-memory checks; a paint never takes the cache store mutex or runs
        // SQLite.
        self.check_authorization(cx);
        let view = if self.history.open {
            self.render_history(window, cx)
        } else {
            let rows = self.refresh_rows();
            view::render(self, rows, window, cx)
        };
        // Easing wheel motion and the bar's fade each ask for their own frames;
        // a settled region requests nothing.
        if self.tree_bars.is_animating() || self.tree_motion.is_animating() {
            window.request_animation_frame();
        }
        div()
            .id("repository-page")
            .debug_selector(|| "repository-page".to_string())
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .child(view)
    }
}

impl Drop for RepositoryPage {
    fn drop(&mut self) {
        // Stop late workers from enqueuing, then cancel in-flight work. The
        // executor keeps its own existing shutdown contract. Cancelling here
        // cannot undo a write already accepted by the server; its result is
        // discarded with this closed page rather than replayed on reopening.
        self.stop_star();
        self.alive.send_replace(false);
        self.releases.clear();
        self.history.cancel_interactions();
        if let Some(work) = self.work.take() {
            work.source.cancel();
        }
        self.tree_bars.cancel(&self.tree_motion);
        self.release_cache();
    }
}

/// Each visible row's kind, used by tests to assert row state without pixels.
pub fn row_kind(rows: &[TreeRow], path: &str) -> Option<TreeRowKind> {
    rows.iter().find(|row| row.path == path).map(|row| row.kind)
}

/// Each visible row's state, used by tests to assert loading/failed/empty rows.
pub fn row_state(rows: &[TreeRow], path: &str) -> Option<RowState> {
    rows.iter()
        .find(|row| row.path == path)
        .map(|row| row.state.clone())
}

/// A tree row's path list, for tests that assert ordering and indentation.
pub fn row_paths(rows: &[TreeRow]) -> Vec<&str> {
    rows.iter().map(|row| row.path.as_str()).collect()
}

impl RepositoryPage {
    /// Whether a README is available and a different file is currently shown,
    /// which is exactly when the "back to README" entry belongs.
    ///
    /// The README's own path comes from the branch's discovery state, so
    /// selecting a file (which clears the *shown* README path) does not make a
    /// real README disappear.
    pub fn can_return_to_readme(&self) -> bool {
        let Selection::File(path) = &self.selection else {
            return false;
        };
        self.branch
            .as_ref()
            .and_then(|branch| branch.readme.path())
            .is_some_and(|readme| readme != path.as_str())
    }

    /// The `TreeEntryKind`-independent display name for a row kind, used by the
    /// accessibility label and by tests.
    pub fn row_label(rows: &[TreeRow], path: &str) -> Option<String> {
        rows.iter()
            .find(|row| row.path == path)
            .map(|row| row.name.clone())
    }
}

/// Ensures `TreeEntryKind` stays referenced here for the file/directory split.
fn _entry_kind_is_file(kind: &TreeEntryKind) -> bool {
    matches!(kind, TreeEntryKind::File { .. })
}

#[cfg(test)]
#[allow(unused_imports)]
pub(crate) use test_support::*;

#[cfg(test)]
mod test_support {
    use super::*;

    impl RepositoryPage {
        /// The in-flight result count, for tests that assert no extra reads.
        pub(crate) fn queued_results(&self) -> usize {
            self.inbox.lock().expect("repository page inbox").len()
        }

        pub(crate) fn queued_star_results(&self) -> usize {
            self.star_inbox.lock().expect("star inbox").len()
        }

        pub(crate) fn drain_for_shell_test(&mut self, window: &mut Window, cx: &mut Context<Self>) {
            self.drain(window, cx);
        }

        /// The authorization context of the current session, for rebind checks.
        pub(crate) fn context(&self) -> Option<&RepositoryReadContext> {
            self.context.as_ref()
        }

        pub fn context_for_test(&self) -> Option<RepositoryReadContext> {
            self.context.clone()
        }

        /// Sends one plain navigation key to the page's tree handler, exactly as
        /// the real key handler receives it.
        pub(crate) fn press_tree_key(
            &mut self,
            key: &str,
            window: &mut Window,
            cx: &mut Context<Self>,
        ) {
            let event = KeyDownEvent {
                keystroke: gpui::Keystroke {
                    modifiers: Default::default(),
                    key: key.to_string(),
                    key_char: None,
                },
                is_held: false,
                prefer_character_input: false,
            };
            self.press_tree_key_event(&event, window, cx);
        }
    }

    /// The page's tree-focus handle, for tests that drive keyboard navigation.
    pub(crate) fn tree_focus_handle(page: &RepositoryPage, cx: &App) -> FocusHandle {
        page.focus_handle(cx)
    }
}
