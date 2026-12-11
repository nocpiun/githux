# Releases 行交互、缓存反馈与代码字体

基线 `5ee44cd`。负责人截图 2/3/6 指出的问题：只有 Latest 有一键展开，其他版本只能点击整行进入详情；Latest 的悬停只给标题/元信息文本列画了一块内嵌背景，箭头不在同一响应区内；附件摘要仍用 UI 字体；进行中的刷新没有可见加载态，`Cached` 在刷新开始或预览阶段就可能出现。实现按已批准 UI 设计标准中 Releases 标题行与异步反馈一节执行（该标准由独立任务维护，不随本分支发布）。

## 行交互

- `State::expanded_releases` 替代 `DefaultRelease::expanded`。所有渲染出来的版本（Latest、稳定旧版、预发布、草稿、续页追加）共用 `release_header`：整行命中、悬停底色、按下/焦点环都在这一个元素上，箭头、标题与元信息不会再各自成块。
- 头部左侧箭头是装饰元素；头部本身是 `Role::Button` 的键盘停靠点，`Enter`/`Space` 只切换本版本的展开，不导航。标题是头部内的独立 `Role::Link` 键盘停靠点，点击/回车进入详情，并调用 `cx.stop_propagation()` 避免连带折叠。
- Latest 只在 `ensure_inline_latest` 首次建立默认项时插入展开集合；之后刷新、续页与详情往返都按版本 ID 保留用户选择。折叠会立刻移除该版本的 reader 并取消交互；刷新成功仍保留同一 ID 的展开与附件状态。
- `readers` 变成按版本 ID 的 map。多个版本同时展开时各自复用 Markdown reader；资产下载、复制摘要和正文链接都在发布前重新核对“这个 ID 仍在当前可见集合内”，沿用原来的账户/仓库校验。
- 详情返回焦点修正：标题链接把**自己的** focus handle 作为 `Selection.return_focus`，`Back to Releases` 因此回到实际触发的标题链接，列表滚动 handle 未重建，偏移保持。头部自身的键盘焦点仍由 `row_focus` 独立持有。

## 缓存与加载反馈

- `Observation` 增加一次性 `failure`：在线读取瞬时失败但离线快照可读时，普通 `Cached` 标记与同一条 `Retry` 一起出现，而不是只显示缓存标记、没有恢复入口。`Featured` 与独立详情的 Retryable 失败同样保留先前已授权的值，并写入 `Earlier in this session` 的缓存来源；Denied 等权威拒绝仍立即丢弃内容。
- 渲染顺序统一为：有进行中的当前请求 → 显示 `compact_status::loading` 并保留内容；确认失败且仍有值 → `Cached` + 局部 `Retry`；成功回复替换值后两者都消失。详情页的加载判定直接匹配 `Request::Detail(id)` / `List(1)` 的 foreground work，不再与 `busy()` 取反（`busy()` 本身就是 `work.is_some()`）。
- 首屏的 `Partial release list.` 前缀删除，只在终态说明具体限制：SSO 遮挡、服务端上限或部分页读取失败。缓存预览、刷新中与刷新成功后均不显示 `Cached`。

## Digest 字体

附件 digest 使用 `theme.mono_family`（Google Sans Code）并设置与相邻 UI 元信息一致的固定行高；截断长度、完整值 tooltip 与复制按钮保持原样。CJK 路由不需要额外处理（SHA-256 前缀与十六进制均为 ASCII），但沿用 `script_runs::styled_code` 作为统一入口。

## 复用经验（不新增 LESSONS 条目）

本批的通用加载反馈教训由 #196 维护，本任务不再追加同号条目。以下是本任务独有、值得在实现与审查时复用的两条经验，证据保留在这里和主题文档：

