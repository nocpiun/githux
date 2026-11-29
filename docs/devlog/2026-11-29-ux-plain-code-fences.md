# ux-plain-code-fences：未声明语言的围栏代码块

更新：2026-11-29。任务 `ux-plain-code-fences`，分支 `fix/ux-plain-code-fences`，base `bbcee96`。
范围：共享 Markdown 阅读器的围栏代码块渲染（`src/ui/reader/markdown/{document,inline}.rs`），不含 PR diff 代码视图。

## 触发与基线

2026-11-29 Gemini UI/UX 审计（观察于 `5fe7e60`）报告未声明语言的 Markdown 围栏代码块出现不该有的颜色，以及长行在词中断行。核对基线代码后确认三处独立原因：

1. 顶层 `Block::Code` 在 `language == None` 时调用通用的 `ely_core::forms::code_highlights`（C-like 推断）。没有语言标记的 Java 堆栈因此被当成 C-like 着色，`let`/`class`/数字/注释都被上色。
2. 代码块正文复用正文段落排版，`Paragraph` 会按可用宽度逐字形硬折行，长路径与长 token 被截成多行，复制文本虽仍正确但阅读与横向定位都被打乱。
3. 嵌套在引用/列表/脚注里的 `Block::Code`（`nested_keyed`）完全丢弃语言，只把 `text.clone()` 画成无字号的普通子块，既不上色也不注册 `DocText` 单元以外的可选择几何。

最小复现：一个未标注的 Java 堆栈 + 一段其后的正文，在窄视口（420px）下观察颜色、行数与水平滚动，再核对 `Ctrl+A` 复制字节。

## 修改

- `Block::Code` 的顶层与嵌套 arm 合并为一个 `MarkdownView::code_block`，两条路径共用同一份渲染、选区注册与横向滚动，嵌套代码块不再退化为纯文本。
- 颜色只来自显式语言：`language.and_then(ely_core::forms::syntax_fenced)`。未标注、未知语言名，以及 Ely 认定为 prose 的 `text`/`plaintext`/`plain` 都不产生任何 syntax 区间，因此不上色。已知显式语言（`rust`、`bash`、`sql` 等）继续用 `code_highlights_with`。
- `ParagraphView::nowrap()` 新增预格式化模式：只有真实换行才结束一行，长行保留字面字节；测量布局返回最宽行的真实字形宽度，`ParagraphView` 在 nowrap 下不再 `w_full()`，宽度由内容决定。
- 每个代码块按 `DocText` 单元索引持有自己的 `gpui::ScrollHandle`，`overflow_x_scroll()` + `restrict_scroll_to_axis()` 让原生横向输入只作用于该块，纵向滚轮继续滚动文档列表。代码块外层滚动视口宽度仍等于代码块宽度，语言标签与滚动条不随内容横移。
- 同一时刻只为指针所在（或正在拖动其 thumb）的代码块构建一条共享 `Bar`：`BarId` 在窗口内唯一，避免多个悬停代码块共享同一 owner/name。`code_scrolls` 单独保存每个代码块的 offset，切换回同一块时保留横向位置。
- 代码块条使用 `src/ui/scroll` 的 `Bars`/`Fade`/`Bar`，不复制第二套外观或拖动实现；`MarkdownView` 现在有可 pin 的 `ScrollClock`，与 reader 共用同一套测试时钟。

### hover 归属的修正（间歇性失败的真实原因）

第一版 `tick_code_bar` 在 `opacity <= 0.0 && !dragging` 时清空 `code_bar_block`。淡入的首个采样可能恰好是 0 透明度（`hover_code` 与随后的绘制落在同一毫秒），于是 owner 在淡入过程中被清掉，代码块失去自己的条，滚动条断言间歇性失败。修正：

- 只在 `!is_animating() && !dragging && opacity <= 0.0` 时释放 owner，即淡出真正结束之后。
- 新增 `code_hovered`：记录指针真正停留的代码块，来自已被离开的块的迟到 `false` 事件不会关掉新 owner 的条；两块之间移动直接在同一帧移交，并保持已绘制的透明度。
- 拖拽期间忽略 hover 变化，保证 thumb 拖动中条不会换 owner。
- 没有用 `sleep` 或轮询掩盖：断言读的是 owner 与采样透明度，不依赖真实时间。

## 验证

均为 GPUI 测试平台上的真实渲染（`cargo test`，不触网）：

