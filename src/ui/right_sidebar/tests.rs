//! Painted-geometry, real-pointer, and keyboard tests for the right workspace sidebar inside the
//! production `Shell` view.

use std::time::Duration;

use gpui::{
    Bounds, Modifiers, MouseButton, Pixels, TestAppContext, UpdateGlobal, VisualContext,
    VisualTestContext, point, px, size,
};

use crate::{
    domain::{
        AccountIdentity, AccountKey, AccountSummary, AuthEpoch, HostId, account::AuthorizationState,
    },
    ui::{
        Shell,
        geometry::{
            ISLAND_BORDER_WIDTH, ISLAND_INSET, RIGHT_SIDEBAR_DEFAULT_WIDTH,
            RIGHT_SIDEBAR_MIN_WIDTH, SIDEBAR_INDICATOR_WIDTH, TAB_TOOLBAR_WIDTH,
        },
        right_sidebar::RowFocusKey,
    },
    workspace::{Route, TabId},
};

fn selector(name: String) -> &'static str {
    Box::leak(name.into_boxed_str())
}

fn setup(cx: &mut TestAppContext) {
    cx.update(|cx| {
        ely_core::init_for_tests(cx);
        Shell::bind_keys(cx);
    });
}

fn account(id: u64, login: &str) -> AccountSummary {
    AccountSummary {
        identity: AccountIdentity {
            key: AccountKey::new(id, HostId::github()),
            login: login.to_string(),
            display_name: Some(login.to_string()),
            avatar_url: None,
            html_url: None,
        },
        epoch: AuthEpoch(id),
        authorization: AuthorizationState::Verified,
    }
}

fn shell(cx: &mut TestAppContext) -> (gpui::Entity<Shell>, &mut VisualTestContext) {
    setup(cx);
    let (view, cx) = cx.add_window_view(Shell::new);
    view.update(cx, |shell, cx| {
        let a1 = account(1, "lin-dev");
        shell.workspace.show(Some(a1.identity.key.clone()), cx);
        shell.set_account(Some(a1), cx);
    });
    cx.simulate_resize(size(px(1280.0), px(720.0)));
    cx.run_until_parked();
    (view, cx)
}

fn bounds(name: &'static str, cx: &mut VisualTestContext) -> Bounds<Pixels> {
    cx.debug_bounds(name)
        .unwrap_or_else(|| panic!("missing painted element `{name}`"))
}

fn click(name: &'static str, cx: &mut VisualTestContext) {
    let center = bounds(name, cx).center();
    cx.simulate_click(center, Modifiers::none());
    cx.run_until_parked();
}

fn open_route(view: &gpui::Entity<Shell>, route: Route, cx: &mut VisualTestContext) -> TabId {
    let mut id = None;
    cx.update_window_entity(view, |shell, window, cx| {
        shell.navigate(route, window, cx);
        id = Some(shell.workspace.active_id());
    });
    cx.run_until_parked();
    id.expect("active tab id")
}

fn set_reduced_motion(cx: &mut VisualTestContext, reduced: bool) {
    cx.update(|_, cx| {
        ely_core::theme::Theme::update_global(cx, |theme, _| {
            theme.reduced_motion = reduced;
        });
    });
    cx.run_until_parked();
}

#[gpui::test]
fn default_closed_leaves_zero_width_no_divider_or_sash_and_pins_toggle_after_refresh(
    cx: &mut TestAppContext,
) {
    let (_view, cx) = shell(cx);

    // Closed by default: nothing from the right sidebar exists in the tree.
    assert!(cx.debug_bounds("right-sidebar").is_none());
    assert!(cx.debug_bounds("right-sidebar-resize").is_none());
    assert!(cx.debug_bounds("right-sidebar-sash").is_none());
    assert!(cx.debug_bounds("right-sidebar-tree").is_none());

    // Toggle sits immediately after refresh inside the fixed tab-toolbar.
    let toolbar = bounds("tab-toolbar", cx);
    let refresh = bounds("tab-refresh", cx);
    let toggle = bounds("right-sidebar-toggle", cx);
    assert_eq!(toolbar.size.width, px(TAB_TOOLBAR_WIDTH));
    assert!(
        toggle.left() > refresh.right(),
        "toggle must sit immediately after refresh"
    );
    assert!(
        toggle.right() <= toolbar.right() + px(1.0),
        "toggle stays inside the fixed toolbar"
    );

    // Full island content width is unreduced when closed.
    let body = bounds("island-body", cx);
    let page = bounds("island-scroll-region", cx);
    assert!(
        (f32::from(body.size.width) - f32::from(page.size.width)).abs() < 1.0,
        "closed right sidebar takes zero width"
    );
}

