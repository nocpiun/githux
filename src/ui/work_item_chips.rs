//! Shared work-item reading presentation: state chips, theme-adapted GitHub label chips,
//! keyboard-accessible metadata links, and aligned Markdown/comment cards.
//!
//! Used by both Issue detail and PR Conversation (and reusable by work-item lists) so status
//! semantics, label legibility and card geometry stay consistent across light and dark themes.

use std::rc::Rc;

use ely_core::{
    data_display::Tone,
    primitives::FocusRing,
    theme::{ActiveTheme, Radius, TextSize},
};
use gpui::{
    AnyElement, App, Entity, FontWeight, Hsla, InteractiveElement, IntoElement, KeyDownEvent,
    Modifiers, ParentElement, Role, SharedString, StatefulInteractiveElement, Styled, Window, div,
};

use crate::ui::{badge::Badge, reader::ReaderView};

pub(crate) use super::work_item_visuals::{
    issue_state_chip, pull_request_state_chip, render_label_chip, render_state_chip,
};

/// Shared reading column width used by Issue detail and PR Conversation.
pub(crate) const DETAIL_COLUMN_MAX_WIDTH: f32 = 920.0;

/// Callback invoked when a metadata link is activated by click or keyboard.
pub(crate) type LinkCallback = Rc<dyn Fn(&mut Window, &mut App)>;

/// Keyboard- and pointer-accessible inline link for repository and author destinations.
#[allow(clippy::too_many_arguments)]
pub(crate) fn render_text_link(
    id: impl Into<SharedString>,
    selector: impl Into<String>,
    label: impl Into<SharedString>,
    aria_label: impl Into<SharedString>,
    color: Hsla,
    hover_color: Hsla,
    weight: FontWeight,
    on_activate: LinkCallback,
    cx: &App,
) -> AnyElement {
    let id: SharedString = id.into();
    let selector: String = selector.into();
    let on_click = on_activate.clone();
    div()
        .id(id)
        .debug_selector(move || selector.clone())
        .role(Role::Link)
        .aria_label(aria_label.into())
        .tab_index(0)
        .cursor_pointer()
        .rounded(cx.theme().radius(Radius::Sm))
        .focus_ring(cx)
        .font_weight(weight)
        .text_color(color)
        .hover(move |style| style.underline().text_color(hover_color))
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            on_click(window, cx);
        })
        .on_key_down(move |event: &KeyDownEvent, window, cx| {
            if !event.is_held
                && event.keystroke.modifiers == Modifiers::none()
                && matches!(event.keystroke.key.as_str(), "enter" | "space")
            {
                cx.stop_propagation();
                on_activate(window, cx);
            }
        })
        .child(label.into())
        .into_any_element()
}

/// Render a bordered Markdown description card without double horizontal/vertical padding.
///
/// `ReaderView` in `MarkdownLayout::Flow` already applies `0.5rem` horizontal padding (`px_2`)
/// and `0.75rem` vertical padding (`py_3`). Wrapping it in `px_2()` produces `1.0rem` (`px_4`)
/// total horizontal inset, matching comment headers and empty-state cards exactly.
pub(crate) fn render_markdown_card(
    selector: &'static str,
    empty_selector: &'static str,
    reader: Option<Entity<ReaderView>>,
    empty_text: &'static str,
    cx: &App,
) -> AnyElement {
    let colors = &cx.theme().colors;
    let radius = cx.theme().radius(Radius::Md);
    let text_sm = cx.theme().text_size(TextSize::Sm);

    if let Some(reader) = reader {
        div()
            .debug_selector(move || selector.to_string())
            .w_full()
            .min_w_0()
            .px_2()
            .rounded(radius)
            .border_1()
            .border_color(colors.border)
            .child(reader)
            .into_any_element()
    } else {
        div()
            .debug_selector(move || empty_selector.to_string())
            .w_full()
            .px_4()
            .py_3()
            .rounded(radius)
            .border_1()
            .border_color(colors.border)
            .text_size(text_sm)
            .text_color(colors.fg_subtle)
            .italic()
            .child(empty_text)
            .into_any_element()
    }
}

/// Render a bordered comment card whose header (`px_4`) aligns with its Markdown body (`px_2` +
/// reader's internal `0.5rem` = `px_4`).
#[allow(clippy::too_many_arguments)]
pub(crate) fn render_comment_card(
    id: u64,
    selector_prefix: &'static str,
    author_line: AnyElement,
    author_association: Option<&str>,
    reader: Option<Entity<ReaderView>>,
    empty_text: &'static str,
    cx: &App,
) -> AnyElement {
    let colors = &cx.theme().colors;
    let radius = cx.theme().radius(Radius::Md);
    let text_sm = cx.theme().text_size(TextSize::Sm);

    let mut header = div()
        .debug_selector(move || format!("{selector_prefix}-{id}-header"))
        .px_4()
        .py_2()
        .border_b_1()
        .border_color(colors.border)
        .flex()
        .items_center()
        .justify_between()
        .gap_2()
        .child(author_line);

    if let Some(assoc) = author_association {
        header = header.child(Badge::new(format_author_association(assoc)).tone(Tone::Neutral));
    }

    let body: AnyElement = if let Some(reader) = reader {
        div()
            .debug_selector(move || format!("{selector_prefix}-{id}-body"))
            .w_full()
            .min_w_0()
            .px_2()
            .child(reader)
            .into_any_element()
    } else {
        div()
            .debug_selector(move || format!("{selector_prefix}-{id}-body"))
            .w_full()
            .px_4()
            .py_3()
            .text_size(text_sm)
            .text_color(colors.fg_subtle)
            .italic()
            .child(empty_text)
            .into_any_element()
    };

    div()
        .id((selector_prefix, id))
        .debug_selector(move || format!("{selector_prefix}-{id}"))
        .w_full()
        .min_w_0()
        .rounded(radius)
        .border_1()
        .border_color(colors.border)
        .flex()
        .flex_col()
        .child(header)
        .child(body)
        .into_any_element()
}

pub(crate) fn format_author_association(raw: &str) -> String {
    match raw.trim().to_ascii_uppercase().as_str() {
        "OWNER" => "Owner".into(),
        "MEMBER" => "Member".into(),
        "COLLABORATOR" => "Collaborator".into(),
        "CONTRIBUTOR" => "Contributor".into(),
        "FIRST_TIME_CONTRIBUTOR" => "First-time contributor".into(),
        "FIRST_TIMER" => "First-timer".into(),
        "MANNEQUIN" => "Mannequin".into(),
        other => other.to_string(),
    }
}
