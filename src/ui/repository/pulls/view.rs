//! The Pull requests tab's own content area.
//!
//! The shared work-item row presents every entry, exactly like the repository Issues list, so
//! the two tabs cannot drift. The page owns querying, paging and delivery; this file only draws
//! the state the model already decided (loading, real empty, partial, failed with one retry) and
//! forwards row activation and keyboard selection to the page.

use std::{
    rc::Rc,
    time::{Instant, SystemTime},
};

use ely_core::{
    buttons::SegmentedControl,
    theme::{ActiveTheme, ControlSize},
};
use gpui::{
    AnyElement, App, Axis, Context, InteractiveElement, IntoElement, KeyDownEvent, ParentElement,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px, uniform_list,
};

use super::super::RepositoryPage;
use crate::domain::repository_pulls::{PullFilter, PullState, PullSummary};
use crate::ui::{
    compact_status, page_layout, scroll,
    work_item_row::{self, Glyph, RepositoryLink, Row, Selectors},
    work_list_pager::{self, PagerOptions},
};

impl RepositoryPage {
    pub(in super::super) fn render_pulls(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.settle_pull_denial(cx);
        let filter = self.pulls.filter();
        let busy = self.pulls.busy();
        let partial = self.pulls_model().is_some_and(|model| model.is_partial());
        let controls = SegmentedControl::new("repository-pull-state", filter.api_state())
            .segment("open", PullFilter::Open.label(), None)
            .segment("closed", PullFilter::Closed.label(), None)
            .size(ControlSize::Sm)
            .on_change({
                let page = cx.weak_entity();
                move |value, _, cx| {
                    let filter = if value == "closed" {
                        PullFilter::Closed
                    } else {
                        PullFilter::Open
                    };
                    let _ = page.update(cx, |page, cx| page.filter_pulls(filter, cx));
                }
            });
        let mut header = div()
            .flex_none()
            .flex()
            .items_center()
            .flex_wrap()
            .gap_2()
            .pb_2()
            .child(div().w(px(140.0)).child(controls));

        let failed = self.pulls_failed();
        let failed_now = failed.is_some();
        if !busy && let Some((first, error)) = failed {
            if self.pulls_historical() {
                header = header.child(compact_status::cached("repository-pulls-cached", None, cx));
            } else {
                header = header.child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_color(cx.theme().colors.fg_muted)
                        .child(error.clone()),
                );
            }
            let page = cx.weak_entity();
            header = header.child(compact_status::retry(
                "repository-pulls-retry",
                if first {
                    "repository pull requests"
                } else {
                    "loading more pull requests"
                },
                error,
                false,
                move |_, cx| {
                    let _ = page.update(cx, |page, cx| {
                        if first {
                            page.request_pulls(true, cx);
                        } else {
                            page.retry_pulls(cx);
                        }
                    });
                },
            ));
        }
        let pager_has_page = self
            .pulls_model()
            .is_some_and(|model| model.history.len() > 0);
        // Exactly one progress mark per read. A read the Shell toolbar started is reported there,
        // and so is the page-level wait before this list has a repository to read: the toolbar
        // already spins for the summary/snapshot those requests are, so a second placeholder
        // loader here would show the same wait twice.
        let header_reports_read = !self.list_progress_is_in_toolbar();
        let waits_for_repository =
            self.pulls_model().is_none() && self.details().is_none() && self.error().is_none();
        if header_reports_read
            && ((busy && !pager_has_page)
                || (waits_for_repository && !self.toolbar_reports_page_work()))
        {
            header = header.child(compact_status::loading(
                "repository-pulls-loading",
                "Loading pull requests…",
                cx,
            ));
        }

        if partial && !busy {
            header = header.child(work_list_pager::incomplete_pages(
                "repository-pulls-coverage",
                cx,
            ));
        }
        let mut body = div()
            .id("repository-pulls")
            .debug_selector(|| "repository-pulls".into())
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .overflow_hidden()
            .px(px(page_layout::PAGE_GUTTER))
            .pt(px(page_layout::PAGE_TOP))
            .child(header);

        // A repository summary failure means nothing can be listed: the page-level retry
        // revalidates the repository rather than pretending the list is empty.
        if self.details().is_none()
            && let Some(error) = self.error()
        {
            let page = cx.weak_entity();
            body = body
                .child(
                    div()
                        .text_color(cx.theme().colors.fg_muted)
                        .child(error.title.clone()),
                )
                .child(div().flex().child(compact_status::retry(
                    "repository-pulls-retry-repository",
                    "repository",
                    error.title.clone(),
                    false,
                    move |_, cx| {
                        let _ = page.update(cx, |page, cx| page.refresh_repository(cx));
                    },
                )));
        }

