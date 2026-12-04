//! Page-level tests for the repository Pull requests tab.
//!
//! These drive the real `RepositoryPage` over the shared repository fixture: the same
//! transport the Issues tab and the preview use. They cover the product promises that
//! only exist once the tab is mounted — filter switch, continuation, retry without losing
//! page one, a confirmed empty list, opening the row as a typed action with the verified
//! identity, and returning to the retained list.

use super::*;
use crate::domain::repository_pulls::PullFilter;
use crate::ui::repository::tests::{Fixture, frames, normal, settle};
use crate::ui::work_item_row::{Glyph, WORK_ITEM_ROW_HEIGHT};
use gpui::{Modifiers, TestAppContext};
use std::cell::RefCell;
use std::rc::Rc;

fn open_tab(page: &gpui::Entity<RepositoryPage>, cx: &mut gpui::VisualTestContext) {
    page.update(cx, |page, cx| {
        page.select_tab(super::super::RepositoryTab::PullRequests, cx)
    });
}

fn row_count(page: &gpui::Entity<RepositoryPage>, cx: &mut gpui::VisualTestContext) -> usize {
    page.read_with(cx, |page, _| {
        page.pulls_model().map_or(0, |model| model.rows().len())
    })
}

#[gpui::test]
fn the_open_tab_lists_pages_and_reports_a_typed_open_action_with_the_verified_identity(
    cx: &mut TestAppContext,
) {
    let (fixture, page, cx) = normal(cx);
    let actions = Rc::new(RefCell::new(Vec::new()));
    page.update(cx, |page, _| {
        let actions = actions.clone();
        page.on_action(Rc::new(move |action, _, _| {
            actions.borrow_mut().push(action)
        }));
    });
    open_tab(&page, cx);
    settle(&page, cx, |page| {
        page.pulls_model().is_some_and(|model| model.loaded())
            && !page.pulls.busy()
            && page.pulls.warming.is_none()
    });
    // Page one is two open pull requests, the first of them non-draft.
    assert_eq!(row_count(&page, cx), 2);
    let states: Vec<_> = page.read_with(cx, |page, _| {
        page.pulls_model()
            .unwrap()
            .rows()
            .iter()
            .map(|row| row.state)
            .collect()
    });
    assert_eq!(
        states,
        vec![
            crate::domain::repository_pulls::PullState::Open,
            crate::domain::repository_pulls::PullState::Draft,
        ]
    );
    assert!(cx.debug_bounds("repository-pull-12").is_some());
    assert!(cx.debug_bounds("repository-pull-11").is_some());
    // A visible continuation offers "Load more" instead of claiming the list ended.
    assert!(cx.debug_bounds("pager-next").is_some());
    assert_eq!(fixture.transport.count("/pulls?"), 2);
    assert!(!page.read_with(cx, |page, _| page.pulls.busy()));
    assert!(cx.debug_bounds("repository-pull-12-comments").is_some());

    for selector in [
        "repository-pull-title-12",
        "repository-pull-icon-12",
        "repository-pull-number-12",
    ] {
        let target = cx.debug_bounds(selector).expect(selector);
        cx.simulate_click(target.center(), Modifiers::none());
        assert!(
            matches!(actions.borrow().as_slice(), [PageAction::OpenPullRequest { locator, number: 12, .. }] if locator.owner() == "octo" && locator.name() == "ledger")
        );
        actions.borrow_mut().clear();
    }
    let author = cx.debug_bounds("repository-pull-12-author").unwrap();
    cx.simulate_click(author.center(), Modifiers::none());
    assert!(
        matches!(actions.borrow().as_slice(), [PageAction::OpenWorkItemAuthor { login, .. }] if login == "octo")
    );
    actions.borrow_mut().clear();
    let row = cx.debug_bounds("repository-pull-12").unwrap();
    cx.simulate_click(
        gpui::point(row.right() - gpui::px(20.0), row.center().y),
        Modifiers::none(),
    );
    cx.simulate_keystrokes("enter");
    assert!(matches!(
        actions.borrow().as_slice(),
        [
            PageAction::OpenPullRequest { number: 12, .. },
            PageAction::OpenPullRequest { number: 12, .. }
        ]
    ));
}

#[gpui::test]
fn a_failed_continuation_keeps_page_one_and_retry_continues_from_its_own_cursor(
    cx: &mut TestAppContext,
) {
    let (fixture, page, cx) = normal(cx);
    fixture.switch_scene(crate::repository_modules::fixture::Scene::PullPageFailure);
    open_tab(&page, cx);
    settle(&page, cx, |page| {
        page.pulls_model().is_some_and(|model| model.loaded())
            && !page.pulls.busy()
            && page.pulls.warming.is_none()
    });
    assert_eq!(row_count(&page, cx), 2);
    assert_eq!(fixture.transport.count("/pulls?"), 2);
    assert!(cx.debug_bounds("repository-pulls-retry").is_none());

    // The unsolicited failure was quiet. Rearm it to exercise an explicit failure and retry.
    fixture.switch_scene(crate::repository_modules::fixture::Scene::PullPageFailure);
    page.update(cx, |page, cx| page.request_pulls(false, cx));
    settle(&page, cx, |page| {
        page.pulls_model()
            .is_some_and(|model| model.error().is_some())
            && !page.pulls.busy()
    });
    // The rows already read are still there and the tab says why the page failed.
    assert_eq!(row_count(&page, cx), 2);
    let failed = page.read_with(cx, |page, _| page.pulls_failed());
    assert!(failed.as_ref().is_some_and(|(first, _)| !*first));
    let retry = cx.debug_bounds("repository-pulls-retry").unwrap();
    assert!(cx.debug_bounds("repository-pulls-cached").is_none());
    assert!(cx.debug_bounds("repository-pull-12").is_some());

    // Retry continues the same page rather than restarting the list.
    cx.simulate_click(retry.center(), gpui::Modifiers::none());
    settle(&page, cx, |page| {
        page.pulls_model()
            .is_some_and(|model| model.rows().len() == 3 && model.error().is_none())
            && !page.pulls.busy()
    });
    assert_eq!(row_count(&page, cx), 3);
    // The explicit request and Retry both read page two.
    assert_eq!(fixture.transport.count("/pulls?"), 2);
    assert!(cx.debug_bounds("repository-pulls-retry").is_none());
}

