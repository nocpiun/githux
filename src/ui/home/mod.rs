//! Reusable Home / Feed presentation over the existing domain read models.
//!
//! The host owns account-scoped reads and must verify authorization before it
//! supplies an outcome. `RequestBinding` and generation protect this view from
//! stale UI responses; they are not an authorization check. No network,
//! credentials, cache, routing or URL opening lives in this module.

// The independent preview and integration test include this module directly.
// Production Shell mounting intentionally remains a separate integration task.
#![allow(dead_code)]

mod navigation;
#[cfg(test)]
#[path = "navigation_tests.rs"]
mod navigation_tests;
mod presentation;
mod rows;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod viewport_tests;

use crate::ui::tooltip::ui_tooltip;
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime};

use ely_core::{
    buttons::IconButton,
    motion::Spinner,
    primitives::{Icon, IconName},
    theme::{ActiveTheme, ControlSize, IconSize, TextSize},
};
use gpui::{
    AnyElement, App, Context, FocusHandle, Focusable, KeyDownEvent, ListAlignment, ListState,
    Pixels, Point, Render, Subscription, Task, Window, div, prelude::*, px,
};

use crate::domain::home::{FeedOutcome, HomeError, HomeItem, HomeSearchOutcome};
use crate::ui::scroll::{self, Bars, Motion, ScrollTarget};
use crate::ui::surface;

use presentation::home_summary;
use rows::{feed_row, home_row};

pub use navigation::{WorkItemTarget, work_item_target};

/// An opaque, host-selected request scope. Include the stable account/page
/// identity; do not put a PAT or other credential in this value.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct RequestBinding(String);

impl RequestBinding {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The two independently refreshed panels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Column {
    Home,
    Feed,
}

/// A manual refresh request. It carries the binding/generation observed by the
/// view so the host can reject an action belonging to an obsolete page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RefreshRequest {
    pub column: Column,
    pub binding: RequestBinding,
    pub generation: u64,
}

/// Provenance of a successful read. Historical values retain their original
/// timestamps; they are not promoted to current network results on display.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PageProvenance {
    pub fetched_at_ms: i64,
    pub verified_at_ms: i64,
}

impl PageProvenance {
    pub fn new(fetched_at_ms: i64, verified_at_ms: i64) -> Self {
        Self {
            fetched_at_ms,
            verified_at_ms,
        }
    }

    pub fn from_metadata(metadata: &crate::domain::cache::CacheMetadata) -> Self {
        Self::new(metadata.fetched_at_ms, metadata.verified_at_ms)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SnapshotPresentation<T> {
    pub outcome: T,
    pub provenance: PageProvenance,
}

impl<T> SnapshotPresentation<T> {
    pub fn historical(outcome: T, metadata: &crate::domain::cache::CacheMetadata) -> Self {
        Self {
            outcome,
            provenance: PageProvenance::from_metadata(metadata),
        }
    }

    pub fn historical_at(outcome: T, fetched_at_ms: i64) -> Self {
        Self {
            outcome,
            provenance: PageProvenance::new(fetched_at_ms, fetched_at_ms),
        }
    }
}

/// Stable repository identity used for navigation callbacks.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct RepositoryIdentity {
    pub id: Option<u64>,
    pub owner: String,
    pub name: String,
}

impl RepositoryIdentity {
    pub fn full_name(&self) -> String {
        if self.owner.is_empty() {
            self.name.clone()
        } else {
            format!("{}/{}", self.owner, self.name)
        }
    }
}

/// Stable Issue/PR identity; `id` is GitHub's global issue/PR id, not the
/// repository-local `number`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkItemIdentity {
    pub id: u64,
    pub kind: crate::domain::home::HomeItemKind,
    pub number: u64,
    pub repository: RepositoryIdentity,
}

/// Stable profile identity. Actor ids remain real; repository-owner targets
/// carry only their canonical login (`id: None`) when the model has no id.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ProfileIdentity {
    pub id: Option<u64>,
    pub login: String,
}

/// Stable Feed identity. No raw event payload or URL is exposed as an action.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FeedIdentity {
    pub id: String,
    pub event_type: crate::domain::home::FeedEventType,
    pub repository: RepositoryIdentity,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HomeAction {
    Refresh(RefreshRequest),
    Repository(RepositoryIdentity),
    Profile(ProfileIdentity),
    ActivateWorkItem(WorkItemIdentity),
    ActivateFeed(FeedIdentity),
    /// The Feed column reached its end and asks the host for the next older
    /// source page. Carries the binding/generation the view observed, so the host
    /// can reject a stale request after an account switch or refresh.
    LoadMoreFeed(RefreshRequest),
    /// Open the addressed pull request in the current account's Githux workspace.
    OpenPullRequest {
        repository: RepositoryIdentity,
        number: u64,
    },
}

pub type OnAction = Rc<dyn Fn(HomeAction, &mut Window, &mut App)>;
/// Optional host presentation hook. The component supplies the stable identity of the
/// credited activity subject (the pull-request author for a merge, the event actor
/// otherwise) and receives an already-resolved avatar element; no image request or
/// cache belongs to HomeView.
pub type AvatarRenderer =
    Rc<dyn Fn(&crate::domain::home::FeedActor, usize, &mut App) -> Option<AnyElement>>;

/// Successful data, a hard failure, or a host-declared no-data state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PanelContent<T> {
    Ready(T),
    Error(HomeError),
    /// No current or previously supplied snapshot. This is deliberately not
    /// called "empty": offline/no-data must not become "no activity".
    Unavailable {
        message: String,
    },
}

/// State of one column. Refreshing retains previously supplied data while the
/// host works, but does not claim that data was freshly verified.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PanelState<T> {
    Loading,
    Ready {
        content: PanelContent<T>,
        refreshing: bool,
    },
}

fn set_panel_refreshing<T>(state: &mut PanelState<T>, in_progress: bool) {
    if let PanelState::Ready { refreshing, .. } = state {
        *refreshing = in_progress;
    }
}

impl<T> PanelState<T> {
    fn loading(&mut self) {
        *self = Self::Loading;
    }

    pub fn refreshing(&self) -> bool {
        matches!(
            self,
            Self::Ready {
                refreshing: true,
                ..
            }
        )
    }

    /// A first load or a manual refresh already owns this column's request
    /// slot; another refresh must not be emitted until a result or error ends
    /// the wait.
    fn is_busy(&self) -> bool {
        matches!(self, Self::Loading) || self.refreshing()
    }

    fn data(&self) -> Option<&T> {
        match self {
            Self::Ready {
                content: PanelContent::Ready(data),
                ..
            } => Some(data),
            _ => None,
        }
    }
}

/// Host-computed refresh availability. The view does not count down cooldowns
/// or schedule polling; the host supplies changes when its state changes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RefreshAvailability {
    pub available: bool,
    pub reason: Option<String>,
}

impl RefreshAvailability {
    pub fn available() -> Self {
        Self {
            available: true,
            reason: None,
        }
    }

    pub fn unavailable(reason: impl Into<String>) -> Self {
        Self {
            available: false,
            reason: Some(reason.into()),
        }
    }
}

impl Default for RefreshAvailability {
    fn default() -> Self {
        Self::available()
    }
}

struct PanelModel<T> {
    state: PanelState<T>,
    refresh: RefreshAvailability,
    /// `None` is a current/network observation; `Some` is an explicitly marked
    /// historical snapshot, including its original fetch/verification times.
    provenance: Option<PageProvenance>,
    cache_revalidation_failed: bool,
}

