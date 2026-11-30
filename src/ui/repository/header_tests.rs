//! Measure the two rendered header boxes, including the reader action and path.

use gpui::{Entity, TestAppContext, VisualTestContext, px};

use super::{Fixture, activate, frames, normal, open, settle};
use super::{ReaderStatus, RepositoryNavigation, RepositoryPage, RepositoryTab, Selection};
use crate::repository_modules::fixture::Scene;

fn aligned_headers(cx: &mut VisualTestContext) -> gpui::Bounds<gpui::Pixels> {
    frames(cx);
    let tree = cx.debug_bounds("repository-tree-header").unwrap();
    let reader = cx.debug_bounds("repository-reader-header").unwrap();
    assert_eq!(tree.origin.y, reader.origin.y, "headers start together");
    assert_eq!(tree.bottom(), reader.bottom(), "bottom borders share a y");
    assert_eq!(tree.size.height, reader.size.height);
    for selector in ["repository-commit", "repository-selected-path"] {
        let content = cx.debug_bounds(selector).unwrap();
        assert!(
            content.top() >= reader.top(),
            "{selector} starts inside header"
        );
        assert!(
            content.bottom() <= reader.bottom(),
            "{selector} fits header"
        );
    }
    reader
}

fn select_source(page: &Entity<RepositoryPage>, cx: &mut VisualTestContext) {
    page.update(cx, |page, cx| page.toggle_directory("src", cx));
    settle(page, cx, |page| page.tree("src").is_some());
    page.update(cx, |page, cx| page.select_file("src/main.rs", cx));
}

#[gpui::test]
fn code_header_borders_align_with_readme_source_long_path_and_scaled_text(cx: &mut TestAppContext) {
    let (_fixture, page, cx) = normal(cx);
    for rem_size in [16.0, 20.0] {
        cx.update(|window, _| window.set_rem_size(px(rem_size)));
        for scale in [1.0, 1.25, 1.5, 2.0] {
            cx.update(|window, _| window.set_scale_factor(scale));
            for width in [1240.0, 820.0, 560.0] {
                cx.simulate_resize(gpui::size(px(width), px(720.0)));
                aligned_headers(cx);
            }
        }
    }
    select_source(&page, cx);
    settle(&page, cx, |page| {
        page.reader_status() == &ReaderStatus::Showing
    });
    let reader = aligned_headers(cx);
    let action = cx.debug_bounds("repository-back-to-readme").unwrap();
    assert!(action.top() >= reader.top() && action.bottom() <= reader.bottom());

    // Layout-only stress: keep the real source reader/action mounted and replace
    // its displayed selection with a long unbroken repository-relative path.
    page.update(cx, |page, cx| {
        page.selection = Selection::File(format!("docs/{}/source.rs", "long-segment".repeat(30)));
        cx.notify();
    });
    let reader = aligned_headers(cx);
    let path = cx.debug_bounds("repository-selected-path").unwrap();
    assert!(path.left() >= reader.left() && path.right() <= reader.right());
}

#[gpui::test]
fn code_header_borders_stay_aligned_through_loading_failure_and_retry(cx: &mut TestAppContext) {
    let fixture = Fixture::new(Scene::FileFailure);
    fixture.login(1);
    let (page, cx) = open(cx, &fixture, RepositoryNavigation::default());
    activate(&page, cx);
    settle(&page, cx, |page| {
        page.reader_status() == &ReaderStatus::Showing
    });
    aligned_headers(cx);
    select_source(&page, cx);
    assert_eq!(
        page.read_with(cx, |page, _| page.reader_status().clone()),
        ReaderStatus::Loading
    );
    aligned_headers(cx);
    settle(&page, cx, |page| {
        matches!(page.reader_status(), ReaderStatus::ContentFailed(_))
    });
    assert!(cx.debug_bounds("repository-content-error").is_some());
    aligned_headers(cx);
    page.update(cx, |page, cx| page.retry_reader(cx));
    aligned_headers(cx);
    settle(&page, cx, |page| {
        page.reader_status() == &ReaderStatus::Showing
    });
    aligned_headers(cx);
    page.update(cx, |page, cx| page.show_readme(cx));
    settle(&page, cx, |page| {
        page.reader_status() == &ReaderStatus::Showing
    });
    aligned_headers(cx);
    assert!(fixture.transport.mismatches().is_empty());
}

