# PR Files changed 邻页预取拆分

- 日期：2026-12-04（Asia/Shanghai）；任务 ID：`pr-files-neighbor-prefetch`；执行者：基层 Agent；状态：已重定位到真实 main，等待该 head 的 CI/Proval 与合并。
- 基线：`main@5db3bbd` 建立，先在 #195 收窄分支上堆叠；#195 squash 合入 `main@6621d24` 后，本任务的提交已重定位到真实 main，并随 #207 等后续合入再次重定位到 `main@9571410`；PR [#208](https://github.com/nocpiun/githux/pull/208) 目标分支为 `main`，只含 9 个 Files changed 文件。工作源为 `5d70992`，不是已被取代的 `9bfd639`。

## 改动与决定

- 背景：#195 把五条编号列表的邻页预取收窄为一个 PR，Files changed 作为第五条入口拆到本任务独立交付；共享页窗口、`denies_read` 与 `no-store` 判定继续由 #195 持有，本任务不复制 helper，也不改其它四条路线。
- 端口范围：`docs/pr-files-changed.md`、`src/bin_support/pr_files_fixture.rs`、`src/bin_support/pr_files_tests.rs`、`src/data/pr_files.rs`、`src/github/pr_files/mod.rs`、`src/ui/pr_files/mod.rs`。逐文件取 `5db3bbd..5d70992` 的累计差异；除这些文件外不改动基线。#195 在 `03208d3` 撤回了 Files changed 相关文件与 `docs/pr-files-changed.md` 的预取段落，本任务作为该 head 之上的单个提交把这六个文件补回；`docs/repository-browser.md` 的邻页预取段落仍由 #195 持有，Files changed 不在其列举范围内时由后续 main 整合统一，本任务不重复修改共享段落。
- 行为：首次进入 Files changed 只读首页；随后用已验证的连续 `Next` 链接按 `PagePrefetch` 窗口读取邻页（首页预热后三页、确认末页预热前三页、中间页预热两侧各两页，且不越过已确认末页）。后台预取不显示加载指示，`is_loading` 只看前台读取；点击已就绪或同地址在途页时复用该读取，当前页保持到目标页返回。后台读取被明确拒绝访问时清空可见补丁并按首页失败处理，普通失败只结束预取窗口。`no-store` 补丁不留存，离开后重进会重读当前页；离开标签取消在途预取。现有 diff、选择和账户隔离路径保持不变。
- `src/github/pr_files::Page` 增加 crate 内 `reusable` 字段（来源为响应是否禁止存储），`FilesSession` 的访问拒绝改用 #195 的 `RepositoryError::denies_read`，与 main 里 `is_files_access_denial` 的判定集合一致。
- 审查轮修正（Proval 7416798882，仅 Files changed 传输）：① 已完成的展开访问拒绝会在页面/文件转换前先结算（`Expansion` 新增交付槽，`load`/`refresh`/`show_page`/`set_active` 在取消前消费拒绝），不再因缓存导航丢弃拒绝而保留已被拒绝的补丁；② `Next` 遇到已完成的背景失败时丢弃该结果并启动新的前台读取，不再把旧 503 显示成无人重读的 Retry；③ 刷新失败停留在 `no-store` 页后切换标签会保留第一页 Retry，不再静默重读旧页号。相应回归：`files_changed_cached_navigation_settles_a_queued_expansion_denial`、`files_changed_starts_a_fresh_read_after_a_completed_background_failure`、`files_changed_keeps_the_page_one_retry_when_leaving_a_stored_page`。同名编号注：7417158586 的条目属全局/仓库列表，已由协调者归 #195 owner，本任务未改动。
- 测试过滤修正：`files_reopens_the_active_only_page_after_next_fails` 改名为 `files_changed_reopens_the_active_only_page_after_next_fails`，使文档中的 `files_changed_` 过滤真正覆盖它。
- 第二轮审查修正（Proval 7418633843）：① `select_ready_or_read` 在取得已完成的背景回复时先把明确拒绝交给现有拒绝路径，不再当成可重试的普通失败；② `Expansion::settle` 在同一发布锁下取消并取走结果，关闭“取槽后才取消”的窗口；③ 失败状态记录 `PageRequest::refresh` 意图，只有 Refresh 的第一页失败会在离开标签后保留 Retry，失败的 Previous 仍清除并且重开旧 `no-store` 页；④ 文件导航器选择文件时也先结算已到达的展开拒绝。
- 对应回归：`files_changed_reopens_the_stored_page_after_a_failed_previous`、`files_changed_selecting_a_file_settles_a_queued_expansion_denial`，并保留第一轮的三个用例。
- 第三轮审查修正（Proval 7419277882）：Retry 按失败操作本身分派。`load(1)` 在存在第一页失败时不再一律调用 `refresh()`：显式 Refresh 失败继续重发刷新并保留 `refresh_failed`，Previous 等页导航失败走 `retry_page` 重发普通页读取，因此第二次 Previous 失败仍按导航失败处理。fixture 的第一页故障改为持久 `first_files_status`（测试结束时复位），避免推测性预热请求吃掉前台失败；Previous 场景改为“失败 → 点击渲染的 Retry 再次失败 → 只离开/返回一次并重开第二页”，Refresh 场景保留连续两次失败后仍保留第一页 Retry。
- 该轮回归证据：最终用例与全部过滤用例在修正后通过（单测 run `ec62a3e0-7a63-4766-83f6-304e91914566`，全部 29 项 run `06ae4bfc-0554-4775-9ecd-84fc887027b0`）；中间版本的重试用例在旧 `load(1)` 实现上超时（run `d3b5f77b-ba75-4e4f-85ed-66ccaa8de067`），最终用例未再重复长时间红编译。
- 第四轮审查修正（Proval 7421268990）：把失败意图放在 UI 分派边界，而不是 `load` 的状态分支。分页 Previous/Next/页码按钮始终导航（清除失败意图），只有失败横幅的 Retry 调用 `retry_failed` 按存储的失败操作重放（Refresh 重发刷新，导航失败重发普通页读取）。为 Previous/Next 按钮加与 Retry 相同的 `debug_selector` 包装层，供渲染控件回归命中；失败横幅闭包中不再使用的页号改为 `_`。
- 该轮回归：`files_changed_previous_after_a_failed_refresh_keeps_navigation_intent` 覆盖“no-store 第二页上 Refresh 失败 → 点击渲染的 Previous 再次 503 → 只离开/返回一次并重开第二页”；保留 `files_changed_reopens_the_stored_page_after_a_failed_previous`（渲染 Retry 重放导航失败）与 `files_changed_keeps_the_page_one_retry_when_leaving_a_stored_page`（渲染 Retry 重放 Refresh 失败）。单次过滤运行 30 项通过（run `0de20c5c-805e-441b-988f-4eac10cdddfc`）。
- 第五轮审查修正（Proval 7424158844）：`FilesSession` 复用 main #195 的列表发布门禁（`RepoService::can_publish_repository_list`），新增 `can_publish_pages`；`FilesView` 在 `load`/`show_page` 前以及绘制已显示页面前检查它，一旦同账户 401 已被记录，就丢弃内存页、预取回复与在途请求并回到第一页，只有新授权才能重新读取。`verify()`/`is_current()` 语义不变，分类后的 401 本身仍可交付，正常恢复路径保留。
- 回归：`files_changed_never_shows_a_warmed_page_after_a_credential_rejection` 在合成传输上预热第二页、用同一个已捕获 context 记录拒绝，断言 `is_current` 仍为真而发布门禁为假、点击预热页不显示也不发起请求、重新绑定新授权后恢复显示第一页。按 Proval 7422885512 的建议，Refresh Retry 用例还断言该次点击恰好新增一次第一页请求。
- 本轮验证：`files_changed_` 31 项通过（run `324837d5-d8c8-42e8-983b-cbd21c9542ef`）；`cargo clippy --locked --all-targets -- -D warnings` 通过（run `4bc375a2-3ec8-49ff-91f6-000562978000`）；`cargo fmt` 已运行。
- 第六轮审查修正（Proval 7424158844 后续两条）：① 增加 `FilesSession::recapture` 与视图内 `recapture_session`，Refresh 和分页点击在发布门禁为假时先为同一账户/PR 捕获新授权再读第一页，不再依赖 Shell 重挂载或直接 `rebind`；② `finish_read` 在存储任何成功回复前复查发布门禁，被拒绝的旧读取成功结果直接废弃（分类后的拒绝仍按访问失败结算），`prefetch_next` 也不再启动新预取。
- 回归：`files_changed_never_shows_a_warmed_page_after_a_credential_rejection` 改为通过渲染控制/`refresh` 恢复，不再直接 `rebind`；新增 `files_changed_does_not_publish_a_page_read_before_a_credential_rejection` 覆盖“第一页仍在显示、第二页在途时记录拒绝”的成功回复被废弃且不继续预取。
- 第七轮审查修正（Proval 7425759941）：① 恢复路径在采用新授权前先退役旧补丁、预取缓存与选中项，替换读取即使暂时失败也不再露出已退役的私有补丁；② `recapture` 现在把新捕获的 `RepositoryReadContext` 与原 context 比较，账户切换后拒绝返回旧 PR 标签的会话（`StaleContext`）；③ `load` 的退役与恢复合并为一次动作并固定重新读取第一页，不再停留在空面板或旧页码。Proval 附加建议也一并处理：持有第二页的回归改为返回可复用的 200 加第三页链接，实际覆盖成功回复被退役且不再链式预取。
- 本轮验证：基于 `main@9571410` 重定位后 `files_changed_` 33 项通过（run `fd8d321e-1a0e-43e6-9451-df567d6ff2ca`）；`cargo clippy --locked --all-targets -- -D warnings` 通过（run `45d9d7b3-2d23-49a3-b66c-49f9837f5469`）。
- 设计依据：[PR Files changed](../pr-files-changed.md) 的阅读与预取段落、[仓库浏览的邻页预取](../repository-browser.md#邻页预取)（由 #195 提供）。规则本身由 #195 维护，本任务只接入 Files changed 消费方。

## 验证

- 第二轮修正后在 `c177bcd` 上重跑 `node scripts/verify.mjs -- cargo test --locked --bin githux files_changed_`：29 项通过、0 失败（run `688c800a-d704-47b5-8bdf-26daa6832285`，含两轮共 10 项新增/改名用例）。
- 审查修正后在 `c177bcd`（#195 当前父提交）上重跑 `node scripts/verify.mjs -- cargo test --locked --bin githux files_changed_`：27 项通过、0 失败（run `c29e8336-10e8-4bf8-b2fe-6414c69bbf43`，含本任务新增的 8 项用例并覆盖改名后的重开用例）。源码修正前仅新增用例失败：`files_changed_cached_navigation_settles_a_queued_expansion_denial` 与 `files_changed_keeps_the_page_one_retry_when_leaving_a_stored_page`（run `b5e1a6b5-10bf-4d6a-92cf-c376a3b8d014`），修正后全绿。
- 端口后在 `03208d3` 上的早前运行与临时组合结果保留为历史参考：23 项（run `d51cbde4-41ff-4e20-bd4c-2413eccf3c2d`）与临时组合（run `0a95189e-b4ef-4c5e-851a-fea74ede92be`）。
- `cargo clippy --locked --all-targets -- -D warnings` 通过（run `1036b84c-f672-415f-8860-86f70a9c9a24`）；本次仅改动测试与文档后以 `cargo fmt` 规范格式并在推送后依赖最新 head CI。
- 新增回归：`files_changed_promotes_a_pending_neighbor_and_keeps_the_previous_page`、`files_changed_clears_visible_patch_when_a_speculative_page_is_denied`、`files_changed_consumes_a_completed_denial_before_leaving_the_tab`、`files_changed_reads_an_active_only_patch_again_after_leaving`、`files_changed_reopens_the_active_only_page_after_next_fails`、`files_changed_cached_navigation_settles_a_queued_expansion_denial`、`files_changed_starts_a_fresh_read_after_a_completed_background_failure`、`files_changed_keeps_the_page_one_retry_when_leaving_a_stored_page`、`files_changed_reopens_the_stored_page_after_a_failed_previous`、`files_changed_selecting_a_file_settles_a_queued_expansion_denial`、`files_changed_previous_after_a_failed_refresh_keeps_navigation_intent`。合成传输新增第二页挂起、状态码、`no-store`、第三页故障、两页含展开补丁的 PR 与首页一次性故障注入。
- 最终检查、当前 head 的 Proval 审查与真实 Windows 窗口观感在 #195 合入 main、本分支重定位到真实 main 后按最新提交重跑，不在本文件推断通过。

## 后续

- 依赖已落地：`src/network/page_prefetch.rs`、`RepositoryError::denies_read`/`sso_restricted`、`HttpResponse::prohibits_storage` 随 #195 的 squash 进入 `main@6621d24`，本任务只保留消费代码，不复制 helper。
- 重定位后验证：`node scripts/verify.mjs -- cargo test --locked --bin githux files_changed_` 30 项通过（run `87921cd4-00b0-4edc-a680-5b751857aa03`）；该 head 的 CI 与 Proval 按最新提交重新核对，不在本地日志推断通过。
- 文档整合交接：`6621d24` 的[仓库浏览 · 邻页预取](../repository-browser.md#邻页预取)共用路线列表只列仓库 Issues / Pull requests，尚未列入 PR Files changed。该段属共享文档且与协调者并行进行的 pager 文档改动相邻，本任务按派发给定的 9 文件范围未修改它；本页 `docs/pr-files-changed.md` 已内联窗口大小，保持自足。待协调者整合时把该段落补上 Files changed 及其“已确认文件页 + 连续 Next”的游标来源，避免两处描述不一致。
