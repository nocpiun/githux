# 2026-12-03 Proval 审查流程迁移

负责人启用 GitHub App `nocpiun-proval` 后，Githux 在打开 PR 和每次 head push 时等待自动审查。等待器完全只读。手动重触发使用独立的 `@nocpiun-proval`，旧 worktree 的 start/resume 上下文指向协调仓库的新版等待器。

GitHub App 与机器人账户 API 已核对，分别为 6035246 和 364227731。Proval 源码 `54e90a4` 的 GitHub webhook 处理 opened/synchronize；行内意见带原始提交，最终正文走普通 PR 评论，首轮评价可能添加 PR 级 👍。公开正文和反应无法绑定一次已完成的 head review。等待器区分正式批准、当前发现、未绑定正文与待定状态，保留线程和 CI 核验。人工核验使用 Proval Activity 与全部意见，具体步骤见 [PR 审查与等待流程](../pr-review-flow.md#人工核验当前轮次)。

离线回归覆盖默认只读等待、单次诊断、手动请求识别、作者与提交身份、最新 review、Proval 正文、历史与人工线程、CI checkout、实时标签与目标分支。实际 PR 的运行和合并证据随 PR 交接记录。
