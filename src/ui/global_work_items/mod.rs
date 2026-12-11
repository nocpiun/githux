//! Reusable controller-backed global Issues / Pull Requests view.
//! Construction/activation starts the initial read; rendering never requests.
// Mounted by the Shell through `ui::global_work_items`; the standalone preview also compiles it.
// Preview/test-only APIs (`set_now`, `rebind`) remain for the developer preview.
#![allow(dead_code)]
pub mod controller;
mod presentation;
mod rows;
// Transitional consumer of Home's pure formatter: the same source file, no
// second parser. Notifications is extracting a shared helper; this path will
// be replaced by that committed module when it lands.
#[cfg(test)]
mod tests;
#[cfg(test)]
#[path = "../home/time.rs"]
mod time;

use crate::ui::scroll::{self, Bars, Motion};
use crate::ui::work_list_pager::{self, PagerOptions};
use crate::{
    data::{RepoService, RepositoryReadContext, work_items::work_items_access_limited},
    domain::work_item::*,
    github::work_items::WorkItemLimits,
    network::{executor::BackgroundExecutor, page_prefetch::PagePrefetch},
};
use controller::{Controller, Request, RequestMode};
use ely_core::{
    buttons::{Button, IconButton},
    motion::Spinner,
    primitives::{Icon, IconName, Tooltip},
    theme::{ActiveTheme, ControlSize, IconSize, TextSize},
};
use gpui::{
    AnyElement, App, Context, FocusHandle, Focusable, KeyDownEvent, ListAlignment, ListState,
    Render, Subscription, Task, Window, div, prelude::*, px,
};
use std::{
    pin::Pin,
    rc::Rc,
    sync::Arc,
    task::{Context as PollContext, Poll, Waker},
    time::{Duration, Instant, SystemTime},
};

/// The host checks its workspace/tab incarnation when consuming navigation.
/// Account ownership is captured at the time the repository link is rendered.
#[derive(Clone, Debug)]
pub struct RepositoryNavigation {
    pub context: crate::data::RepositoryReadContext,
    pub repository: WorkRepository,
}
pub type OnRepository = Rc<dyn Fn(RepositoryNavigation, &mut Window, &mut App)>;
pub type OnAuthor = Rc<dyn Fn(RepositoryReadContext, String, &mut Window, &mut App)>;

/// Detail navigation emitted when the user activates a row's title. The kind is the view's own
/// fixed [`WorkItemKind`]; the repository and number come from the activated row, never from the
/// title text. The host decides which internal route the kind owns.
#[derive(Clone, Debug)]
pub struct WorkItemNavigation {
    pub context: crate::data::RepositoryReadContext,
    pub repository: WorkRepository,
    pub number: u64,
}
pub type OnOpen = Rc<dyn Fn(WorkItemNavigation, &mut Window, &mut App)>;

