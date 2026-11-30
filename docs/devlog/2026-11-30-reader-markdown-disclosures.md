# Reader Markdown `<details>` / `<summary>` Disclosures

日期：2026-11-30  
分支：`fix/reader-markdown-disclosures`

## 问题背景

GitHub Issue/PR 评论与 README 中广泛使用 `<details>` / `<summary>` 折叠区块（包括 Codex Review Summary 评论中的外层 `<details>` + GFM 表格 + 内层嵌套 `<details>` 形态）。此前 `ast.rs` 将 `<details>` 直接展开为扁平段落并强制把整个 `<summary>` 加粗，导致：

- 评论默认全部展开（与 GitHub 网页默认折叠形态不符）；
- 无折叠三角及点击/键盘切换交互；
- `<summary>` 中普通文本被强行加粗（例如 `<strong>Codex Review Summary</strong>: ✅ Completed` 整行变粗）。

## 实现方案

1. **AST 与 HTML 子集解析（`src/ui/reader/markdown/ast.rs`）**
   - 新增 `Block::Details { id, summary, default_open, body }`，在 `ast::parse` 结束时按先序遍历分配稳定文档内 `id`。
   - 支持单块 HTML 以及跨空行混合 Markdown 的 `<details>` / `<summary>`（包括前导 HTML 注释、同行的 `<details> <summary>...</summary>`、GFM 表格、链接、emoji、列表与嵌套 `<details>`、相邻或空行分隔的多个 `</details>`）。
   - `default_open` 严格按 HTML 布尔属性 `open` 是否出现判定；`<summary>` 保留原有行内格式，不再强制加粗，缺失或为空时回退为 `"Details"`。
   - 容错与安全：嵌套深度上限 `MAX_DETAILS_DEPTH = 32`；未闭合 `<details>` 在所属容器（引用/列表项/脚注）或文档末尾自动闭合；孤立 `</details>` 忽略；孤立 `<summary>` 退化为普通段落；`<script>` / `<style>` / `<template>` 等丢弃区间内的 `<details>` 整段丢弃，事件属性保持忽略。

2. **文档选区模型（`src/ui/reader/markdown/doctext.rs`）**
   - 新增 `DocText::build_with_disclosures(blocks, open_disclosures)`，与渲染器共享同一份展开状态：折叠的 `<details>` 只登记 `<summary>` 单元，其隐藏正文不进入选区或 `Ctrl+C` 复制文本；展开后按阅读顺序登记全部可见子块（含表格与嵌套披露）。

3. **渲染、状态与交互（`src/ui/reader/markdown/document.rs`）**
   - `MarkdownView` 持有每文档独立的 `disclosure_open: Vec<bool>` 与稳定 tab-stop `disclosure_focuses: Vec<FocusHandle>`，由 `adopt` 按 `default_open` 初始化；普通重绘保留状态，`reset` / `ReaderView::show` 清空旧状态，不跨文档串态。
   - 顶层与嵌套 `<details>` 共用 `details_block`，在 summary 左侧绘制折叠三角（`▸`/`▾`）并按正文行高垂直居中。
   - 支持鼠标点击（三角或 summary 文本）与键盘焦点切换（`Tab` + `Enter`/`Space`）；点击 summary 内链接只导航不切换；拖选 summary 文本（含单次快速拖动位移判断）不触发切换。
   - 切换时重建 `doctext`、清理旧布局缓存并调用 `remeasure_block(ix, cx)`：虚拟列表（`Default`/`Repository`）调用 `list.remeasure_items`，自然高度模式（`Flow`/`FlushFlow`）经 `ReaderView` 的 `on_children_prepainted` -> `on_layout_changed` 通知宿主（PR/Issue 评论页、Profile README）更新滚动范围。

## 验证与边界

- **已覆盖的自动化与模型验证（`src/ui/reader/markdown/disclosure_tests.rs`、`html_tests.rs`）**：
  - 按公开形态样本（`nocpiun/githux` comment 7270665442 结构）验证 AST、行内加粗范围、GFM 表格、嵌套 `<details>` 及三种展开态的 `DocText` 文本/链接偏移；
  - 验证 `open` 属性、缺省 `"Details"`、兄弟独立 ID、未闭合自动闭合（EOF 与 blockquote 边界）、孤立标签、超深展平与 `<script>` / 事件属性拦截；
  - GPUI 测试平台同时验证 `MarkdownLayout::Default`（虚拟列表）与 `MarkdownLayout::FlushFlow`（PR/Issue 评论 Flow 路径）下的真实点击切换、嵌套与兄弟独立状态、展开/收起实测高度变化、Flow `on_layout_changed` 通知、键盘 `Enter`/`Space` 切换、summary 拖选不切换、summary 内链接导航不切换、普通重绘状态稳定与 `reset`/`ReaderView::show` 无串态。
- **验证边界**：GPUI 测试平台不经过 Windows 原生输入分发，真实窗口视觉与手感仍由负责人在最终集成 main 上验收。

## PR #149 审查修复

- **点击抖动阈值（`document.rs`）**：在 `on_mouse_move`（虚拟列表与 Flow 两条路径）中先检查指针位移是否超过 4px 阈值，再进入选区扩展并取消 `pressed_link`/`pressed_disclosure`，避免轻微手抖取消正常点击。新增回归 `small_pointer_jitter_within_threshold_still_toggles_disclosure`。
- **`<summary>` 内嵌图片保留（`ast.rs`、`doctext.rs`、`document.rs`）**：单块与跨片段 `<summary>` 均按 `inline_of_nodes(..., true)` 保留 `cell_images`（不再移入折叠正文，也不把纯图 `<summary>` 误回退为 `"Details"`）；`DocText` 与 `details_block` 共用 `ast::cell_parts(summary)` 逐段登记与渲染，折叠态下图片仍保持可见并正常请求。新增回归 `summary_images_stay_in_summary_in_single_block_and_cross_fragment_forms`。
- **嵌套数学/HTML 块单元游标对齐（`document.rs`）**：`nested_keyed` 为 `Block::Math` 与非空 `Block::Html` 显式消费 `next_unit`（消除通配分支），保证展开披露内数学块之后的段落选区偏移与链接点击完全对齐。新增回归 `math_inside_disclosure_keeps_following_paragraph_units_and_links_aligned`。
