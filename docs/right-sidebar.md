# 右侧栏：用树切换已打开的标签

已实现并接入正式 Shell（2026-12-01；原设计稿 2026-11-24）。目标场景：同时阅读几个仓库的 PR、Issue 时，顶部标签可能滚出视野；知道「在哪个仓库」就能从右侧找到原来的标签。左栏继续用于发现和打开资源。真实 Windows 窗口的视觉验收将在合并入 `main` 后由负责人统一完成。

![展开与收起两态：刷新右侧为固定开关；展开时 Home、Feed 让出空间，下方树仅有两层：完整仓库名与其已打开的标签；收起时正文恢复全宽。](design/right-sidebar-states.svg)

**开关位置：应用标签栏最右，紧跟刷新（[`src/ui/tabs.rs`](../src/ui/tabs.rs)）。** 使用「矩形右侧带分隔线」的 ghost 图标（`IconName::PanelRight`）；打开时显示选中底色，两态分别提供 `"Expand right sidebar"` / `"Collapse right sidebar"` 的 tooltip 与可访问名称。开关位于标签横向滚动区外、与刷新共用固定 `tab-toolbar`，右栏开合、标签溢出或刷新图标转动时都不移动。仓库页 Code 的分支选择器仍保持在页内尾端 inset（PR #142），与本开关互不干扰。不在 sash 中间放按钮。

**面板形态（[`src/ui/right_sidebar/`](../src/ui/right_sidebar/mod.rs)、[`src/ui/geometry.rs`](../src/ui/geometry.rs)）。** 首次默认收起且宽度为零，不留图标轨、分隔缝、透明拖拽热区或键盘停靠点。初始展开宽度为 280 logical px（可调范围 180–420px），关闭再展开恢复本窗口上次手调宽度，并与左栏宽度、收起状态和滚动完全独立。宽屏时右栏与页面正文并排并推动内容；窄窗优先限制右栏宽度以保护至少 540px 正文可读宽度，当 island 内部宽度低于 720px（例如 880×560 最小窗且左栏展开）时自动切换为右侧浮层覆盖（带主题 `Elevation::Floating` 阴影），保证 Home/Feed 与阅读器不被挤窄，仍可用同一开关收起。

**动效。** 展开/收起复用 200ms `ease_out_cubic` 可逆过渡；右栏左缘提供镜像的 8px resize 命中带与圆头 sash（140ms 淡入淡出，向左拖变宽，向右拖变窄），快速反向从当前画面继续。切换树中活动标签时，行的共享选中背景由与左栏共用的阻尼弹簧（[`src/ui/sidebar_active.rs`](../src/ui/sidebar_active.rs) 的 `Spring`）平滑移动，左侧 2px 细指示条当帧立即换行；启用 reduced-motion 时直接落到终态。右栏顶部为仅图标视图栏，目前只包含标签树（`IconName::Workflow`），带 tooltip 与可访问名称，不添加占位视图。

**树怎样对应顶部标签（[`src/workspace/tree.rs`](../src/workspace/tree.rs)）：**

- 树只投影[当前工作区](../src/workspace/mod.rs)的真实会话，按同一个稳定 `TabId` 激活与关闭，不重开页面、不发起任何 GitHub 网络请求。树最多两层：第一层为完整的 `owner/repo` 仓库分组或独立页面（Home、Profile、UserProfile、Settings、Notifications、全局 Issues/PRs），同一所有者的多个仓库并列；第二层平铺该仓库当前已打开的 Issue、PR 标签，不添加所有者层或目录层。
- 箭头只折叠/展开分组。若仓库本身也已开为标签，点击仓库名切换到该标签；没有对应仓库标签时，这行只做分组，点击名称不导航。组内保持顶部标签的相对顺序，分组按最先出现的成员排列，不反过来重排顶部标签。仓库页内选中文件不创建独立标签，也不会出现在树中（概念图中的 `README.md` 仅为未来独立文件路由示意）。
- 从顶部标签条、右侧树或 `Ctrl+Tab` / 方向键切换时，两处高亮与页面/滚动状态保持一致；活动标签真正变化且落在已折叠分组内时，自动展开所属仓库并一次性滚入可见。手动收起分组不改变活动页，并在后续重绘中保持收起，不会强制重新展开；切账户仅展示新工作区的树，各账户折叠状态互相隔离。从面板内收起右栏时焦点回到顶部开关；无关更新不从页面正文抢夺焦点。关闭标签沿用工作区原有邻居规则，仓库标签与其最后一个子项都关闭后才移除该分组。

**验证边界。** 已由 GPUI 测试平台的真实绘制几何、指针与键盘回归覆盖上述全部场景（[`src/workspace/tree.rs`](../src/workspace/tree.rs)、[`src/ui/right_sidebar/state.rs`](../src/ui/right_sidebar/state.rs)、[`src/ui/right_sidebar/tests.rs`](../src/ui/right_sidebar/tests.rs)）；真实 Windows 原生窗口的视觉与拖动体验待合并 `main` 后由负责人统一验收。
