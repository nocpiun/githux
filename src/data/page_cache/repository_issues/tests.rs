use super::*;
use crate::data::page_cache::{
    PageOrigin, new_collection_generation,
    tests::{Fixture, temp, value},
};
use crate::domain::repository::RepositoryLocator;
use crate::network::transport::json_response;
use rusqlite::Connection;
use serde_json::json;

fn repository(id: u64, name: &str) -> RepositoryIdentity {
    RepositoryIdentity {
        id,
        locator: RepositoryLocator::new("octo", name).unwrap(),
    }
}

fn issue_page(number: u64, next: Option<&str>) -> String {
    issue_page_for(12, number, next)
}

fn issue_page_for(repository_id: u64, number: u64, next: Option<&str>) -> String {
    json!({"data":{"repository":{"fullDatabaseId":repository_id.to_string(),"issues":{
        "nodes":[{"number":number,"title":format!("Issue {number}"),"state":"OPEN","updatedAt":"2026-11-01T12:00:00Z"}],
        "pageInfo":{"hasNextPage":next.is_some(),"endCursor":next},"totalCount":2
    }}}}).to_string()
}

fn sso_denial() -> crate::network::transport::HttpResponse {
    let mut denial = json_response(403, "{}");
    denial.headers.push((
        "x-github-sso".into(),
        "required; url=https://github.com/orgs/acme/sso".into(),
    ));
    denial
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
async fn repository_issue_cache_restores_visited_pages_under_their_filter_and_generation() {
    let fixture = Fixture::new().await;
    let (directory, store) = temp();
    let cached = fixture.cached(&store);
    let first = repository(12, "first");
    let second = repository(13, "second");
    let cancel = CancellationToken::default();
    let filter = IssueFilter::Open;
    let generation = new_collection_generation();
    let mut response =
        serde_json::from_str::<serde_json::Value>(&issue_page(42, Some("page:2"))).unwrap();
    response["data"]["repository"]["issues"]["nodes"][0]["issueType"] =
        json!({"name":"Feature", "color":"BLUE"});
    fixture.enqueue(&response.to_string()).await;
    let first_page = cached
        .repository_issues_online(&first, filter, None, generation, None, cancel.clone())
        .await
        .unwrap();
    fixture.enqueue(&issue_page(29, Some("page:3"))).await;
    cached
        .repository_issues_online(
            &first,
            filter,
            first_page.next.as_ref(),
            generation,
            first_page.total_count,
            cancel.clone(),
        )
        .await
        .unwrap();
    fixture.mock.enqueue(Ok(json_response(503, "{}"))).await;
    assert!(
        cached
            .repository_issues_online(
                &first,
                filter,
                None,
                new_collection_generation(),
                None,
                cancel.clone()
            )
            .await
            .is_err()
    );
    drop(cached);
    drop(store);
    let store = crate::storage::cache::CacheStore::open(crate::storage::cache::CacheConfig::at(
        directory.path().to_path_buf(),
    ))
    .unwrap();
    let cached = fixture.cached(&store);
    let (offline, _) = cached
        .repository_issues_restore(&first, filter, cancel.clone())
        .await
        .unwrap();
    assert_eq!(
        offline
            .iter()
            .map(|page| page.rows[0].number)
            .collect::<Vec<_>>(),
        [42, 29]
    );
    assert_eq!(offline[0].rows[0].issue_type, first_page.rows[0].issue_type);
    let issue_type = offline[0].rows[0].issue_type.as_ref().unwrap();
    assert_eq!(issue_type.name, "Feature");
    assert_eq!(issue_type.color, Some("0969da"));
    assert_eq!(offline[1].rows[0].issue_type, None);
    assert!(offline[1].next.is_some());
    for (repository, filter) in [(&second, filter), (&first, IssueFilter::Closed)] {
        assert!(
            cached
                .repository_issues_restore(repository, filter, cancel.clone())
                .await
                .is_none()
        );
    }
    // A fresh first page can reuse the same cursor text, but cannot reuse an older generation.
    fixture.enqueue(&issue_page(48, Some("page:2"))).await;
    cached
        .repository_issues_online(
            &first,
            filter,
            None,
            new_collection_generation(),
            None,
            cancel.clone(),
        )
        .await
        .unwrap();
    let (offline, _) = cached
        .repository_issues_restore(&first, filter, cancel.clone())
        .await
        .unwrap();
    assert_eq!(offline.len(), 1);
    assert_eq!(offline[0].rows[0].number, 48);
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
    assert!(
        fixture
            .cached(&store)
            .repository_issues_restore(&first, filter, cancel)
            .await
            .is_none()
    );
    assert!(!cached.verify());
}

#[tokio::test]
async fn an_issue_continuation_with_a_different_count_cannot_join_the_cached_first_page() {
    let fixture = Fixture::new().await;
    let (_directory, store) = temp();
    let cached = fixture.cached(&store);
    let repo = repository(12, "first");
    let generation = new_collection_generation();
    let filter = IssueFilter::Open;
    let cancel = CancellationToken::default();
    fixture.enqueue(&issue_page(42, Some("page:2"))).await;
    let first = cached
        .repository_issues_online(&repo, filter, None, generation, None, cancel.clone())
        .await
        .unwrap();
    let cursor = first.next.as_ref().unwrap();
    let mut changed = serde_json::from_str::<serde_json::Value>(&issue_page(29, None)).unwrap();
    changed["data"]["repository"]["issues"]["totalCount"] = json!(3);
    fixture.enqueue(&changed.to_string()).await;
    assert!(matches!(
        cached
            .repository_issues_online(
                &repo,
                filter,
                Some(cursor),
                generation,
                first.total_count,
                cancel.clone()
            )
            .await,
        Err(PageCacheError::Read(RepositoryError::InvalidInput {
            field: "changed issue count"
        }))
    ));
    assert!(
        cached
            .repository_issues_cached_page(&repo, filter, cursor, generation, None, cancel.clone())
            .await
            .unwrap()
            .is_none()
    );
    // Mimic an older build that stored the drifting count before the guard existed.
    fixture.enqueue(&changed.to_string()).await;
    cached
        .repository_issues_online(
            &repo,
            filter,
            Some(cursor),
            generation,
            None,
            cancel.clone(),
        )
        .await
        .unwrap();
    let (pages, _) = cached
        .repository_issues_restore(&repo, filter, cancel)
        .await
        .unwrap();
    assert_eq!(pages.len(), 1);
}

#[tokio::test]
async fn a_no_store_issue_page_is_transient_and_a_denied_continuation_preserves_the_first_page() {
    let fixture = Fixture::new().await;
    let (_directory, store) = temp();
    let cached = fixture.cached(&store);
    let repo = repository(12, "first");
    let filter = IssueFilter::Open;
    let generation = new_collection_generation();
    let cancel = CancellationToken::default();
    fixture.enqueue(&issue_page(42, Some("page:2"))).await;
    let first = cached
        .repository_issues_online(&repo, filter, None, generation, None, cancel.clone())
        .await
        .unwrap();
    let cursor = first.next.as_ref();
    let mut reply = json_response(200, &issue_page(29, None));
    reply
        .headers
        .push(("cache-control".into(), "no-store".into()));
    fixture.mock.enqueue(Ok(reply)).await;
    let second = cached
        .repository_issues_online(
            &repo,
            filter,
            cursor,
            generation,
            first.total_count,
            cancel.clone(),
        )
        .await
        .unwrap();
    assert!(!second.reusable);
    assert!(
        cached
            .repository_issues_cached_page(
                &repo,
                filter,
                cursor.unwrap(),
                generation,
                first.total_count,
                cancel.clone()
            )
            .await
            .unwrap()
            .is_none()
    );
    fixture.mock.enqueue(Ok(json_response(403, "{}"))).await;
    assert!(
        cached
            .repository_issues_online(
                &repo,
                filter,
                cursor,
                generation,
                first.total_count,
                cancel.clone()
            )
            .await
            .is_err()
    );
    assert!(
        cached
            .repository_issues_restore(&repo, filter, cancel)
            .await
            .is_some()
    );
}

#[tokio::test]
async fn sparse_issue_tail_replays_from_disk_without_fetching_the_skipped_pages() {
    let fixture = Fixture::new().await;
    let (directory, store) = temp();
    let cached = fixture.cached(&store);
    let repository = repository(12, "first");
    let filter = IssueFilter::Open;
    let cancel = CancellationToken::default();
    let generation = new_collection_generation();
    let response = |numbers: std::ops::RangeInclusive<u64>, page_info| {
        let nodes: Vec<_> = numbers
            .rev()
            .map(|number| {
                json!({
                    "number": number, "title": format!("Issue {number}"), "state": "OPEN"
                })
            })
            .collect();
        json!({"data":{"repository":{"fullDatabaseId":"12","issues":{
            "nodes": nodes, "pageInfo": page_info, "totalCount": 142
        }}}})
        .to_string()
    };
    fixture
        .enqueue(&response(
            113..=142,
            json!({"hasNextPage":true,"endCursor":"alpha"}),
        ))
        .await;
    let first = cached
        .repository_issues_online(&repository, filter, None, generation, None, cancel.clone())
        .await
        .unwrap();
    let tail = first.tail.as_ref().unwrap();
    assert_eq!(tail.page(), 5);
    fixture
        .enqueue(&response(
            1..=22,
            json!({"hasPreviousPage":true,"startCursor":"omega"}),
        ))
        .await;
    cached
        .repository_issues_online(
            &repository,
            filter,
            Some(tail),
            generation,
            first.total_count,
            cancel.clone(),
        )
        .await
        .unwrap();
    drop(cached);
    drop(store);

    let requests = fixture.mock.recorded_requests().await.len();
    let store = crate::storage::cache::CacheStore::open(crate::storage::cache::CacheConfig::at(
        directory.path().to_path_buf(),
    ))
    .unwrap();
    let cached = fixture.cached(&store);
    let (prefix, restored) = cached
        .repository_issues_restore(&repository, filter, cancel.clone())
        .await
        .unwrap();
    assert_eq!(prefix.len(), 1);
    let tail = cached
        .repository_issues_cached_page(
            &repository,
            filter,
            prefix[0].tail.as_ref().unwrap(),
            restored.unwrap(),
            prefix[0].total_count,
            cancel,
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(tail.rows.len(), 22);
    assert_eq!(tail.rows[0].number, 22);
    assert_eq!(tail.previous.unwrap().page(), 4);
    assert_eq!(fixture.mock.recorded_requests().await.len(), requests);
}

#[tokio::test]
async fn repository_issue_cache_replays_the_previous_graphql_projection() {
    let fixture = Fixture::new().await;
    let (_temp, store) = temp();
    let cached = fixture.cached(&store);
    let repository = repository(12, "first");
    let cancel = CancellationToken::default();
    let initial_requests = fixture.mock.recorded_requests().await.len();
    fixture.enqueue(&issue_page(42, None)).await;
    cached
        .read(
            PageReadMode::Online,
            Some(repository.id()),
            "repository-issues",
            json!(["octo", "first", "open"]),
            cancel.clone(),
            |session| {
                let request_cancel = cancel.clone();
                let repository = &repository;
                async move {
                    session
                        .replay_previous_repository_issues(
                            repository,
                            IssueFilter::Open,
                            None,
                            request_cancel,
                        )
                        .await
                }
            },
            |_| crate::domain::cache::CacheCompleteness::Complete,
            None,
        )
        .await
        .unwrap();
    let (pages, _) = cached
        .repository_issues_restore(&repository, IssueFilter::Open, cancel)
        .await
        .unwrap();
    let item = &pages[0].rows[0];
    assert_eq!(item.number, 42);
    assert_eq!(item.metadata, Default::default());
    assert_eq!(item.issue_type, None);
    assert_eq!(
        fixture.mock.recorded_requests().await.len() - initial_requests,
        1
    );
}

#[tokio::test]
async fn repository_issue_cache_replays_an_active_snapshot_from_before_issue_types() {
    let fixture = Fixture::new().await;
    let (_temp, store) = temp();
    let cached = fixture.cached(&store);
    let repository = repository(12, "first");
    let filter = IssueFilter::Active;
    let cancel = CancellationToken::default();
    let initial_requests = fixture.mock.recorded_requests().await.len();
    fixture
        .enqueue(
            r#"{"data":{"repository":{"fullDatabaseId":"12"},"activeIssues":{
        "issueCount":1,"pageInfo":{"hasNextPage":false,"endCursor":null},
        "nodes":[{"number":42,"title":"Active snapshot","state":"OPEN",
            "status":{"id":"IS_1","name":"Todo","category":{"key":"planned"}}}]
    }}}"#,
        )
        .await;
    let request_cancel = cancel.clone();
    let identity = &repository;
    cached
        .read(
            PageReadMode::Online,
            Some(repository.id()),
            "repository-issues",
            json!(["octo", "first", "active"]),
            cancel.clone(),
            |session| async move {
                session
                    .replay_previous_repository_issues(identity, filter, None, request_cancel)
                    .await
            },
            |_| crate::domain::cache::CacheCompleteness::Complete,
            None,
        )
        .await
        .unwrap();
    let (pages, _) = cached
        .repository_issues_restore(&repository, filter, cancel)
        .await
        .unwrap();
    let row = &pages[0].rows[0];
    assert_eq!(row.number, 42);
    assert_eq!(row.status.as_ref().unwrap().name, "Todo");
    assert_eq!(row.issue_type, None);
    let requests = fixture.mock.recorded_requests().await;
    assert_eq!(requests.len() - initial_requests, 1);
    assert!(
        !requests
            .last()
            .unwrap()
            .body
            .as_deref()
            .unwrap()
            .contains("issueType")
    );
}

