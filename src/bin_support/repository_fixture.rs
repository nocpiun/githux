//! Deterministic development fixture for the repository page preview and its tests.
//!
//! This module is development-only material: it is compiled into the
//! `examples/repository.rs` preview through `src/bin_support/repository_modules.rs`
//! and into the main crate's `#[cfg(test)]` suite through
//! `src/bin_support/test_repository_modules.rs`, and the product binary never
//! declares it. It is the *one* fixture both the preview and the acceptance
//! tests browse, so what the owner clicks is exactly what the tests exercise.
//!
//! The fixture is a small but real repository answered by request identity:
//! method, path, query and the branch/commit/tree/blob each request names. A
//! successful resource can be read again and again, in any order, and
//! concurrently — there is no one-shot queue. Anything the fixture does not
//! model is a **development configuration error** with a diagnostic message, not
//! a pretend GitHub permission failure.
//!
//! The only scripted failures are explicit scenes (`Scene::DirectoryFailure` and
//! friends), each of which fails exactly one resource once and then heals, so a
//! single bounded retry can recover.

use std::collections::{BTreeMap, VecDeque};
use std::pin::Pin;
use std::sync::Mutex;

use crate::network::cancel::CancellationToken;
use crate::network::transport::{
    HttpBytesResponse, HttpRequest, HttpResponse, Transport, TransportError, json_response,
};

/// What the preview/mounting code asks the fixture to demonstrate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scene {
    /// Normal repository: two branches, README, docs, src and a nested directory.
    Normal,
    /// A real 409: the Git repository exists but has no commit data yet.
    EmptyRepository,
    /// README discovery 404 on a non-empty commit: absence vs. lost visibility.
    ReadmeUncertain,
    /// A complete, readable empty root tree proves there is no README.
    NoReadme,
    /// The first attempt to open `docs` fails; a retry succeeds.
    DirectoryFailure,
    /// Branch enumeration fails once while the default branch still browses.
    BranchesFailure,
    /// The first attempt to read `src/main.rs` fails; a retry succeeds.
    FileFailure,
    /// A complete, empty branch list: no commit can be selected.
    NoBranches,
    /// A truncated (`truncated: true`) root tree with unknown/odd entry types.
    TruncatedTree,
    /// A very large root tree for scrolling and virtualization.
    LongTree,
    /// Every repository read takes 250ms; useful for branch/selection race checks.
    Delayed,
    /// Preferred README is a real file under docs/, not at the root.
    ReadmeInDocs,
    /// The first root directory read fails; Retry files recovers it.
    RootFailure,
    OverviewLoading,
    OverviewPartial,
    OverviewError,
    OverviewZero,
    OverviewLong,
    OverviewNoDependents,
    LatestUnavailable,
    ReleasesFailure,
    ReadmeParagraphEnd,
    ReadmeListEnd,
    ReadmeCodeEnd,
    ReadmeTableEnd,
    /// The current account begins unstarred; PUT/DELETE change a stateful
    /// offline fixture and each summary supplies its new authoritative count.
    StarUnstarred,
    /// The current account begins starred.
    StarStarred,
    /// Every PUT is forbidden; no local state or count changes.
    StarRejected,
    /// The first write times out after applying; GET reconciles it without a replay.
    StarTimeoutApplied,
    /// The first write times out before applying; GET proves the old state remains.
    StarTimeoutNotApplied,
    /// Writes and reconciliation both time out, leaving an explicit unknown outcome.
    StarTimeoutUnknown,
    /// A write succeeds but its first summary refresh fails once; Retry uses
    /// two GETs to restore the authoritative count without replaying the write.
    StarSummaryFailure,
    /// Pull requests are a confirmed, complete empty list.
    NoPulls,
    /// The first read of the second pull request page fails; a retry succeeds.
    PullPageFailure,
    /// The first read of the second commit history page fails; a retry succeeds.
    CommitPageFailure,
    /// The third issue page temporarily fails after two pages have loaded.
    IssuePageFailure,
    NumberedIssues,
    NumberedIssueJumpFailure,
    #[cfg(test)]
    SixteenIssuePages,
    LargeIssueList,
}

impl Scene {
    /// Every scene the preview toolbar offers, in display order.
    pub const ALL: [Scene; 39] = [
        Scene::Normal,
        Scene::EmptyRepository,
        Scene::ReadmeUncertain,
        Scene::NoReadme,
        Scene::DirectoryFailure,
        Scene::BranchesFailure,
        Scene::FileFailure,
        Scene::NoBranches,
        Scene::TruncatedTree,
        Scene::LongTree,
        Scene::Delayed,
        Scene::ReadmeInDocs,
        Scene::RootFailure,
        Scene::OverviewLoading,
        Scene::OverviewPartial,
        Scene::OverviewError,
        Scene::OverviewZero,
        Scene::OverviewLong,
        Scene::OverviewNoDependents,
        Scene::LatestUnavailable,
        Scene::ReleasesFailure,
        Scene::ReadmeParagraphEnd,
        Scene::ReadmeListEnd,
        Scene::ReadmeCodeEnd,
        Scene::ReadmeTableEnd,
        Scene::StarUnstarred,
        Scene::StarStarred,
        Scene::StarRejected,
        Scene::StarTimeoutApplied,
        Scene::StarTimeoutNotApplied,
        Scene::StarTimeoutUnknown,
        Scene::StarSummaryFailure,
        Scene::NoPulls,
        Scene::PullPageFailure,
        Scene::CommitPageFailure,
        Scene::IssuePageFailure,
        Scene::NumberedIssues,
        Scene::NumberedIssueJumpFailure,
        Scene::LargeIssueList,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Scene::OverviewLoading => "Overview loading",
            Scene::OverviewPartial => "Overview partial",
            Scene::OverviewError => "Overview error",
            Scene::OverviewZero => "Overview zero",
            Scene::OverviewLong => "Overview long",
            Scene::OverviewNoDependents => "No dependents",
            Scene::LatestUnavailable => "Latest unavailable",
            Scene::ReleasesFailure => "Releases failure",
            Scene::ReadmeParagraphEnd => "README paragraph end",
            Scene::ReadmeListEnd => "README list end",
            Scene::ReadmeCodeEnd => "README code end",
            Scene::ReadmeTableEnd => "README table end",
            Scene::StarUnstarred => "Star · initially unstarred",
            Scene::StarStarred => "Star · initially starred",
            Scene::StarRejected => "Star · rejected",
            Scene::StarTimeoutApplied => "Star · timeout applied",
            Scene::StarTimeoutNotApplied => "Star · timeout not applied",
            Scene::StarTimeoutUnknown => "Star · outcome unknown",
            Scene::StarSummaryFailure => "Star · summary retry",
            Scene::NoPulls => "Pull requests · none",
            Scene::PullPageFailure => "Pull requests · page retry",
            Scene::CommitPageFailure => "Commits · page retry",
            Scene::IssuePageFailure => "Issues · page retry",
            Scene::NumberedIssues => "Issues · five pages",
            Scene::NumberedIssueJumpFailure => "Issues · jump retry",
            #[cfg(test)]
            Scene::SixteenIssuePages => "Issues · sixteen pages",
            Scene::LargeIssueList => "Issues · large list",
            Scene::Normal => "Normal",
            Scene::EmptyRepository => "Empty repository",
            Scene::ReadmeUncertain => "README uncertain",
            Scene::NoReadme => "No README",
            Scene::DirectoryFailure => "Directory failure",
            Scene::BranchesFailure => "Branches failure",
            Scene::FileFailure => "File failure",
            Scene::NoBranches => "No branches",
            Scene::TruncatedTree => "Truncated tree",
            Scene::LongTree => "Long tree",
            Scene::Delayed => "Delayed reads",
            Scene::ReadmeInDocs => "README in docs",
            Scene::RootFailure => "Root failure",
        }
    }

    /// One line the preview toolbar shows about what this scene demonstrates.
    pub fn description(self) -> &'static str {
        match self {
            Scene::OverviewLoading => {
                "Repository extras take 2 seconds; browse files while the compact strip loads."
            }
            Scene::OverviewPartial => {
                "Releases and contributors are partial observations; usable data remains visible."
            }
            Scene::OverviewError => {
                "Languages fail once; Retry restores only Languages and keeps the file selection."
            }
            Scene::OverviewZero => {
                "No latest observed, no contributors and zero language bytes; no distribution is invented."
            }
            Scene::OverviewNoDependents => {
                "Public repository with a website and no visible dependents."
            }
            Scene::OverviewLong => {
                "Long version, many contributors and languages stay in the bounded compact strip."
            }
            Scene::LatestUnavailable => {
                "The list contains releases but latest is 404: latest unavailable does not prove no releases."
            }
            Scene::ReleasesFailure => {
                "The first latest request fails once; the compact warning mark retries only Releases and recovers."
            }
            Scene::ReadmeParagraphEnd
            | Scene::ReadmeListEnd
            | Scene::ReadmeCodeEnd
            | Scene::ReadmeTableEnd => {
                "Long README with a representative final block. Wheel or drag the reader thumb to the bottom; content inset must remain visible."
            }
            Scene::StarUnstarred => {
                "Initially unstarred. Star and Unstar use the real local service chain; the count comes from a fresh summary. Fork stays disabled."
            }
            Scene::StarStarred => {
                "Initially starred. Unstar returns to Star only after the server confirms; repeat clicks are suppressed while busy."
            }
            Scene::StarRejected => {
                "The write is rejected with 403. The last observed state stays unchanged; the warning retries with GET only."
            }
            Scene::StarTimeoutApplied => {
                "The first write applies but its response times out. GET proves the new state; PUT/DELETE is not replayed."
            }
            Scene::StarTimeoutNotApplied => {
                "The first write times out before applying. GET proves the old state and no write is replayed."
            }
            Scene::StarTimeoutUnknown => {
                "The write and reconciliation time out. The warning preserves the last observed state and retries with GET only."
            }
            Scene::NoPulls => "The Pull requests tab has a confirmed, complete empty list.",
            Scene::PullPageFailure => {
                "The second pull request page fails once; Retry continues without losing page one."
            }
            Scene::CommitPageFailure => {
                "The second commit page fails once. Retry continues from the same commit."
            }
            Scene::NumberedIssues => "142 issues across five pages. The last contains 22 issues.",
            Scene::NumberedIssueJumpFailure => {
                "The first read of page three fails, then Retry recovers it."
            }
            #[cfg(test)]
            Scene::SixteenIssuePages => "462 issues across sixteen pages.",
            Scene::LargeIssueList => "20,000 issues. The last page contains 20 issues.",
            Scene::IssuePageFailure => {
                "The third issue page fails once. Retry can be used from any visited page."
            }
            Scene::StarSummaryFailure => {
                "The write succeeds but its first count refresh fails. Retry re-reads status and summary with GET only; the warning remains until the count recovers."
            }
            Scene::Normal => {
                "Two branches, README, docs, src and a nested directory. Everything is browsable and repeatable."
            }
            Scene::EmptyRepository => {
                "GitHub answers 409: the Git repository is empty or unavailable, so no empty listing is invented."
            }
            Scene::ReadmeUncertain => {
                "README discovery is 404 on a non-empty commit: absence and lost visibility cannot be told apart."
            }
            Scene::NoReadme => {
                "A complete, readable empty root tree proves this commit has no README; the tree stays usable."
            }
            Scene::DirectoryFailure => {
                "Opening docs fails once; the directory row reports it and one retry succeeds."
            }
            Scene::BranchesFailure => {
                "The first branch listing fails; the default branch stays readable and the retry restores the picker."
            }
            Scene::FileFailure => {
                "Reading src/main.rs fails once; the reader reports it and one retry succeeds."
            }
            Scene::NoBranches => {
                "A complete, empty branch list: there is no commit to browse, so none is guessed."
            }
            Scene::TruncatedTree => {
                "The root tree is truncated and carries unknown entry types; it is never shown as a complete directory."
            }
            Scene::LongTree => "400 root files for scrolling and virtualization checks.",
            Scene::RootFailure => {
                "The root directory fails once. Retry files restores it while keeping the repository and README."
            }
            Scene::Delayed => {
                "Reads take 250ms. Switch branches or files while loading; only the current request may publish."
            }
            Scene::ReadmeInDocs => {
                "The preferred README lives at docs/README.md. Its ancestor opens and its real row is selected."
            }
        }
    }
}

