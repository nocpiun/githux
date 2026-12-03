//! Standalone inbox view/controller adapter. Mounted by the Shell through `ui::notifications`;
//! the standalone preview/example also compiles this module.
//!
//! Row layout follows the owner-confirmed GitHub inbox reference: a narrow
//! left gutter (unread dot + subject icon) centred against a two-line block,
//! repository metadata above the main title, and a relative time on the right.
//! Read state is background + dot + weight, never a "Read"/"Unread" label.
// Preview/test-only APIs (`set_now`, `cancel_interactions`) remain for the developer preview.
#![allow(dead_code)]
#[cfg(test)]
mod tests;

use crate::data::notifications::{InboxSnapshot, Notifications, RequestKind};
use crate::domain::notification::{
    NotificationTarget, NotificationThread, SubjectKind, ThreadAction, ThreadActionState,
};
use crate::domain::repository::RepositoryIdentity;
use crate::network::executor::BackgroundExecutor;
use crate::ui::relative_time::relative_days as relative;
use crate::ui::scroll::{self, Bars, Motion};
use ely_core::{
    buttons::IconButton,
    motion::Spinner,
    primitives::{Icon, IconName, Tooltip},
    theme::{ActiveTheme, ControlSize, IconSize, TextSize},
};
use gpui::{
    AnyElement, App, Axis, Context, FocusHandle, Focusable, FontWeight, KeyDownEvent,
    ListAlignment, ListState, Render, Subscription, Window, div, prelude::*, px,
};
use std::{rc::Rc, sync::Arc, time::Instant};

/// Host checks this context and its tab/incarnation before opening Repository.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepositoryNavigation {
    pub context: crate::data::RepositoryReadContext,
    pub repository: RepositoryIdentity,
}
pub type OnRepository = Rc<dyn Fn(RepositoryNavigation, &mut Window, &mut App)>;

/// Host checks this context and its tab/incarnation before opening the
/// matched Issue/Pull Request target.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SubjectNavigation {
    pub context: crate::data::RepositoryReadContext,
    pub target: NotificationTarget,
}
pub type OnSubject = Rc<dyn Fn(SubjectNavigation, &mut Window, &mut App)>;
/// Host advertises which matched targets it can actually open. Unsupported
/// targets keep the plain, non-interactive title.
pub type CanOpenSubject = Rc<dyn Fn(&NotificationTarget) -> bool>;

pub struct NotificationsView {
    controller: Notifications,
    executor: Arc<BackgroundExecutor>,
    snapshot: InboxSnapshot,
    list: ListState,
    motion: Motion<scroll::InsetListTarget>,
    bars: Bars,
    content_insets: scroll::ListInsets,
    focus: FocusHandle,
    selected: Option<usize>,
    pending_reveal: Option<usize>,
    clock: Instant,
    now: std::time::SystemTime,
    fixed_now: bool,
    active: bool,
    shell_refresh: bool,
    time_task: Option<gpui::Task<()>>,
    authorization_task: Option<gpui::Task<()>>,
    cooldown_until: Option<Instant>,
    action_cooldown_until: Option<Instant>,
    pub(crate) continuation_guard: Option<scroll::ContinuationGuard>,
    cooldown_wake: Option<gpui::Task<()>>,
    on_repository: OnRepository,
    on_subject: Option<OnSubject>,
    can_open_subject: Option<CanOpenSubject>,
    _activation: Subscription,
    _visibility: Subscription,
    _release: Subscription,
}
impl NotificationsView {
    pub fn new(
        controller: Notifications,
        executor: Arc<BackgroundExecutor>,
        on_repository: OnRepository,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let content_insets = scroll::ListInsets::default();
        let list = ListState::new(0, ListAlignment::Top, px(160.0));
        let activation = cx.observe_window_activation(window, |view: &mut Self, window, cx| {
            if !window.is_window_active() {
                view.cancel_activity();
            }
            cx.notify();
        });
        let visibility =
            cx.observe_window_visibility(window, |view: &mut Self, visibility, _, cx| {
                if !visibility.is_visible() {
                    view.cancel_activity();
                }
                cx.notify();
            });
        let release = cx.on_release(|view, cx| view.leave(cx));
        let mut view = Self {
            controller,
            executor,
            snapshot: InboxSnapshot::default(),
            motion: Motion::new(scroll::InsetListTarget::new(
                list.clone(),
                content_insets.clone(),
            )),
            list,
            bars: Bars::new(),
            content_insets,
            focus: cx.focus_handle().tab_stop(true),
            selected: None,
            pending_reveal: None,
            clock: Instant::now(),
            now: std::time::SystemTime::now(),
            fixed_now: false,
            active: true,
            shell_refresh: false,
            time_task: None,
            authorization_task: None,
            cooldown_until: None,
            action_cooldown_until: None,
            continuation_guard: None,
            cooldown_wake: None,
            on_repository,
            on_subject: None,
            can_open_subject: None,
            _activation: activation,
            _visibility: visibility,
            _release: release,
        };
        view.sync(cx);
        view.request(RequestKind::First, cx);
        view
    }

    /// Inject a fixed wall clock for previews/tests. `None` resumes real time.
    pub fn set_now(&mut self, now: Option<std::time::SystemTime>, cx: &mut Context<Self>) {
        self.fixed_now = now.is_some();
        self.now = now.unwrap_or_else(std::time::SystemTime::now);
        self.time_task = None;
        cx.notify();
    }

