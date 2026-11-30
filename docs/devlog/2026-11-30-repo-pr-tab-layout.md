# 2026-11-30 · repo-pr-tab-layout

- 日期 2026-11-30，任务 `repo-pr-tab-layout`（分支 `fix/repo-pr-tab-layout`，base `0d17630`，rebase 到 `c6e90f2`：含 #136 语义状态色、#138 Files changed 重排、#137 共享活动时间线），执行者：基层 Agent。
- 目标与状态：实现中 → 待审查。目标是把仓库 Code 分支选择器与 PR 详情页内标签对齐同一套页内标签条。

## 基线与复现

两处问题在同一基线（`0d17630`）可见，分别是两个不同的自制实现：

1. **仓库 Code**：分支选择器独占一行。页内 Tabs 与 `Files` / 路径表头之间仍有 `repository-code-toolbar`（`px_5 pb_2`，只装一个 220px 选择器）；同时 `repository-branches-incomplete` 与 `repository-branches-cached` 会在选择器下方各加一行文字，进一步把下划线推离标签条边框。Code 的浏览区因此比其它 tab 的起点低一整行。
2. **PR 详情**：Conversation / Files changed 使用自制 pill：`border_1` + `bg(colors.active)` + 选中加粗 + `focus_ring`，并且 `flex_wrap()`。它既没有共享下划线，也不是 `tab_underline` 的消费者，观感接近 workspace 标签条而不是仓库页内标签。

必须保留：加载中 / 枚举失败与单次重试、真实 `select_branch`（丢弃旧树/正文并重新解析固定快照）、分支无关 tab 上不出现选择器、切走再切回 Code 的授权复核；PR 侧首帧不读取文件、切回 Conversation 不重复读取、计数与 `+/-` 数字继续可见、键盘与鼠标都能切换。

## 改动与决定

- 新增 [`ui::content_tabs`](../../src/ui/content_tabs.rs)：一行页内标签条的**唯一**呈现——icon + label + 可选 trailing（计数 pill、diff stat）、共享 `TabUnderline` 探针与动效带、可选尾部配件、可选自绘 1px 基线，以及 `Role::Tab` / `aria-selected` / `aria_label` / `tab_index(0)` / Enter·Space / Left·Right·Home·End 的键盘契约。保留透明 1px 边框，使焦点环不改变任何 tab 的框，也就不改变带子的测量值。仓库页与 PR 页都改用它；不再有第三个仿制品。
- **仓库页**：删除 `code_toolbar` / `branch_picker` 的独立行，改为 `branch_accessory` 作为 `Strip.accessory`；只有 `Code` 被选中且已解析出分支时构建，`px_5` 内嵌与其它页保持一致。不完整列表与缓存分支列表收成紧凑标记（warning 图标 + `aria_label`/tooltip，`compact_status::cached`），不再各占一行，因此失败场景也不会撑高标签条。页面用 `canvas` 报告自身宽度（`RepositoryPage.width`），低于 `NARROW_SECTION_TABS = 760` 时选择器改为 132px 紧凑宽度，标签视口始终可收缩，所以永远单行。
- **PR 页**：Conversation / Files changed 改用同一控件；`divider: false`，底部基线由 `pr-pinned-header` 原有的 1px 边框提供，避免两条线。计数 pill 与 `pr-tab-files-diffstat` 仍留在各自 tab 内；`pr-tabs` 仍位于标题下方并 pin 在滚动内容之上。删除自制的 `Role::Tab` 手写键盘处理和 `FocusRing` pill。
- 交互语义未动：`select_tab` / `select_files` 仍是唯一状态入口，选择器仍只经 `select_branch`，重试仍只重试分支枚举；渲染期不发请求。

## 验证

Windows 上全部检查经共享验证 runner（`node scripts/verify.mjs`），每条记录的 exit code、构建槽等待与执行时长在 `.agents/task/runs/<id>.json`：

| 检查 | runner | 构建槽等待 | 执行 | 结果 |
| --- | --- | --- | --- | --- |
| `cargo fmt --all` | `f6d47672` | 0 s | 39.8 s | exit 0 |
| `cargo check --locked --all-targets` | `0185ece7` | 127.9 s | 174.6 s | exit 0（含 example 装配） |
| `cargo clippy --locked --all-targets -- -D warnings` | `3a939079` | 0.2 s | 125.0 s | exit 0（最终源码） |
| `cargo test --locked --bin githux -- header_tests` | `6a019f6b` | 0.2 s | 71.1 s | 4 passed |
| `cargo test ... reading_detail_tests::pr_subview_tabs` | `faa0f35a` | 0.2 s | 76.9 s | 1 passed |
| `cargo test ... ui::repository:: reading_detail_tests pr_files_integration_tests reading_baseline_tests pr_conversation_offline_tests` | `1ce22202` | 0.2 s | 105.7 s | 174 passed / 1 ignored |

`3a939079` 之前的 `f47fda07` 也是同一改动集的 clippy 通过记录；之后就 band 边框问题改了 `content_tabs.rs`，因此以 `3a939079` 为准。

