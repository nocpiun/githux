use super::super::tests::{frames, normal, settle};
use super::*;
use gpui::{Modifiers, TestAppContext};
use std::{cell::RefCell, rc::Rc};

fn click(cx: &mut gpui::VisualTestContext, selector: &'static str) {
    let control = cx.debug_bounds(selector).expect(selector);
    cx.simulate_click(control.center(), Modifiers::none());
}

fn issue_reads(fixture: &super::super::tests::Fixture) -> Vec<usize> {
    fixture
        .transport
        .recorded()
        .iter()
        .filter_map(|record| record.strip_prefix("issue-page:")?.parse().ok())
        .collect()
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
            page.issues.history.current() == 1
                && !page.issues.busy()
                && page.issues.warming.is_none()
        });
        assert_eq!(issue_reads(&fixture), [1, 2, 3, 4]);
        assert!(cx.debug_bounds("pager-page-3").is_some());
        assert!(cx.debug_bounds("pager-page-4").is_some());
        assert_eq!(cx.debug_bounds("pager-gap").is_some(), last > 5);
        click(cx, destination);
        settle(&page, cx, |page| {
            page.issues.history.current() == last
                && !page.issues.busy()
                && page.issues.warming.is_none()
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
        let expected = if last == 5 {
            vec![1, 2, 3, 4, 5]
        } else {
            vec![1, 2, 3, 4, last, last - 1, last - 2, last - 3]
        };
        assert_eq!(issue_reads(&fixture), expected);
        if last == 5 {
            click(cx, "pager-page-2");
            settle(&page, cx, |page| {
                page.issues.history.current() == 2 && !page.issues.busy()
            });
            assert!(cx.debug_bounds("repository-issue-title-224").is_some());
            click(cx, destination);
            frames(cx);
            assert!(cx.debug_bounds("repository-issue-title-44").is_some());
            assert_eq!(issue_reads(&fixture), expected);
            // The warmed fourth page used an After cursor. The explicit tail read has
            // since supplied a different Before cursor for that same page number.
            page.update(cx, |page, cx| {
                assert!(!page.issues.prefetch.get(4).unwrap().cursor.is_backward());
                assert!(page.issues.position_for(4).unwrap().is_backward());
                page.go_to_issue_page(4, cx);
                let request = page
                    .issues
                    .request
                    .as_ref()
                    .expect("read the resolved address");
                assert_eq!(request.page, 4);
                assert!(request.cursor.as_ref().unwrap().is_backward());
                assert_eq!(page.issues.history.current(), 5);
            });
            settle(&page, cx, |page| {
                page.issues.history.current() == 4 && page.issues.warming.is_none()
            });
            assert_eq!(issue_reads(&fixture), [1, 2, 3, 4, 5, 4]);
        } else {
            click(cx, "pager-previous");
            settle(&page, cx, |page| {
                page.issues.history.current() == last - 1 && !page.issues.busy()
            });
            assert!(cx.debug_bounds("repository-issue-title-100").is_some());
            assert_eq!(issue_reads(&fixture), expected);
        }
    }
}

#[gpui::test]
fn repository_issue_denials_settle_before_numbered_and_section_navigation(cx: &mut TestAppContext) {
    for to_code in [false, true] {
        let (fixture, page, cx) = normal(cx);
        fixture.switch_scene(crate::repository_modules::fixture::Scene::NumberedIssues);
        *fixture.transport.issue_page_two_status.lock().unwrap() = Some(403);
        page.update(cx, |page, cx| page.select_tab(RepositoryTab::Issues, cx));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !page.update(cx, |page, cx| {
            page.drain_issues(cx);
            page.issues.warming.is_some()
        }) {
            assert!(std::time::Instant::now() < deadline);
            std::thread::yield_now();
        }
        page.update(cx, |page, cx| {
            assert!(!page.issues.rows.is_empty());
            let pending = page.issues.warming.as_mut().unwrap();
            let denial = pending
                .network
                .recv_timeout(std::time::Duration::from_secs(5))
                .unwrap();
            assert!(denial.as_ref().is_err_and(access_failure));
            pending.delivered = Some(denial);
            if to_code {
                page.select_tab(RepositoryTab::Code, cx);
                page.select_tab(RepositoryTab::Issues, cx);
            } else {
                page.go_to_issue_page(5, cx);
            }
            assert!(page.issues.rows.is_empty());
            assert!(page.issues.failure.is_some());
            assert!(!page.issues.busy());
        });
        assert_eq!(issue_reads(&fixture), [1, 2]);
    }
}

