use gpui::{Modifiers, TestAppContext, VisualTestContext};
use std::cell::RefCell;

use super::*;
use crate::repository_modules::fixture::Scene;
use crate::ui::repository::tests::{frames, normal, settle};
use crate::ui::repository_overview::CommitSummary;

fn click(cx: &mut VisualTestContext, selector: &'static str) {
    let target = cx.debug_bounds(selector).expect(selector);
    cx.simulate_click(target.center(), Modifiers::none());
    frames(cx);
}

#[gpui::test]
fn commit_history_card_opens_pages_details_and_returns_to_the_existing_repository(
    cx: &mut TestAppContext,
) {
    let (fixture, page, cx) = normal(cx);
    settle(&page, cx, |page| {
        matches!(
            page.commit_summary(),
            CommitSummary::Tip {
                count: Some(31),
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
    assert!(page.read_with(cx, |page, _| matches!(page.commit_summary(), CommitSummary::Tip { count: Some(31), subject, cached: false } if subject == "Maintain ledger")));
    cx.simulate_mouse_move(tip.center(), None, Modifiers::none());
    frames(cx);
    cx.update(|window, _| {
        assert!(!window.painted_quads().iter().any(|quad| {
            quad.bounds == card.scale(window.scale_factor()) && !quad.background.is_transparent()
        }));
    });
    cx.simulate_resize(gpui::size(px(380.0), px(720.0)));
    frames(cx);
    let compact_card = cx.debug_bounds("overview-commits").unwrap();
    let strip = cx.debug_bounds("repository-overview").unwrap();
    assert_eq!(compact_card.left(), strip.left());
    assert!(compact_card.right() <= strip.right());
    cx.simulate_resize(gpui::size(px(1024.0), px(720.0)));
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
        page.history.first.is_some() && !page.history.busy()
    });
    assert_eq!(fixture.transport.count("sha=refs%2Fheads%2Fmain"), 1);
    assert_eq!(
        page.read_with(cx, |page, _| page
            .history
            .first
            .as_ref()
            .unwrap()
            .page
            .entries
            .len()),
        30
    );
    assert!(cx.debug_bounds("repository-commit-history").is_some());

    page.update(cx, |page, cx| page.history_page(2, cx));
    settle(&page, cx, |page| {
        page.history.error.is_some() && !page.history.busy()
    });
    assert!(cx.debug_bounds("commit-history-error").is_some());
    let query = page.read_with(cx, |page, _| {
        assert_eq!(page.history.current.as_ref().unwrap().query.page(), 1);
        page.history.error.as_ref().unwrap().0.clone()
    });
    page.update(cx, |page, cx| page.request_history(query, cx));
    settle(&page, cx, |page| {
        page.history
            .current
            .as_ref()
            .is_some_and(|value| value.query.page() == 2)
            && !page.history.busy()
    });
    let sha = page.read_with(cx, |page, _| {
        let entry = &page.history.current.as_ref().unwrap().page.entries[0];
        assert_eq!(entry.message, "Initialize ledger");
        entry.sha.clone()
    });
    click(cx, "commit-history-row");
    assert!(cx.debug_bounds("commit-history-detail").is_some());
    click(cx, "commit-history-open-github");
    assert!(
        matches!(actions.borrow().as_slice(), [PageAction::OpenExternal(url)] if url == &format!("https://github.com/octo/ledger/commit/{sha}"))
    );
    click(cx, "commit-history-back");
    assert!(cx.debug_bounds("commit-history-list").is_some());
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
        page.history.first.is_some()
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
        page.read_with(cx, |page, _| page
            .history
            .current
            .as_ref()
            .unwrap()
            .page
            .entries[0]
            .subject()
            .to_string()),
        "Polish the documentation"
    );

    fixture.login_as(7, "other");
    frames(cx);
    assert!(cx.debug_bounds("commit-history-row").is_none());
    assert!(page.read_with(cx, |page, _| page.history.current.is_none()));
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
                count: Some(31),
                ..
            }
        )
    });
    fixture.switch_scene(Scene::EmptyRepository);
    click(cx, "overview-commits");
    settle(&page, cx, |page| {
        page.history.first.is_some() && !page.history.busy()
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
                count: Some(31),
                ..
            }
        )
    });
    assert!(cx.debug_bounds("overview-commits-tip").is_some());
    assert!(cx.debug_bounds("overview-commits-count").is_some());
}
