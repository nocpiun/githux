use crate::ui::tooltip::ui_tooltip;
use ely_core::{
    primitives::{Icon, IconName},
    theme::{ActiveTheme, IconSize, Radius, TextSize},
    typography::Ellipsis,
};
use gpui::{
    AnyElement, App, Axis, Context, FontWeight, Hsla, InteractiveElement, IntoElement,
    KeyDownEvent, MouseButton, ParentElement, Render, Role, StatefulInteractiveElement, Styled,
    Window, div, prelude::FluentBuilder, px, relative,
};
use unicode_segmentation::UnicodeSegmentation;

use crate::{
    domain::{ProfileBasic, ProfileRepo},
    ui::{
        profile::heatmap::{CellLevel, DayPresentation},
        scroll::{self, Bar, BarId, Placement, Style},
    },
};

use super::{
    PresentationError, ProfileActionKind, ProfileProvenance, ProfileView, RepositoryTarget,
    SectionState, model::repository_presentation,
};

const CELL: f32 = 12.0;
const CELL_GAP: f32 = 3.0;

impl ProfileView {
    pub(super) fn provenance_badges(
        &self,
        id_prefix: &'static str,
        provenance: Option<&ProfileProvenance>,
        retry_action: ProfileActionKind,
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        let Some(prov) = provenance else {
            return Vec::new();
        };
        let mut badges = Vec::new();
        if prov.revalidation_failed {
            badges.push(crate::ui::compact_status::cached(
                format!("{id_prefix}-provenance-historical"),
                prov.relative_time(self.now),
                cx,
            ));
            if self.on_action.is_some() {
                let scope = match retry_action {
                    ProfileActionKind::RetryBasic => "profile summary",
                    ProfileActionKind::RetryRepositories => "repositories",
                    ProfileActionKind::RetryContributions => "contributions",
                    ProfileActionKind::RetryReadme => "profile README",
                    _ => "profile section",
                };
                let request = self.request();
                let weak = cx.weak_entity();
                badges.push(crate::ui::compact_status::retry(
                    format!("{id_prefix}-cache-retry"),
                    scope,
                    "Refresh failed. Showing cached content.",
                    false,
                    move |window, cx| {
                        let _ = weak.update(cx, |view, cx| {
                            if view.accepts(&request) {
                                view.emit(retry_action.clone(), window, cx);
                            }
                        });
                    },
                ));
            }
        }
        if let Some(reason) = prov.partial_reason() {
            let reason = reason.to_string();
            let selector = format!("{id_prefix}-provenance-partial");
            badges.push(
                div()
                    .id(gpui::ElementId::Name(selector.clone().into()))
                    .debug_selector(move || selector.clone())
                    .tooltip(ui_tooltip(reason))
                    .child(
                        crate::ui::badge::Badge::new("Partial")
                            .tone(ely_core::data_display::Tone::Warning),
                    )
                    .into_any_element(),
            );
        }
        badges
    }
}

fn section_heading_with_badges(
    title: &'static str,
    detail: Option<String>,
    badges: Vec<AnyElement>,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    div()
        .flex()
        .items_center()
        .flex_wrap()
        .gap_2()
        .child(
            div()
                .text_size(theme.text_size(TextSize::Lg))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.colors.fg)
                .child(title),
        )
        .children(detail.map(|detail| {
            div()
                .text_size(theme.text_size(TextSize::Sm))
                .font_weight(FontWeight::NORMAL)
                .text_color(theme.colors.fg_subtle)
                .child(detail)
        }))
        .children(badges)
        .into_any_element()
}

fn section_heading(title: &'static str, detail: Option<String>, cx: &App) -> AnyElement {
    section_heading_with_badges(title, detail, Vec::new(), cx)
}

fn panel(child: AnyElement, cx: &App) -> AnyElement {
    let theme = cx.theme();
    div()
        .w_full()
        .min_w_0()
        .overflow_hidden()
        .p_4()
        .rounded(theme.radius(Radius::Lg))
        .border_1()
        .border_color(theme.colors.border)
        .bg(theme.colors.surface)
        .child(child)
        .into_any_element()
}

pub(super) fn state_panel(state: &PresentationError, cx: &App) -> AnyElement {
    state_panel_with_retry(
        "profile-section-error",
        state,
        None::<fn(&mut Window, &mut App)>,
        cx,
    )
}

pub(super) fn state_panel_with_retry(
    id: &'static str,
    state: &PresentationError,
    on_retry: Option<impl Fn(&mut Window, &mut App) + 'static>,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let message = state.message();
    let mark = crate::ui::compact_status::failed(
        format!("{id}-mark"),
        "Section could not be loaded",
        message,
        on_retry,
        Some("profile-section-error-mark"),
        cx,
    );
    div()
        .id(id)
        .debug_selector(|| "profile-section-error".to_string())
        .flex()
        .items_center()
        .gap_2()
        .p_3()
        .rounded(theme.radius(Radius::Md))
        .bg(theme.colors.surface)
        .text_size(theme.text_size(TextSize::Sm))
        .text_color(theme.colors.warning)
        .tooltip(ui_tooltip(message))
        .child(mark)
        .child(message)
        .into_any_element()
}

