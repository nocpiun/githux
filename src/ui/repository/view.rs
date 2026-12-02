//! Rendering for the repository page: summary, in-page tabs, tree and reader.
//!
//! The structure follows the confirmed product layout: repository summary, then
//! horizontal in-page content tabs, then the Code area with a bounded file tree
//! on the left and the reader on the right.
//!
//! The tree is a bounded, virtualized list inside its own shared-scroll region;
//! the reader is the existing `ReaderView` entity and keeps its own scrolling.
//! Nothing here performs I/O: the view only reads the page's already-checked
//! state and asks it for the next step.

use crate::ui::tooltip::ui_tooltip;
use std::rc::Rc;

use ely_core::{
    buttons::{Button, ButtonVariant, IconButton},
    data_display::Tone,
    forms::{Choice, Select},
    primitives::{Icon, IconName},
    theme::{ActiveTheme, ControlSize, IconSize, Radius, TextSize},
    typography::Ellipsis,
};
use gpui::{
    AnyElement, App, Context, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, prelude::*, px, uniform_list,
};

use super::navigation::{
    PageError, RowState, TreeRow, TreeRowKind, incompleteness_note, tree_incomplete,
};
use super::{ReaderStatus, RepositoryPage, RepositoryTab, Selection, TREE_ROW_HEIGHT, TREE_WIDTH};
use crate::data::repository_cache::{RepositoryCacheOrigin, RepositoryCacheProvenance};
use crate::domain::repo::RepoVisibility;
use crate::domain::repository::Completeness;
use crate::ui::{badge::Badge, compact_status, interaction, scroll};

const INDENT: f32 = 14.0;
/// Room for the disclosure chevron, so file rows line up with directory names.
const CHEVRON_SLOT: f32 = 16.0;

pub(super) fn render(
    page: &mut RepositoryPage,
    rows: Rc<Vec<TreeRow>>,
    window: &mut Window,
    cx: &mut Context<RepositoryPage>,
) -> AnyElement {
    let theme = cx.theme();
    let background = theme.colors.surface;
    let foreground = theme.colors.fg;
    let text_size = theme.text_size(TextSize::Sm);
    // A moving tab band asks for the next frame; a settled one asks for nothing.
    if page.tab_underline.is_animating(page.now_ms()) {
        window.request_animation_frame();
    }
    let header = header(page, window, cx);
    let tabs = tab_strip(page, window, cx);
    let browsing = page.selected_branch().is_some();
    let body: AnyElement = match page.tab() {
        RepositoryTab::Issues => page.render_issues(window, cx),
        RepositoryTab::PullRequests => page.render_pulls(window, cx),
        RepositoryTab::Releases => page.render_releases(window, cx),
        // Code is the only branch-scoped tab, and its selector is trailing in the tab strip, so the
        // browsing area itself starts at the Files/Reader headers: no row exists only for it.
        RepositoryTab::Code => match page.error().cloned() {
            // A page-level failure replaces the browsing area: an empty tree
            // would read as "no files", which a failed read never proves.
            Some(error) if !browsing => {
                failure_panel("repository-error", &error, page.is_active(), false, cx)
            }
            _ => {
                let tree = tree_column(page, rows, window, cx);
                let reader = reader_column(page, cx);
                div()
                    .debug_selector(|| "repository-body".to_string())
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .w_full()
                    .overflow_hidden()
                    .child(tree)
                    .child(reader)
                    .into_any_element()
            }
        },
        RepositoryTab::Settings => div()
            .debug_selector(|| "repository-tab-empty".to_string())
            .flex_1()
            .min_h_0()
            .w_full()
            .into_any_element(),
    };
    // The page measures itself rather than trusting the window: the shell's sidebar and island
    // insets mean the page is narrower than the viewport. The width only selects the compact
    // branch control, so a one-frame-old value never changes what is drawn in the strip.
    let weak = cx.weak_entity();
    let measure = gpui::canvas(
        move |bounds, window, cx| {
            let width = f32::from(bounds.size.width);
            let weak = weak.clone();
            window.defer(cx, move |_, cx| {
                let _ = weak.update(cx, |page, cx| {
                    if (page.width - width).abs() > 0.5 {
                        page.width = width;
                        cx.notify();
                    }
                });
            });
        },
        |_, _, _, _| {},
    )
    .absolute()
    .size_full();
    div()
        .id("repository-page-root")
        .debug_selector(|| "repository-page-root".to_string())
        .relative()
        .flex()
        .flex_col()
        .size_full()
        .min_h_0()
        .bg(background)
        .text_color(foreground)
        .text_size(text_size)
        .child(measure)
        .child(header)
        .children(super::metadata::title_links(page, cx.weak_entity(), cx))
        .children(
            page.overview()
                .cloned()
                .map(|overview| div().flex_none().min_w_0().w_full().px_5().child(overview)),
        )
        .child(tabs)
        .child(body)
        .children(
            page.overview()
                .map(|overview| overview.read(cx).language_bar(cx)),
        )
        .into_any_element()
}

/// Title, visibility, description, counters and the branch picker.
fn header(
    page: &RepositoryPage,
    window: &mut Window,
    cx: &mut Context<RepositoryPage>,
) -> AnyElement {
    let theme = cx.theme();
    let colors = theme.colors.clone();
    let title_size = theme.text_size(TextSize::Xl);
    let name = page
        .details()
        .map(|details| {
            format!(
                "{}/{}",
                details.owner.login,
                details.identity.locator().name()
            )
        })
        .unwrap_or_else(|| format!("{}/{}", page.locator().owner(), page.locator().name()));
    let mut facts: Vec<AnyElement> = Vec::new();
    if let Some(details) = page.details() {
        facts.push(
            Badge::new(match details.visibility {
                RepoVisibility::Public => "Public",
                RepoVisibility::Internal => "Internal",
                RepoVisibility::Private => "Private",
            })
            .into_any_element(),
        );
        if details.archived {
            facts.push(
                Badge::new("Archived")
                    .tone(Tone::Warning)
                    .into_any_element(),
            );
        }
        if details.fork {
            facts.push(Badge::new("Fork").into_any_element());
        }
    }
    let description = page
        .details()
        .and_then(|details| details.description.clone())
        .map(|description| {
            div()
                .debug_selector(|| "repository-description".to_string())
                .text_color(colors.fg_muted)
                .child(description)
        });
    let summary = div()
        .flex()
        .flex_col()
        .gap_1()
        .min_w_0()
        .flex_1()
        .child(
            div()
                .debug_selector(|| "repository-title".to_string())
                .flex()
                .items_center()
                .gap_2()
                .min_w_0()
                .child(
                    div()
                        .min_w_0()
                        .text_size(title_size)
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(Ellipsis::new(name)),
                )
                .children(facts),
        )
        .children(description)
        .children(summary_feedback(page, cx));
    let actions = repository_actions(page, window, cx);
    div()
        .debug_selector(|| "repository-header".to_string())
        .flex()
        .items_start()
        .gap_4()
        .flex_none()
        .w_full()
        .px_5()
        .pt_4()
        .pb_2()
        .child(summary)
        .child(actions)
        .into_any_element()
}

