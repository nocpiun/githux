# 全局 Issues/PR 邻页预取（global-search-prefetch）

更新：2026-12-04。任务 `global-search-prefetch` 把 #195 中的两条全局 Search 路线转成本任务的独立 PR；共享的 `PagePrefetch`、`PageHistory` 扩展和 HTTP 响应辅助仍由 #195 保留。开发期先在共享 `feat/numbered-neighbor-prefetch` 分支上移除并转出全局 Search 路径；#195 已 squash 合入 main（`6621d24`）后，本 PR 直接以真实 main 为父，只叠加全局 Search 自己的改动。

## 交付范围

- `src/ui/global_work_items/`：控制器、视图、测试。邻页窗口（首页预热 3 页、已确认末页回退 3 页、中间页两侧各至多 2 页），就绪或在途的相同 cursor 直接复用，只有当前页没有可复用结果时才显示加载；选择、焦点和每页滚动位置保留。
- `src/data/work_items.rs`：账户级投机预算、服务器 `Retry-After` 与低配额保留区的区分、已确认 401 走既有 `credential_rejected`。
- `src/github/work_items/`：单页读取返回 rate-limit 头和 `reusable`，并在取消检查之前记录已分类的 401。
- `src/domain/work_item.rs`：`WorkItemPage::reusable`（响应 `Cache-Control: no-store`）。
- `src/bin_support/work_items_fixture.rs`：合成 fixture 的测试开关（no-store 页、仅 Next、总数、单页总数、held 页、失败页）。
- `docs/global-work-items.md`：预取窗口、范围收缩/再增长、partial 回复、401 与速率等待的契约。
- 另有两处最小配套：`src/github/search.rs`（`response_error` 改为 crate 可见）与 `src/data/mod.rs`/`accounts.rs`（`work_item_search` 字段与初始化）。共享 `src/ui/work_list_pager.rs` 不再修改：已读页选择器与页码共用同一 `PageHistory::allows` 范围，测试通过 `history.allows`/`contains` 与 `go_to_page` 复核，不依赖私有选择器。

## 首轮真实 main 审查（7423599064）的处理

- **401 头先于 body 取消交付**：改由 #195 已进 main 的 `PageTransport::recording` 在传输层观察，`RepositorySession::read_recording_rejection_with` 在取消交付后仍记录拒绝并保留 permit 直到写入完成；数据层不再依赖适配器内的私有观察对象。
- **空闲兄弟列表主动撤下**：账户 rejection generation 是全账户共享的内存值；视图在渲染时启动 250ms 的内存 tick，发现代次失效就撤下已读行、预取页和 pager，无需点击、resize 或重新进入。回归先断言“无外部事件也撤下”，再做 resize/re-entry。
- **完整 Next-only 回复修正过时 Last**：`Controller::finish` 对 definitive 且无 Last 的回复清空旧 Last，并用该回复自己的 `total_count`/`per_page` 重设页上限；重读第一页后只保留仍有真实 cursor（transient cursor 或已验证 Next 链）的页可选，被排除页不再出现在 pager。
- **排队请求在发包前复查冷却**：网络 permit 由共享读取路径在调用读取闭包后才释放；闭包内再次检查同账户 `Retry-After`，所以排队期间新记录的等待窗口同样生效。
- **429 使用实际 reset**：无显式 `Retry-After` 时按 `x-ratelimit-reset` 计算等待秒数；显式 `Retry-After` 仍优先；低配额保留区仍只限制投机预取。

## 第二轮真实 main 审查（7425918255）的处理

