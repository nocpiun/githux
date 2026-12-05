//! Repository-scoped Issues state and delivery through the repository page receiver.
#[cfg(test)]
mod tests;
mod view;

use std::{
    collections::{BTreeMap, HashSet},
    sync::mpsc::{self, Receiver, TryRecvError},
};

use gpui::{Context, FocusHandle, UniformListScrollHandle, Window};

use super::{PageAction, RepositoryPage, RepositoryTab};
use crate::data::RepositoryReadContext;
use crate::data::page_cache::{
    CachedPageReadSession, CollectionGeneration, PageCacheError, new_collection_generation,
};
use crate::domain::{
    error::GitHubError,
    repository::{RepositoryError, RepositoryIdentity},
};
use crate::github::repository_issues::{
    IssueCursor, IssueFilter, IssueFilterCounts, IssuePage, IssuePosition, IssueRow,
};
use crate::network::{
    cancel::{CancellationToken, CancellationTokenSource},
    page_prefetch::{PagePrefetch, queued_denial},
};
use crate::storage::cache::{CacheAuthorization, CacheError};
use crate::ui::scroll;
use crate::ui::work_list_pager::PageHistory;

type ReadResult = Result<Option<IssuePage>, PageCacheError<RepositoryError>>;
type RestoredPages = (Vec<IssuePage>, Option<CollectionGeneration>);

struct IssueRequest {
    authorization: Option<CacheAuthorization>,
    cancel: CancellationTokenSource,
    /// The Shell refresh pass this read belongs to, when the toolbar started it.
    from_toolbar: bool,
    page: usize,
    backward: bool,
    cursor: Option<IssueCursor>,
    target: usize,
    expected_count: Option<u64>,
    collection: CollectionGeneration,
    cache: Option<Receiver<Option<RestoredPages>>>,
    network: Receiver<ReadResult>,
    delivered: Option<ReadResult>,
}

impl IssueRequest {
    fn try_result(&mut self) -> Result<ReadResult, TryRecvError> {
        self.delivered
            .take()
            .map_or_else(|| self.network.try_recv(), Ok)
    }
}

impl Drop for IssueRequest {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

struct PrefetchedIssuePage {
    cursor: IssueCursor,
    collection: CollectionGeneration,
    page: Option<IssuePage>,
}

pub(super) struct Issues {
    repository: Option<RepositoryIdentity>,
    online_context: Option<RepositoryReadContext>,
    filter: IssueFilter,
    rows: Vec<IssueRow>,
    seen: HashSet<u64>,
    history: PageHistory,
    offsets: BTreeMap<usize, gpui::Pixels>,
    pending_offset: Option<gpui::Pixels>,
    collection: Option<CollectionGeneration>,
    partial: bool,
    total_count: Option<u64>,
    counts: IssueFilterCounts,
    selected: Option<usize>,
    positions: BTreeMap<usize, IssueCursor>,
    alternate_positions: BTreeMap<usize, IssueCursor>,
    tail: Option<IssueCursor>,
    cursors: HashSet<IssuePosition>,
    loaded: bool,
    historical: bool,
    cache_restore_blocked: HashSet<IssueFilter>,
    failure: Option<(usize, String)>,
    request: Option<IssueRequest>,
    warming: Option<IssueRequest>,
    prefetch: PagePrefetch<PrefetchedIssuePage>,
    authorization: Option<CacheAuthorization>,
    focus: FocusHandle,
    list_scroll: UniformListScrollHandle,
    motion: scroll::Motion<gpui::ScrollHandle>,
    bars: scroll::Bars,
}

impl Issues {
    pub(super) fn new(focus: FocusHandle) -> Self {
        let list_scroll = UniformListScrollHandle::new();
        let motion = scroll::Motion::new(list_scroll.0.borrow().base_handle.clone());
        Self {
            repository: None,
            online_context: None,
            filter: IssueFilter::Open,
            rows: Vec::new(),
            seen: HashSet::new(),
            history: PageHistory::default(),
            offsets: BTreeMap::new(),
            pending_offset: None,
            collection: None,
            partial: false,
            total_count: None,
            counts: IssueFilterCounts::default(),
            selected: None,
            positions: BTreeMap::new(),
            alternate_positions: BTreeMap::new(),
            tail: None,
            cursors: HashSet::new(),
            loaded: false,
            historical: false,
            cache_restore_blocked: HashSet::new(),
            failure: None,
            request: None,
            warming: None,
            prefetch: PagePrefetch::default(),
            authorization: None,
            focus,
            list_scroll,
            motion,
            bars: scroll::Bars::new(),
        }
    }

