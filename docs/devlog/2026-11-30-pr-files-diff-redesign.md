# PR Files changed UI 重设计

- 日期：2026-11-30
- 任务 ID：`diff-redesign`（分支 `fix/diff-redesign`）
- 状态：已完成实现、自动化检查与 Windows 150% DPI 原生 fixture 核验，准备提交 PR（待负责人集成 main 后视觉验收）

## 改动与决定

针对实际窗口中 `Page 1` 与文件名过大、文本三角符号、双行重复文件统计、大号等宽补丁字号以及工具栏散乱的问题，重构 `src/ui/pr_files/` 并对齐生产仓库树（`src/ui/repository/view.rs`）与源码阅读器（`src/ui/reader/source.rs`），契约已回写至 [PR Files changed](../pr-files-changed.md)：

1. **显式排版与行高对齐**：
   - `FilesView` 根容器显式设置 `theme.text_size(TextSize::Sm)`（12px），避免落回 GPUI 默认 16px。
   - 文件树行对齐仓库树：`TextSize::Xs`（11px）、26px 紧凑单行高度、14px 缩进、16px 展开箭头槽。
   - Diff 正文对齐 `SourceView`：`TextSize::Sm`（12px）代码字号与 `(code_size * 1.6).round()`（19px）行高，取代原先 14px / 23px。
2. **工具栏按作用域分层与去重**：
   - 顶部页面级工具栏（`pr-files-toolbar`）只承载页面级动作：左侧 `Hide files` / `Show files`（`IconName::PanelLeft`）与加载指示器，右侧页面范围与分页控件；单页 PR（如 9 文件）省略 Previous/Next，多页 PR 显示 `Page N · A–B` 及 `Previous`/`Next`。失败错误条独立位于工具栏下方，不挤占正常操作栏。
   - 单文件标题栏（`pr-diff-file-header`）与树顶搜索栏等高对齐，集中放置文件图标、可选取路径、复制按钮、状态徽章、单文件 `+N −M` 及 `Wrap` 按钮；重命名文件单独附带 `Renamed from` 旧路径及复制按钮。不与外层 PR Tab 汇总统计重复。
3. **仓库风格文件树与原生 Ely 控件**：
   - 筛选框改用真实 Ely `Input`（`ControlSize::Sm`、`IconName::Search` 前缀及非 Tab 停靠清除按钮，保持 `Tab` 从筛选框直达文件树）。
   - 树节点改用 Lucide `ChevronRight`/`ChevronDown`、`Folder`/`FolderOpen`、`FileText` 图标、`Ellipsis` 单行截断、中性 `colors.active`/`hover`/`focus` 状态以及右侧单字母状态标记（`A`/`M`/`D`/`R`/`C`），行内路径复制按钮仅在选中或悬停时显示，同时保留完整路径 tooltip；过滤平面结果附加截断父目录以区分嵌套同名文件。
   - 文件树与 diff 视口均接入 `scroll::Bars` 悬停/拖动淡入淡出。
4. **独立预览与回归覆盖**：
   - `src/bin_support/pr_files_fixture.rs` 新增单页 9 文件 fixture（`ONE_PAGE = 5`，含三处嵌套同名 `mod.rs`、长文件名、重命名、hunk 与长行）；`examples/pr_files_changed.rs` 接入该场景及可选环境变量以便确定性原生截图。
   - `src/bin_support/pr_files_tests.rs` 新增 `files_changed_redesign_keeps_compact_tree_code_scale_and_single_page_toolbar`，断言单页工具栏、26px 树行、长文件名不换行、嵌套同名文件区分、19px 代码行高及平面筛选。

## 验证

- **离线 GPUI 单元测试**：`files_changed_` 全部 10 项（含 Shell 集成、导航/筛选/复制、换行/大补丁滚动选区、重设计几何与单页工具栏）以及 `cargo fmt --all -- --check`、`cargo clippy --locked --all-targets -- -D warnings`、`cargo test --locked --bins --tests`。
- **Windows 原生 150% DPI（144 DPI）fixture 渲染核验**：在本地 `.agents/output/diff-redesign/` 留存修改前后对比图（不入库，不含真实/私有数据），覆盖多页宽屏（1000×720 深色）、单页 9 文件宽屏（深色与浅色）及窄屏堆叠布局（480×720 深色）。
- **验证边界**：离线 fixture 与独立预览验证本地渲染与交互，真实账户端到端与集成 main 后的最终视觉验收由负责人在 Windows 主应用完成。

## 后续

- 随 PR 提交并等待当前 HEAD 的 CI 与 Codex review，无裁决事项时按 squash merge 默认提交信息合并。
