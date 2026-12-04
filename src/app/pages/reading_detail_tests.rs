use super::*;
use crate::app::accounts::runtime::open_accounts_with_cache;
use crate::auth::token::Pat;
use crate::network::cancel::CancellationToken;
use crate::storage::cache::{CacheConfig, CacheStore};
use crate::ui::work_item_visuals::StateVisual;
use ely_core::theme::{ActiveTheme, Mode, Theme};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

#[path = "../../bin_support/timeline_commit_fixture.rs"]
mod commit_fixture;

struct ReadingDetailTransport {
    base: PageTransport,
    offline: AtomicBool,
    files_requests: AtomicUsize,
    delayed_header_requests: AtomicUsize,
    release_header: tokio::sync::Notify,
    commit_requests: AtomicUsize,
    commit_avatar_requests: AtomicUsize,
    hold_commit_authors: AtomicBool,
    release_commit_authors: tokio::sync::Notify,
    work_references: Option<ReferenceFixtures>,
}

#[derive(Default)]
struct ReferenceFixtures {
    same_repo_reads: AtomicUsize,
    release_first_lookup: tokio::sync::Notify,
    retry_reads: AtomicUsize,
    held_reads: AtomicUsize,
    held_finished: AtomicUsize,
    release: tokio::sync::Notify,
}

struct HeldReference<'a>(&'a AtomicUsize);

impl Drop for HeldReference<'_> {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::AcqRel);
    }
}

impl ReadingDetailTransport {
    fn new() -> Self {
        Self {
            base: PageTransport::default(),
            offline: AtomicBool::new(false),
            files_requests: AtomicUsize::new(0),
            delayed_header_requests: AtomicUsize::new(0),
            release_header: tokio::sync::Notify::new(),
            commit_requests: AtomicUsize::new(0),
            commit_avatar_requests: AtomicUsize::new(0),
            hold_commit_authors: AtomicBool::new(false),
            release_commit_authors: tokio::sync::Notify::new(),
            work_references: None,
        }
    }

    fn files_requests(&self) -> usize {
        self.files_requests.load(Ordering::Acquire)
    }
}

fn long_pr_markdown() -> String {
    let mut text = String::from(
        "## Overview\n\nThis pull request unifies the Issue detail and PR Conversation reading layout.\nThanks @james-elicx for the review.\n\n",
    );
    for section in 1..=8 {
        text.push_str(&format!(
            "## Section {section}: Detailed architecture and rollout notes\n\n\
             Paragraph {section} describes the shared 920px reading column, aligned comment cards, \
             and pinned pull request tabs that stay reachable while scrolling long discussions.\n\n"
        ));
    }
    text
}

impl Transport for ReadingDetailTransport {
    fn execute_bounded<'a>(
        &'a self,
        request: HttpRequest,
        cancel: CancellationToken,
        max_body_bytes: usize,
    ) -> std::pin::Pin<Box<dyn Future<Output = Result<HttpResponse, TransportError>> + Send + 'a>>
    {
        Box::pin(async move {
            let response = self.execute(request, cancel).await?;
            if response.body.len() > max_body_bytes {
                return Err(TransportError::ResponseTooLarge {
                    limit: max_body_bytes,
                });
            }
            Ok(response)
        })
    }

    fn execute<'a>(
        &'a self,
        request: HttpRequest,
        cancel: CancellationToken,
    ) -> std::pin::Pin<Box<dyn Future<Output = Result<HttpResponse, TransportError>> + Send + 'a>>
    {
        Box::pin(async move {
            if self.offline.load(Ordering::Acquire)
                && (request.url.contains("/graphql") || request.url.contains("/issues/"))
            {
                return Err(TransportError::Network {
                    message: "synthetic offline".into(),
                });
            }
            if let Some(references) = &self.work_references {
                let path = request.url.as_str();
                if path.ends_with("/user")
                    && request.headers.iter().any(|(name, value)| {
                        name.eq_ignore_ascii_case("authorization")
                            && value.ends_with("synthetic-second-reference-token")
                    })
                {
                    return Ok(json(200, serde_json::json!({"id": 2, "login": "bob"})));
                }
                if path.contains("/repos/alice/demo/issues/28/timeline") {
                    return Ok(json(
                        200,
                        serde_json::json!([{
                            "event": "reviewed", "id": 728, "user": {"login": "carol"}, "state": "APPROVED",
                            "body": "#610说的，另见 fork/widgets#610。重试 #611。切账户 #612。",
                            "submitted_at": "2026-11-21T10:00:00Z"
                        }]),
                    ));
                }
                if path.ends_with("/repos/fork/widgets/issues/610") {
                    return Ok(json(
                        200,
                        serde_json::json!({
                            "id": 6100, "number": 610, "title": "Cross repository issue", "state": "open",
                            "repository_url": "https://api.github.com/repos/fork/widgets", "comments": 0,
                            "body": "The issue destination.", "user": {"login": "carol"},
                            "created_at": "2026-11-21T10:00:00Z", "updated_at": "2026-11-21T10:00:00Z"
                        }),
                    ));
                }
                if path.contains("/repos/fork/widgets/issues/610/") {
                    return Ok(json(200, serde_json::json!([])));
                }
                if [610, 611, 612].iter().any(|number| {
                    path.contains(&format!("/repos/alice/demo/issues/{number}/timeline"))
                }) {
                    return Ok(json(200, serde_json::json!([])));
                }
                let number = if path.ends_with("/repos/alice/demo/issues/610") {
                    if references.same_repo_reads.fetch_add(1, Ordering::AcqRel) == 0 {
                        references.release_first_lookup.notified().await;
                    }
                    Some(610)
                } else if path.ends_with("/repos/alice/demo/issues/611") {
                    if references.retry_reads.fetch_add(1, Ordering::AcqRel) == 0 {
                        return Ok(json(503, serde_json::json!({})));
                    }
                    Some(611)
                } else if path.ends_with("/repos/alice/demo/issues/612") {
                    references.held_reads.fetch_add(1, Ordering::AcqRel);
                    let _held = HeldReference(&references.held_finished);
                    references.release.notified().await;
                    Some(612)
                } else {
                    None
                };
                if let Some(number) = number {
                    let mut response = json(
                        200,
                        serde_json::json!({
                            "number": number, "repository_url": "https://api.github.com/repos/alice/demo",
                            "pull_request": {"url": format!("https://api.github.com/repos/alice/demo/pulls/{number}")}
                        }),
                    );
                    if number == 611 {
                        response
                            .headers
                            .push(("cache-control".into(), "no-store".into()));
                    }
                    return Ok(response);
                }
            }
            if request.url.contains("/pulls/5/files") {
                self.files_requests.fetch_add(1, Ordering::AcqRel);
                return self.base.execute(request, cancel).await;
            }
            if request.url.contains("/pulls/22/files") {
                return Ok(json(200, serde_json::json!([])));
            }
            if request.url.contains("/pulls/598/files") {
                self.files_requests.fetch_add(1, Ordering::AcqRel);
                let mut patch = "@@ -0,0 +1,200 @@\n".to_owned();
                for n in 1..=200 {
                    patch.push_str(&format!("+line {n}\n"));
                }
                return Ok(json(
                    200,
                    serde_json::json!([{
                        "filename": "long-diff.txt", "status": "added", "additions": 200,
                        "deletions": 0, "changes": 200, "patch": patch
                    }]),
                ));
            }
            if let Ok(payload) =
                serde_json::from_str::<serde_json::Value>(request.body.as_deref().unwrap_or(""))
                && payload["query"]
                    .as_str()
                    .is_some_and(|q| q.starts_with("query PRConversation"))
            {
                let number = payload["variables"]["number"].as_u64().unwrap_or(5);
                if number == 598 && self.delayed_header_requests.fetch_add(1, Ordering::AcqRel) == 0
                {
                    tokio::select! {
                        _ = self.release_header.notified() => {}
                        _ = cancel.cancelled() => return Err(TransportError::Cancelled),
                    }
                }
                if number == 23 {
                    // Legacy GraphQL payload without `comments { totalCount }` (simulating a
                    // pre-upgrade cached summary that has no authoritative comment total).
                    return Ok(graphql_ok(serde_json::json!({
                        "repository": {
                            "nameWithOwner": "alice/demo",
                            "databaseId": 10,
                            "pullRequest": {
                                "number": 23,
                                "title": "Legacy cached PR without comments_count",
                                "state": "OPEN",
                                "isDraft": false,
                                "author": { "login": "bob" },
                                "body": "Legacy body text.",
                                "baseRefName": "main",
                                "headRefName": "legacy-branch",
                                "headRef": null,
                                "headRepository": null
                            }
                        }
                    })));
                }
                if number == 3226 {
                    return Ok(graphql_ok(serde_json::json!({
                        "repository": {
                            "nameWithOwner": "fork/widgets", "databaseId": 11,
                            "pullRequest": {"number": 3226, "title": "Preserve explicit resolver overrides", "state": "OPEN",
                                "isDraft": false, "body": "The cross-repository PR destination.", "baseRefName": "main", "headRefName": "resolve",
                                "headRef": null, "headRepository": null}
                        }
                    })));
                }
                let default_pr_author = || {
                    serde_json::json!({
                        "__typename": "User",
                        "login": "bob",
                        "avatarUrl": "https://avatars.githubusercontent.com/u/42",
                        "databaseId": 42
                    })
                };
                let (title, state, draft, body, comments_total, pr_author) = if number == 28 {
                    (
                        "Review with work references",
                        "OPEN",
                        false,
                        "Review below.".to_string(),
                        0,
                        default_pr_author(),
                    )
                } else if matches!(number, 610..=612) {
                    (
                        "Referenced pull request",
                        "OPEN",
                        false,
                        "The pull request destination.".to_string(),
                        0,
                        default_pr_author(),
                    )
                } else if number == 26 {
                    (
                        "Reference timeline",
                        "OPEN",
                        false,
                        "Discussion about route changes.".to_owned(),
                        0,
                        default_pr_author(),
                    )
                } else if number == 22 {
                    (
                        "Empty body draft PR",
                        "OPEN",
                        true,
                        "   ".to_string(),
                        0,
                        default_pr_author(),
                    )
                } else if number == 24 {
                    (
                        "Single-event PR timeline",
                        "OPEN",
                        false,
                        "Single event description.".to_string(),
                        0,
                        default_pr_author(),
                    )
                } else if number == 27 {
                    (
                        "Bot and human timeline polish",
                        "OPEN",
                        false,
                        "PR description for timeline polish.".to_string(),
                        3,
                        serde_json::json!({
                            "__typename": "Bot",
                            "login": "chatgpt-codex-connector",
                            "avatarUrl": BOT_TRANSPARENT_AVATAR_URL,
                            "databaseId": 199175422
                        }),
                    )
                } else {
                    (
                        "Unify Issue and PR reading layout",
                        "MERGED",
                        false,
                        long_pr_markdown(),
                        2,
                        default_pr_author(),
                    )
                };
                let labels = match number {
                    21 => serde_json::json!([]),
                    22 => serde_json::json!([{ "name": "dev", "color": "af67c7" }]),
                    598 => serde_json::json!([
                        { "name": "dev", "color": "af67c7" },
                        { "name": "enhancement", "color": "a2eeef" },
                        { "name": "Agent", "color": "7057ff" },
                        { "name": "Long label for cross-platform reading and interaction" },
                        { "name": "Long label for the narrow pull request header", "color": "invalid" },
                        { "name": "Long label for repository maintenance and compatibility", "color": "0075ca" }
                    ]),
                    _ => serde_json::json!([
                        { "name": "ux-reading-detail-long-label-name", "color": "0075ca", "description": "Reading ergonomics" },
                        { "name": "high-contrast-yellow", "color": "fbca04", "description": "Yellow label contrast check" },
                        { "name": "bug", "color": "d73a4a", "description": "Something is not working" }
                    ]),
                };
                return Ok(graphql_ok(serde_json::json!({
                    "repository": {
                        "nameWithOwner": "alice/demo",
                        "databaseId": 10,
                        "pullRequest": {
                            "number": number,
                            "title": title,
                            "state": state,
                            "isDraft": draft,
                            "createdAt": "2026-11-20T09:30:00Z",
                            "author": pr_author,
                            "body": body,
                            "baseRefName": "main",
                            "headRefName": "feat/ux-reading-detail",
                            "headRef": { "name": "feat/ux-reading-detail" },
                            "headRepository": { "nameWithOwner": "bob/demo" },
                            "labels": { "nodes": labels },
                            "comments": { "totalCount": comments_total },
                            "changedFiles": 12,
                            "additions": 340,
                            "deletions": 85
                        }
                    }
                })));
            }
            if let Ok(payload) =
                serde_json::from_str::<serde_json::Value>(request.body.as_deref().unwrap_or(""))
                && payload["query"]
                    .as_str()
                    .is_some_and(|query| query.starts_with("query TimelineCommitAuthors"))
            {
                let ids = &payload["variables"]["ids"];
                assert_eq!(
                    *ids,
                    serde_json::json!([commit_fixture::NODE, commit_fixture::UNSIGNED_NODE])
                );
                self.commit_requests.fetch_add(1, Ordering::AcqRel);
                if self.hold_commit_authors.load(Ordering::Acquire) {
                    tokio::select! {
                        _ = self.release_commit_authors.notified() => {}
                        _ = cancel.cancelled() => return Err(TransportError::Cancelled),
                    }
                }
                return Ok(graphql_ok(commit_fixture::authors(ids)));
            }
            if request.url.contains("/repos/alice/demo/issues/5/timeline") {
                return Ok(json(
                    200,
                    serde_json::json!([
                        {"event":"review_requested","id":711,"actor":{"login":"bob"},"requested_reviewer":{"login":"carol"},"created_at":"2026-11-21T10:00:00Z"},
                        {
                            "event": "commented",
                            "id": 701,
                            "user": { "id": 22, "login": "carol", "avatar_url": "https://avatars.githubusercontent.com/u/22" },
                            "body": "First long comment with **Markdown** formatting and enough text to verify that the comment header and comment body share the exact same horizontal card inset without double padding.",
                            "created_at": "2026-11-21T10:00:00Z",
                            "updated_at": "2026-11-21T10:00:00Z",
                            "author_association": "MEMBER"
                        },
                        {"event":"reviewed","id":712,"user":{"login":"carol"},"body":"**Approved** after reading the tests.","state":"APPROVED","submitted_at":"2026-11-21T10:00:00Z"},
                        commit_fixture::signed(),
                        commit_fixture::unsigned(),
                        commit_fixture::unknown(),
                        {
                            "event": "commented",
                            "id": 702,
                            "user": { "id": 42, "login": "bob", "avatar_url": "https://avatars.githubusercontent.com/u/42" },
                            "body": "Second comment confirming lazy Files changed loading. Thanks @james-elicx.",
                            "created_at": "2026-11-22T12:00:00Z",
                            "updated_at": "2026-11-22T12:00:00Z",
                            "author_association": "CONTRIBUTOR"
                        },
                        {"event":"reviewed","id":714,"user":{"login":"bob"},"state":"approved","submitted_at":"2026-11-22T12:00:00Z"},
                        {"event":"merged","id":713,"actor":{"login":"alice"},"created_at":"2026-11-22T12:00:00Z"},
                        {"event":"unlabeled","id":715,"actor":{"login":"alice"},"label":{"name":"pending","color":"097cc4"}}
                    ]),
                ));
            }
            if request.url.contains("/repos/alice/demo/issues/26/timeline") {
                return Ok(json(
                    200,
                    serde_json::json!([
                        {"event":"cross-referenced","actor":{"id":42,"login":"bob"},"created_at":"2026-11-21T10:00:00Z",
                            "source":{"type":"issue","issue":{"number":3956,"title":"App Router: preserve smooth scrolling across route changes","state":"closed","state_reason":"completed","html_url":"https://github.com/alice/demo/issues/3956"}}},
                        {"event":"cross-referenced","actor":{"id":22,"login":"carol"},"created_at":"2026-11-21T10:00:00Z",
                            "source":{"type":"issue","issue":{"number":3226,"title":"Preserve explicit resolver overrides","state":"open","pull_request":{"merged_at":null},"repository_url":"https://api.github.com/repos/fork/widgets"}}},
                        {"event":"referenced","id":852,"actor":{"login":"bob"},"commit_id":"abc123","created_at":"2026-11-21T10:00:00Z"},
                        {"event":"cross-referenced","source":{"type":"issue","issue":null}}
                    ]),
                ));
            }
            if request.url.ends_with("/repos/alice/demo/issues/26")
                || request.url.ends_with("/repos/alice/demo/issues/3956")
            {
                let source = request.url.ends_with("/3956");
                return Ok(json(
                    200,
                    serde_json::json!({
                        "id": if source {3957} else {27},
                        "number": if source {3956} else {26},
                        "title": if source {"The referenced issue"} else {"Reference timeline"},
                        "state": if source {"closed"} else {"open"},
                        "body":"Discussion about route changes.", "comments":0, "labels":[],
                        "created_at":"2026-11-21T10:00:00Z", "updated_at":"2026-11-21T10:00:00Z"
                    }),
                ));
            }
            if request
                .url
                .contains("/repos/alice/demo/issues/3956/timeline")
                || request
                    .url
                    .contains("/repos/fork/widgets/issues/3226/timeline")
            {
                return Ok(json(200, serde_json::json!([])));
            }
            if request.url.contains("/repos/alice/demo/issues/22/timeline")
                || request
                    .url
                    .contains("/repos/alice/demo/issues/598/timeline")
            {
                return Ok(json(200, serde_json::json!([])));
            }
            if request.url.contains("/repos/alice/demo/issues/24/timeline") {
                return Ok(json(
                    200,
                    serde_json::json!([
                        {"event":"reopened","id":840,"actor":{"login":"alice"},"created_at":"2026-11-21T10:00:00Z"}
                    ]),
                ));
            }
            if request.url.ends_with("/repos/alice/demo/issues/24") {
                return Ok(json(
                    200,
                    serde_json::json!({
                        "id": 9024,
                        "number": 24,
                        "title": "Single-event issue timeline",
                        "state": "open",
                        "user": { "id": 1, "login": "alice" },
                        "body": "Single event issue body.",
                        "comments": 0,
                        "created_at": "2026-11-20T09:00:00Z",
                        "updated_at": "2026-11-21T10:00:00Z",
                        "labels": []
                    }),
                ));
            }
            if request.url.contains("/repos/alice/demo/issues/25/timeline") {
                if request.url.ends_with("page=2") {
                    return Ok(json(
                        200,
                        serde_json::json!([
                            {"event":"unsubscribed","id":852,"actor":{"login":"bob"}},
                            {"event":"unlabeled","id":853,"actor":{"login":"alice"},"label":{"name":"bug","color":"d73a4a"}},
                            {"event":"assigned","id":854,"actor":{"login":"alice"},"assignee":{"login":"carol"}},
                            {"event":"unassigned","id":855,"actor":{"login":"alice"},"assignee":{"login":"carol"}},
                            {"event":"milestoned","id":856,"actor":{"login":"alice"},"milestone":{"title":"First Release","html_url":"https://github.com/alice/demo/milestone/1"}}
                        ]),
                    ));
                }
                let mut response = json(
                    200,
                    serde_json::json!([
                        {"event":"labeled","id":850,"actor":{"login":"alice"},"label":{"name":"bug","color":"d73a4a"},"created_at":"2026-11-21T10:00:00Z"},
                        {"event":"subscribed","id":851,"actor":{"login":"bob"},"created_at":"2026-11-21T10:05:00Z"}
                    ]),
                );
                response.headers.push((
                    "link".into(),
                    "<https://api.github.com/repos/alice/demo/issues/25/timeline?per_page=30&page=2>; rel=\"next\"".into(),
                ));
                return Ok(response);
            }
            if request.url.ends_with("/repos/alice/demo/issues/25") {
                return Ok(json(
                    200,
                    serde_json::json!({
                        "id": 9025,
                        "number": 25,
                        "title": "Compact consecutive events issue",
                        "state": "open",
                        "user": { "id": 1, "login": "alice" },
                        "body": "Two ordinary events.",
                        "comments": 0,
                        "created_at": "2026-11-20T09:00:00Z",
                        "updated_at": "2026-11-21T10:05:00Z",
                        "labels": []
                    }),
                ));
            }
            if request.url.contains("/repos/alice/demo/issues/27/timeline") {
                return Ok(json(
                    200,
                    serde_json::json!([
                        {"event":"labeled","id":860,"actor":{"login":"alice","type":"User"},"label":{"name":"bug","color":"d73a4a"},"created_at":"2026-11-21T10:00:00Z"},
                        {"event":"mentioned","id":865,"actor":{"login":"alice"}},
                        {
                            "event": "commented",
                            "id": 861,
                            "user": {
                                "id": 199175422,
                                "login": "chatgpt-codex-connector[bot]",
                                "type": "Bot",
                                "avatar_url": BOT_TRANSPARENT_AVATAR_URL
                            },
                            "body": "Codex Review Summary: Completed",
                            "created_at": "2026-11-21T10:05:00Z",
                            "updated_at": "2026-11-21T10:05:00Z",
                            "author_association": "CONTRIBUTOR"
                        },
                        {
                            "event": "commented",
                            "id": 862,
                            "user": {
                                "id": 167837488,
                                "login": "pkg-pr-new[bot]",
                                "type": "Bot",
                                "avatar_url": "https://avatars.githubusercontent.com/in/883463-missing?v=4"
                            },
                            "body": "Preview build ready.",
                            "created_at": "2026-11-21T10:06:00Z",
                            "updated_at": "2026-11-21T10:06:00Z"
                        },
                        {
                            "event": "commented",
                            "id": 863,
                            "user": {
                                "id": 1,
                                "login": "alice",
                                "type": "User",
                                "avatar_url": HUMAN_AVATAR_URL
                            },
                            "body": "Looks good to me, @alice!",
                            "created_at": "2026-11-21T10:07:00Z",
                            "updated_at": "2026-11-21T10:07:00Z",
                            "author_association": "OWNER"
                        },
                        {"event":"closed","id":864,"actor":{"login":"alice","type":"User"},"state_reason":"completed","created_at":"2026-11-21T10:10:00Z"},
                        {"event":"subscribed","id":867,"actor":{"login":"alice"}},
                        {"event":"reopened","id":866,"actor":{"login":"alice"},"created_at":"2026-11-21T10:11:00Z"},
                        {"event":"unlabeled","id":868,"actor":{"login":"alice"},"label":{"name":"bug","color":"d73a4a"}}
                    ]),
                ));
            }
            if request.url.ends_with("/repos/alice/demo/issues/27") {
                return Ok(json(
                    200,
                    serde_json::json!({
                        "id": 9027,
                        "number": 27,
                        "title": "Bot and human timeline polish",
                        "state": "open",
                        "user": {
                            "id": 167837488,
                            "login": "pkg-pr-new[bot]",
                            "type": "Bot",
                            "avatar_url": BOT_TRANSPARENT_AVATAR_URL
                        },
                        "body": "Issue description for timeline polish.",
                        "comments": 3,
                        "created_at": "2026-11-20T09:00:00Z",
                        "updated_at": "2026-11-21T10:10:00Z",
                        "labels": []
                    }),
                ));
            }
            if request.url.contains("/repos/alice/demo/issues/23/timeline") {
                let mut response = json(
                    200,
                    serde_json::json!([
                        {
                            "event": "commented",
                            "id": 801,
                            "user": { "id": 22, "login": "carol" },
                            "body": format!("First page comment on legacy partial PR. Thanks @james-elicx.\n\n{}", "Keep reading the first page before reaching the next cursor.\n\n".repeat(36)),
                            "created_at": "2026-11-21T10:00:00Z",
                            "updated_at": "2026-11-21T10:00:00Z"
                        }
                    ]),
                );
                response.headers.push((
                    "link".into(),
                    "<https://api.github.com/repos/alice/demo/issues/23/timeline?per_page=30&page=2>; rel=\"next\""
                        .into(),
                ));
                return Ok(response);
            }
            self.base.execute(request, cancel).await
        })
    }
}

