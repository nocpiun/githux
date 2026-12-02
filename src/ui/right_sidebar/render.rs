//! Rendering, keyboard navigation, and mirrored left-edge resize handle for the right workspace
//! sidebar.

use std::collections::HashSet;

use ely_core::{
    primitives::{Icon, IconName},
    theme::{ActiveTheme, IconSize, Radius, TextSize},
    typography::Ellipsis,
};
use gpui::{
    AnyElement, Axis, CursorStyle, ElementId, FocusHandle, FontWeight, InteractiveElement,
    IntoElement, KeyDownEvent, MouseButton, ParentElement, Rems, Role, StatefulInteractiveElement,
    Styled, Window, canvas, div, prelude::*, px,
};

use crate::{
    ui::{
        geometry::{
            ISLAND_INSET, RIGHT_SIDEBAR_CHILD_INDENT, RIGHT_SIDEBAR_HEADER_HEIGHT,
            RIGHT_SIDEBAR_PADDING, RIGHT_SIDEBAR_RESIZE_HIT_WIDTH, RIGHT_SIDEBAR_ROW_HEIGHT,
            RIGHT_SIDEBAR_SASH_WIDTH, SIDEBAR_INDICATOR_HEIGHT_RATIO, SIDEBAR_INDICATOR_MAX_HEIGHT,
            SIDEBAR_INDICATOR_MIN_HEIGHT, SIDEBAR_INDICATOR_RADIUS, SIDEBAR_INDICATOR_WIDTH,
            TAB_CLOSE_SIZE,
        },
        interaction, scroll, tabs,
        tooltip::ui_tooltip,
    },
    workspace::{
        Route, TabId,
        tree::{RepoGroupKey, TreeNode, project_workspace_tree},
    },
};

use super::{
    RightSidebarDrag,
    active::{LayerStyle, RowSelection},
};

/// Stable key for a focusable row in the right workspace tree.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum RowFocusKey {
    /// A row backed by a real workspace tab (standalone page, repo tab, or Issue/PR child).
    Tab(TabId),
    /// A repository group row whose repository itself is not currently open as a tab.
    GroupOnly(RepoGroupKey),
}

const TREE_ROW_GAP: f32 = 2.0;

#[derive(Clone)]
struct VisibleRow {
    focus_key: RowFocusKey,
    tab_id: Option<TabId>,
    group_key: Option<RepoGroupKey>,
    parent_group: Option<RepoGroupKey>,
    has_children: bool,
    collapsed: bool,
}

impl crate::ui::Shell {
    /// Ensures every visible row in the right workspace tree has a stable tab-stoppable focus
    /// handle and prunes handles for rows that no longer exist.
    fn sync_right_sidebar_row_focus(&mut self, rows: &[VisibleRow], cx: &mut gpui::Context<Self>) {
        let live: HashSet<RowFocusKey> = rows.iter().map(|r| r.focus_key.clone()).collect();
        self.right_sidebar_row_focus
            .retain(|key, _| live.contains(key));
        for row in rows {
            self.right_sidebar_row_focus
                .entry(row.focus_key.clone())
                .or_insert_with(|| cx.focus_handle().tab_stop(true));
        }
    }

    /// Scrolls the right sidebar tree viewport minimally so the row at `row_index` is visible.
    fn reveal_right_tree_row(&self, row_index: usize) -> bool {
        let viewport: f32 = self.right_sidebar_scroll.bounds().size.height.into();
        if viewport <= 0.0 {
            return false;
        }
        let step = RIGHT_SIDEBAR_ROW_HEIGHT + TREE_ROW_GAP;
        let top = row_index as f32 * step;
        let bottom = top + RIGHT_SIDEBAR_ROW_HEIGHT;
        let offset: f32 = self.right_sidebar_scroll.offset().y.into();
        let visible_top = -offset;
        let visible_bottom = visible_top + viewport;
        let target = if top < visible_top {
            -top
        } else if bottom > visible_bottom {
            -(bottom - viewport)
        } else {
            return true;
        };
        let y = target.min(0.0);
        self.right_sidebar_smooth
            .set_offset(gpui::point(gpui::Pixels::ZERO, px(y)));
        true
    }