#[gpui::test]
fn cancelled_issue_prefetch_with_wire_401_withdraws_online_only_rows(cx: &mut TestAppContext) {
    let (fixture, page, cx) = normal(cx);
    fixture.switch_scene(crate::repository_modules::fixture::Scene::NumberedIssues);
    let (entered, reading) = mpsc::channel();
    let (release, held) = mpsc::channel();
    *fixture.transport.issue_page_two_status.lock().unwrap() = Some(401);
    *fixture.transport.list_refusal_gate.lock().unwrap() = Some((entered, held));
    page.update(cx, |page, cx| {
        assert!(page.cache_binding.is_none());
        page.select_tab(RepositoryTab::Issues, cx);
    });
    settle(&page, cx, |page| {
        page.issues.loaded && page.issues.warming.is_some()
    });
    assert!(cx.debug_bounds("repository-issue-title-284").is_some());
    reading
        .recv_timeout(std::time::Duration::from_secs(5))
        .unwrap();
    let result = page.update(cx, |page, cx| {
        // Observe the worker's result without leaving the view a receiver to drain.
        let (_, disconnected) = mpsc::channel();
        let result = std::mem::replace(
            &mut page.issues.warming.as_mut().unwrap().network,
            disconnected,
        );
        page.select_tab(RepositoryTab::Code, cx);
        assert!(page.issues.warming.is_none());
        result
    });
    release.send(()).unwrap();
    assert!(matches!(
        result
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap(),
        Err(PageCacheError::Read(RepositoryError::GitHub(
            GitHubError::Cancelled
        )))
    ));
    let opened = Rc::new(RefCell::new(Vec::new()));
    page.update_in(cx, |page, window, cx| {
        let opened = opened.clone();
        page.on_action(Rc::new(move |action, _, _| {
            opened.borrow_mut().push(action)
        }));
        page.select_tab(RepositoryTab::Issues, cx);
        page.open_issue(IssueFilter::Open, 284, window, cx);
    });
    assert!(
        opened.borrow().is_empty(),
        "a retained Issue could still be opened"
    );
    frames(cx);
    assert!(cx.debug_bounds("repository-issue-title-284").is_none());
    page.read_with(cx, |page, _| {
        assert!(page.issues.rows.is_empty() && page.issues.failure.is_some());
        assert!(page.details().is_some());
    });
    assert_eq!(issue_reads(&fixture), [1, 2]);
    *fixture.transport.issue_page_two_status.lock().unwrap() = None;
    click(cx, "repository-issues-retry");
    settle(&page, cx, |page| {
        page.issues.loaded && page.issues.warming.is_none()
    });
    assert!(cx.debug_bounds("repository-issue-title-284").is_some());
}

#[gpui::test]
fn repository_issue_no_store_keeps_the_cursor_but_reloads_the_rows(cx: &mut TestAppContext) {
    let (fixture, page, cx) = normal(cx);
    fixture.switch_scene(crate::repository_modules::fixture::Scene::NumberedIssues);
    *fixture.transport.issue_page_two_no_store.lock().unwrap() = true;
    page.update(cx, |page, cx| page.select_tab(RepositoryTab::Issues, cx));
    settle(&page, cx, |page| {
        page.issues.loaded && page.issues.warming.is_none()
    });
    assert_eq!(issue_reads(&fixture), [1, 2]);
    page.update(cx, |page, cx| page.go_to_issue_page(2, cx));
    settle(&page, cx, |page| {
        page.issues.history.current() == 2 && !page.issues.busy()
    });
    page.update(cx, |page, cx| {
        page.select_tab(RepositoryTab::Code, cx);
        assert!(page.issues.history.range().is_empty());
        let cursor = page.issues.positions[&2].clone();
        page.select_tab(RepositoryTab::Issues, cx);
        assert_eq!(
            page.issues.request.as_ref().unwrap().cursor.as_ref(),
            Some(&cursor)
        );
    });
    settle(&page, cx, |page| {
        page.issues.history.current() == 2 && !page.issues.busy()
    });
    assert_eq!(
        issue_reads(&fixture)
            .into_iter()
            .filter(|page| *page == 2)
            .count(),
        3
    );
    page.update(cx, |page, cx| page.go_to_issue_page(1, cx));
    settle(&page, cx, |page| page.issues.warming.is_none());
    let count = issue_reads(&fixture)
        .into_iter()
        .filter(|page| *page == 2)
        .count();
    assert!(page.read_with(cx, |page, _| page.issues.history.is_expired(2)));
    let release = fixture.transport.hold_numbered_issue_page(2);
    click(cx, "pager-page-2");
    settle(&page, cx, |page| {
        page.issues.busy() && page.issues.history.current() == 1
    });
    release.send(()).unwrap();
    settle(&page, cx, |page| {
        page.issues.history.current() == 2 && !page.issues.busy()
    });
    assert_eq!(
        issue_reads(&fixture)
            .into_iter()
            .filter(|page| *page == 2)
            .count(),
        count + 1
    );
}

