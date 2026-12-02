use super::{Failure, FailureKind, RepositoryPage, Request};
use crate::content::PreparedBody;
use crate::domain::repository::RepositoryLocator;
use crate::domain::repository_extras::{
    ExtrasCompleteness, ExtrasIncompleteReason, Release, ReleaseAsset,
};
use crate::ui::{
    badge::Badge,
    compact_status,
    reader::{DocumentKind, LinkTarget, MarkdownLayout, ReaderAction, ReaderView, ResourceContext},
    repository::{PageAction, RepositoryTab},
    scroll,
    tooltip::ui_tooltip,
    work_item_chips::{DETAIL_COLUMN_MAX_WIDTH, render_text_link},
};
use ely_core::{
    data_display::Tone,
    theme::{ActiveTheme, Radius, TextSize},
    typography::Ellipsis,
};
use gpui::{
    AnyElement, AppContext, Axis, Context, FocusHandle, FontWeight, InteractiveElement,
    IntoElement, KeyDownEvent, Modifiers, MouseButton, ParentElement, ScrollHandle, SharedString,
    StatefulInteractiveElement, Styled, Window, div, px,
};
use std::{
    rc::Rc,
    sync::Arc,
    time::{Instant, SystemTime},
};

pub(super) struct Viewport {
    pub(super) handle: ScrollHandle,
    motion: scroll::Motion<ScrollHandle>,
    bars: scroll::Bars,
}

impl Default for Viewport {
    fn default() -> Self {
        let handle = ScrollHandle::new();
        Self {
            motion: scroll::Motion::new(handle.clone()),
            handle,
            bars: scroll::Bars::new(),
        }
    }
}

impl Viewport {
    pub(super) fn cancel(&mut self) {
        scroll::cancel_region(&mut self.bars, &self.motion);
    }

    fn render(
        &mut self,
        content: AnyElement,
        detail: bool,
        now: u64,
        window: &mut Window,
        cx: &mut Context<RepositoryPage>,
    ) -> AnyElement {
        let id = if detail {
            "release-detail-viewport"
        } else {
            "release-list-viewport"
        };
        let reduced = cx.reduce_motion();
        self.motion.tick(Instant::now(), reduced);
        if self.bars.dragging().is_some() && !cx.has_active_drag() {
            self.bars.settle(&self.motion, now, reduced);
        }
        let opacity = self.bars.opacity(now);
        if self.bars.is_animating() || self.motion.is_animating() {
            window.request_animation_frame();
        }
        let owner = cx.weak_entity();
        let bar = scroll::Bar {
            target: &self.motion,
            id: scroll::BarId {
                owner: cx.entity_id(),
                name: id,
                axis: Axis::Vertical,
            },
            placement: scroll::Placement::overlay(1.5, scroll::LIST_BAR_LANE),
            style: scroll::Style::DEFAULT,
            opacity,
            on_drag: Rc::new(move |axis, dragging, _, cx| {
                let _ = owner.update(cx, |page, cx| {
                    let now = page.now_ms();
                    let view = page.release_viewport(detail);
                    view.bars
                        .drag(&view.motion, axis, dragging, now, cx.reduce_motion());
                    cx.notify();
                });
            }),
        }
        .render(cx);
        div()
            .id(id)
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_hidden()
            .on_hover(cx.listener(move |page, hovered, _, cx| {
                let now = page.now_ms();
                if page
                    .release_viewport(detail)
                    .bars
                    .hover(*hovered, now, cx.reduce_motion())
                {
                    cx.notify();
                }
            }))
            .child(
                div()
                    .id("releases-scroll")
                    .debug_selector(move || id.into())
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.handle)
                    .child(content),
            )
            .child(scroll::wheel_overlay(
                id,
                Axis::Vertical,
                self.motion.clone(),
            ))
            .child(bar)
            .into_any_element()
    }
}

impl RepositoryPage {
    fn release_viewport(&mut self, detail: bool) -> &mut Viewport {
        if detail {
            &mut self.releases.detail_viewport
        } else {
            &mut self.releases.list_viewport
        }
    }