/// Failed summary revalidation can leave a usable observation in the header.
fn summary_feedback(page: &RepositoryPage, cx: &mut Context<RepositoryPage>) -> Option<AnyElement> {
    if !page.cache_failures[0] || page.details().is_none() {
        return None;
    }
    let owner = cx.weak_entity();
    Some(
        div()
            .debug_selector(|| "repository-cached-snapshot".into())
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .children(snapshot_label(
                "repository-cached-badge",
                page.details_provenance(),
                cx,
            ))
            .child(compact_status::retry(
                "repository-refresh",
                "repository",
                page.error()
                    .map_or("Repository refresh failed", |error| error.title.as_str()),
                false,
                move |_, cx| {
                    let _ = owner.update(cx, |page, cx| page.refresh_repository(cx));
                },
            ))
            .into_any_element(),
    )
}

fn snapshot_label(
    selector: &'static str,
    provenance: Option<&RepositoryCacheProvenance>,
    cx: &App,
) -> Option<AnyElement> {
    provenance
        .filter(|provenance| provenance.origin == RepositoryCacheOrigin::Snapshot)
        .map(|provenance| {
            compact_status::cached(
                selector,
                Some(super::format_sync_age(provenance.verified_at_ms)),
                cx,
            )
        })
}

/// Failure status for independently retained branch-list or fixed-code observations.
fn cached_region(
    page: &RepositoryPage,
    scope: usize,
    selector: &'static str,
    cx: &mut Context<RepositoryPage>,
) -> AnyElement {
    let owner = cx.weak_entity();
    let (retry, subject, provenance, error) = if scope == 1 {
        (
            "repository-refresh-branches",
            "branches",
            page.branches_provenance(),
            page.branches_error(),
        )
    } else {
        (
            "repository-refresh-code",
            "code",
            page.revision_provenance(),
            page.error(),
        )
    };
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_2()
        .children(snapshot_label(selector, provenance, cx))
        .child(compact_status::retry(
            retry,
            subject,
            error.map_or("Refresh failed", |error| error.title.as_str()),
            false,
            move |_, cx| {
                let _ = owner.update(cx, |page, cx| {
                    if scope == 1 {
                        page.retry_branches(cx);
                    } else {
                        page.retry_code_snapshot(cx);
                    }
                });
            },
        ))
        .into_any_element()
}

fn repository_actions(
    page: &RepositoryPage,
    window: &mut Window,
    cx: &mut Context<RepositoryPage>,
) -> AnyElement {
    let binding = page.repository_binding();
    let star_busy = page.star_is_busy();
    let star_label = page.starred_state().map_or("Star", |state| state.label());
    let star_failure = match &page.star.phase {
        super::StarPhase::Failed { message } => Some(message.clone()),
        _ => None,
    };
    let theme = cx.theme();
    let colors = theme.colors.clone();
    let height = theme.control_height(ControlSize::Md);
    let padding = theme.control_padding(ControlSize::Md);
    let radius = theme.radius(Radius::Md);
    let text_size = theme.text_size(TextSize::Sm);
    let buttons = [
        (true, star_label, IconName::Star),
        (false, "Fork", IconName::GitBranch),
    ]
    .into_iter()
    .map(|(star, label, icon)| {
        let enabled = binding.is_some()
            && if star {
                page.mutations_enabled()
                    && !page.is_showing_cached_snapshot()
                    && page.starred_state().is_some()
                    && !star_busy
            } else {
                page.on_action.is_some() && page.fork_mutations_enabled()
            };
        let owner = cx.weak_entity();
        let key_owner = owner.clone();
        let click_binding = binding.clone();
        let key_binding = binding.clone();
        let focus = if star {
            &page.star_focus
        } else {
            &page.fork_focus
        };
        // Numeric data is only drawn while its full current binding is valid.
        let count = binding
            .as_ref()
            .and_then(|_| page.details())
            .map(|details| if star { details.stars } else { details.forks });
        div()
            .id(if star {
                "repository-star-entry"
            } else {
                "repository-fork-entry"
            })
            .debug_selector(move || {
                if star {
                    "repository-star".into()
                } else {
                    "repository-fork".into()
                }
            })
            .role(gpui::Role::Button)
            .aria_label(label)
            .when(enabled, |button| button.track_focus(focus))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .gap_2()
            .h(height)
            .px(padding)
            .rounded(radius)
            .border_1()
            .border_color(if enabled && focus.is_focused(window) {
                colors.focus
            } else {
                colors.border_strong
            })
            .bg(colors.surface)
            .text_size(text_size)
            .text_color(if enabled {
                colors.fg
            } else {
                colors.fg_disabled
            })
            .when(!enabled, |button| button.opacity(0.45).cursor_not_allowed())
            .when(enabled, |button| {
                button
                    .cursor_pointer()
                    .hover(|style| style.bg(colors.hover))
                    .active(|style| style.bg(colors.hover))
            })
            .on_key_down(move |event: &gpui::KeyDownEvent, window, cx| {
                if enabled
                    && !event.is_held
                    && !event.keystroke.modifiers.modified()
                    && matches!(event.keystroke.key.as_str(), "enter" | "space")
                {
                    cx.stop_propagation();
                    if let Some(binding) = key_binding.clone() {
                        let _ = key_owner.update(cx, |page, cx| {
                            page.repository_action(star, binding, window, cx)
                        });
                    }
                }
            })
            .on_mouse_down(gpui::MouseButton::Left, {
                let focus = focus.clone();
                move |_, window, cx| {
                    if enabled {
                        window.focus(&focus, cx);
                    }
                }
            })
            .on_click(move |_, window, cx| {
                if !enabled {
                    return;
                }
                if let Some(binding) = click_binding.clone() {
                    let _ = owner.update(cx, |page, cx| {
                        page.repository_action(star, binding, window, cx)
                    });
                }
            })
            .children((star && star_busy).then(|| {
                crate::ui::compact_status::loading(
                    "repository-star-loading",
                    "Updating Star status…",
                    cx,
                )
            }))
            .children((!star || !star_busy).then(|| {
                Icon::new(icon)
                    .size(IconSize::Sm)
                    .color(if enabled {
                        if star && page.starred_state().is_some_and(|state| state.is_starred()) {
                            colors.warning
                        } else {
                            colors.fg_muted
                        }
                    } else {
                        colors.fg_disabled
                    })
                    .into_any_element()
            }))
            .child(label)
            .children(count.map(|count| {
                div()
                    .debug_selector(move || {
                        if star {
                            "repository-star-count".into()
                        } else {
                            "repository-fork-count".into()
                        }
                    })
                    .child(Badge::new(count.to_string()))
            }))
            .into_any_element()
    });
    div()
        .flex()
        .flex_wrap()
        .flex_none()
        .gap_2()
        .items_center()
        .children(buttons)
        .children(
            (!page.shell_refresh && (!page.cache_failures[0] || page.details().is_none())).then(
                || {
                    div()
                        .debug_selector(|| "repository-refresh-all".into())
                        .child(
                            IconButton::new("repository-refresh-all", IconName::RotateCw)
                                .tooltip("Refresh repository")
                                .size(ControlSize::Sm)
                                .on_click({
                                    let owner = cx.weak_entity();
                                    move |_, _, cx| {
                                        let _ = owner
                                            .update(cx, |page, cx| page.refresh_repository(cx));
                                    }
                                }),
                        )
                },
            ),
        )
        .children(star_failure.map(|message| {
            let owner = cx.weak_entity();
            crate::ui::compact_status::failed(
                "repository-star-retry",
                "Star action failed",
                message,
                Some(move |_: &mut Window, cx: &mut App| {
                    let _ = owner.update(cx, |page, cx| page.retry_star(cx));
                }),
                Some("repository-star-retry"),
                cx,
            )
        }))
        .into_any_element()
}

