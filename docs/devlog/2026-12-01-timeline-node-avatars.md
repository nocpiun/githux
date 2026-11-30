# Timeline Nodes, Bot Avatars, and Comment Body Padding

Date: 2026-12-01  
Branch: `fix/timeline-node-avatars`  
Scope: Shared Issue and PR detail timeline event nodes, rail interruptions, Bot portrait shape/backing, and comment body vertical padding.

## Summary of Changes

1. **Solid borderless event nodes with rail interruption (`src/ui/detail_timeline.rs`)**:
   - Event circles now paint a solid, borderless `colors.hover` fill (subtly distinct from `colors.surface` in both Geek Neutral dark and Ely light themes).
   - The vertical rail interrupts by `EVENT_RAIL_GAP` (`2.0px`) immediately above and below each event circle while staying flush against the top separator, preserving single-event and empty-timeline behavior, dense event rhythm (`32px` pitch), and existing hit areas.
2. **Bot portrait identity, rounded-square silhouette, and neutral backing (`src/domain/issue_detail.rs`, `src/domain/pr_conversation.rs`, `src/github/issue_detail.rs`, `src/github/issue_detail/commit_authors.rs`, `src/github/pr_conversation.rs`, `src/ui/avatar.rs`, `src/app/pages/mod.rs`, `src/ui/detail_timeline.rs`, `src/ui/detail_timeline/commit.rs`, `src/ui/issue_detail/render.rs`, `src/app/pages/pull_request.rs`)**:
   - Added optional `is_bot` classification to `IssueAuthor` and `author_is_bot` to `ConversationReading`, populated from REST `user.type` (`"Bot"`) and GraphQL `Actor.__typename` (`"Bot"`), with a legacy `[bot]` suffix fallback for older cached snapshots.
   - Added `AvatarShape` (`Circle` vs `RoundedSquare`) to `AvatarView` and `PageAvatars::element_with_shape`, applying matching corner radii to both the outer frame and inner `Image` node (per L011).
   - Replaced the hashed chart tint under loaded images and bot fallbacks with an opaque achromatic neutral backing (`colors.active` in dark, `colors.hover` in light), removing the tinted circle behind transparent bot logos such as `chatgpt-codex-connector[bot]` while preserving contrast in both themes and keeping human avatars circular.
3. **Comment body vertical padding (`src/ui/work_item_chips.rs`)**:
   - Incremented vertical padding inside bordered comment bodies from `12px` (`py_3`) to `16px` (`COMMENT_BODY_VERTICAL_PADDING`), matching horizontal `px_4` across Issue and PR detail including one-line comments, while preserving metadata placement, flush description alignment, and the `920px` reading column.

## Verification

- Updated `assert_timeline_geometry` in `src/app/pages/reading_detail_tests.rs` to assert separator attachment, exact `2.0px` top/bottom rail gaps around every event circle, single-event termination, and consecutive-event rhythm.
- Added `timeline_nodes_bot_avatars_and_comment_padding_across_themes` in `src/app/pages/reading_detail_tests.rs` covering dark and light themes on both `Route::Issue` and `Route::PullRequest`, inspecting `window.painted_quads()` for borderless event circles, bot rounded squares with neutral backing (loaded transparent PNG and fallback), human circles, and measured one-line comment vertical padding.
- Added unit tests for REST `user.type == "Bot"`, GraphQL `Actor.__typename == "Bot"`, legacy `[bot]` fallback, and `image_backing` neutrality/contrast in both themes.
- Local Cargo verification and CI/Codex review results are recorded once the latest head checks complete.
