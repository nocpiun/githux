use super::*;
#[path = "../../bin_support/work_items_fixture.rs"]
mod fixture;
use fixture::{FixtureRuntime, Scene};
use gpui::{AppContext, Entity, Modifiers, TestAppContext, VisualTestContext, size};
use std::cell::RefCell;

fn complete(controller: &mut Controller, request: &Request, runtime: &tokio::runtime::Runtime) {
    let result = runtime.block_on(request.execute(&WorkItemLimits::default()));
    assert!(controller.finish(request, result));
}
#[test]
fn paging_dedup_retry_refresh_and_filter_generation_share_real_adapters() {
    let fixture = FixtureRuntime::new(Scene::AppendFailure);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut controller = Controller::new(
        fixture.accounts.repo_service().work_item_session().unwrap(),
        WorkItemKind::Issue,
    );
    let initial = controller.begin(RequestMode::Replace).unwrap();
    assert!(controller.begin(RequestMode::Replace).is_none());
    complete(&mut controller, &initial, &runtime);
    assert_eq!(controller.rows.len(), 30);
    let append = controller.begin(RequestMode::Append).unwrap();
    complete(&mut controller, &append, &runtime);
    assert_eq!(controller.rows.len(), 30);
    assert!(controller.error.is_some());
    let retry = controller.begin(RequestMode::Append).unwrap();
    complete(&mut controller, &retry, &runtime);
    assert_eq!(controller.rows.len(), 59);
    let old = controller.begin(RequestMode::Append).unwrap();
    let refresh = controller.begin(RequestMode::Replace).unwrap();
    assert!(!controller.finish(
        &old,
        Err(crate::domain::error::GitHubError::Unauthorized.into())
    ));
    complete(&mut controller, &refresh, &runtime);
    assert_eq!(controller.rows.len(), 30);
    let old = controller.begin(RequestMode::Append).unwrap();
    let old_success = runtime.block_on(old.execute(&WorkItemLimits::default()));
    let changed = controller
        .filter(
            WorkItemKind::PullRequest,
            Relation::Created,
            StateFilter::Closed,
        )
        .unwrap();
    assert!(controller.rows.is_empty());
    assert!(!controller.finish(&old, old_success));
    assert!(!controller.finish(
        &old,
        Err(crate::domain::error::GitHubError::Unauthorized.into())
    ));
    complete(&mut controller, &changed, &runtime);
    assert!(
        controller
            .rows
            .iter()
            .all(|item| item.kind == WorkItemKind::PullRequest)
    );
    assert!(
        controller
            .rows
            .iter()
            .any(|item| item.state == ItemState::Merged)
    );
    assert!(
        controller
            .rows
            .iter()
            .any(|item| item.state == ItemState::Closed)
    );
}
#[test]
fn retry_keeps_the_failed_direct_page_even_after_selecting_a_known_page() {
    let fixture = FixtureRuntime::new(Scene::Mixed);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut controller = Controller::new(
        fixture.accounts.repo_service().work_item_session().unwrap(),
        WorkItemKind::Issue,
    );
    let first = controller.begin(RequestMode::Replace).unwrap();
    complete(&mut controller, &first, &runtime);
    let last = controller.begin_page(5).unwrap();
    complete(&mut controller, &last, &runtime);
    let third = controller.begin_page(3).unwrap();
    assert!(controller.finish(
        &third,
        Err(crate::domain::error::GitHubError::Timeout { seconds: 1 }.into())
    ));
    assert_eq!(controller.history.current(), 5);
    assert!(controller.select_known(1));
    let retry = controller.begin(RequestMode::Append).unwrap();
    assert_eq!(retry.cursor.as_ref().map(WorkItemCursor::page), Some(3));
    complete(&mut controller, &retry, &runtime);
    assert_eq!(controller.history.current(), 3);
}

#[test]
fn initial_failure_empty_partial_and_repeatable_fixture() {
    let fixture = FixtureRuntime::new(Scene::InitialFailure);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut controller = Controller::new(
        fixture.accounts.repo_service().work_item_session().unwrap(),
        WorkItemKind::Issue,
    );
    let initial = controller.begin(RequestMode::Replace).unwrap();
    complete(&mut controller, &initial, &runtime);
    assert!(!controller.loaded);
    assert!(!controller.is_empty());
    assert!(controller.error.is_some());
    let retry = controller.begin(RequestMode::Replace).unwrap();
    complete(&mut controller, &retry, &runtime);
    assert_eq!(controller.rows.len(), 30);
    for scene in [Scene::Empty, Scene::Partial, Scene::Mixed, Scene::Mixed] {
        fixture.transport.set_scene(scene);
        let request = controller.begin(RequestMode::Replace).unwrap();
        complete(&mut controller, &request, &runtime);
        assert_eq!(controller.is_empty(), scene == Scene::Empty);
        assert_eq!(!controller.partial.is_empty(), scene == Scene::Partial);
        if scene == Scene::Partial {
            assert!(controller.rows.is_empty());
            assert!(
                controller
                    .partial
                    .contains(&PartialReason::IncompleteResults)
            );
        }
    }
}
#[test]
fn thousand_result_limit_requires_explicit_page_requests_and_never_exceeds_bound() {
    let fixture = FixtureRuntime::new(Scene::Long);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut controller = Controller::new(
        fixture.accounts.repo_service().work_item_session().unwrap(),
        WorkItemKind::Issue,
    );
    let initial = controller.begin(RequestMode::Replace).unwrap();
    complete(&mut controller, &initial, &runtime);
    assert_eq!(
        fixture.transport.requests().len(),
        2,
        "login plus exactly one page"
    );
    let mut pages = 1;
    while controller.next.is_some() {
        let request = controller.begin(RequestMode::Append).unwrap();
        complete(&mut controller, &request, &runtime);
        pages += 1;
    }
    assert_eq!(pages, 34);
    assert!(controller.rows.len() <= 1000);
    assert!(controller.partial.contains(&PartialReason::ResultLimit));
    assert!(controller.begin(RequestMode::Append).is_none());
}
#[test]
fn refresh_failure_retains_rows_cursor_and_retries_replace() {
    let fixture = FixtureRuntime::new(Scene::Mixed);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut controller = Controller::new(
        fixture.accounts.repo_service().work_item_session().unwrap(),
        WorkItemKind::Issue,
    );
    let request = controller.begin(RequestMode::Replace).unwrap();
    complete(&mut controller, &request, &runtime);
    let original = controller.rows.clone();
    let cursor = controller.next.clone();
    fixture.transport.set_scene(Scene::InitialFailure);
    let request = controller.begin(RequestMode::Replace).unwrap();
    complete(&mut controller, &request, &runtime);
    assert_eq!(controller.rows, original);
    assert_eq!(controller.next, cursor);
    assert_eq!(controller.failed_mode, Some(RequestMode::Replace));
    let retry = controller.begin(controller.failed_mode.unwrap()).unwrap();
    complete(&mut controller, &retry, &runtime);
    assert_eq!(controller.rows, original);
    assert!(controller.error.is_none());
}
#[test]
fn account_replacement_rejects_old_success_and_old_error_and_rebind_clears_rows() {
    let fixture = FixtureRuntime::new(Scene::Mixed);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut controller = Controller::new(
        fixture.accounts.repo_service().work_item_session().unwrap(),
        WorkItemKind::Issue,
    );
    let old = controller.begin(RequestMode::Replace).unwrap();
    let result = runtime.block_on(old.execute(&WorkItemLimits::default()));
    runtime
        .block_on(
            fixture
                .accounts
                .login(crate::auth::token::Pat::from_str("synthetic-new-token")),
        )
        .unwrap();
    assert!(!controller.finish(&old, result));
    assert!(!controller.finish(
        &old,
        Err(crate::domain::error::GitHubError::Unauthorized.into())
    ));
    controller.rebind(fixture.accounts.repo_service().work_item_session().unwrap());
    assert!(controller.rows.is_empty());
    let request = controller.begin(RequestMode::Replace).unwrap();
    complete(&mut controller, &request, &runtime);
    assert_eq!(controller.rows.len(), 30);
}
#[test]
fn delayed_old_filter_response_cannot_replace_created_rows() {
    let fixture = FixtureRuntime::new(Scene::Delayed);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut controller = Controller::new(
        fixture.accounts.repo_service().work_item_session().unwrap(),
        WorkItemKind::Issue,
    );
    runtime.block_on(async {
        let old = controller.begin(RequestMode::Replace).unwrap();
        let limits = WorkItemLimits::default();
        let old_future = old.execute(&limits);
        tokio::pin!(old_future);
        tokio::select! {
            _ = &mut old_future => panic!("expected delayed fixture"),
            _ = tokio::time::sleep(std::time::Duration::from_millis(50)) => {}
        }
        let created = controller
            .filter(WorkItemKind::Issue, Relation::Created, StateFilter::Open)
            .unwrap();
        let result = created.execute(&WorkItemLimits::default()).await;
        assert!(controller.finish(&created, result));
        assert!(!controller.rows.is_empty());
        assert!(controller.rows.iter().all(|row| row.id >= 15000));
        assert!(!controller.finish(&old, old_future.await));
        assert!(controller.rows.iter().all(|row| row.id >= 15000));
    });
}
fn open(
    cx: &mut TestAppContext,
    scene: Scene,
) -> (
    FixtureRuntime,
    Entity<WorkItemsView>,
    &mut VisualTestContext,
) {
    open_kind(cx, scene, WorkItemKind::Issue)
}

fn open_kind(
    cx: &mut TestAppContext,
    scene: Scene,
    kind: WorkItemKind,
) -> (
    FixtureRuntime,
    Entity<WorkItemsView>,
    &mut VisualTestContext,
) {
    let fixture = FixtureRuntime::new(scene);
    cx.update(ely_core::init_for_tests);
    let repos = fixture.accounts.repo_service();
    let executor = fixture.executor.clone();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut controller = Controller::new(repos.work_item_session().unwrap(), kind);
    let request = controller.begin(RequestMode::Replace).unwrap();
    let result = runtime.block_on(request.execute(&WorkItemLimits::default()));
    assert!(controller.finish(&request, result));
    let accounts = fixture.accounts.clone();
    let (view, cx) = cx.add_window_view(move |window, cx| {
        WorkItemsView::with_controller(controller, accounts.repo_service(), executor, window, cx)
    });
    cx.update(|window, _| window.activate_window());
    (fixture, view, cx)
}
fn load(view: &Entity<WorkItemsView>, cx: &mut VisualTestContext, mode: RequestMode) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let request = view
        .update(cx, |view, _| view.controller.begin(mode))
        .expect("requestable");
    let result = runtime.block_on(request.execute(&WorkItemLimits::default()));
    view.update(cx, |view, cx| {
        assert!(view.apply_result(&request, result, cx))
    });
    cx.run_until_parked();
}
#[gpui::test]
fn list_edges_and_scrollbar_lane_survive_narrow_resize(cx: &mut TestAppContext) {
    let (_fixture, view, cx) = open(cx, Scene::Mixed);
    // Exercise the content edge with no visible pagination footer.
    view.update(cx, |view, cx| {
        view.controller.next = None;
        view.controller.last = None;
        view.controller.total_count = None;
        cx.notify();
    });
    for dimensions in [size(px(960.0), px(740.0)), size(px(420.0), px(550.0))] {
        cx.simulate_resize(dimensions);
        cx.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.focus.focus(window, cx);
                cx.notify();
            })
        });
        cx.simulate_keystrokes("home");
        for _ in 0..3 {
            cx.update(|w, _| w.refresh());
            cx.run_until_parked();
        }
        view.update(cx, |view, cx| {
            view.bars.snap(true);
            cx.notify();
        });
        cx.run_until_parked();
        let viewport = view.read_with(cx, |view, _| view.list.viewport_bounds());
        let first = cx.debug_bounds("work-item-10000").unwrap();
        let page = cx.debug_bounds("global-work-items").unwrap();
        let fixed_header = cx.debug_bounds("work-fixed-header").unwrap();
        assert!((viewport.top() - fixed_header.bottom()).abs() < px(0.01));
        assert!((viewport.bottom() - page.bottom()).abs() < px(0.01));
        let expected_start = view.read_with(cx, |v, _| {
            if v.controller.error.is_some() || !v.controller.partial.is_empty() {
                px(8.0)
            } else {
                px(16.0)
            }
        });
        assert!((first.top() - viewport.top() - expected_start).abs() < px(0.01));
        assert!(first.bottom() <= viewport.bottom());
        let hit = cx.debug_bounds("work-scrollbar-thumb").unwrap();
        let line = cx.debug_bounds("work-scrollbar-line").unwrap();
        assert!(first.right() <= hit.left());
        assert!(line.left() - first.right() <= px(4.0));
        cx.simulate_keystrokes("end");
        cx.run_until_parked();
        let last_id = view.read_with(cx, |view, _| view.controller.rows.last().unwrap().id);
        let last = cx
            .debug_bounds(Box::leak(format!("work-item-{last_id}").into_boxed_str()))
            .unwrap();
        assert!((viewport.bottom() - last.bottom() - px(8.0)).abs() < px(0.02));
    }
}

