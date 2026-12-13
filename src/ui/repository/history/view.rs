use std::rc::Rc;
use std::time::{Instant, SystemTime};

use ely_core::{
    buttons::IconButton,
    data_display::Tone,
    overlays::Popover,
    primitives::{Icon, IconName},
    theme::{ActiveTheme, AvatarSize, ControlSize, IconSize, Radius, TextSize},
};
use gpui::{
    AnyElement, Axis, FontWeight, KeyDownEvent, Modifiers, MouseButton, SharedString, Window, div,
    point, prelude::*, px, rems,
};

use super::*;
use crate::domain::repository_commits::CommitEntry;
use crate::ui::{
    avatar::{AvatarShape, AvatarSlot, AvatarView, avatar},
    badge::Badge,
    compact_status, detail_timeline_rail as rail, interaction, page_layout, relative_time,
    script_runs, scroll,
    tooltip::ui_tooltip,
    work_item_chips::{DETAIL_COLUMN_MAX_WIDTH, render_text_link},
};

const KEYBOARD_PAGE_STEP: usize = 8;

impl RepositoryPage {
    pub(in super::super) fn render_history(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let detail_entry = self
            .history
            .detail
            .as_deref()
            .and_then(|sha| self.history.entry_by_sha(sha))
            .cloned();
        let header = self.render_history_header(detail_entry.as_ref(), window, cx);
        let status = self.render_history_status(detail_entry.is_some(), cx);
        let body = if let Some(entry) = detail_entry.as_ref() {
            Some(self.render_commit_detail(entry, window, cx))
        } else if self.history.loaded {
            Some(self.render_commit_list(window, cx))
        } else {
            None
        };

        div()
            .id("repository-commit-history")
            .debug_selector(|| "repository-commit-history".into())
            .size_full()
            .min_h_0()
            .min_w_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            .text_color(cx.theme().colors.fg)
            .text_size(cx.theme().text_size(TextSize::Sm))
            .bg(cx.theme().colors.surface)
            .child(header)
            .children(status)
            .children(body)
            .into_any_element()
    }