pub struct WorkItemsView {
    pub controller: Controller,
    repos: RepoService,
    executor: Arc<BackgroundExecutor>,
    limits: WorkItemLimits,
    receiver: Option<Task<()>>,
    /// Ready pages are stored with the range revision they were read under, so a reply that
    /// predates a newer confirmed range can only supply rows.
    prefetch: PagePrefetch<(WorkItemCursor, WorkItemPage, u64)>,
    warming: Option<Request>,
    prefetch_receiver: Option<Task<()>>,
    promoted: Option<Request>,
    offsets: std::collections::HashMap<usize, gpui::ListOffset>,
    content_insets: scroll::ListInsets,
    focus: FocusHandle,
    list: ListState,
    motion: Motion<scroll::InsetListTarget>,
    bars: Bars,
    selected: Option<u64>,
    pending_reveal: Option<usize>,
    clock: Instant,
    active: bool,
    shell_refresh: bool,
    now: SystemTime,
    fixed_now: bool,
    time_task: Option<Task<()>>,
    /// Cheap in-memory generation check so an idle list retires its rows when another reader
    /// records a credential rejection.
    access_task: Option<Task<()>>,
    /// Whether the watcher loop is still running. A finished loop must be startable again.
    access_watching: bool,
    on_repository: Option<OnRepository>,
    on_author: Option<OnAuthor>,
    on_open: Option<OnOpen>,
    _activation: Subscription,
    _visibility: Subscription,
}
impl WorkItemsView {
    pub fn new(
        repos: RepoService,
        executor: Arc<BackgroundExecutor>,
        kind: WorkItemKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<Self, WorkItemError> {
        let session = repos.work_item_session()?;
        let content_insets = scroll::ListInsets::default();
        let list = ListState::new(0, ListAlignment::Top, px(rows::ROW_HEIGHT));
        let activation = cx.observe_window_activation(window, |view, _, cx| {
            scroll::cancel_region(&mut view.bars, &view.motion);
            cx.notify();
        });
        let visibility = cx.observe_window_visibility(window, |view, visibility, _, cx| {
            if !visibility.is_visible() {
                view.cancel_activity();
            }
            cx.notify();
        });
        let mut view = Self {
            controller: Controller::new(session, kind),
            repos,
            executor,
            limits: WorkItemLimits::default(),
            receiver: None,
            prefetch: PagePrefetch::default(),
            warming: None,
            prefetch_receiver: None,
            promoted: None,
            offsets: Default::default(),
            content_insets: content_insets.clone(),
            focus: cx.focus_handle().tab_stop(true),
            motion: Motion::new(scroll::InsetListTarget::new(list.clone(), content_insets)),
            list,
            bars: Bars::new(),
            selected: None,
            pending_reveal: None,
            clock: Instant::now(),
            active: true,
            shell_refresh: false,
            now: SystemTime::now(),
            fixed_now: false,
            time_task: None,
            access_task: None,
            access_watching: false,
            on_repository: None,
            on_author: None,
            on_open: None,
            _activation: activation,
            _visibility: visibility,
        };
        view.request(RequestMode::Replace, cx);
        Ok(view)
    }

    /// Deterministic test/preview assembly with an already-owned controller.
    /// It deliberately performs no request until the caller applies one.
    #[cfg(test)]
    pub(crate) fn with_controller(
        controller: Controller,
        repos: RepoService,
        executor: Arc<BackgroundExecutor>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let count = controller.history.range().len();
        let content_insets = scroll::ListInsets::default();
        let list = ListState::new(count, ListAlignment::Top, px(rows::ROW_HEIGHT));
        let activation = cx.observe_window_activation(window, |view, _, cx| {
            scroll::cancel_region(&mut view.bars, &view.motion);
            cx.notify();
        });
        let visibility = cx.observe_window_visibility(window, |view, visibility, _, cx| {
            if !visibility.is_visible() {
                view.cancel_activity();
            }
            cx.notify();
        });
        Self {
            shell_refresh: false,
            controller,
            repos,
            executor,
            limits: WorkItemLimits::default(),
            receiver: None,
            prefetch: PagePrefetch::default(),
            warming: None,
            prefetch_receiver: None,
            promoted: None,
            offsets: Default::default(),
            content_insets: content_insets.clone(),
            focus: cx.focus_handle().tab_stop(true),
            motion: Motion::new(scroll::InsetListTarget::new(list.clone(), content_insets)),
            list,
            bars: Bars::new(),
            selected: None,
            pending_reveal: None,
            clock: Instant::now(),
            active: true,
            now: SystemTime::now(),
            fixed_now: false,
            time_task: None,
            access_task: None,
            access_watching: false,
            on_repository: None,
            on_author: None,
            on_open: None,
            _activation: activation,
            _visibility: visibility,
        }
    }
    pub fn on_repository(&mut self, callback: OnRepository) {
        self.on_repository = Some(callback);
    }

    pub fn on_author(&mut self, callback: OnAuthor) {
        self.on_author = Some(callback);
    }

    /// Detail navigation for rows of this view's kind. Issue and Pull Request lists each own one
    /// destination; a preview that never installs a callback keeps plain, non-interactive titles.
    pub fn on_open(&mut self, callback: OnOpen) {
        self.on_open = Some(callback);
    }

    pub fn kind(&self) -> WorkItemKind {
        self.controller.query.kind
    }

    pub fn controller_is_current(&self) -> bool {
        self.controller.current() && self.controller.can_publish()
    }

    pub fn is_refreshing(&self) -> bool {
        self.controller.busy.is_some() && self.controller.current()
    }

    pub(crate) fn is_loading_page(&self) -> bool {
        self.controller.busy == Some(RequestMode::Append) && self.controller.current()
    }

    /// Triggers a replacement refresh if the page is active, current and idle, preserving
    /// displayed rows until the new page settles. Duplicate triggers while busy are ignored.
    pub fn refresh(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.active || self.controller.busy.is_some() || !self.verify_access(cx) {
            return false;
        }
        self.request(RequestMode::Replace, cx);
        self.controller.busy.is_some()
    }
    /// Call when retained tabs leave the foreground. Cancellation invalidates
    /// successes and errors; reentry loads only when no snapshot was obtained.
    pub(crate) fn use_shell_refresh(&mut self) {
        self.shell_refresh = true;
    }

    pub fn set_active(&mut self, active: bool, cx: &mut Context<Self>) {
        let opened = active && !self.active;
        self.active = active;
        if !active {
            self.shutdown_activity();
        } else if !self.verify_access(cx) {
            // A rejected credential must not reopen retained rows on reentry.
        } else if !self.controller.loaded {
            self.request(RequestMode::Replace, cx);
        } else if opened {
            let current = self.controller.history.current();
            if self.controller.history.is_expired(current) {
                self.go_to_page(current, cx);
            } else {
                self.plan_prefetch(cx);
            }
        }
        cx.notify();
    }
    fn shutdown_activity(&mut self) {
        self.controller.cancel();
        if self.controller.expire_transient() {
            self.offsets.insert(
                self.controller.history.current(),
                self.list.logical_scroll_top(),
            );
        }
        self.cancel_prefetch();
        self.receiver = None;
        self.time_task = None;
        // The watcher exits on the next inactive tick, so a stored handle would be a finished
        // task after resume and would never restart. Drop it with the activity it watched.
        self.access_task = None;
        self.access_watching = false;
        scroll::cancel_region(&mut self.bars, &self.motion);
    }

    fn cancel_activity(&mut self) {
        self.time_task = None;
        self.access_task = None;
        self.access_watching = false;
        scroll::cancel_region(&mut self.bars, &self.motion);
    }

    /// Inject a fixed wall clock for previews/tests. `None` resumes real time.
    pub fn set_now(&mut self, now: Option<SystemTime>, cx: &mut Context<Self>) {
        self.fixed_now = now.is_some();
        self.now = now.unwrap_or_else(SystemTime::now);
        self.time_task = None;
        cx.notify();
    }

    fn sync_time_task(&mut self, window: &Window, cx: &mut Context<Self>) {
        if !self.active || !window.is_window_active() || !window.is_visible() {
            self.cancel_activity();
            return;
        }
        if self.fixed_now || self.controller.rows.is_empty() {
            self.time_task = None;
        } else if self.time_task.is_none() {
            self.now = SystemTime::now();
            self.time_task = Some(cx.spawn(async |this, cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_secs(30))
                        .await;
                    if this
                        .update(cx, |view, cx| {
                            view.now = SystemTime::now();
                            cx.notify();
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            }));
        }
    }

    /// A sibling reader can record a credential rejection while this list is idle. The
    /// account-wide generation is an in-memory value, so a cheap tick retires the rows and pager
    /// without waiting for the user to trigger another render.
    fn sync_access_task(&mut self, cx: &mut Context<Self>) {
        let content = self.controller.loaded
            || !self.controller.rows.is_empty()
            || self.controller.busy.is_some();
        if !self.active || !content {
            self.access_task = None;
            self.access_watching = false;
            return;
        }
        if self.access_watching {
            return;
        }
        self.access_watching = true;
        self.access_task = Some(cx.spawn(async |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(250))
                    .await;
                let alive = this
                    .update(cx, |view, cx| {
                        if !view.active {
                            return false;
                        }
                        if !view.controller.can_publish() {
                            view.verify_access(cx);
                        }
                        let content = view.controller.loaded
                            || !view.controller.rows.is_empty()
                            || view.controller.busy.is_some();
                        if !content {
                            view.access_watching = false;
                        }
                        content
                    })
                    .unwrap_or(false);
                if !alive {
                    break;
                }
            }
        }));
    }

    /// Use on account/auth changes, including A -> B -> A. No old rows survive.
    pub fn rebind(&mut self, cx: &mut Context<Self>) -> Result<(), WorkItemError> {
        let session = self.repos.work_item_session();
        self.controller.cancel();
        self.cancel_prefetch();
        self.prefetch = PagePrefetch::default();
        self.receiver = None;
        self.controller.rows.clear();
        self.controller.clear_pages();
        self.offsets.clear();
        self.controller.loaded = false;
        self.controller.partial.clear();
        self.controller.error = None;
        self.controller.failed_mode = None;
        self.controller.total_count = None;
        self.reset_list();
        cx.notify();
        let session = session?;
        self.controller.rebind(session);
        if self.active {
            self.request(RequestMode::Replace, cx);
        }
        cx.notify();
        Ok(())
    }
    pub fn filter(
        &mut self,
        kind: WorkItemKind,
        relation: Relation,
        state: StateFilter,
        cx: &mut Context<Self>,
    ) {
        if !self.active || !self.verify_access(cx) {
            return;
        }
        if let Some(request) = self.controller.filter(kind, relation, state) {
            self.offsets.clear();
            self.reset_list();
            self.dispatch(request, cx);
        }
    }
    fn reset_list(&mut self) {
        scroll::cancel_region(&mut self.bars, &self.motion);
        self.selected = None;
        self.pending_reveal = None;
        self.list = ListState::new(0, ListAlignment::Top, px(rows::ROW_HEIGHT));
        self.content_insets = scroll::ListInsets::default();
        self.motion = Motion::new(scroll::InsetListTarget::new(
            self.list.clone(),
            self.content_insets.clone(),
        ));
    }
    fn request(&mut self, mode: RequestMode, cx: &mut Context<Self>) {
        if !self.active || !self.verify_access(cx) {
            return;
        }
        if let Some(request) = self.controller.begin(mode) {
            self.dispatch(request, cx);
        }
    }
    fn dispatch(&mut self, request: Request, cx: &mut Context<Self>) {
        if !self.verify_access(cx) {
            return;
        }
        self.receiver = None;
        if request.page() == 1 {
            self.cancel_prefetch();
            self.prefetch = PagePrefetch::default();
        } else if self.warming.as_ref().is_some_and(|warm| {
            warm.cursor == request.cursor
                && !warm.complete_no_store()
                && warm.range_revision == self.controller.range_revision()
        }) {
            self.promoted = Some(request);
            cx.notify();
            return;
        } else if let Some((_, page, revision)) = self
            .prefetch
            .get(request.page())
            .filter(|(cursor, ..)| Some(cursor) == request.cursor.as_ref())
            .filter(|(.., revision)| *revision == self.controller.range_revision())
            .cloned()
        {
            self.prefetch.take(request.page());
            let mut request = request;
            request.range_revision = revision;
            self.apply_result(&request, Ok(page), cx);
            return;
        } else {
            self.cancel_prefetch();
        }
        let worker_request = request.clone();
        let limits = self.limits.clone();
        let (send, receive) = tokio::sync::oneshot::channel();
        let spawned = self.executor.handle().spawn(async move {
            let result = worker_request.execute(&limits).await;
            let _ = send.send(result);
        });
        if spawned.is_err() {
            self.controller.finish(
                &request,
                Err(crate::domain::error::GitHubError::Network {
                    message: "request executor unavailable".into(),
                }
                .into()),
            );
            cx.notify();
            return;
        }
        self.receiver = Some(cx.spawn(async move |view, cx| {
            let result = receive.await.unwrap_or_else(|_| {
                Err(crate::domain::error::GitHubError::Network {
                    message: "request worker closed".into(),
                }
                .into())
            });
            let _ = view.update(cx, |view, cx| {
                view.apply_result(&request, result, cx);
            });
        }));
        cx.notify();
    }
    fn apply_result(
        &mut self,
        request: &Request,
        result: Result<WorkItemPage, WorkItemError>,
        cx: &mut Context<Self>,
    ) -> bool {
        let complete = result.as_ref().is_ok_and(|page| {
            page.partial
                .iter()
                .all(|reason| *reason == PartialReason::ResultLimit)
        });
        let restricted = work_items_access_limited(result.as_ref());
        let previous = self.controller.history.current();
        let previous_last = self.controller.last.clone();
        let target = request.page();
        let offset = self
            .controller
            .history
            .is_expired(target)
            .then(|| self.offsets.get(&target).copied())
            .flatten();
        if !self.controller.finish(request, result) {
            return false;
        }
        if !self.controller.can_publish() {
            // The 401 may have arrived from this view or from another reader sharing the account.
            self.verify_access(cx);
            cx.notify();
            return true;
        }
        if restricted || self.controller.last != previous_last {
            self.cancel_prefetch();
            self.prefetch = PagePrefetch::default();
        }
        if self.controller.error.is_none() {
            if complete {
                self.prefetch
                    .observe(request.page(), self.controller.next.is_some());
            }
            if request.mode == RequestMode::Replace {
                self.offsets.clear();
            } else if previous != target {
                self.offsets
                    .insert(previous, self.list.logical_scroll_top());
            }
            self.show_page(offset);
            self.plan_prefetch(cx);
        }
        cx.notify();
        true
    }

    fn cancel_prefetch(&mut self) {
        self.prefetch_receiver = None;
        if let Some(request) = self.warming.take() {
            request.abort();
        }
        self.promoted = None;
        self.prefetch.stop();
    }

    /// Drop every visited row and warmed page once the captured credential generation has been
    /// rejected, whether that rejection was observed here or by another reader. Returns whether
    /// the current access may still be shown and extended.
    fn verify_access(&mut self, cx: &mut Context<Self>) -> bool {
        if self.controller.can_publish() {
            return true;
        }
        self.controller.cancel();
        self.cancel_prefetch();
        self.prefetch = PagePrefetch::default();
        self.receiver = None;
        self.offsets.clear();
        self.controller.withdraw();
        self.reset_list();
        if self.controller.error.is_none() {
            self.controller.error = Some(crate::domain::error::GitHubError::Unauthorized.into());
        }
        cx.notify();
        false
    }

    fn plan_prefetch(&mut self, cx: &mut Context<Self>) {
        if !self.controller.can_publish() {
            self.cancel_prefetch();
            self.prefetch = PagePrefetch::default();
            return;
        }
        // Ready pages from a superseded range must not occupy window slots: the planner would skip
        // them and a click would reject them.
        let revision = self.controller.range_revision();
        let stale: Vec<usize> = self
            .prefetch
            .values()
            .filter(|(.., ready_revision)| *ready_revision != revision)
            .map(|(_, page, _)| page.page as usize)
            .collect();
        for page in stale {
            self.prefetch.take(page);
        }
        let last = self.controller.prefetch_end();
        self.prefetch.plan(self.controller.history.current(), last);
        if self.warming.as_ref().is_some_and(|warm| {
            !self.prefetch.wants(warm.page())
                || warm.range_revision != self.controller.range_revision()
        }) {
            // A request planned under a superseded range, or one the new window no longer needs,
            // must not keep occupying the single speculative slot.
            self.prefetch_receiver = None;
            self.warming.take().unwrap().abort();
        }
        self.prefetch_next(cx);
    }

    fn prefetch_next(&mut self, cx: &mut Context<Self>) {
        if !self.active
            || !self.controller.current()
            || !self.controller.can_publish()
            || self.controller.busy.is_some()
            || self.controller.error.is_some()
            || self
                .controller
                .partial
                .iter()
                .any(|reason| matches!(reason, PartialReason::SsoPartial { .. }))
            || self.warming.is_some()
        {
            return;
        }
        let Some((_, cursor)) = self.prefetch.next(|prefetch, page| {
            if self.controller.history.contains(page) {
                return None;
            }
            self.controller.page_cursor(page).or_else(|| {
                prefetch
                    .get(page - 1)
                    .and_then(|(_, previous, _)| previous.next.clone())
            })
        }) else {
            return;
        };
        let Some(request) = self.controller.prefetch(cursor) else {
            self.prefetch.stop();
            return;
        };
        let worker_request = request.clone();
        let limits = self.limits.clone();
        let Ok(mut worker) = self
            .executor
            .handle()
            .spawn(async move { worker_request.execute(&limits).await })
        else {
            self.prefetch.stop();
            return;
        };
        self.warming = Some(request.clone());
        let timer = cx.background_executor().clone();
        self.prefetch_receiver = Some(cx.spawn(async move |view, cx| {
            // Tokio completion must not wake a GPUI local task from the network thread.
            let result = loop {
                match Pin::new(&mut worker).poll(&mut PollContext::from_waker(Waker::noop())) {
                    Poll::Ready(result) => {
                        break result.unwrap_or_else(|_| {
                            Err(crate::domain::error::GitHubError::Network {
                                message: "request worker closed".into(),
                            }
                            .into())
                        });
                    }
                    Poll::Pending => timer.timer(Duration::from_millis(15)).await,
                }
            };
            let _ = view.update(cx, |view, cx| {
                if request.cancel.is_cancelled() || !view.active || !view.controller.current() {
                    return;
                }
                let restricted = work_items_access_limited(result.as_ref());
                if !view.controller.can_publish() {
                    // The credential was rejected while the speculative reply was in flight.
                    view.verify_access(cx);
                    return;
                }
                view.warming = None;
                view.prefetch_receiver = None;
                if request.range_revision != view.controller.range_revision() {
                    // The speculative reply belongs to a superseded range: discard the reply but
                    // keep the window planned under the current range and continue warming it.
                    view.promoted = None;
                    view.plan_prefetch(cx);
                    return;
                }
                if let Some(mut promoted) = view.promoted.take() {
                    // The promoted read is the warmed one and keeps its own range revision.
                    promoted.range_revision = request.range_revision;
                    view.apply_result(&promoted, result, cx);
                } else if restricted {
                    view.prefetch = PagePrefetch::default();
                } else {
                    match result {
                        Ok(page)
                            if page.reusable
                                && page.query == request.query
                                && page.page as usize == request.page()
                                && !page.items.is_empty()
                                && page
                                    .partial
                                    .iter()
                                    .all(|reason| *reason == PartialReason::ResultLimit) =>
                        {
                            view.prefetch.observe(request.page(), page.next.is_some());
                            view.prefetch.insert(
                                request.page(),
                                (request.cursor.unwrap(), page, request.range_revision),
                            );
                            view.prefetch_next(cx);
                        }
                        _ => view.prefetch.stop(),
                    }
                }
            });
        }));
    }

    fn show_page(&mut self, offset: Option<gpui::ListOffset>) {
        self.reset_list();
        self.list
            .reset_with_uniform_height(self.controller.history.range().len(), px(rows::ROW_HEIGHT));
        if let Some(offset) = offset {
            self.list.scroll_to(offset);
        }
    }
    fn go_to_page(&mut self, page: usize, cx: &mut Context<Self>) {
        if !self.active || self.controller.busy.is_some() || !self.verify_access(cx) {
            return;
        }
        if !self.controller.history.allows(page) {
            return;
        }
        let previous = self.controller.history.current();
        if self.controller.select_known(page) {
            self.offsets
                .insert(previous, self.list.logical_scroll_top());
            self.show_page(self.offsets.get(&page).copied());
            self.plan_prefetch(cx);
            cx.notify();
        } else if let Some(request) = self.controller.begin_page(page) {
            self.dispatch(request, cx);
        } else if let Some(cursor) = self
            .prefetch
            .get(page)
            .map(|(cursor, ..)| cursor.clone())
            .or_else(|| {
                self.warming
                    .as_ref()
                    .filter(|warm| warm.page() == page)
                    .and_then(|warm| warm.cursor.clone())
            })
            && let Some(request) = self.controller.begin_cursor(cursor)
        {
            self.dispatch(request, cx);
        }
    }
    fn navigate(&self, navigation: RepositoryNavigation, window: &mut Window, cx: &mut App) {
        if self.active
            && self.repos.is_current(&navigation.context)
            && self.controller.can_publish()
            && let Some(callback) = &self.on_repository
        {
            callback(navigation, window, cx);
        }
    }
    fn navigate_author(
        &self,
        context: &RepositoryReadContext,
        login: &str,
        window: &mut Window,
        cx: &mut App,
    ) {
        if self.active
            && self.repos.is_current(context)
            && self.controller.can_publish()
            && let Some(callback) = &self.on_author
        {
            callback(context.clone(), login.to_string(), window, cx);
        }
    }

    fn navigate_open(&self, navigation: WorkItemNavigation, window: &mut Window, cx: &mut App) {
        if self.active
            && self.repos.is_current(&navigation.context)
            && self.controller.can_publish()
            && let Some(callback) = &self.on_open
        {
            callback(navigation, window, cx);
        }
    }
    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.focus.is_focused(window) || !self.controller.current() {
            return;
        }
        if !self.controller.can_publish() {
            self.verify_access(cx);
            return;
        }
        let visible = &self.controller.rows[self.controller.history.range()];
        let len = visible.len();
        let selected = self
            .selected
            .and_then(|id| visible.iter().position(|row| row.id == id));
        let target = match event.keystroke.key.as_str() {
            "down" => Some(selected.map_or(0, |index| (index + 1).min(len.saturating_sub(1)))),
            "up" => Some(selected.unwrap_or(0).saturating_sub(1)),
            "home" => Some(0),
            "end" => Some(len.saturating_sub(1)),
            "enter" if !event.is_held && !event.keystroke.modifiers.modified() => {
                if self.on_open.is_some()
                    && let Some(item) = selected.and_then(|index| visible.get(index))
                    && item.kind == self.kind()
                {
                    cx.stop_propagation();
                    self.navigate_open(
                        WorkItemNavigation {
                            context: self.controller.context().clone(),
                            repository: item.repository.clone(),
                            number: item.number,
                        },
                        window,
                        cx,
                    );
                }
                return;
            }
            _ => None,
        };
        if len > 0
            && let Some(index) = target
        {
            self.selected = Some(visible[index].id);
            self.motion.cancel();
            self.pending_reveal = Some(index);
            cx.stop_propagation();
            cx.notify();
        }
    }
    fn controls(&self, cx: &mut Context<Self>) -> AnyElement {
        let query = &self.controller.query;
        let kind = query.kind;
        let relation = query.relation;
        let state = query.state;
        let weak = cx.entity().downgrade();
        let relations = ely_core::forms::Select::new(
            "work-relation",
            [
                ely_core::forms::Choice::new("assigned", "Assigned"),
                ely_core::forms::Choice::new("created", "Created"),
            ],
        )
        .selected(if relation == Relation::Assigned {
            "assigned"
        } else {
            "created"
        })
        .size(ControlSize::Sm)
        .on_change(move |value, _, cx| {
            let relation = if value == "created" {
                Relation::Created
            } else {
                Relation::Assigned
            };
            let _ = weak.update(cx, |view, cx| view.filter(kind, relation, state, cx));
        });
        let weak = cx.entity().downgrade();
        let states = ely_core::forms::Select::new(
            "work-state",
            [
                ely_core::forms::Choice::new("open", "Open"),
                ely_core::forms::Choice::new("closed", "Closed"),
                ely_core::forms::Choice::new("all", "All"),
            ],
        )
        .selected(match state {
            StateFilter::Open => "open",
            StateFilter::Closed => "closed",
            StateFilter::All => "all",
        })
        .size(ControlSize::Sm)
        .on_change(move |value, _, cx| {
            let state = match value.as_str() {
                "closed" => StateFilter::Closed,
                "all" => StateFilter::All,
                _ => StateFilter::Open,
            };
            let _ = weak.update(cx, |view, cx| view.filter(kind, relation, state, cx));
        });
        div()
            .flex()
            .items_center()
            .gap_2()
            .flex_none()
            .child(div().w(px(124.0)).child(relations))
            .child(div().w(px(104.0)).child(states))
            .into_any_element()
    }
}
impl Focusable for WorkItemsView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
impl Drop for WorkItemsView {
    fn drop(&mut self) {
        self.cancel_prefetch();
    }
}