    pub(in crate::ui::repository) fn render_releases(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let selection = self
            .releases
            .selection
            .as_ref()
            .map(|selection| selection.id);
        let (back, content) = match selection {
            Some(id) => (
                Some(self.release_back(id, window, cx)),
                self.render_release_detail(id, window, cx),
            ),
            None => (None, self.render_release_list(cx)),
        };
        let now = self.now_ms();
        let detail = selection.is_some();
        let viewport = self
            .release_viewport(detail)
            .render(content, detail, now, window, cx);
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .w_full()
            .children(back)
            .child(viewport)
            .into_any_element()
    }

    fn render_release_list(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let mut content = column().debug_selector(|| "repository-releases".into());
        if let Some(error) = &self.releases.list_error {
            content = content.child(self.release_failure(error, Request::List(1), cx));
        }
        if self.releases.busy() && self.releases.list.is_none() {
            content = content.child(loading(cx));
        }
        let Some(list) = &self.releases.list else {
            if self.releases.list_error.is_none() && !self.releases.busy() {
                content = if let Some(error) = self.error() {
                    content.child(status_text(
                        "releases-repository-unavailable",
                        error.title.clone(),
                        cx,
                    ))
                } else {
                    content.child(loading(cx))
                };
            }
            return content.into_any_element();
        };
        if let Some(age) = &list.cached {
            content = content.child(compact_status::cached(
                "releases-cached",
                Some(age.clone()),
                cx,
            ));
        }
        match &list.value.completeness {
            ExtrasCompleteness::Partial { reasons } => {
                let message = if reasons
                    .iter()
                    .any(|reason| matches!(reason, ExtrasIncompleteReason::SsoPartial { .. }))
                {
                    "Partial release list. Organization single sign-on limits what this account can see."
                } else if reasons.iter().any(|reason| {
                    matches!(
                        reason,
                        ExtrasIncompleteReason::PageLimit { .. }
                            | ExtrasIncompleteReason::EntryLimit { .. }
                            | ExtrasIncompleteReason::ResponseLimit { .. }
                    )
                }) {
                    "Partial release list. The read limit was reached. More versions may be available on GitHub."
                } else {
                    "Partial release list. Some release pages could not be read."
                };
                content = content.child(status_text("releases-partial", message, cx));
            }
            ExtrasCompleteness::Complete
                if list.value.releases.is_empty()
                    && list.value.next.is_none()
                    && self.releases.list_error.is_none() =>
            {
                content = content.child(status_text(
                    "releases-empty",
                    if list.cached.is_some() {
                        "No releases in this snapshot"
                    } else {
                        "No visible releases"
                    },
                    cx,
                ));
            }
            ExtrasCompleteness::Complete => {}
        }
        let latest = list
            .cached
            .is_none()
            .then(|| self.verified_latest(cx))
            .flatten();
        let colors = cx.theme().colors.clone();
        let radius = cx.theme().radius(Radius::Sm);
        for release in &list.value.releases {
            let id = release.id;
            let focus = self
                .releases
                .row_focus
                .entry(id)
                .or_insert_with(|| cx.focus_handle())
                .clone();
            let selector: SharedString = format!("release-row-{id}").into();
            let title = title(release).to_string();
            let tag = release.tag_name.clone();
            let show_latest = latest == Some(id);
            let key_focus = focus.clone();
            let pointer_focus = focus.clone();
            content = content.child(
                div()
                    .id(selector.clone())
                    .debug_selector(move || selector.to_string())
                    .role(gpui::Role::Button)
                    .aria_label(format!("Open release {tag}"))
                    .tab_index(0)
                    .track_focus(&focus)
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .px_3()
                    .py_2()
                    .rounded(radius)
                    .border_1()
                    .border_color(colors.border)
                    .hover(move |style| style.bg(colors.hover))
                    .focus_visible(move |style| style.border_color(colors.focus))
                    .cursor_pointer()
                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                        window.focus(&pointer_focus, cx)
                    })
                    .on_click(cx.listener(move |page, _, _, cx| {
                        page.open_release(id, false, Some(focus.clone()), cx)
                    }))
                    .on_key_down(cx.listener(move |page, event: &KeyDownEvent, _, cx| {
                        if activation_key(event) {
                            cx.stop_propagation();
                            page.open_release(id, false, Some(key_focus.clone()), cx);
                        }
                    }))
                    .child(
                        div()
                            .min_w_0()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(Ellipsis::new(title)),
                    )
                    .child(metadata(release, show_latest, cx)),
            );
        }
        if let Some(page) = list.value.next {
            let mut footer = div()
                .min_h(px(28.0))
                .flex()
                .items_center()
                .flex_wrap()
                .gap_2();
            if self.releases.busy() || self.releases.awaiting_repository {
                footer = footer.child(loading(cx));
            } else if let Some(error) = &self.releases.continuation_error {
                let message = if error.kind == FailureKind::Offline {
                    "The next page is unavailable offline."
                } else {
                    &error.message
                };
                footer = footer.child(status_text(
                    "releases-continuation-error",
                    message.to_string(),
                    cx,
                ));
                if error.kind == FailureKind::Retryable {
                    footer = footer.child(retry(Request::List(page), cx));
                }
            } else if self.releases.list_error.is_none() {
                footer = footer.child(read_command(
                    Request::List(page),
                    "releases-load-more",
                    "Load more releases",
                    cx,
                ));
            }
            content = content.child(footer);
        }
        content.into_any_element()
    }

    fn release_back(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let focus = self
            .releases
            .back_focus
            .get_or_insert_with(|| cx.focus_handle())
            .clone();
        if std::mem::take(&mut self.releases.focus_detail) {
            let focus = focus.clone();
            let owner = cx.weak_entity();
            window.defer(cx, move |window, cx| {
                if let Some(owner) = owner.upgrade() {
                    let page = owner.read(cx);
                    if page.tab == RepositoryTab::Releases
                        && page
                            .releases
                            .selection
                            .as_ref()
                            .is_some_and(|selection| selection.id == id)
                    {
                        window.focus(&focus, cx);
                    }
                }
            });
        }
        column()
            .flex_none()
            .py_2()
            .child(back_button(focus, cx))
            .into_any_element()
    }

    fn render_release_detail(
        &mut self,
        id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut content = column().debug_selector(|| "repository-release-detail".into());
        let Some((release, cached)) = self.releases.selected_release() else {
            let status = if let Some(error) = &self.releases.detail_error {
                self.release_failure(error, Request::Detail(id), cx)
            } else if let Some(error) = &self.releases.list_error {
                self.release_failure(error, Request::List(1), cx)
            } else if self.releases.busy() {
                loading(cx)
            } else {
                status_text(
                    "release-detail-unavailable",
                    "This version is no longer in the release list.",
                    cx,
                )
            };
            return content.child(status).into_any_element();
        };
        let verified = cached.is_none() && self.verified_latest(cx) == Some(release.id);
        let unit = release.clone();
        if let Some(age) = cached {
            content = content.child(compact_status::cached(
                "release-detail-cached",
                Some(age.to_string()),
                cx,
            ));
        }
        if let Some(error) = &self.releases.detail_error {
            content = content.child(self.release_failure(error, Request::Detail(id), cx));
        } else if let Some(error) = &self.releases.list_error {
            content = content.child(self.release_failure(error, Request::List(1), cx));
        }
        let text_xl = cx.theme().text_size(TextSize::Xl);
        content = content
            .child(
                div()
                    .debug_selector(|| "release-detail-title".into())
                    .text_size(text_xl)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title(&unit).to_string()),
            )
            .child(metadata(&unit, verified, cx));
        if let Some(reader) = self.release_reader(&unit, window, cx) {
            content = content.child(
                div()
                    .debug_selector(|| "release-notes".into())
                    .min_w_0()
                    .w_full()
                    .child(reader),
            );
        } else {
            content = content.child(status_text("release-no-notes", "No release notes", cx));
        }
        let rows = unit
            .assets()
            .map(|asset| self.asset_row(asset, unit.id, cx))
            .collect::<Vec<_>>();
        if !rows.is_empty() {
            content = content.child(
                div()
                    .debug_selector(|| "release-assets".into())
                    .flex()
                    .flex_col()
                    .gap_2()
                    .min_w_0()
                    .pt_3()
                    .child(div().font_weight(FontWeight::SEMIBOLD).child("Assets"))
                    .children(rows),
            );
        }
        content.into_any_element()
    }

    fn release_failure(
        &self,
        error: &Failure,
        request: Request,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let selector = match error.kind {
            FailureKind::Denied => "releases-access-denied",
            FailureKind::Offline => "releases-offline-miss",
            FailureKind::Retryable | FailureKind::Unavailable => "releases-error",
        };
        div()
            .flex()
            .items_center()
            .flex_wrap()
            .gap_2()
            .child(status_text(selector, error.message.clone(), cx))
            .children(
                (error.retryable() && !self.releases.busy() && self.can_refresh())
                    .then(|| retry(request, cx)),
            )
            .into_any_element()
    }

    fn verified_latest(&self, cx: &Context<Self>) -> Option<u64> {
        // Use the independently verified GitHub selection. Retained or failed
        // observations never add a current badge to the reading surface.
        self.overview()?.read(cx).verified_latest_summary_id()
    }

    fn asset_row(
        &self,
        asset: ReleaseAsset<'_>,
        release_id: u64,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let asset_id = asset.id;
        let colors = cx.theme().colors.clone();
        let selector = format!("release-asset-{asset_id}");
        let owner = cx.weak_entity();
        let name = asset.name.to_string();
        let enabled = self
            .details
            .as_ref()
            .is_some_and(|details| asset_url(&asset, details.identity.locator()).is_some());
        let asset_name = if enabled {
            render_text_link(
                selector.clone(),
                selector,
                name.clone(),
                format!("Open asset {name} in browser"),
                colors.link,
                colors.link,
                FontWeight::NORMAL,
                Rc::new(move |window, cx| {
                    let _ = owner.update(cx, |page, cx| {
                        page.open_release_asset(release_id, asset_id, window, cx)
                    });
                }),
                cx,
            )
        } else {
            div()
                .debug_selector(move || selector.clone())
                .child(name)
                .into_any_element()
        };
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_2()
            .border_t_1()
            .border_color(colors.border)
            .py_2()
            .min_w_0()
            .child(div().min_w_0().child(asset_name))
            .child(
                div()
                    .flex_none()
                    .text_color(colors.fg_muted)
                    .child(format!("{} B", asset.size)),
            )
            .children((!enabled).then(|| {
                div()
                    .flex_none()
                    .text_color(colors.fg_subtle)
                    .child("Unavailable")
            }))
            .into_any_element()
    }

    fn open_release_asset(
        &mut self,
        release_id: u64,
        asset_id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.tab != RepositoryTab::Releases || !self.can_refresh() || !self.cache_allowed() {
            return;
        }
        let Some((release, _)) = self
            .releases
            .selected_release()
            .filter(|(release, _)| release.id == release_id)
        else {
            return;
        };
        let Some(locator) = self
            .details
            .as_ref()
            .map(|details| details.identity.locator())
        else {
            return;
        };
        let url = release
            .assets()
            .find(|asset| asset.id == asset_id)
            .and_then(|asset| asset_url(&asset, locator));
        if let Some(url) = url {
            self.emit(PageAction::OpenExternal(url), window, cx);
        }
    }

    fn release_reader(
        &mut self,
        release: &Arc<Release>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Entity<ReaderView>> {
        if let Some((shown, reader)) = &mut self.releases.reader
            && same_notes(shown, release)
        {
            // Reuse the document when a refresh only changes metadata or assets.
            return Some(reader.clone());
        }
        self.releases.reader = None;
        let notes = release
            .body
            .as_ref()
            .filter(|notes| !notes.trim().is_empty())?;
        let locator = self.details.as_ref()?.identity.locator();
        let context = ResourceContext::new(locator.owner(), locator.name(), notes_ref(release), "");
        let body = PreparedBody::Utf8 {
            text: notes.clone(),
            has_bom: notes.starts_with('\u{feff}'),
        };
        let page = cx.weak_entity();
        let reader = cx.new(|cx| {
            let mut reader = ReaderView::new(body, DocumentKind::Markdown, context, window, cx);
            reader.set_markdown_layout(MarkdownLayout::FlushFlow, cx);
            let reader_entity = cx.weak_entity();
            let reader_id = cx.entity_id();
            let layout_page = page.clone();
            reader.on_layout_changed(Rc::new(move |_, cx| {
                let _ = reader_entity.update(cx, |_, cx| cx.notify());
                let _ = layout_page.update(cx, |_, cx| cx.notify());
            }));
            reader.on_action(Rc::new(move |ReaderAction::Link(target), window, cx| {
                let owner = page.clone();
                window.defer(cx, move |window, cx| {
                    let _ = owner.update(cx, |page, cx| {
                        let current =
                            page.releases
                                .reader
                                .as_ref()
                                .is_some_and(|(shown, reader)| {
                                    reader.entity_id() == reader_id
                                        && page.releases.selected_release().is_some_and(
                                            |(selected, _)| same_notes(shown, selected),
                                        )
                                });
                        if page.tab == RepositoryTab::Releases
                            && page.can_refresh()
                            && page.cache_allowed()
                            && current
                            && let Some(context) = &page.context
                            && let Some(action) = notes_link_action(target, context)
                        {
                            page.emit(action, window, cx);
                        }
                    });
                });
            }));
            reader
        });
        self.releases.reader = Some((release.clone(), reader.clone()));
        Some(reader)
    }
}

