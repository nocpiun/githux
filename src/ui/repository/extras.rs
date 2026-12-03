//! Repository-scoped overview composition. Branch changes never restart these reads.
use super::{PageAction, PageError, RepositoryPage, Work, format_sync_age};
use crate::data::page_cache::{
    CachedPageReadSession, PageCacheError, PageOrigin, PageReadMode, PageValue,
};
use crate::data::{PageReadSession, RepositoryReadContext};
use crate::domain::cache::CacheCompleteness;
use crate::domain::error::GitHubError;
use crate::domain::profile::ProfileError;
use crate::domain::repository::RepositoryIdentity;
use crate::domain::repository_extras::{
    ExtrasCompleteness, ReleaseSummaryOutcome, RepositoryExtrasError,
};
use crate::github::RepositoryExtrasLimits;
use crate::storage::cache::CacheAuthorization;
use crate::ui::repository_overview::{
    OverviewAction, OverviewBinding, OverviewSection, OverviewUpdate, ReleasesData,
    RepositoryOverview, SectionState,
};
use gpui::{AppContext, Context, Entity, Window};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

#[derive(Clone, Copy, Debug)]
enum Endpoint {
    /// Bounded metadata-only release summary: GitHub's own visible count and its
    /// `latestRelease`. This is the normal overview path; the full REST release
    /// list is deliberately not read here because a single release body can be
    /// larger than the fixed response bound, and repeating that transfer on every
    /// refresh would never converge.
    Releases,
    Contributors,
    Languages,
}
impl Endpoint {
    fn index(self) -> usize {
        match self {
            Self::Releases => 0,
            Self::Contributors => 1,
            Self::Languages => 2,
        }
    }
    /// Every endpoint the overview reads, in slot order.
    const ALL: [Endpoint; 3] = [
        Endpoint::Releases,
        Endpoint::Contributors,
        Endpoint::Languages,
    ];
}
struct Reply {
    binding: OverviewBinding,
    context: RepositoryReadContext,
    /// In-process cache invalidation token captured before this read.
    authorization: Option<CacheAuthorization>,
    endpoint: Endpoint,
    request: u64,
    update: OverviewUpdate,
    failed: bool,
}
struct CountsReply {
    binding: OverviewBinding,
    context: RepositoryReadContext,
    authorization: Option<CacheAuthorization>,
    request: u64,
    result: Result<
        (crate::domain::repository_counts::RepositoryCounts, bool),
        crate::domain::repository_counts::CountsError,
    >,
}
#[derive(Default)]
pub(super) struct Extras {
    pub view: Option<Entity<RepositoryOverview>>,
    pub(super) dependents: super::dependents::State,
    session: Option<PageReadSession>,
    cached: Option<CachedPageReadSession>,
    binding: Option<OverviewBinding>,
    requests: [u64; 3],
    work: [Option<Work>; 3],
    /// Retained until the next repository refresh, including cache previews that finish late.
    interruption: Option<PageError>,
    inbox: Arc<Mutex<VecDeque<Reply>>>,
    pub counts: Option<crate::domain::repository_counts::RepositoryCounts>,
    pub counts_historical: bool,
    counts_work: Option<Work>,
    counts_inbox: Arc<Mutex<VecDeque<CountsReply>>>,
    counts_request: u64,
    /// Token captured before the overview reads that are currently displayed, so
    /// invalidation is detected without any storage access.
    displayed_authorization: Option<CacheAuthorization>,
}
impl Extras {
    /// Cancel one read pass while retaining the same authorized displayed overview and binding.
    pub fn cancel_reads(&mut self) {
        self.interruption = None;
        self.dependents.cancel();
        for (index, work) in self.work.iter_mut().enumerate() {
            if let Some(work) = work.take() {
                work.source.cancel();
            }
            self.requests[index] = self.requests[index].wrapping_add(1);
        }
        if let Some(work) = self.counts_work.take() {
            work.source.cancel();
        }
        self.counts_request = self.counts_request.wrapping_add(1);
        self.inbox.lock().expect("overview inbox").clear();
        self.counts_inbox.lock().expect("count inbox").clear();
    }

    pub fn stop(&mut self) {
        self.cancel_reads();
        self.dependents = Default::default();
        self.counts = None;
        self.counts_historical = false;
        self.displayed_authorization = None;
        self.view = None;
        self.session = None;
        self.cached = None;
        self.binding = None;
        self.inbox.lock().expect("overview inbox").clear();
    }
    /// Whether any overview section (Releases, Latest, Contributors, Languages) or OPEN
    /// Issues/PR count read is currently in flight.
    pub(super) fn has_in_flight(&self) -> bool {
        self.dependents.busy()
            || self.counts_work.is_some()
            || self.work.iter().any(Option::is_some)
    }

    /// Whether the displayed overview's own cache authorization is still current.
    /// Lock-free atomic loads only, so the page's render/receiver checks can call
    /// it without touching storage.
    pub(super) fn authorization_current(&self) -> bool {
        self.displayed_authorization
            .as_ref()
            .is_none_or(CacheAuthorization::is_current)
    }