/// The widest the branch selector may be as the section tabs' trailing accessory.
///
/// This bounds the painted control, not an empty wrapper: the selector is as wide as its own
/// branch label up to this cap, so a short name draws a small control and a long name ellipsizes
/// at the cap. Its right edge always rests on the same trailing inset as the rest of the header.
const BRANCH_ACCESSORY_WIDTH: f32 = 220.0;
/// The compact cap once the page is too narrow for a full-width selector beside five tab labels.
const BRANCH_ACCESSORY_COMPACT_WIDTH: f32 = 132.0;
/// Below this page width the branch selector is drawn compact.
pub(super) const NARROW_SECTION_TABS: f32 = 760.0;

/// The branch selector, drawn as the section tabs' trailing accessory.
///
/// Only Code is branch-scoped, so this is built only while Code is selected and is absent on every
/// branch-independent tab. It shares the tabs' single row and baseline: an incomplete branch list
/// and a retained cached listing are compact marks whose full sentence lives in the tooltip and
/// accessible name, not extra text rows that would push the tabs' underline off the strip border.
/// Loading, the enumerating failure and its one scoped retry keep their place in the same slot.
fn branch_accessory(
    page: &RepositoryPage,
    compact: bool,
    cx: &mut Context<RepositoryPage>,
) -> AnyElement {
    let theme = cx.theme();
    let colors = theme.colors.clone();
    let small = theme.text_size(TextSize::Xs);
    let width = if compact {
        BRANCH_ACCESSORY_COMPACT_WIDTH
    } else {
        BRANCH_ACCESSORY_WIDTH
    };
    let slot: AnyElement = match page.branches() {
        None => {
            let retry = cx.weak_entity();
            let error = page.branches_error().cloned();
            let loading = page.branches_loading;
            let retry = (!loading).then_some(move |_: &mut gpui::Window, cx: &mut gpui::App| {
                let _ = retry.update(cx, |page, cx| page.retry_branches(cx));
            });
            div()
                .debug_selector(|| "repository-branch-unavailable".to_string())
                .flex()
                .items_center()
                .gap_1()
                .flex_none()
                .w(px(width))
                .min_w_0()
                .text_size(small)
                .text_color(colors.fg_subtle)
                .children(page.selected_branch().map(|branch| {
                    div()
                        .debug_selector(|| "repository-branch-fallback".to_string())
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .child(Ellipsis::new(format!("branch {branch}")))
                }))
                .children(error.map(|error| {
                    crate::ui::compact_status::failed(
                        "repository-retry-branches",
                        "Branch list unavailable",
                        error.title.clone(),
                        retry,
                        Some("repository-retry-branches"),
                        cx,
                    )
                }))
                .when(
                    page.selected_branch().is_none() && page.branches_error().is_none(),
                    |row| {
                        row.child(crate::ui::compact_status::loading(
                            "repository-branches-loading",
                            "Loading branches…",
                            cx,
                        ))
                    },
                )
                .into_any_element()
        }
        Some(branches) => {
            let choices: Vec<Choice> = branches
                .branches
                .iter()
                .map(|branch| {
                    Choice::new(
                        branch.name.as_str().to_string(),
                        branch.name.as_str().to_string(),
                    )
                })
                .collect();
            let control: AnyElement = if choices.is_empty() {
                div()
                    .debug_selector(|| "repository-branch-empty".to_string())
                    .text_size(small)
                    .text_color(colors.fg_subtle)
                    .child(if branches.completeness == Completeness::Complete {
                        "No branches"
                    } else {
                        "No branches in the partial result"
                    })
                    .into_any_element()
            } else {
                let entity = cx.entity().downgrade();
                let mut select = Select::new("repository-branch", choices)
                    .label("Branch")
                    .size(ControlSize::Sm);
                if let Some(current) = page.selected_branch() {
                    select = select.selected(current.to_string());
                }
                select
                    .on_change(move |value: &SharedString, _, cx| {
                        let value = value.to_string();
                        let _ = entity.update(cx, |page, cx| page.select_branch(&value, cx));
                    })
                    .into_any_element()
            };
            // The Ely trigger has no width of its own, so this slot must not reserve a fixed
            // width around it: an `items_start` column left the painted button hugging its text
            // while 220px of empty slot ran on to the trailing edge (owner figure 7). As a block
            // box the slot is as wide as the trigger's own content, capped by the compact rule,
            // and the trigger fills it — so the clickable control itself ends on the same side
            // inset as the rest of the repository header for short and long branch names alike.
            div()
                .id("repository-branch-container")
                .tooltip(ui_tooltip(
                    page.selected_branch().unwrap_or("Branch").to_string(),
                ))
                .debug_selector(|| "repository-branch".to_string())
                .flex_none()
                .min_w_0()
                .max_w(px(width))
                .child(control)
                .into_any_element()
        }
    };
    let incomplete = page.branches().and_then(|branches| {
        incompleteness_note(&branches.completeness).map(|reason| {
            let label = format!(
                "Incomplete branch list ({} shown): {reason}. This is not the full set.",
                branches.branches.len()
            );
            div()
                .id("repository-branches-incomplete")
                .debug_selector(|| "repository-branches-incomplete".to_string())
                .role(gpui::Role::Image)
                .aria_label(label.clone())
                .tooltip(ui_tooltip(label))
                .flex_none()
                .child(
                    Icon::new(IconName::TriangleAlert)
                        .size(IconSize::Xs)
                        .color(colors.warning),
                )
                .into_any_element()
        })
    });
    // A retained snapshot is a mark, not a second control row. `cached_region` (used by the Code
    // columns) carries the age plus a full "Retry branches" button and wraps; beside the tabs that
    // would widen the accessory at narrow widths and could wrap it, lifting the tabs' underline off
    // the baseline. The strip therefore keeps the same information as one bounded, non-wrapping
    // line: the cached age (clipped, with the exact sentence in its aria label and tooltip) and the
    // shared compact retry mark, whose mouse/Enter/Space retries the branch list once.
    let cached = page.cache_failures[1].then(|| {
        let age = page
            .branches_provenance()
            .filter(|provenance| provenance.origin == RepositoryCacheOrigin::Snapshot)
            .map(|provenance| super::format_sync_age(provenance.verified_at_ms));
        let retry = cx.weak_entity();
        let reason = page
            .branches_error()
            .map_or("Refresh failed", |error| error.title.as_str())
            .to_string();
        div()
            .flex()
            .items_center()
            .gap_1()
            .flex_shrink(1.0)
            .min_w_0()
            .child(
                div()
                    .flex_shrink(1.0)
                    .min_w_0()
                    .max_w(px(104.0))
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .child(crate::ui::compact_status::cached(
                        "repository-branches-cached",
                        age,
                        cx,
                    )),
            )
            .child(crate::ui::compact_status::failed(
                "repository-refresh-branches",
                "Branches refresh failed",
                reason,
                Some(move |_: &mut gpui::Window, cx: &mut gpui::App| {
                    let _ = retry.update(cx, |page, cx| page.retry_branches(cx));
                }),
                Some("repository-refresh-branches"),
                cx,
            ))
            .into_any_element()
    });
    div()
        .debug_selector(|| "repository-branch-accessory".to_string())
        .flex()
        .items_center()
        .gap_2()
        .flex_none()
        .min_w_0()
        // The accessory never wraps and never draws outside the strip: its own marks shrink and
        // clip first, so the five tab labels keep the remaining width.
        .overflow_hidden()
        // The selector itself is the trailing child, so the marks never sit between the painted
        // control and the strip's trailing inset: its right edge stays put in every state.
        .children(incomplete)
        .children(cached)
        .child(slot)
        .into_any_element()
}

