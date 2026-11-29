# 仓库 Tab/分支选择器与 Releases 摘要读取（ux-repo-context）

更新：2026-11-29。任务 `ux-repo-context`，分支 `fix/ux-repo-context`，交付 PR。目标：
只在与分支有关的内容上显示分支选择器并保持窄窗口下页内 Tabs 下划线完整；让仓库概览的 Releases
段在大仓库（Release 正文/资产很大）下仍能得到准确的计数与 latest，而不是暴露 2 MiB 内部上限并给出
注定失败的重试。

## 观察到的失败与要保留的行为

- 分支选择器原先固定在页内 Tabs 行最右侧，每个 Tab 都显示；窄窗口时 Tabs 行 `flex_wrap` 会把选择器
  （宽 220）挤到下一行，页内下划线随之悬在两行标签之间。
  保留行为：Code 上可选分支、长值截断+tooltip、分支失败可单独 Retry、切分支不重取 overview。
- Releases 段原先正常读取完整 REST `GET /releases?per_page=100` 与 `/releases/latest`。单个 Release
  正文/资产很大时该响应超过固定 2 MiB 接收上限，首屏直接得到 `LimitExceeded`，UI 显示
  `response exceeds configured repository extras response bytes limit (...)` 和 Retry；重开/刷新会
  重复同一份过大的传输，Retry 永远失败。协调者用无认证只读请求核对了公开仓库：`per_page=100`
  响应 4,420,691 字节、`per_page=20` 1,568,516 字节，都在 2 MiB 预算附近或以上；GitHub GraphQL
  `repository{releases(first:1){totalCount} latestRelease{...}}` 只返回几百字节。
  保留行为：计数准确、latest 语义不变、空/失败/Partial 可区分、离线快照可读、原始 REST 契约不变。
- 最小复现：fixture 的 `Scene::OverviewLong` 以 `totalCount=12345` 回答摘要；旧路径会先取整份 list。

## 改动与决定

| 位置 | 内容 |
| --- | --- |
| `src/domain/repository_extras.rs` | 新增 `ReleaseSummary`/`ReleaseSummaryOutcome`（计数 + latest 标量投影）；`RepositoryExtrasError::Summary` 保留传输层 GraphQL 错误 |
| `src/github/repository_extras/release_summary.rs` | 新增 `fetch_release_summary`：单次只读 GraphQL，128 KiB 上限，`fullDatabaseId` 按 BigInt 字符串精确解析，错误按既有 GraphQL 分类映射为 typed `GitHubError` |
| `src/github/repository_extras/mod.rs` | 导出摘要读取与 `is_response_limit`（REST 页上限或摘要上限） |
| `src/data/page_reads.rs`、`src/data/page_cache/reads.rs` | `PageReadSession::release_summary` 与独立缓存键 `repository-release-summary-v1` |
| `src/ui/repository/extras.rs` | Releases 段正常路径改为摘要；离线先读摘要快照，缺失时才回放旧版本完整 list/latest 快照（历史来源）；错误分三类：可重试 `Error`、固定上限 `Unavailable`、权威拒绝 `Denied` |
| `src/ui/repository_overview/{mod,summary,view}.rs` | `ReleasesData` 的 `list` 变为可选的旧快照来源、新增 `summary`；计数取 `totalCount` 或完整 list 长度；新增 `SectionState::Unavailable`/`Denied` 与 `release_count()`；拒绝替换旧值，固定上限给出解释而不再 Retry |
| `src/ui/repository/view.rs` | 分支选择器移入 Code 工具栏（`repository-code-toolbar`），只有 Code 渲染；Tabs 去掉 `flex_wrap`，标签用 `fitted_label` 省略号收缩，下划线保持在选中标签自己的底边 |
| `src/ui/tab_underline.rs` | 新增 `fitted_label`（可收缩+省略号，仍保留 MEDIUM 隐形 sizer 的稳定宽度） |
| fixture/测试 | GraphQL 摘要回答按场景（空、无 latest、长版本、一次失败）；新增 legacy REST 缓存、重复打开请求数、拒绝 vs 503、身份 > i32::MAX、窄窗 Tabs 单行/选择器归属等回归 |

设计取舍：

- 概览只需要“数量 + 一个版本”，不需要 Release 正文。让正常路径直接取最小投影，从根上避免“每次刷新都
  重复已知过大的读取”；`fetch_releases`/`fetch_latest_release` 的 raw 契约保持给真正的调用方。