    fn accepts(&self, page: &RepositoryPage, binding: &OverviewBinding) -> bool {
        page.active
            && self.binding.as_ref() == Some(binding)
            // The binding identifies displayed data; request counters identify refresh passes.
            // activate/rebind stop the overview entirely before changing authorization.
            && page
                .details
                .as_ref()
                .is_some_and(|details| details.identity == binding.repository)
            && self.session.as_ref().is_some_and(|session| {
                Some(session.context()) == page.context.as_ref() && session.verify()
            })
            && page.cache_allowed()
            && self.authorization_current()
    }
}
impl RepositoryPage {
    /// Starts (or refreshes) the embedded overview.
    ///
    /// `preliminary` marks reads driven by the cache-first bundle: they use the persisted snapshot
    /// and must not publish "not cached" errors, because the online chain is still going to answer
    /// those sections. A section that is genuinely unavailable offline still reports it once the
    /// online result has arrived and settled.
    pub(super) fn start_overview(
        &mut self,
        repository: RepositoryIdentity,
        preliminary: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sync_releases(preliminary, cx);
        // The page can be painted twice for one generation now: first from the persisted snapshot,
        // then from the network. Re-creating the overview for the same repository and generation
        // would throw away the cached release/contributor/language values that are already on
        // screen, so an existing binding is kept and only its reads are re-issued.
        if self.extras.view.is_some()
            && self
                .extras
                .binding
                .as_ref()
                .is_some_and(|binding| binding.repository == repository)
            && self
                .extras
                .binding
                .as_ref()
                .is_some_and(|binding| self.extras.accepts(self, binding))
        {
            let offline_only = self
                .details_provenance
                .as_ref()
                .is_some_and(|prov| prov.origin == crate::data::RepositoryCacheOrigin::Snapshot);
            // Keep the token belonging to the retained values. A new read cannot re-authorize
            // an older displayed section by swapping its invalidation token.
            let authorization = self.extras.displayed_authorization.clone();
            self.start_dependents(offline_only || preliminary);
            self.read_counts(offline_only, authorization.clone());
            for endpoint in Endpoint::ALL {
                self.read_extra(
                    endpoint,
                    offline_only,
                    preliminary,
                    authorization.clone(),
                    cx,
                );
            }
            return;
        }
        self.extras.stop();
        let binding = OverviewBinding::new(
            self.context
                .as_ref()
                .expect("repository context")
                .auth()
                .account
                .clone(),
            repository.clone(),
            self.generation,
        );
        let view = cx.new(|cx| RepositoryOverview::new(binding.clone(), window, cx));
        let owner = cx.weak_entity();
        let commits = self.commit_summary();
        let cache_failed = self.commit_summary_cache_failed();
        view.update(cx, |view, cx| {
            view.set_commit_summary(commits, cache_failed, cx);
            let summary_owner = owner.clone();
            view.set_additional_groups(std::rc::Rc::new(move |cx| {
                summary_owner.upgrade().map_or_else(Vec::new, |page| {
                    super::metadata::summary_groups(page.read(cx), &summary_owner, cx)
                })
            }));
            view.on_action(std::rc::Rc::new(move |action, window, cx| {
                let owner = owner.clone();
                window.defer(cx, move |window, cx| {
                    let _ = owner.update(cx, |page, cx| page.overview_action(action, window, cx));
                });
            }))
        });
        self.extras.view = Some(view);
        self.extras.binding = Some(binding.clone());
        let session = self.services.accounts.page_session();
        match session {
            Ok(session) if Some(session.context()) == self.context.as_ref() && session.verify() => {
                self.extras.cached = self
                    .services
                    .accounts
                    .repo_service()
                    .cache(session.context())
                    .and_then(|cache| {
                        let (store, scope) = cache.into_parts();
                        CachedPageReadSession::new(session.clone(), store, scope).ok()
                    });
                self.extras.session = Some(session);
            }
            _ => {
                if let Some(view) = &self.extras.view {
                    view.update(cx, |view, cx| {
                        let message =
                            "Authorization changed. Activate this page again.".to_string();
                        view.apply(
                            &binding,
                            OverviewUpdate::Releases(SectionState::Error {
                                message: message.clone(),
                            }),
                            cx,
                        );
                        view.apply(
                            &binding,
                            OverviewUpdate::Contributors(SectionState::Error {
                                message: message.clone(),
                            }),
                            cx,
                        );
                        view.apply(
                            &binding,
                            OverviewUpdate::Languages(SectionState::Error { message }),
                            cx,
                        );
                    });
                }
                self.check_authorization(cx);
                return;
            }
        }
        let offline_only = self
            .details_provenance
            .as_ref()
            .is_some_and(|prov| prov.origin == crate::data::RepositoryCacheOrigin::Snapshot);
        // One token per overview generation: captured before any of its reads and
        // retained while the values it produces are displayed.
        let authorization = self.current_authorization(repository.id());
        self.extras.displayed_authorization = authorization.clone();
        self.start_dependents(offline_only || preliminary);
        self.read_counts(offline_only, authorization.clone());
        for endpoint in Endpoint::ALL {
            self.read_extra(
                endpoint,
                offline_only,
                preliminary,
                authorization.clone(),
                cx,
            );
        }
    }