#[tokio::test]
async fn repository_issue_cache_can_replay_a_legacy_rest_snapshot() {
    let fixture = Fixture::new().await;
    let (_temp, store) = temp();
    let cached = fixture.cached(&store);
    let first = repository(12, "first");
    fixture
        .enqueue(
            r#"[
        {"number":42,"title":"Old snapshot","state":"open","updated_at":"2026-11-01T12:00:00Z"},
        {"number":41,"title":"Typed snapshot","state":"open","updated_at":"2026-11-01T12:00:00Z",
         "type":{"name":"Bug","color":"red"}}
    ]"#,
        )
        .await;
    let cancel = CancellationToken::default();
    let request_cancel = cancel.clone();
    let repository = &first;
    let (_, origin, _) = value(
        cached
            .read(
                PageReadMode::Online,
                Some(first.id()),
                "repository-issues",
                json!(["octo", "first", "open"]),
                cancel.clone(),
                |session| async move {
                    session
                        .replay_legacy_repository_issues(
                            repository,
                            IssueFilter::Open,
                            request_cancel,
                        )
                        .await
                },
                |_| crate::domain::cache::CacheCompleteness::Complete,
                None,
            )
            .await
            .unwrap(),
    );
    assert_eq!(origin, PageOrigin::Network);
    let (pages, _) = cached
        .repository_issues_restore(&first, IssueFilter::Open, cancel)
        .await
        .unwrap();
    assert_eq!(pages.len(), 1);
    assert_eq!(pages[0].rows[0].title, "Old snapshot");
    assert_eq!(pages[0].rows[0].issue_type, None);
    let issue_type = pages[0].rows[1].issue_type.as_ref().unwrap();
    assert_eq!(issue_type.name, "Bug");
    assert_eq!(issue_type.color, Some("cf222e"));
    assert_eq!(pages[0].total_count, None);
}

