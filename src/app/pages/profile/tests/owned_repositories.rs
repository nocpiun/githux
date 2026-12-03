use super::*;
use ely_core::theme::ActiveTheme;

const OWNED_QUERY: &str =
    "affiliation=owner&visibility=all&sort=full_name&direction=asc&per_page=30";

impl ProfileFixtureTransport {
    pub(super) fn owned_fixture_page(&self, url: &str) -> HttpResponse {
        fn row(
            id: u64,
            name: String,
            owner: u64,
            login: &str,
            visibility: &str,
        ) -> serde_json::Value {
            serde_json::json!({
                "id": id, "name": name, "full_name": format!("{login}/{name}"),
                "owner": { "id": owner, "login": login }, "visibility": visibility,
                "description": "Example repository description",
            })
        }

        if self.owned_empty.load(Ordering::SeqCst) {
            return json(200, serde_json::json!([]));
        }
        if url.contains("/users/bob/repos?") {
            if url.ends_with("&page=2") {
                return json(
                    200,
                    serde_json::json!([row(83, "public-next".into(), 2, "bob", "public")]),
                );
            }
            let mut response = json(
                200,
                serde_json::json!([
                    row(80, "public-project".into(), 2, "bob", "public"),
                    row(81, "private-project".into(), 2, "bob", "private"),
                    row(82, "member-project".into(), 3, "studio", "public"),
                ]),
            );
            response
                .headers
                .push(("link".into(), format!("<{url}&page=2>; rel=\"next\"")));
            return response;
        }
        if url.ends_with("&page=3") {
            return json(
                200,
                serde_json::json!(
                    (0..20)
                        .map(|i| row(300 + i, format!("needle-{i:02}"), 1, "alice", "public"))
                        .collect::<Vec<_>>()
                ),
            );
        }
        if url.ends_with("&page=2") {
            if self.owned_next_fails.load(Ordering::SeqCst) {
                return json(503, serde_json::json!({}));
            }
            let mut response = json(
                200,
                serde_json::json!([row(100, "alpha-00".into(), 1, "alice", "public")]),
            );
            response.headers.push((
                "link".into(),
                format!("<https://api.github.com/user/repos?{OWNED_QUERY}&page=3>; rel=\"next\""),
            ));
            return response;
        }
        assert!(
            url.ends_with(OWNED_QUERY),
            "unexpected owned repositories URL {url}"
        );
        let mut rows = vec![
            row(120, "secret-project".into(), 1, "alice", "private"),
            row(900, "collaboration".into(), 2, "bob", "public"),
            row(901, "org-member".into(), 3, "studio", "private"),
        ];
        rows.extend((0..20).map(|i| row(100 + i, format!("alpha-{i:02}"), 1, "alice", "public")));
        let mut response = json(200, serde_json::json!(rows));
        response.headers.push((
            "link".into(),
            format!("<https://api.github.com/user/repos?{OWNED_QUERY}&page=2>; rel=\"next\""),
        ));
        response
    }
}

fn click_owned_control(cx: &mut VisualTestContext, selector: &'static str) {
    let bounds = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("missing {selector}"));
    cx.simulate_click(bounds.center(), gpui::Modifiers::none());
    cx.run_until_parked();
}

fn owned_content_is(
    harness: &Harness,
    cx: &mut VisualTestContext,
    predicate: impl FnOnce(&crate::ui::profile::OwnedRepositoriesContent) -> bool,
) -> bool {
    harness.page.read_with(cx, |page, cx| {
        page.view
            .as_ref()
            .is_some_and(|view| predicate(view.read(cx).owned_repositories_for_test().0))
    })
}

