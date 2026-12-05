mod assets;

use super::{
    DefaultRelease, Failure, FailureKind, RepositoryPage, RepositorySummaryFailure, Request,
};
use crate::content::PreparedBody;
use crate::domain::repository_extras::{ExtrasCompleteness, ExtrasIncompleteReason, Release};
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
    primitives::{Icon, IconName},
    theme::{ActiveTheme, IconSize, Radius, TextSize},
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

    pub(in super::super) fn render_releases(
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
            None => (None, self.render_release_list(window, cx)),
        };
        let continuation = self
            .automatic_release_page()
            .map(|page| continuation_probe(page, self.releases.list_viewport.handle.clone(), cx));
        let now = self.now_ms();
        let detail = selection.is_some();
        let viewport = self
            .release_viewport(detail)
            .render(content, detail, now, window, cx);
        div()
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .w_full()
            .children(back)
            .child(viewport)
            .children(continuation)
            .into_any_element()
    }

    fn automatic_release_page(&self) -> Option<u32> {
        let state = &self.releases;
        if self.tab != RepositoryTab::Releases
            || state.selection.is_some()
            || state.busy()
            || self.releases_parent_pending()
            || state.continuation_error.is_some()
        {
            return None;
        }
        state.list.as_ref()?.value.next
    }

    fn render_release_list(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let mut content = column().debug_selector(|| "repository-releases".into());
        let busy = self.releases.busy();
        let pending_first_page = matches!(self.releases.work, Some((Request::List(1), _)));
        // While the repository summary read is still in flight, the previous failure feedback
        // must not keep claiming `Cached`/Retry and no cache miss/empty state is settled yet.
        let parent_pending = self.releases_parent_pending();
        // `settled` only means "no Releases child and no parent read is in flight". It never
        // implies a failure: a cache-first preview or a successful refresh is settled too.
        let settled =
            !self.releases.list_failure_provisional && !pending_first_page && !parent_pending;
        // A settled, real error is shown as-is even when nothing was cached to fall back to.
        if settled && let Some(error) = &self.releases.list_error {
            content = content.child(self.release_failure(error, Request::List(1), cx));
        }
        if pending_first_page || parent_pending {
            content = content.child(loading(cx));
        }
        // The repository error is the page's own state; Releases data cannot re-confirm it. Show
        // exactly one parent Retry while it is live, whether or not a list is already on screen.
        let repository_failure = settled
            .then(|| self.repository_summary_error())
            .flatten()
            .filter(|_| self.releases.list_error.is_none());
        let Some(list) = &self.releases.list else {
            if settled && self.releases.list_error.is_none() && !busy {
                content = match repository_failure {
                    Some(failure) => content.child(repository_failure_row(&failure, cx)),
                    None => content.child(loading(cx)),
                };
            }
            return content.into_any_element();
        };
        if let Some(failure) = repository_failure {
            content = content.child(repository_failure_row(&failure, cx));
        }
        // A cached list only earns its badge after a confirmed failed refresh. While the
        // current request is pending (or once it succeeds) nothing is marked Cached.
        let cached = (settled && self.releases.list_failure_confirmed && !busy)
            .then(|| list.cached.clone())
            .flatten();
        if let Some(age) = cached.clone() {
            content = content.child(compact_status::cached("releases-cached", Some(age), cx));
        }
        let latest = self.live_latest(cx);
        match &list.value.completeness {
            ExtrasCompleteness::Partial { reasons } if settled && !busy => {
                // The overview already carries the partial/limit state. Keep at most the concrete
                // limitation here instead of repeating a "Partial result" label.
                let message = if reasons
                    .iter()
                    .any(|reason| matches!(reason, ExtrasIncompleteReason::SsoPartial { .. }))
                {
                    "Organization single sign-on hides some releases."
                } else if reasons.iter().any(|reason| {
                    matches!(
                        reason,
                        ExtrasIncompleteReason::PageLimit { .. }
                            | ExtrasIncompleteReason::EntryLimit { .. }
                            | ExtrasIncompleteReason::ResponseLimit { .. }
                    )
                }) {
                    "More versions may be available on GitHub."
                } else {
                    "Some release pages could not be read."
                };
                content = content.child(status_text("releases-partial", message, cx));
            }
            ExtrasCompleteness::Complete
                if settled
                    && list.value.releases.is_empty()
                    && list.value.next.is_none()
                    && latest.is_none()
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
            _ => {}
        }
        let featured = match &self.releases.default_release {
            DefaultRelease::Featured {
                id,
                failure,
                detail,
                ..
            } if latest == Some(*id) => {
                self.releases
                    .featured_release(*id)
                    .map(|(release, cached)| {
                        // A by-ID refresh can fail while the stable list still supplies the row. The
                        // by-ID observation then owns the truthful cache age.
                        let cached = match detail {
                            Some(Ok(observation)) if observation.value.id == *id => {
                                observation.cached.clone()
                            }
                            _ => cached.map(str::to_owned),
                        };
                        (release.clone(), cached, failure.clone())
                    })
            }
            _ => None,
        };
        let featured_id = featured.as_ref().map(|(release, _, _)| release.id);
        if let Some((release, featured_cached, failure)) = featured {
            let id = release.id;
            let expanded = self.releases.expanded(id);
            // `Cached` means "the latest refresh failed and this is the retained value". It is
            // never inferred from a pending read, and the successful reply replaces the value.
            let cache_mark = (!busy && cached.is_none() && failure.is_some())
                .then(|| compact_status::cached("release-featured-cached", featured_cached, cx));
            let header = self
                .release_header(&release, latest == Some(id), expanded, cx)
                .children(cache_mark);
            let mut card = release_card(cx)
                .id("release-featured")
                .debug_selector(|| "release-featured".into())
                .child(header);
            if matches!(self.releases.work, Some((Request::Featured(work), _)) if work == id) {
                card = card.child(div().min_w_0().px_3().pb_2().child(loading(cx)));
            }
            if let Some(error) = failure.filter(|_| !busy) {
                // The retained list already owns the one parent Retry; this card keeps its own
                // explanation readable without offering a second one.
                let row = if self.releases.list_error.is_some() && !error.parent {
                    self.release_failure_message(&error, cx)
                } else {
                    self.release_failure(&error, Request::Featured(id), cx)
                };
                card = card.child(div().min_w_0().px_3().pb_2().child(row));
            }
            if expanded {
                card = card.child(
                    div()
                        .min_w_0()
                        .px_3()
                        .pb_3()
                        .child(self.render_release_contents(&release, window, cx)),
                );
            }
            content = content.child(card);
        } else if let DefaultRelease::Featured {
            id,
            detail: Some(Err(error)),
            ..
        } = &self.releases.default_release
            && latest == Some(*id)
            && !busy
        {
            let id = *id;
            let error = error.clone();
            content = content.child(self.release_failure(&error, Request::Featured(id), cx));
        } else if let DefaultRelease::Featured {
            id, detail: None, ..
        } = &self.releases.default_release
            && latest == Some(*id)
            && matches!(self.releases.work, Some((Request::Featured(work), _)) if work == *id)
        {
            content = content.child(loading(cx));
        }
        let Some(list) = &self.releases.list else {
            return content.into_any_element();
        };
        // Clone the handles before rendering rows: rendering installs their focus handles.
        let rows = list
            .value
            .releases
            .iter()
            .filter(|release| featured_id != Some(release.id))
            .cloned()
            .collect::<Vec<_>>();
        for release in rows {
            let id = release.id;
            let expanded = self.releases.expanded(id);
            let header = self.release_header(&release, latest == Some(id), expanded, cx);
            let mut card = release_card(cx)
                .debug_selector(move || format!("release-card-{id}"))
                .child(header);
            if expanded {
                card = card.child(
                    div()
                        .min_w_0()
                        .px_3()
                        .pb_3()
                        .child(self.render_release_contents(&release, window, cx)),
                );
            }
            content = content.child(card);
        }
        if let Some(page) = self.releases.list.as_ref().and_then(|list| list.value.next) {
            let footer = if let Some(error) = &self.releases.continuation_error {
                let message = if error.kind == FailureKind::Offline {
                    "The next page is unavailable offline."
                } else {
                    &error.message
                };
                Some(
                    div()
                        .flex()
                        .items_center()
                        .flex_wrap()
                        .gap_2()
                        .child(status_text(
                            "releases-continuation-error",
                            message.to_string(),
                            cx,
                        ))
                        .children(
                            (error.kind == FailureKind::Retryable && !self.releases.busy())
                                .then(|| retry(Request::List(page), cx)),
                        )
                        .into_any_element(),
                )
            } else if matches!(self.releases.work, Some((Request::List(next), _)) if next == page) {
                Some(loading(cx))
            } else {
                None
            };
            content = content.child(div().min_h(px(28.0)).children(footer));
        }
        content.into_any_element()
    }

    /// The whole card header is one disclosure hit target. It owns the hover fill so the chevron,
    /// title block and metadata all respond together instead of an inset text-only rectangle.
    fn release_header(
        &mut self,
        release: &Release,
        latest: bool,
        expanded: bool,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let id = release.id;
        let focus = self
            .releases
            .row_focus
            .entry(id)
            .or_insert_with(|| cx.focus_handle())
            .clone();
        let pointer_focus = focus.clone();
        let title_focus = self
            .releases
            .title_focus
            .entry(id)
            .or_insert_with(|| cx.focus_handle())
            .clone();
        let return_focus = title_focus.clone();
        let selector: SharedString = format!("release-row-{id}").into();
        let colors = cx.theme().colors.clone();
        let radius = cx.theme().radius(Radius::Sm);
        let tag = release.tag_name.clone();
        div()
            .id(selector.clone())
            .debug_selector(move || selector.to_string())
            .role(gpui::Role::Button)
            .aria_label(if expanded {
                format!("Collapse release {tag}")
            } else {
                format!("Expand release {tag}")
            })
            .tab_index(0)
            .track_focus(&focus)
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .py_2()
            .rounded(radius)
            .border_1()
            .border_color(gpui::transparent_black())
            .hover(move |style| style.bg(colors.hover))
            .focus_visible(move |style| style.border_color(colors.focus))
            .cursor_pointer()
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                // The nested title link focuses itself and keeps that focus, so Back can return
                // there. Anywhere else on the header moves focus to the disclosure itself.
                if !window.default_prevented() {
                    window.focus(&pointer_focus, cx);
                }
            })
            .on_click(cx.listener(move |page, _, _, cx| page.toggle_release(id, cx)))
            .on_key_down(cx.listener(move |page, event: &KeyDownEvent, _, cx| {
                if activation_key(event) {
                    cx.stop_propagation();
                    page.toggle_release(id, cx);
                }
            }))
            .child(disclosure(id, expanded, cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .items_start()
                    .gap_1()
                    .child(release_title(release, title_focus, return_focus, cx))
                    .child(metadata(release, latest, cx)),
            )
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
            .debug_selector(|| "release-back-row".into())
            .flex_none()
            .justify_center()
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
            let status = if self.releases.busy() || self.releases_parent_pending() {
                // Nothing settled for this release yet: while the parent lifecycle is live the
                // only truthful content is the active read, never a cache miss or Retry.
                loading(cx)
            } else if let Some(error) = &self.releases.detail_error {
                self.release_failure(error, Request::Detail(id), cx)
            } else if let Some(error) = &self.releases.list_error {
                self.release_failure(error, Request::List(1), cx)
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
        // `busy()` is exactly `work.is_some()`, so bind the spinner to the matching foreground
        // request rather than to the absence of work; retained content stays readable meanwhile.
        let pending_detail =
            matches!(self.releases.work, Some((Request::Detail(work), _)) if work == id);
        let pending_list = matches!(self.releases.work, Some((Request::List(1), _)));
        let refreshing = pending_detail || pending_list || self.releases_parent_pending();
        if refreshing {
            content = content.child(loading(cx));
        }
        // Attribute feedback to the observation that supplied this release: a fresh by-ID detail
        // must not inherit an unrelated list request's Cached mark or Retry.
        let from_detail = self
            .releases
            .detail
            .as_ref()
            .is_some_and(|detail| detail.value.id == id);
        let failure = if from_detail {
            self.releases.detail_error.as_ref()
        } else {
            self.releases.list_error.as_ref()
        };
        let failure_confirmed = if from_detail {
            self.releases.detail_failure_confirmed
        } else {
            self.releases.list_failure_confirmed
        };
        // Only a confirmed failed refresh with retained data answers `Cached`. A cache-first
        // preview, a pending parent read or a fresh by-ID read keeps no mark.
        if !refreshing && failure_confirmed && cached.is_some() {
            content = content.child(compact_status::cached(
                "release-detail-cached",
                cached.map(str::to_owned),
                cx,
            ));
        }
        if !refreshing
            && failure_confirmed
            && let Some(error) = failure
        {
            let request = if from_detail {
                Request::Detail(id)
            } else {
                Request::List(1)
            };
            content = content.child(self.release_failure(error, request, cx));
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
            .child(metadata(&unit, verified, cx))
            .child(self.render_release_contents(&unit, window, cx));
        content.into_any_element()
    }

    fn render_release_contents(
        &mut self,
        release: &Arc<Release>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = release.id;
        let notes = if let Some(reader) = self.release_reader(release, window, cx) {
            div()
                .debug_selector(move || format!("release-notes-{id}"))
                .min_w_0()
                .w_full()
                .child(reader)
                .into_any_element()
        } else {
            status_text(format!("release-no-notes-{id}"), "No release notes", cx)
        };
        div()
            .flex()
            .flex_col()
            .min_w_0()
            .gap_3()
            .child(notes)
            .children(self.release_assets(release, cx))
            .into_any_element()
    }

    fn release_failure(
        &self,
        error: &Failure,
        request: Request,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let selector = Self::failure_selector(error);
        // The child's own message stays truthful, but a missing child under an unverified summary
        // must not retry by owner/name under the old numeric identity: that single Retry belongs
        // to the summary, which revalidates the identity first.
        let parent_retry = (!error.parent)
            .then(|| self.repository_summary_error())
            .flatten();
        div()
            .flex()
            .items_center()
            .flex_wrap()
            .gap_2()
            .child(status_text(selector, error.message.clone(), cx))
            .children(
                (error.retryable() && !self.releases.busy() && self.can_refresh()).then(|| {
                    if error.parent {
                        // The proven failure is the repository refresh itself; revalidate it
                        // online so provenance, Releases and the selected detail recover together.
                        retry_parent(request, cx)
                    } else if let Some(parent) = &parent_retry {
                        if parent.retryable {
                            retry_repository(cx)
                        } else {
                            // A terminal summary refusal is not recoverable from here.
                            div().into_any_element()
                        }
                    } else {
                        retry(request, cx)
                    }
                }),
            )
            .into_any_element()
    }

    fn failure_selector(error: &Failure) -> &'static str {
        match error.kind {
            FailureKind::Denied => "releases-access-denied",
            FailureKind::Offline => "releases-offline-miss",
            FailureKind::Retryable | FailureKind::Unavailable => "releases-error",
        }
    }

    /// The failure's own explanation, without any Retry control.
    fn release_failure_message(&self, error: &Failure, cx: &mut Context<Self>) -> AnyElement {
        status_text(Self::failure_selector(error), error.message.clone(), cx)
    }

    /// Whether `id` is the release whose notes/assets are actually on screen. Actions captured
    /// before a refresh re-check this identity before publishing a download or link.
    fn visible_release(&self, id: u64, cx: &Context<Self>) -> Option<&Arc<Release>> {
        if self.tab != RepositoryTab::Releases || !self.can_refresh() || !self.cache_allowed() {
            return None;
        }
        if let Some(selection) = &self.releases.selection {
            return (selection.id == id)
                .then(|| self.releases.selected_release())
                .flatten()
                .map(|(release, _)| release);
        }
        if !self.releases.expanded(id) {
            return None;
        }
        if let Some((release, _)) = self.releases.release_in_list(id) {
            return Some(release);
        }
        // A by-ID Latest outside the loaded pages is only actionable while its verified card is
        // the rendered one, not after the card disappeared.
        (self.live_latest(cx) == Some(id))
            .then(|| self.releases.featured_release(id))
            .flatten()
            .map(|(release, _)| release)
    }

    fn release_reader(
        &mut self,
        release: &Arc<Release>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Entity<ReaderView>> {
        let id = release.id;
        if let Some((shown, reader)) = self.releases.readers.get(&id)
            && same_notes(shown, release)
        {
            // Reuse each document when a refresh only changes metadata or assets.
            return Some(reader.clone());
        }
        self.releases.readers.remove(&id);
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
                                .readers
                                .get(&id)
                                .is_some_and(|(shown, reader)| {
                                    reader.entity_id() == reader_id
                                        && page
                                            .visible_release(id, cx)
                                            .is_some_and(|visible| same_notes(shown, visible))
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
        self.releases
            .readers
            .insert(id, (release.clone(), reader.clone()));
        Some(reader)
    }
}

fn disclosure(id: u64, expanded: bool, cx: &Context<RepositoryPage>) -> AnyElement {
    let selector = format!("release-chevron-{id}");
    div()
        .debug_selector(move || selector.clone())
        .flex_none()
        .size(px(28.0))
        .flex()
        .items_center()
        .justify_center()
        .child(
            Icon::new(if expanded {
                IconName::ChevronDown
            } else {
                IconName::ChevronRight
            })
            .size(IconSize::Sm)
            .color(cx.theme().colors.fg_muted),
        )
        .into_any_element()
}

/// The title is the one intentional navigation child inside the disclosure header. It keeps its
/// own keyboard stop so opening the detail page never depends on a pointer-only gesture.
fn release_title(
    release: &Release,
    focus: FocusHandle,
    return_focus: FocusHandle,
    cx: &mut Context<RepositoryPage>,
) -> AnyElement {
    let id = release.id;
    let selector = format!("release-title-{id}");
    let label = title(release).to_string();
    let aria = format!("Open release {}", release.tag_name);
    let key_focus = return_focus.clone();
    div()
        .id(gpui::SharedString::from(selector.clone()))
        .flex_none()
        .w_auto()
        .max_w_full()
        .self_start()
        .debug_selector(move || selector.clone())
        .role(gpui::Role::Link)
        .aria_label(aria)
        .tab_index(0)
        .track_focus(&focus)
        .min_w_0()
        .font_weight(FontWeight::SEMIBOLD)
        .cursor_pointer()
        .hover(|style| style.underline())
        .focus_visible(|style| style.underline())
        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
        .on_click(cx.listener(move |page, _, _, cx| {
            cx.stop_propagation();
            page.open_release(id, false, Some(return_focus.clone()), cx);
        }))
        .on_key_down(cx.listener(move |page, event: &KeyDownEvent, _, cx| {
            if activation_key(event) {
                cx.stop_propagation();
                page.open_release(id, false, Some(key_focus.clone()), cx);
            }
        }))
        .child(Ellipsis::new(label))
        .into_any_element()
}

fn release_card(cx: &Context<RepositoryPage>) -> gpui::Div {
    div()
        .w_full()
        .min_w_0()
        .rounded(cx.theme().radius(Radius::Sm))
        .border_1()
        .border_color(cx.theme().colors.border)
}

fn continuation_probe(page: u32, handle: ScrollHandle, cx: &Context<RepositoryPage>) -> AnyElement {
    let owner = cx.weak_entity();
    let measured = handle.clone();
    scroll::on_viewport_end(
        move |bottom| at_list_end(&measured) && measured.bounds().bottom() <= bottom + px(0.5),
        move |_, cx| {
            let _ = owner.update(cx, |view, cx| {
                if view.automatic_release_page() == Some(page) && at_list_end(&handle) {
                    view.request_releases(Request::List(page), false, false, cx);
                }
            });
        },
    )
    .into_any_element()
}

fn at_list_end(handle: &ScrollHandle) -> bool {
    handle.bounds().size.height > px(0.0) && handle.offset().y + handle.max_offset().y <= px(0.5)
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
        .aria_label("Back to Releases")
        .tab_index(0)
        .track_focus(&focus)
        .self_start()
        .flex()
        .items_center()
        .gap_2()
        .h(px(28.0))
        .px_1()
        .cursor_pointer()
        .text_color(colors.link)
        .rounded(cx.theme().radius(Radius::Sm))
        .border_1()
        .border_color(gpui::transparent_black())
        .focus_visible(move |style| style.border_color(colors.focus))
        .hover(|style| style.underline())
        .child(
            div()
                .debug_selector(|| "release-back-arrow".into())
                .flex_none()
                .size(px(16.0))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    Icon::new(IconName::ArrowLeft)
                        .size(IconSize::Sm)
                        .color(colors.link),
                ),
        )
        .child(
            div()
                .debug_selector(|| "release-back-label".into())
                .line_height(px(20.0))
                .whitespace_nowrap()
                .child("Back to Releases"),
        )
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
    selector: impl Into<String>,
    text: impl Into<SharedString>,
    cx: &Context<RepositoryPage>,
) -> AnyElement {
    let selector = selector.into();
    div()
        .debug_selector(move || selector.clone())
        .text_color(cx.theme().colors.fg_muted)
        .child(text.into())
        .into_any_element()
}

fn loading(cx: &Context<RepositoryPage>) -> AnyElement {
    compact_status::loading("releases-loading", "Loading releases…", cx)
}

fn repository_failure_row(
    failure: &RepositorySummaryFailure,
    cx: &Context<RepositoryPage>,
) -> AnyElement {
    div()
        .flex()
        .items_center()
        .flex_wrap()
        .gap_2()
        .child(status_text(
            "releases-repository-unavailable",
            failure.title.clone(),
            cx,
        ))
        .children(failure.retryable.then(|| retry_repository(cx)))
        .into_any_element()
}

fn retry(request: Request, cx: &Context<RepositoryPage>) -> AnyElement {
    retry_link(
        request_selector(request),
        "Retry reading releases",
        false,
        request,
        cx,
    )
}

fn retry_parent(request: Request, cx: &Context<RepositoryPage>) -> AnyElement {
    retry_link(
        request_selector(request),
        "Retry refreshing the repository",
        true,
        request,
        cx,
    )
}

fn retry_repository(cx: &Context<RepositoryPage>) -> AnyElement {
    retry_link(
        "releases-repository-retry".into(),
        "Retry loading the repository",
        true,
        Request::List(1),
        cx,
    )
}

fn request_selector(request: Request) -> String {
    match request {
        Request::List(1) => "releases-retry".into(),
        Request::List(page) => format!("releases-retry-page-{page}"),
        Request::Detail(id) | Request::Featured(id) => format!("release-retry-{id}"),
    }
}

/// One online Retry: `parent` revalidates the repository refresh that owns the failure, otherwise
/// it re-requests the exact Releases list/page/detail.
fn retry_link(
    selector: String,
    aria: &'static str,
    parent: bool,
    request: Request,
    cx: &Context<RepositoryPage>,
) -> AnyElement {
    let owner = cx.weak_entity();
    let link = cx.theme().colors.link;
    render_text_link(
        selector.clone(),
        selector,
        "Retry",
        aria,
        link,
        link,
        FontWeight::NORMAL,
        Rc::new(move |_, cx| {
            let _ = owner.update(cx, |page, cx| {
                if parent {
                    // A repeat activation is refused before it can restart the pending read.
                    page.retry_repository_summary_from(true, cx);
                } else if !page.releases.busy() && page.tab == RepositoryTab::Releases {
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
