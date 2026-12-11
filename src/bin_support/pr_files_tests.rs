use super::*;
use crate::auth::token::Pat;
use gpui::TestAppContext;
#[path = "pr_files_fixture.rs"]
pub(crate) mod fixture;
use fixture::{EMPTY, FIRST, Fixture, ONE_PAGE, TWO_PAGES_WITH_CONTEXT};

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

#[test]
fn files_changed_decodes_paths_hunks_missing_patch_and_both_forms_of_truncation() {
    runtime().block_on(async {
        let fixture = Fixture::new().await;
        let page = fixture.session(FIRST).page(1, CancellationToken::default()).await.unwrap().value;
        assert_eq!(page.end, PageEnd::More);
        assert_eq!(page.files[0].filename, "docs/变更说明.md");
        assert_eq!(page.files[0].status, Status::Added);
        let Patch::Text { rows, partial: false } = &page.files[0].patch else { panic!("expected added text") };
        assert_eq!((rows[2].old, rows[2].new, rows[2].text.as_str()), (None, Some(2), "新增说明"));
        assert_eq!(page.files[1].status, Status::Removed);
        let Patch::Text { rows, partial: false } = &page.files[1].patch else { panic!("expected removed text") };
        assert_eq!((rows[1].old, rows[1].new), (Some(1), None));
        assert_eq!(rows.last().unwrap().kind, RowKind::Note);
        let renamed = &page.files[2];
        assert_eq!(renamed.status, Status::Renamed);
        assert_eq!(renamed.previous_filename.as_deref(), Some("src/old name.rs"));
        let Patch::Text { rows, partial: false } = &renamed.patch else { panic!("expected renamed text") };
        assert_eq!((rows[3].old, rows[3].new), (Some(3), Some(3)));
        assert_eq!((rows[6].old, rows[6].new), (None, Some(90)));
        assert_eq!(page.files[3].patch, Patch::Unavailable);
        assert_eq!(page.files[5].patch, Patch::Unavailable);
        assert_eq!(page.files[7].patch, Patch::Unavailable);
        assert!(matches!(&page.files[8].patch, Patch::Text { rows, partial: false } if rows.len() == fixture::LARGE_CONTEXT_LINES + 3));
        for index in [4, 6] {
            assert!(matches!(&page.files[index].patch, Patch::Text { rows, partial: true } if rows.len() > 2));
        }
    });
}

#[test]
fn files_changed_caps_pagination_and_rejects_a_link_for_a_different_pr() {
    runtime().block_on(async {
        let fixture = Fixture::new().await;
        let session = fixture.session(3);
        let last = session
            .page(100, CancellationToken::default())
            .await
            .unwrap()
            .value;
        assert_eq!(last.end, PageEnd::FileLimit);
        assert_eq!(last.offset() + last.files.len() as u32, FILE_LIMIT);
        assert!(matches!(
            session.page(101, CancellationToken::default()).await,
            Err(RepositoryError::InvalidInput { .. })
        ));
        assert!(matches!(
            fixture
                .session(4)
                .page(1, CancellationToken::default())
                .await,
            Err(RepositoryError::InvalidResponse { .. })
        ));
        assert_eq!(fixture.transport.paths.lock().unwrap().len(), 3);
    });
}

#[test]
fn files_changed_401_records_the_shared_credential_rejection() {
    runtime().block_on(async {
        use std::sync::atomic::Ordering;

        let fixture = Fixture::new().await;
        let session = fixture.session(FIRST);
        let before = fixture.accounts.rejection_generation_for_test();
        fixture
            .transport
            .first_files_status
            .store(401, Ordering::Release);
        assert!(matches!(
            session.page(1, CancellationToken::default()).await,
            Err(RepositoryError::GitHub(GitHubError::Unauthorized))
        ));
        assert_eq!(
            fixture.accounts.rejection_generation_for_test(),
            before + 1,
            "a Files 401 must record rejection through the shared account path"
        );
    });
}
#[gpui::test]
fn files_changed_keeps_page_on_failure_and_rejects_old_pr_and_account_replies(
    cx: &mut TestAppContext,
) {
    let runtime = runtime();
    let fixture = runtime.block_on(Fixture::new());
    let first = fixture.session(FIRST);
    let second = fixture.session(EMPTY);
    cx.update(ely_core::init_for_tests);
    let (view, cx) =
        cx.add_window_view(|_, _| FilesView::new(first.clone(), fixture.executor.clone()));
    cx.run_until_parked();
    assert_eq!(fixture.transport.paths.lock().unwrap().len(), 1);

    // Keep the UI scheduler deterministic by delivering real reader results at
    // controlled points. Simulate an already queued old success and old error.
    let read = |session: &FilesSession, page| {
        runtime.block_on(session.page(page, CancellationToken::default()))
    };
    let token = CancellationToken::default();
    let page_one = read(&first, 1);
    let failed = read(&first, 2);
    let retry = read(&first, 2);
    view.update(cx, |view, cx| {
        view.active = true;
        view.finish(&first, &token, 1, page_one, cx);
    });
    paint(cx);
    assert!(cx.debug_bounds("Page 1 · Files 1–30").is_some());
    view.update(cx, |view, cx| {
        view.finish(&first, &token, 2, failed, cx);
        assert_eq!(view.page.as_ref().unwrap().number, 1);
        assert_eq!(view.failure.as_ref().unwrap().0, 2);
    });
    paint(cx);
    assert!(cx.debug_bounds("Page 1 · Files 1–30").is_some());
    assert!(cx.debug_bounds("Page 2 · Files 31–31").is_none());
    view.update(cx, |view, cx| {
        view.failure = None;
        view.finish(&first, &token, 2, retry, cx);
        assert_eq!(view.file().unwrap().filename, "docs/page-two.md");
    });
    paint(cx);
    assert!(cx.debug_bounds("Page 2 · Files 31–31").is_some());
    assert!(cx.debug_bounds("Page 1 · Files 1–30").is_none());
    view.read_with(cx, |view, _| {
        assert_eq!(
            view.widest_row,
            Some(2),
            "escaped bidi controls shape wider than the longer ASCII input"
        );
        let handle = view.diff_scroll.0.borrow();
        let reach = handle.base_handle.max_offset().x;
        assert!(
            reach > px(0.),
            "viewport {:?}, content {:?}, measured {}",
            handle.base_handle.bounds(),
            handle.last_item_size,
            view.widest_text
        );
        assert!(reach + handle.base_handle.bounds().size.width >= view.widest_text);
    });
    let requests = fixture.transport.paths.lock().unwrap().clone();
    assert_eq!(requests[2], requests[3]);
    assert!(requests[2].ends_with("/pulls/1/files?per_page=30&page=2"));
    let old_page = read(&first, 1);
    let empty = read(&second, 1);
    view.update(cx, |view, cx| {
        view.set_active(false, cx);
        view.rebind(second.clone(), cx);
        view.active = true;
        view.finish(&second, &token, 1, empty, cx);
        view.finish(&first, &token, 1, old_page, cx);
        view.finish(&first, &token, 2, Err(worker_closed()), cx);
        assert!(view.page.as_ref().unwrap().files.is_empty());
        assert!(view.failure.is_none());
    });

    let old_account_page = read(&first, 1);
    runtime
        .block_on(fixture.accounts.login(Pat::from_str("fixture-account-b")))
        .unwrap();
    assert!(!first.verify());
    let new_account = fixture.session(FIRST);
    let before = fixture.transport.paths.lock().unwrap().len();
    assert!(matches!(
        read(&first, 1),
        Err(RepositoryError::GitHub(GitHubError::StaleContext))
    ));
    assert_eq!(fixture.transport.paths.lock().unwrap().len(), before);
    view.update(cx, |view, cx| {
        view.set_active(false, cx);
        view.rebind(new_account, cx);
        view.active = true;
        view.finish(&first, &token, 1, old_account_page, cx);
        assert!(view.page.is_none());
    });
}

#[gpui::test]
fn numbered_pager_promotes_a_pending_files_page_and_retries_in_place(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let fixture = runtime().block_on(Fixture::new());
    let (release, hold) = tokio::sync::oneshot::channel();
    *fixture.transport.hold_next_files_page.lock().unwrap() = Some(hold);
    cx.update(ely_core::init_for_tests);
    let (view, cx) = cx.add_window_view(|_, cx| {
        let mut view = FilesView::new(fixture.session(FIRST), fixture.executor.clone());
        view.set_active(true, cx);
        view
    });
    cx.simulate_resize(gpui::size(px(490.), px(640.)));
    wait_for_file_pages(&view, cx, |view| {
        view.request
            .as_ref()
            .is_some_and(|request| request.number == 2)
    });
    paint(cx);
    let pager = cx.debug_bounds("work-list-pager").unwrap();
    let second = cx.debug_bounds("pager-page-2").unwrap();
    assert!(pager.contains(&second.center()));
    assert!(cx.debug_bounds("Page 1 · Files 1–30").is_some());
    assert!(cx.debug_bounds("pager-loading").is_none());
    click(cx, "pager-page-2");
    assert!(view.read_with(cx, |view, _| view.is_loading()));
    assert!(cx.debug_bounds("pager-loading").is_some());
    assert!(cx.debug_bounds("Page 1 · Files 1–30").is_some());
    release.send(()).unwrap();
    wait_for_file_pages(&view, cx, |view| {
        view.failure.is_some() && !view.is_loading()
    });
    assert_eq!(fixture.transport.paths.lock().unwrap().len(), 3);
    assert!(cx.debug_bounds("pr-files-failure-banner").is_some());
    assert!(cx.debug_bounds("pager-loading").is_none());
    assert!(cx.debug_bounds("Page 1 · Files 1–30").is_some());
    click(cx, "pr-files-retry");
    wait_for_file_pages(&view, cx, |view| {
        view.page.as_ref().is_some_and(|page| page.number == 2)
    });
    paint(cx);
    assert!(cx.debug_bounds("Page 2 · Files 31–31").is_some());
    assert!(cx.debug_bounds("pr-files-failure-banner").is_none());
    click(cx, "pager-previous");
    assert!(cx.debug_bounds("Page 1 · Files 1–30").is_some());
    click(cx, "pager-page-2");
    assert!(cx.debug_bounds("Page 2 · Files 31–31").is_some());
    assert!(cx.debug_bounds("pager-loading").is_none());
    let requests = fixture.transport.paths.lock().unwrap();
    assert_eq!(requests.len(), 4);
    assert!(requests[1].ends_with("page=1"));
    assert_eq!(requests[2], requests[3]);
    assert!(requests[2].ends_with("page=2"));
    eprintln!("Files changed pager={pager:?}, Page 2={second:?}");
}

#[gpui::test]
fn files_changed_clears_visible_patch_when_a_speculative_page_is_denied(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let fixture = runtime().block_on(Fixture::new());
    let (release, hold) = tokio::sync::oneshot::channel();
    *fixture.transport.hold_next_files_page.lock().unwrap() = Some(hold);
    fixture
        .transport
        .next_files_status
        .store(403, std::sync::atomic::Ordering::Release);
    cx.update(ely_core::init_for_tests);
    let (view, cx) = cx.add_window_view(|_, cx| {
        let mut view = FilesView::new(fixture.session(FIRST), fixture.executor.clone());
        view.set_active(true, cx);
        view
    });
    wait_for_file_pages(&view, cx, |view| {
        view.page.as_ref().is_some_and(|page| page.number == 1)
    });
    paint(cx);
    assert!(cx.debug_bounds("pr-diff-row-2").is_some());
    assert!(!view.read_with(cx, |view, _| view.is_loading()));
    release.send(()).unwrap();
    wait_for_file_pages(&view, cx, |view| view.failure.is_some());
    paint(cx);
    assert!(cx.debug_bounds("pr-diff-row-2").is_none());
    assert!(view.read_with(cx, |view, _| view.page.is_none()
        && view.failure.as_ref().unwrap().0 == 1));
    assert_eq!(fixture.transport.paths.lock().unwrap().len(), 3);
}

