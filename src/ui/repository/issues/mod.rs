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
use crate::network::cancel::{CancellationToken, CancellationTokenSource};
use crate::storage::cache::{CacheAuthorization, CacheError};
use crate::ui::scroll;
use crate::ui::work_list_pager::PageHistory;

type ReadResult = Result<Option<IssuePage>, PageCacheError<RepositoryError>>;
type RestoredPages = (Vec<IssuePage>, Option<CollectionGeneration>);

struct IssueRequest {
    authorization: Option<CacheAuthorization>,
    cancel: CancellationTokenSource,
    page: usize,
    backward: bool,
    target: usize,
    collection: CollectionGeneration,
    cache: Option<Receiver<Option<RestoredPages>>>,
    network: Receiver<ReadResult>,
}

impl Drop for IssueRequest {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

pub(super) struct Issues {
    repository: Option<RepositoryIdentity>,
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
    tail: Option<IssueCursor>,
    cursors: HashSet<IssuePosition>,
    loaded: bool,
    historical: bool,
    failure: Option<(usize, String)>,
    request: Option<IssueRequest>,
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
            tail: None,
            cursors: HashSet::new(),
            loaded: false,
            historical: false,
            failure: None,
            request: None,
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

    pub(super) fn cancel_scroll(&mut self) {
        self.bars.cancel(&self.motion);
    }