- **监听器生命周期**：活动结束时清空 watcher 句柄，并用 `access_watching` 记录循环是否仍在运行；暂停后的列表恢复时会重启，不会把已结束的任务当成仍在监视。
- **只推进一次拒绝代次**：401 只由共享读取路径（`PageTransport::rejected`）记录一次；删除了数据层重复调用。
- **主额度 reset 不缩短次级节流等待**：只有 `remaining == 0` 的耗尽桶才用 `x-ratelimit-reset` 计算等待；次级节流保留显式 `Retry-After` 或 60 秒回退。
- **终结回复收紧上限**：完整且无 Next 的回复把页上限压到该页，早先 Next-only 回复的上限不再让缩到两页的列表继续打开保留的第 5 页。

## 第三轮审查（4807511903）的处理

- **旧预热回复不得回滚已确认上限**：只在 `apply_result` 里比较 `history.page_limit()` 不够——新回复“重申”同一上限时差值不变，旧 ready 页仍会写回更小的计数（4807511903 给出 120→123 的反例）。因此给每个 `Request` 和每个 ready 项带上读取时的 `range_revision`：控制器每次接受了属于当前代次的范围证据就推进它；代次更早的回复只贡献行（以及它自己验证过的 Next，仍受当前上限约束），不改写 `last`、`total_count`、警告或页上限。行不经克隆，复用原 `cancel_prefetch` 处理拒绝与 `last` 变化。
- **回归**（均在移除对应逻辑时先跑出必败）：
  - `a_shrinking_range_retires_a_ready_page_read_under_the_older_count`：`last` 始终为 `None`，120 条确认终页 4 后，旧的 ready p2 不得把上限写回 5（未修复时 `page_limit` 期望 4 实得 5，run `7109fa55`）。
  - `a_reaffirmed_range_survives_opening_a_page_warmed_under_a_smaller_count`：120 条预热的 p2 在计数回到 123 并确认 5 页后，打开不得缩回 4（禁用代次检查时 `page_limit` 期望 5 实得 4，run `d8b92f50`）。
## 第七轮审查（1d54274 轮）的处理

- **规划前先淘汰过期 ready 页**：完成时丢弃过期回复已修好，但 ready 缓存里代次更旧的页仍占着窗口槽位：规划会跳过它，点击 Next 又因代次不符被拒而退回前台读取。现在 `plan_prefetch` 在规划前按代次淘汰 ready 项，让新窗口重新预热该页。回归 `a_ready_page_from_a_superseded_range_is_warmed_again`：页 3 在四页范围下预热完成后打开页 2（范围变五页），再打开页 3 复用新预热结果、不再追加请求（移除淘汰时必败：页 3 被重读，run `9b4f160e`）。
- 验证：`cargo fmt --all` → `b116999a`，`cargo clippy --locked --all-targets -- -D warnings` → `4da3c332`，`cargo test --locked --bins --tests work_items` → `44931f28`（65 passed），`cargo test --locked --bins --tests` → `5a546b63`（通过）。

## 第六轮审查（4d104c6 轮）的处理

- **过期投机回复保留当前预取窗口**：完成时不再 `prefetch.stop()`，而是丢弃该回复后按当前代次重新 `plan_prefetch`；`plan_prefetch` 也会取消代次不符或新窗口不再需要的 warming。这样旧页 3 的回复到达时，新窗口仍要的页 3 会继续预热，点 Next 不必退回前台读取。
- **验证**：`cargo fmt --all` → `b49d9f0f`，`cargo clippy --locked --all-targets -- -D warnings` → `fef45b4d`，`cargo test --locked --bins --tests work_items` → `144213b3`（64 passed）。
- **观察到一次与本改动无关的既有 flake**：全量 `--bins --tests` 在 `app::pages::tests::work_item_titles_keep_issue_and_pull_request_destinations_distinct` 报 “activity on githux-network-198 … test scheduler is running on …”，run `1b249385`；该用例单跑 3 次全过（`5139ce60`、`325b2a9e`、`810ecd7c`），全量重跑通过（`5d6c16fc`）。属既有 GPUI 跨线程唤醒抖动，未在本 PR 修改该路径。

## 第五轮审查（eb7ba2f 手动触发轮）的处理

