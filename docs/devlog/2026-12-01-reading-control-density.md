# 阅读控件密度：标签内缩与反应胶囊高度

- 日期：2026-12-01；任务 ID：`reading-control-density`；执行者：基层 Agent。
- 状态：实现与针对性自动化验证完成，按最新提交跑 CI 与 Codex 审查后合并；负责人视觉验收在 `main` 上进行。
- 目标：按负责人截图 1/2，缩减共享标签胶囊的水平内缩，并把反应胶囊的垂直留白加大约 2 logical px/侧，同时不改高度、配色、描边、换行与基线。

## 观察到的失败与基线

- 截图 1（列表与详情共用的 GitHub 标签胶囊）：`dev` / `enhancement` 等短标签两侧仍有明显空隙，旧值 `.px_2p5()`（16px rem 下 10 logical px/侧）来自上一轮“加宽 2px”的返工。
- 截图 2（Issue/PR 反应胶囊）：胶囊上下仍贴得紧，旧值 `.py_0p5()` 只给出 2 logical px/侧的垂直内缩。
- 基线复现方式（修复后用作回归）：把两个控件临时改回旧值，`detail_label_chip_keeps_its_height_and_uses_six_side_pixels`、`selected_home_row_has_no_edge_marker_and_label_pills_use_six_side_pixels` 期望 6px 内缩、以及 `reaction_pills_centre_emoji_and_count_and_wrap_large_counts_in_both_palettes` 的 5px 垂直带都会失败。

## 改动与决定

- `src/ui/work_item_visuals.rs`：共享 `render_label_chip` 的 `.px_2p5()` → `.px(px(6.0))`。高度 `control_height(Sm) * 0.78`、`rounded_full`、1px 描边、`max_w(240)`、截断、tooltip 与主题配色不变，改动的只是文本两侧内缩，因此短标签会明显收窄，长标签的截断宽度增加 8 logical px。
- `src/ui/reaction_chips.rs`：共享反应胶囊 `.py_0p5()` → `.py(px(4.0))`，其余 `px_2`、`gap_1`、`items_center`、`justify_center`、统一 `line_height(1.4em)`、`flex_none` 与换行行为不变。emoji 与计数仍在同一条行盒上居中；每颗胶囊等高增高，长计数只加宽自身，窄宿主仍整颗换行。
- 两个控件仍是列表与详情、Issue 与 PR 共用的唯一入口，因此 Home/全局列表/仓库列表/详情标签与描述/时间线评论的反应胶囊一次性同步，不新增第二套几何。
- 文档：`docs/global-work-items.md` 记录标签胶囊的 6 logical px 水平内缩；`docs/issue-detail.md` 记录反应胶囊的 4 logical px 垂直内缩（PR Conversation 共用同一组件，故不重复数值）。

## 验证

均在当前 worktree 通过 `node scripts/verify.mjs -- cargo ...` 运行（真实测试计数取自运行记录）：

- `cargo test --locked --bin githux six_side_pixels`：2 passed / 0 failed（`detail_label_chip_...` 与 `selected_home_row_...`）；两条都从真实绘制 bounds 反推内缩＝6 logical px，并断言胶囊高度仍等于 `control_height(Sm) * 0.78`。运行 `a0398a2b`。
- `cargo test --locked --bin githux ui::reaction_chips`：1 passed / 0 failed；暗色 Geek Neutral 与浅色 palette 下断言 emoji/计数到上下边框的实际距离为 5 logical px（1px 描边 + 4px 内缩），垂直居中 ≤0.5px、等高、`colors.border` 描边、全圆角，以及长计数在 210px 宿主中整颗换行且不越界。运行 `e422af0c`。
- `cargo test --locked --bin githux app::pages::`：110 passed / 0 failed / 1 ignored；正式 Issue 与 PR 页面的反应胶囊断言同步收紧到 4.5 logical px 垂直带，标签行、页头几何与阅读布局回归全部保留。运行 `cbed849d`。
- `cargo fmt --all -- --check` 通过（运行 `b83718e0` 先暴露只由一次性编辑造成的 import 顺序差异，修正后复跑通过）。
- 同步基线 `ba1b7c6`（PR #162 命令面板搜索）后的组合复跑：`cargo test --locked --bin githux six_side_pixels` 2 passed（运行 `25e8d2ed`）、`cargo test --locked --bin githux app::pages::` 117 passed / 0 failed / 1 ignored（运行 `b432e4f0`，用例数因上游新增测试增加）、`cargo fmt --all -- --check` 通过（运行 `1a4f5628`）。
- 再次同步基线 `0dd8f8f`（PR #160 时间线间距与隐式 PR close）后的组合复跑：`six_side_pixels` 2 passed（运行 `a7b10080`）、`app::pages::` 117 passed / 0 failed / 1 ignored（运行 `ae539fd5`）、`cargo fmt --all -- --check` 通过（运行 `efa62935`）。该提交改了时间线事件行与标签事件的呈现，是本改动的真实消费方，因此这轮复跑覆盖了标签胶囊在时间线里的实际布局。
- 未执行：`cargo clippy --all-targets` 本地直跑、四平台本地构建与真实 Windows 原生窗口复核。本轮只改两个共享常量与对应断言，依赖最新提交的 CI 覆盖编译与 lint；原生观感由负责人在合并后的 `main` 验收。

验证边界：测试平台使用确定性文本系统，断言的是真实布局/绘制 bounds（胶囊、emoji、计数、边框 quad），不是 Windows 原生 emoji 字形与像素观感。共享控件没有独立 example，本轮也不新增预览；密度调整按负责人截图与真实列表/详情/时间线消费方在同一套断言上核验。

## 后续

- PR 创建后补链接；按最新提交跑 CI 与 Codex 审查，清理历史线程后按工作流合并。
- 原生密度观感（尤其长标签截断与多行换行）由负责人在 `main` 上最终验收。
