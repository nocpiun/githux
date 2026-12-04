use super::super::tests::{frames, normal, settle};
use super::*;
use gpui::{Modifiers, TestAppContext};
use std::{cell::RefCell, rc::Rc};

fn click(cx: &mut gpui::VisualTestContext, selector: &'static str) {
    let control = cx.debug_bounds(selector).expect(selector);
    cx.simulate_click(control.center(), Modifiers::none());
}

#[gpui::test]
fn issue_page_numbers_open_real_rows_in_bounded_requests(cx: &mut TestAppContext) {
    use crate::repository_modules::fixture::Scene;

    let (fixture, page, cx) = normal(cx);
    for (scene, last, count, destination) in [
        (Scene::NumberedIssues, 5, 142, "pager-page-5"),
        (Scene::LargeIssueList, 667, 20_000, "pager-page-667"),
    ] {
        fixture.switch_scene(scene);
        page.update(cx, |page, cx| {
            page.issues.clear();
            page.select_tab(RepositoryTab::Issues, cx);
            page.sync_issues(cx);
        });
        settle(&page, cx, |page| {
            page.issues.history.current() == 1 && !page.issues.busy()
        });
        assert_eq!(fixture.transport.count("RepositoryIssueList"), 1);
        assert!(cx.debug_bounds("pager-page-3").is_some());
        assert_eq!(cx.debug_bounds("pager-page-4").is_some(), last == 5);
        assert_eq!(cx.debug_bounds("pager-gap").is_some(), last > 5);
        click(cx, destination);
        settle(&page, cx, |page| {
            page.issues.history.current() == last && !page.issues.busy()
        });
        page.read_with(cx, |page, _| {
            let visible = page.issues.history.range();
            let expected: Vec<_> = (1..=count % 30).rev().map(|n| n * 2).collect();
            assert_eq!(
                page.issues.rows[visible]
                    .iter()
                    .map(|row| row.number)
                    .collect::<Vec<_>>(),
                expected
            );
            assert_eq!(page.issues.total_count, Some(count));
        });
        assert_eq!(fixture.transport.count("RepositoryIssueList"), 2);
        if last == 5 {
            click(cx, "pager-page-2");
            settle(&page, cx, |page| {
                page.issues.history.current() == 2 && !page.issues.busy()
            });
            assert!(cx.debug_bounds("repository-issue-title-224").is_some());
            click(cx, destination);
            frames(cx);
            assert!(cx.debug_bounds("repository-issue-title-44").is_some());
            assert_eq!(fixture.transport.count("RepositoryIssueList"), 3);
        } else {
            click(cx, "pager-previous");
            settle(&page, cx, |page| {
                page.issues.history.current() == last - 1 && !page.issues.busy()
            });
            assert!(cx.debug_bounds("repository-issue-title-100").is_some());
            assert_eq!(fixture.transport.count("RepositoryIssueList"), 3);
        }
    }
}

#[gpui::test]
fn an_unvisited_issue_jump_keeps_the_original_rows_and_retries_the_destination(
    cx: &mut TestAppContext,
) {
    let (fixture, page, cx) = normal(cx);
    fixture.switch_scene(crate::repository_modules::fixture::Scene::NumberedIssueJumpFailure);
    page.update(cx, |page, cx| page.select_tab(RepositoryTab::Issues, cx));
    settle(&page, cx, |page| {
        page.issues.history.current() == 1 && !page.issues.busy()
    });
    // Page two supplies the cursor to page three, where this fixture fails once.
    click(cx, "pager-page-3");
    settle(&page, cx, |page| {
        assert_eq!(page.issues.history.current(), 1);
        page.issues.failure.is_some() && !page.issues.busy()
    });
    assert!(cx.debug_bounds("repository-issue-title-284").is_some());
    assert!(cx.debug_bounds("repository-issue-title-224").is_none());
    page.read_with(cx, |page, _| {
        assert!(page.issues.history.contains(2));
        assert_eq!(page.issues.history.current(), 1);
    });
    click(cx, "repository-issues-retry");
    settle(&page, cx, |page| {
        page.issues.history.current() == 3 && !page.issues.busy()
    });
    assert!(cx.debug_bounds("repository-issue-title-164").is_some());
    assert_eq!(fixture.transport.count("RepositoryIssueList"), 4);
}

