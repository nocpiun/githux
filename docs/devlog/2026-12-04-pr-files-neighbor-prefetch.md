# PR Files changed 邻页预取拆分

- 日期：2026-12-04（Asia/Shanghai）；任务 ID：`pr-files-neighbor-prefetch`；执行者：基层 Agent；状态：实现完成，待 #195 合入后的 main 重建、当前 head 检查与原生验收。
- 基线：`main@5db3bbd` 建立，当前堆叠在 #195 收窄 head `03208d3` 之上；分支 `feat/pr-files-neighbor-prefetch`，PR 链接见 GitHub 记录。工作源为 `5d70992`，不是已被取代的 `9bfd639`。

## 改动与决定

- 背景：#195 把五条编号列表的邻页预取收窄为一个 PR，Files changed 作为第五条入口拆到本任务独立交付；共享页窗口、`denies_read` 与 `no-store` 判定继续由 #195 持有，本任务不复制 helper，也不改其它四条路线。
- 端口范围：`docs/pr-files-changed.md`、`src/bin_support/pr_files_fixture.rs`、`src/bin_support/pr_files_tests.rs`、`src/data/pr_files.rs`、`src/github/pr_files/mod.rs`、`src/ui/pr_files/mod.rs`。逐文件取 `5db3bbd..5d70992` 的累计差异；除这些文件外不改动基线。#195 在 `03208d3` 撤回了 Files changed 相关文件与 `docs/pr-files-changed.md` 的预取段落，本任务作为该 head 之上的单个提交把这六个文件补回；`docs/repository-browser.md` 的邻页预取段落仍由 #195 持有，Files changed 不在其列举范围内时由后续 main 整合统一，本任务不重复修改共享段落。
- 行为：首次进入 Files changed 只读首页；随后用已验证的连续 `Next` 链接按 `PagePrefetch` 窗口读取邻页（首页预热后三页、确认末页预热前三页、中间页预热两侧各两页，且不越过已确认末页）。后台预取不显示加载指示，`is_loading` 只看前台读取；点击已就绪或同地址在途页时复用该读取，当前页保持到目标页返回。后台读取被明确拒绝访问时清空可见补丁并按首页失败处理，普通失败只结束预取窗口。`no-store` 补丁不留存，离开后重进会重读当前页；离开标签取消在途预取。现有 diff、选择和账户隔离路径保持不变。
- `src/github/pr_files::Page` 增加 crate 内 `reusable` 字段（来源为响应是否禁止存储），`FilesSession` 的访问拒绝改用 #195 的 `RepositoryError::denies_read`，与 main 里 `is_files_access_denial` 的判定集合一致。
- 设计依据：[PR Files changed](../pr-files-changed.md) 的阅读与预取段落、[仓库浏览的邻页预取](../repository-browser.md#邻页预取)（由 #195 提供）。规则本身由 #195 维护，本任务只接入 Files changed 消费方。

## 验证

- 端口后在 `03208d3`（#195 收窄 head，已含共享 helper）上运行 `node scripts/verify.mjs -- cargo test --locked --bin githux files_changed_`：23 项通过、0 失败（run `d51cbde4-41ff-4e20-bd4c-2413eccf3c2d`，含本任务新增的 5 项邻页预取用例）。`cargo clippy --locked --all-targets -- -D warnings` 通过（run `1036b84c-f672-415f-8860-86f70a9c9a24`）；`cargo fmt --check` 通过（run `04f89064-9bf3-4f3e-bb98-7350359e8d71`）。
- 依赖未落地时的早期临时组合（`5d70992` 的 helper 文件临时放入 main 基线）也跑过同一 23 项（run `0a95189e-b4ef-4c5e-851a-fea74ede92be`）；该结果只作参考，可复现证据以 `03208d3` 上的运行为准。
- 不重跑说明：仅更新本文档，不改源码；堆叠 CI 仍按推送后的最新 head 重新核对。
- 新增回归：`files_changed_promotes_a_pending_neighbor_and_keeps_the_previous_page`、`files_changed_clears_visible_patch_when_a_speculative_page_is_denied`、`files_changed_consumes_a_completed_denial_before_leaving_the_tab`、`files_changed_reads_an_active_only_patch_again_after_leaving`、`files_reopens_the_active_only_page_after_next_fails`。合成传输新增第二页挂起、状态码、`no-store` 与第三页故障注入。
- 最终检查、当前 head 的 Proval 审查与真实 Windows 窗口观感在 #195 合入 main、本分支重定位到真实 main 后按最新提交重跑，不在本文件推断通过。

## 后续

- 依赖：`src/network/page_prefetch.rs`、`src/network/mod.rs` 的模块声明、`RepositoryError::denies_read`/`sso_restricted`、`HttpResponse::prohibits_storage` 由 #195 提供，在 `03208d3` 已就位；本分支以其为父提交堆叠，公开 diff 只含本任务七个文件。
- #195 squash 合入真实 main 后，把本任务提交重定位到 main 并把 PR 目标改为 `main`；不得把本分支合入 feature 分支。若 #195 的共享 API 在收窄时改名或调整窗口规则，本任务的消费代码需随之重新对齐，不能自行复制 helper 或另建第五套窗口实现。
- 文档整合：`03208d3` 的[仓库浏览 · 邻页预取](../repository-browser.md#邻页预取)段落已把 Files changed 从共用路线的列举中去掉（该段属 #195 范围，本堆叠 PR 不改）。本页已在 `docs/pr-files-changed.md` 内联窗口大小，保持自足；抬到真实 main 时需把该段落重新列入 Files changed，否则两处描述不一致。