fn column() -> gpui::Div {
    div()
        .w_full()
        .min_w_0()
        .max_w(px(DETAIL_COLUMN_MAX_WIDTH))
        .mx_auto()
        .px_5()
        .py_4()
        .flex()
        .flex_col()
        .gap_3()
}

fn activation_key(event: &KeyDownEvent) -> bool {
    !event.is_held
        && event.keystroke.modifiers == Modifiers::none()
        && matches!(event.keystroke.key.as_str(), "enter" | "space")
}

fn back_button(focus: FocusHandle, cx: &mut Context<RepositoryPage>) -> AnyElement {
    let colors = cx.theme().colors.clone();
    div()
        .id("release-back")
        .debug_selector(|| "release-back".into())
        .role(gpui::Role::Button)
        .tab_index(0)
        .track_focus(&focus)
        .self_start()
        .cursor_pointer()
        .text_color(colors.link)
        .rounded(cx.theme().radius(Radius::Sm))
        .border_1()
        .border_color(gpui::transparent_black())
        .focus_visible(move |style| style.border_color(colors.focus))
        .hover(|style| style.underline())
        .child("← Back to Releases")
        .on_click(cx.listener(|page, _, window, cx| page.back_to_releases(window, cx)))
        .on_key_down(cx.listener(|page, event: &KeyDownEvent, window, cx| {
            if activation_key(event) {
                cx.stop_propagation();
                page.back_to_releases(window, cx);
            }
        }))
        .into_any_element()
}