    fn render_history_header(
        &mut self,
        detail: Option<&CommitEntry>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let colors = theme.colors.clone();
        let radius = theme.radius(Radius::Sm);
        let text_xs = theme.text_size(TextSize::Xs);
        let text_sm = theme.text_size(TextSize::Sm);
        let text_base = theme.text_size(TextSize::Base);
        let mono = theme.mono_family.clone();
        let busy = self.history.busy();
        let in_detail = detail.is_some();

        let reference = self
            .history
            .scope
            .as_ref()
            .and_then(|(_, query)| match query {
                CommitQuery::First(reference) => reference.as_ref().map(DynamicRef::as_str),
                CommitQuery::Summary(_) | CommitQuery::Anchored { .. } => None,
            })
            .map(str::to_owned);

        let total_count = (!in_detail)
            .then(|| self.commit_summary().verified_count())
            .flatten();

        let back_focus = if in_detail {
            self.history
                .detail_back_focus
                .get_or_insert_with(|| cx.focus_handle())
                .clone()
        } else {
            self.history
                .back_focus
                .get_or_insert_with(|| cx.focus_handle())
                .clone()
        };

        if in_detail && std::mem::take(&mut self.history.focus_detail) {
            let focus = back_focus.clone();
            let owner = cx.weak_entity();
            let sha = detail.map(|entry| entry.sha.clone());
            window.defer(cx, move |window, cx| {
                if let Some(owner) = owner.upgrade() {
                    let page = owner.read(cx);
                    if page.history.open && page.history.detail == sha {
                        window.focus(&focus, cx);
                    }
                }
            });
        }

        let back_label = if in_detail { "Commits" } else { "Repository" };
        let back_tooltip = if in_detail {
            "Back to commits"
        } else {
            "Back to repository"
        };
        let back_button = div()
            .id("commit-history-back")
            .debug_selector(|| "commit-history-back".into())
            .role(gpui::Role::Button)
            .aria_label(back_tooltip)
            .tooltip(ui_tooltip(back_tooltip))
            .tab_index(0)
            .track_focus(&back_focus)
            .flex_none()
            .flex()
            .items_center()
            .gap_1()
            .pl_1()
            .pr_2()
            .py_1()
            .ml(px(-4.0))
            .rounded(radius)
            .border_1()
            .border_color(gpui::transparent_black())
            .cursor_pointer()
            .text_size(text_sm)
            .text_color(colors.fg_muted)
            .hover({
                let fg = colors.fg;
                let hover_bg = colors.hover;
                move |style| style.bg(hover_bg).text_color(fg)
            })
            .focus_visible({
                let focus = colors.focus;
                move |style| style.border_color(focus)
            })
            .on_click(cx.listener(|page, _, _, cx| page.history_back(cx)))
            .on_key_down(cx.listener(|page, event: &KeyDownEvent, _, cx| {
                if activation_key(event) {
                    cx.stop_propagation();
                    page.history_back(cx);
                }
            }))
            .child(Icon::new(IconName::ChevronLeft).size(IconSize::Xs))
            .child(back_label);

        let mut left = div()
            .min_w_0()
            .flex_1()
            .flex()
            .items_center()
            .gap_2()
            .overflow_hidden()
            .child(back_button)
            .child(div().flex_none().w(px(1.0)).h(px(14.0)).bg(colors.border))
            .child(
                div()
                    .flex_none()
                    .text_size(text_base)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(if in_detail { "Commit" } else { "Commits" }),
            );

        if let Some(count) = total_count {
            left = left.child(
                div()
                    .debug_selector(|| "commit-history-count".into())
                    .flex_none()
                    .child(Badge::new(count.to_string()).tone(Tone::Neutral)),
            );
        }

        if let Some(entry) = detail {
            let short = entry.short_sha().to_string();
            left = left.child(
                div()
                    .debug_selector(|| "commit-history-detail-short-sha".into())
                    .flex_none()
                    .px_1p5()
                    .py(px(2.0))
                    .rounded(radius)
                    .border_1()
                    .border_color(colors.border)
                    .bg(colors.bg)
                    .font_family(mono)
                    .text_size(text_xs)
                    .text_color(colors.fg_muted)
                    .child(short),
            );
        }

        if let Some(reference) = reference {
            left = left.child(
                div()
                    .id("commit-history-branch")
                    .debug_selector(|| "commit-history-branch".into())
                    .tooltip(ui_tooltip(format!("Branch: {reference}")))
                    .min_w_0()
                    .max_w(px(220.0))
                    .flex()
                    .items_center()
                    .gap_1()
                    .px_2()
                    .py(px(2.0))
                    .rounded(radius)
                    .border_1()
                    .border_color(colors.border)
                    .bg(colors.bg)
                    .text_size(text_xs)
                    .text_color(colors.fg_muted)
                    .child(
                        Icon::new(IconName::GitBranch)
                            .size(IconSize::Xs)
                            .color(colors.fg_subtle),
                    )
                    .child(div().min_w_0().truncate().child(reference)),
            );
        }

        if !busy && let Some((_, time, _)) = self.history.cached_fallbacks().next() {
            left = left.child(compact_status::cached(
                "commit-history-cached",
                Some(super::super::format_sync_age(time)),
                cx,
            ));
            if self.can_refresh() {
                let pages: Vec<_> = self
                    .history
                    .cached_fallbacks()
                    .filter(|(query, _, _)| {
                        query.page() > 1
                            && self
                                .history
                                .append_error
                                .as_ref()
                                .is_none_or(|failure| &failure.query != *query)
                    })
                    .map(|(query, _, error)| (query.clone(), error.clone()))
                    .collect();
                let owner = cx.weak_entity();
                match pages.as_slice() {
                    [] => {}
                    [(query, error)] => {
                        left =
                            left.child(cached_page_feedback(query.clone(), error.clone(), owner));
                    }
                    _ => {
                        let collection = Popover::new(
                            "commit-history-cached-pages",
                            "Cached pages",
                            move |_, cx| {
                                let rows = pages.into_iter().map(|(query, error)| {
                                    cached_page_row(query, error, owner.clone(), cx)
                                });
                                div()
                                    .max_w(px(320.0))
                                    .flex()
                                    .flex_col()
                                    .items_start()
                                    .gap_2()
                                    .children(rows)
                            },
                        )
                        .size(ControlSize::Sm);
                        left = left.child(
                            div()
                                .flex_none()
                                .debug_selector(|| "commit-history-cached-pages".into())
                                .child(collection),
                        );
                    }
                }
            }
        }

        let mut right = div().flex_none().flex().items_center().gap_2();

        if let Some(entry) = detail {
            let sha = entry.sha.clone();
            let weak = cx.weak_entity();
            let key_weak = weak.clone();
            let key_sha = sha.clone();
            right = right.child(
                div()
                    .id("commit-history-open-github")
                    .debug_selector(|| "commit-history-open-github".into())
                    .role(gpui::Role::Button)
                    .aria_label("Open commit on GitHub")
                    .tooltip(ui_tooltip("Open commit on GitHub"))
                    .tab_index(0)
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .px_2p5()
                    .py_1()
                    .rounded(radius)
                    .border_1()
                    .border_color(colors.border)
                    .bg(colors.bg)
                    .cursor_pointer()
                    .text_size(text_xs)
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(colors.fg)
                    .hover({
                        let hover_bg = colors.hover;
                        let border_strong = colors.border_strong;
                        move |style| style.bg(hover_bg).border_color(border_strong)
                    })
                    .focus_visible({
                        let focus = colors.focus;
                        move |style| style.border_color(focus)
                    })
                    .on_click(move |_, window, cx| {
                        let _ = weak.update(cx, |page, cx| page.open_commit_link(&sha, window, cx));
                    })
                    .on_key_down(move |event: &KeyDownEvent, window, cx| {
                        if activation_key(event) {
                            cx.stop_propagation();
                            let _ = key_weak
                                .update(cx, |page, cx| page.open_commit_link(&key_sha, window, cx));
                        }
                    })
                    .child("Open on GitHub")
                    .child(
                        Icon::new(IconName::ExternalLink)
                            .size(IconSize::Xs)
                            .color(colors.fg_muted),
                    ),
            );
        } else {
            if self.history.is_refreshing() {
                right = right.child(compact_status::loading(
                    "commit-history-refreshing",
                    "Refreshing commits…",
                    cx,
                ));
            }
            if !self.shell_refresh {
                let weak = cx.weak_entity();
                right = right.child(
                    div()
                        .debug_selector(|| "commit-history-refresh".into())
                        .child(
                            IconButton::new("commit-history-refresh", IconName::RotateCw)
                                .size(ControlSize::Sm)
                                .tooltip("Refresh commits")
                                .disabled(busy || !self.can_refresh())
                                .on_click(move |_, _, cx| {
                                    let _ =
                                        weak.update(cx, |page, cx| page.refresh_commit_history(cx));
                                }),
                        ),
                );
            }
        }

        div()
            .id("commit-history-header")
            .debug_selector(|| "commit-history-header".into())
            .flex_none()
            .w_full()
            .min_w_0()
            .pr(px(scroll::LIST_BAR_LANE))
            .border_b_1()
            .border_color(colors.border)
            .child(
                div()
                    .w_full()
                    .max_w(px(DETAIL_COLUMN_MAX_WIDTH))
                    .mx_auto()
                    .px(px(page_layout::PAGE_GUTTER))
                    .py_2p5()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .min_w_0()
                    .child(left)
                    .child(right),
            )
            .into_any_element()
    }

    fn render_history_status(&self, in_detail: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        let colors = cx.theme().colors.clone();
        let busy = self.history.busy();
        let loaded = self.history.loaded;

        if let Some((query, error)) = &self.history.error {
            let weak = cx.weak_entity();
            let query = query.clone();
            let retryable = error.retryable && !busy;
            return Some(
                status_banner(
                    "commit-history-error",
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .text_size(cx.theme().text_size(TextSize::Xs))
                        .text_color(colors.fg_muted)
                        .child(
                            Icon::new(IconName::TriangleAlert)
                                .size(IconSize::Xs)
                                .color(colors.warning),
                        )
                        .child(error.title.clone())
                        .when(retryable, |row| {
                            row.child(render_text_link(
                                "commit-history-retry",
                                "commit-history-retry",
                                "Retry",
                                "Retry reading commits",
                                colors.link,
                                colors.link,
                                FontWeight::MEDIUM,
                                Rc::new(move |_, cx| {
                                    let _ = weak.update(cx, |page, cx| {
                                        page.request_history(query.clone(), cx)
                                    });
                                }),
                                cx,
                            ))
                        }),
                    cx,
                )
                .into_any_element(),
            );
        }

        if in_detail {
            return None;
        }

        if !loaded && (busy || self.error.is_none()) {
            return Some(
                div()
                    .w_full()
                    .max_w(px(DETAIL_COLUMN_MAX_WIDTH))
                    .mx_auto()
                    .px(px(page_layout::PAGE_GUTTER))
                    .py_4()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_color(colors.fg_muted)
                    .child(compact_status::loading(
                        "commit-history-loading",
                        "Loading commits…",
                        cx,
                    ))
                    .into_any_element(),
            );
        }

        if !loaded {
            let weak = cx.weak_entity();
            let message = self
                .error
                .as_ref()
                .map_or("Commit history is unavailable.", |error| {
                    error.title.as_str()
                })
                .to_string();
            return Some(
                status_banner(
                    "commit-history-unavailable",
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .text_color(colors.fg_muted)
                        .child(
                            Icon::new(IconName::TriangleAlert)
                                .size(IconSize::Xs)
                                .color(colors.warning),
                        )
                        .child(message)
                        .child(render_text_link(
                            "commit-history-retry-repository",
                            "commit-history-retry-repository",
                            "Retry",
                            "Retry reading repository",
                            colors.link,
                            colors.link,
                            FontWeight::MEDIUM,
                            Rc::new(move |_, cx| {
                                let _ = weak.update(cx, |page, cx| page.retry(cx));
                            }),
                            cx,
                        )),
                    cx,
                )
                .into_any_element(),
            );
        }

        None
    }