- **完整回复可以替换保留的 Last**：原先用累积 `partial` 判断，导致一次 incomplete 之后所有完整回复都无法更新 Last（页 6 被滤掉）。改用本条回复的 `complete_reply`；`an_incomplete_reply_keeps_the_confirmed_last_as_a_direct_target` 仍通过，partial 范围内 Last 保持。
- **in-flight 提升也检查代次**：promotion 现在要求 warming 请求的代次等于当前代次；过期的投机回复在写 prefetch end 前丢弃，并让等待中的 promoted 请求重新规划。
- **冷却只在 read 闭包内记录**：删除外层重复记录，本地等待错误不再延长服务器冷却。回归：`a_queued_search_rechecks_the_account_cooldown_before_sending` 追加断言，被阻塞的读取会报告剩余等待但不延长已记录 deadline。说明：双重记录的延长只有毫秒级，无法写出一条稳定必败的断言（`9de90cb9` 证明该断言对毫秒级延长不敏感），因此这是代码层面的修正而非必败回归。

## 第四轮审查（手动触发轮）的处理

- **incomplete 回复保留已确认 Last**：先前收到 non-`ResultLimit` partial 时清空 `self.last`，即使 `page_limit` 仍是 5，第 5 页也会从 pager 的直达目标里消失。现改为保留早前完整回复确认的 Last；回归 `an_incomplete_reply_keeps_the_confirmed_last_as_a_direct_target`（移除该分支时必败：期望 Last=5 实得 None，run `6bf85ad2`）。
- **只在范围证据变化时推进代次**：每个完整回复都推进代次会让连续打开两个预热页时，第二个被误判过期而重新请求。现仅当 `page_limit` 或 Last 页发生变化时推进；回归 `consecutive_warmed_pages_need_no_extra_reads`（无条件推进时必败：预热页 4 被重读，run `f7c323b8`），覆盖 `74fafc6` 时 `a_shrinking_range…` 与 `a_reaffirmed_range…` 两个方向仍然通过。
- **冷却在 read 闭包内发布**：服务器 `Retry-After` 现在于共享读取仍持有 permit 时写入预算，等待中的读取无法在 permit 释放与记录之间穿过检查。该调度窗口无法在测试里稳定复现（多线程版也不必然失败），因此保留代码修复而不声称有必败回归；`a_queued_search_rechecks_the_account_cooldown_before_sending` 改为双线程运行时以覆盖真实并发路径。

- **只有在完整回复时才推进代次**（74fafc6 审查）：non-definitive 的重读（如 `IncompleteResults`）不改变已确认范围，因此也不得推进代次；否则同范围内预热的页会被误判为过期。回归 `an_incomplete_reread_keeps_pages_warmed_under_the_same_range`：页 2 为 no-store 且重读返回 IncompleteResults 后，仍复用预热页 3 及其已验证 Next（移除 `if definitive` 时必败：页 3 被重新请求，run `cd74a51c`）。
- **过期终页不结束更宽的范围**：代次过滤已使旧终页成为 cache miss 并重新请求，重新读到的回复按当前范围判定；审查给出的“旧终页结束列表”在实现中不成立，故不保留额外分支（曾加后无测试可证其必要性，已删除）。
- 验证（第五轮后）：`cargo fmt --all -- --check` → `044e29a3`，`cargo clippy --locked --all-targets -- -D warnings` → `4629497a`，`cargo test --locked --bins --tests work_items` → `28d6544d`（64 passed），`cargo test --locked --bins --tests` → `426e4163`（2014 passed / 0 failed / 9 ignored）。

## 相对 #195 本批处理的审查意见