#[gpui::test]
fn files_changed_consumes_a_completed_denial_before_leaving_the_tab(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let fixture = runtime().block_on(Fixture::new());
    let (release, hold) = tokio::sync::oneshot::channel();
    *fixture.transport.hold_next_files_page.lock().unwrap() = Some(hold);
    fixture
        .transport
        .next_files_status
        .store(404, std::sync::atomic::Ordering::Release);
    cx.update(ely_core::init_for_tests);
    let (view, cx) = cx.add_window_view(|_, cx| {
        let mut view = FilesView::new(fixture.session(FIRST), fixture.executor.clone());
        view.set_active(true, cx);
        view
    });
    wait_for_file_pages(&view, cx, |view| {
        view.request
            .as_ref()
            .is_some_and(|request| request.number == 2)
    });
    view.update(cx, |view, cx| {
        assert_eq!(view.page.as_ref().unwrap().number, 1);
        release.send(()).unwrap();
        let deadline = Instant::now() + std::time::Duration::from_secs(5);
        loop {
            let completed = view.request.as_ref().unwrap().completed.lock().unwrap();
            if completed
                .as_ref()
                .is_some_and(|result| result.as_ref().is_err_and(RepositoryError::denies_read))
            {
                break;
            }
            assert!(Instant::now() < deadline);
            drop(completed);
            std::thread::yield_now();
        }
        view.set_active(false, cx);
        view.set_active(true, cx);
        assert!(view.page.is_none());
        assert!(view.failure.as_ref().is_some_and(|(page, _)| *page == 1));
        assert!(!view.is_loading());
    });
    paint(cx);
    assert!(cx.debug_bounds("pr-diff-row-2").is_none());
}

#[gpui::test]
fn files_changed_reads_an_active_only_patch_again_after_leaving(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let fixture = runtime().block_on(Fixture::new());
    fixture
        .transport
        .next_files_no_store
        .store(true, std::sync::atomic::Ordering::Release);
    cx.update(ely_core::init_for_tests);
    let (view, cx) = cx.add_window_view(|_, cx| {
        let mut view = FilesView::new(fixture.session(FIRST), fixture.executor.clone());
        view.set_active(true, cx);
        view
    });
    cx.simulate_resize(gpui::size(px(600.0), px(640.0)));
    wait_for_file_pages(&view, cx, |view| {
        view.page.is_some() && view.request.is_none()
    });
    paint(cx);
    assert!(cx.debug_bounds("pager-page-3").is_none());
    click(cx, "pager-page-2");
    wait_for_file_pages(&view, cx, |view| {
        view.page.as_ref().is_some_and(|page| page.number == 2)
    });
    view.update(cx, |view, cx| {
        assert!(!view.page.as_ref().unwrap().reusable);
        view.set_active(false, cx);
        assert!(view.page.is_none());
        view.set_active(true, cx);
        assert!(view.is_loading());
    });
    wait_for_file_pages(&view, cx, |view| {
        view.page.as_ref().is_some_and(|page| page.number == 2)
    });
    paint(cx);
    assert!(cx.debug_bounds("Page 2 · Files 31–31").is_some());
    click(cx, "pager-page-1");
    wait_for_file_pages(&view, cx, |view| {
        view.page.as_ref().is_some_and(|page| page.number == 1) && view.request.is_none()
    });
    assert!(view.read_with(cx, |view, _| view.prefetch.get(2).is_none()));
    let (release, hold) = tokio::sync::oneshot::channel();
    *fixture.transport.hold_next_files_page.lock().unwrap() = Some(hold);
    paint(cx);
    assert!(cx.debug_bounds("pager-page-3").is_none());
    click(cx, "pager-page-2");
    assert!(view.read_with(cx, |view, _| view.is_loading()));
    release.send(()).unwrap();
    wait_for_file_pages(&view, cx, |view| {
        view.page.as_ref().is_some_and(|page| page.number == 2)
    });
    assert!(
        fixture
            .transport
            .paths
            .lock()
            .unwrap()
            .iter()
            .filter(|path| path.ends_with("page=2"))
            .count()
            >= 4
    );
}

#[gpui::test]
fn files_changed_reopens_the_active_only_page_after_next_fails(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let fixture = runtime().block_on(Fixture::new());
    fixture
        .transport
        .next_files_no_store
        .store(true, std::sync::atomic::Ordering::Release);
    fixture
        .transport
        .third_files_failure
        .store(true, std::sync::atomic::Ordering::Release);
    cx.update(ely_core::init_for_tests);
    let (view, cx) = cx.add_window_view(|_, cx| {
        let mut view = FilesView::new(fixture.session(FIRST), fixture.executor.clone());
        view.set_active(true, cx);
        view
    });
    wait_for_file_pages(&view, cx, |view| {
        view.page.is_some() && view.request.is_none()
    });
    view.update(cx, |view, cx| assert!(view.load(2, cx)));
    wait_for_file_pages(&view, cx, |view| {
        view.page.as_ref().is_some_and(|page| page.number == 2)
    });
    view.update(cx, |view, cx| assert!(view.load(3, cx)));
    wait_for_file_pages(&view, cx, |view| {
        view.failure.as_ref().is_some_and(|(page, _)| *page == 3)
    });
    view.update(cx, |view, cx| {
        view.set_active(false, cx);
        view.set_active(true, cx);
        assert!(view.is_loading());
    });
    wait_for_file_pages(&view, cx, |view| {
        view.page.as_ref().is_some_and(|page| page.number == 2)
    });
    assert!(view.read_with(cx, |view, _| view.failure.is_none()));
}

fn wait_for_file_pages(
    view: &gpui::Entity<FilesView>,
    cx: &mut gpui::VisualTestContext,
    ready: fn(&FilesView) -> bool,
) {
    let deadline = Instant::now() + std::time::Duration::from_secs(5);
    while !view.read_with(cx, |view, _| ready(view)) {
        cx.run_until_parked();
        assert!(Instant::now() < deadline, "files view did not settle");
        std::thread::yield_now();
    }
}

#[gpui::test]
fn files_changed_cached_navigation_settles_a_queued_expansion_denial(cx: &mut TestAppContext) {
    use std::sync::atomic::Ordering;
    cx.executor().allow_parking();
    let fixture = runtime().block_on(Fixture::new());
    cx.update(ely_core::init_for_tests);
    let (view, cx) = cx.add_window_view(|_, cx| {
        let mut view = FilesView::new(
            fixture.session(TWO_PAGES_WITH_CONTEXT),
            fixture.executor.clone(),
        );
        view.set_active(true, cx);
        view
    });
    cx.simulate_resize(gpui::size(px(1000.), px(780.)));
    wait_for_file_pages(&view, cx, |view| {
        view.page.is_some() && view.prefetch.get(2).is_some()
    });

    let (release, hold) = tokio::sync::oneshot::channel();
    *fixture.transport.hold_context_once.lock().unwrap() = Some(hold);
    fixture
        .transport
        .context_status_once
        .store(403, Ordering::Release);
    // The context source asks /files again after a rejected blob; that second
    // refusal is what turns the failure into an access denial.
    fixture
        .transport
        .files_status_once
        .store(403, Ordering::Release);
    wait_for_context(cx, |cx| cx.debug_bounds("pr-expand-context-11").is_some());
    click(cx, "pr-expand-context-11");
    wait_for_context(cx, |_| {
        fixture
            .transport
            .paths
            .lock()
            .unwrap()
            .iter()
            .any(|url| url.contains("/git/blobs/"))
    });
    view.update(cx, |view, cx| {
        release.send(()).unwrap();
        let deadline = Instant::now() + std::time::Duration::from_secs(5);
        while !view.diff.context.denial_queued() {
            assert!(Instant::now() < deadline, "expansion denial did not arrive");
            std::thread::yield_now();
        }
        // Selecting the warmed page must not drop the completed refusal.
        assert!(!view.load(2, cx));
        assert!(view.page.is_none());
        assert!(view.failure.as_ref().is_some_and(|(page, _)| *page == 1));
    });
    paint(cx);
    assert!(cx.debug_bounds("pr-files-failure-banner").is_some());
}

#[gpui::test]
fn files_changed_starts_a_fresh_read_after_a_completed_background_failure(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let fixture = runtime().block_on(Fixture::new());
    let (release, hold) = tokio::sync::oneshot::channel();
    *fixture.transport.hold_next_files_page.lock().unwrap() = Some(hold);
    cx.update(ely_core::init_for_tests);
    let (view, cx) = cx.add_window_view(|_, cx| {
        let mut view = FilesView::new(fixture.session(FIRST), fixture.executor.clone());
        view.set_active(true, cx);
        view
    });
    wait_for_file_pages(&view, cx, |view| {
        view.request
            .as_ref()
            .is_some_and(|request| request.number == 2)
    });
    view.update(cx, |view, cx| {
        release.send(()).unwrap();
        let deadline = Instant::now() + std::time::Duration::from_secs(5);
        while view
            .request
            .as_ref()
            .is_none_or(|request| request.completed.lock().unwrap().is_none())
        {
            assert!(Instant::now() < deadline, "background reply did not settle");
            std::thread::yield_now();
        }
        // The queued background failure is not the answer to this selection.
        assert!(view.load(2, cx));
        assert!(view.is_loading());
        assert!(view.failure.is_none());
    });
    wait_for_file_pages(&view, cx, |view| {
        view.page.as_ref().is_some_and(|page| page.number == 2) && view.request.is_none()
    });
    assert!(view.read_with(cx, |view, _| view.failure.is_none()));
    assert_eq!(
        fixture
            .transport
            .paths
            .lock()
            .unwrap()
            .iter()
            .filter(|path| path.ends_with("page=2"))
            .count(),
        2
    );
}

#[gpui::test]
fn files_changed_keeps_the_page_one_retry_when_leaving_a_stored_page(cx: &mut TestAppContext) {
    use std::sync::atomic::Ordering;
    cx.executor().allow_parking();
    let fixture = runtime().block_on(Fixture::new());
    fixture
        .transport
        .next_files_no_store
        .store(true, Ordering::Release);
    cx.update(ely_core::init_for_tests);
    let (view, cx) = cx.add_window_view(|_, cx| {
        let mut view = FilesView::new(fixture.session(FIRST), fixture.executor.clone());
        view.set_active(true, cx);
        view
    });
    wait_for_file_pages(&view, cx, |view| {
        view.page.is_some() && view.request.is_none()
    });
    view.update(cx, |view, cx| assert!(view.load(2, cx)));
    wait_for_file_pages(&view, cx, |view| {
        view.page.as_ref().is_some_and(|page| page.number == 2) && view.request.is_none()
    });
    fixture
        .transport
        .first_files_status
        .store(503, Ordering::Release);
    view.update(cx, |view, cx| assert!(view.refresh(cx)));
    wait_for_file_pages(&view, cx, |view| {
        view.failure.as_ref().is_some_and(|(page, _)| *page == 1) && view.request.is_none()
    });
    let requests = fixture.transport.paths.lock().unwrap().len();
    view.update(cx, |view, cx| {
        view.set_active(false, cx);
        view.set_active(true, cx);
        assert!(view.page.is_none());
        assert!(view.failure.as_ref().is_some_and(|(page, _)| *page == 1));
        assert!(!view.is_loading());
    });
    // Returning must not silently reread the page the failed refresh replaced.
    assert_eq!(fixture.transport.paths.lock().unwrap().len(), requests);
    paint(cx);
    assert!(cx.debug_bounds("pr-files-failure-banner").is_some());

    // A repeated failure from the same Retry control keeps the refresh intent,
    // and the click issues exactly one fresh page-one read.
    let page_one = || {
        fixture
            .transport
            .paths
            .lock()
            .unwrap()
            .iter()
            .filter(|path| path.contains("/pulls/1/files") && path.ends_with("page=1"))
            .count()
    };
    let before_retry = page_one();
    click(cx, "pr-files-retry");
    wait_for_file_pages(&view, cx, |view| {
        view.failure.as_ref().is_some_and(|(page, _)| *page == 1) && view.request.is_none()
    });
    assert_eq!(page_one(), before_retry + 1);
    assert!(view.read_with(cx, |view, _| view.refresh_failed));
    let requests = fixture.transport.paths.lock().unwrap().len();
    view.update(cx, |view, cx| {
        view.set_active(false, cx);
        view.set_active(true, cx);
        assert!(view.page.is_none());
        assert!(view.failure.as_ref().is_some_and(|(page, _)| *page == 1));
        assert!(!view.is_loading());
    });
    assert_eq!(fixture.transport.paths.lock().unwrap().len(), requests);
    paint(cx);
    assert!(cx.debug_bounds("pr-files-failure-banner").is_some());

    // Only a fresh read that succeeds ends the sequence.
    fixture
        .transport
        .first_files_status
        .store(200, Ordering::Release);
    click(cx, "pr-files-retry");
    wait_for_file_pages(&view, cx, |view| {
        view.page.as_ref().is_some_and(|page| page.number == 1) && view.failure.is_none()
    });
    assert!(view.read_with(cx, |view, _| !view.refresh_failed));
}

