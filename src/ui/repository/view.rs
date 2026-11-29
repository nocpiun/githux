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
use crate::domain::repo::RepoVisibility;
use crate::domain::repository::Completeness;
use crate::ui::{badge::Badge, interaction, scroll};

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
    let tabs = tab_strip(page, cx);
    let browsing = page.selected_branch().is_some();
    let body: AnyElement = match page.tab() {
        RepositoryTab::Issues => page.render_issues(window, cx),
        RepositoryTab::PullRequests => page.render_pulls(window, cx),
        RepositoryTab::Code => {
            let content = match page.error().cloned() {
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
            };
            if browsing {
                // The branch selector scopes exactly this content, so it lives in a Code toolbar
                // instead of the tab strip: it is absent on every other tab and cannot wrap under
                // the tabs and cut through their underline at narrow widths.
                div()
                    .debug_selector(|| "repository-code".to_string())
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .w_full()
                    .child(code_toolbar(page, cx))
                    .child(content)
                    .into_any_element()
            } else {
                content
            }
        }
        _ => div()
            .debug_selector(|| "repository-tab-empty".to_string())
            .flex_1()
            .min_h_0()
            .w_full()
            .into_any_element(),
    };
    div()
        .id("repository-page-root")
        .debug_selector(|| "repository-page-root".to_string())
        .flex()
        .flex_col()
        .size_full()
        .min_h_0()
        .bg(background)
        .text_color(foreground)
        .text_size(text_size)
        .child(header)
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
        .children(description);
    let cached = cached_marker(page, cx);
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
        .child(cached)
        .child(actions)
        .into_any_element()
}

/// A failed summary request retaining a usable observation. Cache previews are silent.
fn cached_marker(page: &RepositoryPage, cx: &mut Context<RepositoryPage>) -> AnyElement {
    if !page.cache_failures[0] || page.details().is_none() {
        return div().into_any_element();
    }
    // Only sources that really came from the cache contribute their age; a page
    // whose summary is fresh but whose branch list or revision fell back to a
    // snapshot must not claim it was cached "just now". With several cached
    // sources the oldest one is reported.
    let synced = page
        .details_provenance()
        .map(|p| p.verified_at_ms)
        .map(super::format_sync_age)
        .unwrap_or_else(|| "an earlier sync".to_string());
    let theme = cx.theme();
    let colors = theme.colors.clone();
    let entity = cx.weak_entity();
    div()
        .debug_selector(|| "repository-cached-snapshot".to_string())
        .flex()
        .flex_none()
        .items_center()
        .gap_2()
        .child(
            div()
                .id("repository-cached-badge")
                .debug_selector(|| "repository-cached-badge".to_string())
                .tooltip(ui_tooltip(format!(
                    "Showing a cached snapshot from {synced}. Not a live GitHub read."
                )))
                .child(Badge::new("Cached").tone(Tone::Warning).outline()),
        )
        .child(
            // A plain bordered control rather than a nested Button: the whole
            // element is the single hit target, so the debug selector and the
            // click cannot land on different boxes.
            div()
                .id("repository-refresh")
                .debug_selector(|| "repository-refresh".to_string())
                .role(gpui::Role::Button)
                .aria_label("Refresh")
                .tab_index(0)
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .h(theme.control_height(ControlSize::Sm))
                .px(theme.control_padding(ControlSize::Sm))
                .rounded(theme.radius(Radius::Sm))
                .border_1()
                .border_color(colors.border_strong)
                .bg(colors.surface)
                .text_size(theme.text_size(TextSize::Xs))
                .text_color(colors.fg)
                .cursor_pointer()
                .hover(|style| style.bg(colors.hover))
                .on_key_down({
                    let entity = entity.clone();
                    move |event: &gpui::KeyDownEvent, _, cx| {
                        if !event.is_held
                            && !event.keystroke.modifiers.modified()
                            && matches!(event.keystroke.key.as_str(), "enter" | "space")
                        {
                            cx.stop_propagation();
                            let _ = entity.update(cx, |page, cx| page.refresh_repository(cx));
                        }
                    }
                })
                .on_click(move |_, _, cx| {
                    let _ = entity.update(cx, |page, cx| page.refresh_repository(cx));
                })
                .child("Refresh"),
        )
        .into_any_element()
}

