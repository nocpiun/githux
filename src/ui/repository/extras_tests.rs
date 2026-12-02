//! Combined component tests run against the same request-addressed fixture as the native page.
use super::*;
use crate::repository_modules::fixture::Scene;
use crate::ui::repository_overview::{OverviewAction, OverviewSection, SectionState};
use gpui::{Modifiers, TestAppContext, px};
use std::rc::Rc;
use std::sync::{Arc, Mutex};

fn overview_ready(page: &RepositoryPage, cx: &gpui::App) -> bool {
    page.overview().is_some_and(|view| {
        let view = view.read(cx);
        !view.releases().is_loading()
            && !view.contributors().is_loading()
            && !view.languages().is_loading()
    })
}
pub(in crate::ui::repository) fn ready(
    cx: &mut TestAppContext,
    scene: Scene,
) -> (
    Fixture,
    Entity<RepositoryPage>,
    &mut gpui::VisualTestContext,
) {
    let fixture = Fixture::new(scene);
    fixture.login(1);
    let (page, cx) = open(cx, &fixture, RepositoryNavigation::default());
    page.update(cx, |p, cx| p.activate(cx));
    settle(&page, cx, |p| p.reader_status() == &ReaderStatus::Showing);
    for _ in 0..600 {
        page.update_in(cx, |p, w, cx| p.drain(w, cx));
        frames(cx);
        std::thread::sleep(std::time::Duration::from_millis(5));
        if page.read_with(cx, overview_ready) {
            return (fixture, page, cx);
        }
    }
    panic!("overview did not settle")
}
#[gpui::test]
fn repository_metadata_links_wrap_open_and_follow_refresh(cx: &mut TestAppContext) {
    let (fixture, page, cx) = ready(cx, Scene::OverviewLong);
    settle(&page, cx, |page| {
        !page.is_refreshing() && !page.star_is_busy()
    });
    let opened = Arc::new(Mutex::new(Vec::new()));
    let sink = opened.clone();
    page.update(cx, |page, _| {
        page.on_action(Rc::new(move |action, _, _| {
            if let PageAction::OpenExternal(url) = action {
                sink.lock().unwrap().push(url);
            }
        }));
    });
    let bounds = |cx: &mut gpui::VisualTestContext, id: &'static str| cx.debug_bounds(id).unwrap();
    for width in [1240., 560.] {
        cx.simulate_resize(gpui::size(px(width), px(620.)));
        frames(cx);
        let header = bounds(cx, "repository-header");
        let website = bounds(cx, "repository-website-row");
        let topics = bounds(cx, "repository-topics-row");
        let overview = bounds(cx, "repository-overview");
        let tabs = bounds(cx, "repository-tabs");
        assert!(header.bottom() <= website.top());
        assert!(topics.top() - website.bottom() >= px(8.));
        assert!(topics.bottom() <= overview.top() && overview.bottom() <= tabs.top());
        let commits = bounds(cx, "overview-commits");
        let releases = bounds(cx, "overview-releases");
        assert_eq!(commits.left(), overview.left());
        assert!(commits.top() < releases.top() || commits.right() <= releases.left());
        assert!(bounds(cx, "repository-branch").right() <= tabs.right());
        let a = bounds(cx, "overview-dependent-avatar-cloverx-id");
        let b = bounds(cx, "overview-dependent-avatar-fifacollection71-cell");
        let row = bounds(cx, "overview-dependents-row");
        assert_eq!(a.top(), b.top());
        assert!(row.left() <= a.left() && a.left() < b.left() && b.left() < a.right());
        assert!(a.center().x < b.left() && b.right() <= row.right());
        let last = bounds(cx, "overview-dependent-fixture-fifth");
        let overflow = bounds(cx, "overview-used-by-link");
        assert!(last.top() < overflow.top() || last.right() < overflow.left());
    }
    let topics = bounds(cx, "repository-topics-row");
    let first = bounds(cx, "repository-topic-accounting");
    let last = bounds(cx, "repository-topic-small-business-accounting");
    assert!(first.top() < last.top());
    assert!(last.right() <= topics.right() && last.bottom() <= topics.bottom());
    for selector in [
        "repository-website",
        "repository-topic-accounting",
        "overview-license-link",
        "overview-dependent-cloverx-id",
        "overview-dependent-fifacollection71-cell",
        "overview-used-by-link",
    ] {
        let target = bounds(cx, selector).center();
        cx.simulate_click(target, Modifiers::none());
    }
    let rear = bounds(cx, "overview-dependent-cloverx-id");
    let front = bounds(cx, "overview-dependent-fifacollection71-cell");
    let overlap = gpui::point((front.left() + rear.right()) / 2., front.center().y);
    cx.simulate_click(overlap, Modifiers::none());
    cx.simulate_keystrokes("enter");
    assert_eq!(
        *opened.lock().unwrap(),
        [
            "https://example.invalid/projects/ledger",
            "https://github.com/topics/accounting",
            "https://github.com/octo/ledger/blob/main/legal/LICENSE.md",
            "https://github.com/cloverx-id/luminamoon",
            "https://github.com/fifacollection71-cell/rufy-linux",
            "https://github.com/octo/ledger/network/dependents",
            "https://github.com/fifacollection71-cell/rufy-linux",
            "https://github.com/fifacollection71-cell/rufy-linux",
        ]
    );
    assert_eq!(fixture.transport.count("/license"), 1);
    assert_eq!(fixture.transport.count("/network/dependents"), 1);
    assert_eq!(fixture.transport.count("avatars.githubusercontent.com"), 5);
    page.read_with(cx, |page, _| {
        use super::super::dependents::Observation;
        use crate::github::dependents::DependentOverflow;
        assert!(matches!(
            &page.extras.dependents.value,
            Observation::Owners {
                visible,
                overflow: DependentOverflow::Repositories(257_905)
            } if visible.len() == 5
        ));
        let license = page
            .details()
            .unwrap()
            .metadata
            .as_ref()
            .unwrap()
            .license
            .as_ref()
            .unwrap();
        assert_eq!(license.spdx_id.as_deref(), Some("AGPL-3.0"));
    });
    assert_eq!(fixture.transport.count("/luminamoon"), 0);
    assert!(fixture.transport.mismatches().is_empty());

    // The summary remains readable when only the license resource is forbidden.
    // Unsafe metadata and Used by for a private repo all disappear on refresh.
    fixture.switch_scene(Scene::OverviewError);
    page.update(cx, |page, cx| page.refresh_repository(cx));
    settle(&page, cx, |page| {
        !page.is_refreshing() && !page.star_is_busy()
    });
    assert!(page.read_with(cx, |page, _| page.details().is_some()));
    assert_eq!(fixture.transport.count("/license"), 1);
    assert_eq!(fixture.transport.count("/network/dependents"), 0);
    for selector in [
        "repository-title-links",
        "overview-license",
        "overview-used-by",
    ] {
        assert!(cx.debug_bounds(selector).is_none(), "{selector}");
    }

    fixture.switch_scene(Scene::Normal);
    page.update(cx, |page, cx| page.refresh_repository(cx));
    settle(&page, cx, |page| {
        !page.is_refreshing() && !page.star_is_busy()
    });
    assert_eq!(fixture.transport.count("/license"), 0);
    assert!(cx.debug_bounds("repository-title-links").is_none());

    for (scene, visible_row, absent_row, empty) in [
        (
            Scene::OverviewNoDependents,
            "repository-website-row",
            "repository-topics-row",
            true,
        ),
        (
            Scene::LatestUnavailable,
            "repository-topics-row",
            "repository-website-row",
            false,
        ),
    ] {
        fixture.switch_scene(scene);
        page.update(cx, |page, cx| page.refresh_repository(cx));
        settle(&page, cx, |page| {
            !page.is_refreshing() && !page.star_is_busy()
        });
        assert!(cx.debug_bounds(visible_row).is_some());
        assert!(cx.debug_bounds(absent_row).is_none());
        assert_eq!(cx.debug_bounds("overview-used-by").is_none(), empty);
        assert_eq!(cx.debug_bounds("overview-used-by-link").is_none(), empty);
        assert_eq!(cx.debug_bounds("overview-license-link").is_some(), empty);
        assert!(
            cx.debug_bounds("overview-dependent-avatar-cloverx-id")
                .is_none()
        );
        page.read_with(cx, |page, _| {
            use super::super::dependents::Observation;
            assert!(match &page.extras.dependents.value {
                Observation::Empty => empty,
                Observation::Unavailable => !empty,
                Observation::Unobserved | Observation::Owners { .. } => false,
            });
        });
        assert_eq!(fixture.transport.count("/network/dependents"), 1);
        assert_eq!(fixture.transport.count("avatars.githubusercontent.com"), 0);
    }
}

