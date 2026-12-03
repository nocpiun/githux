//! One compact status vocabulary for page overlays and inline states.
//!
//! These helpers only render host-supplied state. They do not read services, schedule retries or
//! invent empty results. A failure is a warning mark with its readable reason in a tooltip; a busy
//! state uses Ely's own animated spinner. Hosts keep absence and coverage distinct and supply
//! a specific reason when a warning is needed.

use ely_core::{
    buttons::{Button, IconButton},
    motion::Spinner,
    overlays::Popover,
    primitives::{Icon, IconName},
    theme::{ActiveTheme, ControlSize, IconSize, TextSize},
};
use gpui::{
    AnyElement, App, IntoElement, ParentElement, StatefulInteractiveElement, Styled, div,
    prelude::*, px,
};

use super::tooltip::ui_tooltip;

/// A compact loading mark. `label` is the accessible name and tooltip, so an icon-only row remains
/// understandable by hover and assistive technology.
pub fn loading(id: impl Into<gpui::ElementId>, label: impl Into<String>, cx: &App) -> AnyElement {
    let label = label.into();
    let selector = format!("compact-loading-{label}");
    div()
        .id(id.into())
        .debug_selector(move || selector.clone())
        .role(gpui::Role::ProgressIndicator)
        .aria_label(label.clone())
        .tooltip(ui_tooltip(label))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .size(px(16.0))
        .child(
            Spinner::new("compact-status-spinner")
                .size(IconSize::Xs)
                .color(cx.theme().colors.fg_muted),
        )
        .into_any_element()
}

/// A compact failed read. It is a real button when a retry is offered, so mouse, Enter and Space
/// all follow the same single action. The warning icon carries the short label; the tooltip keeps
/// the full reason available without expanding the row.
/// `selector` is an optional stable debug selector (for example an existing row id). The visible
/// tooltip and accessibility label always carry the readable label and reason.
pub fn failed(
    id: impl Into<gpui::ElementId>,
    label: impl Into<String>,
    reason: impl Into<String>,
    on_retry: Option<impl Fn(&mut gpui::Window, &mut App) + 'static>,
    selector: Option<&str>,
    cx: &App,
) -> AnyElement {
    let label = label.into();
    let reason = reason.into();
    let aria = format!("{label}: {reason}");
    let retry = on_retry.map(std::rc::Rc::new);
    let colors = &cx.theme().colors;
    let selector = selector
        .map(str::to_owned)
        .unwrap_or_else(|| format!("compact-failed-{label}"));
    let base = div()
        .id(id.into())
        .debug_selector(move || selector.clone())
        .role(if retry.is_some() {
            gpui::Role::Button
        } else {
            gpui::Role::Image
        })
        .aria_label(aria.clone())
        .tooltip(ui_tooltip(aria))
        .flex_none()
        .flex()
        .items_center()
        .gap_1()
        .child(
            Icon::new(IconName::TriangleAlert)
                .size(IconSize::Xs)
                .color(colors.warning),
        );
    match retry {
        Some(retry) => {
            let key_retry = retry.clone();
            base.tab_index(0)
                .border_1()
                .border_color(gpui::transparent_black())
                .rounded(cx.theme().radius(ely_core::theme::Radius::Sm))
                .focus_visible(|style| style.border_color(colors.focus))
                .cursor_pointer()
                .hover(|style| style.opacity(0.8))
                .on_key_down(move |event: &gpui::KeyDownEvent, window, cx| {
                    if !event.is_held
                        && !event.keystroke.modifiers.modified()
                        && matches!(event.keystroke.key.as_str(), "enter" | "space")
                    {
                        cx.stop_propagation();
                        key_retry(window, cx);
                    }
                })
                .on_click(move |_, window, cx| {
                    // The mark often lives inside a clickable row (for example a directory).
                    // Consume the press here so one retry never also toggles that ancestor.
                    cx.stop_propagation();
                    retry(window, cx);
                })
                .child(
                    Icon::new(IconName::RotateCw)
                        .size(IconSize::Xs)
                        .color(colors.fg_muted),
                )
                .into_any_element()
        }
        None => base.into_any_element(),
    }
}

