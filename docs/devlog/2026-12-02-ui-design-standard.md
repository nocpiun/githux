# 提炼 Githux 中文 UI 设计规范

- 日期：2026-12-02；任务 ID：`ui-design-standard`；执行者：基层 Agent（`magpie` / `macmini/agy-tools/gemini-4-neon`）。
- PR 链接：创建 Draft PR 后记录于 GitHub PR 与本地私有交付状态（不为补写自身 PR 链接制造未检查提交）。
- 目标与状态：**待负责人审阅（Draft + `pending`）**——以当前 `main`（`d47fc32`）正式 Githux Windows 应用为样本，提炼可供后续设计、实现与评审使用的中文 UI 设计规范，独立交付 Draft PR 等待负责人亲自 review，全程不合并、不移除 `pending`。

## 改动与决定

- 新增 [`docs/ui-design.md`](../ui-design.md)，全文按「**已实现事实** / **负责人刚确认方向** / **待审规则**」三档标注，避免把提案或未落齐方向冒充已验收事实，也避免伪造未核实的像素或色值：
  - **规范定位、冲突处理与语汇转译（§0）**：明确新需求与已批准规范冲突时的三步上交流程（冲突条款、理由证据、可选方案，负责人最新指令优先）；将 GitHub 网页常见元素转译为 Githux 桌面原生语汇。
  - **共享控件单一权属总表（§1）**：盘点 24 个核心 UI 共享模块与禁止复制约束，从源头约束跨页风格分叉（对应 L017）。
  - **窗口与外壳、层级与投影、间距与光学对齐、双主题与语义色、字体与代码 CJK 回退、控件/Tab 交互态、列表/分组与数据呈现、分页与续读、导航与返回、异步/缓存/错误、图标/头像/动效、键盘/IME/多 DPI/紧凑宽度（§2–§13）**：全部基于当前源码常量、theme tokens、现有文档与 LESSONS 证据编写，逐节列出可按路径复查的正例与反例。
  - **纳入负责人近期六项反馈与最新分页澄清**：
    1. 同类 underline tabs 不涂 hover 底色（正例 `src/ui/content_tabs.rs:137`、`src/ui/settings/layout.rs:213`；现存反例 `src/ui/profile/render.rs:447`）；
    2. PR 列表去冗余状态（正例仓库 Issues `StateMetadata::IssueType`；现存反例 `src/ui/repository/pulls/view.rs:416` 等仍传 `StateMetadata::Label`）；
    3. 分页按场景二选一（连续阅读/动态流用**滚底追加**，需跨页定位/技术边界如仓库和全局 Issue/PR、`Files changed` 保留**页码分页**，不采用手动 `Load more` 混合模式，并明确滚底追加不是重载已读内容）；
    4. 远期日期用 `months / years`（核实 `src/ui/relative_time.rs` 当前仅算到 `day`，明确升级为相对月/年并保留精确时间戳 tooltip）；
    5. 附件按 1024 进制单位展示（核实 `src/ui/repository/releases/view.rs:533` 当前直接输出 `{} B`，按 OPanel 2.2.12 实测 `61,464,560 bytes → 58.6 MB` 确认 1024 进制 `B/KB/MB/GB`）；
    6. Releases 的 `latest` 默认展开（核实 `src/ui/repository/releases/view.rs` 当前全折叠，列无正式 latest 边界与展开形态待拍板）。
  - **精炼结构与待审清单（§14）**：消除与主题文档重复的长段落，提供核心规则、正反例与导航索引，文末仅保留 5 项尚未拍板的开放细则（不把已定意见列回待裁决）。
- 在 [`docs/README.md`](../README.md) 阅读路径与根目录 [`AGENTS.md`](../../AGENTS.md) 加入简短入口引用，明确标注为 Draft / 待负责人审阅。

## 验证

- 源码与引用核查：逐项核对 `docs/ui-design.md` 中引用的全部源码路径、行号、常量、token 与 Markdown 相对链接/锚点。
- 文档格式与空白检查：`git diff --check`、`git diff --cached --check`。
- 离线 CI 范围策略自检：`node --test .github/scripts/ci-scope.test.mjs` 确认纯文档路径规则，并通过远端 GitHub Actions `Detect changes` / `CI` / `PR Check` 核验。
- 未覆盖范围：本任务为纯文档交付，未修改任何 Rust 源码，也未运行真机 Windows 原生窗口视觉验收；所有【待审规则】与存量反例收口待负责人审阅拍板后另立任务执行。

## 后续

- 交付 Draft PR 并打上 `pending` 标签、关联 First Release milestone #1、在正文写明 `Owner design review required, do not merge`。
- 等待当前最新提交的 CI 与 Codex review，按工作流处理可修文档问题；全程不合并、不移除 `pending`、不启用 auto-merge。
- 将 PR URL 与实际模型路由写入本地私有 `.agents/task/delivery-state.json`。