// ------------------------------------------------------------------ repository --

/// Branch names, in the order GitHub lists them.
const BRANCHES: [&str; 2] = ["main", "feature/docs-polish"];

/// One commit per branch: the fixture's two branches really differ.
const MAIN_COMMIT: &str = "c0ffee0000000000000000000000000000000001";
const FEATURE_COMMIT: &str = "c0ffee0000000000000000000000000000000002";
const MAIN_TREE: &str = "a000000000000000000000000000000000000001";
const FEATURE_TREE: &str = "a000000000000000000000000000000000000002";
/// Extra trees, all reachable from both commits.
const DOCS_TREE: &str = "a000000000000000000000000000000000000010";
const FEATURE_DOCS_TREE: &str = "a000000000000000000000000000000000000013";
const FEATURE_GUIDE_BLOB: &str = "b00000000000000000000000000000000000000b";
const DOCS_GUIDES_TREE: &str = "a000000000000000000000000000000000000011";
const SRC_TREE: &str = "a000000000000000000000000000000000000020";
const FEATURE_SRC_TREE: &str = "a000000000000000000000000000000000000021";

const README_BLOB: &str = "b000000000000000000000000000000000000001";
const FEATURE_README_BLOB: &str = "b00000000000000000000000000000000000000a";
const GUIDE_BLOB: &str = "b000000000000000000000000000000000000002";
const NESTED_BLOB: &str = "b000000000000000000000000000000000000003";
const MAIN_RS_BLOB: &str = "b000000000000000000000000000000000000004";
const BINARY_BLOB: &str = "b000000000000000000000000000000000000005";
const EMPTY_BLOB: &str = "b000000000000000000000000000000000000006";
const HUGE_BLOB: &str = "b000000000000000000000000000000000000007";
const FEATURE_ONLY_BLOB: &str = "b000000000000000000000000000000000000008";

/// How many files the `LongTree` scene's root holds.
pub const LONG_TREE_FILES: usize = 400;

const README_TEXT: &str = r#"# Ledger

A tiny double-entry ledger, kept small enough to browse: two branches, nested
folders, Markdown, source code and a few unusual files.

## What is here

- `README.md` — this file
- `docs/guide.md` — a short guide
- `docs/guides/nested/deep-note.md` — a note two levels down
- `src/main.rs` — the program entry point
- `assets/logo.bin` — a small binary file

## Try it

- open `docs/guide.md` from the tree
- open the [relative link](docs/guide.md) below
- open `src/main.rs` for the read-only source view

> `main` and `feature/docs-polish` really do differ: the second branch
> adds `src/feature_note.rs` and rewrites the guide.

```rust
fn main() {
    let total = split_in_half(9, 4.5);
    println!("{total:?}"); // 你好 · 🚀
}
```
"#;

const FEATURE_README_TEXT: &str = r#"# Ledger (docs polish)

This branch rewrites the guide and adds a note file, so its README differs from
`main` on purpose.

## What changed here

- `docs/guide.md` was rewritten
- `src/feature_note.rs` exists only on this branch

Read the [guide](docs/guide.md) for the long version.
"#;

const GUIDE_TEXT: &str = r#"# Guide

The guide shows a normal Markdown document with the pieces the reader supports.

## Steps

1. Open `README.md`.
2. Follow the relative link back to [`README.md`](../README.md).
3. Open `src/main.rs` for source.

## Notes

- inline `code`, **bold**, *italic*
- a [nested note](guides/nested/deep-note.md)
- external: [Rust](https://www.rust-lang.org/)

> 中文段落：目录、分支、文件都可以反复打开。

```text
no syntax highlighting claim, only the generic highlighter
```
"#;

const FEATURE_GUIDE_TEXT: &str = r#"# Guide (rewritten)

On `feature/docs-polish` the guide says something different, which is how you
can tell the fixed commit of a switch apart.

Back to the [README](../README.md).
"#;

const NESTED_TEXT: &str = r#"# Deep note

This file lives two levels under `docs`, so its row has to be indented twice.

Back up to the [guide](../../guide.md) or the [README](../../../README.md).
"#;

const MAIN_RS_TEXT: &str = "//! A tiny ledger.\n\nfn split_in_half(amount: u32, shares: f64) -> f64 {\n    let each = amount as f64 / shares;\n    each\n}\n\nfn main() {\n    println!(\"{}\", split_in_half(9, 4.5));\n}\n";

const FEATURE_NOTE_TEXT: &str =
    "//! Only present on `feature/docs-polish`.\n\npub const NOTE: &str = \"你 好 · 🚀\";\n";

const BINARY_BYTES: [u8; 48] = [
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0xff, 0xfe, 0x00, 0x01, 0x02, 0x03, 0x04, 0x05,
    0x7f, 0x45, 0x4c, 0x46, 0x02, 0x01, 0x01, 0x00, 0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1,
    0x52, 0x49, 0x46, 0x46, 0x24, 0x00, 0x00, 0x00, 0x57, 0x41, 0x56, 0x45, 0x66, 0x6d, 0x74, 0x20,
];

/// Owner and name of the fixture repository.
pub const OWNER: &str = "octo";
/// Repository name.
pub const NAME: &str = "ledger";

fn locator_path() -> String {
    format!("/repos/{OWNER}/{NAME}")
}

// --------------------------------------------------------------------- server --

/// Which scripted, one-shot failure a scene arms.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ArmedFailure {
    Languages,
    ReleasesSummary,
    ReleasesPage,
    ReleasesDetail,
    RepositoryDetails,
    Branches,
    Root,
    Directory,
    File,
    StarSummary,
    PullPage,
    CommitPage,
    IssuePage,
}

#[cfg(test)]
type ListRefusalGate = (std::sync::mpsc::Sender<()>, std::sync::mpsc::Receiver<()>);

/// A deterministic, request-addressed repository.
///
/// `execute` answers by identity: the same request returns the same response as
/// often as it is asked. Only `armed` failures are consumed, and only once.
pub struct FixtureTransport {
    scene: Mutex<Scene>,
    armed: Mutex<Option<ArmedFailure>>,
    requests: Mutex<Vec<String>>,
    /// Development diagnostics: requests this fixture does not model.
    mismatches: Mutex<VecDeque<String>>,
    /// Which synthetic identity the next `/user` answers. Tests use it to make
    /// A→B→A a real account change instead of two names for one account.
    identity: Mutex<(u64, String)>,
    /// Per-account server state. Account switches cannot inherit another
    /// account's starred observation; aggregate counts live only in summaries.
    starred: Mutex<BTreeMap<u64, bool>>,
    star_writes: Mutex<usize>,
    star_methods: Mutex<Vec<(u64, crate::network::transport::HttpMethod)>>,
    star_counts: Mutex<BTreeMap<u64, u64>>,
    /// Test-only: answer the details read with another numeric repository ID, so a delete and
    /// re-create at the same owner/name can be exercised.
    replacement_id: Mutex<Option<u64>>,
    /// Test-only: answer the details read with an unparsable body. That is a retryable error with
    /// no cache fallback, so the page keeps its online provenance.
    malformed_summary: Mutex<bool>,
    #[cfg(test)]
    pub issue_page_three_count: Mutex<Option<usize>>,
    #[cfg(test)]
    pub numbered_issue_total: Mutex<Option<usize>>,
    #[cfg(test)]
    pub issue_page_one_status: Mutex<Option<u16>>,
    #[cfg(test)]
    pub issue_page_two_status: Mutex<Option<u16>>,
    #[cfg(test)]
    pub list_refusal_gate: Mutex<Option<ListRefusalGate>>,
    #[cfg(test)]
    pub issue_retry_reply: Mutex<Option<tokio::sync::oneshot::Receiver<()>>>,
    #[cfg(test)]
    pub issue_page_two_no_store: Mutex<bool>,
    #[cfg(test)]
    pub pull_page_one_status: Mutex<Option<u16>>,
    #[cfg(test)]
    pub pull_page_one_bad_link: Mutex<bool>,
    #[cfg(test)]
    issue_page_holds: Mutex<BTreeMap<String, tokio::sync::oneshot::Receiver<()>>>,
    #[cfg(test)]
    pub pull_page_two_status: Mutex<Option<u16>>,
    #[cfg(test)]
    pub pull_comments_refusal: Mutex<Option<u64>>,
    #[cfg(test)]
    pub pull_range_last: Mutex<Option<u32>>,
    #[cfg(test)]
    pub pull_range_overrides: Mutex<BTreeMap<u32, (u32, bool)>>,
    #[cfg(test)]
    pub pull_next_only: Mutex<bool>,
    #[cfg(test)]
    pub pull_page_three_status: Mutex<Option<u16>>,
    #[cfg(test)]
    pub pull_page_hold: Mutex<Option<(u32, tokio::sync::oneshot::Receiver<()>)>>,
    #[cfg(test)]
    pub pull_page_two_no_store: Mutex<bool>,
}

impl FixtureTransport {
    pub fn new(scene: Scene) -> Self {
        Self {
            scene: Mutex::new(scene),
            armed: Mutex::new(armed_for(scene)),
            requests: Mutex::new(Vec::new()),
            mismatches: Mutex::new(VecDeque::new()),
            identity: Mutex::new((7, OWNER.to_string())),
            starred: Mutex::new(BTreeMap::new()),
            star_writes: Mutex::new(0),
            star_methods: Mutex::new(Vec::new()),
            star_counts: Mutex::new(BTreeMap::from([(7, 128), (1, 128), (8, 128)])),
            replacement_id: Mutex::new(None),
            malformed_summary: Mutex::new(false),
            #[cfg(test)]
            issue_page_three_count: Mutex::new(None),
            #[cfg(test)]
            numbered_issue_total: Mutex::new(None),
            #[cfg(test)]
            issue_page_one_status: Mutex::new(None),
            #[cfg(test)]
            issue_page_two_status: Mutex::new(None),
            #[cfg(test)]
            list_refusal_gate: Mutex::new(None),
            #[cfg(test)]
            issue_retry_reply: Mutex::new(None),
            #[cfg(test)]
            issue_page_two_no_store: Mutex::new(false),
            #[cfg(test)]
            pull_page_one_status: Mutex::new(None),
            #[cfg(test)]
            pull_page_one_bad_link: Mutex::new(false),
            #[cfg(test)]
            issue_page_holds: Mutex::new(BTreeMap::new()),
            #[cfg(test)]
            pull_page_two_status: Mutex::new(None),
            #[cfg(test)]
            pull_comments_refusal: Mutex::new(None),
            #[cfg(test)]
            pull_range_last: Mutex::new(None),
            #[cfg(test)]
            pull_range_overrides: Mutex::new(BTreeMap::new()),
            #[cfg(test)]
            pull_next_only: Mutex::new(false),
            #[cfg(test)]
            pull_page_three_status: Mutex::new(None),
            #[cfg(test)]
            pull_page_hold: Mutex::new(None),
            #[cfg(test)]
            pull_page_two_no_store: Mutex::new(false),
        }
    }

    /// Sets the identity a later `/user` (i.e. login) will verify.
    pub fn set_identity(&self, id: u64, login: &str) {
        *self.identity.lock().unwrap() = (id, login.to_string());
        self.star_counts.lock().unwrap().entry(id).or_insert(128);
    }

    /// Answers later details reads with an unparsable body (retryable, no cache fallback).
    pub fn set_malformed_summary(&self, malformed: bool) {
        *self.malformed_summary.lock().unwrap() = malformed;
    }

    /// Answers later repository details reads with this numeric ID instead of the fixture's own.
    pub fn set_repository_id(&self, id: Option<u64>) {
        *self.replacement_id.lock().unwrap() = id;
    }

    /// Switches scene, clearing any half-consumed failure and the request log.
    pub fn set_scene(&self, scene: Scene) {
        *self.scene.lock().unwrap() = scene;
        *self.armed.lock().unwrap() = armed_for(scene);
        self.requests.lock().unwrap().clear();
        self.mismatches.lock().unwrap().clear();
        self.starred.lock().unwrap().clear();
        *self.star_writes.lock().unwrap() = 0;
    }

    pub fn scene(&self) -> Scene {
        *self.scene.lock().unwrap()
    }