#[gpui::test]
fn owned_repositories_filter_loaded_rows_retry_the_same_page_and_preserve_position(
    cx: &mut TestAppContext,
) {
    let routes = Rc::new(std::cell::RefCell::new(Vec::new()));
    let records = routes.clone();
    let navigation: NavigationSink = Rc::new(move |event, _, _| {
        if let PageNavigation::Open(route) = event {
            records.borrow_mut().push(route);
        }
    });
    let (harness, cx) = build_harness_full(cx, true, "alice", |_| {}, Some(navigation));
    cx.simulate_resize(gpui::size(px(690.0), px(520.0)));
    wait_for_profile(&harness, cx, |cx| {
        cx.debug_bounds("profile-owned-tab").is_some()
    });
    assert!(cx.debug_bounds("profile-overview-tab").is_some());
    assert!(
        harness
            .transport
            .reads
            .lock()
            .unwrap()
            .iter()
            .all(|url| !url.ends_with(OWNED_QUERY))
    );
    click_owned_control(cx, "profile-owned-tab");
    wait_for_profile(&harness, cx, |cx| {
        owned_content_is(&harness, cx, |content| content.ready && !content.loading)
    });
    assert!(owned_content_is(&harness, cx, |content| {
        content.rows.len() == 21
            && content
                .rows
                .iter()
                .any(|row| row.name == "secret-project" && row.is_private == Some(true))
    }));
    assert!(cx.debug_bounds("profile-owned-load-more").is_none());
    assert!(
        harness
            .transport
            .reads
            .lock()
            .unwrap()
            .iter()
            .all(|url| { !url.ends_with(&format!("{OWNED_QUERY}&page=2")) })
    );
    harness
        .transport
        .owned_next_fails
        .store(true, Ordering::SeqCst);
    let viewport = cx.debug_bounds("profile-owned-scroll").unwrap();
    cx.simulate_event(gpui::ScrollEvent {
        position: viewport.center(),
        delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.0), px(-5000.0))),
        modifiers: gpui::Modifiers::none(),
        touch_phase: Default::default(),
        source: gpui::ScrollSource::Pointer,
    });
    wait_for_profile(&harness, cx, |cx| {
        owned_content_is(&harness, cx, |content| content.append_failed)
    });
    assert!(owned_content_is(&harness, cx, |content| content.rows.len()
        == 21
        && content.has_more));
    click_owned_control(cx, "profile-owned-filter");
    cx.simulate_input("NEEDLE");
    pump_page(&harness, cx);
    assert!(cx.debug_bounds("profile-owned-empty").is_some());
    assert!(cx.debug_bounds("profile-owned-repository-0").is_none());
    harness
        .transport
        .owned_next_fails
        .store(false, Ordering::SeqCst);
    // This page harness has no Shell focus scope. Drive its backward focus traversal directly
    // after setting keyboard input modality.
    cx.simulate_keystrokes("f6");
    cx.update(|window, cx| window.focus_prev(cx));
    pump_page(&harness, cx);
    let retry = cx.debug_bounds("profile-owned-retry").unwrap();
    assert!(
        cx.update(|window, cx| {
            let focus = cx.theme().colors.focus;
            window.painted_quads().iter().any(|quad| {
                quad.bounds == retry.scale(window.scale_factor()) && quad.border_color == focus
            })
        }),
        "keyboard focus paints a local ring around Retry"
    );
    cx.simulate_keystrokes("enter");
    wait_for_profile(&harness, cx, |cx| {
        owned_content_is(&harness, cx, |content| content.rows.len() == 41)
    });
    assert!(owned_content_is(&harness, cx, |content| !content.has_more
        && !content.loading
        && content.error.is_none()));
    assert!(cx.debug_bounds("profile-owned-empty").is_none());
    {
        let reads = harness.transport.reads.lock().unwrap();
        for (page, count) in [(2, 2), (3, 1), (4, 0)] {
            assert_eq!(
                reads
                    .iter()
                    .filter(|url| url.ends_with(&format!("{OWNED_QUERY}&page={page}")))
                    .count(),
                count
            );
        }
    }

    let handle = harness.page.read_with(cx, |page, cx| {
        page.view
            .as_ref()
            .unwrap()
            .read(cx)
            .owned_repositories_for_test()
            .1
            .clone()
    });
    assert!(handle.max_offset().y > px(300.0));
    for offset in [
        px(0.0),
        -handle.max_offset().y / 2.0,
        -handle.max_offset().y,
    ] {
        handle.set_offset(gpui::point(px(0.0), offset));
        pump_page(&harness, cx);
        assert_eq!(handle.offset().y, offset);
        let viewport = cx.debug_bounds("profile-owned-scroll").unwrap();
        let visible: Vec<_> = (0..20)
            .filter_map(|i| {
                let center = handle.bounds_for_item(i)?.center() + handle.offset();
                (center.y > viewport.top() && center.y < viewport.bottom()).then_some((i, center))
            })
            .collect();
        assert!(!visible.is_empty());
        if offset == -handle.max_offset().y / 2.0 {
            let (index, center) = visible[0];
            cx.simulate_click(center, gpui::Modifiers::none());
            cx.run_until_parked();
            assert!(
                matches!(routes.borrow().last(), Some(Route::Repository { namespace, name }) if namespace == "alice" && name == &format!("needle-{index:02}"))
            );
            harness
                .page
                .update(cx, |page, cx| page.set_active(false, cx));
            harness
                .page
                .update(cx, |page, cx| page.set_active(true, cx));
            pump_page(&harness, cx);
            assert_eq!(handle.offset().y, offset);
            assert_eq!(
                handle.bounds_for_item(index).unwrap().center() + handle.offset(),
                center
            );
        }
    }
}