#[gpui::test]
fn a_pull_prefetch_denial_retires_visible_rows_and_retries_from_page_one(cx: &mut TestAppContext) {
    let (fixture, page, cx) = normal(cx);
    *fixture.transport.pull_page_two_status.lock().unwrap() = Some(403);
    open_tab(&page, cx);
    settle(&page, cx, |page| {
        page.pulls_failed().is_some() && !page.pulls.busy()
    });
    assert_eq!(fixture.transport.count("/pulls?"), 2);
    assert_eq!(row_count(&page, cx), 0);
    assert!(cx.debug_bounds("repository-pull-title-12").is_none());
    assert!(page.read_with(cx, |page, _| page.pulls_failed().unwrap().0));
}

#[gpui::test]
fn cancelled_online_pull_refusal_retires_visible_rows_and_retry_uses_a_fresh_context(
    cx: &mut TestAppContext,
) {
    let (fixture, page, cx) = normal(cx);
    let (entered, reading) = mpsc::channel();
    let (release, held) = mpsc::channel();
    *fixture.transport.pull_page_two_status.lock().unwrap() = Some(401);
    *fixture.transport.list_refusal_gate.lock().unwrap() = Some((entered, held));
    open_tab(&page, cx);
    settle(&page, cx, |page| {
        page.pulls_model().is_some_and(|model| model.loaded()) && page.pulls.warming.is_some()
    });
    assert!(cx.debug_bounds("repository-pull-title-12").is_some());
    reading
        .recv_timeout(std::time::Duration::from_secs(5))
        .unwrap();
    let (read_context, result) = page.update(cx, |page, cx| {
        assert!(page.cache_binding.is_none());
        let context = page.pulls_model().unwrap().context().clone();
        let result = page.pulls.warming.as_mut().unwrap().results.take().unwrap();
        page.select_tab(RepositoryTab::Code, cx);
        assert!(page.pulls.warming.is_none());
        (context, result)
    });
    release.send(()).unwrap();
    assert!(matches!(
        result
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap(),
        Err(PullListError::Read(RepositoryError::GitHub(
            GitHubError::Cancelled
        )))
    ));
    assert!(!page.read_with(cx, |page, _| {
        page.services
            .accounts
            .repo_service()
            .can_publish_repository_list(&read_context)
    }));

    let opened = Rc::new(RefCell::new(Vec::new()));
    page.update_in(cx, |page, window, cx| {
        let opened = opened.clone();
        page.on_action(Rc::new(move |action, _, _| {
            opened.borrow_mut().push(action)
        }));
        page.select_tab(RepositoryTab::PullRequests, cx);
        page.open_pull(PullFilter::Open, 12, window, cx);
    });
    assert!(opened.borrow().is_empty());
    frames(cx);
    assert!(cx.debug_bounds("repository-pull-title-12").is_none());
    assert_eq!(row_count(&page, cx), 0);
    assert_eq!(fixture.transport.count("/pulls?"), 2);

    *fixture.transport.pull_page_two_status.lock().unwrap() = None;
    let retry = cx.debug_bounds("repository-pulls-retry").unwrap();
    cx.simulate_click(retry.center(), Modifiers::none());
    settle(&page, cx, |page| {
        page.pulls_model().is_some_and(|model| model.loaded()) && page.pulls.warming.is_none()
    });
    assert!(cx.debug_bounds("repository-pull-title-12").is_some());
    assert_eq!(fixture.transport.count("/pulls?"), 4);
}

fn hold_pull_page_with_comment_refusal(fixture: &Fixture) -> tokio::sync::oneshot::Sender<()> {
    *fixture.transport.pull_comments_refusal.lock().unwrap() = Some(10);
    *fixture.transport.pull_page_three_status.lock().unwrap() = Some(200);
    let (release, held) = tokio::sync::oneshot::channel();
    *fixture.transport.pull_page_hold.lock().unwrap() = Some((2, held));
    release
}

fn receive_pull_success_after_refusal(
    release: tokio::sync::oneshot::Sender<()>,
    result: Receiver<PullReadReply>,
) -> PullPageRead {
    release.send(()).unwrap();
    let reply = result
        .recv_timeout(std::time::Duration::from_secs(5))
        .unwrap()
        .unwrap();
    assert_eq!(reply.page.page, 2);
    assert_eq!(reply.page.next.as_ref().unwrap().page(), 3);
    reply
}

#[gpui::test]
fn a_pull_success_delivered_after_comment_refusal_cannot_publish_or_start_another_read(
    cx: &mut TestAppContext,
) {
    for promoted in [false, true] {
        let (fixture, page, cx) = normal(cx);
        let release = hold_pull_page_with_comment_refusal(&fixture);
        open_tab(&page, cx);
        settle(&page, cx, |page| {
            page.pulls_model().is_some_and(|model| model.loaded()) && page.pulls.warming.is_some()
        });
        let (mut pending, result) = page.update(cx, |page, cx| {
            assert!(page.pulls_model().unwrap().online_access_current());
            if promoted {
                page.go_to_pull_page(2, cx);
            }
            let mut pending = if promoted {
                page.pulls.request.take()
            } else {
                page.pulls.warming.take()
            }
            .unwrap();
            let result = pending.results.take().unwrap();
            (pending, result)
        });
        let reply = receive_pull_success_after_refusal(release, result);
        page.update(cx, |page, cx| {
            let model = page.pulls_model().unwrap();
            assert!(!model.online_access_current());
            assert_eq!(model.history.current(), 1);
            let read_order = page.pulls.read_order;
            // Deliver after the earlier drain check, with the wire refusal already recorded.
            if let Some(foreground) = &pending.promoted {
                page.apply_pull_page(foreground, Ok(reply), pending.read_order, true, cx);
            } else {
                pending.delivered = Some(Ok(reply));
                page.pulls.warming = Some(pending);
                page.drain_pull_prefetch(cx);
            }
            assert!(page.pulls_model().unwrap().rows().is_empty());
            assert!(page.pulls_failed().unwrap().0);
            assert!(page.pulls.prefetch.get(2).is_none());
            assert!(page.pulls.warming.is_none());
            assert_eq!(page.pulls.read_order, read_order);
        });
        assert_eq!(fixture.transport.count("&page=3"), 0);
    }
}

fn click_previous_pull_frame(
    position: gpui::Point<gpui::Pixels>,
    window: &mut Window,
    cx: &mut gpui::App,
) {
    // Dispatch both events without parking the executor or rendering another frame.
    window.dispatch_event(
        gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
            position,
            modifiers: Modifiers::none(),
            button: gpui::MouseButton::Left,
            click_count: 1,
            first_mouse: false,
        }),
        cx,
    );
    window.dispatch_event(
        gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
            position,
            modifiers: Modifiers::none(),
            button: gpui::MouseButton::Left,
            click_count: 1,
        }),
        cx,
    );
}