impl<T> PanelModel<T> {
    fn new() -> Self {
        Self {
            state: PanelState::Ready {
                content: PanelContent::Unavailable {
                    message: "The host has not supplied a result for this binding.".to_string(),
                },
                refreshing: false,
            },
            refresh: RefreshAvailability::default(),
            provenance: None,
            cache_revalidation_failed: false,
        }
    }

    fn set_cache_revalidation_failed(&mut self, failed: bool) {
        self.cache_revalidation_failed = failed;
        if failed && let PanelState::Ready { refreshing, .. } = &mut self.state {
            *refreshing = false;
        }
    }

    fn reset(&mut self) {
        self.state = PanelState::Ready {
            content: PanelContent::Unavailable {
                message: "The host has not supplied a result for this binding.".to_string(),
            },
            refreshing: false,
        };
        self.refresh = RefreshAvailability::default();
        self.provenance = None;
        self.cache_revalidation_failed = false;
    }
}

/// One panel's virtualized rows, selection and isolated scroll/focus state.
struct PanelView {
    scroll: ListState,
    motion: Motion<scroll::InsetListTarget>,
    bars: Bars,
    focus: FocusHandle,
    selected: Option<usize>,
    pending_reveal: Option<usize>,
    content_insets: scroll::ListInsets,
    clock: Instant,
    #[cfg(test)]
    pinned_clock: Option<u64>,
}

impl PanelView {
    fn new(cx: &mut Context<HomeView>) -> Self {
        let scroll = ListState::new(0, ListAlignment::Top, px(200.0));
        let content_insets = scroll::ListInsets::default();
        let motion = Motion::new(scroll::InsetListTarget::new(
            scroll.clone(),
            content_insets.clone(),
        ));
        Self {
            scroll,
            motion,
            bars: Bars::new(),
            focus: cx.focus_handle().tab_stop(true),
            selected: None,
            pending_reveal: None,
            content_insets,
            clock: Instant::now(),
            #[cfg(test)]
            pinned_clock: None,
        }
    }

    fn reset(&mut self, window: &mut Window, cx: &mut App) {
        scroll::cancel_region(&mut self.bars, &self.motion);
        if self.focus.contains_focused(window, cx) {
            window.blur(cx);
        }
        self.selected = None;
        self.pending_reveal = None;
        // Replacing the handle also drops native deferred reveal/drag state.
        // The new Motion wraps exactly the new list's real base handle.
        self.scroll = ListState::new(0, ListAlignment::Top, px(200.0));
        self.content_insets = scroll::ListInsets::default();
        self.motion = Motion::new(scroll::InsetListTarget::new(
            self.scroll.clone(),
            self.content_insets.clone(),
        ));
    }

    /// Publish a replacement page. A refresh follows surviving rows by GitHub ID,
    /// even when newer entries moved those rows down. A new binding starts clean.
    fn replace_rows<T: PartialEq>(
        &mut self,
        previous: Option<&[T]>,
        next: &[T],
        height_hint: Pixels,
        same_id: impl Fn(&T, &T) -> bool,
    ) {
        if previous == Some(next) {
            return; // Keep measured Feed heights and the exact viewport for an unchanged result.
        }
        let find = |ix: usize| {
            let old = previous?.get(ix)?;
            next.iter().position(|row| same_id(old, row))
        };
        let top = self.scroll.logical_scroll_top();
        let anchor = previous.filter(|rows| !rows.is_empty()).and_then(|rows| {
            if top.item_ix == rows.len() {
                return Some(gpui::ListOffset {
                    item_ix: next.len(),
                    offset_in_item: px(0.0),
                });
            }
            next.len()
                .checked_sub(1)
                .map(|last| match find(top.item_ix) {
                    Some(ix) => gpui::ListOffset { item_ix: ix, ..top },
                    None => gpui::ListOffset {
                        item_ix: top.item_ix.min(last),
                        offset_in_item: px(0.0),
                    },
                })
        });
        self.selected = self.selected.and_then(find);
        self.pending_reveal = self.pending_reveal.and_then(find);
        self.motion.cancel();
        self.scroll
            .reset_with_uniform_height(next.len(), height_hint);
        if let Some(anchor) = anchor {
            self.scroll.scroll_to(anchor);
        }
    }

    fn now_ms(&self) -> u64 {
        #[cfg(test)]
        if let Some(ms) = self.pinned_clock {
            return ms;
        }
        self.clock.elapsed().as_millis() as u64
    }

    fn offset(&self) -> Point<Pixels> {
        self.motion.offset()
    }

    fn handles(&self) -> PanelHandles {
        PanelHandles {
            scroll: self.scroll.clone(),
            motion: self.motion.clone(),
            focus: self.focus.clone(),
            insets: self.content_insets.get(),
        }
    }

    fn reveal(&mut self, index: usize) {
        self.motion.cancel();
        self.pending_reveal = Some(index);
    }
}

/// Cloneable real handles for one panel, sampled once per frame.
struct PanelHandles {
    scroll: ListState,
    motion: Motion<scroll::InsetListTarget>,
    focus: FocusHandle,
    insets: scroll::ContentInsets,
}

/// A reusable two-column Home/Feed view. Construct one per page session and
/// call [`HomeView::bind`] whenever the account or page binding changes.
pub struct HomeView {
    binding: RequestBinding,
    generation: u64,
    home: PanelModel<HomeSearchOutcome>,
    feed: PanelModel<FeedOutcome>,
    home_view: PanelView,
    feed_view: PanelView,
    /// End-of-scroll append state for the Feed column. `None` means not loading
    /// and no pending failure; a failure is retryable and preserves the cursor.
    feed_append: FeedAppendState,
    /// Enriched repository descriptions, keyed by lowercase "owner/name".
    repo_descriptions: std::collections::HashMap<String, String>,
    on_action: Option<OnAction>,
    avatar_renderer: Option<AvatarRenderer>,
    last_action: Option<HomeAction>,
    now: SystemTime,
    fixed_now: bool,
    active: bool,
    shell_refresh: bool,
    time_task: Option<Task<()>>,
    _activation: Subscription,
    _visibility: Subscription,
}

/// End-of-scroll append state for the Feed column.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum FeedAppendState {
    #[default]
    Idle,
    Loading,
    Failed {
        /// The cursor to retry. Preserved so a refresh cannot lose continuation.
        page: u32,
    },
    NotCached {
        page: u32,
    },
}

