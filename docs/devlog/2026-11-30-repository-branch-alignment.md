# 2026-11-30 · repository-branch-alignment

- 日期 2026-11-30，任务 `repository-branch-alignment`（分支 `fix/repository-branch-alignment`，base `72724a9`），执行者：基层 Agent。
- 目标与状态：实现中 → 待审查。目标是让仓库 Code 页内 Tabs 尾部的分支选择器**本体**停在页头同一侧留白上。

## 基线与复现

上一轮 `repo-pr-tab-layout`（#139）把选择器移成 Tabs 的尾部配件，但配件是一个固定 220（窄窗 132）宽的 `flex_col` + `items_start`：

```text
div().flex().flex_col().items_start().flex_none().w(px(220)).child(Select::new(..))
```

Ely `Select` 的触发框自己没有宽度，于是在 `items_start` 下只占文字宽度并靠左；空槽位继续向右延伸到条尾。结果（负责人截图 7）：绘制的 `main` 按钮右边缘距离页面右边缘两百多像素，而旧用例 `the_branch_selector_trails_the_tabs_and_the_strip_stays_one_row` 只量了 `repository-branch` 这个**空槽位**，因此“配件跟随 Tabs”通过、真实按钮位置错误。

保留项：选择器只在 Code、与标签同一行同一基线、键盘可展开、浮层可选分支、缓存/失败/重试紧凑标记、长分支名、宽/窄两种模式、无独立工具栏行。

## 改动与决定

- **槽位不再预留空宽度**（[`src/ui/repository/view.rs`](../../src/ui/repository/view.rs) `branch_accessory`）：`repository-branch` 从 `flex_col + items_start + w(220)` 改为块盒 + `max_w(220 | 132)`。块盒宽度取内容宽度（`Select` 触发的 max-content），Ely 触发框在块布局里填满它并内部省略；因此实际按钮宽度随分支名增长到上限，**右边缘始终等于 Tabs 的 20px 内缩**（与页头 `px_5` 的 Star/Fork/Refresh 同一列）。
- **顺序改为“标记在前、选择器最后”**：`incomplete` / `cached` 紧凑标记放到 `slot` 之前，选择器成为配件行的最后一个子元素；失败/缓存状态下按钮右边缘不再跳动，也不会被标记挤离尾部留白。
- 常量语义从“选择器宽度”改为“选择器宽度上限”，窄窗仍是 132、宽窗仍是 220；交互入口（`select_branch`、`retry_branches`）、授权复核、渲染期不发请求均未改动。

## 验证

Windows 上经共享 runner（`node scripts/verify.mjs`），每条记录见 `.agents/task/runs/<id>.json`；最终结果以 PR 里的最新 head 为准。

- 几何用例改为量**实际触发框**：Ely 在触发框上注册 `field-root` debug selector，Code 页只有一个 Ely field，所以那是真正可点的按钮；用例同时断言它与 `repository-branch` 槽位四边相等（按钮填满槽位，测的不是包装层）。
- `the_branch_selector_paints_at_the_header_inset_and_the_strip_stays_one_row`：1240/900/760/680/560 五个宽度下，触发框右边缘等于页头 `repository-refresh-all` 的右边缘（同一侧留白）；短名 `main` 测量值小于上限（证明不是固定空槽）；长分支名在上限处省略且右边缘不动、仍单行、不覆盖标签；band 仍贴标签条边框、无独立工具栏行、Issues/Pull requests 上选择器消失。
- `the_painted_branch_trigger_takes_click_and_keyboard_at_its_trailing_edge`：在触发框右边缘内侧 6px 按下，共享浮层 `option-list` 出现，`down enter` 真正切到 `feature/docs-polish`；在标签条自己的尾部留白（按钮之外、距条右边缘 6px）按下则不出现浮层、分支不变。
- `a_cached_branch_failure_stays_a_compact_mark_inside_the_tab_row` 增补：有缓存标记与重试时选择器仍等于配件右边缘、仍贴页头内缩，且标记都在选择器左侧。

未覆盖：真实原生窗口的视觉与 DPI 缩放由负责人做最终集成验收；GPUI 测试平台证明布局与命中/键盘路径，不替代 150% DPI 原生观感。

## 后续

- 若负责人进一步指定选择器宽度固定（而非随文本），只需把 `max_w` 换成固定 `w`，测试中的短名/长名宽度断言随之调整；当前实现按“右边缘固定、宽度随文本”验收。
