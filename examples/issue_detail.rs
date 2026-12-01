//! Standalone interactive preview for Issue and PR timelines inside the real Shell.
//!
//! Run the repository flow with `node scripts/verify.mjs -- cargo build --locked --example issue_detail`,
//! then `target/debug/examples/issue_detail.exe --repository`. Select `acme/widgets` in the
//! sidebar, then choose its Issues tab.
//! Open has a full page, a PR-only page, then #42 and #43. Closed fails once and retries to empty.
//! `acme/other` has an empty Closed list and a distinct #42 under Open.
//!
//! With no arguments the preview opens Issue #42. Pass `--pr` to open the merged PR #5 fixture.
//!
//! Opens the real product `Shell` backed by an in-memory credential store, a temporary SQLite
//! directory + `CacheStore`, and a deterministic fixture transport so the reviewer can:
//! - Click issue titles in Global Issues to open/reuse `Route::Issue` tabs (while repo links still
//!   open `Route::Repository`).
//! - Inspect Markdown, authored comments and two pages of activity (`acme/widgets #42`).
//! - Verify same number in another repo (`acme/other #42`) opens a distinct tab with empty body
//!   and confirmed empty comments.
//! - Verify comments failure preserves the issue body and recovers on Retry (`acme/widgets #43`).
//! - Verify 404 missing (`acme/widgets #44`) and 403 permission denied (`acme/widgets #45`).
//! - Verify `tab-refresh` on active issue tabs and closing detail tabs back to the Issues list.

#![cfg_attr(all(target_os = "windows", not(test)), windows_subsystem = "windows")]

#[path = "../src/auth/mod.rs"]
mod auth;
#[path = "../src/content/mod.rs"]
mod content;
#[path = "../src/data/mod.rs"]
mod data;
#[path = "../src/diagnostics/mod.rs"]
mod diagnostics;
#[path = "../src/domain/mod.rs"]
mod domain;
#[path = "../src/github/mod.rs"]
mod github;
#[path = "../src/network/mod.rs"]
mod network;
#[path = "../src/storage/mod.rs"]
mod storage;

#[path = "../src/app/mod.rs"]
#[allow(dead_code)]
mod app;
#[path = "../src/platform/mod.rs"]
#[allow(dead_code)]
mod platform;
#[path = "../src/ui/mod.rs"]
#[allow(dead_code)]
mod ui;
#[path = "../src/workspace/mod.rs"]
#[allow(dead_code)]
mod workspace;

#[path = "../src/bin_support/timeline_commit_fixture.rs"]
mod commit_fixture;

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use ely_core::{Assets, theme::Theme};
use gpui::{App, AppContext, Bounds, WindowBounds, WindowOptions, px, size};
use serde_json::json;

use app::AccountsHandle;
use app::accounts::Accounts;
use app::accounts::runtime::AccountRuntime;
use auth::InMemoryCredentialStore;
use data::AccountService;
use github::{GitHubClient, GitHubConfig};
use network::cancel::CancellationToken;
use network::executor::BackgroundExecutor;
use network::transport::{HttpRequest, HttpResponse, Transport, TransportError};
use storage::accounts::AccountDatabaseConfig;
use storage::cache::{CacheConfig, CacheStore};
use ui::Shell;
use workspace::Route;

#[derive(Default)]
struct IssueDetailPreviewTransport {
    flaky_comments_attempts: AtomicU64,
    closed_list_attempts: AtomicU64,
}

fn json_ok(body: serde_json::Value) -> HttpResponse {
    HttpResponse {
        status: 200,
        headers: vec![("content-type".into(), "application/json".into())],
        body: body.to_string(),
    }
}

fn json_status(status: u16, body: serde_json::Value) -> HttpResponse {
    HttpResponse {
        status,
        headers: vec![("content-type".into(), "application/json".into())],
        body: body.to_string(),
    }
}