#[gpui::test]
fn a_painted_pull_author_link_rechecks_access_before_activating(cx: &mut TestAppContext) {
    let (fixture, page, cx) = normal(cx);
    let actions = Rc::new(RefCell::new(Vec::new()));
    page.update(cx, |page, _| {
        let actions = actions.clone();
        page.on_action(Rc::new(move |action, _, _| {
            actions.borrow_mut().push(action)
        }));
    });
    let release = hold_pull_page_with_comment_refusal(&fixture);
    open_tab(&page, cx);
    settle(&page, cx, |page| {
        page.pulls_model().is_some_and(|model| model.loaded()) && page.pulls.warming.is_some()
    });
    let position = cx
        .debug_bounds("repository-pull-12-author")
        .unwrap()
        .center();
    cx.simulate_click(position, Modifiers::none());
    assert!(
        matches!(actions.borrow().as_slice(), [PageAction::OpenWorkItemAuthor { login, .. }] if login == "octo")
    );
    actions.borrow_mut().clear();
    let result = page.update(cx, |page, _| {
        page.pulls.warming.as_mut().unwrap().results.take().unwrap()
    });
    receive_pull_success_after_refusal(release, result);
    page.read_with(cx, |page, _| {
        let model = page.pulls_model().unwrap();
        assert!(model.verify());
        assert!(!model.online_access_current());
        assert!(model.rows().iter().any(|row| row.number == 12));
    });
    cx.update(|window, cx| click_previous_pull_frame(position, window, cx));
    assert!(actions.borrow().is_empty());
    assert_eq!(row_count(&page, cx), 0);
    assert!(page.read_with(cx, |page, _| page.pulls_failed().unwrap().0));
}

#[gpui::test]
fn previous_frame_pull_links_ignore_history_and_workspace_suspension(cx: &mut TestAppContext) {
    for open_history in [true, false] {
        let (_fixture, page, cx) = normal(cx);
        let actions = Rc::new(RefCell::new(Vec::new()));
        page.update(cx, |page, _| {
            let actions = actions.clone();
            page.on_action(Rc::new(move |action, _, _| {
                actions.borrow_mut().push(action)
            }));
        });
        open_tab(&page, cx);
        settle(&page, cx, |page| {
            page.pulls_model().is_some_and(|model| model.loaded()) && page.pulls.warming.is_none()
        });
        let author = cx
            .debug_bounds("repository-pull-12-author")
            .unwrap()
            .center();
        let title = cx
            .debug_bounds("repository-pull-title-12")
            .unwrap()
            .center();
        cx.update(|window, cx| {
            page.update(cx, |page, cx| {
                if open_history {
                    page.open_commit_history(cx);
                    assert!(page.history.open);
                } else {
                    page.suspend(cx);
                    assert!(page.numbered_prefetch_suspended);
                }
                assert!(page.active);
                assert_eq!(page.tab, RepositoryTab::PullRequests);
                let model = page.pulls_model().unwrap();
                assert!(model.verify() && model.online_access_current());
                assert!(
                    model.rows()[model.history.range()]
                        .iter()
                        .any(|row| row.number == 12)
                );
            });
            click_previous_pull_frame(author, window, cx);
            click_previous_pull_frame(title, window, cx);
        });
        assert!(actions.borrow().is_empty(), "open history: {open_history}");
    }
}

#[gpui::test]
fn a_held_pull_neighbor_stays_owned_after_opening_page_two(cx: &mut TestAppContext) {
    for status in [200, 403, 503] {
        let (fixture, page, cx) = normal(cx);
        let (release, held) = tokio::sync::oneshot::channel();
        *fixture.transport.pull_page_hold.lock().unwrap() = Some((3, held));
        *fixture.transport.pull_page_three_status.lock().unwrap() = Some(status);
        *fixture.transport.pull_page_two_no_store.lock().unwrap() = status == 503;
        open_tab(&page, cx);
        settle(&page, cx, |page| {
            page.pulls_model().is_some_and(|model| model.loaded())
                && if status == 503 {
                    page.pulls.warming.is_none()
                } else {
                    page.pulls.prefetch.get(2).is_some()
                        && page
                            .pulls
                            .warming
                            .as_ref()
                            .is_some_and(|warm| warm.request.page() == 3)
                }
        });
        page.update(cx, |page, cx| page.go_to_pull_page(2, cx));
        settle(&page, cx, |page| {
            page.pulls_model()
                .is_some_and(|model| model.history.current() == 2)
                && page
                    .pulls
                    .warming
                    .as_ref()
                    .is_some_and(|warm| warm.request.page() == 3)
        });
        assert!(!page.read_with(cx, |page, _| page.pulls.busy()));
        if status == 503 {
            page.update(cx, |page, cx| {
                page.go_to_pull_page(3, cx);
                assert!(page.pulls.busy());
                page.select_tab(RepositoryTab::Code, cx);
            });
        }
        release.send(()).unwrap();
        settle(&page, cx, |page| {
            !page.pulls.busy() && page.pulls.warming.is_none()
        });
        assert_eq!(fixture.transport.count("&page=3"), 1);
        match status {
            200 => page.update(cx, |page, cx| {
                assert!(page.pulls.prefetch.get(3).is_some());
                page.go_to_pull_page(3, cx);
                assert!(!page.pulls.busy());
                assert_eq!(page.pulls_model().unwrap().history.current(), 3);
            }),
            403 => {
                assert_eq!(row_count(&page, cx), 0);
                assert!(page.read_with(cx, |page, _| page.pulls_failed().unwrap().0));
                assert!(cx.debug_bounds("repository-pull-title-10").is_none());
            }
            _ => {
                *fixture.transport.pull_page_three_status.lock().unwrap() = None;
                open_tab(&page, cx);
                settle(&page, cx, |page| {
                    page.pulls_model().is_some_and(|model| {
                        model.history.current() == 2
                            && model.error().is_none()
                            && model.history.contains(2)
                    })
                });
                assert!(cx.debug_bounds("repository-pull-title-10").is_some());
            }
        }
    }
}

