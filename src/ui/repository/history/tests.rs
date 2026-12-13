use ely_core::theme::ActiveTheme;
use gpui::{
    Modifiers, ScrollDelta, ScrollEvent, ScrollSource, TestAppContext, TouchPhase,
    VisualTestContext, point, px, size,
};
use std::cell::RefCell;

use super::*;
use crate::repository_modules::fixture::Scene;
use crate::ui::repository::tests::{frames, normal, settle};
use crate::ui::repository_overview::CommitSummary;
use crate::ui::work_item_chips::DETAIL_COLUMN_MAX_WIDTH;

#[test]
fn sparse_history_pages_switch_by_query_page_and_restore_page_one() {
    let mut history = History::default();
    let entry = |sha: &str| CommitEntry {
        sha: sha.into(),
        message: format!("Commit {sha}"),
        author: "Octo".into(),
        author_login: None,
        author_id: None,
        author_avatar_url: None,
        author_is_bot: false,
        date: Some("2026-11-25T12:00:00Z".into()),
        verified: false,
        parents: Vec::new(),
    };
    let query = |page| CommitQuery::Anchored {
        tip: ObjectSha::new("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa").unwrap(),
        page,
    };
    history.apply_page(LoadedPage {
        query: CommitQuery::First(None),
        page: CommitPage {
            entries: vec![entry("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")],
            has_next: true,
            total_count: None,
        },
        cached_at: None,
        revalidation_error: None,
    });
    history.apply_page(LoadedPage {
        query: query(5),
        page: CommitPage {
            entries: vec![entry("eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee")],
            has_next: false,
            total_count: None,
        },
        cached_at: None,
        revalidation_error: None,
    });
    assert_eq!(history.current_page, 5);
    assert_eq!(
        history.entries[0].sha,
        "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee"
    );

    history.show_page(1);
    assert_eq!(history.current_page, 1);
    assert_eq!(
        history.entries[0].sha,
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
    );
    assert!(history.page(5).is_some());

    history.show_page(5);
    let mut first = history.page(1).unwrap().page.clone();
    first.entries[0].sha = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".into();
    history.apply_page(LoadedPage {
        query: CommitQuery::First(None),
        page: first,
        cached_at: None,
        revalidation_error: None,
    });
    assert_eq!(history.current_page, 1);
    assert!(history.page(5).is_none());
    assert_eq!(
        history.entries[0].sha,
        "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
    );
}

fn click(cx: &mut VisualTestContext, selector: &'static str) {
    let target = cx.debug_bounds(selector).expect(selector);
    cx.simulate_click(target.center(), Modifiers::none());
    frames(cx);
}

fn wheel_down(cx: &mut VisualTestContext, selector: &'static str, pixels: f32) {
    let target = cx.debug_bounds(selector).expect(selector);
    cx.simulate_event(ScrollEvent {
        position: target.center(),
        delta: ScrollDelta::Pixels(point(px(0.0), px(-pixels))),
        modifiers: Modifiers::none(),
        touch_phase: TouchPhase::Moved,
        source: ScrollSource::Pointer,
    });
    frames(cx);
}

