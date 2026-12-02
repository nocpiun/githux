# Githux UI 设计规范

更新：2026-12-02。以当前 `main`（`d47fc32`）正式 Githux Windows 应用（Rust + GPUI 0.3.10 + Ely）为样本提炼，供后续设计、实现与 PR 评审共同使用。

> **审阅与状态标注**（本规范当前为 Draft + `pending`，待负责人亲自审阅）：
> - **【已实现事实】**：当前 `main` 源码与测试已落地、可按路径复查的组件、token 与几何；源码/测试通过不等于真实 Windows 原生观感已验收（[L002](../LESSONS.md#l002模拟验证要写清边界)）。
> - **【负责人刚确认方向】**：负责人已拍板的明确方向；新开发直接遵循，存量分叉按后续任务收口。
> - **【待审规则】**：尚待负责人确认的少数具体细则或未决边界；已拍板事项不重复列回待审。

---

## 0. 定位、冲突处理与语汇转译

- **单一维护分工**：本文维护跨页面、跨组件的**核心规则、共享权属、正反例与导航索引**；各子系统深层实现契约保留在原主题文档，不重复抄写：[深色主题与阴影](theme.md) · [左栏](sidebar-layout.md) · [右栏](right-sidebar.md) · [统一滚动](scrolling.md) · [字体清单](../assets/fonts/README.md) · [页面接入](shell-page-integration.md) · [缓存策略](cache-strategy.md) · [产品约定](product.md)。
- **规范冲突升级流程【待审规则】**：新需求、上游 API 形态或实现方案与已批准规范冲突时，Agent 不得静默破例或照搬 API 字段当展示（[L017](../LESSONS.md#l017新页面不得把-api-字段直接变成产品展示)），必须向负责人说明：① 具体冲突条款与控件路径、② 理由与证据、③ 可选方案与代价。**负责人最新明确指令优先**，决定后回写本规范与所属主题文档。
- **GitHub 参照的本项目语汇转译【已实现事实】**：

| GitHub 网页参照 | Githux 桌面原生语汇 | 权威入口 |
| --- | --- | --- |
| 浏览器标签 + 网页顶栏导航 | 两层独立导航：island 顶部**应用会话标签条**（多资源会话）+ 页内**横向内容标签条**（单页分区） | `src/ui/tabs.rs`、`src/ui/content_tabs.rs` |
| 网页全局搜索框 | 顶栏右上固定按钮入口（`SearchEntry`）唤起 **Command Palette / 全局搜索**（本地 + 分类远端 + 直开 `owner/repo`） | `src/ui/chrome.rs`、`src/ui/palette.rs` |
| 侧边抽屉 / 仓库列表 | 可调宽可收起**左栏**（`Pinned → Your repositories → 组织 → 其他个人`）+ 可选**右侧工作区标签树**（最多两层） | [左栏](sidebar-layout.md)、[右栏](right-sidebar.md) |
| Primer 卡片盒与外框阴影 | Ely 四级平面阶梯（`window / page / raised / well`），正文自然融合；仅真实悬浮表面用投影 | `src/ui/surface.rs`、`src/ui/elevation.rs` |
| Octicons / Primer 状态与语言色 | Ely Lucide 图标 + `work_item_visuals` 语义色 + 固定修订 **GitHub Linguist** 语言色表 | `src/ui/work_item_visuals.rs`、`src/ui/repository_overview/language_colors.rs` |
| 网页混杂分页与 Load more | 按用途二选一：**滚底追加**（连续阅读/动态流）或**页码分页**（跨页定位/技术边界），无手动 `Load more` 混合模式 | 见 [§9 分页与续读](#9-分页与续读策略负责人刚确认方向) |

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
- **正例 / 反例**：正例 `src/ui/island.rs:165-172`（零黑缝圆角重绘）、`src/ui/right_sidebar/render.rs`（镜像 0px 间隙 sash）；反例仅用 `rounded().overflow_hidden()` 截断语言条，或把跨平台产品入口藏进 `cfg!(target_os = "windows")`。

---

## 3. 表面层级、投影与浮层【已实现事实】

详细实测见 [阴影与浮层](theme.md#阴影与浮层)。

- **四级平面阶梯（`src/ui/surface.rs`）**：`window (bg)` → `page (surface)` → `raised (overlay)` → `well (sunken)`。列表行、页头、Tab 条、分区表单块保持平面，靠间距、1px `colors.border` 与中性底色分层，不做叠卡。
- **投影极简规则（`src/ui/elevation.rs`）**：
  - 项目自绘阴影只通过 `elevation::attach` 取 `Elevation::Floating`（放弃 150% DPI 几乎不可见的 `Raised`），当前仅允许两处：`sidebar-toggle` 与 `tab-drag-ghost`。
  - Ely 浮层各自持有一层、不再叠加：Command Palette 用 `Elevation::Modal`（`src/ui/palette.rs:692`）；侧栏 `More` 菜单、`Tooltip`、`Select` 下拉用 `Elevation::Floating`。
- **应用级模态与菜单**：凭据弹窗（`src/ui/settings/accounts.rs:573`）用 Ely `Dialog` 全窗 scrim + 焦点陷阱 + `Esc` 取消 + 关闭回原焦点 + 重开清旧输入；弹出菜单配透明 dismissal shield 防外点穿透，窗口尺寸或侧栏模式变化即关闭。
- **正例 / 反例**：正例 `src/ui/elevation.rs` 随 `palette.shadow` 分模式取色；反例给每条列表行加阴影，或写死黑色投影导致浅色模式发脏。

---

## 4. 间距、对齐与光学几何【已实现事实】

- **正式页面几何（`src/ui/page_layout.rs`）**：`PAGE_GUTTER = 16px`、`PAGE_HEADER_INSET = 8px`（仅标题行再内缩，不连带推列表）、`PAGE_TOP = 16px`、`PAGE_BOTTOM = 8px`、`PAGE_HEADER_HEIGHT = 40px`；详情阅读列最大宽 `DETAIL_COLUMN_MAX_WIDTH = 920px`，评论正文上下内缩 `16px`（`src/ui/work_item_chips.rs`）。
- **滚动几何归属（[scrolling.md](scrolling.md)）**：
  - 纵向列表保留固定 `LIST_BAR_LANE = 8px` 尾侧通道（隐藏不收起防重排），行底色不压滚动条；可见间隙普通区 `overlay(1.5, 8.0)`，文件树与仓库 PR 列表 `overlay(2.5, 8.0)`；
  - 首尾呼吸留白必须归属可滚动内容（`ContentInsets` / `InsetListTarget` / `with_trailing_overdraw`），禁止留在 native viewport 之外造成中段滚动遮挡带。
- **真实几何对齐与光学补偿（[L017](../LESSONS.md#l017新页面不得把-api-字段直接变成产品展示)）**：
  - **混排显式锁行盒**：`Google Sans Code` 与 `Githux UI` 混排单行必须统一 `line_height`（如 `src/ui/work_item_row.rs:325-332` 显式设标题 `body * 1.5`、元信息 `tiny * 1.5`），不能只靠 `items_center`；
  - **Noto Sans SC 光学上提**：工作条目行高 `56px` 使用 `pt(7.0) / pb(9.0) / gap(3.0)`（`src/ui/work_item_row.rs:596-604`），补偿字形墨迹偏下；
  - **跨区对齐**：工作条目元信息左内缩 `icon_size(Sm) + 0.5rem` 对齐标题起点（`src/ui/work_item_row.rs:332`）；左栏分组标题对齐 `SIDEBAR_PADDING + 8 = 16px`；右栏无子项仓库省略折叠槽使图标对齐独立页；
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

### 7.2 页内横向 Underline Tabs【已实现事实 + 负责人刚确认方向】

- **统一实现**：仓库页 Tabs、PR 详情 Tabs、Settings 窄屏 Tabs、Profile Tabs 属同类控件，统一归属 `src/ui/content_tabs.rs` + `src/ui/tab_underline.rs`（单行不换行、尾部附件固定、2px `colors.accent` 滑动底线、1px 共享基线不双画、隐藏 `MEDIUM` sizer 锁宽防切换抖动、方向键/Home/End/Enter/Space 完整支持）。
- **【负责人刚确认方向】同类 underline tabs 不涂 hover 底色**：指针悬停仅提升文字色至 `colors.fg`，不涂 `colors.hover` 背景；键盘聚焦用 `.focus_visible` 中性背景（不用边框，避免偏移下划线测量）。
- **正例 / 反例**：正例 `src/ui/content_tabs.rs:137` 与 `src/ui/settings/layout.rs:213`；**现存反例** `src/ui/profile/render.rs:447`（仍涂 `.hover(|tab| tab.bg(hover))` 且未复用 `content_tabs`）与 `src/ui/chrome.rs:86`（`SearchEntry` 仍用 `.focus(...)`），待后续收口。

### 7.3 应用会话标签条与分段筛选器【已实现事实】

- **会话标签条（`src/ui/tabs.rs`）**：固定 `168×26px`、不压缩不换行、溢出横向滚动；Issue/PR 标签优先保全 `#number` 截断 `owner/repo`；纯中性状态无蓝框；关闭按钮仅 hover/active 即时显隐且占槽不移位；中键任意位置单次关闭且不先激活；按稳定 `TabId` 拖拽排序；右侧固定 `tab-refresh` 与右栏开关。
- **分段筛选器**：仓库 Issues（Open/Active/Closed）与 PRs（Open/Closed）统一用 Ely `SegmentedControl`（`ControlSize::Sm`）；写操作权限由服务端字段（如 `viewerCanClose`/`viewerCanReopen`）驱动，不可写时禁用并说明原因。

---

## 8. 列表、分组、时间与数据呈现

### 8.1 工作条目行与 PR 列表去冗余状态【已实现事实 + 负责人刚确认方向】

- **共享两行结构（`src/ui/work_item_row.rs`，高 `56px`）**：上行 = 16px 状态图标 + 标题链接 + 最多 3 标签与 `+N`；下行 = `#number` + 仓库链接（库内省略/全局单链/Home 分拆）+ 分类元数据 + 作者 + 评论数 + 相对时间。
- **【负责人刚确认方向】PR 列表去冗余状态**：行首彩色 PR 图标（Open/Draft/Merged/Closed）加 tooltip 与无障碍名已明确状态，元信息行不再重复打印 `"Open"`/`"Merged"`/`"Closed"`/`"Draft"` 文字。
  - **正例参照**：仓库 Issues 列表（`src/ui/repository/issues/view.rs:383`）传 `StateMetadata::IssueType` + 图标 tooltip，已无冗余状态文字；
  - **现存反例（待收口）**：仓库 PR 列表（`src/ui/repository/pulls/view.rs:416`）、全局 PR 列表（`src/ui/global_work_items/rows.rs:124`）及 Home 列表（`src/ui/home/rows.rs:331`）仍传 `StateMetadata::Label`。

### 8.2 分组、时间线与可选内容省略【已实现事实】

- **左栏仓库分组**：固定顺序 `Pinned → Your repositories → 组织 → 其他个人 → 未知`，每组标题带去重后实际绘制行数（无聚合 `Repositories (N)`），空组省略，Pin 悬停/聚焦显露且不导航。
- **可选内容缺失不是错误（[L014](../LESSONS.md#l014可选内容缺失不是错误卡片)）**：确认空概览组（零 dependents/contributors/commits）、Profile 缺失 README、星标缺描述与空 PR 正文均整段静默省略，不留空行间距、不画错误卡或 Retry。
- **详情时间线（`src/ui/detail_timeline.rs`）**：居中轨道带节点微染色淡出（12px）；PR 合并触发的隐式关闭合并为单行，独立关闭/重开保留；人类圆形、Bot 圆角方形头像。

### 8.3 远期相对时间用 `months / years`【负责人刚确认方向】

- **现存实现（待升级）**：`src/ui/relative_time.rs` 目前最高只到天（`N days ago`），久远条目会出现 `"385 days ago"` 等难读文本。
- **已确认规则**：近期保留秒/分/时/天（`Just now` / `minute(s)` / `hour(s)` / `Yesterday` 或 `1 day` / `days`）；远期日期统一升级为 **`months / years`**（如 `1 month ago` / `N months ago` / `1 year ago` / `N years ago`），集中由 `src/ui/relative_time.rs` 唯一维护。所有时间节点须在 tooltip 与 `aria_label` 保留原始精确时间戳，非法/缺失值继续诚实显示 `"Time unavailable"`。

### 8.4 附件大小按 1024 进制单位展示【负责人刚确认方向】

- **现存反例（待升级）**：`src/ui/repository/releases/view.rs:533` 直接渲染原始字节 `format!("{} B", asset.size)`。
- **已确认规则**：按 **1024 进制（二进制换算）** 格式化为人类可读单位 `B / KB / MB / GB`（与 GitHub 网页实测一致：OPanel 2.2.12 首条附件 `61,464,560 bytes` 除以 `1024²` 显示 **`58.6 MB`**），tooltip / 无障碍名可保留精确字节数。抽为单一共享格式化函数，供 Releases 及后续附件列表复用。

### 8.5 Releases 的 `latest` 默认展开【负责人刚确认方向】

- **现存实现（待升级）**：`src/ui/repository/releases/view.rs` 当前把全部版本折叠为标题行，查看最新版本需多一次点击进入详情再点 `← Back to Releases`。
- **已确认规则**：进入 Releases 页时，已核实的 **`latest` 版本默认展开**显示发行说明（`ReaderView` `MarkdownLayout::FlushFlow`）与按单位格式化的附件列表；历史旧版本保持紧凑折叠/按需查看。无正式 `latest`（如仅有 draft/prerelease 或未核实离线快照）时的默认回退与展开形态列于 [§14.2 待审细则](#142-待负责人审阅的少数开放细则待审规则)。

---

## 9. 分页与续读策略【负责人刚确认方向】

**核心决定**：不是所有列表都滚底自动续读，也不是所有列表都画页码；**按列表用途二选一，消除普通的手动 `Load more` 混合模式**。

### 9.1 两类模式适用边界

| 模式 | 适用用途与特征 | 明确归属页面 |
| --- | --- | --- |
| **模式 A：滚底追加（Continuous Append）** | 连续阅读、按时间流或流式浏览、用户不关心“第几页”的列表 | **已实现**：Home Feed（`src/ui/home/mod.rs`）。<br>**待从手动 `Load more` 收口**：Notifications（`src/ui/notifications/mod.rs:1270`）、Profile Repositories（`src/ui/profile/owned_repositories.rs:305`）、Releases 列表（`src/ui/repository/releases/view.rs:333`）。 |
| **模式 B：页码分页（Numbered Pagination）** | 需要跨页定位、返回某页、总量庞大或受接口/性能边界约束的列表 | **明确保留页码**：<br>1. **仓库与全局 Issues / PRs 列表**（`src/ui/work_list_pager.rs`，由 `src/ui/global_work_items/mod.rs`、`src/ui/repository/issues/view.rs`、`src/ui/repository/pulls/view.rs` 消费）；<br>2. **PR Files changed**（`src/ui/pr_files/mod.rs:354`，页作用域工具栏翻页）。 |

> **关键语义澄清**：**触底追加绝不是“重载已读内容”**！滚底触发的只是向尾部追加下一页，已读行、滚动位置与焦点保持不动；主动重载整页仍由顶栏固定工具栏 `tab-refresh`（`src/ui/shell_refresh.rs`）显式触发。

### 9.2 执行护栏【已实现事实】

- **滚底追加护栏（[L015](../LESSONS.md#l015虚拟列表的未知高度不能当成内容耗尽)）**：① 虚拟列表按已测量行边界或逻辑锚点触发，禁止把未知高度或小 `max_offset` 判为到底；② 首屏不足一屏或过滤后为空时有界自动补页；③ 追加中尾部显示紧凑 spinner；④ 追加失败保留已读内容，仅尾部提供**一次性局部 Retry**（故障恢复手段，不属于常态 `Load more` 翻页）；⑤ 离线缓存快照不触发联网续读。
- **页码分页护栏（`src/ui/work_list_pager.rs`）**：仅一页且无下一页/摘要时隐藏；翻页期间禁用并发翻页；失败留在当前页保旧数据；切回已访问页命中本地页缓冲。
- **少数边界待确认**：Commit History（`src/ui/repository/history/view.rs:261`，当前 Previous/Page/Next）、Issue/PR 详情评论流（`src/ui/issue_detail/render.rs:736`、`src/ui/pr_conversation/comments.rs:286`）与 Command Palette 远端搜索（`src/ui/palette/search.rs:85`，受 Search API 严限流）三处归属列于 §14.2。

---

## 10. 导航、标签复用与返回【已实现事实】

详细生命周期见 [正式页面接入](shell-page-integration.md)。

- **统一单例复用（`Shell::navigate`）**：大小写不敏感按资源身份“打开或激活”，不支持同资源重复标签：路由页单例（Home/Settings/Notifications/全局 Issues/PRs）、仓库按 `owner/repo`、Issue 与 PR 按 `kind + owner/repo + number` 分开、他人主页按 `host + login`。
- **禁止擅改目的地（[L016](../LESSONS.md#l016缺少内部页面不能自行改写导航目的地)）**：已规划为应用内页面的入口不得因能力未完擅自改外链；仅已校验 `http(s)` 外链与显式点击的附件走系统浏览器。
- **账户隔离与标签关闭**：每账户独立内存 workspace（以 `host + 数字 ID` 隔离，重启从 Home 开始）；普通切标签保滚动/焦点/阅读状态；关非活动不切页、关活动切左邻否则右邻、关末页建 Home。
- **页内子视图返回**：清晰标明返回目标（如 `← Back to Releases`、`Back to commits`），返回保留已读页、筛选条件与滚动位置，并归还焦点。

---

## 11. 异步加载、缓存与错误处理【已实现事实】

- **基本纪律**：`render` 零阻塞 I/O；异步回写发布前同时校验账户上下文、`is_current`、资源代次与独立**写意图代次**（[L019](../LESSONS.md#l019写操作旁的旧读取要用写意图代次拦截)）。
- **状态分级呈现（`src/ui/compact_status.rs`）**：
  - **加载**：局部用 `compact_status::loading`（16px 槽 spinner + aria/tooltip）；整页刷新由 `tab-refresh` 原位转 spinner 防重入，取消旧刷新须交接在途分区的 Loading 所有权（[L030](../LESSONS.md#l030取消刷新工作后必须交接加载态的所有权)）。
  - **瞬态失败保旧**：网络/超时/5xx/限流失败且有合法缓存时，保留已读内容 + `compact_status::cached` + 局部 `Retry`，不擦除兄弟分区。
  - **权威拒绝与撤权（[L022](../LESSONS.md#l022撤权判定不能靠定时探测的最近结果)、[L031](../LESSONS.md#l031摘要只需要的字段不要让正常路径先取整份数据永久的读取上限不能配重试)）**：401/403/SSO/404/身份不符或撤权时**立即清空并替换**私有/受限内容，授权令牌失效永不复活。
  - **永久读取上限（如超 2 MiB）**：标为未知并说明原因，**不给注定失败的 Retry**（[L031](../LESSONS.md#l031摘要只需要的字段不要让正常路径先取整份数据永久的读取上限不能配重试)）。
  - **确认空态 vs 可选缺失 vs 重启未验证**：确认空态用中性文字或 `compact_status::empty`（绝不用 warning 三角）；可选缺失整段省略（[L014](../LESSONS.md#l014可选内容缺失不是错误卡片)）；重启后 `PendingVerification` 保持中性提示（`src/ui/settings/accounts.rs:34`）。
  - **多步写操作（[L018](../LESSONS.md#l018多步写操作必须保留已确认的中间事实)）**：禁止未确认乐观成功；前步确认、后步失败时保留已确认中间事实并只暴露剩余步骤重试，tombstone 防旧刷新复活。

---

## 12. 图标、头像与动效【已实现事实】

- **图标与头像**：图标取 Ely Lucide（`Xs 12px / Sm 16px / Md 20px`）与统一 16px 自绘 Issue 状态环（`work_item_visuals::render_issue_list_glyph`）。头像（`src/ui/avatar.rs`）区分人类圆形与 Bot 圆角方形，加载/失败以同尺寸 initials 占位不回流，圆角直接设在图片节点并由 `VisibleAvatar` 拦截空交集 mask 防 150% DPI 离屏细条（[L011](../LESSONS.md#l011裁切要核对实际绘制节点与设备像素边界)）。
- **动效铁律**：所有动效均须**可逆续接**、**静止零帧**（收敛即停 `request_animation_frame`）、**遵循 `reduced_motion`**（启用时直接落终态）。

| 动效 | 源码 | 参数与约定 |
| --- | --- | --- |
| 左右侧栏开合 | `src/ui/geometry.rs`、`sidebar_state.rs`、`right_sidebar/state.rs` | `200ms` `ease_out_cubic`；拖动/resize 立即中断接管 |
| 滚动条 / Sash 淡入淡出 | `src/ui/scroll/fade.rs`、`pr_files/navigator.rs` | `140ms`（滚动条 smoothstep、sash ease-out）；隐藏不构建元素 |
| 页内 Tab 下划线 | `src/ui/tab_underline.rs` | `180ms` `ease_out_cubic`；resize/DPI/badge/scroll 直接采纳不误滑 |
| 离散滚轮内容平滑 | `src/ui/scroll/motion.rs` | `~130ms` `ease_out_cubic`；触控板与 Touch 直通，thumb/reveal 取消缓动 |
| 左右侧栏活动行底色 | `src/ui/sidebar_active.rs` | 阻尼弹簧（`Spring`）；2px 边缘指示条当帧立即切换 |
| 会话标签关闭按钮 | `src/ui/tabs.rs` | `0ms` 即时显隐，无渐变 |

- **文档图片与 SVG**：按稳定显示网格重采样并受预算与撤权约束，支持延迟 CSS 动画帧、内嵌资源、EXIF 方向与 GPU atlas 回收（[L023](../LESSONS.md#l023有效图片字节不能证明-svg-内容已经正确显示)、[L025](../LESSONS.md#l025像素直传要迁移完整的解码与回收契约)、[L026](../LESSONS.md#l026几何驱动优化要验证真实滚动范围与稳定布局)）。

---

## 13. 键盘、IME、多 DPI 与紧凑宽度【已实现事实】

- **全局快捷键与焦点序（`src/ui/mod.rs:243`）**：`Ctrl+K`（Palette；内切类别 `Alt+1`–`Alt+7`）、`Ctrl+W`（关活动标签）、`Ctrl+Tab` / `Ctrl+Shift+Tab`（切标签）、`Esc`（关浮层/弹窗、取消拖拽）。搜索入口与会话标签条置 `tab_index(-1)` 排在长仓库列表前。
- **中文 IME 共存（[L003](../LESSONS.md#l003按键归属要在按键绑定之前决定)）**：含文本输入的浮层必须用 `intercept_keystrokes` 决策 `Enter`/方向键/`Esc` 并放行组合态（marked range）；弹窗与菜单关闭后归还焦点至原触发控件。
- **多 DPI（100% / 125% / 150%）**：核查空祖先 mask 防护、浅色圆角 `border_color.opacity(0.0)` 防黑缝、单边 1px 框防双画与高 DPI 图片网格；无头测试不替代真机 Windows 原生窗口与输入验收（[L002](../LESSONS.md#l002模拟验证要写清边界)）。
- **紧凑宽度基线（最小窗口 `880×560`）**：

| 宽度条件 | 响应行为 | 源码 |
| --- | --- | --- |
| `880×560` 最小窗 | 左栏上限让位至 `265px`（保 island `600px`）；右栏展开仍并排（保 island `540px`、右栏下限 `180px`） | `src/ui/geometry.rs`、`sidebar_state.rs`、`right_sidebar/state.rs` |
| 左栏呈现宽 `< 184px` | 底部四入口锁存为 `More` 菜单 | `src/ui/geometry.rs` |
| 视口宽 `< 760px` | Home/Feed 与 Settings 切窄屏布局 | `src/ui/home/mod.rs:1456`、`src/ui/settings/layout.rs:435` |
| 内容宽 `< 560px` | PR Files changed 由并排切上下堆叠 | `src/ui/pr_files/mod.rs:560` |

---

## 14. 自查清单与待审细则

### 14.1 PR 与设计自查清单【待审规则】

1. **共享权属**：是否复用 §1 唯一组件与常量，无重复实现？
2. **双主题与对比度**：Geek Neutral 与 Ely Light 下灰阶、状态色、标签 AA 对比度、透明图衬底与投影是否正常？
3. **几何与滚动**：混排是否锁行盒？首尾留白是否归属滚动内容？列表尾侧通道是否避开行底色？
4. **交互与 IME**：是否全用 `.focus_visible` 且 0px 抖动？underline tabs 是否不涂 hover 底色？浮层是否放行 IME 组合态？
5. **字体回退**：等宽区含中文是否走 `script_runs`？tooltip/浮层根是否自带 `theme.font_family`？
6. **数据与分页**：是否按规则使用 `months/years`、1024 进制附件单位、PR 去冗余状态、可选缺失静默省略，以及按用途选定滚底追加或页码分页？
7. **异步与边界**：瞬态失败保旧、权威拒绝清空、永久上限去 Retry、多步写保中间态，以及 `880×560` 与 100%/150% DPI 是否核验？

### 14.2 待负责人审阅的少数开放细则【待审规则】

以下仅列出尚未拍板的具体细则（已确认的 `months/years`、1024 进制附件单位、underline tabs 去 hover 底色、PR 去冗余状态、按用途选滚底追加或页码分页不再重复上交）：

1. **冲突升级流程（§0.2）**：是否确认三步上交流程作为全局协作规则？
2. **PR 去冗余状态的外延范围（§8.1）**：仓库 PR 列表已定去冗余；全局 PR 列表与 Home（混排 Issue/PR）是否同步去掉 `StateMetadata::Label`？
3. **Releases `latest` 默认展开的边界形态（§8.5）**：无正式 `latest`（仅有 draft/prerelease 或未核实快照）时默认展开首条还是全折叠？采用页内就地展开还是首条就地展开 + 旧版进详情？
4. **三处列表的分页归属（§9.2）**：Commit History（当前 Previous/Page/Next）、Issue/PR 详情评论流（当前 `Load more activity`）、Command Palette 远端搜索（受 Search API 限流）各自归入滚底追加、页码分页还是限流例外？
5. **存量反例的收口优先级**：`src/ui/profile/render.rs:447`（underline tabs 涂 hover 底色）、`src/ui/chrome.rs:86`（`SearchEntry` 用 `.focus`）及上述已确认方向的存量迁移顺序。
