use super::*;
use crate::repository_modules::fixture::Scene;
use crate::ui::repository::{
    PageAction,
    tests::{extras_tests::ready, frames, settle},
};
use gpui::{
    Modifiers, ScrollDelta, ScrollEvent, ScrollSource, TestAppContext, VisualTestContext, point,
    px, size,
};
use std::{cell::RefCell, rc::Rc};

fn click(cx: &mut VisualTestContext, selector: &'static str) {
    let bounds = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("missing {selector}"));
    cx.simulate_click(bounds.center(), Modifiers::none());
    frames(cx);
}

fn scroll(cx: &mut VisualTestContext, selector: &'static str, delta: gpui::Pixels) {
    let position = cx.debug_bounds(selector).unwrap().center();
    cx.simulate_mouse_move(position, None, Modifiers::none());
    cx.simulate_event(ScrollEvent {
        position,
        delta: ScrollDelta::Pixels(point(px(0.0), delta)),
        source: ScrollSource::Touch,
        ..Default::default()
    });
    frames(cx);
}

#[gpui::test]
fn release_browser_reads_canonical_pages_and_preserves_list_and_detail(cx: &mut TestAppContext) {
    let (fixture, page, cx) = ready(cx, Scene::OverviewLong);
    cx.simulate_resize(size(px(880.0), px(560.0)));
    assert_eq!(fixture.transport.count("/releases?"), 0);
    frames(cx);
    click(cx, "repository-tab-releases");
    settle(&page, cx, |page| {
        page.releases.list.is_some() && !page.is_refreshing()
    });
    assert_eq!(fixture.transport.count("/repositories/42/releases?"), 0);
    assert!(cx.debug_bounds("release-row-602").is_none());
    assert!(cx.debug_bounds("release-latest").is_some());
    assert!(cx.debug_bounds("release-notes").is_some());
    assert!(cx.debug_bounds("release-assets").is_some());
    assert!(cx.debug_bounds("release-back").is_none());
    assert!(
        cx.debug_bounds("release-row-510").unwrap().top()
            > cx.debug_bounds("release-featured").unwrap().bottom()
    );
    assert!(page.read_with(cx, |page, _| matches!(
        page.releases.default_release,
        DefaultRelease::Featured {
            id: 501,
            expanded: true,
            ..
        }
    )));

    click(cx, "release-latest-toggle");
    assert!(cx.debug_bounds("release-notes").is_none());
    assert!(cx.debug_bounds("release-assets").is_none());
    assert!(cx.debug_bounds("release-row-510").is_some());
    let list = page.read_with(cx, |page, _| page.releases.list_viewport.handle.clone());
    let first_end = -list.max_offset().y;
    assert!(first_end < px(0.0));
    scroll(cx, "release-list-viewport", first_end / 2.0);
    assert!(list.offset().y < px(0.0));
    assert!(list.offset().y > first_end);
    assert_eq!(fixture.transport.count("/repositories/42/releases?"), 0);
    scroll(cx, "release-list-viewport", first_end);
    settle(&page, cx, |page| {
        page.releases.release_in_list(602).is_some()
    });
    assert_eq!(fixture.transport.count("/repositories/42/releases?"), 1);
    assert_eq!(list.offset().y, first_end);
    page.read_with(cx, |page, _| {
        let releases = &page.releases.list.as_ref().unwrap().value.releases;
        assert_eq!(
            releases.iter().filter(|release| release.id == 511).count(),
            1
        );
    });
    let end = -list.max_offset().y;
    scroll(cx, "release-list-viewport", end);
    assert_eq!(list.offset().y, end);
    click(cx, "release-row-602");
    assert!(cx.debug_bounds("release-draft").is_some());
    assert!(cx.debug_bounds("release-latest").is_none());
    assert!(cx.debug_bounds("release-no-notes").is_some());
    cx.simulate_keystrokes("enter");
    frames(cx);
    assert!(cx.debug_bounds("release-list-viewport").is_some());
    assert_eq!(list.offset().y, end);
    assert!(cx.debug_bounds("release-notes").is_none());
    let row_focus = page.read_with(cx, |page, _| page.releases.row_focus[&602].clone());
    cx.update(|window, _| assert!(row_focus.is_focused(window)));

    scroll(cx, "release-list-viewport", -end);
    click(cx, "release-row-501");
    assert!(cx.debug_bounds("release-notes").is_some());
    let detail = page.read_with(cx, |page, _| page.releases.detail_viewport.handle.clone());
    assert!(detail.max_offset().y > px(0.0));
    scroll(cx, "release-detail-viewport", -detail.max_offset().y);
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

    fixture.login_as(8, "other");
    page.update_in(cx, |page, window, cx| page.drain(window, cx));
    frames(cx);
    assert!(cx.debug_bounds("release-notes").is_none());
    assert!(cx.debug_bounds("release-assets").is_none());
    assert!(page.read_with(cx, |page, _| page.releases.selected_release().is_none()));
}