#[gpui::test]
fn production_route_tree_two_repos_standalone_children_reorder_collapse_switch_and_close(
    cx: &mut TestAppContext,
) {
    let (view, cx) = shell(cx);
    set_reduced_motion(cx, true);

    let home = view.read_with(cx, |shell, _| shell.workspace.active_id());
    let atlas_repo = open_route(
        &view,
        Route::Repository {
            namespace: "studio".into(),
            name: "atlas".into(),
        },
        cx,
    );
    let atlas_pr = open_route(
        &view,
        Route::PullRequest {
            namespace: "studio".into(),
            name: "atlas".into(),
            number: 24,
        },
        cx,
    );
    let profile = open_route(&view, Route::Profile, cx);
    let desk_issue = open_route(
        &view,
        Route::Issue {
            namespace: "studio".into(),
            name: "desk".into(),
            number: 8,
        },
        cx,
    );
    let atlas_issue = open_route(
        &view,
        Route::Issue {
            namespace: "studio".into(),
            name: "atlas".into(),
            number: 12,
        },
        cx,
    );
    let desk_repo = open_route(
        &view,
        Route::Repository {
            namespace: "studio".into(),
            name: "desk".into(),
        },
        cx,
    );

    // Selecting a file inside a repository session must not create a file node in the tree.
    view.update(cx, |shell, _| {
        if let Some(session) = shell.workspace.session_mut(atlas_repo)
            && let Some(repo) = session.state_mut().repository.as_mut()
        {
            repo.file = Some("README.md".into());
        }
    });

    // Open the right sidebar via real click on the toggle.
    let toggle_before = bounds("right-sidebar-toggle", cx);
    click("right-sidebar-toggle", cx);
    let toggle_after = bounds("right-sidebar-toggle", cx);
    let panel = bounds("right-sidebar", cx);
    assert_eq!(
        toggle_before.right() - toggle_after.right(),
        panel.size.width
    );
    assert_eq!(toggle_before.top(), toggle_after.top());
    assert_eq!(panel.size.width, px(RIGHT_SIDEBAR_DEFAULT_WIDTH));
    assert!(cx.debug_bounds("right-sidebar-view-tree").is_some());

    // Two sibling repos from the same owner + standalone pages + flat children.
    let home_row = bounds(selector(format!("right-tree-tab-{}", home.get())), cx);
    let atlas_row = bounds("right-tree-group-studio/atlas", cx);
    let atlas_pr_row = bounds(selector(format!("right-tree-tab-{}", atlas_pr.get())), cx);
    let atlas_issue_row = bounds(
        selector(format!("right-tree-tab-{}", atlas_issue.get())),
        cx,
    );
    let profile_row = bounds(selector(format!("right-tree-tab-{}", profile.get())), cx);
    let desk_row = bounds("right-tree-group-studio/desk", cx);
    let desk_issue_row = bounds(selector(format!("right-tree-tab-{}", desk_issue.get())), cx);

    // Root ordering by earliest member: Home -> studio/atlas -> Profile -> studio/desk.
    assert!(home_row.top() < atlas_row.top());
    assert!(atlas_row.top() < atlas_pr_row.top());
    assert!(atlas_pr_row.top() < atlas_issue_row.top());
    assert!(atlas_issue_row.top() < profile_row.top());
    assert!(profile_row.top() < desk_row.top());
    assert!(desk_row.top() < desk_issue_row.top());

    // Clicking the chevron only collapses the group and does NOT change the active tab.
    assert_eq!(
        view.read_with(cx, |shell, _| shell.workspace.active_id()),
        desk_repo
    );
    click("right-tree-chevron-studio/atlas", cx);
    assert_eq!(
        view.read_with(cx, |shell, _| shell.workspace.active_id()),
        desk_repo,
        "clicking chevron must not change active tab"
    );
    assert!(
        cx.debug_bounds(selector(format!("right-tree-tab-{}", atlas_pr.get())))
            .is_none(),
        "collapsed group hides its children"
    );

    // Manual collapse survives subsequent renders even when the active tab is inside the group.
    click("right-tree-chevron-studio/desk", cx);
    // Activate desk_issue via top strip first (auto-expands studio/desk), then manually collapse.
    cx.update_window_entity(&view, |shell, window, cx| {
        shell.activate_tab(desk_issue, window, cx);
    });
    cx.run_until_parked();
    assert!(
        cx.debug_bounds(selector(format!("right-tree-tab-{}", desk_issue.get())))
            .is_some(),
        "switching active tab into a collapsed group expands it"
    );
    // Now manually collapse studio/desk while desk_issue is active.
    click("right-tree-chevron-studio/desk", cx);
    assert_eq!(
        view.read_with(cx, |shell, _| shell.workspace.active_id()),
        desk_issue,
        "manual collapse does not change active page"
    );
    // Trigger unrelated repaints; manual collapse must survive!
    view.update(cx, |_, cx| cx.notify());
    cx.run_until_parked();
    assert!(
        cx.debug_bounds(selector(format!("right-tree-tab-{}", desk_issue.get())))
            .is_none(),
        "manual collapse must survive render"
    );

    // Clicking the repo name activates the real repo tab.
    click("right-tree-group-studio/atlas", cx);
    assert_eq!(
        view.read_with(cx, |shell, _| shell.workspace.active_id()),
        atlas_repo
    );
    let indicator = bounds(
        selector(format!("right-tree-indicator-{}", atlas_repo.get())),
        cx,
    );
    assert_eq!(indicator.size.width, px(SIDEBAR_INDICATOR_WIDTH));
    assert_eq!(indicator.right(), panel.right());

    // Reorder atlas_issue before atlas_pr in the top strip -> tree child order follows!
    click("right-tree-chevron-studio/atlas", cx); // expand studio/atlas again
    view.update(cx, |shell, cx| {
        let pr_pos = shell.workspace.position(atlas_pr).unwrap();
        assert!(shell.workspace.reorder(atlas_issue, pr_pos));
        cx.notify();
    });
    cx.run_until_parked();
    let pr_after = bounds(selector(format!("right-tree-tab-{}", atlas_pr.get())), cx);
    let issue_after = bounds(
        selector(format!("right-tree-tab-{}", atlas_issue.get())),
        cx,
    );
    assert!(
        issue_after.top() < pr_after.top(),
        "tree children must preserve top-strip relative order after reorder"
    );

    // Preserve repository browsing state (branch/file) and session identity when switching via
    // tree, top strip, and keyboard.
    view.update(cx, |shell, _| {
        if let Some(session) = shell.workspace.session_mut(atlas_repo)
            && let Some(repo) = session.state_mut().repository.as_mut()
        {
            repo.branch = Some("release/v2".into());
            repo.file = Some("src/main.rs".into());
        }
    });
    click(selector(format!("right-tree-tab-{}", home.get())), cx);
    assert_eq!(
        view.read_with(cx, |shell, _| shell.workspace.active_id()),
        home
    );
    click("right-tree-group-studio/atlas", cx);
    assert_eq!(
        view.read_with(cx, |shell, _| shell.workspace.active_id()),
        atlas_repo
    );
    let preserved_repo = view.read_with(cx, |shell, _| {
        shell
            .workspace
            .session(atlas_repo)
            .unwrap()
            .state()
            .repository
            .clone()
    });
    assert_eq!(
        preserved_repo.as_ref().and_then(|r| r.branch.as_deref()),
        Some("release/v2"),
        "activating via tree keeps stable repository branch state"
    );
    assert_eq!(
        preserved_repo.as_ref().and_then(|r| r.file.as_deref()),
        Some("src/main.rs"),
        "activating via tree keeps stable repository file state"
    );
    click(selector(format!("right-tree-tab-{}", home.get())), cx);
    assert_eq!(
        view.read_with(cx, |shell, _| shell.workspace.active_id()),
        home
    );

    // Ctrl+Tab switches active tab and updates tree indicator immediately.
    cx.simulate_keystrokes("ctrl-tab");
    cx.run_until_parked();
    let after_ctrl_tab = view.read_with(cx, |shell, _| shell.workspace.active_id());
    assert_ne!(after_ctrl_tab, home);
    assert!(
        cx.debug_bounds(selector(format!(
            "right-tree-indicator-{}",
            after_ctrl_tab.get()
        )))
        .is_some()
    );

    // Closing repo tab when children remain keeps the repo group row as a synthetic parent.
    cx.update_window_entity(&view, |shell, window, cx| {
        shell.close_tab(desk_repo, window, cx);
    });
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("right-tree-group-studio/desk").is_some(),
        "repo group stays while child tabs remain"
    );
    // Clicking the disclosure chevron on a synthetic parent toggles children without navigating.
    let active_before_chevron = view.read_with(cx, |shell, _| shell.workspace.active_id());
    click("right-tree-chevron-studio/desk", cx);
    assert_eq!(
        view.read_with(cx, |shell, _| shell.workspace.active_id()),
        active_before_chevron,
        "clicking disclosure on synthetic parent must not navigate"
    );
    // Clicking the synthetic parent repo row opens/focuses its repository detail tab.
    click("right-tree-group-studio/desk", cx);
    let reopened_desk_repo = view.read_with(cx, |shell, _| shell.workspace.active_id());
    assert_eq!(
        view.read_with(cx, |shell, _| shell.workspace.route().clone()),
        Route::Repository {
            namespace: "studio".into(),
            name: "desk".into(),
        },
        "clicking synthetic parent opens its repository detail tab"
    );

    // Closing the reopened repo tab and last child removes the repo group completely.
    cx.update_window_entity(&view, |shell, window, cx| {
        shell.close_tab(reopened_desk_repo, window, cx);
        shell.close_tab(desk_issue, window, cx);
    });
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("right-tree-group-studio/desk").is_none(),
        "repo group disappears once its repo tab and last child are closed"
    );
}

