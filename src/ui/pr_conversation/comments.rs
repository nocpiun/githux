use std::collections::HashSet;
use std::rc::Rc;

use ely_core::{
    buttons::{Button, ButtonVariant},
    data_display::Tone,
    theme::{ActiveTheme, AvatarSize, ControlSize, Radius, TextSize},
};
use gpui::{
    AnyElement, App, Context, FontWeight, IntoElement, ParentElement, SharedString, Styled, Window,
    div, prelude::*,
};

use crate::data::pr_conversation::{LiveComments, Refresh};
use crate::domain::{
    error::GitHubError,
    issue_detail::{IssueAuthor, IssueDetailError},
};
use crate::github::issue_detail::IssueDetailLimits;
use crate::ui::{
    avatar::AvatarSlot,
    badge::Badge,
    compact_status,
    issue_detail::controller::CommentsRequest,
    relative_time,
    tooltip::ui_tooltip,
    work_item_chips::{render_comment_card, render_text_link},
};

use super::{CommentRead, CommentsRequestMode, ConversationAction, ConversationView};

impl ConversationView {
    pub(super) fn request_comments(
        &mut self,
        mode: CommentsRequestMode,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if self.summary().is_none() || self.is_refreshing() {
            return;
        }
        let Some(request) = self.comments.begin_comments(mode) else {
            return;
        };
        self.comments.comments_error = None;
        let online = request.clone();
        let session = self.session.clone();
        let scope = self.cache_scope.clone();
        let collection = self.comment_collection;
        let persist = !self.cached_body;
        let work = self.executor.spawn(async move {
            session
                .refresh_comments(
                    scope,
                    collection,
                    online.cursor,
                    IssueDetailLimits::default(),
                    online.cancel,
                    persist,
                )
                .await
        });
        if let Ok(work) = work {
            self.comment_task = Some(CommentRead { request, work });
            self.ensure_drain_task(window, cx);
        } else {
            self.comments
                .finish_comments(&request, Err(super::request_interrupted().into()));
        }
        cx.notify();
    }

    pub(super) fn finish_comments(
        &mut self,
        request: &CommentsRequest,
        refresh: Refresh<LiveComments, IssueDetailError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.is_current() || !self.cache_is_authorized() {
            self.clear_conversation();
            self.error = Some(GitHubError::StaleContext);
        } else if matches!(&refresh.result, Err(error) if error.is_missing() || error.is_auth_or_permission())
        {
            self.clear_conversation();
            self.error = Some(match refresh.result {
                Err(IssueDetailError::GitHub(error)) => error,
                _ => GitHubError::NotFound,
            });
        } else {
            let result = refresh.result.map(|live| {
                self.comment_collection = live.collection;
                self.clear_comment_history();
                live.page
            });
            if self.cached_comments_partial.is_some()
                && matches!(&result, Err(error) if refresh.no_store || !error.is_transient())
            {
                self.comments.comments.clear();
                self.comments.comments_loaded = false;
                self.clear_comment_history();
            }
            if self.comments.finish_comments(request, result) {
                self.sync_comment_readers(window, cx);
            }
        }
        cx.notify();
    }

    fn clear_comment_history(&mut self) {
        self.cached_comments_partial = None;
        if !self.cached_body {
            self.cache_authorization = None;
        }
    }

