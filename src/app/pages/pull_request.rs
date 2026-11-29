//! Mounts one account-scoped pull request, its pinned shared header/tabs, and its subviews.

use std::rc::Rc;
use std::sync::Arc;

use ely_core::{
    data_display::Tone,
    motion::Spinner,
    primitives::{FocusRing, Icon, IconName},
    theme::{ActiveTheme, AvatarSize, ControlSize, IconSize, Radius, TextSize},
};
use gpui::{
    AnyElement, App, AppContext, Context, Entity, FontWeight, InteractiveElement, IntoElement,
    KeyDownEvent, Modifiers, ParentElement, Render, Role, SharedString, StatefulInteractiveElement,
    Styled, Subscription, Window, div, prelude::*, px,
};

use crate::app::accounts::AccountServices;
use crate::data::pr_conversation::ConversationSession;
use crate::data::pr_files::FilesSession;
use crate::domain::{
    issue_detail::IssueLocator,
    pr_conversation::{SourceBranch, Target},
    repository::RepositoryLocator,
};
use crate::github::pr_files;
use crate::network::reader_images::ReqwestExternalImages;
use crate::ui::{
    avatar::AvatarSlot,
    badge::Badge,
    compact_status,
    issue_detail::controller::Controller,
    page_layout::{PAGE_GUTTER, PAGE_TOP},
    pr_conversation::{ConversationAction, ConversationView, OnConversationAction},
    pr_files::FilesView,
    reader::ImageProvider,
    relative_time,
    shell_refresh::RefreshState,
    tooltip::ui_tooltip,
    work_item_chips::{
        DETAIL_COLUMN_MAX_WIDTH, pull_request_state_chip, render_label_chip, render_state_chip,
        render_text_link,
    },
};
use crate::workspace::Route;

use super::issue_detail::IssueImageProvider;
use super::{NavigationSink, PageAvatars, PageNavigation};

pub struct PullRequestPage {
    view: Option<Entity<ConversationView>>,
    files: Option<Entity<FilesView>>,
    files_selected: bool,
    _changed: Vec<Subscription>,
}

