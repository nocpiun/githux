//! Content targets and activity cards; all navigation stays typed.
use super::{Column, HomeAction, HomeView, ProfileIdentity, RepositoryIdentity};
use crate::domain::home::*;
use crate::ui::relative_time::relative;
use crate::ui::surface;
use crate::ui::work_item_row::{text_target, text_tooltip};
use ely_core::{
    data_display::Avatar,
    primitives::{FocusRing, Icon, IconName},
    theme::{ActiveTheme, AvatarSize, IconSize, Radius, TextSize},
};
use gpui::{AnyElement, App, Context, FontWeight, IntoElement, div, prelude::*};
use std::rc::Rc;
use std::time::SystemTime;

pub(super) const HOME_ROW_HEIGHT: f32 = crate::ui::work_item_row::WORK_ITEM_ROW_HEIGHT;

fn link(name: String, label: String, action: HomeAction, cx: &mut Context<HomeView>) -> AnyElement {
    let weak = cx.entity().downgrade();
    let debug = name.clone();
    let hover_id = name.clone();
    let tooltip_selector = format!("{name}-tooltip");
    let target = div()
        .id(name)
        .debug_selector(move || debug.clone())
        .role(gpui::Role::Link)
        .aria_label(label.clone())
        .tooltip(text_tooltip(label.clone(), tooltip_selector))
        .tab_index(0)
        .min_w_0()
        .overflow_hidden()
        .cursor_pointer()
        .focus_ring(cx)
        .hover(|style| style.underline())
        .on_mouse_down(gpui::MouseButton::Left, |_, window, _| {
            window.prevent_default()
        })
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            let action = action.clone();
            let _ = weak.update(cx, |view, cx| view.emit(action, window, cx));
        })
        .truncate()
        .child(label);
    text_target(target, hover_id).into_any_element()
}

fn read_more_link(name: String, action: HomeAction, cx: &mut Context<HomeView>) -> AnyElement {
    let weak = cx.entity().downgrade();
    let debug = name.clone();
    let hover_id = name.clone();
    let colors = cx.theme().colors.clone();
    let target = div()
        .id(name)
        .debug_selector(move || debug.clone())
        .role(gpui::Role::Link)
        .aria_label("Open pull request in Githux")
        .tab_index(0)
        .flex_none()
        .self_start()
        .cursor_pointer()
        .focus_ring(cx)
        .text_color(colors.accent)
        .hover(|style| style.underline())
        .on_mouse_down(gpui::MouseButton::Left, |_, window, _| {
            window.prevent_default()
        })
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            let action = action.clone();
            let _ = weak.update(cx, |view, cx| view.emit(action, window, cx));
        })
        .child("Read more");
    text_target(target, hover_id).into_any_element()
}

fn repository_links(
    repo: RepositoryIdentity,
    prefix: &str,
    cx: &mut Context<HomeView>,
) -> AnyElement {
    let mut row = div().flex().items_center().min_w_0().overflow_hidden();
    if !repo.owner.trim().is_empty() {
        row = row
            .child(link(
                format!("{prefix}-owner"),
                repo.owner.clone(),
                HomeAction::Profile(ProfileIdentity {
                    id: None,
                    login: repo.owner.clone(),
                }),
                cx,
            ))
            .child(div().flex_none().child("/"));
    }
    if !repo.name.trim().is_empty() {
        row = row.child(link(
            format!("{prefix}-repository"),
            repo.name.clone(),
            HomeAction::Repository(repo),
            cx,
        ));
    } else {
        row = row.child("Repository unavailable");
    }
    row.into_any_element()
}

fn timestamp(value: Option<&str>, name: String, now: SystemTime, cx: &App) -> AnyElement {
    let label = relative(value, now);
    let full = value
        .filter(|value| !value.trim().is_empty())
        .unwrap_or("Time not supplied")
        .to_string();
    let tooltip_selector = format!("{name}-tooltip");
    let debug = name.clone();
    div()
        .id(name)
        .debug_selector(move || debug.clone())
        .min_w_0()
        .max_w_full()
        .self_start()
        .truncate()
        .text_size(cx.theme().text_size(TextSize::Xs))
        .text_color(cx.theme().colors.fg_subtle)
        .tooltip(text_tooltip(full, tooltip_selector))
        .child(label)
        .into_any_element()
}