#[gpui::test]
fn overview_reads_once_and_branch_changes_keep_the_embedded_entity(cx: &mut TestAppContext) {
    let (fixture, page, cx) = ready(cx, Scene::Normal);
    let overview = page.read_with(cx, |p, _| p.overview().unwrap().clone());
    // One bounded metadata query answers the release count and latest version; the
    // full release list and its separate latest read are never part of the overview.
    for resource in ["RepositoryReleaseSummary", "/contributors?", "/languages"] {
        assert_eq!(fixture.transport.count(resource), 1, "{resource}");
    }
    for full_body in ["/releases?", "/releases/latest"] {
        assert_eq!(
            fixture.transport.count(full_body),
            0,
            "the overview must not transfer a full release body"
        );
    }
    page.update(cx, |p, cx| p.select_branch("feature/docs-polish", cx));
    settle(&page, cx, |p| {
        p.reader_status() == &ReaderStatus::Showing
            && p.selected_branch() == Some("feature/docs-polish")
    });
    assert_eq!(
        overview.entity_id(),
        page.read_with(cx, |p, _| p.overview().unwrap().entity_id())
    );
    for resource in ["RepositoryReleaseSummary", "/contributors?", "/languages"] {
        assert_eq!(fixture.transport.count(resource), 1, "{resource}");
    }
    assert!(fixture.transport.mismatches().is_empty());
    for (width, height) in [(1100., 800.), (880., 560.)] {
        cx.simulate_resize(gpui::size(px(width), px(height)));
        frames(cx);
        let strip = cx.debug_bounds("repository-overview").unwrap();
        let reader = cx.debug_bounds("repository-reader-body").unwrap();
        assert!(strip.bottom() <= reader.origin.y);
        assert!(
            reader.size.height > px(140.),
            "usable reader at {width}x{height}: {reader:?}"
        );
        assert!(strip.size.height < px(150.));
    }
}
#[gpui::test]
fn scoped_retry_keeps_source_and_sibling_groups(cx: &mut TestAppContext) {
    let (fixture, page, cx) = ready(cx, Scene::OverviewError);
    page.update(cx, |p, cx| p.toggle_directory("src", cx));
    settle(&page, cx, |p| p.tree("src").is_some());
    page.update(cx, |p, cx| p.select_file("src/main.rs", cx));
    settle(&page, cx, |p| p.reader_status() == &ReaderStatus::Showing);
    let reader = page.read_with(cx, |p, _| p.reader().unwrap().entity_id());
    let overview = page.read_with(cx, |p, _| p.overview().unwrap().clone());
    assert!(overview.read_with(cx, |v, _| v.languages().error().is_some()));
    let retry = cx
        .debug_bounds("overview-retry-languages")
        .expect("failed languages have a scoped retry");
    assert!(
        cx.debug_bounds("overview-languages-cached").is_none(),
        "no cached language value exists"
    );
    cx.simulate_click(retry.center(), gpui::Modifiers::none());
    for _ in 0..200 {
        page.update_in(cx, |p, w, cx| p.drain(w, cx));
        frames(cx);
        if overview.read_with(cx, |v, _| v.languages().value().is_some()) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(3));
    }
    assert!(overview.read_with(cx, |v, _| v.languages().value().is_some()));
    assert_eq!(
        reader,
        page.read_with(cx, |p, _| p.reader().unwrap().entity_id())
    );
    assert_eq!(fixture.transport.count("/languages"), 2);
    assert_eq!(fixture.transport.count("/contributors?"), 1);
    assert_eq!(fixture.transport.count("RepositoryReleaseSummary"), 1);
}
#[gpui::test]
fn releases_warning_mark_retries_only_that_group_and_disappears(cx: &mut TestAppContext) {
    let (fixture, page, cx) = ready(cx, Scene::ReleasesFailure);
    let overview = page.read_with(cx, |p, _| p.overview().unwrap().clone());
    // The fixture fails exactly one bounded summary request; `ready` already drove that reply,
    // so the section holds a retryable failure rather than a made-up empty value.
    assert!(
        overview.read_with(cx, |v, _| v.releases().value().is_none()
            && v.releases().failure().is_some()),
        "a failed summary is a failure, not an empty release list"
    );
    for _ in 0..200 {
        page.update_in(cx, |p, w, cx| p.drain(w, cx));
        frames(cx);
        if cx.debug_bounds("overview-retry-releases").is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(3));
    }
    let mark = cx
        .debug_bounds("overview-retry-releases")
        .expect("a failed summary shows one compact warning mark");
    let summary_reads = fixture.transport.count("RepositoryReleaseSummary");
    let contributor_reads = fixture.transport.count("/contributors?");
    cx.simulate_click(mark.center(), Modifiers::none());
    for _ in 0..300 {
        page.update_in(cx, |p, w, cx| p.drain(w, cx));
        frames(cx);
        if overview.read_with(cx, |v, _| v.releases().value().is_some()) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(3));
    }
    assert!(
        cx.debug_bounds("overview-retry-releases").is_none(),
        "recovery removes the warning mark"
    );
    assert!(cx.debug_bounds("overview-release-version").is_some());
    assert_eq!(
        fixture.transport.count("RepositoryReleaseSummary"),
        summary_reads + 1,
        "one bounded summary read answers the scoped retry"
    );
    assert_eq!(
        fixture.transport.count("/contributors?"),
        contributor_reads,
        "the scoped retry does not touch Contributors"
    );
    assert_eq!(fixture.transport.count("/releases?"), 0);
}