pub(super) fn loading(label: &'static str, cx: &App) -> AnyElement {
    div()
        .debug_selector(|| "profile-section-loading".to_string())
        .flex()
        .items_center()
        .gap_2()
        .p_3()
        .text_size(cx.theme().text_size(TextSize::Sm))
        .text_color(cx.theme().colors.fg_subtle)
        .child(crate::ui::compact_status::loading(
            label.replace(' ', "-"),
            label,
            cx,
        ))
        .child(label)
        .into_any_element()
}

pub(super) fn clean(value: &Option<String>) -> Option<&str> {
    value.as_deref().map(str::trim).filter(|v| !v.is_empty())
}

pub(super) fn initials(basic: &ProfileBasic) -> String {
    let display = clean(&basic.name).unwrap_or_else(|| basic.login.trim());
    let mut words = display.split_whitespace().filter(|word| !word.is_empty());
    let first = words.next().unwrap_or("?");
    let second = words.next();
    let grapheme = |word: &str| {
        word.trim_start_matches('@')
            .graphemes(true)
            .next()
            .unwrap_or("?")
            .to_uppercase()
    };
    match second {
        Some(second) => format!("{}{}", grapheme(first), grapheme(second)),
        None => grapheme(first),
    }
}

impl Render for ProfileView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let background = cx.theme().colors.surface;
        let measure_owner = cx.entity().downgrade();
        let measure = gpui::canvas(
            move |bounds, _, cx| {
                let _ = measure_owner.update(cx, |view, cx| {
                    let width = f32::from(bounds.size.width);
                    if (view.content_width - width).abs() > 0.5 {
                        view.content_width = width;
                        cx.notify();
                    }
                });
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full();
        self.tick_scroll(window, cx.reduce_motion());
        self.repository_keyboard_focus = self.repository_focus.is_focused(window);
        self.heatmap_keyboard_focus = self.heatmap_focus.is_focused(window);
        let header = self.identity_header(cx);
        let owned = self.showing_owned_repositories();
        let tabs = self.profile_tabs(cx);
        let (header, content) = if owned {
            let controls = self.owned_repository_controls(window, cx);
            (
                Some(
                    div()
                        .px_6()
                        .pt_4()
                        .pb_2()
                        .min_h_0()
                        .overflow_hidden()
                        .flex()
                        .flex_col()
                        .gap_3()
                        .child(header)
                        .child(tabs)
                        .child(controls),
                ),
                None,
            )
        } else {
            let readme = self.render_readme(cx);
            let repositories = self.render_repositories(cx);
            let contributions = self.render_contributions(window, cx);
            (
                None,
                Some(
                    div()
                        .w_full()
                        .max_w_full()
                        .overflow_hidden()
                        .min_w_0()
                        .px_6()
                        .py_4()
                        .flex()
                        .flex_col()
                        .gap_3()
                        .child(header)
                        .child(tabs)
                        .children(readme)
                        .child(repositories)
                        .child(contributions),
                ),
            )
        };
        let (page_scroll, page_motion) = if owned {
            (
                &self.owned_repositories.scroll,
                &self.owned_repositories.motion,
            )
        } else {
            (&self.page_scroll, &self.page_motion)
        };
        let now = self.now_ms();
        if self.page_bars.dragging().is_some() && !cx.has_active_drag() {
            self.page_bars.settle(page_motion, now, cx.reduce_motion());
        }
        let page_opacity = self.page_bars.opacity(now);
        if self.page_bars.is_animating() {
            window.request_animation_frame();
        }
        let page_target = page_motion.clone();
        let page_drag = cx.entity().downgrade();
        let page_bar = Bar {
            target: page_motion,
            id: BarId {
                owner: cx.entity_id(),
                name: "profile-page-scrollbar",
                axis: Axis::Vertical,
            },
            placement: Placement::overlay(1.5, 8.0),
            style: Style::DEFAULT,
            opacity: page_opacity,
            on_drag: std::rc::Rc::new(move |axis, active, _, cx| {
                let _ = page_drag.update(cx, |view, cx| {
                    view.page_bars.drag(
                        &page_target,
                        axis,
                        active,
                        view.now_ms(),
                        cx.reduce_motion(),
                    );
                    cx.notify();
                });
            }),
        }
        .render(cx);
        div()
            .id("profile-overview")
            .debug_selector(move || {
                if owned {
                    "profile-owned-repositories"
                } else {
                    "profile-overview"
                }
                .to_string()
            })
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .bg(background)
            .text_color(cx.theme().colors.fg)
            .on_hover(cx.listener(|view, hovered, _, cx| {
                if view
                    .page_bars
                    .hover(*hovered, view.now_ms(), cx.reduce_motion())
                {
                    cx.notify();
                }
            }))
            .children(header)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(if owned {
                        // The cards are direct scroll children so keyboard selection can reveal them.
                        div()
                            .id("profile-owned-scroll")
                            .debug_selector(|| "profile-owned-scroll".to_string())
                            .size_full()
                            .min_h_0()
                            .overflow_y_scroll()
                            .track_scroll(page_scroll)
                            .track_focus(&self.owned_repositories.focus)
                            .on_key_down(cx.listener(Self::owned_repository_key))
                            .px_6()
                            .py_2()
                            .gap_2()
                            .flex()
                            .flex_col()
                            .children(self.owned_repository_rows(window, cx))
                    } else {
                        div()
                            .id("profile-page-scroll")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(page_scroll)
                            .children(content)
                    })
                    .children(self.owned_repository_continuation(cx))
                    .child(scroll::wheel_overlay(
                        "profile-page",
                        Axis::Vertical,
                        page_motion.clone(),
                    ))
                    .child(page_bar),
            )
            .child(measure)
    }
}

