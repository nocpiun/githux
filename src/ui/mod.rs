//! Ely component composition and view-local state. No business I/O during rendering.
//!
//! The window is a custom title bar over a fixed sidebar and one island. Only the sidebar's
//! repository group scrolls: the fixed rows and the island keep their places when the window is
//! resized. The island's top holds the application session tab strip, then the active page.
//! Sessions, their routes and their page-local state live in [`crate::workspace`].

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use ely_core::{
    forms::InputEvent,
    primitives::{FocusScope, IconName},
    theme::ActiveTheme,
};
#[cfg(test)]
use gpui::Point;
use gpui::{
    App, Axis, Context, FocusHandle, Focusable, InteractiveElement, IntoElement, ParentElement,
    Render, ScrollHandle, Styled, Window, actions, div, prelude::*, px,
};

use crate::{
    app::{
        AccountsHandle,
        accounts::{Accounts, RepositoryListOrigin, Snapshot},
    },
    domain::{AccountSummary, RepoSummary},
    platform::fonts,
    ui::accounts::RepositoryPreview,
    workspace::{OpenResult, Route, Sessions, TabId},
};

// The account presentation is shared with the developer `account` example.
pub mod accounts;
pub mod avatar;
pub(crate) mod badge;
mod chrome;
pub(crate) mod compact_status;
// One horizontal in-page content tab strip shared by the repository section tabs and the
// pull-request detail tabs. Pages keep their own data and selection state; this owns the
// presentation.
pub(crate) mod content_tabs;
pub(crate) mod elevation;
pub(crate) mod geometry;
pub mod global_work_items;
pub mod home;
pub(crate) mod interaction;
mod island;
pub mod issue_detail;
pub mod notifications;
mod page;
pub(crate) mod page_layout;
mod palette;
pub(crate) mod pr_conversation;
pub(crate) mod pr_files;
pub mod profile;
pub mod reader;
pub(crate) mod relative_time;
pub mod repository;
pub mod repository_overview;
pub mod repository_pulls;
pub(crate) mod scroll;
// Explicit Latin/CJK font runs for code-styled text (exactly one family per run).
pub(crate) mod script_runs;
pub(crate) mod settings;
pub(crate) mod shell_refresh;
mod sidebar;
mod sidebar_active;
mod sidebar_repositories;
mod sidebar_state;
// One active-tab underline presentation shared by the repository content tabs, the narrow
// Settings category tabs and the Profile Overview strip.
pub(crate) mod surface;
pub(crate) mod tab_underline;
mod tabs;
pub(crate) mod tooltip;
// One work-item row presentation shared by Home's Involved column and the global Issues/PR
// lists. It is a UI module (no service, controller or account state) so every caller keeps its
// own data model and typed navigation.
pub(crate) mod detail_timeline;
#[path = "detail_timeline/rail.rs"]
pub(crate) mod detail_timeline_rail;
mod reaction_chips;
mod right_sidebar;
pub(crate) mod work_item_chips;
pub(crate) mod work_item_row;
pub(crate) mod work_item_visuals;
pub(crate) mod work_list_pager;
mod work_references;

#[cfg(test)]
mod sidebar_tests;

#[cfg(test)]
mod tests;

actions!(
    githux,
    [
        OpenCommandPalette,
        CloseActiveTab,
        NextTab,
        PreviousTab,
        CancelTabDrag
    ]
);

pub struct Shell {
    /// One workspace per account plus the logged-out one. Deref reaches the visible workspace, so
    /// routing, tab handling and focus keep one code path.
    workspace: Sessions,
    /// Real mounted page hosts, keyed by the never-reused workspace TabId.
    pages: HashMap<TabId, crate::app::pages::MountedPage>,
    work_references: work_references::WorkReferences,
    /// Per-tab observers that notify `Shell` when the active tab's refresh state changes.
    page_observers: HashMap<TabId, gpui::Subscription>,
    /// Last authorization/service context mounted into page hosts. A change clears old data
    /// before anything is read again, even when the visible AccountKey is unchanged.
    page_services: Option<crate::auth::AuthContext>,
    /// Repository navigation intent saved when authorization changes. Content, fixed commits and
    /// service contexts are deliberately not saved; only branch/path/expanded directories.
    page_intents: HashMap<TabId, crate::ui::repository::RepositoryNavigation>,
    /// The mounted page that currently receives interaction state. Only a real transition
    /// suspends/resumes; an ordinary repaint never touches a page's reader or scroll gesture.
    active_page: Option<TabId>,
    /// A mount is needed (account settled or no page existed for the active tab). It is performed
    /// by a small foreground tick, never inside `render`, so no request starts during paint.
    pages_dirty: bool,
    window_handle: gpui::AnyWindowHandle,
    mount_scheduled: bool,
    /// The account controller, when the application installed one. The app-global owns the
    /// controller; the Shell keeps only a weak handle so it never creates a strong cycle that would
    /// stop the controller's `Drop` (and the account-runtime teardown) from running.
    accounts: Option<gpui::WeakEntity<Accounts>>,
    /// The snapshot of the last frame, so the account/sidebar/tab publication can be compared
    /// across frames instead of being re-read mid-render.
    account_state: Snapshot,
    /// Real `/user/repos` rows of the current account. Never fixture data.
    repositories: Vec<RepoSummary>,
    /// One tab stop per repository row, rebuilt when the row set changes.
    repo_focus: Vec<FocusHandle>,
    repo_pin_focus: Vec<FocusHandle>,
    repo_pins: HashSet<u64>,
    root_focus: FocusHandle,
    repo_scroll: ScrollHandle,
    repo_smooth: scroll::Motion<gpui::ScrollHandle>,
    /// Visibility and thumb drag belong only to the repository viewport.
    repo_bars: scroll::Bars,
    /// The repository row last scrolled into view, so a still focus does not scroll every frame.
    revealed_row: Option<usize>,
    palette: Option<palette::Session>,
    restore_focus: bool,
    search_focus: FocusHandle,
    /// The strip's horizontal offset. One handle for the whole row, so the drag, the wheel and the
    /// scrollbar all move the same scroll position.
    tab_scroll: ScrollHandle,
    /// Horizontal wheel motion belongs to the strip and shares the same target as its Bar.
    tab_motion: scroll::Motion<ScrollHandle>,
    /// A tab the strip still has to bring into view, resolved in render once its bounds exist.
    revealed_tab: Option<TabId>,
    /// The tab whose strip entry last took keyboard focus, so Tab onto an offscreen tab reveals it
    /// once instead of on every frame.
    focused_tab: Option<TabId>,
    /// The strip's scrollable reach as of the last frame, so a newly overflowing (or no longer
    /// overflowing) strip repaints once to show or hide the scrollbar.
    tab_reach: gpui::Pixels,
    /// The strip scrollbar's state: the hover/drag/hold fade, owned only by this region.
    tab_bars: scroll::Bars,
    /// A tab drag in progress: the session being carried and the slot it would land on.
    tab_drag: Option<TabDragState>,
    /// Monotonic start for the strip fade's clock. Read once per frame; the fade itself takes an
    /// explicit millisecond value so it can be driven deterministically in tests.
    tab_clock: std::time::Instant,
    /// A fixed clock for tests, so a fade can be stepped without sleeping.
    #[cfg(test)]
    tab_clock_pinned: Option<u64>,
    /// Identity stamped into tab drag payloads, so another strip's drag is ignored.
    tab_strip_owner: gpui::EntityId,
    /// Set while a test drives a tab drag directly, so the render loop's "the platform drag ended"
    /// check does not cancel it before the test can drop it.
    #[cfg(test)]
    tab_drag_pinned: bool,
    sidebar_state: sidebar_state::SidebarState,
    sidebar_active: sidebar_active::SidebarActive,
    sidebar_activation: gpui::Subscription,
    sidebar_keys: gpui::Subscription,
    sidebar_bounds: gpui::Subscription,
    sidebar_more_focus: FocusHandle,
    /// The resize heat band in window coordinates, captured from the real layout each prepaint.
    /// Pointer events report window positions, while a band built from the shell body's local
    /// origin would be off by the title bar inset; this keeps both in one space.
    sidebar_resize_band: Option<gpui::Bounds<gpui::Pixels>>,
    /// The shell body's left edge in window coordinates, so pointer positions can be converted to
    /// the container space the sidebar geometry uses (title-bar/DPI safe).
    sidebar_body_left: Option<gpui::Pixels>,
    /// The collapse/expand toggle's own focus. Keyboard activation must keep focus here so a
    /// second Enter/Space reverses the mode instead of dropping into the shell root.
    sidebar_toggle_focus: FocusHandle,
    /// Focus while the collapsed More menu is open. A dedicated handle (not the trigger's) so
    /// Escape, arrows and Enter reach the panel, not the row behind it.
    sidebar_menu_focus: FocusHandle,
    /// Whether the collapsed More menu is open. Owned here so every dismissal path agrees.
    sidebar_menu: bool,
    /// Keyboard highlight inside the collapsed More menu.
    sidebar_menu_cursor: usize,
    /// Right workspace sidebar state (default closed at zero width, window-local width/animation).
    right_sidebar: right_sidebar::RightSidebarState,
    right_sidebar_active: right_sidebar::RightSidebarActive,
    right_sidebar_toggle_focus: FocusHandle,
    right_sidebar_panel_focus: FocusHandle,
    right_sidebar_row_focus: HashMap<right_sidebar::RowFocusKey, FocusHandle>,
    /// The tree row that last took keyboard focus, so Tab/Shift+Tab onto an offscreen row reveals
    /// it once without fighting manual scrolling on subsequent frames.
    right_sidebar_focused_row: Option<right_sidebar::RowFocusKey>,
    right_sidebar_scroll: ScrollHandle,
    right_sidebar_smooth: scroll::Motion<gpui::ScrollHandle>,
    right_sidebar_bars: scroll::Bars,
    right_sidebar_resize_band: Option<gpui::Bounds<gpui::Pixels>>,
    /// Ends tab drags and scrollbar visibility when the window loses activation.
    _window_activation: Option<gpui::Subscription>,
}

/// One in-flight tab drag.
struct TabDragState {
    id: TabId,
    /// Lifetime of the exact GPUI payload; absent only in state-only test helpers.
    platform_alive: Option<Rc<std::cell::Cell<bool>>>,
    /// The insertion slot the marker is drawn in: a gap between the tabs as they are currently
    /// shown, in the still-unmodified collection.
    slot: usize,
    /// The index to hand to `Workspace::reorder`, which removes the dragged session first. It only
    /// differs from `slot` for rightward drags.
    target: usize,
    /// The pointer's position over the window, retained so edge auto-scroll can keep advancing on
    /// later frames while the pointer itself is stationary.
    position: gpui::Point<gpui::Pixels>,
}

