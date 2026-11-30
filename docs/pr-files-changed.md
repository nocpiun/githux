# PR Files changed

## 独立组件

`src/github/pr_files` 读取 `GET /repos/{owner}/{repo}/pulls/{pull_number}/files`。使用现有 GitHub 客户端、资源定位器及错误分类。每页 30 个文件，单次响应上限为 8 MiB。响应 `Link` 只提供下一页信号。校验 API 源、端点形状、PR 编号和相邻页码后，始终以原 PR 的仓库/编号重建请求。到达 3,000 项时显示 GitHub 文件上限提示，即使响应已省略 `next`。文件列表可翻回上一页。页面级工具栏按作用域分层：左侧放置文件树显隐切换与加载状态，右侧展示页面区间与分页控件；单页 PR 只显示紧凑文件数而不显示多余翻页按钮，多页 PR 显示 `Page N · A–B` 及 `Previous` / `Next`（翻页失败时保留当前页，错误与重试条单独展示在工具栏下方，不挤占正常操作栏）。分页反映每次独立读取时 GitHub 的列表，PR 在两次读取之间更新时，刷新会从第一页重新读取。[GitHub REST 文件列表](https://docs.github.com/en/rest/pulls/pulls#list-pull-requests-files)

文件导航沿用仓库浏览树（`src/ui/repository/view.rs`）的视觉与排版密度：顶部内嵌 Ely `Input` 搜索框（带搜索图标与清除按钮，不劫持 Tab 到树的焦点跳转），筛选仅匹配当前已载入页的现路径及原路径，筛选期间以平面结果显示并在文件名后附带截断父目录以便区分同名文件。树行使用 `TextSize::Xs`（11px）与 26px 紧凑单行高度、14px 层级缩进、Lucide 展开/收起箭头与目录/文件图标、中性选中/悬停/焦点环状态，右侧以紧凑单字母状态标记（`A`/`M`/`D`/`R`/`C`）替代双行统计，行悬停与完整路径复制按钮（选中或悬停时显示）保留完整路径发现与复制。导航获得焦点后，方向键与 Home/End 移动高亮，Enter 或 Space 打开文件或切换目录。宽布局可拖动分隔线，窄布局在 diff 上方放置导航。可隐藏导航以留出更多阅读空间。

Diff 面板顶部提供独立的单文件标题栏（与页面级工具栏分离，底部发丝线与文件树搜索栏对齐）：展示文件图标、可选取并横向滚动的完整路径、路径复制按钮、状态徽章、当前文件增删统计（不与外层 PR Tab 汇总统计或树行重复）以及 `Wrap` 切换按钮；重命名文件额外展示 `Renamed from` 旧路径及独立复制按钮。Diff 正文对齐生产源码阅读器（`src/ui/reader/source.rs`）：显式使用 `TextSize::Sm`（12px）代码字号与 1.6 倍行高（100% DPI 下约 19px），旧/新行号槽带右侧细分隔线，增删标记与背景区分改动，hunk 单独成带。Ely 按路径识别语言，对可见行按行着色，单行词法着色上限为 1 KiB。词级强调只用于同一 hunk 内邻近、等量且有相同词的短增删块，每侧最多 8 行，每行最多 512 字节及 48 个词法单元。超出着色预算的行仍可阅读和复制。

默认横向滚动，Wrap 切换到可变行高的虚拟列表。选择使用原始行索引和 UTF-8 偏移，滚动与换行时保留。复制保留选中的代码和空白，略去行号、增删标记、hunk 和补丁说明。跨行复制使用换行连接选取的代码行。方向控制字符与制表符在界面上转义或展开，复制使用原始文本。

`patch` 缺失、空值或空字符串时说明 GitHub 未提供文本 patch。该响应没有二进制标志。可读前缀的 hunk 行数或文件增删统计不符时显示不完整提示。每个 patch 最多处理 256 KiB、8,000 行和单行 8 KiB，达到本地展示上限后保留此前的真实行并显示提示。缺失和不完整的 patch 可打开同一 PR 的 GitHub Files changed 页面。请求失败沿用独立错误与重试入口。

`src/data/pr_files.rs` 的 `FilesSession` 固定一个账户授权作用域和一个 PR。`PullRequestPage` 用 Conversation 的同一个 `RepositorySession` 创建 Files changed 视图，初始选中 Conversation。首次点击 Files changed 后读取第一页。切回 Conversation 或离开工作区标签时取消在途读取，返回时复用已读取的文件页和选中行。打开另一个 PR 或重建账户挂载时使用新视图。每次发布前复核授权、PR、取消信号和页码。暂时性翻页错误保留前一页，明确的访问失败清除文件内容。读取和 patch 解析走后台执行器，结果只驻留当前视图的内存。

Conversation 使用原有 Shell 纵向滚动。Files changed 使用有界的文件列表和 diff 视口，接入公共 wheel motion 和滚动条。导航和 diff 分别滚动，滚动时保持当前文件。顶部刷新只刷新当前 PR 页签，选中 Files changed 时重新读取第一页。

## 验证

正式 Shell 的离线测试通过 `Route::PullRequest` 打开 Conversation、切换 Files changed，覆盖首次打开时的请求数、文本行、PNG 与无文本重命名的 patch 缺失、独立 PR 的空列表，以及返回同一工作区标签时保留已读取的文件。独立预览使用同一 reader 和视图，方便复现分页故障与重试。

```sh
node scripts/verify.mjs -- cargo test --locked --bin githux files_changed_
node scripts/verify.mjs -- cargo run --locked --example pr_files_changed
```

打开预览后可选择 **Files changed · PR #1 (30+ files)**（多页与分页故障重试）、**Files changed · PR #5 (9 files)**（单页 9 文件、嵌套同名 `mod.rs`、长文件名、hunk 与长行）或 **Files changed · PR #2 (empty)**（空状态）。可收起并用键盘展开目录，通过旧路径 `old name.rs` 找到重命名，再切换到具有相同文件名前缀的 `shared_prefix_*` 文件。对照缺失 patch 的 PNG、空字符串 patch 的 Rust 文件和不完整 patch。`shared_prefix_large.rs` 有 5,503 个补丁行，可从首屏滚到中段和末尾，检查文件保持选中及跨视口复制。第一次进入 **Next** 会返回 503，列表保留第一页。点击 **Retry** 后可用较长的行核对横向滚动和 Wrap。预览工具栏可切换应用配色，调整窗口宽度可检查并排和堆叠布局；也可通过 `GITHUX_PR_FILES_PR`、`GITHUX_PR_FILES_WIDTH`、`GITHUX_PR_FILES_HEIGHT`、`GITHUX_PR_FILES_MODE` 直接进入对应场景进行截图核验。
