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
  - `drain_inbox` 在退役标记新置位时也视为一次变化，并调用 `revalidate_retired_reading()`：清空已退役读取、用 `cx.defer` 发起重验请求（不在渲染中同步启动），标签保持活跃时同样生效。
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

## 首轮审查后的修正（2026-12-05）

PR #211 的首轮自动审查提出一条成立意见：返回过快时，收件箱为空且没有新读取，已经派发但被取消的读取仍在跑；它排队的退役回复既没有 drain 定时器接收，`finish_issue`/`finish_issue_comments` 的代次不匹配分支又返回 `false`，因此不会触发重绘。原 fixture 在返回前就等到了回复，所以没有覆盖这个顺序。

修正为在视图内记录已派发但尚未应用终态回复的读取数（`outstanding_reads`），并把它并入 drain 的 pending 条件与 `set_active` 的重启条件；退役标记本身新置位也算一次可见变化。新增回归 `a_denial_that_lands_after_a_fast_return_still_retires_the_reading`：离开并立即返回后回复才结算，要求视图在没有额外用户动作时自行落到重验视图。

| 内容 | 运行 | 结果 |
| --- | --- | --- |
| 五项夹具（修正后） | `7705f397-cf3c-4d05-a212-8f25da0ec068` | 5 项通过 |
| 去掉 drain 修正后的快速返回回归 | `925d79ec-dd0e-4948-90ad-e8c90b3d53ff` | 失败（`the retired reading is dropped...` 断言） |
| 修正后格式 | `d0cccd20-9a51-43d6-b8be-2cf9eb82347a` | 通过 |
| 修正后全目标 Clippy | `a156aeaa-5d5c-4ee7-bead-5310b894ad19` | 通过 |
| 修正后全量应用测试 | `89a9d5d5-543e-43f8-86c5-34d21d0f7b16` | 1,990 项通过、9 项忽略、0 项失败 |
| 第二轮修正后六项夹具 | `6031db47-a4da-426e-86cf-1642ef4950f8`、`53733b82-be68-43f7-8d6b-eda23610f523` | 通过 |
| 第二轮修正后全目标 Clippy | `88e99b97-eba9-43ca-bd72-6c0fadab1f7b` | 通过 |
| 第二轮修正后格式 | `3debd86b-db78-423b-8b8d-c911fb0c663a` | 通过 |
| 第二轮修正后全量应用测试 | `f13ccd8b-7f3b-424e-bfbb-9534e5a478b4` | 2,013 项通过、9 项忽略、0 项失败 |

## 第二轮审查后的修正（2026-12-05）

第二轮自动审查以行内意见给出三条成立问题，均已修正：

1. **身份 `no-store` 未报告退役**：`retired` 原先只看 Issue 端点。仓库身份回复携带 `no-store` 时，`finish_issue` 会先丢弃已存的正文与活动再检查取消，于是该次回复是 `Cancelled` + `retired: false`，挂载中的标签仍保留旧阅读。现在 `finish_issue` 返回自己的退役结果，`refresh_issue` 把它并入 `Refresh::retired`；`identity_no_store_clears_the_reading_after_the_reader_leaves` 增加该断言（去掉修正后 run `d3f4f94c` 在该断言失败）。
2. **待写状态吞掉重验**：`prepare_resume` 原先直接清空退役标记。若状态写仍占用 Issue 读取，`begin_issue` 会拒绝这次重读，写成功后只安排时间线刷新，标签停在不可用页面。现在退役标记保留到 `begin_issue` 真正接受请求，`prepare_resume` 只丢弃内容并报告是否真的丢了东西；写成功后也会重试重验。
3. **drain 期间直接消费退役**：定时 drain 直接调用重验时同样受上面第二条影响。修正与第二条同一处，新增控制器级回归 `a_retirement_blocked_by_a_status_write_stays_pending_until_the_reload_starts`（去掉“保留标记”修正后 run `04ea9799` 失败）。

## 第三轮审查后的修正（2026-12-05）

第三轮自动审查确认前一轮的待写状态修正成立，并提出一条新的成立问题：状态写仍挂起时，每个 render 都经 `drain_inbox` 排队一次 `cx.defer` 重读；`begin_issue` 每次拒绝，但回调仍 `cx.notify()`，于是反复触发 render 直到写结算。

修正：`Controller::can_begin_issue()` 提供与 `begin_issue` 相同的准入判定；`revalidate_retired_reading` 只在准入时同步发起重读（不再 `defer`，重读自身负责通知），否则只返回“是否真的丢弃了可见内容”。无内容可丢时 `drain_inbox` 不再通知，写回复到达时由既有路径重试。