    pub(super) fn sync_comment_readers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ids: HashSet<_> = self
            .comments
            .comments
            .iter()
            .map(|comment| comment.id)
            .collect();
        self.comment_readers.retain(|id, _| ids.contains(id));
        for comment in &self.comments.comments {
            let Some(body) = &comment.body else {
                self.comment_readers.remove(&comment.id);
                continue;
            };
            if self
                .comment_readers
                .get(&comment.id)
                .is_some_and(|(text, _)| text == body)
            {
                continue;
            }
            let reader = self.create_reader(body.clone(), window, cx);
            self.comment_readers
                .insert(comment.id, (body.clone(), reader));
        }
    }

    fn render_comment_author_line(
        &self,
        id: u64,
        author: Option<&IssueAuthor>,
        created_at: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let colors = theme.colors.clone();
        let rel = relative_time::relative(Some(created_at), self.now);
        let exact = created_at.to_string();

        let mut row = div()
            .flex()
            .items_center()
            .flex_wrap()
            .gap_2()
            .text_size(theme.text_size(TextSize::Xs))
            .text_color(colors.fg_muted);

        if let Some(author) = author {
            let avatar_el = self.avatars.element(
                &format!("pr-comment-{id}-avatar"),
                &format!("pr-comment-{id}-avatar"),
                &author.login,
                Self::avatar_key(author),
                AvatarSlot::Size(AvatarSize::Xs),
                cx,
            );
            let login = author.login.clone();
            let login_text = author.login.clone();
            let context = self.comments.context().clone();
            let selector = format!("pr-comment-{id}-login");
            let weak = cx.entity().downgrade();
            let author_link = render_text_link(
                SharedString::from(selector.clone()),
                selector,
                login_text.clone(),
                format!("Open profile {login_text}"),
                colors.fg,
                colors.fg,
                FontWeight::MEDIUM,
                Rc::new(move |window, cx| {
                    let _ = weak.update(cx, |view, cx| {
                        view.emit_action(
                            ConversationAction::Author {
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

        row.child("commented")
            .child(
                div()
                    .id(SharedString::from(format!("pr-comment-{id}-time")))
                    .text_color(colors.fg_subtle)
                    .tooltip(ui_tooltip(exact))
                    .child(rel),
            )
            .into_any_element()
    }

    pub(super) fn render_comments(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let colors = theme.colors.clone();
        let radius = theme.radius(Radius::Md);
        let text_base = theme.text_size(TextSize::Base);
        let text_sm = theme.text_size(TextSize::Sm);

        let loaded_count = self.comments.comments.len();
        let total_count = self.summary().and_then(|summary| summary.comments_count);
        let heading_text = match total_count {
            Some(total)
                if self.comments.comments_loaded && loaded_count as u64 != total && total > 0 =>
            {
                format!("Comments ({loaded_count} of {total})")
            }
            Some(total) => format!("Comments ({total})"),
            None if self.proven_complete_comments_count().is_some() => {
                format!("Comments ({loaded_count})")
            }
            None if self.comments.comments_loaded && loaded_count > 0 => {
                format!("Comments ({loaded_count} loaded)")
            }
            None => "Comments".to_string(),
        };

        let mut heading = div().flex().items_center().flex_wrap().gap_2().child(
            div()
                .debug_selector(|| "pr-comments-heading".into())
                .text_size(text_base)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(colors.fg)
                .child(heading_text),
        );
        if self.cached_comments_partial == Some(true) {
            heading = heading.child(
                div()
                    .debug_selector(|| "pr-comments-partial".into())
                    .text_size(text_sm)
                    .text_color(colors.fg_subtle)
                    .child("Previously read comments"),
            );
        }
        if self.cached_comments_partial.is_some() && self.comments.comments_error.is_some() {
            heading = heading.child(Badge::new("Cached").tone(Tone::Neutral));
        }

        let mut content = div()
            .debug_selector(|| "pr-comments-section".into())
            .w_full()
            .flex()
            .flex_col()
            .gap_3()
            .pt_2()
            .child(heading);

        // Surface comment refresh failure near the top of the comments section when cached
        // comments are shown, or inline when no comments are displayed yet.
        if self.pending.is_none()
            && let Some(error) = &self.comments.comments_error
        {
            let view = cx.entity().downgrade();
            let mode = self
                .comments
                .comments_failed_mode
                .unwrap_or(CommentsRequestMode::Replace);
            let label = if self.cached_comments_partial.is_some() {
                "Cached · Comments refresh failed"
            } else {
                "Could not read comments."
            };
            content = content.child(
                div()
                    .w_full()
                    .px_4()
                    .py_3()
                    .rounded(radius)
                    .border_1()
                    .border_color(colors.border)
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_color(colors.fg_subtle)
                    .child(compact_status::failed(
                        "pr-comments-retry",
                        label,
                        error.to_string(),
                        Some(move |window: &mut Window, cx: &mut App| {
                            let _ =
                                view.update(cx, |view, cx| view.request_comments(mode, window, cx));
                        }),
                        Some("pr-comments-retry"),
                        cx,
                    ))
                    .child(label),
            );
        }

        for comment in &self.comments.comments {
            let id = comment.id;
            let author_line = self.render_comment_author_line(
                id,
                comment.author.as_ref(),
                &comment.created_at,
                cx,
            );
            content = content.child(render_comment_card(
                id,
                "pr-comment",
                author_line,
                comment.author_association.as_deref(),
                self.comment_readers
                    .get(&id)
                    .map(|(_, reader)| reader.clone()),
                "Empty comment.",
                cx,
            ));
        }

        if self.pending.is_some() {
            return content;
        }
        if let Some(mode) = self.comments.comments_busy {
            let label = match mode {
                CommentsRequestMode::Replace => "Loading comments",
                CommentsRequestMode::Append => "Loading more comments",
            };
            content = content.child(compact_status::loading("pr-comments-loading", label, cx));
        } else if self.comments.comments_error.is_none()
            && self.cached_comments_partial != Some(true)
            && self.comments.comments_confirmed_empty()
            && self.comments.comments_next.is_none()
        {
            content = content.child(
                div()
                    .debug_selector(|| "pr-comments-empty".into())
                    .w_full()
                    .px_4()
                    .py_3()
                    .rounded(radius)
                    .border_1()
                    .border_color(colors.border)
                    .text_size(text_sm)
                    .text_color(colors.fg_subtle)
                    .child("No comments yet."),
            );
        } else if self.comments.comments_next.is_some() {
            let view = cx.entity().downgrade();
            content = content.child(
                div()
                    .debug_selector(|| "pr-comments-load-more".into())
                    .pt_1()
                    .child(
                        Button::new("pr-comments-load-more", "Load more comments")
                            .size(ControlSize::Sm)
                            .variant(ButtonVariant::Secondary)
                            .on_click(move |_, window, cx| {
                                let _ = view.update(cx, |view, cx| {
                                    view.request_comments(CommentsRequestMode::Append, window, cx)
                                });
                            }),
                    ),
            );
        }
        content
    }
}
