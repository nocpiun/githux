# Profile、Notifications 与搜索触底续读

基线 `d47fc326`。Profile 的 Repositories 和收件箱在滚到末行后仍显示分页按钮，搜索还把分页命令放进结果选择序列。以有后页的高列表为最小场景，滚动到末行后基线只在点击按钮或执行该命令时取后页。

Profile 的筛选仍对已加载仓库名称生效。末行可见或当前筛选未填满视口时沿用已验证游标。同一缓存代次可以离线续页。重复 ID 和没有匹配的中间页可以继续通过，失败后等待独立的恢复操作。返回 Profile 保留筛选与已加载数据。

Notifications 检查已测量的末行，避免把暂未测量的虚拟列表误认为已到底。保留同一收件箱的选中项和锚点，页尾留白在滚动内容内。浮层覆盖收件箱或 Profile 时暂停启动下一页，浮层关闭后重新检查可见视口。

Ctrl+K 共用同一追加机制覆盖六个 GitHub 类别。进度和 Retry 在结果之外，输入焦点和高亮随追加保留。用户更换查询、类别或账户时取消旧工作。产品行为见 [Profile](../profile-view.md#repositories)、[Notifications](../notifications.md#组件与挂载)和[全局搜索](../global-search.md)。

## 范围审计

- Issue 详情和 PR Conversation 留有 “Load more activity”。Releases 留有 “Load more releases”。这些入口交协调者核对归属。[Issue](../../src/ui/issue_detail/render.rs) · [PR](../../src/ui/pr_conversation/comments.rs) · [Releases](../../src/ui/repository/releases/view.rs)
- 通知铃铛、收起侧栏的 More 菜单、Local 搜索都进入同一个 `Route::Notifications`。搜索的 Local 项与远端六类共享浮层，只有远端类别拥有续页游标。现有页码查找由 `work_list_pager` 提供。[侧栏](../../src/ui/sidebar.rs) · [搜索](../../src/ui/palette.rs) · [页码导航](../../src/ui/work_list_pager.rs)

## 验证

以合成数据驱动实际 viewport。Profile 用例覆盖滚轮触发、后页失败后重试、筛选跨越无匹配中间页、返回已有滚动位置、缓存与他人公开仓库续读。Notifications 用例覆盖虚拟列表的键盘末行、Retry、选中与锚点、被搜索浮层覆盖及经 Local 重新进入。搜索用例覆盖键盘跨页、独立 Retry、空首屏、查询与账户切换。共享滚动用例检查完全裁剪的 viewport 和重新进入视口时的空列表。

Windows 聚焦测试 run `0ed97897` 通过 12 项，等构建槽 243.6 秒，运行 83.9 秒。较早 run `bd3b095f` 复现了检测层未贴合 Profile 视口以及测试缺少 Retry 的 Enter 松键。最终实现把检测层显式锚定到四边，测试使用完整的键盘激活序列。格式检查 run `78e2d72f` 和 `git diff --check` 通过。

Windows 原生探针 run `390ca5cd` 构建成功，等构建槽 1,083.4 秒，运行 117.2 秒。正式 Shell 使用合成账户和数据，通过定向 Win32 消息和 144 DPI 的 1650×990 客户区截图验证。

- Profile 从侧栏账号进入 Repositories。滚轮触发第二页 503，已有 Alpha 行保留。输入 `NEEDLE` 后点击 Retry，第二页成功但没有匹配，第三页自动加载。输入框仍显示原筛选。Overview 往返后，同一组 `needle-45` 至 `needle-48` 留在相同位置。滚至 `needle-59` 后没有第四页请求。
- Notifications 从侧栏铃铛打开。拖动滑块到底触发第二页 503，仍显示 15 条。Retry 追加到 30 条，首个完整可见项仍是 thread 07。继续滚至 thread 29 后没有第三页请求。
- 从标题栏打开全局搜索，选 Repositories 并输入 `demo`。方向键到第 20 条触发第二页 503，Tab 和 Enter 激活独立 Retry。追加后输入框、原滚动位置与第 20 条高亮均保留，方向键进入新页，滚动达到第 25 条。输入 `X` 开始新查询 `demoX`，请求日志显示新查询只读取首屏。

原生探针使用输入消息与合成数据。搜索快捷键打开、覆盖期间暂停请求、账户切换、缓存失权、其他类别与首屏不足由 GPUI 回归覆盖。截图和探针只保存在本地任务目录。

PR 审查期间，`main` 合入相对时间修复 #188（`66fbbb7`）。同步保留收件箱的相对时间与续读契约。新组合的 Windows run `de6198b6` 通过 89 项，覆盖相对时间、Notifications 的宿主、视图与数据用例，以及 Profile、搜索和共享视口回归。等待构建槽 0.2 秒，运行 87.8 秒。格式检查 run `209b4a7c` 通过。