#[gpui::test]
fn summary_release_opens_in_page_and_old_binding_is_inert(cx: &mut TestAppContext) {
    let (_fixture, page, cx) = ready(cx, Scene::Normal);
    let received = Arc::new(Mutex::new(Vec::new()));
    let sink = received.clone();
    page.update(cx, |p, _| {
        p.on_action(Rc::new(move |action, _, _| {
            sink.lock().unwrap().push(action)
        }))
    });
    let version = cx.debug_bounds("overview-release-version").unwrap();
    cx.simulate_click(version.center(), Modifiers::none());
    settle(&page, cx, |p| {
        p.tab() == RepositoryTab::Releases && !p.is_refreshing()
    });
    assert!(cx.debug_bounds("release-detail-title").is_some());
    assert!(received.lock().unwrap().is_empty());
    let binding = page.read_with(cx, |p, cx| p.overview().unwrap().read(cx).binding().clone());
    page.update(cx, |p, cx| p.deactivate(cx));
    page.update_in(cx, |p, w, cx| {
        p.overview_action(
            OverviewAction::Refresh {
                binding: binding.clone(),
                section: OverviewSection::Languages,
            },
            w,
            cx,
        )
    });
    page.update_in(cx, |p, w, cx| {
        p.overview_action(
            OverviewAction::OpenRelease {
                binding,
                release_id: 501,
                tag_name: "v1.0.0".into(),
                html_url: None,
            },
            w,
            cx,
        )
    });
    assert!(received.lock().unwrap().is_empty());
    assert!(page.read_with(cx, |p, _| p.overview().is_none()));
}
#[gpui::test]
fn partial_latest404_and_zero_keep_honest_independent_values(cx: &mut TestAppContext) {
    for scene in [
        Scene::OverviewPartial,
        Scene::LatestUnavailable,
        Scene::OverviewZero,
    ] {
        let (_fixture, page, cx) = ready(cx, scene);
        page.read_with(cx, |p, cx| {
            let view = p.overview().unwrap().read(cx);
            assert!(view.languages().value().is_some());
            assert!(view.releases().value().is_some());
            if scene == Scene::LatestUnavailable {
                // GitHub reported releases but no latest: the count stays, the version is
                // honestly absent. The bounded summary carries both in one observation.
                assert_eq!(view.releases().value().unwrap().release_count(), Some(3));
                assert!(
                    view.releases()
                        .value()
                        .unwrap()
                        .summary
                        .as_ref()
                        .is_some_and(|summary| summary.latest.is_none())
                );
            }
            if scene == Scene::OverviewZero {
                assert_eq!(view.languages().value().unwrap().total_bytes, 0);
                assert_eq!(view.releases().value().unwrap().release_count(), Some(0));
                assert!(view.contributors().value().unwrap().contributors.is_empty());
            }
            if scene == Scene::OverviewPartial {
                assert!(matches!(
                    view.contributors().value().unwrap().completeness,
                    crate::domain::repository_extras::ExtrasCompleteness::Partial { .. }
                ));
            }
        });
        if scene == Scene::OverviewZero {
            for selector in [
                "overview-releases",
                "overview-contributors",
                "overview-language-bar",
            ] {
                assert!(cx.debug_bounds(selector).is_none(), "{selector}");
            }
        }
        if scene == Scene::OverviewPartial {
            assert!(cx.debug_bounds("overview-contributors").is_some());
            assert!(
                cx.debug_bounds("overview-contributors-overflow-95")
                    .is_none()
            );
        }
    }
}
#[gpui::test]
fn delayed_overview_is_rejected_after_authorization_change(cx: &mut TestAppContext) {
    let fixture = Fixture::new(Scene::OverviewLoading);
    fixture.login(1);
    let (page, cx) = open(cx, &fixture, RepositoryNavigation::default());
    page.update(cx, |p, cx| p.activate(cx));
    settle(&page, cx, |p| p.overview().is_some());
    let old = page.read_with(cx, |p, _| p.overview().unwrap().clone());
    fixture.login_as(8, "other");
    page.update_in(cx, |p, w, cx| p.drain(w, cx));
    assert!(page.read_with(cx, |p, _| p.overview().is_none()));
    std::thread::sleep(std::time::Duration::from_millis(20));
    page.update_in(cx, |p, w, cx| p.drain(w, cx));
    assert!(old.read_with(cx, |v, _| matches!(v.languages(), SectionState::Loading)));
}

