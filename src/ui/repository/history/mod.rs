//! Commit history is an in-page section of the mounted repository. Leaving it keeps Code and
//! the other tabs mounted, and cancels any unfinished history request.

mod overview;
#[cfg(test)]
mod tests;
mod view;

pub(super) use overview::CommitOverview;

use std::cell::Cell;
use std::sync::mpsc::{self, Receiver, TryRecvError};

use gpui::{ScrollHandle, point, px};

use super::*;
use crate::data::repository_cache::commits::CommitHistoryFailure;
use crate::domain::error::GitHubError;
use crate::domain::repository_commits::{CommitPage, CommitQuery};

struct Observation {
    query: CommitQuery,
    page: CommitPage,
    cached_at: Cell<Option<i64>>,
}

type Reply = Result<Scoped<(CommitPage, Option<RepositoryCacheProvenance>)>, CommitHistoryFailure>;

enum Update {
    Cached(Scoped<(CommitPage, Option<RepositoryCacheProvenance>)>),
    Finished(Reply),
}

struct Pending {
    query: CommitQuery,
    receiver: Receiver<Update>,
    source: CancellationTokenSource,
}

impl Pending {
    fn drain(self, mut apply: impl FnMut(Update)) -> Option<Self> {
        loop {
            match self.receiver.try_recv() {
                Ok(update @ Update::Cached(_)) => apply(update),
                Ok(update @ Update::Finished(_)) => {
                    apply(update);
                    return None;
                }
                Err(TryRecvError::Empty) => return Some(self),
                Err(TryRecvError::Disconnected) => {
                    apply(Update::Finished(Err(RepositoryError::from(
                        GitHubError::Network {
                            message: "commit history worker closed".into(),
                        },
                    )
                    .into())));
                    return None;
                }
            }
        }
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        self.source.cancel();
    }
}

#[derive(Default)]
pub(super) struct History {
    pub(super) open: bool,
    scope: Option<(RepositoryIdentity, CommitQuery)>,
    authorization: Option<CacheAuthorization>,
    pending: Option<Pending>,
    first: Option<Rc<Observation>>,
    current: Option<Rc<Observation>>,
    error: Option<(CommitQuery, PageError)>,
    detail: Option<String>,
    list_scroll: ScrollHandle,
    detail_scroll: ScrollHandle,
}

impl History {
    pub(super) fn clear(&mut self) {
        *self = Self {
            open: self.open,
            ..Self::default()
        };
    }

    pub(super) fn current(&self) -> bool {
        RepositoryPage::authorization_current(&self.authorization)
    }

    pub(super) fn busy(&self) -> bool {
        self.pending.is_some()
    }

    fn show(&mut self, query: CommitQuery, page: CommitPage, cached_at: Option<i64>) {
        let value = Rc::new(Observation {
            query,
            page,
            cached_at: Cell::new(cached_at),
        });
        if value.query.page() == 1 {
            self.first = Some(value.clone());
        }
        self.display(value);
    }

    fn display(&mut self, value: Rc<Observation>) {
        self.detail = None;
        self.current = Some(value);
        self.list_scroll.set_offset(point(px(0.0), px(0.0)));
    }

    fn continuation(&self, page: u32) -> Option<CommitQuery> {
        let first = self.first.as_ref()?.page.entries.first()?;
        Some(CommitQuery::Anchored {
            tip: ObjectSha::new(first.sha.as_str()).ok()?,
            page,
        })
    }
}

impl RepositoryPage {
    pub(super) fn open_commit_history(&mut self, cx: &mut Context<Self>) {
        self.check_authorization(cx);
        if !self.can_refresh() || self.details.is_none() {
            return;
        }
        self.suspend(cx);
        self.history.open = true;
        self.sync_history(cx);
        cx.notify();
    }

    pub(super) fn refresh_commit_history(&mut self, cx: &mut Context<Self>) {
        self.sync_history(cx);
        if self.history.open
            && let Some((_, query)) = &self.history.scope
        {
            self.request_history(query.clone(), cx);
        }
    }

    pub(super) fn sync_history(&mut self, cx: &mut Context<Self>) {
        if !self.history.open || !self.active {
            return;
        }
        let Some(details) = self.details.as_ref() else {
            return;
        };
        let scope = (
            details.identity.clone(),
            CommitQuery::First(self.commit_history_reference()),
        );
        if self.history.scope.as_ref() != Some(&scope) {
            self.history.clear();
            self.history.scope = Some(scope);
        }
        if !self.history.busy()
            && self.history.first.is_none()
            && self.history.error.is_none()
            && let Some((_, query)) = &self.history.scope
        {
            self.request_history(query.clone(), cx);
        }
    }

    fn commit_history_reference(&self) -> Option<DynamicRef> {
        self.intent
            .branch
            .as_deref()
            .and_then(|name| DynamicRef::new(name).ok())
            .or_else(|| self.details.as_ref()?.default_branch.clone())
    }