#[gpui::test]
fn a_numbered_next_page_is_visible_without_a_total(cx: &mut TestAppContext) {
    let (fixture, page, cx) = normal(cx);
    page.update(cx, |page, cx| page.select_tab(RepositoryTab::Issues, cx));
    settle(&page, cx, |page| {
        page.issues.history.current() == 1 && !page.issues.busy()
    });
    page.update(cx, |page, cx| {
        page.issues.tail = None;
        page.issues.total_count = None;
        cx.notify();
    });
    frames(cx);
    assert!(cx.debug_bounds("pager-page-3").is_none());
    click(cx, "pager-page-2");
    settle(&page, cx, |page| {
        page.issues.history.current() == 2 && !page.issues.busy()
    });
    assert!(cx.debug_bounds("repository-issue-title-69").is_some());
    assert_eq!(fixture.transport.count("RepositoryIssueList"), 2);
}

#[gpui::test]
fn repository_issue_open_preserves_filter_pages_and_scroll_on_workspace_suspend(
    cx: &mut TestAppContext,
) {
    let (fixture, page, cx) = normal(cx);
    let actions = Rc::new(RefCell::new(Vec::new()));
    page.update(cx, |page, cx| {
        let actions = actions.clone();
        page.on_action(Rc::new(move |action, _, _| {
            actions.borrow_mut().push(action)
        }));
        page.select_tab(RepositoryTab::Issues, cx);
    });
    settle(&page, cx, |page| {
        page.issues.rows.len() == 30 && !page.issues.busy()
    });
    page.update_in(cx, |page, window, cx| page.issues.focus.focus(window, cx));
    cx.simulate_keystrokes("end");
    frames(cx);
    let offset = page.read_with(cx, |page, _| {
        page.issues.list_scroll.0.borrow().base_handle.offset()
    });
    assert!(offset.y < gpui::px(0.0));
    let next = cx.debug_bounds("pager-next").expect("next issue page");
    cx.simulate_click(next.center(), Modifiers::none());
    settle(&page, cx, |page| {
        page.issues.history.current() == 2 && !page.issues.busy()
    });
    assert_eq!(fixture.transport.count("RepositoryIssueList"), 2);
    assert!(cx.debug_bounds("repository-issue-70").is_none());
    let first = cx.debug_bounds("pager-page-1").unwrap();
    cx.simulate_click(first.center(), Modifiers::none());
    frames(cx);
    assert_eq!(
        page.read_with(cx, |page, _| page.issues.history.current()),
        1
    );
    assert_eq!(
        page.read_with(cx, |page, _| page
            .issues
            .list_scroll
            .0
            .borrow()
            .base_handle
            .offset()),
        offset
    );
    let second = cx.debug_bounds("pager-page-2").unwrap();
    cx.simulate_click(second.center(), Modifiers::none());
    frames(cx);
    assert_eq!(fixture.transport.count("RepositoryIssueList"), 2);
    let offset = page.read_with(cx, |page, _| {
        page.issues.list_scroll.0.borrow().base_handle.offset()
    });
    for selector in [
        "repository-issue-title-69",
        "repository-issue-icon-69",
        "repository-issue-number-69",
    ] {
        let target = cx.debug_bounds(selector).expect(selector);
        cx.simulate_click(target.center(), Modifiers::none());
        assert!(
            matches!(actions.borrow().as_slice(), [PageAction::OpenIssue { locator, number: 69, .. }] if locator.name() == "ledger")
        );
        actions.borrow_mut().clear();
    }
    let author = cx.debug_bounds("repository-issue-69-author").unwrap();
    cx.simulate_click(author.center(), Modifiers::none());
    assert!(
        matches!(actions.borrow().as_slice(), [PageAction::OpenWorkItemAuthor { login, .. }] if login == "fixture-issue-author")
    );
    actions.borrow_mut().clear();
    let row = cx.debug_bounds("repository-issue-69").unwrap();
    cx.simulate_click(
        gpui::point(row.right() - gpui::px(20.0), row.center().y),
        Modifiers::none(),
    );
    assert!(matches!(
        actions.borrow().as_slice(),
        [PageAction::OpenIssue { number: 69, .. }]
    ));
    page.update(cx, |page, cx| page.suspend(cx));
    frames(cx);
    page.read_with(cx, |page, _| {
        assert_eq!(page.issues.filter, IssueFilter::Open);
        assert_eq!(page.issues.rows.len(), 31);
        assert_eq!(page.issues.history.current(), 2);
        assert_eq!(
            page.issues.list_scroll.0.borrow().base_handle.offset(),
            offset
        );
    });
    cx.simulate_keystrokes("enter");
    assert_eq!(actions.borrow().len(), 2);
}

