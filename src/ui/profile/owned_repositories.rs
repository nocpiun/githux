use ely_core::{
    buttons::Button,
    forms::{Input, InputEvent, TextInput},
    motion::Spinner,
    primitives::{Icon, IconName},
    theme::{ActiveTheme, ControlSize, IconSize, TextSize},
};
use gpui::{
    AnyElement, Context, Entity, FocusHandle, KeyDownEvent, ScrollHandle, Subscription, Window,
    div, prelude::*,
};

use crate::{
    domain::profile::ProfileRepo,
    ui::scroll::{self, Motion},
};

use super::{PresentationError, ProfileActionKind, ProfileView, RepositoryTarget, render::loading};

#[derive(Default)]
pub(crate) struct OwnedRepositoriesContent {
    pub rows: Vec<ProfileRepo>,
    pub ready: bool,
    pub historical: bool,
    pub cached_at_ms: Option<i64>,
    pub has_more: bool,
    pub partial: bool,
    pub loading: bool,
    pub error: Option<PresentationError>,
    pub append_failed: bool,
}

impl OwnedRepositoriesContent {
    fn can_continue(&self) -> bool {
        self.ready
            && self.has_more
            && !self.loading
            && !self.append_failed
            && (self.error.is_none() || self.historical)
    }
}

pub(super) struct OwnedRepositories {
    pub selected: bool,
    pub content: OwnedRepositoriesContent,
    pub scroll: ScrollHandle,
    pub motion: Motion<ScrollHandle>,
    pub focus: FocusHandle,
    pub tab_focus: [FocusHandle; 2],
    pub selected_row: usize,
    input: Option<Entity<TextInput>>,
    input_subscription: Option<Subscription>,
    query: String,
}

impl OwnedRepositories {
    pub fn new(cx: &mut Context<ProfileView>) -> Self {
        let scroll = ScrollHandle::new();
        let motion = Motion::new(scroll.clone());
        Self {
            selected: false,
            content: OwnedRepositoriesContent::default(),
            scroll,
            motion,
            focus: cx.focus_handle().tab_stop(true),
            tab_focus: [
                cx.focus_handle().tab_stop(true),
                cx.focus_handle().tab_stop(true),
            ],
            selected_row: 0,
            input: None,
            input_subscription: None,
            query: String::new(),
        }
    }

    fn matching_rows(&self) -> impl Iterator<Item = &ProfileRepo> {
        self.content.rows.iter().filter(|repo| {
            self.query.is_empty() || repo.name.to_ascii_lowercase().contains(&self.query)
        })
    }

    fn empty_message(&self) -> Option<&'static str> {
        let content = &self.content;
        if !content.ready
            || self.matching_rows().next().is_some()
            || (content.has_more && (content.can_continue() || content.loading))
        {
            return None;
        }
        Some(if !self.query.is_empty() {
            "No matching repositories in the loaded pages."
        } else if content.historical {
            "No repositories in the cached pages."
        } else if content.partial || content.has_more {
            "No repositories in the loaded pages."
        } else {
            "No repositories in the current account’s authorized scope."
        })
    }
}

impl ProfileView {
    pub(crate) fn showing_owned_repositories(&self) -> bool {
        self.owned_repositories.selected
    }

    pub(crate) fn has_owned_repository_snapshot(&self) -> bool {
        self.owned_repositories.content.ready
    }

    pub(crate) fn owned_repositories_content(&mut self) -> &mut OwnedRepositoriesContent {
        &mut self.owned_repositories.content
    }

    #[cfg(test)]
    pub(crate) fn owned_repositories_for_test(&self) -> (&OwnedRepositoriesContent, &ScrollHandle) {
        (
            &self.owned_repositories.content,
            &self.owned_repositories.scroll,
        )
    }

    pub(crate) fn owns_repository_action(&self, target: &RepositoryTarget) -> bool {
        self.showing_owned_repositories()
            && self
                .owned_repositories
                .matching_rows()
                .any(|repo| repo.id == target.id && RepositoryTarget::from_repo(repo) == *target)
    }

    pub(crate) fn reset_owned_repository_position(&mut self) {
        self.owned_repositories.selected_row = 0;
        self.owned_repositories
            .motion
            .set_offset(gpui::Point::default());
    }

    pub(super) fn select_profile_tab(
        &mut self,
        owned: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.owned_repositories.selected == owned {
            return;
        }
        crate::ui::scroll::cancel_region(&mut self.page_bars, &self.page_motion);
        self.owned_repositories.motion.cancel();
        self.owned_repositories.selected = owned;
        if owned {
            self.emit(ProfileActionKind::ShowOwnedRepositories, window, cx);
        }
        cx.notify();
    }

    pub(super) fn owned_repository_continuation(
        &self,
        cx: &Context<Self>,
    ) -> Option<impl IntoElement> {
        let list = &self.owned_repositories;
        if !list.selected || !list.content.can_continue() || self.on_action.is_none() {
            return None;
        }
        let count = list.matching_rows().count();
        let scroll = list.scroll.clone();
        let weak = cx.weak_entity();
        Some(scroll::on_viewport_end(
            move |bottom| scroll::last_scroll_row_visible(&scroll, count, bottom),
            move |window, cx| {
                let _ = weak.update(cx, |view, cx| {
                    if view.showing_owned_repositories()
                        && view.owned_repositories.content.can_continue()
                        && view
                            .owned_repository_guard
                            .as_ref()
                            .is_none_or(|allow| allow(cx))
                    {
                        view.emit(ProfileActionKind::LoadMoreOwnedRepositories, window, cx);
                    }
                });
            },
        ))
    }

