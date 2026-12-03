//! Compact, natural-height repository summary strip. No I/O, scrolling or popovers.
use gpui::{AnyElement, App, Context, RenderImage, Window};
use std::{collections::HashMap, rc::Rc};

type AdditionalGroups = Rc<dyn Fn(&App) -> Vec<AnyElement>>;

use super::{
    CommitSummary, ContributorsState, LanguagesState, LatestReleaseState, OnAction, OverviewAction,
    OverviewBinding, OverviewSection, OverviewUpdate, ReleasesState, SectionState,
};

pub struct RepositoryOverview {
    binding: OverviewBinding,
    owner: gpui::WeakEntity<Self>,
    /// Current request outcomes, independent of where the displayed values originated.
    failures: [bool; 4],
    releases: ReleasesState,
    latest: Option<LatestReleaseState>,
    contributors: ContributorsState,
    contributors_refreshing: bool,
    languages: LanguagesState,
    on_action: Option<OnAction>,
    commits: Option<CommitSummary>,
    commit_cache_failed: bool,
    commits_focus: gpui::FocusHandle,
    pub(super) additional_groups: Option<AdditionalGroups>,
    last_action: Option<OverviewAction>,
    avatar_images: HashMap<u64, std::sync::Arc<RenderImage>>,
    date_label: Option<(u64, String)>,
}
impl RepositoryOverview {
    pub fn new(binding: OverviewBinding, _: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            binding,
            owner: cx.weak_entity(),
            failures: [false; 4],
            releases: SectionState::Idle,
            latest: None,
            contributors: SectionState::Idle,
            contributors_refreshing: false,
            languages: SectionState::Idle,
            on_action: None,
            commits: None,
            commit_cache_failed: false,
            commits_focus: cx.focus_handle().tab_stop(true),
            additional_groups: None,
            last_action: None,
            avatar_images: HashMap::new(),
            date_label: None,
        }
    }
    pub fn binding(&self) -> &OverviewBinding {
        &self.binding
    }
    pub fn releases(&self) -> &ReleasesState {
        &self.releases
    }
    pub(crate) fn verified_latest_summary_id(&self) -> Option<u64> {
        let SectionState::Ready(data) = &self.releases else {
            return None;
        };
        let latest = data.summary.as_ref()?.latest.as_ref()?;
        (!self.failures[0] && !latest.draft && !latest.prerelease).then_some(latest.id)
    }
    pub fn latest_release(&self) -> Option<&LatestReleaseState> {
        self.latest.as_ref()
    }
    pub fn contributors(&self) -> &ContributorsState {
        &self.contributors
    }
    pub fn languages(&self) -> &LanguagesState {
        &self.languages
    }
    pub fn last_action(&self) -> Option<&OverviewAction> {
        self.last_action.as_ref()
    }
    pub(crate) fn set_commit_summary(
        &mut self,
        summary: CommitSummary,
        cache_failed: bool,
        cx: &mut Context<Self>,
    ) {
        if self.commits.as_ref() != Some(&summary) || self.commit_cache_failed != cache_failed {
            self.commits = Some(summary);
            self.commit_cache_failed = cache_failed;
            cx.notify();
        }
    }
    #[cfg(test)]
    pub(crate) fn commit_focus(&self) -> &gpui::FocusHandle {
        &self.commits_focus
    }
    /// Supplies groups backed by the host's repository summary observation.
    pub fn set_additional_groups(&mut self, render: AdditionalGroups) {
        self.additional_groups = Some(render);
    }
    pub fn on_action(&mut self, handler: OnAction) {
        self.on_action = Some(handler);
    }
    /// Whether a decoded picture is already attached for this contributor, so a host can skip
    /// re-decoding it on later frames. `binding` is the host's request scope, not an authorization
    /// proof; the host still verifies the service context before publishing anything.
    pub fn has_avatar_image(&self, binding: &OverviewBinding, user_id: u64) -> bool {
        binding == &self.binding && self.avatar_images.contains_key(&user_id)
    }

    /// Host-supplied decoded image. Never pass a remote URL to the renderer.
    pub fn set_avatar_image(
        &mut self,
        binding: &OverviewBinding,
        user_id: u64,
        image: std::sync::Arc<RenderImage>,
        cx: &mut Context<Self>,
    ) -> bool {
        if binding != &self.binding {
            return false;
        }
        if self.avatar_images.contains_key(&user_id) {
            return true;
        }
        self.avatar_images.insert(user_id, image);
        cx.notify();
        true
    }
    /// Optional host-formatted relative date, bound to the exact release and current request.
    pub fn set_release_date_label(
        &mut self,
        binding: &OverviewBinding,
        release_id: u64,
        label: String,
        cx: &mut Context<Self>,
    ) -> bool {
        if binding != &self.binding {
            return false;
        }
        self.date_label = Some((release_id, label));
        cx.notify();
        true
    }
    /// Replaces the request scope. Existing section states are cleared rather than relabelled as
    /// belonging to the new account/repository/generation.
    pub fn set_binding(
        &mut self,
        binding: OverviewBinding,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.binding == binding {
            return;
        }
        self.binding = binding;
        self.commits = self.commits.as_ref().map(|_| CommitSummary::Loading);
        self.commit_cache_failed = false;
        self.failures = [false; 4];
        self.releases = SectionState::Idle;
        self.latest = None;
        self.contributors = SectionState::Idle;
        self.contributors_refreshing = false;
        self.languages = SectionState::Idle;
        self.last_action = None;
        self.avatar_images.clear();
        self.date_label = None;
        let _ = window;
        cx.notify();
    }

    /// Applies a Releases outcome captured for `binding`. Returns false, without changing the
    /// panel, when the binding no longer matches the current one.
    pub fn apply_releases(
        &mut self,
        binding: &OverviewBinding,
        state: ReleasesState,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.binding.matches(binding)
            || state.value().is_some_and(|data| {
                data.repository() != Some(&binding.repository)
                    || data
                        .latest
                        .as_ref()
                        .is_some_and(|latest| latest.repository != binding.repository)
            })
        {
            return false;
        }
        self.releases = state;
        cx.notify();
        true
    }

    /// Applies a Contributors outcome captured for `binding`.
    pub fn apply_contributors(
        &mut self,
        binding: &OverviewBinding,
        state: ContributorsState,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.binding.matches(binding)
            || state
                .value()
                .is_some_and(|value| value.repository != binding.repository)
        {
            return false;
        }
        self.contributors = state;
        cx.notify();
        true
    }

    /// Applies a Languages outcome captured for `binding`.
    pub fn apply_languages(
        &mut self,
        binding: &OverviewBinding,
        state: LanguagesState,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.binding.matches(binding)
            || state
                .value()
                .is_some_and(|value| value.repository != binding.repository)
        {
            return false;
        }
        self.languages = state;
        cx.notify();
        true
    }

    /// Applies the latest endpoint independently of the release list request.
    pub fn apply_latest_release(
        &mut self,
        binding: &OverviewBinding,
        state: LatestReleaseState,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.binding.matches(binding)
            || state
                .value()
                .is_some_and(|value| value.repository != binding.repository)
        {
            return false;
        }
        self.latest = Some(state);
        cx.notify();
        true
    }

    /// Starts a new request without hiding its usable previous observation.
    pub fn begin_refresh(
        &mut self,
        binding: &OverviewBinding,
        update: &OverviewUpdate,
        cx: &mut Context<Self>,
    ) {
        if &self.binding == binding {
            self.failures[update.index()] = false;
            if matches!(update, OverviewUpdate::Contributors(_)) {
                self.contributors_refreshing = true;
            }
            cx.notify();
        }
    }
    pub fn clear_refresh_failures(&mut self, cx: &mut Context<Self>) {
        self.failures = [false; 4];
        self.contributors_refreshing = false;
        cx.notify();
    }
    /// A failed request retains its usable authorized value. Disk previews alone are quiet.
    pub fn apply_result(
        &mut self,
        binding: &OverviewBinding,
        update: OverviewUpdate,
        failed: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        if &self.binding != binding {
            return false;
        }
        let index = update.index();
        if matches!(&update, OverviewUpdate::Contributors(_)) && self.contributors_refreshing {
            self.contributors_refreshing = false;
            cx.notify();
        }
        let error = update.has_error();
        let has_value = match index {
            0 => self.releases.value().is_some(),
            1 => self.latest.as_ref().and_then(SectionState::value).is_some(),
            2 => self.contributors.value().is_some(),
            _ => self.languages.value().is_some(),
        };
        // A retained value is only honest when the failure may still heal. An authoritative
        // refusal replaces it, because keeping it would show content the account was just denied;
        // a permanent failure replaces it too, because the retained value would otherwise hide the
        // classification and offer a retry that cannot work.
        let retains_value = error && has_value && !update.is_denied() && !update.is_unavailable();
        if retains_value {
            self.failures[index] = true;
            cx.notify();
            return true;
        }
        if !self.apply(binding, update, cx) {
            return false;
        }
        self.failures[index] = failed || error;
        true
    }

    /// Applies one typed update, rejecting stale bindings as the individual methods do.
    pub fn apply(
        &mut self,
        binding: &OverviewBinding,
        update: OverviewUpdate,
        cx: &mut Context<Self>,
    ) -> bool {
        match update {
            OverviewUpdate::Releases(state) => self.apply_releases(binding, state, cx),
            OverviewUpdate::LatestRelease(state) => self.apply_latest_release(binding, state, cx),
            OverviewUpdate::Contributors(state) => self.apply_contributors(binding, state, cx),
            OverviewUpdate::Languages(state) => self.apply_languages(binding, state, cx),
        }
    }

    fn emit(&mut self, action: OverviewAction, window: &mut Window, cx: &mut Context<Self>) {
        self.last_action = Some(action.clone());
        if let Some(handler) = self.on_action.clone() {
            handler(action, window, cx);
        }
        cx.notify();
    }
}

#[path = "summary.rs"]
pub(super) mod summary;

/// Compact, generated offline table of GitHub Linguist language colors.
#[path = "language_colors.rs"]
mod language_colors;