#[gpui::test]
fn release_assets_adapt_to_width_and_use_github_metadata_and_actions(cx: &mut TestAppContext) {
    let (_, page, cx) = ready(cx, Scene::Normal);
    let urls = Rc::new(RefCell::new(Vec::new()));
    let sink = urls.clone();
    page.update(cx, |page, _| {
        page.on_action(Rc::new(move |action, _, _| {
            if let PageAction::OpenExternal(url) = action {
                sink.borrow_mut().push(url);
            }
        }));
    });
    click(cx, "overview-release-version");
    settle(&page, cx, |page| {
        page.releases.selected_release().is_some() && !page.is_refreshing()
    });
    let detail = page.read_with(cx, |page, _| page.releases.detail_viewport.handle.clone());
    for (width, scale) in [(1240.0, 1.0), (500.0, 1.5)] {
        cx.simulate_resize(size(px(width), px(840.0)));
        cx.update(|window, _| window.set_scale_factor(scale));
        frames(cx);
        let center_y = |bounds: gpui::Bounds<gpui::Pixels>| bounds.center().y;
        let back = cx.debug_bounds("release-back").unwrap();
        for selector in [
            "release-back-row",
            "release-back-arrow",
            "release-back-label",
        ] {
            let expected = cx.debug_bounds(selector).unwrap();
            assert!(
                (center_y(back) - center_y(expected)).abs() <= px(1.0),
                "{selector} at {scale}×"
            );
        }
        scroll(cx, "release-detail-viewport", -detail.max_offset().y);
        let row = cx.debug_bounds("release-asset-row-801").unwrap();
        let name = cx.debug_bounds("release-asset-801").unwrap();
        let meta = cx.debug_bounds("release-asset-meta-801").unwrap();
        assert!(row.right() >= name.right() && row.right() >= meta.right());
        if width > 500.0 {
            assert!((center_y(name) - center_y(meta)).abs() <= px(1.0));
        } else {
            assert!(meta.top() >= name.bottom());
        }
        assert!(row.bottom() <= cx.debug_bounds("release-asset-row-802").unwrap().top());
        for selector in [
            "release-asset-digest-801",
            "release-asset-downloads-801",
            "release-asset-size-801",
            "release-asset-date-801",
            "release-asset-size-802",
            "release-asset-803",
        ] {
            assert!(cx.debug_bounds(selector).is_some(), "{selector}");
        }
        assert!(cx.debug_bounds("release-asset-meta-803").is_none());
    }
    click(cx, "release-asset-copy-801");
    assert_eq!(
        cx.read_from_clipboard().unwrap().text().unwrap(),
        "sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
    );
    click(cx, "release-asset-802");
    click(cx, "release-asset-801");
    click(cx, "release-asset-803");
    click(cx, "release-source-zip");
    click(cx, "release-source-tar");
    assert_eq!(
        &*urls.borrow(),
        &[
            "https://github.com/octo/ledger/releases/download/v1.0.0/ledger.zip",
            "https://github.com/octo/ledger/releases/download/v1.0.0/ledger-transaction-export.tar.gz",
            "https://api.github.com/repos/octo/ledger/zipball/v1.0.0",
            "https://api.github.com/repos/octo/ledger/tarball/v1.0.0",
        ]
    );
    click(cx, "release-back");
    assert!(cx.debug_bounds("release-notes").is_none());
}