        let Some(model) = self.pulls_model() else {
            return body.into_any_element();
        };
        let visible = model.history.range();
        let historical = model.is_historical();
        let next = model.next().is_some();
        if visible.is_empty() {
            let message = if model.history.is_expired(model.history.current()) {
                None
            } else if model.is_empty_result() {
                Some(match filter {
                    PullFilter::Open => "No open pull requests",
                    PullFilter::Closed => "No closed pull requests",
                })
            } else if partial {
                Some("No pull requests could be confirmed on this page")
            } else if model.is_cached_empty() && model.history.len() == 1 {
                Some(match filter {
                    PullFilter::Open => "No cached open pull requests",
                    PullFilter::Closed => "No cached closed pull requests",
                })
            } else if model.history.len() > 1 || next {
                Some("No pull requests on this page")
            } else {
                None
            };
            body = body.child(
                div()
                    .when(message.is_some(), |empty| {
                        empty.debug_selector(|| "repository-pulls-empty".into())
                    })
                    .flex_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(cx.theme().colors.fg_subtle)
                    .children(message),
            );
        } else {
            body = body.child(self.pull_list(window, cx));
        }
        let weak = cx.weak_entity();
        let model = self
            .pulls_model()
            .expect("the model is retained during render");
        body.children(work_list_pager::pager(
            &model.history,
            PagerOptions {
                next: next && !historical && !failed_now,
                last: model
                    .last()
                    .filter(|_| !historical && !failed_now)
                    .map(|last| last.page() as usize),
                additional_pages: Vec::new(),
                busy: busy && !historical,
                // Exactly one progress mark per read: the toolbar reports a refresh it started,
                // and the list header reports a first load it already announces.
                loading: busy && !self.list_progress_is_in_toolbar(),
                summary: None,
            },
            cx,
            move |target, _, cx| {
                let _ = weak.update(cx, |page, cx| page.go_to_pull_page(target, cx));
            },
        ))
        .into_any_element()
    }

    fn pull_list(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let visible = self
            .pulls_model()
            .map_or(0..0, |model| model.history.range());
        let first = visible.start;
        let last = visible.len();
        let filter = self.pulls.filter();
        let selected = self.pulls.selected;
        let now = SystemTime::now();
        let list = uniform_list(
            "repository-pull-list",
            last,
            cx.processor(
                move |page: &mut RepositoryPage, range: std::ops::Range<usize>, _, cx| {
                    let end = range.end;
                    range
                        .map(|index| {
                            let row = pull_row(
                                page.pulls
                                    .model
                                    .as_ref()
                                    .expect("the list is drawn only with a model")
                                    .rows()
                                    .get(first + index)
                                    .expect("a visible index is a loaded row"),
                                filter,
                                selected == Some(first + index),
                                now,
                                page,
                                cx,
                            );
                            let trailing = (index + 1 == end && end < last).then(|| {
                                pull_row(
                                    page.pulls
                                        .model
                                        .as_ref()
                                        .unwrap()
                                        .rows()
                                        .get(first + end)
                                        .unwrap(),
                                    filter,
                                    selected == Some(first + end),
                                    now,
                                    page,
                                    cx,
                                )
                            });
                            scroll::with_trailing_overdraw(row, trailing)
                        })
                        .collect::<Vec<_>>()
                },
            ),
        )
        .track_scroll(&self.pulls.list_scroll)
        .size_full()
        .pb(px(page_layout::PAGE_BOTTOM));
        let timestamp = self.now_ms();
        let motion = self.pulls.motion.clone();
        if self.pulls.bars.dragging().is_some() && !cx.has_active_drag() {
            self.pulls
                .bars
                .settle(&motion, timestamp, cx.reduce_motion());
        }
        let opacity = self.pulls.bars.opacity(timestamp);
        if motion.tick(Instant::now(), cx.reduce_motion()) || self.pulls.bars.is_animating() {
            window.request_animation_frame();
        }
        // The tick uses the previous page's scroll range. Restore against the new layout.
        if let Some(offset) = self.pulls.pending_offset.take() {
            motion.set_axis_offset(Axis::Vertical, offset);
        }
        let weak = cx.weak_entity();
        let bar = scroll::Bar {
            target: &motion,
            id: scroll::BarId {
                owner: cx.entity_id(),
                name: "repository-pulls-scrollbar",
                axis: Axis::Vertical,
            },
            placement: scroll::Placement::overlay(2.5, 8.0),
            style: scroll::Style::DEFAULT,
            opacity,
            on_drag: Rc::new(move |axis, dragging, _, cx| {
                let _ = weak.update(cx, |page, cx| {
                    let timestamp = page.now_ms();
                    if page.pulls.bars.drag(
                        &page.pulls.motion,
                        axis,
                        dragging,
                        timestamp,
                        cx.reduce_motion(),
                    ) {
                        cx.notify();
                    }
                });
            }),
        }
        .render(cx);
        div()
            .id("repository-pulls-viewport")
            .debug_selector(|| "repository-pulls-viewport".into())
            .relative()
            .w_full()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .track_focus(&self.pulls.focus)
            .on_key_down(cx.listener(|page, event, window, cx| page.pull_key(event, window, cx)))
            .on_hover(cx.listener(|page, hovered, _, cx| {
                let now = page.now_ms();
                if page.pulls.bars.hover(*hovered, now, cx.reduce_motion()) {
                    cx.notify();
                }
            }))
            .child(list)
            .child(scroll::wheel_overlay(
                "repository-pulls",
                Axis::Vertical,
                motion,
            ))
            .child(bar)
            .into_any_element()
    }

    fn pull_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.pulls.focus.is_focused(window) || event.keystroke.modifiers.modified() {
            return;
        }
        let visible = self
            .pulls_model()
            .map_or(0..0, |model| model.history.range());
        if visible.is_empty() {
            return;
        }
        let first = visible.start;
        let last = visible.end - 1;
        let clamped = self.pulls.selected.map(|index| index.clamp(first, last));
        let index = match event.keystroke.key.as_str() {
            "up" => clamped.unwrap_or(first).saturating_sub(1).max(first),
            "down" => clamped.map_or(first, |index| (index + 1).min(last)),
            "home" => first,
            "end" => last,
            "enter" if !event.is_held => {
                // Enter needs the stored index itself: a clamped one would silently open
                // whatever row now sits at the end of a shorter list.
                let Some(index) = self.pulls.selected.filter(|index| visible.contains(index))
                else {
                    self.pulls.selected = None;
                    cx.stop_propagation();
                    cx.notify();
                    return;
                };
                let filter = self.pulls.filter();
                let Some(number) = self
                    .pulls_model()
                    .and_then(|model| model.rows().get(index))
                    .map(|row| row.number)
                else {
                    return;
                };
                cx.stop_propagation();
                self.open_pull(filter, number, window, cx);
                return;
            }
            _ => return,
        };
        cx.stop_propagation();
        self.pulls.selected = Some(index);
        self.pulls.motion.cancel();
        self.pulls
            .list_scroll
            .scroll_to_item(index - first, gpui::ScrollStrategy::Nearest);
        cx.notify();
    }
}