#[gpui::test]
fn old_actions_are_rejected_after_account_aba_and_rebind(cx: &mut TestAppContext) {
    let (fixture, page, cx) = ready(cx, Scene::Normal);
    let binding = page.read_with(cx, |p, cx| p.overview().unwrap().read(cx).binding().clone());
    let received = Arc::new(Mutex::new(Vec::new()));
    let sink = received.clone();
    page.update(cx, |p, _| {
        p.on_action(Rc::new(move |action, _, _| {
            sink.lock().unwrap().push(action)
        }))
    });
    fixture.login_as(8, "other");
    fixture
        ._runtime
        .block_on(fixture.accounts.set_active(crate::domain::AccountKey::new(
            1,
            crate::domain::HostId::github(),
        )))
        .unwrap();
    page.update_in(cx, |p, w, cx| {
        p.overview_action(
            OverviewAction::OpenContributor {
                binding: binding.clone(),
                login: Some("ledger-0".into()),
                html_url: Some("https://github.com/ledger-0".into()),
            },
            w,
            cx,
        )
    });
    assert!(received.lock().unwrap().is_empty());
    page.update(cx, |p, cx| p.rebind(fixture.services(), cx));
    settle(&page, cx, |p| p.reader_status() == &ReaderStatus::Showing);
    let requests = fixture.transport.count("/languages");
    page.update_in(cx, |p, w, cx| {
        p.overview_action(
            OverviewAction::Refresh {
                binding,
                section: OverviewSection::Languages,
            },
            w,
            cx,
        )
    });
    assert_eq!(requests, fixture.transport.count("/languages"));
}

