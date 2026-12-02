# Notifications 只读收件箱

本任务交付独立的数据适配、账户控制器、列表、条目动作和原生 example。正式 Shell 的 Notifications 路由与动作由 `app::pages::NotificationsPage` 挂载，离线读取复用应用级账户缓存。

条目动作是 GitHub 收件箱语义：**Done（完成）**、**Unsubscribe（取消订阅）**。Save for later 当前没有公开接口，因此不渲染常驻禁用按钮；Done 不是 mark read，已有动作都不代表订阅/取消订阅之外的写能力扩张。

## 已确认范围

默认 `GET /notifications?all=false&participating=false&per_page=50&page=1`，不加 `since/before`，包含 watched 与 participating 来源的未读通知。第一次进入先尝试读取缓存并刷新一次，之后仅显式刷新和加载更多，无后台轮询。首版只提供单条 Done 与单条 Unsubscribe：不渲染当前不可用的 Save for later，也不做 mark read、全部已读、Done-all、按仓库通知页或其它 Watch/Ignore/订阅管理动作。

行展示真实字符串 thread ID 对应的标题、仓库、reason、更新时间、unread，以及右下角常显的 Done、Unsubscribe 两个紧凑图标按钮（Check、EyeOff）。时间在上、按钮在下，不依赖 hover 才可发现；窄屏时右列固定宽度、标题真实收缩，按钮不挤出条目或覆盖文本。thread ID 不作为 Issue/PR ID。列表保持服务端顺序，跨页按 ID 去重；标题和未知类型不猜详情地址，不跳浏览器。仓库名独立输出 typed `RepositoryNavigation`（真实 repository ID、owner/name、`RepositoryReadContext`），供宿主核验当前账户及 tab/incarnation 后打开应用内 Repository。行背景与列表焦点下的 Enter 打开该行 primary target：已验证且宿主支持的 Issue/PR，否则该行已知仓库；仓库 link 与动作按钮各自停止传播，不重复导航。

## 重启后的离线阅读

正式页首次加载时在后台读取当前保存账户的历史投影，再发起在线刷新。保存的条目继续使用同一套仓库与 Issue/PR 路由，首次刷新和 Retry 进行时保留条目。网络、超时、服务端故障或限流后显示 `Saved notifications · refresh failed`，其 tooltip 显示上次同步时间，冷却结束后可重试。成功刷新替换旧列表，包括权威的空结果。历史投影及 Partial 都不能证明当前未读总数。历史条目的写动作要等在线刷新确认后才可用。

每账户最多保留按服务端顺序取出的最近 100 条已加载通知，单条序列化上限 4 KiB，投影上限 256 KiB，受应用缓存容量与淘汰策略约束。缓存保留上次获取的 `unread` 状态、行展示字段、真实仓库 ID 和现有路由解析器已接受的主题 URL。已读与未读条目均可进入投影。离线行的圆点和无障碍名称反映上次观察，顶部仍只表示已加载行数。首次在线刷新始终无条件请求，磁盘投影不携带续页或验证器。仅非 Partial 的在线结果可更新投影，任一依赖页的 `no-store`（含失败响应）或明确的 SSO 授权限制会使旧投影失效。

投影使用保存账户的私有聚合门禁。所有成员仓库也须通过各自的缓存门禁，混合可见性使用同一规则。明确撤权原子清除旧聚合并使已有显示票据及旧写入票据失效。账户移除、换 PAT 和凭据拒绝沿用原账户生命周期。显式动作发送前使投影及旧写入票据失效，确认完成后再清除一次。动作无法确认时可能丢失旧离线投影，后续仍可在线刷新。存储不可用时，在线读取与在线动作照常执行。如果两次失效都因存储故障无法写入，缓存恢复后可能仍存在旧投影，须由下一次权威刷新替换。

## 行排版与读状态（2026-11-01 负责人反馈后）

每行是紧凑两行布局，参照 GitHub 网页通知列表：

