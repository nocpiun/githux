# 2026-11-29 · 标签可辨识信息与本地 palette 打开已有条目

## 基线与复现

任务提交为 `3d1563c`；开工时远端 `main` 已到 `42ec404`（#125 统一 Issue detail / PR Conversation 阅读布局），因此先 rebase 到 `42ec404`，复用其已加载的 `ConversationView::summary()` 作为 PR 标题来源。

原实现的缺陷都在当前代码上直接读到：

- `workspace::Route::title()` 把 Issue/PR 标签拼成 `owner/repo #number`，整串交给 Ely 的 `Ellipsis`。长仓库名被截断时，后面的 `#number` 一起消失，两个同类条目只剩同样的开头。
- 标签 tooltip 只用这串 title，既没有 `owner/repo` 之外的编号语义，也没有页面已读到的标题。
- `palette::commands()` 只返回固定页面与当前仓库行。已打开的 Issue/PR 标签无法从 palette 切回；用户只能横向滚动找标签。
- palette 底部提示前有一个 2px 的 `accent` 竖条，紧跟 8px 间距，是文字提示前的额外装饰，看上去像一条多余的分隔符。

## 实现

显示契约写入 [产品约定](../product.md#外壳与导航)，索引与进度同步到 [路线图](../roadmap.md)。

- `Route::tab_label(known_title)` 返回 `TabLabel { subject, number, description }`：`subject` 是唯一会被截断的部分，`number` 单独绘制且不参与截断，`description` 是 tooltip 与无障碍名称的完整标识（类型 · 完整 `owner/repo` #编号 · 已知标题）。空白标题按缺失处理，不产生双分隔符。
- 已知标题只从已挂载的页面读取：`MountedPage::known_title()` → `IssueDetailView::known_title()` / `ConversationView::summary()`。前者要求 controller 仍 current 且读取仍 authorized，后者沿用 `summary()` 的 current + cache 授权检查，所以换账户或撤权后旧标题不会再现；这两条路径都不启动请求。
- `ui::tabs` 用共享的 `label_row` 绘制编号与仓库文本（静止标签与拖拽 ghost 同一实现）。编号与文字间新增 `TAB_LABEL_GAP`；关闭槽位、hover/active 显示规则、中键关闭、键盘焦点与拖拽排序都未改动。
- `ui::palette` 新增 `OpenTab` 与 `open:` 值编解码：`open:issue:<owner>/<repo>#<n>` 与 `open:pull-request:…`，同一编号在不同仓库或不同条目类型是不同的值。行文本为 `Issue #41 owner/repo · 标题`，编号在前，窄行也不会丢。中文 placeholder 改为覆盖三类结果。
- `Shell::open_palette_tabs()` 只遍历可见 workspace 的会话（`Sessions::Deref` 到当前账户），因此不会出现其他账户的标签。`Shell::run_command` 对 `open:` 值先在当前 workspace 里查同一 `RouteKey`，只命中才 `navigate`（走统一的打开或激活路径，只聚焦原标签），否则只关闭 palette，不会新建标签或读取目标。
- palette 底部去掉 `accent` 竖条，只保留提示文本，并给提示加 `palette-footer-hint` 选择器供几何断言。

## 验证

Windows，worktree 自身 `target/`，全部通过 `scripts/verify.mjs` 记录：

- `cargo fmt --all`（runner `e48d588e-78e2-46fa-9729-cb193e93c1f3`）。
- `cargo check --locked --all-targets`（runner `803cdc2f-7749-4026-874a-f2df7c469533`）。
- `cargo clippy --locked --all-targets -- -D warnings`（runner `bede0d13-c88e-4522-828c-8fbc1e47201d`，执行 173.743 s，构建槽无等待）。
- `cargo test --locked --bins --tests`，1702 passed / 0 failed / 9 ignored（runner `d7377243-a8d8-4315-bed3-6345711135fe`，构建槽等待 362.263 s，执行 47.232 s）。
- `cargo build --locked`（runner `8287159d-1c51-46e3-bacf-76a3cc3589d0`）。
- 聚焦回归（同一源码，先于全量测试）：`cargo test --locked --bin githux tabs_keep_the_number`（runner `1228b7d6-6ebf-403d-9a6e-fd6a93e8a415`）与 `… palette`（runner `e4d940a3-1bdf-4a17-a4c2-1e09347151ae`，18 passed）。

新增的行为断言：

- `workspace::tests::item_tabs_keep_the_number_out_of_the_truncated_repository_text`：编号独立于截断部分、空白标题不追加、同号不同仓库/不同类型仍区分、仓库标签没有编号、普通页面保持纯文本标签。
- `ui::tests::issue_and_pull_request_tabs_keep_the_number_when_the_repository_name_is_cut`：880×560 下两个相似长仓库名 + 同号 Issue/PR。断言编号盒有宽度、编号右缘不超过关闭槽、仓库文本右缘不超过编号左缘、仓库文本实际宽度小于按当前字号测得的完整宽度（`shaped_width`），且长短仓库下编号相对标签的左内缩与宽度相同。悬停后编号仍在、关闭槽仍在；点击切到该标签；拖拽时 `tab-drag-ghost-number` 存在。
- `ui::tests::the_palette_switches_to_an_open_item_without_opening_a_duplicate`：`#41 long-beta` 只命中一条，Enter 后路由变为 beta、标签总数不变、活动 `TabId` 仍为 beta 的原标签。
- `ui::tests::the_palette_does_not_offer_another_accounts_open_tabs`：切到另一 `AccountKey` 后 `#41` 无结果；直接 `run_command("open:issue:…")` 不导航、不新建标签。
- `ui::tests::the_palette_footer_has_no_stray_separator_before_its_hints`：提示相对卡片左缘的内缩小于 20px（旧实现为 16px padding + 2px 条 + 8px 间距）。
- `ui::palette::tests` 内三条离线用例：闭环编解码、拒绝畸形 `open:` 值、同号不同仓库/类型各占一行且可按编号/仓库/标题词命中。

## 未覆盖

- GPUI 测试平台不经过 Windows 原生指针/键盘分发，也没有真实的悬停 tooltip 渲染；tooltip 与无障碍名称的完整文案只由 `TabLabel::description` 的单元测试与代码路径保证，未在真实窗口逐字核对。
- 未用真实账户验证“已读标题出现后标签自动变长/tooltip 更新”的时机；该路径依赖页面读取成功，本地只有合成数据。
- 真实中文 IME 输入、触控板横向滚动与多 DPI 下的截断与编号位置仍待负责人原生验收；本轮只在测试平台断言几何。
- 未做远程搜索、未新增持久化索引，palette 仍只覆盖当前账户已打开的 Issue/PR 与仓库行。