    pub(super) fn busy(&self) -> bool {
        self.request.is_some()
    }

    /// Whether the in-flight read is the one the Shell toolbar started.
    pub(super) fn started_by_toolbar(&self) -> bool {
        self.request
            .as_ref()
            .is_some_and(|request| request.from_toolbar)
    }

    pub(super) fn seeking(&self) -> bool {
        self.request
            .as_ref()
            .is_some_and(|request| request.target > 1)
    }

    pub(super) fn cancel_scroll(&mut self) {
        self.bars.cancel(&self.motion);
    }

    pub(super) fn cancel_seek(&mut self) {
        self.cancel_prefetch();
        if self.seeking() {
            self.request = None;
        }
    }

    fn cancel_prefetch(&mut self) {
        self.warming = None;
        self.prefetch.stop();
    }

    pub(super) fn clear(&mut self) {
        self.cancel_scroll();
        *self = Self::new(self.focus.clone());
    }

    pub(super) fn current(&self) -> bool {
        RepositoryPage::authorization_current(&self.authorization)
    }

    fn can_seek(&self) -> bool {
        !self.historical || self.collection.is_some()
    }

    fn next_page(&self) -> bool {
        self.can_seek() && self.positions.contains_key(&(self.history.current() + 1))
    }

    fn last_page(&self) -> Option<usize> {
        self.tail
            .as_ref()
            .filter(|_| self.can_seek() && !self.partial)
            .map(IssueCursor::page)
    }

    fn prefetch_cursor(
        positions: &BTreeMap<usize, IssueCursor>,
        pages: &PagePrefetch<PrefetchedIssuePage>,
        tail: Option<&IssueCursor>,
        target: usize,
    ) -> Option<IssueCursor> {
        positions
            .get(&target)
            .or_else(|| tail.filter(|tail| tail.page() == target))
            .cloned()
            .or_else(|| {
                Self::ready_neighbor(positions, pages, target - 1)
                    .and_then(|page| page.next.clone())
            })
            .or_else(|| {
                Self::ready_neighbor(positions, pages, target.checked_add(1)?)
                    .and_then(|page| page.previous.clone())
            })
    }