#[gpui::test]
fn endpoint_global_footer_spacing_is_preserved(cx: &mut TestAppContext) {
    let (_fixture, view, cx) = open(cx, Scene::Mixed);
    for dimensions in [size(px(960.0), px(740.0)), size(px(420.0), px(550.0))] {
        cx.simulate_resize(dimensions);
        cx.update(|w, cx| view.update(cx, |v, cx| v.focus.focus(w, cx)));
        cx.simulate_keystrokes("home");
        cx.run_until_parked();
        let footer = cx
            .debug_bounds("work-list-pager")
            .expect("a continuation has a pager");
        let root = cx.debug_bounds("global-work-items").unwrap();
        let viewport = view.read_with(cx, |v, _| v.list.viewport_bounds());
        let first = cx.debug_bounds("work-item-10000").unwrap();
        assert!((footer.bottom() - root.bottom()).abs() < px(0.01));
        assert!((viewport.bottom() - footer.top()).abs() < px(0.01));
        let current_page = cx.debug_bounds("pager-page-1").unwrap();
        assert!((current_page.size.height - px(28.0)).abs() < px(0.01));
        assert!((current_page.top() - footer.top() - px(6.0)).abs() < px(0.01));
        assert!((footer.bottom() - current_page.bottom() - px(6.0)).abs() < px(0.01));
        assert!((first.top() - viewport.top() - px(16.0)).abs() < px(0.01));
        view.update(cx, |v, cx| {
            v.list.scroll_to(gpui::ListOffset {
                item_ix: 12,
                offset_in_item: px(0.0),
            });
            cx.notify();
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("work-item-10013").is_some());
        assert!(cx.debug_bounds("work-item-10000").is_none());
        cx.simulate_keystrokes("end");
        view.update(cx, |v, cx| {
            v.bars.snap(true);
            cx.notify();
        });
        cx.run_until_parked();
        let last = cx.debug_bounds("work-item-10029").unwrap();
        let track = cx.debug_bounds("work-scrollbar").unwrap();
        let thumb = cx.debug_bounds("work-scrollbar-thumb").unwrap();
        assert!((footer.top() - last.bottom() - px(8.0)).abs() < px(0.02));
        assert!((track.top() - viewport.top() - px(17.5)).abs() < px(0.02));
        assert!((footer.top() - track.bottom() - px(9.5)).abs() < px(0.02));
        assert!(track.top() <= thumb.top());
        let bottom_gap = (thumb.bottom() - track.bottom()).abs();
        assert!(
            bottom_gap <= px(0.02),
            "End left the thumb bottom at {:?} and the track bottom at {:?} in the {dimensions:?} pane (difference: {bottom_gap:?})",
            thumb.bottom(),
            track.bottom(),
        );
        eprintln!(
            "global pane={dimensions:?}, footer={footer:?}, viewport={viewport:?}, track={track:?}, thumb={thumb:?}, bottom difference={bottom_gap:?}"
        );
    }
}

#[gpui::test]
fn real_rows_repository_callback_and_unconnected_title(cx: &mut TestAppContext) {
    let (_fixture, view, cx) = open(cx, Scene::Mixed);
    cx.simulate_resize(size(px(900.0), px(650.0)));
    cx.run_until_parked();
    assert!(cx.debug_bounds("work-item-10000").is_some());
    let actions = Rc::new(RefCell::new(Vec::new()));
    let sink = actions.clone();
    view.update(cx, |view, _| {
        view.on_repository(Rc::new(move |navigation, _, _| {
            sink.borrow_mut().push(navigation.repository)
        }))
    });
    let title = cx.debug_bounds("work-title-10000").unwrap().center();
    cx.simulate_click(title, Modifiers::none());
    assert!(actions.borrow().is_empty());
    let repo = cx.debug_bounds("work-repo-10000").unwrap().center();
    cx.simulate_click(repo, Modifiers::none());
    assert_eq!(actions.borrow().len(), 1);
    assert_eq!(actions.borrow()[0].owner, "acme");
    assert_eq!(
        actions.borrow()[0].name,
        "a-very-long-repository-name-for-narrow-layouts"
    );
    // Keyboard activation is the same explicit repository target.
    view.update(cx, |view, cx| {
        view.selected = Some(10000);
        cx.notify();
    });
    cx.run_until_parked();
    assert_eq!(
        actions.borrow().len(),
        1,
        "selection alone does not navigate or open details"
    );
}

/// A title without an activation callback is plain text, not a dead link: it must not get a
/// Link role, a Tab stop or a pointer cursor that would promise keyboard/screen-reader users an
/// action that does nothing. The repository link keeps the only keyboard entry. Home's titles
/// still carry an action, so they stay focusable links (covered by Home's own tests).
#[gpui::test]
fn unconnected_title_is_not_a_tab_stop(cx: &mut TestAppContext) {
    let (_fixture, view, cx) = open(cx, Scene::Mixed);
    cx.simulate_resize(size(px(900.0), px(650.0)));
    cx.run_until_parked();

    let actions = Rc::new(RefCell::new(Vec::new()));
    let sink = actions.clone();
    view.update(cx, |view, _| {
        view.on_repository(Rc::new(move |navigation, _, _| {
            sink.borrow_mut().push(navigation.repository)
        }))
    });

    // Focus the list, then step Tab stops and press Enter until the repository link activates.
    // Before the fix the title was a focusable dead link (tab_index 0, no action) between the
    // list and the repository link, so Enter on the first stop did nothing. Now the title is not
    // a Tab stop and Enter on the first stop after the list opens the repository.
    cx.update(|window, cx| view.update(cx, |view, cx| view.focus.focus(window, cx)));
    cx.run_until_parked();
    // A single Tab step must land on the repository link: the title is not a Tab stop, so it
    // cannot sit between the list and the repository entry.
    cx.update(|window, cx| window.focus_next(cx));
    cx.simulate_keystrokes("enter");
    cx.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse("enter").unwrap(),
    });
    cx.run_until_parked();
    assert_eq!(
        actions.borrow().len(),
        1,
        "the first Tab stop after the list must be the repository link, not a dead title"
    );
}
#[gpui::test]
fn append_then_keyboard_last_row_and_filter_render_real_identity(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (fixture, view, cx) = open(cx, Scene::Mixed);
    load(&view, cx, RequestMode::Append);
    wait_for_neighbors(&view, cx, 2);
    assert_eq!(view.read_with(cx, |view, _| view.controller.rows.len()), 59);
    let requests = fixture.transport.requests().len();
    let previous = cx.debug_bounds("pager-previous").unwrap();
    cx.simulate_click(previous.center(), Modifiers::none());
    cx.run_until_parked();
    assert!(cx.debug_bounds("work-item-10000").is_some());
    let second = cx.debug_bounds("pager-page-2").unwrap();
    cx.simulate_click(second.center(), Modifiers::none());
    cx.run_until_parked();
    assert!(cx.debug_bounds("work-item-10031").is_some());
    assert!(cx.debug_bounds("work-item-10029").is_none());
    assert_eq!(fixture.transport.requests().len(), requests);
    cx.update(|window, cx| view.update(cx, |view, cx| view.focus.focus(window, cx)));
    cx.simulate_keystrokes("end");
    cx.run_until_parked();
    assert!(cx.debug_bounds("work-item-10059").is_some());
    view.update(cx, |view, cx| {
        let request = view
            .controller
            .filter(
                WorkItemKind::PullRequest,
                Relation::Created,
                StateFilter::Closed,
            )
            .unwrap();
        view.reset_list();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let result = runtime.block_on(request.execute(&WorkItemLimits::default()));
        assert!(view.apply_result(&request, result, cx));
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("work-item-25000").is_some());
    assert!(cx.debug_bounds("work-item-10000").is_none());
}
#[gpui::test]
fn bounded_virtual_list_keyboard_end_and_no_render_requests(cx: &mut TestAppContext) {
    let (fixture, view, cx) = open(cx, Scene::Mixed);
    cx.simulate_resize(size(px(420.0), px(450.0)));
    cx.run_until_parked();
    assert!(cx.debug_bounds("work-item-10000").is_some());
    assert!(cx.debug_bounds("work-item-10029").is_none());
    let count = fixture.transport.requests().len();
    for _ in 0..4 {
        view.update(cx, |_, cx| cx.notify());
        cx.run_until_parked();
    }
    assert_eq!(fixture.transport.requests().len(), count);
    cx.update(|window, cx| view.update(cx, |view, cx| view.focus.focus(window, cx)));
    cx.simulate_keystrokes("end");
    cx.run_until_parked();
    assert!(cx.debug_bounds("work-item-10029").is_some());
    let bounds = cx.debug_bounds("work-rows").unwrap();
    assert!(bounds.size.width <= px(420.0));
    assert!(bounds.size.height < px(450.0));
    let title = cx.debug_bounds("work-title-10029").unwrap();
    let row = cx.debug_bounds("work-item-10029").unwrap();
    assert!(
        title.right() <= bounds.right(),
        "title {title:?} outside rows {bounds:?}"
    );
    assert!(
        row.right() <= bounds.right(),
        "row {row:?} outside rows {bounds:?}"
    );
}

fn wait_for_work_list_page(
    view: &Entity<WorkItemsView>,
    cx: &mut VisualTestContext,
    expected: usize,
) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        cx.executor().advance_clock(Duration::from_millis(16));
        cx.run_until_parked();
        if view.read_with(cx, |view, _| {
            assert!(
                view.controller.error.is_none(),
                "{:?}",
                view.controller.error
            );
            view.controller.loaded
                && view.controller.history.current() == expected
                && view.controller.busy.is_none()
        }) {
            return;
        }
        assert!(Instant::now() < deadline, "page {expected} did not settle");
        std::thread::yield_now();
    }
}