/// A Feed pull-request title. When the activity addresses a usable Githux destination the title
/// opens that destination by pointer or keyboard, whether or not its body preview was truncated —
/// "Read more" is an extra affordance, never the only way in. A card whose target cannot be
/// addressed keeps plain text with no Link role, pointer cursor or Tab stop, so it never promises
/// an action that does nothing (LESSONS L017).
fn feed_pull_request_title(
    index: usize,
    label: String,
    navigation: Option<HomeAction>,
    cx: &mut Context<HomeView>,
) -> AnyElement {
    let name = format!("{}-title-{index}", super::column_name(Column::Feed));
    let hover_id = name.clone();
    let tooltip_selector = format!("{name}-tooltip");
    let Some(navigation) = navigation else {
        let plain = div()
            .id(name.clone())
            .debug_selector(move || name.clone())
            .min_w_0()
            .font_weight(FontWeight::MEDIUM)
            .truncate()
            .tooltip(text_tooltip(label.clone(), tooltip_selector))
            .child(label);
        return div()
            .flex()
            .flex_1()
            .min_w_0()
            .child(plain)
            .into_any_element();
    };
    let weak = cx.entity().downgrade();
    let target = div()
        .id(name.clone())
        .debug_selector(move || name.clone())
        .role(gpui::Role::Link)
        .aria_label(label.clone())
        .tab_index(0)
        .min_w_0()
        .cursor_pointer()
        .focus_ring(cx)
        .font_weight(FontWeight::MEDIUM)
        .hover(|style| style.underline())
        .on_mouse_down(gpui::MouseButton::Left, |_, window, _| {
            window.prevent_default()
        })
        .on_click(move |event, window, cx| {
            cx.stop_propagation();
            let pointer = !matches!(event, gpui::ClickEvent::Keyboard(_));
            let navigation = navigation.clone();
            let _ = weak.update(cx, |view, cx| {
                if pointer {
                    view.select(Column::Feed, index, window, cx);
                }
                // The title and the "Read more" affordance both address the same pull request
                // through the same typed action.
                view.emit(navigation.clone(), window, cx);
            });
        })
        .tooltip(text_tooltip(label.clone(), tooltip_selector))
        .truncate()
        .child(label);
    div()
        .flex()
        .flex_1()
        .min_w_0()
        .child(text_target(target, hover_id))
        .into_any_element()
}

/// The pull-request icon of a Feed card. It addresses the same destination as the title beside it:
/// a click (or keyboard activation on the title) must never produce two different results.
fn feed_pull_request_icon(
    index: usize,
    kind: FeedActivityKind,
    colors: &ely_core::theme::Palette,
    navigation: Option<HomeAction>,
    cx: &mut Context<HomeView>,
) -> AnyElement {
    let mut slot = div()
        .id(("feed-pr-icon", index))
        .debug_selector(move || format!("feed-pr-icon-{index}"))
        .flex_none()
        .flex()
        .items_center()
        .child(
            Icon::new(IconName::GitPullRequest)
                .size(IconSize::Sm)
                .color(feed_pr_icon_color(kind, colors)),
        );
    if let Some(navigation) = navigation {
        let weak = cx.entity().downgrade();
        slot = slot
            .cursor_pointer()
            .on_mouse_down(gpui::MouseButton::Left, |_, window, _| {
                window.prevent_default()
            })
            .on_click(move |_, window, cx| {
                cx.stop_propagation();
                let navigation = navigation.clone();
                let _ = weak.update(cx, |view, cx| {
                    view.select(Column::Feed, index, window, cx);
                    view.emit(navigation.clone(), window, cx);
                });
            });
    }
    slot.into_any_element()
}

