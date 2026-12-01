use ely_core::{
    buttons::{Button, ButtonVariant},
    theme::{ActiveTheme, ControlSize, TextSize},
};
use gpui::{AnyElement, FontWeight, SharedString, prelude::*};

use super::*;
use crate::domain::repository_commits::CommitEntry;
use crate::ui::compact_status;

impl RepositoryPage {
    pub(in super::super) fn render_history(&self, cx: &mut Context<Self>) -> AnyElement {
        let current = self.history.current.as_deref();
        let detail = self
            .history
            .detail
            .as_ref()
            .and_then(|sha| current?.page.entries.iter().find(|entry| &entry.sha == sha));
        let busy = self.history.busy();
        let muted = cx.theme().colors.fg_muted;
        let reference = self
            .history
            .scope
            .as_ref()
            .and_then(|(_, query)| match query {
                CommitQuery::First(reference) => reference.as_ref().map(DynamicRef::as_str),
                CommitQuery::Summary(_) | CommitQuery::Anchored { .. } => None,
            });
        let title = if detail.is_some() {
            "Commit details"
        } else {
            "Commits"
        };
        let title_size = cx.theme().text_size(TextSize::Xl);
        let weak = cx.weak_entity();
        let toolbar = div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_2()
            .px_5()
            .py_3()
            .child(wrap_action(
                "commit-history-back",
                action(
                    "commit-history-back",
                    if detail.is_some() {
                        "Back to commits"
                    } else {
                        "Back to repository"
                    },
                )
                .on_click(move |_, _, cx| {
                    let _ = weak.update(cx, |page, cx| {
                        if page.history.detail.take().is_none() {
                            page.history.open = false;
                            page.history.pending = None;
                            page.history.error = None;
                        }
                        cx.notify();
                    });
                }),
            ))
            .when(!self.shell_refresh && detail.is_none(), |toolbar| {
                let weak = cx.weak_entity();
                toolbar.child(
                    action("commit-history-refresh", "Refresh")
                        .disabled(busy || !self.can_refresh())
                        .on_click(move |_, _, cx| {
                            let _ = weak.update(cx, |page, cx| page.refresh_commit_history(cx));
                        }),
                )
            });
        let status = if let Some((query, error)) = &self.history.error {
            let weak = cx.weak_entity();
            let query = query.clone();
            let error_label = error.title.clone();
            let retry = error.retryable && !busy;
            Some(
                div()
                    .id("commit-history-error")
                    .debug_selector(|| "commit-history-error".into())
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .px_5()
                    .pb_2()
                    .child(error_label)
                    .when(retry, |status| {
                        status.child(action("commit-history-retry", "Retry").on_click(
                            move |_, _, cx| {
                                let _ = weak
                                    .update(cx, |page, cx| page.request_history(query.clone(), cx));
                            },
                        ))
                    })
                    .into_any_element(),
            )
        } else if busy || (current.is_none() && self.error.is_none()) {
            Some(
                div()
                    .px_5()
                    .pb_2()
                    .child(compact_status::loading(
                        "commit-history-loading",
                        "Loading commits…",
                        cx,
                    ))
                    .into_any_element(),
            )
        } else if current.is_none() {
            let weak = cx.weak_entity();
            Some(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_5()
                    .pb_2()
                    .child(
                        self.error
                            .as_ref()
                            .map_or("Commit history is unavailable.", |error| {
                                error.title.as_str()
                            })
                            .to_string(),
                    )
                    .child(action("commit-history-retry-repository", "Retry").on_click(
                        move |_, _, cx| {
                            let _ = weak.update(cx, |page, cx| page.retry(cx));
                        },
                    ))
                    .into_any_element(),
            )
        } else {
            None
        };
        let body = match (detail, current) {
            (Some(entry), _) => Some(self.render_commit(entry, cx)),
            (_, Some(current)) => Some(self.render_commit_list(current, cx)),
            _ => None,
        };
        div()
            .id("repository-commit-history")
            .debug_selector(|| "repository-commit-history".into())
            .size_full()
            .min_h_0()
            .min_w_0()
            .flex()
            .flex_col()
            .text_color(cx.theme().colors.fg)
            .text_size(cx.theme().text_size(TextSize::Sm))
            .bg(cx.theme().colors.surface)
            .child(toolbar)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_3()
                    .px_5()
                    .pb_3()
                    .child(
                        div()
                            .text_size(title_size)
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title),
                    )
                    .children(
                        reference
                            .map(|reference| div().text_color(muted).child(reference.to_string())),
                    )
                    .children(
                        current
                            .and_then(|current| current.cached_at.get())
                            .map(|time| {
                                compact_status::cached(
                                    "commit-history-cached",
                                    Some(super::super::format_sync_age(time)),
                                    cx,
                                )
                            }),
                    ),
            )
            .children(status)
            .children(body)
            .into_any_element()
    }

    fn render_commit_list(&self, observation: &Observation, cx: &mut Context<Self>) -> AnyElement {
        let page = observation.query.page();
        let busy = self.history.busy();
        let colors = cx.theme().colors.clone();
        let rows = observation.page.entries.iter().map(|entry| {
            let sha = entry.sha.clone();
            let short = sha[..7].to_string();
            let weak = cx.weak_entity();
            div()
                .flex()
                .justify_between()
                .items_center()
                .gap_1()
                .py_2()
                .border_b_1()
                .border_color(colors.border)
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .items_start()
                        .child(wrap_action(
                            "commit-history-row",
                            action(
                                format!("commit-history-row-{sha}"),
                                entry.subject().to_string(),
                            )
                            .on_click(move |_, _, cx| {
                                let _ = weak.update(cx, |page, cx| page.show_commit(&sha, cx));
                            }),
                        ))
                        .child(
                            div()
                                .pl_2()
                                .text_color(colors.fg_muted)
                                .child(commit_byline(entry)),
                        ),
                )
                .child(div().text_color(colors.fg_muted).child(short))
        });
        let weak = cx.weak_entity();
        let next = cx.weak_entity();
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(
                div()
                    .id("commit-history-list")
                    .debug_selector(|| "commit-history-list".into())
                    .flex_1()
                    .min_h_0()
                    .px_5()
                    .overflow_y_scroll()
                    .track_scroll(&self.history.list_scroll)
                    .when(observation.page.entries.is_empty(), |body| {
                        body.child(
                            div()
                                .debug_selector(|| "commit-history-empty".into())
                                .py_4()
                                .text_color(colors.fg_muted)
                                .child("No commits"),
                        )
                    })
                    .children(rows),
            )
            .when(page > 1 || observation.page.has_next, |body| {
                body.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .justify_end()
                        .gap_2()
                        .px_5()
                        .py_2()
                        .child(
                            action("commit-history-previous", "Previous")
                                .disabled(busy || page <= 1)
                                .on_click(move |_, _, cx| {
                                    let _ = weak.update(cx, |state, cx| {
                                        state.history_page(page.saturating_sub(1), cx)
                                    });
                                }),
                        )
                        .child(format!("Page {page}"))
                        .child(
                            action("commit-history-next", "Next")
                                .disabled(busy || !observation.page.has_next)
                                .on_click(move |_, _, cx| {
                                    let _ = next.update(cx, |state, cx| {
                                        state.history_page(page.saturating_add(1), cx)
                                    });
                                }),
                        ),
                )
            })
            .into_any_element()
    }

    fn render_commit(&self, commit: &CommitEntry, cx: &mut Context<Self>) -> AnyElement {
        let weak = cx.weak_entity();
        let sha = commit.sha.clone();
        div()
            .id("commit-history-detail")
            .debug_selector(|| "commit-history-detail".into())
            .flex_1()
            .min_h_0()
            .min_w_0()
            .px_5()
            .overflow_y_scroll()
            .track_scroll(&self.history.detail_scroll)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap_3()
                    .pb_4()
                    .child(
                        div()
                            .debug_selector(|| "commit-history-message".into())
                            .w_full()
                            .whitespace_normal()
                            .font_weight(FontWeight::MEDIUM)
                            .child(commit.message.clone()),
                    )
                    .child(commit_byline(commit))
                    .child(
                        div()
                            .debug_selector(|| "commit-history-sha".into())
                            .child(sha.clone()),
                    )
                    .children((!commit.parents.is_empty()).then(|| {
                        div().flex().flex_wrap().gap_2().child(format!(
                            "Parents · {}",
                            commit
                                .parents
                                .iter()
                                .map(|parent| &parent[..7])
                                .collect::<Vec<_>>()
                                .join(", ")
                        ))
                    }))
                    .child(wrap_action(
                        "commit-history-open-github",
                        action("commit-history-open-github", "Open on GitHub").on_click(
                            move |_, window, cx| {
                                let _ = weak
                                    .update(cx, |page, cx| page.open_commit_link(&sha, window, cx));
                            },
                        ),
                    )),
            )
            .into_any_element()
    }

    pub(super) fn history_page(&mut self, target: u32, cx: &mut Context<Self>) {
        self.check_authorization(cx);
        if !self.history.open || self.history.busy() || target == 0 {
            return;
        }
        let Some(current) = &self.history.current else {
            return;
        };
        let page = current.query.page();
        if target == 1
            && page == 2
            && let Some(first) = &self.history.first
        {
            self.history.error = None;
            self.history.display(first.clone());
            cx.notify();
        } else if (target.checked_add(1) == Some(page)
            || current.page.has_next && page.checked_add(1) == Some(target))
            && let Some(query) = self.history.continuation(target)
        {
            self.request_history(query, cx);
        }
    }

    fn show_commit(&mut self, sha: &str, cx: &mut Context<Self>) {
        self.check_authorization(cx);
        if self.history.open
            && self
                .history
                .current
                .as_ref()
                .is_some_and(|current| current.page.entries.iter().any(|entry| entry.sha == sha))
        {
            self.history.detail = Some(sha.to_string());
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

fn action(id: impl Into<gpui::ElementId>, label: impl Into<SharedString>) -> Button {
    Button::new(id, label)
        .variant(ButtonVariant::Ghost)
        .size(ControlSize::Sm)
}

fn wrap_action(selector: &'static str, button: Button) -> impl IntoElement {
    div()
        .min_w_0()
        .max_w_full()
        .debug_selector(move || selector.into())
        .child(button)
}

fn commit_byline(entry: &CommitEntry) -> String {
    let date = entry
        .date
        .as_ref()
        .and_then(|date| chrono::DateTime::parse_from_rfc3339(date).ok());
    match date {
        Some(date) => format!("{} · {}", entry.author, date.format("%b %-d, %Y")),
        None => entry.author.clone(),
    }
}
