//! Window-local right workspace sidebar state: open/close animation, remembered width, narrow
//! overlay breakpoint, mirrored left-edge sash fade/drag, and per-account manual collapse state.

use std::{
    cell::Cell,
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};

use crate::{
    domain::AccountKey,
    ui::geometry::{
        RIGHT_SIDEBAR_CONTENT_MIN_WIDTH, RIGHT_SIDEBAR_DEFAULT_WIDTH, RIGHT_SIDEBAR_MAX_WIDTH,
        RIGHT_SIDEBAR_MIN_WIDTH, SIDEBAR_ANIMATION_MS, SIDEBAR_SASH_FADE_MS,
    },
    workspace::{Route, TabId, tree::RepoGroupKey},
};

/// Drag payload for the right sidebar's mirrored left-edge resize sash.
pub(crate) struct RightSidebarDrag {
    pub owner: gpui::EntityId,
    pub start_x: Cell<gpui::Pixels>,
}

struct Transition {
    from: f32,
    to: f32,
    since: Instant,
    duration: Duration,
}

pub(crate) struct RightSidebarState {
    pub open: bool,
    /// User's remembered expanded width for this window (initially 280 logical px).
    pub expanded_width: f32,
    /// Currently presented width in logical px (0.0 when closed and settled).
    pub frame_width: f32,
    pub dragging: bool,
    transition: Option<Transition>,
    /// Whether the pointer is genuinely inside the resize heat band.
    sash_pointer_inside: bool,
    sash_target: f32,
    sash_opacity: f32,
    sash_since: Instant,
    /// Offset between the initial press x and the panel's left edge (`panel_right - frame_width`).
    drag_grab_offset: f32,
    /// Manually collapsed repository groups, scoped by account key so switching accounts never
    /// leaks collapse state across workspaces.
    collapsed_groups: HashMap<Option<AccountKey>, HashSet<RepoGroupKey>>,
    /// The last active tab synced into the tree, used so only genuine active-tab changes
    /// auto-expand a collapsed parent group and scroll the newly active row into view.
    last_active_tab: Option<TabId>,
    /// A tab row that must be scrolled into view once after layout.
    pub pending_reveal: Option<TabId>,
}

impl Default for RightSidebarState {
    fn default() -> Self {
        Self {
            open: false,
            expanded_width: RIGHT_SIDEBAR_DEFAULT_WIDTH,
            frame_width: 0.0,
            dragging: false,
            transition: None,
            sash_pointer_inside: false,
            sash_target: 0.0,
            sash_opacity: 0.0,
            sash_since: Instant::now(),
            drag_grab_offset: 0.0,
            collapsed_groups: HashMap::new(),
            last_active_tab: None,
            pending_reveal: None,
        }
    }
}

impl RightSidebarState {
    /// Whether the right sidebar must overlay the page content instead of pushing it, in order to
    /// protect readable Home/Feed/reader width at narrow windows (including the 880px minimum).
    pub fn is_overlay(island_inner_width: f32) -> bool {
        island_inner_width < RIGHT_SIDEBAR_CONTENT_MIN_WIDTH + RIGHT_SIDEBAR_MIN_WIDTH
    }

    /// Maximum width the right sidebar may take for the current island interior width.
    pub fn max_width(island_inner_width: f32) -> f32 {
        if Self::is_overlay(island_inner_width) {
            let overlay_cap = (island_inner_width - 48.0).max(RIGHT_SIDEBAR_MIN_WIDTH);
            overlay_cap
                .min(RIGHT_SIDEBAR_MAX_WIDTH)
                .min(island_inner_width.max(0.0))
        } else {
            (island_inner_width - RIGHT_SIDEBAR_CONTENT_MIN_WIDTH)
                .clamp(RIGHT_SIDEBAR_MIN_WIDTH, RIGHT_SIDEBAR_MAX_WIDTH)
        }
    }

    /// Target width for the current open/closed state and island interior width.
    pub fn target_width(&self, island_inner_width: f32) -> f32 {
        if !self.open {
            return 0.0;
        }
        let max = Self::max_width(island_inner_width);
        let min = RIGHT_SIDEBAR_MIN_WIDTH.min(max);
        self.expanded_width.clamp(min, max)
    }

    /// True while the panel should exist in the element tree. When closed and settled at 0 width,
    /// returns false so no strip, divider, sash, or hidden hit/focus target is rendered.
    pub fn is_rendered(&self) -> bool {
        self.open || self.transition.is_some() || self.frame_width > 0.0
    }