/// The page's own content tabs, drawn by the shared in-page strip: one row, one animated underline
/// on the selected tab, and the Code branch selector as the pinned trailing accessory.
fn tab_strip(
    page: &RepositoryPage,
    window: &Window,
    cx: &mut Context<RepositoryPage>,
) -> AnyElement {
    let active = page.tab();
    let active_index = RepositoryTab::ALL
        .iter()
        .position(|tab| *tab == active)
        .unwrap_or(0);
    let items: Vec<crate::ui::content_tabs::Item> = RepositoryTab::ALL
        .iter()
        .enumerate()
        .map(|(index, &tab)| {
            let count = match tab {
                RepositoryTab::Issues => page
                    .extras
                    .counts
                    .as_ref()
                    .and_then(|counts| counts.issues.as_ref().ok()),
                RepositoryTab::PullRequests => page
                    .extras
                    .counts
                    .as_ref()
                    .and_then(|counts| counts.pull_requests.as_ref().ok()),
                _ => None,
            };
            crate::ui::content_tabs::Item {
                selector: format!("repository-tab-{}", tab.id()),
                label: tab.label().into(),
                icon: Some(tab.icon()),
                trailing: count.map(|count| {
                    let debug = format!("repository-badge-{}", tab.id());
                    div()
                        .debug_selector(move || debug.clone())
                        .child(Badge::new(count.to_string()))
                        .into_any_element()
                }),
                active: tab == active,
                aria: format!("{} tab", tab.label()),
                focus: page.tab_focus[index].clone(),
                shrinkable: true,
            }
        })
        .collect();
    let on_select: crate::ui::content_tabs::OnSelect = {
        let entity = cx.entity().downgrade();
        Rc::new(move |index, _, cx| {
            let Some(tab) = RepositoryTab::ALL.get(index).copied() else {
                return;
            };
            let _ = entity.update(cx, |page, cx| page.select_tab(tab, cx));
        })
    };
    let accessory = (active == RepositoryTab::Code && page.selected_branch().is_some())
        .then(|| branch_accessory(page, page.tabs_are_narrow(window), cx));
    crate::ui::content_tabs::render(
        crate::ui::content_tabs::Tabs {
            items,
            active: active_index,
            underline: page.tab_underline.clone(),
            strip: crate::ui::content_tabs::Strip {
                selector: "repository-tabs",
                inset: 20.0,
                divider: true,
                accessory,
            },
            now_ms: page.now_ms(),
            reduced: cx.theme().reduced_motion || cx.reduce_motion(),
        },
        on_select,
        cx,
    )
}