const BOT_TRANSPARENT_AVATAR_URL: &str =
    "https://avatars.githubusercontent.com/in/1144995-transparent?v=4";
const HUMAN_AVATAR_URL: &str = "https://avatars.githubusercontent.com/u/1-human?v=4";

fn transparent_black_mark_png() -> Vec<u8> {
    let mut img = image::RgbaImage::from_pixel(16, 16, image::Rgba([0, 0, 0, 0]));
    // Opaque black mark in the center with transparent surroundings (like the ChatGPT connector logo).
    for y in 4..12 {
        for x in 4..12 {
            img.put_pixel(x, y, image::Rgba([0, 0, 0, 255]));
        }
    }
    let mut png = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(img)
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    png.into_inner()
}

impl crate::app::avatar::AvatarBytes for ReadingDetailTransport {
    fn load<'a>(
        &'a self,
        url: &'a str,
        max_bytes: usize,
        _cancel: CancellationToken,
    ) -> crate::app::avatar::AvatarBytesFuture<'a> {
        Box::pin(async move {
            let bytes = if url == commit_fixture::AVATAR_URL {
                self.commit_avatar_requests.fetch_add(1, Ordering::AcqRel);
                let mut png = std::io::Cursor::new(Vec::new());
                image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
                    16,
                    16,
                    image::Rgba([35, 150, 95, 255]),
                ))
                .write_to(&mut png, image::ImageFormat::Png)
                .unwrap();
                png.into_inner()
            } else if url == BOT_TRANSPARENT_AVATAR_URL {
                transparent_black_mark_png()
            } else if url == HUMAN_AVATAR_URL {
                let mut png = std::io::Cursor::new(Vec::new());
                image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
                    16,
                    16,
                    image::Rgba([60, 120, 210, 255]),
                ))
                .write_to(&mut png, image::ImageFormat::Png)
                .unwrap();
                png.into_inner()
            } else {
                return Ok((404, Vec::new()));
            };
            assert!(bytes.len() <= max_bytes);
            Ok((200, bytes))
        })
    }
}

fn click_selector(cx: &mut VisualTestContext, selector: &'static str) {
    wait_for_bounds(cx, selector);
    let bounds = cx.debug_bounds(selector).unwrap();
    cx.simulate_click(bounds.center(), gpui::Modifiers::none());
    cx.run_until_parked();
}

fn profile_login(shell: &Entity<Shell>, cx: &mut VisualTestContext) -> Option<String> {
    match shell.read_with(cx, |shell, _| shell.route()) {
        Route::UserProfile { login, .. } => Some(login),
        _ => None,
    }
}

/// The hex a painted color holds, for exact assertions on the rendered frame.
fn hex_of(color: gpui::Hsla) -> u32 {
    let rgba = gpui::Rgba::from(color);
    let channel = |value: f32| (value.clamp(0.0, 1.0) * 255.0).round() as u32;
    (channel(rgba.r) << 16) | (channel(rgba.g) << 8) | channel(rgba.b)
}

/// The actual state chip paints one solid quad whose border color equals its background fill.
fn assert_state_chip_paints_one_solid_fill(
    cx: &mut VisualTestContext,
    selector: &'static str,
    visual: crate::ui::work_item_visuals::StateVisual,
) {
    let bounds = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("missing {selector}"));
    cx.update(|window, cx| {
        // Read the expected fill from the same palette the chip rendered with, so this asserts
        // the painted outcome rather than a duplicated color table.
        let expected_fill = hex_of(
            crate::ui::work_item_visuals::state_chip_palette(visual, &cx.theme().colors).fill,
        );
        let scale = window.scale_factor();
        let expected = bounds.scale(scale);
        let mut painted = false;
        for quad in window.painted_quads() {
            let visible = quad.bounds.intersect(&quad.content_mask.bounds);
            if visible.size.width <= gpui::ScaledPixels(0.0)
                || visible.size.height <= gpui::ScaledPixels(0.0)
            {
                continue;
            }
            let close = |a: f32, b: f32, tolerance: f32| (a - b).abs() <= tolerance * scale;
            if !close(quad.bounds.left().0, expected.left().0, 1.5)
                || !close(quad.bounds.top().0, expected.top().0, 1.5)
                || !close(quad.bounds.size.width.0, expected.size.width.0, 2.0)
                || !close(quad.bounds.size.height.0, expected.size.height.0, 2.0)
            {
                continue;
            }
            // GPUI paints the pill's background and its 1px border as two quads over the same
            // bounds. Both must carry the same semantic color; an old translucent tint would show
            // up here as a different color (or partial alpha).
            if let Some(background) = quad.background.as_solid()
                && background.a > 0.0
            {
                assert_eq!(
                    hex_of(background),
                    expected_fill,
                    "{selector} must paint its solid semantic fill"
                );
                assert_eq!(background.a, 1.0, "{selector} fill must be opaque");
                painted = true;
            }
            if quad.border_color.a > 0.0 {
                assert_eq!(
                    hex_of(quad.border_color),
                    expected_fill,
                    "{selector} border must equal its background"
                );
                painted = true;
            }
        }
        assert!(painted, "{selector} did not paint its own quad");
    });
}

fn open_reading_shell(
    cx: &mut TestAppContext,
    transport: Arc<ReadingDetailTransport>,
) -> (Entity<Shell>, Entity<Accounts>, &mut VisualTestContext) {
    setup(cx);
    let temp = tempfile::tempdir().unwrap();
    let executor = Arc::new(BackgroundExecutor::new(4));
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let accounts = runtime
        .block_on(async {
            AccountService::open(
                AccountDatabaseConfig::at(temp.path().join("accounts.sqlite3")),
                Arc::new(InMemoryCredentialStore::new()),
                Arc::new(GitHubClient::new(
                    GitHubConfig::default(),
                    transport as Arc<dyn Transport>,
                )),
                executor.clone(),
            )
            .await
        })
        .expect("open account service");
    std::mem::forget(temp);
    let runtime = AccountRuntime::new(accounts, executor);
    let (view, cx) = cx.add_window_view(|window, cx| {
        let controller = cx.new(|cx| Accounts::new(Some(Arc::new(runtime)), window, cx));
        cx.set_global(AccountsHandle(controller));
        Shell::new(window, cx)
    });
    let controller = cx.update(|_, cx| cx.global::<AccountsHandle>().0.clone());
    (view, controller, cx)
}

fn conv_comment_total(shell: &Entity<Shell>, cx: &mut VisualTestContext) -> Option<u64> {
    let conversation =
        shell.read_with(cx, |shell, cx| shell.pull_request_conversation_for_test(cx))?;
    conversation.read_with(cx, |view, _| view.proven_complete_comments_count())
}

macro_rules! timeline_row {
    ($id:literal) => {
        (
            $id,
            concat!($id, "-node"),
            concat!($id, "-rail"),
            concat!($id, "-circle"),
            concat!($id, "-rail-top"),
            concat!($id, "-rail-bottom"),
        )
    };
}

macro_rules! assert_timeline_fade {
    ($cx:expr, $rail:literal, top, $visual:expr) => {
        assert_timeline_rail_fade($cx, $rail, concat!($rail, "-fade-top"), true, $visual)
    };
    ($cx:expr, $rail:literal, bottom, $visual:expr) => {
        assert_timeline_rail_fade($cx, $rail, concat!($rail, "-fade-bottom"), false, $visual)
    };
}

fn assert_timeline_geometry(
    cx: &mut VisualTestContext,
    body: &'static str,
    rows: &[(
        &'static str,
        &'static str,
        &'static str,
        &'static str,
        &'static str,
        &'static str,
    )],
) {
    let body_bounds = cx.debug_bounds(body).unwrap();
    let separator = cx.debug_bounds("detail-timeline-separator").unwrap();
    assert_eq!(separator.size.height, gpui::px(1.));
    assert!(separator.top() >= body_bounds.bottom());
    assert!(
        separator.left() < body_bounds.left() && separator.right() > body_bounds.right(),
        "separator ({separator:?}) must extend beyond the reading column ({body_bounds:?})"
    );
    let gap = gpui::px(crate::ui::detail_timeline::EVENT_RAIL_GAP);
    let mut previous_bottom = separator.bottom();
    for (index, &(row, node, rail, circle_sel, rail_top_sel, rail_bottom_sel)) in
        rows.iter().enumerate()
    {
        let bounds = cx
            .debug_bounds(row)
            .unwrap_or_else(|| panic!("missing {row}"));
        let node = cx.debug_bounds(node).unwrap();
        assert!(bounds.top() >= separator.bottom());
        if let Some(circle) = cx.debug_bounds(circle_sel) {
            let rail_top = cx.debug_bounds(rail_top_sel);
            let rail_bottom = cx.debug_bounds(rail_bottom_sel);
            if index == 0 {
                let top = rail_top.unwrap_or_else(|| panic!("missing {row}-rail-top"));
                assert!((top.center().x - node.center().x).abs() <= gpui::px(1.));
                assert!(
                    (top.top() - separator.bottom()).abs() <= gpui::px(1.),
                    "first rail must attach flush to separator at {row}: top={top:?}, sep={separator:?}"
                );
                assert!(
                    ((circle.top() - top.bottom()) - gap).abs() <= gpui::px(0.5),
                    "expected {gap:?} interruption above first circle at {row}: top={top:?}, circle={circle:?}"
                );
            } else if let Some(top) = rail_top {
                assert!((top.center().x - node.center().x).abs() <= gpui::px(1.));
                assert!(
                    (top.top() - previous_bottom).abs() <= gpui::px(1.),
                    "rail-top must continue from previous rail at {row}: top={top:?}, prev={previous_bottom:?}"
                );
                assert!(
                    ((circle.top() - top.bottom()) - gap).abs() <= gpui::px(0.5),
                    "expected {gap:?} interruption above circle at {row}: top={top:?}, circle={circle:?}"
                );
            } else {
                assert!(
                    ((circle.top() - previous_bottom) - gap).abs() <= gpui::px(0.5),
                    "expected {gap:?} interruption between previous rail and circle at {row}: prev={previous_bottom:?}, circle={circle:?}"
                );
            }
            if index + 1 == rows.len() {
                assert!(
                    rail_bottom.is_none(),
                    "last event circle must not draw a trailing rail at {row}: {rail_bottom:?}"
                );
            } else {
                let bottom = rail_bottom.unwrap_or_else(|| panic!("missing {row}-rail-bottom"));
                assert!((bottom.center().x - node.center().x).abs() <= gpui::px(1.));
                assert!(
                    ((bottom.top() - circle.bottom()) - gap).abs() <= gpui::px(0.5),
                    "expected {gap:?} interruption below circle at {row}: circle={circle:?}, bottom={bottom:?}"
                );
                previous_bottom = bottom.bottom();
            }
        } else {
            let rail = cx
                .debug_bounds(rail)
                .unwrap_or_else(|| panic!("missing {rail}"));
            assert!((rail.center().x - node.center().x).abs() <= gpui::px(1.));
            let expected_top = if index == 0 {
                separator.bottom()
            } else {
                previous_bottom
            };
            assert!(
                (rail.top() - expected_top).abs() <= gpui::px(1.),
                "rail gap at {row}: rail={rail:?}, expected_top={expected_top:?}"
            );
            if index + 1 == rows.len() {
                assert!(
                    (rail.bottom() - node.center().y).abs() <= gpui::px(1.),
                    "rail must end on {row}: rail={rail:?}, node={node:?}"
                );
            }
            previous_bottom = rail.bottom();
        }
    }
}