    /// Captures the shared cache authorization token for `repository_id`.
    ///
    /// In-process only: it takes the store's dedicated authorizations mutex and
    /// never waits for SQLite or files.
    pub(super) fn current_authorization(&self, repository_id: u64) -> Option<CacheAuthorization> {
        let binding = self.cache_binding.as_ref()?;
        Self::capture_authorization(binding.store(), binding.scope(), Some(repository_id))
    }
    fn read_counts(&mut self, offline_only: bool, authorization: Option<CacheAuthorization>) {
        let Some(session) = self.extras.session.clone() else {
            return;
        };
        let cached = self.extras.cached.clone();
        let binding = self.extras.binding.clone().unwrap();
        let context = session.context().clone();
        let inbox = self.extras.counts_inbox.clone();
        self.extras.counts_request += 1;
        let request = self.extras.counts_request;
        let work = Work::new();
        let cancel = work.token();
        self.extras.counts_work = Some(work);
        if self
            .services
            .executor
            .handle()
            .spawn(async move {
                let result = match cached {
                    Some(cached) => {
                        read_cached_counts(&cached, &binding.repository, offline_only, cancel).await
                    }
                    None if offline_only => {
                        Err(crate::domain::repository_counts::CountsError::RepositoryIdentity)
                    }
                    None => session
                        .repository_counts(&binding.repository, cancel)
                        .await
                        .map(|value| (value.value, false)),
                };
                inbox.lock().expect("count inbox").push_back(CountsReply {
                    binding,
                    context,
                    authorization,
                    request,
                    result,
                });
            })
            .is_err()
        {
            self.extras.counts_work = None;
        }
    }
    fn read_extra(
        &mut self,
        endpoint: Endpoint,
        offline_only: bool,
        preliminary: bool,
        authorization: Option<CacheAuthorization>,
        cx: &mut Context<Self>,
    ) {
        let Some(binding) = self.extras.binding.clone() else {
            return;
        };
        if !self.extras.accepts(self, &binding) {
            return;
        }
        let index = endpoint.index();
        if let Some(work) = self.extras.work[index].take() {
            work.source.cancel();
        }
        self.extras.requests[index] += 1;
        let request = self.extras.requests[index];
        let work = Work::new();
        let cancel = work.token();
        self.extras.work[index] = Some(work);
        let loading = match endpoint {
            Endpoint::Releases => OverviewUpdate::Releases(SectionState::Loading),
            Endpoint::Contributors => OverviewUpdate::Contributors(SectionState::Loading),
            Endpoint::Languages => OverviewUpdate::Languages(SectionState::Loading),
        };
        self.extras.view.as_ref().unwrap().update(cx, |view, cx| {
            view.begin_refresh(&binding, &loading, cx);
        });
        // A section already showing a cached value keeps it while the online re-read runs: turning
        // it back into a spinner would hide readable content for no reason. A truly empty section
        // still shows the loading state.
        if !matches!(
            self.extras
                .view
                .as_ref()
                .map(|view| view.read(cx))
                .map(|view| match endpoint {
                    Endpoint::Releases => view.releases().value().is_some(),
                    Endpoint::Contributors => view.contributors().value().is_some(),
                    Endpoint::Languages => view.languages().value().is_some(),
                }),
            Some(true)
        ) {
            self.extras.view.as_ref().unwrap().update(cx, |view, cx| {
                view.apply(&binding, loading, cx);
            });
        }
        let session = self.extras.session.clone().unwrap();
        let cached = self.extras.cached.clone();
        let context = session.context().clone();
        let inbox = self.extras.inbox.clone();
        let alive = self.alive.clone();
        let repository = binding.repository.clone();
        let submitted = self.services.executor.handle().spawn(async move {
            let limits = RepositoryExtrasLimits::default();
            let update = match cached {
                Some(cached) => {
                    read_cached_extra(
                        &cached,
                        &session,
                        endpoint,
                        &repository,
                        &limits,
                        offline_only,
                        preliminary,
                        cancel,
                    )
                    .await
                }
                None if offline_only => {
                    let message = "Cached overview is unavailable while offline.".to_string();
                    match endpoint {
                        Endpoint::Releases => {
                            OverviewUpdate::Releases(SectionState::Error { message })
                        }
                        Endpoint::Contributors => {
                            OverviewUpdate::Contributors(SectionState::Error { message })
                        }
                        Endpoint::Languages => {
                            OverviewUpdate::Languages(SectionState::Error { message })
                        }
                    }
                }
                None => read_online_extra(&session, endpoint, &repository, &limits, cancel).await,
            };
            if *alive.borrow() {
                inbox.lock().expect("overview inbox").push_back(Reply {
                    binding,
                    context,
                    authorization,
                    endpoint,
                    request,
                    failed: update.has_error()
                        || (!offline_only && !preliminary && update.is_historical()),
                    update,
                });
            }
        });
        if submitted.is_err() {
            self.extras.work[index] = None;
            let message = "Background services are closing.".to_string();
            let update = match endpoint {
                Endpoint::Releases => OverviewUpdate::Releases(SectionState::Error { message }),
                Endpoint::Contributors => {
                    OverviewUpdate::Contributors(SectionState::Error { message })
                }
                Endpoint::Languages => OverviewUpdate::Languages(SectionState::Error { message }),
            };
            let binding = self.extras.binding.as_ref().unwrap();
            self.extras.view.as_ref().unwrap().update(cx, |view, cx| {
                view.apply_result(binding, update, true, cx);
            });
        }
    }
    pub(super) fn interrupt_overview_refresh(&mut self, cx: &mut Context<Self>) {
        let error = PageError::new("Refresh was interrupted by a branch change.", None, true);
        self.extras.interruption = Some(error.clone());
        self.settle_overview_after_refresh_error(&error, cx);
    }

    pub(super) fn settle_overview_after_refresh_error(
        &mut self,
        error: &PageError,
        cx: &mut Context<Self>,
    ) {
        let Some((view, binding)) = self.extras.view.clone().zip(self.extras.binding.clone())
        else {
            return;
        };
        for endpoint in Endpoint::ALL {
            if self.extras.work[endpoint.index()].is_some() {
                continue;
            }
            let loading = match endpoint {
                Endpoint::Releases => view.read(cx).releases().is_loading(),
                Endpoint::Contributors => view.read(cx).contributors().is_loading(),
                Endpoint::Languages => view.read(cx).languages().is_loading(),
            };
            if !loading {
                continue;
            }
            let message = error.title.clone();
            let update = match endpoint {
                Endpoint::Releases => OverviewUpdate::Releases(SectionState::Error { message }),
                Endpoint::Contributors => {
                    OverviewUpdate::Contributors(SectionState::Error { message })
                }
                Endpoint::Languages => OverviewUpdate::Languages(SectionState::Error { message }),
            };
            view.update(cx, |view, cx| {
                view.apply(&binding, update, cx);
            });
        }
    }