    /// Delays a numbered Issues fixture reply after the server has logged the request.
    #[cfg(test)]
    pub fn hold_numbered_issue_page(&self, page: usize) -> tokio::sync::oneshot::Sender<()> {
        let (release, hold) = tokio::sync::oneshot::channel();
        let start = numbered_issue_cursor((page - 1) * 30);
        self.issue_page_holds.lock().unwrap().insert(start, hold);
        release
    }

    #[cfg(test)]
    fn take_issue_page_hold(
        &self,
        response: &HttpResponse,
    ) -> Option<tokio::sync::oneshot::Receiver<()>> {
        let mut holds = self.issue_page_holds.lock().unwrap();
        if holds.is_empty() {
            return None;
        }
        let body: serde_json::Value = serde_json::from_str(&response.body).ok()?;
        let start = body["data"]["repository"]["issues"]["pageInfo"]["startCursor"].as_str()?;
        holds.remove(start)
    }

    /// Every request URL the fixture answered, in order.
    pub fn recorded(&self) -> Vec<String> {
        self.requests.lock().unwrap().clone()
    }

    /// How many requests the fixture answered whose path contains `needle`.
    pub fn count(&self, needle: &str) -> usize {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .filter(|url| url.contains(needle))
            .count()
    }

    pub fn clear_recorded(&self) {
        self.requests.lock().unwrap().clear();
    }

    /// Makes the next first-page release list read fail once, so a test can observe a retained
    /// cache only after the refresh is actually confirmed failed.
    pub fn fail_next_release_page(&self) {
        *self.armed.lock().unwrap() = Some(ArmedFailure::ReleasesPage);
    }

    /// Makes the next by-ID latest release read fail once.
    pub fn fail_next_release_detail(&self) {
        *self.armed.lock().unwrap() = Some(ArmedFailure::ReleasesDetail);
    }

    /// Makes the next repository details read fail once.
    pub fn fail_next_repository_summary(&self) {
        *self.armed.lock().unwrap() = Some(ArmedFailure::RepositoryDetails);
    }