- **整行 hover/命中/焦点必须同属一个节点。** 可展开卡片的完整头部（箭头、标题、元信息）都可点击时，hover、active、focus ring 与命中区域要落在一个元素上；只给内层文本列加 hover 会得到截图 #3 那种“箭头不在响应区的内嵌矩形”，鼠标点击和键盘焦点也会分成两套。标题若保留为详情链接，就作为独立子控件保存自己的 focus handle 并 `stop_propagation`，Back 才会回到实际触发的链接；从概览进入或来源行已消失时回落到 Releases 标签。回归见 `every_release_header_discloses_equally_and_hover_covers_the_whole_header`。
- **`busy()` 与“请求在途”取反会让 spinner 恒假。** Releases 详情页曾写成 `!self.releases.busy() && matches!(self.releases.work, Some(Request::Detail(..)))`，而 `busy()` 正是 `work.is_some()`；应直接匹配该视图负责的 foreground work（或独立 `pending` 布尔），并在“确认失败 + 仍有值”时才显示 Cached/Retry。`standalone_detail_keeps_loading_and_retains_its_value_only_after_a_failure` 在同一帧断言 pending 只有 spinner、失败后才出现保留值与 Retry。

## 审查修复轮（2026-12-03）

Proval 15:19 的总结里，Issue status picker 与 timeline 加载两条来自比较中带入的 `main`（#198），不属于本 PR 的 8 个文件；协调者已作范围裁决并永久记录 `true / coordinator`（[PR 评论](https://github.com/nocpiun/githux/pull/199#issuecomment-7383180644)），本 PR 只处理真实的 Releases 项。本轮修正：

- 首屏确认失败时不再阻止续读已保存的后续页：自动续页只看 `next` 和续页错误，失败的首屏保留 `Cached` + Retry 的同时仍可从缓存追加下一页。
- 刷新只读取第一页时，不再裁掉尚未回到列表的版本的展开与附件选择；按版本 ID 保留，稍后回到列表仍保持原状态。
- 只有确认的失败才显示失败与 Retry：缓存预览/初步读取标记为 provisional，等待真实结果；仓库级确认失败额外提供 Releases 局部 Retry。
- 独立详情只呈现自身 observation 的 `Cached`/Retry，不继承无关列表请求；从列表得来的值才显示列表失败。
- 延迟到达的 Latest 不再覆盖用户已经手动收起的选择（记录显式 disclosure）。
- 同一版本从概览重开时更新返回焦点为“无源标题 → Releases 标签”，不重置已显示正文、展开与详情滚动。
- `visible_release` 的 featured-only 分支要求仍是对应的已验证 Latest 卡片，卡片消失后不再解析旧详情供附件/链接动作使用。
- 第二次新 head 的审查补充：`PageError` 增加 `denied` 分类（401/403/SSO/404），SSO 即使可重试也按权威拒绝清空 Releases；拒绝后迟到快照或普通进入标签不再重启缓存读取。用户开始重试只保留一次前台在线读取，`denied` 直到“当前账户/仓库的网络读取确认成功”才解除，期间旧缓存、预览或同代次数据都不显示。`a_repository_denial_cancels_pending_release_work`、`an_sso_repository_denial_clears_release_content` 覆盖迟到快照、SSO、重试挂起与成功恢复。
- 进一步收紧重试边界（同一新 head 的复查）：概览版本入口在 denied 时直接忽略，不再复活旧正文；恢复读取是单次前台在线请求，标签切换或 summary 到达不会取消重起；恢复失败保留拒绝并给出局部 Retry，而不是永久 spinner；只有当前账户/仓库的网络成功同时恢复访问与内容。
- 刷新只保留展开/附件选择，不保留已经离开当前列表的 `ReaderView`（但保留仍展开且可见的行与选中详情）；`prune_readers` 按当前列表、可见 Featured 与选中的详情裁剪，返回该页时按同一数据重建 reader。
- 反馈判定拆成两件事：`settled`（无 Releases 子请求且父刷新已结束）决定是否显示真实的 list_error/Retry 与终态限制说明；`Cached` 还要求 `list_failure_confirmed` 且确有缓存值。无缓存或静态上限路径在 settled 下仍显示具体原因，旧 denial/uncached 正例保留。
- by-ID 详情在父级确认失败时获得自己的 `detail_failure_confirmed` 与 `detail_error`，因此保留正文同时显示 `release-detail-cached` 与 `release-retry-ID`（而不是列表 Retry）；`a_by_id_detail_keeps_its_own_feedback_through_a_parent_failure` 覆盖失败、等待与恢复，`a_parent_refresh_hides_release_failure_feedback_until_it_settles` 覆盖列表失败后的全页重试。
- `reading_detail_tests` 的唤醒修复已由 #201 在 main 完成；本分支不再保留额外的 `allow_parking()`，该文件与 main 完全一致。
- 父刷新与 Cached 反馈：`awaiting_repository` 视为刷新在途，列表/详情立即隐藏旧的 Cached/Retry 并显示加载标记；父读取成功但只是历史快照（`revalidation_failed` / `cache_failures[0]`）时，列表或详情自身回放缓存仍应视为已确认失败并保留局部 Retry。`a_hot_cached_release_detail_has_no_cached_mark_while_the_parent_refresh_is_held` 与 `a_parent_refresh_hides_release_failure_feedback_until_it_settles` 覆盖热缓存预览、父刷新开始、再次失败恢复、重试与成功持续隐藏。
- 新 head 的审查补充：仓库级失败先取消在途 Releases 读取（推进 serial），晚到的 preliminary cache hit 无法越过已结算的拒绝；可重试的仓库失败保留页并把它切换为缓存续页模式，避免把远端新序的下一页接到旧首屏后。`a_repository_denial_cancels_pending_release_work` 与 `a_retained_first_page_continues_from_the_saved_generation` 覆盖这两条；直接构造状态的两个用例在 `page.update` 内调用真实的 `cx.notify()` 后再断言几何。