#[gpui::test]
fn a_current_warmed_pull_reply_expands_the_range_when_selected(cx: &mut TestAppContext) {
    for (promote, next_only) in [(false, false), (true, false), (false, true), (true, true)] {
        let (fixture, page, cx) = normal(cx);
        let (release, held) = tokio::sync::oneshot::channel();
        *fixture.transport.pull_page_hold.lock().unwrap() = Some((2, held));
        *fixture.transport.pull_range_last.lock().unwrap() = Some(2);
        open_tab(&page, cx);
        settle(&page, cx, |page| {
            page.pulls
                .warming
                .as_ref()
                .is_some_and(|warm| warm.request.page() == 2)
        });
        *fixture.transport.pull_range_last.lock().unwrap() = Some(3);
        *fixture.transport.pull_next_only.lock().unwrap() = next_only;
        page.update(cx, |page, cx| {
            if promote {
                page.go_to_pull_page(2, cx);
                assert!(page.pulls.busy());
            }
            let model = page.pulls_model().unwrap();
            assert_eq!(model.history.current(), 1);
            assert_eq!(model.last().unwrap().page(), 2);
        });
        release.send(()).unwrap();
        if !promote {
            settle(&page, cx, |page| page.pulls.prefetch.get(2).is_some());
            page.update(cx, |page, cx| {
                assert_eq!(page.pulls_model().unwrap().last().unwrap().page(), 2);
                assert_eq!(fixture.transport.count("&page=3"), 0);
                page.go_to_pull_page(2, cx);
                assert!(!page.pulls.busy());
            });
        }
        settle(&page, cx, |page| {
            page.pulls_model()
                .is_some_and(|model| model.history.current() == 2)
                && !page.pulls.busy()
        });
        page.read_with(cx, |page, _| {
            let model = page.pulls_model().unwrap();
            assert_eq!(
                model.last().map(PullPageCursor::page),
                (!next_only).then_some(3)
            );
            assert_eq!(model.next().unwrap().page(), 3);
        });
        assert!(cx.debug_bounds("pager-page-3").is_some());
        settle(&page, cx, |page| page.pulls.prefetch.get(3).is_some());
        assert_eq!(fixture.transport.count("&page=2"), 1);
    }
}

#[gpui::test]
fn warmed_pull_rows_use_the_latest_available_pagination_evidence(cx: &mut TestAppContext) {
    for (actual_last, selected, expected_last, expected_next) in
        [(6, 4, Some(6), 5), (4, 2, None, 3)]
    {
        let (fixture, page, cx) = normal(cx);
        *fixture.transport.pull_range_last.lock().unwrap() = Some(5);
        open_tab(&page, cx);
        settle(&page, cx, |page| page.pulls.prefetch.get(4).is_some());
        *fixture.transport.pull_range_last.lock().unwrap() = Some(actual_last);
        page.update(cx, |page, cx| page.go_to_pull_page(5, cx));
        settle(&page, cx, |page| {
            page.pulls_model()
                .is_some_and(|model| model.history.current() == 5)
                && page.pulls.warming.is_none()
        });
        page.update(cx, |page, cx| {
            let model = page.pulls_model().unwrap();
            assert_eq!(model.last().map(PullPageCursor::page), expected_last);
            assert_eq!(model.history.range().is_empty(), expected_last.is_none());
            assert!(page.pulls.prefetch.get(selected).is_some());
            page.go_to_pull_page(selected, cx);
            let model = page.pulls_model().unwrap();
            assert_eq!(model.history.current(), selected);
            assert_eq!(
                model.rows()[model.history.range()][0].number,
                100 + selected as u64
            );
            assert_eq!(model.last().map(PullPageCursor::page), expected_last);
            assert_eq!(model.next().unwrap().page(), expected_next);
            assert!(!page.pulls.busy());
            if expected_last.is_none() {
                assert!(page.pulls.prefetch.get(3).is_some());
                assert!(page.pulls.prefetch.get(4).is_some());
                page.go_to_pull_page(3, cx);
                assert_eq!(page.pulls_model().unwrap().history.current(), 3);
                assert!(!page.pulls.busy());
            }
        });
        assert_eq!(fixture.transport.count(&format!("&page={selected}")), 1);
    }
}

#[gpui::test]
fn same_window_pull_replies_keep_their_read_order_when_selected(cx: &mut TestAppContext) {
    for (initial, older, newer, next_only, [first, second], first_last) in [
        (4, 5, 3, false, [2, 3], Some(5)),
        (4, 5, 3, false, [3, 2], Some(3)),
        (3, 6, 6, true, [2, 3], Some(6)),
        (3, 6, 6, true, [3, 2], None),
    ] {
        let (fixture, page, cx) = normal(cx);
        *fixture.transport.pull_range_last.lock().unwrap() = Some(initial);
        fixture
            .transport
            .pull_range_overrides
            .lock()
            .unwrap()
            .extend([(2, (older, false)), (3, (newer, next_only))]);
        open_tab(&page, cx);
        settle(&page, cx, |page| {
            page.pulls.prefetch.get(2).is_some() && page.pulls.prefetch.get(3).is_some()
        });
        page.update(cx, |page, cx| {
            let last = |page: &RepositoryPage| {
                page.pulls_model().unwrap().last().map(PullPageCursor::page)
            };
            assert_eq!(last(page), Some(initial));
            page.go_to_pull_page(first, cx);
            assert_eq!(last(page), first_last);
            page.go_to_pull_page(second, cx);
            assert_eq!(page.pulls_model().unwrap().history.current(), second);
            assert_eq!(last(page), Some(newer));
            if !next_only {
                assert!(page.pulls.prefetch.get(4).is_none());
                page.go_to_pull_page(4, cx);
                assert_eq!(page.pulls_model().unwrap().history.current(), second);
            }
            assert!(!page.pulls.busy());
        });
        frames(cx);
        assert_eq!(cx.debug_bounds("pager-page-6").is_some(), next_only);
        assert_eq!(fixture.transport.count("&page=2"), 1);
        assert_eq!(fixture.transport.count("&page=3"), 1);
    }
}

#[gpui::test]
fn conflicting_pull_replies_resolve_the_same_range_in_every_selection_order(
    cx: &mut TestAppContext,
) {
    for order in [
        [2, 3, 4],
        [2, 4, 3],
        [3, 2, 4],
        [3, 4, 2],
        [4, 2, 3],
        [4, 3, 2],
    ] {
        let (fixture, page, cx) = normal(cx);
        *fixture.transport.pull_range_last.lock().unwrap() = Some(4);
        fixture
            .transport
            .pull_range_overrides
            .lock()
            .unwrap()
            .extend([(2, (6, false)), (3, (4, false)), (4, (5, true))]);
        open_tab(&page, cx);
        settle(&page, cx, |page| {
            order
                .iter()
                .all(|&number| page.pulls.prefetch.get(number).is_some())
        });
        page.update(cx, |page, cx| {
            for number in order {
                page.go_to_pull_page(number, cx);
                assert_eq!(page.pulls_model().unwrap().history.current(), number);
                assert!(!page.pulls.busy());
                if number == 4 && order[0] == 4 {
                    page.go_to_pull_page(1, cx);
                }
            }
            let model = page.pulls_model().unwrap();
            assert!(model.last().is_none(), "selection order {order:?}");
            assert!(model.verified_end().is_none());
            assert!(model.page_cursor(6).is_none());
            page.go_to_pull_page(4, cx);
            assert_eq!(page.pulls_model().unwrap().next().unwrap().page(), 5);
        });
        frames(cx);
        assert!(cx.debug_bounds("pager-page-5").is_some());
        assert!(cx.debug_bounds("pager-page-6").is_none());
        for number in order {
            assert_eq!(fixture.transport.count(&format!("&page={number}")), 1);
        }
    }
}

