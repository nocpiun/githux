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

- `git diff --check` — PASS.
- Anchors and stale references checked with targeted `rg`/`grep`: no remaining `仓库与用户主页的后续功能`, `下一步依赖`, or `待集成 main` references in the edited documents.
- Ad-hoc Node relative-link/anchor check over the three edited docs — PASS (all local file links and heading anchors resolve, including `#下一批发布物与仓库发现` and `#windows-日常试用issuepr-阅读清单`).
- No Rust check, test or build was run: the change is Markdown-only under `docs/`, which the CI scope policy excludes from Rust checks and platform builds.
- GitHub state at planning time: `gh pr list --state open --repo nocpiun/githux` returned no open PRs; this is evidence for the baseline sentence, not proof that no other agent is working locally.

## Follow-up

- Push the docs branch, open the First Release PR with an English title, add the milestone and wait for the head-matched CI plus Codex review before merging.
- N4 remains an owner/coordinator decision; the roadmap deliberately does not choose Settings items, search scope or additional write operations.
- N1–N3 still need their own task specs and, for N3, API verification before implementation.
- Owner visual acceptance of the right sidebar and the reading batch is on `main`, not in this docs PR.