#[gpui::test]
fn focus_returns_to_toggle_when_collapsing_from_inside_and_unrelated_updates_do_not_steal_focus(
    cx: &mut TestAppContext,
) {
    let (view, cx) = shell(cx);
    set_reduced_motion(cx, true);

    let home = view.read_with(cx, |shell, _| shell.workspace.active_id());
    let profile = open_route(&view, Route::Profile, cx);

    // Open right sidebar and focus a row inside it.
    click("right-sidebar-toggle", cx);
    let row_focus = view.read_with(cx, |shell, _| {
        shell
            .right_sidebar_row_focus
            .get(&RowFocusKey::Tab(profile))
            .cloned()
            .expect("tree row focus handle")
    });
    cx.update_window_entity(&view, |_, window, cx| {
        window.focus(&row_focus, cx);
    });
    cx.run_until_parked();

    // Keyboard navigation inside tree: Up moves focus to Home, Enter activates Home.
    cx.simulate_keystrokes("up");
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(
        view.read_with(cx, |shell, _| shell.workspace.active_id()),
        home
    );

    // Collapsing while focus is inside the right sidebar returns focus to the toggle button.
    cx.update_window_entity(&view, |shell, window, cx| {
        shell.toggle_right_sidebar(window, cx);
    });
    cx.run_until_parked();
    let toggle_focused = cx.update_window_entity(&view, |shell, window, _| {
        shell.right_sidebar_toggle_focus.is_focused(window)
    });
    assert!(
        toggle_focused,
        "collapsing from inside must return focus to the toggle"
    );

    // Reopen right sidebar, then focus the page content and trigger unrelated tab updates:
    // focus must stay in page content (not stolen by the right sidebar).
    click("right-sidebar-toggle", cx);
    let home_page_focus = view.read_with(cx, |shell, _| {
        shell.workspace.session(home).unwrap().state().focus.clone()
    });
    cx.update_window_entity(&view, |_, window, cx| {
        window.focus(&home_page_focus, cx);
    });
    cx.run_until_parked();

    let _settings = open_route(&view, Route::Settings, cx);
    let inside_right = cx.update_window_entity(&view, |shell, window, cx| {
        shell.right_sidebar_panel_focus.contains_focused(window, cx)
    });
    assert!(
        !inside_right,
        "unrelated tab updates must not steal focus into the right sidebar"
    );
}