#[gpui::test]
fn retrying_issue_page_three_from_page_one_keeps_both_visited_pages(cx: &mut TestAppContext) {
    let (fixture, page, cx) = normal(cx);
    fixture.switch_scene(crate::repository_modules::fixture::Scene::IssuePageFailure);
    page.update(cx, |page, cx| page.select_tab(RepositoryTab::Issues, cx));
    settle(&page, cx, |page| {
        page.issues.history.current() == 1 && !page.issues.busy()
    });
    let click = |cx: &mut gpui::VisualTestContext, selector| {
        let control = cx.debug_bounds(selector).expect(selector);
        cx.simulate_click(control.center(), Modifiers::none());
    };
    click(cx, "pager-next");
    settle(&page, cx, |page| {
        page.issues.history.current() == 2 && !page.issues.busy()
    });
    assert!(cx.debug_bounds("repository-issue-title-69").is_some());
    click(cx, "pager-next");
    settle(&page, cx, |page| {
        page.issues.failure.is_some() && !page.issues.busy()
    });
    click(cx, "pager-page-1");
    frames(cx);
    assert_eq!(
        page.read_with(cx, |page, _| page.issues.history.current()),
        1
    );
    click(cx, "repository-issues-retry");
    settle(&page, cx, |page| {
        !page.issues.busy() && page.issues.failure.is_none()
    });
    assert_eq!(
        page.read_with(cx, |page, _| page.issues.history.current()),
        3
    );
    assert!(cx.debug_bounds("repository-issue-title-68").is_some());
    click(cx, "pager-page-2");
    frames(cx);
    assert!(cx.debug_bounds("repository-issue-title-69").is_some());
    assert!(cx.debug_bounds("repository-issue-title-68").is_none());
    click(cx, "pager-page-3");
    frames(cx);
    assert!(cx.debug_bounds("repository-issue-title-68").is_some());
    assert_eq!(fixture.transport.count("RepositoryIssueList"), 4);
}

