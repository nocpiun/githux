use ely_core::theme::{ActiveTheme, TextSize};
use gpui::{
    AnyElement, App, FontWeight, InteractiveElement, IntoElement, ParentElement, Styled, div, px,
};

use crate::domain::issue_detail::{IssueState, TimelineEvent, TimelineReferenceState};
use crate::ui::work_item_chips::{
    LinkCallback, issue_state_chip, pull_request_state_chip, render_state_chip, render_text_link,
};

use super::TimelineNavigation;

pub(super) fn render(
    id: &str,
    event: &TimelineEvent,
    metadata: AnyElement,
    navigate: &impl Fn(TimelineNavigation) -> LinkCallback,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let colors = &theme.colors;
    let metadata_id = format!("{id}-metadata");
    let row_id = id.to_owned();
    let row = div()
        .debug_selector(move || row_id.clone())
        .w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .gap_1()
        .pb_2()
        .child(
            div()
                .debug_selector(move || metadata_id.clone())
                .min_h(px(super::EVENT_NODE_SIZE))
                .flex()
                .items_center()
                .child(metadata),
        );
    let Some(reference) = &event.cross_reference else {
        let unavailable_id = format!("{id}-unavailable");
        return row
            .child(
                div()
                    .debug_selector(move || unavailable_id.clone())
                    .text_color(colors.fg_muted)
                    .text_size(theme.text_size(TextSize::Xs))
                    .children(
                        event
                            .detail
                            .as_ref()
                            .map(|title| div().child(title.clone())),
                    )
                    .child(div().child("Referenced item unavailable")),
            )
            .into_any_element();
    };
    let target = &reference.target;
    let number = format!("#{}", target.number);
    let item = if target.pull_request {
        "pull request"
    } else {
        "issue"
    };
    let title_id = format!("{id}-title");
    let number_id = format!("{id}-number");
    let title = render_text_link(
        title_id.clone(),
        title_id,
        reference.title.clone(),
        format!(
            "Open {item} {}/{} {number}: {}",
            target.owner, target.repository, reference.title
        ),
        colors.fg,
        colors.fg,
        FontWeight::BOLD,
        navigate(TimelineNavigation::Reference(target.clone())),
        cx,
    );
    let state = match &reference.state {
        TimelineReferenceState::Issue(state, reason) => {
            let mut spec = issue_state_chip(state, reason.as_ref());
            if *state == IssueState::Closed {
                spec.label = "Closed".into();
            }
            Some(spec)
        }
        TimelineReferenceState::PullRequest(state, draft) => {
            Some(pull_request_state_chip(*state, *draft))
        }
        TimelineReferenceState::Unknown => None,
    };
    row.child(
        div()
            .flex()
            .items_start()
            .gap_3()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .items_start()
                    .text_size(theme.text_size(TextSize::Sm))
                    .child(title)
                    .child(
                        div()
                            .debug_selector(move || number_id.clone())
                            .text_color(colors.fg_muted)
                            .child(number),
                    ),
            )
            .children(state.map(|spec| render_state_chip(&spec, format!("{id}-state"), cx))),
    )
    .into_any_element()
}