impl HomeView {
    /// Starts an unrequested binding (no current data). The host must call
    /// [`HomeView::set_loading`] and then supply each result with the same
    /// binding and generation.
    pub fn new(
        binding: RequestBinding,
        generation: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            binding,
            generation,
            home: PanelModel::new(),
            feed: PanelModel::new(),
            home_view: PanelView::new(cx),
            feed_view: PanelView::new(cx),
            feed_append: FeedAppendState::Idle,
            repo_descriptions: std::collections::HashMap::new(),
            on_action: None,
            avatar_renderer: None,
            last_action: None,
            now: SystemTime::now(),
            fixed_now: false,
            active: true,
            shell_refresh: false,
            time_task: None,
            // Observers only cancel. A retained but unmounted view must not
            // restart its timer on window reactivation; startup belongs to render.
            _activation: cx.observe_window_activation(window, |view, window, cx| {
                if !window.is_window_active() {
                    view.cancel_activity();
                }
                cx.notify();
            }),
            _visibility: cx.observe_window_visibility(window, |view, visibility, _, cx| {
                if !visibility.is_visible() {
                    view.cancel_activity();
                }
                cx.notify();
            }),
        }
    }

    /// Inject a fixed wall clock for previews/tests. `None` resumes real time.
    pub fn set_now(&mut self, now: Option<SystemTime>, cx: &mut Context<Self>) {
        self.fixed_now = now.is_some();
        self.now = now.unwrap_or_else(SystemTime::now);
        self.time_task = None;
        cx.notify();
    }

    /// A retained page's host calls this when switching tabs. No elapsed-time
    /// timer or scroll animation runs for an inactive page.
    pub(crate) fn use_shell_refresh(&mut self) {
        self.shell_refresh = true;
    }

    pub fn set_active(&mut self, active: bool, cx: &mut Context<Self>) {
        self.active = active;
        if !active {
            self.cancel_activity();
        }
        cx.notify();
    }

    /// Whether this page is the tab the shell currently shows.
    pub fn is_active(&self) -> bool {
        self.active
    }

    /// Whether `identity` still addresses a row of the current Home snapshot.
    ///
    /// A host uses this to drop an action that was emitted from a snapshot the page has since
    /// replaced (rebind, refresh, account switch), so a stale row cannot navigate.
    pub fn has_work_item(&self, identity: &WorkItemIdentity) -> bool {
        self.home.state.data().is_some_and(|outcome| {
            outcome.items.iter().any(|item| {
                item.id == identity.id
                    && item.kind == identity.kind
                    && item.number == identity.number
                    && item
                        .repository
                        .owner
                        .eq_ignore_ascii_case(&identity.repository.owner)
                    && item
                        .repository
                        .name
                        .eq_ignore_ascii_case(&identity.repository.name)
            })
        })
    }

    fn cancel_activity(&mut self) {
        self.time_task = None;
        for panel in [&mut self.home_view, &mut self.feed_view] {
            scroll::cancel_region(&mut panel.bars, &panel.motion);
        }
    }

    fn sync_time_task(&mut self, window: &Window, cx: &mut Context<Self>) {
        if !self.active || !window.is_window_active() || !window.is_visible() {
            self.cancel_activity();
            return;
        }
        if self.fixed_now || self.item_count(Column::Home) + self.item_count(Column::Feed) == 0 {
            self.time_task = None;
            return;
        }
        if self.time_task.is_none()
            && self.item_count(Column::Home) + self.item_count(Column::Feed) > 0
        {
            self.now = SystemTime::now();
            self.time_task = Some(cx.spawn(async |this, cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_secs(30))
                        .await;
                    if this
                        .update(cx, |view, cx| {
                            view.now = SystemTime::now();
                            cx.notify();
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            }));
        }
    }

    /// Clears both columns and all selection/focus/scroll state before a new
    /// binding can receive input. Even A→B→A never revives an old response.
    pub fn bind(
        &mut self,
        binding: RequestBinding,
        generation: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.binding = binding;
        self.generation = generation;
        self.cancel_activity();
        self.home.reset();
        self.feed.reset();
        self.home_view.reset(window, cx);
        self.feed_view.reset(window, cx);
        self.feed_append = FeedAppendState::Idle;
        self.repo_descriptions.clear();
        self.last_action = None;
        cx.notify();
    }

    pub fn binding(&self) -> &RequestBinding {
        &self.binding
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn home_state(&self) -> &PanelState<HomeSearchOutcome> {
        &self.home.state
    }

    pub fn feed_state(&self) -> &PanelState<FeedOutcome> {
        &self.feed.state
    }

    pub fn selected(&self, column: Column) -> Option<usize> {
        match column {
            Column::Home => self.home_view.selected,
            Column::Feed => self.feed_view.selected,
        }
    }

    pub fn offset(&self, column: Column) -> Point<Pixels> {
        match column {
            Column::Home => self.home_view.offset(),
            Column::Feed => self.feed_view.offset(),
        }
    }

    pub fn feed_append_state(&self) -> &FeedAppendState {
        &self.feed_append
    }

    pub fn provenance(&self, column: Column) -> Option<&PageProvenance> {
        match column {
            Column::Home => self.home.provenance.as_ref(),
            Column::Feed => self.feed.provenance.as_ref(),
        }
    }

    /// A historical page whose next source page was never cached remains
    /// readable, but must not pretend that the timeline ended or offer a retry
    /// which can only repeat the same cache miss.
    pub fn feed_page_not_cached(
        &mut self,
        binding: &RequestBinding,
        generation: u64,
        page: u32,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.accepts(binding, generation) {
            return false;
        }
        self.feed_append = FeedAppendState::NotCached { page };
        cx.notify();
        true
    }

    /// Enriches multiple repository descriptions at once, guarded by the active
    /// request binding and generation.
    pub fn set_repository_descriptions(
        &mut self,
        binding: &RequestBinding,
        generation: u64,
        descriptions: std::collections::HashMap<String, String>,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.accepts(binding, generation) {
            return false;
        }
        for (key, desc) in descriptions {
            let key = key.trim().to_ascii_lowercase();
            if !desc.trim().is_empty() {
                self.repo_descriptions.insert(key, desc);
            }
        }
        cx.notify();
        true
    }

    /// A replacement Feed read starts a new description generation too.
    pub fn clear_repository_descriptions(&mut self, cx: &mut Context<Self>) {
        self.repo_descriptions.clear();
        cx.notify();
    }

    /// Enriches or clears a single repository description, guarded by the active
    /// request binding and generation.
    pub fn set_repository_description(
        &mut self,
        binding: &RequestBinding,
        generation: u64,
        repo: &str,
        description: Option<String>,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.accepts(binding, generation) {
            return false;
        }
        let key = repo.trim().to_ascii_lowercase();
        if let Some(desc) = description.filter(|d| !d.trim().is_empty()) {
            self.repo_descriptions.insert(key, desc);
        } else {
            self.repo_descriptions.remove(&key);
        }
        cx.notify();
        true
    }

    pub fn on_action(&mut self, handler: OnAction) {
        self.on_action = Some(handler);
    }

    pub fn set_avatar_renderer(&mut self, renderer: AvatarRenderer) {
        self.avatar_renderer = Some(renderer);
    }

    /// The last emitted action, useful for a host status line and preview.
    pub fn last_action(&self) -> Option<&HomeAction> {
        self.last_action.as_ref()
    }

    fn accepts(&self, binding: &RequestBinding, generation: u64) -> bool {
        binding == &self.binding && generation == self.generation
    }

    pub fn work_item_action(&self, index: usize) -> Option<HomeAction> {
        let item: &HomeItem = self.home.state.data()?.items.get(index)?;
        Some(HomeAction::ActivateWorkItem(WorkItemIdentity {
            id: item.id,
            kind: item.kind,
            number: item.number,
            repository: RepositoryIdentity {
                id: None,
                owner: item.repository.owner.clone(),
                name: item.repository.name.clone(),
            },
        }))
    }

    pub(crate) fn set_cache_revalidation_failed(
        &mut self,
        column: Column,
        failed: bool,
        cx: &mut Context<Self>,
    ) {
        match column {
            Column::Home => self.home.set_cache_revalidation_failed(failed),
            Column::Feed => self.feed.set_cache_revalidation_failed(failed),
        }
        cx.notify();
    }

    fn mark_refreshing(&mut self, column: Column, in_progress: bool) {
        match column {
            Column::Home => set_panel_refreshing(&mut self.home.state, in_progress),
            Column::Feed => set_panel_refreshing(&mut self.feed.state, in_progress),
        }
    }

    /// Marks one column as refreshing in place without disturbing its displayed snapshot, scroll
    /// offset or selection. Used by the Shell active-page refresh coordinator so column headers
    /// stay in sync with the top-level toolbar spinner.
    pub fn set_refreshing(
        &mut self,
        column: Column,
        binding: &RequestBinding,
        generation: u64,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.accepts(binding, generation) {
            return false;
        }
        self.mark_refreshing(column, true);
        cx.notify();
        true
    }

    pub(crate) fn finish_refresh(&mut self, column: Column, cx: &mut Context<Self>) {
        self.mark_refreshing(column, false);
        cx.notify();
    }

    /// Starts loading one column without disturbing the other. A host normally
    /// calls this before its first read; refreshing an existing snapshot can be
    /// left to the refresh action itself.
    pub fn set_loading(
        &mut self,
        column: Column,
        binding: &RequestBinding,
        generation: u64,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.accepts(binding, generation) {
            return false;
        }
        match column {
            Column::Home => {
                self.home.state.loading();
                self.home_view.selected = None;
            }
            Column::Feed => {
                self.feed.state.loading();
                self.feed_view.selected = None;
            }
        }
        cx.notify();
        true
    }

    /// Applies a typed result only if it belongs to the current binding and
    /// generation. During a refresh, retain the selection only if its item still exists.
    ///
    /// Non-open entries are dropped here as well as in the adapter. The adapter
    /// already asks GitHub for `is:open`, so this is a defense for fixtures,
    /// retained/partial snapshots and any future non-conforming data path: a
    /// closed, merged or unknown state must never become a visible row, a
    /// keyboard selection index or an activation target.
    pub fn apply_home(
        &mut self,
        binding: &RequestBinding,
        generation: u64,
        outcome: HomeSearchOutcome,
        cx: &mut Context<Self>,
    ) -> bool {
        self.apply_home_internal(binding, generation, outcome, None, cx)
    }

    pub fn apply_home_snapshot(
        &mut self,
        binding: &RequestBinding,
        generation: u64,
        snapshot: SnapshotPresentation<HomeSearchOutcome>,
        cx: &mut Context<Self>,
    ) -> bool {
        self.apply_home_internal(
            binding,
            generation,
            snapshot.outcome,
            Some(snapshot.provenance),
            cx,
        )
    }

    fn apply_home_internal(
        &mut self,
        binding: &RequestBinding,
        generation: u64,
        mut outcome: HomeSearchOutcome,
        provenance: Option<PageProvenance>,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.accepts(binding, generation) {
            return false;
        }
        outcome.items.retain(HomeItem::is_open);
        self.home_view.replace_rows(
            self.home
                .state
                .data()
                .filter(|_| self.home.state.refreshing())
                .map(|old| old.items.as_slice()),
            &outcome.items,
            px(rows::HOME_ROW_HEIGHT),
            |old, new| old.id == new.id,
        );
        self.home.state = PanelState::Ready {
            content: PanelContent::Ready(outcome),
            refreshing: false,
        };
        self.home.provenance = provenance;
        cx.notify();
        true
    }

    pub fn apply_feed(
        &mut self,
        binding: &RequestBinding,
        generation: u64,
        outcome: FeedOutcome,
        cx: &mut Context<Self>,
    ) -> bool {
        self.apply_feed_internal(binding, generation, outcome, None, cx)
    }

    pub fn apply_feed_snapshot(
        &mut self,
        binding: &RequestBinding,
        generation: u64,
        snapshot: SnapshotPresentation<FeedOutcome>,
        cx: &mut Context<Self>,
    ) -> bool {
        self.apply_feed_internal(
            binding,
            generation,
            snapshot.outcome,
            Some(snapshot.provenance),
            cx,
        )
    }

    fn apply_feed_internal(
        &mut self,
        binding: &RequestBinding,
        generation: u64,
        outcome: FeedOutcome,
        provenance: Option<PageProvenance>,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.accepts(binding, generation) {
            return false;
        }
        // The host applies the product policy (retained activity kinds, resolved
        // contribution author, followed-account membership) before publishing, so
        // this view never re-derives membership from a display string. Row count,
        // keyboard selection and activation indices all refer to the visible
        // activity list.
        self.feed_view.replace_rows(
            self.feed
                .state
                .data()
                .filter(|_| self.feed.state.refreshing())
                .map(|old| old.activities.as_slice()),
            &outcome.activities,
            px(180.0),
            |old, new| old.event.id == new.event.id,
        );
        self.feed.state = PanelState::Ready {
            content: PanelContent::Ready(outcome),
            refreshing: false,
        };
        self.feed.provenance = provenance;
        self.feed_append = FeedAppendState::Idle;
        cx.notify();
        true
    }

    /// Appends one policy-applied page to the retained Feed without resetting
    /// scroll or selection. The caller passes a merged outcome (retained + new
    /// activities) so the list grows in place; the host reports append failure
    /// separately via [`Self::feed_append_failed`].
    pub fn apply_feed_page(
        &mut self,
        binding: &RequestBinding,
        generation: u64,
        outcome: FeedOutcome,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.accepts(binding, generation) {
            return false;
        }
        // Keep the scroll anchor: insert only the newly appended rows at the tail
        // (`splice(old..old, new_count)`), so GPUI preserves the existing items and
        // their anchor. Replacing the whole range would reset the anchor to the
        // start and jump the viewport to the first activity.
        let old_count = self.item_count(Column::Feed);
        if outcome.activities.len() > old_count {
            self.feed_view
                .scroll
                .splice(old_count..old_count, outcome.activities.len() - old_count);
        }
        self.feed.state = PanelState::Ready {
            content: PanelContent::Ready(outcome),
            refreshing: self.feed.state.refreshing(),
        };
        self.feed_append = FeedAppendState::Idle;
        cx.notify();
        true
    }

    /// Marks an append request in flight so repeated end-of-scroll notifications
    /// cannot duplicate it. The host calls this when it begins a load-more.
    pub fn feed_append_loading(
        &mut self,
        binding: &RequestBinding,
        generation: u64,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.accepts(binding, generation) {
            return false;
        }
        self.feed_append = FeedAppendState::Loading;
        cx.notify();
        true
    }

    /// Settles the loading indicator when a replacement read invalidates the append.
    pub(crate) fn feed_append_cancelled(
        &mut self,
        binding: &RequestBinding,
        generation: u64,
        cx: &mut Context<Self>,
    ) {
        if self.accepts(binding, generation) && self.feed_append == FeedAppendState::Loading {
            self.feed_append = FeedAppendState::Idle;
            cx.notify();
        }
    }

    /// Records a retryable append failure while keeping the visible list intact.
    pub fn feed_append_failed(
        &mut self,
        binding: &RequestBinding,
        generation: u64,
        page: u32,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.accepts(binding, generation) {
            return false;
        }
        self.feed_append = FeedAppendState::Failed { page };
        cx.notify();
        true
    }

    /// Whether a settled Feed has a next page and no append is in flight.
    pub fn feed_can_load_more(&self) -> bool {
        !self.feed.state.is_busy()
            && matches!(self.feed_append, FeedAppendState::Idle)
            && self
                .feed
                .state
                .data()
                .and_then(|outcome| outcome.next_page)
                .is_some()
    }

    pub fn apply_error(
        &mut self,
        column: Column,
        binding: &RequestBinding,
        generation: u64,
        error: HomeError,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.accepts(binding, generation) {
            return false;
        }
        match column {
            Column::Home => {
                self.home.state = PanelState::Ready {
                    content: PanelContent::Error(error),
                    refreshing: false,
                }
            }
            Column::Feed => {
                self.feed.state = PanelState::Ready {
                    content: PanelContent::Error(error),
                    refreshing: false,
                }
            }
        }
        match column {
            Column::Home => self.home_view.selected = None,
            Column::Feed => self.feed_view.selected = None,
        }
        cx.notify();
        true
    }

    pub fn set_unavailable(
        &mut self,
        column: Column,
        binding: &RequestBinding,
        generation: u64,
        message: impl Into<String>,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.accepts(binding, generation) {
            return false;
        }
        let message = message.into();
        match column {
            Column::Home => {
                self.home.state = PanelState::Ready {
                    content: PanelContent::Unavailable { message },
                    refreshing: false,
                }
            }
            Column::Feed => {
                self.feed.state = PanelState::Ready {
                    content: PanelContent::Unavailable { message },
                    refreshing: false,
                }
            }
        }
        match column {
            Column::Home => self.home_view.selected = None,
            Column::Feed => self.feed_view.selected = None,
        }
        cx.notify();
        true
    }

    /// Host-provided cooldown, in-flight, rate-limit or polling availability.
    pub fn set_refresh_availability(
        &mut self,
        column: Column,
        binding: &RequestBinding,
        generation: u64,
        availability: RefreshAvailability,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.accepts(binding, generation) {
            return false;
        }
        match column {
            Column::Home => self.home.refresh = availability,
            Column::Feed => self.feed.refresh = availability,
        }
        cx.notify();
        true
    }

    fn panel_mut(&mut self, column: Column) -> &mut PanelView {
        match column {
            Column::Home => &mut self.home_view,
            Column::Feed => &mut self.feed_view,
        }
    }

    fn item_count(&self, column: Column) -> usize {
        match column {
            Column::Home => self
                .home
                .state
                .data()
                .map_or(0, |outcome| outcome.items.len()),
            Column::Feed => self
                .feed
                .state
                .data()
                .map_or(0, |outcome| outcome.activities.len()),
        }
    }

    #[cfg(test)]
    pub(crate) fn feed_refresh_available(&self) -> bool {
        !self.feed.state.is_busy() && self.feed.refresh.available
    }

    fn can_refresh(&self, column: Column) -> bool {
        match column {
            Column::Home => self.home.refresh.available && !self.home.state.is_busy(),
            Column::Feed => self.feed.refresh.available && !self.feed.state.is_busy(),
        }
    }

    /// Emits one load-more request when the Feed list is near its end, there is a
    /// validated next source page and no append is already in flight. The caller
    /// marks the request loading, so repeated notifications cannot duplicate it.
    pub fn request_more_feed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.feed_can_load_more() {
            return;
        }
        // Prefetch near the end, or when the content does not fill the viewport (so a
        // filtered-empty or short first page is never stranded and unreachable).
        if !self.feed_needs_more() {
            return;
        }
        self.feed_append = FeedAppendState::Loading;
        self.emit(
            HomeAction::LoadMoreFeed(RefreshRequest {
                column: Column::Feed,
                binding: self.binding.clone(),
                generation: self.generation,
            }),
            window,
            cx,
        );
    }

    /// Prefetch when one of the last three cards enters the viewport. Use actual
    /// row bounds: a virtual list's unmeasured rows contribute no scroll height,
    /// so its scrollbar extent alone can mistake a tall list for a short one.
    fn feed_needs_more(&self) -> bool {
        // A fully filtered page has no list to lay out at all.
        if self.item_count(Column::Feed) == 0 {
            return true;
        }
        let scroll = &self.feed_view.scroll;
        let viewport = scroll.viewport_bounds();
        if viewport.size.height <= px(0.0) {
            return false;
        }
        // The anchor may already have scrolled above the viewport.
        let tail = self.item_count(Column::Feed).saturating_sub(3);
        scroll.logical_scroll_top().item_ix >= tail
            || scroll
                .bounds_for_item(tail)
                .is_some_and(|row| row.top() <= viewport.bottom())
    }

    fn emit(&mut self, action: HomeAction, window: &mut Window, cx: &mut Context<Self>) {
        self.last_action = Some(action.clone());
        if let Some(handler) = self.on_action.clone() {
            handler(action, window, cx);
        }
        cx.notify();
    }

    /// Public for deterministic host/preview tests; pointer and keyboard paths
    /// call this same method exactly once per activation.
    pub fn refresh(&mut self, column: Column, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_refresh(column) {
            return;
        }
        self.mark_refreshing(column, true);
        self.emit(
            HomeAction::Refresh(RefreshRequest {
                column,
                binding: self.binding.clone(),
                generation: self.generation,
            }),
            window,
            cx,
        );
    }

    pub fn select(
        &mut self,
        column: Column,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if index >= self.item_count(column) {
            return;
        }
        let panel = self.panel_mut(column);
        panel.selected = Some(index);
        panel.focus.focus(window, cx);
        panel.reveal(index);
        cx.notify();
    }

    fn move_selection(
        &mut self,
        column: Column,
        delta: isize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let count = self.item_count(column);
        if count == 0 {
            return;
        }
        let current = self.selected(column);
        let next = match (current, delta) {
            (None, d) if d >= 0 => 0,
            (None, _) => count - 1,
            (Some(index), d) => (index as isize)
                .saturating_add(d)
                .clamp(0, count as isize - 1) as usize,
        };
        self.select(column, next, window, cx);
    }

    fn feed_action(&self, index: usize) -> Option<HomeAction> {
        let activity = self.feed.state.data()?.activities.get(index)?;
        // A merged contribution that addresses a usable Githux pull request opens it, so the
        // list-level keyboard activation and the card's own title/icon/Read more agree. Cards that
        // do not address a workspace resource keep the plain event activation.
        if let Some(target) = &activity.pull_request
            && let Some(action) = rows::feed_pull_request_action(&activity.event, target.number)
        {
            return Some(action);
        }
        let event = &activity.event;
        let (owner, name) = event
            .repository
            .name
            .split_once('/')
            .map_or(("", event.repository.name.as_str()), |(owner, name)| {
                (owner, name)
            });
        Some(HomeAction::ActivateFeed(FeedIdentity {
            id: event.id.clone(),
            event_type: event.event_type.clone(),
            repository: RepositoryIdentity {
                id: Some(event.repository.id),
                owner: owner.to_string(),
                name: name.to_string(),
            },
        }))
    }

    fn activate(
        &mut self,
        column: Column,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let action = match column {
            Column::Home => self.work_item_action(index),
            Column::Feed => self.feed_action(index),
        };
        if let Some(action) = action {
            self.emit(action, window, cx);
        }
    }

    pub fn open_repository(
        &mut self,
        repository: RepositoryIdentity,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.emit(HomeAction::Repository(repository), window, cx);
    }

    pub fn open_profile(
        &mut self,
        profile: ProfileIdentity,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.emit(HomeAction::Profile(profile), window, cx);
    }

    fn key_down(
        &mut self,
        column: Column,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.panel_mut(column).focus.is_focused(window) {
            return;
        }
        if event.keystroke.modifiers.secondary(cx)
            || event.keystroke.modifiers.alt
            || event.keystroke.modifiers.control
        {
            return;
        }
        match event.keystroke.key.as_str() {
            "down" => self.move_selection(column, 1, window, cx),
            "up" => self.move_selection(column, -1, window, cx),
            "home" => {
                if self.item_count(column) > 0 {
                    self.select(column, 0, window, cx);
                }
            }
            "end" => {
                let count = self.item_count(column);
                if count > 0 {
                    self.select(column, count - 1, window, cx);
                }
            }
            "enter" | "space" => {
                if let Some(index) = self.selected(column) {
                    self.activate(column, index, window, cx);
                }
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    #[cfg(test)]
    fn show_scrollbar(&mut self, column: Column) {
        self.panel_mut(column).bars.snap(true);
    }
}

impl Focusable for HomeView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.home_view.focus.clone()
    }
}

