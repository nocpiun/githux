# PR 审查与等待流程

PR 打开和每次 head push 由已安装的 Proval App 自动触发。等待器只读收集证据，执行者核对意见并按 [Agent 工作流](agent-workflow.md#合并前的门槛) 交付。

```mermaid
flowchart TD
    A[核对 repo、PR、完整 head] --> B[记录本次 run_id，读取实时标签和目标 ref]
    B --> C[读取分页正文、正式 review、行内意见、线程与所选 CI]
    C --> D{head、目标基线或 PR 状态变化？}
    D -->|是| E[停止使用旧证据]
    D -->|否| F{反馈、待核实正文或 CI 异常？}
    F -->|是| G[交回证据和未完成项]
    F -->|否| H{还在等待？}
    H -->|是| I[轮询至有结果或到期]
    H -->|否| J[核验实际 Proval 轮次和所有合并门槛]
```

## 审查与线程

GitHub 讨论区保留 Proval 最终总结和正文式发现。负责人确认，在当前 head 到达以后由真实 Proval App 创建的最终无阻塞总结，可以作为本轮通过依据。等待器用 GitHub [仓库 Activity](https://docs.github.com/en/rest/repos/repos#list-repository-activities) 的源分支最新 ref 记录与 PR `created_at` 取较晚边界。Activity 的 `after` 必须匹配当前完整 head。评论的 `created_at` 必须严格晚于边界。首开、push 和恢复使用同一规则，结果不依赖本地游标、Git 提交日期或评论编辑时间。负责人裁决将这条顺序作为归属依据。仅靠公开时间无法区分上一轮延迟发布的总结。

行内发现以 GitHub 记录的原始提交为准。收到一条行内意见时可以开始复核，其余同轮输出可能仍在发布。过时（outdated）的线程仍须处理。GraphQL 分页获取 resolved/outdated，REST 分页保留正文和人类回复。执行者查看所有当前、历史和人工线程，核实已解决且无争议后才逐条收尾。只有线程状态改变时，用原 head 重新只读核验。

### 正文语义分诊

读取 `review.summary` 中最新的真实 Proval 评论，确认它确实总结了本轮工作，并通读评论、当前 review、行内意见与回复。清晰的无阻塞总结可通过，含阻塞发现、混合结论、普通回复或结论不明确的正文继续分诊。后续 Proval 正文、手动请求、仍生效的正式变更请求或未解决线程都须纳入复核。正式变更请求按每位审查者在整个 PR 中的最新有效决定处理，可跨 push 保留。普通评论不撤销变更请求，GitHub 标记撤销的 review 只影响本身。

自动规则没有识别自由格式或其他语言的清晰结论时，执行者可以根据上述公开证据做语义核验。记录核验者、完整 head、摘要链接与结论。再以同一 head 和 `--clean-summary-digest` 加 `review.summary.digest` 重新只读读取。摘要必须仍是当前最新候选，正文、GitHub ref 活动和 head 必须匹配。已识别的阻塞意见和未解决线程仍会阻止放行。正式批准、私有运行记录或正文中的 SHA 无须作为通过凭据。

## CI 与集成核验

`--wait-ci true` 始终核对 `CI` 汇总。`--check NAME` 只能追加同一 workflow 内的 job。脚本用 workflow ID、repo、PR、head、事件、最新 run/attempt、检查 suite 和 App 核验所选检查。只有 completed + success 通过。实际运行的成功 jobs 使用 checkout 日志的 SHA 和该临时 merge commit 的父节点证明测试组合。目标分支实时 SHA 读 `git/ref/heads/...`，因为 PR 的 `base.sha` 可能滞后。旧 checkout 基线返回 `base_changed`。格式、权限或证据异常交回核实。

意见早于 CI 到达时，可用 `gh run watch RUN_ID --repo OWNER/REPO --exit-status` 等待本轮 CI，再用等待器重新采集完整证据。合并仍要求 `ci.state=success`、`PR` 工作流的独立 `Check`、最新 head 和基线。`blocked` 在首读、最终复核和 `integration.blockers` 中单独核验。它禁止合并，但继续收集各维度。负责人移除后重新读取。`pending` 对应人工验收。遵循 [标签与规模门槛](agent-workflow.md#pr-标签与规模门槛) 和 [合并权限](agent-workflow.md#跨轮次保存合并权限)。

## 等待与手动重触发

默认只读等待 3600 秒，轮询间隔 30 秒。`--timeout-seconds 0` 仅诊断一次。部分传播缺口默认缓冲 120 秒，受总预算限制。限流按服务端等待。超时后看 `waiting_on`、CI、线程和公开的 Proval 证据。末次查询失败时，`last_observation` 保留此前完整观察及时间，`partial_observation` 保留失败前取到的中间证据。两者仅供诊断。确需手动重触发时只使用单独的 `@nocpiun-proval`，先确认当前 head 和有无进行中的运行，再按 [skill](../.agents/skills/githux-pr-review/SKILL.md#手动重触发) 记录服务端回执。时间和游标只能界定候选结果。正常打开和 push 一律不评论。

## 返回与调用约定

结果 schema 4 使用本次 `run_id`。`review_passed=true`、`verdict=no_blocking_findings` 表示当前总结清晰且线程证据齐全。`false` 表示收到冲突或有待处理的反馈，`null` 表示未确认通过。查看 `review`、`threads`、`ci`、`integration` 与 `next_actions`。head/关闭/冲突和目标分支真正移动会使旧证据失效。其他异常或可处理意见附带已采集的各维度，例如 `review_arrived` 可同时携带 `ci.state=failed`。

| 状态 | 退出码 | 下一步 |
| --- | --- | --- |
| `review_arrived` | 0 | 核对正式 review、行内发现和本轮最终总结 |
| `review_completed` / `checks_ready` | 0 | 当前总结和线程核验通过。`checks_ready` 同时核验所选 CI，仍需检查合并权限与独立门槛 |
| `timeout` | 2 | 查看 `waiting_on`、已收集证据及限流信息 |
| `head_changed` / `pr_closed` | 3 / 4 | 结束旧轮次 |
| `unverified_bot_message` | 5 | 分诊已绑定当前分支活动的 Proval 正文 |
| `ci_failed` | 6 | 排查当前 CI |
| `merge_conflict` | 8 | 解决冲突并验证新基线 |
| `history_pending` | 10 | 核实未解决线程 |
| `evidence_incomplete` | 11 | 证据缺口持续存在，查看所涉 review 或线程 |
| `base_changed` | 13 | 验证与新基线的组合 |
| `ci_unverified` | 14 | 核对 workflow/run/check/checkout 证据 |
| `merge_blocked` | 15 | 已取得审查证据，仍存在标签、Draft、保护或未知 mergeability |
| `trigger_changed` | 16 | 核对新手动请求并选择正确的轮次 |
| `error` / `interrupted` | 1 / 130 | 读取错误或取消证据 |

CLI 先用新 run_id 原子写入 `running`，正常、错误和取消都保存最终结果。输出路径不明或不可写时读取 stdout 与原始退出码。不能沿用旧成功文件。

[等待循环](../.agents/skills/githux-pr-review/scripts/wait-review.mjs) · [审查判定](../.agents/skills/githux-pr-review/scripts/review-state.mjs) · [CI 判定](../.agents/skills/githux-pr-review/scripts/ci-evidence.mjs) · [GitHub 适配器](../.agents/skills/githux-pr-review/scripts/github-api.mjs)