/// Both Code columns use the same border-box height, including room for the
/// optional reader button. Content and font metrics must not size either row.
fn code_header(cx: &App) -> gpui::Div {
    let theme = cx.theme();
    div()
        .flex()
        .items_center()
        .gap_2()
        .flex_none()
        .min_w_0()
        .h(theme.control_height(ControlSize::Sm) + gpui::rems(0.5))
        .bg(theme.colors.bg)
        .border_b_1()
        .border_color(theme.colors.border)
        .whitespace_nowrap()
}

/// The bounded file tree: the visible rows only, with a chevron slot, a kind
/// icon and a full-width hit area.
fn tree_column(
    page: &mut RepositoryPage,
    rows: Rc<Vec<TreeRow>>,
    window: &mut Window,
    cx: &mut Context<RepositoryPage>,
) -> AnyElement {
    let theme = cx.theme();
    let colors = theme.colors.clone();
    let small = theme.text_size(TextSize::Xs);
    let border = colors.border;
    let selected = page.current_path().map(str::to_string);
    let cursor = page.cursor().map(str::to_string);
    let warnings = tree_warnings(page, &colors, small, cx);
    let count = rows.len();
    let empty = page
        .tree("")
        .is_some_and(|tree| tree.entries.is_empty() && !tree_incomplete(tree));
    let edge_gap = window.pixel_snap(px(7.0));
    let list = uniform_list(
        "repository-tree",
        count,
        cx.processor(
            move |page: &mut RepositoryPage, range: std::ops::Range<usize>, window, cx| {
                let end = range.end;
                range
                    .map(|index| match rows.get(index).cloned() {
                        Some(row) => {
                            let row =
                                tree_row(page, row, selected.clone(), cursor.clone(), window, cx);
                            let following = if index + 1 == end {
                                rows.get(end).cloned().map(|next| {
                                    tree_row(
                                        page,
                                        next,
                                        selected.clone(),
                                        cursor.clone(),
                                        window,
                                        cx,
                                    )
                                })
                            } else {
                                None
                            };
                            scroll::with_trailing_overdraw(row, following)
                        }
                        None => div().into_any_element(),
                    })
                    .collect::<Vec<_>>()
            },
        ),
    )
    .track_scroll(&page.tree_scroll)
    .size_full()
    .py(edge_gap);

    let now = page.now_ms();
    let reduce = cx.reduce_motion();
    // The shared motion owns the tree's discrete wheel easing; ticking it here
    // is the only place that requests follow-up frames for this region.
    page.tree_motion.tick(std::time::Instant::now(), reduce);
    if page.tree_bars.dragging().is_some() && !cx.has_active_drag() {
        let motion = page.tree_motion.clone();
        page.tree_bars.settle(&motion, now, reduce);
    }
    let opacity = page.tree_bars.opacity(now);
    let this = cx.entity().downgrade();
    let on_drag: scroll::OnDragging =
        Rc::new(move |axis, dragging, _: &mut Window, cx: &mut App| {
            let _ = this.update(cx, |page, cx| {
                let motion = page.tree_motion.clone();
                if page
                    .tree_bars
                    .drag(&motion, axis, dragging, page.now_ms(), cx.reduce_motion())
                {
                    cx.notify();
                }
            });
        });
    let motion = page.tree_motion.clone();
    let bar = scroll::Bar {
        target: &motion,
        id: scroll::BarId {
            owner: cx.entity_id(),
            name: "repository-tree-scrollbar",
            axis: gpui::Axis::Vertical,
        },
        placement: scroll::Placement::overlay(2.5, 8.0).with_track_insets(edge_gap, edge_gap),
        style: scroll::Style::DEFAULT,
        opacity,
        on_drag,
    }
    .render(cx);
    let wheel = scroll::wheel_overlay("repository-tree", gpui::Axis::Vertical, motion);
    // The commit shares the header row with Files.
    let commit = page.fixed_commit().map(|commit| {
        div()
            .debug_selector(|| "repository-commit".to_string())
            .text_size(small)
            .text_color(colors.fg_subtle)
            .child(commit.as_str().chars().take(7).collect::<String>())
    });
    let empty_note = (empty && count == 0).then(|| {
        div()
            .px_3()
            .py_2()
            .text_size(small)
            .text_color(colors.fg_subtle)
            .child("This commit has no files.")
    });

    div()
        .id("repository-tree-column")
        .debug_selector(|| "repository-tree-column".to_string())
        .relative()
        .flex()
        .flex_col()
        .flex_none()
        .w(px(TREE_WIDTH))
        .h_full()
        .min_h_0()
        .border_r_1()
        .border_color(border)
        .on_hover(cx.listener(|page, hovered, _, cx| {
            if page
                .tree_bars
                .hover(*hovered, page.now_ms(), cx.reduce_motion())
            {
                cx.notify();
            }
        }))
        .child(
            code_header(cx)
                .debug_selector(|| "repository-tree-header".into())
                .justify_between()
                .px_3()
                .child(
                    div()
                        .text_size(small)
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(colors.fg_subtle)
                        .child("Files"),
                )
                .children(commit),
        )
        .children(warnings)
        .children(empty_note)
        .child(
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .w_full()
                .id("repository-tree-viewport")
                .debug_selector(|| "repository-tree-viewport".into())
                .track_focus(&page.tree_focus)
                .on_key_down(cx.listener(|page, event, window, cx| {
                    page.press_tree_key_event(event, window, cx);
                }))
                .overflow_hidden()
                .child(
                    // Horizontal alignment stays fixed; vertical breathing room belongs
                    // to the native list's scroll content, whose clip covers this full pane.
                    div().size_full().px(px(7.0)).child(
                        div()
                            .relative()
                            .size_full()
                            .min_h_0()
                            .debug_selector(|| "repository-tree-scroll-viewport".into())
                            .child(div().size_full().overflow_hidden().child(list))
                            .child(wheel),
                    ),
                )
                .child(
                    // Keep the track's height equal to the real list viewport for thumb/drag
                    // math, while anchoring its trailing edge at the pane's inner boundary.
                    div()
                        .debug_selector(|| "repository-tree-bar-region".into())
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left_0()
                        .right_0()
                        .child(bar),
                ),
        )
        .into_any_element()
}

