use std::{
    rc::Rc,
    sync::Arc,
    time::{Instant, SystemTime},
};

use gpui::{
    App, AppContext, Context, Entity, FocusHandle, ScrollHandle, Subscription, Window, point, px,
};

use crate::{
    content::{PreparedBody, PreparedContent},
    domain::{ContributionCalendar, ContributionRange, ProfileBasic, ProfilePinned},
    ui::{
        reader::{
            DocumentKind, ImageProvider, MarkdownLayout, ReaderAction, ReaderView, ResourceContext,
        },
        scroll::{self, Bars, Motion},
    },
};

pub type OnProfileAction = Rc<dyn Fn(super::ProfileAction, &mut Window, &mut App)>;

use super::{
    ProfileAction, ProfileActionKind, ProfileBinding, ProfileProvenance, ProfileRequest,
    ProfileSection, ProfileTarget, SectionState, heatmap::HeatmapPresentation,
};

pub struct ProfileView {
    pub(super) target: ProfileTarget,
    pub(super) binding: ProfileBinding,
    pub(super) generation: u64,
    pub(super) range: ContributionRange,
    pub(super) basic: SectionState<ProfileBasic>,
    pub(super) repositories: SectionState<ProfilePinned>,
    pub(super) contributions: SectionState<ContributionCalendar>,
    pub(super) readme: SectionState<()>,
    pending_sections: [bool; 4],
    pub(super) basic_provenance: Option<ProfileProvenance>,
    pub(super) repositories_provenance: Option<ProfileProvenance>,
    pub(super) contributions_provenance: Option<ProfileProvenance>,
    pub(super) readme_provenance: Option<ProfileProvenance>,
    pub(super) now: SystemTime,
    pub(super) avatar: Option<gpui::ImageSource>,
    pub(super) reader: Option<Entity<ReaderView>>,
    reader_generation: u64,
    /// Document identity + content digest of the mounted `reader`, used to reuse the existing
    /// `ReaderView` (preserving text selection and loaded images) on an unchanged in-place refresh.
    readme_identity: Option<(ResourceContext, [u8; 20])>,
    pub(super) repository_focus: FocusHandle,
    pub(super) heatmap_focus: FocusHandle,
    pub(super) selected_repository: usize,
    pub(super) content_width: f32,
    pub(super) repository_keyboard_focus: bool,
    pub(super) heatmap_keyboard_focus: bool,
    pub(super) selected_day: Option<usize>,
    pub(super) page_scroll: ScrollHandle,
    pub(crate) owned_repository_guard: Option<scroll::ContinuationGuard>,
    pub(super) owned_repositories: super::owned_repositories::OwnedRepositories,
    pub(super) heatmap_scroll: ScrollHandle,
    pub(super) page_motion: Motion<ScrollHandle>,
    pub(super) heatmap_motion: Motion<ScrollHandle>,
    pub(super) page_bars: Bars,
    pub(super) heatmap_bars: Bars,
    pub(super) clock: Instant,
    #[cfg(test)]
    pub(super) pinned_ms: Option<u64>,
    /// The shared active-tab band of the Overview strip.
    pub(super) overview_underline: crate::ui::tab_underline::TabUnderline,
    pub(super) on_action: Option<OnProfileAction>,
    pub(super) last_action: Option<ProfileAction>,
    _window_activation: Subscription,
}