#[gpui::test]
fn commit_history_retries_cached_metadata_without_discarding_later_pages_or_errors(
    cx: &mut TestAppContext,
) {
    let (_, page, cx) = normal(cx);
    page.update(cx, |page, cx| page.open_commit_history(cx));
    settle(&page, cx, |page| {
        page.history.loaded && !page.history.busy()
    });
    let (second_query, mut second, first_len, failed_query) = page.update(cx, |page, cx| {
        let history = &mut page.history;
        let first_len = history.entries.len();
        let first = history.pages.first_mut().unwrap();
        let first_error = PageError::new("Could not refresh commits.", None, true);
        first.cached_at = Some(1_700_000_000_000);
        first.revalidation_error = Some(first_error.clone());
        history.error = Some((first.query.clone(), first_error));
        let mut entry = history.entries.first().unwrap().clone();
        entry.sha = "2222222222222222222222222222222222222222".into();
        let second = CommitPage {
            entries: vec![entry.clone()],
            has_next: true,
            total_count: None,
        };
        let second_query = history.continuation(2).unwrap();
        history.apply_page(LoadedPage {
            query: second_query.clone(),
            page: second.clone(),
            cached_at: Some(1_700_000_000_000),
            revalidation_error: Some(PageError::new("Could not refresh commits.", None, true)),
        });
        entry.sha = "3333333333333333333333333333333333333333".into();
        history.apply_page(LoadedPage {
            query: history.continuation(3).unwrap(),
            page: CommitPage {
                entries: vec![entry],
                ..second.clone()
            },
            cached_at: None,
            revalidation_error: None,
        });
        let failed_query = history.continuation(4).unwrap();
        history.append_error = Some(AppendError {
            query: failed_query.clone(),
            error: PageError::new("Could not read page four.", None, true),
            offline_missing: false,
        });
        page.request_history(second_query.clone(), cx);
        let pending = page.history.pending.take().unwrap();
        page.apply_history(
            &second_query,
            pending.kind,
            Update::Finished(Err(RepositoryError::LimitExceeded {
                resource: "commit history",
                limit: 100,
            }
            .into())),
            cx,
        );
        assert_eq!(page.history.current_page, 3);
        assert_eq!(page.history.page(1).unwrap().page.entries.len(), first_len);
        let (query, _, error) = page
            .history
            .cached_fallbacks()
            .find(|(query, _, _)| query.page() == 2)
            .unwrap();
        assert_eq!(query, &second_query);
        assert!(!error.retryable);
        assert_eq!(
            page.history.append_error.as_ref().unwrap().query,
            failed_query
        );
        (second_query, second, first_len, failed_query)
    });
    frames(cx);
    assert!(cx.debug_bounds("commit-history-error").is_some());
    assert!(
        cx.debug_bounds("commit-history-cached-page-error")
            .is_some()
    );
    assert!(
        cx.debug_bounds("commit-history-retry-cached-page")
            .is_none()
    );
    assert!(cx.debug_bounds("commit-history-append-retry").is_some());
    page.update(cx, |page, _| {
        second.entries[0].author = "Updated author details".into();
        page.history.apply_page(LoadedPage {
            query: second_query,
            page: second,
            cached_at: None,
            revalidation_error: None,
        });
        assert_eq!(page.history.page(1).unwrap().page.entries.len(), first_len);
        assert_eq!(
            page.history.page(2).unwrap().page.entries[0].author,
            "Updated author details"
        );
        assert_eq!(
            page.history.append_error.as_ref().unwrap().query,
            failed_query
        );
        assert_eq!(
            page.history
                .cached_fallbacks()
                .map(|(query, _, _)| query.page())
                .collect::<Vec<_>>(),
            [1]
        );
    });
}

#[gpui::test]
fn cached_history_group_renders_permanent_failures_as_readable_page_details(
    cx: &mut TestAppContext,
) {
    let (_, page, cx) = normal(cx);
    page.update(cx, |page, cx| page.open_commit_history(cx));
    settle(&page, cx, |page| {
        page.history.loaded && !page.history.busy()
    });
    page.update(cx, |page, _| {
        let history = &mut page.history;
        let first = history.entries[0].clone();
        for page in [2, 3] {
            let mut entry = first.clone();
            entry.sha = format!("{page:040x}");
            let query = history.continuation(page).unwrap();
            let error = PageError::from_repository(&RepositoryError::LimitExceeded {
                resource: "commit history",
                limit: 100,
            });
            let message = super::view::commit_page_failure_message(&query, &error);
            assert!(message.starts_with(&format!("Commit page {page}.")));
            assert!(message.contains("read limit") && message.contains("100 bytes"));
            history.apply_page(LoadedPage {
                query,
                page: CommitPage {
                    entries: vec![entry],
                    has_next: page == 2,
                    total_count: None,
                },
                cached_at: Some(1_700_000_000_000),
                revalidation_error: Some(error),
            });
        }
    });
    frames(cx);
    assert!(cx.debug_bounds("commit-history-cached-pages").is_some());
    page.update_in(cx, |page, window, cx| {
        window.focus(page.history.back_focus.as_ref().unwrap(), cx);
        window.focus_next(cx);
    });
    cx.simulate_keystrokes("enter");
    cx.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse("enter").unwrap(),
    });
    frames(cx);
    assert!(cx.debug_bounds("cached-history-page-detail-2").is_some());
    assert!(cx.debug_bounds("cached-history-page-detail-3").is_some());
    assert!(
        cx.debug_bounds("commit-history-retry-cached-page")
            .is_none()
    );
}