/// Every honest note about the tree itself: incompleteness, a scoped failure
/// and the flattening cap.
fn tree_warnings(
    page: &RepositoryPage,
    colors: &ely_core::theme::Palette,
    _small: gpui::Rems,
    cx: &mut Context<RepositoryPage>,
) -> Vec<AnyElement> {
    let mut warnings = Vec::new();
    if page.cache_failures[2] && page.selected_branch().is_some() {
        warnings.push(cached_region(page, 2, "repository-code-cached", cx));
    }
    if let Some(error) = page.error().filter(|_| {
        page.selected_branch().is_some() && !page.cache_failures[0] && !page.cache_failures[2]
    }) {
        let owner = cx.weak_entity();
        let retry = error
            .retryable
            .then_some(move |_: &mut gpui::Window, cx: &mut gpui::App| {
                let _ = owner.update(cx, |page, cx| page.refresh_repository(cx));
            });
        warnings.push(
            div()
                .debug_selector(|| "repository-refresh-error".to_string())
                .px_2()
                .py_1()
                .child(crate::ui::compact_status::failed(
                    "repository-retry-refresh",
                    "Repository refresh failed",
                    error.title.clone(),
                    retry,
                    Some("repository-retry-refresh"),
                    cx,
                ))
                .into_any_element(),
        );
    }
    if page.tree("").is_some_and(tree_incomplete) {
        warnings.push(
            div()
                .id("repository-tree-incomplete")
                .debug_selector(|| "repository-tree-incomplete".to_string())
                .tooltip(ui_tooltip(
                    "This directory listing is truncated or incomplete; it is not a complete empty directory.",
                ))
                .px_2()
                .py_1()
                .child(
                    Icon::new(IconName::TriangleAlert)
                        .size(IconSize::Xs)
                        .color(colors.warning),
                )
                .into_any_element(),
        );
    }
    if let Some(error) = page.tree_failure("") {
        let page = cx.weak_entity();
        let retry = error
            .retryable
            .then_some(move |_: &mut gpui::Window, cx: &mut gpui::App| {
                let _ = page.update(cx, |page, cx| page.retry_directory("", cx));
            });
        warnings.push(
            div()
                .debug_selector(|| "repository-tree-error".to_string())
                .px_2()
                .py_1()
                .child(crate::ui::compact_status::failed(
                    "repository-retry-root",
                    "Files could not be loaded",
                    error.title.clone(),
                    retry,
                    Some("repository-retry-root"),
                    cx,
                ))
                .into_any_element(),
        );
    }
    if page.tree_capped() {
        warnings.push(
            div()
                .id("repository-tree-capped")
                .debug_selector(|| "repository-tree-capped".to_string())
                .tooltip(ui_tooltip(format!(
                    "More rows are loaded than the {}-row tree cap. Collapse directories to review the rest; nothing was fetched recursively.",
                    super::navigation::MAX_TREE_ROWS
                )))
                .px_2()
                .py_1()
                .child(
                    Icon::new(IconName::TriangleAlert)
                        .size(IconSize::Xs)
                        .color(colors.warning),
                )
                .into_any_element(),
        );
    }
    warnings
}