impl ProfileView {
    pub fn new(
        target: ProfileTarget,
        binding: ProfileBinding,
        range: ContributionRange,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let page_scroll = ScrollHandle::new();
        let heatmap_scroll = ScrollHandle::new();
        let page_motion = Motion::new(page_scroll.clone());
        let heatmap_motion = Motion::new(heatmap_scroll.clone());
        let activation_page = page_motion.clone();
        let activation_heatmap = heatmap_motion.clone();
        let activation = cx.observe_window_activation(window, move |view, window, cx| {
            if !window.is_window_active() {
                scroll::cancel_region(&mut view.page_bars, &activation_page);
                view.owned_repositories.motion.cancel();
                scroll::cancel_region(&mut view.heatmap_bars, &activation_heatmap);
                cx.notify();
            }
        });
        Self {
            target,
            binding,
            generation: 0,
            range,
            basic: SectionState::Loading,
            repositories: SectionState::Loading,
            contributions: SectionState::Loading,
            readme: SectionState::Loading,
            pending_sections: [false; 4],
            basic_provenance: None,
            repositories_provenance: None,
            contributions_provenance: None,
            readme_provenance: None,
            now: SystemTime::now(),
            avatar: None,
            reader: None,
            reader_generation: 0,
            readme_identity: None,
            repository_focus: cx.focus_handle().tab_stop(true),
            heatmap_focus: cx.focus_handle().tab_stop(true),
            selected_repository: 0,
            content_width: 880.0,
            repository_keyboard_focus: false,
            heatmap_keyboard_focus: false,
            selected_day: None,
            page_scroll,
            owned_repository_guard: None,
            owned_repositories: super::owned_repositories::OwnedRepositories::new(cx),
            heatmap_scroll,
            page_motion,
            heatmap_motion,
            page_bars: Bars::new(),
            heatmap_bars: Bars::new(),
            clock: Instant::now(),
            #[cfg(test)]
            pinned_ms: None,
            overview_underline: crate::ui::tab_underline::TabUnderline::new(),
            on_action: None,
            last_action: None,
            _window_activation: activation,
        }
    }

    /// Begin a new host binding. Every visible section, focused action and
    /// scroll position is invalidated; results carrying the previous request
    /// key are rejected even if the new profile has the same login.
    pub fn bind(
        &mut self,
        target: ProfileTarget,
        binding: ProfileBinding,
        range: ContributionRange,
        cx: &mut Context<Self>,
    ) -> ProfileRequest {
        self.generation = self
            .generation
            .checked_add(1)
            .expect("profile request generation exhausted");
        self.target = target;
        self.owned_repositories = super::owned_repositories::OwnedRepositories::new(cx);
        self.binding = binding;
        self.range = range;
        self.basic = SectionState::Loading;
        self.repositories = SectionState::Loading;
        self.contributions = SectionState::Loading;
        self.readme = SectionState::Loading;
        self.pending_sections = [false; 4];
        self.basic_provenance = None;
        self.repositories_provenance = None;
        self.contributions_provenance = None;
        self.readme_provenance = None;
        self.avatar = None;
        self.cancel_reader(cx);
        self.reader = None;
        self.readme_identity = None;
        self.selected_repository = 0;
        self.selected_day = None;
        self.last_action = None;
        self.repository_focus = cx.focus_handle().tab_stop(true);
        self.heatmap_focus = cx.focus_handle().tab_stop(true);
        self.page_motion.set_offset(point(px(0.0), px(0.0)));
        self.heatmap_motion.set_offset(point(px(0.0), px(0.0)));
        scroll::cancel_region(&mut self.page_bars, &self.page_motion);
        scroll::cancel_region(&mut self.heatmap_bars, &self.heatmap_motion);
        cx.notify();
        self.request()
    }

    pub fn request(&self) -> ProfileRequest {
        ProfileRequest {
            target: self.target.clone(),
            binding: self.binding.clone(),
            generation: self.generation,
        }
    }

    pub fn target(&self) -> &ProfileTarget {
        &self.target
    }

    pub fn binding(&self) -> &ProfileBinding {
        &self.binding
    }

    pub fn range(&self) -> &ContributionRange {
        &self.range
    }

    /// Adopt a different contribution interval without clearing the other sections.
    ///
    /// Used when an offline snapshot was stored under an earlier rolling year: the host publishes
    /// that range together with the restored calendar so the visible interval always describes the
    /// data on screen.
    pub fn set_range(&mut self, range: ContributionRange, cx: &mut Context<Self>) -> bool {
        if self.range == range {
            return false;
        }
        self.range = range;
        self.selected_day = None;
        self.heatmap_motion.set_offset(point(px(0.0), px(0.0)));
        cx.notify();
        true
    }

    pub fn basic(&self) -> &SectionState<ProfileBasic> {
        &self.basic
    }

    pub fn repositories(&self) -> &SectionState<ProfilePinned> {
        &self.repositories
    }

    pub fn contributions(&self) -> &SectionState<ContributionCalendar> {
        &self.contributions
    }

    pub(super) fn section_pending(&self, section: ProfileSection) -> bool {
        self.pending_sections[section.index()]
    }

