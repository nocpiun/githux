use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gpui::{AppContext, Context, Entity, IntoElement, Render, Subscription, Window};
use tokio::sync::watch;

use crate::app::accounts::AccountServices;
use crate::app::avatar::AvatarKey;
use crate::data::page_cache::{
    CachedPageReadSession, PageCacheError, PageOrigin, PageReadMode, PageValue,
};
use crate::data::{PageReadSession, RepositoryReadContext, Scoped};
use crate::domain::cache::CacheMetadata;
use crate::domain::error::GitHubError;
use crate::domain::home::{FeedOutcome, HomeError, HomeSearchOutcome};
use crate::github::home::{FeedLimits, FollowingLimits, HomeSearchLimits, PullRequestDetailLimits};
use crate::network::cancel::{CancellationToken, CancellationTokenSource};
use crate::storage::cache::CacheAuthorization;
use crate::ui::avatar::AvatarSlot;
use crate::ui::home::{
    Column, HomeAction, HomeView, RefreshAvailability, RequestBinding, SnapshotPresentation,
    WorkItemIdentity, WorkItemTarget, work_item_target,
};
use crate::workspace::TabId;

use super::{NavigationSink, PageAvatars, PageNavigation};
use crate::workspace::Route;

struct CachedRead<T> {
    value: T,
    source: ReadSource,
    metadata: Option<CacheMetadata>,
}

enum CachedReadFailure {
    Network(HomeError),
    AuthOrContext(HomeError),
    /// Quarantine, stale leases, I/O and other cache failures say nothing about
    /// the validity of the current account session. Retry the online read with
    /// the ordinary session, which keeps its original 401/cancel/context checks.
    UncachedOnline,
}

fn cache_failure(error: PageCacheError<HomeError>) -> CachedReadFailure {
    match error {
        PageCacheError::Read(error) if can_fall_back(&error) => CachedReadFailure::Network(error),
        PageCacheError::Read(error) => CachedReadFailure::AuthOrContext(error),
        PageCacheError::Context(error) => {
            CachedReadFailure::AuthOrContext(HomeError::GitHub(error))
        }
        PageCacheError::Cache(_) => CachedReadFailure::UncachedOnline,
    }
}

fn cache_miss_failure(error: PageCacheError<HomeError>) -> HomeError {
    match error {
        PageCacheError::Read(error) => error,
        PageCacheError::Context(error) => HomeError::GitHub(error),
        PageCacheError::Cache(_) => HomeError::InvalidResponse {
            message: "The saved page could not be read.".into(),
        },
    }
}

fn can_fall_back(error: &HomeError) -> bool {
    matches!(
        error,
        HomeError::GitHub(GitHubError::Network { .. } | GitHubError::Timeout { .. })
    )
}

fn unpack_cached<T>(
    scoped: Scoped<PageValue<T>>,
    partition: &str,
) -> Result<Option<CachedRead<T>>, PageCacheError<HomeError>> {
    match scoped.value {
        PageValue::Value {
            value,
            origin: PageOrigin::Network,
            metadata,
        } => {
            let collection = crate::data::page_cache::metadata_feed_collection(&metadata);
            Ok(Some(CachedRead {
                value,
                source: ReadSource::Network { collection },
                metadata: None,
            }))
        }
        PageValue::Value {
            value,
            origin: PageOrigin::HistoricalSnapshot,
            metadata,
        } => {
            let collection = crate::data::page_cache::metadata_feed_collection(&metadata);
            let source = ReadSource::Historical {
                partition: partition.to_string(),
                collection,
            };
            Ok(Some(CachedRead {
                value,
                source,
                metadata: Some(metadata),
            }))
        }
        PageValue::Miss(_) => Ok(None),
    }
}

/// Reads the last persisted snapshot for one column without contacting the network.
///
/// This is the cache-first half of a Home/Feed read: it runs concurrently with the ordinary online
/// read and, when it finds a readable authorized snapshot, publishes that content immediately so the
/// user does not wait for a slow request to fail first. A miss, corruption, stale authorization or
/// any operational cache fault yields `None`, which keeps the ordinary online path unchanged and
/// never fabricates an empty result.
async fn read_cached_first(
    column: Column,
    cached: Option<CachedPageReadSession>,
    cache_partition: String,
    cancel: CancellationToken,
) -> Option<ColumnResult> {
    let cached = cached?;
    match column {
        Column::Home => {
            let offline = cached
                .home(
                    PageReadMode::Offline,
                    None,
                    &HomeSearchLimits::default(),
                    cancel,
                )
                .await
                .ok()?;
            let read = unpack_cached(offline, &cache_partition).ok()??;
            matches!(read.source, ReadSource::Historical { .. })
                .then_some(ColumnResult::Home(Ok(Some(read))))
        }
        Column::Feed => {
            let offline = cached
                .feed(
                    PageReadMode::Offline,
                    &FeedLimits::default(),
                    &FollowingLimits::default(),
                    &PullRequestDetailLimits::default(),
                    FEED_AUTHOR_LOOKUP_LIMIT,
                    cancel,
                )
                .await
                .ok()?;
            let read = unpack_cached(offline, &cache_partition).ok()??;
            matches!(read.source, ReadSource::Historical { .. })
                .then_some(ColumnResult::Feed(Ok(Some(read))))
        }
    }
}

async fn read_home(
    session: PageReadSession,
    cached: Option<CachedPageReadSession>,
    cache_partition: String,
    cancel: CancellationToken,
) -> Result<Option<CachedRead<HomeSearchOutcome>>, HomeError> {
    if let Some(cached) = cached {
        match cached
            .home(
                PageReadMode::Online,
                None,
                &HomeSearchLimits::default(),
                cancel.clone(),
            )
            .await
        {
            Ok(value) => {
                return unpack_cached(value, &cache_partition).map_err(cache_miss_failure);
            }
            Err(error) => match cache_failure(error) {
                CachedReadFailure::Network(_) => {
                    let offline = cached
                        .home(
                            PageReadMode::Offline,
                            None,
                            &HomeSearchLimits::default(),
                            cancel.clone(),
                        )
                        .await
                        .map_err(cache_miss_failure)?;
                    return unpack_cached(offline, &cache_partition).map_err(cache_miss_failure);
                }
                CachedReadFailure::UncachedOnline => {}
                CachedReadFailure::AuthOrContext(error) => return Err(error),
            },
        }
    }
    session
        .home(None, &HomeSearchLimits::default(), cancel)
        .await
        .map(|value| {
            Some(CachedRead {
                value: value.value,
                source: ReadSource::Network { collection: None },
                metadata: None,
            })
        })
}

async fn read_feed(
    session: PageReadSession,
    cached: Option<CachedPageReadSession>,
    cache_partition: String,
    cancel: CancellationToken,
) -> Result<Option<CachedRead<FeedOutcome>>, HomeError> {
    if let Some(cached) = cached {
        match cached
            .feed(
                PageReadMode::Online,
                &FeedLimits::default(),
                &FollowingLimits::default(),
                &PullRequestDetailLimits::default(),
                FEED_AUTHOR_LOOKUP_LIMIT,
                cancel.clone(),
            )
            .await
        {
            Ok(value) => {
                return unpack_cached(value, &cache_partition).map_err(cache_miss_failure);
            }
            Err(error) => match cache_failure(error) {
                CachedReadFailure::Network(_) => {
                    let offline = cached
                        .feed(
                            PageReadMode::Offline,
                            &FeedLimits::default(),
                            &FollowingLimits::default(),
                            &PullRequestDetailLimits::default(),
                            FEED_AUTHOR_LOOKUP_LIMIT,
                            cancel.clone(),
                        )
                        .await
                        .map_err(cache_miss_failure)?;
                    return unpack_cached(offline, &cache_partition).map_err(cache_miss_failure);
                }
                CachedReadFailure::UncachedOnline => {}
                CachedReadFailure::AuthOrContext(error) => return Err(error),
            },
        }
    }
    session
        .feed(
            &FeedLimits::default(),
            &FollowingLimits::default(),
            &PullRequestDetailLimits::default(),
            FEED_AUTHOR_LOOKUP_LIMIT,
            cancel,
        )
        .await
        .map(|value| {
            Some(CachedRead {
                value: value.value,
                source: ReadSource::Network { collection: None },
                metadata: None,
            })
        })
}

