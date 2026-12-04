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
    assert!(cx.debug_bounds("release-notes-501").is_some());
    assert!(cx.debug_bounds("release-assets-501").is_some());
    assert!(cx.debug_bounds("release-back").is_none());
    assert!(
        cx.debug_bounds("release-row-510").unwrap().top()
            > cx.debug_bounds("release-featured").unwrap().bottom()
    );
    assert!(page.read_with(cx, |page, _| {
        matches!(
            page.releases.default_release,
            DefaultRelease::Featured { id: 501, .. }
        ) && page.releases.expanded(501)
    }));

    click(cx, "release-chevron-501");
    assert!(cx.debug_bounds("release-notes-501").is_none());
    assert!(cx.debug_bounds("release-assets-501").is_none());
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
    click(cx, "release-title-602");
    assert!(cx.debug_bounds("release-draft").is_some());
    assert!(cx.debug_bounds("release-latest").is_none());
    assert!(cx.debug_bounds("release-no-notes-602").is_some());
    cx.simulate_keystrokes("enter");
    frames(cx);
    assert!(cx.debug_bounds("release-list-viewport").is_some());
    assert_eq!(list.offset().y, end);
    assert!(cx.debug_bounds("release-notes-602").is_none());
    let title_focus = page.read_with(cx, |page, _| page.releases.title_focus[&602].clone());
    cx.update(|window, _| assert!(title_focus.is_focused(window)));

    scroll(cx, "release-list-viewport", -end);
    click(cx, "release-title-501");
    assert!(cx.debug_bounds("release-notes-501").is_some());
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
    assert!(cx.debug_bounds("release-assets-501").is_some());
    assert!(detail.offset().y < px(0.0));

    fixture.login_as(8, "other");
    page.update_in(cx, |page, window, cx| page.drain(window, cx));
    frames(cx);
    assert!(cx.debug_bounds("release-notes-501").is_none());
    assert!(cx.debug_bounds("release-assets-501").is_none());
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
    let toggle = "release-assets-toggle-501";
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
    // The card's own left inset is inside the disclosure hit area, so this click expands the
    // older version without touching the already open Latest card.
    assert!(cx.debug_bounds(toggle).is_some());
    assert!(cx.debug_bounds("release-asset-839").is_some());
    assert!(cx.debug_bounds("release-asset-910").is_some());
    click(cx, "release-title-510");
    assert!(cx.debug_bounds(toggle).is_none());
    assert!(cx.debug_bounds("release-asset-839").is_none());
    click(cx, "release-asset-910");
    click(cx, "release-back");
    assert!(cx.debug_bounds("release-asset-839").is_some());
    assert!(cx.debug_bounds("release-asset-910").is_some());
    reveal(cx, list, "release-title-501");
    click(cx, "release-title-501");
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
    assert!(cx.debug_bounds("release-notes-501").is_some());
    assert!(cx.debug_bounds("release-latest").is_some());
    assert!(cx.debug_bounds("releases-partial").is_some());
    assert!(cx.debug_bounds("release-row-601").is_some());
    assert_eq!(fixture.transport.count("/releases/501"), 1);
    click(cx, "release-chevron-501");
    click(cx, "release-title-501");
    assert!(cx.debug_bounds("release-detail-title").is_some());
    click(cx, "release-back");
    assert!(cx.debug_bounds("release-notes-501").is_none());
    assert_eq!(fixture.transport.count("/releases/501"), 1);
    click(cx, "release-chevron-501");
    assert!(cx.debug_bounds("release-notes-501").is_some());
    assert_eq!(fixture.transport.count("/releases/501"), 1);

    click(cx, "release-chevron-501");
    let earlier = page.update(cx, |page, cx| {
        page.refresh_repository(cx);
        let (release, cached) = page.releases.featured_release(501).unwrap();
        assert!(
            cached.is_none(),
            "a pending refresh is not cached provenance"
        );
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
        cx.debug_bounds("release-notes-501").is_none(),
        "refresh preserves the collapsed card"
    );
    click(cx, "release-chevron-501");
    assert!(cx.debug_bounds("release-notes-501").is_some());
    assert_eq!(fixture.transport.count("/releases/501"), 2);
}

