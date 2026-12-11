use super::*;
use crate::data::page_cache::{
    PageOrigin,
    tests::{Fixture, temp, value},
};
use crate::domain::repository::RepositoryLocator;
use crate::network::cancel::CancellationTokenSource;
use crate::network::transport::{MockTransport, json_response};
use crate::storage::cache::{CacheKey, CacheScope, CacheStore};
use rusqlite::Connection;
use std::sync::Arc;

fn pull(number: u64, title: &str) -> serde_json::Value {
    serde_json::json!({
        "id": 9000 + number,
        "number": number,
        "title": title,
        "state": "open",
        "draft": false,
        "merged_at": null,
        "user": {"login": "octo"},
        "head": {"ref": "feature/x"},
        "base": {"ref": "main"},
        "created_at": "2026-11-01T00:00:00Z",
        "updated_at": "2026-11-20T00:00:00Z"
    })
}

fn page_response(
    repository_id: u64,
    pulls: serde_json::Value,
    next: Option<u32>,
) -> crate::network::transport::HttpResponse {
    page_response_with(repository_id, pulls, next, 30)
}

fn page_response_with(
    repository_id: u64,
    pulls: serde_json::Value,
    next: Option<u32>,
    per_page: u32,
) -> crate::network::transport::HttpResponse {
    let mut response = json_response(200, &pulls.to_string());
    if let Some(next) = next {
        response.headers.push((
            "link".into(),
            format!(
                "<https://api.github.com/repositories/{repository_id}/pulls?state=open&per_page={per_page}&page={next}>; rel=\"next\""
            ),
        ));
    }
    response
}

fn page_rows(start: u64, count: u64) -> serde_json::Value {
    serde_json::Value::Array(
        (0..count)
            .map(|offset| pull(start + offset, "Restored row"))
            .collect(),
    )
}

fn identity(name: &str, id: u64) -> RepositoryIdentity {
    RepositoryIdentity {
        id,
        locator: RepositoryLocator::new("octo", name).unwrap(),
    }
}

fn sso_denial() -> crate::network::transport::HttpResponse {
    let mut denial = json_response(403, "{}");
    denial.headers.push((
        "x-github-sso".into(),
        "required; url=https://github.com/orgs/acme/sso".into(),
    ));
    denial
}

fn sso_partial_page(
    repository_id: u64,
    pulls: serde_json::Value,
    next: Option<u32>,
) -> crate::network::transport::HttpResponse {
    let mut response = page_response(repository_id, pulls, next);
    response.headers.push((
        "x-github-sso".into(),
        "partial-results; organizations=acme".into(),
    ));
    response
}

fn fail_retirement_marker(directory: &tempfile::TempDir) -> Connection {
    let connection = Connection::open(directory.path().join("cache.sqlite3")).unwrap();
    connection
        .execute_batch(
            "CREATE TRIGGER fail_denied_list_retirement
             BEFORE UPDATE ON entries
             BEGIN SELECT RAISE(ABORT, 'injected retirement failure'); END;",
        )
        .unwrap();
    connection
}

