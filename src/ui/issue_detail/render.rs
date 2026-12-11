//! Presentation helpers for [`IssueDetailView`].

use std::cell::Cell;
use std::rc::Rc;
use std::time::Instant;

use ely_core::{
    buttons::{Button, ButtonVariant},
    motion::Spinner,
    primitives::{FocusRing, Icon, IconName},
    theme::{ActiveTheme, AvatarSize, ControlSize, IconSize, Radius, TextSize},
};
use gpui::{
    AnyElement, Bounds, Context, Focusable, FontWeight, InteractiveElement, IntoElement,
    KeyDownEvent, Modifiers, ParentElement, Pixels, Role, SharedString, StatefulInteractiveElement,
    Styled, div, prelude::*, px,
};

use crate::domain::error::GitHubError;
use crate::domain::issue_detail::{IssueDetail, IssueDetailError, TimelineReferenceTarget};
use crate::ui::avatar::{AvatarShape, AvatarSlot};
use crate::ui::compact_status;
use crate::ui::detail_timeline::{
    TimelineNavigation, continue_at_end, handle_scroll_key, render_timeline, separator,
};
use crate::ui::page_layout::{PAGE_BOTTOM, PAGE_GUTTER, PAGE_TOP};
use crate::ui::relative_time;
use crate::ui::scroll::{self, Bar, BarId, Placement, Style};
use crate::ui::tooltip::ui_tooltip;
use crate::ui::work_item_chips::{
    DETAIL_COLUMN_MAX_WIDTH, issue_planning_status_chip, planning_status_chip, render_description,
    render_label_row, render_state_chip, render_text_link, state_chip_palette,
};

use super::controller::CommentsRequestMode;
use super::{IssueDetailAction, IssueDetailView};

