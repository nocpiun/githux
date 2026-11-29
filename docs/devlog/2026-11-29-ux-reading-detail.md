# 2026-11-29 · Unify Issue detail and PR Conversation reading layout

## Summary

Brought Issue detail (`IssueDetailView`) and PR Conversation (`ConversationView` + `PullRequestPage`) into one shared reading layout based on Issue's ~920px centered column, while preserving PR identity and shared tabs when viewing **Files changed** without editing `src/ui/pr_files` or eagerly fetching file pages.

### Key changes

- **Shared chips, links, and cards (`src/ui/work_item_chips.rs`)**:
  - Exposed reusable `StateChipSpec`, `issue_state_chip`, `pull_request_state_chip`, and `render_state_chip` distinguishing Issue Open, Closed · Completed, Closed · Not planned, Closed · Duplicate, and Unknown, plus PR Open, Draft, Merged, Closed, and Unknown with distinct icons, labels, aria labels, and semantic colors. Unrecognized states remain unknown.
  - Added theme-adapted GitHub label chips (`label_chip_colors`, `render_label_chip`) that parse 6-digit hex colors, preserve achromatic labels as neutral, and enforce WCAG AA (>= 4.5:1) contrast against the composited background in both light and dark themes.
  - Added `render_text_link` with `Role::Link`, `tab_index(0)`, focus ring, pointer click, and keyboard Enter/Space activation.
  - Unified Markdown description and comment cards (`render_markdown_card`, `render_comment_card`) so `ReaderView` in `MarkdownLayout::Flow` (which already applies `0.5rem` horizontal and `0.75rem` vertical padding) is wrapped in `px_2()` (`0.5rem`) instead of `p_4()`/`px_4().py_3()`, eliminating double padding and aligning comment headers (`px_4()`) with comment bodies.
- **PR Conversation data & backward-safe cache (`src/domain/pr_conversation.rs`, `src/github/pr_conversation.rs`)**:
  - Added `#[serde(other)] Unknown` to `State` and `#[serde(default)]` optional fields (`author_id`, `author_avatar_url`, `created_at`, `labels`, `comments_count`, `changed_files`, `additions`, `deletions`) to `ConversationReading` so legacy cached v1 snapshots continue to deserialize cleanly without fabricating missing values.
  - Extended the `PRConversation` GraphQL query to request `createdAt`, author `avatarUrl`/`databaseId`, `labels(first: 20)`, `comments { totalCount }`, `changedFiles`, `additions`, and `deletions`.
- **Pinned PR header, shared tabs & scrolling (`src/app/pages/pull_request.rs`, `src/ui/pr_conversation.rs`, `src/ui/pr_conversation/comments.rs`, `src/ui/mod.rs`)**:
  - Updated `PullRequestPage::new` mount API to receive Shell's `NavigationSink` and `PageAvatars`, routing repository, author, and external/relative Markdown links through Shell and using the account-scoped avatar pipeline.
  - Gave `ConversationView` its own `ScrollHandle` + `ui::scroll::Bar` viewport (removing the Shell `outer_scroll` special case in `src/ui/mod.rs`) so `PullRequestPage` pins the shared PR context/header and **Conversation** / **Files changed** tabs at the top while either subview scrolls.
  - PR title, state chip, repo link, `#number`, and shared tabs remain visible on **Files changed**; genuine changed-file counts and `+additions`/`-deletions` appear on the **Files changed** tab when available from the PR read without triggering `/pulls/{n}/files`.
  - Moved PR cached-failure feedback near the top of the header above body/comments, and removed Issue detail's duplicate normal-state in-page refresh button so both pages rely on Shell's tab-bar refresh while keeping an in-page spinner and single retry control on failure.

## Verification & boundaries

- Verified via `scripts/verify.mjs` with `cargo fmt --all -- --check`, `cargo clippy --locked --all-targets -- -D warnings`, and `cargo test --locked --bin githux -- --test-threads=1 reading_detail_tests work_item_chips pr_conversation issue_detail pr_files_integration`.
- Fixture and GPUI test-platform observations (`src/app/pages/reading_detail_tests.rs`, `src/ui/work_item_chips.rs`, `src/domain/pr_conversation.rs`, `src/github/pr_conversation.rs`):
  - Wide (1400×900) and narrow (760×700) viewports in both Dark and Light modes: Issue and PR bodies share the `<= 920px` centered column on wide viewports and fit without horizontal overflow on narrow viewports.
  - Comment header and body bounds match horizontally on both Issue and PR cards.
  - Long H2-headed PR scrolls smoothly while `pr-conversation-title` and `pr-tabs` stay pinned; switching to **Files changed** preserves PR title/state/tabs and lazily fetches `/pulls/5/files` once; returning to **Conversation** preserves scroll offset and comments without re-fetching.
  - Empty-body Draft PR renders aligned empty card and empty comments state; clicking PR repository and author links navigates to real `Route::Repository` and `Route::UserProfile` routes.
  - Offline cached PR refresh failure renders near the top above `pr-conversation-body`.
  - Unit tests verify WCAG AA (>= 4.5:1) label contrast across 14 GitHub hex colors in light and dark palettes, distinct state chips, unknown state preservation, and legacy v1 cache deserialization.
- **Limitations**: GPUI test-platform checks do not exercise native Windows DWM/font rasterization or signed-in live GitHub traffic; final visual acceptance on integrated `main` remains with the owner.

## Review & CI follow-up

- Restored `island-page` `.overflow_y_scroll()` / `.track_scroll(&scroll)` for non-PR routes (`!pull_request_route` instead of `outer_scroll`) after CI caught `ui::tests::repositories_and_profile_keep_separate_scroll_focus_and_selection` losing outer scroll on mounted signed-out Home.
- Replaced the unqualified `comments_loaded_count` fallback on the PR Conversation tab with `proven_complete_comments_count()` (and qualified the partial comments heading as `Comments (N loaded)` when no authoritative total is present) so legacy partial cached replays never advertise a loaded prefix as a total. Added `legacy_partial_cached_pr_omits_unqualified_count_badge_while_known_zero_shows_it` to verify both legacy partial omission and genuine known zero.
- Re-verified with `cargo fmt --all -- --check` (`ed9635ef-a2ba-4ab0-a52b-4162186eb7a7`), `cargo clippy --locked --all-targets -- -D warnings` (`5d80e015-1c3b-40e4-9066-9a453774c464`), and focused tests including `repositories_and_profile_keep_separate_scroll_focus_and_selection` (`e9d32c4e-f548-4879-83f9-9c3f9d3c7f29`, 36 passed).