impl Transport for IssueDetailPreviewTransport {
    fn execute<'a>(
        &'a self,
        request: HttpRequest,
        _cancel: CancellationToken,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<HttpResponse, TransportError>> + Send + 'a>,
    > {
        Box::pin(async move {
            let url = reqwest::Url::parse(&request.url).expect("valid url");
            let path = url.path();
            if path != "/user" {
                tokio::time::sleep(Duration::from_millis(120)).await;
            }
            match path {
                "/user" => Ok(json_ok(json!({
                    "id": 1,
                    "login": "octocat",
                    "name": "The Octocat",
                    "avatar_url": null
                }))),
                "/user/repos" => Ok(json_ok(json!([
                    {
                        "id": 10, "name": "widgets", "full_name": "acme/widgets",
                        "owner": { "id": 2, "login": "acme", "avatar_url": null },
                        "visibility": "public", "description": "Core widget toolkit",
                        "default_branch": "main"
                    },
                    {
                        "id": 11, "name": "other", "full_name": "acme/other",
                        "owner": { "id": 2, "login": "acme", "avatar_url": null },
                        "visibility": "public", "description": "Companion repository",
                        "default_branch": "main"
                    }
                ]))),
                "/search/issues" => {
                    let query = url
                        .query_pairs()
                        .find(|(k, _)| k == "q")
                        .map(|(_, v)| v.into_owned())
                        .unwrap_or_default();
                    if query.contains("is:issue") {
                        Ok(json_ok(json!({
                            "total_count": 5,
                            "incomplete_results": false,
                            "items": [
                                {
                                    "id": 4201, "number": 42,
                                    "title": "Render read-only Issue detail with Markdown and paginated comments",
                                    "state": "open", "updated_at": "2026-11-18T14:20:00Z",
                                    "repository_url": "https://api.github.com/repos/acme/widgets",
                                    "pull_request": null
                                },
                                {
                                    "id": 4202, "number": 42,
                                    "title": "Same issue number (#42) in another repository (no body, no comments)",
                                    "state": "open", "updated_at": "2026-11-17T09:15:00Z",
                                    "repository_url": "https://api.github.com/repos/acme/other",
                                    "pull_request": null
                                },
                                {
                                    "id": 4203, "number": 43,
                                    "title": "Comments fail once with 503 while body stays visible (click Retry)",
                                    "state": "open", "updated_at": "2026-11-16T18:00:00Z",
                                    "repository_url": "https://api.github.com/repos/acme/widgets",
                                    "pull_request": null
                                },
                                {
                                    "id": 4204, "number": 44,
                                    "title": "Missing / deleted issue (returns HTTP 404)",
                                    "state": "open", "updated_at": "2026-11-15T11:30:00Z",
                                    "repository_url": "https://api.github.com/repos/acme/widgets",
                                    "pull_request": null
                                },
                                {
                                    "id": 4205, "number": 45,
                                    "title": "Permission denied issue (returns HTTP 403)",
                                    "state": "open", "updated_at": "2026-11-14T08:00:00Z",
                                    "repository_url": "https://api.github.com/repos/acme/widgets",
                                    "pull_request": null
                                }
                            ]
                        })))
                    } else {
                        Ok(json_ok(json!({
                            "total_count": 0,
                            "incomplete_results": false,
                            "items": []
                        })))
                    }
                }
                "/graphql"
                    if request
                        .body
                        .as_deref()
                        .is_some_and(|body| body.contains("query PRConversation")) =>
                {
                    let body: serde_json::Value =
                        serde_json::from_str(request.body.as_deref().unwrap()).unwrap();
                    if body["variables"]["owner"] != "acme"
                        || body["variables"]["name"] != "widgets"
                        || body["variables"]["number"] != 5
                    {
                        return Ok(json_status(
                            599,
                            json!({"message":"Unmodelled Conversation preview request"}),
                        ));
                    }
                    Ok(json_ok(json!({"data":{"repository":{
                        "databaseId":10,
                        "nameWithOwner":"acme/widgets",
                        "pullRequest":{
                            "number":5,"title":"Keep the reading column aligned","state":"MERGED","isDraft":false,
                            "body":"## Reading column\n\nThe same **Markdown** and activity layout now applies to issues and pull requests.\n\n- Keep discussion and state changes together.\n- Preserve the profile links and readable spacing.",
                            "author":{"login":"alice","databaseId":12},"createdAt":"2026-11-16T08:00:00Z",
                            "baseRefName":"main","headRefName":"reading-column","headRef":{"name":"reading-column"},
                            "headRepository":{"nameWithOwner":"acme/widgets"},
                            "reactionGroups":[
                                {"content":"EYES","reactors":{"totalCount":21}},
                                {"content":"THUMBS_UP","reactors":{"totalCount":12345}},
                                {"content":"HOORAY","reactors":{"totalCount":17}},
                                {"content":"HEART","reactors":{"totalCount":9}},
                                {"content":"CONFUSED","reactors":{"totalCount":6}}
                            ],
                            "comments":{"totalCount":2},"changedFiles":2,"additions":45,"deletions":18
                        }
                    }}})))
                }
                "/graphql"
                    if request
                        .body
                        .as_deref()
                        .is_some_and(|body| body.contains("query TimelineReviewReactions")) =>
                {
                    let body: serde_json::Value =
                        serde_json::from_str(request.body.as_deref().unwrap()).unwrap();
                    assert_eq!(body["variables"]["ids"], json!(["PRR_fixture_9503"]));
                    Ok(json_ok(json!({"data":{"nodes":[{
                        "id":"PRR_fixture_9503",
                        "reactionGroups":[{"content":"ROCKET","reactors":{"totalCount":12}}]
                    }]}})))
                }
                "/graphql"
                    if request
                        .body
                        .as_deref()
                        .is_some_and(|body| body.contains("query TimelineCommitAuthors")) =>
                {
                    let body: serde_json::Value =
                        serde_json::from_str(request.body.as_deref().unwrap()).unwrap();
                    Ok(json_ok(
                        json!({"data": commit_fixture::authors(&body["variables"]["ids"])}),
                    ))
                }
                "/graphql"
                    if request
                        .body
                        .as_deref()
                        .is_some_and(|body| body.contains("RepositoryOpenCounts")) =>
                {
                    let body: serde_json::Value =
                        serde_json::from_str(request.body.as_deref().unwrap()).unwrap();
                    let widgets = body["variables"]["name"] == "widgets";
                    Ok(json_ok(json!({"data":{"repository":{
                        "databaseId": if widgets { 10 } else { 11 },
                        "issues":{"totalCount": if widgets { 32 } else { 1 }},
                        "pullRequests":{"totalCount": if widgets { 1 } else { 0 }}
                    }}})))
                }
                "/repos/acme/widgets/releases"
                | "/repos/acme/other/releases"
                | "/repos/acme/widgets/contributors"
                | "/repos/acme/other/contributors"
                | "/repos/acme/widgets/branches"
                | "/repos/acme/other/branches" => Ok(json_ok(json!([]))),
                "/repos/acme/widgets/languages" | "/repos/acme/other/languages" => {
                    Ok(json_ok(json!({})))
                }
                "/repos/acme/widgets" | "/repos/acme/other" => {
                    let name = path.rsplit('/').next().unwrap();
                    Ok(json_ok(json!({
                        "id": if name == "widgets" { 10 } else { 11 },
                        "name": name, "owner": {"id":2,"login":"acme"},
                        "private":false,"default_branch":null,"fork":false,"archived":false,
                        "stargazers_count":0,"forks_count":0,"open_issues_count":32,"size":1,
                        "html_url": format!("https://github.com/acme/{name}")
                    })))
                }
                "/repos/acme/widgets/issues"
                | "/repositories/10/issues"
                | "/repos/acme/other/issues" => Ok(self.repository_issues(&url)),
                "/repos/acme/widgets/issues/5/timeline" => {
                    if url
                        .query_pairs()
                        .any(|(key, value)| key == "page" && value == "2")
                    {
                        return Ok(json_ok(json!([
                            {"event":"commented","id":9504,"user":{"login":"alice"},"body":"Thanks for checking both routes.","created_at":"2026-11-16T12:00:00Z","reactions":{"+1":2,"rocket":13}},
                            {"event":"closed","id":9506,"actor":{"id":1,"login":"octocat"},"created_at":"2026-11-16T12:10:00Z"},
                            {"event":"reopened","id":9507,"actor":{"id":1,"login":"octocat"},"created_at":"2026-11-16T12:15:00Z"},
                            {"event":"merged","id":9505,"actor":{"id":1,"login":"octocat"},"created_at":"2026-11-16T13:00:00Z","commit_id":commit_fixture::SHA},
                            {"event":"closed","id":9508,"actor":{"id":1,"login":"octocat"},"created_at":"2026-11-16T13:00:00Z"},
                            {"event":"head_ref_deleted","id":9509,"actor":{"id":1,"login":"octocat"},"created_at":"2026-11-16T13:02:00Z"}
                        ])));
                    }
                    let mut response = json_ok(json!([
                        {"event":"review_requested","id":9501,"actor":{"login":"alice"},"requested_reviewer":{"login":"bob"},"created_at":"2026-11-16T09:00:00Z"},
                        {"event":"commented","id":9502,"user":{"login":"carol"},"body":"The issue route now uses the same reading column.","created_at":"2026-11-16T10:00:00Z","reactions":{"-1":3,"laugh":2,"rocket":4}},
                        {"event":"reviewed","id":9503,"node_id":"PRR_fixture_9503","user":{"login":"bob"},"body":"Checked the *narrow* layout and the scroll position.","state":"approved","submitted_at":"2026-11-16T11:00:00Z"},
                        commit_fixture::signed(),
                        commit_fixture::unsigned(),
                        commit_fixture::unknown()
                    ]));
                    response.headers.push(("link".into(), "<https://api.github.com/repos/acme/widgets/issues/5/timeline?per_page=30&page=2>; rel=\"next\"".into()));
                    Ok(response)
                }
                "/repos/acme/widgets/issues/42" => Ok(json_ok(json!({
                    "id": 4201,
                    "number": 42,
                    "title": "Render read-only Issue detail with Markdown and paginated comments",
                    "state": "open",
                    "state_reason": null,
                    "user": { "id": 1, "login": "octocat", "avatar_url": null },
                    "body": "## Overview\n\nClicking an issue title in **Global Issues** opens or reuses an independent `Route::Issue` tab.\n\n### Acceptance checks\n- Shows `#42`, state badge, title, author, Markdown body, and paginated comments\n- Clicking `acme/widgets` still opens the repository tab\n- Closing this tab returns to the Issues list with its state intact\n\n```rust\nRoute::Issue {\n    namespace: \"acme\".into(),\n    name: \"widgets\".into(),\n    number: 42,\n}\n```\n\nSee [GitHub Docs](https://docs.github.com/en/rest/issues/issues).\n\nThanks @james-elicx for the review. Inline `@alice`, the team @acme/widgets and mail@example.com stay literal.",
                    "reactions": {"+1": 12345, "-1": 2, "laugh": 3, "hooray": 4, "confused": 5, "heart": 6, "rocket": 7, "eyes": 8},
                    "comments": 3,
                    "labels": [
                        { "name": "enhancement", "color": "a2eeef" },
                        { "name": "first-release", "color": "0e8a16" }
                    ],
                    "created_at": "2026-11-15T09:00:00Z",
                    "updated_at": "2026-11-18T14:20:00Z"
                }))),
                "/repos/acme/widgets/issues/42/timeline" => {
                    let page = url
                        .query_pairs()
                        .find(|(k, _)| k == "page")
                        .and_then(|(_, v)| v.parse::<u32>().ok())
                        .unwrap_or(1);
                    if page == 1 {
                        Ok(HttpResponse {
                            status: 200,
                            headers: vec![
                                ("content-type".into(), "application/json".into()),
                                (
                                    "link".into(),
                                    r#"<https://api.github.com/repos/acme/widgets/issues/42/timeline?per_page=30&page=2>; rel="next""#.into(),
                                ),
                            ],
                            body: json!([
                                {"event":"labeled","id":9201,"actor":{"login":"octocat"},"label":{"name":"bug"},"created_at":"2026-11-16T10:00:00Z"},
                                {
                                    "event": "commented",
                                    "id": 9001,
                                    "reactions": {"laugh": 4, "heart": 8, "eyes": 6},
                                    "user": { "id": 12, "login": "alice", "avatar_url": null },
                                    "body": "Confirmed that **Markdown Flow** lets the whole page scroll smoothly with one scrollbar.",
                                    "created_at": "2026-11-16T10:00:00Z",
                                    "updated_at": "2026-11-16T10:00:00Z",
                                    "author_association": "MEMBER"
                                },
                                {"event":"assigned","id":9202,"actor":{"login":"octocat"},"assignee":{"login":"bob"},"created_at":"2026-11-17T15:30:00Z"},
                                {
                                    "event": "commented",
                                    "id": 9002,
                                    "user": { "id": 13, "login": "bob", "avatar_url": null },
                                    "body": "Click **Load more activity** below to fetch page 2 without disturbing the issue body above.",
                                    "created_at": "2026-11-17T15:30:00Z",
                                    "updated_at": "2026-11-17T15:30:00Z",
                                    "author_association": "CONTRIBUTOR"
                                }
                            ])
                            .to_string(),
                        })
                    } else {
                        Ok(json_ok(json!([
                            {"event":"reopened","id":9203,"actor":null,"created_at":"2026-11-18T14:00:00Z"},
                            {
                                "event": "commented",
                                "id": 9003,
                                "reactions": {"+1": 9, "rocket": 14},
                                "user": { "id": 14, "login": "carol", "avatar_url": null },
                                "body": "Page 2 loaded cleanly! Closing this tab will bring you back to the Global Issues list.",
                                "created_at": "2026-11-18T14:20:00Z",
                                "updated_at": "2026-11-18T14:20:00Z",
                                "author_association": "OWNER"
                            }
                        ])))
                    }
                }
                "/repos/acme/other/issues/42" => Ok(json_ok(json!({
                    "id": 4202,
                    "number": 42,
                    "title": "Same issue number (#42) in another repository (no body, no comments)",
                    "state": "open",
                    "state_reason": null,
                    "user": { "id": 12, "login": "alice", "avatar_url": null },
                    "body": null,
                    "comments": 0,
                    "labels": [],
                    "created_at": "2026-11-17T08:00:00Z",
                    "updated_at": "2026-11-17T09:15:00Z"
                }))),
                "/repos/acme/other/issues/42/timeline" => Ok(json_ok(json!([]))),
                "/repos/acme/widgets/issues/43" => Ok(json_ok(json!({
                    "id": 4203,
                    "number": 43,
                    "title": "Comments fail once with 503 while body stays visible (click Retry)",
                    "state": "open",
                    "user": { "id": 1, "login": "octocat", "avatar_url": null },
                    "body": "If the activity endpoint returns `503 Service Unavailable`, the description stays readable and activity provides an independent **Retry** button.",
                    "comments": 1,
                    "labels": [{ "name": "resilience" }],
                    "created_at": "2026-11-16T17:00:00Z",
                    "updated_at": "2026-11-16T18:00:00Z"
                }))),
                "/repos/acme/widgets/issues/43/timeline" => {
                    let attempt = self.flaky_comments_attempts.fetch_add(1, Ordering::AcqRel);
                    if attempt == 0 {
                        Ok(json_status(
                            503,
                            json!({ "message": "Service unavailable" }),
                        ))
                    } else {
                        Ok(json_ok(json!([{
                            "event": "commented",
                            "id": 9101,
                            "user": { "id": 12, "login": "alice", "avatar_url": null },
                            "body": "Comments recovered on retry!",
                            "created_at": "2026-11-16T18:00:00Z",
                            "updated_at": "2026-11-16T18:00:00Z",
                            "author_association": "MEMBER"
                        }])))
                    }
                }
                "/repos/acme/widgets/issues/44" => {
                    Ok(json_status(404, json!({ "message": "Not Found" })))
                }
                "/repos/acme/widgets/issues/45" => {
                    Ok(json_status(403, json!({ "message": "Forbidden" })))
                }
                _ if sample_number(path).is_some() => {
                    let number = sample_number(path).unwrap();
                    Ok(json_ok(json!({
                        "id": number + 10000, "number":number, "title":format!("Sample issue #{number}"),
                        "state":"open","user":{"id":1,"login":"octocat"},
                        "body":format!("This is the Markdown body for **widgets #{number}**."),
                        "comments":0,"created_at":"2026-11-19T00:00:00Z","updated_at":"2026-11-19T00:00:00Z"
                    })))
                }
                _ if path
                    .strip_suffix("/timeline")
                    .and_then(sample_number)
                    .is_some() =>
                {
                    Ok(json_ok(json!([])))
                }
                _ => Ok(json_status(404, json!({ "message": "Not Found" }))),
            }
        })
    }