- 左侧固定窄槽依次放 unread 圆点（6px）与 subject 类型图标；图标用 `control_height(Sm)` 固定槽位且竖直居中，不用 `pt_1` 这类手工补偿。
- 内容块两行：第一行是较小的弱化 owner/repo 元数据，右侧是相对时间（有主次、不挤压正文）；第二行是主要标题，标题与仓库文本同左起点。
- 读状态只用背景 + unread 圆点 + 标题字重区分：未读用 `info_subtle` 背景、`info` 圆点、`FontWeight::MEDIUM`，已读用 `surface`、无圆点、`FontWeight::NORMAL`；hover/selected 用 `hover`/`active` 混合后仍保留未读底色。不渲染 Read/Unread 字样或 badge。无障碍名称仍表达读状态。圆点与底色共用 semantic `info` 色系；不再用 accent 圆点配 info 背景，避免深色下近白/浅色下近黑与底色脱节。`unread_feedback_is_legible_in_dark_and_light_palettes` 对 dark `geek_neutral` 与 Ely light 分别断言圆点对行底对比度 >= 3:1、未读行对已读 surface 有可测差异，以及 hover/selected 两个状态都保持未读区分。
- reason（Watching/Mentioned/Review requested…）不另占行，放在 subject 图标 tooltip。
- 标题的 pointer、hover 下划线、tooltip 与点击都只在标题文字本身：`flex_1` 属于外层非交互 slot，文字自身按 intrinsic/受限宽度排版并原生 truncate，不再覆盖标题行剩余空白。`notification-title-slot-N` 是可测的空白范围；`notification-title-N-tooltip` 只在文字上出现。旧实现把 `flex_1` 直接放在标题上，悬停标题右侧空白仍显示标题 tooltip。
- 标题 tooltip 始终给出完整标题（长标题被 truncate 时仍可读）；已验证的 Issue/PR 额外显示 `issue #N` / `pull request #N`。不可识别或宿主未声明的类型保持普通文本，但仍有完整标题 tooltip，不制造详情链接。
- 行背景（包括标题行剩余空白、元数据空白）和列表焦点的 Enter 都打开 primary target；标题文字 link、仓库 link、Done/Unsubscribe 各自 `stop_propagation`，一次点击只产生一个导航或动作。不可识别/未声明类型的标题文字本身保持 inert，不会因为整行可点而变成仓库点击。动作列即使按钮禁用也有自己的 stop 区域，避免回落到行导航。`row_background_and_enter_open_the_verified_primary_target` 与 `title_hit_area_and_tooltip_cover_the_text_only` 覆盖 Enter、空白点击、文字点击、仓库 link、禁用按钮和 Done 的计数。
- 仓库 link 的 pointer、hover 下划线、tooltip 与点击都只在仓库名本身的文字盒上：`flex_1` 属于外层非交互 slot，链接自身不 grow。此前 `flex_1` 直接在被链接元素上，链接在 960px 窗口实测宽 740px，点到名字右侧空白仍会打开仓库；回归 `the_repository_link_covers_the_name_and_not_the_row_blank_space` 断言短名字不占半行、点空白不导航、点名字仍导航。
- 时间复用 Home 已验收的 `relative`（抽取到 `src/ui/relative_time.rs`），显示 Just now / N minutes ago / N hours ago / Yesterday / N days ago / N months ago / N years ago，绝对时间只放 tooltip；无效为 Time unavailable、未来为 In the future，不伪装成功 ago。可见时一个 30 秒低频本地时钟刷新，隐藏/释放/失活不留下计时任务，且不触发任何 GitHub 请求。
- 顶部只显示已加载行数 `N`（无 `loaded` 字样），tooltip/无障碍说明它只是当前视图已加载数量，不是远端未读总数。

## 主题直达（2026-11-24，2026-11-26 打通 Issue）

标题只有在能可靠识别为 Issue/PR 时才成为应用内链接，其他通知保持原有“标题无动作”行为。识别在 domain 层完成，不读取 subject URL：只接受 `https://api.github.com/repos/{owner}/{repo}/(issues|pulls)/{number}`，且要求