    /// Install the host callback and its supported-kind advertisement. A
    /// target is only exposed as a link when the host says it can open it;
    /// the host remains responsible for tab/incarnation and account checks.
    pub fn on_subject(&mut self, callback: OnSubject, can_open: CanOpenSubject) {
        self.on_subject = Some(callback);
        self.can_open_subject = Some(can_open);
    }

    fn subject_is_supported(&self, target: &NotificationTarget) -> bool {
        self.on_subject.is_some()
            && self
                .can_open_subject
                .as_ref()
                .is_some_and(|can_open| can_open(target))
    }

    /// A retained page's host calls this when switching tabs. No elapsed-time
    /// timer or scroll animation runs for an inactive page.
    pub(crate) fn use_shell_refresh(&mut self) {
        self.shell_refresh = true;
    }

    pub fn set_active(&mut self, active: bool, cx: &mut Context<Self>) {
        self.active = active;
        if !active {
            self.cancel_activity();
        } else if self.resume_needed() {
            // Leaving before the first response cancels the request and clears `busy` without
            // setting `loaded`. Returning to the retained tab must therefore resume that initial
            // read, or the inbox stays blank until the user presses Refresh. A successfully loaded
            // snapshot is reused untouched, so ordinary tab switching never re-reads.
            self.request(self.resume_kind(), cx);
        }
        cx.notify();
    }

    /// True when the retained view never completed its first read and has no request running.
    /// A confirmed empty inbox (`loaded`, zero rows, no error) is a real result and is not resumed.
    fn resume_needed(&self) -> bool {
        (!self.snapshot.loaded || self.snapshot.historical_at_ms.is_some())
            && self.snapshot.busy.is_none()
            && self.snapshot.error.is_none()
            && self.snapshot.partial.is_empty()
    }

    /// An interrupted initial read restarts as `First`; the controller rejects a duplicate first
    /// load, so this is safe even if a race already restarted it.
    fn resume_kind(&self) -> RequestKind {
        if self.snapshot.loaded {
            RequestKind::Refresh
        } else {
            RequestKind::First
        }
    }

    pub fn cancel_interactions(&mut self, cx: &mut Context<Self>) {
        self.cancel_activity();
        cx.notify();
    }

    pub fn is_refreshing(&self) -> bool {
        self.snapshot.busy.is_some() && self.controller.verify()
    }

    pub fn is_cooling(&self) -> bool {
        self.cooldown_until
            .is_some_and(|deadline| deadline > Instant::now())
    }

    pub fn controller_is_current(&self) -> bool {
        self.controller.verify()
    }

    /// Triggers an inbox refresh if the controller is current, idle and outside server cooldown.
    /// Duplicate clicks while refreshing or cooling are ignored without setting an error.
    pub fn refresh(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.controller.verify() || self.is_refreshing() || self.is_cooling() {
            return false;
        }
        self.request(RequestKind::Refresh, cx);
        self.snapshot.busy.is_some()
    }

    fn cancel_activity(&mut self) {
        self.time_task = None;
        self.authorization_task = None;
        self.cooldown_wake = None;
        scroll::cancel_region(&mut self.bars, &self.motion);
    }

    /// Host calls this when the retained page becomes hidden: stop both the
    /// interaction animation and the request (its result can no longer publish).
    pub fn leave(&mut self, _cx: &mut App) {
        self.controller.cancel();
        self.snapshot = self.controller.snapshot();
        self.cancel_activity();
    }

