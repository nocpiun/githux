# 2026-11-29 · 页面缓存与刷新反馈

在 `d7e8f2e` 的正式读取路径中复核了审计用例。Notifications 和全局工作项有页内常规刷新，标签栏对同一活动页面也会发起替换读取。Home 和 Profile 的标签栏刷新覆盖多个分区，局部重试能保留已经成功的兄弟分区。Issue 详情的替换读取会继续读取首屏评论，评论分页重试有独立游标。PR Conversation 的摘要故障位置沿用 #125 的固定页头布局。

Home/Feed、Profile、Issue、PR Conversation 和 Notifications 共用紧凑 `Cached` 呈现及分区标记。缓存预读和请求在途阶段保持安静，读失败后显示可用的相对同步时间及明确作用域的 Retry。正式 Shell 简化常规刷新入口；独立组件保留就地刷新。全局列表仅保留内存中的已读行并呈现实际读取故障。全局 PR 标题采用 `Pull requests`。Files changed 工具栏用已成功发布的页号与文件区间，失败与重试期间沿用已显示页。[正式页面接入](../shell-page-integration.md) · [PR Files changed](../pr-files-changed.md)

本地验收使用隔离持久账户、内存凭据、GPUI 测试平台和可控 transport。覆盖静默待响应、瞬态错误、旧内容保留、恢复、权威空结果与拒绝后的缓存清理。长 PR 的反馈仍在正文上方。Files changed 的翻页 fixture 逐帧检查 `Page 1 · Files 1–30`、第二页失败后的原页标记和重试成功后的 `Page 2 · Files 31–31`。

Windows 并行测试中，Home 的 deferred action 可以在 GPUI 停驻后才抵达 transport。原回归现在等 `/search/issues` 新请求与空响应渲染，再核对 Home 请求增加一次且 Feed 首屏计数保持原值。Phase A 的聚焦批次通过 259 项，1 项忽略，构建槽等待 0.4 秒，命令运行 105.2 秒。Windows all-targets Clippy 通过，构建槽等待 0.2 秒，命令运行 259.2 秒。原生 Windows 窗口和真实断网状态未验证。

## 仓库列表

将 Phase A 同步到含 #130 的 `92ccf21` 后，仓库 Issues 与 Pull requests 的筛选器旁使用同一套 `Cached` 文案和紧凑 Retry。缓存恢复接口提供已读页，列表因此只显示 `Cached`。列表首屏、续页和仓库摘要的恢复入口有各自的名称。读取时保留当前行，续页重试继续失败游标。仓库 host、overview 和 Releases 的整合仍等待 `ux-repo-context`。

仓库列表的 Windows 聚焦批次通过 15 项。测试在窄、宽 viewport 检查缓存提示和 Retry 的可达性，点击实际控件并核对请求数，覆盖缓存首帧、续页失败、原位替换、确认空列表和 Issues 授权拒绝。命令运行 68.0 秒，构建槽等待 0.2 秒。

## 仓库正式宿主与摘要

本地组合基线为仓库摘要 producer 的 `63bf24d`，其父提交为 `3c7d750`。仓库正式 Shell 的常规刷新由标签栏提供。独立预览仍有页内刷新。摘要、分支和 Code 的局部失败提示位于各自的内容旁，历史快照显示其同步时间。Releases、Contributors 与 Languages 的重试继续各自读取原分区，Releases 仍使用一次有界 metadata 查询。宽、窄布局验证覆盖真实 Shell 路由和仓库组件中的重试与内容保留。移除两项由 producer 负责的重叠改动后，固定基线的 Windows 聚焦批次通过 192 项，1 项忽略，命令运行 98.0 秒，构建槽等待 23.0 秒。

PR #133 负责历史 `Latest` 与永久 `Unavailable` 的审查修正。PR 合入 `main` 的 `c3d7481` 后，只迁移了本任务的三个提交。整合测试保留了历史版本去除 `Latest` 和永久失败替换旧值的断言。此前在线成功的版本在瞬态重试失败后仍可见，提供一个局部 Retry，缓存反馈留给历史快照。协调者在迁移前的候选提交上完成五轮 Windows 阅读 fixture。