    pub(super) fn drain_overview(&mut self, cx: &mut Context<Self>) {
        self.drain_dependents(cx);
        let mut completed = false;
        let counts: Vec<_> = self
            .extras
            .counts_inbox
            .lock()
            .expect("count inbox")
            .drain(..)
            .collect();
        for reply in counts {
            if reply.request == self.extras.counts_request
                && Self::authorization_current(&reply.authorization)
                && self.extras.accepts(self, &reply.binding)
                && self.context.as_ref() == Some(&reply.context)
                && self
                    .services
                    .accounts
                    .repo_service()
                    .is_current(&reply.context)
            {
                self.extras.counts_work = None;
                completed = true;
                match reply
                    .result
                    .ok()
                    .filter(|(value, _)| value.repository == reply.binding.repository)
                {
                    // Historical counts are withheld rather than drawn
                    // identically to freshly verified OPEN counts: the tab badges
                    // have no per-count provenance marker, so a stale number
                    // would read as current.
                    Some((_, true)) => {
                        self.extras.counts = None;
                        self.extras.counts_historical = true;
                    }
                    Some((value, false)) => {
                        self.extras.counts = Some(value);
                        self.extras.counts_historical = false;
                    }
                    None => {
                        self.extras.counts = None;
                        self.extras.counts_historical = false;
                    }
                }
                cx.notify();
            }
        }
        let replies: Vec<_> = self
            .extras
            .inbox
            .lock()
            .expect("overview inbox")
            .drain(..)
            .collect();
        for reply in replies {
            if self.extras.requests[reply.endpoint.index()] != reply.request
                || !Self::authorization_current(&reply.authorization)
                || !self.extras.accepts(self, &reply.binding)
                || self.context.as_ref() != Some(&reply.context)
                || !self
                    .services
                    .accounts
                    .repo_service()
                    .is_current(&reply.context)
            {
                continue;
            }
            self.extras.work[reply.endpoint.index()] = None;
            completed = true;
            self.extras.view.as_ref().unwrap().update(cx, |view, cx| {
                view.apply_result(&reply.binding, reply.update, reply.failed, cx);
            });
            // The language strip is composed by the page from this same state.
            cx.notify();
        }
        // A cache-only miss may finish after its summary successor fails or is canceled. Settle
        // that unanswered preview once its actual read has completed.
        if completed
            && let Some(error) = self
                .error
                .clone()
                .or_else(|| self.extras.interruption.clone())
        {
            self.settle_overview_after_refresh_error(&error, cx);
        }
    }
    pub(super) fn overview_action(
        &mut self,
        action: OverviewAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let binding = match &action {
            OverviewAction::OpenCommits { binding }
            | OverviewAction::Refresh { binding, .. }
            | OverviewAction::OpenRelease { binding, .. }
            | OverviewAction::OpenContributor { binding, .. } => binding,
        };
        if !self.extras.accepts(self, binding) {
            return;
        }
        let authorization = self.extras.displayed_authorization.clone();
        match action {
            OverviewAction::OpenCommits { .. } => self.open_commit_history(cx),
            OverviewAction::Refresh { section, .. } => match section {
                // A scoped retry re-reads the same values, so it reuses the token
                // that already authorizes the displayed overview.
                OverviewSection::Releases => {
                    self.read_extra(Endpoint::Releases, false, false, authorization.clone(), cx)
                }
                OverviewSection::Contributors => self.read_extra(
                    Endpoint::Contributors,
                    false,
                    false,
                    authorization.clone(),
                    cx,
                ),
                OverviewSection::Languages => {
                    self.read_extra(Endpoint::Languages, false, false, authorization, cx)
                }
            },
            action => {
                let Some(view) = self.extras.view.as_ref() else {
                    return;
                };
                let view = view.read(cx);
                let valid = match &action {
                    OverviewAction::OpenRelease {
                        release_id,
                        tag_name,
                        html_url,
                        ..
                    } => {
                        // The bounded summary is the version the row shows; a host that applies
                        // the full latest endpoint independently keeps that source too.
                        let summary = view
                            .releases()
                            .value()
                            .and_then(|data| data.summary.as_ref())
                            .and_then(|summary| summary.latest.as_ref())
                            .is_some_and(|latest| {
                                latest.id == *release_id
                                    && latest.tag_name == *tag_name
                                    && latest.html_url.as_deref() == html_url.as_deref()
                            });
                        summary
                            || view
                                .latest_release()
                                .and_then(SectionState::value)
                                .and_then(|latest| latest.release.as_ref())
                                .is_some_and(|release| {
                                    release.id == *release_id
                                        && release.tag_name == *tag_name
                                        && release.html_url == *html_url
                                })
                    }
                    OverviewAction::OpenContributor {
                        login, html_url, ..
                    } => view.contributors().value().is_some_and(|value| {
                        value.contributors.iter().any(|person| {
                            person.login == *login
                                && person.html_url == *html_url
                                && person.html_url.is_some()
                        })
                    }),
                    _ => false,
                };
                if valid {
                    match action {
                        OverviewAction::OpenRelease { release_id, .. } => {
                            self.open_summary_release(release_id, cx);
                        }
                        action => self.emit(PageAction::Overview(action), window, cx),
                    }
                }
            }
        }
    }
    pub(super) fn repository_binding(&self) -> Option<OverviewBinding> {
        self.extras
            .binding
            .clone()
            .filter(|binding| self.extras.accepts(self, binding))
    }
    pub fn overview(&self) -> Option<&Entity<RepositoryOverview>> {
        self.extras.view.as_ref()
    }
}

fn is_transient_github(error: &GitHubError) -> bool {
    match error {
        GitHubError::Network { .. }
        | GitHubError::Timeout { .. }
        | GitHubError::RateLimited { .. } => true,
        GitHubError::UnexpectedStatus { status } => *status >= 500,
        _ => false,
    }
}

fn is_transient_extras(error: &RepositoryExtrasError) -> bool {
    match error {
        RepositoryExtrasError::GitHub(inner) => is_transient_github(inner),
        RepositoryExtrasError::Summary(ProfileError::GitHub(inner)) => is_transient_github(inner),
        _ => false,
    }
}

/// What the overview says instead of an implementation limit. A full release
/// body or a single latest release can exceed the fixed response bound; the same
/// request cannot be made smaller, so the user is told what to do next instead of
/// being offered a retry that must fail again.
const RELEASES_TOO_LARGE: &str = "Releases could not be summarized because a response is larger than the read limit. Open this repository's releases on GitHub to view them.";

/// An answer the client could not turn into a release summary. Repeating the same
/// query is unlikely to help, and it is not evidence that the repository has no
/// releases, so it is reported as an unknown observation with a next step.
const RELEASES_UNREADABLE: &str = "The release summary could not be read. Open this repository's releases on GitHub to view them.";

/// The result of one bounded metadata-only release summary read.
// The observation is naturally the largest variant; boxing it would only move the
// size into a heap allocation on the happy path.
#[allow(clippy::large_enum_variant)]
enum SummaryRead {
    Observed(
        ReleaseSummaryOutcome,
        PageOrigin,
        Option<crate::domain::cache::CacheMetadata>,
    ),
    /// A fixed size bound or an unreadable answer: repeating the identical request
    /// cannot help, but the section is still an unknown observation, not an empty one.
    Permanent(String),
    /// Network, timeout, 5xx, rate limit or cache plumbing: a retry may succeed, so
    /// a previously stored observation may stay on screen meanwhile.
    Transient(String),
    /// An authoritative answer that this read is not allowed: rejected credential,
    /// forbidden scope/SSO, or a repository the account cannot see. Retained data
    /// must not keep standing in for content the account was just refused.
    Denied(String),
}

