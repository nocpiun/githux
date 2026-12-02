//! The shared activity reading surface for Issue and PR detail.

mod commit;
mod object;
mod rail;
mod reference;

use std::time::SystemTime;

use chrono::{DateTime, TimeDelta};
use ely_core::{
    primitives::{Icon, IconName},
    theme::{ActiveTheme, AvatarSize, IconSize, TextSize},
};
use gpui::{
    AnyElement, App, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement, Rems,
    SharedString, StatefulInteractiveElement, Styled, div, font, prelude::*, px, rems,
};

use crate::app::{avatar::AvatarKey, pages::PageAvatars};
use crate::domain::issue_detail::{
    IssueAuthor, IssueStateReason, TimelineEntry, TimelineEvent, TimelineEventIdentity,
    TimelineEventObject, TimelineKey, TimelineReferenceTarget,
};

use super::{
    avatar::{AvatarShape, AvatarSlot, rounded_square_radius},
    reader::ReaderView,
    relative_time,
    tooltip::ui_tooltip,
    work_item_chips::{LinkCallback, render_comment_card, render_text_link},
    work_item_visuals::{ChipPalette, StateVisual, state_chip_palette},
};

pub(super) enum TimelineNavigation {
    Author(String),
    Reference(TimelineReferenceTarget),
    External(String),
}

const NODE_LANE_WIDTH: f32 = 32.;
const EVENT_NODE_SIZE: f32 = 24.;
const COMMENT_NODE_SIZE: f32 = 32.;
const RAIL_WIDTH: f32 = 2.;
const TIMELINE_TOP_LEAD: f32 = 16.;
const COMMENT_OUTER_PADDING: f32 = 16.;
pub(crate) const EVENT_RAIL_GAP: f32 = 2.;

pub(super) fn separator(cx: &App) -> gpui::Div {
    div()
        .debug_selector(|| "detail-timeline-separator".into())
        .w_full()
        .h(px(1.))
        .flex_none()
        .bg(cx.theme().colors.border)
}

fn identity_suffix(identity: &TimelineEventIdentity) -> String {
    match identity {
        TimelineEventIdentity::Upstream(id) => id.clone(),
        TimelineEventIdentity::Position { page, index } => format!("page-{page}-{index}"),
    }
}

fn event_presentation(event: &TimelineEvent) -> (IconName, String) {
    let (icon, action) = match event.kind.as_str() {
        "labeled" => (IconName::Tag, "added label"),
        "unlabeled" => (IconName::Tag, "removed label"),
        "assigned" => (IconName::UserPlus, "assigned"),
        "unassigned" => (IconName::User, "unassigned"),
        "closed" => match event.state_reason.as_ref() {
            Some(IssueStateReason::Completed) => {
                (IconName::CircleCheck, "closed this as completed")
            }
            Some(IssueStateReason::NotPlanned) => (IconName::Ban, "closed this as not planned"),
            Some(IssueStateReason::Duplicate) => (IconName::Ban, "closed this as a duplicate"),
            _ => (IconName::CircleX, "closed this"),
        },
        "reopened" => (IconName::CircleDot, "reopened this"),
        "merged" => (IconName::GitMerge, "merged this pull request"),
        "review_requested" => (IconName::User, "requested a review from"),
        "review_request_removed" => (IconName::User, "removed the review request for"),
        "reviewed" if approved_review(event) => (IconName::Check, "approved these changes"),
        "reviewed" => match event.review_state.as_deref() {
            Some("changes_requested") => (IconName::MessageSquare, "requested changes"),
            Some("pending") => (IconName::MessageSquare, "has a pending review"),
            Some("dismissed") => (
                IconName::MessageSquare,
                "submitted a review that was dismissed",
            ),
            _ => (IconName::MessageSquare, "reviewed these changes"),
        },
        "review_dismissed" => (IconName::MessageSquare, "dismissed a review"),
        "committed" => return (IconName::GitCommitHorizontal, String::new()),
        "referenced" if event.object.is_some() => (IconName::Link, "referenced this in"),
        "referenced" => (IconName::Link, "referenced this"),
        "milestoned" => (IconName::Flag, "added this to milestone"),
        "demilestoned" => (IconName::Flag, "removed this from milestone"),
        "renamed" if event.object.is_some() => (IconName::MessageSquare, "renamed this"),
        "renamed" => (IconName::MessageSquare, "renamed this to"),
        _ => return (IconName::CircleDot, event.kind.replace(['_', '-'], " ")),
    };
    (icon, action.to_owned())
}