- scheme 为 `https`、host 精确为 `api.github.com`、默认 443 端口，拒绝 userinfo、query、fragment；
- `owner/repo` 与本条通知的 typed `RepositoryIdentity` 精确一致；
- subject 类型与路径一致：Issue 只接受 `issues`，PullRequest 只接受 `pulls`；其它类型（Release/Commit/Discussion/Unknown）一律不匹配；
- 编号是正的十进制整数，拒绝 `0`、符号、空白、前导零和溢出。

缺 URL、错 host、错仓库、错路径/类型或编号不合法时返回 `None`，标题仍是不可点击的普通文本，不跳 GitHub、不请求 URL、不猜测详情地址；标题文字点击不会冒泡成仓库动作，只有该行背景按 primary target 回退到已知仓库。匹配成功且宿主声明支持该类型时，标题才是独立 link（完整标题 tooltip 额外带已验证编号，无障碍名称标明目标），点击只发出 typed `SubjectNavigation(context, target)`；宿主未声明的类型保持普通文本，不制造无效链接，行级 Enter/背景也不猜测详情目标。仓库链接和 Done/Unsubscribe 两个按钮保持各自动作，click 都会停止向父级传播。

宿主 `src/app/pages/notifications.rs` 通过 `on_subject(callback, can_open)` 声明能力，并在打开路由前重新核验 `RepoService::is_current(context)`；组件自身也先用 `controller.verify()` 拒绝账户切换后的旧行。Issue 与 PullRequest 都路由到各自的 typed 详情页：Issue 用 `Route::Issue`（#106），PullRequest 用 `Route::PullRequest`（#109 的对话页）。二者即便同仓库同编号也是不同路由与不同 tab。两者都已落 main，Shell 回归同时断言通知 Issue #42 的正文/评论与通知 PR #42 的对话正文/评论。

回归覆盖 domain 的 host/owner/repo/type/number 正反例，UI 的“可靠且已声明支持的行打开、不可靠或未声明支持的行保持普通文本、仓库链接与按钮独立、切账号旧行无效”，以及正式 Shell 中通知 Issue #42 真正渲染 issue 正文与评论、同通知复用同一 tab、同仓库同编号的 PR 走另一条路由、另一个仓库的同号 Issue 另开 tab、`github.com` HTML subject 保持原位、仓库链接与 Done 独立。2026-11-29 的交互回归另覆盖标题文字命中范围与完整标题 tooltip、行背景/Enter 的 primary target、未知类型的仓库回退、仓库 link/Done 不重复导航、Save 不渲染，以及深浅主题下的未读反馈对比度。

### 无真实未读通知时的验收方式

1. `node scripts/verify.mjs -- cargo test --locked --bins notifications_route_reads_routes_repositories_and_completes_done`：这是真实 Shell + 真实页面宿主 + 真实通知控制器，只把 GitHub 换成确定性 fixture；它断言点击通知 Issue 行后 `issue-detail-body` 与 `issue-comment-401` 出现，点击通知 PR 行后 `pr-conversation-body`、`pr-comment-401` 与该 PR 自己的正文出现。
2. `node scripts/verify.mjs -- cargo run --locked --example notifications`：离线预览，`Subject targets` 场景里前两条提供可靠 Issue/PR 目标；宿主回调在底部状态行显示解析出的 `issue #123` / `pull request #77`，可直接观察哪些行成为链接、哪些保持普通文本。
3. 若要在正式应用里看到真实 Issue 正文，需要账户确有未读通知；没有时用上面的 fixture 断言作为等价证据，或先在该账户任意仓库制造一条通知（例如给自己参与 issue 留言）后刷新 Notifications。

## 数据和控制器

- `src/domain/notification.rs` 定义 thread、subject、partial 和错误。未知 subject 类型保留为 `Unknown`；未知 reason 安全显示 Other notification。subject/comment/repository URL 不发起读取、不变成导航地址。
### 条目动作（账户作用域）

