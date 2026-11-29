# Issue/PR 列表分页

2026-11-29 · `ux-worklist-paging` · 基线 `5fe7e60`。

- 旧仓库 Issues 适配器从混合 REST 列表读每页 30 条，遇到第一批非空过滤结果就返回。代表序列为源页含 6、2、0、0、0、0、22 个 Issue。按旧代码重现分别返回 6、2、0 条并保留续链。新适配器查询 GraphQL 的独立 `Repository.issues`。代表 fixture 把 Issue 编号隔开，模拟编号间有大量 PR。首屏一次请求返回 30 条，按原顺序保留不透明续页游标，下一页只读一次且保留末尾 3 条。
- 四个列表统一使用 30 条请求上限和紧凑分页栏。上一页与页码切换已读页，Next 逐页读取未知后续。回访恢复页内滚动。仓库 Open/Closed 可单击切换，空态按筛选显示。全局 Assigned PR 确认结果为空时提供 Created 按钮，用户点击后才改变 relation。
- 仓库 Issues 使用 `fullDatabaseId` 核对身份，通过 `states`、`orderBy`、`first`、`after` 获取 `nodes`、`totalCount` 和 `pageInfo`。GraphQL 只支持以不透明 cursor 推进该列表。REST PR 返回数组和 `Link`，只公开已读页与确认的下一页。全局 Search 的 `total_count` 是匹配数快照，有效可访问范围为最多 1,000 个位置，`incomplete_results`、SSO 或分页异常时隐藏不确定的计数。服务端查询结果随时间移动，客户端按稳定身份去重。 [GraphQL Repository](https://docs.github.com/en/graphql/reference/objects#repository) · [GraphQL Pagination](https://docs.github.com/en/graphql/guides/using-pagination-in-the-graphql-api) · [REST Search](https://docs.github.com/en/rest/search/search?apiVersion=2022-11-28#search-issues-and-pull-requests)
- 仓库 Issues 和 PR 的离线恢复均保存账户、仓库、筛选和首屏代次对应的连续已读页。在仓库 Issues 切换查询后，旧 REST 首批仍可回放。全局列表在保留的工作区 Tab 内继续保留已读页，当前没有磁盘缓存。
- 更新了忽略运行的 Windows 阅读基线。它用真实 Next 控件打开第二页，先等页 2 和 #31，再滚动到 #50。五轮基准由集成 `main` 验证。真实 Windows 原生窗口、真实账户、DPI 和网络受限场景在本任务未实测。

## 本地验证

- Windows 定向测试 `f11bab8b` 通过 92 项（等待构建槽 37 秒，执行 70 秒）。Windows `cargo fmt --all`（`453b795d`）和 `cargo clippy --locked --all-targets -- -D warnings`（`664f1451`，排队 97 秒，执行 127 秒）通过。
- 首跑 `12ab5365` 暴露两处问题。仓库列表返回较长页时，滚动动画在新布局前按短页范围把偏移钳到了顶部。恢复偏移现在发生在该动画更新之后，由新列表布局校验。Shell PR 用例改为从实际第二页打开详情，返回同一页后点击已读的第一页并核对没有额外请求。
- 测试覆盖仓库 Issues 真实空结果与不合法续链、存量 REST 快照、磁盘重开后已读续页、PR 续页失败与重试、断网复开后点击页 2 访问 #10、全局空 Assigned PR 的主动切换，以及 960px 和 420px 视口内的列表起点、中段和末行。

## PR #124 返工

- 使用无凭据公开读取确认 `opanel-mc/opanel` 的关闭 PR 在每页 30 条时通过 REST `Link` 报告末页 16。使用该仓库与 `is:pr is:closed` 的公开 Search 同样返回 `next` 与 `last`。页码上限来自响应服务端，随查询与仓库数据变化。
- 仓库 PR 和全局 Search 校验末页链接并用原筛选重建目标请求。从首屏到页 3 或末页只读取目标页。全局 Search 的直达范围同时受 1,000 个可读取位置和结果完整性约束。仓库 Issues 使用不透明游标，通过 Next 发现后续页。
- 仓库 PR 的离线索引记录同首屏代次已访问的页号，支持跨过未读页直接打开已缓存页。当前恢复预算仍为 4 页和 200 行。此前没有索引的快照保留连续页恢复路径。
- Windows 定向测试 `9b76011f` 通过 105 项（等待构建槽不足 1 秒，执行 66 秒）。其中真实分页控件分别打开页 3 和末页，断言没有页 2 请求，磁盘重开恢复仓库 PR 页 1、3、16。格式检查 `8b1d250f` 和 Windows all-target Clippy `e79371a8` 通过（Clippy 等待 124 秒，执行 170 秒）。
- Linux CI 发现从空 Assigned 结果点击 Created 后，Tokio worker 会在 GPUI 测试退场时唤醒严格的测试调度器。测试使用 GPUI 的外部 I/O 调度模式，保留真实点击并等待 Created 查询成功发表，再核对 `author:` 请求和渲染出的 PR。直达页点击测试也使用该调度模式。Windows 两项点击测试 `6795d813` 通过，Created 用例独立重复运行 12 次（`8d3e27c3`）。 [Linux CI 日志](https://github.com/nocpiun/githux/actions/runs/46267934536/job/141362258359)
- 仓库 Issues 续页请求保存目标页码。回归从页 2 请求页 3 并触发一次失败，再从页 1 点击 Retry，验证 #68 仍属于页 3、页 2 的 #69 保持可达，且访问两页均复用已读结果。Windows 定向测试 `f1f01751` 通过 11 项（构建槽等待不足 1 秒，执行 68 秒），同一测试二进制上的 Created 用例再通过 12 次。 [审查线程](https://github.com/nocpiun/githux/pull/124#discussion_r4731639531)