impl Render for HomeView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_time_task(window, cx);
        let (colors, body_size) = {
            let theme = cx.theme();
            (theme.colors.clone(), theme.text_size(TextSize::Sm))
        };
        for panel in [&mut self.home_view, &mut self.feed_view] {
            let animating = panel.motion.tick(Instant::now(), cx.reduce_motion());
            if animating {
                window.request_animation_frame();
            }
            if let Some(index) = panel.pending_reveal.take() {
                panel.scroll.scroll_to(gpui::ListOffset {
                    item_ix: index,
                    offset_in_item: px(0.0),
                });
            }
        }
        for (column, panel) in [
            (Column::Home, &mut self.home_view),
            (Column::Feed, &mut self.feed_view),
        ] {
            if panel.bars.dragging().is_some() && !cx.has_active_drag() {
                panel
                    .bars
                    .settle(&panel.motion, panel.now_ms(), cx.reduce_motion());
            }
            if panel.bars.is_animating() {
                window.request_animation_frame();
            }
            let _ = column;
        }

        // Feed end-of-scroll: emit at most one load-more per append; the host
        // re-validates binding/generation before starting any read. Rendering,
        // resize and repeated scroll callbacks all funnel through this single
        // in-flight guard. An empty/short first page continues automatically so
        // a filtered middle page cannot strand the Feed.
        if self.feed_append == FeedAppendState::Idle
            && self.feed_can_load_more()
            && self.feed_needs_more()
        {
            self.request_more_feed(window, cx);
        }

        let narrow = window.viewport_size().width < px(760.0);
        let home_opacity = self.home_view.bars.opacity(self.home_view.now_ms());
        let feed_opacity = self.feed_view.bars.opacity(self.feed_view.now_ms());
        let home_count = self.item_count(Column::Home);
        let feed_count = self.item_count(Column::Feed);
        let end_gap = px(crate::ui::page_layout::PAGE_BOTTOM);
        let home_insets = scroll::ContentInsets::new(px(8.0), end_gap);
        let feed_insets = scroll::ContentInsets::new(
            px(8.0),
            if matches!(self.feed_append, FeedAppendState::Idle) {
                end_gap
            } else {
                px(0.0)
            },
        );
        home_insets.sync(
            &self.home_view.scroll,
            home_count,
            &mut self.home_view.content_insets,
        );
        feed_insets.sync(
            &self.feed_view.scroll,
            feed_count,
            &mut self.feed_view.content_insets,
        );
        let home_handles = self.home_view.handles();
        let feed_handles = self.feed_view.handles();
        let feed_append_binding = self.binding.clone();
        let feed_append_generation = self.generation;
        let feed_append_state = self.feed_append.clone();
        let header_state = (self.shell_refresh, self.now);
        let home = render_panel(
            Column::Home,
            &self.home,
            home_opacity,
            &home_handles,
            header_state,
            cx,
        );
        let feed = render_panel_with(
            Column::Feed,
            &self.feed,
            feed_opacity,
            &feed_handles,
            Some(&feed_append_state),
            feed_append_binding,
            feed_append_generation,
            header_state,
            cx,
        );
        let columns = div()
            .debug_selector(|| "home-columns".to_string())
            .flex()
            .flex_1()
            .min_h_0()
            .w_full()
            .min_w_0()
            .map(|columns| {
                if narrow {
                    columns.flex_col().gap_4().children([home, feed])
                } else {
                    columns.flex_row().gap_8().children([home, feed])
                }
            });

        div()
            .debug_selector(|| "home-view".to_string())
            .flex()
            .flex_col()
            .size_full()
            .min_w_0()
            .min_h_0()
            .relative()
            .px_4()
            .pt_4()
            .bg(surface::page(&colors))
            .text_size(body_size)
            .text_color(colors.fg)
            .child(columns)
            .child(visible_lifetime(cx))
    }
}