impl Shell {
    /// Binds the shell's own shortcuts once per application. `secondary` is Ctrl on Windows and
    /// Linux and Cmd on macOS, the same chord the title bar's search entry prints. The tab chords
    /// avoid Enter/Escape/arrows, so they never race input-method candidate confirmation or text
    /// entry; while the palette is open the shell leaves the keyboard to it.
    pub fn bind_keys(cx: &mut App) {
        // Static KeyBinding::new no longer resolves `secondary`; load it with the app's OS.
        let open_palette = gpui::KeyBinding::load(
            "secondary-k",
            Box::new(OpenCommandPalette),
            None,
            false,
            None,
            cx,
        )
        .expect("valid command palette binding");
        let close_tab = gpui::KeyBinding::load(
            "secondary-w",
            Box::new(CloseActiveTab),
            None,
            false,
            None,
            cx,
        )
        .expect("valid close tab binding");
        cx.bind_keys([
            open_palette,
            close_tab,
            gpui::KeyBinding::new("ctrl-tab", NextTab, None),
            gpui::KeyBinding::new("ctrl-shift-tab", PreviousTab, None),
            // Escape only does something while a tab is being carried; the palette intercepts
            // its own Escape before bindings are matched, so this cannot close an overlay.
            gpui::KeyBinding::new("escape", CancelTabDrag, None),
        ]);
    }

    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let root_focus = cx.focus_handle().tab_index(-2);
        window.focus(&root_focus, cx);
        // The search entry and the session tabs sit at the front of the tab order (index -1),
        // ahead of the long repository list, so keyboard navigation reaches them directly.
        let search_focus = cx.focus_handle().tab_stop(true).tab_index(-1);
        let repo_scroll = ScrollHandle::new();
        // The account controller is installed by `app::run` before this window is created. Its
        // first publication decides the logged-out or signed-in shell; no fixture account or
        // fixture repository list is ever used as a starting value.
        let accounts = AccountsHandle::get(cx);
        let account_state = accounts
            .as_ref()
            .map(|accounts| accounts.read(cx).snapshot().clone())
            .unwrap_or_else(Snapshot::logged_out_unavailable);
        let accounts = accounts.map(|accounts| accounts.downgrade());
        let repositories = account_state.repositories.rows().to_vec();
        let repo_focus = (0..repositories.len())
            .map(|_| cx.focus_handle().tab_stop(true))
            .collect::<Vec<_>>();
        let repo_pin_focus = (0..repositories.len())
            .map(|_| cx.focus_handle().tab_stop(true))
            .collect();
        let sidebar_activation = cx.observe_window_activation(window, |shell, window, cx| {
            if !window.is_window_active() {
                shell.sidebar_active.cancel_press();
                scroll::cancel_region(&mut shell.repo_bars, &shell.repo_smooth);
                shell.close_sidebar_menu(window, cx);
                let resizing = shell.sidebar_state.dragging;
                shell.sidebar_state.end_resize(
                    cx.background_executor().now(),
                    false,
                    cx.theme().reduced_motion || cx.reduce_motion(),
                );
                if resizing {
                    cx.stop_active_drag(window);
                }
                cx.notify();
            }
        });
        // A changed window is not a new drag. The remembered expanded width is kept and
        // clamped only when used, so widening the window again restores the user's choice.
        let sidebar_bounds = cx.observe_window_bounds(window, |shell, window, cx| {
            if shell.sidebar_state.dragging
                || shell.right_sidebar.dragging
                || shell.repo_bars.dragging().is_some()
                || shell.right_sidebar_bars.dragging().is_some()
            {
                cx.stop_active_drag(window);
            }
            scroll::cancel_region(&mut shell.repo_bars, &shell.repo_smooth);
            scroll::cancel_region(&mut shell.right_sidebar_bars, &shell.right_sidebar_smooth);
            scroll::cancel_region(&mut shell.tab_bars, &shell.tab_motion);
            for session in shell.workspace.sessions() {
                session.state().smooth.cancel();
            }
            if let Some(palette) = &shell.palette {
                palette.smooth.cancel();
            }
            let now = cx.background_executor().now();
            let reduced = cx.theme().reduced_motion || cx.reduce_motion();
            shell.sidebar_state.end_resize(now, false, reduced);
            shell.right_sidebar.end_resize(now, false, reduced);
            // Ely closes its menu when focus leaves. Keep it anchored safely when the
            // viewport changes, including maximize/restore, without retaining a stale panel.
            shell.close_sidebar_menu(window, cx);
            shell
                .sidebar_state
                .settle(window.viewport_size().width.into());
            cx.notify();
        });
        let tab_scroll = ScrollHandle::new();
        let right_sidebar_scroll = ScrollHandle::new();
        let this = cx.weak_entity();
        let sidebar_keys = cx.intercept_keystrokes(move |event, window, cx| {
            let _ = this.update(cx, |shell, cx| {
                if matches!(event.keystroke.key.as_str(), "tab") && shell.sidebar_menu {
                    // The menu is modal while open: Tab must not park focus behind it.
                    cx.stop_propagation();
                } else if event.keystroke.key == "escape" && shell.sidebar_menu {
                    cx.stop_propagation();
                    shell.close_sidebar_menu(window, cx);
                } else if event.keystroke.key == "escape" && shell.repo_bars.dragging().is_some() {
                    scroll::cancel_region(&mut shell.repo_bars, &shell.repo_smooth);
                    cx.stop_active_drag(window);
                    cx.stop_propagation();
                    cx.notify();
                } else if event.keystroke.key == "escape" && shell.sidebar_state.dragging {
                    shell.sidebar_state.end_resize(
                        cx.background_executor().now(),
                        false,
                        cx.theme().reduced_motion || cx.reduce_motion(),
                    );
                    cx.stop_active_drag(window);
                    cx.stop_propagation();
                    cx.notify();
                } else if event.keystroke.key == "escape" && shell.right_sidebar.dragging {
                    shell.right_sidebar.end_resize(
                        cx.background_executor().now(),
                        false,
                        cx.theme().reduced_motion || cx.reduce_motion(),
                    );
                    cx.stop_active_drag(window);
                    cx.stop_propagation();
                    cx.notify();
                } else if event.keystroke.key == "escape"
                    && shell.right_sidebar_bars.dragging().is_some()
                {
                    scroll::cancel_region(
                        &mut shell.right_sidebar_bars,
                        &shell.right_sidebar_smooth,
                    );
                    cx.stop_active_drag(window);
                    cx.stop_propagation();
                    cx.notify();
                }
            });
        });
        let mut this = Self {
            sidebar_keys,
            sidebar_bounds,
            sidebar_more_focus: cx.focus_handle(),
            sidebar_resize_band: None,
            sidebar_body_left: None,
            sidebar_toggle_focus: cx.focus_handle(),
            sidebar_menu_focus: cx.focus_handle(),
            sidebar_menu: false,
            sidebar_menu_cursor: 0,
            sidebar_state: sidebar_state::SidebarState::default(),
            sidebar_active: sidebar_active::SidebarActive::default(),
            sidebar_activation,
            right_sidebar: right_sidebar::RightSidebarState::default(),
            right_sidebar_active: right_sidebar::RightSidebarActive::default(),
            right_sidebar_toggle_focus: cx.focus_handle().tab_stop(true),
            right_sidebar_panel_focus: cx.focus_handle(),
            right_sidebar_row_focus: HashMap::new(),
            right_sidebar_focused_row: None,
            right_sidebar_smooth: scroll::Motion::new(right_sidebar_scroll.clone()),
            right_sidebar_bars: scroll::Bars::new(),
            right_sidebar_scroll,
            right_sidebar_resize_band: None,
            workspace: Sessions::new(cx),
            pages: HashMap::new(),
            work_references: work_references::WorkReferences::default(),
            page_observers: HashMap::new(),
            page_services: None,
            page_intents: HashMap::new(),
            active_page: None,
            pages_dirty: true,
            window_handle: window.window_handle(),
            mount_scheduled: false,
            accounts: accounts.clone(),
            account_state,
            repositories,
            root_focus,
            repo_smooth: scroll::Motion::new(repo_scroll.clone()),
            repo_bars: scroll::Bars::new(),
            repo_scroll,
            repo_focus,
            repo_pin_focus,
            repo_pins: HashSet::new(),
            revealed_row: None,
            palette: None,
            restore_focus: false,
            search_focus,
            tab_scroll: tab_scroll.clone(),
            revealed_tab: None,
            focused_tab: None,
            tab_reach: gpui::Pixels::ZERO,
            tab_motion: scroll::Motion::new(tab_scroll.clone()),
            tab_bars: scroll::Bars::new(),
            tab_drag: None,
            tab_clock: std::time::Instant::now(),
            #[cfg(test)]
            tab_clock_pinned: None,
            tab_strip_owner: cx.entity_id(),
            #[cfg(test)]
            tab_drag_pinned: false,
            _window_activation: None,
        };
        // A window that loses activation cannot keep delivering a drag, and the pointer's
        // hover is stale too; drop both instead of leaving a pinned bar behind.
        this._window_activation =
            Some(cx.observe_window_activation(window, |shell, window, cx| {
                if !window.is_window_active() {
                    shell.end_drags_on_blur(window, cx);
                }
            }));
        // Publish the controller's state as soon as it changes: an account switch, a repository
        // list arriving, or a restore finishing. The projection runs once per change, not per
        // frame, and never on a background thread.
        if let Some(accounts) = accounts.as_ref().and_then(|weak| weak.upgrade()) {
            let accounts_weak = accounts.downgrade();
            cx.observe(&accounts, move |shell, _, cx| {
                // The observer carries only a weak handle to the controller; the closure must not
                // keep it alive forever, or its Drop (and the account-runtime teardown) never runs.
                if let Some(accounts) = accounts_weak.upgrade() {
                    shell.sync_accounts(Some(&accounts), cx);
                    cx.notify();
                }
            })
            .detach();
        }
        this.sync_accounts(
            accounts.as_ref().and_then(|weak| weak.upgrade()).as_ref(),
            cx,
        );
        // The constructor is an event-context callback, not a paint callback, so the initial
        // workspace page can be mounted immediately. Without an installed controller it stays a
        // real unavailable page rather than fixture data.
        if this.pages.is_empty() {
            this.ensure_active_page(None, window, cx);
        }
        this
    }

    /// Projects the account controller's snapshot into the shell: the visible workspace, the
    /// repository rows, their tab stops and the stored account identity.
    ///
    /// The account is taken from authoritative service state every time. Nothing here trusts a
    /// reply, an optimistic selection or an injected request; the controller only publishes a
    /// settled account, and this projection only reads it.
    fn sync_accounts(&mut self, accounts: Option<&gpui::Entity<Accounts>>, cx: &mut Context<Self>) {
        let Some(accounts) = accounts.cloned() else {
            return;
        };
        let state = accounts.read(cx);
        let snapshot = state.snapshot().clone();
        let pins = state.repository_pins();
        let visible = snapshot.active.clone();
        if self.repo_pins != pins {
            self.repo_pins = pins;
            self.sidebar_active.reset();
            self.revealed_row = None;
            self.repo_smooth.cancel();
        }
        if self.account_state.active != snapshot.active
            || self.account_state.repositories.rows() != snapshot.repositories.rows()
        {
            if self.workspace.show(visible, cx) {
                // A new visible workspace: nothing from the previous account may stay active.
                self.cancel_account_scoped_view_state(cx);
            }
            self.reset_sidebar_motion_for_repository_order(snapshot.repositories.rows());
            self.repositories = snapshot.repositories.rows().to_vec();
            self.repo_focus = (0..self.repositories.len())
                .map(|_| cx.focus_handle().tab_stop(true))
                .collect();
            self.repo_pin_focus = (0..self.repositories.len())
                .map(|_| cx.focus_handle().tab_stop(true))
                .collect();
            self.revealed_row = None;
            // The row set changed under the pointer: an in-flight reveal or wheel target is stale.
            scroll::cancel_region(&mut self.repo_bars, &self.repo_smooth);
            self.repo_scroll
                .set_offset(gpui::Point::new(gpui::Pixels::ZERO, gpui::Pixels::ZERO));
            self.refresh_palette_repository_rows();
        }
        self.account_state = snapshot;
        self.pages_dirty = true;
    }

    /// Reconcile only cheap in-memory lifecycle state. Mounting a page is deferred so a frame
    /// never opens a request; the deferred callback runs outside paint.
    fn sync_pages(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let auth = self
            .accounts
            .as_ref()
            .and_then(|weak| weak.upgrade())
            .and_then(|accounts| accounts.read(cx).services())
            .and_then(|services| services.accounts().active_context());
        if self.page_services != auth {
            self.work_references = work_references::WorkReferences::default();
            if self
                .palette
                .as_ref()
                .is_some_and(|session| session.search.retired())
            {
                self.close_palette(cx);
            }
            // Drop hosts first: this cancels their work and guarantees no old-authorized data can
            // survive into the next workspace incarnation, including a same-account PAT replace.
            // Settings binds to the single app-wide Accounts controller rather than an
            // AuthContext-scoped read service, so keep it alive across account mutations (PAT
            // replace, add, revalidate) to let SettingsBinding::settle close the form and restore
            // focus.
            for (id, page) in std::mem::take(&mut self.pages) {
                page.suspend(cx);
                if matches!(page, crate::app::pages::MountedPage::Settings(_)) {
                    self.pages.insert(id, page);
                    continue;
                }
                self.page_observers.remove(&id);
                if let crate::app::pages::MountedPage::Repository { page, .. } = &page {
                    self.page_intents.insert(id, page.read(cx).navigation());
                }
            }
            self.page_services = auth;
            self.active_page = None;
            self.pages_dirty = true;
        }
        let active = self.workspace.active_id();
        if self.active_page != Some(active) {
            self.work_references.leave_page();
            if let Some(previous) = self.active_page.and_then(|id| self.pages.get(&id)) {
                previous.suspend(cx);
            }
            if let Some(page) = self.pages.get(&active) {
                page.resume(cx);
            }
            self.active_page = Some(active);
        }
        // Mounting is done from navigate/activate/close or the low-frequency tick. It is safe
        // here too because `sync_pages` itself is only called from Shell constructors/observers,
        // but route changes use the explicit paths above.
        if !self.pages.contains_key(&active) {
            if cx.background_executor().is_test() {
                // The test scheduler does not run on_next_frame callbacks while its clock is
                // advanced; this method is still reached from a test/event context, never paint.
                self.ensure_active_page(None, _window, cx);
            } else {
                self.pages_dirty = true;
                self.schedule_mount(_window, cx);
            }
        }
    }

    /// Schedule a mount for the next frame. Registering is the only paint-time action; the
    /// callback itself runs after this frame and may create entities and start reads.
    fn schedule_mount(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.mount_scheduled {
            return;
        }
        self.mount_scheduled = true;
        self.pages_dirty = false;
        let weak = cx.weak_entity();
        let handle = self.window_handle;
        window.on_next_frame(move |window, cx| {
            let _ = weak.update(cx, |shell, cx| {
                shell.mount_scheduled = false;
                let _ = handle;
                let services = shell
                    .accounts
                    .as_ref()
                    .and_then(|weak| weak.upgrade())
                    .and_then(|accounts| accounts.read(cx).services());
                shell.ensure_active_page(services, window, cx);
            });
        });
    }

    fn ensure_active_page(
        &mut self,
        services: Option<crate::app::accounts::AccountServices>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.pages_dirty = false;
        let id = self.workspace.active_id();
        if self.pages.contains_key(&id) {
            return;
        }
        if self.active_page != Some(id) {
            if let Some(previous) = self.active_page.and_then(|id| self.pages.get(&id)) {
                previous.suspend(cx);
            }
            self.active_page = Some(id);
        }
        let route = self.workspace.route().clone();
        let avatars = crate::app::pages::PageAvatars::new(self.accounts.clone());
        let navigation = self.page_navigation_sink(cx);
        let continuation_guard: scroll::ContinuationGuard = Rc::new({
            let shell = cx.weak_entity();
            move |cx| {
                shell.upgrade().is_some_and(|shell| {
                    let shell = shell.read(cx);
                    shell.palette.is_none() && shell.workspace.active_id() == id
                })
            }
        });
        let page = match &route {
            Route::Home => Some(crate::app::pages::MountedPage::Home(cx.new(|cx| {
                crate::app::pages::HomePage::new(
                    id,
                    services,
                    self.workspace.incarnation(),
                    navigation,
                    avatars,
                    window,
                    cx,
                )
            }))),
            Route::Profile | Route::UserProfile { .. } => {
                self.active_account().and_then(|account| {
                    route.profile_login(Some(account)).map(|login| {
                        crate::app::pages::MountedPage::Profile(cx.new(|cx| {
                            let mut page = crate::app::pages::ProfilePage::new(
                                id, login, services, navigation, avatars, cx,
                            );
                            page.owned_repository_guard = Some(continuation_guard);
                            page
                        }))
                    })
                })
            }
            Route::Repository { .. } => services.and_then(|services| {
                let intent = self.page_intents.remove(&id).unwrap_or_default();
                crate::app::pages::repository_page(
                    id, &route, services, intent, navigation, avatars, window, cx,
                )
            }),
            Route::Settings => {
                self.accounts
                    .as_ref()
                    .and_then(|weak| weak.upgrade())
                    .map(|controller| {
                        let binding = cx.new(|cx| {
                            crate::ui::settings::SettingsBinding::new(controller, window, cx)
                        });
                        let view = cx
                            .new(|cx| crate::ui::settings::SettingsView::new(binding, window, cx));
                        crate::app::pages::MountedPage::Settings(view)
                    })
            }
            Route::Notifications => Some(crate::app::pages::MountedPage::Notifications(cx.new(
                |cx| {
                    let mut page =
                        crate::app::pages::NotificationsPage::new(services, navigation, window, cx);
                    page.set_continuation_guard(continuation_guard, cx);
                    page
                },
            ))),
            Route::Issues => Some(crate::app::pages::MountedPage::WorkItems(cx.new(|cx| {
                crate::app::pages::WorkItemsPage::new(
                    crate::domain::work_item::WorkItemKind::Issue,
                    services,
                    navigation,
                    window,
                    cx,
                )
            }))),
            Route::Issue {
                namespace,
                name,
                number,
            } => Some(crate::app::pages::MountedPage::IssueDetail(cx.new(|cx| {
                crate::app::pages::IssueDetailPage::new(
                    namespace, name, *number, services, navigation, avatars, window, cx,
                )
            }))),
            Route::PullRequests => Some(crate::app::pages::MountedPage::WorkItems(cx.new(|cx| {
                crate::app::pages::WorkItemsPage::new(
                    crate::domain::work_item::WorkItemKind::PullRequest,
                    services,
                    navigation,
                    window,
                    cx,
                )
            }))),
            Route::PullRequest {
                namespace,
                name,
                number,
            } => Some(crate::app::pages::MountedPage::PullRequest(cx.new(|cx| {
                crate::app::pages::PullRequestPage::new(
                    namespace, name, *number, services, navigation, avatars, window, cx,
                )
            }))),
        };
        if let Some(page) = page {
            self.insert_page(id, page, cx);
        }
    }

    fn insert_page(
        &mut self,
        id: TabId,
        page: crate::app::pages::MountedPage,
        cx: &mut Context<Self>,
    ) {
        let observer = shell_refresh::observe_page(id, &page, cx);
        self.pages.insert(id, page);
        self.page_observers.insert(id, observer);
    }

    pub(crate) fn active_refresh_state(&self, cx: &App) -> shell_refresh::RefreshState {
        let id = self.workspace.active_id();
        shell_refresh::state_for_active_page(self.workspace.route(), self.pages.get(&id), cx)
    }

    pub(crate) fn refresh_active_page(&mut self, window: &Window, cx: &mut Context<Self>) -> bool {
        let id = self.workspace.active_id();
        let route = self.workspace.route().clone();
        let started = shell_refresh::refresh_active_page(&route, self.pages.get(&id), window, cx);
        if started {
            cx.notify();
        }
        started
    }

    fn page_navigation_sink(&self, cx: &Context<Self>) -> crate::app::pages::NavigationSink {
        let weak = cx.weak_entity();
        let source_tab = self.workspace.active_id();
        Rc::new(move |action, window, cx| {
            // A page can emit a typed navigation while its own entity is still being updated
            // (for example a contributor action handled by RepositoryPage). Shell navigation may
            // suspend that same page, so dispatch only after the emitting update completes.
            let weak = weak.clone();
            window.defer(cx, move |window, cx| {
                let _ = weak.update(cx, |shell, cx| match action {
                    crate::app::pages::PageNavigation::Open(route) => {
                        // The emitting page holds the tab that was active when it queued this
                        // action. If the user has selected another tab in the meantime, this
                        // stale open must not take over that tab's navigation.
                        if shell.workspace.active_id() == source_tab {
                            shell.navigate(route, window, cx);
                        }
                    }
                    crate::app::pages::PageNavigation::WorkReference { context, locator } => {
                        shell.open_work_reference(source_tab, context, locator, window, cx);
                    }
                    crate::app::pages::PageNavigation::External(url) => {
                        if url.starts_with("https://") || url.starts_with("http://") {
                            cx.open_url(&url);
                        }
                    }
                    crate::app::pages::PageNavigation::CanonicalProfile { tab, login } => {
                        // Only a tab that still addresses a user profile may be renamed by this reply;
                        // the host has already checked its service, login and request generation.
                        let valid = shell.workspace.session(tab).is_some_and(|session| {
                            matches!(session.route(), Route::UserProfile { .. })
                        });
                        if valid {
                            shell.workspace.canonicalize(
                                tab,
                                Route::UserProfile {
                                    host: crate::domain::HostId::github(),
                                    login,
                                },
                            );
                            cx.notify();
                        }
                    }
                });
            });
        })
    }

    fn mounted_page(
        &mut self,
        id: TabId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let page = self.pages.get(&id)?;
        let body = page.render(window, cx);
        if let crate::app::pages::MountedPage::Home(page) = page {
            // The Home host renders the accepted component even while its columns are loading or
            // unavailable; this is not the fallback page.
            let _ = page;
        }
        if let crate::app::pages::MountedPage::Repository { page } = page
            && let Some(accounts) = self.accounts.as_ref().and_then(|weak| weak.upgrade())
        {
            crate::app::pages::sync_repository_avatars(
                page,
                &crate::app::pages::PageAvatars::new(Some(accounts.downgrade())),
                cx,
            );
        }
        Some(body)
    }

    /// Drops every piece of view state that belonged to the workspace that just stopped being
    /// visible. The remembered tabs themselves keep their scroll, focus and repository selection;
    /// what is dropped is the shell's own transient state and any pending background reveal.
    fn cancel_account_scoped_view_state(&mut self, cx: &mut Context<Self>) {
        self.work_references = work_references::WorkReferences::default();
        self.close_palette(cx);
        // Account publication has no Window borrow. End only this shell's exact platform payload
        // after the observer returns. Dropping/replacing it invalidates the captured lifetime, so
        // delayed cleanup can never stop a later drag, including one in another window.
        if let Some(alive) = self.tab_drag.take().and_then(|drag| drag.platform_alive) {
            tabs::cancel_platform_drag(alive, self.window_handle, cx);
        }
        self.tab_motion.cancel();
        self.tab_bars
            .hold(false, self.tab_now_ms(), cx.reduce_motion());
        self.repo_smooth.cancel();
        self.revealed_tab = None;
        self.focused_tab = None;
        self.tab_reach = gpui::Pixels::ZERO;
        self.sidebar_state.menu_open.set(false);
        self.sidebar_active.reset();
        self.sidebar_menu = false;
        scroll::cancel_region(&mut self.right_sidebar_bars, &self.right_sidebar_smooth);
        self.right_sidebar_scroll
            .set_offset(gpui::Point::new(gpui::Pixels::ZERO, gpui::Pixels::ZERO));
        self.right_sidebar_active.reset();
        self.right_sidebar.on_account_switched();
        self.right_sidebar_focused_row = None;
    }

    /// The active account's identity, for the sidebar row and the Profile page.
    fn active_account(&self) -> Option<&AccountSummary> {
        let active = self.account_state.active.as_ref()?;
        self.account_state
            .accounts
            .iter()
            .find(|summary| &summary.identity.key == active)
    }

    /// Ends the tab drag and the thumb drag without a drop, and lets the bar fade back to the
    /// real pointer state.
    fn end_drags_on_blur(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.finish_tab_drag(window, cx);
        scroll::cancel_region(&mut self.tab_bars, &self.tab_motion);
        scroll::cancel_region(&mut self.right_sidebar_bars, &self.right_sidebar_smooth);
        self.right_sidebar.end_resize(
            cx.background_executor().now(),
            false,
            cx.theme().reduced_motion || cx.reduce_motion(),
        );
        self.right_sidebar_active.cancel_press();
        // A lost activation also clears every page region's fade and thumb drag (the Settings
        // region is one of these), matching the repository and tab bars.
        for id in self
            .workspace
            .sessions()
            .iter()
            .map(|session| session.id())
            .collect::<Vec<_>>()
        {
            if let Some(state) = self.workspace.state_mut(id) {
                scroll::cancel_region(&mut state.bars, &state.smooth);
            }
        }
        if let Some(palette) = &mut self.palette {
            scroll::cancel_region(&mut palette.bars, &palette.smooth);
        }
        cx.notify();
    }

    /// Replaces the open palette's copied repository rows after the sidebar's authorized list
    /// changed.
    ///
    /// `palette::Session` copies the rows when it opens, so every place that publishes a new list
    /// has to refresh them; otherwise a credential rejection would clear the sidebar while an
    /// already-open palette kept drawing the revoked private names.
    fn refresh_palette_repository_rows(&mut self) {
        if let Some(session) = self.palette.as_mut() {
            session.sync_repositories(&self.repositories);
        }
    }

    fn reset_sidebar_motion_for_repository_order(&self, rows: &[RepoSummary]) {
        if self
            .repositories
            .iter()
            .map(|repo| repo.id)
            .ne(rows.iter().map(|repo| repo.id))
        {
            self.sidebar_active.reset();
        }
    }

    /// Replaces the shell's repository rows in tests, exactly as a real `/user/repos` result would
    /// populate them. Production only ever takes them from the account controller.
    #[cfg(test)]
    pub fn set_repositories(&mut self, rows: Vec<RepoSummary>, cx: &mut Context<Self>) {
        self.reset_sidebar_motion_for_repository_order(&rows);
        self.repositories = rows;
        self.repo_focus = (0..self.repositories.len())
            .map(|_| cx.focus_handle().tab_stop(true))
            .collect();
        self.repo_pin_focus = (0..self.repositories.len())
            .map(|_| cx.focus_handle().tab_stop(true))
            .collect();
        self.revealed_row = None;
        self.refresh_palette_repository_rows();
        cx.notify();
    }

    #[cfg(test)]
    pub fn mount_active_page_for_test_windowless(&mut self, cx: &mut Context<Self>) {
        let services = self
            .accounts
            .as_ref()
            .and_then(|weak| weak.upgrade())
            .and_then(|accounts| accounts.read(cx).services());
        let id = self.workspace.active_id();
        if self.pages.contains_key(&id) {
            return;
        }
        let route = self.workspace.route().clone();
        let avatars = crate::app::pages::PageAvatars::new(self.accounts.clone());
        let navigation = self.page_navigation_sink(cx);
        let page = match &route {
            Route::Profile | Route::UserProfile { .. } => {
                self.active_account().and_then(|account| {
                    route.profile_login(Some(account)).map(|login| {
                        crate::app::pages::MountedPage::Profile(cx.new(|cx| {
                            crate::app::pages::ProfilePage::new(
                                id, login, services, navigation, avatars, cx,
                            )
                        }))
                    })
                })
            }
            _ => None,
        };
        if let Some(page) = page {
            self.insert_page(id, page, cx);
        }
    }

    #[cfg(test)]
    pub fn home_mount_for_test(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let services = self
            .accounts
            .as_ref()
            .and_then(|weak| weak.upgrade())
            .and_then(|accounts| accounts.read(cx).services());
        let active = self.workspace.active_id();
        self.pages.remove(&active);
        self.page_observers.remove(&active);
        self.ensure_active_page(services, window, cx);
    }

    #[cfg(test)]
    pub fn home_debug_reads(&self, cx: &App) -> (&'static str, ([u64; 2], bool)) {
        let id = self.workspace.active_id();
        match self.pages.get(&id) {
            Some(crate::app::pages::MountedPage::Home(page)) => {
                ("home", page.read(cx).debug_reads())
            }
            Some(crate::app::pages::MountedPage::Profile(_)) => ("profile", ([0, 0], false)),
            Some(crate::app::pages::MountedPage::Repository { .. }) => {
                ("repository", ([0, 0], false))
            }
            Some(
                crate::app::pages::MountedPage::Notifications(_)
                | crate::app::pages::MountedPage::WorkItems(_)
                | crate::app::pages::MountedPage::IssueDetail(_)
                | crate::app::pages::MountedPage::PullRequest(_)
                | crate::app::pages::MountedPage::Settings(_),
            ) => ("global", ([0, 0], false)),
            None => ("none", ([0, 0], false)),
        }
    }

    #[cfg(test)]
    pub fn drain_profile_for_test(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.workspace.active_id();
        if let Some(crate::app::pages::MountedPage::Profile(page)) = self.pages.get(&id) {
            page.update(cx, |page, cx| page.drain_for_test(window, cx));
        }
    }

    #[cfg(test)]
    pub fn profile_target_for_test(&self, cx: &App) -> Option<(crate::domain::HostId, u64)> {
        let id = self.workspace.active_id();
        match self.pages.get(&id) {
            Some(crate::app::pages::MountedPage::Profile(page)) => {
                page.read(cx).target_for_test(cx)
            }
            _ => None,
        }
    }

    #[cfg(test)]
    pub fn workspace(&mut self) -> &mut Sessions {
        &mut self.workspace
    }

    #[cfg(test)]
    pub fn mounted_repository_context_for_test(
        &self,
        tab: TabId,
        cx: &App,
    ) -> Option<crate::data::RepositoryReadContext> {
        match self.pages.get(&tab) {
            Some(crate::app::pages::MountedPage::Repository { page, .. }) => {
                page.read(cx).context_for_test()
            }
            _ => None,
        }
    }

    #[cfg(test)]
    pub fn drain_home_for_test(&mut self, cx: &mut Context<Self>) {
        let id = self.workspace.active_id();
        if let Some(crate::app::pages::MountedPage::Home(page)) = self.pages.get(&id) {
            page.update(cx, |page, cx| page.drain_for_test(cx));
        }
    }

    #[cfg(test)]
    pub fn drain_all_pages_for_test(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let pages: Vec<_> = self.pages.keys().copied().collect();
        for id in pages {
            let Some(page) = self.pages.get(&id) else {
                continue;
            };
            match page {
                crate::app::pages::MountedPage::Home(page) => {
                    page.update(cx, |page, cx| page.drain_for_test(cx));
                }
                crate::app::pages::MountedPage::Profile(page) => {
                    page.update(cx, |page, cx| page.drain_for_test(window, cx));
                }
                crate::app::pages::MountedPage::Repository { page } => {
                    crate::app::pages::drain_repository_for_test(page, window, cx);
                }
                crate::app::pages::MountedPage::Notifications(_)
                | crate::app::pages::MountedPage::WorkItems(_)
                | crate::app::pages::MountedPage::IssueDetail(_)
                | crate::app::pages::MountedPage::PullRequest(_)
                | crate::app::pages::MountedPage::Settings(_) => {}
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn settings_view_for_test(&self) -> Option<gpui::Entity<settings::SettingsView>> {
        match self.pages.get(&self.workspace.active_id())? {
            crate::app::pages::MountedPage::Settings(view) => Some(view.clone()),
            _ => None,
        }
    }

    #[cfg(test)]
    pub(crate) fn settings_input_for_test(
        &self,
        cx: &App,
    ) -> Option<gpui::Entity<ely_core::forms::TextInput>> {
        match self.pages.get(&self.workspace.active_id())? {
            crate::app::pages::MountedPage::Settings(view) => {
                Some(view.read(cx).binding.read(cx).input.clone())
            }
            _ => None,
        }
    }

    #[cfg(test)]
    pub(crate) fn pull_request_summary_for_test<'a>(
        &self,
        cx: &'a App,
    ) -> Option<&'a crate::domain::pr_conversation::Conversation> {
        match self.pages.get(&self.workspace.active_id())? {
            crate::app::pages::MountedPage::PullRequest(page) => page.read(cx).summary(cx),
            _ => None,
        }
    }

    #[cfg(test)]
    pub(crate) fn pull_request_tab_band_for_test(
        &self,
        cx: &App,
    ) -> Option<gpui::Bounds<gpui::Pixels>> {
        match self.pages.get(&self.workspace.active_id())? {
            crate::app::pages::MountedPage::PullRequest(page) => page.read(cx).tab_band_for_test(),
            _ => None,
        }
    }

    #[cfg(test)]
    pub(crate) fn issue_detail_for_test(
        &self,
        cx: &App,
    ) -> Option<gpui::Entity<issue_detail::IssueDetailView>> {
        match self.pages.get(&self.workspace.active_id())? {
            crate::app::pages::MountedPage::IssueDetail(page) => page.read(cx).view_for_test(),
            _ => None,
        }
    }

    #[cfg(test)]
    pub(crate) fn pull_request_conversation_for_test(
        &self,
        cx: &App,
    ) -> Option<gpui::Entity<pr_conversation::ConversationView>> {
        match self.pages.get(&self.workspace.active_id())? {
            crate::app::pages::MountedPage::PullRequest(page) => {
                page.read(cx).conversation_view_for_test()
            }
            _ => None,
        }
    }

    #[cfg(test)]
    pub fn active_tab_id_for_test(&self) -> TabId {
        self.workspace.active_id()
    }

    #[cfg(test)]
    pub fn activate_tab_for_test(
        &mut self,
        id: TabId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.activate_tab(id, window, cx);
    }

    #[cfg(test)]
    pub fn refresh_home_for_test(
        &mut self,
        column: crate::ui::home::Column,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = self.workspace.active_id();
        if let Some(crate::app::pages::MountedPage::Home(page)) = self.pages.get(&id) {
            page.update(cx, |page, cx| page.refresh_for_test(column, window, cx));
        }
    }

    /// Drives the Feed end-of-scroll append exactly like a real user scrolling to
    /// the bottom: the HomeView emits one LoadMoreFeed and the HomePage host
    /// fetches the next source page through the real data service.
    #[cfg(test)]
    pub fn load_more_home_for_test(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.workspace.active_id();
        if let Some(crate::app::pages::MountedPage::Home(page)) = self.pages.get(&id) {
            page.update(cx, |page, cx| page.load_more_for_test(window, cx));
        }
    }

    /// Routes a contributor link exactly like the production repository host: through
    /// `Route::profile` so the signed-in user's own profile reuses `Route::Profile`.
    #[cfg(test)]
    pub fn navigate_contributor_for_test(
        &mut self,
        login: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let active = self
            .accounts
            .as_ref()
            .and_then(|weak| weak.upgrade())
            .and_then(|accounts| {
                let accounts = accounts.read(cx);
                let snapshot = accounts.snapshot();
                let key = snapshot.active.clone()?;
                snapshot
                    .accounts
                    .iter()
                    .find(|summary| summary.identity.key == key)
                    .cloned()
            });
        let route = Route::profile(login, active.as_ref());
        let sink = self.page_navigation_sink(cx);
        sink(crate::app::pages::PageNavigation::Open(route), window, cx);
    }

    #[cfg(test)]
    pub fn drain_repository_star_for_test(&self, window: &mut Window, cx: &mut App) {
        let id = self.workspace.active_id();
        if let Some(crate::app::pages::MountedPage::Repository { page }) = self.pages.get(&id) {
            crate::app::pages::drain_repository_for_test(page, window, cx);
        }
    }

    #[cfg(test)]
    pub fn active_repository_star_ready_for_test(&self, cx: &App) -> Option<bool> {
        let id = self.workspace.active_id();
        match self.pages.get(&id) {
            Some(crate::app::pages::MountedPage::Repository { page }) => {
                Some(page.read(cx).starred_state().is_some() && !page.read(cx).star_is_busy())
            }
            _ => None,
        }
    }

    #[cfg(test)]
    pub fn active_repository_mutations_enabled(&self, cx: &App) -> Option<bool> {
        let id = self.workspace.active_id();
        match self.pages.get(&id) {
            Some(crate::app::pages::MountedPage::Repository { page }) => {
                Some(page.read(cx).mutations_enabled())
            }
            _ => None,
        }
    }

    #[cfg(test)]
    pub fn expire_feed_cooldown_for_test(&mut self, cx: &mut Context<Self>) {
        let id = self.workspace.active_id();
        if let Some(crate::app::pages::MountedPage::Home(page)) = self.pages.get(&id) {
            page.update(cx, |page, cx| page.expire_feed_cooldown_for_test(cx));
        }
    }

    #[cfg(test)]
    pub fn feed_refresh_available_for_test(&self, cx: &App) -> bool {
        let id = self.workspace.active_id();
        match self.pages.get(&id) {
            Some(crate::app::pages::MountedPage::Home(page)) => {
                page.read(cx).feed_refresh_available_for_test(cx)
            }
            _ => false,
        }
    }

    #[cfg(test)]
    pub fn home_is_ready_for_test(&self, cx: &App) -> bool {
        let id = self.workspace.active_id();
        self.pages.get(&id).is_some_and(|page| match page {
            crate::app::pages::MountedPage::Home(page) => page.read(cx).is_ready_for_test(cx),
            _ => false,
        })
    }

    /// Sets the real account identity used by the account row and the profile page in tests that
    /// do not need the network path. Production only ever reads this from the service snapshot.
    #[cfg(test)]
    pub fn set_account(&mut self, summary: Option<AccountSummary>, cx: &mut Context<Self>) {
        let next_active = summary.as_ref().map(|summary| summary.identity.key.clone());
        if self.account_state.active != next_active {
            self.sidebar_active.reset();
        }
        self.account_state.accounts = summary.clone().into_iter().collect();
        self.account_state.active = next_active;
        cx.notify();
    }

    /// The current page, inspected by the routing tests.
    #[cfg(test)]
    pub fn route(&self) -> Route {
        self.workspace.route().clone()
    }

    /// The local fixture list behind the sidebar, inspected by the layout tests.
    #[cfg(test)]
    pub fn repositories(&self) -> &[RepoSummary] {
        &self.repositories
    }

    /// The repository group's scroll offset, for the bounded-scroll test.
    /// The repository rows' tab stops, inspected by the keyboard-scroll test.
    #[cfg(test)]
    pub fn repo_focus(&self) -> &[FocusHandle] {
        &self.repo_focus
    }

    #[cfg(test)]
    pub fn repo_offset(&self) -> Point<gpui::Pixels> {
        self.repo_scroll.offset()
    }

    /// The active page's scroll offset, for the bounded-scroll test.
    #[cfg(test)]
    pub fn page_offset(&self) -> Point<gpui::Pixels> {
        self.workspace.active().state().scroll.offset()
    }

    /// The active page's maximum scroll offset, for the wheel-occlusion test.
    #[cfg(test)]
    pub fn page_max_offset(&self) -> Point<gpui::Pixels> {
        self.workspace.active().state().scroll.max_offset()
    }

    /// The Settings page region's `Bars`, for the fade/drag lifecycle regression tests.
    #[cfg(test)]
    pub fn page_bars(&self, id: TabId) -> Option<&scroll::Bars> {
        self.workspace.page_state(id).map(|state| &state.bars)
    }

    /// Drives the Settings region's fade clock and returns the painted opacity, mirroring the tab
    /// strip helper so a bidirectional fade can be stepped without sleeping.
    #[cfg(test)]
    pub fn page_bars_hover(&mut self, id: TabId, hovered: bool, now: u64) -> bool {
        self.workspace
            .state_mut(id)
            .is_some_and(|state| state.bars.hover(hovered, now, false))
    }

    #[cfg(test)]
    pub fn page_bars_opacity(&mut self, id: TabId, now: u64) -> f32 {
        self.workspace
            .state_mut(id)
            .map_or(0.0, |state| state.bars.opacity(now))
    }

    #[cfg(test)]
    pub fn page_bars_animating(&self, id: TabId) -> bool {
        self.workspace
            .page_state(id)
            .is_some_and(|state| state.bars.is_animating())
    }

    #[cfg(test)]
    pub fn page_bars_dragging(&self, id: TabId) -> Option<gpui::Axis> {
        self.workspace
            .page_state(id)
            .and_then(|state| state.bars.dragging())
    }

    /// Marks this session's page-region thumb drag as started, the way `Bars::drag(true)` would.
    #[cfg(test)]
    pub fn start_page_thumb_drag(&mut self, id: TabId, now: u64) {
        if let Some(state) = self.workspace.state_mut(id) {
            state
                .bars
                .drag(&state.smooth, gpui::Axis::Vertical, true, now, false);
        }
    }

    /// The scroll offset of one session's page.
    #[cfg(test)]
    pub fn tab_page_offset(&self, id: TabId) -> Option<Point<gpui::Pixels>> {
        self.workspace
            .session(id)
            .map(|session| session.state().scroll.offset())
    }

    /// The page focus handle of one session.
    #[cfg(test)]
    pub fn tab_page_focus(&self, id: TabId) -> Option<FocusHandle> {
        self.workspace
            .session(id)
            .map(|session| session.state().focus.clone())
    }

    /// The strip focus handle of one session.
    #[cfg(test)]
    pub fn tab_strip_focus(&self, id: TabId) -> Option<FocusHandle> {
        self.workspace
            .session(id)
            .map(|session| session.state().strip_focus.clone())
    }

    /// The open session ids, in strip order.
    #[cfg(test)]
    pub fn tab_ids(&self) -> Vec<TabId> {
        self.workspace.sessions().iter().map(|s| s.id()).collect()
    }

    #[cfg(test)]
    pub fn tab_count(&self) -> usize {
        self.workspace.sessions().len()
    }

    #[cfg(test)]
    pub fn active_tab_id(&self) -> TabId {
        self.workspace.active_id()
    }

    #[cfg(test)]
    pub fn scroll_repositories_by(&mut self, dy: gpui::Pixels) {
        let offset = self.repo_scroll.offset();
        self.repo_smooth.cancel();
        self.repo_scroll
            .set_offset(gpui::point(offset.x, offset.y + dy));
    }

    /// For the sidebar test helper only: directly scroll the real handle, never through a
    /// partially clipped hit target.
    #[cfg(test)]
    pub fn scroll_repositories_for_test(&mut self, dy: gpui::Pixels, cx: &mut Context<Self>) {
        self.scroll_repositories_by(dy);
        cx.notify();
    }

    /// One session's repository browsing state, when the session is a repository page.
    #[cfg(test)]
    pub fn repository_state(&self, id: TabId) -> Option<&crate::workspace::RepositorySession> {
        self.workspace
            .session(id)
            .and_then(|session| session.state().repository.as_ref())
    }

    /// Drives one repository session's browsing selection, the way the R3 reader will.
    #[cfg(test)]
    pub fn select_repository(&mut self, id: TabId, branch: &str, file: Option<&str>) {
        if let Some(session) = self.workspace.session_mut(id)
            && let Some(repository) = session.state_mut().repository.as_mut()
        {
            repository.branch = Some(branch.to_string());
            repository.file = file.map(str::to_string);
        }
    }

    /// The strip's horizontal scroll offset, for the strip-scrolling tests.
    #[cfg(test)]
    pub fn tab_scroll_offset(&self) -> Point<gpui::Pixels> {
        self.tab_scroll.offset()
    }

    /// The strip's scrollable reach, for the clamp test.
    #[cfg(test)]
    pub fn tab_scroll_max(&self) -> gpui::Point<gpui::Pixels> {
        self.tab_scroll.max_offset()
    }

    /// Scrolls the strip by hand, the way a wheel or a scrollbar drag would.
    #[cfg(test)]
    pub fn scroll_tabs_by(&self, dx: gpui::Pixels) {
        let offset = self.tab_scroll.offset();
        self.tab_motion
            .set_offset(gpui::point(offset.x + dx, offset.y));
    }

    /// Opens or activates the session for `route`, closing an open palette; true when the active
    /// page changed. Every entry point (sidebar, quick entries, command palette) goes through
    /// here, so reuse rules live in one place, and the resulting tab is brought into view.
    pub fn navigate(&mut self, route: Route, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.close_palette(cx);
        self.tab_motion.cancel();
        let previous = self.workspace.active_id();
        let id = match self.workspace.open(route, cx) {
            OpenResult::Opened(id) | OpenResult::Activated(id) => id,
        };
        if previous != id {
            self.work_references.leave_page();
        }
        self.follow_page_focus(previous, id, window, cx);
        self.focus_page_if_other_strip_focused(id, window, cx);
        self.reveal_tab(id);
        if previous != id
            && let Some(page) = self.pages.get(&previous)
        {
            page.suspend(cx);
        }
        let services = self
            .accounts
            .as_ref()
            .and_then(|weak| weak.upgrade())
            .and_then(|accounts| accounts.read(cx).services());
        self.ensure_active_page(services, window, cx);
        if self.active_page != Some(id) {
            if let Some(page) = self.pages.get(&id) {
                page.resume(cx);
            }
            self.active_page = Some(id);
        }
        cx.notify();
        previous != id
    }

    /// Closes `id`. Closing the active session moves to its neighbour; the current page is kept
    /// when a non-active session closes. Focus only moves when the closed session held it, and it
    /// lands on the matching live target: the active session's tab-strip entry when the focus was
    /// on the closed tab's entry, otherwise the active session's page. The active session stays
    /// whatever it was.
    pub fn close_tab(&mut self, id: TabId, window: &mut Window, cx: &mut Context<Self>) {
        let focus_in_closed = self.workspace.session(id).map(|session| {
            let focused = window.focused(cx);
            let state = session.state();
            let strip = focused.as_ref() == Some(&state.strip_focus)
                || state.strip_focus.contains_focused(window, cx);
            let page =
                focused.as_ref() == Some(&state.focus) || state.focus.contains_focused(window, cx);
            let right_tree = self
                .right_sidebar_row_focus
                .get(&right_sidebar::RowFocusKey::Tab(id))
                .is_some_and(|handle| {
                    focused.as_ref() == Some(handle) || handle.contains_focused(window, cx)
                });
            (strip, page, right_tree)
        });
        if let Some(session) = self.workspace.session(id) {
            session.state().smooth.cancel();
        }
        let Some(result) = self.workspace.close(id, cx) else {
            return;
        };
        // Dropping this one host cancels only this tab's requests; all other page entities and
        // their verified state remain untouched.
        self.pages.remove(&id);
        self.page_observers.remove(&id);
        self.page_intents.remove(&id);
        self.right_sidebar_row_focus
            .remove(&right_sidebar::RowFocusKey::Tab(id));
        if self.active_page == Some(id) {
            self.work_references.leave_page();
            self.active_page = None;
            self.pages_dirty = true;
        }
        self.tab_motion.cancel();
        // A drag of the tab that just closed is over: keeping it would let a stale slot move
        // whichever tab now sits at that index, and the platform drag would keep drawing its
        // lifted preview under the pointer.
        if self.tab_drag.as_ref().is_some_and(|drag| drag.id == id) {
            self.tab_drag = None;
            cx.stop_active_drag(window);
            self.tab_bars
                .hold(false, self.tab_now_ms(), cx.reduce_motion());
            #[cfg(test)]
            {
                self.tab_drag_pinned = false;
            }
        }
        // The strip got shorter: drop the remembered tab so the next frame reveals the survivor
        // and the offset clamps to the new content instead of leaving empty space at the end.
        self.revealed_tab = None;
        self.clamp_tab_scroll();
        match focus_in_closed {
            Some((true, _, _)) => self.focus_strip(result.active, window, cx),
            Some((false, true, _)) => self.focus_page(result.active, window, cx),
            Some((false, false, true)) => {
                if self.right_sidebar.open {
                    let handle = self
                        .right_sidebar_row_focus
                        .entry(right_sidebar::RowFocusKey::Tab(result.active))
                        .or_insert_with(|| cx.focus_handle().tab_stop(true))
                        .clone();
                    window.focus(&handle, cx);
                } else {
                    window.focus(&self.right_sidebar_toggle_focus, cx);
                }
            }
            _ => {}
        }
        cx.notify();
    }

    fn unpartitioned_island_inner_width(&self, window: &Window) -> f32 {
        (f32::from(window.viewport_size().width)
            - self.sidebar_state.frame.width
            - geometry::ISLAND_GAP
            - geometry::ISLAND_INSET
            - 2.0 * geometry::ISLAND_BORDER_WIDTH)
            .max(0.0)
    }

    pub fn toggle_right_sidebar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let focus_inside = self.right_sidebar_panel_focus.contains_focused(window, cx)
            || window.focused(cx).as_ref() == Some(&self.right_sidebar_panel_focus);
        let now = cx.background_executor().now();
        let reduced = cx.theme().reduced_motion || cx.reduce_motion();
        let available = self.unpartitioned_island_inner_width(window);
        self.right_sidebar.toggle(now, available, reduced);
        if !self.right_sidebar.open {
            self.right_sidebar_active.reset();
            self.right_sidebar_focused_row = None;
            scroll::cancel_region(&mut self.right_sidebar_bars, &self.right_sidebar_smooth);
            if focus_inside {
                window.focus(&self.right_sidebar_toggle_focus, cx);
            }
        }
        cx.notify();
    }

    /// Keeps the strip's offset inside its content. Called after a close so the tail never leaves
    /// a blank stretch, and harmless when nothing was clamped.
    fn clamp_tab_scroll(&self) {
        self.tab_motion.cancel();
        let max = self.tab_scroll.max_offset();
        let offset = self.tab_scroll.offset();
        let x = offset
            .x
            .clamp(-max.x.max(gpui::Pixels::ZERO), gpui::Pixels::ZERO);
        if x != offset.x {
            self.tab_motion.set_offset(gpui::point(x, offset.y));
        }
    }

    /// Records that `id` should be brought into view. The actual scroll happens in render, using
    /// that frame's measured bounds, and only once per newly revealed tab so a manual scroll is
    /// never overridden on later frames.
    fn reveal_tab(&mut self, id: TabId) {
        self.tab_motion.cancel();
        self.revealed_tab = Some(id);
    }

    /// Resolves pending reveals: a strip entry that just took keyboard focus, then any tab an
    /// open/activate/cycle asked for. Runs before this frame's layout, so the scroll and the frame
    /// that shows the tab agree.
    fn reveal_pending_tabs(&mut self, window: &mut Window) {
        let focused = self
            .workspace
            .sessions()
            .iter()
            .find(|session| session.state().strip_focus.is_focused(window))
            .map(|session| session.id());
        if focused != self.focused_tab {
            self.focused_tab = focused;
            if focused.is_some() {
                self.revealed_tab = focused;
            }
        }
        let Some(id) = self.revealed_tab else {
            return;
        };
        if self.reveal_tab_in_strip(id) {
            self.revealed_tab = None;
        }
    }

    /// Brings a tab fully into the strip's viewport with the least movement; true when the scroll
    /// position could be decided.
    ///
    /// The tab's place in the row is arithmetic (index × (width + gap)), so this needs no measured
    /// child bounds and never waits a frame for a tab that was just created. Only the viewport
    /// width comes from layout, and every tab strip has one after its first frame.
    fn reveal_tab_in_strip(&mut self, id: TabId) -> bool {
        let Some(index) = self.workspace.position(id) else {
            return true;
        };
        let viewport: f32 = self.tab_scroll.bounds().size.width.into();
        if viewport <= 0.0 {
            return false;
        }
        let step = geometry::TAB_WIDTH + geometry::TAB_GAP;
        let left = index as f32 * step;
        let right = left + geometry::TAB_WIDTH;
        let offset: f32 = self.tab_scroll.offset().x.into();
        let visible_left = -offset;
        let visible_right = visible_left + viewport;
        let target = if left < visible_left {
            -left
        } else if right > visible_right {
            -(right - viewport)
        } else {
            return true;
        };
        // Never past the row's left edge; the lower end is left to GPUI's own clamp, which runs
        // against this frame's freshly laid out content and is therefore not a frame behind.
        let x = target.min(0.0);
        self.tab_motion
            .set_offset(gpui::point(gpui::px(x), gpui::Pixels::ZERO));
        true
    }

    fn focus_strip(&self, id: TabId, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(session) = self.workspace.session(id) {
            let focus = session.state().strip_focus.clone();
            window.focus(&focus, cx);
        }
    }

    /// `Ctrl+W`: closes the active session unless the palette owns the keyboard.
    fn close_active_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette.is_some() {
            return;
        }
        let active = self.workspace.active_id();
        self.close_tab(active, window, cx);
    }

    /// `Ctrl+Tab` / `Shift+Ctrl+Tab`: cycles the active session, wrapping around.
    fn cycle_tab(&mut self, by: isize, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette.is_some() {
            return;
        }
        self.tab_motion.cancel();
        let previous = self.workspace.active_id();
        if let Some(next) = self.workspace.cycle(by) {
            self.follow_page_focus(previous, next, window, cx);
            self.reveal_tab(next);
            cx.notify();
        }
    }

    fn focus_page(&self, id: TabId, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(session) = self.workspace.session(id) {
            let focus = session.state().focus.clone();
            window.focus(&focus, cx);
        }
    }

    /// Moves focus into the incoming page only when it lived in the page that is being left, so
    /// clicking a sidebar row or a tab keeps its own focus. Each session's handle is distinct, so
    /// focus never leaks between pages.
    fn follow_page_focus(
        &self,
        previous: TabId,
        next: TabId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if previous == next {
            return;
        }
        // Switching freezes both session positions at their current presentation, rather than
        // letting a hidden page's old wheel target resume when it is reopened.
        if let Some(session) = self.workspace.session(next) {
            session.state().smooth.cancel();
        }
        let Some(previous) = self.workspace.session(previous) else {
            return;
        };
        previous.state().smooth.cancel();
        let focused = window.focused(cx);
        let in_previous_page = focused.as_ref() == Some(&previous.state().focus)
            || previous.state().focus.contains_focused(window, cx);
        if in_previous_page {
            self.focus_page(next, window, cx);
        }
    }

    /// When a tab switch is triggered by mouse click or page link while a different tab's strip
    /// entry still holds keyboard focus, move focus into the incoming page so the old tab does not
    /// keep a stale focus ring. Keyboard activation on the target tab itself (`id == active`) keeps
    /// its own strip focus.
    fn focus_page_if_other_strip_focused(
        &self,
        active: TabId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let other_strip_focused = self.workspace.sessions().iter().any(|session| {
            session.id() != active
                && (session.state().strip_focus.is_focused(window)
                    || session.state().strip_focus.contains_focused(window, cx))
        });
        if other_strip_focused {
            self.focus_page(active, window, cx);
        }
    }
    /// Collapses or expands the sidebar the way the toggle does, for the layout regression tests
    /// that must prove a collapse does not re-read the repository list.
    #[cfg(test)]
    pub fn toggle_sidebar_for_test(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let reduced = cx.theme().reduced_motion || cx.reduce_motion();
        self.sidebar_state.toggle(
            cx.background_executor().now(),
            window.viewport_size().width.into(),
            reduced,
        );
        cx.notify();
    }

    /// Whether the palette is open, inspected by the palette tests.
    #[cfg(test)]
    pub fn palette_open(&self) -> bool {
        self.palette.is_some()
    }

    #[cfg(test)]
    pub fn palette_cursor(&self) -> usize {
        self.palette.as_ref().map_or(0, |session| session.cursor)
    }

    #[cfg(test)]
    pub fn palette_result_count(&self, cx: &App) -> usize {
        self.palette
            .as_ref()
            .map_or(0, |session| session.shown(cx).len())
    }

    #[cfg(test)]
    pub(crate) fn palette_has_result_for_test(&self, label: &str, cx: &App) -> bool {
        self.palette
            .as_ref()
            .is_some_and(|session| session.shown(cx).iter().any(|row| row.label == label))
    }

    #[cfg(test)]
    pub(crate) fn palette_search_status_for_test(&self) -> Option<&str> {
        let session = self.palette.as_ref()?;
        session.search.status(&session.last_query)
    }

    #[cfg(test)]
    pub fn palette_input(&self) -> gpui::Entity<ely_core::forms::TextInput> {
        self.palette
            .as_ref()
            .expect("the palette is open")
            .input
            .clone()
    }

    #[cfg(test)]
    pub fn palette_composing(&self, window: &mut Window, cx: &mut App) -> bool {
        self.palette
            .as_ref()
            .is_some_and(|session| session.composing(window, cx))
    }

    #[cfg(test)]
    pub fn palette_scroll_offset(&self) -> Point<gpui::Pixels> {
        self.palette
            .as_ref()
            .map_or(Point::default(), |session| session.scroll.offset())
    }

    /// Opens the palette over the shell. Closing gives focus back to the search entry.
    /// Whether the collapsed More menu is open, for tests and keyboard dismissal.
    #[cfg(test)]
    pub fn sidebar_menu_open(&self) -> bool {
        self.sidebar_menu
    }

    /// Opens the collapsed More menu at its first entry and focuses it.
    pub fn open_sidebar_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sidebar_menu = true;
        self.sidebar_menu_cursor = 0;
        self.sidebar_state.menu_open.set(true);
        window.focus(&self.sidebar_menu_focus, cx);
        cx.notify();
    }

    /// Moves the menu highlight, wrapping over the four enabled entries (New stays disabled).
    pub fn move_sidebar_menu_cursor(&mut self, by: isize, cx: &mut Context<Self>) {
        const ENABLED: [usize; 4] = [0, 1, 2, 3];
        let at = ENABLED
            .iter()
            .position(|&i| i == self.sidebar_menu_cursor)
            .unwrap_or(0) as isize;
        let next = (at + by).rem_euclid(ENABLED.len() as isize) as usize;
        self.sidebar_menu_cursor = ENABLED[next];
        cx.notify();
    }

    /// Runs the highlighted menu entry, if it is one of the enabled destinations or the theme
    /// toggle.
    pub fn pick_sidebar_menu_cursor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let target = match self.sidebar_menu_cursor {
            0 => Some(Route::Notifications),
            1 => Some(Route::Issues),
            2 => Some(Route::PullRequests),
            _ => None,
        };
        if self.sidebar_menu_cursor == 3 {
            self.close_sidebar_menu(window, cx);
            self.toggle_theme(window, cx);
            return;
        }
        self.pick_sidebar_menu(target, window, cx);
    }

    /// Runs one menu destination, closing the menu first so focus and the panel both settle
    /// before navigation.
    pub fn pick_sidebar_menu(
        &mut self,
        target: Option<Route>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_sidebar_menu(window, cx);
        if let Some(target) = target {
            self.navigate(target, window, cx);
        }
    }

    /// Toggles the Ely theme between light and dark in place. The mode change never touches the
    /// global font overrides: `Theme::set_mode` repaints with the new palette while `font_family`
    /// and `mono_family` (Noto Sans SC / Google Sans Code) stay exactly as startup set them.
    /// No page state is lost — only the theme global and the windows it repaints change. On
    /// Windows the installed native caption is recolored in place so the title bar follows the
    /// switch instead of staying in the startup palette.
    #[cfg_attr(not(target_os = "windows"), allow(unused_variables))]
    pub fn toggle_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let next = if cx.theme().is_dark() {
            ely_core::theme::Mode::Light
        } else {
            ely_core::theme::Mode::Dark
        };
        ely_core::theme::Theme::set_mode(next, cx);
        #[cfg(target_os = "windows")]
        crate::platform::caption::set_theme(window, cx.theme());
        cx.notify();
    }

    /// Closes the collapsed More menu and returns focus to its trigger.
    pub fn close_sidebar_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.sidebar_menu {
            return;
        }
        self.sidebar_menu = false;
        self.sidebar_state.menu_open.set(false);
        window.focus(&self.sidebar_more_focus, cx);
        cx.notify();
    }

    /// The current account's already-open Issue and pull-request sessions, with the titles their
    /// mounted pages have already read. Only the visible workspace is consulted, so the palette can
    /// never offer another account's tabs, and no read starts just to build this list.
    fn open_palette_tabs(&self, cx: &App) -> Vec<palette::OpenTab> {
        self.workspace
            .sessions()
            .iter()
            .filter_map(|session| match session.route() {
                Route::Issue { .. } | Route::PullRequest { .. } => Some(palette::OpenTab {
                    route: session.route().clone(),
                    known_title: self
                        .pages
                        .get(&session.id())
                        .and_then(|page| page.work_item(cx))
                        .map(|(title, _)| title.to_owned()),
                }),
                _ => None,
            })
            .collect()
    }

    pub fn open_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.tab_motion.cancel();
        self.repo_smooth.cancel();
        self.workspace.active().state().smooth.cancel();
        if self.palette.is_some() {
            return;
        }
        // Only one overlay at a time: an open More menu closes before the palette takes focus.
        self.close_sidebar_menu(window, cx);
        // The palette returns focus to the entry, not to whatever transient node holds it.
        window.focus(&self.search_focus, cx);
        let open = self.open_palette_tabs(cx);
        let services = self
            .accounts
            .as_ref()
            .and_then(|weak| weak.upgrade())
            .and_then(|accounts| accounts.read(cx).services());
        let mut session = palette::Session::new(window, cx, &self.repositories, &open, services);
        let input = session.input.clone();
        session.changed = Some(cx.subscribe(&input, |shell, _, event: &InputEvent, cx| {
            if *event == InputEvent::Changed
                && let Some(session) = shell.palette.as_mut()
            {
                session.sync(cx);
                cx.notify();
            }
        }));
        // Keys are intercepted before bindings so the query field's own Enter binding cannot run a
        // row, and so an input-method composition can keep Enter for its candidate list.
        let this = cx.weak_entity();
        session.keys = Some(cx.intercept_keystrokes(move |event, window, cx| {
            let _ = this.update(cx, |shell, cx| shell.on_palette_key(event, window, cx));
        }));
        self.palette = Some(session);
        cx.notify();
    }

    /// Handles the palette's keys before bindings; returns without consuming anything it does not own.
    fn on_palette_key(
        &mut self,
        event: &gpui::KeystrokeEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self.palette.as_ref() else {
            return;
        };
        let key = &event.keystroke.key;
        if session.composing(window, cx) {
            return;
        }
        let input_focused = session.input.read(cx).focus_handle(cx).is_focused(window);
        // The highlight the last frame drew (it clamps the stored cursor) and the action it listed
        // there. Enter only runs that row, so a change between the frame and the keypress cannot
        // run another one.
        let highlighted = session.rendered_cursor;
        let rendered = session.rendered.get(highlighted).cloned();
        let modifiers = event.keystroke.modifiers;
        if modifiers.alt
            && !modifiers.control
            && !modifiers.platform
            && !modifiers.shift
            && let Ok(number @ 1..=7) = key.parse::<usize>()
        {
            cx.stop_propagation();
            let category = number
                .checked_sub(2)
                .map(|index| crate::github::search::Category::ALL[index]);
            self.select_palette_category(category, window, cx);
            return;
        }
        match key.as_str() {
            "escape" => {
                cx.stop_propagation();
                self.close_palette(cx);
            }
            "up" | "down" if input_focused => {
                cx.stop_propagation();
                let by = if event.keystroke.key == "up" { -1 } else { 1 };
                self.move_palette_cursor(by, cx);
            }
            "enter" if input_focused => {
                cx.stop_propagation();
                self.pick_palette(highlighted, rendered.as_ref(), window, cx);
            }
            _ => {}
        }
    }

    fn select_palette_category(
        &mut self,
        category: Option<crate::github::search::Category>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(session) = self.palette.as_mut()
            && session.search.category != category
        {
            let query = session.query(cx);
            session.last_query = query.clone();
            session.search.category = category;
            session.search.reset();
            session.reset_cursor();
            session.search.start(&query, 1, true, cx);
            let focus = session.input.read(cx).focus_handle(cx);
            window.focus(&focus, cx);
            cx.notify();
        }
    }

    /// Wraps the highlight by `by` and keeps it in view.
    fn move_palette_cursor(&mut self, by: isize, cx: &mut Context<Self>) {
        if let Some(session) = self.palette.as_mut() {
            let rows = session.shown(cx);
            let entries = palette::ordered_layout(&rows, 0..rows.len());
            session.move_cursor(by, rows.len(), &entries);
        }
        cx.notify();
    }

    fn pick_palette(
        &mut self,
        position: usize,
        expected: Option<&palette::Action>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self.palette.as_mut() else {
            return;
        };
        let rows = session.shown(cx);
        // A click or Enter names the action the user saw. Resolve that identity in the current
        // results so a refresh between the frame and the input cannot run a different row; once
        // the action is gone, nothing runs instead of whatever moved into its place.
        let action = match expected {
            Some(expected) => match palette::still_offered(expected, &rows) {
                Some(action) => Some(action),
                // The row the frame highlighted is gone. Run nothing and leave the palette open so
                // the next frame can show the refreshed results.
                None => return,
            },
            None => rows
                .get(position.min(rows.len().saturating_sub(1)))
                .map(|row| &row.action),
        };
        match action {
            Some(palette::Action::Local(value)) => self.run_command(value, window, cx),
            Some(palette::Action::Open(target)) => {
                match palette::destination(target.clone(), self.active_account()) {
                    palette::Destination::Native(route) => {
                        self.navigate(route, window, cx);
                    }
                    palette::Destination::Browser(url) => {
                        self.close_palette(cx);
                        cx.open_url(url.as_str());
                    }
                }
            }
            None if session.search.category.is_none() => self.close_palette(cx),
            None => {}
        }
    }

    /// Closes the palette. Focus returns to the search entry on the next frame, so it is never
    /// left on a card that just left the tree.
    pub fn close_palette(&mut self, cx: &mut Context<Self>) {
        let Some(mut session) = self.palette.take() else {
            return;
        };
        scroll::cancel_region(&mut session.bars, &session.smooth);
        self.restore_focus = true;
        cx.notify();
    }

    /// Runs a local palette command through the shell's open-or-activate path.
    pub fn run_command(&mut self, value: &str, window: &mut Window, cx: &mut Context<Self>) {
        // An open-tab command focuses the session it names and nothing else. It is resolved against
        // the current workspace, so a value from another account or one whose tab has gone can
        // never create a duplicate tab or read a resource this workspace does not hold.
        if let Some(target) = palette::open_route(value) {
            let key = target.key();
            let exists = self
                .workspace
                .sessions()
                .iter()
                .any(|session| session.route().key() == key);
            if exists {
                self.navigate(target, window, cx);
            } else {
                self.close_palette(cx);
            }
            return;
        }
        let route = match value {
            "nav:home" => Some(Route::Home),
            "nav:settings" => Some(Route::Settings),
            "nav:profile" if self.active_account().is_some() => Some(Route::Profile),
            "nav:notifications" => Some(Route::Notifications),
            "nav:issues" => Some(Route::Issues),
            "nav:pull-requests" => Some(Route::PullRequests),
            // Repository commands come from the same current-account list the sidebar draws, so
            // the palette cannot reach a resource the sidebar does not have.
            other => match other.strip_prefix("repo:") {
                Some(full_name) => self
                    .repositories
                    .iter()
                    .find(|repo| repo.full_name.eq_ignore_ascii_case(full_name))
                    .map(Route::repository),
                None => None,
            },
        };
        match route {
            Some(route) => {
                self.navigate(route, window, cx);
            }
            None => { /* Not reachable: the card only offers known values. */ }
        }
    }

    /// Maps the controller's repository state to the sidebar's status and its one explicit refresh
    /// action. The Refresh here is scoped to this list; the fixed tab-toolbar Refresh stays disabled
    /// and unrelated.
    /// A concise empty state for a genuinely complete, empty list. It is not an error and carries
    /// no completeness narration; it only says there is nothing to list for this account.
    fn repository_empty_notice(&self, cx: &App) -> Option<gpui::AnyElement> {
        // Only a genuinely complete, empty list gets this; a failed or partial read never does.
        match &self.account_state.repositories.preview {
            RepositoryPreview::Ready(outcome)
                if outcome.repositories.is_empty()
                    && outcome.readiness == crate::domain::repo::ReposReadiness::Complete
                    && self.account_state.repositories.origin == RepositoryListOrigin::Network => {}
            _ => return None,
        }
        let theme = cx.theme();
        Some(
            div()
                .debug_selector(|| "repo-empty".to_string())
                .pl(px(geometry::SIDEBAR_PADDING + 8.0))
                .pr_2()
                .py_0p5()
                .text_size(theme.text_size(ely_core::theme::TextSize::Xs))
                .text_color(theme.colors.fg_subtle)
                .child("No repositories are visible to this account.")
                .into_any_element(),
        )
    }

    /// The avatar element for one identity. It uses the decoded picture when the controller already
    /// has it, otherwise the stable initials fallback; an unknown key queues one fetch through the
    /// controller, so persistent repaints do not refetch. The size is passed by the caller so the
    /// sidebar's expansion animation keeps working with a real picture.
    fn avatar_element(
        &self,
        id: &str,
        selector: &str,
        name: &str,
        key: Option<crate::app::avatar::AvatarKey>,
        slot: avatar::AvatarSlot,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let image = match (&key, self.accounts.as_ref().and_then(|weak| weak.upgrade())) {
            (Some(key), Some(accounts)) => {
                let state = accounts.update(cx, |accounts, _| accounts.avatar(key.clone()));
                match state {
                    crate::app::avatar::AvatarState::Ready(image) => {
                        Some(gpui::ImageSource::Image(image))
                    }
                    _ => None,
                }
            }
            _ => None,
        };
        self::avatar::avatar(
            avatar::AvatarView {
                id,
                selector,
                image,
                name,
                slot,
                shape: avatar::AvatarShape::Circle,
            },
            cx,
        )
    }

    /// Maps the controller's repository state to the fixed line the sidebar may show above the
    /// repository viewport. A complete list produces nothing: there is no aggregate title, success
    /// narration or permanent refresh control, because the list loads itself and every group counts
    /// itself. Loading shows a light indicator, a partial read keeps its reason visible, and only a
    /// real failure offers a retry that disappears with the failure.
    fn repository_list_status(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let state = &self.account_state.repositories;
        let loading = matches!(state.preview, RepositoryPreview::Loading)
            || self
                .accounts
                .as_ref()
                .and_then(gpui::WeakEntity::upgrade)
                .is_some_and(|accounts| accounts.read(cx).repositories_loading());
        if loading {
            return sidebar::repository_status(
                &sidebar::RepositoryStatus {
                    message: None,
                    warning: false,
                    loading: true,
                    retry: None,
                },
                cx,
            );
        }
        let mut retry: Option<sidebar::SharedRun> = None;
        let (mut message, mut warning) = match &state.preview {
            // A complete list says nothing extra; a partial one keeps its rows usable and also
            // offers a scoped retry, because omitted pages otherwise cannot be reached again until
            // an unrelated account operation changes the authorization.
            RepositoryPreview::Ready(outcome) => {
                let readiness = &outcome.readiness;
                if matches!(
                    readiness,
                    crate::domain::repo::ReposReadiness::Partial { .. }
                ) {
                    retry = self.accounts.clone().map(|accounts| {
                        std::rc::Rc::new(move |_: &mut gpui::Window, cx: &mut gpui::App| {
                            let _ = accounts.update(cx, |accounts, cx| accounts.refresh(cx));
                        })
                            as std::rc::Rc<dyn Fn(&mut gpui::Window, &mut gpui::App)>
                    });
                }
                match sidebar::partial_status(outcome) {
                    Some((warning, message)) => (Some(message), warning),
                    None => (None, false),
                }
            }
            RepositoryPreview::Failed(message) => {
                // A failed read is recoverable, so it keeps a scoped retry while it is on screen.
                retry = self.accounts.clone().map(|accounts| {
                    std::rc::Rc::new(move |_: &mut gpui::Window, cx: &mut gpui::App| {
                        let _ = accounts.update(cx, |accounts, cx| accounts.refresh(cx));
                    }) as std::rc::Rc<dyn Fn(&mut gpui::Window, &mut gpui::App)>
                });
                (Some(message.clone()), true)
            }
            RepositoryPreview::Loading => (None, false),
            // Idle after an account change or a discarded read: no action slot, just the reason the
            // list is empty right now. The automatic load below replaces this without user input.
            RepositoryPreview::Idle(message) => (Some(message.clone()), false),
        };
        // A replayed snapshot is not a live complete read: say so, keep any partial-completeness
        // detail, and offer the same scoped retry so the user can re-read once back online. It is
        // not a failure, so a complete cached list stays informational.
        if let Some(historical) = state.historical_status() {
            let partial = matches!(
                &state.preview,
                RepositoryPreview::Ready(outcome)
                    if matches!(
                        outcome.readiness,
                        crate::domain::repo::ReposReadiness::Partial { .. }
                    )
            );
            message = Some(match message {
                Some(detail) => format!("{historical}. {detail}"),
                None => historical,
            });
            warning = partial;
            if retry.is_none() {
                retry = self.accounts.clone().map(|accounts| {
                    std::rc::Rc::new(move |_: &mut gpui::Window, cx: &mut gpui::App| {
                        let _ = accounts.update(cx, |accounts, cx| accounts.refresh(cx));
                    }) as std::rc::Rc<dyn Fn(&mut gpui::Window, &mut gpui::App)>
                });
            }
        }
        sidebar::repository_status(
            &sidebar::RepositoryStatus {
                message,
                warning,
                loading: false,
                retry,
            },
            cx,
        )
    }

    fn sidebar(&mut self, window: &mut Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        let this = cx.entity();
        let route = self.workspace.route().clone();
        // One presentation decision for the whole footer: the compact More entries during the
        // critical band and during mode transitions, the four entries once clearly expanded.
        let footer_compact = self.sidebar_state.footer_compact();
        // Leaving the compact presentation unmounts both the More trigger and its panel. Drop the
        // menu state and put focus on a control that stays mounted, or the shell's Tab interceptor
        // would keep treating an invisible menu as open.
        if !footer_compact && self.sidebar_menu {
            self.close_sidebar_menu(window, cx);
            window.focus(&self.root_focus, cx);
        }
        let frame = self.sidebar_state.frame;
        let nav_metrics = sidebar::nav_metrics(frame.expansion, window.rem_size(), cx);

        let active_item = match &route {
            Route::Home => Some(sidebar_active::Item::Home),
            Route::Settings => Some(sidebar_active::Item::Settings),
            Route::Repository { .. } => self
                .repositories
                .iter()
                .find(|repo| route.is_repository(repo))
                .map(|repo| sidebar_active::Item::Repo(repo.id)),
            _ => None,
        };
        let sidebar_active = self.sidebar_active.clone();
        let measurements = sidebar_active.measure(active_item);
        let selection = |item| sidebar_active::RowSelection {
            motion: &sidebar_active,
            measurements: &measurements,
            item,
        };
        let home = {
            let this = this.clone();
            sidebar::nav_row(
                "nav-home",
                IconName::House,
                "Home",
                nav_metrics,
                selection(sidebar_active::Item::Home),
                move |window, cx| {
                    this.update(cx, |shell, cx| {
                        shell.navigate(Route::Home, window, cx);
                    });
                },
                cx,
            )
        };
        let settings = {
            let this = this.clone();
            sidebar::nav_row(
                "nav-settings",
                IconName::Settings,
                "Settings",
                nav_metrics,
                selection(sidebar_active::Item::Settings),
                move |window, cx| {
                    this.update(cx, |shell, cx| {
                        shell.navigate(Route::Settings, window, cx);
                    });
                },
                cx,
            )
        };
        let nav = div()
            .flex()
            .flex_col()
            .flex_none()
            .gap_0p5()
            .children([home, settings])
            .into_any_element();

        // The repository list has no aggregate `Repositories (N)` title. Only state the user must
        // know (loading, partial, failed, empty, pin-save failure) keeps a fixed line above the
        // viewport; the per-group counts live on the titles that scroll with their rows.
        let status_line = self.repository_list_status(cx);
        let empty_notice = self.repository_empty_notice(cx);
        let pin_error = self
            .accounts
            .as_ref()
            .and_then(|accounts| accounts.upgrade())
            .is_some_and(|accounts| accounts.read(cx).repository_pin_save_failed())
            .then(|| {
                sidebar::repository_status(
                    &sidebar::RepositoryStatus {
                        message: Some("Could not save the repository pin. Try again.".into()),
                        warning: true,
                        loading: false,
                        retry: None,
                    },
                    cx,
                )
            })
            .flatten();
        let status_band = (status_line.is_some() || empty_notice.is_some() || pin_error.is_some())
            .then(|| {
                div()
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .children(empty_notice)
                    .children(status_line)
                    .children(pin_error)
                    .into_any_element()
            });

        let account = self
            .account_state
            .repositories
            .account
            .as_ref()
            .filter(|account| Some(*account) == self.account_state.active.as_ref());
        let host = account.map_or("github.com", |account| account.host.as_str());
        let groups = sidebar_repositories::groups(
            &self.repositories,
            account.map(|account| account.id),
            &self.repo_pins,
        );
        let pin_scope = account
            .zip(self.accounts.as_ref())
            .filter(|_| frame.expansion == 1.0);
        let mut focused_row = None;
        let mut rows = Vec::with_capacity(self.repositories.len() + groups.len());
        for group in groups {
            if frame.expansion > 0.0 && !group.label.is_empty() {
                rows.push(sidebar::repository_group_heading(
                    group.label,
                    group.count(),
                    frame.expansion,
                    cx,
                ));
            }
            for index in group.rows {
                let repo = &self.repositories[index];
                let this = this.clone();
                let target = Route::repository(repo);
                let focus = &self.repo_focus[index];
                let pin = pin_scope.map(|(account, accounts)| {
                    let (account, accounts, repo_id) = (account.clone(), accounts.clone(), repo.id);
                    sidebar::RepoPinView {
                        focus: &self.repo_pin_focus[index],
                        pinned: self.repo_pins.contains(&repo_id),
                        run: Box::new(move |_, cx| {
                            let _ = accounts.update(cx, |accounts, cx| {
                                accounts.toggle_repository_pin(account.clone(), repo_id, cx)
                            });
                        }),
                    }
                });
                if focus.is_focused(window)
                    || pin.as_ref().is_some_and(|pin| pin.focus.is_focused(window))
                {
                    focused_row = Some(rows.len());
                }
                rows.push(sidebar::repo_row(
                    sidebar::RepoRowView {
                        index,
                        repo,
                        avatar: self.avatar_element(
                            &format!("repo-{}", repo.id),
                            &format!("repo-avatar-image-{index}"),
                            &repo.owner.login,
                            avatar::owner_key(&repo.owner, host),
                            avatar::AvatarSlot::Size(ely_core::theme::AvatarSize::Xs),
                            cx,
                        ),
                        focus,
                        frame,
                        selection: selection(sidebar_active::Item::Repo(repo.id)),
                        pin,
                        run: Box::new(move |window, cx| {
                            let target = target.clone();
                            this.update(cx, |shell, cx| {
                                shell.navigate(target, window, cx);
                            });
                        }),
                    },
                    cx,
                ));
            }
        }
        // The scroll handle resolves the focused row against the new layout in prepaint, including
        // any owner headings and rows that moved after pinning or opening the rail.
        if focused_row != self.revealed_row {
            if let Some(index) = focused_row {
                self.repo_smooth.cancel();
                self.repo_scroll.scroll_to_item(index);
            }
            self.revealed_row = focused_row;
        }
        let repo_bar = scroll::Bar {
            target: &self.repo_smooth,
            id: scroll::BarId {
                owner: cx.entity_id(),
                name: "repo-scrollbar",
                axis: gpui::Axis::Vertical,
            },
            placement: scroll::Placement::overlay(1.5, 8.0),
            style: scroll::Style::DEFAULT,
            opacity: self.repo_bars.opacity(self.tab_now_ms()),
            on_drag: {
                let this = cx.entity();
                Rc::new(move |axis, dragging, _, cx| {
                    this.update(cx, |shell, cx| {
                        let reduced = cx.theme().reduced_motion || cx.reduce_motion();
                        if shell.repo_bars.drag(
                            &shell.repo_smooth,
                            axis,
                            dragging,
                            shell.tab_now_ms(),
                            reduced,
                        ) {
                            cx.notify();
                        }
                    });
                })
            },
        }
        .render(cx);
        let repositories = sidebar::repository_group(
            rows,
            &self.repo_scroll,
            self.repo_smooth.clone(),
            repo_bar,
            {
                let this = cx.entity();
                move |hovered, cx| {
                    this.update(cx, |shell, cx| {
                        let reduced = cx.theme().reduced_motion || cx.reduce_motion();
                        if shell.repo_bars.hover(hovered, shell.tab_now_ms(), reduced) {
                            cx.notify();
                        }
                    });
                }
            },
            cx,
        );

        // The account row is the real `/user` identity of the active account. Logged out, it is an
        // honest sign-in entry: no name, login, status or profile route is invented.
        let display = self.active_account().map(|summary| {
            let name = summary
                .identity
                .display_name
                .as_deref()
                .filter(|name| !name.trim().is_empty())
                .unwrap_or(&summary.identity.login)
                .to_string();
            sidebar::AccountDisplay::new(name, summary.identity.login.clone())
        });
        // The account avatar interpolates with the sidebar's expansion, so it keeps its animated
        // size while showing the real picture once it is decoded.
        let account_subject = self.active_account().map(|summary| {
            let name = summary
                .identity
                .display_name
                .as_deref()
                .filter(|name| !name.trim().is_empty())
                .unwrap_or(&summary.identity.login)
                .to_string();
            (name, avatar::account_key(&summary.identity))
        });
        let account_avatar = account_subject.map(|(name, key)| {
            let rems = avatar::AvatarSlot::Rems(sidebar::account_avatar_rems(frame.expansion, cx));
            self.avatar_element("account", "sidebar-account-avatar", &name, key, rems, cx)
        });
        let account = {
            let profile_this = this.clone();
            let notifications_this = this.clone();
            let target = if self.active_account().is_some() {
                Some(Route::Profile)
            } else {
                None
            };
            sidebar::account_row(
                display,
                account_avatar,
                // The account row is the signed-in identity, not a page-selection item. Its own
                // Profile page therefore keeps the avatar/current identity but does not draw the
                // navigation selection lane that Home/Settings/repository rows use.
                false,
                frame,
                move |window, cx| {
                    let target = target.clone();
                    profile_this.update(cx, |shell, cx| match target {
                        Some(target) => {
                            shell.navigate(target, window, cx);
                        }
                        None => {
                            // Signed out: the same reachable sign-in path as the palette, so the
                            // entry does something honest instead of opening a fake profile.
                            shell.navigate(Route::Settings, window, cx);
                            shell.focus_accounts_form(window, cx);
                        }
                    });
                },
                // The bell carries the Notifications navigation the removed quick action owned.
                Box::new(move |window, cx| {
                    notifications_this.update(cx, |shell, cx| {
                        shell.navigate(Route::Notifications, window, cx);
                    });
                }),
                cx,
            )
        };

        let quarter = |name: &'static str,
                       icon: IconName,
                       label: &'static str,
                       target: Option<Route>,
                       active: bool,
                       this: gpui::Entity<Self>| {
            sidebar::quarter_button(
                name,
                icon,
                label,
                active,
                target.is_none(),
                move |window, cx| {
                    let Some(target) = target.clone() else {
                        return;
                    };
                    this.update(cx, |shell, cx| {
                        shell.navigate(target, window, cx);
                    });
                },
                cx,
            )
        };
        let quarters = if footer_compact {
            sidebar::overflow(
                sidebar::OverflowMenuView {
                    shell: this.clone(),
                    route: &route,
                    focus: &self.sidebar_more_focus,
                    menu_focus: &self.sidebar_menu_focus,
                    open: self.sidebar_state.menu_open.clone(),
                    menu_open: self.sidebar_menu,
                    cursor: self.sidebar_menu_cursor,
                    viewport: window.viewport_size(),
                },
                cx,
            )
        } else {
            let this_for_theme = this.clone();
            sidebar::quarter_row([
                // The old Notifications shortcut is now the theme toggle; the bell moved to the
                // account status position, so nothing is lost and no route is dropped.
                sidebar::quarter_button(
                    "theme-toggle",
                    if cx.theme().is_dark() {
                        IconName::Sun
                    } else {
                        IconName::Moon
                    },
                    if cx.theme().is_dark() {
                        "Light theme"
                    } else {
                        "Dark theme"
                    },
                    false,
                    false,
                    {
                        let this = this_for_theme.clone();
                        move |window, cx| {
                            this.update(cx, |shell, cx| shell.toggle_theme(window, cx));
                        }
                    },
                    cx,
                ),
                quarter(
                    "issues",
                    IconName::CircleDot,
                    "Issues",
                    Some(Route::Issues),
                    route == Route::Issues,
                    this.clone(),
                ),
                quarter(
                    "pull-requests",
                    IconName::GitPullRequest,
                    "Pull requests",
                    Some(Route::PullRequests),
                    route == Route::PullRequests,
                    this.clone(),
                ),
                // New has no approved resource list this round: named, disabled, does nothing.
                quarter("new", IconName::Plus, "New", None, false, this.clone()),
            ])
        };

        let active_layer = self.sidebar_active.layer(
            measurements,
            sidebar_active::LayerStyle {
                scroll: self.repo_scroll.clone(),
                radius: cx
                    .theme()
                    .radius(ely_core::theme::Radius::Md)
                    .to_pixels(window.rem_size()),
                reduced: cx.theme().reduced_motion || cx.reduce_motion(),
                now: self.tab_now_ms(),
                color: cx.theme().colors.active,
            },
        );
        sidebar::sidebar(
            active_layer,
            nav,
            status_band,
            repositories,
            account,
            quarters,
            frame,
            cx,
        )
    }

    /// Opens the Add account form and focuses the masked PAT field, used by the logged-out
    /// sidebar entry so it lands on a real control instead of an empty page.
    pub fn focus_accounts_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.workspace.active_id();
        if let Some(crate::app::pages::MountedPage::Settings(view)) = self.pages.get(&id) {
            let binding = view.read(cx).binding.clone();
            binding.update(cx, |binding, cx| {
                binding.open(crate::ui::settings::FormMode::Add, window, cx);
                if matches!(binding.mode, Some(crate::ui::settings::FormMode::Add)) {
                    let input_focus = gpui::Focusable::focus_handle(binding.input.read(cx), cx);
                    window.defer(cx, move |window, cx| window.focus(&input_focus, cx));
                }
            });
        }
    }

    /// The island: the session tab strip, then the active page's own scroll area.
    fn island(&mut self, window: &mut Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = cx.theme();
        let colors = theme.colors.clone();
        let (surface, border, fg) = (colors.surface, colors.border, colors.fg);
        let outside = crate::ui::surface::window(&colors);
        let strip = self.tab_strip(window, cx);
        let settings_route = self.workspace.route() == &Route::Settings;
        let session_id = self.workspace.active_id();
        let pull_request_route = matches!(self.workspace.route(), Route::PullRequest { .. });
        let mounted = self.mounted_page(session_id, window, cx);
        let outer_scroll = mounted.is_none();
        let page_bar = settings_route && mounted.is_none();
        let (body, scroll, smooth, focus) = {
            let session = self.workspace.active();
            (
                mounted.unwrap_or_else(|| page::page(session, cx)),
                session.state().scroll.clone(),
                session.state().smooth.clone(),
                session.state().focus.clone(),
            )
        };
        let session_id_value = session_id.get();
        // Settings › Accounts is not a second scrolling stack: it is the session's page region, so
        // its bar targets the very `Motion` the page's wheel overlay already drives. One handle,
        // one easing, one fade and one drag owner; nothing here re-implements `ui::scroll`.
        let now = self.tab_now_ms();
        let settings_bar = if page_bar {
            let owner = cx.entity_id();
            let bars = self
                .workspace
                .state_mut(session_id)
                .expect("the active session is present");
            let opacity = bars.bars.opacity(now);
            let on_drag = account_scroll_drag(cx.entity(), session_id);
            Some(
                scroll::Bar {
                    target: &bars.smooth,
                    id: scroll::BarId {
                        owner,
                        name: "settings-scrollbar-y",
                        axis: gpui::Axis::Vertical,
                    },
                    placement: scroll::Placement::overlay(1.5, 8.0),
                    style: scroll::Style::DEFAULT,
                    opacity,
                    on_drag,
                }
                .render(cx),
            )
        } else {
            None
        };

        let page_region = div()
            .debug_selector(|| "island-scroll-region".to_string())
            .relative()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .h_full()
            .child(
                // One element per session id, so element state never carries over
                // between pages.
                div()
                    .id(("island-page", session_id_value))
                    .debug_selector(|| "island-page".to_string())
                    .size_full()
                    .when(!pull_request_route, |page| page.overflow_y_scroll())
                    // Content never paints past the island's right edge; wide text is
                    // cut inside.
                    .overflow_x_hidden()
                    .when(!pull_request_route, |page| page.track_scroll(&scroll))
                    .track_focus(&focus)
                    .when(page_bar, |page| {
                        // The account page region owns one `Bars`: its bar only shows while
                        // the pointer is inside this region, exactly like the sidebar and
                        // the tab strip.
                        page.on_hover(cx.listener(|shell, hovered: &bool, _, cx| {
                            let reduced = cx.theme().reduced_motion || cx.reduce_motion();
                            let now = shell.tab_now_ms();
                            let id = shell.workspace.active_id();
                            if let Some(state) = shell.workspace.state_mut(id)
                                && state.bars.hover(*hovered, now, reduced)
                            {
                                cx.notify();
                            }
                        }))
                    })
                    .child(body),
            )
            .when(outer_scroll, |region| {
                region.child(scroll::wheel_overlay("page", gpui::Axis::Vertical, smooth))
            })
            .children(settings_bar)
            .children(self.work_reference_status(cx));

        let island_body = div()
            .debug_selector(|| "island-body".to_string())
            .relative()
            .flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .w_full()
            .child(page_region);

        let frame = div()
            .debug_selector(|| "island".to_string())
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            // The island's own corner; the inset keeps it clear of the window's edge.
            // Keep the 1px layout border in `surface` here and let `rounded_island` paint the
            // visible border ring once after corner clipping, avoiding double-blended border
            // anti-aliasing at fractional DPI scales.
            .rounded(px(geometry::ISLAND_RADIUS))
            .border_1()
            .border_color(surface)
            .bg(surface)
            .text_color(fg)
            .overflow_hidden()
            .child(strip)
            .child(island_body);
        // GPUI 0.3.10 only has rectangular `ContentMask` bounds: `rounded` + `overflow_hidden`
        // draws a rounded surface but clips children to a rectangle, so a child that fills the
        // bottom edge (the language bar) keeps painting square over the corner arcs. The wrapper
        // erases only those corner squares and repaints the outline, leaving layout, hit targets,
        // scrolling and window-fitted tooltips on their own geometry.
        island::rounded_island(frame.into_any_element(), outside, border)
    }

    /// The application session strip. Each tab activates its session on click or Enter/Space, its
    /// close affordance closes that session, and a horizontal drag reorders it.
    fn tab_strip(&mut self, window: &mut Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        let _ = window;
        let this = cx.entity();
        let active = self.workspace.active_id();
        let pages = &self.pages;
        let entries = self
            .workspace
            .sessions()
            .iter()
            .enumerate()
            .map(|(index, session)| {
                let id = session.id();
                // The shell only reads a title the mounted page has already loaded; an unopened or
                // still loading page leaves the number-only identity in place.
                let item = pages.get(&id).and_then(|page| page.work_item(cx));
                let label = session
                    .route()
                    .tab_label(item.as_ref().map(|(title, _)| *title));
                let select_this = this.clone();
                let select = Rc::new(move |window: &mut Window, cx: &mut App| {
                    select_this.update(cx, |shell, cx| shell.activate_tab(id, window, cx));
                });
                let close_this = this.clone();
                let close = Rc::new(move |window: &mut Window, cx: &mut App| {
                    close_this.update(cx, |shell, cx| shell.close_tab(id, window, cx));
                });
                tabs::Entry {
                    id,
                    index,
                    subject: label.subject,
                    number: label.number,
                    description: label.description,
                    icon: tabs::route_icon(session.route()),
                    status: item.map(|(_, status)| status),
                    active: id == active,
                    focus: session.state().strip_focus.clone(),
                    select,
                    close,
                }
            })
            .collect::<Vec<_>>();

        let on_hover = {
            let this = this.clone();
            Rc::new(move |hovered: bool, _window: &mut Window, cx: &mut App| {
                this.update(cx, |shell, cx| shell.set_tab_hovered(hovered, cx));
            })
        };
        let on_drag_start = {
            let this = this.clone();
            Rc::new(move |id: TabId, alive, window: &mut Window, cx: &mut App| {
                this.update(cx, |shell, cx| {
                    shell.start_tab_drag(id, window, cx);
                    if let Some(drag) = &mut shell.tab_drag {
                        drag.platform_alive = Some(alive);
                    }
                });
            })
        };
        let on_drag_move = {
            let this = this.clone();
            Rc::new(
                move |id: TabId,
                      position: gpui::Point<gpui::Pixels>,
                      window: &mut Window,
                      cx: &mut App| {
                    this.update(cx, |shell, cx| {
                        shell.move_tab_drag(id, position, window, cx)
                    });
                },
            )
        };

        let on_drop = {
            let this = this.clone();
            Rc::new(move |id: TabId, _window: &mut Window, cx: &mut App| {
                this.update(cx, |shell, cx| shell.drop_tab_drag(id, cx));
            })
        };
        let owner = self.tab_strip_owner;
        let opacity = self.tab_bars.opacity(self.tab_now_ms());
        let on_thumb_drag: scroll::OnDragging = {
            let this = cx.entity();
            std::rc::Rc::new(
                move |axis: gpui::Axis, dragging: bool, _window: &mut Window, cx: &mut App| {
                    this.update(cx, |shell, cx| shell.set_thumb_dragging(axis, dragging, cx));
                },
            )
        };
        let scrollbar = scroll::Bar {
            target: &self.tab_motion,
            id: scroll::BarId {
                owner,
                name: "tab-scrollbar",
                axis: gpui::Axis::Horizontal,
            },
            placement: scroll::Placement::BAND,
            style: scroll::Style::DEFAULT,
            opacity,
            on_drag: on_thumb_drag,
        }
        .render(cx);
        let refresh = self.active_refresh_state(cx);
        let on_refresh: tabs::Run = {
            let entity = cx.entity().downgrade();
            Rc::new(move |window, cx| {
                let _ = entity.update(cx, |shell, cx| {
                    shell.refresh_active_page(window, cx);
                });
            })
        };
        let on_toggle_right_sidebar: tabs::Run = {
            let entity = cx.entity().downgrade();
            Rc::new(move |window, cx| {
                let _ = entity.update(cx, |shell, cx| {
                    shell.toggle_right_sidebar(window, cx);
                });
            })
        };
        let view = tabs::View {
            entries,
            scroll: self.tab_scroll.clone(),
            dragging: self.tab_drag.as_ref().map(|drag| drag.id),
            drop_at: self.tab_drag.as_ref().map(|drag| drag.slot),
            toolbar: tabs::toolbar(
                refresh,
                on_refresh,
                self.right_sidebar.open,
                self.right_sidebar_toggle_focus.clone(),
                on_toggle_right_sidebar,
                cx,
            ),
            on_hover,
            on_drag_start,
            on_drag_move,
            on_drop,
        };
        tabs::strip(
            view,
            owner,
            scrollbar,
            scroll::wheel_overlay("tabs", gpui::Axis::Horizontal, self.tab_motion.clone()),
            cx,
        )
    }

    /// Milliseconds since the shell started, the clock the strip's scrollbar fade runs on.
    fn tab_now_ms(&self) -> u64 {
        #[cfg(test)]
        if let Some(pinned) = self.tab_clock_pinned {
            return pinned;
        }
        self.tab_clock.elapsed().as_millis() as u64
    }

    /// Pins the strip's fade clock, so tests can step a fade without sleeping.
    #[cfg(test)]
    pub fn pin_tab_clock(&mut self, ms: u64) {
        self.tab_clock_pinned = Some(ms);
    }

    /// The strip scrollbar's painted opacity, for the fade tests.
    #[cfg(test)]
    pub fn tab_scrollbar_opacity(&mut self) -> f32 {
        self.tab_bars.opacity(self.tab_now_ms())
    }

    /// Drives the strip scrollbar's hover state at an explicit clock value, so the fade can be
    /// stepped without sleeping.
    #[cfg(test)]
    pub fn tab_scrollbar_hover(&mut self, hovered: bool, now: u64) -> bool {
        self.tab_bars.hover(hovered, now, false)
    }

    /// Makes the strip scrollbar fully visible at once, for tests that only need it to exist.
    /// The fade itself is covered by its own test and by the module's unit tests.
    #[cfg(test)]
    pub fn show_tab_scrollbar(&mut self) {
        self.tab_bars.snap(true);
    }

    #[cfg(test)]
    pub fn tab_scrollbar_animating(&self) -> bool {
        self.tab_bars.is_animating()
    }

    /// The tab being dragged, if any.
    #[cfg(test)]
    pub fn tab_drag_id(&self) -> Option<TabId> {
        self.tab_drag.as_ref().map(|drag| drag.id)
    }

    /// The landing slot of the drag in progress, in the coordinate the marker draws in.
    #[cfg(test)]
    pub fn tab_drag_slot(&self) -> Option<usize> {
        self.tab_drag.as_ref().map(|drag| drag.slot)
    }

    /// The index the drag would hand to `Workspace::reorder`.
    #[cfg(test)]
    pub fn tab_drag_target(&self) -> Option<usize> {
        self.tab_drag.as_ref().map(|drag| drag.target)
    }

    /// Starts a tab drag the way the strip's handlers do. The pin keeps the render loop from
    /// treating the absent platform drag as an ended one, so a test can move and drop it itself.
    #[cfg(test)]
    pub fn drag_tab(&mut self, id: TabId, window: &mut Window, cx: &mut Context<Self>) {
        self.start_tab_drag(id, window, cx);
        self.tab_drag_pinned = true;
    }

    #[cfg(test)]
    pub fn drag_tab_to(
        &mut self,
        id: TabId,
        position: gpui::Point<gpui::Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_tab_drag(id, position, window, cx);
    }

    #[cfg(test)]
    pub fn drop_dragged_tab(&mut self, id: TabId, cx: &mut Context<Self>) {
        self.drop_tab_drag(id, cx);
        self.tab_drag_pinned = false;
        self.tab_drag = None;
    }

    #[cfg(test)]
    pub fn cancel_tab_drag(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.tab_drag_pinned = false;
        self.finish_tab_drag(window, cx);
    }

    /// Records whether the pointer is over the strip, which is the only thing that shows the
    /// strip's scrollbar.
    pub(crate) fn set_tab_hovered(&mut self, hovered: bool, cx: &mut Context<Self>) {
        if self
            .tab_bars
            .hover(hovered, self.tab_now_ms(), cx.reduce_motion())
        {
            cx.notify();
        }
    }

    /// The scrollbar thumb being dragged pins the bar on. The render loop clears it once the
    /// platform drag is over, so a drag that ends anywhere (including outside the strip) hands
    /// visibility back to the hover state.
    fn set_thumb_dragging(&mut self, axis: gpui::Axis, dragging: bool, cx: &mut Context<Self>) {
        let target = self.tab_motion.clone();
        if self.tab_bars.drag(
            &target,
            axis,
            dragging,
            self.tab_now_ms(),
            cx.reduce_motion(),
        ) {
            cx.notify();
        }
    }

    fn start_tab_drag(&mut self, id: TabId, window: &mut Window, cx: &mut Context<Self>) {
        self.tab_motion.cancel();
        let Some(index) = self.workspace.position(id) else {
            return;
        };
        self.tab_drag = Some(TabDragState {
            id,
            platform_alive: None,
            slot: index,
            target: index,
            position: gpui::Point::default(),
        });
        // A drag keeps the scrollbar visible and stops a pending reveal from pulling the row back
        // under the pointer.
        self.revealed_tab = None;
        self.focused_tab = None;
        // The fade keeps the bar visible for the whole tab drag through its hold flag, which is
        // independent of the pointer's real hover state and is not a thumb drag.
        if self
            .tab_bars
            .hold(true, self.tab_now_ms(), cx.reduce_motion())
        {
            cx.notify();
        }
        let _ = window;
        cx.notify();
    }

    /// Tracks a dragging tab: recomputes the landing slot from the real viewport and offset, and
    /// scrolls the row when the pointer is held near an edge so tabs beyond the viewport can be
    /// reached. The slot is orientation-only — the tab can never be dropped into the toolbar,
    /// because the viewport is what the arithmetic is measured against.
    fn move_tab_drag(
        &mut self,
        id: TabId,
        position: gpui::Point<gpui::Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(drag) = self.tab_drag.as_ref() else {
            return;
        };
        // The payload's id is authoritative: an id that no longer exists (its tab was closed) ends
        // the drag instead of moving whatever now sits at its old index.
        if drag.id != id || self.workspace.position(id).is_none() {
            self.finish_tab_drag(window, cx);
            return;
        }
        if let Some(drag) = self.tab_drag.as_mut() {
            drag.position = position;
        }
        self.advance_tab_drag();
    }

    /// Advances the drag's edge auto-scroll and landing slot from the retained pointer position.
    /// Called both from `move_tab_drag` (a mouse move) and from the render loop, so holding the
    /// pointer still in an edge zone keeps scrolling toward tabs outside the viewport.
    fn advance_tab_drag(&mut self) {
        let Some(drag) = self.tab_drag.as_ref() else {
            return;
        };
        let Some(from) = self.workspace.position(drag.id) else {
            return;
        };
        let position = drag.position;
        let view = self.tab_scroll.bounds();
        let width: f32 = view.size.width.into();
        if width <= 0.0 {
            return;
        }
        let local: f32 = (position.x - view.left()).into();
        let zone = tabs::EDGE_ZONE;
        let step = if local < zone {
            tabs::EDGE_STEP
        } else if local > width - zone {
            -tabs::EDGE_STEP
        } else {
            0.0
        };
        if step != 0.0 {
            let offset: f32 = self.tab_scroll.offset().x.into();
            let max: f32 = self.tab_scroll.max_offset().x.into();
            let next = (offset + step).clamp(-max, 0.0);
            if next != offset {
                self.tab_motion
                    .set_offset(gpui::point(gpui::px(next), gpui::Pixels::ZERO));
            }
        }
        // `landing_slot` is an insertion slot in the collection as it is currently shown, which is
        // exactly the coordinate the marker draws in. `reorder` removes the dragged session before
        // inserting, so the index it needs shifts left by one for a rightward drag.
        let slot = tabs::landing_slot(
            position.x - view.left(),
            self.tab_scroll.offset().x,
            self.workspace.sessions().len(),
        );
        let target = if slot > from { slot - 1 } else { slot };
        if let Some(drag) = self.tab_drag.as_mut() {
            drag.slot = slot;
            drag.target = target;
        }
    }

    /// Commits a drop: the dragged session moves to its landing slot by id, once.
    fn drop_tab_drag(&mut self, id: TabId, cx: &mut Context<Self>) {
        let Some(drag) = self.tab_drag.as_ref() else {
            return;
        };
        if drag.id != id {
            return;
        }
        self.tab_motion.cancel();
        let target = drag.target;
        // Re-checked here rather than trusting the slot: a closed tab is ignored, and the session
        // keeps its own id, state and route either way.
        if self.workspace.reorder(id, target) {
            self.revealed_tab = None;
            self.reveal_tab(id);
            cx.notify();
        }
    }

    /// Ends a drag without moving anything: the original order and the active session stay as they
    /// were. Also the path for Escape, a lost window focus and a drop outside a valid target.
    fn finish_tab_drag(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dragging = self.tab_drag.take().is_some();
        // Cancelling through Escape (or a lost window focus) must also stop the platform drag, so
        // its lifted preview cannot linger after the shell has already forgotten the drag.
        if cx.has_active_drag() {
            cx.stop_active_drag(window);
        }
        // Released even when no tab drag was recorded any more, so a stale hold can never keep the
        // bar on after a close, a lost activation or a drop outside.
        let held = self
            .tab_bars
            .hold(false, self.tab_now_ms(), cx.reduce_motion());
        if dragging || held {
            cx.notify();
        }
    }

    /// Makes an already open session active, following focus that lived in the previous page and
    /// bringing its tab into the strip's view.
    fn activate_tab(&mut self, id: TabId, window: &mut Window, cx: &mut Context<Self>) {
        let previous = self.workspace.active_id();
        if !self.workspace.activate(id) {
            return;
        }
        if previous != id {
            self.work_references.leave_page();
        }
        self.tab_motion.cancel();
        self.follow_page_focus(previous, id, window, cx);
        self.focus_page_if_other_strip_focused(id, window, cx);
        self.reveal_tab(id);
        cx.notify();
    }

    fn palette(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let mut session = self.palette.take()?;
        let this = cx.entity();
        let weak = cx.weak_entity();
        let input = session.input.entity_id();
        let now = self.tab_now_ms();
        let reduced = cx.theme().reduced_motion || cx.reduce_motion();
        if !cx.has_active_drag() {
            session.bars.settle(&session.smooth, now, reduced);
        }
        let opacity = session.bars.opacity(now);
        if session.bars.is_animating() {
            window.request_animation_frame();
        }
        let hover = {
            let weak = weak.clone();
            Rc::new(move |hovered, cx: &mut App| {
                let _ = weak.update(cx, |shell, cx| {
                    let now = shell.tab_now_ms();
                    if let Some(session) = &mut shell.palette
                        && session.bars.hover(
                            hovered,
                            now,
                            cx.theme().reduced_motion || cx.reduce_motion(),
                        )
                    {
                        cx.notify();
                    }
                });
            })
        };
        let bar = scroll::Bar {
            target: &session.smooth,
            id: scroll::BarId {
                owner: input,
                name: "palette-scrollbar",
                axis: Axis::Vertical,
            },
            placement: scroll::Placement::overlay(1.5, scroll::LIST_BAR_LANE),
            style: scroll::Style::DEFAULT,
            opacity,
            on_drag: Rc::new(move |axis, dragging, _, cx| {
                let _ = weak.update(cx, |shell, cx| {
                    let now = shell.tab_now_ms();
                    if let Some(session) = &mut shell.palette
                        && session.input.entity_id() == input
                        && session.bars.drag(
                            &session.smooth,
                            axis,
                            dragging,
                            now,
                            cx.theme().reduced_motion || cx.reduce_motion(),
                        )
                    {
                        cx.notify();
                    }
                });
            }),
        }
        .render(cx);
        let close = {
            let this = this.clone();
            Rc::new(move |_: &mut Window, cx: &mut App| {
                this.update(cx, |shell, cx| shell.close_palette(cx));
            })
        };
        let moved = {
            let this = this.clone();
            Rc::new(move |by: isize, _: &mut Window, cx: &mut App| {
                this.update(cx, |shell, cx| shell.move_palette_cursor(by, cx));
            })
        };
        let picked = {
            let this = this.clone();
            Rc::new(
                move |position: usize,
                      action: &palette::Action,
                      window: &mut Window,
                      cx: &mut App| {
                    this.update(cx, |shell, cx| {
                        shell.pick_palette(position, Some(action), window, cx)
                    });
                },
            )
        };
        let category = {
            let this = this.clone();
            Rc::new(move |category, window: &mut Window, cx: &mut App| {
                this.update(cx, |shell, cx| {
                    shell.select_palette_category(category, window, cx)
                });
            })
        };
        let read_page = |page, retry| -> palette::Run {
            let weak = cx.weak_entity();
            let category = session.search.category;
            let query = session.last_query.trim().to_owned();
            Rc::new(move |window, cx| {
                let _ = weak.update(cx, |shell, cx| {
                    let Some(session) = &mut shell.palette else {
                        return;
                    };
                    let available = if retry {
                        session.search.retry_page()
                    } else {
                        session.search.next_page()
                    };
                    if session.input.entity_id() == input
                        && session.search.category == category
                        && session.query(cx).trim() == query
                        && available == Some(page)
                    {
                        if retry || session.coverage_focus.contains_focused(window, cx) {
                            let focus = session.input.read(cx).focus_handle(cx);
                            window.focus(&focus, cx);
                        }
                        session.search.start(&query, page, false, cx);
                        cx.notify();
                    }
                });
            })
        };
        let rows = session.shown(cx);
        // Remember what this frame draws, including the highlight it resolves for the stored
        // cursor: Enter may only run a row the user could see.
        session.rendered_cursor = session.cursor.min(rows.len().saturating_sub(1));
        session.rendered = rows.iter().map(|row| row.action.clone()).collect();
        let view = palette::View {
            input: session.input.clone(),
            focus: session.focus.clone(),
            coverage_focus: session.coverage_focus.clone(),
            scroll: session.scroll.clone(),
            smooth: session.smooth.clone(),
            cursor: session.cursor,
            commands: rows,
            category: session.search.category,
            status: session
                .search
                .status(&session.last_query)
                .map(str::to_owned),
            coverage: session.search.coverage(),
            searching: session.search.searching(),
            appending: session.search.appending(),
            bar,
            on_hover: hover,
            on_continue: session
                .search
                .next_page()
                .map(|page| read_page(page, false)),
            on_retry: session
                .search
                .retry_page()
                .map(|page| read_page(page, true)),
            on_category: category,
            open_states: self
                .workspace
                .sessions()
                .iter()
                .filter_map(|session| {
                    let key = palette::open_value(session.route())?;
                    let (_, status) = self.pages.get(&session.id())?.work_item(cx)?;
                    Some((key, status))
                })
                .collect(),
            on_close: close,
            on_move: moved,
            on_pick: picked,
        };
        let card = palette::render(view, cx);
        self.palette = Some(session);
        Some(card)
    }
}

