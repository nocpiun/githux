//! Repository-scoped Pull requests state and delivery through the repository page receiver.
//!
//! Every list rule — query identity, paging, retry of the failed page, stale replies, real
//! empty vs. failed, retained filter/rows/position — lives in
//! [`crate::ui::repository_pulls::PullListModel`], which is unit-tested on its own. This
//! module only binds one model to the page's tab, account context, executor, virtual list
//! and scroll gesture.
//!
//! It never issues the personal search query used by the global Issues / Pull Requests
//! pages and it does not touch the Issues tab. A pull request number is only unique inside
//! one repository, so the row action carries the verified identity and account context it
//! was read under.

#[cfg(test)]
mod pull_offline_tests;
#[cfg(test)]
mod tests;
mod view;

use std::{
    rc::Rc,
    sync::mpsc::{self, Receiver, TryRecvError},
};

use gpui::{Context, FocusHandle, UniformListScrollHandle, Window};

use super::{PageAction, RepositoryPage, RepositoryTab};
use crate::data::page_cache::{CachedPageReadSession, CollectionGeneration};
use crate::data::repository_pulls::PullPageRead;
use crate::domain::error::GitHubError;
use crate::domain::repository::{Completeness, RepositoryError};
use crate::domain::repository_pulls::{PullFilter, PullListPage, PullPageCursor, PullSummary};
use crate::github::repository_pulls::PullListLimits;
use crate::network::page_prefetch::{PagePrefetch, queued_denial};
use crate::storage::cache::CacheAuthorization;
use crate::ui::repository_pulls::{
    PullFinish, PullListError, PullListModel, PullListRequest, PullRequestMode, PullScrollAnchor,
};
use crate::ui::scroll;
use crate::ui::work_item_row::{RowAction, WORK_ITEM_ROW_HEIGHT};

type PullReadReply = Result<PullPageRead, PullListError>;

/// The stored pages and the first-page generation they were stored under.
type RestoreReply = Option<(Vec<PullListPage>, Option<CollectionGeneration>)>;

/// One read in flight. The model keeps the authoritative request, so a reply is handed back
/// with the request that issued it and the model decides whether it still applies. The optional
/// restore receiver carries the stored first page, which may paint the rows before the network
/// read ends and may settle after it failed.
struct PullsRequest {
    request: PullListRequest,
    /// Started by the Shell's explicit refresh pass, which reports this read in its toolbar.
    from_toolbar: bool,
    read_order: u64,
    results: Option<Receiver<PullReadReply>>,
    delivered: Option<PullReadReply>,
    promoted: Option<PullListRequest>,
    restore: Option<Receiver<RestoreReply>>,
}

impl PullsRequest {
    fn try_result(&mut self) -> Option<Result<PullReadReply, TryRecvError>> {
        self.delivered
            .take()
            .map(Ok)
            .or_else(|| self.results.as_ref().map(Receiver::try_recv))
    }
}

impl Drop for PullsRequest {
    fn drop(&mut self) {
        // The spawned tasks hold clones of the request, so dropping the receivers is not
        // enough to stop a read that is still waiting for a permit or the network.
        self.request.abort();
        if let Some(request) = &self.promoted {
            request.abort();
        }
    }
}

struct PrefetchedPullPage {
    cursor: PullPageCursor,
    read_order: u64,
    reply: PullPageRead,
}

pub(super) struct Pulls {
    /// The tab's selected filter. A view intent: it survives an account change and is
    /// restored when the model is rebuilt under a new session.
    filter: PullFilter,
    model: Option<PullListModel>,
    selected: Option<usize>,
    request: Option<PullsRequest>,
    warming: Option<PullsRequest>,
    prefetch: PagePrefetch<PrefetchedPullPage>,
    read_order: u64,
    /// The cache authorization token captured before the last read. A revocation invalidates
    /// it, and no cached row may stay visible after that.
    authorization: Option<CacheAuthorization>,
    /// The list offset the tab was left at, restored when it becomes active again.
    offsets: std::collections::HashMap<usize, gpui::Pixels>,
    pending_offset: Option<gpui::Pixels>,
    offset: f32,
    focus: FocusHandle,
    list_scroll: UniformListScrollHandle,
    motion: scroll::Motion<gpui::ScrollHandle>,
    bars: scroll::Bars,
    limits: PullListLimits,
}