fn render_panel<T: PanelRows + 'static>(
    column: Column,
    model: &PanelModel<T>,
    opacity: f32,
    handles: &PanelHandles,
    header_state: (bool, SystemTime),
    cx: &mut Context<HomeView>,
) -> AnyElement {
    render_panel_with(
        column,
        model,
        opacity,
        handles,
        None,
        RequestBinding::new(""),
        0,
        header_state,
        cx,
    )
}

#[allow(clippy::too_many_arguments)]
fn render_panel_with<T: PanelRows + 'static>(
    column: Column,
    model: &PanelModel<T>,
    opacity: f32,
    handles: &PanelHandles,
    append_state: Option<&FeedAppendState>,
    append_binding: RequestBinding,
    append_generation: u64,
    (shell_refresh, now): (bool, SystemTime),
    cx: &mut Context<HomeView>,
) -> AnyElement {
    let (heading_size, side, icon_size) = {
        let theme = cx.theme();
        (
            theme.text_size(TextSize::Lg),
            theme.control_height(ControlSize::Sm),
            IconSize::Sm,
        )
    };
    let title = match column {
        Column::Home => "Home",
        Column::Feed => "Feed",
    };
    let body = panel_body_with(
        column,
        model,
        opacity,
        handles,
        append_state,
        append_binding,
        append_generation,
        cx,
    );
    let busy = model.state.is_busy();
    let view = cx.entity();
    let historical = model
        .provenance
        .as_ref()
        .filter(|_| model.cache_revalidation_failed && !busy && model.state.data().is_some())
        .map(|provenance| {
            crate::ui::compact_status::cached(
                format!("{}-historical", column_name(column)),
                crate::ui::relative_time::snapshot_time(
                    provenance.verified_at_ms.max(provenance.fetched_at_ms),
                    now,
                ),
                cx,
            )
        });
    let failure = match &model.state {
        PanelState::Ready {
            content: PanelContent::Error(error),
            ..
        } => Some(presentation::error_message(error)),
        PanelState::Ready {
            content: PanelContent::Unavailable { message },
            ..
        } if model.refresh.available => Some(message.clone()),
        _ if historical.is_some() => Some("Refresh failed. Showing cached content.".into()),
        _ => None,
    };
    let retry = failure.map(|reason| {
        let panel = view.downgrade();
        crate::ui::compact_status::retry(
            format!("{}-retry", column_name(column)),
            title,
            reason,
            !model.refresh.available,
            move |window, cx| {
                let _ = panel.update(cx, |view, cx| view.refresh(column, window, cx));
            },
        )
    });
    let disabled = !model.refresh.available || busy;
    let tooltip = if busy {
        format!("Refreshing {title}")
    } else if let Some(reason) = model
        .refresh
        .reason
        .as_ref()
        .filter(|_| !model.refresh.available)
    {
        format!("Refresh {title}: {reason}")
    } else {
        format!("Refresh {title}")
    };
    let panel = cx.entity().downgrade();
    let control = if busy {
        div()
            .id(format!("{}-refresh-busy", column_name(column)))
            .debug_selector(move || format!("{}-refresh-spinner", column_name(column)))
            .role(gpui::Role::ProgressIndicator)
            .aria_label(tooltip.clone())
            .tooltip(ui_tooltip(tooltip))
            .flex()
            .items_center()
            .justify_center()
            .size(side)
            .child(Spinner::new(format!("{}-spinner", column_name(column))).size(icon_size))
            .into_any_element()
    } else {
        // The wrapper is exactly the button's slot; the tip itself must set the UI family because
        // GPUI prepaints it as a separate root (Ely's own `IconButton` tip would use the default
        // system face).
        div()
            .id(format!("{}-refresh-slot", column_name(column)))
            .flex_none()
            .tooltip(ui_tooltip(tooltip.clone()))
            .child(
                IconButton::new(
                    format!("{}-refresh", column_name(column)),
                    IconName::RotateCw,
                )
                .size(ControlSize::Sm)
                .disabled(disabled)
                .on_click(move |_, window, cx| {
                    let _ = panel.update(cx, |view, cx| view.refresh(column, window, cx));
                }),
            )
            .into_any_element()
    };
    div()
        .debug_selector(move || format!("{}-panel", column_name(column)))
        .flex()
        .flex_col()
        .flex_1()
        .flex_basis(px(0.0))
        .min_w_0()
        .min_h_0()
        .overflow_hidden()
        .child(
            div()
                .debug_selector(move || format!("{}-header", column_name(column)))
                .flex_none()
                .flex()
                .items_center()
                .gap_2()
                .h(px(40.0))
                .px_2()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(heading_size)
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(title),
                )
                .children(historical)
                .when(
                    !shell_refresh || (busy && model.state.data().is_some()),
                    |header| {
                        header.child(
                            div()
                                .debug_selector(move || {
                                    format!("{}-refresh-slot", column_name(column))
                                })
                                .flex_none()
                                .size(side)
                                .child(control),
                        )
                    },
                )
                .when(shell_refresh, |header| header.children(retry)),
        )
        .child(body)
        .into_any_element()
}

