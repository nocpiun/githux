# 2026-12-02：Settings › Accounts 的 Add/Replace 改为应用级模态（settings-account-modal）

任务 `settings-account-modal`，分支 `fix/settings-account-modal`，提交基线 `72e861d`。目标是让 Add account 与 Replace PAT 打开真正的应用级模态，而不是在已保存列表下方插入表单。

## 基线观察

- `SettingsBinding::open` 只设置 `FormMode`；`accounts::content` 在列表后追加 `settings-form-rule`、`settings-pat-form` 和动作行。
- 打开表单会改变页面高度并把表单滚到可视区；没有整窗 scrim，点击页面其他位置不会关闭，Tab 仍能离开表单。
- 既有账户控制器、掩码输入、焦点返回、过期/旧响应和错误状态逻辑已经存在，本次不复制这些能力。

## 实现

- `src/ui/settings/accounts.rs`：把操作消息抽成 `status_message`；关闭状态仍在列表下方显示真实失败，打开模态时只保留在卡片内，避免同一消息重复。新增 `dialog(binding, cx)`，用 Ely `overlays::Dialog` 承载既有 token 表单：
  - 标题为 `Add account` 或 `Replace personal access token`，Replace 时卡片内显示目标身份与 `Replacing this account only.`。
  - `focus_first(masked input)`；Ely `Dialog` 负责整窗 scrim、Tab trap、Escape、`Backdrop` 点击关闭和焦点交回。
  - 仍复用 `PasswordInput`、帮助链接、提交门槛、loading/unavailable/primary 控件以及既有 `SettingsAction`。
  - 关闭、Escape、scrim、Cancel 都走 `SettingsBinding::close`：取消在途提交、重建输入实体清空秘密，并把焦点还给 `Add account` 或原行 `Replace PAT`。
- `src/ui/settings/layout.rs`：移除打开表单时滚动到底部的逻辑，`Render` 在页面根层渲染 `accounts::dialog`。`Dialog` 的 `raise` 会把 scrim 与卡片绘制在窗口层，因此正式 Shell 的 island 裁切和预览窗口都不会截断模态。
- `src/bin_support/settings_fixture.rs`：增加 `Scenario::Empty`，让预览与测试都能从零账户开始验证首次 Add。
- 官方 Shell 不需要额外接线：`focus_accounts_form`、`settle` 和 `sync_pages` 继续使用同一个 `SettingsBinding`/`Accounts` 控制器；现有 Shell 账户回归仍走这些入口。

## 验证

全部通过 `node scripts/verify.mjs`（记录在 `.agents/task/runs/`）：

| 检查 | run | 结果 |
| --- | --- | --- |
| `cargo fmt --all` | `55924457`（`--no-lock`，格式化） | exit 0 |
| `cargo check --locked --example settings` | `57361621` | exit 0；slot wait 716s，执行 87.7s |
| `cargo test --locked --example settings settings::` | `dafc600f` | 25 passed, 0 failed（含 4 项新增模态用例）；slot wait 175s，执行 97.2s |
| `cargo test --locked --bins --tests` | `c1827788` | 1865 passed, 0 failed, 9 ignored（含 `formal_shell_*` 账户与 Settings 组合）；slot wait 1091s，执行 137.8s |
| `cargo clippy --locked --all-targets -- -D warnings` | `d3e1d4a6` | exit 0；slot wait 75s，执行 251s |
| `cargo build --locked` | `ad5f88f8` | exit 0；slot wait 1286s，执行 99.8s |
| `cargo build --locked --example settings` | `8a5afa61` | exit 0；slot wait 175s，执行 21.4s |
| `git diff --check` | — | 无输出 |

首次聚焦测试 `c2ba29d3` 有 1 项失败：新增用例要求过期 PAT 的控制器状态为 `StatusTone::Warning`，实际是 `Error`（文案含 401）。这是测试断言对既有状态语气写得过窄，不是模态行为失败；既有的 `authorization` 映射仍按行级状态区分 Warning，操作消息保持 Error。改为接受 `Warning | Error` 且必须点名 401 后重跑通过，未改产品代码。

模态用例实际覆盖：`add_account_opens_an_application_modal_without_reflowing_the_page`（页面 `settings-accounts-content`/两行账户包围盒在开关前后完全一致、无 `settings-form-rule`、帮助链接左对齐、scrim 点击关闭并回焦）、`dialog_traps_tab_and_closes_on_escape_or_cancel`（8 次 Tab 不逸出、Esc 与 Cancel 都回焦、草案清空）、`the_first_account_is_added_from_the_modal_on_an_empty_page`（`Scenario::Empty` 首次添加）、`an_expired_pat_keeps_the_dialog_open_and_dismissal_is_secure`（拒绝保留模态与状态、关闭后清空、晚到回复不重开）。`double_submit_and_cancellation_use_existing_controller` 追加了取消后晚到回复不重开且输入为空的断言。

## 与当前 main 的组合（2026-12-02）

PR #180 的首轮 CI 在旧基线上有一项失败：`app::pages::profile::tests::uncached_offline_and_online_recovery_work_without_masking_errors_as_absent_readme`（Profile 显示 `Error(NotCached)`，历史 provenance 已标记 `revalidation_failed`）。主分支随后合入 Profile 相关 #179/#181，因此在当前 `origin/main`（`7b6147d`）上合并后重验实际组合：

| 检查 | run | 结果 |
| --- | --- | --- |
| 失败 Profile 单测（当前组合） | `2902f1d1` | 1 passed, 0 failed |
| `cargo test --locked --example settings settings::` | `a309d781` | 25 passed, 0 failed |
| `cargo test --locked --bins --tests` | `66c0d846` | 1883 passed, 0 failed, 9 ignored |

旧 CI 的 Profile 失败在当前 main 组合上未复现，未修改任何 Profile 或生产代码。

main 继续前进时按同一规则重验实际组合，而不是把旧 head 的通过结果当成新基线：

| main 基线 | 检查 | run | 结果 |
| --- | --- | --- | --- |
| `68f2e55`（#182 shell geometry） | `cargo test --locked --bins --tests` | `84c0e054` | 1887 passed, 0 failed, 9 ignored |
| `68f2e55` | `cargo fmt --all -- --check` | `5481f292` | exit 0 |
| `6b384cd`（#178 releases browser） | `cargo test --locked --bins --tests` | `3a917128` | 1893 passed, 0 failed, 9 ignored |
| `6b384cd` | `cargo test --locked --example settings settings::` | `23e55ba6` | 25 passed, 0 failed |

main 快速前进期间，等待器分别因 base_changed 返回；每次都在合并当前 ref 后重跑上述组合，并重新请求 current-head 审查。合并只使用最终 waiter 返回的 current-base `checks_ready`，不使用旧 head 的 clean 或旧基线的合成 CI。

## 未覆盖与边界

- GPUI 测试平台验证布局、焦点、点击、键盘和 quad 颜色；不替代 Windows 原生输入法、DPI、真实窗口观感和真实 PAT 验收。
- 负责人提供的截图只作本地设计参考，未发布到仓库；本任务按任务说明实现应用级模态，不把截图本身当作已实现标准。
- 最终视觉与整体 dogfooding 由负责人对集成后的 `main` 统一验收。