- `mark_done`：`DELETE /notifications/threads/{id}`，只有 **204 No Content** 才确认完成；200/403/404/超时都不当作成功，绝不使用 `PATCH` read 冒充完成。线程 ID 只允许 `[A-Za-z0-9_-]`，不能借分隔符跳出固定端点。
- `unsubscribe_thread`：第一步 `PUT /notifications/threads/{id}/subscription`，JSON `{"ignored":true}` 与 `Content-Type: application/json`，必须 200 且响应 `ignored=true` 才算忽略成功；随后调用 `mark_done`，因为 GitHub 收件箱的 Unsubscribe 会从 inbox 移除通知。**只用 `DELETE subscription` 对 watched repo 无效，禁止使用**。两步各自经过一次 `RepositorySession::read` 的授权检查，账户切换/换 PAT 发生在两步之间时第二步不会用旧凭据发出。
- 若第一步成功而第二步 Done 失败：保留「已确认取消订阅」的事实，状态为 `UnsubscribedPendingDone`，只提供重试剩余 Done 的入口，不回滚、不谎称全成功、不本地删行冒充完成。
- 写请求按 thread 串行：进行中该条两个动作禁用并以 spinner 表示，其他行不受影响；重复点击不产生第二个请求。失败保留条目，显示 warning 图标 + tooltip 与真实重试入口。
- 条目动作有独立的取消令牌：刷新/加载更多只替换列表请求令牌，不中止进行中的 Done/Unsubscribe；只有离开页面或视图销毁才停止动作。动作代次在控制器生命周期内单调递增，跨取消也不会被旧回复覆盖。控制器最后一个持有者释放时仍取消读写令牌（丢弃 source 不取消，见 L005），避免销毁页面后仍有排队写请求发出。动作冷却以截止时间实时计算，服务端冷却到期后按钮自行解锁，不需要额外网络请求。
- 已确认 `ignored=true` 的 thread 单独记录：之后重试 Done 再失败仍是“已取消订阅、待完成 Done”，不会重新提供 Unsubscribe。
- 账户切换、移除、换 PAT 或旧响应到达时，动作成功/失败都按 `RepositorySession` 的 context 与动作 generation 丢弃；已确认 Done 的 thread ID 记入 tombstone，之后到达的旧列表页或刷新不会把它复活。
- 写请求结果不明（超时/断连）不自动重放，也不把 401/403/404 当成功；`X-Poll-Interval` 与限流冷却沿用读取路径的语义，写失败同样进入冷却。
- **Save for later**：当前公开 REST 列表与公开 GraphQL 均无 save/read-saved 接口。2026-11-29 交互审查后不再渲染一个永久禁用、点击无效的按钮，避免它看起来像可用功能；不伪造成功、不本地收藏、不读 cookie、不使用未公开接口。若未来出现正式支持，先带一手证据报告协调者，再在同一改动接入真实动作和可用状态。

这些写操作建立在 `src/github/client.rs` 与 `src/network/transport.rs` 的通用 PUT/DELETE 基础上；该基础从 `feature/repository-star` 的固定提交 `a707021db4bef6945b27653a75988de8820f81ab`（相对 base `9c405942654237b95cceb10c0f8543ee1a6f06a5`）按协调者授权精确引入，保持与 Star 任务一致的形态以便后续归并；没有复制 Star 的其他文件，也没有另造 mutation 框架。

- `src/github/notifications/mod.rs` 每次只读一页，复用固定请求头、标准 `reqwest::Url` origin 判断、共享错误分类及接收时 body 限制。continuation 为不可构造的 cursor；仅接受同源、相同 notifications path、固定 all/participating/per_page 和恰好下一页的 Link。跨域、不同端口、userinfo、循环、额外查询参数均停止并标 Partial。
- 默认每页 50、最多 20 页/1,000 个已加载 thread、单响应 2 MiB。达到限制标 Partial，不声称全局未读总数。UI 的 `N loaded` 仅表示当前加载的去重行数。
- `RepoService::notifications()` 捕获一个 `RepositorySession`，`Notifications` 通过其 `read` 复用凭据 blocking load、共享 semaphore、取消和 auth epoch/selection/service-instance 检查。没有第二套 PAT 管理或 endpoint 私有 semaphore。
- `begin` 在请求开始即设置 busy/generation。首次进入幂等；手动刷新可使在途追加失效；重复相同请求不派发。`finish` 在成功、失败、headers、validator 和 busy 发布前核验账户与请求 generation。账户变化必须由宿主创建新 controller，旧 controller 的 snapshot 不返回旧行。
- 追加失败保留既有行与 continuation；首页失败不变成 empty。只有成功、完整、无错误的空列表才显示 No unread notifications。刷新失败保留旧快照并显示错误；SSO partial 即使零行也不显示有效空。
- `X-Poll-Interval` 约束手动刷新，缺失时保守 60 秒。若已显示保存条目且本次断网或超时没有收到响应，可显式重试，已有冷却仍有效。响应 headers 在 status/parse 失败时仍进入冷却。限流遵从共享 typed 分类、Retry-After 和 primary reset，未知限流至少 60 秒；冷却不自动重发失败请求。触底续读不受首页轮询间隔阻止，仍遵循 rate cooldown。
- 仅对同 controller、同参数、已保存且无 partial/error 的首页表示原样发送 `If-Modified-Since`。304 保留后续加载行和 continuation；没有验证器的 304 是错误。partial/失败清除 validator，不能因条件请求跳过缺页补取。

