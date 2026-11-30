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

/// Ely registers the **painted** `Select` trigger under this debug selector. The Code tab draws
/// exactly one field, so these bounds are the actual clickable branch control rather than the
/// wrapper that used to reserve its width.
const BRANCH_TRIGGER: &str = "field-root";

/// The branch selector scopes only Code, so it is the section tabs' trailing accessory there and
/// absent on every other tab. One row, one baseline: the browsing columns start directly under the
/// strip, no row exists only for the selector, and the shared band rests on the strip's border.
///
/// The geometry is measured on the painted trigger itself: it must end on the same trailing inset
/// as the header's own actions, and that inset must not move with the branch label's width.
#[gpui::test]
fn the_branch_selector_paints_at_the_header_inset_and_the_strip_stays_one_row(
    cx: &mut gpui::TestAppContext,
) {
    let (_fixture, page, cx) = normal(cx);
    const TABS: [&str; 5] = [
        "repository-tab-code",
        "repository-tab-issues",
        "repository-tab-pulls",
        "repository-tab-releases",
        "repository-tab-settings",
    ];
    let mut short_widths: Vec<(f32, f32)> = Vec::new();
    for width in [1240.0, 900.0, 760.0, 680.0, 560.0] {
        cx.simulate_resize(gpui::size(px(width), px(720.0)));
        frames(cx);
        let strip = cx.debug_bounds("repository-tabs").expect("tab strip");
        let trigger = cx
            .debug_bounds(BRANCH_TRIGGER)
            .expect("the painted branch trigger is drawn for Code");
        let slot = cx
            .debug_bounds("repository-branch")
            .expect("the branch selector is drawn for Code");
        // The header's own rightmost control carries the same `px_5` side inset.
        let header_action = cx
            .debug_bounds("repository-refresh-all")
            .expect("the header's trailing action");
        // The painted control is its own box: no empty wrapper widens the measurement below.
        for (edge, trigger_edge, slot_edge) in [
            ("left", trigger.left(), slot.left()),
            ("right", trigger.right(), slot.right()),
            ("top", trigger.top(), slot.top()),
            ("bottom", trigger.bottom(), slot.bottom()),
        ] {
            assert!(
                (trigger_edge - slot_edge).abs() <= px(0.5),
                "{width}: the trigger's {edge} is the slot's ({trigger_edge:?} vs {slot_edge:?})"
            );
        }
        // The clickable control ends on the same side inset as the rest of the repository header.
        assert!(
            (trigger.right() - header_action.right()).abs() <= px(0.5),
            "{width}: the selector shares the header's trailing inset \
             ({trigger:?} vs {header_action:?})"
        );
        // Wide and narrow modes only bound the selector; the painted control hugs its own label.
        let cap = if width < 760.0 { 132.0 } else { 220.0 };
        let painted = f32::from(trigger.size.width);
        assert!(
            painted <= cap + 0.5,
            "{width}: the selector stays within the compact cap ({painted} vs {cap})"
        );
        short_widths.push((width, painted));
        // No row exists only for the selector: it shares the tab strip's own row.
        assert!(
            trigger.top() >= strip.top() && trigger.bottom() <= strip.bottom(),
            "{width}: the selector shares the tab row ({trigger:?} in {strip:?})"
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
        for tab in TABS {
            let bounds = cx.debug_bounds(tab).expect("every tab is drawn");
            assert!(
                bounds.right() <= trigger.left() + px(0.5),
                "{width}: {tab} precedes the trailing selector ({bounds:?} vs {trigger:?})"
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
    }
    // The short label really is a hugging control, not a fixed reserve: at every width it stops
    // short of the cap, so the inset above is the control's own trailing edge.
    for (width, painted) in &short_widths {
        let cap = if *width < 760.0 { 132.0 } else { 220.0 };
        assert!(
            *painted <= cap - 8.0,
            "{width}: a short branch name must not fill the cap ({painted} vs {cap})"
        );
    }
    // Layout-only stress: the same real page, list and painted trigger with a long branch label.
    // It clamps at the cap instead of pushing the tabs or sliding the trailing edge.
    let long = "feature/a-very-long-branch-name-for-narrow-window-and-tooltip-acceptance";
    page.update(cx, |page, cx| {
        let outcome = page.branches.as_mut().expect("the fixture listed branches");
        let head = outcome.branches[0].observed_commit.clone();
        outcome.branches.push(crate::domain::repository::Branch {
            name: crate::domain::repository::DynamicRef::new(long).expect("valid ref"),
            observed_commit: head,
            protected: false,
        });
        page.branch.as_mut().expect("a resolved branch").name = long.to_string();
        cx.notify();
    });
    for width in [1240.0, 560.0] {
        cx.simulate_resize(gpui::size(px(width), px(720.0)));
        frames(cx);
        let strip = cx.debug_bounds("repository-tabs").expect("tab strip");
        let trigger = cx
            .debug_bounds(BRANCH_TRIGGER)
            .expect("the painted trigger keeps drawing the long label");
        let header_action = cx
            .debug_bounds("repository-refresh-all")
            .expect("the header's trailing action");
        assert!(
            (trigger.right() - header_action.right()).abs() <= px(0.5),
            "{width}: a long branch name must not move the trailing inset \
             ({trigger:?} vs {header_action:?})"
        );
        let cap = if width < 760.0 { 132.0 } else { 220.0 };
        assert!(
            (f32::from(trigger.size.width) - cap).abs() <= 0.5,
            "{width}: a long branch name ellipsizes at the cap ({} vs {cap})",
            trigger.size.width
        );
        assert!(
            trigger.top() >= strip.top() && trigger.bottom() <= strip.bottom(),
            "{width}: the long label stays on the single tab row"
        );
        for tab in ["repository-tab-code", "repository-tab-settings"] {
            let bounds = cx.debug_bounds(tab).expect("every tab is drawn");
            assert!(
                bounds.right() <= trigger.left() + px(0.5),
                "{width}: {tab} is not covered by the long label"
            );
        }
    }
    page.update(cx, |page, _| {
        page.branch.as_mut().expect("a resolved branch").name = "main".to_string();
    });
    cx.simulate_resize(gpui::size(px(1240.0), px(720.0)));
    frames(cx);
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
    assert!(cx.debug_bounds(BRANCH_TRIGGER).is_some());
}

/// The trailing edge of the painted control is a real hit target: pressing there opens the shared
/// picker, and the keyboard that follows still selects a branch. The strip's own padding beside it
/// is not part of the control, so nothing opens there.
#[gpui::test]
fn the_painted_branch_trigger_takes_click_and_keyboard_at_its_trailing_edge(
    cx: &mut gpui::TestAppContext,
) {
    let (_fixture, page, cx) = normal(cx);
    cx.simulate_resize(gpui::size(px(1240.0), px(720.0)));
    frames(cx);
    let strip = cx.debug_bounds("repository-tabs").expect("tab strip");
    let trigger = cx
        .debug_bounds(BRANCH_TRIGGER)
        .expect("the painted branch trigger");
    // The strip's trailing padding sits between the control and the page border.
    assert!(strip.right() - trigger.right() >= px(19.0));
    let padding = gpui::point(strip.right() - px(6.0), trigger.center().y);
    cx.simulate_click(padding, gpui::Modifiers::none());
    frames(cx);
    assert!(
        cx.debug_bounds("option-list").is_none(),
        "the strip's padding is not part of the control"
    );
    cx.simulate_keystrokes("down enter");
    frames(cx);
    assert_eq!(
        page.read_with(cx, |page, _| page.selected_branch().map(str::to_string)),
        Some("main".to_string()),
        "a press outside the control selects nothing"
    );
    // Six pixels inside the painted control's right edge: the actual button, not a wrapper.
    let inside = gpui::point(trigger.right() - px(6.0), trigger.center().y);
    cx.simulate_click(inside, gpui::Modifiers::none());
    frames(cx);
    assert!(
        cx.debug_bounds("option-list").is_some(),
        "the far right of the painted control opens the picker"
    );
    cx.simulate_keystrokes("down enter");
    settle(&page, cx, |page| {
        page.selected_branch() == Some("feature/docs-polish")
            && page.reader_status() == &ReaderStatus::Showing
    });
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
        // The selector is the accessory's trailing child: the marks sit before it, so the painted
        // control keeps the header's own trailing inset while they are shown.
        let trigger = cx
            .debug_bounds(BRANCH_TRIGGER)
            .expect("the painted control is still drawn beside the marks");
        let header_action = cx
            .debug_bounds("repository-refresh-all")
            .expect("the header's trailing action");
        assert!(
            (trigger.right() - accessory.right()).abs() <= px(0.5)
                && (trigger.right() - header_action.right()).abs() <= px(0.5),
            "{width}: the cached mark must not move the selector off the trailing inset \
             ({trigger:?} vs {accessory:?} / {header_action:?})"
        );
        assert!(
            cached.right() <= trigger.left() + px(0.5) && retry.right() <= trigger.left() + px(0.5),
            "{width}: the marks precede the selector ({cached:?} {retry:?} vs {trigger:?})"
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
