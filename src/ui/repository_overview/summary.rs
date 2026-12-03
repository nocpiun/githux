//! Compact rendering; the host supplies all observations and decoded images.
use super::language_colors::linguist_color;
use super::*;
use crate::domain::repository_extras::{
    Contributor, ContributorKind, ExtrasCompleteness, LanguagesOutcome, Release, ReleaseSummary,
};
use crate::ui::tooltip::ui_tooltip;
use crate::ui::{badge::Badge, compact_status};
use ely_core::{
    data_display::Avatar,
    data_display::Tone,
    primitives::{Icon, IconName, Tooltip},
    theme::{ActiveTheme, AvatarSize, IconSize, TextSize},
    typography::Ellipsis,
};
use gpui::{
    AnyElement, App, Context, FontWeight, IntoElement, ParentElement, Render, Rgba, Styled, Window,
    div, prelude::*, px, relative,
};

impl Render for RepositoryOverview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // A repository that is confirmed to have no releases has nothing to summarize here, so the
        // whole Releases block (heading, zero badge, row and the gap it would reserve) is omitted
        // instead of being drawn empty. Unknown, loading, failed, partial and retained historical
        // observations keep the block with their existing loading/retry/freshness chrome.
        let commits = self
            .commits
            .as_ref()
            .and_then(|summary| self.commits_card(summary, cx));
        let releases = (!self.releases_confirmed_empty()).then(|| self.release_summary(cx));
        let contributors = self.contributor_summary(cx);
        let groups: Vec<_> = commits
            .into_iter()
            .chain(releases)
            .chain(contributors)
            .chain(self.additional_groups.iter().flat_map(|render| render(cx)))
            .collect();
        if groups.is_empty() {
            return div().flex_none().into_any_element();
        }
        div()
            .id("repository-overview")
            .debug_selector(|| "repository-overview".into())
            .w_full()
            .flex_none()
            .flex()
            .flex_wrap()
            .gap_x_8()
            .gap_y_3()
            .py_3()
            .text_color(cx.theme().colors.fg)
            .text_size(cx.theme().text_size(TextSize::Base))
            .children(groups)
            .into_any_element()
    }
}
impl RepositoryOverview {
    pub fn summary_group(
        id: &'static str,
        title: String,
        content: AnyElement,
        cx: &App,
    ) -> AnyElement {
        group(id, title, content, cx)
    }
}
fn group(id: &'static str, title: String, content: AnyElement, cx: &App) -> AnyElement {
    group_with_count(id, title, None, content, cx)
}
fn group_with_count(
    id: &'static str,
    title: String,
    count: Option<String>,
    content: AnyElement,
    cx: &App,
) -> AnyElement {
    group_shell(id, title, count, content, cx).into_any_element()
}
fn group_shell(
    id: &'static str,
    title: String,
    count: Option<String>,
    content: AnyElement,
    cx: &App,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .debug_selector(move || id.into())
        .flex()
        .flex_col()
        .gap_1p5()
        .max_w(px(300.0))
        .flex_none()
        .min_w_0()
        .overflow_hidden()
        .child(
            div()
                .debug_selector(move || format!("{id}-heading"))
                .flex()
                .items_center()
                .gap_1p5()
                .text_size(cx.theme().text_size(TextSize::Base))
                .font_weight(FontWeight::MEDIUM)
                .child(title)
                .children(count.map(|count| {
                    div()
                        .debug_selector(move || {
                            if id == "overview-releases" {
                                "overview-release-count".into()
                            } else {
                                format!("{id}-count")
                            }
                        })
                        .child(Badge::new(count))
                })),
        )
        .child(
            div()
                .min_w_0()
                .debug_selector(move || format!("{id}-body"))
                .child(content),
        )
}
fn activation_key(event: &gpui::KeyDownEvent) -> bool {
    !event.is_held
        && !event.keystroke.modifiers.modified()
        && matches!(event.keystroke.key.as_str(), "enter" | "space")
}
fn text(label: impl Into<String>, cx: &App) -> AnyElement {
    div()
        .min_w_0()
        .text_color(cx.theme().colors.fg_muted)
        .child(Ellipsis::new(label.into()))
        .into_any_element()
}
/// One release as the compact row presents it. The full REST list and the
/// metadata-only summary projection share this display shape.
struct ReleaseLine<'a> {
    id: u64,
    tag: &'a str,
    url: Option<&'a str>,
    draft: bool,
    prerelease: bool,
}