#[gpui::test]
fn commit_history_scrolls_within_page_retries_and_returns_from_detail(cx: &mut TestAppContext) {
    let (fixture, page, cx) = normal(cx);
    settle(&page, cx, |page| {
        matches!(
            page.commit_summary(),
            CommitSummary::Tip {
                count: Some(33),
                cached: false,
                ..
            }
        )
    });
    let card = cx.debug_bounds("overview-commits").expect("Commits card");
    let releases = cx
        .debug_bounds("overview-releases")
        .expect("Releases summary");
    let people = cx
        .debug_bounds("overview-contributors")
        .expect("Contributors summary");
    assert!(card.left() < releases.left() && releases.left() < people.left());
    let heading = cx
        .debug_bounds("overview-commits-heading")
        .expect("Commits heading");
    let body = cx
        .debug_bounds("overview-commits-body")
        .expect("Commits body");
    let tip = cx
        .debug_bounds("overview-commits-tip")
        .expect("Real branch tip");
    assert_eq!(tip.top(), body.top());
    for (neighbor_heading, neighbor_body) in [
        ("overview-releases-heading", "overview-releases-body"),
        (
            "overview-contributors-heading",
            "overview-contributors-body",
        ),
    ] {
        assert_eq!(
            heading.top(),
            cx.debug_bounds(neighbor_heading).unwrap().top()
        );
        assert_eq!(body.top(), cx.debug_bounds(neighbor_body).unwrap().top());
    }
    assert!(cx.debug_bounds("overview-commits-count").is_some());
    assert!(page.read_with(cx, |page, _| matches!(
        page.commit_summary(),
        CommitSummary::Tip {
            count: Some(33),
            subject,
            cached: false
        } if subject == "Maintain ledger"
    )));
    cx.simulate_mouse_move(tip.center(), None, Modifiers::none());
    frames(cx);
    cx.update(|window, _| {
        assert!(!window.painted_quads().iter().any(|quad| {
            quad.bounds == card.scale(window.scale_factor()) && !quad.background.is_transparent()
        }));
    });
    cx.simulate_resize(size(px(380.0), px(720.0)));
    frames(cx);
    let compact_card = cx.debug_bounds("overview-commits").unwrap();
    let strip = cx.debug_bounds("repository-overview").unwrap();
    assert_eq!(compact_card.left(), strip.left());
    assert!(compact_card.right() <= strip.right());
    cx.simulate_resize(size(px(1024.0), px(720.0)));
    frames(cx);
    assert_eq!(fixture.transport.count("/repositories/42/commits?"), 1);
    assert_eq!(fixture.transport.count("per_page=1&page=1"), 1);

    fixture.switch_scene(Scene::CommitPageFailure);
    let actions = Rc::new(RefCell::new(Vec::new()));
    page.update(cx, |page, _| {
        let actions = actions.clone();
        page.on_action(Rc::new(move |action, _, _| {
            actions.borrow_mut().push(action)
        }));
    });

    click(cx, "overview-commits-body");
    settle(&page, cx, |page| {
        page.history.loaded && !page.history.busy()
    });
    assert_eq!(fixture.transport.count("sha=refs%2Fheads%2Fmain"), 1);
    // Tall first page has 30 entries across 4 calendar days and must NOT prematurely drain page 2.
    page.read_with(cx, |page, _| {
        assert_eq!(page.history.entries.len(), 30);
        assert!(page.history.has_next);
        assert_eq!(page.history.pages.len(), 1);
        let day_headers: Vec<_> = page
            .history
            .items
            .iter()
            .filter_map(|item| match item {
                ListItem::DayHeader { day, .. } => Some(*day),
                _ => None,
            })
            .collect();
        assert_eq!(day_headers.len(), 4);
    });
    assert_eq!(fixture.transport.count("page=2"), 0);
    assert!(cx.debug_bounds("repository-commit-history").is_some());
    assert!(cx.debug_bounds("commit-history-day-2026-11-25").is_some());
    assert!(cx.debug_bounds("commit-history-branch").is_some());

    // Reaching the end leaves navigation to the pager.
    for _ in 0..16 {
        wheel_down(cx, "commit-history-viewport", 320.0);
    }
    assert_eq!(fixture.transport.count("page=2"), 0);
    click(cx, "pager-page-2");
    settle(&page, cx, |page| {
        page.history.append_error.is_some() && !page.history.busy()
    });
    assert!(cx.debug_bounds("commit-history-append-error").is_some());
    assert_eq!(fixture.transport.count("page=2"), 1);
    page.read_with(cx, |page, _| {
        assert_eq!(page.history.entries.len(), 30);
        let top = page.history.list_state.logical_scroll_top();
        assert!(
            top.item_ix > 0,
            "real wheel must have scrolled down before page navigation, got {top:?}"
        );
    });

    // Repeated wheel hits after failure must NOT auto-retry in a loop.
    wheel_down(cx, "commit-history-viewport", 320.0);
    wheel_down(cx, "commit-history-viewport", 320.0);
    assert_eq!(fixture.transport.count("page=2"), 1);
    click(cx, "commit-history-append-retry");
    settle(&page, cx, |page| {
        page.history.current_page == 2 && !page.history.busy()
    });
    assert!(cx.debug_bounds("commit-history-append-error").is_none());
    page.read_with(cx, |page, _| {
        assert!(!page.history.has_next);
        assert_eq!(page.history.entries.len(), 3);
        assert_eq!(page.history.list_state.logical_scroll_top().item_ix, 0);
        assert!(matches!(
            page.history.items.first(),
            Some(ListItem::DayHeader {
                first_group: true,
                ..
            })
        ));
        assert!(matches!(
            page.history.items[1],
            ListItem::Commit {
                entry_index: 0,
                is_first_in_group: true,
                ..
            }
        ));
        assert_eq!(page.history.entries[2].message, "Initialize ledger");
    });
    let scroll_before_detail =
        page.read_with(cx, |page, _| page.history.list_state.logical_scroll_top());
    let root_sha = page.read_with(cx, |page, _| page.history.entries[2].sha.clone());
    click(cx, "commit-history-row-2");
    assert!(cx.debug_bounds("commit-history-detail").is_some());
    assert!(cx.debug_bounds("commit-history-sha").is_some());
    click(cx, "commit-history-open-github");
    assert!(
        matches!(actions.borrow().as_slice(), [PageAction::OpenExternal(url)] if url == &format!("https://github.com/octo/ledger/commit/{root_sha}"))
    );

    // Back to commits returns to the list and preserves scroll position.
    click(cx, "commit-history-back");
    assert!(cx.debug_bounds("commit-history-list").is_some());
    page.read_with(cx, |page, _| {
        assert_eq!(
            page.history.list_state.logical_scroll_top().item_ix,
            scroll_before_detail.item_ix,
            "returning from commit detail must preserve list scroll position"
        );
    });

    assert_eq!(page.read_with(cx, |page, _| page.history.current_page), 2);
    click(cx, "pager-page-1");
    assert_eq!(page.read_with(cx, |page, _| page.history.entries.len()), 30);

    // Back to repository restores the underlying Repository tab and branch.
    click(cx, "commit-history-back");
    assert!(cx.debug_bounds("repository-body").is_some());
    page.update_in(cx, |page, window, cx| {
        let focus = page.overview().unwrap().read(cx).commit_focus().clone();
        focus.focus(window, cx);
    });
    frames(cx);
    cx.simulate_keystrokes("enter");
    frames(cx);
    assert!(cx.debug_bounds("repository-commit-history").is_some());
    click(cx, "commit-history-back");
    assert_eq!(
        page.read_with(cx, |page, _| page.selected_branch().map(str::to_owned)),
        Some("main".into())
    );

    // Switching branch cancels/replaces history with the new branch's commits.
    fixture.switch_scene(Scene::Delayed);
    page.update(cx, |page, cx| page.select_branch("feature/docs-polish", cx));
    frames(cx);
    assert!(cx.debug_bounds("overview-commits-tip").is_none());
    assert!(cx.debug_bounds("overview-commits-count").is_none());
    assert!(
        cx.debug_bounds("compact-loading-Loading commit count…")
            .is_some()
    );
    click(cx, "overview-commits");
    assert!(
        cx.debug_bounds("compact-loading-Loading commits…")
            .is_some()
    );
    settle(&page, cx, |page| {
        page.history.loaded
            && !page.history.busy()
            && matches!(
                page.commit_summary(),
                CommitSummary::Tip { count: Some(2), .. }
            )
    });
    assert_eq!(
        fixture
            .transport
            .count("sha=refs%2Fheads%2Ffeature%2Fdocs-polish"),
        2
    );
    assert_eq!(
        page.read_with(cx, |page, _| page.history.entries[0].subject().to_string()),
        "Polish the documentation"
    );

    // Switching account clears displayed history immediately.
    fixture.login_as(7, "other");
    frames(cx);
    assert!(cx.debug_bounds("commit-history-row-0").is_none());
    assert!(page.read_with(cx, |page, _| page.history.entries.is_empty()));
}