    fn render_commit_list(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors.clone();
        if self.history.items.is_empty() {
            return div()
                .id("commit-history-list")
                .debug_selector(|| "commit-history-list".into())
                .flex_1()
                .min_h_0()
                .w_full()
                .child(
                    div()
                        .w_full()
                        .max_w(px(DETAIL_COLUMN_MAX_WIDTH))
                        .mx_auto()
                        .px(px(page_layout::PAGE_GUTTER))
                        .py_6()
                        .debug_selector(|| "commit-history-empty".into())
                        .text_color(colors.fg_muted)
                        .child("No commits"),
                )
                .into_any_element();
        }

        let list_focus = self
            .history
            .list_focus
            .get_or_insert_with(|| cx.focus_handle())
            .clone();
        if std::mem::take(&mut self.history.focus_list) {
            let focus = list_focus.clone();
            let owner = cx.weak_entity();
            window.defer(cx, move |window, cx| {
                if let Some(owner) = owner.upgrade() {
                    let page = owner.read(cx);
                    if page.history.open && page.history.detail.is_none() {
                        window.focus(&focus, cx);
                    }
                }
            });
        }

        let now_ms = self.now_ms();
        let reduced = cx.reduce_motion();
        self.history.list_motion.tick(Instant::now(), reduced);
        if self.history.list_bars.dragging().is_some() && !cx.has_active_drag() {
            self.history
                .list_bars
                .settle(&self.history.list_motion, now_ms, reduced);
        }
        let opacity = self.history.list_bars.opacity(now_ms);
        if self.history.list_bars.is_animating() || self.history.list_motion.is_animating() {
            window.request_animation_frame();
        }

        // Check end-of-scroll continuation during render as well as after layout below.
        self.maybe_load_more_history(cx);

        let footer = self.render_continuation_footer(cx);
        let count = self.history.items.len();
        let insets =
            scroll::ContentInsets::new(px(12.0), if footer.is_some() { px(8.0) } else { px(16.0) });
        insets.sync(
            &self.history.list_state,
            count,
            &mut self.history.list_insets,
        );

        let now = SystemTime::now();
        let list_state = self.history.list_state.clone();
        let motion = self.history.list_motion.clone();
        let list = gpui::list(
            list_state,
            cx.processor(move |page: &mut RepositoryPage, index: usize, _, cx| {
                let row = page.render_list_item(index, now, cx);
                insets.item(index, count, row)
            }),
        )
        .size_full()
        .pb(insets.bottom);

        let owner_drag = cx.weak_entity();
        let bar = scroll::Bar {
            target: &motion,
            id: scroll::BarId {
                owner: cx.entity_id(),
                name: "commit-history-scrollbar-y",
                axis: Axis::Vertical,
            },
            placement: scroll::Placement::overlay(1.5, scroll::LIST_BAR_LANE)
                .with_track_insets(insets.top, insets.bottom),
            style: scroll::Style::DEFAULT,
            opacity,
            on_drag: Rc::new(move |axis, dragging, _, cx| {
                let _ = owner_drag.update(cx, |page, cx| {
                    let now = page.now_ms();
                    if page.history.list_bars.drag(
                        &page.history.list_motion,
                        axis,
                        dragging,
                        now,
                        cx.reduce_motion(),
                    ) {
                        cx.notify();
                    }
                });
            }),
        }
        .render(cx);

        let owner_canvas = cx.weak_entity();
        let viewport = div()
            .id("commit-history-viewport")
            .debug_selector(|| "commit-history-viewport".into())
            .track_focus(&list_focus)
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_hidden()
            .on_key_down(cx.listener(|page, event: &KeyDownEvent, window, cx| {
                page.history_key(event, window, cx)
            }))
            .on_hover(cx.listener(|page, hovered, _, cx| {
                let now = page.now_ms();
                if page
                    .history
                    .list_bars
                    .hover(*hovered, now, cx.reduce_motion())
                {
                    cx.notify();
                }
            }))
            .child(
                div()
                    .id("commit-history-list")
                    .debug_selector(|| "commit-history-list".into())
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left_0()
                    .right(px(scroll::LIST_BAR_LANE))
                    .overflow_hidden()
                    .child(list),
            )
            .child(
                gpui::canvas(
                    move |_, window, cx| {
                        let owner = owner_canvas.clone();
                        window.defer(cx, move |_, cx| {
                            let _ = owner.update(cx, |page, cx| {
                                page.maybe_load_more_history(cx);
                            });
                        });
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_0(),
            )
            .child(scroll::wheel_overlay_with(
                "commit-history-list",
                scroll::WheelAxes::Vertical,
                motion,
                Instant::now,
            ))
            .child(bar);

        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .w_full()
            .min_w_0()
            .child(viewport)
            .children(footer)
            .into_any_element()
    }

    fn render_list_item(
        &self,
        index: usize,
        now: SystemTime,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(item) = self.history.items.get(index) else {
            return div().into_any_element();
        };
        match item {
            ListItem::DayHeader { day, first_group } => {
                self.render_day_header(*day, *first_group, cx)
            }
            ListItem::Commit {
                entry_index,
                is_first_in_group,
                is_last_in_group,
            } => {
                let Some(entry) = self.history.entry(*entry_index) else {
                    return div().into_any_element();
                };
                self.render_commit_row(
                    *entry_index,
                    entry,
                    *is_first_in_group,
                    *is_last_in_group,
                    now,
                    cx,
                )
            }
        }
    }

    fn render_day_header(
        &self,
        day: CommitDay,
        first_group: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let colors = &theme.colors;
        let suffix = day.selector_suffix();
        let selector = format!("commit-history-day-{suffix}");
        let heading = day.heading();

        div()
            .w_full()
            .min_w_0()
            .relative()
            .child(
                div()
                    .w_full()
                    .max_w(px(DETAIL_COLUMN_MAX_WIDTH))
                    .mx_auto()
                    .px(px(page_layout::PAGE_GUTTER))
                    .flex()
                    .items_start()
                    .child(self.render_day_rail(day, first_group, cx))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .when(!first_group, |el| el.pt_4())
                            .pb_2()
                            .child(
                                div()
                                    .debug_selector(move || selector.clone())
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .text_size(theme.text_size(TextSize::Xs))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(colors.fg_muted)
                                    .child(heading),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn render_day_rail(&self, day: CommitDay, first_group: bool, cx: &Context<Self>) -> AnyElement {
        let colors = cx.theme().colors.clone();
        let node = div()
            .debug_selector(move || format!("commit-history-day-node-{}", day.selector_suffix()))
            .size(px(rail::EVENT_NODE_SIZE))
            .mt(if first_group { px(0.) } else { px(16.) })
            .mx_auto()
            .rounded_full()
            .bg(colors.surface)
            .border_1()
            .border_color(colors.border)
            .flex()
            .items_center()
            .justify_center()
            .child(
                Icon::new(IconName::GitCommitHorizontal)
                    .size(IconSize::Xs)
                    .color(colors.fg_muted),
            );
        let rail = rail::segment(
            format!("commit-history-day-rail-{}", day.selector_suffix()),
            colors.border,
            None,
            None,
        )
        .top_0()
        .bottom_0();
        div()
            .relative()
            .w(px(rail::NODE_LANE_WIDTH))
            .pb(px(2.0))
            .child(rail)
            .child(node)
            .into_any_element()
    }

    fn render_commit_row(
        &self,
        entry_index: usize,
        entry: &CommitEntry,
        is_first_in_group: bool,
        is_last_in_group: bool,
        now: SystemTime,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let colors = theme.colors.clone();
        let radius_md = theme.radius(Radius::Md);
        let radius_sm = theme.radius(Radius::Sm);
        let text_sm = theme.text_size(TextSize::Sm);
        let text_xs = theme.text_size(TextSize::Xs);
        let mono = theme.mono_family.clone();
        let subject_line_height = rems(text_sm.0 * 1.45);
        let meta_line_height = rems(text_xs.0 * 1.45);

        let selected = self.history.selected == Some(entry_index);
        let copied = self.history.is_copied(&entry.sha);
        let sha = entry.sha.clone();
        let short = entry.short_sha().to_string();
        let subject = entry.subject().to_string();
        let has_body = entry.body().is_some();
        let display_author = entry.display_author().to_string();
        let author_tip = author_tooltip(entry);
        let merge_parents = entry.parents.len();

        let avatar_image = entry
            .author_id
            .and_then(|id| self.history.avatar_images.get(&id).cloned());
        let avatar_shape = if entry.author_is_bot {
            AvatarShape::RoundedSquare
        } else {
            AvatarShape::Circle
        };
        let avatar_id = format!("commit-history-avatar-{entry_index}");
        let avatar_el = avatar(
            AvatarView {
                id: &avatar_id,
                selector: &avatar_id,
                image: avatar_image,
                name: &display_author,
                slot: AvatarSlot::Size(AvatarSize::Xs),
                shape: avatar_shape,
            },
            cx,
        );

        let subject_selector = format!("commit-history-subject-{entry_index}");
        let mut title_line = div()
            .flex()
            .items_center()
            .gap_1p5()
            .min_w_0()
            .line_height(subject_line_height)
            .child(
                div()
                    .id(SharedString::from(subject_selector.clone()))
                    .debug_selector(move || subject_selector.clone())
                    .min_w_0()
                    .truncate()
                    .text_size(text_sm)
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(colors.fg)
                    .tooltip(ui_tooltip(subject.clone()))
                    .child(subject),
            );

        if has_body {
            title_line = title_line.child(
                div()
                    .id(SharedString::from(format!(
                        "commit-history-body-hint-{entry_index}"
                    )))
                    .debug_selector(move || format!("commit-history-body-hint-{entry_index}"))
                    .flex_none()
                    .w(px(14.0))
                    .h(px(18.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(colors.fg_muted)
                    .tooltip(ui_tooltip("Has extended commit description"))
                    .child(Icon::new(IconName::Ellipsis).size(IconSize::Xs)),
            );
        }

        if entry.verified {
            title_line = title_line.child(
                div()
                    .debug_selector(move || format!("commit-history-verified-{entry_index}"))
                    .flex_none()
                    .child(Badge::new("Verified").tone(Tone::Success).outline()),
            );
        }

        let mut meta_line = div()
            .flex()
            .items_center()
            .gap_1p5()
            .min_w_0()
            .overflow_hidden()
            .line_height(meta_line_height)
            .text_size(text_xs)
            .text_color(colors.fg_muted)
            .child(avatar_el)
            .child(
                div()
                    .id(SharedString::from(format!(
                        "commit-history-author-{entry_index}"
                    )))
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(colors.fg_muted)
                    .tooltip(ui_tooltip(author_tip))
                    .child(display_author),
            );

        if let Some(date) = entry.date.as_deref() {
            let relative = relative_time::relative(Some(date), now);
            let exact = format_commit_timestamp(date);
            meta_line = meta_line
                .child(div().flex_none().text_color(colors.fg_subtle).child("·"))
                .child(
                    div()
                        .id(SharedString::from(format!(
                            "commit-history-time-{entry_index}"
                        )))
                        .flex_none()
                        .text_color(colors.fg_subtle)
                        .tooltip(ui_tooltip(exact))
                        .child(relative),
                );
        }

        if merge_parents > 1 {
            meta_line = meta_line.child(
                div()
                    .id(SharedString::from(format!(
                        "commit-history-merge-{entry_index}"
                    )))
                    .flex_none()
                    .flex()
                    .items_center()
                    .tooltip(ui_tooltip(format!(
                        "Merge commit ({merge_parents} parents)"
                    )))
                    .child(
                        Icon::new(IconName::GitMerge)
                            .size(IconSize::Xs)
                            .color(colors.fg_subtle),
                    ),
            );
        }

        let copy_selector = format!("commit-history-copy-{entry_index}");
        let copy_tooltip = if copied {
            format!("Copied {short}")
        } else {
            format!("Copy full SHA · {short}")
        };
        let copy_sha = sha.clone();
        let copy_sha_key = sha.clone();
        let copy_weak = cx.weak_entity();
        let copy_weak_key = copy_weak.clone();

        let copy_button = div()
            .id(SharedString::from(copy_selector.clone()))
            .debug_selector(move || copy_selector.clone())
            .role(gpui::Role::Button)
            .aria_label(copy_tooltip.clone())
            .tooltip(ui_tooltip(copy_tooltip))
            .tab_index(0)
            .flex_none()
            .flex()
            .items_center()
            .gap_1p5()
            .px_2()
            .py(px(4.0))
            .rounded(radius_sm)
            .border_1()
            .border_color(if copied {
                colors.success.opacity(0.6)
            } else {
                colors.border
            })
            .bg(if copied {
                colors.success_subtle
            } else {
                colors.bg
            })
            .text_color(if copied {
                colors.success
            } else {
                colors.fg_muted
            })
            .when(!copied, |el| {
                let hover_bg = colors.hover;
                let border_strong = colors.border_strong;
                let fg = colors.fg;
                el.hover(move |style| {
                    style
                        .bg(hover_bg)
                        .border_color(border_strong)
                        .text_color(fg)
                })
            })
            .focus_visible({
                let focus = colors.focus;
                move |style| style.border_color(focus)
            })
            .cursor_pointer()
            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                cx.stop_propagation();
            })
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                let _ = copy_weak.update(cx, |page, cx| {
                    page.copy_commit_sha(copy_sha.clone(), cx);
                });
            })
            .on_key_down(move |event: &KeyDownEvent, _, cx| {
                if activation_key(event) {
                    cx.stop_propagation();
                    let _ = copy_weak_key.update(cx, |page, cx| {
                        page.copy_commit_sha(copy_sha_key.clone(), cx);
                    });
                }
            })
            .child(
                div()
                    .font_family(mono)
                    .text_size(text_xs)
                    .line_height(rems(text_xs.0 * 1.25))
                    .child(short),
            )
            .child(
                Icon::new(if copied {
                    IconName::Check
                } else {
                    IconName::Copy
                })
                .size(IconSize::Xs)
                .color(if copied {
                    colors.success
                } else {
                    colors.fg_subtle
                }),
            );

        let row_selector = format!("commit-history-row-{entry_index}");
        let open_sha = sha.clone();
        let open_weak = cx.weak_entity();
        let row = div()
            .id(SharedString::from(row_selector.clone()))
            .debug_selector(move || row_selector.clone())
            .w_full()
            .min_w_0()
            .overflow_hidden()
            .px(px(14.0))
            .pt(px(9.0))
            .pb(px(10.0))
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .border_l_1()
            .border_r_1()
            .border_b_1()
            .border_color(colors.border)
            .when(is_first_in_group, |el| el.border_t_1().rounded_t(radius_md))
            .when(is_last_in_group, |el| el.rounded_b(radius_md))
            .bg(if selected {
                colors.active
            } else {
                colors.surface
            })
            .when(!selected, |el| el.hover(interaction::hover_fill(cx)))
            .active(interaction::pressed_fill(cx))
            .cursor_pointer()
            .on_click(move |_, _, cx| {
                let _ = open_weak.update(cx, |page, cx| {
                    page.history.selected = Some(entry_index);
                    page.show_commit(&open_sha, cx);
                });
            })
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .overflow_hidden()
                    .child(title_line)
                    .child(meta_line),
            )
            .child(copy_button);

        div()
            .w_full()
            .min_w_0()
            .child(
                div()
                    .w_full()
                    .max_w(px(DETAIL_COLUMN_MAX_WIDTH))
                    .mx_auto()
                    .px(px(page_layout::PAGE_GUTTER))
                    .flex()
                    .items_stretch()
                    .child(self.render_commit_rail(
                        entry_index,
                        is_first_in_group,
                        is_last_in_group,
                        cx,
                    ))
                    .child(row),
            )
            .into_any_element()
    }

    fn render_commit_rail(
        &self,
        entry_index: usize,
        is_first_in_group: bool,
        is_last_in_group: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let colors = cx.theme().colors.clone();
        let node = div()
            .debug_selector(move || format!("commit-history-node-{entry_index}"))
            .size(px(rail::EVENT_NODE_SIZE))
            .mt(px(9.))
            .mx_auto()
            .rounded_full()
            .bg(colors.surface)
            .border_1()
            .border_color(colors.border)
            .flex()
            .items_center()
            .justify_center()
            .child(
                Icon::new(IconName::GitCommitHorizontal)
                    .size(IconSize::Xs)
                    .color(colors.fg_muted),
            );
        let rail = rail::segment(
            format!("commit-history-rail-{entry_index}"),
            colors.border,
            None,
            None,
        )
        .top_0()
        .bottom_0();
        div()
            .relative()
            .w(px(rail::NODE_LANE_WIDTH))
            .when(is_first_in_group, |el| el.pt_0())
            .when(is_last_in_group, |el| el.pb_0())
            .child(rail)
            .child(node)
            .into_any_element()
    }

    fn render_continuation_footer(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let colors = cx.theme().colors.clone();
        let text_xs = cx.theme().text_size(TextSize::Xs);

        if self.history.is_appending() {
            return Some(
                div()
                    .id("commit-history-append-loading")
                    .debug_selector(|| "commit-history-append-loading".into())
                    .flex_none()
                    .w_full()
                    .border_t_1()
                    .border_color(colors.border)
                    .child(
                        div()
                            .w_full()
                            .max_w(px(DETAIL_COLUMN_MAX_WIDTH))
                            .mx_auto()
                            .px(px(page_layout::PAGE_GUTTER))
                            .py_2()
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_size(text_xs)
                            .text_color(colors.fg_muted)
                            .child(compact_status::loading(
                                "commit-history-append-spinner",
                                "Loading more commits…",
                                cx,
                            ))
                            .into_any_element(),
                    )
                    .into_any_element(),
            );
        }

        if let Some(append_error) = &self.history.append_error {
            let weak = cx.weak_entity();
            let selector = if append_error.offline_missing {
                "commit-history-append-offline"
            } else {
                "commit-history-append-error"
            };
            let message = if append_error.offline_missing {
                "Next page is unavailable offline.".to_string()
            } else if append_error.error.retryable {
                append_error.error.title.clone()
            } else {
                commit_page_failure_message(&append_error.query, &append_error.error)
            };
            let show_retry = (append_error.error.retryable || append_error.offline_missing)
                && !self.history.busy()
                && self.can_refresh();
            return Some(
                div()
                    .id(selector)
                    .debug_selector(move || selector.into())
                    .flex_none()
                    .w_full()
                    .border_t_1()
                    .border_color(colors.border)
                    .child(
                        div()
                            .w_full()
                            .max_w(px(DETAIL_COLUMN_MAX_WIDTH))
                            .mx_auto()
                            .px(px(page_layout::PAGE_GUTTER))
                            .py_2()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .text_size(text_xs)
                            .text_color(colors.fg_muted)
                            .child(
                                Icon::new(if append_error.offline_missing {
                                    IconName::CloudOff
                                } else {
                                    IconName::TriangleAlert
                                })
                                .size(IconSize::Xs)
                                .color(
                                    if append_error.offline_missing {
                                        colors.fg_subtle
                                    } else {
                                        colors.warning
                                    },
                                ),
                            )
                            .child(
                                div()
                                    .debug_selector(|| "commit-history-append-error-message".into())
                                    .min_w_0()
                                    .child(message),
                            )
                            .when(show_retry, |row| {
                                row.child(render_text_link(
                                    "commit-history-append-retry",
                                    "commit-history-append-retry",
                                    "Retry",
                                    "Retry loading more commits",
                                    colors.link,
                                    colors.link,
                                    FontWeight::MEDIUM,
                                    Rc::new(move |_, cx| {
                                        let _ = weak
                                            .update(cx, |page, cx| page.retry_history_append(cx));
                                    }),
                                    cx,
                                ))
                            }),
                    )
                    .into_any_element(),
            );
        }

        None
    }

    fn render_commit_detail(
        &mut self,
        commit: &CommitEntry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let now_ms = self.now_ms();
        let reduced = cx.reduce_motion();
        self.history.detail_motion.tick(Instant::now(), reduced);
        if self.history.detail_bars.dragging().is_some() && !cx.has_active_drag() {
            self.history
                .detail_bars
                .settle(&self.history.detail_motion, now_ms, reduced);
        }
        let opacity = self.history.detail_bars.opacity(now_ms);
        if self.history.detail_bars.is_animating() || self.history.detail_motion.is_animating() {
            window.request_animation_frame();
        }

        let theme = cx.theme();
        let colors = theme.colors.clone();
        let radius_md = theme.radius(Radius::Md);
        let radius_sm = theme.radius(Radius::Sm);
        let text_lg = theme.text_size(TextSize::Lg);
        let text_sm = theme.text_size(TextSize::Sm);
        let text_xs = theme.text_size(TextSize::Xs);
        let mono = theme.mono_family.clone();

        let sha = commit.sha.clone();
        let copied = self.history.is_copied(&sha);
        let display_author = commit.display_author().to_string();
        let secondary_author = commit
            .author_login
            .as_deref()
            .filter(|login| !login.eq_ignore_ascii_case(&commit.author))
            .map(|_| commit.author.clone());
        let avatar_image = commit
            .author_id
            .and_then(|id| self.history.avatar_images.get(&id).cloned());
        let avatar_shape = if commit.author_is_bot {
            AvatarShape::RoundedSquare
        } else {
            AvatarShape::Circle
        };
        let avatar_el = avatar(
            AvatarView {
                id: "commit-history-detail-avatar",
                selector: "commit-history-detail-avatar",
                image: avatar_image,
                name: &display_author,
                slot: AvatarSlot::Size(AvatarSize::Sm),
                shape: avatar_shape,
            },
            cx,
        );

        let now = SystemTime::now();
        let mut author_bar = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .text_size(text_xs)
            .text_color(colors.fg_muted)
            .child(avatar_el)
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(colors.fg)
                    .child(display_author),
            )
            .children(secondary_author.map(|name| {
                div()
                    .text_color(colors.fg_subtle)
                    .child(format!("({name})"))
            }));

        if let Some(date) = commit.date.as_deref() {
            let relative = relative_time::relative(Some(date), now);
            let exact = format_commit_timestamp(date);
            author_bar = author_bar
                .child(div().text_color(colors.fg_subtle).child("·"))
                .child(
                    div()
                        .id("commit-history-detail-date")
                        .tooltip(ui_tooltip(exact.clone()))
                        .child(format!("{relative} ({exact})")),
                );
        }

        if commit.verified {
            author_bar = author_bar.child(Badge::new("Verified").tone(Tone::Success).outline());
        }

        let mut message_card = div()
            .debug_selector(|| "commit-history-message".into())
            .w_full()
            .min_w_0()
            .rounded(radius_md)
            .border_1()
            .border_color(colors.border)
            .bg(colors.surface)
            .overflow_hidden()
            .child(
                div()
                    .p_4()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .min_w_0()
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .whitespace_normal()
                            .text_size(text_lg)
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(colors.fg)
                            .child(commit.subject().to_string()),
                    )
                    .child(author_bar),
            );

        if let Some(body) = commit.body() {
            message_card = message_card.child(
                div()
                    .debug_selector(|| "commit-history-body".into())
                    .w_full()
                    .min_w_0()
                    .border_t_1()
                    .border_color(colors.border)
                    .bg(colors.bg)
                    .px_4()
                    .py_3()
                    .font_family(mono.clone())
                    .text_size(text_sm)
                    .text_color(colors.fg)
                    .whitespace_normal()
                    .child(script_runs::styled_code(body.to_owned(), [])),
            );
        }

        let copy_sha = sha.clone();
        let copy_sha_key = sha.clone();
        let copy_weak = cx.weak_entity();
        let copy_weak_key = copy_weak.clone();
        let detail_copy_button = div()
            .id("commit-history-detail-copy")
            .debug_selector(|| "commit-history-detail-copy".into())
            .role(gpui::Role::Button)
            .aria_label(if copied {
                "Copied full commit SHA"
            } else {
                "Copy full commit SHA"
            })
            .tooltip(ui_tooltip(if copied {
                "Copied full SHA"
            } else {
                "Copy full SHA"
            }))
            .tab_index(0)
            .flex_none()
            .flex()
            .items_center()
            .gap_1p5()
            .px_2p5()
            .py_1()
            .rounded(radius_sm)
            .border_1()
            .border_color(if copied {
                colors.success.opacity(0.6)
            } else {
                colors.border
            })
            .bg(if copied {
                colors.success_subtle
            } else {
                colors.bg
            })
            .text_size(text_xs)
            .font_weight(FontWeight::MEDIUM)
            .text_color(if copied {
                colors.success
            } else {
                colors.fg_muted
            })
            .when(!copied, |el| {
                let hover_bg = colors.hover;
                let border_strong = colors.border_strong;
                let fg = colors.fg;
                el.hover(move |style| {
                    style
                        .bg(hover_bg)
                        .border_color(border_strong)
                        .text_color(fg)
                })
            })
            .focus_visible({
                let focus = colors.focus;
                move |style| style.border_color(focus)
            })
            .cursor_pointer()
            .on_click(move |_, _, cx| {
                let _ = copy_weak.update(cx, |page, cx| {
                    page.copy_commit_sha(copy_sha.clone(), cx);
                });
            })
            .on_key_down(move |event: &KeyDownEvent, _, cx| {
                if activation_key(event) {
                    cx.stop_propagation();
                    let _ = copy_weak_key.update(cx, |page, cx| {
                        page.copy_commit_sha(copy_sha_key.clone(), cx);
                    });
                }
            })
            .child(
                Icon::new(if copied {
                    IconName::Check
                } else {
                    IconName::Copy
                })
                .size(IconSize::Xs),
            )
            .child(if copied { "Copied" } else { "Copy SHA" });

        let mut metadata_card = div()
            .w_full()
            .min_w_0()
            .rounded(radius_md)
            .border_1()
            .border_color(colors.border)
            .bg(colors.surface)
            .px_4()
            .py_3()
            .flex()
            .flex_col()
            .gap_2p5()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .min_w_0()
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .flex_none()
                                    .w(px(56.0))
                                    .text_size(text_xs)
                                    .text_color(colors.fg_muted)
                                    .child("Commit"),
                            )
                            .child(
                                div()
                                    .debug_selector(|| "commit-history-sha".into())
                                    .min_w_0()
                                    .font_family(mono.clone())
                                    .text_size(text_xs)
                                    .text_color(colors.fg)
                                    .child(sha),
                            ),
                    )
                    .child(detail_copy_button),
            );

        if !commit.parents.is_empty() {
            let parents_label = if commit.parents.len() == 1 {
                "Parent"
            } else {
                "Parents"
            };
            let parent_chips = commit.parents.iter().enumerate().map(|(idx, parent_sha)| {
                let short = parent_sha[..parent_sha.len().min(7)].to_string();
                let loaded = self.history.entry_by_sha(parent_sha).is_some();
                let parent_copied = self.history.is_copied(parent_sha);
                let tooltip = if loaded {
                    format!("Open parent commit {short}")
                } else if parent_copied {
                    format!("Copied parent SHA {short}")
                } else {
                    format!("Copy parent SHA · {short}")
                };
                let target_sha = parent_sha.clone();
                let target_sha_key = parent_sha.clone();
                let weak = cx.weak_entity();
                let weak_key = weak.clone();
                let selector = format!("commit-history-parent-{idx}");
                div()
                    .id(SharedString::from(selector.clone()))
                    .debug_selector(move || selector.clone())
                    .role(gpui::Role::Button)
                    .aria_label(tooltip.clone())
                    .tooltip(ui_tooltip(tooltip))
                    .tab_index(0)
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap_1()
                    .px_2()
                    .py(px(3.0))
                    .rounded(radius_sm)
                    .border_1()
                    .border_color(if parent_copied {
                        colors.success.opacity(0.6)
                    } else {
                        colors.border
                    })
                    .bg(if parent_copied {
                        colors.success_subtle
                    } else {
                        colors.bg
                    })
                    .font_family(mono.clone())
                    .text_size(text_xs)
                    .text_color(if parent_copied {
                        colors.success
                    } else if loaded {
                        colors.link
                    } else {
                        colors.fg_muted
                    })
                    .hover({
                        let hover_bg = colors.hover;
                        let border_strong = colors.border_strong;
                        move |style| style.bg(hover_bg).border_color(border_strong)
                    })
                    .focus_visible({
                        let focus = colors.focus;
                        move |style| style.border_color(focus)
                    })
                    .cursor_pointer()
                    .on_click(move |_, _, cx| {
                        let _ = weak.update(cx, |page, cx| {
                            if loaded {
                                page.show_commit(&target_sha, cx);
                            } else {
                                page.copy_commit_sha(target_sha.clone(), cx);
                            }
                        });
                    })
                    .on_key_down(move |event: &KeyDownEvent, _, cx| {
                        if activation_key(event) {
                            cx.stop_propagation();
                            let _ = weak_key.update(cx, |page, cx| {
                                if loaded {
                                    page.show_commit(&target_sha_key, cx);
                                } else {
                                    page.copy_commit_sha(target_sha_key.clone(), cx);
                                }
                            });
                        }
                    })
                    .child(short)
            });

            metadata_card = metadata_card.child(
                div()
                    .border_t_1()
                    .border_color(colors.border)
                    .pt_2p5()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_none()
                            .w(px(56.0))
                            .text_size(text_xs)
                            .text_color(colors.fg_muted)
                            .child(parents_label),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_1p5()
                            .children(parent_chips),
                    ),
            );
        }

        let owner_drag = cx.weak_entity();
        let motion = self.history.detail_motion.clone();
        let bar = scroll::Bar {
            target: &motion,
            id: scroll::BarId {
                owner: cx.entity_id(),
                name: "commit-history-detail-scrollbar-y",
                axis: Axis::Vertical,
            },
            placement: scroll::Placement::overlay(1.5, scroll::LIST_BAR_LANE),
            style: scroll::Style::DEFAULT,
            opacity,
            on_drag: Rc::new(move |axis, dragging, _, cx| {
                let _ = owner_drag.update(cx, |page, cx| {
                    let now = page.now_ms();
                    if page.history.detail_bars.drag(
                        &page.history.detail_motion,
                        axis,
                        dragging,
                        now,
                        cx.reduce_motion(),
                    ) {
                        cx.notify();
                    }
                });
            }),
        }
        .render(cx);

        div()
            .id("commit-history-detail-viewport")
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_hidden()
            .on_hover(cx.listener(|page, hovered, _, cx| {
                let now = page.now_ms();
                if page
                    .history
                    .detail_bars
                    .hover(*hovered, now, cx.reduce_motion())
                {
                    cx.notify();
                }
            }))
            .child(
                div()
                    .id("commit-history-detail")
                    .debug_selector(|| "commit-history-detail".into())
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left_0()
                    .right(px(scroll::LIST_BAR_LANE))
                    .overflow_y_scroll()
                    .track_scroll(&self.history.detail_scroll)
                    .child(
                        div()
                            .w_full()
                            .max_w(px(DETAIL_COLUMN_MAX_WIDTH))
                            .mx_auto()
                            .px(px(page_layout::PAGE_GUTTER))
                            .py_4()
                            .flex()
                            .flex_col()
                            .gap_3()
                            .min_w_0()
                            .child(message_card)
                            .child(metadata_card),
                    ),
            )
            .child(scroll::wheel_overlay_with(
                "commit-history-detail",
                scroll::WheelAxes::Vertical,
                motion,
                Instant::now,
            ))
            .child(bar)
            .into_any_element()
    }

    fn history_back(&mut self, cx: &mut Context<Self>) {
        if self.history.detail.take().is_some() {
            self.history.focus_list = true;
            scroll::cancel_region(&mut self.history.detail_bars, &self.history.detail_motion);
        } else {
            self.history.open = false;
            self.history.pending = None;
            self.history.error = None;
            self.history.cancel_interactions();
            self.plan_numbered_prefetch(cx);
        }
        cx.notify();
    }

    fn history_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(focus) = self.history.list_focus.as_ref() else {
            return;
        };
        if !focus.is_focused(window) || self.history.entries.is_empty() {
            return;
        }
        let key = event.keystroke.key.as_str();
        let mods = &event.keystroke.modifiers;

        // `c` or Ctrl/Cmd+C copies the selected commit's full SHA.
        let copy_chord = !event.is_held
            && key.eq_ignore_ascii_case("c")
            && (mods == &Modifiers::none()
                || (mods.secondary(cx) && !mods.alt && !mods.shift)
                || (mods.control && !mods.alt && !mods.shift && !mods.platform));
        if copy_chord {
            if let Some(sha) = self
                .history
                .selected
                .and_then(|idx| self.history.entry(idx))
                .map(|entry| entry.sha.clone())
            {
                cx.stop_propagation();
                self.copy_commit_sha(sha, cx);
            }
            return;
        }

        if mods.modified() {
            return;
        }

        let last = self.history.entries.len() - 1;
        let current = self.history.selected.map(|idx| idx.min(last));
        let next_index = match key {
            "up" => current.unwrap_or(0).saturating_sub(1),
            "down" => current.map_or(0, |idx| (idx + 1).min(last)),
            "pageup" => current.unwrap_or(0).saturating_sub(KEYBOARD_PAGE_STEP),
            "pagedown" => current.map_or(0, |idx| (idx + KEYBOARD_PAGE_STEP).min(last)),
            "home" => 0,
            "end" => last,
            "enter" | "space" if !event.is_held => {
                if let Some(sha) = self
                    .history
                    .selected
                    .and_then(|idx| self.history.entry(idx))
                    .map(|entry| entry.sha.clone())
                {
                    cx.stop_propagation();
                    self.show_commit(&sha, cx);
                }
                return;
            }
            _ => return,
        };

        cx.stop_propagation();
        self.history.selected = Some(next_index);
        self.history.list_motion.cancel();
        match key {
            "home" => {
                self.history.list_state.scroll_to(gpui::ListOffset {
                    item_ix: 0,
                    offset_in_item: px(0.0),
                });
            }
            "end" => {
                self.history.list_state.scroll_to_end();
            }
            _ => {
                let target_ix = if next_index == 0 {
                    Some(0)
                } else {
                    self.history.list_item_index_for_entry(next_index)
                };
                if let Some(item_ix) = target_ix {
                    let scroll = &self.history.list_state;
                    let viewport = scroll.viewport_bounds();
                    let visible = scroll.bounds_for_item(item_ix).is_some_and(|bounds| {
                        bounds.top() >= viewport.top() && bounds.bottom() <= viewport.bottom()
                    });
                    if !visible {
                        if scroll.bounds_for_item(item_ix).is_some() {
                            scroll.scroll_to_reveal_item(item_ix);
                        } else {
                            scroll.scroll_to(gpui::ListOffset {
                                item_ix,
                                offset_in_item: px(0.0),
                            });
                        }
                    }
                }
            }
        }
        self.maybe_load_more_history(cx);
        cx.notify();
    }

    pub(super) fn show_commit(&mut self, sha: &str, cx: &mut Context<Self>) {
        self.check_authorization(cx);
        if self.history.open && self.history.entry_by_sha(sha).is_some() {
            self.history.detail = Some(sha.to_string());
            self.history.focus_detail = true;
            self.history.detail_motion.cancel();
            self.history
                .detail_scroll
                .set_offset(point(px(0.0), px(0.0)));
            cx.notify();
        }
    }

    fn open_commit_link(&mut self, sha: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.check_authorization(cx);
        if !self.history.open || self.history.detail.as_deref() != Some(sha) || !self.can_refresh()
        {
            return;
        }
        if let Some((repository, _)) = &self.history.scope {
            let locator = repository.locator();
            let mut url = reqwest::Url::parse("https://github.com").expect("GitHub web origin");
            url.path_segments_mut().expect("GitHub web path").extend([
                locator.owner(),
                locator.name(),
                "commit",
                sha,
            ]);
            self.emit(PageAction::OpenExternal(url.to_string()), window, cx);
        }
    }
}