impl Pulls {
    pub(super) fn new(focus: FocusHandle) -> Self {
        let list_scroll = UniformListScrollHandle::new();
        let motion = scroll::Motion::new(list_scroll.0.borrow().base_handle.clone());
        Self {
            filter: PullFilter::Open,
            model: None,
            selected: None,
            request: None,
            warming: None,
            prefetch: PagePrefetch::default(),
            read_order: 0,
            authorization: None,
            offsets: Default::default(),
            pending_offset: None,
            offset: 0.0,
            focus,
            list_scroll,
            motion,
            bars: scroll::Bars::new(),
            limits: PullListLimits::default(),
        }
    }

    pub(super) fn filter(&self) -> PullFilter {
        self.filter
    }

    /// Whether everything this tab holds was read under the current authorization.
    pub(super) fn current(&self) -> bool {
        RepositoryPage::authorization_current(&self.authorization)
            && self.model.as_ref().is_none_or(PullListModel::verify)
    }

    /// Whether the rows on screen are a bounded stored prefix rather than a verified read.
    pub(super) fn historical(&self) -> bool {
        self.model
            .as_ref()
            .is_some_and(PullListModel::is_historical)
    }

    pub(super) fn busy(&self) -> bool {
        self.request.is_some()
            || self
                .model
                .as_ref()
                .is_some_and(|model| model.busy().is_some())
    }

    /// Whether the in-flight read was started by the Shell's explicit refresh, so the toolbar
    /// reports it instead of this list.
    pub(super) fn started_by_toolbar(&self) -> bool {
        self.request
            .as_ref()
            .is_some_and(|request| request.from_toolbar)
    }

    pub(super) fn cancel_scroll(&mut self) {
        self.bars.cancel(&self.motion);
    }

    /// Drop authorization-bound values but keep the filter, which is a view intent.
    pub(super) fn clear(&mut self) {
        self.cancel_scroll();
        self.request = None;
        self.cancel_prefetch();
        self.prefetch = PagePrefetch::default();
        if let Some(model) = self.model.as_mut() {
            model.cancel();
        }
        self.model = None;
        self.selected = None;
        self.authorization = None;
        self.offset = 0.0;
        self.offsets.clear();
        self.reset_position(gpui::px(0.0));
    }

    pub(super) fn cancel_prefetch(&mut self) {
        self.warming = None;
        self.prefetch.stop();
    }

    /// Put the real virtual list back at the top. The scroll handle and its easing outlive
    /// any one model, so a replaced list must not inherit the previous list's offset.
    fn reset_position(&mut self, offset: gpui::Pixels) {
        self.selected = None;
        self.cancel_scroll();
        self.motion
            .set_offset(gpui::point(gpui::px(0.0), gpui::px(0.0)));
        self.pending_offset = Some(offset);
    }
}

impl RepositoryPage {
    fn go_to_pull_page(&mut self, target: usize, cx: &mut Context<Self>) {
        if self.tab != RepositoryTab::PullRequests
            || (self.pulls.busy() && !self.pulls.historical())
            || !self.pulls.current()
        {
            return;
        }
        if self.settle_pull_denial(cx) {
            return;
        }
        let Some(model) = self.pulls.model.as_mut() else {
            return;
        };
        if !model.history.allows(target) {
            return;
        }
        let current = model.history.current();
        if model.select_known(target) {
            let offset = self.pulls.list_scroll.0.borrow().base_handle.offset().y;
            self.pulls.offsets.insert(current, offset);
            self.pulls.reset_position(
                self.pulls
                    .offsets
                    .get(&target)
                    .copied()
                    .unwrap_or(gpui::px(0.0)),
            );
            self.plan_pull_prefetch(cx);
            cx.notify();
        } else {
            let cursor = self
                .pulls
                .prefetch
                .get(target)
                .map(|page| page.cursor.clone())
                .or_else(|| {
                    self.pulls
                        .warming
                        .as_ref()
                        .filter(|warm| warm.request.page() as usize == target)
                        .and_then(|warm| warm.request.cursor().cloned())
                });
            let request = match cursor {
                Some(cursor) => model.begin_cursor(cursor),
                None => model.begin_page(target),
            };
            if let Some(request) = request {
                self.spawn_pulls(request, false, cx);
            }
        }
    }
    pub(super) fn pulls_model(&self) -> Option<&PullListModel> {
        self.pulls.model.as_ref()
    }

