//! Read-only single-Issue detail view with Markdown body and paginated plain comments.
//!
//! Construction starts the initial cache-assisted + online read; rendering never performs I/O.
//! Body and comments reuse [`ReaderView`] in [`MarkdownLayout::Flow`] so the entire issue
//! scrolls smoothly inside one shared [`crate::ui::scroll`] viewport.

pub mod controller;
mod render;
#[cfg(test)]
mod tests;

use std::collections::{HashMap, VecDeque};
use std::hash::{Hash, Hasher};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use ely_core::forms::{InputEvent, TextInput};
use gpui::{
    App, AppContext, Context, Entity, FocusHandle, Focusable, IntoElement, Render, ScrollHandle,
    Subscription, Task, Window,
};

use crate::app::avatar::AvatarKey;
use crate::app::pages::PageAvatars;
use crate::content::PreparedBody;
use crate::data::RepoService;
use crate::data::RepositoryReadContext;
use crate::data::issue_detail::{CachedReading, LiveComments, LiveIssue, Refresh};
use crate::domain::error::GitHubError;
use crate::domain::issue_detail::{
    IssueDetailError, IssueLocator, IssueStatusMetadata, IssueStatusUpdate, PlanningStatus,
    TimelineReferenceTarget, parse_duplicate_target,
};
use crate::domain::repository::RepositoryLocator;
use crate::github::issue_detail::IssueDetailLimits;
use crate::network::executor::BackgroundExecutor;
use crate::ui::reader::{
    DocumentKind, ImageProvider, LinkTarget, MarkdownLayout, ReaderAction, ReaderView,
    ResourceContext,
};
use crate::ui::scroll::{self, Bars, Motion};

use controller::{
    CommentsRequest, CommentsRequestMode, Controller, IssueRequest, StatusMetadataRequest,
    StatusMutationRequest,
};

/// Typed navigation emitted by [`IssueDetailView`]; the formal host routes these through Shell.
#[derive(Clone, Debug)]
pub enum IssueDetailAction {
    Repository {
        context: RepositoryReadContext,
        repository: RepositoryLocator,
    },
    Author {
        context: RepositoryReadContext,
        login: String,
    },
    WorkReference {
        context: RepositoryReadContext,
        locator: IssueLocator,
    },
    Reference {
        context: RepositoryReadContext,
        target: TimelineReferenceTarget,
    },
    External(String),
}

pub type OnIssueDetailAction = Rc<dyn Fn(IssueDetailAction, &mut Window, &mut App)>;

struct CachedReader {
    digest: u64,
    view: Entity<ReaderView>,
}

struct DuplicatePrompt {
    status: PlanningStatus,
    input: Entity<TextInput>,
    error: Option<String>,
    _sub: Subscription,
}

enum Reply {
    Cached {
        request: IssueRequest,
        snapshot: CachedReading,
    },
    Issue {
        request: IssueRequest,
        refresh: Refresh<LiveIssue>,
    },
    Comments {
        request: CommentsRequest,
        refresh: Refresh<LiveComments>,
    },
    StatusMetadata {
        request: StatusMetadataRequest,
        result: Result<IssueStatusMetadata, IssueDetailError>,
    },
    StatusMutation {
        request: StatusMutationRequest,
        result: Result<IssueStatusUpdate, IssueDetailError>,
    },
}

pub struct IssueDetailView {
    pub controller: Controller,
    repos: RepoService,
    executor: Arc<BackgroundExecutor>,
    limits: IssueDetailLimits,
    avatars: PageAvatars,
    image_provider: Option<Arc<dyn ImageProvider>>,
    on_action: Option<OnIssueDetailAction>,

    inbox: Arc<Mutex<VecDeque<Reply>>>,
    drain_task: Option<Task<()>>,
    /// Dispatched reads whose terminal reply has not been applied yet. A read cancelled by
    /// `shutdown_activity` still queues one, so this keeps the drain running (or restarts it on
    /// return) until that reply has been settled and the view has been notified.
    outstanding_reads: usize,

    body_reader: Option<CachedReader>,
    comment_readers: HashMap<crate::domain::issue_detail::TimelineKey, CachedReader>,