    pub(crate) fn set_section_pending(
        &mut self,
        section: ProfileSection,
        pending: bool,
        cx: &mut Context<Self>,
    ) {
        let current = &mut self.pending_sections[section.index()];
        if *current != pending {
            *current = pending;
            cx.notify();
        }
    }

    pub fn readme_state(&self) -> &SectionState<()> {
        &self.readme
    }

    pub(crate) fn begin_cached_retry(
        &mut self,
        section: ProfileSection,
        cx: &mut Context<Self>,
    ) -> bool {
        let provenance = match section {
            ProfileSection::Basic => &mut self.basic_provenance,
            ProfileSection::Repositories => &mut self.repositories_provenance,
            ProfileSection::Contributions => &mut self.contributions_provenance,
            ProfileSection::Readme => &mut self.readme_provenance,
        };
        if let Some(provenance) = provenance
            && provenance.revalidation_failed
        {
            provenance.revalidation_failed = false;
            cx.notify();
            return true;
        }
        false
    }

    pub fn basic_provenance(&self) -> Option<&ProfileProvenance> {
        self.basic_provenance.as_ref()
    }

    pub fn repositories_provenance(&self) -> Option<&ProfileProvenance> {
        self.repositories_provenance.as_ref()
    }

    pub fn contributions_provenance(&self) -> Option<&ProfileProvenance> {
        self.contributions_provenance.as_ref()
    }

    pub fn readme_provenance(&self) -> Option<&ProfileProvenance> {
        self.readme_provenance.as_ref()
    }

    pub fn set_now(&mut self, now: SystemTime, cx: &mut Context<Self>) {
        self.now = now;
        cx.notify();
    }

    /// Publish a confirmed non-error absence (no eligible public root README).
    pub fn set_readme_unavailable(
        &mut self,
        request: &ProfileRequest,
        message: impl Into<String>,
        cx: &mut Context<Self>,
    ) -> bool {
        self.set_readme_unavailable_with_provenance(request, message, None, cx)
    }

    pub fn set_readme_unavailable_with_provenance(
        &mut self,
        request: &ProfileRequest,
        message: impl Into<String>,
        provenance: Option<ProfileProvenance>,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.accepts(request) {
            return false;
        }
        self.cancel_reader(cx);
        self.reader = None;
        self.readme_identity = None;
        self.readme = SectionState::Unavailable(message.into());
        self.readme_provenance = provenance;
        cx.notify();
        true
    }

    /// Replace only the decoded header image; no loader or URL enters this component.
    pub fn set_avatar(
        &mut self,
        request: &ProfileRequest,
        image: Option<gpui::ImageSource>,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.accepts(request) {
            return false;
        }
        // The host may sample the shared avatar cache on each repaint. A Ready image is terminal
        // for this binding, so re-applying it must not schedule another frame forever.
        if self.avatar.is_some() && image.is_some() {
            return true;
        }
        self.avatar = image;
        cx.notify();
        true
    }

    pub fn reader(&self) -> Option<&Entity<ReaderView>> {
        self.reader.as_ref()
    }

    pub fn accepts(&self, request: &ProfileRequest) -> bool {
        *request == self.request()
    }

    pub fn update_basic(
        &mut self,
        request: &ProfileRequest,
        state: SectionState<ProfileBasic>,
        cx: &mut Context<Self>,
    ) -> bool {
        self.update_basic_with_provenance(request, state, None, cx)
    }

    pub fn update_basic_with_provenance(
        &mut self,
        request: &ProfileRequest,
        state: SectionState<ProfileBasic>,
        provenance: Option<ProfileProvenance>,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.accepts(request) {
            return false;
        }
        self.basic = state;
        self.basic_provenance = provenance;
        cx.notify();
        true
    }

    pub fn update_repositories(
        &mut self,
        request: &ProfileRequest,
        state: SectionState<ProfilePinned>,
        cx: &mut Context<Self>,
    ) -> bool {
        self.update_repositories_with_provenance(request, state, None, cx)
    }

