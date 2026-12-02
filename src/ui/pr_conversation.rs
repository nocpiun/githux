//! PR Conversation content, including the shared ordinary-comment read controller and
//! self-contained vertical scroll viewport aligned with Issue detail.

mod comments;

use std::{
    future::Future,
    pin::Pin,
    rc::Rc,
    sync::{Arc, mpsc},
    task::{Context as PollContext, Poll, Waker},
    time::{Duration, Instant, SystemTime},
};

use ely_core::theme::{ActiveTheme, TextSize};
use gpui::{
    AnyElement, App, AppContext, Context, Entity, FocusHandle, Focusable, IntoElement,
    ParentElement, Render, ScrollHandle, Styled, Subscription, Task, Window, div, prelude::*, px,
};

use crate::app::avatar::AvatarKey;
use crate::app::pages::PageAvatars;
use crate::content::PreparedBody;
use crate::data::RepositoryReadContext;
use crate::data::pr_conversation::{
    CachedConversation, CommentCollection, ConversationSession, LiveComments, LiveConversation,
    ReadingScope, Refresh,
};
use crate::domain::{
    error::GitHubError,
    issue_detail::{IssueAuthor, IssueDetailError},
    pr_conversation::{Conversation, Target, access_denied},
    repository::RepositoryLocator,
};
use crate::github::issue_detail::IssueDetailLimits;
use crate::network::{
    cancel::{CancellationToken, CancellationTokenSource},
    executor::BackgroundExecutorHandle,
};
use crate::storage::cache::CacheAuthorization;
use crate::ui::{
    compact_status,
    detail_timeline::{continue_at_end, handle_scroll_key, separator},
    issue_detail::{
        controller::{CommentsRequest, CommentsRequestMode, Controller},
        resolve_relative_issue_link,
    },
    page_layout::{PAGE_BOTTOM, PAGE_GUTTER},
    reader::{
        DocumentKind, ImageProvider, LinkTarget, MarkdownLayout, ReaderAction, ReaderView,
        ResourceContext,
    },
    scroll::{self, Bar, BarId, Bars, Motion, Placement, Style},
    work_item_chips::{DETAIL_COLUMN_MAX_WIDTH, render_description},
};

/// Typed navigation emitted by [`ConversationView`] and its host header.
#[derive(Clone, Debug)]
pub(crate) enum ConversationAction {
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
        locator: crate::domain::issue_detail::IssueLocator,
    },
    Reference {
        context: RepositoryReadContext,
        target: crate::domain::issue_detail::TimelineReferenceTarget,
    },
    External(String),
}

pub(crate) type OnConversationAction = Rc<dyn Fn(ConversationAction, &mut Window, &mut App)>;

struct BodyRead {
    cancel: CancellationTokenSource,
    cached: mpsc::Receiver<CachedConversation>,
    work: tokio::task::JoinHandle<Refresh<LiveConversation, GitHubError>>,
}

struct CommentRead {
    request: CommentsRequest,
    work: tokio::task::JoinHandle<Refresh<LiveComments, IssueDetailError>>,
}

pub(crate) struct ConversationView {
    session: ConversationSession,
    target: Target,
    executor: BackgroundExecutorHandle,
    avatars: PageAvatars,
    images: Option<Arc<dyn ImageProvider>>,
    on_action: Option<OnConversationAction>,
    summary: Option<Conversation>,
    reader: Option<Entity<ReaderView>>,
    error: Option<GitHubError>,
    pending: Option<BodyRead>,
    drain_task: Option<Task<()>>,
    repository: Option<u64>,
    cache_scope: Option<ReadingScope>,
    cache_authorization: Option<CacheAuthorization>,
    cached_body_at_ms: Option<i64>,
    cached_comments_partial: Option<bool>,
    comment_collection: Option<CommentCollection>,
    comments: Controller,
    comment_task: Option<CommentRead>,
    comment_readers: std::collections::HashMap<
        crate::domain::issue_detail::TimelineKey,
        (String, Entity<ReaderView>),
    >,

