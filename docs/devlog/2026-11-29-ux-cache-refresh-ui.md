# 2026-11-29 · 页面缓存与刷新反馈

在 `d7e8f2e` 的正式读取路径中复核了审计用例。Notifications 和全局工作项有页内常规刷新，标签栏对同一活动页面也会发起替换读取。Home 和 Profile 的标签栏刷新覆盖多个分区，局部重试能保留已经成功的兄弟分区。Issue 详情的替换读取会继续读取首屏评论，评论分页重试有独立游标。PR Conversation 的摘要故障位置沿用 #125 的固定页头布局。

Home/Feed、Profile、Issue、PR Conversation 和 Notifications 共用紧凑 `Cached` 呈现及分区标记。缓存预读和请求在途阶段保持安静，读失败后显示可用的相对同步时间及明确作用域的 Retry。正式 Shell 简化常规刷新入口；独立组件保留就地刷新。全局列表仅保留内存中的已读行并呈现实际读取故障。全局 PR 标题采用 `Pull requests`。Files changed 工具栏用已成功发布的页号与文件区间，失败与重试期间沿用已显示页。[正式页面接入](../shell-page-integration.md) · [PR Files changed](../pr-files-changed.md)

本地验收使用隔离持久账户、内存凭据、GPUI 测试平台和可控 transport。覆盖静默待响应、瞬态错误、旧内容保留、恢复、权威空结果与拒绝后的缓存清理。长 PR 的反馈仍在正文上方。Files changed 的翻页 fixture 逐帧检查 `Page 1 · Files 1–30`、第二页失败后的原页标记和重试成功后的 `Page 2 · Files 31–31`。

Windows 并行测试中，Home 的 deferred action 可以在 GPUI 停驻后才抵达 transport。原回归现在等 `/search/issues` 新请求与空响应渲染，再核对 Home 请求增加一次且 Feed 首屏计数保持原值。Phase A 的聚焦批次通过 259 项，1 项忽略，构建槽等待 0.4 秒，命令运行 105.2 秒。Windows all-targets Clippy 通过，构建槽等待 0.2 秒，命令运行 259.2 秒。原生 Windows 窗口和真实断网状态未验证。
