use gpui::{Modifiers, TestAppContext, VisualTestContext};
use std::cell::RefCell;

use super::*;
use crate::repository_modules::fixture::Scene;
use crate::ui::repository::tests::{frames, normal, settle};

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
    let card = cx.debug_bounds("overview-commits").expect("Commits card");
    let releases = cx
        .debug_bounds("overview-releases")
        .expect("Releases summary");
    let people = cx
        .debug_bounds("overview-contributors")
        .expect("Contributors summary");
    assert!(card.left() < releases.left() && card.left() < people.left());
    assert_eq!(fixture.transport.count("/repositories/42/commits?"), 0);
    fixture.switch_scene(Scene::CommitPageFailure);
    let actions = Rc::new(RefCell::new(Vec::new()));
    page.update(cx, |page, _| {
        let actions = actions.clone();
        page.on_action(Rc::new(move |action, _, _| {
            actions.borrow_mut().push(action)
        }));
    });

    click(cx, "overview-commits");
    settle(&page, cx, |page| {
        page.history.first.is_some() && !page.history.busy()
    });
    assert_eq!(fixture.transport.count("sha=refs%2Fheads%2Fmain"), 1);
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
    assert_eq!(
        page.read_with(cx, |page, _| page.selected_branch().map(str::to_owned)),
        Some("main".into())
    );

    page.update(cx, |page, cx| page.select_branch("feature/docs-polish", cx));
    fixture.switch_scene(Scene::Delayed);
    click(cx, "overview-commits");
    assert!(
        cx.debug_bounds("compact-loading-Loading commits…")
            .is_some()
    );
    settle(&page, cx, |page| {
        page.history.first.is_some() && !page.history.busy()
    });
    assert_eq!(
        fixture
            .transport
            .count("sha=refs%2Fheads%2Ffeature%2Fdocs-polish"),
        1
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
fn commit_history_refresh_moves_from_confirmed_empty_to_current_ref(cx: &mut TestAppContext) {
    let (fixture, page, cx) = normal(cx);
    fixture.switch_scene(Scene::EmptyRepository);
    click(cx, "overview-commits");
    settle(&page, cx, |page| {
        page.history.first.is_some() && !page.history.busy()
    });
    assert!(cx.debug_bounds("commit-history-empty").is_some());
    assert!(cx.debug_bounds("commit-history-error").is_none());
    assert_eq!(fixture.transport.count("/repositories/42/commits?"), 1);
    fixture.switch_scene(Scene::Normal);
    page.update(cx, |page, cx| page.refresh_commit_history(cx));
    settle(&page, cx, |page| !page.history.busy());
    assert!(cx.debug_bounds("commit-history-row").is_some());
    assert!(cx.debug_bounds("commit-history-empty").is_none());
    assert_eq!(fixture.transport.count("/repositories/42/commits?"), 1);
}
