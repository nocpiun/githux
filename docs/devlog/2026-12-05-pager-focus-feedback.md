# 页码菜单焦点归属与仓库列表的单一进度

日期 2026-12-05。任务 `pager-focus-feedback`。自 #197 合入 `main` 后的小型跟进，分别对应 [PR #199 的附注](https://github.com/nocpiun/githux/pull/199#issuecomment-7427622016) 与 [PR #205 的附注](https://github.com/nocpiun/githux/pull/205#issuecomment-7427575519)。本 PR 与那两个 PR 相互独立，不包含它们的改动。

## 观察到的两个问题

1. 共享页码控件的省略号菜单保存的是**高亮行号**，绘制时用当前可见区间解释它。实测（Windows，GPUI 测试二进制）：16 页的列表停在第 1 页，360 logical px 时可见 `1, 2, …, 16`，右侧省略号菜单从第 3 页开始；按下 7 次 Down 后高亮第 10 页。把面板加宽到 650 px 后菜单仍然打开，但区间变为第 9–15 页，同一行号已指向第 15 页，Enter 于是跳到第 15 页。继续加宽到 1,050 px 时第 10 页变成可见按钮，原实现直接关闭菜单并把焦点留在省略号上，Enter 打开的是另一段区间。
2. 仓库 Issues/Pull requests 的前台翻页读取同时触发 Shell 工具栏和列表自身的进度：`RepositoryPage::is_refreshing()` 把 `issues.busy()` / `pulls.busy()` 计入，`shell_refresh::state_for_active_page` 据此让 `tab-refresh` 转圈，而列表头或页码栏也画加载图标。一次读取出现两个进度标记，并且工具栏此时还可发起一次会替换该列表的刷新。

## 改动

- `OpenGap` 改存**页号** `page` 与最近一次解析出的行 `row`。`PageNumbers::gap_page` 与新增的 `gap_row` 用二分把行与页互相换算，紧凑选择器的行号偏移也集中在这里，`menu.rs` 不再各自推导。缩放后按新区间重新解析页号；仍在某个省略号区间内时菜单保持打开并重新定位高亮行，该页变成可见按钮时关闭菜单并把键盘焦点交给那个按钮，否则仍按原规则回到触发按钮。每个可见页码按钮持有稳定的 `FocusHandle`（`PagerState::page_focus`），键为零基页索引，与 `Slot::Page` 的值一致；交接时用 `Slot::Page(index)` 的值解析，不用槽位序号，也不调用会 panic 的 `PageNumbers::index`。
- 菜单面板仍持有键盘焦点，高亮行通过 GPUI 已有的 `aria_selected` 与 `aria_active_descendant` 报告选中项，虚拟列表滚动后仍指向当前行。未新增自绘的无障碍结构。
- 仓库拉取归属：`refresh_repository` 用 `start_refresh_pass_list_reads` 启动它自己的列表读取，这两次读取标记 `started_by_toolbar`。`RepositoryPage::list_reads` 汇总当前两个列表的前台读取；`toolbar_is_refreshing` 检查所有 toolbar-originated 列表读取，`list_owns_progress` 检查所有普通列表读取，`list_progress_is_in_toolbar` 只投影当前列表的绘制归属。工具栏发起的刷新只在工具栏显示，列表自己的读取只在列表头或页码栏显示，工具栏在被任一列表占用的期间保持禁用。后台预取本来就不属于 `busy()`，不显示进度。日期范围、页码目的地与请求策略未改。
- Shell 回归新增 `repository_lists_use_one_loading_indicator_for_page_reads_and_refreshes`：真实 Shell 挂载仓库页，两种列表各自挂起首载与显式刷新，断言同一时刻只有一个进度标记、工具栏在列表占用时禁用，且刷新期间已显示的行保留。

## 验证