/// An explanation that keeps its place in the layout and can be opened with a pointer or keyboard.
pub fn explanation(
    id: impl Into<gpui::ElementId>,
    selector: impl Into<String>,
    label: impl Into<String>,
    reason: impl Into<String>,
    focus_group: Option<&gpui::FocusHandle>,
) -> AnyElement {
    let selector = selector.into();
    let explanation_selector = format!("{selector}-explanation");
    let reason = reason.into();
    let tooltip = format!("{}: {reason}", label.into());
    div()
        .flex_none()
        .when_some(focus_group, |group, focus| group.track_focus(focus))
        .debug_selector(move || selector.clone())
        .child(Popover::with_opener(
            id,
            move |toggle| {
                IconButton::new("explanation", IconName::TriangleAlert)
                    .size(ControlSize::Sm)
                    .tooltip(tooltip)
                    .on_click(move |_, window, cx| toggle(window, cx))
            },
            move |close, _, cx| {
                div()
                    .debug_selector(move || explanation_selector.clone())
                    .flex()
                    .items_start()
                    .gap_2()
                    .child(
                        div()
                            .max_w(px(250.0))
                            .text_size(cx.theme().text_size(TextSize::Sm))
                            .child(reason),
                    )
                    .child(
                        IconButton::new("close-explanation", IconName::X)
                            .size(ControlSize::Sm)
                            .tooltip("Close explanation")
                            .on_click(move |_, window, cx| close(window, cx)),
                    )
            },
        ))
        .into_any_element()
}

/// Shows the provenance of content kept after a failed revalidation.
pub fn cached(selector: impl Into<String>, relative: Option<String>, cx: &App) -> AnyElement {
    let selector = selector.into();
    let label = relative.map_or_else(
        || "Cached".into(),
        |relative| format!("Cached · {relative}"),
    );
    div()
        .id(gpui::ElementId::Name(selector.clone().into()))
        .debug_selector(move || selector.clone())
        .tooltip(ui_tooltip("Refresh failed. Showing cached content."))
        .aria_label(label.clone())
        .flex_none()
        .text_size(cx.theme().text_size(TextSize::Xs))
        .text_color(cx.theme().colors.fg_subtle)
        .child(label)
        .into_any_element()
}

/// A visible retry with a scoped accessible name and optional error detail.
pub fn retry(
    selector: impl Into<String>,
    scope: &str,
    reason: impl Into<String>,
    disabled: bool,
    retry: impl Fn(&mut gpui::Window, &mut App) + 'static,
) -> AnyElement {
    let selector = selector.into();
    let label = format!("Retry {scope}");
    div()
        .id(gpui::ElementId::Name(selector.clone().into()))
        .debug_selector(move || selector.clone())
        .tooltip(ui_tooltip(format!("{label}: {}", reason.into())))
        .flex_none()
        .child(
            Button::new("retry", label)
                .size(ControlSize::Sm)
                .disabled(disabled)
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    retry(window, cx);
                }),
        )
        .into_any_element()
}

/// A true, successfully observed empty state belongs to the data, not to an error icon. Callers
/// that need a compact mark use a muted circle rather than a warning triangle.
pub fn empty(label: impl Into<String>, cx: &App) -> AnyElement {
    let label = label.into();
    let color = cx.theme().colors.fg_subtle;
    let selector = format!("compact-empty-{label}");
    div()
        .id(gpui::ElementId::Name(selector.clone().into()))
        .debug_selector(move || selector.clone())
        .aria_label(label.clone())
        .tooltip(ui_tooltip(label))
        .flex_none()
        .child(Icon::new(IconName::Circle).size(IconSize::Xs).color(color))
        .into_any_element()
}