#[gpui::test]
fn both_global_lists_select_warmed_pages_from_the_responsive_pager(cx: &mut TestAppContext) {
    // The real click dispatches to the Tokio worker, which wakes GPUI through a oneshot.
    cx.executor().allow_parking();
    for kind in [WorkItemKind::Issue, WorkItemKind::PullRequest] {
        let fixture = FixtureRuntime::new(Scene::Mixed);
        let (view, window) = mount_search(cx, &fixture, kind);
        window.update(|window, _| window.activate_window());
        window.simulate_resize(size(px(360.0), px(620.0)));
        wait_for_neighbors(&view, window, 1);
        assert_eq!(search_pages(&fixture), [1, 2, 3, 4]);
        assert!(window.debug_bounds("pager-page-3").is_none());
        let gap = window.debug_bounds("pager-gap-after").unwrap();
        window.simulate_click(gap.center(), Modifiers::none());
        window.run_until_parked();
        let menu = window.debug_bounds("pager-gap-menu").unwrap();
        let third = window.debug_bounds("pager-menu-page-3").unwrap();
        assert!(menu.contains(&third.center()));
        window.simulate_click(third.center(), Modifiers::none());
        wait_for_work_list_page(&view, window, 3);
        assert!(window.debug_bounds("pager-gap-menu").is_none());

        window.simulate_resize(size(px(900.0), px(620.0)));
        window.run_until_parked();
        assert!(window.debug_bounds("pager-page-4").is_some());
        assert!(window.debug_bounds("pager-gap").is_none());
        for (selector, page) in [("pager-page-1", 1), ("pager-page-5", 5)] {
            let control = window.debug_bounds(selector).unwrap();
            window.simulate_click(control.center(), Modifiers::none());
            wait_for_work_list_page(&view, window, page);
        }
        let requests = fixture.transport.requests();
        assert_eq!(
            search_pages(&fixture)
                .into_iter()
                .filter(|&page| page == 3)
                .count(),
            1,
            "selecting the warmed third page must not request it again"
        );
        assert!(
            requests
                .iter()
                .filter(|url| url.contains("/search/issues"))
                .all(|url| url.contains("assignee%3Atest-user") && url.contains("is%3Aopen"))
        );
    }
}

fn search_pages(fixture: &FixtureRuntime) -> Vec<usize> {
    fixture
        .transport
        .requests()
        .iter()
        .filter_map(|url| {
            let url = reqwest::Url::parse(url).ok()?;
            url.query_pairs()
                .find(|(key, _)| key == "page")?
                .1
                .parse()
                .ok()
        })
        .collect()
}

fn wait_for_neighbors(view: &Entity<WorkItemsView>, cx: &mut VisualTestContext, current: usize) {
    wait_for_work_list_page(view, cx, current);
    let deadline = Instant::now() + Duration::from_secs(5);
    while view.read_with(cx, |view, _| view.warming.is_some()) {
        cx.executor().advance_clock(Duration::from_millis(16));
        cx.run_until_parked();
        assert!(Instant::now() < deadline, "neighbors did not settle");
        std::thread::yield_now();
    }
}

fn wait_for_quiet(view: &Entity<WorkItemsView>, cx: &mut VisualTestContext) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        cx.executor().advance_clock(Duration::from_millis(16));
        cx.run_until_parked();
        if view.read_with(cx, |view, _| {
            view.controller.busy.is_none() && view.warming.is_none()
        }) {
            return;
        }
        assert!(Instant::now() < deadline, "the list did not settle");
        std::thread::yield_now();
    }
}

fn mount_search<'a>(
    cx: &'a mut TestAppContext,
    fixture: &FixtureRuntime,
    kind: WorkItemKind,
) -> (Entity<WorkItemsView>, &'a mut VisualTestContext) {
    cx.executor().allow_parking();
    cx.update(ely_core::init_for_tests);
    cx.add_window_view(|window, cx| {
        WorkItemsView::new(
            fixture.accounts.repo_service(),
            fixture.executor.clone(),
            kind,
            window,
            cx,
        )
        .unwrap()
    })
}

#[gpui::test]
fn both_global_lists_warm_only_the_active_window_and_reuse_ready_pages(cx: &mut TestAppContext) {
    for kind in [WorkItemKind::Issue, WorkItemKind::PullRequest] {
        let fixture = FixtureRuntime::new(Scene::Long);
        let (view, window) = mount_search(cx, &fixture, kind);
        wait_for_neighbors(&view, window, 1);
        assert_eq!(search_pages(&fixture), [1, 2, 3, 4]);
        view.update(window, |view, cx| {
            view.go_to_page(3, cx);
            assert!(!view.is_refreshing());
            assert_eq!(view.controller.history.current(), 3);
        });
        wait_for_neighbors(&view, window, 3);
        assert_eq!(search_pages(&fixture), [1, 2, 3, 4, 5]);
        view.update(window, |view, cx| view.go_to_page(10, cx));
        wait_for_neighbors(&view, window, 10);
        assert_eq!(search_pages(&fixture), [1, 2, 3, 4, 5, 10, 8, 9, 11, 12]);
        view.update(window, |view, cx| view.go_to_page(34, cx));
        wait_for_neighbors(&view, window, 34);
        assert_eq!(&search_pages(&fixture)[10..], &[34, 33, 32, 31]);
        view.update(window, |view, cx| {
            view.go_to_page(33, cx);
            view.go_to_page(34, cx);
            assert!(!view.is_refreshing());
        });
        wait_for_neighbors(&view, window, 34);
        assert_eq!(&search_pages(&fixture)[10..], &[34, 33, 32, 31]);
    }
}

#[gpui::test]
fn an_unsolicited_global_failure_is_quiet_and_selection_retries_the_same_page(
    cx: &mut TestAppContext,
) {
    let fixture = FixtureRuntime::new(Scene::AppendFailure);
    let (view, window) = mount_search(cx, &fixture, WorkItemKind::Issue);
    wait_for_neighbors(&view, window, 1);
    assert_eq!(search_pages(&fixture), [1, 2]);
    assert!(view.read_with(window, |view, _| view.controller.error.is_none()));
    view.update(window, |view, cx| view.go_to_page(2, cx));
    wait_for_neighbors(&view, window, 2);
    assert_eq!(search_pages(&fixture), [1, 2, 2, 3, 4]);
}

#[gpui::test]
fn a_fresh_search_range_retires_conflicting_ready_neighbors(cx: &mut TestAppContext) {
    let fixture = FixtureRuntime::new(Scene::Mixed);
    let (view, window) = mount_search(cx, &fixture, WorkItemKind::Issue);
    wait_for_neighbors(&view, window, 1);
    view.read_with(window, |view, _| {
        assert!(view.prefetch.get(2).is_some());
        assert_eq!(view.controller.last.as_ref().unwrap().page(), 5);
    });
    fixture.transport.set_scene(Scene::Long);
    view.update(window, |view, cx| view.go_to_page(5, cx));
    wait_for_neighbors(&view, window, 5);
    view.update(window, |view, cx| {
        assert!(view.prefetch.get(2).is_none());
        view.go_to_page(1, cx);
        view.go_to_page(2, cx);
    });
    wait_for_work_list_page(&view, window, 2);
    assert_eq!(
        search_pages(&fixture)
            .into_iter()
            .filter(|&page| page == 2)
            .count(),
        2
    );
    assert_eq!(
        view.read_with(window, |view, _| view
            .controller
            .last
            .as_ref()
            .unwrap()
            .page()),
        34
    );
}

#[gpui::test]
fn a_complete_next_only_reply_retires_the_older_last_and_its_range(cx: &mut TestAppContext) {
    let fixture = FixtureRuntime::new(Scene::Mixed);
    // The first page is active-only, so returning to it reads again and refreshes the range.
    fixture.transport.mark_page_no_store(1);
    let (view, window) = mount_search(cx, &fixture, WorkItemKind::Issue);
    wait_for_neighbors(&view, window, 1);
    view.read_with(window, |view, _| {
        assert_eq!(view.controller.last.as_ref().unwrap().page(), 5);
        assert!(view.controller.history.allows(5));
    });

    // From here GitHub returns a complete page without a Last link. The older Last must not keep
    // offering pages the fresh page count no longer supports.
    fixture.transport.omit_last_link();
    fixture.transport.set_total_count(90);
    view.update(window, |view, cx| {
        view.cancel_prefetch();
        view.prefetch = PagePrefetch::default();
        view.go_to_page(2, cx);
    });
    wait_for_work_list_page(&view, window, 2);
    let page_two = view.read_with(window, |view, _| {
        assert!(view.controller.last.is_none());
        assert_eq!(view.controller.history.page_limit(), Some(3));
        assert!(!view.controller.history.allows(5));
        assert!(view.controller.page_cursor(5).is_none());
        view.controller.rows[view.controller.history.range()]
            .iter()
            .map(|row| row.id)
            .collect::<Vec<_>>()
    });
    window.run_until_parked();
    assert!(window.debug_bounds("pager-page-5").is_none());

    // A later reply that confirms the larger range again restores the retained page.
    fixture.transport.set_total_count(150);
    view.update(window, |view, cx| view.go_to_page(1, cx));
    wait_for_neighbors(&view, window, 1);
    view.read_with(window, |view, _| {
        assert!(view.controller.history.allows(5));
    });
    view.update(window, |view, cx| {
        view.go_to_page(2, cx);
        assert_eq!(view.controller.history.current(), 2);
        assert_eq!(
            view.controller.rows[view.controller.history.range()]
                .iter()
                .map(|row| row.id)
                .collect::<Vec<_>>(),
            page_two
        );
    });
}

#[gpui::test]
fn a_terminal_reread_retires_the_earlier_next_only_limit(cx: &mut TestAppContext) {
    let fixture = FixtureRuntime::new(Scene::Mixed);
    let (view, window) = mount_search(cx, &fixture, WorkItemKind::Issue);
    wait_for_neighbors(&view, window, 1);
    view.update(window, |view, cx| view.go_to_page(5, cx));
    wait_for_neighbors(&view, window, 5);
    view.read_with(window, |view, _| {
        assert_eq!(view.controller.history.page_limit(), Some(5));
    });

    // From here GitHub omits Last and the count shrinks; page 2 is read again as the last page.
    // A complete terminal reply must cap the range at that page instead of keeping the earlier
    // five-page bound from the old Next/Last metadata.
    fixture.transport.omit_last_link();
    fixture.transport.mark_page_no_store(2);
    fixture.transport.set_total_count(60);
    view.update(window, |view, cx| {
        view.cancel_prefetch();
        view.prefetch = PagePrefetch::default();
        view.go_to_page(2, cx);
    });
    wait_for_work_list_page(&view, window, 2);
    view.read_with(window, |view, _| {
        assert!(view.controller.next.is_none());
        assert_eq!(view.controller.history.page_limit(), Some(2));
        assert!(!view.controller.history.allows(5));
    });
    window.run_until_parked();
    assert!(window.debug_bounds("pager-page-5").is_none());
    let before = search_pages(&fixture);
    view.update(window, |view, cx| {
        view.go_to_page(5, cx);
        assert_eq!(view.controller.history.current(), 2);
        assert!(!view.is_refreshing());
    });
    assert_eq!(search_pages(&fixture), before);
}

