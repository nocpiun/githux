# 2026-12-01 · Workspace right sidebar

## Summary

Implemented and wired the right workspace sidebar into the production GPUI/Ely `Shell` based on [docs/right-sidebar.md](../right-sidebar.md) and [docs/design/right-sidebar-states.svg](../design/right-sidebar-states.svg):

- **Pure two-level workspace tree projection** (`src/workspace/tree.rs`):
  - Projects `Workspace::sessions()` with zero network I/O using the same real `TabId`, order, and close policy as the top tab strip.
  - Level 0 lists standalone pages (`Home`, `Profile`, `UserProfile`, `Settings`, `Notifications`, global `Issues`, global `PullRequests`) alongside `owner/repo` repository groups; distinct repos from the same owner are sibling groups (no owner or folder level).
  - Level 1 lists actual open `Issue` and `PullRequest` child tabs in top-strip relative order. File selection inside `RepositorySession` does not create a file tab or tree entry.
  - Groups are ordered by earliest member; clicking the chevron only collapses/expands, while clicking the repo name activates the real repository tab if present (group-only rows do not navigate).
- **Window-local layout, animation, sash, and active motion** (`src/ui/right_sidebar/`, `src/ui/geometry.rs`, `src/ui/sidebar_active.rs`):
  - Default closed at zero width with no divider, sash, or hidden hit/focus targets in the element tree.
  - Initial open width is `280` logical px (`180–420px` resizable), remembered per window and independent of the left sidebar.
  - Reversible `200ms` `ease_out_cubic` open/close animation and mirrored left-edge `8px` resize hit band with `140ms` round sash fade, honoring reduced motion.
  - Wide windows push content; narrow windows clamp width to protect `>= 540px` readable content width and switch to right-edge overlay with `Elevation::Floating` below `720px` island interior width (including the `880×560` minimum window with expanded left sidebar).
  - Reuses `Spring` from `src/ui/sidebar_active.rs` for the smooth active-row background while the `2px` left indicator jumps immediately on the frame the active tab changes.
  - Manual group collapse is scoped per account and survives subsequent renders; genuine active-tab changes auto-expand a collapsed parent group and scroll the active row into view once.
- **App tab-strip toggle & Shell wiring** (`src/ui/tabs.rs`, `src/ui/mod.rs`):
  - Fixed ghost `IconName::PanelRight` toggle immediately after `tab-refresh` inside `tab-toolbar`, outside the horizontal tab scroll viewport, with selected background when open, tooltip/accessible name (`Expand right sidebar` / `Collapse right sidebar`), and focus return when collapsing from inside the panel.
  - Leaves the repository Code branch picker at its existing trailing page inset (PR #142).
  - Independent vertical smooth scroll + overlay scrollbar, keyboard navigation (`Up`/`Down`/`Left`/`Right`/`Enter`/`Space`), middle-click/hover close, and per-account workspace isolation.
- **Docs updated**: `docs/right-sidebar.md`, `docs/roadmap.md`, and `docs/product.md` updated to reflect what actually shipped.

## Verification

All checks were executed via `node scripts/verify.mjs`:

- `cargo fmt --all -- --check` — PASS (run `1a85e697-a1f5-4e30-8020-79d61bc33073`: running 41.7s, slot wait 0s).
- `cargo test --locked --bin githux -- workspace::tree right_sidebar ui::tests ui::sidebar_tests header_tests` — PASS, 149/149 tests passed (run `4d43abe4-86ea-40f9-9333-6df8b5b0b2b3`: running 102.5s, slot wait 134.8s). Covers:
  - Pure tree projection (two repos from same owner, standalone pages, flat Issue/PR children, file selection exclusion, reorder, group-only lifecycle, account isolation).
  - Painted geometry + real pointer + keyboard tests in `Shell`: default closed zero-width/no-sash, fixed toggle after refresh, two repos + standalone + children, chevron-only collapse, manual collapse surviving render, repo-name activation, top-strip reorder sync, tree/strip/`Ctrl+Tab`/arrow+Enter activation keeping stable page state, close semantics, focus return on collapse from inside without stealing focus during unrelated updates, wide push vs `880×560` narrow overlay, mirrored left-edge sash drag & remembered width, rapid open/close reversal, reduced motion, left-sidebar independence, and account switching.
  - Existing `ui::tests`, `ui::sidebar_tests`, and PR #142 `header_tests` (branch selector trailing inset) all green.
- `cargo clippy --locked --all-targets -- -D warnings` — PASS (run `f9537fa8-5bfe-42cb-9469-0e89cb732f5f`: running 349.5s, slot wait 0.2s).

## Review follow-up

- **Tab-focus reveal** (Codex P2): tracked the last focused tree row (`right_sidebar_focused_row`) and revealed newly focused offscreen rows on Tab/Shift+Tab without fighting manual scrolling; cleared stale `pending_reveal` when keyboard focus reveal takes precedence. Added `tab_focusing_an_offscreen_tree_row_scrolls_it_into_view` regression test (`cargo test --locked --bin githux -- right_sidebar workspace::tree` PASS, run `a7f3a3cd-d267-41e5-bd98-ba4e5e0faa83`: running 81.0s, slot wait 0.2s).
- **Overlay input occlusion** (Codex P2): added `.occlude()` to the narrow-window overlay panel in `src/ui/right_sidebar/render.rs` so clicks on blank areas cannot pass through to covered page controls underneath, and extended the narrow-window overlay regression test to cover clicks on both blank and populated panel areas.

## Verification boundaries

- Tests exercise the real `Shell` view on GPUI's test platform (painted bounds, real pointer events, keyboard dispatch, reduced motion, and resize).
- Native Windows window visual polish, live DPI scaling, and interactive drag feel are not replaced by GPUI test-platform runs and will be visually accepted by the owner on integrated `main` as planned.