#[gpui::test]
fn counts_are_independent_and_star_is_a_real_action(cx: &mut TestAppContext) {
    let (fixture, page, cx) = ready(cx, Scene::Normal);
    for _ in 0..200 {
        page.update_in(cx, |p, w, cx| p.drain(w, cx));
        if page.read_with(cx, |p, _| p.extras.counts.is_some()) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(3));
    }
    page.read_with(cx, |p, _| {
        let c = p.extras.counts.as_ref().unwrap();
        assert_eq!(c.issues, Ok(3));
        assert_eq!(c.pull_requests, Ok(1));
        assert_eq!(p.details().unwrap().open_issues_and_prs, 4);
    });
    assert!(cx.debug_bounds("repository-badge-issues").is_some());
    assert!(cx.debug_bounds("repository-badge-pulls").is_some());
    settle(&page, cx, |p| p.starred_state().is_some());
    frames(cx);
    let star = cx.debug_bounds("repository-star").unwrap();
    cx.simulate_click(star.center(), Modifiers::none());
    settle(&page, cx, |p| {
        p.starred_state() == Some(crate::domain::repository_actions::StarredState::Starred)
    });
    assert_eq!(
        fixture
            .transport
            .star_method_count(crate::network::transport::HttpMethod::Put),
        1
    );
    assert!(!page.read_with(cx, |p, _| p.fork_mutations_enabled()));
    let binding = page.read_with(cx, |p, _| p.repository_binding().unwrap());
    page.update(cx, |p, cx| p.deactivate(cx));
    page.update_in(cx, |p, w, cx| p.repository_action(false, binding, w, cx));
    assert_eq!(
        fixture.transport.count("/graphql"),
        2,
        "one counts query plus one bounded release summary; the stale action adds none"
    );
}
#[gpui::test]
fn count_badges_hide_unknown_fields_and_branch_changes_do_not_refetch(cx: &mut TestAppContext) {
    let (fixture, page, cx) = ready(cx, Scene::OverviewPartial);
    for _ in 0..200 {
        page.update_in(cx, |p, w, cx| p.drain(w, cx));
        if page.read_with(cx, |p, _| p.extras.counts.is_some()) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(3));
    }
    frames(cx);
    assert!(cx.debug_bounds("repository-badge-issues").is_some());
    assert!(cx.debug_bounds("repository-badge-pulls").is_none());
    page.update(cx, |p, cx| p.select_branch("feature/docs-polish", cx));
    settle(&page, cx, |p| {
        p.reader_status() == &ReaderStatus::Showing
            && p.selected_branch() == Some("feature/docs-polish")
    });
    assert_eq!(
        fixture.transport.count("/graphql"),
        2,
        "counts and the bounded release summary are separate queries"
    );
    let bar = cx.debug_bounds("overview-language-bar").unwrap();
    let root = cx.debug_bounds("repository-page-root").unwrap();
    assert!((bar.bottom() - root.bottom()).abs() < px(1.));
    page.update(cx, |p, cx| p.select_tab(RepositoryTab::Issues, cx));
    frames(cx);
    assert_eq!(
        bar.origin.y,
        cx.debug_bounds("overview-language-bar").unwrap().origin.y
    );
    fixture.login_as(8, "new");
    page.update_in(cx, |p, w, cx| p.drain(w, cx));
    assert!(page.read_with(cx, |p, _| p.extras.counts.is_none()));
}