impl ProfileView {
    fn profile_tabs(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let active = usize::from(self.showing_owned_repositories());
        let hover = theme.colors.hover;
        let band = self.overview_underline.layer(
            active,
            theme.colors.accent,
            theme.reduced_motion || cx.reduce_motion(),
            self.now_ms(),
        );
        let tabs = [
            ("Overview", "profile-overview-tab", IconName::BookOpen),
            ("Repositories", "profile-owned-tab", IconName::BookOpen),
        ];
        div()
            .id("profile-tabs")
            .w_full()
            .flex()
            .role(Role::TabList)
            .border_b_1()
            .border_color(theme.colors.border)
            .children(
                tabs.into_iter()
                    .enumerate()
                    .map(|(index, (label, id, icon))| {
                        let selected = index == active;
                        div()
                            .id(id)
                            .debug_selector(move || id.to_string())
                            .role(Role::Tab)
                            .aria_selected(selected)
                            .track_focus(&self.owned_repositories.tab_focus[index])
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .justify_center()
                            .gap_2()
                            .pt_2()
                            .pb(px(10.0))
                            .px_2()
                            .w(px(if index == 0 { 112.0 } else { 130.0 }))
                            .text_size(theme.text_size(TextSize::Sm))
                            .when(selected, |tab| tab.font_weight(FontWeight::SEMIBOLD))
                            .when(!selected, |tab| tab.text_color(theme.colors.fg_muted))
                            .hover(move |tab| tab.bg(hover))
                            .focus_visible(move |tab| tab.bg(hover))
                            .on_click(cx.listener(move |view, _, window, cx| {
                                view.select_profile_tab(index == 1, window, cx)
                            }))
                            .on_key_down(cx.listener(
                                move |view, event: &KeyDownEvent, window, cx| {
                                    let next = match event.keystroke.key.as_str() {
                                        "left" | "right" => 1 - index,
                                        "enter" | "space" => index,
                                        _ => return,
                                    };
                                    window.focus(&view.owned_repositories.tab_focus[next], cx);
                                    view.select_profile_tab(next == 1, window, cx);
                                    cx.stop_propagation();
                                },
                            ))
                            .child(Icon::new(icon).size(IconSize::Sm))
                            .child(label)
                            .child(self.overview_underline.probe(index))
                    }),
            )
            .child(band)
            .into_any_element()
    }

