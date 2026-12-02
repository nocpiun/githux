# Repository commit history redesign

Date: 2026-12-02
Branch: `feat/commit-history-redesign`

## Old problems vs. redesigned hierarchy

| Dimension | Previous implementation | Redesigned implementation |
| --- | --- | --- |
| Navigation & branch context | Two stacked rows: a floating `Back to repository` ghost button above an oversized `Commits` title and unstyled muted branch text | Single compact bordered header aligned with the reading column: `< Repository` (or `< Commits` in detail), vertical divider, `Commits`, confirmed total count badge, branch pill with `GitBranch` icon + truncation + full-branch tooltip, cached badge, and right-aligned Refresh / `Open on GitHub` |
| Reading measure & dividers | Edge-to-edge full-width rows with harsh full-width `border_b_1`; on wide monitors SHA drifted 1000+ px away from commit subjects | Bounded `DETAIL_COLUMN_MAX_WIDTH` (`920px`) centered column with contained rounded day-group cards, subtle inner hairlines, and reserved `LIST_BAR_LANE` (`8px`) scrollbar lane using shared `scroll::Bar` / `scroll::Motion` / `InsetListTarget` |
| Date scanning & pagination | Flat ungrouped list with `Previous / Page N / Next` footer that interrupted reading and reset scroll to `(0, 0)` on every page turn | Natural calendar-day grouping (`Commits on <date>`) with continuous scroll-to-bottom continuation and in-place `ListState::splice` append; page-2 commits on the same day merge seamlessly into page 1's last date group without duplicate headers or scroll jumps, and with no Previous/Next or Load more button |
| Commit rows & author identity | Subject wrapped in a `Button` with `.pl_2()` byline hack, plain text `"Octo · Nov 23, 2026"`, no avatars, no body/verification/merge hints | Native truncating 2-line row with explicit line heights, `···` extended-body hint, `Verified` outline badge, author avatars (`ui::avatar` circular users / rounded-square bots / tinted initials fallback, synced through `sync_repository_avatars` in Shell), relative time + exact UTC timestamp tooltip, and merge icon |
| Short SHA & keyboard actions | Plain non-interactive UI-font text floating at far right; no keyboard list navigation or SHA copy | Monospace short-SHA pill paired with `Copy` icon; click, Enter/Space on the button, or `c` / `Ctrl+C` on a keyboard-selected row copies the full 40-char SHA with in-place green `Check` confirmation (fixed width, no reflow) without opening commit detail; full `Up`/`Down`/`PageUp`/`PageDown`/`Home`/`End`/`Enter` keyboard navigation and `focus_visible` focus rings (L032) |
| Commit detail | Raw unstyled `overflow_y_scroll`, single undifferentiated message block, plain SHA text, non-interactive `Parents · ...` text | Unified scroll viewport, structured message card (subject, avatar + author + timestamp + `Verified`, hairline-separated monospace body rendered with `script_runs::styled_code` for mixed Latin/CJK), and metadata card with full SHA + `Copy SHA` button and interactive parent chips (jump to loaded parent or copy unloaded parent SHA); returning via `Back to commits` preserves list scroll offset |

## Key files changed