/// One online bounded release summary read.
///
/// This is the overview's normal Releases source. It asks GitHub for its own
/// visible release count and its `latestRelease` selection through one small
/// query, so a repository whose full release bodies are larger than the fixed
/// REST response bound still gets an accurate count and version, and reopening
/// or refreshing never repeats a request known to be too large.
async fn read_release_summary(
    session: &PageReadSession,
    cached: Option<&CachedPageReadSession>,
    repository: &RepositoryIdentity,
    cancel: crate::network::cancel::CancellationToken,
) -> SummaryRead {
    match cached {
        Some(cached) => {
            match cached
                .release_summary(PageReadMode::Online, repository, cancel)
                .await
            {
                Ok(scoped) => match scoped.value {
                    PageValue::Value {
                        value,
                        origin,
                        metadata,
                    } => SummaryRead::Observed(value, origin, Some(metadata)),
                    PageValue::Miss(_) => SummaryRead::Transient(
                        "The release summary could not be stored in the local cache.".into(),
                    ),
                },
                Err(PageCacheError::Read(error)) => summary_failure(error),
                Err(PageCacheError::Cache(error)) => SummaryRead::Transient(error.to_string()),
                Err(PageCacheError::Context(error)) => SummaryRead::Transient(error.to_string()),
            }
        }
        None => match session.release_summary(repository, cancel).await {
            Ok(scoped) => SummaryRead::Observed(scoped.value, PageOrigin::Network, None),
            Err(error) => summary_failure(error),
        },
    }
}

/// A stored summary snapshot, used when the online summary read failed or while
/// the page is browsing offline in this session.
async fn read_stored_release_summary(
    cached: Option<&CachedPageReadSession>,
    repository: &RepositoryIdentity,
    cancel: crate::network::cancel::CancellationToken,
) -> Option<SummaryRead> {
    let cached = cached?;
    match cached
        .release_summary(PageReadMode::Offline, repository, cancel)
        .await
    {
        Ok(scoped) => match scoped.value {
            PageValue::Value {
                value, metadata, ..
            } => Some(SummaryRead::Observed(
                value,
                PageOrigin::HistoricalSnapshot,
                Some(metadata),
            )),
            PageValue::Miss(_) => None,
        },
        Err(_) => None,
    }
}

/// Classify one failed summary read.
///
/// A fixed size bound cannot be fixed by repeating the request; a network, timeout,
/// 5xx, rate-limit or cache failure may heal; an authentication, permission, SSO or
/// not-found answer is authoritative and must not be papered over with an older
/// snapshot. The classification reuses the existing transient-GitHub rules instead
/// of inventing a second policy.
fn summary_failure(error: RepositoryExtrasError) -> SummaryRead {
    if crate::github::repository_extras::is_response_limit(&error) {
        return SummaryRead::Permanent(RELEASES_TOO_LARGE.into());
    }
    if is_transient_extras(&error) {
        return SummaryRead::Transient(error.to_string());
    }
    if is_authoritative_refusal(&error) {
        return SummaryRead::Denied(error.to_string());
    }
    // An unreadable or identity-mismatched answer is terminal but not an authorization
    // claim: it is an unknown observation, never a zero, and a retry would repeat it.
    SummaryRead::Permanent(RELEASES_UNREADABLE.into())
}

/// Whether this failure says the account may not read the repository at all.
///
/// Both shapes must be recognized: a transport-level HTTP 401/403/404 arrives wrapped
/// as `Summary(ProfileError::GitHub(..))`, while a `200` answer carrying a GraphQL
/// error is mapped by the decoder to `GitHub(..)`. Missing either one would let an
/// older snapshot stand in for content the account was just refused.
fn is_authoritative_refusal(error: &RepositoryExtrasError) -> bool {
    let github = match error {
        RepositoryExtrasError::GitHub(error) => Some(error),
        RepositoryExtrasError::Summary(ProfileError::GitHub(error)) => Some(error),
        _ => None,
    };
    matches!(
        github,
        Some(
            GitHubError::Unauthorized
                | GitHubError::Forbidden
                | GitHubError::NotFound
                | GitHubError::SsoRequired { .. }
        )
    )
}

/// A stored full release list from an older build. It is still shown, marked as
/// historical, so an existing offline snapshot keeps working; new reads never
/// use the full list.
async fn read_legacy_release_snapshot(
    cached: Option<&CachedPageReadSession>,
    repository: &RepositoryIdentity,
    limits: &RepositoryExtrasLimits,
    cancel: crate::network::cancel::CancellationToken,
) -> Option<crate::ui::repository_overview::ReleasesState> {
    let cached = cached?;
    match cached
        .releases(PageReadMode::Offline, repository, limits, cancel.clone())
        .await
    {
        Ok(scoped) => match scoped.value {
            PageValue::Value {
                value, metadata, ..
            } => {
                // The separate latest snapshot an older build stored next to the list stays
                // readable too, but only as a historical value (never a verified Latest badge).
                let latest = match cached
                    .latest_release(PageReadMode::Offline, repository, limits, cancel)
                    .await
                {
                    Ok(scoped) => match scoped.value {
                        PageValue::Value { value, .. } => Some(value),
                        PageValue::Miss(_) => None,
                    },
                    Err(_) => None,
                };
                Some(releases_state(
                    value,
                    latest,
                    PageOrigin::HistoricalSnapshot,
                    &metadata,
                ))
            }
            PageValue::Miss(_) => None,
        },
        Err(_) => None,
    }
}

fn summary_state(read: SummaryRead) -> crate::ui::repository_overview::ReleasesState {
    match read {
        SummaryRead::Observed(value, origin, metadata) => {
            if origin == PageOrigin::HistoricalSnapshot {
                let sync_label = metadata
                    .as_ref()
                    .map(|metadata| format_sync_age(metadata.verified_at_ms));
                let data = ReleasesData::from_summary(value).with_provenance(
                    true,
                    true,
                    sync_label.clone(),
                );
                SectionState::Historical {
                    value: data,
                    sync_label,
                    reason: None,
                }
            } else {
                SectionState::Ready(ReleasesData::from_summary(value))
            }
        }
        SummaryRead::Permanent(message) => SectionState::Unavailable { message },
        SummaryRead::Denied(message) => SectionState::Denied { message },
        SummaryRead::Transient(message) => SectionState::Error { message },
    }
}

fn is_transient_counts(error: &crate::domain::repository_counts::CountsError) -> bool {
    match error {
        crate::domain::repository_counts::CountsError::Read(ProfileError::GitHub(inner)) => {
            is_transient_github(inner)
        }
        _ => false,
    }
}