    /// The list's failed read as `(retry the first page, readable reason)`. A continuation
    /// failure retries that page; a first-page failure restarts the list.
    pub(super) fn pulls_failed(&self) -> Option<(bool, String)> {
        let model = self.pulls.model.as_ref()?;
        let error = model.error()?;
        Some((
            model.failed_mode() == Some(PullRequestMode::Replace),
            error.page_error().title,
        ))
    }

    /// Whether the displayed rows are a bounded stored prefix rather than a verified read.
    pub(super) fn pulls_historical(&self) -> bool {
        self.pulls.historical()
    }

    /// Reconcile the tab with the repository this page is displaying.
    pub(super) fn sync_pulls(&mut self, cx: &mut Context<Self>) {
        let Some(identity) = self.details().map(|details| details.identity.clone()) else {
            return;
        };
        if self
            .pulls
            .model
            .as_ref()
            .is_some_and(|model| model.identity().id() != identity.id())
        {
            let filter = self.pulls.filter;
            self.pulls.clear();
            self.pulls.filter = filter;
        }
        if self.tab == RepositoryTab::PullRequests
            && !self.numbered_prefetch_suspended
            && !self.history.open
            && !self.pulls.busy()
        {
            match self.pulls.model.as_ref() {
                None => self.request_pulls(true, cx),
                Some(model) if model.can_reopen_page(model.history.current()) => {
                    self.go_to_pull_page(model.history.current(), cx);
                }
                Some(model) if !model.loaded() && model.error().is_none() => {
                    self.request_pulls(true, cx);
                }
                Some(_) => {}
            }
        }
    }

    pub(super) fn request_pulls(&mut self, first: bool, cx: &mut Context<Self>) {
        if self.tab != RepositoryTab::PullRequests
            || self.pulls.busy()
            || !self.cache_allowed()
            || self.settle_pull_denial(cx)
        {
            return;
        }
        if first {
            // A replacement may answer with a different list; an index from the old one cannot
            // be trusted until the reply arrives.
            self.pulls.selected = None;
        }
        let Some(identity) = self.details().map(|details| details.identity.clone()) else {
            return;
        };
        let Some(context) = self.context.clone() else {
            return;
        };
        let Ok(session) = self
            .services
            .accounts
            .repo_service()
            .pull_list_session(identity.clone())
        else {
            return;
        };
        if session.context() != &context || !session.verify() {
            return;
        }
        // The persistent first page must belong to the same captured context. A cache
        // binding without a current authorization token displays no cached rows; fail closed
        // exactly like the repository Issues tab.
        let cached = self.cache_binding.clone().and_then(|binding| {
            let page = self.services.accounts.page_session().ok()?;
            if page.context() != &context || !page.verify() {
                return None;
            }
            let (store, scope) = binding.into_parts();
            CachedPageReadSession::new(page, store, scope).ok()
        });
        let authorization = if self.cache_binding.is_some() {
            let authorization = self.current_authorization(identity.id());
            if authorization.is_none() {
                return;
            }
            authorization
        } else {
            None
        };
        let filter = self.pulls.filter;
        // Reuse the model only when it belongs to this same account context and repository;
        // otherwise the rows it holds were read under another authorization.
        let mut model = match self.pulls.model.take() {
            Some(model)
                if model.context() == &context
                    && model.identity().id() == identity.id()
                    && model.online_access_current() =>
            {
                model
            }
            _ => PullListModel::new(session, filter).with_limits(self.pulls.limits.clone()),
        };
        model.set_cache(cached.clone());
        let mode = if first {
            PullRequestMode::Replace
        } else {
            PullRequestMode::Append
        };
        // Restore stored content only into an empty list, before its network result. A refresh
        // of rows already on screen keeps them until the answer arrives.
        let restore = mode == PullRequestMode::Replace && model.can_restore_cache();
        let Some(request) = model.begin(mode) else {
            self.pulls.model = Some(model);
            return;
        };
        self.pulls.authorization = authorization;
        self.pulls.model = Some(model);
        self.spawn_pulls(request, restore, cx);
    }

