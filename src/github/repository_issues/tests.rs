use super::*;
use crate::{
    domain::repository::RepositoryLocator,
    github::GitHubConfig,
    network::transport::{HttpMethod, HttpResponse, MockFailure, MockTransport, json_response},
};
use std::sync::Arc;

const REPOSITORY_ID: u64 = 2_300_000_012;

fn repo(id: u64) -> RepositoryIdentity {
    RepositoryIdentity {
        id,
        locator: RepositoryLocator::new("example", "repo").unwrap(),
    }
}

fn response(
    numbers: impl IntoIterator<Item = u64>,
    state: &str,
    next: Option<&str>,
    total: u64,
) -> HttpResponse {
    let nodes: Vec<_> = numbers
        .into_iter()
        .map(|number| {
            json!({
                "number": number, "title": format!("Issue #{number}"), "state": state,
                "updatedAt": "2026-11-01T12:00:00Z"
            })
        })
        .collect();
    json_response(200, &json!({"data": {"repository": {"fullDatabaseId": REPOSITORY_ID.to_string(), "issues": {
        "nodes": nodes, "pageInfo": {"hasNextPage": next.is_some(), "endCursor": next}, "totalCount": total
    }}}}).to_string())
}

#[tokio::test]
async fn repository_issue_connection_fills_a_page_and_retains_the_exact_cursor() {
    let transport = Arc::new(MockTransport::new());
    let after = "opaque:+/=";
    // PR numbers occupy the gaps. A mixed REST response would be mostly PRs.
    let expected = (20..=49).rev().map(|index| index * 5).collect::<Vec<_>>();
    transport
        .enqueue(Ok(response(expected.clone(), "OPEN", Some(after), 33)))
        .await;
    transport
        .enqueue(Ok(response([95, 90, 85], "OPEN", None, 33)))
        .await;
    let client = GitHubClient::new(GitHubConfig::default(), transport.clone());
    let pat = Pat::from_str("synthetic");
    let repository = repo(REPOSITORY_ID);
    let cancel = CancellationToken::default();
    let first = fetch(
        &client,
        &pat,
        &repository,
        IssueFilter::Open,
        None,
        cancel.clone(),
    )
    .await
    .unwrap();
    assert_eq!(
        first.rows.iter().map(|row| row.number).collect::<Vec<_>>(),
        expected
    );
    assert_eq!(first.total_count, Some(33));
    assert_eq!(transport.recorded_requests().await.len(), 1);
    let other = repo(13);
    for (repository, filter) in [
        (&repository, IssueFilter::Closed),
        (&other, IssueFilter::Open),
    ] {
        assert!(matches!(
            fetch(
                &client,
                &pat,
                repository,
                filter,
                first.next.as_ref(),
                cancel.clone()
            )
            .await,
            Err(RepositoryError::InvalidInput { .. })
        ));
    }
    let second = fetch(
        &client,
        &pat,
        &repository,
        IssueFilter::Open,
        first.next.as_ref(),
        cancel,
    )
    .await
    .unwrap();
    assert_eq!(
        second.rows.iter().map(|row| row.number).collect::<Vec<_>>(),
        [95, 90, 85]
    );
    assert!(second.next.is_none());
    let requests = transport.recorded_requests().await;
    assert_eq!(requests.len(), 2);
    assert!(
        requests
            .iter()
            .all(|request| request.method == HttpMethod::Post && request.url.ends_with("/graphql"))
    );
    let first: serde_json::Value =
        serde_json::from_str(requests[0].body.as_deref().unwrap()).unwrap();
    let second: serde_json::Value =
        serde_json::from_str(requests[1].body.as_deref().unwrap()).unwrap();
    assert!(
        first["query"]
            .as_str()
            .unwrap()
            .contains("orderBy: {field: CREATED_AT, direction: DESC}")
    );
    assert!(first["query"].as_str().unwrap().contains("fullDatabaseId"));
    assert_eq!(first["variables"]["states"], json!(["OPEN"]));
    assert_eq!(first["variables"]["first"], 30);
    assert!(first["variables"]["after"].is_null());
    assert_eq!(second["variables"]["after"], after);
}

