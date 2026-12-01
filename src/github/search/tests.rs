use std::sync::Arc;

use serde_json::json;

use super::*;
use crate::github::client::GitHubConfig;
use crate::network::transport::{MockTransport, json_response};

const SHA: &str = "effd615f0009e927dfd1f41d04fb6073478076d4";

#[tokio::test]
async fn category_queries_use_one_endpoint_and_the_expected_authentication() {
    let transport = Arc::new(MockTransport::new());
    let client = GitHubClient::new(GitHubConfig::default(), transport.clone());
    let pat = Pat::from_str("synthetic-palette-pat");
    let cases = [
        (Category::Repositories, "/search/repositories", "x & y"),
        (Category::People, "/search/users", "x & y"),
        (Category::Issues, "/search/issues", "x & y is:issue"),
        (
            Category::PullRequests,
            "/search/issues",
            "x & y is:pull-request",
        ),
        (Category::Code, "/search/code", "x & y"),
        (Category::Commits, "/search/commits", "x & y"),
    ];
    for (category, path, query) in cases {
        transport
            .enqueue(Ok(json_response(
                200,
                r#"{"total_count":0,"incomplete_results":false,"items":[]}"#,
            )))
            .await;
        let results = fetch(
            &client,
            &pat,
            category,
            " x & y ",
            1,
            CancellationToken::default(),
        )
        .await
        .unwrap();
        assert!(results.hits.is_empty() && results.next.is_none() && !results.incomplete);
        let requests = transport.recorded_requests().await;
        let request = requests.last().unwrap();
        let url = Url::parse(&request.url).unwrap();
        assert_eq!(url.path(), path);
        let params: std::collections::HashMap<_, _> = url.query_pairs().collect();
        assert_eq!(params.len(), 3);
        assert_eq!(params["q"], query);
        assert_eq!(params["per_page"], "20");
        assert_eq!(params["page"], "1");
        assert_eq!(
            request
                .headers
                .iter()
                .any(|(name, _)| name.eq_ignore_ascii_case("authorization")),
            category != Category::People
        );
    }
    assert_eq!(transport.recorded_requests().await.len(), cases.len());
}

#[test]
fn external_results_keep_the_organization_exact_file_and_commit() {
    let org = parse_hit(
        Category::People,
        json!({"login":"rust-lang","type":"Organization"}),
    )
    .unwrap();
    assert_eq!(
        org.target,
        Target::Organization(Url::parse("https://github.com/rust-lang").unwrap())
    );
    let repo = json!({"full_name":"jquery/jquery"});
    let code = |html_url: String| {
        parse_hit(
            Category::Code,
            json!({
                "path":"src/some file#2.js", "html_url":html_url, "repository":repo,
                "sha":"1111111111111111111111111111111111111111"
            }),
        )
    };
    let source = format!("https://github.com/jquery/jquery/blob/{SHA}/src/some%20file%232.js");
    assert_eq!(
        code(source.clone()).unwrap().target,
        Target::Code(Url::parse(&source).unwrap())
    );
    assert!(code(source.replace("github.com", "evil.example")).is_none());
    assert!(code(source.replace("jquery/jquery", "another/repo")).is_none());
    let commit = parse_hit(
        Category::Commits,
        json!({"sha":SHA,"repository":repo,"commit":{"message":"Fix search\nDetails"}}),
    )
    .unwrap();
    assert_eq!(
        commit.target,
        Target::Commit(
            Url::parse(&format!("https://github.com/jquery/jquery/commit/{SHA}")).unwrap()
        )
    );
    assert_eq!(commit.label, "jquery/jquery effd615 · Fix search");
}

#[test]
fn work_item_kind_and_repository_are_taken_from_the_response() {
    let mut raw = json!({"repository_url":"https://api.github.com/repos/rust-lang/rust","number":15,"title":"Hello"});
    let repo = repository_locator("rust-lang/rust").unwrap();
    assert_eq!(
        parse_hit(Category::Issues, raw.clone()).unwrap().target,
        Target::Issue(repo.clone(), 15)
    );
    assert!(parse_hit(Category::PullRequests, raw.clone()).is_none());
    raw["pull_request"] = json!({"url":"https://api.github.com/repos/rust-lang/rust/pulls/15"});
    assert_eq!(
        parse_hit(Category::PullRequests, raw.clone())
            .unwrap()
            .target,
        Target::PullRequest(repo, 15)
    );
    assert!(parse_hit(Category::Issues, raw).is_none());
    for invalid in [
        "https://github.com/rust-lang/rust",
        "rust-lang/../rust",
        "rust-lang/%2e%2e",
        "rust-lang/rust is:private",
        "rust-lang/..",
    ] {
        assert!(repository_locator(invalid).is_none(), "{invalid}");
    }
}

#[tokio::test]
async fn pagination_and_failure_metadata_do_not_claim_a_complete_empty_search() {
    let transport = Arc::new(MockTransport::new());
    let client = GitHubClient::new(GitHubConfig::default(), transport.clone());
    let pat = Pat::from_str("synthetic-palette-pat");
    let mut response = json_response(
        200,
        r#"{"total_count":1001,"incomplete_results":true,"items":[{"full_name":"rust-lang/rust"},{}]}"#,
    );
    response.headers.push((
        "link".into(),
        r#"<https://untrusted.example/?page=999>; rel="next""#.into(),
    ));
    transport.enqueue(Ok(response.clone())).await;
    transport.enqueue(Ok(response)).await;
    for (number, next) in [(49, Some(50)), (50, None)] {
        let page = fetch(
            &client,
            &pat,
            Category::Repositories,
            "rust",
            number,
            CancellationToken::default(),
        )
        .await
        .unwrap();
        assert_eq!(page.next, next);
        assert!(page.incomplete && page.capped);
        assert_eq!(page.hits.len(), 1);
    }
    let responses = [
        (json_response(403, "{}"), GitHubError::Forbidden),
        (
            json_response(422, "{}"),
            GitHubError::UnexpectedStatus { status: 422 },
        ),
        (
            json_response(503, "{}"),
            GitHubError::UnexpectedStatus { status: 503 },
        ),
    ];
    for (response, expected) in responses {
        transport.enqueue(Ok(response)).await;
        assert_eq!(
            fetch(
                &client,
                &pat,
                Category::Repositories,
                "rust",
                1,
                CancellationToken::default()
            )
            .await
            .err(),
            Some(expected)
        );
    }
    let mut response = json_response(403, "{}");
    response.headers.extend([
        ("x-ratelimit-remaining".into(), "0".into()),
        ("retry-after".into(), "25".into()),
    ]);
    transport.enqueue(Ok(response)).await;
    assert!(
        matches!(fetch(&client, &pat, Category::Code, "rust", 1, CancellationToken::default()).await, Err(GitHubError::RateLimited { retry }) if retry.seconds == Some(25))
    );
    let response = json_response(
        403,
        r#"{"message":"You have exceeded a secondary rate limit."}"#,
    );
    assert_eq!(
        response_error(&response),
        Some(GitHubError::RateLimited {
            retry: RetryAfter {
                kind: RateLimitKind::Secondary,
                seconds: None
            },
        })
    );
}
