# PR Files credential refresh follow-up

## Confirmed baseline

The Files page and context readers used `RepositorySession::read`, which did not attach a `PageTransport` rejection observer. A completed HTTP 401 could therefore return through the Files view without advancing the shared credential rejection generation. The pane's publication check could detect a sibling rejection only when another UI event caused a repaint. Retry checked the existing session and replayed the failed page before the rejection recovery path.

## Changes

- Files page and context reads now use the shared transport-level rejection observer. Context expansion keeps its existing blob-versus-Files access-denial classification.
- The mounted Files view periodically checks the existing publication gate while active. A newly recorded same-account rejection retires the visible page, failure state, warmed pages, and in-flight read, then notifies the view.
- Retry runs the existing same-account recapture and page-one recovery before replaying a failed navigation.
- Prefetch planning receives the confirmed terminal page bound so excluded pages are not warmed after reopening.

The shared rejection read helper was generalized to accept the Files context error type. This was required to reuse the established observer without collapsing the existing context error contract.

## Verification

- `node scripts/verify.mjs -- cargo test --locked --bin githux files_changed_`
- `git diff --check`

The focused batch passed, including the new deterministic Files 401 generation regression and the existing mounted denial, recovery, prefetch, navigation, context expansion, and rendering tests. GPUI tests remain test-platform coverage and do not replace real Windows input/rendering acceptance.
