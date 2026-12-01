# 2026-12-01 · Next reading milestones

## Summary

Docs-only planning task `next-reading-milestones` on branch `docs/next-reading-milestones`, based on `main@a1ea0d9`. The goal was to plan the next roadmap after the repository-navigation and Issue/PR reading batch, without turning proposals into implementation authorization.

## Changes and decisions

- **Baseline and batch status.** Recorded `main@a1ea0d9` as the new evidence baseline: the reading/navigation batch (#124–#157) is merged, including the right workspace sidebar (#156). The only remaining batch acceptance is the owner's integrated visual acceptance on `main`; at the baseline query there was no open PR, and uncommitted content in other worktrees is explicitly not a dependency.
- **Next batch.** Replaced the old "next dependencies" reading-progress table with N1–N5:
  - **N1 Releases reading** — repository Releases tab, paginated list, release detail (suggested in-page first slice) with Markdown body and asset names/sizes, state/cache distinctions, no release writes or automatic downloads.
  - **N2 Profile → Repositories** — target-user repositories behind a proposed Profile content tab (entry point still for the task spec), owner-visible pagination and bounded local name filtering, reuse of the existing repository route.
  - **N3 Packages feasibility** — API ownership/permission research first, then a go/no-go; only a go may start one read-only package-type slice. No placeholder page.
  - **N4 trial-required scope decision** — Settings first items, palette search scope, remaining notification interactions, New and H7, each marked trial-required/later/not-doing.
  - **N5 Windows dogfooding and R6** — real Windows, real PAT, reading checklist, right-sidebar visual acceptance and R6 native checks.
- **Critical path.** N4 decision → implement its trial-required items → reading checklist plus right-sidebar acceptance → N5/R6. N1 and N2 can run in parallel; N3 research can run in parallel but implementation waits for go/no-go. N1–N3 are not automatic dogfooding blockers.
- **Dogfooding readiness.** A merged reading batch, CI or synthetic tests do not count as readiness. Ready means the reading checklist passes on latest `main` with a real PAT, the right sidebar and batch visual acceptance are done, N4 trial-required items are implemented or explicitly deferred by the owner, and R6's native checks are recorded. Missing data is marked uncovered rather than faked.
- **Milestone aggregation.** Kept N1–N3 outside the confirmed First Release scope; scheduling them in the next batch does not automatically associate their PRs with First Release. Only N4 trial-required work and N5's direct support belong to milestone #1 unless the owner decides otherwise.
- **Trial checklist.** Added a right-sidebar/tag-tree step and noted the synthetic evidence boundary, including workspace tree and right-sidebar geometry tests. Kept the existing Issue/PR reading steps.
- **Product clarification.** Updated `docs/product.md` only where the old text contradicted current state: right sidebar merged but awaiting owner visual acceptance, `SettingsView` mounted while public categories remain Accounts-only, current baseline instead of `d217116`, and Profile Repositories separated from other deferred Profile tabs without confirming a new tab as approved scope.

## Verification

- `git diff --check` — PASS (re-run after the amendment).
- Anchors and stale references checked with targeted `rg`/`grep`: no remaining `仓库与用户主页的后续功能`, `下一步依赖`, or `待集成 main` references in the edited documents.
- Ad-hoc Node relative-link/anchor check over the three edited docs — PASS (all local file links and heading anchors resolve, including `#下一批发布物与仓库发现` and `#windows-日常试用issuepr-阅读清单`).
- No Rust check, test or build was run: the change is Markdown-only under `docs/`, which the CI scope policy excludes from Rust checks and platform builds.
- GitHub state at planning time: `gh pr list --state open --repo nocpiun/githux` returned no open PRs; this is evidence for the baseline sentence, not proof that no other agent is working locally.

## Follow-up

- N4 remains an owner/coordinator decision for the remaining undecided items (Settings, notifications, New, non-Issue-status H7 actions).
- N1–N3 still need their own task specs and, for N3, API verification before implementation.
- Owner visual acceptance of the right sidebar and the reading batch is on `main`, not in this docs PR.

## Amendment (2026-12-01, owner directive)

After the first push the owner confirmed today's batch scope explicitly, so the roadmap was amended instead of treating those items as future proposals.

- **Current batch vs next batch.** Added a "current batch" section covering multi-resource search and opening arbitrary repositories, native repository commit history plus Commits as the first overview card, License/Used by/Topics/website, Issue statuses including authorized writes, sidebar pins and owner grouping, the exterior right sidebar that always pushes with a right-edge marker, and the Markdown reference/avatar/timeline/diff-motion polish. All are marked **scope confirmed, implementation in progress, final integrated evidence pending**; unmerged worktrees or local test runs are explicitly not main evidence.
- **Right sidebar.** Recorded #156's narrow-window overlay as a historical implementation, not the current target; the new target always pushes (including the 880×560 minimum) and marks activity on the window's right edge. Updated the roadmap evidence row, product constraint, and trial-checklist step 6.
- **Reserved as future candidates.** A general commit diff page, Releases detail, Profile Repositories, Packages, Actions/Environments, and other unwritten paths remain candidates; the current batch explicitly does not create a general commit-diff route.
- **Product constraints updated where contradictory.** Search entry scope, sidebar pins/grouping, Issue status read/write contract and permissions, repository summary additions (Commits/License/Used by/Topics/website), right-sidebar geometry, and the "still to decide" list now separate decided-in-this-batch from genuinely open items.
- **Trial checklist.** Added steps 7 (search and opening arbitrary repositories) and 8 (Issue statuses including writes), and rewrote step 6 for the exterior, always-pushing panel. Steps 6–8 are marked uncovered until the batch lands.
- **Milestones retained.** Releases/Profile Repositories/Packages (N1–N3), N4 trial-scope decision and N5 Windows dogfooding/R6 stay in place with their links; N1–N3 still are not automatic dogfooding blockers.
- **Coordination.** The roadmap states that marking the whole batch shipped requires coordinator reconciliation after the PRs land; individual PR merges do not complete the batch.