/// Upper bound on merged pull-request detail reads per Feed refresh. A 300-event
/// window with a handful of merges stays far below this; the cap exists so a
/// pathological page cannot turn into dozens of sequential requests. Targets over
/// the cap are reported as unresolved rather than silently dropped.
const FEED_AUTHOR_LOOKUP_LIMIT: usize = 30;

/// The deadline is presentation-only. Expiring it restores the Feed refresh control; it never
/// initiates a request. Extracted so the expiry rule can be exercised without a wall-clock sleep.
fn cooldown_expired(ready: Option<Instant>, now: Instant) -> bool {
    ready.is_some_and(|ready| now >= ready)
}

struct Work {
    token: CancellationToken,
    source: CancellationTokenSource,
}

impl Work {
    fn new() -> Self {
        let (token, source) = CancellationToken::new();
        Self { token, source }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum ReadSource {
    Network {
        collection: Option<crate::data::page_cache::CollectionGeneration>,
    },
    /// The saved-account partition and collection generation which produced this snapshot.
    Historical {
        partition: String,
        collection: Option<crate::data::page_cache::CollectionGeneration>,
    },
}

/// What one column currently shows, so display ordering stays unambiguous.
///
/// A persisted snapshot may paint while the online read is still pending, but it may never roll back
/// a value this generation already received from the network, and the same snapshot is published at
/// most once (republishing it would reset the list's scroll position and selection).
#[derive(Clone, Debug, PartialEq, Eq)]
enum PublishMark {
    /// Nothing this generation has published yet (a first load, or content already cleared).
    Empty,
    /// The value on screen came from the persistent snapshot for this account partition.
    Historical {
        partition: String,
        fetched_at_ms: i64,
    },
    /// A value from the network is displayed; older cache reads must not replace it.
    Network,
}

/// The ordering mark one result would publish, or `None` when it publishes no content.
fn publish_mark<T>(result: &Result<Option<CachedRead<T>>, HomeError>) -> Option<PublishMark> {
    let read = result.as_ref().ok()?.as_ref()?;
    Some(match &read.source {
        ReadSource::Network { .. } => PublishMark::Network,
        ReadSource::Historical { partition, .. } => PublishMark::Historical {
            partition: partition.clone(),
            fetched_at_ms: read.metadata.as_ref().map_or(0, |m| m.fetched_at_ms),
        },
    })
}

enum ColumnResult {
    Home(Result<Option<CachedRead<HomeSearchOutcome>>, HomeError>),
    Feed(Result<Option<CachedRead<FeedOutcome>>, HomeError>),
}

enum AppendError {
    Read(HomeError),
    NotCached,
}

struct EnrichmentResult {
    descriptions: std::collections::HashMap<String, Option<String>>,
    cache_partition: Option<String>,
}

struct Reply {
    generation: u64,
    column: Column,
    request: u64,
    selection: u64,
    authorization: Option<CacheAuthorization>,
    context: RepositoryReadContext,
    /// A cache-first observation published while the online read is still pending. It never
    /// finalizes the column: the same request's final reply still owns the work slot, the
    /// refresh affordance and the Feed continuation state.
    preliminary: bool,
    result: ColumnResult,
}

/// An end-of-scroll append result, routed separately from the column reply so it
/// can never be mistaken for a fresh first-page read.
struct AppendReply {
    generation: u64,
    /// Monotonic append epoch, bumped whenever the Feed starts a replacement
    /// (first-page) read. An append started before that read carries a lower
    /// epoch and is rejected, so a refresh can never be skipped or overwritten.
    append_epoch: u64,
    selection: u64,
    authorization: Option<CacheAuthorization>,
    context: RepositoryReadContext,
    result: Result<(FeedOutcome, std::collections::HashSet<String>, ReadSource), AppendError>,
}

/// Asynchronous repository description enrichment for starred repositories.
struct EnrichWork {
    work: Work,
    repositories: std::collections::HashSet<String>,
}

struct EnrichReply {
    generation: u64,
    append_epoch: u64,
    selection: u64,
    authorization: Option<CacheAuthorization>,
    context: RepositoryReadContext,
    request: u64,
    result: Result<EnrichmentResult, HomeError>,
}

pub struct HomePage {
    tab: TabId,
    services: Option<AccountServices>,
    session: Option<PageReadSession>,
    cached: Option<CachedPageReadSession>,
    cache_partition: Option<String>,
    cache_authorization: Option<CacheAuthorization>,
    selection: u64,
    binding: RequestBinding,
    generation: u64,
    requests: [u64; 2],
    work: [Option<Work>; 2],
    inbox: Arc<Mutex<VecDeque<Reply>>>,
    append_inbox: Arc<Mutex<VecDeque<AppendReply>>>,
    enrich_inbox: Arc<Mutex<VecDeque<EnrichReply>>>,
    alive: Arc<watch::Sender<bool>>,
    receiver: Option<gpui::Task<()>>,
    feed_ready: Option<Instant>,
    feed_cooldown_task: Option<gpui::Task<()>>,
    /// Continuation state for Feed end-of-scroll pagination, scoped to the
    /// current binding/generation. Cleared on rebind/refresh.
    feed_next_page: Option<crate::domain::home::FeedSourceCursor>,
    feed_seen_ids: std::collections::HashSet<String>,
    feed_append: Option<Work>,
    /// Monotonic append epoch; bumped before every replacement Feed read so an
    /// in-flight append from before a refresh is rejected and cancelled.
    feed_append_epoch: u64,
    feed_source: Option<ReadSource>,
    feed_enrich_request: u64,
    /// Known repository descriptions, keyed by lowercase "owner/name".
    feed_repo_descriptions: std::collections::HashMap<String, Option<String>>,
    feed_enrich_work: std::collections::HashMap<u64, EnrichWork>,
    /// Display ordering mark per column, scoped to the current binding/generation/request.
    published: [PublishMark; 2],
    view: Entity<HomeView>,
    navigation: NavigationSink,
    _changed: Subscription,
}

impl HomePage {
    pub fn new(
        tab: TabId,
        services: Option<AccountServices>,
        incarnation: u64,
        navigation: NavigationSink,
        avatars: PageAvatars,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let binding = RequestBinding::new(format!("home:{}:{incarnation}", tab.get()));
        let view = cx.new(|cx| {
            let mut view = HomeView::new(binding.clone(), 0, window, cx);
            view.use_shell_refresh();
            view
        });
        // Feed images resolve through the same controller-owned loader as the sidebar. The view
        // receives decoded images only; it never sees a URL or performs a request. The renderer
        // is installed exactly once and receives the credited activity subject, which for a merged
        // pull request is the payload author, not the maintainer actor.
        let page_weak = cx.weak_entity();
        let avatar_loader = avatars.clone();
        view.update(cx, |view, _| {
            view.set_avatar_renderer(Rc::new(move |subject, index, cx| {
                let key = AvatarKey::new("github.com", subject.id, subject.avatar_url.clone()?);
                Some(avatar_loader.element(
                    &format!("home-feed-avatar-{}-{index}", subject.id),
                    &format!("home-feed-real-avatar-{index}"),
                    &subject.login,
                    Some(key),
                    AvatarSlot::Size(ely_core::theme::AvatarSize::Lg),
                    cx,
                ))
            }));
            view.on_action(Rc::new(move |action, window, cx| {
                // The emitting HomeView is still on the update stack here. Re-entering its host
                // synchronously (refresh calls HomeView::update again; navigation suspends the
                // same host) would panic. Deliver the action after this component update ends.
                let page_weak = page_weak.clone();
                window.defer(cx, move |window, cx| {
                    let _ = page_weak.update(cx, |page, cx| page.action(action, window, cx));
                });
            }));
        });
        let _changed = cx.observe(&view, |_, _, cx| cx.notify());
        let (alive, _) = watch::channel(true);
        let mut this = Self {
            tab,
            services: None,
            session: None,
            cached: None,
            cache_partition: None,
            cache_authorization: None,
            selection: 0,
            binding,
            generation: 0,
            requests: [0, 0],
            work: [None, None],
            inbox: Arc::new(Mutex::new(VecDeque::new())),
            append_inbox: Arc::new(Mutex::new(VecDeque::new())),
            enrich_inbox: Arc::new(Mutex::new(VecDeque::new())),
            alive: Arc::new(alive),
            receiver: None,
            feed_ready: None,
            feed_cooldown_task: None,
            feed_next_page: None,
            feed_seen_ids: std::collections::HashSet::new(),
            feed_append: None,
            feed_append_epoch: 0,
            feed_source: None,
            feed_enrich_request: 0,
            feed_repo_descriptions: std::collections::HashMap::new(),
            feed_enrich_work: std::collections::HashMap::new(),
            published: [PublishMark::Empty, PublishMark::Empty],
            view,
            navigation,
            _changed,
        };
        this.start_receiver(cx);
        this.rebind(services, incarnation, window, cx);
        this
    }

    pub fn set_active(&mut self, active: bool, cx: &mut Context<Self>) {
        self.view.update(cx, |view, cx| view.set_active(active, cx));
    }

    fn has_current_session(&self) -> bool {
        self.session.as_ref().is_some_and(|session| {
            session.verify()
                && self
                    .services
                    .as_ref()
                    .is_some_and(|services| services.repositories().is_current(session.context()))
        })
    }

    fn feed_in_cooldown(&self) -> bool {
        self.feed_ready.is_some_and(|ready| Instant::now() < ready)
    }

    pub(crate) fn refresh_state(&self) -> crate::ui::shell_refresh::RefreshState {
        if !self.has_current_session() {
            return crate::ui::shell_refresh::RefreshState::disabled("Sign in to refresh Home");
        }
        if self.work.iter().any(Option::is_some) {
            return crate::ui::shell_refresh::RefreshState::refreshing("Refreshing Home");
        }
        crate::ui::shell_refresh::RefreshState::ready("Refresh Home")
    }

    /// Revalidates both mounted Home columns (Involved work items and Following feed) without
    /// discarding displayed content, scroll offsets or selection. Respects the server-requested
    /// Feed poll cooldown while still allowing the Home column to refresh.
    pub(crate) fn refresh_all(&mut self, cx: &mut Context<Self>) -> bool {
        self.clear_stale_context(cx);
        if !self.refresh_state().is_ready() {
            return false;
        }
        let binding = self.binding.clone();
        let generation = self.generation;
        self.view.update(cx, |view, cx| {
            view.set_refreshing(Column::Home, &binding, generation, cx);
        });
        self.start(Column::Home, false, cx);
        if !self.feed_in_cooldown() {
            self.view.update(cx, |view, cx| {
                view.set_refreshing(Column::Feed, &binding, generation, cx);
            });
            self.start(Column::Feed, false, cx);
        }
        cx.notify();
        self.work.iter().any(Option::is_some)
    }

    pub fn rebind(
        &mut self,
        services: Option<AccountServices>,
        incarnation: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.stop();
        self.services = services;
        self.selection = self.services.as_ref().map_or(0, AccountServices::selection);
        self.generation = self.generation.saturating_add(1);
        self.binding = RequestBinding::new(format!(
            "home:{}:{incarnation}:{}",
            self.tab.get(),
            self.selection
        ));
        self.feed_ready = None;
        self.feed_next_page = None;
        self.feed_seen_ids.clear();
        self.feed_repo_descriptions.clear();
        self.published = [PublishMark::Empty, PublishMark::Empty];
        let binding = self.binding.clone();
        let generation = self.generation;
        self.view.update(cx, |view, cx| {
            view.bind(binding, generation, window, cx);
        });
        let Some(services) = self.services.clone() else {
            self.unavailable(
                "Sign in to read Home and Feed. There is no offline page cache.",
                cx,
            );
            return;
        };
        match services.accounts().page_session() {
            Ok(session) if services.repositories().is_current(session.context()) => {
                // cache-runtime owns the app-level store. This consumer only
                // clones the binding issued for the session's current account,
                // epoch and selection; no second database is opened here.
                if let Some(cache) = services.repositories().cache(session.context()) {
                    let (store, scope) = cache.into_parts();
                    self.cache_partition = Some(scope.partition().to_string());
                    self.cached =
                        CachedPageReadSession::new(session.clone(), store.clone(), scope.clone())
                            .ok();
                    self.cache_authorization =
                        self.cached.as_ref().and_then(|_| store.authorization(&scope, None));
                }                self.session = Some(session);
                self.start(Column::Home, true, cx);
                self.start(Column::Feed, true, cx);
            }
            _ => self.unavailable(
                "The current account is not verified or its credential is unavailable. No online results are shown.",
                cx,
            ),
        }
    }

    /// Cache-only invalidation removes copied bytes but leaves the verified
    /// account session usable, so the user can recover with an online refresh.
    fn cache_invalidated(&mut self, message: &str, cx: &mut Context<Self>) {
        let binding = self.binding.clone();
        let generation = self.generation;
        self.view.update(cx, |view, cx| {
            for column in [Column::Home, Column::Feed] {
                view.set_unavailable(column, &binding, generation, message, cx);
                view.set_refresh_availability(
                    column,
                    &binding,
                    generation,
                    RefreshAvailability::available(),
                    cx,
                );
            }
        });
    }

    fn rebind_cache_binding(&mut self, session: &PageReadSession) {
        let Some(services) = self.services.clone() else {
            return;
        };
        if let Some(cache) = services.repositories().cache(session.context()) {
            let (store, scope) = cache.into_parts();
            self.cache_partition = Some(scope.partition().to_string());
            self.cached =
                CachedPageReadSession::new(session.clone(), store.clone(), scope.clone()).ok();
            self.cache_authorization = self
                .cached
                .as_ref()
                .and_then(|_| store.authorization(&scope, None));
        }
    }

    fn unavailable(&mut self, message: &str, cx: &mut Context<Self>) {
        let binding = self.binding.clone();
        let generation = self.generation;
        self.view.update(cx, |view, cx| {
            for column in [Column::Home, Column::Feed] {
                view.set_unavailable(column, &binding, generation, message, cx);
                view.set_refresh_availability(
                    column,
                    &binding,
                    generation,
                    RefreshAvailability::unavailable(message),
                    cx,
                );
            }
        });
    }

    #[cfg(test)]
    pub(crate) fn cached_enabled_for_test(&self) -> bool {
        self.cached.is_some()
    }

    #[cfg(test)]
    pub(crate) fn description_for_test(&self, repository: &str) -> Option<String> {
        self.feed_repo_descriptions.get(repository)?.clone()
    }

    #[cfg(test)]
    pub(crate) fn debug_reads(&self) -> ([u64; 2], bool) {
        (self.requests, self.session.is_some())
    }

    pub(super) fn action(
        &mut self,
        action: HomeAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            HomeAction::Refresh(request)
                if request.binding == self.binding && request.generation == self.generation =>
            {
                self.start(request.column, false, cx);
            }
            HomeAction::LoadMoreFeed(request)
                if request.binding == self.binding
                    && request.generation == self.generation
                    && request.column == Column::Feed =>
            {
                self.load_more_feed(request, cx);
            }
            HomeAction::Repository(repository) => (self.navigation)(
                PageNavigation::Open(Route::Repository {
                    namespace: repository.owner,
                    name: repository.name,
                }),
                window,
                cx,
            ),
            HomeAction::Profile(profile) => {
                let active = self
                    .services
                    .as_ref()
                    .and_then(|services| services.accounts().active_summary());
                (self.navigation)(
                    PageNavigation::Open(Route::profile(profile.login, active.as_ref())),
                    window,
                    cx,
                );
            }
            HomeAction::OpenPullRequest { repository, number } => (self.navigation)(
                PageNavigation::Open(Route::PullRequest {
                    namespace: repository.owner,
                    name: repository.name,
                    number,
                }),
                window,
                cx,
            ),
            HomeAction::ActivateWorkItem(identity) => {
                // A deferred action can outlive an account switch, a refresh or a tab change. Never
                // let a hidden page, or a row the page no longer shows, navigate on behalf of the
                // account it used to display.
                if !self.is_navigable(cx) || !self.is_current_row(&identity, cx) {
                    return;
                }
                self.open_work_item(identity, window, cx);
            }
            HomeAction::ActivateFeed(_) | HomeAction::Refresh(_) | HomeAction::LoadMoreFeed(_) => {}
        }
    }

    /// Opens the workspace destination of one Home Issue/PR row.
    ///
    /// The destination is derived once from the typed work-item identity by
    /// [`work_item_target`], never from the displayed title. An unusable identity opens nothing
    /// rather than inventing a route.
    fn open_work_item(
        &mut self,
        identity: WorkItemIdentity,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(target) = work_item_target(&identity) else {
            return;
        };
        let route = match target {
            WorkItemTarget::Issue {
                namespace,
                name,
                number,
            } => Route::Issue {
                namespace,
                name,
                number,
            },
            WorkItemTarget::PullRequest {
                namespace,
                name,
                number,
            } => Route::PullRequest {
                namespace,
                name,
                number,
            },
        };
        (self.navigation)(PageNavigation::Open(route), window, cx);
    }

    /// Whether this page may navigate right now: it is the shown tab and its captured session is
    /// still the verified, current account session.
    fn is_navigable(&self, cx: &mut Context<Self>) -> bool {
        self.view.read(cx).is_active() && self.has_current_session()
    }

    /// Whether `identity` is still a row of the Home snapshot this page published.
    ///
    /// A rebind or an account switch replaces the snapshot, so an action emitted from the previous
    /// one finds no matching row and is dropped instead of opening a destination for content the
    /// user is no longer looking at.
    fn is_current_row(&self, identity: &WorkItemIdentity, cx: &mut Context<Self>) -> bool {
        self.view.read(cx).has_work_item(identity)
    }

    fn index(column: Column) -> usize {
        match column {
            Column::Home => 0,
            Column::Feed => 1,
        }
    }

    fn start(&mut self, column: Column, initial: bool, cx: &mut Context<Self>) {
        let index = Self::index(column);
        if self.work[index].is_some() {
            return;
        }
        if column == Column::Feed && self.feed_ready.is_some_and(|ready| Instant::now() < ready) {
            return;
        }
        if column == Column::Feed {
            // A replacement Feed read invalidates any outstanding append: cancel it
            // and bump the append epoch so its late reply is rejected.
            if let Some(append) = self.feed_append.take() {
                append.source.cancel();
            }
            self.feed_append_epoch = self.feed_append_epoch.saturating_add(1);
            for (_, enrich) in self.feed_enrich_work.drain() {
                enrich.work.source.cancel();
            }
            self.feed_repo_descriptions.clear();
            self.view
                .update(cx, |view, cx| view.clear_repository_descriptions(cx));
        }
        let Some(session) = self.session.clone() else {
            return;
        };
        if self.cached.is_none() {
            self.rebind_cache_binding(&session);
        }
        let Some(services) = self.services.clone() else {
            return;
        };
        let context = session.context().clone();
        if !services.repositories().is_current(&context) {
            self.session = None;
            self.unavailable(
                "The account or authorization changed. Home will read again in the current workspace.",
                cx,
            );
            return;
        }
        self.requests[index] = self.requests[index].saturating_add(1);
        let request = self.requests[index];
        let work = Work::new();
        let cancel = work.token.clone();
        self.work[index] = Some(work);
        let binding = self.binding.clone();
        let generation = self.generation;
        self.view.update(cx, |view, cx| {
            view.set_cache_revalidation_failed(column, false, cx);
            if initial {
                view.set_loading(column, &binding, generation, cx);
            }
            view.set_refresh_availability(
                column,
                &binding,
                generation,
                RefreshAvailability::unavailable("A read is already in flight."),
                cx,
            );
        });
        let inbox = self.inbox.clone();
        let alive = self.alive.clone();
        let selection = self.selection;
        let reply_context = context.clone();
        let cached = self.cached.clone();
        let authorization = self.cache_authorization.clone();
        let cache_partition = self.cache_partition.clone().unwrap_or_default();
        // Only an empty column can be filled by a cached snapshot: a refresh of something already on
        // screen keeps that content (and its scroll/selection) until the online read replaces it, so
        // it neither needs nor may use a second cache read.
        let cache_first = (self.published[index] == PublishMark::Empty)
            .then(|| self.cached.clone())
            .flatten();
        let cache_first_partition = cache_partition.clone();
        let cache_first_authorization = authorization.clone();
        let cache_first_inbox = inbox.clone();
        let cache_first_alive = alive.clone();
        let cache_first_context = reply_context.clone();
        let cache_first_cancel = cancel.clone();
        let network_inbox = inbox;
        let network_alive = alive;
        let submitted = services.executor().handle().spawn(async move {
            // Cache I/O starts alongside the online read, never in front of it and never instead of
            // it: a pending request is not gated on filling or decoding the cache, and a slow disk
            // cannot delay the network start. Both halves share the column's cancellation token;
            // the foreground host decides publication order.
            let cache_half = async move {
                let found = read_cached_first(
                    column,
                    cache_first,
                    cache_first_partition,
                    cache_first_cancel,
                )
                .await;
                if let Some(result) = found
                    && *cache_first_alive.borrow()
                    && cache_first_authorization
                        .as_ref()
                        .is_none_or(CacheAuthorization::is_current)
                {
                    cache_first_inbox
                        .lock()
                        .expect("home inbox")
                        .push_back(Reply {
                            generation,
                            column,
                            request,
                            selection,
                            authorization: cache_first_authorization,
                            context: cache_first_context,
                            preliminary: true,
                            result,
                        });
                }
            };
            let network_half = async move {
                let result = match column {
                    Column::Home => ColumnResult::Home(
                        read_home(session, cached, cache_partition, cancel).await,
                    ),
                    // The data layer composes the raw events read, the followed-account
                    // read and the bounded merged-author lookups, then applies the
                    // product policy. Bounds keep one snapshot from fanning out: a
                    // followed list of at most 1,000 accounts and at most 30 distinct
                    // author lookups per refresh.
                    Column::Feed => ColumnResult::Feed(
                        read_feed(session, cached, cache_partition, cancel).await,
                    ),
                };
                if *network_alive.borrow()
                    && authorization
                        .as_ref()
                        .is_none_or(CacheAuthorization::is_current)
                {
                    network_inbox.lock().expect("home inbox").push_back(Reply {
                        generation,
                        column,
                        request,
                        selection,
                        authorization,
                        context: reply_context,
                        preliminary: false,
                        result,
                    });
                }
            };
            tokio::join!(cache_half, network_half);
        });
        if submitted.is_err() {
            self.work[index] = None;
            self.apply(
                Reply {
                    generation,
                    column,
                    request,
                    selection,
                    context,
                    authorization: self.cache_authorization.clone(),
                    preliminary: false,
                    result: match column {
                        Column::Home => ColumnResult::Home(Err(HomeError::InvalidResponse {
                            message: "Background services are closing.".into(),
                        })),
                        Column::Feed => ColumnResult::Feed(Err(HomeError::InvalidResponse {
                            message: "Background services are closing.".into(),
                        })),
                    },
                },
                cx,
            );
        }
    }

    fn start_receiver(&mut self, cx: &mut Context<Self>) {
        if cx.background_executor().is_test() {
            // Test scheduling is stepped explicitly by the caller's pump; a permanent 30ms
            // foreground timer would race the test's own clock advance.
            return;
        }
        self.receiver = Some(cx.spawn(async |this, cx| {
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
                let _ = this.update(cx, |page, cx| page.drain(cx));
            }
        }));
    }