    fn ready_neighbor<'a>(
        positions: &BTreeMap<usize, IssueCursor>,
        pages: &'a PagePrefetch<PrefetchedIssuePage>,
        number: usize,
    ) -> Option<&'a IssuePage> {
        let reply = pages.get(number)?;
        if positions
            .get(&number)
            .is_some_and(|cursor| cursor != &reply.cursor)
        {
            return None;
        }
        reply.page.as_ref()
    }

    fn position_for(&self, target: usize) -> Option<IssueCursor> {
        if target < 2 || !self.can_seek() || self.history.contains(target) {
            return None;
        }
        let last = self.last_page();
        let tail = self.tail.as_ref().filter(|_| last.is_some());
        if let Some(position) = Self::prefetch_cursor(&self.positions, &self.prefetch, tail, target)
        {
            return Some(position);
        }
        if let Some(ready) = self
            .prefetch
            .get(target)
            .filter(|ready| Some(ready.collection) == self.collection)
        {
            return Some(ready.cursor.clone());
        }
        let can_traverse = !self.historical && last.is_some_and(|last| target <= last);
        // Use an opaque position whose direction actually reaches the destination.
        // Without a confirmed online range, keep the existing one-hop fallback.
        self.positions
            .values()
            .chain(tail)
            .chain(
                self.prefetch
                    .values()
                    .filter_map(|reply| {
                        Self::ready_neighbor(&self.positions, &self.prefetch, reply.cursor.page())
                    })
                    .flat_map(|page| page.next.iter().chain(&page.previous)),
            )
            .filter(|cursor| {
                let number = cursor.page();
                (can_traverse || number.abs_diff(target) <= 1)
                    && if cursor.is_backward() {
                        number >= target
                    } else {
                        number <= target
                    }
            })
            .min_by_key(|cursor| cursor.page().abs_diff(target))
            .cloned()
    }

    fn remember_seek_step(&mut self, request: &IssueRequest, page: IssuePage) -> bool {
        let next = if request.backward {
            &page.previous
        } else {
            &page.next
        };
        let Some(next) = next.clone().filter(|_| !page.partial) else {
            return false;
        };
        if !self.cursors.insert(next.position().clone())
            && self
                .positions
                .get(&next.page())
                .is_none_or(|known| known.position() != next.position())
        {
            return false;
        }
        self.positions.insert(next.page(), next);
        if !self.historical && page.reusable {
            self.remember_prefetch(request, Some(page));
        }
        true
    }

    fn remember_prefetch(&mut self, request: &IssueRequest, page: Option<IssuePage>) {
        if let Some(cursor) = request.cursor.clone() {
            self.prefetch.insert(
                request.page,
                PrefetchedIssuePage {
                    cursor,
                    collection: request.collection,
                    page,
                },
            );
        }
    }

    fn count_changed(&mut self) {
        self.tail = None;
        self.positions.clear();
        self.alternate_positions.clear();
        self.cursors.clear();
        self.prefetch = PagePrefetch::default();
        self.failure = Some((
            1,
            "The issue list changed. Refresh to see the available pages.".into(),
        ));
    }

    fn expire_transient(&mut self) {
        self.history.expire_transient(&mut self.rows);
    }

    fn apply(
        &mut self,
        page: IssuePage,
        number: usize,
        cursor: Option<IssueCursor>,
        historical: bool,
        authorization: Option<CacheAuthorization>,
    ) {
        if number == 1 {
            if !historical {
                self.cache_restore_blocked.remove(&self.filter);
            }
            self.rows.clear();
            self.seen.clear();
            self.history = PageHistory::default();
            self.offsets.clear();
            self.positions.clear();
            self.alternate_positions.clear();
            self.tail = page.tail;
            self.cursors.clear();
            self.partial = false;
            self.total_count = None;
        }
        let previous = self.history.current();
        self.expire_transient();
        let reusable = page.reusable || historical;
        if reusable {
            self.rows.extend(
                page.rows
                    .into_iter()
                    .filter(|row| self.seen.insert(row.number)),
            );
            self.history.insert(number, self.rows.len());
        } else {
            self.rows.extend(page.rows);
            self.history.insert_transient(number, self.rows.len());
        }
        self.offsets.insert(number, gpui::px(0.0));
        self.history.select(previous);
        self.partial |= page.partial;
        self.total_count = page.total_count.or(self.total_count);
        self.counts = self.counts.merge(page.counts);
        if self
            .tail
            .as_ref()
            .zip(page.next.as_ref())
            .is_some_and(|(tail, next)| next.page() > tail.page())
        {
            self.tail = None;
        }
        for cursor in page.next.into_iter().chain(page.previous) {
            let target = cursor.page();
            if self.history.contains(target) {
                continue;
            }
            if let Some(primary) = self.positions.get(&target) {
                if historical
                    && primary.is_backward() != cursor.is_backward()
                    && self.cursors.insert(cursor.position().clone())
                {
                    self.alternate_positions.entry(target).or_insert(cursor);
                }
                continue;
            }
            if self.cursors.insert(cursor.position().clone()) {
                self.positions.insert(target, cursor);
            } else {
                self.partial = true;
            }
        }
        self.positions.remove(&number);
        self.alternate_positions.remove(&number);
        if !reusable && let Some(cursor) = cursor {
            self.positions.insert(number, cursor);
        }
        self.loaded = true;
        self.historical = historical;
        self.authorization = authorization;
    }

    fn remember_offset(&mut self) {
        let current = self.history.current();
        if let Some(offset) = self.offsets.get_mut(&current) {
            *offset = self.list_scroll.0.borrow().base_handle.offset().y;
        }
    }

    fn reset_position(&mut self, offset: gpui::Pixels) {
        self.selected = None;
        self.cancel_scroll();
        self.motion
            .set_offset(gpui::point(gpui::px(0.0), gpui::px(0.0)));
        self.pending_offset = Some(offset);
    }
}