- **#195 7418706002 / partial 回复不撤销已确认范围**：`Controller::finish` 只在本次回复的分页信息完整（除 `ResultLimit` 外无 partial）时才改写 `history` 的页上限；`update_continuation_eligibility` 对 partial 首页保留原上限。已访问但被排除的页不再出现在页码与已读页选择器中，也不能打开；范围再次变大时，保留的行与滚动位置无需重新请求即可恢复。回归：`a_partial_search_reply_keeps_the_confirmed_range_and_its_excluded_pages`，以及保留的 7c4307e `next_only_search_reuses_its_continuation_after_shrinking_and_regrowing`。
- **#197 7418433850 / 401 走既有拒绝代次**：不再使用 Search 私有的 `access_generation` 计数。`WorkItemSession::can_publish` 直接复用 `RepoService::can_publish_repository_list`（即 registry 的 `credential_rejection_generation`）。已确认 401 由传输层观察并经共享读取路径在交付前记录，因此丢弃或取消的回复不会让旧行继续可发布（首轮审查后改走 `PageTransport`，见下节）。视图在渲染、翻开已读页、键盘/点击打开行和导航前复查该代次，并撤下已读行、预取页和页码地址。`403`/SSO partial 仍是资源级：只停止本列表的投机预取，不动账户凭据。回归：`a_confirmed_search_401_withdraws_rows_and_warmed_pages_from_every_global_list`、`a_confirmed_search_401_retires_the_captured_credential_for_every_reader`。
- **#197 7418433850 / Retry-After 与低配额**：预算拆成 `retry_after`（服务器已要求等待，前台和投机请求都等待，前台返回 typed `RateLimited` 而不发请求）和 `reserve`（仅来自限流头，只暂停投机预取）。回归：`a_server_retry_after_stops_foreground_and_speculative_search`、`a_low_search_quota_reserve_only_stops_speculative_prefetch`。

## 验证

全部 Cargo 命令经 `node scripts/verify.mjs`：

- `cargo fmt --all` → run `b983ae80`
- `cargo clippy --locked --all-targets -- -D warnings` → run `7117ec89`
- `cargo test --locked --bins --tests work_items` → run `1c02e507`，52 passed / 0 failed（含 `data::work_items` 的 6 个预算/拒绝测试与 `ui::global_work_items` 的 35 个挂载列表测试，例如 401 撤下、partial 范围、Next-only 收缩/再增长、已读页选择器）
- 移植到真实 main（`6621d24`）后重跑：`cargo fmt --all -- --check` → `1208b8f8`，`cargo clippy --locked --all-targets -- -D warnings` → `a2c6e07c`，`cargo test --locked --bins --tests` → `0e0e599b`（1987 passed / 0 failed / 9 ignored，含 52 个 Search 相关用例）。
- `cargo test --locked --bins --tests`（全部，父提交 `aca7b03`）→ run `ff573036`，成功。挂载视图测试随主应用二进制运行，不依赖 example。
- 单独执行 `cargo test --locked --example global_work_items ui::global_work_items`（run `6623436c`）失败于既有 example 装配：该预览目标没有 `crate::platform` 模块，而 `src/ui/work_item_visuals.rs` 的测试路径引用了它。本任务未改动该文件或 example，主应用 `--bins --tests` 路径不受影响；已把 `docs/global-work-items.md` 中过时的“视图测试必须经 example”语句改为说明挂载路径。
- 后续最终检查与 CI 结果在 PR 上记录。

## 边界与后续

- 本 PR 以官方 #195 头为父，只含 13 个全局路径 + `work_list_pager.rs` 的测试选择器；不重写共享预取/分页辅助。等 #195 squash 合入 main 后由执行者 rebase 到真实 main、重跑 CI 与审查，再由协调者 squash 合并。
- 401 记录复用现有凭证拒绝通道；一次跨读取的拒绝会让两个全局列表撤下内容，恢复靠重新验证或更换 PAT 后的新 session。Search 仍无数据库离线缓存。
- UI 测试覆盖 GPUI 测试平台上的真实挂载列表（点击、键盘、滚动位置），不替代 Windows 原生输入与真人手感的复测。
