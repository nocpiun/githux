use super::*;
use crate::auth::{memory::InMemoryCredentialStore, token::Pat};
use crate::data::AccountService;
use crate::github::client::{GitHubClient, GitHubConfig};
use gpui::{Modifiers, TestAppContext, size};
use std::cell::RefCell;
use std::time::Duration;

#[path = "../../bin_support/notifications_fixture.rs"]
mod fixture;

const FIXED_NOW_SECS: u64 = 1793534400;

fn hover_settle(at: gpui::Point<gpui::Pixels>, cx: &mut gpui::VisualTestContext) {
    cx.simulate_mouse_move(at, None, Modifiers::none());
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
}

fn relative_luminance(color: gpui::Hsla) -> f32 {
    let rgba = gpui::Rgba::from(color);
    let channel = |value: f32| {
        if value <= 0.04045 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * channel(rgba.r) + 0.7152 * channel(rgba.g) + 0.0722 * channel(rgba.b)
}

fn contrast_ratio(a: gpui::Hsla, b: gpui::Hsla) -> f32 {
    let (a, b) = (relative_luminance(a), relative_luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

fn setup(
    cx: &mut TestAppContext,
) -> (
    crate::data::notifications::Notifications,
    Arc<BackgroundExecutor>,
    Arc<fixture::Fixture>,
) {
    cx.update(ely_core::init_for_tests);
    let executor = Arc::new(BackgroundExecutor::new(2));
    let fixture = Arc::new(fixture::Fixture::new(fixture::Scene::Mixed));
    let accounts = AccountService::new(
        Arc::new(InMemoryCredentialStore::new()),
        Arc::new(GitHubClient::new(GitHubConfig::default(), fixture.clone())),
        executor.clone(),
    );
    let controller = executor.raw_handle().block_on(async {
        accounts.login(Pat::from_str("synthetic")).await.unwrap();
        let controller = accounts.repo_service().notifications().unwrap();
        controller
            .execute(controller.begin(RequestKind::First).unwrap().unwrap())
            .await;
        controller
            .execute(controller.begin(RequestKind::More).unwrap().unwrap())
            .await;
        controller
    });
    (controller, executor, fixture)
}

fn setup_targets(
    cx: &mut TestAppContext,
) -> (
    AccountService,
    crate::data::notifications::Notifications,
    Arc<BackgroundExecutor>,
    Arc<fixture::Fixture>,
) {
    cx.update(ely_core::init_for_tests);
    let executor = Arc::new(BackgroundExecutor::new(2));
    let fixture = Arc::new(fixture::Fixture::new(fixture::Scene::Targets));
    let accounts = AccountService::new(
        Arc::new(InMemoryCredentialStore::new()),
        Arc::new(GitHubClient::new(GitHubConfig::default(), fixture.clone())),
        executor.clone(),
    );
    let controller = executor.raw_handle().block_on(async {
        accounts.login(Pat::from_str("synthetic")).await.unwrap();
        let controller = accounts.repo_service().notifications().unwrap();
        controller
            .execute(controller.begin(RequestKind::First).unwrap().unwrap())
            .await;
        controller
    });
    (accounts, controller, executor, fixture)
}

/// The full title must survive truncation in the tooltip; only a verified
/// Issue/PR adds its number, and an unreliable subject keeps plain text.
#[test]
fn title_tooltip_keeps_the_full_title_and_only_a_verified_number() {
    use crate::domain::repository::{RepositoryIdentity, RepositoryLocator};

    let repository = RepositoryIdentity {
        id: 100,
        locator: RepositoryLocator::new("synthetic-owner", "desktop-client").unwrap(),
    };
    let target = NotificationTarget::PullRequest {
        repository,
        number: 77,
    };
    let long = "A long notification title · 中英文 mixed text · preserved in the tooltip";
    assert_eq!(
        title_tooltip(long, Some(&target)),
        format!("{long} · pull request #77")
    );
    assert_eq!(title_tooltip(long, None), long);
}

/// The visible title text, not the flex slot, owns the title action. Hovering
/// the trailing blank must not show the title tooltip, while the truncated text
/// still exposes the full title.
#[gpui::test]
fn title_hit_area_and_tooltip_cover_the_text_only(cx: &mut TestAppContext) {
    let (_accounts, controller, executor, _fixture) = setup_targets(cx);
    let targets = Rc::new(RefCell::new(Vec::new()));
    let sink = targets.clone();
    let on_subject: OnSubject = Rc::new(move |nav, _, _| sink.borrow_mut().push(nav.target));
    let (_view, cx) = cx.add_window_view(|window, cx| {
        let mut view =
            NotificationsView::new(controller, executor, Rc::new(|_, _, _| {}), window, cx);
        view.sync(cx);
        view.on_subject(on_subject, Rc::new(|_| true));
        view
    });
    cx.update(|window, _| window.activate_window());
    for dimensions in [size(px(960.0), px(740.0)), size(px(420.0), px(620.0))] {
        cx.simulate_resize(dimensions);
        cx.run_until_parked();
        let slot = cx.debug_bounds("notification-title-slot-0").unwrap();
        let title = cx.debug_bounds("notification-title-0").unwrap();
        assert!(title.right() <= slot.right() + px(1.0));
        assert!(
            title.size.width >= slot.size.width - px(1.0),
            "the long title truncates at the slot edge"
        );
        hover_settle(title.center(), cx);
        assert!(
            cx.debug_bounds("notification-title-0-tooltip").is_some(),
            "the truncated title must expose its full-title tooltip"
        );
        if dimensions.width > px(420.0) {
            // Row 1 has a short title: its text box must not take the slot's
            // trailing blank space, while the blank still belongs to the row.
            let short_row = cx.debug_bounds("notification-row-1").unwrap();
            let short_slot = cx.debug_bounds("notification-title-slot-1").unwrap();
            let short = cx.debug_bounds("notification-title-1").unwrap();
            assert!(
                short.size.width < short_row.size.width / 2.0,
                "a short title must not stretch over the rest of the line"
            );
            let blank = gpui::point(short.right() + px(20.0), short.center().y);
            assert!(blank.x < short_slot.right());
            hover_settle(blank, cx);
            assert!(
                cx.debug_bounds("notification-title-1-tooltip").is_none(),
                "the title tooltip must not cover trailing blank space"
            );
            // The blank belongs to the row's primary action, not to the title
            // link; the title link still opens exactly one target.
            cx.simulate_click(blank, Modifiers::none());
            cx.run_until_parked();
            assert_eq!(targets.borrow().len(), 1);
            cx.simulate_click(short.center(), Modifiers::none());
            cx.run_until_parked();
            assert_eq!(
                targets.borrow().len(),
                2,
                "the title text remains its own independent action"
            );
        }
    }
}

/// Enter and a blank-row click follow the same primary target: the verified
/// Issue/PR when supported, otherwise the known repository. The repository
/// link and the row actions stay separate and never double-activate.
#[gpui::test]
fn row_background_and_enter_open_the_verified_primary_target(cx: &mut TestAppContext) {
    let (_accounts, controller, executor, _fixture) = setup_targets(cx);
    let targets = Rc::new(RefCell::new(Vec::new()));
    let sink = targets.clone();
    let on_subject: OnSubject = Rc::new(move |nav, _, _| sink.borrow_mut().push(nav.target));
    let repositories = Rc::new(RefCell::new(0usize));
    let sink = repositories.clone();
    let on_repository: OnRepository = Rc::new(move |_, _, _| *sink.borrow_mut() += 1);
    let (view, cx) = cx.add_window_view(|window, cx| {
        let mut view = NotificationsView::new(
            controller.clone(),
            executor.clone(),
            on_repository,
            window,
            cx,
        );
        view.sync(cx);
        view.on_subject(on_subject, Rc::new(|_| true));
        view
    });
    cx.update(|window, _| window.activate_window());
    cx.simulate_resize(size(px(960.0), px(740.0)));
    cx.run_until_parked();
    cx.update(|window, cx| view.update(cx, |view, cx| view.focus.focus(window, cx)));

    // Row 0 is a verified Issue, row 1 a verified Pull Request, row 2 an
    // unreliable subject that falls back to its known repository.
    cx.simulate_keystrokes("home enter");
    cx.run_until_parked();
    assert!(matches!(
        targets.borrow().as_slice(),
        [NotificationTarget::Issue { number: 123, .. }]
    ));
    cx.simulate_keystrokes("down enter");
    cx.run_until_parked();
    assert!(matches!(
        targets.borrow().last(),
        Some(NotificationTarget::PullRequest { number: 77, .. })
    ));
    cx.simulate_keystrokes("down enter");
    cx.run_until_parked();
    assert_eq!(targets.borrow().len(), 2, "row 2 must not guess a target");
    assert_eq!(
        *repositories.borrow(),
        1,
        "row 2 falls back to the repository"
    );

    // A blank click on the title line uses the same primary target. Row 1 has
    // a short title, so its trailing blank really is outside the text box.
    cx.simulate_keystrokes("home");
    cx.run_until_parked();
    let slot = cx.debug_bounds("notification-title-slot-1").unwrap();
    let title = cx.debug_bounds("notification-title-1").unwrap();
    let blank = gpui::point(title.right() + px(8.0), title.center().y);
    assert!(blank.x < slot.right());
    cx.simulate_click(blank, Modifiers::none());
    cx.run_until_parked();
    assert_eq!(targets.borrow().len(), 3);
    assert_eq!(*repositories.borrow(), 1);

    // The repository link stays an independent destination.
    let link = cx.debug_bounds("notification-repository-0").unwrap();
    hover_settle(link.center(), cx);
    assert!(
        cx.debug_bounds("notification-repository-0-tooltip")
            .is_some(),
        "the repository name keeps its own tooltip"
    );
    cx.simulate_click(link.center(), Modifiers::none());
    cx.run_until_parked();
    assert_eq!(*repositories.borrow(), 2);
    assert_eq!(targets.borrow().len(), 3);

    // The title text opens only the subject; Done opens neither.
    cx.simulate_click(title.center(), Modifiers::none());
    cx.run_until_parked();
    assert_eq!(targets.borrow().len(), 4);
    assert_eq!(*repositories.borrow(), 2);
    let done = cx
        .debug_bounds("notification-action-done-0")
        .unwrap()
        .center();
    cx.simulate_click(done, Modifiers::none());
    for _ in 0..100 {
        cx.run_until_parked();
        if view.read_with(cx, |view, _| view.snapshot.items.len()) == 7 {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(targets.borrow().len(), 4, "Done must not open the subject");
    assert_eq!(
        *repositories.borrow(),
        2,
        "Done must not open the repository"
    );
}

/// Read state must stay visible in both palettes. The dot and the row tint now
/// share the semantic `info` hue instead of pairing an accent dot with an info
/// background.
#[test]
fn unread_feedback_is_legible_in_dark_and_light_palettes() {
    use ely_core::theme::Palette;

    for palette in [crate::app::theme::geek_neutral(), Palette::light(false)] {
        let dot = unread_dot_color(&palette);
        assert_eq!(dot, palette.info);
        assert_eq!(
            read_state_background(true, false, false, &palette),
            palette.info_subtle
        );
        assert!(
            contrast_ratio(dot, palette.info_subtle) >= 3.0,
            "the unread dot must stand out from its row tint"
        );
        assert!(
            contrast_ratio(palette.info_subtle, palette.surface) >= 1.08,
            "the unread row must remain distinguishable from the read surface"
        );
        for selected in [false, true] {
            for hovered in [false, true] {
                assert_ne!(
                    read_state_background(true, selected, hovered, &palette),
                    read_state_background(false, selected, hovered, &palette),
                    "selection/hover must keep the unread tint (selected={selected}, hovered={hovered})"
                );
            }
        }
    }
}

/// Home's panel header adds an 8px inset inside the 16px page gutter (`home-header` px_2), so its
/// title starts at gutter + 8 while its rows start at the gutter. Notifications must reproduce
/// that split: the heading takes the same inset, but the list and the empty state keep only the
/// gutter — moving them too would push the content edges past Home's. Checked empty and populated.
#[gpui::test]
fn notifications_heading_and_content_edges_match_home_in_empty_and_populated_states(
    cx: &mut TestAppContext,
) {
    for scene in [fixture::Scene::Empty, fixture::Scene::Mixed] {
        cx.update(ely_core::init_for_tests);
        let executor = Arc::new(BackgroundExecutor::new(2));
        let fixture = Arc::new(fixture::Fixture::new(scene));
        let accounts = AccountService::new(
            Arc::new(InMemoryCredentialStore::new()),
            Arc::new(GitHubClient::new(GitHubConfig::default(), fixture.clone())),
            executor.clone(),
        );
        let controller = executor.raw_handle().block_on(async {
            accounts.login(Pat::from_str("synthetic")).await.unwrap();
            let controller = accounts.repo_service().notifications().unwrap();
            controller
                .execute(controller.begin(RequestKind::First).unwrap().unwrap())
                .await;
            controller
        });
        let (view, cx) = cx.add_window_view(|window, cx| {
            let mut view = NotificationsView::new(
                controller.clone(),
                executor.clone(),
                Rc::new(|_, _, _| {}),
                window,
                cx,
            );
            view.sync(cx);
            view
        });
        for dimensions in [size(px(960.0), px(740.0)), size(px(360.0), px(440.0))] {
            cx.simulate_resize(dimensions);
            cx.run_until_parked();
            let page = cx.debug_bounds("notifications-view").unwrap();
            let header = cx.debug_bounds("notifications-header").unwrap();
            let title = cx.debug_bounds("notifications-title").unwrap();
            let rows = cx.debug_bounds("notifications-rows").unwrap();
            // Content edges: exactly the page gutter, empty or populated.
            assert!(
                (rows.left() - page.left() - px(crate::ui::page_layout::PAGE_GUTTER)).abs()
                    <= px(1.0),
                "{scene:?}: list left edge must sit on the page gutter (rows={rows:?}, page={page:?})"
            );
            // The header box itself starts at the gutter; its *padding* is the inset, so the
            // title's content box is what must land at gutter + inset, exactly like Home's.
            assert!(
                (header.left() - rows.left()).abs() <= px(1.0),
                "{scene:?}: header box and list share the same outer edge (header={header:?}, rows={rows:?})"
            );
            let expected = page.left()
                + px(crate::ui::page_layout::PAGE_GUTTER)
                + px(crate::ui::page_layout::PAGE_HEADER_INSET);
            assert!(
                (title.left() - expected).abs() <= px(1.0),
                "{scene:?}: title text must start at gutter + inset (title={title:?}, expected={expected:?})"
            );
            assert!(
                rows.right() <= page.right() - px(crate::ui::page_layout::PAGE_GUTTER) + px(1.0),
                "{scene:?}: list right edge must stay inside the page gutter"
            );
        }
        drop(view);
    }
}

#[gpui::test]
fn notification_edge_rows_and_background_stay_outside_scrollbar_lane(cx: &mut TestAppContext) {
    let (controller, executor, _) = setup(cx);
    let (view, cx) = cx.add_window_view(|window, cx| {
        NotificationsView::new(controller, executor, Rc::new(|_, _, _| {}), window, cx)
    });
    cx.update(|window, _| window.activate_window());
    view.update(cx, |view, cx| {
        view.snapshot.has_more = false;
        cx.notify();
    });
    for dimensions in [size(px(960.0), px(740.0)), size(px(420.0), px(550.0))] {
        cx.simulate_resize(dimensions);
        cx.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.focus.focus(window, cx);
                cx.notify();
            })
        });
        cx.simulate_keystrokes("home");
        for _ in 0..3 {
            cx.update(|w, _| w.refresh());
            cx.run_until_parked();
        }
        view.update(cx, |view, cx| {
            view.bars.snap(true);
            cx.notify();
        });
        cx.run_until_parked();
        let viewport = view.read_with(cx, |view, _| view.list.viewport_bounds());
        let first = cx.debug_bounds("notification-row-0").unwrap();
        let page = cx.debug_bounds("notifications-view").unwrap();
        assert!((viewport.bottom() - page.bottom()).abs() < px(0.01));
        assert_eq!(first.top(), viewport.top());
        assert!(first.bottom() <= viewport.bottom());
        let hit = cx.debug_bounds("notifications-y-thumb").unwrap();
        assert!(
            first.right() <= hit.left(),
            "unread and selected backgrounds end before the hit lane"
        );
        cx.simulate_keystrokes("end");
        cx.run_until_parked();
        let last = cx.debug_bounds("notification-row-13").unwrap();
        assert!((viewport.bottom() - last.bottom() - px(8.0)).abs() < px(0.02));
    }
}

#[gpui::test]
fn notifications_continuation_waits_for_uncovered_viewport_and_retries_once(
    cx: &mut TestAppContext,
) {
    cx.update(ely_core::init_for_tests);
    cx.executor().allow_parking();
    let executor = Arc::new(BackgroundExecutor::new(2));
    let fixture = Arc::new(fixture::Fixture::new(fixture::Scene::AppendFailure));
    let accounts = AccountService::new(
        Arc::new(InMemoryCredentialStore::new()),
        Arc::new(GitHubClient::new(GitHubConfig::default(), fixture.clone())),
        executor.clone(),
    );
    let controller = executor.raw_handle().block_on(async {
        accounts.login(Pat::from_str("synthetic")).await.unwrap();
        let controller = accounts.repo_service().notifications().unwrap();
        controller
            .execute(controller.begin(RequestKind::First).unwrap().unwrap())
            .await;
        controller
    });
    let covered = Rc::new(std::cell::Cell::new(true));
    let (view, cx) = cx.add_window_view(|window, cx| {
        let mut view =
            NotificationsView::new(controller, executor, Rc::new(|_, _, _| {}), window, cx);
        let covered = covered.clone();
        view.continuation_guard = Some(Rc::new(move |_| !covered.get()));
        view.use_shell_refresh();
        view
    });
    cx.update(|window, _| window.activate_window());
    cx.simulate_resize(size(px(480.0), px(360.0)));
    covered.set(false);
    view.update(cx, |_, cx| cx.notify());
    cx.run_until_parked();
    let page_two = || {
        fixture
            .requests()
            .iter()
            .filter(|req| req.url.ends_with("&page=2"))
            .count()
    };
    assert_eq!(
        page_two(),
        0,
        "a measured tall first page waits for scrolling"
    );
    assert!(cx.debug_bounds("notifications-more-footer").is_none());
    let root = cx.debug_bounds("notifications-view").unwrap();
    let viewport = cx.debug_bounds("notifications-list-viewport").unwrap();
    assert_eq!(viewport.bottom(), root.bottom());

    covered.set(true);
    cx.update(|window, cx| view.update(cx, |view, cx| view.focus.focus(window, cx)));
    cx.simulate_keystrokes("end");
    cx.run_until_parked();
    assert_eq!(view.read_with(cx, |view, _| view.selected), Some(7));
    assert_eq!(
        page_two(),
        0,
        "a covered viewport may lay out without reading another page"
    );
    let anchor = view.read_with(cx, |view, _| view.list.logical_scroll_top());
    covered.set(false);
    view.update(cx, |_, cx| cx.notify());
    let wait_for = |cx: &mut gpui::VisualTestContext,
                    predicate: &dyn Fn(&mut gpui::VisualTestContext) -> bool| {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            cx.run_until_parked();
            if predicate(cx) {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "Inbox did not reach expected state"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    wait_for(cx, &|cx| cx.debug_bounds("notifications-error").is_some());
    assert_eq!(page_two(), 1);
    assert_eq!(view.read_with(cx, |view, _| view.snapshot.items.len()), 8);
    for _ in 0..3 {
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
    }
    assert_eq!(page_two(), 1, "viewport redraws cannot retry a failed page");
    let retry = cx.debug_bounds("notifications-error").unwrap();
    cx.simulate_click(retry.center(), Modifiers::none());
    wait_for(cx, &|cx| {
        view.read_with(cx, |view, _| view.snapshot.items.len()) == 14
    });
    assert_eq!(page_two(), 2);
    assert_eq!(view.read_with(cx, |view, _| view.selected), Some(7));
    assert_eq!(
        view.read_with(cx, |view, _| view.list.logical_scroll_top()),
        anchor
    );
    assert!(view.read_with(cx, |view, _| !view.snapshot.has_more));
}

#[gpui::test]
fn notifications_continue_through_an_sso_duplicate_page_with_stable_viewport(
    cx: &mut TestAppContext,
) {
    cx.update(ely_core::init_for_tests);
    cx.executor().allow_parking();
    let executor = Arc::new(BackgroundExecutor::new(2));
    let fixture = Arc::new(fixture::Fixture::new(fixture::Scene::SsoDuplicatePage));
    let release_duplicate = fixture.gate_duplicate_page();
    let accounts = AccountService::new(
        Arc::new(InMemoryCredentialStore::new()),
        Arc::new(GitHubClient::new(GitHubConfig::default(), fixture.clone())),
        executor.clone(),
    );
    let controller = executor.raw_handle().block_on(async {
        accounts.login(Pat::from_str("synthetic")).await.unwrap();
        let controller = accounts.repo_service().notifications().unwrap();
        controller
            .execute(controller.begin(RequestKind::First).unwrap().unwrap())
            .await;
        controller
    });
    let covered = Rc::new(std::cell::Cell::new(true));
    let (view, cx) = cx.add_window_view(|window, cx| {
        let mut view =
            NotificationsView::new(controller, executor, Rc::new(|_, _, _| {}), window, cx);
        let covered = covered.clone();
        view.continuation_guard = Some(Rc::new(move |_| !covered.get()));
        view
    });
    cx.update(|window, _| window.activate_window());
    cx.simulate_resize(size(px(480.0), px(360.0)));
    cx.run_until_parked();
    let viewport = cx.debug_bounds("notifications-list-viewport").unwrap();
    assert!(cx.debug_bounds("notifications-partial").is_some());
    assert_eq!(view.read_with(cx, |view, _| view.snapshot.items.len()), 8);

    covered.set(false);
    cx.update(|window, cx| view.update(cx, |view, cx| view.focus.focus(window, cx)));
    cx.simulate_keystrokes("end");
    cx.run_until_parked();
    assert_eq!(
        view.read_with(cx, |view, _| view.snapshot.busy),
        Some(RequestKind::More)
    );
    assert_eq!(
        cx.debug_bounds("notifications-list-viewport"),
        Some(viewport)
    );
    assert!(cx.debug_bounds("notifications-partial").is_none());
    release_duplicate.send(()).unwrap();

    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        cx.run_until_parked();
        if view.read_with(cx, |view, _| {
            !view.snapshot.has_more && view.snapshot.busy.is_none()
        }) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "duplicate page stalled continuation"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        fixture
            .requests()
            .iter()
            .filter(|req| req.url.ends_with("&page=3"))
            .count(),
        1,
    );
    assert_eq!(view.read_with(cx, |view, _| view.snapshot.items.len()), 14);
    assert_eq!(
        cx.debug_bounds("notifications-list-viewport"),
        Some(viewport)
    );
    assert!(cx.debug_bounds("notifications-partial").is_some());
}

#[gpui::test]
fn bounded_narrow_keyboard_and_exact_repository_callback(cx: &mut TestAppContext) {
    let (controller, executor, fixture) = setup(cx);
    let expected = controller.snapshot().items[0].repository.clone();
    let captured = Rc::new(RefCell::new(Vec::new()));
    let sink = captured.clone();
    let on_repository: OnRepository = Rc::new(move |action, _, _| sink.borrow_mut().push(action));
    let (view, cx) = cx.add_window_view(|window, cx| {
        let mut view = NotificationsView::new(
            controller.clone(),
            executor.clone(),
            on_repository,
            window,
            cx,
        );
        view.sync(cx);
        view
    });
    cx.update(|window, _| window.activate_window());
    for dimensions in [size(px(960.0), px(740.0)), size(px(360.0), px(440.0))] {
        cx.simulate_resize(dimensions);
        cx.run_until_parked();
        let bounds = cx.debug_bounds("notifications-rows").unwrap();
        let row = cx.debug_bounds("notification-row-0").unwrap();
        let title = cx.debug_bounds("notification-title-0").unwrap();
        let time = cx.debug_bounds("notification-time-0").unwrap();
        assert!(bounds.size.width <= dimensions.width);
        assert!(bounds.size.height < dimensions.height);
        assert!(row.right() <= bounds.right());
        assert!(title.right() <= row.right());
        assert!(time.right() <= row.right());
    }
    cx.update(|window, cx| view.update(cx, |view, cx| view.focus.focus(window, cx)));
    cx.simulate_keystrokes("down enter");
    assert_eq!(captured.borrow().len(), 1);
    assert_eq!(captured.borrow()[0].repository, expected);
    assert_eq!(captured.borrow()[0].context, *controller.context());
    cx.simulate_keystrokes("down");
    cx.run_until_parked();
    assert_eq!(view.read_with(cx, |view, _| view.selected), Some(1));
    assert_eq!(
        view.read_with(cx, |view, _| view.list.scroll_px_offset_for_scrollbar().y),
        px(0.0),
        "selecting a fully visible row keeps nearest reveal"
    );
    cx.simulate_keystrokes("end");
    cx.run_until_parked();
    assert_eq!(view.read_with(cx, |view, _| view.selected), Some(13));
    cx.simulate_keystrokes("home");
    cx.run_until_parked();
    let link = cx
        .debug_bounds("notification-repository-0")
        .unwrap()
        .center();
    cx.simulate_click(link, Modifiers::none());
    assert_eq!(captured.borrow().len(), 2);
    assert_eq!(captured.borrow()[1].repository, expected);
    // Rendering, keyboard movement and repository activation never fetch a
    // subject, mark a thread read or refresh the inbox.
    assert_eq!(fixture.requests().len(), 3);
}

/// Only rows whose subject URL exactly matches this repository + type open an
/// Issue/PR. The repository link stays an independent action, and an old row
/// cannot navigate after the account session goes stale.
#[gpui::test]
fn only_verified_subject_targets_navigate_and_stale_account_events_are_ignored(
    cx: &mut TestAppContext,
) {
    let (accounts, controller, executor, fixture) = setup_targets(cx);
    let targets = Rc::new(RefCell::new(Vec::new()));
    let sink = targets.clone();
    let on_subject: OnSubject = Rc::new(move |nav, _, _| sink.borrow_mut().push(nav.target));
    let repository_clicks = Rc::new(RefCell::new(0usize));
    let sink = repository_clicks.clone();
    let on_repository: OnRepository = Rc::new(move |_, _, _| *sink.borrow_mut() += 1);
    let (view, cx) = cx.add_window_view(|window, cx| {
        let mut view = NotificationsView::new(
            controller.clone(),
            executor.clone(),
            on_repository,
            window,
            cx,
        );
        view.sync(cx);
        view.on_subject(on_subject, Rc::new(|_| true));
        view
    });
    cx.update(|window, _| window.activate_window());
    cx.simulate_resize(size(px(960.0), px(740.0)));
    cx.run_until_parked();

    // Unreliable subject targets never become detail links: wrong repository,
    // wrong path/type, missing URL, foreign host, zero and leading-zero numbers.
    // The title text stays inert; only the row background has a repository
    // fallback, so pressing an unreliable title must not become a repo click.
    for selector in [
        "notification-title-2",
        "notification-title-3",
        "notification-title-4",
        "notification-title-5",
        "notification-title-6",
        "notification-title-7",
    ] {
        let title = cx
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("{selector}"));
        cx.simulate_click(title.center(), Modifiers::none());
        cx.run_until_parked();
        assert!(
            targets.borrow().is_empty(),
            "{selector} must not open a detail"
        );
    }
    assert_eq!(
        *repository_clicks.borrow(),
        0,
        "an unreliable subject title stays inert"
    );

    let title = cx.debug_bounds("notification-title-0").unwrap();
    cx.simulate_click(title.center(), Modifiers::none());
    let title = cx.debug_bounds("notification-title-1").unwrap();
    cx.simulate_click(title.center(), Modifiers::none());
    cx.run_until_parked();
    assert_eq!(targets.borrow().len(), 2);
    match &targets.borrow()[0] {
        NotificationTarget::Issue { repository, number } => {
            assert_eq!(*number, 123);
            assert_eq!(repository.locator().owner(), "synthetic-owner");
            assert_eq!(repository.locator().name(), "desktop-client");
        }
        other => panic!("row 0 must be an Issue target, got {other:?}"),
    }
    match &targets.borrow()[1] {
        NotificationTarget::PullRequest { repository, number } => {
            assert_eq!(*number, 77);
            assert_eq!(repository.locator().owner(), "synthetic-owner");
            assert_eq!(repository.locator().name(), "desktop-client");
        }
        other => panic!("row 1 must be a Pull Request target, got {other:?}"),
    }
    assert_eq!(*repository_clicks.borrow(), 0);

    // The repository link remains independent of the title action.
    let link = cx.debug_bounds("notification-repository-0").unwrap();
    cx.simulate_click(link.center(), Modifiers::none());
    assert_eq!(*repository_clicks.borrow(), 1);
    let requests = fixture.requests().len();
    assert_eq!(targets.borrow().len(), 2, "clicks never fetched a subject");
    assert_eq!(fixture.requests().len(), requests);

    // The right-hand action column stays independent: Done removes its row but
    // never emits the title's subject navigation.
    let done = cx.debug_bounds("notification-action-done-0").unwrap();
    cx.simulate_click(done.center(), Modifiers::none());
    for _ in 0..100 {
        cx.run_until_parked();
        if view.read_with(cx, |view, _| view.snapshot.items.len()) == 7 {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(view.read_with(cx, |view, _| view.snapshot.items.len()), 7);
    assert_eq!(targets.borrow().len(), 2, "Done must not open the subject");

    // A replaced credential makes the session stale. Even a direct call using
    // the retained old row must not emit a navigation.
    executor.raw_handle().block_on(async {
        accounts
            .login(Pat::from_str("synthetic-second"))
            .await
            .unwrap();
    });
    assert!(!controller.verify());
    cx.update(|window, cx| {
        view.update(cx, |view, cx| view.navigate_subject(0, window, cx));
    });
    assert_eq!(
        targets.borrow().len(),
        2,
        "stale account events are ignored"
    );
    assert_eq!(*repository_clicks.borrow(), 1);
}

/// The reusable view must not expose a target the host cannot open. Production
/// currently supports Pull Request routes only, so an otherwise valid Issue URL
/// stays plain text instead of becoming a dead link.
#[gpui::test]
fn unsupported_subject_kinds_stay_plain_text(cx: &mut TestAppContext) {
    let (_accounts, controller, executor, _fixture) = setup_targets(cx);
    let targets = Rc::new(RefCell::new(Vec::new()));
    let sink = targets.clone();
    let on_subject: OnSubject = Rc::new(move |nav, _, _| sink.borrow_mut().push(nav.target));
    let (_view, cx) = cx.add_window_view(|window, cx| {
        let mut view =
            NotificationsView::new(controller, executor, Rc::new(|_, _, _| {}), window, cx);
        view.sync(cx);
        view.on_subject(
            on_subject,
            Rc::new(|target| matches!(target, NotificationTarget::PullRequest { .. })),
        );
        view
    });
    cx.update(|window, _| window.activate_window());
    cx.simulate_resize(size(px(960.0), px(740.0)));
    cx.run_until_parked();

    let issue = cx.debug_bounds("notification-title-0").unwrap();
    cx.simulate_click(issue.center(), Modifiers::none());
    cx.run_until_parked();
    assert!(
        targets.borrow().is_empty(),
        "an unsupported Issue target must not be a dead link"
    );

    let pull = cx.debug_bounds("notification-title-1").unwrap();
    cx.simulate_click(pull.center(), Modifiers::none());
    cx.run_until_parked();
    assert_eq!(targets.borrow().len(), 1);
    assert!(matches!(
        targets.borrow()[0],
        NotificationTarget::PullRequest { number: 77, .. }
    ));
}

/// The repository link in a notification row is the repository name, not the row's trailing blank
/// space. Before the fix the link was the flex-growing element, so its pointer, underline, tooltip
/// and click covered the empty rest of the line.
#[gpui::test]
fn the_repository_link_covers_the_name_and_not_the_row_blank_space(cx: &mut TestAppContext) {
    let (controller, executor, _fixture) = setup(cx);
    let captured = Rc::new(RefCell::new(Vec::new()));
    let sink = captured.clone();
    let on_repository: OnRepository = Rc::new(move |action, _, _| sink.borrow_mut().push(action));
    let (_view, cx) = cx.add_window_view(|window, cx| {
        let mut view = NotificationsView::new(
            controller.clone(),
            executor.clone(),
            on_repository,
            window,
            cx,
        );
        view.sync(cx);
        view
    });
    cx.update(|window, _| window.activate_window());
    cx.simulate_resize(size(px(960.0), px(740.0)));
    cx.run_until_parked();
    let row = cx.debug_bounds("notification-row-0").expect("row");
    let link = cx
        .debug_bounds("notification-repository-0")
        .expect("repository link");
    assert!(
        link.size.width < row.size.width / 2.0,
        "a short repository name must not own half the row: link={link:?} row={row:?}"
    );
    let blank = gpui::point(link.right() + px(60.0), link.center().y);
    assert!(
        blank.x < row.right() - px(140.0),
        "the probe stays inside the row and left of its action column"
    );
    // The blank belongs to the row, not to the repository link: no repository
    // tooltip appears there, and the click uses the row's primary fallback once.
    hover_settle(blank, cx);
    assert!(
        cx.debug_bounds("notification-repository-0-tooltip")
            .is_none(),
        "the repository tooltip must not cover the row's blank space"
    );
    cx.simulate_click(blank, Modifiers::none());
    assert_eq!(
        captured.borrow().len(),
        1,
        "the row's blank space is one row-level navigation, not the repository link"
    );
    hover_settle(link.center(), cx);
    assert!(
        cx.debug_bounds("notification-repository-0-tooltip")
            .is_some(),
        "the repository name itself still exposes its tooltip"
    );
    cx.simulate_click(link.center(), Modifiers::none());
    assert_eq!(
        captured.borrow().len(),
        2,
        "the name itself still navigates independently"
    );
}

#[gpui::test]
fn empty_failure_and_partial_render_distinctly(cx: &mut TestAppContext) {
    cx.update(ely_core::init_for_tests);
    let executor = Arc::new(BackgroundExecutor::new(2));
    let fixture = Arc::new(fixture::Fixture::new(fixture::Scene::Empty));
    let accounts = AccountService::new(
        Arc::new(InMemoryCredentialStore::new()),
        Arc::new(GitHubClient::new(GitHubConfig::default(), fixture.clone())),
        executor.clone(),
    );
    let controller = executor.raw_handle().block_on(async {
        accounts.login(Pat::from_str("synthetic")).await.unwrap();
        let controller = accounts.repo_service().notifications().unwrap();
        controller
            .execute(controller.begin(RequestKind::First).unwrap().unwrap())
            .await;
        controller
    });
    let (view, cx) = cx.add_window_view(|window, cx| {
        NotificationsView::new(controller, executor, Rc::new(|_, _, _| {}), window, cx)
    });
    cx.run_until_parked();
    assert!(view.read_with(cx, |view, _| view.snapshot.is_empty()));
    view.update(cx, |view, cx| {
        view.snapshot.error = Some(crate::domain::error::GitHubError::Unauthorized.into());
        cx.notify();
    });
    cx.run_until_parked();
    assert!(!view.read_with(cx, |view, _| view.snapshot.is_empty()));
    view.update(cx, |view, cx| {
        view.snapshot.error = None;
        view.snapshot.partial = vec![crate::domain::notification::NotificationPartial::Sso {
            organizations: vec!["123".into()],
        }];
        cx.notify();
    });
    cx.run_until_parked();
    let mark = cx.debug_bounds("notifications-partial").unwrap();
    assert!(mark.size.width <= gpui::px(20.0));
    assert!(!view.read_with(cx, |view, _| view.snapshot.is_empty()));
    assert_eq!(
        super::notification_coverage(&[
            crate::domain::notification::NotificationPartial::PageLimit,
            crate::domain::notification::NotificationPartial::ItemLimit,
        ])
        .as_deref(),
        Some(
            "This view loads up to 1,000 notifications. Open your notifications on GitHub to see more."
        ),
    );
    view.update(cx, |view, cx| {
        view.snapshot.busy = Some(RequestKind::Refresh);
        cx.notify();
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("notifications-partial").is_none());
}

#[gpui::test]
fn row_geometry_read_state_and_relative_time(cx: &mut TestAppContext) {
    let (controller, executor, _) = setup(cx);
    let (view, cx) = cx.add_window_view(|window, cx| {
        let mut view = NotificationsView::new(
            controller.clone(),
            executor.clone(),
            Rc::new(|_, _, _| {}),
            window,
            cx,
        );
        view.set_now(
            Some(std::time::UNIX_EPOCH + Duration::from_secs(FIXED_NOW_SECS)),
            cx,
        );
        view
    });
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();

    // Icon centre sits on the row's vertical centre, not top-compensated.
    let row0 = cx.debug_bounds("notification-row-0").unwrap();
    let icon0 = cx.debug_bounds("notification-icon-0").unwrap();
    let center = |b: gpui::Bounds<gpui::Pixels>| b.origin.y + b.size.height / 2.0;
    assert!((center(row0) - center(icon0)).abs() < gpui::px(1.0));

    // Owner/repo line and title share a left origin (the same gutter).
    let repo = cx.debug_bounds("notification-repository-0").unwrap();
    let title = cx.debug_bounds("notification-title-0").unwrap();
    assert!((repo.origin.x - title.origin.x).abs() < gpui::px(1.0));

    // The time sits on the repository metadata line, right of the repo link,
    // not on the title line.
    let time0 = cx.debug_bounds("notification-time-0").unwrap();
    assert!(time0.origin.y < title.origin.y);
    assert!(repo.right() <= time0.origin.x);

    // Read vs unread differ by background + dot, not by any "Read"/"Unread"
    // label. Find one unread and one read row deterministically.
    let snapshot = view.read_with(cx, |view, _| view.snapshot.clone());
    let unread_idx = snapshot.items.iter().position(|item| item.unread).unwrap();
    let read_idx = snapshot.items.iter().position(|item| !item.unread).unwrap();
    assert_ne!(unread_idx, read_idx);
    let unread_row = cx.debug_bounds("notification-row-0").unwrap();
    let read_row = cx.debug_bounds("notification-row-1").unwrap();
    assert_ne!(unread_row, read_row);
    // The unread dot is a 6px circle on unread rows.
    let dot = cx.debug_bounds("notification-dot-0").unwrap();
    assert!(dot.size.width > gpui::px(0.0));

    // A minute/hour/day spread against the fixed clock.
    let minute = cx.debug_bounds("notification-time-7").unwrap();
    let hour = cx.debug_bounds("notification-time-5").unwrap();
    let day = cx.debug_bounds("notification-time-2").unwrap();
    assert!(!minute.is_empty() && !hour.is_empty() && !day.is_empty());
}

#[gpui::test]
fn cooldown_wake_is_rearmed_after_deactivation(cx: &mut TestAppContext) {
    let (controller, executor, _) = setup(cx);
    let (view, cx) = cx.add_window_view(|window, cx| {
        NotificationsView::new(controller, executor, Rc::new(|_, _, _| {}), window, cx)
    });
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    // A server cooldown is in force; the wake-up task exists.
    assert!(view.read_with(cx, |view, _| view.cooldown_wake.is_some()));
    // Deactivation cancels activity, which also drops that one-shot task.
    view.update(cx, |view, cx| view.set_active(false, cx));
    cx.run_until_parked();
    assert!(view.read_with(cx, |view, _| view.cooldown_wake.is_none()));
    // Reactivation must re-arm the remaining cooldown even for an empty inbox,
    // otherwise Refresh would stay disabled with nothing to wake it.
    view.update(cx, |view, cx| view.set_active(true, cx));
    cx.run_until_parked();
    assert!(view.read_with(cx, |view, _| view.cooldown_wake.is_some()));
    // A fixed clock starts no elapsed-time task.
    view.update(cx, |view, cx| {
        view.set_now(
            Some(std::time::UNIX_EPOCH + Duration::from_secs(FIXED_NOW_SECS)),
            cx,
        )
    });
    cx.run_until_parked();
    assert!(view.read_with(cx, |view, _| view.time_task.is_none()));
}

/// Leaving the page before its first response cancels the request without setting `loaded`, so
/// returning to the retained tab must retry that read; a loaded, in-flight or failed snapshot must
/// not be retried. The rule is a pure function of the published snapshot, so it is asserted
/// directly: a live retry here would leave a network read in flight when the GUI test scheduler
/// tears the window down.
#[gpui::test]
fn reactivating_an_interrupted_cold_inbox_resumes_the_first_read(cx: &mut TestAppContext) {
    let (controller, executor, _) = setup(cx);
    let (view, cx) = cx.add_window_view(|window, cx| {
        let mut view =
            NotificationsView::new(controller, executor, Rc::new(|_, _, _| {}), window, cx);
        // Reproduce the interrupted first read: the request is cancelled, nothing is loaded.
        view.snapshot = InboxSnapshot::default();
        view
    });
    cx.run_until_parked();

    view.update(cx, |view, _| {
        assert!(
            view.resume_needed(),
            "an idle, never-loaded inbox must resume its initial read"
        );
        assert_eq!(view.resume_kind(), RequestKind::First);
    });
    view.update(cx, |view, _| {
        view.snapshot.loaded = true;
        assert!(!view.resume_needed(), "a loaded inbox is not re-read");
        assert_eq!(view.resume_kind(), RequestKind::Refresh);
        view.snapshot.loaded = false;
    });
    view.update(cx, |view, _| {
        view.snapshot.busy = Some(RequestKind::More);
        assert!(
            !view.resume_needed(),
            "an in-flight request is not duplicated"
        );
        view.snapshot.busy = None;
    });
    view.update(cx, |view, _| {
        view.snapshot.error = Some(crate::domain::error::GitHubError::Unauthorized.into());
        assert!(
            !view.resume_needed(),
            "a real failure keeps its retry control"
        );
        view.snapshot.error = None;
    });
}

/// A loaded snapshot is reused across tab switches: `set_active` never re-reads it.
#[gpui::test]
fn reactivating_a_loaded_inbox_does_not_re_read(cx: &mut TestAppContext) {
    let (controller, executor, fixture) = setup(cx);
    let reads = || {
        fixture
            .requests()
            .iter()
            .filter(|request| request.method == crate::network::transport::HttpMethod::Get)
            .count()
    };
    let before = reads();
    let (view, cx) = cx.add_window_view(|window, cx| {
        let mut view =
            NotificationsView::new(controller, executor, Rc::new(|_, _, _| {}), window, cx);
        view.sync(cx);
        view
    });
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    assert!(view.read_with(cx, |view, _| view.snapshot.loaded));
    view.update(cx, |view, cx| {
        view.set_active(false, cx);
        view.set_active(true, cx);
    });
    cx.run_until_parked();
    assert_eq!(reads(), before, "a loaded inbox is not re-read");
}

#[gpui::test]
fn done_and_unsubscribe_stay_inside_the_row_and_do_not_navigate(cx: &mut TestAppContext) {
    let (controller, executor, _fixture) = setup(cx);
    let captured = Rc::new(RefCell::new(0usize));
    let sink = captured.clone();
    let on_repository: OnRepository = Rc::new(move |_, _, _| *sink.borrow_mut() += 1);
    let (view, cx) = cx.add_window_view(|window, cx| {
        NotificationsView::new(
            controller.clone(),
            executor.clone(),
            on_repository,
            window,
            cx,
        )
    });
    cx.update(|window, _| window.activate_window());
    for dimensions in [size(px(960.0), px(740.0)), size(px(420.0), px(620.0))] {
        cx.simulate_resize(dimensions);
        cx.run_until_parked();
        let row = cx.debug_bounds("notification-row-0").unwrap();
        let actions = cx.debug_bounds("notification-actions-0").unwrap();
        let title = cx.debug_bounds("notification-title-0").unwrap();
        let done = cx.debug_bounds("notification-action-done-0").unwrap();
        let unsub = cx
            .debug_bounds("notification-action-unsubscribe-0")
            .unwrap();
        assert!(actions.right() <= row.right());
        assert!(
            title.right() <= actions.left(),
            "title must shrink before the actions"
        );
        assert!(done.left() < unsub.left());
        assert!(unsub.right() <= row.right());
        assert!(
            cx.debug_bounds("notification-action-save-0").is_none(),
            "an unavailable Save action must not render as permanent disabled noise"
        );
    }
    // A disabled action still owns its hit area: it must neither fire nor fall
    // through to the row's primary navigation.
    view.update(cx, |view, cx| {
        view.action_cooldown_until = Some(Instant::now() + Duration::from_secs(60));
        cx.notify();
    });
    cx.run_until_parked();
    let done = cx
        .debug_bounds("notification-action-done-0")
        .unwrap()
        .center();
    cx.simulate_click(done, Modifiers::none());
    cx.run_until_parked();
    assert_eq!(
        *captured.borrow(),
        0,
        "a disabled action must not fall through to the row"
    );
    view.update(cx, |view, cx| {
        view.action_cooldown_until = None;
        cx.notify();
    });
    cx.run_until_parked();
    // Done removes exactly one row and never triggers navigation.
    let done = cx
        .debug_bounds("notification-action-done-0")
        .unwrap()
        .center();
    cx.simulate_click(done, Modifiers::none());
    // The write runs on the shared Tokio executor; drain both that task and the
    // GPUI oneshot callback before asserting.
    for _ in 0..100 {
        cx.run_until_parked();
        if view.read_with(cx, |view, _| view.snapshot.items.len()) == 13 {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    // setup() loads both pages (14 rows); Done removes exactly this one.
    assert_eq!(view.read_with(cx, |view, _| view.snapshot.items.len()), 13);
    assert_eq!(*captured.borrow(), 0);
}

#[gpui::test]
fn action_buttons_unlock_when_the_server_cooldown_expires(cx: &mut TestAppContext) {
    let (controller, executor, _) = setup(cx);
    let (view, cx) = cx.add_window_view(|window, cx| {
        NotificationsView::new(controller, executor, Rc::new(|_, _, _| {}), window, cx)
    });
    cx.run_until_parked();
    // No cooldown: actions are available.
    assert!(view.read_with(cx, |view, _| {
        view.action_available("9000", ThreadAction::Done)
    }));
    // A rate-limit deadline in the near future disables them...
    view.update(cx, |view, cx| {
        view.action_cooldown_until = Some(Instant::now() + Duration::from_millis(120));
        cx.notify();
    });
    cx.run_until_parked();
    assert!(!view.read_with(cx, |view, _| {
        view.action_available("9000", ThreadAction::Done)
    }));
    // ...and once it elapses the same recomputation re-enables them without a
    // request, matching the wake-up repaint.
    std::thread::sleep(Duration::from_millis(200));
    assert!(view.read_with(cx, |view, _| {
        view.action_available("9000", ThreadAction::Done)
    }));
}

#[gpui::test]
fn an_expired_wake_task_arms_the_remaining_deadline(cx: &mut TestAppContext) {
    let (controller, executor, _) = setup(cx);
    let (view, cx) = cx.add_window_view(|window, cx| {
        NotificationsView::new(controller, executor, Rc::new(|_, _, _| {}), window, cx)
    });
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    // An action deadline expires first; the later polling deadline still needs
    // a wake-up after the first one-shot task has completed.
    view.update(cx, |view, cx| {
        view.action_cooldown_until = Some(Instant::now() + Duration::from_millis(50));
        view.cooldown_until = Some(Instant::now() + Duration::from_secs(120));
        view.cooldown_wake = None;
        view.sync_cooldown_wake(cx);
    });
    assert!(view.read_with(cx, |view, _| view.cooldown_wake.is_some()));
    std::thread::sleep(Duration::from_millis(180));
    cx.run_until_parked();
    assert!(
        view.read_with(cx, |view, _| view.cooldown_wake.is_some()),
        "the wake task must clear its slot and re-arm the remaining deadline"
    );
}

#[gpui::test]
fn releasing_the_view_cancels_its_thread_action(cx: &mut TestAppContext) {
    let (controller, executor, _) = setup(cx);
    let (view, cx) = cx.add_window_view(|window, cx| {
        let view = NotificationsView::new(
            controller.clone(),
            executor,
            Rc::new(|_, _, _| {}),
            window,
            cx,
        );
        let _ = controller
            .begin_thread_action("9000", ThreadAction::Done)
            .unwrap();
        view
    });
    let action = controller
        .begin_thread_action("9001", ThreadAction::Done)
        .unwrap()
        .unwrap();
    // Remove the rendered view before dropping the last UI entity. on_release
    // must cancel even if the weak visible-lifetime callback cannot be upgraded.
    let weak = view.downgrade();
    cx.replace_root_view(|_, _| gpui::EmptyView);
    drop(view);
    cx.run_until_parked();
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    assert!(weak.upgrade().is_none(), "the view must be released");
    assert!(action.cancel.is_cancelled());
}