impl RepositoryPage {
    fn go_to_issue_page(&mut self, target: usize, cx: &mut Context<Self>) {
        if self.tab != RepositoryTab::Issues
            || (self.issues.busy() && !self.issues.historical && !self.issues.seeking())
            || !self.issues.current()
        {
            return;
        }
        if self.settle_issue_denial(cx) {
            return;
        }
        let known = self.issues.history.contains(target);
        if !known
            && !(target == 1 && self.issues.history.is_expired(target))
            && self.issues.position_for(target).is_none()
        {
            return;
        }
        if self.issues.seeking() {
            if self
                .issues
                .request
                .as_ref()
                .is_some_and(|request| request.target == target)
            {
                return;
            }
            self.issues.request = None;
            cx.notify();
        }
        if known {
            if target != self.issues.history.current() {
                self.issues.remember_offset();
                self.issues.history.select(target);
                self.issues.expire_transient();
                self.issues.reset_position(self.issues.offsets[&target]);
                self.plan_issue_prefetch();
                cx.notify();
            }
        } else {
            self.request_issue_page(target, cx);
        }
    }
    pub(super) fn sync_issues(&mut self, cx: &mut Context<Self>) {
        let repository = self.details().map(|details| &details.identity);
        if self
            .issues
            .repository
            .as_ref()
            .is_some_and(|old| Some(old) != repository)
        {
            let filter = self.issues.filter;
            self.issues.clear();
            self.issues.filter = filter;
        }
        if self.tab == RepositoryTab::Issues
            && !self.numbered_prefetch_suspended
            && !self.history.open
            && !self.issues.busy()
        {
            let current = self.issues.history.current();
            if self.issues.history.is_expired(current)
                && self
                    .issues
                    .failure
                    .as_ref()
                    .is_none_or(|(failed, _)| *failed > 1 && *failed != current)
                && (current == 1 || self.issues.position_for(current).is_some())
            {
                self.request_issue_page(current, cx);
            } else if !self.issues.loaded && self.issues.failure.is_none() {
                self.request_issues(cx);
            }
        }
    }

    pub(super) fn request_issues(&mut self, cx: &mut Context<Self>) {
        self.request_issue_page(1, cx);
    }

    fn request_issue_page(&mut self, target: usize, cx: &mut Context<Self>) {
        let first = target == 1;
        if self.tab != RepositoryTab::Issues || self.issues.busy() || !self.cache_allowed() {
            return;
        }
        if !self.issues.current() || self.settle_issue_denial(cx) {
            return;
        }
        let cursor = if first {
            self.issues.cancel_prefetch();
            self.issues.prefetch = PagePrefetch::default();
            None
        } else {
            let Some(cursor) = self.issues.position_for(target) else {
                return;
            };
            Some(cursor)
        };
        let expected_count = if first || self.issues.partial {
            None
        } else {
            self.issues.total_count
        };
        if !first
            && let Some(ready) = self.issues.prefetch.take(target)
            && Some(&ready.cursor) == cursor.as_ref()
            && Some(ready.collection) == self.issues.collection
        {
            let Some(page) = ready.page.filter(|page| page.matches_count(expected_count)) else {
                self.issues.cancel_prefetch();
                self.issues.count_changed();
                cx.notify();
                return;
            };
            self.issues.remember_offset();
            self.issues.failure = None;
            let authorization = self.issues.authorization.clone();
            self.issues
                .apply(page, target, cursor, false, authorization);
            self.select_issue_page(target, cx);
            return;
        }
        if self.issues.warming.as_ref().is_some_and(|warm| {
            warm.cursor == cursor
                && Some(warm.collection) == self.issues.collection
                && Self::authorization_current(&warm.authorization)
        }) {
            let mut warm = self.issues.warming.take().unwrap();
            let delivery = warm.try_result();
            if matches!(delivery, Err(TryRecvError::Empty))
                || matches!(&delivery, Ok(Ok(Some(page))) if page.reusable)
                || matches!(&delivery, Ok(Err(error)) if access_failure(error) || issue_count_error(error))
            {
                warm.delivered = delivery.ok();
                warm.target = target;
                warm.expected_count = expected_count;
                self.issues.failure = None;
                self.issues.request = Some(warm);
                cx.notify();
                return;
            }
        }
        self.issues.cancel_prefetch();
        self.issues.request = self.start_issue_read(target, cursor, expected_count, false);
        if self.issues.request.is_some() && (first || !self.issues.historical) {
            self.issues.failure = None;
        }
        cx.notify();
    }

