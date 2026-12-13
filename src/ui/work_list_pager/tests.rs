use super::*;
use gpui::actions;

actions!(pager_tests, [CancelEscape]);
use gpui::{Context, KeyUpEvent, Keystroke, Modifiers, Render, TestAppContext, VisualTestContext};

struct Pane {
    current: usize,
    last: usize,
    busy: bool,
    loading: bool,
    pane_width: Pixels,
    targets: Vec<usize>,
}

impl Render for Pane {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pane = cx.weak_entity();
        let pager = numbered_pager(
            self.current,
            PageNumbers::Direct {
                last: self.last,
                visited_beyond_end: Vec::new(),
            },
            PagerOptions {
                next: false,
                last: None,
                additional_pages: Vec::new(),
                busy: self.busy,
                loading: self.loading,
                summary: None,
            },
            cx,
            move |page, _, cx| {
                let _ = pane.update(cx, |pane, cx| {
                    pane.targets.push(page);
                    pane.current = page;
                    cx.notify();
                });
            },
        );
        div().size_full().flex().items_end().justify_end().child(
            div()
                .debug_selector(|| "pager-pane".into())
                .w(self.pane_width)
                .overflow_hidden()
                .child(div().w(px(1200.0)).children(pager)),
        )
    }
}

fn bounds(cx: &mut VisualTestContext, selector: &'static str) -> Bounds<Pixels> {
    cx.debug_bounds(selector).expect(selector)
}

fn click(cx: &mut VisualTestContext, selector: &'static str) {
    let at = bounds(cx, selector).center();
    cx.simulate_click(at, Modifiers::none());
    cx.run_until_parked();
}

fn activate_focused_button(cx: &mut VisualTestContext) {
    cx.simulate_keystrokes("enter");
    cx.simulate_event(KeyUpEvent {
        keystroke: Keystroke::parse("enter").unwrap(),
    });
    cx.run_until_parked();
}

struct ResultRange {
    history: PageHistory,
    selected: Option<usize>,
}

impl Render for ResultRange {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.weak_entity();
        div().size_full().flex().items_end().children(pager(
            &self.history,
            PagerOptions {
                next: false,
                last: Some(6),
                additional_pages: Vec::new(),
                busy: false,
                loading: false,
                summary: Some("167 matches".into()),
            },
            cx,
            move |page, _, cx| {
                let _ = view.update(cx, |view, _| view.selected = Some(page));
            },
        ))
    }
}

#[gpui::test]
fn numbered_pager_keeps_the_new_direct_range_and_the_visited_page_above_it(
    cx: &mut TestAppContext,
) {
    cx.update(ely_core::init_for_tests);
    let (view, cx) = cx.add_window_view(|_, _| {
        let mut history = PageHistory::default();
        history.insert(1, 20);
        history.insert(10, 30);
        ResultRange {
            history,
            selected: None,
        }
    });
    cx.simulate_resize(size(px(1000.0), px(420.0)));
    cx.run_until_parked();
    assert!(cx.debug_bounds("pager-page-10").is_some());
    assert!(cx.debug_bounds("pager-page-6").is_some());
    assert!(cx.debug_bounds("pager-page-7").is_none());
    assert!(cx.debug_bounds("pager-gap").is_none());
    for selector in [
        "pager-page-1",
        "pager-page-2",
        "pager-page-3",
        "pager-page-4",
        "pager-page-5",
        "pager-page-6",
    ] {
        let page = bounds(cx, selector);
        assert!(
            (page.size.width - page.size.height).abs() <= px(1.0),
            "single-digit page is not square: {selector} {page:?}"
        );
    }
    let summary = bounds(cx, "pager-status");
    assert!(bounds(cx, "pager-page-6").right() <= summary.left());
    let first = bounds(cx, "pager-page-1");
    let last = bounds(cx, "pager-page-10");
    let controls_center = (first.left() + last.right()) / 2.0;
    assert!((controls_center - px(500.0)).abs() <= px(1.0));
    let one_digit = bounds(cx, "pager-page-1");
    let two_digit = bounds(cx, "pager-page-10");
    assert!(two_digit.size.width > one_digit.size.width);
    click(cx, "pager-page-3");
    assert_eq!(view.read_with(cx, |view, _| view.selected), Some(3));

    cx.simulate_resize(size(px(110.0), px(420.0)));
    cx.run_until_parked();
    let picker = bounds(cx, "pager-page-picker");
    let summary = bounds(cx, "pager-status");
    assert!(picker.right() <= summary.left());
}