fn approved_review(event: &TimelineEvent) -> bool {
    event
        .review_state
        .as_deref()
        .is_some_and(|state| state.eq_ignore_ascii_case("approved"))
}

fn entry_state(entry: &TimelineEntry) -> StateVisual {
    let TimelineEntry::Event(event) = entry else {
        return StateVisual::Unknown;
    };
    match event.kind.as_str() {
        "merged" => StateVisual::Merged,
        "reopened" => StateVisual::Open,
        "closed" => StateVisual::Closed,
        "reviewed" if approved_review(event) => StateVisual::Open,
        _ => StateVisual::Unknown,
    }
}

fn word_space(text_size: Rems, cx: &App) -> Rems {
    let text = cx.text_system();
    let face = text.resolve_font(&font(cx.theme().font_family.clone()));
    text.advance(face, text_size.to_pixels(px(16.)), ' ')
        .map_or(rems(text_size.0 * 0.25), |advance| {
            rems(advance.width / px(16.))
        })
}

// GitHub records the merge before its implicit close. PR #172's separate
// events are one second apart, so allow that lag for an otherwise matching pair.
fn is_implicit_merge_close(entry: &TimelineEntry, previous: &TimelineEntry) -> bool {
    let (TimelineEntry::Event(close), TimelineEntry::Event(merge)) = (entry, previous) else {
        return false;
    };
    if close.kind != "closed"
        || merge.kind != "merged"
        || close.state_reason.is_some()
        || close.object.is_some()
    {
        return false;
    }
    let (Some(close_actor), Some(merge_actor)) = (&close.actor, &merge.actor) else {
        return false;
    };
    let same_actor = match (close_actor.id, merge_actor.id) {
        (Some(close_id), Some(merge_id)) => close_id == merge_id,
        (None, None) => close_actor.login.eq_ignore_ascii_case(&merge_actor.login),
        _ => false,
    };
    same_actor
        && close
            .occurred_at
            .as_deref()
            .zip(merge.occurred_at.as_deref())
            .is_some_and(|(close_at, merge_at)| {
                let (Ok(close_at), Ok(merge_at)) = (
                    DateTime::parse_from_rfc3339(close_at),
                    DateTime::parse_from_rfc3339(merge_at),
                ) else {
                    return false;
                };
                (TimeDelta::zero()..=TimeDelta::seconds(1)).contains(&(close_at - merge_at))
            })
}

fn icon_node(selector: String, icon: IconName, palette: ChipPalette) -> AnyElement {
    let glyph_size = if icon == IconName::GitCommitHorizontal {
        IconSize::Md
    } else {
        IconSize::Xs
    };
    div()
        .debug_selector(move || selector.clone())
        .size(px(EVENT_NODE_SIZE))
        .rounded_full()
        .bg(palette.fill)
        .flex()
        .justify_center()
        .items_center()
        .child(Icon::new(icon).size(glyph_size).color(palette.ink))
        .into_any_element()
}

fn entry_is_icon_circle(entry: &TimelineEntry) -> bool {
    !matches!(entry, TimelineEntry::Comment(comment) if comment.author.is_some())
}

fn entry_is_comment_card(entry: &TimelineEntry) -> bool {
    matches!(entry, TimelineEntry::Comment(_)) || entry.body().is_some()
}

fn author_link(
    id: &str,
    author: Option<&IssueAuthor>,
    fallback: &str,
    emphasized: bool,
    navigate: &impl Fn(TimelineNavigation) -> LinkCallback,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let colors = &theme.colors;
    let weight = if emphasized {
        FontWeight::SEMIBOLD
    } else {
        FontWeight::MEDIUM
    };
    let name_size = theme.text_size(if emphasized {
        TextSize::Sm
    } else {
        TextSize::Xs
    });
    let Some(author) = author else {
        return div()
            .text_size(name_size)
            .font_weight(weight)
            .text_color(colors.fg)
            .child(fallback.to_owned())
            .into_any_element();
    };
    let selector = format!("{id}-login");
    div()
        .text_size(name_size)
        .child(render_text_link(
            SharedString::from(selector.clone()),
            selector,
            author.login.clone(),
            format!("Open profile {}", author.login),
            colors.fg,
            colors.fg,
            weight,
            navigate(TimelineNavigation::Author(author.login.clone())),
            cx,
        ))
        .into_any_element()
}