/// One tree row. The whole row is the hit area: chevron slot, icon, name, and
/// (for directories) an inline state or a scoped retry.
fn tree_row(
    page: &mut RepositoryPage,
    row: TreeRow,
    selected: Option<String>,
    cursor: Option<String>,
    window: &mut Window,
    cx: &mut Context<RepositoryPage>,
) -> AnyElement {
    let theme = cx.theme();
    let colors = theme.colors.clone();
    let radius = theme.radius(Radius::Sm);
    let small = theme.text_size(TextSize::Xs);
    let (icon, icon_color) = match row.kind {
        TreeRowKind::Directory { .. } => (IconName::Folder, colors.fg_muted),
        TreeRowKind::File => (IconName::FileText, colors.fg_subtle),
        TreeRowKind::Symlink => (IconName::Link, colors.fg_subtle),
        TreeRowKind::Submodule => (IconName::Package, colors.fg_subtle),
        TreeRowKind::Unknown => (IconName::File, colors.fg_subtle),
    };
    let path = row.path.clone();
    let name = row.name.clone();
    let tooltip_path = row.path.clone();
    let debug_path = row.path.clone();
    let label_path = row.path.clone();
    let depth = row.depth;
    let kind = row.kind;
    let state = row.state.clone();
    let is_selected = selected.as_deref() == Some(row.path.as_str());
    let is_cursor =
        page.tree_focus.is_focused(window) && cursor.as_deref() == Some(row.path.as_str());
    let hover = colors.hover;
    let entity = cx.entity();

    let chevron: AnyElement = match kind {
        TreeRowKind::Directory { expanded } => {
            let entity = entity.clone();
            let path = path.clone();
            // The chevron is its own hit area, and it stops propagation so one
            // press toggles exactly once.
            div()
                .id(SharedString::from(format!("repository-chevron-{path}")))
                .debug_selector({
                    let path = path.clone();
                    move || format!("repository-chevron-{path}")
                })
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .size(px(CHEVRON_SLOT))
                .rounded(radius)
                .cursor_pointer()
                .hover(|style| style.bg(colors.border))
                .child(
                    Icon::new(if expanded {
                        IconName::ChevronDown
                    } else {
                        IconName::ChevronRight
                    })
                    .size(IconSize::Xs)
                    .color(colors.fg_muted),
                )
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    let focus = entity.read(cx).tree_focus.clone();
                    window.focus(&focus, cx);
                    entity.update(cx, |page, cx| {
                        page.focus_row(&path, cx);
                        page.toggle_directory(&path, cx);
                    });
                })
                .into_any_element()
        }
        // Files leave the chevron slot empty so names line up under folders.
        _ => div().flex_none().w(px(CHEVRON_SLOT)).into_any_element(),
    };

    // A directory's own state: loading, proven empty, or a scoped failure.
    let state_element: Option<AnyElement> = match &state {
        RowState::Normal => None,
        RowState::Loading => Some(
            div()
                .debug_selector(|| "repository-row-loading".to_string())
                .flex_none()
                .child(crate::ui::compact_status::loading(
                    SharedString::from(format!("repository-row-loading-{path}")),
                    format!("Loading {name}…"),
                    cx,
                ))
                .into_any_element(),
        ),
        RowState::Empty => Some(
            div()
                .debug_selector(|| "repository-row-empty".to_string())
                .flex_none()
                .text_size(small)
                .text_color(colors.fg_subtle)
                .child("empty")
                .into_any_element(),
        ),
        RowState::Incomplete => Some(
            div()
                .id(SharedString::from(format!("repository-row-incomplete-{path}")))
                .debug_selector(|| "repository-row-incomplete".into())
                .aria_label("Incomplete directory listing")
                .tooltip(ui_tooltip(
                    "This directory listing is truncated or incomplete; it is not a complete empty directory.",
                ))
                .text_color(colors.warning)
                .flex_none()
                .child(Icon::new(IconName::TriangleAlert).size(IconSize::Xs))
                .into_any_element(),
        ),
        RowState::Failed(error) => {
            let entity = entity.clone();
            let path = path.clone();
            let retryable = error.retryable;
            let retry_path = path.clone();
            let label = format!("Failed to load {name}");
            Some(
                div()
                    .debug_selector(|| "repository-row-failed".to_string())
                    .flex_none()
                    .child(crate::ui::compact_status::failed(
                        SharedString::from(format!("repository-row-error-{path}")),
                        label,
                        error.title.clone(),
                        retryable.then_some(move |_: &mut gpui::Window, cx: &mut gpui::App| {
                            entity.update(cx, |page, cx| {
                                page.retry_directory(&retry_path, cx);
                            });
                        }),
                        None,
                        cx,
                    ))
                    .into_any_element(),
            )
        }
    };

    div()
        .id(SharedString::from(format!("repository-row-{path}")))
        .debug_selector(move || format!("repository-row-{debug_path}"))
        .tooltip(ui_tooltip(tooltip_path))
        .flex()
        .items_center()
        .gap_1p5()
        .flex_none()
        .w_full()
        // Let the uniform list measure a full text line at the current font scale.
        // A fixed 26px height clips the first label against the viewport mask.
        .min_h(px(TREE_ROW_HEIGHT))
        .pl(px(6.0 + INDENT * depth as f32))
        .pr_2()
        .rounded(radius)
        .text_size(small)
        .cursor_pointer()
        .border_1()
        .border_color(gpui::transparent_black())
        .when(is_selected, |row| row.bg(colors.active))
        .when(!is_selected, |row| {
            row.hover(move |style| style.bg(hover))
                .active(interaction::pressed_fill(cx))
        })
        // Keyboard focus is the shared ring, distinct from hover and selection.
        .when(is_cursor, |row| row.border_color(colors.focus))
        .child(chevron)
        .child(Icon::new(icon).size(IconSize::Xs).color(icon_color))
        .child(
            div()
                .debug_selector(move || format!("repository-row-label-{label_path}"))
                .min_w_0()
                .flex_1()
                .overflow_hidden()
                .child(Ellipsis::new(name)),
        )
        .children(state_element)
        .on_click(move |_, window, cx| {
            // One press acts once: a directory toggles, a file opens. The reader
            // keeps whatever it is showing when a directory is toggled.
            let focus = entity.read(cx).tree_focus.clone();
            window.focus(&focus, cx);
            entity.update(cx, |page, cx| {
                page.focus_row(&path, cx);
                match kind {
                    TreeRowKind::Directory { .. } => page.toggle_directory(&path, cx),
                    _ => page.select_file(&path, cx),
                }
            });
        })
        .into_any_element()
}

/// The right column: the current path, a "back to README" entry when it is
/// useful, and the reader or an honest status.
fn reader_column(page: &RepositoryPage, cx: &mut Context<RepositoryPage>) -> AnyElement {
    let theme = cx.theme();
    let colors = theme.colors.clone();
    let small = theme.text_size(TextSize::Xs);
    let path = page.current_path().map(str::to_string);
    let entity = cx.entity();
    let header = code_header(cx)
        .debug_selector(|| "repository-reader-header".to_string())
        .px_4()
        .child(
            div().flex_none().child(
                Icon::new(match page.selection() {
                    Selection::Readme => IconName::BookOpen,
                    Selection::File(_) => IconName::FileText,
                })
                .size(IconSize::Xs)
                .color(colors.fg_subtle),
            ),
        )
        .child(
            div()
                .id("repository-selected-path")
                .tooltip(ui_tooltip(
                    path.clone().unwrap_or_else(|| "No file selected".into()),
                ))
                .debug_selector(|| "repository-selected-path".to_string())
                .flex_1()
                .min_w_0()
                .text_size(small)
                .text_color(colors.fg_muted)
                .child(match path {
                    Some(path) => Ellipsis::new(path).into_any_element(),
                    None => div().child("No file selected").into_any_element(),
                }),
        )
        // Only when a usable README exists and a different file is shown.
        .children(page.can_return_to_readme().then(|| {
            div()
                .debug_selector(|| "repository-back-to-readme".into())
                .flex()
                .min_w_0()
                .flex_shrink_0()
                .max_w_full()
                .child(
                    Button::new("repository-back-to-readme", "Back to README")
                        .variant(ButtonVariant::Ghost)
                        .size(ControlSize::Sm)
                        .on_click(move |_, _, cx| {
                            entity.update(cx, |page, cx| page.show_readme(cx));
                        }),
                )
        }));
    let body: AnyElement = match (page.reader_status().clone(), page.reader()) {
        (ReaderStatus::Showing, Some(reader)) => reader.clone().into_any_element(),
        (status, _) => match status {
            ReaderStatus::Loading => loading_panel(cx),
            ReaderStatus::NoReadme => no_readme_panel(cx),
            ReaderStatus::ReadmeUncertain => readme_uncertain_panel(cx),
            ReaderStatus::ReadmeUnavailable(error) => {
                failure_panel("repository-readme-error", &error, true, true, cx)
            }
            ReaderStatus::ContentFailed(error) => {
                failure_panel("repository-content-error", &error, true, true, cx)
            }
            ReaderStatus::SelectionUnavailable { reason } => plain_panel(
                "repository-selection-unavailable",
                "Nothing to show",
                &reason,
                cx,
            ),
            ReaderStatus::Showing => loading_panel(cx),
        },
    };
    div()
        .debug_selector(|| "repository-reader-column".to_string())
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .h_full()
        .child(header)
        .child(
            // `min_w_0` + hidden overflow is what lets the reader's own content
            // wrap inside this column instead of widening the page; the reader
            // keeps its own scrolling and never gets a second scroll surface.
            div()
                .debug_selector(|| "repository-reader-body".to_string())
                .flex_1()
                .min_h_0()
                .min_w_0()
                .w_full()
                .overflow_hidden()
                .child(body),
        )
        .into_any_element()
}