trait PanelRows {
    fn len(&self) -> usize;
    fn summary(&self) -> presentation::Summary;
    fn row(
        view: &HomeView,
        index: usize,
        window: &mut Window,
        cx: &mut Context<HomeView>,
    ) -> AnyElement;
}

impl PanelRows for HomeSearchOutcome {
    fn len(&self) -> usize {
        self.items.len()
    }

    fn summary(&self) -> presentation::Summary {
        home_summary(self)
    }

    fn row(
        view: &HomeView,
        index: usize,
        _window: &mut Window,
        cx: &mut Context<HomeView>,
    ) -> AnyElement {
        let item = view.home.state.data().unwrap().items[index].clone();
        home_row(
            &item,
            index,
            view.home_view.selected == Some(index),
            view.now,
            cx,
        )
    }
}

impl PanelRows for FeedOutcome {
    fn len(&self) -> usize {
        self.activities.len()
    }

    fn summary(&self) -> presentation::Summary {
        presentation::feed_summary(self)
    }

    fn row(
        view: &HomeView,
        index: usize,
        _window: &mut Window,
        cx: &mut Context<HomeView>,
    ) -> AnyElement {
        let activity = view.feed.state.data().unwrap().activities[index].clone();
        // Repository description comes from the activity or the host-enriched map.
        let repo_key = activity.event.repository.name.trim().to_ascii_lowercase();
        let repo_desc = activity
            .repository_description
            .as_deref()
            .or_else(|| view.repo_descriptions.get(&repo_key).map(String::as_str));
        // The avatar belongs to the credited subject, which for a merged pull
        // request is the author, not the merging actor.
        feed_row(
            &activity,
            index,
            view.feed_view.selected == Some(index),
            view.now,
            view.avatar_renderer
                .as_ref()
                .and_then(|render| render(&activity.subject, index, cx)),
            repo_desc,
            cx,
        )
    }
}

