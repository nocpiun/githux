# 仓库列表缓存明确 SSO 拒绝

- 日期：2026-12-04；任务 ID：`list-cache-denial`；执行者：基层 Agent。
- 目标与状态：实现中（本地验证完成，PR/CI/审查待交付）。修正 main 上仓库 Issues/Pull requests 列表在普通前台重读或用户选择续页时，明确 SSO 拒绝后仍可回放旧首屏的缓存行为；不做邻页预取、UI 或新的持久化子系统。

## 问题与触发条件

`CachedPageReadSession` 在在线列表读取失败时只把 401 映射为账户级凭据拒绝，其他读取错误直接返回。因此：

1. 已保存仓库/筛选的首屏。
2. 前台刷新首屏，或用户选择 Next 读取续页。
3. GitHub 返回 `403` + `X-GitHub-SSO`（适配器分类为 `GitHubError::SsoRequired`，GraphQL 路径也可能返回 `RepositoryError::SsoPartial`）。
4. 该次失败没有写入新内容，旧首屏仍留在缓存；后续离线恢复或重启恢复继续回放它。

这与 C4 冲突：明确的仓库 SSO 拒绝属于已确认的范围性拒绝；普通 403/404 仍是模糊失败，5xx/超时/断网也不是撤权证据。main 的 `only_confirmed_pull_continuation_denial_forgets_the_saved_first_page` 只存在于邻页预取分支，本次没有直接搬运其实现或依赖新的 revision/retirement 表。

先在未修改的基线补三条只经 main reader（`repository_pulls_online` / `repository_issues_online` / `repository_pulls_restore` / `repository_issues_restore`）的回归，确认失败：

- `a_confirmed_sso_denial_on_a_pull_continuation_forgets_only_that_saved_list`
- `a_confirmed_sso_denial_on_a_pull_reread_forgets_the_previous_first_page`
- `a_confirmed_sso_denial_on_an_issue_continuation_forgets_only_that_saved_list`

基线运行 `2b753f9d-…`/`03a5ddde-…` 显示 SSO 后 `restore` 仍为 `Some`；其中 Issue 用例最初还暴露了测试 fixture 的仓库 id 不匹配，已改为按仓库 id 生成响应。

## 改动与决定

- 在 `src/data/page_cache.rs` 增加模块内 `list_sso_denied`（仅 `GitHubError::SsoRequired` 与 `RepositoryError::SsoPartial`，不把成功的 REST `partial-results` 当成拒绝）。Issues 与 Pull requests 的在线首屏读取、续页读取及无代次直读回退都在 SSO 拒绝时清除对应列表首屏；401 仍走账户级 `CredentialRejected`，普通 403/404/5xx/超时/断网不清除。缓存键按数字仓库 id 与筛选隔离，其他仓库不受影响。
- 首屏参数提取为 `issue_first_parameters` / `pull_first_parameters`，读写使用同一键形状，避免失效键与实际快照键漂移。
- 首轮审查指出三处缺口，已按同一简单方向修正：
  1. 历史 Issues 分页会经 `repository_issues_cached_page` 直接读取旧游标/代次的续页；现在先确认同代次首屏仍存在，否则返回 `None`。
  2. 失效先通过 `CacheStore::entry_revision` 捕获首屏条目 id，再对同一代次的两个键调用一次事务内的 `CacheStore::invalidate_entries`；只删除被观察到的旧条目，不删除新条目的写槽，避免延迟清理擦掉替换快照或让其写票据变 `Stale`。
  3. 两个 variant 在同一事务中提交；失败时只重试同一批捕获 id，不再用无条件 `invalidate` 删除更新的替换条目。