#[gpui::test]
fn keyboard_end_stays_on_page_and_copy_preserves_feedback(cx: &mut TestAppContext) {
    let (fixture, page, cx) = normal(cx);
    settle(&page, cx, |page| page.details().is_some());

    click(cx, "overview-commits-body");
    settle(&page, cx, |page| {
        page.history.loaded && !page.history.busy()
    });

    let (first_sha, second_sha) = page.read_with(cx, |page, _| {
        (
            page.history.entries[0].sha.clone(),
            page.history.entries[1].sha.clone(),
        )
    });

    // Clicking the SHA copy button copies full SHA without opening commit detail.
    click(cx, "commit-history-copy-0");
    assert!(cx.debug_bounds("commit-history-detail").is_none());
    assert_eq!(
        cx.read_from_clipboard().and_then(|item| item.text()),
        Some(first_sha.clone())
    );
    assert!(page.read_with(cx, |page, _| page.history.is_copied(&first_sha)));

    // Keyboard navigation on the list viewport: Down -> Down selects index 1, `c` copies its SHA.
    page.update_in(cx, |page, window, cx| {
        let focus = page.history.list_focus.clone().expect("list focus handle");
        window.focus(&focus, cx);
    });
    frames(cx);
    cx.simulate_keystrokes("down down");
    frames(cx);
    assert_eq!(page.read_with(cx, |page, _| page.history.selected), Some(1));
    cx.simulate_keystrokes("c");
    frames(cx);
    assert_eq!(
        cx.read_from_clipboard().and_then(|item| item.text()),
        Some(second_sha.clone())
    );
    assert!(page.read_with(cx, |page, _| page.history.is_copied(&second_sha)));

    // Pressing Enter opens commit detail for the selected commit; detail copy works; parent chip
    // navigates directly to the loaded parent commit.
    cx.simulate_keystrokes("enter");
    frames(cx);
    assert!(cx.debug_bounds("commit-history-detail").is_some());
    click(cx, "commit-history-detail-copy");
    assert_eq!(
        cx.read_from_clipboard().and_then(|item| item.text()),
        Some(second_sha.clone())
    );
    let parent_sha = page.read_with(cx, |page, _| page.history.entries[1].parents[0].clone());
    click(cx, "commit-history-parent-0");
    assert_eq!(
        page.read_with(cx, |page, _| page.history.detail.clone()),
        Some(parent_sha)
    );
    click(cx, "commit-history-back");
    assert!(cx.debug_bounds("commit-history-list").is_some());

    page.update_in(cx, |page, window, cx| {
        window.focus(page.history.list_focus.as_ref().unwrap(), cx)
    });
    cx.simulate_keystrokes("end");
    frames(cx);
    assert_eq!(fixture.transport.count("page=2"), 0);
    click(cx, "pager-page-2");
    settle(&page, cx, |page| {
        page.history.current_page == 2 && page.history.entries.len() == 3 && !page.history.busy()
    });
    assert_eq!(fixture.transport.count("page=2"), 1);
}