    fn request_history(&mut self, query: CommitQuery, cx: &mut Context<Self>) {
        if !self.history.open || self.history.busy() || !self.can_refresh() || !self.cache_allowed()
        {
            return;
        }
        let Some((repository, first)) = &self.history.scope else {
            return;
        };
        let matches_scope = match &query {
            CommitQuery::Summary(_) => false,
            CommitQuery::First(_) => &query == first,
            CommitQuery::Anchored { page, .. } => {
                *page > 1 && self.history.continuation(*page).as_ref() == Some(&query)
            }
        };
        if !matches_scope {
            return;
        }
        let authorization = self.current_authorization(repository.id());
        if !Self::authorization_current(&authorization) {
            return;
        }
        if self.history.authorization.is_none() {
            self.history.authorization = authorization;
        }
        self.history.error = None;
        let display_cached = self.history.current.is_none() || query.page() > 1;
        self.history.pending = self.spawn_commit_read(repository.clone(), query, display_cached);
        cx.notify();
    }

    fn spawn_commit_read(
        &self,
        repository: RepositoryIdentity,
        query: CommitQuery,
        display_cached: bool,
    ) -> Option<Pending> {
        let session = self.session.clone()?;
        let (cancel, source) = CancellationToken::new();
        let cached = self.cached_session.clone();
        let limits = self.services.limits.repository.clone();
        let job_query = query.clone();
        let (sender, receiver) = mpsc::channel();
        let _ = self.services.executor.handle().spawn(async move {
            if let Some(cached) = &cached {
                let load = |mode| {
                    let read = cached.commit_history(
                        &repository,
                        &job_query,
                        &limits,
                        mode,
                        cancel.clone(),
                    );
                    async move {
                        read.await.map(|read| Scoped {
                            context: read.context,
                            value: (read.value.value, Some(read.value.provenance)),
                        })
                    }
                };
                let preview = async {
                    if display_cached && let Ok(read) = load(RepositoryCacheMode::OfflineOnly).await
                    {
                        let _ = sender.send(Update::Cached(read));
                    }
                };
                let online = async {
                    let result = load(RepositoryCacheMode::OnlinePreferred).await;
                    let _ = sender.send(Update::Finished(result));
                };
                tokio::join!(preview, online);
            } else {
                let result = session
                    .commit_history(&repository, &job_query, &limits, cancel)
                    .await
                    .and_then(|read| {
                        read.value.page.map(|page| Scoped {
                            context: read.context,
                            value: (page, None),
                        })
                    })
                    .map_err(CommitHistoryFailure::from);
                let _ = sender.send(Update::Finished(result));
            }
        });
        Some(Pending {
            query,
            receiver,
            source,
        })
    }

    pub(super) fn drain_history(&mut self, cx: &mut Context<Self>) {
        self.sync_history(cx);
        let Some(pending) = self.history.pending.take() else {
            return;
        };
        let query = pending.query.clone();
        let next = pending.drain(|update| {
            let result = match update {
                Update::Cached(read) => Ok(read),
                Update::Finished(result) => result,
            };
            self.apply_history(&query, result, cx);
        });
        self.history.pending = next;
    }

    fn apply_history(&mut self, query: &CommitQuery, result: Reply, cx: &mut Context<Self>) {
        if !self.history.open || !self.can_refresh() || !self.cache_allowed() {
            return;
        }
        match result {
            Ok(read) if self.context.as_ref() == Some(&read.context) => {
                let (page, provenance) = read.value;
                let cached_at = provenance
                    .as_ref()
                    .filter(|p| p.origin == RepositoryCacheOrigin::Snapshot)
                    .map(|p| p.verified_at_ms);
                if provenance.is_some_and(|p| p.revalidation_failed) {
                    self.history.error = Some((
                        query.clone(),
                        PageError::new("Could not refresh commits.", None, true),
                    ));
                    if query.page() == 1 && self.history.current.is_some() {
                        cx.notify();
                        return;
                    }
                }
                if let Some(current) = self
                    .history
                    .current
                    .as_ref()
                    .filter(|current| &current.query == query && current.page == page)
                {
                    current.cached_at.set(cached_at);
                } else {
                    self.history.show(query.clone(), page, cached_at);
                }
            }
            Ok(_) => return,
            Err(failure) => {
                if failure.access_denied()
                    || query.page() == 1
                        && (failure.discard_snapshot || !history_failure_can_retain(&failure.error))
                {
                    self.history.first = None;
                    self.history.current = None;
                    self.history.detail = None;
                } else if failure.discard_snapshot
                    && self
                        .history
                        .current
                        .as_ref()
                        .is_some_and(|shown| &shown.query == query)
                    && let Some(first) = self.history.first.clone()
                {
                    self.history.display(first);
                }
                let retry = if self.history.first.is_none() {
                    self.history
                        .scope
                        .as_ref()
                        .map(|(_, first)| first)
                        .unwrap_or(query)
                } else {
                    query
                };
                self.history.error = Some((retry.clone(), PageError::from(failure.error)));
            }
        }
        cx.notify();
    }
}

fn history_failure_can_retain(error: &RepositoryCacheError) -> bool {
    matches!(
        error,
        RepositoryCacheError::Storage
            | RepositoryCacheError::Online(RepositoryError::GitHub(
                GitHubError::Network { .. }
                    | GitHubError::Timeout { .. }
                    | GitHubError::RateLimited { .. }
            ))
    ) || matches!(error, RepositoryCacheError::Online(RepositoryError::GitHub(GitHubError::UnexpectedStatus { status })) if *status >= 500)
}
