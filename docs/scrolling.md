# 统一滚动与滚动条

更新：2026-10-29。状态：公共滚动条与公共 wheel motion 已实现。标签条、仓库 viewport 和已合并的 content-reader 使用统一 Bar/Bars；标签条、仓库、每会话页面、palette 使用同一 `Motion<T>` / 输入路径。本轮 content-reader 已接入真实源码双轴与 Markdown ListState 的公共 wheel motion，原生交互验收待负责人完成；account-shell 的账户迁移是独立并行任务，其接线与验收随对应 PR 交付。当前基线使用官方 Ely `ely-core`（固定 `30c66fe1d5d23db769a6c834b771d054d7f288cf`）与 GPUI / platform `0.3.10`。阅读器已改用本地 Markdown 组件及公开的真实 `ListState`，不再受上游 `MarkdownDocument` 私有列表限制。

本主题是滚动条外观、几何、拖动、淡入淡出与 `ScrollMotion` 边界的唯一维护位置。视觉基准来自 content-reader 当前实现（负责人 2026-10-26 明确以它为准）：细、两头圆、半透明、出现/消失渐变、无实体轨道。

## 源码位置与职责

| 位置 | 职责 |
| --- | --- |
| [`src/ui/scroll/mod.rs`](../src/ui/scroll/mod.rs) | 唯一的外观（`Style`）、放置（`Placement`）、单帧绘制（`Bar`）与区域状态（`Bars`） |
| [`src/ui/scroll/geometry.rs`](../src/ui/scroll/geometry.rs) | 唯一的 thumb 长度/位置/拖动换算（`Thumb`） |
| [`src/ui/scroll/fade.rs`](../src/ui/scroll/fade.rs) | 唯一的淡入淡出状态（`Fade`） |
| [`src/ui/scroll/motion.rs`](../src/ui/scroll/motion.rs) | 唯一的约 130ms wheel easing、轴选择、输入适配与 thumb/程序滚动协作（`Motion<T>`、`wheel_overlay`） |
| [`src/ui/scroll/target.rs`](../src/ui/scroll/target.rs) | 真实滚动目标契约（`ScrollTarget`）与 `gpui::ScrollHandle`、`gpui::ListState` 实现 |
| [`src/ui/tabs.rs`](../src/ui/tabs.rs) | 标签条自身布局；只保留 `TAB_*` 布局常量与预留 band |
| [`src/ui/scroll/content_insets.rs`](../src/ui/scroll/content_insets.rs) | 必需的可滚动首尾间距、带原生底部 padding 的 List target，以及 uniform-list 有界尾部 overdraw |
| [`src/ui/geometry.rs`](../src/ui/geometry.rs) | `TAB_SCROLLBAR_BAND = scroll::THICKNESS + 2`，其余标签间距/高度仍在原处 |

`src/ui/tab_scrollbar.rs` 已删除。不得再新增第二份项目自绘的几何、拖动或 Fade 实现；缺口应在此模块补齐，而不是在消费者里复制。

## 固定上游复用评估（2026-10-27）

逐项读取了 Ely 固定提交 `30c66fe1d5d23db769a6c834b771d054d7f288cf` 的 `layout/scroll.rs` 与 `layout/scroll/source.rs`，以及 GPUI 0.3.10 的列表 API。上游已提供不少真实能力，但没有公开到足以保持本项目已确认外观和布局的组合：