#[gpui::test]
fn wide_and_narrow_geometry_keeps_bounded_columns_and_unclipped_actions(cx: &mut TestAppContext) {
    let (_fixture, page, cx) = normal(cx);
    settle(&page, cx, |page| page.details().is_some());

    // Select the very long branch name so header truncation is also verified at narrow widths.
    page.update(cx, |page, cx| {
        page.select_branch(
            "feature/a-very-long-branch-name-for-narrow-window-and-tooltip-acceptance",
            cx,
        );
    });
    settle(&page, cx, |page| {
        page.selected_branch()
            == Some("feature/a-very-long-branch-name-for-narrow-window-and-tooltip-acceptance")
    });
    click(cx, "overview-commits-body");
    settle(&page, cx, |page| {
        page.history.loaded && !page.history.busy()
    });

    cx.simulate_resize(size(px(460.0), px(720.0)));
    frames(cx);
    let root_narrow = cx.debug_bounds("repository-commit-history").unwrap();
    let back = cx.debug_bounds("commit-history-back").unwrap();
    let branch = cx.debug_bounds("commit-history-branch").unwrap();
    let refresh = cx.debug_bounds("commit-history-refresh").unwrap();
    assert!(back.left() >= root_narrow.left());
    assert!(branch.left() > back.right());
    assert!(branch.right() <= refresh.left());
    assert!(refresh.right() <= root_narrow.right());

    // Switch back to main to inspect long mixed-script title + Verified + SHA copy geometry.
    click(cx, "commit-history-back");
    page.update(cx, |page, cx| page.select_branch("main", cx));
    settle(&page, cx, |page| page.selected_branch() == Some("main"));
    click(cx, "overview-commits-body");
    settle(&page, cx, |page| {
        page.history.loaded && !page.history.busy()
    });

    // Wide viewport: reading column stays bounded to DETAIL_COLUMN_MAX_WIDTH.
    cx.simulate_resize(size(px(1320.0), px(760.0)));
    frames(cx);
    let row0_wide = cx.debug_bounds("commit-history-row-0").unwrap();
    assert!(
        row0_wide.size.width <= px(DETAIL_COLUMN_MAX_WIDTH),
        "wide commit card must stay bounded to reading width: {row0_wide:?}"
    );
    let day_node = cx
        .debug_bounds("commit-history-day-node-2026-11-25")
        .unwrap();
    let commit_node = cx.debug_bounds("commit-history-node-0").unwrap();
    let day_rail = cx
        .debug_bounds("commit-history-day-rail-2026-11-25")
        .unwrap();
    let commit_rail = cx.debug_bounds("commit-history-rail-0").unwrap();
    assert!((day_node.center().x - commit_node.center().x).abs() <= px(1.0));
    assert!((day_rail.center().x - commit_rail.center().x).abs() <= px(1.0));
    assert!((day_node.center().x - day_rail.center().x).abs() <= px(1.0));
    assert!(day_rail.top() <= day_node.center().y);
    assert!(
        (day_rail.bottom() - commit_rail.top()).abs() <= px(1.0),
        "day rail must meet the first commit rail: day={day_rail:?}, commit={commit_rail:?}"
    );
    let next_commit_rail = cx.debug_bounds("commit-history-rail-1").unwrap();
    assert!(
        (commit_rail.bottom() - next_commit_rail.top()).abs() <= px(1.0),
        "adjacent commit rails must meet: first={commit_rail:?}, next={next_commit_rail:?}"
    );
    let body_hint = cx.debug_bounds("commit-history-body-hint-0").unwrap();
    assert!(
        body_hint.size.width <= px(16.0),
        "body hint should stay a compact icon-sized affordance"
    );
    let subject1_wide = cx.debug_bounds("commit-history-subject-1").unwrap();
    let copy1_wide = cx.debug_bounds("commit-history-copy-1").unwrap();
    assert!(subject1_wide.right() <= copy1_wide.left());
    assert!(copy1_wide.right() <= row0_wide.right());

    // Narrow viewport (480px): long mixed-script title truncates and never overlaps SHA copy.
    cx.simulate_resize(size(px(480.0), px(760.0)));
    frames(cx);
    let list_narrow = cx.debug_bounds("commit-history-list").unwrap();
    let row1_narrow = cx.debug_bounds("commit-history-row-1").unwrap();
    let subject1_narrow = cx.debug_bounds("commit-history-subject-1").unwrap();
    let copy1_narrow = cx.debug_bounds("commit-history-copy-1").unwrap();
    assert!(subject1_narrow.size.width > px(80.0));
    assert!(subject1_narrow.right() <= copy1_narrow.left());
    assert!(copy1_narrow.right() <= row1_narrow.right());
    assert!(row1_narrow.right() <= list_narrow.right());

    // Pointer click on the SHA copy button must not paint a keyboard focus ring (L032),
    // and both Light and Dark themes render cleanly.
    for mode in [ely_core::theme::Mode::Dark, ely_core::theme::Mode::Light] {
        cx.update(|_, cx| ely_core::theme::Theme::set_mode_now(mode, cx));
        frames(cx);
        let copy0 = cx.debug_bounds("commit-history-copy-0").unwrap();
        cx.simulate_click(copy0.center(), Modifiers::none());
        frames(cx);
        cx.update(|window, cx| {
            let focus_color = cx.theme().colors.focus;
            let scaled = copy0.scale(window.scale_factor());
            assert!(
                !window
                    .painted_quads()
                    .iter()
                    .any(|quad| { quad.bounds == scaled && quad.border_color == focus_color }),
                "pointer click must not paint a keyboard focus ring in {mode:?}"
            );
        });
    }
}