    fn accepts(&self, reply: &Reply) -> bool {
        reply.generation == self.generation
            && reply.selection == self.selection
            && reply.request == self.requests[Self::index(reply.column)]
            && self
                .services
                .as_ref()
                .is_some_and(|services| services.repositories().is_current(&reply.context))
            && self
                .session
                .as_ref()
                .is_some_and(|session| session.context() == &reply.context)
            && self.cache_authorization.as_ref() == reply.authorization.as_ref()
    }

    fn clear_stale_context(&mut self, cx: &mut Context<Self>) {
        let stale = self
            .session
            .as_ref()
            .is_some_and(|session| !session.verify())
            || (self.cached.is_some() || self.cache_authorization.is_some())
                && self.services.as_ref().is_some_and(|services| {
                    services.accounts().active_summary().is_some_and(|summary| {
                        matches!(
                            summary.authorization,
                            crate::domain::account::AuthorizationState::VerificationFailed(
                                GitHubError::Unauthorized
                            )
                        )
                    })
                })
            || self
                .cache_authorization
                .as_ref()
                .is_some_and(|authorization| !authorization.is_current())
            || self.cached.is_some()
                && self.services.as_ref().is_none_or(|services| {
                    self.session.as_ref().is_none_or(|session| {
                        services.repositories().cache(session.context()).is_none()
                    })
                });
        if stale {
            let authorization_stale = self
                .cache_authorization
                .as_ref()
                .is_some_and(|authorization| !authorization.is_current());
            if authorization_stale && self.session.as_ref().is_some_and(|s| s.verify()) {
                self.stop_work_without_session();
                self.cache_invalidated(
                    "Saved content is no longer available; refresh to read online for the current account.",
                    cx,
                );
                self.cached = None;
                self.cache_authorization = None;
                self.cache_partition = None;
            } else {
                self.stop();
                self.unavailable(
                    "The account or authorization changed. Refresh in the current account.",
                    cx,
                );
            }
        }
    }