| 上游能力 | 可否直接用于本项目 | 事实与最小边界 |
| --- | --- | --- |
| `Scrollbar::new(id, source, axis)` | 不能直接替换 `Bar` | 可接 `ScrollHandle`、`ListState`、`Rc<dyn ScrollModel>`；但绘制固定主题 6px、固定 overlay 与 2× 厚度 track、颜色 0.22/0.42，没有 style/placement setter。 |
| `Scrollbar::presence(f32)` | 只能接收显隐数值，不能替代 `Fade` | 它能驱动外部算出的 opacity，但 `auto()` 是活动立即显示、idle 900ms 后按 320ms 线性淡出，不能保持 hover 进入/离开各 140ms smoothstep、快速反向从当前值继续。 |
| `ScrollArea` | 不能替代 tabs viewport | 它重组内容、溢出与滚动行为，并把固定 overlay 条和自身 activity 状态一起组合；tabs 的预留 band、固定 toolbar、滚轮映射、reveal 与排序是已验收外壳职责。 |
| `ScrollSource::Handle/List/Model` | 作为上游概念核对过，不能直接当本模块目标 trait | `offset/place/set/end` 方法均为 crate 私有；外部调用方不能仅复用这些方法来获得几何/写入。`ScrollModel::place/set/offset` 公开，可供未来自定义内容 owner 实现自己的模型，但不能读取 `MarkdownDocument` 的私有列表。 |
| 上游 thumb 圆角与 GPUI drag | 已沿用的框架能力 | 上游本身使用 `rounded_full` 与 GPUI `on_drag`/`on_drag_move`，说明基础能力足够；Githux 的额外 owner/region/axis、drag hooks、外部释放/取消清理仍需本地实现。 |
| GPUI `ListState` 原生 scrollbar API | **已直接复用** | `ScrollTarget for ListState` 使用公开的 `viewport_bounds`、`scroll_px_offset_for_scrollbar`、`max_offset_for_scrollbar`、`set_offset_from_scrollbar` 和 `scrollbar_drag_started/ended`。列表只有纵向，横向调用被忽略而不是 panic，也不把横向假称为已支持。 |
| GPUI `UniformListScrollHandle::base_handle` | **已直接复用** | 它是公开的真实 `ScrollHandle`，覆盖纵/横两轴；不需要复制列表几何。 |

因此本 PR 不关闭、也不因上游出现同名控件就宣称所有局部实现必须永久保留。最小保留边界是：3px / 0.20 / 0.38 外观、band/overlay/corner placement、140ms 可逆 fade、独立区域与另一轴保留、drag 生命周期、隐藏不拦输入，以及对应测试。普通滚动目标与原生列表生命周期则直接复用公开 API，不修改全局 theme/rem、缩放/裁剪容器、缓存、fork 或 vendor。

## 外观参数（已实现）

| 参数 | 值 | 说明 |
| --- | --- | --- |
| 可见粗细 | 3 logical px | 圆角端点（`rounded_full`），无实心轨道 |
| 最小 thumb 长度 | 24 px | 极长内容仍可抓取；可移动距离不足时见边界处理 |
| 闲置透明度 | `fg` 0.20 | 无 tracks 背景 |
| thumb hover | `fg` 0.38 | 仅指针在 thumb 上时加深 |
| 淡入/淡出 | 140 ms smoothstep | 反向从当前已绘制值继续 |
| 尾侧可见间隙 | 通常 1.5 logical px；文件树 2.5 px | `Placement::overlay` 的 `inset`；锚点须在真实 pane 内边缘，不能嵌在内容 padding 内；`BAND` 仍为 0 |
| 命中区 | 由 `Placement::hit` 给出 | 可宽于可见线宽；完全隐藏时不构建元素 |

两轴、所有区域共用同一 `Style::DEFAULT`。区域差异只允许出现在 `Placement` 与区域自身的布局常量里。

`Placement::inset` 描述**可见线到区域尾侧边缘的间隙**；较宽的 `hit` 命中条从该边缘向容器**内部**展开，不再把可见线居中推离边缘。`overlay(1.5, 8.0)` 因此得到 1.5 px 可见间隙和完整 8 px 命中条：命中条覆盖 `right-8..right`（纵向）或 `bottom-8..bottom`（横向），可见线位于 `right-4.5..right-1.5` / `bottom-4.5..bottom-1.5`。`Placement::BAND`（标签条）保持 `inset = 0`、`hit = THICKNESS`，可见线与命中区都贴预留 band 的起点。