    /// Retry the read that failed. The model owns the decision: a failed continuation
    /// continues from its own cursor instead of restarting the list.
    pub(super) fn retry_pulls(&mut self, cx: &mut Context<Self>) {
        if self.settle_pull_denial(cx) {
            return;
        }
        let request = self
            .pulls
            .model
            .as_mut()
            .filter(|model| model.online_access_current())
            .and_then(PullListModel::retry);
        match request {
            Some(request) => self.spawn_pulls(request, false, cx),
            None => self.request_pulls(true, cx),
        }
    }

    /// Run one model request on the background executor and keep it until drained.
    ///
    /// A replacement of an empty list also starts the stored first-page read. Both tasks run
    /// beside each other: local storage can paint the rows while the network request is still
    /// pending, and it can settle after that request failed.
    fn spawn_pulls(&mut self, request: PullListRequest, restore: bool, cx: &mut Context<Self>) {
        if request.page() == 1 {
            self.pulls.cancel_prefetch();
            self.pulls.prefetch = PagePrefetch::default();
        } else if let Some(page) = self.pulls.prefetch.take(request.page() as usize)
            && Some(&page.cursor) == request.cursor()
        {
            self.apply_pull_page(&request, Ok(page.reply), page.read_order, true, cx);
            return;
        } else if self.pulls.warming.as_ref().is_some_and(|warm| {
            warm.request.cursor() == request.cursor()
                && self
                    .pulls
                    .model
                    .as_ref()
                    .is_some_and(|model| model.accepts_delivery(&warm.request, true))
        }) {
            let mut warm = self.pulls.warming.take().unwrap();
            match warm.try_result().unwrap() {
                Err(TryRecvError::Empty) => {
                    warm.promoted = Some(request);
                    self.pulls.request = Some(warm);
                    cx.notify();
                    return;
                }
                Ok(Ok(reply)) if reply.reusable => {
                    self.apply_pull_page(&request, Ok(reply), warm.read_order, true, cx);
                    return;
                }
                Ok(Err(error)) if error.access_failure() => {
                    self.apply_pull_page(&request, Err(error), warm.read_order, true, cx);
                    return;
                }
                _ => self.pulls.cancel_prefetch(),
            }
        } else {
            self.pulls.cancel_prefetch();
        }
        let Some((read_order, results)) = self.start_pull_read(&request, cx) else {
            return;
        };
        let restore = restore.then(|| {
            let (send, receive) = mpsc::channel();
            let task = request.clone();
            let _ = self.services.executor.handle().spawn(async move {
                // The restored rows travel with the generation they were stored under. The
                // replacement's new generation must not relabel them, or a later continuation
                // would be attached to a first page it never belonged to.
                let page = task.restore().await;
                let _ = send.send(page);
            });
            receive
        });
        self.pulls.request = Some(PullsRequest {
            request,
            from_toolbar: self.pull_read_from_toolbar(),
            read_order,
            results: Some(results),
            delivered: None,
            promoted: None,
            restore,
        });
        cx.notify();
    }

    fn start_pull_read(
        &mut self,
        request: &PullListRequest,
        cx: &mut Context<Self>,
    ) -> Option<(u64, Receiver<PullReadReply>)> {
        if self.withdraw_rejected_online_pulls(cx) {
            return None;
        }
        self.pulls.read_order = self
            .pulls
            .read_order
            .checked_add(1)
            .expect("pull read order overflow");
        let task = request.clone();
        let (send, results) = mpsc::channel();
        let _ = self.services.executor.handle().spawn(async move {
            let _ = send.send(task.read().await);
        });
        Some((self.pulls.read_order, results))
    }

    pub(super) fn plan_pull_prefetch(&mut self, cx: &mut Context<Self>) {
        let Some(model) = self.pulls.model.as_ref() else {
            return;
        };
        self.pulls
            .prefetch
            .plan(model.history.current(), model.verified_end());
        if self
            .pulls
            .warming
            .as_ref()
            .is_some_and(|warm| !self.pulls.prefetch.wants(warm.request.page() as usize))
        {
            self.pulls.warming = None;
        }
        self.prefetch_pull_next(cx);
    }

