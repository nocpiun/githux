# 正式 Shell 的 Home / Profile / Repository / 全局页面接入

更新：2026-11-03。状态：Home / Profile / Repository 接线见 [PR #42](https://github.com/nocpiun/githux/pull/42)，Notifications 与全局 Issues/PR 由 shell-global-pages 任务挂载。本文记录正式 Shell 中页面 host 的挂载、生命周期、导航和验证边界；组件契约分别见 [Home](home-view.md)、[Profile](profile-view.md)、[Repository](repository-browser.md)、[Settings](settings.md)、[Notifications](notifications.md)、[全局 Issues/PR](global-work-items.md)，账户服务见[账户接入](account-ui-preview.md)与[账户目录](account-persistence.md)。

## 这是正式入口，不是预览

`src/app/pages/**` 把已有页面组件挂到正式 `Shell` 的 workspace 标签上。产品默认启动仍是 Home；侧栏仓库、Home/Feed 内的用户与仓库链接、Profile 仓库卡片及 repository contributor 都通过同一个 `Shell::navigate` 打开或激活会话。

页面 host 只取得生产已有的能力：

- `AccountServices`：由 `app::accounts::Accounts` 提供的 `Arc<AccountService>`、`repository service` 与同一个 `BackgroundExecutor`。
- `RepositoryPageServices`：仓库页面按既有接口接收同一账户服务与 executor。
- `app::avatar` / `ui::avatar`：唯一头像 loader/cache 与圆形呈现，页面只接收已解码图片。

没有新增 PAT、HTTP 客户端、SQLite、测试账户或页面级缓存。`examples/*` 与 fixture 仍是独立开发 target，不在产品模块树或路由中（组件源文件现在同时被产品与 preview 复用，但 preview 仍不能证明正式接线）。

### 全局页面与 Issue 详情（Notifications / Issues / PR / Issue Detail）

- `Route::Notifications` 挂载 `NotificationsPage`：`AccountServices.repositories().notifications()` 建控制器，仓库链接经 `RepoService::is_current` 复核后打开应用内 `Route::Repository`。
- `Route::Issues` / `Route::PullRequests` 挂载 `WorkItemsPage`（`WorkItemKind::Issue`/`PullRequest`），默认 Assigned+Open，仓库链接同一复核后导航；两个列表的条目标题都经同一 `RepoService::is_current` 复核后打开或复用本类详情的标签：Issues → `Route::Issue { namespace, name, number }`，Pull Requests → `Route::PullRequest { namespace, name, number }`（目标内容见 [PR Conversation](pr-conversation.md)，本任务不改其内部）。
- `Route::Issue { namespace, name, number }` 挂载 `IssueDetailPage`（`src/app/pages/issue_detail.rs`），消费 `domain::issue_detail`、`github::issue_detail`、`data::issue_detail` 与 `ui::issue_detail`：只读展示编号、状态、标题、作者、标签、Markdown 正文（复用 `ReaderView` `MarkdownLayout::Flow`）与普通评论。时间线滚动到底部时追加下一批活动。`RouteKey::Issue` 以规范化小写 `owner/repo` + 仓库内编号区分与复用，与 `RouteKey::PullRequest` 及其他仓库同号互不冲突。同账户已授权缓存快照在后台刷新期间保留正文，瞬态错误显示 `Cached` + Retry，确认缺失（404/410）或失权（401/403）失效旧快照并显示对应状态；评论分页失败不抹除正文或已加载评论。
- `Route::PullRequest { namespace, name, number }` 挂载 `PullRequestPage`，展示 PR 摘要和 Markdown 正文，Conversation 的活动时间线在滚动到底部时追加。Files changed 通过页码定位文件。详见 [PR Conversation](pr-conversation.md)。Settings 沿用既有 Shell 账户设置实现。

## 页面生命周期

| 事件 | Home | Profile | Repository |
| --- | --- | --- | --- |
| 首次挂载 | 账户可用后创建 `HomeView`，分别请求 Home/Feed | 账户可用后创建 `ProfilePage`；先读基本资料，再由真实服务器 id/canonical login 绑定 `ProfileView` | 账户可用后创建 `RepositoryPage`，`activate` 捕获新 `RepositorySession` |
| 普通标签切换 | 保留两栏结果、滚动、焦点和请求身份，只停止时间更新/手势 | 保留 sections、滚动和 reader，停止背景 UI 工作 | 保留已验证内容、分支/路径/展开/reader 选择，不重读 |
| 关闭页签 | 释放 host，取消自己的请求 | 同左 | 同左；关闭一页不影响另一页 |
| 账户/授权变化 | 丢掉 host，在新上下文重建并重读 | 丢掉 host；旧 ProfileTarget/section 不复活 | 保留分支/文件/展开的导航意图；丢弃内容、固定提交、授权上下文后在新会话重读 |
| 重排标签 | 只改变 workspace 顺序，同一 `TabId` 与页面实例不变 | 同左 | 同左 |

`RepositoryPage::suspend` 是本次新增的小接口，仅结束滚动/阅读器手势，供普通标签切换使用；它不是授权失效路径。授权变化仍由 `activate`/`rebind` 的“新 session + 清空数据”语义处理。

页面 host 的读取不发生在 `render`。Shell 只在路由/账户 settle 时创建实例；普通绘制只读取已有实体。Home/Profile 在后台结果到达后经受锁队列和前台轻节拍发布。

账户发布切换可见 workspace 时，`Shell::cancel_account_scoped_view_state` 同时退休该 Shell 的标签重排状态与 GPUI 拖拽预览，旧账户的标题/图标不能跟随指针进入新 workspace。observer 无 Window 借用，平台清理延后到 effect；清理捕获当前 `TabDrag` payload 的存活令牌，payload 被释放或替换即永久失效，因此不能误停后来开始或属于其他窗口的拖拽。切回账户保留原来的真实会话，不复活 ghost。

## 结果发布与旧响应

每个 host 在请求前固定：

- 服务上下文（账户、host、授权 epoch、selection、服务实例）与 `PageReadSession`；
- workspace `TabId`、路由/目标资源、workspace incarnation；
- 该 section/列自己的请求代次。

应用成功或错误前同时复核服务 `is_current`、session 上下文、登录/canonical 目标和请求代次。任一不匹配都丢弃，错误与成功同等处理。由此覆盖：

- A→B→A 与同路由旧响应；
- PAT 替换、重新验证、切账户；
- 关闭后重开与标签重排；
- 快速切换分支、文件、Home/Feed 列；
- Profile 基本资料返回前后不同的 target 身份。

Profile 不把 hash/login/0 当作稳定数字 id：路由先保留请求 login；只有 `GET /users/{login}` 返回后，才用服务器 `id` 与 canonical `login` 建立 `ProfileTarget`/`ProfileBinding`，并让 Shell 校验 `TabId` 后再更新该会话标签。旧 login 的 UI 状态不会冒充新的数字身份。

## Home 与 Feed

- Home 固定 `involves:<当前认证 login> is:open`、无时间窗口、`updated` 降序，DTO 还会防御性过滤 closed/merged 项。
- Feed 只保留关注账号的三类动态：合并 PR（作者为主语）、星标仓库与创建仓库；未支持类型直接省略。详情与分页边界见 [Home 查询服务](home-query-service.md)。滚动到末尾自动读取更早页，首屏不足时继续补页；未知或失败不当作历史已耗尽。刷新仍为手动，Poll-Interval 到期不自行轮询。
- 页面组件发出的 action 在组件更新栈结束后才交给 host；Shell 的统一导航 sink 同样延后执行，覆盖 Home/Profile 链接及 Repository contributor，避免 refresh/navigation 重入正在更新的同一实体。
- 两栏独立加载、错误、Partial、空态和刷新；一栏失败不擦另一栏。
- 刷新按钮由 host 提供可用性。Feed 收到 `X-Poll-Interval` 后在该窗口内禁用刷新，不另建计时轮询。
- 登录前、凭据不可用或离线时显示“无当前数据/不可用”，绝不把 synthetic items 当结果。

## Profile

- 范围沿用已确认首版：基本资料、同名公开仓库根 `README.md`、repository pins（有 gist 时提示）、无任何 pin 时 Popular、host 生成的最近滚动一年贡献区间。
- Repositories 作为 Overview 旁的独立内容标签按需读取，返回同一个 Profile 会话保留筛选、已读页和滚动。路径与回退见 [Profile Repositories](profile-view.md#repositories)。
- README 是可选 section；`Missing`/`Unavailable`/`NotEligible` 直接省略，不显示空框或错误句。可用正文继承 Profile 背景、使用 Reader Flow 自然高度和内部 padding；真实操作错误继续走紧凑状态。
- 每个 section 独立失败，不擦除其他成功结果。
- 头像通过 `app::avatar` 加载并由组件接收已解码图片；失败/加载中保持首字母与固定尺寸。

## Repository

- 复用已验收布局：摘要、Star/Fork 只读计数、Releases/Contributors 紧凑组、页内 Tabs、真实文件树与 README/源码、Issues/PR badge、底部 language bar。
- 两个仓库标签的分支/路径/tree/reader/scroll 相互独立。
- 切分支只取消 Code 相关读取，不清除同仓库 overview；overview 的各端点继续各自独立。
- Star/Fork 没有写 API；本任务只接整页导航，不把未实现的回调报成成功。产物中它们的入口保持既有禁用语义。
- contributor 与 release 的 typed action 只在当前 binding/请求仍匹配时转发；contributor 进入统一 UserProfile 路径，外链只打开 http(s)。

## 导航

`Route::Profile` 仍是本人；新增 `Route::UserProfile { host, login }` 承载他人页面，key 使用 host + 小写 login。相同 alias 复用同一会话，服务器返回后只更新该资源的 canonical 展示名。

Feed PR 摘要的 Read more 经 `HomeAction::OpenPullRequest` 和延迟 `PageNavigation::Open` 打开应用内 `Route::PullRequest { namespace, name, number }`。同账户同一目标复用标签并显示对应 [PR Conversation](pr-conversation.md)。

2026-11-25：Home 工作条目的标题激活经 `HomeAction::ActivateWorkItem` 接入同一迟延导航通道。目标先由 `ui::home::work_item_target` 从 typed 身份（kind + 仓库 + 仓库内编号）一次性得出，不从标题推断；`PullRequest` 走 `Route::PullRequest`，`Issue` 走 `issue-detail` 提供的 `Route::Issue { namespace, name, number }`。同资源在同一账户内复用标签，同号不同库或同库 Issue/PR 不合并。Home 行的左侧图标与 metadata 中的 `#number` 发出同一激活（仅 pointer，title 仍是唯一键盘入口）；owner/仓库链接保持各自目标。投递前 host 核对 `HomeView::is_active` 与 `HomeView::has_work_item`，因此隐藏标签、切换账户或已替换快照后到达的旧激活不导航。

2026-11-26：合并 PR 卡片的 PR 图标、包含 `#number` 的标题、`Read more` 以及选中卡片后的 Enter 统一发出 `HomeAction::OpenPullRequest`，因此单击或键盘都能进入同一个 `Route::PullRequest` 标签；正文被截断与否都不影响标题入口。目标无法从事件解析出可用仓库/编号时，标题退回纯文本而不加 Link 角色或 Tab stop。Home 与 Feed 的这三类入口在真实 Shell 组合中有离线 fixture 回归（`src/app/pages/home/shell_nav_tests.rs`）；Issue 详情与 PR Conversation 都已在 main，fixture 同时断言真实正文与评论渲染（`issue-detail-body`/`issue-comment-301`、`pr-conversation-body`/`pr-comment-501`/`pr-comment-601`），因此不以空白标签页作为成功证据。

2026-12-05：`Shell::page_navigation_sink` 在挂载页面时捕获该页面所属的 workspace `TabId`，迟延的 `PageNavigation::Open` 派发时仅当它仍是 `workspace.active_id()` 才调用 `Shell::navigate`。覆盖范围是统一 sink 的 Open 分支：用户在回调执行前选中另一标签（click 与 dispatch 之间）时，旧页面的迟延点击或后台回调不能抢走新标签的导航，也不会新建或被复用标签改变选择。与同一 sink 中 `WorkReference` 的 `tab != active_id` 校验、`CanonicalProfile` 的会话校验保持一致；从当前活动标签发出的 Open、打开新标签、复用已打开标签与 `External`/`CanonicalProfile` 语义不变。真实 Shell 回归见 [开发日志](devlog/2026-12-05-deferred-page-navigation.md)。

## 页面内容几何与共享行（2026-11-04 视觉返工）

- `src/ui/page_layout.rs` 提供四个正式页面共用的内容几何：`PAGE_GUTTER = 16`、`PAGE_TOP = 16`、`PAGE_BOTTOM = 8`、`PAGE_HEADER_HEIGHT = 40`，与 Home 已有的 `px_4 / pt_4 / pb_2` 和 40px 列头一致。Home、Notifications 与全局 Issues/PR 都据此布局，页面 body 负责留白，标题行不再各自叠加内边距。
- Notifications 的页面 surface 改为 `colors.surface`，与 Home/Settings/列表协调；标题使用 `TextSize::Lg` + `SEMIBOLD`。
- Home 的 Involved 条目与全局 Issues/PR 条目改为同一 `src/ui/work_item_row.rs` 呈现（行高、标题、图标槽、圆角、选中底、元信息顺序与状态色一致），状态图标按 Open/Closed/Merged/Unknown 使用主题语义色。

## 滚动

Home、Profile、Repository、Notifications、Issue 详情与全局 Issues/PR 拥有局部 viewport。Settings、PR Conversation 和未挂载页的回退使用 Shell 会话 viewport。各页面使用共享 `ui::scroll`。

## 紧凑状态与布局精修（2026-10-29 第二轮反馈）

- `src/ui/compact_status.rs` 是页面紧凑状态的共享呈现：可重试失败为黄色 warning 标记 + tooltip 原因 + 单次重试（鼠标/Enter/Space），加载为 Ely spinner，确认空值为中性圆点；错误详情、登录提示、空状态和 Partial 仍保留必要文字。没有新增请求或轮询。
- Repository 文件树的目录 loading/Failed、树根失败/截断、分支失败与 reader loading，以及 overview 的 Releases/Contributors 错误/加载都使用同一组呈现。overview 的 no-latest 是确认空值，不会显示成 warning。
- Home 列 hard error 使用 warning+tooltip；loading 与 unavailable 保留文字与各自 marker。
- Profile section loading 使用 spinner；section error 使用 warning+tooltip，具体原因保留可读文本。
- Profile Pinned 卡片的描述和 language/star/fork 行按卡片内容起点对齐；文字层级与卡片布局不变。
- 本人 Profile 打开时，侧栏账户行不再显示仓库/导航行的选中线；头像、current 身份与账户交互不变。
- 历史缺陷：只移除 Profile README 的 280px 固定高度时，Reader 尚无自然高度 API，导致正文塌缩；随后已通过下述 Flow 接线修复，见 LESSONS L013。
- 2026-10-30：`reader-images`（PR #45，main `9522eee`）合入 Flow 后，Profile 在构造 README 时设置 `MarkdownLayout::Flow` 并注册 `on_layout_changed`。正文按真实高度完整展开、只由 Profile 外层滚动，文末 inset 保留。Pinned 简介同时改为自然换行、最多三行，卡片随内容长高。

## 顶部 `tab-refresh` 主动刷新（2026-11-19）

顶部 tab 条最右的 `tab-refresh` 由独立模块 [`src/ui/shell_refresh.rs`](../src/ui/shell_refresh.rs) 统一协调，映射到当前活动 tab 的路由与已挂载页面数据 owner，复用各页已有的真实在线刷新与状态：

- **呈现与防重入**：空闲可刷新时显示 `RotateCw` ghost 图标按钮；当前页任一已挂载分区处于刷新/加载在途时，同一固定方槽显示 Ely 动画 `Spinner`（`tab-refresh-spinner`）并忽略/合并重复点击；全部在途分区收尾（成功或失败）后结束动画并恢复可重试。
- **全路由适用性**：

| 路由 | 适用性 | 刷新范围与边界 |
| --- | --- | --- |
| `Route::Home` | 适用（需有效账户会话） | 同步重验证 Home 工作项列与 Feed 列，保留屏上内容、滚动与选择；Feed 处于 `X-Poll-Interval` 冷却期时不违背冷却，仍允许 Home 列刷新 |
| `Route::Profile` / `Route::UserProfile` | 适用（需有效账户会话） | 同步重验证 Basic、Pinned/Popular 仓库、Contributions 与 README 四个分区，保留屏上内容与阅读器；瞬态 Basic 错误原地报在 Basic 分区。选中 Repositories 时也刷新该列表，成功后替换首屏并保留筛选值 |
| `Route::Repository` | 适用（需有效活动会话） | 复用 `refresh_repository` 重验证仓库摘要、分支列表、当前分支固定快照/已展开目录/当前正文、overview 四组与 OPEN Issues/PR 计数；不遍历未展开目录，不触发任何写操作；通过 `Work` 在途计数与 `extras.has_in_flight()` 跨阶段追踪直到全部收尾 |
| `Route::Notifications` | 适用（需有效会话且不在冷却期） | 触发收件箱刷新，保留现有行与在途条目动作；服务端 `X-Poll-Interval` / 限流冷却期间禁用并提示冷却 |
| `Route::Issues` / `Route::PullRequests` | 适用（需有效账户会话） | 触发当前筛选的替换刷新，保留旧快照直到结果返回 |
| `Route::Issue` | 适用（需有效账户会话） | 重新验证单条 Issue 正文与第 1 页评论，保留当前正文和已显示内容直到结果返回 |
| `Route::Settings` | 禁用（无操作） | 本地账户设置页无远端数据刷新语义，不凭空发请求 |
| `Route::PullRequest` | 适用（需有效账户会话） | 重读 PR 摘要与正文，随后重读评论第一页；瞬态失败保留仍授权的内容 |
| 任一路由未登录 / 未挂载 / 授权失效 | 禁用（无操作） | 保持禁用，点击零请求 |

正式 Shell 的 Home/Feed、Notifications 和全局 Issues/Pull requests 使用标签栏 Refresh 进行常规刷新。独立组件预览保留页内刷新。读取失败后，内容旁的 `Retry` 标出恢复范围。Home/Feed 和 Profile 的分区重试只读相应分区。Issue 与 PR 的评论首屏重试保留正文，追加重试继续原游标。PR 摘要的失败反馈固定在正文上方。仓库 Issues 和 Pull requests 列表在筛选器旁显示缓存回退及对应的列表重试。续页失败的重试继续原游标。

- **跨页签与生命周期隔离**：`Shell` 按 `TabId` 订阅已挂载页面实体，仅当活动 tab 状态变化时通知 `Shell` 重绘工具栏。切换到相邻 tab、关闭刷新中的 tab 或切换账户时，每个 tab 呈现自身真实状态；旧 tab 或旧账户的异步晚到回复不会影响新活动页面。
- **预览入口**：正式程序 `cargo run --locked` 在真实账户下可用；离线交互预览 `cargo run --locked --example shell_refresh` 使用临时目录、内存凭据与 650ms 延迟 fixture 驱动真实 `Shell`，可在不配置真实 PAT 的情况下验证全路由刷新动画与禁用语义。

## 验证与限制

正式集成测试（`src/app/pages/tests.rs`）使用临时 SQLite、内存凭据、可控 transport、真实 `Accounts` 控制器、正式 `Shell` 与真实页面组件，覆盖：

- 登录后侧栏仓库打开真实 RepositoryPage，并保留普通激活状态；
- Home/Feed 两栏真实 page-data 请求与结果；
- 他人 Profile 在服务器身份返回前没有数字 ProfileTarget，返回后 canonical login 更新目标会话；
- 同一资源激活/重排复用同一页实例与导航状态；
- 关闭一个仓库标签不关闭或清空另一个；
- 重新验证推进授权 epoch 后旧页面 host 被丢弃。
- Notifications 读取收件箱、仓库链接进入应用内 Repository、Done 走真实 DELETE 并移除行；Issues/PR 读取各自账户作用域列表且同资源复用 tab。

此前真实 Windows 窗口已核对正式 binary 的 Home/Feed 数据、仓库 README/树/分支、Profile 与滚动；负责人已验收关联 UI 修复、Reader HTML、Profile README polish 和 Home Feed，并授权本任务收尾后合并。最终组合验证见 [收尾记录](devlog/2026-10-29-shell-pages.md#2026-11-01最终整合)。本次整合不补称此前未测的完整登录/切账户、IME、多 DPI/跨屏或触控板均已验收；Notifications 与全局 Issues/PR 的原生窗口验收仍需负责人确认（对应 PR 保持 `pending`）。Settings 仍是过渡设置页。
