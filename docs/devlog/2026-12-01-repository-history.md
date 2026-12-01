# Repository commit history

The mounted Repository page opens an in-page commit history from the first overview card. The history follows the selected Code branch or the repository default. Commit details show the original message, author, date, full SHA and parent SHAs. The GitHub link identifies the same commit. Back navigation restores the displayed history page and then the underlying Repository tab.

History uses the account-bound repository session and the existing `CacheStore`. GitHub’s numeric repository endpoint and the branch-qualified `sha` parameter were confirmed with a public read of `nocpiun/githux`. Its `Link` response retained the ref, page size and next page on the same numeric collection. The app validates that continuation and builds subsequent requests with a fixed SHA. Stored pages use the branch ref for page one and the fixed SHA for continuation. [Behavior and cache contract](../repository-browser.md#仓库提交历史)

The shared preview fixture provides the default branch, `feature/docs-polish`, a second page, an explicit empty repository, and one failed continuation followed by a successful retry.

## Verification

- The public REST probe returned commit SHAs, full messages, original author names and dates, parent SHAs, and a numeric pagination URL. No synthetic response was used for that probe.
- `node scripts/verify.mjs -- cargo fmt --all -- --check` passed on Windows.
- `node scripts/verify.mjs -- cargo test --locked --bin githux commit_history` passed all four focused Windows tests. The run waited 660 s for the shared build slot and took 86 s after acquiring it. Coverage includes card order, scoped history, loading and confirmed empty states, pagination and retry, both back actions, commit link activation, refresh, and an offline read from a freshly reopened cache. The cache test also checks account isolation and invalidation on permission denial or a failed `no-store` response.
- The GPUI tests use the shared fixture and simulated input. Owner visual acceptance is on `main`.