/// The branch selector scopes only Code, so it is the section tabs' trailing accessory there and
/// absent on every other tab. One row, one baseline: the browsing columns start directly under the
/// strip, no row exists only for the selector, and the shared band rests on the strip's border.
#[gpui::test]
fn the_branch_selector_trails_the_tabs_and_the_strip_stays_one_row(cx: &mut gpui::TestAppContext) {
    let (_fixture, page, cx) = normal(cx);
    const TABS: [&str; 5] = [
        "repository-tab-code",
        "repository-tab-issues",
        "repository-tab-pulls",
        "repository-tab-releases",
        "repository-tab-settings",
    ];
    for width in [1240.0, 900.0, 680.0, 560.0] {
        cx.simulate_resize(gpui::size(px(width), px(720.0)));
        frames(cx);
        let strip = cx.debug_bounds("repository-tabs").expect("tab strip");
        let picker = cx
            .debug_bounds("repository-branch")
            .expect("the branch selector is drawn for Code");
        // No row exists only for the selector: it shares the tab strip's own row.
        assert!(
            picker.top() >= strip.top() && picker.bottom() <= strip.bottom(),
            "{width}: the selector shares the tab row ({picker:?} in {strip:?})"
        );
        // There is no separate toolbar row between the strip and the browsing area.
        assert!(
            cx.debug_bounds("repository-code-toolbar").is_none(),
            "{width}: no dedicated selector row"
        );
        let tree = cx.debug_bounds("repository-tree-column").unwrap();
        assert!(
            (tree.top() - strip.bottom()).abs() <= px(0.5),
            "{width}: Code starts at the strip's baseline ({tree:?} vs {strip:?})"
        );
        // The selector stays inside the window and after every tab, at both widths.
        assert!(
            picker.right() <= px(width) + px(0.5),
            "{width}: the selector stays inside the window"
        );
        for tab in TABS {
            let bounds = cx.debug_bounds(tab).expect("every tab is drawn");
            assert!(
                bounds.right() <= picker.left() + px(0.5),
                "{width}: {tab} precedes the trailing selector ({bounds:?} vs {picker:?})"
            );
        }
        // No tab draws a border in any state, so the shared band (derived from the tab's own box)
        // is exactly the tab's own left edge and width, not inset by a reserved 1px ring.
        let probe = page
            .read_with(cx, |page, _| page.tab_probe_rect(0))
            .expect("the selected tab reports its own box");
        let code_tab = cx.debug_bounds("repository-tab-code").expect("code tab");
        let tolerance = px(0.5);
        assert!(
            (probe.left() - code_tab.left()).abs() <= tolerance
                && (probe.size.width - code_tab.size.width).abs() <= tolerance,
            "{width}: the band covers the tab's whole box ({probe:?} vs {code_tab:?})"
        );
        // One line: every tab shares the strip's vertical centre, and the active band sits on the
        // strip's own bottom border rather than between two wrapped rows.
        let band = page
            .read_with(cx, |page, _| page.tab_underline_rect())
            .expect("a measured strip paints its band");
        let gap = strip.bottom() - band.bottom();
        assert!(
            gap >= px(0.0) && gap <= px(1.0) + px(0.01),
            "{width}: the band rests on the strip's border (gap {gap:?})"
        );
        for tab in TABS {
            let bounds = cx.debug_bounds(tab).expect("every tab is drawn");
            assert!(
                bounds.top() >= strip.top()
                    && bounds.bottom() <= strip.bottom()
                    && (band.bottom() - bounds.bottom()).abs() <= px(0.01),
                "{width}: {tab} stays on the single tab row"
            );
        }
        // The compact form exists so five labels survive beside the selector; it is still the same
        // one selector, not a second control.
        let compact = width < 760.0;
        let expect = if compact { 132.0 } else { 220.0 };
        assert!(
            (f32::from(picker.size.width) - expect).abs() <= 0.5,
            "{width}: selector width follows the compact rule ({} vs {expect})",
            picker.size.width
        );
    }
    // Issues and Pull requests are not branch-scoped, so the selector is absent there.
    page.update(cx, |page, cx| page.select_tab(RepositoryTab::Issues, cx));
    frames(cx);
    assert!(cx.debug_bounds("repository-issues").is_some());
    assert!(cx.debug_bounds("repository-branch").is_none());
    assert!(cx.debug_bounds("repository-branch-accessory").is_none());
    page.update(cx, |page, cx| {
        page.select_tab(RepositoryTab::PullRequests, cx)
    });
    frames(cx);
    assert!(cx.debug_bounds("repository-branch").is_none());
    page.update(cx, |page, cx| page.select_tab(RepositoryTab::Code, cx));
    frames(cx);
    assert!(cx.debug_bounds("repository-branch").is_some());
}

