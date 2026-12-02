# 开发路线图

更新于 2026-12-02。仓库导航与阅读改动已进入 `main`，负责人下一步统一验收。[本批交付](#搜索仓库历史与阅读更新) · [后续里程碑](#下一批发布物与仓库发现) · [Windows 试用清单](#windows-日常试用issuepr-阅读清单)

功能范围以 [产品约定](product.md#首版范围) 为准；状态边界、数据策略及交付规则分别见 [架构方案](architecture.md)、[缓存策略](cache-strategy.md)、[Agent 工作流](agent-workflow.md)。路线图只维护顺序、依赖和完成标准，不复制另一套产品规则。

已确认的首版功能及其直接配套工作统一归入 [First Release（milestone #1）](https://github.com/nocpiun/githux/milestone/1)，相关 PR 创建时必须关联该 milestone，操作与核验见 [首版 Milestone](agent-workflow.md#首版-milestone)。它用于进度归集，各 PR 仍独立验收与合并。

## 首版要到达的位置

做出可以实际使用的 **Windows GitHub 桌面客户端**：启动 Home，通过固定侧边栏与基础多标签访问仓库、个人主页和设置；仓库能读取真实分支、文件与 README，在紧凑摘要区展示 Releases、Contributors，并在页面底边展示 Languages；Profile Overview 包含个人 README、Pinned/Popular Repos 和贡献热力图；支持安全登录、多账户保存但单账户活动，以及已缓存内容的离线阅读。

Notifications 与全局 Issues/PRs 的现有功能保留；其余筛选、搜索、New 和新增远程写操作逐项确定最小范围。它们不是被自动排除的功能，也不能由执行者自由扩成完整 GitHub 功能集。

按既有首版边界，Packages、Environments、Profile 的 Stars 和 Contribution Activity 延后；其中 Packages 和用户仓库列表已明确进入产品路线图，本文件把它们排入下一批，仍不恢复 Stars、Contribution Activity 或 Environments。进阶标签、安装更新和 macOS/Linux 产品适配仍延后。仓库 Issues/PR 列表与详情、PR Conversation、Files changed 和右侧栏已接入；仓库 Releases Tab 与 Settings 内容区仍留空，其他未设计 Tabs 维持原约定。保留既有四平台 Debug 编译与 artifact，不把编译通过称为跨平台产品支持。

## 当前证据与下一步

阅读基础来自 #105–#157。本次导航、仓库发现与阅读打磨已在 `main@ca13a7b` 汇合。下表区分正式应用、后续排期和真实账户待验项目。

| 批次 | 状态（以基线核验） |
| --- | --- |
| 仓库导航与 Issue/PR 阅读（#124–#157） | 已合入 main；右栏与阅读视觉验收待负责人 |
| 搜索、仓库历史与阅读打磨 | 已合入，见[功能与 PR 对照](#搜索仓库历史与阅读更新)。原生视觉验收由负责人进行。 |
| Releases / Profile Repositories / Packages | 只有现有摘要、Profile 服务与路线图，尚无实现 PR |
| 试用范围（N4） | 已确认阅读优先，发表普通评论和创建 Issue 排到试用后。其余 Settings、通知及 H7 范围仍按项决定。[产品约定](product.md#登录与未来写能力) |
| Windows 日常试用与 R6 | 未开始 |

| 能力 | 已合并与源码证据 | 正式接线 / 原生验证边界 |
| --- | --- | --- |
| 正式 Rust / GPUI / Ely 外壳 | 单 Cargo package、固定依赖；[`app::run`](../src/app/mod.rs)、[`ui::Shell`](../src/ui/mod.rs) 与 workspace 标签已存在 | 窗口拖动、双击最大化、贴靠、Tall 标题栏等已有各自原生证据，见[外壳记录](devlog/2026-10-22-shell-layout.md)与 [Tall 记录](devlog/2026-10-23-tall-caption.md)。多标签完整交互、中文 IME、多 DPI/跨屏和字体回退仍待整体验收 |
| 工作区导航（右侧栏与标签树） | #156 接入共享标签树，#159 将右栏移到主面板外，并让顶部标签与正文一同缩放。[右侧栏](right-sidebar.md) | 在 Windows 实机验收宽窄窗口、键盘切换和拖动。 |
| 真实账户、仓库侧栏与每账户工作区 | PR #38 已合并；[`app::accounts`](../src/app/accounts/mod.rs)、[`storage::accounts`](../src/storage/accounts.rs) 接入正式 Shell。真实 `/user/repos` 自动读取、独立账户标签、真实圆头像、空 mask 防护和头像有限总超时已实现；#116 已在正式 Shell 挂载 `SettingsView` 替代过渡 Accounts 表单 | 最终 Settings 分类与设置项仍待设计；真实 PAT 登录、Settings/footer 同屏交互、部分原生滚动手感与多 DPI 产品路径仍待验收，见[account-shell 记录](devlog/2026-10-28-account-shell.md)与[Settings 挂载记录](devlog/2026-11-27-settings-accounts-shell.md) |
| Home / Feed | [`app::pages::home`](../src/app/pages/home.rs) 接入 open Issues/PRs、三类 Feed 和自动续页；[#107](https://github.com/nocpiun/githux/pull/107) 接通 Home 条目及 Feed 中有明确目标的标题和 Read more | 仓库和用户链接仍去各自页面；Events API 的覆盖范围不等于 GitHub 网页 Feed。见 [Home](home-view.md) |
| Profile Overview | [`app::pages::profile`](../src/app/pages/profile.rs) 接入目标用户、公开同名根 README、最近一年贡献、pins/gist/Popular 与内部导航 | README 按自然高度显示、缺失时省略；Pinned 描述最多三行。图片/HTML 与 Flow 已组合；全局 IME/多 DPI 验收仍独立 |
| 统一 Repository browser + overview + reader | 正式 Shell 复用 RepositoryPage 的账户 session、分支/路径/tree/reader 状态与紧凑摘要；底边 language bar、列 header、滚动条与字体修复已整合；Star/Unstar 已接入真实写路径（[PR #63](https://github.com/nocpiun/githux/pull/63)） | Fork 仍只有禁用入口，没有写 API；各页的状态与旧响应保护见[正式页面接入](shell-page-integration.md)与[仓库 Star](repository-star.md) |
| 全局组件（Settings/Notifications/Issues-PR） | 独立组件与数据适配已合并（[PR #56](https://github.com/nocpiun/githux/pull/56)、[#55](https://github.com/nocpiun/githux/pull/55)、[#57](https://github.com/nocpiun/githux/pull/57)）；Notifications 与全局 Issues/PR 已由 [#71](https://github.com/nocpiun/githux/pull/71) 注册进正式 Shell 路由；`SettingsView` 已由 [#116](https://github.com/nocpiun/githux/pull/116) 挂载进正式 Shell | 公开分类仍只有 Accounts；最终 Settings 分类、仓库 Settings 与首批设置项仍待独立设计。原生窗口观感与真实 PAT 交互仍待整体验收 |
| Issue/PR 阅读 | 仓库 Issues 列表与详情（#108、#106；离线缓存由 [#118](https://github.com/nocpiun/githux/pull/118) 接入）、仓库 PR 列表（#112）、PR Conversation（#109；离线缓存由 [#115](https://github.com/nocpiun/githux/pull/115) 接入）、Files changed（#111）、全局 Issue/PR 标题接线（#106、#110）、Home/Feed（#107）与通知（#105；离线缓存由 [#119](https://github.com/nocpiun/githux/pull/119) 接入）到同一详情的入口均已合并；#124–#157 补齐分页、标签身份、时间线、排版和右侧栏导航；Releases 摘要续页由 #113 修复 | 合成测试覆盖路由、标签复用、返回状态与列表分页；真实账户窗口验收见[试用清单](#windows-日常试用issuepr-阅读清单)。本批合并不等于清单已通过 |
| 账户持久化与业务缓存 | PR #18/#38 的账户目录与凭据引用；[cache-core](cache-core.md) 存储/授权门槛、[账户生命周期](cache-account-lifecycle.md) 绑定、[仓库](repository-cache.md)/[页面](page-cache.md)/[头像](avatar-cache.md)/[图片](reader-images.md)适配器均已合并；#68 在正式启动打开唯一应用级 `CacheStore`，#72/#69 与仓库页面消费其快照 | 仓库/Home/Profile 已支持重启后读取已缓存内容并区分历史快照，但账户 workspace 仍是内存态、重启先回 Home。C1–C5 政策已确认，容量与验证间隔仍属工程测量起点；清缓存、授权失效与跨账户隔离的端到端原生验收仍待整体验证 |
| CI 与交付流程 | PR #1/#2 起已有检查；PR #7 起 Ubuntu code-check，四平台 Debug build 与最终 `CI` 汇总保留；PR #31 增加 PR Check 门槛 | 具体 required checks 和当前 head 结果必须到 GitHub 核验；编译通过不是 Windows 以外原生产品支持，也不是 GUI 验收 |
| Agent 协作 | 独立任务、可见执行会话、PR 与审查循环已有实际使用 | 派发 skill 和完整并行调度未产品化；并行工作不能成为 main 的实现证据 |

### 搜索、仓库历史与阅读更新

以下功能已合入 `main`。负责人将在同一版 Windows 程序上验收外观和操作手感。

| 场景 | 正式应用中的行为 | 合并记录 |
| --- | --- | --- |
| 在工作区切换页面 | 右栏在主面板外展开。宽屏和 880px 窄窗都由整个主面板让出空间，活动标记靠右，拖动条靠左。Code 分支按钮位于标签栏最右侧，与页头操作对齐，距内容区右缘 20px。 | [#159](https://github.com/nocpiun/githux/pull/159) |
| 搜索并找到仓库 | `Ctrl+K` 可直接打开可访问的 `owner/repo`，也可分类搜索仓库、用户或组织、Issue、PR、代码与提交。侧栏支持按账户固定仓库，按本人、各组织和其他所有者分组。浏览贡献者时侧栏保留已加载头像。 | [#162](https://github.com/nocpiun/githux/pull/162)、[#163](https://github.com/nocpiun/githux/pull/163) |
| 看仓库概览和历史 | 第一张 Commits 卡片复用 Releases、Contributors 的布局，显示当前分支的提交总数，点击卡片可分页阅读历史。License 打开仓库的许可证，Used By 显示公开下游使用者头像。Topics 和 Website 分行排在卡片上方。 | [#164](https://github.com/nocpiun/githux/pull/164)、[#168](https://github.com/nocpiun/githux/pull/168) |
| 追踪 Issue | 仓库列表提供 Open、Active 和 Closed 筛选。详情显示 GitHub 的工作状态。有权限的账户可修改，选择 Duplicate 时指定目标 Issue。 | [#167](https://github.com/nocpiun/githux/pull/167) |
| 阅读 Issue 和 PR | Markdown 的 `#N` 和 `owner/repo#N` 可进入对应详情。标签收紧横向留白，reaction 按钮增高。时间线使用自然词间距和更大的提交图标，合并只显示一次。Files changed 的目录和导航面板支持平滑展开与反向收起。 | [#160](https://github.com/nocpiun/githux/pull/160)、[#165](https://github.com/nocpiun/githux/pull/165)、[#166](https://github.com/nocpiun/githux/pull/166)、[#169](https://github.com/nocpiun/githux/pull/169) |
| 阅读仓库 README | `<picture>` 跟随明暗主题选择图片，SVG 依据声明尺寸和可用宽度显示，支持 Rolldown 标志这类横幅。 | [#161](https://github.com/nocpiun/githux/pull/161) |

### 下一批：发布物与仓库发现

Issue/PR 阅读路径（仓库列表、详情、Conversation、Files changed、通知/Home/全局入口）已全部合入，真实验收见下方清单。阅读之后最常见的三个问题是“哪个版本包含它、哪里拿发布物”“作者还有哪些仓库”“这个包怎么用”。N1–N3 对应这三条路径，N4 是试用范围决定，N5 是试用门槛。**N1–N3 不是 N5 的自动前置；只有负责人把它们选为试用必需时才进入试用关键路径。**

| 里程碑 | 用户目标 | 当前基础与依赖 | 第一段可验收体验 |
| --- | --- | --- | --- |
| N1 Releases 阅读 | 从摘要或仓库找到版本，读发布说明并拿到附件信息 | 仓库 Releases Tab 当前留空；已有有界 `fetch_releases` 元数据读取（[发布元数据读取](repository-extras-service.md)）、[仓库摘要](repository-overview.md)、[内容阅读器](content-reader.md)与[缓存策略](cache-strategy.md)的 Releases 行。不依赖 Issue/PR 详情 | Releases Tab 分页浏览；行显示 tag、名称、发布日期、Draft/Prerelease 与可信 Latest，latest 不从列表顺序推断。选中版本打开详情（首段建议在仓库页内切换，不新增独立应用级标签）：tag、日期、Markdown 正文、附件名称/大小和用户主动打开的链接；返回保留列表位置。确认空、Partial、请求失败、权限/SSO 与离线历史快照分开；失败不显示“0 个版本”，历史快照不挂 Latest。首段不做发布、编辑、删除、上传或自动下载附件；正文图片是否加载单独定，不默认宣称支持 |
| N2 Profile → Repositories | 按目标用户找仓库，并打开已有仓库页面 | Profile Overview 已有资料、README、Pinned/Popular 与贡献图；复用 [Profile 数据服务](page-data-service.md)、仓库卡片与现有仓库路由。与 N1 独立 | 建议以 Profile 的一个 Repositories 内容 Tab 交付（只加这一个，不恢复 Stars、Followers、Contribution Activity 或其他 Tabs；最终入口位置在任务规格中确认）。分页浏览目标用户拥有且当前身份可见的仓库，按名称在当前已读范围做局部过滤；本人可见私有仓库按授权，他人先保证公开；协作者/组织成员仓库不算该用户拥有。打开进入现有仓库路由，返回保留列表、过滤与滚动位置。空、失败、权限不足、离线无缓存分别呈现；有缓存则回放并标历史 |
| N3 Packages 可行性与首个只读切片 | 判断包与版本的浏览是否可做，并在可做时提供只读入口 | 12 月 2 日核验，仓库级入口暂缓。REST 组织容器列表返回 403，GraphQL 包名也要求 `read:packages`。[权限证据与重启条件](github-api-capabilities.md#仓库-packages-的读取边界) | 先用目标账户和代表性样例核对包归属、仓库关联、读取权限、类型/版本与分页，把结论写回[能力表](github-api-capabilities.md)或新主题并给出 go/no-go。仅当 go 时实现一种有样例的包类型（建议容器镜像）：仓库内包列表、版本、标识与已核实的复制命令；同一 owner 下两个仓库不串包。不发布、删除或自动执行安装命令；查不到关联不能把 owner 的全部包挂到仓库 |
| N4 试用必需范围决定 | 明确哪些日常工作要在客户端完成，而不是无限扩张 | 负责人/主 Agent 决定；产出写入 [产品约定](product.md)与对应主题后才拆实现任务。可与 N1–N3 并行 | 定稿尚未决定的剩余项：全局/仓库 Settings 首批项目、通知剩余交互、New 与其他 H7 动作（搜索范围与 Issue 状态写操作已在当前批次确认，不再重复讨论）。每项标记“试用前必需 / 后续 / 不做”；必需项写明权限、失败反馈、写入后缓存失效与页面更新。负责人已确认发表普通评论与创建 Issue 排在试用后；阅读已有评论纳入试用清单。评审提交与合并 PR 另定 |
| N5 Windows 日常试用与 R6 | 在真实 Windows、真实 PAT 下完整走通保留路径 | 最新 main、真实账户、右栏视觉验收与 N4 决定；N1–N3 仅在被选为试用必需时加入 | 按[试用清单](#windows-日常试用issuepr-阅读清单)完整走通 Issue/PR 阅读，完成 R6 的原生检查并记录已覆盖/未覆盖。没有真实数据或没有操作用的步骤明确标为未覆盖，不用合成数据或 CI 代替 |

**试用关键路径：** N4 决定 → 实现 N4 的“试用前必需”项 → 阅读清单与右栏视觉验收 → N5（R6）。N1 与 N2 可并行；N3 的研究可并行，但实现必须等 go/no-go。只有阅读清单通过、但 N4 试用范围未定，不能宣布整套日常试用就绪。

**Milestone 归集：** N1–N3 不在已确认首版范围内（首版保留的是既有 Releases 摘要、Profile Overview 与仓库阅读等已确认能力），排入下一批不改变其范围，也不因此自动关联 First Release；只有 N4 选为“试用前必需”的实现与 N5 的直接配套工作按首版功能关联 milestone #1。若负责人决定把 N1/N2/N3 纳入试用必需，再按首版范围处理。

**何时开始 Windows 日常试用：** 最新 main 上按[试用清单](#windows-日常试用issuepr-阅读清单)完整走通，右栏与本批视觉验收完成，N4 的试用前必需项已实现或由负责人明确延期，R6 的真实 PAT、断网/重连、缓存清理、中文 IME、键盘、长列表、多 DPI 与跨屏有记录。任何一项缺失都记录为未覆盖，不把合并、CI 或合成测试当成通过。

已有 CI 的分支规则是否启用，以仓库实际设置为准。路线图不替负责人修改规则。负责人已于 2026-10-22 解除首次试跑的单实现者限制，并明确按依赖、文件冲突、编译资源与审查积压安排并行；这不改变同一任务同一时刻只有一个有效写入者的要求。

## Windows 日常试用：Issue/PR 阅读清单

在最新 `main` 上登录一次，依次验证以下场景。缺少真实数据的步骤标记为「未覆盖」。

### 准备（干净最新 main）

1. 取最新 main 并确认无未提交改动：`git switch main && git pull --ff-only && git status --short`。
2. 用 [README](../README.md#windows-安装与运行) 的正常启动命令 `cargo run --locked` 启动正式应用；首次构建等待编译完成即可，不需要 `cargo build`、测试或预览 example。
3. 在 Settings › Accounts 添加一个真实 Classic PAT 并登录，确认侧栏出现真实仓库列表。

### 1 · 仓库 Issues 列表 → 单条 Issue

1. 侧栏点开一个确有多条 Issue 的仓库，切到页内 **Issues** Tab。
2. 核对列表只含该仓库的 Issue（不混入 PR），单击切换 Open、Active 和 Closed。用页尾 **Next** 读取下一页，再用 **Previous** 或已读页码返回。
3. 点一条标题 → 打开新标签，看到 Issue 正文（Markdown）与普通评论，空正文显示 “No description provided.”，评论可 **Load more comments**。
4. 关掉详情标签，回到仓库页：筛选与滚动位置保持，不重读列表。

### 2 · 仓库 PRs 列表 → Conversation → Files changed

1. 同一仓库切到 **Pull requests** Tab，单击切换 Open/Closed，用页尾 **Next** 续页，或在 API 确认范围时从首屏直达页 3 和末页。Draft/Open/Merged/Closed 状态可见。
2. 点一条标题 → PR Conversation：摘要（作者、base/head 分支、合并状态）、正文与普通评论；切到 **Files changed** Tab。
3. Files changed 首次点击才读取；文本 diff 有增删与行号，重命名显示原路径，无 patch 显示不可用；**Previous/Next** 分页，空 PR 显示 “No changed files.”。
4. 关掉详情回到仓库页：筛选与分页位置保持。

### 3 · 全局列表与跨入口同一目标

1. 侧栏底部 **Issues** / **PRs** 入口分别打开全局个人列表；核对 Assigned/Created × Open/Closed/All、页尾 **Next**、已读页码及 API 确认范围内的页 3 和末页。Assigned PR 为空时可主动切到 Created。
2. Issue 标题 → Issue 详情，PR 标题 → PR Conversation；同行仓库名链接仍去仓库页，不与标题共用目标。
3. 从 Home 左栏条目标题（或图标、`#number`）打开同一 Issue/PR；Feed 的合并 PR 图标、含 `#number` 的标题与 **Read more** 打开同一 PR。
4. 同账户同一目标从不同入口打开时复用同一标签，不重复建标签；同号不同仓库、同库 Issue/PR 不串。

### 4 · 通知（需真实可识别目标，无则跳过并标注）

1. 账号行右侧铃铛打开 Notifications；只点击 Issue/PR 主题可打开对应详情，其余类型保持纯文本、不猜测跳转。
2. **回退**：若该账户没有相关通知，从全局列表或仓库列表打开同一 Issue/PR 完成跨入口验收，并把“通知直达”标为未覆盖，不要伪造通知。

### 5 · 导航状态与刷新

1. 详情打开后按标签条右侧 Refresh：保留可见内容重读，失败显示 Retry 而不抹掉正文/评论；未登录或授权失效时禁用。
2. 切账户后再打开同一仓库：旧账户标签不复活，旧响应不进入新账户页面。

### 6 · 右侧栏与标签树（外置、永远推挤）

1. 同时打开多个仓库与 Issue/PR，使顶部标签横向溢出；用标签条滚动、`Ctrl+Tab` 和方向键切换，确认页面、滚动和焦点状态保持。
2. 展开右侧栏：面板在 `island` 之外紧贴窗口右缘，开合与拖动左缘同时改变标签条、页头与正文宽度，窗口外框尺寸不变；活动标记在窗口右缘。
3. 在 880×560 最小窗与宽窗分别重复上一步，确认两种宽度都推挤而不是浮层覆盖；完全收起后占零宽且没有分隔线、sash 或隐藏焦点目标；从面板内收起后焦点回到顶部开关。

### 7 · 搜索与打开任意仓库

1. 右上角搜索或 `Ctrl+K` 打开 palette，在仓库、用户/组织、Issue、PR、代码、提交之间切换分类查询，确认结果按来源进入正确页面；无原生路由的目标去已核实的 GitHub 页面。
2. 输入不在侧栏中的 `owner/repo`，确认能打开该可访问仓库；输入不可访问或不存在目标时给出可区分错误，不伪装成空结果。
3. 快速连续改动查询后确认旧结果不会覆盖新结果；离线时不把本地结果说成实时搜索完成。

### 8 · Issue 状态（含写操作）

1. 在有状态的仓库确认列表显示 Open/Active/Closed 与计数，Active 只包含 Todo、In progress 和 In review；筛选与分页保持。
2. 在 Issue 详情修改状态（若当前身份有权限）：成功后页面与所属列表更新，失败给出可操作反馈，不伪造成功；无权限时控件不可用或明确说明。
3. 用一条旧的、没有状态字段的 Issue 确认回退呈现正确；只在可自由修改的测试 Issue 上验证写操作。

### 9 · 仓库概览与历史

1. 打开有提交和发布记录的仓库。查看第一张 Commits 卡片的数量，对照同一分支的历史。当提交跨多页时切到第二页，再返回仓库。
2. 在有 Topics、网站和许可证的仓库中，检查标签与网站各占一行。打开许可证文件，再从 Used By 的头像进入一个实际下游仓库。用宽窗和窄窗各看一次。
3. 在 `rolldown/rolldown` 的 README 上切换明暗主题，检查标志颜色、长宽比和窄栏下的缩放。再从 Issue 或 PR 评论中的 `#编号` 打开对应详情。


### 哪些步骤需要真实 Windows / 真实账户数据

- 全部点击、滚动、筛选与视觉观感都需要真实 Windows 窗口与真实 PAT（本清单全部如此）。
- 合成/本地已验证的只是：路由与标签复用、列表筛选/续页/返回保持、Issue/PR 正文与评论渲染、Files changed 懒加载与分页、跨入口目标解析，以及右栏树投影与开合/拖动几何，证据在 `src/app/pages/tests.rs`、`home/shell_nav_tests.rs`、`pr_files_integration_tests.rs`、`src/workspace/tree.rs` 与 `src/ui/right_sidebar/tests.rs`；它们不能替代本清单的真实窗口验收。
- 第 6–9 步覆盖右栏、搜索、Issue 状态和仓库概览。记录程序版本、窗口宽度、缩放比例和使用的仓库，便于复现。
- 需要真实数据的步骤：登录、通知收件箱（第 4 步）、Feed 关注动态、私有仓库可见性、限流/断网/授权失效提示。若账户没有相关通知或 Feed 事件，按回退执行并标注，不能把“无数据”当作验收通过。


## 后续候选路径

N1–N3 已在上方排期：Releases 复用已合并的发布元数据读取，Profile Repositories 复用 Profile 服务与仓库卡片，Packages 先研究。它们不改变首版已确认的 Releases 摘要、Profile Overview 和仓库未设计 Tab 的边界。接口核验入口：[GitHub Releases](https://docs.github.com/en/rest/releases/releases)、[用户与仓库列表](https://docs.github.com/en/rest/repos/repos)、[GitHub Packages](https://docs.github.com/en/rest/packages/packages)。开工时用目标账户和代表性样例分别核对，不把产品草案当作 API 能力证明。

以下按使用路径维护候选清单。不是已批准的首版菜单：

| 路径 | 可独立交付的一步 | 与已有功能的边界 |
| --- | --- | --- |
| 从代码追历史 | 独立 Tags 列表，单次提交的文件差异 | 已有按分支分页的提交历史。后续可复用 PR 差异阅读器，保留返回时选中的提交。 |
| 从仓库找到维护者，再发现项目 | Contributors 完整列表 → Profile；后续是 Stars、Followers/Following | 先贯通已有贡献者摘要、用户主页和仓库入口；个人收藏、关注关系、贡献时间线分别排期。 |
| 从变更看交付结果 | Actions 运行列表与只读结果；Environments / Deployments 的环境和部署记录 | PR Checks、工作流运行、部署记录分别呈现；无权限不报作“没有运行”。重跑、审批与部署另议。 |
| 从提醒找到下一项工作 | Settings、New 与其余通知动作 | 可识别通知和跨仓库搜索已有入口。后续按 N4 确认还需要哪些操作。 |

N4 明确首次试用必须覆盖的操作，随后按 N5 在 Windows 上验收。Releases 和用户仓库列表可并行推进，Packages 先验证可见性与仓库归属。完整贡献者列表、单次提交差异和 Actions 等候独立排期。

## 工作区导航：右侧栏与标签树

两层标签树与顶部标签共享 `TabId`。根节点是仓库或独立页面，仓库中已打开的 Issue/PR 位于第二层。右栏默认收起、宽度为零，开关固定在顶部刷新按钮右侧。展开或拖动时整个主面板让出空间，活动标记位于面板右缘。[标签树](../src/workspace/tree.rs) · [右侧栏说明](right-sidebar.md)

1. 右栏展开/收起、左缘镜像圆头 resize sash、活动行阻尼弹簧背景与立即跳转的 2px 指示条均已接入并遵循 reduced-motion；宽度与左栏独立记忆，完全收起时不渲染分隔线、sash 或隐藏焦点目标。
2. 已与现有顶部标签接通双向选择、关闭、排序同步、手动折叠保持与每账户工作区隔离。独立文件标签仍是后续路由，不将仓库文件树复制进标签树。
3. 右栏顶部保留仅图标的视图切换栏，当前仅包含标签树入口，不添加占位视图。

## 推进方式

建议先打通一条真实仓库阅读链路，再扩展页面。外壳验证与 API/认证核验可以按依赖分别推进；数据模型从第一次请求就携带账户和资源版本，不留到所有页面完成后返工。

下面的 R1–R6 表示能力顺序，不是必须整批完成才能合并的里程碑。每项可拆成多个小 PR，完成验收后直接合入 main；没有依赖的任务无需等待同一行其他工作。负责人已解除首次试跑的单实现者限制，当前按依赖、文件冲突、编译资源与审查积压安排并行，不固定 Agent 总数。阅读批次之后的 N1–N5 见[下一批](#下一批发布物与仓库发现)。

```mermaid
flowchart TD
    B[已有工程与 CI] --> S[R1 外壳与基础会话]
    B --> A[R2 认证与最小数据通路]
    S --> R[R3 真实仓库阅读]
    A --> R
    R --> H[R4 Home 与 Profile Overview]
    R --> I[R4 顶部信息与设置]
    A --> D[细化 H1-H4 与 H7 的最小范围]
    S --> X[R5 已确定的全局入口与动作]
    A --> X
    D --> X
    R --> W[仓库 Issues/PR 列表与详情]
    W --> RD[阅读批次：导航、分页、离线、详情]
    H --> RD
    I --> RD
    X --> RD
    RD --> C[已合入的搜索、仓库历史、状态与侧栏]
    RD --> N1[N1 Releases 阅读]
    RD --> N2[N2 Profile Repositories]
    RD --> N4[N4 试用范围决定]
    A --> N3[N3 Packages 可行性]
    C --> N5[N5 Windows 日常试用与 R6]
    N4 --> N5
    N1 -.被选为试用必需时.-> N5
    N2 -.被选为试用必需时.-> N5
    N3 -.go/no-go 后再排.-> N1
```

R4 各页面可以独立交付；R5 不依赖所有 R4 页面完成。若具体动作涉及某页面或数据类型，只增加那一项依赖。缓存、输入、性能和诊断随各条链路交付，R6 是整体验证，不是第一次处理这些问题。本批交付与 N1–N5 分别见[交付记录](#搜索仓库历史与阅读更新)与[下一批](#下一批发布物与仓库发现)。

## R1：外壳与基础会话

**目标：** 用确定性假数据验证真正的桌面交互，而不先铺满所有业务页面。

- 实现 Windows 自定义标题栏、island、固定导航和仓库 group 的有界独立滚动；复用 Ely 主题与组件组合。**已交付**：见[外壳布局开发日志](devlog/2026-10-22-shell-layout.md)。侧栏受限 resize、收起图标栏/底部菜单、行外活动线与间距调整已合并；当时的审查/验收记录见[侧栏开发日志](devlog/2026-10-25-sidebar-layout.md)，剩余原生交互统一列入 R6，不把历史 PR 的“禁止自动合并”当作当前状态。
- 建立路由、`TabId` 与页面局部状态。先支持打开、切换和关闭；仓库分支/文件、Profile 页面和各自滚动与焦点互不串用。应用会话标签与页内内容 Tabs 分离。**已实现**：`workspace::Workspace` 持有有序会话集合、活动标签与每标签的滚动/焦点/仓库会话状态，打开/复用/切换/关闭、标签条水平滚动与中键关闭见 [基础标签规则](product.md#外壳与导航) 和 [开发日志](devlog/2026-10-23-workspace-tabs.md)；**真实窗口人工验收待完成**。拖拽排序、hover 显示关闭按钮与右侧固定工具栏已按 2026-10-25 反馈实现，同样待人工验收。

- 放置右上角 command palette 入口和底部四入口，先完成焦点、弹出/关闭和路由约定。具体搜索结果由后续选定范围接入。**入口、本地导航结果、焦点返回已交付**；本地 palette 现已包含当前账户已打开的 Issue/PR 标签（编号/仓库/已读标题匹配，选中聚焦原标签，不新建、不跨账户），见[开发日志](devlog/2026-11-29-ux-tab-identity.md)。真实搜索范围仍未接入。
- 首次接入文本输入与阅读控件时验证中文 IME、选择复制、字形回退和 DPI。原型补丁先重现再决定是否采用，不默认整体搬入正式工程。**首次文本输入已出现**；组合态逻辑有测试平台用例，真实 IME 与多 DPI 仍待人工验收。
- 形成最小共享组合：仓库行、元信息、设置行与页面状态显示。由实际复用产生组件，不预建庞大通用 UI 框架。**仓库行、页面外壳与 `SettingsView`（#116）已产生并挂载**；最终设置分类仍待设计。

**验收：** 启动 Home；侧边栏只有仓库区域滚动；能同时打开仓库 A/B 与 Profile 并保持各自状态；窗口拖动、最大化、贴靠、键盘焦点与中文候选确认正常；未设计的详情内容仍留空。

**当前状态：** 启动 Home、只有仓库区域滚动、窗口拖动/最大化/贴靠、键盘焦点与留空页面已在本机真实窗口核验；同时打开仓库 A/B 与 Profile 并保持各自滚动/焦点/仓库会话状态已由 GPUI 测试平台覆盖，但**真实窗口多标签交互与中文候选确认仍待负责人验收**，因此 R1 不能标记完成。

**已确认（负责人 2026-10-23，2026-10-25 修订）：** 基础标签的打开/复用与关闭规则、Home/Settings/全局占位页按路由单例、关闭最后标签回到 Home、最小窗口 880×560 见 [基础标签规则](product.md#外壳与导航)。标签数量不设上限，溢出改用标签条水平滚动（含细的半透明可拖动滚动条、Shift+滚轮与原生水平滚动），取代此前 8 标签预览上限与该条 H6 排除；2026-10-25 又确认了标签拖拽排序、hover/active 才显示关闭按钮与最右侧固定工具栏（先只放禁用的刷新入口），这些也从 H6 排除中移出。H6 其余项（专门溢出菜单、固定标签、拖出新窗口、导航历史、重启恢复）仍排除。账户切换时标签如何处理已于 2026-10-28 确认：每个账户拥有独立标签集合，切回恢复该账户标签；这是进程内内存状态，重启仍从 Home 开始（见 [产品约定](product.md#外壳与导航)）。

## R2：认证与最小数据通路

**目标：** 确认真实数据能按约定安全、可取消地进入 GPUI，建立 R3 必需的最小服务。

- [API 能力表](github-api-capabilities.md) 已由 PR #6 交付，作为接口/权限/分页/缺失情形和刷新限制的输入；研究结果不等于真实集成验证。无法覆盖的需求交回讨论，不悄悄改用网页 Cookie 或内部端点。
- 按已确认的 [PAT 产品登录方案](product.md#登录与未来写能力) 接入 Classic PAT，引导创建、验证身份与权限、系统凭据保存和替换；不建设认证后端。当前先读取，服务边界保留未来写操作的权限判断和写后缓存失效，具体动作另行细化。
- 实现账户元数据、平台凭据引用、活动账户上下文和切换失效机制。多账户保存、单账户活动是基线；不在 UI 或普通数据库保存 token。
- 验证后台执行与 GPUI 的桥接、取消、应用关闭、超时、重试及限流反馈。实际已选 reqwest + Tokio 与 rusqlite 账户目录；具体缓存实现和参数不因这些选型自动确定。
- 建立最小存储版本、可清缓存与用户数据分区、脱敏日志和错误分类。首先只落地仓库链路需要的数据，不一次实现缓存表中所有资源。

**验收：** 应用可识别授权账户并读取最小仓库数据；令牌失效、权限不足、断网和限流不会被显示成有效空列表；切换账户后旧响应不写入新账户的缓存或页面；关闭应用不遗留无归属工作，日志不含凭据。

**当前状态：** 账户目录、系统凭据、真实账户/仓库读取、自动加载和正式 Shell 控制器已由 PR #18/#28/#38 合并；不再描述为“UI 未接入”或“账户元数据未落盘”。每账户 workspace 也已接入。业务内容缓存仍不在这些交付内，真实 PAT 与部分原生交互验收边界见[当前证据表](#当前证据与下一步)。

**已确认：** PAT 为产品登录方式，仓库范围为当前授权下 `/user/repos` 的完整分页可见集合。

**已决定：** 账户切换时的标签处理（每账户独立标签，2026-10-28）。**进入相关实现前仍需决定：** PAT 引导的最小权限清单、授权失效和移除账户后的私有内容策略。特别是私有内容落盘前，必须明确其保留规则。

## R3：完整的真实仓库阅读链路

**目标：** 登录后能从仓库列表进入仓库，选择分支和文件并阅读内容；中间交付也保持启动 Home 的约定。

- 接入完整可分页的仓库列表、namespace 头像、仓库资料和统计；明确已加载页与完整集合的区别。
- 从分支解析本次浏览的提交版本，使提交说明、文件树和正文对应同一快照；不同标签的浏览选择独立，共享可复用数据。
- 实现 README 默认发现、Markdown 阅读、只读源码查看、选择复制及相对资源解析；验证图片和长内容，不从简单样例推断完整 Markdown 覆盖。
- 覆盖空仓库、没有 README、缺失/不可见文件、非文本或过大内容的边界。具体呈现与读取上限在任务规格中选定。
- 按 [缓存策略](cache-strategy.md) 实现这条链路的结构化快照、固定版本内容和头像磁盘缓存；latest 在确认前不冒充当前最新值。

**验收：** 两个仓库标签可以独立切换分支和文件；快速切换时旧响应不覆盖新页面；关闭一个标签不误取消其他标签共享的读取；重新启动后离线可读之前缓存的仓库内容，但不恢复旧标签集合，仍先进入 Home；无缓存、旧版本与真实空数据可区分。

**当前状态：** 固定快照读取、账户作用域 session、reader 和统一 RepositoryPage 已接入正式 Shell，并由本批 `repository-offline` 接入持久缓存：重启后可按最后已知授权读取已缓存摘要、分支、目录、README、正文与图片，历史快照与当前值分开展示。授权撤权在当前 drain 内清空页面（不依赖定时探测），图片按固定 commit 复用。完整验证边界见[正式页面接入](shell-page-integration.md)与[仓库缓存](repository-cache.md)。

**首个内部自用检查点：** 此链路通过后即可内部试用仓库阅读，收集真实数据、输入与性能问题；整套 Windows 日常试用仍按 [N5](#下一批发布物与仓库发现) 的门槛执行。它不代表已完成包含 Home、Profile 等内容的整个首版，也不自动缩减其他保留功能。

## R4：扩展保留的页面和仓库信息

基础账户、查询模型和阅读器可用后，下列任务按接口依赖独立推进。

| 任务 | 范围 | 主要验收 |
| --- | --- | --- |
| Home | 左栏标题 Home：最近参与且有更新的 Issues/PRs；右栏标题 Feed：关注动态 | 依据 [数据范围](product.md#home-与-feed-的数据范围) 明确参与查询；接受 Events 延迟；分页、无活动、刷新和离线旧列表有对应状态 |
| Profile Overview | 资料、个人 README、Pinned/Popular、贡献热力图 | 本人/他人资料、无 README、无 Pinned、长内容均可读；不接入 D5 或 H5 |
| 仓库摘要与 Languages | Releases、Contributors、Languages | Releases/Contributors 在资料后的紧凑摘要区，Languages 在页面底边；窄窗口、内容为空或单项请求失败时仍能阅读文件；不请求或展示 Packages/Environments，不扩张为管理控制台 |
| 全局与仓库 Settings | 经确认的最小设置项目、统一行式风格 | 本地设置重启仍保留；区分本应用偏好与 GitHub 远端设置，不能把本地保存显示成远端成功 |
| Command palette 数据 | 多资源搜索（仓库、用户/组织、Issue、PR、代码、提交）与打开任意可访问仓库，见[本批交付](#搜索仓库历史与阅读更新) | 查询变化取消/淘汰旧结果；结果打开正确会话或已核实外部目标；不做每键全类别请求；离线不冒充已完成实时搜索 |

Feed 已选择 Events API，负责人接受其延迟；负责人 2026-10-30 确认只保留合并 PR、星标仓库、创建仓库三类活动、保持服务顺序，且每条卡片主语必须是当前账户关注的人（合并贡献取 PR 作者，需读 PR 详情确认），初始手动刷新，不自动轮询，也不承诺复刻网站全部 Feed；Follow 两类事件卡片暂缓。Home 查询为 `involves:` + `is:open`、无时间窗口、按 updated 降序；Profile 的公开同名根 README、pins/gist 提示、仅无 pin 才 Popular 与最近一年范围已确认。具体边界统一见[产品约定](product.md#home-与-feed-的数据范围)。

Home、Profile、Repository、Notifications、全局 Issues/PRs 和账户设置均已接入正式 Shell。多资源搜索、仓库历史、Issue 状态、侧栏分组及外置右栏已合入。[本批交付](#搜索仓库历史与阅读更新) · [后续页面及 Windows 试用](#下一批发布物与仓库发现)

**验收：** 保留页面全部使用真实数据入口，不保留假数据冒充已接入；加载、部分失败、权限不足、旧值与离线行为遵循统一约定。远端设置若包含写入，依赖 R5 选定的写操作契约，不绕开权限与失败处理。

## R5：补齐全局入口与选定动作

**已有列表与动作继续使用。** 下表只安排剩余范围；新增入口与动作先确定最小目标，再按依赖交付，不必等待所有 R4 页面。

| 项目 | 需要决定的最小范围 |
| --- | --- |
| H1 Notifications | 已接入收件箱、已确认的通知操作及可可靠识别的 Issue/PR 详情跳转（#105）。其他类型保留原行为，不猜测跳转目标。 |
| H2/H3 全局 Issues/PRs | 已有个人列表、筛选与分页；全局 Issue 与 PR 标题均已可打开对应详情（#106、#110）。仓库列表独立查询；Open/Active/Closed 与状态筛选见[交付记录](#搜索仓库历史与阅读更新)。 |
| H4 New | 实际可创建的资源清单、所需输入、权限与提交结果；入口存在不代表已承诺创建组织等所有动作 |
| H7 远程写操作 | 仓库 Star/Unstar 与 Issue 状态（Backlog/Todo/In progress/In review/Done/Not planned/Duplicate）已在 2026-12-01 确认范围；其他动作（评论、评审提交、合并、标记已读等）仍是候选，不是已批准清单 |

Issue/PR 阅读按上方新顺序规划。阅读已有评论与发布评论是两个交付；有详情入口不代表已批准编辑器、审批或合并操作。

**写操作共同验收：** 仅按确认范围在线执行；服务端结果驱动页面和缓存更新；较旧读取不能盖掉成功写入后的状态；超时后核对是否已生效，不无条件重发。离线草稿和自动重放队列未被纳入本轮。

若这些项目未明确范围，应报告“首版范围仍待决定”，不能把整项视为已完成或暗中排除后宣布首版交付。

## R6：Windows 首版综合验收

在上述列表、详情与 N4 选定的试用必需项就绪后，验证完整用户路径和长期使用质量。无需等待安装包或自动更新系统；通过当前构建和可执行文件验收。R6 是 N5 的验收内容，不以路线图或合成测试替代。

- 从启动 Home、登录/切账户到仓库与全局列表、Issue/PR 详情、多标签与右侧栏导航、搜索、Settings 及 N4 选定的操作，完整走通。
- 各保留数据类型验证离线/重连、权限变化、分页、刷新与缓存清理；清缓存不得删除设置或账户引用。重启可用的内容缓存与 H6 的会话恢复分开验证。
- 在真实 Windows 窗口验证多 DPI、跨屏、中文 IME、文本选择、焦点恢复、长列表、长 README、频繁切换及标签关闭后的资源释放。
- 记录启动、交互延迟、滚动、内存、图片资源、网络次数和磁盘占用的可复现条件。性能基线从 R1/R3 开始采集，再确定预算；当前首份 Windows 阅读路径基线见 [Windows 阅读路径基线](windows-reading-baseline.md)（含冷/暖重开、长文档与分页、9 标签内存与隔离磁盘占用），大图专项记录见 [README 原图性能日志](devlog/2026-11-12-reader-image-performance.md)。不凭截图宣布“丝滑”，也不把 Debug 与未来其他构建模式的结果混比。
- 检查依赖/字体许可证、脱敏诊断、存储版本升级和错误后的可恢复性。H8 延后不等于可以损坏持久数据。
- 当最新提交的 CI、代码审查和相关真实交互验收均通过，并且保留项没有未决范围时，记录首版交付证据。现有合并规则按每个 PR 执行，不等到此处才开始审查。

## 任务边界与可并行部分

| 工作线 | 可以独立推进的内容 | 需要协调的交点 |
| --- | --- | --- |
| 外壳与体验 | Windows 窗口、island、基础会话、字体/IME 实验 | 路由、`TabId`、应用入口、统一主题 |
| 认证与数据 | API 能力核验、凭据、请求执行与取消、存储实验 | 账户上下文、业务模型、缓存键和错误模型 |
| 内容阅读 | Markdown/源码控件、图片与大内容边界，可先用 fixture | 固定版本资源标识、共享内容服务 |
| 页面 | Home、Profile、仓库摘要/Releases、Settings，接口稳定后分别接入 | 共享组件和领域类型，避免各页面自建网络/SQL 路径 |
| 工程支持 | 派发上下文、审查信号核验、CI 与诊断改进 | 只解决实际交付阻力，不先建设常驻调度平台 |

每个任务一个有效写入者、独立 worktree/PR。共享接口先明确最小数据与错误契约；依赖任务可以先基于 fixture 开发视图，但完成状态必须注明真实数据是否已经接入。不按阶段建立长期集成分支，不为并行而同时修改相同入口。

## 后续任务的进入条件

具体当前优先级与依赖见[下一批：发布物与仓库发现](#下一批发布物与仓库发现)，这里只保留进入条件，避免旧建议覆盖已交付事实：

- shell-pages、账户控制器、Home/Feed 与 Profile Overview 的正式路由已经接通，不再作为待办进入条件；未批准的 local-only 方案不自动成为依赖。
- 首次试用从已集成的搜索、仓库发现、Issue/PR 阅读与侧栏导航开始，按[Windows 清单](#windows-日常试用issuepr-阅读清单)记录结果。
- N1 进入实现前确认 Release 详情、附件与正文图片边界和缓存键；复用现有 `fetch_releases`，不新增发布写操作。
- N2 进入实现前确认本人/他人的仓库端点、owner 过滤与缓存范围；不把协作者或组织成员仓库算作拥有。
- N3 必须先完成 API 归属与权限核验；失败即记录阻塞，不先做占位页面。
- N4 已确定先完成阅读，发表普通评论和创建 Issue 排在试用后。其余 Settings、通知交互和远端动作逐项决定。
- N5 按试用清单与 R6 执行；N1–N3 与当前批次不自动成为试用门槛。

近期还需决定是否在试用前读取行内评审线程，以及哪些写操作、搜索与设置项是试用必需的。PAT 权限引导和缓存参数结合所选能力细化；私有内容撤权/移除遵循现有 C1–C5，仍需端到端验证。

## 维护方式

范围变化先更新 [产品约定](product.md)，再调整本路线图的依赖与验收。实现结论更新对应主题及任务开发日志，引用实际 PR/源码；只有验收证据充分时才把任务标为完成。CI 构建成功、页面截图、模拟数据通过和真实产品可用分别记录。

后续候选见[后续候选路径](#后续候选路径)：先记录用户路径与依赖，再结合使用反馈确定批次。开发路线图不能替代任务授权，也不能恢复已排除的功能。