fn panel_body<T: PanelRows + 'static>(
    column: Column,
    model: &PanelModel<T>,
    opacity: f32,
    handles: &PanelHandles,
    cx: &mut Context<HomeView>,
) -> AnyElement {
    panel_body_with(
        column,
        model,
        opacity,
        handles,
        None,
        RequestBinding::new(""),
        0,
        cx,
    )
}

#[allow(clippy::too_many_arguments)]
fn panel_body_with<T: PanelRows + 'static>(
    column: Column,
    model: &PanelModel<T>,
    opacity: f32,
    handles: &PanelHandles,
    append_state: Option<&FeedAppendState>,
    append_binding: RequestBinding,
    append_generation: u64,
    cx: &mut Context<HomeView>,
) -> AnyElement {
    let theme = cx.theme();
    let colors = theme.colors.clone();
    let tiny = theme.text_size(TextSize::Xs);
    // A hard failure keeps its reason available without taking over the column.
    if let PanelState::Ready {
        content: PanelContent::Error(error),
        ..
    } = &model.state
    {
        let reason = presentation::error_message(error);
        return div()
            .debug_selector(move || format!("{}-status", column_name(column)))
            .flex_1()
            .min_h_0()
            .flex()
            .items_center()
            .justify_center()
            .p_5()
            .text_center()
            .child(crate::ui::compact_status::failed(
                format!("{}-error-mark", column_name(column)),
                "This column could not be loaded",
                reason,
                None::<fn(&mut gpui::Window, &mut gpui::App)>,
                None,
                cx,
            ))
            .into_any_element();
    }
    let status = match &model.state {
        PanelState::Loading => Some((
            None,
            colors.fg_subtle,
            None,
            crate::ui::compact_status::loading(
                format!("{}-loading-mark", column_name(column)),
                "Loading this column…",
                cx,
            ),
        )),
        PanelState::Ready {
            content: PanelContent::Unavailable { message },
            ..
        } => Some((
            Some("No current data."),
            colors.fg_subtle,
            Some(message.clone()),
            { crate::ui::compact_status::empty("No current data", cx) },
        )),
        PanelState::Ready {
            content: PanelContent::Ready(_),
            ..
        }
        | PanelState::Ready {
            content: PanelContent::Error(_),
            ..
        } => None,
    };
    if let Some((title, color, detail, mark)) = status {
        return div()
            .debug_selector(move || format!("{}-status", column_name(column)))
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_2()
            .p_5()
            .text_center()
            .child(mark)
            .children(title.map(|title| div().text_color(color).child(title)))
            .children(detail.map(|detail| {
                div()
                    .text_size(tiny)
                    .text_color(colors.fg_subtle)
                    .child(detail)
            }))
            .into_any_element();
    }

    let Some(data) = model.state.data() else {
        unreachable!("all non-ready panel states returned above")
    };
    let empty = data.len() == 0;
    let summary = T::summary(data);
    let has_notice = summary.notice.is_some();
    let active_read =
        model.state.is_busy() || matches!(append_state, Some(FeedAppendState::Loading));
    let notice = summary.notice.filter(|_| !active_read).map(|reason| {
        let view = cx.weak_entity();
        let retry = (summary.retry && model.refresh.available).then_some(
            move |window: &mut Window, cx: &mut App| {
                let _ = view.update(cx, |view, cx| view.refresh(column, window, cx));
            },
        );
        let selector = format!("{}-partial", column_name(column));
        crate::ui::compact_status::failed(
            format!("{}-coverage", column_name(column)),
            match column {
                Column::Home => "Some matches may be missing",
                Column::Feed => "Some activity may be missing",
            },
            reason,
            retry,
            Some(&selector),
            cx,
        )
    });
    let list = list_rows::<T>(column, opacity, handles, data.len(), cx);
    let append_footer = if column == Column::Feed {
        let state = append_state.unwrap_or(&FeedAppendState::Idle);
        let footer = feed_append_footer(state, !active_read, append_binding, append_generation, cx);
        if matches!(state, FeedAppendState::Idle) {
            footer
        } else {
            div()
                .flex_none()
                .pb(px(crate::ui::page_layout::PAGE_BOTTOM))
                .child(footer)
                .into_any_element()
        }
    } else {
        div().into_any_element()
    };
    let empty_panel = div()
        .debug_selector(move || format!("{}-empty", column_name(column)))
        .flex_1()
        .min_h_0()
        .flex()
        .items_center()
        .justify_center()
        .p_5()
        .text_center()
        .text_color(colors.fg_subtle)
        .child(match (has_notice, column) {
            (true, Column::Home) => "No matches in the available results.",
            (true, Column::Feed) => "No activity in the available results.",
            (false, Column::Home) => "No open Issues or pull requests matched this search.",
            (false, Column::Feed) => {
                "No activities from accounts you follow in this Feed snapshot."
            }
        })
        .into_any_element();
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .min_w_0()
        .children(notice.map(|mark| div().flex().flex_none().px_2().pt_2().child(mark)))
        .child(if empty {
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .pt(handles.insets.top)
                .pb(handles.insets.bottom)
                .child(empty_panel)
                .into_any_element()
        } else {
            list
        })
        .child(append_footer)
        .into_any_element()
}

