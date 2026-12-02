//! The application-level session tab strip drawn at the top of the island.
//!
//! Every tab is one workspace session. Tabs keep one readable width and never compress: once they
//! no longer fit, the scrolling viewport scrolls horizontally instead of shrinking labels, wrapping
//! or widening the island. The real horizontal `ScrollHandle` is driven by shared `scroll::Motion`:
//! discrete wheel input eases, while precise pointer and touch input apply directly. A native
//! horizontal delta wins; vertical wheel is the fallback, and Windows Shift+wheel is not remapped
//! a second time.
//!
//! Layout: one inset on every edge of the strip's own box, then a row that holds the scrolling
//! viewport and a pinned toolbar. The toolbar sits outside the viewport, so it neither scrolls nor
//! hides behind the last tab, and the viewport (and therefore the scrollbar and every drag
//! coordinate) is measured without it.
//!
//! A tab is a tab stop with its own focus handle, so keyboard navigation reaches it and Enter/Space
//! activates it. Middle-clicking anywhere in a tab closes it exactly once and does not activate it;
//! only the tab registers that handler, so the nested close button cannot run a second close. The
//! close affordance itself is shown while the tab is hovered or active, with no fade, and its slot
//! is always reserved so nothing shifts.
//!
//! Dragging a tab horizontally asks the shell to reorder the session collection by [`TabId`];
//! nothing is closed, recreated or re-identified. While the pointer is held, GPUI's drag view
//! draws a non-interactive [`TabGhost`] that matches the lifted tab's icon, label and geometry and
//! travels one-for-one with the pointer at its initial grab offset; the drag cursor stays the
//! default arrow and the strip's own entry stays in place as the source marker. The ghost never
//! takes pointer/hit tests, so it cannot intercept a drop, and it disappears as soon as the drag
//! ends (drop, Escape/cancel, release outside the strip or a lost window focus).

use std::cell::Cell;
use std::rc::Rc;

use crate::ui::shell_refresh::RefreshState;
use crate::ui::tooltip::ui_tooltip;
use ely_core::{
    buttons::{ButtonVariant, IconButton},
    motion::Spinner,
    primitives::{Icon, IconName},
    theme::{ActiveTheme, ControlSize, IconSize, Radius, TextSize},
    typography::Ellipsis,
};
use gpui::{
    AnyElement, App, CursorStyle, ElementId, FocusHandle, FontWeight, IntoElement, MouseButton,
    ParentElement, Render, Role, ScrollHandle, StatefulInteractiveElement, Styled, Window, div,
    prelude::*, px, transparent_black,
};

use crate::workspace::{Route, TabId};

use super::geometry::{
    TAB_CLOSE_SIZE, TAB_GAP, TAB_HEIGHT, TAB_ICON_GAP, TAB_LABEL_GAP, TAB_SCROLLBAR_BAND,
    TAB_STRIP_HEIGHT, TAB_STRIP_INSET, TAB_TOOLBAR_GAP, TAB_TOOLBAR_WIDTH, TAB_WIDTH,
};
use super::interaction;

pub(super) type Run = Rc<dyn Fn(&mut Window, &mut App) + 'static>;
/// A strip callback that reports one boolean, such as the pointer entering or leaving.
pub(super) type OnFlag = Rc<dyn Fn(bool, &mut Window, &mut App) + 'static>;
/// A strip callback that reports which session something happened to.
pub(super) type OnTab = Rc<dyn Fn(TabId, &mut Window, &mut App) + 'static>;
/// Drag start reports the payload lifetime as well as the session identity.
pub(super) type OnDragStart = Rc<dyn Fn(TabId, Rc<Cell<bool>>, &mut Window, &mut App) + 'static>;
/// A strip callback that also carries the pointer position, used while a drag moves.
pub(super) type OnTabAt =
    Rc<dyn Fn(TabId, gpui::Point<gpui::Pixels>, &mut Window, &mut App) + 'static>;

/// One session as the shell has resolved it for this frame.
pub(super) struct Entry {
    pub id: TabId,
    pub index: usize,
    /// The repository/page text. It is the only part of the label the strip ellipsizes.
    pub subject: String,
    /// The item number of an Issue/pull-request tab. It is drawn after `subject` and never
    /// truncates, so two tabs of one repository stay distinguishable in a narrow strip.
    pub number: Option<u64>,
    /// Full identity for the tooltip and the accessible name: kind, repository, number and the
    /// page title when it is already known.
    pub description: String,
    pub icon: IconName,
    pub status: Option<super::work_item_visuals::StateChipSpec>,
    pub active: bool,
    pub focus: FocusHandle,
    pub select: Run,
    pub close: Run,
}