- 第二轮审查指出续页拒绝还要处理另一 slot 的旧 fallback：一次 partial 成功后，新的 complete 刷新只写自己的 slot，续页拒绝若只删 complete，离线恢复会退回更旧的 partial。现在 `entry_revision` 一并返回 `fetched_at_ms`；续页拒绝以被服务代次的条目时间为界，捕获同代次及更旧的 variant，保留更晚发布的替换。
- 第三轮审查再指出两条关键问题，已修正：
  1. 先提交 durable retirement 标记（只标捕获 id；若某个键的 id 无法读取，则以无 revision 形式标该键，宁可多取一次也不留下可回放内容），再尝试物理删除。`read` 直接跳过标记行，所以删除持续失败时新读取仍是干净 miss，不会因重试删除而报存储错误，也不会阻止回退到另一 slot 的合法内容；已发出的 lease 仍由 `load` 的标记检查拦住。
  2. 删除“关闭仓库门禁”的回退，因为它不改动行内容：随后一次 Branches 刷新即可通过 `permission_confirmed` 重新开门，让被拒绝的列表再次可离线读取。现在标记也提交不了时保留原始 `SsoRequired`/`SsoPartial` 访问拒绝分类，同时通过 `eprintln!` 保留退休失败诊断；这避免把明确授权拒绝降级成普通缓存故障，且不改变现有缓存授权门禁行为。`recover` 负责最终清理。
  3. 与 #195 合入后的真实 main（`6621d24`）集成：冲突只在 `src/data/page_cache/repository_pulls.rs` 的两处返回路径与 `docs/repository-pull-requests.md` 的缓存段落。解决后同时保留 #195 的 `PullPageRead { reusable, persisted }` 元数据与 `repository_issues_online` 的 `expected_count` 参数，以及本实现的按条件 SSO 拒绝退休；Issues 侧合并后出现的重复 `issue_first_parameters` 定义已删除。
  4. 本轮反馈（7423618299）指出离线 `replay_legacy_repository_issues` 的旧 REST 首批没有 collection validator，会被当成“更新的替换”而漏清。现在无代次验证器的可读 slot 也纳入退休；新增回归在同一仓库/筛选下先存旧 REST 首批，再由 GraphQL 续页遇明确 SSO，断言重启后无法恢复该旧页、其他仓库不受影响且恢复不发起请求。
  5. 第四次审查指出无法读取 id 的 slot 会被续页的时间过滤丢掉。现在捕获阶段保留查询错误，`select_first_page_entries` 把不可读 slot 与可读 slot 分开处理：不可读 slot 一律以无 revision 形式退休；能识别被服务代次时只退休该代次与更旧 fallback，保留更新的替换；识别不了被服务代次时退休全部已存 slot，因为本次读取期间发布的新首屏不可能晚于一个身份未知的首屏。未存内容的键（干净 miss）仍不参与。
- 第六轮审查指出两个 `no-store` 回归其实没证明退休生效：测试包装器给**所有**响应加了 `no-store`，成功首屏因此根本没写入缓存，缓存 miss 断言自然成立。现在包装器只在“已安装取消源”的那次拒绝响应上加 `no-store`，并在发送拒绝前断言首屏可按代次恢复；续页 key 与生产代码共用同一 `pull_page_parameters`，包装器的取代写入要求 `begin_write` 成功。审查又指出仅靠首屏 miss 无法区分“真正走了 `no-store` 失效”与“普通取消分支也退休首屏”，因此用例额外先存一页续页，拒绝后直接读该续页缓存槽：票据有效时必须已失效；被取代时断言的是**原先种入的那条续页条目**在更新的预约（`begin_write`）取代原票据之后仍然存在——`begin_write` 只更新预约、不发布新条目，因此这里证明的是“较旧的拒绝不会清掉已被新预约接管的条目”，而不是“验证了新预约本身存活”或“保留了新内容”。临时禁用 `no-store` 分支时当前票据用例失败，确认覆盖了该分支。
- 第五轮审查指出两点：`no-store` 分支先做票据校验，票据被新请求取代时会以 `Stale` 提前返回，调用端看不到拒绝；共享 GraphQL runner 的改动还波及未缓存的 Profile contributions。现在 `no-store` 分支先完成账户/授权校验，再把 typed 拒绝交给适配器退休，票据失效只在非拒绝路径上报错；GraphQL 侧改为可选 `run_list_query`，仅 Issues 列表读取启用，`run_query` 与 contributions 保持原语义。新增 `no-store` 取消回归（票据有效/被取代两种）。
- 第四轮审查（7428769155）指出按状态扫描交换会误判：GraphQL 的 200+errors SSO 拒绝扫不到，可选评论数查询失败又可能被当成列表拒绝。改为 `read_list` 探针只检查本次列表主请求的 typed `RepositoryError::GitHub(SsoRequired)`，`read` 保持 `|_| None` 的原有行为；同时把 REST 与 GraphQL 读取在“已收到明确 SSO、随后才观察到取消”时的返回改为保留该 typed 拒绝，其余结果仍返回 `Cancelled`。回归改用生产分类器，并断言 token 确实被取消且调用方收到 `Context(Cancelled)`。
- 第三章审查（7427292473）指出邻页预取被取消时，已收到的 SSO 拒绝会被 `read` 的取消检查吞成 `Cancelled`，退休不执行。现在 `read` 只在请求取消、列表资源、且本次读的交换中确实记录了 403 SSO 拒绝时，返回一个明确的 `Context(SsoRequired)` 信号；列表适配器据此退休后仍返回原来的 `Context(Cancelled)`。其它资源、普通错误和成功结果保持原有取消优先级，未改通用接口。
- 同批附加说明：旧 REST 集成测试的两个首批都写进 complete slot，GraphQL 刷新会覆盖 REST 夹具。测试改为给 REST 首批有效的 next link，使其以 partial 落入 partial slot，并在拒绝前断言两个 slot 都存在；拒绝后两个 slot 都不可回读，重启后也不能恢复，其他仓库不受影响。
- 未改公共接口、未新增存储表；`entry_revision`/`invalidate_entries`/`retire_entries` 复用现有 entries id、metadata 与事务。没有引入邻页预取分支的预取机制或它的独立清单表。