#[gpui::test]
fn files_changed_reopens_the_stored_page_after_a_failed_previous(cx: &mut TestAppContext) {
    use std::sync::atomic::Ordering;
    cx.executor().allow_parking();
    let fixture = runtime().block_on(Fixture::new());
    fixture
        .transport
        .next_files_no_store
        .store(true, Ordering::Release);
    cx.update(ely_core::init_for_tests);
    let (view, cx) = cx.add_window_view(|_, cx| {
        let mut view = FilesView::new(fixture.session(FIRST), fixture.executor.clone());
        view.set_active(true, cx);
        view
    });
    wait_for_file_pages(&view, cx, |view| {
        view.page.is_some() && view.request.is_none()
    });
    view.update(cx, |view, cx| assert!(view.load(2, cx)));
    wait_for_file_pages(&view, cx, |view| {
        view.page.as_ref().is_some_and(|page| page.number == 2) && view.request.is_none()
    });
    // Keep page one out of the speculative buffer so both failures below come
    // from the foreground reads a Previous and its Retry actually issue.
    view.update(cx, |view, _| view.prefetch = PagePrefetch::default());
    fixture
        .transport
        .first_files_status
        .store(503, Ordering::Release);
    let attempts = fixture
        .transport
        .paths
        .lock()
        .unwrap()
        .iter()
        .filter(|path| path.contains("/pulls/1/files") && path.ends_with("page=1"))
        .count();

    // Previous fails, then the rendered Retry fails the same way.
    view.update(cx, |view, cx| assert!(view.load(1, cx)));
    wait_for_file_pages(&view, cx, |view| {
        view.failure.as_ref().is_some_and(|(page, _)| *page == 1) && view.request.is_none()
    });
    assert!(view.read_with(cx, |view, _| !view.refresh_failed));
    paint(cx);
    click(cx, "pr-files-retry");
    wait_for_file_pages(&view, cx, |view| {
        view.failure.as_ref().is_some_and(|(page, _)| *page == 1) && view.request.is_none()
    });
    assert!(view.read_with(cx, |view, _| !view.refresh_failed));
    assert_eq!(
        fixture
            .transport
            .paths
            .lock()
            .unwrap()
            .iter()
            .filter(|path| path.contains("/pulls/1/files") && path.ends_with("page=1"))
            .count(),
        attempts + 2
    );

    // Leaving once after the repeated Previous failure must reopen page two.
    fixture
        .transport
        .first_files_status
        .store(200, Ordering::Release);
    view.update(cx, |view, cx| {
        view.set_active(false, cx);
        view.set_active(true, cx);
        assert!(view.is_loading());
        assert!(view.failure.is_none());
    });
    wait_for_file_pages(&view, cx, |view| {
        view.page.as_ref().is_some_and(|page| page.number == 2) && view.request.is_none()
    });
}

#[gpui::test]
fn files_changed_never_shows_a_warmed_page_after_a_credential_rejection(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let runtime = runtime();
    let fixture = runtime.block_on(Fixture::new());
    let session = fixture.session(FIRST);
    cx.update(ely_core::init_for_tests);
    let (view, cx) = cx.add_window_view(|_, cx| {
        let mut view = FilesView::new(session.clone(), fixture.executor.clone());
        view.set_active(true, cx);
        view
    });
    cx.simulate_resize(gpui::size(px(1000.), px(780.)));
    // Page one is visible; the warm read for page two is in flight or done.
    let deadline = Instant::now() + std::time::Duration::from_secs(5);
    loop {
        let settled = view.read_with(cx, |view, _| {
            (
                view.page.as_ref().map(|page| page.number),
                view.request.as_ref().map(|request| request.number),
                view.prefetch.get(2).is_some(),
                view.failure.is_some(),
            )
        });
        if settled.0 == Some(1) && (settled.1.is_none() || settled.1 == Some(2)) {
            break;
        }
        assert!(Instant::now() < deadline, "state {settled:?}");
        cx.run_until_parked();
        std::thread::yield_now();
    }
    assert!(cx.debug_bounds("Page 1 · Files 1–30").is_some());

    // A same-account 401 confirmed elsewhere retires the captured authorization
    // without switching accounts, so the session still reports a current context.
    runtime
        .block_on(
            fixture
                .accounts
                .repo_service()
                .credential_rejected(session.context()),
        )
        .unwrap();
    assert!(view.read_with(cx, |view, _| view.is_current()));
    assert!(!view.read_with(cx, |view, _| view.can_publish_pages()));
    // Selecting the warmed page cannot display it; the click recovers by reading
    // page one under the account's fresh authorization, never page two.
    let before = fixture
        .transport
        .paths
        .lock()
        .unwrap()
        .iter()
        .filter(|path| path.contains("/pulls/1/files") && path.ends_with("page=1"))
        .count();
    view.update(cx, |view, cx| {
        assert!(view.load(2, cx));
        assert!(view.page.is_none());
        // The foreground recovery read targets page one, not the selected page two.
        assert_eq!(
            view.request.as_ref().map(|request| request.number),
            Some(1),
            "recovery must read page one"
        );
    });
    wait_for_file_pages(&view, cx, |view| {
        view.request.is_none() && view.page.as_ref().is_some_and(|page| page.number == 1)
    });
    // Nothing from the refused authorization stays visible or buffered.
    assert!(view.read_with(cx, |view, _| view.can_publish_pages()));
    let page_one_reads = fixture
        .transport
        .paths
        .lock()
        .unwrap()
        .iter()
        .filter(|path| path.contains("/pulls/1/files") && path.ends_with("page=1"))
        .count();
    assert_eq!(
        page_one_reads,
        before + 1,
        "exactly one recovery read, and it is page one"
    );

    // Refresh also recaptures instead of depending on a Shell remount.
    runtime
        .block_on(
            fixture
                .accounts
                .repo_service()
                .credential_rejected(session.context()),
        )
        .unwrap();
    assert!(!view.read_with(cx, |view, _| view.can_publish_pages()));
    view.update(cx, |view, cx| assert!(view.refresh(cx)));
    wait_for_file_pages(&view, cx, |view| {
        view.request.is_none() && view.page.as_ref().is_some_and(|page| page.number == 1)
    });
    paint(cx);
    assert!(cx.debug_bounds("Page 1 · Files 1–30").is_some());
    assert!(view.read_with(cx, |view, _| view.can_publish_pages()));
}

#[gpui::test]
fn files_changed_reentry_after_sibling_denial_recovers_once(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let runtime = runtime();
    let fixture = runtime.block_on(Fixture::new());
    let session = fixture.session(FIRST);
    cx.update(ely_core::init_for_tests);
    let (view, cx) = cx.add_window_view(|_, cx| {
        let mut view = FilesView::new(session.clone(), fixture.executor.clone());
        view.set_active(true, cx);
        view
    });
    cx.simulate_resize(gpui::size(px(1000.), px(780.)));
    wait_for_file_pages(&view, cx, |view| {
        view.page.is_some() && view.request.is_none()
    });
    view.update(cx, |view, cx| {
        view.set_active(false, cx);
        assert!(view.page.as_ref().is_some_and(|page| page.reusable));
    });
    // The sibling denial arrives while this reusable page is hidden.
    runtime
        .block_on(
            fixture
                .accounts
                .repo_service()
                .credential_rejected(session.context()),
        )
        .unwrap();
    view.update(cx, |view, cx| {
        assert!(!view.can_publish_pages());
        view.set_active(true, cx);
        assert_eq!(view.request.as_ref().map(|request| request.number), Some(1));
    });

    wait_for_file_pages(&view, cx, |view| {
        view.request.is_none() && view.page.as_ref().is_some_and(|page| page.number == 1)
    });
    assert!(view.read_with(cx, |view, _| {
        view.can_publish_pages() && view.failure.is_none()
    }));
}

#[gpui::test]
fn files_changed_drops_the_retired_patch_before_a_refresh_recovers(cx: &mut TestAppContext) {
    use std::sync::atomic::Ordering;
    cx.executor().allow_parking();
    let runtime = runtime();
    let fixture = runtime.block_on(Fixture::new());
    let session = fixture.session(FIRST);
    cx.update(ely_core::init_for_tests);
    let (view, cx) = cx.add_window_view(|_, cx| {
        let mut view = FilesView::new(session.clone(), fixture.executor.clone());
        view.set_active(true, cx);
        view
    });
    cx.simulate_resize(gpui::size(px(1000.), px(780.)));
    wait_for_file_pages(&view, cx, |view| {
        view.page.is_some() && view.request.is_none()
    });
    paint(cx);
    assert!(cx.debug_bounds("pr-diff-row-2").is_some());
    assert!(cx.debug_bounds("pr-file-0").is_some());

    runtime
        .block_on(
            fixture
                .accounts
                .repo_service()
                .credential_rejected(session.context()),
        )
        .unwrap();
    // The replacement read fails transiently, so nothing refreshable arrives.
    fixture
        .transport
        .first_files_status
        .store(503, Ordering::Release);
    view.update(cx, |view, cx| assert!(view.refresh(cx)));
    wait_for_file_pages(&view, cx, |view| {
        view.request.is_none() && view.failure.is_some()
    });
    paint(cx);
    // The patch and its navigation read under the refused authorization are gone
    // even though the fresh session would now be publishable.
    assert!(cx.debug_bounds("pr-diff-row-2").is_none());
    assert!(view.read_with(cx, |view, _| view.page.is_none()));
    assert!(cx.debug_bounds("pr-file-0").is_none());
    assert!(view.read_with(cx, |view, _| view.can_publish_pages()));
}

#[gpui::test]
fn files_changed_does_not_publish_a_page_read_before_a_credential_rejection(
    cx: &mut TestAppContext,
) {
    cx.executor().allow_parking();
    let runtime = runtime();
    let fixture = runtime.block_on(Fixture::new());
    let session = fixture.session(FIRST);
    // The held page two answers 200 with 30 files and a page-three link, so this
    // covers a genuinely successful reply and the prefetch it would chain.
    fixture.transport.allow_first_next_page();
    fixture
        .transport
        .third_files_failure
        .store(true, std::sync::atomic::Ordering::Release);
    let (release, hold) = tokio::sync::oneshot::channel();
    *fixture.transport.hold_next_files_page.lock().unwrap() = Some(hold);
    cx.update(ely_core::init_for_tests);
    let (view, cx) = cx.add_window_view(|_, cx| {
        let mut view = FilesView::new(session.clone(), fixture.executor.clone());
        view.set_active(true, cx);
        view
    });
    wait_for_file_pages(&view, cx, |view| {
        view.request
            .as_ref()
            .is_some_and(|request| request.number == 2)
    });
    // The rejection lands while page one is visible and page two is in flight.
    runtime
        .block_on(
            fixture
                .accounts
                .repo_service()
                .credential_rejected(session.context()),
        )
        .unwrap();
    release.send(()).unwrap();
    wait_for_file_pages(&view, cx, |view| {
        view.request.is_none() && !view.can_publish_pages()
    });
    // The reusable reply is retired instead of buffered, so its page-three link
    // never schedules another speculative read.
    assert!(view.read_with(cx, |view, _| view.prefetch.values().next().is_none()));
    let reads = fixture.transport.paths.lock().unwrap().len();
    paint(cx);
    std::thread::sleep(std::time::Duration::from_millis(50));
    paint(cx);
    assert_eq!(fixture.transport.paths.lock().unwrap().len(), reads);
    assert!(view.read_with(cx, |view, _| view.page.is_none()));
    assert!(
        !fixture
            .transport
            .paths
            .lock()
            .unwrap()
            .iter()
            .any(|path| path.contains("/pulls/1/files") && path.ends_with("page=3")),
        "a retired reply must not chain a page-three prefetch"
    );
}

