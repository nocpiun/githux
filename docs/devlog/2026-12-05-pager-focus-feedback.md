# 页码菜单焦点归属与仓库列表的单一进度

日期 2026-12-05。任务 `pager-focus-feedback`。自 #197 合入 `main` 后的小型跟进，分别对应 [PR #199 的附注](https://github.com/nocpiun/githux/pull/199#issuecomment-7427622016) 与 [PR #205 的附注](https://github.com/nocpiun/githux/pull/205#issuecomment-7427575519)。本 PR 与那两个 PR 相互独立，不包含它们的改动。

## 观察到的两个问题

1. 共享页码控件的省略号菜单保存的是**高亮行号**，绘制时用当前可见区间解释它。实测（Windows，GPUI 测试二进制）：16 页的列表停在第 1 页，360 logical px 时可见 `1, 2, …, 16`，右侧省略号菜单从第 3 页开始；按下 7 次 Down 后高亮第 10 页。把面板加宽到 650 px 后菜单仍然打开，但区间变为第 9–15 页，同一行号已指向第 15 页，Enter 于是跳到第 15 页。继续加宽到 1,050 px 时第 10 页变成可见按钮，原实现直接关闭菜单并把焦点留在省略号上，Enter 打开的是另一段区间。
2. 仓库 Issues/Pull requests 的前台翻页读取同时触发 Shell 工具栏和列表自身的进度：`RepositoryPage::is_refreshing()` 把 `issues.busy()` / `pulls.busy()` 计入，`shell_refresh::state_for_active_page` 据此让 `tab-refresh` 转圈，而列表头或页码栏也画加载图标。一次读取出现两个进度标记，并且工具栏此时还可发起一次会替换该列表的刷新。

## 改动

- `OpenGap` 改存**页号** `page` 与最近一次解析出的行 `row`。`PageNumbers::gap_page` 与新增的 `gap_row` 用二分把行与页互相换算，紧凑选择器的行号偏移也集中在这里，`menu.rs` 不再各自推导。缩放后按新区间重新解析页号；仍在某个省略号区间内时菜单保持打开并重新定位高亮行，该页变成可见按钮时关闭菜单并把键盘焦点交给那个按钮，否则仍按原规则回到触发按钮。每个可见页码按钮持有稳定的 `FocusHandle`（`PagerState::page_focus`），键为零基页索引，与 `Slot::Page` 的值一致；交接时用 `Slot::Page(index)` 的值解析，不用槽位序号，也不调用会 panic 的 `PageNumbers::index`。
- 菜单面板仍持有键盘焦点，高亮行通过 GPUI 已有的 `aria_selected` 与 `aria_active_descendant` 报告选中项，虚拟列表滚动后仍指向当前行。未新增自绘的无障碍结构。
- 仓库拉取归属：`refresh_repository` 用 `start_refresh_pass_list_reads` 启动它自己的列表读取，这两次读取标记 `started_by_toolbar`。`RepositoryPage::list_progress` 汇总当前列表的前台读取与它是否来自工具栏；`toolbar_is_refreshing` / `list_owns_progress` / `list_progress_is_in_toolbar` 三处投影保证同一读取只由一处绘制：工具栏发起的刷新只在工具栏显示，列表自己的读取只在列表头或页码栏显示，工具栏在被列表占用的期间保持禁用（与全局列表相同的“等所选页加载”状态）。后台预取本来就不属于 `busy()`，不显示进度。日期范围、页码目的地与请求策略未改。
- Shell 回归新增 `repository_lists_use_one_loading_indicator_for_page_reads_and_refreshes`：真实 Shell 挂载仓库页，两种列表各自挂起首载与显式刷新，断言同一时刻只有一个进度标记、工具栏在列表占用时禁用，且刷新期间已显示的行保留。

## 验证

- 基线复现：在未改动的 `ffc3a35` 上运行新回归 `open_gap_menu_keeps_the_chosen_page_when_the_pane_resizes`，run `b784a874` 在 360→650 处以 `left: [15] right: [10]` 失败，与 PR 附注一致。
- 修复后 `ui::work_list_pager::tests` 5 项全部通过（run `f67258c5`）。菜单用例覆盖 360→650 的“菜单存活、Enter 仍是第 10 页”，以及 360→1,050 的“高亮页变成按钮、焦点交接后 Enter 仍是第 10 页”。
- 真实 Escape：`numbered_pager_fits_a_resizing_clipped_pane_and_opens_exact_gap_targets` 现在先注册应用自己的 `Shell::bind_keys`（含 `escape` → `CancelTabDrag`），再断言真实 Escape 只关闭页码菜单、焦点回到触发按钮、并可由该触发器重新打开。`escape_cancels_a_tab_drag_and_dragging_keeps_the_scrollbar_up` 继续通过（run `33d434e8`），证明正常拖动取消未被菜单的 `stop_propagation` 影响。
- 仓库列表：`repository_lists_use_one_loading_indicator_for_page_reads_and_refreshes` 通过（run `1b0b4eb2`），两种列表覆盖“列表自己读取的一处进度 + 工具栏禁用”与“工具栏刷新的一处进度 + 列表头/页码栏安静”。
- 全量 `cargo test --bin githux` 通过（run `c0e2fa40`，1987 passed）。首轮全量中的 `cancelled_and_stale_replies_never_overwrite_the_new_operation` 失败只出现一次，单独重跑与随后全量重跑均通过，属既有的账户控制器时序抖动，与本次改动路径无关。
- `cargo clippy --all-targets --bin githux -- -D warnings` 通过（run `da2b1505`）。
- 边界：以上都在 GPUI 测试平台完成，验证的是控件状态、焦点归属与绘制出的图示，不是 Windows 原生输入分发或 DPI 视觉验收；原生窗口的人工观感仍按既有流程验收。