#[gpui::test]
fn online_issues_reopens_an_active_only_page_after_next_fails(cx: &mut TestAppContext) {
    let (fixture, page, cx) = normal(cx);
    fixture.switch_scene(crate::repository_modules::fixture::Scene::NumberedIssueJumpFailure);
    *fixture.transport.issue_page_two_no_store.lock().unwrap() = true;
    let (release, held) = tokio::sync::oneshot::channel();
    *fixture.transport.issue_retry_reply.lock().unwrap() = Some(held);
    page.update(cx, |page, cx| page.select_tab(RepositoryTab::Issues, cx));
    settle(&page, cx, |page| {
        page.issues.loaded && page.issues.warming.is_none()
    });
    page.update(cx, |page, cx| page.go_to_issue_page(2, cx));
    settle(&page, cx, |page| {
        page.issues.history.current() == 2 && page.issues.warming.is_some()
    });
    page.update(cx, |page, cx| page.go_to_issue_page(3, cx));
    release.send(()).unwrap();
    settle(&page, cx, |page| {
        !page.issues.busy()
            && page
                .issues
                .failure
                .as_ref()
                .is_some_and(|(target, _)| *target == 3)
    });
    page.update(cx, |page, cx| {
        page.select_tab(RepositoryTab::Code, cx);
        page.select_tab(RepositoryTab::Issues, cx);
        assert_eq!(page.issues.request.as_ref().unwrap().target, 2);
    });
    settle(&page, cx, |page| {
        page.issues.history.current() == 2 && !page.issues.busy() && page.issues.failure.is_none()
    });
    assert!(cx.debug_bounds("repository-issue-title-224").is_some());
}

#[gpui::test]
fn offline_issue_selection_uses_the_other_verified_address_after_a_cache_miss(
    cx: &mut TestAppContext,
) {
    offline_issue_selection_uses_the_other_verified_address(cx, false);
}

#[gpui::test]
fn offline_issue_selection_uses_the_other_verified_address_after_a_count_change(
    cx: &mut TestAppContext,
) {
    offline_issue_selection_uses_the_other_verified_address(cx, true);
}