#[gpui::test]
fn a_reread_keeps_next_from_an_unvisited_warmed_pull_page(cx: &mut TestAppContext) {
    let (fixture, page, cx) = normal(cx);
    *fixture.transport.pull_range_last.lock().unwrap() = Some(4);
    *fixture.transport.pull_next_only.lock().unwrap() = true;
    *fixture.transport.pull_page_two_no_store.lock().unwrap() = true;
    open_tab(&page, cx);
    settle(&page, cx, |page| {
        page.pulls_model().is_some_and(|model| model.loaded()) && page.pulls.warming.is_none()
    });
    page.update(cx, |page, cx| page.go_to_pull_page(2, cx));
    settle(&page, cx, |page| page.pulls.prefetch.get(4).is_some());
    page.update(cx, |page, cx| page.go_to_pull_page(1, cx));
    settle(&page, cx, |page| page.pulls.warming.is_none());
    let reads = fixture.transport.count("&page=2");
    page.update(cx, |page, cx| page.go_to_pull_page(2, cx));
    settle(&page, cx, |page| {
        page.pulls_model()
            .is_some_and(|model| model.history.current() == 2)
            && !page.pulls.busy()
    });
    assert_eq!(fixture.transport.count("&page=2"), reads + 1);
    page.update(cx, |page, cx| {
        page.go_to_pull_page(3, cx);
        let model = page.pulls_model().unwrap();
        assert!(model.last().is_none());
        assert_eq!(model.next().unwrap().page(), 4);
        assert!(page.pulls.prefetch.get(4).is_some());
        page.go_to_pull_page(4, cx);
        assert_eq!(page.pulls_model().unwrap().history.current(), 4);
        assert!(!page.pulls.busy());
    });
    assert_eq!(fixture.transport.count("&page=3"), 1);
    assert_eq!(fixture.transport.count("&page=4"), 1);
}

#[gpui::test]
fn a_failed_pull_refresh_keeps_page_one_retry_on_reentry(cx: &mut TestAppContext) {
    let (fixture, page, cx) = normal(cx);
    *fixture.transport.pull_page_two_no_store.lock().unwrap() = true;
    open_tab(&page, cx);
    settle(&page, cx, |page| {
        page.pulls_model().is_some_and(|model| model.loaded()) && page.pulls.warming.is_none()
    });
    page.update(cx, |page, cx| page.go_to_pull_page(2, cx));
    settle(&page, cx, |page| {
        page.pulls_model()
            .is_some_and(|model| model.history.current() == 2)
            && !page.pulls.busy()
    });
    *fixture.transport.pull_page_one_status.lock().unwrap() = Some(503);
    page.update(cx, |page, cx| page.request_pulls(true, cx));
    settle(&page, cx, |page| {
        page.pulls_failed().is_some_and(|(first, _)| first)
    });
    let second_page_reads = fixture.transport.count("&page=2");
    page.update(cx, |page, cx| page.select_tab(RepositoryTab::Code, cx));
    open_tab(&page, cx);
    frames(cx);
    page.read_with(cx, |page, _| {
        assert!(page.pulls_model().unwrap().history.is_expired(2));
        assert!(page.pulls_failed().unwrap().0);
        assert!(!page.pulls.busy());
    });
    assert_eq!(fixture.transport.count("&page=2"), second_page_reads);
    *fixture.transport.pull_page_one_status.lock().unwrap() = None;
    let first_page_reads = fixture.transport.count("&page=1");
    let retry = cx.debug_bounds("repository-pulls-retry").unwrap();
    cx.simulate_click(retry.center(), Modifiers::none());
    settle(&page, cx, |page| {
        page.pulls_model()
            .is_some_and(|model| model.history.current() == 1 && model.error().is_none())
            && !page.pulls.busy()
    });
    assert_eq!(fixture.transport.count("&page=1"), first_page_reads + 1);
    assert!(cx.debug_bounds("repository-pull-title-12").is_some());
}

#[gpui::test]
fn repository_pull_coverage_returns_after_a_failed_refresh_of_partial_rows(
    cx: &mut TestAppContext,
) {
    let (fixture, page, cx) = normal(cx);
    cx.simulate_resize(gpui::size(gpui::px(420.0), gpui::px(650.0)));
    *fixture.transport.pull_page_one_bad_link.lock().unwrap() = true;
    open_tab(&page, cx);
    settle(&page, cx, |page| {
        page.pulls_model().is_some_and(|model| model.is_partial()) && !page.pulls.busy()
    });
    assert!(cx.debug_bounds("repository-pull-title-12").is_some());
    assert!(cx.debug_bounds("repository-pulls-coverage").is_some());

    *fixture.transport.pull_page_one_status.lock().unwrap() = Some(503);
    let (release, failure) = page.update(cx, |page, cx| {
        page.request_pulls(true, cx);
        let request = page.pulls.request.as_mut().unwrap();
        let failure = request
            .results
            .as_ref()
            .unwrap()
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        assert!(failure.is_err());
        let (release, hold) = std::sync::mpsc::channel();
        request.results = Some(hold);
        (release, failure)
    });
    frames(cx);
    assert!(cx.debug_bounds("repository-pull-title-12").is_some());
    assert!(cx.debug_bounds("pager-loading").is_some());
    assert!(cx.debug_bounds("repository-pulls-coverage").is_none());

    release.send(failure).unwrap();
    settle(&page, cx, |page| {
        page.pulls_failed().is_some() && !page.pulls.busy()
    });
    assert!(cx.debug_bounds("repository-pull-title-12").is_some());
    assert!(cx.debug_bounds("pager-loading").is_none());
    let coverage = cx.debug_bounds("repository-pulls-coverage").unwrap();
    assert!(
        cx.debug_bounds("repository-pulls")
            .unwrap()
            .contains(&coverage.center())
    );

    *fixture.transport.pull_page_one_status.lock().unwrap() = None;
    *fixture.transport.pull_page_one_bad_link.lock().unwrap() = false;
    let retry = cx.debug_bounds("repository-pulls-retry").unwrap();
    cx.simulate_click(retry.center(), Modifiers::none());
    settle(&page, cx, |page| {
        page.pulls_failed().is_none() && !page.pulls.busy()
    });
    assert!(cx.debug_bounds("repository-pull-title-12").is_some());
    assert!(cx.debug_bounds("repository-pulls-coverage").is_none());
}

