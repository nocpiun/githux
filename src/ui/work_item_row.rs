//! Shared presentation and activation for Home, global and repository work-item lists.

#[cfg(test)]
#[path = "work_item_row_tests.rs"]
mod tests;

use ely_core::{
    primitives::{FocusRing, Icon, IconName},
    theme::{ActiveTheme, IconSize, Radius, TextSize},
};
use gpui::{
    AnyElement, App, ClickEvent, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px,
};
use std::{rc::Rc, time::SystemTime};

use super::{
    interaction, relative_time,
    work_item_visuals::{self, StateChipSpec},
};
use crate::domain::{
    issue_detail::{IssueState, IssueStateReason, PlanningStatus},
    pr_conversation::State as PullState,
    work_item::{IssueType, RowMetadata},
};

/// The single row height both lists reserve in their virtual list state.
pub(crate) const WORK_ITEM_ROW_HEIGHT: f32 = 56.0;

/// A plain action: the row itself, a link or the row-select callback.
pub(crate) type RowAction = Rc<dyn Fn(&mut Window, &mut App)>;
/// A title activation, told whether the click came from the pointer so the caller can keep
/// "pointer selects then activates, keyboard only activates".
pub(crate) type TitleAction = Rc<dyn Fn(bool, &mut Window, &mut App)>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Glyph {
    Issue,
    PullRequest,
}

impl Glyph {
    /// The short noun used in fallback titles and accessible names.
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Issue => "Issue",
            Self::PullRequest => "PR",
        }
    }
}

impl Glyph {
    pub(crate) fn status(self, state: &str, draft: bool, reason: Option<&str>) -> StateChipSpec {
        self.status_with_planning(state, draft, reason, None)
    }

    pub(crate) fn status_with_planning(
        self,
        state: &str,
        draft: bool,
        reason: Option<&str>,
        planning_status: Option<&PlanningStatus>,
    ) -> StateChipSpec {
        match self {
            Self::Issue => work_item_visuals::issue_planning_status_chip(
                &IssueState::parse(state),
                reason.map(IssueStateReason::parse).as_ref(),
                planning_status,
            ),
            Self::PullRequest => work_item_visuals::pull_request_state_chip(
                match state.to_ascii_lowercase().as_str() {
                    "open" | "draft" => PullState::Open,
                    "closed" => PullState::Closed,
                    "merged" => PullState::Merged,
                    _ => PullState::Unknown,
                },
                draft,
            ),
        }
    }
}

pub(crate) fn time(updated: &str, merged: Option<&str>, now: SystemTime) -> (String, String) {
    if let Some(merged) = merged {
        let age = relative_time::relative(Some(merged), now);
        if age != "Time unavailable" {
            return (age, format!("Merged {merged}"));
        }
    }
    let age = relative_time::relative(Some(updated), now);
    let tooltip = if age == "Time unavailable" {
        age.clone()
    } else {
        format!("Updated {updated}")
    };
    (age, tooltip)
}

/// Debug selectors. Both lists keep their existing selector names so their own tests and any
/// operator tooling keep addressing the same elements.
#[derive(Clone, Debug)]
pub(crate) struct Selectors {
    pub row: String,
    pub title_line: Option<String>,
    pub icon: Option<String>,
    pub title: String,
    pub metadata: Option<String>,
    pub number: Option<String>,
    pub repository: Option<String>,
    pub owner: Option<String>,
    pub updated: Option<String>,
}

/// How the repository part of the metadata line is presented.
pub(crate) enum RepositoryLink {
    /// The repository-scoped list omits the repository label from each row.
    Omitted,
    /// One link carrying `owner/name` (global lists).
    Whole { label: String, action: RowAction },
    /// An owner profile link, a separator, then the repository link (Home).
    Split {
        owner: String,
        owner_action: RowAction,
        name: String,
        name_action: RowAction,
    },
}