    focus: FocusHandle,
    scroll: ScrollHandle,
    motion: Motion<ScrollHandle>,
    bars: Bars,
    clock: Instant,
    now: SystemTime,
    _activation: Subscription,
    _visibility: Subscription,
}

impl ConversationView {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        session: ConversationSession,
        comments: Controller,
        target: Target,
        executor: BackgroundExecutorHandle,
        avatars: PageAvatars,
        images: Option<Arc<dyn ImageProvider>>,
        on_action: Option<OnConversationAction>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let scroll = ScrollHandle::new();
        let activation = cx.observe_window_activation(window, |view, _, cx| {
            scroll::cancel_region(&mut view.bars, &view.motion);
            view.cancel_reader_interactions(cx);
            cx.notify();
        });
        let visibility = cx.observe_window_visibility(window, |view, visibility, _, cx| {
            if !visibility.is_visible() {
                scroll::cancel_region(&mut view.bars, &view.motion);
                view.cancel_reader_interactions(cx);
            }
            cx.notify();
        });
        let mut view = Self {
            session,
            target,
            executor,
            avatars,
            images,
            on_action,
            summary: None,
            reader: None,
            error: None,
            pending: None,
            drain_task: None,
            repository: None,
            cache_scope: None,
            cache_authorization: None,
            cached_body_at_ms: None,
            cached_comments_partial: None,
            comment_collection: None,
            comments,
            comment_task: None,
            comment_readers: Default::default(),
            focus: cx.focus_handle().tab_stop(true),
            motion: Motion::new(scroll.clone()),
            scroll,
            bars: Bars::new(),
            clock: Instant::now(),
            now: SystemTime::now(),
            _activation: activation,
            _visibility: visibility,
        };
        view.refresh(window, cx);
        view
    }

    pub fn summary(&self) -> Option<&Conversation> {
        if self.is_current() && self.cache_is_authorized() {
            self.summary.as_ref()
        } else {
            None
        }
    }

    pub fn target(&self) -> &Target {
        &self.target
    }

    pub fn error(&self) -> Option<&GitHubError> {
        self.error.as_ref()
    }

    pub fn cached_body_at_ms(&self) -> Option<i64> {
        self.cached_body_at_ms
    }

    /// Returns the exact total comment count only when the comments collection is proven
    /// complete (loaded, no next-page cursor, not a partial cached replay, and no error).
    pub fn proven_complete_comments_count(&self) -> Option<u64> {
        (self.comments.comments_loaded
            && self.comments.comments_next.is_none()
            && self.cached_comments_partial != Some(true)
            && self.comments.comments_error.is_none())
        .then(|| {
            self.comments
                .activity
                .iter()
                .filter(|entry| {
                    matches!(
                        entry,
                        crate::domain::issue_detail::TimelineEntry::Comment(_)
                    )
                })
                .count() as u64
        })
    }

    pub fn now(&self) -> SystemTime {
        self.now
    }

    pub fn avatars(&self) -> &PageAvatars {
        &self.avatars
    }

    pub fn context(&self) -> &RepositoryReadContext {
        self.comments.context()
    }

    pub fn emit_action(&self, action: ConversationAction, window: &mut Window, cx: &mut App) {
        if let Some(callback) = &self.on_action {
            callback(action, window, cx);
        }
    }

    pub(crate) fn avatar_key(author: &IssueAuthor) -> Option<AvatarKey> {
        let id = author.id?;
        let url = author.avatar_url.clone()?;
        Some(AvatarKey::new("github.com", id, url))
    }

    fn cache_is_authorized(&self) -> bool {
        self.cache_authorization
            .as_ref()
            .is_none_or(CacheAuthorization::is_current)
    }

    pub fn is_current(&self) -> bool {
        self.session.verify()
    }

    pub fn is_refreshing(&self) -> bool {
        self.pending.is_some() || self.comments.comments_busy.is_some()
    }

    pub fn refresh(&mut self, window: &Window, cx: &mut Context<Self>) -> bool {
        if !self.is_current() || self.is_refreshing() {
            return false;
        }
        if !self.cache_is_authorized() {
            self.clear_conversation();
        }
        self.error = None;
        self.now = SystemTime::now();
        let (cancel, source) = CancellationToken::new();
        let session = self.session.clone();
        let read_cache = self.summary.is_none();
        let (sender, cached) = mpsc::channel();
        let Ok(work) = self.executor.spawn(async move {
            if read_cache
                && let Some(snapshot) = session
                    .cached(IssueDetailLimits::default(), cancel.clone())
                    .await
            {
                let _ = sender.send(snapshot);
            }
            session.refresh(cancel).await
        }) else {
            self.error = Some(request_interrupted());
            cx.notify();
            return false;
        };
        self.pending = Some(BodyRead {
            cancel: source,
            cached,
            work,
        });
        self.ensure_drain_task(window, cx);
        cx.notify();
        true
    }

    fn ensure_drain_task(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.drain_task.is_some() {
            return;
        }
        // Keep Tokio's completion waker on the worker side. GPUI drains responses using
        // its own scheduler, including when the Conversation tab is temporarily hidden.
        let timer = cx.background_executor().clone();
        self.drain_task = Some(cx.spawn_in(window, async move |view, cx| {
            loop {
                timer.timer(Duration::from_millis(15)).await;
                let keep_running = cx
                    .update(|window, cx| {
                        view.update(cx, |view, cx| {
                            view.drain_reads(window, cx);
                            let pending =
                                view.is_refreshing() || view.comments.has_commit_author_reads();
                            if !pending {
                                view.drain_task = None;
                            }
                            pending
                        })
                        .unwrap_or(false)
                    })
                    .unwrap_or(false);
                if !keep_running {
                    break;
                }
            }
        }));
    }

    fn drain_reads(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(read) = &mut self.pending {
            let refresh = poll_read(&mut read.work);
            let snapshot = read.cached.try_recv().ok();
            if let Some(snapshot) = snapshot {
                self.apply_cached(snapshot, window, cx);
            }
            if let Some(refresh) = refresh {
                self.finish(refresh.unwrap_or_else(|_| interrupted()), window, cx);
            }
        }
        if let Some(read) = &mut self.comment_task
            && let Some(refresh) = poll_read(&mut read.work)
        {
            let request = read.request.clone();
            self.comment_task = None;
            self.finish_comments(
                &request,
                refresh.unwrap_or_else(|_| interrupted()),
                window,
                cx,
            );
        }
        if self.is_current() && self.cache_is_authorized() {
            if self.comments.drain_commit_authors() {
                cx.notify();
            }
        } else {
            self.comments.cancel_commit_authors();
        }
    }

    fn apply_cached(
        &mut self,
        snapshot: CachedConversation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.is_current() || !snapshot.authorization.is_current() {
            return;
        }
        self.repository = Some(snapshot.scope.repository);
        self.cache_scope = Some(snapshot.scope);
        self.cache_authorization = Some(snapshot.authorization);
        self.cached_body_at_ms = Some(snapshot.verified_at_ms);
        self.set_summary(
            Conversation {
                target: self.target.clone(),
                reading: snapshot.reading,
            },
            window,
            cx,
        );
        if let Some(comments) = snapshot.comments {
            self.comments.activity = comments.entries;
            self.comments.comments_loaded = true;
            self.cached_comments_partial = Some(comments.partial);
            self.sync_comment_readers(window, cx);
        }
        cx.notify();
    }

    fn set_summary(&mut self, summary: Conversation, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .summary
            .as_ref()
            .and_then(|summary| summary.body.as_ref())
            != summary.body.as_ref()
        {
            self.reader = summary
                .body
                .as_ref()
                .map(|body| self.create_reader(body.clone(), window, cx));
        }
        self.summary = Some(summary);
    }

    fn finish(
        &mut self,
        refresh: Refresh<LiveConversation, GitHubError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.pending = None;
        let authorized = self.cache_is_authorized();
        if !authorized {
            self.clear_conversation();
        }
        let result = if self.is_current() && authorized {
            refresh.result
        } else {
            Err(GitHubError::StaleContext)
        };
        match result {
            Ok(live) => {
                if self.repository != live.repository {
                    self.clear_conversation();
                }
                self.repository = live.repository;
                self.cache_scope = live.cache_scope;
                self.cached_body_at_ms = None;
                self.set_summary(live.conversation, window, cx);
            }
            Err(error) => {
                if access_denied(&error)
                    || (self.cached_body_at_ms.is_some()
                        && (refresh.no_store
                            || !IssueDetailError::from(error.clone()).is_transient()))
                {
                    self.clear_conversation();
                }
                self.error = Some(error);
            }
        }
        if self.summary().is_some() {
            self.request_comments(CommentsRequestMode::Replace, window, cx);
        }
        cx.notify();
    }

    fn clear_conversation(&mut self) {
        self.summary = None;
        self.reader = None;
        self.repository = None;
        self.cache_scope = None;
        self.cache_authorization = None;
        self.cached_body_at_ms = None;
        self.clear_comments();
    }

    fn clear_comments(&mut self) {
        self.cached_comments_partial = None;
        self.comment_collection = None;
        self.comments.cancel_all();
        self.comments.cancel_commit_authors();
        self.comment_task = None;
        self.comments.activity.clear();
        self.comments.comments_loaded = false;
        self.comments.comments_next = None;
        self.comments.comments_error = None;
        self.comments.comments_failed_mode = None;
        self.comment_readers.clear();
    }

    #[cfg(test)]
    pub(crate) fn body_first_block_bounds(&self, cx: &App) -> Option<gpui::Bounds<gpui::Pixels>> {
        self.reader
            .as_ref()?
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
            .1
            .read(cx)
            .markdown()?
            .read(cx)
            .painted_content_bounds(0)
    }

    /// Painted link rectangles of the PR body, for a test click on a mention.
    #[cfg(test)]
    pub(crate) fn body_link_boxes(&self, cx: &App) -> Vec<gpui::Bounds<gpui::Pixels>> {
        self.reader
            .as_ref()
            .map(|reader| reader.read(cx).link_boxes(cx))
            .unwrap_or_default()
    }

    /// Painted link rectangles of every rendered comment reader.
    #[cfg(test)]
    pub(crate) fn comment_link_boxes(&self, cx: &App) -> Vec<gpui::Bounds<gpui::Pixels>> {
        self.comment_readers
            .values()
            .flat_map(|(_, reader)| reader.read(cx).link_boxes(cx))
            .collect()
    }

    fn create_reader(
        &self,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<ReaderView> {
        let view = cx.entity().downgrade();
        let link_view = view.clone();
        let repository = &self.target.repository;
        let context =
            ResourceContext::new(repository.owner(), repository.name(), "", "conversation.md");
        let images = self.images.clone();
        let read_context = self.context().clone();
        cx.new(|cx| {
            let mut reader = ReaderView::new(
                PreparedBody::Utf8 {
                    has_bom: text.starts_with('\u{feff}'),
                    text,
                },
                DocumentKind::Markdown,
                context,
                window,
                cx,
            );
            reader.set_markdown_layout(MarkdownLayout::FlushFlow, cx);
            reader.set_image_provider(images, cx);
            reader.on_layout_changed(Rc::new(move |_, cx| {
                let _ = view.update(cx, |_, cx| cx.notify());
            }));
            reader.on_action(Rc::new(move |ReaderAction::Link(target), window, cx| {
                let action = match target {
                    LinkTarget::User { login } => Some(ConversationAction::Author {
                        context: read_context.clone(),
                        login,
                    }),
                    LinkTarget::WorkReference(locator) => Some(ConversationAction::WorkReference {
                        context: read_context.clone(),
                        locator,
                    }),
                    LinkTarget::External { url } => Some(ConversationAction::External(url)),
                    LinkTarget::Repository(link) => resolve_relative_issue_link(
                        &link.owner,
                        &link.name,
                        &link.path,
                        link.anchor.as_deref(),
                    )
                    .map(ConversationAction::External),
                    _ => None,
                };
                if let Some(action) = action
                    && let Some(view) = link_view.upgrade()
                {
                    let view = view.read(cx);
                    if view.summary().is_some() {
                        if let Some(callback) = view.on_action.clone() {
                            callback(action, window, cx);
                        } else if let ConversationAction::External(url) = action {
                            cx.open_url(&url);
                        }
                    }
                }
            }));
            reader
        })
    }

    fn cancel_reader_interactions(&self, cx: &mut Context<Self>) {
        for reader in self
            .reader
            .iter()
            .chain(self.comment_readers.values().map(|(_, reader)| reader))
        {
            reader.update(cx, |reader, cx| reader.cancel_interactions(cx));
        }
    }

    pub fn suspend(&mut self, cx: &mut Context<Self>) {
        scroll::cancel_region(&mut self.bars, &self.motion);
        self.cancel_reader_interactions(cx);
    }

    #[cfg(test)]
    pub(crate) fn scroll_offset(&self) -> gpui::Point<gpui::Pixels> {
        self.scroll.offset()
    }

    #[cfg(test)]
    pub(crate) fn set_scroll_offset(&self, offset: gpui::Point<gpui::Pixels>) {
        self.scroll.set_offset(offset);
    }

    #[cfg(test)]
    pub(crate) fn max_scroll_offset(&self) -> gpui::Point<gpui::Pixels> {
        self.scroll.max_offset()
    }
}