fn status_text(
    selector: &'static str,
    text: impl Into<SharedString>,
    cx: &Context<RepositoryPage>,
) -> AnyElement {
    div()
        .debug_selector(move || selector.into())
        .text_color(cx.theme().colors.fg_muted)
        .child(text.into())
        .into_any_element()
}

fn loading(cx: &Context<RepositoryPage>) -> AnyElement {
    compact_status::loading("releases-loading", "Loading releases…", cx)
}

fn retry(request: Request, cx: &Context<RepositoryPage>) -> AnyElement {
    read_command(request, "releases-retry", "Retry", cx)
}

fn read_command(
    request: Request,
    selector: &'static str,
    label: &'static str,
    cx: &Context<RepositoryPage>,
) -> AnyElement {
    let owner = cx.weak_entity();
    let link = cx.theme().colors.link;
    render_text_link(
        selector,
        selector,
        label,
        if label == "Retry" {
            "Retry reading releases"
        } else {
            label
        },
        link,
        link,
        FontWeight::NORMAL,
        Rc::new(move |_, cx| {
            let _ = owner.update(cx, |page, cx| {
                if !page.releases.busy() && page.tab == RepositoryTab::Releases {
                    page.request_releases(request, false, true, cx);
                }
            });
        }),
        cx,
    )
}