`Placement::with_track_insets(start, end)` 另表示沿滚动轴保留的首尾 track 留白。Bar 所在区域仍覆盖完整 native viewport，布局和 thumb 几何共同扣除这两个值、对称 `inset` 及 crossing `corner`；拖动换算直接使用已布局 hit track 的实际长度。不能只缩小 Bar 的外层 wrapper 而继续用完整 viewport 长度计算 thumb，否则到末尾时 thumb 会越过 track，鼠标拖到可见底端也不能对应真实内容末尾。

### 尾侧间隙审计（2026-10-29）

此前 `overlay(4, 8)` 把 3 px 可见线居中放进 8 px 命中区，实际可见间隙为 `4 + (8-3)/2 = 6.5` px，在侧栏右缘看起来偏远。统一改为可见间隙语义后，以下实际调用点由 `overlay(4.0, 8.0)`（Profile heatmap 为 `overlay(3.0, 8.0)`）改为 `overlay(1.5, 8.0)`：

| 区域 | 文件与 selector |
| --- | --- |
| Shell 侧栏仓库组 | `src/ui/mod.rs`，`repo-scrollbar` |
| Shell Settings 页 | `src/ui/mod.rs`，`settings-scrollbar-y` |
| Home 双列 | `src/ui/home/mod.rs`，`home-scrollbar-y` / `feed-scrollbar-y` |
| Profile 页面与 heatmap | `src/ui/profile/render.rs`，`profile-page-scrollbar` / `profile-heatmap-scrollbar` |
| 仓库浏览文件树 | `src/ui/repository/view.rs`，`repository-tree-scrollbar`；2026-10-30 改为 `overlay(2.5, 8.0)`，见下方真实 pane 边界 |
| Reader 源码双轴 | `src/ui/reader/source.rs`，`reader-scrollbar-y` / `reader-scrollbar-x` |
| Reader Markdown | `src/ui/reader/mod.rs`，`reader-markdown-scrollbar` |
| 账户预览（开发样例） | `src/bin_support/account_example.rs`，`account-preview-scrollbar-y` |

标签条 `Placement::BAND` 及其专属 band 布局未改；`clear_of` 的角落避让按新的命中轨道重算，双轴 corner 仍保留 2 px 间隙。

### 文件树真实 pane 边界（2026-10-30 返工）

前轮文件树测量选错基准：`repository-tree-scroll-viewport` 位于 `.p(7)` 内，所以其“2 物理 px”并不表示到 Files/Reader 分隔线只有 2px；实际 gap 为内容 padding 7 + overlay 1.5 = 8.5 逻辑 px。此前日志/PR 中将其称为 pane 尾侧距离的结论作废，保留为测量错误的历史证据。

该轮把列表内容与 scrollbar 锚点分开：`repository-tree-viewport` 是 pane，`overlay(2.5, 8.0)` 锚定其右缘。左右 7px 对齐和上下 7px 呼吸留白均须保留。返工改正的是纵向留白的归属：将上下 7px 放进原生 uniform-list 的滚动内容，paint clip 覆盖完整 pane；bar track 仍上下缩进 7px。不能把内容 inset 再算到可见条的尾侧距离里。此前 144 DPI 帧中边框 x=773、可见 thumb x=765..768 的记录只支持横向距离结论。

## 列表 viewport 与尾侧通道（2026-11-11）

Home/Feed、全局 Issues/PR 与 Notifications 的纵向列表为滚动条保留独立的 **8 logical px** 尾侧通道（`scroll::LIST_BAR_LANE`）。列表的真实布局宽度在通道之前结束，行的选中/未读背景和链接也在此前结束；不是在全宽行上盖一条背景色。`overlay(1.5, 8)` 的 3px 线与行边缘相距 3.5px，线到区域外缘为 1.5px，完整命中区位于通道内。通道在条隐藏时继续保留，避免淡入淡出导致换行和虚拟列表高度变化。

调用方用独立内容 wrapper 在尾侧通道前限定真实 List 宽度，Bar 与 wheel 仍锚定外层区域。不要直接给 GPUI `List` 添加横向 padding 预留通道：该版本 List 测量行时使用整个 bounds 宽度，不能靠 padding 让行背景避开条。

