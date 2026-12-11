# Search cooldown and continuation follow-up

## Scope

This follow-up covers the global Work Items Search adapter, its account-local cooldown, and reachable continuation promotion behavior.

## Findings and changes

- A secondary `429` without `Retry-After` remains secondary even when `X-RateLimit-Remaining: 0` and the primary reset is far away. Only an exhausted primary response may derive a wait from the reset timestamp.
- The account-local budget now retains both the server cooldown deadline and its rate-limit kind. A locally denied foreground read reports the same primary or secondary kind and does not send another request.
- The stale-range allegation is covered by the supported promotion path. `WorkItemsView::prefetch_next` checks `request.range_revision` against the controller before promotion and discards an older warmed response, while `Controller::finish` already has regression coverage for stale terminal pages and widened ranges. No further stale-range change was needed.
- A partial first-page reread retains only continuation links whose visited page remains inside the confirmed range. The new regression uses a no-store first page, a visited reusable page, and actual return navigation.

## Verification

The affected `work_items` suites cover the adapter, account-local cooldown, controller promotion, and UI navigation regressions. The test harness uses deterministic transports and fixture navigation. Real GitHub and native Windows input remain outside this local verification.