fn offline_issue_selection_uses_the_other_verified_address(
    cx: &mut TestAppContext,
    stale_forward: bool,
) {
    use crate::storage::cache::{CacheConfig, CacheStore};

    let (fixture, page, cx) = normal(cx);
    fixture.switch_scene(crate::repository_modules::fixture::Scene::NumberedIssues);
    *fixture.transport.numbered_issue_total.lock().unwrap() = Some(112);
    let (session, repository) = page.read_with(cx, |page, _| {
        (
            page.services.accounts.page_session().unwrap(),
            page.details().unwrap().identity.clone(),
        )
    });
    let directory = tempfile::tempdir().unwrap();
    let config = CacheConfig::at(directory.path().to_path_buf());
    let store = CacheStore::open(config.clone()).unwrap();
    let account = session.context().auth().account.clone();
    let scope = store.saved_account(account.clone()).unwrap();
    let cached = CachedPageReadSession::new(session.clone(), store.clone(), scope).unwrap();
    let generation = new_collection_generation();
    let filter = IssueFilter::Open;
    let cancel = CancellationToken::default();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let (forward, backward) = runtime.block_on(async {
        let first = cached
            .repository_issues_online(&repository, filter, None, generation, None, cancel.clone())
            .await
            .unwrap();
        let second = cached
            .repository_issues_online(
                &repository,
                filter,
                first.next.as_ref(),
                generation,
                first.total_count,
                cancel.clone(),
            )
            .await
            .unwrap();
        let last = cached
            .repository_issues_online(
                &repository,
                filter,
                first.tail.as_ref(),
                generation,
                first.total_count,
                cancel.clone(),
            )
            .await
            .unwrap();
        let forward = second.next.unwrap();
        let backward = last.previous.unwrap();
        assert_eq!(forward.page(), 3);
        assert_eq!(backward.page(), 3);
        assert_ne!(forward, backward);
        if stale_forward {
            *fixture.transport.issue_page_three_count.lock().unwrap() = Some(113);
            cached
                .repository_issues_online(
                    &repository,
                    filter,
                    Some(&forward),
                    generation,
                    None,
                    cancel.clone(),
                )
                .await
                .unwrap();
            *fixture.transport.issue_page_three_count.lock().unwrap() = None;
        }
        cached
            .repository_issues_online(
                &repository,
                filter,
                Some(&backward),
                generation,
                first.total_count,
                cancel.clone(),
            )
            .await
            .unwrap();
        (forward, backward)
    });
    drop(cached);
    drop(store);
    let store = CacheStore::open(config).unwrap();
    let scope = store.saved_account(account).unwrap();
    let cached = CachedPageReadSession::new(session, store.clone(), scope.clone()).unwrap();
    runtime.block_on(async {
        let forward_reply = cached
            .repository_issues_cached_page(
                &repository,
                filter,
                &forward,
                generation,
                Some(112),
                cancel.clone(),
            )
            .await;
        if stale_forward {
            assert!(issue_count_error(&forward_reply.unwrap_err()));
        } else {
            assert!(forward_reply.unwrap().is_none());
        }
        assert!(
            cached
                .repository_issues_cached_page(
                    &repository,
                    filter,
                    &backward,
                    generation,
                    Some(112),
                    cancel
                )
                .await
                .unwrap()
                .is_some()
        );
    });
    *fixture.transport.issue_page_one_status.lock().unwrap() = Some(503);
    page.update(cx, |page, cx| {
        page.cache_binding = Some(crate::data::AccountCache::from_parts_for_test(store, scope));
        page.select_tab(RepositoryTab::Issues, cx);
    });
    settle(&page, cx, |page| {
        page.issues.historical && !page.issues.busy()
    });
    click(cx, "pager-page-4");
    settle(&page, cx, |page| {
        page.issues.history.current() == 4 && !page.issues.busy()
    });
    page.read_with(cx, |page, _| {
        assert!(!page.issues.history.contains(3));
        assert_eq!(page.issues.position_for(3).as_ref(), Some(&forward));
        assert_eq!(page.issues.alternate_positions.get(&3), Some(&backward));
        assert!(page.issues.prefetch.get(3).is_none() && page.issues.warming.is_none());
    });
    let requests_before_click = issue_reads(&fixture);
    click(cx, "pager-page-3");
    settle(&page, cx, |page| {
        page.issues.history.current() == 3 && !page.issues.busy()
    });
    assert!(cx.debug_bounds("repository-issue-title-104").is_some());
    assert_eq!(issue_reads(&fixture), requests_before_click);
}

#[gpui::test]
fn cached_issue_tail_exposes_each_verified_backward_destination(cx: &mut TestAppContext) {
    use crate::storage::cache::{CacheConfig, CacheStore};

    let (fixture, page, cx) = normal(cx);
    fixture.switch_scene(crate::repository_modules::fixture::Scene::NumberedIssues);
    *fixture.transport.numbered_issue_total.lock().unwrap() = Some(172);
    let (session, repository) = page.read_with(cx, |page, _| {
        (
            page.services.accounts.page_session().unwrap(),
            page.details().unwrap().identity.clone(),
        )
    });
    let directory = tempfile::tempdir().unwrap();
    let store = CacheStore::open(CacheConfig::at(directory.path().to_path_buf())).unwrap();
    let scope = store
        .saved_account(session.context().auth().account.clone())
        .unwrap();
    let cached = CachedPageReadSession::new(session, store.clone(), scope.clone()).unwrap();
    let generation = new_collection_generation();
    let filter = IssueFilter::Open;
    let cancel = CancellationToken::default();
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let first = cached
                .repository_issues_online(
                    &repository,
                    filter,
                    None,
                    generation,
                    None,
                    cancel.clone(),
                )
                .await
                .unwrap();
            let mut previous = first.tail;
            for number in (4..=6).rev() {
                let cursor = previous.take().unwrap();
                assert_eq!(cursor.page(), number);
                previous = cached
                    .repository_issues_online(
                        &repository,
                        filter,
                        Some(&cursor),
                        generation,
                        first.total_count,
                        cancel.clone(),
                    )
                    .await
                    .unwrap()
                    .previous;
            }
        });
    *fixture.transport.issue_page_one_status.lock().unwrap() = Some(503);
    page.update(cx, |page, cx| {
        page.cache_binding = Some(crate::data::AccountCache::from_parts_for_test(store, scope));
        page.select_tab(RepositoryTab::Issues, cx);
    });
    cx.simulate_resize(gpui::size(gpui::px(840.0), gpui::px(620.0)));
    settle(&page, cx, |page| {
        page.issues.historical && !page.issues.busy()
    });
    let online_reads = issue_reads(&fixture);
    assert!(cx.debug_bounds("pager-page-4").is_none());
    click(cx, "pager-page-6");
    settle(&page, cx, |page| {
        page.issues.history.current() == 6 && !page.issues.busy()
    });
    click(cx, "pager-page-5");
    settle(&page, cx, |page| {
        page.issues.history.current() == 5 && !page.issues.busy()
    });
    assert!(cx.debug_bounds("pager-page-4").is_some());
    click(cx, "pager-previous");
    settle(&page, cx, |page| {
        page.issues.history.current() == 4 && !page.issues.busy()
    });
    assert!(cx.debug_bounds("repository-issue-title-164").is_some());
    assert_eq!(issue_reads(&fixture), online_reads);
}

