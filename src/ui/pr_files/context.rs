use super::{FilesView, GitHubError, Patch, RepositoryError, Scoped, worker_closed};
use crate::data::pr_files::ContextError;
use crate::github::pr_files::{
    context::Source,
    patch::{Gap, RowKind},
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
use std::{cell::RefCell, collections::HashMap, sync::Arc};

#[derive(Default)]
pub(super) struct Expansion {
    source: Option<Source>,
    request: Option<(usize, CancellationTokenSource)>,
    receiver: Option<Task<()>>,
    pub(super) failures: HashMap<usize, RepositoryError>,
    pub(super) focus: RefCell<HashMap<usize, FocusHandle>>,
}

impl Expansion {
    pub(super) fn cancel(&mut self) {
        if let Some((_, source)) = self.request.take() {
            source.cancel();
        }
        self.receiver = None;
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
        let disabled =
            self.is_loading() || context.request.is_some() || (error.is_some() && !retry);
        let label = if loading {
            "Loading unchanged context…".to_owned()
        } else if retry {
            "Could not load context · Retry".to_owned()
        } else if let Some(error) = error {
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
                _ => "Unchanged context is unavailable",
            }
            .to_owned()
        } else {
            match gap
                .new_end
                .or_else(|| context.source.as_ref().map(Source::end))
            {
                Some(end) if end == gap.new_start => "Check trailing context".to_owned(),
                Some(end) => format!("Expand unchanged lines · {} hidden", end - gap.new_start),
                None => "Show trailing context".to_owned(),
            }
        };
        let theme = cx.theme();
        let colors = &theme.colors;
        let focus = context
            .focus
            .borrow_mut()
            .entry(gap.id)
            .or_insert_with(|| cx.focus_handle().tab_stop(true))
            .clone();
        div()
            .id(("pr-expand-context", gap.id))
            .debug_selector(move || format!("pr-expand-context-{}", gap.id))
            .role(if disabled { Role::Status } else { Role::Button })
            .aria_label(format!(
                "{label}, old line {}, new line {}",
                gap.old_start, gap.new_start
            ))
            .when(!disabled || loading, |el| {
                el.track_focus(&focus).focus_ring(cx)
            })
            .min_w(viewport_width)
            .h(line_height)
            .overflow_hidden()
            .flex()
            .items_center()
            .gap_1p5()
            .px_3()
            .bg(colors.info_subtle.opacity(0.65))
            .text_color(colors.fg_muted)
            .text_size(theme.text_size(TextSize::Xs))
            .font_family(theme.font_family.clone())
            .child(
                Icon::new(if error.is_some() {
                    IconName::TriangleAlert
                } else {
                    IconName::ChevronDown
                })
                .size(IconSize::Xs)
                .color(colors.fg_muted),
            )
            .child(div().min_w_0().truncate().child(label))
            .when(!disabled, |el| {
                el.cursor_pointer()
                    .hover(|style| style.bg(colors.hover))
                    .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                    .on_click(cx.listener(move |view, event: &gpui::ClickEvent, _, cx| {
                        view.expand_context(
                            index,
                            gap,
                            line_height,
                            matches!(event, gpui::ClickEvent::Keyboard(_)),
                            cx,
                        );
                    }))
            })
            .into_any_element()
    }

    fn expand_context(
        &mut self,
        index: usize,
        gap: Gap,
        line_height: Pixels,
        keyboard: bool,
        cx: &mut Context<Self>,
    ) {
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
            self.reveal_context(index, gap, line_height, keyboard);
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
        let worker = self.executor.handle().spawn(async move {
            session
                .context_source(page, &sha, &rows, worker_token)
                .await
        });
        match worker {
            Ok(worker) => {
                self.diff.context.request = Some((gap.id, source));
                self.diff.context.receiver = Some(cx.spawn(async move |view, cx| {
                    let result = worker
                        .await
                        .unwrap_or_else(|_| Err(ContextError::Unavailable(worker_closed())));
                    let _ = view.update(cx, |view, cx| {
                        view.finish_context(index, gap, line_height, keyboard, &token, result, cx);
                    });
                }));
            }
            Err(_) => {
                self.diff.context.failures.insert(gap.id, worker_closed());
            }
        }
        cx.notify();
    }

    #[allow(clippy::too_many_arguments)]
    fn finish_context(
        &mut self,
        index: usize,
        gap: Gap,
        line_height: Pixels,
        keyboard: bool,
        token: &CancellationToken,
        result: Result<Scoped<Source>, ContextError>,
        cx: &mut Context<Self>,
    ) {
        // Selection, refresh, rebind, and deactivation cancel this exact token.
        if token.is_cancelled() || !self.active || !self.is_current() {
            return;
        }
        self.diff.context.request = None;
        match result {
            Ok(source) if &source.context == self.session.context() => {
                self.diff.context.source = Some(source.value);
                self.reveal_context(index, gap, line_height, keyboard);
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

    fn reveal_context(&mut self, index: usize, gap: Gap, line_height: Pixels, keyboard: bool) {
        let source = self
            .diff
            .context
            .source
            .as_ref()
            .expect("context source loaded");
        let replacement = match source.reveal(gap) {
            Ok(rows) => rows,
            Err(error) => {
                self.diff.context.failures.insert(gap.id, error);
                return;
            }
        };
        let count = replacement.len();
        let continued = replacement
            .last()
            .is_some_and(|row| matches!(row.kind, RowKind::Gap(_)));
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
        let continuing_focus = if continued {
            self.diff.context.focus.borrow().get(&gap.id).cloned()
        } else {
            None
        };
        self.diff.wrapped_list.splice_focusable(
            index..index + 1,
            (0..count.saturating_sub(1))
                .map(|_| None)
                .chain((count > 0).then_some(continuing_focus)),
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
        if keyboard && continued {
            let item = index + count - 1;
            if self.diff.is_wrapped() {
                self.diff.wrapped_list.scroll_to_reveal_item(item);
            } else {
                self.diff_scroll
                    .scroll_to_item_strict(item, ScrollStrategy::Nearest);
            }
        }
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