#[gpui::test]
fn owned_repositories_restore_cached_pages_and_authorization_retires_them(cx: &mut TestAppContext) {
    let (harness, cx) = build_harness(cx, true);
    cx.simulate_resize(gpui::size(px(850.0), px(620.0)));
    wait_for_profile(&harness, cx, |cx| {
        harness
            .page
            .read_with(cx, |page, _| page.work.iter().all(Option::is_none))
    });
    harness.transport.set_offline(true);
    click_owned_control(cx, "profile-owned-tab");
    wait_for_profile(&harness, cx, |cx| {
        owned_content_is(&harness, cx, |content| {
            content.error == Some(PresentationError::NotCached)
        })
    });
    assert!(cx.debug_bounds("profile-owned-empty").is_none());
    harness.transport.set_offline(false);
    harness
        .page
        .update(cx, |page, cx| page.start_owned_repositories(false, cx));
    wait_for_profile(&harness, cx, |cx| {
        owned_content_is(&harness, cx, |content| content.ready && !content.loading)
    });
    for (rows, has_more) in [(21, true), (41, false)] {
        harness
            .page
            .update(cx, |page, cx| page.start_owned_repositories(true, cx));
        wait_for_profile(&harness, cx, |cx| {
            owned_content_is(&harness, cx, |content| {
                content.rows.len() == rows && content.has_more == has_more && !content.loading
            })
        });
    }
    harness.transport.hold(true);
    harness.transport.set_offline(true);
    harness
        .page
        .update(cx, |page, cx| page.rebind(page.services.clone(), cx));
    wait_for_profile(&harness, cx, |cx| {
        cx.debug_bounds("profile-owned-tab").is_some()
    });
    assert!(cx.debug_bounds("profile-overview").is_some());
    click_owned_control(cx, "profile-owned-tab");
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    let mut preview_visible = false;
    wait_for_profile(&harness, cx, |cx| {
        preview_visible = owned_content_is(&harness, cx, |content| {
            content.rows.len() == 21
                && content.historical
                && content.loading
                && content.error.is_none()
        }) && cx.debug_bounds("profile-owned-append-status").is_some();
        preview_visible || std::time::Instant::now() >= deadline
    });
    let cached_while_pending = cx.debug_bounds("profile-owned-cached").is_some();
    let retry_while_pending = cx.debug_bounds("profile-owned-retry").is_some();
    harness.transport.release_all();
    assert!(
        preview_visible,
        "the held read must paint warm rows and a spinner"
    );
    assert!(!cached_while_pending);
    assert!(!retry_while_pending);
    wait_for_profile(&harness, cx, |cx| {
        owned_content_is(&harness, cx, |content| {
            content.rows.len() == 21
                && content.historical
                && content.error == Some(PresentationError::Offline)
        }) && cx.debug_bounds("profile-owned-cached").is_some()
    });
    assert!(cx.debug_bounds("profile-owned-retry").is_some());
    assert!(cx.debug_bounds("profile-owned-append-status").is_none());
    let viewport = cx.debug_bounds("profile-owned-scroll").unwrap();
    cx.simulate_event(gpui::ScrollEvent {
        position: viewport.center(),
        delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.0), px(-5000.0))),
        modifiers: gpui::Modifiers::none(),
        touch_phase: Default::default(),
        source: gpui::ScrollSource::Pointer,
    });
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    wait_for_profile(&harness, cx, |cx| {
        let advanced = owned_content_is(&harness, cx, |content| {
            content.rows.len() == 41 && content.historical && !content.has_more && !content.loading
        });
        if !advanced && std::time::Instant::now() >= deadline {
            harness.page.read_with(cx, |page, cx| {
                let view = page.view.as_ref().unwrap().read(cx);
                let (content, scroll) = view.owned_repositories_for_test();
                panic!(
                    "offline continuation stalled: rows={} more={} busy={} error={:?} scroll={:?}/{:?}",
                    content.rows.len(), content.has_more, content.loading, content.error,
                    scroll.offset(), scroll.max_offset(),
                );
            });
        }
        advanced
    });
    let session = harness.accounts.page_session().unwrap();
    let cache = harness
        .accounts
        .repo_service()
        .cache(session.context())
        .unwrap();
    cache
        .store()
        .revoke_repository(cache.scope(), Some(120))
        .unwrap();
    pump_page(&harness, cx);
    assert!(harness.page.read_with(cx, |page, _| page.view.is_none()));
}

