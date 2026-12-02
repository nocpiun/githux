# 页内下划线 Tab 与 PR 行状态元数据一致性

- 2026-12-02，任务 `reading-component-consistency`，分支 `fix/reading-component-consistency`；PR 链接待创建后补充。
- 目标与状态：实现完成，待 PR 审查。范围是负责人对照图一/图二指出的两处同一语义控件不一致，不含分页逻辑改造。

## 改动与决定

**一、页内横向下划线 Tab 只保留一份呈现。** 仓库内容 Tabs 与 Pull request Conversation / Files changed 已使用 `src/ui/content_tabs.rs`；本页窄态 Settings 共用同一组主题参数和 `src/ui/tab_underline.rs`。Profile Overview / Repositories 仍是第二份实现：固定 112px/130px 宽度、`justify_center`、`SEMIBOLD`、只属于 Profile 的 `.hover(bg(hover))`。

- Profile 条改为调用 `content_tabs::render`（`divider: true`、`inset: 0.0`、无 accessory），复用同一 `TabUnderline`、同一 `fitted_label` 字重占位层和同一键盘/`Role::TabList` 语义。固定宽度、居中、Profile 专属 hover 背景与手写键盘处理一并删除，行为改由共享控件提供。
- 随后把窄态 Settings 的分类项也收敛到同一 `content_tabs::draw_tab`：`settings/layout.rs` 不再逐项重复 padding、图标尺寸、hover、focus 和 key handler，只保留自己的横向滚动容器、focus observer reveal 与 `shrinkable: false`（整标签不省略）。宽屏 sidebar 与 `settings-category-*` selectors 不变。共享 `Item` 因此增加 `shrinkable` 字段；仓库/PR/Profile 传 `true`，窄态 Settings 传 `false`。
- 共享控件的行为保持不变：活动 2px `accent` 下划线、hover 只改文字颜色、键盘 focus 用背景色填充 tab 自身盒、Enter/Space 与方向键/Home/End 选择。工作区文档标签（`src/ui/tabs.rs`）与分段筛选器（`SegmentedControl`）是不同语义控件，未并入，也未改动。
- 共享 `content_tabs` 的 strip 根节点补 `Role::TabList`（需求 `id` 才能设置 role），使仓库/PR/Profile 三条同类 tab 条对辅助技术暴露一致结构；tab 本身原有的 `Role::Tab` + `aria-selected` 未变。

**二、仓库 PR 列表去掉重复的状态文字。** `work_item_row::StateMetadata` 增加 `Omitted` 变体：不渲染状态元素、不保留空槽与额外 `gap`。仓库 PR 行改用该变体，状态只由行首彩色 glyph（Open/Draft/Merged/Closed）及其无障碍名称表达；`#number`、作者、评论数、相对时间、图标与 Open/Closed 筛选保留。Home Involved、全局 Issues/PR 与仓库 Issues 仍用 `Label`/`IssueType`，其中 Issues 的类型 chip 不是重复状态。

## 与 main 的组合

创建 PR 前同步 `main` #190（`9ac259a`，首次/发现列表滚到底续读）。两者的 Profile 路径都保留：Profile 条仍由 `content_tabs` 绘制（本轮共享 Tab 变更），Repositories 列表的 `owned_repository_continuation`、继续状态与自动追加留在原位；Profile 模块同时装配 `content_tabs` 与共享 `tab_underline`。组合下重新运行 Profile/滚动/PR 行/Tab 分组用例，见下方验证。

## 验证

