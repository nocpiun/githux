# Repository offline cache badge test synchronization

On `7b136ff`, the Linux code check reached `ReaderStatus::Showing` after an offline restart, then failed the `repository-cached-badge` assertion. The reader can show cached content while summary revalidation is pending. The badge requires an available summary and a recorded summary failure. The existing `indicator_cached_first_frame_and_success_are_quiet` and `indicator_summary_failure_is_local_and_retry_keeps_content` regressions exercise this ordering by holding and releasing repository responses. [Linux CI run](https://github.com/nocpiun/githux/actions/runs/46370612871)

Keep the early cached README assertions, then use the fixture's bounded `settle` helper to drain and paint until the summary failure is recorded before checking the badge. The test still checks offline nested-file reading, a scoped directory miss, and the network request count after restart.

Windows verification through `scripts/verify.mjs` passed `cargo fmt --all -- --check`, the offline restart regression (1 test), and the `indicator_` selection (14 tests, including all 11 repository failure-indicator cases). The Linux full suite runs in PR CI.