    /// Advances the open/close width animation. Returns true while another animation frame is
    /// needed.
    pub fn sample(&mut self, now: Instant, island_inner_width: f32, reduced: bool) -> bool {
        let target = self.target_width(island_inner_width);
        if reduced
            || (!self.dragging
                && self
                    .transition
                    .as_ref()
                    .is_some_and(|t| (t.to - target).abs() > 0.01))
        {
            self.transition = None;
        }
        let Some(t) = &self.transition else {
            if !self.dragging || reduced {
                self.frame_width = target;
            }
            return false;
        };
        let progress =
            now.saturating_duration_since(t.since).as_secs_f32() / t.duration.as_secs_f32();
        if progress >= 1.0 {
            self.frame_width = target;
            self.transition = None;
            return false;
        }
        let ease = ely_core::motion::ease_out_cubic(progress.clamp(0.0, 1.0));
        self.frame_width = t.from + (t.to - t.from) * ease;
        true
    }

    /// Toggles open/closed, reversing smoothly from the current presented width when interrupted
    /// mid-transition.
    pub fn toggle(&mut self, now: Instant, island_inner_width: f32, reduced: bool) {
        self.sample(now, island_inner_width, reduced);
        self.open = !self.open;
        self.dragging = false;
        if !self.open {
            self.sash_pointer_inside = false;
            self.sash_target = 0.0;
            self.sash_opacity = 0.0;
        }
        let to = self.target_width(island_inner_width);
        self.transition = Some(Transition {
            from: self.frame_width,
            to,
            since: now,
            duration: Duration::from_millis(SIDEBAR_ANIMATION_MS),
        });
        if reduced {
            self.sample(now, island_inner_width, true);
        }
    }

    pub fn set_sash_hover(&mut self, hovered: bool, now: Instant, reduced: bool) {
        self.sash_pointer_inside = hovered;
        self.retarget_sash(now, reduced);
    }

    fn retarget_sash(&mut self, now: Instant, reduced: bool) {
        let target = if self.dragging || self.sash_pointer_inside {
            1.0
        } else {
            0.0
        };
        self.sash_since = now;
        self.sash_target = target;
        if reduced {
            self.sash_opacity = target;
        }
    }

    pub fn sash(&self) -> f32 {
        self.sash_opacity
    }

    pub fn sample_sash(&mut self, now: Instant, reduced: bool) -> bool {
        if reduced || self.sash_opacity == self.sash_target {
            if self.sash_opacity != self.sash_target {
                self.sash_opacity = self.sash_target;
                return true;
            }
            return false;
        }
        let progress = now.saturating_duration_since(self.sash_since).as_secs_f32()
            / (SIDEBAR_SASH_FADE_MS as f32 / 1000.0);
        let progress = progress.clamp(0.0, 1.0);
        let step = ely_core::motion::ease_out_cubic(progress);
        let from = self.sash_opacity;
        self.sash_opacity = if self.sash_target > from {
            from.max(step)
        } else {
            from.min(1.0 - step)
        };
        if progress >= 1.0 {
            self.sash_opacity = self.sash_target;
            return false;
        }
        true
    }

    pub fn begin_resize(&mut self, press_x: f32, panel_right: f32, now: Instant, reduced: bool) {
        self.transition = None;
        self.dragging = true;
        let left_edge = panel_right - self.frame_width;
        self.drag_grab_offset = press_x - left_edge;
        self.retarget_sash(now, reduced);
    }

    pub fn resize_pointer_at(
        &mut self,
        pointer_x: f32,
        panel_right: f32,
        island_inner_width: f32,
        hovered: bool,
        now: Instant,
        reduced: bool,
    ) {
        if !self.dragging {
            return;
        }
        let desired_left = pointer_x - self.drag_grab_offset;
        let requested = panel_right - desired_left;
        let max = Self::max_width(island_inner_width);
        let min = RIGHT_SIDEBAR_MIN_WIDTH.min(max);
        let clamped = requested.clamp(min, max);
        self.expanded_width = clamped;
        self.frame_width = clamped;
        self.transition = None;
        self.sash_pointer_inside = hovered;
        self.retarget_sash(now, reduced);
    }

    pub fn end_resize(&mut self, now: Instant, hovered: bool, reduced: bool) {
        if !self.dragging && self.sash_pointer_inside == hovered {
            return;
        }
        self.dragging = false;
        self.sash_pointer_inside = hovered;
        self.retarget_sash(now, reduced);
    }

    pub fn is_group_collapsed(&self, account: &Option<AccountKey>, key: &RepoGroupKey) -> bool {
        self.collapsed_groups
            .get(account)
            .is_some_and(|set| set.contains(key))
    }

    /// Toggles manual collapse for `key`. Does not touch `last_active_tab`, so a manually
    /// collapsed group stays collapsed across renders even when the active tab is inside it.
    pub fn toggle_group_collapsed(&mut self, account: &Option<AccountKey>, key: RepoGroupKey) {
        let set = self.collapsed_groups.entry(account.clone()).or_default();
        if !set.remove(&key) {
            set.insert(key);
        }
    }

    pub fn set_group_collapsed(
        &mut self,
        account: &Option<AccountKey>,
        key: RepoGroupKey,
        collapsed: bool,
    ) -> bool {
        let set = self.collapsed_groups.entry(account.clone()).or_default();
        if collapsed {
            set.insert(key)
        } else {
            set.remove(&key)
        }
    }