#[gpui::test]
fn release_browser_can_open_the_summary_version_outside_the_list(cx: &mut TestAppContext) {
    let (fixture, page, cx) = ready(cx, Scene::OverviewPartial);
    click(cx, "overview-release-version");
    settle(&page, cx, |page| page.releases.detail.is_some());
    assert_eq!(fixture.transport.count("/releases/501"), 1);
    assert!(cx.debug_bounds("release-detail-title").is_some());
    assert!(cx.debug_bounds("release-notes-501").is_some());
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
        assert!(cx.debug_bounds("release-notes-501").is_none());
        let preserved_focus = if explicit {
            click(cx, "release-title-510");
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
        assert_eq!(cx.debug_bounds("release-notes-501").is_some(), !explicit);
        if explicit {
            click(cx, "release-back");
            assert!(cx.debug_bounds("release-notes-501").is_none());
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
        assert!(cx.debug_bounds("release-notes-501").is_none());
        assert!(cx.debug_bounds("releases-error").is_none());
    }
}

#[gpui::test]
fn every_release_header_discloses_equally_and_hover_covers_the_whole_header(
    cx: &mut TestAppContext,
) {
    let (_, page, cx) = ready(cx, Scene::OverviewLong);
    click(cx, "repository-tab-releases");
    settle(&page, cx, |page| {
        page.releases.list.is_some() && !page.is_refreshing()
    });
    assert!(cx.debug_bounds("release-notes-501").is_some());
    assert!(cx.debug_bounds("release-no-notes-510").is_none());
    let reveal = |cx: &mut VisualTestContext, selector: &'static str| {
        let viewport = cx
            .debug_bounds("release-list-viewport")
            .unwrap_or_else(|| panic!("missing list viewport before revealing {selector}"));
        let center = viewport.center().y;
        let target = cx.debug_bounds(selector).unwrap().center().y;
        scroll(cx, "release-list-viewport", center - target);
    };

    // The disclosure hit target is the whole header, not only the title text. This is what the
    // hover fill paints, so the chevron, title and metadata respond together. Checked at the end,
    // after the scrolling interactions, so a narrow resize cannot disturb their coordinates.
    // Older, stable releases use the same header and keep independent state beside Latest.
    reveal(cx, "release-row-510");
    click(cx, "release-chevron-510");
    assert!(cx.debug_bounds("release-no-notes-510").is_some());
    assert!(cx.debug_bounds("release-asset-910").is_some());
    assert!(
        page.read_with(cx, |page, _| page.releases.expanded(501)),
        "Latest stays open while another version expands"
    );
    reveal(cx, "release-row-501");
    click(cx, "release-chevron-501");
    assert!(!page.read_with(cx, |page, _| page.releases.expanded(501)));
    assert!(page.read_with(cx, |page, _| page.releases.expanded(510)));
    assert!(cx.debug_bounds("release-asset-910").is_some());

    // The title is a separate interactive child: it opens the detail page instead of toggling,
    // and Back restores the title link's own focus rather than the disclosure handle.
    reveal(cx, "release-title-510");
    click(cx, "release-title-510");
    let title_focus = page.read_with(cx, |page, _| page.releases.title_focus[&510].clone());
    assert!(cx.debug_bounds("release-detail-title").is_some());
    assert!(cx.debug_bounds("release-back").is_some());
    click(cx, "release-back");
    assert!(cx.debug_bounds("release-no-notes-510").is_some());
    let row_focus = page.read_with(cx, |page, _| page.releases.row_focus[&510].clone());
    cx.update(|window, _| {
        assert!(
            title_focus.is_focused(window),
            "Back returns to the title link"
        );
        assert!(
            !row_focus.is_focused(window),
            "not silently to the disclosure"
        );
    });

    // A refresh rerenders the rows asynchronously; an explicit older expansion survives.
    page.update(cx, |page, cx| page.refresh_repository(cx));
    settle(&page, cx, |page| !page.is_refreshing());
    assert!(cx.debug_bounds("release-no-notes-510").is_some());
    assert!(cx.debug_bounds("release-asset-910").is_some());
    assert!(!page.read_with(cx, |page, _| page.releases.expanded(501)));

    // Header Enter/Space toggles the disclosure itself and keeps its own focus.
    reveal(cx, "release-row-501");
    let x = cx.debug_bounds("release-featured").unwrap().left() + px(6.0);
    let y = cx.debug_bounds("release-row-501").unwrap().center().y;
    assert!(!page.read_with(cx, |page, _| page.releases.expanded(501)));
    cx.simulate_click(point(x, y), Modifiers::none());
    frames(cx);
    // The pointer both focuses the disclosure and toggles it; the keyboard assertions below are
    // relative to this new state instead of assuming the click left it collapsed.
    let disclosure = page.read_with(cx, |page, _| page.releases.row_focus[&501].clone());
    cx.update(|window, _| {
        assert!(
            disclosure.is_focused(window),
            "the header owns the click focus"
        )
    });
    assert!(page.read_with(cx, |page, _| page.releases.expanded(501)));
    cx.simulate_keystrokes("enter");
    frames(cx);
    assert!(!page.read_with(cx, |page, _| page.releases.expanded(501)));
    cx.simulate_keystrokes("space");
    frames(cx);
    assert!(page.read_with(cx, |page, _| page.releases.expanded(501)));
    cx.update(|window, _| assert!(disclosure.is_focused(window)));

    // Paged-in prerelease and draft rows disclose in place too, never through a detail jump.
    let list = page.read_with(cx, |page, _| page.releases.list_viewport.handle.clone());
    scroll(cx, "release-list-viewport", -list.max_offset().y);
    settle(&page, cx, |page| {
        page.releases.release_in_list(602).is_some()
    });
    reveal(cx, "release-row-602");
    click(cx, "release-chevron-602");
    assert!(cx.debug_bounds("release-no-notes-602").is_some());
    assert!(cx.debug_bounds("release-back").is_none());
    assert!(page.read_with(cx, |page, _| page.releases.expanded(510)));

    // Wide and narrow: the whole actionable header spans the card and encloses the chevron, the
    // title and the metadata/tag rows, so hover and focus paint one coherent row.
    scroll(cx, "release-list-viewport", -list.offset().y);
    for width in [1240.0, 560.0] {
        cx.simulate_resize(size(px(width), px(840.0)));
        frames(cx);
        let card = cx.debug_bounds("release-featured").unwrap();
        let header = cx.debug_bounds("release-row-501").unwrap();
        let chevron = cx.debug_bounds("release-chevron-501").unwrap();
        let title = cx.debug_bounds("release-title-501").unwrap();
        assert!(header.left() >= card.left());
        assert!(header.right() <= card.right());
        assert!(header.left() <= chevron.left());
        assert!(header.right() > chevron.right());
        assert!(title.left() > chevron.right(), "{width}px");
        assert!(header.bottom() >= title.bottom());
        assert!(header.bottom() >= cx.debug_bounds("release-latest").unwrap().bottom());
    }
}