#[gpui::test]
fn issue_seek_reaches_unvisited_page_eight_and_keeps_the_original_rows_until_it_arrives(
    cx: &mut TestAppContext,
) {
    let (fixture, page, cx) = normal(cx);
    fixture.switch_scene(crate::repository_modules::fixture::Scene::SixteenIssuePages);
    page.update(cx, |page, cx| page.select_tab(RepositoryTab::Issues, cx));
    settle(&page, cx, |page| {
        page.issues.history.current() == 1 && page.issues.warming.is_none()
    });
    assert_eq!(issue_reads(&fixture), [1, 2, 3, 4]);
    let original = page.read_with(cx, |page, _| {
        assert_eq!(page.issues.last_page(), Some(16));
        page.issues.history.range()
    });
    page.update(cx, |page, cx| {
        page.go_to_issue_page(8, cx);
        let request = page.issues.request.as_ref().expect("explicit seek started");
        assert_eq!((request.page, request.target), (5, 8));
        assert_eq!(page.issues.history.range(), original);
    });
    settle(&page, cx, |page| {
        if page.issues.history.current() == 1 {
            assert_eq!(page.issues.history.range(), original);
            assert_eq!(page.issues.history.len(), 1);
            assert!(page.issues.seeking());
        }
        page.issues.history.current() == 8 && page.issues.warming.is_none()
    });
    assert!(cx.debug_bounds("repository-issue-title-504").is_some());
    assert_eq!(issue_reads(&fixture), [1, 2, 3, 4, 5, 6, 7, 8, 9, 10]);
    let pending = page.update(cx, |page, cx| {
        page.go_to_issue_page(12, cx);
        let request = page.issues.request.as_mut().unwrap();
        assert_eq!((request.page, request.target), (11, 12));
        let (send, receive) = mpsc::channel();
        request.network = receive;
        page.go_to_issue_page(8, cx);
        assert!(!page.issues.busy());
        send
    });
    assert!(
        pending
            .send(Err(PageCacheError::Read(GitHubError::Cancelled.into())))
            .is_err()
    );
    assert_eq!(
        page.read_with(cx, |page, _| page.issues.history.current()),
        8
    );
}

