//! Repository-scoped Issues state and delivery through the repository page receiver.
#[cfg(test)]
mod tests;
mod view;

use std::sync::mpsc::{self, Receiver, TryRecvError};

use gpui::{Context, FocusHandle, UniformListScrollHandle, Window};

use super::{PageAction, RepositoryPage, RepositoryTab};
use crate::data::page_cache::{
    CachedPageReadSession, CollectionGeneration, PageCacheError, new_collection_generation,
};
use crate::domain::{
    error::GitHubError,
    repository::{RepositoryError, RepositoryIdentity},
};
use crate::github::repository_issues::{IssueCursor, IssueFilter, IssuePage, IssueRow};
use crate::network::cancel::{CancellationToken, CancellationTokenSource};
use crate::storage::cache::{CacheAuthorization, CacheError};
use crate::ui::scroll;
use crate::ui::work_list_pager::PageHistory;

type ReadResult = Result<IssuePage, PageCacheError<RepositoryError>>;

struct IssueRequest {
    authorization: Option<CacheAuthorization>,
    cancel: CancellationTokenSource,
    first: bool,
    collection: CollectionGeneration,
    cache: Option<Receiver<Option<Vec<IssuePage>>>>,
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
    history: PageHistory,
    offsets: Vec<gpui::Pixels>,
    pending_offset: Option<gpui::Pixels>,
    collection: Option<CollectionGeneration>,
    partial: bool,
    total_count: Option<u64>,
    selected: Option<usize>,
    next: Option<IssueCursor>,
    loaded: bool,
    historical: bool,
    failure: Option<(bool, String)>,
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
            history: PageHistory::default(),
            offsets: Vec::new(),
            pending_offset: None,
            collection: None,
            partial: false,
            total_count: None,
            selected: None,
            next: None,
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

    pub(super) fn clear(&mut self) {
        self.cancel_scroll();
        *self = Self::new(self.focus.clone());
    }

    pub(super) fn current(&self) -> bool {
        RepositoryPage::authorization_current(&self.authorization)
    }

    fn apply(
        &mut self,
        page: IssuePage,
        first: bool,
        historical: bool,
        authorization: Option<CacheAuthorization>,
    ) {
        if first {
            self.rows.clear();
            self.history = PageHistory::default();
            self.offsets.clear();
        } else {
            self.remember_offset();
        }
        self.reset_position(gpui::px(0.0));
        let mut seen: std::collections::HashSet<_> =
            self.rows.iter().map(|row| row.number).collect();
        self.rows
            .extend(page.rows.into_iter().filter(|row| seen.insert(row.number)));
        self.history.append(self.rows.len());
        self.offsets.push(gpui::px(0.0));
        self.partial = page.partial;
        self.total_count = page.total_count;
        self.next = page.next;
        self.loaded = true;
        self.historical = historical;
        self.authorization = authorization;
    }

    fn remember_offset(&mut self) {
        if let Some(index) = self.history.current().checked_sub(1) {
            self.offsets[index] = self.list_scroll.0.borrow().base_handle.offset().y;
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
        self.issues.remember_offset();
        if self.issues.history.select(target) {
            self.issues.reset_position(self.issues.offsets[target - 1]);
            cx.notify();
        } else if target == self.issues.history.len() + 1 {
            self.request_issues(false, cx);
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
            self.request_issues(true, cx);
        }
    }

    pub(super) fn request_issues(&mut self, first: bool, cx: &mut Context<Self>) {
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
        } else if let Some(next) = self.issues.next.clone().filter(|_| !self.issues.historical) {
            Some(next)
        } else {
            return;
        };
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
        let (send, network) = mpsc::channel();
        let worker_repository = repository.clone();
        let _ = self.services.executor.handle().spawn(async move {
            let result = read_online(
                &session,
                cached.as_ref(),
                &worker_repository,
                filter,
                cursor.as_ref(),
                collection,
                token,
            )
            .await;
            let _ = send.send(result);
        });
        self.issues.repository = Some(repository);
        self.issues.failure = None;
        self.issues.request = Some(IssueRequest {
            authorization,
            cancel,
            first,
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
        let waiting_for_cache = self.issues.failure.is_some();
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
                    if let Some(pages) = page {
                        for (index, page) in pages.into_iter().enumerate() {
                            self.issues.apply(
                                page,
                                index == 0,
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
            Some(Ok(page)) => {
                self.issues.collection = Some(request.collection);
                self.issues
                    .apply(page, request.first, false, request.authorization.clone());
                cx.notify();
            }
            Some(Err(error)) => {
                let message = issue_error(&error);
                let denied = access_failure(&error);
                let retry_first = request.first || denied;
                if denied {
                    let filter = self.issues.filter;
                    self.issues.clear();
                    self.issues.filter = filter;
                    self.issues.repository = self.details().map(|details| details.identity.clone());
                } else if request.cache.is_some() {
                    // Let a slower eligible disk read settle after the online failure.
                    self.issues.request = Some(request);
                }
                self.issues.failure = Some((retry_first, message));
                cx.notify();
            }
        }
    }

    fn filter_issues(&mut self, filter: IssueFilter, cx: &mut Context<Self>) {
        if self.tab == RepositoryTab::Issues && self.issues.filter != filter {
            self.issues.clear();
            self.issues.filter = filter;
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
) -> ReadResult {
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
