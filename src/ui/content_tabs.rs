//! One horizontal in-page content tab strip.
//!
//! The repository page's section tabs (Code, Issues, Pull requests, Releases, Settings) and the
//! pull-request detail page's Conversation / Files changed tabs are the same control, so they are
//! drawn by this one module: icon + label + optional count pill, one shared animated underline
//! ([`TabUnderline`]) on the selected tab's own bottom edge, and one 1px baseline. Before this
//! module each page drew its own version — the repository strip and a second, pill-shaped strip on
//! the pull-request page — so the same bar changed shape between two screens a click apart. There
//! must not be a third imitation: a page that needs these tabs uses this strip.
//!
//! Layout is one row. The tab viewport takes the remaining width and may shrink (labels end in an
//! ellipsis instead of wrapping the strip), and an optional trailing accessory — the repository
//! page's branch selector — is pinned at the right edge, so a narrow window shrinks the tabs rather
//! than pushing the accessory out of the strip or onto a row of its own. The caller decides whether
//! the strip paints the 1px baseline itself (`divider`); a page whose header already ends in that
//! border passes `false`, so the underline still rests on exactly one line.
//!
//! A tab is one tab stop: `Role::Tab`, `aria-selected`, an accessible name, Enter/Space to activate
//! and Left/Right/Home/End to move the selection. A tab takes no border in any state — a keyboard
//! focus is a fill — so its box is identical in every state and the shared band is measured from
//! exactly the box the tab occupies.

use std::rc::Rc;

use ely_core::{
    primitives::{Icon, IconName},
    theme::{ActiveTheme, IconSize, TextSize},
};
use gpui::{
    AnyElement, App, FocusHandle, IntoElement, ParentElement, Role, SharedString,
    StatefulInteractiveElement, Styled, Window, div, prelude::*, px,
};

use super::tab_underline::TabUnderline;

/// Selection callback: the index of the tab the pointer or keyboard activated.
pub(crate) type OnSelect = Rc<dyn Fn(usize, &mut Window, &mut App) + 'static>;

/// One tab as the page has resolved it for this frame.
///
/// This is also the whole visual definition of a tab item: [`draw_tab`] is the only place that
/// decides a tab's padding, icon size, label weight, hover, keyboard focus fill, role, hit target
/// and key handling. Any strip that needs these tabs — including one that scrolls horizontally —
/// draws its items with that function instead of restating the styles.
pub(crate) struct Item {
    /// The element id and debug selector, for example `repository-tab-code`.
    pub selector: String,
    pub label: SharedString,
    pub icon: Option<IconName>,
    /// Optional content drawn after the label: a count pill, a `+/-` stat, and their selectors.
    pub trailing: Option<AnyElement>,
    pub active: bool,
    /// The full accessible name; it stays readable when the visible label is ellipsized.
    pub aria: String,
    /// The tab's own tab stop. The page keeps the handles so focus survives re-renders.
    pub focus: FocusHandle,
    /// Whether the strip may shrink this tab. A strip that shrinks or truncates labels keeps
    /// `true`; a horizontally scrolling strip sets `false` so the tab keeps its whole label.
    pub shrinkable: bool,
}

/// The strip's own chrome, separate from the tabs it draws.
pub(crate) struct Strip {
    /// The debug selector of the whole strip, for example `repository-tabs`.
    pub selector: &'static str,
    /// Horizontal padding inside the strip box.
    pub inset: f32,
    /// Paint the strip's own 1px bottom border. `false` when the host header already ends in it.
    pub divider: bool,
    /// Trailing content pinned outside the shrinking tab viewport (the branch selector).
    pub accessory: Option<AnyElement>,
}

/// Everything one strip needs for one frame.
pub(crate) struct Tabs {
    pub items: Vec<Item>,
    /// The index of the selected [`Item`].
    pub active: usize,
    /// The strip's shared band, so the page can step and inspect the same instance.
    pub underline: TabUnderline,
    pub strip: Strip,
    /// The page's monotonic clock, which paces the band's move.
    pub now_ms: u64,
    /// Reduced motion paints the destination at once.
    pub reduced: bool,
}