    status_menu_open: bool,
    status_trigger_focus: FocusHandle,
    status_menu_focus: FocusHandle,
    duplicate_prompt: Option<DuplicatePrompt>,

    focus: FocusHandle,
    scroll: ScrollHandle,
    motion: Motion<ScrollHandle>,
    bars: Bars,
    clock: Instant,
    active: bool,
    now: SystemTime,
    fixed_now: bool,
    time_task: Option<Task<()>>,

    _activation: Subscription,
    _visibility: Subscription,
    _status_menu_keys: Subscription,
    _status_menu_focus_out: Subscription,
}

impl IssueDetailView {
    pub fn new(
        repos: RepoService,
        executor: Arc<BackgroundExecutor>,
        locator: IssueLocator,
        avatars: PageAvatars,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<Self, IssueDetailError> {
        let session = repos.issue_detail_session()?;
        let scroll = ScrollHandle::new();
        let activation = cx.observe_window_activation(window, |view, _, cx| {
            scroll::cancel_region(&mut view.bars, &view.motion);
            view.cancel_reader_interactions(cx);
            cx.notify();
        });
        let visibility = cx.observe_window_visibility(window, |view, visibility, _, cx| {
            if !visibility.is_visible() {
                view.cancel_activity(cx);
            }
            cx.notify();
        });
        let weak = cx.weak_entity();
        let status_menu_keys = cx.intercept_keystrokes(move |event, window, cx| {
            if event.keystroke.key == "escape"
                && event.keystroke.modifiers == gpui::Modifiers::none()
            {
                let _ = weak.update(cx, |view, cx| {
                    if view.status_menu_open && view.focus.contains_focused(window, cx) {
                        let composing_duplicate =
                            view.duplicate_prompt.as_ref().is_some_and(|prompt| {
                                prompt.input.read(cx).focus_handle(cx).is_focused(window)
                                    && prompt.input.update(cx, |input, cx| {
                                        gpui::EntityInputHandler::marked_text_range(
                                            input, window, cx,
                                        )
                                        .is_some()
                                    })
                            });
                        if !composing_duplicate {
                            cx.stop_propagation();
                            view.close_status_menu(window, cx);
                        }
                    }
                });
            }
        });
        let focus = cx.focus_handle().tab_stop(true);
        let status_menu_focus_out = cx.on_focus_out(&focus, window, |view, _, window, cx| {
            view.close_status_menu(window, cx);
        });
        let mut view = Self {
            controller: Controller::new(session, locator),
            repos,
            executor,
            limits: IssueDetailLimits::default(),
            avatars,
            image_provider: None,
            on_action: None,
            inbox: Arc::new(Mutex::new(VecDeque::new())),
            drain_task: None,
            outstanding_reads: 0,
            body_reader: None,
            comment_readers: HashMap::new(),
            status_menu_open: false,
            status_trigger_focus: cx.focus_handle().tab_stop(true),
            status_menu_focus: cx.focus_handle(),
            duplicate_prompt: None,
            focus,
            motion: Motion::new(scroll.clone()),
            scroll,
            bars: Bars::new(),
            clock: Instant::now(),
            active: true,
            now: SystemTime::now(),
            fixed_now: false,
            time_task: None,
            _activation: activation,
            _visibility: visibility,
            _status_menu_keys: status_menu_keys,
            _status_menu_focus_out: status_menu_focus_out,
        };
        view.request_issue(true, cx);
        Ok(view)
    }

    pub fn on_action(&mut self, callback: OnIssueDetailAction) {
        self.on_action = Some(callback);
    }

    /// Attach an account-scoped [`ImageProvider`] to the issue body and comment readers.
    pub fn set_image_provider(
        &mut self,
        provider: Option<Arc<dyn ImageProvider>>,
        cx: &mut Context<Self>,
    ) {
        self.image_provider = provider.clone();
        if let Some(reader) = &self.body_reader {
            reader.view.update(cx, |reader, cx| {
                reader.set_image_provider(provider.clone(), cx)
            });
        }
        for reader in self.comment_readers.values() {
            reader.view.update(cx, |reader, cx| {
                reader.set_image_provider(provider.clone(), cx)
            });
        }
    }

    #[allow(dead_code)]
    pub fn set_limits(&mut self, limits: IssueDetailLimits) {
        self.limits = limits;
    }

    #[allow(dead_code)]
    pub fn set_now(&mut self, now: Option<SystemTime>, cx: &mut Context<Self>) {
        self.fixed_now = now.is_some();
        self.now = now.unwrap_or_else(SystemTime::now);
        self.time_task = None;
        cx.notify();
    }

    pub fn controller_is_current(&self) -> bool {
        self.controller.current()
    }

    /// The loaded issue, while its account and cache authorization are current.
    pub(crate) fn summary(&self) -> Option<&crate::domain::issue_detail::IssueDetail> {
        if !self.controller.current() || !self.controller.reading_is_authorized() {
            return None;
        }
        self.controller.issue.as_ref()
    }

    #[cfg(test)]
    pub(crate) fn scroll_offset(&self) -> gpui::Point<gpui::Pixels> {
        self.scroll.offset()
    }

    pub fn is_refreshing(&self) -> bool {
        self.controller.is_busy()
    }

    /// Revalidate issue detail and page-1 comments while preserving currently displayed content.
    pub fn refresh(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.active || !self.controller.current() || self.controller.is_busy() {
            return false;
        }
        self.request_issue(false, cx)
    }

    pub fn set_active(&mut self, active: bool, cx: &mut Context<Self>) {
        self.active = active;
        if !active {
            self.shutdown_activity(cx);
        } else {
            // Settle replies that arrived while the tab was away first: a denial among them can
            // already have retired the stored reading (PR #204). Then retire a reading this view
            // no longer knows to be the settled result instead of replaying the old body.
            self.drain_inbox(cx);
            self.controller.prepare_resume();
            if self.controller.has_commit_author_reads() || self.outstanding_reads > 0 {
                // A read cancelled on leaving may still be settling. Keep draining so its reply is
                // applied (and a retirement notified) even when no new read is started below.
                self.ensure_drain_task(cx);
            }
            // A retirement that a pending status write blocks stays pending, so this reload is
            // retried once that write settles.
            self.revalidate_retired_reading(cx);
            if !self.controller.issue_loaded && !self.controller.issue_busy {
                self.request_issue(self.controller.issue.is_none(), cx);
            } else {
                if self.controller.comments_busy.is_none()
                    && (!self.controller.comments_loaded
                        || (self.controller.cached_comments_partial.is_some()
                            && self.controller.comments_error.is_none()))
                {
                    self.request_comments(CommentsRequestMode::Replace, cx);
                }
                if !self.controller.status_metadata_loaded
                    && !self.controller.status_metadata_busy
                    && !self.controller.status_mutation_busy
                {
                    self.request_status_metadata(cx);
                }
            }
        }
        cx.notify();
    }

    fn shutdown_activity(&mut self, cx: &mut Context<Self>) {
        // Settle replies that already arrived before the reader left. `cancel_all` below bumps the
        // generations, so a denial still queued here would otherwise be rejected on return and
        // never retire the displayed reading. Applying it now, while its generation still matches,
        // retires the body immediately (PR #204 already discarded it in the cache). Replies that
        // arrive afterwards stay queued and are filtered by that same generation check on resume.
        self.apply_replies(cx);
        self.controller.cancel_all();
        self.drain_task = None;
        self.status_menu_open = false;
        self.duplicate_prompt = None;
        self.cancel_activity(cx);
    }

    fn cancel_activity(&mut self, cx: &mut Context<Self>) {
        self.time_task = None;
        scroll::cancel_region(&mut self.bars, &self.motion);
        self.cancel_reader_interactions(cx);
    }

    fn cancel_reader_interactions(&self, cx: &mut Context<Self>) {
        if let Some(reader) = &self.body_reader {
            reader
                .view
                .update(cx, |reader, cx| reader.cancel_interactions(cx));
        }
        for reader in self.comment_readers.values() {
            reader
                .view
                .update(cx, |reader, cx| reader.cancel_interactions(cx));
        }
    }

    fn sync_time_task(&mut self, window: &Window, cx: &mut Context<Self>) {
        if !self.active || !window.is_window_active() || !window.is_visible() {
            self.time_task = None;
            return;
        }
        if self.fixed_now
            || (self.controller.issue.is_none() && self.controller.activity.is_empty())
        {
            self.time_task = None;
            return;
        }
        if self.time_task.is_none() {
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

    pub(super) fn request_issue(&mut self, read_cache: bool, cx: &mut Context<Self>) -> bool {
        if !self.active {
            return false;
        }
        let Some(request) = self.controller.begin_issue() else {
            return false;
        };
        self.dispatch_issue(request, read_cache, cx);
        true
    }

    fn can_continue_activity(&self) -> bool {
        self.active
            && !self.controller.issue_busy
            && !self.controller.status_mutation_busy
            && self.summary().is_some()
            && self.controller.can_continue_activity()
    }

    pub(super) fn request_comments(
        &mut self,
        mode: CommentsRequestMode,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.active || self.controller.issue_busy || self.controller.issue.is_none() {
            return false;
        }
        let Some(request) = self.controller.begin_comments(mode) else {
            return false;
        };
        self.controller.prepare_comment_display();
        self.dispatch_comments(request, cx);
        true
    }

    fn ensure_drain_task(&mut self, cx: &mut Context<Self>) {
        if self.drain_task.is_some() {
            return;
        }
        self.drain_task = Some(cx.spawn(async |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(15))
                    .await;
                let keep_running = this
                    .update(cx, |view, cx| {
                        view.drain_inbox(cx);
                        let has_pending = view.controller.is_busy()
                            || view.controller.has_status_work()
                            || view.controller.has_commit_author_reads()
                            || view.outstanding_reads > 0
                            || !view.inbox.lock().expect("issue detail inbox").is_empty();
                        if !has_pending {
                            view.drain_task = None;
                        }
                        has_pending
                    })
                    .unwrap_or(false);
                if !keep_running {
                    break;
                }
            }
        }));
    }

