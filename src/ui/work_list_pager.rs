//! Numbered navigation for paged reading surfaces.
#[path = "work_list_pager/menu.rs"]
mod menu;
#[cfg(test)]
#[path = "work_list_pager/tests.rs"]
mod tests;

use self::menu::{MenuPages, gap_menu};
use ely_core::{
    buttons::{Button, ButtonVariant, IconButton},
    motion::Spinner,
    primitives::{Icon, IconName},
    theme::{ActiveTheme, ControlSize, IconSize, TextSize},
};
use gpui::{
    AnyElement, App, AvailableSpace, Bounds, Context, Entity, FocusHandle, FontWeight, IntoElement,
    ParentElement, Pixels, Rems, Role, ScrollStrategy, Styled, UniformListScrollHandle, Window,
    canvas, div, point, prelude::*, px, rems, size,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
    rc::Rc,
};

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
    pub additional_pages: Vec<usize>,
    pub busy: bool,
    pub loading: bool,
    pub summary: Option<String>,
}

pub(crate) fn incomplete_pages(id: &'static str, cx: &App) -> AnyElement {
    super::compact_status::failed(
        id,
        "Some pages are unavailable",
        "The full page range could not be confirmed.",
        None::<fn(&mut Window, &mut App)>,
        Some(id),
        cx,
    )
}

pub(crate) fn pager(
    history: &PageHistory,
    options: PagerOptions,
    cx: &App,
    navigate: impl Fn(usize, &mut Window, &mut App) + 'static,
) -> Option<AnyElement> {
    let current = history.current();
    if current == 0 {
        return None;
    }
    // Keep retained rows in history, and offer their pages only while the controller allows them.
    let limit = history.page_limit().unwrap_or(usize::MAX);
    let mut reachable: Vec<_> = history
        .ranges
        .range(..=limit)
        .map(|(&page, _)| page)
        .collect();
    let next = options.next.then_some(current + 1);
    for page in options
        .additional_pages
        .iter()
        .copied()
        .chain(next)
        .filter(|&page| history.allows(page))
        .chain([current])
    {
        if let Err(index) = reachable.binary_search(&page) {
            reachable.insert(index, page);
        }
    }
    let pages = match options.last.map(|last| last.min(limit)) {
        Some(last) if last > 0 => PageNumbers::Direct {
            last,
            visited_beyond_end: reachable.into_iter().filter(|&page| page > last).collect(),
        },
        _ => PageNumbers::Known(reachable),
    };
    numbered_pager(current, pages, options, cx, navigate)
}

/// A range whose endpoints and intermediate pages are all immediately addressable.
///
/// `busy` locks the controls for any read, while `loading` decides who draws the
/// progress: a page navigation uses this pager's spinner, and an explicit Refresh
/// keeps the controls locked but leaves the indicator to the Shell.
pub(crate) fn range_pager(
    current: usize,
    last: usize,
    visited_beyond_end: Vec<usize>,
    busy: bool,
    loading: bool,
    cx: &App,
    navigate: impl Fn(usize, &mut Window, &mut App) + 'static,
) -> Option<AnyElement> {
    numbered_pager(
        current,
        PageNumbers::Direct {
            last,
            visited_beyond_end,
        },
        PagerOptions {
            next: false,
            last: None,
            additional_pages: Vec::new(),
            busy,
            loading,
            summary: None,
        },
        cx,
        navigate,
    )
}

const CONTROL_SIZE: ControlSize = ControlSize::Md;
const VERTICAL_PADDING: Rems = rems(0.375);
const CONTROL_GAP: Pixels = px(4.0);
const MENU_INSET: Pixels = px(8.0);

/// Keeps the current range addressable and retains previously visited pages if the range shrinks.
enum PageNumbers {
    Direct {
        last: usize,
        visited_beyond_end: Vec<usize>,
    },
    Known(Vec<usize>),
}

impl PageNumbers {
    fn len(&self) -> usize {
        match self {
            Self::Direct {
                last,
                visited_beyond_end,
            } => *last + visited_beyond_end.len(),
            Self::Known(pages) => pages.len(),
        }
    }