#[gpui::test]
fn release_cache_mark_appears_only_after_a_confirmed_failed_refresh(cx: &mut TestAppContext) {
    let (fixture, page, cx) = ready(cx, Scene::OverviewLong);
    click(cx, "repository-tab-releases");
    settle(&page, cx, |page| {
        page.releases.list.is_some() && !page.is_refreshing()
    });
    assert!(cx.debug_bounds("releases-cached").is_none());
    assert!(cx.debug_bounds("releases-retry").is_none());

    fixture.transport.fail_next_release_page();
    page.update(cx, |page, cx| {
        page.request_releases(Request::List(1), false, true, cx)
    });
    frames(cx);
    assert!(page.read_with(cx, |page, _| page.releases.busy()));
    assert!(cx.debug_bounds("releases-cached").is_none());
    assert!(cx.debug_bounds("releases-retry").is_none());
    assert!(
        cx.debug_bounds("compact-loading-Loading releases…")
            .is_some(),
        "in-flight current data keeps its loading mark"
    );
    assert!(cx.debug_bounds("release-notes-501").is_some());

    settle(&page, cx, |page| {
        page.releases.list_error.is_some() && !page.releases.busy()
    });
    assert!(cx.debug_bounds("releases-error").is_some());
    assert!(cx.debug_bounds("releases-cached").is_some());
    assert!(cx.debug_bounds("releases-retry").is_some());
    assert!(cx.debug_bounds("release-notes-501").is_some());

    // A second pending refresh hides the Cached provenance again until it fails.
    fixture.transport.fail_next_release_page();
    page.update(cx, |page, cx| {
        page.request_releases(Request::List(1), false, true, cx)
    });
    frames(cx);
    assert!(cx.debug_bounds("releases-cached").is_none());
    assert!(
        cx.debug_bounds("compact-loading-Loading releases…")
            .is_some()
    );
    settle(&page, cx, |page| {
        page.releases.list_error.is_some() && !page.releases.busy()
    });
    assert!(cx.debug_bounds("releases-cached").is_some());

    // A successful revalidation clears both the mark and the failure retry.
    click(cx, "releases-retry");
    settle(&page, cx, |page| {
        page.releases.list_error.is_none() && !page.releases.busy()
    });
    assert!(cx.debug_bounds("releases-cached").is_none());
    assert!(cx.debug_bounds("releases-retry").is_none());
    assert!(cx.debug_bounds("release-notes-501").is_some());
}

#[gpui::test]
fn featured_detail_cache_mark_follows_only_a_confirmed_failure(cx: &mut TestAppContext) {
    // The latest here is outside the first page, so the card has a real by-ID observation to
    // retain when its refresh fails.
    let (fixture, page, cx) = ready(cx, Scene::OverviewPartial);
    click(cx, "repository-tab-releases");
    settle(&page, cx, |page| {
        page.releases.featured_release(501).is_some() && !page.is_refreshing()
    });
    assert!(cx.debug_bounds("release-featured-cached").is_none());
    assert!(cx.debug_bounds("release-retry-501").is_none());
    assert!(cx.debug_bounds("release-notes-501").is_some());

    fixture.transport.fail_next_release_detail();
    page.update(cx, |page, cx| {
        page.request_releases(Request::Featured(501), false, true, cx)
    });
    frames(cx);
    assert!(cx.debug_bounds("release-featured-cached").is_none());
    assert!(cx.debug_bounds("release-retry-501").is_none());
    assert!(
        cx.debug_bounds("compact-loading-Loading releases…")
            .is_some(),
        "the pending by-ID refresh keeps a loading mark"
    );
    assert!(cx.debug_bounds("release-notes-501").is_some());

    settle(&page, cx, |page| !page.releases.busy());
    page.read_with(cx, |page, _| match &page.releases.default_release {
        DefaultRelease::Featured {
            failure, detail, ..
        } => {
            assert!(failure.is_some(), "the failed by-ID refresh is retained");
            let cached = match detail {
                Some(Ok(detail)) => detail.cached.as_deref(),
                _ => None,
            };
            assert!(cached.is_some(), "the retained by-ID value is a cache copy");
        }
        _ => panic!("the verified latest stayed featured"),
    });
    assert!(cx.debug_bounds("release-featured-cached").is_some());
    assert!(cx.debug_bounds("release-retry-501").is_some());
    assert!(cx.debug_bounds("release-notes-501").is_some());

    click(cx, "release-retry-501");
    settle(&page, cx, |page| !page.releases.busy());
    assert!(cx.debug_bounds("release-featured-cached").is_none());
    assert!(cx.debug_bounds("release-retry-501").is_none());
    assert!(cx.debug_bounds("release-notes-501").is_some());
}

#[gpui::test]
fn standalone_detail_keeps_loading_and_retains_its_value_only_after_a_failure(
    cx: &mut TestAppContext,
) {
    let (fixture, page, cx) = ready(cx, Scene::OverviewPartial);
    click(cx, "overview-release-version");
    settle(&page, cx, |page| page.releases.selected_release().is_some());
    assert!(cx.debug_bounds("release-notes-501").is_some());
    assert!(cx.debug_bounds("release-detail-cached").is_none());

    fixture.transport.fail_next_release_detail();
    page.update(cx, |page, cx| {
        page.request_releases(Request::Detail(501), false, true, cx)
    });
    frames(cx);
    // Retained content is readable during the foreground read; only a loading mark is added.
    assert!(cx.debug_bounds("release-notes-501").is_some());
    assert!(
        cx.debug_bounds("compact-loading-Loading releases…")
            .is_some(),
        "the spinner is bound to the in-flight detail request"
    );
    assert!(cx.debug_bounds("release-detail-cached").is_none());
    assert!(cx.debug_bounds("release-retry-501").is_none());

    settle(&page, cx, |page| !page.releases.busy());
    assert!(cx.debug_bounds("release-notes-501").is_some());
    assert!(cx.debug_bounds("release-detail-cached").is_some());
    assert!(cx.debug_bounds("release-retry-501").is_some());

    click(cx, "release-retry-501");
    settle(&page, cx, |page| !page.releases.busy());
    assert!(cx.debug_bounds("release-detail-cached").is_none());
    assert!(cx.debug_bounds("release-retry-501").is_none());
    assert!(cx.debug_bounds("release-notes-501").is_some());
}

#[gpui::test]
fn a_refresh_keeps_disclosure_choices_for_later_pages(cx: &mut TestAppContext) {
    let (_, page, cx) = ready(cx, Scene::OverviewLong);
    click(cx, "repository-tab-releases");
    settle(&page, cx, |page| {
        page.releases.list.is_some() && !page.is_refreshing()
    });
    let list = page.read_with(cx, |page, _| page.releases.list_viewport.handle.clone());
    scroll(cx, "release-list-viewport", -list.max_offset().y);
    settle(&page, cx, |page| {
        page.releases.release_in_list(602).is_some()
    });
    let reveal = |cx: &mut VisualTestContext, selector: &'static str| {
        let center = cx.debug_bounds("release-list-viewport").unwrap().center().y;
        let target = cx.debug_bounds(selector).unwrap().center().y;
        scroll(cx, "release-list-viewport", center - target);
    };
    reveal(cx, "release-chevron-601");
    click(cx, "release-chevron-601");
    assert!(cx.debug_bounds("release-no-notes-601").is_some());
    page.update(cx, |page, _| {
        page.releases.expanded_assets.insert(601);
    });

    // Refresh only reads the first page; the later-page choices must not be discarded.
    page.update(cx, |page, cx| page.refresh_repository(cx));
    settle(&page, cx, |page| !page.is_refreshing());
    assert!(page.read_with(cx, |page, _| page.releases.expanded(601)));
    assert!(
        page.read_with(cx, |page, _| page.releases.expanded_assets.contains(&601)),
        "the attachment disclosure choice also survives the first-page refresh"
    );

    scroll(cx, "release-list-viewport", -list.max_offset().y);
    settle(&page, cx, |page| {
        page.releases.release_in_list(601).is_some()
    });
    reveal(cx, "release-chevron-601");
    assert!(cx.debug_bounds("release-no-notes-601").is_some());
}