/// A tab on its way, as GPUI's drag payload carries it.
pub(super) struct TabDrag {
    pub id: TabId,
    /// Which strip produced the drag, so another strip's drag is ignored.
    pub owner: gpui::EntityId,
    /// True only while this exact payload is alive. Shell cleanup may run after an account
    /// observer, when another gesture has already replaced this drag.
    pub alive: Rc<Cell<bool>>,
    /// The icon and label the lifted tab must draw, independent of the strip's own (still visible)
    /// entry. Copied when the drag starts because a mid-drag route title change must not alter
    /// the ghost the pointer is already carrying.
    pub subject: String,
    pub number: Option<u64>,
    pub icon: IconName,
    status: Option<super::work_item_visuals::StateChipSpec>,
}

impl Drop for TabDrag {
    fn drop(&mut self) {
        self.alive.set(false);
    }
}

/// Retire only the captured payload. Its `Drop` invalidates this lifetime even if a later drag
/// belongs to another window, so deferred account cleanup never needs to guess the active owner.
pub(super) fn cancel_platform_drag(
    alive: Rc<Cell<bool>>,
    handle: gpui::AnyWindowHandle,
    cx: &mut App,
) {
    cx.defer(move |cx| {
        if alive.get() {
            let _ = handle.update(cx, |_, window, cx| {
                cx.stop_active_drag(window);
            });
        }
    });
}

/// The lifted tab's preview, drawn by GPUI at `pointer - cursor_offset` on every frame of an
/// active drag. It never takes the pointer, never starts or accepts a drag, and has no tooltip or
/// hover affordances, so its only effect is paint: the strip's own drop/reorder logic keeps
/// running underneath it, and once the drag ends it stops being drawn. Like the tooltip roots in
/// [`crate::ui::tooltip`], it is prepainted outside the shell's `FocusScope`, so it carries the
/// theme's UI family itself instead of falling back to the system face.
struct TabGhost {
    subject: String,
    number: Option<u64>,
    icon: IconName,
    status: Option<super::work_item_visuals::StateChipSpec>,
}

impl Render for TabGhost {
    fn render(
        &mut self,
        _window: &mut Window,
        cx: &mut gpui::Context<'_, TabGhost>,
    ) -> impl IntoElement {
        let theme = cx.theme();
        let colors = &theme.colors;
        let radius = theme.radius(Radius::Md);
        let text = theme.text_size(TextSize::Sm);
        let font_family = theme.font_family.clone();
        let icon = self.status.as_ref().map_or_else(
            || {
                Icon::new(self.icon)
                    .size(IconSize::Xs)
                    .color(colors.fg)
                    .into_any_element()
            },
            |status| status.glyph(IconSize::Xs, colors),
        );
        let label = label_row(
            self.subject.clone(),
            self.number,
            "tab-drag-ghost".to_string(),
        );
        // A carried tab is drawn over the strip it came from, so it takes the theme's floating
        // layer through the shared elevation seam: one place decides offsets, blur and the
        // mode-aware color, and the light window no longer borrows the dark mode's dense black.
        crate::ui::elevation::attach(div(), cx)
            .debug_selector(|| "tab-drag-ghost".to_string())
            .font_family(font_family)
            .flex()
            .flex_none()
            .items_center()
            .gap(px(TAB_ICON_GAP))
            .w(px(TAB_WIDTH))
            .h(px(TAB_HEIGHT))
            .pl(px(8.0))
            .pr(px(4.0))
            .rounded(radius)
            .border_1()
            .border_color(colors.border)
            .bg(colors.surface)
            .text_size(text)
            .text_color(colors.fg)
            .font_weight(FontWeight::MEDIUM)
            .child(icon)
            .child(label)
            // The close slot is reserved so the label occupies exactly the same width as the
            // still-visible source tab; the button itself is not part of the ghost.
            .child(div().flex().flex_none().size(px(TAB_CLOSE_SIZE)))
            .into_any_element()
    }
}