    fn execute_bounded<'a>(
        &'a self,
        request: HttpRequest,
        cancel: CancellationToken,
        max_bytes: usize,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<HttpResponse, TransportError>> + Send + 'a>,
    > {
        Box::pin(async move {
            let response = self.execute(request, cancel).await?;
            if response.body.len() > max_bytes {
                return Err(TransportError::ResponseTooLarge { limit: max_bytes });
            }
            Ok(response)
        })
    }
}

impl IssueDetailPreviewTransport {
    fn repository_issues(&self, url: &reqwest::Url) -> HttpResponse {
        let params: std::collections::HashMap<_, _> = url.query_pairs().collect();
        let state = params.get("state").map(|value| value.as_ref());
        let page = params.get("page").map(|value| value.as_ref());
        let row = |number, title: String, state: &str| {
            json!({
                "number":number,"title":title,"state":state,"updated_at":"2026-11-19T00:00:00Z"
            })
        };
        let other = url.path() == "/repos/acme/other/issues";
        let (rows, next) = match (other, state, page) {
            (true, Some("closed"), Some("1")) => (vec![], None),
            (true, Some("open"), Some("1")) => (
                vec![row(
                    42,
                    "Same issue number (#42) in another repository (no body, no comments)".into(),
                    "open",
                )],
                None,
            ),
            (false, Some("closed"), Some("1")) => {
                if self.closed_list_attempts.fetch_add(1, Ordering::AcqRel) == 0 {
                    return json_status(503, json!({"message":"Synthetic list failure"}));
                }
                (vec![], None)
            }
            (false, Some("open"), Some("1")) => (
                (101..=130)
                    .rev()
                    .map(|number| row(number, format!("Sample issue #{number}"), "open"))
                    .collect(),
                Some(2),
            ),
            (false, Some("open"), Some("2")) => {
                (vec![json!({"number":100,"pull_request":{}})], Some(3))
            }
            (false, Some("open"), Some("3")) => (
                vec![
                    row(
                        42,
                        "Render read-only Issue detail with Markdown and paginated comments".into(),
                        "open",
                    ),
                    row(
                        43,
                        "Comments fail once with 503 while body stays visible (click Retry)".into(),
                        "open",
                    ),
                ],
                None,
            ),
            _ => {
                return json_status(
                    599,
                    json!({"message":"Unmodelled repository Issues request"}),
                );
            }
        };
        let mut response = json_ok(json!(rows));
        if let Some(next) = next {
            response.headers.push(("link".into(), format!(
                "<https://api.github.com/repositories/10/issues?state=open&sort=created&direction=desc&per_page=30&page={next}&after=preview-{next}>; rel=\"next\""
            )));
        }
        response
    }
}