#[gpui::test]
fn numbered_pager_seeks_to_an_unvisited_middle_repository_issue_page(cx: &mut TestAppContext) {
    let (fixture, page, cx) = normal(cx);
    cx.simulate_resize(gpui::size(gpui::px(720.0), gpui::px(620.0)));
    fixture.switch_scene(crate::repository_modules::fixture::Scene::SixteenIssuePages);
    let release_neighbor = fixture.transport.hold_numbered_issue_page(2);
    let release_destination = fixture.transport.hold_numbered_issue_page(12);
    page.update(cx, |page, cx| page.select_tab(RepositoryTab::Issues, cx));
    settle(&page, cx, |page| {
        page.issues.history.current() == 1
            && page
                .issues
                .warming
                .as_ref()
                .is_some_and(|request| request.page == 2)
    });
    assert!(!page.read_with(cx, |page, _| page.issues.busy()));
    for selector in [
        "pager-loading",
        "compact-loading-Loading issues…",
        "compact-loading-Loading issue page 2…",
        "compact-loading-Looking up issue page 2…",
    ] {
        assert!(
            cx.debug_bounds(selector).is_none(),
            "unexpected background spinner {selector}"
        );
    }
    let original = cx.debug_bounds("repository-issue-title-924").unwrap();
    release_neighbor.send(()).unwrap();
    settle(&page, cx, |page| page.issues.warming.is_none());
    assert_eq!(issue_reads(&fixture), [1, 2, 3, 4]);
    assert!(!page.read_with(cx, |page, _| page.issues.history.contains(12)));
    assert!(cx.debug_bounds("pager-page-12").is_none());
    click(cx, "pager-gap-after");
    frames(cx);
    cx.simulate_keystrokes("end up up up");
    frames(cx);
    let menu = cx
        .debug_bounds("pager-gap-menu")
        .expect("open numbered gap");
    let number = cx
        .debug_bounds("pager-menu-page-12")
        .expect("unvisited page 12");
    assert!(menu.contains(&number.center()));
    let menu_focus = cx
        .update(|window, cx| window.focused(cx))
        .expect("menu holds focus");
    click(cx, "pager-menu-page-12");
    settle(&page, cx, |page| {
        page.issues
            .request
            .as_ref()
            .is_some_and(|request| request.page == 12)
    });
    page.read_with(cx, |page, _| {
        assert_eq!(page.issues.history.current(), 1);
        assert!(!page.issues.history.contains(12));
        assert_eq!(page.issues.request.as_ref().unwrap().target, 12);
        assert!(page.issues.warming.is_none());
    });
    assert_eq!(
        cx.debug_bounds("repository-issue-title-924"),
        Some(original)
    );
    assert!(cx.debug_bounds("repository-issue-title-264").is_none());
    assert!(
        cx.debug_bounds("compact-loading-Loading issue page 12…")
            .is_some()
    );
    assert!(cx.debug_bounds("pager-loading").is_none());
    assert!(cx.debug_bounds("pager-gap-menu").is_none());
    let pager_focus = cx
        .update(|window, cx| window.focused(cx))
        .expect("pager regains focus");
    assert_ne!(pager_focus, menu_focus);
    release_destination.send(()).unwrap();
    settle(&page, cx, |page| {
        page.issues.history.current() == 12 && !page.issues.busy() && page.issues.warming.is_none()
    });
    assert!(cx.debug_bounds("repository-issue-title-264").is_some());
    assert!(cx.debug_bounds("repository-issue-title-924").is_none());
    assert!(
        cx.debug_bounds("compact-loading-Loading issue page 12…")
            .is_none()
    );
    assert!(cx.update(|window, _| pager_focus.is_focused(window)));
    assert_eq!(
        issue_reads(&fixture)
            .iter()
            .filter(|&&page| page == 12)
            .count(),
        1
    );
    assert!(cx.debug_bounds("pager-loading").is_none());
    assert!(cx.debug_bounds("pager-gap-menu").is_none());
}

#[gpui::test]
fn distant_issue_gap_target_starts_an_opaque_seek_and_can_be_replaced(cx: &mut TestAppContext) {
    let (fixture, page, cx) = normal(cx);
    cx.simulate_resize(gpui::size(gpui::px(720.0), gpui::px(620.0)));
    fixture.switch_scene(crate::repository_modules::fixture::Scene::LargeIssueList);
    let held_cursor = fixture.transport.hold_numbered_issue_page(5);
    page.update(cx, |page, cx| page.select_tab(RepositoryTab::Issues, cx));
    settle(&page, cx, |page| {
        page.issues.history.current() == 1 && page.issues.warming.is_none()
    });
    assert_eq!(issue_reads(&fixture), [1, 2, 3, 4]);
    click(cx, "pager-gap-after");
    frames(cx);
    cx.simulate_keystrokes("end");
    frames(cx);
    let menu = cx.debug_bounds("pager-gap-menu").unwrap();
    let last_hidden = cx.debug_bounds("pager-menu-page-666").unwrap();
    let scroll = last_hidden.size.height * 366.0 + menu.center().y - last_hidden.center().y;
    cx.simulate_event(gpui::ScrollEvent {
        position: menu.center(),
        delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.0), scroll)),
        ..Default::default()
    });
    frames(cx);
    let target = cx.debug_bounds("pager-menu-page-300").unwrap();
    assert!(menu.contains(&target.center()));
    click(cx, "pager-menu-page-300");
    settle(&page, cx, |page| {
        page.issues.seeking() && issue_reads(&fixture).ends_with(&[5])
    });
    assert!(
        cx.debug_bounds("compact-loading-Looking up issue page 300…")
            .is_some()
    );
    page.read_with(cx, |page, _| {
        assert_eq!(page.issues.history.current(), 1);
        let request = page.issues.request.as_ref().unwrap();
        assert_eq!((request.page, request.target), (5, 300));
        assert_eq!(
            request.cursor.as_ref(),
            page.issues.position_for(5).as_ref()
        );
    });
    click(cx, "pager-page-2");
    drop(held_cursor);
    settle(&page, cx, |page| {
        page.issues.history.current() == 2 && !page.issues.busy()
    });
    assert!(
        cx.debug_bounds("compact-loading-Looking up issue page 300…")
            .is_none()
    );
    assert_eq!(issue_reads(&fixture), [1, 2, 3, 4, 5]);
}