#[gpui::test]
fn real_zero_counts_are_values_and_unknown_counts_are_hidden(cx: &mut TestAppContext) {
    for scene in [Scene::OverviewZero, Scene::OverviewError] {
        let (_fixture, page, cx) = ready(cx, scene);
        for _ in 0..30 {
            page.update_in(cx, |p, w, cx| p.drain(w, cx));
            frames(cx);
            std::thread::sleep(std::time::Duration::from_millis(3));
        }
        if scene == Scene::OverviewZero {
            page.read_with(cx, |p, _| {
                assert_eq!(p.extras.counts.as_ref().unwrap().issues, Ok(0));
                assert_eq!(p.extras.counts.as_ref().unwrap().pull_requests, Ok(0));
            });
            assert!(cx.debug_bounds("repository-badge-issues").is_some());
        } else {
            assert!(cx.debug_bounds("repository-badge-issues").is_none());
            assert!(cx.debug_bounds("repository-badge-pulls").is_none());
        }
        assert!(cx.debug_bounds("overview-language-bar").is_none());
    }
}

#[gpui::test]
fn bottom_language_tooltip_fits_and_disappears_on_leave(cx: &mut TestAppContext) {
    let (_fixture, _page, cx) = ready(cx, Scene::Normal);
    cx.simulate_resize(gpui::size(px(880.), px(560.)));
    frames(cx);
    let segment = cx.debug_bounds("overview-language-segment-0").unwrap();
    cx.simulate_mouse_move(segment.center(), None, Modifiers::none());
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(2));
    frames(cx);
    let tooltip = cx
        .debug_bounds("repository-language-tooltip")
        .expect("tooltip is visible at bottom");
    assert!(tooltip.bottom() <= px(560.));
    assert!(tooltip.origin.y < segment.origin.y);
    cx.simulate_mouse_move(gpui::point(px(500.), px(250.)), None, Modifiers::none());
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(2));
    frames(cx);
    assert!(cx.debug_bounds("repository-language-tooltip").is_none());
}