#[gpui::test]
fn timeline_references_paint_in_order_and_open_typed_shell_tabs(cx: &mut TestAppContext) {
    let (shell, accounts, cx) = open_reading_shell(cx, Arc::new(ReadingDetailTransport::new()));
    cx.simulate_resize(gpui::size(gpui::px(1200.), gpui::px(900.)));
    login(&accounts, cx);
    let issue = Route::Issue {
        namespace: "alice".into(),
        name: "demo".into(),
        number: 3956,
    };
    let pr = Route::PullRequest {
        namespace: "fork".into(),
        name: "widgets".into(),
        number: 3226,
    };
    macro_rules! selectors {
        ($prefix:literal) => {
            (
                [
                    concat!($prefix, "-event-cross-referenced-page-1-0-title"),
                    concat!($prefix, "-event-cross-referenced-page-1-0-metadata"),
                    concat!($prefix, "-event-cross-referenced-page-1-0-number"),
                    concat!($prefix, "-event-cross-referenced-page-1-0-reference-avatar"),
                    concat!($prefix, "-event-cross-referenced-page-1-0-state"),
                ],
                [
                    concat!($prefix, "-event-cross-referenced-page-1-1-title"),
                    concat!($prefix, "-event-cross-referenced-page-1-1-metadata"),
                    concat!($prefix, "-event-cross-referenced-page-1-1-number"),
                    concat!($prefix, "-event-cross-referenced-page-1-1-login"),
                    concat!($prefix, "-event-cross-referenced-page-1-1-state"),
                ],
                [
                    concat!($prefix, "-event-referenced-referenced:852"),
                    concat!($prefix, "-event-referenced-referenced:852-login"),
                    concat!($prefix, "-event-referenced-referenced:852-title"),
                ],
                [
                    concat!($prefix, "-event-cross-referenced-page-1-3-unavailable"),
                    concat!($prefix, "-event-cross-referenced-page-1-3-title"),
                    concat!($prefix, "-event-cross-referenced-page-1-3-state"),
                ],
            )
        };
    }
    let mut tabs = None;
    for (selectors, origin) in [
        (
            selectors!("issue"),
            Route::Issue {
                namespace: "alice".into(),
                name: "demo".into(),
                number: 26,
            },
        ),
        (
            selectors!("pr"),
            Route::PullRequest {
                namespace: "alice".into(),
                name: "demo".into(),
                number: 26,
            },
        ),
    ] {
        let navigate = |route, cx: &mut VisualTestContext| {
            cx.update_window_entity(&shell, |shell, window, cx| {
                shell.navigate(route, window, cx)
            });
            cx.run_until_parked();
        };
        navigate(origin.clone(), cx);
        let (
            [
                issue_title,
                issue_metadata,
                issue_number,
                issue_avatar,
                issue_badge,
            ],
            [pr_title, pr_metadata, pr_number, pr_actor, pr_badge],
            [commit, commit_login, commit_title],
            [unavailable, unavailable_title, unavailable_state],
        ) = selectors;
        let bounds = |cx: &mut VisualTestContext, selector: &'static str| {
            cx.debug_bounds(selector)
                .unwrap_or_else(|| panic!("missing {selector}"))
        };
        wait_for_bounds(cx, issue_title);
        let title = bounds(cx, issue_title);
        let metadata = bounds(cx, issue_metadata);
        let number = bounds(cx, issue_number);
        let avatar = bounds(cx, issue_avatar);
        let badge = bounds(cx, issue_badge);
        assert!(metadata.bottom() < title.top() && number.top() >= title.bottom());
        assert!(avatar.left() >= metadata.left() && avatar.bottom() <= metadata.bottom());
        assert!(title.right() < badge.left());
        assert!(number.bottom() < bounds(cx, pr_metadata).top());
        assert!(bounds(cx, pr_number).bottom() < bounds(cx, commit).top());
        assert!(cx.debug_bounds(commit_title).is_none());
        assert!(bounds(cx, unavailable).top() > bounds(cx, commit).bottom());
        assert!(cx.debug_bounds(unavailable_title).is_none());
        assert!(cx.debug_bounds(unavailable_state).is_none());
        assert_state_chip_paints_one_solid_fill(
            cx,
            issue_badge,
            crate::ui::work_item_visuals::StateVisual::Completed,
        );
        assert_state_chip_paints_one_solid_fill(
            cx,
            pr_badge,
            crate::ui::work_item_visuals::StateVisual::Open,
        );

        click_selector(cx, commit_login);
        assert_eq!(
            shell.read_with(cx, |shell, _| shell.route()),
            Route::profile("bob", None)
        );
        navigate(origin.clone(), cx);
        click_selector(cx, issue_title);
        assert_eq!(shell.read_with(cx, |shell, _| shell.route()), issue);
        wait_for_bounds(cx, "issue-detail-body");
        let issue_tab = shell.read_with(cx, |shell, _| shell.active_tab_id());
        navigate(origin.clone(), cx);

        // Focus the adjacent actor without clicking through, then use the next Tab stop.
        let actor = bounds(cx, pr_actor).center();
        let number = bounds(cx, pr_number).center();
        cx.simulate_mouse_down(actor, gpui::MouseButton::Left, gpui::Modifiers::none());
        cx.simulate_mouse_up(number, gpui::MouseButton::Left, gpui::Modifiers::none());
        assert_eq!(shell.read_with(cx, |shell, _| shell.route()), origin);
        assert!(bounds(cx, pr_title).bottom() <= number.y);
        cx.update(|window, cx| window.focus_next(cx));
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        assert_eq!(shell.read_with(cx, |shell, _| shell.route()), pr);
        wait_for_bounds(cx, "pr-conversation-body");
        let opened = (
            issue_tab,
            shell.read_with(cx, |shell, _| shell.active_tab_id()),
        );
        if let Some(tabs) = &tabs {
            assert_eq!(tabs, &opened);
        } else {
            tabs = Some(opened);
        }
    }
}