    fn drain(&mut self, cx: &mut Context<Self>) {
        self.clear_stale_context(cx);
        let replies: Vec<_> = self.inbox.lock().expect("home inbox").drain(..).collect();
        for reply in replies {
            self.apply(reply, cx);
        }
        let appends: Vec<_> = self
            .append_inbox
            .lock()
            .expect("home append inbox")
            .drain(..)
            .collect();
        for append in appends {
            self.apply_append(append, cx);
        }
        let enriches: Vec<_> = self
            .enrich_inbox
            .lock()
            .expect("home enrich inbox")
            .drain(..)
            .collect();
        for enrich in enriches {
            self.apply_enrichment(enrich, cx);
        }
    }

    fn apply_append(&mut self, append: AppendReply, cx: &mut Context<Self>) {
        if append.generation != self.generation
            || append.append_epoch != self.feed_append_epoch
            || append.selection != self.selection
            || !self
                .services
                .as_ref()
                .is_some_and(|services| services.repositories().is_current(&append.context))
            || !self
                .session
                .as_ref()
                .is_some_and(|session| session.context() == &append.context)
            || self.cache_authorization.as_ref() != append.authorization.as_ref()
            || append
                .authorization
                .as_ref()
                .is_some_and(|authorization| !authorization.is_current())
        {
            return;
        }
        if self.cached.is_some()
            && self
                .services
                .as_ref()
                .is_none_or(|services| services.repositories().cache(&append.context).is_none())
        {
            self.unavailable(
                "Saved content is no longer available for this account or authorization.",
                cx,
            );
            return;
        }
        self.feed_append = None;
        let binding = self.binding.clone();
        let generation = self.generation;
        match append.result {
            Ok((page, seen, source)) => {
                if self.feed_source != Some(source) {
                    return;
                }
                self.feed_seen_ids = seen;
                self.feed_next_page = page.next_page;
                // Merge into the retained outcome in place, preserving the
                // earlier snapshot's partial reasons so an append can never make
                // a previously-withheld set look complete.
                let mut merged_activities = Vec::new();
                self.view.update(cx, |view, cx| {
                    if let crate::ui::home::PanelState::Ready {
                        content: crate::ui::home::PanelContent::Ready(existing),
                        ..
                    } = view.feed_state()
                    {
                        let mut merged = existing.clone();
                        let mut reasons = merged.readiness.reasons().to_vec();
                        reasons.extend(page.readiness.reasons().iter().cloned());
                        merged.activities.extend(page.activities.clone());
                        merged.next_page = page.next_page;
                        merged.readiness =
                            crate::domain::home::FeedReadiness::from_reasons(reasons);
                        merged.etag = if merged.readiness.is_complete() {
                            page.etag
                        } else {
                            None
                        };
                        if let Some(poll) = page.poll_interval_seconds {
                            merged.poll_interval_seconds = Some(poll);
                        }
                        merged_activities = merged.activities.clone();
                        view.apply_feed_page(&binding, generation, merged, cx);
                    }
                });
                self.enrich_starred_repositories(&merged_activities, cx);
            }
            Err(AppendError::NotCached) => {
                let page = self.feed_next_page.map(|cursor| cursor.page).unwrap_or(1);
                // Keep the original historical collection intact, but stop its
                // automatic continuation at the exact missing page.
                self.feed_next_page = None;
                self.view.update(cx, |view, cx| {
                    view.feed_page_not_cached(&binding, generation, page, cx);
                });
            }
            Err(AppendError::Read(_error)) => {
                let page = self.feed_next_page.map(|cursor| cursor.page).unwrap_or(1);
                self.view.update(cx, |view, cx| {
                    view.feed_append_failed(&binding, generation, page, cx);
                });
            }
        }
        cx.notify();
    }

