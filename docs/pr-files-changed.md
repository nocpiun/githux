# PR Files changed

## 独立组件

`src/github/pr_files` 读取 `GET /repos/{owner}/{repo}/pulls/{pull_number}/files`。使用现有 GitHub 客户端、资源定位器及错误分类。每页 30 个文件，单次响应上限为 8 MiB。响应 `Link` 只提供下一页信号。校验 API 源、端点形状、PR 编号和相邻页码后，始终以原 PR 的仓库/编号重建请求。到达 3,000 项时显示 GitHub 文件上限提示，即使响应已省略 `next`。工具栏左侧放置文件树显隐切换，右侧显示文件区间。多页 PR 使用[共享页码导航](global-work-items.md#共享页码导航)，可以直达已确认的页码，包含已观察的续页；较新的末页或空页回复会收紧可选范围，即使当前页的旧回复仍带 Next，指向已不存在的页也不会重新出现；若已显示的页位于确认终点之后，它只作为已访问页保留，Previous 直接回到确认范围内，空回复不会替换当前可读补丁。成功刷新第一页会以新回复重建范围（之前只有一页的 PR 增长后重新出现后续页），请求进行中或失败则保留旧范围。访问拒绝把列表重置到第一页后，Retry 读到非空的末页回复会重新确认到该页为止的连续范围，中间页不会因为早先的重置而缺失。单击当前页码只取焦点，不取消在途的展开读取。单页 PR 只显示紧凑文件数。首次加载时工具栏显示加载图标，翻页时在页码位置显示图标，后台预取与显式刷新不在页码处重复绘制；显式刷新由 Shell 刷新控件显示进度，期间页码控件保持不可用。后台回复自己改变可选范围时同样即时重绘，不依赖额外点击。读取失败保留当前页，错误与重试条独立显示在工具栏下方。离开 `no-store` 页时释放其补丁，重新打开 Files changed 时按原页码重读。分页反映每次独立读取时 GitHub 的列表，PR 在两次读取之间更新时，刷新会从第一页重新读取。[GitHub REST 文件列表](https://docs.github.com/en/rest/pulls/pulls#list-pull-requests-files)

文件导航沿用仓库浏览树（`src/ui/repository/view.rs`）的视觉与排版密度：顶部内嵌 Ely `Input` 搜索框（带搜索图标与清除按钮，不劫持 Tab 到树的焦点跳转），筛选仅匹配当前已载入页的现路径及原路径，筛选期间以平面结果显示并在文件名后附带截断父目录以便区分同名文件。树行使用 `TextSize::Xs`（11px）与 26px 紧凑单行高度、14px 层级缩进、Lucide 展开/收起箭头与目录/文件图标、中性选中/悬停/焦点环状态，右侧以紧凑单字母状态标记（`A`/`M`/`D`/`R`/`C`）替代双行统计，行悬停与完整路径复制按钮（选中或悬停时显示）保留完整路径发现与复制。导航获得焦点后，方向键与 Home/End 移动高亮，Enter 或 Space 打开文件或切换目录。宽布局中，文件面板和补丁共用一条细分隔线。5px 拖动区覆盖 diff 左缘，标题与补丁行从同一分界处起画。窄布局在 diff 上方放置导航。可隐藏导航以留出更多阅读空间。

目录展开/收起与导航显隐复用项目共享的缓动 motion（`ely_core::motion::ease_out_cubic`）。目录行始终保持自身高度，其子树行在 160ms 内把 26px 行高缩放到 0 并同步淡出；收起结束后子树才从条目列表、命中区与焦点树中移除，展开时子树以 0 高度插回再长到 26px，因此行数变化时下移/上移的行不会跳变。动画中途再次点击从当前呈现高度反向，不会回到端点重新开始。行高变化期间文件选择、diff 内容与滚动目标不变，键盘光标留在被切换的目录行上；完全收起的行不再绘制内容，也没有命中区或独立焦点。导航显隐在 200ms 内移动面板宽度（窄布局为高度），分割线跟随同一分界；关闭动画结束后导航、分割线、搜索框与文件树都不再渲染，原本在树或搜索框内的键盘焦点交给 diff 面板。系统或主题启用 reduced motion 时两段动画都直接到达目标状态。文件树按当前页渲染（每页最多 30 个文件），行高动画不需要虚拟列表重测量；行保持 26px 且不参与 flex 压缩，超出可见区域时由树自身滚动，窄布局被 `max_h(38%)` 限制的面板同样以实际可见高度作为树的滚动视口。筛选结果是平面列表、没有可展开的目录控件，因此不受已收起目录的披露状态影响。

Diff 面板顶部提供独立的单文件标题栏（与页面级工具栏分离，底部发丝线与文件树搜索栏对齐）：展示文件图标、可选取并横向滚动的完整路径、路径复制按钮、状态徽章、当前文件增删统计（不与外层 PR Tab 汇总统计或树行重复）以及 `Wrap` 切换按钮；重命名文件额外展示 `Renamed from` 旧路径及独立复制按钮。Diff 正文对齐生产源码阅读器（`src/ui/reader/source.rs`）：显式使用 `TextSize::Sm`（12px）代码字号与 1.6 倍行高（100% DPI 下约 19px），旧/新行号槽带右侧细分隔线，增删标记与背景区分改动，hunk 单独成带。Ely 按路径识别语言，对可见行按行着色，单行词法着色上限为 1 KiB。词级强调只用于同一 hunk 内邻近、等量且有相同词的短增删块，每侧最多 8 行，每行最多 512 字节及 48 个词法单元。超出着色预算的行仍可阅读和复制。

默认横向滚动，Wrap 切换到可变行高的虚拟列表。选择使用原始行索引和 UTF-8 偏移，滚动与换行时保留。复制保留选中的代码和空白，略去行号、增删标记、hunk 和补丁说明。跨行复制使用换行连接选取的代码行。方向控制字符与制表符在界面上转义或展开，复制使用原始文本。

`patch` 缺失、空值或空字符串时说明 GitHub 未提供文本 patch。该响应没有二进制标志。可读前缀的 hunk 行数或文件增删统计不符时显示不完整提示。每个 patch 最多处理 256 KiB、8,000 行和单行 8 KiB，达到本地展示上限后保留此前的真实行并显示提示。缺失和不完整的 patch 可打开同一 PR 的 GitHub Files changed 页面。请求失败沿用独立错误与重试入口。

`src/data/pr_files.rs` 的 `FilesSession` 固定一个账户授权作用域和一个 PR。`PullRequestPage` 用 Conversation 的同一个 `RepositorySession` 创建 Files changed 视图，初始选中 Conversation。首次点击 Files changed 后读取第一页，再用已确认的连续 Next 链接按 `network::page_prefetch::PagePrefetch` 的[邻页预取](repository-browser.md#邻页预取)窗口读取后续页：首页预热后 3 页，确认末页预热前 3 页，其余页预热两侧各 2 页。切回 Conversation 或离开工作区标签时取消在途读取，返回时复用已读取的文件页和选中行。打开另一个 PR 或重建账户挂载时使用新视图。每次发布前复核授权、PR、取消信号和页码。暂时性翻页错误保留前一页，明确的访问失败清除文件内容。已完成的背景回复被显式选择时，其中的明确拒绝同样按访问失败处理；展开读取的拒绝与取消在同一发布锁下结算，页面、文件或标签转换不会丢弃已到达的拒绝或保留被拒绝的补丁。已完成且不是可复用页的背景失败不会被当作前台结果，显式选择该页会重新读取。同账户已确认的凭据拒绝会废弃此前读取的页，包括已预热但从未打开的页和当前已显示的页；视图不再绘制它们，也不复用内存或预取回复，也不在拒绝后继续预取，分类后的 401 本身仍可交付。Refresh 或分页点击会为同一账户与 PR 捕获新的授权后重新读取第一页，因此无需等待 Shell 重挂载即可恢复；隐藏后重新打开 Files changed 也会先处理同账户已确认的凭据拒绝，再规划邻页预取。读取和 patch 解析走后台执行器，结果只驻留当前视图的内存。

Conversation 和 Files changed 共用固定页头，渲染同一份已获授权的 PR 快照，包括标签与顶部留白。标签按页头可用空间换行，同一宽度和快照下，切换标签页或刷新文件时标签条保持在原位。初次挂载即开始读取该快照，即使在它返回前切到 Files changed 也会更新页头。切换不重复请求 PR。Conversation 使用原有 Shell 纵向滚动。Files changed 使用有界的文件列表和 diff 视口，接入公共 wheel motion 和滚动条。导航和 diff 分别滚动，滚动时保持当前文件。顶部刷新只刷新当前 PR 页签，选中 Files changed 时重新读取第一页。

## 展开未改动的源码

完整的修改、重命名或复制文本补丁可以展开未改动区域。首个 hunk 前可向上展开，末尾可向下展开，相邻 hunk 之间可自由选择两种方向。向下显示紧接上方 hunk 的行，向上显示紧邻下方 hunk 的行。每次最多显示 20 行，两侧逐次缩小同一隐藏区间，直到剩余行全部展开并移除控制条。可用鼠标、Enter 或 Space 激活，展开的行进入现有行号、Wrap、选择和复制流程。末尾长度在读取源码后确定，到达 EOF 后移除展开条。页面级工具栏使用与文件树相同的页面表面颜色。

正文只绘制当前页补丁，邻页预取与展开文件源码是独立读取。首次展开当前文件时，使用同一文件列表项的 `sha`，从 PR 目标仓库的 `GET /git/blobs/{sha}` 读取不可变的新版内容。GitHub 的 PR 比较以 merge base 为旧侧，后续读取 base 分支 tip 或当前 PR head 均会引入时间差。展开时用完整补丁的 hunk 坐标计算两侧区间，只在两侧间隔相等且不重叠时展开。旧侧行号由对应 hunk 的偏移确定。按目标仓库重建请求，fork PR 也走这个入口。新版 blob 对不上时保留补丁并显示不可用。GitHub 返回的 `contents_url`、`blob_url` 和 `raw_url` 不参与请求。新增和删除文件的完整 patch 已含全部行。无 patch、截断 patch 或无有效 blob SHA 时没有可验证的展开范围。

读取复用账户作用域和 blob 客户端的 2 MiB 解码、8 MiB JSON 上限，校验 Git blob 哈希、可见新版行和边界。非 UTF-8、NUL 或超限文件显示不可用。展开的行沿用 8 KiB 单行上限，碰到超限行时显示具体原因。源码仅驻留当前文件视图，重复展开复用已读内容。切换文件会释放完整源码，已展开行仍随已载入页保留。刷新取得新版文件页后重新建立这些区域。隐藏页面、刷新或切换文件会取消在途展开，旧账户响应也不能发布。

暂时性的读取故障保留现有补丁及已展开行，并提供局部重试。明确的账户或组织授权拒绝按文件列表的策略清空显示页。单独的 blob 403/404 还可能表示缺少 Contents 权限或 Git 对象不可见，此时仅在重新读取 Files 也明确拒绝访问时清空页面。普通成功路径的首次展开只有一个 blob 请求，打开页面或切换文件均不预读 blob。[GitHub PR 比较](https://docs.github.com/en/pull-requests/collaborating-with-pull-requests/proposing-changes-to-your-work-with-pull-requests/about-comparing-branches-in-pull-requests) · [Git blob API](https://docs.github.com/en/rest/git/blobs#get-a-blob)

## 验证

正式 Shell 的离线测试通过 `Route::PullRequest` 打开 Conversation、切换 Files changed，覆盖首次打开时的请求数、文本行、PNG 与无文本重命名的 patch 缺失、独立 PR 的空列表，以及返回同一工作区标签时保留已读取的文件。独立预览使用同一 reader 和视图，方便复现分页故障与重试。

```sh
node scripts/verify.mjs -- cargo test --locked --bin githux files_changed_
node scripts/verify.mjs -- cargo run --locked --example pr_files_changed
```

失败横幅的 Retry 重放导致失败的操作：Refresh 失败继续刷新并保留第一页 Retry，导航失败（如 Previous）重发该页读取。分页的 Previous/Next/页码始终是导航，不继承先前的刷新意图。刷新失败仍停留在旧 `no-store` 页时，离开再返回保留第一页的 Retry；其他导航失败仍按原规则丢弃旧错误并重开被丢弃的 `no-store` 页。

邻页预取回归覆盖首页后台读取不显示进度、点击接管在途的第二页、预取被明确拒绝时清空可见补丁、`no-store` 页离开后重读、下一跳失败后重开当前页、缓存导航前的已完成展开拒绝、已完成背景失败改为重读、离开后保留第一页 Retry、Retry 恰好发起一次新读取，同账户凭据拒绝后已预热页不再显示、拒绝期间到达的成功回复不被发布，以及通过 Refresh 以新授权恢复。

离线回归 `files_changed_folder_disclosure_animates_rows_inside_the_pane_and_reverses`、`files_changed_navigator_pane_motion_keeps_bounds_and_snaps_under_reduced_motion` 用可注入的 motion 时钟逐步断言目录展开/收起与面板显隐的中间高度、反向连续性、reduced motion、行内边界与隐藏后的命中/焦点树；正式 Shell 挂载面由 `files_changed_shell_tabs_load_lazily_and_keeps_diffs_scoped_to_the_pr` 覆盖（收起后子行与命中区消失，再次展开不重复读取文件）。GPUI 测试平台不经过 Windows 原生输入分发，真实窗口手感仍由负责人验收。

在 PR #5 选择 `src/ui/pr_files/mod.rs`，第二个 hunk 在旧侧 990、新侧 994 开始。向下展开它前面的区间会出现 `pub mod issue_detail;`（旧侧 46、新侧 50）。向上展开会显示直到旧侧 989、新侧 993 的 20 行，可交替展开并检查与上下 hunk 的衔接。切换 Wrap 可检查紧跟 `pub mod issue_detail;` 的长行。首尾展开条可检查首行和末行，Ctrl+C 复制所选的源码。离线回归还注入暂时性故障、旧文件的在途成功和 blob/Files 权限差异。

打开预览后可选择 **Files changed · PR #1 (30+ files)**（多页与分页故障重试）、**Files changed · PR #5 (9 files)**（单页 9 文件、嵌套同名 `mod.rs`、长文件名、hunk 与长行）或 **Files changed · PR #2 (empty)**（空状态）。可收起并用键盘展开目录，通过旧路径 `old name.rs` 找到重命名，再切换到具有相同文件名前缀的 `shared_prefix_*` 文件。对照缺失 patch 的 PNG、空字符串 patch 的 Rust 文件和不完整 patch。`shared_prefix_large.rs` 有 5,503 个补丁行，可从首屏滚到中段和末尾，检查文件保持选中及跨视口复制。第二页第一次读取时返回 503。若该读取已在后台失败，点击第二页或下一页箭头会重新读取第二页；若点击接管在途读取，列表保留第一页并显示 **Retry**。第二页成功后可用较长的行核对横向滚动和 Wrap。预览工具栏可切换应用配色，调整窗口宽度可检查并排和堆叠布局；也可通过 `GITHUX_PR_FILES_PR`、`GITHUX_PR_FILES_WIDTH`、`GITHUX_PR_FILES_HEIGHT`、`GITHUX_PR_FILES_MODE` 直接进入对应场景进行截图核验。