#[gpui::test]
fn numbered_pager_grows_from_a_gap_to_all_sixteen_pages_as_the_pane_widens(
    cx: &mut TestAppContext,
) {
    cx.update(ely_core::init_for_tests);
    let (view, cx) = cx.add_window_view(|_, _| Pane {
        current: 1,
        last: 16,
        busy: false,
        loading: false,
        pane_width: px(360.0),
        targets: Vec::new(),
    });
    cx.simulate_resize(size(px(1200.0), px(420.0)));
    let selectors = [
        "pager-page-1",
        "pager-page-2",
        "pager-page-3",
        "pager-page-4",
        "pager-page-5",
        "pager-page-6",
        "pager-page-7",
        "pager-page-8",
        "pager-page-9",
        "pager-page-10",
        "pager-page-11",
        "pager-page-12",
        "pager-page-13",
        "pager-page-14",
        "pager-page-15",
        "pager-page-16",
    ];
    let mut counts = Vec::new();
    for width in [360.0, 650.0, 1050.0] {
        view.update(cx, |view, cx| {
            view.pane_width = px(width);
            cx.notify();
        });
        cx.run_until_parked();
        let pane = bounds(cx, "pager-pane");
        let hit_targets: Vec<_> = selectors
            .iter()
            .filter_map(|selector| cx.debug_bounds(selector))
            .collect();
        assert!(
            hit_targets
                .iter()
                .all(|target| { target.left() >= pane.left() && target.right() <= pane.right() })
        );
        assert_eq!(cx.debug_bounds("pager-gap-after").is_some(), width < 1050.0);
        assert_eq!(view.read_with(cx, |view, _| view.current), 1);
        eprintln!(
            "pane width={width}, visible page hit targets={}",
            hit_targets.len()
        );
        counts.push(hit_targets.len());
    }
    assert!(counts[0] < counts[1] && counts[1] < counts[2], "{counts:?}");
    assert_eq!(counts[2], 16);
}

