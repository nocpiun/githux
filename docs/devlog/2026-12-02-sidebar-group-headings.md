# 2026-12-02 · 左侧栏分组标题与计数

- 日期：2026-12-02（Asia/Shanghai）；任务 `sidebar-group-headings`，基线 `72e861d`；执行者：Pi（派发任务）。PR 链接见 delivery-state 与 GitHub 记录。
- 状态：待审查（实现与本地检查完成，原生观感待集成 `main` 后由负责人验收）。
- 行为约定：见 [侧栏布局](../sidebar-layout.md) 与 [产品约定](../product.md)。

## 改动与决定

移除仓库 viewport 上方聚合标题 `Repositories (N)`。计数改到每个分组自己的标题上（`Pinned (2)`、`Your repositories (7)`、`<owner> (3)`），数字取自同一次分组投影里该组实际绘制的行数，因此去重、固定与取消固定之后不会留下过期数字。`Group::count()` 只返回 `rows.len()`，没有第二套计数来源。

分组标题的文字起点改为被移除标题曾使用的 `SIDEBAR_PADDING + 8` inset（`repository_group_heading`），仍随各行滚动、仍在收起态隐藏。加载中指示点、Partial/失败提示、一次性 Retry、成功零仓库空态与 pin 保存失败提示原来挂在该固定标题下，现在由 `repository_status` 单独承担（`message` 可选、`loading` 独立）；壳体只在确有内容时渲染这条固定带，健康列表上方不留空行。

## 验证

- `every_group_title_counts_its_own_rows_and_keeps_the_old_repositories_inset`（`src/ui/sidebar_tests.rs`）：混合归属（自有仓库、组织、其他个人所有者、同一 owner 多行、分页重复项）下核对三组标题各自计数、标题都在 `repo-scroll` viewport 内、标签子节点左缘等于 16px inset、分组顺序不变；再折叠一次确认标题与计数在图标栏消失、展开后回到相同计数。fixture 显式设置 `repositories.account`，与 `sync_accounts` 生产的授权作用域一致，避免走到匿名单组回退。
- `repository_pin_button_moves_rows_without_navigating_and_keeps_keyboard_focus`（`src/app/pages/tests.rs`）扩展：固定后 `Pinned (1)` 与 `Your repositories (1)` 同时成立；Enter 取消固定后 Pinned 标题连同分组消失、owner 组回到 `(2)`；收起后计数与标题都不再绘制。
- `selected_repository_keeps_sidebar_avatars_under_contributor_pressure` 扩展：正式 Shell 混合归属下每个 owner 组都有计数。
- runner `3ab253ea-b022-4f6e-9824-943b882e0f42`：`cargo test --locked --bins --tests` 通过 1863 项、9 项忽略；`e02f445a` clippy（`--all-targets -D warnings`）、`77971acf` `cargo build --locked`、`e53e9453` fmt 与 `d4cb03f6` fmt --check 均通过。构建槽等待单独记录在各 runner 记录中。
- 合并当前 `main`（`68f2e55`，含 #182 shell 几何）后在新基线上重跑：`9279f33c` tests 1885 项通过、9 项忽略；`ad066293` clippy、`386f4081` build、`b642d9b0` fmt 均通过。合并无冲突，`src/ui/mod.rs` 的冲突点只涉及 #182 的 island 边框颜色，与本改动无关。
- 再同步 `main` `4a97966`（含 #184 的 fixture 修复）后的组合验证：`5e72fbf4` 定向运行分组标题、侧栏、固定项、侧栏头像及 `uncached_offline_and_online_recovery_work_without_masking_errors_as_absent_readme` 共 68 项全部通过；`d2c39886` `cargo test --locked --bins --tests` 1894 项通过、9 项忽略；`79f7e3f0` clippy、`4c443361` build、`ef551135` fmt 均通过。此前 #183 上的 CI 红项就是该 Profile fixture，在 #184 合入的基线上已不会复现。
- 中间失败：首版断言直接量外层 `repo-owner-heading` 的左缘（含自身 `pl` 前的盒边），拿到 0px；改为量标签子节点 `repo-group-label-*`。fixture 原先未设置 `repositories.account`，会走匿名单组路径，已补上与 `sync_accounts` 相同的账户作用域。

## 后续

原生 Windows 窗口观感（分组标题 inset、计数宽度、滚动中的标题与行关系）待集成 `main` 后由负责人验收；本轮没有新的原生截图证据。集成后完整 Windows 全量测试由协调者统一负责。