#[gpui::test]
fn numbered_pager_keeps_the_coverage_warning_visible_in_a_narrow_repository_list(
    cx: &mut TestAppContext,
) {
    let (fixture, page, cx) = normal(cx);
    fixture.switch_scene(crate::repository_modules::fixture::Scene::NumberedIssues);
    page.update(cx, |page, cx| page.select_tab(RepositoryTab::Issues, cx));
    settle(&page, cx, |page| {
        page.issues.history.current() == 1 && !page.issues.busy()
    });
    page.update(cx, |page, cx| {
        page.issues.partial = true;
        cx.notify();
    });
    for width in [960.0, 320.0] {
        cx.simulate_resize(gpui::size(gpui::px(width), gpui::px(620.0)));
        frames(cx);
        let body = cx.debug_bounds("repository-issues").unwrap();
        let warning = cx.debug_bounds("repository-issues-coverage").unwrap();
        assert!(warning.left() >= body.left() && warning.right() <= body.right());
        assert!(cx.debug_bounds("repository-issues-retry").is_none());
    }
}

#[gpui::test]
fn a_failed_issue_prefetch_leaves_the_active_list_and_reuses_its_intermediate_cursor(
    cx: &mut TestAppContext,
) {
    let (fixture, page, cx) = normal(cx);
    fixture.switch_scene(crate::repository_modules::fixture::Scene::NumberedIssueJumpFailure);
    page.update(cx, |page, cx| page.select_tab(RepositoryTab::Issues, cx));
    settle(&page, cx, |page| {
        page.issues.history.current() == 1 && !page.issues.busy() && page.issues.warming.is_none()
    });
    assert_eq!(issue_reads(&fixture), [1, 2, 3]);
    assert!(cx.debug_bounds("repository-issue-title-284").is_some());
    assert!(cx.debug_bounds("repository-issues-retry").is_none());
    // Selecting the failed neighbor reuses the cursor from page two and retries page three.
    click(cx, "pager-page-3");
    settle(&page, cx, |page| {
        page.issues.history.current() == 3 && !page.issues.busy() && page.issues.warming.is_none()
    });
    assert!(cx.debug_bounds("repository-issue-title-164").is_some());
    assert_eq!(issue_reads(&fixture), [1, 2, 3, 3, 4, 5]);
}

#[gpui::test]
fn issue_count_change_rejects_ready_and_pending_neighbors_identically(cx: &mut TestAppContext) {
    for ready in [false, true] {
        let (fixture, page, cx) = normal(cx);
        fixture.switch_scene(crate::repository_modules::fixture::Scene::NumberedIssues);
        *fixture.transport.issue_page_three_count.lock().unwrap() = Some(112);
        page.update(cx, |page, cx| page.select_tab(RepositoryTab::Issues, cx));
        if ready {
            settle(&page, cx, |page| page.issues.prefetch.get(3).is_some());
        } else {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while !page.update(cx, |page, cx| {
                page.drain_issues(cx);
                page.issues
                    .warming
                    .as_ref()
                    .is_some_and(|request| request.page == 3)
            }) {
                assert!(
                    std::time::Instant::now() < deadline,
                    "page three did not start"
                );
                std::thread::yield_now();
            }
        }
        page.update(cx, |page, cx| {
            assert_eq!(page.issues.total_count, Some(142));
            assert!(page.issues.failure.is_none());
            assert!(!page.issues.busy());
            page.go_to_issue_page(3, cx);
            assert_eq!(page.issues.busy(), !ready);
            assert_eq!(page.issues.history.current(), 1);
        });
        settle(&page, cx, |page| {
            page.issues.failure.is_some() && !page.issues.busy()
        });
        page.read_with(cx, |page, _| {
            assert_eq!(page.issues.last_page(), None);
            assert_eq!(page.issues.total_count, Some(142));
            assert_eq!(page.issues.history.current(), 1);
            assert_eq!(page.issues.failure.as_ref().unwrap().0, 1);
        });
        assert_eq!(issue_reads(&fixture), [1, 2, 3]);
    }
}

