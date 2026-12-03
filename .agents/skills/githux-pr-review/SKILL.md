---
name: githux-pr-review
description: 使用 gh CLI 只读跟进 Proval 对 Githux PR 最新提交的审查、线程与 CI，核验当前轮次并依全程裁决记录交付。创建 PR、推送新提交或恢复交付时使用。
metadata:
  internal: true
---

# Githux PR 审查循环

在任务 worktree 使用 Node.js 20+ 和已登录的 `gh`。先读 [共享工作流](../../../docs/agent-workflow.md) 和 [PR 审查与等待流程](../../../docs/pr-review-flow.md)。旧 worktree 使用 start/resume 上下文给出的当前 skill 和脚本绝对路径，保留任务 worktree 为当前目录。

## 开始与等待

1. 核对 repo、PR、远端完整 head 和实时标签。`blocked` 由负责人管理，`pending` 对应负责人验收。恢复 PR 描述、分页评论/review 及本地任务的全程裁决历史。已知 `true/coordinator` 永不重置，历史不全时核实来源。
2. PR 打开和每次 head push 都由已安装的 Proval App 自动审查。确认远端 head 后直接只读等待。普通打开或 push 一律不发 mention。
3. 默认最多等待一小时，轮询间隔 30 秒。`--timeout-seconds 0` 做一次只读诊断。工具调用留足等待预算，按本次 `run_id`、完整 JSON、head 和原始退出码判断。`--wait-ci true` 核对当前 CI 汇总和真实 checkout，`--check NAME` 只能追加同一 CI workflow 的检查。

```sh
gh api --method GET repos/OWNER/REPO/pulls/123 --jq '{head: .head.sha, opened_at: .created_at}'
node "/ABSOLUTE/SKILL/DIR/scripts/wait-review.mjs" --repo OWNER/REPO --pr 123 --head FULL_40_CHARACTER_SHA --since SERVER_TIME --after-comment-id COMMENT_ID --wait-ci true --out .agents/task/review-result.json
```

首次打开使用 GitHub 返回的 `opened_at` 和评论游标 `0`。后续 push 前记录 GitHub 响应的 `Date`（转为 ISO 时间）和已见最大的讨论区评论 ID（无评论用 `0`）。push 后核对远端完整 head，把这组时间、游标和新 head 写入任务交付状态，恢复时对同一 head 复用。以下只读命令可取推送前的边界。

```sh
gh api --method GET --include repos/OWNER/REPO/pulls/123 --jq .head.sha
mkdir -p .agents/task/tmp
gh api --method GET --paginate --slurp 'repos/OWNER/REPO/issues/123/comments?per_page=100' > .agents/task/tmp/review-comments.json &&
  node -e 'const pages = require("./.agents/task/tmp/review-comments.json"); console.log(pages.flat().reduce((max, comment) => Math.max(max, comment.id), 0))'
```

游标用于定位候选，轮次仍需核验。`--after-review-id` 可排除已读的正式 review。无法恢复边界时省略 `--since` 和 `--after-comment-id`，继续等待绑定当前提交的证据。普通 Proval 正文仍在 `review.unscoped_messages` 供分诊，旧正文或手动请求不会提前结束等待。单次诊断可查看全部当前可见证据。

## 手动重触发

自动轮次无结果时，先核对当前 PR/head、Proval Activity 和是否已有请求。确需人工重触发时，单独发一次 `@nocpiun-proval`。

```sh
gh api --method POST repos/OWNER/REPO/issues/123/comments -f 'body=@nocpiun-proval' --jq '{id,created_at,html_url}'
```

记录服务端回执和当时的 head，再以 `--since TRIGGER_CREATED_AT --after-comment-id TRIGGER_ID` 只读跟进。发送结果不明先查实际评论。遇 `trigger_changed` 时核实发起者、head 和活动后再采用新游标。相同 SHA 上的旧运行可能晚到，按实际运行记录核对。等待器到期直接返回，无自动评论。

## 分诊与交付

- `review_arrived` 交回绑定当前提交的行内意见、正式 review 正文，或正式 `APPROVED`。结合 `review.state`、`review.latest`、`review.messages` 和完整线程阅读。单条行内意见可能先于整批完成。
- `unverified_bot_message` 交回可信但未绑定 head/轮次的 Proval 正文。正文式发现也要分诊，包括遗漏行内锚点的发现。`review_passed`始终为 `null`。
- `history_pending` 和 `threads` 保留旧线程、人工线程和回复。查看当前代码与修复证据，仅收尾已解决且无争议的线程。只收尾线程时重新只读核验原 head。
- `timeout`、`evidence_incomplete`、`ci_unverified` 等返回缺项。`base_changed` 和 `merge_conflict` 要求验证与当前目标分支的组合。新 head 自动进入下一轮。始终核对 `integration.blockers` 中的 `blocked_label` 以及 Draft、保护状态。
- 合并前按 [人工核验当前轮次](../../../docs/pr-review-flow.md#人工核验当前轮次) 取得已完成的 Proval Activity 证据，并核对 `ci.state=success`、独立 `PR` 工作流的 `Check`、线程、标签、验收、milestone 与全程裁决记录。

按 [人工核验当前轮次](../../../docs/pr-review-flow.md#人工核验当前轮次) 确认 Proval Activity 完成，并重新读取整批正文和线程后再判断是否全部可修、是否需裁决。早到的行内意见可以先查证。全部问题可直接修复时，验证、提交、push 后等待新的自动轮次。存在裁决事项时先永久记录 `true/coordinator`，再依共享工作流处理。此后只能由负责人或主 Agent 合并。门槛齐备后使用 GitHub 默认 squash 信息，并核验实际 `MERGED` 状态。

```sh
gh pr merge PR --repo OWNER/REPO --squash --match-head-commit FULL_HEAD_SHA
```

[技术契约](references/review-evidence.md)记录证据字段与 API 边界。离线检查命令如下。

```sh
node --test "/ABSOLUTE/SKILL/DIR/scripts/wait-review.test.mjs"
```