    fn drain_inbox(&mut self, cx: &mut Context<Self>) {
        let mut changed = self.apply_replies(cx);
        // A superseded reply reports no change of its own, but its retirement is one.
        changed |= self.revalidate_retired_reading(cx);
        if changed {
            cx.notify();
        }
    }

    /// Drop a reading a superseded reply retired and start a read this view owns.
    ///
    /// Called from the drain and on resume. The retirement stays pending in the controller until a
    /// request actually starts, so dropping the content here never swallows it. Only a reload the
    /// controller can accept is dispatched: while a status write owns the issue read the pending
    /// retirement is simply kept, and the write's reply retries it. The returned flag reports
    /// whether visible content was dropped, so a blocked retry does not repaint every frame.
    fn revalidate_retired_reading(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.active || !self.controller.needs_revalidation() {
            return false;
        }
        let dropped = self.controller.prepare_resume();
        if !self.controller.can_begin_issue() {
            // A pending write blocks the reload. The content is already retired; keep the pending
            // retirement and let the write's reply retry instead of repainting every frame.
            return dropped;
        }
        self.request_issue(true, cx);
        true
    }

    fn apply_replies(&mut self, cx: &mut Context<Self>) -> bool {
        let mut changed = self.controller.enforce_cache_authorization();
        let replies: Vec<_> = self
            .inbox
            .lock()
            .expect("issue detail inbox")
            .drain(..)
            .collect();
        for reply in replies {
            changed |= match reply {
                Reply::Cached { request, snapshot } => {
                    self.controller.apply_cached_reading(&request, snapshot)
                }
                Reply::Issue { request, refresh } => {
                    self.outstanding_reads = self.outstanding_reads.saturating_sub(1);
                    let changed = self.controller.finish_issue(&request, refresh);
                    if changed && self.controller.issue.is_some() {
                        let weak = cx.weak_entity();
                        cx.defer(move |cx| {
                            let _ = weak.update(cx, |view, cx| {
                                view.request_comments(CommentsRequestMode::Replace, cx);
                                view.request_status_metadata(cx);
                            });
                        });
                    }
                    changed
                }
                Reply::Comments { request, refresh } => {
                    self.outstanding_reads = self.outstanding_reads.saturating_sub(1);
                    if self.controller.reading_is_authorized()
                        && let Ok(live) = &refresh.result
                    {
                        self.controller.load_commit_authors(
                            &request,
                            &live.page,
                            &self.executor.handle(),
                        );
                    }
                    self.controller.finish_issue_comments(&request, refresh)
                }
                Reply::StatusMetadata { request, result } => {
                    self.outstanding_reads = self.outstanding_reads.saturating_sub(1);
                    self.controller.finish_status_metadata(&request, result)
                }
                Reply::StatusMutation { request, result } => {
                    self.outstanding_reads = self.outstanding_reads.saturating_sub(1);
                    let (changed, succeeded) =
                        self.controller.finish_status_mutation(&request, result);
                    if succeeded {
                        self.status_menu_open = false;
                        self.duplicate_prompt = None;
                        // A retirement that this write blocked must not outlive it: restart the
                        // issue read as well as the activity the write invalidated.
                        self.revalidate_retired_reading(cx);
                        let weak = cx.weak_entity();
                        cx.defer(move |cx| {
                            let _ = weak.update(cx, |view, cx| {
                                view.request_comments(CommentsRequestMode::Replace, cx);
                            });
                        });
                    } else if changed
                        && self.controller.issue.is_some()
                        && !self.controller.comments_loaded
                        && self.controller.comments_busy.is_none()
                        && self.controller.comments_error.is_none()
                    {
                        // If a failed/canceled mutation interrupted the initial activity read,
                        // resume loading activity instead of leaving it permanently unloaded.
                        let weak = cx.weak_entity();
                        cx.defer(move |cx| {
                            let _ = weak.update(cx, |view, cx| {
                                view.request_comments(CommentsRequestMode::Replace, cx);
                            });
                        });
                    }
                    changed
                }
            };
        }
        changed
            | self.controller.enforce_cache_authorization()
            | self.controller.drain_commit_authors()
    }