文件树保留左右 7px 对齐，原生 uniform-list 的上下 content padding 为 7px（按显示比例对齐像素）；native viewport/paint clip 接续固定 header/实际告警区下沿并覆盖到 pane 底边。bar track 独立保留上下 7px。树行的 26px 最小高度与字体放大修复继续保留。

### 纵向 clip 的归属（原始反馈 7 返工）

GPUI `List` 的 prepaint/paint 以真实 list bounds 建立 `ContentMask`，`uniform_list` 同样以自身 bounds 裁切。共享 `ScrollTarget` 正确返回这些 bounds；错误在 host 把固定空白留在 native viewport **之外**，并用这些缩小的 bounds 验证自己。改 offset 或增大行高不能消除它。

| 表面 | 原固定遮挡带 | 当前 native viewport / paint clip |
| --- | --- | --- |
| Home/Feed | header 下 8px gap、Partial 提示后 8px margin；外层底部 8px padding | header/实际提示区下沿至面板底边；有实际追加状态控件时截止于控件上沿 |
| Files | pane 内上下各 7px | pane 顶边至底边，左右仍为 7px |
| 全局 Issues/PR | 固定区之后的 flex gap、空 status 节点及页底 8px | header/filter/非空状态构成固定区，列表直接接续；有分页控件时截止于控件上沿 |
| Notifications | 页底 8px | 固定 header/实际状态区至页底 |

固定 header、工具条和实际分页状态保留其占用空间。**初始/末尾呼吸留白是必需行为**：Files 上下 7px，页面底部 `PAGE_BOTTOM=8`，Home/Feed 标题到内容 8px，Partial 提示前后各 8px。上述数据留白随内容滚动，不能在 viewport 内永久截出空白带。全局列表保留原有 filter/status 间距：无 status 时起点为原来的两段 8px，有实际 status 时其后为 8px；分页按钮仍保留页底 8px。Notifications 无新增起点间距，末尾 8px 属于列表内容。

固定 GPUI `List` 的 `padding.top` 会加到每个 logical anchor 的 item origin，不能表达只在内容起点出现的间距。因此仅给第一个数据项的布局 envelope 加起点空间，真实行样式、高度和业务索引不变；空列表用普通空态布局，不创建假数据行。末尾直接用原生 `List` 的 bottom padding，追加不会把旧末项变成带额外间距的中间行。该版本原生 scrollbar maximum 漏算 bottom padding；`InsetListTarget` 在真实 native viewport、offset 和冻结的内容高度上补齐这一已知范围，并通过公开 `scroll_by` 写入，drag hooks 仍委托原生。未测量末项时也能到达正确末尾，不全量测量或重置数据列表。GPUI 首次布局及宽度变化会清掉显式高度 hint，view 在已测量项可用后、每个新宽度/数量下通过公开 API 补齐未测量项的高度估值；已有测量、focus 和 anchor 保留。这是估值元数据更新，不对全部行执行 layout。

`uniform_list` 原生 padding 可正确表达 Files 留白，但尾部可见范围使用扣除 padding 的高度，可能漏画落在最后 7px 内的真实行。共享 helper 仅在该范围尾项之后 overdraw 最多一个真实行，沿用数据 ID、事件和完整 native clip，不增加 native item count 或改变统一行高。测试同时核对该行的真实 paint mask 与点击，而非用填色模拟内容。

中间偏移回归通过连续真实 wheel 建立位置，检查渲染场景中行背景 quad 的**继承 content mask**，以及紧邻 header/面板边缘、位于行中部的半像素探针是否被实际可见矩形覆盖；同时在原空白带发送 wheel，核对列内只消费一次。普通/放大字体、宽/窄布局和显示缩放均参与验证。树正常半行裁切仍限于真实边界；0 高度 pane 不可要求容纳完整一行。首尾 reveal、thumb 与 Feed append 仍独立保留，不能代替这些中间位置证据。thumb 回归还必须量实际控件 bounds：最大偏移时 thumb 末端应与物理 track 末端相接，并由真实鼠标拖到该末端验证数据范围和末尾留白；仅直接写 target 最大 offset 无法证明 Bar 几何正确。