    /// Renders the right workspace sidebar and its mirrored left-edge resize handle when open or
    /// animating. Returns `None` when completely closed (zero width, no divider, no sash, no
    /// hidden hit/focus targets).
    pub(crate) fn right_sidebar_elements(
        &mut self,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) -> Option<(AnyElement, Option<AnyElement>)> {
        if !self.right_sidebar.is_rendered() {
            self.right_sidebar_resize_band = None;
            return None;
        }

        let account = self.account_state.active.clone();
        let active_id = self.workspace.active_id();
        let active_route = self.workspace.route().clone();
        self.right_sidebar
            .sync_active_tab(&account, active_id, &active_route);

        let tree = project_workspace_tree(self.workspace.sessions());
        let live_groups: Vec<RepoGroupKey> = tree
            .iter()
            .filter_map(|node| match node {
                TreeNode::RepoGroup(group) => Some(group.key.clone()),
                TreeNode::Standalone(_) => None,
            })
            .collect();
        self.right_sidebar
            .prune_collapsed_groups(&account, &live_groups);

        // Build flattened visible row list for keyboard navigation and reveal indexing.
        let mut visible_rows: Vec<VisibleRow> = Vec::new();
        for node in &tree {
            match node {
                TreeNode::Standalone(id) => {
                    visible_rows.push(VisibleRow {
                        focus_key: RowFocusKey::Tab(*id),
                        tab_id: Some(*id),
                        group_key: None,
                        parent_group: None,
                        has_children: false,
                        collapsed: false,
                    });
                }
                TreeNode::RepoGroup(group) => {
                    let collapsed = self.right_sidebar.is_group_collapsed(&account, &group.key);
                    let focus_key = group
                        .repo_tab
                        .map(RowFocusKey::Tab)
                        .unwrap_or_else(|| RowFocusKey::GroupOnly(group.key.clone()));
                    visible_rows.push(VisibleRow {
                        focus_key,
                        tab_id: group.repo_tab,
                        group_key: Some(group.key.clone()),
                        parent_group: None,
                        has_children: !group.children.is_empty(),
                        collapsed,
                    });
                    if !collapsed {
                        for &child_id in &group.children {
                            visible_rows.push(VisibleRow {
                                focus_key: RowFocusKey::Tab(child_id),
                                tab_id: Some(child_id),
                                group_key: None,
                                parent_group: Some(group.key.clone()),
                                has_children: false,
                                collapsed: false,
                            });
                        }
                    }
                }
            }
        }

        self.sync_right_sidebar_row_focus(&visible_rows, cx);

        // Reveal a row when keyboard focus (e.g. Tab/Shift+Tab) lands on a new tree row.
        let focused_entry = visible_rows.iter().enumerate().find(|(_, row)| {
            self.right_sidebar_row_focus
                .get(&row.focus_key)
                .is_some_and(|handle| handle.is_focused(window))
        });
        let focused_key = focused_entry.map(|(_, row)| row.focus_key.clone());
        if focused_key != self.right_sidebar_focused_row {
            if let Some((index, row)) = focused_entry {
                if self.reveal_right_tree_row(index) {
                    self.right_sidebar_focused_row = Some(row.focus_key.clone());
                    // Explicit keyboard focus reveal supersedes any stale pending active-tab reveal.
                    self.right_sidebar.pending_reveal = None;
                } else {
                    window.request_animation_frame();
                }
            } else {
                self.right_sidebar_focused_row = None;
            }
        }

        // Apply one-shot reveal when the active tab changed.
        if let Some(reveal_id) = self.right_sidebar.pending_reveal {
            if let Some(index) = visible_rows
                .iter()
                .position(|row| row.tab_id == Some(reveal_id))
            {
                if self.reveal_right_tree_row(index) {
                    self.right_sidebar.pending_reveal = None;
                } else {
                    window.request_animation_frame();
                }
            } else {
                // Active tab is inside a manually collapsed group; nothing to reveal.
                self.right_sidebar.pending_reveal = None;
            }
        }

        let frame_width = self.right_sidebar.frame_width;
        let sash_opacity = self.right_sidebar.sash();

        let theme = cx.theme();
        let colors = theme.colors.clone();
        let radius_md = theme.radius(Radius::Md);
        let radius_sm = theme.radius(Radius::Sm);
        let text_sm = theme.text_size(TextSize::Sm);
        let text_xs = theme.text_size(TextSize::Xs);
        let reduced = theme.reduced_motion || cx.reduce_motion();
        let now_ms = self.tab_now_ms();

        // Only measure active row if the active tab is actually visible in the tree.
        let visible_active = visible_rows
            .iter()
            .any(|row| row.tab_id == Some(active_id))
            .then_some(active_id);
        let measurements = self.right_sidebar_active.measure(visible_active);

        let indicator_height = (RIGHT_SIDEBAR_ROW_HEIGHT * SIDEBAR_INDICATOR_HEIGHT_RATIO)
            .clamp(SIDEBAR_INDICATOR_MIN_HEIGHT, SIDEBAR_INDICATOR_MAX_HEIGHT)
            .min(RIGHT_SIDEBAR_ROW_HEIGHT - 4.0);

        let mut row_elements: Vec<AnyElement> = Vec::with_capacity(visible_rows.len());
        let mut flat_index = 0usize;

        for node in &tree {
            match node {
                TreeNode::Standalone(id) => {
                    let row_idx = flat_index;
                    flat_index += 1;
                    let Some(session) = self.workspace.session(*id) else {
                        continue;
                    };
                    let route = session.route();
                    let label = route.title();
                    let description = route.tab_label(None).description;
                    let icon = tabs::route_icon(route);
                    let focus = self
                        .right_sidebar_row_focus
                        .get(&RowFocusKey::Tab(*id))
                        .cloned();
                    let row = self.render_tab_row(
                        *id,
                        row_idx,
                        &visible_rows,
                        &measurements,
                        RowVisual {
                            debug: format!("right-tree-tab-{}", id.get()),
                            label,
                            pinned_prefix: None,
                            description,
                            icon,
                            status: None,
                            indent: 0.0,
                            show_tree_guide: false,
                            indicator_height,
                            radius_md,
                            radius_sm,
                            text_sm,
                            focus,
                        },
                        cx,
                    );
                    row_elements.push(row);
                }
                TreeNode::RepoGroup(group) => {
                    let group_idx = flat_index;
                    flat_index += 1;
                    let collapsed = self.right_sidebar.is_group_collapsed(&account, &group.key);
                    let focus_key = group
                        .repo_tab
                        .map(RowFocusKey::Tab)
                        .unwrap_or_else(|| RowFocusKey::GroupOnly(group.key.clone()));
                    let focus = self.right_sidebar_row_focus.get(&focus_key).cloned();

                    let group_row = self.render_repo_group_row(
                        group,
                        collapsed,
                        group_idx,
                        &visible_rows,
                        &measurements,
                        indicator_height,
                        radius_md,
                        radius_sm,
                        text_sm,
                        focus,
                        cx,
                    );
                    row_elements.push(group_row);

                    if !collapsed {
                        for &child_id in &group.children {
                            let child_idx = flat_index;
                            flat_index += 1;
                            let Some(session) = self.workspace.session(child_id) else {
                                continue;
                            };
                            let route = session.route();
                            let item = self
                                .pages
                                .get(&child_id)
                                .and_then(|page| page.work_item(cx));
                            let known_title = item.as_ref().map(|(title, _)| (*title).to_string());
                            let description = route.tab_label(known_title.as_deref()).description;
                            let (pinned_prefix, label) = child_row_labels(route, known_title);
                            let icon = tabs::route_icon(route);
                            let status = item.map(|(_, status)| status);
                            let focus = self
                                .right_sidebar_row_focus
                                .get(&RowFocusKey::Tab(child_id))
                                .cloned();
                            let row = self.render_tab_row(
                                child_id,
                                child_idx,
                                &visible_rows,
                                &measurements,
                                RowVisual {
                                    debug: format!("right-tree-tab-{}", child_id.get()),
                                    label,
                                    pinned_prefix: Some(pinned_prefix),
                                    description,
                                    icon,
                                    status,
                                    indent: RIGHT_SIDEBAR_CHILD_INDENT,
                                    show_tree_guide: true,
                                    indicator_height,
                                    radius_md,
                                    radius_sm,
                                    text_sm,
                                    focus,
                                },
                                cx,
                            );
                            row_elements.push(row);
                        }
                    }
                }
            }
        }

        let active_layer = self.right_sidebar_active.layer(
            measurements,
            LayerStyle {
                scroll: self.right_sidebar_scroll.clone(),
                radius: radius_md.to_pixels(window.rem_size()),
                reduced,
                now: now_ms,
                color: colors.active,
            },
        );

        let bar_opacity = self.right_sidebar_bars.opacity(now_ms);
        let owner = cx.entity_id();
        let bar_entity = cx.entity();
        let on_bar_drag: scroll::OnDragging = std::rc::Rc::new(move |axis, dragging, _, cx| {
            bar_entity.update(cx, |shell, cx| {
                let reduced = cx.theme().reduced_motion || cx.reduce_motion();
                let now = shell.tab_now_ms();
                if shell.right_sidebar_bars.drag(
                    &shell.right_sidebar_smooth,
                    axis,
                    dragging,
                    now,
                    reduced,
                ) {
                    cx.notify();
                }
            });
        });
        let scrollbar = scroll::Bar {
            target: &self.right_sidebar_smooth,
            id: scroll::BarId {
                owner,
                name: "right-sidebar-scrollbar-y",
                axis: Axis::Vertical,
            },
            placement: scroll::Placement::overlay(4.0, 8.0),
            style: scroll::Style::DEFAULT,
            opacity: bar_opacity,
            on_drag: on_bar_drag,
        }
        .render(cx);

        // Icon-only view header: currently only the open-tabs tree view.
        let header = div()
            .debug_selector(|| "right-sidebar-header".to_string())
            .flex()
            .flex_row()
            .flex_none()
            .items_center()
            .h(px(RIGHT_SIDEBAR_HEADER_HEIGHT))
            .w_full()
            .px(px(RIGHT_SIDEBAR_PADDING))
            .border_b_1()
            .border_color(colors.border)
            .child(
                div()
                    .id("right-sidebar-view-tree")
                    .debug_selector(|| "right-sidebar-view-tree".to_string())
                    .role(Role::Tab)
                    .aria_selected(true)
                    .aria_label("Open tabs")
                    .tooltip(ui_tooltip("Open tabs"))
                    .relative()
                    .flex()
                    .items_center()
                    .justify_center()
                    .h_full()
                    .px(px(8.0))
                    .child(
                        Icon::new(IconName::Workflow)
                            .size(IconSize::Sm)
                            .color(colors.fg),
                    )
                    .child(
                        div()
                            .absolute()
                            .left(px(4.0))
                            .right(px(4.0))
                            .bottom_0()
                            .h(px(2.0))
                            .rounded_full()
                            .bg(colors.fg),
                    ),
            );

        let section_label = div()
            .debug_selector(|| "right-sidebar-section-label".to_string())
            .flex_none()
            .px(px(RIGHT_SIDEBAR_PADDING + 4.0))
            .pt(px(8.0))
            .pb(px(4.0))
            .text_size(text_xs)
            .font_weight(FontWeight::MEDIUM)
            .text_color(colors.fg_muted)
            .child("Open tabs");

        let tree_viewport = div()
            .id("right-sidebar-tree-viewport")
            .debug_selector(|| "right-sidebar-tree-viewport".to_string())
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .w_full()
            .on_hover(cx.listener(|shell, hovered: &bool, _, cx| {
                let reduced = cx.theme().reduced_motion || cx.reduce_motion();
                let now = shell.tab_now_ms();
                if shell.right_sidebar_bars.hover(*hovered, now, reduced) {
                    cx.notify();
                }
            }))
            .child(
                div()
                    .id("right-sidebar-tree")
                    .debug_selector(|| "right-sidebar-tree".to_string())
                    .role(Role::Tree)
                    .aria_label("Open tabs")
                    .relative()
                    .flex()
                    .flex_col()
                    .size_full()
                    .overflow_y_scroll()
                    .overflow_x_hidden()
                    .track_scroll(&self.right_sidebar_scroll)
                    .child(active_layer)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .w_full()
                            .gap(px(TREE_ROW_GAP))
                            .pb(px(8.0))
                            .children(row_elements),
                    ),
            )
            .child(scroll::wheel_overlay(
                "right-sidebar",
                Axis::Vertical,
                self.right_sidebar_smooth.clone(),
            ))
            .child(scrollbar);

