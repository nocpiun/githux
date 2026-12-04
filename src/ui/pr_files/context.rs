use super::{FilesView, GitHubError, Patch, RepositoryError, Scoped, worker_closed};
use crate::data::pr_files::ContextError;
use crate::github::pr_files::{
    context::Source,
    patch::{Direction, Gap, RowKind},
};
use crate::network::cancel::{CancellationToken, CancellationTokenSource};
use crate::ui::scroll::ScrollTarget;
use ely_core::{
    primitives::{FocusRing, Icon, IconName},
    theme::{ActiveTheme, IconSize, TextSize},
};
use gpui::{
    AnyElement, Context, FocusHandle, MouseButton, Pixels, Role, ScrollStrategy, Task, div,
    prelude::*,
};
use std::{cell::RefCell, collections::HashMap, sync::Arc, sync::Mutex};

type ContextResult = Result<Scoped<Source>, ContextError>;

#[derive(Default)]
pub(super) struct Expansion {
    source: Option<Source>,
    request: Option<(usize, CancellationTokenSource)>,
    receiver: Option<Task<()>>,
    // The worker's last word, so a reply the scheduler has not delivered yet is
    // still inspected when navigation replaces this expansion.
    completed: Option<Arc<Mutex<Option<ContextResult>>>>,
    pub(super) failures: HashMap<usize, RepositoryError>,
    line_failures: HashMap<(usize, Direction), RepositoryError>,
    pub(super) focus: RefCell<HashMap<usize, GapFocus>>,
}

pub(super) struct GapFocus {
    row: FocusHandle,
    down: FocusHandle,
    up: FocusHandle,
}

impl GapFocus {
    pub(super) fn button(&self, direction: Direction) -> &FocusHandle {
        match direction {
            Direction::Down => &self.down,
            Direction::Up => &self.up,
        }
    }
}

#[derive(Clone, Copy)]
struct Reveal {
    index: usize,
    gap: Gap,
    direction: Direction,
    line_height: Pixels,
    keyboard: bool,
}

impl Expansion {
    pub(super) fn cancel(&mut self) {
        if let Some((_, source)) = self.request.take() {
            source.cancel();
        }
        self.receiver = None;
        self.completed = None;
    }

    /// Stops the expansion, keeping a denial the worker already delivered so
    /// replacing it cannot leave refused patch content on screen.
    ///
    /// Cancellation and delivery happen under the worker's publication lock: a
    /// reply the worker already stored is returned, and a reply that arrives
    /// after cancellation observes the cancelled token and is not stored.
    pub(super) fn settle(&mut self) -> Option<RepositoryError> {
        let Some(completed) = self.completed.clone() else {
            self.cancel();
            return None;
        };
        let denial = {
            let mut delivery = completed.lock().unwrap();
            if let Some((_, source)) = self.request.take() {
                source.cancel();
            }
            delivery.take().and_then(|result| match result {
                Err(ContextError::AccessDenied(error)) => Some(error),
                _ => None,
            })
        };
        self.receiver = None;
        self.completed = None;
        denial
    }

    /// Whether the worker already delivered a refusal this view has not shown yet.
    #[cfg(test)]
    pub(super) fn denial_queued(&self) -> bool {
        self.completed.as_ref().is_some_and(|completed| {
            completed
                .lock()
                .unwrap()
                .as_ref()
                .is_some_and(|result| matches!(result, Err(ContextError::AccessDenied(_))))
        })
    }
}

impl Drop for Expansion {
    fn drop(&mut self) {
        self.cancel();
    }
}

