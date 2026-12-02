# 侧边栏布局与交互

侧栏布局自 2026-10-25 接入正式 Shell。2026-11-20 更新收起按钮的主题投影，2026-12-01 增加仓库分组和固定项，2026-12-02 把列表计数移到各分组标题。当前仓库分组与头像的原生视觉验收在集成 `main` 后完成。

侧栏默认展开 232 logical px，可拖动到 160–360px（`SIDEBAR_MIN_WIDTH` = 160）；上限还受窗口剩余 island 至少 600px 的预算约束（880px 窗口最多 265px）。收起宽 56px，由 28px 共同方形控件尺度加 8px 左内缩组成（右侧由 island gap 补齐）。展开/收起用约 200ms ease-out 插值呈现宽度，sidebar、island 左边界、resize 命中带与圆按钮共用同一帧值；快速反向从当前呈现值继续，手动拖动和窗口变化中断动画；新拖动接管未完成的过渡时保留抓取时的呈现帧，后续阈值过渡从该帧继续，不先恢复记忆宽度，终点恢复本次运行最后选择的宽度并按当前窗口限制，遵循现有 reduced-motion。宽度、收起状态和滚动仅属 `Shell` 的窗口局部状态，没有磁盘偏好或账户数据变更。参数集中在 `src/ui/geometry.rs` 的 SIDEBAR/REPO/ACCOUNT/INDICATOR 常量，状态与限制在 `src/ui/sidebar_state.rs`。

侧栏背景、字体及控件使用 Ely 中性色主题。行背景从客户区左缘内缩 8px；行右侧与 island 间的 8px gap 补齐对称外留白。底部入口距离客户区底部也是 8px。仓库 viewport 与固定 footer 之间用一条 1px、低对比度 `colors.border` 细线分隔；线自带上下对称留白（各 8px，`FOOTER_DIVIDER_SPACE`），收起/展开两态视觉等距，不随仓库滚动。水平方向与行背景同一 lane：距客户区左缘 8px、距 island 边仍是 gap，因此线段两端在“列宽 + island gap”的可见侧栏范围内左右对称；只在列宽内做 `px(8)` 双侧内缩会相对该可见范围左偏约 4px。展开时账号头像用 Ely Md（32px），行高 48px；仓库行内左 padding 为 4px。收起时 Home/Settings、仓库、账号和 More 使用同一 28px 方形命中背景并居中，账号头像与仓库同用 Ely Xs（20px）；展开过程连续插值头像与行高，不留下宽矮矩形或高大账号块。Profile 页面中的 Ely 大头像不因此改变。头像和长标识在有界行内显示，完整名字保留为 tooltip/可访问名称。

仓库列表没有聚合的 `Repositories (N)` 标题。每个分组标题自带括号计数，例如 `Pinned (2)`、`Your repositories (7)`、`<owner> (3)`，数字就是该组实际绘制（并按仓库 ID 去重后）的行数；分组标题随各行滚动，处在仓库 viewport 内。计数与分行来自同一次分组投影，所以收起/展开、固定或取消固定后不会留下过期数字。分组标题的文字起点沿用被移除的聚合标题 inset（`SIDEBAR_PADDING + 8`）。`Pinned` 在最上方，其后是 `Your repositories`、逐个组织、逐个其他个人所有者，最后是类型未知的所有者。以 GitHub `owner.type` 确认组织与个人，以稳定数字 ID 确认当前账户和各所有者。缺少类型的旧缓存与未知新类型仍以所有者登录名分组。组内沿用 `/user/repos` 的顺序。空组省略，收起态不绘制分组标题、计数和行文字，但保留分组顺序与头像。

展开侧栏后，悬停仓库行或用 Tab 聚焦其右侧控件会显示图钉。点击、Enter 或 Space 切换固定状态并保留当前页面。固定仓库只出现在 `Pinned`，取消固定后回到所有者组。变更保存到本地账户数据库，按账户与仓库 ID 隔离，应用重启后恢复。列表只显示当前账户已有访问权限的仓库；移除账户时删除其固定记录。收起侧栏时保留分组的行顺序与头像，展开后可再次编辑固定项。