/// Draws one tab item of any underline strip.
///
/// This is the single visual definition shared by the shrinking in-page strips and the
/// horizontally scrolling narrow Settings strip: padding, icon size, label weight, text colour,
/// hover (text only, never a background), keyboard focus fill, `Role::Tab`/`aria-selected`, the
/// click/key targets, and the invisible band probe. A strip supplies its own container, scrolling
/// and neighbours; only the item's own appearance and interaction live here.
pub(crate) fn draw_tab(
    index: usize,
    last: usize,
    item: Item,
    focuses: &[FocusHandle],
    underline: &TabUnderline,
    on_select: OnSelect,
    cx: &App,
) -> AnyElement {
    let Item {
        selector,
        label,
        icon,
        trailing,
        active,
        aria,
        focus,
        shrinkable,
    } = item;
    let theme = cx.theme();
    let colors = &theme.colors;
    let small = theme.text_size(TextSize::Sm);
    let debug = selector.clone();
    let fg = if active { colors.fg } else { colors.fg_muted };
    let hover_fg = colors.fg;
    let focus_bg = colors.hover;
    let click_focus = focus.clone();
    let click_select = on_select.clone();
    let key_select = on_select;
    let next_focus = focuses.to_vec();
    div()
        .id(selector)
        .debug_selector(move || debug.clone())
        .role(Role::Tab)
        .aria_selected(active)
        .aria_label(aria)
        .track_focus(&focus)
        .tab_index(0)
        // The band is placed from this tab's painted bounds, so it must be the tab's own box: no
        // extra wrapper between the tab and the strip's relative container.
        .relative()
        .flex()
        .items_center()
        .gap_1p5()
        .when(shrinkable, |tab| tab.flex_shrink(1.0).min_w_0())
        .when(!shrinkable, |tab| tab.flex_none().whitespace_nowrap())
        .px_2()
        .py_2()
        .cursor_pointer()
        .text_size(small)
        .text_color(fg)
        // Hover changes the label only. A background wash here would be a second, divergent
        // hover treatment for the same control.
        .hover(move |style| style.text_color(hover_fg))
        // Keyboard focus is a fill, deliberately not a border: the shared band is measured from
        // this tab's own box, and a border would inset that measurement by a pixel in every state
        // instead of only when focused.
        .focus_visible(move |style| style.bg(focus_bg))
        .on_click(move |_, window, cx| {
            window.focus(&click_focus, cx);
            click_select(index, window, cx);
        })
        .on_key_down(move |event: &gpui::KeyDownEvent, window, cx| {
            if event.is_held || event.keystroke.modifiers.modified() {
                return;
            }
            let target = match event.keystroke.key.as_str() {
                "enter" | "space" => Some(index),
                "right" | "down" => Some(if index == last { 0 } else { index + 1 }),
                "left" | "up" => Some(if index == 0 { last } else { index - 1 }),
                "home" => Some(0),
                "end" => Some(last),
                _ => None,
            };
            let Some(target) = target else {
                return;
            };
            cx.stop_propagation();
            if let Some(next) = next_focus.get(target) {
                window.focus(next, cx);
            }
            key_select(target, window, cx);
        })
        .children(icon.map(|icon| Icon::new(icon).size(IconSize::Xs).color(fg)))
        // Width is the active-weight width in both states, so selecting a tab moves no neighbour
        // and the shared band measures one stable box. A shrinking strip additionally ellipsizes
        // the label instead of wrapping; a scrolling strip keeps the whole label.
        .child(if shrinkable {
            TabUnderline::fitted_label(label, active)
        } else {
            TabUnderline::label(label, active)
        })
        .children(trailing)
        // Invisible measurement only: it registers no hitbox, so the tab's cursor, hover, focus
        // ring and click target are unchanged.
        .child(underline.probe(index))
        .into_any_element()
}

/// Draws the strip and returns it as one element.
pub(crate) fn render(tabs: Tabs, on_select: OnSelect, cx: &App) -> AnyElement {
    let Tabs {
        items,
        active,
        underline,
        strip,
        now_ms,
        reduced,
    } = tabs;
    let theme = cx.theme();
    let colors = theme.colors.clone();
    let focuses: Vec<FocusHandle> = items.iter().map(|item| item.focus.clone()).collect();
    let last = items.len().saturating_sub(1);
    let tabs: Vec<AnyElement> = items
        .into_iter()
        .enumerate()
        .map(|(index, item)| {
            draw_tab(
                index,
                last,
                item,
                &focuses,
                &underline,
                on_select.clone(),
                cx,
            )
        })
        .collect();
    let band = underline.layer(active, colors.accent, reduced, now_ms);
    let Strip {
        selector,
        inset,
        divider,
        accessory,
    } = strip;
    div()
        .id(selector)
        .debug_selector(move || selector.to_string())
        .role(Role::TabList)
        .flex()
        .items_center()
        .gap_2()
        .flex_none()
        .w_full()
        .min_w_0()
        .px(px(inset))
        .when(divider, |strip| {
            strip.border_b_1().border_color(colors.border)
        })
        // One line, no wrapping: the shared band sits on the selected tab's own bottom edge, which
        // is also this strip's baseline. A wrapped strip would draw that underline between two tab
        // rows instead.
        .child(
            div()
                .relative()
                .flex()
                .items_center()
                .flex_1()
                .min_w_0()
                .gap_2()
                .children(tabs)
                .child(band),
        )
        .children(accessory)
        .into_any_element()
}