    fn apply(&mut self, reply: Reply, cx: &mut Context<Self>) {
        if !self.accepts(&reply) {
            return;
        }
        if reply.authorization.as_ref().is_some_and(|authorization| {
            !authorization.is_current() || self.cache_authorization.as_ref() != Some(authorization)
        }) {
            if self.session.as_ref().is_some_and(|s| s.verify()) {
                self.stop_work_without_session();
                self.cache_invalidated(
                    "Saved content is no longer available; refresh to read online for the current account.",
                    cx,
                );
                self.cached = None;
                self.cache_authorization = None;
                self.cache_partition = None;
            } else {
                self.stop();
                self.unavailable(
                    "Saved content is no longer available for this account or authorization.",
                    cx,
                );
            }
            return;
        }
        let error_state = match &reply.result {
            ColumnResult::Home(Err(error)) | ColumnResult::Feed(Err(error)) => Some(error),
            _ => None,
        };
        if matches!(
            error_state,
            Some(HomeError::GitHub(GitHubError::Unauthorized))
        ) {
            // Credential rejection invalidates copied page content but does not
            // make the captured PageReadSession itself stale. Keep the session
            // available for explicit online recovery; never replay old bytes.
            self.stop_work_without_session();
            self.unavailable(
                "GitHub rejected the credential. Revalidate or replace the PAT before reading cached content.",
                cx,
            );
            return;
        }
        if matches!(
            &reply.result,
            ColumnResult::Home(Err(HomeError::GitHub(GitHubError::StaleContext)))
                | ColumnResult::Feed(Err(HomeError::GitHub(GitHubError::StaleContext)))
        ) && self.cached.is_some()
        {
            self.session = None;
            self.cached = None;
            self.unavailable(
                "Saved content is no longer available for this account or authorization.",
                cx,
            );
            return;
        }
        if matches!(
            &reply.result,
            ColumnResult::Home(Err(HomeError::GitHub(GitHubError::StaleContext)))
                | ColumnResult::Feed(Err(HomeError::GitHub(GitHubError::StaleContext)))
        ) && self.cached.is_some()
        {
            self.session = None;
            self.cached = None;
            self.unavailable(
                "Saved content is no longer available for this account or authorization.",
                cx,
            );
            return;
        }
        // A result that passed the cache lease checks may still arrive after a
        // lifecycle event. Do not keep even the already-rendered historical
        // copy when this account's cache permission is no longer available.
        if self.cached.is_some()
            && self
                .services
                .as_ref()
                .is_none_or(|services| services.repositories().cache(&reply.context).is_none())
        {
            self.session = None;
            self.cached = None;
            self.unavailable(
                "Saved content is no longer available for this account or authorization.",
                cx,
            );
            return;
        }
        // Display ordering. A preliminary (cache-first) value may paint only while this
        // generation/request has not already published a network value or this very persisted
        // snapshot, and it never finalizes the column: the ordinary online read still owns the work
        // slot, the refresh affordance and the Feed poll cooldown. A final reply is always applied,
        // including when the network only succeeded after failing first.
        let index = Self::index(reply.column);
        let mark = match &reply.result {
            ColumnResult::Home(result) => publish_mark(result),
            ColumnResult::Feed(result) => publish_mark(result),
        };
        // Only an identical *persisted snapshot* is deduplicated. Two network results always carry
        // the same ordering mark (`Network`), so they must never be compared by mark: a later
        // successful refresh has to reach the view even when the previous value also came from the
        // network.
        let same_as_shown = match &mark {
            Some(mark @ PublishMark::Historical { .. }) => &self.published[index] == mark,
            _ => false,
        };
        if reply.preliminary {
            let Some(PublishMark::Historical { partition, .. }) = &mark else {
                return;
            };
            if self.cache_partition.as_deref() != Some(partition.as_str()) {
                return;
            }
            // Never roll back a newer network value, and never republish the same snapshot.
            if self.work[index].is_none()
                || same_as_shown
                || matches!(self.published[index], PublishMark::Network)
            {
                return;
            }
        } else {
            self.work[index] = None;
        }
        self.published[index] = mark.unwrap_or(PublishMark::Empty);
        let binding = self.binding.clone();
        let generation = self.generation;
        let column = reply.column;
        let feed_activities = match &reply.result {
            ColumnResult::Feed(Ok(Some(read))) => Some(read.value.activities.clone()),
            _ => None,
        };
        // Re-applying the identical persisted snapshot would reset the list's scroll position and
        // keyboard selection for no new information, so the already displayed copy is kept as is.
        // The Feed still needs its end-of-scroll append state normalized: a cached first paint can
        // leave the view mid-append while the online read owns the column.
        if same_as_shown {
            if reply.preliminary {
                return;
            }
            if let ColumnResult::Feed(Ok(Some(read))) = reply.result {
                // Only normalize the append state when the retained list is not longer than this
                // snapshot. `apply_feed_page` grows the virtual list and never removes rows, so
                // replacing a longer (already continued) collection with this first page would
                // leave rows pointing past the new content. In that case the merged collection of
                // the same cached generation is kept as is.
                let retained = self.view.read(cx).feed_state().clone();
                let retained_len = match retained {
                    crate::ui::home::PanelState::Ready {
                        content: crate::ui::home::PanelContent::Ready(outcome),
                        ..
                    } => outcome.activities.len(),
                    _ => 0,
                };
                let incoming_len = read.value.activities.len();
                if retained_len <= incoming_len {
                    let binding = self.binding.clone();
                    let generation = self.generation;
                    self.view.update(cx, |view, cx| {
                        view.apply_feed_page(&binding, generation, read.value, cx);
                    });
                }
            }
            self.finish_read(reply.column, cx);
            return;
        }
        self.view.update(cx, |view, cx| match reply.result {
            ColumnResult::Home(Ok(Some(read))) => match read.source {
                ReadSource::Network { .. } => {
                    view.apply_home(&binding, generation, read.value, cx);
                }
                ReadSource::Historical { .. } => {
                    if let Some(metadata) = read.metadata {
                        view.apply_home_snapshot(
                            &binding,
                            generation,
                            SnapshotPresentation::historical(read.value, &metadata),
                            cx,
                        );
                    }
                }
            },
            ColumnResult::Home(Err(error)) => {
                view.apply_error(column, &binding, generation, error, cx);
            }
            ColumnResult::Home(Ok(None)) | ColumnResult::Feed(Ok(None)) => {
                if column == Column::Feed {
                    self.feed_next_page = None;
                    self.feed_source = None;
                }
                view.set_unavailable(
                    column,
                    &binding,
                    generation,
                    "This page is not available offline.",
                    cx,
                );
            }
            ColumnResult::Feed(Ok(Some(read))) => {
                let outcome = read.value;
                if matches!(read.source, ReadSource::Network { .. })
                    && let Some(seconds) = outcome.poll_interval_seconds
                {
                    self.feed_ready = Some(Instant::now() + Duration::from_secs(seconds.max(1)));
                } else if matches!(read.source, ReadSource::Network { .. }) {
                    self.feed_ready = None;
                }
                // Seed continuation from the first page: the validated next
                // source cursor and the seen event ids become the append
                // baseline, scoped to this generation. Replace (not extend) the
                // seen set so a refresh can re-reveal previously viewed older
                // activities that are no longer in the new first-page snapshot.
                self.feed_next_page = outcome.next_page;
                self.feed_source = Some(read.source.clone());
                self.feed_seen_ids.clear();
                for activity in &outcome.activities {
                    self.feed_seen_ids.insert(activity.event.id.clone());
                }
                match read.source {
                    ReadSource::Network { .. } => {
                        view.apply_feed(&binding, generation, outcome, cx)
                    }
                    ReadSource::Historical { .. } => {
                        if let Some(metadata) = read.metadata {
                            view.apply_feed_snapshot(
                                &binding,
                                generation,
                                SnapshotPresentation::historical(outcome, &metadata),
                                cx,
                            )
                        } else {
                            false
                        }
                    }
                };
            }
            ColumnResult::Feed(Err(error)) => {
                self.feed_ready = None;
                view.apply_error(column, &binding, generation, error, cx);
            }
        });
        if reply.preliminary {
            self.view.update(cx, |view, cx| {
                view.set_refreshing(column, &binding, generation, cx);
            });
        }
        if let Some(activities) = feed_activities {
            self.enrich_starred_repositories(&activities, cx);
        }
        if reply.preliminary {
            cx.notify();
            return;
        }
        self.finish_read(column, cx);
    }