#[gpui::test]
fn issue_and_pr_share_column_alignment_pinned_tabs_and_routes(cx: &mut TestAppContext) {
    let transport = Arc::new(ReadingDetailTransport::new());
    let (shell, accounts, cx) = open_reading_shell(cx, transport.clone());
    transport.hold_commit_authors.store(true, Ordering::Release);
    accounts.update(cx, |accounts, _| {
        accounts.install_avatar_source(transport.clone())
    });
    cx.simulate_resize(gpui::size(gpui::px(1400.0), gpui::px(900.0)));
    login(&accounts, cx);
    wait_until(&accounts, cx, |accounts| {
        matches!(
            &accounts.snapshot().repositories.preview,
            crate::ui::accounts::RepositoryPreview::Ready(_)
        )
    });

    // 1. Open Issue #42 on wide viewport (1400x900) and record baseline geometry.
    cx.update_window_entity(&shell, |shell, window, cx| {
        shell.navigate(
            Route::Issue {
                namespace: "alice".into(),
                name: "demo".into(),
                number: 42,
            },
            window,
            cx,
        );
    });
    wait_for_bounds(cx, "issue-detail-body");
    wait_for_bounds(cx, "issue-comment-401");
    assert!(cx.debug_bounds("issue-detail-comments-heading").is_none());
    assert_timeline_geometry(
        cx,
        "issue-detail-body",
        &[
            timeline_row!("issue-event-labeled-labeled:410"),
            timeline_row!("issue-comment-401"),
            timeline_row!("issue-event-closed-closed:411"),
        ],
    );
    assert!(cx.debug_bounds("issue-comment-401-avatar").is_some());
    assert!(
        cx.debug_bounds("issue-event-closed-closed:411-login")
            .is_none()
    );
    // The rendered Open chip uses the same solid fill for border and background.
    assert_state_chip_paints_one_solid_fill(
        cx,
        "issue-detail-state",
        crate::ui::work_item_visuals::StateVisual::Open,
    );
    let issue_body_wide = cx.debug_bounds("issue-detail-body").unwrap();
    let issue_title_wide = cx.debug_bounds("issue-detail-title").unwrap();
    let issue_first_block = shell
        .read_with(cx, |shell, cx| {
            shell
                .issue_detail_for_test(cx)
                .and_then(|view| view.read(cx).body_first_block_bounds(cx))
        })
        .expect("painted first Issue Markdown block");
    assert!(
        (issue_first_block.left() - issue_title_wide.left()).abs() <= gpui::px(1.0),
        "Issue Markdown text ({issue_first_block:?}) must start at the same x as the header ({issue_title_wide:?})"
    );
    assert!(
        issue_body_wide.size.width <= gpui::px(920.0),
        "Issue body must stay inside the 920px reading column: {issue_body_wide:?}"
    );
    assert!(
        issue_body_wide.left() > gpui::px(100.0),
        "Issue body must be centered on wide viewports: {issue_body_wide:?}"
    );
    let issue_comment_avatar = cx.debug_bounds("issue-comment-401-avatar").unwrap();
    let issue_event_node = cx
        .debug_bounds("issue-event-labeled-labeled:410-node")
        .unwrap();
    assert!(
        issue_comment_avatar.size.width > issue_event_node.size.height
            && issue_comment_avatar.size.height > issue_event_node.size.height,
        "comment avatar ({issue_comment_avatar:?}) must be larger than event node ({issue_event_node:?})"
    );
    let issue_comment_login = cx.debug_bounds("issue-comment-401-login").unwrap();
    let issue_event_login = cx
        .debug_bounds("issue-event-labeled-labeled:410-login")
        .unwrap();
    assert!(
        issue_comment_login.size.height > issue_event_login.size.height,
        "comment author ({issue_comment_login:?}) must use a larger role than event actor ({issue_event_login:?})"
    );
    let issue_comment_header = cx.debug_bounds("issue-comment-401-header").unwrap();
    let issue_comment_body = cx.debug_bounds("issue-comment-401-body").unwrap();
    assert_eq!(issue_comment_header.left(), issue_comment_body.left());
    assert_eq!(
        issue_comment_header.size.width,
        issue_comment_body.size.width
    );
    assert!(
        issue_comment_body.top() > issue_comment_header.bottom(),
        "comment metadata ({issue_comment_header:?}) must sit above the bordered body ({issue_comment_body:?})"
    );

    // 2. Open long PR #5 with H2 headings, labels, comments, and genuine diff totals.
    cx.update_window_entity(&shell, |shell, window, cx| {
        shell.navigate(
            Route::PullRequest {
                namespace: "alice".into(),
                name: "demo".into(),
                number: 5,
            },
            window,
            cx,
        );
    });
    wait_for_bounds(cx, "pr-conversation-body");
    wait_for_bounds(cx, "pr-comment-701");
    let pr_rows = [
        timeline_row!("pr-event-review_requested-review_requested:711"),
        timeline_row!("pr-comment-701"),
        timeline_row!("pr-event-reviewed-reviewed:712"),
        timeline_row!(
            "pr-event-committed-node:C_kwDOUGJX_toAKDcxMTg0ZjBkYjI1MDM2YTgwYWQwODBiZjQ1NjRiM2U3Mjg0ODZmZTI"
        ),
        timeline_row!("pr-event-committed-node:fixture-unsigned-commit"),
        timeline_row!("pr-event-committed-committed:fixture-unknown"),
        timeline_row!("pr-comment-702"),
        timeline_row!("pr-event-reviewed-reviewed:714"),
        timeline_row!("pr-event-merged-merged:713"),
        timeline_row!("pr-event-unlabeled-unlabeled:715"),
    ];
    assert!(cx.debug_bounds("pr-comments-heading").is_none());
    assert_timeline_geometry(cx, "pr-conversation-body", &pr_rows);
    assert!(
        cx.debug_bounds("pr-event-reviewed-reviewed:712-body")
            .is_some()
    );
    assert_eq!(conv_comment_total(&shell, cx), Some(2));
    for subject in [
        "pr-event-committed-node:C_kwDOUGJX_toAKDcxMTg0ZjBkYjI1MDM2YTgwYWQwODBiZjQ1NjRiM2U3Mjg0ODZmZTI-subject",
        "pr-event-committed-node:fixture-unsigned-commit-subject",
        "pr-event-committed-committed:fixture-unknown-subject",
    ] {
        assert!(cx.debug_bounds(subject).is_some());
    }
    assert!(cx.debug_bounds("pr-event-committed-node:C_kwDOUGJX_toAKDcxMTg0ZjBkYjI1MDM2YTgwYWQwODBiZjQ1NjRiM2U3Mjg0ODZmZTI-verified").is_some());
    assert!(
        cx.debug_bounds("pr-event-committed-node:fixture-unsigned-commit-verified")
            .is_none()
    );
    assert!(
        cx.debug_bounds("pr-event-committed-committed:fixture-unknown-verified")
            .is_none()
    );
    assert_eq!(transport.commit_avatar_requests.load(Ordering::Acquire), 0);
    transport.release_commit_authors.notify_one();
    wait_until(&accounts, cx, |_| {
        transport.commit_avatar_requests.load(Ordering::Acquire) == 1
    });
    assert_eq!(transport.commit_requests.load(Ordering::Acquire), 1);

    // Genuine changed-file totals/+/- appear on the Files changed tab WITHOUT fetching file pages.
    assert_eq!(transport.files_requests(), 0);
    assert!(cx.debug_bounds("pr-tab-files-count").is_some());
    assert!(cx.debug_bounds("pr-tab-files-diffstat").is_some());
    assert!(cx.debug_bounds("pr-conversation-labels").is_some());
    assert!(cx.debug_bounds("pr-conversation-created-at").is_some());

    // The deleted source branch (#5 fixture) keeps its real base/head locator. It must not add
    // the duplicate "Branch deleted" pill, and the comment total belongs to the Conversation tab
    // rather than a second speech-bubble fact in the summary row.
    let base_branch = cx.debug_bounds("pr-conversation-base-branch").unwrap();
    let head_branch = cx.debug_bounds("pr-conversation-head-branch").unwrap();
    let branches = cx.debug_bounds("pr-conversation-branches").unwrap();
    assert!(
        base_branch.right() < head_branch.left(),
        "base ← head keeps its order: {base_branch:?} / {head_branch:?}"
    );
    assert!(
        (branches.right() - head_branch.right()).abs() <= gpui::px(0.5),
        "deleted source branch leaves no second pill or trailing gap: {branches:?} vs {head_branch:?}"
    );
    assert!(
        cx.debug_bounds("pr-conversation-source-unavailable")
            .is_none()
    );
    assert_eq!(conv_comment_total(&shell, cx), Some(2));
    assert!(
        cx.debug_bounds("pr-tab-conversation-count").is_some(),
        "the authoritative comment total stays in the Conversation tab"
    );
    // The Merged chip is one solid GitHub emphasis pill in dark Geek Neutral: its border and
    // background are the same purple, not a pale tint with a separate outline.
    assert_state_chip_paints_one_solid_fill(
        cx,
        "pr-conversation-state",
        crate::ui::work_item_visuals::StateVisual::Merged,
    );

    // Wide column parity with Issue detail (~920px centered column).
    let pr_body_wide = cx.debug_bounds("pr-conversation-body").unwrap();
    let pr_title_wide = cx.debug_bounds("pr-conversation-title").unwrap();
    let pr_first_block = shell
        .read_with(cx, |shell, cx| {
            shell
                .pull_request_conversation_for_test(cx)
                .and_then(|view| view.read(cx).body_first_block_bounds(cx))
        })
        .expect("painted first PR Markdown block");
    assert!(
        (pr_first_block.left() - pr_title_wide.left()).abs() <= gpui::px(1.0),
        "PR Markdown text ({pr_first_block:?}) must start at the same x as the header ({pr_title_wide:?})"
    );
    assert!(
        pr_body_wide.size.width <= gpui::px(920.0),
        "PR body must stay inside the 920px reading column: {pr_body_wide:?}"
    );
    assert!(
        (pr_body_wide.size.width - issue_body_wide.size.width).abs() <= gpui::px(2.0),
        "PR body width ({:?}) should match Issue body width ({:?})",
        pr_body_wide.size.width,
        issue_body_wide.size.width
    );

    // Comment metadata sits above the bordered body and shares exact horizontal bounds.
    let comment_header = cx.debug_bounds("pr-comment-701-header").unwrap();
    let comment_body = cx.debug_bounds("pr-comment-701-body").unwrap();
    assert_eq!(comment_header.left(), comment_body.left());
    assert_eq!(comment_header.size.width, comment_body.size.width);
    assert!(
        comment_body.top() > comment_header.bottom(),
        "PR comment metadata ({comment_header:?}) must sit above the bordered body ({comment_body:?})"
    );

    // Shared PR tabs sit below context/header.
    let pr_title_before = cx.debug_bounds("pr-conversation-title").unwrap();
    let pr_summary_before = cx.debug_bounds("pr-conversation-summary").unwrap();
    let pr_tabs_before = cx.debug_bounds("pr-tabs").unwrap();
    assert!(
        pr_tabs_before.top() >= pr_summary_before.bottom(),
        "PR tabs ({pr_tabs_before:?}) must appear below context/summary ({pr_summary_before:?})"
    );

    // Scroll PR Conversation and verify header + tabs remain pinned while body moves upward.
    let conv_entity = shell
        .read_with(cx, |shell, cx| shell.pull_request_conversation_for_test(cx))
        .expect("mounted conversation view");
    let max_scroll = conv_entity.read_with(cx, |view, _| view.max_scroll_offset());
    assert!(
        max_scroll.y > gpui::px(0.0),
        "long H2 PR fixture should be scrollable"
    );
    let target_offset = gpui::point(gpui::px(0.0), -gpui::px(220.0).min(max_scroll.y));
    conv_entity.update(cx, |view, cx| {
        view.set_scroll_offset(target_offset);
        cx.notify();
    });
    cx.run_until_parked();

    let pr_title_scrolled = cx.debug_bounds("pr-conversation-title").unwrap();
    let pr_tabs_scrolled = cx.debug_bounds("pr-tabs").unwrap();
    let pr_body_scrolled = cx.debug_bounds("pr-conversation-body").unwrap();
    assert_eq!(pr_title_scrolled.top(), pr_title_before.top());
    assert_eq!(pr_tabs_scrolled.top(), pr_tabs_before.top());
    assert!(
        pr_body_scrolled.top() < pr_body_wide.top(),
        "scrolling Conversation must move body upward while keeping tabs pinned"
    );

    // Switch to Files changed: title & tabs remain visible, lazy file load runs once.
    click_selector(cx, "pr-tab-files-changed");
    wait_for_bounds(cx, "pr-file-0");
    assert_eq!(transport.files_requests(), 1);
    assert!(
        cx.debug_bounds("pr-conversation-title").is_some(),
        "PR title must remain visible on Files changed"
    );
    assert!(cx.debug_bounds("pr-conversation-state").is_some());
    assert!(cx.debug_bounds("pr-tab-conversation").is_some());
    assert!(cx.debug_bounds("pr-tab-files-changed").is_some());

    // Return to Conversation: prior scroll offset & comments survive, no second files fetch.
    click_selector(cx, "pr-tab-conversation");
    wait_for_bounds(cx, "pr-conversation-body");
    assert_eq!(transport.files_requests(), 1);
    let restored_offset = conv_entity.read_with(cx, |view, _| view.scroll_offset());
    assert!(
        restored_offset.y < gpui::px(0.0),
        "prior Conversation scroll position must survive Files changed round-trip: {restored_offset:?}"
    );

    // The avatar suppresses painting outside the viewport. Scroll its row into view
    // before checking the avatar itself, then check the timeline at the narrow width.
    let first_comment_y = cx.debug_bounds("pr-comment-701").unwrap().top();
    let reading_top = cx.debug_bounds("pr-tabs").unwrap().bottom() + gpui::px(64.);
    conv_entity.update(cx, |view, cx| {
        let max = view.max_scroll_offset().y;
        let target =
            (restored_offset.y - (first_comment_y - reading_top)).clamp(-max, gpui::px(0.));
        view.set_scroll_offset(gpui::point(gpui::px(0.), target));
        cx.notify();
    });
    wait_for_bounds(cx, "pr-comment-701-avatar");

    // Narrow viewport (760x700) + Dark/Light theme toggle without overflow.
    cx.simulate_resize(gpui::size(gpui::px(760.0), gpui::px(700.0)));
    cx.run_until_parked();
    for mode in [Mode::Dark, Mode::Light] {
        cx.update(|_, cx| {
            Theme::set_mode(mode, cx);
        });
        cx.run_until_parked();
        conv_entity.update(cx, |view, cx| {
            view.set_scroll_offset(gpui::point(gpui::px(0.), -view.max_scroll_offset().y));
            cx.notify();
        });
        cx.run_until_parked();
        assert_state_chip_paints_one_solid_fill(
            cx,
            "pr-conversation-state",
            crate::ui::work_item_visuals::StateVisual::Merged,
        );
        let narrow_body = cx.debug_bounds("pr-conversation-body").unwrap();
        assert_timeline_geometry(cx, "pr-conversation-body", &pr_rows);
        assert_event_circle_paints_solid_borderless_surface(
            cx,
            "pr-event-reviewed-reviewed:714-circle",
            StateVisual::Open,
        );
        assert_event_circle_paints_solid_borderless_surface(
            cx,
            "pr-event-merged-merged:713-circle",
            StateVisual::Merged,
        );
        assert_timeline_fade!(cx, "pr-comment-702-rail", bottom, StateVisual::Open);
        assert_timeline_fade!(
            cx,
            "pr-event-reviewed-reviewed:714-rail-bottom",
            top,
            StateVisual::Open
        );
        assert_timeline_fade!(
            cx,
            "pr-event-reviewed-reviewed:714-rail-bottom",
            bottom,
            StateVisual::Merged
        );
        assert_timeline_fade!(
            cx,
            "pr-event-merged-merged:713-rail-bottom",
            top,
            StateVisual::Merged
        );
        let subject = cx
            .debug_bounds("pr-event-committed-node:fixture-unsigned-commit-subject")
            .unwrap();
        assert!(subject.right() <= narrow_body.right());
        assert!(subject.size.width > gpui::px(0.));
        assert!(cx.debug_bounds("pr-comment-701").unwrap().right() <= gpui::px(760.0));
        assert!(
            narrow_body.right() <= gpui::px(760.0),
            "PR body must fit narrow viewport in {mode:?}: {narrow_body:?}"
        );

        let review = cx
            .debug_bounds("pr-event-reviewed-reviewed:712-circle")
            .unwrap();
        let tabs = cx.debug_bounds("pr-tabs").unwrap();
        let shift = tabs.bottom() + gpui::px(48.) - review.top();
        conv_entity.update(cx, |view, cx| {
            let offset =
                (view.scroll_offset().y + shift).clamp(-view.max_scroll_offset().y, gpui::px(0.));
            view.set_scroll_offset(gpui::point(gpui::px(0.), offset));
            cx.notify();
        });
        cx.run_until_parked();
        assert_event_circle_paints_solid_borderless_surface(
            cx,
            "pr-event-reviewed-reviewed:712-circle",
            StateVisual::Open,
        );
        assert_timeline_fade!(
            cx,
            "pr-event-reviewed-reviewed:712-rail-top",
            bottom,
            StateVisual::Open
        );
        assert_timeline_fade!(
            cx,
            "pr-event-reviewed-reviewed:712-rail-bottom",
            top,
            StateVisual::Open
        );
        assert!(
            cx.debug_bounds("pr-event-committed-committed:fixture-unknown-rail-bottom-fade-top")
                .is_none()
        );
    }

    // Empty-body Draft PR #22 keeps the description and separator in the reading flow.
    cx.update_window_entity(&shell, |shell, window, cx| {
        shell.navigate(
            Route::PullRequest {
                namespace: "alice".into(),
                name: "demo".into(),
                number: 22,
            },
            window,
            cx,
        );
    });
    wait_for_bounds(cx, "pr-conversation-empty-body");
    wait_for_bounds(cx, "pr-comments-empty");
    assert!(cx.debug_bounds("pr-comments-heading").is_none());
    assert!(
        cx.debug_bounds("detail-timeline-separator").unwrap().top()
            >= cx
                .debug_bounds("pr-conversation-empty-body")
                .unwrap()
                .bottom()
    );
    assert!(cx.debug_bounds("pr-conversation-title").is_some());
    assert!(cx.debug_bounds("pr-tabs").is_some());

    // Real routes: clicking PR repo link opens Route::Repository, author link opens UserProfile.
    click_selector(cx, "pr-conversation-repo-link");
    assert_eq!(
        shell.read_with(cx, |shell, _| shell.route()),
        Route::Repository {
            namespace: "alice".into(),
            name: "demo".into(),
        }
    );
    cx.update_window_entity(&shell, |shell, window, cx| {
        shell.navigate(
            Route::PullRequest {
                namespace: "alice".into(),
                name: "demo".into(),
                number: 5,
            },
            window,
            cx,
        );
    });
    wait_for_bounds(cx, "pr-conversation-author-login");
    click_selector(cx, "pr-conversation-author-login");
    assert!(matches!(
        shell.read_with(cx, |shell, _| shell.route()),
        Route::UserProfile { login, .. } if login == "bob"
    ));
}

#[gpui::test]
fn pr_cached_refresh_failure_surfaces_above_body_and_replays_timeline_references(
    cx: &mut TestAppContext,
) {
    setup(cx);
    let temp = tempfile::tempdir().unwrap();
    let clock = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let store = CacheStore::open(CacheConfig::at(temp.path().join("cache"))).unwrap();
    let credentials = Arc::new(InMemoryCredentialStore::new());
    let transport = Arc::new(ReadingDetailTransport::new());

    let make_runtime = || {
        let executor = Arc::new(BackgroundExecutor::new(4));
        let service = clock
            .block_on(open_accounts_with_cache(
                AccountDatabaseConfig::at(temp.path().join("accounts.sqlite3")),
                credentials.clone(),
                Arc::new(GitHubClient::new(
                    GitHubConfig::default(),
                    transport.clone(),
                )),
                executor.clone(),
                Ok(store.clone()),
            ))
            .unwrap();
        Arc::new(AccountRuntime::new(service, executor))
    };

    let first = make_runtime();
    clock
        .block_on(
            first
                .accounts
                .login(Pat::from_str("synthetic-alice-detail")),
        )
        .unwrap();
    {
        let (shell, cx) = cx.add_window_view(|window, cx| {
            let controller = cx.new(|cx| Accounts::new(Some(first.clone()), window, cx));
            cx.set_global(AccountsHandle(controller));
            Shell::new(window, cx)
        });
        cx.simulate_resize(gpui::size(gpui::px(1200.0), gpui::px(800.0)));
        cx.update_window_entity(&shell, |shell, window, cx| {
            shell.navigate(
                Route::PullRequest {
                    namespace: "alice".into(),
                    name: "demo".into(),
                    number: 26,
                },
                window,
                cx,
            );
        });
        wait_for_bounds(cx, "pr-event-cross-referenced-page-1-1-title");
    }
    clock.block_on(first.accounts.close()).unwrap();

    // Go offline and reopen: cached body appears and refresh failure appears NEAR THE TOP above body.
    transport.offline.store(true, Ordering::Release);
    let second = make_runtime();
    {
        let (shell, cx) = cx.add_window_view(|window, cx| {
            let controller = cx.new(|cx| Accounts::new(Some(second.clone()), window, cx));
            cx.set_global(AccountsHandle(controller));
            Shell::new(window, cx)
        });
        cx.simulate_resize(gpui::size(gpui::px(1200.0), gpui::px(800.0)));
        cx.update_window_entity(&shell, |shell, window, cx| {
            shell.navigate(
                Route::PullRequest {
                    namespace: "alice".into(),
                    name: "demo".into(),
                    number: 26,
                },
                window,
                cx,
            );
        });
        wait_for_bounds(cx, "pr-conversation-body");
        wait_for_bounds(cx, "compact-failed-Cached · Pull request refresh failed");
        let failure = cx
            .debug_bounds("compact-failed-Cached · Pull request refresh failed")
            .unwrap();
        let body = cx.debug_bounds("pr-conversation-body").unwrap();
        assert!(
            failure.bottom() <= body.top(),
            "cached refresh failure ({failure:?}) must appear near the top above body ({body:?})"
        );
        // Activity revalidation settles separately and adds feedback above the event links.
        wait_for_bounds(cx, "pr-comments-cached");
        wait_for_bounds(cx, "pr-event-cross-referenced-page-1-1-title");
        assert_state_chip_paints_one_solid_fill(
            cx,
            "pr-event-cross-referenced-page-1-1-state",
            crate::ui::work_item_visuals::StateVisual::Open,
        );
        click_selector(cx, "pr-event-cross-referenced-page-1-1-title");
        assert_eq!(
            shell.read_with(cx, |shell, _| shell.route()),
            Route::PullRequest {
                namespace: "fork".into(),
                name: "widgets".into(),
                number: 3226
            }
        );
    }
    clock.block_on(second.accounts.close()).unwrap();
}

#[gpui::test]
fn legacy_partial_cached_pr_omits_unqualified_count_badge_while_known_zero_shows_it(
    cx: &mut TestAppContext,
) {
    setup(cx);
    let temp = tempfile::tempdir().unwrap();
    let clock = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let store = CacheStore::open(CacheConfig::at(temp.path().join("cache"))).unwrap();
    let credentials = Arc::new(InMemoryCredentialStore::new());
    let transport = Arc::new(ReadingDetailTransport::new());

    let make_runtime = || {
        let executor = Arc::new(BackgroundExecutor::new(4));
        let service = clock
            .block_on(open_accounts_with_cache(
                AccountDatabaseConfig::at(temp.path().join("accounts.sqlite3")),
                credentials.clone(),
                Arc::new(GitHubClient::new(
                    GitHubConfig::default(),
                    transport.clone(),
                )),
                executor.clone(),
                Ok(store.clone()),
            ))
            .unwrap();
        Arc::new(AccountRuntime::new(service, executor))
    };

    // 1. Online read of legacy PR #23 (no comments_count, paginated page 1 with rel=next)
    //    omits the unqualified count badge while partial, and caches the partial replay.
    let first = make_runtime();
    clock
        .block_on(
            first
                .accounts
                .login(Pat::from_str("synthetic-alice-partial")),
        )
        .unwrap();
    {
        let (shell, cx) = cx.add_window_view(|window, cx| {
            let controller = cx.new(|cx| Accounts::new(Some(first.clone()), window, cx));
            cx.set_global(AccountsHandle(controller));
            Shell::new(window, cx)
        });
        cx.simulate_resize(gpui::size(gpui::px(1200.0), gpui::px(800.0)));
        cx.update_window_entity(&shell, |shell, window, cx| {
            shell.navigate(
                Route::PullRequest {
                    namespace: "alice".into(),
                    name: "demo".into(),
                    number: 23,
                },
                window,
                cx,
            );
        });
        wait_for_bounds(cx, "pr-comment-801");
        assert!(
            cx.debug_bounds("pr-tab-conversation-count").is_none(),
            "paginated legacy PR without authoritative total must omit unqualified count badge"
        );
    }
    clock.block_on(first.accounts.close()).unwrap();

    // 2. Offline reopen of legacy partial PR #23 still omits the unqualified count badge.
    transport.offline.store(true, Ordering::Release);
    let second = make_runtime();
    {
        let (shell, cx) = cx.add_window_view(|window, cx| {
            let controller = cx.new(|cx| Accounts::new(Some(second.clone()), window, cx));
            cx.set_global(AccountsHandle(controller));
            Shell::new(window, cx)
        });
        cx.simulate_resize(gpui::size(gpui::px(1200.0), gpui::px(800.0)));
        cx.update_window_entity(&shell, |shell, window, cx| {
            shell.navigate(
                Route::PullRequest {
                    namespace: "alice".into(),
                    name: "demo".into(),
                    number: 23,
                },
                window,
                cx,
            );
        });
        wait_for_bounds(cx, "pr-comment-801");
        wait_for_bounds(cx, "pr-comments-partial");
        assert!(
            cx.debug_bounds("pr-tab-conversation-count").is_none(),
            "offline partial legacy replay must not advertise loaded prefix as total"
        );

        // 3. Genuine known zero (PR #22 with comments.totalCount == 0 and empty list) DOES show badge.
        transport.offline.store(false, Ordering::Release);
        cx.update_window_entity(&shell, |shell, window, cx| {
            shell.navigate(
                Route::PullRequest {
                    namespace: "alice".into(),
                    name: "demo".into(),
                    number: 22,
                },
                window,
                cx,
            );
        });
        wait_for_bounds(cx, "pr-conversation-empty-body");
        wait_for_bounds(cx, "pr-comments-empty");
        assert!(
            cx.debug_bounds("pr-tab-conversation-count").is_some(),
            "genuine known zero comments must display the count badge"
        );
    }
    clock.block_on(second.accounts.close()).unwrap();
}

