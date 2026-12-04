//! The repository Pull requests tab's list model: filter, pages, retry and retained state.
//!
//! This is the PR-specific half of the repository "Pull requests" tab. The page
//! container, tab strip and shared row presentation come from the repository page; this
//! module owns the list's own promises so they can be verified without a window:
//!
//! - `Open`/`Closed` are the only filters. GitHub's `closed` set contains both merged and
//!   closed-without-merge pull requests, so the row state is derived from `state`,
//!   `draft` and `merged_at` instead of from the filter.
//! - A continuation failure keeps every loaded row and the same cursor, so a retry
//!   continues the list instead of restarting it or silently ending it.
//! - A successful empty page is a real empty result. A failed page, a partial (SSO or
//!   rejected pagination) page and a page still loading are not.
//! - Every request carries its account context, repository identity, filter, page and
//!   generation. A reply from another account, repository, filter or generation is
//!   rejected, success and failure alike.
//! - Filter, loaded rows and the remembered position survive leaving the tab for a pull
//!   request and coming back. Only an explicit filter change or an account change clears
//!   them.

#[cfg(test)]
#[path = "repository_pulls_tests.rs"]
mod tests;

use crate::data::page_cache::{
    CachedPageReadSession, CollectionGeneration, PageCacheError, new_collection_generation,
};
use crate::data::repository_pulls::{PullListSession, PullPageRead};
use crate::domain::error::GitHubError;
use crate::domain::repository::{
    Completeness, IncompleteReason, RepositoryError, RepositoryIdentity,
};
use crate::domain::repository_pulls::{
    PullFilter, PullListPage, PullListQuery, PullPageCursor, PullState, PullSummary,
};
use crate::github::repository_pulls::PullListLimits;
use crate::network::cancel::{CancellationToken, CancellationTokenSource};
use crate::storage::cache::CacheError;
use crate::ui::repository::PageError;
use crate::ui::work_item_row;
use crate::ui::work_list_pager::PageHistory;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

type PullVisit = Box<dyn FnOnce() + Send>;

#[derive(Default)]
struct PullVisits {
    queue: Mutex<VecDeque<PullVisit>>,
    writer: Mutex<()>,
}

impl PullVisits {
    fn accept(self: &Arc<Self>, visit: PullVisit) -> PullVisit {
        self.queue
            .lock()
            .expect("pull visits queue")
            .push_back(visit);
        let visits = self.clone();
        Box::new(move || {
            let _writer = visits.writer.lock().expect("pull visits writer");
            loop {
                let visit = visits.queue.lock().expect("pull visits queue").pop_front();
                let Some(visit) = visit else { break };
                visit();
            }
        })
    }
}

/// Whether a request replaces the current list or continues it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PullRequestMode {
    Replace,
    Append,
}

/// Why a pull request list read failed.
///
/// The list deliberately keeps the cache layer's distinction: an unusable local snapshot, a
/// refused authorization and a failed GitHub read are different facts, and only the last one
/// (or a transient cache failure) may leave already displayed rows on screen.
#[derive(Debug)]
pub enum PullListError {
    /// The list read itself failed (network, server, rejected credential, partial).
    Read(RepositoryError),
    /// The persistent page could not be read or written.
    Cache(CacheError),
    /// The read is refused because its captured context is no longer current.
    Context(GitHubError),
}

impl From<RepositoryError> for PullListError {
    fn from(error: RepositoryError) -> Self {
        Self::Read(error)
    }
}

impl PullListError {
    fn from_page_cache(error: PageCacheError<RepositoryError>) -> Self {
        match error {
            PageCacheError::Read(error) => Self::Read(error),
            PageCacheError::Cache(error) => Self::Cache(error),
            PageCacheError::Context(error) => Self::Context(error),
        }
    }

    /// Whether this failure proves the current authorization may no longer read the list, as
    /// opposed to a transient cache/transport/server failure. Mirrors the repository Issues
    /// tab's access-failure set, including a revoked cache partition.
    pub fn access_failure(&self) -> bool {
        match self {
            Self::Read(error) => {
                error.denies_read()
                    || matches!(error, RepositoryError::GitHub(GitHubError::StaleContext))
            }
            Self::Cache(CacheError::AccessDenied) => true,
            Self::Cache(_) => false,
            Self::Context(error) => matches!(
                error,
                GitHubError::Unauthorized
                    | GitHubError::Forbidden
                    | GitHubError::NotFound
                    | GitHubError::SsoRequired { .. }
                    | GitHubError::StaleContext
            ),
        }
    }