- `src/domain/repository_commits.rs`, `src/github/repository_commits.rs`: backwards-compatible (`#[serde(default)]`) optional GitHub user fields (`author_login`, `author_id`, `author_avatar_url`, `author_is_bot`), `verified` flag, committer date fallback, and `CommitEntry::{body, short_sha, display_author}` helpers.
- `src/ui/repository/history/mod.rs`: continuous page state (`pages`, `entries`, `items`), UTC calendar-day grouping with cross-page same-day merging, `ListState::splice` in-place append preserving scroll anchor, single in-flight continuation guard, soft page-1 revalidation retention without blocking page-2 offline reads, SHA clipboard copy with generation-guarded confirmation timer, and Shell avatar sync hooks.
- `src/ui/repository/history/view.rs`: redesigned compact header, virtualized grouped commit list with shared `ui::scroll` (`Motion`, `Bars`, `Bar`, `ContentInsets`, `InsetListTarget`), keyboard navigation & copy, inline continuation status/retry/offline footer, and structured commit detail view.
- `src/ui/repository/mod.rs`, `src/app/pages/mod.rs`, `src/bin_support/repository_modules.rs`: wire `render_history(window, cx)`, `history.cancel_interactions()` on suspend/drop, commit avatar sync in `sync_repository_avatars`, and `avatar` module in the standalone repository preview assembly.
- `src/bin_support/repository_fixture.rs`, `examples/repository.rs`: enriched `main` commit fixture (33 commits across 5 days, mixed Latin/CJK long title, bot/user/unlinked authors, verified & merge commits, cross-page same-day Nov 22 merge + Nov 21 root commit) and preview-only `GITHUX_REPO_PREVIEW_*` env options for reproducible native captures.
- `src/ui/repository/history/tests.rs`, `src/ui/repository/offline_tests.rs`: GPUI behavior, scroll continuation, cross-page same-day merge, keyboard copy/navigation, wide/narrow geometry, cancellation, L032 focus-ring, and offline missing-page regressions.

## Verification

### Automated checks (via `node scripts/verify.mjs`)
- `cargo fmt --all -- --check` — passed (run `6e2fc533`, running 47.0s, slot wait 0s).
- `cargo clippy --locked --all-targets -- -D warnings` — passed (run `f1c06a30`, running 32.5s, slot wait 139.7s; covers main bin, tests, and all examples).
- `cargo test --locked --bins --tests -- repository commit_history repository_commits app::pages` — **579 passed, 0 failed, 3 ignored** in 18.85s test execution (run `b2e4c688`, running 98.5s, slot wait 9.6s).
- `cargo build --locked` — passed (run `677c38e5`, running 88.2s, slot wait 17.2s).
- `cargo build --locked --example repository` — passed (run `0e028436`, running 26.7s, slot wait 0.2s).
- `git diff --check` — clean.

### Review follow-up
- Addressed Codex P2 finding on PR #191 (`PRRT_kwDOVN_Iuc6-rgMP`): `request_history` now allows revalidating a retained failed tail page (`page == pages.len()` matching the last loaded page's query) in addition to loading `pages.len() + 1`, with regression test `retrying_a_retained_cached_tail_page_starts_a_fresh_request`.

### Native Windows Ely window verification
Built `examples/repository.rs` (`cargo build --locked --example repository`) and captured DPI-aware `PrintWindow` screenshots (150% DPI) under `.agents/task/tmp/` (gitignored):
- **Wide Dark (`1240×820`, `1882×1286` px)**: pixel-aligned header (`< Repository | Commits 33 [main]` + Refresh) and bounded day-group cards (`Nov 25`, `Nov 24`, ...), circular/rounded-square avatars, `···` body hint, `Verified` badges, distinct mono short-SHA copy controls.
- **Real `WM_MOUSEWHEEL` scroll to Page 2 (`1240×820`)**: native Win32 wheel events scrolled smoothly through Page 1, triggered Page 2 automatically without jumping to top, merged the two Nov 22 page-2 commits seamlessly into the `Commits on Nov 22, 2026` card, and appended `Commits on Nov 21, 2026` (`Initialize ledger`).
- **Commit Detail (`1240×820`)**: structured message card with CJK + Latin monospace body (`中文说明`), metadata card with full 40-char SHA + `Copy SHA`, clickable parent chip (`8d4e79c`), and `Open on GitHub`.
- **Narrow Dark (`540×760`, `832×1196` px)**: single-line header, long mixed-script commit title truncated cleanly before `Verified` and `8d4e79c` copy pill, scrollbar contained in its right-hand 8px lane with zero overlap.
- **Wide Light (`1240×820`, `1882×1286` px)**: legible surface/card borders, hover fill, muted metadata, and semantic badges.

### Boundaries
- Interactive preview uses the deterministic local fixture (`octo/ledger`) and synthetic token; live GitHub PAT dogfooding and final visual sign-off happen on `main`.
- Existing Issues/PR numbered pagination (`work_list_pager`) and Releases browser are untouched.
