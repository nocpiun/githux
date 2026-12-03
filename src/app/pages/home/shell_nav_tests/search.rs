use super::*;

fn login(
    shell: &Entity<Shell>,
    controller: &Entity<Accounts>,
    cx: &mut VisualTestContext,
    token: &'static str,
    count: usize,
) {
    let input = controller.read_with(cx, |accounts, _| accounts.token_input().clone());
    input.update(cx, |input, cx| input.set_text(token, cx));
    cx.update_window_entity(controller, |accounts, window, cx| {
        accounts.submit(window, cx)
    });
    wait_for(shell, controller, cx, |cx| {
        controller.read_with(cx, |accounts, _| accounts.snapshot().accounts.len()) == count
    });
}

#[track_caller]
fn wait_for(
    shell: &Entity<Shell>,
    controller: &Entity<Accounts>,
    cx: &mut VisualTestContext,
    mut ready: impl FnMut(&mut VisualTestContext) -> bool,
) {
    for _ in 0..800 {
        pump_all(shell, controller, cx);
        if ready(cx) {
            return;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    panic!("palette acceptance condition did not settle");
}

fn type_search(cx: &mut VisualTestContext, query: &str) {
    cx.simulate_keystrokes("secondary-k");
    cx.run_until_parked();
    cx.simulate_input(query);
    cx.run_until_parked();
}

fn search_time(cx: &mut VisualTestContext, millis: u64) {
    cx.executor().advance_clock(Duration::from_millis(millis));
    cx.run_until_parked();
}

fn activate_first_palette_button_with_keyboard(cx: &mut VisualTestContext) {
    cx.simulate_keystrokes("tab");
    cx.simulate_keystrokes("enter");
    cx.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse("enter").unwrap(),
    });
    cx.run_until_parked();
}

#[gpui::test]
fn notifications_search_overlay_pauses_inbox_continuation_until_visible(cx: &mut TestAppContext) {
    let transport = Arc::new(NavTransport::default());
    let (shell, controller, cx) = open_shell(cx, transport.clone());
    login(
        &shell,
        &controller,
        cx,
        "synthetic-palette-first-account",
        1,
    );
    click(&shell, &controller, cx, "account-notifications");
    let inbox_tab = shell.read_with(cx, |shell, _| shell.active_tab_id());
    type_search(cx, "notifications");
    assert!(shell.read_with(cx, |shell, _| shell.palette_open()));
    transport.release_notifications.notify_one();
    wait_for_bounds(&shell, &controller, cx, "notification-row-0");
    assert_eq!(transport.seen("/notifications?"), 1);
    cx.simulate_keystrokes("escape");
    wait_for_bounds(&shell, &controller, cx, "notification-row-1");
    assert_eq!(transport.seen("/notifications?"), 2);

    cx.update_window_entity(&shell, |shell, window, cx| {
        shell.navigate(Route::Home, window, cx)
    });
    type_search(cx, "notifications");
    cx.simulate_keystrokes("enter");
    wait_for_bounds(&shell, &controller, cx, "notification-row-1");
    assert_eq!(
        shell.read_with(cx, |shell, _| shell.active_tab_id()),
        inbox_tab
    );
    assert_eq!(transport.seen("/notifications?"), 2);
}

