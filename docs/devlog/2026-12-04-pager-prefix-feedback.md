# 编号页脚的缓存前缀加载反馈

- 日期：2026-12-04（Asia/Shanghai）；任务 ID：`pager-prefix-feedback`；执行者：基层 Agent；状态：实现完成，待审查与真实窗口验收。
- 基线：`main@8c8e8e3`；分支 `fix/pager-prefix-feedback`。PR 链接见 GitHub 记录。

## 改动与决定

- 触发条件：已授权的缓存仓库 Issues 前缀先画出时，在线验证首屏的请求仍在途。`src/ui/repository/issues/view.rs` 把“缓存前缀还有未读页位置”并入 `partial`，共享编号页脚因此把前缀覆盖写成 `Partial results`，与页头的紧凑加载图标同时出现。
- 结果行为：页脚的覆盖提示改为只在读取停止后显示（`partial && !busy`）；在途时页头 `compact_status::loading` 是唯一进度反馈。已画行、当前页与翻页能力不变：缓存前缀仍在 `busy && historical` 状态下保留 `can_seek`，页脚继续隐藏并发翻页按钮但不禁用后续导航。读取失败停在前缀时仍显示 `Cached` 与 Retry，覆盖提示保留为已停止读取的完成信息；真实上限（`Issues::partial`，例如旧 REST 回放或游标异常）同样继续显示。
- 取舍：只在页脚消费处收紧覆盖语义，没有改 `PagerOptions.busy` 的交互含义，也没有新增控件或模型字段。页脚状态行补了 `pager-status` 调试选择器，仅用于回归断言。
- 设计依据：[UI 设计规范 §9.2 页码分页护栏、§11 异步加载](../ui-design.md#92-分页行为与设计要求) 与 [L037](../../LESSONS.md#l037加载反馈跟随用户当前看到的请求)；仓库 Issues 行为同步在[仓库浏览](../repository-browser.md#仓库-issues)。规则本身未改，只是把已公布的约束落到该页脚。

## 验证

- 回归放在 `src/ui/repository/issues/tests.rs` 的 `repository_issue_cache_paints_while_refresh_is_in_flight_and_survives_failure`：先让合成首屏真实结束以取得第 2 页游标，再重发首屏请求并用持住的磁盘/网络通道注入带该游标的缓存前缀。持住期间断言行仍显示、`compact-loading-Loading issues…` 存在、`pager-status` 不存在；释放超时失败后断言 `Cached`/Retry 与覆盖提示作为已停止读取的事实保留；Retry 成功后覆盖提示随在线结果收起。
- 基线复现：仅保留选择器与测试、撤回渲染改动后运行该用例，在“正在读取不得把前缀覆盖写成 partial results”处失败（run `9a48ca97-4d52-4160-a27a-f49e7c9e6175`，测试本身 0.45 秒；排队共享构建槽约 5 分钟）。
- 修复后同一用例通过（run `7d7d1757-54c1-4228-9e07-78c4324a874f`，1 项通过、0 失败，测试本身 0.82 秒）。
- GPUI 测试使用合成传输与测试窗口；真实 Windows 原生窗口视觉仍由负责人在集成的 main 上验收。

## 后续

- 邻页预取（#195）与自适应编号页脚（#197）仍各自持有 `src/ui/work_list_pager.rs` 与 Issues 渲染的重构；本改动只保留在页脚覆盖提示的消费行，合并时按对方的控件变更协调，不重复实现预取或响应式菜单。
- 共享页脚的其它调用方（仓库 Pull requests、全局 Issues/PR、Files changed）仍按各自任务处理；仓库 Pull requests 的 `partial` 也含缓存前缀语义，若后续观察同类进度文案，另开任务统一。
