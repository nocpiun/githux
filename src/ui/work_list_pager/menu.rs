use super::{CONTROL_GAP, DrawnMenu, Gap, MENU_INSET, Navigate, PageNumbers, PagerState, Reveal};
use ely_core::{
    forms::surface,
    theme::{ActiveTheme, ControlSize},
};
use gpui::{
    Anchor, App, AvailableSpace, Bounds, Entity, IntoElement, MouseButton, ParentElement, Pixels,
    Role, ScrollStrategy, Styled, Window, anchored, deferred, div, point, prelude::*, px, size,
    uniform_list,
};
use std::{ops::Range, rc::Rc};

pub(super) struct MenuPages {
    pub(super) pages: Rc<PageNumbers>,
    pub(super) range: Range<usize>,
    pub(super) kind: Gap,
    pub(super) current: usize,
}

impl MenuPages {
    fn page(&self, row: usize) -> usize {
        self.pages
            .gap_page(self.kind, &self.range, self.current, row)
    }

    fn row(&self, page: usize) -> Option<usize> {
        self.pages
            .gap_row(self.kind, &self.range, self.current, page)
    }
}

pub(super) fn gap_menu(
    anchor: Bounds<Pixels>,
    pages: MenuPages,
    state: Entity<PagerState>,
    navigate: Navigate,
    window: &mut Window,
    cx: &mut App,
) {
    let viewport_size = window.viewport_size();
    let top_space = anchor.top() - MENU_INSET;
    let bottom_space = viewport_size.height - anchor.bottom() - MENU_INSET;
    let available = top_space.max(bottom_space) - CONTROL_GAP;
    let theme = cx.theme();
    let rem = window.rem_size();
    let row_height = theme.control_height(ControlSize::Sm).to_pixels(rem);
    let count = pages.range.len();
    let border_and_padding = gpui::rems(0.5).to_pixels(rem) + px(2.0);
    let height = (row_height * count as f32 + border_and_padding)
        .min(theme.list_max_height().to_pixels(rem))
        .min(available);
    let width = px(124.0).min(viewport_size.width - MENU_INSET * 2.0);
    if height < row_height + border_and_padding || width <= px(0.0) {
        PagerState::dismiss(&state, true, window, cx);
        return;
    }
    let up = height > bottom_space - CONTROL_GAP && top_space > bottom_space;
    let colors = theme.colors.clone();
    let (corner, at) = if up {
        (
            Anchor::BottomLeft,
            point(anchor.left(), anchor.top() - CONTROL_GAP),
        )
    } else {
        (
            Anchor::TopLeft,
            point(anchor.left(), anchor.bottom() + CONTROL_GAP),
        )
    };
    let (focus, chosen_page, scroll) = {
        let model = state.read(cx);
        let open = model.open.as_ref().expect("the open gap has been measured");
        (model.menu_focus.clone(), open.page, open.scroll.clone())
    };
    let mut highlighted = pages
        .row(chosen_page)
        .unwrap_or(0)
        .min(count.saturating_sub(1));
    // Two different things move the drawn window, and they need opposite responses. The wheel
    // moves the reader away from the highlight, so the highlight must follow to a row that is
    // actually drawn. A resize or reflow changes the menu's own layout under the same chosen page,
    // so the highlight must stay and the list must be scrolled back to it. Layout and offset are
    // therefore recorded per frame and compared separately: a shrink can clamp the offset as a
    // side effect, so a changed offset alone does not prove the reader scrolled.
    let (viewport, offset) = {
        let state = scroll.0.borrow();
        (
            // The list fills the popup, so this frame's popup height is the authoritative extent:
            // after a shrink the handle still reports the previous, taller layout for one frame.
            state.base_handle.bounds().size.height,
            state.base_handle.offset().y,
        )
    };
    let first_visible = if row_height > px(0.0) {
        ((-offset / row_height).floor().max(0.0)) as usize
    } else {
        0
    };
    let visible_rows = if row_height > px(0.0) {
        ((viewport / row_height).ceil() as usize).max(1)
    } else {
        1
    };
    let drawn_window = (viewport > px(0.0) && count > 0).then(|| {
        (
            first_visible.min(count - 1),
            (first_visible + visible_rows - 1).min(count - 1),
        )
    });
    let open = state.read(cx).open.as_ref();
    let reveal_pending = open.and_then(|open| open.reveal);
    let previous = open.and_then(|open| open.drawn);
    match drawn_window {
        Some((first, last)) => {
            let relaid = previous.is_some_and(|previous| {
                previous.viewport != viewport
                    || previous.row_height != row_height
                    || previous.count != count
            });
            // With no recorded frame an offset of zero is still the first layout; any other offset
            // means the reader wheeled the menu before it was first drawn.
            let wheeled = previous.map_or(offset != px(0.0), |previous| previous.offset != offset);
            match reveal_pending {
                // The keyboard asked for a row and the list has not shown it yet. The deferred
                // scroll lands on the next layout, so allow a couple of frames before giving up.
                Some(reveal) if relaid && !(first..=last).contains(&reveal.row) => {
                    // The reflow changed the row a page sits on; keep the page and reveal it again.
                    state.update(cx, |state, _| {
                        if let Some(open) = state.open.as_mut() {
                            open.reveal = Some(Reveal {
                                row: highlighted,
                                waits: 0,
                                guard_activation: reveal.guard_activation,
                            });
                        }
                    });
                    scroll.scroll_to_item(highlighted, ScrollStrategy::Top);
                }
                Some(Reveal {
                    row: target,
                    waits,
                    guard_activation,
                }) if !(first..=last).contains(&target) => {
                    if waits >= 2 {
                        let row = highlighted.clamp(first, last);
                        let page = pages.page(row);
                        state.update(cx, |state, _| {
                            if let Some(open) = state.open.as_mut() {
                                open.page = page;
                                open.row = row;
                                open.reveal = None;
                            }
                        });
                        highlighted = row;
                    } else {
                        state.update(cx, |state, _| {
                            if let Some(open) = state.open.as_mut() {
                                open.reveal = Some(Reveal {
                                    row: target,
                                    waits: waits + 1,
                                    guard_activation,
                                });
                            }
                        });
                    }
                }
                Some(_) => {
                    state.update(cx, |state, _| {
                        if let Some(open) = state.open.as_mut() {
                            open.reveal = None;
                        }
                    });
                }
                None if !(first..=last).contains(&highlighted) => {
                    if wheeled && !relaid {
                        // The reader scrolled away: keep Enter on something they can see.
                        let row = highlighted.clamp(first, last);
                        let page = pages.page(row);
                        state.update(cx, |state, _| {
                            if let Some(open) = state.open.as_mut() {
                                open.page = page;
                                open.row = row;
                            }
                        });
                        highlighted = row;
                    } else {
                        // A layout change under the same chosen page: bring that page back into
                        // view instead of silently moving the choice. Enter must not act on the
                        // intervening frame, so treat the reveal as outstanding.
                        state.update(cx, |state, _| {
                            if let Some(open) = state.open.as_mut() {
                                open.reveal = Some(Reveal {
                                    row: highlighted,
                                    waits: 0,
                                    guard_activation: true,
                                });
                            }
                        });
                        scroll.scroll_to_item(highlighted, ScrollStrategy::Top);
                    }
                }
                None => {}
            }
            state.update(cx, |state, _| {
                if let Some(open) = state.open.as_mut() {
                    open.drawn = Some(DrawnMenu {
                        first,
                        last,
                        offset,
                        count,
                        row_height,
                        viewport,
                    });
                }
            });
        }
        None => state.update(cx, |state, _| {
            if let Some(open) = state.open.as_mut() {
                open.drawn = None;
            }
        }),
    }
    // A pending reveal is cleared by a later prepaint (when the row is drawn or the fallback
    // fires). Nothing else schedules that frame once the list has applied its scroll, so ask for
    // one; otherwise the guarded activation keys would keep doing nothing on an idle window.
    if state
        .read(cx)
        .open
        .as_ref()
        .is_some_and(|open| open.reveal.is_some())
    {
        window.request_animation_frame();
    }
    let pages = Rc::new(pages);
    let select = {
        let state = state.clone();
        let pages = pages.clone();
        Rc::new(move |row, window: &mut Window, cx: &mut App| {
            PagerState::dismiss(&state, false, window, cx);
            navigate(pages.page(row), window, cx);
        })
    };
    let key_pages = pages.clone();
    let rows = uniform_list("pager-gap-list", count, {
        let select = select.clone();
        move |range, _, _| {
            range
                .map(|row| {
                    let page = pages.page(row);
                    let select = select.clone();
                    div()
                        .id(row)
                        .role(Role::MenuItem)
                        .aria_label(format!("Page {page}"))
                        .debug_selector(move || format!("pager-menu-page-{page}"))
                        .h(row_height)
                        .w_full()
                        .flex()
                        .items_center()
                        .rounded_md()
                        .px_2()
                        .cursor_pointer()
                        .aria_selected(row == highlighted)
                        .when(row == highlighted, |item| {
                            item.aria_active_descendant().bg(colors.hover)
                        })
                        .hover(|style| style.bg(colors.hover))
                        .child(page.to_string())
                        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                        .on_click(move |_, window, cx| select(row, window, cx))
                })
                .collect()
        }
    })
    .size_full()
    .track_scroll(&scroll);
    let outside = state.clone();
    let panel = surface("pager-gap-panel", cx)
        .debug_selector(|| "pager-gap-menu".into())
        .role(Role::Menu)
        .aria_label("Choose a page")
        .track_focus(&focus)
        .occlude()
        .w(width)
        .h(height)
        .p_1()
        .on_mouse_down_out(move |event, window, cx| {
            if !anchor.contains(&event.position) {
                PagerState::dismiss(&outside, true, window, cx);
            }
        })
        .on_key_down(move |event, window, cx| {
            if event.keystroke.modifiers.modified() {
                return;
            }
            let highlighted = state
                .read(cx)
                .open
                .as_ref()
                .and_then(|open| key_pages.row(open.page))
                .unwrap_or(0)
                .min(count.saturating_sub(1));
            let row = match event.keystroke.key.as_str() {
                "escape" | "tab" => {
                    PagerState::dismiss(&state, true, window, cx);
                    cx.stop_propagation();
                    return;
                }
                "enter" | "space" if !event.is_held => {
                    // A re-layout moved the chosen page off screen and the list is scrolling back
                    // to it. Pressing Enter now would open whichever row currently carries the
                    // highlight, so the press is consumed until the page is drawn again.
                    let guarded = state
                        .read(cx)
                        .open
                        .as_ref()
                        .and_then(|open| open.reveal)
                        .is_some_and(|reveal| reveal.guard_activation);
                    if !guarded {
                        select(highlighted, window, cx);
                    } else {
                        // Clearing the guard needs another prepaint, so a consumed press must keep
                        // one scheduled; otherwise the menu stays inert on an idle window.
                        window.request_animation_frame();
                    }
                    cx.stop_propagation();
                    return;
                }
                "up" => highlighted.saturating_sub(1),
                "down" => (highlighted + 1).min(count - 1),
                "home" => 0,
                "end" => count - 1,
                _ => return,
            };
            state.update(cx, |state, _| {
                if let Some(open) = state.open.as_mut() {
                    open.page = key_pages.page(row);
                    open.row = row;
                    open.reveal = Some(Reveal {
                        row,
                        waits: 0,
                        guard_activation: false,
                    });
                }
            });
            scroll.scroll_to_item(row, ScrollStrategy::Top);
            window.refresh();
            cx.stop_propagation();
        })
        .child(rows);
    // Resolve the popup's layout before GPUI prepaints the deferred window overlay.
    deferred(
        anchored()
            .position(at)
            .anchor(corner)
            .snap_to_window_with_margin(MENU_INSET)
            .child(panel),
    )
    .with_priority(1)
    .into_any_element()
    .prepaint_as_root(
        point(px(0.0), px(0.0)),
        size(
            AvailableSpace::Definite(viewport_size.width),
            AvailableSpace::Definite(viewport_size.height),
        ),
        window,
        cx,
    );
}