    fn render_readme(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let body = match &self.readme {
            // A confirmed absence — no eligible public same-name repository, no root README, or
            // an unproven/incomplete discovery — is a normal optional outcome. The whole
            // optional section is omitted, including its border, header and any error sentence,
            // so it leaves no empty gap. The distinction from a real failure stays internal in
            // `SectionState`.
            SectionState::Unavailable(_) => return None,
            SectionState::Loading => loading("Loading profile README…", cx),
            // A real failure keeps one compact warning mark with its reason in the tooltip and
            // accessible name. Retry is offered when the host registered an action handler.
            SectionState::Error(error) => {
                let retry = self.on_action.is_some().then(|| {
                    let request = self.request();
                    let weak = cx.weak_entity();
                    move |window: &mut Window, cx: &mut App| {
                        let _ = weak.update(cx, |view, cx| {
                            if view.accepts(&request) {
                                view.emit(ProfileActionKind::RetryReadme, window, cx);
                            }
                        });
                    }
                });
                crate::ui::compact_status::failed(
                    "profile-readme-error",
                    "Profile README could not be loaded",
                    error.message(),
                    retry,
                    Some("profile-readme-error"),
                    cx,
                )
            }
            SectionState::Ready(()) => div()
                .debug_selector(|| "profile-readme-reader".to_string())
                .w_full()
                .max_w_full()
                .min_w_0()
                // The README participates in the Profile page's own flow: ReaderView's Flow layout
                // reports natural height and the page scrolls it. No Profile-owned fixed height or
                // overflow viewport here.
                .child(self.reader.clone().expect("ready README owns a ReaderView"))
                .into_any_element(),
        };
        let identity = self.reader.as_ref().map(|reader| {
            let context = reader.read(cx).context();
            format!("{} / {}", context.owner(), context.path())
        });
        let readme_badges = self.provenance_badges(
            "profile-readme",
            self.readme_provenance.as_ref(),
            ProfileActionKind::RetryReadme,
            cx,
        );
        let header_row = if identity.is_some() || !readme_badges.is_empty() {
            Some(
                div()
                    .flex()
                    .items_center()
                    .flex_wrap()
                    .gap_2()
                    .children(identity.map(|identity| {
                        div()
                            .font_family(cx.theme().mono_family.clone())
                            .text_size(cx.theme().text_size(TextSize::Xs))
                            .text_color(cx.theme().colors.fg_muted)
                            .child(crate::ui::script_runs::styled_code(identity, []))
                    }))
                    .children(readme_badges)
                    .into_any_element(),
            )
        } else {
            None
        };
        Some(
            div()
                .debug_selector(|| "profile-readme-section".to_string())
                .w_full()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_1()
                .p_3()
                .rounded(cx.theme().radius(Radius::Md))
                .border_1()
                .border_color(cx.theme().colors.border)
                .children(header_row)
                .child(body)
                .into_any_element(),
        )
    }

    fn render_repositories(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let SectionState::Ready(pinned) = self.repositories.clone() else {
            let body = match &self.repositories {
                SectionState::Loading => loading("Loading repository pins…", cx),
                SectionState::Error(error) => {
                    let retry = self.on_action.is_some().then(|| {
                        let request = self.request();
                        let weak = cx.weak_entity();
                        move |window: &mut Window, cx: &mut App| {
                            let _ = weak.update(cx, |view, cx| {
                                if view.accepts(&request) {
                                    view.emit(ProfileActionKind::RetryRepositories, window, cx);
                                }
                            });
                        }
                    });
                    state_panel_with_retry("profile-repositories-error", error, retry, cx)
                }
                SectionState::Unavailable(message) => div()
                    .p_3()
                    .text_color(cx.theme().colors.fg_subtle)
                    .child(message.clone())
                    .into_any_element(),
                SectionState::Ready(_) => unreachable!(),
            };
            return div()
                .debug_selector(|| "profile-repositories-section".to_string())
                .child(section_heading("Pinned repositories", None, cx))
                .child(panel(body, cx))
                .into_any_element();
        };
        let presentation = repository_presentation(&pinned);
        let count = presentation.repositories.len();
        let repo_badges = self.provenance_badges(
            "profile-repositories",
            self.repositories_provenance.as_ref(),
            ProfileActionKind::RetryRepositories,
            cx,
        );
        self.selected_repository = self.selected_repository.min(count.saturating_sub(1));
        let cards = presentation
            .repositories
            .iter()
            .enumerate()
            .map(|(index, repo)| {
                self.repository_card(index, repo, false, self.repository_keyboard_focus, cx)
            })
            .collect::<Vec<_>>();
        let body = if cards.is_empty() {
            div()
                .debug_selector(|| "profile-repositories-empty".to_string())
                .p_3()
                .text_size(cx.theme().text_size(TextSize::Sm))
                .text_color(cx.theme().colors.fg_subtle)
                .child(
                    presentation
                        .empty
                        .unwrap_or("No repository pins were returned."),
                )
                .into_any_element()
        } else {
            div()
                .debug_selector(|| "profile-repository-list".to_string())
                .id("profile-repository-list")
                .track_focus(&self.repository_focus)
                .border_1()
                .border_color(gpui::transparent_black())
                .focus(|style| style.border_1().border_color(cx.theme().colors.focus))
                .rounded(cx.theme().radius(Radius::Md))
                .grid()
                .grid_cols(self.repository_columns() as u16)
                .gap_2()
                .children(cards)
                .on_key_down(
                    cx.listener(|view, event, window, cx| view.repository_key(event, window, cx)),
                )
                .into_any_element()
        };
        div()
            .debug_selector(|| "profile-repositories-section".to_string())
            .flex()
            .flex_col()
            .gap_2()
            .min_w_0()
            .child(section_heading_with_badges(
                presentation.title,
                Some(format!("{count}")),
                repo_badges,
                cx,
            ))
            .children(presentation.note.map(|note| {
                div()
                    .debug_selector(|| "profile-repository-note".to_string())
                    .text_size(cx.theme().text_size(TextSize::Xs))
                    .text_color(cx.theme().colors.fg_subtle)
                    .child(note)
            }))
            .child(body)
            .into_any_element()
    }

