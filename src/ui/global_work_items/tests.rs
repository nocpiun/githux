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
        assert!(footer.size.height < px(40.0));
        assert!(first.top() >= viewport.top());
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
        cx.run_until_parked();
        let last = cx.debug_bounds("work-item-10029").unwrap();
        assert!((footer.top() - last.bottom() - px(8.0)).abs() < px(0.02));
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
    assert!(window.debug_bounds("pager-known").is_none());
    fixture.transport.set_total_count(120);
    click(window, "pager-page-4");
    wait_for_work_list_page(&view, window, 4);
    assert!(window.debug_bounds("work-item-10091").is_some());

    fixture.transport.set_total_count(180);
    click(window, "pager-page-1");
    wait_for_neighbors(&view, window, 1);
    assert!(window.debug_bounds("pager-page-6").is_some());
    assert!(window.debug_bounds("pager-page-5").is_none());
    let page_five_reads = || {
        search_pages(&fixture)
            .into_iter()
            .filter(|&page| page == 5)
            .count()
    };
    let before = page_five_reads();
    click(window, "pager-known");
    window.run_until_parked();
    assert!(window.debug_bounds("option-list").is_some());
    window.simulate_keystrokes("end enter");
    wait_for_work_list_page(&view, window, 5);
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
fn an_sso_observation_in_pull_requests_invalidates_the_retained_issues_prefetch(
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
    pulls.update(window, |view, cx| view.set_active(false, cx));
    fixture.transport.set_scene(Scene::Mixed);
    issues.update(window, |view, cx| {
        view.set_active(true, cx);
        view.go_to_page(2, cx);
        assert_eq!(view.controller.history.current(), 1);
        assert!(view.is_refreshing());
    });
    wait_for_work_list_page(&issues, window, 2);
    assert_eq!(
        search_pages(&fixture)
            .into_iter()
            .filter(|page| *page == 2)
            .count(),
        2
    );
}

#[gpui::test]
fn an_sso_change_cannot_cancel_the_replacement_for_a_promoted_search(cx: &mut TestAppContext) {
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
        let old_access = issues.update(window, |view, cx| {
            assert_eq!(view.warming.as_ref().unwrap().page(), 2);
            view.go_to_page(2, cx);
            assert!(view.promoted.is_some());
            view.controller.access_generation()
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
            assert_ne!(view.controller.access_generation(), old_access);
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