## Latest 失败与列表缓存的独立反馈

Featured 卡片的 `Cached` 标记由 featured by-ID observation 自身的失败 outcome 和保留 detail 决定，不能复用 first-page list 的 `cached.is_none()`。列表已经保留快照时，Latest by-ID 刷新失败仍显示自己的 Cached 与 Retry，成功或开始重试后两者都消失。`featured_detail_cache_mark_follows_only_a_confirmed_failure` 在 mounted 页面中同时确认列表和 Latest detail 都保留缓存，并覆盖失败、局部 Retry 与成功清除。


仓库摘要返回 503 时 `repository_cache.rs` 会用暖快照重放并把 `revalidation_failed` 置真；Releases 子读随后离线成功，自身没有失败，于是此前只显示 Cached 而没有 Retry。现在列表与按 ID 详情的成功回放会把父层 `cache_failures[0]` 转成各自的保留失败：列表显示 Cached + `releases-retry`，详情显示 Cached + `release-retry-ID`，两者的 Retry 都先隐藏旧反馈、再走在线父刷新；父刷新成功后 `detail_needs_refresh` 让不在列表里的按 ID 详情重新读取，只有真实网络成功才清除标记。`warm_cache_repository_503_keeps_a_working_list_retry` 与 `..._by_id_retry` 覆盖暖缓存、503、局部 Retry 与新 by-ID 请求。

## 显式父错误与暖缓存共用父级 Retry

`settle_releases_after_repository_error` 现在把传入的 `PageError` 标题保留为父级失败（`Failure::parent`），与暖缓存回退使用同一个父级 Retry：先重新请求 repository，再让不在列表里的按 ID 详情按 `detail_needs_refresh` 重新读取。`a_by_id_detail_keeps_its_own_feedback_through_a_parent_failure` 用点击前后 `recorded()` 的后缀断言 repository GET 先于 `/releases/501`，避免依赖短暂的 busy 状态。

## 首次进入 Releases 的父级 Retry

在 Code 上刷新失败、Releases 从未请求时，列表本身仍可能实时成功。此时不再把父错误复制到列表反馈里：`settle_releases_after_repository_error` 在 Releases 没有任何自身数据时直接返回，由 `render_release_list` 从页面现有的 `self.error` 推导一个“仓库不可用 + 局部 Retry”；实时成功的列表因此不带 Cached，重试走父级刷新。`a_first_releases_visit_keeps_the_repository_retry_without_marking_the_list_cached` 与 `a_successful_repository_and_list_show_no_release_failure_feedback` 覆盖首次进入、请求顺序与无失败对照。