#[gpui::test]
fn github_palette_continues_through_duplicate_search_results_with_coverage(
    cx: &mut TestAppContext,
) {
    let transport = Arc::new(NavTransport::default());
    let (shell, controller, cx) = open_shell(cx, transport.clone());
    login(
        &shell,
        &controller,
        cx,
        "synthetic-palette-first-account",
        1,
    );
    type_search(cx, "palette-duplicate-page");
    cx.simulate_keystrokes("alt-2");
    cx.run_until_parked();
    search_time(cx, 500);
    wait_for(&shell, &controller, cx, |cx| {
        cx.debug_bounds("palette-coverage").is_some()
    });
    let viewport = cx.debug_bounds("palette-list-region").unwrap();
    let query = shell.read_with(cx, |shell, _| shell.palette_input());
    let query_focus = cx.update(|_, cx| gpui::Focusable::focus_handle(query.read(cx), cx));
    cx.simulate_keystrokes("tab");
    cx.run_until_parked();
    assert!(!cx.update(|window, _| query_focus.is_focused(window)));
    cx.simulate_event(gpui::ScrollEvent {
        position: viewport.center(),
        delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.0), gpui::px(-5000.0))),
        modifiers: gpui::Modifiers::none(),
        touch_phase: gpui::TouchPhase::Moved,
        source: gpui::ScrollSource::Pointer,
    });
    cx.run_until_parked();
    wait_for(&shell, &controller, cx, |_| {
        transport.seen("q=palette-duplicate-page&per_page=20&page=2") == 1
    });
    let during = cx.debug_bounds("palette-list-region").unwrap();
    let has_coverage_while_pending = cx.debug_bounds("palette-coverage").is_some();
    let query_focused_while_pending = cx.update(|window, _| query_focus.is_focused(window));
    transport.release_search.notify_one();
    assert_eq!(during, viewport);
    assert!(!has_coverage_while_pending);
    assert!(query_focused_while_pending);
    wait_for(&shell, &controller, cx, |cx| {
        shell.read_with(cx, |shell, cx| {
            shell.palette_has_result_for_test("alice/other", cx)
        })
    });
    assert_eq!(
        transport.seen("q=palette-duplicate-page&per_page=20&page=3"),
        1
    );
    assert_eq!(cx.debug_bounds("palette-list-region"), Some(viewport));
    assert!(cx.debug_bounds("palette-coverage").is_some());
    activate_first_palette_button_with_keyboard(cx);
    wait_for_bounds(&shell, &controller, cx, "palette-coverage-explanation");
    assert_eq!(cx.debug_bounds("palette-list-region"), Some(viewport));
}

#[gpui::test]
fn github_palette_pages_and_opens_a_repository_outside_the_sidebar(cx: &mut TestAppContext) {
    let transport = Arc::new(NavTransport::default());
    let (shell, controller, cx) = open_shell(cx, transport.clone());
    login(
        &shell,
        &controller,
        cx,
        "synthetic-palette-first-account",
        1,
    );
    wait_for(&shell, &controller, cx, |cx| {
        shell.read_with(cx, |shell, _| shell.repositories().len()) == 1
    });
    type_search(cx, "palette-");
    assert_eq!(transport.seen("/search/repositories"), 0);
    cx.simulate_keystrokes("alt-2");
    cx.run_until_parked();
    search_time(cx, 200);
    cx.simulate_input("page");
    cx.run_until_parked();
    search_time(cx, 300);
    assert_eq!(transport.seen("/search/repositories"), 0);
    search_time(cx, 200);
    wait_for(&shell, &controller, cx, |cx| {
        shell.read_with(cx, |shell, cx| shell.palette_result_count(cx)) == 20
    });
    assert_eq!(transport.seen("q=palette-page&per_page=20&page=1"), 1);
    assert_eq!(transport.seen("/search/repositories"), 1);
    cx.simulate_keystrokes("down ".repeat(19).trim_end());
    cx.run_until_parked();
    wait_for(&shell, &controller, cx, |cx| {
        cx.debug_bounds("palette-search-retry").is_some()
    });
    assert_eq!(transport.seen("q=palette-page&per_page=20&page=2"), 1);
    assert_eq!(
        shell.read_with(cx, |shell, cx| shell.palette_result_count(cx)),
        20
    );
    assert_eq!(shell.read_with(cx, |shell, _| shell.palette_cursor()), 19);
    activate_first_palette_button_with_keyboard(cx);
    wait_for(&shell, &controller, cx, |cx| {
        shell.read_with(cx, |shell, cx| {
            shell.palette_has_result_for_test("alice/other", cx)
        })
    });
    assert_eq!(transport.seen("q=palette-page&per_page=20&page=2"), 2);
    assert_eq!(transport.seen("q=palette-page&per_page=20&page=3"), 0);
    assert_eq!(shell.read_with(cx, |shell, _| shell.palette_cursor()), 19);
    assert!(shell.read_with(cx, |shell, _| shell.palette_scroll_offset().y) < gpui::px(0.0));
    cx.simulate_keystrokes("down enter");
    cx.run_until_parked();
    let expected = Route::Repository {
        namespace: "alice".into(),
        name: "other".into(),
    };
    assert_eq!(shell.read_with(cx, |shell, _| shell.route()), expected);
    let tab = shell.read_with(cx, |shell, _| shell.active_tab_id());
    wait_for(&shell, &controller, cx, |_| {
        transport.seen("/repos/alice/other") > 0
    });
    wait_for_bounds(&shell, &controller, cx, "repository-page-root");
    type_search(cx, "ALICE/OTHER");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(shell.read_with(cx, |shell, _| shell.active_tab_id()), tab);
    assert_eq!(
        transport.seen("/search/repositories"),
        3,
        "direct open uses the native repository reader"
    );
}