    pub fn update_repositories_with_provenance(
        &mut self,
        request: &ProfileRequest,
        state: SectionState<ProfilePinned>,
        provenance: Option<ProfileProvenance>,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.accepts(request) {
            return false;
        }
        self.selected_repository = match (&self.repositories, &state) {
            (SectionState::Ready(previous), SectionState::Ready(next)) => {
                if next.repos.is_empty() {
                    0
                } else if let Some(selected) = previous.repos.get(self.selected_repository) {
                    next.repos
                        .iter()
                        .position(|repo| repo.name_with_owner == selected.name_with_owner)
                        .unwrap_or_else(|| self.selected_repository.min(next.repos.len() - 1))
                } else {
                    self.selected_repository.min(next.repos.len() - 1)
                }
            }
            _ => 0,
        };
        self.repositories = state;
        self.repositories_provenance = provenance;
        cx.notify();
        true
    }

    pub fn update_contributions(
        &mut self,
        request: &ProfileRequest,
        range: &ContributionRange,
        state: SectionState<ContributionCalendar>,
        cx: &mut Context<Self>,
    ) -> bool {
        self.update_contributions_with_provenance(request, range, state, None, cx)
    }

    pub fn update_contributions_with_provenance(
        &mut self,
        request: &ProfileRequest,
        range: &ContributionRange,
        state: SectionState<ContributionCalendar>,
        provenance: Option<ProfileProvenance>,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.accepts(request) || range != &self.range {
            return false;
        }
        let in_place = matches!(
            (&self.contributions, &state),
            (SectionState::Ready(_), SectionState::Ready(_))
        );
        self.selected_day = match &state {
            SectionState::Ready(calendar) if !calendar.weeks.is_empty() => {
                if in_place {
                    let day_count: usize =
                        super::heatmap::heatmap_presentation(&self.range, calendar)
                            .weeks
                            .iter()
                            .map(|week| week.days.len())
                            .sum();
                    if day_count == 0 {
                        None
                    } else {
                        self.selected_day
                            .map(|index| index.min(day_count - 1))
                            .or(Some(0))
                    }
                } else {
                    Some(0)
                }
            }
            _ => None,
        };
        self.contributions = state;
        self.contributions_provenance = provenance;
        if !in_place {
            self.heatmap_motion.set_offset(point(px(0.0), px(0.0)));
        }
        cx.notify();
        true
    }

    pub fn update_readme(
        &mut self,
        request: &ProfileRequest,
        state: SectionState<PreparedContent>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.update_readme_with_provider(request, state, None, None, window, cx)
    }

    pub fn update_readme_with_provider(
        &mut self,
        request: &ProfileRequest,
        state: SectionState<PreparedContent>,
        provider: Option<Arc<dyn ImageProvider>>,
        provenance: Option<ProfileProvenance>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.accepts(request) {
            return false;
        }
        match state {
            SectionState::Ready(content) => {
                let context = ResourceContext::from_prepared(&content);
                self.update_readme_with_context_and_provider(
                    request,
                    SectionState::Ready(content.body),
                    context,
                    provider,
                    provenance,
                    window,
                    cx,
                )
            }
            SectionState::Loading => self.update_readme_with_context_and_provider(
                request,
                SectionState::Loading,
                ResourceContext::new("", "", "", "README.md"),
                None,
                provenance,
                window,
                cx,
            ),
            SectionState::Error(error) => self.update_readme_with_context_and_provider(
                request,
                SectionState::Error(error),
                ResourceContext::new("", "", "", "README.md"),
                None,
                provenance,
                window,
                cx,
            ),
            SectionState::Unavailable(message) => self.update_readme_with_context_and_provider(
                request,
                SectionState::Unavailable(message),
                ResourceContext::new("", "", "", "README.md"),
                None,
                provenance,
                window,
                cx,
            ),
        }
    }

    /// Scrolls the page flow to its end. A test needs the last README block
    /// inside the real viewport before clicking a link there.
    #[cfg(test)]
    pub(crate) fn scroll_page_to_bottom_for_test(&self) {
        let max = self.page_scroll.max_offset().y;
        self.page_motion
            .set_offset(gpui::point(gpui::px(0.0), -max));
    }

