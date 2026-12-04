# Settings 重验在拒绝记录写入失败时仍退役私有列表

- 2026-12-05，任务 `settings-rejection-journal`，分支 `fix/settings-rejection-journal`；起始基线 `41df318`，提交前已 rebase 到当时的 main `6621d24`（含 #195/#203/#210）。状态：待审查（[PR #207](https://github.com/nocpiun/githux/pull/207)）；负责人已按缓存启用/禁用回归与 Proval 7423069317 完成集成验收，剩余门槛是最新 head 的 CI 与自动审查。
- 来源：PR #195 审查 [comment 7399748420](https://github.com/nocpiun/githux/pull/195#issuecomment-7399748420) 的第三个阻塞项与[范围裁决 7399855590](https://github.com/nocpiun/githux/pull/195#issuecomment-7399855590)。该裁决确认这与 #195 的分页无关，可在 main 上独立修复，因此不引入 #195 的任何 diff。

## 改动与决定

`AccountService::revalidate()`（Settings 账户行 Revalidate 的入口）在收到已分类 401 时本来就会调用 `account_cache::reject`，但其进程内拒绝代次只在缓存门禁成功时由 `cache_event` 间接推进。在线-only 会话（`AccountService::open`、应用启动时缓存打开失败的回退）没有缓存门禁，因此当 `reject` 因 `cache_recovery` 写入失败而返回错误时，注册表代次保持不变，`apply` 的“未切换账户则恢复上一份列表”分支把被拒凭据下读到的私有仓库重新显示出来。普通仓库读取路径不存在此问题：`RepoService::credential_rejected` 在写 journal 之前先调用 `AccountRegistry::record_credential_rejection`。

修复：在 `src/data/accounts.rs` 的同一提交锁内，于 `reject` 之前对**活动账户**推进注册表的进程内拒绝代次，随后仍执行原有的 journal/门禁尝试。运行时的 `revalidated()` 也提前到 journal 错误返回之前：journal 只服务下一次启动，本次运行必须停止把被拒凭据展示为 Verified，而 epoch 推进正是让控制器重读列表、而不是恢复上一份的原因。注册表拒绝代次与缓存侧的两层状态是两回事：`CacheAuthorization` token 是进程内、不可持久化的展示代次，只让消费方已复制的 UI 值失效；持久私有读取由 `check_access` 校验，进程内 suspension 由 `check_local_access` 负责。在线-only 会话两者都不存在，journal 写入失败时更不能代替注册表判定。选择活动账户条件是因为 Settings 可以对任意已保存账户重验，而屏幕上的列表只属于活动账户：非活动账户被拒只退役它自己的缓存门禁，不清空当前列表（`clear_revoked_repositories` 用 `can_publish_repository_list` 清行，该判定同时也校验活动 `AuthContext`）。代价是：拒绝非活动账户时依赖其缓存门禁阻止它变为活动账户后读旧列表，与改动前一致。

未改动的行为：5xx/403/404/429 与网络错误不推进代次，也不记录拒绝；401 在 journal 成功时仍返回 `LoginError::GitHub(Unauthorized)`，journal 失败仍返回 `CredentialSave`，账户目录不变、账户不被移除；替换凭据仍清空旧聚合并要求逐仓库证明；迟到回复仍因 epoch/context 检查保持 `StaleContext`。

契约写入[账户目录](../account-persistence.md)与[账户生命周期](../cache-account-lifecycle.md)。

## 验证

反例先在未改动的 main 工作区复现（仅新增测试）：`app::accounts::tests::settings_revalidate_with_a_failed_rejection_journal_does_not_restore_the_private_list` 在 `41df318` 上失败（run `1fb05f23`），快照显示 `Ready([alice/private-old])` 与错误状态并存。修复后同一测试通过（run `c4d29661`；加入活动账户条件后 `802d20f2`）。

rebase 到 `6621d24` 后重新做了同一对照：把 `revalidate` 的拒绝处理和状态保留一并撤回到 main 行为，两条 Settings 回归仍分别失败——`settings_revalidate_with_a_failed_rejection_journal_does_not_restore_the_private_list` 恢复出 `Ready([alice/private-old])`，`settings_revalidate_with_cache_recovery_pending_keeps_its_own_message` 的侧栏停在 `Idle`（run `a3aaa4d0`）。恢复交付内容后同一批通过（run `a2f609bc`，130 passed）。

