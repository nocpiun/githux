# 仓库浏览页面（repository-browser）

更新于 2026-12-02。本页记录仓库浏览从 R3 独立预览到正式 Shell 的接入，以及当前页内阅读行为。`RepositoryPage` 通过 `data::RepositorySession` 和 `ui::reader::ReaderView` 读取仓库。开发预览和回归使用同一套按请求应答的 fixture。[正式 Shell 接入](shell-page-integration.md) · [预览](../examples/repository.rs) · [回归](../src/ui/repository/tests.rs)

## 统一页面与 overview 服务组合

负责人将 repository-browser 与 repository-overview 合并为一个任务，唯一联合验收入口是 `cargo run --locked --example repository`（PR35）。`RepositoryPage` 拥有一个真实 `Entity<RepositoryOverview>`；identity/description（右侧 Star/Fork）→ 自然高度 compact Releases/Contributors → 页内 Tabs（右侧 branch）→ Code 的真实目录树与 ReaderView → 页面底边 Languages 色条。没有第二个 header、模拟 reader 或并行验收页面。`repository_overview` example 仅保留为组件开发探针。

仓库详情确认 canonical `RepositoryIdentity` 后，页面在现有账户服务创建 `PageReadSession`，**完整比较其 RepositoryReadContext 与该页 RepositorySession context**，包括服务实例、账户、授权 epoch 与选择代次。只有相同且仍有效才启动 releases/latest_release/contributors/languages 四个独立后台调用；不新建数据库、网络 client、登录或 PAT 路径。目录与 README 不等待它们完成。

`extras.rs` 独立管理仓库作用域取消源、每端点请求代次和结果队列；发布前再次验证服务 context、活动页面、仓库 binding 与端点代次。成功、Partial、latest 404 与失败分别保留；一项失败只影响该组。Languages/Contributors Retry 只读取该组，Releases Retry 重读该组的 list/latest，不改变分支/文件/展开目录/reader。没有 render 请求或自动重试。

分支切换只取消 Code 读取，**不清除或重取同仓库的 overview**。deactivate、重绑、账户/凭据失效、释放页面会取消 extras，旧成功/失败及动作一律拒绝。RepositoryPage 验证摘要版本的 binding、ID、tag 与 URL，随后在页内打开版本详情。Contributor 动作通过 `PageAction::Overview` 交给宿主。版本和关联头像支持鼠标及 Enter/Space，匿名头像不可导航。头像保留宿主 decoded-image hook，未提供时显示首字母。

联合场景通过同一个有界场景选择器：Overview loading（2 秒）、partial、单组 error（Languages 失败一次，内部 scoped Retry 可恢复，无常驻文案入口）、zero、long、latest unavailable（list 非空但 latest404）。共享 request-routed fixture 为同一 `octo/ledger` 提供全部真实 service 管线端点。

## 页面结构

