# 标题栏全局搜索

点击标题栏搜索入口或按 `Ctrl+K` 打开。每次打开先显示 **Local**，即时匹配页面、当前账户的侧栏仓库和已打开的 Issue/PR 标签。已打开的 Issue/PR 可按编号、仓库名或已读标题匹配，并复用原标签。已登录时，可以在 Local 输入完整的 `owner/repo` 直接打开或复用仓库标签，包括侧栏之外的仓库。仓库页按既有访问检查和缓存策略读取。

点击类别，或用 `Alt+1` 至 `Alt+7` 按从左到右的顺序切换。方向键移动高亮，`Enter` 执行，`Esc` 关闭并返回标题栏搜索入口。输入法组合期间方向键、`Enter` 与 `Esc` 交给输入法。

| 类别 | 数据与目的地 |
| --- | --- |
| Repositories | `/search/repositories`，在应用内打开或复用仓库标签 |
| Users & orgs | `/search/users` 的公开索引。用户在应用内打开本人或他人 Profile，组织打开 GitHub 组织主页 |
| Issues | `/search/issues` 与 `is:issue`，在应用内打开或复用对应仓库和编号的 Issue |
| Pull requests | `/search/issues` 与 `is:pull-request`，在应用内打开或复用对应仓库和编号的 PR |
| Code | `/search/code`，打开 GitHub 上结果文件的确切提交版本。仓库页的文件浏览按分支选择，结果需要保持索引的提交与路径 |
| Commits | `/search/commits`，打开 GitHub 上对应仓库的提交详情 |

浏览器目的地以 `GitHub ↗` 标记。应用内标签按现有路由身份复用。代码搜索遵守 GitHub 默认分支、文件大小及关键词限制，提交搜索覆盖默认分支。搜索支持各端点的 GitHub 查询限定词与默认 best-match 排序。

GitHub 类别需要当前登录会话，其余类别的请求使用当前账户凭据，公开用户与组织索引使用匿名请求。应用只在选中的 GitHub 类别中发送非空查询，输入停顿约 450 ms 后加载首批 20 条。滚到末行或结果未填满视口时自动追加，最高 1,000 条。追加保留输入焦点、当前高亮和滚动位置。查询、类别、账户或授权变化使相关旧响应失效，关闭浮层取消其读取。搜索结果只保存在打开的浮层内，离线时 Local 路径仍可使用。

成功空结果、GitHub 部分结果、权限/SSO、限流、查询无效及网络失败各有反馈。下一页遇到网络或服务临时失败时保留已显示的结果，自动续读暂停。可点击 **Retry GitHub search**，也可用 Tab 聚焦后按 Enter 重试该页。重试返回输入框焦点，方向键继续选择搜索结果。GitHub 拒绝访问时清除该查询的旧结果。收到限流后，浮层内按 GitHub 搜索桶限制后续请求，界面提示等待时长。GitHub 的可见性过滤仍可能省略无权访问的资源。

[GitHub REST 搜索接口与限制](https://docs.github.com/en/rest/search/search) · [正式页面接入](shell-page-integration.md)