    pub(super) fn cancel_seek(&mut self) {
        if self
            .request
            .as_ref()
            .is_some_and(|request| request.target > 1)
        {
            self.request = None;
        }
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

    fn position_for(&self, target: usize) -> Option<IssueCursor> {
        if !self.can_seek() || self.history.contains(target) {
            return None;
        }
        // Every advertised unvisited page is adjacent to a real cursor, or to the
        // tail. The compact window never needs more than two connection reads.
        self.positions
            .get(&target)
            .or_else(|| {
                let tail = self.tail.as_ref().filter(|_| !self.partial);
                tail.filter(|tail| tail.page() == target)
                    .or_else(|| {
                        self.positions
                            .get(&target.saturating_sub(1))
                            .filter(|cursor| !cursor.is_backward())
                    })
                    .or_else(|| {
                        self.positions
                            .get(&target.checked_add(1)?)
                            .filter(|cursor| cursor.is_backward())
                    })
                    .or_else(|| tail.filter(|tail| tail.page().checked_sub(1) == Some(target)))
            })
            .cloned()
    }

    fn apply(
        &mut self,
        page: IssuePage,
        number: usize,
        historical: bool,
        authorization: Option<CacheAuthorization>,
    ) {
        if number == 1 {
            self.rows.clear();
            self.seen.clear();
            self.history = PageHistory::default();
            self.offsets.clear();
            self.positions.clear();
            self.tail = page.tail;
            self.cursors.clear();
            self.partial = false;
            self.total_count = None;
        }
        let previous = self.history.current();
        self.rows.extend(
            page.rows
                .into_iter()
                .filter(|row| self.seen.insert(row.number)),
        );
        self.history.insert(number, self.rows.len());
        self.offsets.insert(number, gpui::px(0.0));
        self.history.select(previous);
        self.partial |= page.partial;
        self.total_count = page.total_count.or(self.total_count);
        self.counts = self.counts.merge(page.counts);
        for cursor in page.next.into_iter().chain(page.previous) {
            if self.history.contains(cursor.page()) || self.positions.contains_key(&cursor.page()) {
                continue;
            }
            if self.cursors.insert(cursor.position().clone()) {
                self.positions.insert(cursor.page(), cursor);
            } else {
                self.partial = true;
            }
        }
        self.positions.remove(&number);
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
            || (self.issues.busy() && !self.issues.historical)
            || !self.issues.current()
        {
            return;
        }
        if self.issues.history.contains(target) {
            if target != self.issues.history.current() {
                self.issues.remember_offset();
                self.issues.history.select(target);
                self.issues.reset_position(self.issues.offsets[&target]);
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
            && !self.issues.busy()
            && self.issues.failure.is_none()
            && !self.issues.loaded
        {
            self.request_issues(cx);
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
        let Some(repository) = self.details().map(|details| details.identity.clone()) else {
            return;
        };
        let Ok(session) = self.services.accounts.page_session() else {
            return;
        };
        if Some(session.context()) != self.context.as_ref() || !session.verify() {
            return;
        }
        let cursor = if first {
            None
        } else if let Some(position) = self.issues.position_for(target) {
            Some(position)
        } else {
            return;
        };
        let page = cursor.as_ref().map_or(1, IssueCursor::page);
        let backward = cursor.as_ref().is_some_and(IssueCursor::is_backward);
        let filter = self.issues.filter;
        let authorization = self.current_authorization(repository.id());
        if self.cache_binding.is_some() && authorization.is_none() {
            return;
        }
        let cached = self.cache_binding.clone().and_then(|binding| {
            let (store, scope) = binding.into_parts();
            CachedPageReadSession::new(session.clone(), store, scope).ok()
        });
        let (token, cancel) = CancellationToken::new();
        let collection = if first {
            new_collection_generation()
        } else {
            let Some(collection) = self.issues.collection else {
                return;
            };
            collection
        };
        let cache = cached
            .as_ref()
            .filter(|_| first && !self.issues.loaded)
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
        let cached_tail = self
            .issues
            .tail
            .as_ref()
            .filter(|tail| historical && !backward && tail.page() == page)
            .cloned();
        let (send, network) = mpsc::channel();
        let worker_repository = repository.clone();
        let _ = self.services.executor.handle().spawn(async move {
            let result = if historical {
                match (cached.as_ref(), cursor.as_ref()) {
                    (Some(cached), Some(cursor)) => {
                        let result = cached
                            .repository_issues_cached_page(
                                &worker_repository,
                                filter,
                                cursor,
                                collection,
                                token.clone(),
                            )
                            .await;
                        match (result, cached_tail.as_ref()) {
                            (Ok(None), Some(tail)) => {
                                cached
                                    .repository_issues_cached_page(
                                        &worker_repository,
                                        filter,
                                        tail,
                                        collection,
                                        token,
                                    )
                                    .await
                            }
                            (result, _) => result,
                        }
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
                    token,
                )
                .await
                .map(Some)
            };
            let _ = send.send(result);
        });
        self.issues.repository = Some(repository);
        if !historical {
            self.issues.failure = None;
        }
        self.issues.request = Some(IssueRequest {
            authorization,
            cancel,
            page,
            backward,
            target,
            collection,
            cache,
            network,
        });
        cx.notify();
    }

    pub(super) fn drain_issues(&mut self, cx: &mut Context<Self>) {
        self.sync_issues(cx);
        let Some(mut request) = self.issues.request.take() else {
            return;
        };
        if !Self::authorization_current(&request.authorization) || !self.issues.current() {
            self.issues.clear();
            cx.notify();
            return;
        }
        let waiting_for_cache = request.page == 1 && self.issues.failure.is_some();
        let result = match request.network.try_recv() {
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
                            self.issues
                                .apply(page, index + 1, true, request.authorization.clone());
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
                let historical = request.page != 1 && self.issues.historical;
                if request.page != 1 {
                    self.issues.remember_offset();
                }
                self.issues.collection = Some(request.collection);
                if !request.backward && page.next.is_none() && page.previous.is_none() {
                    self.issues.tail = None;
                }
                self.issues.apply(
                    page,
                    request.page,
                    historical,
                    request.authorization.clone(),
                );
                if request.page == request.target {
                    self.issues.history.select(request.page);
                    self.issues.reset_position(gpui::px(0.0));
                } else if self.issues.positions.contains_key(&request.target) {
                    self.request_issue_page(request.target, cx);
                } else {
                    self.issues.failure = Some((
                        1,
                        "The issue list changed. Refresh to see the available pages.".into(),
                    ));
                }
                cx.notify();
            }
            Some(Ok(None)) => {
                self.issues.failure = Some((1, "Some issue pages are not cached.".into()));
                cx.notify();
            }
            Some(Err(error)) => {
                let changed_count = matches!(
                    &error,
                    PageCacheError::Read(RepositoryError::InvalidInput {
                        field: "changed issue count"
                    })
                );
                let message = if changed_count {
                    self.issues.tail = None;
                    "The issue list changed. Refresh to see the available pages.".into()
                } else {
                    issue_error(&error)
                };
                let denied = access_failure(&error);
                let retry_target = if denied || changed_count || self.issues.historical {
                    1
                } else {
                    request.target
                };
                if denied {
                    let filter = self.issues.filter;
                    self.issues.clear();
                    self.issues.filter = filter;
                    self.issues.repository = self.details().map(|details| details.identity.clone());
                } else if request.cache.is_some() {
                    // Let a slower eligible disk read settle after the online failure.
                    self.issues.request = Some(request);
                }
                self.issues.failure = Some((retry_target, message));
                cx.notify();
            }
        }
    }

    fn filter_issues(&mut self, filter: IssueFilter, cx: &mut Context<Self>) {
        if self.tab == RepositoryTab::Issues && self.issues.filter != filter {
            let counts = self.issues.counts;
            self.issues.clear();
            self.issues.filter = filter;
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
        if self.tab != RepositoryTab::Issues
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

async fn read_online(
    session: &crate::data::PageReadSession,
    cached: Option<&CachedPageReadSession>,
    repository: &RepositoryIdentity,
    filter: IssueFilter,
    cursor: Option<&IssueCursor>,
    collection: CollectionGeneration,
    token: CancellationToken,
) -> Result<IssuePage, PageCacheError<RepositoryError>> {
    if let Some(cached) = cached {
        return cached
            .repository_issues_online(repository, filter, cursor, collection, token)
            .await;
    }
    session
        .repository_issues(repository, filter, cursor, token)
        .await
        .map(|result| result.value)
        .map_err(PageCacheError::Read)
}

fn access_failure(error: &PageCacheError<RepositoryError>) -> bool {
    matches!(
        error,
        PageCacheError::Cache(CacheError::AccessDenied | CacheError::Stale)
            | PageCacheError::Context(GitHubError::Unauthorized | GitHubError::StaleContext)
            | PageCacheError::Read(RepositoryError::GitHub(
                GitHubError::Unauthorized
                    | GitHubError::Forbidden
                    | GitHubError::NotFound
                    | GitHubError::SsoRequired { .. }
            ))
            | PageCacheError::Read(RepositoryError::SsoPartial { .. })
    )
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