    pub(super) fn repository_card(
        &self,
        index: usize,
        repo: &ProfileRepo,
        owned: bool,
        focused: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let request = self.request();
        let target = RepositoryTarget::from_repo(repo);
        let name = target.name_with_owner.clone();
        let selected = if owned {
            self.owned_repositories.selected_row
        } else {
            self.selected_repository
        };
        let card_id = if owned {
            "profile-owned-repository"
        } else {
            "profile-repository"
        };
        let description = clean(&repo.description).unwrap_or("").to_string();
        let visibility = repo
            .is_private
            .map(|private| if private { "Private" } else { "Public" });
        let mut stats = Vec::new();
        if let Some(language) = clean(&repo.primary_language) {
            stats.push(
                div()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .child(
                        div()
                            .size(px(8.0))
                            .rounded_full()
                            .bg(theme.colors.fg_subtle),
                    )
                    .child(language.to_string())
                    .into_any_element(),
            );
        }
        if let Some(stars) = repo.stargazer_count {
            stats.push(stat(IconName::Star, compact_count(stars), cx));
        }
        if let Some(forks) = repo.fork_count.filter(|count| *count > 0) {
            stats.push(stat(IconName::GitBranch, compact_count(forks), cx));
        }
        div()
            .id((card_id, index))
            .debug_selector(move || format!("{card_id}-{index}"))
            .role(Role::Button)
            .aria_label(format!("Open repository {name}"))
            .cursor_pointer()
            .when(owned, |card| card.flex_none())
            .min_w_0()
            // No fixed card height: a 1–3 line description makes the card and its grid row grow,
            // while the description itself is clamped by real line layout, never by char count.
            .p_3()
            .flex()
            .flex_col()
            .gap_1()
            .rounded(theme.radius(Radius::Md))
            .border_1()
            .border_color(if focused && selected == index {
                theme.colors.focus
            } else {
                theme.colors.border
            })
            .bg(theme.colors.surface.opacity(0.35))
            .hover(|s| s.bg(theme.colors.hover.opacity(0.5)))
            .tooltip(ui_tooltip(name.clone()))
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .on_click(cx.listener(move |view, _, window, cx| {
                if view.accepts(&request) {
                    if owned {
                        view.owned_repositories.selected_row = index;
                        view.emit(
                            ProfileActionKind::OpenOwnedRepository(target.clone()),
                            window,
                            cx,
                        );
                    } else {
                        view.selected_repository = index;
                        view.emit(ProfileActionKind::Repository(target.clone()), window, cx);
                    }
                }
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .min_w_0()
                    .child(
                        Icon::new(IconName::BookOpen)
                            .size(IconSize::Sm)
                            .color(theme.colors.fg_muted),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .font_weight(FontWeight::MEDIUM)
                            .text_size(theme.text_size(TextSize::Sm))
                            .text_color(theme.colors.link)
                            .child(Ellipsis::new(name)),
                    )
                    .children(visibility.map(|label| {
                        div()
                            .flex_none()
                            .px_1p5()
                            .rounded_full()
                            .border_1()
                            .border_color(theme.colors.border)
                            .text_size(theme.text_size(TextSize::Xs))
                            .text_color(theme.colors.fg_muted)
                            .child(label)
                    })),
            )
            .child({
                // Real wrapping plus a three-line clamp: `line_clamp` truncates the glyphs with an
                // ellipsis on the third line, and `max_h` is exactly three of the same measured
                // line boxes, so a longer description cannot grow the card further. The height
                // comes from the text metrics, never a character count.
                let line = theme.text_size(TextSize::Sm);
                let three_lines = line * 1.45 * 3.0;
                div()
                    .id(("profile-repository-description", index))
                    .debug_selector(move || format!("profile-repository-description-{index}"))
                    .tooltip(ui_tooltip(description.clone()))
                    .min_w_0()
                    // The text wraps and clamps by real line layout; this maximum is the height of
                    // three of those real lines, so 1–3 lines keep their natural height while a
                    // longer description cannot grow the card past the third line.
                    .max_h(three_lines)
                    .overflow_hidden()
                    .text_size(line)
                    .line_height(relative(1.45))
                    .text_color(theme.colors.fg_muted)
                    .line_clamp(3)
                    .child(description)
            })
            .child(
                // The footer starts at the card's content edge, directly under the repository
                // icon column. It does not inherit the title text's 24px icon offset.
                div()
                    .debug_selector(move || format!("profile-repository-stats-{index}"))
                    .mt_auto()
                    .flex()
                    .items_center()
                    .gap_4()
                    .text_size(theme.text_size(TextSize::Xs))
                    .text_color(theme.colors.fg_muted)
                    .children(stats),
            )
            .into_any_element()
    }

    fn repository_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let SectionState::Ready(pinned) = &self.repositories else {
            return;
        };
        let count = repository_presentation(pinned).repositories.len();
        if count == 0 {
            return;
        }
        let key = event.keystroke.key.as_str();
        let columns = self.repository_columns();
        match key {
            "right" => {
                if columns > 1
                    && self.selected_repository.is_multiple_of(columns)
                    && self.selected_repository + 1 < count
                {
                    self.selected_repository += 1;
                }
            }
            "left" => {
                if !self.selected_repository.is_multiple_of(columns) {
                    self.selected_repository -= 1;
                }
            }
            "down" => {
                if self.selected_repository + columns < count {
                    self.selected_repository += columns;
                }
            }
            "up" => {
                if self.selected_repository >= columns {
                    self.selected_repository -= columns;
                }
            }
            "home" => self.selected_repository = 0,
            "end" => self.selected_repository = count - 1,
            "enter" | "space" => {
                let pinned = self.repositories.clone();
                let SectionState::Ready(pinned) = pinned else {
                    return;
                };
                let repo =
                    repository_presentation(&pinned).repositories[self.selected_repository].clone();
                self.emit(
                    ProfileActionKind::Repository(RepositoryTarget::from_repo(&repo)),
                    window,
                    cx,
                );
            }
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn render_contributions(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let range = format!("{} → {}", self.range.from(), self.range.to());
        let SectionState::Ready(calendar) = self.contributions.clone() else {
            let body = match &self.contributions {
                SectionState::Loading => loading("Loading contributions…", cx),
                SectionState::Error(error) => {
                    let retry = self.on_action.is_some().then(|| {
                        let request = self.request();
                        let weak = cx.weak_entity();
                        move |window: &mut Window, cx: &mut App| {
                            let _ = weak.update(cx, |view, cx| {
                                if view.accepts(&request) {
                                    view.emit(ProfileActionKind::RetryContributions, window, cx);
                                }
                            });
                        }
                    });
                    state_panel_with_retry("profile-contributions-error", error, retry, cx)
                }
                SectionState::Unavailable(message) => div()
                    .p_3()
                    .text_color(cx.theme().colors.fg_subtle)
                    .child(message.clone())
                    .into_any_element(),
                SectionState::Ready(_) => unreachable!(),
            };
            return div()
                .debug_selector(|| "profile-contributions-section".to_string())
                .flex()
                .flex_col()
                .gap_2()
                .child(section_heading("Contributions", Some(range), cx))
                .child(panel(body, cx))
                .into_any_element();
        };
        let contrib_badges = self.provenance_badges(
            "profile-contributions",
            self.contributions_provenance.as_ref(),
            ProfileActionKind::RetryContributions,
            cx,
        );
        let model = super::heatmap::heatmap_presentation(&self.range, &calendar);
        let flat_count = model
            .weeks
            .iter()
            .map(|week| week.days.len())
            .sum::<usize>();
        self.selected_day = self
            .selected_day
            .map(|day| day.min(flat_count.saturating_sub(1)));
        let mut notes = Vec::new();
        if model.missing_days > 0 {
            notes.push(format!(
                "{} days have no returned data (not zero).",
                model.missing_days
            ));
        }
        if model.invalid_days > 0 {
            notes.push(format!(
                "{} invalid day records were not plotted.",
                model.invalid_days
            ));
        }
        if model.ignored_out_of_range_days > 0 {
            notes.push(format!(
                "{} out-of-range records were ignored.",
                model.ignored_out_of_range_days
            ));
        }
        if model.has_field_errors {
            notes.push("Partial data: field errors accompanied the usable calendar.".into());
        }
        let days = model
            .weeks
            .iter()
            .flat_map(|week| &week.days)
            .collect::<Vec<_>>();
        let leading = super::heatmap::leading_days(&self.range);
        let week_count = (leading + days.len()).div_ceil(7);
        let markers = super::heatmap::month_markers(&self.range);
        let weeks = (0..week_count)
            .map(|week| {
                div()
                    .debug_selector(move || format!("profile-contribution-week-{week}"))
                    .flex()
                    .flex_none()
                    .w(px(CELL))
                    .flex_col()
                    .gap(px(CELL_GAP))
                    .children((0..7).map(|row| {
                        let slot = week * 7 + row;
                        match slot
                            .checked_sub(leading)
                            .and_then(|index| days.get(index).map(|day| (index, day)))
                        {
                            Some((index, day)) => self.contribution_cell(index, day, cx),
                            None => div().size(px(CELL)).flex_none().into_any_element(),
                        }
                    }))
                    .into_any_element()
            })
            .collect::<Vec<_>>();
        let month_labels = div()
            .relative()
            .w(px(week_count as f32 * (CELL + CELL_GAP)))
            .h(px(18.0))
            .children(markers.into_iter().map(|(column, name)| {
                div()
                    .absolute()
                    .left(px(column as f32 * (CELL + CELL_GAP)))
                    .top_0()
                    .text_size(cx.theme().text_size(TextSize::Xs))
                    .text_color(cx.theme().colors.fg_muted)
                    .child(name)
            }));
        let now = self.now_ms();
        let opacity = self.heatmap_bars.opacity(now);
        if self.heatmap_bars.is_animating() {
            window.request_animation_frame();
        }
        if self.heatmap_bars.dragging().is_some() && !cx.has_active_drag() {
            let target = self.heatmap_motion.clone();
            self.heatmap_bars.settle(&target, now, cx.reduce_motion());
        }
        let target = self.heatmap_motion.clone();
        let this = cx.entity().downgrade();
        let bar = Bar {
            target: &self.heatmap_motion,
            id: BarId {
                owner: cx.entity_id(),
                name: "profile-heatmap-scrollbar",
                axis: Axis::Horizontal,
            },
            placement: Placement::overlay(1.5, 8.0),
            style: Style::DEFAULT,
            opacity,
            on_drag: std::rc::Rc::new(move |axis, active, _, cx| {
                let _ = this.update(cx, |view, cx| {
                    view.heatmap_bars.drag(
                        &target,
                        axis,
                        active,
                        view.now_ms(),
                        cx.reduce_motion(),
                    );
                    cx.notify();
                });
            }),
        }
        .render(cx);
        let grid = div()
            .debug_selector(|| "profile-heatmap-grid".to_string())
            .id("profile-heatmap-grid")
            .track_focus(&self.heatmap_focus)
            .border_1()
            .border_color(gpui::transparent_black())
            .focus(|style| style.border_1().border_color(cx.theme().colors.focus))
            .relative()
            .flex_none()
            .w_full()
            .min_w_0()
            .h(px(18.0 + 7.0 * CELL + 6.0 * CELL_GAP + 10.0))
            .overflow_hidden()
            .on_hover(cx.listener(|view, hovered, _, cx| {
                if view
                    .heatmap_bars
                    .hover(*hovered, view.now_ms(), cx.reduce_motion())
                {
                    cx.notify();
                }
            }))
            .on_key_down(cx.listener(|view, event, _, cx| view.heatmap_key(event, cx)))
            .child(
                div()
                    .id("profile-heatmap-scroll")
                    .debug_selector(|| "profile-heatmap-scroll".into())
                    .w_full()
                    .h_full()
                    .overflow_x_scroll()
                    .track_scroll(&self.heatmap_scroll)
                    .child(
                        div()
                            .w(px(week_count as f32 * (CELL + CELL_GAP) - CELL_GAP))
                            .flex_none()
                            .flex()
                            .flex_col()
                            .child(month_labels)
                            .child(div().flex().flex_none().gap(px(CELL_GAP)).children(weeks)),
                    ),
            )
            .child(scroll::wheel_overlay(
                "profile-heatmap",
                Axis::Horizontal,
                self.heatmap_motion.clone(),
            ))
            .child(bar)
            .into_any_element();
        let heading = format!("{} contributions", model.total_contributions);
        let weekday = div()
            .flex_none()
            .w(px(30.0))
            .pt(px(18.0))
            .flex()
            .flex_col()
            .gap(px(CELL_GAP))
            .children(
                ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"]
                    .into_iter()
                    .map(|label| {
                        div()
                            .h(px(CELL))
                            .text_size(cx.theme().text_size(TextSize::Xs))
                            .text_color(cx.theme().colors.fg_muted)
                            .child(label)
                    }),
            );
        let detail = self
            .selected_day_detail()
            .filter(|_| self.heatmap_focus.is_focused(window));
        let legend = div()
            .flex()
            .items_center()
            .gap_1()
            .text_size(cx.theme().text_size(TextSize::Xs))
            .text_color(cx.theme().colors.fg_muted)
            .child("Less")
            .children((0..=4).map(|level| {
                div()
                    .size(px(CELL))
                    .rounded(px(2.0))
                    .bg(cell_color(Some(CellLevel::Known(level)), cx))
            }))
            .child("More");
        div()
            .debug_selector(|| "profile-contributions-section".into())
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .flex_wrap()
                    .gap_3()
                    .child(
                        div()
                            .text_size(cx.theme().text_size(TextSize::Lg))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(heading),
                    )
                    .child(
                        div()
                            .text_size(cx.theme().text_size(TextSize::Xs))
                            .text_color(cx.theme().colors.fg_muted)
                            .child(range),
                    )
                    .children(contrib_badges),
            )
            .children((!notes.is_empty()).then(|| {
                div()
                    .debug_selector(|| "profile-heatmap-partial".into())
                    .text_size(cx.theme().text_size(TextSize::Xs))
                    .text_color(cx.theme().colors.fg_muted)
                    .child(notes.join(" "))
            }))
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .p_3()
                    .rounded(cx.theme().radius(Radius::Md))
                    .border_1()
                    .border_color(cx.theme().colors.border)
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .flex()
                            .gap_2()
                            .child(weekday)
                            .child(div().flex_1().min_w_0().child(grid)),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .mt_1()
                            .h(px(18.0))
                            .child(
                                div()
                                    .debug_selector(|| "profile-day-detail".into())
                                    .text_size(cx.theme().text_size(TextSize::Xs))
                                    .text_color(cx.theme().colors.fg_muted)
                                    .child(detail.unwrap_or_default()),
                            )
                            .child(legend),
                    ),
            )
            .into_any_element()
    }