fn loading_panel(cx: &App) -> AnyElement {
    let colors = &cx.theme().colors;
    div()
        .debug_selector(|| "repository-loading".to_string())
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap_2()
        .size_full()
        .text_color(colors.fg_subtle)
        .child(crate::ui::compact_status::loading(
            "repository-reader-loading",
            "Loading file…",
            cx,
        ))
        .into_any_element()
}

/// A restrained true-empty reader: the tree beside it stays usable.
fn no_readme_panel(cx: &App) -> AnyElement {
    plain_panel(
        "repository-no-readme",
        "No README",
        "This commit has no README. Pick a file from the tree to read it; nothing is generated in its place.",
        cx,
    )
}

fn readme_uncertain_panel(cx: &mut Context<RepositoryPage>) -> AnyElement {
    let owner = cx.weak_entity();
    div().debug_selector(||"repository-readme-uncertain".into())
        .flex().flex_col().items_center().justify_center().gap_2().px_8().size_full()
        .child("README not confirmed")
        .child(div().text_color(cx.theme().colors.fg_muted).text_center()
            .child("The README may be absent or not visible to this account. You can browse files or retry discovery."))
        .child(div().debug_selector(||"repository-retry-readme-discovery".into())
            .child(Button::new("repository-retry-readme-discovery","Retry README")
                .size(ControlSize::Sm)
                .on_click(move |_,_,cx| {let _=owner.update(cx,|page,cx|page.retry_readme(cx));})))
        .into_any_element()
}

fn plain_panel(id: &'static str, title: &str, detail: &str, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let colors = &theme.colors;
    div()
        .debug_selector(move || id.to_string())
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap_2()
        .size_full()
        .px_8()
        .text_center()
        .child(
            div()
                .min_w_0()
                .text_size(theme.text_size(TextSize::Base))
                .text_color(colors.fg)
                .child(title.to_string()),
        )
        .child(
            div()
                .min_w_0()
                .max_w(px(560.0))
                .text_size(theme.text_size(TextSize::Sm))
                .text_color(colors.fg_muted)
                .child(detail.to_string()),
        )
        .into_any_element()
}

/// A failure with its reason and, when it could help, one explicit retry that
/// re-runs only this resource.
fn failure_panel(
    id: &'static str,
    error: &PageError,
    active: bool,
    scoped_retry: bool,
    cx: &mut Context<RepositoryPage>,
) -> AnyElement {
    let theme = cx.theme();
    let colors = theme.colors.clone();
    let base = theme.text_size(TextSize::Base);
    let small = theme.text_size(TextSize::Sm);
    let entity = cx.entity();
    let retryable = error.retryable;
    let label = if active { "Retry" } else { "Activate" };
    let detail = error.detail.clone();
    let title = error.title.clone();
    let muted = colors.fg_muted;
    div()
        .debug_selector(move || id.to_string())
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap_2()
        .size_full()
        .px_8()
        .text_center()
        .child(
            div()
                .min_w_0()
                .text_size(base)
                .text_color(colors.fg)
                .child(title),
        )
        .children(detail.map(|detail| {
            div()
                .min_w_0()
                .max_w(px(560.0))
                .text_size(small)
                .text_color(muted)
                .child(detail)
        }))
        .when(retryable, |panel| {
            panel.child(
                Button::new("repository-retry", label)
                    .variant(ButtonVariant::Secondary)
                    .size(ControlSize::Sm)
                    .on_click(move |_, _, cx| {
                        entity.update(cx, |page, cx| {
                            if scoped_retry {
                                page.retry_reader(cx)
                            } else {
                                page.retry(cx)
                            }
                        });
                    }),
            )
        })
        .into_any_element()
}

#[cfg(test)]
mod header_tests {
    use super::code_header;
    use ely_core::theme::ActiveTheme;
    use gpui::{Background, Styled, TestAppContext};

    #[gpui::test]
    fn code_header_is_one_step_darker_than_page_in_dark_and_light(cx: &mut TestAppContext) {
        cx.update(ely_core::init_for_tests);
        for mode in [ely_core::theme::Mode::Dark, ely_core::theme::Mode::Light] {
            cx.update(|cx| {
                ely_core::theme::Theme::set_mode_now(mode, cx);
                let expected = cx.theme().colors.bg;
                let page_bg = cx.theme().colors.surface;
                assert_ne!(expected, page_bg);
                let mut header = code_header(cx);
                assert_eq!(
                    header
                        .style()
                        .background
                        .as_ref()
                        .and_then(|fill| fill.color()),
                    Some(Background::from(expected))
                );
            });
        }
    }
}
