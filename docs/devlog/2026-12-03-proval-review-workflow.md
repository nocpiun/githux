# 2026-12-03 Proval 审查流程迁移

负责人启用 GitHub App `nocpiun-proval` 后，Githux 在打开 PR 和每次 head push 时等待自动审查。等待器完全只读。手动重触发使用独立的 `@nocpiun-proval`，旧 worktree 的 start/resume 上下文指向协调仓库的新版等待器。

GitHub App 与机器人账户 API 已核对，分别为 6035246 和 364227731。Proval 源码 `54e90a4` 的 GitHub webhook 处理 opened/synchronize；行内意见带原始提交，最终正文走普通 PR 评论，首轮评价可能添加 PR 级 👍。公开正文和反应无法绑定一次已完成的 head review。等待器区分正式批准、当前发现、未绑定正文与待定状态，保留线程和 CI 核验。人工核验使用 Proval Activity 与全部意见，具体步骤见 [PR 审查与等待流程](../pr-review-flow.md#人工核验当前轮次)。

离线回归覆盖默认只读等待、单次诊断、手动请求识别、作者与提交身份、最新 review、Proval 正文、历史与人工线程、CI checkout、实时标签与目标分支。

[PR #194](https://github.com/nocpiun/githux/pull/194) 打开后 11 秒，Proval 自动在 PR 添加 👀。该反应与 PR 关联，可提示已排队或运行，无法判断具体 head 或通过状态。只读等待器核对了初始 head 的 [CI 实际 checkout](https://github.com/nocpiun/githux/actions/runs/47033401476) 和 [Check](https://github.com/nocpiun/githux/actions/runs/47033401487)。实测中末次 API 查询耗尽总时限会丢失此前观察，现保留带时间的 `last_observation` 供诊断，并以回归确认它不会成为当前 CI 状态。

首轮真实输出包含三条绑定完整 SHA 的行内意见、对应的 `COMMENTED` 记录和一份带 App ID 的独立正文。正文在行内意见之后到达，单独没有提交或运行 ID。逐条核对后补齐整批分诊规则、推送前的服务端时间和评论游标、从运行中的派发包定位新版 skill，以及 per-review 与 PR-wide 评论对同一已解决线程的合并读取。[Proval 首轮正文](https://github.com/nocpiun/githux/pull/194#issuecomment-7367509409)