    fn page(&self, index: usize) -> usize {
        match self {
            Self::Direct { last, .. } if index < *last => index + 1,
            Self::Direct {
                last,
                visited_beyond_end,
            } => visited_beyond_end[index - *last],
            Self::Known(pages) => pages[index],
        }
    }

    /// The page a gap menu row selects. Compact pickers list every page except the visible one,
    /// so their rows skip the active page's index. Rows stay ordered by page.
    fn gap_page(&self, kind: Gap, range: &Range<usize>, current: usize, row: usize) -> usize {
        let index = range.start + row;
        self.page(index + usize::from(kind == Gap::Compact && index >= current))
    }

    /// Where a chosen page sits in a gap menu that still offers it, so a reflow can keep the
    /// page rather than an offset into a range that has since changed.
    fn gap_row(
        &self,
        kind: Gap,
        range: &Range<usize>,
        current: usize,
        page: usize,
    ) -> Option<usize> {
        let (mut low, mut high) = (0, range.len());
        while low < high {
            let row = (low + high) / 2;
            match self.gap_page(kind, range, current, row).cmp(&page) {
                std::cmp::Ordering::Less => low = row + 1,
                std::cmp::Ordering::Greater => high = row,
                std::cmp::Ordering::Equal => return Some(row),
            }
        }
        None
    }

    fn neighbors(&self, page: usize) -> [Option<usize>; 2] {
        let index = self.index(page);
        [
            index.checked_sub(1).map(|index| self.page(index)),
            (index + 1 < self.len()).then(|| self.page(index + 1)),
        ]
    }

    fn index(&self, page: usize) -> usize {
        match self {
            Self::Direct { last, .. } if page <= *last => page - 1,
            Self::Direct {
                last,
                visited_beyond_end,
            } => {
                *last
                    + visited_beyond_end
                        .binary_search(&page)
                        .expect("the active page is reachable")
            }
            Self::Known(pages) => pages
                .binary_search(&page)
                .expect("the active page is reachable"),
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Gap {
    Before,
    After,
    Compact,
}

enum Slot {
    Page(usize),
    Gap(Gap, Range<usize>),
}

fn visible_slots(count: usize, current: usize, budget: usize) -> Vec<Slot> {
    if count <= budget {
        return (0..count).map(Slot::Page).collect();
    }
    // Each side needs at most two slots for its endpoint and the pages between it and the window.
    let fits = |start: usize, end: usize| {
        end - start + 1 + start.min(2) + (count - end - 1).min(2) <= budget
    };
    if !fits(current, current) {
        return vec![Slot::Gap(Gap::Compact, 0..count - 1)];
    }

    let mut start = current;
    let mut end = current;
    // Grow outward one page at a time. The loop visits at most as many pages as the rail can show.
    loop {
        let left = start.checked_sub(1).filter(|&left| fits(left, end));
        let right = (end + 1 < count && fits(start, end + 1)).then_some(end + 1);
        match (left, right) {
            (Some(left), Some(right)) => {
                if current - start <= end - current {
                    start = left;
                } else {
                    end = right;
                }
            }
            (Some(left), None) => start = left,
            (None, Some(right)) => end = right,
            (None, None) => break,
        }
    }

    let mut slots = Vec::new();
    if start > 0 {
        slots.push(Slot::Page(0));
        if let Some(slot) = gap_slot(Gap::Before, 1..start) {
            slots.push(slot);
        }
    }
    slots.extend((start..=end).map(Slot::Page));
    if end + 1 < count {
        if let Some(slot) = gap_slot(Gap::After, end + 1..count - 1) {
            slots.push(slot);
        }
        slots.push(Slot::Page(count - 1));
    }
    slots
}

fn gap_slot(kind: Gap, range: Range<usize>) -> Option<Slot> {
    match range.len() {
        0 => None,
        1 => Some(Slot::Page(range.start)),
        _ => Some(Slot::Gap(kind, range)),
    }
}

type Navigate = Rc<dyn Fn(usize, &mut Window, &mut App)>;

struct OpenGap {
    gap: Gap,
    /// The page the highlight stands for. A range can reflow under the open menu, so the row
    /// offset is derived again from this page instead of being carried across.
    page: usize,
    /// The row last resolved for `page`, used to bring it back into view after a reflow.
    row: usize,
    /// A row the list was asked to reveal. Until it shows that row, the drawn window must not
    /// override the intent.
    reveal: Option<Reveal>,
    /// The geometry and offset the menu was last drawn with. A wheel changes only the offset; a
    /// resize changes the geometry. Keeping them apart stops a reflow from being mistaken for the
    /// reader scrolling away from the chosen page.
    drawn: Option<DrawnMenu>,
    scroll: UniformListScrollHandle,
}

/// A row the list has been asked to reveal but has not drawn yet.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct Reveal {
    /// The row to show.
    pub(super) row: usize,
    /// Frames already waited, so a list that cannot reach the row gives up instead of stalling.
    pub(super) waits: u8,
}

/// What the menu drew on its last frame.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct DrawnMenu {
    /// Rows the list drew in that frame.
    pub(super) first: usize,
    pub(super) last: usize,
    /// The list's scroll offset then. An offset change is the reader scrolling; an unchanged
    /// offset with a different window is a re-layout.
    pub(super) offset: Pixels,
    /// Layout inputs, recorded so a reflow can be recognised even at offset zero.
    pub(super) count: usize,
    pub(super) row_height: Pixels,
    pub(super) viewport: Pixels,
}

struct PagerState {
    current_focus: FocusHandle,
    before_focus: FocusHandle,
    after_focus: FocusHandle,
    menu_focus: FocusHandle,
    /// One stable handle per page button so a highlight that becomes visible can hand it focus.
    page_focus: BTreeMap<usize, FocusHandle>,
    open: Option<OpenGap>,
}

impl PagerState {
    fn page_focus(&mut self, index: usize, cx: &mut Context<Self>) -> FocusHandle {
        self.page_focus
            .entry(index)
            .or_insert_with(|| cx.focus_handle().tab_stop(true))
            .clone()
    }