#[gpui::test]
fn files_changed_previous_after_a_failed_refresh_keeps_navigation_intent(cx: &mut TestAppContext) {
    use std::sync::atomic::Ordering;
    cx.executor().allow_parking();
    let fixture = runtime().block_on(Fixture::new());
    fixture
        .transport
        .next_files_no_store
        .store(true, Ordering::Release);
    cx.update(ely_core::init_for_tests);
    let (view, cx) = cx.add_window_view(|_, cx| {
        let mut view = FilesView::new(fixture.session(FIRST), fixture.executor.clone());
        view.set_active(true, cx);
        view
    });
    cx.simulate_resize(gpui::size(px(1000.), px(780.)));
    wait_for_file_pages(&view, cx, |view| {
        view.page.is_some() && view.request.is_none()
    });
    view.update(cx, |view, cx| assert!(view.load(2, cx)));
    wait_for_file_pages(&view, cx, |view| {
        view.page.as_ref().is_some_and(|page| page.number == 2) && view.request.is_none()
    });
    // The toolbar Refresh fails and leaves a page-one Retry carrying refresh intent.
    fixture
        .transport
        .first_files_status
        .store(503, Ordering::Release);
    view.update(cx, |view, cx| assert!(view.refresh(cx)));
    wait_for_file_pages(&view, cx, |view| {
        view.failure.as_ref().is_some_and(|(page, _)| *page == 1) && view.request.is_none()
    });
    assert!(view.read_with(cx, |view, _| view.refresh_failed));
    paint(cx);
    // The rendered Previous must navigate, not replay that refresh intent.
    click(cx, "pager-previous");
    wait_for_file_pages(&view, cx, |view| {
        view.failure.as_ref().is_some_and(|(page, _)| *page == 1) && view.request.is_none()
    });
    assert!(view.read_with(cx, |view, _| !view.refresh_failed));

    // Leaving once after the failed Previous reopens the stored page two.
    fixture
        .transport
        .first_files_status
        .store(200, Ordering::Release);
    view.update(cx, |view, cx| {
        view.set_active(false, cx);
        view.set_active(true, cx);
        assert!(view.is_loading());
        assert!(view.failure.is_none());
    });
    wait_for_file_pages(&view, cx, |view| {
        view.page.as_ref().is_some_and(|page| page.number == 2) && view.request.is_none()
    });
}

#[gpui::test]
fn files_changed_selecting_a_file_settles_a_queued_expansion_denial(cx: &mut TestAppContext) {
    use std::sync::atomic::Ordering;
    cx.executor().allow_parking();
    let fixture = runtime().block_on(Fixture::new());
    cx.update(ely_core::init_for_tests);
    let (view, cx) = cx.add_window_view(|_, cx| {
        let mut view = FilesView::new(fixture.session(ONE_PAGE), fixture.executor.clone());
        view.set_active(true, cx);
        view
    });
    cx.simulate_resize(gpui::size(px(1000.), px(780.)));
    wait_for_file_pages(&view, cx, |view| view.page.is_some());
    let (release, hold) = tokio::sync::oneshot::channel();
    *fixture.transport.hold_context_once.lock().unwrap() = Some(hold);
    fixture
        .transport
        .context_status_once
        .store(403, Ordering::Release);
    fixture
        .transport
        .files_status_once
        .store(403, Ordering::Release);
    wait_for_context(cx, |cx| cx.debug_bounds("pr-expand-context-11").is_some());
    click(cx, "pr-expand-context-11");
    wait_for_context(cx, |_| {
        fixture
            .transport
            .paths
            .lock()
            .unwrap()
            .iter()
            .any(|url| url.contains("/git/blobs/"))
    });
    view.update(cx, |view, cx| {
        release.send(()).unwrap();
        let deadline = Instant::now() + std::time::Duration::from_secs(5);
        while !view.diff.context.denial_queued() {
            assert!(Instant::now() < deadline, "expansion denial did not arrive");
            std::thread::yield_now();
        }
        view.select_file(1, cx);
        assert!(view.page.is_none());
        assert!(view.failure.as_ref().is_some_and(|(page, _)| *page == 1));
    });
    paint(cx);
    assert!(cx.debug_bounds("pr-files-failure-banner").is_some());
}

#[gpui::test]
fn numbered_pager_shows_one_spinner_for_navigation_and_shell_refresh(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let fixture = runtime().block_on(Fixture::new());
    // Let page two succeed, and hold it before mounting so the warmed read is
    // genuinely in flight when the page number is clicked.
    fixture.transport.allow_first_next_page();
    let (release, hold) = tokio::sync::oneshot::channel();
    *fixture.transport.hold_next_files_page.lock().unwrap() = Some(hold);
    cx.update(ely_core::init_for_tests);
    let (view, cx) = cx.add_window_view(|_, cx| {
        let mut view = FilesView::new(fixture.session(FIRST), fixture.executor.clone());
        view.set_active(true, cx);
        view
    });
    cx.simulate_resize(gpui::size(px(600.0), px(640.0)));
    wait_for_file_pages(&view, cx, |view| {
        view.request
            .as_ref()
            .is_some_and(|request| request.number == 2)
    });
    paint(cx);

    // Taking over an in-flight neighbor is a page navigation: the pager shows the
    // only progress indicator, and the Shell refresh control declines the read.
    click(cx, "pager-page-2");
    paint(cx);
    assert!(cx.debug_bounds("pager-loading").is_some());
    assert!(view.read_with(cx, |view, _| view.is_loading() && !view.is_refreshing()));
    assert!(!view.update(cx, |view, cx| view.refresh(cx)));
    release.send(()).unwrap();
    wait_for_file_pages(&view, cx, |view| {
        view.page.as_ref().is_some_and(|page| page.number == 2) && view.request.is_none()
    });
    paint(cx);
    assert!(cx.debug_bounds("pager-loading").is_none());

    // Returning to a page already read and buffered is silent even while the
    // refresh control would otherwise be ready.
    click(cx, "pager-page-1");
    paint(cx);
    assert!(view.read_with(cx, |view, _| {
        view.page.as_ref().is_some_and(|page| page.number == 1) && !view.is_loading()
    }));
    assert!(cx.debug_bounds("pager-loading").is_none());
    assert!(cx.debug_bounds("pr-files-loading").is_none());

    // An explicit Refresh is the Shell's indicator: the pane reports refreshing,
    // while the pager draws no progress of its own.
    view.update(cx, |view, cx| assert!(view.refresh(cx)));
    let refreshing = view.read_with(cx, |view, _| (view.is_loading(), view.is_refreshing()));
    assert_eq!(refreshing, (true, true), "an explicit Refresh is in flight");
    paint(cx);
    assert!(cx.debug_bounds("pager-loading").is_none());
    assert!(cx.debug_bounds("pr-files-loading").is_none());
    wait_for_file_pages(&view, cx, |view| view.request.is_none());
}

#[gpui::test]
fn numbered_pager_narrows_a_stale_next_when_the_neighbor_page_is_empty(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(ely_core::init_for_tests);
    let runtime = runtime();
    let fixture = runtime.block_on(Fixture::new());
    let session = fixture.session(FIRST);
    // A visible page that still claims `More`: an older reply with a stale Next.
    let mut page = runtime
        .block_on(session.page(1, CancellationToken::default()))
        .unwrap();
    page.value.number = 2;
    page.value.end = PageEnd::More;
    let (view, cx) =
        cx.add_window_view(|_, _| FilesView::new(session.clone(), fixture.executor.clone()));
    cx.simulate_resize(gpui::size(px(600.0), px(640.0)));
    view.update(cx, |view, cx| {
        view.active = true;
        view.finish(&session, &CancellationToken::default(), 2, Ok(page), cx);
    });
    paint(cx);
    assert!(cx.debug_bounds("pager-page-3").is_some());

    // A foreground read of the neighbor returns an empty page: the older `More`
    // must not bring page three back, and the readable patch stays visible.
    let empty = runtime
        .block_on(fixture.session(EMPTY).page(1, CancellationToken::default()))
        .unwrap();
    let mut empty = empty;
    empty.value.number = 3;
    empty.value.end = PageEnd::Complete;
    view.update(cx, |view, cx| {
        view.finish(&session, &CancellationToken::default(), 3, Ok(empty), cx);
    });
    paint(cx);
    // The readable patch is still page two's own files, not an empty page.
    assert!(view.read_with(cx, |view, _| {
        view.page
            .as_ref()
            .is_some_and(|page| page.number == 2 && page.files.len() == 30)
            && view
                .file()
                .is_some_and(|file| file.filename == "docs/变更说明.md")
    }));
    assert!(cx.debug_bounds("pager-page-3").is_none());
    assert!(view.read_with(cx, |view, _| view.reachable_through == 2));
}

/// A page-three initial state that a real background read can reach: page two is
/// visible with `More`, and nothing has confirmed the end yet.
#[gpui::test]
fn numbered_pager_narrows_a_stale_next_from_a_background_empty_reply(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(ely_core::init_for_tests);
    let runtime = runtime();
    let fixture = runtime.block_on(Fixture::new());
    let session = fixture.session(FIRST);
    let mut page = runtime
        .block_on(session.page(1, CancellationToken::default()))
        .unwrap();
    page.value.number = 2;
    page.value.end = PageEnd::More;
    let (view, cx) =
        cx.add_window_view(|_, _| FilesView::new(session.clone(), fixture.executor.clone()));
    cx.simulate_resize(gpui::size(px(600.0), px(640.0)));
    view.update(cx, |view, cx| {
        view.active = true;
        view.finish(&session, &CancellationToken::default(), 2, Ok(page), cx);
    });
    paint(cx);
    assert!(cx.debug_bounds("pager-page-3").is_some());
    assert!(view.read_with(cx, |view, _| {
        view.reachable_through == 3 && view.ended.is_none()
    }));

    // A genuine background request for page three answers with an empty page.
    let (token, source) = CancellationToken::new();
    let mut empty = runtime
        .block_on(fixture.session(EMPTY).page(1, CancellationToken::default()))
        .unwrap();
    empty.value.number = 3;
    empty.value.end = PageEnd::Complete;
    view.update(cx, |view, cx| {
        view.request = Some(PageRequest {
            number: 3,
            source,
            foreground: false,
            refresh: false,
            completed: Arc::new(Mutex::new(None)),
        });
        view.finish_read(&session, &token, 3, Ok(empty), cx);
    });
    // The narrowed range is notified by the reply itself, so a single frame is
    // enough; no extra click or forced repaint is needed.
    paint(cx);
    assert!(view.read_with(cx, |view, _| {
        view.reachable_through == 2 && view.ended == Some(2)
    }));
    assert!(cx.debug_bounds("pager-page-3").is_none());
    // The current patch is still readable and no progress indicator is drawn.
    assert!(view.read_with(cx, |view, _| {
        view.page
            .as_ref()
            .is_some_and(|page| page.number == 2 && page.files.len() == 30)
            && view
                .file()
                .is_some_and(|file| file.filename == "docs/变更说明.md")
    }));
    assert!(cx.debug_bounds("pr-diff-row-2").is_some());
    assert!(cx.debug_bounds("pager-loading").is_none());
    assert!(cx.debug_bounds("pr-files-loading").is_none());
}