    /// The header failure this list may show.
    pub fn page_error(&self) -> PageError {
        match self {
            Self::Read(error) => PageError::from_repository(error),
            Self::Context(error) => {
                PageError::from_repository(&RepositoryError::GitHub(error.clone()))
            }
            Self::Cache(CacheError::AccessDenied | CacheError::Stale) => PageError::new(
                "Pull request access could not be verified.",
                Some(
                    "The cached list is unavailable under the current authorization. Retry while online to verify it; no empty result is inferred."
                        .to_string(),
                ),
                true,
            ),
            Self::Cache(_) => PageError::new(
                "The pull request cache could not be read.",
                Some("Retry to read the list from GitHub; no empty result is inferred.".to_string()),
                true,
            ),
        }
    }
}

/// One issued request. It owns the cancellation source, so dropping the request is not
/// enough to stop it: the host keeps it until `finish` or `cancel`.
#[derive(Clone)]
pub struct PullListRequest {
    mode: PullRequestMode,
    filter: PullFilter,
    cursor: Option<PullPageCursor>,
    page: u32,
    limits: PullListLimits,
    generation: u64,
    /// The first-page generation this page belongs to, when the page is persisted. A
    /// continuation under no generation is read live but never stored.
    collection: Option<CollectionGeneration>,
    session: PullListSession,
    /// The persistent page reader for this read, when the page has a cache partition.
    cached: Option<CachedPageReadSession>,
    cancel: CancellationToken,
    source: CancellationTokenSource,
    visit_queue: Arc<PullVisits>,
}

impl std::fmt::Debug for PullListRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PullListRequest")
            .field("mode", &self.mode)
            .field("filter", &self.filter)
            .field("page", &self.page)
            .field("generation", &self.generation)
            .finish_non_exhaustive()
    }
}

impl PullListRequest {
    #[cfg(test)]
    pub fn mode(&self) -> PullRequestMode {
        self.mode
    }

    #[cfg(test)]
    pub fn filter(&self) -> PullFilter {
        self.filter
    }

    pub(crate) fn cursor(&self) -> Option<&PullPageCursor> {
        self.cursor.as_ref()
    }

    /// The page number this request asks for. A reply for another page is rejected.
    pub fn page(&self) -> u32 {
        self.page
    }

    /// Stop the read at its next await point. The host calls this when the tab, filter,
    /// repository or account changes, and the model calls it when it is dropped.
    pub fn abort(&self) {
        self.source.cancel();
    }

    #[cfg(test)]
    pub fn is_aborted(&self) -> bool {
        self.cancel.is_cancelled()
    }

    /// The first-page generation this request belongs to, if it is persisted.
    #[cfg(test)]
    pub fn collection(&self) -> Option<CollectionGeneration> {
        self.collection
    }

    #[cfg(test)]
    pub async fn execute(&self) -> Result<PullListPage, PullListError> {
        let reply = self.read().await?;
        if reply.persisted
            && let Some(visit) = self.accept_visit()
        {
            let _ = tokio::task::spawn_blocking(visit).await;
        }
        Ok(reply.page)
    }

    pub(crate) async fn read(&self) -> Result<PullPageRead, PullListError> {
        if let Some(cached) = &self.cached {
            return cached
                .repository_pulls_read(
                    self.session.identity(),
                    self.filter,
                    &self.limits,
                    self.cursor.as_ref(),
                    self.collection,
                    self.cancel.clone(),
                )
                .await
                .map_err(PullListError::from_page_cache);
        }
        self.session
            .read(
                self.filter,
                self.cursor.as_ref(),
                &self.limits,
                self.cancel.clone(),
            )
            .await
            .map_err(PullListError::Read)
    }

    pub(crate) fn accept_visit(&self) -> Option<Box<dyn FnOnce() + Send>> {
        let visit = self.cached.as_ref()?.accept_pull_visit(
            self.session.identity(),
            self.filter,
            &self.limits,
            self.collection?,
            self.page,
        )?;
        Some(self.visit_queue.accept(visit))
    }