| 用例 | 覆盖 |
| --- | --- |
| `an_unlabelled_fence_is_plain_preformatted_text_that_scrolls` | 未标注 Java 堆栈：`syntax_runs == 0`；三行 = 三次真实换行、高度 3×line_height；长行宽度比视口宽 100px 以上；横向 wheel 位移与 delta 一致且文档位置不变；点击落在滚动后的长行内部（映射到真实字形）；纵向 wheel 仍滚动文档且不横向移动；`Ctrl+A` 复制包含完整原始堆栈（空格与 Unicode 原样） |
| `code_bar_owner_survives_first_zero_sample_and_follows_the_hover` | 时钟 pin 在淡入起点：owner 存在且采样透明度为 0；同一时刻再跑一帧仍保留 owner；140ms 中段 owner 不变且 0 < opacity < 1；稳定后 opacity = 1；移动到第二个代码块同帧移交 owner；离开后淡出中保留 owner，淡出结束才释放并隐藏条 |
| `a_supported_labelled_fence_keeps_syntax_colours_without_wrapping` | 显式 `rust` 仍有 syntax 区间，仍是一硬换行一行、不折行 |
| `nested_code_before_a_linked_paragraph_keeps_their_own_text`（扩展） | 引用内围栏现在有真实字形布局与代码字体、无 syntax 区间，且其后链接仍解析到自己的单元 |
| `a_fenced_code_block_can_be_dragged_and_copied`、`code_fence_language_sits_near_the_block_top`（保留） | 围栏拖选/复制与语言标签位置未回归 |

命令与 runner 记录（`node scripts/verify.mjs -- cargo ...`，日志在 `.agents/task/runs/`）：

- `cargo fmt --all`
- `cargo clippy --locked --all-targets -- -D warnings`
- `cargo test --locked --bin githux -- ui::reader`（243 通过；审查返工后 244 通过，含新增拖动释放回归）
- `cargo test --locked --bin githux -- code`（39 通过）

## 审查返工（第 1 轮）

Codex 在首轮审查指出 P2：共享 `Bar` 只在拖动开始时调用 `on_drag(true)`，Markdown 的渲染路径没有在平台释放后调用 `code_bars.settle`，`ReaderView` 的已有 settle 只处理文档纵条。结果代码块 thumb 拖动结束后 `dragging` 永久保留，`hover_code` 会忽略后续 hover，条固定在该代码块，直到换文档。

修复：新增 `MarkdownView::settle_code_bar`，在 `MarkdownView` 根的 mouse-up / mouse-up-out、每帧 tick（平台已结束拖动时）以及 `ReaderView::settle_bars`（覆盖 reader 根上的释放）对当前 owner 的句柄调用 `Bars::settle`；`cancel_gesture`（失活、隐藏、Esc、换文）调用 `cancel_code_bar` 结束拖动并清掉 fade。回归 `a_released_code_bar_thumb_hands_the_bar_to_the_next_fence`：拖动第一个代码块 thumb、在围栏外释放后断言 `code_bar_dragging == false`，随后悬停第二个代码块断言 owner 变为 `Some(2)` 且 thumb 可见。修复前该断言会失败。

### 第 2 轮

Codex 指出：拖出围栏时 `hover_code` 的早退丢弃了 leave/enter，`settle` 只清 `dragging` 不改 hover，于是空白处释放会留下常驻的条，直接在另一代码块上释放也不会把条交给它。

修复：拖拽期间仍更新 `code_hovered`（真实 hover），只固定显示 owner；`settle_code_bar` 在拖动结束后用最新的指针位置（`on_mouse_move` 与 mouse-up 记录）命中已渲染代码块的 scroll viewport，重新设置 `code_hovered`/`code_bar_block` 和 `Bars::hover`：空白处松开走淡出，另一代码块上松开同帧移交。回归 `a_released_code_bar_thumb_reconciles_the_hover` 覆盖两种释放位置：空白处释放后断言 `dragging == false`、owner 清空且 thumb 消失；在第二个代码块上释放后断言 owner 变为 `Some(2)` 且 thumb 可见。修复前两条断言都会失败（bar 被固定）。

### 第 3 轮

Codex 指出释放时的 viewport 命中扫描包含虚拟化已卸载但仍保留句柄的代码块；旧 bounds 可能落在窗口坐标里，导致空白处释放把条分给屏外代码块，或最小面积比较选中错误 owner。

修复：`code_fence_at` 与段落命中一样只接受 `visible_units` 中本帧已布局的单元；未渲染的句柄不参与。该规则与既有段落命中同源，正常释放路径由前一轮回归覆盖；专门的虚拟化旧坐标探针没有新增（ScrollHandle 的 bounds 由真实布局写入，测试平台没有可设的假 bounds），作为未覆盖项记录。

## 未覆盖

- 真实 Windows 窗口中的鼠标横向拖动、触控板双向手势、DPI 缩放下的 3px 条外观与手感未在本轮原生窗口核验；测试平台不经过原生输入分发。
- 代码块内的实际可选文本只在测试平台经过字形映射断言；真实平台 IME/拖选行为仍需负责人验收。
- 未改变 PR diff 代码视图（`src/ui/pr_files`）的折行策略，也不声称与 github.com 逐字节等价。
