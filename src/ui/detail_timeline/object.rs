use ely_core::theme::ActiveTheme;
use gpui::{
    AnyElement, App, FontWeight, IntoElement, ParentElement, SharedString, Styled, div, prelude::*,
};

use crate::domain::issue_detail::{TimelineEvent, TimelineEventObject};
use crate::ui::work_item_chips::{LinkCallback, render_label_chip, render_text_link};

use super::TimelineNavigation;

fn emphasis(text: &str, cx: &App) -> gpui::Div {
    div()
        .min_w_0()
        .max_w_full()
        .text_color(cx.theme().colors.fg)
        .font_weight(FontWeight::SEMIBOLD)
        .child(text.to_owned())
}

fn target_link(
    id: &str,
    name: &str,
    tooltip: String,
    activate: LinkCallback,
    cx: &App,
) -> AnyElement {
    let fg = cx.theme().colors.fg;
    render_text_link(
        SharedString::from(id.to_owned()),
        id.to_owned(),
        name.to_owned(),
        tooltip,
        fg,
        fg,
        FontWeight::SEMIBOLD,
        activate,
        cx,
    )
}

fn profile_target(
    id: &str,
    login: &str,
    navigate: &impl Fn(TimelineNavigation) -> LinkCallback,
    cx: &App,
) -> AnyElement {
    target_link(
        id,
        login,
        format!("Open profile {login}"),
        navigate(TimelineNavigation::Author(login.to_owned())),
        cx,
    )
}

fn web_target(
    id: &str,
    name: &str,
    url: Option<&str>,
    navigate: &impl Fn(TimelineNavigation) -> LinkCallback,
    cx: &App,
) -> AnyElement {
    let Some(url) = url else {
        return emphasis(name, cx).into_any_element();
    };
    target_link(
        id,
        name,
        url.to_owned(),
        navigate(TimelineNavigation::External(url.to_owned())),
        cx,
    )
}

pub(super) fn render(
    id: &str,
    event: &TimelineEvent,
    navigate: &impl Fn(TimelineNavigation) -> LinkCallback,
    cx: &App,
) -> Option<AnyElement> {
    use TimelineEventObject as Object;

    let id = format!("{id}-object");
    Some(match event.object.as_deref() {
        Some(Object::Label(label)) => render_label_chip(
            id,
            &label.name,
            label.color.as_deref(),
            label.description.as_deref(),
            cx,
        ),
        Some(Object::User(user)) => profile_target(&id, &user.login, navigate, cx),
        Some(Object::Team { slug, url }) => web_target(&id, slug, url.as_deref(), navigate, cx),
        Some(Object::Milestone { title, url }) => {
            web_target(&id, title, url.as_deref(), navigate, cx)
        }
        Some(Object::Rename { from, to }) => div()
            .min_w_0()
            .flex()
            .flex_wrap()
            .gap_2()
            .when_some(from.as_deref(), |phrase, from| {
                phrase.child(div().child("from")).child(emphasis(from, cx))
            })
            .child(div().child("to"))
            .child(emphasis(to, cx))
            .into_any_element(),
        Some(Object::CommitReference { oid, url }) => div()
            .flex()
            .items_center()
            .gap_2()
            .children((event.kind != "referenced").then(|| div().child("via")))
            .child(web_target(
                &id,
                oid.get(..7).unwrap_or(oid),
                url.as_deref(),
                navigate,
                cx,
            ))
            .into_any_element(),
        None if matches!(event.kind.as_str(), "labeled" | "unlabeled") => {
            render_label_chip(id, event.detail.as_deref()?, None, None, cx)
        }
        // Earlier snapshots stored the assignee login directly in detail.
        None if matches!(event.kind.as_str(), "assigned" | "unassigned") => {
            profile_target(&id, event.detail.as_deref()?, navigate, cx)
        }
        None => emphasis(event.detail.as_deref()?, cx).into_any_element(),
    })
}