- `node scripts/verify.mjs -- cargo fmt --all`（格式化后同一 worktree 再构建）。
- 最终一轮 Windows 验证合并到一次 verify：`cargo test --locked --bins --tests -- ui::repository::pulls::tests profile_tabs_share_hover_focus_and_the_animated_band overview_tab_band_covers_the_measured_tab_box ui::work_item_row_tests ui::repository::header_tests ui::settings::flow_tests pr_conversation app::pages::profile app::pages::tests::repository_pull`，80 passed / 0 failed（runner `a930c35b`）。
- 最终同步 `main` `13ded667`（含 #187 活动滚底续读、#189 Releases、#191 提交历史）。与前一基线相比只多阅读流续读，不触及 Tab/PR 行；组合验证见下。
- 在 #189/#191 基线上：`git diff --stat 81b8516` 只有本任务的 17 个文件；分组用例 `settings::flow_tests profile ui::repository::header_tests ui::repository::pulls::tests work_item_row tab_ ui::scroll::tests ui::repository::releases app::pages::tests::repository_pull` 224 passed / 0 failed（runner `639c6feb`），`cargo fmt --all -- --check` 通过（`b46f261a`）。
- 最终 `13ded667` 组合：`cargo test --locked --bins --tests -- settings::flow_tests profile ui::repository::pulls::tests work_item_row tab_ ui::scroll::tests ui::repository::releases issue_detail pr_conversation`（runner `91bec6cf`，269 passed / 0 failed），确认 #187 的活动续读与本轮的共享 Tab、PR 行状态改动同批通过。
- 与 `main` #190（`9ac259a`）重基后，同一轮分组验证：`cargo test --locked --bins --tests -- settings::flow_tests profile ui::repository::header_tests ui::repository::pulls::tests work_item_row tab_ ui::scroll::tests`，215 passed / 0 failed（runner `3652cc0a`），覆盖 #190 的 Profile 自动续读、共享滚动测试、窄态 Settings 与本地 Tab/PR 行用例。
- `cargo clippy --locked --all-targets -- -D warnings`（runner `a7c71bee`）与 `cargo fmt --all`（`bedca2f7`）通过。窄态新增断言位于 `narrow_tabs_scroll_without_content_overflow_and_keyboard_reveals_last`：pointer hover 不在分类项盒上画背景，原有 End 键滚动 reveal 最末项与共享 band 断言保留。
- 较早基线（窄态 Settings 收敛与 #190 组合前）已通过全量 Windows 检查：`cargo fmt --check`、`cargo clippy --locked --all-targets -- -D warnings`、`cargo test --locked --bins --tests`（1896 passed / 9 ignored）、`cargo build --locked`。之后改动仅组合 #190 与收敛窄态 Settings 项，已重跑 fmt/clippy 和上述分组用例；未再重跑全量套件，交由 CI 覆盖。
- 新增回归：
  - `profile_tabs_share_hover_focus_and_the_animated_band`：pointer hover 不在 tab 盒上画背景（旧实现的 Profile 专属 hover 会命中）、键盘 Right 切换后 `content_tabs` 的 focus 填充落在 tab 自身盒、共享下划线从旧 tab 出发在中途插值并落位到新 tab 的整宽，提交的 quad 使用 `colors.accent`。
  - `the_draft_row_uses_the_draft_icon_without_repeating_the_state_text`：Draft/Open 行保留状态 glyph 与 `#number`，不再有 `-state` 文本元素，作者起点紧接编号后一个共享 `gap_2`（无空槽）。
  - `closed_and_merged_rows_keep_the_state_only_in_the_glyph`：Closed 筛选中的 Merged/Closed 行同样不重复状态文字，合并行仍使用合并时间。
- 未覆盖：真实 Windows 原生窗口的 hover/动画手感与真实账户数据；本轮为 GPUI 测试平台的实际渲染断言（paint scene quad/underline），按 L002 不当作原生验收。

## 后续

- 分页交互（阅读流滚底续读 vs 页码导航）由其他执行者按 LESSONS L036 的选择依据实现，本 PR 未改任何列表的分页行为。
- 文档同步：`docs/settings.md`（共享 tab 控件与下划线）、`docs/profile-view.md`（内容标签）、`docs/repository-pull-requests.md` 与 `docs/global-work-items.md`（PR 行状态元数据），`LESSONS.md` L035/L036。