    /// Ends a column's read: restores the refresh affordance (including the Feed poll cooldown)
    /// without touching either snapshot.
    fn finish_read(&mut self, column: Column, cx: &mut Context<Self>) {
        let binding = self.binding.clone();
        let generation = self.generation;
        let reason = match column {
            Column::Feed => self.feed_ready.and_then(|ready| {
                ready.checked_duration_since(Instant::now()).map(|remaining| {
                    format!(
                        "GitHub asked Feed clients to wait about {} more second(s) before polling.",
                        remaining.as_secs().max(1)
                    )
                })
            }),
            Column::Home => None,
        };
        let retained_snapshot = matches!(
            self.published[Self::index(column)],
            PublishMark::Historical { .. }
        );
        self.view.update(cx, |view, cx| {
            view.finish_refresh(column, cx);
            view.set_cache_revalidation_failed(column, retained_snapshot, cx);
            view.set_refresh_availability(
                column,
                &binding,
                generation,
                match reason {
                    Some(reason) => RefreshAvailability::unavailable(reason),
                    None => RefreshAvailability::available(),
                },
                cx,
            );
        });
        if column == Column::Feed
            && let Some(ready) = self.feed_ready
        {
            self.schedule_feed_cooldown(ready, generation, cx);
        }
        cx.notify();
    }

    /// Re-enable only the Feed refresh affordance when its server-requested poll interval ends.
    /// This schedules no read and does not touch either snapshot.
    fn schedule_feed_cooldown(&mut self, ready: Instant, generation: u64, cx: &mut Context<Self>) {
        self.feed_cooldown_task = None;
        self.feed_cooldown_task = Some(cx.spawn(async move |this, cx| {
            let wait = ready.saturating_duration_since(Instant::now());
            if !wait.is_zero() {
                cx.background_executor().timer(wait).await;
            }
            let _ = this.update(cx, |page, cx| {
                if page.generation != generation
                    || !cooldown_expired(page.feed_ready, Instant::now())
                {
                    return;
                }
                page.feed_ready = None;
                page.feed_cooldown_task = None;
                let binding = page.binding.clone();
                let generation = page.generation;
                page.view.update(cx, |view, cx| {
                    view.set_refresh_availability(
                        Column::Feed,
                        &binding,
                        generation,
                        RefreshAvailability::available(),
                        cx,
                    );
                });
                cx.notify();
            });
        }));
    }