#[gpui::test]
fn numbered_pager_fits_a_resizing_clipped_pane_and_opens_exact_gap_targets(
    cx: &mut TestAppContext,
) {
    cx.update(|cx| {
        ely_core::init_for_tests(cx);
        // The real application binds Escape to tab-drag cancellation. Use a local action here so
        // this shared pager test also compiles in standalone example targets.
        cx.bind_keys([gpui::KeyBinding::new("escape", CancelEscape, None)]);
    });
    let (view, cx) = cx.add_window_view(|_, _| Pane {
        current: 320,
        last: 667,
        busy: false,
        loading: false,
        pane_width: px(730.0),
        targets: Vec::new(),
    });
    cx.simulate_resize(size(px(1000.0), px(420.0)));
    cx.run_until_parked();
    let pane = bounds(cx, "pager-pane");
    let prior = bounds(cx, "pager-previous");
    let after = bounds(cx, "pager-next");
    let current = bounds(cx, "pager-page-320");
    assert!(prior.left() >= pane.left() && after.right() <= pane.right());
    assert!(current.top() - pane.top() >= px(5.0));
    assert!(pane.bottom() - current.bottom() >= px(5.0));
    assert!(current.size.height >= px(28.0));
    eprintln!("wide pane={pane:?}, current hit target={current:?}");

    let left = bounds(cx, "pager-gap-before");
    click(cx, "pager-gap-before");
    let popup = bounds(cx, "pager-gap-menu");
    assert!(popup.top() >= px(8.0) && popup.bottom() <= left.top() - px(3.0));
    assert!(popup.left() >= px(8.0) && popup.right() < px(1000.0));
    let second = bounds(cx, "pager-menu-page-2");
    assert!(popup.contains(&second.center()));
    assert!(cx.debug_bounds("pager-menu-page-317").is_none());
    cx.simulate_event(gpui::ScrollEvent {
        position: popup.center(),
        delta: gpui::ScrollDelta::Pixels(point(px(0.0), px(-240.0))),
        ..Default::default()
    });
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("pager-menu-page-2")
            .is_none_or(|row| !popup.contains(&row.center()))
    );
    let menu_focus = cx
        .update(|window, cx| window.focused(cx))
        .expect("the open menu holds focus");
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("pager-gap-menu").is_none(),
        "the real Escape closes only the page menu"
    );
    let trigger_focus = cx
        .update(|window, cx| window.focused(cx))
        .expect("Escape restores a pager control");
    assert_ne!(trigger_focus, menu_focus);
    assert!(cx.update(|window, _| trigger_focus.is_focused(window)));
    // Escape restores the ellipsis, so Enter opens that same range again.
    activate_focused_button(cx);
    assert!(bounds(cx, "pager-gap-menu").contains(&bounds(cx, "pager-menu-page-2").center()));

    let dismiss_at = point(px(950.0), px(30.0));
    cx.simulate_click(dismiss_at, Modifiers::none());
    cx.run_until_parked();
    assert!(cx.debug_bounds("pager-gap-menu").is_none());

    click(cx, "pager-gap-after");
    let popup = bounds(cx, "pager-gap-menu");
    let first = bounds(cx, "pager-menu-page-323");
    assert!(popup.contains(&first.center()));
    cx.simulate_keystrokes("end");
    cx.run_until_parked();
    let last_hidden = bounds(cx, "pager-menu-page-666");
    assert!(popup.contains(&last_hidden.center()));
    assert!(last_hidden.right() >= popup.right() - px(6.0));
    eprintln!("right menu={popup:?}, scrolled distant target={last_hidden:?}");
    cx.simulate_click(
        point(last_hidden.right() - px(2.0), last_hidden.center().y),
        Modifiers::none(),
    );
    cx.run_until_parked();
    assert!(cx.debug_bounds("pager-gap-menu").is_none());
    assert_eq!(view.read_with(cx, |view, _| view.targets.clone()), [666]);

    view.update(cx, |view, cx| {
        view.pane_width = px(213.0);
        cx.notify();
    });
    cx.run_until_parked();
    let pane = bounds(cx, "pager-pane");
    let picker = bounds(cx, "pager-page-picker");
    assert!(pane.contains(&picker.center()));
    assert!(cx.debug_bounds("pager-page-1").is_none());
    // Selection returned focus to the current-page control, which becomes the picker.
    activate_focused_button(cx);
    assert!(cx.debug_bounds("pager-gap-menu").is_some());
    view.update(cx, |view, cx| {
        view.pane_width = px(85.0);
        cx.notify();
    });
    cx.run_until_parked();
    let clamped = bounds(cx, "pager-gap-menu");
    assert!(clamped.right() <= px(992.0), "{clamped:?}");
    cx.simulate_keystrokes("home down enter");
    cx.run_until_parked();
    assert_eq!(view.read_with(cx, |view, _| view.targets.clone()), [666, 2]);
    assert!(cx.debug_bounds("pager-gap-menu").is_none());
    eprintln!("clipped narrow pane={pane:?}, picker={picker:?}");
}