#[tokio::test]
async fn repository_issue_empty_failed_and_invalid_continuation_are_distinct() {
    let transport = Arc::new(MockTransport::new());
    transport
        .enqueue_many(vec![
            Ok(response([], "CLOSED", None, 0)),
            Ok(response([], "CLOSED", Some("unexpected"), 1)),
            Ok(json_response(403, "{}")),
            Err(MockFailure::Timeout),
            Ok(response([42], "CLOSED", None, 1)),
        ])
        .await;
    let client = GitHubClient::new(GitHubConfig::default(), transport);
    let pat = Pat::from_str("synthetic");
    let repository = repo(REPOSITORY_ID);
    let read = || {
        fetch(
            &client,
            &pat,
            &repository,
            IssueFilter::Closed,
            None,
            CancellationToken::default(),
        )
    };
    let empty = read().await.unwrap();
    assert!(empty.rows.is_empty() && empty.next.is_none());
    assert_eq!(empty.total_count, Some(0));
    assert!(matches!(
        read().await,
        Err(RepositoryError::InvalidResponse { .. })
    ));
    assert!(matches!(
        read().await,
        Err(RepositoryError::GitHub(GitHubError::Forbidden))
    ));
    assert!(matches!(
        read().await,
        Err(RepositoryError::GitHub(GitHubError::Timeout { .. }))
    ));
    assert_eq!(read().await.unwrap().rows[0].number, 42);
}

#[tokio::test]
async fn active_filter_reads_planning_statuses_counts_and_rejects_non_active_rows() {
    use crate::domain::issue_detail::{PlanningStatusCategory, PlanningStatusKind};

    let transport = Arc::new(MockTransport::new());
    transport
        .enqueue(Ok(json_response(
            200,
            &json!({
                "data": {
                    "repository": {
                        "fullDatabaseId": REPOSITORY_ID.to_string(),
                        "openIssues": { "totalCount": 4 },
                        "closedIssues": { "totalCount": 141 }
                    },
                    "activeIssues": {
                        "issueCount": 3,
                        "pageInfo": { "hasNextPage": false, "endCursor": null },
                        "nodes": [
                            {
                                "number": 610,
                                "title": "Todo issue",
                                "state": "OPEN",
                                "updatedAt": "2026-11-29T14:34:16Z",
                                "stateReason": null,
                                "status": { "id": "IS_kgAD", "name": "Todo", "category": { "key": "planned" } }
                            },
                            {
                                "number": 609,
                                "title": "In progress issue",
                                "state": "OPEN",
                                "updatedAt": "2026-11-29T14:34:09Z",
                                "stateReason": null,
                                "status": { "id": "IS_kgAE", "name": "In progress", "category": { "key": "started" } }
                            },
                            {
                                "number": 608,
                                "title": "In review issue",
                                "state": "OPEN",
                                "updatedAt": "2026-11-29T14:34:01Z",
                                "stateReason": null,
                                "status": { "id": "IS_kgAI", "name": "In review", "category": { "key": "started" } }
                            }
                        ]
                    }
                }
            })
            .to_string(),
        )))
        .await;
    // A Backlog issue must never be accepted inside the Active filter response.
    transport
        .enqueue(Ok(json_response(
            200,
            &json!({
                "data": {
                    "repository": {
                        "fullDatabaseId": REPOSITORY_ID.to_string(),
                        "openIssues": { "totalCount": 4 },
                        "closedIssues": { "totalCount": 141 }
                    },
                    "activeIssues": {
                        "issueCount": 1,
                        "pageInfo": { "hasNextPage": false, "endCursor": null },
                        "nodes": [
                            {
                                "number": 559,
                                "title": "Backlog issue",
                                "state": "OPEN",
                                "updatedAt": "2026-11-27T05:31:52Z",
                                "stateReason": null,
                                "status": { "id": "IS_kgAC", "name": "Backlog", "category": { "key": "backlog" } }
                            }
                        ]
                    }
                }
            })
            .to_string(),
        )))
        .await;

    let client = GitHubClient::new(GitHubConfig::default(), transport.clone());
    let pat = Pat::from_str("synthetic");
    let repository = repo(REPOSITORY_ID);

    let page = fetch(
        &client,
        &pat,
        &repository,
        IssueFilter::Active,
        None,
        CancellationToken::default(),
    )
    .await
    .unwrap();
    assert_eq!(page.counts.open, Some(4));
    assert_eq!(page.counts.active, Some(3));
    assert_eq!(page.counts.closed, Some(141));
    assert_eq!(page.total_count, Some(3));
    assert_eq!(
        page.rows
            .iter()
            .map(|row| row.status.as_ref().map(|status| status.kind()))
            .collect::<Vec<_>>(),
        vec![
            Some(PlanningStatusKind::Todo),
            Some(PlanningStatusKind::InProgress),
            Some(PlanningStatusKind::InReview),
        ]
    );
    assert_eq!(
        page.rows[0].status.as_ref().map(|s| &s.category),
        Some(&PlanningStatusCategory::Planned)
    );

    let requests = transport.recorded_requests().await;
    let body: serde_json::Value =
        serde_json::from_str(requests[0].body.as_deref().unwrap()).unwrap();
    assert!(
        body["query"]
            .as_str()
            .unwrap()
            .contains("search(type: ISSUE_ADVANCED")
    );
    assert_eq!(
        body["variables"]["activeQuery"],
        "repo:example/repo is:issue is:open (status:Todo OR status:\"In progress\" OR status:\"In review\") sort:created-desc"
    );

    assert!(matches!(
        fetch(
            &client,
            &pat,
            &repository,
            IssueFilter::Active,
            None,
            CancellationToken::default(),
        )
        .await,
        Err(RepositoryError::InvalidResponse { .. })
    ));
}