pub(crate) enum StateMetadata<'a> {
    /// The row's state as text after the other metadata. Lists whose colored glyph already
    /// carries the state use this when a second spoken-visible label would repeat it.
    Label,
    IssueType(Option<&'a IssueType>),
    /// No state text at all: no element, no reserved slot and no extra gap. The state stays in
    /// the glyph's accessible name, which callers keep passing as `status`.
    Omitted,
}

pub(crate) struct Row<'a> {
    pub selectors: Selectors,
    pub status: StateChipSpec,
    pub state_metadata: StateMetadata<'a>,
    pub metadata: &'a RowMetadata,
    pub on_author: Option<RowAction>,
    pub number: u64,
    pub title: String,
    /// Full title for the tooltip; the visible title truncates.
    pub title_tooltip: String,
    pub repository: RepositoryLink,
    pub updated_label: String,
    /// Exact timestamp for the tooltip and accessible name only.
    pub updated_tooltip: String,
    pub aria: String,
    pub selected: bool,
    pub on_row_click: Option<RowAction>,
    pub on_title_click: Option<TitleAction>,
}

/// One linking text cell.
struct LinkCell {
    /// Stable element id.
    id: String,
    /// GUI test-platform selector, when the calling list names its elements.
    debug: Option<String>,
    label: String,
    aria: String,
    tooltip: Option<String>,
    /// Maximum inline width of the link, including its truncated text.
    max_width: gpui::DefiniteLength,
}

/// Keep observation attached to the real text node's hitbox in renderer tests. The
/// observer changes no geometry or event handling and is absent from release builds.
pub(crate) fn text_target<E: StatefulInteractiveElement>(target: E, _id: String) -> E {
    #[cfg(test)]
    {
        target.on_hover(move |hovered, _, cx| {
            if cx.has_global::<TextHover>() {
                let state = cx.global_mut::<TextHover>();
                if *hovered {
                    state.0.insert(_id.clone());
                } else {
                    state.0.remove(&_id);
                }
            }
        })
    }
    #[cfg(not(test))]
    {
        target
    }
}

#[cfg(test)]
#[derive(Default)]
pub(crate) struct TextHover(pub std::collections::HashSet<String>);
#[cfg(test)]
impl gpui::Global for TextHover {}

fn action_link(cell: LinkCell, action: RowAction, cx: &App) -> gpui::Stateful<gpui::Div> {
    let LinkCell {
        id,
        debug,
        label,
        aria,
        tooltip,
        max_width,
    } = cell;
    let hover_id = id.clone();
    let tooltip_id = format!("{id}-tooltip");
    let mut element = div()
        .id(SharedString::from(id))
        .role(gpui::Role::Link)
        .aria_label(aria)
        .tab_index(0)
        .min_w_0()
        .max_w(max_width)
        .overflow_hidden()
        .cursor_pointer()
        .focus_ring(cx)
        .hover(|style| style.underline())
        .on_mouse_down(gpui::MouseButton::Left, |_, window, _| {
            window.prevent_default()
        })
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            action(window, cx);
        });
    if let Some(debug) = debug {
        element = element.debug_selector(move || debug);
    }
    if let Some(tooltip) = tooltip {
        element = element.tooltip(text_tooltip(tooltip, tooltip_id));
    }
    element = element
        // Native truncation, not Ely `Ellipsis`: same reason as the title (L017).
        .truncate()
        .child(label);

    text_target(element, hover_id)
}

/// Named tooltip content lets renderer regressions observe the actual delayed tooltip,
/// using the same builder in production and tests.
pub(crate) fn text_tooltip(
    text: String,
    selector: String,
) -> impl Fn(&mut Window, &mut App) -> gpui::AnyView + 'static {
    ely_core::primitives::Tooltip::rich(move |_, cx| {
        crate::ui::tooltip::ui_tooltip_content(text.clone(), cx)
            .debug_selector({
                let selector = selector.clone();
                move || selector
            })
            .into_any_element()
    })
}

