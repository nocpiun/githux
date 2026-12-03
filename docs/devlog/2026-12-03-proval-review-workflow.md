# 2026-12-03 Proval 审查流程迁移

负责人启用 GitHub App `nocpiun-proval` 后，Githux 在打开 PR 和每次 head push 时等待自动审查。等待器完全只读。手动重触发使用独立的 `@nocpiun-proval`，旧 worktree 的 start/resume 上下文指向协调仓库的新版等待器。

GitHub App 与机器人账户 API 已核对，分别为 6035246 和 364227731。Proval 源码 `54e90a4` 的 GitHub webhook 处理 opened/synchronize；行内意见带原始提交，最终正文走普通 PR 评论，首轮评价可能添加 PR 级 👍。公开正文和反应无法绑定一次已完成的 head review。等待器区分正式批准、当前发现、未绑定正文与待定状态，保留线程和 CI 核验。人工核验使用 Proval Activity 与全部意见，具体步骤见 [PR 审查与等待流程](../pr-review-flow.md#人工核验当前轮次)。

离线回归覆盖默认只读等待、单次诊断、手动请求识别、作者与提交身份、最新 review、Proval 正文、历史与人工线程、CI checkout、实时标签与目标分支。

[PR #194](https://github.com/nocpiun/githux/pull/194) 打开后 11 秒，Proval 自动在 PR 添加 👀。该反应与 PR 关联，可提示已排队或运行，无法判断具体 head 或通过状态。只读等待器核对了初始 head 的 [CI 实际 checkout](https://github.com/nocpiun/githux/actions/runs/47033401476) 和 [Check](https://github.com/nocpiun/githux/actions/runs/47033401487)。实测中末次 API 查询耗尽总时限会丢失此前观察，现保留带时间的 `last_observation` 供诊断，并以回归确认它不会成为当前 CI 状态。

首轮真实输出包含三条绑定完整 SHA 的行内意见、对应的 `COMMENTED` 记录和一份带 App ID 的独立正文。正文在行内意见之后到达，单独没有提交或运行 ID。逐条核对后补齐整批分诊规则、推送前的服务端时间和评论游标、从运行中的派发包定位新版 skill，以及 per-review 与 PR-wide 评论对同一已解决线程的合并读取。[Proval 首轮正文](https://github.com/nocpiun/githux/pull/194#issuecomment-7367509409)

新 head 推送后 Proval 自动启动，等待器保留历史正文和已处理线程。第二轮反馈确认两处缺口。失败 poll 的中间证据和较早的完整观察现在分别保留在诊断字段，末次读失败、证据缓冲中断和 head 移动均不能继承顶层 CI success。推送游标的示例先成功取得所有页，再归并为单一 ID。[Proval 第二轮正文](https://github.com/nocpiun/githux/pull/194#issuecomment-7367744398)

第三轮复核发现断续的 API 错误会刷新证据缓冲，以及退避中取消会丢失诊断快照。等待器保留同一缺口的期限，遵守服务端限流，恢复后用新的查询确认缺口。取消仍保存可用诊断证据。回归使用受控时钟复现这两种时序。[Proval 第三轮正文](https://github.com/nocpiun/githux/pull/194#issuecomment-7367949789)

第四轮确认恢复后的核验和取消诊断，另发现线程缺口可短暂遮住持续未核实的 CI，从而刷新期限。连续的证据缺口共用期限，开始新查询时清除上次的不完整快照。用交替出现的线程缺口和 CI 缺口，以及新的致命查询错误验证。[Proval 第四轮正文](https://github.com/nocpiun/githux/pull/194#issuecomment-7368115798)

负责人裁决后，当前 head 到达之后的真实 Proval 无阻塞总结可直接作为通过依据。实测 #194 中，GitHub 源分支 Activity ID `52925068040` 在 `04:53:10Z` 将 ref 推到 `9a285296`，App `6035246` 于 `04:56:46Z` 创建总结 `7368210011`。新版等待器无本地游标返回 `checks_ready`，CI 及线程同时通过。首次创建分支的 Activity 也已在该 ref 核对。自由格式和其他语言使用公开证据语义分诊。历史裁决归属保持 `true/coordinator`。[实测总结](https://github.com/nocpiun/githux/pull/194#issuecomment-7368210011) · [原裁决记录](https://github.com/nocpiun/githux/pull/194#issuecomment-7368231316)

本轮复核确认三个缺口并修复。实际变更请求按审查者归并，自动通过仅识别约定的总结结构并排除冲突文字，最终读取后再次复核 CI run/attempt。公开时间不能排除上一轮延迟发布，按负责人对 #194 的明确裁决保留公开证据规则。[本轮 Proval 意见](https://github.com/nocpiun/githux/pull/194#issuecomment-7371429874)

跟进核对后，生效的正式变更请求读取整个 PR 的审查历史，避免 push 掩盖正文式请求。`DISMISSED` 只排除被撤销的那条 review。离线回归覆盖旧 head 请求仍生效以及不同 ID 的撤销无法关闭原请求。[跟进意见](https://github.com/nocpiun/githux/pull/194#issuecomment-7371705350)