#[gpui::test]
fn release_asset_expansion_uses_the_loaded_files_and_keeps_state_by_version(
    cx: &mut TestAppContext,
) {
    let (fixture, page, cx) = ready(cx, Scene::OverviewLong);
    cx.simulate_resize(size(px(880.0), px(560.0)));
    frames(cx);
    let urls = Rc::new(RefCell::new(Vec::new()));
    let sink = urls.clone();
    page.update(cx, |page, _| {
        page.on_action(Rc::new(move |action, _, _| {
            if let PageAction::OpenExternal(url) = action {
                sink.borrow_mut().push(url);
            }
        }));
    });
    click(cx, "repository-tab-releases");
    settle(&page, cx, |page| {
        page.releases.list.is_some() && !page.is_refreshing()
    });
    let reveal = |cx: &mut VisualTestContext, viewport: &'static str, selector: &'static str| {
        let center = cx.debug_bounds(viewport).unwrap().center().y;
        let target = cx.debug_bounds(selector).unwrap().center().y;
        scroll(cx, viewport, center - target);
    };
    let list = "release-list-viewport";
    let toggle = "release-assets-toggle";
    let reads = fixture.transport.count("/releases?");
    assert!(cx.debug_bounds("release-asset-810").is_some());
    assert!(cx.debug_bounds("release-asset-811").is_none());
    assert!(cx.debug_bounds("release-source-zip").is_some());
    assert!(cx.debug_bounds("release-source-tar").is_some());
    reveal(cx, list, toggle);
    click(cx, toggle);
    reveal(cx, list, "release-asset-839");
    click(cx, "release-asset-839");
    reveal(cx, list, toggle);
    click(cx, toggle);
    assert!(cx.debug_bounds("release-asset-811").is_none());
    reveal(cx, list, "release-source-tar");
    click(cx, "release-source-tar");
    assert_eq!(fixture.transport.count("/releases?"), reads);

    reveal(cx, list, toggle);
    click(cx, toggle);
    reveal(cx, list, "release-row-510");
    let y = cx.debug_bounds("release-row-510").unwrap().center().y;
    let x = cx.debug_bounds("release-featured").unwrap().left() + px(6.0);
    cx.simulate_click(point(x, y), Modifiers::none());
    frames(cx);
    assert!(cx.debug_bounds(toggle).is_none());
    assert!(cx.debug_bounds("release-asset-839").is_none());
    click(cx, "release-asset-910");
    click(cx, "release-back");
    assert!(cx.debug_bounds("release-asset-839").is_some());
    reveal(cx, list, "release-row-501");
    click(cx, "release-row-501");
    reveal(cx, "release-detail-viewport", "release-asset-839");
    click(cx, "release-asset-839");
    assert_eq!(fixture.transport.count("/releases?"), reads);
    assert_eq!(fixture.transport.count("/releases/501"), 0);
    assert_eq!(
        &*urls.borrow(),
        &[
            "https://github.com/octo/ledger/releases/download/v1.0.0/ledger-839.zip",
            "https://api.github.com/repos/octo/ledger/tarball/v1.0.0",
            "https://github.com/octo/ledger/releases/download/v0.510/ledger-archive.zip",
            "https://github.com/octo/ledger/releases/download/v1.0.0/ledger-839.zip",
        ]
    );
}

#[gpui::test]
fn release_browser_reads_verified_latest_outside_first_page_once(cx: &mut TestAppContext) {
    let (fixture, page, cx) = ready(cx, Scene::OverviewPartial);
    click(cx, "repository-tab-releases");
    settle(&page, cx, |page| {
        page.releases.featured_release(501).is_some()
    });
    assert!(cx.debug_bounds("release-notes").is_some());
    assert!(cx.debug_bounds("release-latest").is_some());
    assert!(cx.debug_bounds("releases-partial").is_some());
    assert!(cx.debug_bounds("release-row-601").is_some());
    assert_eq!(fixture.transport.count("/releases/501"), 1);
    click(cx, "release-latest-toggle");
    click(cx, "release-row-501");
    assert!(cx.debug_bounds("release-detail-title").is_some());
    click(cx, "release-back");
    assert!(cx.debug_bounds("release-notes").is_none());
    assert_eq!(fixture.transport.count("/releases/501"), 1);
    click(cx, "release-latest-toggle");
    assert!(cx.debug_bounds("release-notes").is_some());
    assert_eq!(fixture.transport.count("/releases/501"), 1);

    click(cx, "release-latest-toggle");
    let earlier = page.update(cx, |page, cx| {
        page.refresh_repository(cx);
        let (release, cached) = page.releases.featured_release(501).unwrap();
        assert!(cached.is_some());
        release.clone()
    });
    settle(&page, cx, |page| {
        !page.is_refreshing()
            && page
                .releases
                .featured_release(501)
                .is_some_and(|(release, cached)| {
                    cached.is_none() && !Arc::ptr_eq(release, &earlier)
                })
    });
    assert_eq!(fixture.transport.count("/releases/501"), 2);
    assert!(cx.debug_bounds("release-featured-cached").is_none());
    assert!(
        cx.debug_bounds("release-notes").is_none(),
        "refresh preserves the collapsed card"
    );
    click(cx, "release-latest-toggle");
    assert!(cx.debug_bounds("release-notes").is_some());
    assert_eq!(fixture.transport.count("/releases/501"), 2);
}