## 页面背景、标题与内边距（2026-11-04 返工，2026-11-05 二次修正）

页面内容 surface 使用与 Home/Settings/全局 Issues-PR 相同的 `colors.surface`；此前用 `colors.bg` 会与顶部 tab bar 形成两条不同底色。标题复用其它正式页面的标题体系（`TextSize::Lg` + `SEMIBOLD`，行高 40），正文 gutter/top/bottom 来自共享的 `src/ui/page_layout.rs`（与 Home 现有 `px_4 / pt_4 / pb_2` 一致），不再由 header 自带 `px_3/py_2` 叠加出双重留白。已读行底色改为 `colors.surface`，未读行仍是 `info_subtle` + 圆点 + 字重；通知行排版、右下角动作与相对时间不变。

**2026-11-05 二次修正（负责人截图否决后）**：只统一 gutter 不等于标题对齐。Home 的列头在 16px gutter 内又加了 `px_2`（8px）内缩，所以 Home 的标题起点是 gutter + 8，而行起点才是 gutter。Notifications 的 header 此前只有 gutter，标题因此比 Home 更靠左。现在 header 额外使用 `page_layout::PAGE_HEADER_INSET = 8`（与 Home 的 `home-header` `px_2` 一致），**只有标题行**加这层内缩：列表与空状态仍只占 gutter，左右内容边缘与 Home 相同，不能跟着标题一起右移。空收件箱与有条目两种状态共用同一 header/列表容器，几何一致；不新增占位文案。回归 `notifications_heading_and_content_edges_match_home_in_empty_and_populated_states` 在 Empty 与 Mixed、宽/窄两种尺寸下分别断言列表左右边缘等于 gutter、标题文本起点等于 gutter + inset（`debug_bounds` 返回的是边框盒，内缩体现在标题内容盒上，不能拿 header 盒去比 inset）。

保留的 tab 若在首次读取返回前离开，控制器会取消请求但不设 `loaded`；`set_active(true)` 因此在未加载、无进行中请求且无错误时重启读取，避免返回后留下永久空白收件箱。已加载的空收件箱、进行中的请求与已有错误都不重发。

## 组件与挂载

`src/ui/notifications/mod.rs` 的 `NotificationsView::new(controller, executor, on_repository, window, cx)` 在构造时开始 first load，通过共享后台 executor 和 oneshot 发布完成。每次布局完成后检查虚拟列表的末行。滚到底或短页未填满视口时，在当前可见且授权有效的收件箱自动追加。末尾留白随内容滚动，追加保留已加载行、选择和滚动锚点。搜索浮层覆盖收件箱期间暂停自动续读。实际列表用 GPUI ListState 虚拟化，公共 `scroll::Motion` / `Bars` / `Bar` 驱动 wheel 与 thumb。每个页面自己的列表焦点、选择、scroll/fade 状态不共享。相对时间复用 `src/ui/relative_time.rs`（由 Home 的 `time.rs` 抽取而来，Home、Notifications 与其它已存在消费者共用同一实现；`src/ui/home/time.rs` 保留为仅转发的兼容 shim，避免其它 `#[path]` 消费者出现第二份解析器；Home 的行为与回归测试原样保留）。