Home、Settings 和匹配当前路由的仓库行在客户区可绘制左缘 x=0 绘制 2px 宽中性指示条（`SIDEBAR_INDICATOR_WIDTH`）。左上/左下圆角为 0，右上/右下为 4px。高度为行高约 2/3，并限制在 20–24px，垂直居中。路由切换时，指示条在新行当帧绘制。仓库指示条随仓库行滚动及裁剪。账号身份入口打开 Profile，底部全局入口使用各自的活动样式。

`src/ui/sidebar_active.rs` 在导航和仓库行的文字、图标与交互层下方绘制一块共享选中背景，使用 `colors.active`。左键按下即预览目标；按住目标行时只保留悬停文字色，让共享背景可见。移出行、移出窗口或取消时返回实际选中行，普通悬停仍使用行底色。有效点击和键盘激活更新路由，窄指示条在路由切换的那一帧跳到目标。快速改向保留背景的绘制位置和速度，位置与高度用阻尼弹簧追随目标，触达或收敛后停帧。

仓库之间的移动沿真实仓库 viewport 裁剪，固定导航与仓库之间可经过分组标题，绘制止于仓库 viewport 底边。首次挂载、切账号、列表重排、影响目标的滚动或布局变化时直接采用当前几何。目标完全离屏或没有对应行时清除背景，重新可见时直接贴合行。Ely 或系统启用 reduced motion 时，选中目标和按压预览都直接落点。

账号区不是整行 button：外层 `account-row` 不 hover 点亮、不响应空白右侧；只有头像 + 显示名 + `@ID` 组成的紧凑身份控件（`account-identity`）打开 Profile，保留可访问名称、Tab 焦点与 Enter/Space。身份控件本身也没有整块 hover 背景：悬停时只显示 pointer 光标，并让 `@ID` 出现下划线。展开时右侧另有独立的 Notifications 铃铛（`account-notifications`，沿用原底部快捷入口的收件箱导航），hover tooltip 与可访问名称均为 “Notifications”，点击导航 Notifications 且停止冒泡，不读成 Profile 点击；本轮无未读计数。收起时铃铛隐藏；Notifications 与主题切换都保留在 More 菜单里。

标题栏以下分界区域垂直中央的 24px 圆按钮负责收起/展开，其水平中心落在 island 的左边框线（`width + ISLAND_GAP + ISLAND_BORDER_WIDTH/2`），垂直中心对齐 island 自身高度中点（扣除底部 inset）；两个轴都从与 island 相同的几何常量推导，动画、resize、最大化和窗口化都跟随。分界 gap 提供 8px 横向 resize 命中带，无需拖圆按钮。sash 只在指针位于热区、或一次有效 resize 手势进行中时显示；手势从按下到释放全程保持可见（即使指针短暂跑出正在移动的旧命中带），释放后立即按真实 hover 决定淡出或继续。淡入淡出约 140ms ease-out、可逆续接并遵循 reduced-motion。sash 左侧锚点固定为原 2px 线的中心位置，只向右加宽，右缘与 island 外框左缘重合；上下端仍与 island 外框等高，toggle 在其上层且命中独立。竖线的纵向范围与主页面 island 的完整外框等高：顶端对齐 island 顶边，底端对齐 island 底边（命中带本身用 `ISLAND_INSET` 作为底部内缩，与其上层 island 的底部留白同源，不再叠加第二个 inset），因此不铺满侧栏、也不进入标题栏或窗口底部，且随展开/收起、宽度变化、矮窗口、最大化和窗口化一起跟随。中部的圆 toggle 在其上层绘制，线可被它遮挡但不会覆盖按钮。GPUI drag 捕获负责跨命中带拖动。拖动宽度由指针的绝对位置决定（`width = pointer - grab_offset`，grab offset 只是命中带内的真实几像素差），不再恢复记忆宽度，因此展开后 sash 与指针保持对齐。两个方向的模式切换用**同一个指针派生宽度**表达互斥滞回：

- rail → expanded：指针请求宽度达到 `SIDEBAR_MIN_WIDTH`（160）。
- expanded → rail：请求宽度不超过 `160 - SIDEBAR_DRAG_COLLAPSE_THRESHOLD`（即 128）。
- 128–160 之间是停靠带，保持当前模式不变，因此重复同一坐标或 ±1px 抖动是幂等的，不会在两个布局间来回切换。

宽度本身始终跟随指针（160–360 与窗口预算内 clamp）。