#[gpui::test]
fn numbered_pager_restores_intermediate_pages_after_a_denial_and_retry(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(ely_core::init_for_tests);
    let runtime = runtime();
    let fixture = runtime.block_on(Fixture::new());
    fixture.transport.allow_first_next_page();
    let session = fixture.session(FIRST);
    let first = runtime
        .block_on(session.page(1, CancellationToken::default()))
        .unwrap();
    let mut last = runtime
        .block_on(session.page(2, CancellationToken::default()))
        .unwrap();
    last.value.number = 3;
    last.value.end = PageEnd::Complete;
    let (view, cx) =
        cx.add_window_view(|_, _| FilesView::new(session.clone(), fixture.executor.clone()));
    cx.simulate_resize(gpui::size(px(600.0), px(640.0)));
    view.update(cx, |view, cx| {
        view.active = true;
        view.finish(&session, &CancellationToken::default(), 1, Ok(first), cx);
    });
    // A refusal resets the list to page one.
    view.update(cx, |view, cx| {
        view.fail_page(1, RepositoryError::GitHub(GitHubError::Unauthorized), cx);
    });
    assert!(view.read_with(cx, |view, _| {
        view.reachable_through == 1 && view.ended.is_none()
    }));

    // Retry reaches a nonempty final page three, which proves pages 1..3.
    view.update(cx, |view, cx| {
        view.finish(&session, &CancellationToken::default(), 3, Ok(last), cx);
    });
    paint(cx);
    assert!(view.read_with(cx, |view, _| {
        view.page.as_ref().is_some_and(|page| page.number == 3)
            && view.reachable_through == 3
            && view.ended == Some(3)
    }));
    assert!(cx.debug_bounds("pager-page-2").is_some());
    assert!(cx.debug_bounds("pager-page-3").is_some());
    click(cx, "pager-previous");
    wait_for_file_pages(&view, cx, |view| {
        view.page.as_ref().is_some_and(|page| page.number == 2)
    });
    paint(cx);
    assert!(cx.debug_bounds("Page 2 · Files 31–31").is_some());
}

#[gpui::test]
fn numbered_pager_rebuilds_the_range_when_refresh_finds_a_grown_pr(cx: &mut TestAppContext) {
    use std::sync::atomic::Ordering;
    cx.executor().allow_parking();
    cx.update(ely_core::init_for_tests);
    let fixture = runtime().block_on(Fixture::new());
    // The mounted reply says this PR is a single page; the next one will grow.
    fixture
        .transport
        .first_page_without_next_once
        .store(true, Ordering::Release);
    let (view, cx) = cx.add_window_view(|_, cx| {
        let mut view = FilesView::new(fixture.session(FIRST), fixture.executor.clone());
        view.set_active(true, cx);
        view
    });
    cx.simulate_resize(gpui::size(px(600.0), px(640.0)));
    wait_for_file_pages(&view, cx, |view| {
        view.page.is_some() && view.request.is_none()
    });
    paint(cx);
    assert!(view.read_with(cx, |view, _| view.ended == Some(1)));
    assert!(cx.debug_bounds("pager-page-2").is_none());

    // The validated Refresh reply replaces the old single-page bounds.
    view.update(cx, |view, cx| assert!(view.refresh(cx)));
    wait_for_file_pages(&view, cx, |view| {
        view.request.is_none() && view.page.is_some()
    });
    paint(cx);
    assert!(view.read_with(cx, |view, _| {
        view.ended.is_none() && view.reachable_through >= 2
    }));
    assert!(cx.debug_bounds("pager-page-2").is_some());
    click(cx, "pager-page-2");
    wait_for_file_pages(&view, cx, |view| {
        view.page.as_ref().is_some_and(|page| page.number == 2)
    });
    paint(cx);
    assert!(cx.debug_bounds("Page 2 · Files 31–31").is_some());
}

#[gpui::test]
fn numbered_pager_skips_a_confirmed_empty_page_from_a_displayed_page(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(ely_core::init_for_tests);
    let runtime = runtime();
    let fixture = runtime.block_on(Fixture::new());
    fixture.transport.allow_first_next_page();
    let session = fixture.session(FIRST);
    // A displayed page four (the fixture's page-one files renumbered) with an
    // older `More`, then a read of page three comes back empty.
    let mut shown = runtime
        .block_on(session.page(1, CancellationToken::default()))
        .unwrap();
    shown.value.number = 4;
    shown.value.end = PageEnd::More;
    let mut empty = runtime
        .block_on(fixture.session(EMPTY).page(1, CancellationToken::default()))
        .unwrap();
    empty.value.number = 3;
    empty.value.end = PageEnd::Complete;
    let (view, cx) =
        cx.add_window_view(|_, _| FilesView::new(session.clone(), fixture.executor.clone()));
    cx.simulate_resize(gpui::size(px(600.0), px(640.0)));
    view.update(cx, |view, cx| {
        view.active = true;
        view.finish(&session, &CancellationToken::default(), 4, Ok(shown), cx);
    });
    paint(cx);
    assert!(cx.debug_bounds("pager-page-4").is_some());
    view.update(cx, |view, cx| {
        view.finish(&session, &CancellationToken::default(), 3, Ok(empty), cx);
    });
    paint(cx);
    // The confirmed range ends at two, and Previous skips the empty page three.
    assert!(cx.debug_bounds("pager-page-3").is_none());
    assert!(cx.debug_bounds("pager-page-4").is_some());
    assert!(view.read_with(cx, |view, _| view.ended == Some(2)
        && view.page.as_ref().is_some_and(|page| page.number == 4)));
    click(cx, "pager-previous");
    wait_for_file_pages(&view, cx, |view| {
        view.page.as_ref().is_some_and(|page| page.number == 2)
    });
    paint(cx);
    assert!(cx.debug_bounds("Page 2 · Files 31–31").is_some());
}

#[gpui::test]
fn numbered_pager_reveals_a_page_when_a_warmed_neighbor_extends_the_range(cx: &mut TestAppContext) {
    use std::sync::atomic::Ordering;
    cx.executor().allow_parking();
    let fixture = runtime().block_on(Fixture::new());
    // The held page two is reusable, carries a page-three link, and lands while
    // page one is displayed.
    fixture.transport.allow_first_next_page();
    fixture
        .transport
        .third_files_failure
        .store(true, Ordering::Release);
    let (release, hold) = tokio::sync::oneshot::channel();
    *fixture.transport.hold_next_files_page.lock().unwrap() = Some(hold);
    cx.update(ely_core::init_for_tests);
    let (view, cx) = cx.add_window_view(|_, cx| {
        let mut view = FilesView::new(fixture.session(FIRST), fixture.executor.clone());
        view.set_active(true, cx);
        view
    });
    cx.simulate_resize(gpui::size(px(600.0), px(640.0)));
    wait_for_file_pages(&view, cx, |view| {
        view.request
            .as_ref()
            .is_some_and(|request| request.number == 2)
    });
    paint(cx);
    assert!(cx.debug_bounds("pager-page-3").is_none());
    release.send(()).unwrap();
    wait_for_file_pages(&view, cx, |view| view.request.is_none());
    // The warmed reply updates the range by itself; no click or extra input.
    paint(cx);
    assert!(view.read_with(cx, |view, _| view.reachable_through >= 3));
    assert!(cx.debug_bounds("pager-page-3").is_some());
}

#[gpui::test]
fn numbered_pager_rebuilds_the_files_range_only_after_the_refresh_succeeds(
    cx: &mut TestAppContext,
) {
    cx.executor().allow_parking();
    cx.update(ely_core::init_for_tests);
    let runtime = runtime();
    let fixture = runtime.block_on(Fixture::new());
    let session = fixture.session(FIRST);
    let mut old_page = runtime
        .block_on(session.page(1, CancellationToken::default()))
        .unwrap();
    old_page.value.number = 4;
    old_page.value.end = PageEnd::Complete;
    let (view, cx) =
        cx.add_window_view(|_, _| FilesView::new(session.clone(), fixture.executor.clone()));
    cx.simulate_resize(gpui::size(px(600.0), px(640.0)));
    view.update(cx, |view, cx| {
        view.active = true;
        view.finish(&session, &CancellationToken::default(), 4, Ok(old_page), cx);
    });
    paint(cx);
    assert!(cx.debug_bounds("pager-page-4").is_some());
    fixture
        .transport
        .first_files_status
        .store(503, std::sync::atomic::Ordering::Release);
    view.update(cx, |view, cx| assert!(view.refresh(cx)));
    let wait_for = |cx: &mut gpui::VisualTestContext, name| {
        let deadline = Instant::now() + std::time::Duration::from_secs(5);
        loop {
            paint(cx);
            if cx.debug_bounds(name).is_some() {
                return;
            }
            assert!(Instant::now() < deadline, "{name} did not appear");
            std::thread::yield_now();
        }
    };
    wait_for(cx, "pr-files-failure-banner");
    assert!(cx.debug_bounds("pager-page-4").is_some());
    fixture
        .transport
        .first_files_status
        .store(200, std::sync::atomic::Ordering::Release);
    click(cx, "pr-files-retry");
    wait_for(cx, "Page 1 · Files 1–30");
    assert!(cx.debug_bounds("pager-page-2").is_some());
    assert!(cx.debug_bounds("pager-page-3").is_none());
    assert!(cx.debug_bounds("pager-page-4").is_none());
    assert_eq!(
        fixture
            .transport
            .paths
            .lock()
            .unwrap()
            .iter()
            .filter(|url| url.ends_with("page=1"))
            .count(),
        3
    );
}

fn paint(cx: &mut gpui::VisualTestContext) {
    for _ in 0..3 {
        cx.update(|window, cx| window.simulate_next_frame(cx));
        cx.run_until_parked();
    }
}

fn click(cx: &mut gpui::VisualTestContext, name: &'static str) {
    let bounds = cx
        .debug_bounds(name)
        .unwrap_or_else(|| panic!("missing {name}"));
    cx.simulate_click(bounds.center(), gpui::Modifiers::none());
    paint(cx);
}

fn clipboard(cx: &gpui::VisualTestContext) -> String {
    cx.read_from_clipboard()
        .and_then(|item| item.text())
        .unwrap_or_default()
}

struct FilesHarness {
    files: gpui::Entity<FilesView>,
    focus: gpui::FocusHandle,
}

impl gpui::Render for FilesHarness {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        ely_core::primitives::FocusScope::new(&self.focus)
            .root()
            .size_full()
            .child(self.files.clone())
    }
}

