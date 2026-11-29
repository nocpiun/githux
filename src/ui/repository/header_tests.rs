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

/// The branch selector scopes only Code, so it lives inside the Code content and
/// is absent on every other tab. The tab strip keeps one line at narrow widths, so
/// its active underline stays on the strip's own bottom border.
#[gpui::test]
fn branch_selector_belongs_to_code_and_the_tab_strip_stays_on_one_line(
    cx: &mut gpui::TestAppContext,
) {
    let (_fixture, page, cx) = normal(cx);
    for width in [1240.0, 900.0, 680.0, 560.0] {
        cx.simulate_resize(gpui::size(px(width), px(720.0)));
        frames(cx);
        let strip = cx.debug_bounds("repository-tabs").expect("tab strip");
        let toolbar = cx
            .debug_bounds("repository-code-toolbar")
            .expect("Code keeps its own toolbar");
        let picker = cx
            .debug_bounds("repository-branch")
            .expect("the branch selector is drawn for Code");
        let tree = cx.debug_bounds("repository-tree-column").unwrap();
        // The selector is below the tab strip and above the files, never inside the strip.
        assert!(
            picker.top() >= strip.bottom(),
            "{width}: the selector sits under the tab strip"
        );
        assert!(
            toolbar.bottom() <= tree.top() + px(0.5),
            "{width}: the toolbar precedes the Code columns"
        );
        assert!(
            picker.right() <= px(width) + px(0.5),
            "{width}: the selector stays inside the window"
        );
        // One line: every tab shares the strip's vertical centre, and the active band sits on the
        // strip's own bottom border rather than between two wrapped rows.
        let band = page
            .read_with(cx, |page, _| page.tab_underline_rect())
            .expect("a measured strip paints its band");
        // The strip's 1px bottom border is inside its box, so the band's bottom edge is exactly
        // that border's top. A wrapped strip would put the band between two tab rows instead.
        let gap = strip.bottom() - band.bottom();
        assert!(
            gap >= px(0.0) && gap <= px(1.0) + px(0.01),
            "{width}: the band rests on the strip's border (gap {gap:?})"
        );
        for tab in [
            "repository-tab-code",
            "repository-tab-issues",
            "repository-tab-pulls",
            "repository-tab-releases",
            "repository-tab-settings",
        ] {
            let bounds = cx.debug_bounds(tab).expect("every tab is drawn");
            assert!(
                bounds.top() >= strip.top()
                    && bounds.bottom() <= strip.bottom()
                    && (band.bottom() - bounds.bottom()).abs() <= px(0.01),
                "{width}: {tab} stays on the single tab row"
            );
            assert!(
                bounds.right() <= px(width) + px(0.5),
                "{width}: {tab} stays inside the window"
            );
        }
    }
    // Issues and Pull requests are not branch-scoped, so the selector is absent there.
    page.update(cx, |page, cx| page.select_tab(RepositoryTab::Issues, cx));
    frames(cx);
    assert!(cx.debug_bounds("repository-issues").is_some());
    assert!(cx.debug_bounds("repository-branch").is_none());
    assert!(cx.debug_bounds("repository-code-toolbar").is_none());
    page.update(cx, |page, cx| {
        page.select_tab(RepositoryTab::PullRequests, cx)
    });
    frames(cx);
    assert!(cx.debug_bounds("repository-branch").is_none());
    page.update(cx, |page, cx| page.select_tab(RepositoryTab::Code, cx));
    frames(cx);
    assert!(cx.debug_bounds("repository-branch").is_some());
}