#[gpui::test]
fn release_browser_can_open_the_summary_version_outside_the_list(cx: &mut TestAppContext) {
    let (fixture, page, cx) = ready(cx, Scene::OverviewPartial);
    click(cx, "overview-release-version");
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
fn release_browser_respects_explicit_navigation_when_latest_arrives_late(cx: &mut TestAppContext) {
    use crate::ui::repository_overview::SectionState;

    for explicit in [false, true] {
        let (_, page, cx) = ready(cx, Scene::OverviewLong);
        let (overview, release_tab_focus) = page.read_with(cx, |page, _| {
            (
                page.overview().unwrap().clone(),
                page.tab_focus[RepositoryTab::ALL
                    .iter()
                    .position(|tab| *tab == RepositoryTab::Releases)
                    .unwrap()]
                .clone(),
            )
        });
        let (binding, result) = overview.update(cx, |view, cx| {
            let binding = view.binding().clone();
            let result = view.releases().clone();
            assert!(view.apply_releases(&binding, SectionState::Loading, cx));
            (binding, result)
        });
        click(cx, "repository-tab-releases");
        settle(&page, cx, |page| page.releases.list.is_some());
        assert!(cx.debug_bounds("release-notes").is_none());
        let preserved_focus = if explicit {
            click(cx, "release-row-510");
            page.read_with(cx, |page, _| page.releases.back_focus.clone().unwrap())
        } else {
            cx.update(|window, cx| window.focus(&release_tab_focus, cx));
            release_tab_focus
        };
        overview.update(cx, |view, cx| {
            assert!(view.apply_releases(&binding, result, cx))
        });
        page.update_in(cx, |page, window, cx| page.drain(window, cx));
        frames(cx);
        cx.update(|window, _| assert!(preserved_focus.is_focused(window)));
        assert_eq!(cx.debug_bounds("release-notes").is_some(), !explicit);
        if explicit {
            click(cx, "release-back");
            assert!(cx.debug_bounds("release-notes").is_none());
            assert!(cx.debug_bounds("release-latest").is_some());
        }
    }
}

#[gpui::test]
fn release_browser_does_not_infer_latest_from_visible_versions(cx: &mut TestAppContext) {
    for (scene, expected) in [
        (Scene::OverviewZero, "releases-empty"),
        (Scene::LatestUnavailable, "release-prerelease"),
    ] {
        let (_, page, cx) = ready(cx, scene);
        click(cx, "repository-tab-releases");
        settle(&page, cx, |page| page.releases.list.is_some());
        assert!(cx.debug_bounds(expected).is_some(), "{scene:?}");
        assert!(cx.debug_bounds("release-latest").is_none());
        assert!(cx.debug_bounds("release-notes").is_none());
        assert!(cx.debug_bounds("releases-error").is_none());
    }
}

#[test]
fn release_asset_sizes_use_binary_thresholds_and_one_decimal() {
    use crate::content::human_size;
    for (bytes, label) in [
        (0, "0 B"),
        (1023, "1023 B"),
        (1024, "1.0 KB"),
        (1536, "1.5 KB"),
        (1_048_575, "1.0 MB"),
        (1_048_576, "1.0 MB"),
        (61_464_560, "58.6 MB"),
        (1_610_612_736, "1.5 GB"),
    ] {
        assert_eq!(human_size(bytes), label);
    }
}