#[gpui::test]
fn repository_issue_cache_paints_while_refresh_is_in_flight_and_survives_failure(
    cx: &mut TestAppContext,
) {
    let (fixture, page, cx) = normal(cx);
    page.update(cx, |page, cx| page.select_tab(RepositoryTab::Issues, cx));
    settle(&page, cx, |page| {
        page.issues.history.current() == 1 && !page.issues.busy()
    });
    let (disk, online, continuation) = page.update(cx, |page, cx| {
        // A stored prefix keeps the continuation for its next page, so its coverage is not a
        // settled limit while the online verification of page one is still running.
        let continuation = page
            .issues
            .positions
            .get(&2)
            .cloned()
            .expect("the fixture advertises a second issue page");
        page.request_issues(cx);
        let request = page.issues.request.as_mut().unwrap();
        let (disk, cache) = mpsc::channel();
        let (online, network) = mpsc::channel();
        request.cache = Some(cache);
        request.network = network;
        (disk, online, continuation)
    });
    disk.send(Some((
        vec![IssuePage {
            rows: vec![IssueRow {
                number: 42,
                title: "Cached issue".into(),
                state_reason: None,
                status: None,
                issue_type: None,
                metadata: Default::default(),
                updated_at: "2026-11-01T12:00:00Z".into(),
            }],
            next: Some(continuation),
            previous: None,
            tail: None,
            total_count: None,
            partial: false,
            counts: Default::default(),
        }],
        None,
    )))
    .unwrap();
    page.update(cx, |page, cx| page.drain_issues(cx));
    frames(cx);
    assert!(cx.debug_bounds("repository-issue-title-42").is_some());
    assert!(cx.debug_bounds("repository-issues-cached").is_none());
    assert!(cx.debug_bounds("repository-issues-retry").is_none());
    assert!(
        cx.debug_bounds("compact-loading-Loading issues…").is_some(),
        "the held verification keeps compact loading feedback"
    );
    assert!(
        cx.debug_bounds("pager-status").is_none(),
        "a running read never reports prefix coverage as partial results"
    );
    assert!(page.read_with(cx, |page, _| page.issues.busy() && page.issues.historical));
    settle(&page, cx, |_| {
        fixture.transport.count("RepositoryIssueList") == 2
    });
    online
        .send(Err(PageCacheError::Read(
            GitHubError::Timeout { seconds: 1 }.into(),
        )))
        .unwrap();
    page.update(cx, |page, cx| page.drain_issues(cx));
    frames(cx);
    assert!(cx.debug_bounds("repository-issue-title-42").is_some());
    assert!(page.read_with(cx, |page, _| !page.issues.busy()
        && page.issues.failure.is_some()));
    assert!(
        cx.debug_bounds("pager-status").is_some(),
        "a stopped read keeps its settled coverage"
    );
    for width in [640.0, 1200.0] {
        cx.simulate_resize(gpui::size(gpui::px(width), gpui::px(650.0)));
        frames(cx);
        assert!(cx.debug_bounds("repository-issue-title-42").is_some());
        assert!(cx.debug_bounds("repository-issues-cached").is_some());
        assert!(cx.debug_bounds("repository-issues-retry").unwrap().right() <= gpui::px(width));
        assert!(
            cx.debug_bounds("repository-issues-retry-repository")
                .is_none()
        );
    }
    let reads = fixture.transport.count("RepositoryIssueList");
    let retry = cx.debug_bounds("repository-issues-retry").unwrap();
    cx.simulate_click(retry.center(), Modifiers::none());
    settle(&page, cx, |page| {
        page.issues.rows.len() == 30 && !page.issues.busy()
    });
    assert_eq!(fixture.transport.count("RepositoryIssueList"), reads + 1);
    assert!(cx.debug_bounds("repository-issues-cached").is_none());
    assert!(cx.debug_bounds("repository-issues-retry").is_none());
    assert!(page.read_with(cx, |page, _| !page.issues.historical
        && page.issues.failure.is_none()));

    let denied = page.update(cx, |page, cx| {
        page.request_issues(cx);
        let (send, network) = mpsc::channel();
        page.issues.request.as_mut().unwrap().network = network;
        send
    });
    denied
        .send(Err(PageCacheError::Context(GitHubError::Unauthorized)))
        .unwrap();
    settle(&page, cx, |page| {
        page.issues.failure.is_some() && !page.issues.busy()
    });
    assert!(page.read_with(cx, |page, _| page.issues.rows.is_empty()));
    assert!(cx.debug_bounds("repository-issues-cached").is_none());
    assert!(cx.debug_bounds("repository-issues-empty").is_none());
}

#[gpui::test]
fn repository_issue_filter_and_account_changes_retire_previous_delivery(cx: &mut TestAppContext) {
    let (fixture, page, cx) = normal(cx);
    fixture.switch_scene(crate::repository_modules::fixture::Scene::NumberedIssues);
    page.update(cx, |page, cx| page.select_tab(RepositoryTab::Issues, cx));
    settle(&page, cx, |page| {
        page.issues.history.current() == 1 && !page.issues.busy()
    });
    let open = page.update(cx, |page, cx| {
        page.go_to_issue_page(5, cx);
        let (send, network) = mpsc::channel();
        let request = page.issues.request.as_mut().unwrap();
        assert_eq!(request.target, 5);
        request.network = network;
        page.filter_issues(IssueFilter::Closed, cx);
        send
    });
    assert!(open.send(Ok(None)).is_err());
    settle(&page, cx, |page| {
        page.issues.rows.first().is_some_and(|row| row.number == 42)
    });
    let closed = page.update(cx, |page, cx| {
        page.request_issues(cx);
        let (send, network) = mpsc::channel();
        page.issues.request.as_mut().unwrap().network = network;
        send
    });
    fixture.login_as(2, "other-user");
    page.update_in(cx, |page, window, cx| page.drain(window, cx));
    assert!(closed.send(Ok(None)).is_err());
    page.read_with(cx, |page, _| assert!(page.issues.rows.is_empty()));
}

