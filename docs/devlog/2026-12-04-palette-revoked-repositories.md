# 浮层不再保留已撤销的仓库行

- 日期：2026-12-04，任务 `palette-revoked-repositories`；PR 创建后补充链接。
- 目标与状态：修复 PR #195 审查（评论 7399748420）指出的授权缺口，实现与离线回归完成，待审查。

## 改动与决定

审查指出：确认的 401 会清空侧栏仓库行，但已经打开的 Command Palette 仍显示它打开时复制的私有仓库名。

- 触发条件：浮层已打开 → 当前账户的仓库列表被撤销（`Accounts::clear_revoked_repositories` 发布空行/失败态，或同一账户重新读取得到新列表）。
- 修复前行为：`palette::Session` 在打开时复制 `Shell::repositories`，之后只由 `Shell::sync_accounts` 更新侧栏行；浮层里的仓库名与该位置的高亮仍然保留。Enter 当时不会真的打开仓库（`run_command` 用当前列表重新解析 `repo:` 值），但已撤销的名称仍被渲染。
- 修复后行为：`Shell` 在发布新行时（`sync_accounts` 生产投影，测试辅助 `set_repositories` 同一方法）调用新的 `Session::sync_repositories`，用当前授权列表重建页面/已打开标签/仓库三类行。已撤销的仓库行立即消失，高亮位置被收敛；页面与已打开标签的命令不受影响，浮层保持打开并可继续使用。
- 取舍：选择重建而不是关闭浮层，避免一次授权变更未经用户操作就丢弃查询与结果。只处理仓库行；GitHub 搜索类别已有自己的授权令牌失效路径，账户切换本来就通过 `cancel_account_scoped_view_state` 关闭浮层。
- 主题文档：`docs/global-search.md` 补充 Local 列表与侧栏授权状态的同步关系。

## 验证

- 先复现：在未修改的 `41df318` 上新增回归 `ui::tests::a_revoked_repository_list_retires_the_open_palettes_copied_rows`，run `2acb2889-855e-4951-bd09-f0cd6d4b3c50` 失败于 “a revoked repository name must not stay in the already-open palette”。
- 修复后：同一回归 run `898f1ff8-7bcd-41d2-8b75-cedea0c106f6` 通过；全量 `cargo test --locked --bins --tests` 1928 passed / 0 failed（run `4eb544c6-db0e-4c95-bdb3-e45f7f86e22e`），`cargo clippy --locked --all-targets -- -D warnings`（run `9d631f46-3707-40be-ad01-ddb5ed15d286`）、`cargo build --locked`（run `7868d930-7aac-4b01-8760-0d55e3e4b15c`）与 `cargo fmt --all -- --check`（run `7e55038d-e0f0-411f-a24f-9e8714c096cc`）均通过；日志在 `.agents/task/runs/`。
- 该回归用合成数据：打开浮层、输入仓库全名使它是唯一结果且高亮在第 0 位，然后以撤销后的投影（账户保留、仓库行清空）刷新，断言名称不再出现、浮层仍在、Enter 不打开该仓库，随后仍可用 “settings” 进入 Settings 页面；最后直接用已撤销仓库的 `repo:` 值调用 `run_command`，确认激活按当前列表解析而不是按旧副本。
- 验证边界：这是 GPUI 测试平台上的合成投影，不是真实 PTY/Windows 原生输入或真实 401 会话；账户控制器侧的真实拒绝路径由 `src/app/accounts/tests.rs` 的既有 401 用例覆盖。详见 [L002](../../LESSONS.md#l002模拟验证要写清边界)。

## 后续

- 待 PR 审查与 CI 通过；期间维护 `delivery-state.json` 的裁决与合并权限记录。