fn sample_number(path: &str) -> Option<u64> {
    path.strip_prefix("/repos/acme/widgets/issues/")?
        .parse()
        .ok()
        .filter(|number| (101..=130).contains(number))
}

/// Wait for the signed-in workspace to become active before opening the selected detail fixture.
fn install_preview_bootstrap(
    shell: &gpui::Entity<Shell>,
    route: Route,
    window: &mut gpui::Window,
    cx: &mut App,
) {
    let shell = shell.downgrade();
    window
        .spawn(cx, async move |cx| {
            for _ in 0..120 {
                cx.background_executor()
                    .timer(Duration::from_millis(50))
                    .await;
                let result = cx.update(|window, cx| {
                    shell
                        .update(cx, |shell, cx| {
                            if !shell.active_refresh_state(cx).is_ready() {
                                return false;
                            }
                            let title = if matches!(route, Route::Issue { .. }) {
                                shell.navigate(Route::Issues, window, cx);
                                "Githux — Issue #42 Timeline Preview"
                            } else {
                                "Githux — PR #5 Timeline Preview"
                            };
                            shell.navigate(route.clone(), window, cx);
                            window.set_window_title(title);
                            true
                        })
                        .unwrap_or(true)
                });
                if !matches!(result, Ok(false)) {
                    break;
                }
            }
        })
        .detach();
}

