# Pager control alignment

## 2026-11-06

- Baseline behavior: `src/ui/work_list_pager.rs` removed the summary width from the row before centering the controls. With a right-side `167 matches` summary, that placed the page group left of the content midpoint.
- The shared pager now keeps the summary at the content right edge and centers the measured control group across the full content width whenever that does not overlap the summary. At constrained widths it shifts the group only as far left as needed to preserve the summary and control hit targets.
- Single-digit controls use the medium control height as their width. Each additional page-number digit adds one measured digit width, so Ely's control padding is not counted again. The visibility budget keeps the previous conservative multi-digit estimate to preserve ellipsis and menu reflow behavior.
- Pager controls are rendered in an explicitly sized positioned rail. The gap-menu prepaint anchor remains attached to the rail's actual control children after the layout split.

## Verification

- `node scripts/verify.mjs -- cargo fmt --all` passed.
- `node scripts/verify.mjs -- cargo test --locked --bin githux work_list_pager::tests` passed all 8 pager tests.
- The bounds regression uses the representative `1..6 + 167 matches` case. It asserts each single-digit page button is within 1px of square, page 10 is wider than page 1, the control group is centered in a 1000px content area, and page 6 does not overlap the summary.
- Existing pager tests continue to cover no-summary panes, multi-digit ranges, narrow panes, menu overflow, focus, loading, and resize reflow. These are GPUI test-platform bounds checks. Real Windows native-window visual acceptance remains the task's requested final verification boundary.