#[gpui::test]
fn leaving_history_cancels_in_flight_continuation(cx: &mut TestAppContext) {
    let (fixture, page, cx) = normal(cx);
    settle(&page, cx, |page| page.details().is_some());
    click(cx, "overview-commits-body");
    settle(&page, cx, |page| {
        page.history.loaded && !page.history.busy()
    });

    fixture.switch_scene(Scene::Delayed);
    page.update_in(cx, |page, window, cx| {
        let focus = page.history.list_focus.clone().expect("list focus handle");
        window.focus(&focus, cx);
    });
    frames(cx);
    cx.simulate_keystrokes("end");
    frames(cx);
    assert!(!page.read_with(cx, |page, _| page.history.busy()));
    click(cx, "pager-page-2");
    assert!(page.read_with(cx, |page, _| page.history.is_appending()));

    // Choosing a visible commit supersedes navigation to another page.
    page.update(cx, |page, cx| {
        let sha = page.history.entries[0].sha.clone();
        page.open_commit_detail(&sha, cx);
        assert!(!page.history.busy());
        assert_eq!(page.history.detail.as_ref(), Some(&sha));
    });
    frames(cx);
    click(cx, "commit-history-back");
    click(cx, "pager-page-2");
    assert!(page.read_with(cx, |page, _| page.history.is_appending()));

    // Leaving history drops Pending, cancelling the in-flight page-2 request.
    click(cx, "commit-history-back");
    assert!(cx.debug_bounds("repository-body").is_some());
    assert!(page.read_with(cx, |page, _| !page.history.busy() && !page.history.open));
    assert_eq!(page.read_with(cx, |page, _| page.history.entries.len()), 30);
}