#[gpui::test]
fn github_palette_continues_an_empty_page_without_moving_input_focus(cx: &mut TestAppContext) {
    let transport = Arc::new(NavTransport::default());
    let (shell, controller, cx) = open_shell(cx, transport.clone());
    login(
        &shell,
        &controller,
        cx,
        "synthetic-palette-first-account",
        1,
    );
    type_search(cx, "palette-empty-page");
    cx.simulate_keystrokes("alt-2");
    cx.run_until_parked();
    search_time(cx, 500);
    wait_for(&shell, &controller, cx, |cx| {
        shell.read_with(cx, |shell, cx| shell.palette_result_count(cx)) == 1
    });
    assert_eq!(transport.seen("q=palette-empty-page&per_page=20&page=2"), 1);
    assert_eq!(transport.seen("q=palette-empty-page&per_page=20&page=3"), 0);
    cx.simulate_input("-changed");
    cx.run_until_parked();
    assert_eq!(
        shell.read_with(cx, |shell, cx| shell.palette_result_count(cx)),
        0
    );
    search_time(cx, 500);
    wait_for(&shell, &controller, cx, |_| {
        transport.seen("q=palette-empty-page-changed&per_page=20&page=1") == 1
    });
}

#[gpui::test]
fn github_palette_discards_slow_queries_and_closes_on_account_change(cx: &mut TestAppContext) {
    let transport = Arc::new(NavTransport::default());
    let (shell, controller, cx) = open_shell(cx, transport.clone());
    login(
        &shell,
        &controller,
        cx,
        "synthetic-palette-first-account",
        1,
    );
    type_search(cx, "palette-slow");
    cx.simulate_keystrokes("alt-2");
    cx.run_until_parked();
    search_time(cx, 500);
    wait_for(&shell, &controller, cx, |_| {
        transport.seen("q=palette-slow&") == 1
    });
    cx.simulate_input("-new");
    cx.run_until_parked();
    transport.release_search.notify_waiters();
    wait_for(&shell, &controller, cx, |cx| {
        shell.read_with(cx, |shell, cx| shell.palette_result_count(cx)) == 0
    });
    search_time(cx, 500);
    wait_for(&shell, &controller, cx, |cx| {
        shell.read_with(cx, |shell, cx| shell.palette_result_count(cx)) == 1
    });
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(
        shell.read_with(cx, |shell, _| shell.route()),
        Route::Repository {
            namespace: "alice".into(),
            name: "other".into()
        }
    );

    type_search(cx, "palette-slow");
    cx.simulate_keystrokes("alt-2");
    cx.run_until_parked();
    search_time(cx, 500);
    wait_for(&shell, &controller, cx, |_| {
        transport.seen("q=palette-slow&") == 2
    });
    login(
        &shell,
        &controller,
        cx,
        "synthetic-palette-second-account",
        2,
    );
    transport.release_search.notify_waiters();
    assert!(!shell.read_with(cx, |shell, _| shell.palette_open()));
    type_search(cx, "palette-slow");
    assert_eq!(
        shell.read_with(cx, |shell, cx| shell.palette_result_count(cx)),
        0
    );
    assert_eq!(shell.read_with(cx, |shell, _| shell.route()), Route::Home);
}

