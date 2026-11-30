# Issue and pull request reactions

Issue and PR detail display exact positive GitHub reaction counts under the description and ordinary comments. Submitted PR review bodies also show counts when available. Snapshots carry the counts with the existing account and repository scope. Older snapshots open without a reaction footer until refreshed.

## API evidence

- The public `microsoft/vscode#152` Issue and timeline responses contain the REST `reactions` aggregate with eight keys, `total_count` and a URL. The `cli/cli#217` timeline independently returned comment `581015727` with four thumbs up and two hearts. [GitHub REST reactions](https://docs.github.com/en/rest/reactions/reactions) · [Public timeline](https://api.github.com/repos/cli/cli/issues/217/timeline)
- The public `cloudflare/vinext#3768` GraphQL response returned `HEART` with `reactors.totalCount = 1`. The first three comments each returned eight groups and their actor types were Bot, Bot and User. The app uses `reactors.totalCount`. `rust-lang/rust#120000` returned groups on `PullRequestReview` in GraphQL, while the same review events on the REST timeline omitted `reactions`. [GitHub GraphQL reactions](https://docs.github.com/en/graphql/reference/reactions) · [Example PR](https://github.com/cloudflare/vinext/pull/3768)

The mounted Shell regressions follow both routes through two timeline pages, authorized offline replay and replacement on refresh. The PR cache test also checks the exact counts from a two-review batch containing an inaccessible result. Earlier description and comment snapshots open with unknown reaction counts.

The existing synthetic Windows `issue_detail` preview exposes reactions on both routes and both activity pages. Open it with no arguments for Issue #42 or with `--pr` for PR #5.