#[gpui::test]
fn an_incomplete_reply_keeps_the_confirmed_last_as_a_direct_target(cx: &mut TestAppContext) {
    let fixture = FixtureRuntime::new(Scene::Mixed);
    // Page 2 is active-only, so revisiting it reads again and its IncompleteResults reply carries
    // no usable end evidence.
    fixture.transport.mark_page_no_store(2);
    let (view, window) = mount_search(cx, &fixture, WorkItemKind::Issue);
    wait_for_neighbors(&view, window, 1);
    view.read_with(window, |view, _| {
        assert_eq!(
            view.controller.last.as_ref().map(WorkItemCursor::page),
            Some(5)
        );
    });

    fixture.transport.mark_page_partial(2);
    fixture.transport.set_total_count(90);
    view.update(window, |view, cx| view.go_to_page(2, cx));
    wait_for_work_list_page(&view, window, 2);
    view.read_with(window, |view, _| {
        assert!(
            view.controller
                .partial
                .contains(&PartialReason::IncompleteResults)
        );
        // The confirmed Last and its range survive the incomplete reply.
        assert_eq!(
            view.controller.last.as_ref().map(WorkItemCursor::page),
            Some(5)
        );
        assert_eq!(view.controller.history.page_limit(), Some(5));
    });
    window.run_until_parked();
    assert!(
        window.debug_bounds("pager-page-5").is_some(),
        "the confirmed page 5 stays a direct target"
    );

    // The unvisited page 5 opens from the pager.
    let target = window.debug_bounds("pager-page-5").unwrap();
    window.simulate_click(target.center(), Modifiers::none());
    wait_for_work_list_page(&view, window, 5);
}

#[gpui::test]
fn a_partial_first_page_reread_keeps_visited_next_for_navigation(cx: &mut TestAppContext) {
    let fixture = FixtureRuntime::new(Scene::Mixed);
    fixture.transport.mark_page_no_store(1);
    fixture.transport.omit_last_link();
    fixture.transport.set_total_count(90);
    let (view, window) = mount_search(cx, &fixture, WorkItemKind::Issue);
    wait_for_neighbors(&view, window, 1);

    view.update(window, |view, cx| view.go_to_page(2, cx));
    wait_for_work_list_page(&view, window, 2);
    let page_two_reads = search_pages(&fixture)
        .into_iter()
        .filter(|page| *page == 2)
        .count();

    fixture.transport.mark_page_partial(1);
    view.update(window, |view, cx| view.go_to_page(1, cx));
    wait_for_work_list_page(&view, window, 1);
    view.read_with(window, |view, _| {
        assert!(
            view.controller
                .partial
                .contains(&PartialReason::IncompleteResults)
        );
        assert_eq!(
            view.controller.next.as_ref().map(WorkItemCursor::page),
            Some(2),
            "the reread must keep the saved Next cursor"
        );
        assert_eq!(view.controller.history.page_limit(), Some(3));
    });

    view.update(window, |view, cx| view.go_to_page(2, cx));
    wait_for_work_list_page(&view, window, 2);
    assert_eq!(
        search_pages(&fixture)
            .into_iter()
            .filter(|page| *page == 2)
            .count(),
        page_two_reads,
        "the retained Next should promote the visited reusable page"
    );
}
#[gpui::test]
fn a_ready_page_from_a_superseded_range_is_warmed_again(cx: &mut TestAppContext) {
    let fixture = FixtureRuntime::new(Scene::Mixed);
    // Next-only pagination: page 1 confirms four pages, page 2 then reports five.
    fixture.transport.omit_last_link();
    fixture.transport.set_total_count(120);
    fixture.transport.set_page_total(2, 123);
    let (view, window) = mount_search(cx, &fixture, WorkItemKind::Issue);
    wait_for_neighbors(&view, window, 1);
    view.read_with(window, |view, _| {
        assert_eq!(view.controller.history.page_limit(), Some(4));
        assert!(view.prefetch.get(2).is_some());
    });

    // Let the speculative window finish before opening page 2, so page 3 is ready under the
    // four-page range.
    wait_for_quiet(&view, window);
    view.update(window, |view, cx| view.go_to_page(2, cx));
    wait_for_neighbors(&view, window, 2);
    view.read_with(window, |view, _| {
        assert_eq!(view.controller.history.page_limit(), Some(5));
    });
    wait_for_quiet(&view, window);

    let reads = |page: usize| {
        search_pages(&fixture)
            .into_iter()
            .filter(|&requested| requested == page)
            .count()
    };
    let before = reads(3);
    // The superseded ready page 3 is replaced by one warmed under the new range, so opening it
    // costs exactly one read rather than a rejected slot plus a foreground read.
    view.update(window, |view, cx| view.go_to_page(3, cx));
    wait_for_work_list_page(&view, window, 3);
    view.read_with(window, |view, _| {
        assert_eq!(view.controller.history.current(), 3);
    });
    assert_eq!(reads(3), before, "the warmed page 3 was reused");
}

#[gpui::test]
fn consecutive_warmed_pages_need_no_extra_reads(cx: &mut TestAppContext) {
    let fixture = FixtureRuntime::new(Scene::Mixed);
    let (view, window) = mount_search(cx, &fixture, WorkItemKind::Issue);
    wait_for_neighbors(&view, window, 1);
    view.read_with(window, |view, _| {
        assert!(view.prefetch.get(3).is_some());
        assert!(view.prefetch.get(4).is_some());
    });
    let reads = |page: usize| {
        search_pages(&fixture)
            .into_iter()
            .filter(|&requested| requested == page)
            .count()
    };
    let (before_three, before_four) = (reads(3), reads(4));

    // Opening two consecutive warmed pages must not invalidate either one.
    view.update(window, |view, cx| view.go_to_page(3, cx));
    wait_for_work_list_page(&view, window, 3);
    view.update(window, |view, cx| view.go_to_page(4, cx));
    wait_for_work_list_page(&view, window, 4);
    view.read_with(window, |view, _| {
        assert_eq!(view.controller.history.current(), 4);
        assert!(!view.is_refreshing());
    });
    assert_eq!(reads(3), before_three, "warmed page 3 was reread");
    assert_eq!(reads(4), before_four, "warmed page 4 was reread");
}

#[gpui::test]
fn a_shrinking_range_retires_a_ready_page_read_under_the_older_count(cx: &mut TestAppContext) {
    let fixture = FixtureRuntime::new(Scene::Mixed);
    // This fixture never sends Last, so `last` stays unset throughout: only the fresh page count
    // bounds the range. Page 4 is active-only, so the shrink is confirmed by a real terminal read.
    fixture.transport.omit_last_link();
    fixture.transport.mark_page_no_store(4);
    let (view, window) = mount_search(cx, &fixture, WorkItemKind::Issue);
    wait_for_neighbors(&view, window, 1);
    view.read_with(window, |view, _| {
        assert!(view.controller.last.is_none());
        assert_eq!(view.controller.history.page_limit(), Some(5));
        assert!(view.prefetch.get(2).is_some());
    });

    // Open the ready page 3 without touching its neighbours, then walk its own Next links to the
    // tail at the larger count.
    view.update(window, |view, cx| view.go_to_page(3, cx));
    wait_for_neighbors(&view, window, 3);
    view.update(window, |view, cx| view.go_to_page(4, cx));
    wait_for_neighbors(&view, window, 4);
    view.update(window, |view, cx| view.go_to_page(5, cx));
    wait_for_neighbors(&view, window, 5);
    assert!(window.debug_bounds("work-item-10121").is_some());

    // Back on the visited page 3 the range is still unbounded, and page 2 is still ready.
    view.update(window, |view, cx| view.go_to_page(3, cx));
    window.run_until_parked();
    view.read_with(window, |view, _| {
        assert!(view.controller.last.is_none());
        assert!(view.prefetch.get(2).is_some());
    });

    // The count drops, so following page 3's Next reaches the active-only page 4 again and that
    // reply is terminal: the range now ends at page 4.
    fixture.transport.set_total_count(120);
    view.update(window, |view, cx| view.go_to_page(4, cx));
    wait_for_work_list_page(&view, window, 4);
    view.read_with(window, |view, _| {
        assert!(view.controller.last.is_none());
        assert!(view.controller.next.is_none());
        assert_eq!(view.controller.history.page_limit(), Some(4));
        assert!(!view.controller.history.allows(5));
        assert!(view.controller.history.contains(5));
    });
    window.run_until_parked();
    assert!(window.debug_bounds("pager-page-5").is_none());

    // Returning through the reusable page 1 and opening the page 2 warmed under the older count
    // must not restore the five-page range.
    view.update(window, |view, cx| view.go_to_page(1, cx));
    window.run_until_parked();
    assert!(view.read_with(window, |view, _| view.controller.history.current() == 1));
    view.update(window, |view, cx| view.go_to_page(2, cx));
    wait_for_work_list_page(&view, window, 2);
    view.read_with(window, |view, _| {
        assert!(view.controller.last.is_none());
        assert_eq!(view.controller.history.page_limit(), Some(4));
        assert!(!view.controller.history.allows(5));
    });
    window.run_until_parked();
    assert!(window.debug_bounds("pager-page-5").is_none());
    let before = search_pages(&fixture);
    view.update(window, |view, cx| {
        view.go_to_page(5, cx);
        assert_eq!(view.controller.history.current(), 2);
        assert!(!view.is_refreshing());
    });
    assert_eq!(search_pages(&fixture), before);
}

#[gpui::test]
fn an_incomplete_reread_keeps_pages_warmed_under_the_same_range(cx: &mut TestAppContext) {
    let fixture = FixtureRuntime::new(Scene::Mixed);
    // Last is omitted, so page 2 alone bounds the range at four pages. Page 2 is active-only, so
    // leaving it expires its rows and returning reads it again.
    fixture.transport.omit_last_link();
    fixture.transport.set_total_count(120);
    fixture.transport.mark_page_no_store(2);
    let (view, window) = mount_search(cx, &fixture, WorkItemKind::Issue);
    wait_for_neighbors(&view, window, 1);
    view.update(window, |view, cx| view.go_to_page(2, cx));
    wait_for_neighbors(&view, window, 2);
    view.read_with(window, |view, _| {
        assert_eq!(view.controller.history.page_limit(), Some(4));
        assert!(view.prefetch.get(3).is_some());
    });

    // The reread of page 2 reports IncompleteResults: not definitive evidence, so the confirmed
    // range and the revision stay put and pages warmed under them must remain usable.
    fixture.transport.mark_page_partial(2);
    fixture.transport.set_total_count(150);
    view.update(window, |view, cx| view.go_to_page(1, cx));
    window.run_until_parked();
    view.update(window, |view, cx| view.go_to_page(2, cx));
    wait_for_work_list_page(&view, window, 2);
    view.read_with(window, |view, _| {
        assert!(
            view.controller
                .partial
                .contains(&PartialReason::IncompleteResults)
        );
        assert_eq!(view.controller.history.page_limit(), Some(4));
    });

    // The warmed page 3 is reused as-is and keeps its validated Next, even though the fresh count
    // grew: an incomplete reread must not invalidate pages warmed under the same range.
    let reads = |page: usize| {
        search_pages(&fixture)
            .into_iter()
            .filter(|&requested| requested == page)
            .count()
    };
    let warmed_three = reads(3);
    view.update(window, |view, cx| view.go_to_page(3, cx));
    wait_for_work_list_page(&view, window, 3);
    view.read_with(window, |view, _| {
        assert_eq!(view.controller.history.current(), 3);
        assert!(!view.is_refreshing());
        assert_eq!(
            view.controller.next.as_ref().map(WorkItemCursor::page),
            Some(4),
            "a page warmed under the same range keeps its validated Next"
        );
        assert_eq!(view.controller.history.page_limit(), Some(4));
    });
    assert_eq!(reads(3), warmed_three, "the warmed page 3 was not reread");
}