## 验证

- 第九轮（确认退休标记写入失败时保留访问拒绝）与真实 main `b25690d`（#209 合入）同步后：Issues 回归 `a_failed_issue_retirement_preserves_the_sso_access_denial` 与 Pull requests 回归 `a_failed_pull_retirement_preserves_the_sso_access_denial` 各 1 passed（runs `80ff9f9c-…`、`fcbe6356-…`）；`repository_issue` 23 passed（run `fc37b6fe-…`）；`repository_pull` 58 passed（run `837a7a86-…`）；`cargo fmt --all --check`（run `24111cb2-…`）与 `cargo clippy --locked --all-targets -- -D warnings`（run `3f578aa9-…`）通过。一次错误的组合过滤命令（run `525ca686-…`）没有执行测试，未作为验证证据采用。
- 修复前的失败记录：新增回归因测试文件括号错误失败（run `cbe72569-…`），修正后因测试辅助函数被误删失败（run `ca9d42fa-…`）；两次均已在后续修正，不代表产品行为失败。
- 与真实 main `980ab10`（#208 合入）同步并修正措辞后：`no_store_pull_refusal`（run `127aa1d9-…`）2 passed；`page_cache`（run `5a918cd3-…`）48 passed；`storage::cache`（run `c636597e-…`）27 passed；`repository_pull`（run `49338e4a-…`）57 passed；`repository_issue`（run `3766a0e0-…`）22 passed；`graphql`（run `f584a633-…`）17 passed；`contributions`（run `1acbff98-…`）10 passed；`cargo fmt --all --check`（run `8a7eaeec-…`）与 `cargo clippy --locked --all-targets -- -D warnings`（run `1ab38280-…`）通过。
- 第八轮（措辞修正）后：`no_store_pull_refusal`（run `33a5fb56-…`）2 passed；`cargo clippy --locked --all-targets -- -D warnings`（run `ad214207-…`）与 `cargo fmt --all --check`（run `7829e218-…`）通过。
- 第七轮修复后：`no_store_pull_refusal`（run `44991a0e-…`）2 passed；禁用 `no-store` 分支时当前票据用例失败（run `dfd7d184-…`）；`page_cache`（run `2f865fa6-…`）48 passed；`storage::cache`（run `ac2de1ec-…`）27 passed；`repository_pull`（run `ffdbce6f-…`）57 passed；`cargo clippy --locked --all-targets -- -D warnings`（run `04aceb0f-…`）通过。
- 第六轮修复后：`no_store_pull_refusal`（run `b8961fcd-…`）2 passed；禁用修复时同一用例失败（run `976ad4f3-…`）；`page_cache`（run `7d42f1eb-…`）48 passed；`storage::cache`（run `7fe503f9-…`）27 passed；`repository_pull`（run `8844bb9b-…`）57 passed；`cargo clippy --locked --all-targets -- -D warnings`（run `b407de39-…`）通过。
- 第五轮修复后：`no_store_pull_refusal`（run `633951da-…`）2 passed；`page_cache`（run `9238dc6f-…`）48 passed；`storage::cache`（run `cd6041cc-…`）27 passed；`repository_pull`（run `45c0910b-…`）57 passed；`repository_issue`（run `6537d20d-…`）22 passed；`graphql`（run `5507046d-…`）17 passed；`contributions`（run `b4f94551-…`）10 passed；`cargo clippy --locked --all-targets -- -D warnings`（run `3c071346-…`）通过。
- 第四轮修复后：`a_cancelled_pull_prefetch`（run `a9d67d66-…`）通过；`page_cache`（run `f09c6cff-…`）46 passed；`storage::cache`（run `5f1e0a05-…`）27 passed；`repository_pull`（run `91314c53-…`）55 passed；`repository_issue`（run `9cf1d252-…`）22 passed；`graphql`（run `cbe01e5f-…`）17 passed；`github::repository_pulls`（run `95a96dec-…`）13 passed；`cargo clippy --locked --all-targets -- -D warnings`（run `49e18716-…`）通过。
- 与真实 main 集成后（第二轮）：`page_cache` 45 passed（`269a5ad8-…`）等；合并前基线结果见下方旧记录。，包含三轮 SSO 回归：续页/首屏重读明确 SSO 后 `restore` 为 `None`，普通 403/404/503 保留，其他仓库仍可恢复，恢复过程不新增请求；直接 Issues 续页在首屏失效后返回 `None`；延迟清理不删除替换首屏；完整续页拒绝清除更旧 partial fallback。
- `cargo test --locked --bins storage::cache`（run `ac4f45f3-…`）：27 passed。新增 `a_retired_row_is_a_plain_miss_for_new_reads_and_leases`（标记行是普通 miss、lease 失效、仓库重新验证后仍不可读、`recover` 后恢复）与 `an_unobserved_retirement_blocks_the_key_without_touching_its_write_slot`。
- `cargo test --locked --bins repository_pull`（run `309eb8be-…`）：48 passed。
- `cargo test --locked --bins repository_issue`（run `506c4d07-…`）：16 passed。
- `cargo fmt --all`（run `725371aa-…`）与 `cargo clippy --locked --all-targets -- -D warnings`（run `09648f47-…`）通过；clippy 曾因三处 `redundant_closure` 与测试内 `type_complexity` 失败，已分别改为函数指针与类型别名后重跑通过。
- 以上均为离线缓存层测试；真实窗口、真实账户、真实 SSO 挑战与重启组合未在本任务复测。