async fn read_cached_counts(
    cached: &CachedPageReadSession,
    repository: &RepositoryIdentity,
    offline_only: bool,
    cancel: crate::network::cancel::CancellationToken,
) -> Result<
    (crate::domain::repository_counts::RepositoryCounts, bool),
    crate::domain::repository_counts::CountsError,
> {
    if offline_only {
        return match cached
            .repository_counts(PageReadMode::Offline, repository, cancel)
            .await
        {
            Ok(scoped) => match scoped.value {
                PageValue::Value { value, .. } => Ok((value, true)),
                PageValue::Miss(_) => {
                    Err(crate::domain::repository_counts::CountsError::RepositoryIdentity)
                }
            },
            Err(_) => Err(crate::domain::repository_counts::CountsError::RepositoryIdentity),
        };
    }
    match cached
        .repository_counts(PageReadMode::Online, repository, cancel.clone())
        .await
    {
        Ok(scoped) => match scoped.value {
            PageValue::Value { value, origin, .. } => {
                Ok((value, origin == PageOrigin::HistoricalSnapshot))
            }
            PageValue::Miss(_) => {
                Err(crate::domain::repository_counts::CountsError::RepositoryIdentity)
            }
        },
        Err(PageCacheError::Read(error)) if is_transient_counts(&error) => {
            match cached
                .repository_counts(PageReadMode::Offline, repository, cancel)
                .await
            {
                Ok(scoped) => match scoped.value {
                    PageValue::Value { value, .. } => Ok((value, true)),
                    PageValue::Miss(_) => Err(error),
                },
                Err(_) => Err(error),
            }
        }
        Err(PageCacheError::Read(error)) => Err(error),
        Err(_) => Err(crate::domain::repository_counts::CountsError::RepositoryIdentity),
    }
}

