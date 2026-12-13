//! Shared page-content geometry for the production pages.
//!
//! The Shell island already gives every page the same viewport and tab strip; what drifted between
//! pages was each page's own content padding and heading sizes. These values are the single
//! reference the mounted pages use, so a page cannot invent a second rhythm:
//!
//! - `PAGE_GUTTER` matches Home's `px_4` body padding, so titles and list edges line up across
//!   Home, Notifications, Issues and Pull Requests.
//! - `PAGE_TOP` matches Home's `pt_4`.
//! - `PAGE_BOTTOM` is the required content-end breathing room, not an outer viewport mask.
//! - `PAGE_HEADER_HEIGHT` matches Home's column header row and is the height Notifications uses for
//!   its title line.
//!
//! Values live here rather than in `geometry.rs` so this task's page work does not rewrite the
//! shared island/sidebar geometry module that unrelated work also reads.

use gpui::{
    AnyElement, App, Context, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent,
    Modifiers, ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, div, px,
};
use std::rc::Rc;

use ely_core::{
    primitives::{Icon, IconName},
    theme::{ActiveTheme, IconSize, Radius, TextSize},
};

/// Horizontal page insert, the same 16 logical px Home already uses (`px_4`).
pub(crate) const PAGE_GUTTER: f32 = 16.0;

use crate::ui::{scroll, tooltip::ui_tooltip};

/// Shared reading column width used by detail pages.
pub(crate) const DETAIL_COLUMN_MAX_WIDTH: f32 = 920.0;

/// Callback used by reusable page-level navigation controls.
pub(crate) type PageAction = Rc<dyn Fn(&mut Window, &mut App) + 'static>;

/// Render the shared header used by mounted subpages and their detail views.
pub(crate) fn subpage_header(
    id: impl Into<SharedString>,
    back: AnyElement,
    title: Option<AnyElement>,
    actions: Option<AnyElement>,
    cx: &Context<impl Sized>,
) -> AnyElement {
    let id = id.into();
    let colors = cx.theme().colors.clone();
    let title = title.map(|title| {
        div()
            .flex()
            .items_center()
            .gap_2()
            .min_w_0()
            .child(div().flex_none().w(px(1.0)).h(px(14.0)).bg(colors.border))
            .child(div().min_w_0().truncate().child(title))
            .into_any_element()
    });
    let left = div()
        .min_w_0()
        .flex_1()
        .flex()
        .items_center()
        .gap_2()
        .overflow_hidden()
        .child(back)
        .children(title);
    let content = div()
        .w_full()
        .max_w(px(DETAIL_COLUMN_MAX_WIDTH))
        .mx_auto()
        .px(px(PAGE_GUTTER))
        .py_2p5()
        .flex()
        .items_center()
        .justify_between()
        .gap_2()
        .min_w_0()
        .child(left)
        .children(actions);
    div()
        .id(id.clone())
        .debug_selector(move || id.to_string())
        .flex_none()
        .w_full()
        .min_w_0()
        .pr(px(scroll::LIST_BAR_LANE))
        .border_b_1()
        .border_color(colors.border)
        .child(content)
        .into_any_element()
}

/// Render the shared back control. Its full label remains visible for accessibility and makes
/// the destination explicit in narrow detail views.
pub(crate) fn subpage_back_button(
    id: impl Into<SharedString>,
    label: &'static str,
    focus: FocusHandle,
    action: PageAction,
    cx: &Context<impl Sized>,
) -> AnyElement {
    let id = id.into();
    let colors = cx.theme().colors.clone();
    let radius = cx.theme().radius(Radius::Sm);
    let tooltip = label.to_owned();
    let tooltip_for_key = tooltip.clone();
    let click_action = action.clone();
    let key_action = action;
    div()
        .id(id.clone())
        .debug_selector(move || id.to_string())
        .role(gpui::Role::Button)
        .aria_label(tooltip.clone())
        .tooltip(ui_tooltip(tooltip_for_key))
        .tab_index(0)
        .track_focus(&focus)
        .flex_none()
        .flex()
        .items_center()
        .gap_1p5()
        .px_1p5()
        .py_1()
        .rounded(radius)
        .border_1()
        .border_color(gpui::transparent_black())
        .cursor_pointer()
        .text_size(cx.theme().text_size(TextSize::Sm))
        .text_color(colors.fg_muted)
        .hover({
            let fg = colors.fg;
            let hover = colors.hover;
            move |style| style.bg(hover).text_color(fg)
        })
        .focus_visible({
            let focus = colors.focus;
            move |style| style.border_color(focus)
        })
        .on_click(move |_, window, cx| click_action(window, cx))
        .on_key_down(move |event: &KeyDownEvent, window, cx| {
            if !event.is_held
                && event.keystroke.modifiers == Modifiers::none()
                && matches!(event.keystroke.key.as_str(), "enter" | "space")
            {
                cx.stop_propagation();
                key_action(window, cx);
            }
        })
        .child(
            div()
                .debug_selector(|| "release-back-arrow".into())
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .child(Icon::new(IconName::ArrowLeft).size(IconSize::Sm)),
        )
        .child(
            div()
                .debug_selector(|| "release-back-label".into())
                .whitespace_nowrap()
                .child(label),
        )
        .into_any_element()
}

/// Extra inset a *heading row* adds inside the page gutter, matching Home's panel header
/// (`px_2`, 8 logical px). Home's title and its rows therefore start at different x: the title at
/// gutter + 8, the rows at the gutter. Only the title line uses this inset — shifting the list or
/// the empty state by it as well would push the content edges past Home's.
pub(crate) const PAGE_HEADER_INSET: f32 = 8.0;

/// Space above a page's first row of content.
pub(crate) const PAGE_TOP: f32 = 16.0;

/// Required bottom breathing room, placed inside scroll content (or real footer space).
pub(crate) const PAGE_BOTTOM: f32 = 8.0;

/// Title row height, shared with Home's column header so headings sit on one line.
pub(crate) const PAGE_HEADER_HEIGHT: f32 = 40.0;
