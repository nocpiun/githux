//! Shared work-item reading presentation: state chips, theme-adapted GitHub label chips,
//! keyboard-accessible metadata links, and aligned Markdown reading surfaces.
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
    px,
};

use crate::domain::{issue_detail::IssueLabel, reactions::Reactions};
use crate::ui::{badge::Badge, reaction_chips, reader::ReaderView};

pub(crate) use super::work_item_visuals::{
    issue_planning_status_chip, issue_state_chip, planning_status_chip, pull_request_state_chip,
    render_label_chip, render_state_chip, state_chip_palette,
};

/// Render a wrapping label row for Issue and PR headers.
pub(crate) fn render_label_row(
    prefix: &'static str,
    labels: &[IssueLabel],
    cx: &App,
) -> Option<gpui::Div> {
    (!labels.is_empty()).then(|| {
        div()
            .debug_selector(move || format!("{prefix}-labels"))
            .flex()
            .items_center()
            .flex_wrap()
            .gap_1p5()
            .children(labels.iter().enumerate().map(|(index, label)| {
                render_label_chip(
                    format!("{prefix}-label-{index}"),
                    &label.name,
                    label.color.as_deref(),
                    label.description.as_deref(),
                    cx,
                )
            }))
    })
}

/// Shared reading column width used by Issue detail and PR Conversation.
pub(crate) const DETAIL_COLUMN_MAX_WIDTH: f32 = 920.0;

/// Vertical padding inside bordered comment bodies for Issue and PR timelines.
pub(crate) const COMMENT_BODY_VERTICAL_PADDING: f32 = 16.0;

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

/// Render the description flush with the shared reading column. The reader uses
/// `MarkdownLayout::FlushFlow` so actual Markdown text and images start on the same edge as the
/// page header and empty-description message.
pub(crate) fn render_description(
    selector: &'static str,
    empty_selector: &'static str,
    reader: Option<Entity<ReaderView>>,
    empty_text: &'static str,
    reactions: &Reactions,
    cx: &App,
) -> AnyElement {
    let colors = &cx.theme().colors;
    let text_sm = cx.theme().text_size(TextSize::Sm);

    if let Some(reader) = reader {
        div()
            .debug_selector(move || selector.to_string())
            .w_full()
            .min_w_0()
            .child(reader)
            .children(reaction_chips::render(selector, reactions, cx))
            .into_any_element()
    } else {
        div()
            .debug_selector(move || empty_selector.to_string())
            .w_full()
            .py_2()
            .text_size(text_sm)
            .text_color(colors.fg_subtle)
            .child(div().italic().child(empty_text))
            .children(reaction_chips::render(selector, reactions, cx))
            .into_any_element()
    }
}

/// Render a timeline comment with borderless metadata sitting above a bordered Markdown body card.
#[allow(clippy::too_many_arguments)]
pub(crate) fn render_comment_card(
    row_id: &str,
    author_line: AnyElement,
    author_association: Option<&str>,
    reader: Option<Entity<ReaderView>>,
    empty_text: &'static str,
    reactions: &Reactions,
    cx: &App,
) -> AnyElement {
    let colors = &cx.theme().colors;
    let radius = cx.theme().radius(Radius::Md);
    let text_sm = cx.theme().text_size(TextSize::Sm);

    let header_selector = format!("{row_id}-header");
    let body_selector = format!("{row_id}-body");
    let mut header = div()
        .debug_selector(move || header_selector.clone())
        .w_full()
        .min_w_0()
        .min_h(px(28.0))
        .flex()
        .items_center()
        .flex_wrap()
        .justify_between()
        .gap_2()
        .child(author_line);

    if let Some(assoc) = author_association {
        header = header.child(Badge::new(format_author_association(assoc)).tone(Tone::Neutral));
    }

    let content = match reader {
        Some(reader) => reader.into_any_element(),
        None => div()
            .text_size(text_sm)
            .text_color(colors.fg_subtle)
            .italic()
            .child(empty_text)
            .into_any_element(),
    };
    let body = div()
        .debug_selector(move || body_selector.clone())
        .w_full()
        .min_w_0()
        .rounded(radius)
        .border_1()
        .border_color(colors.border)
        .px_4()
        .py(px(COMMENT_BODY_VERTICAL_PADDING))
        .child(content)
        .children(reaction_chips::render(row_id, reactions, cx));

    let row_id = row_id.to_owned();
    div()
        .id(SharedString::from(row_id.clone()))
        .debug_selector(move || row_id.clone())
        .w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .gap_1p5()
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