    /// Keep a single low-frequency clock tick while rows are visible so "Just
    /// now" advances without any GitHub request. Hidden/released views stop it,
    /// and the remaining poll cooldown wake-up is re-armed on reactivation.
    fn sync_time_task(&mut self, window: &Window, cx: &mut Context<Self>) {
        if !self.active || !window.is_window_active() || !window.is_visible() {
            self.cancel_activity();
            return;
        }
        self.sync_cooldown_wake(cx);
        self.sync_authorization_task(cx);
        if self.fixed_now || self.snapshot.items.is_empty() {
            self.time_task = None;
            return;
        }
        if self.time_task.is_none() {
            self.now = std::time::SystemTime::now();
            self.time_task = Some(cx.spawn(async |this, cx| {
                loop {
                    cx.background_executor()
                        .timer(std::time::Duration::from_secs(30))
                        .await;
                    if this
                        .update(cx, |view, cx| {
                            view.now = std::time::SystemTime::now();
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

    // Invalidating a cache ticket is atomic. While the window is idle, check
    // it on a short timer so a revoked row is retired without user input.
    fn sync_authorization_task(&mut self, cx: &mut Context<Self>) {
        if !self.snapshot.has_display_authorization() || self.snapshot.items.is_empty() {
            self.authorization_task = None;
        } else if self.authorization_task.is_none() {
            self.authorization_task = Some(cx.spawn(async |this, cx| {
                loop {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(250))
                        .await;
                    let current = this.update(cx, |view, cx| {
                        if view.controller.verify() && view.snapshot.display_is_current() {
                            return true;
                        }
                        view.sync(cx);
                        false
                    });
                    if !matches!(current, Ok(true)) {
                        break;
                    }
                }
            }));
        }
    }

    /// Cancelling interaction animation also drops the cooldown wake-up. Arming
    /// is therefore idempotent and runs on every active render, so a window that
    /// was deactivated mid-cooldown can still re-enable Refresh when it expires.
    fn sync_cooldown_wake(&mut self, cx: &mut Context<Self>) {
        if self.cooldown_wake.is_some() {
            return;
        }
        // Wake at the earliest of the poll and action cooldowns so an expired
        // rate-limit deadline re-enables the per-item buttons without a request.
        let now = Instant::now();
        let future = |deadline: Option<Instant>| deadline.filter(|deadline| *deadline > now);
        let deadline = match (
            future(self.cooldown_until),
            future(self.action_cooldown_until),
        ) {
            (Some(poll), Some(action)) => Some(poll.min(action)),
            (poll, action) => poll.or(action),
        };
        let Some(deadline) = deadline else {
            return;
        };
        let remaining = deadline.saturating_duration_since(now);
        self.cooldown_wake = Some(cx.spawn(async move |weak, cx| {
            cx.background_executor().timer(remaining).await;
            let _ = weak.update(cx, |view, cx| {
                // Clear the completed task before notifying so a longer
                // outstanding poll/action deadline gets its own wake-up too.
                view.cooldown_wake = None;
                view.sync_cooldown_wake(cx);
                cx.notify();
            });
        }));
    }

    fn sync(&mut self, cx: &mut Context<Self>) {
        let previous = std::mem::take(&mut self.snapshot);
        self.snapshot = self.controller.snapshot();
        let old_len = previous.items.len();
        let len = self.snapshot.items.len();
        if self.snapshot.items.starts_with(&previous.items) {
            if len > old_len {
                self.list.splice(old_len..old_len, len - old_len);
            }
        } else {
            self.pending_reveal = None;
            self.content_insets.invalidate_hint();
            self.list.splice(0..old_len, len);
        }
        self.selected = self.selected.filter(|index| *index < len);
        self.cooldown_until = Instant::now().checked_add(std::time::Duration::from_secs(
            self.snapshot.cooldown_seconds,
        ));
        self.action_cooldown_until = Instant::now().checked_add(std::time::Duration::from_secs(
            self.snapshot.action_cooldown_seconds,
        ));
        self.cooldown_wake = None;
        self.sync_cooldown_wake(cx);
        cx.notify();
    }

    fn can_continue(&self) -> bool {
        self.active
            && self.snapshot.has_more
            && self.snapshot.busy.is_none()
            && self.snapshot.error.is_none()
            && self.snapshot.display_is_current()
            && self.controller.verify()
            && !self
                .action_cooldown_until
                .is_some_and(|deadline| deadline > Instant::now())
    }

    fn request(&mut self, kind: RequestKind, cx: &mut Context<Self>) {
        let request = match self.controller.begin(kind) {
            Ok(Some(request)) => request,
            Ok(None) => return,
            Err(error) => {
                self.snapshot = self.controller.snapshot();
                self.snapshot.error = Some(error);
                cx.notify();
                return;
            }
        };
        self.sync(cx);
        let controller = self.controller.clone();
        let (history_tx, history_rx) = tokio::sync::oneshot::channel();
        let (tx, rx) = tokio::sync::oneshot::channel();
        if self
            .executor
            .handle()
            .spawn(async move {
                controller
                    .execute_with_history(request, || {
                        let _ = history_tx.send(());
                    })
                    .await;
                let _ = tx.send(());
            })
            .is_err()
        {
            self.controller.cancel();
            self.sync(cx);
            self.snapshot.error = Some(
                crate::domain::error::GitHubError::Network {
                    message: "request executor closed".into(),
                }
                .into(),
            );
            return;
        }
        cx.spawn(async move |weak, cx| {
            if history_rx.await.is_ok() {
                let _ = weak.update(cx, |view, cx| view.sync(cx));
            }
            if rx.await.is_ok() {
                let _ = weak.update(cx, |view, cx| view.sync(cx));
            }
        })
        .detach();
    }

    fn run_thread_action(
        &mut self,
        thread_id: String,
        action: ThreadAction,
        cx: &mut Context<Self>,
    ) {
        if !self.snapshot.display_is_current() {
            self.sync(cx);
            return;
        }
        let request = match self.controller.begin_thread_action(&thread_id, action) {
            Ok(Some(request)) => request,
            Ok(None) | Err(_) => {
                // Busy, cooldown, stale context or an already-Done thread: no
                // duplicate request and no optimistic local change.
                self.sync(cx);
                return;
            }
        };
        self.sync(cx);
        let controller = self.controller.clone();
        let (tx, rx) = tokio::sync::oneshot::channel();
        let spawned = self.executor.handle().spawn(async move {
            controller.execute_thread_action(request).await;
            let _ = tx.send(());
        });
        if spawned.is_err() {
            self.sync(cx);
            return;
        }
        cx.spawn(async move |weak, cx| {
            if rx.await.is_ok() {
                let _ = weak.update(cx, |view, cx| view.sync(cx));
            }
        })
        .detach();
    }

    /// Row background and keyboard Enter activate the row's primary target: the
    /// verified Issue/PR when the host supports it, otherwise the row's known
    /// repository. It never guesses a detail target for other subject kinds.
    fn open_primary(&self, index: usize, window: &mut Window, cx: &mut App) {
        if !self.controller.verify() || !self.snapshot.display_is_current() {
            return;
        }
        let Some(item) = self.snapshot.items.get(index) else {
            return;
        };
        let context = self.controller.context().clone();
        if let Some(target) = item
            .target()
            .filter(|target| self.subject_is_supported(target))
        {
            if let Some(callback) = &self.on_subject {
                callback(SubjectNavigation { context, target }, window, cx);
            }
        } else {
            (self.on_repository)(
                RepositoryNavigation {
                    context,
                    repository: item.repository.clone(),
                },
                window,
                cx,
            );
        }
    }

    fn navigate(&self, index: usize, window: &mut Window, cx: &mut App) {
        if self.controller.verify()
            && self.snapshot.display_is_current()
            && let Some(item) = self.snapshot.items.get(index)
        {
            (self.on_repository)(
                RepositoryNavigation {
                    context: self.controller.context().clone(),
                    repository: item.repository.clone(),
                },
                window,
                cx,
            );
        }
    }

    /// A title click only navigates when the domain matcher confirmed the
    /// subject belongs to this thread's repository and type. A stale account
    /// session refuses the callback even if an old row is still on screen.
    fn navigate_subject(&self, index: usize, window: &mut Window, cx: &mut App) {
        if !self.controller.verify() || !self.snapshot.display_is_current() {
            return;
        }
        let Some(target) = self
            .snapshot
            .items
            .get(index)
            .and_then(NotificationThread::target)
        else {
            return;
        };
        if let Some(callback) = &self.on_subject {
            callback(
                SubjectNavigation {
                    context: self.controller.context().clone(),
                    target,
                },
                window,
                cx,
            );
        }
    }

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.focus.is_focused(window) {
            return;
        }
        let len = self.snapshot.items.len();
        if len == 0 {
            return;
        }
        let current = self.selected.unwrap_or(0);
        let index = match event.keystroke.key.as_str() {
            "down" => Some(if self.selected.is_none() {
                0
            } else {
                (current + 1).min(len - 1)
            }),
            "up" => Some(current.saturating_sub(1)),
            "home" => Some(0),
            "end" => Some(len - 1),
            "pagedown" => Some((current + 6).min(len - 1)),
            "pageup" => Some(current.saturating_sub(6)),
            // Enter follows the same primary target as the row background: a
            // verified Issue/PR when supported, otherwise the repository.
            "enter" => {
                self.open_primary(current, window, cx);
                cx.stop_propagation();
                None
            }
            "escape" => {
                self.cancel_activity();
                cx.notify();
                None
            }
            _ => None,
        };
        if let Some(index) = index {
            self.selected = Some(index);
            self.motion.cancel();
            self.pending_reveal = Some(index);
            cx.stop_propagation();
            cx.notify();
        }
    }

    fn row(&self, item: &NotificationThread, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors.clone();
        let small = cx.theme().text_size(TextSize::Xs);
        let selected = self.selected == Some(index);
        let (icon, type_label) = match item.subject.kind {
            SubjectKind::Issue => (IconName::CircleDot, "Issue"),
            SubjectKind::PullRequest => (IconName::GitPullRequest, "Pull request"),
            SubjectKind::Commit => (IconName::GitCommitHorizontal, "Commit"),
            SubjectKind::Release => (IconName::Tag, "Release"),
            SubjectKind::Discussion => (IconName::MessageSquare, "Discussion"),
            SubjectKind::Unknown(_) => (IconName::Bell, "Notification"),
        };
        let repository = format!(
            "{}/{}",
            item.repository.locator().owner(),
            item.repository.locator().name()
        );
        let reason = reason_label(&item.reason);
        let read_state = match (self.snapshot.historical_at_ms.is_some(), item.unread) {
            (true, true) => "Previously unread",
            (true, false) => "Previously read",
            (false, true) => "Unread",
            (false, false) => "Read",
        };
        let aria = format!(
            "{read_state} notification, {}, {repository}, {}, {}",
            type_label,
            item.subject.title,
            relative(Some(&item.updated_at), self.now)
        );
        let weak = cx.entity().downgrade();
        // The stretch belongs to this non-interactive slot, not to the link: a link that grows
        // would put its pointer, underline, tooltip and click on the row's trailing blank space
        // instead of on the repository name.
        let repo_link = div()
            .flex()
            .items_center()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .child(
                div()
                    .id(("notification-repository", index))
                    .debug_selector(move || format!("notification-repository-{index}"))
                    .role(gpui::Role::Link)
                    .aria_label(format!("Open repository {repository}"))
                    .tab_index(0)
                    .min_w_0()
                    .max_w_full()
                    .truncate()
                    .cursor_pointer()
                    .hover(|style| style.underline())
                    .tooltip(text_tooltip(
                        repository.clone(),
                        format!("notification-repository-{index}-tooltip"),
                    ))
                    .on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        let _ = weak.update(cx, |view, cx| view.navigate(index, window, cx));
                    })
                    .child(repository.clone()),
            );

        // Read state is background + dot + title weight. The unread dot keeps
        // its own gutter so the subject icon stays centred across read states.
        let base_bg = read_state_background(item.unread, selected, false, &colors);
        let hover_bg = read_state_background(item.unread, selected, true, &colors);
        let unread_dot = div()
            .id(("notification-dot", index))
            .debug_selector(move || format!("notification-dot-{index}"))
            .flex_none()
            .size(px(6.0))
            .rounded_full()
            .bg(if item.unread {
                unread_dot_color(&colors)
            } else {
                gpui::transparent_black()
            });

        let subject_icon = div()
            .id(("notification-icon", index))
            .debug_selector(move || format!("notification-icon-{index}"))
            .flex_none()
            .h(cx.theme().control_height(ControlSize::Sm))
            .flex()
            .items_center()
            .justify_center()
            .tooltip(Tooltip::text(format!("{type_label} · {reason}")))
            .aria_label(format!("{type_label}: {reason}"))
            .child(Icon::new(icon).size(IconSize::Sm).color(colors.fg_muted));

        // The title's hit target is its text, not the rest of the line. The
        // non-interactive slot below owns the stretch; the nested text keeps
        // native truncation and carries the pointer/underline/click itself, so
        // hovering the trailing blank does not promise a title action.
        let matched_target = item.target();
        let tooltip = title_tooltip(&item.subject.title, matched_target.as_ref());
        let mut title_text = div()
            .id(("notification-title", index))
            .debug_selector(move || format!("notification-title-{index}"))
            .min_w_0()
            .max_w_full()
            .truncate()
            .font_weight(if item.unread {
                FontWeight::MEDIUM
            } else {
                FontWeight::NORMAL
            })
            .tooltip(text_tooltip(
                tooltip,
                format!("notification-title-{index}-tooltip"),
            ))
            .child(item.subject.title.clone());
        if let Some(target) = matched_target
            .as_ref()
            .filter(|target| self.subject_is_supported(target))
        {
            let number = target.number();
            let label = format!("Open {} #{number} in {repository}", target.noun());
            let weak = cx.entity().downgrade();
            title_text = title_text
                .role(gpui::Role::Link)
                .aria_label(label)
                .tab_index(0)
                .cursor_pointer()
                .hover(|style| style.underline())
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    let _ = weak.update(cx, |view, cx| view.navigate_subject(index, window, cx));
                });
        } else {
            // An unreliable or unsupported subject keeps the title inert, even
            // though the surrounding row background has a repository fallback:
            // pressing the text itself must not silently become a repo click.
            title_text = title_text.on_click(|_, _, cx| cx.stop_propagation());
        }
        let title = div()
            .debug_selector(move || format!("notification-title-slot-{index}"))
            .flex()
            .items_center()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .child(title_text);

        let time = div()
            .id(("notification-time", index))
            .debug_selector(move || format!("notification-time-{index}"))
            .flex_none()
            .text_size(small)
            .text_color(colors.fg_subtle)
            .tooltip(Tooltip::text(item.updated_at.clone()))
            .aria_label(format!("Updated {}", item.updated_at))
            .child(relative(Some(&item.updated_at), self.now));

        let actions = self.actions(item, index, cx);
        let right = div()
            .flex_none()
            .w(px(112.0))
            .flex()
            .flex_col()
            .items_end()
            .gap_1()
            .child(time)
            .child(actions);

        let weak = cx.entity().downgrade();
        div()
            .id(("notification-row", index))
            .debug_selector(move || format!("notification-row-{index}"))
            .role(gpui::Role::ListItem)
            .aria_label(aria)
            .text_size(cx.theme().text_size(TextSize::Sm))
            .w_full()
            .min_w_0()
            .overflow_hidden()
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .py_2()
            .border_b_1()
            .border_color(colors.border)
            .bg(base_bg)
            .cursor_pointer()
            .hover(move |style| style.bg(hover_bg))
            // The blank row is the primary action. Links and per-row actions
            // stop propagation so a click reaches exactly one destination.
            .on_click(move |_, window, cx| {
                cx.stop_propagation();
                let _ = weak.update(cx, |view, cx| view.open_primary(index, window, cx));
            })
            .child(unread_dot)
            .child(subject_icon)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .debug_selector(move || format!("notification-content-{index}"))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .w_full()
                            .min_w_0()
                            .overflow_hidden()
                            .gap_2()
                            .text_size(small)
                            .text_color(colors.fg_subtle)
                            .child(repo_link),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .w_full()
                            .min_w_0()
                            .overflow_hidden()
                            .gap_2()
                            .child(title),
                    ),
            )
            .child(right)
            .into_any_element()
    }

