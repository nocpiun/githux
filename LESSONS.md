# 项目教训

记录 Githux 实际遇到的问题，供所有 Agent 在任务开工时阅读并应用相关条目，交付时评估是否需要补充。每条包含规则、原因、证据与适用范围；有新证据时新增或完善旧条，没有新增无需凑条目。尚未发生的问题写入设计风险，不伪造复盘历史。执行要求见 [Agent 工作流](docs/agent-workflow.md)，维护分工见 [共享文档索引](docs/README.md)。

## L001：要重新包含子目录，先让父目录能够被遍历

- **规则**：调整 `.gitignore` 后，用 `git check-ignore` 和 `git ls-files` 检查实际效果，不能只凭规则文本判断。
- **原因**：曾用 `.agents/` 忽略父目录，再尝试放行其中的 skills，子目录仍然无法正常纳入 Git。现在忽略 `.agents/*`，单独放行 `.agents/skills/`。
- **证据**：2026-10-21 PR 审查 skill 落地时实际修正，见 [当前忽略规则](.gitignore) 和 [开发记录](docs/devlog/2026-10-21-shared-workflow.md)。这是初始未提交工作区的记录，没有可引用的历史 commit。
- **范围**：仓库忽略规则与共享资源发布。`.agents/` 下的私有记忆、`.agents/design/` 和 `.agents/output/` 仍保持本地。

## L002：模拟验证要写清边界

