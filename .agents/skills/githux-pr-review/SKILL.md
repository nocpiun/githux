---
name: githux-pr-review
description: 使用 gh CLI 只读跟进 Proval 对 Githux PR 最新提交的审查、线程与 CI，核验当前轮次并依全程裁决记录交付。创建 PR、推送新提交或恢复交付时使用。
metadata:
  internal: true
---

# Githux PR 审查循环

在任务 worktree 使用 Node.js 20+ 和已登录的 `gh`。先读 [共享工作流](../../../docs/agent-workflow.md) 和 [PR 审查与等待流程](../../../docs/pr-review-flow.md)。旧 worktree 使用 start/resume 上下文给出的当前 skill 和脚本绝对路径，保留任务 worktree 为当前目录。

## 先核对范围

创建每个 PR 时按[PR 范围](../../../docs/agent-workflow.md#pr-范围)在描述写明 Scope、Out of scope 和 Acceptance。恢复时先核对原始任务与描述，缺项按已授权范围补齐。每轮修复前及合并前核对整份 PR 差异，逐条判断意见与验收场景的关系。只在本 PR 修复范围内的问题及引入的回归。独立发现记录证据交协调者另行处理，禁止借 review 扩大范围。若已经越界，停止追加，优先按原范围重建并继承裁决记录，按工作流处理原分支。

## 开始与等待

1. 核对 repo、PR、远端完整 head 和实时标签。`blocked` 由负责人管理，`pending` 对应负责人验收。恢复 PR 描述、分页评论/review 及本地任务的全程裁决历史。已知 `true/coordinator` 永不重置，历史不全时核实来源。
2. PR 打开和每次 head push 都由已安装的 Proval App 自动审查。确认远端 head 后直接只读等待。普通打开或 push 一律不发 mention。
3. 默认最多等待一小时，轮询间隔 30 秒。`--timeout-seconds 0` 做一次只读诊断。工具调用留足等待预算，按本次 `run_id`、完整 JSON、head 和原始退出码判断。`--wait-ci true` 核对当前 CI 汇总和真实 checkout，`--check NAME` 只能追加同一 CI workflow 的检查。

```sh
gh api --method GET repos/OWNER/REPO/pulls/123 --jq .head.sha
node "/ABSOLUTE/SKILL/DIR/scripts/wait-review.mjs" --repo OWNER/REPO --pr 123 --head FULL_40_CHARACTER_SHA --wait-ci true --out .agents/task/review-result.json
```

打开 PR、推送和恢复都用同一命令。等待器用 GitHub 的源分支 Activity 与 PR 的创建时间确定 head 到达边界，再读取真实 Proval 评论的创建时间。`review.head_arrival` 和 `review.summary` 保留来源。

## 手动重触发

自动轮次无结果时，先核对当前 PR/head、公开的 Proval 输出和已有请求。确需人工重触发时，单独发一次 `@nocpiun-proval`。

```sh
gh api --method POST repos/OWNER/REPO/issues/123/comments -f 'body=@nocpiun-proval' --jq '{id,created_at,html_url}'
```

记录服务端回执和当时的 head。发送结果不明先查实际评论。遇 `trigger_changed` 时先核实发起者与当前 head，可用 `--since TRIGGER_CREATED_AT --after-comment-id TRIGGER_ID` 确认已看到该请求。即使没有游标，服务器上晚于摘要的手动请求也会使旧摘要失效。等待器到期直接返回。

## 分诊与交付

- `review_arrived` 交回绑定当前提交的行内意见、正式 review 正文或明确有问题的摘要。单条行内意见可能先于整批摘要。
- `unverified_bot_message` 交回有待语义分诊的真实 Proval 正文。阅读最新的完整正文、行内意见和回复。若确认它是本轮无阻塞总结，按 [正文语义分诊](../../../docs/pr-review-flow.md#正文语义分诊) 将 `review.summary.digest` 传给 `--clean-summary-digest` 重新只读核验。
- `checks_ready` 表示审查结果为 `review_passed=true`、线程已清且已核验所选 CI。`review_completed` 仅完成审查和线程核验。
- `history_pending` 和 `threads` 保留旧线程、人工线程和回复。查看当前代码与修复证据，仅收尾已解决且无争议的线程。只收尾线程时重新只读核验原 head。
- `timeout`、`evidence_incomplete`、`ci_unverified` 等返回缺项。`base_changed` 和 `merge_conflict` 要求验证与当前目标分支的组合。新 head 自动进入下一轮。始终核对 `integration.blockers` 中的 `blocked_label` 以及 Draft、保护状态。
- 合并前重新核对审查通过依据、`ci.state=success`、独立 `PR` 工作流的 `Check`、线程、标签、验收、milestone 与全程裁决记录。

收到本轮 Proval 最终总结后，重新读取整批正文和线程，再判断是否全部可修、是否需裁决。早到的行内意见可以先查证。全部问题可直接修复时，验证、提交、push 后等待新的自动轮次。存在裁决事项时先永久记录 `true/coordinator`，再依共享工作流处理。此后只能由负责人或主 Agent 合并。门槛齐备后使用 GitHub 默认 squash 信息，并核验实际 `MERGED` 状态。

```sh
gh pr merge PR --repo OWNER/REPO --squash --match-head-commit FULL_HEAD_SHA
```

[技术契约](references/review-evidence.md)记录证据字段与 API 边界。离线检查命令如下。

```sh
node --test "/ABSOLUTE/SKILL/DIR/scripts/wait-review.test.mjs"
```