    #[cfg(test)]
    pub(crate) fn refresh_for_test(
        &mut self,
        column: Column,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.view
            .update(cx, |view, cx| view.refresh(column, window, cx));
    }

    #[cfg(test)]
    fn request_more(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let request = crate::ui::home::RefreshRequest {
            column: Column::Feed,
            binding: self.binding.clone(),
            generation: self.generation,
        };
        self.action(HomeAction::LoadMoreFeed(request), window, cx);
    }

    #[cfg(test)]
    pub(crate) fn load_more_for_test(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.request_more(window, cx);
    }

    #[cfg(test)]
    pub(crate) fn expire_feed_cooldown_for_test(&mut self, cx: &mut Context<Self>) {
        let Some(ready) = self.feed_ready else {
            return;
        };
        if !cooldown_expired(Some(ready), Instant::now()) {
            // Drive the same expiry branch without waiting for a real clock tick.
            self.feed_ready = Some(Instant::now() - Duration::from_millis(1));
        }
        let generation = self.generation;
        let binding = self.binding.clone();
        if self.generation != generation || !cooldown_expired(self.feed_ready, Instant::now()) {
            return;
        }
        self.feed_ready = None;
        self.feed_cooldown_task = None;
        self.view.update(cx, |view, cx| {
            view.set_refresh_availability(
                Column::Feed,
                &binding,
                generation,
                RefreshAvailability::available(),
                cx,
            );
        });
        cx.notify();
    }

    #[cfg(test)]
    pub(crate) fn feed_refresh_available_for_test(&self, cx: &gpui::App) -> bool {
        let view = self.view.read(cx);
        matches!(view.feed_state(), crate::ui::home::PanelState::Ready { .. })
            && view.feed_refresh_available()
    }

    #[cfg(test)]
    pub(crate) fn is_ready_for_test(&self, cx: &gpui::App) -> bool {
        let view = self.view.read(cx);
        matches!(view.home_state(), crate::ui::home::PanelState::Ready { .. })
            && !view.home_state().refreshing()
            && matches!(view.feed_state(), crate::ui::home::PanelState::Ready { .. })
            && !view.feed_state().refreshing()
            && self.work[0].is_none()
            && self.work[1].is_none()
    }

    #[cfg(test)]
    pub(crate) fn drain_for_test(&mut self, cx: &mut Context<Self>) {
        self.drain(cx);
    }

    fn stop(&mut self) {
        self.stop_work_without_session();
        self.session = None;
        self.cached = None;
        self.cache_partition = None;
        self.cache_authorization = None;
    }

    fn stop_work_without_session(&mut self) {
        for work in &mut self.work {
            if let Some(work) = work.take() {
                work.source.cancel();
            }
        }
        if let Some(append) = self.feed_append.take() {
            append.source.cancel();
        }
        for (_, enrich) in self.feed_enrich_work.drain() {
            enrich.work.source.cancel();
        }
        self.feed_append_epoch = self.feed_append_epoch.saturating_add(1);
        self.inbox.lock().expect("home inbox").clear();
        self.append_inbox.lock().expect("home append inbox").clear();
        self.enrich_inbox.lock().expect("home enrich inbox").clear();
        self.published = [PublishMark::Empty, PublishMark::Empty];
        self.feed_cooldown_task = None;
        self.feed_ready = None;
        self.feed_next_page = None;
        self.feed_seen_ids.clear();
        self.feed_repo_descriptions.clear();
        self.feed_source = None;
        self.feed_enrich_request = self.feed_enrich_request.saturating_add(1);
    }

    /// Starts one bounded load-more of the Feed's next older source page.
    ///
    /// At most one append runs per account/generation: the in-flight guard plus
    /// the view's loading state prevent duplicates from repeated scroll/resize
    /// callbacks. The request uses the same captured session and account context
    /// as the first read, so account switches and refresh reject stale replies.
    fn load_more_feed(&mut self, request: crate::ui::home::RefreshRequest, cx: &mut Context<Self>) {
        if self.feed_append.is_some() {
            return;
        }
        // A replacement (first-page) Feed read owns the continuation state; never
        // start an append while it is running, or it could capture a stale cursor
        // and skip the pages between the old and new snapshots.
        if self.work[Self::index(Column::Feed)].is_some() {
            return;
        }
        let Some(next) = self.feed_next_page else {
            return;
        };
        let Some(session) = self.session.clone() else {
            return;
        };
        let Some(services) = self.services.clone() else {
            return;
        };
        let Some(source) = self.feed_source.clone() else {
            return;
        };
        let context = session.context().clone();
        if !services.repositories().is_current(&context) {
            self.feed_append_failed(request.generation, next.page, cx);
            return;
        }
        let work = Work::new();
        let cancel = work.token.clone();
        self.feed_append = Some(work);
        let binding = self.binding.clone();
        let generation = self.generation;
        self.view.update(cx, |view, cx| {
            view.feed_append_loading(&binding, generation, cx);
        });
        let append_inbox = self.append_inbox.clone();
        let alive = self.alive.clone();
        let selection = self.selection;
        let append_epoch = self.feed_append_epoch;
        let reply_context = context.clone();
        let mut seen = self.feed_seen_ids.clone();
        let cached = self.cached.clone();
        let authorization = self.cache_authorization.clone();
        let cache_partition = self.cache_partition.clone().unwrap_or_default();
        let submitted = services.executor().handle().spawn(async move {
            let result = if let Some(cached) = cached {
                // A collection keeps its origin for its whole lifetime. Never
                // append a historical page to a network first page (or vice versa).
                let (mode, collection) = match &source {
                    ReadSource::Network { collection } => (PageReadMode::Online, *collection),
                    ReadSource::Historical { collection, .. } => {
                        (PageReadMode::Offline, *collection)
                    }
                };
                let cached_result = cached
                    .feed_page(
                        mode,
                        next,
                        collection,
                        &FeedLimits::default(),
                        &FollowingLimits::default(),
                        &PullRequestDetailLimits::default(),
                        FEED_AUTHOR_LOOKUP_LIMIT,
                        &mut seen,
                        cancel.clone(),
                    )
                    .await;
                let result = match cached_result {
                    Err(error) if matches!(source, ReadSource::Network { .. }) => {
                        match cache_failure(error) {
                            CachedReadFailure::UncachedOnline => session
                                .feed_page(
                                    next,
                                    &FeedLimits::default(),
                                    &FollowingLimits::default(),
                                    &PullRequestDetailLimits::default(),
                                    FEED_AUTHOR_LOOKUP_LIMIT,
                                    &mut seen,
                                    cancel.clone(),
                                )
                                .await
                                .map_err(AppendError::Read),
                            CachedReadFailure::Network(error) => Err(AppendError::Read(error)),
                            CachedReadFailure::AuthOrContext(error) => {
                                Err(AppendError::Read(error))
                            }
                        }
                    }
                    Err(error) => Err(AppendError::Read(cache_miss_failure(error))),
                    Ok(page) => unpack_cached(page, &cache_partition)
                        .map_err(|error| AppendError::Read(cache_miss_failure(error)))
                        .and_then(|page| {
                            page.ok_or(AppendError::NotCached)
                                .map(|page| crate::data::Scoped {
                                    context: context.clone(),
                                    value: page.value,
                                })
                        }),
                };
                result.map(|page| (page.value.into_outcome(), seen.clone(), source))
            } else {
                session
                    .feed_page(
                        next,
                        &FeedLimits::default(),
                        &FollowingLimits::default(),
                        &PullRequestDetailLimits::default(),
                        FEED_AUTHOR_LOOKUP_LIMIT,
                        &mut seen,
                        cancel,
                    )
                    .await
                    .map_err(AppendError::Read)
                    .map(|page| {
                        (
                            page.value.into_outcome(),
                            seen.clone(),
                            ReadSource::Network { collection: None },
                        )
                    })
            };
            if *alive.borrow()
                && authorization
                    .as_ref()
                    .is_none_or(CacheAuthorization::is_current)
            {
                append_inbox
                    .lock()
                    .expect("home append inbox")
                    .push_back(AppendReply {
                        generation,
                        append_epoch,
                        selection,
                        authorization,
                        context: reply_context,
                        result,
                    });
            }
        });
        if submitted.is_err() {
            self.feed_append = None;
            self.feed_append_failed(generation, next.page, cx);
        }
    }