impl<'a> From<&'a Release> for ReleaseLine<'a> {
    fn from(release: &'a Release) -> Self {
        Self {
            id: release.id,
            tag: &release.tag_name,
            url: release.html_url.as_deref(),
            draft: release.draft,
            prerelease: release.prerelease,
        }
    }
}

impl<'a> From<&'a ReleaseSummary> for ReleaseLine<'a> {
    fn from(release: &'a ReleaseSummary) -> Self {
        Self {
            id: release.id,
            tag: &release.tag_name,
            url: release.html_url.as_deref(),
            draft: release.draft,
            prerelease: release.prerelease,
        }
    }
}

impl RepositoryOverview {
    fn commits_card(&self, summary: &CommitSummary, cx: &mut Context<Self>) -> Option<AnyElement> {
        let theme = cx.theme();
        let muted = theme.colors.fg_muted;
        let body = match summary {
            CommitSummary::Loading => {
                compact_status::loading("overview-commits-loading", "Loading commit count…", cx)
            }
            CommitSummary::Empty { .. } => return None,
            CommitSummary::Unknown => text("Commit count unavailable", cx),
            CommitSummary::Failed => compact_status::failed(
                "overview-commits-failed",
                "Could not load commits",
                "Open commit history to read the current ref.",
                None::<fn(&mut Window, &mut App)>,
                Some("overview-commits-failed"),
                cx,
            ),
            CommitSummary::Tip {
                subject, cached, ..
            } => div()
                .id("overview-commits-tip")
                .debug_selector(|| "overview-commits-tip".into())
                .flex()
                .items_center()
                .gap_2()
                .min_w_0()
                .tooltip(ui_tooltip(subject.clone()))
                .child(
                    div().flex_none().child(
                        Icon::new(IconName::GitCommitHorizontal)
                            .size(IconSize::Xs)
                            .color(muted),
                    ),
                )
                .child(div().min_w_0().child(Ellipsis::new(subject.clone())))
                .when(*cached && self.commit_cache_failed, |row| {
                    row.child(compact_status::cached("overview-commits-cached", None, cx))
                })
                .into_any_element(),
        };
        let click_binding = self.binding.clone();
        let key_binding = click_binding.clone();
        let count = summary.verified_count();
        Some(
            group_shell(
                "overview-commits",
                "Commits".into(),
                count.map(|count| count.to_string()),
                body,
                cx,
            )
            .role(gpui::Role::Link)
            .aria_label("Commits")
            .when_some(count, |card, count| {
                card.aria_description(format!("{count} commits"))
            })
            .track_focus(&self.commits_focus)
            .cursor_pointer()
            .focus_visible(|style| style.underline())
            .on_click(cx.listener(move |view, _, window, cx| {
                view.open_commits(&click_binding, window, cx);
            }))
            .on_key_down(
                cx.listener(move |view, event: &gpui::KeyDownEvent, window, cx| {
                    if activation_key(event) {
                        cx.stop_propagation();
                        view.open_commits(&key_binding, window, cx);
                    }
                }),
            )
            .into_any_element(),
        )
    }

    fn open_commits(
        &mut self,
        binding: &OverviewBinding,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if &self.binding == binding {
            self.emit(
                OverviewAction::OpenCommits {
                    binding: binding.clone(),
                },
                window,
                cx,
            );
        }
    }