## Release Retry 只取仓库摘要结果

`RepositoryPage` 新增 `repository_summary_error`，只由仓库摘要读取的成功/失败/重置写入；Code 自己的“No branch could be selected.”仍写共享 `error`，但不再成为 Releases 的父级 Retry 来源。`a_complete_empty_branch_list_offers_no_commit` 在真实 `NoBranches` Code 失败后进入 Releases，断言正常行、无 Cached 且无父级 Retry；首次进入用例按 `recorded()` 顺序断言 repository 先于 `per_page=10` 的首屏列表读取。

## 冷启动摘要失败与 Retry 在途

`repository_summary_error` 保留完整的摘要结果（标题 + 是否可重试），`repository_summary_pending` 单独记录替代读取是否真的在途：在途时 Retry 与 Cached 隐藏，且 `retry_repository_summary` 在回调层直接拒绝重复激活；真实成功清除、真实失败替换、被取消的替代读取（例如切到 Code 换分支）让上一份 settled 失败重新可见，子列表成功不会清除它。所有 owner/凭据收尾路径（`activate`、`rebind`、`check_authorization`、`stop_work`）都重置这两项，旧失败不会跨账户泄漏。摘要以缓存回退（`provenance.revalidation_failed`）时按失败处理，标题使用中性的刷新失败文案，不读 `self.error`（Code 的选择错误也会写它）。

`a_terminal_repository_failure_stays_visible_on_a_cold_releases_visit`、`a_repository_retry_hides_itself_while_its_summary_request_is_pending` 与 `a_branch_switch_during_the_repository_retry_keeps_one_working_releases_retry` 覆盖冷启动 404/503 与暖缓存 503 → 真实 Retry 在途 → 切 Code 换分支 → 子列表成功 → Releases 仍恰好一个可用父 Retry。重试用真实 `/repos/octo/ledger` `held_path` 门计数（`held(true)` 本身不计数），第二次 UI 点击用 `generation` 断言不重启刷新。

Overview 入口回归在 CI 首次失败的原因：等待 `overview-release-version` 的循环只推进 `frames(cx)`，而 Overview 的回复是在 `page.drain` 里消费的，因此 Linux runner 上链接永不出现。现在两个用例都先用 `settle` 等到 `reader_status == Showing && overview().is_some()`，再在带 `drain` + `frames` 的截止时间内等待链接，不依赖固定睡眠次数。

分支切换取消首次访问的摘要读取时不再立刻用旧身份取列表：`begin_branch` 先记录 Releases 是否真的依赖这次读取（`repository_summary_pending && repository_summary_error.is_none() && releases.awaiting_parent()`），只有依赖时才重启摘要（不重跑 cache-first bundling，避免把已 settle 的 Overview 取消变回 loading）。该次切换选中的分支改由摘要的一次续读拥有：`pending_branch` 在摘要 settle 后用同一身份与结果模式发起唯一一次 revision 读取，`branch_owned_by_summary` 让分支列表回复只更新选择器、不再启动第二次 revision。

只有在摘要真的在线核实身份（`network_verified`）时，Releases 才做在线首读（首页与所选 off-page by-ID 详情）；摘要回退到已保存快照时，Releases 与延后的分支都只重放已授权快照，并保留父 Retry，绝不在未核实的数字身份下写入。摘要失败时只有在确有 scoped cache 且失败允许重放（非拒绝）时才安排延后的 `OfflineOnly` revision，否则不发送在线 ref 请求，Code 保持普通 settled 状态。

延后读取（首次访问续读或 Code Retry）的读取模式只取本次摘要的核实结果：`network_verified` 才在线，否则一律 `OfflineOnly`，不再用会信任会话早期 revision 的 `current_read_mode()`。Code Retry 即使没有显式 `pending_branch`，也由 settled 摘要解析保留的分支（`code_retry_pending`），从而结束加载态；`branch_owned_by_summary` 的排他判定移到了 picker 更新之后、预览快照重验之前，并同时结算 `snapshot_preliminary`，保证同一 ref 只解析一次，普通首次 cache-first 重验和未选分支路径不变。