- 基线复现：在未改动的 `ffc3a35` 上运行新回归 `open_gap_menu_keeps_the_chosen_page_when_the_pane_resizes`，run `b784a874` 在 360→650 处以 `left: [15] right: [10]` 失败，与 PR 附注一致。
- 修复后 `ui::work_list_pager::tests` 5 项全部通过（run `f67258c5`）。菜单用例覆盖 360→650 的“菜单存活、Enter 仍是第 10 页”，以及 360→1,050 的“高亮页变成按钮、焦点交接后 Enter 仍是第 10 页”。
- Escape 路径（说明验证边界）：`numbered_pager_fits_a_resizing_clipped_pane_and_opens_exact_gap_targets` 在独立测试窗格里先注册应用自己的 `Shell::bind_keys`（含 `escape` → `CancelTabDrag`），再用真实 Escape 键事件断言只关闭页码菜单、焦点回到触发按钮、并可由该触发器重新打开；它证明的是“菜单的按键处理先于该绑定匹配并停止传播”这条路径，不是完整 Shell 中的分发。`escape_cancels_a_tab_drag_and_dragging_keeps_the_scrollbar_up` 仍通过（run `33d434e8`），但它经 `dispatch_action` 直接派发动作，并未经过菜单。两者合起来覆盖“菜单拦截”和“动作本身仍能取消拖动”，完整 Shell 内从菜单到拖动的单一路径没有端到端用例。
- 仓库列表：`repository_lists_use_one_loading_indicator_for_page_reads_and_refreshes` 通过（run `000d51e0`），两种列表都断言“列表自己读取时进度标记存在且只有一个 + 工具栏禁用”“工具栏刷新只在工具栏显示、列表头与页码栏安静、原行保留”，Pull requests 另外覆盖一次挂起的远处页码选择（进度只在页码栏、工具栏禁用）。
- 全量 `cargo test --bin githux` 通过（run `343c8349`，1988 passed）。首轮全量中的 `cancelled_and_stale_replies_never_overwrite_the_new_operation` 失败只出现一次，单独重跑与随后全量重跑均通过，属既有的账户控制器时序抖动，与本次改动路径无关。
- `cargo clippy --all-targets --bin githux -- -D warnings` 通过（run `da2b1505`）。
- 边界：以上都在 GPUI 测试平台完成，验证的是控件状态、焦点归属与绘制出的图示，不是 Windows 原生输入分发或 DPI 视觉验收；原生窗口的人工观感仍按既有流程验收。

## 审查后修正（PR #212 第二轮）

Proval 首轮给出三条阻塞项与两条附注，现已修正：