impl IssueDetailView {
    pub(super) fn render_page(
        &self,
        current: bool,
        opacity: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let text_sm = cx.theme().text_size(TextSize::Sm);
        let colors = cx.theme().colors.clone();

        if !current {
            return div()
                .debug_selector(|| "issue-detail-account-changed".into())
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(colors.surface)
                .text_color(colors.fg_subtle)
                .text_size(text_sm)
                .child("Account changed")
                .into_any_element();
        }

        let content: AnyElement =
            if let Some(issue) = &self.controller.issue {
                self.render_loaded_issue(issue, cx)
            } else {
                let inner: AnyElement =
                    if self.controller.issue_busy {
                        div()
                            .debug_selector(|| "issue-detail-loading".into())
                            .w_full()
                            .py_12()
                            .flex()
                            .flex_col()
                            .items_center()
                            .justify_center()
                            .gap_3()
                            .child(Spinner::new("issue-detail-spinner").size(IconSize::Md))
                            .child(div().text_size(text_sm).text_color(colors.fg_muted).child(
                                format!("Loading {}…", self.controller.locator.display_slug()),
                            ))
                            .into_any_element()
                    } else if let Some(error) = &self.controller.issue_error {
                        self.render_issue_error(error, cx)
                    } else if self.controller.needs_revalidation() {
                        // A retired reading whose reload is blocked by a pending write: keep the
                        // reading state rather than claiming the issue could not be loaded.
                        div()
                            .debug_selector(|| "issue-detail-loading".into())
                            .w_full()
                            .py_12()
                            .flex()
                            .flex_col()
                            .items_center()
                            .justify_center()
                            .gap_3()
                            .child(Spinner::new("issue-detail-spinner").size(IconSize::Md))
                            .child(div().text_size(text_sm).text_color(colors.fg_muted).child(
                                format!("Loading {}…", self.controller.locator.display_slug()),
                            ))
                            .into_any_element()
                    } else {
                        div()
                            .debug_selector(|| "issue-detail-unavailable".into())
                            .w_full()
                            .py_12()
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_color(colors.fg_subtle)
                            .child("Issue could not be loaded.")
                            .into_any_element()
                    };
                div()
                    .w_full()
                    .max_w(px(DETAIL_COLUMN_MAX_WIDTH))
                    .mx_auto()
                    .px(px(PAGE_GUTTER + 8.0))
                    .pt(px(PAGE_TOP))
                    .pb(px(PAGE_BOTTOM + 24.0))
                    .child(inner)
                    .into_any_element()
            };

        let weak = cx.entity().downgrade();
        let on_drag: scroll::OnDragging = Rc::new(move |axis, active, _, cx| {
            let _ = weak.update(cx, |view, cx| {
                view.bars.drag(
                    &view.motion,
                    axis,
                    active,
                    view.clock.elapsed().as_millis() as u64,
                    cx.reduce_motion(),
                );
                cx.notify();
            });
        });
        let bar = Bar {
            target: &self.motion,
            id: BarId {
                owner: cx.entity_id(),
                name: "issue-detail-scrollbar",
                axis: gpui::Axis::Vertical,
            },
            placement: Placement::overlay(1.5, scroll::LIST_BAR_LANE),
            style: Style::DEFAULT,
            opacity,
            on_drag,
        }
        .render(cx);

        let weak = cx.entity().downgrade();
        let lease_key = format!("issue-detail-visible-{}", cx.entity_id().as_u64());
        let lease = gpui::canvas(
            move |_, window, cx| {
                let weak = weak.clone();
                window.use_keyed_state(lease_key.clone(), cx, move |_, lease| {
                    lease
                        .on_release(move |_, cx| {
                            let _ = weak.update(cx, |view, _| {
                                scroll::cancel_region(&mut view.bars, &view.motion);
                            });
                        })
                        .detach();
                });
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size(px(0.0));

        let weak = cx.weak_entity();
        let can_continue = self.can_continue_activity();
        div()
            .id("issue-detail-root")
            .debug_selector(|| "issue-detail".into())
            .track_focus(&self.focus)
            .size_full()
            .relative()
            .overflow_hidden()
            .bg(colors.surface)
            .text_color(colors.fg)
            .text_size(text_sm)
            .child(
                div()
                    .id("issue-detail-viewport")
                    .debug_selector(|| "issue-detail-viewport".into())
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .child(div().w_full().min_w_0().child(content)),
            )
            .child(scroll::wheel_overlay_with(
                "issue-detail-wheel",
                scroll::WheelAxes::Vertical,
                self.motion.clone(),
                Instant::now,
            ))
            .when(can_continue, |root| {
                root.child(continue_at_end(self.scroll.clone(), move |_, cx| {
                    let _ = weak.update(cx, |view, cx| {
                        if view.can_continue_activity() {
                            view.request_comments(CommentsRequestMode::Append, cx);
                        }
                    });
                }))
            })
            .child(bar)
            .child(lease)
            .on_key_down(cx.listener(|view, event, window, cx| {
                let editing_duplicate = view.duplicate_prompt.as_ref().is_some_and(|prompt| {
                    prompt
                        .input
                        .read(cx)
                        .focus_handle(cx)
                        .contains_focused(window, cx)
                });
                if !editing_duplicate {
                    handle_scroll_key(event, &view.scroll, &view.motion, window, cx);
                }
            }))
            .on_hover(cx.listener(|view, hovered, _, cx| {
                if view.bars.hover(
                    *hovered,
                    view.clock.elapsed().as_millis() as u64,
                    cx.reduce_motion(),
                ) {
                    cx.notify();
                }
            }))
            .into_any_element()
    }

    fn render_loaded_issue(&self, issue: &IssueDetail, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors.clone();
        let mono = cx.theme().mono_family.clone();
        let text_sm = cx.theme().text_size(TextSize::Sm);
        let text_xl = cx.theme().text_size(TextSize::Xl);
        let context = self.controller.context().clone();

        // Top bar: repository link + #number + state badge + provenance controls.
        let repo_label = format!("{}/{}", issue.repository.owner(), issue.repository.name());
        let repo_locator = issue.repository.clone();
        let repo_context = context.clone();
        let weak_repo = cx.entity().downgrade();
        let repo_link = div().text_size(text_sm).child(render_text_link(
            "issue-detail-repo-link",
            "issue-detail-repo-link",
            repo_label.clone(),
            format!("Open repository {repo_label}"),
            colors.fg_muted,
            colors.fg,
            FontWeight::NORMAL,
            Rc::new(move |window, cx| {
                let _ = weak_repo.update(cx, |view, cx| {
                    view.emit(
                        IssueDetailAction::Repository {
                            context: repo_context.clone(),
                            repository: repo_locator.clone(),
                        },
                        window,
                        cx,
                    );
                });
            }),
            cx,
        ));

        let number_badge = div()
            .debug_selector(|| "issue-detail-number".into())
            .font_family(mono)
            .text_size(text_sm)
            .text_color(colors.fg_subtle)
            .child(format!("#{}", issue.number));

        let state_badge = self.render_status_control(issue, cx);
        let duplicate_badge = issue.duplicate_of.as_ref().map(|target| {
            let slug = target.display_slug(&issue.repository);
            let label = format!("Duplicate of {slug}");
            let ref_target = TimelineReferenceTarget {
                owner: target.owner.clone(),
                repository: target.repository.clone(),
                number: target.number,
                pull_request: false,
            };
            let ref_context = context.clone();
            let weak_dup = cx.entity().downgrade();
            div().text_size(text_sm).child(render_text_link(
                "issue-detail-duplicate-of",
                "issue-detail-duplicate-of",
                label.clone(),
                format!("Open duplicate target {slug}"),
                colors.fg_muted,
                colors.fg,
                FontWeight::NORMAL,
                Rc::new(move |window, cx| {
                    let _ = weak_dup.update(cx, |view, cx| {
                        view.emit(
                            IssueDetailAction::Reference {
                                context: ref_context.clone(),
                                target: ref_target.clone(),
                            },
                            window,
                            cx,
                        );
                    });
                }),
                cx,
            ))
        });

        // The header tracks the issue read. Timeline requests report progress at the tail.
        let refreshing = self.controller.issue_busy;

        let mut meta_row = div()
            .flex()
            .items_center()
            .flex_wrap()
            .justify_between()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .flex_wrap()
                    .gap_2()
                    .child(state_badge)
                    .children(duplicate_badge)
                    .child(repo_link)
                    .child(number_badge),
            );

        let mut right_controls = div().flex().items_center().gap_2();
        if refreshing {
            right_controls = right_controls.child(
                div()
                    .debug_selector(|| "issue-detail-refreshing".into())
                    .size(px(28.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(Spinner::new("issue-detail-refresh-spinner").size(IconSize::Sm)),
            );
        } else if self.controller.comments_busy != Some(CommentsRequestMode::Replace)
            && let Some(error) = &self.controller.issue_error
        {
            if self.controller.issue_origin.revalidation_failed() {
                right_controls = right_controls.child(compact_status::cached(
                    "issue-detail-cached-badge",
                    self.controller
                        .issue_origin
                        .verified_at_ms()
                        .and_then(|stamp| crate::ui::relative_time::snapshot_time(stamp, self.now)),
                    cx,
                ));
            }
            let weak = cx.weak_entity();
            right_controls = right_controls.child(compact_status::retry(
                "issue-detail-cache-retry",
                "issue",
                error_summary(error),
                false,
                move |_, cx| {
                    let _ = weak.update(cx, |view, cx| view.refresh(cx));
                },
            ));
        }
        meta_row = meta_row.child(right_controls);

        // Title
        let title = div()
            .debug_selector(|| "issue-detail-title".into())
            .text_size(text_xl)
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(colors.fg)
            .child(issue.title.clone());

        // Author + opened timestamp + comments count
        let author_line = self.render_author_line(
            "issue-detail-author",
            issue.author.as_ref(),
            "opened",
            &issue.created_at,
            Some(issue.comments_count),
            cx,
        );

        let status_error = self
            .controller
            .status_mutation_error
            .as_ref()
            .map(|message| {
                let weak = cx.entity().downgrade();
                div()
                    .debug_selector(|| "issue-detail-status-error".into())
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .px_3()
                    .py_1p5()
                    .rounded(cx.theme().radius(Radius::Md))
                    .border_1()
                    .border_color(colors.danger)
                    .text_size(cx.theme().text_size(TextSize::Xs))
                    .text_color(colors.danger)
                    .child(div().min_w_0().flex_1().child(message.clone()))
                    .child(
                        Button::new("issue-detail-status-error-dismiss", "Dismiss")
                            .size(ControlSize::Sm)
                            .variant(ButtonVariant::Ghost)
                            .on_click(move |_, _, cx| {
                                let _ = weak.update(cx, |view, cx| view.dismiss_status_error(cx));
                            }),
                    )
            });

        let labels_row = render_label_row("issue-detail", &issue.labels, cx);

        // Issue Body (Markdown Flow or explicit "No description provided.")
        let body_section = render_description(
            "issue-detail-body",
            "issue-detail-empty-body",
            self.body_reader.as_ref().map(|reader| reader.view.clone()),
            "No description provided.",
            &issue.reactions,
            cx,
        );

        let comments_section = self.render_comments_section(cx);

        div()
            .w_full()
            .flex()
            .flex_col()
            .min_w_0()
            .child(
                div()
                    .w_full()
                    .max_w(px(DETAIL_COLUMN_MAX_WIDTH))
                    .mx_auto()
                    .px(px(PAGE_GUTTER + 8.0))
                    .pt(px(PAGE_TOP))
                    .pb_4()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .min_w_0()
                    .child(
                        div()
                            .debug_selector(|| "issue-detail-header".into())
                            .flex()
                            .flex_col()
                            .gap_2()
                            .pb_3()
                            .border_b_1()
                            .border_color(colors.border)
                            .child(meta_row)
                            .children(status_error)
                            .child(title)
                            .child(author_line)
                            .children(labels_row),
                    )
                    .child(body_section),
            )
            .child(separator(cx))
            .child(
                div()
                    .w_full()
                    .max_w(px(DETAIL_COLUMN_MAX_WIDTH))
                    .mx_auto()
                    .px(px(PAGE_GUTTER + 8.0))
                    .pb(px(PAGE_BOTTOM + 24.0))
                    .min_w_0()
                    .child(comments_section),
            )
            .into_any_element()
    }

    fn render_author_line(
        &self,
        id_prefix: &str,
        author: Option<&crate::domain::issue_detail::IssueAuthor>,
        verb: &str,
        timestamp: &str,
        comments_count: Option<u64>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let colors = theme.colors.clone();
        let rel = relative_time::relative(Some(timestamp), self.now);
        let exact = timestamp.to_string();

        let mut row = div()
            .flex()
            .items_center()
            .flex_wrap()
            .gap_2()
            .text_size(theme.text_size(TextSize::Xs))
            .text_color(colors.fg_muted);

        if let Some(author) = author {
            let shape = if author.is_bot() {
                AvatarShape::RoundedSquare
            } else {
                AvatarShape::Circle
            };
            let avatar_el = self.avatars.element_with_shape(
                &format!("{id_prefix}-avatar"),
                &format!("{id_prefix}-avatar"),
                &author.login,
                Self::avatar_key(author),
                AvatarSlot::Size(AvatarSize::Xs),
                shape,
                cx,
            );
            let login = author.login.clone();
            let login_text = author.login.clone();
            let context = self.controller.context().clone();
            let selector = format!("{id_prefix}-login");
            let weak_author = cx.entity().downgrade();
            let author_link = render_text_link(
                SharedString::from(selector.clone()),
                selector,
                login_text.clone(),
                format!("Open profile {login_text}"),
                colors.fg,
                colors.fg,
                FontWeight::MEDIUM,
                Rc::new(move |window, cx| {
                    let _ = weak_author.update(cx, |view, cx| {
                        view.emit(
                            IssueDetailAction::Author {
                                context: context.clone(),
                                login: login.clone(),
                            },
                            window,
                            cx,
                        );
                    });
                }),
                cx,
            );
            row = row.child(avatar_el).child(author_link);
        } else {
            row = row.child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(colors.fg_subtle)
                    .child("ghost"),
            );
        }

        let time_id = format!("{id_prefix}-time");
        row = row.child(verb.to_string()).child(
            div()
                .id(SharedString::from(time_id))
                .text_color(colors.fg_subtle)
                .tooltip(ui_tooltip(exact))
                .child(rel),
        );

        if let Some(count) = comments_count {
            row = row.child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .pl_2()
                    .text_color(colors.fg_subtle)
                    .child(
                        Icon::new(IconName::MessageSquare)
                            .size(IconSize::Xs)
                            .color(colors.fg_subtle),
                    )
                    .child(if count == 1 {
                        "1 comment".to_string()
                    } else {
                        format!("{count} comments")
                    }),
            );
        }

        row.into_any_element()
    }

    fn render_comments_section(&self, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors.clone();
        let text_sm = cx.theme().text_size(TextSize::Sm);
        let mut status = Vec::new();
        let comments_mode = self
            .controller
            .comments_error
            .as_ref()
            .and(self.controller.comments_failed_mode);
        if self.controller.comments_origin.revalidation_failed()
            && comments_mode == Some(CommentsRequestMode::Replace)
            && !self.controller.issue_busy
        {
            status.push(
                compact_status::cached(
                    "issue-detail-comments-cached",
                    self.controller
                        .comments_origin
                        .verified_at_ms()
                        .and_then(|stamp| crate::ui::relative_time::snapshot_time(stamp, self.now)),
                    cx,
                )
                .into_any_element(),
            );
        }
        if comments_mode == Some(CommentsRequestMode::Replace)
            && !self.controller.issue_busy
            && let Some(error) = &self.controller.comments_error
        {
            let weak = cx.weak_entity();
            status.push(
                compact_status::retry(
                    "issue-detail-comments-retry",
                    "activity",
                    error_summary(error),
                    false,
                    move |_, cx| {
                        let _ = weak.update(cx, |view, cx| {
                            view.request_comments(CommentsRequestMode::Replace, cx)
                        });
                    },
                )
                .into_any_element(),
            );
        }
        if self.controller.cached_comments_partial == Some(true)
            && !self.controller.issue_busy
            && self.controller.comments_busy.is_none()
        {
            status.push(compact_status::failed(
                "issue-detail-comments-coverage",
                "Some activity may be missing",
                "Only previously loaded activity is available. Refresh while online to see more.",
                None::<fn(&mut gpui::Window, &mut gpui::App)>,
                Some("issue-detail-comments-partial"),
                cx,
            ));
        }

        let mut section = div()
            .debug_selector(|| "issue-detail-comments".into())
            .flex()
            .flex_col()
            .gap_3();

        if !self.controller.activity.is_empty() {
            let context = self.controller.context().clone();
            let weak = cx.weak_entity();
            section = section.child(render_timeline(
                "issue",
                &self.controller.activity,
                self.now,
                &self.avatars,
                |key| {
                    self.comment_readers
                        .get(&key)
                        .map(|reader| reader.view.clone())
                },
                move |destination| {
                    let weak = weak.clone();
                    let context = context.clone();
                    Rc::new(move |window, cx| {
                        let _ = weak.update(cx, |view, cx| {
                            let action = match &destination {
                                TimelineNavigation::Author(login) => IssueDetailAction::Author {
                                    context: context.clone(),
                                    login: login.clone(),
                                },
                                TimelineNavigation::External(url) => {
                                    IssueDetailAction::External(url.clone())
                                }
                                TimelineNavigation::Reference(target) => {
                                    IssueDetailAction::Reference {
                                        context: context.clone(),
                                        target: target.clone(),
                                    }
                                }
                            };
                            view.emit(action, window, cx);
                        });
                    })
                },
                cx,
            ));
        }

        if !status.is_empty() {
            section = section.child(
                div()
                    .when(self.controller.activity.is_empty(), |row| row.pt_3())
                    .flex()
                    .items_center()
                    .flex_wrap()
                    .gap_2()
                    .children(status),
            );
        }

        if self.controller.activity_confirmed_empty() {
            section = section.child(
                div()
                    .debug_selector(|| "issue-detail-empty-comments".into())
                    .w_full()
                    .pt_4()
                    .text_size(text_sm)
                    .text_color(colors.fg_subtle)
                    .child("No activity yet."),
            );
        }

        // A failed append is retried at the same cursor, beside the loaded comments.
        if comments_mode == Some(CommentsRequestMode::Append)
            && !self.controller.issue_busy
            && let Some(error) = &self.controller.comments_error
        {
            let weak = cx.weak_entity();
            section = section.child(
                div()
                    .debug_selector(|| "issue-detail-comments-append-error".into())
                    .flex()
                    .child(compact_status::retry(
                        "issue-detail-comments-append-retry",
                        "loading more activity",
                        error_summary(error),
                        false,
                        move |_, cx| {
                            let _ = weak.update(cx, |view, cx| {
                                view.request_comments(CommentsRequestMode::Append, cx)
                            });
                        },
                    )),
            );
        }

        let loading = match self.controller.comments_busy {
            Some(CommentsRequestMode::Append) => {
                Some(("issue-comments-append-spinner", "Loading more activity"))
            }
            Some(CommentsRequestMode::Replace) => {
                Some(("issue-comments-loading", "Loading activity"))
            }
            None if !self.controller.comments_loaded && self.controller.issue_busy => {
                Some(("issue-comments-loading", "Loading activity"))
            }
            None => None,
        };
        if let Some((id, label)) = loading {
            section = section.child(
                div()
                    .debug_selector(|| "issue-detail-comments-loading".into())
                    .pt(if self.controller.activity.is_empty() {
                        gpui::rems(1.0)
                    } else {
                        gpui::rems(0.25)
                    })
                    .child(compact_status::loading(id, label, cx)),
            );
        }

        section.into_any_element()
    }

    fn render_issue_error(&self, error: &IssueDetailError, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let colors = theme.colors.clone();
        let (selector, heading, allow_retry) = if error.is_missing() {
            (
                "issue-detail-error-missing",
                "Issue not found or unavailable",
                true,
            )
        } else if matches!(error, IssueDetailError::NotAnIssue) {
            (
                "issue-detail-error-not-an-issue",
                "This item is a pull request, not an issue",
                false,
            )
        } else if error.is_auth_or_permission() {
            (
                "issue-detail-error-permission",
                "Access denied for this issue",
                true,
            )
        } else {
            ("issue-detail-error-failed", "Could not load issue", true)
        };

        div()
            .debug_selector(move || selector.into())
            .w_full()
            .py_12()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_3()
            .child(
                Icon::new(IconName::CircleAlert)
                    .size(IconSize::Lg)
                    .color(colors.danger),
            )
            .child(
                div()
                    .text_size(theme.text_size(TextSize::Base))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(colors.fg)
                    .child(heading),
            )
            .child(
                div()
                    .max_w(px(480.0))
                    .text_align(gpui::TextAlign::Center)
                    .text_size(theme.text_size(TextSize::Sm))
                    .text_color(colors.fg_muted)
                    .child(error_summary(error)),
            )
            .when(allow_retry, |panel| {
                panel.child(
                    Button::new("issue-detail-retry", "Retry")
                        .size(ControlSize::Sm)
                        .on_click(cx.listener(|view, _, _, cx| {
                            view.request_issue(false, cx);
                        })),
                )
            })
            .into_any_element()
    }

    fn render_status_control(&self, issue: &IssueDetail, cx: &mut Context<Self>) -> AnyElement {
        let state_spec = issue_planning_status_chip(
            &issue.state,
            issue.state_reason.as_ref(),
            issue.status.as_ref(),
        );
        let Some(capabilities) = self
            .controller
            .status_capabilities
            .as_ref()
            .filter(|caps| caps.can_edit())
        else {
            return render_state_chip(&state_spec, "issue-detail-state", cx);
        };

        let theme = cx.theme();
        let colors = theme.colors.clone();
        let palette = state_chip_palette(state_spec.visual, &colors);
        let height = theme.control_height(ControlSize::Sm) * 0.85;
        let busy = self.controller.status_mutation_busy;
        let leading = if busy {
            Spinner::new("issue-detail-status-spinner")
                .size(IconSize::Xs)
                .into_any_element()
        } else {
            state_spec.glyph_with_color(IconSize::Xs, palette.ink)
        };
        let weak_click = cx.entity().downgrade();
        let weak_key = cx.entity().downgrade();
        let trigger = div()
            .id("issue-detail-state")
            .debug_selector(|| "issue-detail-state".into())
            .role(Role::Button)
            .aria_label(format!("{}. Change issue status", state_spec.aria_label))
            .track_focus(&self.status_trigger_focus)
            .when(!busy, |el| el.cursor_pointer())
            .flex()
            .flex_none()
            .items_center()
            .gap_1()
            .h(height)
            .px_2p5()
            .rounded_full()
            .border_1()
            .border_color(palette.border)
            .bg(palette.fill)
            .focus_ring(cx)
            .text_size(theme.text_size(TextSize::Xs))
            .font_weight(FontWeight::MEDIUM)
            .text_color(palette.ink)
            .on_click(move |_, window, cx| {
                cx.stop_propagation();
                let _ = weak_click.update(cx, |view, cx| view.toggle_status_menu(window, cx));
            })
            .on_key_down(move |event: &KeyDownEvent, window, cx| {
                if !event.is_held
                    && event.keystroke.modifiers == Modifiers::none()
                    && matches!(event.keystroke.key.as_str(), "enter" | "space")
                {
                    cx.stop_propagation();
                    let _ = weak_key.update(cx, |view, cx| view.toggle_status_menu(window, cx));
                }
            })
            .child(leading)
            .child(state_spec.label.clone())
            .child(
                Icon::new(IconName::ChevronDown)
                    .size(IconSize::Xs)
                    .color(palette.ink),
            );

        div()
            .debug_selector(|| "issue-detail-status-trigger".into())
            .relative()
            .flex()
            .flex_none()
            .child(trigger)
            .when(self.status_menu_open, |wrapper| {
                let trigger_bounds = Rc::new(Cell::new(None));
                let menu = self.render_status_menu(issue, capabilities, trigger_bounds.clone(), cx);
                let weak = cx.weak_entity();
                wrapper
                    .on_children_prepainted(move |children, window, cx| {
                        let visible_trigger = children[0].intersect(&window.content_mask().bounds);
                        if visible_trigger.is_empty() {
                            let weak = weak.clone();
                            window.defer(cx, move |window, cx| {
                                let _ = weak.update(cx, |view, cx| {
                                    view.close_status_menu_offscreen(window, cx);
                                });
                            });
                        } else {
                            trigger_bounds.set(Some(visible_trigger));
                        }
                    })
                    .child(
                        div()
                            .absolute()
                            .left_0()
                            .top(gpui::relative(1.0))
                            .mt_1()
                            .child(gpui::deferred(
                                gpui::anchored()
                                    .snap_to_window_with_margin(px(8.0))
                                    .child(menu),
                            )),
                    )
            })
            .into_any_element()
    }

    fn render_status_menu(
        &self,
        issue: &IssueDetail,
        capabilities: &crate::domain::issue_detail::IssueStatusCapabilities,
        trigger_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let colors = theme.colors.clone();
        let radius = theme.radius(Radius::Md);
        let text_sm = theme.text_size(TextSize::Sm);
        let text_xs = theme.text_size(TextSize::Xs);
        let busy = self.controller.status_mutation_busy;
        let weak = cx.weak_entity();

        let panel_body: AnyElement = if let Some(prompt) = &self.duplicate_prompt {
            let has_text = !prompt.input.read(cx).text().trim().is_empty();
            let weak_back = cx.entity().downgrade();
            let weak_submit = cx.entity().downgrade();
            div()
                .debug_selector(|| "issue-detail-duplicate-form".into())
                .w(px(280.0))
                .p_2p5()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .text_size(text_sm)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(colors.fg)
                        .child("Mark as duplicate of"),
                )
                .child(
                    div()
                        .text_size(text_xs)
                        .text_color(colors.fg_muted)
                        .child("Enter an issue number like #123 or owner/repo#123."),
                )
                .child(prompt.input.clone())
                .children(prompt.error.as_ref().map(|message| {
                    div()
                        .debug_selector(|| "issue-detail-duplicate-error".into())
                        .text_size(text_xs)
                        .text_color(colors.danger)
                        .child(message.clone())
                }))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_end()
                        .gap_1p5()
                        .child(
                            Button::new("issue-detail-duplicate-back", "Back")
                                .size(ControlSize::Sm)
                                .variant(ButtonVariant::Ghost)
                                .on_click(move |_, window, cx| {
                                    let _ = weak_back.update(cx, |view, cx| {
                                        view.cancel_duplicate_prompt(window, cx)
                                    });
                                }),
                        )
                        .child(
                            div()
                                .debug_selector(|| "issue-detail-duplicate-submit".into())
                                .child(
                                    Button::new(
                                        "issue-detail-duplicate-submit",
                                        "Mark as duplicate",
                                    )
                                    .size(ControlSize::Sm)
                                    .disabled(!has_text || busy)
                                    .on_click(
                                        move |_, window, cx| {
                                            let _ = weak_submit.update(cx, |view, cx| {
                                                view.submit_duplicate_prompt(window, cx)
                                            });
                                        },
                                    ),
                                ),
                        ),
                )
                .into_any_element()
        } else {
            div()
                .w(px(220.0))
                .py_1()
                .flex()
                .flex_col()
                .children(capabilities.available_statuses.iter().map(|option| {
                    let selected = option.matches_current(issue.status.as_ref());
                    let selectable = !busy
                        && capabilities.can_select(&issue.state, issue.status.as_ref(), option);
                    let spec = planning_status_chip(option, None, None);
                    let selector = format!(
                        "issue-detail-status-option-{}",
                        status_option_slug(&option.name)
                    );
                    let option_click = option.clone();
                    let option_key = option.clone();
                    let weak_click = cx.entity().downgrade();
                    let weak_key = cx.entity().downgrade();
                    let mut row = div()
                        .id(SharedString::from(selector.clone()))
                        .debug_selector(move || selector.clone())
                        .role(Role::MenuItem)
                        .aria_label(option.name.clone())
                        .px_2()
                        .py_1p5()
                        .mx_1()
                        .rounded(theme.radius(Radius::Sm))
                        .flex()
                        .items_center()
                        .gap_2()
                        .text_size(text_sm)
                        .text_color(if selectable {
                            colors.fg
                        } else {
                            colors.fg_subtle
                        })
                        .child(
                            div()
                                .w(px(14.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .children(selected.then(|| {
                                    Icon::new(IconName::Check)
                                        .size(IconSize::Xs)
                                        .color(colors.fg_muted)
                                })),
                        )
                        .child(spec.glyph(IconSize::Sm, &colors))
                        .child(div().min_w_0().truncate().child(option.name.clone()));
                    if selectable {
                        row = row
                            .tab_index(0)
                            .cursor_pointer()
                            .focus_ring(cx)
                            .hover(|style| style.bg(colors.hover))
                            .on_click(move |_, window, cx| {
                                cx.stop_propagation();
                                let option = option_click.clone();
                                let _ = weak_click.update(cx, |view, cx| {
                                    view.select_status_option(option, window, cx)
                                });
                            })
                            .on_key_down(move |event: &KeyDownEvent, window, cx| {
                                if !event.is_held
                                    && event.keystroke.modifiers == Modifiers::none()
                                    && matches!(event.keystroke.key.as_str(), "enter" | "space")
                                {
                                    cx.stop_propagation();
                                    let option = option_key.clone();
                                    let _ = weak_key.update(cx, |view, cx| {
                                        view.select_status_option(option, window, cx)
                                    });
                                }
                            });
                    } else {
                        row = row.opacity(0.5).tooltip(ui_tooltip(
                            "Requires permission to close or reopen this issue",
                        ));
                    }
                    row
                }))
                .into_any_element()
        };

        div()
            .id("issue-detail-status-menu")
            .debug_selector(|| "issue-detail-status-menu".into())
            .role(Role::Menu)
            .track_focus(&self.status_menu_focus)
            .rounded(radius)
            .border_1()
            .border_color(colors.border)
            .bg(colors.surface)
            .shadow_md()
            .block_mouse_except_scroll()
            .on_mouse_down_out(move |event, window, cx| {
                // Leave the trigger press to its toggle handler. Other controls still receive
                // their own pointer events after capture dismisses the menu.
                if !trigger_bounds
                    .get()
                    .is_some_and(|bounds| bounds.contains(&event.position))
                {
                    let _ = weak.update(cx, |view, cx| view.close_status_menu(window, cx));
                }
            })
            .child(panel_body)
            .into_any_element()
    }
}

fn status_option_slug(name: &str) -> String {
    name.trim()
        .to_ascii_lowercase()
        .chars()
        .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '-' })
        .collect()
}

