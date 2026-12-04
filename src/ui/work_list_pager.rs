//! Numbered navigation for lists whose next page is supplied by GitHub.
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
    rc::Rc,
};

use ely_core::{
    buttons::{Button, ButtonVariant, IconButton},
    forms::{Choice, Select},
    primitives::IconName,
    theme::{ActiveTheme, ControlSize, TextSize},
};
use gpui::{AnyElement, App, IntoElement, ParentElement, Styled, Window, div, prelude::*};

/// Page boundaries in a deduplicated row buffer. Only successful reads add pages.
#[derive(Default)]
pub(crate) struct PageHistory {
    ranges: BTreeMap<usize, Range<usize>>,
    buffer_end: usize,
    current: usize,
    transient: Option<usize>,
    expired: BTreeSet<usize>,
    page_limit: Option<usize>,
}

impl PageHistory {
    pub(crate) fn insert(&mut self, page: usize, end: usize) {
        self.ranges.insert(page, self.buffer_end..end);
        self.buffer_end = end;
        self.expired.remove(&page);
        self.current = page;
    }

    pub(crate) fn insert_transient(&mut self, page: usize, end: usize) {
        self.insert(page, end);
        self.transient = Some(page);
    }

    /// Discard the active-only rows while keeping the page number available for navigation.
    pub(crate) fn expire_transient<T>(&mut self, rows: &mut Vec<T>) -> bool {
        let Some(page) = self.transient.take() else {
            return false;
        };
        let range = self.ranges.get_mut(&page).unwrap();
        debug_assert_eq!(range.end, rows.len());
        rows.truncate(range.start);
        range.end = range.start;
        self.buffer_end = range.start;
        self.expired.insert(page);
        true
    }

    pub(crate) fn is_expired(&self, page: usize) -> bool {
        self.expired.contains(&page)
    }

    pub(crate) fn retain_expired(&mut self, mut retain: impl FnMut(usize) -> bool) {
        self.expired.retain(|&page| {
            if retain(page) {
                true
            } else {
                self.ranges.remove(&page);
                false
            }
        });
    }

    pub(crate) fn current(&self) -> usize {
        self.current
    }
    pub(crate) fn len(&self) -> usize {
        self.ranges.len()
    }
    pub(crate) fn contains(&self, page: usize) -> bool {
        self.ranges.contains_key(&page) && !self.is_expired(page)
    }
    pub(crate) fn range(&self) -> Range<usize> {
        self.ranges.get(&self.current).cloned().unwrap_or(0..0)
    }

    pub(crate) fn page_limit(&self) -> Option<usize> {
        self.page_limit
    }

    pub(crate) fn set_page_limit(&mut self, limit: Option<usize>) {
        self.page_limit = limit;
    }

    pub(crate) fn allows(&self, page: usize) -> bool {
        self.page_limit.is_none_or(|limit| page <= limit)
    }

    pub(crate) fn select(&mut self, page: usize) -> bool {
        if !self.allows(page) || !self.contains(page) || page == self.current {
            return false;
        }
        self.current = page;
        true
    }
}

pub(crate) struct PagerOptions {
    pub next: bool,
    pub last: Option<usize>,
    pub partial: bool,
    pub busy: bool,
    pub summary: Option<String>,
}

