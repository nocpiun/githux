# 迟延页面导航不抢走新选中的标签

- 日期：2026-12-05；任务：`deferred-page-navigation`；PR 链接发布后补。
- 状态：实现完成，待审查。

## 改动与决定

触发条件是 [PR #195 审查](https://github.com/nocpiun/githux/pull/195#issuecomment-7421431840)指出的同一生产路径：`Shell::page_navigation_sink` 在挂载页面时捕获来源标签，随后用 `window.defer` 派发 `PageNavigation::Open`，但派发时无条件调用 `Shell::navigate`。用户在点击与迟延回调之间选中另一个标签时，旧页面（可能尚未 suspend）的 Open 会抢走新标签的导航。main `1de7e3a` 已存在该 sink，只是没有 #195 的分页行。

修复在 sink 的 Open 分支、真正调用 `navigate` 之前比较捕获的 `source_tab` 与当时的 `workspace.active_id()`；不一致就丢弃这次迟延 Open。这与同一 sink 内 `WorkReference` 已有的 `tab != active_id` 检查、`CanonicalProfile` 的 `workspace.session(tab)` 校验一致。当前活动标签发出的 Open、打开新标签、复用已打开标签、`External` 与后台 `CanonicalProfile` 的语义均不变；没有新增事件路由或 prefetch。契约写入[正式页面接入](../shell-page-integration.md#导航)。

## 验证

真实 Shell/GPUI 回归 `ui::tests::a_stale_deferred_open_keeps_the_newly_selected_tab`（`src/ui/tests.rs`）：

1. 打开 sidebar 仓库行得到仓库标签，在该标签仍是活动标签时捕获原始 Shell sink；
2. 从该 sink 迟延 `Open` 第二个仓库，再把活动标签切回 Home，让迟延回调在切换之后派发；
3. 断言活动标签与标签顺序/数量保持切换后的状态，没有新增标签；
4. 同一入口从真正活动的 Home 发出 Open，断言打开目标标签；
5. 再切回 Home 后从活动 sink 对同一目标发 Open，断言复用已有标签而不是新建。

基线先复现：`cargo test --locked --bins -- a_stale_deferred_open_keeps_the_newly_selected_tab` 在未加守卫时失败（`left: TabId(2)`、`right: TabId(0)`），记录 `9f880e98-227e-4bf2-a68c-4a33d8e2c901`。加守卫后同一筛选通过，记录 `b0a3f0a7-503f-4e2b-af50-a18d69b61d63`。最终检查：`cargo fmt --all` 记录 `a5c629cd-9297-40b3-a6f4-0845c94d2b02`，`cargo clippy --locked --all-targets -- -D warnings` 记录 `f5611e00-1729-4b51-9114-01a9240532f5`，`cargo build --locked` 记录 `130f7ea8-abba-4435-baf7-0d3481e56db6`，`cargo test --locked --bins --tests` 记录 `f9d5f015-77c1-4d4b-88cc-ae0c33a87f06`（1940 passed、9 ignored）。未覆盖真实 Windows 原生窗口输入分发，与既有 UI 验证边界一致。

## 后续

没有待裁决事项；#195 保留自己的凭据/发送顺序修复，本 PR 不重叠其改动。