impl PullRequestPage {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        namespace: &str,
        name: &str,
        number: u64,
        services: Option<AccountServices>,
        navigation: NavigationSink,
        avatars: PageAvatars,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mounted = (|| {
            let services = services?;
            let repository = RepositoryLocator::new(namespace, name).ok()?;
            let target = Target::new(repository.clone(), number)?;
            let locator = IssueLocator::from_repository(repository, number).ok()?;
            let repos = services.repositories();
            let session = repos.session().ok()?;
            let comments = Controller::new(repos.issue_detail_session().ok()?, locator.clone());
            if session.context() != comments.context() {
                return None;
            }
            let active_account = services.accounts().active_summary();
            let nav_repos = repos.clone();
            let on_action: OnConversationAction = Rc::new(move |action, window, cx| match action {
                ConversationAction::Repository {
                    context,
                    repository,
                } => {
                    if !nav_repos.is_current(&context) {
                        return;
                    }
                    navigation(
                        PageNavigation::Open(Route::Repository {
                            namespace: repository.owner().to_string(),
                            name: repository.name().to_string(),
                        }),
                        window,
                        cx,
                    );
                }
                ConversationAction::Author { context, login } => {
                    if !nav_repos.is_current(&context) {
                        return;
                    }
                    navigation(
                        PageNavigation::Open(Route::profile(login, active_account.as_ref())),
                        window,
                        cx,
                    );
                }
                ConversationAction::External(url) => {
                    navigation(PageNavigation::External(url), window, cx);
                }
            });
            let images = ReqwestExternalImages::new().ok().map(|external| {
                Arc::new(IssueImageProvider::new(
                    repos,
                    session.clone(),
                    target.repository.clone(),
                    services.executor().clone(),
                    Arc::new(external),
                )) as Arc<dyn ImageProvider>
            });
            let files_session = FilesSession::new(
                session.clone(),
                pr_files::Target {
                    repository: target.repository.clone(),
                    number: number.try_into().ok()?,
                },
            );
            let files = cx.new(|_| FilesView::new(files_session, services.executor().clone()));
            let view = cx.new(|cx| {
                ConversationView::new(
                    ConversationSession::new(session, target.clone(), locator),
                    comments,
                    target,
                    services.executor().handle(),
                    avatars,
                    images,
                    Some(on_action),
                    window,
                    cx,
                )
            });
            Some((view, files))
        })();
        let Some((view, files)) = mounted else {
            return Self {
                view: None,
                files: None,
                files_selected: false,
                _changed: Vec::new(),
            };
        };
        let changed = vec![
            cx.observe(&view, |_, _, cx| cx.notify()),
            cx.observe(&files, |_, _, cx| cx.notify()),
        ];
        Self {
            view: Some(view),
            files: Some(files),
            files_selected: false,
            _changed: changed,
        }
    }

    pub fn suspend(&mut self, cx: &mut Context<Self>) {
        if let Some(view) = &self.view {
            view.update(cx, |view, cx| view.suspend(cx));
        }
        if let Some(files) = &self.files {
            files.update(cx, |files, cx| files.set_active(false, cx));
        }
    }

    pub fn resume(&mut self, cx: &mut Context<Self>) {
        if self.files_selected
            && let Some(files) = &self.files
        {
            files.update(cx, |files, cx| files.set_active(true, cx));
        }
    }

    #[cfg(test)]
    pub(crate) fn conversation_view_for_test(&self) -> Option<Entity<ConversationView>> {
        self.view.clone()
    }

    /// The conversation title this page has already read, for the shell's tab tooltip and the
    /// command palette. Reading it starts no request; it is `None` until the conversation settles
    /// and whenever the held read is no longer current for this account.
    pub(crate) fn known_title(&self, cx: &App) -> Option<String> {
        self.view
            .as_ref()?
            .read(cx)
            .summary()
            .map(|conversation| conversation.title.clone())
            .filter(|title| !title.trim().is_empty())
    }

    fn select_files(&mut self, selected: bool, cx: &mut Context<Self>) {
        if selected == self.files_selected {
            return;
        }
        self.files_selected = selected;
        if selected && let Some(view) = &self.view {
            view.update(cx, |view, cx| view.suspend(cx));
        }
        if let Some(files) = &self.files {
            files.update(cx, |files, cx| files.set_active(selected, cx));
        }
        cx.notify();
    }

    pub(crate) fn refresh_state(&self, cx: &App) -> RefreshState {
        if self.files_selected {
            return match self.files.as_ref().map(|files| files.read(cx)) {
                Some(files) if files.is_loading() => {
                    RefreshState::refreshing("Refreshing changed files")
                }
                Some(files) if files.is_current() => RefreshState::ready("Refresh changed files"),
                _ => RefreshState::disabled("Sign in to refresh changed files"),
            };
        }
        match self.view.as_ref().map(|view| view.read(cx)) {
            Some(view) if view.is_current() && view.is_refreshing() => {
                RefreshState::refreshing("Refreshing pull request")
            }
            Some(view) if view.is_current() => RefreshState::ready("Refresh pull request"),
            _ => RefreshState::disabled("Sign in to refresh pull request"),
        }
    }

    pub(crate) fn refresh(&mut self, window: &Window, cx: &mut Context<Self>) -> bool {
        if self.files_selected {
            return self
                .files
                .as_ref()
                .is_some_and(|files| files.update(cx, |files, cx| files.refresh(cx)));
        }
        self.view
            .as_ref()
            .is_some_and(|view| view.update(cx, |view, cx| view.refresh(window, cx)))
    }

    #[cfg(test)]
    pub(crate) fn summary_for_test<'a>(
        &self,
        cx: &'a App,
    ) -> Option<&'a crate::domain::pr_conversation::Conversation> {
        self.view.as_ref()?.read(cx).summary()
    }

    fn render_pinned_header(
        &self,
        view_entity: &Entity<ConversationView>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = cx.theme().colors.clone();
        let mono = cx.theme().mono_family.clone();
        let text_sm = cx.theme().text_size(TextSize::Sm);
        let text_xs = cx.theme().text_size(TextSize::Xs);
        let text_xl = cx.theme().text_size(TextSize::Xl);
        let radius = cx.theme().radius(Radius::Md);
        let radius_sm = cx.theme().radius(Radius::Sm);
        let tab_height = cx.theme().control_height(ControlSize::Sm);

        let (
            summary,
            target,
            error_text,
            cached_body,
            is_refreshing,
            proven_complete_comments_count,
            now,
            avatars,
            context,
        ) = {
            let v = view_entity.read(cx);
            (
                v.summary().cloned(),
                v.target().clone(),
                v.error().map(ToString::to_string),
                v.cached_body(),
                v.is_refreshing(),
                v.proven_complete_comments_count(),
                v.now(),
                v.avatars().clone(),
                v.context().clone(),
            )
        };

        let repo_label = format!("{}/{}", target.repository.owner(), target.repository.name());
        let repo_locator = target.repository.clone();
        let repo_context = context.clone();
        let weak_for_repo = view_entity.downgrade();
        let repo_link = div().text_size(text_sm).child(render_text_link(
            "pr-conversation-repo-link",
            "pr-conversation-repo-link",
            repo_label.clone(),
            format!("Open repository {repo_label}"),
            colors.fg_muted,
            colors.fg,
            FontWeight::NORMAL,
            Rc::new(move |window, cx| {
                let _ = weak_for_repo.update(cx, |view, cx| {
                    view.emit_action(
                        ConversationAction::Repository {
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
            .debug_selector(|| "pr-conversation-number".into())
            .font_family(mono.clone())
            .text_size(text_sm)
            .text_color(colors.fg_subtle)
            .child(format!("#{}", target.number()));

        let mut meta_left = div().flex().items_center().flex_wrap().gap_2();
        if let Some(summary) = &summary {
            let spec = pull_request_state_chip(summary.state, summary.draft);
            meta_left = meta_left.child(render_state_chip(&spec, "pr-conversation-state", cx));
        }
        meta_left = meta_left.child(repo_link).child(number_badge);

        let mut meta_right = div().flex().items_center().gap_2();
        if summary.is_some() {
            if let Some(error_detail) = error_text {
                let label = if cached_body {
                    "Cached · Pull request refresh failed"
                } else {
                    "Pull request refresh failed"
                };
                let retry_view = view_entity.downgrade();
                meta_right = meta_right.child(
                    div()
                        .debug_selector(|| "pr-conversation-cached-failure".into())
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .text_size(text_xs)
                        .text_color(colors.fg_subtle)
                        .child(compact_status::failed(
                            "pr-conversation-error",
                            label,
                            error_detail,
                            Some(move |window: &mut Window, cx: &mut App| {
                                let _ = retry_view.update(cx, |view, cx| view.refresh(window, cx));
                            }),
                            None,
                            cx,
                        ))
                        .child(
                            Badge::new(if cached_body {
                                "Cached"
                            } else {
                                "Refresh failed"
                            })
                            .tone(Tone::Neutral),
                        ),
                );
            } else if is_refreshing {
                meta_right = meta_right.child(
                    div()
                        .debug_selector(|| "pr-conversation-refreshing".into())
                        .size(px(24.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(Spinner::new("pr-conversation-refresh-spinner").size(IconSize::Sm)),
                );
            }
        }

        let meta_row = div()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .child(meta_left)
            .child(meta_right);

        let mut header_col = div()
            .w_full()
            .max_w(px(DETAIL_COLUMN_MAX_WIDTH))
            .mx_auto()
            .px(px(PAGE_GUTTER + 8.0))
            .pt(px(if self.files_selected { 12.0 } else { PAGE_TOP }))
            .pb_2()
            .flex()
            .flex_col()
            .gap_2()
            .child(meta_row);

        if let Some(summary) = &summary {
            // Title remains visible on both Conversation and Files changed.
            header_col = header_col.child(
                div()
                    .debug_selector(|| "pr-conversation-title".into())
                    .text_size(text_xl)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(colors.fg)
                    .child(summary.title.clone()),
            );

            // Author + avatar + real timestamp + branch context + comments count.
            let mut summary_row = div()
                .debug_selector(|| "pr-conversation-summary".into())
                .flex()
                .items_center()
                .flex_wrap()
                .gap_2()
                .text_size(text_xs)
                .text_color(colors.fg_muted);

            if let Some(author) = summary.issue_author() {
                let avatar_el = avatars.element(
                    "pr-conversation-author-avatar",
                    "pr-conversation-author-avatar",
                    &author.login,
                    ConversationView::avatar_key(&author),
                    AvatarSlot::Size(AvatarSize::Xs),
                    cx,
                );
                let login = author.login.clone();
                let login_text = author.login.clone();
                let author_context = context.clone();
                let weak_for_author = view_entity.downgrade();
                let author_link = render_text_link(
                    "pr-conversation-author-login",
                    "pr-conversation-author-login",
                    login_text.clone(),
                    format!("Open profile {login_text}"),
                    colors.fg,
                    colors.fg,
                    FontWeight::MEDIUM,
                    Rc::new(move |window, cx| {
                        let _ = weak_for_author.update(cx, |view, cx| {
                            view.emit_action(
                                ConversationAction::Author {
                                    context: author_context.clone(),
                                    login: login.clone(),
                                },
                                window,
                                cx,
                            );
                        });
                    }),
                    cx,
                );
                summary_row = summary_row.child(avatar_el).child(author_link);
            } else {
                summary_row = summary_row.child(
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(colors.fg_subtle)
                        .child("ghost"),
                );
            }

            if let Some(created_at) = summary.created_at.as_deref() {
                let rel = relative_time::relative(Some(created_at), now);
                let exact = created_at.to_string();
                summary_row = summary_row.child("opened").child(
                    div()
                        .id("pr-conversation-created-at")
                        .debug_selector(|| "pr-conversation-created-at".into())
                        .text_color(colors.fg_subtle)
                        .tooltip(ui_tooltip(exact))
                        .child(rel),
                );
            } else {
                summary_row = summary_row.child("opened");
            }

            // Base ← Head branch pill
            let base = &summary.target.repository;
            let base_label = format!("{}/{}:{}", base.owner(), base.name(), summary.base_branch);
            let (head_repo, branch_status) = match &summary.source_branch {
                SourceBranch::Present { repository } => (Some(repository.as_str()), None),
                SourceBranch::Deleted { repository } => {
                    (Some(repository.as_str()), Some("Branch deleted"))
                }
                SourceBranch::Unavailable => (None, Some("Source branch unavailable")),
            };
            let head_label = head_repo.map_or_else(
                || summary.head_branch.clone(),
                |repo| format!("{repo}:{}", summary.head_branch),
            );
            summary_row = summary_row
                .child(
                    div()
                        .debug_selector(|| "pr-conversation-branches".into())
                        .flex()
                        .items_center()
                        .flex_wrap()
                        .gap_1()
                        .text_color(colors.fg_subtle)
                        .child(
                            div()
                                .font_family(mono.clone())
                                .px_1p5()
                                .py_0p5()
                                .rounded(radius_sm)
                                .bg(colors.hover)
                                .text_color(colors.fg_muted)
                                .child(base_label),
                        )
                        .child("←")
                        .child(
                            div()
                                .font_family(mono.clone())
                                .px_1p5()
                                .py_0p5()
                                .rounded(radius_sm)
                                .bg(colors.hover)
                                .text_color(colors.fg_muted)
                                .child(head_label),
                        ),
                )
                .children(branch_status.map(|status| Badge::new(status).tone(Tone::Neutral)));

            if let Some(count) = summary.comments_count {
                summary_row = summary_row.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .pl_1()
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

            header_col = header_col.child(summary_row);

            if !self.files_selected && !summary.labels.is_empty() {
                let mut labels_row = div()
                    .debug_selector(|| "pr-conversation-labels".into())
                    .flex()
                    .items_center()
                    .flex_wrap()
                    .gap_1p5();
                for (ix, label) in summary.labels.iter().enumerate() {
                    labels_row = labels_row.child(render_label_chip(
                        SharedString::from(format!("pr-conversation-label-{ix}")),
                        &label.name,
                        label.color.as_deref(),
                        label.description.as_deref(),
                        cx,
                    ));
                }
                header_col = header_col.child(labels_row);
            }
        }

        // Shared PR tabs below context/header, pinned while scrolling either subview.
        // Prefer the authoritative total from the PR read; fall back only when the comments
        // collection is proven complete so a partial or legacy replay never advertises its
        // loaded prefix as an unqualified total.
        let conversation_count = summary
            .as_ref()
            .and_then(|s| s.comments_count)
            .or(proven_complete_comments_count);
        let changed_files = summary.as_ref().and_then(|s| s.changed_files);
        let additions = summary.as_ref().and_then(|s| s.additions);
        let deletions = summary.as_ref().and_then(|s| s.deletions);

        let make_tab = |id: &'static str,
                        selected_tab: bool,
                        aria: String,
                        content: AnyElement,
                        cx: &mut Context<Self>| {
            let active = self.files_selected == selected_tab;
            div()
                .id(id)
                .debug_selector(move || id.to_owned())
                .role(Role::Tab)
                .aria_label(aria)
                .tab_index(0)
                .cursor_pointer()
                .h(tab_height)
                .px_2p5()
                .rounded(radius)
                .border_1()
                .border_color(if active {
                    colors.border
                } else {
                    gpui::transparent_black()
                })
                .bg(if active {
                    colors.active
                } else {
                    gpui::transparent_black()
                })
                .text_size(text_sm)
                .font_weight(if active {
                    FontWeight::MEDIUM
                } else {
                    FontWeight::NORMAL
                })
                .text_color(if active { colors.fg } else { colors.fg_muted })
                .focus_ring(cx)
                .hover(|style| {
                    if active {
                        style
                    } else {
                        style.bg(colors.hover).text_color(colors.fg)
                    }
                })
                .flex()
                .items_center()
                .gap_1p5()
                .on_click(cx.listener(move |page, _, _, cx| {
                    page.select_files(selected_tab, cx);
                }))
                .on_key_down(cx.listener(move |page, event: &KeyDownEvent, _, cx| {
                    if !event.is_held
                        && event.keystroke.modifiers == Modifiers::none()
                        && matches!(event.keystroke.key.as_str(), "enter" | "space")
                    {
                        cx.stop_propagation();
                        page.select_files(selected_tab, cx);
                    }
                }))
                .child(content)
        };

        let conv_content = div()
            .flex()
            .items_center()
            .gap_1p5()
            .child("Conversation")
            .children(conversation_count.map(|n| {
                div()
                    .debug_selector(|| "pr-tab-conversation-count".into())
                    .child(Badge::new(n.to_string()).tone(Tone::Neutral))
            }))
            .into_any_element();

        let files_content =
            div()
                .flex()
                .items_center()
                .gap_1p5()
                .child("Files changed")
                .children(changed_files.map(|n| {
                    div()
                        .debug_selector(|| "pr-tab-files-count".into())
                        .child(Badge::new(n.to_string()).tone(Tone::Neutral))
                }))
                .when(additions.is_some() || deletions.is_some(), |row| {
                    row.child(
                        div()
                            .debug_selector(|| "pr-tab-files-diffstat".into())
                            .flex()
                            .items_center()
                            .gap_1()
                            .font_family(mono.clone())
                            .text_size(text_xs)
                            .children(additions.map(|add| {
                                div().text_color(colors.success).child(format!("+{add}"))
                            }))
                            .children(deletions.map(|del| {
                                div().text_color(colors.danger).child(format!("-{del}"))
                            })),
                    )
                })
                .into_any_element();

        let tabs_row = div()
            .debug_selector(|| "pr-tabs".into())
            .flex()
            .items_center()
            .flex_wrap()
            .gap_2()
            .pt_1()
            .child(make_tab(
                "pr-tab-conversation",
                false,
                "Conversation tab".into(),
                conv_content,
                cx,
            ))
            .child(make_tab(
                "pr-tab-files-changed",
                true,
                "Files changed tab".into(),
                files_content,
                cx,
            ));

        header_col = header_col.child(tabs_row);

        div()
            .debug_selector(|| "pr-pinned-header".into())
            .flex_shrink_0()
            .w_full()
            .bg(colors.surface)
            .border_b_1()
            .border_color(colors.border)
            .child(header_col)
            .into_any_element()
    }
}

impl Render for PullRequestPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors.clone();
        if let (Some(view), Some(files)) = (&self.view, &self.files) {
            let header = self.render_pinned_header(view, cx);
            let subview: AnyElement = if self.files_selected {
                files.clone().into_any_element()
            } else {
                view.clone().into_any_element()
            };
            return div()
                .debug_selector(|| "pr-page".into())
                .size_full()
                .min_h_0()
                .flex()
                .flex_col()
                .bg(colors.surface)
                .child(header)
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .overflow_hidden()
                        .child(subview),
                )
                .into_any_element();
        }
        div()
            .debug_selector(|| "pr-conversation-unavailable".into())
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .p_6()
            .text_color(colors.fg_subtle)
            .child("This pull request needs an active account with access.")
            .into_any_element()
    }
}