    pub fn star_method_count(&self, method: crate::network::transport::HttpMethod) -> usize {
        self.star_methods
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, recorded)| *recorded == method)
            .count()
    }

    /// Development configuration errors seen so far (unmodelled requests).
    pub fn mismatches(&self) -> Vec<String> {
        self.mismatches.lock().unwrap().iter().cloned().collect()
    }

    fn record(&self, url: &str) {
        self.requests.lock().unwrap().push(url.to_string());
    }

    fn mismatch(&self, url: &str) -> HttpResponse {
        let message = format!(
            "repository fixture does not model this request: {url}\n\
             The preview only answers the fixture repository's own resources. \
             Add the request to src/bin_support/repository_fixture.rs instead of \
             treating this as a GitHub permission result."
        );
        self.mismatches.lock().unwrap().push_back(message.clone());
        eprintln!("[repository fixture] {message}");
        json_response(599, &serde_json::json!({ "message": message }).to_string())
    }

    /// Answers one request by identity.
    fn answer(&self, request: &HttpRequest) -> Result<HttpResponse, TransportError> {
        let scene = self.scene();
        let url = &request.url;
        self.record(url);
        if url == "https://github.com/octo/ledger/network/dependents" {
            let body = match scene {
                Scene::OverviewLong => Some(DEPENDENTS_HTML),
                Scene::OverviewNoDependents => Some(NO_DEPENDENTS_HTML),
                Scene::LatestUnavailable if anonymous(request) => {
                    return Ok(json_response(403, "{}"));
                }
                _ => None,
            };
            return Ok(match body {
                Some(body) if anonymous(request) => json_response(200, body),
                _ => self.mismatch(url),
            });
        }
        if split_url(url).is_some_and(|(path, _)| path == "/user/starred/octo/ledger") {
            return self.answer_star(request, scene);
        }
        if request.method == crate::network::transport::HttpMethod::Post
            && url.ends_with("/graphql")
        {
            let body: serde_json::Value =
                serde_json::from_str(request.body.as_deref().unwrap_or("")).unwrap_or_default();
            if body["query"]
                .as_str()
                .is_some_and(|query| query.starts_with("query RepositoryIssueList"))
            {
                self.record("RepositoryIssueList");
                return Ok(self.issues(&body["variables"], url));
            }
            if body["query"]
                .as_str()
                .is_some_and(|query| query.starts_with("query RepositoryActiveIssueList"))
            {
                self.record("RepositoryActiveIssueList");
                return Ok(self.active_issues(&body["variables"], url));
            }
            if body["query"]
                .as_str()
                .is_some_and(|query| query.starts_with("query PullListComments"))
            {
                self.record("PullListComments");
                let Some(ids) = body["variables"]["ids"].as_array() else {
                    return Ok(self.mismatch(url));
                };
                #[cfg(test)]
                if let Some(number) = *self.pull_comments_refusal.lock().unwrap()
                    && ids.contains(&serde_json::Value::String(format!("fixture-pull-{number}")))
                {
                    return Ok(json_response(401, "{}"));
                }
                let nodes: Option<Vec<_>> =
                    ids.iter()
                        .map(|id| {
                            let number = id
                                .as_str()?
                                .strip_prefix("fixture-pull-")?
                                .parse::<u64>()
                                .ok()?;
                            (7..=12).contains(&number).then(|| serde_json::json!({
                        "id": id, "number": number, "comments": {"totalCount": number % 3}
                    }))
                        })
                        .collect();
                return Ok(nodes.map_or_else(
                    || self.mismatch(url),
                    |nodes| {
                        json_response(
                            200,
                            &serde_json::json!({"data":{"nodes":nodes}}).to_string(),
                        )
                    },
                ));
            }
            if body["query"]
                .as_str()
                .is_some_and(|query| query.contains("RepositoryReleaseSummary"))
            {
                self.record("RepositoryReleaseSummary");
                return Ok(self.release_summary(&body["variables"], scene, url));
            }
            if body["variables"]["owner"] != OWNER
                || body["variables"]["name"] != NAME
                || !body["query"].as_str().is_some_and(|query| {
                    query.contains("RepositoryOpenCounts")
                        && query.contains("states: OPEN")
                        && !query.contains("mutation")
                })
            {
                return Ok(self.mismatch(url));
            }
            let (issues, prs) = if scene == Scene::OverviewZero {
                (0, 0)
            } else if scene == Scene::OverviewLong {
                (123456, 98765)
            } else {
                (3, 1)
            };
            let mut value = serde_json::json!({"data":{"repository":{"databaseId":42,"issues":{"totalCount":issues},"pullRequests":{"totalCount":prs}}}});
            if scene == Scene::OverviewPartial {
                value["errors"] =
                    serde_json::json!([{"type":"FORBIDDEN","path":["repository","pullRequests"]}]);
            }
            if scene == Scene::OverviewError {
                return Ok(json_response(500, "{}"));
            }
            return Ok(json_response(200, &value.to_string()));
        }
        if request.method != crate::network::transport::HttpMethod::Get {
            return Ok(self.mismatch(url));
        }
        // The root repository path is `/repos/owner/name`; everything else hangs
        // off it, so strip the base once and dispatch on the remainder.
        let base = locator_path();
        let Some((path, query)) = split_url(url) else {
            return Ok(self.mismatch(url));
        };
        // The preview signs in through the real `AccountService`, so the
        // fixture also answers the identity endpoint that login verifies.
        if path == "/user" {
            let (id, login) = self.identity.lock().unwrap().clone();
            return Ok(json_response(
                200,
                &serde_json::json!({ "id": id, "login": login }).to_string(),
            ));
        }
        if path == "/repositories/42/commits" {
            return Ok(self.commit_history(url, scene));
        }
        if path == "/repositories/42/releases" && query == Some("per_page=10&page=2") {
            return Ok(self.extras("/releases", query, scene, url));
        }
        let Some(rest) = path.strip_prefix(&base) else {
            return Ok(self.mismatch(url));
        };

        match rest {
            // GET /repos/{owner}/{name}
            "" if scene == Scene::StarSummaryFailure
                && *self.star_writes.lock().unwrap() > 0
                && self.take_armed(ArmedFailure::StarSummary) =>
            {
                Ok(json_response(503, "{}"))
            }
            "" if *self.malformed_summary.lock().unwrap() => {
                Ok(json_response(200, r#"{"this is not a repository":"#))
            }
            "" if self.take_armed(ArmedFailure::RepositoryDetails) => Ok(json_response(
                503,
                r#"{"message":"synthetic repository failure"}"#,
            )),
            "" => Ok(json_response(200, &self.details_body(scene).to_string())),
            "/license" if matches!(scene, Scene::OverviewLong | Scene::OverviewNoDependents) => {
                Ok(json_response(
                    200,
                    r#"{"html_url":"https://github.com/octo/ledger/blob/main/legal/LICENSE.md"}"#,
                ))
            }
            "/license" if scene == Scene::OverviewError => Ok(json_response(403, "{}")),
            "/branches" => Ok(self.branches(scene, url)),
            "/pulls" => Ok(self.pulls(query.unwrap_or_default(), url, scene)),
            "/releases" | "/releases/latest" | "/releases/501" | "/contributors" | "/languages" => {
                Ok(self.extras(rest, query, scene, url))
            }
            branch_path => {
                if let Some(reference) = branch_path.strip_prefix("/commits/") {
                    return Ok(self.commit(scene, reference, url));
                }
                if let Some(sha) = branch_path.strip_prefix("/git/trees/") {
                    return Ok(self.tree(scene, sha, url));
                }
                if let Some(sha) = branch_path.strip_prefix("/git/blobs/") {
                    return Ok(self.blob(scene, sha, url));
                }
                if branch_path == "/readme" {
                    return Ok(self.readme(scene, query, url));
                }
                Ok(self.mismatch(url))
            }
        }
    }

    fn commit_history(&self, url: &str, scene: Scene) -> HttpResponse {
        let mut request = reqwest::Url::parse(url).unwrap();
        let query: BTreeMap<_, _> = request.query_pairs().into_owned().collect();
        let size = match query.get("per_page").map(String::as_str) {
            Some("1") => 1,
            Some("30") => 30,
            _ => return self.mismatch(url),
        };
        let Some(page) = query
            .get("page")
            .and_then(|page| page.parse::<usize>().ok())
            .filter(|page| *page > 0)
        else {
            return self.mismatch(url);
        };
        let sha = query.get("sha").map(String::as_str);
        if scene == Scene::EmptyRepository {
            return json_response(409, r#"{"message":"Git Repository is empty."}"#);
        }
        if size == 30
            && page == 2
            && sha == Some(MAIN_COMMIT)
            && scene == Scene::CommitPageFailure
            && self.take_armed(ArmedFailure::CommitPage)
        {
            return json_response(503, "{}");
        }
        const ROOT: &str = "c0ffee0000000000000000000000000000000003";
        let shas: Vec<String> = match sha {
            Some("refs/heads/main" | MAIN_COMMIT) | None => {
                std::iter::once(MAIN_COMMIT.to_owned())
                    .chain((4u64..35).map(|number| {
                        format!("{:07x}{:033x}", 0x8d4e100u64 + number * 0x1a7, number)
                    }))
                    .chain(std::iter::once(ROOT.to_owned()))
                    .collect()
            }
            Some(
                "refs/heads/feature/docs-polish"
                | "refs/heads/feature/a-very-long-branch-name-for-narrow-window-and-tooltip-acceptance"
                | FEATURE_COMMIT,
            ) => {
                vec![FEATURE_COMMIT.to_owned(), ROOT.to_owned()]
            }
            _ => return self.mismatch(url),
        };
        let last = shas.len().div_ceil(size);
        if page > last {
            return self.mismatch(url);
        }
        let entries: Vec<_> = shas
            .iter()
            .enumerate()
            .skip((page - 1) * size)
            .take(size)
            .map(|(index, sha)| {
                let is_main = shas.len() > 2;
                let (message, git_name, date, verified, github_author) = match sha.as_str() {
                    MAIN_COMMIT => (
                        "Maintain ledger\n\nWrite up the balance rules.\n\nEnsure multi-line commit bodies preserve 中文说明 and indented examples."
                            .to_string(),
                        "Octo Cat",
                        "2026-11-25T16:40:00Z".to_string(),
                        true,
                        Some(serde_json::json!({
                            "id": 101,
                            "login": "octo",
                            "avatar_url": "https://avatars.githubusercontent.com/u/101?v=4",
                            "type": "User"
                        })),
                    ),
                    FEATURE_COMMIT => (
                        "Polish the documentation".to_string(),
                        "Octo Cat",
                        "2026-11-25T11:00:00Z".to_string(),
                        true,
                        Some(serde_json::json!({
                            "id": 101,
                            "login": "octo",
                            "avatar_url": "https://avatars.githubusercontent.com/u/101?v=4",
                            "type": "User"
                        })),
                    ),
                    ROOT => (
                        "Initialize ledger".to_string(),
                        "Octo Cat",
                        "2026-11-21T08:00:00Z".to_string(),
                        true,
                        Some(serde_json::json!({
                            "id": 101,
                            "login": "octo",
                            "avatar_url": "https://avatars.githubusercontent.com/u/101?v=4",
                            "type": "User"
                        })),
                    ),
                    _ if is_main && index == 1 => (
                        "feat(ui): 优化仓库提交历史长标题截断与混合字符排版 when viewport width narrows below 560px without crowding short SHA copy controls"
                            .to_string(),
                        "dependabot[bot]",
                        "2026-11-25T14:12:00Z".to_string(),
                        true,
                        Some(serde_json::json!({
                            "id": 49699333,
                            "login": "dependabot[bot]",
                            "avatar_url": "https://avatars.githubusercontent.com/in/29110?v=4",
                            "type": "Bot"
                        })),
                    ),
                    _ if is_main && index == 2 => (
                        "Merge pull request #142 from octo/ledger-reconcile\n\nReconcile concurrent balance entries across accounts."
                            .to_string(),
                        "Lin Chen",
                        "2026-11-25T09:05:00Z".to_string(),
                        false,
                        Some(serde_json::json!({
                            "id": 102,
                            "login": "lin-chen",
                            "avatar_url": "https://avatars.githubusercontent.com/u/102?v=4",
                            "type": "User"
                        })),
                    ),
                    _ if is_main && index == 3 => (
                        "fix(cache): 修复跨页同日提交分组与离线快照回退边界".to_string(),
                        "Alex Rivera",
                        "2026-11-24T21:30:00Z".to_string(),
                        false,
                        None,
                    ),
                    _ if is_main && index == 30 => (
                        "refactor(ledger): consolidate page-two same-day entries".to_string(),
                        "Lin Chen",
                        "2026-11-22T12:20:00Z".to_string(),
                        false,
                        Some(serde_json::json!({
                            "id": 102,
                            "login": "lin-chen",
                            "avatar_url": "https://avatars.githubusercontent.com/u/102?v=4",
                            "type": "User"
                        })),
                    ),
                    _ if is_main && index == 31 => (
                        "test(ledger): verify cross-page calendar grouping".to_string(),
                        "Octo Cat",
                        "2026-11-22T09:10:00Z".to_string(),
                        true,
                        Some(serde_json::json!({
                            "id": 101,
                            "login": "octo",
                            "avatar_url": "https://avatars.githubusercontent.com/u/101?v=4",
                            "type": "User"
                        })),
                    ),
                    _ => {
                        let (day, hour) = if index <= 11 {
                            (24, 20usize.saturating_sub(index - 3))
                        } else if index <= 25 {
                            (23, 22usize.saturating_sub(index - 12))
                        } else {
                            (22, 22usize.saturating_sub((index - 26) * 2))
                        };
                        let (git_name, github_author, verified) = match index % 3 {
                            0 => (
                                "Octo Cat",
                                Some(serde_json::json!({
                                    "id": 101,
                                    "login": "octo",
                                    "avatar_url": "https://avatars.githubusercontent.com/u/101?v=4",
                                    "type": "User"
                                })),
                                true,
                            ),
                            1 => (
                                "Lin Chen",
                                Some(serde_json::json!({
                                    "id": 102,
                                    "login": "lin-chen",
                                    "avatar_url": "https://avatars.githubusercontent.com/u/102?v=4",
                                    "type": "User"
                                })),
                                false,
                            ),
                            _ => ("Alex Rivera", None, false),
                        };
                        (
                            format!("Ledger revision {}", shas.len() - index),
                            git_name,
                            format!("2026-11-{day:02}T{hour:02}:15:00Z"),
                            verified,
                            github_author,
                        )
                    }
                };
                let parents: Vec<_> = if is_main && index == 2 {
                    [shas.get(3), shas.get(4)]
                        .into_iter()
                        .flatten()
                        .map(|parent| serde_json::json!({ "sha": parent }))
                        .collect()
                } else {
                    shas.get(index + 1)
                        .into_iter()
                        .map(|parent| serde_json::json!({ "sha": parent }))
                        .collect()
                };
                serde_json::json!({
                    "sha": sha,
                    "commit": {
                        "message": message,
                        "author": { "name": git_name, "date": date },
                        "verification": { "verified": verified }
                    },
                    "author": github_author,
                    "parents": parents
                })
            })
            .collect();
        let mut response = json_response(200, &serde_json::to_string(&entries).unwrap());
        if page < last {
            let mut link = |number| {
                request
                    .query_pairs_mut()
                    .clear()
                    .extend_pairs(query.iter().filter(|(key, _)| key.as_str() != "page"))
                    .append_pair("page", &usize::to_string(&number));
                request.to_string()
            };
            response.headers.push((
                "link".into(),
                format!(
                    "<{}>; rel=\"next\", <{}>; rel=\"last\"",
                    link(page + 1),
                    link(last)
                ),
            ));
        }
        response
    }

    fn issue_type(number: usize) -> serde_json::Value {
        match number {
            100 => serde_json::json!({"name": "Feature", "color": "BLUE"}),
            99 => serde_json::json!({"name": "Bug", "color": "RED"}),
            98 => serde_json::json!({"name": "Performance", "color": "PURPLE"}),
            41 => serde_json::json!({"name": "Task", "color": "GREEN"}),
            _ => serde_json::Value::Null,
        }
    }

    fn issues(&self, variables: &serde_json::Value, url: &str) -> HttpResponse {
        if variables["owner"] != OWNER || variables["name"] != NAME {
            return self.mismatch(url);
        }
        let state = variables["states"][0].as_str();
        let row = |number, state| {
            let status = match (state, number) {
                ("OPEN", 100) => {
                    serde_json::json!({"id": "IS_kgAD", "name": "Todo", "category": {"key": "planned"}})
                }
                ("OPEN", 99) => {
                    serde_json::json!({"id": "IS_kgAE", "name": "In progress", "category": {"key": "started"}})
                }
                ("OPEN", 98) => {
                    serde_json::json!({"id": "IS_kgAI", "name": "In review", "category": {"key": "started"}})
                }
                ("OPEN", 97) => {
                    serde_json::json!({"id": "IS_kgAC", "name": "Backlog", "category": {"key": "backlog"}})
                }
                ("CLOSED", 42) => {
                    serde_json::json!({"id": "IS_kgAG", "name": "Not planned", "category": {"key": "not_planned"}})
                }
                ("CLOSED", 41) => {
                    serde_json::json!({"id": "IS_kgAF", "name": "Done", "category": {"key": "completed"}})
                }
                _ => serde_json::Value::Null,
            };
            serde_json::json!({
                "number": number,
                "title": if number == 97 { "[Bug] Untyped issue with a documentation label".to_owned() } else { format!("Fixture issue {number}") },
                "issueType": Self::issue_type(number),
                "state": state, "updatedAt": "2026-11-01T12:00:00Z",
                "stateReason": match (state, number) {
                    ("CLOSED", 42) => Some("NOT_PLANNED"),
                    ("CLOSED", 41) => Some("COMPLETED"),
                    _ => None,
                },
                "status": status,
                "author": {"login": "fixture-issue-author"},
                "comments": {"totalCount": 0},
                "labels": {"nodes": [{"name": "documentation", "color": "0075ca"}], "totalCount": 1}
            })
        };
        let needs_retry = self.scene() == Scene::IssuePageFailure;
        let numbered_total = match self.scene() {
            Scene::NumberedIssues | Scene::NumberedIssueJumpFailure => Some(142_usize),
            #[cfg(test)]
            Scene::SixteenIssuePages => Some(462),
            Scene::LargeIssueList => Some(20_000),
            _ => None,
        };
        #[cfg(test)]
        let numbered_total = self.numbered_issue_total.lock().unwrap().or(numbered_total);
        if let (Some(total), Some("OPEN")) = (numbered_total, state) {
            let cursor = numbered_issue_cursor;
            let position = |value: &serde_json::Value| {
                let value = value.as_str()?;
                (0..total).find(|&index| value == cursor(index))
            };
            let (start, end) = if let Some(last) = variables["last"].as_u64() {
                let end = if variables["before"].is_null() {
                    total
                } else if let Some(end) = position(&variables["before"]) {
                    end
                } else {
                    return self.mismatch(url);
                };
                if !(1..=30).contains(&last) || end < last as usize {
                    return self.mismatch(url);
                }
                (end - last as usize, end)
            } else if variables["first"] == 30 {
                let start = if variables["after"].is_null() {
                    0
                } else if let Some(end) = position(&variables["after"]) {
                    end + 1
                } else {
                    return self.mismatch(url);
                };
                (start, (start + 30).min(total))
            } else {
                return self.mismatch(url);
            };
            #[cfg(test)]
            self.record(&format!("issue-page:{}", start / 30 + 1));
            #[cfg(test)]
            if start == 0
                && let Some(status) = *self.issue_page_one_status.lock().unwrap()
            {
                return json_response(status, "{}");
            }
            #[cfg(test)]
            if start == 30
                && let Some(status) = *self.issue_page_two_status.lock().unwrap()
            {
                return json_response(status, "{}");
            }
            if start == 60 && self.take_armed(ArmedFailure::IssuePage) {
                return json_response(503, "{}");
            }
            #[cfg(test)]
            let reported_count = if start == 60 {
                self.issue_page_three_count.lock().unwrap().unwrap_or(total)
            } else {
                total
            };
            #[cfg(not(test))]
            let reported_count = total;
            let nodes = (start..end)
                .map(|index| row(2 * (total - index), "OPEN"))
                .collect::<Vec<_>>();
            let response = json_response(
                200,
                &serde_json::json!({"data":{
                    "repository":{
                        "fullDatabaseId":"42",
                        "openIssues": {"totalCount": reported_count},
                        "closedIssues": {"totalCount": 2},
                        "issues": {
                            "nodes": nodes,
                            "pageInfo": {"hasPreviousPage": start > 0, "startCursor": cursor(start),
                                "hasNextPage": end < total, "endCursor": cursor(end - 1)},
                            "totalCount": reported_count
                        }
                    },
                    "activeIssues": {"issueCount": 3}
                }})
                .to_string(),
            );
            #[cfg(test)]
            let response = {
                let mut response = response;
                if start == 30 && *self.issue_page_two_no_store.lock().unwrap() {
                    response
                        .headers
                        .push(("cache-control".into(), "no-store".into()));
                }
                response
            };
            return response;
        }
        if variables["first"] != 30 {
            return self.mismatch(url);
        }
        let open_total = if needs_retry { 32 } else { 31 };
        let (nodes, end, total) = match (state, &variables["after"]) {
            (Some("OPEN"), after) if after.is_null() => (
                (71..=100).rev().map(|n| row(n, "OPEN")).collect::<Vec<_>>(),
                Some("fixture:end:71"),
                open_total,
            ),
            (Some("OPEN"), after) if after == "fixture:end:71" && needs_retry => {
                (vec![row(69, "OPEN")], Some("fixture:end:69"), 32)
            }
            (Some("OPEN"), after) if after == "fixture:end:71" => (vec![row(69, "OPEN")], None, 31),
            (Some("OPEN"), after) if after == "fixture:end:69" && needs_retry => {
                if self.take_armed(ArmedFailure::IssuePage) {
                    return json_response(503, "{}");
                }
                (vec![row(68, "OPEN")], None, 32)
            }
            (Some("CLOSED"), after) if after.is_null() => {
                (vec![row(42, "CLOSED"), row(41, "CLOSED")], None, 2)
            }
            _ => return self.mismatch(url),
        };
        json_response(
            200,
            &serde_json::json!({"data":{
                "repository":{
                    "fullDatabaseId":"42",
                    "openIssues": {"totalCount": open_total},
                    "closedIssues": {"totalCount": 2},
                    "issues":{
                        "nodes": nodes,
                        "pageInfo": {"hasNextPage": end.is_some(), "endCursor": end},
                        "totalCount": total
                    }
                },
                "activeIssues": {"issueCount": 3}
            }})
            .to_string(),
        )
    }

    fn active_issues(&self, variables: &serde_json::Value, url: &str) -> HttpResponse {
        if variables["owner"] != OWNER || variables["name"] != NAME || variables["first"] != 30 {
            return self.mismatch(url);
        }
        let expected_query = format!(
            "repo:{OWNER}/{NAME} is:issue is:open (status:Todo OR status:\"In progress\" OR status:\"In review\") sort:created-desc"
        );
        if variables["activeQuery"].as_str() != Some(expected_query.as_str())
            || !variables["after"].is_null()
        {
            return self.mismatch(url);
        }
        let open_total = if self.scene() == Scene::IssuePageFailure {
            32
        } else {
            31
        };
        let nodes = vec![
            serde_json::json!({
                "number": 100, "title": "Fixture issue 100",
                "issueType": Self::issue_type(100),
                "state": "OPEN", "updatedAt": "2026-11-01T12:00:00Z",
                "stateReason": null,
                "status": {"id": "IS_kgAD", "name": "Todo", "category": {"key": "planned"}},
                "author": {"login": "fixture-issue-author"},
                "comments": {"totalCount": 0},
                "labels": {"nodes": [{"name": "documentation", "color": "0075ca"}], "totalCount": 1}
            }),
            serde_json::json!({
                "number": 99, "title": "Fixture issue 99",
                "issueType": Self::issue_type(99),
                "state": "OPEN", "updatedAt": "2026-11-01T12:00:00Z",
                "stateReason": null,
                "status": {"id": "IS_kgAE", "name": "In progress", "category": {"key": "started"}},
                "author": {"login": "fixture-issue-author"},
                "comments": {"totalCount": 0},
                "labels": {"nodes": [{"name": "documentation", "color": "0075ca"}], "totalCount": 1}
            }),
            serde_json::json!({
                "number": 98, "title": "Fixture issue 98",
                "issueType": Self::issue_type(98),
                "state": "OPEN", "updatedAt": "2026-11-01T12:00:00Z",
                "stateReason": null,
                "status": {"id": "IS_kgAI", "name": "In review", "category": {"key": "started"}},
                "author": {"login": "fixture-issue-author"},
                "comments": {"totalCount": 0},
                "labels": {"nodes": [{"name": "documentation", "color": "0075ca"}], "totalCount": 1}
            }),
        ];
        json_response(
            200,
            &serde_json::json!({"data":{
                "repository":{
                    "fullDatabaseId":"42",
                    "openIssues": {"totalCount": open_total},
                    "closedIssues": {"totalCount": 2}
                },
                "activeIssues": {
                    "issueCount": nodes.len(),
                    "pageInfo": {"hasNextPage": false, "endCursor": null},
                    "nodes": nodes
                }
            }})
            .to_string(),
        )
    }

    /// The bounded metadata-only release summary the overview actually reads.
    ///
    /// It answers only what the query asks for: a count and one release's scalar
    /// fields. Any scene that wants a different shape (empty, no latest, long tag,
    /// one scripted failure) changes this answer, not a release body.
    fn release_summary(
        &self,
        variables: &serde_json::Value,
        scene: Scene,
        url: &str,
    ) -> HttpResponse {
        if variables["owner"] != OWNER || variables["name"] != NAME {
            return self.mismatch(url);
        }
        if scene == Scene::ReleasesFailure && self.take_armed(ArmedFailure::ReleasesSummary) {
            return json_response(503, "{}");
        }
        let (count, latest) = match scene {
            Scene::OverviewZero => (0, serde_json::Value::Null),
            Scene::LatestUnavailable => (3, serde_json::Value::Null),
            Scene::OverviewLong => (12_345, release_summary_node(scene)),
            _ => (1, release_summary_node(scene)),
        };
        json_response(
            200,
            &serde_json::json!({"data":{"repository":{
                "fullDatabaseId":"42",
                "releases":{"totalCount":count},
                "latestRelease":latest
            }}})
            .to_string(),
        )
    }

    fn pulls(&self, _query: &str, url: &str, scene: Scene) -> HttpResponse {
        let params = reqwest::Url::parse(url).expect("fixture URL");
        let params: BTreeMap<_, _> = params.query_pairs().collect();
        let state = params.get("state").map(|value| value.as_ref());
        let page = params.get("page").map(|value| value.as_ref());
        let pulled = |number, state, draft, merged| {
            serde_json::json!({
                "id": 9000 + number, "number": number, "node_id": format!("fixture-pull-{number}"),
                "title": format!("Fixture pull request {number}"),
                "state": state, "draft": draft, "merged_at": merged,
                "user": {"login": "octo"},
                "labels": [{"name": "enhancement", "color": "a2eeef"}],
                "head": {"ref": "feature/fixture"}, "base": {"ref": "main"},
                "created_at": "2026-10-20T12:00:00Z",
                "updated_at": "2026-11-01T12:00:00Z"
            })
        };
        #[cfg(test)]
        if page == Some("1")
            && let Some(status) = *self.pull_page_one_status.lock().unwrap()
        {
            return json_response(status, "{}");
        }
        #[cfg(test)]
        if state == Some("open")
            && let Some(last) = *self.pull_range_last.lock().unwrap()
            && let Some(number) = page.and_then(|page| page.parse::<u32>().ok())
        {
            let (last, next_only) = self
                .pull_range_overrides
                .lock()
                .unwrap()
                .get(&number)
                .copied()
                .unwrap_or_else(|| (last, *self.pull_next_only.lock().unwrap()));
            let body = if number <= last {
                serde_json::json!([pulled(100 + number, "open", false, None)])
            } else {
                serde_json::json!([])
            };
            let mut response = json_response(200, &body.to_string());
            if page == Some("2") && *self.pull_page_two_no_store.lock().unwrap() {
                response
                    .headers
                    .push(("cache-control".into(), "no-store".into()));
            }
            if number < last {
                let link = |page, relation| {
                    format!(
                        "<https://api.github.com/repositories/42/pulls?state=open&per_page=30&page={page}>; rel=\"{relation}\""
                    )
                };
                let next = link(number + 1, "next");
                let links = if next_only {
                    next
                } else {
                    format!("{next}, {}", link(last, "last"))
                };
                response.headers.push(("link".into(), links));
            }
            return response;
        }
        #[cfg(test)]
        let page_three_status = *self.pull_page_three_status.lock().unwrap();
        #[cfg(not(test))]
        let page_three_status: Option<u16> = None;
        let (rows, next) = match (state, page, scene) {
            // A page with no pull requests at all proves a real empty result.
            (_, _, Scene::NoPulls) => (vec![], None),
            // The second page fails once so the tab can retry without losing page one.
            (Some("open"), Some("2"), Scene::PullPageFailure)
                if self.take_armed(ArmedFailure::PullPage) =>
            {
                return json_response(503, "{}");
            }
            (Some("open"), Some("1"), _) => (
                vec![
                    pulled(12, "open", false, None),
                    pulled(11, "open", true, None),
                ],
                Some(2),
            ),
            (Some("open"), Some("2"), _) => (
                vec![pulled(10, "open", false, None)],
                page_three_status.map(|_| 3),
            ),
            (Some("open"), Some("3"), _) => match page_three_status {
                Some(200) => (vec![pulled(6, "open", false, None)], None),
                Some(status) => return json_response(status, "{}"),
                None => return self.mismatch(url),
            },
            (Some("closed"), Some("1"), _) => (
                vec![
                    pulled(9, "closed", false, Some("2026-10-30T12:00:00Z")),
                    pulled(8, "closed", false, None),
                    pulled(7, "closed", true, None),
                ],
                None,
            ),
            _ => return self.mismatch(url),
        };
        #[cfg(test)]
        if page == Some("2")
            && let Some(status) = *self.pull_page_two_status.lock().unwrap()
        {
            return json_response(status, "{}");
        }
        let mut response = json_response(200, &serde_json::json!(rows).to_string());
        #[cfg(test)]
        if page == Some("2") && *self.pull_page_two_no_store.lock().unwrap() {
            response
                .headers
                .push(("cache-control".into(), "no-store".into()));
        }
        if let Some(next) = next {
            // The real continuation is rewritten to the repository id and keeps only
            // `state`/`per_page`/`page`; the client must rebuild the rest itself.
            let repository_id = 42;
            #[cfg(test)]
            let repository_id = if page == Some("1") && *self.pull_page_one_bad_link.lock().unwrap()
            {
                43
            } else {
                repository_id
            };
            response.headers.push((
                "link".into(),
                format!(
                    "<https://api.github.com/repositories/{repository_id}/pulls?state=open&per_page=30&page={next}>; rel=\"next\""
                ),
            ));
        }
        response
    }

    fn answer_star(
        &self,
        request: &HttpRequest,
        scene: Scene,
    ) -> Result<HttpResponse, TransportError> {
        let account = self.identity.lock().unwrap().0;
        self.star_methods
            .lock()
            .unwrap()
            .push((account, request.method));
        let initially_starred = scene == Scene::StarStarred;
        let starred = *self
            .starred
            .lock()
            .unwrap()
            .entry(account)
            .or_insert(initially_starred);
        if request.method == crate::network::transport::HttpMethod::Get {
            if scene == Scene::StarTimeoutUnknown && *self.star_writes.lock().unwrap() > 0 {
                return Err(TransportError::Timeout { seconds: 1 });
            }
            return Ok(json_response(if starred { 204 } else { 404 }, ""));
        }
        let desired = match request.method {
            crate::network::transport::HttpMethod::Put => true,
            crate::network::transport::HttpMethod::Delete => false,
            _ => return Ok(self.mismatch(&request.url)),
        };
        *self.star_writes.lock().unwrap() += 1;
        if scene == Scene::StarRejected {
            return Ok(json_response(
                403,
                &serde_json::json!({"message":"Synthetic Starring permission denied"}).to_string(),
            ));
        }
        let first_write = *self.star_writes.lock().unwrap() == 1;
        let timeout = first_write
            && matches!(
                scene,
                Scene::StarTimeoutApplied
                    | Scene::StarTimeoutNotApplied
                    | Scene::StarTimeoutUnknown
            );
        let applied = !matches!(
            scene,
            Scene::StarTimeoutNotApplied | Scene::StarTimeoutUnknown
        );
        if applied {
            self.starred.lock().unwrap().insert(account, desired);
            let count = self
                .star_counts
                .lock()
                .unwrap()
                .get(&account)
                .copied()
                .unwrap_or(128);
            let count = match (starred, desired) {
                (false, true) => count.saturating_add(1),
                (true, false) => count.saturating_sub(1),
                _ => count,
            };
            self.star_counts.lock().unwrap().insert(account, count);
        }
        if timeout {
            return Err(TransportError::Timeout { seconds: 1 });
        }
        Ok(json_response(204, ""))
    }

    fn details_body(&self, scene: Scene) -> serde_json::Value {
        let account = self.identity.lock().unwrap().0;
        let mut body = details_body(scene);
        if let Some(id) = *self.replacement_id.lock().unwrap() {
            body["id"] = serde_json::json!(id);
        }
        body["stargazers_count"] = serde_json::json!(
            self.star_counts
                .lock()
                .unwrap()
                .get(&account)
                .copied()
                .unwrap_or(128)
        );
        body
    }

    fn branches(&self, scene: Scene, url: &str) -> HttpResponse {
        if scene == Scene::NoBranches {
            return json_response(200, "[]");
        }
        if scene == Scene::BranchesFailure && self.take_armed(ArmedFailure::Branches) {
            return json_response(500, "{}");
        }
        let names: Vec<&str> = BRANCHES
            .iter()
            .copied()
            .chain((scene == Scene::OverviewLong).then_some(
                "feature/a-very-long-branch-name-for-narrow-window-and-tooltip-acceptance",
            ))
            .collect();
        let value = serde_json::Value::Array(
            names
                .iter()
                .map(|name| {
                    let sha = commit_of(name);
                    serde_json::json!({
                        "name": name,
                        "commit": { "sha": sha },
                        "protected": *name == "main",
                    })
                })
                .collect(),
        );
        let _ = url;
        json_response(200, &value.to_string())
    }

    fn commit(&self, scene: Scene, reference: &str, url: &str) -> HttpResponse {
        if scene == Scene::EmptyRepository {
            return json_response(
                409,
                &serde_json::json!({"message": "Git Repository is empty."}).to_string(),
            );
        }
        // The revision endpoint encodes a ref that contains a slash, so the
        // fixture accepts both the raw and the percent-encoded spelling of the
        // two branches it publishes.
        let decoded = reference.replace("%2F", "/").replace("%2f", "/");
        let name = match decoded.as_str() {
            "main" => "main",
            "feature/docs-polish" => "feature/docs-polish",
            "feature/a-very-long-branch-name-for-narrow-window-and-tooltip-acceptance" => {
                "feature/docs-polish"
            }
            _ => return self.mismatch(url),
        };
        let sha = commit_of(name);
        let tree = tree_of(name);
        json_response(
            200,
            &serde_json::json!({
                "sha": sha,
                "commit": {
                    "message": if name == "main" { "Maintain ledger\n\nWrite up the balance rules." } else { "Polish the documentation" },
                    "tree": { "sha": tree },
                    "author": { "name": OWNER, "email": null, "date": "2026-10-20T10:00:00Z" },
                    "committer": { "name": OWNER, "email": null, "date": "2026-10-20T10:00:00Z" },
                }
            })
            .to_string(),
        )
    }

    fn tree(&self, scene: Scene, sha: &str, url: &str) -> HttpResponse {
        if scene == Scene::RootFailure && sha == MAIN_TREE && self.take_armed(ArmedFailure::Root) {
            return json_response(500, "{}");
        }
        if scene == Scene::DirectoryFailure
            && sha == DOCS_TREE
            && self.take_armed(ArmedFailure::Directory)
        {
            // A scripted, one-shot failure so a single bounded retry recovers.
            return json_response(
                500,
                &serde_json::json!({"message": "scripted directory failure"}).to_string(),
            );
        }
        // A proven missing README needs a complete, readable, empty root tree;
        // that is exactly what this scene serves.
        let entries = match sha {
            MAIN_TREE => root_entries(scene, false),
            FEATURE_TREE => root_entries(scene, true),
            FEATURE_DOCS_TREE => vec![
                entry("guides", DOCS_GUIDES_TREE, EntryKind::Directory, None),
                entry(
                    "guide.md",
                    FEATURE_GUIDE_BLOB,
                    EntryKind::Blob,
                    Some(FEATURE_GUIDE_TEXT.len() as u64),
                ),
            ],
            DOCS_TREE if scene == Scene::ReadmeInDocs => vec![
                entry(
                    "README.md",
                    README_BLOB,
                    EntryKind::Blob,
                    Some(README_TEXT.len() as u64),
                ),
                entry(
                    "guide.md",
                    GUIDE_BLOB,
                    EntryKind::Blob,
                    Some(GUIDE_TEXT.len() as u64),
                ),
            ],
            DOCS_TREE => vec![
                entry("guides", DOCS_GUIDES_TREE, EntryKind::Directory, None),
                entry(
                    "guide.md",
                    guide_blob_of(self.scene()),
                    EntryKind::Blob,
                    Some(guide_text(self.scene()).len() as u64),
                ),
            ],
            DOCS_GUIDES_TREE => vec![entry(
                "nested",
                "a000000000000000000000000000000000000012",
                EntryKind::Directory,
                None,
            )],
            "a000000000000000000000000000000000000012" => vec![entry(
                "deep-note.md",
                NESTED_BLOB,
                EntryKind::Blob,
                Some(NESTED_TEXT.len() as u64),
            )],
            "a000000000000000000000000000000000000030" => vec![
                entry(
                    "logo.bin",
                    BINARY_BLOB,
                    EntryKind::Blob,
                    Some(BINARY_BYTES.len() as u64),
                ),
                entry("empty.txt", EMPTY_BLOB, EntryKind::Blob, Some(0)),
                entry(
                    "empty-folder",
                    "a000000000000000000000000000000000000050",
                    EntryKind::Directory,
                    None,
                ),
                entry(
                    "很长的文件名-中文路径和目录缩进-完整路径可以通过提示查看.txt",
                    NESTED_BLOB,
                    EntryKind::Blob,
                    Some(NESTED_TEXT.len() as u64),
                ),
                entry(
                    "huge.log",
                    HUGE_BLOB,
                    EntryKind::Blob,
                    Some(3 * 1024 * 1024),
                ),
            ],
            SRC_TREE => vec![entry(
                "main.rs",
                MAIN_RS_BLOB,
                EntryKind::Blob,
                Some(MAIN_RS_TEXT.len() as u64),
            )],
            "a000000000000000000000000000000000000050" => Vec::new(),
            FEATURE_SRC_TREE => vec![
                entry(
                    "main.rs",
                    MAIN_RS_BLOB,
                    EntryKind::Blob,
                    Some(MAIN_RS_TEXT.len() as u64),
                ),
                entry(
                    "feature_note.rs",
                    FEATURE_ONLY_BLOB,
                    EntryKind::Blob,
                    Some(FEATURE_NOTE_TEXT.len() as u64),
                ),
            ],
            _ => return self.mismatch(url),
        };
        // `truncated` is only ever `true` in the scene that demonstrates it; every
        // other scene is a complete listing.
        let truncated = scene == Scene::TruncatedTree;
        let body = serde_json::json!({
            "sha": sha,
            "truncated": truncated,
            // `truncated: true` must never be read as a complete directory.
            "tree": entries,
        });
        json_response(200, &body.to_string())
    }

    fn blob(&self, scene: Scene, sha: &str, url: &str) -> HttpResponse {
        if scene == Scene::FileFailure && sha == MAIN_RS_BLOB && self.take_armed(ArmedFailure::File)
        {
            return json_response(
                500,
                &serde_json::json!({"message": "scripted file failure"}).to_string(),
            );
        }
        let bytes: Vec<u8> = match sha {
            README_BLOB => fixture_readme(scene, true).into_bytes(),
            FEATURE_README_BLOB => fixture_readme(scene, false).into_bytes(),
            FEATURE_ONLY_BLOB => FEATURE_NOTE_TEXT.as_bytes().to_vec(),
            GUIDE_BLOB => GUIDE_TEXT.as_bytes().to_vec(),
            FEATURE_GUIDE_BLOB => FEATURE_GUIDE_TEXT.as_bytes().to_vec(),
            NESTED_BLOB => NESTED_TEXT.as_bytes().to_vec(),
            MAIN_RS_BLOB => MAIN_RS_TEXT.as_bytes().to_vec(),
            BINARY_BLOB => BINARY_BYTES.to_vec(),
            EMPTY_BLOB => Vec::new(),
            HUGE_BLOB => huge_body(),
            _ => return self.mismatch(url),
        };
        // The fixture reports the same size it sends and the SHA the caller asked
        // for, so the real blob validation path is exercised, not bypassed.
        json_response(
            200,
            &serde_json::json!({
                "sha": sha,
                "encoding": "base64",
                "size": bytes.len(),
                "content": base64_encode(&bytes),
            })
            .to_string(),
        )
    }

    fn readme(&self, scene: Scene, query: Option<&str>, url: &str) -> HttpResponse {
        let reference = query
            .and_then(|query| query.split('&').find_map(|pair| pair.strip_prefix("ref=")))
            .unwrap_or_default();
        let commit = match reference {
            MAIN_COMMIT => "main",
            FEATURE_COMMIT => "feature/docs-polish",
            _ => return self.mismatch(url),
        };
        let main_branch = commit == "main";
        match scene {
            Scene::ReadmeUncertain | Scene::NoReadme => json_response(
                404,
                &serde_json::json!({"message": "Not Found"}).to_string(),
            ),
            _ => json_response(
                200,
                &serde_json::json!({
                    "type": "file",
                    "path": if scene == Scene::ReadmeInDocs { "docs/README.md" } else { "README.md" },
                    "sha": readme_blob_of(!main_branch),
                    "size": fixture_readme(scene,main_branch).len(),
                    "encoding": "base64",
                })
                .to_string(),
            ),
        }
    }

    fn extras(&self, resource: &str, query: Option<&str>, scene: Scene, url: &str) -> HttpResponse {
        let query: BTreeMap<_, _> = query
            .unwrap_or_default()
            .split('&')
            .filter_map(|part| part.split_once('='))
            .collect();
        let list = matches!(resource, "/releases" | "/contributors");
        let browser = resource == "/releases" && query.get("per_page") == Some(&"10");
        let continuation = browser && query.get("page") == Some(&"2");
        if (list && !browser && query.get("per_page") != Some(&"100"))
            || (resource == "/contributors" && query.get("anon") != Some(&"true"))
            || (!list && !query.is_empty())
        {
            return self.mismatch(url);
        }
        if resource == "/releases" && self.take_armed(ArmedFailure::ReleasesPage) {
            return json_response(503, "{}");
        }
        if matches!(resource, "/releases/latest" | "/releases/501")
            && self.take_armed(ArmedFailure::ReleasesDetail)
        {
            return json_response(503, "{}");
        }
        let mut release = serde_json::json!({
            "id": 501, "tag_name": if scene == Scene::OverviewLong { "v1.0.0-ledger-preview-with-a-long-version-label" } else { "v1.0.0" },
            "name":"Ledger 1.0", "body":if scene == Scene::OverviewLong { "# Ledger release\n\n".to_string() + &"A paragraph about the updated ledger.\n\n".repeat(45) } else { "# Ledger release\n\n**Updated** the ledger.".to_string() }, "draft":false, "prerelease":false,
            "assets":[
                {"id":801,"name":"ledger.zip","state":"uploaded","size":61_464_560,"digest":"sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef","download_count":7,"created_at":"2026-11-29T08:56:09Z","updated_at":"2026-11-29T08:56:14Z","browser_download_url":format!("https://github.com/{OWNER}/{NAME}/releases/download/v1.0.0/ledger.zip")},
                {"id":802,"name":"unavailable.txt","state":"uploaded","size":12,"browser_download_url":"file:///private.txt"},
                {"id":803,"name":"legacy-ledger-export.tar.gz","browser_download_url":format!("https://github.com/{OWNER}/{NAME}/releases/download/v1.0.0/ledger-transaction-export.tar.gz")},
                {"id":804,"name":"ledger-transaction-export-with-a-compatibility-bundle-for-older-installations-and-testing.tar.gz","state":"uploaded","size":1_610_612_736,"download_count":27,"created_at":"2026-11-29T08:55:09Z","digest":"sha256:abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789","browser_download_url":format!("https://github.com/{OWNER}/{NAME}/releases/download/v1.0.0/compatibility-bundle.tar.gz")}
            ],
            "zipball_url":format!("https://api.github.com/repos/{OWNER}/{NAME}/zipball/v1.0.0"),
            "tarball_url":format!("https://api.github.com/repos/{OWNER}/{NAME}/tarball/v1.0.0"),
            "html_url":format!("https://github.com/{OWNER}/{NAME}/releases/tag/v1.0.0"),
            "created_at":"2026-10-20T10:00:00Z", "published_at":"2026-10-20T10:00:00Z"
        });
        if scene == Scene::OverviewLong {
            release["assets"].as_array_mut().unwrap().extend((805..840).map(|id| serde_json::json!({
                "id": id, "name": format!("ledger-{id}.zip"), "size": 4096, "state": "uploaded",
                "browser_download_url": format!("https://github.com/{OWNER}/{NAME}/releases/download/v1.0.0/ledger-{id}.zip")
            })));
        }
        let body = match resource {
            "/releases/latest" if matches!(scene, Scene::LatestUnavailable | Scene::OverviewZero) => return json_response(404,"{}"),
            "/releases/latest" | "/releases/501" => release,
            "/releases" if scene == Scene::OverviewZero => serde_json::json!([]),
            "/releases" if browser && continuation => serde_json::json!([
                {"id":511,"tag_name":"v0.511","draft":false,"prerelease":false},
                {"id":601,"tag_name":"v0.9-preview","name":"Preview","body":null,"draft":false,"prerelease":true,"published_at":"2026-10-10T10:00:00Z"},
                {"id":602,"tag_name":"v2.0-draft","name":null,"draft":true,"prerelease":false,"published_at":null}
            ]),
            "/releases" if browser && scene == Scene::LatestUnavailable => serde_json::json!([
                {"id":502,"tag_name":"v0.8","draft":false,"prerelease":false},
                {"id":601,"tag_name":"v0.9-preview","name":"Preview","draft":false,"prerelease":true},
                {"id":602,"tag_name":"v2.0-draft","draft":true,"prerelease":false}
            ]),
            "/releases" if browser && scene == Scene::OverviewPartial => serde_json::json!([
                {"id":601,"tag_name":"v0.9-preview","name":"Preview","body":null,"draft":false,"prerelease":true,"published_at":"2026-10-10T10:00:00Z"}
            ]),
            "/releases" if browser && scene == Scene::OverviewLong => {
                let first = serde_json::json!({
                    "id":510,"tag_name":"v0.510","draft":false,"prerelease":false,
                    "assets":[{"id":910,"name":"ledger-archive.zip","size":512,"state":"uploaded",
                        "browser_download_url":format!("https://github.com/{OWNER}/{NAME}/releases/download/v0.510/ledger-archive.zip")}]
                });
                let older = (511..519).map(|id| serde_json::json!({"id":id,"tag_name":format!("v0.{id}"),"draft":false,"prerelease":false}));
                serde_json::Value::Array([first, release].into_iter().chain(older).collect())
            }
            "/releases" => serde_json::json!([release]),
            "/contributors" => serde_json::Value::Array((0..if scene == Scene::OverviewZero {0} else if scene == Scene::OverviewLong {35} else {4})
                .map(|index|serde_json::json!({"id":100+index,"login":format!("ledger-{index}"),"contributions":10+index,
                    "html_url":format!("https://github.com/ledger-{index}")})).collect()),
            "/languages" if scene == Scene::OverviewError && self.take_armed(ArmedFailure::Languages) => return json_response(500,"{}"),
            "/languages" if scene == Scene::OverviewZero => serde_json::json!({}),
            "/languages" if scene == Scene::OverviewLong => serde_json::json!({"Rust":75000,"TypeScript":15000,"A language with a very long display name":9000,"C":1000}),
            "/languages" => serde_json::json!({"Rust":92000,"Shell":6000,"Python":2000}),
            _ => return self.mismatch(url),
        };
        let mut response = json_response(200, &body.to_string());
        if browser && !continuation && matches!(scene, Scene::Normal | Scene::OverviewLong) {
            response.headers.push(("link".into(), "<https://api.github.com/repositories/42/releases?per_page=10&page=2>; rel=\"next\"".into()));
        }
        if scene == Scene::OverviewPartial && list {
            response.headers.push((
                "x-github-sso".into(),
                "partial-results; organizations=1234".into(),
            ));
        }
        response
    }

    /// Consumes one armed failure. Returns true when the failure should fire.
    fn take_armed(&self, failure: ArmedFailure) -> bool {
        let mut armed = self.armed.lock().unwrap();
        if *armed == Some(failure) {
            *armed = None;
            true
        } else {
            false
        }
    }
}

fn armed_for(scene: Scene) -> Option<ArmedFailure> {
    match scene {
        Scene::DirectoryFailure => Some(ArmedFailure::Directory),
        Scene::BranchesFailure => Some(ArmedFailure::Branches),
        Scene::RootFailure => Some(ArmedFailure::Root),
        Scene::OverviewError => Some(ArmedFailure::Languages),
        Scene::ReleasesFailure => Some(ArmedFailure::ReleasesSummary),
        Scene::FileFailure => Some(ArmedFailure::File),
        Scene::StarSummaryFailure => Some(ArmedFailure::StarSummary),
        Scene::PullPageFailure => Some(ArmedFailure::PullPage),
        Scene::CommitPageFailure => Some(ArmedFailure::CommitPage),
        Scene::IssuePageFailure | Scene::NumberedIssueJumpFailure => Some(ArmedFailure::IssuePage),
        _ => None,
    }
}

impl Transport for FixtureTransport {
    fn execute_bytes_bounded<'a>(
        &'a self,
        request: HttpRequest,
        cancel: CancellationToken,
        max_body_bytes: usize,
    ) -> Pin<Box<dyn Future<Output = Result<HttpBytesResponse, TransportError>> + Send + 'a>> {
        Box::pin(async move {
            if cancel.is_cancelled() {
                return Err(TransportError::Cancelled);
            }
            self.record(&request.url);
            let color = match (anonymous(&request), request.url.as_str()) {
                (true, "https://avatars.githubusercontent.com/u/330458045?s=40&v=4") => {
                    [30, 138, 78, 255]
                }
                (true, "https://avatars.githubusercontent.com/u/230757888?s=40&v=4") => {
                    [25, 88, 146, 255]
                }
                (true, "https://avatars.githubusercontent.com/u/3") => [193, 104, 60, 255],
                (true, "https://avatars.githubusercontent.com/u/4") => [124, 84, 156, 255],
                (true, "https://avatars.githubusercontent.com/u/5") => [160, 132, 50, 255],
                _ => {
                    let response = self.mismatch(&request.url);
                    return Ok(HttpBytesResponse {
                        status: response.status,
                        headers: response.headers,
                        body: response.body.into_bytes(),
                    });
                }
            };
            let mut bytes = std::io::Cursor::new(Vec::new());
            image::RgbaImage::from_pixel(12, 12, image::Rgba(color))
                .write_to(&mut bytes, image::ImageFormat::Png)
                .expect("fixture PNG");
            let body = bytes.into_inner();
            if body.len() > max_body_bytes {
                return Err(TransportError::ResponseTooLarge {
                    limit: max_body_bytes,
                });
            }
            Ok(HttpBytesResponse {
                status: 200,
                headers: Vec::new(),
                body,
            })
        })
    }

    fn execute<'a>(
        &'a self,
        request: HttpRequest,
        cancel: CancellationToken,
    ) -> Pin<Box<dyn Future<Output = Result<HttpResponse, TransportError>> + Send + 'a>> {
        Box::pin(async move {
            if cancel.is_cancelled() {
                return Err(TransportError::Cancelled);
            }
            if self.scene() == Scene::OverviewLoading
                && [
                    "/releases",
                    "/releases/latest",
                    "/contributors",
                    "/languages",
                ]
                .iter()
                .any(|end| split_url(&request.url).is_some_and(|(path, _)| path.ends_with(end)))
            {
                tokio::select! {
                    biased;
                    _ = cancel.clone().cancelled() => return Err(TransportError::Cancelled),
                    _ = tokio::time::sleep(std::time::Duration::from_secs(2)) => {}
                }
            }
            if self.scene() == Scene::Delayed {
                tokio::select! {
                    biased;
                    _ = cancel.clone().cancelled() => return Err(TransportError::Cancelled),
                    _ = tokio::time::sleep(std::time::Duration::from_millis(250)) => {}
                }
            }
            #[cfg(test)]
            if request.url.contains("/pulls?")
                && let Some(page) = request
                    .url
                    .rsplit_once("&page=")
                    .and_then(|(_, page)| page.parse::<u32>().ok())
            {
                let hold = self
                    .pull_page_hold
                    .lock()
                    .unwrap()
                    .take_if(|(number, _)| *number == page);
                if let Some((_, hold)) = hold {
                    tokio::select! {
                        _ = cancel.clone().cancelled() => return Err(TransportError::Cancelled),
                        _ = hold => {}
                    }
                }
            }
            let response = self.answer(&request)?;
            #[cfg(test)]
            if response.status == 401 {
                let gate = self.list_refusal_gate.lock().unwrap().take();
                if let Some((entered, release)) = gate {
                    entered.send(()).unwrap();
                    // Hold this poll so cancellation cannot preempt delivery of the reply.
                    release
                        .recv_timeout(std::time::Duration::from_secs(5))
                        .unwrap();
                }
            }
            #[cfg(test)]
            {
                let hold = if matches!(
                    self.scene(),
                    Scene::IssuePageFailure | Scene::NumberedIssueJumpFailure
                ) && response.status == 503
                {
                    self.issue_retry_reply.lock().unwrap().take()
                } else {
                    self.take_issue_page_hold(&response)
                };
                if let Some(hold) = hold {
                    tokio::select! {
                        biased;
                        _ = cancel.cancelled() => return Err(TransportError::Cancelled),
                        _ = hold => {}
                    }
                }
            }
            Ok(response)
        })
    }

    fn execute_bounded<'a>(
        &'a self,
        request: HttpRequest,
        cancel: CancellationToken,
        max_body_bytes: usize,
    ) -> Pin<Box<dyn Future<Output = Result<HttpResponse, TransportError>> + Send + 'a>> {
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
}