    fn feed_append_failed(&mut self, generation: u64, page: u32, cx: &mut Context<Self>) {
        if generation != self.generation {
            return;
        }
        self.feed_append = None;
        let binding = self.binding.clone();
        self.view.update(cx, |view, cx| {
            view.feed_append_failed(&binding, generation, page, cx);
        });
        cx.notify();
    }

    /// Asynchronously enriches repository descriptions for starred repository cards.
    /// Deduplicates repository requests and uses account-scoped caching for the
    /// current feed lifecycle.
    fn enrich_starred_repositories(
        &mut self,
        activities: &[crate::domain::home::FeedActivity],
        cx: &mut Context<Self>,
    ) {
        let binding = self.binding.clone();
        let generation = self.generation;

        // Collect distinct repositories that do not yet have a cached entry.
        let mut needed = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for activity in activities {
            if activity.kind == crate::domain::home::FeedActivityKind::RepositoryStarred {
                let (owner, repo) = activity
                    .event
                    .repository
                    .name
                    .split_once('/')
                    .map_or(("", activity.event.repository.name.as_str()), |(o, r)| {
                        (o, r)
                    });
                let key = format!("{owner}/{repo}").to_ascii_lowercase();
                if !owner.is_empty()
                    && !repo.is_empty()
                    && !self.feed_repo_descriptions.contains_key(&key)
                    && !self
                        .feed_enrich_work
                        .values()
                        .any(|work| work.repositories.contains(&key))
                    && seen.insert(key)
                {
                    needed.push((owner.to_string(), repo.to_string()));
                }
            }
        }

        // Send any descriptions that are already known immediately.
        let known: std::collections::HashMap<String, String> = self
            .feed_repo_descriptions
            .iter()
            .filter_map(|(k, v)| v.as_ref().map(|desc| (k.clone(), desc.clone())))
            .collect();
        if !known.is_empty() {
            self.view.update(cx, |view, cx| {
                view.set_repository_descriptions(&binding, generation, known, cx);
            });
        }

        if needed.is_empty() {
            return;
        }

        let Some(session) = self.session.clone() else {
            return;
        };
        let Some(services) = self.services.clone() else {
            return;
        };
        let context = session.context().clone();
        if !services.repositories().is_current(&context) {
            return;
        }

        let work = Work::new();
        let cancel = work.token.clone();
        self.feed_enrich_request = self.feed_enrich_request.saturating_add(1);
        let request = self.feed_enrich_request;
        self.feed_enrich_work.insert(
            request,
            EnrichWork {
                work,
                repositories: needed
                    .iter()
                    .map(|(owner, name)| format!("{owner}/{name}").to_ascii_lowercase())
                    .collect(),
            },
        );
        let append_epoch = self.feed_append_epoch;
        let mode = match self.feed_source {
            Some(ReadSource::Network { .. }) | None => PageReadMode::Online,
            Some(ReadSource::Historical { .. }) => PageReadMode::Offline,
        };
        let cached = self.cached.clone();
        let authorization = self.cache_authorization.clone();
        let cache_partition = self.cache_partition.clone();

        let enrich_inbox = self.enrich_inbox.clone();
        let alive = self.alive.clone();
        let selection = self.selection;
        let reply_context = context.clone();

        let submitted = services.executor().handle().spawn(async move {
            let result =
                if let Some(cached) = cached {
                    match cached
                        .repository_descriptions(mode, needed.clone(), 20, cancel.clone())
                        .await
                    {
                        Err(error) if matches!(mode, PageReadMode::Online) => {
                            match cache_failure(error) {
                                CachedReadFailure::UncachedOnline => session
                                    .repository_descriptions(needed, 20, cancel.clone())
                                    .await
                                    .map(|value| EnrichmentResult {
                                        descriptions: value.value,
                                        cache_partition: None,
                                    }),
                                CachedReadFailure::Network(error) => Err(error),
                                CachedReadFailure::AuthOrContext(error) => Err(error),
                            }
                        }
                        result => result
                            .map_err(cache_miss_failure)
                            .and_then(|value| match value.value {
                                PageValue::Value { value, origin, .. } => Ok(EnrichmentResult {
                                    descriptions: value,
                                    cache_partition: matches!(
                                        origin,
                                        PageOrigin::HistoricalSnapshot
                                    )
                                    .then_some(cache_partition)
                                    .flatten(),
                                }),
                                PageValue::Miss(_) => Err(HomeError::InvalidResponse {
                                    message: "Repository descriptions are not cached.".into(),
                                }),
                            }),
                    }
                } else {
                    session
                        .repository_descriptions(needed, 20, cancel)
                        .await
                        .map(|value| EnrichmentResult {
                            descriptions: value.value,
                            cache_partition: None,
                        })
                };
            if *alive.borrow()
                && authorization
                    .as_ref()
                    .is_none_or(CacheAuthorization::is_current)
            {
                enrich_inbox
                    .lock()
                    .expect("enrich inbox")
                    .push_back(EnrichReply {
                        generation,
                        append_epoch,
                        selection,
                        authorization,
                        context: reply_context,
                        request,
                        result,
                    });
            }
        });
        if submitted.is_err() {
            self.feed_enrich_work.remove(&request);
        }
    }

    fn apply_enrichment(&mut self, reply: EnrichReply, cx: &mut Context<Self>) {
        if reply.generation != self.generation
            || reply.selection != self.selection
            || !self
                .services
                .as_ref()
                .is_some_and(|services| services.repositories().is_current(&reply.context))
            || !self
                .session
                .as_ref()
                .is_some_and(|session| session.context() == &reply.context)
            || reply.append_epoch != self.feed_append_epoch
            || !self.feed_enrich_work.contains_key(&reply.request)
            || self.cache_authorization.as_ref() != reply.authorization.as_ref()
            || reply
                .authorization
                .as_ref()
                .is_some_and(|authorization| !authorization.is_current())
        {
            return;
        }
        if self.cached.is_some()
            && self
                .services
                .as_ref()
                .is_none_or(|services| services.repositories().cache(&reply.context).is_none())
        {
            self.unavailable(
                "Saved content is no longer available for this account or authorization.",
                cx,
            );
            return;
        }
        self.feed_enrich_work.remove(&reply.request);
        let Ok(result) = reply.result else {
            return;
        };
        if let Some(partition) = result.cache_partition
            && self.cache_partition.as_deref() != Some(partition.as_str())
        {
            return;
        }
        let binding = self.binding.clone();
        let generation = self.generation;

        for (k, v) in result.descriptions {
            self.feed_repo_descriptions.insert(k, v);
        }

        let known: std::collections::HashMap<String, String> = self
            .feed_repo_descriptions
            .iter()
            .filter_map(|(k, v)| v.as_ref().map(|desc| (k.clone(), desc.clone())))
            .collect();
        self.view.update(cx, |view, cx| {
            view.set_repository_descriptions(&binding, generation, known, cx);
        });
        cx.notify();
    }
}

#[cfg(test)]
#[path = "home/tests.rs"]
mod tests;

#[cfg(test)]
#[path = "home/shell_nav_tests.rs"]
mod shell_nav_tests;

impl Render for HomePage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.clear_stale_context(cx);
        self.view.clone()
    }
}

impl Drop for HomePage {
    fn drop(&mut self) {
        self.alive.send_replace(false);
        self.stop();
    }
}