/// The label row shared by a tab and its drag ghost: the repository/page text yields width, the
/// Issue/pull-request number never does. `debug` prefixes the two parts' selectors so a test can
/// prove the number keeps its own box while the repository text is cut.
fn label_row(subject: String, number: Option<u64>, debug: String) -> gpui::Div {
    let number = number.map(|number| format!("#{number}"));
    let number_debug = format!("{debug}-number");
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .items_center()
        .gap(px(TAB_LABEL_GAP))
        .child(
            div()
                .debug_selector(move || format!("{debug}-label"))
                .flex_1()
                .min_w_0()
                .child(Ellipsis::new(subject)),
        )
        .children(number.map(|number| {
            div()
                .debug_selector(move || number_debug.clone())
                .flex_none()
                .whitespace_nowrap()
                .child(number)
        }))
}

/// Everything the strip needs for one frame.
pub(super) struct View {
    pub entries: Vec<Entry>,
    pub scroll: ScrollHandle,
    /// The tab being dragged, if any: it stays in place but is drawn as the lifted item.
    pub dragging: Option<TabId>,
    /// Where the dragged tab would land, as an insertion slot between the tabs currently shown.
    /// This is the same coordinate the marker is drawn in, so the line matches the drop.
    pub drop_at: Option<usize>,
    pub toolbar: AnyElement,
    pub on_hover: OnFlag,
    pub on_drag_start: OnDragStart,
    pub on_drag_move: OnTabAt,
    pub on_drop: OnTab,
}

/// The icon a session tab shows for its page kind.
pub(super) fn route_icon(route: &Route) -> IconName {
    match route {
        Route::Home => IconName::House,
        Route::Settings => IconName::Settings,
        Route::Profile | Route::UserProfile { .. } => IconName::User,
        Route::Notifications => IconName::Bell,
        Route::Issues | Route::Issue { .. } => IconName::CircleDot,
        Route::PullRequests | Route::PullRequest { .. } => IconName::GitPullRequest,
        Route::Repository { .. } => IconName::Folder,
    }
}

/// The strip: the inset box, the scrolling viewport with its scrollbar, and the pinned toolbar.
///
/// `owner` identifies this strip's drag payloads, so a payload from another strip is ignored.
pub(super) fn strip(
    view: View,
    owner: gpui::EntityId,
    scrollbar: AnyElement,
    wheel_overlay: AnyElement,
    cx: &App,
) -> AnyElement {
    let entries = &view.entries;
    // Only the tabs are children of the scrolling row. The drop marker is an overlay, so showing
    // it never shifts a tab and the slot arithmetic (`index × step`) stays exact.
    // The drop is accepted by the whole scrolling viewport, not by individual tabs: the marked
    // insertion positions are the gaps between tabs and the empty space after the last one, and a
    // release there must apply the reorder the marker showed. The pinned toolbar is outside this
    // element, so it can never be a drop target.
    let on_drop = view.on_drop.clone();
    let rows = div()
        .id("tab-scroll")
        .debug_selector(|| "tab-scroll".to_string())
        .relative()
        .flex()
        .flex_row()
        .flex_none()
        .items_center()
        .gap(px(TAB_GAP))
        .h(px(TAB_HEIGHT))
        .min_w_0()
        // The only scrollable axis: a vertical wheel therefore moves this row sideways, and a
        // native horizontal delta (or Windows' Shift+wheel) moves it by itself.
        .overflow_x_scroll()
        .track_scroll(&view.scroll)
        .on_drop(move |drag: &TabDrag, window, cx| {
            if drag.owner != owner {
                return;
            }
            on_drop(drag.id, window, cx);
        })
        .children(entries.iter().map(|entry| tab(entry, &view, owner, cx)));

    let marker = view
        .dragging
        .zip(view.drop_at)
        .map(|(_, slot)| insertion_marker(slot, view.scroll.offset().x, cx));

    // The overlay belongs to the non-scrolling viewport, not the row: as a row child it would
    // travel with the content and leave the visible right side uncovered once the strip scrolls.
    // It sits above the scrollbar band's siblings only in paint order, so the thumb keeps its own
    // hit target below and tab clicks still reach their own nodes.
    let wheel_viewport = div()
        .debug_selector(|| "tab-wheel-viewport".to_string())
        .relative()
        .flex()
        .flex_col()
        .flex_none()
        .w_full()
        .h(px(TAB_HEIGHT))
        .child(rows)
        .child(wheel_overlay);

    let scrollbar_band = div()
        .debug_selector(|| "tab-scrollbar-band".to_string())
        .relative()
        .flex_none()
        .w_full()
        .h(px(TAB_SCROLLBAR_BAND))
        .child(scrollbar);

    let viewport = div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .relative()
        .child(wheel_viewport)
        .children(marker)
        .child(scrollbar_band);

    // The hover zone is the whole strip, so the inset edges count as "over the tab bar" too.
    let on_hover = view.on_hover.clone();
    div()
        .id("tab-strip-box")
        .debug_selector(|| "tab-strip".to_string())
        .flex()
        .flex_row()
        .flex_none()
        .items_start()
        .h(px(TAB_STRIP_HEIGHT))
        .w_full()
        .min_w_0()
        .pt(px(TAB_STRIP_INSET))
        .pl(px(TAB_STRIP_INSET))
        .pr(px(TAB_STRIP_INSET))
        .overflow_hidden()
        .on_hover(move |hovered, window, cx| on_hover(*hovered, window, cx))
        .child(viewport)
        .child(
            div()
                .debug_selector(|| "tab-toolbar".to_string())
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                // A square slot aligned with the tab row keeps the button's top and right
                // gaps equal; the scrollbar band belongs only to the viewport.
                .h(px(TAB_HEIGHT))
                .w(px(TAB_TOOLBAR_WIDTH))
                .child(view.toolbar),
        )
        .into_any_element()
}