    fn retry(&self, section: OverviewSection, message: &str) -> AnyElement {
        let binding = self.binding.clone();
        let this = self.owner.clone();
        compact_status::retry(
            format!("overview-retry-{}", section.id()),
            section.title(),
            message,
            false,
            move |window, cx| {
                let _ = this.update(cx, |view, cx| {
                    view.emit(
                        OverviewAction::Refresh {
                            binding: binding.clone(),
                            section,
                        },
                        window,
                        cx,
                    );
                });
            },
        )
    }
    /// A failure mark. A permanent size bound explains itself without a retry,
    /// because the identical bounded request would fail the same way; transient
    /// failures keep the single scoped retry.
    fn failure_mark(
        &self,
        section: OverviewSection,
        message: &str,
        unavailable: bool,
        denied: bool,
        prefix: &'static str,
        cx: &App,
    ) -> AnyElement {
        if !unavailable && !denied {
            return self.retry(section, message);
        }
        // Neither a permanent size bound nor a refused read is fixed by repeating the request.
        // A refusal names the authorization problem; the size bound names the next useful step.
        let id = format!("{prefix}-unavailable");
        let (label, reason) = if denied {
            (
                format!("{} not available to this account", section.title()),
                message.to_string(),
            )
        } else {
            (
                format!("{} unavailable", section.title()),
                message.to_string(),
            )
        };
        crate::ui::compact_status::failed(
            gpui::ElementId::Name(id.clone().into()),
            label,
            reason,
            None::<fn(&mut gpui::Window, &mut gpui::App)>,
            Some(&id),
            cx,
        )
    }
    /// Whether the supplied observations have established that this repository has no releases.
    ///
    /// A bounded summary that GitHub itself reports as zero, or a complete (not partial) release
    /// list read successfully with zero entries, is authoritative whichever provenance it carries.
    /// GitHub's list endpoint already includes drafts and prereleases, so an exhausted empty page
    /// leaves nothing for the latest endpoint to show either. Deciding on this observation alone is
    /// what keeps the block out of the layout during cache-first paint, background revalidation
    /// and offline fallback instead of drawing `Cached`, spinner, warning or retry chrome for a
    /// section that has no content.
    ///
    /// Still shown: no observation at all (idle, cold loading, cold failure), a partial list
    /// (unread pages may hold releases), a permanent size failure (unknown, never zero), and any
    /// non-empty observation — including draft- or prerelease-only repositories, whose `latest` is
    /// `None` but whose count, tag, `Cached` mark and retry presentation stay. A latest value that
    /// *does* carry a release while the count says none is two conflicting observations, so the
    /// block stays visible instead of trusting one.
    fn releases_confirmed_empty(&self) -> bool {
        let Some(data) = self.releases.value() else {
            return false;
        };
        if self.releases.is_partial() {
            return false;
        }
        if let Some(summary) = &data.summary {
            // GitHub's own count: zero is authoritative, but a latest release reported next to it
            // is a contradiction, so the block stays.
            return summary.total_count == 0 && summary.latest.is_none();
        }
        let Some(list) = &data.list else {
            return false;
        };
        if matches!(list.completeness, ExtrasCompleteness::Partial { .. })
            || !list.releases.is_empty()
        {
            return false;
        }
        // The independently applied endpoint wins when the host has one; otherwise the value the
        // grouped snapshot carries is all there is. `SectionState::value` covers `Ready`,
        // `Historical` and `Partial` (any of which can carry a release) and yields `None` for
        // `Loading`, `Idle` and `Error`, which supply no release of their own.
        let latest = self
            .latest
            .as_ref()
            .and_then(SectionState::value)
            .or(data.latest.as_ref());
        !latest.is_some_and(|latest| latest.release.is_some())
    }
    fn release_summary(&self, cx: &mut Context<Self>) -> AnyElement {
        let data = self.releases.value();
        let summary = data.and_then(|data| data.summary.as_ref());
        let list = data.and_then(|data| data.list.as_ref());
        let list_partial = self.releases.is_partial()
            || list.is_some_and(|list| {
                matches!(list.completeness, ExtrasCompleteness::Partial { .. })
            });
        let list_historical =
            self.releases.is_historical() || data.is_some_and(|data| data.historical);
        let retained_list = self.failures[0] && data.is_some();
        let retained_latest = summary.is_none()
            && self.failures[1]
            && self.latest.as_ref().and_then(SectionState::value).is_some();
        let title = "Releases".into();
        // A summary answered the count and the latest release through one bounded request, so its
        // own latest selection wins and the separately read list/latest states are not consulted.
        let (release, status): (Option<ReleaseLine<'_>>, &str) = match summary {
            Some(summary) => match summary.latest.as_ref() {
                Some(latest) => (Some(ReleaseLine::from(latest)), "No latest release"),
                None => (None, "No latest release"),
            },
            None => match self.latest.as_ref() {
                Some(
                    SectionState::Ready(value)
                    | SectionState::Historical { value, .. }
                    | SectionState::Partial { value, .. },
                ) => (
                    value.release.as_ref().map(ReleaseLine::from),
                    "No latest release",
                ),
                Some(SectionState::Loading) => (None, "Loading…"),
                Some(
                    SectionState::Error { .. }
                    | SectionState::Unavailable { .. }
                    | SectionState::Denied { .. },
                ) => (None, "Latest unavailable"),
                Some(SectionState::Idle) => (None, "Not loaded"),
                None => match data {
                    Some(data) => (
                        data.latest
                            .as_ref()
                            .and_then(|latest| latest.release.as_ref())
                            .map(ReleaseLine::from),
                        if data.latest.is_some() || data.latest_error.is_some() {
                            "Latest unavailable"
                        } else {
                            "Latest not loaded"
                        },
                    ),
                    None if self.releases.is_loading() => (None, "Loading…"),
                    None if self.releases.failure().is_some() => (None, "Releases unavailable"),
                    None => (None, "Not loaded"),
                },
            },
        };
        let loading_row = summary.is_none()
            && (matches!(self.latest.as_ref(), Some(SectionState::Loading))
                || (self.latest.is_none() && self.releases.is_loading()));
        let mut row = div().flex().items_center().gap_2().min_w_0();
        if release.is_none() && loading_row {
            row = row.child(crate::ui::compact_status::loading(
                "overview-releases-loading",
                "Loading releases…",
                cx,
            ));
        }
        if let Some(release) = release {
            let id = release.id;
            let tag = release.tag.to_string();
            let url = release.url.map(str::to_string);
            let binding = self.binding.clone();
            let key_action = OverviewAction::OpenRelease {
                binding: binding.clone(),
                release_id: id,
                tag_name: tag.clone(),
                html_url: url.clone(),
            };
            let version = div()
                .id("overview-release-version")
                .debug_selector(|| "overview-release-version".into())
                .tooltip(ui_tooltip(tag.clone()))
                .min_w_0()
                .child(Ellipsis::new(tag.clone()));
            row = row.child(
                div()
                    .flex_none()
                    .debug_selector(|| "overview-release-tag-icon".into())
                    .child(
                        Icon::new(IconName::Tag)
                            .size(IconSize::Xs)
                            .color(cx.theme().colors.fg_muted),
                    ),
            );
            row = row.child(if url.is_some() {
                version
                    .tab_index(0)
                    .cursor_pointer()
                    .text_color(cx.theme().colors.link)
                    .aria_label(format!("Release {tag}"))
                    .on_key_down(cx.listener(
                        move |view, event: &gpui::KeyDownEvent, window, cx| {
                            if activation_key(event) {
                                cx.stop_propagation();
                                view.emit(key_action.clone(), window, cx);
                            }
                        },
                    ))
                    .on_click(cx.listener(move |view, _, window, cx| {
                        view.emit(
                            OverviewAction::OpenRelease {
                                binding: binding.clone(),
                                release_id: id,
                                tag_name: tag.clone(),
                                html_url: url.clone(),
                            },
                            window,
                            cx,
                        )
                    }))
                    .into_any_element()
            } else {
                version.into_any_element()
            });
            // Historical snapshots are never promoted to a current verified Latest badge. A
            // metadata-only summary carries GitHub's own latest selection, so its value is not
            // re-derived from list order — but freshness still matters: a summary replayed from
            // cache, or one whose current read failed, describes an earlier observation and must
            // not present that version as the current Latest.
            let trusted_latest = if summary.is_some() {
                !self.releases.is_historical() && !list_historical && !self.failures[0]
            } else {
                !self.failures[1]
                    && match self.latest.as_ref() {
                        Some(SectionState::Ready(value)) => value.release.is_some(),
                        None => data.is_some_and(|data| {
                            !data.latest_historical
                                && !data.historical
                                && data.latest_error.is_none()
                                && data
                                    .latest
                                    .as_ref()
                                    .is_some_and(|latest| latest.release.is_some())
                        }),
                        _ => false,
                    }
            };
            if trusted_latest && !release.draft && !release.prerelease {
                row = row.child(
                    div()
                        .debug_selector(|| "overview-latest-badge".into())
                        .child(Badge::new("Latest").tone(Tone::Success).outline()),
                );
            }
            if release.draft {
                row = row.child(
                    div()
                        .debug_selector(|| "overview-draft".into())
                        .child(text("Draft", cx)),
                );
            }
            if release.prerelease {
                row = row.child(
                    div()
                        .debug_selector(|| "overview-prerelease".into())
                        .child(text("Pre-release", cx)),
                );
            }
            if let Some((date_id, label)) = &self.date_label
                && *date_id == id
            {
                row = row.child(text(format!("· {label}"), cx));
            }
        } else if !loading_row {
            if status == "No latest release" {
                row = row.child(crate::ui::compact_status::empty("No latest release", cx));
            } else {
                row = row.child(text(status, cx));
            }
        }
        let list_failed = self.releases.failure();
        let latest_failed = if summary.is_some() {
            None
        } else {
            self.latest
                .as_ref()
                .and_then(SectionState::failure)
                .or_else(|| {
                    self.latest
                        .is_none()
                        .then(|| data.and_then(|data| data.latest_error.as_deref()))
                        .flatten()
                })
        };
        let latest_unavailable = summary.is_none()
            && self
                .latest
                .as_ref()
                .is_some_and(SectionState::is_unavailable);
        if let Some(error) = list_failed {
            row = row.child(self.failure_mark(
                OverviewSection::Releases,
                error,
                self.releases.is_unavailable(),
                self.releases.is_denied(),
                "overview-releases",
                cx,
            ));
        } else if let Some(error) = latest_failed {
            row = row.child(self.failure_mark(
                OverviewSection::Releases,
                error,
                latest_unavailable,
                self.latest.as_ref().is_some_and(SectionState::is_denied),
                "overview-latest",
                cx,
            ));
        }
        if summary.is_none()
            && !loading_row
            && list_failed.is_none()
            && latest_failed.is_none()
            && (list_partial || self.latest.as_ref().is_some_and(SectionState::is_partial))
        {
            row = row.child(compact_status::failed(
                "overview-releases-coverage",
                "Some releases may be missing",
                "Open Releases to check the available versions.",
                None::<fn(&mut Window, &mut App)>,
                Some("overview-releases-coverage"),
                cx,
            ));
        }
        let feedback = (retained_list || retained_latest).then(|| {
            let cached_latest = retained_latest
                && self
                    .latest
                    .as_ref()
                    .is_some_and(SectionState::is_historical);
            let age = if retained_list && list_historical {
                Some(
                    self.releases
                        .sync_label()
                        .or_else(|| data.and_then(|data| data.sync_label.as_deref())),
                )
            } else if cached_latest {
                Some(self.latest.as_ref().and_then(SectionState::sync_label))
            } else {
                None
            };
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .children(age.map(|age| {
                    compact_status::cached("overview-releases-cached", age.map(str::to_owned), cx)
                }))
                .children(
                    (list_failed.is_none() && latest_failed.is_none())
                        .then(|| self.retry(OverviewSection::Releases, "Releases refresh failed")),
                )
        });
        let count = data
            .filter(|_| !list_partial && !list_historical && !self.failures[0])
            .and_then(|data| data.release_count())
            .map(|count| count.to_string());
        group_with_count(
            "overview-releases",
            title,
            count,
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(row)
                .children(feedback)
                .into_any_element(),
            cx,
        )
    }
    fn contributor_summary(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let loading = self.contributors_refreshing || self.contributors.is_loading();
        let mut row = div().flex().items_center().gap_1().min_w_0();
        if let Some(outcome) = self.contributors.value() {
            const VISIBLE_AVATARS: usize = 5;
            let incomplete = self.contributors.is_partial()
                || matches!(outcome.completeness, ExtrasCompleteness::Partial { .. });
            if outcome.contributors.is_empty() && !incomplete && !loading {
                return None;
            }
            for (index, contributor) in outcome
                .contributors
                .iter()
                .take(VISIBLE_AVATARS)
                .enumerate()
            {
                let name = contributor_display(contributor);
                let linked = contributor.kind() == ContributorKind::GitHubUser
                    && contributor.html_url.is_some();
                let label = if contributor.kind() == ContributorKind::Anonymous {
                    format!("{name} · Anonymous contributor")
                } else {
                    name.clone()
                };
                let mut avatar =
                    Avatar::new(("overview-avatar-image", index), name).size(AvatarSize::Sm);
                if let Some(image) = contributor.id.and_then(|id| self.avatar_images.get(&id)) {
                    avatar = avatar.image(image.clone());
                }
                let avatar = div()
                    .id(("overview-avatar", index))
                    .debug_selector(move || format!("overview-avatar-{index}"))
                    .aria_label(label.clone())
                    .tooltip(ui_tooltip(label))
                    .child(avatar);
                row = row.child(if linked {
                    let binding = self.binding.clone();
                    let login = contributor.login.clone();
                    let url = contributor.html_url.clone();
                    let key_action = OverviewAction::OpenContributor {
                        binding: binding.clone(),
                        login: login.clone(),
                        html_url: url.clone(),
                    };
                    avatar
                        .tab_index(0)
                        .cursor_pointer()
                        .on_key_down(cx.listener(
                            move |view, event: &gpui::KeyDownEvent, window, cx| {
                                if activation_key(event) {
                                    cx.stop_propagation();
                                    view.emit(key_action.clone(), window, cx);
                                }
                            },
                        ))
                        .on_click(cx.listener(move |view, _, window, cx| {
                            view.emit(
                                OverviewAction::OpenContributor {
                                    binding: binding.clone(),
                                    login: login.clone(),
                                    html_url: url.clone(),
                                },
                                window,
                                cx,
                            )
                        }))
                        .into_any_element()
                } else {
                    avatar.into_any_element()
                });
            }
            if outcome.contributors.len() > VISIBLE_AVATARS {
                let omitted = outcome.contributors.len() - VISIBLE_AVATARS;
                row = row.child(
                    div()
                        .debug_selector(move || format!("overview-contributors-overflow-{omitted}"))
                        .child(text(format!("+{omitted}"), cx)),
                );
            }
            if incomplete && !loading {
                row = row.child(compact_status::failed(
                    "overview-contributors-coverage",
                    "Some contributors may be missing",
                    "Check the repository’s contributors on GitHub for additional results.",
                    None::<fn(&mut Window, &mut App)>,
                    Some("overview-contributors-coverage"),
                    cx,
                ));
            }
        } else if !loading {
            row = row.child(self.failure_mark(
                OverviewSection::Contributors,
                self.contributors.failure()?,
                self.contributors.is_unavailable(),
                self.contributors.is_denied(),
                "overview-contributors",
                cx,
            ));
        }
        if loading {
            row = row.child(compact_status::loading(
                "overview-contributors-loading",
                "Loading contributors…",
                cx,
            ));
        }
        let feedback =
            (!loading && self.failures[2] && self.contributors.value().is_some()).then(|| {
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .children(self.contributors.is_historical().then(|| {
                        compact_status::cached(
                            "overview-contributors-cached",
                            self.contributors.sync_label().map(str::to_owned),
                            cx,
                        )
                    }))
                    .child(self.retry(OverviewSection::Contributors, "Contributors refresh failed"))
            });
        Some(group(
            "overview-contributors",
            "Contributors".into(),
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(row)
                .children(feedback)
                .into_any_element(),
            cx,
        ))
    }
    /// Uses the same languages state as the repository service composition.
    /// The host places this at the page bottom; no title, legend or text row.
    pub fn language_bar(&self, cx: &App) -> AnyElement {
        let Some(segments) = self.languages.value().and_then(language_segments) else {
            return self.languages.failure().map_or_else(
                || div().into_any_element(),
                |error| {
                    self.failure_mark(
                        OverviewSection::Languages,
                        error,
                        self.languages.is_unavailable(),
                        self.languages.is_denied(),
                        "overview-languages",
                        cx,
                    )
                },
            );
        };
        let failed = self.failures[3];
        let historical = failed && self.languages.is_historical();
        let sync_label = self.languages.sync_label().map(str::to_string);
        let bar = (!segments.is_empty()).then(|| {
            div()
                .id("overview-language-bar")
                .debug_selector(|| "overview-language-bar".into())
                .flex()
                .flex_none()
                .w_full()
                .h(px(4.0))
                .overflow_hidden()
                .children(segments.into_iter().enumerate().map(|(index, segment)| {
                    let label = match (historical, sync_label.as_deref()) {
                        (true, Some(sync)) => {
                            format!(
                                "{} {} · cached ({sync})",
                                segment.name,
                                format_share(segment.share)
                            )
                        }
                        (true, None) => {
                            format!("{} {} · cached", segment.name, format_share(segment.share))
                        }
                        (false, _) => format!("{} {}", segment.name, format_share(segment.share)),
                    };
                    div()
                        .id(("overview-language-segment", index))
                        .debug_selector(move || format!("overview-language-segment-{index}"))
                        .w(relative(segment.share as f32))
                        .h_full()
                        .flex_none()
                        .bg(segment
                            .color
                            .unwrap_or_else(|| Rgba::from(cx.theme().colors.fg_subtle)))
                        .aria_label(label.clone())
                        .tooltip(Tooltip::rich(move |_, cx| {
                            crate::ui::tooltip::ui_tooltip_content(label.clone(), cx)
                                .debug_selector(|| "repository-language-tooltip".into())
                                .into_any_element()
                        }))
                }))
                .into_any_element()
        });
        div()
            .flex()
            .flex_col()
            .flex_none()
            .w_full()
            .when(failed, |column| {
                column.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .children(historical.then(|| {
                            compact_status::cached("overview-languages-cached", sync_label, cx)
                        }))
                        .child(self.retry(OverviewSection::Languages, "Languages refresh failed")),
                )
            })
            .children(bar)
            .into_any_element()
    }
}