#[gpui::test]
fn neutral_count_pill_stays_inside_its_tab_click_target(cx: &mut TestAppContext) {
    let (_fixture, page, cx) = ready(cx, Scene::Normal);
    for _ in 0..200 {
        page.update_in(cx, |p, w, cx| p.drain(w, cx));
        frames(cx);
        if cx.debug_bounds("repository-badge-issues").is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(3));
    }
    let badge = cx.debug_bounds("repository-badge-issues").unwrap();
    cx.simulate_click(badge.center(), Modifiers::none());
    frames(cx);
    assert_eq!(page.read_with(cx, |p, _| p.tab()), RepositoryTab::Issues);
    // The one shared band is under the newly selected tab once its move has finished.
    let issues = cx.debug_bounds("repository-tab-issues").unwrap();
    page.update(cx, |p, _| p.pin_clock(10_000_000));
    frames(cx);
    let band = page
        .read_with(cx, |p, _| p.tab_underline_rect())
        .expect("the strip paints its band");
    assert_eq!(
        (band.left(), band.size.width),
        (issues.left(), issues.size.width)
    );
    assert!(cx.debug_bounds("repository-body").is_none());
    let tab = cx.debug_bounds("repository-tab-code").unwrap();
    cx.simulate_click(tab.center(), Modifiers::none());
    frames(cx);
    assert!(page.read_with(cx, |p, _| p.reader().is_some()));
}