impl Focusable for ConversationView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Drop for ConversationView {
    fn drop(&mut self) {
        self.comments.cancel_all();
        if let Some(read) = self.pending.take() {
            read.cancel.cancel();
        }
    }
}

impl Render for ConversationView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.drain_reads(window, cx);
        let colors = cx.theme().colors.clone();
        let text_sm = cx.theme().text_size(TextSize::Sm);
        if !self.is_current() {
            return div()
                .debug_selector(|| "pr-conversation-account-changed".into())
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(colors.surface)
                .text_color(colors.fg_subtle)
                .text_size(text_sm)
                .child("Sign in to read this pull request.")
                .into_any_element();
        }
        if !self.cache_is_authorized() {
            self.clear_conversation();
            self.error = Some(GitHubError::Forbidden);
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

        let body_content: AnyElement = if let Some(summary) = self.summary() {
            let body_card = render_description(
                "pr-conversation-body",
                "pr-conversation-empty-body",
                self.reader.clone(),
                "No description provided.",
                &summary.reactions,
                cx,
            );
            div()
                .w_full()
                .flex()
                .flex_col()
                .min_w_0()
                .child(
                    div()
                        .w_full()
                        .max_w(px(DETAIL_COLUMN_MAX_WIDTH))
                        .mx_auto()
                        .px(px(PAGE_GUTTER + 8.0))
                        .pt_4()
                        .pb_4()
                        .min_w_0()
                        .child(body_card),
                )
                .child(separator(cx))
                .child(
                    div()
                        .w_full()
                        .max_w(px(DETAIL_COLUMN_MAX_WIDTH))
                        .mx_auto()
                        .px(px(PAGE_GUTTER + 8.0))
                        .pb(px(PAGE_BOTTOM + 24.0))
                        .min_w_0()
                        .child(self.render_comments(summary, cx)),
                )
                .into_any_element()
        } else {
            let inner: AnyElement = if let Some(error) = &self.error {
                let view = cx.entity().downgrade();
                let label = "Could not read this pull request";
                div()
                    .w_full()
                    .py_12()
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap_2()
                    .text_color(colors.fg_subtle)
                    .child(compact_status::failed(
                        "pr-conversation-error",
                        label,
                        error.to_string(),
                        Some(move |window: &mut Window, cx: &mut App| {
                            let _ = view.update(cx, |view, cx| view.refresh(window, cx));
                        }),
                        None,
                        cx,
                    ))
                    .child(label)
                    .into_any_element()
            } else if self.is_refreshing() {
                div()
                    .w_full()
                    .py_12()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(compact_status::loading(
                        "pr-conversation-loading",
                        "Loading pull request",
                        cx,
                    ))
                    .into_any_element()
            } else {
                div()
                    .w_full()
                    .py_12()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(colors.fg_subtle)
                    .child("Pull request could not be loaded.")
                    .into_any_element()
            };
            div()
                .w_full()
                .max_w(px(DETAIL_COLUMN_MAX_WIDTH))
                .mx_auto()
                .px(px(PAGE_GUTTER + 8.0))
                .pt_4()
                .pb(px(PAGE_BOTTOM + 24.0))
                .child(inner)
                .into_any_element()
        };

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
        let bar = Bar {
            target: &self.motion,
            id: BarId {
                owner: cx.entity_id(),
                name: "pr-conversation-scrollbar",
                axis: gpui::Axis::Vertical,
            },
            placement: Placement::overlay(1.5, scroll::LIST_BAR_LANE),
            style: Style::DEFAULT,
            opacity,
            on_drag,
        }
        .render(cx);

        let weak = cx.entity().downgrade();
        let lease_key = format!("pr-conversation-visible-{}", cx.entity_id().as_u64());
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

        let weak = cx.weak_entity();
        let can_continue = self.can_continue_activity();
        div()
            .id("pr-conversation-root")
            .debug_selector(|| "pr-conversation".into())
            .track_focus(&self.focus)
            .size_full()
            .relative()
            .overflow_hidden()
            .bg(colors.surface)
            .text_color(colors.fg)
            .text_size(text_sm)
            .child(
                div()
                    .id("pr-conversation-viewport")
                    .debug_selector(|| "pr-conversation-viewport".into())
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .child(div().w_full().min_w_0().child(body_content)),
            )
            .child(scroll::wheel_overlay_with(
                "pr-conversation-wheel",
                scroll::WheelAxes::Vertical,
                self.motion.clone(),
                Instant::now,
            ))
            .when(can_continue, |root| {
                root.child(continue_at_end(self.scroll.clone(), move |window, cx| {
                    let _ = weak.update(cx, |view, cx| {
                        if view.can_continue_activity() {
                            view.request_comments(CommentsRequestMode::Append, window, cx);
                        }
                    });
                }))
            })
            .child(bar)
            .child(lease)
            .on_key_down(cx.listener(|view, event, window, cx| {
                handle_scroll_key(event, &view.focus, &view.scroll, &view.motion, window, cx);
            }))
            .on_hover(cx.listener(|view, hovered, _, cx| {
                if view.bars.hover(
                    *hovered,
                    view.clock.elapsed().as_millis() as u64,
                    cx.reduce_motion(),
                ) {
                    cx.notify();
                }
            }))
            .into_any_element()
    }
}

fn poll_read<T>(
    read: &mut tokio::task::JoinHandle<T>,
) -> Option<Result<T, tokio::task::JoinError>> {
    match Pin::new(read).poll(&mut PollContext::from_waker(Waker::noop())) {
        Poll::Ready(result) => Some(result),
        Poll::Pending => None,
    }
}

fn interrupted<T, E: From<GitHubError>>() -> Refresh<T, E> {
    Refresh {
        result: Err(request_interrupted().into()),
        no_store: false,
    }
}

fn request_interrupted() -> GitHubError {
    GitHubError::Network {
        message: "pull request request interrupted".into(),
    }
}