fn cached_page_row(
    query: CommitQuery,
    error: PageError,
    owner: gpui::WeakEntity<RepositoryPage>,
    cx: &App,
) -> impl IntoElement {
    let page = query.page();
    let row = div().id(("cached-history-page", page as usize));
    if error.retryable {
        row.child(cached_page_feedback(query, error, owner))
    } else {
        row.debug_selector(move || format!("cached-history-page-detail-{page}"))
            .text_size(cx.theme().text_size(TextSize::Sm))
            .child(commit_page_failure_message(&query, &error))
    }
}

fn cached_page_feedback(
    query: CommitQuery,
    error: PageError,
    owner: gpui::WeakEntity<RepositoryPage>,
) -> AnyElement {
    let scope = format!("commit page {}", query.page());
    if error.retryable {
        let reason = error.detail.unwrap_or(error.title);
        compact_status::retry(
            "commit-history-retry-cached-page",
            &scope,
            reason,
            false,
            move |_, cx| {
                let _ = owner.update(cx, |page, cx| page.request_history(query.clone(), cx));
            },
        )
    } else {
        compact_status::explanation(
            ("commit-history-cached-page-error", query.page() as usize),
            "commit-history-cached-page-error",
            "Cached page refresh failed",
            commit_page_failure_message(&query, &error),
            None,
        )
    }
}

