use super::super::tests::{frames, normal, settle};
use super::*;
use gpui::{Modifiers, TestAppContext};
use std::{cell::RefCell, rc::Rc};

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
    let (disk, online) = page.update(cx, |page, cx| {
        page.select_tab(RepositoryTab::Issues, cx);
        let request = page.issues.request.as_mut().unwrap();
        let (disk, cache) = mpsc::channel();
        let (online, network) = mpsc::channel();
        request.cache = Some(cache);
        request.network = network;
        (disk, online)
    });
    disk.send(Some(vec![IssuePage {
        rows: vec![IssueRow {
            number: 42,
            title: "Cached issue".into(),
            state_reason: None,
            metadata: Default::default(),
            updated_at: "2026-11-01T12:00:00Z".into(),
        }],
        next: None,
        total_count: None,
        partial: false,
    }]))
    .unwrap();
    page.update(cx, |page, cx| page.drain_issues(cx));
    frames(cx);
    assert!(cx.debug_bounds("repository-issue-title-42").is_some());
    assert!(cx.debug_bounds("repository-issues-cached").is_none());
    assert!(cx.debug_bounds("repository-issues-retry").is_none());
    assert!(page.read_with(cx, |page, _| page.issues.busy() && page.issues.historical));
    settle(&page, cx, |_| {
        fixture.transport.count("RepositoryIssueList") == 1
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
        page.request_issues(true, cx);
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
    let open = page.update(cx, |page, cx| {
        page.select_tab(RepositoryTab::Issues, cx);
        let (send, network) = mpsc::channel();
        page.issues.request.as_mut().unwrap().network = network;
        page.filter_issues(IssueFilter::Closed, cx);
        send
    });
    assert!(
        open.send(Ok(IssuePage {
            rows: vec![],
            next: None,
            total_count: None,
            partial: false,
        }))
        .is_err()
    );
    settle(&page, cx, |page| {
        page.issues.rows.first().is_some_and(|row| row.number == 42)
    });
    let closed = page.update(cx, |page, cx| {
        page.request_issues(true, cx);
        let (send, network) = mpsc::channel();
        page.issues.request.as_mut().unwrap().network = network;
        send
    });
    fixture.login_as(2, "other-user");
    page.update_in(cx, |page, window, cx| page.drain(window, cx));
    assert!(
        closed
            .send(Ok(IssuePage {
                rows: vec![],
                next: None,
                total_count: None,
                partial: false,
            }))
            .is_err()
    );
    page.read_with(cx, |page, _| assert!(page.issues.rows.is_empty()));
}