Arrow/Home/End/PageUp/PageDown 移动选择并 reveal；列表焦点下 Enter 打开当前行 primary target（已验证且宿主支持的 Issue/PR，否则仓库）。仓库 link 与已知标题 link 可单独 Tab/Enter 激活，父列表不重复处理它们的键盘事件。不可识别标题保持普通文本。刷新和追加同一时间只启动一个请求，进行中显示紧凑 spinner。追加失败暂停续读，错误图标的 tooltip 包含恢复建议，可点击或通过键盘激活 Retry 重试对应页。窗口失活取消交互动画；页面隐藏（keyed state release）或宿主调用 `leave` 时取消在途读取，返回保留实体不会重新首载。宿主仍须在 callback 执行时核验自己的 tab/incarnation。

正式 Shell 宿主见 [`src/app/pages/notifications.rs`](../src/app/pages/notifications.rs)：`AccountServices.repositories().notifications()` 建控制器，`on_repository` 经 `RepoService::is_current` 复核后转 `Route::Repository` 应用内导航；无账户/控制器不可用时显示明确的 unavailable 占位而非空白或 fixture。

## 官方接口证据

2026-11-01 重新只读抓取 [GitHub Notifications REST 官方文档](https://docs.github.com/en/rest/activity/notifications?apiVersion=2022-11-28) 的 [机器可读正文](https://docs.github.com/api/article/body?pathname=/en/rest/activity/notifications&apiVersion=2022-11-28)。文档确认 Classic PAT、`notifications` 或 `repo` scope、fine-grained token 不支持该端点；默认 all=false/participating=false、按更新时间排序、per_page 最大 50、Last-Modified 与 X-Poll-Interval。响应为 Thread 数组，id 为字符串，repository 为 Minimal Repository，subject 含 title/type/url/latest_comment_url，last_read_at 可 null。2026-11-02 再次只读核验 [Mark a thread as done](https://docs.github.com/en/rest/activity/notifications#mark-a-thread-as-done)、[Set a thread subscription](https://docs.github.com/en/rest/activity/notifications#set-a-thread-subscription)、[Delete a thread subscription](https://docs.github.com/en/rest/activity/notifications#delete-a-thread-subscription) 与 [Managing notifications from your inbox](https://docs.github.com/en/subscriptions-and-notifications/how-tos/viewing-and-triaging-notifications/managing-notifications-from-your-inbox)：Done 是 `DELETE`（204），与 read/PATCH 不同；订阅更新是 `PUT .../subscription`，`ignored=true` 才是忽略；收件箱的 Unsubscribe 会一并移除通知，因此实现为「先 ignored、后 Done」两步；对 watched repo 只删订阅不会生效。Save for later 在这两份公开 API 中都没有对应条目接口。

此端点需要认证且可能包含私人通知，因此本任务只核验官方公开 schema，再用确定性 fixture；没有读取任何实际私人通知，也没有对真实账户执行写操作。

## 预览与验证边界

运行 `node scripts/verify.mjs -- cargo run --locked --example notifications`。example 复用真实 AccountService → RepositorySession → Notifications adapter/controller → view；仅临时 SQLite 账户元数据和既有 InMemoryCredentialStore，合成 PAT，不打开正式账户目录/平台凭据。`src/bin_support/notifications_fixture.rs` 按请求资源重复应答，测试和预览共用，支持 mixed、多页重复 ID、empty、首页/后页一次失败后恢复、SSO partial、未知类型、延迟和 1,000 行。合成 fixture 的 `page_one_rows` 用注入固定时钟生成分钟/小时/天/未来/无效的时间分布，且混合 Issue/PR/Release/Commit/Discussion/unknown 类型与已读/未读，不全是同一硬编码绝对时间。未建模请求为开发错误 599，不伪装 404。

自动化模拟、原生窗口与正式 Shell 集成分别记录在 [本任务开发日志](devlog/2026-11-01-notifications.md)。UI PR 保留 pending，等待负责人原生验收；编译成功与 GPUI 测试不能代替 Windows 输入、滚动手感、多 DPI 和真实 PAT 的验收。