pub(super) fn home_row(
    item: &HomeItem,
    index: usize,
    selected: bool,
    now: SystemTime,
    cx: &mut Context<HomeView>,
) -> AnyElement {
    use crate::ui::work_item_row::{self, Glyph, RepositoryLink, Row, RowAction, Selectors};
    let kind = match item.kind {
        HomeItemKind::Issue => Glyph::Issue,
        HomeItemKind::PullRequest => Glyph::PullRequest,
    };
    let selectors = Selectors {
        row: format!("home-item-row-{index}"),
        title_line: Some(format!("home-title-line-{index}")),
        icon: Some(format!("home-icon-{index}")),
        title: format!("home-title-{index}"),
        metadata: Some(format!("home-metadata-{index}")),
        number: Some(format!("home-{index}-number")),
        repository: Some(format!("home-{index}-repository")),
        owner: Some(format!("home-{index}-owner")),
        updated: Some(format!("home-time-{index}")),
    };
    let weak = cx.entity().downgrade();
    let owner = item.repository.owner.clone();
    let name = item.repository.name.clone();
    let profile_action = |login: String| -> RowAction {
        let weak = weak.clone();
        Rc::new(move |window, cx| {
            let _ = weak.update(cx, |view, cx| {
                view.emit(
                    HomeAction::Profile(ProfileIdentity {
                        id: None,
                        login: login.clone(),
                    }),
                    window,
                    cx,
                )
            });
        })
    };
    let owner_action = profile_action(owner.clone());
    let on_author = item
        .metadata
        .author_login()
        .map(|login| profile_action(login.to_string()));
    let name_action: RowAction = {
        let weak = weak.clone();
        let repository = RepositoryIdentity {
            id: None,
            owner: owner.clone(),
            name: name.clone(),
        };
        Rc::new(move |window, cx| {
            let repository = repository.clone();
            let _ = weak.update(cx, |view, cx| {
                view.emit(HomeAction::Repository(repository), window, cx)
            });
        })
    };
    let title_label = nonempty(&item.title, &format!("{} #{}", kind.label(), item.number));
    let title_action: work_item_row::TitleAction = {
        let weak = weak.clone();
        let id = item.id;
        Rc::new(move |pointer, window, cx| {
            let _ = weak.update(cx, |view, cx| {
                let Some(HomeAction::ActivateWorkItem(target)) = view.work_item_action(index)
                else {
                    return;
                };
                if target.id != id {
                    return;
                }
                if pointer {
                    view.select(Column::Home, index, window, cx);
                }
                view.emit(HomeAction::ActivateWorkItem(target), window, cx);
            });
        })
    };
    let status = kind.status(&item.state, item.draft, None);
    let repository = RepositoryLink::Split {
        owner: item.repository.owner.clone(),
        owner_action,
        name: item.repository.name.clone(),
        name_action,
    };
    let (updated_label, updated_tooltip) = work_item_row::time(&item.updated_at, None, now);
    work_item_row::render(
        Row {
            selectors,
            metadata: &item.metadata,
            on_author,
            status: status.clone(),
            number: item.number,
            title: title_label,
            title_tooltip: nonempty(&item.title, &format!("{} #{}", kind.label(), item.number)),
            repository,
            updated_label,
            updated_tooltip,
            aria: format!(
                "{} {} #{}, {}",
                kind.label(),
                item.title.trim(),
                item.number,
                status.label,
            ),
            selected,
            show_selected_bar: true,
            on_row_click: None,
            on_title_click: Some(title_action),
        },
        cx,
    )
}

/// Color of the PR title icon inside a Feed card: merged contributions use the
/// theme's purple chart token, while other activity kinds keep the neutral accent.
pub(super) fn feed_pr_icon_color(
    kind: FeedActivityKind,
    colors: &ely_core::theme::Palette,
) -> gpui::Hsla {
    if kind == FeedActivityKind::PullRequestMerged {
        colors.chart[4]
    } else {
        colors.accent
    }
}

pub(super) fn feed_repository(event: &FeedEvent) -> RepositoryIdentity {
    let (owner, name) = event
        .repository
        .name
        .split_once('/')
        .unwrap_or(("", &event.repository.name));
    RepositoryIdentity {
        id: Some(event.repository.id),
        owner: owner.to_string(),
        name: name.to_string(),
    }
}

pub(super) fn feed_pull_request_action(
    event: &FeedEvent,
    number: Option<u64>,
) -> Option<HomeAction> {
    let number = number.filter(|number| *number > 0)?;
    let repository = feed_repository(event);
    if repository.owner.trim().is_empty() || repository.name.trim().is_empty() {
        return None;
    }
    crate::domain::repository::RepositoryLocator::new(
        repository.owner.clone(),
        repository.name.clone(),
    )
    .ok()?;
    Some(HomeAction::OpenPullRequest { repository, number })
}

#[cfg(test)]
#[derive(Default)]
pub(super) struct DescriptionLayouts(pub std::collections::HashMap<usize, gpui::TextLayout>);
#[cfg(test)]
impl gpui::Global for DescriptionLayouts {}

