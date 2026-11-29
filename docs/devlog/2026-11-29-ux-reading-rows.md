# 共享工作条目行与 Feed 截断

2026-11-29 · `ux-reading-rows`

- 基线 `3f8cd4e` 上，Home 标题旁的留白没有条目动作，全局列表同一位置仅选择。将已接线详情的主动作扩展到整行，沿用列表焦点和详情路由。仓库、owner 和实际作者仍通过独立文字链接投递。
- Home 和全局 Search 从原响应获取元信息。仓库 Issues 在同一个连接查询补充投影，并回放此前的简版 GraphQL 和 REST 快照。仓库 PR 以 REST 页决定行和游标，对缺少评论数的 node ID 至多发一次有界 GraphQL 查询。可选查询失败保留行，已保存响应按原授权在本地回放。
- 状态图标和标签配色与详情共享。行内最多三枚标签，剩余数量显示为 `+N`。Feed 星标描述沿用三行换行限制并在截断处绘制省略号。
- 回归覆盖整行与独立链接输入、标签上限、普通评论数的 0/未知、旧缓存兼容，以及换行后实际文本中的省略号。已读页过滤、分页和回放的确定性回归使用合成响应，未读取真实账户。Windows 原生字体测量覆盖行布局。pointer、Tab 和 Enter 由 GPUI 测试平台分发，尚未验证这些输入在实际 Windows 窗口里的分发。

## 验证

在 `bbcee96` 上通过 `cargo fmt --all`、`cargo clippy --locked --all-targets -- -D warnings` 和 `cargo test --locked --bins --tests`（1,708 通过，9 忽略）。测试同时覆盖 Home、两类全局列表、仓库 Issues 和仓库 PR 的行目标。运行均通过 `scripts/verify.mjs`。

同日通过匿名 GET 核对公开响应。Pulls 页提供 `node_id`、草稿、作者、标签颜色和合并时间字段，缺少数值评论数。Search 的草稿 PR 提供 `draft: true`、作者、标签和数值评论数。GraphQL 评论投影的结果、失败和离线回放由合成响应验证。仓库 PR 列表字段依据 [REST 列表文档](https://docs.github.com/en/rest/pulls/pulls#list-pull-requests) 和 [GraphQL PullRequest 文档](https://docs.github.com/en/graphql/reference/pulls#pullrequest)。