#[gpui::test]
fn retrying_a_retained_cached_tail_page_starts_a_fresh_request(cx: &mut TestAppContext) {
    let (fixture, page, cx) = normal(cx);
    settle(&page, cx, |page| page.details().is_some());
    click(cx, "overview-commits-body");
    settle(&page, cx, |page| {
        page.history.loaded && !page.history.busy()
    });

    // Simulate a cached page-2 preview followed by a non-discarding online storage error:
    // page 2 is already retained in `history.pages` while `append_error` offers Retry.
    let page2_query = page.read_with(cx, |page, _| {
        page.history.continuation(2).expect("page 2 continuation")
    });
    let cached_page2 = CommitPage {
        entries: vec![CommitEntry {
            sha: "c0ffee0000000000000000000000000000000003".into(),
            message: "Cached preview entry".into(),
            author: "Octo".into(),
            author_login: Some("octo".into()),
            author_id: Some(101),
            author_avatar_url: None,
            author_is_bot: false,
            date: Some("2026-11-21T08:00:00Z".into()),
            verified: false,
            parents: Vec::new(),
        }],
        has_next: true,
        total_count: None,
    };
    page.update(cx, |page, cx| {
        page.history.apply_page(LoadedPage {
            query: page2_query.clone(),
            page: cached_page2,
            cached_at: Some(1_700_000_000_000),
            revalidation_error: None,
        });
        page.apply_history(
            &page2_query,
            CommitReadKind::Read,
            Update::Finished(Err(CommitHistoryFailure::from(
                RepositoryCacheError::Storage,
            ))),
            cx,
        );
    });
    frames(cx);
    assert!(cx.debug_bounds("commit-history-append-error").is_some());
    assert_eq!(page.read_with(cx, |page, _| page.history.pages.len()), 2);

    // Clicking Retry must actually issue a new page-2 request instead of silently dropping it.
    fixture.switch_scene(Scene::CommitPageFailure);
    let before_page2_requests = fixture.transport.count("page=2");
    click(cx, "commit-history-append-retry");
    settle(&page, cx, |page| {
        page.history.append_error.is_some() && !page.history.busy()
    });
    assert_eq!(fixture.transport.count("page=2"), before_page2_requests + 1);
    assert_eq!(fixture.transport.count("&page=3"), 0);
    assert!(cx.debug_bounds("commit-history-append-retry").is_some());
    assert!(
        cx.debug_bounds("commit-history-retry-cached-page")
            .is_none()
    );
    assert_eq!(page.read_with(cx, |page, _| page.history.pages.len()), 2);

    click(cx, "commit-history-append-retry");
    settle(&page, cx, |page| {
        page.history.entries.len() == 3 && !page.history.busy()
    });
    assert_eq!(
        fixture.transport.count("page=2"),
        before_page2_requests + 2,
        "retrying a retained cached tail page must execute a fresh request"
    );
    assert!(cx.debug_bounds("commit-history-append-error").is_none());
    assert_eq!(
        page.read_with(cx, |page, _| page.history.entries[2].message.clone()),
        "Initialize ledger"
    );
}