#[gpui::test]
fn repository_issues_show_reported_types_and_keep_the_three_filters(cx: &mut TestAppContext) {
    use crate::domain::issue_detail::PlanningStatusKind;

    let (fixture, page, cx) = normal(cx);
    page.update(cx, |page, cx| page.select_tab(RepositoryTab::Issues, cx));
    settle(&page, cx, |page| {
        page.issues.history.current() == 1 && !page.issues.busy()
    });
    for selector in ["segment open", "segment active", "segment closed"] {
        assert!(cx.debug_bounds(selector).is_some());
    }
    for selector in [
        "repository-issue-100-type",
        "repository-issue-99-type",
        "repository-issue-98-type",
    ] {
        assert!(cx.debug_bounds(selector).is_some());
    }
    let chip = cx.debug_bounds("repository-issue-100-type").unwrap();
    let title = cx.debug_bounds("repository-issue-title-100").unwrap();
    let number_cell = cx.debug_bounds("repository-issue-number-100").unwrap();
    assert!(chip.center().y > title.center().y);
    assert!(chip.left() > number_cell.right());
    assert!(cx.debug_bounds("repository-issue-100-state").is_none());
    assert!(cx.debug_bounds("repository-issue-97-label-0").is_some());
    assert!(cx.debug_bounds("repository-issue-97-type").is_none());
    assert!(cx.debug_bounds("repository-issue-97-state").is_none());

    page.read_with(cx, |page, _| {
        assert_eq!(page.issues.counts.open, Some(31));
        assert_eq!(page.issues.counts.active, Some(3));
        assert_eq!(page.issues.counts.closed, Some(2));
        // Open list includes Todo, In progress, In review, Backlog, and old no-status issues.
        assert_eq!(
            page.issues.rows[0].status.as_ref().map(|s| s.kind()),
            Some(PlanningStatusKind::Todo)
        );
        assert_eq!(
            page.issues.rows[3].status.as_ref().map(|s| s.kind()),
            Some(PlanningStatusKind::Backlog)
        );
        assert_eq!(page.issues.rows[4].status, None);
        assert_eq!(
            page.issues.rows[0].issue_type.as_ref().unwrap().name,
            "Feature"
        );
        assert_eq!(
            page.issues.rows[1].issue_type.as_ref().unwrap().color,
            Some("cf222e")
        );
        assert_eq!(
            page.issues.rows[2].issue_type.as_ref().unwrap().name,
            "Performance"
        );
        assert_eq!(page.issues.rows[3].issue_type, None);
    });

    click(cx, "segment active");
    settle(&page, cx, |page| {
        page.issues.filter == IssueFilter::Active && page.issues.loaded && !page.issues.busy()
    });
    assert_eq!(fixture.transport.count("RepositoryActiveIssueList"), 1);
    page.read_with(cx, |page, _| {
        assert_eq!(
            page.issues
                .rows
                .iter()
                .map(|row| row.number)
                .collect::<Vec<_>>(),
            vec![100, 99, 98]
        );
        assert_eq!(
            page.issues
                .rows
                .iter()
                .map(|row| row.status.as_ref().map(|s| s.kind()))
                .collect::<Vec<_>>(),
            vec![
                Some(PlanningStatusKind::Todo),
                Some(PlanningStatusKind::InProgress),
                Some(PlanningStatusKind::InReview),
            ]
        );
    });

    assert!(cx.debug_bounds("repository-issue-98-type").is_some());
    click(cx, "segment closed");
    settle(&page, cx, |page| {
        page.issues.filter == IssueFilter::Closed && page.issues.loaded && !page.issues.busy()
    });
    page.read_with(cx, |page, _| {
        assert_eq!(
            page.issues
                .rows
                .iter()
                .map(|row| row.number)
                .collect::<Vec<_>>(),
            vec![42, 41]
        );
    });
    assert!(cx.debug_bounds("repository-issue-icon-42").is_some());
    assert!(cx.debug_bounds("repository-issue-icon-41").is_some());
    assert!(cx.debug_bounds("repository-issue-41-type").is_some());
}