/// The toolbar pinned to the strip's right edge. It holds the active-page `tab-refresh` control
/// immediately followed by the `right-sidebar-toggle` button:
/// - `tab-refresh`: enabled `RotateCw` when the active tab has refreshable mounted data, animated
///   `Spinner` in the same fixed slot while refreshing, and disabled otherwise.
/// - `right-sidebar-toggle`: fixed ghost `PanelRight` toggle with visible selected state when open,
///   tooltip and accessible name reflecting expand/collapse, and a stable focus handle.
pub(super) fn toolbar(
    refresh: RefreshState,
    on_refresh: Run,
    right_sidebar_open: bool,
    right_sidebar_toggle_focus: FocusHandle,
    on_toggle_right_sidebar: Run,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let colors = &theme.colors;
    let tooltip = refresh.tooltip();
    let side = theme.control_height(ControlSize::Sm);
    let radius = theme.radius(Radius::Md);
    let refresh_control = match refresh {
        RefreshState::Refreshing { .. } => div()
            .id("tab-refresh-slot")
            .debug_selector(|| "tab-refresh".to_string())
            .role(Role::ProgressIndicator)
            .aria_label(tooltip)
            .tooltip(ui_tooltip(tooltip))
            .flex()
            .items_center()
            .justify_center()
            .size(side)
            .child(
                div()
                    .debug_selector(|| "tab-refresh-spinner".to_string())
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(Spinner::new("tab-refresh-loading").size(IconSize::Sm)),
            )
            .into_any_element(),
        RefreshState::Ready { .. } => div()
            .id("tab-refresh-slot")
            .debug_selector(|| "tab-refresh".to_string())
            .tooltip(ui_tooltip(tooltip))
            .child(
                IconButton::new("tab-refresh", IconName::RotateCw)
                    .size(ControlSize::Sm)
                    .variant(ButtonVariant::Ghost)
                    .disabled(false)
                    .on_click(move |_, window, cx| on_refresh(window, cx)),
            )
            .into_any_element(),
        RefreshState::Disabled { .. } => div()
            .id("tab-refresh-slot")
            .debug_selector(|| "tab-refresh".to_string())
            .tooltip(ui_tooltip(tooltip))
            .child(
                IconButton::new("tab-refresh", IconName::RotateCw)
                    .size(ControlSize::Sm)
                    .variant(ButtonVariant::Ghost)
                    .disabled(true),
            )
            .into_any_element(),
    };

    let toggle_label = if right_sidebar_open {
        "Collapse right sidebar"
    } else {
        "Expand right sidebar"
    };
    let toggle_hover = colors.hover;
    let toggle_active = colors.active;
    let toggle_fg = if right_sidebar_open {
        colors.fg
    } else {
        colors.fg_muted
    };
    let toggle_key_run = on_toggle_right_sidebar.clone();
    let toggle_control = div()
        .id("right-sidebar-toggle")
        .debug_selector(|| "right-sidebar-toggle".to_string())
        .role(Role::Button)
        .aria_label(toggle_label)
        .aria_selected(right_sidebar_open)
        .tooltip(ui_tooltip(toggle_label))
        .track_focus(&right_sidebar_toggle_focus)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(side)
        .rounded(radius)
        .border_1()
        .border_color(transparent_black())
        .cursor_pointer()
        .when(right_sidebar_open, |button| button.bg(toggle_active))
        .when(!right_sidebar_open, |button| {
            button
                .hover(move |style| style.bg(toggle_hover))
                .active(interaction::pressed_fill(cx))
        })
        .focus(interaction::focus_ring(cx))
        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
        .on_click(move |_, window, cx| on_toggle_right_sidebar(window, cx))
        .on_key_down(move |event: &gpui::KeyDownEvent, window, cx| {
            if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                cx.stop_propagation();
                toggle_key_run(window, cx);
            }
        })
        .child(
            Icon::new(IconName::PanelRight)
                .size(IconSize::Sm)
                .color(toggle_fg),
        );

    div()
        .debug_selector(|| "tab-toolbar-content".to_string())
        .flex()
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(TAB_TOOLBAR_GAP))
        .child(refresh_control)
        .child(toggle_control)
        .into_any_element()
}