#[gpui::test]
fn pull_prefetch_does_not_buffer_pages_served_with_no_store(cx: &mut TestAppContext) {
    enum Delivery {
        Drained,
        ChannelReady,
        AlreadyDelivered,
    }

    for delivery in [
        Delivery::Drained,
        Delivery::ChannelReady,
        Delivery::AlreadyDelivered,
    ] {
        let (fixture, page, cx) = normal(cx);
        *fixture.transport.pull_page_two_no_store.lock().unwrap() = true;
        let release = if matches!(delivery, Delivery::Drained) {
            None
        } else {
            let (release, held) = tokio::sync::oneshot::channel();
            *fixture.transport.pull_page_hold.lock().unwrap() = Some((2, held));
            Some(release)
        };
        open_tab(&page, cx);
        settle(&page, cx, |page| {
            page.pulls_model().is_some_and(|model| model.loaded())
                && page.pulls.warming.is_some() == release.is_some()
                && !page.pulls.busy()
        });
        page.update(cx, |page, cx| {
            if let Some(release) = release {
                release.send(()).unwrap();
                let pending = page.pulls.warming.as_mut().unwrap();
                let reply = match pending.try_result().unwrap() {
                    Ok(reply) => reply,
                    Err(TryRecvError::Empty) => pending
                        .results
                        .as_ref()
                        .unwrap()
                        .recv_timeout(std::time::Duration::from_secs(5))
                        .unwrap(),
                    Err(error) => panic!("prefetch reply unavailable: {error}"),
                };
                assert!(!reply.as_ref().unwrap().reusable);
                let (send, receive) = mpsc::channel();
                send.send(reply).unwrap();
                drop(send);
                pending.results = Some(receive);
                if matches!(delivery, Delivery::AlreadyDelivered) {
                    // The denial scan can take a success from the channel before navigation.
                    assert!(!page.settle_pull_denial(cx));
                    let pending = page.pulls.warming.as_ref().unwrap();
                    assert!(
                        !pending
                            .delivered
                            .as_ref()
                            .unwrap()
                            .as_ref()
                            .unwrap()
                            .reusable
                    );
                    assert!(matches!(
                        pending.results.as_ref().unwrap().try_recv(),
                        Err(TryRecvError::Disconnected)
                    ));
                }
            }
            assert!(page.pulls.prefetch.get(2).is_none());
            page.go_to_pull_page(2, cx);
            assert!(page.pulls.busy());
        });
        settle(&page, cx, |page| {
            !page.pulls.busy()
                && page
                    .pulls_model()
                    .is_some_and(|model| model.history.current() == 2)
        });
        assert_eq!(fixture.transport.count("/pulls?"), 3);
        assert!(cx.debug_bounds("repository-pull-title-10").is_some());
        page.update(cx, |page, cx| {
            page.select_tab(RepositoryTab::Code, cx);
            assert!(page.pulls_model().unwrap().history.range().is_empty());
            page.select_tab(RepositoryTab::PullRequests, cx);
            assert!(page.pulls.busy());
        });
        settle(&page, cx, |page| !page.pulls.busy());
        assert_eq!(fixture.transport.count("/pulls?"), 4);
        page.update(cx, |page, cx| {
            page.go_to_pull_page(1, cx);
            let history = &page.pulls_model().unwrap().history;
            assert_eq!(history.current(), 1);
            assert!(history.is_expired(2));
        });
        settle(&page, cx, |page| page.pulls.warming.is_none());
        let count = fixture.transport.count("/pulls?");
        page.update(cx, |page, cx| {
            page.go_to_pull_page(2, cx);
            assert!(page.pulls.busy());
            assert_eq!(page.pulls_model().unwrap().history.current(), 1);
        });
        settle(&page, cx, |page| !page.pulls.busy());
        assert_eq!(fixture.transport.count("/pulls?"), count + 1);
        assert!(cx.debug_bounds("repository-pull-title-10").is_some());
    }
}

#[gpui::test]
fn a_confirmed_empty_closed_list_is_a_real_empty_result_and_open_stays_separate(
    cx: &mut TestAppContext,
) {
    let (_fixture, page, cx) = normal(cx);
    open_tab(&page, cx);
    settle(&page, cx, |page| {
        page.pulls_model().is_some_and(|model| model.loaded()) && !page.pulls.busy()
    });
    page.update(cx, |page, cx| page.filter_pulls(PullFilter::Closed, cx));
    settle(&page, cx, |page| {
        page.pulls_model()
            .is_some_and(|model| model.loaded() && model.filter() == PullFilter::Closed)
            && !page.pulls.busy()
    });
    // Closed keeps merged and closed-without-merge distinguishable.
    let states: Vec<_> = page.read_with(cx, |page, _| {
        page.pulls_model()
            .unwrap()
            .rows()
            .iter()
            .map(|row| row.state)
            .collect()
    });
    assert_eq!(
        states,
        vec![
            crate::domain::repository_pulls::PullState::Merged,
            crate::domain::repository_pulls::PullState::Closed,
            crate::domain::repository_pulls::PullState::Closed,
        ]
    );
    assert!(cx.debug_bounds("repository-pulls-empty").is_none());

    // The scene with no pull requests at all is a confirmed empty result, not a failure.
    let (fixture, page, cx) = normal(cx);
    fixture.switch_scene(crate::repository_modules::fixture::Scene::NoPulls);
    open_tab(&page, cx);
    settle(&page, cx, |page| {
        page.pulls_model()
            .is_some_and(|model| model.is_empty_result())
            && !page.pulls.busy()
    });
    assert!(cx.debug_bounds("repository-pulls-empty").is_some());
    assert!(cx.debug_bounds("repository-pulls-retry").is_none());
    assert!(cx.debug_bounds("pager-next").is_none());
}

