use super::*;
use crate::repository_modules::fixture::Scene;
use crate::ui::repository::{
    PageAction,
    tests::{extras_tests::ready, frames, settle},
};
use gpui::{Modifiers, TestAppContext, point, px, size};
use std::{cell::RefCell, rc::Rc};

#[gpui::test]
fn release_browser_reads_canonical_pages_and_preserves_list_and_detail(cx: &mut TestAppContext) {
    let (fixture, page, cx) = ready(cx, Scene::OverviewLong);
    cx.simulate_resize(size(px(880.0), px(560.0)));
    assert_eq!(fixture.transport.count("/releases?"), 0);
    frames(cx);
    let tab = cx.debug_bounds("repository-tab-releases").unwrap();
    cx.simulate_click(tab.center(), Modifiers::none());
    settle(&page, cx, |page| {
        page.releases.list.is_some() && !page.is_refreshing()
    });
    assert_eq!(fixture.transport.count("/repositories/42/releases?"), 0);
    assert!(cx.debug_bounds("release-row-501").is_some());
    assert!(cx.debug_bounds("release-row-602").is_none());
    assert!(cx.debug_bounds("release-latest").is_some());
    let list = page.read_with(cx, |page, _| page.releases.list_viewport.handle.clone());
    assert!(list.max_offset().y > px(0.0));
    let first_end = -list.max_offset().y;
    list.set_offset(point(px(0.0), first_end));
    frames(cx);
    let load_more = cx.debug_bounds("releases-load-more").unwrap();
    cx.simulate_click(load_more.center(), Modifiers::none());
    settle(&page, cx, |page| {
        page.releases.release_in_list(602).is_some()
    });
    assert_eq!(fixture.transport.count("/repositories/42/releases?"), 1);
    assert_eq!(list.offset().y, first_end);
    let offset = -list.max_offset().y;
    list.set_offset(point(px(0.0), offset));
    frames(cx);
    let last = cx
        .debug_bounds("release-row-602")
        .expect("draft on the canonical second page");
    cx.simulate_click(last.center(), Modifiers::none());
    frames(cx);
    assert!(cx.debug_bounds("release-draft").is_some());
    assert!(cx.debug_bounds("release-latest").is_none());
    assert!(cx.debug_bounds("release-no-notes").is_some());
    cx.simulate_keystrokes("enter");
    frames(cx);
    assert!(cx.debug_bounds("release-list-viewport").is_some());
    assert_eq!(list.offset().y, offset);
    assert!(page.read_with(cx, |page, _| page.releases.selection.is_none()));

    list.set_offset(point(px(0.0), px(0.0)));
    frames(cx);
    let latest = cx.debug_bounds("release-row-501").unwrap();
    cx.simulate_click(latest.center(), Modifiers::none());
    let urls = Rc::new(RefCell::new(Vec::new()));
    let sink = urls.clone();
    page.update(cx, |page, _| {
        page.on_action(Rc::new(move |action, _, _| {
            if let PageAction::OpenExternal(url) = action {
                sink.borrow_mut().push(url);
            }
        }))
    });
    frames(cx);
    assert!(cx.debug_bounds("release-notes").is_some());
    let detail = page.read_with(cx, |page, _| page.releases.detail_viewport.handle.clone());
    assert!(detail.max_offset().y > px(0.0));
    let end = -detail.max_offset().y;
    detail.set_offset(point(px(0.0), end));
    frames(cx);
    let unavailable = cx.debug_bounds("release-asset-802").unwrap();
    cx.simulate_click(unavailable.center(), Modifiers::none());
    let asset = cx.debug_bounds("release-asset-801").unwrap();
    cx.simulate_click(asset.center(), Modifiers::none());
    frames(cx);
    assert_eq!(
        &*urls.borrow(),
        &["https://github.com/octo/ledger/releases/download/v1.0.0/ledger.zip"]
    );
    assert_eq!(fixture.transport.count("/releases/501"), 0);
    page.update(cx, |page, cx| page.select_tab(RepositoryTab::Code, cx));
    frames(cx);
    assert!(cx.debug_bounds("repository-tree-viewport").is_some());
    let list_reads = fixture.transport.count("/repos/octo/ledger/releases?");
    page.update(cx, |page, cx| {
        page.refresh_repository(cx);
        page.select_branch("feature/docs-polish", cx);
    });
    settle(&page, cx, |page| !page.is_refreshing());
    assert_eq!(
        fixture.transport.count("/repos/octo/ledger/releases?"),
        list_reads + 1
    );
    page.update(cx, |page, cx| page.select_tab(RepositoryTab::Releases, cx));
    frames(cx);
    assert!(cx.debug_bounds("release-assets").is_some());
    assert!(detail.offset().y < px(0.0));
    assert!(
        cx.debug_bounds("release-back").unwrap().bottom()
            <= cx.debug_bounds("release-detail-viewport").unwrap().top()
    );

    fixture.login_as(8, "other");
    page.update_in(cx, |page, window, cx| page.drain(window, cx));
    frames(cx);
    assert!(cx.debug_bounds("release-notes").is_none());
    assert!(cx.debug_bounds("release-assets").is_none());
    assert!(page.read_with(cx, |page, _| page.releases.selected_release().is_none()));
}

#[gpui::test]
fn release_browser_can_open_the_summary_version_outside_the_list(cx: &mut TestAppContext) {
    let (fixture, page, cx) = ready(cx, Scene::OverviewPartial);
    let summary = cx.debug_bounds("overview-release-version").unwrap();
    cx.simulate_click(summary.center(), Modifiers::none());
    settle(&page, cx, |page| page.releases.detail.is_some());
    assert_eq!(fixture.transport.count("/releases/501"), 1);
    assert!(cx.debug_bounds("release-detail-title").is_some());
    assert!(cx.debug_bounds("release-notes").is_some());
    cx.simulate_keystrokes("enter");
    frames(cx);
    assert!(cx.debug_bounds("releases-partial").is_some());
    assert!(cx.debug_bounds("release-row-501").is_none());
}

#[gpui::test]
fn release_browser_distinguishes_empty_prerelease_and_sso_partial(cx: &mut TestAppContext) {
    for (scene, expected) in [
        (Scene::OverviewZero, "releases-empty"),
        (Scene::LatestUnavailable, "release-prerelease"),
        (Scene::OverviewPartial, "releases-partial"),
    ] {
        let (_, page, cx) = ready(cx, scene);
        page.update(cx, |page, cx| page.select_tab(RepositoryTab::Releases, cx));
        settle(&page, cx, |page| page.releases.list.is_some());
        assert!(cx.debug_bounds(expected).is_some(), "{scene:?}");
        if scene != Scene::OverviewPartial {
            assert!(cx.debug_bounds("release-latest").is_none());
        }
        assert!(cx.debug_bounds("releases-error").is_none());
    }
}
