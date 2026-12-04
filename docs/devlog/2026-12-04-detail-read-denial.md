# 详情读取的拒绝失效与阅读取消

## 现象与基线

在未修改的 `main@41df318` 上，PR Conversation 与 Issue 详情在**拒绝已到达、但失效写入尚未完成**时切换离开页面，会丢掉这次失效：

- `ConversationSession::forget_route` 先用 `session.check(&cancel)` 判断是否丢弃 route/body。`check` 同时检查读取取消令牌；用户关闭详情标签（`ConversationView::drop`）或切到其他页（Issue 详情 `set_active(false) → cancel_all`）都会取消该令牌。
- 于是 403/404/SSO 或 `StaleContext` 已经在 `refresh` 中分类为拒绝，但 `forget_route` 的取消检查让丢弃被跳过。route 与 body 仍留在持久缓存里，重新进入详情时 `cached()` 仍返回被拒绝的正文。
- 同一原因也存在于两个详情的活动读取 `refresh_comments`：`denied` 的 route/页快照丢弃被 `session.check(&token)` 挡住；Issue 详情正文的 `discard_reading`/`cache_commit` 也一样。

基线复现（不涉及分页、Palette、Settings 或仓库读取）：合成 PR Conversation 会话先在线保存正文与首屏活动，再让 `DENIED` 回复在失效 worker 暂停时取消读取令牌。旧门槛运行 `f3d50c50-9e55-452a-a73d-cd415a7e4108` 在断言 “the denied body and route must not replay after the reader switched away” 上失败——`cached()` 仍返回 `Original PR body`。活动读取的旧门槛运行 `3dbdd2ed-fdc9-47d3-9cdc-88a3e615b5cf` 让 PR Conversation 与 Issue 详情两个新用例同时失败。

## 保留的行为

- 401/403/404/SSO 与 `StaleContext` 等对该资源的明确拒绝继续清除已显示与已保存的读取；`no-store` 继续使对应持久页失效。网络、超时、5xx、限流与读取取消仍保留已授权快照。这是 [缓存策略](../cache-strategy.md) C4 与 [Issue 详情](../issue-detail.md)、[PR Conversation](../pr-conversation.md) 已写的契约。
- 取消仍可跳过普通刷新写：成功或暂时失败的读取在用户离开后不必继续落盘。
- 失效只丢弃本资源的 route/body（或活动页票据）；同一 PR 的无关读取、同账户其他 Issue/PR 与其他账户的分区都保持不变。

## 修改

- `src/data/pr_conversation.rs`
  - `forget_route` 不再接收读取令牌；只要求账户上下文仍有效（`verify()`）。取消、`no-store` 与拒绝的失效因此都会落盘，而陈旧账户分区不会被写入。
  - `refresh_comments` 只在没有失效内容时检查取消；`denied` 或 `no-store` 的丢弃先按授权戳校验，再执行。`denied` 仍取自实际读取结果，`Cancelled` 不会被当成拒绝。
- `src/data/issue_detail.rs`
  - `cache_commit` 增加 `invalidate` 区分：失效提交不受读取取消令牌限制，普通准备/保存提交保持原行为。`discard_reading` 与身份读取的 `no-store` 使用失效模式。
  - `finish_issue` 在取消检查之前先分类 `invalidate`，使已到达的拒绝仍执行丢弃，然后照旧把取消报告给调用方；无缓存绑定路径保持原有检查顺序。
  - `refresh_comments` 从原始响应而不是已叠加取消的结果计算 `invalidate`，并把该标志传给提交。
- 回归闸门：`RepoService` 新增 `#[cfg(test)]` 的一次性 `ReadingCleanupProbe`（与既有 `PreparationProbe`/`RejectionProbe` 相同做法），让测试在拒绝已分类、丢弃尚未写出时取消读取。生产构建不包含该字段与方法。

## 验证

| 内容 | 运行 | 结果 |
| --- | --- | --- |
| 旧门槛 PR Conversation 正文回归 | `f3d50c50-9e55-452a-a73d-cd415a7e4108` | 失败，`cached()` 仍在切走后返回被拒绝正文 |
| 旧门槛两个活动回归 | `3dbdd2ed-fdc9-47d3-9cdc-88a3e615b5cf` | 两个用例失败 |
| 修复后四个新回归 | `3e598746-2731-4467-a6ca-89460184a922` | 4 项通过，包含无关 Issue 详情仍可重放 |
| 格式检查 | `9fa9b5a3-c483-4880-9450-c26facc0b22c` | 通过 |
| 全目标 Clippy | `58e0a30a-7496-4314-a5f4-ae0b48d46262` | 通过（首次 `412dd520-6b74-4d2b-87e5-efb45cafc38b` 因测试闸门的 `let_unit_value` 失败，修正后通过） |
| Windows 全量应用测试 | `3c95901f-e661-4fa1-b1ec-32e4d77d2652` | 1,931 项通过、9 项忽略、0 项失败 |

