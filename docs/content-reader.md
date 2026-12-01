# 可复用只读阅读器

更新：2026-12-01（summary 焦点环局部化与指针不显框；反应胶囊几何见 Issue/PR 页面文档）。R3 的 UI 切片，位于 `src/ui/reader/**`、独立预览 `examples/reader.rs` 和测试入口 `tests/reader.rs`。它消费已有的 [`content::PreparedContent`](../src/content/mod.rs) 与 `domain::blob::BlobIdentity`，把「已准备好的正文」呈现成本模块自行维护的 Markdown 阅读视图或只读源码视图；不读凭据、不落盘。图片能力是可注入的（`set_image_provider`），**由宿主提供的 provider 执行读取与解码**，reader 自身不在 render 中发网络或解码；不传 provider 时合法待请求图片保持零高度，alt 语义继续保存在复制文本中，见 [README 图片](reader-images.md)。

**状态边界：** 阅读器组件与预览已实现并通过测试平台验证；**尚未接入 `src/ui/mod.rs` / `src/app` / 仓库页面**，因此主界面仍不显示真实仓库正文。接入属于后续 data⇄UI 接线任务，本轮不把预览当作「真实数据已接主界面」。

## 调用契约

```rust
use crate::ui::reader::{DocumentKind, ReaderView, ResourceContext, LinkTarget};

let context = ResourceContext::from_prepared(&prepared); // 或 ::from_identity(&BlobIdentity)
let kind = DocumentKind::for_path(context.path());
let view = cx.new(|cx| ReaderView::from_prepared(prepared, kind, window, cx));
view.update(cx, |view, _| {
    view.on_action(Rc::new(move |action, window, cx| match action {
        // 集成层决定真正打开外部 URL 或切换到同一 commit 的另一个文件。
        ReaderAction::Link(LinkTarget::Repository(link)) => open_same_commit(link),
        ReaderAction::Link(LinkTarget::External { url }) => cx.open_url(&url),
        ReaderAction::Link(_) => {}
    }));
});
```

- `PreparedBody::Utf8 { text, .. }` → `DocumentKind::Markdown` 走 `src/ui/reader/markdown/` 内的本地组件（解析、布局、选择、滚动都由本模块持有）；`DocumentKind::Source { language }` 走 [`SourceView`](../src/ui/reader/source.rs)。`DocumentKind::for_path` 只按文件名判断 README / `*.md` / `*.markdown` / `*.mdx`，集成层可覆盖。
- `Empty` / `Unsupported(..)` / `TooLarge { .. }` → 居中状态面板，分别是「文件为空」「无法作为文本显示」「超出读取上限」；这些是阅读器的实际结果，不是给未设计页面用的占位卡片。
- `ReaderView::show(body, kind, window, cx)` 在同一上下文里替换正文；`ReaderView::handle_link(url, ...)` 供集成层或测试直接投递一次链接动作。

## 链接与相对资源

链接不再由渲染器直接交给系统浏览器。`links::resolve(raw, &context)` 只做纯函数解析，输出结构化的 `LinkTarget`：

| 地址形态 | 结果 | 说明 |
| --- | --- | --- |
| `http:` / `https:` | `External { url }` | 由集成层调用系统打开；阅读器自身不打开 |
| 相对路径、`./`、`../`、`/abs` | `Repository { owner, name, commit, path, anchor }` | 携带**读取时的固定 commit**，不回退到分支 latest |
| `#fragment` 或 `file.md#fragment` | `Anchor { id }` 或带 `anchor` 的仓库链接 | 阅读器本轮不滚动锚点，只报告目标 |
| `javascript:` `data:` `file:` `mailto:` 其他 scheme | `Refused { url, reason: Scheme }` | 不交给系统，不执行 |
| `//host/path` | `Refused { reason: ProtocolRelative }` | 无仓库语义 |
| 空地址、空路径、`%XX` 非法、含反斜杠或控制字符 | `Refused { reason }` | 含反斜杠的路径在 Windows 语义下不可判定 |

`..` 向仓库根攀升并在根处停止（与浏览器一致）；查询串按静态文件地址丢弃；`%XX` 严格解码，坏转义整体拒绝。图片地址复用同一边界转成 `ImageTarget`：相对/根路径固定到当前 commit，`https:` 进独立无凭据通路，`http:` 与 `file:`/`data:`/其他 scheme、UNC/反斜杠、空地址一律拒绝；图片不会绕过链接的危险 scheme 边界发起本地/SMB 读取。完整图片契约见 [README 图片](reader-images.md)。