impl Render for WorkItemsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_time_task(window, cx);
        self.sync_access_task(cx);
        let current = self.controller.current() && self.controller.can_publish();
        if !current {
            scroll::cancel_region(&mut self.bars, &self.motion);
        }
        if self.motion.tick(Instant::now(), cx.reduce_motion()) {
            window.request_animation_frame();
        }
        if let Some(index) = self.pending_reveal.take() {
            self.list.scroll_to(gpui::ListOffset {
                item_ix: index,
                offset_in_item: px(0.0),
            });
        }
        let now = self.clock.elapsed().as_millis() as u64;
        if self.bars.dragging().is_some() && !cx.has_active_drag() {
            self.bars.settle(&self.motion, now, cx.reduce_motion());
        }
        let opacity = self.bars.opacity(now);
        if self.bars.is_animating() {
            window.request_animation_frame();
        }
        let colors = cx.theme().colors.clone();
        let busy = self.controller.busy.is_some() && current;
        let loading_page = self.is_loading_page();
        let (title, retry_scope) = if self.controller.query.kind == WorkItemKind::Issue {
            ("Issues", "issues")
        } else {
            ("Pull requests", "pull requests")
        };
        let refresh = if busy && !loading_page {
            div()
                .size(px(28.0))
                .flex()
                .items_center()
                .justify_center()
                .child(Spinner::new("work-loading").size(IconSize::Sm))
                .into_any_element()
        } else {
            IconButton::new("work-refresh", IconName::RotateCw)
                .size(ControlSize::Sm)
                .disabled(!current || busy)
                .tooltip(format!("Refresh {retry_scope}"))
                .on_click(cx.listener(|view, _, _, cx| view.request(RequestMode::Replace, cx)))
                .into_any_element()
        };
        let header = div()
            .debug_selector(|| "work-header".into())
            .flex_none()
            .flex()
            .items_center()
            .gap_2()
            // Same title slot height and inner inset as Home's column header and Notifications,
            // so the four production pages put their heading on the same line and at the same x.
            .h(px(crate::ui::page_layout::PAGE_HEADER_HEIGHT))
            .px(px(crate::ui::page_layout::PAGE_HEADER_INSET))
            .child(
                div()
                    .debug_selector(|| "work-title".into())
                    .flex_1()
                    .min_w_0()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_size(cx.theme().text_size(TextSize::Lg))
                    .child(title),
            )
            .when(!self.shell_refresh, |header| {
                header.child(
                    div()
                        .debug_selector(|| "work-refresh-slot".into())
                        .flex_none()
                        .child(refresh),
                )
            });
        let controls = self.controls(cx);
        let mut status = div().flex_none().flex().items_center().gap_2().min_w_0();
        if current && let Some(error) = &self.controller.error {
            let retry_mode = self.controller.failed_mode.unwrap_or(RequestMode::Replace);
            let weak = cx.weak_entity();
            status = status.child(crate::ui::compact_status::retry(
                "work-retry",
                if retry_mode == RequestMode::Append {
                    "loading this page"
                } else {
                    retry_scope
                },
                presentation::error_message(error),
                busy,
                move |_, cx| {
                    let _ = weak.update(cx, |view, cx| view.request(retry_mode, cx));
                },
            ));
        }
        if current && !self.controller.partial.is_empty() {
            status = status.child(
                div()
                    .id("work-partial")
                    .debug_selector(|| "work-partial".into())
                    .tooltip(Tooltip::text(presentation::partial_message(
                        &self.controller.partial,
                    )))
                    .child(
                        Icon::new(IconName::CircleAlert)
                            .size(IconSize::Sm)
                            .color(colors.warning),
                    ),
            );
        }
        let fixed_header = div()
            .debug_selector(|| "work-fixed-header".into())
            .flex_none()
            .flex()
            .flex_col()
            .min_w_0()
            .gap_2()
            .child(header)
            .child(controls)
            .when(
                current && (self.controller.error.is_some() || !self.controller.partial.is_empty()),
                |header| header.child(status),
            );
        let insets = scroll::ContentInsets::new(
            px(
                if current
                    && (self.controller.error.is_some() || !self.controller.partial.is_empty())
                {
                    8.0
                } else {
                    16.0
                },
            ),
            px(crate::ui::page_layout::PAGE_BOTTOM),
        );
        insets.sync(
            &self.list,
            self.controller.history.range().len(),
            &mut self.content_insets,
        );
        let body = if !current {
            div()
                .flex_1()
                .pt(insets.top)
                .pb(insets.bottom)
                .child("Account changed")
                .into_any_element()
        } else if self
            .controller
            .history
            .is_expired(self.controller.history.current())
        {
            div().flex_1().into_any_element()
        } else if self.controller.is_empty() {
            let query = &self.controller.query;
            let assigned_prs =
                query.kind == WorkItemKind::PullRequest && query.relation == Relation::Assigned;
            let (kind, state) = (query.kind, query.state);
            div()
                .debug_selector(|| "work-empty".into())
                .flex_1()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap_2()
                .pt(insets.top)
                .pb(insets.bottom)
                .text_color(colors.fg_subtle)
                .child(if assigned_prs {
                    "No assigned pull requests match these filters"
                } else {
                    "No results"
                })
                .when(assigned_prs, |empty| {
                    empty.child(
                        div().debug_selector(|| "work-show-created".into()).child(
                            Button::new("work-show-created", "Show created pull requests")
                                .size(ControlSize::Sm)
                                .on_click(cx.listener(move |view, _, _, cx| {
                                    view.filter(kind, Relation::Created, state, cx)
                                })),
                        ),
                    )
                })
                .into_any_element()
        } else if self.controller.loaded && self.controller.history.range().is_empty() {
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_color(colors.fg_subtle)
                .child(if self.controller.partial.is_empty() {
                    "No results on this page"
                } else {
                    "No results could be confirmed on this page"
                })
                .into_any_element()
        } else {
            self.render_list(opacity, cx)
        };
        let capped = self
            .controller
            .partial
            .contains(&PartialReason::ResultLimit);
        let partial = self
            .controller
            .partial
            .iter()
            .any(|reason| *reason != PartialReason::ResultLimit);
        let summary = if partial {
            capped.then(|| "First 1,000 matches only".into())
        } else {
            self.controller
                .total_count
                .filter(|total| *total > 0)
                .map(|total| {
                    if capped {
                        format!("{total} matches · First 1,000 available")
                    } else {
                        format!("{total} matches")
                    }
                })
        };
        let navigation = cx.weak_entity();
        let pager = current
            .then(|| {
                work_list_pager::pager(
                    &self.controller.history,
                    PagerOptions {
                        next: self.controller.next.is_some() && self.controller.error.is_none(),
                        last: self
                            .controller
                            .last
                            .as_ref()
                            .filter(|_| self.controller.error.is_none())
                            .map(|last| last.page() as usize),
                        additional_pages: Vec::new(),
                        busy,
                        loading: loading_page,
                        summary,
                    },
                    cx,
                    move |page, _, cx| {
                        let _ = navigation.update(cx, |view, cx| view.go_to_page(page, cx));
                    },
                )
            })
            .flatten();
        let weak = cx.entity().downgrade();
        let lease_key = format!("work-items-visible-{}", cx.entity_id().as_u64());
        let lease = gpui::canvas(
            move |_, window, cx| {
                let weak = weak.clone();
                window.use_keyed_state(lease_key.clone(), cx, move |_, lease| {
                    lease
                        .on_release(move |_, cx| {
                            let _ = weak.update(cx, |view, _| {
                                scroll::cancel_region(&mut view.bars, &view.motion);
                            });
                        })
                        .detach();
                });
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size(px(0.0));
        div()
            .debug_selector(|| "global-work-items".into())
            .size_full()
            .flex()
            .flex_col()
            .min_h_0()
            .min_w_0()
            .overflow_hidden()
            // Keep heading/control spacing inside the fixed header. The native list
            // reaches the page bottom without a permanently masked padding band.
            .px(px(crate::ui::page_layout::PAGE_GUTTER))
            .pt(px(crate::ui::page_layout::PAGE_TOP))
            .bg(colors.surface)
            .text_color(colors.fg)
            .text_size(cx.theme().text_size(TextSize::Sm))
            .relative()
            .child(fixed_header)
            .child(body)
            .child(lease)
            .children(pager)
    }
}
impl WorkItemsView {
    fn render_list(&self, opacity: f32, cx: &mut Context<Self>) -> AnyElement {
        let insets = self.content_insets.get();
        let visible = self.controller.history.range();
        let first = visible.start;
        let count = visible.len();
        let list = gpui::list(
            self.list.clone(),
            cx.processor(move |view: &mut WorkItemsView, index: usize, _, cx| {
                if !view.controller.current() {
                    return div().into_any_element();
                }
                let item = &view.controller.rows[first + index];
                insets.item(index, count, rows::row(item, view, cx))
            }),
        )
        .size_full()
        .pb(insets.bottom);
        let weak = cx.entity().downgrade();
        let on_drag: scroll::OnDragging = Rc::new(move |axis, active, _, cx| {
            let _ = weak.update(cx, |view, cx| {
                view.bars.drag(
                    &view.motion,
                    axis,
                    active,
                    view.clock.elapsed().as_millis() as u64,
                    cx.reduce_motion(),
                );
                cx.notify();
            });
        });
        let bar = scroll::Bar {
            target: &self.motion,
            id: scroll::BarId {
                owner: cx.entity_id(),
                name: "work-scrollbar",
                axis: gpui::Axis::Vertical,
            },
            placement: scroll::Placement::overlay(1.5, scroll::LIST_BAR_LANE)
                .with_track_insets(insets.top, insets.bottom),
            style: scroll::Style::DEFAULT,
            opacity,
            on_drag,
        }
        .render(cx);
        div()
            .id("work-rows")
            .debug_selector(|| "work-rows".into())
            .track_focus(&self.focus)
            .relative()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .overflow_hidden()
            .child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left_0()
                    .right(px(scroll::LIST_BAR_LANE))
                    .overflow_hidden()
                    .debug_selector(|| "work-list-viewport".into())
                    .child(list),
            )
            .child(scroll::wheel_overlay_with(
                "work-wheel",
                scroll::WheelAxes::Vertical,
                self.motion.clone(),
                Instant::now,
            ))
            .child(bar)
            .on_hover(cx.listener(|view, hovered, _, cx| {
                if view.bars.hover(
                    *hovered,
                    view.clock.elapsed().as_millis() as u64,
                    cx.reduce_motion(),
                ) {
                    cx.notify();
                }
            }))
            .on_key_down(cx.listener(|view, event, window, cx| view.key_down(event, window, cx)))
            .into_any_element()
    }
}