pub(super) fn render_timeline(
    prefix: &str,
    entries: &[TimelineEntry],
    now: SystemTime,
    avatars: &PageAvatars,
    reader: impl Fn(TimelineKey) -> Option<Entity<ReaderView>>,
    navigate: impl Fn(TimelineNavigation) -> LinkCallback,
    cx: &mut App,
) -> gpui::Div {
    let colors = cx.theme().colors.clone();
    let text_size = cx.theme().text_size(TextSize::Xs);
    let border = colors.border;
    let word_space = word_space(text_size, cx);
    // Work over the assembled pages so the same rule applies to continuations
    // and to cached timelines. Rail geometry uses the resulting visible rows.
    let entries = entries
        .iter()
        .enumerate()
        .filter_map(|(index, entry)| {
            let implicit_close =
                prefix == "pr" && index > 0 && is_implicit_merge_close(entry, &entries[index - 1]);
            (!implicit_close).then_some(entry)
        })
        .collect::<Vec<_>>();
    let rows = entries
        .iter()
        .copied()
        .enumerate()
        .map(|(index, entry)| {
            let is_comment_card = entry_is_comment_card(entry);
            let is_icon_circle = entry_is_icon_circle(entry);
            let visual = entry_state(entry);
            let palette = state_chip_palette(visual, &colors);
            let tint = (visual != StateVisual::Unknown).then_some(palette.fill);
            let cross_reference = match entry {
                TimelineEntry::Event(event) if event.kind == "cross-referenced" => Some(event),
                _ => None,
            };
            let (id, author, fallback, action, timestamp, association, node) = match entry {
                TimelineEntry::Comment(comment) => {
                    let id = format!("{prefix}-comment-{}", comment.id);
                    let node = if let Some(author) = &comment.author {
                        let key = author
                            .id
                            .zip(author.avatar_url.as_ref())
                            .map(|(id, url)| AvatarKey::new("github.com", id, url.clone()));
                        let avatar_id = format!("{id}-avatar");
                        let shape = if author.is_bot() {
                            AvatarShape::RoundedSquare
                        } else {
                            AvatarShape::Circle
                        };
                        let face = avatars.element_with_shape(
                            &avatar_id,
                            &avatar_id,
                            &author.login,
                            key,
                            AvatarSlot::Size(AvatarSize::Md),
                            shape,
                            cx,
                        );
                        let wrap = div()
                            .size(cx.theme().avatar_size(AvatarSize::Md))
                            .bg(colors.surface)
                            .child(face);
                        match shape {
                            AvatarShape::Circle => wrap.rounded_full().into_any_element(),
                            AvatarShape::RoundedSquare => wrap
                                .rounded(rounded_square_radius(
                                    AvatarSlot::Size(AvatarSize::Md),
                                    cx,
                                ))
                                .into_any_element(),
                        }
                    } else {
                        icon_node(format!("{id}-circle"), IconName::MessageSquare, palette)
                    };
                    (
                        id,
                        comment.author.as_ref(),
                        "Unknown author",
                        "commented".to_owned(),
                        Some(comment.created_at.as_str()),
                        comment.author_association.as_deref(),
                        node,
                    )
                }
                TimelineEntry::Event(event) => {
                    let id = format!(
                        "{prefix}-event-{}-{}",
                        event.kind,
                        identity_suffix(&event.identity)
                    );
                    let (icon, mut action) = if cross_reference.is_some() {
                        let action = if prefix == "pr" {
                            "mentioned this pull request"
                        } else {
                            "mentioned this issue"
                        };
                        (IconName::ExternalLink, action.to_owned())
                    } else {
                        event_presentation(event)
                    };
                    if event.kind != "referenced"
                        && matches!(
                            event.object.as_deref(),
                            Some(TimelineEventObject::CommitReference { .. })
                        )
                    {
                        action.push_str(" via");
                    }
                    let node = icon_node(format!("{id}-circle"), icon, palette);
                    (
                        id,
                        event.actor.as_ref(),
                        event.actor_name.as_deref().unwrap_or("Unknown actor"),
                        action,
                        event.occurred_at.as_deref(),
                        None,
                        node,
                    )
                }
            };
            let timestamp = timestamp
                .filter(|time| !time.trim().is_empty())
                .map(|time| {
                    let time_id = format!("{id}-time");
                    div()
                        .id(SharedString::from(time_id.clone()))
                        .debug_selector(move || time_id.clone())
                        .text_color(colors.fg_subtle)
                        .tooltip(ui_tooltip(time.to_owned()))
                        .child(relative_time::relative(Some(time), now))
                        .into_any_element()
                });
            let reference_avatar = cross_reference.and(author).map(|author| {
                let avatar_id = format!("{id}-reference-avatar");
                let key = author
                    .id
                    .zip(author.avatar_url.as_ref())
                    .map(|(id, url)| AvatarKey::new("github.com", id, url.clone()));
                avatars.element(
                    &avatar_id,
                    &avatar_id,
                    &author.login,
                    key,
                    AvatarSlot::Size(AvatarSize::Xs),
                    cx,
                )
            });
            let event_object = match entry {
                TimelineEntry::Event(event)
                    if cross_reference.is_none() && event.kind != "committed" =>
                {
                    object::render(&id, event, &navigate, cx)
                }
                _ => None,
            };
            let metadata = if let TimelineEntry::Event(event) = entry
                && event.kind == "committed"
            {
                commit::render(&id, event, timestamp, avatars, cx)
            } else {
                let actor = author_link(&id, author, fallback, is_comment_card, &navigate, cx);
                let action_id = format!("{id}-action");
                let action = div()
                    .debug_selector(move || action_id.clone())
                    .max_w_full()
                    .min_w_0()
                    .child(action);
                let line = div()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .flex_wrap()
                    .gap_2()
                    .text_size(text_size)
                    .text_color(colors.fg_muted)
                    .children(reference_avatar);
                let line = if is_comment_card {
                    line.child(actor).child(action).children(event_object)
                } else {
                    line.child(
                        div()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .flex_wrap()
                            .gap_2()
                            .gap_x(word_space)
                            .child(actor)
                            .child(action)
                            .children(event_object),
                    )
                };
                line.children(timestamp)
            };
            let slot_id = format!("{id}-node");
            let line_id = format!("{id}-rail");
            let line_top_id = format!("{id}-rail-top");
            let line_bottom_id = format!("{id}-rail-bottom");
            let is_first = index == 0;
            let is_last = index + 1 == entries.len();
            let node_height = if is_comment_card {
                COMMENT_NODE_SIZE
            } else {
                EVENT_NODE_SIZE
            };
            let top_lead = if is_first { TIMELINE_TOP_LEAD } else { 0. }
                + if is_comment_card {
                    COMMENT_OUTER_PADDING
                } else {
                    0.
                };
            let node_center_y = top_lead + node_height / 2.;
            // Compact circles start at their row edge. The previous row owns the rail
            // above them. Cards and the first row have their own segment above the circle.
            let next_compact_circle = entries
                .get(index + 1)
                .copied()
                .filter(|next| entry_is_icon_circle(next) && !entry_is_comment_card(next));
            let next_gap = if next_compact_circle.is_some() {
                EVENT_RAIL_GAP
            } else {
                0.
            };
            let next_tint = next_compact_circle
                .map(entry_state)
                .filter(|visual| *visual != StateVisual::Unknown)
                .map(|visual| state_chip_palette(visual, &colors).fill);
            let mut rails = Vec::new();
            if is_icon_circle {
                let circle_top = top_lead + (node_height - EVENT_NODE_SIZE) / 2.;
                let circle_bottom = circle_top + EVENT_NODE_SIZE;
                if circle_top > EVENT_RAIL_GAP {
                    rails.push(
                        rail::segment(line_top_id, border, None, tint)
                            .top_0()
                            .h(px(circle_top - EVENT_RAIL_GAP))
                            .into_any_element(),
                    );
                }
                if !is_last {
                    rails.push(
                        rail::segment(line_bottom_id, border, tint, next_tint)
                            .top(px(circle_bottom + EVENT_RAIL_GAP))
                            .bottom(px(next_gap))
                            .into_any_element(),
                    );
                }
            } else {
                rails.push(
                    rail::segment(line_id, border, None, next_tint)
                        .top_0()
                        .when(is_last, |rail| rail.h(px(node_center_y)))
                        .when(!is_last, |rail| rail.bottom(px(next_gap)))
                        .into_any_element(),
                );
            }
            let content = if let Some(event) = cross_reference {
                reference::render(&id, event, metadata, &navigate, cx)
            } else if is_comment_card {
                render_comment_card(
                    &id,
                    metadata.into_any_element(),
                    association,
                    reader(entry.key()),
                    "Empty comment.",
                    match entry {
                        TimelineEntry::Comment(comment) => &comment.reactions,
                        TimelineEntry::Event(event) => &event.reactions,
                    },
                    cx,
                )
            } else {
                div()
                    .debug_selector(move || id.clone())
                    .min_h(px(EVENT_NODE_SIZE))
                    .flex()
                    .items_center()
                    .child(metadata)
                    .into_any_element()
            };
            div()
                .relative()
                .w_full()
                .min_w_0()
                .flex()
                .items_start()
                .gap_3()
                .pt(px(top_lead))
                .when(is_comment_card, |row| row.pb(px(COMMENT_OUTER_PADDING)))
                .when(!is_last && !is_comment_card, |row| row.pb_2())
                .children(rails)
                .child(
                    div()
                        .debug_selector(move || slot_id.clone())
                        .w(px(NODE_LANE_WIDTH))
                        .h(px(node_height))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(node),
                )
                .child(div().flex_1().min_w_0().child(content))
        })
        .collect::<Vec<_>>();
    div().w_full().min_w_0().flex().flex_col().children(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(kind: &str, occurred_at: &str) -> TimelineEvent {
        TimelineEvent {
            identity: TimelineEventIdentity::Upstream(kind.into()),
            kind: kind.into(),
            actor: Some(IssueAuthor {
                id: Some(42),
                login: "alex".into(),
                avatar_url: None,
                is_bot: None,
            }),
            actor_name: None,
            occurred_at: Some(occurred_at.into()),
            detail: None,
            object: None,
            review_state: None,
            state_reason: None,
            body: None,
            reactions: Default::default(),
            commit: None,
            cross_reference: None,
        }
    }

    #[test]
    fn timeline_merge_close_accepts_only_the_observed_forward_lag() {
        let merge = TimelineEntry::Event(event("merged", "2026-12-01T23:59:59Z"));
        for (timestamp, expected) in [
            ("2026-12-01T23:59:58Z", false),
            ("2026-12-01T23:59:59Z", true),
            ("2026-12-02T00:00:00Z", true),
            ("2026-12-02T00:00:01Z", false),
            ("unknown", false),
        ] {
            let close = TimelineEntry::Event(event("closed", timestamp));
            assert_eq!(
                is_implicit_merge_close(&close, &merge),
                expected,
                "{timestamp}"
            );
        }
    }

    #[test]
    fn timeline_merge_close_keeps_independent_activity() {
        let timestamp = "2026-12-01T23:23:56Z";
        let merge = TimelineEntry::Event(event("merged", timestamp));
        let reopen = TimelineEntry::Event(event("reopened", timestamp));
        let close = event("closed", timestamp);
        assert!(!is_implicit_merge_close(
            &TimelineEntry::Event(close.clone()),
            &reopen
        ));

        let mut different_actor = close.clone();
        different_actor.actor.as_mut().unwrap().id = Some(43);
        let mut reason = close.clone();
        reason.state_reason = Some(IssueStateReason::Completed);
        let mut referenced = close;
        referenced.object = Some(Box::new(TimelineEventObject::CommitReference {
            oid: "72e861d50eee5b205bd2a4a10da2dc621e3422e4".into(),
            url: None,
        }));
        for close in [different_actor, reason, referenced] {
            assert!(!is_implicit_merge_close(
                &TimelineEntry::Event(close),
                &merge
            ));
        }
    }
}
