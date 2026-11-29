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