仓库摘要下方是横向页内 Tabs。Code 显示左侧文件树和右侧阅读器，Issues 与 Pull requests 显示各自的列表，Releases 显示可继续加载的版本列表和页内详情。Settings 内容区留空。页内 Tabs 与应用级 workspace 标签各自保存状态。Releases、Contributors 和 Languages 摘要由独立的 overview 组件渲染。[Pull requests 阅读](repository-pull-requests.md) · [Releases 阅读](#releases-阅读)

切出 Code 不再绘制树与正文，但保留 Code 导航意图（分支/选中路径/展开目录）；切回时若当前授权仍有效则恢复，失效则先重新验证，绝不恢复旧授权。

## 仓库提交历史

正式 Shell 的仓库页从摘要条首项 **Commits** 打开页内提交历史。Commits 与 Releases、Contributors 共用标题、数量胶囊、正文与自适应宽度的摘要结构。数量和最新提交属于 Code 已选分支或仓库默认分支，整组可用时支持点按和 Enter 或 Space，确认当前 ref 无提交时整组省略。

页内提交历史采用与仓库阅读页一致的有界阅读列宽（`DETAIL_COLUMN_MAX_WIDTH`）与共享纵向滚动条（`scroll::Bar` / `scroll::Motion`，尾侧预留 `LIST_BAR_LANE` 通道），按自然日（UTC 日历日）将连续提交组织为分组卡片：

- **紧凑顶栏与分支上下文**：单行页头依次放置紧凑返回按钮（`Repository` / 详情页 `Commits`）、标题、已确认总数胶囊、带分支图标的截断分支标签（悬停显示完整分支名）以及缓存/刷新状态；窄窗下分支名自动省略，不挤坏返回与刷新动作。
- **自然日分组与跨页同日合组**：同一日期的提交共用一个日期标题（`Commits on <date>`）与圆角边框卡片，行间采用卡片内细分隔线；无日期提交归入 `Date unavailable`。后续页追加时若首条提交与前页末条同日，直接并入已有日期分组，不产生重复日期标题。
- **作者、次要信息与短 SHA 复制**：每行展示截断标题（长标题与混排中英文悬停显示完整主题）、多行正文提示 `···`、`Verified` 签名徽章、作者头像（正式 Shell 复用 `sync_repository_avatars` 解码，机器人账号使用圆角方形，未关联 GitHub 账号或未就绪时显示着色首字母）、作者名、相对时间（悬停显示完整 UTC 时间）与合并提交标记。右侧等宽短 SHA 按钮支持鼠标点击、键盘聚焦 Enter/Space，以及列表选中态 `c` / `Ctrl+C` 复制完整 40 位 SHA，并提供临时成功反馈（图标切换为绿色对勾，不引起行宽抖动）且不误打开详情。
- **滚底自动续读与原位追加**：首次打开历史读取所选 ref（仓库数字 ID、每页最多 30 条），后续页固定以首屏首条提交 SHA 作为 `CommitQuery::Anchored` 起点，避免上游新推送导致行漂移。滚动（真实滚轮、滚动条拖动或键盘 `Down`/`PageDown`/`End`）接近尾部时自动续读下一页，并通过 `ListState::splice` 原位追加，保持当前阅读位置不跳回页首；在途单请求门控防止重复触底或连按重入。无 Previous / Next 翻页条或额外的 Load more 按钮。续页失败或离线缺页时保留已加载内容、停止自动重试，并在底部提供单次可操作的 `Retry` 或离线提示。只有完整的空首屏或明确报告空仓库的 409 显示 `No commits`。 [GitHub List commits](https://docs.github.com/en/rest/commits/commits#list-commits)
- **提交详情与返回定位**：点击行或在键盘选中态按 Enter/Space 打开页内详情，分卡片展示完整提交主题、作者头像与时间、等宽混排正文（CJK 走内置 `Githux UI`、`script_runs::styled_code`）、完整 40 位 SHA 与复制按钮、可跳转到已加载父提交（或复制未加载父提交 SHA）的父提交标签，以及 `Open on GitHub`。`Back to commits` 恢复列表原滚动位置与键盘焦点，`Back to repository` 恢复原仓库 Tab 和 Code 阅读位置。
- **摘要、刷新、缓存与授权隔离**：摘要仍通过独立 `per_page=1` 读取最新提交与经验证的精确总数；缓存与历史分页各用独立键并兼容旧版快照反序列化。Shell 的 Refresh 在保留当前内容的同时重读首屏，首屏未变化时保留已加载续页与滚动位置，变化时更新列表；离开历史、切换 ref 或授权变化会取消在途请求。401 按账户凭据拒绝处理，明确拒绝清空历史，失败缓存失效限制在该请求表示。

开发预览通过联合 `repository` example：Normal 在 `main` 上提供跨 5 个自然日、含多作者/机器人/验证徽章/长中英混排标题与跨页同日合组的 33 条提交（两页），`Commits · page retry` 的第二页只失败一次，`Empty repository` 返回确认空仓库。 [首版接入记录](devlog/2026-12-01-repository-history.md) · [重设计交付记录](devlog/2026-12-02-commit-history-redesign.md)

## 仓库 Issues

Issues 默认选中 Open，单击 Closed 筛选关闭的问题。列表使用 GitHub GraphQL `Repository.issues`，按 `CREATED_AT` 降序，每次读取至多 30 条 Issue。`fullDatabaseId` 必须匹配当前已授权仓库。同页读取每行的 `stateReason`、作者、普通评论总数及至多三个标签与标签总数。行呈现和激活见[共享工作条目组件](global-work-items.md#共享工作条目组件)。 [仓库 GraphQL 类型](https://docs.github.com/en/graphql/reference/objects#repository)

- 首屏先读取当前连接页，显示 `totalCount` 报告的匹配数和[共享页码导航](global-work-items.md#共享页码导航)，随后在后台预取仍可达的邻页。确认范围时可从省略号菜单选择区间中的页。范围未知时，提供已访问页和真实 `pageInfo.endCursor` 确认的下一页。离线打开尾页后，后续每次读取确认的反向页码也会出现在导航中。[邻页预取](#邻页预取)
- 普通向前导航使用 `first` / `after`。跳到尾页使用 `last`，条数取总数除以 30 的余数（整除时取 30）。尾页和反向页使用服务端的 `startCursor`，经 `last: 30` / `before` 读取前一页。总页数可信时，显式选择远处页码会从最近能抵达目标的游标逐页读取，每次只有一个请求。途中保留当前行、选择和滚动位置。新目标取消旧跳转，暂时失败可从已验证的位置重试。跨页检查总数，变化时提示刷新。未知范围和离线快照只支持游标已证实的页与原有的一步相邻查找。 [GraphQL 分页](https://docs.github.com/en/graphql/guides/using-pagination-in-the-graphql-api)
- 首屏离线回放保留上一代 GraphQL 投影与旧 REST 快照的兼容性。已保存的连接页按首屏代次隔离，常规恢复按预算重放连续已读页。已保存的尾页及相邻页也可按其请求位置在用户选择时从磁盘回放。缓存缺页提示刷新，已显示行仍可阅读。
- 已显示的缓存前缀保留已画行及可用的页码。在线验证进行时，页头只显示紧凑加载图标。验证停止后，服务端或回放确实限制可用页时才在页头显示覆盖提示。

快照按账户分区、仓库数字 ID 和筛选隔离。离线恢复首屏和同代次已访问的连续页，最多 4 页（120 行）。此前保存的 REST 首批仍可离线回放。进入列表时缓存可先显示，已恢复的页码可直接选择，同时在线验证首屏。手动刷新或网络失败时保留当前页，缓存回退显示 `Cached`。明确的 SSO 拒绝（403 带 `X-GitHub-SSO` 或 `RepositoryError::SsoPartial`）使该仓库与筛选的已存首屏及其后续页不再可回放（包括没有首屏代次验证器的旧 REST 首批）；成功的 REST `partial-results` 响应（`IncompleteReason::SsoPartial`）仍是不完整页，可继续回放；普通 403/404、5xx、超时与断网保留已读页。凭据拒绝和 `no-store` 沿用缓存门禁。返回详情前的页码与滚动位置由仓库 Tab 保留。

条目复用共享工作条目行，显示标题、编号、状态和更新时间。方向键、Home/End 移动列表选择，Enter、标题或整行点击发出携带账户上下文、仓库和编号的 `PageAction::OpenIssue`。普通工作区切换保留仓库页实例，因此也保留筛选、翻页结果与滚动位置。正式 Shell 复核当前账户后用 `Route::Issue` 打开或复用对应详情标签。无 PAT 预览与组合验收步骤见[开发日志](devlog/2026-11-24-repo-issue-list.md)。

## 邻页预取

仓库 Issues / Pull requests 共用 `network::page_prefetch::PagePrefetch`。当前页就绪后从第一页预取后 3 页，从确认末页预取前 3 页，其余页预取前后各 2 页。已读或已预取的页直接复用。每次打开或显式换页建立一个有界窗口，同一列表一次执行一个预取请求。页响应可以提供窗口内下一次读取所需的游标。REST 使用已验证的 Last 或连续 Next，GraphQL 使用游标。请求经过各自现有身份、链接和读取上限校验。

后台回复的内存容量独立于已访问的页。用户选择对应页后才发布其行和状态，选中仍在途的页会接管同一请求并显示加载反馈。仓库 Pull requests 按实际请求发出的顺序采纳范围与各页 Next，空页可撤销旧范围，已验证的 Next 仍可用于翻页。普通后台失败结束该窗口，保留可见页和原有状态。显式选择失败过的页会重新读取。筛选、刷新、账户、仓库或 PR 身份变化废弃旧预取；离开列表取消预取任务。同代次的已授权快照仍可先显示，离线恢复继续遵循现有缓存预算。

## 正式 Shell 接入（2026-10-29）

`app::pages::repository_page` 已把 `RepositoryPage` 挂到正式 workspace 的仓库路由：同一账户 `AccountService`/`BackgroundExecutor`、真实会话、既有 overview/Code/README/分支/底条均保留。普通标签切换调用新增 `suspend`，只结束滚动/阅读器手势并保留已验证内容；关闭只释放该页 host；账户或授权变化保留分支/路径/展开的导航意图，丢弃内容/固定提交/上下文后由新会话重读。Star/Fork 没有写回调，不宣称成功；contributor 动作由 host 复核后进入统一导航，摘要版本由仓库页打开。接入与验证边界见 [Shell 页面接入](shell-page-integration.md)。

## 紧凑状态呈现（2026-10-29 第二轮反馈）

文件树目录行的 loading 改用 Ely spinner（tooltip 给出目录名）；目录失败与 root/branch 失败合并为一个黄色 warning 标记，tooltip 保留原因，可重试时同一标记的鼠标/Enter/Space 只发起该资源的一次重试，恢复后标记消失。树截断/不完整和 capped 改用 warning 图标 + tooltip，不再让长句占满行。真空目录 `empty`、README 缺失/不确定、错误详情面板和 Partial 仍保留文字，因为这些是数据/操作语义而非可折叠的紧凑失败。

Releases/Contributors 的紧凑条也使用同一 warning/loading 呈现；latest 的确认空值是中性圆点，不是 warning。开发 fixture 新增 ReleasesFailure（只失败一次，可重试恢复），与既有一轮失败场景一致，只存在于 example/test 装配。

## 构造与生命周期（正式接入契约）

主机只注入已存在的能力：`Arc<AccountService>`、`Arc<BackgroundExecutor>` 与一个 `RepositoryLocator`。构造后页面默认**未激活**：

```rust
let services = RepositoryPageServices::new(accounts.clone(), executor.clone());
let page = cx.new(|cx| {
    let mut page = RepositoryPage::new(services, locator, saved_navigation, window, cx);
    page.activate(cx);            // 每次都用全新 session，重新固定授权
    page.on_action(Rc::new(|action, _window, cx| match action {
        PageAction::OpenExternal(url) => cx.open_url(&url),
        PageAction::LinkNotFollowed { .. } => {} // 页面已保证不跨库/跨 commit
    }));
    page
});
```

| 方法 | 语义 |
| --- | --- |
| `activate(cx)` | 新建 `RepositorySession`、推进请求代次、清空旧数据、按保存的导航重新解析分支到固定 commit 并读取 |
| `deactivate(cx)` | 取消在途工作、结束阅读器手势、推进代次；只保留导航意图 |
| `rebind(services, cx)` | 换能力（例如主机恢复了另一个账户）；清空旧授权下的数据，用新 session 重读同一导航意图；**从不复活旧 `RepositorySession`** |
| `navigation()` | 可保存的导航意图：分支名、选中路径、展开目录集合。不含 commit、仓库 id、服务实例或授权 |
| `select_branch(name, cx)` | 切换分支并重新解析固定快照，立即丢弃旧树/内容 |
| `select_tab(tab, cx)` | 切换页内 Tabs；离开 Code 结束阅读器手势，回到 Code 复核授权 |
| `toggle_directory(path, cx)` | 展开/折叠目录；首次展开才发一次 tree 请求，不递归下载整个仓库 |
| `select_file(path, cx)` / `show_readme(cx)` | 切换阅读目标 |
| `retry_branches(cx)` / `retry(cx)` / `retry_directory(path, cx)` / `retry_reader(cx)` / `retry_readme(cx)` | 各自只重试对应资源的单次有界操作 |

## 导航与选中

选中由**当前阅读目标的稳定完整路径**决定（`current_path()`），不是父目录内 index，所以跨目录、跨分支都不会错选。README 的路径来自 `ReadmeDiscovery` 的 descriptor（可能在根、`docs/` 或 `.github/`），不使用伪“README”文件行，也不猜根目录。

阅读器头部显示当前仓库相对路径；“Back to README”入口只在**存在可用 README 且当前显示的是别的文件**时出现——已经显示 README 时不重复，无 README 时不提供假入口。

文件树是清晰的行式导航：每行填满视口宽度、统一行高与左右边距；hover/选中背景覆盖整行（选中的是整行，不是文字胶囊）；键盘焦点用单独的中性描边，与 hover、选中可区分。目录有独立 chevron 槽位、目录图标与名称，文件在 chevron 槽位留空以对齐；缩进随层级统一，目录优先、同级稳定排序。单击目录行或其 chevron 都只切换一次展开状态，且不清空右侧已打开的文件；单击普通文件行打开该文件。长名称单行截断并提供完整路径 tooltip。

加载中、空目录、失败目录分别可辨：目录行自身显示 `loading…` / `empty` / `Failed`（悬停查看原因），失败行内提供**该目录的**有界 Retry，其他目录与当前正文继续可用。截断或不完整子目录显示 `Incomplete`，即使没有保留任何条目也不标成 empty。根目录失败有独立的 `Retry files`，从当前 snapshot 派生根 handle，保留已成功的 README 和资料。

树可键盘聚焦：上下移动可见行、左右展开/折叠或回到父节点、Home/End 到首末行、Enter 打开文件或切换目录，移动行时经列表自身滚动目标滚入视口。只有无修饰的导航键被消费，带修饰键的事件留给平台、输入法与阅读器文本选择。

## 代次与发布

一次浏览代次持有“一个已验证 session + 页面代次 + 分支请求身份 + 分支/commit/资源身份”。分支名本身不足以区分 A→B→A 的两次同名解析，因此每次 `begin_branch` 推进单调 `branch_request`，旧身份的 Revision 及其树/正文结果不论成功或失败都被丢弃。同一路径的多次打开还各有单调 `selection_request`，A→B→A 与同文件重复点击不会让旧正文成功/错误覆盖新结果。发布前直接复核服务 context；链接回调延后执行并携带页面、分支和选中代次，避免回调重入 reader 或使用失效链接。`activate` 在获取 session **之前**清空一切授权绑定状态，所以获取失败时不会残留上一个账户的内容。所有慢操作在既有 `BackgroundExecutor` 的 Tokio runtime 上执行，结果经受锁队列回 GPUI，在 UI 线程排出。每条结果在应用前都核对：页面代次、捕获的 `RepositoryReadContext`、分支名、固定 commit，以及阅读目标身份；过期（切账户、替换 PAT、移除账户、A→B→A、切分支、关闭/隐藏）一律丢弃，成功与错误同等对待。失活时调用 `ReaderView::cancel_interactions`（main 新增的公开接口）结束阅读器手势，不改 reader 实现。

## 文件树加载

`navigation::TreeModel` 惰性保存已加载目录：只有用户展开的目录才发一次 `GET /git/trees/{sha}`；`SnapshotDirectory` 始终携带仓库、commit、tree 与相对路径，展开子树从不使用分支名，也从不带 `recursive`。可见行由展开集合展平，目录优先、名字稳定排序；`MAX_TREE_ROWS`（20,000）与 `MAX_TREE_DEPTH`（64）是有界防护，超过时页面明确说明“树被截断”。树视图用真实 `uniform_list` 虚拟化，只构建可见行；滚动与条走共享 `ui::scroll`（`Motion` + `Bars` + `Bar`），阅读器滚动仍归 reader 自身，不引入第二套 scrollbar。

## 错误分层

失败只表达一个资源，由页面决定它作用于哪一层：

| 层级 | 结果 |
| --- | --- |
| 仓库详情 / 分支列表 / revision | 无可用快照时页面级失败；同账户/仓库/ref 刷新失败时保留仍有授权的历史内容，以紧凑 warning 提供刷新重试，不与“空目录”混淆 |
| 目录 | 该行内表达 + 该目录的 Retry；其余目录与正文继续可用 |
| blob / 文件正文 | 只替换阅读区；仓库资料、分支、树与其他内容保留 |
| README 发现 | `No README`（完整空树证明）/ `README not confirmed`（404 不确定）/ 发现失败，各有独立状态与重试 |

分支枚举失败不会覆盖保存的非默认分支；优先解析保存 ref，并提供 Retry branches 单独恢复列表。文件失败在无关目录加载完成后保持终态，直到显式 Retry 或重新选择。

404 只说“该资源不存在或当前账户无法访问”，不断言一定是权限问题。401/403/SSO/限流/超时/网络/解析/截断保持各自区别。所有重试都是用户点按的单次、针对一个资源的操作，不会重新登录、重载整页或互相重置；不存在自动重试循环。

已经显示中的文档不会因为无关目录加载完成而被重新请求：`resolve_selection` 在“正在显示同一路径”时直接保留，读者滚动与选区因此不会丢失。反过来，若选中的祖先目录在已加载的父目录中根本不存在（或该条目是文件），页面立即给出终态而不是无限 Loading，目录加载失败也会终止等待该目录的选中状态。

## Releases 阅读

首次打开 Releases 时可先阅读已授权的本地快照，在线读取完成后更新首屏。列表中的默认展开项来自当前仓库已验证的 GraphQL `latestRelease`。如果该版本未出现在已加载页，就按 ID 单独读取并置于历史列表上方。草稿、预发布和历史快照不触发默认展开或显示 Latest 徽章。迟到的结果不会移动焦点或覆盖用户已经作出的选择。

所有版本卡片——Latest、稳定旧版、预发布、草稿和分页追加项——都使用同样的整行标题头和左侧箭头就地展开/收起；Latest 只决定首次打开的默认项。悬停、按下和键盘焦点落在同一个完整头部（箭头、标题、元信息与可选的 Cached 标记），不会只给文本列画一块内嵌的局部背景。展开状态按版本 ID 保存，刷新、续页和详情往返都不丢弃；附件展开状态同样按版本保留。标题是头部内独立的详情链接，附件、复制摘要等交互子控件也都只执行自己的动作，不连带折叠卡片。

点击标题或概览版本可在同一仓库页阅读详情，复用已有正文和附件。Back to Releases 的箭头和标签在返回行内垂直居中，返回时恢复列表滚动锚点与展开状态。从列表标题进入时，列表入口把焦点还给实际触发的标题链接（而不是外层展开控件）；从概览进入、来源条目消失，或同一版本已打开后再次从概览进入时，返回焦点落到 Releases 标签。同一版本的重开只更新返回目标，保留已显示的正文、展开状态与详情滚动。切换到 Code 再回来保留详情和滚动，仓库分支独立于 Releases。[设计规范](ui-design.md#84-releases-展开附件单位与本地展开收起) 要求按最近一次明确的入口归还焦点。

历史列表保持 GitHub 顺序，每页请求 10 条。共用滚动辅助函数在布局完成后检查可见视口，只有列表到达底部时才请求已验证的下一页。新页按版本 ID 去重追加，保留当前偏移。内容未填满视口时可继续补齐。续页失败保留已有行，Retry 单独重读该页。响应字节或已加载记录数达到上限时提示列表不完整。[统一滚动](scrolling.md)

正文复用原生 Markdown Reader 和共享滚动。相对正文链接以已发布的 tag 或草稿的 `target_commitish` 为基准。Assets 标明总条目数，默认显示前 10 个附件和所有已提供的源码包。展开与收起只切换已取得的附件，按版本保存状态。资源行随正文滚动。文件名和图标优先占用宽度，窄窗中元数据可换到下一行。可用的 digest 以项目捆绑的代码字体 Google Sans Code 显示短预览（仍保留省略、完整值 tooltip 与复制入口）。下载次数、文件大小和相对上传日期按提供的字段显示。大小以 1024 为进位，使用 B、KB、MB、GB 等紧凑标签。旧快照缺失这些可选字段时仍保留文件名和可用链接。附件及 GitHub 提供的源码 ZIP / tar.gz 经仓库和 HTTPS 地址校验后交给浏览器打开。正文图片读取和发布管理延后。

确认空列表、分页不全、SSO／权限拒绝、请求错误和离线无缓存各自呈现。缓存首屏、刷新进行中和刷新成功后都不显示 Cached；只有当前刷新确认失败、仍显示已取得的值时才显示 Cached 和对应的局部 Retry。仓库级权限拒绝（含 SSO）会立即清除并封锁 Releases 内容；用户开始重试只允许一次前台在线读取，在当前离线/旧缓存或预览不能先于网络重新确认权限显示，成功后才同时恢复访问与内容。仓库摘要 503 等失败回退到暖快照（`revalidation_failed`）时，Releases 的离线列表或按 ID 详情仍显示 Cached，并各自提供局部 Retry；该重试隐藏旧标记、走在线父刷新并重新读取对应列表/详情，成功后标记保持隐藏。仓库刷新返回显式错误时同样使用这条父级路径，并保留错误标题；成功的子读取不能掩盖仍存在的父级错误。若失败发生在 Code 上、Releases 尚未请求，首次进入时即使列表读取成功，也只按仓库摘要自身的失败结果给出一个局部 Retry，不把这份实时列表标成 Cached；Code 自己的分支选择错误（如空分支列表）不进入这条 Re​leases 反馈。进行中的首屏、详情或续页读取显示紧凑加载图标并保留已显示内容；列表达到服务端上限等终态只说明具体限制，不复述“Partial result”字样。离线时可继续读取同一首屏代次中已经保存的页，缺页时保留已显示行并提示。仓库刷新重新验证首屏和独立摘要，之后按新首屏续页。按 ID 读取的 Latest 详情也会重新验证，失败时保留已显示详情并保留读者已选的展开状态。取消、关闭、仓库身份改变或账户授权失效后，旧响应无法发布。缓存按账户和仓库隔离并沿用完整／部分记录策略。[发布元数据读取](repository-extras-service.md) · [缓存策略](cache-strategy.md)

## 开发预览与 fixture

`src/bin_support/repository_fixture.rs` 是**预览与测试共用的唯一 fixture**，只经开发装配引用，不进入产品：

- 按 method、URL path/query、分支/commit/tree/blob 身份应答，同一资源可反复读取，**与点击顺序、并发完成次序无关**，不是一次性队列。
- Normal 场景含两条真正不同的分支（不同 commit、不同根 tree、不同 README 与 `src`），根 `README.md`、`docs/guide.md`、`docs/guides/nested/deep-note.md`、`src/main.rs`、`assets/`（二进制、空文件、超大文件）、symlink 与 submodule 行；所有展示的普通目录/文件都可操作。
- fixture 不建模的请求返回 `599` 并打印开发侧诊断，明确要求补 fixture，**不伪装成 GitHub 权限错误**。
- 只有明确场景才产生失败：`EmptyRepository`（409）、`ReadmeUncertain`（404 不确定）、`NoReadme`（完整空树）、`DirectoryFailure`/`FileFailure`（只失败一次，单次 Retry 可恢复）、`NoBranches`（完整空分支列表）、`TruncatedTree`（`truncated: true` + 未知类型）、`LongTree`（400 行）、`Delayed`（每次读取延迟 250ms）、`ReadmeInDocs`（首选 README 在 docs/README.md）、`RootFailure`（根目录失败一次，Retry files 恢复）。

`cargo run --example repository` 在页面**之外**提供紧凑的场景下拉框、Reset 与 action 输出；这些脚手架不属于产品页面、不出现在 release binary。临时账户目录与合成凭据同样只存在于预览/测试。

## 页内 Tabs 与分支选择器（2026-11-30）

页内 Tabs 不再由仓库页自行拼装，也与 PR 详情页共用同一个控件 [`ui::content_tabs`](../src/ui/content_tabs.rs)：一行 tab（icon + label + 可选计数 pill）、一个共享动效下划线（[`ui::tab_underline`](../src/ui/tab_underline.rs)）落在选中 tab 自己的底边，以及一条 1px 基线。仓库页与 PR Conversation / Files changed 因此不再是两个形似的实现。调用方仍各自持有数据、选中状态与点击语义；共享模块只管呈现与键盘行为。

- **分支选择器是 Tabs 的尾部配件，不是独立一行。** 之前 Code 内容上方有一整行只放选择器（标签条与 Files 表头之间），现已删除：`Code` 被选中且已解析出分支时，选择器作为 `Strip.accessory` 固定在 tab 行右端，浏览区（文件树/阅读器表头）直接从标签条基线开始。`Issues`/`Pull requests`/`Releases`/`Settings` 不含选择器，只返回目录意图的分支已消失时也不画。
- **选择器本体停在页头的尾部留白上，不是留出一个空槽位。** Ely `Select` 的触发框没有自身宽度，所以在固定 220/132 宽的 `flex_col` + `items_start` 里只有文字那么宽，剩下的槽位一直空到右侧：截图 7 中绘制的 `main` 按钮距离页面右边缘还有两百多像素，而旧测试只量了那层空槽位。现在槽位是块盒（内容宽度，`max_w` 为上限）且触发框填满它，所以实际可点按钮的右边缘与仓库页头 `px_5`（20px）的侧留白对齐，与 Star/Fork/Refresh 同一列；分支名长短只改变按钮宽度上限内的测量值，不移动右边缘。
- **尾随顺序是“标记在前、选择器最后”。** 缓存/不完整标记排在选择器左侧，因此选择器永远是配件行最后一个子元素，失败状态下右边缘也不跳动。
- **窄窗退化是收缩，不是换行。** 页面用自身实测宽度（`canvas` 报告 `RepositoryPage.width`，此前一帧用窗口宽度）判断：低于 `NARROW_SECTION_TABS = 760` 时选择器宽度上限为 132（否则 220），超过上限的分支名在按钮内省略，tab 视口始终可收缩（标签以省略号结束），因此 tab 行永远单行，下划线不会落到两行之间。选择器仍完整可点、可键盘展开，tooltip 给出完整分支名。
- **分支列表不完整与缓存回退改为紧凑标记。** 原先它们会在选择器下方各占一行文字，把选择器撑高、把下划线推离标签条边框。现在两者都收进配件行：不完整用 warning 图标 + `aria_label`/tooltip 的完整句子（`repository-branches-incomplete`），保留的缓存分支列表用 `compact_status::cached`（`repository-branches-cached`）。加载中与枚举失败仍使用同一槽位（`repository-branches-loading`、`repository-branch-fallback` + 单次 `repository-retry-branches`），因此一次失败不会凭空增加一行。
- **交互契约不变**：选择分支仍经 `select_branch`（丢弃旧树/正文并重新解析固定快照），重试仍只重试分支枚举，切走再切回 Code 仍复核授权；渲染期不发请求。

## 验证

页面测试（`tests/repository.rs` → `src/ui/repository/tests.rs`）与预览使用同一 fixture，覆盖：正常首屏（摘要、Code Tab、真实 README、真实路径单一选中、无伪文件行）、两层嵌套目录展开/收起/再展开与只请求一次、同文件重复打开 3 次、README→源码→README、分支真实差异与切回、目录行与 chevron 单次切换且不清空正文、键盘导航不吞修改键、README 相对链接跟随与外部链接只报告、页内 Tab 切换清空/恢复 Code、目录失败/文件失败的作用域与单次重试、无 README / 不确定 / 409 / 空分支列表 / 截断树 / 长树、场景重置后恢复正常浏览、Back to README 的显示条件、慢旧请求不覆盖新选择、授权变化与 A→B→A、失活、rebind、两页独立。

分支选择器的几何不再量槽位：`header_tests` 用 Ely 自己注册的 `field-root` debug selector 读取**实际绘制**的触发框，并断言它等于 `repository-branch` 槽位（即按钮填满槽位）、右边缘与页头 `repository-refresh-all` 相同的内缩、短名（`main`）落在上限之内、长名在上限处省略且右边缘不动；同一组还验证配件行仍是单行、band 落在标签条边框、切到 Issues/Pull requests 时选择器消失。点击/键盘用例在触发框右边缘内侧 6px 处按下，断言共享浮层 `option-list` 出现、随后 `down enter` 真正切到 `feature/docs-polish`；在标签条自己的尾部留白（按钮之外）按下则不出现浮层也不改变分支。


## 2026-10-28 四项布局修订与只读计数

> 本节描述当轮的 Code 工具栏布局，其中“选择器独占 Code 内容工具栏一行”已被上文[页内 Tabs 与分支选择器（2026-11-30）](#页内-tabs-与分支选择器2026-11-30)取代；其余结论（单行 Tabs、下划线落点、计数来源）仍有效。

branch_picker 唯一实例当时位于 **Code 内容自己的工具栏**（页内 Tabs 下方、文件树/阅读器上方），只有 Code 是分支作用域内容，Issues/Pull requests/Releases/Settings 不画选择器；长值截断并可悬停查看完整分支。页内 Tabs 不再承载选择器，保持单行：窄窗时标签以省略号收缩而不是换行，共享动效下划线始终落在选中标签自己的底边（即 Tabs 条的下边框），不会出现在两行标签之间。顶部原位置为 Star/Fork 两个无数字按钮，使用 Ely icon/按钮 token；不增加 Watch 或写接口。`PageAction::StarRequested/ForkRequested { binding }` 仅是宿主动作请求，发布前核对当前完整授权/仓库 binding；无宿主回调时禁用，有回调时每次鼠标/Enter/Space 一次事件。example 输出明确标明 host entry only/no mutation；不改 Starred 状态。

Issues/Pull requests 的数字来自新增 `PageReadSession::repository_counts`，复用既有 bounded GraphQL query POST / captured RepositorySession.read 授权管线，单次64KiB上限。固定 query 读取 `repository(owner,name){databaseId issues(states:OPEN){totalCount} pullRequests(states:OPEN){totalCount}}`，不枚举列表、不用 Search，也不使用 REST `open_issues_count` 合计推算。databaseId 必须与 canonical RepositoryIdentity.id 相同；GraphQL errors 按 path 失效受影响字段，身份错误/未知 error path 不发布任一数值。typed CountsError 保留 GraphQL/transport 分类；成功0画0，loading/unknown/error 隐藏对应badge，无常驻错误文字。计数使用仓库级取消/请求代次，不受分支切换影响，切账户/授权失效/释放后清空，render不请求。

Languages 顶部组完全移除。底条由同一个 overview 的 languages state 渲染，页面body之后 flex_none 4px，不滚随README、不盖正文/scrollbar，切页内tab仍贴底。每个实际语言单独比例色块，不合并Other、不强制最小宽度，颜色名称稳定；checked u64总和与total匹配才画，零/错误/未知时无条无文本。hover使用Ely Tooltip显示完整语言名+比例，窗口边缘由GPUI原生tooltip fitting向上布局；小于0.5%显示<1%。

官方核验：GitHub GraphQL Repository/IssueConnection/PullRequestConnection 文档与 github-ospo `open-source-health-metrics.md` 独立 OPEN issue/PR count 示例（本轮无认证只读抓取），不代表真实PAT业务联调。新增测试特意令REST合计4但query为issue3/pr1；部分错误保留issue并隐藏PR、0/未知、身份错误、陈旧计数、切分支不重复query、Star/Fork无mutation及旧binding拒绝，底条tooltip在560px窗口内向上且离开消失。


## 2026-10-28 胶囊 Badge、Latest 与紧凑行距修订

仓库/overview 统一使用小型公共 `ui::badge::Badge`：`new(label)` 默认 Filled Pill，`tone(Tone)` 用 Ely 公开语义 palette，`outline()` 为描边 Pill。文字与字符串计数原样保留，0不自行隐藏、不截断99+；静态标签没有焦点、按钮或click handler，点击计数仍属于父tab。高度/字号取Ely ControlSize::Sm和TextSize::Xs，完整圆弧、最小宽度不小于高度、横向padding与居中排版避免单数字狭长。只迁移本轮仓库visibility/Archived/Fork、Issues/PR及Release数量/Latest，其余页面不改。

组件仅窄改编锁定Ely普通Badge渲染（revision `30c66fe1d5d23db769a6c834b771d054d7f288cf`，`crates/ely-core/src/data_display/badge.rs`），完整MIT版权/许可保留于 `src/ui/badge.rs` 模块头。未使用私有Tone::colors、未升级/vendor/改Cargo缓存、未复制Tag/CountBadge动画系统。正式ui与两个开发装配都挂接同一文件；挂接公共primitive不表示正式Shell已挂载仓库页。

Releases版本前为Ely Tag图标，链接后为Success Outline `Latest`。仅可信latest结果存在才显示：独立latest优先，未提供才取ReleasesData.latest；Loading/404/error/空值/旧binding不显示，draft/prerelease事实保留且不冒充稳定Latest。完整list观察数量在Releases标题旁以同一Neutral Filled胶囊显示，Partial/未知隐藏数量，真实完整0保留。Releases与Contributors取消flex-grow，从左按自然内容宽度紧随，组间约32px，长tag有界省略/完整tooltip，窄窗可换行。

五个页内tab均为Ely icon + label + 可用count pill：Code/CircleDot/GitPullRequest/Tag/Settings；父tab仍负责整片点击，下划线改由共享 `src/ui/tab_underline.rs` 按选中 tab 的实测边界绘制（移动与宽度插值、reduced motion 立即落位、布局变化与滚动直接采纳）；标签文字改用同一模块的 `TabUnderline::label`，布局宽度恒为选中字重宽度，选中/取消选中不再改变任何 tab 的 `origin.x`/`size.width`。详见 [Settings 的共享下划线](settings.md#共享的活动-tab-下划线)。文件树实际滚动viewport外留7px四边空隙，行填满扣除inset的宽度；uniform_list、wheel和共享Bar仍在同一个内视口上，未修改row-height、scroll handle/reveal或公共scroll。

统一开发预览的Light/Dark按钮仅在example工具栏，产品无主题debug开关。测试覆盖latest状态成功/404/error/恢复/旧binding/draft-prerelease、完整0与Partial数量、宽窗组不被推向半屏、点击badge切tab、长树Home/End首末行保持inset且完整可见，保留所有原计数/分支/reader/底条行为。


## README 滚动内留白与带数量动作按钮（2026-10-28）

右上Star/Fork改为单一复合按钮边框/hover/focus/hit target：Ely icon +文字+公共中性Filled Badge，直接读取有效RepositoryDetails.stars/forks（Normal128/9），真实0/大整数原样，失效/未知不伪0或残留旧数。没有嵌套button或游离badge，点击数量、文字、图标都经同一鼠标/Enter/Space处理路径，一次动作一次typed请求；无宿主handler禁用，stale binding拒绝，无写API/加一/假Starred。新数量要求覆盖先前无数字按钮约定。

Repository Markdown启用`MarkdownLayout::Repository`，根不保留固定上下空带，正文首尾0.75rem量级inset属于真实块测量内容，随文档滚动且计入wheel/thumb最大reach；左右各比原间距增加4px。源码/非文本状态和其他宿主默认不变。实现与GPUI padding/reach差异的原因见[reader布局契约](content-reader.md#repository-专用正文留白配置2026-10-28)。底部语言条不盖住内容inset；没有第二滚动容器或假AST条目。

统一场景新增README paragraph/list/code/table end，全部走现有真实服务fixture管线，供实际wheel/thumb到底检查。自动测试分别验证每种正文末块的内容bounds到viewport底边仍有留白，不以块自身边框或末条目存在冒充。


## 底部语言条与 island 圆角裁切（2026-10-29）

Languages 底条仍贴在页面根最后一个 `flex_none` 子元素的位置：4px 高、按真实比例分块、不合并 Other、hover tooltip 由 GPUI 原生拟合。**但 GPUI 0.3.10 的 `ContentMask` 只有矩形边界**，"rounded + overflow_hidden" 只把圆角画在元素自己的背景与边框 quad 上，不裁子元素。所以只有色条有真实数据并贴到底边时，它会在 island 底部两个圆角处以方形越过弧线。

修复位于 [`ui::island`](../src/ui/island.rs) 的 `RoundedClip`：它只包一个子元素、直接复用该子元素的 layout（不加 padding/尺寸/新布局盒），在子元素之后按 island 的**外**半径擦除四个 `radius × radius` 角方块中弧外的部分（用窗口背景色），再用同一半径重画 island 的 1px 边框。`Shell::island` 通过 `rounded_island(frame, outside, border)` 使用它。色条的比例、颜色、底部位置、hover/百分比 tooltip，以及文件树、README reader、滚动区域和 tab strip 的几何均未改动。

边界说明：这是绘制层补偿，不是真正的几何裁切——若将来升级到支持非矩形 mask 的 GPUI，应换成真实 mask 并删除角擦除。开发预览 `cargo run --example repository` 另有一个**仅预览**的 `Corner clip: on/off` 开关，用于在同一真实窗口对比修复前后；产品始终开启。原生对照与像素边界见 [开发日志](devlog/2026-10-29-repository-language-clip.md)。


## Cache-first 入口呈现（2026-11-11）

- `RepositoryPage::activate`（以及尚无已显示摘要时的 `refresh_repository`）除既有在线链外再启动一个 `Job::Snapshot`：用 `RepositoryCacheMode::OfflineOnly` 经 locator index 读完整快照（摘要 → 分支 → ref revision → 根树 → README discovery → 初始正文），作为**单个** `Body::Snapshot` 发布，header/tree/README 因此永远指向同一 fixed commit。
- 该消息带 `preliminary` 标记，只在页面仍为空（`details.is_none()`）时应用；摘要/分支/revision 保留 `Snapshot` provenance；缓存首帧和正常后台验证不显示 Cached 或配套失败刷新入口，固定对象沿用既有缓存语义。extras 以同一次快照读取，缓存未命中的 section 保持 Loading 而非报“未缓存”。
- 在线链在同一 generation 内继续：网络摘要证明可达后分支列表改用在线模式；若屏上 revision 仍是快照，则对最新 `default_branch`/保存意图重新执行 `branch_choice`——仍是同一分支时以原 `branch_request` 身份在线重解析该 ref，默认分支已迁移时才切换。**同一 commit 时保留已加载的 tree/README/reader（含滚动与选区）**。同一账户、数字仓库与 ref 解析到不同 commit 时，`refresh.rs` 先在后台准备新 commit 的根树、已展开目录、README 定位和当前文档，再由单个 `Body::Replacement` 一次发布；准备期间继续显示旧 fixed commit 和对应历史来源，失败保留仍有效的旧快照并显示紧凑刷新错误。新列表中无法解析的选中路径到达诚实的不可用终态，不静默切回 README。切换 ref（含默认分支迁移）、账户或数字仓库身份仍先清旧内容。
- 刷新取消尚未显示的正文、未完成目录或 TOP 分组后，上游失败会把没有当前请求负责的加载态收敛为局部可 Retry 终态；已显示的值和刷新后新发起的读取保留原状态。目录结算只处理固定快照内已知且尚缺数据的展开路径；缓存预读晚于摘要失败结束时，真实历史值仍可显示，MISS 则不再等待不存在的网络后继。旧成功/失败回复仍由页面、分组和选择请求代次拒绝，局部重试使用保留的 fixed snapshot/仓库绑定。
- 刷新期间切分支会取消摘要/枚举后继，并清理它们的加载标记；先前因 Refresh 取消、没有当前请求负责的 TOP Loading 转为局部可 Retry 终态，已有值与真实在途的分组读取保持不变。缓存预读在切分支后才以 MISS 结束时也按该中断原因结算；下一次仓库刷新会清除旧中断原因。
- Reader 动作在最终发布给宿主之前复核当前上下文与 displayed 授权票据；仓库授权失效但账户 epoch 未变时，也不等待下一帧才拒绝旧动作。
- 重新确认同一 commit 后，目录与正文的失败状态无论来自缓存还是在线读取，都允许这一轮刷新重试；成功显示的树/reader 保留。摘要尚未完成时不把失败终态改成无人负责的 Loading；摘要失败会释放分支 loading 标记，独立 Retry branches 仍可工作。
- 迟到的缓存消息不会覆盖在线结果（`preliminary && details.is_some()` 直接丢弃）。
- 保存的嵌套文件选择（如 `src/main.rs`）在快照中按 `RepositoryNavigation::ancestors` 逐级离线读取祖先目录，能解析时直接打开该文件；解析不到时保留 `Selection::File(path)` 交给在线链，而不是静默退回 README。
- 已知限制：快照还原根树、保存选择所需祖先目录与初始文档；其他从未展开的目录仍由在线链在后续读取补齐。
- 预览阶段的目录/文件读取是 `OfflineOnly`，未命中会留下可重试的“未缓存”错误；同 commit 在线复核成功后这些缓存阶段错误会被清除并重试。仍在途的缓存阶段读取同样会被作废：目录读取按“路径 + 读取模式”匹配回复，作废后的迟到结果被丢弃并按在线模式重新请求；正文读取作废时推进 `selection_request`，迟到回复身份不符被丢弃。该 generation 的修订一旦经网络验证，后续用户发起的目录/文件读取即走 `OnlinePreferred`，即使摘要或分支列表仍来自缓存。若在线尝试最终只拿到缓存数据（摘要与分支都回落），缺失的根树/README/正文改用离线路径补读，使每项资源到达确定状态而不是永久 Loading。

## 持久缓存与跨重启离线阅读（2026-11-03）

`RepositoryPageServices::new(accounts, executor)` 保持原有构造兼容，不新增数据库打开或凭据路径。`RepositoryPage::activate` 在捕获 `RepositorySession` 后通过 `RepoService::cache(session.context())` 获取当前账户的 `(CacheStore, CacheScope)` 绑定：

- **无缓存绑定**：继续使用原有在线 `RepositorySession` 与 `PageReadSession`，行为完全不变。
- **有缓存绑定**：构造 `CachedRepositorySession`（代码树/正文）与 `CachedPageReadSession`（overview/counts）：
  - `src/ui/repository/locator_index.rs` 在账户聚合分区（`repository = None, private = true`）记录已确认的 `locator -> RepositoryIdentity(numeric id)` 映射；首次访问或索引缺失时先由在线会话解析 canonical 数字 ID 再走持久缓存并写回索引，跨重启离线激活时无需发请求即可定位数字仓库键。该索引受同一 C1–C5 门禁保护，明确仓库撤权使账户聚合失效时一并清除。
  - 仓库摘要、分支列表与分支 ref 解析使用 `OnlinePreferred`，在线失败回退或断网时返回 `RepositoryCacheOrigin::Snapshot`；此时后续固定 commit 的根目录、子目录、README 发现和文件正文直接按 `OfflineOnly` 读取本地缓存，未缓存目录/文件诚实报告未缓存错误（不伪造空目录或空正文）。
  - **缓存提示按本次请求结果归属**：首帧磁盘缓存与正常后台验证静默，保留 `Snapshot`/`Historical`、验证时间和授权，不能伪装成 fresh。对应区域在本次请求失败后提供可用的分区 Retry，确有历史来源时显示 `Cached` 与相对同步时间。摘要提示在顶栏，分支枚举在 picker，ref/替换准备失败在 Code 区。Releases、Contributors 和 Languages 各自记录结果，成功兄弟区不继承失败。缓存成功完整空 Releases 按 #92 整组省略。正式 Shell 的标签栏提供常规 Refresh，独立 Repository 预览保留页内刷新。
  - 失败标记仅属当前请求/激活，不写磁盘；新请求开始时清除该区域旧提示，保留内容；成功更新后继续静默，再失败仍可重试。缓存晚于本次失败发布时能显示对应提示，前一账户/代次的迟到结果不能恢复它。`historical_verified_at_ms` 仍描述底层来源；可见提示使用对应区域的来源时间，不把成功区域的最近时间当成失败缓存年龄。
  - `extras.rs` 在有缓存绑定时通过 `CachedPageReadSession` 读取 Releases、Latest release、Contributors、Languages 与 OPEN Issue/PR 计数；当页面处于离线快照模式时直接走 `PageReadMode::Offline`，避免无谓的重复失败请求。历史快照仍映射为 `SectionState::Historical`；只有当前对应端点验证失败并保留旧值时才显示 Cached 与分组刷新，Languages 同样有局部入口。历史快照绝不挂 `Latest` 绿色认证徽章、不显示未验证的 release 总数；正常语言条 tooltip 不带 cached，失败保留值时才带。
  - **README 图片**：`RepositoryPage` 在构建 `ReaderView` 时通过 `RepositoryImageService::with_cache` 和 `ReaderView::set_image_provider` 注入图片服务，传入可信 `RepositoryDetails` 的数字仓库 ID 与 `visibility == RepoVisibility::Private`，复用固定 commit 的解析映射与原始图片字节缓存，外链继续走无凭据 `ReqwestExternalImages`（见 [README 图片](reader-images.md)）。
  - **授权与撤权（carried tokens）**：页面在每次后台读取**开始前**用 `CacheStore::authorization(scope, repository)` 取得一个 `CacheAuthorization` 令牌，令牌随该读取的回复一起回到页面（`Message.authorization` / extras 的 `Reply.authorization`、`CountsReply.authorization`）。`check_authorization`、`apply`、`extras.accepts` 与 `cache_allowed()` 只做 `CacheAuthorization::is_current()` 的原子 load（以及内存 session 校验），**不**在 render 或 30ms receiver 节拍里同步读取 `CacheStore`，也没有定时探测或节流窗口。`revoke_repository(scope, Some(id))` 立即翻转该仓库已发出的令牌，因此：撤权在**同一次 drain** 内就清空已展示的摘要、分支、revision、树、正文、图片 provider 与 overview；任何在撤权前完成、撤权后才被排空的旧回复都会被拒绝（`is_current()` 为假），无法把内容写回；撤权后再获授权只会签发新令牌，旧令牌永久失效。`activate`/`rebind` 会丢弃上一代代次持有的全部令牌（`displayed_authorizations`）；`refresh_repository` 保留仍在显示的资源与令牌，直到替换真正发布，避免刷新掩盖旧内容的撤权。页面按资源分槽保存令牌（摘要、分支、revision、内容；overview 在 `extras.rs` 内单独保存），任一槽失效即不再把整页视为可显示。PAT 替换隔离与凭据 401 拒绝走同一清空路径，跨重启不复活。
  - **手动 Refresh 的连续显示与旧响应隔离**：`refresh_repository` 先推进页面 `generation`、`branch_request` 与正文选择请求身份，取消旧工作并清空队列，再启动在线读取；同账户/仓库/ref 下继续显示原摘要、overview、树与 reader。刷新保留 reader 的实体、滚动与选区，同时重新绑定其链接回调到新请求身份；overview 绑定属于已显示数据，端点 request counters 单独淘汰旧读取。上一次加载的成功与失败都无法回填当前读取，新 commit 通过上述整包替换发布；显式切换账户、授权、路由/ref 继续走原有清空路径。
  - **历史计数不冒充最新**：当 OPEN Issue/PR 计数来自离线回退时，只记录 `counts_historical` 而非把旧数字画进 tab badge；页面没有该计数的 per-count provenance 标记，宁可隐藏也不与刚验证的数值同形呈现。
  - **离线 Star**：页面处于历史缓存快照时跳过初始 Star 状态请求并禁用 Star 按钮，点击不发请求、不乐观改数；在线 `Refresh` 恢复后再读取状态并允许权威写操作。Fork 保持禁用。

验证边界：`src/ui/repository/offline_tests.rs` 通过真实 `RepositoryPage` + `AccountService::open_with_cache` + 临时 `CacheStore` 覆盖在线预热→释放页面并重开服务→断网读取同一仓库/分支/根目录/已读子目录/README/源码/固定 commit 图片、未读目录 miss、手动 `Refresh` 恢复在线、`Refresh` 丢弃排队中的旧代次回复、换 PAT 隔离、历史计数隐藏与离线 Star 禁用。授权回归有两条确定性测试：`repository_revocation_clears_the_displayed_page_in_one_drain`（撤权后**单次** `drain` 即清空，不睡眠、不等待探测）与 `reply_captured_before_revocation_is_rejected_afterwards_and_never_revived`（撤权前完成的回复在撤权后应用必须被拒；随后重新授权不得复活旧令牌，只能签发新令牌），另有 `activation_resets_but_refresh_retains_displayed_authorizations` 覆盖激活清空令牌而刷新保留显示资源令牌。应用启动时由 `cache-runtime` 统一打开并注入应用级 `CacheStore`；本页面改动仍需真实 Shell 窗口人工验收（`pending`）。