    /// Whether a per-item control is currently usable. Cooldowns are derived
    /// from live deadlines, so an elapsed server cooldown unlocks the buttons
    /// as soon as its wake-up repaints, without any further network request.
    fn action_available(&self, thread_id: &str, action: ThreadAction) -> bool {
        let state = self.snapshot.thread_states.get(thread_id);
        let busy = matches!(state, Some(ThreadActionState::Busy(_)));
        let cooling = self
            .action_cooldown_until
            .is_some_and(|deadline| deadline > Instant::now());
        let unsubscribed = matches!(
            state,
            Some(ThreadActionState::UnsubscribedPendingDone { .. })
        );
        !busy && !cooling && !(action == ThreadAction::Unsubscribe && unsubscribed)
    }

    /// Two always-visible compact actions: Done and Unsubscribe. A successful
    /// action never mutates the row locally here – the controller publishes the
    /// new snapshot. Save for later is omitted while no public API exists; a
    /// permanently disabled control would advertise an action that cannot work.
    fn actions(
        &self,
        item: &NotificationThread,
        index: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let state = self.snapshot.thread_states.get(&item.id).cloned();
        let action_cooling = self
            .action_cooldown_until
            .is_some_and(|deadline| deadline > Instant::now());
        let unsubscribed_pending = matches!(
            state,
            Some(ThreadActionState::UnsubscribedPendingDone { .. })
        );
        let blocked = self.snapshot.historical_at_ms.is_some()
            || action_cooling
            || matches!(state, Some(ThreadActionState::Busy(_)));
        let busy_action = match state {
            Some(ThreadActionState::Busy(action)) => Some(action),
            _ => None,
        };
        let warning = match &state {
            Some(ThreadActionState::Failed { action, error }) => {
                Some((*action, format!("{error} {}", error.recovery())))
            }
            Some(ThreadActionState::UnsubscribedPendingDone { error }) => Some((
                ThreadAction::Done,
                format!(
                    "Unsubscribed; finish removing from the inbox. {error} {}",
                    error.recovery()
                ),
            )),
            _ => None,
        };
        let mut row = div()
            .id(("notification-actions", index))
            .flex()
            .items_center()
            .gap(px(2.0))
            .debug_selector(move || format!("notification-actions-{index}"))
            // The action column is its own hit area even while a button is
            // disabled or busy: a press there must not fall through to the row's
            // primary navigation.
            .on_click(|_, _, cx| cx.stop_propagation());
        if let Some((action, tooltip)) = warning {
            let thread_id = item.id.clone();
            let weak = cx.entity().downgrade();
            row = row.child(
                IconButton::new(
                    ("notification-action-warning", index),
                    IconName::TriangleAlert,
                )
                .size(ControlSize::Sm)
                .tooltip(tooltip)
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    let thread_id = thread_id.clone();
                    let _ =
                        weak.update(cx, |view, cx| view.run_thread_action(thread_id, action, cx));
                }),
            );
        }
        for action in [ThreadAction::Done, ThreadAction::Unsubscribe] {
            let (id, icon, label, enabled) = match action {
                ThreadAction::Done => (
                    format!("notification-action-done-{index}"),
                    IconName::Check,
                    "Done",
                    !blocked,
                ),
                ThreadAction::Unsubscribe => (
                    format!("notification-action-unsubscribe-{index}"),
                    IconName::EyeOff,
                    "Unsubscribe",
                    // The ignore is already confirmed; only Done may be retried.
                    !blocked && !unsubscribed_pending,
                ),
            };
            let debug = id.clone();
            let thread_id = item.id.clone();
            let weak = cx.entity().downgrade();
            let cell: AnyElement = if busy_action == Some(action) {
                div()
                    .id(id)
                    .debug_selector(move || debug.clone())
                    .role(gpui::Role::ProgressIndicator)
                    .aria_label(format!("{label} in progress"))
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(cx.theme().control_height(ControlSize::Sm))
                    .child(Spinner::new(("notification-action-spinner", index)).size(IconSize::Xs))
                    .into_any_element()
            } else {
                div()
                    .debug_selector(move || debug.clone())
                    .child(
                        IconButton::new(id, icon)
                            .size(ControlSize::Sm)
                            .disabled(!enabled)
                            .tooltip(label)
                            .on_click(move |_, _, cx| {
                                cx.stop_propagation();
                                let thread_id = thread_id.clone();
                                let _ = weak.update(cx, |view, cx| {
                                    view.run_thread_action(thread_id, action, cx)
                                });
                            }),
                    )
                    .into_any_element()
            };
            row = row.child(cell);
        }
        row.into_any_element()
    }
}
impl Focusable for NotificationsView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
impl Render for NotificationsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_time_task(window, cx);
        // A continuation is checked against the measured list below. Retire stale
        // content before exposing its rows or considering its cursor.
        if !self.controller.verify() && (self.snapshot.loaded || self.snapshot.busy.is_some()) {
            self.controller.cancel();
            self.sync(cx);
        } else if !self.snapshot.display_is_current() {
            self.sync(cx);
        }
        let now = self.clock.elapsed().as_millis() as u64;
        let reduced = cx.reduce_motion();
        if self.motion.tick(Instant::now(), reduced) {
            window.request_animation_frame();
        }
        if let Some(index) = self
            .pending_reveal
            .take()
            .filter(|index| *index < self.snapshot.items.len())
        {
            if self.list.bounds_for_item(index).is_some() {
                self.list.scroll_to_reveal_item(index);
            } else {
                // An unmeasured tail has no usable pixel bottom yet. Let native
                // layout start at the target and backfill; measured rows retain
                // nearest reveal so arrows do not jump an already visible row.
                self.list.scroll_to(gpui::ListOffset {
                    item_ix: index,
                    offset_in_item: px(0.0),
                });
            }
        }
        if !cx.has_active_drag() {
            self.bars.settle(&self.motion, now, reduced);
        }
        let opacity = self.bars.opacity(now);
        if self.bars.is_animating() {
            window.request_animation_frame();
        }
        let colors = cx.theme().colors.clone();
        let insets = scroll::ContentInsets::new(px(0.0), px(crate::ui::page_layout::PAGE_BOTTOM));
        insets.sync(
            &self.list,
            self.snapshot.items.len(),
            &mut self.content_insets,
        );
        let snapshot = &self.snapshot;
        let busy = snapshot.busy.is_some();
        let loaded = snapshot.items.len();
        let cooling = self
            .cooldown_until
            .is_some_and(|deadline| deadline > Instant::now());
        let refresh = IconButton::new("notifications-refresh", IconName::RotateCw)
            .size(ControlSize::Sm)
            .disabled(busy || cooling)
            .tooltip(if cooling {
                "Refresh available after the server cooldown"
            } else {
                "Refresh unread notifications"
            })
            .on_click({
                let weak = cx.entity().downgrade();
                move |_, _, cx| {
                    let _ = weak.update(cx, |view, cx| view.request(RequestKind::Refresh, cx));
                }
            });
        let header = div()
            .debug_selector(|| "notifications-header".into())
            .flex_none()
            .flex()
            .items_center()
            .gap_2()
            // Same heading slot as Home: the page body owns the 16px gutter, and the title row
            // adds Home's own 8px inner inset (`home-header` px_2), so the two titles start at
            // the same x. The rows and the empty state keep only the gutter, exactly like Home's
            // rows — they must not inherit this title-only inset.
            .h(px(crate::ui::page_layout::PAGE_HEADER_HEIGHT))
            .px(px(crate::ui::page_layout::PAGE_HEADER_INSET))
            .child(
                div()
                    .debug_selector(|| "notifications-title".into())
                    .flex_1()
                    .min_w_0()
                    .text_size(cx.theme().text_size(TextSize::Lg))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Notifications"),
            )
            .child(
                div()
                    .id("notifications-loaded")
                    .debug_selector(|| "notifications-loaded".into())
                    .text_size(cx.theme().text_size(TextSize::Xs))
                    .text_color(colors.fg_subtle)
                    .tooltip(Tooltip::text(format!(
                        "{loaded} loaded in this view; not a remote total"
                    )))
                    .aria_label(format!("{loaded} loaded"))
                    .child(if snapshot.loaded {
                        format!("{loaded}")
                    } else {
                        String::new()
                    }),
            )
            .when(!self.shell_refresh, |header| {
                header.child(
                    div()
                        .debug_selector(|| "notifications-refresh-slot".into())
                        .flex_none()
                        .child(if busy {
                            div()
                                .child(Spinner::new("notifications-loading").size(IconSize::Sm))
                                .into_any_element()
                        } else {
                            refresh.into_any_element()
                        }),
                )
            });
        let retry_more = snapshot.failed_request == Some(RequestKind::More);
        let error = snapshot.error.as_ref().filter(|_| !busy).map(|error| {
            let reason = format!("{} {}", error, error.recovery());
            let (kind, scope, cooling) = if retry_more {
                (
                    RequestKind::More,
                    "loading more notifications",
                    self.action_cooldown_until
                        .is_some_and(|deadline| deadline > Instant::now()),
                )
            } else {
                (RequestKind::Refresh, "notifications", cooling)
            };
            let weak = cx.weak_entity();
            if error.is_transient() {
                crate::ui::compact_status::retry(
                    "notifications-error",
                    scope,
                    reason,
                    cooling,
                    move |_, cx| {
                        let _ = weak.update(cx, |view, cx| view.request(kind, cx));
                    },
                )
            } else {
                crate::ui::compact_status::failed(
                    "notifications-error",
                    "Notifications could not be loaded",
                    reason,
                    None::<fn(&mut Window, &mut App)>,
                    Some("notifications-error"),
                    cx,
                )
            }
        });
        let historical = snapshot
            .historical_at_ms
            .filter(|_| {
                !busy
                    && !retry_more
                    && snapshot
                        .error
                        .as_ref()
                        .is_some_and(|error| error.is_transient())
            })
            .map(|stamp| {
                crate::ui::compact_status::cached(
                    "notifications-saved",
                    crate::ui::relative_time::snapshot_time(stamp, self.now),
                    cx,
                )
            });
        let coverage = (!busy)
            .then(|| notification_coverage(&snapshot.partial))
            .flatten()
            .map(|reason| {
                crate::ui::compact_status::failed(
                    "notifications-partial",
                    "Some notifications may be missing",
                    reason,
                    None::<fn(&mut Window, &mut App)>,
                    Some("notifications-partial"),
                    cx,
                )
            });
        let empty = snapshot.is_empty();
        let no_rows = snapshot.items.is_empty();
        let count = snapshot.items.len();
        let continuation = self.can_continue().then(|| {
            let list = self.list.clone();
            let weak = cx.weak_entity();
            scroll::on_viewport_end(
                move |bottom| {
                    count.checked_sub(1).is_none_or(|last| {
                        list.bounds_for_item(last)
                            .is_some_and(|row| row.bottom() <= bottom + px(1.0))
                    })
                },
                move |_, cx| {
                    let _ = weak.update(cx, |view, cx| {
                        if view.can_continue()
                            && view
                                .continuation_guard
                                .as_ref()
                                .is_none_or(|allow| allow(cx))
                        {
                            view.request(RequestKind::More, cx);
                        }
                    });
                },
            )
        });
        let list = gpui::list(
            self.list.clone(),
            cx.processor(move |view, index, _, cx| {
                view.snapshot
                    .items
                    .get(index)
                    .cloned()
                    .map(|item| insets.item(index, count, view.row(&item, index, cx)))
                    .unwrap_or_else(|| div().into_any_element())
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
                name: "notifications-y",
                axis: Axis::Vertical,
            },
            placement: scroll::Placement::overlay(1.5, scroll::LIST_BAR_LANE)
                .with_track_insets(insets.top, insets.bottom),
            style: scroll::Style::DEFAULT,
            opacity,
            on_drag,
        }
        .render(cx);
        let viewport = div()
            .id("notifications-rows")
            .debug_selector(|| "notifications-rows".into())
            .track_focus(&self.focus)
            .role(gpui::Role::List)
            .aria_label(if snapshot.historical_at_ms.is_some() {
                "Saved notifications. Arrow keys select; Enter opens the selected target."
            } else {
                "Unread notifications. Arrow keys select; Enter opens the selected target."
            })
            .relative()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .overflow_hidden()
            .child(if empty {
                div()
                    .p_3()
                    .text_color(colors.fg_subtle)
                    .child("No unread notifications")
                    .into_any_element()
            } else if no_rows {
                div().into_any_element()
            } else {
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left_0()
                    .right(px(scroll::LIST_BAR_LANE))
                    .overflow_hidden()
                    .debug_selector(|| "notifications-list-viewport".into())
                    .child(list)
                    .into_any_element()
            })
            .children(continuation)
            .child(scroll::wheel_overlay_with(
                "notifications-wheel",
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
            .on_key_down(cx.listener(Self::key_down));
        div()
            .debug_selector(|| "notifications-view".into())
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .flex()
            .flex_col()
            // Preserve horizontal/title alignment, but let scrolling content reach
            // the bottom edge instead of reserving a fixed blank strip there.
            .px(px(crate::ui::page_layout::PAGE_GUTTER))
            .pt(px(crate::ui::page_layout::PAGE_TOP))
            .bg(colors.surface)
            .text_color(colors.fg)
            .child(visible_lifetime(cx))
            .child(header)
            .when(
                error.is_some() || historical.is_some() || coverage.is_some(),
                |element| {
                    element.child(
                        div()
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap_2()
                            .children(historical)
                            .children(error)
                            .children(coverage),
                    )
                },
            )
            .child(viewport)
    }
}
fn notification_coverage(
    reasons: &[crate::domain::notification::NotificationPartial],
) -> Option<String> {
    use crate::domain::notification::NotificationPartial;

    let mut messages = Vec::new();
    for reason in reasons {
        let message = match reason {
            NotificationPartial::Sso { .. } => {
                "Authorize your token for your organizations on GitHub, then refresh."
            }
            NotificationPartial::UnsafePagination => {
                "The next page could not be read. Open your notifications on GitHub to continue."
            }
            NotificationPartial::PageLimit | NotificationPartial::ItemLimit => {
                "This view loads up to 1,000 notifications. Open your notifications on GitHub to see more."
            }
        };
        if !messages.contains(&message) {
            messages.push(message);
        }
    }
    (!messages.is_empty()).then(|| messages.join(" "))
}

/// The unread dot shares the `info` hue of the unread row tint in both themes.
/// `accent` made the dot near-white in dark and near-black in light, so the two
/// read-state cues disagreed about which signal colour meant unread.
fn unread_dot_color(colors: &ely_core::theme::Palette) -> gpui::Hsla {
    colors.info
}

/// The tooltip always exposes the full title, including when the visible row
/// truncates it. A verified Issue/PR also adds its number; unsupported subject
/// kinds keep the plain title and never advertise a guessed destination.
fn title_tooltip(title: &str, target: Option<&NotificationTarget>) -> String {
    match target {
        Some(target) => format!("{} · {} #{}", title, target.noun(), target.number()),
        None => title.to_string(),
    }
}

/// Named tooltip content keeps the UI face and lets renderer regressions see
/// the actual delayed tooltip. The standalone Notifications preview does not
/// compile the whole Home/work-item assembly, so this stays local.
fn text_tooltip(
    text: String,
    selector: String,
) -> impl Fn(&mut Window, &mut App) -> gpui::AnyView + 'static {
    Tooltip::rich(move |_, cx| {
        crate::ui::tooltip::ui_tooltip_content(text.clone(), cx)
            .debug_selector({
                let selector = selector.clone();
                move || selector
            })
            .into_any_element()
    })
}