首页恢复只在跳过 Overview 的同身份续读里安排一次（`refresh_release_feedback_after_verification`）；普通刷新把这一页读取留给 `start_overview`/`sync_releases`，避免同一次摘要成功后提交两次首页请求。

首次 Releases 页因摘要未核实而缺失时，列表保留自己的 miss 文案与摘要所有权 Retry，同时记录 `list_miss_from_unverified`：一旦 Code 的切换真的核实了同一仓库，该 miss 会被清除并重新读取首页，不需要用户再点一次。`releases_retry_pending` 由 `retry_repository_summary_from(true, ..)` 只在 Releases 父级回调设置（`RepositoryPage::retry` 等其它入口走 `false`），且重放快照还要求摘要仍在 pending；`stop_work` 与摘要回复都会清掉它，因此被中断或已结束的 Retry 不会让后续切换/刷新继承离线方式。：只有该动作在中断时才免于重启并重放快照；Code 头部 Retry 或普通刷新即使 Releases 曾经加载过，也必须先重启核实，否则会拿旧 ID 在可达网络下报一次缓存 miss。

该「整体重放」还要求 Releases 当前显示的列表真的会重放快照（`release_read_is_snapshot_only()`，由 provenance 决定）；否则即使快照标志被置位，首页仍会按 owner/name 在线解析并按旧 ID 缓存，因此必须先重启核实。`an_interrupted_retry_after_an_unsnapshot_error_restarts_verification` 直接构造目标状态：先在一次失败的换分支重启后确认「快照标志已置位但摘要 provenance 仍是 Network，且列表仍会在线读取」，再启动 Releases Retry 并在其 pending 时切换分支，断言首页在重新核实完成前不发请求。（`repository_reads_snapshot_only`）：若错误可重试但没有缓存回退，provenance 仍是 Network，异常分支不成立，必须先重启核实。：被中断的 Retry 若不能整体重放快照（例如摘要错误无快照回退、provenance 仍是 Network），就必须先重启核实，不能在被取消后直接在线恢复首页——否则该列表按 owner/name 解析并按旧数字 ID 落缓存。只有能整体快照重放的 Releases Retry 才跳过重启。

即使错误可重试但没有缓存回退（如响应格式错误），`repository_reads_snapshot_only` 会保持未置位，因此「已 settled 的摘要失败」本身也要求下一次在线分支切换先重新核实，避免连续两次切换在旧 ID 上做在线 ref 查询。

重启与否只看「这次切换会取消一个 pending 摘要、且随后的 ref 读取真的会联网」：只有在有 cache adapter 且该 Retry 仍在等待父级（可重放快照）时才免于重启，其余情形（包括 online-only 的普通 503 Retry、以及用户自己的分支切换）都先重启核实再发唯一一次 ref 读取。

只打开 Code、未进入 Releases 时切换分支也同样处理：任何即将被取消的 pending 摘要读取都会先重启核实，再发起唯一一次 ref 读取。Release 标题链接的点击区限制为标题文字宽度，标题右侧空白仍归展开控件，避免短标题时误入详情。，所以这类被中断的 ref 也会先重启摘要核实身份，而不是直接用保留 ID 解析。

一次已 settled 摘要失败上的 Releases Retry 若被切分支取消，ref 读取保持 `OfflineOnly`：那次读取从未核实身份，失败本身仍按原规则重新可见。反过来，当 Code 的分支切换真的在线核实了同一仓库，摘要失败被清除，此时若仍有引用父级失败的 Releases 反馈（`Failure::parent`），会立即清掉过期的错误/`Cached`/Retry 并按新身份重新读取列表，而不是等标签再进入时才读。