/// The thumb-drag hook for the account page region. It is a free function so it can be handed to
/// `scroll::Bar` without borrowing the shell for the whole frame.
fn account_scroll_drag(owner: gpui::Entity<Shell>, id: TabId) -> scroll::OnDragging {
    Rc::new(move |axis, dragging, _, cx| {
        owner.update(cx, |shell, cx| {
            let reduced = cx.theme().reduced_motion || cx.reduce_motion();
            let now = shell.tab_now_ms();
            let Some(state) = shell.workspace.state_mut(id) else {
                return;
            };
            if state.bars.drag(&state.smooth, axis, dragging, now, reduced) {
                cx.notify();
            }
        });
    })
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let reduced = cx.theme().reduced_motion || cx.reduce_motion();
        if self.sidebar_state.sample(
            cx.background_executor().now(),
            window.viewport_size().width.into(),
            reduced,
        ) {
            window.request_animation_frame();
        }
        let now = std::time::Instant::now();
        if self.sidebar_state.sample_sash(now, reduced) {
            window.request_animation_frame();
        }
        let available = self.unpartitioned_island_inner_width(window);
        if self
            .right_sidebar
            .sample(cx.background_executor().now(), available, reduced)
        {
            window.request_animation_frame();
        }
        if self.right_sidebar.sample_sash(now, reduced) {
            window.request_animation_frame();
        }
        if self.right_sidebar_bars.dragging().is_some() && !cx.has_active_drag() {
            self.right_sidebar_bars
                .settle(&self.right_sidebar_smooth, self.tab_now_ms(), reduced);
        }
        self.right_sidebar_bars.opacity(self.tab_now_ms());
        if self.right_sidebar_bars.is_animating() {
            window.request_animation_frame();
        }
        if self.right_sidebar_smooth.tick(now, reduced) {
            window.request_animation_frame();
        }
        if self.repo_bars.dragging().is_some() && !cx.has_active_drag() {
            self.repo_bars
                .settle(&self.repo_smooth, self.tab_now_ms(), reduced);
        }
        // Sample before testing is_animating, so the last fade frame retires immediately.
        self.repo_bars.opacity(self.tab_now_ms());
        if self.repo_bars.is_animating() {
            window.request_animation_frame();
        }
        if self.repo_smooth.tick(now, reduced) {
            window.request_animation_frame();
        }
        if self.tab_motion.tick(now, reduced) {
            window.request_animation_frame();
        }
        // The Settings › Accounts region keeps its own `Bars`/`Motion` (it is the session's page
        // region), so its fade and thumb drag need the same per-frame lifecycle as the repository
        // and tab bars: settle a released thumb, sample the opacity before testing `is_animating`,
        // and only request frames while the fade or the content easing is actually running.
        {
            let session_id = self.workspace.active_id();
            let page_bar = matches!(
                self.workspace.route(),
                Route::Settings | Route::PullRequest { .. }
            );
            let now_ms = self.tab_now_ms();
            if let Some(state) = self.workspace.state_mut(session_id) {
                if page_bar {
                    if state.bars.dragging().is_some() && !cx.has_active_drag() {
                        let target = state.smooth.clone();
                        if state.bars.settle(&target, now_ms, reduced) {
                            cx.notify();
                        }
                    }
                    // Sample before testing is_animating, so the last fade frame retires at once.
                    state.bars.opacity(now_ms);
                    if state.bars.is_animating() {
                        window.request_animation_frame();
                    }
                }
                if state.smooth.tick(now, reduced) {
                    window.request_animation_frame();
                }
            }
        }
        if self
            .palette
            .as_ref()
            .is_some_and(|session| session.smooth.tick(now, reduced))
        {
            window.request_animation_frame();
        }
        let theme = cx.theme();
        let colors = &theme.colors;
        let (bg, fg) = (crate::ui::surface::window(colors), colors.fg);
        let this = cx.entity();
        let search_focus = self.search_focus.clone();
        let open_search = move |window: &mut Window, cx: &mut App| {
            this.update(cx, |shell, cx| shell.open_palette(window, cx));
        };
        let titlebar = chrome::titlebar(self.search_focus.clone(), open_search, window, cx);
        // Keep the subscription alive for the lifetime of the shell.
        let _ = (
            &self.sidebar_activation,
            &self.sidebar_keys,
            &self.sidebar_bounds,
        );
        // One clock read per frame: the strip's fade and a scrollbar that just became necessary
        // (or unnecessary) both advance from it, so no timer of their own is needed.
        if self.tab_bars.is_animating() {
            window.request_animation_frame();
        }
        // A drag that ended without a drop (released outside, window focus lost, or the tab was
        // closed underneath it) leaves no half-finished state behind.
        #[cfg(test)]
        let drag_ended = self.tab_drag.is_some() && !self.tab_drag_pinned && !cx.has_active_drag();
        #[cfg(not(test))]
        let drag_ended = self.tab_drag.is_some() && !cx.has_active_drag();
        if drag_ended {
            self.finish_tab_drag(window, cx);
        }
        // A thumb drag ends wherever the pointer is released; visibility then follows hover again.
        if self.tab_bars.dragging().is_some() && !cx.has_active_drag() {
            let target = self.tab_motion.clone();
            if self
                .tab_bars
                .settle(&target, self.tab_now_ms(), cx.reduce_motion())
            {
                cx.notify();
            }
        }
        // Keep edge auto-scroll advancing while the pointer is held still in an edge zone, and
        // repaint so the moved row and its landing marker are drawn.
        if self.tab_drag.is_some() {
            self.advance_tab_drag();
            window.request_animation_frame();
        }
        // The strip's measurement lands at the end of a frame, so a reveal and a scrollbar that
        // just became necessary (or unnecessary) both need exactly one more frame to apply.
        let reach = self.tab_scroll.max_offset().x;
        if reach != self.tab_reach {
            self.tab_reach = reach;
            window.request_animation_frame();
        }
        self.sync_pages(window, cx);
        self.reveal_pending_tabs(window);
        if self.revealed_tab.is_some() {
            window.request_animation_frame();
        }
        let sidebar = self.sidebar(window, cx);
        let divider = self.sidebar_divider(window, cx);
        let island = self.island(window, cx);
        let (right_sidebar, right_sash) = self
            .right_sidebar_elements(window, cx)
            .map_or((None, None), |(panel, sash)| (Some(panel), sash));
        let palette = self.palette(window, cx);

        // Closing the palette puts focus back on the search entry, never on a card that left the
        // tree; this also keeps Tab walking stable after an overlay.
        let restore = self.restore_focus;
        if restore {
            self.restore_focus = false;
        }

        // The action sits on an ancestor of the focus scope so it is on the dispatch path of the
        // focused node; the shell's shortcut stays a key binding, not a window-wide raw key hook.
        if restore {
            window.focus(&search_focus, cx);
        }
        #[cfg(target_os = "windows")]
        let content_top = crate::platform::caption::content_top_inset(window);
        #[cfg(not(target_os = "windows"))]
        let content_top = 0.0;
        div()
            .size_full()
            .pt(px(content_top))
            .on_action(cx.listener(|shell, _: &OpenCommandPalette, window, cx| {
                shell.open_palette(window, cx);
            }))
            .on_action(cx.listener(|shell, _: &CloseActiveTab, window, cx| {
                shell.close_active_tab(window, cx);
            }))
            .on_action(cx.listener(|shell, _: &NextTab, window, cx| {
                shell.cycle_tab(1, window, cx);
            }))
            .on_action(cx.listener(|shell, _: &PreviousTab, window, cx| {
                shell.cycle_tab(-1, window, cx);
            }))
            .on_action(cx.listener(|shell, _: &CancelTabDrag, window, cx| {
                // Escape while a tab is being carried: keep the original order and drop the drag.
                if shell.tab_drag.is_some() {
                    shell.finish_tab_drag(window, cx);
                }
            }))
            .child(
                FocusScope::new(&self.root_focus)
                    .root()
                    .size_full()
                    .flex()
                    .flex_col()
                    .text_color(fg)
                    .font_family(fonts::UI_FAMILY)
                    .child(titlebar)
                    .child(
                        div()
                            .id("shell-body")
                            .debug_selector(|| "shell-body".to_string())
                            .relative()
                            .on_drag_move(cx.listener(
                                |shell,
                                 event: &gpui::DragMoveEvent<sidebar_state::SidebarDrag>,
                                 window,
                                 cx| {
                                    let drag = event.drag(cx);
                                    if drag.owner != cx.entity_id() || !shell.sidebar_state.dragging
                                    {
                                        return;
                                    }
                                    // One coordinate space for the whole gesture: the pointer's
                                    // window x minus the body's own left edge. The sash anchor is
                                    // the presented sidebar width in that same space.
                                    let body_left =
                                        shell.sidebar_body_left.map(f32::from).unwrap_or(0.0);
                                    shell.sidebar_state.resize_pointer_at(
                                        f32::from(event.event.position.x) - body_left,
                                        cx.background_executor().now(),
                                        window.viewport_size().width.into(),
                                        cx.theme().reduced_motion || cx.reduce_motion(),
                                    );
                                    // The gesture itself keeps the line visible. Pointer hover is
                                    // still recorded for the moment the drag ends, so a release
                                    // outside fades out and a release inside stays lit.
                                    let hovered = shell
                                        .sidebar_resize_band
                                        .is_some_and(|band| band.contains(&event.event.position));
                                    shell.sidebar_state.note_pointer(
                                        hovered,
                                        cx.background_executor().now(),
                                        cx.theme().reduced_motion || cx.reduce_motion(),
                                    );
                                    cx.notify();
                                },
                            ))
                            .on_drag_move(cx.listener(
                                |shell,
                                 event: &gpui::DragMoveEvent<right_sidebar::RightSidebarDrag>,
                                 window,
                                 cx| {
                                    let drag = event.drag(cx);
                                    if drag.owner != cx.entity_id() || !shell.right_sidebar.dragging
                                    {
                                        return;
                                    }
                                    let panel_right = f32::from(window.viewport_size().width);
                                    let hovered = shell
                                        .right_sidebar_resize_band
                                        .is_some_and(|band| band.contains(&event.event.position));
                                    let available = shell.unpartitioned_island_inner_width(window);
                                    shell.right_sidebar.resize_pointer_at(
                                        f32::from(event.event.position.x),
                                        panel_right,
                                        available,
                                        hovered,
                                        cx.background_executor().now(),
                                        cx.theme().reduced_motion || cx.reduce_motion(),
                                    );
                                    cx.notify();
                                },
                            ))
                            .on_mouse_up(
                                gpui::MouseButton::Left,
                                cx.listener(|shell, event: &gpui::MouseUpEvent, _window, cx| {
                                    let now = cx.background_executor().now();
                                    let reduced = cx.theme().reduced_motion || cx.reduce_motion();
                                    let hovered = shell
                                        .sidebar_resize_band
                                        .is_some_and(|band| band.contains(&event.position));
                                    shell.sidebar_state.end_resize(now, hovered, reduced);
                                    let right_hovered = shell
                                        .right_sidebar_resize_band
                                        .is_some_and(|band| band.contains(&event.position));
                                    shell.right_sidebar.end_resize(now, right_hovered, reduced);
                                    cx.notify();
                                }),
                            )
                            .on_mouse_up_out(
                                gpui::MouseButton::Left,
                                cx.listener(|shell, _, _, cx| {
                                    let now = cx.background_executor().now();
                                    let reduced = cx.theme().reduced_motion || cx.reduce_motion();
                                    shell.sidebar_state.end_resize(now, false, reduced);
                                    shell.right_sidebar.end_resize(now, false, reduced);
                                    cx.notify();
                                }),
                            )
                            .bg(bg)
                            .flex()
                            .flex_1()
                            .min_h_0()
                            .w_full()
                            .child(sidebar)
                            .child(
                                // The island keeps a restrained gap from the sidebar and the
                                // window edges.
                                div()
                                    .flex()
                                    .flex_1()
                                    .min_w_0()
                                    .min_h_0()
                                    // The title bar already supplies the island's top gap.
                                    .pr(px(geometry::ISLAND_INSET))
                                    .pb(px(geometry::ISLAND_INSET))
                                    .pl(px(geometry::ISLAND_GAP))
                                    .child(island),
                            )
                            .children(right_sidebar)
                            .child(divider)
                            .children(right_sash),
                    )
                    .children(palette),
            )
    }
}