#[gpui::test]
fn a_stale_terminal_page_does_not_end_a_wider_confirmed_range(cx: &mut TestAppContext) {
    let fixture = FixtureRuntime::new(Scene::Mixed);
    // Last is omitted, so page 2 alone bounds the range at four pages, and page 4 there is the
    // terminal page. Page 2 is active-only so revisiting it after the count changes rereads it.
    fixture.transport.omit_last_link();
    fixture.transport.set_total_count(120);
    fixture.transport.mark_page_no_store(2);
    let (view, window) = mount_search(cx, &fixture, WorkItemKind::Issue);
    wait_for_neighbors(&view, window, 1);
    view.update(window, |view, cx| view.go_to_page(2, cx));
    wait_for_neighbors(&view, window, 2);
    view.read_with(window, |view, _| {
        assert_eq!(view.controller.history.page_limit(), Some(4));
        assert!(view.prefetch.get(3).is_some());
    });

    // The count grows to five pages and a fresh read of page 2 confirms it.
    fixture.transport.set_total_count(123);
    view.update(window, |view, cx| view.go_to_page(1, cx));
    window.run_until_parked();
    view.update(window, |view, cx| view.go_to_page(2, cx));
    wait_for_work_list_page(&view, window, 2);
    view.read_with(window, |view, _| {
        assert_eq!(view.controller.history.page_limit(), Some(5));
        assert!(view.controller.history.allows(5));
    });

    // The page 4 reply warmed under the old count is stale and is treated as a cache miss, so it
    // is read again; the terminal claim must not end the confirmed five-page range.
    view.update(window, |view, cx| view.go_to_page(4, cx));
    wait_for_work_list_page(&view, window, 4);
    view.read_with(window, |view, _| {
        assert_eq!(view.controller.history.page_limit(), Some(5));
        assert!(view.controller.history.allows(5));
    });
    window.run_until_parked();
    assert!(window.debug_bounds("pager-page-5").is_some());
    view.update(window, |view, cx| view.go_to_page(5, cx));
    wait_for_work_list_page(&view, window, 5);
}

#[gpui::test]
fn a_reaffirmed_range_survives_opening_a_page_warmed_under_a_smaller_count(
    cx: &mut TestAppContext,
) {
    // Last is never sent, so only the fresh page count bounds the range, and page 4 is active-only
    // so the tail is confirmed by a real reply rather than a ready one.
    let fixture = FixtureRuntime::new(Scene::Mixed);
    fixture.transport.omit_last_link();
    fixture.transport.mark_page_no_store(4);
    fixture.transport.set_total_count(120);
    let (view, window) = mount_search(cx, &fixture, WorkItemKind::Issue);
    wait_for_neighbors(&view, window, 1);
    // Page 2 is warmed while GitHub reports only 120 results (four pages).
    view.read_with(window, |view, _| {
        assert!(view.controller.last.is_none());
        assert_eq!(view.controller.history.page_limit(), Some(4));
        assert!(view.prefetch.get(2).is_some());
    });

    // The count grows back to five pages and a real terminal-ish read confirms that range.
    fixture.transport.set_total_count(123);
    view.update(window, |view, cx| view.go_to_page(3, cx));
    wait_for_neighbors(&view, window, 3);
    view.update(window, |view, cx| view.go_to_page(4, cx));
    wait_for_neighbors(&view, window, 4);
    view.update(window, |view, cx| view.go_to_page(5, cx));
    wait_for_neighbors(&view, window, 5);
    view.read_with(window, |view, _| {
        assert_eq!(view.controller.history.page_limit(), Some(5));
        assert!(view.controller.history.allows(5));
    });

    // Opening the stale ready page 2 must not shrink the reaffirmed range and hide page 5.
    view.update(window, |view, cx| view.go_to_page(1, cx));
    window.run_until_parked();
    view.update(window, |view, cx| view.go_to_page(2, cx));
    wait_for_work_list_page(&view, window, 2);
    view.read_with(window, |view, _| {
        assert_eq!(view.controller.history.page_limit(), Some(5));
        assert!(view.controller.history.allows(5));
        assert!(!view.controller.history.is_expired(5));
    });

    // The visit that confirmed the wider range is still reachable, and the reopened page 2 did
    // not itself have to be reread.
    let page_two_reads = search_pages(&fixture)
        .into_iter()
        .filter(|page| *page == 2)
        .count();
    view.update(window, |view, cx| view.go_to_page(5, cx));
    window.run_until_parked();
    view.read_with(window, |view, _| {
        assert_eq!(view.controller.history.current(), 5);
        assert!(!view.is_refreshing());
    });
    assert_eq!(
        search_pages(&fixture)
            .into_iter()
            .filter(|page| *page == 2)
            .count(),
        page_two_reads
    );
}

#[gpui::test]
fn rereading_the_active_only_first_search_page_keeps_visited_rows_and_offsets(
    cx: &mut TestAppContext,
) {
    check_next_only_search_reread(cx, &[(123, Some(4))]);
}

#[gpui::test]
fn next_only_search_reuses_its_continuation_after_shrinking_and_regrowing(cx: &mut TestAppContext) {
    check_next_only_search_reread(
        cx,
        &[(90, None), (123, Some(4)), (90, None), (123, Some(4))],
    );
}

fn check_next_only_search_reread(cx: &mut TestAppContext, cases: &[(u32, Option<u32>)]) {
    let fixture = FixtureRuntime::new(Scene::Mixed);
    fixture.transport.mark_page_no_store(1);
    fixture.transport.omit_last_link();
    let (view, window) = mount_search(cx, &fixture, WorkItemKind::Issue);
    wait_for_neighbors(&view, window, 1);
    view.update(window, |view, cx| view.go_to_page(2, cx));
    wait_for_neighbors(&view, window, 2);
    let row_ids = |view: &WorkItemsView| {
        view.controller.rows[view.controller.history.range()]
            .iter()
            .map(|row| row.id)
            .collect::<Vec<_>>()
    };
    let second_page = view.read_with(window, |view, _| row_ids(view));
    view.update(window, |view, cx| {
        view.list.scroll_to(gpui::ListOffset {
            item_ix: 3,
            offset_in_item: px(2.0),
        });
        cx.notify();
    });
    window.run_until_parked();
    let saved = view.read_with(window, |view, _| view.list.logical_scroll_top());
    assert!(saved.item_ix > 0 || saved.offset_in_item > px(0.0));
    view.update(window, |view, cx| view.go_to_page(3, cx));
    wait_for_neighbors(&view, window, 3);
    let third_page = view.read_with(window, |view, _| row_ids(view));
    assert_eq!(view.read_with(window, |view, _| view.offsets[&2]), saved);
    for &(total, expected_next) in cases {
        fixture.transport.set_total_count(total);
        view.update(window, |view, cx| view.go_to_page(1, cx));
        wait_for_neighbors(&view, window, 1);
        view.read_with(window, |view, _| {
            assert_eq!(view.controller.total_count, Some(u64::from(total)));
            assert_eq!(view.controller.next.as_ref().unwrap().per_page, 30);
        });
        let before = search_pages(&fixture);
        view.update(window, |view, cx| view.go_to_page(2, cx));
        window.run_until_parked();
        view.read_with(window, |view, _| {
            assert_eq!(view.list.logical_scroll_top(), saved);
            assert_eq!(row_ids(view), second_page);
        });
        view.update(window, |view, cx| {
            view.go_to_page(3, cx);
            assert_eq!(view.controller.history.current(), 3);
            assert_eq!(row_ids(view), third_page);
            assert!(!view.is_refreshing());
        });
        let after = search_pages(&fixture);
        for number in [2, 3] {
            let count = |pages: &[usize]| pages.iter().filter(|&&page| page == number).count();
            assert_eq!(count(&before), count(&after));
        }
        view.read_with(window, |view, _| {
            assert!(view.controller.last.is_none());
            assert_eq!(
                view.controller.next.as_ref().map(WorkItemCursor::page),
                expected_next
            );
        });
        if expected_next.is_some() {
            view.update(window, |view, cx| view.go_to_page(4, cx));
            wait_for_work_list_page(&view, window, 4);
        } else {
            window.run_until_parked();
            assert!(window.debug_bounds("pager-page-4").is_none());
            view.update(window, |view, cx| {
                view.go_to_page(4, cx);
                assert_eq!(view.controller.history.current(), 3);
                assert!(!view.is_refreshing());
            });
            assert_eq!(search_pages(&fixture), after);
        }
    }
}

#[gpui::test]
fn accepted_search_last_controls_numbered_buttons_and_the_retained_picker(cx: &mut TestAppContext) {
    let fixture = FixtureRuntime::new(Scene::Mixed);
    fixture.transport.mark_page_no_store(1);
    let (view, window) = mount_search(cx, &fixture, WorkItemKind::Issue);
    window.update(|window, _| window.activate_window());
    window.simulate_resize(size(px(900.0), px(620.0)));
    let click = |window: &mut VisualTestContext, selector: &'static str| {
        let target = window.debug_bounds(selector).expect(selector);
        window.simulate_click(target.center(), Modifiers::none());
    };
    wait_for_neighbors(&view, window, 1);
    click(window, "pager-page-5");
    wait_for_neighbors(&view, window, 5);
    assert!(window.debug_bounds("work-item-10121").is_some());

    fixture.transport.set_total_count(90);
    fixture.transport.set_page_total(2, 120);
    click(window, "pager-page-1");
    wait_for_work_list_page(&view, window, 1);
    assert!(window.debug_bounds("pager-page-3").is_some());
    assert!(window.debug_bounds("pager-page-5").is_none());
    click(window, "pager-page-2");
    wait_for_neighbors(&view, window, 2);
    assert!(window.debug_bounds("pager-page-4").is_some());
    assert!(window.debug_bounds("pager-page-5").is_none());
    assert!(window.debug_bounds("pager-gap-after").is_none());
    view.read_with(window, |view, _| {
        assert!(view.controller.history.contains(5));
        assert!(!view.controller.history.allows(5));
    });
    fixture.transport.set_total_count(120);
    click(window, "pager-page-4");
    wait_for_work_list_page(&view, window, 4);
    assert!(window.debug_bounds("work-item-10091").is_some());

    fixture.transport.set_total_count(180);
    click(window, "pager-page-1");
    wait_for_neighbors(&view, window, 1);
    assert!(window.debug_bounds("pager-page-6").is_some());
    assert!(window.debug_bounds("pager-page-5").is_some());
    window.simulate_resize(size(px(360.0), px(620.0)));
    window.run_until_parked();
    assert!(window.debug_bounds("pager-page-5").is_none());
    let page_five_reads = || {
        search_pages(&fixture)
            .into_iter()
            .filter(|&page| page == 5)
            .count()
    };
    let before = page_five_reads();
    view.read_with(window, |view, _| assert!(view.controller.history.allows(5)));
    click(window, "pager-gap-after");
    window.run_until_parked();
    let menu = window.debug_bounds("pager-gap-menu").unwrap();
    let fifth = window.debug_bounds("pager-menu-page-5").unwrap();
    assert!(menu.contains(&fifth.center()));
    click(window, "pager-menu-page-5");
    wait_for_work_list_page(&view, window, 5);
    assert!(window.debug_bounds("pager-gap-menu").is_none());
    assert!(window.debug_bounds("work-item-10121").is_some());
    assert_eq!(page_five_reads(), before);
}

