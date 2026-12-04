# 页码列表邻页预取

PR #195 在 `8c8e8e3` 上以 `52dda73` 为参考重建。预取调度与访问过的页分开。列表每次执行一个后台请求，最多暂存六个已完成回复。选中有匹配地址的在途页时，同一请求变为前台读取，当前行保留至目标页返回。普通后台失败结束当前窗口。每个列表继续使用已有的身份、访问、链接和缓存检查。

| 路线 | 合成请求验证 |
| --- | --- |
| 全局 Issues、全局 Pull Requests | 首页 `1, 2, 3, 4`，中间页 `10, 8, 9, 11, 12`，末页 `34, 33, 32, 31`。检查复用、Search 限额、筛选切换和 `no-store`。 |
| 仓库 Issues | 从 `endCursor` 顺读，尾页用 `startCursor` 反读。显式远跳从已验证的游标串行读取，保留当前行并可被新目标取消。回归覆盖游标方向、总数变化和已缓存的反向地址。 |
| 仓库 Pull requests | REST 使用原查询参数、Last 或连续 Next。检查后台失败、筛选变化、显式重试和同代次离线回放。 |

Files changed 的邻页适配、测试和文档已移交为独立任务，完整实现保存在 `5d70992`。

在线专用的仓库 Issues 预取如果已收到完整 HTTP 401，会将凭据拒绝交给已有授权检查，即使工作结果随后为取消。按该凭据代次保留的行和预取回复在回到列表或打开 Issue 前失效。用户可从首屏重试。

账户、筛选、仓库或 PR 变化废弃旧预取。离开列表取消在途预取。缓存授权策略与账户、详情、命令面板的独立工作见 [PR #195](https://github.com/nocpiun/githux/pull/195)；分页契约见[仓库浏览](../repository-browser.md#邻页预取)。

在同一 Pull requests 集合内打开已预取页时，仍位于预取窗口的请求可完成。明确访问过的页的离线索引写入纳入原有退出等待。新的 Search 范围更新邻页缓冲，首屏重读保留已访问页的行和滚动位置。其他页暂时失败后，重新进入列表可恢复已过期的当前页。仓库 Issues 会在缓存计数不符时尝试同代次的已验证备用游标。[分页审查](https://github.com/nocpiun/githux/pull/195#issuecomment-7413441967)

Search 首屏重读继续沿用仍可达的已访问页 Next。仓库 Pull requests 复用预取行时，使用前台已确认的 Last 和页码范围。失败的首屏刷新在重入标签时继续保留相应 Retry。[后续审查](https://github.com/nocpiun/githux/pull/195#issuecomment-7415492813)

Search 首屏重读按完整总数、每页条数和已验证链接重算可达范围。缩小时隐藏越界页及续链，保留访问过的行和滚动位置，增长后可复用续链。仓库 Pull requests 在实际读取发出时记录顺序，提升在途请求或复用暂存回复沿用原顺序。新 Last 与可信末页约束页码。若 Next 超出旧 Last，则撤销旧范围；若旧末页返回空页，则保留其他页各自已验证的 Next。[分页复核](https://github.com/nocpiun/githux/pull/195#issuecomment-7416994471) · [堆叠 PR 复核](https://github.com/nocpiun/githux/pull/208#issuecomment-7417158586)

Pull requests 的 Next 只能撤销与其矛盾的旧末页，兼容的 Last 仍按原读取顺序采纳。Search 用接受的 Last 同时更新页码和已访问页选择器的范围，保留越界页的行供范围恢复后复用。[后续复核](https://github.com/nocpiun/githux/pull/195#issuecomment-7417964917)