#[gpui::test]
fn preliminary_release_failures_are_not_shown_as_confirmed(cx: &mut TestAppContext) {
    let (_, page, cx) = ready(cx, Scene::OverviewLong);
    click(cx, "repository-tab-releases");
    settle(&page, cx, |page| {
        page.releases.list.is_some() && !page.is_refreshing()
    });
    page.update(cx, |page, _| {
        page.releases.list_error = Some(Failure::new(FailureKind::Retryable, "cache read failed"));
        page.releases.list_failure_provisional = true;
    });
    frames(cx);
    assert!(cx.debug_bounds("releases-error").is_none());
    assert!(cx.debug_bounds("releases-retry").is_none());

    page.update(cx, |page, _| {
        page.releases.list_failure_provisional = false;
        page.releases.list_failure_confirmed = true;
    });
    frames(cx);
    assert!(cx.debug_bounds("releases-error").is_some());
    assert!(cx.debug_bounds("releases-retry").is_some());
}

#[gpui::test]
fn a_confirmed_repository_fallback_offers_a_local_retry(cx: &mut TestAppContext) {
    let (_, page, cx) = ready(cx, Scene::OverviewLong);
    click(cx, "repository-tab-releases");
    settle(&page, cx, |page| {
        page.releases.list.is_some() && !page.is_refreshing()
    });
    page.update(cx, |page, _| {
        page.releases.list = None;
        page.releases.list_error = None;
        // The summary read is the only source that owns the Releases parent retry.
        page.repository_summary_error = Some("Repository unavailable.".into());
    });
    frames(cx);
    assert!(cx.debug_bounds("releases-repository-unavailable").is_some());
    assert!(
        cx.debug_bounds("releases-repository-retry").is_some(),
        "the confirmed fallback has its own Releases retry"
    );
}

#[gpui::test]
fn a_fresh_by_id_detail_does_not_inherit_a_list_failure(cx: &mut TestAppContext) {
    let (_, page, cx) = ready(cx, Scene::OverviewPartial);
    click(cx, "overview-release-version");
    settle(&page, cx, |page| page.releases.selected_release().is_some());
    assert!(cx.debug_bounds("release-notes-501").is_some());
    assert!(cx.debug_bounds("release-detail-cached").is_none());

    page.update(cx, |page, _| {
        page.releases.list_error =
            Some(Failure::new(FailureKind::Retryable, "list refresh failed"));
    });
    frames(cx);
    assert!(cx.debug_bounds("release-notes-501").is_some());
    assert!(cx.debug_bounds("release-detail-cached").is_none());
    assert!(cx.debug_bounds("release-retry-501").is_none());
}

#[gpui::test]
fn a_delayed_latest_keeps_the_users_collapsed_choice(cx: &mut TestAppContext) {
    use crate::ui::repository_overview::SectionState;

    let (_, page, cx) = ready(cx, Scene::OverviewLong);
    let overview = page.read_with(cx, |page, _| page.overview().unwrap().clone());
    let (binding, result) = overview.update(cx, |view, cx| {
        let binding = view.binding().clone();
        let result = view.releases().clone();
        assert!(view.apply_releases(&binding, SectionState::Loading, cx));
        (binding, result)
    });
    click(cx, "repository-tab-releases");
    settle(&page, cx, |page| page.releases.list.is_some());
    assert!(cx.debug_bounds("release-featured").is_none());
    let reveal = |cx: &mut VisualTestContext, selector: &'static str| {
        let center = cx.debug_bounds("release-list-viewport").unwrap().center().y;
        let target = cx.debug_bounds(selector).unwrap().center().y;
        scroll(cx, "release-list-viewport", center - target);
    };
    // Before Latest is known the row is ordinary; expand and then explicitly collapse it.
    reveal(cx, "release-chevron-501");
    click(cx, "release-chevron-501");
    assert!(page.read_with(cx, |page, _| page.releases.expanded(501)));
    click(cx, "release-chevron-501");
    assert!(!page.read_with(cx, |page, _| page.releases.expanded(501)));

    overview.update(cx, |view, cx| {
        assert!(view.apply_releases(&binding, result, cx))
    });
    page.update_in(cx, |page, window, cx| page.drain(window, cx));
    frames(cx);
    assert!(page.read_with(cx, |page, _| matches!(
        page.releases.default_release,
        DefaultRelease::Featured { id: 501, .. }
    )));
    assert!(
        !page.read_with(cx, |page, _| page.releases.expanded(501)),
        "a late Latest must not reopen the card the user collapsed"
    );
    assert!(cx.debug_bounds("release-notes-501").is_none());
}