    fn prefetch_pull_next(&mut self, cx: &mut Context<Self>) {
        let Some(model) = self.pulls.model.as_ref() else {
            return;
        };
        if !self.active
            || self.numbered_prefetch_suspended
            || self.history.open
            || self.tab != RepositoryTab::PullRequests
            || !self.pulls.current()
            || self.pulls.busy()
            || self.pulls.warming.is_some()
            || model.is_historical()
            || model.error().is_some()
        {
            return;
        }
        let Some((_, cursor)) = self.pulls.prefetch.next(|prefetch, page| {
            if model.history.contains(page) {
                return None;
            }
            model.page_cursor(page).or_else(|| {
                prefetch
                    .get(page - 1)
                    .and_then(|previous| previous.reply.page.next.clone())
            })
        }) else {
            return;
        };
        let request = model.prefetch(cursor);
        let Some((read_order, results)) = self.start_pull_read(&request, cx) else {
            return;
        };
        self.pulls.warming = Some(PullsRequest {
            from_toolbar: false,
            results: Some(results),
            read_order,
            delivered: None,
            request,
            promoted: None,
            restore: None,
        });
    }

    fn drain_pull_prefetch(&mut self, cx: &mut Context<Self>) {
        if !self.pulls.current()
            || self.tab != RepositoryTab::PullRequests
            || !self.active
            || self.numbered_prefetch_suspended
            || self.history.open
        {
            self.pulls.cancel_prefetch();
            return;
        }
        if let Some(warm) = &mut self.pulls.warming {
            let result = warm.try_result().unwrap();
            if matches!(result, Err(TryRecvError::Empty)) {
                return;
            }
            let warm = self.pulls.warming.take().unwrap();
            if self.withdraw_rejected_online_pulls(cx) {
                return;
            }
            if !self
                .pulls
                .model
                .as_ref()
                .is_some_and(|model| model.accepts_delivery(&warm.request, true))
            {
                self.pulls.cancel_prefetch();
                return;
            }
            match result {
                Ok(Ok(reply))
                    if reply.reusable
                        && reply.page.page == warm.request.page()
                        && !reply.page.pulls.is_empty()
                        && reply.page.completeness == Completeness::Complete
                        && self
                            .pulls
                            .model
                            .as_ref()
                            .is_some_and(|model| reply.page.query == model.query()) =>
                {
                    self.pulls.prefetch.insert(
                        reply.page.page as usize,
                        PrefetchedPullPage {
                            cursor: warm.request.cursor().unwrap().clone(),
                            read_order: warm.read_order,
                            reply,
                        },
                    );
                }
                Ok(Err(error)) if error.access_failure() => self.deny_pull_access(error, cx),
                _ => self.pulls.prefetch.stop(),
            }
        }
        self.prefetch_pull_next(cx);
    }

    fn withdraw_rejected_online_pulls(&mut self, cx: &mut Context<Self>) -> bool {
        if self.pulls.current()
            && self.pulls.model.as_ref().is_some_and(|model| {
                (model.loaded() || model.busy().is_some()) && !model.online_access_current()
            })
        {
            self.deny_pull_access(PullListError::Read(GitHubError::Unauthorized.into()), cx);
            return true;
        }
        false
    }

    pub(super) fn settle_pull_denial(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.pulls.current() {
            return false;
        }
        if self.withdraw_rejected_online_pulls(cx) {
            return true;
        }
        let Some(model) = &self.pulls.model else {
            return false;
        };
        let denial = self
            .pulls
            .request
            .iter_mut()
            .map(|pending| (pending, false))
            .chain(self.pulls.warming.iter_mut().map(|pending| (pending, true)))
            .filter(|(pending, speculative)| {
                model.accepts_delivery(
                    pending.promoted.as_ref().unwrap_or(&pending.request),
                    *speculative,
                )
            })
            .find_map(|(pending, _)| {
                queued_denial(
                    pending.results.as_ref(),
                    &mut pending.delivered,
                    PullListError::access_failure,
                )
            });
        if let Some(error) = denial {
            self.deny_pull_access(error, cx);
            return true;
        }
        false
    }

    fn deny_pull_access(&mut self, error: PullListError, cx: &mut Context<Self>) {
        self.pulls.request = None;
        if let Some(model) = self.pulls.model.as_mut() {
            model.deny_access(error);
        }
        self.pulls.cancel_prefetch();
        self.pulls.prefetch = PagePrefetch::default();
        self.pulls.offsets.clear();
        self.pulls.reset_position(gpui::px(0.0));
        cx.notify();
    }