回归包括 Home/Feed 独立列表的短/长内容、宽/窄布局、首尾 reveal、通道拖动与隐藏时宽度稳定，以及真实 Shell/page host 的组合路径；最终执行结果和原生验收边界见 [本轮日志](devlog/2026-11-10-ui-scroll-geometry.md)。

## 状态归属

- 每个区域各自持有一个 `Bars`（渐变、已知的 thumb drag 轴）和一个真实的滚动目标句柄。没有全局单例、没有跨区域共享的 hover/drag。
- `Bars` 的输入只有四种：`hover`（指针进出区域）、`hold`（其它交互期间要求保持可见，例如标签重排）、`drag`（本区域自己的 thumb 拖动开始/结束，并转调目标的 `drag_started`/`drag_ended`）、`cancel`（区域关闭或窗口失焦时立即清理）。一处 `Bars` 同时只记录一个拖动轴，第二个轴开始会被忽略。
- 拖动身份包含 owner（窗口内实体 ID）、区域名与轴：同一 owner 下的纵向与横向、或两个不同区域，都不会互相驱动。`set_axis_offset` 只改指定轴，另一轴偏移原样保留。
- 可见性 = 指针在区域内，或本区域 thumb 正在被拖动，或显式 `hold`。标签重排用 `hold`，不伪装成 thumb drag，因此“所有类型的 drag”不会被识别成本区域 thumb 拖动。
- 当前 owner 由 `Shell::tab_strip_owner` 提供；未来消费者使用各自的实体 ID。

## 单帧接口

```rust
let bar = scroll::Bar {
    target: &scroll_handle,                       // impl scroll::ScrollTarget
    id: scroll::BarId { owner, name: "reader-scrollbar-y", axis: Axis::Vertical },
    placement: scroll::Placement::overlay(1.5, 8.0),
    style: scroll::Style::DEFAULT,
    opacity: bars.opacity(now_ms),
    on_drag: on_thumb_drag,                       // Rc<dyn Fn(Axis, bool, &mut Window, &mut App)>
};
let element = bar.render(cx);
```

| 项 | 契约 |
| --- | --- |
| `ScrollTarget::viewport_bounds` | 内容视口（不是整块区域）的四边，供几何与拖动坐标使用 |
| `ScrollTarget::offset` / `max_offset` | 负方向 offset / 非负 reach；与 GPUI 一致 |
| `ScrollTarget::set_axis_offset` | 仅设置指定轴，值已 clamp，另一轴不变 |
| `ScrollTarget::drag_started` / `drag_ended` | `ScrollHandle` 默认空实现；`ListState` 实现直接转调原生手势钩子 |
| `ScrollTarget::redraw` | 默认 `window.refresh()` |
| `Placement::BAND` | 标签条：无 inset、命中区等于线宽，画在预留 band 顶部 |
| `Placement::overlay(inset, hit)` | 内容区：`inset` 是可见线到尾侧边缘的间隙，`hit` 的命中条从尾侧边缘向内展开 |
| `Placement::clear_of(other, gap)` | 双轴同时显示时在角落让出对方命中轨道；只统计一次双方共享的尾侧间隙，长度按实际 track 计算，不是整视口 |

`Thumb::new` 的边界：视口或范围为 0、非有限值、track 过短（移动距离 ≤ 0）时返回 `None`，不绘制、不拦截输入；range 变小或窗口变大时 thumb 位置随 `-offset/reach` 重新 clamp，拖动中 range 变化以“按下时 thumb 比例 + 指针位移”重算，不会跳到端点外。长度计算只用 `viewport`、`reach`、`track` 三个标量，不遍历或测量列表行。

## 公共内容平滑（已实现）