切换分支时若这次 ref 读取真的会联网，先补一次摘要身份核实（否则 recreated 仓库的 ref 结果会按旧数字 ID 落缓存）；纯离线 ref 读取与 Releases 已在等待父级的情形不额外发摘要，避免多一轮请求。：自动续读（自动分支选择、缺失 root/README 恢复、目录/内容跟随）用 `current_read_mode()`，显式用户动作（切换分支、目录/内容 Retry）仍可在线，且一次在线确认的 ref 会把 `repository_reads_snapshot_only` 清掉，让新 commit 的 tree/README 与最终 blob 继续在线；而摘要本次在线核实（`summary_verified_online`）优先于旧 ref 快照，使「摘要已验证、仅 ref 回退」时缺失文件仍在线恢复。硬拒绝失败只影响其自身失败状态，不强制后续读取离线。

自动分支选择（`apply_branches` 的两处 `BranchChoice::Selected`）也使用同一来源：摘要只回放快照时不发在线 ref 请求，摘要核实在线时才按原行为解析并显示首个可用分支；用户显式选分支与显式目录/内容 Retry 仍是用户动作，可在线复验。summary 在线核实而仅 ref 回退到同一 commit 时，缺失 root/README 的自动恢复也改回在线，因为 GitHub 仍可能提供这些文件。

依赖读取的读模式统一由 `current_read_mode()` 提供：`repository_reads_snapshot_only` 只在「摘要只回放了已授权快照」时置位（延后读取的 503、或对已有 settled 摘要失败的再次刷新），因此 revision（含同 commit 的缺失 root/README 恢复）、目录展开、内容读取都留在快照上；摘要本次在线核实则恢复在线，普通 cache-first 首屏（无失败历史）与硬 404 拒绝仍可显式重试。`apply_branches` 不再把 `Err` 缺失 provenance 当作在线确认，父级快照模式优先阻止在线 revision，而本次摘要已在线确认时仍按原行为验证旧 commit。上一节所述「`repository-refresh` 直连 `refresh_repository`」因此也落在同一规则内，无需再逐个加标志。

Code 的页面级 Retry 一旦显示的是仓库摘要自身的 settled 失败，也改由 `retry_repository_summary`（同一 pending 守卫、拒绝重复激活）先核实身份，并在摘要 settle 后由续读解析保留的分支意图；普通 `retry_branches` 与已渲染的 Code 内容不变。Releases 在保留列表与 featured by-ID 同时失败时仍只显示一个父级 Retry，各条失败说明保持可读。

未核实时列表或 by-ID 的子级 miss 仍显示自己的真实文案，但它的唯一 Retry 改由摘要提供（`releases-repository-retry`），点击先重新核实身份再读取子级；已保留摘要失败（parent）与真正在线的子级失败路径不变。若摘要发现同路径的数字仓库已更换，`identity_changed` 让它走常规 `start_overview` 初始化新的 Overview 与当前 Releases 列表，而不是使用已清空的等待标志。Code-only 的 Overview 取消路径与其 Retry 不受影响。

父级生命周期统一为 `releases_parent_pending()`（摘要读取在途或 Releases 首次预览等待父级），进入标签、settle/取消、列表与已选详情的渲染、续页探测都走同一判断。分支切换取消摘要时区分两种情况：若被中断的摘要读取尚未 settle 过任何父级结果（首次访问），接续的子级读取走现有授权/拒绝守卫下的在线读取，不能再次缓存重放；若已有 settled 失败（暖缓存 503），仍按原样重放快照以保留 `Cached` 与父 Retry。provisional 详情读取在父级 pending 时的 miss 不落错误，空详情先显示 loading；provisional 首页 miss 仍会尝试所选 release 的 by-ID 缓存查找。续页在父级 pending 期间保持安静，不报“下一頁离线不可用”。

首次进入 Releases 时若摘要读取仍在途，`enter_releases` 以 provisional 读取（`sync_releases(repository_summary_pending())`）只预览已保存观测：保存的行立即出现，而 cache miss/空/错误/Retry/Cached 都不确认；列表与已选详情的可见 loading 都挂到 `repository_summary_pending` 生命周期，`ensure_release_detail` 的 provisional 读取把 `detail_needs_refresh` 留到父级 settled，父级成功仍会发出真实子级复验（不会被预览挡住），取消/终止失败也不会留下 spinner。`a_held_summary_previews_the_saved_releases_page`（含打开已保存 release 的详情 loading）与 `a_held_summary_does_not_confirm_a_missing_release_cache` 覆盖，两者都用观测自身 provenance（`list_is_retained()`）区分 seed/预览/实时读取，并在 warm seed 阶段先断言实时页面。