pub(super) fn commit_page_failure_message(query: &CommitQuery, error: &PageError) -> String {
    let mut message = format!("Commit page {}. {}", query.page(), error.title);
    if let Some(detail) = &error.detail {
        message.push(' ');
        message.push_str(detail);
    }
    message
}

fn status_banner(
    selector: &'static str,
    content: impl IntoElement,
    cx: &Context<RepositoryPage>,
) -> AnyElement {
    div()
        .id(selector)
        .debug_selector(move || selector.into())
        .flex_none()
        .w_full()
        .pr(px(scroll::LIST_BAR_LANE))
        .border_b_1()
        .border_color(cx.theme().colors.border)
        .child(
            div()
                .w_full()
                .max_w(px(DETAIL_COLUMN_MAX_WIDTH))
                .mx_auto()
                .px(px(page_layout::PAGE_GUTTER))
                .py_2()
                .child(content),
        )
        .into_any_element()
}

fn activation_key(event: &KeyDownEvent) -> bool {
    !event.is_held
        && event.keystroke.modifiers == Modifiers::none()
        && matches!(event.keystroke.key.as_str(), "enter" | "space")
}

fn author_tooltip(entry: &CommitEntry) -> String {
    match entry.author_login.as_deref() {
        Some(login) if !login.eq_ignore_ascii_case(&entry.author) => {
            format!("{} (@{login})", entry.author)
        }
        Some(login) => format!("@{login}"),
        None => entry.author.clone(),
    }
}

fn format_commit_timestamp(raw: &str) -> String {
    match chrono::DateTime::parse_from_rfc3339(raw) {
        Ok(dt) => dt.naive_utc().format("%b %-d, %Y · %H:%M UTC").to_string(),
        Err(_) => raw.to_string(),
    }
}