/// Renders one already-validated Feed activity.
///
/// The host applies the product policy before publishing: only retained activity
/// kinds whose subject is a followed account reach this renderer, and a merged
/// contribution already carries its resolved author. This function therefore has
/// no fallback or placeholder path — there is nothing untruthful to draw.
pub(super) fn feed_row(
    activity: &FeedActivity,
    index: usize,
    selected: bool,
    now: SystemTime,
    real_avatar: Option<AnyElement>,
    repo_description: Option<&str>,
    cx: &mut Context<HomeView>,
) -> AnyElement {
    let event = &activity.event;
    let theme = cx.theme();
    let colors = theme.colors.clone();
    let radius = theme.radius(Radius::Md);
    let body_size = theme.text_size(TextSize::Base);
    let tiny = theme.text_size(TextSize::Xs);
    // The credited subject is the pull-request author for a merge and the event
    // actor otherwise; the avatar renderer resolved the same identity.
    let actor = actor_name(&activity.subject);
    let profile = ProfileIdentity {
        id: Some(activity.subject.id),
        login: activity.subject.login.clone(),
    };
    let actor_link = if profile.login.trim().is_empty() {
        div().child(actor.clone()).into_any_element()
    } else {
        link(
            format!("feed-actor-{index}"),
            actor.clone(),
            HomeAction::Profile(profile.clone()),
            cx,
        )
    };
    let weak = cx.entity().downgrade();
    let avatar = div()
        .id(("feed-avatar", index))
        .debug_selector(move || format!("feed-avatar-{index}"))
        .flex_none()
        .child(real_avatar.unwrap_or_else(|| {
            Avatar::new(("feed-avatar-face", index), actor)
                .size(AvatarSize::Lg)
                .into_any_element()
        }))
        .when(!profile.login.trim().is_empty(), |avatar| {
            avatar
                .role(gpui::Role::Link)
                .aria_label(format!("Open {} profile", profile.login))
                .tab_index(0)
                .cursor_pointer()
                .focus_ring(cx)
                .on_mouse_down(gpui::MouseButton::Left, |_, window, _| {
                    window.prevent_default()
                })
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    let profile = profile.clone();
                    let _ = weak.update(cx, |view, cx| view.open_profile(profile, window, cx));
                })
        });
    let when = timestamp(
        event.created_at.as_deref(),
        format!("feed-time-{index}"),
        now,
        cx,
    );
    let repo = repository_links(feed_repository(event), &format!("feed-{index}"), cx);
    // The merged card reads exactly `<contributor> contributed to <owner>/<repo>`,
    // so its repository target sits on the header line; the inset then carries the
    // pull-request title. Star/create cards keep the repository in the inset. No
    // branch, ref, SHA or commit prose appears in either case.
    let merged = activity.kind == FeedActivityKind::PullRequestMerged;
    let sentence = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_1()
        .min_w_0()
        .text_size(body_size)
        .child(actor_link)
        .child(div().min_w_0().child(action_sentence(activity)));
    let inset = div()
        .debug_selector(move || format!("feed-details-{index}"))
        .flex()
        .flex_col()
        .gap_2()
        .min_w_0()
        .p_3()
        .rounded(radius)
        .bg(surface::well(&colors));
    // Exactly one of the two cards owns the repository element.
    let (sentence, mut inset) = if merged {
        (sentence.child(div().min_w_0().child(repo)), inset)
    } else {
        (
            sentence,
            inset.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .min_w_0()
                    .text_size(tiny)
                    .text_color(colors.fg_muted)
                    .child(
                        Icon::new(if activity.kind == FeedActivityKind::RepositoryStarred {
                            IconName::Star
                        } else {
                            IconName::Folder
                        })
                        .size(IconSize::Xs)
                        .color(
                            if activity.kind == FeedActivityKind::RepositoryStarred {
                                colors.warning
                            } else {
                                colors.fg_muted
                            },
                        ),
                    )
                    .child(div().min_w_0().child(repo)),
            ),
        )
    };
    if activity.kind == FeedActivityKind::RepositoryStarred
        && let Some(desc) = repo_description.filter(|d| !d.trim().is_empty())
    {
        let description = gpui::StyledText::new(desc.trim().to_string());
        #[cfg(test)]
        if cx.has_global::<DescriptionLayouts>() {
            cx.global_mut::<DescriptionLayouts>()
                .0
                .insert(index, description.layout().clone());
        }
        inset = inset.child(
            div()
                .id(format!("feed-repo-description-{index}"))
                .debug_selector(move || format!("feed-repo-description-{index}"))
                .min_w_0()
                .pl_5()
                .text_size(tiny)
                .text_color(colors.fg_subtle)
                .whitespace_normal()
                .line_clamp(3)
                .text_ellipsis()
                .child(description),
        );
    }
    let mut inset = inset;
    if let Some(target) = &activity.pull_request {
        let mut label = target
            .title
            .clone()
            .unwrap_or_else(|| "Pull request".to_string());
        if let Some(number) = target.number {
            label.push_str(&format!(" #{number}"));
        }
        // One validated destination for every entry point on this card: the pull-request title,
        // its icon and "Read more".
        let navigation = feed_pull_request_action(event, target.number);
        inset = inset.child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .min_w_0()
                .text_size(body_size)
                .child(feed_pull_request_icon(
                    index,
                    activity.kind,
                    &colors,
                    navigation.clone(),
                    cx,
                ))
                .child(feed_pull_request_title(
                    index,
                    label,
                    navigation.clone(),
                    cx,
                )),
        );
        if let Some(preview) = &target.body_preview
            && !preview.excerpt.trim().is_empty()
        {
            let body_div = div()
                .id(format!("feed-pr-body-{index}"))
                .debug_selector(move || format!("feed-pr-body-{index}"))
                .min_w_0()
                .pl_6()
                .text_size(tiny)
                .text_color(colors.fg_subtle)
                .child(preview.excerpt.clone());

            if preview.is_truncated {
                if let Some(action) = navigation {
                    let read_more =
                        read_more_link(format!("feed-pr-read-more-{index}"), action, cx);
                    inset = inset.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .min_w_0()
                            .child(body_div)
                            .child(div().pl_6().flex().child(read_more)),
                    );
                } else {
                    inset = inset.child(body_div);
                }
            } else {
                inset = inset.child(body_div);
            }
        }
    }
    div()
        .debug_selector(move || format!("feed-event-row-{index}"))
        .w_full()
        .min_w_0()
        .pb_4()
        .px_1()
        .child(
            div()
                .id(format!("feed-event-{}", event.id))
                .debug_selector(move || format!("feed-card-{index}"))
                .flex()
                .flex_col()
                .gap_3()
                .min_w_0()
                .p_3()
                .rounded(radius)
                .border_1()
                .border_color(if selected {
                    colors.border_strong
                } else {
                    colors.border
                })
                .bg(if selected {
                    colors.active
                } else {
                    surface::raised(&colors)
                })
                .child(
                    div()
                        .debug_selector(move || format!("feed-header-{index}"))
                        .flex()
                        .items_center()
                        .gap_3()
                        .min_w_0()
                        .child(avatar)
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .flex_1()
                                .min_w_0()
                                .child(sentence)
                                .child(when),
                        ),
                )
                .child(inset),
        )
        .into_any_element()
}