    fn trigger(&self, gap: Gap) -> &FocusHandle {
        match gap {
            Gap::Before => &self.before_focus,
            Gap::After => &self.after_focus,
            Gap::Compact => &self.current_focus,
        }
    }

    fn dismiss(state: &Entity<Self>, restore_trigger: bool, window: &mut Window, cx: &mut App) {
        let focus = state.update(cx, |state, _| {
            let open = state.open.take()?;
            Some(
                if restore_trigger {
                    state.trigger(open.gap)
                } else {
                    &state.current_focus
                }
                .clone(),
            )
        });
        if let Some(focus) = focus {
            window.focus(&focus, cx);
            window.refresh();
        }
    }
}

struct Pager {
    pages: Rc<PageNumbers>,
    current: usize,
    neighbors: [Option<usize>; 2],
    busy: bool,
    loading: bool,
    summary: Option<String>,
    navigate: Navigate,
}

fn numbered_pager(
    current: usize,
    pages: PageNumbers,
    options: PagerOptions,
    cx: &App,
    navigate: impl Fn(usize, &mut Window, &mut App) + 'static,
) -> Option<AnyElement> {
    if pages.len() == 1 && !options.loading && options.summary.is_none() {
        return None;
    }
    let pager = Pager {
        current: pages.index(current),
        neighbors: pages.neighbors(current),
        pages: Rc::new(pages),
        busy: options.busy,
        loading: options.loading,
        summary: options.summary,
        navigate: Rc::new(navigate),
    };
    Some(
        div()
            .id("work-list-pager")
            .debug_selector(|| "work-list-pager".into())
            .w_full()
            .min_w_0()
            .flex_none()
            .child(
                canvas(
                    move |bounds, window, cx| pager.prepaint(bounds, window, cx),
                    |_, mut row, window, cx| {
                        if let Some(row) = &mut row {
                            row.paint(window, cx);
                        }
                    },
                )
                .block()
                .w_full()
                .h(cx.theme().control_height(CONTROL_SIZE) + VERTICAL_PADDING * 2.0),
            )
            .into_any_element(),
    )
}

impl Pager {
    fn prepaint(
        self,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<AnyElement> {
        let state = window.use_keyed_state("pages", cx, |_, cx| PagerState {
            current_focus: cx.focus_handle().tab_stop(true),
            before_focus: cx.focus_handle().tab_stop(true),
            after_focus: cx.focus_handle().tab_stop(true),
            menu_focus: cx.focus_handle(),
            page_focus: BTreeMap::new(),
            open: None,
        });
        let visible = bounds.intersect(&window.content_mask().bounds);
        if visible.is_empty() {
            PagerState::dismiss(&state, false, window, cx);
            return None;
        }
        let theme = cx.theme();
        let rem = window.rem_size();
        // Tabular digits fit with a full em per digit, even with a replacement UI font.
        let side = theme.control_height(CONTROL_SIZE).to_pixels(rem);
        // A one-digit page uses the control's square hit target. Extra digits add only their
        // measured label width, so the control's built-in horizontal padding is not counted twice.
        let digit_width = theme.text_size(TextSize::Sm).to_pixels(rem);
        let max_digits = self.pages.page(self.pages.len() - 1).ilog10() + 1;
        // Keep the visibility budget conservative for multi-digit ranges. The budget must not
        // change merely because the individual controls now reclaim excess one-digit padding.
        let natural_width = side.max(
            digit_width * max_digits as f32
                + theme.control_padding(CONTROL_SIZE).to_pixels(rem) * 2.0
                + px(2.0),
        );
        let width = visible.size.width;
        let summary_width = self.summary.as_ref().map_or(px(0.0), |_| {
            (width / 4.0)
                .min(px(160.0))
                .min((width / 2.0 - CONTROL_GAP).max(px(0.0)))
        });
        let summary_space = if summary_width > px(0.0) {
            summary_width + CONTROL_GAP
        } else {
            px(0.0)
        };
        let controls_width = width - summary_space;
        let slot_width = natural_width.min(controls_width);
        let budget = ((controls_width + CONTROL_GAP) / (slot_width + CONTROL_GAP)).floor() as usize;
        let arrows = budget >= 3;
        let slots = visible_slots(
            self.pages.len(),
            self.current,
            budget.saturating_sub(if arrows { 2 } else { 0 }),
        );
        let control_width = |page: usize| {
            let digits = page.ilog10() + 1;
            side + digit_width * (digits.saturating_sub(1) as f32)
        };
        let control_count = slots.len() + usize::from(arrows) * 2;
        let control_widths: Vec<Pixels> = slots
            .iter()
            .map(|slot| match slot {
                Slot::Page(index) => control_width(self.pages.page(*index)),
                Slot::Gap(..) => side,
            })
            .collect();
        let controls_total = control_widths.iter().copied().sum::<Pixels>()
            + side * (usize::from(arrows) * 2) as f32
            + CONTROL_GAP * (control_count.saturating_sub(1) as f32);
        let centered_left = (width - controls_total).max(px(0.0)) / 2.0;
        let rightmost_left = (width - summary_space - controls_total).max(px(0.0));
        let controls_left = centered_left.min(rightmost_left);
        if state.read(cx).open.is_some() && !state.read(cx).menu_focus.is_focused(window) {
            state.update(cx, |state, _| state.open = None);
        }
        let focused_page =
            state.read(cx).page_focus.iter().find_map(|(index, focus)| {
                focus.is_focused(window).then(|| self.pages.page(*index))
            });
        // A focused page button can become hidden again when the pane shrinks. Reopen the gap
        // for that same page before dropping its handle, so keyboard activation remains reachable.
        if let Some(page) = focused_page
            && let Some((kind, row)) = slots.iter().find_map(|slot| match slot {
                Slot::Gap(kind, range) => self
                    .pages
                    .gap_row(*kind, range, self.current, page)
                    .map(|row| (*kind, row)),
                Slot::Page(_) => None,
            })
        {
            let menu_focus = state.update(cx, |state, _| {
                state.open = Some(OpenGap {
                    gap: kind,
                    page,
                    row,
                    reveal: None,
                    drawn: None,
                    scroll: UniformListScrollHandle::new(),
                });
                state.menu_focus.clone()
            });
            window.focus(&menu_focus, cx);
            window.refresh();
        }
        // Keep a stable handle for every visible page button, so focus can move to one whose page
        // was highlighted in the menu before a reflow made it visible. Handles of pages that left
        // the rail are dropped, so focus can never stay on a control this render no longer draws.
        let page_focus: BTreeMap<usize, FocusHandle> = state.update(cx, |state, cx| {
            state.page_focus.retain(|index, _| {
                slots
                    .iter()
                    .any(|slot| matches!(slot, Slot::Page(page) if page == index))
            });
            slots
                .iter()
                .filter_map(|slot| match slot {
                    Slot::Page(index) => Some((*index, state.page_focus(*index, cx))),
                    Slot::Gap(..) => None,
                })
                .collect()
        });
        let open = state
            .read(cx)
            .open
            .as_ref()
            .map(|open| (open.gap, open.page, open.row));
        // Resolve the chosen page against the current slots: every hidden page belongs to exactly
        // one gap, so a reflow keeps the same page and, when it becomes a visible button, hands
        // focus there instead of leaving Enter on a different control.
        let opened = open.and_then(|(_, page, _)| {
            if self.busy {
                return None;
            }
            slots
                .iter()
                .enumerate()
                .find_map(|(index, slot)| match slot {
                    Slot::Gap(kind, range) => self
                        .pages
                        .gap_row(*kind, range, self.current, page)
                        .map(|row| (index + usize::from(arrows), *kind, range.clone(), row)),
                    Slot::Page(_) => None,
                })
        });
        if let Some((_, kind, _, row)) = opened {
            state.update(cx, |state, _| {
                let Some(open) = state.open.as_mut() else {
                    return;
                };
                open.gap = kind;
                if open.row != row {
                    open.row = row;
                    open.scroll.scroll_to_item(row, ScrollStrategy::Top);
                }
            });
        } else if let Some((_, page, _)) = open {
            // The chosen page is no longer hidden behind a gap. If it is now a page button, hand
            // that control the keyboard so Enter still reaches the same page.
            // `Slot::Page` holds the page index, which is also the key of its stable focus handle.
            // It differs from the slot's position once arrows or gaps precede it, so resolve the
            // index itself and never re-derive it from a row.
            let visible = slots.iter().find_map(|slot| match slot {
                Slot::Page(index) if self.pages.page(*index) == page => Some(*index),
                _ => None,
            });
            match visible {
                Some(index) => {
                    let target = if index == self.current {
                        state.read(cx).current_focus.clone()
                    } else {
                        page_focus[&index].clone()
                    };
                    state.update(cx, |state, _| state.open = None);
                    window.focus(&target, cx);
                    window.refresh();
                }
                None => PagerState::dismiss(&state, false, window, cx),
            }
        }
        let mut row = div().w_full().h_full().relative();
        let mut controls = div()
            .absolute()
            .left(controls_left)
            .top_0()
            .w(controls_total)
            .h_full()
            .flex()
            .items_center()
            .gap(CONTROL_GAP);
        if arrows {
            controls = controls.child(self.arrow(self.neighbors[0], false, side));
        }
        for (slot, slot_width) in slots.into_iter().zip(control_widths) {
            let control = match slot {
                Slot::Page(index) => {
                    let focus = if index == self.current {
                        state.read(cx).current_focus.clone()
                    } else {
                        page_focus[&index].clone()
                    };
                    self.page_button(index, &focus, &state, cx)
                        .into_any_element()
                }
                Slot::Gap(kind, range) => {
                    self.gap_button(kind, range, &state, cx).into_any_element()
                }
            };
            controls = controls.child(div().flex_none().w(slot_width).child(control));
        }
        if arrows {
            controls = controls.child(self.arrow(self.neighbors[1], true, side));
        }
        if let Some((index, kind, range, _)) = opened {
            let pages = self.pages.clone();
            let navigate = self.navigate.clone();
            let state = state.clone();
            let current = self.current;
            controls = controls.on_children_prepainted(move |children, window, cx| {
                let anchor = children[index].intersect(&window.content_mask().bounds);
                if anchor.is_empty() {
                    PagerState::dismiss(&state, false, window, cx);
                } else {
                    gap_menu(
                        anchor,
                        MenuPages {
                            pages: pages.clone(),
                            kind,
                            range: range.clone(),
                            current,
                        },
                        state.clone(),
                        navigate.clone(),
                        window,
                        cx,
                    );
                }
            });
        }
        row = row.child(controls);
        if let Some(summary) = self.summary {
            let status = div()
                .id("pager-status")
                .debug_selector(|| "pager-status".into())
                .role(Role::Group)
                .aria_label(summary.clone())
                .tooltip(super::tooltip::ui_tooltip(summary.clone()))
                .absolute()
                .top_0()
                .bottom_0()
                .right_0()
                .w(summary_width)
                .flex()
                .items_center()
                .justify_end()
                .overflow_hidden()
                .text_color(cx.theme().colors.fg_subtle)
                .text_size(cx.theme().text_size(TextSize::Xs));
            let status = if summary_width >= px(52.0) {
                status.truncate().child(summary)
            } else {
                status
                    .flex()
                    .justify_end()
                    .child(Icon::new(IconName::Info).size(IconSize::Xs))
            };
            row = row.child(status);
        }
        let mut row = row.into_any_element();
        row.layout_as_root(
            size(
                AvailableSpace::Definite(width),
                AvailableSpace::Definite(bounds.size.height),
            ),
            window,
            cx,
        );
        row.prepaint_at(point(visible.left(), bounds.top()), window, cx);
        Some(row)
    }

    fn page_button(
        &self,
        index: usize,
        focus: &FocusHandle,
        state: &Entity<PagerState>,
        cx: &App,
    ) -> impl IntoElement {
        let current = index == self.current;
        let page = self.pages.page(index);
        let name = if current {
            format!("Page {page}, current page")
        } else {
            format!("Page {page}")
        };
        let loading = current && self.loading;
        let disabled = !current && self.busy;
        let navigate = self.navigate.clone();
        // Selecting a page makes it the current one, which is drawn by the stable current-page
        // control. Hand that control the keyboard in the same action, so focus never rests on a
        // per-page handle this render no longer draws.
        let current_focus = state.read(cx).current_focus.clone();
        div()
            .debug_selector(move || format!("pager-page-{page}"))
            .when(loading, |el| {
                el.child(
                    div()
                        .absolute()
                        .size_full()
                        .debug_selector(|| "pager-loading".into()),
                )
            })
            .relative()
            .child(
                Button::new(("pager-page", page), "")
                    .name(name)
                    .full_width()
                    .size(CONTROL_SIZE)
                    .variant(if current {
                        ButtonVariant::Secondary
                    } else {
                        ButtonVariant::Ghost
                    })
                    .focus_handle(focus)
                    .loading(loading)
                    .disabled(disabled)
                    .on_click(move |_, window, cx| {
                        window.focus(&current_focus, cx);
                        navigate(page, window, cx);
                    }),
            )
            .children((!loading).then(|| number_label(page, disabled, cx)))
    }

    fn arrow(&self, page: Option<usize>, forward: bool, width: Pixels) -> impl IntoElement {
        let name = if forward {
            "pager-next"
        } else {
            "pager-previous"
        };
        let navigate = self.navigate.clone();
        div()
            .debug_selector(move || name.into())
            .w(width)
            .flex_none()
            .flex()
            .justify_center()
            .child(
                IconButton::new(
                    name,
                    if forward {
                        IconName::ChevronRight
                    } else {
                        IconName::ChevronLeft
                    },
                )
                .size(CONTROL_SIZE)
                .tooltip(if forward {
                    "Next page"
                } else {
                    "Previous page"
                })
                .disabled(self.busy || page.is_none())
                .on_click(move |_, window, cx| {
                    if let Some(page) = page {
                        navigate(page, window, cx);
                    }
                }),
            )
    }

    fn gap_button(
        &self,
        kind: Gap,
        range: Range<usize>,
        state: &Entity<PagerState>,
        cx: &App,
    ) -> impl IntoElement {
        let id = match kind {
            Gap::Before => "pager-gap-before",
            Gap::After => "pager-gap-after",
            Gap::Compact => "pager-page-picker",
        };
        let current_page = self.pages.page(self.current);
        let compact = kind == Gap::Compact;
        let loading = self.loading && compact;
        let (button, title) = if compact {
            (
                Button::new("button", "").variant(ButtonVariant::Secondary),
                format!("Choose a page, current page {current_page}"),
            )
        } else {
            let first = self.pages.page(range.start);
            let last = self.pages.page(range.end - 1);
            let title = if first == last {
                format!("Page {first}")
            } else {
                format!("Pages {first}–{last}")
            };
            (
                Button::new("button", "")
                    .icon(IconName::Ellipsis)
                    .variant(ButtonVariant::Ghost),
                title,
            )
        };
        let focus = state.read(cx).trigger(kind).clone();
        // A collapsed single-page picker has no hidden row to open on yet; keep the current page
        // so opening it can never resolve to a page the range does not hold.
        let opening_page = if range.is_empty() {
            self.pages.page(self.current)
        } else {
            self.pages.gap_page(kind, &range, self.current, 0)
        };
        let state = state.clone();
        div().debug_selector(|| "pager-gap".into()).child(
            div()
                .id(id)
                .debug_selector(move || id.into())
                .relative()
                .tooltip(super::tooltip::ui_tooltip(title.clone()))
                .child(
                    button
                        .name(title)
                        .size(CONTROL_SIZE)
                        .full_width()
                        .focus_handle(&focus)
                        .loading(loading && self.busy)
                        .disabled(self.busy && !loading)
                        .on_click(move |_, window, cx| {
                            if state
                                .read(cx)
                                .open
                                .as_ref()
                                .is_some_and(|open| open.gap == kind)
                            {
                                PagerState::dismiss(&state, true, window, cx);
                                return;
                            }
                            let menu_focus = state.update(cx, |state, _| {
                                state.open = Some(OpenGap {
                                    gap: kind,
                                    page: opening_page,
                                    row: 0,
                                    reveal: None,
                                    drawn: None,
                                    scroll: UniformListScrollHandle::new(),
                                });
                                state.menu_focus.clone()
                            });
                            window.focus(&menu_focus, cx);
                            window.refresh();
                        }),
                )
                .children((compact && !loading).then(|| number_label(current_page, self.busy, cx)))
                .when(loading, |trigger| {
                    trigger.child(
                        div()
                            .absolute()
                            .inset_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .debug_selector(|| "pager-loading".into())
                            .children(
                                (!self.busy).then(|| {
                                    Spinner::new("pager-picker-spinner").size(IconSize::Sm)
                                }),
                            ),
                    )
                }),
        )
    }
}

// Ely uses the caption as the accessible name when a Button renders text itself. Render the
// numeral over a named button so the button can announce the page and its context as one control.
fn number_label(page: usize, disabled: bool, cx: &App) -> gpui::Div {
    div()
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .font_weight(FontWeight::MEDIUM)
        .text_size(cx.theme().text_size(TextSize::Base))
        .text_color(cx.theme().colors.fg)
        .when(disabled, |label| label.opacity(0.45))
        .child(div().min_w_0().truncate().child(page.to_string()))
}