/// A retained branch snapshot after a failed revalidation is a compact mark beside the selector.
/// It must not widen the tabs row, wrap the accessory, lift the shared band off the strip's border
/// or cover a tab, even at narrow widths.
#[gpui::test]
fn a_cached_branch_failure_stays_a_compact_mark_inside_the_tab_row(cx: &mut gpui::TestAppContext) {
    use crate::data::repository_cache::{RepositoryCacheOrigin, RepositoryCacheProvenance};
    use crate::domain::cache::CacheCompleteness;

    let (_fixture, page, cx) = normal(cx);
    page.update(cx, |page, cx| {
        page.cache_failures[1] = true;
        page.branches_provenance = Some(RepositoryCacheProvenance {
            origin: RepositoryCacheOrigin::Snapshot,
            fetched_at_ms: 0,
            verified_at_ms: crate::data::reader_image_cache::now_ms() - 60_000,
            completeness: CacheCompleteness::Complete,
            revalidation_failed: true,
        });
        cx.notify();
    });
    let mut extras: Vec<f32> = Vec::new();
    for width in [1240.0, 760.0, 680.0, 560.0] {
        cx.simulate_resize(gpui::size(px(width), px(720.0)));
        frames(cx);
        let strip = cx.debug_bounds("repository-tabs").expect("tab strip");
        let accessory = cx
            .debug_bounds("repository-branch-accessory")
            .expect("the branch accessory is drawn for Code");
        let cached = cx
            .debug_bounds("repository-branches-cached")
            .expect("the retained snapshot keeps its marker");
        let retry = cx
            .debug_bounds("repository-refresh-branches")
            .expect("the retained snapshot keeps its scoped retry");
        // One row: the strip stays within the tab row's height (its own 1px baseline plus the
        // small control padding), and that extra height is identical at every width, so the cached
        // mark never wraps the accessory into a second row.
        let tab = cx.debug_bounds("repository-tab-code").expect("code tab");
        let extra = f32::from(strip.size.height - tab.size.height);
        assert!(
            extra <= 4.0,
            "{width}: the cached mark must not add a second row ({strip:?} vs {tab:?})"
        );
        extras.push(extra);
        assert!(
            extras.iter().all(|first| (first - extra).abs() <= 0.01),
            "{width}: the row height must not change with width ({extras:?})"
        );
        assert!(
            cached.top() >= strip.top() && cached.bottom() <= strip.bottom(),
            "{width}: the cached mark stays inside the tab row"
        );
        assert!(
            retry.top() >= strip.top() && retry.bottom() <= strip.bottom(),
            "{width}: the retry mark stays inside the tab row"
        );
        // The accessory stays inside the strip and after every tab: the tabs keep their own width
        // and nothing overlaps the trailing controls.
        assert!(
            accessory.right() <= strip.right() + px(0.5),
            "{width}: the accessory stays inside the strip ({accessory:?} vs {strip:?})"
        );
        for selector in [
            "repository-tab-code",
            "repository-tab-issues",
            "repository-tab-pulls",
            "repository-tab-releases",
            "repository-tab-settings",
        ] {
            let bounds = cx.debug_bounds(selector).expect("every tab is drawn");
            assert!(
                bounds.right() <= accessory.left() + px(0.5),
                "{width}: {selector} is not covered by the accessory"
            );
        }
        // The single baseline still holds under the selected tab.
        let band = page
            .read_with(cx, |page, _| page.tab_underline_rect())
            .expect("a measured strip paints its band");
        let gap = strip.bottom() - band.bottom();
        assert!(
            gap >= px(0.0) && gap <= px(1.0) + px(0.01),
            "{width}: the band still rests on the strip's border (gap {gap:?})"
        );
    }
}