#[tokio::test]
async fn open_list_keeps_old_no_status_issues_and_tolerates_partial_active_count_error() {
    let transport = Arc::new(MockTransport::new());
    transport
        .enqueue(Ok(json_response(
            200,
            &json!({
                "data": {
                    "repository": {
                        "fullDatabaseId": REPOSITORY_ID.to_string(),
                        "openIssues": { "totalCount": 2 },
                        "closedIssues": { "totalCount": 10 },
                        "issues": {
                            "nodes": [
                                {
                                    "number": 55,
                                    "title": "Legacy open issue without status",
                                    "state": "OPEN",
                                    "updatedAt": "2024-01-01T00:00:00Z",
                                    "stateReason": null,
                                    "status": null
                                },
                                {
                                    "number": 54,
                                    "title": "Older issue omitting status field",
                                    "state": "OPEN",
                                    "updatedAt": "2023-01-01T00:00:00Z"
                                }
                            ],
                            "pageInfo": { "hasNextPage": false, "endCursor": null },
                            "totalCount": 2
                        }
                    },
                    "activeIssues": null
                },
                "errors": [
                    { "type": "RATE_LIMITED", "path": ["activeIssues"], "message": "search rate limit" }
                ]
            })
            .to_string(),
        )))
        .await;
    let client = GitHubClient::new(GitHubConfig::default(), transport);
    let pat = Pat::from_str("synthetic");
    let repository = repo(REPOSITORY_ID);

    let page = fetch(
        &client,
        &pat,
        &repository,
        IssueFilter::Open,
        None,
        CancellationToken::default(),
    )
    .await
    .unwrap();
    assert_eq!(page.rows.len(), 2);
    assert!(page.rows.iter().all(|row| row.status.is_none()));
    assert_eq!(page.counts.open, Some(2));
    assert_eq!(page.counts.active, None);
    assert_eq!(page.counts.closed, Some(10));
}
