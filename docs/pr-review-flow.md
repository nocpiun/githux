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

GitHub 讨论区保留 Proval 的正文摘要与可能的正文式发现。机器人账户、App ID、完整 SHA 和时间游标的用途见 [技术契约](../.agents/skills/githux-pr-review/references/review-evidence.md#审查证据)。提供已记录的时间边界时，`review.messages` 是候选正文，`review.historical_messages` 保留游标之前的正文。没有边界时，正文留在 `review.unscoped_messages`，等待继续。正文、PR 级反应、缺少行内意见、正式 `APPROVED` 或空的 `COMMENTED` 均无法单独证明自动轮次完成并通过。正式 review 的最新状态按作者和当前提交展示，`DISMISSED` 或后续 review 不沿用旧批准。

行内发现以 GitHub 记录的原始提交为准。收到一条行内意见时可以开始复核，其余同轮输出可能仍在发布。过时（outdated）的线程仍须处理。GraphQL 分页获取 resolved/outdated，REST 分页保留正文和人类回复。执行者查看所有当前、历史和人工线程，核实已解决且无争议后才逐条收尾。只有线程状态改变时，用原 head 重新只读核验。

### 人工核验当前轮次

GitHub 上的普通 Proval 评论没有运行 ID 和可信的提交绑定。由已有访问权限的执行者或负责人在 Proval 的 Activity 中找到该仓库和 PR 的 `pr_review` 运行。Activity 界面只显示短 SHA 时，通过现有授权连接读 `GET /api/activity/<id>` 核对完整 `headSha`、`type`、仓库、`targetIid` 和 `status=completed`。核对运行时间、触发来源及已发布的讨论和行内意见。多个同 SHA 运行时确认是哪一轮，查明是否跳过实际审查，并排除还有更晚的待处理运行。人工重触发若只得到 `pr_reply` 或无法确认审查的完整范围，继续核实所需审查是否发生。

读取该轮完整正文、行内评论和回复，将每项发现与当前代码核对。需要改动时按修复循环生成新 head，重新审查。记录核验者、运行 ID 或链接、PR/head、所核对的公开评论和结论，必要时记录上一轮跟进范围。只提供可共享的证据，不复制私有日志或凭据。只有在实际轮次完成、当前提交通过审查且线程和其余门槛齐备时才可合并。缺少 Activity 权限、无法绑定当前轮次或记录冲突时，保留待核实状态并按裁决流程交回。

## CI 与集成核验

`--wait-ci true` 始终核对 `CI` 汇总。`--check NAME` 只能追加同一 workflow 内的 job。脚本用 workflow ID、repo、PR、head、事件、最新 run/attempt、检查 suite 和 App 核验所选检查。只有 completed + success 通过。实际运行的成功 jobs 使用 checkout 日志的 SHA 和该临时 merge commit 的父节点证明测试组合。目标分支实时 SHA 读 `git/ref/heads/...`，因为 PR 的 `base.sha` 可能滞后。旧 checkout 基线返回 `base_changed`。格式、权限或证据异常交回核实。

意见早于 CI 到达时，可用 `gh run watch RUN_ID --repo OWNER/REPO --exit-status` 等待本轮 CI，再用等待器重新采集完整证据。合并仍要求 `ci.state=success`、`PR` 工作流的独立 `Check`、最新 head 和基线。`blocked` 在首读、最终复核和 `integration.blockers` 中单独核验。它禁止合并，但继续收集各维度。负责人移除后重新读取。`pending` 对应人工验收。遵循 [标签与规模门槛](agent-workflow.md#pr-标签与规模门槛) 和 [合并权限](agent-workflow.md#跨轮次保存合并权限)。

## 等待与手动重触发

默认只读等待 3600 秒，轮询间隔 30 秒。`--timeout-seconds 0` 仅诊断一次。部分传播缺口默认缓冲 120 秒，受总预算限制。限流按服务端等待。超时后看 `waiting_on`、CI、线程和 Proval Activity。末次查询失败时，`last_observation` 保留此前完整观察及时间，`partial_observation` 保留失败前取到的中间证据。两者仅供诊断。确需手动重触发时只使用单独的 `@nocpiun-proval`，先确认当前 head 和有无进行中的运行，再按 [skill](../.agents/skills/githux-pr-review/SKILL.md#手动重触发) 记录服务端回执。时间和游标只能界定候选结果。正常打开和 push 一律不评论。

## 返回与调用约定

结果 schema 3 使用本次 `run_id`，始终保留 `review_passed=null` 和 `verdict=not_evaluated`。查看 `review`、`threads`、`ci`、`integration` 与 `next_actions`。head/关闭/冲突和目标分支真正移动会使旧证据失效。其他异常或可处理意见附带已采集的各维度，例如 `review_arrived` 可同时携带 `ci.state=failed`。

| 状态 | 退出码 | 下一步 |
| --- | --- | --- |
| `review_arrived` | 0 | 核对正式 review、行内发现和正文，验证本轮是否已完成 |
| `timeout` | 2 | 查看 `waiting_on`、已收集证据及限流信息 |
| `head_changed` / `pr_closed` | 3 / 4 | 结束旧轮次 |
| `unverified_bot_message` | 5 | 分诊 Proval 正文并核对实际运行 |
| `ci_failed` | 6 | 排查当前 CI |
| `merge_conflict` | 8 | 解决冲突并验证新基线 |
| `history_pending` | 10 | 核实未解决线程 |
| `evidence_incomplete` | 11 | 证据缺口持续存在，查看所涉 review 或线程 |
| `base_changed` | 13 | 验证与新基线的组合 |
| `ci_unverified` | 14 | 核对 workflow/run/check/checkout 证据 |
| `merge_blocked` | 15 | 正式批准已到且所选 CI 已就绪，仍存在标签、Draft、保护或未知 mergeability |
| `trigger_changed` | 16 | 核对新手动请求并选择正确的轮次 |
| `error` / `interrupted` | 1 / 130 | 读取错误或取消证据 |

CLI 先用新 run_id 原子写入 `running`，正常、错误和取消都保存最终结果。输出路径不明或不可写时读取 stdout 与原始退出码。不能沿用旧成功文件。

[等待循环](../.agents/skills/githux-pr-review/scripts/wait-review.mjs) · [审查判定](../.agents/skills/githux-pr-review/scripts/review-state.mjs) · [CI 判定](../.agents/skills/githux-pr-review/scripts/ci-evidence.mjs) · [GitHub 适配器](../.agents/skills/githux-pr-review/scripts/github-api.mjs)