    fn start_issue_read(
        &mut self,
        target: usize,
        cursor: Option<IssueCursor>,
        expected_count: Option<u64>,
        speculative: bool,
    ) -> Option<IssueRequest> {
        let first = target == 1;
        let repository = self.details()?.identity.clone();
        let session = self.services.accounts.page_session().ok()?;
        if Some(session.context()) != self.context.as_ref() || !session.verify() {
            return None;
        }
        let page = cursor.as_ref().map_or(1, IssueCursor::page);
        let backward = cursor.as_ref().is_some_and(IssueCursor::is_backward);
        let sent_cursor = cursor.clone();
        let filter = self.issues.filter;
        let authorization = self.current_authorization(repository.id());
        if self.cache_binding.is_some() && authorization.is_none() {
            return None;
        }
        let cached = self.cache_binding.clone().and_then(|binding| {
            let (store, scope) = binding.into_parts();
            CachedPageReadSession::new(session.clone(), store, scope).ok()
        });
        if first && self.cache_binding.is_none() && self.issues.online_context.is_none() {
            self.issues.online_context = Some(session.context().clone());
        }
        let (token, cancel) = CancellationToken::new();
        let collection = if first {
            new_collection_generation()
        } else {
            self.issues.collection?
        };
        let cache = cached
            .as_ref()
            .filter(|_| {
                first && !self.issues.loaded && !self.issues.cache_restore_blocked.contains(&filter)
            })
            .map(|cached| {
                let (send, receive) = mpsc::channel();
                let cached = cached.clone();
                let repository = repository.clone();
                let token = token.clone();
                let _ = self.services.executor.handle().spawn(async move {
                    let pages = cached
                        .repository_issues_restore(&repository, filter, token)
                        .await;
                    let _ = send.send(pages);
                });
                receive
            });
        let historical = !first && self.issues.historical;
        let cached_alternates: Vec<_> = if historical {
            self.issues
                .alternate_positions
                .get(&page)
                .into_iter()
                .chain(self.issues.tail.as_ref())
                .filter(|candidate| candidate.page() == page && Some(*candidate) != cursor.as_ref())
                .cloned()
                .collect()
        } else {
            Vec::new()
        };
        let (send, network) = mpsc::channel();
        let worker_repository = repository.clone();
        let _ = self.services.executor.handle().spawn(async move {
            let result = if historical {
                match (cached.as_ref(), cursor.as_ref()) {
                    (Some(cached), Some(cursor)) => {
                        let mut result = Ok(None);
                        for address in std::iter::once(cursor).chain(&cached_alternates) {
                            let reply = cached
                                .repository_issues_cached_page(
                                    &worker_repository,
                                    filter,
                                    address,
                                    collection,
                                    expected_count,
                                    token.clone(),
                                )
                                .await;
                            match reply {
                                Ok(None) => {}
                                Err(ref error) if issue_count_error(error) => result = reply,
                                _ => {
                                    result = reply;
                                    break;
                                }
                            }
                        }
                        result
                    }
                    _ => Ok(None),
                }
            } else {
                read_online(
                    &session,
                    cached.as_ref(),
                    &worker_repository,
                    filter,
                    cursor.as_ref(),
                    collection,
                    expected_count,
                    token,
                )
                .await
                .map(Some)
            };
            let _ = send.send(result);
        });
        if !speculative {
            self.issues.repository = Some(repository);
        }
        Some(IssueRequest {
            authorization,
            cancel,
            from_toolbar: self.issue_read_from_toolbar(),
            page,
            backward,
            cursor: sent_cursor,
            target,
            expected_count,
            collection,
            cache,
            network,
            delivered: None,
        })
    }