#[gpui::test]
fn a_stale_selection_cannot_crash_or_open_a_missing_row(cx: &mut TestAppContext) {
    let (_fixture, page, cx) = normal(cx);
    let actions = Rc::new(RefCell::new(Vec::new()));
    page.update(cx, |page, _| {
        let actions = actions.clone();
        page.on_action(Rc::new(move |action, _, _| {
            actions.borrow_mut().push(action)
        }));
    });
    open_tab(&page, cx);
    settle(&page, cx, |page| {
        page.pulls_model().is_some_and(|model| model.loaded()) && !page.pulls.busy()
    });
    // An index from a previous, longer result set must never index the current rows.
    page.update(cx, |page, _| page.pulls.selected = Some(99));
    page.update_in(cx, |page, window, cx| page.pulls.focus.focus(window, cx));
    cx.simulate_keystrokes("enter");
    frames(cx);
    assert!(actions.borrow().is_empty(), "no row was opened");
    // A filter change replaces the rows, so the host selection is dropped with them.
    page.update(cx, |page, _| page.pulls.selected = Some(1));
    page.update(cx, |page, cx| page.filter_pulls(PullFilter::Closed, cx));
    assert_eq!(page.read_with(cx, |page, _| page.pulls.selected), None);
    settle(&page, cx, |page| {
        page.pulls_model()
            .is_some_and(|model| model.loaded() && model.filter() == PullFilter::Closed)
            && !page.pulls.busy()
    });
    // Keyboard activation on the closed list opens a real closed row, not the old index.
    page.update_in(cx, |page, window, cx| page.pulls.focus.focus(window, cx));
    cx.simulate_keystrokes("end");
    cx.simulate_keystrokes("enter");
    assert!(
        matches!(
            &actions.borrow()[..],
            [PageAction::OpenPullRequest { number, .. }] if *number == 7
        ),
        "{:?}",
        actions.borrow()
    );
}

#[gpui::test]
fn the_draft_row_uses_the_draft_icon_without_repeating_the_state_text(cx: &mut TestAppContext) {
    let (_fixture, page, cx) = normal(cx);
    // The host action handler is what turns the row's author into a link with its own text-width
    // box, which is the box the metadata gap is measured against.
    let _actions = Rc::new(RefCell::new(Vec::new()));
    page.update(cx, |page, _| {
        let actions = _actions.clone();
        page.on_action(Rc::new(move |action, _, _| {
            actions.borrow_mut().push(action)
        }));
    });
    open_tab(&page, cx);
    settle(&page, cx, |page| {
        page.pulls_model().is_some_and(|model| model.loaded()) && !page.pulls.busy()
    });
    page.read_with(cx, |page, _| {
        let rows = page.pulls_model().unwrap().rows();
        let draft = rows.iter().find(|row| row.number == 11).expect("draft row");
        assert_eq!(
            draft.state,
            crate::domain::repository_pulls::PullState::Draft
        );
        let display = draft.row(std::time::SystemTime::now());
        assert_eq!(display.state.label(), "Draft");
        let status = Glyph::PullRequest.status(display.state.label(), true, None);
        assert_eq!(status.label.as_ref(), "Draft");
        assert_eq!(
            status.icon,
            ely_core::primitives::IconName::GitPullRequestDraft
        );
        let ready = rows.iter().find(|row| row.number == 12).expect("ready row");
        assert_eq!(
            ready.state,
            crate::domain::repository_pulls::PullState::Open
        );
    });
    // The colored glyph is the row's only state label; the metadata line must not repeat the word
    // or leave a reserved slot (and its `gap_2`) behind it.
    // The colored glyph is the row's only state label; the metadata line must not repeat the word
    // or leave a reserved slot (and its `gap_2`) behind it. The author link needs a host action
    // handler, so it is asserted separately below.
    for (icon, state, number) in [
        (
            "repository-pull-icon-11",
            "repository-pull-11-state",
            "repository-pull-number-11",
        ),
        (
            "repository-pull-icon-12",
            "repository-pull-12-state",
            "repository-pull-number-12",
        ),
    ] {
        assert!(
            cx.debug_bounds(icon).is_some(),
            "the row keeps its state glyph"
        );
        assert!(
            cx.debug_bounds(state).is_none(),
            "the row must not repeat Open/Draft as metadata text"
        );
        assert!(
            cx.debug_bounds(number).is_some(),
            "the row keeps its number"
        );
    }
    assert!(cx.debug_bounds("repository-pull-12-comments").is_some());
    // The Open/Closed filter stays the segmented control's own two labels, not a per-row repeat.
    assert!(cx.debug_bounds("segment open").is_some());
    assert!(cx.debug_bounds("segment closed").is_some());
    // Removing the state word closes its gap: the author starts one shared `gap_2` after the
    // number instead of after a removed text/slot pair.
    let number = cx
        .debug_bounds("repository-pull-number-12")
        .expect("the row number");
    let author = cx
        .debug_bounds("repository-pull-12-author")
        .expect("the author link");
    assert!(
        (author.left() - number.right() - gpui::px(8.0)).abs() <= gpui::px(0.5),
        "the metadata row has no empty state slot: {number:?} then {author:?}"
    );
}

/// The closed filter mixes a merged pull request and a closed one; neither may turn its glyph into
/// a second text status, and the merged row keeps its merged time.
#[gpui::test]
fn closed_and_merged_rows_keep_the_state_only_in_the_glyph(cx: &mut TestAppContext) {
    let (_fixture, page, cx) = normal(cx);
    open_tab(&page, cx);
    settle(&page, cx, |page| {
        page.pulls_model().is_some_and(|model| model.loaded()) && !page.pulls.busy()
    });
    page.update(cx, |page, cx| page.filter_pulls(PullFilter::Closed, cx));
    settle(&page, cx, |page| {
        page.pulls_model()
            .is_some_and(|model| model.loaded() && model.filter() == PullFilter::Closed)
            && !page.pulls.busy()
    });
    for (icon, state, number) in [
        (
            "repository-pull-icon-9",
            "repository-pull-9-state",
            "repository-pull-number-9",
        ),
        (
            "repository-pull-icon-8",
            "repository-pull-8-state",
            "repository-pull-number-8",
        ),
        (
            "repository-pull-icon-7",
            "repository-pull-7-state",
            "repository-pull-number-7",
        ),
    ] {
        assert!(
            cx.debug_bounds(icon).is_some(),
            "the row keeps its state glyph"
        );
        assert!(
            cx.debug_bounds(state).is_none(),
            "the row must not repeat Merged/Closed as metadata text"
        );
        assert!(cx.debug_bounds(number).is_some());
    }
    // The merged row's visible time still comes from the merge timestamp, not from a status word.
    let merged = page.read_with(cx, |page, _| {
        let row = page
            .pulls_model()
            .unwrap()
            .rows()
            .iter()
            .find(|row| row.number == 9)
            .expect("merged row");
        row.row(std::time::SystemTime::now())
    });
    assert!(!merged.updated.is_empty());
    assert!(merged.updated_tooltip.starts_with("Merged "));
}