`scroll::Motion<T>` 包装真实 `ScrollTarget + Clone`，横纵轴各有独立目标/呈现/时间。它不依赖 Shell、repo、固定 region 名或某一种句柄。`ScrollHandle` 两轴可用；UniformList 用公开 `base_handle`；`ListState` 只支持纵向，`supports_axis` 令横轴 wheel/写入/drag 安全 no-op，并保留其原生 `scrollbar_drag_started/ended`。不重建列表，也不全量 measure_all。

- 离散 wheel 累加目标，约 130ms `ease_out_cubic`；新输入从当前呈现位置继续，反向不会回到旧起点。范围收缩同时 clamp 存储目标；静止后 `tick` 返回 false，不启动 timer。
- precise Pointer（触控板像素）与 Touch（含 GPUI 自带动量）即时应用，不追加缓动。reduced-motion 同样直接落点；另一轴 offset 保留。
- `wheel_overlay(id, axis, motion)` 是统一的区域输入路径：Horizontal 优先原生 x，否则用 y；Vertical 反之；Shift+wheel 已由 Windows 提供的横轴 delta 不再转换。只有该区域有 reach 才消费，捕获阶段 stop propagation 防止 GPUI 内建 jump 把同一事件加第二遍。
- 透明输入层没有点击/拖动命中处理；将其放在相应 viewport 内、公共 Bar 之前。嵌套公共区域按内层优先消费一次；modal/独立原生输入面板用自己的 occluding hitbox 取得输入所有权，公共路径沿用 GPUI `should_handle_scroll`，不穿透该 hitbox。不要把整个页面的输入层跨过标签条、PAT 字段或其它独立滚动面板。
- `Bar.target` 与 wheel 必须使用**同一个 `Motion` 实例或其 clone**。thumb 的 start/write/end 转调原生目标 hook，同时取消旧 wheel 目标；thumb 拖动期间不积累本轴竞争 wheel。`Bars::settle` 处理外部释放，`cancel_region` 用于失活/卸载；不把所有 GPUI drag 都当本区域 thumb。
- reveal、键盘导航、路由/会话切换、排序边缘自动滚动、程序跳转先 `cancel()` 或调用 motion 的 `set_offset/set_axis_offset`，即时写原句柄。程序 reveal 可能早于新范围布局，不能用前一帧 max-offset 把新标签裁掉；新布局由原生 target clamp。直接修改原句柄的外部变化也会在 tick 被采用，但明确调用取消可避免小幅改动与旧目标竞争。
- owner 每帧用同一时间源 `tick(now, reduced)`，仅 true 时请求帧；关闭/失活/隐藏会话取消 motion。没有后台动画任务，最后一个 clone 释放即释放状态。内容 motion 与 `Bars` 的 140ms smoothstep fade 分开，各按自己的生命周期推进。

最小接线（真实 ScrollHandle、UniformList base_handle 或 ListState 均可作为 target）：

```rust
// owner 构造时保存，不能每帧重新创建。
let motion = scroll::Motion::new(real_handle.clone());
let mut bars = scroll::Bars::new();
// render: 一次采样，每帧仅在未完成时请求后续帧。
if motion.tick(now, reduced) { window.request_animation_frame(); }
// viewport 内：内容 -> wheel_overlay -> Bar，保持 Bar 的 thumb 命中。
let input = scroll::wheel_overlay("reader-y", Axis::Vertical, motion.clone());
// Bar { target: &motion, ... }；on_drag 调 bars.drag(&motion, axis, active, now_ms, reduced)。
// 程序化 reveal / 键盘跳转之前：
motion.cancel();
// 失活/关闭时：
scroll::cancel_region(&mut bars, &motion);
```

`wheel_overlay_with(id, WheelAxes, motion, now)` 在同一公共输入路径上提供明确轴归属和 owner 时钟。`Mapped(axis)` 保留原有单轴消费者的主轴/备用轴映射；`Both` 保留原生 x/y，Shift 仅在没有原生 x 时将 y 交给横轴；`Vertical` 不把 x 转成 y，并阻止原生纵向列表把 Shift+y 再当纵向输入。双轴 precise 输入在同一事件中各应用一次。旧 `wheel_overlay` 接口保持不变。账户消费者的后续迁移由 account-shell 独立交付，本任务不修改其它 worktree。

