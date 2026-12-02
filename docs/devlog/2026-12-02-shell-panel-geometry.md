# 2026-12-02 Shell Panel Geometry Pass (#6/#7/#8/#9/#13)

## Summary

Completed one coordinated shell geometry and interaction pass covering the mirrored sidebar resize sashes, Files changed divider, zero-shift keyboard focus rings, right-sidebar repository tree navigation/alignment, and light-theme island rounded corner anti-aliasing.

## Changes

1. **Mirrored sidebar sash-to-island gap (#6)** — [`src/ui/right_sidebar/render.rs`](../../src/ui/right_sidebar/render.rs):
   - Anchored `right-sidebar-resize` flush against `island.right()` (`.right(px(frame_width + ISLAND_INSET - RIGHT_SIDEBAR_RESIZE_HIT_WIDTH))`, width `8px`) and placed `right-sidebar-sash` at `.left_0()` (width `5px`, capsule radius `2.5px`), matching the left sidebar's `0px` painted gap to the island edge while preserving the `8px` pointer hit zone, drag/resize clamping, collapse rules, and hover/drag fade animation.
2. **Files changed divider aligned with sidebar sashes (#7)** — [`src/ui/pr_files/navigator.rs`](../../src/ui/pr_files/navigator.rs), [`src/ui/pr_files/mod.rs`](../../src/ui/pr_files/mod.rs):
   - Kept the permanent 1px `colors.border` hairline on the side-by-side navigator pane.
   - Replaced the old 5px square hover overlay on `pr-files-sash` with an `8px` centered hit band (`SIDEBAR_RESIZE_HIT_WIDTH`) containing a centered `5px` rounded capsule (`pr-files-sash-indicator`, `SIDEBAR_SASH_WIDTH`, radius `2.5px`) tinted with `colors.fg_muted` and driven by the same `SIDEBAR_SASH_FADE_MS` (140ms) ease-out hover/drag fade and reduced-motion behavior as the sidebars.
3. **Zero-shift keyboard focus rings + codebase audit (#8)** — [`src/ui/right_sidebar/render.rs`](../../src/ui/right_sidebar/render.rs), [`src/ui/tabs.rs`](../../src/ui/tabs.rs), [`src/ui/profile/render.rs`](../../src/ui/profile/render.rs), [`src/ui/reader/markdown/inline.rs`](../../src/ui/reader/markdown/inline.rs):
   - Reserved `.border_1().border_color(transparent_black())` in the base style of all right-sidebar tree rows (standalone tabs, repo tabs, and synthetic parents), adjusting horizontal padding by `-1px` so resting alignment is unchanged and focusing produces `0.0px` bounds or content shift.
   - Audited all `.focus(...)` and `.focus_visible(...)` callers across `src/ui/` and fixed the remaining unreserved 1px border focus targets (`right-sidebar-toggle` in `src/ui/tabs.rs`, `profile-repository-list` and `profile-heatmap-grid` in `src/ui/profile/render.rs`, and `markdown-work-reference` in `src/ui/reader/markdown/inline.rs`).
4. **Right-sidebar repo row navigation, disclosure, and empty-leaf alignment (#9)** — [`src/ui/right_sidebar/render.rs`](../../src/ui/right_sidebar/render.rs):
   - Clicking any repository row — including a synthetic parent with no open repository tab — opens or focuses its `Route::Repository` detail tab via `Shell::navigate` using the active workspace state.
   - Kept the separate disclosure chevron button toggling children without navigating; `Left`/`Right` arrows collapse/expand without navigating while `Enter`/`Space` open/focus the repository detail tab (carrying keyboard focus across the `GroupOnly` → `Tab` upgrade).
   - Omitted the disclosure slot on empty repository leaves (`!has_children`) and matched their padding/gap to standalone rows (`Settings`) so their folder icons align on the same vertical axis, while keeping the two-level tree hierarchy.
5. **Light-theme island rounded corner seam (#13)** — [`src/ui/island.rs`](../../src/ui/island.rs), [`src/ui/mod.rs`](../../src/ui/mod.rs):
   - Root cause: GPUI 0.3.10's `quad_fragment` shader (`gpui-pre-windows-0.3.10/src/shaders.hlsl:842-844`) performs non-premultiplied `lerp(background_color, blended_border, t)` across the inner anti-aliased border edge. Passing `gpui::transparent_black()` (`(0,0,0,0)`) pulled light-theme rounded corner pixels toward black before `SRC_ALPHA` blending, creating a dark grey arc seam; additionally, `Shell::island` painted `border` once on the frame and again in `RoundedClip::paint`, double-blending fractional-DPI border edges.
   - Fix: `RoundedClip::paint` now passes `self.border_color.opacity(0.0)` as the border quad's transparent background, and `Shell::island` keeps the 1px layout border in `surface` so `RoundedClip` paints the visible 1px border ring once after corner clipping, eliminating the light-theme corner seam while preserving dark-theme appearance.

## Verification

- Focused GPUI tests (all via `scripts/verify.mjs`):
  - `ui::right_sidebar::tests`: mirrored sash-to-island gap, drag/resize, zero focus-ring bounds/content shift across all tree row types + `right-sidebar-toggle`, empty repo leaf icon alignment with `Settings`, synthetic parent click + keyboard navigation vs disclosure/arrow collapse without navigation.
  - `ui::pr_files::tests`: 8px centered hit band, 5px rounded capsule indicator, hover fade on/off, drag resize, and click-blocking over diff expand controls.
  - `ui::island::tests`: single border ring with `border.opacity(0.0)` background (and not `transparent_black`) in both light and dark palettes.
  - Full `cargo fmt --all -- --check`, `cargo clippy --locked --all-targets -- -D warnings`, and `cargo test --locked --bins --tests`.
- Verification boundary: GPUI headless tests verify computed bounds, painted quads, colors, and event routing; native Windows visual inspection across 100%/125%/150% DPI is deferred to integrated `main` acceptance per task instructions.