fn pull_row(
    item: &PullSummary,
    filter: PullFilter,
    selected: bool,
    now: SystemTime,
    page: &RepositoryPage,
    cx: &Context<RepositoryPage>,
) -> AnyElement {
    let display = item.row(now);
    let number = display.number;
    let status = Glyph::PullRequest.status(
        display.state.label(),
        display.state == PullState::Draft,
        None,
    );
    let weak = cx.weak_entity();
    let open = Rc::new(move |window: &mut Window, cx: &mut App| {
        let _ = weak.update(cx, |page, cx| page.open_pull(filter, number, window, cx));
    });
    let branch = format!("{} ← {}", display.base, display.head);
    work_item_row::render(
        Row {
            selectors: Selectors {
                row: format!("repository-pull-{number}"),
                title: format!("repository-pull-title-{number}"),
                title_line: None,
                icon: Some(format!("repository-pull-icon-{number}")),
                metadata: None,
                number: Some(format!("repository-pull-number-{number}")),
                repository: None,
                owner: None,
                updated: None,
            },
            // The colored pull-request glyph already carries Open/Closed/Merged/Draft, so the
            // metadata line must not repeat that word or reserve a slot for it.
            state_metadata: work_item_row::StateMetadata::Omitted,
            status: status.clone(),
            metadata: &item.metadata,
            on_author: page.pull_author_action(filter, item, cx),
            number,
            title: display.title.clone(),
            title_tooltip: format!("{}\n{branch}", display.title),
            repository: RepositoryLink::Omitted,
            updated_label: display.updated,
            updated_tooltip: display.updated_tooltip,
            aria: format!(
                "Pull request #{number} {}, {}, {branch}",
                display.title, status.label
            ),
            selected,
            on_row_click: None,
            on_title_click: Some(Rc::new(move |_, window, cx| open(window, cx))),
        },
        cx,
    )
}
