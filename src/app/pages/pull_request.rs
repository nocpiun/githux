//! Mounts one account-scoped pull request, its pinned shared header/tabs, and its subviews.

use std::rc::Rc;
use std::sync::Arc;

use ely_core::{
    data_display::Tone,
    primitives::IconName,
    theme::{ActiveTheme, AvatarSize, Radius, TextSize},
};
use gpui::{
    AnyElement, App, AppContext, Context, Entity, FocusHandle, FontWeight, InteractiveElement,
    IntoElement, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled,
    Subscription, Window, div, px,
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
    /// The shared active-tab band of the Conversation / Files changed strip.
    tabs_underline: crate::ui::tab_underline::TabUnderline,
    /// One tab stop per subview tab, kept here so keyboard focus survives re-renders.
    tab_focus: [FocusHandle; 2],
    /// The strip's animation clock.
    clock: std::time::Instant,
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
                ConversationAction::Reference { context, target } => {
                    if nav_repos.is_current(&context) {
                        navigation(PageNavigation::timeline_reference(target), window, cx);
                    }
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
        let tab_focus = [
            cx.focus_handle().tab_stop(true),
            cx.focus_handle().tab_stop(true),
        ];
        let Some((view, files)) = mounted else {
            return Self {
                view: None,
                files: None,
                files_selected: false,
                tabs_underline: crate::ui::tab_underline::TabUnderline::new(),
                tab_focus,
                clock: std::time::Instant::now(),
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
            tabs_underline: crate::ui::tab_underline::TabUnderline::new(),
            tab_focus,
            clock: std::time::Instant::now(),
            _changed: changed,
        }
    }

    /// The strip's monotonic clock, in milliseconds.
    fn now_ms(&self) -> u64 {
        self.clock.elapsed().as_millis() as u64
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

    /// The already-read conversation, for the workspace chrome and the conversation detail view.
    /// Reading it starts no request and enforces the account/cache authorization the conversation
    /// already holds.
    pub(crate) fn summary<'a>(
        &self,
        cx: &'a App,
    ) -> Option<&'a crate::domain::pr_conversation::Conversation> {
        self.view.as_ref()?.read(cx).summary()
    }

    /// The band the shared strip last painted, in window coordinates, for renderer tests.
    #[cfg(test)]
    pub(crate) fn tab_band_for_test(&self) -> Option<gpui::Bounds<gpui::Pixels>> {
        self.tabs_underline.painted()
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
        let radius_sm = cx.theme().radius(Radius::Sm);

        let (
            summary,
            target,
            error_text,
            cached_body_at_ms,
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
                v.cached_body_at_ms(),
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

        let feedback = if summary.is_some()
            && let Some(error_detail) = error_text
        {
            let retry_view = view_entity.downgrade();
            let cached = cached_body_at_ms.map(|stamp| {
                compact_status::cached(
                    "pr-conversation-cached",
                    crate::ui::relative_time::snapshot_time(stamp, now),
                    cx,
                )
            });
            let retry = compact_status::retry(
                if cached.is_some() {
                    "compact-failed-Cached · Pull request refresh failed"
                } else {
                    "pr-conversation-retry"
                },
                "pull request",
                error_detail,
                is_refreshing,
                move |window, cx| {
                    let _ = retry_view.update(cx, |view, cx| view.refresh(window, cx));
                },
            );
            Some(
                div()
                    .debug_selector(|| "pr-conversation-cached-failure".into())
                    .flex()
                    .items_center()
                    .gap_2()
                    .children(cached)
                    .child(retry),
            )
        } else {
            None
        };

        let meta_row = div()
            .flex()
            .items_center()
            .flex_wrap()
            .justify_between()
            .gap_2()
            .child(meta_left)
            .children(feedback);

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
                let shape = if author.is_bot() {
                    crate::ui::avatar::AvatarShape::RoundedSquare
                } else {
                    crate::ui::avatar::AvatarShape::Circle
                };
                let avatar_el = avatars.element_with_shape(
                    "pr-conversation-author-avatar",
                    "pr-conversation-author-avatar",
                    &author.login,
                    ConversationView::avatar_key(&author),
                    AvatarSlot::Size(AvatarSize::Xs),
                    shape,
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

            // Base ← Head branch locator. The real refs stay visible when the source branch was
            // deleted; only a source that cannot be resolved keeps a notice. The comment total
            // belongs to the Conversation tab and is not repeated as a second summary-row fact.
            let base = &summary.target.repository;
            let base_label = format!("{}/{}:{}", base.owner(), base.name(), summary.base_branch);
            let head_repo = match &summary.source_branch {
                SourceBranch::Present { repository } | SourceBranch::Deleted { repository } => {
                    Some(repository.as_str())
                }
                SourceBranch::Unavailable => None,
            };
            let source_notice = source_branch_notice(&summary.source_branch);
            let head_label = head_repo.map_or_else(
                || summary.head_branch.clone(),
                |repo| format!("{repo}:{}", summary.head_branch),
            );
            summary_row = summary_row.child(
                div()
                    .debug_selector(|| "pr-conversation-branches".into())
                    .flex()
                    .items_center()
                    .flex_wrap()
                    .gap_1()
                    .text_color(colors.fg_subtle)
                    .child(
                        div()
                            .debug_selector(|| "pr-conversation-base-branch".into())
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
                            .debug_selector(|| "pr-conversation-head-branch".into())
                            .font_family(mono.clone())
                            .px_1p5()
                            .py_0p5()
                            .rounded(radius_sm)
                            .bg(colors.hover)
                            .text_color(colors.fg_muted)
                            .child(head_label),
                    )
                    .children(source_notice.map(|status| {
                        div()
                            .debug_selector(|| "pr-conversation-source-unavailable".into())
                            .child(Badge::new(status).tone(Tone::Neutral))
                    })),
            );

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

        // Shared PR tabs below context/header, pinned while scrolling either subview. They are the
        // repository page's own content tab strip — the same one-row presentation, shared animated
        // underline on the selected tab, `Role::Tab` with an accessible name and keyboard
        // activation — not a second pill-style bar of its own. The pinned header already ends in
        // the strip's baseline border, so the strip itself paints no second line.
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

        let conversation_trailing = conversation_count.map(|count| {
            div()
                .debug_selector(|| "pr-tab-conversation-count".into())
                .flex_none()
                .child(Badge::new(count.to_string()).tone(Tone::Neutral))
                .into_any_element()
        });
        let mut files_trailing = div().flex().items_center().gap_1p5().flex_none();
        files_trailing = files_trailing.children(changed_files.map(|count| {
            div()
                .debug_selector(|| "pr-tab-files-count".into())
                .child(Badge::new(count.to_string()).tone(Tone::Neutral))
        }));
        if additions.is_some() || deletions.is_some() {
            files_trailing = files_trailing.child(
                div()
                    .debug_selector(|| "pr-tab-files-diffstat".into())
                    .flex()
                    .items_center()
                    .gap_1()
                    .whitespace_nowrap()
                    .font_family(mono.clone())
                    .text_size(text_xs)
                    .children(
                        additions
                            .map(|add| div().text_color(colors.success).child(format!("+{add}"))),
                    )
                    .children(
                        deletions
                            .map(|del| div().text_color(colors.danger).child(format!("-{del}"))),
                    ),
            );
        }
        let items = vec![
            crate::ui::content_tabs::Item {
                selector: "pr-tab-conversation".into(),
                label: "Conversation".into(),
                icon: Some(IconName::MessageSquare),
                trailing: conversation_trailing,
                active: !self.files_selected,
                aria: conversation_count.map_or_else(
                    || "Conversation tab".into(),
                    |count| format!("Conversation tab, {count} comments"),
                ),
                focus: self.tab_focus[0].clone(),
            },
            crate::ui::content_tabs::Item {
                selector: "pr-tab-files-changed".into(),
                label: "Files changed".into(),
                icon: Some(IconName::FileText),
                trailing: Some(files_trailing.into_any_element()),
                active: self.files_selected,
                aria: changed_files.map_or_else(
                    || "Files changed tab".into(),
                    |count| format!("Files changed tab, {count} files"),
                ),
                focus: self.tab_focus[1].clone(),
            },
        ];
        let on_select: crate::ui::content_tabs::OnSelect = {
            let weak = cx.entity().downgrade();
            Rc::new(move |index, _, cx| {
                let _ = weak.update(cx, |page, cx| page.select_files(index == 1, cx));
            })
        };
        let tabs = crate::ui::content_tabs::render(
            crate::ui::content_tabs::Tabs {
                items,
                active: usize::from(self.files_selected),
                underline: self.tabs_underline.clone(),
                strip: crate::ui::content_tabs::Strip {
                    selector: "pr-tabs",
                    inset: 0.0,
                    divider: false,
                    accessory: None,
                },
                now_ms: self.now_ms(),
                reduced: cx.theme().reduced_motion || cx.reduce_motion(),
            },
            on_select,
            cx,
        );

        div()
            .debug_selector(|| "pr-pinned-header".into())
            .flex_shrink_0()
            .w_full()
            .bg(colors.surface)
            .border_b_1()
            .border_color(colors.border)
            .child(header_col)
            // The strip's tabs align with the reading column while the one baseline border above
            // spans the whole pinned header.
            .child(
                div().w_full().child(
                    div()
                        .w_full()
                        .max_w(px(DETAIL_COLUMN_MAX_WIDTH))
                        .mx_auto()
                        .px(px(PAGE_GUTTER + 8.0))
                        .child(tabs),
                ),
            )
            .into_any_element()
    }
}

impl Render for PullRequestPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors.clone();
        // A moving tab band asks for the next frame; a settled one asks for nothing.
        if self.tabs_underline.is_animating(self.now_ms()) {
            window.request_animation_frame();
        }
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

/// The only source-branch notice the pinned metadata still shows.
///
/// A deleted source branch keeps its real head ref in the locator, so repeating a
/// "Branch deleted" pill duplicates that fact. An unavailable source has no ref to show,
/// so it keeps a distinct notice instead of silently looking like a local branch.
fn source_branch_notice(source: &SourceBranch) -> Option<&'static str> {
    match source {
        SourceBranch::Present { .. } | SourceBranch::Deleted { .. } => None,
        SourceBranch::Unavailable => Some("Source branch unavailable"),
    }
}

#[cfg(test)]
mod tests {
    use super::source_branch_notice;
    use crate::domain::pr_conversation::SourceBranch;

    #[test]
    fn deleted_source_keeps_the_branch_locator_without_a_duplicate_notice() {
        assert_eq!(
            source_branch_notice(&SourceBranch::Deleted {
                repository: "bob/demo".into()
            }),
            None
        );
        assert_eq!(
            source_branch_notice(&SourceBranch::Present {
                repository: "alice/demo".into()
            }),
            None
        );
        assert_eq!(
            source_branch_notice(&SourceBranch::Unavailable),
            Some("Source branch unavailable")
        );
    }
}