#[gpui::test]
fn files_changed_navigates_filters_and_copies_rendered_code(cx: &mut TestAppContext) {
    let runtime = runtime();
    let fixture = runtime.block_on(Fixture::new());
    let session = fixture.session(FIRST);
    let page = runtime.block_on(session.page(1, CancellationToken::default()));
    cx.update(ely_core::init_for_tests);
    let (harness, cx) = cx.add_window_view(|_, cx| FilesHarness {
        files: cx.new(|_| FilesView::new(session.clone(), fixture.executor.clone())),
        focus: cx.focus_handle(),
    });
    let view = harness.read_with(cx, |harness, _| harness.files.clone());
    cx.simulate_resize(gpui::size(px(1000.), px(720.)));
    view.update(cx, |view, cx| {
        view.active = true;
        view.finish(&session, &CancellationToken::default(), 1, page, cx);
    });
    paint(cx);

    let assert_seam = |cx: &mut gpui::VisualTestContext| {
        let tree = cx.debug_bounds("pr-files-navigator").unwrap();
        let sash = cx.debug_bounds("pr-files-sash").unwrap();
        let indicator = cx.debug_bounds("pr-files-sash-indicator").unwrap();
        let diff = cx.debug_bounds("pr-diff-viewport").unwrap();
        let row = cx.debug_bounds("pr-diff-row-0").unwrap();
        let file_header = cx.debug_bounds("pr-diff-file-header").unwrap();
        let filter = cx.debug_bounds("pr-files-filter").unwrap();
        assert_eq!(
            sash.size.width,
            px(crate::ui::geometry::SIDEBAR_RESIZE_HIT_WIDTH)
        );
        assert_eq!(
            indicator.size.width,
            px(crate::ui::geometry::SIDEBAR_SASH_WIDTH)
        );
        assert_eq!(sash.center().x, tree.right());
        assert_eq!(indicator.center().x, sash.center().x);
        assert_eq!(tree.right(), diff.left());
        assert_eq!(diff.left(), row.left());
        assert_eq!(diff.left(), file_header.left());
        assert_eq!(file_header.bottom(), filter.bottom());
        sash.center()
    };
    let sash = assert_seam(cx);
    // Resting sash indicator is invisible, hovering fades it in, and leaving hides it again.
    cx.update(|_, cx| {
        cx.update_global::<ely_core::theme::Theme, _>(|theme, _| {
            theme.reduced_motion = true;
        });
    });
    assert_eq!(
        view.read_with(cx, |view, _| view.navigator.sash_opacity()),
        0.0
    );
    cx.simulate_mouse_move(sash, None, gpui::Modifiers::none());
    paint(cx);
    assert_eq!(
        view.read_with(cx, |view, _| view.navigator.sash_opacity()),
        1.0
    );
    cx.simulate_mouse_move(
        sash + gpui::point(px(80.), px(0.)),
        None,
        gpui::Modifiers::none(),
    );
    paint(cx);
    assert_eq!(
        view.read_with(cx, |view, _| view.navigator.sash_opacity()),
        0.0
    );

    let before = cx.debug_bounds("pr-files-navigator").unwrap().size.width;
    let after = sash + gpui::point(px(65.), px(0.));
    cx.simulate_mouse_down(sash, gpui::MouseButton::Left, gpui::Modifiers::none());
    cx.simulate_mouse_move(
        sash + gpui::point(px(12.), px(0.)),
        gpui::MouseButton::Left,
        gpui::Modifiers::none(),
    );
    cx.simulate_mouse_move(after, gpui::MouseButton::Left, gpui::Modifiers::none());
    cx.simulate_mouse_up(after, gpui::MouseButton::Left, gpui::Modifiers::none());
    paint(cx);
    assert!(cx.debug_bounds("pr-files-navigator").unwrap().size.width > before + px(40.));
    assert!(assert_seam(cx).x > sash.x + px(40.));

    let navigator = cx.debug_bounds("pr-files-navigator");
    let tree = cx.debug_bounds("pr-files-tree");
    let viewport = cx.debug_bounds("pr-files-viewport");
    assert!(
        cx.debug_bounds("pr-dir-assets").is_some(),
        "navigator {navigator:?}, tree {tree:?}, viewport {viewport:?}"
    );
    click(cx, "pr-dir-assets");
    settle_tree(cx, &view);
    assert!(cx.debug_bounds("pr-file-3").is_none());
    cx.simulate_keystrokes("enter down enter");
    settle_tree(cx, &view);
    paint(cx);
    assert!(cx.debug_bounds("pr-text-diff-unavailable").is_some());
    assert_eq!(view.read_with(cx, |view, _| view.selected), 3);

    click(cx, "pr-files-filter");
    cx.simulate_input("old name.rs");
    paint(cx);
    assert!(cx.debug_bounds("pr-file-2").is_some());
    assert!(cx.debug_bounds("pr-file-3").is_none());
    cx.simulate_keystrokes("tab enter");
    paint(cx);
    assert_eq!(view.read_with(cx, |view, _| view.selected), 2);
    click(cx, "pr-copy-old-path");
    assert_eq!(clipboard(cx), "src/old name.rs");
    click(cx, "pr-diff-file-path-text");
    cx.simulate_keystrokes("secondary-a secondary-c");
    assert_eq!(clipboard(cx), "src/new name.rs");

    let old = cx.debug_bounds("pr-diff-code-1").unwrap();
    let end = cx.debug_bounds("pr-diff-code-3").unwrap();
    let left =
        |bounds: gpui::Bounds<Pixels>| gpui::point(bounds.left() + px(1.), bounds.center().y);
    cx.simulate_mouse_down(left(old), gpui::MouseButton::Left, gpui::Modifiers::none());
    cx.simulate_mouse_move(left(end), gpui::MouseButton::Left, gpui::Modifiers::none());
    cx.simulate_mouse_up(left(end), gpui::MouseButton::Left, gpui::Modifiers::none());
    cx.simulate_keystrokes("secondary-c");
    assert_eq!(clipboard(cx), "    let n = 1;\n    let n = 2;\n");
}

#[gpui::test]
fn files_changed_wraps_long_lines_and_keeps_large_patch_selection_on_scroll(
    cx: &mut TestAppContext,
) {
    use gpui::{Modifiers, ScrollDelta, ScrollEvent, ScrollSource, point};
    let runtime = runtime();
    let fixture = runtime.block_on(Fixture::new());
    let session = fixture.session(FIRST);
    let page = runtime.block_on(session.page(1, CancellationToken::default()));
    let _failed = runtime.block_on(session.page(2, CancellationToken::default()));
    let second = runtime.block_on(session.page(2, CancellationToken::default()));
    cx.update(|cx| {
        ely_core::init_for_tests(cx);
        ely_core::theme::Theme::set_mode_now(ely_core::theme::Mode::Dark, cx);
    });
    let (view, cx) =
        cx.add_window_view(|_, _| FilesView::new(session.clone(), fixture.executor.clone()));
    cx.simulate_resize(gpui::size(px(490.), px(640.)));
    view.update(cx, |view, cx| {
        view.active = true;
        view.finish(&session, &CancellationToken::default(), 1, page, cx);
        view.select_file(8, cx);
        cx.notify();
    });
    paint(cx);
    assert!(cx.debug_bounds("pr-files-sash").is_none());
    let nav = cx.debug_bounds("pr-files-navigator").unwrap();
    let viewport = cx.debug_bounds("pr-diff-viewport").unwrap();
    assert!(viewport.top() > nav.bottom());
    assert!(cx.debug_bounds("pr-diff-row-1").is_some());
    assert!(cx.debug_bounds("pr-diff-row-900").is_none());

    click(cx, "pr-diff-code-2");
    cx.simulate_keystrokes("secondary-a");
    let scroll = |cx: &mut gpui::VisualTestContext, y| {
        let position = cx.debug_bounds("pr-diff-viewport").unwrap().center();
        cx.simulate_mouse_move(position, None, Modifiers::none());
        cx.simulate_event(ScrollEvent {
            position,
            delta: ScrollDelta::Pixels(point(px(0.), px(y))),
            modifiers: Modifiers::none(),
            touch_phase: Default::default(),
            source: ScrollSource::Pointer,
        });
        paint(cx);
    };
    scroll(cx, -20_000.);
    assert!(cx.debug_bounds("pr-diff-row-1").is_none());
    cx.simulate_keystrokes("secondary-c");
    let text = clipboard(cx);
    assert!(text.starts_with("let label = \"older α\";\n\tlet label = \"newer β\";\n"));
    assert!(text.ends_with("const VALUE_5499: u32 = 5499;"));
    assert_eq!(text.lines().count(), fixture::LARGE_CONTEXT_LINES + 2);
    assert_eq!(
        view.read_with(cx, |view, _| view.file().unwrap().filename.clone()),
        fixture::LARGE_FILE
    );

    click(cx, "pr-diff-wrap");
    scroll(cx, -1_000_000.);
    assert!(cx.debug_bounds("pr-diff-row-5502").is_some());
    assert_eq!(view.read_with(cx, |view, _| view.selected), 8);
    click(cx, "pr-diff-wrap");

    cx.update(|_, cx| ely_core::theme::Theme::set_mode_now(ely_core::theme::Mode::Light, cx));
    view.update(cx, |view, cx| {
        view.finish(&session, &CancellationToken::default(), 2, second, cx)
    });
    paint(cx);
    assert!(view.read_with(cx, |view, _| view.diff_motion.max_offset().x) > px(0.));
    let original = cx.debug_bounds("pr-diff-row-1").unwrap().size.height;
    click(cx, "pr-diff-wrap");
    assert!(cx.debug_bounds("pr-diff-row-1").unwrap().size.height > original * 2.);
    click(cx, "pr-diff-code-1");
    cx.simulate_keystrokes("secondary-a secondary-c");
    assert_eq!(
        clipboard(cx),
        format!(
            "{}\n{} {}",
            "a".repeat(500),
            "\u{202e}".repeat(100),
            fixture::LONG_LINE_SUFFIX
        )
    );
}

#[gpui::test]
fn files_changed_redesign_keeps_compact_tree_code_scale_and_single_page_toolbar(
    cx: &mut TestAppContext,
) {
    let runtime = runtime();
    let fixture = runtime.block_on(Fixture::new());
    let session = fixture.session(ONE_PAGE);
    let page = runtime.block_on(session.page(1, CancellationToken::default()));
    cx.update(ely_core::init_for_tests);
    let (harness, cx) = cx.add_window_view(|_, cx| FilesHarness {
        files: cx.new(|_| FilesView::new(session.clone(), fixture.executor.clone())),
        focus: cx.focus_handle(),
    });
    let view = harness.read_with(cx, |harness, _| harness.files.clone());
    cx.simulate_resize(gpui::size(px(1000.), px(720.)));
    view.update(cx, |view, cx| {
        view.active = true;
        view.finish(&session, &CancellationToken::default(), 1, page, cx);
    });
    paint(cx);

    // Single-page PR omits pagination controls while keeping toolbar and page scope.
    let toolbar = cx.debug_bounds("pr-files-toolbar").unwrap();
    let file_header = cx.debug_bounds("pr-diff-file-header").unwrap();
    let diff_viewport = cx.debug_bounds("pr-diff-viewport").unwrap();
    assert!(cx.debug_bounds("Page 1 · Files 1–9").is_some());
    assert!(cx.debug_bounds("work-list-pager").is_none());
    assert!(file_header.top() >= toolbar.bottom());
    assert!(diff_viewport.top() >= file_header.bottom());

    // Compact repository-style tree rows (26px nominal, single-line even for long filenames).
    let mod_row = cx.debug_bounds("pr-file-0").unwrap();
    let long_name_row = cx.debug_bounds("pr-file-4").unwrap();
    assert!(
        mod_row.size.height <= px(28.0),
        "expected compact tree row height near 26px, got {:?}",
        mod_row.size.height
    );
    assert_eq!(
        mod_row.size.height, long_name_row.size.height,
        "long filename must stay single-line and truncate with ellipsis"
    );

    // Nested same-name mod.rs files are all distinct under their respective directories.
    assert!(cx.debug_bounds("pr-dir-src/app/pages").is_some());
    assert!(cx.debug_bounds("pr-dir-src/ui/pr_files").is_some());
    assert!(cx.debug_bounds("pr-dir-src/ui/repository").is_some());
    assert!(cx.debug_bounds("pr-file-0").is_some());
    assert!(cx.debug_bounds("pr-file-2").is_some());
    assert!(cx.debug_bounds("pr-file-3").is_some());

    // Code line height matches SourceView (~19px at 12px code text), not the old 23px scale.
    let code_row = cx.debug_bounds("pr-diff-row-2").unwrap();
    assert!(
        code_row.size.height <= px(20.0),
        "expected compact code row height near 19px, got {:?}",
        code_row.size.height
    );

    // Filtering by shared filename shows all three mod.rs entries in flat results.
    click(cx, "pr-files-filter");
    cx.simulate_input("mod.rs");
    paint(cx);
    assert!(cx.debug_bounds("pr-file-0").is_some());
    assert!(cx.debug_bounds("pr-file-2").is_some());
    assert!(cx.debug_bounds("pr-file-3").is_some());
    assert!(cx.debug_bounds("pr-file-1").is_none());

    // Hiding the navigator while its scrollbar fade is animating cancels the fade
    // so it cannot keep requesting animation frames indefinitely.
    view.update(cx, |view, cx| {
        let now_ms = view.now_ms();
        view.file_bars.hover(true, now_ms, false);
        assert!(view.file_bars.is_animating());
        cx.notify();
    });
    paint(cx);
    click(cx, "pr-toggle-navigator");
    view.read_with(cx, |view, _| {
        assert!(!view.navigator.shown);
    });
}

