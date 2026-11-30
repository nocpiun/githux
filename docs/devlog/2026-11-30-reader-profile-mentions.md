# Markdown 用户提及打开 Githux Profile

- 日期：2026-11-30，任务 `reader-profile-mentions`，执行者基层 Agent；PR #152（milestone First Release #1）。
- 目标与状态：实现中（已 rebase 到 `6c9ce98`，含 Markdown 折叠）。已提交 inline 识别、解析目标、Issue/PR 正文与评论的真实导航和回归矩阵；本地全量检查通过，等 CI 与审查。

## 改动与决定

- `@login` 的识别放在 Markdown inline 文本扫描（`markdown/ast.rs` 的 `Building::push_run`/`note_mentions`），命中后写入与作者链接相同的 `Inline::links` 字节范围，地址为合成的 `mention:<login>`。文字不改写，因此段落排版、选区、复制、换行与指针/hitbox 全部沿用既有链接路径，AST 形状不变，不与 block 解析/嵌套的并行改动冲突。
- `links::resolve` 新增 `LinkTarget::User { login }`，并在此处集中校验 GitHub 用户名文法（1–39 个 ASCII 字母数字或单个连字符，首尾非连字符）。空串、`scope/pkg`、`org/team`、`a--b` 等一律 `Refused(Scheme)`，避免把 scoped package 或 team 片段变成臆造用户。
- 宿主映射沿用既有 typed 导航：Issue 详情与 PR Conversation 的正文和评论发 `Author { context, login }`（与作者链同一路径，仍受 `repos.is_current`/`summary` 门禁），仓库 README 的提及发已校验的 `PageAction::OpenWorkItemAuthor`。目标统一经 `Route::profile(login, active_account)` 落在当前活动账户的真实 Profile。
- 反例边界：邮箱、行内代码、围栏代码、数学、图片替代文本、URL 与 Markdown 链接目标、已位于链接内的文字、`\@login`（backslash escape 被 pulldown-cmark 消费，靠 range 起点前的反斜杠奇偶判定）、`&#64;`/`&commat;` 实体、`@user.com`、非 ASCII 用户名字符与超过 39 字符的串。`mention:` 作为图片地址同样按不支持 scheme 拒绝。
- 测试可观测性：`MarkdownView::link_boxes`（test-only）暴露本帧真实绘制的链接矩形，经 `ReaderView::link_boxes` 与 Issue/PR 页的 `body_link_boxes`/`comment_link_boxes` 提供给正式 Shell 测试，避免用猜的坐标点击。
- 与折叠（main `6c9ce98`，PR #149）的集成：折叠正文仍是普通 `Block` 列表，折叠渲染器也用同一 `paragraph_unit`/`DocText`，因此提及无需另写路径；`<details>` 的 HTML 文本本身不扫描（与既有 HTML 纯文本边界一致）。rebase 冲突只在测试辅助方法（`comment_first_block_bounds` 与新增 `link_boxes` 并存）、`document.rs` 的 disclosure 方法与 `link_boxes` 并存、以及 `reading_detail_tests` 的尾部测试，双方行为均保留，摘要图片与数学单元回归由 main 的 disclosure 用例继续覆盖并通过。

## 验证

- `cargo test --locked --bin githux ui::reader::markdown::ast::tests`：19 项通过（识别、标点/边界、标题/列表/表格 cell 与反例矩阵）。runner `e4239cd9` 首轮暴露反斜杠转义仍被识别为提及，修正后 `1d4d826b` 的探针确认 `\@a`、`&#64;a`、`&commat;a`、`a\@b` 均不产生 mention，而 `<span>@a</span>`、`**@a**` 正常识别。
- `ui::reader::tests::a_mention_opens_the_real_user_target_and_keeps_its_text`：点击截图语句 `@james-elicx` 的真实绘制矩形，得到 `LinkTarget::User { login: "james-elicx" }`，`Ctrl+A` 复制仍是作者原文。
- `src/app/pages/reading_detail_tests.rs::mentions_in_real_issue_and_pr_pages_open_the_profile`：正式 Shell 中分别点击 Issue 正文、Issue 评论、PR 正文、PR 评论的绘制矩形，均落到 `Route::UserProfile { login: "james-elicx" }`。
- `examples/issue_detail.rs` 的 #42 fixture 增加同句提及与三个反例，供原生窗口验收。
- rebase 到 `6c9ce98` 后在 head 上重跑：`cargo test --locked --bins --tests` 1785 项通过（runner `7185895e`）；`cargo clippy --locked --all-targets -- -D warnings` 通过（runner `39bb0eb4`）；`ui::reader::markdown::` 111 项通过，包含 `a_mention_inside_a_disclosure_opens_after_expanding` 与全部 disclosure 用例（runner `97b8e15b`）。
- 折叠正文验收：`disclosure_tests::a_mention_inside_a_disclosure_opens_after_expanding` 断言折叠时该提及没有 hitbox，点击 summary 展开后出现 1 个绘制矩形并解析为 `LinkTarget::User`；正式 Shell 的 `mentions_in_real_issue_and_pr_pages_open_the_profile` 在 Issue #42 的 `<details>` 上做同样的收起/展开/点击，并落到 `Route::UserProfile`。
- 原生窗口：构建 `issue_detail` example（runner `a74d8b22`），以 Win32 `PrintWindow` 取真实窗口帧（1600×1150）。Issue #42 正文中 `@james-elicx` 呈链接色，同一句里的 `@acme/widgets`（团队片段）保持普通文字；反例与说明同段可见。截图仅本地 `.agents/output/`，未提交。原生鼠标命中与光标外观未单独注入验证，路由/命中由 Shell 测试覆盖，边界按 L002 记。`issue_detail` example 的 body fixture 只加了提及/反例；折叠正文的提及放在测试 fixture 中验证。
- 审查修复轮（已 rebase 到 `276531f`）：
  - P2 Profile README 死链：`ProfileActionKind::Readme(_)` 以前直接丢弃 `LinkTarget::User`。抽出 `readme_link_navigation` 映射 External/Repository/User，User 经同一 `Route::profile` 在当前活动账户下打开；仓库/Profile/Issue/PR 四个 reader 宿主均已接入。新增 `readme_mention_click_navigates_under_the_active_account`：真实 Profile 页面滚到 README，点击唯一绘制矩形，断言导航记录出现用户 Profile 路由；另有纯映射单测保留 External/Repository/Anchor 行为。
  - P2 行内 HTML 代码：文本事件位于已打开的 `HtmlKind::Style(Code)`（`<code>`/`<kbd>`/`<samp>`）时不再识别提及，`<code>@alice</code>` 保持字面量。
  - P2 跨事件边界：`<!-- -->` 会把相邻文本事件粘成同一渲染 token；新增 `revalidate_mentions_at_end`，下一段紧邻文本继续 token（字母/数字/`_`/`-`/`@`/`/`/`\` 或域名式 `.x`）时撤销先前的提及链接。`@scope<!-- -->/pkg` 与 `@fake<!-- -->user` 退回普通文字，`@james-elicx<!-- --> when free` 仍保持提及。
  - P1 文档：主题文档与开发日志已在上一轮提交补齐，本轮继续更新。
- 待核验：CI 与 Codex 审查按 PR 最新提交；`pending`/`blocked` 标签状态以 GitHub 为准。

## 后续

- 需要负责人原生窗口确认光标形状与点击手感（自动化只断言矩形与最终路由）。
- 若后端将来返回真实用户存在性校验，需要另行讨论；当前只做语法校验，不额外请求 GitHub 以免为渲染引入网络依赖。