/// Failure status for independently retained branch-list or fixed-code observations.
fn cached_region(
    _page: &RepositoryPage,
    scope: usize,
    selector: &'static str,
    cx: &mut Context<RepositoryPage>,
) -> AnyElement {
    let owner = cx.weak_entity();
    let retry = if scope == 1 {
        "repository-refresh-branches"
    } else {
        "repository-refresh-code"
    };
    div()
        .debug_selector(move || selector.into())
        .flex()
        .items_center()
        .gap_2()
        .child(Badge::new("Cached").outline())
        .child(crate::ui::compact_status::failed(
            retry,
            "Refresh",
            "Refresh failed; showing cached data",
            Some(move |_: &mut Window, cx: &mut App| {
                let _ = owner.update(cx, |page, cx| {
                    if scope == 1 {
                        page.retry_branches(cx);
                    } else {
                        page.retry_code_snapshot(cx);
                    }
                });
            }),
            Some(retry),
            cx,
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
            (!page.cache_failures[0] || page.details().is_none()).then(|| {
                div()
                    .debug_selector(|| "repository-refresh-all".into())
                    .child(
                        IconButton::new("repository-refresh-all", IconName::RotateCw)
                            .tooltip("Refresh repository")
                            .size(ControlSize::Sm)
                            .on_click({
                                let owner = cx.weak_entity();
                                move |_, _, cx| {
                                    let _ =
                                        owner.update(cx, |page, cx| page.refresh_repository(cx));
                                }
                            }),
                    )
            }),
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

/// Branch selection belongs to the Code content it scopes, not to every tab's
/// header. Keeping it out of the tab strip also keeps that strip single-line at
/// narrow widths, so the active tab's underline never wraps through the header.
fn code_toolbar(page: &RepositoryPage, cx: &mut Context<RepositoryPage>) -> AnyElement {
    div()
        .debug_selector(|| "repository-code-toolbar".to_string())
        .flex()
        .items_center()
        .gap_2()
        .flex_none()
        .w_full()
        .min_w_0()
        .px_5()
        .pb_2()
        .child(branch_picker(page, cx))
        .into_any_element()
}

/// The branch picker, plus an honest line about incomplete branch listings.
fn branch_picker(page: &RepositoryPage, cx: &mut Context<RepositoryPage>) -> AnyElement {
    let theme = cx.theme();
    let colors = theme.colors.clone();
    let small = theme.text_size(TextSize::Xs);
    let Some(branches) = page.branches() else {
        let retry = cx.weak_entity();
        let error = page.branches_error().cloned();
        let loading = page.branches_loading;
        let retry = (!loading).then_some(move |_: &mut gpui::Window, cx: &mut gpui::App| {
            let _ = retry.update(cx, |page, cx| page.retry_branches(cx));
        });
        return div()
            .debug_selector(|| "repository-branch-unavailable".to_string())
            .flex()
            .items_center()
            .gap_1()
            .flex_none()
            .w(px(220.0))
            .text_size(small)
            .text_color(colors.fg_subtle)
            .children(page.selected_branch().map(|branch| {
                div()
                    .debug_selector(|| "repository-branch-fallback".to_string())
                    .child(format!("branch {branch}"))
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
            .into_any_element();
    };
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
    let note = incompleteness_note(&branches.completeness).map(|reason| {
        div()
            .debug_selector(|| "repository-branches-incomplete".to_string())
            .text_size(small)
            .text_color(colors.warning)
            .child(format!(
                "Incomplete branch list ({} shown): {reason}. This is not the full set.",
                branches.branches.len()
            ))
    });
    let select: AnyElement = if choices.is_empty() {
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
    div()
        .id("repository-branch-container")
        .tooltip(ui_tooltip(
            page.selected_branch().unwrap_or("Branch").to_string(),
        ))
        .debug_selector(|| "repository-branch".to_string())
        .flex()
        .flex_col()
        .items_start()
        .gap_1()
        .flex_none()
        .w(px(220.0))
        .child(select)
        .children(note)
        .when(page.cache_failures[1], |row| {
            row.child(cached_region(page, 1, "repository-branches-cached", cx))
        })
        .into_any_element()
}

/// The in-page content tabs. Only Code has content this round; the rest keep
/// the confirmed names and draw nothing inside.
fn tab_strip(page: &RepositoryPage, cx: &mut Context<RepositoryPage>) -> AnyElement {
    let theme = cx.theme();
    let colors = theme.colors.clone();
    let border = colors.border;
    let small = theme.text_size(TextSize::Sm);
    let active = page.tab();
    // The branch selector is not part of the tab strip: only Code is branch-scoped and it draws
    // its own toolbar inside the Code content. The strip therefore no longer needs a picker slot.
    // The band is the shared strip presentation: the selected tab only supplies its measured
    // bounds, so a change moves and resizes one object instead of swapping two.
    let active_index = RepositoryTab::ALL
        .iter()
        .position(|tab| *tab == active)
        .unwrap_or(0);
    let band = page.tab_underline.layer(
        active_index,
        colors.accent,
        cx.theme().reduced_motion || cx.reduce_motion(),
        page.now_ms(),
    );
    let tabs: Vec<AnyElement> = RepositoryTab::ALL
        .iter()
        .enumerate()
        .map(|(index, &tab)| {
            let entity = cx.entity().downgrade();
            let is_active = tab == active;
            let fg = if is_active {
                colors.fg
            } else {
                colors.fg_muted
            };
            div()
                .id(SharedString::from(format!("repository-tab-{}", tab.id())))
                .debug_selector(move || format!("repository-tab-{}", tab.id()))
                .relative()
                .flex()
                .items_center()
                .gap_1p5()
                .flex_shrink(1.0)
                .min_w_0()
                .px_2()
                .py_2()
                .cursor_pointer()
                .text_size(small)
                .text_color(fg)
                .hover(|style| style.text_color(colors.fg))
                .child(Icon::new(tab.icon()).size(IconSize::Xs).color(fg))
                // Width is the active-weight width in both states, so selecting a tab moves no
                // neighbour and the shared band measures one stable box. The label truncates
                // instead of wrapping the strip when the window is too narrow for every tab.
                .child(crate::ui::tab_underline::TabUnderline::fitted_label(
                    tab.label(),
                    is_active,
                ))
                .children(
                    match tab {
                        RepositoryTab::Issues => page
                            .extras
                            .counts
                            .as_ref()
                            .and_then(|c| c.issues.as_ref().ok()),
                        RepositoryTab::PullRequests => page
                            .extras
                            .counts
                            .as_ref()
                            .and_then(|c| c.pull_requests.as_ref().ok()),
                        _ => None,
                    }
                    .map(|count| {
                        div()
                            .debug_selector(move || format!("repository-badge-{}", tab.id()))
                            .child(Badge::new(count.to_string()))
                    }),
                )
                // Invisible measurement only: it registers no hitbox, so the tab's cursor,
                // hover, focus ring and click target are unchanged.
                .child(page.tab_underline.probe(index))
                .on_click(move |_, _, cx| {
                    // A weak entity may already be released; nothing is left to notify.
                    let _ = entity.update(cx, |page, cx| page.select_tab(tab, cx));
                })
                .into_any_element()
        })
        .collect();
    div()
        .debug_selector(|| "repository-tabs".to_string())
        .flex()
        .items_center()
        .gap_2()
        .flex_none()
        .w_full()
        .min_w_0()
        .px_5()
        .border_b_1()
        .border_color(border)
        .child(
            // One line, no wrapping: the shared band sits on the selected tab's
            // own bottom edge, which is also this strip's border. A wrapped strip
            // would draw that underline between two tab rows instead.
            div()
                .relative()
                .flex()
                .items_center()
                .flex_1()
                .min_w_0()
                .gap_2()
                .children(tabs)
                .child(band),
        )
        .into_any_element()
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