    pub(super) fn plan_issue_prefetch(&mut self) {
        let last = self.issues.last_page();
        self.issues
            .prefetch
            .plan(self.issues.history.current(), last);
        if self
            .issues
            .warming
            .as_ref()
            .is_some_and(|warm| !self.issues.prefetch.wants(warm.page))
        {
            self.issues.warming = None;
        }
        self.prefetch_issue_next();
    }

    fn prefetch_issue_next(&mut self) {
        if !self.active
            || self.numbered_prefetch_suspended
            || self.history.open
            || self.tab != RepositoryTab::Issues
            || !self.cache_allowed()
            || !self.issues.current()
            || !self.online_issue_access_current()
            || self.issues.busy()
            || self.issues.warming.is_some()
            || self.issues.historical
            || self.issues.failure.is_some()
        {
            return;
        }
        let tail = self
            .issues
            .tail
            .as_ref()
            .filter(|_| self.issues.last_page().is_some())
            .cloned();
        let Issues {
            history,
            positions,
            prefetch,
            ..
        } = &mut self.issues;
        let Some((number, cursor)) = prefetch.next(|pages, page| {
            if history.contains(page) {
                return None;
            }
            Issues::prefetch_cursor(positions, pages, tail.as_ref(), page)
        }) else {
            return;
        };
        let expected_count = if self.issues.partial {
            None
        } else {
            self.issues.total_count
        };
        self.issues.warming = self.start_issue_read(number, Some(cursor), expected_count, true);
    }

    fn drain_issue_prefetch(&mut self, cx: &mut Context<Self>) {
        if !self.issues.current()
            || !self.active
            || self.numbered_prefetch_suspended
            || self.history.open
            || self.tab != RepositoryTab::Issues
        {
            self.issues.cancel_prefetch();
            return;
        }
        if let Some(warm) = &mut self.issues.warming {
            let result = warm.try_result();
            if matches!(result, Err(TryRecvError::Empty)) {
                return;
            }
            let warm = self.issues.warming.take().unwrap();
            if !Self::authorization_current(&warm.authorization)
                || self.issues.collection != Some(warm.collection)
            {
                self.issues.cancel_prefetch();
                return;
            }
            match result {
                Ok(Ok(Some(page))) if page.reusable && !page.partial && !page.rows.is_empty() => {
                    if !page.matches_count(warm.expected_count) {
                        self.issues.prefetch.stop();
                        self.issues.remember_prefetch(&warm, None);
                    } else {
                        if !warm.backward {
                            self.issues.prefetch.observe(warm.page, page.next.is_some());
                        }
                        self.issues.remember_prefetch(&warm, Some(page));
                    }
                }
                Ok(Err(error)) if access_failure(&error) => self.deny_issue_access(&error, cx),
                Ok(Err(error)) if issue_count_error(&error) => {
                    self.issues.prefetch.stop();
                    self.issues.remember_prefetch(&warm, None);
                }
                _ => self.issues.prefetch.stop(),
            }
        }
        self.prefetch_issue_next();
    }

    fn online_issue_access_current(&self) -> bool {
        self.issues.online_context.as_ref().is_none_or(|context| {
            self.services
                .accounts
                .repo_service()
                .can_publish_repository_list(context)
        })
    }

    fn withdraw_rejected_online_issues(&mut self, cx: &mut Context<Self>) -> bool {
        if self.online_issue_access_current() {
            return false;
        }
        self.deny_issue_access(&PageCacheError::Context(GitHubError::Unauthorized), cx);
        true
    }

    pub(super) fn settle_issue_denial(&mut self, cx: &mut Context<Self>) -> bool {
        if self.withdraw_rejected_online_issues(cx) {
            return true;
        }
        if !self.issues.current() {
            return false;
        }
        let collection = self.issues.collection;
        let denial = self
            .issues
            .request
            .iter_mut()
            .chain(self.issues.warming.iter_mut())
            .filter(|request| {
                Self::authorization_current(&request.authorization)
                    && (request.target == 1 || collection == Some(request.collection))
            })
            .find_map(|request| {
                queued_denial(
                    Some(&request.network),
                    &mut request.delivered,
                    access_failure,
                )
            });
        if let Some(error) = denial {
            self.deny_issue_access(&error, cx);
            return true;
        }
        false
    }