#[gpui::test]
fn the_filter_and_loaded_pages_survive_leaving_the_tab_and_returning(cx: &mut TestAppContext) {
    let (fixture, page, cx) = normal(cx);
    open_tab(&page, cx);
    settle(&page, cx, |page| {
        page.pulls_model().is_some_and(|model| model.loaded()) && !page.pulls.busy()
    });
    page.update(cx, |page, cx| page.request_pulls(false, cx));
    settle(&page, cx, |page| {
        page.pulls_model()
            .is_some_and(|model| model.rows().len() == 3 && model.next().is_none())
            && !page.pulls.busy()
    });
    // Put the list somewhere other than the top before leaving.
    let viewport = cx.debug_bounds("repository-pulls-viewport").unwrap();
    cx.simulate_event(gpui::ScrollEvent {
        position: viewport.center(),
        delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(-40.))),
        modifiers: Modifiers::none(),
        touch_phase: gpui::TouchPhase::Moved,
        ..Default::default()
    });
    frames(cx);
    let offset = page.read_with(cx, |page, _| {
        page.pulls.list_scroll.0.borrow().base_handle.offset()
    });
    let reads = fixture.transport.count("/pulls?");

    // Switching the page's in-page tab away and back is what the Shell does around a detail tab.
    page.update(cx, |page, cx| {
        page.select_tab(super::super::RepositoryTab::Code, cx)
    });
    frames(cx);
    page.update(cx, |page, cx| page.suspend_pull_pages(cx));
    frames(cx);
    open_tab(&page, cx);
    frames(cx);

    page.read_with(cx, |page, _| {
        let model = page.pulls_model().expect("the model is retained");
        assert_eq!(model.filter(), PullFilter::Open);
        assert_eq!(model.rows().len(), 3, "loaded pages are retained");
        assert!(model.next().is_none());
        assert!(
            model.scroll().is_some_and(
                |anchor| anchor.pull_id == model.rows()[model.history.range().start].id
            ),
            "the position was recorded against the top row"
        );
        assert_eq!(
            page.pulls.list_scroll.0.borrow().base_handle.offset().y,
            offset.y,
            "the virtual list kept its own offset"
        );
    });
    // Returning does not re-read: a refresh is an explicit action.
    assert_eq!(fixture.transport.count("/pulls?"), reads);
    assert!(cx.debug_bounds("repository-pull-10").is_some());
}

#[gpui::test]
fn switching_the_filter_discards_the_previous_rows_and_position(cx: &mut TestAppContext) {
    let (fixture, page, cx) = normal(cx);
    open_tab(&page, cx);
    settle(&page, cx, |page| {
        page.pulls_model().is_some_and(|model| model.loaded()) && !page.pulls.busy()
    });
    assert_eq!(row_count(&page, cx), 2);
    page.update(cx, |page, cx| page.filter_pulls(PullFilter::Closed, cx));
    // The old open rows are not shown while the closed list loads.
    assert_eq!(row_count(&page, cx), 0);
    settle(&page, cx, |page| {
        page.pulls_model()
            .is_some_and(|model| model.loaded() && model.filter() == PullFilter::Closed)
            && !page.pulls.busy()
    });
    assert!(cx.debug_bounds("repository-pull-12").is_none());
    assert!(cx.debug_bounds("repository-pull-9").is_some());
    // Selecting the same filter again is not a reload and starts no request.
    let reads = fixture.transport.count("/pulls?");
    assert!(!page.read_with(cx, |page, _| page.pulls.busy()));
    page.update(cx, |page, cx| page.filter_pulls(PullFilter::Closed, cx));
    frames(cx);
    assert!(!page.read_with(cx, |page, _| page.pulls.busy()));
    assert_eq!(fixture.transport.count("/pulls?"), reads);
    assert!(cx.debug_bounds("repository-pull-9").is_some());
}

#[gpui::test]
fn switching_the_filter_returns_the_real_list_to_the_top(cx: &mut TestAppContext) {
    let (_fixture, page, cx) = normal(cx);
    open_tab(&page, cx);
    settle(&page, cx, |page| {
        page.pulls_model().is_some_and(|model| model.loaded()) && !page.pulls.busy()
    });
    // Simulate a long list that was scrolled away from the top before the filter changed.
    page.update(cx, |page, _| {
        page.pulls.motion.set_offset(gpui::point(
            gpui::px(0.0),
            gpui::px(-WORK_ITEM_ROW_HEIGHT * 2.0),
        ));
    });
    frames(cx);
    assert!(
        page.read_with(cx, |page, _| {
            page.pulls.list_scroll.0.borrow().base_handle.offset().y
        }) < gpui::px(0.0)
    );
    page.update(cx, |page, cx| page.filter_pulls(PullFilter::Closed, cx));
    // The replacement list starts at its own top, not the previous filter's offset.
    assert_eq!(
        page.read_with(cx, |page, _| {
            page.pulls.list_scroll.0.borrow().base_handle.offset().y
        }),
        gpui::px(0.0)
    );
    settle(&page, cx, |page| {
        page.pulls_model()
            .is_some_and(|model| model.loaded() && model.filter() == PullFilter::Closed)
            && !page.pulls.busy()
    });
    assert_eq!(
        page.read_with(cx, |page, _| {
            page.pulls.list_scroll.0.borrow().base_handle.offset().y
        }),
        gpui::px(0.0),
        "the loaded closed list still starts at the top"
    );
}

#[gpui::test]
fn an_account_change_clears_the_rows_and_keeps_the_selected_filter(cx: &mut TestAppContext) {
    let (fixture, page, cx) = normal(cx);
    open_tab(&page, cx);
    settle(&page, cx, |page| {
        page.pulls_model().is_some_and(|model| model.loaded()) && !page.pulls.busy()
    });
    assert_eq!(row_count(&page, cx), 2);
    fixture.login_as(2, "other-user");
    page.update_in(cx, |page, window, cx| page.drain(window, cx));
    page.read_with(cx, |page, _| {
        // Rows read under the previous authorization never stay on screen.
        assert!(
            page.pulls_model()
                .is_none_or(|model| model.rows().is_empty())
        );
        assert_eq!(page.pulls.filter(), PullFilter::Open);
    });
}