#[gpui::test]
fn numbered_pager_displays_foreground_loading_independently_of_navigation_lock(
    cx: &mut TestAppContext,
) {
    cx.update(ely_core::init_for_tests);
    let (view, cx) = cx.add_window_view(|_, _| Pane {
        current: 320,
        last: 667,
        busy: false,
        loading: false,
        pane_width: px(730.0),
        targets: Vec::new(),
    });
    cx.simulate_resize(size(px(1000.0), px(420.0)));
    cx.run_until_parked();
    let current = bounds(cx, "pager-page-320");
    assert!(cx.debug_bounds("pager-loading").is_none());
    view.update(cx, |view, cx| {
        view.busy = true;
        cx.notify();
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("pager-loading").is_none());
    click(cx, "pager-next");
    assert!(view.read_with(cx, |view, _| view.targets.is_empty()));
    view.update(cx, |view, cx| {
        view.loading = true;
        cx.notify();
    });
    cx.run_until_parked();
    assert_eq!(bounds(cx, "pager-loading"), current);
    view.update(cx, |view, cx| {
        view.busy = false;
        view.pane_width = px(85.0);
        cx.notify();
    });
    cx.run_until_parked();
    assert_eq!(bounds(cx, "pager-loading"), bounds(cx, "pager-page-picker"));
    click(cx, "pager-page-picker");
    cx.simulate_keystrokes("end enter");
    cx.run_until_parked();
    assert_eq!(view.read_with(cx, |view, _| view.targets.clone()), [667]);
    view.update(cx, |view, cx| {
        view.loading = false;
        cx.notify();
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("pager-loading").is_none());
}

/// A page chosen inside an open gap menu stays chosen when the measured pane width changes the
/// visible window. The menu's row offset used to be resolved against whatever range the new width
/// produced, so widening 360 to 650 turned a highlight on page 10 into page 15.
#[gpui::test]
fn open_gap_menu_keeps_the_chosen_page_when_the_pane_resizes(cx: &mut TestAppContext) {
    cx.update(ely_core::init_for_tests);
    let (view, cx) = cx.add_window_view(|_, _| Pane {
        current: 1,
        last: 16,
        busy: false,
        loading: false,
        pane_width: px(360.0),
        targets: Vec::new(),
    });
    cx.simulate_resize(size(px(1200.0), px(420.0)));
    cx.run_until_parked();
    // Choose the same open-menu row on every run: at 360px the after-gap menu starts at page 3,
    // so seven downs put the highlight on page 10.
    let choose_page_ten = |cx: &mut VisualTestContext| {
        click(cx, "pager-gap-after");
        cx.simulate_keystrokes("down down down down down down down");
        cx.run_until_parked();
    };
    choose_page_ten(cx);
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(view.read_with(cx, |view, _| view.targets.clone()), [10]);

    // Same gesture, but the pane grows while the menu is open. The menu survives the reflow.
    view.update(cx, |view, cx| {
        view.current = 1;
        view.targets.clear();
        cx.notify();
    });
    cx.run_until_parked();
    choose_page_ten(cx);
    view.update(cx, |view, cx| {
        view.pane_width = px(650.0);
        cx.notify();
    });
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("pager-gap-menu").is_some(),
        "the after-gap menu survives a 360 -> 650 reflow"
    );
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(view.read_with(cx, |view, _| view.targets.clone()), [10]);

    // The same gesture at a width where page 10 becomes a visible page button: the menu closes
    // and Enter must still reach page 10 rather than the page that regained focus.
    view.update(cx, |view, cx| {
        view.current = 1;
        view.targets.clear();
        view.pane_width = px(360.0);
        cx.notify();
    });
    cx.run_until_parked();
    choose_page_ten(cx);
    view.update(cx, |view, cx| {
        view.pane_width = px(1050.0);
        cx.notify();
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("pager-gap-menu").is_none());
    assert!(cx.debug_bounds("pager-page-10").is_some());

    // Reverse the resize before activation. The selected page is hidden again, so focus must return
    // to a menu that still represents page 10 rather than an unmounted page button.
    cx.simulate_resize(size(px(1200.0), px(420.0)));
    view.update(cx, |view, cx| {
        view.pane_width = px(360.0);
        cx.notify();
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("pager-gap-menu").is_some());
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(view.read_with(cx, |view, _| view.targets.clone()), [10]);

    // A page button activates on the Enter key-up while focused, like any other pager control.
    view.update(cx, |view, cx| {
        view.current = 1;
        view.targets.clear();
        view.pane_width = px(360.0);
        cx.notify();
    });
    cx.run_until_parked();
    choose_page_ten(cx);
    view.update(cx, |view, cx| {
        view.pane_width = px(1050.0);
        cx.notify();
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("pager-gap-menu").is_none());
    assert!(cx.debug_bounds("pager-page-10").is_some());
    activate_focused_button(cx);
    assert_eq!(view.read_with(cx, |view, _| view.targets.clone()), [10]);
    // Activating a page makes it the current page, which is drawn by the stable current-page
    // control. Focus must already be there, so the next key press still reaches a rendered
    // control instead of an orphaned per-page handle.
    cx.run_until_parked();
    activate_focused_button(cx);
    assert_eq!(view.read_with(cx, |view, _| view.targets.clone()), [10, 10]);
}

/// Wheel scrolling moves the drawn window without moving the highlight, and the row Enter
/// activates used to be unmounted with the rest of the scrolled-away rows, so a screen reader lost
/// its active descendant and the keyboard selection pointed at nothing visible.
#[gpui::test]
fn gap_menu_keeps_the_highlighted_row_drawn_after_wheel_scrolling(cx: &mut TestAppContext) {
    cx.update(ely_core::init_for_tests);
    let (view, cx) = cx.add_window_view(|_, _| Pane {
        current: 320,
        last: 667,
        busy: false,
        loading: false,
        pane_width: px(730.0),
        targets: Vec::new(),
    });
    cx.simulate_resize(size(px(1000.0), px(420.0)));
    cx.run_until_parked();
    click(cx, "pager-gap-before");
    let popup = bounds(cx, "pager-gap-menu");
    // Scroll far enough that the originally highlighted first row leaves the mounted window.
    cx.simulate_event(gpui::ScrollEvent {
        position: popup.center(),
        delta: gpui::ScrollDelta::Pixels(point(px(0.0), px(-900.0))),
        ..Default::default()
    });
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("pager-menu-page-2")
            .is_none_or(|row| !popup.contains(&row.center())),
        "the wheel must have moved the drawn window"
    );
    // Bounded search: the drawn window is contiguous, so scan only its neighbourhood.
    let mut drawn: Vec<usize> = Vec::new();
    for page in 2..=316 {
        let name: &'static str = Box::leak(format!("pager-menu-page-{page}").into_boxed_str());
        if cx
            .debug_bounds(name)
            .is_some_and(|row| popup.contains(&row.center()))
        {
            drawn.push(page);
        }
    }
    assert!(drawn.len() <= 40, "the scan stays bounded: {drawn:?}");
    assert!(!drawn.is_empty(), "some menu rows stay drawn");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let chosen = view.read_with(cx, |view, _| view.targets.clone());
    assert_eq!(chosen.len(), 1);
    assert!(
        drawn.contains(&chosen[0]),
        "Enter selected page {} which was not a drawn row ({drawn:?})",
        chosen[0]
    );
}

/// A resize is not a scroll. After the reader wheels through the menu and then the pane is
/// re-laid out, the chosen page is resolved against the new range instead of being clamped onto
/// whatever row the previous layout's scroll offset happened to cover. The after-gap is used
/// because widening moves its start, so the chosen page really changes row.
#[gpui::test]
fn gap_menu_keeps_the_chosen_page_when_a_scrolled_menu_is_resized(cx: &mut TestAppContext) {
    cx.update(ely_core::init_for_tests);
    let (view, cx) = cx.add_window_view(|_, _| Pane {
        current: 1,
        last: 16,
        busy: false,
        loading: false,
        pane_width: px(360.0),
        targets: Vec::new(),
    });
    cx.simulate_resize(size(px(1200.0), px(420.0)));
    cx.run_until_parked();
    click(cx, "pager-gap-after");
    let popup = bounds(cx, "pager-gap-menu");
    // Walk the highlight into the menu, then wheel to its end so the highlight follows the view.
    cx.simulate_keystrokes("down down down");
    cx.run_until_parked();
    cx.simulate_event(gpui::ScrollEvent {
        position: popup.center(),
        delta: gpui::ScrollDelta::Pixels(point(px(0.0), px(-900.0))),
        ..Default::default()
    });
    cx.run_until_parked();
    let mut drawn: Vec<usize> = Vec::new();
    for page in 3..=15 {
        let name: &'static str = Box::leak(format!("pager-menu-page-{page}").into_boxed_str());
        if cx
            .debug_bounds(name)
            .is_some_and(|row| popup.contains(&row.center()))
        {
            drawn.push(page);
        }
    }
    // The wheel followed the view, so the last drawn row carries the highlight.
    let landed = *drawn.last().expect("the wheel leaves drawn rows");
    // Widen: the after-gap start moves, so the same page sits on a different row.
    view.update(cx, |view, cx| {
        view.pane_width = px(650.0);
        cx.notify();
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("pager-gap-menu").is_some());
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let targets = view.read_with(cx, |view, _| view.targets.clone());
    assert_eq!(targets.len(), 1);
    assert_eq!(
        targets[0], landed,
        "a reflow after scrolling must not reinterpret the highlight"
    );
}

/// The popup gets shorter when the pane is resized, which clamps its scroll range. The chosen page
/// sits on a different row afterwards, so Enter must still open that page rather than the row the
/// previous, taller layout's offset happened to cover.
#[gpui::test]
fn gap_menu_keeps_the_chosen_page_when_a_shortening_popup_clamps_its_offset(
    cx: &mut TestAppContext,
) {
    cx.update(ely_core::init_for_tests);
    let (view, cx) = cx.add_window_view(|_, _| Pane {
        current: 1,
        last: 667,
        busy: false,
        loading: false,
        pane_width: px(730.0),
        targets: Vec::new(),
    });
    // A short window keeps the popup's usable height well below its full list height.
    cx.simulate_resize(size(px(1000.0), px(300.0)));
    cx.run_until_parked();
    click(cx, "pager-gap-after");
    let popup = bounds(cx, "pager-gap-menu");
    // Walk to the last hidden page so the popup scrolls and its range is clamped.
    cx.simulate_keystrokes("end");
    cx.run_until_parked();
    let chosen = bounds(cx, "pager-menu-page-666");
    assert!(popup.contains(&chosen.center()));
    // The last rail button before the trailing page: it moves only when the after-gap starts
    // earlier, which is what puts the chosen page on a different menu row.
    let last_before_tail = |cx: &mut VisualTestContext| {
        (2..667)
            .rev()
            .find(|page| {
                cx.debug_bounds(Box::leak(format!("pager-page-{page}").into_boxed_str()))
                    .is_some()
            })
            .expect("the rail shows pages below the tail")
    };
    let rail_before = last_before_tail(cx);
    // Shrink the window and the pane together: the popup gets shorter and the after-gap range
    // starts earlier, so the chosen page sits on a different row.
    cx.simulate_resize(size(px(1000.0), px(220.0)));
    view.update(cx, |view, cx| {
        view.pane_width = px(620.0);
        cx.notify();
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("pager-gap-menu").is_some());
    assert!(
        last_before_tail(cx) < rail_before,
        "the reflow must start the after-gap earlier so the chosen page changes row"
    );
    // The row under the highlight may now be a neighbour the reader never picked. Enter must still
    // open the chosen page, because activation resolves the page the highlight stands for.
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(view.read_with(cx, |view, _| view.targets.clone()), [666]);

    // A height-only resize keeps every page on its own row, so the earlier rule saw no reason to
    // scroll: the new, shorter popup could drop the highlighted row while Enter still opened it.
    // Reopen at the far end, wheel the highlight near the bottom, then shorten only the window.
    view.update(cx, |view, cx| {
        view.current = 1;
        view.targets.clear();
        view.pane_width = px(730.0);
        cx.notify();
    });
    cx.simulate_resize(size(px(1000.0), px(360.0)));
    cx.run_until_parked();
    click(cx, "pager-gap-after");
    cx.simulate_keystrokes("end");
    cx.run_until_parked();
    // Shrink by a few rows so the chosen row would land in the popup's bottom padding, which the
    // outer panel rect still covers but the scrollable list no longer draws.
    cx.simulate_resize(size(px(1000.0), px(300.0)));
    cx.run_until_parked();
    let menu = bounds(cx, "pager-gap-menu");
    let chose_row = cx
        .debug_bounds("pager-menu-page-666")
        .expect("chosen row drawn");
    // The panel draws `p_1` (4px) inside a 1px border, so the scrollable list's inner viewport is
    // that much smaller than the panel rect. Assert the row sits fully inside it.
    let inset = gpui::px(5.0);
    assert!(
        chose_row.top() >= menu.top() + inset && chose_row.bottom() <= menu.bottom() - inset,
        "the shorter popup must draw the highlighted page inside its list: {chose_row:?} in {menu:?}"
    );
    // Let the deferred reveal pass its bounded wait before activation. The page identity must
    // remain page 666 even if the list never reports the requested row as visible.
    for _ in 0..4 {
        cx.run_until_parked();
    }
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(view.read_with(cx, |view, _| view.targets.clone()), [666]);
}