    pub(super) fn suspend_issue_pages(&mut self, cx: &mut Context<Self>) {
        self.settle_issue_denial(cx);
        self.issues.expire_transient();
        self.issues.cancel_seek();
    }

    fn select_issue_page(&mut self, number: usize, cx: &mut Context<Self>) {
        self.issues.history.select(number);
        self.issues.reset_position(gpui::px(0.0));
        self.plan_issue_prefetch();
        cx.notify();
    }

    pub(super) fn drain_issues(&mut self, cx: &mut Context<Self>) {
        if self.withdraw_rejected_online_issues(cx) {
            return;
        }
        self.sync_issues(cx);
        let Some(mut request) = self.issues.request.take() else {
            self.drain_issue_prefetch(cx);
            return;
        };
        if !Self::authorization_current(&request.authorization) || !self.issues.current() {
            self.issues.clear();
            cx.notify();
            return;
        }
        let waiting_for_cache = request.page == 1 && self.issues.failure.is_some();
        let result = match request.try_result() {
            _ if waiting_for_cache => None,
            Ok(result) => Some(result),
            Err(TryRecvError::Disconnected) => Some(Err(PageCacheError::Read(
                GitHubError::Network {
                    message: "Issue request worker closed".into(),
                }
                .into(),
            ))),
            Err(TryRecvError::Empty) => None,
        };
        if matches!(&result, Some(Ok(_))) {
            request.cache = None;
        }
        if let Some(cache) = &request.cache {
            match cache.try_recv() {
                Ok(page) => {
                    request.cache = None;
                    if let Some((pages, collection)) = page {
                        self.issues.collection = collection;
                        for (index, page) in pages.into_iter().enumerate() {
                            self.issues.apply(
                                page,
                                index + 1,
                                None,
                                true,
                                request.authorization.clone(),
                            );
                        }
                        self.issues.history.select(1);
                        cx.notify();
                    }
                }
                Err(TryRecvError::Disconnected) => request.cache = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        match result {
            None if !waiting_for_cache || request.cache.is_some() => {
                self.issues.request = Some(request)
            }
            None => cx.notify(),
            Some(Ok(Some(page))) => {
                if !page.matches_count(request.expected_count) {
                    self.issues.count_changed();
                    cx.notify();
                    return;
                }
                if request.page != request.target {
                    if self.issues.remember_seek_step(&request, page) {
                        self.request_issue_page(request.target, cx);
                    } else {
                        self.issues.count_changed();
                        cx.notify();
                    }
                    return;
                }
                let historical = request.page != 1 && self.issues.historical;
                if request.page != 1 {
                    self.issues.remember_offset();
                }
                self.issues.collection = Some(request.collection);
                if !request.backward && !historical && !page.partial {
                    self.issues
                        .prefetch
                        .observe(request.page, page.next.is_some());
                }
                if !request.backward
                    && page.next.is_none()
                    && page.previous.is_none()
                    && self.issues.last_page() != Some(request.page)
                {
                    self.issues.tail = None;
                }
                self.issues.apply(
                    page,
                    request.page,
                    request.cursor.clone(),
                    historical,
                    request.authorization.clone(),
                );
                if self.numbered_prefetch_suspended
                    || self.history.open
                    || self.tab != RepositoryTab::Issues
                {
                    self.issues.expire_transient();
                }
                self.select_issue_page(request.page, cx);
            }
            Some(Ok(None)) => {
                self.issues.failure = Some((1, "Some issue pages are not cached.".into()));
                cx.notify();
            }
            Some(Err(error)) if access_failure(&error) => self.deny_issue_access(&error, cx),
            Some(Err(error)) if issue_count_error(&error) => {
                self.issues.count_changed();
                cx.notify();
            }
            Some(Err(error)) => {
                let retry_target = if self.issues.historical {
                    1
                } else {
                    request.target
                };
                if request.cache.is_some() {
                    // Let a slower eligible disk read settle after the online failure.
                    self.issues.request = Some(request);
                }
                self.issues.failure = Some((retry_target, issue_error(&error)));
                cx.notify();
            }
        }
    }

    fn deny_issue_access(
        &mut self,
        error: &PageCacheError<RepositoryError>,
        cx: &mut Context<Self>,
    ) {
        let filter = self.issues.filter;
        let mut blocked = std::mem::take(&mut self.issues.cache_restore_blocked);
        blocked.insert(filter);
        self.issues.clear();
        self.issues.filter = filter;
        self.issues.cache_restore_blocked = blocked;
        self.issues.repository = self.details().map(|details| details.identity.clone());
        self.issues.failure = Some((1, issue_error(error)));
        cx.notify();
    }

    fn filter_issues(&mut self, filter: IssueFilter, cx: &mut Context<Self>) {
        if self.tab == RepositoryTab::Issues && self.issues.filter != filter {
            self.settle_issue_denial(cx);
            let counts = self.issues.counts;
            let blocked = std::mem::take(&mut self.issues.cache_restore_blocked);
            self.issues.clear();
            self.issues.filter = filter;
            self.issues.cache_restore_blocked = blocked;
            self.issues.counts = counts;
            self.sync_issues(cx);
            cx.notify();
        }
    }

    fn open_issue(
        &mut self,
        filter: IssueFilter,
        number: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.check_authorization(cx);
        if self.settle_issue_denial(cx)
            || self.tab != RepositoryTab::Issues
            || !self.issues.current()
            || self.issues.filter != filter
        {
            return;
        }
        let Some((repository, index)) = self.issues.repository.as_ref().zip(
            self.issues
                .history
                .range()
                .find(|&index| self.issues.rows[index].number == number),
        ) else {
            return;
        };
        if self
            .details()
            .is_none_or(|details| &details.identity != repository)
        {
            return;
        }
        let Some(context) = self.context.clone() else {
            return;
        };
        let locator = repository.locator().clone();
        self.issues.selected = Some(index);
        self.issues.focus.focus(window, cx);
        self.emit(
            PageAction::OpenIssue {
                context,
                locator,
                number,
            },
            window,
            cx,
        );
        cx.notify();
    }
}

#[allow(clippy::too_many_arguments)]
async fn read_online(
    session: &crate::data::PageReadSession,
    cached: Option<&CachedPageReadSession>,
    repository: &RepositoryIdentity,
    filter: IssueFilter,
    cursor: Option<&IssueCursor>,
    collection: CollectionGeneration,
    expected_count: Option<u64>,
    token: CancellationToken,
) -> Result<IssuePage, PageCacheError<RepositoryError>> {
    if let Some(cached) = cached {
        return cached
            .repository_issues_online(
                repository,
                filter,
                cursor,
                collection,
                expected_count,
                token,
            )
            .await;
    }
    session
        .repository_issues_online_only(repository, filter, cursor, token)
        .await
        .map(|result| result.value)
        .map_err(PageCacheError::Read)
}

fn issue_count_error(error: &PageCacheError<RepositoryError>) -> bool {
    matches!(
        error,
        PageCacheError::Read(RepositoryError::InvalidInput {
            field: "changed issue count"
        })
    )
}

fn access_failure(error: &PageCacheError<RepositoryError>) -> bool {
    match error {
        PageCacheError::Read(error) => error.denies_read(),
        PageCacheError::Cache(CacheError::AccessDenied)
        | PageCacheError::Context(GitHubError::Unauthorized | GitHubError::StaleContext) => true,
        _ => false,
    }
}

fn issue_error(error: &PageCacheError<RepositoryError>) -> String {
    match error {
        PageCacheError::Read(error) => super::PageError::from_repository(error).title.clone(),
        PageCacheError::Context(error) => super::PageError::from_repository(&error.clone().into())
            .title
            .clone(),
        PageCacheError::Cache(CacheError::AccessDenied | CacheError::Stale) => {
            "Issue access could not be verified.".into()
        }
        PageCacheError::Cache(_) => "Could not read the issue cache.".into(),
    }
}