原始 HTML 不再按文本显示：注释被丢弃，常见容器、行内、链接、图片与表格标签映射为与 Markdown 相同的块和样式，`<img>`/`<a>` 继续走既有图片与链接安全边界。支持子集、实体解码与明确未支持项见 [HTML 子集](#html-子集2026-10-29)。

## 只读源码

先核对了 Ely 的 `CodeEditor`（`src/editor/state.rs`、`view.rs`、`line.rs`）：它有行号、选区、`Ctrl+C`、`uniform_list` 纵向虚拟化，`read_only()` 会拒绝 `insert`/`paste`/`cut`/IME `replace_and_mark_text_in_range`。**但它仍有本轮不可接受的边界**：只读时顶部永远画一条带「Make editable」按钮的 `ReadOnlyBanner`（点击即解锁编辑），且 `overflow_hidden` 没有横向滚动，长行被裁掉。因此本模块不直接复用它，而是复用它的好部分——Ely 公开的 `code_highlights`、代码字体、gpui 的 `uniform_list` ——并删除全部输入路径：

- 没有文本输入处理器、没有 IME 处理器、没有编辑 action，因此键入、粘贴、删除都无法修改文档。测试用 `simulate_input("hello 世界 🌍")` 和 `backspace delete enter tab` 对比全文前后一致。
- 行号右对齐到实际行数位数，等宽字体取主题的 `mono_family`。行号 gutter 右侧间距是**原有 0.75rem 再增加 6px**（`source::gutter_gap`，16px rem 下约 18px），用真实布局 padding 实现、不是字符串空格；行文本与选择命中共用同一 `TextLayout` 起点，1/2/4/5 位行数的文字列不随之移动。
- 纵向/横向滚动条绑定 `UniformListScrollHandle.base_handle`（列表真实测量与滚动的那个句柄），不复用外层空容器 offset。范围直接来自列表的 `max_offset()`，不构建全量行。条使用与 workspace tabs 相同的 3px、20%/38% 透明度与 140ms `Fade` 状态机，见 [共享滚动条](#共享滚动条与未完成项)。
- 语法着色走 Ely 公开的 `code_highlights`（通用代码着色）。`language` 只是标签：Ely 把 `syntax_of` / `code_highlights_with` 保持为 crate 私有，按语言逐 fence 选语法会需要本地复制语法表或改上游，因此本轮明确只提供通用着色，不声称逐语言准确。
- 纵向用 `uniform_list`；横向用 `ListHorizontalSizingBehavior::Unconstrained` 让内容宽度可以超过视口。初始按字节长度取 8 个候选实测，这只是启动探测；每个可见行在 prepaint 时上报实际 `StyledText` 宽度，发现更宽的行便扩展横向范围。屏外行滚入视口后同样参与，避免中文/ASCII/emoji 混排时漏掉字节更短但视觉更宽的行，也避免预先排版所有行。选中背景在同一次 `StyledText` 布局里切分，不用第二套宽度估算；语法区间与选区边界顺序合并，复杂度为线性，不为每段重新扫描全部语法区间。
- 选择：左键按下/拖动扩展选区，`Shift` 扩展、`Ctrl+A` 全选、`Ctrl+C` 写入剪贴板。`Ctrl+A`/`Ctrl+C` 通过 `on_key_down` 检查 `secondary()`，不依赖焦点在某个输入控件上。

## 文档级选择

选区属于整个 Markdown 文档，不属于某一段：`DocText` 按渲染顺序登记每个文本单元（段落、标题、列表项、引用、表格单元格、围栏代码块、数学/图片替代文本或 HTML 文本）及其文档偏移、链接和顶层块映射，`MarkdownView` 只持有一份 anchor/head。指针经段落自己的真实排版换算成本地字节，再加单元起点得到文档偏移，因此可以跨标题/正文/列表/引用/代码/表格正反向连续拖选，拖过链接只扩展选区、不触发打开。

- `Ctrl+A` 覆盖整个模型，包含尚未渲染的虚拟化块；`Ctrl+C` 按阅读顺序拼接，块之间留空行、表格单元格之间留 tab，不会把相邻段落粘成一个词。
- 围栏代码块与正文一样注册可选择的真实布局并绘制同一份选区；它不再是只能靠 `Ctrl+A` 选中的死区。
- 超长列表/表格会被切成多个虚拟化块，每块重复绘制的表头只是呈现元素：它占一个空单元以保持单元游标同步，但不进入复制文本。
- 阅读区空白（含表格外、块之间）按下会清空选区；在视口外松开、滚动、切换文档或异步结果替换内容都会结束拖动并丢弃旧选区，不回填到新文档。

## 大内容与线程边界

| 内容 | 行为 | 证据 |
| --- | --- | --- |
| 源码接近 2 MiB | `uniform_list` 只构建可见行；约 2 万行的 fixture 中 `reader-source-row-20000` 不存在 | `a_large_source_only_draws_visible_rows` |
| Markdown 接近 2 MiB | Ely 在后台线程解析，只绘制可见块；`markdown-block-20000` 不存在 | `a_large_markdown_document_only_draws_visible_blocks` |
| 超过 2 MiB | `PreparedBody::TooLarge` 状态，不构建任何节点 | `empty_unsupported_and_too_large_draw_a_status` |

正文解析发生在 `MarkdownDocument` 自己的 `background_spawn`（Ely 的既有实现，`AT_ONCE = 128 KiB` 以内同步、以上异步），本模块没有新增 UI 线程解析。

**已定位的 Ely 行为边界：** 若把长文本直接传给 `MarkdownDocument::new(text, ..)`，其异步读取会 splice 进一个「已经按 0 项测量过」的列表，结果**一个块都不绘制**。在测试平台上以 130 KiB 起稳定复现（独立于本模块，直接用 `MarkdownDocument` 也复现）。`new(String::new(), ..)` 后再 `reset(text, cx)` 会请求在读取落地后定位到首行，列表仍锚定在 block 0，因此能正常绘制到 2 MiB。本模块因此采用后者，并在注释与开发日志里记录原因。这是上游行为观察，不是本仓库的补丁，也不改 Ely revision。

## Markdown 阅读（本地维护组件）

Markdown 阅读使用 `src/ui/reader/markdown/` 内由 Githux 单独维护的组件（来源、映射与维护规则见 [Markdown 组件边界](content-reader-markdown-patch.md)）：公开 API 仍使用官方 `ely-core` 的主题/字体/图标/代码着色，解析使用 `pulldown-cmark`。Source 仍是 reader 的只读虚拟列表。

- 文档使用真实 `gpui::ListState` 虚拟化块；只有可见块被构建。公开 `list_state()` 是真实滚动源，当前由 reader 的 3px 圆角半透明滚动条读取，hover/拖动使用 140ms 双向 `Fade`；无溢出时不构建条。
- inline code 使用主题 `mono_family`（Google Sans Code）、3.5px 左右与 1px 上下真实 padding、4px 圆角；padding 参与换行/绘制/命中的同一排版坐标，跨中文/emoji/长代码的选择复制直接读原文。
- fenced code 语言标签为真实元素并在代码块内上移；代码正文位置保留。
- fenced code 按预格式化文本排版（2026-11-29）：只有真实换行才换行，长行不再按字符硬折，宽度取真实字形宽度，代码块自身用共享横向条滚动。只有 `syntax_fenced` 认识的显式语言（如 `rust`、`bash`、`sql`）上色；无语言或未知/`text`/`plain` 等 prose 语言一律纯色，不再套用通用 C-like 着色。语言标签、字号、内边距、选区与复制字节保持不变；嵌套在引用/列表/脚注里的围栏走同一实现，不再退化为不可选择的纯文本子块。
- 代码块的横向条：每个代码块按 `DocText` 单元索引持有自己的 `ScrollHandle`，同一时刻只为指针所在（或正在拖动其 thumb）的代码块构建**一条**共享 `Bar`，避免多个条共享同一 `BarId`。入场/出场是 140ms 双向 `Fade`；owner 只在淡出结束后释放，因此在淡入首个采样仍是 0 透明度时不会丢失 hover 归属，在两块之间移动会把条直接交给新块。共享 `Bar` 只上报拖动开始，不会在平台释放时自动回调结束，所以 `MarkdownView` 在 reader 的 mouse-up/mouse-up-out、每帧 tick 与失活/换文清理中都对 owner 句柄调用 `Bars::settle`/`cancel`；否则拖动结束后 `dragging` 会永久保留，后续 hover 与其他代码块都无法再显示条。GPUI 在拖动进行中抑制 `on_hover`，因此松开时用 `on_mouse_move`/mouse-up 记录的指针位置命中**本帧已布局**的代码块 scroll viewport（与段落命中同样以 `visible_units` 过滤，虚拟化卸载后保留的旧句柄不能命中），重新推导真实 hover：空白处松开淡出，直接在另一代码块上松开则同帧移交。`restrict_scroll_to_axis` 让原生横向滚轮只作用于代码块，纵向滚轮仍滚动文档；代码块自身不再捕获纵向输入。
- 显式 `text`/`plaintext`/`plain` 以及未知语言名与未标注一致：不上色，但仍按预格式化排版与滚动。
- 表格排版与正文同源：表头行与表体共用正文的 `body` 字号（`TextSize::Base` 换算）和 `body * 1.6` 行高，在表格公共父容器上显式设置，单元格的 shaped 文本、选区、链接与换行高度都按这一尺寸测量。顶层表格、引用/列表/脚注内嵌套表格，以及长表按 `LAZY_CHILDREN` 分块后重复绘制的表头都走同一层，所以字号不随父容器或分块变化。表头仍保留 `MEDIUM` 字重与 `fg_muted` 颜色层级，单元格 padding 由共享排版策略给出（约 6px 纵 / 13px 横 @16px 正文），边框、列对齐与 `flex_1` 宽度策略不变；单元格内的 inline code 仍用代码字体，但字号与该单元格正文一致。
- 单元格图片（Markdown `![alt](url)` 与 HTML `<img>`）不再退化为 alt 文本：`ast::CellImage` 记录图片及其 alt 在 cell 文本中的字节范围，`cell_parts` 给出按阅读顺序的「文本段 / 图片」序列。`DocText` 与渲染器遍历同一份序列，每个 piece 一个单元，复制文本仍是原 cell 文本；同一 cell 内的文字、链接和图片保持先后顺序。图片按 cell 内容宽等比缩放，行高由图片的逻辑尺寸决定，落地后重测所在顶层块；非 Ready 的 cell 图片（pending/失败/拒绝/不可用/已释放）一律不占行、不显示 alt 或占位。
- 图片按注入的 provider 显示（未请求/排队/加载中/失败/拒绝/不可用/已释放全部静默，只绘制 Ready 的真实像素），HTML 规范化后走同一 `Block`/`Inline`（其中 `<img>` 同样交给图片板），链接经版本化 `ReaderAction` 回调且危险 scheme 拒绝；异步旧结果不覆盖新文档，图片完成同样只发布到当前文档代次，2 MiB 边界保持在内容层。图片成功时按解码原生尺寸绘制，不拉伸到栏宽、不叠加占位背景；`<img width="…" height="…">` 的像素提示会被保留到渲染层，仅能缩小（不超过原生尺寸），超宽图按比例缩小到可用栏宽。
- Source gutter 仍为原 0.75rem 加 6px。

## Markdown 排版与 Callout（2026-11-15）

排版策略集中在 `src/ui/reader/markdown/rhythm.rs`（`Rhythm` 与 `alert_style`），顶层块列表与嵌套容器共用同一份数值，不再各自 `py_1`/`gap_2` 叠加。数值取自 GitHub Primer 的 [markdown-body](https://raw.githubusercontent.com/primer/css/main/src/markdown/markdown-body.scss)、[headings](https://raw.githubusercontent.com/primer/css/main/src/markdown/headings.scss) 与 [lists](https://raw.githubusercontent.com/primer/css/main/src/markdown/lists.scss)，按正文 `TextSize::Base`（默认 13px）换算为倍数，因此随主题字体缩放一起变化；Noto Sans SC / Google Sans Code 与字号来源不变。

| 元素 | 值（正文 em） | 说明 |
| --- | --- | --- |
| 正文行高 | 1.6 | 保留 CJK 可读性（Primer 为 1.5） |
| 相邻块间距 | 0.85 | 两侧各 0.425，真实间距就是一个策略值，不叠加 |
| 标题上方 | 1.6 | 首块不加；`h1…h6` 字号 2 / 1.5 / 1.25 / 1 / 0.875 / 0.85，字重 600，行高 1.25 |
| `h1` / `h2` | 0.3em 下留白 + 1px 底边 | `h6` 用 `fg_muted`；嵌套容器内的标题沿用同一字号但不画底边 |
| `li + li` | 0.25 | tight 列表；loose 列表改用 0.85 的段落间距 |
| 嵌套列表 | 同一 tight 间距 | 由 marker 列自然缩进 |
| 引用 | 内缩 1，条宽 0.25，纵向 0.15 | 普通引用保持中性：`fg_muted` 文字 + 中性条，无底色 |
| `hr` | 上下各 1.5 | 1px `border` 颜色 |
| fenced code | 内边距 0.9 / 0.5 | 语言标签位置与代码字号不变；代码正文不折行，超宽时用内层共享横向条滚动 |
| Callout | 纵向 0.5、横向 1、条宽 0.25 | GitHub alert 的 padding 与 accent bar |

- **Callout 色调**：Note 蓝（`colors.info`）、Tip 绿（`colors.success`）、Important 紫（调色板 violet chart hue，调色板没有紫色语义 token）、Warning 琥珀（`colors.warning`）、Caution 红（`colors.danger`）；填充用对应 `*_subtle`（Important 用低透明度 violet）。标题色经 `readable()` 处理，保证在 light / dark / high-contrast 页面上正文对比度 ≥ 4.5:1（`rhythm` 单元测试覆盖），`h6`/普通引用等中性层级不受影响。每类带固定 Lucide 图标（info / lightbulb / message-square-warning / triangle-alert / octagon-alert）与标题行，标题行是呈现元素，不进入 `DocText`，因此不改变复制文本与选区偏移。顶层引用与引用/列表内嵌套引用走同一个 `quote_frame`。
- **tight / loose 列表**：`Block::List` 新增 `tight`。pulldown-cmark 对 tight 项不发出 `Tag::Paragraph`，解析器据此判断：列表项内出现显式段落即 loose。HTML `<li>` 列表按 tight 处理；虚拟化分块保留该标记。
- **链接指针光标**：只有真实可导航的链接文字才显示指针，段落其余部分、空白、非链接文字保持默认。`LocalLayout` 按「链接片段 × 行」记录真实字形矩形（`link_boxes`），换行链接每行一段；`Paragraph` 的 prepaint 为**每个矩形**各放一个 Normal hitbox，paint 时对每个 hitbox 声明 `set_cursor_style(PointingHand)`。样式由平台按「指针实际落在哪个 hitbox」选取，不依赖 paint 时刻的鼠标位置，所以从一个段落的链接直接移到另一个段落的链接（中间没有普通文字事件、也没有重绘）同样正确。选择拖动期间 `ParagraphView` 不注册这些 hitbox（`link_cursor = false`），活动拖动本身也会抑制逐元素光标，因此拖选从不显示指针。表格内文字链接、引用/列表内链接、锚点（`#fragment`）同样覆盖；`links::resolve` 判定为 `Refused` 的地址（如 `javascript:`）保留链接样式但没有指针、点击仍按既有安全策略拒绝。表格 cell 图片按既有行为作为链接目标，光标条件为「可导航且不在拖动中」。`MarkdownView` 仍按同样的字形矩形维护 `pointer_over_link` 供测试与诊断，但不据此决定光标。
- **保持不变**：字体族与字号来源、图片管线与显示规则、表格对齐/边框、选择与复制模型、链接安全策略；普通引用仍是中性而不是 callout。

## 用户提及（@login，2026-11-30）

GitHub 用户提及在渲染的 Markdown 中是可导航链接。实现放在同一套 inline link 机制里，不新增块、不改变 AST 形状：

- 解析文本事件时扫描 `@login`，为命中的字节范围追加一条 `links` 记录，地址为合成的 `mention:<login>`。文字本身不改写，因此排版、选区、复制、换行与既有链接完全一致（`Ctrl+A`/`Ctrl+C` 仍是作者字节）。
- `links::resolve` 把 `mention:` 解析成新增的 `LinkTarget::User { login }`，并在此处校验 GitHub 用户名文法：1–39 个 ASCII 字母数字或单个连字符，首尾不得为连字符。不合格（含空串、`scope/pkg`、`org/team`、`a--b`）整体 `Refused(Scheme)`，不会伪造用户。
- 宿主把 `User` 映射成已有 typed 导航：Issue 详情与 PR Conversation 的正文和评论走与作者链相同的 `IssueDetailAction::Author` / `ConversationAction::Author`；仓库 README 的提及走已校验的 `PageAction::OpenWorkItemAuthor`；Profile README 的提及经 `readme_link_navigation` 走同一 `Route::profile`，不再被 `ProfileActionKind::Readme(_)` 吞掉。因此目标始终是当前活动账户下的正式 Profile 路由（`Route::profile`）。当前所有内嵌 reader 的宿主都已接入；独立预览只显示链路目标。
- 图片地址解析遇到 `mention:` 与其他不支持 scheme 一样拒绝，不会为提及发起请求。

**不识别为提及**：邮箱（`user@example.com`）、行内代码（含 HTML `<code>`/`<kbd>`/`<samp>`）、围栏代码、数学、图片替代文字、URL 与 Markdown 链接目标、已经位于链接内的文字、反斜杠转义 `\@login` 与实体转义 `&#64;login`/`&commat;login`，以及标识符式片段 `@scope/pkg`、`@org/team`、`@user.com`、`@-user`、`@user-`、`@a--b`、非 ASCII 用户名字符与超过 39 字符的串。链接目标与既有链接内的文字按 GitHub 语义让外层目标优先。行内 HTML 注释/丢弃标签会把相邻文本事件粘成一段渲染文字（如 `@scope<!-- -->/pkg`）：识别到的提及会在下一段紧邻文本到达时重新核对边界，被继续的 token 退回普通文字，不把片段送成错误用户。

验证：`ui::reader::markdown::ast::tests` 覆盖识别、标点/换行边界、标题/列表/表格 cell、HTML 代码与跨事件边界反例矩阵；`ui::reader::tests::a_mention_opens_the_real_user_target_and_keeps_its_text` 用真实绘制矩形点击截图中的 `@james-elicx` 句子并核对 `LinkTarget::User` 与复制字节；`src/app/pages/reading_detail_tests.rs::mentions_in_real_issue_and_pr_pages_open_the_profile` 在正式 Shell 中对 Issue 正文、Issue 评论、PR 正文与 PR 评论各自点击绘制矩形并断言落到 `Route::UserProfile { login: "james-elicx" }`，并覆盖折叠正文展开后的点击；`src/app/pages/profile.rs::readme_mention_click_navigates_under_the_active_account` 滚动真实 Profile 页面到 README 并点击绘制矩形，断言记录到用户 Profile 路由。原生 Windows 光标外观与真实窗口观感仍由负责人验收。

验证边界：`cargo test` 的 GPUI 测试平台不暴露平台光标状态，因此自动化覆盖的是「指针落在哪个矩形」「hover 状态」「拖动时不再请求」这些决策与几何（`ui::reader::typography_tests`）；原生光标外观、真实窗口中的间距观感与 callout 颜色由负责人在 Windows 窗口验收。

## Issue 和 PR 引用

仓库 Markdown、Issue 详情和 PR Conversation 中，裸写的 `#610` 使用正文所属仓库，`owner/repo#610` 指向指定仓库。正文、评论和评审使用同一链接行为。Profile README 使用该 README 所属的仓库。引用保留原始显示和复制文本，可单击，或用 Tab 聚焦后按 Enter 或 Space 打开。显式链接仍使用作者给出的目标。代码、转义的 `#`、图片替代文字、标题标记、锚点和含十六进制字母的颜色值保留原有行为。纯数字 `#610` 按工作项编号解释。

打开时，Shell 优先使用已有详情中的已确认类型；否则在当前账户下用一次 `GET /repos/{owner}/{repo}/issues/{number}` 读取 Issue/PR 类型。类型查询只在主动打开引用时发起。重复点击合并到同一个在途查询，成功解析的类型在当前授权上下文内存中复用（遵守 `no-store`）。随后打开或激活对应的原生详情标签，详情页照常加载自己的数据。查询失败时保留原页并显示重试入口。离开原标签或切换账户会取消在途导航，过期结果直接丢弃。

## HTML 子集（2026-10-29）

README 中常见的原始 HTML 由本地 `src/ui/reader/markdown/html.rs` 规范化后交给同一套 `Block`/`Inline` 渲染，不再作为惰性文本显示。规则按 WHATWG HTML 的语法/分词章节实现，不引入 HTML 解析依赖；解析只产生节点树，URL 从不在这里解析。

- 注释（`<!-- ... -->`，含跨行、行内）与 `<!doctype>`、处理指令一律丢弃，不进入可见正文、文档模型或复制文本。
- 容器与结构：`div`/`section`/`article`/`p`/`center`/`figure` 等展开为段落；`h1`–`h6` 成为标题并进入导航索引；`ul`/`ol`/`li` 成为真实列表；`blockquote`、`hr`、`br` 分别成为引用、分隔线、换行。
- 折叠披露（`<details>` / `<summary>`，2026-11-30）：`<details>` 映射为 `Block::Details`（按先序遍历分配稳定文档内 `id`，嵌套深度上限 32 层，超深展平），默认折叠，仅在存在 HTML 布尔属性 `open` 时默认展开。支持单块 HTML 与跨空行混合 Markdown（段落、GFM 表格、链接、emoji、列表及嵌套 `<details>`，如 Codex Review Summary 评论形态）；`<summary>` 保留原有行内格式（不强制整行加粗），缺失或为空时回退为 `"Details"`；未闭合标签在容器（引用/列表项/脚注）或文档末尾自动闭合，孤立 `</details>` 忽略，孤立 `<summary>` 退化为普通段落，`<script>`/`<style>`/`<template>` 内的 `<details>` 整段丢弃且事件属性忽略。渲染器在 summary 左侧绘制折叠三角（`▸`/`▾`），点击或键盘焦点（`Tab` + `Enter`/`Space`）独立切换对应披露而不影响兄弟或嵌套状态；点击 summary 内的链接只导航不切换，拖选 summary 文本不触发切换。summary 整行仍是点击目标，但焦点指示只包裹折叠三角与标题内容（`focus_visible`，仅键盘导航时绘制 `colors.focus` 1px 圆角环，不随指针点击出现，焦点移走后消失），因此既不会再出现横贯阅读列的整行外框，也不会在长标题换行时超出列宽。`DocText` 与渲染器共用同一份展开状态，折叠正文不进入选区与复制文本；切换时在虚拟列表（`Default`/`Repository`）调用 `remeasure_items`、在自然高度（`Flow`/`FlushFlow`）经 `on_layout_changed` 通知宿主重算滚动范围。普通重绘保持展开状态，文档切换（`reset` / `ReaderView::show`）清空旧状态，不跨文档串态。
- 行内语义：`strong`/`b`、`em`/`i`、`del`/`s`、`code`/`kbd`/`samp`、`a href`、`img src` 映射为与 Markdown 相同的样式、链接和图片块（非 Ready 图片不绘制，与 Markdown 图片一致）。`<img>` 只产生 `Block::Image`，URL 仍由 `links::resolve` 与图片管线判定；`width`/`height` 属性解析为可选尺寸提示（仅正整像素，百分比/单位忽略）随图片块传递到渲染层。
- 图片呈现：纯图片段落保留为可换行的同一行组，空行分隔各组；图片成功时保留 alpha 与原生/作者请求大小，不强制 alt 图注；任何非 Ready 项先登记需求再从可见图片行移除，不为其保留 gap、占位或面板。常见 `align="center"` 容器对段落和图片行生效，随后仍按段落分为独立虚拟项，标题/选择的顶层块映射随之重建。混合文字与图片的行盒布局仍有下文限制。
- 表格：`table`/`thead`/`tbody`/`tr`/`th`/`td` 转成 `Block::Table`；首行全为 `th` 时作为表头，否则第一行提升为表头；`align` 属性或 `style="text-align:..."` 决定列对齐；单元格内的块级内容按行内文本展平。补齐空单元格前检查总预算（含表头最多 65,536 格），超宽×超长的表格回退为按行文本，避免二次内存膨胀。
- 代码：`pre`/`code` 成为围栏代码块（`class="language-x"` 取语言）；Markdown 行内代码与围栏代码中的 HTML 原样保留，因为它们是 `Code`/`CodeBlock` 事件而非 HTML 事件。
- 安全：`script`/`style`/`template`/`iframe`/`object`/`embed`/`head`/`title`/`textarea` 等整段丢弃（含开闭标签之间作为独立事件到达的正文，也含空行把块级 HTML 截断后继续出现的 Markdown 内容；丢弃元素前后的可见内容仍保留，列表/引用开闭正常平衡），事件处理属性只被忽略，绝不回写原始 HTML；实体按常见命名引用与数值引用解码，未知或畸形实体保留字面文本，`&nbsp;` 等 Unicode 空白不会被折叠成普通空格。
- 明确不支持：除上述居中子集外的 HTML/CSS 页面布局；`colspan`/`rowspan`；直接嵌入 Markdown HTML 树中的 SVG/MathML（图片响应的受限 SVG 解码另见 README 图片契约）；未闭合标签按容错规则丢弃或展开。元素树嵌套深度上限 256 层，更深的标签被展平（文本保留、额外标签丢弃），以避免小体积输入触发递归栈溢出。复杂嵌套或表格跨度会退化为内容保留的近似排版。

## 滚动条（共享核心）

main 的 PR #29 已提供 `src/ui/scroll/`：统一 3 logical px、两端圆、半透明、140ms 可反向淡出的细条，以及只读 `ScrollTarget`（`ScrollHandle` 与真实 `ListState` 适配，拖动开始/结束冻结列表测量）。Reader 直接使用这套共享实现，没有复制第二套样式或通用 scroll 子系统：

- Markdown 纵向条绑定本地 `MarkdownView::list_state()` 的真实 `ListState`（PR #29 的 `ScrollTarget for ListState` 适配）；滚轮、thumb 拖拽、范围更新、长文异步落地均作用于同一个列表。无溢出时 `Bar::render` 不构建元素，也不保留透明拦截区域。
- Source 纵/横条沿用同一 `Bars`/`Bar`/`Style`，绑定包装真实 `UniformListScrollHandle.base_handle` 的持久 `Motion<ScrollHandle>`，两轴独立、互不抢角落；Markdown 绑定自身真实 `ListState` 的持久 `Motion<ListState>`。wheel 与 Bar 共享实例，离散输入约 130ms 缓动，precise Pointer / Touch / reduced-motion 直接写真实目标，不再额外运行列表内建 wheel。
- Source 保留原生 x/y 双轴，Shift 仅在缺少原生 x 时映射 y；Markdown 文档列表仅纵向，不将水平输入变成纵向。代码块自 2026-11-29 起有内层横向 `ScrollHandle`（见 [Markdown 阅读](#markdown-阅读本地维护组件)）。
- hover 入场、快速反向和拖动移出后释放都由 `Bars`/`Fade` 处理；140ms fade 与 wheel 动画分离，拖动期间保持可见，结束后回到 hover 状态。
- wheel tick 与输入使用 owner 的同一时钟，只有动画未完成才请求帧。thumb drag、程序 offset 写入、选择按下、reset/adopt、正文替换、Esc、窗口失活/隐藏、移出布局和 dispose 均取消适当目标与 Bars；真实 ListState 的测量/drag hooks 没有替换或 `measure_all`。
- 失活/隐藏/取消只结束未完成的拖动与待激活链接，保留完成的文本选区供重新激活后复制；正文替换与显式空白取消仍清空选区。
- 集成宿主在账户上下文失效而仍保留 reader 时调用新增 `ReaderView::cancel_interactions(cx)`；既有构造、show、SourceView、PreparedContent 接口保持兼容。宿主改变正文仍走 show 或换实体，网络/账户状态不进入 reader。本轮实现与验证见 [reader-motion 日志](devlog/2026-10-28-reader-motion.md)。

## 未覆盖与待验收

- **真实 Windows 窗口**：鼠标拖选、`Ctrl+C`、Shift+滚轮横向滚动、中文 IME 组合态在源码视图中的行为、emoji 与中文字形回退、多 DPI。测试平台不经过 Windows 原生输入分发，不能替代；Markdown 的链接指针光标外观、callout 配色与 README 节奏同样只由负责人做原生视觉验收（自动化只断言矩形与 hover 决策）。
- **锚点滚动**：`#fragment` 只报告目标，不滚动到标题。
- **图片**：仓库模式不允许本地文件/data 图片，图片 URL 由既有图片管线（`links::resolve` → `ImageTarget` → 宿主 provider）判定；HTML 的 `img`/`a` 与 Markdown 共用同一安全边界，不新增读取路径。
- **Markdown 等价性**：Ely 使用 GFM + 数学扩展；本轮不声称与 github.com 逐字节等价（例如 HTML 的 CSS 布局、`colspan`/`rowspan`、脚注样式、绝对 URL 重写）。无法支持的语法按内容保留的近似排版显示，不在本模块另造。
- **表格单元格内图片**：cell 内记录 `CellImage`（见 [README 图片](reader-images.md#显示尺寸与滚动)），图片按 cell 宽度等比缩放，复制/选区仍走同一条 `DocText` 单元序列；cell 内的文本段与图片按阅读顺序各占一行，不在文字行内原位置。SVG 走同一图片管线，支持有界静态光栅化与有限 CSS 入场时间线（表格内可见的 SVG 同样通过共享的可见性上报起播）。
- **段落行内图片**：混合文字/图片段落仍将图片提取到文字后；纯图片段落保留为 `ImageRow`。两者都不是文字行内原位置。
- **接入**：仓库页面的文件选择与正文请求、data 层会话接线还没有；README 图片能力也只在独立预览中验收，正式 Shell 的 provider 接线契约见 [README 图片](reader-images.md#后续正式接线契约)。本轮的预览与 fixture 只用于验收，不冒充真实数据。


## Repository 专用正文留白配置（2026-10-28）

`ReaderView::set_markdown_layout(MarkdownLayout::Repository, cx)` 是小型宿主配置；默认 `Default` 保留原有外层px_2/py_3，Profile/Home/reader example及源码默认表现不变。repository在reader构造时设置一次，其他Markdown文件同样沿用；相同配置重复设置no-op，不重建ReaderView/MarkdownView、不reset正文/选区/滚动。`show`替换正文时保留宿主配置。source/非文本状态不应用该布局，不改行号padding/字号。

Repository模式下Markdown根无固定上下padding，真实ListState视口从标题栏下缘延伸至底部可用区域；水平由原0.5rem增加4px，每侧只加一层。原0.75rem量级上下内容inset加入真实首块/末块的布局padding，在item测量总高度内滚动；不添加假AST/文字/列表项，不改变block/selection索引。短文末尾也保留这份真实内容布局空间。

**为何不用list.py_3**：锁定GPUI的native wheel及set_offset会考虑list padding，但公开`max_offset_for_scrollbar()`忽略它；共享Motion/Bar据较小reach clamp会截掉底部inset。这一中间实现已被实际反馈否定，现改为首尾真实块测量，wheel/thumb/程序跳转共同看到包含inset的item总高度。`scroll_to_end()`临时使用item_count末尾锚点；repository模式在其反向惰性测量前不按旧reach clamp，待真实list布局后继续Motion tick。未改共享scroll或依赖缓存。

回归验证全高viewport、AST块数不变、重复layout不丢选区、上下空白点击清选、段落/列表/代码/表格末块各由wheel和同一thumb target到底，正文bounds下方仍有inset，以及source实体/gutter不变。原生长README的段落/列表/表格wheel末尾截图已实际查看；最终code在实际HWND投递native wheel及mouse drag消息后取帧，代码容器下方到语言条之间有明确留白；这是Windows消息驱动验证，实体设备thumb手感仍受前台/Access denied限制，未冒充负责人原生验收。

## 自然高度布局（Flow，2026-10-29）

`MarkdownLayout::Flow` 是同一 reader 的第三种纵向尺寸归属，用于「reader 是一个更大滚动页面里的一节」的场景（典型是 Profile README）：

| 布局 | 纵向尺寸 | 谁滚动 | 内部滚动条/滚轮 |
| --- | --- | --- | --- |
| `Default` | 有界视口 | reader 自身 | 自身（Markdown 纵条） |
| `Repository` | 全高有界视口 + 内容 inset | reader 自身 | 自身（共享 `Motion`/`Bar`） |
| `Flow` | 文档真实高度 | **宿主页面** | 无：不绘制、不捕获、不裁剪 |

`ReaderView::set_markdown_layout(MarkdownLayout::Flow, cx)` 设置后可经 `ReaderView::is_flow()` 查询；重复设置同值是 no-op，换正文的 `show` 保留该配置。`MarkdownLayout::is_flow()` 是同一判定的纯函数。

Flow 不复制第二套 Markdown 渲染：`MarkdownView::render_flow` 用与虚拟列表**相同的** `item()` 逐块构建一个纵向列，因此正文排版、行内代码、围栏代码、表格字号、图片状态、`DocText` 单元与选区坐标完全一致。差别只有尺寸：Flow 不使用 `ListState` 视口，块数不受视口/overdraw 影响，首/末块仍带与 Repository 相同量级的真实内容 padding（文末不会贴边）。

高度回报：Flow 在 prepaint 里记录真实文档高度，并在**下一帧之前**通过 `ReaderView::on_layout_changed`（`Rc<dyn Fn(&mut Window, &mut App)>`）通知宿主；同一高度不重复通知，稳定文档不会让宿主持续重排。图片落地（`remeasure_block` 在 Flow 下退化为一次重绘）、窗口 resize 折行、换文档都会改变高度并触发一次通知。宿主用它在自己的滚动容器里重新布局；reader 不持有宿主的滚动偏移。

背景：Flow 下 `ReaderView` 根与 `MarkdownView` 根不绘制 `theme.colors.surface`，因为 reader 只是宿主页面的一节，页面背景归宿主；有界 `Default`/`Repository` 布局保持原 `surface`。代码围栏、inline code 与引用的语义色不受影响。Profile README 的实际表现见 [Profile 视图](profile-view.md#2026-10-30-readme-可选缺省与无灰底)。

边界：Flow 下 `scroll_to_end`、`list_state()`、仓库 tail 测量与 inset 特例都不适用（外层滚动由宿主负责），`ReaderView::cancel_interactions`、`show`、图片代次、`set_image_provider` 语义不变。selection 的按下/拖动/清空、`Ctrl+A`/`Ctrl+C` 仍走文档模型，不依赖可见块。`flow_layout_reports_natural_height_and_has_no_inner_scroll_region`、`flow_layout_keeps_selection_and_copy_working`、`flow_layout_reports_height_changes_to_its_host` 覆盖自然高度、选择复制与高度通知；`examples/reader_images.rs` 的「Natural height (page scroll)」场景提供原生预览（README 完整展开，只有外层页面滚动）。宿主接入说明见本地交接 `reader-flow-contract.md`。