## 布局后的触底续读

`scroll::on_viewport_end` 放在实际滚动内容之后，通过当前内容裁剪取得可见视口，在测量完成后提交检查。普通 `ScrollHandle` 列表可用 `last_scroll_row_visible` 比较末行和视口底部；虚拟列表由消费者提供已测量行边界，避免用未测量的滚动范围判断到尾。有效的空视口可以续读。宿主在回调内复核浮层覆盖、当前入口、授权、请求状态和后页游标。失败后的 Retry 仍由消费者独立绘制。

## 动画与输入边界（已实现）

- 只在 `Bars::is_animating()` 为真时请求动画帧；静止后没有常驻 timer。
- 指针离开区域淡出；本区域 thumb 拖动期间保持可见，平台 drag 结束（含在区域外释放）后回到真实 hover。
- 窗口失活（`observe_window_activation`）清理标签重排与 thumb drag，并立即清除 hover/可见性。
- 完全隐藏时不构建任何元素，所以不会拦截点击、文本拖选或链接命中。

## 消费者接入

### 已接入：应用标签条

`Shell::tab_strip` 用 `Placement::BAND` + `Style::DEFAULT` 渲染标签条滚动条，`Bars` 由 `Shell` 持有；`hover` 来自标签条本身，`hold` 来自标签重排，`drag` 来自本区域拖动。滚轮/`Shift`+wheel 的轴映射保留，离散输入现走同一公共 Motion；边缘自动滚动、标签排序/关闭/切换、会话独立 scroll/focus、固定 toolbar 与 Refresh 间距均未改变。

### 已接入：sidebar-layout 仓库 viewport

`Shell::repo_bars` 独立持有仓库组的显隐与 thumb drag；hover 绑定真实 `repo-scroll-region`，纵向 `BarId` 为 `repo-scrollbar`，使用 `Style::DEFAULT` 与 `Placement::overlay(1.5, 8.0)`。条在透明 wheel overlay 之后绘制，不改变列表行高、账号/footer 的位置。固定导航、账号、More 和底部四入口不参与滚动或共享该 `Bars`。

目标是 `scroll::Motion<ScrollHandle>` 的 `ScrollTarget` 适配，所有 viewport/offset/max-offset 与写入均转到原来的真实 `repo_scroll`。`drag_started`、每次 `set_axis_offset`、`drag_ended` 取消旧的 130ms wheel 目标；thumb 拖动期间 wheel 不建立竞争目标，释放后不弹回。内容平滑与 tabs/page/palette 共用同一公共实现，保留 precise Pointer / Touch 直通。

外部释放只 settle 仓库 `Bars` 已记录的拖动；Esc、窗口失活和尺寸变化会清理仓库条与平滑目标，tabs 的重排/横轴拖动不被当成仓库 thumb drag。resizer sash 仍是独立的分界高亮，不纳入滚动条。组合测试覆盖真实内容拖动、待完成 wheel 的取消、区域隔离、快速 hover 反向、收起/矮窗口与清理；最终外观与真机手感仍待负责人验收。

### 已接入：content-reader（源码 / Markdown）

PR #27 已合并。源码视图使用真实 `UniformListScrollHandle` 的 `base_handle`，Markdown 使用本地 `MarkdownView::list_state()` 的真实 `ListState`；两者通过 `Bar` / `Bars` 共用外观、几何、拖动与 Fade，没有额外自绘 scrollbar。源码视图保留双轴及右下角避让，Markdown 的 `ListState` 适配仅支持纵向。模块归属和验收边界见 [只读阅读器](content-reader.md#滚动条共享核心)。