## 后续

- 文档同步在 [缓存策略](../cache-strategy.md) C4、[仓库浏览](../repository-browser.md) 的 Issues 缓存说明与 [Pull requests 阅读](../repository-pull-requests.md) 的缓存/验证段落：明确 SSO 清除对应仓库与筛选的列表快照，模糊 403/404 与瞬态失败保留。
- 邻页预取分支若合入，其 revision 感知的清理应与本实现的条目 id 条件失效保持一致；合并时以“只删除本次观察到的首屏代次，保留并发写入的新代次”为准。
- 协调者的三方只读对比（2026-12-04，本分支 `2c598df` 对 #195 候选）预期两处文本冲突集中在 `src/data/page_cache/repository_pulls.rs`：无首屏代次时的直读回退分支（本实现先在 `denied_entries` 处捕获，再在该分支按 SSO 拒绝清理）与读取末尾的返回分支（本实现的清理检查位于 401 处理之后）。解决时同时保留本实现的“条件式 SSO 快照退休”（按条目 id 与代次捕获、durable retirement、只清同代次及更旧 fallback）与 #195 的 `PullPageRead { reusable, persisted }` 元数据契约，不要用旧的 `Result<PullListPage, _>` 形状覆盖任一方的语义。第三处是 `docs/repository-pull-requests.md` 的缓存段落：合并双方文字，保留本实现的 SSO 清除范围与 #195 的邻页/已读页描述，并继续区分 `RepositoryError::SsoPartial`（拒绝）与成功 REST `partial-results`（不完整页）。
- 按协调者指示，本次不为该提示单独 rebase；若 #195 先合入 main，则在实际 main 上解决上述冲突并重新验证；若本 PR 先合入，同样的证据交协调者转给 #195。
- 明确 SSO 的清除范围目前限定在对应仓库与筛选的列表首屏，不扩大到仓库范围的 README、详情或其他资源。