    /// Alternate raw-body entry point using ReaderView's existing stable API.
    /// Fixed-content hosts should prefer [`Self::update_readme`]; this is useful
    /// to standalone previews that do not have a service-produced blob identity.
    pub fn update_readme_with_context(
        &mut self,
        request: &ProfileRequest,
        state: SectionState<PreparedBody>,
        context: ResourceContext,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.update_readme_with_context_and_provider(
            request, state, context, None, None, window, cx,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update_readme_with_context_and_provider(
        &mut self,
        request: &ProfileRequest,
        state: SectionState<PreparedBody>,
        context: ResourceContext,
        provider: Option<Arc<dyn ImageProvider>>,
        provenance: Option<ProfileProvenance>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.accepts(request) {
            return false;
        }
        if let SectionState::Ready(ref body) = state {
            let identity = (context.clone(), readme_body_digest(body));
            if self.reader.is_some()
                && matches!(self.readme, SectionState::Ready(()))
                && self.readme_identity.as_ref() == Some(&identity)
            {
                self.readme_provenance = provenance;
                cx.notify();
                return true;
            }
        }
        self.reader_generation = self
            .reader_generation
            .checked_add(1)
            .expect("profile README generation exhausted");
        let reader_generation = self.reader_generation;
        self.cancel_reader(cx);
        self.reader = None;
        self.readme_identity = None;
        self.readme_provenance = provenance;
        self.readme = match state {
            SectionState::Loading => SectionState::Loading,
            SectionState::Error(error) => SectionState::Error(error),
            SectionState::Unavailable(message) => SectionState::Unavailable(message),
            SectionState::Ready(body) => {
                let identity = (context.clone(), readme_body_digest(&body));
                let reader_request = self.request();
                let layout_request = reader_request.clone();
                let this = cx.entity().downgrade();
                let layout_owner = cx.entity().downgrade();
                let reader = cx.new(|cx| {
                    let mut reader =
                        ReaderView::new(body, DocumentKind::Markdown, context, window, cx);
                    // The README is one section of the Profile page's own scrolling flow: the
                    // reader must report its natural height instead of owning a bounded viewport.
                    reader.set_markdown_layout(MarkdownLayout::Flow, cx);
                    reader.set_image_provider(provider, cx);
                    let layout_view = cx.entity().downgrade();
                    reader.on_layout_changed(Rc::new(move |_, cx| {
                        if let Some(owner) = layout_owner.upgrade() {
                            let still_current = owner.read(cx).accepts(&layout_request)
                                && owner.read(cx).reader_generation == reader_generation
                                && owner.read(cx).reader.is_some();
                            if !still_current {
                                return;
                            }
                            if let Some(view) = layout_view.upgrade() {
                                view.update(cx, |_, cx| cx.notify());
                            }
                            owner.update(cx, |_, cx| cx.notify());
                        }
                    }));
                    reader.on_action(Rc::new(move |action, window, cx| {
                        if let Some(this) = this.upgrade() {
                            this.update(cx, |view, cx| {
                                if view.accepts(&reader_request)
                                    && view.reader_generation == reader_generation
                                    && view.reader.is_some()
                                {
                                    view.emit(ProfileActionKind::Readme(action), window, cx);
                                }
                            });
                        }
                    }));
                    reader
                });
                self.reader = Some(reader);
                self.readme_identity = Some(identity);
                SectionState::Ready(())
            }
        };
        cx.notify();
        true
    }

    fn cancel_reader(&self, cx: &mut Context<Self>) {
        if let Some(reader) = &self.reader {
            reader.update(cx, |reader, cx| {
                reader.set_image_provider(None, cx);
                reader.cancel_interactions(cx);
            });
        }
    }

    /// Stop background UI work while this page remains mounted but inactive. Valid content,
    /// attached image provider and navigation stay intact; the host separately clears them when
    /// authorization changes or when the README is replaced.
    pub fn suspend(&mut self, cx: &mut Context<Self>) {
        self.owned_repositories.motion.cancel();
        scroll::cancel_region(&mut self.page_bars, &self.page_motion);
        scroll::cancel_region(&mut self.heatmap_bars, &self.heatmap_motion);
        if let Some(reader) = &self.reader {
            reader.update(cx, |reader, cx| reader.cancel_interactions(cx));
        }
        cx.notify();
    }

    /// Dispose the mounted reader and cancel any in-flight image loads when tearing down or
    /// invalidating the page.
    pub fn clear_reader(&mut self, cx: &mut Context<Self>) {
        self.cancel_reader(cx);
        self.reader = None;
        self.readme_identity = None;
        cx.notify();
    }

    pub fn on_action(&mut self, handler: OnProfileAction) {
        self.on_action = Some(handler);
    }

    pub fn last_action(&self) -> Option<&ProfileAction> {
        self.last_action.as_ref()
    }

    pub(super) fn emit(
        &mut self,
        kind: ProfileActionKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let action = ProfileAction {
            request: self.request(),
            kind,
        };
        self.last_action = Some(action.clone());
        if let Some(handler) = self.on_action.clone() {
            handler(action, window, cx);
        }
        cx.notify();
    }

    pub(super) fn heatmap_model(&self) -> Option<HeatmapPresentation> {
        match &self.contributions {
            SectionState::Ready(calendar) => {
                Some(super::heatmap::heatmap_presentation(&self.range, calendar))
            }
            _ => None,
        }
    }

    pub fn selected_day_detail(&self) -> Option<String> {
        let selected = self.selected_day?;
        self.heatmap_model().and_then(|model| {
            model
                .weeks
                .iter()
                .flat_map(|week| week.days.iter())
                .nth(selected)
                .map(|day| day.detail())
        })
    }

    pub(super) fn repository_columns(&self) -> usize {
        if self.content_width < 700.0 { 1 } else { 2 }
    }

    pub(super) fn now_ms(&self) -> u64 {
        #[cfg(test)]
        if let Some(ms) = self.pinned_ms {
            return ms;
        }
        self.clock.elapsed().as_millis() as u64
    }

    /// Pins the view clock so a tab change can be stepped frame by frame without sleeping.
    #[cfg(test)]
    pub(super) fn pin_clock(&mut self, ms: u64) {
        self.pinned_ms = Some(ms);
    }

    /// The shared Overview band painted on the last frame, in window coordinates.
    #[cfg(test)]
    pub(super) fn overview_underline_rect(&self) -> Option<gpui::Bounds<gpui::Pixels>> {
        self.overview_underline.painted()
    }

    /// Whether the shared Overview band still has frames to draw at `now_ms`.
    #[cfg(test)]
    pub(super) fn overview_underline_is_animating(&self, now_ms: u64) -> bool {
        self.overview_underline.is_animating(now_ms)
    }

    pub(super) fn tick_scroll(&self, window: &mut Window, reduce: bool) {
        if self.advance_scroll(Instant::now(), reduce) {
            window.request_animation_frame();
        }
    }

    pub(super) fn advance_scroll(&self, now: Instant, reduce: bool) -> bool {
        let page_moving = self.page_motion.tick(now, reduce);
        let heatmap_moving = self.heatmap_motion.tick(now, reduce);
        let owned_moving = self.owned_repositories.motion.tick(now, reduce);
        page_moving || heatmap_moving || owned_moving
    }

    #[cfg(test)]
    pub fn repository_focus_for_test(&self) -> FocusHandle {
        self.repository_focus.clone()
    }

    #[cfg(test)]
    pub fn heatmap_focus_for_test(&self) -> FocusHandle {
        self.heatmap_focus.clone()
    }

    #[cfg(test)]
    pub fn show_page_scrollbar_for_test(&mut self) {
        self.page_bars.snap(true);
    }

    #[cfg(test)]
    pub fn page_dragging_for_test(&self) -> Option<gpui::Axis> {
        self.page_bars.dragging()
    }
}

impl Drop for ProfileView {
    fn drop(&mut self) {
        scroll::cancel_region(&mut self.page_bars, &self.page_motion);
        scroll::cancel_region(&mut self.heatmap_bars, &self.heatmap_motion);
    }
}

/// Keep the public action types beside the component API.
impl From<ReaderAction> for ProfileActionKind {
    fn from(action: ReaderAction) -> Self {
        Self::Readme(action)
    }
}

fn readme_body_digest(body: &PreparedBody) -> [u8; 20] {
    let mut hasher = sha1_smol::Sha1::new();
    match body {
        PreparedBody::Empty => hasher.update(b"empty"),
        PreparedBody::Utf8 { text, has_bom } => {
            hasher.update(if *has_bom { b"utf8:bom:" } else { b"utf8:raw:" });
            hasher.update(text.as_bytes());
        }
        PreparedBody::Unsupported(kind) => {
            hasher.update(b"unsupported:");
            hasher.update(format!("{kind:?}").as_bytes());
        }
        PreparedBody::TooLarge { size, limit } => {
            hasher.update(b"too_large:");
            hasher.update(&size.to_le_bytes());
            hasher.update(&(*limit as u64).to_le_bytes());
        }
    }
    hasher.digest().bytes()
}