#[tokio::test]
async fn a_confirmed_sso_denial_on_an_issue_continuation_forgets_only_that_saved_list() {
    let fixture = Fixture::new().await;
    let (_directory, store) = temp();
    let cached = fixture.cached(&store);
    let denied = repository(12, "first");
    let other = repository(13, "second");
    let filter = IssueFilter::Open;
    let cancel = CancellationToken::default();
    let generation = new_collection_generation();

    let mut firsts = Vec::new();
    for repo in [&denied, &other] {
        fixture
            .enqueue(&issue_page_for(repo.id(), 42, Some("page:2")))
            .await;
        firsts.push(
            cached
                .repository_issues_online(repo, filter, None, generation, None, cancel.clone())
                .await
                .unwrap(),
        );
    }

    fixture.mock.enqueue(Ok(json_response(403, "{}"))).await;
    assert!(
        cached
            .repository_issues_online(
                &denied,
                filter,
                firsts[0].next.as_ref(),
                generation,
                None,
                cancel.clone(),
            )
            .await
            .is_err()
    );
    assert!(
        cached
            .repository_issues_restore(&denied, filter, cancel.clone())
            .await
            .is_some(),
        "an unqualified 403 must keep the saved list"
    );

    fixture.mock.enqueue(Ok(sso_denial())).await;
    assert!(
        cached
            .repository_issues_online(
                &denied,
                filter,
                firsts[0].next.as_ref(),
                generation,
                None,
                cancel.clone(),
            )
            .await
            .is_err()
    );
    let requests = fixture.mock.recorded_requests().await.len();
    assert!(
        cached
            .repository_issues_restore(&denied, filter, cancel.clone())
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
            .repository_issues_restore(&other, filter, cancel)
            .await
            .is_some(),
        "another repository's saved list is unaffected"
    );
}