    /// The stored pages of this list, for a cache-first paint that must not wait for the
    /// network.
    ///
    /// Only a replacement restores. The result is every page the reader actually loaded under
    /// the stored first page's generation, so a pull request first seen on page two is still
    /// there after a restart. A live continuation is never appended to that prefix.
    pub async fn restore(&self) -> Option<(Vec<PullListPage>, Option<CollectionGeneration>)> {
        let cached = self.cached.as_ref()?;
        if self.mode != PullRequestMode::Replace || self.cursor.is_some() {
            return None;
        }
        cached
            .repository_pulls_restore(
                self.session.identity(),
                self.filter,
                &self.limits,
                self.cancel.clone(),
            )
            .await
    }
}

/// The position the list was left at, keyed by GitHub's stable pull request id.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PullScrollAnchor {
    pub pull_id: u64,
    /// Pixels from the top of the list's content.
    pub offset: f32,
}

/// Whether a finished request published its result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PullFinish {
    Applied,
    /// Superseded, stale for the current account, or not this model's reply.
    Rejected,
}

/// Display fields one row hands to the shared work-item row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PullRow {
    pub number: u64,
    pub title: String,
    pub state: PullState,
    pub head: String,
    pub base: String,
    /// Relative update time at render time; an unavailable timestamp stays honest.
    pub updated: String,
    /// Exact timestamp for the tooltip and accessible name.
    pub updated_tooltip: String,
}

impl PullSummary {
    /// Map the loaded fields to the shared row's display strings.
    pub fn row(&self, now: SystemTime) -> PullRow {
        let title = if self.title.trim().is_empty() {
            "Untitled pull request".to_string()
        } else {
            self.title.clone()
        };
        let merged = self
            .merged_at
            .as_deref()
            .filter(|_| self.state == PullState::Merged);
        let (updated, updated_tooltip) = work_item_row::time(&self.updated_at, merged, now);
        PullRow {
            number: self.number,
            title,
            state: self.state,
            head: self.head.as_str().to_string(),
            base: self.base.as_str().to_string(),
            updated,
            updated_tooltip,
        }
    }
}

/// Compare duplicate row freshness using the server's timestamps.
fn pull_update_order(incoming: &PullSummary, displayed: &PullSummary) -> Option<Ordering> {
    let incoming = chrono::DateTime::parse_from_rfc3339(&incoming.updated_at).ok()?;
    let displayed = chrono::DateTime::parse_from_rfc3339(&displayed.updated_at).ok()?;
    Some(incoming.cmp(&displayed))
}

fn merge_reasons(reasons: &mut Vec<IncompleteReason>, page: Completeness) {
    let Completeness::Partial { reasons: page } = page else {
        return;
    };
    for reason in page {
        if !reasons.contains(&reason) {
            reasons.push(reason);
        }
    }
}

impl Drop for PullListModel {
    /// A closed page or replaced model must not leave its read occupying a shared request
    /// slot until the HTTP timeout. Dropping the source alone does not cancel, so abort here.
    fn drop(&mut self) {
        self.cancel();
    }
}

/// Latest definitive bound or withdrawal. A Next link can disprove the end on its own.
#[derive(Default)]
struct PullRange {
    bound_order: u64,
    end: Option<u32>,
    last: Option<PullPageCursor>,
}

struct PullContinuation {
    order: u64,
    /// An observed end has an entry with no cursor. An unknown Next has no entry.
    next: Option<PullPageCursor>,
}

/// The filter, loaded rows, cursors, errors and retained view state of one repository
/// Pull requests tab.
pub struct PullListModel {
    session: PullListSession,
    /// The persistent first-page reader shared by this model's requests, when the page has a
    /// cache partition. It carries the same account/repository context as `session`.
    cached: Option<CachedPageReadSession>,
    filter: PullFilter,
    rows: Vec<PullSummary>,
    pub(crate) history: PageHistory,
    next: Option<PullPageCursor>,
    range: PullRange,
    continuations: HashMap<usize, PullContinuation>,
    failed_cursor: Option<PullPageCursor>,
    completeness: Option<Completeness>,
    error: Option<PullListError>,
    failed_mode: Option<PullRequestMode>,
    busy: Option<PullRequestMode>,
    loaded: bool,
    /// The rows currently drawn came from a stored first page and no network result has
    /// replaced them yet. The prefix is bounded: its continuation is not stored.
    historical: bool,
    /// The stored first page has a real continuation that is not available offline. It is
    /// visible as a partial list, never as a complete one.
    cached_more: bool,
    /// The first-page generation of the rows on screen. A continuation must belong to it, and
    /// only a fresh first page starts a new one.
    collection: Option<CollectionGeneration>,
    /// The generation whose replacement may still publish its cache-first paint.
    transient_cursors: HashMap<usize, PullPageCursor>,
    restore_generation: Option<u64>,
    cache_restore_blocked: HashSet<PullFilter>,
    visit_queue: Arc<PullVisits>,
    generation: u64,
    flight: Option<PullListRequest>,
    scroll: Option<PullScrollAnchor>,
    limits: PullListLimits,
}