    /// Removes collapsed entries for repository groups that no longer exist in the active
    /// workspace (so closing all tabs of a repo and later reopening it starts expanded).
    pub fn prune_collapsed_groups(
        &mut self,
        account: &Option<AccountKey>,
        live_groups: &[RepoGroupKey],
    ) {
        if let Some(set) = self.collapsed_groups.get_mut(account) {
            set.retain(|key| live_groups.contains(key));
        }
    }

    /// Synchronizes with the active tab. Only when `active_id` genuinely changes does this
    /// auto-expand its parent repository group (if collapsed) and schedule a one-shot scroll
    /// reveal.
    pub fn sync_active_tab(
        &mut self,
        account: &Option<AccountKey>,
        active_id: TabId,
        active_route: &Route,
    ) {
        if self.last_active_tab == Some(active_id) {
            return;
        }
        self.last_active_tab = Some(active_id);
        if let Some(parent) = RepoGroupKey::parent_of_child(active_route)
            && let Some(set) = self.collapsed_groups.get_mut(account)
        {
            set.remove(&parent);
        }
        self.pending_reveal = Some(active_id);
    }

    /// Clears transient per-account tracking on account switch while keeping per-account manual
    /// collapse sets isolated.
    pub fn on_account_switched(&mut self) {
        self.last_active_tab = None;
        self.pending_reveal = None;
    }

    #[cfg(test)]
    pub fn is_animating(&self) -> bool {
        self.transition.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_closed_at_zero_width_and_toggle_animates_reversibly() {
        let mut state = RightSidebarState::default();
        assert!(!state.open);
        assert_eq!(state.frame_width, 0.0);
        assert!(!state.is_rendered());

        let t0 = Instant::now();
        let island_w = 1000.0;
        state.toggle(t0, island_w, false);
        assert!(state.open);
        assert!(state.is_rendered());

        // Mid-way through 200ms open animation.
        let t_mid = t0 + Duration::from_millis(100);
        assert!(state.sample(t_mid, island_w, false));
        let mid_w = state.frame_width;
        assert!(mid_w > 0.0 && mid_w < RIGHT_SIDEBAR_DEFAULT_WIDTH);

        // Rapid reverse: closes smoothly from `mid_w` rather than jumping.
        state.toggle(t_mid, island_w, false);
        assert!(!state.open);
        assert!(state.sample(t_mid + Duration::from_millis(50), island_w, false));
        assert!(state.frame_width > 0.0 && state.frame_width < mid_w);

        // Settles completely to 0 and stops rendering.
        assert!(!state.sample(t_mid + Duration::from_millis(250), island_w, false));
        assert_eq!(state.frame_width, 0.0);
        assert!(!state.is_rendered());
    }

    #[test]
    fn reduced_motion_snaps_immediately_and_narrow_uses_overlay() {
        let mut state = RightSidebarState::default();
        let t0 = Instant::now();
        // 880px window with expanded left sidebar leaves ~631px island interior -> overlay.
        assert!(RightSidebarState::is_overlay(631.0));
        // Wide window leaves 1000px -> push.
        assert!(!RightSidebarState::is_overlay(1000.0));

        state.toggle(t0, 631.0, true);
        assert!(state.open);
        assert_eq!(state.frame_width, RIGHT_SIDEBAR_DEFAULT_WIDTH);
        assert!(!state.is_animating());

        state.toggle(t0, 631.0, true);
        assert!(!state.open);
        assert_eq!(state.frame_width, 0.0);
        assert!(!state.is_rendered());
    }

    #[test]
    fn remembers_resized_width_across_close_reopen_and_narrow_clamp() {
        let mut state = RightSidebarState::default();
        let t0 = Instant::now();
        state.toggle(t0, 1000.0, true);
        assert_eq!(state.frame_width, 280.0);

        // Drag left by 60px to widen to 340px.
        let panel_right = 1200.0;
        let left_edge = panel_right - 280.0;
        state.begin_resize(left_edge + 2.0, panel_right, t0, true);
        state.resize_pointer_at(left_edge + 2.0 - 60.0, panel_right, 1000.0, true, t0, true);
        state.end_resize(t0, false, true);
        assert_eq!(state.expanded_width, 340.0);
        assert_eq!(state.frame_width, 340.0);

        // Close and reopen restores 340px.
        state.toggle(t0, 1000.0, true);
        assert_eq!(state.frame_width, 0.0);
        state.toggle(t0, 1000.0, true);
        assert_eq!(state.frame_width, 340.0);

        // Narrow push window (760px -> max push 220px) temporarily clamps frame without erasing
        // remembered 340px.
        state.sample(t0, 760.0, true);
        assert_eq!(state.frame_width, 220.0);
        assert_eq!(state.expanded_width, 340.0);

        // Widening back restores 340px.
        state.sample(t0, 1000.0, true);
        assert_eq!(state.frame_width, 340.0);
    }
}