/// The band covers the selected tab's own box, allowing the sub-pixel difference between a layout
/// box and the device-pixel-rounded band painted from it.
fn assert_band_covers(
    band: gpui::Bounds<gpui::Pixels>,
    tab: gpui::Bounds<gpui::Pixels>,
    label: &str,
) {
    let tolerance = gpui::px(0.5);
    assert!(
        (band.left() - tab.left()).abs() <= tolerance
            && (band.size.width - tab.size.width).abs() <= tolerance,
        "{label}: the band must cover the tab ({band:?} vs {tab:?})"
    );
}

/// The band the shared strip last painted, once it has settled under `tab`.
fn settled_band(
    shell: &Entity<Shell>,
    tab: &'static str,
    cx: &mut VisualTestContext,
) -> gpui::Bounds<gpui::Pixels> {
    for _ in 0..400 {
        if let (Some(band), Some(bounds)) = (
            shell.read_with(cx, |shell, cx| shell.pull_request_tab_band_for_test(cx)),
            cx.debug_bounds(tab),
        ) && (band.left() - bounds.left()).abs() <= gpui::px(0.5)
            && (band.size.width - bounds.size.width).abs() <= gpui::px(0.5)
            && (band.bottom() - bounds.bottom()).abs() <= gpui::px(0.5)
        {
            return band;
        }
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    panic!("the tab band did not settle under {tab}");
}

/// Conversation / Files changed are the repository page's own content strip: one row, one baseline,
/// the shared animated band under the selected tab, count and diff stats inside their tab. Switching
/// by pointer or keyboard keeps the read state and never refetches the changed files.
#[gpui::test]
fn pr_subview_tabs_use_the_shared_strip_and_keep_their_state(cx: &mut TestAppContext) {
    let transport = Arc::new(ReadingDetailTransport::new());
    let (shell, accounts, cx) = open_reading_shell(cx, transport.clone());
    cx.simulate_resize(gpui::size(gpui::px(1200.0), gpui::px(900.0)));
    login(&accounts, cx);
    wait_until(&accounts, cx, |accounts| {
        matches!(
            &accounts.snapshot().repositories.preview,
            crate::ui::accounts::RepositoryPreview::Ready(_)
        )
    });
    cx.update_window_entity(&shell, |shell, window, cx| {
        shell.navigate(
            Route::PullRequest {
                namespace: "alice".into(),
                name: "demo".into(),
                number: 5,
            },
            window,
            cx,
        );
    });
    wait_for_bounds(cx, "pr-conversation-body");
    wait_for_bounds(cx, "pr-tabs");

    let header = cx.debug_bounds("pr-pinned-header").unwrap();
    let strip = cx.debug_bounds("pr-tabs").unwrap();
    let conversation = cx.debug_bounds("pr-tab-conversation").unwrap();
    let files = cx.debug_bounds("pr-tab-files-changed").unwrap();
    // One row: both tabs share a top and a bottom, and stay inside the strip.
    assert_eq!(conversation.top(), files.top(), "one tab row");
    assert_eq!(conversation.bottom(), files.bottom(), "one tab row");
    assert!(conversation.left() < files.left(), "tabs keep their order");
    for tab in [conversation, files] {
        assert!(
            tab.top() >= strip.top() && tab.bottom() <= strip.bottom(),
            "tab {tab:?} stays inside the strip {strip:?}"
        );
    }
    // The one baseline is the pinned header's own bottom border; the band rests on it.
    let band = settled_band(&shell, "pr-tab-conversation", cx);
    assert_band_covers(band, conversation, "selected Conversation tab");
    let gap = header.bottom() - band.bottom();
    assert!(
        gap >= gpui::px(0.0) && gap <= gpui::px(1.01),
        "the band rests on the header's single baseline (gap {gap:?})"
    );
    // The title stays above the strip and the strip above the scrolling subview.
    let title = cx.debug_bounds("pr-conversation-title").unwrap();
    let body = cx.debug_bounds("pr-conversation-body").unwrap();
    assert!(title.bottom() <= strip.top(), "title stays above the tabs");
    assert!(strip.bottom() <= body.top(), "tabs stay above the body");
    // Counts and diff stats belong inside their tab on wide and narrow windows.
    for selector in [
        "pr-tab-conversation-count",
        "pr-tab-files-count",
        "pr-tab-files-diffstat",
    ] {
        let bounds = cx.debug_bounds(selector).unwrap();
        let owner = cx.debug_bounds("pr-tab-files-changed").unwrap();
        assert!(
            bounds.top() >= owner.top()
                && bounds.bottom() <= owner.bottom()
                && bounds.right() <= owner.right(),
            "{selector} stays inside its tab: {bounds:?} vs {owner:?}"
        );
    }

    // Files changed loads once on first selection and the band moves to it.
    click_selector(cx, "pr-tab-files-changed");
    wait_for_bounds(cx, "pr-file-0");
    assert_eq!(transport.files_requests(), 1);
    assert_eq!(cx.debug_bounds("pr-pinned-header"), Some(header));
    assert_eq!(cx.debug_bounds("pr-tabs"), Some(strip));
    assert!(cx.debug_bounds("pr-conversation-labels").is_some());
    let files_selected = cx.debug_bounds("pr-tab-files-changed").unwrap();
    let band = settled_band(&shell, "pr-tab-files-changed", cx);
    assert_band_covers(band, files_selected, "selected Files changed tab");

    // Keyboard: the focused tab's neighbours select without a second files fetch.
    cx.simulate_keystrokes("left");
    wait_for_bounds(cx, "pr-conversation-body");
    assert_eq!(
        transport.files_requests(),
        1,
        "returning to Conversation must not refetch changed files"
    );
    let band = settled_band(&shell, "pr-tab-conversation", cx);
    let conversation_now = cx.debug_bounds("pr-tab-conversation").unwrap();
    assert_band_covers(band, conversation_now, "keyboard-selected Conversation tab");
    cx.simulate_keystrokes("right");
    wait_for_bounds(cx, "pr-file-0");
    assert_eq!(
        transport.files_requests(),
        1,
        "keyboard selection reuses the already read file page"
    );

    // Narrow window: the stats still live inside the tab and inside the window.
    cx.simulate_resize(gpui::size(gpui::px(760.0), gpui::px(700.0)));
    cx.run_until_parked();
    let tab = cx.debug_bounds("pr-tab-files-changed").unwrap();
    for selector in ["pr-tab-files-count", "pr-tab-files-diffstat"] {
        let bounds = cx.debug_bounds(selector).unwrap();
        assert!(
            bounds.left() >= tab.left() && bounds.right() <= tab.right().min(gpui::px(760.0)),
            "{selector} stays legible inside its tab at 760px: {bounds:?}"
        );
    }
    assert_eq!(transport.files_requests(), 1);
}

#[gpui::test]
fn pr_subview_tabs_share_wrapped_labels_when_files_opens_before_the_summary(
    cx: &mut TestAppContext,
) {
    let transport = Arc::new(ReadingDetailTransport::new());
    let (shell, accounts, cx) = open_reading_shell(cx, transport.clone());
    cx.simulate_resize(gpui::size(gpui::px(760.), gpui::px(900.)));
    login(&accounts, cx);
    wait_until(&accounts, cx, |accounts| {
        matches!(
            &accounts.snapshot().repositories.preview,
            crate::ui::accounts::RepositoryPreview::Ready(_)
        )
    });
    let open = |cx: &mut VisualTestContext, number| {
        cx.update_window_entity(&shell, |shell, window, cx| {
            shell.navigate(
                Route::PullRequest {
                    namespace: "alice".into(),
                    name: "demo".into(),
                    number,
                },
                window,
                cx,
            );
        });
    };
    let geometry = |cx: &mut VisualTestContext| {
        [
            "pr-pinned-header",
            "pr-tabs",
            "pr-conversation-title",
            "pr-conversation-labels",
            "pr-conversation-label-0",
            "pr-conversation-label-5",
        ]
        .map(|selector| cx.debug_bounds(selector))
    };

    open(cx, 598);
    wait_for_bounds(cx, "pr-tab-files-changed");
    assert_eq!(transport.files_requests(), 0);
    click_selector(cx, "pr-tab-files-changed");
    wait_for_bounds(cx, "pr-diff-row-1");
    assert!(cx.debug_bounds("pr-conversation-title").is_none());
    assert_eq!(transport.delayed_header_requests.load(Ordering::Acquire), 1);
    transport.release_header.notify_one();
    // A hidden Conversation publishes via its GPUI timer. Advance virtual time while
    // the separate transport executor finishes the released request.
    for _ in 0..400 {
        cx.executor().advance_clock(Duration::from_millis(16));
        cx.run_until_parked();
        if cx.debug_bounds("pr-conversation-label-5").is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    let files_header = geometry(cx);
    let first = files_header[4].expect("dev rendered while Files is active");
    let last = files_header[5].expect("all wrapped labels rendered while Files is active");
    assert!(first.top() < last.top());
    let view = shell
        .read_with(cx, |shell, cx| shell.pull_request_conversation_for_test(cx))
        .unwrap();
    view.read_with(cx, |view, _| {
        let labels = &view.summary().unwrap().labels;
        assert_eq!(labels.len(), 6);
        assert_eq!(labels[0].name, "dev");
        assert_eq!(labels[0].color.as_deref(), Some("af67c7"));
    });
    assert!(cx.debug_bounds("pr-conversation-body").is_none());

    // The bounded diff can move through the patch while the header stays pinned.
    click_selector(cx, "pr-toggle-navigator");
    let position = cx.debug_bounds("pr-diff-viewport").unwrap().center();
    cx.simulate_mouse_move(position, None, gpui::Modifiers::none());
    for (delta, row) in [(-1700., "pr-diff-row-100"), (-20_000., "pr-diff-row-200")] {
        cx.simulate_event(gpui::ScrollEvent {
            position,
            delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(delta))),
            modifiers: gpui::Modifiers::none(),
            touch_phase: Default::default(),
            source: gpui::ScrollSource::Pointer,
        });
        wait_for_bounds(cx, row);
        assert_eq!(geometry(cx), files_header);
    }

    click_selector(cx, "pr-tab-conversation");
    wait_for_bounds(cx, "pr-conversation-body");
    assert_eq!(geometry(cx), files_header);
    click_selector(cx, "pr-tab-files-changed");
    wait_for_bounds(cx, "pr-diff-row-200");
    assert_eq!(transport.files_requests(), 1);
    click_selector(cx, "tab-refresh");
    assert_eq!(geometry(cx), files_header);
    wait_until(&accounts, cx, |_| transport.files_requests() == 2);
    wait_for_gone(cx, "tab-refresh-spinner");
    assert_eq!(geometry(cx), files_header);
    assert_eq!(transport.delayed_header_requests.load(Ordering::Acquire), 1);

    for (number, has_label) in [(21, false), (22, true)] {
        open(cx, number);
        wait_for_bounds(cx, "pr-conversation-title");
        let conversation_header = geometry(cx);
        assert_eq!(conversation_header[3].is_some(), has_label);
        assert_eq!(conversation_header[4].is_some(), has_label);
        assert!(conversation_header[5].is_none());
        click_selector(cx, "pr-tab-files-changed");
        wait_for_bounds(cx, "pr-files-empty");
        assert_eq!(geometry(cx), conversation_header);
    }
}

#[gpui::test]
fn single_event_timeline_attaches_rail_to_extended_divider_and_empty_omits_rail(
    cx: &mut TestAppContext,
) {
    let transport = Arc::new(ReadingDetailTransport::new());
    let (shell, accounts, cx) = open_reading_shell(cx, transport);
    cx.simulate_resize(gpui::size(gpui::px(1200.0), gpui::px(800.0)));
    login(&accounts, cx);
    wait_until(&accounts, cx, |accounts| {
        matches!(
            &accounts.snapshot().repositories.preview,
            crate::ui::accounts::RepositoryPreview::Ready(_)
        )
    });

    // 1. Single-event Issue #24: extended divider + rail from separator to single node.
    cx.update_window_entity(&shell, |shell, window, cx| {
        shell.navigate(
            Route::Issue {
                namespace: "alice".into(),
                name: "demo".into(),
                number: 24,
            },
            window,
            cx,
        );
    });
    wait_for_bounds(cx, "issue-event-reopened-reopened:840");
    assert_timeline_geometry(
        cx,
        "issue-detail-body",
        &[timeline_row!("issue-event-reopened-reopened:840")],
    );
    assert_timeline_fade!(
        cx,
        "issue-event-reopened-reopened:840-rail-top",
        bottom,
        StateVisual::Open
    );
    assert!(
        cx.debug_bounds("issue-event-reopened-reopened:840-rail-bottom-fade-top")
            .is_none()
    );

    // 2. Single-event PR #24: extended divider + rail from separator to single node.
    cx.update_window_entity(&shell, |shell, window, cx| {
        shell.navigate(
            Route::PullRequest {
                namespace: "alice".into(),
                name: "demo".into(),
                number: 24,
            },
            window,
            cx,
        );
    });
    wait_for_bounds(cx, "pr-event-reopened-reopened:840");
    assert_timeline_geometry(
        cx,
        "pr-conversation-body",
        &[timeline_row!("pr-event-reopened-reopened:840")],
    );
    assert_timeline_fade!(
        cx,
        "pr-event-reopened-reopened:840-rail-top",
        bottom,
        StateVisual::Open
    );
    assert!(
        cx.debug_bounds("pr-event-reopened-reopened:840-rail-bottom-fade-top")
            .is_none()
    );

    // 3. Consecutive ordinary events on Issue #25 stay compact (pitch <= 36px vs old 44px).
    cx.update_window_entity(&shell, |shell, window, cx| {
        shell.navigate(
            Route::Issue {
                namespace: "alice".into(),
                name: "demo".into(),
                number: 25,
            },
            window,
            cx,
        );
    });
    // The compact first page fits, so the rendered viewport continues without input.
    wait_for_bounds(cx, "issue-event-milestoned-milestoned:856-object");
    assert!(
        cx.debug_bounds("issue-event-subscribed-subscribed:851-node")
            .is_none()
    );
    assert!(
        cx.debug_bounds("issue-event-unsubscribed-unsubscribed:852-node")
            .is_none()
    );
    assert!(
        cx.debug_bounds("issue-event-unassigned-unassigned:855-object")
            .is_some()
    );
    assert_timeline_geometry(
        cx,
        "issue-detail-body",
        &[
            timeline_row!("issue-event-labeled-labeled:850"),
            timeline_row!("issue-event-unlabeled-unlabeled:853"),
            timeline_row!("issue-event-assigned-assigned:854"),
            timeline_row!("issue-event-unassigned-unassigned:855"),
            timeline_row!("issue-event-milestoned-milestoned:856"),
        ],
    );
    let first_node = cx
        .debug_bounds("issue-event-labeled-labeled:850-node")
        .unwrap();
    let second_node = cx
        .debug_bounds("issue-event-unlabeled-unlabeled:853-node")
        .unwrap();
    let pitch = second_node.center().y - first_node.center().y;
    assert!(
        pitch <= gpui::px(36.0),
        "ordinary event rows must stay moderately dense (pitch={pitch:?})"
    );

    click_selector(cx, "issue-event-assigned-assigned:854-object");
    assert_eq!(profile_login(&shell, cx).as_deref(), Some("carol"));

    // 4. Empty PR #22: extended divider remains, no orphan rail rendered.
    cx.update_window_entity(&shell, |shell, window, cx| {
        shell.navigate(
            Route::PullRequest {
                namespace: "alice".into(),
                name: "demo".into(),
                number: 22,
            },
            window,
            cx,
        );
    });
    wait_for_bounds(cx, "pr-conversation-empty-body");
    wait_for_bounds(cx, "pr-comments-empty");
    let empty_body = cx.debug_bounds("pr-conversation-empty-body").unwrap();
    let separator = cx.debug_bounds("detail-timeline-separator").unwrap();
    assert!(separator.left() < empty_body.left() && separator.right() > empty_body.right());
    assert!(
        cx.debug_bounds("pr-event-labeled-labeled:840-rail")
            .is_none()
    );
}