测试走真实生产边界：`product_shell`（真实 Shell + 应用级 `Accounts` 控制器 + Settings 页面）、真实 `AccountService::open` 在线-only、临时 SQLite 账户目录、内存假凭据与 mock 传输；`/user/repos` 先返回一条 `private` 行，客户端再对同一个 `accounts.sqlite3` 注入 `BEFORE INSERT ON cache_recovery` 的确定性失败触发器，然后调用 Settings 行 Revalidate 的同一入口。断言按帧采样整个结算过程，任何一帧都不重新出现 `private-old`，结束后列表为空、侧栏为空、状态仍为错误，且 `can_publish_repository_list` 为假。

审查轮次补正（PR #207 review 7416439900）：`revalidated()` 与拒绝代次一起提前到 journal 错误返回之前。此前 journal 失败会先返回 `CredentialSave`，本次运行仍把被拒凭据显示为 Verified，epoch 也未推进，控制器仍走恢复分支。补正后同一用例新增断言：账户状态必须是 `VerificationFailed(Unauthorized)`，且列表来自重读而不是旧快照。把顺序改回旧实现时该断言失败（run `57760df3`），恢复后该用例通过（run `759eac22`），相关三组模块整批通过（run `966383b0`）。

第二条主问题是状态归属（PR #207 review 7418355598）：epoch 推进后触发的自动读取也会收到 401，其错误文案会覆盖 Settings 刚显示的 journal 失败。修复在 `src/app/accounts/mod.rs`：`autoload_if_needed` 返回它启动的读取代数，失败 mutation 启动的自动读取把该代数记为 `keep_settlement_status`，这条自动读取的失败只更新侧栏内联错误，不改写状态行。标记只活到那条自动读取结算；`start()` 在新操作开始时清空它，因此后续用户操作和无前置错误的自动读取都不受影响。去掉该判定后同一用例失败（run `474f2c98`），恢复后通过（run `4c262bb0`）。

第三轮（PR #207 review 7420723798）指出该判定读的是渲染后的 tone：失败 mutation 之后追加的 cleanup warning 会把状态改成 `Warning`，于是跳过保护。改为从 reply 本身判定（`reply.result.is_err()`），不再依赖 tone；同时 `append_cleanup_warning` 不再重复追加同一句。新增缓存启用用例 `settings_revalidate_with_cache_recovery_pending_keeps_its_own_message` 以 `BEFORE UPDATE ON scopes` 让缓存门禁失败，从而真实产生 pending 状态与 `Warning` tone；把判定改回 tone 时该用例失败（run `91f9b8ea`），恢复后四个 Settings 重验用例全过（run `21cd3003`）。

保存行为另有两项测试：`settings_revalidate_transient_failure_keeps_the_authorized_list`（500 后重读成功、列表仍在；直接断言拒绝代次未推进，因为成功结算本身会推进 epoch，失败前捕获的 context 必然过期）与 `settings_revalidate_of_an_inactive_account_keeps_the_active_list`（拒绝非活动账户时活动列表仍在且拒绝代次未推进）。后者在把条件临时改成对所有账户推进时失败（run `fccde6ad`），恢复后与前者一并通过（run `115c63eb`）。数据层对应回归为 `account_tests::revalidating_an_inactive_account_does_not_retire_the_active_accounts_list`（run `fbfec1ba`）。

缓存已启用的相近覆盖是 `account_cache_tests` 的 `failed_rejection_journal_survives_restart_and_replays_before_cache_access` 与 `failed_rejection_is_replayed_before_recovery_reissues_scope`：两者都用 `BEFORE UPDATE ON scopes` 的触发器制造缓存门禁（gate）写入失败，验证重启后重放门禁与恢复前不发绑定，不是缓存 `cache_recovery` 插入失败、也不是本次的在线-only 显示路径。

## 后续

无新增产品范围。未覆盖真实 GitHub PAT、真实 Windows 凭据管理器与原生窗口验收，由负责人在集成到 main 时统一进行。合并按最新 head 的 CI 与自动审查执行，使用默认 squash 提交信息。