#[gpui::test]
fn tab_focusing_an_offscreen_tree_row_scrolls_it_into_view(cx: &mut TestAppContext) {
    let (view, cx) = shell(cx);
    set_reduced_motion(cx, true);
    cx.simulate_resize(size(px(1280.0), px(360.0)));
    cx.run_until_parked();

    let home = view.read_with(cx, |shell, _| shell.workspace.active_id());
    let mut last_issue = home;
    for number in 1..=18 {
        last_issue = open_route(
            &view,
            Route::Issue {
                namespace: "org".into(),
                name: "many".into(),
                number,
            },
            cx,
        );
    }

    // Activate Home so the tree starts scrolled to the top and `last_issue` is offscreen below.
    cx.update_window_entity(&view, |shell, window, cx| {
        shell.activate_tab(home, window, cx);
    });
    cx.run_until_parked();
    click("right-sidebar-toggle", cx);

    let max_offset = view.read_with(cx, |shell, _| shell.right_sidebar_scroll.max_offset().y);
    assert!(
        max_offset > px(0.0),
        "tree viewport must overflow vertically with 20 rows in a 360px window: {max_offset:?}"
    );
    let scroll_before = view.read_with(cx, |shell, _| shell.right_sidebar_scroll.offset().y);
    assert_eq!(scroll_before, px(0.0));

    // Focus the offscreen bottom row directly (as Tab traversal does, without arrow keys or
    // activating it) and verify the tree scrolls to reveal it.
    let target_focus = view.read_with(cx, |shell, _| {
        shell
            .right_sidebar_row_focus
            .get(&RowFocusKey::Tab(last_issue))
            .cloned()
            .expect("offscreen row focus handle")
    });
    cx.update(|window, cx| target_focus.focus(window, cx));
    cx.run_until_parked();
    cx.update(|window, cx| {
        assert!(
            window.focused(cx).as_ref() == Some(&target_focus),
            "target row must hold window focus before refresh"
        );
    });
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();

    let (scroll_after, scroll_bounds, focused_row) = view.read_with(cx, |shell, _| {
        (
            shell.right_sidebar_scroll.offset().y,
            shell.right_sidebar_scroll.bounds(),
            shell.right_sidebar_focused_row.clone(),
        )
    });
    assert!(
        scroll_after < px(0.0),
        "focusing an offscreen row via Tab must scroll the tree viewport: offset={scroll_after:?}, bounds={scroll_bounds:?}, focused_row={focused_row:?}"
    );
    let viewport = bounds("right-sidebar-tree", cx);
    let target_row = bounds(selector(format!("right-tree-tab-{}", last_issue.get())), cx);
    assert!(
        target_row.top() >= viewport.top() - px(1.0)
            && target_row.bottom() <= viewport.bottom() + px(1.0),
        "focused row must be scrolled fully into the tree viewport: row={target_row:?}, viewport={viewport:?}"
    );
}