#[gpui::test]
fn search_reloads_active_only_rows_after_page_and_tab_navigation(cx: &mut TestAppContext) {
    let fixture = FixtureRuntime::new(Scene::Mixed);
    fixture.transport.mark_page_no_store(2);
    let (view, window) = mount_search(cx, &fixture, WorkItemKind::Issue);
    wait_for_neighbors(&view, window, 1);
    assert_eq!(search_pages(&fixture), [1, 2]);
    view.update(window, |view, cx| {
        assert!(view.prefetch.get(2).is_none());
        view.go_to_page(2, cx);
        assert!(view.is_refreshing());
    });
    wait_for_neighbors(&view, window, 2);
    view.update(window, |view, cx| {
        assert!(!view.controller.history.range().is_empty());
        view.set_active(false, cx);
        assert!(view.controller.history.range().is_empty());
        view.set_active(true, cx);
        assert!(view.is_refreshing());
    });
    wait_for_neighbors(&view, window, 2);
    view.update(window, |view, cx| view.go_to_page(1, cx));
    wait_for_neighbors(&view, window, 1);
    let requests = search_pages(&fixture)
        .into_iter()
        .filter(|page| *page == 2)
        .count();
    view.update(window, |view, cx| {
        assert!(view.controller.history.is_expired(2));
        view.go_to_page(2, cx);
        assert!(view.is_refreshing());
    });
    wait_for_work_list_page(&view, window, 2);
    assert_eq!(
        search_pages(&fixture)
            .into_iter()
            .filter(|page| *page == 2)
            .count(),
        requests + 1
    );
}

#[gpui::test]
fn a_current_sso_observation_discards_unseen_warmed_search_pages(cx: &mut TestAppContext) {
    for promoted in [false, true] {
        let fixture = FixtureRuntime::new(Scene::Mixed);
        let (view, window) = mount_search(cx, &fixture, WorkItemKind::Issue);
        wait_for_neighbors(&view, window, 1);
        let release = fixture.transport.hold_next_page(5);
        fixture.transport.set_scene(Scene::Partial);
        view.update(window, |view, cx| {
            assert!(view.prefetch.get(4).is_some());
            view.go_to_page(3, cx);
            assert_eq!(view.warming.as_ref().unwrap().page(), 5);
            if promoted {
                view.go_to_page(5, cx);
            }
        });
        release.send(()).unwrap();
        let current = if promoted { 5 } else { 3 };
        wait_for_neighbors(&view, window, current);
        assert!(view.read_with(window, |view, _| view.prefetch.get(4).is_none()));
        assert_eq!(search_pages(&fixture), [1, 2, 3, 4, 5]);
    }
}

#[gpui::test]
fn a_confirmed_search_401_withdraws_rows_and_warmed_pages_from_every_global_list(
    cx: &mut TestAppContext,
) {
    cx.executor().allow_parking();
    cx.update(ely_core::init_for_tests);
    let fixture = FixtureRuntime::new(Scene::Mixed);
    let (issues, window) = cx.add_window_view(|window, cx| {
        WorkItemsView::new(
            fixture.accounts.repo_service(),
            fixture.executor.clone(),
            WorkItemKind::Issue,
            window,
            cx,
        )
        .unwrap()
    });
    wait_for_neighbors(&issues, window, 1);
    assert!(window.debug_bounds("work-item-10000").is_some());
    let pulls = window.update(|window, cx| {
        cx.new(|cx| {
            WorkItemsView::new(
                fixture.accounts.repo_service(),
                fixture.executor.clone(),
                WorkItemKind::PullRequest,
                window,
                cx,
            )
            .unwrap()
        })
    });
    wait_for_neighbors(&pulls, window, 1);

    // A background page request in one list is rejected by the credential.
    fixture.transport.fail_page(5, 401);
    pulls.update(window, |view, cx| view.go_to_page(3, cx));
    wait_for_quiet(&pulls, window);
    pulls.read_with(window, |view, _| {
        assert!(!view.controller.can_publish());
        assert!(view.controller.rows.is_empty());
        assert!(matches!(
            view.controller.error,
            Some(WorkItemError::GitHub(
                crate::domain::error::GitHubError::Unauthorized
            ))
        ));
        assert!(view.prefetch.get(4).is_none());
    });
    // The rejection is recorded in the data layer, so the other list stops publishing rows
    // before any reply of its own arrives.
    issues.read_with(window, |view, _| assert!(!view.controller.can_publish()));

    // Only the list's own in-memory tick may retire the rows: no resize, click or key event is
    // sent before this assertion, so it cannot be satisfied by an incidental repaint.
    for _ in 0..20 {
        if issues.read_with(window, |view, _| view.controller.rows.is_empty()) {
            break;
        }
        window.executor().advance_clock(Duration::from_millis(250));
        window.run_until_parked();
    }
    issues.read_with(window, |view, _| {
        assert!(view.controller.rows.is_empty());
        assert!(view.controller.history.range().is_empty());
        assert!(view.controller.error.is_some());
    });
    assert!(window.debug_bounds("work-item-10000").is_none());
    assert!(window.debug_bounds("work-list-pager").is_none());

    // Reentry withdraws the retained rows instead of displaying or opening them again.
    let before = search_pages(&fixture);
    issues.update(window, |view, cx| {
        view.set_active(true, cx);
        assert!(view.controller.rows.is_empty());
        assert!(view.controller.history.range().is_empty());
        view.go_to_page(1, cx);
        assert_eq!(view.controller.history.current(), 0);
        assert!(!view.is_refreshing());
    });
    assert_eq!(search_pages(&fixture), before);
    window.simulate_resize(size(px(900.0), px(720.0)));
    window.run_until_parked();
    assert!(window.debug_bounds("work-item-10000").is_none());
}

#[gpui::test]
fn a_resumed_global_list_restarts_its_credential_watcher(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(ely_core::init_for_tests);
    let fixture = FixtureRuntime::new(Scene::Mixed);
    let (issues, window) = cx.add_window_view(|window, cx| {
        WorkItemsView::new(
            fixture.accounts.repo_service(),
            fixture.executor.clone(),
            WorkItemKind::Issue,
            window,
            cx,
        )
        .unwrap()
    });
    wait_for_neighbors(&issues, window, 1);
    // Leave the foreground long enough for the watcher to observe the inactive state and exit.
    issues.update(window, |view, cx| view.set_active(false, cx));
    window.executor().advance_clock(Duration::from_millis(500));
    window.run_until_parked();

    // Returning must leave a live watcher, not the finished task stored before the switch.
    issues.update(window, |view, cx| view.set_active(true, cx));
    window.run_until_parked();
    assert!(issues.read_with(window, |view, _| view.access_watching));

    // Another reader records the rejection while this list stays idle in the foreground. Only the
    // Pull requests window warms page 5, so this list never observes the 401 itself.
    fixture.transport.fail_page(5, 401);
    let pulls = window.update(|window, cx| {
        cx.new(|cx| {
            WorkItemsView::new(
                fixture.accounts.repo_service(),
                fixture.executor.clone(),
                WorkItemKind::PullRequest,
                window,
                cx,
            )
            .unwrap()
        })
    });
    wait_for_work_list_page(&pulls, window, 1);
    pulls.update(window, |view, cx| view.go_to_page(3, cx));
    wait_for_quiet(&pulls, window);
    assert!(pulls.read_with(window, |view, _| !view.controller.can_publish()));

    for _ in 0..20 {
        if issues.read_with(window, |view, _| view.controller.rows.is_empty()) {
            break;
        }
        window.executor().advance_clock(Duration::from_millis(250));
        window.run_until_parked();
    }
    issues.read_with(window, |view, _| {
        assert!(view.controller.rows.is_empty());
        assert!(view.controller.history.range().is_empty());
        assert!(view.controller.error.is_some());
    });
    assert!(window.debug_bounds("work-item-10000").is_none());
    assert!(window.debug_bounds("work-list-pager").is_none());
}

#[gpui::test]
fn a_partial_search_reply_keeps_the_confirmed_range_and_its_excluded_pages(
    cx: &mut TestAppContext,
) {
    let fixture = FixtureRuntime::new(Scene::Mixed);
    fixture.transport.mark_page_no_store(1);
    let (view, window) = mount_search(cx, &fixture, WorkItemKind::Issue);
    wait_for_neighbors(&view, window, 1);
    view.update(window, |view, cx| view.go_to_page(5, cx));
    wait_for_neighbors(&view, window, 5);
    assert!(window.debug_bounds("work-item-10121").is_some());

    // The expired first page is reread and now confirms a smaller range.
    fixture.transport.set_total_count(90);
    view.update(window, |view, cx| view.go_to_page(1, cx));
    wait_for_neighbors(&view, window, 1);
    view.read_with(window, |view, _| {
        assert_eq!(
            view.controller.last.as_ref().map(WorkItemCursor::page),
            Some(3)
        );
        assert!(!view.controller.history.allows(5));
    });
    window.run_until_parked();
    assert!(window.debug_bounds("pager-page-5").is_none());

    // A later page read returns no rows, so the adapter reports invalid pagination without a
    // definitive range. The confirmed exclusion must survive that partial reply.
    fixture.transport.set_total_count(60);
    view.update(window, |view, cx| {
        // Drop the page warmed under the previous count so this read reaches the adapter.
        view.cancel_prefetch();
        view.prefetch = PagePrefetch::default();
        view.go_to_page(3, cx);
        assert!(view.is_refreshing());
    });
    wait_for_work_list_page(&view, window, 3);
    view.read_with(window, |view, _| {
        assert!(
            view.controller
                .partial
                .contains(&PartialReason::InvalidPagination)
        );
    });
    view.update(window, |view, cx| {
        // The incomplete reply carries no usable end evidence, so the Last confirmed earlier is
        // kept while the confirmed exclusion still hides the retained page.
        assert_eq!(
            view.controller.last.as_ref().map(WorkItemCursor::page),
            Some(3)
        );
        assert!(!view.controller.history.allows(5));
        assert!(view.controller.history.contains(5));
        view.go_to_page(5, cx);
        assert_eq!(view.controller.history.current(), 3);
        assert!(!view.is_refreshing());
    });
    window.run_until_parked();
    assert!(window.debug_bounds("pager-page-5").is_none());

    // When a complete reread confirms the larger range again, the retained rows reopen without
    // another request.
    fixture.transport.set_total_count(150);
    view.update(window, |view, cx| view.go_to_page(1, cx));
    wait_for_neighbors(&view, window, 1);
    view.read_with(window, |view, _| {
        assert_eq!(
            view.controller.last.as_ref().map(WorkItemCursor::page),
            Some(5)
        );
        assert!(view.controller.history.allows(5));
    });
    let page_five_reads = search_pages(&fixture)
        .into_iter()
        .filter(|page| *page == 5)
        .count();
    view.update(window, |view, cx| {
        view.go_to_page(5, cx);
        assert_eq!(view.controller.history.current(), 5);
        assert!(!view.is_refreshing());
    });
    window.run_until_parked();
    assert!(window.debug_bounds("work-item-10121").is_some());
    assert_eq!(
        search_pages(&fixture)
            .into_iter()
            .filter(|page| *page == 5)
            .count(),
        page_five_reads
    );
}

#[gpui::test]
fn an_sso_observation_stays_inside_the_list_that_observed_it(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(ely_core::init_for_tests);
    let fixture = FixtureRuntime::new(Scene::Mixed);
    let (issues, window) = cx.add_window_view(|window, cx| {
        WorkItemsView::new(
            fixture.accounts.repo_service(),
            fixture.executor.clone(),
            WorkItemKind::Issue,
            window,
            cx,
        )
        .unwrap()
    });
    wait_for_neighbors(&issues, window, 1);
    issues.update(window, |view, cx| {
        assert!(view.prefetch.get(2).is_some());
        view.set_active(false, cx);
    });
    fixture.transport.set_scene(Scene::Partial);
    let pulls = window.update(|window, cx| {
        cx.new(|cx| {
            WorkItemsView::new(
                fixture.accounts.repo_service(),
                fixture.executor.clone(),
                WorkItemKind::PullRequest,
                window,
                cx,
            )
            .unwrap()
        })
    });
    wait_for_work_list_page(&pulls, window, 1);
    pulls.update(window, |view, _| {
        // The partial SSO reply stops this list's own speculative work only.
        assert!(
            view.controller
                .partial
                .iter()
                .any(|reason| matches!(reason, PartialReason::SsoPartial { .. }))
        );
        assert!(view.warming.is_none());
    });
    pulls.update(window, |view, cx| view.set_active(false, cx));
    fixture.transport.set_scene(Scene::Mixed);
    issues.update(window, |view, cx| {
        view.set_active(true, cx);
        assert!(view.controller.can_publish());
        view.go_to_page(2, cx);
        assert_eq!(view.controller.history.current(), 2);
        assert!(!view.is_refreshing());
    });
    window.run_until_parked();
    assert_eq!(
        search_pages(&fixture)
            .into_iter()
            .filter(|page| *page == 2)
            .count(),
        1
    );
}