#[gpui::test]
fn owned_repositories_on_another_profile_only_include_public_owned_rows(cx: &mut TestAppContext) {
    let (harness, cx) = build_harness_with_login(cx, true, "bob");
    cx.simulate_resize(gpui::size(px(850.0), px(620.0)));
    wait_for_profile(&harness, cx, |cx| {
        cx.debug_bounds("profile-owned-tab").is_some()
    });
    click_owned_control(cx, "profile-owned-tab");
    wait_for_profile(&harness, cx, |cx| {
        owned_content_is(&harness, cx, |content| {
            content.ready && !content.loading && !content.has_more
        })
    });
    assert!(owned_content_is(&harness, cx, |content| {
        content
            .rows
            .iter()
            .map(|row| row.name.as_str())
            .eq(["public-project", "public-next"])
    }));
    {
        let reads = harness.transport.reads.lock().unwrap();
        assert!(reads.iter().any(|url| {
            url.ends_with("/users/bob/repos?type=owner&sort=full_name&direction=asc&per_page=30")
        }));
        assert!(reads.iter().all(|url| !url.ends_with(OWNED_QUERY)));
    }

    wait_for_profile(&harness, cx, |cx| {
        harness
            .page
            .read_with(cx, |page, _| page.refresh_state().is_ready())
    });
    harness.transport.owned_empty.store(true, Ordering::SeqCst);
    harness
        .page
        .update(cx, |page, cx| assert!(page.refresh_all(cx)));
    wait_for_profile(&harness, cx, |cx| {
        owned_content_is(&harness, cx, |content| {
            content.ready
                && !content.loading
                && content.rows.is_empty()
                && !content.has_more
                && !content.historical
                && content.error.is_none()
        })
    });
    assert!(cx.debug_bounds("profile-owned-empty").is_some());
}