#[tokio::test]
async fn a_direct_issue_continuation_replay_requires_the_saved_first_page() {
    let fixture = Fixture::new().await;
    let (_directory, store) = temp();
    let cached = fixture.cached(&store);
    let repository = repository(12, "first");
    let filter = IssueFilter::Open;
    let cancel = CancellationToken::default();
    let generation = new_collection_generation();
    fixture.enqueue(&issue_page(42, Some("page:2"))).await;
    let first = cached
        .repository_issues_online(&repository, filter, None, generation, None, cancel.clone())
        .await
        .unwrap();
    fixture.enqueue(&issue_page(29, Some("page:3"))).await;
    cached
        .repository_issues_online(
            &repository,
            filter,
            first.next.as_ref(),
            generation,
            None,
            cancel.clone(),
        )
        .await
        .unwrap();
    let cursor = first.next.as_ref().unwrap();
    assert!(
        cached
            .repository_issues_cached_page(
                &repository,
                filter,
                cursor,
                generation,
                None,
                cancel.clone(),
            )
            .await
            .unwrap()
            .is_some()
    );

    fixture.mock.enqueue(Ok(sso_denial())).await;
    assert!(
        cached
            .repository_issues_online(
                &repository,
                filter,
                None,
                new_collection_generation(),
                None,
                cancel.clone()
            )
            .await
            .is_err()
    );
    assert!(
        cached
            .repository_issues_cached_page(&repository, filter, cursor, generation, None, cancel)
            .await
            .unwrap()
            .is_none(),
        "the saved continuation must not outlive its denied first page"
    );
}