    fn contribution_cell(
        &self,
        index: usize,
        day: &DayPresentation,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let selected = self.selected_day == Some(index) && self.heatmap_keyboard_focus;
        let color = cell_color(day.level(), cx);
        let detail = day.detail();
        div()
            .debug_selector(move || format!("profile-contribution-day-{index}"))
            .id(("profile-contribution-day", index))
            .role(Role::Button)
            .aria_label(detail.clone())
            // Selecting a day is a real action, so the pointer says so on the same cell that
            // receives the click.
            .cursor_pointer()
            .size(px(CELL))
            .flex_none()
            .rounded(px(2.0))
            .bg(color)
            .border_1()
            .border_color(if selected {
                cx.theme().colors.fg
            } else {
                cx.theme().colors.border.opacity(0.35)
            })
            .tooltip(ui_tooltip(detail.clone()))
            .on_mouse_move(cx.listener(move |view, _, _, cx| {
                if view.selected_day != Some(index) {
                    view.selected_day = Some(index);
                    cx.notify();
                }
            }))
            .on_click(cx.listener(move |view, _, window, cx| {
                view.selected_day = Some(index);
                view.heatmap_focus.focus(window, cx);
                cx.notify();
            }))
            .into_any_element()
    }

    fn heatmap_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let Some(model) = self.heatmap_model() else {
            return;
        };
        let count = model
            .weeks
            .iter()
            .map(|week| week.days.len())
            .sum::<usize>();
        if count == 0 {
            return;
        }
        let current = self.selected_day.unwrap_or(0);
        self.selected_day = Some(match event.keystroke.key.as_str() {
            "right" => (current + 7).min(count - 1),
            "left" => current.saturating_sub(7),
            "down" => (current + 1).min(count - 1),
            "up" => current.saturating_sub(1),
            "home" => 0,
            "end" => count - 1,
            _ => return,
        });
        self.reveal_selected_week();
        cx.stop_propagation();
        cx.notify();
    }

    fn reveal_selected_week(&self) {
        let Some(selected) = self.selected_day else {
            return;
        };
        let week = (selected + super::heatmap::leading_days(&self.range)) / 7;
        let left = px(week as f32 * (CELL + CELL_GAP));
        let right = left + px(CELL);
        let viewport = self.heatmap_scroll.bounds();
        let visible_left = px(0.0);
        let visible_right = viewport.size.width;
        let current = self.heatmap_scroll.offset().x;
        let offset = if left + current < visible_left {
            visible_left - left
        } else if right + current > visible_right {
            visible_right - right
        } else {
            current
        };
        self.heatmap_motion
            .set_axis_offset(Axis::Horizontal, offset);
    }
}

fn cell_color(level: Option<CellLevel>, cx: &App) -> Hsla {
    let colors = &cx.theme().colors;
    match level {
        Some(CellLevel::Known(0)) => colors.border,
        Some(CellLevel::Known(level @ 1..=4)) => {
            colors.success.opacity(0.2 + f32::from(level) * 0.18)
        }
        Some(CellLevel::Known(_)) | Some(CellLevel::Unknown) => colors.warning.opacity(0.65),
        None => colors.sunken,
    }
}

fn stat(icon: IconName, label: String, cx: &App) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap_1p5()
        .child(
            Icon::new(icon)
                .size(IconSize::Xs)
                .color(cx.theme().colors.fg_muted),
        )
        .child(label)
        .into_any_element()
}
fn compact_count(count: u64) -> String {
    if count >= 1000 {
        format!("{:.1}k", count as f64 / 1000.0)
    } else {
        count.to_string()
    }
}