impl FilesView {
    pub(super) fn gap_row(
        &self,
        gap: Gap,
        index: usize,
        line_height: Pixels,
        viewport_width: Pixels,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let context = &self.diff.context;
        let loading = context
            .request
            .as_ref()
            .is_some_and(|(id, _)| *id == gap.id);
        let error = context.failures.get(&gap.id);
        let retry = error.is_some_and(retryable);
        let hidden = gap
            .new_end
            .or_else(|| context.source.as_ref().map(Source::end))
            .map(|end| end - gap.new_start);
        let status = if loading {
            "Loading unchanged context…".to_owned()
        } else if let Some(error) = error {
            context_error(error).to_owned()
        } else {
            match hidden {
                Some(count) => format!("{count} hidden"),
                None => "Trailing context".to_owned(),
            }
        };
        let theme = cx.theme();
        let colors = &theme.colors;
        let mut focus = context.focus.borrow_mut();
        let focus = focus.entry(gap.id).or_insert_with(|| GapFocus {
            row: cx.focus_handle(),
            down: cx.focus_handle().tab_stop(true),
            up: cx.focus_handle().tab_stop(true),
        });
        let mut row = div()
            .id(("pr-context-gap", gap.id))
            .debug_selector(move || format!("pr-context-gap-{}", gap.id))
            .track_focus(&focus.row)
            .min_w(viewport_width)
            .h(line_height)
            .overflow_hidden()
            .flex()
            .items_center()
            .bg(colors.info_subtle.opacity(0.65))
            .text_color(colors.fg_muted)
            .text_size(theme.text_size(TextSize::Xs))
            .font_family(theme.font_family.clone());
        for &direction in gap.directions() {
            let (id, icon, label) = match direction {
                Direction::Down => (
                    "pr-expand-context",
                    IconName::ArrowDown,
                    if retry { "Retry down" } else { "Expand down" },
                ),
                Direction::Up => (
                    "pr-expand-context-up",
                    IconName::ArrowUp,
                    if retry { "Retry up" } else { "Expand up" },
                ),
            };
            let line_error = context.line_failures.get(&(gap.id, direction));
            let disabled = self.is_loading()
                || context.request.is_some()
                || (error.is_some() && !retry)
                || line_error.is_some();
            let description = match line_error {
                Some(error) => format!("{label}, {}", context_error(error)),
                None => format!("{label}, {status}"),
            };
            row = row.child(
                div()
                    .id((id, gap.id))
                    .debug_selector(move || format!("{id}-{}", gap.id))
                    .role(if disabled { Role::Status } else { Role::Button })
                    .aria_label(description)
                    .when(!disabled || loading, |el| {
                        el.track_focus(focus.button(direction)).focus_ring(cx)
                    })
                    .h_full()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap_1()
                    .px_2()
                    .child(
                        Icon::new(if line_error.is_some() {
                            IconName::TriangleAlert
                        } else {
                            icon
                        })
                        .size(IconSize::Xs)
                        .color(colors.fg_muted),
                    )
                    .child(line_error.map_or(label, context_error))
                    .when(!disabled, |el| {
                        el.cursor_pointer()
                            .hover(|style| style.bg(colors.hover))
                            .on_mouse_down(MouseButton::Left, |_, window, _| {
                                window.prevent_default()
                            })
                            .on_click(cx.listener(move |view, event: &gpui::ClickEvent, _, cx| {
                                view.expand_context(
                                    Reveal {
                                        index,
                                        gap,
                                        direction,
                                        line_height,
                                        keyboard: matches!(event, gpui::ClickEvent::Keyboard(_)),
                                    },
                                    cx,
                                );
                            }))
                    }),
            );
        }
        row.child(div().min_w_0().px_2().truncate().child(if loading {
            crate::ui::compact_status::loading(
                ("pr-context-loading", gap.id),
                "Loading unchanged context",
                cx,
            )
        } else {
            status.into_any_element()
        }))
        .into_any_element()
    }

    fn expand_context(&mut self, reveal: Reveal, cx: &mut Context<Self>) {
        let Reveal { index, gap, .. } = reveal;
        if !self.active
            || !self.is_current()
            || self.is_loading()
            || self.diff.context.request.is_some()
            || self.rows().get(index).map(|row| row.kind) != Some(RowKind::Gap(gap))
        {
            return;
        }
        self.diff.context.failures.remove(&gap.id);
        if self.diff.context.source.is_some() {
            self.reveal_context(reveal);
            cx.notify();
            return;
        }
        let Some(file) = self.file() else { return };
        let (
            Some(sha),
            Patch::Text {
                rows,
                partial: false,
            },
        ) = (&file.blob, &file.patch)
        else {
            return;
        };
        let page = self.page.as_ref().expect("selected file has a page").number;
        let rows = Arc::clone(rows);
        let sha = sha.clone();
        let session = self.session.clone();
        let (token, source) = CancellationToken::new();
        let worker_token = token.clone();
        let completed = Arc::new(Mutex::new(None));
        let delivery = completed.clone();
        let worker = self.executor.handle().spawn(async move {
            let result = session
                .context_source(page, &sha, &rows, worker_token.clone())
                .await;
            let mut delivery = delivery.lock().unwrap();
            if !worker_token.is_cancelled() {
                *delivery = Some(result);
            }
        });
        match worker {
            Ok(worker) => {
                self.diff.context.request = Some((gap.id, source));
                self.diff.context.completed = Some(completed.clone());
                self.diff.context.receiver = Some(cx.spawn(async move |view, cx| {
                    let result = match worker.await {
                        Ok(()) => completed.lock().unwrap().take(),
                        Err(_) => Some(Err(ContextError::Unavailable(worker_closed()))),
                    };
                    if let Some(result) = result {
                        let _ = view.update(cx, |view, cx| {
                            view.finish_context(reveal, &token, result, cx);
                        });
                    }
                }));
            }
            Err(_) => {
                self.diff.context.failures.insert(gap.id, worker_closed());
            }
        }
        cx.notify();
    }