fn numbered_issue_cursor(position: usize) -> String {
    format!("fixture:opaque:{}", position * 7 + 13)
}

/// One latest-release node in the metadata-only summary shape. The tag differs
/// per scene so layout stress is visible without any release body.
fn release_summary_node(scene: Scene) -> serde_json::Value {
    let tag = if scene == Scene::OverviewLong {
        "v1.0.0-ledger-preview-with-a-long-version-label"
    } else {
        "v1.0.0"
    };
    serde_json::json!({
        "databaseId": 501,
        "tagName": tag,
        "name": "Ledger 1.0",
        "url": format!("https://github.com/{OWNER}/{NAME}/releases/tag/{tag}"),
        "isDraft": false,
        "isPrerelease": false,
        "createdAt": "2026-10-20T10:00:00Z",
        "publishedAt": "2026-10-20T10:00:00Z"
    })
}

// ---------------------------------------------------------------- repository --

fn commit_of(branch: &str) -> &'static str {
    match branch {
        "feature/docs-polish" => FEATURE_COMMIT,
        _ => MAIN_COMMIT,
    }
}

fn tree_of(branch: &str) -> &'static str {
    match branch {
        "feature/docs-polish" => FEATURE_TREE,
        _ => MAIN_TREE,
    }
}

fn guide_blob_of(scene: Scene) -> &'static str {
    let _ = scene;
    GUIDE_BLOB
}