        let panel = div()
            .flex_none()
            .id("right-sidebar-panel")
            .debug_selector(|| "right-sidebar".to_string())
            .track_focus(&self.right_sidebar_panel_focus)
            .flex()
            .flex_col()
            .w(px(frame_width))
            .h_full()
            .min_h_0()
            .overflow_hidden()
            .child(header)
            .child(section_label)
            .child(tree_viewport)
            .into_any_element();

        // Mirror the left sidebar's sash geometry against the island's right outer edge: the
        // 8px hit band starts flush with `island.right()` and extends into the gap/panel, and the
        // painted capsule sits at the band's left edge so left and right sash-to-island gaps match.
        if !self.right_sidebar.open || frame_width < RIGHT_SIDEBAR_RESIZE_HIT_WIDTH / 2.0 {
            self.right_sidebar_resize_band = None;
            return Some((panel, None));
        }
        let band_bounds = cx.entity();
        let drag_entity = cx.entity();
        let resize_handle = div()
            .id("right-sidebar-resize")
            .debug_selector(|| "right-sidebar-resize".to_string())
            .absolute()
            .top_0()
            .bottom(px(ISLAND_INSET))
            .right(px(
                frame_width + ISLAND_INSET - RIGHT_SIDEBAR_RESIZE_HIT_WIDTH
            ))
            .w(px(RIGHT_SIDEBAR_RESIZE_HIT_WIDTH))
            .cursor(CursorStyle::ResizeLeftRight)
            .child(
                div()
                    .debug_selector(|| "right-sidebar-sash".to_string())
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left_0()
                    .w(px(RIGHT_SIDEBAR_SASH_WIDTH))
                    .rounded(px(RIGHT_SIDEBAR_SASH_WIDTH / 2.0))
                    .bg(colors.fg_muted.opacity(sash_opacity)),
            )
            .child(
                canvas(
                    move |bounds, _, cx| {
                        band_bounds.update(cx, |shell, _| {
                            shell.right_sidebar_resize_band = Some(bounds);
                        });
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .on_hover(cx.listener(|shell, hovered, _, cx| {
                shell.right_sidebar.set_sash_hover(
                    *hovered,
                    cx.background_executor().now(),
                    cx.theme().reduced_motion || cx.reduce_motion(),
                );
                cx.notify();
            }))
            .on_drag(
                RightSidebarDrag {
                    owner: cx.entity_id(),
                    start_x: std::cell::Cell::new(window.mouse_position().x),
                },
                move |drag, _, window, cx| {
                    let press = f32::from(drag.start_x.get());
                    let pointer_now = f32::from(window.mouse_position().x);
                    let now = cx.background_executor().now();
                    let reduced = cx.theme().reduced_motion || cx.reduce_motion();
                    drag_entity.update(cx, |shell, cx| {
                        let panel_right = f32::from(window.viewport_size().width);
                        let available = shell.unpartitioned_island_inner_width(window);
                        shell
                            .right_sidebar
                            .begin_resize(press, panel_right, now, reduced);
                        shell.right_sidebar.resize_pointer_at(
                            pointer_now,
                            panel_right,
                            available,
                            true,
                            now,
                            reduced,
                        );
                        cx.notify();
                    });
                    cx.set_active_drag_cursor_style(CursorStyle::ResizeLeftRight, window);
                    window.prevent_default();
                    cx.new(|_| gpui::EmptyView)
                },
            )
            .into_any_element();

        Some((panel, Some(resize_handle)))
    }

    #[allow(clippy::too_many_arguments)]
    fn render_tab_row(
        &self,
        id: TabId,
        row_idx: usize,
        visible_rows: &[VisibleRow],
        measurements: &super::active::Measurements,
        visual: RowVisual,
        cx: &mut gpui::Context<Self>,
    ) -> AnyElement {
        let colors = cx.theme().colors.clone();
        let selection = RowSelection {
            motion: &self.right_sidebar_active,
            measurements,
            item: id,
        };
        let active = selection.active();
        let group_name: gpui::SharedString = format!("right-tree-row-{}", id.get()).into();
        let (fg, muted, hover, border) = (colors.fg, colors.fg_muted, colors.hover, colors.border);

        let icon = visual.status.as_ref().map_or_else(
            || {
                Icon::new(visual.icon)
                    .size(IconSize::Xs)
                    .color(if active { fg } else { muted })
                    .into_any_element()
            },
            |status| status.glyph(IconSize::Xs, &colors),
        );

        let label_el = if let Some(prefix) = visual.pinned_prefix {
            let has_title = !visual.label.is_empty();
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(4.0))
                .child(div().flex_none().whitespace_nowrap().child(prefix))
                .when(has_title, |row| {
                    row.child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_color(muted)
                            .child(Ellipsis::new(visual.label)),
                    )
                })
        } else {
            div().flex_1().min_w_0().child(Ellipsis::new(visual.label))
        };

        let close_label = format!("Close {}", visual.description);
        let debug = visual.debug;
        let select_entity = cx.entity();
        let close_entity = cx.entity();
        let middle_close_entity = cx.entity();
        let key_rows = visible_rows.to_vec();
        let key_entity = cx.entity();

        let row_body = div()
            .id(ElementId::from(("right-tree-tab", id.get())))
            .debug_selector(move || debug.clone())
            .role(Role::TreeItem)
            .aria_selected(active)
            .aria_label(visual.description.clone())
            .group(group_name.clone())
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap(px(6.0))
            .h(px(RIGHT_SIDEBAR_ROW_HEIGHT))
            .pl(px(7.0 + visual.indent))
            .pr(px(3.0))
            .rounded(visual.radius_md)
            .border_1()
            .border_color(gpui::transparent_black())
            .text_size(visual.text_sm)
            .text_color(if active { fg } else { muted })
            .when(active, |row| row.font_weight(FontWeight::MEDIUM))
            .focus(interaction::focus_ring(cx))
            .cursor_pointer()
            .when_some(visual.focus, |row, handle| row.track_focus(&handle))
            .on_key_down(move |event: &KeyDownEvent, window, cx| {
                key_entity.update(cx, |shell, cx| {
                    shell.handle_right_tree_key(event, row_idx, &key_rows, window, cx);
                });
            })
            .on_aux_click(move |event, window, cx| {
                if event.is_middle_click() {
                    middle_close_entity.update(cx, |shell, cx| {
                        shell.close_tab(id, window, cx);
                    });
                }
            })
            .tooltip(ui_tooltip(visual.description))
            .child(
                div()
                    .debug_selector(move || format!("right-tree-tab-icon-{}", id.get()))
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .child(icon),
            )
            .child(label_el)
            .child(
                div()
                    .id(ElementId::from(("right-tree-close", id.get())))
                    .debug_selector(move || format!("right-tree-close-{}", id.get()))
                    .role(Role::Button)
                    .aria_label(close_label)
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(px(TAB_CLOSE_SIZE))
                    .rounded(visual.radius_sm)
                    .cursor_pointer()
                    .hover(move |style| style.bg(hover))
                    .when(!active, |button| {
                        button
                            .invisible()
                            .group_hover(group_name.clone(), |style| style.visible())
                    })
                    .on_mouse_down(MouseButton::Left, |_, window, cx| {
                        window.prevent_default();
                        cx.stop_propagation();
                    })
                    .on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        close_entity.update(cx, |shell, cx| shell.close_tab(id, window, cx));
                    })
                    .tooltip(ui_tooltip("Close tab"))
                    .child(Icon::new(IconName::X).size(IconSize::Xs).color(muted)),
            );

        let row_body = selection.with_hover(row_body, hover, fg);
        let row_body = selection.bind(row_body, move |window, cx| {
            select_entity.update(cx, |shell, cx| shell.activate_tab(id, window, cx));
        });

        div()
            .relative()
            .flex()
            .items_center()
            .w_full()
            .h(px(RIGHT_SIDEBAR_ROW_HEIGHT))
            .px(px(RIGHT_SIDEBAR_PADDING))
            .children(selection.probe())
            .when(visual.show_tree_guide, |wrapper| {
                wrapper.child(
                    div()
                        .absolute()
                        .left(px(RIGHT_SIDEBAR_PADDING + 14.0))
                        .top_0()
                        .bottom_0()
                        .w(px(1.0))
                        .bg(border),
                )
            })
            .when(active, |wrapper| {
                wrapper.child(
                    div()
                        .debug_selector(move || format!("right-tree-indicator-{}", id.get()))
                        .absolute()
                        .right_0()
                        .top(px(
                            (RIGHT_SIDEBAR_ROW_HEIGHT - visual.indicator_height) / 2.0
                        ))
                        .w(px(SIDEBAR_INDICATOR_WIDTH))
                        .h(px(visual.indicator_height))
                        .rounded_tl(px(SIDEBAR_INDICATOR_RADIUS))
                        .rounded_bl(px(SIDEBAR_INDICATOR_RADIUS))
                        .bg(fg),
                )
            })
            .child(row_body)
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn render_repo_group_row(
        &self,
        group: &crate::workspace::tree::RepoGroup,
        collapsed: bool,
        row_idx: usize,
        visible_rows: &[VisibleRow],
        measurements: &super::active::Measurements,
        indicator_height: f32,
        radius_md: Rems,
        radius_sm: Rems,
        text_sm: Rems,
        focus: Option<FocusHandle>,
        cx: &mut gpui::Context<Self>,
    ) -> AnyElement {
        let colors = cx.theme().colors.clone();
        let (fg, muted, hover) = (colors.fg, colors.fg_muted, colors.hover);
        let has_children = !group.children.is_empty();
        let group_key = group.key.clone();
        let group_slug = format!("{}/{}", group.key.namespace, group.key.name);
        let group_slug_debug = group_slug.clone();
        let icon_slug = group_slug.clone();
        let chevron_slug = group_slug.clone();
        let label_text = group.label.clone();
        let tooltip_text = format!("Repository · {}", group.label);

        let chevron = has_children.then(|| {
            let toggle_key = group_key.clone();
            let toggle_entity = cx.entity();
            let chevron_label = if collapsed {
                format!("Expand {}", group.label)
            } else {
                format!("Collapse {}", group.label)
            };
            div()
                .id(ElementId::Name(
                    format!("right-tree-chevron-{chevron_slug}").into(),
                ))
                .debug_selector(move || format!("right-tree-chevron-{chevron_slug}"))
                .role(Role::Button)
                .aria_label(chevron_label)
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(16.0))
                .rounded(radius_sm)
                .cursor_pointer()
                .hover(move |style| style.bg(hover))
                .on_mouse_down(MouseButton::Left, |_, window, cx| {
                    window.prevent_default();
                    cx.stop_propagation();
                })
                .on_click(move |_, _window, cx| {
                    cx.stop_propagation();
                    toggle_entity.update(cx, |shell, cx| {
                        let account = shell.account_state.active.clone();
                        shell
                            .right_sidebar
                            .toggle_group_collapsed(&account, toggle_key.clone());
                        shell.right_sidebar_active.reset();
                        cx.notify();
                    });
                })
                .child(
                    Icon::new(if collapsed {
                        IconName::ChevronRight
                    } else {
                        IconName::ChevronDown
                    })
                    .size(IconSize::Xs)
                    .color(muted),
                )
                .into_any_element()
        });

        let (row_gap, row_pl) = if has_children {
            (px(5.0), px(3.0))
        } else {
            // Empty repo leaves omit the disclosure slot and match top-level standalone rows
            // (such as Settings) so their icons share one vertical axis.
            (px(6.0), px(7.0))
        };

        let key_rows = visible_rows.to_vec();
        let key_entity = cx.entity();

        if let Some(repo_tab_id) = group.repo_tab {
            let selection = RowSelection {
                motion: &self.right_sidebar_active,
                measurements,
                item: repo_tab_id,
            };
            let active = selection.active();
            let group_name: gpui::SharedString =
                format!("right-tree-repo-{}", repo_tab_id.get()).into();
            let close_label = format!("Close {tooltip_text}");
            let select_entity = cx.entity();
            let close_entity = cx.entity();
            let middle_close_entity = cx.entity();

            let row_body = div()
                .id(ElementId::from(("right-tree-tab", repo_tab_id.get())))
                .debug_selector(move || format!("right-tree-group-{group_slug_debug}"))
                .role(Role::TreeItem)
                .aria_selected(active)
                .aria_label(tooltip_text.clone())
                .group(group_name.clone())
                .flex()
                .flex_1()
                .min_w_0()
                .items_center()
                .gap(row_gap)
                .h(px(RIGHT_SIDEBAR_ROW_HEIGHT))
                .pl(row_pl)
                .pr(px(3.0))
                .rounded(radius_md)
                .border_1()
                .border_color(gpui::transparent_black())
                .text_size(text_sm)
                .text_color(if active { fg } else { muted })
                .font_weight(FontWeight::MEDIUM)
                .focus(interaction::focus_ring(cx))
                .cursor_pointer()
                .when_some(focus, |row, handle| row.track_focus(&handle))
                .on_key_down(move |event: &KeyDownEvent, window, cx| {
                    key_entity.update(cx, |shell, cx| {
                        shell.handle_right_tree_key(event, row_idx, &key_rows, window, cx);
                    });
                })
                .on_aux_click(move |event, window, cx| {
                    if event.is_middle_click() {
                        middle_close_entity.update(cx, |shell, cx| {
                            shell.close_tab(repo_tab_id, window, cx);
                        });
                    }
                })
                .tooltip(ui_tooltip(tooltip_text))
                .children(chevron)
                .child(
                    div()
                        .debug_selector(move || format!("right-tree-group-icon-{icon_slug}"))
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .child(
                            Icon::new(IconName::Folder)
                                .size(IconSize::Xs)
                                .color(if active { fg } else { muted }),
                        ),
                )
                .child(div().flex_1().min_w_0().child(Ellipsis::new(label_text)))
                .child(
                    div()
                        .id(ElementId::from(("right-tree-close", repo_tab_id.get())))
                        .debug_selector(move || format!("right-tree-close-{}", repo_tab_id.get()))
                        .role(Role::Button)
                        .aria_label(close_label)
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .size(px(TAB_CLOSE_SIZE))
                        .rounded(radius_sm)
                        .cursor_pointer()
                        .hover(move |style| style.bg(hover))
                        .when(!active, |button| {
                            button
                                .invisible()
                                .group_hover(group_name.clone(), |style| style.visible())
                        })
                        .on_mouse_down(MouseButton::Left, |_, window, cx| {
                            window.prevent_default();
                            cx.stop_propagation();
                        })
                        .on_click(move |_, window, cx| {
                            cx.stop_propagation();
                            close_entity
                                .update(cx, |shell, cx| shell.close_tab(repo_tab_id, window, cx));
                        })
                        .tooltip(ui_tooltip("Close tab"))
                        .child(Icon::new(IconName::X).size(IconSize::Xs).color(muted)),
                );

            let row_body = selection.with_hover(row_body, hover, fg);
            let row_body = selection.bind(row_body, move |window, cx| {
                select_entity.update(cx, |shell, cx| shell.activate_tab(repo_tab_id, window, cx));
            });

            div()
                .relative()
                .flex()
                .items_center()
                .w_full()
                .h(px(RIGHT_SIDEBAR_ROW_HEIGHT))
                .px(px(RIGHT_SIDEBAR_PADDING))
                .children(selection.probe())
                .when(active, |wrapper| {
                    wrapper.child(
                        div()
                            .debug_selector(move || {
                                format!("right-tree-indicator-{}", repo_tab_id.get())
                            })
                            .absolute()
                            .right_0()
                            .top(px((RIGHT_SIDEBAR_ROW_HEIGHT - indicator_height) / 2.0))
                            .w(px(SIDEBAR_INDICATOR_WIDTH))
                            .h(px(indicator_height))
                            .rounded_tl(px(SIDEBAR_INDICATOR_RADIUS))
                            .rounded_bl(px(SIDEBAR_INDICATOR_RADIUS))
                            .bg(fg),
                    )
                })
                .child(row_body)
                .into_any_element()
        } else {
            // Synthetic parent row: no repository tab is open yet, so clicking the row opens (or
            // focuses) that repository's detail tab in the active workspace while the separate
            // disclosure button toggles children without navigating.
            let open_key = group_key.clone();
            let open_entity = cx.entity();
            let row_body = div()
                .id(ElementId::Name(
                    format!("right-tree-group-only-{group_slug}").into(),
                ))
                .debug_selector(move || format!("right-tree-group-{group_slug_debug}"))
                .role(Role::TreeItem)
                .aria_label(tooltip_text.clone())
                .flex()
                .flex_1()
                .min_w_0()
                .items_center()
                .gap(row_gap)
                .h(px(RIGHT_SIDEBAR_ROW_HEIGHT))
                .pl(row_pl)
                .pr(px(3.0))
                .rounded(radius_md)
                .border_1()
                .border_color(gpui::transparent_black())
                .text_size(text_sm)
                .text_color(muted)
                .font_weight(FontWeight::MEDIUM)
                .hover(move |style| style.bg(hover).text_color(fg))
                .active(interaction::pressed_fill(cx))
                .focus(interaction::focus_ring(cx))
                .cursor_pointer()
                .when_some(focus, |row, handle| row.track_focus(&handle))
                .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                .on_click(move |_, window, cx| {
                    open_entity.update(cx, |shell, cx| {
                        shell.open_right_tree_repo(open_key.clone(), window, cx);
                    });
                })
                .on_key_down(move |event: &KeyDownEvent, window, cx| {
                    key_entity.update(cx, |shell, cx| {
                        shell.handle_right_tree_key(event, row_idx, &key_rows, window, cx);
                    });
                })
                .tooltip(ui_tooltip(tooltip_text))
                .children(chevron)
                .child(
                    div()
                        .debug_selector(move || format!("right-tree-group-icon-{icon_slug}"))
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .child(Icon::new(IconName::Folder).size(IconSize::Xs).color(muted)),
                )
                .child(div().flex_1().min_w_0().child(Ellipsis::new(label_text)))
                .child(div().flex_none().size(px(TAB_CLOSE_SIZE)));

            div()
                .relative()
                .flex()
                .items_center()
                .w_full()
                .h(px(RIGHT_SIDEBAR_ROW_HEIGHT))
                .px(px(RIGHT_SIDEBAR_PADDING))
                .child(row_body)
                .into_any_element()
        }
    }

    fn open_right_tree_repo(
        &mut self,
        key: RepoGroupKey,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        let was_focused = self
            .right_sidebar_row_focus
            .get(&RowFocusKey::GroupOnly(key.clone()))
            .is_some_and(|handle| handle.is_focused(window));
        self.navigate(
            Route::Repository {
                namespace: key.namespace.clone(),
                name: key.name.clone(),
            },
            window,
            cx,
        );
        let active_id = self.workspace.active_id();
        if let Some(handle) = self
            .right_sidebar_row_focus
            .remove(&RowFocusKey::GroupOnly(key))
        {
            self.right_sidebar_row_focus
                .insert(RowFocusKey::Tab(active_id), handle.clone());
            if was_focused {
                window.focus(&handle, cx);
            }
        }
    }

    fn handle_right_tree_key(
        &mut self,
        event: &KeyDownEvent,
        row_idx: usize,
        visible_rows: &[VisibleRow],
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        let Some(row) = visible_rows.get(row_idx) else {
            return;
        };
        let key = event.keystroke.key.as_str();
        match key {
            "up" => {
                if row_idx > 0 {
                    let target = row_idx - 1;
                    if let Some(handle) = self
                        .right_sidebar_row_focus
                        .get(&visible_rows[target].focus_key)
                        .cloned()
                    {
                        window.focus(&handle, cx);
                        self.reveal_right_tree_row(target);
                        cx.stop_propagation();
                    }
                }
            }
            "down" => {
                if row_idx + 1 < visible_rows.len() {
                    let target = row_idx + 1;
                    if let Some(handle) = self
                        .right_sidebar_row_focus
                        .get(&visible_rows[target].focus_key)
                        .cloned()
                    {
                        window.focus(&handle, cx);
                        self.reveal_right_tree_row(target);
                        cx.stop_propagation();
                    }
                }
            }
            "left" => {
                if let Some(group_key) = &row.group_key {
                    if row.has_children && !row.collapsed {
                        let account = self.account_state.active.clone();
                        self.right_sidebar
                            .set_group_collapsed(&account, group_key.clone(), true);
                        self.right_sidebar_active.reset();
                        cx.stop_propagation();
                        cx.notify();
                    }
                } else if let Some(parent_key) = &row.parent_group
                    && let Some(parent_idx) = visible_rows
                        .iter()
                        .position(|r| r.group_key.as_ref() == Some(parent_key))
                    && let Some(handle) = self
                        .right_sidebar_row_focus
                        .get(&visible_rows[parent_idx].focus_key)
                        .cloned()
                {
                    window.focus(&handle, cx);
                    self.reveal_right_tree_row(parent_idx);
                    cx.stop_propagation();
                }
            }
            "right" => {
                if let Some(group_key) = &row.group_key
                    && row.has_children
                {
                    if row.collapsed {
                        let account = self.account_state.active.clone();
                        self.right_sidebar
                            .set_group_collapsed(&account, group_key.clone(), false);
                        self.right_sidebar_active.reset();
                        cx.stop_propagation();
                        cx.notify();
                    } else if row_idx + 1 < visible_rows.len()
                        && visible_rows[row_idx + 1].parent_group.as_ref() == Some(group_key)
                        && let Some(handle) = self
                            .right_sidebar_row_focus
                            .get(&visible_rows[row_idx + 1].focus_key)
                            .cloned()
                    {
                        window.focus(&handle, cx);
                        self.reveal_right_tree_row(row_idx + 1);
                        cx.stop_propagation();
                    }
                }
            }
            "enter" | "space" => {
                if let Some(id) = row.tab_id {
                    self.activate_tab(id, window, cx);
                    cx.stop_propagation();
                } else if let Some(group_key) = &row.group_key {
                    self.open_right_tree_repo(group_key.clone(), window, cx);
                    cx.stop_propagation();
                }
            }
            _ => {}
        }
    }
}

struct RowVisual {
    debug: String,
    label: String,
    pinned_prefix: Option<String>,
    description: String,
    icon: IconName,
    status: Option<crate::ui::work_item_visuals::StateChipSpec>,
    indent: f32,
    show_tree_guide: bool,
    indicator_height: f32,
    radius_md: Rems,
    radius_sm: Rems,
    text_sm: Rems,
    focus: Option<FocusHandle>,
}

fn child_row_labels(route: &Route, known_title: Option<String>) -> (String, String) {
    let prefix = match route {
        Route::Issue { number, .. } => format!("Issue #{number}"),
        Route::PullRequest { number, .. } => format!("PR #{number}"),
        other => other.title(),
    };
    let title = known_title
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
        .unwrap_or_default();
    (prefix, title)
}
