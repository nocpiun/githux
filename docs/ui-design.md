# Githux UI 设计规范

2026-12-03 由负责人批准，作为 Githux Windows 应用设计、实现与 PR 评审的共享规范。组件与交互基线取自 Rust、GPUI 和 Ely 实现，包含已合入的 #187–#192。文中“已实现事实”指可由源码或测试核对的行为；真机视觉验收另行记录。标为“设计要求”的条目用于约束实现和验收。

---

## 0. 定位、冲突处理与语汇转译

- **单一维护分工**：本文维护跨页面、跨组件的**核心规则、共享权属、正反例与导航索引**；各子系统深层实现契约保留在原主题文档，不重复抄写：[深色主题与阴影](theme.md) · [左栏](sidebar-layout.md) · [右栏](right-sidebar.md) · [统一滚动](scrolling.md) · [字体清单](../assets/fonts/README.md) · [页面接入](shell-page-integration.md) · [缓存策略](cache-strategy.md) · [产品约定](product.md)。
- **规范冲突升级流程【设计要求】**：新需求、上游 API 形态或实现方案与已批准规范冲突时，Agent 不得静默破例或照搬 API 字段当展示（[L017](../LESSONS.md#l017新页面不得把-api-字段直接变成产品展示)），必须向负责人说明：① 具体冲突条款与控件路径、② 理由与证据、③ 可选方案与代价。**负责人最新明确指令优先**，决定后回写本规范与所属主题文档。
- **GitHub 参照的本项目语汇转译【已实现事实】**：

| GitHub 网页参照 | Githux 桌面原生语汇 | 权威入口 |
| --- | --- | --- |
| 浏览器标签 + 网页顶栏导航 | 两层独立导航：island 顶部**应用会话标签条**（多资源会话）+ 页内**横向内容标签条**（单页分区） | `src/ui/tabs.rs`、`src/ui/content_tabs.rs` |
| 网页全局搜索框 | 顶栏右上固定按钮入口（`SearchEntry`）唤起 **Command Palette / 全局搜索**（本地 + 分类远端 + 直开 `owner/repo`） | `src/ui/chrome.rs`、`src/ui/palette.rs` |
| 侧边抽屉 / 仓库列表 | 可调宽可收起**左栏**（`Pinned → Your repositories → 组织 → 其他个人`）+ 可选**右侧工作区标签树**（最多两层） | [左栏](sidebar-layout.md)、[右栏](right-sidebar.md) |
| Primer 卡片盒与外框阴影 | Ely 四级平面阶梯（`window / page / raised / well`），正文自然融合；仅真实悬浮表面用投影 | `src/ui/surface.rs`、`src/ui/elevation.rs` |
| Octicons / Primer 状态与语言色 | Ely Lucide 图标 + `work_item_visuals` 语义色 + 固定修订 **GitHub Linguist** 语言色表 | `src/ui/work_item_visuals.rs`、`src/ui/repository_overview/language_colors.rs` |
| 网页混杂分页与 Load more | 按用途二选一：**触底续读**（连续阅读/动态流）或**页码分页**（跨页定位/技术边界），无手动 `Load more` 混合模式 | 见 [§9 分页与续读](#9-分页与续读策略) |

---

## 1. 共享控件单一权属总表【已实现事实】

开工前先查下表；同类控件严禁在页面模块内复制第二份实现（[L017](../LESSONS.md#l017新页面不得把-api-字段直接变成产品展示)）。

| 职责域 | 唯一权威路径 | 禁止复制或破坏的约束 |
| --- | --- | --- |
| 深色主题 palette | `src/app/theme.rs` | 局部硬编码灰阶或引入第二主强调色 |
| 四级表面阶梯 | `src/ui/surface.rs` | 页面自选 `bg`/`surface` 导致底色分叉 |
| 项目自绘投影 | `src/ui/elevation.rs` | 任意元素私自 `.shadow(...)` 或写死黑色阴影 |
| 外壳与三栏常量 | `src/ui/geometry.rs` | 页面另写侧栏/island/标题栏像素常量 |
| 正式页面留白与标题行 | `src/ui/page_layout.rs` | 各页自定 gutter/top/bottom 导致起线漂移 |
| Island 圆角裁切 | `src/ui/island.rs` | 仅用 `rounded().overflow_hidden()` 或用 `transparent_black()` 绘圆角框 |
| 通用行交互态 | `src/ui/interaction.rs` | hover 与 active 同色，或漏预留 1px 透明框导致聚焦抖动 |
| 页内 Underline Tabs | `src/ui/content_tabs.rs`、`src/ui/tab_underline.rs` | 再造 pill/下划线 tab 条，或给 underline tab 涂 hover 底色 |
| 应用会话标签条 | `src/ui/tabs.rs` | 压缩标签、换行、加蓝色 focus 框 |
| 侧栏弹簧活动底与指示条 | `src/ui/sidebar_active.rs` | 为右栏或新侧栏复制第二套弹簧状态机 |
| 工作条目共享行 | `src/ui/work_item_row.rs` | 单页重写 Issue/PR 列表行 |
| 状态/标签/Issue Type/详情列 | `src/ui/work_item_visuals.rs`、`src/ui/work_item_chips.rs` | 用 `chart` 色冒充语义紫，或直出未适配对比度的标签 hex |
| 反应与静态计数胶囊 | `src/ui/reaction_chips.rs`、`src/ui/badge.rs` | 另写不同高度/圆角胶囊 |
| 详情时间线轨道与节点 | `src/ui/detail_timeline.rs`、`src/ui/detail_timeline/*` | 页面散写竖线或节点样式 |
| 紧凑状态语汇 | `src/ui/compact_status.rs` | 用 warning 图标表空态，或给可选缺失画错误卡 |
| 头像与空 mask 防护 | `src/ui/avatar.rs`、`src/app/avatar.rs` | 裸用 `gpui::img` 或不拦截 0 面积祖先 mask |
| 自带 UI 字族的 Tooltip | `src/ui/tooltip.rs` | 裸用 `Tooltip::text` 退回 `.SystemUIFont` |
| 等宽表面 CJK 分段 | `src/ui/script_runs.rs` | 等宽区只设 `mono_family` 让中文退回系统字体 |
| 统一滚动条与滚轮平滑 | `src/ui/scroll/**` | 自绘 scrollbar/fade/easing 或把首尾留白放 viewport 外 |
| 相对时间格式化 | `src/ui/relative_time.rs` | 正文直出 RFC3339 或无限累加天数 |
| 仓库语言权威色 | `src/ui/repository_overview/language_colors.rs` | 用语言名哈希映射 `chart` 色 |
| 源码与 Markdown 阅读器 | `src/ui/reader/**` | 删宿主固定高度而不启用 `MarkdownLayout::Flow`/`FlushFlow` |
| 页码分页器 | `src/ui/work_list_pager.rs` | 混用手动 `Load more` 按钮替代页码或滚底追加 |

---

## 2. 窗口、外壳与三栏几何【已实现事实】

详细交互见 [左栏](sidebar-layout.md) 与 [右栏](right-sidebar.md)，核心几何约束集中在 `src/app/mod.rs`、`src/ui/chrome.rs`、`src/ui/geometry.rs` 与 `src/ui/island.rs`：

- **窗口基线**：启动居中 `1280×820`，最小 **`880×560`**（`src/app/mod.rs`）。
- **自定义标题栏**：内容行 `32px` + 上下各 `8px`（典型 `48px`），无底边框；左上品牌 `Githux`（`TextSize::Md`），右侧搜索按钮 `SearchEntry`（`300×28px`），中间空白为拖动区。Windows 使用系统绘制 Tall 按钮（无额外 padding）；非 Windows 保持系统边框但仍绘制统一品牌与搜索入口（[L004](../LESSONS.md#l004跨检查平台的行为不能挂在平台分支上)）。
- **三栏布局**：
  - **左栏**：默认 `232px`，范围 `160–360px`（受 island 至少 `600px` 约束，`880px` 窗上限 `265px`）；收起 `56px`；拖动滞回停靠带 `128–160px`，底栏四入口在 `< 184px` 锁存为 `More`。
  - **Island**：距窗口 `ISLAND_INSET = 7px`、距左栏 `ISLAND_GAP = 8px`、圆角 `6px`、单层 `1px` 框；经 `RoundedClip` 裁切贴边子元素（如底部语言条），且重绘边框的透明底色必须是 `border_color.opacity(0.0)` 而非 `transparent_black()`，防止浅色圆角抗锯齿渗黑。
  - **右栏**：默认收起 `0px`（无隐藏热区/Tab 停靠点）；展开默认 `280px`，范围 `180–420px`，优先保 island `540px` 内宽；`880px` 最小窗下仍与整个 island 并排推挤，不做浮层。
- **统一分隔带（Sash）**：左栏、右栏与 PR Files changed 共用 `8px` 命中带 + `5px` 圆头胶囊（半径 `2.5px`、`colors.fg_muted`、`140ms` 淡入淡出）。左右栏 sash 紧贴 island 外框（0px 间隙）且与 island 等高；左栏 `24px` 圆形收起按钮居中于 island 左框线且独立命中。
- **正例 / 反例**：正例 `src/ui/island.rs`（`RoundedClip::paint` 零黑缝圆角重绘）、`src/ui/right_sidebar/render.rs`（镜像 0px 间隙 sash）；反例仅用 `rounded().overflow_hidden()` 截断语言条，或把跨平台产品入口藏进 `cfg!(target_os = "windows")`。

---

## 3. 表面层级、投影与浮层【已实现事实】

详细实测见 [阴影与浮层](theme.md#阴影与浮层)。

- **四级平面阶梯（`src/ui/surface.rs`）**：`window (bg)` → `page (surface)` → `raised (overlay)` → `well (sunken)`。列表行、页头、Tab 条、分区表单块保持平面，靠间距、1px `colors.border` 与中性底色分层，不做叠卡。
- **投影极简规则（`src/ui/elevation.rs`）**：
  - 项目自绘阴影只通过 `elevation::attach` 取 `Elevation::Floating`（放弃 150% DPI 几乎不可见的 `Raised`），当前仅允许两处：`sidebar-toggle` 与 `tab-drag-ghost`。
  - Ely 浮层各自持有一层、不再叠加：Command Palette 用 `Elevation::Modal`（`src/ui/palette.rs`）；侧栏 `More` 菜单、`Tooltip`、`Select` 下拉用 `Elevation::Floating`。
- **应用级模态与菜单**：凭据弹窗（`src/ui/settings/accounts.rs` 的 `Dialog`）用全窗 scrim + 焦点陷阱 + `Esc` 取消 + 关闭回原焦点 + 重开清旧输入；弹出菜单配透明 dismissal shield 防外点穿透，窗口尺寸或侧栏模式变化即关闭。
- **正例 / 反例**：正例 `src/ui/elevation.rs` 随 `palette.shadow` 分模式取色；反例给每条列表行加阴影，或写死黑色投影导致浅色模式发脏。

---

## 4. 间距、对齐与光学几何【已实现事实】

- **正式页面几何（`src/ui/page_layout.rs`）**：`PAGE_GUTTER = 16px`、`PAGE_HEADER_INSET = 8px`（仅标题行再内缩，不连带推列表）、`PAGE_TOP = 16px`、`PAGE_BOTTOM = 8px`、`PAGE_HEADER_HEIGHT = 40px`；详情阅读列最大宽 `DETAIL_COLUMN_MAX_WIDTH = 920px`，评论正文上下内缩 `16px`（`src/ui/work_item_chips.rs`）。
- **滚动几何归属（[scrolling.md](scrolling.md)）**：
  - 纵向列表保留固定 `LIST_BAR_LANE = 8px` 尾侧通道（隐藏不收起防重排），行底色不压滚动条；可见间隙普通区 `overlay(1.5, 8.0)`，文件树与仓库 PR 列表 `overlay(2.5, 8.0)`；
  - 首尾呼吸留白必须归属可滚动内容（`ContentInsets` / `InsetListTarget` / `with_trailing_overdraw`），禁止留在 native viewport 之外造成中段滚动遮挡带。
- **真实几何对齐与光学补偿（[L017](../LESSONS.md#l017新页面不得把-api-字段直接变成产品展示)）**：
  - **混排显式锁行盒**：`Google Sans Code` 与 `Githux UI` 混排单行必须统一 `line_height`（如 `src/ui/work_item_row.rs` 显式设标题 `body * 1.5`、元信息 `tiny * 1.5`），不能只靠 `items_center`；
  - **Noto Sans SC 光学上提**：工作条目行高 `56px` 使用 `pt(7.0) / pb(9.0) / gap(3.0)`（`src/ui/work_item_row.rs`），补偿字形墨迹偏下；
  - **跨区对齐**：工作条目元信息左内缩 `icon_size(Sm) + 0.5rem` 对齐标题起点（`src/ui/work_item_row.rs`）；左栏分组标题对齐 `SIDEBAR_PADDING + 8 = 16px`；右栏无子项仓库省略折叠槽使图标对齐独立页；
  - **胶囊密度**：GitHub 标签胶囊 `px(6.0)`、高 `control_height(Sm) * 0.78`（`src/ui/work_item_visuals.rs`）；反应胶囊 `py(4.0) px_2`、`line_height(xs * 1.4)` 等高整颗换行（`src/ui/reaction_chips.rs`）；实心状态徽章 `px_2`、高 `control_height(Sm) * 0.85`。
- **正例 / 反例**：正例 `src/ui/work_item_row.rs` 余量平衡回归与 `src/ui/reaction_chips.rs` 双主题 bounds 断言；反例用 `pt_1` 凑图标对齐，或给 GPUI `List` 直接加横向 padding 企图避让滚动条。

---

## 5. 双主题与语义色彩【已实现事实】

完整 token 值见 [正式深色主题](theme.md#取代与继承)，核心规则如下：

- **双模式分工**：启动默认深色 **Geek Neutral**（`src/app/theme.rs`，`set_mode_now(Dark)` 首帧无闪烁），浅色沿用 Ely `Palette::light(false)`；切换走 `Theme::set_mode`，不改字体、不丢页面状态，Windows 标题栏同步取目标 `Theme::palette()`。
- **Geek Neutral 铁律**：六级表面灰阶严格无彩（`R == G == B`）且单调递进（`sunken #141414` → `active #333333`）；`accent` 继承 Ely 无彩浅灰（`#f3f1f0`），不引入第二主强调色；`link #6cb6ff`、`focus #4d9fff` 与终端级 `success/warning/danger/info` 专责信号。
- **工作条目语义色（`src/ui/work_item_visuals.rs`）**：
  - Open = `success`（实心底 `#238636` / `#1a7f37`）；Completed / Merged = 独立语义紫（ink `#ab7df8` / `#8250df`，实心底 `#8957e5` / `#8250df`，不借用 `chart[4]`）；Closed PR = `danger`（实心底 `#da3633` / `#cf222e`）；Draft / Not planned / Duplicate = `fg_muted`（实心底 `#6e7781`）；Unknown = 中性 `hover` 底 + `fg_muted` 字（绝不折叠为 Open/Closed）。
  - 实心徽章白字对比度 ≥ 4.5:1；列表状态图标对比度 ≥ 3.0:1。
- **上游数据色与多信号**：
  - GitHub 标签与 Issue Type 保留上游色相并在合成 `surface` 上自动校准亮度至 **WCAG AA ≥ 4.5:1**；
  - 仓库语言条取固定修订 **GitHub Linguist** 表（`src/ui/repository_overview/language_colors.rs`），严禁哈希取色（[L029](../LESSONS.md#l029语义颜色必须取上游权威数据不能用本地哈希近似)）；
  - 透明头像/Bot 徽标底层用无彩中性 `image_backing`（深色 `active` / 浅色 `hover`）；通知未读以底色 + `info` 圆点 + 字重三信号同源表达（`src/ui/notifications/mod.rs`）。
- **正例 / 反例**：正例 `label_chip_colors` 双主题 14 色对比度测试；反例把 `chart[4]` 混白画 Merged 图标，或用纯文本 `Read/Unread` 堆砌通知行。

---

## 6. 字体、代码回退与排版节奏【已实现事实】

资产清单见 [assets/fonts/README.md](../assets/fonts/README.md)。

- **双捆绑字族**：UI 主字族 **`Githux UI`**（衍生自 Noto Sans SC 2.004-H2，真实 400/500/600/700 字重，统一覆盖拉丁/数字/标点/简体中文）；代码字族 **`Google Sans Code`**（v7.001，拉丁/数字/ASCII 标点）。
- **等宽表面 CJK 路由（`src/ui/script_runs.rs`）**：GPUI 0.3.10 在 Windows 上仅查系统字库做 `FontFallbacks`，因此所有可能含 CJK 或全角标点的等宽区（源码、PR diff、Markdown 代码/数学/HTML、提交标题、分支胶囊、Profile README 标识）必须经 `styled_code` / `code_runs` / `split_mono_runs` 按 grapheme cluster 把 CJK 路由至 `Githux UI`，保留语法/diff/选区与精确测宽，纯 ASCII 零开销。
- **独立根自持字体**：Tooltip（`src/ui/tooltip.rs`）与 `TabGhost`（`src/ui/tabs.rs`）脱离 `FocusScope` 独立 prepaint，必须显式携带 `theme.font_family`。
- **Markdown 节奏与列表截断**：`src/ui/reader/markdown/rhythm.rs` 沿用 Primer 比例并调正文行高为 `1.6`（适配中英混排），标题 `h1–h6` 为 `2.0 / 1.5 / 1.25 / 1.0 / 0.875 / 0.85em`、行高 `1.25`。信息密度靠组织与行高，不靠无限缩字号；虚拟列表截断用 GPUI 原生 `.truncate()` 而非 `Ellipsis`（[L017](../LESSONS.md#l017新页面不得把-api-字段直接变成产品展示)）。
- **正例 / 反例**：正例 `src/ui/reader/source.rs` 渲染与 `widest_line` 共用 `script_runs`；反例等宽块只写 `.font_family(theme.mono_family)` 退回微软雅黑，或裸用 `Tooltip::text`。

---

## 7. 同类控件、Tab 与交互态

### 7.1 四态分离与零抖动焦点环【已实现事实】

- **四态互斥（`src/ui/interaction.rs`）**：Hover（`colors.hover`；链接下划线；underline tab 仅改字色）、Press（`colors.active`）、Selected（持留 `colors.active` 或指示条/下划线）、Keyboard Focus（1px `colors.focus` 环，基准态预留透明 `border_1` 保证 **0.0px 位移**）、Disabled（`DISABLED_OPACITY = 0.45` + 原因说明）。
- **指针点击不画键盘焦点环（[L032](../LESSONS.md#l032指针点击不应画键盘焦点环焦点指示要局部包裹控件)）**：可点击且可聚焦控件统一用 `.focus_visible(...)`，禁用 `.focus(...)` 或手写 `is_focused` 边框；整行命中时焦点环只局部包裹控件内容（如 `<details>` summary 的三角+标题）。左栏圆形收起按钮与会话标签维持无蓝框的中性焦点设计。

### 7.2 页内横向 Underline Tabs【已实现事实】

- **统一实现**：仓库页 Tabs、PR 详情 Tabs、Settings 窄屏 Tabs、Profile Tabs 属同类控件，统一归属 `src/ui/content_tabs.rs` + `src/ui/tab_underline.rs`（单行不换行、尾部附件固定、2px `colors.accent` 滑动底线、1px 共享基线不双画、隐藏 `MEDIUM` sizer 锁宽防切换抖动、`Role::TabList` / `Role::Tab` 及方向键/Home/End/Enter/Space 完整支持）。
- **同类 underline tabs 不涂 hover 底色**：指针悬停仅提升文字色至 `colors.fg`，不涂 `colors.hover` 背景；键盘聚焦用 `.focus_visible` 中性背景（不用边框，避免偏移下划线测量）。
- **正例 / 旧基线反例**：正例 `src/ui/content_tabs.rs` 与 `src/ui/settings/layout.rs`；旧基线中 `src/ui/profile/render.rs` 曾独绘带 `.hover(|tab| tab.bg(hover))` 与固定宽度的 `profile_tabs`（已由 PR #192 收口至共享 `content_tabs`）；另 `src/ui/chrome.rs` 的 `SearchEntry` 当前仍用 `.focus(...)`。

### 7.3 应用会话标签条与分段筛选器【已实现事实】

- **会话标签条（`src/ui/tabs.rs`）**：固定 `168×26px`、不压缩不换行、溢出横向滚动；Issue/PR 标签优先保全 `#number` 截断 `owner/repo`；默认和指针操作使用中性状态。当前会话标签仍调用共享焦点环，指针及键盘焦点的实际边框需分开验证；关闭按钮仅 hover/active 即时显隐且占槽不移位；中键任意位置单次关闭且不先激活；按稳定 `TabId` 拖拽排序；右侧固定 `tab-refresh` 与右栏开关。
- **分段筛选器**：仓库 Issues（Open/Active/Closed）与 PRs（Open/Closed）统一用 Ely `SegmentedControl`（`ControlSize::Sm`）；写操作权限由服务端字段（如 `viewerCanClose`/`viewerCanReopen`）驱动，不可写时禁用并说明原因。

---

## 8. 列表、分组、时间与数据呈现

### 8.1 工作条目行与 PR 列表去冗余状态【已实现事实】

- **共享两行结构（`src/ui/work_item_row.rs`，高 `56px`）**：上行 = 16px 状态图标 + 标题链接 + 最多 3 标签与 `+N`；下行 = `#number` + 仓库链接（库内省略/全局单链/Home 分拆）+ 分类元数据 + 作者 + 评论数 + 相对时间。
- **仓库 PR 列表去冗余状态**：行首彩色 PR 图标（Open/Draft/Merged/Closed）加无障碍名已明确状态，仓库 PR 列表第二行不再重复打印 `"Open"`/`"Merged"`/`"Closed"`/`"Draft"` 文字，也不预留空槽或多余间距（已由 PR #192 通过 `work_item_row::StateMetadata::Omitted` 落地，与仓库 Issues 列表在 `src/ui/repository/issues/view.rs` 采用 `StateMetadata::IssueType` 保持一致）。
- **旧基线对照与多视图边界**：旧基线 `src/ui/repository/pulls/view.rs` 曾传 `StateMetadata::Label` 重复状态文本；Home（`src/ui/home/rows.rs`）与全局列表（`src/ui/global_work_items/rows.rs`）当前保留既有元信息呈现。

### 8.2 分组、提交历史、时间线与可选内容省略【已实现事实】

- **左栏仓库分组**：固定顺序 `Pinned → Your repositories → 组织 → 其他个人 → 未知`，每组标题带去重后实际绘制行数（无聚合 `Repositories (N)`），空组省略，Pin 悬停/聚焦显露且不导航。
- **提交历史日分组卡片（#191 已合入 `main`）**：`src/ui/repository/history/` 采用受 `DETAIL_COLUMN_MAX_WIDTH`（`920px`）约束的按自然日分组卡片（`Commits on <date>`，分组头用绝对日期）、共享头像与 `script_runs::styled_code`、单行等宽短 SHA 复制按钮（就地勾选反馈、不回流）与完整键盘导航/`focus_visible`。
- **可选内容缺失不是错误（[L014](../LESSONS.md#l014可选内容缺失不是错误卡片)）**：确认空概览组（零 dependents/contributors/commits）、Profile 缺失 README、星标缺描述与空 PR 正文均整段静默省略，不留空行间距、不画错误卡或 Retry。
- **详情时间线（`src/ui/detail_timeline.rs`）**：居中轨道带节点微染色淡出（12px）；PR 合并触发的隐式关闭合并为单行，独立关闭/重开保留；人类圆形、Bot 圆角方形头像。

### 8.3 远期相对时间用 `months / years`【已实现事实，#188】

- 已于 PR #188 合入 `main`（`src/ui/relative_time.rs`）：近期保持 `Just now` / `minute(s)` / `hour(s)` / `Yesterday`（或 `1 day`）/ `days`；**满 30 天进入月（上限 `11 months`，不出现 `0 months` 或 `12 months`），满 365 天进入年**（`1 year ago` / `N years ago`）。
- `relative`、`relative_days`、`snapshot_time` 与缓存来源紧凑格式 `compact`（近时缩写 `min/h/d`、远期共用月/年完整单复数）共享同一阶梯，消除仓库同步时间旁路；所有时间节点在 tooltip 与 `aria_label` 保留原始精确时间戳，缺失/非法值显示 `"Time unavailable"`。Commit History 日期分组继续用绝对日期，不改为相对时间。

### 8.4 Releases 展开、附件单位与本地展开/收起

PR #189 已实现权威 Latest 默认展开、附件单位和本地附件折叠。各版本标题行的统一交互见下方设计要求。

- **权威 `latest` 默认就地展开**：仅当 GitHub 返回已核实的 `latestRelease` 时，在 Releases 标签页默认就地展开其发行说明（`ReaderView` `MarkdownLayout::FlushFlow`）与附件区；**无权威 `latest` 时（如仅有 draft/prerelease 或未核实快照）不冒认列表第一条为 Latest**。显式展开/折叠与进入详情返回保留滚动与焦点。
- **发行版标题行（设计要求）**。各版本采用同一展开控件。箭头及标题行空白区共享整行悬停背景，可展开或收起当前版本。Latest 仅决定初始展开项。展开控件可独立聚焦，提供版本名称和当前展开状态，Enter、Space 均切换内容并保留焦点。版本标题是另外一个可聚焦的详情链接。激活标题链接进入详情，返回时恢复列表滚动位置，并将焦点还给原先的标题。从仓库概览进入详情或原条目已消失时，返回后聚焦 Releases 标签。附件摘要使用代码字体 Google Sans Code，并可复制完整值。
- **附件大小按 1024 进制单位**：采用 1024 进制换算显示 `B / KB / MB / GB`（与 GitHub 网页实测一致：OPanel 2.2.12 首条附件 `61,464,560 bytes` 除以 `1024²` 显示 **`58.6 MB`**），完整摘要可复制，点击附件链接后才走外部打开。
- **附件本地展示与收起**：默认展示前 **10 个上传附件 + 全部源码归档包**并标明总数，其余已加载附件通过本地披露控件就地展开/收起，且按版本记住展开状态，不把长附件列表全部平铺撑爆阅读流。

---

## 9. 分页与续读策略

**核心规则**：按列表用途二选一，**无普通手动 `Load more` 混合模式**。

### 9.1 两类模式明确分工

| 模式 | 适用用途与特征 | 页面归属 |
| --- | --- | --- |
| **模式 A：触底续读（Continuous Append）** | 连续阅读、时间流或流式发现，用户无需记住“第几页” | **已合入 `main`**：Home Feed（`src/ui/home/mod.rs`）、Notifications（`src/ui/notifications/mod.rs`，#190）、Profile Repositories（`src/ui/profile/owned_repositories.rs`，#190）、Command Palette 远端六类搜索（`src/ui/palette.rs`、`src/ui/palette/search.rs`，#190）、Commit History（`src/ui/repository/history/`，#191，跨页同日无缝合并）。另有 Issue 详情与 PR Conversation 评论活动流（`src/ui/issue_detail/`、`src/ui/pr_conversation/`，#187）、Releases 列表（`src/ui/repository/releases/`，#189）。 |
| **模式 B：页码分页（Numbered Pagination）** | 需要跨页定位、返回某页、总量庞大或受接口/性能边界约束 | **明确保留页码**：<br>1. **仓库与全局 Issues / PRs 列表**（`src/ui/work_list_pager.rs`，由 `src/ui/global_work_items/`、`src/ui/repository/issues/`、`src/ui/repository/pulls/` 消费）；<br>2. **PR Files changed**（`src/ui/pr_files/`，页作用域工具栏翻页）。 |

> **关键语义澄清**：**触底续读绝不是“重载已读内容”**！滚底触发的是向尾部追加下一页，已读条目、选中态、滚动位置与焦点保持不动；主动重载整页仍由顶栏固定工具栏 `tab-refresh`（`src/ui/shell_refresh.rs`）显式触发。

### 9.2 分页行为与设计要求

- **触底续读护栏（[L015](../LESSONS.md#l015虚拟列表的未知高度不能当成内容耗尽)）**：① 虚拟列表按已测量末行边界或逻辑锚点触发，禁止把未知高度或小 `max_offset` 判为到底；② 首屏不足一屏或筛选未填满视口时有界自动补页；③ 浮层覆盖时暂停自动触发，关闭后复检视口（#190）；④ 追加中尾部显示紧凑 spinner；⑤ 追加失败保留已读内容，仅尾部提供**一次性局部 Retry**（故障恢复，不属于手动 `Load more` 翻页）；⑥ 离线缓存首屏不自动发起联网续读，须先经同代次缓存校验或在线首屏校验。
- **页码分页护栏（`src/ui/work_list_pager.rs`）**：仅一页且无下一页/摘要时隐藏；翻页期间禁用并发翻页；失败停留当前页保旧数据；切回已访问页命中本地缓冲。

- **分页控件（设计要求）**。根据内容区实测宽度显示页码，省略号打开可滚动的隐藏页菜单。菜单可列出尚未读取的中间页。可选择的范围取决于接口的可达性，即使已有总数也要考虑服务端搜索上限、有效游标和请求额度。可按页寻址或已有缓存的页可直接选择。游标接口从最近的已知位置进行可取消、有界的前台定位，并缓存中间结果。超出可达范围时保留已确认的续页入口，缺少总数时同样按有效链接推进。
- **邻页预取（设计要求）**。首页向后预取 3 页，末页向前预取 3 页，中间页前后各 2 页，遵守有效范围、游标和请求额度。后台读取保持当前页的行、焦点和滚动位置稳定，只在等待用户选中的页时显示加载图标。成功、失败或取消时结束该图标。
- **选中已预取或已缓存的页（设计要求）**。在同一账号与授权、查询和集合代次内，按选中页的实际地址消费缓存或接管在途请求。不同游标只有经接口确认等价才可互换。离线时保留或恢复该页已确认的前向、反向与尾页地址，首选地址未命中时按其他已知地址逐一精确查找。验收使用同一集合代次的四页 Issues 快照。第 2 页保留前向地址，第 4 页保留尾页地址，第 3 页只经反向地址缓存。离线重启后打开第 4 页，在夹具中让第 3 页的后台预取保持未派发，确认点击前没有第 3 页的内存结果、在途读取或已访问记录。以此时的缓存请求计数为基线，在分页控件上选择第 3 页。检查本次选择自身先按前向地址未命中、再按反向地址精确命中，并显示正确的行。

---

## 10. 导航、标签复用与返回【已实现事实】

详细生命周期见 [正式页面接入](shell-page-integration.md)。

- **统一单例复用（`Shell::navigate`）**：大小写不敏感按资源身份“打开或激活”，不支持同资源重复标签：路由页单例（Home/Settings/Notifications/全局 Issues/PRs）、仓库按 `owner/repo`、Issue 与 PR 按 `kind + owner/repo + number` 分开、他人主页按 `host + login`。
- **禁止擅改目的地（[L016](../LESSONS.md#l016缺少内部页面不能自行改写导航目的地)）**：已规划为应用内页面的入口不得因能力未完擅自改外链；仅已校验 `http(s)` 外链与显式点击的附件走系统浏览器。
- **账户隔离与标签关闭**：每账户独立内存 workspace（以 `host + 数字 ID` 隔离，重启从 Home 开始）；普通切标签保滚动/焦点/阅读状态；关非活动不切页、关活动切左邻否则右邻、关末页建 Home。
- **页内子视图返回**：清晰标明返回目标（如 `← Back to Releases`、`Back to commits`），返回保留已读页、筛选条件与滚动位置，并归还焦点。

---

## 11. 异步加载、缓存与错误处理

- **基本纪律**：`render` 零阻塞 I/O；异步回写发布前同时校验账户上下文、`is_current`、资源代次与独立**写意图代次**（[L019](../LESSONS.md#l019写操作旁的旧读取要用写意图代次拦截)）。
- **状态分级呈现（`src/ui/compact_status.rs`）**：
  - **进行中的反馈（设计要求）**。保留已显示的可用内容。当前页或正在阅读的区域尚在加载时显示紧凑的加载图标，续读图标置于已有内容末尾。界面不得以 `Partial result` 或 `Partial results` 表示进度。缓存首屏、刷新期间和刷新成功后均隐藏 `Cached`。仅在刷新确认失败且仍显示有效缓存时，显示缓存标识和对应的重试入口。达到服务端上限或请求已经停止时结束加载图标，必要时说明具体限制。
  - **加载**：局部用 `compact_status::loading`（16px 槽 spinner + aria/tooltip）；整页刷新由 `tab-refresh` 原位转 spinner 防重入，取消旧刷新须交接在途分区的 Loading 所有权（[L030](../LESSONS.md#l030取消刷新工作后必须交接加载态的所有权)）。
  - **瞬态失败保旧**：网络/超时/5xx/限流失败且有合法缓存时，保留已读内容 + `compact_status::cached` + 局部 `Retry`，不擦除兄弟分区。
  - **权威拒绝、撤权与限流（设计要求）**。按 [GitHub 错误分类](../src/github/error.rs) 处理响应。确认身份不符、授权撤销、需要 SSO 授权或目标资源拒绝访问时，立即清除受影响授权范围内的受限内容，包括由辅助请求发现的授权变化。分类后仍无法据以确认撤权的辅助 403/404，仅影响所查资源。例如 PR 上下文返回 404 而 Files 接口仍可读时，保留已授权的 diff。确认限流后按瞬态失败处理，保留已获授权的内容。缓存清理边界见[缓存策略](cache-strategy.md)。
  - **PR Files 尚需验收的场景**。
    - 同一授权范围的 SSO 拒绝应使 Files、Conversation 正文与标题、工作区标签、已打开的命令面板及缓存中的受限值同时失效。组合验收须覆盖已有授权快照的刷新和完全没有缓存的首次读取。已有快照时，保持带标题的命令面板打开，检查拒绝到达后原结果及重新打开的面板。冷启动时也应拒收旧代次尚在途的首次 Conversation 成功响应。两种情况下，后续响应、界面重开和离线读取都应保持受影响的正文、共享标题、面板结果和持久缓存已经清除。其余有独立有效授权的资源可继续阅读。这一项同时涉及 Files 和共享页头，仍需组合验收。
    - Files 列表和展开处的 blob 读取都要识别仅由 403 正文报告的二级限流。保留已授权的 diff，在受影响位置提供局部重试；明确限流时跳过权限探测。若含义不明的 blob 403/404 触发的 Files 探测本身被限流，也按该限流恢复。退避期间，翻页、顶栏刷新和展开其他缺口共用相同的受限请求范围。按服务端给出的时间恢复；缺少可用时间信号时首次至少等待一分钟，持续受限再退避。当前仅靠正文说明二级限流的 403 会落入 Forbidden，Files 可能清空 diff。辅助 Files 探测被限流时，blob 路径返回原始对象错误，会丢失局部重试。传输层虽读取重置时间，当前限流错误只传递 Retry-After 秒数，各入口也尚未共享退避截止时间。实现需保留限流类型和可用的服务端时间，并在发送每个受影响请求前检查相同作用域的截止时间。[限流策略](github-api-capabilities.md) · [Files 读取](../src/data/pr_files.rs)
    - **退避验收**。从传输层的原始响应开始，使用受控时钟与请求计数。将每组独立用例的起点设为 Unix 时间 `1800000000`。
      - 带 `Retry-After: 90` 时，预期截止时间为 `1800000090`。主限流响应仅带 `X-RateLimit-Remaining: 0` 和 `X-RateLimit-Reset: 1800000240` 时，预期截止时间为 `1800000240`。
      - 二级限流不带时间信息时，记录首次退避时长并验证至少为 60 秒。在首次期限届满后再次收到同类响应，第二次等待须长于第一次。
      - 每组均检查期限前翻页、局部重试、顶栏刷新和展开其他缺口都不增加受影响请求数。推进时钟至各自的期限后，一次显式 Retry 只发出一次读取并可恢复内容。
      - 在同一受控时钟下，让含义不明的 blob 拒绝触发一次 Files 探测，由探测返回 `Retry-After: 90`。以探测响应后的 Files 和 blob 请求数为基准，已显示的 diff 保持可读。在 `1800000089` 依次尝试翻页、原缺口重试、顶栏刷新和展开其他缺口，两类请求均增加 0 次。在 `1800000090` 从原缺口重试一次，成功恢复该处内容，blob 请求增加 1 次，Files 请求增加 0 次。
  - **永久读取上限（如超 2 MiB）**：标为未知并说明原因，**不给注定失败的 Retry**（[L031](../LESSONS.md#l031摘要只需要的字段不要让正常路径先取整份数据永久的读取上限不能配重试)）。
  - **确认空态 vs 可选缺失 vs 重启未验证**：确认空态用中性文字或 `compact_status::empty`（绝不用 warning 三角）；可选缺失整段省略（[L014](../LESSONS.md#l014可选内容缺失不是错误卡片)）；重启后 `PendingVerification` 保持中性提示（`src/ui/settings/accounts.rs` 的 `authorization`）。
  - **多步写操作（[L018](../LESSONS.md#l018多步写操作必须保留已确认的中间事实)）**：禁止未确认乐观成功；前步确认、后步失败时保留已确认中间事实并只暴露剩余步骤重试，tombstone 防旧刷新复活。

---

## 12. 图标、头像与动效【已实现事实】

- **图标与头像**：图标取 Ely Lucide（`Xs 12px / Sm 16px / Md 20px`）与统一 16px 自绘 Issue 状态环（`work_item_visuals::render_issue_list_glyph`）。头像（`src/ui/avatar.rs`）区分人类圆形与 Bot 圆角方形，加载/失败以同尺寸 initials 占位不回流，圆角直接设在图片节点并由 `VisibleAvatar` 拦截空交集 mask 防 150% DPI 离屏细条（[L011](../LESSONS.md#l011裁切要核对实际绘制节点与设备像素边界)）。
- **动效铁律**：所有动效均须**可逆续接**、**静止零帧**（收敛即停 `request_animation_frame`）、**遵循 `reduced_motion`**（启用时直接落终态）。

| 动效 | 源码 | 参数与约定 |
| --- | --- | --- |
| 左右侧栏开合 | `src/ui/geometry.rs`、`sidebar_state.rs`、`right_sidebar/state.rs` | `200ms` `ease_out_cubic`；拖动/resize 立即中断接管 |
| 滚动条 / Sash 淡入淡出 | `src/ui/scroll/fade.rs`、`pr_files/navigator.rs` | `140ms`（滚动条 smoothstep、sash ease-out）。滚动条完全淡出时，轨道和滑块释放命中区，让正文可以点击、选字。sash 指示器透明时保留拖拽命中区 |
| 页内 Tab 下划线 | `src/ui/tab_underline.rs` | `180ms` `ease_out_cubic`；resize/DPI/badge/scroll 直接采纳不误滑 |
| 离散滚轮内容平滑 | `src/ui/scroll/motion.rs` | `~130ms` `ease_out_cubic`；触控板与 Touch 直通，thumb/reveal 取消缓动 |
| 左右侧栏活动行底色 | `src/ui/sidebar_active.rs` | 阻尼弹簧（`Spring`）；2px 边缘指示条当帧立即切换 |
| 会话标签关闭按钮 | `src/ui/tabs.rs` | `0ms` 即时显隐，无渐变 |

- **文档图片与 SVG**：按稳定显示网格重采样并受预算与撤权约束，支持延迟 CSS 动画帧、内嵌资源、EXIF 方向与 GPU atlas 回收（[L023](../LESSONS.md#l023有效图片字节不能证明-svg-内容已经正确显示)、[L025](../LESSONS.md#l025像素直传要迁移完整的解码与回收契约)、[L026](../LESSONS.md#l026几何驱动优化要验证真实滚动范围与稳定布局)）。

---

## 13. 键盘、IME、多 DPI 与紧凑宽度【已实现事实】

- **全局快捷键与焦点序（`src/ui/mod.rs` 的 `Shell::bind_keys`）**：`Ctrl+K`（Palette；内切类别 `Alt+1`–`Alt+7`）、`Ctrl+W`（关活动标签）、`Ctrl+Tab` / `Ctrl+Shift+Tab`（切标签）、`Esc`（关浮层/弹窗、取消拖拽）。搜索入口与会话标签条置 `tab_index(-1)` 排在长仓库列表前。
- **中文 IME 共存（[L003](../LESSONS.md#l003按键归属要在按键绑定之前决定)）**：含文本输入的浮层必须用 `intercept_keystrokes` 决策 `Enter`/方向键/`Esc` 并放行组合态（marked range）；弹窗与菜单关闭后归还焦点至原触发控件。
- **多 DPI（100% / 125% / 150%）**：核查空祖先 mask 防护、浅色圆角 `border_color.opacity(0.0)` 防黑缝、单边 1px 框防双画与高 DPI 图片网格；无头测试不替代真机 Windows 原生窗口与输入验收（[L002](../LESSONS.md#l002模拟验证要写清边界)）。
- **紧凑宽度基线（最小窗口 `880×560`）**：

| 宽度条件 | 响应行为 | 源码 |
| --- | --- | --- |
| `880×560` 最小窗 | 左栏上限让位至 `265px`（保 island `600px`）；右栏展开仍并排（保 island `540px`、右栏下限 `180px`） | `src/ui/geometry.rs`、`sidebar_state.rs`、`right_sidebar/state.rs` |
| 左栏呈现宽 `< 184px` | 底部四入口锁存为 `More` 菜单 | `src/ui/geometry.rs` |
| 视口宽 `< 760px` | Home/Feed 与 Settings 切窄屏布局 | `src/ui/home/mod.rs`、`src/ui/settings/layout.rs` |
| 内容宽 `< 560px` | PR Files changed 由并排切上下堆叠 | `src/ui/pr_files/mod.rs` |

---

## 14. 自查清单与规范审阅范围

### 14.1 PR 与设计自查清单【设计要求】

1. **共享权属**：是否复用 §1 唯一组件与常量，无重复实现？
2. **双主题与对比度**：Geek Neutral 与 Ely Light 下灰阶、状态色、标签 AA 对比度、透明图衬底与投影是否正常？
3. **几何与滚动**：混排是否锁行盒？首尾留白是否归属滚动内容？列表尾侧通道是否避开行底色？
4. **交互与 IME**：是否全用 `.focus_visible` 且 0px 抖动？underline tabs 是否不涂 hover 底色？浮层是否放行 IME 组合态？
5. **字体回退**：等宽区含中文是否走 `script_runs`？tooltip/浮层根是否自带 `theme.font_family`？
6. **数据与分页**：是否按规则使用 `months/years`、1024 进制附件单位与前 10 项本地展开/收起、仓库 PR 去冗余状态、可选缺失静默省略，以及按用途选定触底续读或页码分页？
7. **异步与边界**：瞬态失败保旧、权威拒绝清空、永久上限去 Retry、多步写保中间态，以及 `880×560` 与 100%/150% DPI 是否核验？

### 14.2 适用范围

负责人已批准本规范。审阅新交互时结合 §14.1 和正式页面的实际行为核对。搜索入口的键盘焦点样式，以及全局 PR 和 Home 列表的状态文案，仍可作为独立体验问题评估。