缓存回退确认规则统一为 `retained_parent_failure(retained)`：只有观测自身确有保留值（`cached` 或 `historical`）且摘要失败仍 settled 时才确认失败并给出 `Cached` 与父 Retry，标题取自该 settled 摘要失败而非 `page.error`；重试开始不再清空 `cache_failures[0]` 之外的一切证据。换分支中断后接续的列表读取仍来自快照，因此重新显示 `Cached` 与唯一父 Retry，打开该列表中的 release 也保持两者；恢复成功后列表是真实在线观测（`list_is_retained() == Some(false)`），不带任何标记。

## 验证

基线已核对：测试、构建均在任务 worktree 内通过 `node scripts/verify.mjs` 执行。

- 与真实 main `41df318`（含 #186、#196、#200 与 #201）组合后：`cargo fmt --all`（`fb1d49d7`）、`cargo test --locked --bin githux ui::repository` 323 passed（`fde6af43`，含暖缓存 503、显式父错误、首次进入、真实 NoBranches、冷启动 404/503 与换分支中断 Retry）、`cargo clippy --locked --all-targets -- -D warnings`（`6ab78054`）。
- 旧线程对照本树逐条收尾；reader 回收、父刷新反馈与 by-ID 详情三条在收尾前都有新增回归。
- 组合前同一最终树：`cargo test --locked --bin githux ui::repository::releases` 25 passed（`5f0c0545`），`ui::repository` 261 passed（`c2426987`）。

新增用例覆盖：

- `every_release_header_discloses_equally_and_hover_covers_the_whole_header`：滚动后用同一整行头部展开旧版/草稿，Latest 与旧版可同时展开且互不覆盖；窄 560 / 宽 1240 下断言头部左右边界贴着卡片、包住箭头、标题与 Latest 徽章；点击标题进入详情后 `Back` 回到标题焦点而不是外层头部；头部 `Enter`/`Space` 切换并保持自身焦点。
- `release_cache_mark_appears_only_after_a_confirmed_failed_refresh`：刷新在途时只有加载图标、无 `Cached`/`Retry`；确认失败后出现 `Cached`+`Retry` 且内容保留；再次在途时标记隐藏；成功重试后两者消失。
- `featured_detail_cache_mark_follows_only_a_confirmed_failure`、`standalone_detail_keeps_loading_and_retains_its_value_only_after_a_failure`：按 ID 的 Latest 与独立详情在 pending/success/failure 三态的标记、重试、保留值顺序。
- `digest_fonts::release_digest_paints_with_the_bundled_code_family`：用 DirectWrite 记录器断言 digest 的 ASCII 字形实际使用 Google Sans Code，并确认仍以 `…` 截断。
- 审查修复轮新增 `a_refresh_keeps_disclosure_choices_for_later_pages`、`preliminary_release_failures_are_not_shown_as_confirmed`、`a_confirmed_repository_fallback_offers_a_local_retry`、`a_fresh_by_id_detail_does_not_inherit_a_list_failure`、`a_delayed_latest_keeps_the_users_collapsed_choice`、`reopening_the_same_version_from_overview_updates_the_back_focus`；离线历史测试在确认首屏失败后继续滚动，验证保存的下一页仍可追加。
- 仓库级 fixture 增加一次性的 `fail_next_release_page` / `fail_next_release_detail`，只用于这些失败分支；其他场景仍按身份应答。列表的续页模式改为跟随首屏的真实缓存来源（`Listing.historical`），不再由 Cached 标识推断。

## 边界

- 本次未改动原生窗口截图；宽/窄证据来自真实 `RepositoryPage` 组件在 VisualTestContext 中的边界断言与键盘/指针输入，不声称已完成负责人原生视觉验收。
- 列表缓存回退依赖已有 page cache；无缓存时确认失败按原有错误呈现，不伪造旧值。
