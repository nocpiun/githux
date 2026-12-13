# Commit history numbered pagination

日期：2026-12-13

本任务将仓库 Commit History 从触底追加改为共享页码分页。History 按 `LoadedPage.query.page()` 保存和查找已读页，当前页 rows 独立于缓存页集合。后续请求继续使用首屏首条 SHA 作为 anchored ref，刷新首屏发现 tip 改变时丢弃旧锚定页。

已确认 summary 的总数且 summary 首条 SHA 与 history 首页首条 SHA 一致时，页脚使用 `work_list_pager::range_pager` 显示可直达页。总数未知时保留当前页和已确认的 Next 能力。翻页失败保留当前展示页并沿用原有 retry，离线读取已缓存页仍可用。End、滚轮和触底探针不再触发追加。

验证：`cargo fmt --all`、`cargo check --locked --bin githux` 通过。新增 `sparse_history_pages_switch_by_query_page_and_restore_page_one` 覆盖稀疏页 1 → 5 → 1 的按页号查找与 rows 恢复。旧 history 套件中仍有依赖触底追加语义的历史断言待替换，不能作为本轮通过证据。
