use ely_core::theme::{ActiveTheme, TextSize};
use gpui::{
    App, Div, InteractiveElement, ParentElement, Role, SharedString, Stateful,
    StatefulInteractiveElement, Styled, div, prelude::*,
};

use crate::domain::reactions::{Reaction, Reactions};

fn presentation(kind: Reaction) -> (&'static str, &'static str, &'static str) {
    match kind {
        Reaction::ThumbsUp => ("thumbs-up", "👍", "Thumbs up"),
        Reaction::ThumbsDown => ("thumbs-down", "👎", "Thumbs down"),
        Reaction::Laugh => ("laugh", "😄", "Laugh"),
        Reaction::Hooray => ("hooray", "🎉", "Hooray"),
        Reaction::Confused => ("confused", "😕", "Confused"),
        Reaction::Heart => ("heart", "❤️", "Heart"),
        Reaction::Rocket => ("rocket", "🚀", "Rocket"),
        Reaction::Eyes => ("eyes", "👀", "Eyes"),
    }
}

pub(super) fn render(owner: &str, reactions: &Reactions, cx: &App) -> Option<Stateful<Div>> {
    let mut visible = reactions.iter().filter(|(_, count)| **count > 0).peekable();
    visible.peek()?;
    let theme = cx.theme();
    let id = format!("{owner}-reactions");
    Some(
        div()
            .id(SharedString::from(id.clone()))
            .debug_selector(move || id.clone())
            .role(Role::List)
            .aria_label("Reactions")
            .mt_2()
            .flex()
            .flex_wrap()
            .gap_1()
            .children(visible.map(|(&kind, count)| {
                let (name, glyph, label) = presentation(kind);
                let id = format!("{owner}-reaction-{name}");
                div()
                    .id(SharedString::from(id.clone()))
                    .debug_selector(move || id.clone())
                    .role(Role::ListItem)
                    .aria_label(format!("{label}: {count}"))
                    .flex()
                    .items_center()
                    .gap_1()
                    .rounded_full()
                    .border_1()
                    .border_color(theme.colors.border)
                    .px_2()
                    .text_size(theme.text_size(TextSize::Xs))
                    .text_color(theme.colors.fg_muted)
                    .child(
                        div()
                            .when(cfg!(target_os = "windows"), |emoji| {
                                emoji.font_family("Segoe UI Emoji")
                            })
                            .child(glyph),
                    )
                    .child(count.to_string())
            })),
    )
}
