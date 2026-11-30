# Issue and PR detail activity timeline

## Before and after

At base `0d17630`, Issue detail and PR Conversation both used a bordered description card followed by a Comments heading. Both read `/issues/{number}/comments`, so an item could show authored discussion while omitting a label, assignment, merge or review. The shared renderer now displays the description directly, with one separator above a rail joining comment avatars and event icons. The matching Shell fixture checks the old heading selectors are absent and measures the separator, rail joins and final node in both routes.

## GitHub response and cache

Unauthenticated reads of `nocpiun/githux #109` and `rust-lang/rust #99822` under REST API version `2022-11-28` confirmed that ordinary comments use `user`, state events use `actor` and `created_at`, and submitted reviews use `user` and `submitted_at`. Commit entries expose nested Git author and committer fields. Cross references can have neither ID nor node ID. GitHub pagination returned a `/repositories/{id}/issues/{number}/timeline` link even when the request used `/repos/{owner}/{repo}`. REST combines comments and events in one read. GraphQL also exposes `timelineItems` unions for both types. [REST timeline](https://docs.github.com/en/rest/issues/timeline#list-timeline-events-for-an-issue) · [GraphQL unions](https://docs.github.com/en/graphql/reference/unions)

The model and persisted snapshots retain the mixed API order across page boundaries. A fixture places a backdated commit after a review, events sharing identical timestamps on either side of a page break, and ID-less entries before and after comments. Repeated comment and event IDs keep their first occurrence. ID-less entries retain their individual positions. Ordinary-comment totals exclude every other timeline entry. Earlier comment-only caches retain Markdown and read as a partial activity history. Raw public responses and local runner logs remain private workspace artifacts.

## Verification

- Windows `cargo test --locked --bins --tests -- --test-threads=1` passed 1,742 tests, including the REST pagination, ordered replay and account isolation cases. The one failed assertion asked for a PR avatar while its row was clipped beyond the viewport. The renderer intentionally suppresses offscreen avatar paint.
- The follow-up `cargo test --locked --bin githux -- reading_detail_tests --test-threads=1` passed all three tests after scrolling the avatar into view. Shell geometry uses 1400px and 760px widths and checks both theme modes. It also covers the empty PR description, two ordinary comments alongside review and merge activity, and the existing route and pinned Files interactions. Runner `991dc554`, slot wait 94.3s, execution 75.0s.
- The ignored Windows reading benchmark now waits for both an ordinary comment and a real-shaped event in each detail. The first attempt timed out while waiting for the shared slot, before Cargo started. The existing `issue_detail` example supplies a representative native Windows fixture with two activity pages and an empty description in the other repository. Integrated main remains the visual acceptance surface.