#[gpui::test]
fn open_panel_sits_beside_the_whole_island_at_wide_and_minimum_window_widths(
    cx: &mut TestAppContext,
) {
    let (view, cx) = shell(cx);
    set_reduced_motion(cx, true);

    for width in [1280.0, 880.0] {
        cx.simulate_resize(size(px(width), px(560.0)));
        cx.run_until_parked();
        for left_collapsed in [false, true] {
            let shell_body = bounds("shell-body", cx);
            let closed_island = bounds("island", cx);
            let closed_strip = bounds("tab-strip", cx);
            let closed_toolbar = bounds("tab-toolbar", cx);
            let closed_page = bounds("island-scroll-region", cx);
            assert_eq!(shell_body.right() - closed_island.right(), px(ISLAND_INSET));

            click("right-sidebar-toggle", cx);
            let panel = bounds("right-sidebar", cx);
            let island = bounds("island", cx);
            let sash = bounds("right-sidebar-resize", cx);
            let left_sash = bounds("sidebar-sash", cx);
            let right_sash = bounds("right-sidebar-sash", cx);
            let active = view.read_with(cx, |shell, _| shell.workspace.active_id());
            let marker = bounds(
                selector(format!("right-tree-indicator-{}", active.get())),
                cx,
            );
            assert_eq!(bounds("shell-body", cx), shell_body);
            assert_eq!(panel.right(), shell_body.right());
            assert_eq!(panel.left() - island.right(), px(ISLAND_INSET));
            assert_eq!(panel.top(), island.top());
            assert_eq!(
                right_sash.left() - island.right(),
                island.left() - left_sash.right(),
                "right sash-to-island painted gap must mirror left sash-to-island gap"
            );
            assert_eq!(right_sash.left(), island.right());
            assert_eq!(right_sash.size.width, left_sash.size.width);
            assert_eq!(
                sash.size.width,
                px(crate::ui::geometry::RIGHT_SIDEBAR_RESIZE_HIT_WIDTH)
            );
            assert_eq!(sash.left(), island.right());
            assert_eq!(sash.bottom(), island.bottom());
            assert_eq!(right_sash.top(), island.top());
            assert_eq!(right_sash.bottom(), island.bottom());
            assert_eq!(marker.right(), panel.right());
            assert_eq!(island.left(), closed_island.left());
            assert_eq!(island.size.height, closed_island.size.height);
            assert_eq!(closed_island.right() - island.right(), panel.size.width);
            assert_eq!(
                closed_strip.right() - bounds("tab-strip", cx).right(),
                panel.size.width
            );
            assert_eq!(
                closed_toolbar.right() - bounds("tab-toolbar", cx).right(),
                panel.size.width
            );
            let page = bounds("island-scroll-region", cx);
            assert_eq!(closed_page.size.width - page.size.width, panel.size.width);
            assert_eq!(island.right() - page.right(), px(ISLAND_BORDER_WIDTH));
            let expected_width = if width == 880.0 && !left_collapsed {
                px(RIGHT_SIDEBAR_MIN_WIDTH)
            } else {
                px(RIGHT_SIDEBAR_DEFAULT_WIDTH)
            };
            assert_eq!(panel.size.width, expected_width);

            click("right-sidebar-toggle", cx);
            assert_eq!(bounds("island", cx), closed_island);
            assert!(cx.debug_bounds("right-sidebar").is_none());
            assert!(cx.debug_bounds("right-sidebar-resize").is_none());
            let former_sash = sash.center();
            cx.simulate_click(former_sash, Modifiers::none());
            cx.run_until_parked();
            assert!(!view.read_with(cx, |shell, _| shell.right_sidebar.dragging));
            click("sidebar-toggle", cx);
        }
    }
}

