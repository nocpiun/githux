# Githux UI 设计规范

更新：2026-12-02。本文以当前 `main`（基线 `d47fc32`）正式 Githux Windows 应用（Rust + GPUI 0.3.10 + Ely）为样本提炼，供后续界面设计、实现与 PR 评审共同遵循。

> **审阅状态**：本规范初稿处于 **Draft / Pending**，待负责人逐节审阅并拍板。文中清晰区分三类条款：
> - **【已实现事实】**：当前 `main` 源码与自动化测试已落地、可按路径复查的组件、token 与几何；源码/测试通过不等于真实 Windows 原生视觉已验收（见 [LESSONS L002](../LESSONS.md#l002模拟验证要写清边界)）。
> - **【负责人刚确认方向】**：负责人近期明确敲定的设计方向；新开发按此执行，存量分叉按独立任务收口。
> - **【待审规则】**：由当前样本与教训提炼的统一标准提案或细则选项，待负责人审阅定夺。

---

## 0. 适用范围、冲突处理与语汇转译

### 0.1 适用范围与单一维护位置

本规范负责跨页面、跨组件的视觉、交互、几何、动效与数据呈现约定。各子系统的深层实现细节仍留在其权威主题文档中，本文只通过链接引用，不复制第二套技术契约：

- 主题 token 与阴影：[正式深色主题](theme.md)
- 左右侧栏：[侧边栏布局与交互](sidebar-layout.md)、[右侧栏](right-sidebar.md)
- 滚动条与滚轮运动：[统一滚动与滚动条](scrolling.md)
- 字体资产与构建：[字体清单](../assets/fonts/README.md)
- 页面挂载与生命周期：[正式页面接入](shell-page-integration.md)
- 缓存与离线授权：[缓存策略](cache-strategy.md)

### 0.2 新需求与规范冲突时的处理流程【待审规则】

当新需求、上游 GitHub API 返回形态或实现方案与已批准规范冲突时，Agent **不得**静默破例、照搬 API 字段名充当 UI 呈现，或擅自修改规范绕过约束（见 [L017](../LESSONS.md#l017新页面不得把-api-字段直接变成产品展示)）。应按以下三步上交负责人定夺：

1. **指明具体冲突**：写出涉及的规范章节/条款、共享控件路径与本次需求的差异点；
2. **说明理由与证据**：列出产品体验、上游 API 约束或技术边界依据（附实测或源码路径）；
3. **给出可选方案与代价**：提供 2–3 个清晰方案（例如「沿用规范调整交互」「扩展共享控件」「作为明确例外登记」）。

**负责人最新明确指令始终优先于本规范旧条款。** 裁决落地后，同一或后续交付同步回写本规范与所属主题文档。

### 0.3 GitHub 参照的本项目语汇转译【已实现事实 / 待审规则】

Githux 借鉴 GitHub 网页的信息架构与语义（状态色、语言色、Markdown 排版、标签语义），但**不是网页壳**，而是桌面原生应用。设计与评审时须完成如下语汇转译：

| GitHub 网页参照 | Githux 桌面原生语汇 | 典型源码与文档依据 |
| --- | --- | --- |
| 浏览器标签页 + 网页顶部导航 | 两层独立导航：island 顶部**应用级会话标签条**（`Session Tabs`，管理多资源会话）+ 页内**横向内容标签条**（`Content Tabs`，管理单页分区） | `src/ui/tabs.rs`、`src/ui/content_tabs.rs` |
| 网页顶栏搜索框 + 快捷跳转 | 顶栏右上固定按钮入口（`SearchEntry`）唤起应用级 **Command Palette / 全局搜索**（本地命令 + 分类远端搜索 + 直接打开 `owner/repo`） | `src/ui/chrome.rs`、`src/ui/palette.rs` |
| 网页全局抽屉 / 侧边仓库栏 | 可调宽、可收起为图标轨的**左栏**（固定导航 + 按账户 `Pinned → Your repositories → 组织 → 其他个人` 分组仓库 + 固定账号与工具底栏） | `src/ui/sidebar.rs`、`docs/sidebar-layout.md` |
| 浏览器多标签找回 | 可选展开的**右侧工作区标签树**（最多两层：独立页/`owner/repo` → 该库已打开的 Issue/PR 标签），仅投影当前账户内存会话 | `src/ui/right_sidebar/`、`docs/right-sidebar.md` |
| Primer 卡片盒与外框阴影 | Ely **四级平面阶梯**（`window / page / raised / well`），正文与阅读面自然融合；仅真正浮于内容之上的表面使用投影 | `src/ui/surface.rs`、`src/ui/elevation.rs` |
| Octicons + Primer 状态/标签色 | Ely Lucide 图标 + `work_item_visuals` 双主题语义色 + 固定修订 **GitHub Linguist** 语言色表 | `src/ui/work_item_visuals.rs`、`src/ui/repository_overview/language_colors.rs` |
| 网页 `Updated / Read / Unread` 文本与原始时间戳 | 背景/圆点/字重多信号表达状态；共享相对时间格式化（tooltip/aria 保留精确 RFC3339） | `src/ui/notifications/mod.rs`、`src/ui/relative_time.rs` |
| 网页混杂分页条 / Load more | 按列表性质二选一：**滚底追加**（连续阅读/动态流）或**页码分页**（需跨页定位/技术边界），不采用手动 `Load more` 混合模式 | 见 [§9 分页与续读](#9-分页与续读策略) |

---

## 1. 共享控件与单一权属总表

【已实现事实 / 待审规则】开工前必须先核查下表；同类控件严禁在页面模块内复制第二份实现（见 [L017](../LESSONS.md#l017新页面不得把-api-字段直接变成产品展示)）。若共享控件缺少能力，应在其唯一权属模块扩展并覆盖所有消费方。

| 职责域 | 唯一权威源码路径 | 主要消费方 | 禁止行为 |
| --- | --- | --- | --- |
| 深色主题 palette 安装 | `src/app/theme.rs` | 全应用启动与明暗切换 | 局部硬编码深色灰阶或引入第二套强调色 |
| 四级表面阶梯 | `src/ui/surface.rs` | Shell、Home/Feed、各正式页 | 页面自行混用 `bg`/`surface` 导致背景不一致 |
| 项目自绘投影 | `src/ui/elevation.rs` | `sidebar-toggle`、`tab-drag-ghost` | 任意元素私自 `.shadow(...)` 或写死黑色投影 |
| 外壳与三栏几何常量 | `src/ui/geometry.rs` | 顶栏、左右侧栏、island、会话标签条 | 在单个视图内另写侧栏/island 像素常量 |
| 正式页面内容留白与标题行 | `src/ui/page_layout.rs` | Home、Notifications、全局/仓库工作条目页 | 各页自定 gutter/top/bottom 导致标题起线漂移 |
| Island 圆角裁切与描边 | `src/ui/island.rs` | Shell 主内容区 | 仅靠 `rounded().overflow_hidden()` 截断贴边子元素或用 `transparent_black()` 重绘边框 |
| 通用行交互态（hover/press/focus） | `src/ui/interaction.rs` | 列表行、可点击项 | 让 hover 与 active 共用同一底色，或漏预留 1px 透明边框 |
| 页内横向 Underline Tabs | `src/ui/content_tabs.rs`、`src/ui/tab_underline.rs` | 仓库页 Tabs、PR 详情 Tabs、Settings 窄屏 Tabs（Profile Tabs 待收口） | 再造第三套 pill/下划线 tab 条，或给 underline tab 涂 hover 底色 |
| 应用级会话标签条 | `src/ui/tabs.rs` | Shell island 顶部 | 压缩标签宽度、换行、给会话标签加彩色焦点框 |
| 侧栏弹簧活动底与边缘指示条 | `src/ui/sidebar_active.rs` | 左栏导航/仓库、右栏标签树 | 为右栏或新侧栏复制第二套弹簧状态机 |
| 工作条目共享行 | `src/ui/work_item_row.rs` | Home、全局 Issues/PRs、仓库 Issues/PRs | 为单页重写一套 Issue/PR 行组件 |
| 状态图标/徽章、GitHub 标签与 Issue Type | `src/ui/work_item_visuals.rs`、`src/ui/work_item_chips.rs` | 工作条目列表、Issue 详情、PR Conversation | 用 `chart` 色冒充 Completed/Merged 语义紫，或直接用未适配原始 hex |
| 反应胶囊 | `src/ui/reaction_chips.rs` | Issue 详情、PR Conversation 正文与评论 | 另写独立 emoji 计数样式 |
| 静态计数/角色徽章 | `src/ui/badge.rs` | 仓库 Tabs、评论作者身份、Releases 等 | 手拼不同圆角/高度的胶囊 |
| 详情时间线轨道与节点 | `src/ui/detail_timeline.rs`、`src/ui/detail_timeline/*` | Issue 详情、PR Conversation | 在页面内散写时间线竖线或节点样式 |
| 紧凑状态（loading/failed/cached/retry/empty） | `src/ui/compact_status.rs` | 文件树、概览、列表页头、Profile 可选区 | 用 warning 三角表达空态，或给可选缺失画大错误卡片 |
| 头像与离屏空 mask 防护 | `src/ui/avatar.rs`、`src/app/avatar.rs` | 左栏账号/仓库、时间线、概览贡献者、Profile | 直接用裸 `gpui::img` 或外层 `rounded_full` 而不给图片节点设圆角 |
| 自带 UI 字族的 Tooltip | `src/ui/tooltip.rs` | 全局所有 tooltip | 直接调用裸 `Tooltip::text(...)` 导致退回 `.SystemUIFont` |
| 等宽/代码表面 CJK 分段 | `src/ui/script_runs.rs` | 源码、PR diff、Markdown 代码、提交标题、分支胶囊 | 等宽文本只设 `mono_family` 让 Windows 退回微软雅黑 |
| 统一滚动条与滚轮平滑 | `src/ui/scroll/**` | 标签条、左右栏、各列表、阅读器、Palette | 自绘第二份 scrollbar/fade/easing，或把首尾留白放在 viewport 之外 |
| 相对时间格式化 | `src/ui/relative_time.rs` | Home、Notifications、工作条目、Releases 等 | 直接把 RFC3339 原始字符串暴露给正文 |
| 仓库语言权威色表 | `src/ui/repository_overview/language_colors.rs` | 仓库底边语言条 | 用语言名哈希映射 `theme.colors.chart` |
| 源码与 Markdown 阅读器 | `src/ui/reader/**` | 仓库文件/README、Profile README、Issue/PR 正文与评论、Releases 说明 | 删掉宿主固定高度却不启用 `MarkdownLayout::Flow` / `FlushFlow` |
| 页码分页器 | `src/ui/work_list_pager.rs` | 全局及仓库 Issues/PRs 列表 | 在连续阅读流中滥用页码器，或私自拼凑手动 `Load more` 混合模式 |

---

## 2. 窗口、外壳与三栏几何

### 2.1 窗口尺寸与自定义标题栏【已实现事实】

- **窗口默认与最小尺寸**（`src/app/mod.rs`）：启动居中 `1280×820`，最小 `880×560`。所有页面和三栏组合都必须在 `880×560` 下完整可用、不发生内容越界或不可达。
- **标题栏结构**（`src/ui/chrome.rs`、`src/ui/geometry.rs`）：
  - 内容行高 `TITLEBAR_CONTENT_HEIGHT = 32px`，上下对称留白 `TITLEBAR_PADDING = 8px`（典型总高 `48px`），**底边不画分隔线**，背景为 `surface::window`（`colors.bg`）。
  - 左侧品牌字样 `Githux` 使用 `TextSize::Md`；右侧为固定搜索入口 `SearchEntry`（`300×28px`，`Radius::Md`，实为按钮而非文本输入框，带 `Ctrl+K` 提示）；中间空白承载系统非客户区拖动与双击最大化。
  - **Windows 原生按钮**：使用 Windows App SDK Tall 模式系统绘制按钮，按钮区不加额外 padding，高度随系统 Height 按 DPI 换算，island 从该行下缘起始；SDK 失败回退标准 DWM，测试平台保留自绘回退。非 Windows 保留系统标题栏边框，但仍绘制统一的品牌与搜索入口（见 [L004](../LESSONS.md#l004跨检查平台的行为不能挂在平台分支上)）。

### 2.2 左栏、Island 与右侧工作区栏【已实现事实】

三栏共享单一常量表（`src/ui/geometry.rs`）：

| 区域 | 关键常量与已实现行为 |
| --- | --- |
| **左栏**（`src/ui/sidebar.rs`、`sidebar_state.rs`） | 默认展开 `232px`，用户可调 `160–360px`（`SIDEBAR_MIN_WIDTH = 160`、`SIDEBAR_MAX_WIDTH = 360`）；同时受 `SIDEBAR_CONTENT_MIN_WIDTH = 600px` 约束（`880px` 窗最多 `265px`）。收起态宽 `56px`（`28px` 方形控件槽 + `8px` 左内缩，右侧由 `ISLAND_GAP = 8px` 补齐对称）。拖动滞回停靠带 `128–160px`（`SIDEBAR_DRAG_COLLAPSE_THRESHOLD = 32px`）；底栏四入口在 `160 + 24 = 184px` 以下锁存为紧凑 `More` 按钮防抖动。 |
| **主区域 Island**（`src/ui/island.rs`） | 与窗口右/底缘间隔 `ISLAND_INSET = 7px`，与左栏间隔 `ISLAND_GAP = 8px`，圆角 `ISLAND_RADIUS = 6px`，外框 `ISLAND_BORDER_WIDTH = 1px`。外包 `RoundedClip` 在子元素绘制后擦除四角圆弧外像素并重绘单一 1px 圆角框，且框的透明底色必须为 `border_color.opacity(0.0)` 而非 `transparent_black()`，防止 GPUI 0.3.10 片段着色器在浅色模式圆角边缘混出黑灰缝。 |
| **右侧工作区标签树栏**（`src/ui/right_sidebar/`） | 默认收起宽 `0px`（不留图标轨、分隔缝、热区或 Tab 停靠点）；开关固定于会话标签条最右、紧跟刷新按钮。展开默认 `280px`，可调 `180–420px`，优先保留 island `540px` 内宽；在 `880px` 最小窗下仍与整个 island 并排推挤（不做窄窗浮层），一并调整应用标签条、页头与正文宽度。顶部为 `34px` 仅图标视图栏，行高 `28px`，二级子项缩进 `20px`。 |

### 2.3 拖拽分隔带（Sash）统一契约【已实现事实】

左栏右缘、右栏左缘与 PR Files changed 导航栏分隔线共用同一套视觉与交互语言（见 `src/ui/geometry.rs`、`src/ui/right_sidebar/render.rs`、`src/ui/pr_files/navigator.rs`）：

- **命中与视觉**：`8px` 宽指针命中带（`SIDEBAR_RESIZE_HIT_WIDTH`），内含 `5px` 宽圆头胶囊指示条（`SIDEBAR_SASH_WIDTH = 5px`，半径 `2.5px`），色取 `colors.fg_muted`。
- **锚点与高度**：左右侧栏 sash 紧贴 island 外框（0px 绘制间隙），纵高严格等于 island 外框（不伸入标题栏或窗口底留白）；PR Files changed 保留 1px 常驻 `colors.border` 发丝线，悬停/拖动时在其上居中浮现 5px 圆头胶囊。
- **左栏收起圆按钮**：`24px` 圆形 `sidebar-toggle` 水平居中于 island 左边框线，垂直居中于 island 高度中点，位于 sash 上层且独立命中（点击不触发 resize）。

### 2.4 正例与反例

- **正例**：`src/ui/island.rs:165-172` 使用 `self.border_color.opacity(0.0)` 绘制圆角边框且避免双层叠加，确保 100%/125%/150% DPI 浅色圆角无暗缝；`src/ui/right_sidebar/render.rs` 镜像左栏 sash 与 island 零间隙。
- **反例**：仅在主内容区写 `.rounded(px(6.0)).overflow_hidden()` 而不走 `RoundedClip`——GPUI 0.3.10 的 `ContentMask` 仅支持矩形，会导致底边贴齐的仓库语言条画出方角突破圆弧；或在 `Platform::Windows` 分支里隐藏跨平台已确认功能（如搜索入口，见 [L004](../LESSONS.md#l004跨检查平台的行为不能挂在平台分支上)）。

---

## 3. 表面层级、投影与浮层

### 3.1 四级表面阶梯【已实现事实】

由 `src/ui/surface.rs` 统一映射到 Ely 语义 token，自动跟随深浅双主题：

| 级别 | 辅助函数 | Token | 适用对象 |
| --- | --- | --- | --- |
| 0. 窗口地面 | `surface::window` | `colors.bg` | 自定义标题栏、左右侧栏底色 |
| 1. 页面主面 | `surface::page` | `colors.surface` | Island 与全部挂载页面的主背景（Home、Notifications、Profile、Repository、Settings 等） |
| 2. 轻抬升面 | `surface::raised` | `colors.overlay` | 明确高于页面底的内容容器（如未选中的 Feed 卡片）、弹出菜单/浮层面板 |
| 3. 下沉井 | `surface::well` | `colors.sunken` | 凹陷于阅读面之下的区块（如 Feed 详情内嵌区、代码块/下沉槽） |

**平面优先原则**：列表行、页头、标签条、分区卡片与设置表单块保持平面，靠间距、1px `colors.border` 发丝线与中性底色分层，不把平铺内容做成一叠浮动卡片。

### 3.2 投影极简清单【已实现事实】

投影只属于真正跨在另一层内容之上的表面。项目自绘投影的唯一入口是 `src/ui/elevation.rs`（`elevation::attach`），统一取 Ely `Elevation::Floating`：

- **允许项目自绘投影的两处**：`sidebar-toggle`（跨在侧栏与 island 缝上的 24px 圆按钮）、`tab-drag-ghost`（拖动中悬浮于标签条之上的预览标签）。
- **Ely 内建浮层各自持有一层**（不得再叠第二层）：Command Palette 卡片使用 `Elevation::Modal`（`src/ui/palette.rs:692`）；侧栏 `More` 菜单、所有 `Tooltip` 与 `Select` 下拉使用 `Elevation::Floating`。
- **禁用 `Elevation::Raised` 作为小控件投影**：150% DPI 原生实测显示 `Raised` 在 24px 控件周边仅改变 1–2 个灰阶，肉眼不可见（见 [theme.md](theme.md#阴影与浮层)）。

### 3.3 模态弹窗与弹出菜单契约【已实现事实】

- **应用级模态弹窗**（参考 `src/ui/settings/accounts.rs:573` 的 Add account / Replace PAT 弹窗）：使用 Ely `Dialog`，自带全窗 scrim 与焦点陷阱；`Esc` 取消关闭；关闭后焦点返回原触发按钮；重新打开必须清理上一次未提交的输入与错误提示。
- **弹出菜单**（参考 `src/ui/sidebar.rs` 的收起态 `More` 菜单）：面板使用 `colors.overlay` + `colors.border` + `Elevation::Floating`；打开后焦点迁入，方向键移高亮、Enter/Space 执行、`Esc` 关闭并归还焦点至触发器；配透明 dismissal shield 阻止外点穿透背后页面；窗口 resize/maximize/侧栏展开收起立即关闭菜单。

### 3.4 正例与反例

- **正例**：`src/ui/elevation.rs` 统一按当前主题 `palette.shadow` 取色，且单测断言深浅两模式阴影不相等、不叠加双层；`src/ui/settings/accounts.rs` 表单与列表之间用独立 1px `divider` 元素，关闭表单时不残留双边框。
- **反例**：为每个工作条目行、概览卡或 Tab 条加 `.shadow(...)`；或像旧版 tab ghost 一样手写固定黑色 `0,4,12` 投影导致浅色主题发脏。

---

## 4. 间距、对齐与光学几何

### 4.1 正式页面内容几何【已实现事实】

挂载在 island 内的列表/流式页面共享 `src/ui/page_layout.rs`，避免各页标题起点和列表边距漂移（见 [L017](../LESSONS.md#l017新页面不得把-api-字段直接变成产品展示)）：

| 常量 | 数值（logical px） | 角色说明 |
| --- | ---: | --- |
| `PAGE_GUTTER` | `16` | 页面左右主内边距（与 Home `px_4` 一致），列表行底色起点落在此处 |
| `PAGE_HEADER_INSET` | `8` | **仅标题行**在 gutter 内的额外左内缩（与 Home 列头 `px_2` 一致），使标题文字与列表内文字齐平；不得连带把列表或空态向右多推 8px |
| `PAGE_TOP` | `16` | 页面首行内容上方留白 |
| `PAGE_BOTTOM` | `8` | 内容末尾必需呼吸留白（必须归属滚动内容，不能变成视口外遮挡带） |
| `PAGE_HEADER_HEIGHT` | `40` | 页面标题行统一高度 |
| `DETAIL_COLUMN_MAX_WIDTH` | `920` | Issue 详情、PR Conversation、Releases 等阅读详情列最大宽（`src/ui/work_item_chips.rs`） |
| `COMMENT_BODY_VERTICAL_PADDING` | `16` | 详情评论正文卡片上下内边距（`src/ui/work_item_chips.rs`） |

### 4.2 滚动视口、内容留白与尾侧通道【已实现事实】

遵循 [统一滚动与滚动条](scrolling.md) 的几何归属：

- **独立尾侧通道（`LIST_BAR_LANE = 8px`）**：Home/Feed、全局 Issues/PRs 与 Notifications 的纵向列表在滚动条之前结束真实行宽，行选中/未读底色与链接不与滚动条重叠；通道在滚动条隐藏时**持续保留**，防止淡入淡出触发文本重排和虚拟列表重测。
- **尾侧可见间隙**：普通内容区 `Placement::overlay(1.5, 8.0)`（3px 线距行边缘 3.5px、距容器外缘 1.5px、完整 8px 命中区向内展开）；仓库文件树与仓库 PR 列表为 `overlay(2.5, 8.0)`；应用级会话标签条在预留的 `TAB_SCROLLBAR_BAND`（`5px`）中使用 `Placement::BAND`。
- **首尾呼吸留白归属滚动内容**：GPUI `List` / `uniform_list` 的原生裁切边界即自身 bounds。页面起止留白（如 `PAGE_BOTTOM = 8px`、文件树上下 `7px`、Home 标题下方 `8px`）必须通过 `ContentInsets` / `InsetListTarget` / `with_trailing_overdraw`（`src/ui/scroll/content_insets.rs`）归入可滚动内容，**严禁**在外层 wrapper 留固定空白把内容在中段滚动时提前裁断。

### 4.3 行内对齐与光学补偿原则【已实现事实】

教训 [L017](../LESSONS.md#l017新页面不得把-api-字段直接变成产品展示) 证实：仅写 `.items_center()` 不足以保证视觉对齐。实现与评审必须核对真实几何：

1. **混排显式锁定行盒**：GPUI 默认按每个 text run 的字体度量计算行高，导致 `Google Sans Code`（如 `#number`）与 `Githux UI`（仓库名/标题）测出不同行盒。混排单行必须显式指定统一 `line_height`（如 `work_item_row.rs` 显式设标题 `body * 1.5`、元信息 `tiny * 1.5`）。
2. **Noto Sans SC 光学补偿**：`Githux UI`（Noto Sans SC）实际字形墨迹略偏行盒下方。共享工作条目行（`WORK_ITEM_ROW_HEIGHT = 56px`）使用 `pt(7.0) / pb(9.0) / gap(3.0)` 与 `justify_center` 保持两行内容与选中底色上下光学平衡，避免“上紧下空”。
3. **跨容器纵轴对齐**：
   - 左栏分组标题起点固定为 `SIDEBAR_PADDING + 8 = 16px`；
   - 左栏固定底栏分割线与行背景共用同一水平 lane（左距客户区 8px、右距 island 留 `ISLAND_GAP = 8px`），在可见侧栏宽度内左右对称，上下留白各 `FOOTER_DIVIDER_SPACE = 8px`；
   - 右栏无子项的仓库行省略折叠箭头槽位，并对齐独立页（如 `Settings`）的内边距，使文件夹图标与独立页图标落在同一纵轴上（`src/ui/right_sidebar/render.rs`）；
   - 工作条目第二行元信息左内缩 `icon_size(Sm) + 0.5rem`，与第一行标题文字起点垂直齐平（`src/ui/work_item_row.rs:332`）。
4. **胶囊紧凑密度**：
   - 共享 GitHub 标签胶囊：`px(6.0)`，高度 `control_height(Sm) * 0.78`，`max_w(240)`，全圆角（`src/ui/work_item_visuals.rs`）；
   - 共享反应胶囊：`py(4.0) px_2`，`gap_1`，统一 `line_height(xs * 1.4)`，全部反应等高、大数字只加宽自身、窄宽整颗换行（`src/ui/reaction_chips.rs`）；
   - 详情实心状态徽章：`px_2`，高度 `control_height(Sm) * 0.85`，全圆角（`src/ui/work_item_visuals.rs`）。

### 4.4 正例与反例

- **正例**：`src/ui/work_item_row.rs:325-332` 与 `596-604` 显式行高 + `pt(7)/pb(9)` 光学平衡；`src/ui/reaction_chips.rs` 在深浅双主题用真实 bounds 回归验证上下留白对称（±0.5px）。
- **反例**：旧版 Notifications 用 `pt_1` 硬凑图标与标题对齐、或旧版 PR #71 用 72px 固定行高配顶部堆叠让下方留出 21px 空带、或在 `List` 上直接加横向 padding 企图避让滚动条（该版本 `List` 仍按全宽测量行）。

---

## 5. 双主题与语义色彩体系

### 5.1 主题模式与安装机制【已实现事实】

- **深色主题（启动默认）**：负责人选定的 **Geek Neutral**，唯一定义在 `src/app/theme.rs`。启动经 `Theme::set_palette(Mode::Dark, Some(geek_neutral()), cx)` 与 `Theme::set_mode_now(Mode::Dark, cx)` 安装，保证首帧即为最终色彩、无启动闪烁。
- **浅色主题**：沿用 Ely 原生 `Palette::light(false)`。
- **切换行为**：侧栏 `Theme` 入口调用 `Theme::set_mode` 淡入切换；不改变 `font_family`/`mono_family`、不导航、不丢页面状态；Windows 原生标题栏每次切换即刻从 `Theme::palette()` 同步背景与前景。实验候选切换器与主题持久化目前不在首版产品范围。

### 5.2 Geek Neutral 核心色阶与继承边界【已实现事实】

完整 25 项核心 token、13 项 `syntax`、8 项 `chart` 与 16 项 `ansi` 见 [正式深色主题](theme.md#取代与继承)。设计与评审的核心约束如下：

- **无彩单调灰阶**：`sunken (#141414) < bg (#191919) < surface (#202020) < overlay (#262626) < hover (#2c2c2c) < active (#333333)`，严格满足 `R == G == B`，相邻层级同通道差 ≥ 4/255，确保层次清晰不发暖发紫。
- **文字权重递减**：`fg (#ededed) > fg_muted (#b8b8b8) > fg_subtle (#9e9e9e) > fg_disabled (#525252)`。
- **克制的无彩 Accent**：`accent (#f3f1f0)`、`accent_hover (#d9d7d5)`、`on_accent (#252525)` 刻意继承 Ely 深色无彩值，供页内 Tab 下划线、Feed “Read more” 与主按钮使用，**不引入紫色等第二主强调色**。
- **蓝系交互信号与终端语义色**：`link (#6cb6ff)`、`focus (#4d9fff)`、`selection (#4d9fff4d)`；`success (#3fb950)`、`warning (#e3b341)`、`danger (#ff6b6b)`、`info (#58a6ff)` 及各自 `*_subtle` 暗底。

### 5.3 工作条目语义状态色与对比度【已实现事实】

统一由 `src/ui/work_item_visuals.rs` 托管，严禁页面自拼状态色：

| 状态 | 列表图标 Ink（`state_ink`） | 详情实心徽章底色（深色 / 浅色） | 徽章文字与图标 |
| --- | --- | --- | --- |
| `Open`（含 Backlog/Todo/In progress/In review） | `colors.success` | `#238636` / `#1a7f37` | 白色 `#ffffff` |
| `Completed`（Issue）/ `Merged`（PR） | 独立语义紫 `#ab7df8`（深）/ `#8250df`（浅） | `#8957e5` / `#8250df` | 白色 `#ffffff` |
| `Closed`（未合并 PR） | `colors.danger` | `#da3633` / `#cf222e` | 白色 `#ffffff` |
| `Draft` / `Not planned` / `Duplicate` | `colors.fg_muted` | `#6e7781` / `#6e7781` | 白色 `#ffffff` |
| `Unknown`（未知或未上报状态） | `colors.fg_muted` | 主题中性 `colors.hover` | `colors.fg_muted` |

- **对比度底线**：详情实心徽章白字在底色上 WCAG 对比度 ≥ 4.5:1；列表状态图标在 `surface`/`hover`/`active` 上 ≥ 3.0:1（语义紫 ≥ 4.2:1）。
- **语义独立性**：Completed/Merged 紫色必须独立于装饰性 `chart[4]` 和单色 `accent`；未知状态用中性 `hover` 底 + `fg_muted` 字，与 Draft/Not planned 实心灰底区分，绝不把未知状态折叠成 Open 或 Closed。

### 5.4 动态数据色与权威上游色【已实现事实】

- **GitHub 标签与 Issue Type 色**（`label_chip_colors` in `src/ui/work_item_visuals.rs`）：保留上游 6 位 hex 色相，分别生成低透明背景（深色 0.16 / 浅色 0.14）与描边（深色 0.38 / 浅色 0.34），并对前景文字亮度迭代修正，确保在合成后的 `surface` 上满足 **WCAG AA ≥ 4.5:1**；无色或非法 hex 退回中性 `hover / border / fg_muted`。
- **仓库语言条**（`src/ui/repository_overview/language_colors.rs`）：使用固定修订的 **GitHub Linguist** 权威色表；未声明颜色或未知语言退回中性色条。**严禁**用语言名哈希映射到 `theme.colors.chart`（见 [L029](../LESSONS.md#l029语义颜色必须取上游权威数据不能用本地哈希近似)）。
- **透明头像/Bot 徽标衬底**（`image_backing` in `src/ui/avatar.rs`）：已加载图片与 Bot 占位统一使用无彩中性衬底（深色 `colors.active` / 浅色 `colors.hover`），保证纯黑或纯白透明 logo（如 Bot 图标）在双主题下均清晰和谐。
- **通知未读信号**（`src/ui/notifications/mod.rs`）：已读行保持页面底色 `colors.surface`；未读行以**行底微染色 + `info` 色圆点 + 标题加粗**三信号同步表达，不堆叠 `"Read"` / `"Unread"` 纯文本。

### 5.5 正例与反例

- **正例**：`src/ui/work_item_visuals.rs` 为 14 组极端 GitHub hex（含 `#000000`、`#ffffff`、`#fbca04`）在深浅双主题校验 WCAG AA ≥ 4.5:1；`src/ui/settings/accounts.rs` 避免使用对比度仅 1.6:1 的不可读组合。
- **反例**：拿 `chart[4]` 混 25% `fg` 画深色 Merged 图标（发白失真）；或拿哈希色充当 Rust/TypeScript 语言色；或给未读通知只写一行 `Unread` 文本。

---

## 6. 字体体系、代码回退与排版节奏

### 6.1 私有捆绑字族与 Windows 回退边界【已实现事实】

资产与构建清单见 [assets/fonts/README.md](../assets/fonts/README.md)：

- **UI 主字族**：私有注册的 **`Githux UI`**，直接衍生自 `Noto Sans SC`（2.004-H2），内嵌真实 **400 / 500 / 600 / 700** 四个静态正体字重（共 30,890 映射），同时覆盖拉丁、数字、标点与简体中文，不依赖操作系统安装 Noto，也不用合成粗体。
- **代码/等宽字族**：内嵌 **`Google Sans Code`**（v7.001），覆盖拉丁、数字与 ASCII 代码标点（不含 CJK 字形）。
- **为什么需要显式回退路由**：GPUI 0.3.10 在 Windows 上构造 `FontFallbacks` 时仅查询操作系统字库，无法自动回退到应用私有注册的 `Githux UI`。若等宽文本只设置 `.font_family(theme.mono_family)`，中文和全角标点会被 DirectWrite 退回微软雅黑等系统字体。

### 6.2 代码/等宽表面 CJK 路由规范【已实现事实】

所有**可能包含 CJK 字符或全角标点**的等宽表面，必须统一经 `src/ui/script_runs.rs` 切分：

- 按 **grapheme cluster** 边界拆分为 `Script::Code`（保持 `Google Sans Code`）与 `Script::Ui`（路由至 `Githux UI`），绝不拆断组合音标、emoji 修饰符或 ZWJ 序列。
- 依据场景选用三组共享 API：`styled_code(text, highlights)`（用于 `StyledText`，保留语法高亮、词级 diff、选区底色与换行）、`code_runs(text, base, color, ui)`（用于 `layout_line` 精确测量，保证横向滚动宽与绘制一致）、`split_mono_runs(text, runs, mono, ui)`（用于已构造的 `TextRun` 流，仅切分等宽 run、不动正文）。纯 ASCII 行走零开销快路径。
- 已覆盖表面：源码阅读器（`src/ui/reader/source.rs`）、PR Files changed 路径/hunk/diff 正文（`src/ui/pr_files/selection.rs`、`diff.rs`）、Markdown 行内代码/围栏代码/数学与 HTML 块（`src/ui/reader/markdown/inline.rs`、`document.rs`）、提交时间线标题（`src/ui/detail_timeline/commit.rs`）、PR 分支胶囊（`src/app/pages/pull_request.rs`）、Profile README 标识（`src/ui/profile/render.rs`）。
- 纯 ASCII 等宽槽位（行号、`#number`、`+add/-del`、7 位十六进制 `short_sha`、单字母文件状态标）无需切分。

### 6.3 独立根字体与阅读排版节奏【已实现事实】

- **独立根必须自带 `font_family`**：Tooltip（`src/ui/tooltip.rs`）与标签拖拽预览 `TabGhost`（`src/ui/tabs.rs`）脱离窗口 `FocusScope` 独立 prepaint，必须显式设置 `cx.theme().font_family.clone()`，否则回退 `.SystemUIFont`。
- **Markdown 排版节奏**（`src/ui/reader/markdown/rhythm.rs`）：以 body 字号为基准等比缩放，继承 GitHub Primer 比例并针对中英混排微调：
  - 正文行高 `1.6`（Primer 1.5 的中英混排优化），块间距 `0.85em`；
  - 标题 `h1…h6` 字号依次为 `2.0 / 1.5 / 1.25 / 1.0 / 0.875 / 0.85em`，行高 `1.25`，字重 `SEMIBOLD`，`h1`/`h2` 带底发丝线，标题上间距 `1.6em`；
  - 列表紧项间距 `0.25em`，引用左内缩 `1.0em`、提示条左边框 `0.25em`，分割线上下 `1.5em`。
- **信息密度与截断原则**：通过信息组织、分组与行高控制密度，不靠持续缩小字号塞入信息；在 GPUI `ListState` 虚拟列表项中使用原生 `.truncate()` 而非 `ely_core::typography::Ellipsis`，避免 `Ellipsis` 隐藏完整文本测量把列表项撑宽（见 [L017](../LESSONS.md#l017新页面不得把-api-字段直接变成产品展示)）。

### 6.4 正例与反例

- **正例**：`src/ui/reader/source.rs` 同时在绘制用 `styled_code`、在 `widest_line` 用 `code_runs`，避免中英混排代码横向滚动截断；`src/ui/tooltip.rs` 为全部 tooltip 统一注入 UI 字族。
- **反例**：在新 diff/日志/代码视图里只写 `.font_family(theme.mono_family)` 导致中文变微软雅黑；或直接写 `.tooltip(Tooltip::text(...))` 导致提示文字体与界面不一致。

---

## 7. 同类控件、Tab 与交互态

### 7.1 四态分离与零抖动焦点环【已实现事实】

由 `src/ui/interaction.rs` 统一约定，严禁混淆四种交互态：

| 状态 | 视觉表达 | 关键约束 |
| --- | --- | --- |
| **Hover** | `colors.hover`（行/按钮）；链接加下划线；**underline tabs 仅改文字色** | 不得与 Press/Selected 共用同一底色 |
| **Press** | `colors.active` | 按下瞬态反馈 |
| **Selected / Active** | 持留 `colors.active`（行）或 2px 边缘指示条 / 滑动底线 | 与焦点环独立，不可仅靠焦点表示选中 |
| **Keyboard Focus** | 1px `colors.focus` 边框（或页内 tab 的 `colors.hover` 填充） | 基准态必须预留透明 `border_1`，保证聚焦时 **0.0px 布局/文字位移** |
| **Disabled** | 透明度 `DISABLED_OPACITY = 0.45`，移除可点击指针 | 禁用按钮须提供不可用原因（tooltip 或说明） |

- **指针点击不画键盘焦点环（[L032](../LESSONS.md#l032指针点击不应画键盘焦点环焦点指示要局部包裹控件)）**：所有「鼠标点击 + Tab 键盘」双路径控件，统一使用 GPUI 的 `.focus_visible(...)`，**禁止**使用 `.focus(...)` 或手写 `is_focused` 边框。当外层 `w_full()` 行承担整行点击命中时，焦点节点应收缩到实际控件内容（如 Markdown `<details>` summary 的折叠三角 + 标题），避免出现横贯整列的矩形框。
- **有意不画焦点边框的例外**：左栏 24px 圆形收起按钮用圆形背景表达键盘焦点、会话标签用中性文字色变化表达焦点，保持既有设计，不强加蓝色描边。

### 7.2 页内横向 Underline Tabs【已实现事实 + 负责人刚确认方向】

- **单一权属**：`src/ui/content_tabs.rs` + `src/ui/tab_underline.rs`。所有页内横向内容标签条（仓库 Code/Issues/Pull requests/Releases/Settings、PR Conversation/Files changed、Settings 窄屏分类、Profile Overview/Repositories）属于**同一类控件**，必须共享同一视觉语言：
  - 单行不换行，标签可收缩截断并保留完整 `aria_label`；尾部附件（如仓库分支选择器）固定在右缘不被挤出；
  - 2px `colors.accent` 共享滑动下划线贴在选中 tab 下缘，与 1px `colors.border` 基线对齐（宿主已画基线时传 `divider: false` 防双线）；
  - 使用 `TabUnderline::fitted_label` / `label` 隐藏 `MEDIUM` sizer 锁定宽度，切换粗细不推动右侧邻居；
  - 键盘支持 `Enter`/`Space` 激活与 `Left`/`Right`/`Home`/`End` 切换，`Role::Tab` + `aria-selected`。
- **【负责人刚确认方向】同类 underline tabs 不涂 hover 底色**：
  - **规则**：所有页内 underline tabs 在指针悬停时**只提升文字色至 `colors.fg`**，**不涂 `colors.hover` 背景色**；键盘聚焦使用 `.focus_visible(|s| s.bg(colors.hover))`（不用边框，避免 1px 边框改变下划线测量盒）。
  - **正例**：`src/ui/content_tabs.rs:137`（`.hover(move |style| style.text_color(hover_fg))`）与 `src/ui/settings/layout.rs:213`（`.hover(move |style| style.text_color(active_fg))`）。
  - **现存反例（待收口）**：`src/ui/profile/render.rs:447` 的 `profile_tabs` 仍写着 `.hover(move |tab| tab.bg(hover))`，且未复用 `content_tabs` 或 `TabUnderline::fitted_label`（并硬编码 `112px`/`130px` 宽）。后续应与 `content_tabs` 统一。

### 7.3 应用级会话标签条（Session Tabs）【已实现事实】

位于 island 顶部的 `src/ui/tabs.rs` 与页内 Tabs 严格分层：

- **固定可读尺寸**：宽 `TAB_WIDTH = 168px`、高 `TAB_HEIGHT = 26px`、间距 `TAB_GAP = 4px`、内边距 `TAB_STRIP_INSET = 7px`（与 `ISLAND_INSET` 一致）。不设数量上限，不压缩、不换行，溢出横向滚动。
- **可辨识信息优先级**：Issue/PR 会话标签优先保证 `#number` 完整可见，长 `owner/repo` 截断让位；tooltip 与无障碍名包含类型、完整 `owner/repo`、编号及已读到的标题（仅复用已加载数据，悬停不发请求）。
- **纯中性状态与关闭槽位**：会话标签全程中性色，不画蓝色 focus 框；关闭按钮仅在 hover 或 active 时即时显隐（无渐变动画），但始终占 `16px` 槽位防标题跳动，隐藏时不可点、不可聚焦；鼠标中键任意区域单次关闭且不先激活。
- **拖拽重排**：按稳定 `TabId` 重排顺序，不关闭不重建；拖动中绘制非交互 `TabGhost`（带 `Elevation::Floating` 投影），拖至视口边缘有界自动滚动。
- **固定右侧工具栏**：位于横向滚动视口之外（`TAB_TOOLBAR_WIDTH = 56px`），含活动页刷新按钮（`tab-refresh`）与右侧栏开关（`PanelRight`）。

### 7.4 分段筛选器与可写权限控件【已实现事实】

- **状态筛选器**：仓库 Issues（Open / Active / Closed）与仓库 Pull requests（Open / Closed）统一采用 Ely `SegmentedControl`（`ControlSize::Sm`），禁止同类列表一边用分段控件、一边用散落胶囊按钮（见 `src/ui/repository/issues/view.rs`、`src/ui/repository/pulls/view.rs`）。
- **权限驱动禁用**：如 Issue 状态修改、仓库 Fork 等写入口，以服务端能力字段（如 `viewerCanClose`/`viewerCanReopen`）或产品范围为准；不可用时明确禁用并给出 tooltip/提示，不发出注定失败的请求。

### 7.5 正例与反例

- **正例**：`src/ui/content_tabs.rs` 统一仓库与 PR 两处页内 Tab；`src/ui/reader/markdown/document.rs` 用外层 `w_full()` 承接点击、内层 `.focus_visible` 局部包住 `<details>` summary；`src/ui/chrome.rs` 的 `SearchEntry`（注意：`chrome.rs:86` 当前仍是 `.focus(...)`，可列为后续顺手核对 `.focus_visible` 的候选点）。
- **反例**：`src/ui/profile/render.rs:447` 给 underline tab 涂 hover 底色；或 PR 页另造一套 pill-shaped tab 条与仓库页割裂。

---

## 8. 列表、分组、时间与数据呈现

### 8.1 工作条目列表与 PR 列表去冗余状态【已实现事实 + 负责人刚确认方向】

共享行组件 `src/ui/work_item_row.rs` 统一承载 Home、全局与仓库的 Issue/PR 列表：

- **两行结构**（`WORK_ITEM_ROW_HEIGHT = 56px`）：
  - 第一行：16px 语义状态图标 + 可截断标题链接（`FontWeight::MEDIUM`，tooltip 为完整标题）+ 最多 3 枚 GitHub 标签胶囊与 `+N` 溢出计数；
  - 第二行（左缩进与标题齐平）：等宽 `#number` + 仓库链接（仓库内列表省略；全局列表 `Whole` 单链；Home `Split` 分开 owner/repo）+ 分类元数据 + 作者链接 + 评论数 + 相对时间（tooltip 为精确时间）。
- **【负责人刚确认方向】PR 列表去冗余状态**：
  - **原则**：行首 16px 彩色状态图标（`GitPullRequest` 绿 / `GitPullRequestDraft` 灰 / `GitMerge` 紫 / `GitPullRequestClosed` 红）配合图标 tooltip 与无障碍名称已明确表达 PR 状态；在已有 Open/Closed 筛选器的 PR 列表中，第二行元信息再次打印 `"Open"` / `"Merged"` / `"Closed"` / `"Draft"` 文字属于冗余信息，应予去除，与仓库 Issues 列表保持同等清爽密度。
  - **正例参照**：仓库 Issues 列表（`src/ui/repository/issues/view.rs:383`）已传 `StateMetadata::IssueType(item.issue_type.as_ref())` 并为左侧状态图标提供状态 tooltip，不再在第二行重复打印 `"Open"`/`"Closed"`。
  - **现存反例（待收口）**：仓库 PR 列表（`src/ui/repository/pulls/view.rs:416`）、全局 PR 列表（`src/ui/global_work_items/rows.rs:124`）及 Home 列表（`src/ui/home/rows.rs:331`）目前仍传 `StateMetadata::Label`，导致每行元信息重复显示状态文字。
  - **【待审规则】**：仓库 PR 列表确定去除冗余状态文字；全局 PR 列表与 Home（混排 Issue/PR 且状态图标已带颜色与形状区分）是否一并去除 `StateMetadata::Label`（统一依赖状态图标 + tooltip + aria，仅对 `Draft` 或特殊状态按需保留），待负责人拍板确认。

### 8.2 分组列表与可选区块省略【已实现事实】

- **左栏仓库分组**（`docs/sidebar-layout.md`）：固定分组顺序 `Pinned → Your repositories → 各真实组织 → 其他个人所有者 → 未知类型所有者`；每个非空组标题带去重后实际绘制行数（如 `Pinned (2)`），不再绘制聚合 `Repositories (N)` 标题；空组整组省略；悬停或键盘聚焦行右侧显露图钉且切换 Pin 不触发导航。
- **可选内容缺失不是错误（[L014](../LESSONS.md#l014可选内容缺失不是错误卡片)）**：
  - 仓库概览（`src/ui/repository_overview/`）确认零 dependents、空 contributors、零 commits 时，连同组间距一并省略；全部分组省略时去掉摘要条垂直内边距。
  - Profile 个人 README 确认缺失/不可见时，整段省略（`render_readme` 返回 `None`），不画错误文案、不给 Retry、不留空行。
  - Feed 星标仓库无描述、PR 正文为空时静默省略，不渲染 `"Unavailable"`。
- **详情时间线**（`src/ui/detail_timeline.rs`、`rail.rs`）：居中垂直轨道带节点微染色淡出（12px fade）；PR 合并自动触发的同次关闭折叠为单行事件，独立关闭与重开保留历程；人类头像圆形、Bot 头像圆角方形（`AvatarShape::RoundedSquare`）。

### 8.3 相对时间：久远日期用月/年【已实现事实 + 负责人刚确认方向】

- **当前已实现（待升级）**：`src/ui/relative_time.rs` 负责全应用 RFC3339 解析与相对时间显示，现行分档仅到天：`Just now`（<60s）、`N minute(s) ago`（<1h）、`N hour(s) ago`（<24h）、`Yesterday` 或 `1 day ago`（24–48h）、`N days ago`（≥48h）；缺失/非法显示 `"Time unavailable"`，未来时间显示 `"In the future"`。这会导致久远条目出现 `"385 days ago"`、`"740 days ago"` 等难读文本。
- **【负责人刚确认方向】久远日期用月/年**：
  - 近期保持秒/分/时/天相对表达；超过数周/月的久远日期改用**月/年**表达，不再无限累加天数。
  - 任何呈现形式都必须在 tooltip 与 `aria_label` 中保留原始精确时间（如 `Updated 2024-03-15T10:20:00Z`），缺失与非法时间继续诚实报告。
  - **【待审规则】月/年切换阈值与展示格式二选一**：
    - 方案 A（纯相对跨度）：≥30 天显示 `1 month ago` / `N months ago`（2–11 个月），≥365 天显示 `1 year ago` / `N years ago`；
    - 方案 B（GitHub 混合式）：≥30 天且同年显示 `MMM D`（如 `Mar 15`），跨年显示 `MMM D, YYYY`（如 `Mar 15, 2024`）或 `MMM YYYY`；
    - 两者均须集中在 `src/ui/relative_time.rs` 唯一实现，供全部页面自动继承。

### 8.4 附件大小按单位展示【已实现事实 + 负责人刚确认方向】

- **现存反例（待升级）**：`src/ui/repository/releases/view.rs:533` 直接格式化原始字节 `format!("{} B", asset.size)`（例如 `28419204 B`），阅读成本高且难以直观比较文件体积。
- **【负责人刚确认方向】附件大小按单位**：
  - 附件体积必须按人类可读单位换算显示（如 B / KB / MB / GB），在 tooltip（或无障碍名）中可保留精确字节数。
  - 应在共享辅助模块提供单一格式化函数，避免 Releases 与未来其他附件区各写一套。
  - **【待审规则】单位进制与精度**：建议采用与 GitHub 网页一致的十进制（`1000`：`B` / `KB` / `MB` / `GB`，大于等于 `KB` 保留 1–2 位小数并去掉多余尾零），或采用 Windows 资源管理器习惯的二进制（`1024`：`B` / `KiB` / `MiB` / `GiB` 或 `KB`/`MB`）。请负责人拍板首选进制。

### 8.5 Releases 的 `latest` 默认展开【已实现事实 + 负责人刚确认方向】

- **当前已实现（待升级）**：`src/ui/repository/releases/view.rs` 当前把 Releases 标签页全部版本渲染为紧凑标题行卡片，查看最新版本的发行说明与附件必须先点击进入单条详情，再点 `← Back to Releases` 返回。
- **【负责人刚确认方向】`latest` 默认展开**：
  - 打开仓库 Releases 页时，已核实的 `latest` 版本默认展开显示其发行说明（复用 `ReaderView` `MarkdownLayout::FlushFlow`）与按单位格式化的附件列表；其余历史版本保持紧凑行或折叠态，点击展开/查看。
  - **【待审规则】边界情形处理**：
    1. 若仓库只有 draft / prerelease 而无正式 `latest`，或当前处于未核实 `latest` 的离线快照，默认展开最新可见首条还是保持全折叠？
    2. 展开态采用“页内就地手风琴展开（可多条或单条切换）”还是“首条 `latest` 就地展开 + 旧版本点击进入详情/展开”？请负责人审阅确认。

---

## 9. 分页与续读策略

### 9.1 总体原则：按场景二选一，无手动 `Load more` 混合模式【负责人刚确认方向】

**不是所有列表都采用滚底追加，也不是所有列表都画页码分页器**；根据列表的阅读心智与技术边界在以下两种模式中二选一，**不再把普通手动 `Load more` 按钮作为第三套常态翻页模式**：

| 模式 | 适用场景 | 核心心智与代表页面 |
| --- | --- | --- |
| **模式 A：滚底追加（Continuous Append）** | 连续阅读、按时间流消费、用户无需记住“第几页”的动态与浏览列表 | **已实现**：Home Feed（`src/ui/home/mod.rs`）。<br>**待收口（当前为手动 Load more，后续迁移至滚底追加）**：Notifications（`src/ui/notifications/mod.rs:1270`）、Profile Repositories（`src/ui/profile/owned_repositories.rs:305`）、Releases 列表（`src/ui/repository/releases/view.rs:333`）；Issue/PR 详情评论流（`src/ui/issue_detail/render.rs:736`、`src/ui/pr_conversation/comments.rs:286`）见下方待审边界。 |
| **模式 B：页码分页（Numbered Pagination）** | 需要跨页定位、返回某页、总量庞大或受上游分页/性能边界约束的列表 | **已确认保留**：<br>1. 全局与仓库 **Issues / PRs 列表**（`src/ui/work_list_pager.rs`，由 `src/ui/global_work_items/mod.rs`、`src/ui/repository/issues/view.rs`、`src/ui/repository/pulls/view.rs` 消费）；<br>2. **PR Files changed**（`src/ui/pr_files/mod.rs:354`，页作用域工具栏翻页）。<br>Commit History（`src/ui/repository/history/view.rs:261` 当前为 Previous / Page N / Next）归入页码分页还是滚底追加见待审边界。 |

> **关键语义澄清（严禁误解）**：**滚底追加（触底续读）绝不是“重载已读内容”**！
> - 触底只负责**向尾部追加下一页数据**；已读取的条目、滚动位置、选中态与焦点保持连续不动；
> - 整页重新拉取/刷新数据由顶部固定工具栏的 `tab-refresh`（`src/ui/shell_refresh.rs`）显式触发，触底永不触发全量重载。

### 9.2 滚底追加的技术与体验护栏【已实现事实 + 负责人刚确认方向】

借鉴 Home Feed 的真实教训（[L015](../LESSONS.md#l015虚拟列表的未知高度不能当成内容耗尽)）：

1. **虚拟列表判定**：依据已测量行边界或逻辑锚点触发预加载，**禁止**仅凭 scrollbar `max_offset` 很小/为零就断定到底（GPUI `List` 首次布局与改宽会清除未测量行高度提示）。
2. **短首屏与过滤空页**：首屏内容不足一屏或经客户端过滤后为空、但服务端仍有下一页时，必须具备有界的自动补页路径，不要求用户对着不可滚动的页面反复下拉；同时受最大自动补页预算约束，防止掏空接口。
3. **尾部加载与失败处理**：追加中在列表末尾展示紧凑 spinner，不跳动滚动位置；追加失败时保留全部已读内容，仅在尾部显示原因与**一次性局部 Retry**（此重试按钮是错误恢复手段，不属于“手动 Load more 翻页模式”），绝不自动死循环重试。
4. **离线边界**：仅在线首屏成功建立游标后才可继续滚底追加；离线缓存快照明确展示已缓存边界，不发出注定失败的触底请求。

### 9.3 页码分页器契约【已实现事实】

由 `src/ui/work_list_pager.rs` 统一呈现（单页且无下一页/无摘要时自动隐藏）：

- 显示上一页/下一页图标按钮、关键页码（首/末/当前及相邻页，中间用 `…` 省略）、当已知历史页被折叠时提供快捷跳页 `Select`，以及右侧可截断的摘要/Partial 提示；
- 翻页期间禁用并发翻页防竞态；翻页失败停留在当前页并保留已显示内容；切回已访问页优先命中本地已读页缓冲并恢复合理滚动位置。

### 9.4 分页归属【待审规则】

以下三处边界提交负责人审阅确认归属：
1. **Commit History**（`src/ui/repository/history/view.rs`）：当前为 `Previous / Page N / Next`，应保留页码分页（方便按页定位旧提交），还是改为滚底追加？
2. **Issue / PR 详情评论流**（`src/ui/issue_detail/render.rs`、`src/ui/pr_conversation/comments.rs`）：当前为 `Load more activity` 按钮，建议归入**滚底追加**（连续阅读讨论流）还是保留显式展开？
3. **Command Palette 远端搜索结果**（`src/ui/palette/search.rs:85`）：因 GitHub Search API 限流极严，当前按需显式触发下一页；建议作为受限流约束的浮层搜索例外（或改为滚底有界追加），请负责人拍板。

---

## 10. 导航、标签复用与返回语义

### 10.1 应用级路由与单例复用【已实现事实】

所有跨页面跳转统一经 `Shell::navigate` 执行「打开或激活」，**不支持同资源重复标签**：

| 路由类型 | 单例键（规范化小写，大小写不敏感） | 典型触发源 |
| --- | --- | --- |
| Home / Settings / Notifications / 全局 Issues / 全局 PRs | 路由自身单例 | 左栏、底部快捷入口、Palette |
| Repository | `owner/repo` | 左栏仓库、Home/全局列表仓库链、Profile 卡片、Palette 直接输入 |
| Issue 详情 | `Issue + owner/repo + number` | Home/全局/仓库 Issues 列表、Markdown 引用、通知跳转 |
| PR 详情 | `PullRequest + owner/repo + number` | Home/Feed Read more & 卡片标题、PR 列表、Markdown 引用、通知跳转 |
| 本人 / 他人 Profile | 本人 `Route::Profile`；他人 `host + login`（服务返回后更新 canonical 名） | 左栏账号区、作者链接、贡献者头像 |

- **严禁擅自改成浏览器外跳（[L016](../LESSONS.md#l016缺少内部页面不能自行改写导航目的地)）**：已规划为应用内页面的目的地，不得因为某视图尚未完善而擅自改成外部浏览器链接。
- **外部链接边界**：只有经校验的 `http(s)` 外部链接与用户显式点击的 Release 附件下载才调用系统浏览器打开。

### 10.2 账户隔离与标签生命周期【已实现事实】

- **每账户独立内存 workspace**：以 `host + 稳定数字账户 ID`（而非登录名或 PAT）隔离标签集、顺序、活动标签与右栏折叠状态。切回账户完整恢复该账户标签；进程重启仍从单一 Home 开始，不持久化跨重启会话。
- **切标签不丢状态**：普通切换标签保留页面滚动位置、焦点、分支/文件树展开与阅读器选区，仅暂停后台计时与滚轮/拖拽手势（`suspend`）；关闭标签释放 host 并取消在途请求，标签 ID 永不复用。
- **关闭邻居规则**：关非活动标签不切当前页；关活动标签切左邻，无左邻切右邻；关最后一个标签新建 Home。
- **右栏树联动**：左栏找资源、顶部条与右栏树共享同一 `TabId` 集合；点击右栏无对应仓库标签的合成父行直接打开/聚焦该仓库标签，点击折叠箭头仅展开/收起不导航；切账户或活动标签落入折叠组时自动展开一次并滚入可见。

### 10.3 页内子视图与返回【已实现事实】

- 页内二级视图（如 Commit History → Commit Details、Releases 列表 → 单条详情、Profile Repositories 打开仓库后再切回）：返回按钮清晰标明去向（如 `← Back to Releases`、`Back to commits`），返回后保留列表已读页、筛选条件与滚动位置，并把焦点归还原触发行或返回控件。

---

## 11. 异步加载、缓存呈现与错误处理

### 11.1 基本架构纪律【已实现事实】

- **UI 线程零阻塞 I/O**：`render` 中绝不发起网络、SQLite 或磁盘读取；所有读取由页面 host 在路由/账户 settle 后派发后台任务，通过受锁队列或前台轻节拍发布。
- **多重过期拦截**：每条异步回写发布前同时核对账户上下文、服务 `is_current`、会话/资源代次以及独立**写意图代次**（[L019](../LESSONS.md#l019写操作旁的旧读取要用写意图代次拦截)），确保写前发出、写后到达的旧读取永不回盖已确认的写结果（如 Star 计数或 Issue 状态）。

### 11.2 状态分级呈现矩阵【已实现事实】

统一复用 `src/ui/compact_status.rs`，按影响程度匹配视觉权重：

| 场景 | 视觉呈现 | 禁止行为 |
| --- | --- | --- |
| **首次加载 / 局部加载** | `compact_status::loading`（16px 槽位内 `IconSize::Xs` Ely `Spinner`，带 `Role::ProgressIndicator`、tooltip 与 aria） | 在已显示旧内容时用大空白骨架抹掉页面 |
| **活动页主动刷新** | 顶栏 `tab-refresh` 原位变为 `tab-refresh-spinner` 并防重入；取消旧刷新时逐项交接在途分区的 Loading 所有权（[L030](../LESSONS.md#l030取消刷新工作后必须交接加载态的所有权)） | 丢弃未完成任务导致局部永远转圈 |
| **刷新失败但有合法缓存** | 保留已显示内容 + `compact_status::cached`（`"Cached"` 或 `"Cached · <相对时间>"`）+ 局部 `Retry` | 擦除已读内容，或抹除健康的兄弟分区 |
| **权威拒绝 / 撤权（401/403/SSO/404/身份不符）** | **立即清空并替换**受限/私有显示内容，显示可区分原因与引导；授权令牌原子失效永不复活（[L022](../LESSONS.md#l022撤权判定不能靠定时探测的最近结果)、[L031](../LESSONS.md#l031摘要只需要的字段不要让正常路径先取整份数据永久的读取上限不能配重试)） | 撤权后继续展示旧缓存，或用定时轮询探测延迟清理 |
| **真实可重试失败（网络/超时/5xx/限流）** | `compact_status::failed`（黄色 `TriangleAlert` + 原因 tooltip + `RotateCw` 点击/Enter/Space 重试）或 `compact_status::retry` 按钮 | 自动无限重试；或重试点击冒泡触发父行展开/导航 |
| **永久读取上限（如响应超 2 MiB）** | 显示为未知并说明原因/下一步，**不提供 Retry**（[L031](../LESSONS.md#l031摘要只需要的字段不要让正常路径先取整份数据永久的读取上限不能配重试)） | 给出注定重复失败的重试按钮并浪费流量 |
| **确认空态** | 简短中性文字（如 `"No visible releases"`）或 `compact_status::empty`（中性圆点） | 用黄色 warning 三角呈现正常空列表；或把失败伪装成空列表 |
| **可选区块缺失** | 整段省略，不留间距（[L014](../LESSONS.md#l014可选内容缺失不是错误卡片)） | 渲染 `"Unavailable"` 错误卡或保留空白占位 |
| **多步写操作部分成功** | 持久化已确认中间事实，只暴露剩余步骤重试，并用 tombstone 阻止旧列表复活已删项（[L018](../LESSONS.md#l018多步写操作必须保留已确认的中间事实)） | 未获服务端确认就乐观显示成功，或后步失败时谎称前步回滚 |
| **重启后未验证凭据** | 中性 `fg_muted` 提示（`"Not verified in this session"`），保留显式 `Revalidate`（`src/ui/settings/accounts.rs:34`） | 对正常重启状态标黄色警告 |

---

## 12. 图标、头像与动效规范

### 12.1 图标与头像【已实现事实】

- **图标体系**：默认使用 Ely 捆绑的 Lucide 图标（`IconSize::Xs` 12px / `Sm` 16px / `Md` 20px）。仓库 Issue 列表状态图标由 `work_item_visuals::render_issue_list_glyph` 在统一 16px 网格自绘（含 Todo/In progress/In review 的 1/2/3 象限进度弧），确保圆环线宽与光学中心一致。
- **头像体系**（`src/ui/avatar.rs`）：
  - 人类用户与账户为**圆形**（`AvatarShape::Circle`），GitHub Bot 为**圆角方形**（`AvatarShape::RoundedSquare`，Xs/Sm 用 `Radius::Sm`，Md/Lg/Xl 用 `Radius::Md`）；
  - 身份键为 `host + 稳定数字 ID + 精确 URL`，避免重命名或切账户串图；
  - 加载中或失败以同尺寸 initials 占位，绝不显示破图图标或推动布局；
  - 圆角必须直接施加在图片绘制节点上，并包一层 `VisibleAvatar` 跳过空交集 mask 的绘制，防止 150% DPI 离屏细条泄漏（[L011](../LESSONS.md#l011裁切要核对实际绘制节点与设备像素边界)）。

### 12.2 动效参数总表【已实现事实】

所有动效共享三条铁律：**可逆续接**（快速反向从当前呈现帧继续，不跳回端点）、**静止零帧**（收敛后立即停止 `request_animation_frame`，无常驻定时器）、**严格遵循 `reduced_motion`**（启用时直接落到终态）。

| 动效对象 | 源码位置 | 时长 / 模型 | 曲线与特殊约定 |
| --- | --- | --- | --- |
| 左右侧栏展开/收起 | `src/ui/geometry.rs`、`sidebar_state.rs`、`right_sidebar/state.rs` | `200ms` | `ease_out_cubic`；手动拖动与窗口缩放立即接管/中断 |
| 滚动条淡入淡出 | `src/ui/scroll/mod.rs`、`fade.rs` | `140ms` | `smoothstep`；隐藏至 0 时不构建元素、不拦点击；拖动与重排 hold 期间保显 |
| 分隔带 Sash 淡入淡出 | `src/ui/geometry.rs`、`pr_files/navigator.rs` | `140ms` | `ease-out`；有效拖动全程保持可见 |
| 页内 Tab 下划线 | `src/ui/tab_underline.rs` | `180ms` | `ease_out_cubic`，位置与宽度独立插值；首测、resize、DPI 变化、badge 变宽与滚动直接采纳不误滑 |
| 离散鼠标滚轮平滑 | `src/ui/scroll/motion.rs` | `~130ms` | `ease_out_cubic`；高精度触控板与 `ScrollSource::Touch` 直通不叠加二次惯性；thumb 拖动与键盘 reveal 取消在途缓动 |
| 左右侧栏活动行底色 | `src/ui/sidebar_active.rs` | 阻尼弹簧（`Spring`） | 位置与高度平滑追随；左键按下即预览；2px 边缘指示条当帧立即切换不滞后 |
| 会话标签关闭按钮 | `src/ui/tabs.rs` | `0ms`（即时） | hover/active 即时显隐，无渐变动画 |

### 12.3 文档图片与 SVG 边界【已实现事实】

- 阅读器内 SVG 与位图须按稳定显示网格重采样（[L023](../LESSONS.md#l023有效图片字节不能证明-svg-内容已经正确显示)、[L026](../LESSONS.md#l026几何驱动优化要验证真实滚动范围与稳定布局)），支持延迟 CSS 动画帧、内嵌资源与 EXIF 方向，像素直传同步维护 GPU atlas 回收与撤权清理（[L025](../LESSONS.md#l025像素直传要迁移完整的解码与回收契约)）。

---

## 13. 键盘、IME、多 DPI 与紧凑宽度

### 13.1 键盘导航与全局快捷键【已实现事实】

- **全局绑定**（`src/ui/mod.rs:243`、`docs/global-search.md`）：
  - `Ctrl+K`：打开 Command Palette（若侧栏 `More` 菜单打开则先关菜单）；Palette 内 `Alt+1`–`Alt+7` 切换搜索类别；
  - `Ctrl+W`：关闭当前活动会话标签；
  - `Ctrl+Tab` / `Ctrl+Shift+Tab`：按视觉顺序前后切换会话标签；
  - `Esc`：关闭浮层/模态弹窗、取消标签拖拽。
- **Tab 焦点序**：搜索入口与会话标签条置于 Tab 序前列（`tab_index(-1)`），无需先穿过几十条侧栏仓库即可直达导航；Tab 到达屏外仓库行或图钉时最小滚入可视区并取消在途缓动。
- **浮层按键与中文 IME 共存（[L003](../LESSONS.md#l003按键归属要在按键绑定之前决定)）**：同时含文本输入与列表导航的浮层（如 Command Palette），必须用 `intercept_keystrokes` 在绑定匹配之前拦截 `Enter` / 方向键 / `Esc`，并显式检查 IME 组合态（marked range），禁止抢走中文候选词确认的 `Enter`。

### 13.2 Windows 多 DPI 核验要求【已实现事实】

重点覆盖 **100% / 125% / 150%** 缩放比例：

- 逻辑像素常量经设备像素取整后不得出现 1px 泄漏或暗缝（核查 `VisibleAvatar` 空 mask、`RoundedClip` 的 `border_color.opacity(0.0)`、单边 1px 框防双画）；
- 图片与 SVG 动画/最终帧须按实际物理像素网格计算，避免高 DPI 发糊（[L023](../LESSONS.md#l023有效图片字节不能证明-svg-内容已经正确显示)）；
- GPUI 无头测试平台不经过 Windows 原生输入分发、非客户区命中测试与真机 GPU 合成，最终视觉与手感必须留给真实 Windows 窗口核验（[L002](../LESSONS.md#l002模拟验证要写清边界)）。

### 13.3 紧凑宽度基线与响应式断点【已实现事实】

所有页面必须通过最小窗口 **`880×560`** 的几何与交互核验：

| 断点 / 宽度条件 | 响应行为 | 源码位置 |
| --- | --- | --- |
| 窗口 `880×560` | 左栏最大让位至 `265px`（保 island `600px`）；右栏展开时仍与 island 并排（优先保 island `540px`，右栏可缩至 `180px`） | `src/ui/geometry.rs`、`sidebar_state.rs`、`right_sidebar/state.rs` |
| 左栏呈现宽 `< 184px` | 底部四入口收拢为单个 `More` 触发器（含滞回防抖动） | `src/ui/geometry.rs`（`SIDEBAR_MIN_WIDTH + SIDEBAR_FOOTER_COMPACT_MARGIN`） |
| 视口宽 `< 760px` | Home/Feed 双栏切窄屏排布；Settings 左导航切顶部横向 underline tabs | `src/ui/home/mod.rs:1456`、`src/ui/settings/layout.rs:435` |
| 内容宽 `< 560px` | PR Files changed 从左右并排切为上下堆叠 | `src/ui/pr_files/mod.rs:560` |
| 任意窄宽 | 页内 Tab 条单行截断不换行、尾部附件固定右缘；会话标签条水平滚动不压缩；标签与反应胶囊整颗换行；长文本截断并保留 tooltip + `aria_label` | `src/ui/content_tabs.rs`、`tabs.rs`、`reaction_chips.rs` |

---

## 14. 设计实现自查清单与待负责人审阅事项

### 14.1 新页面 / UI 改动自查清单【待审规则】

提交实现或评审 PR 前，逐项核对：

1. **先查共享权属**：是否复用了 §1 表中的共享组件与几何常量，没有复制第二套行/Tab/滚动条/状态图标？
2. **双主题与对比度**：深色 Geek Neutral 与浅色 Ely 下表面阶梯、文字、链接、标签、透明图衬底是否清晰且无硬编码黑影/色值？
3. **真实几何对齐**：混排是否显式统一行盒？首尾滚动留白是否归属滚动内容？尾侧 `LIST_BAR_LANE` 是否避开行底色？
4. **交互与焦点**：是否全用 `.focus_visible`（鼠标点击不画焦点环）？聚焦是否 0px 抖动？underline tabs 是否未涂 hover 底色？浮层是否兼容中文 IME？
5. **字体回退**：等宽/代码区域含中文时是否走了 `script_runs`？自定义 tooltip/浮层根是否自带 `theme.font_family`？
6. **数据与分页**：是否避免直出原始 API 字段/字节数/长天数？是否按场景选定滚底追加或页码分页（无手动 `Load more` 混合模式）？可选缺失是否静默省略？
7. **异步与撤权**：离线缓存、瞬态失败保旧、权威拒绝清空、永久上限去 Retry、多步写保中间态是否全部遵守？
8. **紧凑宽度与多 DPI**：`880×560` 与 100%/150% DPI 下有无裁切泄漏、挤压或溢出？

### 14.2 待负责人本轮审阅拍板的开放细则汇总【待审规则】

为便于负责人一次性审阅定夺，正文中的所有【待审规则】汇总如下：

1. **规范冲突升级流程（§0.2）**：是否确认“冲突必上交（具体条款 + 理由 + 可选方案），负责人最新指令优先”作为全局写作与评审铁律？
2. **PR 列表去冗余状态的适用范围（§8.1）**：仓库 PR 列表已确认去掉第二行冗余文字状态；全局 PR 列表与 Home 列表是否同步去除 `StateMetadata::Label`（或仅保留特殊状态如 `Draft`）？
3. **久远日期月/年格式与切换阈值（§8.3）**：偏好方案 A（`N months ago` / `N years ago`）还是方案 B（同年 `MMM D` / 跨年 `MMM D, YYYY`）？
4. **附件大小单位进制（§8.4）**：偏好十进制（`1000`：`KB/MB/GB`，与 GitHub 网页一致）还是二进制（`1024`：`KiB/MiB/GiB` 或 `KB/MB`）？
5. **Releases `latest` 默认展开的边界形态（§8.5）**：无正式 `latest`（仅 draft/prerelease 或未核实离线快照）时默认展开首条还是折叠？交互上采用“页内就地手风琴展开”还是“首条 `latest` 展开 + 旧版点进详情”？
6. **三处列表的分页模式最终归属（§9.4）**：Commit History、Issue/PR 详情评论流、Command Palette 远端搜索结果分别归属滚底追加、页码分页还是受限流例外？
7. **存量反例的收口优先级**：`src/ui/profile/render.rs:447`（underline tabs 涂 hover 底色与未复用 `content_tabs`）、`src/ui/chrome.rs:86`（`SearchEntry` 使用 `.focus` 而非 `.focus_visible`）、以及上述五项已确认方向的存量迁移顺序。