    fn finish_context(
        &mut self,
        reveal: Reveal,
        token: &CancellationToken,
        result: Result<Scoped<Source>, ContextError>,
        cx: &mut Context<Self>,
    ) {
        // Selection, refresh, rebind, and deactivation cancel this exact token.
        // A refusal that completed before the transition is settled from the queued
        // slot by that transition, so it is not lost either way.
        if token.is_cancelled() || !self.active || !self.is_current() {
            return;
        }
        let gap = reveal.gap;
        self.diff.context.request = None;
        self.diff.context.completed = None;
        match result {
            Ok(source) if &source.context == self.session.context() => {
                self.diff.context.source = Some(source.value);
                self.reveal_context(reveal);
            }
            Ok(_) => {
                self.diff.context.failures.insert(
                    gap.id,
                    RepositoryError::InvalidResponse {
                        message: "unexpected context source account".into(),
                    },
                );
            }
            Err(ContextError::Unavailable(error)) => {
                self.diff.context.failures.insert(gap.id, error);
            }
            Err(ContextError::AccessDenied(error)) => {
                if let Some(page) = &self.page {
                    self.fail_page(page.number, error, cx);
                }
            }
        }
        cx.notify();
    }

    fn reveal_context(&mut self, reveal: Reveal) {
        let Reveal {
            index,
            gap,
            direction,
            line_height,
            keyboard,
        } = reveal;
        let source = self
            .diff
            .context
            .source
            .as_ref()
            .expect("context source loaded");
        let replacement = match source.reveal(gap, direction) {
            Ok(rows) => rows,
            Err(error) => {
                self.diff
                    .context
                    .line_failures
                    .insert((gap.id, direction), error);
                return;
            }
        };
        let count = replacement.len();
        let remaining = replacement
            .iter()
            .position(|row| matches!(row.kind, RowKind::Gap(_)));
        let new_digits = replacement
            .iter()
            .flat_map(|row| [row.old, row.new])
            .flatten()
            .max()
            .map_or(self.diff.digits, |line| line.ilog10() as usize + 1);
        let Some(Patch::Text { rows, .. }) = self
            .page
            .as_mut()
            .and_then(|page| page.files.get_mut(self.selected))
            .map(|file| &mut file.patch)
        else {
            return;
        };
        let rows = Arc::make_mut(rows);
        rows.splice(index..index + 1, replacement);
        let continuing_focus = self
            .diff
            .context
            .focus
            .borrow()
            .get(&gap.id)
            .map(|focus| focus.row.clone());
        self.diff.wrapped_list.splice_focusable(
            index..index + 1,
            (0..count).map(|slot| continuing_focus.clone().filter(|_| remaining == Some(slot))),
        );
        // Once the blob shows there is no suffix, remove its speculative control.
        if rows.last().is_some_and(|row| matches!(row.kind, RowKind::Gap(tail) if tail.new_end.is_none() && tail.new_start == source.end())) {
            let tail = rows.len() - 1;
            rows.pop();
            self.diff.wrapped_list.splice(tail..tail + 1, 0);
        }

        self.diff_motion.cancel();
        self.diff.wrapped_motion.cancel();
        if let Some(selection) = &mut self.diff.selection {
            selection.splice_gap(index, count);
        }
        if new_digits > self.diff.digits {
            self.diff.digits = new_digits;
            self.diff.wrapped_list.remeasure();
            self.diff.height_hint.set(None);
            self.widest_row = None;
            self.widest_text = Pixels::ZERO;
        } else if let Some(widest) = self.widest_row.as_mut().filter(|widest| **widest > index) {
            *widest = *widest - 1 + count;
        }
        if !self.diff.is_wrapped() {
            let mut offset = self.diff_motion.offset();
            if -offset.y >= line_height * (index + 1) as f32 {
                offset.y -= line_height * (count as f32 - 1.);
                self.diff_motion.set_offset(offset);
            }
        }
        if keyboard && let Some(slot) = remaining {
            let item = index + slot;
            if self.diff.is_wrapped() {
                self.diff.wrapped_list.scroll_to_reveal_item(item);
            } else {
                self.diff_scroll
                    .scroll_to_item_strict(item, ScrollStrategy::Nearest);
            }
        }
    }
}

fn context_error(error: &RepositoryError) -> &'static str {
    match error {
        RepositoryError::LimitExceeded {
            resource: "context line bytes",
            ..
        } => "Source line is too large to display",
        RepositoryError::LimitExceeded { .. } => "Source file is too large to load",
        RepositoryError::GitHub(
            GitHubError::Forbidden
            | GitHubError::NotFound
            | GitHubError::Unauthorized
            | GitHubError::SsoRequired { .. },
        )
        | RepositoryError::SsoPartial { .. } => "Source is unavailable for this account",
        error if retryable(error) => "Could not load unchanged context",
        _ => "Unchanged context is unavailable",
    }
}

fn retryable(error: &RepositoryError) -> bool {
    matches!(
        error,
        RepositoryError::GitHub(
            GitHubError::Network { .. }
                | GitHubError::Timeout { .. }
                | GitHubError::RateLimited { .. }
                | GitHubError::UnexpectedStatus { status: 500..=599 }
        )
    )
}