- 摘要的 `totalCount` 是 GitHub 的计数而不是本地翻页长度，因此 Partial 概念只保留给旧 list 快照；
  未知（`Unavailable`）和权威拒绝（`Denied`）与“零”明确分开。
- 拒绝不是可重试失败：`Denied` 会替换已显示值，避免旧内容在权限被收回后继续冒充当前可读内容；503/网络/
  超时/限流仍保留旧值并显示 Cached + Retry。固定上限不提供 Retry，只说明“在 GitHub 上查看 releases”。
  拒绝必须同时识别两种形状：传输层 HTTP 401/403/404（`Summary(ProfileError::GitHub(..))`）与 200 响应里的
  服务器级 GraphQL FORBIDDEN（解码后映射为 `GitHub(..)`）；漏掉任一形状都会让旧快照继续冒充可读内容。
  无法解析/身份不符的回答归为永久的未知（`Unavailable`），既不是零也不是拒绝。
- 旧版本已持久化的完整 list/latest 快照不删除、仍可离线回放（标记历史来源）；新读取不再写这些键。
- 分支选择器属于它作用的内容，所以放在 Code 工具栏。Tabs 单行 + 标签省略号保证下划线永远在 Tabs 条
  底边框上，而不是随换行落到两行之间。

## 验证

| 命令 | 结果 |
| --- | --- |
| `node scripts/verify.mjs -- cargo test --locked --bins repository_extras::tests::` | 26 passed（新增摘要查询形状/null latest/身份/拒绝/上限/超 i32::MAX 身份） |
| `node scripts/verify.mjs -- cargo test --locked --bins ui::repository_overview` | 24 passed（新增计数+latest、零 vs 未知、固定上限无 Retry） |
| `node scripts/verify.mjs -- cargo test --locked --bins ui::repository` | 209+ passed（含重复打开只读一次摘要、legacy REST 离线快照、拒绝 vs 503、窄窗 Tabs/选择器归属） |
| 定向拒绝矩阵 | `summary_failure_classifies_refusals_limits_and_retryable_failures` 与 `denied_release_summary_replaces_prior_data_while_5xx_keeps_it`（HTTP 403 与服务器级 GraphQL FORBIDDEN 都替换旧值，503 保留历史值并给 Retry） |
| `node scripts/verify.mjs -- cargo test --locked --bins --tests` | 1742 passed, 0 failed, 9 ignored |
| `node scripts/verify.mjs -- cargo clippy --locked --all-targets -- -D warnings` | passed |
| `cargo fmt --all` | passed |

审查返回两条 P2，均已修复并补回归（去掉修复后两条用例各自失败）：

- **缓存的摘要仍是 `Latest`**：`summary_state` 会把重放/失败后的摘要标为历史，但渲染仍无条件信任
  summary 的 latest，于是旧缓存版本戴上绿色 `Latest`。现在只有非历史、且本次读取未失败的摘要才显示
  该徽章；`a_replayed_summary_is_not_presented_as_the_current_latest` 覆盖历史、在线、失败三种状态。
- **保留值掩盖永久失败**：`apply_result` 在已有值且新结果为错误时只置一个失败布尔，导致后续
  `Unavailable` 丢失分类，UI 又给回注定失败的 Retry。现在只有可重试/拒绝以外且确实可重试的失败才
  保留旧值；`Unavailable` 直接替换并保留说明。`a_permanent_failure_replaces_a_retained_summary_instead_of_offering_retry`
  覆盖“先 Ready、再超限”的热缓存路径。

未覆盖/边界：

- 没有使用真实账户或真实 PAT，也没有访问真实私有仓库；所有断言基于合成 GraphQL/REST 与 MockTransport。
- GraphQL 线上 schema 变化（字段改名/权限差异）不能由合成 fixture 证明；`fullDatabaseId` 的 BigInt
  字符串形状与 `src/github/repository_issues.rs` 一致，并用 > `i32::MAX` 的合成 id 回归。
- 真实 Windows 原生窗口的窄窗换行、DPI 缩放与 IME 未在本轮截图验收；GPUI 测试只覆盖测量后的布局几何。
- 旧离线快照只在“从未写过摘要键”时回放，属于读取兼容，不会回写或升级旧键。

## 后续

- 若未来真的实现 Releases 列表/详情页，它应继续使用 `fetch_releases` 的完整 raw 契约与分页上限，
  而不是把摘要当成列表。
- 未做：真实 GitHub GraphQL 权限矩阵（私有仓库、组织 SSO）与跨平台 UI 验收。
- 无待裁决事项。