新增控制器级回归 `a_retired_reading_blocked_by_a_write_does_not_repaint_every_frame`：断言退役期间写占用读取时 `can_begin_issue` 为假、`prepare_resume` 只报告一次丢弃、退役保持 pending、写结算后重读被接受并接管退役（去掉“保留标记”修正后 run `07762c1f` 失败）。**重绘频率本身没有被状态断言覆盖**——单帧状态在修正前后相同，该项仅按代码路径核对，与自动化证据分开记录。

| 内容 | 运行 | 结果 |
| --- | --- | --- |
| 第三轮修正后 UI 详情夹具（六项） | `cc1287cb-94ca-4a83-b7bc-0b351d2134ea` | 6 项通过 |
| 第三轮修正后格式 | `b0ef683c-aced-4eab-8366-46f89fc1cdee` | 通过 |
| 第三轮修正后全目标 Clippy | `6abc726b-2270-4517-9fcb-51db18706851` | 通过 |
| 第三轮修正后全量应用测试 | `26880dfb-3b06-479c-b59c-b08434175ebc` | 2,013 项通过、9 项忽略、0 项失败 |

## 第四轮审查后的修正（2026-12-05）

第四轮行内意见为阻塞级：`retired` 原先在 `discard_reading` 之后无条件为真。若快速返回后新的一次刷新已替换写票据并发布成功，旧的清理会在 `put` 的票据校验处被拒为 `Stale`，实际没有删除任何快照；随后到达的旧回复仍把新读取标成已退役，自动重读于是覆盖刚发布的内容。反向顺序（新刷新只占票据后瞬时失败）会让旧快照留下并被重放。

修正：`discard()` 改为返回是否真的落盘（只认 `WriteOutcome::NotStored`），`discard_reading` 带回该结果；整页拒绝、身份 `no-store` 与活动失效三条路径都只在丢弃落地时报告 `retired`。新增回归 `a_stale_identity_no_store_discard_does_not_report_the_newer_reading_retired`：暂停旧清理后完成一次新读取，再放行旧清理，断言旧回复 `!retired` 且新读取仍可重放（去掉修正后 run `de16c0af` 失败）。同时采纳附加建议：被状态写阻塞的待重验显示加载态，而不是 “Issue could not be loaded”。

| 内容 | 运行 | 结果 |
| --- | --- | --- |
| 第四轮修正后全目标 Clippy | `471d9b2b-ff31-4c48-b927-ed8d954bc1db` | 通过 |
| 第四轮修正后格式 | `25770458-9a5c-4677-a8f2-4583fc5f4028` | 通过 |
| 第四轮修正后全量应用测试 | `0d226667-97b4-40e8-818e-1bfa97d1f04e` | 2,014 项通过、9 项忽略、0 项失败 |

## 第五轮审查后的修正（2026-12-05）

第五轮提出三条与缓存交接有关的阻塞意见，均已修正：

1. **只占票据的读取会挡住清理**：`begin_write` 在发布前就推进 slot revision。若新读取随后瞬时失败或被取消，旧清理的票据全部失效，而旧快照仍在，于是既不可清理又可重放。现在 `prepare` 同时记录它实际观察到的条目身份（`CacheLease::entry_id`），`discard_reading` 通过新增的 `CacheStore::discard_entry` 按条目身份删除：清掉旧表示，保留更新的一次发布。回归 `a_cleanup_still_retires_the_reading_a_newer_read_reserved_but_never_published`（去掉条目身份清理后 run `b0451513` 失败）。
2. **直接拒绝仍可能清掉更新的正文**：`refresh_issue` 原先用响应分类 OR 清理结果，取消的直接拒绝即便票据被拒也会报告退役。现在 `retired` 只来自真正执行的清理，成功发布后条目身份已变，观察条目不再存在，因此不报告退役；`a_stale_identity_no_store_discard_does_not_report_the_newer_reading_retired` 同时断言新正文（`Initial body republished`）是最新且仍可重放。
3. **活动 `no-store` 丢失退役信号**：该分支成功保存“去掉活动”的快照后返回 `(false, false)`。现在返回该保存是否落盘（作为退役），被取代的活动刷新也能让返回后的旧评论消失。

| 内容 | 运行 | 结果 |
| --- | --- | --- |
| 第五轮修正后格式 | `cbc97e7d-69bf-4e3c-bdae-6b83b9a507c5` | 通过 |
| 第五轮修正后全目标 Clippy | `b0f143f6-063f-41b4-88fa-05a345f40b79` | 通过 |
| 第五轮修正后全量应用测试 | `b65f12d5-a44b-41b5-886c-080c0ec1f7c1` | 2,015 项通过、9 项忽略、0 项失败 |

## 第六轮审查后的修正（2026-12-05）