#[gpui::test]
fn issue_prefetch_resumes_after_the_in_page_commit_history_returns(cx: &mut TestAppContext) {
    let (fixture, page, cx) = normal(cx);
    fixture.switch_scene(crate::repository_modules::fixture::Scene::NumberedIssues);
    page.update(cx, |page, cx| page.select_tab(RepositoryTab::Issues, cx));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !page.update(cx, |page, cx| {
        page.drain_issues(cx);
        if page.issues.history.current() != 1 {
            return false;
        }
        assert!(page.issues.warming.is_some());
        page.open_commit_history(cx);
        assert!(page.issues.warming.is_none());
        page.history.open
    }) {
        assert!(
            std::time::Instant::now() < deadline,
            "issue list did not open"
        );
        std::thread::yield_now();
    }
    frames(cx);
    click(cx, "commit-history-back");
    settle(&page, cx, |page| page.issues.prefetch.get(4).is_some());
    assert!(page.read_with(cx, |page, _| !page.history.open
        && page.issues.history.current() == 1));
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
        page.issues.history.current() == 1 && !page.issues.busy() && page.issues.warming.is_none()
    });
    // Hold the response until the new page-three read belongs to the foreground.
    fixture.switch_scene(crate::repository_modules::fixture::Scene::IssuePageFailure);
    let (release, hold) = tokio::sync::oneshot::channel();
    *fixture.transport.issue_retry_reply.lock().unwrap() = Some(hold);
    page.update(cx, |page, cx| {
        page.go_to_issue_page(2, cx);
        assert_eq!(page.issues.history.current(), 2);
        assert!(!page.issues.busy());
        assert!(page.issues.warming.is_some());
        page.go_to_issue_page(3, cx);
        assert!(page.issues.busy());
        assert!(page.issues.warming.is_none());
    });
    release.send(()).unwrap();
    settle(&page, cx, |page| {
        page.issues.failure.is_some() && !page.issues.busy()
    });
    assert!(cx.debug_bounds("repository-issue-title-69").is_some());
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
    assert_eq!(fixture.transport.count("RepositoryIssueList"), 2);
}

#[gpui::test]
fn repository_issue_cache_paints_while_refresh_is_in_flight_and_survives_failure(
    cx: &mut TestAppContext,
) {
    let (fixture, page, cx) = normal(cx);
    page.update(cx, |page, cx| page.select_tab(RepositoryTab::Issues, cx));
    settle(&page, cx, |page| {
        page.issues.history.current() == 1 && !page.issues.busy() && page.issues.warming.is_none()
    });
    let reads_before_verification = fixture.transport.count("RepositoryIssueList");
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
            reusable: true,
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
        cx.debug_bounds("repository-issues-coverage").is_none(),
        "a running read does not report prefix coverage"
    );
    assert!(cx.debug_bounds("pager-loading").is_none());
    assert!(page.read_with(cx, |page, _| page.issues.busy() && page.issues.historical));
    settle(&page, cx, |_| {
        fixture.transport.count("RepositoryIssueList") == reads_before_verification + 1
    });
    online
        .send(Err(PageCacheError::Read(
            GitHubError::Timeout { seconds: 1 }.into(),
        )))
        .unwrap();
    page.update(cx, |page, cx| page.drain_issues(cx));
    frames(cx);
    assert!(cx.debug_bounds("repository-issue-title-42").is_some());
    assert!(cx.debug_bounds("pager-loading").is_none());
    assert!(cx.debug_bounds("compact-loading-Loading issues…").is_none());
    assert!(page.read_with(cx, |page, _| !page.issues.busy()
        && page.issues.failure.is_some()));
    assert!(
        cx.debug_bounds("repository-issues-coverage").is_some(),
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
        page.issues.rows.len() == 30 && !page.issues.busy() && page.issues.warming.is_none()
    });
    assert_eq!(fixture.transport.count("RepositoryIssueList"), reads + 2);
    assert!(cx.debug_bounds("repository-issues-cached").is_none());
    assert!(cx.debug_bounds("repository-issues-retry").is_none());
    assert!(cx.debug_bounds("repository-issues-coverage").is_none());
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