fn column_name(column: Column) -> &'static str {
    match column {
        Column::Home => "home",
        Column::Feed => "feed",
    }
}

/// Compact end-of-scroll append indicator for the Feed column. Loading is an
/// animated icon; a failed append keeps the visible list and shows a yellow
/// warning with click-to-retry, never a `Loading…`/`Load more` prose button.
fn feed_append_footer(
    state: &FeedAppendState,
    can_retry: bool,
    binding: RequestBinding,
    generation: u64,
    cx: &mut Context<HomeView>,
) -> AnyElement {
    match state {
        FeedAppendState::Idle => div().into_any_element(),
        FeedAppendState::Loading => div()
            .id("feed-append-loading")
            .debug_selector(|| "feed-append-loading".to_string())
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .py_2()
            .child(crate::ui::compact_status::loading(
                "feed-append-spinner",
                "Loading older activity…",
                cx,
            ))
            .into_any_element(),
        FeedAppendState::NotCached { page } => {
            let colors = cx.theme().colors.clone();
            div()
                .debug_selector(|| "feed-append-not-cached".to_string())
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .gap_1()
                .py_2()
                .text_color(colors.fg_subtle)
                .child(
                    Icon::new(IconName::CloudOff)
                        .size(IconSize::Xs)
                        .color(colors.fg_subtle),
                )
                .child(format!("Page {page} is not available offline."))
                .into_any_element()
        }
        FeedAppendState::Failed { page } => {
            let page = *page;
            let retry = can_retry.then(|| {
                let entity = cx.entity().downgrade();
                move |window: &mut Window, cx: &mut App| {
                    let _ = entity.update(cx, |view, cx| {
                        if view.feed.state.is_busy() || !view.accepts(&binding, generation) {
                            return;
                        }
                        // The host marks the retry loading when it claims the append slot.
                        view.emit(
                            HomeAction::LoadMoreFeed(RefreshRequest {
                                column: Column::Feed,
                                binding: binding.clone(),
                                generation,
                            }),
                            window,
                            cx,
                        );
                    });
                }
            });
            let detail = if can_retry {
                format!("Retry page {page}")
            } else {
                format!("Page {page}")
            };
            div()
                .id("feed-append-failed")
                .debug_selector(|| "feed-append-failed".to_string())
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .py_2()
                .child(crate::ui::compact_status::failed(
                    "feed-append-retry",
                    "Could not load older activity",
                    detail,
                    retry,
                    can_retry.then_some("feed-append-retry"),
                    cx,
                ))
                .into_any_element()
        }
    }
}

fn list_rows<T: PanelRows + 'static>(
    column: Column,
    opacity: f32,
    handles: &PanelHandles,
    count: usize,
    cx: &mut Context<HomeView>,
) -> AnyElement {
    let scroll = handles.scroll.clone();
    let motion = handles.motion.clone();
    let focus = handles.focus.clone();
    let insets = handles.insets;
    let list = gpui::list(
        scroll,
        cx.processor(move |view: &mut HomeView, index: usize, window, cx| {
            insets.item(index, count, T::row(view, index, window, cx))
        }),
    )
    .size_full()
    .pb(insets.bottom);
    let this = cx.entity().downgrade();
    let on_drag: scroll::OnDragging = Rc::new(move |axis, dragging, _window, cx| {
        let _ = this.update(cx, |view, cx| {
            let panel = view.panel_mut(column);
            panel.bars.drag(
                &panel.motion,
                axis,
                dragging,
                panel.now_ms(),
                cx.reduce_motion(),
            );
            cx.notify();
        });
    });
    let bar = scroll::Bar {
        target: &motion,
        id: scroll::BarId {
            owner: cx.entity_id(),
            name: match column {
                Column::Home => "home-scrollbar-y",
                Column::Feed => "feed-scrollbar-y",
            },
            axis: gpui::Axis::Vertical,
        },
        placement: scroll::Placement::overlay(1.5, scroll::LIST_BAR_LANE)
            .with_track_insets(insets.top, insets.bottom),
        style: scroll::Style::DEFAULT,
        opacity,
        on_drag,
    }
    .render(cx);
    div()
        .id(match column {
            Column::Home => "home-rows",
            Column::Feed => "feed-rows",
        })
        .debug_selector(move || format!("{}-rows", column_name(column)))
        .track_focus(&focus)
        .relative()
        .flex_1()
        .min_h_0()
        .min_w_0()
        .overflow_hidden()
        .child(
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .left_0()
                .right(px(scroll::LIST_BAR_LANE))
                .overflow_hidden()
                .debug_selector(move || format!("{}-list-viewport", column_name(column)))
                .child(list),
        )
        .when(column == Column::Feed, |container| {
            let owner = cx.entity().downgrade();
            container.child(
                gpui::canvas(
                    move |_, window, cx| {
                        let owner = owner.clone();
                        // The list has now measured this frame's visible rows.
                        // A short first page needs no unrelated timer/hover to
                        // continue; this check schedules no animation loop.
                        window.defer(cx, move |window, cx| {
                            let _ = owner.update(cx, |view, cx| {
                                view.request_more_feed(window, cx);
                            });
                        });
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_0(),
            )
        })
        .child(scroll::wheel_overlay_with(
            match column {
                Column::Home => "home-rows",
                Column::Feed => "feed-rows",
            },
            scroll::WheelAxes::Vertical,
            motion,
            Instant::now,
        ))
        .child(bar)
        .on_hover(cx.listener(move |view, hovered, _, cx| {
            let panel = view.panel_mut(column);
            if panel
                .bars
                .hover(*hovered, panel.now_ms(), cx.reduce_motion())
            {
                cx.notify();
            }
        }))
        .on_key_down(cx.listener(move |view, event: &KeyDownEvent, window, cx| {
            view.key_down(column, event, window, cx);
        }))
        .into_any_element()
}

// Keyed state is released when a retained page leaves the rendered tree.
// That cancels its one timer even if the host keeps the entity alive.
fn visible_lifetime(cx: &Context<HomeView>) -> AnyElement {
    let owner = cx.entity().downgrade();
    let key = format!("home-visible-lifetime-{}", cx.entity_id().as_u64());
    gpui::canvas(
        move |_, window, cx| {
            let owner = owner.clone();
            window.use_keyed_state(key.clone(), cx, move |_, lease| {
                lease
                    .on_release(move |_, cx| {
                        let _ = owner.update(cx, |view, _| view.cancel_activity());
                    })
                    .detach();
            });
        },
        |_, _, _, _| {},
    )
    // Keep the render lease alive without adding a flex item or a gap below
    // the two viewports. The canvas remains part of every rendered frame.
    .absolute()
    .top_0()
    .left_0()
    .size(px(0.0))
    .into_any_element()
}