#[gpui::test]
fn action_count_pills_are_inside_one_action_and_expire_with_binding(cx: &mut TestAppContext) {
    let (fixture, page, cx) = ready(cx, Scene::Normal);
    settle(&page, cx, |p| p.starred_state().is_some());
    frames(cx);
    for (button, count) in [
        ("repository-star", "repository-star-count"),
        ("repository-fork", "repository-fork-count"),
    ] {
        let outer = cx.debug_bounds(button).unwrap();
        let inner = cx.debug_bounds(count).unwrap();
        assert!(inner.origin.x > outer.origin.x && inner.right() < outer.right());
        cx.simulate_click(inner.center(), Modifiers::none());
    }
    assert_eq!(
        fixture
            .transport
            .star_method_count(crate::network::transport::HttpMethod::Put),
        1
    );
    assert_eq!(fixture.transport.count("/forks"), 0, "Fork stays disabled");
    page.read_with(cx, |p, _| {
        assert_eq!(p.details().unwrap().stars, 128);
        assert_eq!(p.details().unwrap().forks, 9);
    });
    page.update(cx, |p, cx| {
        let details = p.details.as_mut().unwrap();
        details.stars = 0;
        details.forks = 123456;
        cx.notify();
    });
    frames(cx);
    assert!(cx.debug_bounds("repository-star-count").is_some());
    assert!(cx.debug_bounds("repository-fork-count").is_some());
    page.update(cx, |p, cx| p.deactivate(cx));
    frames(cx);
    assert!(cx.debug_bounds("repository-star-count").is_none());
    assert!(cx.debug_bounds("repository-fork-count").is_none());
}

#[gpui::test]
fn repeated_overview_reads_only_the_bounded_summary(cx: &mut TestAppContext) {
    let fixture = Fixture::new(Scene::OverviewLong);
    fixture.login(1);
    let (page, cx) = open(cx, &fixture, RepositoryNavigation::default());
    activate(&page, cx);
    settle(&page, cx, |p| p.reader_status() == &ReaderStatus::Showing);
    let wait_releases =
        |page: &Entity<RepositoryPage>, cx: &mut gpui::VisualTestContext, reads: usize| {
            for _ in 0..300 {
                page.update_in(cx, |p, w, cx| p.drain(w, cx));
                frames(cx);
                if fixture.transport.count("RepositoryReleaseSummary") >= reads
                    && page.read_with(cx, |p, cx| {
                        p.overview()
                            .is_some_and(|v| !v.read(cx).releases().is_loading())
                    })
                {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(3));
            }
            panic!("release summary did not settle")
        };
    wait_releases(&page, cx, 1);
    let first = fixture.transport.count("RepositoryReleaseSummary");
    assert!(first >= 1, "the bounded summary was read");
    for full_body in ["/releases?", "/releases/latest"] {
        assert_eq!(
            fixture.transport.count(full_body),
            0,
            "{full_body} is never part of the overview"
        );
    }
    page.read_with(cx, |p, cx| {
        let view = p.overview().unwrap().read(cx);
        assert_eq!(
            view.releases().value().unwrap().release_count(),
            Some(12_345),
            "the long scene's count is GitHub's own number, not a page length"
        );
    });
    assert!(cx.debug_bounds("overview-release-version").is_some());

    // A manual refresh repeats exactly one bounded read: no oversized transfer is retried.
    page.update(cx, |p, cx| p.refresh_repository(cx));
    wait_releases(&page, cx, first + 1);
    assert_eq!(
        fixture.transport.count("RepositoryReleaseSummary"),
        first + 1
    );
    for full_body in ["/releases?", "/releases/latest"] {
        assert_eq!(fixture.transport.count(full_body), 0, "{full_body}");
    }
    assert!(fixture.transport.mismatches().is_empty());
}