第六轮行内意见：活动读取仍在用请求前预定的票据清理。若新的正文刷新取走该票据后失败或被取消，清理会丢失写入而旧活动不变；若正文刷新成功并把这批评论复制到新条目，旧活动同样留在磁盘上，且 `retired: false` 让返回后的旧评论继续显示。

修正：活动读取改为按**已保存活动的 collection** 清理（`retire_saved_activity`），不再只依赖票据。collection 在正文刷新复制活动时保持不变，而新的活动读取会生成新 collection，因此既能清掉被复制过去的旧活动，也不会误删更新的一次读取。回归：
- `a_no_store_activity_reply_still_clears_activity_a_newer_read_reserved_but_did_not_publish`（去掉按 collection 清理后 run `d7582294` 失败）隔离“只占票据未发布”这一条。
- `cancelled_no_store_activity_refresh_still_clears_saved_comments` 增加 `refresh.retired` 断言。
- `a_no_store_activity_reply_clears_activity_a_body_refresh_carried_forward` 覆盖正文刷新复制活动的顺序。**该夹具在只有票据清理时也通过**，属于结果层契约覆盖，不用于证明 collection 路径被走到；这一点在测试注释中写明。

| 内容 | 运行 | 结果 |
| --- | --- | --- |
| 第六轮修正后格式 | `9dbd2c16-8f59-47e8-be1f-1f72a9bcfca0` | 通过 |
| 第六轮修正后全目标 Clippy | `6b15cba2-f40a-4a12-a26f-f547d77990d5` | 通过 |
| 第六轮修正后全量应用测试 | `54254910-8697-4e94-a27f-912622ab283d` | 2,017 项通过、9 项忽略、0 项失败 |


## 仲裁后第七轮修正（2026-12-05）

协调者确认三条 Issue 正文/活动退役竞态仍属于本任务范围。修正了三处交接：

- `Refresh` 携带被退役阅读的 `ReadingScope.binding`。控制器只有在当前挂载仍显示该 binding 时才把旧回复转成重验，替换仓库身份的阅读不会被旧回复标记。
- Issue denial 的 entry fallback 会在旧写票据已经被取代、但旧快照仍存在时删除观察到的 entry。新正文已发布时 entry ID 已变化，因此保留新正文。
- 增加 `CacheStore::rewrite_entry`。活动 `no-store` 通过 `(key, entry_id)` 条件改写已发布 entry，保留 entry ID 和当前 slot revision，不会使正在进行的新正文写入变成 stale。缓存测试 `rewrite_entry_preserves_published_identity_and_newer_write_ticket` 覆盖该小型原语。

| 内容 | 运行 | 结果 |
| --- | --- | --- |
| 初始编译检查 | `84571b60-b4e7-4ab9-4b84bf8302ab` | 通过 |
| Issue 数据夹具 | `cff69dc5-4f07-4546-8cdf-5ffdf611c8e2` | 15 项通过 |
| 缓存 rewrite 原语夹具 | `ea4fc8dd-b43e-44b7-948b-5c9194c10c04` | 1 项通过 |
| 全目标 Clippy | `552c93a2-037a-4e27-a7d2-bad0ee41f8bb` | 通过 |
| 全量应用测试 | `9b44332f-3d18-404e-84df-a51d71b3887b` | 2,017 项通过、9 项忽略、0 项失败 |


## 第八轮审查后的微调（2026-12-11）

Proval 在 `ae535fd` 的新总结确认并发交接修正，唯一阻塞项是退役活动元数据分别调用两次 `now_ms()`。若系统时钟在两次调用间回拨，`verified_at_ms` 可能小于 `fetched_at_ms`，活动会继续保留。现在一次捕获时间同时写入两个字段，复用既有缓存校验规则。未增加时钟测试框架或时间依赖测试。

| 内容 | 运行 | 结果 |
| --- | --- | --- |
| 格式检查 | `6727dadd-a653-4750-81c0-cefb824ada98` | 通过 |
| 退役活动缓存原语 | `a7d29898-a803-4c48-a7d7-e40225d37347` | 通过 |
| Issue 退役夹具 | `8fad6e5b-9d1c-47c2-9ef2-8091f43707c1` | 通过 |
| 全目标 Clippy | `d4e8dfea-38ba-4eff-bd0a-a9d803e90dc4` | 通过 |
| 基线整合 | `origin/main` = `b25690df89df013a95b6c4b7b118f2ffefe54da8` | 已在本地合入 |

## 后续

- `Refresh::retired` 目前只服务 Issue 详情视图；PR Conversation 有自己的会话状态，未在本任务范围内改动。
- 若将来把“退役即重验”扩展到其他阅读页，应复用同一 `retired` 事实，而不是再写一套判断。
