# 浮层不再保留已撤销的仓库行

- 日期：2026-12-04，任务 `palette-revoked-repositories`；PR [#203](https://github.com/nocpiun/githux/pull/203)。
- 目标与状态：修复 PR #195 审查（评论 7399748420）指出的授权缺口，以及 PR #203 首轮审查的两项后续问题；实现与离线回归完成，待审查。

## 改动与决定

审查指出：确认的 401 会清空侧栏仓库行，但已经打开的 Command Palette 仍显示它打开时复制的私有仓库名。

- 触发条件：浮层已打开 → 当前账户的仓库列表被撤销（`Accounts::clear_revoked_repositories` 发布空行/失败态，或同一账户重新读取得到新列表）。
- 修复前行为：`palette::Session` 在打开时复制 `Shell::repositories`，之后只由 `Shell::sync_accounts` 更新侧栏行；浮层里的仓库名与该位置的高亮仍然保留。Enter 当时不会真的打开仓库（`run_command` 用当前列表重新解析 `repo:` 值），但已撤销的名称仍被渲染。
- 修复后行为：`Shell` 在发布新行时（`sync_accounts` 生产投影，测试辅助 `set_repositories` 同一方法）调用新的 `Session::sync_repositories`，用当前授权列表重建页面/已打开标签/仓库三类行。已撤销的仓库行立即消失；页面与已打开标签的命令不受影响，浮层保持打开并可继续使用。
- 取舍：选择重建而不是关闭浮层，避免一次授权变更未经用户操作就丢弃查询与结果。只处理仓库行；GitHub 搜索类别已有自己的授权令牌失效路径，账户切换本来就通过 `cancel_account_scoped_view_state` 关闭浮层。

### 首轮审查后的两项修复

- **输入完整 `owner/repo` 的本地入口**：浮层打开时捕获的 `PageReadSession` 只做账户上下文校验（`verify`），确认的凭据拒绝不会改变上下文，所以该入口仍会提供一个用户键入的仓库并允许打开。新增 `Search::can_offer_repository`，在 `verify` 之外要求 `RepoService::can_publish_repository_list`（同一账户上下文且捕获后未推进凭据拒绝代次），并只用于这个本地入口。触发条件是「浮层先打开、拒绝后到达」；拒绝后再打开浮层会捕获新代次，属于新的读取尝试，其分类结果照既有契约呈现。
- **刷新不得移动 GitHub 结果的选中项**：首版在重建本地行时把 `cursor` 收敛到本地命令数，但激活的 GitHub 类别列表与本地行无关，收敛会让 Enter 改跑另一个搜索结果。现在刷新完全不改 `cursor`；渲染与激活路径本来就按当屏行数收敛，失效的旧位置不会越界。
- 主题文档：`docs/global-search.md` 补充 Local 列表、输入完整 `owner/repo` 入口与侧栏授权状态的同步关系。

### 第二轮审查后的修复

- **Enter 只执行当前帧高亮行**：首版重建结果时仍按索引激活，审查指出：若 `lin-dev/outside` 位于键入仓库 `lin-dev/outside-tools` 之上，拒绝记录后、控制器尚未回收侧栏行时，`shown()` 已不再给出前者，Enter 会用同一索引执行后者。现在 `palette::Session` 记录每帧实际绘制的动作（`rendered`），Enter 把这一个动作交给点击路径已有的身份校验（`palette::still_offered`）；动作仍在结果中则执行它（即使位置改变），已消失则什么都不执行并保留浮层。没有绘制过该位置的场景仍按索引收敛。
- 反向验证：临时改回 Enter 传 `None` 并恢复 cursor 收敛后，run `81ccdaa2-c9d9-4397-96d2-73afe704a15c` 中 `a_confirmed_rejection_retires_the_palette_rows_and_the_typed_fallback` 失败于 “Enter must not run the row that moved into the highlighted position”（实际打开了 `lin-dev/outside-tools`），`a_repository_list_refresh_does_not_move_a_github_results_highlight` 失败于高亮从 100 被收敛到 5；恢复修复后 run `35c92fc2-696b-4621-892c-b26c42e517a5` 的 palette 用例全部通过。`ui::palette::tests::a_drawn_action_that_left_the_results_does_not_resolve_to_its_replacement` 单独覆盖“消失的动作不解析成占位行”。
- 验证边界：测试直接调用 `Shell::on_palette_key` 派发 Enter，以避开测试平台在按键分发前的自动重绘；真实窗口里每次按键前若有待绘帧，GPUI 会先画该帧，那时高亮已经随新结果更新，Enter 执行的仍是屏幕上的那一行。

### 第三轮审查后的修复

- **帧内高亮必须用收敛后的索引**：渲染会把存储 cursor 收敛到当帧结果数（`cursor.min(count - 1)`），但上一版 Enter 按存储 cursor 读取绘制动作；当 cursor 超出帧行数时读不到动作，退回实时索引。审查给出的场景是由此在授权变化后关闭 Local 浮层或执行别的行。现在 `Session::rendered_cursor` 与 `rendered` 在同一帧写入，Enter 只解析帧实际高亮的那一行。
- 反向验证：把 Enter 改回读取存储 cursor 后，run `01134ee8-b6ed-427a-a614-d74d4f785631` 中 `enter_uses_the_clamped_highlight_the_frame_drew` 失败于浮层被关闭；恢复后 run `8dc2bb18-427b-4c87-b5cf-c173c2839b90` 通过。
- 验证边界：该用例用 `sync_repositories` 模拟“已授权行改变但尚未重绘”的窗口，再直接派发 Enter；真实重绘时高亮会按新结果更新，Enter 仍执行屏幕上的那一行。

## 验证

- 先复现：在未修改的 `41df318` 上新增回归 `ui::tests::a_revoked_repository_list_retires_the_open_palettes_copied_rows`，run `2acb2889-855e-4951-bd09-f0cd6d4b3c50` 失败于 “a revoked repository name must not stay in the already-open palette”。
- 修复后：同一回归 run `898f1ff8-7bcd-41d2-8b75-cedea0c106f6` 通过；全量 `cargo test --locked --bins --tests` 1928 passed / 0 failed（run `4eb544c6-db0e-4c95-bdb3-e45f7f86e22e`），`cargo clippy --locked --all-targets -- -D warnings`（run `9d631f46-3707-40be-ad01-ddb5ed15d286`）、`cargo build --locked`（run `7868d930-7aac-4b01-8760-0d55e3e4b15c`）与 `cargo fmt --all -- --check`（run `7e55038d-e0f0-411f-a24f-9e8714c096cc`）均通过；日志在 `.agents/task/runs/`。
- 该回归用合成数据：打开浮层、输入仓库全名使它是唯一结果且高亮在第 0 位，然后以撤销后的投影（账户保留、仓库行清空）刷新，断言名称不再出现、浮层仍在、Enter 不打开该仓库，随后仍可用 “settings” 进入 Settings 页面；最后直接用已撤销仓库的 `repo:` 值调用 `run_command`，确认激活按当前列表解析而不是按旧副本。
- 首轮审查修复的回归：`ui::tests::a_confirmed_rejection_retires_the_palette_rows_and_the_typed_fallback` 使用真实 `Accounts` 控制器、`AccountService` 与按 URL 应答的合成传输：先确认浮层能命中侧栏私有仓库名和键入的侧栏外仓库，再由控制器上下文记录确认拒绝并驱动真实的行撤销，断言两者都消失、浮层仍在、Enter 不导航；`ui::tests::a_repository_list_refresh_does_not_move_a_github_results_highlight` 断言刷新不移动 GitHub 类别下的高亮。
- 反向验证：临时恢复首版逻辑（`authorized` + 收敛 cursor）后，run `2be66c11-fb34-430d-8e6b-fae58d34ee0d` 中两个新回归分别失败于 “the typed fallback must not outlive the authorization that captured it” 与 “rebuilding the Local rows must not reselect a GitHub result under the cursor”；恢复修复后分别通过（run `744d9af2-ca12-431e-be3c-6bdb63532220`、`932efb7e-3ba9-43f6-a24f-ca60724b0b9f`）。
- 验证边界：GPUI 测试平台上的合成传输与上下文，不是实时 GitHub、Windows 原生输入或真实 PTY；拒绝由 `RepoService::credential_rejected` 主动记录，不经过一次真实 401 响应，但产出的注册表和缓存拒绝状态与生产中相同。详见 [L002](../../LESSONS.md#l002模拟验证要写清边界)。

## 后续

- 待 PR 审查与 CI 通过；期间维护 `delivery-state.json` 的裁决与合并权限记录。