fn find_painted_quad_for(
    window: &gpui::Window,
    bounds: gpui::Bounds<gpui::Pixels>,
    predicate: impl Fn(&gpui::Quad) -> bool,
) -> Option<gpui::Quad> {
    let scale = window.scale_factor();
    let expected = bounds.scale(scale);
    let close = |a: f32, b: f32, tol: f32| (a - b).abs() <= tol * scale;
    window
        .painted_quads()
        .iter()
        .rfind(|quad| {
            let visible = quad.bounds.intersect(&quad.content_mask.bounds);
            visible.size.width > gpui::ScaledPixels(0.0)
                && visible.size.height > gpui::ScaledPixels(0.0)
                && close(quad.bounds.left().0, expected.left().0, 1.5)
                && close(quad.bounds.top().0, expected.top().0, 1.5)
                && close(quad.bounds.size.width.0, expected.size.width.0, 2.0)
                && close(quad.bounds.size.height.0, expected.size.height.0, 2.0)
                && predicate(quad)
        })
        .cloned()
}

fn assert_timeline_rail_fade(
    cx: &mut VisualTestContext,
    rail: &'static str,
    fade: &'static str,
    at_top: bool,
    visual: StateVisual,
) {
    let rail_bounds = cx.debug_bounds(rail).unwrap();
    let fade_bounds = cx
        .debug_bounds(fade)
        .unwrap_or_else(|| panic!("missing {fade}"));
    assert_eq!(fade_bounds.left(), rail_bounds.left());
    assert_eq!(fade_bounds.size.width, rail_bounds.size.width);
    assert!(fade_bounds.size.height > gpui::px(0.) && fade_bounds.size.height <= gpui::px(12.));
    if at_top {
        assert_eq!(fade_bounds.top(), rail_bounds.top());
    } else {
        assert_eq!(fade_bounds.bottom(), rail_bounds.bottom());
    }
    cx.update(|window, cx| {
        let colors = &cx.theme().colors;
        let neutral = colors.border;
        let fill = crate::ui::work_item_visuals::state_chip_palette(visual, colors).fill;
        let tint = neutral.blend(fill.opacity(0.75));
        assert_ne!(tint, neutral);
        let (top, bottom) = if at_top {
            (tint, neutral)
        } else {
            (neutral, tint)
        };
        let expected = gpui::linear_gradient(
            180.,
            gpui::linear_color_stop(top, 0.),
            gpui::linear_color_stop(bottom, 1.),
        );
        let center = fade_bounds.center().y.scale(window.scale_factor());
        assert!(
            find_painted_quad_for(window, fade_bounds, |quad| {
                (quad.bounds.center().y.0 - center.0).abs() < 1. && quad.background == expected
            })
            .is_some(),
            "{fade} must paint a vertical gradient with the tint at the node-facing end"
        );
    });
}

fn assert_comment_outer_spacing(
    cx: &mut VisualTestContext,
    preceding_event: &'static str,
    first_comment_header: &'static str,
    last_comment: &'static str,
    following_event: &'static str,
) {
    let event = cx.debug_bounds(preceding_event).unwrap();
    let header = cx.debug_bounds(first_comment_header).unwrap();
    let comment = cx.debug_bounds(last_comment).unwrap();
    let next = cx.debug_bounds(following_event).unwrap();
    assert!(header.top() - event.bottom() >= gpui::px(24.));
    assert!(next.top() - comment.bottom() >= gpui::px(16.));
}

fn assert_event_circle_paints_solid_borderless_surface(
    cx: &mut VisualTestContext,
    selector: &'static str,
    visual: crate::ui::work_item_visuals::StateVisual,
) {
    let bounds = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("missing {selector}"));
    cx.update(|window, cx| {
        let colors = &cx.theme().colors;
        let expected_fill =
            hex_of(crate::ui::work_item_visuals::state_chip_palette(visual, colors).fill);
        let surface_hex = hex_of(colors.surface);
        assert_ne!(
            expected_fill, surface_hex,
            "event circle fill must be distinct from page surface"
        );
        let quad = find_painted_quad_for(window, bounds, |quad| {
            quad.background.as_solid().is_some_and(|bg| bg.a > 0.0)
        })
        .unwrap_or_else(|| panic!("{selector} did not paint a solid background quad"));
        let bg = quad.background.as_solid().unwrap();
        assert_eq!(bg.a, 1.0, "{selector} fill must be opaque");
        assert_eq!(
            hex_of(bg),
            expected_fill,
            "{selector} must use the event's fill"
        );
        let half = quad.bounds.size.width.0 / 2.0;
        assert!(
            quad.corner_radii.top_left.0 >= half - 1.0,
            "{selector} must be circular: radii={:?}, width={:?}",
            quad.corner_radii,
            quad.bounds.size.width
        );
        let border_quad = find_painted_quad_for(window, bounds, |quad| {
            quad.border_color.a > 0.0
                && (quad.border_widths.top.0 > 0.0
                    || quad.border_widths.right.0 > 0.0
                    || quad.border_widths.bottom.0 > 0.0
                    || quad.border_widths.left.0 > 0.0)
        });
        assert!(
            border_quad.is_none(),
            "{selector} must be borderless, found border quad: {border_quad:?}"
        );
    });
}

fn assert_avatar_quad_shape_and_backing(
    cx: &mut VisualTestContext,
    selector: &'static str,
    expect_bot_rounded_square: bool,
    slot: crate::ui::avatar::AvatarSlot,
) {
    let bounds = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("missing {selector}"));
    cx.update(|window, cx| {
        let scale = window.scale_factor();
        let colors = &cx.theme().colors;
        let expected_backing = crate::ui::avatar::image_backing(colors);
        let expected_radius = crate::ui::avatar::rounded_square_radius(slot, cx)
            .to_pixels(window.rem_size())
            .scale(scale)
            .0;
        let quad = find_painted_quad_for(window, bounds, |quad| {
            quad.background.as_solid().is_some_and(|bg| bg.a > 0.0)
        })
        .unwrap_or_else(|| panic!("{selector} did not paint an avatar frame quad"));
        let bg = quad.background.as_solid().unwrap();
        let half = quad.bounds.size.width.0 / 2.0;
        if expect_bot_rounded_square {
            assert!(
                (quad.corner_radii.top_left.0 - expected_radius).abs() <= 1.0 * scale
                    && quad.corner_radii.top_left.0 < half - 1.0,
                "{selector} bot avatar must paint rounded square (expected ~{expected_radius}, got {:?}, half={half})",
                quad.corner_radii.top_left
            );
            assert_eq!(bg.a, 1.0, "{selector} bot backing must be opaque");
            assert_eq!(
                hex_of(bg),
                hex_of(expected_backing),
                "{selector} bot backing must use neutral image_backing instead of chart tint"
            );
            assert!(
                bg.s <= 0.20,
                "{selector} bot backing must stay neutral, not chart-tinted: s={}",
                bg.s
            );
            // Black transparent logo pixels (#000000) remain distinct from the backing in both themes.
            assert_ne!(hex_of(bg), 0x000000);
        } else {
            assert!(
                quad.corner_radii.top_left.0 >= half - 1.0,
                "{selector} human avatar must stay circular (got {:?}, half={half})",
                quad.corner_radii.top_left
            );
        }
    });
}

