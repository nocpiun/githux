# 提炼 Githux 中文 UI 设计规范

- 日期：2026-12-02；任务 ID：`ui-design-standard`；执行者：基层 Agent（`magpie` / `macmini/agy-tools/gemini-4-neon`）。
- PR 链接：[PR #186](https://github.com/nocpiun/githux/pull/186)（Draft + `pending`，Milestone #1）。
- 目标与状态：**待负责人审阅（Draft + `pending`）**——以正式 Githux Windows 应用（同步至 `main@3931e4a`）为样本提炼中文 UI 设计规范，独立交付 Draft PR 等待负责人亲自审阅批准，全程不合并、不移除 `pending`。

## 改动与决定

- 新增 [`docs/ui-design.md`](../ui-design.md)，全文按「**已实现事实** / **负责人刚确认方向** / **待审规则**」三档标注，避免把提案或未落齐方向冒充已验收事实，也避免伪造未核实的像素或色值：
  - **规范定位、冲突处理与语汇转译（§0）**：明确新需求与已批准规范冲突时的三步上交流程（冲突条款、理由证据、可选方案，负责人最新指令优先）；将 GitHub 网页常见元素转译为 Githux 桌面原生语汇。
  - **共享控件单一权属总表（§1）**：盘点 23 个核心 UI 共享模块与禁止复制约束，从源头约束跨页风格分叉（对应 L017）。
  - **窗口与外壳、层级与投影、间距与光学对齐、双主题与语义色、字体与代码 CJK 回退、控件/Tab 交互态、列表/分组与数据呈现、分页与续读、导航与返回、异步/缓存/错误、图标/头像/动效、键盘/IME/多 DPI/紧凑宽度（§2–§13）**：基于源码常量、theme tokens、现有文档与 LESSONS 证据编写，统一改用稳定共享模块/页面路径（并将收口前的历史写法明确标为旧基线反例）。
  - **最终事实同步（同步 `main@3931e4a` 与在途产品 PR）**：
    - 已合入 `main` 升级为【已实现事实】：#188（`src/ui/relative_time.rs` 30 天进月、上限 11、365 天进年与紧凑缓存格式）、#190（Profile Repositories / Notifications / Command Palette 远端六类搜索触底续读）、#191（Commit History 日分组卡片与 `ListState::splice` 触底续读）。
    - 已选定方向（在途 PR，不再列回待裁决）：#187（Issue/PR 评论活动流触底续读）、#189（Releases 仅对权威 `latestRelease` 默认就地展开、无权威 Latest 不冒认首条、1024 进制附件单位与前 10 项+全部源码归档本地展开/收起、列表触底续读）、#192（Profile Tabs 收口至共享 `src/ui/content_tabs.rs` 去 hover 底色、仓库 PR 行通过 `StateMetadata::Omitted` 去冗余状态）。
    - 保留页码分页：仓库与全局 Issues/PR 列表（`src/ui/work_list_pager.rs`）与 `PR Files changed`（`src/ui/pr_files/`），明确无普通手动 `Load more` 混合模式，触底续读不是重载已读内容。
  - **两层审阅边界（§14）**：区分「已实际落地的产品交互选择」与「负责人批准整份规范」，不再把已选定交互列回待裁决。
- 在 [`docs/README.md`](../README.md) 阅读路径与根目录 [`AGENTS.md`](../../AGENTS.md) 加入简短入口引用，明确标注为 Draft / 待负责人审阅。

## 验证

- 源码与引用核查：逐项核对 `docs/ui-design.md` 中引用的全部源码路径、行号、常量、token 与 Markdown 相对链接/锚点。
- 文档格式与空白检查：`git diff --check`、`git diff --cached --check`。
- 离线 CI 范围策略自检：`node --test .github/scripts/ci-scope.test.mjs` 确认纯文档路径规则，并通过远端 GitHub Actions `Detect changes` / `CI` / `PR Check` 核验。
- 未覆盖范围：本任务为纯文档交付，未修改任何 Rust 源码，也未运行真机 Windows 原生窗口视觉验收；所有【待审规则】与存量反例收口待负责人审阅拍板后另立任务执行。

## 初稿交付安排

- 交付 Draft PR 并打上 `pending` 标签、关联 First Release milestone #1、在正文写明 `Owner design review required, do not merge`。
- 等待当前最新提交的 CI 与 Codex review，按工作流处理可修文档问题；全程不合并、不移除 `pending`、不启用 auto-merge。
- 将 PR URL 与实际模型路由写入本地私有 `.agents/task/delivery-state.json`。


## 2026-12-03 负责人批准

负责人批准合并设计规范，并要求统一加载反馈。§8、§9、§11 记录了发行版标题行、摘要字体、分页控件、邻页静默预取，以及加载图标与缓存标识的显示时机。具体控件在对应实现任务交付后由负责人统一验收。同步了入口文档和此前已合入的产品 PR 状态。

## PR Files 组合验收

设计标准要求保留仍有权阅读的内容，撤权后及时清除，失败后在原位置重试。下列场景是后续实现的验收用例，本次文档改动仅核对了源码。

**组织 SSO 拒绝。** 使用同一账户在组织 A 的两个仓库 A1、A2，以及独立获授权的组织 B 的仓库 B1。预先打开三者的私有内容，并建立可离线读取的快照。在 A1 的 Files 收到明确的组织 SSO 拒绝后，检查 A1 和 A2 的 Files、Conversation 正文和标题、工作区标签以及保持打开的命令面板。重新打开面板，并重开持久缓存进行离线读取，两处仓库的受限内容均应清除，B1 仍可阅读。再在无快照的情况下让旧代次 Conversation 读取晚于拒绝返回，验证它不能重新发布正文、共享标题或写入缓存。[授权范围](../github-api-capabilities.md) · [缓存撤销实现](../../src/storage/cache/mod.rs)

**限流期间的阅读和重试。** 分别让当前 Files 刷新、展开缺口所需的 blob、以及 blob 拒绝后的辅助 Files 探测返回限流。三条路径共用同一套夹具和观察方式。先显示已授权的 diff，准备一个可达且未缓存的下一页和两个需要未缓存 blob 的缺口。每个操作使用独立场景，在不受限的对照中先确认该操作能发出预期请求。等界面处理限流、去掉在途标记并显示相应重试入口后，记录 Files 与 blob 的计数。

| 原始响应（每组时钟从 Unix `1800000000` 开始） | 期望结果 |
| --- | --- |
| 带 `Retry-After: 90` 的限流 | 截止时间为 `1800000090` |
| HTTP 403 和 429 分别只带 `X-RateLimit-Remaining: 0`、`X-RateLimit-Reset: 1800000240` | 两种响应均分类为主限流，截止时间均为 `1800000240` |
| HTTP 403 仅在正文说明二级限流，无时间提示 | 分类为二级限流，首次至少等 60 秒，到期后再次收到相同响应须延长等待 |

对每条路径和每种响应，在各自期限前一秒固定时钟，分别使用翻页、失败处重试、顶栏刷新和展开其他缺口。让每个操作和其派生任务结束后再读计数，两个计数增量均为零，已有 diff 可读。到期后从失败处重试：列表恢复对应页，缺口恢复对应行。对探测返回 `Retry-After: 90` 的情况，分别在 `1800000089` 和 `1800000090` 检查，原缺口恢复时只增加一次 blob 读取，Files 请求增加零次。

现有错误分类和数据层对无时间提示的二级限流、主限流 reset 以及辅助探测的错误传递仍需实测。当前 UI 规范只规定用户可见行为。[限流分类](../../src/github/error.rs) · [Files 读取](../../src/data/pr_files.rs) · [审查记录](https://github.com/nocpiun/githux/pull/186#issuecomment-7384467958)