#[gpui::test]
fn reopening_the_same_version_from_overview_updates_the_back_focus(cx: &mut TestAppContext) {
    let (_, page, cx) = ready(cx, Scene::OverviewLong);
    click(cx, "repository-tab-releases");
    settle(&page, cx, |page| {
        page.releases.featured_release(501).is_some() && !page.is_refreshing()
    });
    click(cx, "overview-release-version");
    settle(&page, cx, |page| page.releases.selected_release().is_some());
    let releases_tab = page.read_with(cx, |page, _| {
        page.tab_focus[RepositoryTab::ALL
            .iter()
            .position(|tab| *tab == RepositoryTab::Releases)
            .unwrap()]
        .clone()
    });
    let detail = page.read_with(cx, |page, _| page.releases.detail_viewport.handle.clone());
    scroll(cx, "release-detail-viewport", px(-120.0));
    let scroll_offset = detail.offset().y;
    assert!(cx.debug_bounds("release-notes-501").is_some());

    page.update(cx, |page, cx| page.select_tab(RepositoryTab::Code, cx));
    frames(cx);
    click(cx, "overview-release-version");
    frames(cx);
    // The same version is still open, with its body and scroll preserved.
    assert!(cx.debug_bounds("release-notes-501").is_some());
    assert!(cx.debug_bounds("release-back").is_some());
    assert_eq!(detail.offset().y, scroll_offset);

    click(cx, "release-back");
    frames(cx);
    cx.update(|window, _| {
        assert!(
            releases_tab.is_focused(window),
            "an overview entry has no source title handle, so Back returns to the tab"
        )
    });
}