#[gpui::test]
fn an_sso_change_in_another_list_cannot_cancel_a_promoted_search(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(ely_core::init_for_tests);
    for filter in [false, true] {
        let fixture = FixtureRuntime::new(Scene::Mixed);
        let release = fixture.transport.hold_next_page(2);
        let (issues, window) = cx.add_window_view(|window, cx| {
            WorkItemsView::new(
                fixture.accounts.repo_service(),
                fixture.executor.clone(),
                WorkItemKind::Issue,
                window,
                cx,
            )
            .unwrap()
        });
        wait_for_work_list_page(&issues, window, 1);
        issues.update(window, |view, cx| {
            assert_eq!(view.warming.as_ref().unwrap().page(), 2);
            view.go_to_page(2, cx);
            assert!(view.promoted.is_some());
        });
        fixture.transport.set_scene(Scene::Partial);
        let pulls = window.update(|window, cx| {
            cx.new(|cx| {
                WorkItemsView::new(
                    fixture.accounts.repo_service(),
                    fixture.executor.clone(),
                    WorkItemKind::PullRequest,
                    window,
                    cx,
                )
                .unwrap()
            })
        });
        wait_for_work_list_page(&pulls, window, 1);
        fixture.transport.set_scene(Scene::Mixed);
        issues.update(window, |view, cx| {
            // A repository-scoped SSO partial is not a credential rejection: the promoted
            // replacement must keep running.
            assert!(view.controller.can_publish());
            assert!(view.promoted.is_some());
            if filter {
                view.filter(
                    WorkItemKind::Issue,
                    Relation::Created,
                    StateFilter::Open,
                    cx,
                );
            } else {
                view.request(RequestMode::Replace, cx);
            }
            assert!(view.is_refreshing());
            assert!(view.promoted.is_none());
        });
        let _ = release.send(());
        wait_for_work_list_page(&issues, window, 1);
        assert!(
            issues.read_with(window, |view, _| !view.controller.rows.is_empty()
                && view.controller.query.relation
                    == if filter {
                        Relation::Created
                    } else {
                        Relation::Assigned
                    })
        );
    }
}

#[gpui::test]
fn empty_assigned_pull_requests_offer_an_explicit_created_choice(cx: &mut TestAppContext) {
    // Exercise the production worker and wait for the UI to apply its reply.
    cx.executor().allow_parking();
    let (fixture, view, cx) = open_kind(cx, Scene::Empty, WorkItemKind::PullRequest);
    cx.run_until_parked();
    let button = cx.debug_bounds("work-show-created").unwrap();
    assert_eq!(
        view.read_with(cx, |view, _| view.controller.query.relation),
        Relation::Assigned
    );
    assert!(
        !fixture
            .transport
            .requests()
            .iter()
            .any(|url| url.contains("author%3A"))
    );
    cx.simulate_click(button.center(), Modifiers::none());
    wait_for_neighbors(&view, cx, 1);
    assert_eq!(
        view.read_with(cx, |view, _| (
            view.controller.query.relation,
            view.controller.query.state
        )),
        (Relation::Created, StateFilter::Open)
    );
    let queries: Vec<_> = fixture
        .transport
        .requests()
        .iter()
        .filter_map(|request| {
            reqwest::Url::parse(request)
                .ok()?
                .query_pairs()
                .find(|(key, _)| key == "q")
                .map(|(_, query)| query.into_owned())
        })
        .collect();
    assert_eq!(
        queries,
        [
            "is:pr assignee:test-user is:open",
            "is:pr author:test-user is:open",
            "is:pr author:test-user is:open",
            "is:pr author:test-user is:open",
            "is:pr author:test-user is:open",
        ]
    );
    assert_eq!(search_pages(&fixture), [1, 1, 2, 3, 4]);
    assert!(cx.debug_bounds("work-item-25000").is_some());
}

struct ConstrainedPane {
    page: Entity<WorkItemsView>,
}
impl gpui::Render for ConstrainedPane {
    fn render(
        &mut self,
        _: &mut gpui::Window,
        _: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        div().size_full().flex().flex_col().child(
            div()
                .debug_selector(|| "work-constrained-pane".into())
                .w(px(460.0))
                .h_full()
                .flex_none()
                .overflow_hidden()
                .child(self.page.clone()),
        )
    }
}

/// Global Issues/PR rows consume the same shared presentation as Home: the selected fill is
/// balanced around the two-line block, and the mono #number shares one line box with the
/// UI-font repository link instead of sitting on its own font-metric line height.
#[gpui::test]
fn work_item_rows_balance_their_fill_and_share_one_metadata_line(cx: &mut TestAppContext) {
    let fixture = FixtureRuntime::new(Scene::Mixed);
    cx.update(ely_core::init_for_tests);
    let repos = fixture.accounts.repo_service();
    let executor = fixture.executor.clone();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut controller = Controller::new(repos.work_item_session().unwrap(), WorkItemKind::Issue);
    let request = controller.begin(RequestMode::Replace).unwrap();
    let result = runtime.block_on(request.execute(&WorkItemLimits::default()));
    assert!(controller.finish(&request, result));
    let id = controller.rows[0].id;
    let accounts = fixture.accounts.clone();
    let (page, cx) = cx.add_window_view(|window, cx| {
        WorkItemsView::with_controller(controller, accounts.repo_service(), executor, window, cx)
    });
    for dimensions in [size(px(1200.0), px(700.0)), size(px(640.0), px(620.0))] {
        cx.simulate_resize(dimensions);
        cx.run_until_parked();
        let row = cx
            .debug_bounds(Box::leak(format!("work-item-{id}").into_boxed_str()))
            .unwrap();
        let metadata = cx
            .debug_bounds(Box::leak(format!("work-metadata-{id}").into_boxed_str()))
            .unwrap();
        let title = cx
            .debug_bounds(Box::leak(format!("work-title-{id}").into_boxed_str()))
            .unwrap();
        let number = cx
            .debug_bounds(Box::leak(format!("work-number-{id}").into_boxed_str()))
            .unwrap();
        let repository = cx
            .debug_bounds(Box::leak(format!("work-repo-{id}").into_boxed_str()))
            .unwrap();
        assert_eq!(
            row.size.height,
            px(crate::ui::work_item_row::WORK_ITEM_ROW_HEIGHT),
            "ListState's reserved height must match the painted row"
        );
        let above = title.top() - row.top();
        let below = row.bottom() - metadata.bottom();
        assert!(
            (above - below).abs() <= px(2.0),
            "selected fill must be balanced around the two lines (above={above:?}, below={below:?})"
        );
        assert!(
            (number.center().y - repository.center().y).abs() <= px(1.0),
            "the mono #number and the UI-font repository must share one painted line"
        );
        assert!(
            number.right() <= repository.left(),
            "#number stays before repository"
        );
        let _ = &page;
    }
}

#[gpui::test]
fn long_text_stays_inside_a_constrained_pane_and_after_resize_and_append(cx: &mut TestAppContext) {
    let fixture = FixtureRuntime::new(Scene::Mixed);
    cx.update(ely_core::init_for_tests);
    let repos = fixture.accounts.repo_service();
    let executor = fixture.executor.clone();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut controller = Controller::new(repos.work_item_session().unwrap(), WorkItemKind::Issue);
    let request = controller.begin(RequestMode::Replace).unwrap();
    let result = runtime.block_on(request.execute(&WorkItemLimits::default()));
    assert!(controller.finish(&request, result));
    let accounts = fixture.accounts.clone();
    let (_pane, cx) = cx.add_window_view(|window, cx| {
        let page = cx.new(|cx| {
            WorkItemsView::with_controller(
                controller,
                accounts.repo_service(),
                executor,
                window,
                cx,
            )
        });
        ConstrainedPane { page }
    });
    cx.simulate_resize(size(px(1200.0), px(700.0)));
    cx.run_until_parked();
    let assert_inside = |cx: &mut VisualTestContext, id: &str| {
        let pane = cx.debug_bounds("work-constrained-pane").unwrap();
        let list = cx.debug_bounds("work-rows").unwrap();
        let row = cx
            .debug_bounds(Box::leak(format!("work-item-{id}").into_boxed_str()))
            .unwrap();
        let title = cx
            .debug_bounds(Box::leak(format!("work-title-{id}").into_boxed_str()))
            .unwrap();
        let repository = cx
            .debug_bounds(Box::leak(format!("work-repo-{id}").into_boxed_str()))
            .unwrap();
        let updated = cx
            .debug_bounds(Box::leak(format!("work-updated-{id}").into_boxed_str()))
            .unwrap();
        let number = cx
            .debug_bounds(Box::leak(format!("work-number-{id}").into_boxed_str()))
            .unwrap();
        assert!(
            number.left() < repository.left(),
            "number {number:?} must precede repository {repository:?}"
        );
        assert!(
            list.size.width <= px(460.0),
            "list {list:?} exceeds pane {pane:?}"
        );
        assert!(
            row.right() <= list.right(),
            "row {row:?} exceeds list {list:?}"
        );
        assert!(
            title.right() <= row.right(),
            "title {title:?} exceeds row {row:?}"
        );
        assert!(
            repository.right() <= row.right(),
            "repo {repository:?} exceeds row {row:?}"
        );
        assert!(
            updated.right() <= row.right(),
            "updated {updated:?} exceeds row {row:?}"
        );
        assert!(pane.size.width <= px(460.0), "pane {pane:?}");
    };
    assert_inside(cx, "10000");
    cx.simulate_resize(size(px(1300.0), px(700.0)));
    cx.run_until_parked();
    assert_inside(cx, "10000");
}

fn fixed_clock() -> std::time::SystemTime {
    std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_793_620_800)
}

#[gpui::test]
fn rows_render_relative_time_and_keep_the_exact_value_for_the_tooltip(cx: &mut TestAppContext) {
    let (_fixture, view, cx) = open(cx, Scene::Mixed);
    view.update(cx, |view, cx| view.set_now(Some(fixed_clock()), cx));
    cx.simulate_resize(size(px(900.0), px(650.0)));
    cx.run_until_parked();

    let rows = view.read_with(cx, |view, _| view.controller.rows.clone());
    let labels = rows
        .iter()
        .map(|item| {
            (
                item.updated_at.as_str(),
                rows::time_label(&item.updated_at, fixed_clock()),
            )
        })
        .collect::<Vec<_>>();
    // Varied fixture stamps exercise minutes, hours, Yesterday and days; the
    // offset spelling is normalised by the shared formatter, not string-sliced.
    assert!(
        labels
            .iter()
            .any(|(_, label)| label.ends_with("minutes ago")),
        "{labels:?}"
    );
    assert!(
        labels.iter().any(|(_, label)| label.ends_with("hours ago")),
        "{labels:?}"
    );
    assert!(
        labels.iter().any(|(_, label)| label == "Yesterday"),
        "{labels:?}"
    );
    assert!(
        labels.iter().any(|(_, label)| label.ends_with("days ago")),
        "{labels:?}"
    );
    assert!(
        labels.iter().any(|(stamp, _)| stamp.ends_with("+09:00")),
        "{labels:?}"
    );
    // The visible main text is never an ISO date and never keeps "Updated".
    assert!(
        labels.iter().all(|(_, label)| !label.contains("2026-")
            && !label.contains('T')
            && !label.starts_with("Updated")),
        "{labels:?}"
    );
    // Exact time is preserved only for tooltip/accessibility.
    for (stamp, _) in &labels {
        assert_eq!(rows::exact_time(stamp), *stamp);
    }
    // Invalid and future values never masquerade as a successful age.
    assert_eq!(
        rows::time_label("not-a-time", fixed_clock()),
        "Time unavailable"
    );
    assert_eq!(
        rows::time_label("2026-11-03T00:00:00Z", fixed_clock()),
        "In the future"
    );
    assert_eq!(
        rows::time_label("2026-11-02T20:50:00+09:00", fixed_clock()),
        "10 minutes ago"
    );
    assert!(cx.debug_bounds("work-updated-10000").is_some());
}