- **规则**：报告脚本或 Agent 流程验证时，分开记录离线测试、模型场景推演和真实端到端结果。
- **原因**：审查等待脚本的模拟用例可以验证 SHA、分页和超时逻辑，却不能确认真实 Bot 如何表达“无问题”，也不能证明合并流程已经跑通。
- **证据**：2026-10-21 的 [等待脚本测试](.agents/skills/githux-pr-review/scripts/wait-review.test.mjs) 已有 17 项离线用例；真实 PR 验证尚未执行。属于本次搭建中确认的验证边界，不是线上事故记录。
- **补充证据**：Hello 的真实 Windows 窗口收到“鼠标可用、Tab/Enter/Space 无反应”的反馈，但原实现与显式焦点候选修复都能通过 GPUI 测试平台的导航/激活测试。测试没有经过 Windows 原生输入分发，不能将其当作缺陷已复现或已修复的证据，见 [键盘修复记录](docs/devlog/2026-10-21-bootstrap-gpui-ely.md#键盘反馈与本地候选修复)。
- **补充证据（外部 API 形状）**：不能凭记忆或旧版文档断言第三方 API 的字段/取值，也不要把自己写出的假设当成测试基准。2026-10-30 的 `home-feed-focus` 首轮把 `PullRequestEvent.action` 说成“没有 `merged`”，并据此写了“`action=merged` 必须被拒绝”的回归；官方事件类型文档与公开响应都包含 `action=merged`，且该 payload 的 `pull_request` 只有 `url/id/number/head/base`，没有作者。合成 fixture 恰好按错误假设构造，所以测试全绿而真实 Feed 一条真实合并都取不到。修复办法是先按官方文档核对并抓取一份无凭据公开响应形状（记录 API 版本与观测字段），再据此写 fixture 与回归，并把“离线回归”与“真实公开数据核对”分开报告。见 [开发日志](docs/devlog/2026-10-30-home-feed-focus.md#数据源更正)。
- **补充证据（执行路径与约束传播）**：2026-11-09 的 Kero 修复已真实核验 start/resume 创建的六个 Pi 主会话在同一分组，但执行者另开检查、构建、运行辅助会话时仍使用未传 `--project` 的原始命令，产生六个新同名分组。启动路径通过不能证明整个任务过程都受同一约束；旧 worktree 也不会自动获得 main 上新 skill。修复应把当前项目身份与辅助会话规则传入每次启动/恢复上下文，并向运行中的执行者补充，不把协调者更新规则等同于执行者已收到。见 [辅助会话修复](docs/devlog/2026-11-09-kero-helper-context.md)。
- **范围**：PR 流程、UI 测试、外部 API 适配与其他外部集成。后续真实验证通过后补充证据，不改写之前的验证事实。

## L003：按键归属要在按键绑定之前决定

- **规则**：浮层里需要与文本输入共存的按键（Enter、方向键、Esc），用 `intercept_keystrokes` 在绑定匹配之前拦截，并显式检查是否需要放行；不要依赖卡片上的冒泡监听。
- **原因**：Ely 文本输入的 `Enter` 绑定会发出提交事件并停止传播，卡片上的 `on_key_down` 收不到它；不检查组合态又会把输入法候选确认的 Enter 当成“运行高亮项”。
- **证据**：2026-10-22 外壳布局任务中，自绘 command palette 第一版把 Enter 放在卡片冒泡监听里，测试显示高亮行不执行；改为拦截器后通过。组合态分支用 `EntityInputHandler::replace_and_mark_text_in_range` 构造 marked range 验证，真实 Windows IME 消息顺序仍未验证，见 [开发日志](docs/devlog/2026-10-22-shell-layout.md#验证)。
- **范围**：任何把按键同时分配给文本输入和命令的浮层、菜单或编辑器外壳。测试平台上的组合态用例不能替代真实输入法验收。

## L004：跨检查平台的行为不能挂在平台分支上

- **规则**：属于已确认产品行为（位置、存在性、状态归属）的 UI，不要只按主题或编译目标的平台分支绘制；平台差异只能用在确实因平台而异的部分（例如窗口按钮、系统标题栏），并各加一侧用例。
- **原因**：`code-check` 在 Windows 运行时，把搜索入口画在 `Platform::Windows` 分支下的外壳在 CI 上看似通过；main 将该检查移到 Ubuntu 后，Linux 上同一选择器消失，14 项外壳测试里 10 项失败。
- **证据**：2026-10-22 外壳布局 PR #8 同步 main（含 PR #7 的 CI 迁移）时实际发生；修复为所有平台绘制同一条品牌 + 搜索入口、仅窗口按钮保留 `cfg!` 分支，见 [开发日志](docs/devlog/2026-10-22-shell-layout.md#与-main-的-ci-变更组合)。
- **范围**：任何 `code-check` 会跨平台运行的工程，以及“只有某个平台提供”的能力。先做真实行为归属判断，再决定条件编译。

## L005：取消令牌的“默认未取消”不能靠丢弃 sender 表达

- **规则**：判断“请求是否被取消”时，不要让“所有 sender 被丢弃”等同于“已取消”。用一个长期存活的 keepalive sender，或显式区分 `Closed` 与 `Cancelled`；并给“永不应解析”的路径写一条超时断言测试。
- **原因**：`CancellationToken::default()` 第一版只保留 `watch::Receiver`，sender 在返回时就被丢弃。`Receiver::changed()` 立即返回 `Err(Closed)`，实现把它当作取消信号，于是**每一个未显式取消的请求都被判成 `Cancelled`**：12 个真实用例全部失败，包括 `GET /user` 登录。这个缺陷在只测“显式 cancel”的用例里完全看不出来。
- **证据**：2026-10-23 `pat-data-service` 实现中实际发生，`cargo test` 报 `GitHub(Cancelled)`；修复为 token 内持有 `Arc<watch::Sender<bool>>` 保持通道打开，并新增 `default_never_cancels_and_dropped_source_does_not_cancel` 用例（用 `timeout` 断言不解析）。
- **范围**：任何基于 channel 关闭语义实现取消/关闭状态的异步组件，包括网络层、后台执行器与后续的写队列。测试必须覆盖“没有取消时不会误取消”这一侧，而不只覆盖“取消会生效”。

## L006：模块级 `dead_code` 允许要写在最内层、并写明原因

- **规则**：为“已实现但调用方尚未接入”的模块屏蔽未使用警告时，把 `#![allow(dead_code)]` 放在该模块的 `mod.rs` 顶部并附一句原因，不要放在 crate 根；同时仍要让真正的未使用 import/变量警告保持可见。
- **原因**：R2 切片先实现 `auth/network/github/data/domain/diagnostics`，UI 任务才接入。crate 级 `#![allow]` 会连同将来真实的死代码、未使用导入一起闭嘴；模块级允许把“尚未接入”这个已知边界限制在明确范围内，接入后直接删掉即可。
- **证据**：2026-10-23 `pat-data-service` 的模块注释与 allowance；同期用 `cargo clippy -D warnings` 确认其余代码没有隐藏警告。
- **范围**：分层交付、服务层先于 UI 落地的情形。允许本身不能替代对代码是否真的被调用的判断，也不能用来掩盖本应删除的实现。

## L007：安全判定与真正的连接方必须用同一个 URL 解析器

- **规则**：判断“这个 URL 是否可以去凭据”时，不要自己拆 scheme/host/userinfo。用与 HTTP 客户端**完全相同**的解析器（这里就是 `reqwest::Url`），并比较 scheme、host 与 port；解析失败一律视为不可信。
- **原因**：自写解析器必然与连接方在某处不一致。WHATWG 对特殊 scheme 把 `\` 当作路径分隔符，所以 `https://evil.example\@api.github.com/user` 实际连到 `evil.example`；按“最后一个 `@` 之后是 host”的手写规则却会得出 `api.github.com`，于是把 PAT 发给了攻击者。第一版修掉“路径里的 `@`”后仍然复现，说明逐条补特例不可收敛。另外同 host 不同端口也是不同源，不能因为 host 相同就放行。
- **证据**：2026-10-23 `pat-data-service` 的第二轮审查发现 `extract_host`/`Authority` 两版手写解析器都有缺陷；改为 `reqwest::Url` 后，`github::client::tests::path_content_does_not_make_a_host_trusted` 覆盖 12 种畸形/敌意 URL 全部通过。测试同时断言“绝对 URL 不带 Authorization”，而不只看布尔判断。
- **范围**：任何把秘密注入请求的安全判定——认证头、cookie、签名参数、webhook 回调校验。也提醒：安全相关的测试要覆盖“真正发出的请求”，不只是被测函数的返回值。

## L008：并发正确性测试必须真的能并发

- **规则**：验证“临界区是否被序列化”时，测试必须提供真实的并发交错（多线程 runtime、两个独立任务），并让被测组件在交错发生时可观测（例如统计同时进入临界区的次数）。单线程 `join!` 或顺序 `await` 无法暴露缺失的锁。
- **原因**：为“两个并发 replace 不会让存储与注册表不一致”写的第一个测试用 `tokio::join!` 跑在 current-thread runtime 上，两个 future 实际上不会在阻塞的临界区内交错；把提交锁**删掉**测试依然通过，等于没有验证任何东西。改成 `flavor = "multi_thread"` + 双 `spawn` + 记录 `save` 并发数的 store 后，删锁稳定失败、留锁稳定通过。
- **证据**：2026-10-23 `pat-data-service` 第二轮审查修复中的实际反复；测试 `data::tests::overlapping_replacements_are_serialized`。为此在 `[dev-dependencies]` 增加 `tokio` 的 `rt-multi-thread`，生产 runtime 保持 current-thread。
- **范围**：锁、原子状态机、单写入者约束、请求合并/去重等一切“同时发生才出错”的逻辑。写完测试要反向验证：去掉修复后测试必须失败。

## L009：审查完成、线程关闭和可合并必须分别判断

- **规则**：本轮 clean 与历史线程 resolved 是不同维度；目标分支实时 HEAD 要读 ref，不把 PR base.sha 或 CI 元数据当作实际测试基线。实现见 [完整流程](docs/pr-review-flow.md)。
- **原因**：PR #14 的本轮 clean 收据与历史未解决线程同时存在，旧脚本继续等不存在的新行内评论；PR #17 只读核验又发现 PR base.sha 仍为 a57e56c，而 main ref 已到 9125427。
- **证据**：[PR #14 收据](https://github.com/nocpiun/githux/pull/14#issuecomment-6392497811)、[PR #17 的旧 CI](https://github.com/nocpiun/githux/actions/runs/40158048254)；真实 checkout merge 的 parents 与目标 ref 核验及回归记录见 [开发日志](docs/devlog/2026-10-25-review-timeout-retry.md)。
- **范围**：审查等待器和并行 PR 集成；不能用更多轮询、重触发或关闭所有线程掩盖维度混淆。

## L010：交互预览的 fixture 必须支持反复操作

- **规则**：可交互预览按请求与资源身份应答，覆盖重复打开、返回、切换与重试；预览与行为测试共用 fixture。未建模请求明确报告开发配置错误，只有显式错误场景才返回相应产品错误。仓库预览的当前契约见 [开发预览与 fixture](docs/repository-browser.md#开发预览与-fixture)。
- **原因**：repository example 最初用一次性响应队列 `pop_front()`，仅首屏请求有数据，耗尽后统一返回 404；正常后续点击被误报为资源或权限问题。测试与预览各用一套 transport，测试通过没有暴露预览中的缺口。
- **证据**：[返工记录](docs/devlog/2026-10-28-repository-browser.md#本轮返工背景)及其“示例可完整、反复浏览”“预览场景与验收共用数据”；当前 [共享 fixture](src/bin_support/repository_fixture.rs) 的 `the_same_resource_can_be_read_repeatedly_and_in_any_order`、`scripted_failures_fire_once_so_a_single_retry_recovers`、`an_unmodelled_request_is_a_development_error_not_a_permission_result` 分别覆盖反复读取、一次失败后恢复和开发诊断（599），[页面行为测试](src/ui/repository/tests.rs) 覆盖嵌套目录、同文件重复打开与分支往返。预览与测试入口分别见 [example](examples/repository.rs) 和 [test](tests/repository.rs)。
- **并发补充**：不同资源会并发读取时，响应也必须按请求身份分派；共享 FIFO 会随调度顺序把 Feed 响应交给 Home 等其他端点，导致偶发解析失败。回归应主动控制两种完成顺序，不能靠重复运行到绿或串行化产品请求掩盖问题。main `78ce277` 的 Home 测试在 CI 中出现该问题，见 [修复与确定性回归](docs/devlog/2026-11-06-home-ci-fixture.md)。
- **范围**：有返回、重复读取、异步请求或重试的交互预览与验收工具。一次性队列可用于刻意限定顺序的测试，不能冒充可自由操作的预览数据源；合成 fixture 的实网验证边界仍按 [L002](#l002模拟验证要写清边界)。

## L011：裁切要核对实际绘制节点与设备像素边界

- **规则**：图像圆角要核对图片绘制节点实际收到的 radii；滚动裁切要覆盖完全离屏、部分可见、小数偏移及不同 scale，使用不透明高对比源图核对绘制结果。针对空 mask 的防护只跳过真实交集宽或高为零的绘制，保留部分可见内容；账户头像的接入背景见 [账户接入](docs/account-ui-preview.md#正式-shell-的账户界面2026-10-28-反馈后重做)。
- **原因**：头像最初仅在外层设 `rounded_full().overflow_hidden()`，图片节点仍露出方角。补图片节点圆角后又确认另一缺陷：GPUI 0.3.10 将不相交祖先 mask 钳成零面积，设备坐标取整可能把小数零高度扩为一像素，离屏头像及 tinted frame 在 viewport 下方露出细条。仅检查样式和布局尺寸无法识别这两处绘制问题。
- **证据**：[头像形状修正](docs/devlog/2026-10-28-account-shell.md#负责人反馈轮二头像形状修正)记录图片节点 `.rounded_full()` 与原生角像素核验；[裁切防护与失败复现](docs/devlog/2026-10-28-account-shell.md#裁切防护与失败复现)记录关闭防护时回归失败、150% 原生探针修复前 46 个亮色图片像素到修复后 0。[生产渲染器](src/ui/avatar.rs) 的 `VisibleAvatar::paint` 保护整个 frame，`offscreen_images_never_reach_paint_with_an_empty_fractional_mask` 覆盖两个不相交祖先 mask、1.0/1.5 scale、小数偏移及延迟图片；[avatar example](examples/avatar.rs) 提供离线原生探针。
- **范围**：GPUI/Ely 图片、滚动容器与祖先 mask 的绘制排查。空 mask 根因限定于日志所核验的 GPUI 0.3.10，不推广为所有框架均有此缺陷；原生 100% 缩放、手动拖动与动画手感未因此完成验收，验证边界按 [L002](#l002模拟验证要写清边界)。

## L012：同一页面的组件拆分要保留联合验收

- **规则**：按 [任务拆分工作流](docs/agent-workflow.md#角色派发与并行)指定页面组合的唯一执行者、联合预览和整页验收场景；独立组件探针验证局部行为，交付结论须说明实际组合的验证范围。
- **原因**：repository-overview 最初独立于 browser 交付，独立示例下方使用模拟阅读区，真实 browser 未挂载该组件。分别验证无法证明摘要、Tabs、文件树与真实 reader 同页时的空间分配、分支切换与局部失败行为。后续将两任务合并，由 browser 单一执行者统一组合和验收。这是共享记录中的集成缺口；负责人对密度和布局的新选择不作为技术故障归因。
- **证据**：[overview 初始结果与未接入边界](docs/devlog/2026-10-28-repository-overview.md#未执行--后续)、[任务合并与统一页面集成](docs/devlog/2026-10-28-repository-overview.md#合并任务与统一页面集成由-browser-执行)及 [browser 组合记录](docs/devlog/2026-10-28-repository-browser.md#owner-合并-browser--compact-overview统一页面)记录 PR #37 由统一 PR #35 取代。组合后的 [联合回归](src/ui/repository/extras_tests.rs) 中，`scoped_retry_keeps_source_and_sibling_groups` 验证 extras 失败/重试保留 reader，`overview_reads_once_and_branch_changes_keep_the_embedded_entity` 验证分支切换不倍增 extras 请求；日志另记录桌面与 880×560 的原生同页检查。当前联合入口与组件探针定位见 [统一页面契约](docs/repository-browser.md#统一页面与-overview-服务组合)。
- **范围**：同页多个组件的并行实现、预览与交接。组件内部仍可独立开发和测试；联合 example 的验证不能推导正式 Shell 已接线，原生证据仍遵循 [L002](#l002模拟验证要写清边界)。

## L013：删掉宿主约束不等于拿到了消费方能力

- **规则**：页面内嵌一个可滚动/虚拟化组件并希望它参与外层页面流时，必须先确认该组件提供自然高度测量与布局通知的 API，并在同一改动中接上；只删掉宿主的固定高度/overflow 只会让内容塌缩或消失。若消费方能力尚未合入，明确标记该项未完成，不要以"已移除固定高度"作为完成证据。
- **原因**：Profile README 上一轮删除了自身 280px 固定高度与 overflow 容器，但 ReaderView 根仍是 `size_full()`、MarkdownLayout 只有有界视口，父容器自然高度与内部虚拟列表不匹配，正文区域变成空壳。真实窗口只看到空白 README，而"移除固定高度"这一步本身通过了编译与既有测试。缺陷根因是宿主约束与消费方能力必须成对交付。
- **证据**：2026-10-29 第二轮交付记录把该项标为未完成；2026-10-30 在 main 合入 Reader `MarkdownLayout::Flow` 与 `on_layout_changed`（PR #45，`9522eee`）后，Profile 设置 Flow 才真正显示正文，并由 `flow_readme_reports_its_whole_document_and_outer_scroll_reaches_later_sections` 断言文档真实高度、文末位置与仅外层滚动可达后续 section。见 [开发日志](docs/devlog/2026-10-30-shell-pages-profile-flow.md)。
- **范围**：把虚拟化/自滚动组件（Markdown reader、列表、编辑器）嵌入更大滚动页面的接线；也适用于"先删父级限制"的重构。回归测试应断言内容真实尺寸与最末内容位置，而不只断言容器被移除。

## L014：可选内容缺失不是错误卡片

- **规则**："有就显示、没有就算了"的可选区块，其确认缺失/不可见应作为正常缺省：不渲染错误文案、不显示 Retry、不保留占位或空行间距，必要时整段省略。诊断语义（缺失 vs 不确定 vs 真实失败）留在内部状态，可见呈现只与影响相称：加载用动画，真实可操作失败才用一个小 warning 图标加 tooltip/无障碍名称，并且只在确实存在重试回调时提供重试。不要写服务实现解释给用户。
- **原因**：负责人连续反馈 Profile README 把正常缺省渲染成故障：先是 "This section was not found or is not visible." 文本面板，再是 "Unavailable · Retry" 式大错误块。这类呈现既误导用户、占用可省略的空间，又把"缺失"和"网络/认证/限流失败"混成同一种可见状态，掩盖真正可操作的失败。根因不是文案，而是把可选缺省错误地当成必须显式呈现的错误。
- **证据**：2026-10-30 `profile-readme-polish` 把 README 的 `SectionState::Unavailable` 改为整段省略（`src/ui/profile/render.rs` 的 `render_readme` 返回 `None`），真实 `SectionState::Error` 改用 `compact_status::failed` 单个 warning 图标；同名仓库 404 在 `src/app/pages/profile.rs` 归入缺省。回归 `confirmed_readme_absence_omits_the_whole_optional_section`、`actionable_readme_failure_keeps_a_compact_mark_not_absence`、`ready_to_absent_to_another_account_never_reuses_the_old_reader`。见 [开发日志](docs/devlog/2026-10-30-profile-readme-polish.md)。
- **补充证据（卡片可选元数据）**：2026-11-01 `home-feed-focus` 星标仓库描述作为卡片内的可选附加内容，缺失、404 或为空时直接静默，不画空边距、不渲染占位或 Unavailable 错误段落，保留正常卡片内容；空白 PR 正文同样静默。测试 `starred_cards_render_repository_description_under_name_and_missing_is_quiet`。见 [Feed 开发日志](docs/devlog/2026-10-30-home-feed-focus.md)。
- **补充证据（仓库概览）**：确认零 dependents 后仍绘制 `Used by` 和 `No dependents`，空贡献者列表与零提交卡片也保留整个分组。联合仓库页现在省略这些空组及组间距，全部分组省略时也去掉摘要条的垂直内边距。部分列表继续显示真实头像；溢出使用可靠总数或已观察但未画出的条目，并各自保留来源。未知、失败与保留数据各有独立状态，非空提交卡片仍可进入历史。见 [仓库概览规则](docs/repository-overview.md#已确认的展示) 与 [开发记录](docs/devlog/2026-12-02-repo-overview-cards.md)。
- **范围**：外部数据驱动的可选区块（个人 README、附加资料、可选摘要）。本条目不授权把真实失败静默成成功缺省，也不要求所有 section 都省略；判断依据是该内容对页面是否必需，以及失败是否可操作。

## L015：虚拟列表的未知高度不能当成内容耗尽

- **规则**：依据虚拟列表位置触发翻页时，要区分尚未测量与真实短列表；使用已测量行边界或逻辑索引，并在布局完成后核验。不能仅凭 scrollbar 最大偏移为零/很小就认定已到尾部。首屏少量内容与过滤空页也须有自动续读路径，不能依赖用户再次滚动或无关定时器。
- **原因**：GPUI 列表首次布局及变宽会清除未测量行的高度提示。Feed 的“剩余滚动距离”此时只包含已测量部分，可能把长列表当短列表、提前耗尽源页；相反，在布局前只检查一次可能让短首屏等待下一次通知才续读。
- **证据**：2026-10-31 `feed_prefetches_before_the_end_but_does_not_drain_a_tall_initial_page` 在用最大偏移判断的实现上失败；修正为尾部行位置/逻辑锚点与布局后检查。详情见 [Feed 开发日志](docs/devlog/2026-10-30-home-feed-focus.md)。
- **范围**：虚拟化列表的自动翻页、预加载与首屏填充；测试应同时覆盖长列表、少量可见内容、全过滤空页和真实末页。

## L016：缺少内部页面不能自行改写导航目的地

- **规则**：派发与实现必须保留负责人指定的导航语义；“跳转到 PR 页面”不能因为详情页尚未实现就擅自变成浏览器外跳。缺失能力应明确记录和协调范围，不能在任务文档中倒写成用户授权。
- **原因**：Feed Read more 的外跳来自主 Agent 的派发误解，worker 据此完成了一个技术上可用但目的地错误的入口；原测试只断言外链动作，未验证用户实际到达的 Githux 页面。
- **证据**：2026-11-01 负责人纠正后，改用仓库/编号内部路由，`feed_read_more_opens_and_reuses_the_internal_pr_tab` 从实际控件点击验证 Shell 路由及复用行为，见 [修正记录](docs/devlog/2026-10-30-home-feed-focus.md#2026-11-01主-agent-修正-read-more-的导航目标)。原“键盘激活”测试实际调用鼠标模拟，本轮改用焦点切换与 Enter；验证报告必须描述真正运行的输入路径，遵循 L002。
- **范围**：导航接线、任务派发、缺失页面的范围协调与交互验收。

## L017：新页面不得把 API 字段直接变成产品展示

- **规则**：新页面的呈现方式不能由 API 返回字段直接推导。开工先复用/核对跨页面已确认的状态、时间与对齐约定，再把它们写成截图与交互验收条件；不要因为派发只列了字段就自行决定文案、时间格式或行内布局。状态能用背景/图标表达时，不要默认加一行 Read/Unread/Unavailable 文字；时间先查现成 formatter 再决定；原生画面核验必须覆盖这些项目。
- **原因**：Notifications 初版把 `unread` 画成 Read/Unread 文字、把 `updated_at` 原样显示成绝对时间、把 reason 单开一行、图标用 `pt_1` 补偿，均未遵守仓库里 Home 已验收的相对时间与图标/标题对齐约定。根因既有实现者把字段直接当展示，也有派发只列出字段、未约束呈现方式；测试只证明部分几何而未拦住设计偏差。负责人对照 GitHub 网页通知截图逐项否决。
- **证据**：2026-11-01 负责人四条反馈与返工，见 [Notifications 开发日志](docs/devlog/2026-11-01-notifications.md#2026-11-01-负责人反馈后返工)。相对时间抽取复用 `src/ui/relative_time.rs`，读状态改为背景+圆点+字重，行几何断言与原生截图核验。稳定排版规则写入 [Notifications](docs/notifications.md)，不在此重复。
- **补充证据（跨组件风格分叉）**：2026-11-04 PR #71 人工验收再次否决：同一种 Issue/PR 条目被 Home 与全局列表各写一份（68px vs 72px 行高、`Ellipsis` vs 原生 `truncate`、图标固定 `fg_muted` vs 彩色状态、元信息顺序不同），页面背景与标题/内边距也各页自定。根因不是单页画错，而是"新页面先照抄一个相似实现"没被约束成"先核对是否已有可复用呈现"。修正方式是抽出 `src/ui/work_item_row.rs`（只收展示值与回调，数据模型/账户上下文/typed navigation 留在各调用方）与 `src/ui/page_layout.rs`（共享 gutter/top/bottom/标题行高），两端共同消费并在同一正式 Shell 内对照验收。见 [返工记录](docs/devlog/2026-11-03-shell-global-pages.md#2026-11-04-负责人视觉验收返工)。
- **补充证据（"对齐"要落到真实几何，不能只写 items_center）**：2026-11-05 PR #71 第二次人工验收仍否决。共享行组件虽已统一，但两处几何仍然错：(1) 固定行高 + `flex_col/gap_1` 没有竖直分布策略，两行内容顶在行首、余量全留在元信息下方，选中底色下重上轻；(2) GPUI 默认行高按 **每个 run 的字体度量**（phi × 字号）计算，mono `#number` 与 UI 字体仓库名各自测出不同行盒，`items_center` 只把不等的盒子互相对中，字形依旧错位。另一处是"统一 padding"只对了外层 gutter：Home 列头在 gutter 内还有 `px_2` 内缩，标题起点 ≠ 行起点，只统一 gutter 的页面标题就会更靠左。教训：**对齐类返工必须先量出实际几何（余量分布、行盒、嵌套内缩），再用能证伪的断言咬住**——本轮新增的余量平衡断言在还原旧代码后立即失败（above=8px, below=21px），证明不是恒真断言。见 [返工记录](docs/devlog/2026-11-03-shell-global-pages.md#2026-11-05-负责人第二次视觉验收返工pr-71-仍-pending)。
- **补充证据（第二套相对时间阶梯）**：2026-12-02 `readable-relative-dates` 发现仓库缓存标签的 `format_sync_age` 另写了一套 `just now / min / h / d` 阶梯，于是较旧时间在 Releases、缓存标记和仓库概览处继续呈现为 `102 days ago`，与共享 `relative` 不一致。修正为把秒数交给 `src/ui/relative_time.rs` 的 `compact`，由同一 `age` 选择统一 30 天月、365 年与 11 个月封顶。教训：共享 formatter 存在时，“紧凑文案”也只能是转发表述形式，不能重写阈值；搜索 `just now`、`min ago`、`h ago` 能直接找出旁路。
- **范围**：任何把 API 字段直接映射成产品 UI 的新页面或组件；也提醒派发者在字段清单之外约束呈现方式。**新增同类条目或页面时，先搜索是否已有可复用的呈现组件与页面几何常量**；重复实现相似行/块视为任务内的缺陷，而不是可接受的风格差异。

## L018：多步写操作必须保留已确认的中间事实

- **规则**：一个用户动作需要多次 API 调用时，若较早步骤已被服务端明确确认、后续步骤失败，不能回滚或谎称整体失败；把已确认事实持久成显式状态，只暴露剩余步骤的重试入口，并让旧列表响应无法复活已确认删除的条目。反过来也不能在未获确认时本地乐观删改。
- **原因**：GitHub 收件箱的 Unsubscribe 语义是「忽略订阅 + 从 inbox 移除」。只发 `PUT subscription` 会留下条目，只发 `DELETE subscription` 对 watched repo 无效，两者都不等于用户看到的结果。若第二步 Done 失败就整体回滚，会谎称订阅未取消；若本地删行，则谎称服务端完成。两者都会让用户对远端状态产生错误认知。
- **证据**：2026-11-02 notifications 条目动作 `unsubscribe_thread` 与 `UnsubscribedPendingDone` 状态；测试 `unsubscribe_keeps_the_ignored_fact_when_the_followup_done_fails` 断言保留条目但只重试 Done，`a_done_row_is_not_resurrected_by_a_late_refresh_page` 断言 tombstone 阻止旧页面复活。见 [开发日志](docs/devlog/2026-11-01-notifications.md#2026-11-02-条目动作done--unsubscribe--save-for-later)。
- **范围**：任何多端点组合动作（取消订阅并移除、写后刷新、转账式两步操作）。也适用于不可用能力：没有公开 API 的入口宁可禁用并说明，也不做只有本地的假成功。

## L019：写操作旁的旧读取要用写意图代次拦截

- **规则**：当一个资源既有写动作又有并发读取（如写后刷新摘要），除了资源/账户代次，还要为写推进一个独立的“写意图代次”；读取发布前必须同时核对它，否则写之前发出、写之后到达的旧读取会回盖写后状态与计数。
- **原因**：Star 写成功后要再读权威摘要刷新 count。若只按账户/资源代次校验，较早发出的摘要读取仍可能晚到并覆盖已确认的写后状态，让 UI 显示旧 count 而看不出写已生效。
- **证据**：2026-11-01 `repository-star` 自查补上 `star_write_generation` 与“旧摘要回盖”回归（`4ce1069b`/`81f3b523`），正式 Shell 组合 `production_shell_composes_real_star` 验证写后只走 GET 摘要；见[开发日志](docs/devlog/2026-11-01-repository-star.md)。
- **范围**：任何“写后必须重新读权威值”的页面或数据服务（Star、设置保存、评论、计数刷新）。不授权乐观本地改写；未获服务端确认前不得显示成功。

## L020：组合读取的 no-store 要在任一依赖失败时也失效旧快照

- **规则**：聚合多个响应的缓存读，只要**任一依赖**（包括失败/错误响应）带 `no-store`，就必须让该组合此前可复用的 Complete/Partial 快照失效；不能只在整体成功 outcome 上处理 no-store。
- **原因**：Feed/Profile 等组合包含多个 REST/GraphQL 请求。若只在成功结果上检查 no-store，依赖失败时旧快照会继续保留，下次离线/重试仍复用一个已被服务端标记不可存储的表示。
- **证据**：2026-11-01 `page-cache` 用 Feed following 503 + `no-store` 建立回归；契约见 [页面缓存](docs/page-cache.md)「HTTP 与授权边界」，日志见[开发记录](docs/devlog/2026-11-01-page-cache.md)。
- **范围**：多响应聚合缓存、条件请求与离线快照的失效判定。单项响应缓存同样适用。

## L021：跨存储安全操作失败要留下只能拒绝的持久屏障

- **规则**：账户目录与缓存等两个存储不能共享事务时，安全相关的变更（替换 PAT、移除、凭据拒绝）失败后，仅撤回进程内 map 条目不足以封禁已经 clone 出去的 `{store, scope}`；要在共享存储内设置只能拒绝、不能授权的代次/屏障，并用旧 lease、writer、revalidation ticket 验证其确实失效。恢复标记必须与它取代的目录变更在同一事务提交，不能在另一存储重放成功后就提前删除。
- **原因**：账户生命周期中，门禁 SQL 失败后旧 scope clone 仍可能继续读写；只清 map 会让“已隔离/已退休”名存实亡。跨 DB 崩溃窗口下，若恢复标记与目录变更分属不同事务，重启可能把旧分区误认给新身份。
- **证据**：2026-11-01 `cache-account-lifecycle` 用真多线程 runtime 交错验证旧 lease/writer/revalidation proof 在替换后变为 `Stale`，并以故障注入覆盖目录已删而 cache 仍 live 的对账；见[开发日志](docs/devlog/2026-11-01-cache-account-lifecycle.md)与[账户生命周期](docs/cache-account-lifecycle.md)。
- **范围**：多存储间的一致性提交、凭据/授权隔离、可取消的旧句柄封禁。适用范围限定于确有安全语义的变更，不推广成所有跨表操作的通用事务要求。

## L022：撤权判定不能靠定时探测的最近结果

- **规则**：把授权状态做成“后台探测最近一次结果”的布尔量，会让撤权正确性依赖探测节奏：既存在最长一个间隔的延迟窗口，也可能整个被漏掉（撤权与重新授权落在同一间隔内时，下一次探测只看得到“当前允许”）。授权必须绑定到被读取的数据本身——读取前取失效令牌、回复携带令牌、发布前校验令牌，令牌失效后永不复原；校验只做原子 load，因此 UI 线程与渲染节拍仍然零存储 I/O。
- **原因**：PR #73 原实现用 2 秒节流的门禁探测喂 `gate_denied`，`revoke_repository(scope, Some(id))` 更新账户代次之外只翻转仓库授权，页面因此在撤权后继续显示私有内容，`revoke + revalidate` 同窗口时永不生效。缩短间隔只是缩小窗口，不能消除漏判。
- **证据**：确定性回归 `repository_revocation_clears_the_displayed_page_in_one_drain`（单次 drain、不睡眠即要求清空，交付 head 上失败 run `653e5a3f`，把校验改回恒真再次失败 run `d2603345`，恢复后通过 `af02e39b`）与 `reply_captured_before_revocation_is_rejected_afterwards_and_never_revived`（撤权前完成的回复不得回填，重新授权不得复活旧令牌）；见[开发日志](docs/devlog/2026-11-03-repository-offline.md)与[仓库浏览](docs/repository-browser.md)。
- **范围**：任何“显示/发布已缓存或已授权内容”的消费方（页面、图片 provider、内嵌聚合区）。不适用于纯展示性、无授权语义的轮询状态刷新。


## L023：有效图片字节不能证明 SVG 内容已经正确显示

- **规则**：第三方 SVG 接入先检查实际响应的 CSS、时间线、字体与嵌入资源，再用原创最小 fixture 覆盖这些语义；验证要检查内容区域、必要图标与中间/最终时刻，并在真实组合页面核对布局。仅证明有效 PNG、尺寸、边框像素或 Ready 状态不足以验收。
- **原因**：`reader-svg` 初次静态实现通过 decoder/provider/cache 与 CI/review，但真实 Stats 的行依赖延迟 CSS fade-in，resvg 忽略时间线后始终 opacity=0；badge 的嵌套 SVG data logo 被 resolver 丢弃，背景和文字仍然让弱断言通过。图片布局独立交付也没有修正 AST 将同段徽章拆成多块的问题。2026-11-11 负责人据真实 Profile 否决 PR #82。
- **证据**：[返工记录](docs/devlog/2026-11-10-reader-svg.md#2026-11-11-负责人反馈后的集成返工) 与内容像素/延迟帧/分组几何回归。公开原始响应留在本地调查目录，没有因其公开可读就当作已获分发许可的 committed fixture。此前静态交付的通过记录保留为历史，不改写成人工验收成功。
- **补充（同字节与物理网格）**：品质排查要让参考浏览器和解码器消费同一响应，并区分作者风格、字体缺失、渲染器算术与设备像素不足。Star History 本来有手绘位移，但 resvg 重复乘 scale 和忽略内嵌字体是实际偏差；修几何前先定位这条差异。动画帧、保留最终图与逻辑盒可以有不同网格，成本须按各自真实像素累计；只给静态图 2× 不代表高 DPI 动画/收尾清晰。见[品质返工](docs/devlog/2026-11-10-reader-svg.md#2026-11-11-再次品质返工同字节参考设备密度与静默加载)。
- **范围**：SVG、图表、文档图片、动画及组合页面渲染；补充 L002/L012，不要求测试依赖实时外部网络。

## L024：可读降级不能冒充“已支持”，多段内容的单元拆分必须由模型与渲染器共用

- **规则**：当某类内容暂时无法按原语义绘制时（例如 AST 的 table cell 只有行内文本、没有块列表可挂图片），降级成 alt/文本只能算“保留可读内容”，不是“已支持”，相关文档、测试与注释都必须标成未覆盖，不能把降级状态写成特性。等模型层补上后，新增的多段结构（文本段与图片）必须由**同一个拆分函数**同时服务复制模型（`DocText`）与渲染器，逐段登记/消费单元；两边各写一套拆分规则会让选区偏移、游标与复制文本在部分行悄悄错位。
- **原因**：`reader-table-images` 修复前，`ast.rs` 的 `in_cell` 分支刻意保留 alt 文本，于是公开 README 的 Screenshots 表格只显示 “Dashboard/Monitor” 而看不到截图，负责人只能看到文字；主题文档也确实把“表格内图片不加载”写成边界，但没有阻止功能被当成“已支持表格图片”。修复时若只改渲染器、不让 `DocText` 用同一份切分，cell 内的图片会多出一个未登记单元，后续 cell 的选区与 Ctrl+C 都会错一截。
- **证据**：2026-11-11 `reader-table-images` 的 `ast::CellImage` + `cell_parts` 同时被 `doctext::DocText::cell` 与 `document::MarkdownView::table_cell` 使用，回归 `a_picture_cell_registers_one_unit_per_piece`、`copying_a_table_with_pictures_keeps_the_cell_text_and_tabs` 与 `screenshot_table_cells_draw_their_pictures_and_keep_the_caption_rows` 覆盖单元数、复制文本和真实布局；见[开发日志](docs/devlog/2026-11-11-reader-table-images.md)。
- **范围**：任何把“可读文本占位”用于暂不支持内容的地方（表格、列表、引用中的富内容、HTML 子集）；也适用于后续新增 cell/段落分段渲染的改动。

## L025：像素直传要迁移完整的解码与回收契约

- **规则**：从 encoded image/asset 路径改为直接 `RenderImage` 时，核对锁定框架实际执行的 EXIF 方向、RGBA/BGRA/alpha、帧 delay 与多帧行为，并同时迁移 atlas 回收和异步发布背压。不能把 CPU Arc 释放、首帧 Ready 或停止 await 当作所有资源与准入已经释放。
- **原因**：`reader-image-performance` 核对 GPUI 0.3.10 发现静态路径会主动应用 decoder orientation，而 RenderImage 直接接受 BGRA；`paint_image` 上传借用像素，但 atlas 不随 RenderImage Arc 自动移除。仅取消解码 await 也不会停下运行中的 blocking worker；若队列事件不保留准入，后台还会继续解码并堆积待发布缓冲。迁移一半会出现照片方向、动画、CPU/GPU 预算或隐藏 reader 的回归。
- **证据**：[性能开发日志](docs/devlog/2026-11-12-reader-image-performance.md)、`src/content/images/performance_tests.rs` 的 EXIF/alpha/GIF/WebP/取消回归，以及 `src/ui/reader/image_performance_tests.rs` 的有限动画收尾、请求阶段与资源退休回归。后端图片 target 已通过；真实 Windows 联合呈现仍待负责人验收，不把源码核对与状态测试说成原生 GPU 验收。
- **范围**：任何绕过框架 asset loader 直接移交像素的优化，以及后台图像生成的取消、事件队列和资源生命周期。

## L026：几何驱动优化要验证真实滚动范围与稳定布局

- **规则**：自然高度组件放进外层滚动宿主后，要断言宿主真的有滚动范围并能抵达后续内容，不能只检查内部正文高度或回调。首次布局可能使用暂时较宽的列，基于测量的图片网格还要核对稳定后的实际显示尺寸，并用门槛抑制细小变化的重复解码。
- **原因**：联合原图 fixture 中，Flow 正文高 3507px、reader 根盒却为 400px，外层 scroll reach 为零；Repository 可用并不能证明 Flow 可滚动。另一次首帧按暂时列宽保留 1822px，而稳定后的图片仅宽 271px（2× 需 542px），只允许网格增大就会长期保留多余内存。
- **证据**：[性能开发日志](docs/devlog/2026-11-12-reader-image-performance.md) 与 `reader_images_performance_view_tests.rs` 的四宿主滚动、cache-backed recovery、列宽/DPI 联合回归；修正后测得 542 → 802 → 1203px 网格。原生视觉与独立显存仍是另一条验收边界。
- **范围**：Flow/嵌套滚动宿主、虚拟列表中的测量探针，以及按显示几何派生的图像/图表资源。

## L027：像素优化要测完整显示链，并核对泛型实例化位置

- **规则**：新增显示网格重采样时，测量原始输入到实际显示网格的完整路径；native-grid decode 不能代表 resize 成本。按包优化 SIMD 依赖后仍慢时，核对泛型是否在未优化的调用方实例化；纯像素热循环可以用小型非泛型内核边界独立优化，业务状态、预算和取消仍留在调用方，并公开记录编译配置。
- **原因**：原生九图预览揭示标量 Lanczos3 的 decode 阶段平均约 2.3s。更换 SIMD 并只优化依赖后，完整 display probe 仍为 1.11s，其中重采样约 915ms；将调用封入优化的私有内核后，该段约 9.8ms，完整原图→1200×713 为 203ms，应用和 decoder 保持原配置。
- **证据**：[性能日志](docs/devlog/2026-11-12-reader-image-performance.md)，阶段 run `093d2989`，及透明边缘、EXIF、显示网格与原始 cache bytes 回归。数字为本机样本，不作跨机器性能保证。
- **范围**：调试构建中的 SIMD/图像/数值计算依赖，以及热循环跨 crate 的泛型调用。

## L028：目录搜索必须同时限定范围和时间，取消后核实子进程退出

- **规则**：按[目录搜索与工具时限](docs/agent-workflow.md#目录搜索与工具时限)限定搜索根目录和单次命令时限。找依赖源码先定位锁定版本的 checkout；不得为查一个文件执行 `find /` 或扫描整盘、整个用户目录。工具显示“已取消”后，若命令仍可能在运行，应核实实际进程状态，不只是看终端回执。
- **原因**：2026-11-15 三个 Agent 用没有 timeout 的根目录 `find` 查 Ely 主题源码，分别等待 1 小时 40 分 6 秒、1 小时 38 分 8 秒、1 小时 46 分 35 秒；管道末尾的 `head` 只限制输出，没有给搜索设置期限。当时 Pi 内置 `bash` 的 `timeout` 是可选参数且无默认值（现由派发扩展补 600 秒缺省），按 Escape 取消后三个 `find.exe` 仍残留、原父进程已退出。仅看终端状态会把资源泄漏误认成清理完成。
- **证据**：[恢复与超时能力核验](docs/devlog/2026-11-15-agent-tool-timeouts.md)。协调者定位锁定版本、取消调用，按 PID、创建时间、完整命令与父子关系核对出三个孤立搜索后只清理它们并确认退出；原会话继续，无需重建任务或切换模型。
- **范围**：Agent 的文件搜索、依赖定位和外部命令取消。探索命令的短时限不适用于构建、测试或 PR 审查等待；提示词要求、单次 timeout 和已部署的强制执行约束须分别说明。派发会话现已由扩展强制执行缺省超时，见[工作流](docs/agent-workflow.md#目录搜索与工具时限)。

## L029：语义颜色必须取上游权威数据，不能用本地哈希近似

- **规则**：UI 要表达“上游语义分类的颜色或名称”（语言色、标签色、分类名）时，先取上游发布的权威数据，固定修订与文件摘要，静态内置并保留许可文本；上游没有给出值时用已记录的中性回退。不要用名字哈希映射到本地调色板冒充上游语义。
- **原因**：哈希取色让同一种语言在不同仓库、不同版本里颜色不稳定，也与 GitHub 自己的语言条完全不同；用户看到的是“随机色”，不是“Rust 的颜色”。反过来，只换色又容易连带改动排序、比例、tooltip 与无障碍标签，所以数据来源和呈现契约要分开锁定。
- **证据**：2026-11-15 `repository-summary-polish` 把 `language_color` 的 `hash % 8` + `theme.colors.chart[i]` 换成固定修订的 Linguist 表；回归 `language_colors_come_from_the_pinned_linguist_table` 断言 6 种语言的确切色值与 COBOL/未知名回退，`colorless_and_unknown_languages_still_draw_one_segment_each` 断言逐语言一个色块、顺序与比例不变。见[开发日志](docs/devlog/2026-11-15-repository-summary-polish.md)与[仓库顶部资料组件](docs/repository-overview.md#已确认的展示)。
- **范围**：语言条、标签/分类色彩等需要与网页一致的语义色。不适用于纯装饰渐变或本就只随主题取色的组件。

## L030：取消刷新工作后必须交接加载态的所有权

- **规则**：保留显示内容的刷新取消旧任务后，要逐项为未完成的 Loading 指定后继：继续当前新请求、重新读取，或在上游失败时进入可重试终态。保留已显示值与真实在途的新请求；缓存预读 MISS 晚于失败结束也要结算，已完成的 work 句柄不能代表仍在读取。
- **原因**：Repository Refresh 推进请求代次后，旧正文、展开目录与 TOP 回复都被正确拒绝，但摘要/ref 失败没有执行成功路径里的恢复读取，导致没有任务负责的局部 Loading 长期存在。仅检查成功刷新或最终数据不能覆盖这条失败分支。
- **证据**：[刷新连续性日志](docs/devlog/2026-11-15-repository-refresh-continuity.md) 的第三、四轮审查与门闩回归；正文两例及分组/目录三例均先复现失败，再验证局部 Retry、保留兄弟值、新请求继续和缓存 MISS 晚到。
- **范围**：缓存首屏后的多阶段刷新、持久页面上的取消/重试，以及独立分组的异步状态机。

## L031：摘要只需要的字段不要让正常路径先取整份数据，永久的读取上限不能配重试

- **规则**：页面摘要只需要计数/最新一项时，让正常读取直接使用服务端的有界投影（例如 GraphQL 只取
  `totalCount` 与 latest 的标量字段），不要把“曾经能用的完整列表”当成主路径、再在超限时降级。固定
  的接收上限（响应字节数）对同一请求是永久的：UI 应把它显示为未知并说明下一步，而不是给出注定重复
  失败的 Retry。同时把可重试失败（网络/超时/5xx/限流）与权威拒绝（401/403/SSO/404/身份不符）分开：
  前者可以保留旧值并标缓存，后者必须替换已显示内容。
- **原因**：仓库概览原先每次打开/刷新都读取完整 REST Release 列表；单个 Release 正文/资产让响应超过
  2 MiB 上限，首屏直接显示内部限制文案和 Retry，重试永远失败且反复传输。摘要实际只需要“数量 + 版本”，
  用一次几百字节的 metadata 查询即可，且 `totalCount` 比本地翻页长度更准确。
- **证据**：2026-11-29 `ux-repo-context`。协调者无认证只读核对公开仓库：`per_page=100` 响应
  4,420,691 字节、`per_page=20` 1,568,516 字节；GraphQL `releases(first:1){totalCount}` +
  `latestRelease{...}` 为几百字节。综合回归见[开发日志](docs/devlog/2026-11-29-ux-repo-context.md)；
  真实数据形状由该任务记录，测试仍使用合成 fixture。
- **范围**：需要聚合/摘要的上游读取、固定响应预算导致的失败路径，以及“失败时是否保留旧数据”的
  状态设计。完整 raw 数据的低层 API 保持给真正的调用方，不用摘要取代它的契约。

## L032：指针点击不应画键盘焦点环，焦点指示要局部包裹控件

- **规则**：可点击且可聚焦的控件用 GPUI 的 `.focus_visible(...)`（而非 `.focus(...)` 或手写 `is_focused` 边框）绘制焦点环；焦点元素只包住控件内容，整行命中区域另用透明外层承担。回归要断言 paint 后的边框 quad，而不只断言焦点 handle。
- **原因**：把整行 `w_full()` 行同时作为焦点节点并用 `is_focused` 上色时，鼠标点击后 `window.focus` 会让整行出现横贯阅读列的矩形；键盘焦点也缺乏局部性。`.focus_visible` 只在键盘模态下生效，把焦点节点收缩到控件内容后环才跟随内容而非整列。
- **证据**：2026-12-01 `reading-control-polish` 的 Codex Review Summary summary 预览截图；修复前 pointer 测试能通过 `focus` 版本复现整行外框，改用 `focus_visible` 后指针无环、键盘环只包住三角与标题，长标题换行时仍不超出列宽。见 [开发日志](docs/devlog/2026-12-01-reading-control-polish.md)。
- **范围**：GPUI/Ely 中所有“点击 + Tab”双路径的控件、可聚焦行内披露控件。独立聚焦但有意不画任何环的按钮（如侧栏折叠）保持既有约定，不据此条强加焦点环。

## L033：任务临时文件归入当前工作树的 Git 忽略目录

- **规则**　任务产生的临时文件只能写入当前项目或任务 worktree 内、由仓库 `.gitignore` 忽略的目录。默认使用 `.agents/task/tmp/`。[工作流与核验方法](docs/agent-workflow.md#任务临时文件)
- **原因**　截图分析脚本把输出路径写成了 `D:/tmp-*.png`，PR 正文草稿也落在盘符根目录。这些文件脱离任务目录，清理 worktree 后仍需逐个辨认。
- **证据**　2026-12-01 从 D 盘根目录核实并删除了 18 张截图、6 个分析脚本和 1 份 PR 正文草稿。[清理记录](docs/devlog/2026-12-01-task-scratch-files.md)
- **范围**　主 Agent、基层 Agent 和审查者在开发、诊断、验收及 PR 交付时生成的临时文件。

## L034：分支提交和 PR 标题都要遵循 Conventional Commits

- **规则**　写提交和开 PR 时就按改动性质加类型前缀，合并前核对默认 squash 标题的来源。[提交流程](docs/agent-workflow.md#提交历史与合并方式)
- **原因**　原约定要求 PR 标题用英文，也要求保留 GitHub 默认合并消息，但漏了类型前缀。提交与 PR 都使用普通英文句子时，`main` 上的 squash 提交也会缺少类型。
- **证据**　#171 的唯一提交与 PR 都以 `Keep task temporary files` 开头，合入后 `cf6f4bf` 仍缺少 `docs:` 前缀。[PR #171](https://github.com/nocpiun/githux/pull/171) · [核对记录](docs/devlog/2026-12-02-conventional-commits.md)
- **范围**　所有新写的任务提交及 PR 标题，包括文档、草稿 PR 和审查后的修复提交。

## L035：同类通用控件只能有一份呈现，修复要核查全部调用点

- **规则** 相同语义的通用控件（这里指页内横向下划线 Tab）必须复用同一共享实现或同一组明确列出的通用样式参数；改动其中一个页面的控件时，先列出并核对所有调用点。只统一被反馈的那一处会把“同一种控件长得不一样”继续留给下一条路径。判定是否同类要按语义，不按外形近似：工作区文档标签、分段筛选器属于不同控件，不因为都有横向排列或下划线就被并进来。
- **原因** 仓库内容 Tabs 与 Pull request Conversation / Files changed 已迁到 `src/ui/content_tabs.rs`，本页窄态 Settings 也共用同一组主题参数和 `src/ui/tab_underline.rs`，但 Profile Overview / Repositories 仍保留自己的固定 112px/130px 宽度、居中文字、`SEMIBOLD` 和只属于 Profile 的 hover 背景。负责人用对照图指出同一页内 Tab 的 hover 行为不一致；问题不是某一条样式写错，而是第二份实现没有随共享控件一起迁移。
- **证据** 2026-12-02 `reading-component-consistency` 把 Profile 条改为 `content_tabs::render`，删除本地固定宽度、居中与 hover 背景；随后把窄态 Settings 逐项重复的 padding/图标/hover/focus 定义也收敛到同一 `content_tabs::draw_tab`，只保留它自己的横滚、键盘 reveal 与 `shrinkable: false`。回归 `profile_tabs_share_hover_focus_and_the_animated_band` 断言 pointer hover 不在 tab 盒上画背景、键盘 focus 填充 tab 自身盒、共享 accent band 移动/变宽；`narrow_tabs_scroll_without_content_overflow_and_keyboard_reveals_last` 加入窄态 hover 无底色断言，并继续验证 End 键揭示最末项。仓库/PR/窄态 Settings 的既有几何与键盘用例保留为同一控件的其他调用点证据。见[开发日志](docs/devlog/2026-12-02-reading-component-consistency.md)与[Settings 共享下划线](docs/settings.md#共享的活动-tab-下划线)。
- **范围** 页内内容 Tab、设置分类 Tab 等“同一语义、多个入口”的通用控件，以及后续新增同类页面。视觉修复的完成标准包含调用点清单和至少一个能区分旧实现的回归；不要求把语义不同的控件强并为同一个组件。

## L036：长列表按阅读方式选用触底续读或页码

- **规则** 连续阅读活动、评论或通知时，滚到列表末尾自动追加。需要定位、跳转或返回某页时，保留上一页、下一页和页码。普通续页不使用 `Load more` 按钮。续页失败应保留已有内容，重试同一页或游标。
- **原因** 用户在时间线上关心下一条内容，在可定位的结果列表中关心当前页和返回位置。两种任务需要不同的导航。
- **证据** 仓库与全局 Issue/PR 列表使用 `src/ui/work_list_pager.rs`，Files changed 保留页码。Issue/PR 活动、Profile 仓库、通知、远端搜索、提交历史与 Releases 滚到末尾续读。Release 的 Show all assets 在本地展开已获取的附件。[Windows 复查路径](docs/devlog/2026-12-02-reading-ui-follow-up.md)
- **范围** 设计和审查长列表时，按正常入口核对分页、焦点、已有内容和错误重试。

## L037：加载反馈跟随用户当前看到的请求

- **规则** 当前内容读取或刷新时，保留已显示的数据，用小型加载图标反馈进度。后台预读保持静默。请求结束后，达到读取上限或数据缺失用具体的轻量提示说明影响和可用的下一步。只有刷新已失败并继续显示缓存时才标明缓存来源，按资源范围提供可用的重试。重试开始和刷新成功时收起标记。
- **原因** Home 把结果覆盖范围作为 `Partial result` 文案写进列表，Profile 仓库在缓存首屏仍等待网络时就标为 `Cached`。侧栏曾用是否已有行判断加载状态，缓存一到就丢失加载反馈。
- **证据** Home 的回归用保留的四条结果和搜索上限触发旧文案。Profile 和侧栏的门闩场景覆盖已有行、请求中、失败和恢复。见[开发日志](docs/devlog/2026-12-03-quiet-loading-feedback.md)。
- **范围** 页面和区块的首屏、刷新、分页和离线回退。完整性、缓存来源与请求状态继续在模型中分别记录。[UI 设计标准 §11](docs/ui-design.md#11-异步加载缓存与错误处理)

## L038：拒绝证据要先进进程内状态，再写可能失败的持久记录

- **规则** 同一类拒绝（明确的 401 凭据拒绝）在多条入口都要先推进**注册表的进程内拒绝代次**（`AccountRegistry::record_credential_rejection`，参与 `RepositoryReadContext` 的发布判定），再去写可能失败的持久记录（`cache_recovery` journal 与缓存门禁）。两者不是同一个东西：`CacheAuthorization` token 只是进程内、不可持久化的展示代次，用来让消费方已经复制出来的 UI 值失效；真正的存储访问限制由持久 gate 与 scope 代次执行：`check_access` 管持久私有读取，`check_local_access` 管进程内 suspension。没有缓存绑定、或 journal 写不进去时，两者都不替注册表说话。写入失败可以报告错误，但不能成为“本次拒绝未发生”的依据。推进范围要跟被拒主体匹配：只有被拒账户仍是活动账户时才让屏幕上的列表失效，非活动账户的重验不能清空当前列表。
- **原因** 普通仓库读取路径一直先 `record_credential_rejection` 再写 journal，而 Settings 的 `AccountService::revalidate()` 只在缓存门禁成功时间接推进代次。在线-only 会话（缓存打开失败的回退或 `AccountService::open`）没有缓存门禁，journal 写入失败时注册表代次不变，控制器于是按“未切换账户”恢复上一份列表，把被拒凭据下的私有仓库重新显示出来，同时还显示错误状态。
- **证据** 2026-12-05 `settings-rejection-journal` 在未改动的 `41df318` 上用真实 Settings 控制器 + 在线-only 服务 + 注入的 `cache_recovery` 写入失败复现 `Ready([alice/private-old])`（run `1fb05f23`）；修复后同一用例逐帧断言私有行不再出现（run `c4d29661`）。把活动账户条件改成对所有账户推进时，拒绝非活动账户会清空当前列表（run `fccde6ad`）；恢复后通过（run `115c63eb`）。见[开发日志](docs/devlog/2026-12-05-settings-rejection-journal.md)与[账户目录](docs/account-persistence.md)。
- **范围** 凭据拒绝、撤权、登出等“先记证据再写持久状态”的多入口安全操作。补充 L021（跨存储屏障）与 L022（撤权令牌），不要求把非安全语义的写失败也按拒绝处理。

## L039：交互状态要存用户看到的身份，不存会被重排重新解释的偏移

- **规则** 菜单/列表的高亮、选择、焦点目标在可重排的区间里要存**稳定身份**（页号、条目键），行号或槽位只能在当帧由该身份解析；缩放、筛选、区间变化后按身份重新定位。身份落到另一个控件（例如隐藏项变成可见按钮）时，同一帧决定焦点去处，并用被消费者真正使用的那个索引（`Slot::Page` 的值）去取控件句柄，不用容器序号，也不调用会在身份不可达时 panic 的换算。
- **原因** 共享页码菜单原本存高亮行号。面板从 360px 加宽到 650px 后菜单仍打开，同一行号在新区间指向另一页，Enter 跳到用户没选的第 15 页；继续加宽到第 10 页成为可见按钮时又直接关闭菜单，焦点留在省略号上，Enter 打开的是另一段区间。存身份后这两条路径都指向同一页。
- **证据** 2026-12-05 `pager-focus-feedback` 先在未改动的 `ffc3a35` 上用新回归得到 `left: [15] right: [10]`，修复后 `open_gap_menu_keeps_the_chosen_page_when_the_pane_resizes` 覆盖“菜单存活”和“变成按钮后焦点交接”两条路径，另用真实 `Shell::bind_keys` + 真实 Escape 证明菜单不会被全局 Escape 绑定吞掉。见[开发日志](docs/devlog/2026-12-05-pager-focus-feedback.md)。
- **范围** 自适应页码、可缩放菜单、虚拟列表选择与任何按可见槽位保存交互状态的控件。补充 L015（未知高度）与 L035（同一控件只能有一份呈现），不要求把纯布局中间量也改存身份。

## L040：审查意见不能扩大 PR 的范围

- **规则** 每个 PR 的描述都要写清行为边界、明确排除项和验收场景。每轮修复前把意见映射到这些场景，并对照整份差异检查。已越界时停止追加，优先从干净基线按原范围重做。见[PR 范围](docs/agent-workflow.md#pr-范围)。
- **原因** 邻页预取曾同时牵涉多个页面和各自的权限、缓存处理。把每个相邻问题都塞进同一轮修改，会扩大每次验证和审查的范围，让原功能迟迟无法独立交付。
- **证据** [#195 的重建记录](docs/devlog/2026-12-03-numbered-neighbor-prefetch.md)保留仓库列表与共享预取窗口，Files changed 和全局搜索分别在 [#208](https://github.com/nocpiun/githux/pull/208) 和 [#209](https://github.com/nocpiun/githux/pull/209) 交付。
- **适用范围** 所有 PR，包括文档和审查返工。由本次修改直接引入的回归仍归原 PR 负责。
