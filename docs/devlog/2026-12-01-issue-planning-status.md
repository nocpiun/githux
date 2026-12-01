# 2026-12-01: Issue Planning Statuses (`issue-planning-status`)

## Summary

Implemented GitHub's planning statuses (`Backlog`, `Todo`, `In progress`, `In review`, `Done`, `Not planned`, `Duplicate`) for Repository Issues and Issue detail, following GitHub's official preview documentation (`about-issue-statuses`), REST/GraphQL planning-status schema, and owner reference screenshots 8–9.

## API & Schema Verification (Read-Only, No Live Mutations)

Verified against official GitHub Docs (`about-issue-statuses`, `searching-issues-and-pull-requests`), live GraphQL schema introspection, and unauthenticated public read-only responses on `opanel-mc/opanel` and `octocat/Hello-World` (no live issues were modified):

- REST `GET /repos/{owner}/{repo}/issues/{number}` returns optional `status: { id, name, category }` (`null`/omitted on older issues).
- REST `GET /repos/{owner}/{repo}/planning-statuses` returns the 7 repository statuses (`Backlog`, `Todo`, `In progress`, `In review`, `Done`, `Not planned`, `Duplicate`).
- GraphQL `Repository.planningStatuses`, `Issue.status`, `Issue.duplicateOf`, `Issue.viewerCanSetStatus`, `Issue.viewerCanClose`, `Issue.viewerCanReopen`, and `mutation setIssueStatus(input: SetIssueStatusInput!)` (with `issueId`, `statusId`, optional `duplicateIssueId`) provide authoritative read/write schema and permissions.
- GraphQL `search(type: ISSUE_ADVANCED, query: "repo:owner/name is:issue is:open (status:Todo OR status:\"In progress\" OR status:\"In review\") sort:created-desc")` returns the exact `Active` subset and `issueCount`.

## Changes

- **Domain (`src/domain/issue_detail.rs`)**: Added `PlanningStatusCategory`, `PlanningStatusKind`, `PlanningStatus`, `DuplicateIssueRef`, `parse_duplicate_target`, `IssueStatusCapabilities` (enforcing `viewerCanSetStatus` + `viewerCanClose` / `viewerCanReopen` rules), `IssueStatusMetadata`, and `IssueStatusUpdate`; extended `IssueDetail` with `status` and `duplicate_of`.
- **Shared visuals (`src/ui/work_item_visuals.rs`, `src/ui/work_item_row.rs`, `src/ui/work_item_chips.rs`, `src/app/pages/mod.rs`, `src/ui/tabs.rs`, `src/ui/palette.rs`, `src/ui/right_sidebar/render.rs`)**: Added custom GPUI `PathBuilder` circular progress ring glyphs (`1/4` Todo, `2/4` In progress, `3/4` In review) alongside Backlog dot, Done check, and Not planned/Duplicate slash; reused across repository rows, issue detail header, workspace tabs, command palette, and right sidebar.
- **Repository Issues (`src/github/repository_issues.rs`, `src/github/repository_issues/legacy.rs`, `src/data/page_cache/repository_issues.rs`, `src/ui/repository/issues/`, `src/bin_support/repository_fixture.rs`)**:
  - Added `IssueFilter::Active` (`Open` / `Active` / `Closed`) with icons, server-reported counts, and real filtering (`Todo`, `In progress`, `In review`).
  - Preserved backward-compatible offline replay for older GraphQL and legacy REST snapshots, old no-status issues, and partial `activeIssues` count failures on `Open`/`Closed`.
  - Added `repository_issues_first_page_keys` for targeted cache invalidation after confirmed status writes.
- **Issue Detail (`src/github/issue_detail/status.rs`, `src/github/issue_detail.rs`, `src/data/issue_detail.rs`, `src/ui/issue_detail/`)**:
  - Parsed REST `status` and added live GraphQL `IssueStatusMetadata`, `ResolveDuplicateIssue`, and `SetIssueStatus`.
  - Built an interactive status dropdown menu when `viewerCanSetStatus` is confirmed true (read-only otherwise, never restored from offline snapshots), with inline Duplicate target input, validation, target resolution, clickable `Duplicate of ...` link, pending spinner, safe error feedback, L019 write-intent generation guard, stale-account rejection, and cache invalidation of both Issue detail and Repository Issues caches.
- **Documentation**: Updated `docs/issue-detail.md` with the public planning-status behavior.

## Verification

- Offline/GPUI tests and clippy/fmt executed via `scripts/verify.mjs` (recorded below and in `.agents/task/delivery-state.json`).
- Note: Final visual acceptance in a native Windows window against real GitHub repositories is performed by the owner on `main` per task instructions; no live GitHub issues were modified during verification.
