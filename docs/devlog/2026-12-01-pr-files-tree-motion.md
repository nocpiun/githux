# 2026-12-01 · PR Files changed 文件树 motion

## 背景

PR Files changed 左侧文件树此前是瞬时展开/收起目录，工具栏的 Hide/Show files 也只是把面板一次性从布局中移除。负责人要求目录披露与面板开合都有动画，同时保持文件选择、分割线、滚动与 diff 位置、键盘焦点稳定，并复用项目已有的 motion 语言。

## 实现

- **motion 状态（`src/ui/pr_files/navigator.rs`）**
  - 新增 `Ease { presented, from, to, started }`：用 `ely_core::motion::ease_out_cubic` 在 160ms（目录披露，`DISCLOSURE_MS`）或 200ms（面板显隐，`PANE_MS`）内推进 0..1 的呈现值；`retarget` 以当前呈现值为起点，因此中途反向连续而不是从端点重放。
  - `collapsed: HashSet<String>` 仍是目标状态；`reveals: HashMap<String, Ease>` 只保存仍在运动的目录。缺失条目表示已静止在该目录的 `collapsed` 状态。
  - 行呈现系数由祖先目录的 `reveal` 连乘得到：目录行只受祖先影响（自身高度不动），子树文件/子目录随祖先披露缩放并同比例淡出。
  - 收起动画期间子树仍留在 `entries` 中（`settled_collapsed` 仅在无运动中条目时才隐藏），动画结束后由 `rebuild_preserving_cursor` 移除；展开时子树立即以 0 呈现值插回再长到 26px。插入/移除都发生在高度为 0 的时刻，因此下方行不会跳变。
  - 键盘光标在结构性重建后按条目身份（目录路径或文件索引）恢复，不回到首行。
- **行渲染**
  - 文件树从 `uniform_list` 改为普通纵向滚动容器 + `ScrollHandle`：每页最多 30 个文件，条目规模由分页界定，逐行高度动画不需要虚拟列表重测量。行仍是滚动容器的直接子元素，方向键/Home/End 仍按索引 `scroll_to_item`。
  - 行高为 `26px × 呈现系数`，同值作为透明度；系数为 0 的行只保留占位（维持索引稳定），不绘制内容、不注册调试选择器，也没有命中区。
- **面板开合（`src/ui/pr_files/mod.rs`）**
  - 宽布局动画面板宽度、窄布局动画面板高度；可见分界由外层面板的尺寸与 `5px` sash/frame 位置共享，diff 始终贴住该分界。
  - 关闭动画结束后（`openness == 0` 且目标关闭）不再渲染导航、sash、搜索框与文件树；关闭过程中若键盘焦点在树或搜索框内，则把焦点交给 diff 面板（`Diff::focus`）。
  - 收起/展开行与面板移动都会请求动画帧；reduced motion 时两者在点击的同一帧直接到达目标。
- **测试时钟**：`FilesView` 增加 `#[cfg(test)] clock_pinned`（与 Shell 的 tab 时钟同一模式），回归用 `step_motion`/`settle_tree` 逐步推进 motion 时钟并逐帧断言，不依赖真实等待。

## PR #169 审查修复

- **筛选结果忽略目录披露状态**（P2）：`entries()` 在筛选时返回平面文件行，但行高系数仍乘以祖先目录的披露进度，收起目录后筛选其内部文件会得到 0 高度、无命中区的结果，且平面结果里没有可展开的目录。`Navigator` 现在在 `rebuild` 时记录当前是否筛选，`factor()` 对筛选结果恒为 1；`stacked_height` 走同一入口。回归：收起 `docs` 后筛选 `pr-files-changed.md`，结果行仍为 26px 且不再出现目录行。
- **窄布局树的滚动视口以实际可见高度为准**（P2）：外层面板被 `max_h(38%)` 限制，但内层导航仍使用未截断的 `stacked_height`，树的滚动视口落在可视区域之外并被裁掉，底部文件无法滚入。内层改为 `h_full()` 填满已截断的面板。回归：多页 fixture 在 490×640 下树视口不超过面板，`max_offset > 0`，`End` 能滚到列表末尾。
- **行不参与 flex 压缩**（自查发现，与上一条同源）：树改为普通 flex 列后，行默认 `flex_shrink: 1`，满页 30 个文件时会被压扁且滚动范围变成 0。行与占位行都加 `flex_none()`。回归：满页宽布局下 `pr-file-3` 仍为 26px、树有滚动范围且可到达末尾。

## 验证

均通过 `node scripts/verify.mjs`：

- `cargo test --locked --bin githux -- files_changed_folder_disclosure files_changed_navigator_pane files_changed_navigates_filters files_changed_redesign` — PASS，4/4（run `93d301b0-3538-4d1d-ac3a-300346fc67fb`：running 89.9s，slot wait 5.3s）。覆盖：目录收起后子行高度落在 (0, 26) 内、行始终在面板边界内、面板宽度不变；中途反向从当前高度继续增长；静止后 26px、再次收起后子行与命中区消失且光标仍在目录行；键盘再次激活同一行恢复子树；面板宽度在 (0, full) 内变化、diff 左缘跟随、反向连续、关闭后导航/sash/搜索框/树全部不渲染、reduced motion 单帧到达目标。
- `cargo test --locked --bin githux -- files_changed_shell_tabs_load_lazily` — PASS（run `7c08eac9-6f88-4f29-bfa5-13a1dd46c994`：running 95.7s，slot wait 0.2s）。正式 Shell 挂载的 Files changed 面：收起 `assets` 后 `pr-file-3` 与命中区消失、目录行仍在，再次展开恢复且不重复读取 `/pulls/5/files`。
- 既有 `files_changed_navigates_filters_and_copies_rendered_code` 在收起目录后改为推进 motion 时钟再断言子行消失，其余键盘/筛选/复制断言不变。

- 修复后的聚焦回归：`cargo test --locked --bin githux -- files_changed_full_page_tree files_changed_stacked_tree files_changed_folder_disclosure` — PASS（run `86e4617a-ddbf-4254-a94f-bc8e2ab19df1`）。

验证边界：GPUI 测试平台不经过 Windows 原生输入分发，真实窗口的动画手感、DPI 与鼠标交互仍由负责人在 main 上视觉验收；滚动位置上方的目录收起时内容会随动画平滑上移（不重置滚动偏移），该行为未单独做原生手感验收。

## 未完成 / 后续

- 滚动锚定（收起视口上方的目录时保持可见行不动）未实现，当前按内容平滑位移处理。
- 其他树（仓库浏览、右侧工作区标签树）的目录披露仍未动画化，属于各自主题的独立任务。