    fn dispatch_issue(&mut self, request: IssueRequest, read_cache: bool, cx: &mut Context<Self>) {
        let online = request.clone();
        let limits = self.limits.clone();
        let inbox = self.inbox.clone();
        let spawned = self.executor.handle().spawn(async move {
            // Publish both sections from the same cached read before starting revalidation.
            if read_cache && let Some(snapshot) = online.execute_cache(&limits).await {
                inbox
                    .lock()
                    .expect("issue detail inbox")
                    .push_back(Reply::Cached {
                        request: online.clone(),
                        snapshot,
                    });
            }
            let refresh = online.execute_online(&limits).await;
            inbox
                .lock()
                .expect("issue detail inbox")
                .push_back(Reply::Issue {
                    request: online,
                    refresh,
                });
        });
        if spawned.is_err() {
            self.controller
                .finish_issue(&request, executor_unavailable());
        } else {
            self.outstanding_reads += 1;
            self.ensure_drain_task(cx);
        }
        cx.notify();
    }

    fn dispatch_comments(&mut self, request: CommentsRequest, cx: &mut Context<Self>) {
        let online = request.clone();
        let limits = self.limits.clone();
        let inbox = self.inbox.clone();
        let spawned = self.executor.handle().spawn(async move {
            let refresh = online.execute_online(&limits).await;
            inbox
                .lock()
                .expect("issue detail inbox")
                .push_back(Reply::Comments {
                    request: online,
                    refresh,
                });
        });
        if spawned.is_err() {
            self.controller
                .finish_issue_comments(&request, executor_unavailable());
        } else {
            self.outstanding_reads += 1;
            self.ensure_drain_task(cx);
        }
        cx.notify();
    }

