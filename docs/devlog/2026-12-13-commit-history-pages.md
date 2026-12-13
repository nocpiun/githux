# Commit history numbered pagination

日期：2026-12-13

本任务将仓库 Commit History 从触底追加改为共享页码分页。History 按 `LoadedPage.query.page()` 保存和查找已读页，当前页 rows 独立于缓存页集合。后续请求继续使用首屏首条 SHA 作为 anchored ref，刷新首屏发现 tip 改变时丢弃旧锚定页。

已确认 summary 的总数且 summary 首条 SHA 与 history 首页首条 SHA 一致时，页脚使用 `work_list_pager::range_pager` 显示可直达页。总数未知时保留当前页和已确认的 Next 能力。翻页失败保留当前展示页并沿用原有 retry，离线读取已缓存页仍可用。End、滚轮和触底探针不再触发追加。

打开当前页的提交详情会取消尚未完成的跨页跳转，避免稍后到达的响应把详情顶掉。新页和当前页分别按天分组，保留 #221 的时间线和紧凑正文提示。

## 验证

- 在 #221 合入后的基线上运行 `cargo test --locked --bin githux -- repository::history commit_history`，16 项通过。覆盖稀疏页 1 → 5 → 1、分支最新提交改变、翻页取消、滚轮与 End、离线重试、跨页同日分组和返回定位。
- `cargo build --locked --example repository` 通过。实看 Windows 离线示例的 760px 深色窗口，33 条提交显示两页，底部页码居中，时间线、共享返回按钮及短 SHA 操作可见。没有使用真实账户联网验收。