pub(super) fn error_summary(error: &IssueDetailError) -> String {
    match error {
        IssueDetailError::NotAnIssue => {
            "GitHub returned a pull request for this number instead of an issue.".into()
        }
        IssueDetailError::Gone => {
            "This issue was deleted or issues are disabled in this repository.".into()
        }
        IssueDetailError::GitHub(GitHubError::NotFound) => {
            "The issue does not exist or your current account does not have access to it.".into()
        }
        IssueDetailError::GitHub(GitHubError::Unauthorized) => {
            "Your token was rejected. Re-authenticate or replace the PAT in Settings.".into()
        }
        IssueDetailError::GitHub(GitHubError::Forbidden) => {
            "Your current token does not have permission to read this issue.".into()
        }
        IssueDetailError::GitHub(GitHubError::SsoRequired { .. }) => {
            "Organization SSO authorization is required to read this issue.".into()
        }
        IssueDetailError::GitHub(GitHubError::RateLimited { retry }) => match retry.seconds {
            Some(seconds) => format!("GitHub rate limit reached. Retry after {seconds}s."),
            None => "GitHub rate limit reached. Try again later.".into(),
        },
        IssueDetailError::GitHub(GitHubError::Timeout { seconds }) => {
            format!("Request timed out after {seconds}s.")
        }
        IssueDetailError::GitHub(GitHubError::Network { message }) => {
            format!("Network error: {message}")
        }
        IssueDetailError::GitHub(GitHubError::UnexpectedStatus { status }) => {
            format!("GitHub returned HTTP {status}.")
        }
        other => other.to_string(),
    }
}