#[gpui::test]
fn right_sash_resizes_the_island_and_keeps_remembered_width_when_window_narrows(
    cx: &mut TestAppContext,
) {
    let (_view, cx) = shell(cx);
    set_reduced_motion(cx, true);
    click("right-sidebar-toggle", cx);
    let open_island = bounds("island", cx);

    // Drag the mirrored left-edge sash left by 50px to widen to 330px.
    let resize = bounds("right-sidebar-resize", cx);
    let start = resize.center();
    let trigger = point(start.x - px(10.0), start.y);
    let end = point(start.x - px(50.0), start.y);
    cx.simulate_mouse_move(start, None, Modifiers::none());
    cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(trigger, Some(MouseButton::Left), Modifiers::none());
    cx.run_until_parked();
    cx.simulate_mouse_move(end, Some(MouseButton::Left), Modifiers::none());
    cx.run_until_parked();
    cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();

    let resized = bounds("right-sidebar", cx);
    assert!(
        (f32::from(resized.size.width) - 330.0).abs() < 2.0,
        "dragging left sash widens panel: got {:?}",
        resized.size.width
    );

    assert_eq!(open_island.right() - bounds("island", cx).right(), px(50.0));
    assert_eq!(bounds("right-sidebar-resize", cx).center().x, end.x);

    // Close and reopen restores last adjusted width (330px).
    click("right-sidebar-toggle", cx);
    assert!(cx.debug_bounds("right-sidebar").is_none());
    click("right-sidebar-toggle", cx);
    let reopened = bounds("right-sidebar", cx);
    assert!(
        (f32::from(reopened.size.width) - 330.0).abs() < 2.0,
        "reopening restores last adjusted width"
    );

    cx.simulate_resize(size(px(880.0), px(560.0)));
    cx.run_until_parked();
    assert_eq!(
        bounds("right-sidebar", cx).size.width,
        px(RIGHT_SIDEBAR_MIN_WIDTH)
    );

    // Collapsing and expanding the left rail rebudgets the open panel without toggling it.
    click("sidebar-toggle", cx);
    assert!(bounds("right-sidebar", cx).size.width > px(RIGHT_SIDEBAR_MIN_WIDTH));
    click("sidebar-toggle", cx);
    assert_eq!(
        bounds("right-sidebar", cx).size.width,
        px(RIGHT_SIDEBAR_MIN_WIDTH)
    );

    cx.simulate_resize(size(px(1280.0), px(720.0)));
    cx.run_until_parked();
    assert_eq!(bounds("right-sidebar", cx), reopened);
}

#[gpui::test]
fn rapid_open_close_animation_reverses_and_switching_accounts_isolates_tree(
    cx: &mut TestAppContext,
) {
    let (view, cx) = shell(cx);
    // Keep normal motion enabled to verify animation mid-flight and reversal.
    set_reduced_motion(cx, false);

    let closed = bounds("island", cx);
    click("right-sidebar-toggle", cx);
    cx.background_executor
        .advance_clock(Duration::from_millis(80));
    view.update(cx, |_, cx| cx.notify());
    cx.run_until_parked();
    let mid_width = view.read_with(cx, |shell, _| shell.right_sidebar.frame_width);
    assert!(
        mid_width > 0.0 && mid_width < RIGHT_SIDEBAR_DEFAULT_WIDTH,
        "mid-animation width should be between 0 and default: {mid_width}"
    );

    let mid = bounds("island", cx);
    assert!((closed.right() - mid.right() - px(mid_width)).abs() <= px(1.0));

    // Rapidly toggle closed mid-flight: reverses smoothly from current width to 0.
    click("right-sidebar-toggle", cx);
    assert_eq!(bounds("island", cx), mid);
    cx.background_executor
        .advance_clock(Duration::from_millis(50));
    view.update(cx, |_, cx| cx.notify());
    cx.run_until_parked();
    let reversing = bounds("island", cx);
    assert!(mid.right() < reversing.right() && reversing.right() < closed.right());
    cx.background_executor
        .advance_clock(Duration::from_millis(200));
    view.update(cx, |_, cx| cx.notify());
    cx.run_until_parked();
    assert_eq!(
        view.read_with(cx, |shell, _| shell.right_sidebar.frame_width),
        0.0
    );
    assert!(cx.debug_bounds("right-sidebar").is_none());

    // Reopen with reduced motion and verify active background snaps immediately to the active row.
    set_reduced_motion(cx, true);
    click("right-sidebar-toggle", cx);
    let a_repo = open_route(
        &view,
        Route::Repository {
            namespace: "org".into(),
            name: "alpha".into(),
        },
        cx,
    );
    assert!(
        cx.debug_bounds("right-tree-group-org/alpha").is_some(),
        "account A sees its own repo"
    );
    let repo_bounds = bounds("right-tree-group-org/alpha", cx);
    let active_bg = view
        .read_with(cx, |shell, _| shell.right_sidebar_active.painted_bounds())
        .expect("active row background painted");
    assert!(
        (f32::from(active_bg.top()) - f32::from(repo_bounds.top())).abs() < 1.0,
        "reduced motion snaps active row background immediately"
    );

    // Switch to account B (same workspace.show + cancel_account_scoped_view_state path as
    // `sync_accounts`): account A's tabs disappear, account B has its own workspace.
    view.update(cx, |shell, cx| {
        let next = account(2, "kai-dev");
        let key = Some(next.identity.key.clone());
        assert!(shell.workspace.show(key, cx));
        shell.cancel_account_scoped_view_state(cx);
        shell.set_account(Some(next), cx);
    });
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("right-tree-group-org/alpha").is_none(),
        "account B must not see account A's tabs"
    );
    let b_issue = open_route(
        &view,
        Route::Issue {
            namespace: "org".into(),
            name: "beta".into(),
            number: 9,
        },
        cx,
    );
    assert_ne!(a_repo, b_issue);
    assert!(
        cx.debug_bounds(selector(format!("right-tree-tab-{}", b_issue.get())))
            .is_some()
    );

    // Switch back to account A: account A's workspace returns cleanly.
    view.update(cx, |shell, cx| {
        let next = account(1, "lin-dev");
        let key = Some(next.identity.key.clone());
        assert!(shell.workspace.show(key, cx));
        shell.cancel_account_scoped_view_state(cx);
        shell.set_account(Some(next), cx);
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("right-tree-group-org/alpha").is_some());
    assert!(cx.debug_bounds("right-tree-group-org/beta").is_none());
}