/// How close to the viewport's edge a drag must be held before the row scrolls itself.
pub(super) const EDGE_ZONE: f32 = 24.0;
/// How far one auto-scroll frame moves the row.
pub(super) const EDGE_STEP: f32 = 12.0;

/// The landing slot for a pointer at `pointer_x` inside the viewport, given the row's current
/// horizontal `offset` (negative once scrolled). `count` is the number of tabs.
///
/// The result is an insertion index: `0` means "before the first tab", `count` means "after the
/// last one". Everything is measured against the scrolling viewport, so the pinned toolbar can
/// never be a target.
pub(super) fn landing_slot(pointer_x: gpui::Pixels, offset: gpui::Pixels, count: usize) -> usize {
    if count == 0 {
        return 0;
    }
    let step = TAB_WIDTH + TAB_GAP;
    // Row position of the pointer, independent of how far the row is scrolled.
    let row_x: f32 = (pointer_x - offset).into();
    let mut slot = 0;
    let mut edge = 0.0;
    for index in 0..count {
        let middle = edge + TAB_WIDTH / 2.0;
        if row_x >= middle {
            slot = index + 1;
        }
        edge += step;
    }
    slot
}

/// A thin line showing where a dropped tab would land. It is positioned from the slot index and
/// the row's own offset, so it sits exactly in the gap the drop would use.
fn insertion_marker(slot: usize, offset: gpui::Pixels, cx: &App) -> AnyElement {
    let step = TAB_WIDTH + TAB_GAP;
    // Before the first tab, between two tabs, or after the last one.
    let along = if slot == 0 {
        -TAB_GAP / 2.0
    } else {
        slot as f32 * step - TAB_GAP - TAB_GAP / 2.0
    };
    let x: f32 = (gpui::px(along) + offset).into();
    div()
        .debug_selector(move || format!("tab-drop-{slot}"))
        .absolute()
        .left(px(x))
        .top_0()
        .w(px(2.0))
        .h(px(TAB_HEIGHT))
        .rounded_full()
        .bg(cx.theme().colors.accent)
        .into_any_element()
}