#[gpui::test]
fn confirmed_empty_commits_leave_no_overview_card_or_gap_until_repopulated(
    cx: &mut TestAppContext,
) {
    let (fixture, page, cx) = normal(cx);
    settle(&page, cx, |page| {
        matches!(
            page.commit_summary(),
            CommitSummary::Tip {
                count: Some(33),
                ..
            }
        )
    });
    fixture.switch_scene(Scene::EmptyRepository);
    click(cx, "overview-commits");
    settle(&page, cx, |page| {
        page.history.loaded && !page.history.busy()
    });
    assert!(cx.debug_bounds("commit-history-empty").is_some());
    assert!(cx.debug_bounds("commit-history-error").is_none());

    page.update(cx, |page, cx| page.sync_commit_summary(true, cx));
    settle(&page, cx, |page| {
        matches!(
            page.commit_summary(),
            CommitSummary::Empty { cached: false }
        )
    });
    click(cx, "commit-history-back");
    for selector in [
        "overview-commits",
        "overview-commits-heading",
        "overview-commits-count",
        "overview-commits-body",
    ] {
        assert!(cx.debug_bounds(selector).is_none(), "{selector}");
    }
    let strip = cx.debug_bounds("repository-overview").unwrap();
    let releases = cx.debug_bounds("overview-releases").unwrap();
    assert_eq!(strip.left(), releases.left());
    assert_eq!(fixture.transport.count("/repositories/42/commits?"), 2);

    fixture.switch_scene(Scene::Normal);
    page.update(cx, |page, cx| page.refresh_repository(cx));
    settle(&page, cx, |page| {
        matches!(
            page.commit_summary(),
            CommitSummary::Tip {
                count: Some(33),
                ..
            }
        )
    });
    assert!(cx.debug_bounds("overview-commits-tip").is_some());
    assert!(cx.debug_bounds("overview-commits-count").is_some());
}
