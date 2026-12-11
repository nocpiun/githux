# Files reactivation denial

## Outcome

A same-account credential rejection now retires Files pages only once per observed denial. The retained denial presentation remains available for Retry without repeated resets, notifications, or unauthorized prefetch attempts.

When a reusable Files page is hidden and a sibling records the rejection, reactivating the tab runs the existing page-one recovery path. It recaptures the current authorization before prefetch planning, so the old private page cannot reappear and a recoverable first-page read can proceed.

## Verification

- Baseline focused Files tests passed before the change with `node scripts/verify.mjs -- cargo test --locked --bin githux files_changed_`.
- The focused suite passed after the change with the same command.
- The regression `files_changed_reentry_after_sibling_denial_recovers_once` hides a reusable page, records a sibling rejection, reopens the view, and requires one page-one recovery.
- The existing `files_changed_never_shows_a_warmed_page_after_a_credential_rejection` path now also exercises idempotent denial withdrawal.
- GPUI tests remain simulated and do not replace Windows native input or visual acceptance.