#[track_caller]
fn wait_for_context(
    cx: &mut gpui::VisualTestContext,
    mut ready: impl FnMut(&mut gpui::VisualTestContext) -> bool,
) {
    let deadline = Instant::now() + std::time::Duration::from_secs(5);
    while !ready(cx) {
        assert!(Instant::now() < deadline, "context request did not settle");
        std::thread::sleep(std::time::Duration::from_millis(5));
        paint(cx);
    }
}

fn press_context_key(cx: &mut gpui::VisualTestContext, key: &'static str) {
    // GPUI maps the release, following a focused key-down, to a button click.
    cx.simulate_keystrokes(key);
    cx.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse(key).unwrap(),
    });
    paint(cx);
}

#[gpui::test]
fn files_changed_expands_real_context_with_pointer_keyboard_wrap_and_copy(cx: &mut TestAppContext) {
    use crate::github::pr_files::patch::Direction;
    use std::sync::atomic::Ordering;
    cx.executor().allow_parking();
    let runtime = runtime();
    let fixture = runtime.block_on(Fixture::new());
    let session = fixture.session(ONE_PAGE);
    let page = runtime.block_on(session.page(1, CancellationToken::default()));
    cx.update(ely_core::init_for_tests);
    let (harness, cx) = cx.add_window_view(|_, cx| FilesHarness {
        files: cx.new(|_| FilesView::new(session.clone(), fixture.executor.clone())),
        focus: cx.focus_handle(),
    });
    let view = harness.read_with(cx, |harness, _| harness.files.clone());
    cx.simulate_resize(gpui::size(px(1000.), px(780.)));
    view.update(cx, |view, cx| {
        view.active = true;
        view.finish(&session, &CancellationToken::default(), 1, page, cx);
    });
    paint(cx);

    let blobs = || {
        fixture
            .transport
            .paths
            .lock()
            .unwrap()
            .iter()
            .filter(|url| url.contains("/git/blobs/"))
            .count()
    };
    let has_line = |cx: &gpui::VisualTestContext, number| {
        view.read_with(cx, |view, _| {
            view.rows().iter().any(|row| row.new == Some(number))
        })
    };
    assert_eq!(blobs(), 0);
    assert!(!has_line(cx, 50));
    assert!(has_line(cx, 46) && has_line(cx, 994));
    let expand_down = cx.debug_bounds("pr-expand-context-11").unwrap();
    let sash = cx.debug_bounds("pr-files-sash").unwrap();
    let sash_over_gap = gpui::point(sash.center().x, expand_down.center().y);
    assert!(expand_down.contains(&sash_over_gap));
    cx.simulate_click(sash_over_gap, gpui::Modifiers::none());
    paint(cx);
    assert_eq!(blobs(), 0);
    assert!(!has_line(cx, 50));

    // A completed response for a previously selected file cannot replace its
    // rows or warm the source after selecting away and returning.
    let (release, hold) = tokio::sync::oneshot::channel();
    *fixture.transport.hold_context_once.lock().unwrap() = Some(hold);
    click(cx, "pr-expand-context-11");
    wait_for_context(cx, |_| blobs() == 1);
    click(cx, "pr-file-1");
    click(cx, "pr-file-0");
    let _ = release.send(());
    paint(cx);
    assert!(!has_line(cx, 50));

    fixture
        .transport
        .context_status_once
        .store(503, Ordering::Release);
    click(cx, "pr-expand-context-11");
    wait_for_context(cx, |cx| {
        view.read_with(cx, |view, _| view.diff.context.failures.contains_key(&11))
    });
    assert!(!has_line(cx, 50));
    assert!(has_line(cx, 46) && has_line(cx, 994));
    assert_eq!(blobs(), 2);

    // Focus the Retry control and dispatch normal keyboard activation.
    let middle = view.read_with(cx, |view, _| {
        view.diff.context.focus.borrow()[&11]
            .button(Direction::Down)
            .clone()
    });
    cx.update(|window, cx| window.focus(&middle, cx));
    paint(cx);
    press_context_key(cx, "enter");
    wait_for_context(cx, |cx| has_line(cx, 50));
    assert_eq!(blobs(), 3);
    assert!(has_line(cx, 66) && !has_line(cx, 67));
    view.read_with(cx, |view, _| {
        let row = view.rows().iter().find(|row| row.new == Some(50)).unwrap();
        assert_eq!(
            (row.old, row.kind, row.text.as_str()),
            (Some(46), RowKind::Context, fixture::CONTEXT_LINE)
        );
    });
    press_context_key(cx, "space");
    assert!(has_line(cx, 67) && has_line(cx, 86) && !has_line(cx, 87));

    view.update(cx, |view, cx| {
        let gap = view
            .rows()
            .iter()
            .position(|row| matches!(row.kind, RowKind::Gap(gap) if gap.id == 11))
            .unwrap();
        view.diff_scroll
            .scroll_to_item_strict(gap, gpui::ScrollStrategy::Top);
        cx.notify();
    });
    paint(cx);
    click(cx, "pr-expand-context-up-11");
    assert!(!has_line(cx, 973) && has_line(cx, 974) && has_line(cx, 993));
    let last_revealed = view.read_with(cx, |view, _| {
        let rows = view.rows();
        let index = rows.iter().position(|row| row.new == Some(993)).unwrap();
        assert_eq!(
            (rows[index].old, rows[index].kind),
            (Some(989), RowKind::Context)
        );
        assert_eq!(rows[index + 1].kind, RowKind::Header);
        index
    });
    let row_bounds = |cx: &mut gpui::VisualTestContext, index| {
        cx.debug_bounds(Box::leak(format!("pr-diff-row-{index}").into_boxed_str()))
            .unwrap()
    };
    view.update(cx, |view, cx| {
        view.diff_scroll
            .scroll_to_item_strict(last_revealed + 1, gpui::ScrollStrategy::Nearest);
        cx.notify();
    });
    paint(cx);
    let revealed = row_bounds(cx, last_revealed);
    let lower_hunk = row_bounds(cx, last_revealed + 1);
    assert_eq!(revealed.bottom(), lower_hunk.top());
    assert_eq!(revealed.left(), lower_hunk.left());

    view.update(cx, |view, cx| {
        view.diff_scroll
            .scroll_to_item_strict(0, gpui::ScrollStrategy::Top);
        cx.notify();
    });
    paint(cx);
    assert!(cx.debug_bounds("pr-expand-context-0").is_none());
    click(cx, "pr-expand-context-up-0");
    assert!(!has_line(cx, 16) && has_line(cx, 17) && has_line(cx, 36));
    click(cx, "pr-expand-context-up-0");
    assert!(has_line(cx, 1) && has_line(cx, 16));
    assert!(cx.debug_bounds("pr-context-gap-0").is_none());
    assert_eq!(blobs(), 3);
    click(cx, "pr-diff-wrap");
    let long_row = view.read_with(cx, |view, _| {
        view.rows()
            .iter()
            .position(|row| row.new == Some(51))
            .unwrap()
    });
    let line_selector = Box::leak(format!("pr-diff-row-{long_row}").into_boxed_str());
    let code_selector = Box::leak(format!("pr-diff-code-{long_row}").into_boxed_str());
    view.update(cx, |view, cx| {
        view.diff.wrapped_list.scroll_to(gpui::ListOffset {
            item_ix: long_row,
            offset_in_item: Pixels::ZERO,
        });
        cx.notify();
    });
    paint(cx);
    assert!(cx.debug_bounds(line_selector).unwrap().size.height > px(20.));
    let bounds = cx.debug_bounds(code_selector).unwrap();
    cx.simulate_click(bounds.center(), gpui::Modifiers::none());
    cx.simulate_keystrokes("secondary-a secondary-c");
    assert!(clipboard(cx).contains(fixture::CONTEXT_LINE));

    // The trailing gap is bounded by EOF, and earlier expanded rows remain
    // available after a file switch. A fresh page discards all expanded rows.
    click(cx, "pr-diff-wrap");
    view.update(cx, |view, cx| {
        view.diff_scroll
            .scroll_to_item_strict(view.rows().len() - 1, gpui::ScrollStrategy::Bottom);
        cx.notify();
    });
    paint(cx);
    click(cx, "pr-expand-context-29");
    assert!(has_line(cx, 1020) && !has_line(cx, 1021));
    assert!(cx.debug_bounds("pr-expand-context-29").is_none());
    assert_eq!(blobs(), 3);
    click(cx, "pr-file-1");
    click(cx, "pr-file-0");
    assert!(has_line(cx, 50) && has_line(cx, 1020));
    assert_eq!(blobs(), 3);
    assert!(view.update(cx, |view, cx| view.refresh(cx)));
    wait_for_context(cx, |cx| !has_line(cx, 50));
    assert_eq!(blobs(), 3);
}

#[gpui::test]
fn files_changed_blob_denial_clears_source_only_when_files_access_is_denied(
    cx: &mut TestAppContext,
) {
    use std::sync::atomic::Ordering;
    cx.executor().allow_parking();
    let fixture = runtime().block_on(Fixture::new());
    let session = fixture.session(ONE_PAGE);
    cx.update(ely_core::init_for_tests);
    let (view, cx) = cx.add_window_view(|_, cx| {
        let mut view = FilesView::new(session, fixture.executor.clone());
        view.set_active(true, cx);
        view
    });
    cx.simulate_resize(gpui::size(px(1000.), px(780.)));
    wait_for_context(cx, |cx| cx.debug_bounds("pr-expand-context-11").is_some());
    click(cx, "pr-expand-context-11");
    let has_context = |cx: &gpui::VisualTestContext| {
        view.read_with(cx, |view, _| {
            view.rows()
                .iter()
                .any(|row| row.text == fixture::CONTEXT_LINE)
        })
    };
    wait_for_context(cx, |cx| has_context(cx));
    click(cx, "pr-file-1");
    click(cx, "pr-file-0");
    assert!(has_context(cx));

    let transport = &fixture.transport;
    transport.context_status_once.store(404, Ordering::Release);
    click(cx, "pr-expand-context-up-0");
    wait_for_context(cx, |cx| {
        view.read_with(cx, |view, _| view.diff.context.failures.contains_key(&0))
    });
    assert!(has_context(cx));
    assert!(cx.debug_bounds("pr-files-failure-banner").is_none());

    transport.context_status_once.store(403, Ordering::Release);
    transport.files_status_once.store(403, Ordering::Release);
    // The remaining part of the middle gap requires the blob again after
    // leaving the file. Its failure is followed by a denial on /files.
    view.update(cx, |view, cx| {
        let index = view
            .rows()
            .iter()
            .position(|row| matches!(row.kind, RowKind::Gap(gap) if gap.id == 11))
            .unwrap();
        view.diff_scroll
            .scroll_to_item_strict(index, gpui::ScrollStrategy::Nearest);
        cx.notify();
    });
    paint(cx);
    click(cx, "pr-expand-context-11");
    wait_for_context(cx, |cx| {
        cx.debug_bounds("pr-files-failure-banner").is_some()
    });
    assert!(!has_context(cx));
    view.read_with(cx, |view, _| {
        assert!(view.page.is_none());
        assert!(matches!(
            view.failure,
            Some((1, RepositoryError::GitHub(GitHubError::Forbidden)))
        ));
    });
    let paths = transport.paths.lock().unwrap().clone();
    assert_eq!(
        paths
            .iter()
            .filter(|path| path.contains("/git/blobs/"))
            .count(),
        3
    );
    assert_eq!(
        paths
            .iter()
            .filter(|path| path.contains("/pulls/5/files?"))
            .count(),
        3
    );
}

