# 审查与 CI 的技术契约

[PR 审查与等待流程](../../../../docs/pr-review-flow.md) 定义处理责任与合并门槛。等待器使用 schema 4，分别输出 `review_passed`、`verdict` 和其他门槛。

## 审查证据

- 默认来源是 GitHub [App `nocpiun-proval`](https://api.github.com/apps/nocpiun-proval)（6035246）及其 [机器人账户](https://api.github.com/users/nocpiun-proval%5Bbot%5D)（`nocpiun-proval[bot]`，用户 ID 364227731，类型 `Bot`）。讨论区评论要求 GitHub `performed_via_github_app.id` 匹配。正式 review 和行内评论使用 GitHub 返回的账户三元组，若带 App 字段还要求 App 匹配。`--reviewer LOGIN` 可收集自定义来源的正式 review 和行内反馈。
- PR 端点限定仓库和 PR。正式 review 核对完整 `commit_id` 与提交时间，排序以 `submitted_at` 和 ID 为准。最新 `COMMENTED`、`CHANGES_REQUESTED` 和 `DISMISSED` 可替代此前的 `APPROVED`。完整批次记录保留在 `review.reviews`，当前最新状态在 `review.latest`。GitHub 上的正式批准单独呈现。发生在总结之后、有矛盾的意见仍需处理。
- Proval 行内发布使用检出的 head 作为 `commit_id`。GitHub 返回 `original_commit_id` 时优先使用原始提交，避免重定位后旧意见被当成新发现。GraphQL 收集线程状态，REST 收集评论和回复。已解决线程、历史线程、人工回复各有各自的证据。只从当前提交的可信作者识别当前发现，仍向执行者保留其他线程。
- 普通 Proval 正文按服务端 `created_at` 排序。PR 源仓库的 `GET /activity?ref=refs/heads/…&direction=desc&per_page=1` 提供最新 GitHub 分支记录。匹配来源 ref、`after` 完整 SHA 后用 `max(timestamp, PR.created_at)` 划定下界。同秒或缺少可靠 ref 活动时保留候选供分诊。旧摘要的编辑时间、Git 提交日期、PR `updated_at` 和 PR 级反应不参与排序。
- `review.summary` 保留最新候选及其出处。识别明确无阻塞的格式可自动给出通过，识别到阻塞意见时交回修复，其他正文进入 [语义分诊](../../../../docs/pr-review-flow.md#正文语义分诊)。`--clean-summary-digest` 只确认与该 head、分支活动、评论及完整正文匹配的候选。新的 head、活动、后续请求或相冲突的意见使旧依据失效。
- `--since`、`--after-comment-id`、`--after-review-id` 可用于分诊和确认手动请求。它们不确立 head 到达时间，也不豁免更新的矛盾证据。公开讨论不足时保持待验证状态。

## CI 与当前目标分支

来源绑定 `.github/workflows/ci.yml` 的 workflow ID、repo、PR 编号、完整 head 和 pull_request 事件。选最新 run 与 attempt，再验证 jobs 对应的 check-run、GitHub Actions App ID 15368、check suite 与 head。汇总 `CI` 始终必需，其他检查必须来自同一 workflow。只有 completed + success 通过。

实际运行成功的 jobs 解析 actions/checkout 输出的 `git log -1 --format=%H`（含 Windows 引号路径），使用提交 API 核验 merge parents 为实时目标分支 SHA 与 PR head。目标分支 SHA 来自 `git/ref/heads/...`。PR 响应的 `base.sha` 和当前预览 ref 都不代表 CI 实际 checkout。记录保留测试 merge SHA 和父提交，最后复核 head、目标 ref 与最新 run/attempt。只有 `mergeable=false` 表示冲突。`blocked` 标签在首读和最终复核时校验并独立阻止合并。独立 `PR` workflow 的规模门槛由 `Check` required check 执行。

[Workflow runs](https://docs.github.com/en/rest/actions/workflow-runs) · [Workflow jobs](https://docs.github.com/en/rest/actions/workflow-jobs) · [Check runs](https://docs.github.com/en/rest/checks/runs)

## 只读等待

普通轮询和单次诊断没有评论写入路径。旧调用的 `--auto-retry false` 继续接受，`--auto-retry true` 和 `--retry-state` 现在报错。此前的重试日志可供历史核实，不作为 Proval 轮次凭据。手动操作参见 [skill](../SKILL.md#手动重触发)。

串行以 argv 调用 `gh`。GET 逐页使用内存 ETag/If-None-Match，304 保留或更新分页 Link。GraphQL 只发送 query。已完成 jobs 日志和不可变提交可缓存，线程状态需要重新读取。临时错误退避，遵守 Retry-After 与主限流 reset，到期直接返回。CLI 将结果文件原子替换为本次 `running` 和最终状态。调用者核验原始退出码和本次 run_id。 [GitHub API 限流与条件请求](https://docs.github.com/en/rest/using-the-rest-api/best-practices-for-using-the-rest-api)