impl PullListModel {
    pub fn new(session: PullListSession, filter: PullFilter) -> Self {
        Self {
            session,
            cached: None,
            filter,
            rows: Vec::new(),
            history: PageHistory::default(),
            next: None,
            range: PullRange::default(),
            continuations: HashMap::new(),
            failed_cursor: None,
            completeness: None,
            error: None,
            failed_mode: None,
            busy: None,
            loaded: false,
            historical: false,
            cached_more: false,
            collection: None,
            transient_cursors: Default::default(),
            restore_generation: None,
            cache_restore_blocked: HashSet::new(),
            visit_queue: Default::default(),
            generation: 0,
            flight: None,
            scroll: None,
            limits: PullListLimits::default(),
        }
    }

    /// Attach the persistent page reader. It must belong to the same account context and
    /// repository as the plain session; otherwise it is ignored.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn with_cache(mut self, cached: Option<CachedPageReadSession>) -> Self {
        self.set_cache(cached);
        self
    }

    pub fn set_cache(&mut self, cached: Option<CachedPageReadSession>) {
        self.cached =
            cached.filter(|cached| cached.context() == self.session.context() && cached.verify());
    }

    pub fn with_limits(mut self, limits: PullListLimits) -> Self {
        self.limits = limits;
        self
    }

    pub fn filter(&self) -> PullFilter {
        self.filter
    }

    pub fn query(&self) -> PullListQuery {
        self.session.query(self.filter)
    }

    /// The repository identity this model reads. A page host binds one model to one
    /// repository, so two repositories can never share rows or cursors.
    pub fn identity(&self) -> &RepositoryIdentity {
        self.session.identity()
    }

    pub fn rows(&self) -> &[PullSummary] {
        &self.rows
    }

    pub fn next(&self) -> Option<&PullPageCursor> {
        self.next.as_ref()
    }

    pub(crate) fn last(&self) -> Option<&PullPageCursor> {
        self.range.last.as_ref()
    }

    pub(crate) fn verified_end(&self) -> Option<usize> {
        self.range.end.map(|page| page as usize)
    }

    fn next_for_page(&self, page: usize) -> Option<PullPageCursor> {
        let continuation = self.continuations.get(&page);
        if let Some(end) = self.verified_end() {
            if page >= end {
                return None;
            }
            if continuation.is_none_or(|link| link.order < self.range.bound_order)
                && let Some(last) = self.last()
            {
                return Some(last.for_page(page as u32 + 1));
            }
        }
        continuation.and_then(|link| link.next.clone())
    }

    pub(crate) fn select_known(&mut self, target: usize) -> bool {
        if !self.history.select(target) {
            return false;
        }
        self.expire_transient();
        self.next = self.next_for_page(target);
        true
    }

    pub(crate) fn expire_transient(&mut self) {
        self.history.expire_transient(&mut self.rows);
    }

    fn clear_pages(&mut self) {
        self.history = PageHistory::default();
        self.next = None;
        self.range = PullRange::default();
        self.continuations.clear();
        self.transient_cursors.clear();
        self.failed_cursor = None;
    }

    pub fn error(&self) -> Option<&PullListError> {
        self.error.as_ref()
    }

    pub fn failed_mode(&self) -> Option<PullRequestMode> {
        self.failed_mode
    }

    pub fn busy(&self) -> Option<PullRequestMode> {
        self.busy
    }

    pub(crate) fn can_restore_cache(&self) -> bool {
        self.cached.is_some() && !self.loaded && !self.cache_restore_blocked.contains(&self.filter)
    }

    pub fn loaded(&self) -> bool {
        self.loaded
    }

    /// Whether the rows on screen are a stored snapshot rather than a verified network
    /// observation. Its continuation is not available and its emptiness is only historical.
    pub fn is_historical(&self) -> bool {
        self.historical
    }

    /// The first-page generation the displayed rows belong to, if they are persisted.
    #[cfg(test)]
    pub fn collection(&self) -> Option<CollectionGeneration> {
        self.collection
    }

    /// A stored first page that confirmed no rows. This is not evidence that the repository
    /// has no pull requests now.
    pub fn is_cached_empty(&self) -> bool {
        self.historical && self.loaded && self.rows.is_empty()
    }

    #[cfg(test)]
    pub fn scroll(&self) -> Option<PullScrollAnchor> {
        self.scroll
    }

    /// A confirmed empty list: the page succeeded completely, has no rows and no pending
    /// failure. An SSO-partial empty page, a cached historical page and a page still loading
    /// are not evidence that the repository has none.
    pub fn is_empty_result(&self) -> bool {
        self.loaded
            && !self.historical
            && self.history.current() == 1
            && self.rows.is_empty()
            && self.next.is_none()
            && self.error.is_none()
            && self.busy.is_none()
            && self.completeness.as_ref() == Some(&Completeness::Complete)
    }

    /// Some rows or the completeness marker may be missing because the server reported
    /// partial results, a rejected continuation link, or because only a bounded cached first
    /// page is available.
    pub fn is_partial(&self) -> bool {
        self.cached_more || matches!(self.completeness, Some(Completeness::Partial { .. }))
    }

    pub fn context(&self) -> &crate::data::RepositoryReadContext {
        self.session.context()
    }

    pub fn verify(&self) -> bool {
        self.session.verify()
    }

    /// Keep the position the list will restore when the tab is shown again.
    pub fn remember_scroll(&mut self, anchor: PullScrollAnchor) {
        self.scroll = Some(anchor);
    }

    /// Switch filter. The same filter is not a reload; a different one starts a fresh
    /// replacement and drops the position because the rows no longer match.
    pub fn select_filter(&mut self, filter: PullFilter) -> Option<PullListRequest> {
        if filter == self.filter {
            return None;
        }
        self.cancel();
        self.filter = filter;
        self.rows.clear();
        self.clear_pages();
        self.completeness = None;
        self.error = None;
        self.failed_mode = None;
        self.loaded = false;
        self.historical = false;
        self.cached_more = false;
        self.collection = None;
        self.scroll = None;
        self.begin(PullRequestMode::Replace)
    }

    /// Issue a replacement or continuation.
    ///
    /// A replacement may supersede an in-flight append; a second request of the same mode is
    /// ignored. An append requires a next cursor and no request in flight, and it is only
    /// available for a list that was verified online: appending a live page to a bounded stored
    /// prefix would join two different first-page generations.
    pub fn begin(&mut self, mode: PullRequestMode) -> Option<PullListRequest> {
        let cursor = match mode {
            PullRequestMode::Replace => None,
            PullRequestMode::Append => {
                Some(self.failed_cursor.clone().or_else(|| self.next.clone())?)
            }
        };
        self.begin_read(mode, cursor)
    }

    pub(crate) fn begin_page(&mut self, target: usize) -> Option<PullListRequest> {
        if target == 1 && self.history.is_expired(target) {
            return self.begin(PullRequestMode::Replace);
        }
        let cursor = self.page_cursor(target)?;
        self.begin_cursor(cursor)
    }

    pub(crate) fn begin_cursor(&mut self, cursor: PullPageCursor) -> Option<PullListRequest> {
        self.begin_read(PullRequestMode::Append, Some(cursor))
    }

    pub(crate) fn page_cursor(&self, target: usize) -> Option<PullPageCursor> {
        if self.history.contains(target) || !self.history.allows(target) {
            return None;
        }
        if let Some(cursor) = self.transient_cursors.get(&target) {
            return Some(cursor.clone());
        }
        let number = u32::try_from(target).ok()?;
        self.next
            .as_ref()
            .filter(|cursor| cursor.page() == number)
            .cloned()
            .or_else(|| {
                self.last()
                    .filter(|last| (2..=last.page()).contains(&number))
                    .map(|last| last.for_page(number))
            })
    }

    pub(crate) fn prefetch(&self, cursor: PullPageCursor) -> PullListRequest {
        self.read_request(PullRequestMode::Append, Some(cursor))
    }

    fn begin_read(
        &mut self,
        mode: PullRequestMode,
        cursor: Option<PullPageCursor>,
    ) -> Option<PullListRequest> {
        if !self.verify()
            || self.busy == Some(mode)
            || (mode == PullRequestMode::Append && (self.busy.is_some() || self.historical))
        {
            return None;
        }
        self.cancel();
        let request = self.read_request(mode, cursor);
        // Only a replacement of an empty list can still paint a stored first page.
        self.restore_generation = (mode == PullRequestMode::Replace && self.can_restore_cache())
            .then_some(self.generation);
        self.busy = Some(mode);
        self.error = None;
        self.failed_mode = None;
        self.failed_cursor = None;
        self.flight = Some(request.clone());
        Some(request)
    }

    fn read_request(
        &self,
        mode: PullRequestMode,
        cursor: Option<PullPageCursor>,
    ) -> PullListRequest {
        let (cancel, source) = CancellationToken::new();
        let page = cursor.as_ref().map_or(1, PullPageCursor::page);
        // A replacement starts a fresh first-page generation; an append keeps the generation
        // the displayed rows were read under, so two list versions cannot be joined.
        let collection = if self.cached.is_some() {
            match mode {
                PullRequestMode::Replace => Some(new_collection_generation()),
                PullRequestMode::Append => self.collection,
            }
        } else {
            None
        };
        PullListRequest {
            mode,
            filter: self.filter,
            cursor,
            page,
            limits: self.limits.clone(),
            generation: self.generation,
            collection,
            session: self.session.clone(),
            cached: self.cached.clone(),
            cancel,
            source,
            visit_queue: self.visit_queue.clone(),
        }
    }

    /// Retry the mode that failed: a failed continuation retries its own cursor, a failed
    /// replacement retries the replacement.
    pub fn retry(&mut self) -> Option<PullListRequest> {
        let mode = self.failed_mode?;
        self.begin(mode)
    }

    pub fn cancel(&mut self) {
        if let Some(request) = self.flight.take() {
            request.abort();
        }
        self.restore_generation = None;
        self.generation = self
            .generation
            .checked_add(1)
            .expect("request generation overflow");
        self.busy = None;
    }

    /// Publish stored pages while their replacement is still in flight.
    ///
    /// `pages` are the first page and every continuation that was actually loaded under its
    /// generation, so a pull request first seen on page two survives a restart. The prefix
    /// keeps that generation's next cursor, and the rows stop at the first page that was not
    /// stored. A network result published before this arrives owns the list, and a late replay
    /// after a rejected credential is refused, so a stored snapshot can neither overwrite
    /// fresher rows nor resurrect rows the server just refused.
    pub fn apply_cached(
        &mut self,
        request: &PullListRequest,
        pages: Vec<PullListPage>,
        collection: Option<CollectionGeneration>,
    ) -> bool {
        let Some(first) = pages.first() else {
            return false;
        };
        if request.mode != PullRequestMode::Replace
            || request.cursor.is_some()
            || request.filter != self.filter
            || first.page != 1
            || first.query != self.query()
            || self.restore_generation != Some(request.generation)
            || self.loaded
            || !self.verify()
            || !request.session.verify()
            || request.session.context() != self.session.context()
        {
            return false;
        }
        let mut page_numbers = std::collections::HashSet::new();
        for page in &pages {
            if page.page == 0 || !page_numbers.insert(page.page) || page.query != self.query() {
                return false;
            }
        }
        // A stored prefix is only as complete as the pages behind it. A partial page stops
        // the prefix there, so its own continuation marker is not offered as readable.
        //
        // Duplicate ids keep their first position. Indexed visits can replay in a different
        // order than the requests completed, so a known older row cannot replace a newer one.
        let mut rows: Vec<PullSummary> = Vec::new();
        let mut index: HashMap<u64, usize> = HashMap::new();
        let mut reasons = Vec::new();
        let mut partial = false;
        let mut continuations = HashMap::new();
        let mut history = PageHistory::default();
        for page in pages {
            let page_partial = match page.completeness {
                Completeness::Partial { reasons: page } => page,
                Completeness::Complete => Vec::new(),
            };
            for reason in page_partial {
                partial = true;
                if !reasons.contains(&reason) {
                    reasons.push(reason);
                }
            }
            for pull in page.pulls {
                if let Some(&existing) = index.get(&pull.id) {
                    let displayed = &rows[existing];
                    let order = pull_update_order(&pull, displayed);
                    if order != Some(Ordering::Less)
                        && (order != Some(Ordering::Equal)
                            || pull.metadata.comments.is_some()
                            || displayed.metadata.comments.is_none())
                    {
                        rows[existing] = pull;
                    }
                } else {
                    index.insert(pull.id, rows.len());
                    rows.push(pull);
                }
            }
            history.insert(page.page as usize, rows.len());
            if !partial && let Some(next) = page.next {
                continuations.insert(
                    page.page as usize,
                    PullContinuation {
                        order: 0,
                        next: Some(next),
                    },
                );
            }
        }
        self.cached_more = continuations
            .values()
            .filter_map(|link| link.next.as_ref())
            .any(|cursor| !history.contains(cursor.page() as usize));
        self.rows = rows;
        self.continuations = continuations;
        history.select(1);
        self.history = history;
        self.range = PullRange::default();
        self.next = self.next_for_page(1);
        self.completeness = Some(if partial {
            Completeness::Partial { reasons }
        } else {
            Completeness::Complete
        });
        self.loaded = true;
        self.historical = true;
        self.restore_generation = None;
        self.collection = collection;
        self.scroll = None;
        true
    }

    pub(crate) fn accepts_delivery(&self, request: &PullListRequest, speculative: bool) -> bool {
        self.verify()
            && request.session.verify()
            && !request.cancel.is_cancelled()
            && request.session.context() == self.session.context()
            && request.session.identity() == self.session.identity()
            && request.filter == self.filter
            && if speculative {
                request.mode == PullRequestMode::Append && request.collection == self.collection
            } else {
                request.generation == self.generation
                    && (request.mode == PullRequestMode::Replace
                        || request.collection == self.collection)
            }
    }

    pub(crate) fn can_reopen_page(&self, page: usize) -> bool {
        self.history.is_expired(page)
            && self.error.as_ref().is_none_or(|error| {
                self.failed_mode == Some(PullRequestMode::Append)
                    && !error.access_failure()
                    && self
                        .failed_cursor
                        .as_ref()
                        .is_some_and(|cursor| cursor.page() as usize != page)
            })
    }

    pub(crate) fn deny_access(&mut self, error: PullListError) {
        self.cancel();
        self.cache_restore_blocked.insert(self.filter);
        self.rows.clear();
        self.clear_pages();
        self.completeness = None;
        self.loaded = false;
        self.historical = false;
        self.cached_more = false;
        self.collection = None;
        self.scroll = None;
        self.error = Some(error);
        self.failed_mode = Some(PullRequestMode::Replace);
    }

    fn record_pagination(&mut self, page: &PullListPage, order: u64) {
        let complete = page.completeness == Completeness::Complete;
        let complete_range =
            complete && !matches!(self.completeness, Some(Completeness::Partial { .. }));
        let end = if complete_range {
            page.last.as_ref().map(PullPageCursor::page).or_else(|| {
                (page.next.is_none() && (page.page == 1 || !page.pulls.is_empty()))
                    .then_some(page.page)
            })
        } else {
            None
        };
        let extends_past_end = self
            .range
            .end
            .zip(page.next.as_ref())
            .is_some_and(|(end, next)| next.page() > end);
        let revises_bound = end.is_some() || !complete_range || page.next.is_none();
        // A newer page-specific link can disprove an older global end, even when it
        // provides no Last of its own.
        let contradicted = end.is_some_and(|end| {
            self.continuations.values().any(|link| {
                link.order > order && link.next.as_ref().is_some_and(|next| next.page() > end)
            })
        });
        if order >= self.range.bound_order && !contradicted {
            if revises_bound {
                let last = end.and_then(|end| {
                    page.last
                        .clone()
                        .or_else(|| self.last().map(|last| last.for_page(end)))
                });
                self.range = PullRange {
                    bound_order: order,
                    end,
                    last,
                };
            } else if extends_past_end {
                self.range.end = None;
                self.range.last = None;
            }
            self.history.set_page_limit(self.verified_end());
        }
        let number = page.page as usize;
        if (complete || page.next.is_some())
            && self
                .continuations
                .get(&number)
                .is_none_or(|link| order >= link.order)
        {
            self.continuations.insert(
                number,
                PullContinuation {
                    order,
                    next: page.next.clone(),
                },
            );
        }
    }

    /// Publish one finished request.
    ///
    /// Success and failure are both checked against the issuing generation and the live
    /// account context before touching rows, exactly like a page host does for its own
    /// services. A rejected append leaves the previous pages and cursor intact.
    #[cfg(test)]
    pub fn finish(
        &mut self,
        request: &PullListRequest,
        result: Result<PullListPage, PullListError>,
    ) -> PullFinish {
        self.finish_read(request, result, request.generation, false, true)
    }

    #[cfg(test)]
    pub(crate) fn finish_prefetched(
        &mut self,
        request: &PullListRequest,
        result: Result<PullListPage, PullListError>,
    ) -> PullFinish {
        self.finish_read(request, result, request.generation, true, true)
    }

    pub(crate) fn finish_read(
        &mut self,
        request: &PullListRequest,
        result: Result<PullListPage, PullListError>,
        read_order: u64,
        prefetched: bool,
        reusable: bool,
    ) -> PullFinish {
        let current = self
            .flight
            .as_ref()
            .is_some_and(|flight| flight.generation == request.generation);
        if !current {
            return PullFinish::Rejected;
        }
        if !self.accepts_delivery(request, false) {
            self.flight = None;
            self.busy = None;
            return PullFinish::Rejected;
        }
        self.flight = None;
        self.busy = None;
        let page = match result {
            Ok(page) => page,
            Err(error) if error.access_failure() => {
                self.deny_access(error);
                return PullFinish::Applied;
            }
            Err(error) => {
                self.failed_cursor = request.cursor.clone();
                self.error = Some(error);
                self.failed_mode = Some(request.mode);
                return PullFinish::Applied;
            }
        };
        if page.query != self.query() || page.page != request.page {
            return PullFinish::Rejected;
        }
        self.expire_transient();
        if request.mode == PullRequestMode::Replace {
            self.cache_restore_blocked.remove(&self.filter);
            self.clear_pages();
            self.completeness = None;
        }
        self.record_pagination(&page, read_order);
        match request.mode {
            PullRequestMode::Replace => self.rows = page.pulls,
            PullRequestMode::Append if !reusable => self.rows.extend(page.pulls),
            PullRequestMode::Append => {
                // New pull requests shift the server-side pages while the user reads, so a row
                // may arrive again. Keep one row per id, in the position where it first
                // appeared, and let the newer page refresh its state (for example open →
                // merged while paging).
                let mut index: HashMap<u64, usize> = self
                    .rows
                    .iter()
                    .enumerate()
                    .map(|(index, pull)| (pull.id, index))
                    .collect();
                for pull in page.pulls {
                    if let Some(&index) = index.get(&pull.id) {
                        // A warmed response may predate a subsequent visible read. Only
                        // let it replace a duplicate if the server reports a newer update.
                        if !prefetched
                            || pull_update_order(&pull, &self.rows[index])
                                == Some(Ordering::Greater)
                        {
                            self.rows[index] = pull;
                        }
                    } else {
                        index.insert(pull.id, self.rows.len());
                        self.rows.push(pull);
                    }
                }
            }
        }
        let number = page.page as usize;
        if reusable {
            self.transient_cursors.remove(&number);
            self.history.insert(number, self.rows.len());
        } else {
            if let Some(cursor) = &request.cursor {
                self.transient_cursors.insert(number, cursor.clone());
            }
            self.history.insert_transient(number, self.rows.len());
        }
        self.next = self.next_for_page(number);
        self.cached_more = false;
        self.historical = false;
        self.restore_generation = None;
        // A verified first page owns the collection its continuations are stored under. An
        // append must persist under exactly this generation, not whatever the model held
        // before; a continuation from the previous first page is never joined to it.
        self.collection = request.collection;
        // A continuation adds rows to the list already on screen. If an earlier page was
        // partial, those rows are not re-fetched, so its warning must survive a later complete
        // page. Replace, by contrast, has just re-read the whole list and resets it.
        let previous = self.completeness.take();
        self.completeness = Some(match (request.mode, previous, page.completeness) {
            (PullRequestMode::Append, Some(Completeness::Partial { mut reasons }), later) => {
                merge_reasons(&mut reasons, later);
                Completeness::Partial { reasons }
            }
            (_, _, current) => current,
        });
        self.error = None;
        self.failed_mode = None;
        self.loaded = true;
        PullFinish::Applied
    }
}