- **切 Tab 后工具栏仍可点**：`list_owns_progress` 原先只看活动列表，隐藏列表的读取仍会让 `refresh_if_idle` 拒绝刷新，工具栏却显示 Ready。现在按**所有**列表读取判断占用，工具栏状态与真实准入一致。
- **焦点留在不再绘制的句柄上**：页码按钮每帧重建句柄，选中后该页成为当前页、改为绘制稳定句柄，旧句柄不再出现在画面中。现在选中动作在同一回调里先把焦点交还当前页句柄；同时裁剪已离开画面的页码句柄。
- **滚轮把高亮行移出已绘制窗口**：菜单高亮原先只由键盘改变，滚轮只移动绘制窗口，导致 Enter 选中的行并不在画面里，辅助技术的 active descendant 也消失。现在按 uniform list 的实际偏移与行高算出绘制窗口，滚轮后把高亮收敛到可见行；键盘移动后待列表真正滚到目标行再解除保护（`OpenGap::reveal`）。
- **仓库详情未到时的双加载**：列表头在等待仓库摘要/快照时也会画占位加载，而工具栏为同一批页面级读取转圈。列表头现在只在工具栏没有报告页面级工作时画这个占位。
- 回归加强：挂起的列表读取断言恰好一个标记（并检查标记确实存在），Pull requests 追加挂起的远处页码选择；上一轮“Escape 已端到端验证”的说法按实际路径收窄。
- **第四次修正（审查线程）**：弹窗可见高度改用本帧量得的面板高度减去边框与内边距（滚动列表填充内区），末行由偏移加内区高度推出以保留部分显示的行。此前读滚动句柄，缩短后一帧仍报上一布局的高度，把已不显示的行当成可见，于是既不滚回也不登记待揭示。回归追加“高度单独变化”的一段：滚到末尾后只缩短窗口（缩到高亮行会落进面板底部内边距的尺寸），断言高亮行仍完整落在弹窗内区再按 Enter。另在真实 Shell 用例中加入“刷新在途时切到 Code” 一步，断言隐藏列表的读取仍让工具栏不可用（`list_owns_progress` 覆盖全部列表读取）。
- **第三次修正（滚轮后再缩放、以及缩短弹窗）**：上一轮只按偏移变化区分“滚轮”和“重排”，但缩短弹窗会顺带把偏移钳小，看起来就像读者滚过；窄化还会让一帧沿用上一布局的高度。现在每帧分别记录**布局输入（数量、行高、高度）与偏移**：布局变化一律视为重排（保留高亮页并把它滚回可见，待揭示意图重新计帧），只有“偏移变化且布局不变”才按滚轮处理（高亮跟随可见行）。键盘移动的待揭示意图带帧数上限，滚动不到就跟随视图，Enter 在中间帧也不会落空。Enter/Space 一律按高亮**所代表的页号**解析（`gap_page` 的逆运算 `gap_row`），而不是按当时恰好带高亮的那一行；因此重排后即使滚动尚未落地，激活的仍是读者选中的页。待揭示的存在会请求后续帧，使高亮尽快落回该页的可见行。新增 `gap_menu_keeps_the_chosen_page_when_a_scrolled_menu_is_resized`（after-gap，加宽后起点移动）与 `gap_menu_keeps_the_chosen_page_when_a_shortening_popup_clamps_its_offset`（缩短弹窗钳小偏移）两条回归。

验证：`ui::work_list_pager::tests` 8 项通过（run `0f20e425`，含滚轮跟随、滚轮后加宽、缩短弹窗钳偏移、选中后焦点仍可用），仓库 Issues/Pulls 定向用例 46 项通过（run `243f2d21`），Shell 列表进度用例通过（run `b4f365e5`），全量 `cargo test --bin githux` 通过（run `a81918e1`，1990 passed；一次失败是既有的网络线程与测试调度器竞态，串行/重跑即过），`cargo clippy --all-targets --bin githux -- -D warnings`（run `9f7b91e8`）与 `cargo fmt --all -- --check`（run `65f50e4a`）通过。缩短弹窗用例同时缩窄面板，并以“尾页之前的最后一个页码按钮前移”断言 after-gap 起点确实提前后才按 Enter。

## Follow-up verification

The reverse interaction is now covered in `open_gap_menu_keeps_the_chosen_page_when_the_pane_resizes`. After the selected page becomes a visible button, shrinking the pane reopens the corresponding gap and returns keyboard focus to the menu before Enter. The focused pager tests passed in run `c9370aa9-fac2-4a34-9a39-b2d125615ca0`. Toolbar progress now checks every toolbar-originated foreground list read, including a request hidden by switching to Code. The repository regression passed in run `01ad40e1-207f-45b6-a898-0618600f325f`.

A deferred reveal gives up requesting animation frames after its bounded wait while retaining the original page identity. Enter therefore continues to resolve the selected page even when a constrained list does not apply the scroll. Wheel movement still updates the highlighted visible row through the existing path.

The standalone `global_work_items` test assembly exposes only bundled fonts through `src/bin_support/work_items_platform.rs`, avoiding the full Windows platform module and its caption dependencies. The focused example pager tests passed in run `f5daa92b-b32d-4922-8bd9-d6c0189d0e6d`.