Rebase 到 `c6e90f2` 后重跑同组检查（同一份实现，基线换为三条已合并 PR 之后的 main）：

| 检查 | runner | 构建槽等待 | 执行 | 结果 |
| --- | --- | --- | --- | --- |
| `cargo test --locked --bin githux -- header_tests reading_detail_tests pr_files_integration_tests` | `72c75361` | 0.2 s | 61.9 s | 9 passed |
| `cargo clippy --locked --all-targets -- -D warnings` | `2ee77177` | 0.2 s | 153.7 s | exit 0 |

`src/app/pages/pull_request.rs` 与 #136 的冲突解决为：保留 main 的 `summary(cx)` 访问器（`MountedPage::work_item` 已用它提供语义状态 chip，`render_state_chip` 原样保留），并在其后加入本任务的 `tabs_underline` / `tab_focus` / `tab_band_for_test`；`known_title` 由 main 的 `work_item` 取代，不再重复。`docs/pr-conversation.md` 与 #137 的冲突解决为合并同一段：时间线文案（Activity 侧作用域重试、continuation 保留 cursor）与本任务的共享标签条描述同时保留。

过程中的真实失败：`20b17446`（header 测试）报告 `gap 2px`。定位方法是把 tab 探针自身 bounds 读出来（临时 `TabUnderline::measured` 探针，随后作为测试访问器保留）：tab 的 `border_1` 让 `inset_0` 探针落在 padding box，导致共享带比 tab 框左右各缩 1px、底边上移 1px。修复是 tab 在任何状态都不画边框（键盘焦点改为底色填充），`measured(0)` 与 tab 的 debug bounds 逐次相等，`gap` 回到 1px（标签条自身的下边框）。`369ac159` 则暴露 band 与 tab 布局框有 <0.2px 的设备像素取整差，测试改为 0.5px 容差而非精确相等。

新增/改写的自动用例：

- `src/ui/repository/header_tests.rs::the_branch_selector_trails_the_tabs_and_the_strip_stays_one_row`：1240/900/680/560 四个宽度下断言选择器与 tab 同行、`repository-code-toolbar` 不存在、文件树顶边贴合标签条底线、选择器在窗口内且在每个 tab 之后、共享带落在标签条边框上（0–1px）、band 覆盖 tab 的整个框、宽度按紧凑规则取 132/220；切到 Issues / Pull requests 时选择器与配件都消失，切回 Code 恢复。
- `src/app/pages/reading_detail_tests.rs::pr_subview_tabs_use_the_shared_strip_and_keep_their_state`：两 tab 同行同高、共享带落在 pin 头唯一基线上、标题在上/正文在下、计数与 diff stat 在 tab 框内；鼠标与键盘往返只读取一次文件页；760px 窄窗下 stat 仍在 tab 内。
- 既有 PR 用例（`pr_files_integration_tests.rs`、`reading_baseline_tests.rs`、`reading_detail_tests.rs` 其余断言）继续通过，说明选择器与 pin 行为未被破坏。

未覆盖（真实原生验收边界，按 L002）：本任务的自动断言只在 GPUI 测试平台的真实布局/绘制上运行。150% DPI 原生窗口、长分支名与长仓库标题的实际省略、鼠标点击展开选择器浮层后的选择、真实滚轮/触控板下 pin 头与带子的观感，仍需负责人在原生 Ely 窗口确认；`tests` 与预览共用合成 fixture，不访问 GitHub。

## 审查反馈（第一轮）

Codex 对 `7a5a997` 提出一条 P2：分支缓存回退时 `cached_region` 会把 cache age 与完整 “Retry branches” 按钮一起塞进 `flex_none` 配件，窄窗下可能挤占五个 tab 的宽度并在内部换行，使标签条变高、下划线离开基线。修法：标签条配件不再复用 `cached_region`，改为同一行内的紧凑表示——`repository-branches-cached`（`compact_status::cached`，最多 104px、nowrap + 裁剪，完整句子在 aria/tooltip）与 `repository-refresh-branches`（`compact_status::failed` 重试图标，鼠标/Enter/Space 单次重试）；配件自身 `overflow_hidden`。新增 `header_tests::a_cached_branch_failure_stays_a_compact_mark_inside_the_tab_row` 覆盖 1240/760/680/560：缓存标记与重试都在标签行内、行高不随宽度变化（不换行）、配件在条内且不覆盖任何 tab、下划线仍贴基线。

验证（同一 runner，见 `.agents/task/runs/`）：`0de2aaac` 头部测试 5 通过；`42a3b1b9` 失败指示 + 头部 + PR 详情 + Files 集成 21 通过；`f248d566` clippy `--all-targets -D warnings` exit 0。

## 后续

- 视觉接受由负责人对 main 集成结果判断；本任务不逐 PR 停顿等待。
- 若日后 Settings 的分类标签或 Profile Overview 也要并入同一控件，应在本模块补能力（例如紧凑/侧边形态），不要再复制一份实现。