async fn read_online_extra(
    session: &PageReadSession,
    endpoint: Endpoint,
    repository: &RepositoryIdentity,
    limits: &RepositoryExtrasLimits,
    cancel: crate::network::cancel::CancellationToken,
) -> OverviewUpdate {
    match endpoint {
        Endpoint::Releases => OverviewUpdate::Releases(summary_state(
            read_release_summary(session, None, repository, cancel).await,
        )),
        Endpoint::Contributors => OverviewUpdate::Contributors(
            match session.contributors(repository, limits, cancel).await {
                Ok(value) => SectionState::Ready(value.value),
                Err(error) => SectionState::Error {
                    message: error.to_string(),
                },
            },
        ),
        Endpoint::Languages => {
            OverviewUpdate::Languages(match session.languages(repository, limits, cancel).await {
                Ok(value) => SectionState::Ready(value.value),
                Err(error) => SectionState::Error {
                    message: error.to_string(),
                },
            })
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn read_cached_extra(
    cached: &CachedPageReadSession,
    session: &PageReadSession,
    endpoint: Endpoint,
    repository: &RepositoryIdentity,
    limits: &RepositoryExtrasLimits,
    offline_only: bool,
    preliminary: bool,
    cancel: crate::network::cancel::CancellationToken,
) -> OverviewUpdate {
    // A cache-first pass only shows what the snapshot actually holds. A section it cannot answer
    // stays in its loading state instead of claiming the data is unavailable, because the online
    // chain is still going to answer it.
    fn unanswered<T, P>(preliminary: bool) -> SectionState<T, P> {
        if preliminary {
            SectionState::Loading
        } else {
            SectionState::Error {
                message: "This section is not available in the local cache.".into(),
            }
        }
    }
    if offline_only {
        return match endpoint {
            Endpoint::Releases => OverviewUpdate::Releases({
                // The stored summary is the primary offline source. Only when it has
                // never been recorded does a full list snapshot from an older build
                // stand in, still marked historical so its age stays visible.
                let stored =
                    read_stored_release_summary(Some(cached), repository, cancel.clone()).await;
                match stored {
                    Some(read) => summary_state(read),
                    None => {
                        match read_legacy_release_snapshot(Some(cached), repository, limits, cancel)
                            .await
                        {
                            Some(state) => state,
                            None => unanswered(preliminary),
                        }
                    }
                }
            }),
            Endpoint::Contributors => OverviewUpdate::Contributors(
                match cached
                    .contributors(PageReadMode::Offline, repository, limits, cancel)
                    .await
                {
                    Ok(scoped) => match scoped.value {
                        PageValue::Value {
                            value, metadata, ..
                        } => contributors_state(value, PageOrigin::HistoricalSnapshot, &metadata),
                        PageValue::Miss(_) => unanswered(preliminary),
                    },
                    Err(error) => SectionState::Error {
                        message: format!("{error:?}"),
                    },
                },
            ),
            Endpoint::Languages => OverviewUpdate::Languages(
                match cached
                    .languages(PageReadMode::Offline, repository, limits, cancel)
                    .await
                {
                    Ok(scoped) => match scoped.value {
                        PageValue::Value {
                            value, metadata, ..
                        } => languages_state(value, PageOrigin::HistoricalSnapshot, &metadata),
                        PageValue::Miss(_) => unanswered(preliminary),
                    },
                    Err(error) => SectionState::Error {
                        message: format!("{error:?}"),
                    },
                },
            ),
        };
    }
    match endpoint {
        Endpoint::Releases => {
            let state =
                match read_release_summary(session, Some(cached), repository, cancel.clone()).await
                {
                    // A rejected credential, forbidden scope/SSO or a repository the account
                    // cannot see is an authoritative answer: a retained snapshot must not keep
                    // standing in for content that was just refused.
                    SummaryRead::Denied(message) => SectionState::Denied { message },
                    // A summary the request itself could not fit is a permanent unknown, not a
                    // reason to try the larger full list again.
                    SummaryRead::Permanent(message) => SectionState::Unavailable { message },
                    SummaryRead::Transient(message) => {
                        // An older summary, or a full list snapshot from an older build, may still
                        // describe the repository while this attempt failed.
                        match read_stored_release_summary(Some(cached), repository, cancel.clone())
                            .await
                        {
                            Some(read) => match read {
                                SummaryRead::Observed(value, _, metadata) => {
                                    summary_state(SummaryRead::Observed(
                                        value,
                                        PageOrigin::HistoricalSnapshot,
                                        metadata,
                                    ))
                                }
                                _ => SectionState::Error { message },
                            },
                            None => match read_legacy_release_snapshot(
                                Some(cached),
                                repository,
                                limits,
                                cancel,
                            )
                            .await
                            {
                                Some(state) => state,
                                None => SectionState::Error { message },
                            },
                        }
                    }
                    observed => summary_state(observed),
                };
            OverviewUpdate::Releases(state)
        }
        Endpoint::Contributors => {
            let online = cached
                .contributors(PageReadMode::Online, repository, limits, cancel.clone())
                .await;
            let state = match online {
                Ok(scoped) => match scoped.value {
                    PageValue::Value {
                        value,
                        origin,
                        metadata,
                    } => contributors_state(value, origin, &metadata),
                    PageValue::Miss(miss) => SectionState::Error {
                        message: format!("cached contributors unavailable: {miss:?}"),
                    },
                },
                Err(PageCacheError::Read(error)) if is_transient_extras(&error) => match cached
                    .contributors(PageReadMode::Offline, repository, limits, cancel)
                    .await
                {
                    Ok(scoped) => match scoped.value {
                        PageValue::Value {
                            value, metadata, ..
                        } => contributors_state(value, PageOrigin::HistoricalSnapshot, &metadata),
                        PageValue::Miss(_) => SectionState::Error {
                            message: error.to_string(),
                        },
                    },
                    Err(_) => SectionState::Error {
                        message: error.to_string(),
                    },
                },
                Err(PageCacheError::Read(error)) => SectionState::Error {
                    message: error.to_string(),
                },
                Err(PageCacheError::Cache(error)) => SectionState::Error {
                    message: error.to_string(),
                },
                Err(PageCacheError::Context(error)) => SectionState::Error {
                    message: error.to_string(),
                },
            };
            OverviewUpdate::Contributors(state)
        }
        Endpoint::Languages => {
            let online = cached
                .languages(PageReadMode::Online, repository, limits, cancel.clone())
                .await;
            let state = match online {
                Ok(scoped) => match scoped.value {
                    PageValue::Value {
                        value,
                        origin,
                        metadata,
                    } => languages_state(value, origin, &metadata),
                    PageValue::Miss(miss) => SectionState::Error {
                        message: format!("cached languages unavailable: {miss:?}"),
                    },
                },
                Err(PageCacheError::Read(error)) if is_transient_extras(&error) => match cached
                    .languages(PageReadMode::Offline, repository, limits, cancel)
                    .await
                {
                    Ok(scoped) => match scoped.value {
                        PageValue::Value {
                            value, metadata, ..
                        } => languages_state(value, PageOrigin::HistoricalSnapshot, &metadata),
                        PageValue::Miss(_) => SectionState::Error {
                            message: error.to_string(),
                        },
                    },
                    Err(_) => SectionState::Error {
                        message: error.to_string(),
                    },
                },
                Err(PageCacheError::Read(error)) => SectionState::Error {
                    message: error.to_string(),
                },
                Err(PageCacheError::Cache(error)) => SectionState::Error {
                    message: error.to_string(),
                },
                Err(PageCacheError::Context(error)) => SectionState::Error {
                    message: error.to_string(),
                },
            };
            OverviewUpdate::Languages(state)
        }
    }
}

fn releases_state(
    outcome: crate::domain::repository_extras::ReleasesOutcome,
    latest: Option<crate::domain::repository_extras::LatestReleaseOutcome>,
    origin: PageOrigin,
    metadata: &crate::domain::cache::CacheMetadata,
) -> crate::ui::repository_overview::ReleasesState {
    let partial_reasons = match &outcome.completeness {
        ExtrasCompleteness::Partial { reasons } => Some(reasons.clone()),
        ExtrasCompleteness::Complete => match &metadata.completeness {
            CacheCompleteness::Partial { .. } => Some(Vec::new()),
            CacheCompleteness::Complete => None,
        },
    };
    let historical = origin == PageOrigin::HistoricalSnapshot;
    let sync_label = historical.then(|| format_sync_age(metadata.verified_at_ms));
    let latest_historical = latest.is_some() && historical;
    let data = ReleasesData::new(outcome, latest).with_provenance(
        historical,
        latest_historical,
        sync_label.clone(),
    );
    if historical {
        SectionState::Historical {
            value: data,
            sync_label,
            reason: partial_reasons,
        }
    } else {
        SectionState::Ready(data)
    }
}

fn contributors_state(
    outcome: crate::domain::repository_extras::ContributorsOutcome,
    origin: PageOrigin,
    metadata: &crate::domain::cache::CacheMetadata,
) -> crate::ui::repository_overview::ContributorsState {
    let partial_reasons = match &outcome.completeness {
        ExtrasCompleteness::Partial { reasons } => Some(reasons.clone()),
        ExtrasCompleteness::Complete => match &metadata.completeness {
            CacheCompleteness::Partial { .. } => Some(Vec::new()),
            CacheCompleteness::Complete => None,
        },
    };
    if origin == PageOrigin::HistoricalSnapshot {
        SectionState::Historical {
            value: outcome,
            sync_label: Some(format_sync_age(metadata.verified_at_ms)),
            reason: partial_reasons,
        }
    } else {
        SectionState::Ready(outcome)
    }
}

fn languages_state(
    outcome: crate::domain::repository_extras::LanguagesOutcome,
    origin: PageOrigin,
    metadata: &crate::domain::cache::CacheMetadata,
) -> crate::ui::repository_overview::LanguagesState {
    let partial_reason = match &metadata.completeness {
        CacheCompleteness::Partial { reason } => Some(reason.clone()),
        CacheCompleteness::Complete => None,
    };
    if origin == PageOrigin::HistoricalSnapshot {
        SectionState::Historical {
            value: outcome,
            sync_label: Some(format_sync_age(metadata.verified_at_ms)),
            reason: partial_reason,
        }
    } else {
        SectionState::Ready(outcome)
    }
}

impl Drop for Extras {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::repository::tests::{frames, normal};
    use gpui::TestAppContext;

    #[test]
    fn summary_failure_classifies_refusals_limits_and_retryable_failures() {
        // A transport-level HTTP refusal wraps a ProfileError, a server-level GraphQL error is
        // mapped to a direct GitHubError; both are the same authoritative denial.
        for error in [
            RepositoryExtrasError::Summary(ProfileError::GitHub(GitHubError::Forbidden)),
            RepositoryExtrasError::Summary(ProfileError::GitHub(GitHubError::Unauthorized)),
            RepositoryExtrasError::Summary(ProfileError::GitHub(GitHubError::NotFound)),
            RepositoryExtrasError::GitHub(GitHubError::Forbidden),
            RepositoryExtrasError::GitHub(GitHubError::NotFound),
        ] {
            assert!(
                matches!(summary_failure(error.clone()), SummaryRead::Denied(_)),
                "{error:?} is an authoritative refusal"
            );
        }
        // Retryable: network, timeout, 5xx, rate limit.
        for error in [
            RepositoryExtrasError::Summary(ProfileError::GitHub(GitHubError::Network {
                message: "refused".into(),
            })),
            RepositoryExtrasError::GitHub(GitHubError::UnexpectedStatus { status: 503 }),
            RepositoryExtrasError::GitHub(GitHubError::RateLimited {
                retry: crate::domain::error::RetryAfter {
                    kind: crate::domain::error::RateLimitKind::Primary,
                    seconds: None,
                },
            }),
        ] {
            assert!(
                matches!(summary_failure(error.clone()), SummaryRead::Transient(_)),
                "{error:?} may heal on retry"
            );
        }
        // Fixed bound and unreadable answers are permanent unknowns, never zero.
        for error in [
            RepositoryExtrasError::Summary(ProfileError::LimitExceeded {
                resource: "GraphQL JSON bytes",
                limit: 8,
            }),
            RepositoryExtrasError::InvalidResponse {
                message: "release summary repository identity mismatch",
            },
            RepositoryExtrasError::GitHub(GitHubError::UnexpectedStatus { status: 400 }),
        ] {
            assert!(
                matches!(summary_failure(error.clone()), SummaryRead::Permanent(_)),
                "{error:?} must not be retried"
            );
        }
    }
    #[gpui::test]
    fn continuity_branch_switch_settles_a_late_cache_preview_miss(cx: &mut TestAppContext) {
        let (_fixture, page, cx) = normal(cx);
        page.update(cx, |page, cx| {
            let binding = page.extras.binding.clone().unwrap();
            let context = page.context.clone().unwrap();
            // Isolate a cache preview completion from the speed of real endpoint workers.
            if let Some(work) = page.extras.work[0].take() {
                work.source.cancel();
            }
            page.extras.requests[0] += 1;
            let request = page.extras.requests[0];
            page.extras.inbox.lock().unwrap().clear();
            page.extras.work[0] = Some(Work::new());
            let view = page.extras.view.clone().unwrap();
            view.update(cx, |view, cx| {
                view.apply(
                    &binding,
                    OverviewUpdate::Releases(SectionState::Loading),
                    cx,
                );
            });
            page.begin_branch("feature/docs-polish".into(), cx);
            assert!(
                view.read(cx).releases().is_loading(),
                "the cache read still owns Loading until its reply"
            );
            page.extras.inbox.lock().unwrap().push_back(Reply {
                binding,
                context,
                authorization: None,
                endpoint: Endpoint::Releases,
                request,
                failed: false,
                update: OverviewUpdate::Releases(SectionState::Loading),
            });
            page.drain_overview(cx);
            assert!(
                view.read(cx).releases().error().is_some(),
                "a preview MISS after navigation cannot wait for the canceled summary successor"
            );
        });
        frames(cx);
    }

    #[gpui::test]
    fn stale_count_error_does_not_replace_newer_value_or_new_authorization(
        cx: &mut TestAppContext,
    ) {
        let (fixture, page, cx) = normal(cx);
        page.update(cx, |page, cx| {
            let binding = page.extras.binding.clone().unwrap();
            let context = page.context.clone().unwrap();
            let value = crate::domain::repository_counts::RepositoryCounts {
                repository: binding.repository.clone(),
                issues: Ok(3),
                pull_requests: Ok(1),
            };
            let current = page.extras.counts_request;
            page.extras.counts = Some(value.clone());
            page.extras
                .counts_inbox
                .lock()
                .unwrap()
                .push_back(CountsReply {
                    binding,
                    context,
                    authorization: page.extras.displayed_authorization.clone(),
                    request: current - 1,
                    result: Err(crate::domain::repository_counts::CountsError::RepositoryIdentity),
                });
            page.drain_overview(cx);
            assert_eq!(page.extras.counts, Some(value));
        });
        fixture.login_as(8, "new");
        page.update_in(cx, |page, w, cx| page.drain(w, cx));
        assert!(page.read_with(cx, |page, _| page.extras.counts.is_none()));
    }
    #[gpui::test]
    fn stale_endpoint_result_and_error_cannot_overwrite_retry_or_new_binding(
        cx: &mut TestAppContext,
    ) {
        let (_fixture, page, cx) = normal(cx);
        page.update(cx, |page, cx| {
            let binding = page.extras.binding.clone().unwrap();
            let context = page.context.clone().unwrap();
            // Isolate the publication boundary from the real worker's speed:
            // a fresh worker may already finish on Linux before this assertion.
            if let Some(work) = page.extras.work[2].take() {
                work.source.cancel();
            }
            page.extras.requests[2] += 1;
            let request = page.extras.requests[2];
            page.extras.inbox.lock().unwrap().clear();
            page.extras.view.as_ref().unwrap().update(cx, |view, cx| {
                view.apply_languages(&binding, SectionState::Loading, cx);
            });
            page.extras.inbox.lock().unwrap().push_back(Reply {
                binding: binding.clone(),
                context: context.clone(),
                authorization: page.extras.displayed_authorization.clone(),
                endpoint: Endpoint::Languages,
                request: request - 1,
                failed: true,
                update: OverviewUpdate::Languages(SectionState::Error {
                    message: "old error".into(),
                }),
            });
            page.drain_overview(cx);
            assert!(
                page.extras
                    .view
                    .as_ref()
                    .unwrap()
                    .read(cx)
                    .languages()
                    .is_loading()
            );
            page.deactivate(cx);
            page.extras.inbox.lock().unwrap().push_back(Reply {
                binding,
                context,
                authorization: None,
                endpoint: Endpoint::Languages,
                request,
                failed: true,
                update: OverviewUpdate::Languages(SectionState::Error {
                    message: "after deactivate".into(),
                }),
            });
            page.drain_overview(cx);
            assert!(page.extras.view.is_none());
        });
        frames(cx);
    }
}
