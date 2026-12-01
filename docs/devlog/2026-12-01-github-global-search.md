# 标题栏 GitHub 全局搜索

日期：2026-12-01 · 任务 `github-global-search`

基线 `a1ea0d9` 的标题栏和 `Ctrl+K` 只匹配当前工作区命令和侧栏仓库。最小复现是打开 palette，输入侧栏以外的仓库名，结果没有可打开的目标。新实现保留即时 Local 命令与已打开标签，加入 `owner/repo` 直接打开路径和单选的六个 GitHub 类别。仓库、用户、Issue 和 PR 通过标准 workspace 路由打开，组织、源文件的确切提交版本与提交详情使用 GitHub 浏览器目的地。交互和限制记录在[全局搜索](../global-search.md)。

## API 核对

核对 GitHub 的 REST 搜索文档，使用应用当前的请求格式对公开数据做只读探针：`search/repositories` 返回 `full_name`，`search/issues` 的 PR 条目由 `pull_request` 标记并携带 `repository_url` 和编号，匿名 `search/users` 的组织返回 `type: Organization`，`search/commits` 返回提交 `sha` 与仓库 `full_name`。对 `jquery/jquery` 的已认证代码搜索返回 `path` 和 `html_url` 中的精确提交 SHA，外层 `sha` 为 blob 身份。当前分支式文件浏览器不接收该提交地址，因此使用经过校验的 GitHub 文件目的地。三个公开样本的组织主页、固定提交文件与提交详情均返回 HTTP 200。 [GitHub REST 搜索](https://docs.github.com/en/rest/search/search)

## 验证

新增离线 REST 适配器回归覆盖各类型请求、匿名公开用户查询、分页上限、部分和空结果、权限/限流/HTTP 失败与固定来源的浏览器地址。GPUI Shell 回归驱动查询与类别快捷键、分页、在途结果淘汰、账户隔离、侧栏外仓库与直接输入复用、Issue/PR/Profile 与浏览器路由。

Windows 格式化已通过。首轮 Windows 定向测试 `235b53c1` 排队 37 分 39 秒，执行 4 分 27 秒后报告 palette 的状态区和类别栏缺少可访问性节点所需的元素 ID。修复增加这两个 ID，随后格式检查 `6349f00d` 通过。CI 接着报告状态分支触发 `clippy::question_mark`，该分支现在直接取得类别或返回。原生窗口的视觉验收由负责人在集成 `main` 上完成。