pub(super) struct EventDetails {
    pub title: Option<String>,
    pub status: Option<String>,
    pub merged: bool,
    pub lines: Vec<String>,
}

/// Details for a retained activity. No branch, ref, SHA or commit-count prose is
/// produced; only the pull-request target of a merged contribution is described.
pub(super) fn event_details(activity: &FeedActivity) -> EventDetails {
    let mut details = EventDetails {
        title: None,
        status: None,
        merged: false,
        lines: Vec::new(),
    };
    if let Some(target) = &activity.pull_request {
        details.merged = true;
        details.title = Some(match &target.title {
            Some(title) => format!("{title}{}", optional_number(target.number)),
            None => format!("Pull request{}", optional_number(target.number)),
        });
        details.status = Some("Merged".to_string());
    }
    details
}

/// The compact subject/action sentence of a retained activity. A merged
/// contribution reads `<author> contributed to <owner>/<repo>`.
pub(super) fn action_sentence(activity: &FeedActivity) -> String {
    match activity.kind {
        FeedActivityKind::PullRequestMerged => "contributed to".into(),
        FeedActivityKind::RepositoryStarred => "starred the repository".into(),
        FeedActivityKind::RepositoryCreated => "created the repository".into(),
    }
}

fn actor_name(actor: &FeedActor) -> String {
    actor
        .display_login
        .as_deref()
        .filter(|v| !v.trim().is_empty())
        .or_else(|| (!actor.login.trim().is_empty()).then_some(actor.login.as_str()))
        .unwrap_or("Unknown actor")
        .to_string()
}
/// Accessibility/one-line description of a retained activity. It credits the
/// activity subject (the pull-request author for a merge), never the actor who
/// merely clicked merge.
pub(super) fn event_description(activity: &FeedActivity) -> String {
    let details = event_details(activity);
    let repository = feed_repository(&activity.event);
    let mut parts = vec![actor_name(&activity.subject), action_sentence(activity)];
    // A merged contribution reads `<author> contributed to <owner>/<repo>`; the
    // other cards name their repository too, matching what is on screen.
    parts.push(repository.full_name());
    if let Some(title) = details.title {
        parts.push(title);
    }
    parts.join(" ").trim().to_string()
}
fn nonempty(value: &str, fallback: &str) -> String {
    if value.trim().is_empty() {
        fallback.to_string()
    } else {
        value.trim().to_string()
    }
}
fn optional_number(number: Option<u64>) -> String {
    number.map_or_else(String::new, |number| format!(" #{number}"))
}