本轮 reader-motion 将 Source 的真实 `base_handle` 包装为持久 `Motion<ScrollHandle>`，MarkdownView 的真实列表包装为持久 `Motion<ListState>`。Bar 与 wheel 使用同一实例；reader 的已有时钟同时驱动 wheel tick 和独立 fade，仅未完成时请求后续帧。Source 的 Shift/原生 x 与 y 分别归属横纵轴，Markdown 文档列表只接纵轴。2026-11-29 起 Markdown 代码块另有内层横向 `ScrollHandle`（每个代码块一个，同一时刻只构建一条共享 `Bar`，`restrict_scroll_to_axis` 让原生横向输入只作用于该块）；表格仍是换行布局，没有新增内层横向目标，字号/样式未变。

thumb hook、程序 set-offset、选择按下、reset/adopt、正文替换、Esc、窗口失活/隐藏以及 keyed 元素状态释放会清理旧目标；真实 ListState 测量与 drag hooks 保留。宿主失效账户上下文时可调用兼容新增的 `ReaderView::cancel_interactions(cx)`。保留实体但不再渲染的宿主由 GPUI keyed-state release 清理，dispose 另有 release hook。GPUI 受控事件测试与本机原生预览的证据边界见 [本轮日志](devlog/2026-10-28-reader-motion.md)，最终手感仍须负责人验收。

## 验证现状

- 公共模块对真实 GPUI 测试窗口自建的探针覆盖：无溢出时不绘制且不拦截输入、纵向拖动改变真实 `UniformListScrollHandle::base_handle`、真实非均匀 `ListState` 的原生拖动与结束清理、双轴与双区域互不干扰、角落避让、拖动中 range 缩小仍 clamp、取消后清理、平台释放后只结束本区域拖动、`Placement` 与 `Style` 分离。`visual_gap_is_independent_of_the_inward_hit_area` 另断言可见线到区域尾侧边缘为 1.5 px、命中条为完整 8 px 并贴边，且按在命中条内侧（可见线之外）也能真实拖动对应轴。
- 标签条既有关键用例（滚轮、`Shift`+wheel、reveal、拖拽排序、边缘自动滚动、关闭/切换、toolbar 固定、hover/拖动淡入淡出、外部释放淡出）全部保留并通过。
- 历史真实 Windows 窗口自测（2026-10-26 旧依赖 head，144 DPI，1942×1241 物理像素，11 个标签）：闲置 `(84,83,83)`、thumb hover `(120,119,119)` 对 `(44,44,44)` 背景，滑块 4 物理像素高且无实体轨道；一次真实拖动把滑块从 `1010..1871` 移到 `510..1371` 并移动标签条；移出后该行回到背景色。这些是旧 head 的自测证据，不代替迁移后 head 的预览，更不是负责人视觉验收。
- 2026-10-29：本机原生 Shell 等价预览（合成 80 个仓库行、不读真实账户/PAT）在 144 DPI（150%）下用 DPI-aware 截屏逐列测量侧栏 `repo-scrollbar`：修复前可见线右缘到侧栏尾侧边缘 10 物理像素（约 6.67 逻辑 px），修复后 2 物理像素（约 1.33 逻辑 px，标称 1.5）；两个显示器结果一致。同一原生窗口内真实 thumb 拖动使滑块下移约 120 物理 px，wheel 继续移动，hover 淡入正常。100% 的 1.5 逻辑 px 由测试平台 `visual_gap_is_independent_of_the_inward_hit_area` 直接断言。证据图在 `.agents/output/`（本地忽略），不上传。
- 迁移后 head（`683b69e`，官方 Ely 固定提交 + GPUI 0.3.10）本机 `fmt` / `check --locked --all-targets` / `clippy -D warnings` / `test --locked`（359 项）/ `build --locked` / `git diff --check` 全部通过；`cargo run --locked` 启动成功且 `PrintWindow` 取到真实渲染帧，但桌面处于锁屏、输入未送达，未取得迁移后 head 的交互像素。
- 2026-10-28：负责人已分别验收 sidebar-layout 与 content-reader。本文此前的上游列表接口阻塞已由本地 Markdown 组件解除；两者同步后的编译与测试记录在侧栏开发日志。真实 IME、多 DPI、触控板及正式主窗口中的端到端组合仍需综合验收。