    pub(super) fn owned_repository_controls(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.owned_repositories.input.is_none() {
            let input = cx.new(|cx| {
                TextInput::new(window, cx)
                    .label("Filter loaded repositories by name")
                    .placeholder("Repository name")
            });
            self.owned_repositories.input_subscription =
                Some(cx.subscribe(&input, |view, input, event, cx| {
                    if *event == InputEvent::Changed {
                        view.owned_repositories.query =
                            input.read(cx).text().trim().to_ascii_lowercase();
                        view.reset_owned_repository_position();
                        cx.notify();
                    }
                }));
            self.owned_repositories.input = Some(input);
        }
        let theme = cx.theme();
        let input = self
            .owned_repositories
            .input
            .as_ref()
            .expect("initialized filter");
        let content = &self.owned_repositories.content;
        let refresh_page = !content.append_failed || content.historical;
        let mut status = Vec::new();
        let cached_label = content
            .cached_at_ms
            .and_then(|time| crate::ui::relative_time::snapshot_time(time, self.now))
            .map(|time| format!("Cached · {time}"));
        if content.historical {
            status.push(
                cached_label
                    .as_deref()
                    .unwrap_or("Showing cached repositories."),
            );
        }
        if content.partial {
            status.push("GitHub returned an incomplete repository list.");
        }
        if let Some(error) = &content.error {
            status.push(if content.append_failed {
                "Could not load more repositories."
            } else {
                "Could not refresh repositories."
            });
            status.push(
                if content.append_failed
                    && content.historical
                    && *error == PresentationError::NotCached
                {
                    "This page was not cached."
                } else {
                    error.message()
                },
            );
        }
        div()
            .flex()
            .flex_col()
            .gap_2()
            .min_w_0()
            .child(
                div()
                    .relative()
                    .text_size(theme.text_size(TextSize::Xs))
                    .text_color(theme.colors.fg_muted)
                    .child("Filter loaded repositories by name")
                    .when(content.ready && content.loading, |row| {
                        row.child(
                            div()
                                .absolute()
                                .right_0()
                                .top_0()
                                .id("profile-owned-append-status")
                                .role(gpui::Role::Status)
                                .aria_label("Loading repositories")
                                .child(
                                    Spinner::new("profile-owned-append-loading").size(IconSize::Xs),
                                ),
                        )
                    }),
            )
            .child(
                div()
                    .debug_selector(|| "profile-owned-filter".to_string())
                    .child(
                        Input::new(input)
                            .size(ControlSize::Sm)
                            .prefix(Icon::new(IconName::Search).size(IconSize::Xs)),
                    ),
            )
            .when(!status.is_empty(), |row| {
                row.child(
                    div()
                        .debug_selector(|| "profile-owned-status".to_string())
                        .flex()
                        .flex_wrap()
                        .gap_2()
                        .items_center()
                        .text_size(theme.text_size(TextSize::Xs))
                        .text_color(theme.colors.fg_muted)
                        .child(status.join(" "))
                        .when(content.error.is_some(), |row| {
                            row.child(
                                div()
                                    .debug_selector(|| "profile-owned-retry".to_string())
                                    .child(
                                        Button::new(
                                            "profile-owned-retry",
                                            if content.append_failed && content.historical {
                                                "Refresh"
                                            } else {
                                                "Retry"
                                            },
                                        )
                                        .size(ControlSize::Sm)
                                        .disabled(content.loading)
                                        .on_click(
                                            cx.listener(move |view, _, window, cx| {
                                                view.emit(
                                                    if refresh_page {
                                                        ProfileActionKind::RefreshOwnedRepositories
                                                    } else {
                                                        ProfileActionKind::LoadMoreOwnedRepositories
                                                    },
                                                    window,
                                                    cx,
                                                )
                                            }),
                                        ),
                                    ),
                            )
                        }),
                )
            })
            .into_any_element()
    }

    pub(super) fn owned_repository_rows(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let list = &self.owned_repositories;
        let content = &list.content;
        let mut rows: Vec<_> = list
            .matching_rows()
            .enumerate()
            .map(|(index, repo)| {
                self.repository_card(index, repo, true, list.focus.is_focused(window), cx)
            })
            .collect();
        if let Some(message) = list.empty_message() {
            rows.push(
                div()
                    .debug_selector(|| "profile-owned-empty".to_string())
                    .text_color(cx.theme().colors.fg_muted)
                    .child(message)
                    .into_any_element(),
            );
        }
        if content.loading && !content.ready {
            rows.push(loading("Loading repositories…", cx));
        }
        rows
    }

    pub(super) fn owned_repository_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.owned_repositories.focus.is_focused(window) {
            return;
        }
        let list = &mut self.owned_repositories;
        let count = list.matching_rows().count();
        if count == 0 {
            return;
        }
        let row = list.selected_row.min(count - 1);
        match event.keystroke.key.as_str() {
            "down" => list.selected_row = (row + 1).min(count - 1),
            "up" => list.selected_row = row.saturating_sub(1),
            "home" => list.selected_row = 0,
            "end" => list.selected_row = count - 1,
            "enter" | "space" => {
                let target = list
                    .matching_rows()
                    .nth(row)
                    .map(RepositoryTarget::from_repo);
                if let Some(target) = target {
                    self.emit(ProfileActionKind::OpenOwnedRepository(target), window, cx);
                }
                cx.stop_propagation();
                return;
            }
            _ => return,
        }
        list.motion.cancel();
        list.scroll.scroll_to_item(list.selected_row);
        cx.stop_propagation();
        cx.notify();
    }
}
