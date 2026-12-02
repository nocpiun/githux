use std::collections::HashSet;
use std::rc::Rc;

use ely_core::{
    buttons::{Button, ButtonVariant},
    theme::{ActiveTheme, ControlSize, TextSize},
};
use gpui::{Context, IntoElement, ParentElement, Styled, Window, div, prelude::*};

use crate::data::pr_conversation::{LiveComments, Refresh};
use crate::domain::{
    error::GitHubError, issue_detail::IssueDetailError, pr_conversation::Conversation,
};
use crate::github::issue_detail::IssueDetailLimits;
use crate::ui::{
    compact_status,
    detail_timeline::{TimelineNavigation, render_timeline},
    issue_detail::controller::CommentsRequest,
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
        let persist = self.cached_body_at_ms.is_none();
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
        } else if !self.comments.matches_comments(request) {
            return;
        } else if matches!(&refresh.result, Err(error) if error.is_missing() || error.is_auth_or_permission())
        {
            self.clear_conversation();
            self.error = Some(match refresh.result {
                Err(IssueDetailError::GitHub(error)) => error,
                _ => GitHubError::NotFound,
            });
        } else {
            let result = refresh.result.map(|live| {
                self.comments
                    .load_commit_authors(request, &live.page, &self.executor);
                self.comment_collection = live.collection;
                self.clear_comment_history();
                if let Some(authorization) = live.authorization {
                    self.cache_authorization = Some(authorization);
                }
                live.page
            });
            if self.cached_comments_partial.is_some()
                && matches!(&result, Err(error) if refresh.no_store || !error.is_transient())
            {
                self.comments.activity.clear();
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
    }

    pub(super) fn sync_comment_readers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let documents: Vec<_> = self
            .comments
            .activity
            .iter()
            .filter_map(|entry| Some((entry.key(), entry.body()?)))
            .collect();
        let ids: HashSet<_> = documents.iter().map(|(key, _)| key).collect();
        self.comment_readers.retain(|key, _| ids.contains(key));
        for (key, body) in documents {
            if self
                .comment_readers
                .get(&key)
                .is_some_and(|(text, _)| text == body)
            {
                continue;
            }
            let reader = self.create_reader(body.to_owned(), window, cx);
            self.comment_readers.insert(key, (body.to_owned(), reader));
        }
    }

    pub(super) fn render_comments(
        &self,
        summary: &Conversation,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let mut status = Vec::new();
        let theme = cx.theme();
        let text_sm = theme.text_size(TextSize::Sm);
        let subtle = theme.colors.fg_subtle;
        if self.cached_comments_partial == Some(true) {
            status.push(
                div()
                    .debug_selector(|| "pr-comments-partial".into())
                    .text_size(text_sm)
                    .text_color(subtle)
                    .child("Previously read activity")
                    .into_any_element(),
            );
        }
        let retry = if self.pending.is_none()
            && let Some(error) = &self.comments.comments_error
        {
            let mode = self
                .comments
                .comments_failed_mode
                .unwrap_or(CommentsRequestMode::Replace);
            let scope = match mode {
                CommentsRequestMode::Replace => "activity",
                CommentsRequestMode::Append => "loading more activity",
            };
            if mode == CommentsRequestMode::Replace && self.cached_comments_partial.is_some() {
                status.push(
                    compact_status::cached("pr-comments-cached", None, cx).into_any_element(),
                );
            }
            let view = cx.weak_entity();
            Some((
                mode,
                compact_status::retry(
                    "pr-comments-retry",
                    scope,
                    error.to_string(),
                    false,
                    move |window, cx| {
                        let _ = view.update(cx, |view, cx| view.request_comments(mode, window, cx));
                    },
                ),
            ))
        } else {
            None
        };
        let append_retry = match retry {
            Some((CommentsRequestMode::Replace, retry)) => {
                status.push(retry.into_any_element());
                None
            }
            Some((CommentsRequestMode::Append, retry)) => Some(retry),
            None => None,
        };
        let context = self.comments.context().clone();
        let weak = cx.weak_entity();
        let mut content = div()
            .debug_selector(|| "pr-comments-section".into())
            .w_full()
            .flex()
            .flex_col()
            .gap_3()
            .when(!status.is_empty(), |section| {
                section.child(
                    div()
                        .pt_3()
                        .flex()
                        .items_center()
                        .flex_wrap()
                        .gap_2()
                        .children(status),
                )
            })
            .when(!self.comments.activity.is_empty(), |section| {
                section.child(render_timeline(
                    "pr",
                    summary.visible_activity(&self.comments.activity),
                    self.now,
                    &self.avatars,
                    |key| {
                        self.comment_readers
                            .get(&key)
                            .map(|(_, reader)| reader.clone())
                    },
                    move |destination| {
                        let weak = weak.clone();
                        let context = context.clone();
                        Rc::new(move |window, cx| {
                            let _ = weak.update(cx, |view, cx| {
                                let action = match &destination {
                                    TimelineNavigation::Author(login) => {
                                        ConversationAction::Author {
                                            context: context.clone(),
                                            login: login.clone(),
                                        }
                                    }
                                    TimelineNavigation::External(url) => {
                                        ConversationAction::External(url.clone())
                                    }
                                    TimelineNavigation::Reference(target) => {
                                        ConversationAction::Reference {
                                            context: context.clone(),
                                            target: target.clone(),
                                        }
                                    }
                                };
                                view.emit_action(action, window, cx);
                            });
                        })
                    },
                    cx,
                ))
            });

        if self.pending.is_some() {
            return content;
        }
        if let Some(mode) = self.comments.comments_busy {
            let label = match mode {
                CommentsRequestMode::Replace => "Loading activity",
                CommentsRequestMode::Append => "Loading more activity",
            };
            content = content.child(
                div()
                    .when(self.comments.activity.is_empty(), |wrap| wrap.pt_4())
                    .child(compact_status::loading("pr-comments-loading", label, cx)),
            );
        } else if self.cached_comments_partial != Some(true)
            && self.comments.activity_confirmed_empty()
        {
            content = content.child(
                div()
                    .debug_selector(|| "pr-comments-empty".into())
                    .pt_4()
                    .text_size(text_sm)
                    .text_color(subtle)
                    .child("No activity yet."),
            );
        } else if let Some(retry) = append_retry {
            content = content.child(div().flex().child(retry));
        } else if self.comments.comments_next.is_some() {
            let view = cx.weak_entity();
            content = content.child(
                div()
                    .debug_selector(|| "pr-comments-load-more".into())
                    .pt_1()
                    .child(
                        Button::new("pr-comments-load-more", "Load more activity")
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