#[gpui::test]
fn a_repository_denial_cancels_pending_release_work(cx: &mut TestAppContext) {
    let (fixture, page, cx) = ready(cx, Scene::OverviewLong);
    click(cx, "repository-tab-releases");
    settle(&page, cx, |page| {
        page.releases.list.is_some() && !page.is_refreshing()
    });
    page.update(cx, |page, cx| {
        page.releases.requested = true;
        page.releases.work = Some((Request::List(1), Work::new()));
        page.settle_releases_after_repository_error(&PageError::new(
            "This repository is not visible.",
            None,
            false,
        ));
        cx.notify();
    });
    assert!(page.read_with(cx, |page, _| page.releases.list.is_none()));
    assert!(!page.read_with(cx, |page, _| page.releases.busy()));
    frames(cx);
    assert!(cx.debug_bounds("release-row-501").is_none());

    // A late repository snapshot is not new permission: it must not restart the cache read.
    page.update(cx, |page, cx| page.sync_releases(true, cx));
    assert!(!page.read_with(cx, |page, _| page.releases.busy()));
    assert!(page.read_with(cx, |page, _| page.releases.list.is_none()));

    // The Overview version entry must not revive saved notes while access is denied.
    click(cx, "overview-release-version");
    frames(cx);
    assert!(page.read_with(cx, |page, _| { page.releases.selected_release().is_none() }));
    assert!(cx.debug_bounds("release-notes-501").is_none());

    // Starting the retry keeps the refusal in force: the old cache stays hidden and the pending
    // read is shown as loading, not as restored content.
    let reads = fixture.transport.count("/repos/octo/ledger/releases?");
    fixture.transport.fail_next_release_page();
    page.update(cx, |page, cx| {
        page.invalidate_release_refresh();
        page.sync_releases(false, cx);
    });
    // Keep the reply in the inbox (frames never drains): observe the in-flight retry while the
    // refusal still hides all old content.
    for _ in 0..600 {
        frames(cx);
        if fixture.transport.count("/repos/octo/ledger/releases?") > reads {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    assert!(page.read_with(cx, |page, _| page.releases.busy()));
    assert!(page.read_with(cx, |page, _| page.releases.denied));
    assert!(page.read_with(cx, |page, _| page.releases.list.is_none()));
    assert!(cx.debug_bounds("release-row-501").is_none());
    assert!(cx.debug_bounds("release-notes-501").is_none());
    assert!(
        cx.debug_bounds("compact-loading-Loading releases…")
            .is_some()
    );
    let after_start = fixture.transport.count("/repos/octo/ledger/releases?");
    assert_eq!(after_start, reads + 1);

    // A tab switch during the recovery may not start or restart the read.
    page.update(cx, |page, cx| page.select_tab(RepositoryTab::Code, cx));
    frames(cx);
    page.update(cx, |page, cx| page.select_tab(RepositoryTab::Releases, cx));
    frames(cx);
    assert_eq!(
        fixture.transport.count("/repos/octo/ledger/releases?"),
        after_start
    );

    // A failed recovery exposes a local Retry instead of an endless spinner.
    settle(&page, cx, |page| !page.releases.busy());
    assert!(page.read_with(cx, |page, _| page.releases.denied));
    assert!(page.read_with(cx, |page, _| page.releases.list.is_none()));
    assert!(cx.debug_bounds("releases-retry").is_some());
    assert!(
        cx.debug_bounds("compact-loading-Loading releases…")
            .is_none()
    );

    // The network success is the re-confirmation boundary: content and access return together.
    click(cx, "releases-retry");
    settle(&page, cx, |page| {
        page.releases.list.is_some() && !page.releases.busy()
    });
    assert!(!page.read_with(cx, |page, _| page.releases.denied));
    assert!(cx.debug_bounds("release-row-501").is_some());
}

#[gpui::test]
fn a_parent_refresh_hides_release_failure_feedback_until_it_settles(cx: &mut TestAppContext) {
    let (_, page, cx) = ready(cx, Scene::OverviewLong);
    click(cx, "repository-tab-releases");
    settle(&page, cx, |page| {
        page.releases.list.is_some() && !page.is_refreshing()
    });
    page.update(cx, |page, cx| {
        page.releases.requested = true;
        page.releases.work = Some((Request::List(1), Work::new()));
        page.settle_releases_after_repository_error(&PageError::new("Refresh failed.", None, true));
        cx.notify();
    });
    frames(cx);
    assert!(cx.debug_bounds("releases-cached").is_some());
    assert!(cx.debug_bounds("releases-retry").is_some());

    // A list-backed detail inherits the list's failure and its list retry selector.
    click(cx, "release-title-501");
    frames(cx);
    assert!(cx.debug_bounds("release-notes-501").is_some());
    assert!(cx.debug_bounds("release-detail-cached").is_some());
    assert!(cx.debug_bounds("releases-retry").is_some());
    assert!(cx.debug_bounds("release-retry-501").is_none());

    // The parent refresh starts: old feedback hides at once even before a Releases child request.
    page.update(cx, |page, cx| {
        page.invalidate_release_refresh();
        cx.notify();
    });
    frames(cx);
    assert!(cx.debug_bounds("release-notes-501").is_some());
    assert!(
        cx.debug_bounds("compact-loading-Loading releases…")
            .is_some()
    );
    assert!(cx.debug_bounds("release-detail-cached").is_none());
    assert!(cx.debug_bounds("releases-retry").is_none());

    // A confirmed failed parent restores the retained-data feedback.
    page.update(cx, |page, cx| {
        page.settle_releases_after_repository_error(&PageError::new("Refresh failed.", None, true));
        cx.notify();
    });
    frames(cx);
    assert!(cx.debug_bounds("release-detail-cached").is_some());
    assert!(cx.debug_bounds("releases-retry").is_some());

    // Starting the retry hides it again, and a successful list reply keeps it hidden.
    page.update(cx, |page, cx| {
        page.invalidate_release_refresh();
        page.releases.awaiting_repository = false;
        page.sync_releases(false, cx);
        cx.notify();
    });
    frames(cx);
    assert!(cx.debug_bounds("release-detail-cached").is_none());
    assert!(cx.debug_bounds("releases-retry").is_none());
    settle(&page, cx, |page| {
        !page.releases.busy() && !page.is_refreshing()
    });
    frames(cx);
    assert!(cx.debug_bounds("release-notes-501").is_some());
    assert!(cx.debug_bounds("release-detail-cached").is_none());
    assert!(cx.debug_bounds("releases-retry").is_none());
}

#[gpui::test]
fn leaving_a_collapsed_release_detail_recycles_its_reader(cx: &mut TestAppContext) {
    let (_, page, cx) = ready(cx, Scene::OverviewLong);
    click(cx, "repository-tab-releases");
    settle(&page, cx, |page| {
        page.releases.list.is_some() && !page.is_refreshing()
    });
    // Collapse Latest so the reader is created by the detail entry, not by the card.
    click(cx, "release-chevron-501");
    assert!(page.read_with(cx, |page, _| page.releases.readers.is_empty()));
    click(cx, "release-title-501");
    assert!(page.read_with(cx, |page, _| page.releases.readers.contains_key(&501)));
    click(cx, "release-back");
    assert!(
        page.read_with(cx, |page, _| page.releases.readers.is_empty()),
        "a collapsed, unseen release must not keep its parsed notes"
    );
}

#[gpui::test]
fn a_by_id_detail_keeps_its_own_feedback_through_a_parent_failure(cx: &mut TestAppContext) {
    let (fixture, page, cx) = ready(cx, Scene::OverviewPartial);
    // The verified Latest is outside the first page, so this detail comes from a by-ID read.
    click(cx, "overview-release-version");
    settle(&page, cx, |page| page.releases.selected_release().is_some());
    page.read_with(cx, |page, _| {
        assert!(
            page.releases.detail.is_some(),
            "the detail is a by-ID observation, not a list row"
        );
        assert!(page.releases.release_in_list(501).is_none());
    });
    assert!(cx.debug_bounds("release-notes-501").is_some());
    assert!(cx.debug_bounds("release-detail-cached").is_none());

    // The parent refresh starts: the old mark stays hidden while it is pending.
    page.update(cx, |page, cx| {
        page.invalidate_release_refresh();
        cx.notify();
    });
    frames(cx);
    assert!(cx.debug_bounds("release-notes-501").is_some());
    assert!(cx.debug_bounds("release-detail-cached").is_none());
    assert!(cx.debug_bounds("release-retry-501").is_none());

    // A confirmed failed parent refresh keeps the by-ID notes with its own Cached and retry.
    page.update(cx, |page, cx| {
        page.settle_releases_after_repository_error(&PageError::new("Refresh failed.", None, true));
        cx.notify();
    });
    frames(cx);
    assert!(cx.debug_bounds("release-notes-501").is_some());
    assert!(cx.debug_bounds("release-detail-cached").is_some());
    assert!(
        cx.debug_bounds("release-retry-501").is_some(),
        "a by-ID detail retries its own request, not the list"
    );
    assert!(cx.debug_bounds("releases-retry").is_none());

    // Retrying hides both marks at once and revalidates the repository first; only then is the
    // same by-ID observation re-read, so a child success can never mask a live parent error.
    let before = fixture.transport.recorded().len();
    click(cx, "release-retry-501");
    frames(cx);
    assert!(cx.debug_bounds("release-detail-cached").is_none());
    assert!(cx.debug_bounds("release-retry-501").is_none());
    settle(&page, cx, |page| {
        !page.releases.busy() && !page.is_refreshing()
    });
    // Inspect the requests issued by the click itself: the parent repository GET must precede
    // the by-ID re-read, so a child success can never mask a live parent error.
    let issued: Vec<String> = fixture.transport.recorded().split_off(before);
    let repository = issued
        .iter()
        .position(|url| url.trim_end_matches('/').ends_with("/repos/octo/ledger"))
        .unwrap_or_else(|| panic!("the Retry must re-request the repository: {issued:?}"));
    let by_id = issued
        .iter()
        .position(|url| url.contains("/releases/501"))
        .unwrap_or_else(|| panic!("the Retry must re-read the by-ID detail: {issued:?}"));
    assert!(
        repository < by_id,
        "the repository request must come before the by-ID re-read: {issued:?}"
    );
    frames(cx);
    assert!(cx.debug_bounds("release-notes-501").is_some());
    assert!(cx.debug_bounds("release-detail-cached").is_none());
    assert!(cx.debug_bounds("release-retry-501").is_none());
}

#[gpui::test]
fn a_first_releases_visit_keeps_the_repository_retry_without_marking_the_list_cached(
    cx: &mut TestAppContext,
) {
    let (fixture, page, cx) = ready(cx, Scene::OverviewLong);
    settle(&page, cx, |page| {
        !page.is_refreshing()
            && page.reader_status() == &crate::ui::repository::ReaderStatus::Showing
    });
    // On Code, the repository refresh fails while Releases was never opened.
    fixture.transport.fail_next_repository_summary();
    page.update(cx, |page, cx| page.refresh_repository(cx));
    settle(&page, cx, |page| {
        !page.is_refreshing() && page.error().is_some()
    });
    assert!(page.read_with(cx, |page, _| !page.releases.requested));

    // First visit: the list read itself succeeds, so it is live data, never a cache fallback.
    let before = fixture.transport.recorded().len();
    click(cx, "repository-tab-releases");
    settle(&page, cx, |page| {
        page.releases.list.is_some() && !page.releases.busy() && !page.is_refreshing()
    });
    assert!(cx.debug_bounds("release-row-501").is_some());
    assert!(
        cx.debug_bounds("releases-cached").is_none(),
        "a live list must not be marked cached"
    );
    assert!(cx.debug_bounds("releases-repository-unavailable").is_some());
    assert!(cx.debug_bounds("releases-repository-retry").is_some());

    // That single parent Retry revalidates the repository before any further list read.
    fixture.transport.clear_recorded();
    click(cx, "releases-repository-retry");
    settle(&page, cx, |page| {
        !page.is_refreshing() && page.error().is_none()
    });
    let issued = fixture.transport.recorded();
    let repository = issued
        .iter()
        .position(|url| url.trim_end_matches('/').ends_with("/repos/octo/ledger"))
        .unwrap_or_else(|| panic!("the retry must re-request the repository: {issued:?}"));
    let list = issued
        .iter()
        .position(|url| url.contains("/repos/octo/ledger/releases?per_page=10"))
        .unwrap_or_else(|| {
            panic!("the retry must reload the first Releases list page: {issued:?}")
        });
    assert!(
        repository < list,
        "the repository request must precede the list read: {issued:?}"
    );
    frames(cx);
    assert!(cx.debug_bounds("releases-repository-unavailable").is_none());
    assert!(cx.debug_bounds("releases-cached").is_none());
    assert!(cx.debug_bounds("release-row-501").is_some());
    let _ = before;
}

#[gpui::test]
fn a_successful_repository_and_list_show_no_release_failure_feedback(cx: &mut TestAppContext) {
    let (_, page, cx) = ready(cx, Scene::OverviewLong);
    settle(&page, cx, |page| !page.is_refreshing());
    click(cx, "repository-tab-releases");
    settle(&page, cx, |page| {
        page.releases.list.is_some() && !page.releases.busy() && !page.is_refreshing()
    });
    assert!(cx.debug_bounds("releases-repository-unavailable").is_none());
    assert!(cx.debug_bounds("releases-cached").is_none());
    assert!(cx.debug_bounds("releases-retry").is_none());
}

#[gpui::test]
fn a_code_only_branch_error_is_not_reported_as_a_release_failure(cx: &mut TestAppContext) {
    let (_, page, cx) = ready(cx, Scene::OverviewLong);
    settle(&page, cx, |page| !page.is_refreshing());
    // The summary succeeded; only Code's own selection failed and wrote the shared page error.
    page.update(cx, |page, _| {
        page.error = Some(PageError::new(
            "No branch could be selected.",
            Some(
                "GitHub returned a complete, empty branch list, so there is no commit to browse."
                    .into(),
            ),
            true,
        ));
    });
    assert!(page.read_with(cx, |page, _| page.repository_summary_error().is_none()));
    click(cx, "repository-tab-releases");
    settle(&page, cx, |page| {
        page.releases.list.is_some() && !page.releases.busy() && !page.is_refreshing()
    });
    assert!(cx.debug_bounds("release-row-501").is_some());
    assert!(
        cx.debug_bounds("releases-repository-unavailable").is_none(),
        "a Code-only branch error must not retry the repository from Releases"
    );
    assert!(cx.debug_bounds("releases-cached").is_none());
    assert!(cx.debug_bounds("releases-retry").is_none());
}

#[gpui::test]
fn an_sso_repository_denial_clears_release_content(cx: &mut TestAppContext) {
    let (_, page, cx) = ready(cx, Scene::OverviewLong);
    click(cx, "repository-tab-releases");
    settle(&page, cx, |page| {
        page.releases.list.is_some() && !page.is_refreshing()
    });
    let error = PageError::from_github_for_test(crate::domain::error::GitHubError::SsoRequired {
        authorization_url: None,
    });
    assert!(
        error.retryable && error.denied,
        "SSO stays retryable but is still an authoritative denial"
    );
    page.update(cx, |page, cx| {
        page.releases.requested = true;
        page.releases.work = Some((Request::List(1), Work::new()));
        page.settle_releases_after_repository_error(&error);
        cx.notify();
    });
    assert!(page.read_with(cx, |page, _| page.releases.list.is_none()));
    assert!(page.read_with(cx, |page, _| page.releases.denied));
    frames(cx);
    assert!(cx.debug_bounds("release-row-501").is_none());
    page.update(cx, |page, cx| page.sync_releases(true, cx));
    assert!(!page.read_with(cx, |page, _| page.releases.busy()));
    assert!(page.read_with(cx, |page, _| page.releases.list.is_none()));
}

#[gpui::test]
fn a_retained_first_page_continues_from_the_saved_generation(cx: &mut TestAppContext) {
    let (fixture, page, cx) = ready(cx, Scene::OverviewLong);
    click(cx, "repository-tab-releases");
    settle(&page, cx, |page| {
        page.releases.list.is_some() && !page.is_refreshing()
    });
    page.update(cx, |page, cx| {
        page.releases.requested = true;
        page.releases.work = Some((Request::List(1), Work::new()));
        page.settle_releases_after_repository_error(&PageError::new(
            "Repository refresh failed.",
            None,
            true,
        ));
        cx.notify();
    });
    assert!(page.read_with(cx, |page, _| {
        page.releases
            .list
            .as_ref()
            .is_some_and(|list| list.value.historical)
    }));
    frames(cx);
    assert!(cx.debug_bounds("releases-cached").is_some());
    assert!(cx.debug_bounds("releases-retry").is_some());

    // No saved page-two snapshot exists here, so continuation must report a cache miss instead of
    // appending a live page to the older page one.
    let reads = fixture.transport.count("/repositories/42/releases?");
    let list = page.read_with(cx, |page, _| page.releases.list_viewport.handle.clone());
    scroll(cx, "release-list-viewport", -list.max_offset().y);
    settle(&page, cx, |page| {
        page.releases.continuation_error.is_some() && !page.releases.busy()
    });
    assert!(cx.debug_bounds("releases-continuation-error").is_some());
    assert!(page.read_with(cx, |page, _| {
        page.releases.release_in_list(602).is_none()
    }));
    assert_eq!(fixture.transport.count("/repositories/42/releases?"), reads);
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

/// Native DirectWrite shaping for the asset digest.
///
/// The default test platform ignores requested families, so this recorder wraps the real
/// DirectWrite text system and inspects the faces it actually shaped. That proves the rendered
/// digest uses the bundled Google Sans Code family instead of a test-only style duplicate.
#[cfg(target_os = "windows")]
mod digest_fonts {
    use super::*;
    use gpui::{
        Bounds, DevicePixels, Font, FontId, FontMetrics, FontRun, GlyphId, Hsla, LineLayout,
        MissingGlyphSink, Pixels, PlatformTextSystem, RenderGlyphParams, Size, TextRenderingMode,
    };
    use std::{borrow::Cow, sync::Arc, sync::Mutex};

    #[derive(Clone, Debug)]
    struct ShapedRun {
        font_id: FontId,
        /// Byte indices in the shaped text of the glyphs DirectWrite attributed to this face.
        glyphs: Vec<usize>,
    }

    #[derive(Clone, Debug)]
    struct Shaping {
        text: String,
        runs: Vec<ShapedRun>,
    }

    struct RecordingTextSystem {
        inner: Arc<dyn PlatformTextSystem>,
        shaping: Arc<Mutex<Vec<Shaping>>>,
    }

    impl PlatformTextSystem for RecordingTextSystem {
        fn add_fonts(&self, fonts: Vec<Cow<'static, [u8]>>) -> gpui::Result<()> {
            self.inner.add_fonts(fonts)
        }

        fn set_missing_glyph_sink(&self, sink: Option<Arc<dyn MissingGlyphSink>>) {
            self.inner.set_missing_glyph_sink(sink)
        }

        fn all_font_names(&self) -> Vec<String> {
            self.inner.all_font_names()
        }

        fn font_id(&self, descriptor: &Font) -> gpui::Result<FontId> {
            self.inner.font_id(descriptor)
        }

        fn prewarm_fonts(&self, font_ids: &[FontId]) {
            self.inner.prewarm_fonts(font_ids)
        }

        fn font_metrics(&self, font_id: FontId) -> FontMetrics {
            self.inner.font_metrics(font_id)
        }

        fn typographic_bounds(
            &self,
            font_id: FontId,
            glyph_id: GlyphId,
        ) -> gpui::Result<Bounds<f32>> {
            self.inner.typographic_bounds(font_id, glyph_id)
        }

        fn advance(&self, font_id: FontId, glyph_id: GlyphId) -> gpui::Result<Size<f32>> {
            self.inner.advance(font_id, glyph_id)
        }

        fn glyph_for_char(&self, font_id: FontId, ch: char) -> Option<GlyphId> {
            self.inner.glyph_for_char(font_id, ch)
        }

        fn glyph_raster_bounds(
            &self,
            params: &RenderGlyphParams,
        ) -> gpui::Result<Bounds<DevicePixels>> {
            self.inner.glyph_raster_bounds(params)
        }

        fn rasterize_glyph(
            &self,
            params: &RenderGlyphParams,
            raster_bounds: Bounds<DevicePixels>,
        ) -> gpui::Result<(Size<DevicePixels>, Vec<u8>)> {
            self.inner.rasterize_glyph(params, raster_bounds)
        }

        fn layout_line(&self, text: &str, font_size: Pixels, runs: &[FontRun]) -> LineLayout {
            let layout = self.inner.layout_line(text, font_size, runs);
            self.shaping.lock().expect("shaping log").push(Shaping {
                text: text.to_string(),
                runs: layout
                    .runs
                    .iter()
                    .map(|run| ShapedRun {
                        font_id: run.font_id,
                        glyphs: run.glyphs.iter().map(|glyph| glyph.index).collect(),
                    })
                    .collect(),
            });
            layout
        }

        fn recommended_rendering_mode(
            &self,
            font_id: FontId,
            font_size: Pixels,
        ) -> TextRenderingMode {
            self.inner.recommended_rendering_mode(font_id, font_size)
        }

        fn glyph_dilation_for_color(&self, color: Hsla) -> u8 {
            self.inner.glyph_dilation_for_color(color)
        }
    }

    #[test]
    fn release_digest_paints_with_the_bundled_code_family() {
        let native = gpui_platform::current_platform(false).text_system();
        let shaping = Arc::new(Mutex::new(Vec::new()));
        let recorder = Arc::new(RecordingTextSystem {
            inner: native.clone(),
            shaping: shaping.clone(),
        });
        let mut app =
            TestAppContext::build_with_text_system(gpui::TestDispatcher::new(0), None, recorder);
        let (_, page, cx) = ready(&mut app, Scene::Normal);
        click(cx, "overview-release-version");
        settle(&page, cx, |page| {
            page.releases.selected_release().is_some() && !page.is_refreshing()
        });
        let detail = page.read_with(cx, |page, _| page.releases.detail_viewport.handle.clone());
        if detail.max_offset().y > px(0.0) {
            let position = cx.debug_bounds("release-detail-viewport").unwrap().center();
            cx.simulate_mouse_move(position, None, Modifiers::none());
            cx.simulate_event(ScrollEvent {
                position,
                delta: ScrollDelta::Pixels(point(px(0.0), -detail.max_offset().y)),
                source: ScrollSource::Touch,
                ..Default::default()
            });
        }
        frames(cx);

        let code = native
            .font_id(&gpui::font(crate::platform::fonts::CODE_FAMILY))
            .expect("the bundled code family resolves");
        let log = shaping.lock().expect("shaping log");
        let digest = log
            .iter()
            .rev()
            .find(|entry| entry.text.starts_with("sha256:"))
            .expect("the digest must have been shaped");
        assert!(
            digest.text.ends_with('…'),
            "truncation is preserved: {digest:?}"
        );
        for run in &digest.runs {
            for &index in &run.glyphs {
                let ch = digest.text[index..].chars().next().expect("glyph index");
                if ch.is_ascii() {
                    assert_eq!(
                        run.font_id, code,
                        "digest glyph {ch:?} must use the bundled code family"
                    );
                }
            }
        }
    }
}