/// Steps the navigator's own motion clock, then paints, so an animation is observed frame by
/// frame instead of being waited out in real time.
fn step_motion(
    cx: &mut gpui::VisualTestContext,
    view: &gpui::Entity<FilesView>,
    milliseconds: u64,
) -> bool {
    view.update(cx, |view, cx| {
        let now = view.now_ms() + milliseconds;
        view.pin_clock(Some(now));
        let reduced = cx.reduce_motion() || cx.theme().reduced_motion;
        let sample = view.navigator.sample(now, reduced);
        if sample.structural {
            view.navigator
                .rebuild_preserving_cursor(view.page.as_ref(), cx);
        }
        cx.notify();
        sample.moving || sample.structural
    })
}

/// Drives the navigator clock until every disclosure and pane move is at rest, then returns the
/// view to the real clock.
fn settle_tree(cx: &mut gpui::VisualTestContext, view: &gpui::Entity<FilesView>) {
    for _ in 0..40 {
        if !step_motion(cx, view, 40) {
            break;
        }
        frame(cx);
    }
    frame(cx);
    view.update(cx, |view, _| view.pin_clock(None));
}

fn frame(cx: &mut gpui::VisualTestContext) {
    cx.update(|window, cx| window.simulate_next_frame(cx));
    cx.run_until_parked();
}

fn open_files(
    cx: &mut TestAppContext,
    id: u64,
) -> (
    gpui::Entity<FilesView>,
    &mut gpui::VisualTestContext,
    tokio::runtime::Runtime,
) {
    let runtime = runtime();
    let fixture = runtime.block_on(Fixture::new());
    let session = fixture.session(id);
    let page = runtime.block_on(session.page(1, CancellationToken::default()));
    cx.update(ely_core::init_for_tests);
    let (harness, cx) = cx.add_window_view(|_, cx| FilesHarness {
        files: cx.new(|_| FilesView::new(session.clone(), fixture.executor.clone())),
        focus: cx.focus_handle(),
    });
    let view = harness.read_with(cx, |harness, _| harness.files.clone());
    cx.simulate_resize(gpui::size(px(1000.), px(720.)));
    view.update(cx, |view, cx| {
        view.active = true;
        view.finish(&session, &CancellationToken::default(), 1, page, cx);
        view.pin_clock(Some(0));
    });
    paint(cx);
    (view, cx, runtime)
}

#[gpui::test]
fn files_changed_folder_disclosure_animates_rows_inside_the_pane_and_reverses(
    cx: &mut TestAppContext,
) {
    let (view, cx, _runtime) = open_files(cx, ONE_PAGE);

    let row_height = |cx: &mut gpui::VisualTestContext, name: &'static str| {
        cx.debug_bounds(name)
            .map(|bounds| f32::from(bounds.size.height))
    };
    assert_eq!(row_height(cx, "pr-file-1"), Some(26.0));
    let open_pane = cx.debug_bounds("pr-files-navigator").unwrap();

    // Collapsing keeps the children in the list while they shrink, so nothing below jumps.
    click(cx, "pr-dir-src");
    assert!(cx.debug_bounds("pr-file-1").is_some());
    step_motion(cx, &view, 80);
    frame(cx);
    let mid = row_height(cx, "pr-file-1").unwrap();
    assert!(
        mid > 0.0 && mid < 26.0,
        "child row should be shrinking, got {mid}"
    );
    // The folder row keeps its own height while its disclosure is the one moving.
    assert_eq!(row_height(cx, "pr-dir-src"), Some(26.0));
    // Rows stay inside the pane bounds throughout the move rather than escaping it.
    let pane = cx.debug_bounds("pr-files-navigator").unwrap();
    let child = cx.debug_bounds("pr-file-1").unwrap();
    assert!(child.left() >= pane.left() && child.right() <= pane.right());
    assert!(child.top() >= pane.top() && child.bottom() <= pane.bottom());
    assert_eq!(
        pane.size.width, open_pane.size.width,
        "rows never shrink the pane itself"
    );

    // Reversing mid-flight grows from the presented height instead of restarting from zero.
    click(cx, "pr-dir-src");
    step_motion(cx, &view, 40);
    frame(cx);
    let reversed = row_height(cx, "pr-file-1").unwrap();
    assert!(
        reversed > mid,
        "reversing must grow from {mid}, got {reversed}"
    );

    step_motion(cx, &view, 400);
    frame(cx);
    assert_eq!(row_height(cx, "pr-file-1"), Some(26.0));

    // A settled collapse removes hidden rows and their hit targets, lifts the rows below the
    // folder, and leaves the keyboard cursor on the folder row it collapsed from.
    let below_top = cx.debug_bounds("pr-dir-src").unwrap().top();
    click(cx, "pr-dir-docs");
    let collapsing = view.read_with(cx, |view, _| view.navigator.cursor);
    settle_tree(cx, &view);
    // `docs/pr-files-changed.md` is the only file on this page under the docs folder.
    assert!(cx.debug_bounds("pr-file-7").is_none());
    assert!(cx.debug_bounds("pr-dir-docs").is_some());
    assert_eq!(
        view.read_with(cx, |view, _| view.navigator.cursor),
        collapsing,
        "the cursor stays on the folder that was collapsed"
    );
    assert!(
        cx.debug_bounds("pr-dir-src").unwrap().top() < below_top,
        "rows below the collapsed folder move up by the hidden row"
    );

    // Keyboard activation of the same row reveals the children again.
    let tree_focus = view.read_with(cx, |view, _| {
        view.navigator
            .focus
            .get()
            .expect("navigator is rendered")
            .clone()
    });
    cx.update(|window, cx| window.focus(&tree_focus, cx));
    frame(cx);
    cx.simulate_keystrokes("enter");
    settle_tree(cx, &view);
    assert!(cx.debug_bounds("pr-file-7").is_some());
    assert_eq!(
        cx.debug_bounds("pr-dir-src").unwrap().top(),
        below_top,
        "re-expanding restores the rows below to their original position"
    );

    // Filtered results are flat: a collapsed ancestor must not hide a matching file that has no
    // directory control left to expand it.
    click(cx, "pr-dir-docs");
    settle_tree(cx, &view);
    assert!(cx.debug_bounds("pr-file-7").is_none());
    click(cx, "pr-files-filter");
    cx.simulate_input("pr-files-changed.md");
    paint(cx);
    assert_eq!(row_height(cx, "pr-file-7"), Some(26.0));
    assert!(cx.debug_bounds("pr-dir-docs").is_none());
}

#[gpui::test]
fn files_changed_navigator_pane_motion_keeps_bounds_and_snaps_under_reduced_motion(
    cx: &mut TestAppContext,
) {
    let (view, cx, _runtime) = open_files(cx, ONE_PAGE);

    let width = |cx: &mut gpui::VisualTestContext| {
        cx.debug_bounds("pr-files-navigator").unwrap().size.width
    };
    let full = width(cx);
    assert!(cx.debug_bounds("pr-files-sash").is_some());

    click(cx, "pr-toggle-navigator");
    step_motion(cx, &view, 100);
    frame(cx);
    let mid = width(cx);
    assert!(
        mid > px(0.0) && mid < full,
        "pane should be mid-move, got {mid:?} of {full:?}"
    );
    let pane = cx.debug_bounds("pr-files-navigator").unwrap();
    let diff = cx.debug_bounds("pr-diff-viewport").unwrap();
    assert_eq!(
        pane.left(),
        gpui::px(0.0),
        "the pane stays flush with the left edge"
    );
    assert_eq!(
        pane.right(),
        diff.left(),
        "the diff keeps following the shrinking pane"
    );

    click(cx, "pr-toggle-navigator");
    step_motion(cx, &view, 40);
    frame(cx);
    let reversed = width(cx);
    assert!(
        reversed > mid,
        "reversing must grow from {mid:?}, got {reversed:?}"
    );

    step_motion(cx, &view, 400);
    frame(cx);
    assert_eq!(width(cx), full);
    assert!(cx.debug_bounds("pr-files-sash").is_some());

    // A settled close leaves no pane, sash, filter, or tree hit target behind.
    click(cx, "pr-toggle-navigator");
    step_motion(cx, &view, 400);
    frame(cx);
    assert!(cx.debug_bounds("pr-files-navigator").is_none());
    assert!(cx.debug_bounds("pr-files-sash").is_none());
    assert!(cx.debug_bounds("pr-files-filter").is_none());
    assert!(cx.debug_bounds("pr-dir-src").is_none());

    // Reduced motion snaps: one frame reaches the target with no intermediate width.
    cx.update(|_, cx| {
        ely_core::theme::Theme::update(cx, |theme| theme.reduced_motion = true);
    });
    step_motion(cx, &view, 0);
    frame(cx);
    click(cx, "pr-toggle-navigator");
    step_motion(cx, &view, 1);
    frame(cx);
    assert_eq!(width(cx), full);
    click(cx, "pr-toggle-navigator");
    step_motion(cx, &view, 1);
    frame(cx);
    assert!(cx.debug_bounds("pr-files-navigator").is_none());
}

#[gpui::test]
fn files_changed_stacked_tree_scrolls_inside_its_capped_pane(cx: &mut TestAppContext) {
    // The multi-page fixture has more rows than the stacked pane can show.
    let (view, cx, _runtime) = open_files(cx, FIRST);
    cx.simulate_resize(gpui::size(px(490.), px(640.)));
    paint(cx);

    assert!(cx.debug_bounds("pr-files-sash").is_none());
    let pane = cx.debug_bounds("pr-files-navigator").unwrap();
    let tree = cx.debug_bounds("pr-files-tree").unwrap();
    assert!(
        tree.bottom() <= pane.bottom() + px(0.5),
        "the tree viewport must end inside the capped pane: tree {tree:?}, pane {pane:?}"
    );
    let max = view.read_with(cx, |view, _| view.file_motion.max_offset().y);
    assert!(
        max > px(0.),
        "a capped stacked tree must have its own scroll range: pane {pane:?}, tree {tree:?}",
    );

    // Scrolling the tree moves only the tree, and it can reach the end of the list.
    let focus = view.read_with(cx, |view, _| {
        view.navigator
            .focus
            .get()
            .expect("navigator is rendered")
            .clone()
    });
    cx.update(|window, cx| window.focus(&focus, cx));
    cx.simulate_keystrokes("end");
    paint(cx);
    let offset = view.read_with(cx, |view, _| view.file_motion.offset().y);
    assert!(offset < px(0.), "reaching the last row scrolls the tree");
    assert!(
        -offset >= max - px(8.),
        "the end of the list is reachable: offset {offset:?}, max {max:?}"
    );
    let pane = cx.debug_bounds("pr-files-navigator").unwrap();
    let tree = cx.debug_bounds("pr-files-tree").unwrap();
    assert!(tree.bottom() <= pane.bottom() + px(0.5));
    assert!(tree.top() >= pane.top());
}

#[gpui::test]
fn files_changed_full_page_tree_keeps_row_height_and_scroll_range(cx: &mut TestAppContext) {
    // 30 files overflow the wide pane too; rows must keep their 26px height and the tree must
    // scroll instead of compressing every row to fit.
    let (view, cx, _runtime) = open_files(cx, FIRST);
    let row = cx
        .debug_bounds("pr-file-3")
        .expect("a row on the full page");
    assert_eq!(
        row.size.height,
        px(26.0),
        "rows never compress to fit the viewport"
    );
    let max = view.read_with(cx, |view, _| view.file_motion.max_offset().y);
    assert!(max > px(0.), "a full page needs its own tree scroll range");

    let focus = view.read_with(cx, |view, _| {
        view.navigator
            .focus
            .get()
            .expect("navigator is rendered")
            .clone()
    });
    cx.update(|window, cx| window.focus(&focus, cx));
    cx.simulate_keystrokes("end");
    paint(cx);
    let offset = view.read_with(cx, |view, _| view.file_motion.offset().y);
    assert!(
        -offset >= max - px(8.),
        "the end of the list is reachable: offset {offset:?}, max {max:?}"
    );
    let pane = cx.debug_bounds("pr-files-navigator").unwrap();
    assert!(cx.debug_bounds("pr-diff-viewport").unwrap().left() >= pane.right());
}