#[tokio::test]
async fn every_page_actually_read_is_restored_under_its_first_page_generation() {
    let fixture = Fixture::new().await;
    let (_directory, store) = temp();
    let cached = fixture.cached(&store);
    let limits = PullListLimits::default();
    let repository = identity("first", 12);
    let collection = new_collection_generation();
    let initial_requests = fixture.mock.recorded_requests().await.len();
    let rows = [42, 41].map(|number| {
        let mut row = pull(number, "Page one");
        row["node_id"] = serde_json::json!(format!("synthetic-{number}"));
        row["labels"] = serde_json::json!([{"name":"bug","color":"d73a4a"}]);
        row
    });
    fixture
        .mock
        .enqueue(Ok(page_response(12, serde_json::json!(rows), Some(2))))
        .await;
    fixture.enqueue(r#"{"data":{"nodes":[{"id":"synthetic-42","number":42,"comments":{"totalCount":0}},{"id":"synthetic-41","number":41,"comments":{"totalCount":18}}]}}"#).await;
    let first = cached
        .repository_pulls_online(
            &repository,
            PullFilter::Open,
            &limits,
            None,
            Some(collection),
            CancellationToken::default(),
        )
        .await
        .unwrap();
    assert_eq!(first.pulls.len(), 2);
    assert_eq!(first.pulls[0].metadata.comments, Some(0));
    assert_eq!(first.pulls[1].metadata.comments, Some(18));
    assert_eq!(
        first.pulls[0].metadata.labels.as_ref().unwrap()[0]
            .color
            .as_deref(),
        Some("d73a4a")
    );
    let mut later = pull(40, "Only on page two");
    later["node_id"] = serde_json::json!("synthetic-40");
    fixture
        .mock
        .enqueue(Ok(page_response(12, serde_json::json!([later]), None)))
        .await;
    fixture.mock.enqueue(Ok(json_response(503, "{}"))).await;
    let second = cached
        .repository_pulls_online(
            &repository,
            PullFilter::Open,
            &limits,
            first.next.as_ref(),
            Some(collection),
            CancellationToken::default(),
        )
        .await
        .unwrap();
    assert_eq!(second.pulls[0].number, 40);
    assert_eq!(second.pulls[0].metadata.comments, None);
    let requests = fixture.mock.recorded_requests().await;
    assert_eq!(
        requests.len() - initial_requests,
        4,
        "one REST and one GraphQL request per page"
    );
    let projection: serde_json::Value =
        serde_json::from_str(requests[initial_requests + 1].body.as_deref().unwrap()).unwrap();
    assert_eq!(
        projection["variables"]["ids"],
        serde_json::json!(["synthetic-42", "synthetic-41"])
    );
    assert!(
        projection["query"]
            .as_str()
            .unwrap()
            .contains("comments { totalCount }")
    );

    let (restored, generation) = cached
        .repository_pulls_restore(
            &repository,
            PullFilter::Open,
            &limits,
            CancellationToken::default(),
        )
        .await
        .expect("the visited pages are restored");
    assert_eq!(restored.len(), 2);
    assert_eq!(restored[0].pulls, first.pulls);
    assert_eq!(restored[1].pulls, second.pulls);
    assert_eq!(
        fixture.mock.recorded_requests().await.len(),
        requests.len(),
        "restore uses local responses"
    );
    assert!(restored[1].next.is_none());
    assert_eq!(generation, Some(collection));
}

#[tokio::test]
async fn nonconsecutive_visited_pull_pages_reopen_without_page_two() {
    let fixture = Fixture::new().await;
    let (directory, store) = temp();
    let cached = fixture.cached(&store);
    let limits = PullListLimits::default();
    let repository = identity("first", 12);
    let generation = new_collection_generation();
    let cancel = CancellationToken::default();
    let mut first_response = page_response(12, page_rows(40, 1), Some(2));
    first_response
        .headers
        .iter_mut()
        .find(|(name, _)| name == "link")
        .unwrap()
        .1
        .push_str(", <https://api.github.com/repositories/12/pulls?state=open&per_page=30&page=16>; rel=\"last\"");
    fixture.mock.enqueue(Ok(first_response)).await;
    let first = cached
        .repository_pulls_online(
            &repository,
            PullFilter::Open,
            &limits,
            None,
            Some(generation),
            cancel.clone(),
        )
        .await
        .unwrap();
    let last = first.last.unwrap();
    let mut visits = Vec::new();
    for cursor in [last.for_page(3), last] {
        fixture
            .mock
            .enqueue(Ok(page_response(
                12,
                page_rows(u64::from(cursor.page()), 1),
                None,
            )))
            .await;
        let reply = cached
            .repository_pulls_read(
                &repository,
                PullFilter::Open,
                &limits,
                Some(&cursor),
                Some(generation),
                cancel.clone(),
            )
            .await
            .unwrap();
        assert!(reply.persisted);
        visits.push(
            cached
                .accept_pull_visit(
                    &repository,
                    PullFilter::Open,
                    &limits,
                    generation,
                    cursor.page(),
                )
                .unwrap(),
        );
    }
    let executor = crate::network::executor::BackgroundExecutor::new(1);
    let (release, held) = std::sync::mpsc::channel();
    executor.submit_cache_write(move || {
        held.recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        for visit in visits {
            visit();
        }
    });
    let (finished, waited) = std::sync::mpsc::channel();
    let exit = std::thread::spawn(move || {
        crate::network::executor::ExitDrain::wait();
        finished.send(()).unwrap();
    });
    assert!(
        waited
            .recv_timeout(std::time::Duration::from_millis(30))
            .is_err()
    );
    release.send(()).unwrap();
    waited
        .recv_timeout(std::time::Duration::from_secs(5))
        .unwrap();
    exit.join().unwrap();
    // Keep the executor alive through the exit wait, as an outstanding read would.
    drop(executor);
    drop(cached);
    drop(store);
    let store = crate::storage::cache::CacheStore::open(crate::storage::cache::CacheConfig::at(
        directory.path().to_path_buf(),
    ))
    .unwrap();
    let restored = fixture
        .cached(&store)
        .repository_pulls_restore(&repository, PullFilter::Open, &limits, cancel)
        .await
        .unwrap()
        .0;
    assert_eq!(
        restored.iter().map(|page| page.page).collect::<Vec<_>>(),
        [1, 3, 16]
    );
    let requests = fixture.mock.recorded_requests().await;
    assert!(
        requests
            .iter()
            .all(|request| !request.url.ends_with("&page=2"))
    );
}

#[tokio::test]
async fn a_replaced_first_page_does_not_offer_pages_from_the_old_generation() {
    let fixture = Fixture::new().await;
    let (_directory, store) = temp();
    let cached = fixture.cached(&store);
    let limits = PullListLimits::default();
    let repository = identity("first", 12);
    fixture
        .mock
        .enqueue(Ok(page_response(
            12,
            serde_json::json!([pull(42, "Old page one")]),
            Some(2),
        )))
        .await;
    let old_collection = new_collection_generation();
    let old_first = cached
        .repository_pulls_online(
            &repository,
            PullFilter::Open,
            &limits,
            None,
            Some(old_collection),
            CancellationToken::default(),
        )
        .await
        .unwrap();
    fixture
        .mock
        .enqueue(Ok(page_response(
            12,
            serde_json::json!([pull(40, "Old page two")]),
            None,
        )))
        .await;
    cached
        .repository_pulls_online(
            &repository,
            PullFilter::Open,
            &limits,
            old_first.next.as_ref(),
            Some(old_collection),
            CancellationToken::default(),
        )
        .await
        .unwrap();

    // A refresh replaces the first page with a new generation.
    let new_collection = new_collection_generation();
    fixture
        .mock
        .enqueue(Ok(page_response(
            12,
            serde_json::json!([pull(50, "New page one")]),
            Some(2),
        )))
        .await;
    cached
        .repository_pulls_online(
            &repository,
            PullFilter::Open,
            &limits,
            None,
            Some(new_collection),
            CancellationToken::default(),
        )
        .await
        .unwrap();

    // The old continuation is not part of the new generation, so the restored prefix stops at
    // the new first page instead of appending rows from the previous list.
    let (restored, generation) = cached
        .repository_pulls_restore(
            &repository,
            PullFilter::Open,
            &limits,
            CancellationToken::default(),
        )
        .await
        .expect("the current first page is restored");
    assert_eq!(restored.len(), 1);
    assert_eq!(restored[0].pulls[0].number, 50);
    assert_eq!(generation, Some(new_collection));
}

#[tokio::test]
async fn every_partition_of_the_list_is_independent() {
    let fixture = Fixture::new().await;
    let (_directory, store) = temp();
    let cached = fixture.cached(&store);
    let limits = PullListLimits::default();
    let first = identity("first", 12);
    let second = identity("second", 13);
    fixture
        .mock
        .enqueue(Ok(page_response(
            12,
            serde_json::json!([pull(42, "Cached first page")]),
            None,
        )))
        .await;
    cached
        .repository_pulls_online(
            &first,
            PullFilter::Open,
            &limits,
            None,
            None,
            CancellationToken::default(),
        )
        .await
        .unwrap();

    // The other filter, the other numeric repository and another page-size representation are
    // different list identities, not hits for this one.
    for (repository, filter) in [(&second, PullFilter::Open), (&first, PullFilter::Closed)] {
        assert!(matches!(
            cached
                .repository_pulls(
                    PageReadMode::Offline,
                    repository,
                    filter,
                    &limits,
                    None,
                    CancellationToken::default()
                )
                .await
                .unwrap()
                .value,
            PageValue::Miss(_)
        ));
    }
    let other_representation = PullListLimits {
        per_page: 50,
        ..PullListLimits::default()
    };
    assert!(matches!(
        cached
            .repository_pulls(
                PageReadMode::Offline,
                &first,
                PullFilter::Open,
                &other_representation,
                None,
                CancellationToken::default()
            )
            .await
            .unwrap()
            .value,
        PageValue::Miss(_)
    ));

    // A second saved account is a different private partition even for the same query.
    fixture
        .mock
        .enqueue(Ok(json_response(200, r#"{"id":2,"login":"other"}"#)))
        .await;
    fixture
        .service
        .login(crate::auth::token::Pat::from_str(
            "synthetic-second-account",
        ))
        .await
        .unwrap();
    let other = fixture.cached(&store);
    assert!(matches!(
        other
            .repository_pulls(
                PageReadMode::Offline,
                &first,
                PullFilter::Open,
                &limits,
                None,
                CancellationToken::default()
            )
            .await
            .unwrap()
            .value,
        PageValue::Miss(_)
    ));
    assert!(!cached.verify());
}

#[tokio::test]
async fn a_partial_page_stops_the_restored_prefix_and_no_store_invalidates_it() {
    let fixture = Fixture::new().await;
    let (_directory, store) = temp();
    let cached = fixture.cached(&store);
    let limits = PullListLimits::default();
    let repository = identity("first", 12);
    let mut partial = page_response(12, serde_json::json!([pull(9, "Partial page")]), Some(2));
    partial.headers.push((
        "x-github-sso".into(),
        "partial-results; organizations=acme".into(),
    ));
    fixture.mock.enqueue(Ok(partial)).await;
    cached
        .repository_pulls_online(
            &repository,
            PullFilter::Closed,
            &limits,
            None,
            None,
            CancellationToken::default(),
        )
        .await
        .unwrap();
    let (restored, _) = cached
        .repository_pulls_restore(
            &repository,
            PullFilter::Closed,
            &limits,
            CancellationToken::default(),
        )
        .await
        .unwrap();
    assert_eq!(
        restored.len(),
        1,
        "a partial page's continuation is not followed"
    );
    assert_eq!(restored[0].pulls.len(), 1);
    assert!(matches!(
        restored[0].completeness,
        Completeness::Partial { .. }
    ));

    // A no-store answer invalidates the stored representation instead of leaving a replayable
    // snapshot behind.
    let mut no_store = page_response(12, serde_json::json!([pull(8, "No-store page")]), None);
    no_store
        .headers
        .push(("cache-control".into(), "no-store".into()));
    fixture.mock.enqueue(Ok(no_store)).await;
    let reply = cached
        .repository_pulls_read(
            &repository,
            PullFilter::Closed,
            &limits,
            None,
            None,
            CancellationToken::default(),
        )
        .await
        .unwrap();
    assert!(!reply.reusable);
    assert!(!reply.persisted);
    assert_eq!(reply.page.pulls[0].number, 8);
    assert!(
        cached
            .repository_pulls_restore(
                &repository,
                PullFilter::Closed,
                &limits,
                CancellationToken::default()
            )
            .await
            .is_none()
    );
}

#[tokio::test]
async fn prefetched_pages_do_not_take_replay_slots_from_an_explicit_visit() {
    let fixture = Fixture::new().await;
    let (_directory, store) = temp();
    let cached = fixture.cached(&store);
    let repository = identity("first", 12);
    let limits = PullListLimits::default();
    let collection = new_collection_generation();
    let filter = PullFilter::Open;
    let cancel = CancellationToken::default();
    fixture
        .mock
        .enqueue(Ok(page_response(12, page_rows(1, 1), Some(2))))
        .await;
    let first = cached
        .repository_pulls_read(
            &repository,
            filter,
            &limits,
            None,
            Some(collection),
            cancel.clone(),
        )
        .await
        .unwrap();
    let first_cursor = first.page.next.unwrap();
    for number in [2, 3, 4, 16] {
        fixture
            .mock
            .enqueue(Ok(page_response(12, page_rows(u64::from(number), 1), None)))
            .await;
        let cursor = first_cursor.for_page(number);
        let reply = cached
            .repository_pulls_read(
                &repository,
                filter,
                &limits,
                Some(&cursor),
                Some(collection),
                cancel.clone(),
            )
            .await
            .unwrap();
        assert!(reply.persisted);
    }
    // Model a quit after the UI accepts page 16 but before its disk write starts.
    let visit = cached
        .accept_pull_visit(&repository, filter, &limits, collection, 16)
        .unwrap();
    fixture.service.close().await.unwrap();
    tokio::task::spawn_blocking(visit).await.unwrap();
    let reopened = Fixture::new().await;
    let (pages, _) = reopened
        .cached(&store)
        .repository_pulls_restore(&repository, filter, &limits, cancel)
        .await
        .unwrap();
    assert_eq!(
        pages.iter().map(|page| page.page).collect::<Vec<_>>(),
        [1, 16]
    );
}

#[tokio::test]
async fn a_denied_pull_continuation_preserves_the_saved_first_page() {
    let fixture = Fixture::new().await;
    let (_directory, store) = temp();
    let cached = fixture.cached(&store);
    let repository = identity("first", 12);
    let limits = PullListLimits::default();
    let filter = PullFilter::Open;
    let collection = new_collection_generation();
    let cancel = CancellationToken::default();
    fixture
        .mock
        .enqueue(Ok(page_response(12, page_rows(1, 1), Some(2))))
        .await;
    let first = cached
        .repository_pulls_read(
            &repository,
            filter,
            &limits,
            None,
            Some(collection),
            cancel.clone(),
        )
        .await
        .unwrap();
    assert!(
        cached
            .repository_pulls_restore(&repository, filter, &limits, cancel.clone())
            .await
            .is_some()
    );
    fixture.mock.enqueue(Ok(json_response(403, "{}"))).await;
    assert!(
        cached
            .repository_pulls_read(
                &repository,
                filter,
                &limits,
                first.page.next.as_ref(),
                Some(collection),
                cancel.clone()
            )
            .await
            .is_err()
    );
    assert!(
        cached
            .repository_pulls_restore(&repository, filter, &limits, cancel)
            .await
            .is_some()
    );
}

#[tokio::test]
async fn a_transient_refresh_failure_keeps_the_visited_pages_replayable() {
    let fixture = Fixture::new().await;
    let (_directory, store) = temp();
    let cached = fixture.cached(&store);
    let limits = PullListLimits::default();
    let repository = identity("first", 12);
    fixture
        .mock
        .enqueue(Ok(page_response(
            12,
            serde_json::json!([pull(42, "First repo")]),
            Some(2),
        )))
        .await;
    let collection = new_collection_generation();
    let first = cached
        .repository_pulls_online(
            &repository,
            PullFilter::Open,
            &limits,
            None,
            Some(collection),
            CancellationToken::default(),
        )
        .await
        .unwrap();
    fixture
        .mock
        .enqueue(Ok(page_response(
            12,
            serde_json::json!([pull(40, "Second page")]),
            None,
        )))
        .await;
    cached
        .repository_pulls_online(
            &repository,
            PullFilter::Open,
            &limits,
            first.next.as_ref(),
            Some(collection),
            CancellationToken::default(),
        )
        .await
        .unwrap();

    fixture.mock.enqueue(Ok(json_response(503, "{}"))).await;
    assert!(
        cached
            .repository_pulls_online(
                &repository,
                PullFilter::Open,
                &limits,
                None,
                Some(new_collection_generation()),
                CancellationToken::default()
            )
            .await
            .is_err()
    );

    let (restored, generation) = cached
        .repository_pulls_restore(
            &repository,
            PullFilter::Open,
            &limits,
            CancellationToken::default(),
        )
        .await
        .expect("the visited pages survive a failed refresh");
    assert_eq!(restored.len(), 2);
    assert_eq!(restored[1].pulls[0].number, 40);
    assert_eq!(generation, Some(collection));
    let (_, origin, _) = {
        let read = cached
            .repository_pulls(
                PageReadMode::Offline,
                &repository,
                PullFilter::Open,
                &limits,
                None,
                CancellationToken::default(),
            )
            .await
            .unwrap();
        value(read)
    };
    assert_eq!(origin, PageOrigin::HistoricalSnapshot);
}

#[tokio::test]
async fn a_page_that_would_cross_the_row_budget_is_not_restored() {
    let fixture = Fixture::new().await;
    let (_directory, store) = temp();
    let cached = fixture.cached(&store);
    let limits = PullListLimits {
        per_page: 75,
        ..PullListLimits::default()
    };
    let repository = identity("first", 12);
    let collection = new_collection_generation();
    // Three legal pages of 75 rows each = 225 rows; the restore budget is 200.
    let mut next = None;
    for (page, first) in [(1u32, 100u64), (2, 200), (3, 300)] {
        fixture
            .mock
            .enqueue(Ok(page_response_with(
                12,
                page_rows(first, 75),
                (page < 3).then_some(page + 1),
                limits.per_page,
            )))
            .await;
        let response = cached
            .repository_pulls_online(
                &repository,
                PullFilter::Open,
                &limits,
                next.as_ref(),
                Some(collection),
                CancellationToken::default(),
            )
            .await
            .unwrap();
        next = response.next;
    }

    let (restored, generation) = cached
        .repository_pulls_restore(
            &repository,
            PullFilter::Open,
            &limits,
            CancellationToken::default(),
        )
        .await
        .expect("the visited prefix is restored");
    assert_eq!(generation, Some(collection));
    assert_eq!(restored.len(), 2, "150 rows are inside the 200-row budget");
    assert_eq!(
        restored.iter().map(|page| page.pulls.len()).sum::<usize>(),
        150
    );
    assert_eq!(restored[0].pulls[0].number, 100);
    assert_eq!(restored[1].pulls[0].number, 200);
    // The page that would have crossed the budget is not restored, and the last restored page
    // still carries its real continuation marker: the prefix is honestly partial.
    assert!(restored[1].next.is_some());
    assert!(
        restored
            .iter()
            .all(|page| page.pulls.iter().all(|row| row.number < 300))
    );
}

#[tokio::test]
async fn a_confirmed_sso_denial_on_a_pull_continuation_forgets_only_that_saved_list() {
    let fixture = Fixture::new().await;
    let (_directory, store) = temp();
    let cached = fixture.cached(&store);
    let limits = PullListLimits::default();
    let denied = identity("first", 12);
    let other = identity("second", 13);
    let collection = new_collection_generation();
    let cancel = CancellationToken::default();

    let mut firsts = Vec::new();
    for (repository, number) in [(&denied, 40), (&other, 70)] {
        fixture
            .mock
            .enqueue(Ok(page_response(
                repository.id(),
                page_rows(number, 1),
                Some(2),
            )))
            .await;
        firsts.push(
            cached
                .repository_pulls_online(
                    repository,
                    PullFilter::Open,
                    &limits,
                    None,
                    Some(collection),
                    cancel.clone(),
                )
                .await
                .unwrap(),
        );
    }

    // An unqualified 403/404 and a transient 5xx are not evidence that access was lost.
    for response in [
        json_response(403, "{}"),
        json_response(404, "{}"),
        json_response(503, "{}"),
    ] {
        fixture.mock.enqueue(Ok(response)).await;
        assert!(
            cached
                .repository_pulls_online(
                    &denied,
                    PullFilter::Open,
                    &limits,
                    firsts[0].next.as_ref(),
                    Some(collection),
                    cancel.clone(),
                )
                .await
                .is_err()
        );
        assert!(
            cached
                .repository_pulls_restore(&denied, PullFilter::Open, &limits, cancel.clone())
                .await
                .is_some(),
            "a non-SSO failure must keep the saved list"
        );
    }

    fixture.mock.enqueue(Ok(sso_denial())).await;
    assert!(
        cached
            .repository_pulls_online(
                &denied,
                PullFilter::Open,
                &limits,
                firsts[0].next.as_ref(),
                Some(collection),
                cancel.clone(),
            )
            .await
            .is_err()
    );
    let requests = fixture.mock.recorded_requests().await.len();
    assert!(
        cached
            .repository_pulls_restore(&denied, PullFilter::Open, &limits, cancel.clone())
            .await
            .is_none(),
        "an explicit SSO denial must retire the saved first page"
    );
    assert_eq!(
        fixture.mock.recorded_requests().await.len(),
        requests,
        "restore must not issue a speculative request"
    );
    assert!(
        cached
            .repository_pulls_restore(&other, PullFilter::Open, &limits, cancel)
            .await
            .is_some(),
        "another repository's saved list is unaffected"
    );
}

#[tokio::test]
async fn a_confirmed_sso_denial_on_a_pull_reread_forgets_the_previous_first_page() {
    let fixture = Fixture::new().await;
    let (_directory, store) = temp();
    let cached = fixture.cached(&store);
    let limits = PullListLimits::default();
    let repository = identity("first", 12);
    let cancel = CancellationToken::default();
    fixture
        .mock
        .enqueue(Ok(page_response(12, page_rows(40, 1), Some(2))))
        .await;
    cached
        .repository_pulls_online(
            &repository,
            PullFilter::Open,
            &limits,
            None,
            Some(new_collection_generation()),
            cancel.clone(),
        )
        .await
        .unwrap();
    assert!(
        cached
            .repository_pulls_restore(&repository, PullFilter::Open, &limits, cancel.clone())
            .await
            .is_some()
    );

    fixture.mock.enqueue(Ok(sso_denial())).await;
    assert!(
        cached
            .repository_pulls_online(
                &repository,
                PullFilter::Open,
                &limits,
                None,
                Some(new_collection_generation()),
                cancel.clone(),
            )
            .await
            .is_err()
    );
    assert!(
        cached
            .repository_pulls_restore(&repository, PullFilter::Open, &limits, cancel)
            .await
            .is_none(),
        "the skipped replacement must not leave the older first page replayable"
    );
}

#[tokio::test]
async fn a_denial_cleanup_captured_before_a_replacement_keeps_the_newer_first_page() {
    let fixture = Fixture::new().await;
    let (_directory, store) = temp();
    let cached = fixture.cached(&store);
    let limits = PullListLimits::default();
    let repository = identity("first", 12);
    let filter = PullFilter::Open;
    let cancel = CancellationToken::default();
    fixture
        .mock
        .enqueue(Ok(page_response(12, page_rows(40, 1), Some(2))))
        .await;
    cached
        .repository_pulls_online(
            &repository,
            filter,
            &limits,
            None,
            Some(new_collection_generation()),
            cancel.clone(),
        )
        .await
        .unwrap();

    // This is the state captured before the denied network read.
    let denied = cached
        .list_first_page_entries(
            repository.id(),
            "repository-pulls",
            pull_first_parameters(&repository, filter, &limits),
            None,
        )
        .await;
    assert_eq!(denied.len(), 1);

    // A replacement publishes before the delayed cleanup is applied.
    let replacement = new_collection_generation();
    fixture
        .mock
        .enqueue(Ok(page_response(12, page_rows(50, 1), None)))
        .await;
    cached
        .repository_pulls_online(
            &repository,
            filter,
            &limits,
            None,
            Some(replacement),
            cancel.clone(),
        )
        .await
        .unwrap();

    cached.forget_denied_list(denied).await.unwrap();
    let (restored, generation) = cached
        .repository_pulls_restore(&repository, filter, &limits, cancel)
        .await
        .expect("the newer replacement survives the stale denial cleanup");
    assert_eq!(generation, Some(replacement));
    assert_eq!(restored[0].pulls[0].number, 50);
}

#[tokio::test]
async fn a_denied_complete_continuation_retires_an_older_partial_first_page() {
    let fixture = Fixture::new().await;
    let (_directory, store) = temp();
    let cached = fixture.cached(&store);
    let limits = PullListLimits::default();
    let repository = identity("first", 12);
    let filter = PullFilter::Open;
    let cancel = CancellationToken::default();

    // An older partial first page stays in its own slot.
    fixture
        .mock
        .enqueue(Ok(sso_partial_page(12, page_rows(40, 1), Some(2))))
        .await;
    cached
        .repository_pulls_online(
            &repository,
            filter,
            &limits,
            None,
            Some(new_collection_generation()),
            cancel.clone(),
        )
        .await
        .unwrap();

    // A complete refresh replaces what the reader sees, but not the partial slot.
    let complete_generation = new_collection_generation();
    fixture
        .mock
        .enqueue(Ok(page_response(12, page_rows(50, 1), Some(2))))
        .await;
    let complete = cached
        .repository_pulls_online(
            &repository,
            filter,
            &limits,
            None,
            Some(complete_generation),
            cancel.clone(),
        )
        .await
        .unwrap();

    fixture.mock.enqueue(Ok(sso_denial())).await;
    assert!(
        cached
            .repository_pulls_online(
                &repository,
                filter,
                &limits,
                complete.next.as_ref(),
                Some(complete_generation),
                cancel.clone(),
            )
            .await
            .is_err()
    );
    assert!(
        cached
            .repository_pulls_restore(&repository, filter, &limits, cancel)
            .await
            .is_none(),
        "restore must not fall back to the older partial first page"
    );
}

/// Wraps the mock so a prefetch can be cancelled when its refusal arrives: the cache layer
/// must still retire the denied rows although the caller has abandoned the read.
struct CancelOnRefusal {
    mock: Arc<MockTransport>,
    source: std::sync::Mutex<Option<CancellationTokenSource>>,
}

impl CancelOnRefusal {
    /// Uses the production classifier, so the fixture really is an explicit SSO refusal.
    fn cancel_on_refusal(&self, response: &crate::network::transport::HttpResponse) {
        use crate::domain::error::GitHubError;
        let refusal = matches!(
            crate::github::error::classify_status(response),
            Some(GitHubError::SsoRequired { .. })
        );
        if refusal && let Some(source) = self.source.lock().unwrap().take() {
            source.cancel();
        }
    }
}

/// Sends a `no-store` SSO refusal while cancelling the caller, and (optionally) supersedes the
/// continuation write ticket so the invalidation itself cannot commit.
struct NoStoreCancelOnRefusal {
    mock: Arc<MockTransport>,
    source: std::sync::Mutex<Option<CancellationTokenSource>>,
    supersede: std::sync::Mutex<Option<(CacheStore, CacheScope, CacheKey)>>,
}

impl crate::network::transport::Transport for NoStoreCancelOnRefusal {
    fn execute<'a>(
        &'a self,
        request: crate::network::transport::HttpRequest,
        cancel: CancellationToken,
    ) -> std::pin::Pin<
        Box<
            dyn Future<
                    Output = Result<
                        crate::network::transport::HttpResponse,
                        crate::network::transport::TransportError,
                    >,
                > + Send
                + 'a,
        >,
    > {
        Box::pin(async move {
            let mut response = self.mock.execute(request, cancel).await?;
            // Only the armed (queued refusal) response is no-store; the seeded first page
            // must stay storable so the restore assertion can prove retirement ran.
            if let Some(source) = self.source.lock().unwrap().take() {
                response
                    .headers
                    .push(("cache-control".into(), "no-store".into()));
                source.cancel();
            }
            if let Some((store, scope, key)) = self.supersede.lock().unwrap().take() {
                // A newer request now owns the slot, so this reply cannot invalidate it.
                let _ = store.begin_write(&scope, &key);
            }
            Ok(response)
        })
    }

    fn execute_bounded<'a>(
        &'a self,
        request: crate::network::transport::HttpRequest,
        cancel: CancellationToken,
        max_body_bytes: usize,
    ) -> std::pin::Pin<
        Box<
            dyn Future<
                    Output = Result<
                        crate::network::transport::HttpResponse,
                        crate::network::transport::TransportError,
                    >,
                > + Send
                + 'a,
        >,
    > {
        Box::pin(async move {
            let mut response = self
                .mock
                .execute_bounded(request, cancel, max_body_bytes)
                .await?;
            if let Some(source) = self.source.lock().unwrap().take() {
                response
                    .headers
                    .push(("cache-control".into(), "no-store".into()));
                source.cancel();
            }
            if let Some((store, scope, key)) = self.supersede.lock().unwrap().take() {
                // The replacement request must own this slot for the superseded case.
                assert!(store.begin_write(&scope, &key).is_ok());
            }
            Ok(response)
        })
    }
}

impl crate::network::transport::Transport for CancelOnRefusal {
    fn execute<'a>(
        &'a self,
        request: crate::network::transport::HttpRequest,
        cancel: CancellationToken,
    ) -> std::pin::Pin<
        Box<
            dyn Future<
                    Output = Result<
                        crate::network::transport::HttpResponse,
                        crate::network::transport::TransportError,
                    >,
                > + Send
                + 'a,
        >,
    > {
        Box::pin(async move {
            let response = self.mock.execute(request, cancel).await?;
            self.cancel_on_refusal(&response);
            Ok(response)
        })
    }

    fn execute_bounded<'a>(
        &'a self,
        request: crate::network::transport::HttpRequest,
        cancel: CancellationToken,
        max_body_bytes: usize,
    ) -> std::pin::Pin<
        Box<
            dyn Future<
                    Output = Result<
                        crate::network::transport::HttpResponse,
                        crate::network::transport::TransportError,
                    >,
                > + Send
                + 'a,
        >,
    > {
        Box::pin(async move {
            let response = self
                .mock
                .execute_bounded(request, cancel, max_body_bytes)
                .await?;
            self.cancel_on_refusal(&response);
            Ok(response)
        })
    }
}

