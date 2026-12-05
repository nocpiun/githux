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
    StatefulInteractiveElement, Styled, Window, div, prelude::*, px, uniform_list,
};

use super::super::RepositoryPage;
use crate::github::repository_issues::{IssueFilter, IssueRow};
use crate::ui::{
    compact_status, page_layout, scroll,
    work_item_row::{self, Glyph, RepositoryLink, Row, Selectors, StateMetadata},
    work_list_pager::{self, PagerOptions},
};

impl RepositoryPage {
    pub(in super::super) fn render_issues(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.withdraw_rejected_online_issues(cx);
        let filter = self.issues.filter;
        let busy = self.issues.busy();
        let cached_prefix = self.issues.historical && self.issues.history.len() > 0;
        let partial = self.issues.partial || (cached_prefix && !self.issues.positions.is_empty());
        let filters = [IssueFilter::Open, IssueFilter::Active, IssueFilter::Closed];
        let mut controls = SegmentedControl::new("repository-issue-state", filter.value())
            .size(ControlSize::Sm)
            .on_change({
                let page = cx.weak_entity();
                move |value, _, cx| {
                    if let Some(filter) = filters.into_iter().find(|filter| value == filter.value())
                    {
                        let _ = page.update(cx, |page, cx| page.filter_issues(filter, cx));
                    }
                }
            });
        for filter in filters {
            controls = controls.segment(filter.value(), filter.label(), None);
        }
        let mut header = div()
            .flex_none()
            .flex()
            .items_center()
            .flex_wrap()
            .gap_2()
            .pb_2()
            .child(div().w(px(210.0)).child(controls));
        if !busy && let Some((target, error)) = &self.issues.failure {
            let target = *target;
            if self.issues.historical {
                header = header.child(compact_status::cached("repository-issues-cached", None, cx));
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
                "repository-issues-retry",
                if target == 1 {
                    "repository issues"
                } else {
                    "loading more issues"
                },
                error.clone(),
                false,
                move |_, cx| {
                    let _ = page.update(cx, |page, cx| page.request_issue_page(target, cx));
                },
            ));
        }
        let loading_in_header = busy
            && (self.issues.history.len() == 0 || self.issues.historical || self.issues.seeking());
        // Exactly one progress mark per read. A read the Shell toolbar started is reported there,
        // and so is the page-level wait before this list has a repository to read: the toolbar
        // already spins for the summary/snapshot those requests are, so a second placeholder
        // loader here would show the same wait twice.
        let header_reports_read = !self.list_progress_is_in_toolbar();
        let waits_for_repository = !self.issues.loaded
            && self.issues.failure.is_none()
            && self.details().is_none()
            && self.error().is_none();
        if header_reports_read
            && (loading_in_header || (waits_for_repository && !self.toolbar_reports_page_work()))
        {
            let label = self
                .issues
                .request
                .as_ref()
                .filter(|request| request.target > 1)
                .map(|request| {
                    if request.page == request.target {
                        format!("Loading issue page {}…", request.target)
                    } else {
                        format!("Looking up issue page {}…", request.target)
                    }
                })
                .unwrap_or_else(|| "Loading issues…".into());
            header = header.child(compact_status::loading(
                "repository-issues-loading",
                label,
                cx,
            ));
        }
        // Coverage is a settled completion fact. During verification the header loader
        // provides feedback while any available cached destinations remain interactive.
        if partial && !busy {
            header = header.child(work_list_pager::incomplete_pages(
                "repository-issues-coverage",
                cx,
            ));
        }
        let mut body = div()
            .id("repository-issues")
            .debug_selector(|| "repository-issues".into())
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .overflow_hidden()
            .px(px(page_layout::PAGE_GUTTER))
            .pt(px(page_layout::PAGE_TOP))
            .child(header);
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
                    "repository-issues-retry-repository",
                    "repository",
                    error.title.clone(),
                    false,
                    move |_, cx| {
                        let _ = page.update(cx, |page, cx| page.refresh_repository(cx));
                    },
                )));
        }
        let visible = self.issues.history.range();
        if visible.is_empty() {
            let message = if !self.issues.loaded
                || self
                    .issues
                    .history
                    .is_expired(self.issues.history.current())
            {
                None
            } else if self.issues.history.len() > 1 || partial || self.issues.next_page() {
                Some("No issues on this page")
            } else if self.issues.historical {
                Some(match filter {
                    IssueFilter::Open => "No cached open issues",
                    IssueFilter::Active => "No cached active issues",
                    IssueFilter::Closed => "No cached closed issues",
                })
            } else if self.issues.failure.is_none() {
                Some(match filter {
                    IssueFilter::Open => "No open issues",
                    IssueFilter::Active => "No active issues",
                    IssueFilter::Closed => "No closed issues",
                })
            } else {
                None
            };
            body = body.child(
                div()
                    .when(message.is_some(), |empty| {
                        empty.debug_selector(|| "repository-issues-empty".into())
                    })
                    .flex_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(cx.theme().colors.fg_subtle)
                    .children(message),
            );
        } else {
            body = body.child(self.issue_list(window, cx));
        }
        let weak = cx.weak_entity();
        let summary = self
            .issues
            .total_count
            .filter(|count| *count > 0 && !self.issues.historical)
            .map(|count| format!("{count} matches"));
        let can_seek = !busy || !self.issues.historical;
        let cached_pages = if can_seek && self.issues.historical && self.issues.can_seek() {
            self.issues
                .positions
                .keys()
                .copied()
                .chain(self.issues.last_page())
                .collect()
        } else {
            Vec::new()
        };
        body.children(work_list_pager::pager(
            &self.issues.history,
            PagerOptions {
                next: can_seek && self.issues.next_page(),
                last: self.issues.last_page().filter(|_| !self.issues.historical),
                additional_pages: cached_pages,
                busy: busy && !self.issues.historical && !self.issues.seeking(),
                // Exactly one progress mark per read: the toolbar reports a refresh it started,
                // and the list header reports everything else it already announces.
                loading: busy && !loading_in_header && !self.list_progress_is_in_toolbar(),
                summary,
            },
            cx,
            move |target, _, cx| {
                let _ = weak.update(cx, |page, cx| page.go_to_issue_page(target, cx));
            },
        ))
        .into_any_element()
    }

    fn issue_list(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let visible = self.issues.history.range();
        let first = visible.start;
        let last = visible.len();
        let now = SystemTime::now();
        let list = uniform_list(
            "repository-issue-list",
            last,
            cx.processor(
                move |page: &mut RepositoryPage, range: std::ops::Range<usize>, _, cx| {
                    let end = range.end;
                    range
                        .map(|index| {
                            let row = issue_row(
                                &page.issues.rows[first + index],
                                page.issues.filter,
                                page.issues.selected == Some(first + index),
                                now,
                                page,
                                cx,
                            );
                            let trailing = (index + 1 == end && end < last).then(|| {
                                issue_row(
                                    &page.issues.rows[first + end],
                                    page.issues.filter,
                                    page.issues.selected == Some(first + end),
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
        .track_scroll(&self.issues.list_scroll)
        .size_full()
        .pb(px(page_layout::PAGE_BOTTOM));
        let timestamp = self.now_ms();
        let motion = self.issues.motion.clone();
        if self.issues.bars.dragging().is_some() && !cx.has_active_drag() {
            self.issues
                .bars
                .settle(&motion, timestamp, cx.reduce_motion());
        }
        let opacity = self.issues.bars.opacity(timestamp);
        if motion.tick(Instant::now(), cx.reduce_motion()) || self.issues.bars.is_animating() {
            window.request_animation_frame();
        }
        // The tick uses the previous page's scroll range. Restore against the new layout.
        if let Some(offset) = self.issues.pending_offset.take() {
            motion.set_axis_offset(Axis::Vertical, offset);
        }
        let weak = cx.weak_entity();
        let bar = scroll::Bar {
            target: &motion,
            id: scroll::BarId {
                owner: cx.entity_id(),
                name: "repository-issues-scrollbar",
                axis: Axis::Vertical,
            },
            placement: scroll::Placement::overlay(2.5, 8.0),
            style: scroll::Style::DEFAULT,
            opacity,
            on_drag: Rc::new(move |axis, dragging, _, cx| {
                let _ = weak.update(cx, |page, cx| {
                    let timestamp = page.now_ms();
                    if page.issues.bars.drag(
                        &page.issues.motion,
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
            .id("repository-issues-viewport")
            .debug_selector(|| "repository-issues-viewport".into())
            .relative()
            .w_full()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .track_focus(&self.issues.focus)
            .on_key_down(cx.listener(|page, event, window, cx| page.issue_key(event, window, cx)))
            .on_hover(cx.listener(|page, hovered, _, cx| {
                let now = page.now_ms();
                if page.issues.bars.hover(*hovered, now, cx.reduce_motion()) {
                    cx.notify();
                }
            }))
            .child(list)
            .child(scroll::wheel_overlay(
                "repository-issues",
                Axis::Vertical,
                motion,
            ))
            .child(bar)
            .into_any_element()
    }

    fn issue_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.issues.focus.is_focused(window) || event.keystroke.modifiers.modified() {
            return;
        }
        let visible = self.issues.history.range();
        if visible.is_empty() {
            return;
        }
        let first = visible.start;
        let last = visible.end - 1;
        let index = match event.keystroke.key.as_str() {
            "up" => self
                .issues
                .selected
                .unwrap_or(first)
                .saturating_sub(1)
                .max(first),
            "down" => self
                .issues
                .selected
                .map_or(first, |index| (index + 1).min(last)),
            "home" => first,
            "end" => last,
            "enter" if !event.is_held => {
                let number = self.issues.rows[self.issues.selected.unwrap_or(first)].number;
                cx.stop_propagation();
                self.open_issue(self.issues.filter, number, window, cx);
                return;
            }
            _ => return,
        };
        cx.stop_propagation();
        self.issues.selected = Some(index);
        self.issues.motion.cancel();
        self.issues
            .list_scroll
            .scroll_to_item(index - first, gpui::ScrollStrategy::Nearest);
        cx.notify();
    }
}

fn issue_row(
    item: &IssueRow,
    filter: IssueFilter,
    selected: bool,
    now: SystemTime,
    page: &RepositoryPage,
    cx: &Context<RepositoryPage>,
) -> AnyElement {
    let number = item.number;
    let status = Glyph::Issue.status_with_planning(
        filter.state_label(),
        false,
        item.state_reason.as_deref(),
        item.status.as_ref(),
    );
    let (updated_label, updated_tooltip) = work_item_row::time(&item.updated_at, None, now);
    let weak = cx.weak_entity();
    let open = Rc::new(move |window: &mut Window, cx: &mut App| {
        let _ = weak.update(cx, |page, cx| page.open_issue(filter, number, window, cx));
    });
    work_item_row::render(
        Row {
            selectors: Selectors {
                row: format!("repository-issue-{number}"),
                title: format!("repository-issue-title-{number}"),
                title_line: None,
                icon: Some(format!("repository-issue-icon-{number}")),
                metadata: None,
                number: Some(format!("repository-issue-number-{number}")),
                repository: None,
                owner: None,
                updated: None,
            },
            state_metadata: StateMetadata::IssueType(item.issue_type.as_ref()),
            status: status.clone(),
            metadata: &item.metadata,
            on_author: page.work_item_author_action(&item.metadata, cx),
            number,
            title: item.title.clone(),
            title_tooltip: item.title.clone(),
            repository: RepositoryLink::Omitted,
            updated_label,
            updated_tooltip,
            aria: format!("Issue #{number} {}, {}", item.title, status.label),
            selected,
            on_row_click: None,
            on_title_click: Some(Rc::new(move |_, window, cx| open(window, cx))),
        },
        cx,
    )
}