/// The README object id, which differs per branch because the file changed.
fn readme_blob_of(feature: bool) -> &'static str {
    match feature {
        true => FEATURE_README_BLOB,
        false => README_BLOB,
    }
}

/// The README body for the commit being browsed; the two branches differ.
fn fixture_readme(scene: Scene, main: bool) -> String {
    let ending = match scene {
        Scene::ReadmeParagraphEnd => {
            "Final paragraph: this is the last content.
"
        }
        Scene::ReadmeListEnd => {
            "- Final list item one
- Final list item two
"
        }
        Scene::ReadmeCodeEnd => {
            "```rust
fn final_block() { println!(\"最后一行\"); }
```
"
        }
        Scene::ReadmeTableEnd => {
            "| Final | Value |
| --- | --- |
| last row | 42 |
"
        }
        _ => return readme_text_for(main).to_string(),
    };
    let mut text = String::from(
        "# Long repository README

",
    );
    for i in 0..100 {
        text.push_str(&format!(
            "## Section {i}

A paragraph with 中文 and `inline code` and **bold**.

"
        ));
    }
    text.push_str(ending);
    text
}

fn readme_text_for(main_commit: bool) -> &'static str {
    match main_commit {
        true => README_TEXT,
        false => FEATURE_README_TEXT,
    }
}

fn guide_text(scene: Scene) -> &'static str {
    let _ = scene;
    GUIDE_TEXT
}

fn feature_note(scene: Scene) -> &'static str {
    let _ = scene;
    FEATURE_NOTE_TEXT
}

#[derive(Clone, Copy)]
enum EntryKind {
    Blob,
    Directory,
    Symlink,
    Submodule,
    Unknown,
}

fn entry(path: &str, sha: &str, kind: EntryKind, size: Option<u64>) -> serde_json::Value {
    let (git_type, mode) = match kind {
        EntryKind::Blob => ("blob", "100644"),
        EntryKind::Directory => ("tree", "040000"),
        EntryKind::Symlink => ("blob", "120000"),
        EntryKind::Submodule => ("commit", "160000"),
        EntryKind::Unknown => ("blob", "100664"),
    };
    let mut value = serde_json::json!({
        "path": path,
        "mode": mode,
        "type": git_type,
        "sha": sha,
    });
    if let Some(size) = size {
        value["size"] = serde_json::json!(size);
    }
    value
}

fn root_entries(scene: Scene, feature: bool) -> Vec<serde_json::Value> {
    if scene == Scene::LongTree {
        return long_tree_entries();
    }
    if scene == Scene::NoReadme {
        // Absence is only proven by an empty tree, so this scene really is empty.
        return Vec::new();
    }
    // A tree entry's `path` is one segment; nesting is expressed by trees, not
    // slashes. The branches differ in their `src` tree, not in the root.
    let src = if feature { FEATURE_SRC_TREE } else { SRC_TREE };
    let mut entries = vec![
        entry(
            "README.md",
            readme_blob_of(feature),
            EntryKind::Blob,
            Some(fixture_readme(scene, !feature).len() as u64),
        ),
        entry(
            "docs",
            if feature {
                FEATURE_DOCS_TREE
            } else {
                DOCS_TREE
            },
            EntryKind::Directory,
            None,
        ),
        entry("src", src, EntryKind::Directory, None),
        entry(
            "assets",
            "a000000000000000000000000000000000000030",
            EntryKind::Directory,
            None,
        ),
        // Known-but-not-text entries are honest rows in a complete listing.
        entry("link-to-readme", README_BLOB, EntryKind::Symlink, Some(9)),
        entry(
            "vendor",
            "a000000000000000000000000000000000000040",
            EntryKind::Submodule,
            Some(0),
        ),
    ];
    if scene == Scene::TruncatedTree {
        // An unknown Git type makes the whole listing partial, so it is only
        // present where that is the point of the scene.
        entries.push(entry(
            "odd-entry",
            "b000000000000000000000000000000000000009",
            EntryKind::Unknown,
            Some(12),
        ));
    }
    if scene == Scene::ReadmeInDocs {
        entries.retain(|entry| entry["path"] != "README.md");
    }
    entries
}

fn long_tree_entries() -> Vec<serde_json::Value> {
    (0..LONG_TREE_FILES)
        .map(|index| {
            entry(
                &format!("file-{index:04}.txt"),
                MAIN_RS_BLOB,
                EntryKind::Blob,
                Some(MAIN_RS_TEXT.len() as u64),
            )
        })
        .collect()
}

fn details_body(scene: Scene) -> serde_json::Value {
    let mut details = serde_json::json!({
        "id": 42,
        "name": NAME,
        "owner": { "id": 7, "login": OWNER },
        "description": "A tiny double-entry ledger, kept small enough to browse.",
        "visibility": "private",
        "private": true,
        "default_branch": "main",
        "fork": false,
        "archived": false,
        "stargazers_count": 128,
        "forks_count": 9,
        "open_issues_count": 4,
        "subscribers_count": 12,
        "size": 64,
        "html_url": "https://example.invalid/octo/ledger",
        "clone_url": "https://example.invalid/octo/ledger.git",
        "pushed_at": "2026-10-20T10:00:00Z"
    });
    if scene == Scene::OverviewLong {
        details["private"] = false.into();
        details["visibility"] = "public".into();
        details["homepage"] = "https://example.invalid/projects/ledger".into();
        details["topics"] = serde_json::json!([
            "accounting",
            "double-entry-bookkeeping",
            "journal-entries",
            "ledgers",
            "open-source-accounting",
            "personal-finance",
            "rust",
            "small-business-accounting",
        ]);
        details["license"] = serde_json::json!({"name": "GNU Affero General Public License v3.0", "spdx_id": "AGPL-3.0"});
    }
    if scene == Scene::OverviewNoDependents {
        details["private"] = false.into();
        details["visibility"] = "public".into();
        details["homepage"] = "https://example.invalid/projects/ledger".into();
        details["license"] = serde_json::json!({"name": "Other", "spdx_id": "NOASSERTION"});
    }
    if scene == Scene::LatestUnavailable {
        details["private"] = false.into();
        details["visibility"] = "public".into();
        details["topics"] = serde_json::json!(["rust"]);
    }
    if scene == Scene::OverviewError {
        details["homepage"] = "javascript:alert(1)".into();
        details["topics"] = serde_json::json!(["../ledger"]);
        details["license"] = serde_json::json!({"name": "MIT License"});
    }
    details
}

fn anonymous(request: &HttpRequest) -> bool {
    !request.headers.iter().any(|(name, _)| {
        ["Authorization", "Cookie", "Proxy-Authorization"]
            .iter()
            .any(|header| name.eq_ignore_ascii_case(header))
    })
}

// The header follows the public Dependents shape. The visible links and PNGs are deterministic
// fixture data, with a formatted repository total and a separate Packages count.
const DEPENDENTS_HTML: &str = r#"
<div id="dependents">
  <nav><a href="/octo/ledger/network/dependents" aria-current="page">Dependents</a></nav>
  <div role="status" class="table-list-header-toggle states flex-auto pl-0">
    <a class="btn-link selected" href="/octo/ledger/network/dependents?dependent_type=REPOSITORY">
      <svg aria-hidden="true"></svg>
      257,910
      Repositories
    </a>
    <a class="btn-link" href="/octo/ledger/network/dependents?dependent_type=PACKAGE">3,835 Packages</a>
  </div>
  <div data-test-id="dg-repo-pkg-dependent">
    <img class="avatar mr-2" src="https://avatars.githubusercontent.com/u/330458045?s=40&amp;v=4" alt="@cloverx-id">
    <a data-hovercard-type="organization" href="/cloverx-id">cloverx-id</a> /
    <a data-hovercard-type="repository" href="/cloverx-id/luminamoon">luminamoon</a>
  </div>
  <div data-test-id="dg-repo-pkg-dependent">
    <img class="avatar mr-2 avatar-user" src="https://avatars.githubusercontent.com/u/230757888?s=40&amp;v=4" alt="@fifacollection71-cell">
    <a data-hovercard-type="user" href="/fifacollection71-cell">fifacollection71-cell</a> /
    <a data-hovercard-type="repository" href="/fifacollection71-cell/rufy-linux">rufy-linux</a>
  </div>
  <div data-test-id="dg-repo-pkg-dependent">
    <img class="avatar" src="https://avatars.githubusercontent.com/u/3" alt="@fixture-third">
    <a data-hovercard-type="repository" href="/fixture-third/ledger-client">ledger-client</a>
  </div>
  <div data-test-id="dg-repo-pkg-dependent">
    <img class="avatar" src="https://avatars.githubusercontent.com/u/4" alt="@fixture-fourth">
    <a data-hovercard-type="repository" href="/fixture-fourth/ledger-client">ledger-client</a>
  </div>
  <div data-test-id="dg-repo-pkg-dependent">
    <img class="avatar" src="https://avatars.githubusercontent.com/u/5" alt="@fixture-fifth">
    <a data-hovercard-type="repository" href="/fixture-fifth/ledger-client">ledger-client</a>
  </div>
  <div data-test-id="dg-repo-pkg-dependent">
    <img class="avatar" src="https://avatars.githubusercontent.com/u/6" alt="@fixture-sixth">
    <a data-hovercard-type="repository" href="/fixture-sixth/ledger-client">ledger-client</a>
  </div>
</div>
"#;

const NO_DEPENDENTS_HTML: &str = r#"
<div id="dependents">
  <nav><a href="/octo/ledger/network/dependents" aria-current="page">Dependents</a></nav>
  <a class="btn-link selected" href="/octo/ledger/network/dependents?dependent_type=REPOSITORY">0 Repositories</a>
  <h2 class="blankslate-heading">We haven’t found any dependents for this repository yet.</h2>
</div>
"#;

fn huge_body() -> Vec<u8> {
    let mut bytes = Vec::with_capacity(3 * 1024 * 1024);
    while bytes.len() < 3 * 1024 * 1024 {
        bytes.extend_from_slice(
            b"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef\n",
        );
    }
    bytes
}

fn base64_encode(bytes: &[u8]) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

fn split_url(url: &str) -> Option<(&str, Option<&str>)> {
    let after_scheme = url.split_once("://").map(|(_, rest)| rest).unwrap_or(url);
    let path_start = after_scheme.find('/')?;
    let path_and_query = &after_scheme[path_start..];
    let (path, query) = match path_and_query.split_once('?') {
        Some((path, query)) => (path, Some(query)),
        None => (path_and_query, None),
    };
    Some((path, query))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(path: &str) -> HttpRequest {
        HttpRequest::get(format!("https://api.github.com{path}"))
    }

    #[test]
    fn the_same_resource_can_be_read_repeatedly_and_in_any_order() {
        let fixture = FixtureTransport::new(Scene::Normal);
        let document = request(&format!("{}/git/blobs/{README_BLOB}", locator_path()));
        let root = request(&format!("{}/git/trees/{MAIN_TREE}", locator_path()));
        for _ in 0..3 {
            assert_eq!(
                fixture.answer(&document).unwrap().status,
                200,
                "a blob stays readable"
            );
            assert_eq!(fixture.answer(&root).unwrap().status, 200);
        }
        assert!(fixture.mismatches().is_empty());
    }

    #[test]
    fn two_branches_resolve_to_different_commits_trees_and_bodies() {
        let fixture = FixtureTransport::new(Scene::Normal);
        let main = fixture
            .answer(&request(&format!("{}/commits/main", locator_path())))
            .unwrap();
        // The real client percent-encodes the slash inside a branch name.
        let feature = fixture
            .answer(&request(&format!(
                "{}/commits/feature%2Fdocs-polish",
                locator_path()
            )))
            .unwrap();
        assert_eq!(main.status, 200);
        assert_eq!(feature.status, 200, "the encoded branch name is accepted");
        let main_body: serde_json::Value = serde_json::from_str(&main.body).unwrap();
        let feature_body: serde_json::Value = serde_json::from_str(&feature.body).unwrap();
        assert_eq!(main_body["sha"], MAIN_COMMIT);
        assert_eq!(feature_body["sha"], FEATURE_COMMIT);
        assert_ne!(
            main_body["commit"]["tree"]["sha"], feature_body["commit"]["tree"]["sha"],
            "the two branches point at different root trees"
        );
    }

    #[test]
    fn the_readme_scenes_are_distinguishable_and_repeatable() {
        let fixture = FixtureTransport::new(Scene::NoReadme);
        let url = format!("{}/readme?ref={MAIN_COMMIT}", locator_path());
        assert_eq!(fixture.answer(&request(&url)).unwrap().status, 404);
        assert_eq!(fixture.answer(&request(&url)).unwrap().status, 404);
        fixture.set_scene(Scene::ReadmeUncertain);
        assert_eq!(fixture.answer(&request(&url)).unwrap().status, 404);
        fixture.set_scene(Scene::Normal);
        assert_eq!(fixture.answer(&request(&url)).unwrap().status, 200);
    }

    #[test]
    fn scripted_failures_fire_once_so_a_single_retry_recovers() {
        let fixture = FixtureTransport::new(Scene::DirectoryFailure);
        let tree = request(&format!("{}/git/trees/{DOCS_TREE}", locator_path()));
        assert_eq!(fixture.answer(&tree).unwrap().status, 500, "armed failure");
        let second = fixture.answer(&tree).unwrap();
        assert_eq!(second.status, 200, "the retry succeeds");
        let third = fixture.answer(&tree).unwrap();
        assert_eq!(third.status, 200, "and stays successful");
    }

    #[test]
    fn an_unmodelled_request_is_a_development_error_not_a_permission_result() {
        let fixture = FixtureTransport::new(Scene::Normal);
        let response = fixture
            .answer(&request(&format!("{}/tags", locator_path())))
            .unwrap();
        assert_eq!(response.status, 599);
        assert!(response.body.contains("does not model this request"));
        assert_eq!(fixture.mismatches().len(), 1);
    }

    #[test]
    fn the_long_tree_exposes_enough_rows_to_scroll() {
        let fixture = FixtureTransport::new(Scene::LongTree);
        let response = fixture
            .answer(&request(&format!(
                "{}/git/trees/{MAIN_TREE}",
                locator_path()
            )))
            .unwrap();
        let body: serde_json::Value = serde_json::from_str(&response.body).unwrap();
        assert_eq!(body["tree"].as_array().unwrap().len(), LONG_TREE_FILES);
    }
}