    pub(super) fn drain_pulls(&mut self, cx: &mut Context<Self>) {
        if self.settle_pull_denial(cx) {
            return;
        }
        self.sync_pulls(cx);
        let Some(mut pending) = self.pulls.request.take() else {
            self.drain_pull_prefetch(cx);
            return;
        };
        if !Self::authorization_current(&self.pulls.authorization) || !self.pulls.current() {
            self.pulls.clear();
            cx.notify();
            return;
        }
        // A stored first page may paint the list before the network answers, and may settle
        // after that answer failed. It is applied only while the replacement that issued it
        // still owns the list, so it can never join pages of another first-page generation.
        if let Some(restore) = &pending.restore {
            match restore.try_recv() {
                Ok(page) => {
                    pending.restore = None;
                    if let Some((pages, collection)) = page
                        && let Some(model) = self.pulls.model.as_mut()
                        && model.apply_cached(&pending.request, pages, collection)
                    {
                        cx.notify();
                    }
                }
                Err(TryRecvError::Disconnected) => pending.restore = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        let result = match pending.try_result() {
            // The network answer was already consumed; wait only for a slower stored read.
            None => None,
            Some(Ok(message)) => {
                pending.results = None;
                Some(message)
            }
            Some(Err(TryRecvError::Disconnected)) => {
                pending.results = None;
                Some(Err(PullListError::Read(RepositoryError::GitHub(
                    GitHubError::Network {
                        message: "pull request list worker closed".into(),
                    },
                ))))
            }
            Some(Err(TryRecvError::Empty)) => None,
        };
        if let Some(result) = result {
            if result.is_ok() || result.as_ref().is_err_and(|error| error.access_failure()) {
                pending.restore = None;
            }
            self.apply_pull_page(
                pending.promoted.as_ref().unwrap_or(&pending.request),
                result,
                pending.read_order,
                pending.promoted.is_some(),
                cx,
            );
        }
        if pending.results.is_some() || pending.restore.is_some() {
            self.pulls.request = Some(pending);
        }
    }

    fn apply_pull_page(
        &mut self,
        request: &PullListRequest,
        result: Result<PullPageRead, PullListError>,
        read_order: u64,
        prefetched: bool,
        cx: &mut Context<Self>,
    ) {
        if self.withdraw_rejected_online_pulls(cx) {
            return;
        }
        let Some(model) = self.pulls.model.as_mut() else {
            return;
        };
        let success = result.is_ok();
        let persisted = result.as_ref().is_ok_and(|reply| reply.persisted);
        let was_denied = result.as_ref().is_err_and(|error| error.access_failure());
        let previous = model.history.current();
        let reusable = result.as_ref().is_ok_and(|reply| reply.reusable);
        let result = result.map(|reply| reply.page);
        let applied = model.finish_read(request, result, read_order, prefetched, reusable);
        if applied == PullFinish::Rejected && !model.verify() {
            let filter = model.filter();
            self.pulls.clear();
            self.pulls.filter = filter;
            return;
        }
        if applied == PullFinish::Applied && was_denied {
            self.pulls.cancel_prefetch();
            self.pulls.prefetch = PagePrefetch::default();
            self.pulls.offsets.clear();
            self.pulls.reset_position(gpui::px(0.0));
            cx.notify();
            return;
        }
        if applied == PullFinish::Applied && success {
            if self.numbered_prefetch_suspended
                || self.history.open
                || self.tab != RepositoryTab::PullRequests
            {
                model.expire_transient();
            }
            if persisted && let Some(visit) = request.accept_visit() {
                self.services.executor.submit_cache_write(visit);
            }
            self.pulls.prefetch.set_end(model.verified_end());
            if request.page() == 1 {
                self.pulls.offsets.clear();
            } else {
                let offset = self.pulls.list_scroll.0.borrow().base_handle.offset().y;
                self.pulls.offsets.insert(previous, offset);
            }
            self.pulls.reset_position(gpui::px(0.0));
            self.plan_pull_prefetch(cx);
        }
        cx.notify();
    }

    pub(super) fn filter_pulls(&mut self, filter: PullFilter, cx: &mut Context<Self>) {
        self.pulls.filter = filter;
        // The old rows are about to be replaced; their selection must not survive.
        self.pulls.selected = None;
        if self.tab != RepositoryTab::PullRequests {
            return;
        }
        if self
            .pulls
            .model
            .as_ref()
            .is_some_and(|model| model.filter() == filter)
        {
            return;
        }
        self.settle_pull_denial(cx);
        // A different filter is a new list: the model drops rows, cursor, position and the
        // failed page, then issues its own replacement request.
        let request = self
            .pulls
            .model
            .as_mut()
            .filter(|model| model.online_access_current())
            .and_then(|model| model.select_filter(filter));
        match request {
            Some(request) => {
                // A filter change always starts an empty replacement list, so a stored first
                // page of the new filter may paint before the network answers.
                let restore = self
                    .pulls
                    .model
                    .as_ref()
                    .is_some_and(PullListModel::can_restore_cache);
                self.spawn_pulls(request, restore, cx)
            }
            None => {
                self.pulls.clear();
                self.pulls.filter = filter;
                self.sync_pulls(cx);
            }
        }
        cx.notify();
    }

    fn live_pull_index(
        &mut self,
        filter: PullFilter,
        number: u64,
        cx: &mut Context<Self>,
    ) -> Option<usize> {
        self.check_authorization(cx);
        if !self.active
            || self.history.open
            || self.numbered_prefetch_suspended
            || self.tab != RepositoryTab::PullRequests
            || self.settle_pull_denial(cx)
        {
            return None;
        }
        let model = self.pulls_model()?;
        if model.filter() != filter
            || !self.pulls.current()
            || self
                .details()
                .is_none_or(|details| &details.identity != model.identity())
        {
            return None;
        }
        model
            .history
            .range()
            .find(|&index| model.rows()[index].number == number)
    }

    fn pull_author_action(
        &self,
        filter: PullFilter,
        item: &PullSummary,
        cx: &Context<Self>,
    ) -> Option<RowAction> {
        item.metadata.author_login()?;
        self.on_action.as_ref()?;
        let number = item.number;
        let context = self.context.clone()?;
        let generation = self.generation;
        let weak = cx.weak_entity();
        Some(Rc::new(move |window, cx| {
            let _ = weak.update(cx, |page, cx| {
                let Some(index) = page.live_pull_index(filter, number, cx) else {
                    return;
                };
                if page.generation != generation || page.context.as_ref() != Some(&context) {
                    return;
                }
                let model = page.pulls_model().unwrap();
                let Some(login) = model.rows()[index]
                    .metadata
                    .author_login()
                    .map(str::to_owned)
                else {
                    return;
                };
                page.emit(
                    PageAction::OpenWorkItemAuthor {
                        context: context.clone(),
                        login,
                    },
                    window,
                    cx,
                );
            });
        }))
    }

    pub(super) fn open_pull(
        &mut self,
        filter: PullFilter,
        number: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self.live_pull_index(filter, number, cx) else {
            return;
        };
        let locator = self.pulls_model().unwrap().identity().locator().clone();
        let Some(context) = self.context.clone() else {
            return;
        };
        self.pulls.selected = Some(index);
        self.remember_pull_position();
        self.pulls.focus.focus(window, cx);
        self.emit(
            PageAction::OpenPullRequest {
                context,
                locator,
                number,
            },
            window,
            cx,
        );
        cx.notify();
    }

    /// Record the row and offset the list sits at so leaving the tab keeps the position.
    fn remember_pull_position(&mut self) {
        let Some(model) = self.pulls.model.as_mut() else {
            return;
        };
        let visible = model.history.range();
        if visible.is_empty() {
            return;
        }
        let offset: f32 = self
            .pulls
            .list_scroll
            .0
            .borrow()
            .base_handle
            .offset()
            .y
            .into();
        self.pulls.offset = offset;
        let index = ((-offset / WORK_ITEM_ROW_HEIGHT).max(0.0) as usize).min(visible.len() - 1);
        let pull_id = model.rows()[visible.start + index].id;
        model.remember_scroll(PullScrollAnchor { pull_id, offset });
    }

    /// Stop numbered background work and release active-only rows when leaving the tab.
    pub(super) fn suspend_pull_pages(&mut self, cx: &mut Context<Self>) {
        self.settle_pull_denial(cx);
        self.pulls.cancel_prefetch();
        self.pulls.cancel_scroll();
        self.remember_pull_position();
        if let Some(model) = self.pulls.model.as_mut() {
            model.expire_transient();
        }
    }
}
