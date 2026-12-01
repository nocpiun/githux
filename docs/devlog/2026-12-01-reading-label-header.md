# Issue/PR 标签和固定页头

基线 Shell 回归使用同一份带标签的 PR 快照，在同一窗口切换标签页。Conversation 的页头高 178px，Files changed 高 147.5px，标签行被省略（验证记录 `468d7a84-b8e7-4deb-9fbe-9f0eff1f88eb`）。列表也覆盖了共享胶囊的高度和侧边距。公开 PR `opanel-mc/opanel#598` 的 GitHub 元数据确认 `dev` 的颜色为 `af67c7`。

列表与详情通过同一个胶囊渲染入口，保留详情的水平内缩，统一文本行高及样式。两个 PR 标签页使用现有授权快照绘制固定页头。文件页仍在选中时读取，刷新文件页继续使用当前摘要。

回归通过正式 Shell 渲染窄窗页头，覆盖空标签行、单个标签、换行标签、摘要先于或晚于 Files changed 返回、diff 的首屏到末尾及刷新。列表与详情的测试测量渲染结果的高度和实际文字内边距，配色用例覆盖浅色、深色及中性回退。Windows 聚焦组通过 67 个测试（`a55da106-8584-4389-af74-0583017199fa`，构建槽等待 82.8 秒，命令执行 106.0 秒）。`cargo fmt --all -- --check` 和 `git diff --check` 通过。原生视觉验收随集成后的 `main` 进行。

[共享工作条目](../global-work-items.md#共享工作条目组件) · [Files changed](../pr-files-changed.md) · [公开 PR #598](https://github.com/opanel-mc/opanel/pull/598)