fn read_state_background(
    unread: bool,
    selected: bool,
    hovered: bool,
    colors: &ely_core::theme::Palette,
) -> gpui::Hsla {
    // The page body is `colors.surface`, so a read row keeps that same fill and only the unread
    // row is tinted; using `bg` here would draw a mismatched stripe over the content surface.
    let base = if unread {
        colors.info_subtle
    } else {
        colors.surface
    };
    // Blend the interaction wash over the read-state fill, so hover/selection
    // retain the two backgrounds as well as the unread dot and title weight.
    if selected {
        base.blend(colors.active.opacity(0.35))
    } else if hovered {
        base.blend(colors.hover.opacity(0.35))
    } else {
        base
    }
}

fn visible_lifetime(cx: &Context<NotificationsView>) -> AnyElement {
    let weak = cx.entity().downgrade();
    let key = format!("notifications-visible-{}", cx.entity_id().as_u64());
    gpui::canvas(
        move |_, window, cx| {
            let weak = weak.clone();
            window.use_keyed_state(key.clone(), cx, move |_, lease| {
                lease
                    .on_release(move |_, cx| {
                        let _ = weak.update(cx, |view, cx| view.leave(cx));
                    })
                    .detach();
            });
        },
        |_, _, _, _| {},
    )
    .size_0()
    .into_any_element()
}
fn reason_label(reason: &str) -> &str {
    match reason {
        "subscribed" => "Watching",
        "mention" => "Mentioned",
        "team_mention" => "Team mentioned",
        "assign" => "Assigned",
        "review_requested" => "Review requested",
        "author" => "Author",
        "comment" => "Commented",
        "ci_activity" => "CI activity",
        "manual" => "Subscribed",
        "state_change" => "State changed",
        _ => "Other notification",
    }
}