pub(crate) fn pager(
    history: &PageHistory,
    options: PagerOptions,
    cx: &App,
    navigate: impl Fn(usize, &mut Window, &mut App) + 'static,
) -> Option<AnyElement> {
    let PagerOptions {
        next,
        last,
        partial,
        busy,
        summary,
    } = options;
    let current = history.current();
    let eligible = || {
        history
            .ranges
            .range(..=history.page_limit.unwrap_or(usize::MAX))
    };
    let known = eligible().take(2).count();
    if known == 0 || (known == 1 && !next && !partial && summary.is_none() && last.is_none()) {
        return None;
    }
    let previous_page = if current > 1 && last.is_some_and(|last| current - 1 <= last) {
        Some(current - 1)
    } else {
        history
            .ranges
            .range(..current)
            .rev()
            .find(|&(&page, _)| history.allows(page))
            .map(|(&page, _)| page)
    };
    let following_page = if next || last.is_some_and(|last| current < last) {
        Some(current + 1)
    } else {
        history
            .ranges
            .range(current.saturating_add(1)..)
            .next()
            .map(|(&page, _)| page)
    }
    .filter(|&page| history.allows(page));
    let mut pages = BTreeSet::from([current]);
    if let Some(last) = last {
        if last <= 5 {
            pages.extend(1..=last);
        } else {
            pages.extend([1, last]);
            pages.extend(current.saturating_sub(1).max(1)..=current.saturating_add(1).min(last));
            if current == 1 {
                pages.extend(1..=3);
            }
        }
    } else {
        pages.extend(eligible().next().map(|(&page, _)| page));
        pages.extend(previous_page);
        pages.extend(following_page);
        pages.extend(eligible().next_back().map(|(&page, _)| page));
    }
    let navigate = Rc::new(navigate);
    let previous = navigate.clone();
    let following = navigate.clone();
    let mut controls = div()
        .id("work-list-pager")
        .debug_selector(|| "work-list-pager".into())
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .gap_1()
        .py_1()
        .child(
            div().debug_selector(|| "pager-previous".into()).child(
                IconButton::new("pager-previous", IconName::ChevronLeft)
                    .size(ControlSize::Sm)
                    .tooltip("Previous page")
                    .disabled(busy || previous_page.is_none())
                    .on_click(move |_, window, cx| {
                        if let Some(page) = previous_page {
                            previous(page, window, cx);
                        }
                    }),
            ),
        );
    let all_known_are_visible = eligible().all(|(page, _)| pages.contains(page));
    let mut preceding = 0;
    for page in pages {
        if preceding > 0 && page - preceding > 1 {
            controls = controls.child(div().debug_selector(|| "pager-gap".into()).child("…"));
        }
        preceding = page;
        let select = navigate.clone();
        controls = controls.child(
            div()
                .debug_selector(move || format!("pager-page-{page}"))
                .child(
                    Button::new(("pager-page", page), page.to_string())
                        .name(if page == current {
                            format!("Page {page}, current page")
                        } else {
                            format!("Page {page}")
                        })
                        .size(ControlSize::Sm)
                        .variant(if page == current {
                            ButtonVariant::Secondary
                        } else {
                            ButtonVariant::Ghost
                        })
                        .disabled(busy && page != current)
                        .on_click(move |_, window, cx| select(page, window, cx)),
                ),
        );
    }
    controls = controls.child(
        div().debug_selector(|| "pager-next".into()).child(
            IconButton::new("pager-next", IconName::ChevronRight)
                .size(ControlSize::Sm)
                .tooltip("Next page")
                .disabled(busy || following_page.is_none())
                .on_click(move |_, window, cx| {
                    if let Some(page) = following_page {
                        following(page, window, cx);
                    }
                }),
        ),
    );
    if !all_known_are_visible {
        controls = controls.child(
            div()
                .debug_selector(|| "pager-known".into())
                .w(gpui::px(100.0))
                .child(
                    Select::new(
                        "pager-known",
                        eligible()
                            .map(|(page, _)| Choice::new(page.to_string(), format!("Page {page}"))),
                    )
                    .selected(current.to_string())
                    .size(ControlSize::Sm)
                    .disabled(busy)
                    .on_change(move |value, window, cx| {
                        if let Ok(page) = value.parse() {
                            navigate(page, window, cx);
                        }
                    }),
                ),
        );
    }
    let coverage = partial.then_some("Partial results");
    let status = match (coverage, summary) {
        (Some(coverage), Some(summary)) => Some(format!("{summary} · {coverage}")),
        (Some(coverage), None) => Some(coverage.into()),
        (None, summary) => summary,
    };
    if let Some(status) = status {
        controls = controls.child(
            div()
                .id("pager-status")
                .debug_selector(|| "pager-status".into())
                .min_w_0()
                .truncate()
                .text_size(cx.theme().text_size(TextSize::Xs))
                .text_color(cx.theme().colors.fg_subtle)
                .tooltip(ely_core::primitives::Tooltip::text(status.clone()))
                .child(status),
        );
    }
    Some(controls.into_any_element())
}