    pub(super) fn request_status_metadata(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.active || self.controller.issue.is_none() || self.controller.status_mutation_busy {
            return false;
        }
        let Some(request) = self.controller.begin_status_metadata() else {
            return false;
        };
        let online = request.clone();
        let inbox = self.inbox.clone();
        let spawned = self.executor.handle().spawn(async move {
            let result = online.execute().await;
            inbox
                .lock()
                .expect("issue detail inbox")
                .push_back(Reply::StatusMetadata {
                    request: online,
                    result,
                });
        });
        if spawned.is_err() {
            self.controller.finish_status_metadata(
                &request,
                Err(GitHubError::Network {
                    message: "request executor unavailable".into(),
                }
                .into()),
            );
        } else {
            self.outstanding_reads += 1;
            self.ensure_drain_task(cx);
        }
        cx.notify();
        true
    }

    pub(super) fn toggle_status_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.active
            || self.controller.status_mutation_busy
            || !self
                .controller
                .status_capabilities
                .as_ref()
                .is_some_and(|caps| caps.can_edit())
        {
            return;
        }
        if self.status_menu_open {
            self.close_status_menu(window, cx);
        } else {
            self.status_menu_open = true;
            cx.notify();
        }
    }

    pub(super) fn close_status_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.status_menu_open {
            if self.status_menu_focus.contains_focused(window, cx) {
                window.focus(&self.status_trigger_focus, cx);
            }
            self.status_menu_open = false;
            self.duplicate_prompt = None;
            cx.notify();
        }
    }

    pub(super) fn close_status_menu_offscreen(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.status_menu_open
            && (self.status_trigger_focus.is_focused(window)
                || self.status_menu_focus.contains_focused(window, cx))
        {
            window.focus(&self.focus, cx);
        }
        self.close_status_menu(window, cx);
    }

    pub(super) fn cancel_duplicate_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.duplicate_prompt.take().is_some() {
            window.focus(&self.status_trigger_focus, cx);
            cx.notify();
        }
    }

    pub(super) fn dismiss_status_error(&mut self, cx: &mut Context<Self>) {
        if self.controller.status_mutation_error.take().is_some() {
            cx.notify();
        }
    }

    pub(super) fn select_status_option(
        &mut self,
        status: PlanningStatus,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.active || self.controller.status_mutation_busy {
            return;
        }
        let Some(issue) = self.controller.issue.as_ref() else {
            return;
        };
        if status.matches_current(issue.status.as_ref()) {
            self.close_status_menu(window, cx);
            return;
        }
        if !self
            .controller
            .status_capabilities
            .as_ref()
            .is_some_and(|caps| caps.can_select(&issue.state, issue.status.as_ref(), &status))
        {
            return;
        }
        if status.requires_duplicate_target() {
            let input =
                cx.new(|cx| TextInput::new(window, cx).placeholder("#123 or owner/repo#123"));
            let focus = input.read(cx).focus_handle(cx);
            window.focus(&focus, cx);
            let sub = cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| {
                match event {
                    InputEvent::Changed => {
                        if let Some(prompt) = &mut this.duplicate_prompt {
                            prompt.error = None;
                        }
                        cx.notify();
                    }
                    InputEvent::Submit => {
                        this.submit_duplicate_prompt(window, cx);
                    }
                    _ => {}
                }
            });
            self.duplicate_prompt = Some(DuplicatePrompt {
                status,
                input,
                error: None,
                _sub: sub,
            });
            self.status_menu_open = true;
            cx.notify();
            return;
        }
        self.submit_status_mutation(status, None, window, cx);
    }

    pub(super) fn submit_duplicate_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(prompt) = self.duplicate_prompt.as_mut() else {
            return;
        };
        let raw = prompt.input.read(cx).text().to_string();
        match parse_duplicate_target(&raw, &self.controller.locator) {
            Ok(target) => {
                let status = prompt.status.clone();
                self.submit_status_mutation(status, Some(target), window, cx);
            }
            Err(error) => {
                prompt.error = Some(error.to_string());
                cx.notify();
            }
        }
    }

    fn submit_status_mutation(
        &mut self,
        status: PlanningStatus,
        duplicate_target: Option<IssueLocator>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self
            .controller
            .begin_status_mutation(&status, duplicate_target)
        {
            Ok(request) => {
                self.close_status_menu(window, cx);
                let online = request.clone();
                let inbox = self.inbox.clone();
                let spawned = self.executor.handle().spawn(async move {
                    let result = online.execute().await;
                    inbox
                        .lock()
                        .expect("issue detail inbox")
                        .push_back(Reply::StatusMutation {
                            request: online,
                            result,
                        });
                });
                if spawned.is_err() {
                    self.controller.finish_status_mutation(
                        &request,
                        Err(GitHubError::Network {
                            message: "request executor unavailable".into(),
                        }
                        .into()),
                    );
                } else {
                    self.outstanding_reads += 1;
                    self.ensure_drain_task(cx);
                }
            }
            Err(message) => {
                self.controller.status_mutation_error = Some(message);
            }
        }
        cx.notify();
    }

    pub(super) fn emit(&self, action: IssueDetailAction, window: &mut Window, cx: &mut App) {
        if !self.active || !self.controller.current() || !self.controller.reading_is_authorized() {
            return;
        }
        let context_ok = match &action {
            IssueDetailAction::Repository { context, .. }
            | IssueDetailAction::Author { context, .. }
            | IssueDetailAction::Reference { context, .. }
            | IssueDetailAction::WorkReference { context, .. } => self.repos.is_current(context),
            IssueDetailAction::External(_) => true,
        };
        if context_ok && let Some(callback) = &self.on_action {
            callback(action, window, cx);
        }
    }

    /// Synchronize Flow Markdown [`ReaderView`] entities with the current issue body and comments.
    /// Existing readers with unchanged content digests are kept intact so background refreshes and
    /// comment pagination never flicker or lose text selection.
    fn sync_readers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let owner = self.controller.locator.owner().to_string();
        let name = self.controller.locator.name().to_string();

        match self
            .controller
            .issue
            .as_ref()
            .and_then(|issue| issue.body.as_deref())
        {
            Some(text) if !text.trim().is_empty() => {
                let digest = body_digest(text);
                let needs_rebuild = self
                    .body_reader
                    .as_ref()
                    .is_none_or(|cached| cached.digest != digest);
                if needs_rebuild {
                    let view =
                        self.build_markdown_reader(&owner, &name, "issue.md", text, window, cx);
                    self.body_reader = Some(CachedReader { digest, view });
                }
            }
            _ => {
                self.body_reader = None;
            }
        }

        let documents: Vec<_> = self
            .controller
            .activity
            .iter()
            .filter_map(|entry| {
                let text = entry.body().filter(|text| !text.trim().is_empty())?;
                Some((entry.key(), text))
            })
            .collect();
        let live_ids: std::collections::HashSet<_> = documents.iter().map(|(key, _)| key).collect();
        self.comment_readers.retain(|key, _| live_ids.contains(key));

        for (key, text) in documents {
            let digest = body_digest(text);
            let needs_rebuild = self
                .comment_readers
                .get(&key)
                .is_none_or(|cached| cached.digest != digest);
            if needs_rebuild {
                let view =
                    self.build_markdown_reader(&owner, &name, "activity.md", text, window, cx);
                self.comment_readers
                    .insert(key, CachedReader { digest, view });
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn body_first_block_bounds(&self, cx: &App) -> Option<gpui::Bounds<gpui::Pixels>> {
        self.body_reader
            .as_ref()?
            .view
            .read(cx)
            .markdown()?
            .read(cx)
            .painted_content_bounds(0)
    }

    #[cfg(test)]
    pub(crate) fn comment_first_block_bounds(
        &self,
        comment_id: u64,
        cx: &App,
    ) -> Option<gpui::Bounds<gpui::Pixels>> {
        self.comment_readers
            .get(&crate::domain::issue_detail::TimelineKey::Comment(
                comment_id,
            ))?
            .view
            .read(cx)
            .markdown()?
            .read(cx)
            .painted_content_bounds(0)
    }

    /// Painted link rectangles of the Issue body, for a test click on a
    /// mention.
    #[cfg(test)]
    pub(crate) fn body_link_boxes(&self, cx: &App) -> Vec<gpui::Bounds<gpui::Pixels>> {
        self.body_reader
            .as_ref()
            .map(|reader| reader.view.read(cx).link_boxes(cx))
            .unwrap_or_default()
    }

    /// Painted link rectangles of every rendered comment reader.
    #[cfg(test)]
    pub(crate) fn comment_link_boxes(&self, cx: &App) -> Vec<gpui::Bounds<gpui::Pixels>> {
        self.comment_readers
            .values()
            .flat_map(|reader| reader.view.read(cx).link_boxes(cx))
            .collect()
    }

    fn build_markdown_reader(
        &self,
        owner: &str,
        name: &str,
        path: &str,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<ReaderView> {
        let has_bom = text.starts_with('\u{feff}');
        let body = PreparedBody::Utf8 {
            text: text.to_string(),
            has_bom,
        };
        let context = ResourceContext::new(owner, name, "", path);
        let owner_entity = cx.entity().downgrade();
        let link_owner = cx.entity().downgrade();
        let image_provider = self.image_provider.clone();
        let author_context = self.controller.context().clone();
        cx.new(|cx| {
            let mut reader = ReaderView::new(body, DocumentKind::Markdown, context, window, cx);
            reader.set_markdown_layout(MarkdownLayout::FlushFlow, cx);
            reader.set_image_provider(image_provider, cx);
            let reader_weak = cx.entity().downgrade();
            reader.on_layout_changed(Rc::new(move |_, cx| {
                if let Some(view) = reader_weak.upgrade() {
                    view.update(cx, |_, cx| cx.notify());
                }
                if let Some(owner) = owner_entity.upgrade() {
                    owner.update(cx, |_, cx| cx.notify());
                }
            }));
            reader.on_action(Rc::new(move |ReaderAction::Link(target), window, cx| {
                let action = match target {
                    LinkTarget::User { login } => Some(IssueDetailAction::Author {
                        context: author_context.clone(),
                        login,
                    }),
                    LinkTarget::WorkReference(locator) => Some(IssueDetailAction::WorkReference {
                        context: author_context.clone(),
                        locator,
                    }),
                    LinkTarget::External { url } => Some(IssueDetailAction::External(url)),
                    LinkTarget::Repository(link) => resolve_relative_issue_link(
                        &link.owner,
                        &link.name,
                        &link.path,
                        link.anchor.as_deref(),
                    )
                    .map(IssueDetailAction::External),
                    _ => None,
                };
                if let Some(action) = action
                    && let Some(owner) = link_owner.upgrade()
                {
                    owner.update(cx, |view, cx| view.emit(action, window, cx));
                }
            }));
            reader
        })
    }

    pub(super) fn avatar_key(
        author: &crate::domain::issue_detail::IssueAuthor,
    ) -> Option<AvatarKey> {
        let id = author.id?;
        let url = author.avatar_url.clone()?;
        Some(AvatarKey::new("github.com", id, url))
    }
}

fn executor_unavailable<T>() -> Refresh<T> {
    Refresh {
        result: Err(GitHubError::Network {
            message: "request executor unavailable".into(),
        }
        .into()),
        no_store: false,
        retired: false,
        retired_binding: None,
        retired_generation: None,
    }
}

fn body_digest(text: &str) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

/// Resolve a repository-relative link in work-item Markdown to GitHub's `HEAD` view.
pub(super) fn resolve_relative_issue_link(
    owner: &str,
    name: &str,
    path: &str,
    anchor: Option<&str>,
) -> Option<String> {
    let mut url = reqwest::Url::parse("https://github.com").ok()?;
    {
        let mut segments = url.path_segments_mut().ok()?;
        segments.push(owner);
        segments.push(name);
        segments.push("blob");
        segments.push("HEAD");
        for segment in path.split('/').filter(|s| !s.is_empty()) {
            segments.push(segment);
        }
    }
    if let Some(anchor) = anchor.filter(|a| !a.is_empty()) {
        url.set_fragment(Some(anchor));
    }
    Some(url.to_string())
}

impl Focusable for IssueDetailView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for IssueDetailView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.drain_inbox(cx);
        self.sync_time_task(window, cx);
        let current = self.controller.current();
        if !current {
            scroll::cancel_region(&mut self.bars, &self.motion);
            self.image_provider = None;
            self.body_reader = None;
            self.comment_readers.clear();
        } else {
            self.sync_readers(window, cx);
        }
        if self.motion.tick(Instant::now(), cx.reduce_motion()) {
            window.request_animation_frame();
        }
        let now_ms = self.clock.elapsed().as_millis() as u64;
        if self.bars.dragging().is_some() && !cx.has_active_drag() {
            self.bars.settle(&self.motion, now_ms, cx.reduce_motion());
        }
        let opacity = self.bars.opacity(now_ms);
        if self.bars.is_animating() {
            window.request_animation_frame();
        }
        self.render_page(current, opacity, cx)
    }
}
