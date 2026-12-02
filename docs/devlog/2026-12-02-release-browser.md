# Releases browser

The repository’s existing Releases tab shows the first page immediately and appends subsequent pages through **Load more releases**. Selecting a list row or the overview version opens native release notes and asset metadata. The overview still reads only the GraphQL count and latest selection. Asset activation opens a validated GitHub HTTPS download URL through the host’s external navigation.

The checked baseline (`72e861d`) rendered an empty Releases body and routed the overview version to the system browser. PR #113 had already added the canonical numeric-repository continuation. The shared fixture exercises the continuation via an actual click, including opening a draft loaded on page two and returning to the previous scroll position. The offline fixture exercises a later-page failure, retries only that page, and replays it within the original first-page generation. It also covers a long release and list at 880×560, the same detail across repository tabs, historical snapshots, and permission denial. The browser requests 10 entries at a time subject to the existing response limit and 1,000 loaded-row bound. See the [repository browser contract](../repository-browser.md#releases-阅读).

The unauthenticated `cli/cli` REST sample returned HTTP 200 with the `2022-11-28` API version. With `per_page=10`, page 1 pointed to page 2 and page 11 pointed to page 12 under `/repositories/212613049/releases`. GitHub reported page 22 as the last page. The sample supplied asset IDs, names, states, sizes, and browser download URLs. The fixture serves synthesized releases and attachments. Private asset access, organization SSO, and browser authentication require real GitHub sessions. Preview attachment actions are reported by the host. Release notes show Markdown with image placeholders.

## Verification

- `cargo fmt --all` passed in run `d6baffaf`.
- `cargo test --locked --bin githux release` passed 53 tests on baseline `0098b72` in run `3f8aff86`. The shared build slot wait was 300.6 seconds, and compilation plus test execution took 93.2 seconds. The suite included clicking a version from page two in `RepositoryPage`, scoped retry, offline replay, account switching, permission handling, and a single-page API case beyond the previous ten-page window.
