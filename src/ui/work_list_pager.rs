//! Numbered navigation for lists whose next page is supplied by GitHub.
use std::{ops::Range, rc::Rc};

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
    ends: Vec<usize>,
    current: usize,
}

impl PageHistory {
    pub(crate) fn append(&mut self, end: usize) {
        self.ends.push(end);
        self.current = self.ends.len();
    }

    pub(crate) fn current(&self) -> usize {
        self.current
    }

    pub(crate) fn len(&self) -> usize {
        self.ends.len()
    }

    pub(crate) fn range(&self) -> Range<usize> {
        let start = self
            .current
            .checked_sub(2)
            .map_or(0, |index| self.ends[index]);
        let end = self
            .current
            .checked_sub(1)
            .map_or(0, |index| self.ends[index]);
        start..end
    }

    pub(crate) fn select(&mut self, page: usize) -> bool {
        if page == 0 || page > self.len() || page == self.current {
            return false;
        }
        self.current = page;
        true
    }
}

pub(crate) fn pager(
    history: &PageHistory,
    next: bool,
    partial: bool,
    busy: bool,
    summary: Option<String>,
    cx: &App,
    navigate: impl Fn(usize, &mut Window, &mut App) + 'static,
) -> Option<AnyElement> {
    let current = history.current();
    let known = history.len();
    if known == 0 || (known == 1 && !next && !partial && summary.is_none()) {
        return None;
    }
    let navigate = Rc::new(navigate);
    let previous = navigate.clone();
    let following = navigate.clone();
    let first = current
        .saturating_sub(1)
        .max(1)
        .min(known.saturating_sub(2).max(1));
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
                    .disabled(busy || current == 1)
                    .on_click(move |_, window, cx| previous(current - 1, window, cx)),
            ),
        );
    for page in first..=known.min(first + 2) {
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
                .disabled(busy || !(current < known || next))
                .on_click(move |_, window, cx| following(current + 1, window, cx)),
        ),
    );
    if known > 3 {
        controls = controls.child(
            div().w(gpui::px(100.0)).child(
                Select::new(
                    "pager-known",
                    (1..=known).map(|page| Choice::new(page.to_string(), format!("Page {page}"))),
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
    let coverage = if partial {
        Some("Partial results")
    } else if next {
        Some("Known pages")
    } else {
        None
    };
    let status = match (coverage, summary) {
        (Some(coverage), Some(summary)) => Some(format!("{summary} · {coverage}")),
        (Some(coverage), None) => Some(coverage.into()),
        (None, summary) => summary,
    };
    if let Some(status) = status {
        controls = controls.child(
            div()
                .id("pager-status")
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