pub(crate) fn render(row: Row<'_>, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let colors = theme.colors.clone();
    let radius = theme.radius(Radius::Md);
    let tiny = theme.text_size(TextSize::Xs);
    let mono = theme.mono_family.clone();
    let body = theme.text_size(TextSize::Base);
    let issue_list = matches!(row.state_metadata, StateMetadata::IssueType(_));
    let icon = if issue_list {
        work_item_visuals::render_issue_list_glyph(&row.status, cx)
    } else {
        row.status.glyph(IconSize::Sm, &colors)
    };
    let primary = row.on_title_click.clone();
    let selectors = row.selectors.clone();

    // Connected detail lists get a keyboard link. An unconnected preview keeps the same
    // bounded flex slot, weight and truncation with plain text.
    let title = if let Some(action) = row.on_title_click {
        div()
            .id(SharedString::from(selectors.title.clone()))
            .role(gpui::Role::Link)
            .aria_label(row.title.clone())
            .tab_index(0)
            .min_w_0()
            .cursor_pointer()
            .focus_ring(cx)
            .font_weight(gpui::FontWeight::MEDIUM)
            .hover(|style| style.underline())
            // GPUI's native truncation instead of Ely `Ellipsis`: the latter's hidden full-text
            // measurement widens a `ListState` item to the whole string (see LESSONS L017).
            .truncate()
            .on_mouse_down(gpui::MouseButton::Left, |_, window, _| {
                window.prevent_default()
            })
            .tooltip(text_tooltip(
                row.title_tooltip.clone(),
                format!("{}-tooltip", selectors.title),
            ))
            .debug_selector({
                let debug = selectors.title.clone();
                move || debug.clone()
            })
            .on_click(move |event: &ClickEvent, window, cx| {
                cx.stop_propagation();
                let pointer = !matches!(event, ClickEvent::Keyboard(_));
                action(pointer, window, cx);
            })
            .child(row.title.clone())
    } else {
        div()
            .id(SharedString::from(selectors.title.clone()))
            .min_w_0()
            .font_weight(gpui::FontWeight::MEDIUM)
            .truncate()
            .tooltip(text_tooltip(
                row.title_tooltip.clone(),
                format!("{}-tooltip", selectors.title),
            ))
            .debug_selector({
                let debug = selectors.title.clone();
                move || debug.clone()
            })
            .child(row.title.clone())
    };
    let title = text_target(title, selectors.title.clone());

    // Explicit line boxes prevent the mono number and UI labels from acquiring different
    // heights. At the default theme the two lines plus the 3px gap occupy 39px inside a
    // 56px item. Painted glyph extents are checked separately with the bundled font;
    // equal boxes alone do not establish optical balance.
    let title_line_height = gpui::rems(body.0 * 1.5);
    let metadata_line_height = gpui::rems(tiny.0 * 1.5);
    let mut metadata = div()
        .flex()
        .items_center()
        .line_height(metadata_line_height)
        .gap_2()
        .pl(gpui::rems(theme.icon_size(IconSize::Sm).0 + 0.5))
        .w_full()
        .min_w_0()
        .overflow_hidden()
        .text_size(tiny)
        .text_color(colors.fg_muted);
    if let Some(debug) = selectors.metadata.clone() {
        metadata = metadata.debug_selector(move || debug);
    }
    let mut number = div()
        .id(SharedString::from(format!("{}-number", selectors.row)))
        .flex_none()
        .font_family(mono)
        .child(format!("#{}", row.number));
    if let Some(debug) = selectors.number.clone() {
        number = number.debug_selector(move || debug);
    }
    metadata = metadata.child(number);
    // Bound repository text without stretching its hitbox into the rest of the row.
    match row.repository {
        RepositoryLink::Omitted => {}
        RepositoryLink::Whole { label, action } => {
            metadata = metadata.child(action_link(
                LinkCell {
                    id: selectors
                        .repository
                        .clone()
                        .unwrap_or_else(|| format!("{}-repository", selectors.row)),
                    debug: selectors.repository.clone(),
                    label: label.clone(),
                    aria: format!("Open repository {label}"),
                    tooltip: Some(label),
                    max_width: gpui::relative(0.45),
                },
                action,
                cx,
            ));
        }
        RepositoryLink::Split {
            owner,
            owner_action,
            name,
            name_action,
        } => {
            let mut repo_cell = div()
                .flex()
                .items_center()
                .max_w(gpui::relative(0.55))
                .min_w_0()
                .overflow_hidden();
            if !owner.trim().is_empty() {
                repo_cell = repo_cell
                    .child(action_link(
                        LinkCell {
                            id: selectors
                                .owner
                                .clone()
                                .unwrap_or_else(|| format!("{}-owner", selectors.row)),
                            debug: selectors.owner.clone(),
                            label: owner.clone(),
                            aria: owner.clone(),
                            tooltip: None,
                            max_width: px(128.0).into(),
                        },
                        owner_action,
                        cx,
                    ))
                    .child(
                        div()
                            .flex_none()
                            .debug_selector({
                                let debug = format!("{}-separator", selectors.row);
                                move || debug
                            })
                            .child("/"),
                    );
            }
            repo_cell = repo_cell.child(action_link(
                LinkCell {
                    id: selectors
                        .repository
                        .clone()
                        .unwrap_or_else(|| format!("{}-repository", selectors.row)),
                    debug: selectors.repository.clone(),
                    label: name.clone(),
                    aria: format!("Open repository {owner}/{name}"),
                    tooltip: Some(format!("{owner}/{name}")),
                    max_width: px(200.0).into(),
                },
                name_action,
                cx,
            ));
            metadata = metadata.child(repo_cell);
        }
    }
    metadata = match row.state_metadata {
        StateMetadata::IssueType(issue_type) => metadata.children(issue_type.map(|issue_type| {
            work_item_visuals::render_issue_type_chip(
                format!("{}-type", selectors.row),
                issue_type,
                cx,
            )
        })),
        StateMetadata::Label => metadata.child(
            div()
                .id(format!("{}-status", selectors.row))
                .flex_none()
                .aria_label(row.status.aria_label.clone())
                .debug_selector({
                    let debug = format!("{}-state", selectors.row);
                    move || debug.clone()
                })
                .child(row.status.label.clone()),
        ),
        StateMetadata::Omitted => metadata,
    };
    if let Some(login) = row.metadata.author_login() {
        let id = format!("{}-author", selectors.row);
        let author = if let Some(action) = row.on_author {
            action_link(
                LinkCell {
                    id: id.clone(),
                    debug: Some(id),
                    label: login.to_string(),
                    aria: format!("Open profile of author {login}"),
                    tooltip: Some(login.to_string()),
                    max_width: gpui::relative(0.24),
                },
                action,
                cx,
            )
            .into_any_element()
        } else {
            div()
                .id(id)
                .min_w_0()
                .max_w(gpui::relative(0.24))
                .truncate()
                .aria_label(format!("Author {login}"))
                .child(login.to_string())
                .into_any_element()
        };
        metadata = metadata.child(author);
    }
    if let Some(count) = row.metadata.comments {
        let debug = format!("{}-comments", selectors.row);
        metadata = metadata.child(
            div()
                .id(debug.clone())
                .flex()
                .items_center()
                .flex_none()
                .gap_1()
                .debug_selector(move || debug.clone())
                .aria_label(format!("{count} comments"))
                .child(
                    Icon::new(IconName::MessageSquare)
                        .size(IconSize::Xs)
                        .color(colors.fg_subtle),
                )
                .child(count.to_string()),
        );
    }
    let mut updated = div()
        .id(SharedString::from(format!("{}-updated", selectors.row)))
        .min_w_0()
        .overflow_hidden()
        .text_color(colors.fg_subtle)
        .tooltip(text_tooltip(
            row.updated_tooltip.clone(),
            format!("{}-updated-tooltip", selectors.row),
        ))
        .aria_label(row.updated_tooltip)
        .truncate()
        .child(row.updated_label);
    if let Some(debug) = selectors.updated.clone() {
        updated = updated.debug_selector(move || debug);
    }
    metadata = metadata.child(updated);

    let mut title_line = div()
        .flex()
        .items_center()
        .gap_2()
        .min_w_0()
        .line_height(title_line_height)
        .text_size(body)
        .child({
            let mut icon_slot = div()
                .id(SharedString::from(format!("{}-icon-target", selectors.row)))
                .flex_none()
                .flex()
                .items_center()
                .child(icon);
            if issue_list {
                icon_slot = icon_slot.tooltip(text_tooltip(
                    row.status.label.to_string(),
                    format!("{}-status-tooltip", selectors.row),
                ));
            }
            if let Some(debug) = selectors.icon.clone() {
                icon_slot = icon_slot.debug_selector(move || debug);
            }
            icon_slot
        })
        .child(
            div()
                .flex()
                .max_w_full()
                .min_w_0()
                .overflow_hidden()
                .child(title),
        );
    if let Some(labels) = &row.metadata.labels {
        let visible = labels.len().min(3);
        let total = row.metadata.label_count.unwrap_or(labels.len() as u64);
        let hidden = total.saturating_sub(visible as u64);
        let mut group = div()
            .flex()
            .items_center()
            .gap_1()
            .min_w_0()
            .max_w(gpui::relative(0.42))
            .flex_shrink_0()
            .overflow_hidden();
        for (index, label) in labels.iter().take(visible).enumerate() {
            group = group.child(work_item_visuals::render_label_chip(
                format!("{}-label-{index}", selectors.row),
                &label.name,
                label.color.as_deref(),
                Some(&label.name),
                cx,
            ));
        }
        if hidden > 0 {
            let id = format!("{}-more-labels", selectors.row);
            group = group.child(
                div()
                    .id(id.clone())
                    .flex_none()
                    .debug_selector(move || id.clone())
                    .text_size(tiny)
                    .text_color(colors.fg_muted)
                    .aria_label(format!("{hidden} more labels"))
                    .child(format!("+{hidden}")),
            );
        }
        if visible > 0 || hidden > 0 {
            title_line = title_line.child(group);
        }
    }
    if let Some(debug) = selectors.title_line.clone() {
        title_line = title_line.debug_selector(move || debug);
    }

    // The same element owns the list item's measured height and active fill. Compact padding
    // replaces the old 72px item; no viewport/gutter compensation belongs in this renderer.
    let mut container = div()
        .id(SharedString::from(selectors.row.clone()))
        .aria_label(row.aria)
        .w_full()
        .h(px(WORK_ITEM_ROW_HEIGHT))
        .px_2()
        // Noto Sans SC's painted ink sits below the middle of its line box. One logical
        // pixel of optical lift balances the raster extents; both lines and targets move together.
        .pt(px(7.0))
        .pb(px(9.0))
        .flex()
        .flex_col()
        .justify_center()
        .gap(px(3.0))
        .min_w_0()
        .overflow_hidden()
        .rounded(radius)
        .bg(if row.selected {
            colors.active
        } else {
            gpui::transparent_black()
        })
        .when(!row.selected, |this| {
            this.hover(interaction::hover_fill(cx))
        })
        .debug_selector({
            let debug = selectors.row.clone();
            move || debug.clone()
        });
    let row_action = primary
        .map(|action| {
            Rc::new(move |window: &mut Window, cx: &mut App| action(true, window, cx)) as RowAction
        })
        .or(row.on_row_click);
    if let Some(action) = row_action {
        container = container
            .cursor_pointer()
            .active(interaction::pressed_fill(cx))
            .on_click(move |_, window, cx| {
                cx.stop_propagation();
                action(window, cx);
            });
    }
    container
        .child(title_line)
        .child(metadata)
        .into_any_element()
}