## 首轮审查后的修正（2026-12-04）

PR #204 的首轮自动审查提出三条非阻塞但成立的行内意见，均已修正（15:10 的 Proval 正文总结的是同窗口合入的 #206 改动，等待器标为 `unverified_bot_message`，未当作本 PR 的通过依据）：

1. **账号上下文检查**：`pr_conversation::refresh_comments` 的失效分支只看了授权戳，丢掉了 `session.check` 里的当前账号校验。现在与 `forget_route`、`issue_detail::cache_commit` 一样，在 `credential_commit` 锁内先 `verify()`，并把锁保持到丢弃完成；切换账号（选择代次变化）不再删除仍授权的旧分区 route。
2. **活动 `no-store` 清理**：Issue 详情活动的取消绕行只覆盖了整页拒绝，没有覆盖 `no-store` 的“清空已存活动”。`cache_commit` 的失效绕行标志现为 `invalidate || no_store`，闭包里仍只在 `invalidate` 时丢弃整个读取。
3. **身份读取 `no-store`**：`confirm_repository` 之后先检查取消，再执行身份 `no-store` 的丢弃；取消会跳过这次清理，旧正文与活动仍可离线重放。现在身份 `no-store` 的丢弃放在取消检查之前，仍要求当前账户与授权戳有效，之后照旧报告取消。

补充回归：`account_selection_change_keeps_the_previous_partition_reading`（清理期间切到另一账号，切回后旧分区正文与活动仍可重放）、`cancelled_no_store_activity_refresh_still_clears_saved_comments`（取消的 503 `no-store` 活动刷新仍清空旧活动、正文保留）与 `identity_no_store_clears_the_reading_after_the_reader_leaves`（身份 `no-store` 已观察后取消仍清除正文与活动）。身份用例在修正前的探针布置下运行 `dec2b584-5c54-4f03-a838-70c547d6bfbd` 失败于“仍可重放”断言，修正后 `393a3b3a-97f7-4192-9306-f9b497f6dd95` 通过。

| 内容 | 运行 | 结果 |
| --- | --- | --- |
| 修正后全量应用测试 | `7fbef216-4f6a-48f6-b343-a76e103dfa99` | 1,933 项通过、9 项忽略、0 项失败 |
| 修正后格式 | `447e50c6-0115-465f-bd23-7130991ce287`、`bbd4a2df-2c4d-4d2d-ad27-f7cef5af71d2` | `cargo fmt --all` 与 `--check` 均通过 |
| 修正后全目标 Clippy | `a0326f1c-d253-4f23-9619-0ae458c0dc27` | 通过 |
| 合入 `main@5db3bbd` 后的全量应用测试 | `7ba2ccb6-a463-43c4-8ae9-a4d0b2a3fb2d` | 1,933 项通过、9 项忽略、0 项失败 |
| 身份 `no-store` 回归（修正前） | `dec2b584-5c54-4f03-a838-70c547d6bfbd` | 失败，旧正文仍可离线重放 |
| 身份 `no-store` 回归（修正后） | `393a3b3a-97f7-4192-9306-f9b497f6dd95` | 通过 |
| 第三轮修正后全量应用测试 | `c6dc445f-5eb8-4270-84c2-a8684987fa50` | 1,934 项通过、9 项忽略、0 项失败 |
| 第三轮修正后全目标 Clippy | `eef61b1f-101d-4ad9-8dc2-894156f4b3e3` | 通过 |
| 第三轮修正后格式 | `f511327e-f47c-4b05-84ef-9803782eba42` | `cargo fmt --all` 通过 |

四个回归分别覆盖：PR Conversation 正文、PR Conversation 活动、Issue 正文、Issue 活动。PR 正文用例还断言同一账户中另一个 PR 的已授权正文仍可离线重放；Issue 正文用例断言同一仓库另一个 Issue 不受影响。

## 边界与交给协调者

- 拒绝落到磁盘前若账户本身已切换或关闭，`verify()` 为假，失效仍会跳过。这是账户上下文与缓存分区一致性的另一条约束（替换/移除由账户生命周期任务拥有），不是本次“取消覆盖失效”的原因；本次没有放宽它。
- 被拒绝 PR 的活动分页条目在 route 失效后不再可达，但仍留在存储中等待普通 LRU 淘汰；没有新增物理删除机制。
- 检查可选评论增强时确认：PR 详情活动页的 review reaction 增强错误被有意忽略，因此增强失败不会把整页判成拒绝，也不会误删快照。但 main 上增强请求返回 401 时不会记录凭据拒绝（`reject_credential` 只看整体时间线结果）。这是**另一条独立原因**，属于凭据生命周期/重验范围，本 PR 不修改，交协调者决定任务归属。
- 未使用旧 PR #195 的 `ReadingAccess` 全局子系统、持久删除失败机制、分页预取、Palette 或 Settings。