#[gpui::test]
fn timeline_nodes_bot_avatars_and_comment_padding_across_themes(cx: &mut TestAppContext) {
    let transport = Arc::new(ReadingDetailTransport::new());
    let (shell, accounts, cx) = open_reading_shell(cx, transport.clone());
    accounts.update(cx, |accounts, _| {
        accounts.install_avatar_source(transport.clone())
    });
    cx.simulate_resize(gpui::size(gpui::px(1400.0), gpui::px(900.0)));
    login(&accounts, cx);
    wait_until(&accounts, cx, |accounts| {
        matches!(
            &accounts.snapshot().repositories.preview,
            crate::ui::accounts::RepositoryPreview::Ready(_)
        )
    });

    for mode in [ely_core::theme::Mode::Dark, ely_core::theme::Mode::Light] {
        cx.update(|window, cx| {
            ely_core::theme::Theme::set_mode_now(mode, cx);
            window.refresh();
        });
        cx.run_until_parked();

        // 1. Issue #27 with bot header author, event circles, transparent bot PNG, fallback bot, and human.
        cx.update_window_entity(&shell, |shell, window, cx| {
            shell.navigate(
                Route::Issue {
                    namespace: "alice".into(),
                    name: "demo".into(),
                    number: 27,
                },
                window,
                cx,
            );
        });
        wait_for_bounds(cx, "issue-comment-861-avatar");
        wait_for_bounds(cx, "issue-comment-862-avatar");
        wait_for_bounds(cx, "issue-comment-863-avatar");
        let bot_avatar_key =
            crate::app::avatar::AvatarKey::new("github.com", 199175422, BOT_TRANSPARENT_AVATAR_URL);
        let human_avatar_key =
            crate::app::avatar::AvatarKey::new("github.com", 1, HUMAN_AVATAR_URL);
        for _ in 0..200 {
            pump(&accounts, cx);
            let ready = accounts.update(cx, |accounts, _| {
                matches!(
                    accounts.avatar(bot_avatar_key.clone()),
                    crate::app::avatar::AvatarState::Ready(_)
                ) && matches!(
                    accounts.avatar(human_avatar_key.clone()),
                    crate::app::avatar::AvatarState::Ready(_)
                )
            });
            if ready {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(accounts.update(cx, |accounts, _| {
            matches!(
                accounts.avatar(bot_avatar_key.clone()),
                crate::app::avatar::AvatarState::Ready(_)
            ) && matches!(
                accounts.avatar(human_avatar_key.clone()),
                crate::app::avatar::AvatarState::Ready(_)
            )
        }));
        pump(&accounts, cx);
        cx.run_until_parked();

        assert_timeline_geometry(
            cx,
            "issue-detail-body",
            &[
                timeline_row!("issue-event-labeled-labeled:860"),
                timeline_row!("issue-comment-861"),
                timeline_row!("issue-comment-862"),
                timeline_row!("issue-comment-863"),
                timeline_row!("issue-event-closed-closed:864"),
                timeline_row!("issue-event-reopened-reopened:866"),
                timeline_row!("issue-event-unlabeled-unlabeled:868"),
            ],
        );
        assert!(
            cx.debug_bounds("issue-event-mentioned-mentioned:865-node")
                .is_none()
        );
        assert_comment_outer_spacing(
            cx,
            "issue-event-labeled-labeled:860",
            "issue-comment-861-header",
            "issue-comment-863",
            "issue-event-closed-closed:864",
        );
        assert_event_circle_paints_solid_borderless_surface(
            cx,
            "issue-event-labeled-labeled:860-circle",
            StateVisual::Unknown,
        );
        assert_event_circle_paints_solid_borderless_surface(
            cx,
            "issue-event-closed-closed:864-circle",
            StateVisual::Closed,
        );
        assert_event_circle_paints_solid_borderless_surface(
            cx,
            "issue-event-reopened-reopened:866-circle",
            StateVisual::Open,
        );
        assert!(
            cx.debug_bounds("issue-event-subscribed-subscribed:867-node")
                .is_none()
        );
        assert_timeline_fade!(cx, "issue-comment-863-rail", bottom, StateVisual::Closed);
        assert_timeline_fade!(
            cx,
            "issue-event-closed-closed:864-rail-bottom",
            top,
            StateVisual::Closed
        );
        assert_timeline_fade!(
            cx,
            "issue-event-closed-closed:864-rail-bottom",
            bottom,
            StateVisual::Open
        );
        assert_timeline_fade!(
            cx,
            "issue-event-reopened-reopened:866-rail-bottom",
            top,
            StateVisual::Open
        );
        assert_eq!(
            cx.debug_bounds("issue-event-closed-closed:864-rail-bottom-fade-top")
                .unwrap()
                .bottom(),
            cx.debug_bounds("issue-event-closed-closed:864-rail-bottom-fade-bottom")
                .unwrap()
                .top(),
        );
        assert_avatar_quad_shape_and_backing(
            cx,
            "issue-detail-author-avatar",
            true,
            crate::ui::avatar::AvatarSlot::Size(ely_core::theme::AvatarSize::Xs),
        );
        assert_avatar_quad_shape_and_backing(
            cx,
            "issue-comment-861-avatar",
            true,
            crate::ui::avatar::AvatarSlot::Size(ely_core::theme::AvatarSize::Md),
        );
        assert_avatar_quad_shape_and_backing(
            cx,
            "issue-comment-862-avatar",
            true,
            crate::ui::avatar::AvatarSlot::Size(ely_core::theme::AvatarSize::Md),
        );
        assert_avatar_quad_shape_and_backing(
            cx,
            "issue-comment-863-avatar",
            false,
            crate::ui::avatar::AvatarSlot::Size(ely_core::theme::AvatarSize::Md),
        );

        let issue_comment_body = cx.debug_bounds("issue-comment-861-body").unwrap();
        let issue_comment_block = shell
            .read_with(cx, |shell, cx| {
                shell
                    .issue_detail_for_test(cx)
                    .and_then(|view| view.read(cx).comment_first_block_bounds(861, cx))
            })
            .expect("painted one-line Issue comment block");
        let top_pad = issue_comment_block.top() - issue_comment_body.top();
        let bottom_pad = issue_comment_body.bottom() - issue_comment_block.bottom();
        assert!(
            top_pad >= gpui::px(crate::ui::work_item_chips::COMMENT_BODY_VERTICAL_PADDING),
            "Issue one-line comment top padding ({top_pad:?}) must reflect the vertical padding increment in {mode:?}"
        );
        assert!(
            bottom_pad >= gpui::px(crate::ui::work_item_chips::COMMENT_BODY_VERTICAL_PADDING),
            "Issue one-line comment bottom padding ({bottom_pad:?}) must reflect the vertical padding increment in {mode:?}"
        );

        // 2. PR #27 with GraphQL Bot header author (no `[bot]` suffix), shared timeline nodes, bots & human.
        cx.update_window_entity(&shell, |shell, window, cx| {
            shell.navigate(
                Route::PullRequest {
                    namespace: "alice".into(),
                    name: "demo".into(),
                    number: 27,
                },
                window,
                cx,
            );
        });
        wait_for_bounds(cx, "pr-conversation-author-avatar");
        wait_for_bounds(cx, "pr-comment-861-avatar");
        wait_for_bounds(cx, "pr-comment-862-avatar");
        wait_for_bounds(cx, "pr-comment-863-avatar");
        cx.run_until_parked();

        assert_timeline_geometry(
            cx,
            "pr-conversation-body",
            &[
                timeline_row!("pr-event-labeled-labeled:860"),
                timeline_row!("pr-comment-861"),
                timeline_row!("pr-comment-862"),
                timeline_row!("pr-comment-863"),
                timeline_row!("pr-event-closed-closed:864"),
                timeline_row!("pr-event-reopened-reopened:866"),
                timeline_row!("pr-event-unlabeled-unlabeled:868"),
            ],
        );
        assert!(
            cx.debug_bounds("pr-event-mentioned-mentioned:865-node")
                .is_none()
        );
        assert_comment_outer_spacing(
            cx,
            "pr-event-labeled-labeled:860",
            "pr-comment-861-header",
            "pr-comment-863",
            "pr-event-closed-closed:864",
        );
        assert_event_circle_paints_solid_borderless_surface(
            cx,
            "pr-event-labeled-labeled:860-circle",
            StateVisual::Unknown,
        );
        assert_event_circle_paints_solid_borderless_surface(
            cx,
            "pr-event-closed-closed:864-circle",
            StateVisual::Closed,
        );
        assert_event_circle_paints_solid_borderless_surface(
            cx,
            "pr-event-reopened-reopened:866-circle",
            StateVisual::Open,
        );
        assert!(
            cx.debug_bounds("pr-event-subscribed-subscribed:867-node")
                .is_none()
        );
        assert_timeline_fade!(cx, "pr-comment-863-rail", bottom, StateVisual::Closed);
        assert_timeline_fade!(
            cx,
            "pr-event-closed-closed:864-rail-bottom",
            top,
            StateVisual::Closed
        );
        assert_timeline_fade!(
            cx,
            "pr-event-closed-closed:864-rail-bottom",
            bottom,
            StateVisual::Open
        );
        assert_timeline_fade!(
            cx,
            "pr-event-reopened-reopened:866-rail-bottom",
            top,
            StateVisual::Open
        );
        assert_avatar_quad_shape_and_backing(
            cx,
            "pr-conversation-author-avatar",
            true,
            crate::ui::avatar::AvatarSlot::Size(ely_core::theme::AvatarSize::Xs),
        );
        assert_avatar_quad_shape_and_backing(
            cx,
            "pr-comment-861-avatar",
            true,
            crate::ui::avatar::AvatarSlot::Size(ely_core::theme::AvatarSize::Md),
        );
        assert_avatar_quad_shape_and_backing(
            cx,
            "pr-comment-862-avatar",
            true,
            crate::ui::avatar::AvatarSlot::Size(ely_core::theme::AvatarSize::Md),
        );
        assert_avatar_quad_shape_and_backing(
            cx,
            "pr-comment-863-avatar",
            false,
            crate::ui::avatar::AvatarSlot::Size(ely_core::theme::AvatarSize::Md),
        );

        let pr_comment_body = cx.debug_bounds("pr-comment-861-body").unwrap();
        let pr_comment_block = shell
            .read_with(cx, |shell, cx| {
                shell
                    .pull_request_conversation_for_test(cx)
                    .and_then(|view| view.read(cx).comment_first_block_bounds(861, cx))
            })
            .expect("painted one-line PR comment block");
        let pr_top_pad = pr_comment_block.top() - pr_comment_body.top();
        let pr_bottom_pad = pr_comment_body.bottom() - pr_comment_block.bottom();
        assert!(
            pr_top_pad >= gpui::px(crate::ui::work_item_chips::COMMENT_BODY_VERTICAL_PADDING),
            "PR one-line comment top padding ({pr_top_pad:?}) must reflect the vertical padding increment in {mode:?}"
        );
        assert!(
            pr_bottom_pad >= gpui::px(crate::ui::work_item_chips::COMMENT_BODY_VERTICAL_PADDING),
            "PR one-line comment bottom padding ({pr_bottom_pad:?}) must reflect the vertical padding increment in {mode:?}"
        );
    }
}

/// Native DirectWrite shaping for the mixed Chinese/Latin commit subject.
///
/// The default test platform supplies `NoopTextSystem`, which ignores font runs and returns one
/// synthetic font for every line, so it cannot show which family a glyph was actually painted
/// with. This wrapper delegates to the real Windows text system and records the shaped runs it
/// returns; those runs carry the face DirectWrite really used, including any fallback face it
/// substituted. Reading the record for the rendered subject therefore checks the painted glyph
/// families, not a duplicate of our own run-selection predicate.
#[cfg(target_os = "windows")]
mod shaped_subject_fonts {
    use std::borrow::Cow;
    use std::sync::{Arc, Mutex};

    use gpui::{
        Bounds, DevicePixels, Font, FontId, FontMetrics, FontRun, GlyphId, Hsla, LineLayout,
        MissingGlyphSink, Pixels, PlatformTextSystem, RenderGlyphParams, Size, TextRenderingMode,
    };

    use super::*;

    #[derive(Clone, Debug)]
    struct ShapedRun {
        font_id: FontId,
        /// Byte indices in the shaped text of the glyphs DirectWrite attributed to this face.
        glyphs: Vec<usize>,
    }

    #[derive(Clone, Debug)]
    struct Shaping {
        text: String,
        runs: Vec<ShapedRun>,
    }

    struct RecordingTextSystem {
        inner: Arc<dyn PlatformTextSystem>,
        shaping: Arc<Mutex<Vec<Shaping>>>,
    }

    impl PlatformTextSystem for RecordingTextSystem {
        fn add_fonts(&self, fonts: Vec<Cow<'static, [u8]>>) -> gpui::Result<()> {
            self.inner.add_fonts(fonts)
        }

        fn set_missing_glyph_sink(&self, sink: Option<Arc<dyn MissingGlyphSink>>) {
            self.inner.set_missing_glyph_sink(sink)
        }

        fn all_font_names(&self) -> Vec<String> {
            self.inner.all_font_names()
        }

        fn font_id(&self, descriptor: &Font) -> gpui::Result<FontId> {
            self.inner.font_id(descriptor)
        }

        fn prewarm_fonts(&self, font_ids: &[FontId]) {
            self.inner.prewarm_fonts(font_ids)
        }

        fn font_metrics(&self, font_id: FontId) -> FontMetrics {
            self.inner.font_metrics(font_id)
        }

        fn typographic_bounds(
            &self,
            font_id: FontId,
            glyph_id: GlyphId,
        ) -> gpui::Result<Bounds<f32>> {
            self.inner.typographic_bounds(font_id, glyph_id)
        }

        fn advance(&self, font_id: FontId, glyph_id: GlyphId) -> gpui::Result<Size<f32>> {
            self.inner.advance(font_id, glyph_id)
        }

        fn glyph_for_char(&self, font_id: FontId, ch: char) -> Option<GlyphId> {
            self.inner.glyph_for_char(font_id, ch)
        }

        fn glyph_raster_bounds(
            &self,
            params: &RenderGlyphParams,
        ) -> gpui::Result<Bounds<DevicePixels>> {
            self.inner.glyph_raster_bounds(params)
        }

        fn rasterize_glyph(
            &self,
            params: &RenderGlyphParams,
            raster_bounds: Bounds<DevicePixels>,
        ) -> gpui::Result<(Size<DevicePixels>, Vec<u8>)> {
            self.inner.rasterize_glyph(params, raster_bounds)
        }

        fn layout_line(&self, text: &str, font_size: Pixels, runs: &[FontRun]) -> LineLayout {
            let layout = self.inner.layout_line(text, font_size, runs);
            self.shaping.lock().expect("shaping log").push(Shaping {
                text: text.to_string(),
                runs: layout
                    .runs
                    .iter()
                    .map(|run| ShapedRun {
                        font_id: run.font_id,
                        glyphs: run.glyphs.iter().map(|glyph| glyph.index).collect(),
                    })
                    .collect(),
            });
            layout
        }

        fn recommended_rendering_mode(
            &self,
            font_id: FontId,
            font_size: Pixels,
        ) -> TextRenderingMode {
            self.inner.recommended_rendering_mode(font_id, font_size)
        }

        fn glyph_dilation_for_color(&self, color: Hsla) -> u8 {
            self.inner.glyph_dilation_for_color(color)
        }
    }

    #[test]
    fn mixed_commit_subject_paints_latin_with_code_and_chinese_with_ui_family() {
        let native = gpui_platform::current_platform(false).text_system();
        let shaping = Arc::new(Mutex::new(Vec::new()));
        let recorder = Arc::new(RecordingTextSystem {
            inner: native.clone(),
            shaping: shaping.clone(),
        });
        let mut app =
            TestAppContext::build_with_text_system(gpui::TestDispatcher::new(0), None, recorder);
        let transport = Arc::new(ReadingDetailTransport::new());
        let (shell, accounts, cx) = open_reading_shell(&mut app, transport.clone());
        // Production startup pins these two families; the test theme otherwise keeps Ely's
        // defaults, which would shape the code run with an unrelated installed face.
        cx.update(|_, cx| {
            ely_core::theme::Theme::update(cx, |theme| {
                theme.font_family = crate::platform::fonts::UI_FAMILY.into();
                theme.mono_family = crate::platform::fonts::CODE_FAMILY.into();
            })
        });
        cx.simulate_resize(gpui::size(gpui::px(1400.0), gpui::px(900.0)));
        login(&accounts, cx);
        wait_until(&accounts, cx, |accounts| {
            matches!(
                &accounts.snapshot().repositories.preview,
                crate::ui::accounts::RepositoryPreview::Ready(_)
            )
        });
        cx.update_window_entity(&shell, |shell, window, cx| {
            shell.navigate(
                Route::PullRequest {
                    namespace: "alice".into(),
                    name: "demo".into(),
                    number: 5,
                },
                window,
                cx,
            );
        });
        wait_for_bounds(cx, "pr-conversation-body");
        let subject_selector = "pr-event-committed-node:fixture-unsigned-commit-subject";
        wait_for_bounds(cx, subject_selector);
        let subject_bounds = cx.debug_bounds(subject_selector).unwrap();
        assert!(subject_bounds.size.width > gpui::px(0.0));

        let subject = commit_fixture::unsigned_subject();
        // The row truncates the long fixture subject, so the shaped text is a prefix of it with
        // an ellipsis. Match the distinctive mixed head instead of the whole subject.
        let head = commit_fixture::UNSIGNED_SUBJECT_HEAD;
        let ui_family = crate::platform::fonts::UI_FAMILY;
        let ui_id = native
            .font_id(&gpui::font(ui_family))
            .expect("bundled UI family");
        let code_id = native
            .font_id(&gpui::font(crate::platform::fonts::CODE_FAMILY))
            .expect("bundled code family");
        assert_ne!(ui_id, code_id, "the two families must be distinct faces");

        let shaping = shaping.lock().expect("shaping log");
        let shaped = shaping
            .iter()
            .rev()
            .find(|entry| entry.text.starts_with(head))
            .expect("the rendered commit subject must have been shaped");
        let shaped_text = shaped.text.clone();
        let mut latin = 0usize;
        let mut chinese = 0usize;
        for run in &shaped.runs {
            for &index in &run.glyphs {
                let ch = shaped_text[index..].chars().next().expect("glyph index");
                match crate::ui::script_runs::script_of(ch) {
                    crate::ui::script_runs::Script::Ui => {
                        assert_eq!(
                            run.font_id, ui_id,
                            "Han {ch:?} at byte {index} must use {ui_family}, not a system fallback"
                        );
                        chinese += 1;
                    }
                    crate::ui::script_runs::Script::Code => {
                        assert_eq!(
                            run.font_id,
                            code_id,
                            "Latin {ch:?} at byte {index} must use {}",
                            crate::platform::fonts::CODE_FAMILY
                        );
                        latin += 1;
                    }
                }
            }
        }
        assert!(
            latin > 0 && chinese > 0,
            "the fixture subject must paint both scripts (latin={latin}, chinese={chinese})"
        );
        assert!(
            shaped_text.len() < subject.len(),
            "the long fixture subject must still be truncated: {shaped_text:?}"
        );
        assert!(
            shaped_text.ends_with('…'),
            "native truncation must keep its ellipsis: {shaped_text:?}"
        );
    }

    struct WindowsShapingApp {
        app: TestAppContext,
        native: Arc<dyn PlatformTextSystem>,
        shaping: Arc<Mutex<Vec<Shaping>>>,
        ui_ids: std::collections::HashSet<FontId>,
        code_ids: std::collections::HashSet<FontId>,
    }

    fn resolve_family_ids(
        native: &Arc<dyn PlatformTextSystem>,
        family: &str,
    ) -> std::collections::HashSet<FontId> {
        let mut ids = std::collections::HashSet::new();
        for weight in [
            gpui::FontWeight::NORMAL,
            gpui::FontWeight::MEDIUM,
            gpui::FontWeight::SEMIBOLD,
            gpui::FontWeight::BOLD,
        ] {
            for style in [gpui::FontStyle::Normal, gpui::FontStyle::Italic] {
                let font = Font {
                    family: gpui::SharedString::from(family.to_owned()),
                    weight,
                    style,
                    ..Default::default()
                };
                if let Ok(id) = native.font_id(&font) {
                    ids.insert(id);
                }
            }
        }
        ids
    }

    fn build_windows_app() -> WindowsShapingApp {
        assert_eq!(
            crate::ui::script_runs::BUNDLED_UI_FAMILY,
            crate::platform::fonts::UI_FAMILY
        );
        let native = gpui_platform::current_platform(false).text_system();
        let shaping = Arc::new(Mutex::new(Vec::new()));
        let recorder = Arc::new(RecordingTextSystem {
            inner: native.clone(),
            shaping: shaping.clone(),
        });
        let app =
            TestAppContext::build_with_text_system(gpui::TestDispatcher::new(0), None, recorder);
        app.update(|cx| {
            ely_core::init_for_tests(cx);
            crate::platform::fonts::register(cx).expect("register bundled fonts");
            ely_core::theme::Theme::update(cx, |theme| {
                theme.reduced_motion = true;
                theme.font_family = crate::platform::fonts::UI_FAMILY.into();
                theme.mono_family = crate::platform::fonts::CODE_FAMILY.into();
            });
        });
        let ui_ids = resolve_family_ids(&native, crate::platform::fonts::UI_FAMILY);
        let code_ids = resolve_family_ids(&native, crate::platform::fonts::CODE_FAMILY);
        assert!(
            ui_ids.is_disjoint(&code_ids),
            "bundled UI and code font faces must be distinct"
        );
        WindowsShapingApp {
            app,
            native,
            shaping,
            ui_ids,
            code_ids,
        }
    }

    fn assert_script_shaping(
        label: &str,
        shaped: &Shaping,
        native: &Arc<dyn PlatformTextSystem>,
        ui_ids: &std::collections::HashSet<FontId>,
        code_ids: &std::collections::HashSet<FontId>,
    ) -> (usize, usize) {
        let mut latin = 0usize;
        let mut chinese = 0usize;
        for run in &shaped.runs {
            for &index in &run.glyphs {
                let ch = shaped.text[index..].chars().next().expect("glyph index");
                match crate::ui::script_runs::script_of(ch) {
                    crate::ui::script_runs::Script::Ui => {
                        assert!(
                            ui_ids.contains(&run.font_id),
                            "{label}: CJK {ch:?} at byte {index} used {:?} instead of bundled {} ({:?})",
                            run.font_id,
                            crate::platform::fonts::UI_FAMILY,
                            ui_ids
                        );
                        assert!(
                            native.glyph_for_char(run.font_id, ch).is_some(),
                            "{label}: CJK {ch:?} missing in bundled {}",
                            crate::platform::fonts::UI_FAMILY
                        );
                        chinese += 1;
                    }
                    crate::ui::script_runs::Script::Code => {
                        assert!(
                            code_ids.contains(&run.font_id),
                            "{label}: code {ch:?} at byte {index} used {:?} instead of {} ({:?})",
                            run.font_id,
                            crate::platform::fonts::CODE_FAMILY,
                            code_ids
                        );
                        latin += 1;
                    }
                }
            }
        }
        (latin, chinese)
    }

    fn assert_mixed_shaping(
        label: &str,
        shaped: &Shaping,
        native: &Arc<dyn PlatformTextSystem>,
        ui_ids: &std::collections::HashSet<FontId>,
        code_ids: &std::collections::HashSet<FontId>,
    ) {
        let (latin, chinese) = assert_script_shaping(label, shaped, native, ui_ids, code_ids);
        assert!(
            latin > 0 && chinese > 0,
            "{label}: expected both Latin and CJK glyphs (latin={latin}, chinese={chinese}) in {:?}",
            shaped.text
        );
    }

    #[test]
    fn source_viewer_shapes_mixed_chinese_and_syntax_spans_with_bundled_faces() {
        let WindowsShapingApp {
            mut app,
            native,
            shaping,
            ui_ids,
            code_ids,
        } = build_windows_app();
        let comment = "// 中文注释：检查斜体与标点，完成！";
        let code_line = "let 标题 = \"分支提交和 PR 标题都要遵循 Conventional Commits\";";
        let source = format!("{comment}\n{code_line}\n");

        let (_view, cx) = app.add_window_view(|window, cx| {
            crate::ui::reader::SourceView::new(source, Some("rs".into()), window, cx)
        });
        cx.simulate_resize(gpui::size(gpui::px(900.0), gpui::px(400.0)));
        cx.run_until_parked();

        let log = shaping.lock().expect("shaping log");
        let shaped_comment = log
            .iter()
            .rev()
            .find(|entry| entry.text == comment)
            .expect("source comment line must be shaped");
        assert_mixed_shaping(
            "source comment",
            shaped_comment,
            &native,
            &ui_ids,
            &code_ids,
        );

        let shaped_code = log
            .iter()
            .rev()
            .find(|entry| entry.text == code_line)
            .expect("source code line must be shaped");
        assert_mixed_shaping("source code", shaped_code, &native, &ui_ids, &code_ids);
    }

    #[test]
    fn markdown_inline_fenced_and_math_shape_mixed_chinese_with_bundled_faces() {
        let WindowsShapingApp {
            mut app,
            native,
            shaping,
            ui_ids,
            code_ids,
        } = build_windows_app();
        let inline_code = "let 标题 = \"中文：测试\";";
        let fenced_line = "let msg = \"分支提交，完成！\";";
        let math_line = "\\text{中文公式：测试} = x + 1";
        let md = format!(
            "正文 `{inline_code}` 结束。\n\n```rust\n// 中文注释：测试\n{fenced_line}\n```\n\n$$\n{math_line}\n$$\n"
        );
        let prepared = crate::content::PreparedBody::Utf8 {
            text: md,
            has_bom: false,
        };
        let ctx = crate::ui::reader::ResourceContext::new("octo", "demo", "main", "README.md");

        let (_reader, cx) = app.add_window_view(|window, cx| {
            crate::ui::reader::ReaderView::new(
                prepared,
                crate::ui::reader::DocumentKind::Markdown,
                ctx,
                window,
                cx,
            )
        });
        cx.simulate_resize(gpui::size(gpui::px(900.0), gpui::px(600.0)));
        cx.run_until_parked();
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();

        let log = shaping.lock().expect("shaping log");
        let shaped_para = log
            .iter()
            .rev()
            .find(|entry| entry.text.contains(inline_code))
            .expect("markdown paragraph with inline code must be shaped");
        let code_start = shaped_para.text.find(inline_code).unwrap();
        let code_end = code_start + inline_code.len();
        let mut inline_latin = 0usize;
        let mut inline_cjk = 0usize;
        for run in &shaped_para.runs {
            for &index in &run.glyphs {
                if index >= code_start && index < code_end {
                    let ch = shaped_para.text[index..].chars().next().unwrap();
                    match crate::ui::script_runs::script_of(ch) {
                        crate::ui::script_runs::Script::Ui => {
                            assert!(ui_ids.contains(&run.font_id));
                            assert!(native.glyph_for_char(run.font_id, ch).is_some());
                            inline_cjk += 1;
                        }
                        crate::ui::script_runs::Script::Code => {
                            assert!(code_ids.contains(&run.font_id));
                            inline_latin += 1;
                        }
                    }
                }
            }
        }
        assert!(inline_latin > 0 && inline_cjk > 0);

        let shaped_fenced = log
            .iter()
            .rev()
            .find(|entry| entry.text.contains(fenced_line))
            .expect("markdown fenced code block must be shaped");
        assert_mixed_shaping(
            "markdown fenced",
            shaped_fenced,
            &native,
            &ui_ids,
            &code_ids,
        );

        let shaped_math = log
            .iter()
            .rev()
            .find(|entry| entry.text.contains(math_line))
            .expect("markdown math block must be shaped");
        assert_mixed_shaping("markdown math", shaped_math, &native, &ui_ids, &code_ids);
    }

    #[test]
    fn files_changed_diff_paths_hunk_headers_and_body_shape_chinese_with_bundled_faces() {
        let WindowsShapingApp {
            mut app,
            native,
            shaping,
            ui_ids,
            code_ids,
        } = build_windows_app();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let executor = Arc::new(crate::network::executor::BackgroundExecutor::new(2));
        let transport = Arc::new(ReadingDetailTransport::new());
        let service = runtime.block_on(async {
            let service = crate::data::AccountService::open(
                crate::storage::accounts::AccountDatabaseConfig::at(dir.path().join("diff.db")),
                Arc::new(crate::auth::InMemoryCredentialStore::new()),
                Arc::new(crate::github::GitHubClient::new(
                    crate::github::GitHubConfig::default(),
                    transport,
                )),
                executor.clone(),
            )
            .await
            .unwrap();
            service
                .login(crate::auth::token::Pat::from_str("test-diff-token"))
                .await
                .unwrap();
            service
        });
        let session = crate::data::pr_files::FilesSession::new(
            service.repo_service().session().unwrap(),
            crate::github::pr_files::Target {
                repository: crate::domain::repository::RepositoryLocator::new("alice", "demo")
                    .unwrap(),
                number: 5u64.try_into().unwrap(),
            },
        );

        let current_path = "docs/中文说明.md";
        let previous_path = "docs/旧路径.md";
        let hunk_header = "@@ -251,3 +251,10 @@ ## L034: 分支提交和 PR 标题";
        let context_line = "- **原因** 截图分析脚本把输出路径写成了 `D:/tmp-*.png`，PR 正文草稿。";
        let body_line = "- **规则** 写提交和开 PR 时就按改动性质加类型前缀，合并前核对。";

        let (view, cx) = app
            .add_window_view(|_, _| crate::ui::pr_files::FilesView::new(session, executor.clone()));
        cx.simulate_resize(gpui::size(gpui::px(1200.0), gpui::px(720.0)));
        view.update(cx, |view, cx| {
            view.load_test_files(
                vec![crate::github::pr_files::File {
                    filename: current_path.into(),
                    previous_filename: Some(previous_path.into()),
                    status: crate::github::pr_files::Status::Renamed,
                    additions: 1,
                    deletions: 0,
                    blob: None,
                    patch: crate::github::pr_files::Patch::Text {
                        rows: Arc::new(vec![
                            crate::github::pr_files::patch::Row {
                                kind: crate::github::pr_files::patch::RowKind::Header,
                                old: None,
                                new: None,
                                text: hunk_header.into(),
                            },
                            crate::github::pr_files::patch::Row {
                                kind: crate::github::pr_files::patch::RowKind::Context,
                                old: Some(251),
                                new: Some(251),
                                text: context_line.into(),
                            },
                            crate::github::pr_files::patch::Row {
                                kind: crate::github::pr_files::patch::RowKind::Addition,
                                old: None,
                                new: Some(252),
                                text: body_line.into(),
                            },
                        ]),
                        partial: false,
                    },
                }],
                cx,
            );
        });
        cx.run_until_parked();
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();

        // Unwrapped mode:
        {
            let log = shaping.lock().expect("shaping log");
            for (label, expected) in [
                ("current path", current_path),
                ("previous path", previous_path),
                ("hunk header", hunk_header),
                ("diff context", context_line),
                ("diff addition", body_line),
            ] {
                let shaped = log
                    .iter()
                    .rev()
                    .find(|entry| entry.text == expected)
                    .unwrap_or_else(|| panic!("unwrapped: {label} ({expected:?}) must be shaped"));
                assert_mixed_shaping(
                    &format!("unwrapped {label}"),
                    shaped,
                    &native,
                    &ui_ids,
                    &code_ids,
                );
            }
        }

        // Selection + copy preserves exact UTF-8 text across script boundaries:
        view.update(cx, |view, _| view.select_all_for_test());
        let copied = view
            .read_with(cx, |view, _| view.selected_text_for_test())
            .unwrap();
        assert_eq!(copied, format!("{context_line}\n{body_line}"));

        // Toggle wrap mode and re-verify shaping:
        shaping.lock().expect("shaping log").clear();
        let wrap_bounds = cx.debug_bounds("pr-diff-wrap").expect("wrap toggle button");
        cx.simulate_click(wrap_bounds.center(), gpui::Modifiers::default());
        cx.run_until_parked();
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        let log = shaping.lock().expect("shaping log");
        let shaped_body = log
            .iter()
            .rev()
            .find(|entry| entry.text.contains("写提交和开 PR"))
            .expect("wrapped diff body must be shaped");
        let (latin, chinese) = assert_script_shaping(
            "wrapped diff body",
            shaped_body,
            &native,
            &ui_ids,
            &code_ids,
        );
        assert!(latin > 0 && chinese > 0);
    }
}

#[gpui::test]
fn work_references_from_a_review_open_native_tabs_and_respect_account_switches(
    cx: &mut TestAppContext,
) {
    // A real BackgroundExecutor finishes the work-reference reads on another thread; allow the
    // test scheduler to park while those completions wake the GPUI test executor.
    cx.executor().allow_parking();
    let transport = Arc::new(ReadingDetailTransport {
        work_references: Some(ReferenceFixtures::default()),
        ..ReadingDetailTransport::new()
    });
    let observed = transport.clone();
    let references = observed.work_references.as_ref().unwrap();
    let (shell, accounts, cx) = open_reading_shell(cx, transport);
    cx.simulate_resize(gpui::size(gpui::px(1400.0), gpui::px(900.0)));
    login(&accounts, cx);
    let pr = |number| Route::PullRequest {
        namespace: "alice".into(),
        name: "demo".into(),
        number,
    };
    let review = |cx: &mut VisualTestContext| {
        cx.update_window_entity(&shell, |shell, window, cx| {
            shell.navigate(pr(28), window, cx);
        });
        wait_for_bounds(cx, "markdown-work-reference-#610");
    };
    let await_resolution =
        |cx: &mut VisualTestContext, target: Route, status: Option<&'static str>| {
            for _ in 0..600 {
                cx.executor().advance_clock(Duration::from_millis(16));
                if status.is_some() {
                    cx.update(|window, _| window.refresh());
                }
                pump(&accounts, cx);
                if shell.read_with(cx, |shell, _| shell.route()) == target
                    && status.is_none_or(|selector| cx.debug_bounds(selector).is_some())
                {
                    return;
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            panic!(
                "expected {target:?} with status {status:?}, got {:?}",
                shell.read_with(cx, |shell, _| shell.route())
            );
        };
    let await_route = |cx: &mut VisualTestContext, target| await_resolution(cx, target, None);
    review(cx);
    assert_eq!(references.same_repo_reads.load(Ordering::Acquire), 0);
    assert_eq!(references.retry_reads.load(Ordering::Acquire), 0);

    click_selector(cx, "markdown-work-reference-#610");
    // The click has drained runnable foreground tasks, but the network reply is still held.
    wait_for_bounds(cx, "compact-loading-Opening reference");
    assert_eq!(shell.read_with(cx, |shell, _| shell.route()), pr(28));
    references.release_first_lookup.notify_one();
    await_route(cx, pr(610));
    wait_for_bounds(cx, "pr-conversation-body");
    let opened = shell.read_with(cx, |shell, _| shell.active_tab_id());
    review(cx);
    click_selector(cx, "markdown-work-reference-#610");
    await_route(cx, pr(610));
    assert_eq!(
        shell.read_with(cx, |shell, _| shell.active_tab_id()),
        opened
    );
    assert_eq!(references.same_repo_reads.load(Ordering::Acquire), 1);
    // A closed tab removes known detail metadata and leaves only the lookup cache.
    cx.update_window_entity(&shell, |shell, window, cx| {
        shell.close_tab(opened, window, cx)
    });
    review(cx);
    click_selector(cx, "markdown-work-reference-#610");
    await_route(cx, pr(610));
    assert_eq!(references.same_repo_reads.load(Ordering::Acquire), 1);

    review(cx);
    click_selector(cx, "markdown-work-reference-fork/widgets#610");
    await_route(
        cx,
        Route::Issue {
            namespace: "fork".into(),
            name: "widgets".into(),
            number: 610,
        },
    );
    wait_for_bounds(cx, "issue-detail-body");

    review(cx);
    click_selector(cx, "markdown-work-reference-#611");
    await_resolution(cx, pr(28), Some("work-reference-retry"));
    click_selector(cx, "work-reference-retry");
    await_route(cx, pr(611));
    assert_eq!(references.retry_reads.load(Ordering::Acquire), 2);

    // Once the destination closes, a no-store reply must trigger another lookup.
    let retried = shell.read_with(cx, |shell, _| shell.active_tab_id());
    cx.update_window_entity(&shell, |shell, window, cx| {
        shell.close_tab(retried, window, cx)
    });
    review(cx);
    click_selector(cx, "markdown-work-reference-#611");
    await_route(cx, pr(611));
    assert_eq!(references.retry_reads.load(Ordering::Acquire), 3);

    review(cx);
    click_selector(cx, "markdown-work-reference-#612");
    click_selector(cx, "markdown-work-reference-#612");
    wait_until(&accounts, cx, |_| {
        references.held_reads.load(Ordering::Acquire) == 1
    });
    let input = accounts.read_with(cx, |accounts, _| accounts.token_input().clone());
    input.update(cx, |input, cx| {
        input.set_text("synthetic-second-reference-token", cx)
    });
    cx.update_window_entity(&accounts, |accounts, window, cx| {
        accounts.submit(window, cx)
    });
    wait_until(&accounts, cx, |accounts| {
        accounts.snapshot().active == Some(AccountKey::new(2, HostId::github()))
            && references.held_finished.load(Ordering::Acquire) == 1
    });
    references.release.notify_waiters();
    assert_eq!(shell.read_with(cx, |shell, _| shell.route()), Route::Home);
    assert_eq!(references.held_reads.load(Ordering::Acquire), 1);
    assert!(cx.debug_bounds("work-reference-retry").is_none());
    review(cx);
    click_selector(cx, "markdown-work-reference-#610");
    await_route(cx, pr(610));
    assert_eq!(references.same_repo_reads.load(Ordering::Acquire), 2);

    review(cx);
    click_selector(cx, "markdown-work-reference-#612");
    wait_until(&accounts, cx, |_| {
        references.held_reads.load(Ordering::Acquire) == 2
    });
    cx.update_window_entity(&shell, |shell, window, cx| {
        shell.navigate(pr(610), window, cx);
    });
    wait_until(&accounts, cx, |_| {
        references.held_finished.load(Ordering::Acquire) == 2
    });
    assert_eq!(shell.read_with(cx, |shell, _| shell.route()), pr(610));
    assert!(
        cx.debug_bounds("compact-loading-Opening reference")
            .is_none()
    );
}

#[gpui::test]
fn mentions_in_real_issue_and_pr_pages_open_the_profile(cx: &mut TestAppContext) {
    let transport = Arc::new(ReadingDetailTransport::new());
    let (shell, accounts, cx) = open_reading_shell(cx, transport);
    cx.simulate_resize(gpui::size(gpui::px(1400.0), gpui::px(900.0)));
    login(&accounts, cx);
    wait_until(&accounts, cx, |accounts| {
        matches!(
            &accounts.snapshot().repositories.preview,
            crate::ui::accounts::RepositoryPreview::Ready(_)
        )
    });

    let open_profile = |cx: &mut VisualTestContext, boxes: Vec<gpui::Bounds<gpui::Pixels>>| {
        assert_eq!(boxes.len(), 1, "one painted mention rectangle: {boxes:?}");
        cx.simulate_click(boxes[0].center(), gpui::Modifiers::none());
        cx.run_until_parked();
    };

    // Issue description.
    cx.update_window_entity(&shell, |shell, window, cx| {
        shell.navigate(
            Route::Issue {
                namespace: "alice".into(),
                name: "demo".into(),
                number: 42,
            },
            window,
            cx,
        );
    });
    wait_for_bounds(cx, "issue-detail-body");
    let body = shell.read_with(cx, |shell, cx| {
        shell
            .issue_detail_for_test(cx)
            .map(|view| view.read(cx).body_link_boxes(cx))
            .unwrap_or_default()
    });
    open_profile(cx, body);
    assert_eq!(profile_login(&shell, cx).as_deref(), Some("james-elicx"));

    // A mention inside a collapsed `<details>` body only becomes clickable
    // after the disclosure is expanded; the collapsed body has no hitbox.
    cx.update_window_entity(&shell, |shell, window, cx| {
        shell.navigate(
            Route::Issue {
                namespace: "alice".into(),
                name: "demo".into(),
                number: 42,
            },
            window,
            cx,
        );
    });
    wait_for_bounds(cx, "issue-detail-body");
    let summary = cx
        .debug_bounds("markdown-disclosure-summary-0")
        .expect("the collapsed summary is painted");
    cx.simulate_click(summary.center(), gpui::Modifiers::none());
    cx.run_until_parked();
    let revealed_top = cx
        .debug_bounds("markdown-disclosure-body-0")
        .expect("expanding paints the disclosure body")
        .top();
    let boxes = shell.read_with(cx, |shell, cx| {
        shell
            .issue_detail_for_test(cx)
            .map(|view| view.read(cx).body_link_boxes(cx))
            .unwrap_or_default()
    });
    assert_eq!(boxes.len(), 2, "top-level and revealed mentions: {boxes:?}");
    let revealed: Vec<_> = boxes
        .iter()
        .filter(|bounds| bounds.center().y >= revealed_top)
        .collect();
    assert_eq!(revealed.len(), 1, "one mention inside the revealed body");
    cx.simulate_click(revealed[0].center(), gpui::Modifiers::none());
    cx.run_until_parked();
    assert_eq!(profile_login(&shell, cx).as_deref(), Some("james-elicx"));

    // Issue comment.
    cx.update_window_entity(&shell, |shell, window, cx| {
        shell.navigate(
            Route::Issue {
                namespace: "alice".into(),
                name: "demo".into(),
                number: 42,
            },
            window,
            cx,
        );
    });
    wait_for_bounds(cx, "issue-comment-401");
    let comments = shell.read_with(cx, |shell, cx| {
        shell
            .issue_detail_for_test(cx)
            .map(|view| view.read(cx).comment_link_boxes(cx))
            .unwrap_or_default()
    });
    open_profile(cx, comments);
    assert_eq!(profile_login(&shell, cx).as_deref(), Some("james-elicx"));

    // Pull request description.
    cx.update_window_entity(&shell, |shell, window, cx| {
        shell.navigate(
            Route::PullRequest {
                namespace: "alice".into(),
                name: "demo".into(),
                number: 5,
            },
            window,
            cx,
        );
    });
    wait_for_bounds(cx, "pr-conversation-body");
    let body = shell.read_with(cx, |shell, cx| {
        shell
            .pull_request_conversation_for_test(cx)
            .map(|view| view.read(cx).body_link_boxes(cx))
            .unwrap_or_default()
    });
    open_profile(cx, body);
    assert_eq!(profile_login(&shell, cx).as_deref(), Some("james-elicx"));

    // Pull request comment.
    cx.update_window_entity(&shell, |shell, window, cx| {
        shell.navigate(
            Route::PullRequest {
                namespace: "alice".into(),
                name: "demo".into(),
                number: 23,
            },
            window,
            cx,
        );
    });
    wait_for_bounds(cx, "pr-comment-801");
    let comments = shell.read_with(cx, |shell, cx| {
        shell
            .pull_request_conversation_for_test(cx)
            .map(|view| view.read(cx).comment_link_boxes(cx))
            .unwrap_or_default()
    });
    open_profile(cx, comments);
    assert_eq!(profile_login(&shell, cx).as_deref(), Some("james-elicx"));
}