fn title(release: &Release) -> &str {
    release
        .name
        .as_deref()
        .filter(|name| !name.trim().is_empty())
        .unwrap_or(&release.tag_name)
}

fn metadata(release: &Release, latest: bool, cx: &Context<RepositoryPage>) -> AnyElement {
    let theme = cx.theme();
    let date = release.published_at.as_ref().map(|date| {
        div()
            .id("release-published-date")
            .tooltip(ui_tooltip(date.clone()))
            .child(crate::ui::relative_time::relative(
                Some(date),
                SystemTime::now(),
            ))
    });
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_2()
        .min_w_0()
        .text_size(theme.text_size(TextSize::Xs))
        .text_color(theme.colors.fg_muted)
        .children((title(release) != release.tag_name).then(|| {
            div()
                .id("release-tag")
                .min_w_0()
                .max_w_full()
                .tooltip(ui_tooltip(release.tag_name.clone()))
                .child(Ellipsis::new(release.tag_name.clone()))
        }))
        .children(date)
        .children(
            (release.draft && release.published_at.is_none()).then(|| div().child("Unpublished")),
        )
        .children(
            release
                .draft
                .then(|| mark("release-draft", "Draft", Tone::Neutral)),
        )
        .children(
            release
                .prerelease
                .then(|| mark("release-prerelease", "Prerelease", Tone::Warning)),
        )
        .children(
            (latest && !release.draft && !release.prerelease)
                .then(|| mark("release-latest", "Latest", Tone::Success)),
        )
        .into_any_element()
}

