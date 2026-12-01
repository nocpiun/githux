# Markdown 工作项引用

- 复现：PR 评审正文中类似 `#610说的…` 的引用显示为普通文本。当前工作树的既有解析器只识别 `@login` 自动链接。
- 实现：阅读器保留引用文字、选区和复制模型，通过 `LinkTarget::WorkReference` 把仓库和编号交给 Shell。链接的指针、键盘焦点和辅助技术节点使用同一排版几何。仓库文件、Profile README、Issue 正文及评论、PR 正文及活动共用解析路径。
- 数据契约：核对 GitHub 公开 REST 响应。`rust-lang/rust#100001` 的结果包含 `number` 与 `repository_url`，`nocpiun/githux#1` 的结果还包含 `pull_request`。Shell 在激活时使用已确认类型或查询一次，成功的类型按授权上下文保存在有限内存缓存中。失败可重试，切换账户取消在途导航。
- 验证：Windows `cargo test --locked --bin githux -- work_reference mention`（`CARGO_PROFILE_TEST_DEBUG=line-tables-only`，验证记录 `6958a70d`）通过 15 项，槽位等待 1258 秒，命令运行 82 秒。解析器覆盖中文紧邻引用、跨仓库、无仓库上下文、显式链接、锚点、标题、代码、转义和十六进制值。GPUI 测试覆盖键盘激活、从评审链接点击、原生详情路由、标签复用、失败重试与切换账户。`cargo fmt --all -- --check` 通过（`ce21e813`）。Windows 原生观感由负责人在 main 验收。