pub(crate) fn contributor_display(contributor: &Contributor) -> String {
    contributor
        .name
        .as_deref()
        .filter(|name| !name.is_empty())
        .or(contributor.login.as_deref())
        .unwrap_or("Anonymous contributor")
        .to_string()
}
#[derive(Debug)]
pub(crate) struct Segment {
    pub name: String,
    pub share: f64,
    /// GitHub Linguist's own color for the language. `None` for names the pinned table does not
    /// know and for languages Linguist leaves colorless; those draw with the neutral fallback
    /// instead of an invented chart hue.
    pub color: Option<Rgba>,
}
/// Checked byte arithmetic; never trust independently rounded/malformed supplied shares.
pub(crate) fn language_segments(outcome: &LanguagesOutcome) -> Option<Vec<Segment>> {
    let total = outcome
        .languages
        .iter()
        .try_fold(0u64, |sum, item| sum.checked_add(item.bytes))?;
    if total != outcome.total_bytes {
        return None;
    }
    if total == 0 {
        return Some(Vec::new());
    }
    let mut languages: Vec<_> = outcome
        .languages
        .iter()
        .filter(|item| item.bytes > 0)
        .collect();
    languages.sort_by(|a, b| b.bytes.cmp(&a.bytes).then(a.name.cmp(&b.name)));
    let result: Vec<_> = languages
        .iter()
        .map(|item| Segment {
            name: item.name.clone(),
            share: item.bytes as f64 / total as f64,
            color: linguist_color(&item.name),
        })
        .collect();
    Some(result)
}
pub(crate) fn format_share(share: f64) -> String {
    if share > 0.0 && share < 0.005 {
        "<1%".into()
    } else {
        format!("{:.0}%", share * 100.0)
    }
}