fn mark(selector: &'static str, label: &'static str, tone: Tone) -> AnyElement {
    div()
        .debug_selector(move || selector.into())
        .child(Badge::new(label).tone(tone))
        .into_any_element()
}

fn notes_ref(release: &Release) -> &str {
    if release.draft {
        release.raw["target_commitish"].as_str().unwrap_or_default()
    } else {
        &release.tag_name
    }
}

fn same_notes(a: &Arc<Release>, b: &Arc<Release>) -> bool {
    Arc::ptr_eq(a, b) || (a.id == b.id && notes_ref(a) == notes_ref(b) && a.body == b.body)
}

fn notes_link_action(
    target: LinkTarget,
    context: &crate::data::RepositoryReadContext,
) -> Option<PageAction> {
    match target {
        LinkTarget::User { login } => Some(PageAction::OpenWorkItemAuthor {
            context: context.clone(),
            login,
        }),
        LinkTarget::WorkReference(locator) => Some(PageAction::OpenWorkReference {
            context: context.clone(),
            locator,
        }),
        LinkTarget::External { url } => Some(PageAction::OpenExternal(web_url(&url)?.to_string())),
        LinkTarget::Repository(link) if !link.commit.is_empty() => {
            let mut url = reqwest::Url::parse("https://github.com").expect("GitHub URL");
            {
                let mut segments = url.path_segments_mut().expect("GitHub URL supports paths");
                segments.extend([link.owner.as_str(), &link.name, "blob", &link.commit]);
                segments.extend(link.path.split('/'));
            }
            url.set_fragment(link.anchor.as_deref());
            Some(PageAction::OpenExternal(url.to_string()))
        }
        _ => None,
    }
}

fn web_url(raw: &str) -> Option<reqwest::Url> {
    let url = reqwest::Url::parse(raw).ok()?;
    (matches!(url.scheme(), "https" | "http")
        && url.host_str().is_some()
        && url.username().is_empty()
        && url.password().is_none())
    .then_some(url)
}

fn asset_url(asset: &ReleaseAsset<'_>, locator: &RepositoryLocator) -> Option<String> {
    if asset.state != "uploaded" {
        return None;
    }
    let url = web_url(asset.browser_download_url?)?;
    if url.scheme() != "https"
        || url.host_str() != Some("github.com")
        || url.port().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return None;
    }
    let mut path = url.path_segments()?;
    if !path.next()?.eq_ignore_ascii_case(locator.owner())
        || !path.next()?.eq_ignore_ascii_case(locator.name())
        || path.next()? != "releases"
        || path.next()? != "download"
        || path.next()?.is_empty()
        || path.next()?.is_empty()
    {
        return None;
    }
    Some(url.to_string())
}
