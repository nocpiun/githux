# Issue 阅读在切换标签后的已结算状态

- 日期 2026-12-05，任务 `issue-reading-resume-state`，分支 `fix/issue-reading-resume-state`，基线 `9571410`。目标 main、首版 Milestone #1。
- 目标与状态：修复 Issue 详情在切换标签后仍显示已退役正文的问题，并保留正常已读页的来回切换体验。实现完成，待 PR 审查。

## 现象与基线

Proval 在 #197 的补充说明中指出：从已加载的 Issue 切走时，若拒绝清理正在运行，磁盘快照会被清除，但回到该标签时挂载的正文仍可见。合并 #204 后失效写盘不再受读取令牌阻挡，因此这份正文已不再对应该资源的真实结果。

静态核对 `main@9571410` 确认两条独立路径都会复现同一可见状态：

1. **回复在离开后才结算**（`shutdown_activity` → `cancel_all` 推进代次后）。拒绝已在数据层完成分类与丢弃，但 `finish_issue` 因代次不匹配返回 `false`，控制器仍保留旧正文；回来时 `issue_loaded == true`，`set_active` 不会重新读取，于是重放已退役正文。
2. **回复在离开前已入 inbox**。`shutdown_activity` 先 `cancel_all()` 再 `inbox.clear()`，排队中的 `Reply::Issue` 被整体丢弃，视图既无法应用它，也无从知道该正文已被退役。

两条路径都不涉及分页、pager、Files changed、Releases 或仓库列表缓存。

## 修改

- `src/data/issue_detail.rs`：`Refresh<T>` 增加 `retired`，表示这次回复已在数据层退役存储的读取（整页拒绝、`no-store`，或活动页的同类失效）。它独立于 `result`：取消后 `result` 是 `Cancelled`，而退役仍然是已确认事实。
- `src/ui/issue_detail/controller.rs`
  - 新增 `read_retired` 与 `needs_revalidation()`，只由 `Refresh::retired` 置位，不因普通取消或瞬时失败置位。
  - `finish_issue` / `finish_issue_comments` 在代次不匹配、以及匹配但结果为 `Cancelled` 的分支记录退役；成功读取清除该标记。拒绝与瞬时失败的既有处理不变。
  - `prepare_resume()` 只在该标记置位时把正文、活动、状态能力与授权戳一并清空，回到既有 loading/错误视图；否则完全不动已结算的读取。
- `src/ui/issue_detail/mod.rs`
  - `shutdown_activity` 先 `apply_replies` 结算已到达的回复，再 `cancel_all`；不再单独加锁 `clear()`，两次加锁之间到达的回复留给恢复时按既有代次过滤。
  - `set_active(true)` 先 drain 收件箱再 `prepare_resume()`，然后沿用原路径发起读取。
  - `render` 通过 `drain_inbox` + `revalidate_retired_reading` 处理标签保持活跃期间结算的退役回复；新请求用 `cx.defer` 发起，不在渲染中同步启动。
- 未改动取消语义、拒绝分类、缓存失效或任何其他页面的状态归属。

## 验证

合成 fixture（真实 `IssueDetailView` + 真实 `IssueDetailSession` + 一次性缓存），`RepoService::pause_reading_cleanup` 闸门让拒绝在分类后、写盘完成前暂停，用测试时钟控制 drain 定时器。

| 内容 | 运行 | 结果 |
| --- | --- | --- |
| 新增四项夹具（修复后） | `2def2fbc-7b73-461a-b235-e8d4bec9b440` | 4 项通过 |
| before-leaving 夹具在旧基线 | `583d617b-091f-43b9-8ec9-738f588c3e46` | 失败：`leaving must settle the queued denial instead of dropping it` |
| after-leaving 夹具在旧基线 | `583d617b` 同次运行 | 失败：`the retired reading is replaced by the revalidating view` |
| 格式检查 | `d6f65a26-3f20-4015-8880-0d97e09d246e` | 通过 |

四项夹具分别覆盖：已结算读取来回切换不重复在线读取（正文与活动请求计数不变）；离开后结算的整页拒绝不在返回时重现并可重试；离开前已入队的拒绝仍在离开时结算；瞬时失败继续保留带 **Cached** 标记的授权缓存读取。两项保护性夹具在旧基线也通过，说明其断言不是恒真。

未覆盖：真实 Windows 原生窗口与真实账户的交互验收；`/lib` 不存在，应用检查走 `--bin githux`。未改动分页与其他页面，因此未重跑那些用例。

## 后续

- `Refresh::retired` 目前只服务 Issue 详情视图；PR Conversation 有自己的会话状态，未在本任务范围内改动。
- 若将来把“退役即重验”扩展到其他阅读页，应复用同一 `retired` 事实，而不是再写一套判断。