#[gpui::test]
fn github_palette_reports_empty_permission_and_retriable_failures(cx: &mut TestAppContext) {
    let transport = Arc::new(NavTransport::default());
    let (shell, controller, cx) = open_shell(cx, transport.clone());
    login(
        &shell,
        &controller,
        cx,
        "synthetic-palette-first-account",
        1,
    );
    for (query, message, can_retry) in [
        ("palette-status-empty", "No matching GitHub results.", false),
        (
            "palette-status-forbidden",
            "GitHub denied access to this search.",
            false,
        ),
        (
            "palette-status-error",
            "Couldn’t load GitHub search results.",
            true,
        ),
        (
            "palette-status-rate",
            "GitHub search rate limit reached. Retry in 25s.",
            true,
        ),
    ] {
        type_search(cx, query);
        cx.simulate_keystrokes("alt-2");
        cx.run_until_parked();
        search_time(cx, 500);
        wait_for(&shell, &controller, cx, |cx| {
            shell.read_with(cx, |shell, _| {
                shell.palette_search_status_for_test() == Some(message)
            })
        });
        assert_eq!(cx.debug_bounds("palette-search-retry").is_some(), can_retry);
        assert_eq!(
            shell.read_with(cx, |shell, cx| shell.palette_result_count(cx)),
            0
        );
        if query == "palette-status-rate" {
            activate_first_palette_button_with_keyboard(cx);
            assert_eq!(
                transport.seen("q=palette-status-rate&"),
                1,
                "retry respects GitHub's backoff"
            );
        }
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert!(!shell.read_with(cx, |shell, _| shell.palette_open()));
    }
}

#[gpui::test]
fn github_palette_opens_typed_native_and_browser_destinations(cx: &mut TestAppContext) {
    let transport = Arc::new(NavTransport::default());
    let (shell, controller, cx) = open_shell(cx, transport);
    login(
        &shell,
        &controller,
        cx,
        "synthetic-palette-first-account",
        1,
    );

    let routes = [
        (
            "alt-4",
            Route::Issue {
                namespace: "alice".into(),
                name: "demo".into(),
                number: 21,
            },
        ),
        (
            "alt-5",
            Route::PullRequest {
                namespace: "alice".into(),
                name: "demo".into(),
                number: 7,
            },
        ),
        ("alt-3", Route::profile("carol", None)),
    ];
    for (key, expected) in routes {
        type_search(cx, "palette-target");
        cx.simulate_keystrokes(key);
        cx.run_until_parked();
        search_time(cx, 500);
        wait_for(&shell, &controller, cx, |cx| {
            shell.read_with(cx, |shell, cx| shell.palette_result_count(cx)) > 0
        });
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        assert_eq!(shell.read_with(cx, |shell, _| shell.route()), expected);
        assert!(!shell.read_with(cx, |shell, _| shell.palette_open()));
    }
    let tab = shell.read_with(cx, |shell, _| shell.active_tab_id());
    for (category, activate, expected) in [
        ("alt-3", "down enter", "https://github.com/rust-lang"),
        (
            "alt-6",
            "enter",
            "https://github.com/alice/other/blob/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/src/file.rs",
        ),
        (
            "alt-7",
            "enter",
            "https://github.com/alice/other/commit/bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
        ),
    ] {
        type_search(cx, "palette-target");
        cx.simulate_keystrokes(category);
        cx.run_until_parked();
        search_time(cx, 500);
        wait_for(&shell, &controller, cx, |cx| {
            shell.read_with(cx, |shell, cx| shell.palette_result_count(cx)) > 0
        });
        cx.simulate_keystrokes(activate);
        cx.run_until_parked();
        assert_eq!(cx.opened_url().as_deref(), Some(expected));
        assert_eq!(shell.read_with(cx, |shell, _| shell.active_tab_id()), tab);
        assert!(!shell.read_with(cx, |shell, _| shell.palette_open()));
    }
}