#[tokio::test]
async fn a_cancelled_pull_prefetch_still_retires_the_denied_list() {
    use crate::auth::{memory::InMemoryCredentialStore, token::Pat};
    use crate::data::AccountService;
    use crate::github::client::GitHubConfig;
    use crate::network::executor::BackgroundExecutor;

    let mock = Arc::new(MockTransport::new());
    mock.enqueue(Ok(json_response(200, r#"{"id":1,"login":"octo"}"#)))
        .await;
    let executor = Arc::new(BackgroundExecutor::new(4));
    let transport = Arc::new(CancelOnRefusal {
        mock: mock.clone(),
        source: std::sync::Mutex::new(None),
    });
    let service = AccountService::new(
        Arc::new(InMemoryCredentialStore::new()),
        Arc::new(crate::github::client::GitHubClient::new(
            GitHubConfig::default(),
            transport.clone(),
        )),
        executor.clone(),
    );
    service
        .login(Pat::from_str("synthetic-cancelled-sso"))
        .await
        .unwrap();
    let (_directory, store) = temp();
    let cached = Fixture::cached_for(&service, &store);
    let limits = PullListLimits::default();
    let repository = identity("first", 12);
    let generation = new_collection_generation();
    mock.enqueue(Ok(page_response(12, page_rows(40, 1), Some(2))))
        .await;
    let first = cached
        .repository_pulls_online(
            &repository,
            PullFilter::Open,
            &limits,
            None,
            Some(generation),
            CancellationToken::default(),
        )
        .await
        .unwrap();

    let (cancel, source) = CancellationToken::new();
    *transport.source.lock().unwrap() = Some(source);
    mock.enqueue(Ok(sso_denial())).await;
    assert!(
        matches!(
            cached
                .repository_pulls_online(
                    &repository,
                    PullFilter::Open,
                    &limits,
                    first.next.as_ref(),
                    Some(generation),
                    cancel.clone(),
                )
                .await,
            Err(PageCacheError::Context(GitHubError::Cancelled))
        ),
        "the caller keeps its cancellation result"
    );
    assert!(
        cancel.is_cancelled(),
        "the refusal must have cancelled the token"
    );
    assert!(
        cached
            .repository_pulls_restore(
                &repository,
                PullFilter::Open,
                &limits,
                CancellationToken::default()
            )
            .await
            .is_none(),
        "the refusal must retire the list even when the prefetch was cancelled"
    );
}

async fn no_store_refusal_case(supersede: bool) {
    use crate::auth::{memory::InMemoryCredentialStore, token::Pat};
    use crate::data::AccountService;
    use crate::github::client::GitHubConfig;
    use crate::network::executor::BackgroundExecutor;

    let mock = Arc::new(MockTransport::new());
    mock.enqueue(Ok(json_response(200, r#"{"id":1,"login":"octo"}"#)))
        .await;
    let executor = Arc::new(BackgroundExecutor::new(4));
    let transport = Arc::new(NoStoreCancelOnRefusal {
        mock: mock.clone(),
        source: std::sync::Mutex::new(None),
        supersede: std::sync::Mutex::new(None),
    });
    let service = AccountService::new(
        Arc::new(InMemoryCredentialStore::new()),
        Arc::new(crate::github::client::GitHubClient::new(
            GitHubConfig::default(),
            transport.clone(),
        )),
        executor.clone(),
    );
    service
        .login(Pat::from_str("synthetic-no-store-sso"))
        .await
        .unwrap();
    let (_directory, store) = temp();
    let cached = Fixture::cached_for(&service, &store);
    let limits = PullListLimits::default();
    let repository = identity("first", 12);
    let generation = new_collection_generation();
    mock.enqueue(Ok(page_response(12, page_rows(40, 1), Some(2))))
        .await;
    let first = cached
        .repository_pulls_online(
            &repository,
            PullFilter::Open,
            &limits,
            None,
            Some(generation),
            CancellationToken::default(),
        )
        .await
        .unwrap();

    // Also seed the continuation page, so the case can read its slot directly and prove that
    // the no-store invalidation itself ran (the ordinary cancellation branch would retire the
    // first page regardless).
    mock.enqueue(Ok(page_response(12, page_rows(41, 1), None)))
        .await;
    cached
        .repository_pulls_online(
            &repository,
            PullFilter::Open,
            &limits,
            first.next.as_ref(),
            Some(generation),
            CancellationToken::default(),
        )
        .await
        .unwrap();

    assert!(
        cached
            .repository_pulls_restore(
                &repository,
                PullFilter::Open,
                &limits,
                CancellationToken::default()
            )
            .await
            .is_some(),
        "the seeded first page must be restorable before the refusal"
    );
    let continuation = cached
        .key(
            Some(repository.id()),
            "repository-pulls-page",
            pull_page_parameters(
                &repository,
                PullFilter::Open,
                &limits,
                first.next.as_ref().unwrap(),
                generation,
            ),
            false,
        )
        .unwrap();
    assert!(
        store
            .entry_revision(cached.scope(), &continuation)
            .unwrap()
            .is_some(),
        "the continuation page must be stored before the refusal"
    );

    if supersede {
        // Reserve the continuation slot so the denial's own invalidation cannot commit.
        let key = cached
            .key(
                Some(repository.id()),
                "repository-pulls-page",
                pull_page_parameters(
                    &repository,
                    PullFilter::Open,
                    &limits,
                    first.next.as_ref().unwrap(),
                    generation,
                ),
                false,
            )
            .unwrap();
        let _ = store.begin_write(cached.scope(), &key);
        *transport.supersede.lock().unwrap() = Some((store.clone(), cached.scope().clone(), key));
    }

    let (cancel, source) = CancellationToken::new();
    *transport.source.lock().unwrap() = Some(source);
    mock.enqueue(Ok(sso_denial())).await;
    assert!(
        matches!(
            cached
                .repository_pulls_online(
                    &repository,
                    PullFilter::Open,
                    &limits,
                    first.next.as_ref(),
                    Some(generation),
                    cancel.clone(),
                )
                .await,
            Err(PageCacheError::Context(GitHubError::Cancelled))
        ),
        "the caller keeps its cancellation result"
    );
    assert!(cancel.is_cancelled());
    let requests = mock.recorded_requests().await.len();
    assert!(
        cached
            .repository_pulls_restore(
                &repository,
                PullFilter::Open,
                &limits,
                CancellationToken::default()
            )
            .await
            .is_none(),
        "a no-store refusal must retire the list even when cancelled"
    );
    assert_eq!(mock.recorded_requests().await.len(), requests);
    let superseded = store
        .entry_revision(cached.scope(), &continuation)
        .unwrap()
        .is_some();
    // `begin_write` only updates the reservation, so the superseded case checks that the
    // seeded continuation entry survives a newer reservation instead of being deleted by the
    // older denial's invalidation.
    assert_eq!(
        superseded, supersede,
        "the current ticket invalidates the continuation; a newer reservation preserves it"
    );
}

#[tokio::test]
async fn a_failed_pull_retirement_preserves_the_sso_access_denial() {
    let fixture = Fixture::new().await;
    let (directory, store) = temp();
    let cached = fixture.cached(&store);
    let limits = PullListLimits::default();
    let repository = identity("first", 12);
    let filter = PullFilter::Open;
    let cancel = CancellationToken::default();
    fixture
        .mock
        .enqueue(Ok(page_response(12, page_rows(40, 1), None)))
        .await;
    cached
        .repository_pulls_online(
            &repository,
            filter,
            &limits,
            None,
            Some(new_collection_generation()),
            cancel.clone(),
        )
        .await
        .unwrap();
    let _failure = fail_retirement_marker(&directory);
    fixture.mock.enqueue(Ok(sso_denial())).await;

    let result = cached
        .repository_pulls_online(
            &repository,
            filter,
            &limits,
            None,
            Some(new_collection_generation()),
            cancel,
        )
        .await;

    assert!(matches!(
        result,
        Err(PageCacheError::Read(RepositoryError::GitHub(
            GitHubError::SsoRequired { .. }
        )))
    ));
}

#[tokio::test]
async fn a_cancelled_no_store_pull_refusal_still_retires_the_list() {
    no_store_refusal_case(false).await;
}

#[tokio::test]
async fn a_cancelled_no_store_pull_refusal_with_a_superseded_ticket_still_retires_the_list() {
    no_store_refusal_case(true).await;
}