#[gpui::test]
fn right_tree_focus_ring_produces_zero_content_or_bounds_shift(cx: &mut TestAppContext) {
    let (view, cx) = shell(cx);
    set_reduced_motion(cx, true);

    let home = view.read_with(cx, |shell, _| shell.workspace.active_id());
    let atlas_repo = open_route(
        &view,
        Route::Repository {
            namespace: "studio".into(),
            name: "atlas".into(),
        },
        cx,
    );
    let atlas_pr = open_route(
        &view,
        Route::PullRequest {
            namespace: "studio".into(),
            name: "atlas".into(),
            number: 12,
        },
        cx,
    );
    let desk_issue = open_route(
        &view,
        Route::Issue {
            namespace: "studio".into(),
            name: "desk".into(),
            number: 42,
        },
        cx,
    );
    click("right-sidebar-toggle", cx);

    let targets = [
        (
            RowFocusKey::Tab(home),
            format!("right-tree-tab-{}", home.get()),
            format!("right-tree-tab-icon-{}", home.get()),
            "right-tree-group-studio/atlas".to_string(),
        ),
        (
            RowFocusKey::Tab(atlas_repo),
            "right-tree-group-studio/atlas".to_string(),
            "right-tree-group-icon-studio/atlas".to_string(),
            format!("right-tree-tab-{}", atlas_pr.get()),
        ),
        (
            RowFocusKey::Tab(atlas_pr),
            format!("right-tree-tab-{}", atlas_pr.get()),
            format!("right-tree-tab-icon-{}", atlas_pr.get()),
            "right-tree-group-studio/desk".to_string(),
        ),
        (
            RowFocusKey::GroupOnly(crate::workspace::tree::RepoGroupKey {
                namespace: "studio".into(),
                name: "desk".into(),
            }),
            "right-tree-group-studio/desk".to_string(),
            "right-tree-group-icon-studio/desk".to_string(),
            format!("right-tree-tab-{}", desk_issue.get()),
        ),
    ];

    for (focus_key, row_sel, icon_sel, next_sel) in targets {
        let row_before = bounds(selector(row_sel.clone()), cx);
        let icon_before = bounds(selector(icon_sel.clone()), cx);
        let next_before = bounds(selector(next_sel.clone()), cx);

        let handle = view.read_with(cx, |shell, _| {
            shell
                .right_sidebar_row_focus
                .get(&focus_key)
                .cloned()
                .expect("row focus handle")
        });
        cx.update_window_entity(&view, |_, window, cx| {
            window.focus(&handle, cx);
        });
        cx.run_until_parked();

        assert_eq!(
            bounds(selector(row_sel.clone()), cx),
            row_before,
            "focusing {row_sel} must not shift row bounds"
        );
        assert_eq!(
            bounds(selector(icon_sel.clone()), cx),
            icon_before,
            "focusing {row_sel} must not shift inner icon bounds"
        );
        assert_eq!(
            bounds(selector(next_sel.clone()), cx),
            next_before,
            "focusing {row_sel} must not shift following row bounds"
        );
    }

    // Also verify the tab-strip right-sidebar toggle button reserves its border so focusing it
    // produces zero bounds shift.
    let toggle_before = bounds("right-sidebar-toggle", cx);
    let toggle_handle = view.read_with(cx, |shell, _| shell.right_sidebar_toggle_focus.clone());
    cx.update_window_entity(&view, |_, window, cx| {
        window.focus(&toggle_handle, cx);
    });
    cx.run_until_parked();
    assert_eq!(
        bounds("right-sidebar-toggle", cx),
        toggle_before,
        "focusing right-sidebar-toggle must not shift its bounds"
    );
}

