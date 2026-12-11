# 全局 Issues / Pull Requests

本模块实现 G1–G3 已确认的只读列表与独立预览。正式 Shell 挂载已由 shell-global-pages 集成任务完成（`app::pages::WorkItemsPage`），Home 的 `involves:` 查询不变。代码入口为 `domain::work_item`、`github::work_items`、`data::work_items`、`ui::global_work_items`。

## 查询与单页读取

`WorkItemSession` 从 `RepoService::work_item_session()` 捕获权威活动账户 login 和原有 `RepositoryReadContext`。UI 只能选择 `WorkItemKind::{Issue, PullRequest}`、`Relation::{Assigned, Created}`、`StateFilter::{Open, Closed, All}`。

| 选择 | 搜索限定符 |
| --- | --- |
| Issues | `is:issue` |
| Pull Requests | `is:pr` |
| Assigned（默认） | `assignee:<captured login>` |
| Created | `author:<captured login>` |
| Open（默认） | `is:open` |
| Closed | `is:closed`，PR 同时包括 merged 和未合并关闭 |
| All | 不加状态限定符 |

请求统一使用 `sort=updated&order=desc`，默认每页 30，单调用恰好请求一页。首次创建视图自动加载，筛选和刷新重读第一页。当前页就绪后预取邻页：第一页预取后续 3 页，`rel="last"` 已确认的末页预取前 3 页，中间页两侧至多各 2 页。显式翻页后重新规划窗口；就绪或在途的相同 cursor 直接复用，只有当前页尚无可复用结果时才显示加载。Previous 与页码可复用当前筛选下已读和已预取的页，滚动位置按页保存。可信 `rel="last"` 提供可直达范围，页 3 和末页可从首屏直接打开。绘制阶段没有网络请求。预取窗口与失败处理见[邻页预取](repository-browser.md#邻页预取)。

范围以最新一次完整回复为准，并用 `total_count`、cursor 页大小和 `rel="last"` 校验可达页。较新回复缩小范围时，被排除的已读页不再出现在页码和已读页选择器中，也不能打开；范围重新变大后，保留的行与滚动位置可再次打开而不重新请求。没有完整分页信息的 partial 回复（含 `ResultLimit` 之外的原因）只更新本页内容，不撤销已确认的范围，并只保留目标仍在该范围内的已验证 continuation link，不让被排除的旧页重新可选。完整但没有 `rel="last"` 的回复会撤掉过时的 Last，并按自身的 `total_count`/`per_page` 重设可直达范围；重读第一页后，只有仍有真实 cursor（已验证的 Next 链或活动的单页 cursor）或可复用行的页留在页码中。

Assigned 不包含仅 author、mention、commenter 或 review-requested 的条目。Created 使用 author；两者均不使用 Home 的 involves 语义。PR state 以 `pull_request.merged_at` 区分 Merged/Closed。非空时间表示 Merged，明确 null 表示 Closed，字段缺失或未知 state 单独表示 Unknown。Search 同页提供作者 `user.login`、标签名称与颜色、普通评论数 `comments`、草稿 `draft` 和 Issue `state_reason`。这些字段缺失时保持未知。

`WorkItemCursor` 携带完整查询、page、per_page 和 endpoint 身份；不能用于不同筛选或不同服务地址。Link 只提取下一页页码，要求同源、相同 endpoint、连续前进且不重复 page 参数；实际请求用捕获查询重建。所有 URL 判定沿用 `reqwest::Url` 和 `GitHubClient::url_is_trusted`。任何 payload URL 都不会自动发起请求。

## 账户隔离与状态

新 facade 直接调用 `RepositorySession::read`，复用唯一凭据 blocking load、auth epoch、selection generation、共享后台执行器/semaphore、取消及 await 后检查。没有复制凭据读取。`verify()` 与 context 仍须在 UI 发布成功和错误之前复查。

Search 的 401 是已确认的凭据拒绝：传输层在 body 被取消前记录 401，共享读取路径在把回复交给 UI 之前经既有 `credential_rejected` 记录并推进账户的 rejection generation，因此即使调用方丢弃或取消该回复，已读页与已预取页也不再发布。每行、每页在显示、打开和进入已读页前复查该代次；一次来自本列表或其他账户内读取的拒绝都会让两个全局列表撤下已读行、预取页和页码地址，而不是只清除预取。空闲列表也会自行复查（内存 tick），因此不需要等下一次点击或窗口重绘。`403`/SSO partial 属资源级拒绝：只停止本列表的投机预取并保留账户凭据，重新验证或更换 PAT 后由新 session 恢复。

后台 Search 速率预算按账户共享。服务器返回的 `Retry-After`（含 `429` 与限流 `403`）同时约束可见刷新/翻页和投机预取；只由限额头得出的低配额保留区只暂停投机预取，用户自己的刷新与翻页仍可请求。

`Controller` 将查询、cursor、请求 generation、模式（Replace/Append）及 session 保存在同一个 Request 中。切筛选/账户、取消、刷新抢占追加会推进 generation；旧成功与旧错误均拒绝。相同在途动作不会重复提交。筛选清空旧行；刷新保留旧快照直到成功；刷新或追加失败保留旧行及 typed error，重试恢复原失败模式。稳定 item id 用于跨页去重，number 只作为仓库内编号。

成功、无未取页、无 partial 且没有错误的零行结果显示 No results。空的 Assigned PR 列表提供 Show created pull requests 按钮，由用户主动切换，保留状态筛选。初载失败、取消、SSO/截断返回零行都不冒充空集合。`HomePartialReason` 复用共享完整性词汇；ResultLimit、IncompleteResults、SsoPartial 和分页异常保留在列表状态，页面用小图标及 tooltip 呈现。后续页错误保留 `WorkItemError` / `GitHubError` 原类型，不降为普通字符串或空页。

Search 最多可访问 1,000 个位置，默认最后一页至多返回 10 个位置。有可信计数时分页栏显示 API 报告的匹配数及 1,000 个位置的可访问上限，有 incomplete、SSO 或分页异常时隐藏不确定的总数。连续 Next 链接和 Last 链接分别验证。直达范围以 Last 证据、安全的搜索上限和完整性为准。范围未知时，保留已读页及有效 Next 链接确认的页码。updated 排序随服务端变化，去重不能保证无漏项。

## 共享页码导航

全局与仓库 Issues/PR 的四个列表共用 [`work_list_pager`](../src/ui/work_list_pager.rs)。控件宽度根据当前面板可见区域计算，窗口或分栏缩放时即时调整。有空间时显示全部可达页码，否则优先保留当前、首尾及邻页。空间再缩小时由当前页按钮打开页码选择器，能放下时同时提供上一页和下一页。省略号在其按钮处打开可滚动菜单。方向键与 Home/End 定位，Enter 或 Space 选中，Escape 或点击外部关闭。关闭回到触发按钮，选择回到当前页控件。

打开的菜单记住的是**高亮页号**而非行号。缩放使菜单区间重排时，按新区间重新定位同一页；该页若因此成为可见页码按钮，菜单关闭并把键盘焦点交给那个按钮，Enter 始终落在同一页。菜单面板仍持有键盘焦点，高亮行通过 GPUI 的 `aria_selected` 与 `aria_active_descendant` 向辅助技术报告，虚拟列表滚动后仍指向当前行。Escape 由菜单自身在绑定匹配前处理后停止传播，因此 Shell 的全局 Escape（取消 Tab 拖动）不会吞掉它，也不会让菜单留在打开状态。

PR Files changed 继续使用页作用域工具栏分页，共享页码控件的适配待后续集成。[Files changed](pr-files-changed.md)

有可信总页数时，菜单提供省略区间内的页码，由各列表的控制器使用其 REST 页号或 GraphQL 游标定位。未知总页数时，仅提供已读页及已确认的下一页。全局列表用页码栏反馈所选页的读取，在此期间禁用 Shell 的刷新按钮。首载和整表刷新由 Shell 工具栏显示加载图标，刷新时页码保持可见。仓库 Issues/PR 遵循同一“一次读取只出现一个进度标记”的归属：列表自己的前台读取由列表或页码栏显示，Shell 工具栏在该读取在途时禁用；由工具栏发起的整表刷新回到工具栏显示，列表头与页码栏同时保持安静。后台预取不属于前台读取，始终不显示进度。仓库 Issues 从远处游标定位时在筛选栏标记正在查找的页码，保留导航按钮以便更换目标。范围不全的警告放在筛选栏，分页摘要有足够空间时显示文字，较窄时可通过信息图标的提示查看。终态的范围限制与失败继续用紧凑提示及适用的 Retry 表达。

## 共享工作条目组件

Home Involved、全局 Issues/PR 和仓库 Issues/PR 使用 `src/ui/work_item_row.rs` 的 56px 行。两行文本沿用显式行高、8px 水平内边距和 3px 行距。首行显示与详情共用的状态图标、标题和至多三个 GitHub 色标签，超过上限显示 `+N`。列表和详情使用同一个 `work_item_visuals::render_label_chip`，共享字形、主题配色、描边、圆角、高度和 6 logical px 的水平内边距（`px(px(6.0))`，不随 rem 抖动）。列表在首行分配的宽度内截断长标签，详情允许多枚标签换行。颜色缺失或无效时使用主题的中性色。元数据从 `#number` 开始，仓库、状态、实际作者、普通评论数和相对时间紧邻排布。状态文字按列表选择：Home Involved、全局 Issues/PR 与仓库 Issues 在元数据里保留状态文字或类型 chip；仓库 Pull requests 只由行首彩色 glyph 和其无障碍名称表达 Open/Closed/Merged/Draft，元数据不重复状态文字，也不留空槽或额外 gap。已知 0 条评论会显示 0，未知数值省略。已合并 PR 优先显示有效的相对合并时间，否则使用有效的更新时间，精确时间位于 tooltip。草稿、完成、未计划、重复、关闭及合并使用各自的状态语义。

支持详情的行从整行响应 pointer，包括标题、图标、编号和其余留白。聚焦标题或列表所选行时，Enter 打开同一详情。仓库和作者链接仅占显示文字宽度，点击或聚焦后 Enter 只打开各自目标。Home 的 owner/name 保留两个链接，斜杠两侧无额外布局 gap。列表持有筛选、选择、滚动和 typed navigation。

### 状态来源与中性回退

| 位置 | 状态证据 |
| --- | --- |
| Home Involved | Search 适配器校验每行的 `state=open`，PR 使用同一响应的 `draft`。 |
| Feed | 合并贡献的事件分类已确认合并，卡片使用 Merged glyph。星标和仓库创建是各自的活动 glyph。 |
| 仓库 Issues | GraphQL 校验每行与 Open/Closed 筛选一致，`stateReason` 区分完成、未计划、重复。旧快照缺少关闭原因时，显示中性的 Closed glyph。 |
| 仓库 Pull requests | 仓库列表 REST 行的 `state`、`draft` 和 `merged_at` 区分 Open、Draft、Closed、Merged。 |
| 全局 Issues / PR | Search 的 `state`、`state_reason`、`draft` 和 `pull_request.merged_at`。缺少关闭原因或合并证据时使用中性色。 |
| Issue / PR 详情及工作区标签、命令面板 | Issue 详情的 `state` 与 `state_reason`，PR Conversation 的 `state` 与 `isDraft`。工作区标签、拖拽预览和命令面板复用已加载且仍授权的状态，等待详情时使用中性的类别 glyph。 |
| Notifications、侧栏入口、仓库分类 Tabs 和命令面板的页面入口 | 通知 subject 提供类型和目标标识。各导航入口代表分类。类别 glyph 保持中性。 |

已重新打开的 Issue 使用 Open 绿色。关闭原因缺失或未识别时保留 Closed 文案及中性色。状态 glyph 使用 [主题语义色](theme.md#信号代码与数据色)，在已加载数据上求值，绘制不触发逐条网络读取。

## Shell 接入契约

```rust,ignore
let page = cx.new(|cx| WorkItemsView::new(
    accounts.repo_service(), executor.clone(), WorkItemKind::Issue, window, cx,
))?;
page.update(cx, |view, _| view.on_repository(callback));
// 保留标签离开前台：set_active(false, cx)
// 重新进入：set_active(true, cx)
// 活动账户/授权变化：rebind(cx)，失败时同样清除旧行。
```

`RepositoryNavigation { context, repository }` 只由仓库名链接触发，含稳定 host + canonical owner/name；Search 不提供数字 repository id，因此不伪造 id。host 再验证 workspace incarnation、TabId 和 context 后打开应用内 Repository。链接自身再次检查捕获授权 context，旧账户链接不触发回调。

正式 Shell 宿主见 [`src/app/pages/work_items.rs`](../src/app/pages/work_items.rs)：构造前以 `work_item_session()` 预检，无账户/控制器不可用时显示 unavailable 占位；仓库和作者链接经 `RepoService::is_current` 复核后打开相应 Repository 或 Profile。两个列表的主行均使用 `WorkItemsView::on_open`，按当前列表的 `WorkItemKind` 落到对应详情路线：Issues → `Route::Issue { namespace, name, number }`，Pull Requests → `Route::PullRequest { namespace, name, number }`；仓库和编号取自被点击行，不取自标题文本，且同样先经 `RepoService::is_current` 复核再交给 Shell（打开或复用该路线已有标签）。未接线 `on_open` 的预览、或 payload 的 kind 与当前列表不符的行，标题保持无链接的纯文本语义，不会打开另一类资源的路线。

相对时间解析复用 `src/ui/relative_time.rs`。页面可见且有行时，本地时钟每 30 秒更新一次。窗口失活、隐藏、切离前台或视图释放时停止计时。

列表 Up/Down/Home/End 改变选择并 reveal，Enter 打开当前所选条目。滚动使用有界 GPUI ListState、共享 Bars/Motion 和 FocusHandle。切到新页从顶部开始，返回已读页还原该页的滚动位置，详情返回保留当前页。失活或窗口 activation 变化时清理滚动动画和拖动。

## 开发预览与验证边界

运行 `node scripts/verify.mjs -- cargo build --locked --example global_work_items` 后打开 `target/debug/examples/global_work_items.exe`。预览真实使用 AccountService → WorkItemSession → Search adapter → Controller → 真实行，只有 transport、临时账户目录及合成 PAT 是 fixture。页面上方开发工具条切 Issues/PR 和场景，产品本身仅有两个筛选。fixture 按请求身份应答，重复刷新、切换及重试不耗尽响应队列；未建模请求为 599 开发错误。

场景包括 Mixed（多页且跨页重复 id）、Initial failure（一次 503 后重试成功）、Append failure（第二页一次失败）、Empty、Partial（incomplete + SSO）、Long（超过 1,000）、Delayed（Assigned 延迟，Created 快速；快速切筛选验证旧响应丢弃）。PR Closed/All 展示 merged 和 unmerged。预览回调只显示仓库目标，不需要另一页面实现。

测试源码在适配器/data 模块和共享的 `src/ui/global_work_items/tests.rs` 中。正式 Shell 已挂载该视图，因此无需新增复制整套应用的 tests target，视图测试直接随主应用 `cargo test --locked --bins --tests` 运行：`node scripts/verify.mjs -- cargo test --locked --bins --tests global_work_items` 即执行挂载列表的行为用例，`work_items` 过滤同时覆盖 `data::work_items` 的预算/拒绝用例。`cargo test --locked --example global_work_items` 只是同一模块的独立预览入口，单独立前不改变上述主应用路径；当前预览编译需要 `crate::platform` 模块，并非本任务引入。原生输入、真人手感和正式 Shell 接线仍不能由 GPUI 测试或 fixture 推导。最终命令、原生证据和验收边界见本任务开发日志。

## 官方来源与公开响应核验

2026-11-01 读取 [Search 官方文档](https://docs.github.com/en/rest/search/search?apiVersion=2022-11-28) 与 [搜索限定符](https://docs.github.com/en/search-github/searching-on-github/searching-issues-and-pull-requests)，核对 1,000 上限、incomplete_results 与 merged_at schema。另以无凭据 GET `/search/issues?q=repo:rust-lang/rust is:pr is:closed&sort=updated&order=desc&per_page=2` 核对公开代表响应：state=closed，pull_request.merged_at 非空，repository_url 为 `/repos/rust-lang/rust`。没有读取私人内容或真实 PAT；此公开样本不替代确定性 mock 测试，也不证明 Assigned 私有权限/SSO 实网验证完成。
