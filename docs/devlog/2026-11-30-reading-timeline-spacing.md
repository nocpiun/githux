# 2026-11-30: Issue and PR reading alignment, comment hierarchy, and timeline rail

## Summary

Polished the shared Issue detail and PR Conversation reading layout and integrated with `main` (`c9f1f4c`, commit identity renderer):

- **Flush description alignment**: Added `MarkdownLayout::FlushFlow` in `src/ui/reader/mod.rs` and `src/ui/reader/markdown/document.rs` (omitting reader-owned outer horizontal/vertical insets while preserving `Flow` for Profile README) and removed extra wrapper padding in `render_description` (`src/ui/work_item_chips.rs`). Actual painted Markdown blocks and empty descriptions now start at the exact same `x` as the Issue and PR headers.
- **Comment hierarchy**: Enlarged comment avatars to `AvatarSize::Md` (`32px`) and comment author links to `TextSize::Sm` + `FontWeight::SEMIBOLD` in `src/ui/detail_timeline.rs`. Moved comment metadata (author, action, timestamp, association badge) out of the bordered card so borderless metadata sits above the rounded, bordered Markdown body card (`render_comment_card` in `src/ui/work_item_chips.rs`).
- **Moderately denser timeline & continuous rail**: Compacted ordinary event rows (`24px` node height + `8px` row gap vs previous `32px + 12px`). Lifted `detail-timeline-separator` to full viewport width on both `IssueDetailView` and `ConversationView` while preserving centered ~920px reading columns and outer page gutters. Attached the vertical timeline rail continuously to the bottom of the extended separator above the first node, including single-event timelines, while omitting the rail when activity is empty.
- **Commit-identity integration**: Rebased onto `origin/main` (`c9f1f4c`) preserving `src/ui/detail_timeline/commit.rs`, nonblocking commit author resolution, and commit tests alongside the spacing/layout updates.

## Verification

- Format & lint: `cargo fmt --all -- --check`, `cargo clippy --locked --all-targets -- -D warnings` (via `scripts/verify.mjs`).
- Targeted reading & timeline regressions: `cargo test --locked --bin githux reading_detail_tests -- --test-threads=1` covering actual painted Markdown block `x` alignment with headers, enlarged comment avatar and author roles, borderless header above bordered body, tighter ordinary event pitch, single-event rail attachment on both routes, empty-timeline rail omission, narrow/wide viewports, Dark/Light themes, and verified commit identity rows.
- Native synthetic preview: Built and captured `examples/issue_detail.rs` (Issue `#42` and PR `#5` with `--pr`) before and after under the composed `origin/main` tree on Windows. Final integrated visual acceptance remains with the owner.