底部四入口的呈现由独立的 `footer_compact` 派生状态决定，而不是直接看 `collapsed`：收起、临界/停靠带以及模式切换动画期间统一显示 More，只有明确宽于 `SIDEBAR_MIN_WIDTH + SIDEBAR_FOOTER_COMPACT_MARGIN`（24px）后才一次切回四按钮。拖动期间该决定在越过明确边界时锁存，瞬时宽度抖动不会让它反复切换；其他侧栏元素仍按真实动画宽度绘制。expanded-but-compact 时 More 菜单同样可打开、键盘操作并返回焦点，同一帧只渲染一套入口。

模式切换复用既有约 200ms ease-out transition：触发阈值时从当前呈现帧过渡到目标，而不是瞬间跳变；同一手势后续的 move 先推进当前动画，再更新目标并复用剩余时长，既不跳到终点，也不因持续移动推迟最初的完成时间；真正反向切换模式才从当前呈现帧开始新的 200ms 过渡。静止指针和中途释放都能正常完成。重新按下 sash 开始另一手势时仍接管旧的按钮动画，普通宽度 resize 保持跟手。reduced-motion 下直接落到目标。`.when(!collapsed)` 的限制已移除，rail 上也能开始拖动。最大 360px 与窗口内容预算不变；按钮点击展开仍使用记住的展开宽度。释放、Esc、失焦与窗口尺寸变化终止拖动并清理高亮。圆按钮独立命中，不启动 resize；拖动不改变路由。原生窗口边缘缩放和标题栏实现没有改变。