fn main() {
    let preview_route = if std::env::args().any(|arg| arg == "--repository") {
        None
    } else if std::env::args().any(|arg| arg == "--pr") {
        Some(Route::PullRequest {
            namespace: "acme".into(),
            name: "widgets".into(),
            number: 5,
        })
    } else {
        Some(Route::Issue {
            namespace: "acme".into(),
            name: "widgets".into(),
            number: 42,
        })
    };
    let temp = tempfile::tempdir().expect("temp dir");
    let tokio_rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("tokio runtime");
    let executor = Arc::new(BackgroundExecutor::new(4));
    let cache = CacheStore::open(CacheConfig::at(temp.path().join("cache"))).expect("cache store");
    let service = tokio_rt.block_on(async {
        let service = AccountService::open_with_cache(
            AccountDatabaseConfig::at(temp.path().join("accounts.sqlite3")),
            Arc::new(InMemoryCredentialStore::new()),
            Arc::new(GitHubClient::new(
                GitHubConfig::default(),
                Arc::new(IssueDetailPreviewTransport::default()),
            )),
            executor.clone(),
            cache,
        )
        .await
        .expect("preview account service");
        service
            .login(auth::token::Pat::new("ghp_preview_token".to_string()))
            .await
            .expect("preview login");
        service
    });
    let runtime = Arc::new(AccountRuntime::new(service, executor));

    gpui_platform::application()
        .with_assets(Assets)
        .run(move |cx: &mut App| {
            ely_core::init(cx).expect("Ely failed to start");
            platform::fonts::register(cx).expect("bundled fonts failed to register");
            app::theme::install(cx);
            Theme::update(cx, |theme| {
                theme.font_family = platform::fonts::UI_FAMILY.into();
                theme.mono_family = platform::fonts::CODE_FAMILY.into();
            });
            Shell::bind_keys(cx);
            let bounds = Bounds::centered(None, size(px(1200.0), px(800.0)), cx);
            let runtime = runtime.clone();
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    titlebar: Some(gpui::TitlebarOptions {
                        title: Some("Githux — Issue Detail Preview".into()),
                        appears_transparent: true,
                        traffic_light_position: None,
                    }),
                    ..Default::default()
                },
                move |window, cx| {
                    let controller = cx.new(|cx| Accounts::new(Some(runtime.clone()), window, cx));
                    cx.set_global(AccountsHandle(controller));
                    let shell = cx.new(|cx| Shell::new(window, cx));
                    if let Some(route) = preview_route {
                        install_preview_bootstrap(&shell, route, window, cx);
                    }
                    shell
                },
            )
            .expect("open preview window");
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();
            cx.activate(true);
        });
    app::accounts::wait_for_shutdown();
    drop(temp);
}