#[gpui::test]
fn empty_repo_leaf_has_no_disclosure_slot_and_aligns_icon_with_settings(cx: &mut TestAppContext) {
    let (view, cx) = shell(cx);
    set_reduced_motion(cx, true);

    let settings = open_route(&view, Route::Settings, cx);
    let _empty_repo = open_route(
        &view,
        Route::Repository {
            namespace: "nocpiun".into(),
            name: "gitlab-ui-react".into(),
        },
        cx,
    );
    let parent_pr = open_route(
        &view,
        Route::PullRequest {
            namespace: "opanel-mc".into(),
            name: "opanel".into(),
            number: 611,
        },
        cx,
    );
    click("right-sidebar-toggle", cx);

    assert!(
        cx.debug_bounds("right-tree-chevron-nocpiun/gitlab-ui-react")
            .is_none(),
        "empty repo leaf must not render a disclosure slot"
    );
    let settings_icon = bounds(
        selector(format!("right-tree-tab-icon-{}", settings.get())),
        cx,
    );
    let leaf_icon = bounds("right-tree-group-icon-nocpiun/gitlab-ui-react", cx);
    assert_eq!(
        leaf_icon.left(),
        settings_icon.left(),
        "empty repo leaf folder icon must align vertically with Settings icon"
    );
    assert!(
        cx.debug_bounds("right-tree-chevron-opanel-mc/opanel")
            .is_some(),
        "parent repo with children keeps its separate disclosure control"
    );
    let parent_icon = bounds("right-tree-group-icon-opanel-mc/opanel", cx);
    let child_icon = bounds(
        selector(format!("right-tree-tab-icon-{}", parent_pr.get())),
        cx,
    );
    assert!(
        child_icon.left() > leaf_icon.left(),
        "child tab remains indented at level 2"
    );
    assert!(parent_icon.left() > leaf_icon.left());
}

#[gpui::test]
fn synthetic_parent_keyboard_opens_repo_while_arrows_toggle_without_navigating(
    cx: &mut TestAppContext,
) {
    let (view, cx) = shell(cx);
    set_reduced_motion(cx, true);

    let home = view.read_with(cx, |shell, _| shell.workspace.active_id());
    let desk_pr = open_route(
        &view,
        Route::PullRequest {
            namespace: "studio".into(),
            name: "desk".into(),
            number: 42,
        },
        cx,
    );
    click("right-sidebar-toggle", cx);

    let synthetic_key = RowFocusKey::GroupOnly(crate::workspace::tree::RepoGroupKey {
        namespace: "studio".into(),
        name: "desk".into(),
    });
    let handle = view.read_with(cx, |shell, _| {
        shell
            .right_sidebar_row_focus
            .get(&synthetic_key)
            .cloned()
            .expect("synthetic parent focus handle")
    });
    cx.update_window_entity(&view, |_, window, cx| {
        window.focus(&handle, cx);
    });
    cx.run_until_parked();

    // Left arrow collapses without navigating away from the PR tab.
    cx.simulate_keystrokes("left");
    cx.run_until_parked();
    assert_eq!(
        view.read_with(cx, |shell, _| shell.workspace.active_id()),
        desk_pr
    );
    assert!(
        cx.debug_bounds(selector(format!("right-tree-tab-{}", desk_pr.get())))
            .is_none(),
        "left arrow collapses synthetic parent children"
    );

    // Right arrow expands without navigating away from the PR tab.
    cx.simulate_keystrokes("right");
    cx.run_until_parked();
    assert_eq!(
        view.read_with(cx, |shell, _| shell.workspace.active_id()),
        desk_pr
    );
    assert!(
        cx.debug_bounds(selector(format!("right-tree-tab-{}", desk_pr.get())))
            .is_some(),
        "right arrow expands synthetic parent children"
    );

    // Enter opens/focuses the repository detail tab using active workspace state.
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let repo_tab = view.read_with(cx, |shell, _| shell.workspace.active_id());
    assert_ne!(repo_tab, desk_pr);
    assert_eq!(
        view.read_with(cx, |shell, _| shell.workspace.route().clone()),
        Route::Repository {
            namespace: "studio".into(),
            name: "desk".into(),
        }
    );

    // Switch to Home, then press Space on the repo row: reuses the existing repo tab.
    click(selector(format!("right-tree-tab-{}", home.get())), cx);
    let repo_handle = view.read_with(cx, |shell, _| {
        shell
            .right_sidebar_row_focus
            .get(&RowFocusKey::Tab(repo_tab))
            .cloned()
            .expect("upgraded repo row focus handle")
    });
    cx.update_window_entity(&view, |_, window, cx| {
        window.focus(&repo_handle, cx);
    });
    cx.run_until_parked();
    let count_before = view.read_with(cx, |shell, _| shell.workspace.sessions().len());
    cx.simulate_keystrokes("space");
    cx.run_until_parked();
    assert_eq!(
        view.read_with(cx, |shell, _| shell.workspace.active_id()),
        repo_tab
    );
    assert_eq!(
        view.read_with(cx, |shell, _| shell.workspace.sessions().len()),
        count_before,
        "re-activating repo row must focus existing tab without duplicating"
    );
}