收起/展开圆按钮不使用可见边框：点击或键盘聚焦时不再绘制焦点边框，键盘焦点由既有圆形背景表达，按钮尺寸、位置、图标、背景与命中范围不变；点击按钮不会启动 resize。该按钮是侧栏里唯一的悬浮表面，它跨在侧栏与 island 的分界线上，因此带一层来自主题 `Elevation::Floating` 的投影（取值与登记见[阴影与浮层](theme.md#阴影与浮层)）；行、身份区与底部四入口保持平面，不做叠卡。投影只画在按钮外框之外，不改 24px 盒子、命中范围、hover/focus 背景与拖动行为。

收起时 Home/Settings 保留图标，仓库保留 namespace avatar，账号保留头像；标题、计数、姓名和 ID 隐藏，完整 tooltip/可访问名仍在。仓库区域独立滚动，Tab 到达屏外仓库或图钉时由 `ScrollHandle::scroll_to_item` 按当前布局最小滚动，并取消在途滚轮缓动。键盘切换固定状态时焦点跟随原图钉。收起/展开保留当前路由和滚动位置，并将偏移约束到新布局的有效范围。

仓库 namespace 与账户头像使用 GitHub 返回的图片。图像就绪时替换同尺寸的 initials 占位。`app::avatar` 按 host、稳定数字 ID 与 URL 去重，在当前账户的缓存分区内保留侧栏所有者和账户头像，页面头像继续使用有容量限制的缓存。打开仓库、贡献者头像加载、滚动及收起/展开均保留已加载的侧栏图像。切换账户或改变绑定授权时重新绑定图片缓存并丢弃旧请求结果。相关账户接入见 [账户预览](account-ui-preview.md)。

仓库列表没有常驻 Refresh 按钮，也没有聚合标题。列表在启动与账户 settle 后自动读取，成功非空时只显示带计数的分组标题与仓库。加载中只有一个轻量指示点，真实失败时该行下才出现一次性 Retry。Partial 列表仍显示不完整原因，成功零仓库给简短空态。这些状态行固定在仓库 viewport 上方（原先与聚合标题同一位置），健康列表不保留空行。

底部四入口（展开态）各自使用一条低对比度 Ely 中性色细边框，保持横向四等分、间距与圆角一致，不抢眼。首个入口现在是主题切换（`theme-toggle`）：明暗反转用 Ely `Theme::set_mode`，图标随当前模式在 Sun/Moon 间切换，tooltip/可访问名称随目标模式为 “Light theme”/“Dark theme”；深色目标由启动安装的 Geek Neutral palette 提供（见[正式深色主题](theme.md)），浅色仍为 Ely。它只改主题 global 并重绘窗口，不改 `font_family`/`mono_family`（Noto Sans SC / Google Sans Code 覆盖在模式切换后保持不变），也不导航、不丢页面状态、不引入持久化。启动默认 Dark 仍在 `app/mod.rs`，本改动不改变启动默认。收起模式的 More 触发按钮不再有可见边框（保留 `border_1` + 透明色以维持 28px 盒模型与键盘 focus 环），按钮槽位自身用 flex 居中其 ellipsis，使图标落在 28px 方形正中而不是左上角；外框尺寸、位置、布局占位与命中范围不变，tooltip 与可访问名称均为 “More”；菜单内仍有 Notifications、Issues、PRs、Toggle theme、New，各有图标与标签，当前全局路由在菜单项上标记（主题项不标 Check），New 继续 disabled。菜单由侧栏自绘（用 Ely 主题 token：overlay surface、border、elevation 与 menu width），打开状态、焦点归属与按键由 `Shell` 拥有：点 More 打开面板并把焦点移入，方向键移动高亮、Enter/Space 执行、Esc 关闭并把焦点交回 More 按钮（可立即再按 Enter 重开）。自绘原因见开发日志：Ely `OverflowMenu` 的私有 focus takeover 会在收起动画重绘时被重新武装，导致 Esc 或窗口变化无法关闭面板。菜单打开期间 Tab 被消费，Ctrl+K 会先关闭菜单再开 palette；侧栏专用透明 dismissal shield 阻止外点关闭同时点击背后页面。窗口 resize/maximize/restore 与展开/收起都会关闭菜单；展开时菜单节点离树并回到壳层焦点。没有引入创建资源动作或新页面。

## 平滑滚动

`src/ui/scroll/motion.rs` 提供项目公共滚动平滑：离散鼠标滚轮累加进目标偏移，按真实时间用 `ely_core::motion::ease_out_cubic`（约 130ms）缓动；触控板/高精度像素滚动直接应用，不做二次惯性；GPUI 0.3.10 新增的触屏 `ScrollSource::Touch`（含手指抬起后 GPUI 合成的动量）也走直通，避免叠加第二层惯性；边界 clamp 到 GPUI 的 `[-max, 0]`，内容变短时同样收敛；无动画时不请求帧，遵循 reduced-motion。透明 `wheel_overlay` 在捕获阶段拦截指针所在区域，只消费一次并抑制 GPUI 内建的逐事件跳变；键盘 reveal、路由重置和 palette 光标移动会取消在途缓动。

内容平滑已接入：侧栏仓库 viewport、每会话 island 页面 viewport、palette 结果列表及横向 workspace tabs。每个区域各有独立 `Motion<ScrollHandle>`/真实 `ScrollHandle`，互不串扰；嵌套区域只消费一次。页面 `wheel_overlay` 只覆盖标签条以下的区域，不抢标签条的横向滚轮事件。精确 Pointer 与 Touch 直通，程序化 reveal 取消旧目标。

仓库 viewport 与应用级标签条现已接入 PR #29 的统一 [滚动条](scrolling.md)。侧栏持有独立 `repo_bars`，以纵轴 `BarId`、`Style::DEFAULT`、`Placement::overlay(4, 8)` 贴在仓库区域右侧，不挤压行高。样式、几何、拖动、140ms 双向可逆 fade 均来自 `src/ui/scroll/**`；`tab_scrollbar.rs` 已删除，不保留副本。仓库条 hover 绑定真实仓库区域，footer、账号与快捷按钮不参与；折叠/展开与窗口变化沿用真实 scroll viewport 重新计算。

`Motion<T>` 实现公共 `ScrollTarget`，仍读写原来的 `repo_scroll`。thumb 开始拖动和每次写入都取消平滑目标，拖动中不建立新的 wheel 目标，释放后继续从当前位置处理输入，防止拖后弹回；条绘制在透明 wheel overlay 之后，保留 thumb 命中。外部释放只 settle 本区域已记录的拖动，Esc、窗口失活与尺寸变化清理仓库条状态；tabs 的横轴、重排 hold 与侧栏 resizer sash 仍分别拥有自己的状态。

滚动条显隐与内容平滑是两个机制，同属 `src/ui/scroll`：`Bars` 负责显隐、`Motion<T>` 负责内容 offset。旧 `ui::scrolling` 已删除；tabs、repo、page、palette 都使用公共 motion，但 account-ui/content-reader 的独立工作树尚待同步接线，不能据接口可用宣称其 UI 已迁移。此前已合入的 workspace tabs、More、sash、分割线、身份与 indicator 约束保留。验证与预览边界见 [开发日志](devlog/2026-10-25-sidebar-layout.md)。