#[gpui::test]
fn elapsed_clock_stops_for_inactive_hidden_and_released_views(cx: &mut TestAppContext) {
    let (_fixture, view, cx) = open(cx, Scene::Mixed);
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.controller.next = None;
            view.controller.last = None;
            view.set_now(None, cx);
            view.sync_time_task(window, cx);
            assert!(view.time_task.is_some());
            view.set_active(false, cx);
            assert!(view.time_task.is_none());
            view.set_active(true, cx);
            view.sync_time_task(window, cx);
            assert!(view.time_task.is_some());
        })
    });
    cx.deactivate_window();
    assert!(view.read_with(cx, |view, _| view.time_task.is_none()));
    cx.update(|window, _| window.activate_window());
    cx.simulate_visibility_change(gpui::WindowVisibility::Hidden);
    assert!(view.read_with(cx, |view, _| view.time_task.is_none()));
    // A fixed clock never starts a background timer.
    view.update(cx, |view, cx| view.set_now(Some(fixed_clock()), cx));
    cx.simulate_visibility_change(gpui::WindowVisibility::Visible);
    cx.run_until_parked();
    assert!(view.read_with(cx, |view, _| view.time_task.is_none()));
    let weak = view.downgrade();
    cx.replace_root_view(|_, _| gpui::EmptyView);
    drop(view);
    cx.run_until_parked();
    assert!(weak.upgrade().is_none(), "the timer holds only a weak view");
}

#[gpui::test]
fn pull_request_rows_also_render_relative_time_from_the_same_row(cx: &mut TestAppContext) {
    let fixture = FixtureRuntime::new(Scene::Mixed);
    cx.update(ely_core::init_for_tests);
    let repos = fixture.accounts.repo_service();
    let executor = fixture.executor.clone();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut controller = Controller::new(
        repos.work_item_session().unwrap(),
        WorkItemKind::PullRequest,
    );
    let request = controller.begin(RequestMode::Replace).unwrap();
    let result = runtime.block_on(request.execute(&WorkItemLimits::default()));
    assert!(controller.finish(&request, result));
    assert!(
        controller
            .rows
            .iter()
            .all(|item| item.kind == WorkItemKind::PullRequest)
    );
    let accounts = fixture.accounts.clone();
    let (view, cx) = cx.add_window_view(move |window, cx| {
        WorkItemsView::with_controller(controller, accounts.repo_service(), executor, window, cx)
    });
    view.update(cx, |view, cx| view.set_now(Some(fixed_clock()), cx));
    cx.update(|window, _| window.activate_window());
    cx.simulate_resize(size(px(1000.0), px(700.0)));
    cx.run_until_parked();
    let rows = view.read_with(cx, |view, _| view.controller.rows.clone());
    assert_eq!(rows[0].kind, WorkItemKind::PullRequest);
    let labels = rows
        .iter()
        .map(|item| rows::time_label(&item.updated_at, fixed_clock()))
        .collect::<Vec<_>>();
    assert!(
        labels.iter().any(|label| label.ends_with("minutes ago")),
        "{labels:?}"
    );
    assert!(
        labels.iter().any(|label| label.ends_with("hours ago")),
        "{labels:?}"
    );
    assert!(
        labels
            .iter()
            .all(|label| !label.contains("2026-") && !label.starts_with("Updated"))
    );
    let id = rows[0].id;
    assert!(
        cx.debug_bounds(Box::leak(format!("work-item-{id}").into_boxed_str()))
            .is_some()
    );
    assert!(
        cx.debug_bounds(Box::leak(format!("work-updated-{id}").into_boxed_str()))
            .is_some()
    );
}

/// Exercise the list's real pointer and keyboard paths with a connected detail host.
#[gpui::test]
fn global_issue_rows_report_their_own_identity(cx: &mut TestAppContext) {
    check_work_item_row(WorkItemKind::Issue, 640.0, cx);
}

#[gpui::test]
fn global_pull_request_rows_report_their_own_identity(cx: &mut TestAppContext) {
    check_work_item_row(WorkItemKind::PullRequest, 1000.0, cx);
}

fn check_work_item_row(kind: WorkItemKind, width: f32, cx: &mut TestAppContext) {
    let (fixture, view, cx) = open_kind(cx, Scene::Mixed, kind);
    cx.simulate_resize(size(px(width), px(700.0)));
    cx.run_until_parked();
    let first = view.read_with(cx, |view, _| view.controller.rows[0].clone());
    assert_eq!(first.kind, kind);

    let opened = Rc::new(RefCell::new(Vec::new()));
    let authors = Rc::new(RefCell::new(Vec::new()));
    let repositories = Rc::new(RefCell::new(Vec::new()));
    let sink = opened.clone();
    view.update(cx, |view, cx| {
        let repositories = repositories.clone();
        view.on_repository(Rc::new(move |navigation, _, _| {
            repositories.borrow_mut().push(navigation.repository)
        }));
        let authors = authors.clone();
        view.on_author(Rc::new(move |_, login, _, _| {
            authors.borrow_mut().push(login)
        }));
        view.on_open(Rc::new(move |navigation, _, _| {
            sink.borrow_mut()
                .push((navigation.repository.clone(), navigation.number));
        }));
        cx.notify();
    });
    cx.run_until_parked();

    let selector =
        |name| Box::leak(format!("{name}-{}", first.id).into_boxed_str()) as &'static str;
    for name in ["work-title", "work-icon", "work-number"] {
        let target = cx.debug_bounds(selector(name)).expect(name);
        cx.simulate_click(target.center(), Modifiers::none());
        cx.run_until_parked();
    }
    let row = cx.debug_bounds(selector("work-item")).unwrap();
    cx.simulate_click(
        gpui::point(row.right() - px(16.0), row.bottom() - px(3.0)),
        Modifiers::none(),
    );
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(
        *opened.borrow(),
        vec![(first.repository.clone(), first.number); 5]
    );
    let author_selector = Box::leak(format!("work-item-{}-author", first.id).into_boxed_str());
    let author = cx.debug_bounds(author_selector).expect("author link");
    cx.simulate_click(author.center(), Modifiers::none());
    cx.run_until_parked();
    assert_eq!(authors.borrow().as_slice(), ["synthetic-author"]);
    assert_eq!(opened.borrow().len(), 5);
    cx.update(|window, cx| view.update(cx, |view, cx| view.focus.focus(window, cx)));
    for (expected_details, expected_repos, expected_authors) in [(6, 0, 1), (6, 1, 1), (6, 1, 2)] {
        cx.update(|window, cx| window.focus_next(cx));
        cx.run_until_parked();
        cx.simulate_keystrokes("enter");
        cx.simulate_event(gpui::KeyUpEvent {
            keystroke: gpui::Keystroke::parse("enter").unwrap(),
        });
        cx.run_until_parked();
        assert_eq!(opened.borrow().len(), expected_details);
        assert_eq!(repositories.borrow().len(), expected_repos);
        assert_eq!(authors.borrow().len(), expected_authors);
    }
    assert_eq!(
        repositories.borrow().as_slice(),
        std::slice::from_ref(&first.repository)
    );
    opened.borrow_mut().clear();

    // Selection alone is not navigation, and the repository link keeps its own destination.
    view.update(cx, |view, cx| {
        view.selected = Some(first.id);
        cx.notify();
    });
    cx.run_until_parked();
    assert!(opened.borrow().is_empty());
    let repo = cx
        .debug_bounds(Box::leak(
            format!("work-repo-{}", first.id).into_boxed_str(),
        ))
        .expect("repository link");
    cx.simulate_click(repo.center(), Modifiers::none());
    cx.run_until_parked();
    assert!(
        opened.borrow().is_empty(),
        "the repository link must not also open the detail route"
    );
    assert!(!fixture.transport.requests().is_empty());

    // An unconnected preview keeps the title as plain text: no activation, so no detail route.
    view.update(cx, |view, cx| {
        view.on_open = None;
        cx.notify();
    });
    cx.run_until_parked();
    let plain = cx
        .debug_bounds(Box::leak(
            format!("work-title-{}", first.id).into_boxed_str(),
        ))
        .expect("title bounds");
    cx.simulate_click(plain.center(), Modifiers::none());
    cx.run_until_parked();
    assert!(opened.borrow().is_empty());
}

/// A stale title activation must be inert. Both the component and the Shell host re-check the
/// captured account context, so a row rendered for account A can never open a detail tab while B
/// is active — and an inactive (background) list does not navigate either.
#[gpui::test]
fn title_navigation_requires_the_captured_account_and_an_active_list(cx: &mut TestAppContext) {
    let (fixture, view, cx) = open_kind(cx, Scene::Mixed, WorkItemKind::PullRequest);
    cx.simulate_resize(size(px(1000.0), px(700.0)));
    cx.run_until_parked();
    let first = view.read_with(cx, |view, _| view.controller.rows[0].clone());
    let context = view.read_with(cx, |view, _| view.controller.context().clone());
    let opened = Rc::new(RefCell::new(0usize));
    let sink = opened.clone();
    view.update(cx, |view, cx| {
        view.on_open(Rc::new(move |_, _, _| *sink.borrow_mut() += 1));
        cx.notify();
    });
    cx.run_until_parked();

    let navigation = WorkItemNavigation {
        context: context.clone(),
        repository: first.repository.clone(),
        number: first.number,
    };
    let activate = |cx: &mut VisualTestContext, navigation: WorkItemNavigation| {
        let navigation = navigation.clone();
        cx.update_window_entity(&view, |view, window, cx| {
            view.navigate_open(navigation, window, cx)
        });
        cx.run_until_parked();
    };

    // A captured account that is still current navigates.
    activate(cx, navigation.clone());
    assert_eq!(*opened.borrow(), 1);

    // The same list while it is not the displayed tab stays inert.
    view.update(cx, |view, cx| view.set_active(false, cx));
    activate(cx, navigation.clone());
    assert_eq!(*opened.borrow(), 1, "an inactive list does not navigate");
    view.update(cx, |view, cx| view.set_active(true, cx));

    // After the account changes, the previously captured context is stale.
    fixture
        .accounts
        .repo_service()
        .session()
        .expect("repository service");
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime
        .block_on(
            fixture
                .accounts
                .login(crate::auth::token::Pat::from_str("synthetic-next-account")),
        )
        .unwrap();
    assert!(
        !view.read_with(cx, |view, _| view.repos.is_current(&context)),
        "the captured context must be stale after an account change"
    );
    activate(cx, navigation);
    assert_eq!(
        *opened.borrow(),
        1,
        "a stale-account title must not navigate"
    );
}