fn tab(entry: &Entry, view: &View, owner: gpui::EntityId, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let colors = &theme.colors;
    let (fg, muted, hover, active_bg) = (colors.fg, colors.fg_muted, colors.hover, colors.active);
    let (radius, text) = (theme.radius(Radius::Md), theme.text_size(TextSize::Sm));
    let active = entry.active;
    let dragging = view.dragging == Some(entry.id);
    let description = entry.description.clone();
    let id = entry.id;
    let index = entry.index;
    let close_label = format!("Close {description}");
    let label = label_row(entry.subject.clone(), entry.number, format!("tab-{index}"));
    let icon = entry.status.as_ref().map_or_else(
        || {
            Icon::new(entry.icon)
                .size(IconSize::Xs)
                .color(if active { fg } else { muted })
                .into_any_element()
        },
        |status| status.glyph(IconSize::Xs, colors),
    );
    let element_id: ElementId = ("workspace-tab", id.get()).into();
    let group: gpui::SharedString = format!("workspace-tab-{index}").into();

    let select = entry.select.clone();
    let close = entry.close.clone();
    let middle_close = entry.close.clone();
    let start = view.on_drag_start.clone();
    let moved = view.on_drag_move.clone();
    let drag_subject = entry.subject.clone();
    let drag_number = entry.number;
    let drag_icon = entry.icon;
    let payload = TabDrag {
        id,
        owner,
        alive: Rc::new(Cell::new(true)),
        subject: drag_subject,
        number: drag_number,
        icon: drag_icon,
        status: entry.status.clone(),
    };

    div()
        .id(element_id)
        .debug_selector(move || format!("tab-{index}"))
        .role(Role::Tab)
        .aria_selected(active)
        .aria_label(description.clone())
        .when_some(entry.status.as_ref(), |tab, status| {
            tab.aria_description(status.aria_label.clone())
        })
        .group(group.clone())
        .flex()
        .flex_none()
        .items_center()
        .gap(px(TAB_ICON_GAP))
        .w(px(TAB_WIDTH))
        .h(px(TAB_HEIGHT))
        .pl(px(8.0))
        .pr(px(4.0))
        .rounded(radius)
        // A transparent border keeps the box the same size in every state; it never takes the
        // theme's focus colour.
        .border_1()
        .border_color(transparent_black())
        .text_size(text)
        .text_color(if active { fg } else { muted })
        .when(active, |tab| {
            tab.bg(active_bg).font_weight(FontWeight::MEDIUM)
        })
        .when(!active, |tab| {
            tab.hover(move |style| style.bg(hover))
                .active(interaction::pressed_fill(cx))
        })
        // A keyboard focus is the shared ring, so a focused inactive tab never reads as active.
        .focus(interaction::focus_ring(cx))
        .cursor_pointer()
        .track_focus(&entry.focus)
        .on_mouse_down(gpui::MouseButton::Left, |_, window, _| {
            window.prevent_default()
        })
        .on_click(move |_, window, cx| select(window, cx))
        // Middle click closes; `on_aux_click` only receives non-primary buttons, so it never runs
        // the selection, and this is the only aux handler in the tab subtree.
        .on_aux_click(move |event, window, cx| {
            if event.is_middle_click() {
                middle_close(window, cx);
            }
        })
        .when(dragging, |tab| tab.opacity(0.45))
        // Drag handlers are always registered: this `on_drag` callback is what starts a reorder,
        // so gating it on a drag already being in progress would make it unreachable.
        .on_drag(payload, move |drag, _, window, cx| {
            start(drag.id, drag.alive.clone(), window, cx);
            // The pointer grab must read as the default arrow, not the tab's pointing hand. The
            // active drag is registered only after this constructor returns, so apply the style on
            // the next effect flush; it lives for the whole gesture and clears with the drag.
            window.defer(cx, |window, cx| {
                cx.set_active_drag_cursor_style(CursorStyle::Arrow, window);
            });
            cx.new(|_| TabGhost {
                subject: drag.subject.clone(),
                number: drag.number,
                icon: drag.icon,
                status: drag.status.clone(),
            })
        })
        .on_drag_move(move |event: &gpui::DragMoveEvent<TabDrag>, window, cx| {
            if event.drag(cx).owner != owner {
                return;
            }
            // Hover is left to the strip's own hover callback, which reports the real pointer
            // position. The drag's own flag, not a forced hover, keeps the scrollbar visible.
            moved(event.drag(cx).id, event.event.position, window, cx);
        })
        .tooltip(ui_tooltip(description))
        .child(icon)
        .child(label)
        .child(
            // The slot is always present and keeps its width, so showing or hiding the button
            // never moves the label or the neighbouring tabs. Only the button itself is hidden.
            div()
                .id(("workspace-tab-close", id.get()))
                .debug_selector(move || format!("tab-close-{index}"))
                .role(Role::Button)
                .aria_label(close_label)
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(TAB_CLOSE_SIZE))
                .rounded(theme.radius(Radius::Sm))
                .cursor_pointer()
                .hover(move |style| style.bg(hover))
                // Shown while the tab is hovered or active, instantly and without a fade. A
                // keyboard focus is deliberately not a third condition.
                .when(!active, |button| {
                    button
                        .invisible()
                        .group_hover(group.clone(), |style| style.visible())
                })
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    close(window, cx);
                })
                .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                .tooltip(ui_tooltip("Close tab"))
                .child(Icon::new(IconName::X).size(IconSize::Xs).color(muted)),
        )
        .into_any_element()
}