#[tokio::test]
async fn an_issue_continuation_denial_retires_a_legacy_rest_first_page_too() {
    let fixture = Fixture::new().await;
    let (directory, store) = temp();
    let cached = fixture.cached(&store);
    let first_repo = repository(12, "first");
    let other = repository(13, "second");
    let repository = &first_repo;
    let filter = IssueFilter::Open;
    let cancel = CancellationToken::default();

    // A legacy REST first page has no collection validator. A next link makes it a
    // partial page, so it lands in the partial slot while the GraphQL refresh writes
    // the complete slot; both snapshots must coexist before the denial.
    let legacy_body = r#"[{"number":42,"title":"Old snapshot","state":"open","updated_at":"2026-11-01T12:00:00Z"}]"#;
    for (repo, label) in [(repository, "first"), (&other, "second")] {
        let mut response = json_response(200, legacy_body);
        response.headers.push((
            "link".into(),
            format!(
                "<https://api.github.com/repos/octo/{label}/issues?state=open&sort=created&direction=desc&per_page=30&page=2>; rel=\"next\""
            ),
        ));
        fixture.mock.enqueue(Ok(response)).await;
        let request_cancel = cancel.clone();
        let read = cached.read(
            PageReadMode::Online,
            Some(repo.id()),
            "repository-issues",
            json!(["octo", label, "open"]),
            cancel.clone(),
            |session| async move {
                session
                    .replay_legacy_repository_issues(repo, IssueFilter::Open, request_cancel)
                    .await
            },
            |page| {
                if page.partial {
                    crate::domain::cache::CacheCompleteness::Partial {
                        reason: "Stored repository issue prefix".into(),
                    }
                } else {
                    crate::domain::cache::CacheCompleteness::Complete
                }
            },
            None,
        );
        value(read.await.unwrap());
    }

    // The GraphQL refresh replaces the complete slot and keeps the legacy partial slot.
    let generation = new_collection_generation();
    fixture.enqueue(&issue_page(50, Some("page:2"))).await;
    let first = cached
        .repository_issues_online(repository, filter, None, generation, None, cancel.clone())
        .await
        .unwrap();
    let key = |partial| {
        cached
            .key(
                Some(repository.id()),
                "repository-issues",
                json!(["octo", "first", "open"]),
                partial,
            )
            .unwrap()
    };
    assert!(
        store
            .entry_revision(cached.scope(), &key(false))
            .unwrap()
            .is_some()
    );
    assert!(
        store
            .entry_revision(cached.scope(), &key(true))
            .unwrap()
            .is_some()
    );

    fixture.mock.enqueue(Ok(sso_denial())).await;
    assert!(
        cached
            .repository_issues_online(
                repository,
                filter,
                first.next.as_ref(),
                generation,
                None,
                cancel.clone(),
            )
            .await
            .is_err()
    );
    assert!(
        store
            .entry_revision(cached.scope(), &key(false))
            .unwrap()
            .is_none()
    );
    assert!(
        store
            .entry_revision(cached.scope(), &key(true))
            .unwrap()
            .is_none()
    );

    // A fresh process with the same cache cannot resurrect the legacy page either.
    drop(cached);
    drop(store);
    let store = crate::storage::cache::CacheStore::open(crate::storage::cache::CacheConfig::at(
        directory.path().to_path_buf(),
    ))
    .unwrap();
    let reopened = fixture.cached(&store);
    let requests = fixture.mock.recorded_requests().await.len();
    assert!(
        reopened
            .repository_issues_restore(repository, filter, cancel.clone())
            .await
            .is_none(),
        "the legacy REST page must not survive the denial"
    );
    assert_eq!(fixture.mock.recorded_requests().await.len(), requests);
    assert!(
        reopened
            .repository_issues_restore(&other, filter, cancel)
            .await
            .is_some(),
        "another repository's legacy page is unaffected"
    );
}

#[tokio::test]
async fn a_failed_issue_retirement_preserves_the_sso_access_denial() {
    let fixture = Fixture::new().await;
    let (directory, store) = temp();
    let cached = fixture.cached(&store);
    let repository = repository(12, "first");
    let filter = IssueFilter::Open;
    let cancel = CancellationToken::default();
    fixture.enqueue(&issue_page(12, None)).await;
    cached
        .repository_issues_online(
            &repository,
            filter,
            None,
            new_collection_generation(),
            None,
            cancel.clone(),
        )
        .await
        .unwrap();
    let _failure = fail_retirement_marker(&directory);
    fixture.mock.enqueue(Ok(sso_denial())).await;

    let result = cached
        .repository_issues_online(
            &repository,
            filter,
            None,
            new_collection_generation(),
            None,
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
