# 2026-12-02 · Windows 阅读体验集成验收

## 正式应用的复查路径

| 从哪里开始 | 操作与可见结果 |
| --- | --- |
| 左侧仓库列表 | 核对每组标题的左边距和括号计数，展开与收起同一组后计数保持一致。[#183](https://github.com/nocpiun/githux/pull/183) |
| 仓库 Code 页 | 分别打开有依赖者的仓库与空仓库。检查 Commits 悬停、许可证简写、网站和话题间距、头像层叠及省略数量，确认空卡片收起后相邻栏目接续。 |
| 仓库 Issues | 在有 Issue Type 的仓库和未配置类型的仓库间切换。检查 Feature、Bug 与无类型行，再切换 Open、Active、Closed 并与 PR 列表对照。 |
| 工作区右栏与 Files changed | 点击仓库名打开仓库，点击箭头展开。用键盘移动焦点，比较无子项与有子项的行。分别拖动两侧面板和 diff 区分隔条，在浅色主题检查主面板四角。[#182](https://github.com/nocpiun/githux/pull/182) |
| Settings → Accounts | 点 Add account，在弹窗内用 Tab 切换焦点，再用 Escape 退出。核对返回焦点、列表位置和重新打开后的输入状态。[#180](https://github.com/nocpiun/githux/pull/180) |
| 已合并的 PR | 在 Conversation 中找到合并事件。由这次合并自动产生的关闭只占一行。有过独立关闭和重开的 PR 保留原有历程。[时间线修复 #173](https://github.com/nocpiun/githux/pull/173) |
| 混排代码 | 在源码、Markdown 行内与围栏代码以及 Files changed 的路径、hunk 和 diff 行中查看中英文混排，比较标点、选区与换行位置。[#181](https://github.com/nocpiun/githux/pull/181) |

## 已合入的阅读修复

- 侧栏各组在自己的标题旁显示去重后的仓库数。固定或取消固定会立即更新相应组，收起侧栏隐藏标题，重新展开后计数一致。Windows 用例还测量了标签与原 16px 左边距的对齐。[#183](https://github.com/nocpiun/githux/pull/183) · [侧栏分组验证](2026-12-02-sidebar-group-headings.md)
- 仓库摘要使用 GitHub 返回的 SPDX 标识。Used by 的头像分别打开各自项目，可核实总数时扣除已显示的依赖仓库。无法确认精确总数时，溢出数按已读列表计算。已确认为空的摘要组连同间距一起收起。这条规则已加入 L014。[#177](https://github.com/nocpiun/githux/pull/177) · [仓库摘要验证](2026-12-02-repo-overview-cards.md)
- 仓库 Issues 从 GitHub 的 `issueType` 读取名称和颜色，未设置类型的 Issue 省略徽标。Open、Active、Closed 使用与 PR 列表相同的分段控件。已核对 `rolldown/rolldown` 的公开响应与 Windows 示例窗口。[#175](https://github.com/nocpiun/githux/pull/175) · [类型与筛选验证](2026-12-02-issue-types-and-filters.md)
- PR Conversation 按合并提交和事件顺序识别同次合并触发的关闭。回归覆盖分属两页的记录、延迟产生的隐式关闭、手动关闭和重开，以及离线回放。[#173](https://github.com/nocpiun/githux/pull/173) · [时间线验证](2026-12-02-timeline-implicit-close.md)
- 源码、Markdown 代码、PR 差异和提交标题的混排按字形选择字体。Windows DirectWrite 用例核对中文命中应用随附的 Noto Sans SC 衍生字体，拉丁字符继续命中 Google Sans Code。[#181](https://github.com/nocpiun/githux/pull/181) · [字形验证](2026-12-02-code-font-cjk.md)

- Settings 中添加账户和替换 PAT 均打开应用级弹窗。验收包括 Escape 取消、关闭后焦点返回、重新打开时清理旧输入，以及保存后的账户列表。[#180](https://github.com/nocpiun/githux/pull/180) · [模态交互测试](2026-12-02-settings-account-modal.md)

## 集成验证

#182 合并前，工作分支的审查与 CI 均已通过，但等待器记录的测试基线是 `f35f7f3`，合并时 main 已到 `7b6147d`。原执行者在等待器返回 `base_changed` 后提前合并。协调者随后在实际合并提交 `68f2e55` 上运行了面板四角、左右侧栏、Files changed、Windows 字形和 Issue 编辑的组合回归，90 项全部通过。

同一提交的 GitHub Code check 暴露出 Home/Feed 测试丢失放行通知、Issue 测试过早读取状态的问题。后继 Releases 集成提交 `6b384cd` 的 Code check 和四平台编译均通过。[首次失败](https://github.com/nocpiun/githux/actions/runs/46802490505) · [后继集成 CI](https://github.com/nocpiun/githux/actions/runs/46803897702)

侧栏和 Settings 分支还复现了 Profile 测试在挂载后才断网、意外预热缓存的竞态。#184 调整了这三个场景的同步条件，Windows 上三个模块的 77 项测试全部通过，已合入 `main@4a97966`。[测试修复 #184](https://github.com/nocpiun/githux/pull/184) · [复现与验证](2026-12-02-reading-fixture-synchronization.md)

## 发布版本

从仓库摘要或 Releases 标签进入列表，加载第二页，打开版本说明并返回原位置。附件显示名称与大小，点击后才发起外部打开。公开 `cli/cli` 的真实响应验证了首屏和第 11 页的后续地址。Windows 示例走通了第二页详情、返回和附件动作。[#178](https://github.com/nocpiun/githux/pull/178) · [验证记录](2026-12-02-release-browser.md)

## 用户仓库列表

从 Profile 打开 Repositories，加载下一页，按名称筛选，打开一条仓库再返回。Windows 示例确认筛选结果与滚动位置保留，119 项 Profile 用例通过。公开端点验证覆盖数字用户 ID 的第二页，私有及撤权场景使用合成凭据。[#179](https://github.com/nocpiun/githux/pull/179) · [验证记录](2026-12-02-profile-repository-list.md)

## 试用范围

先走通阅读。发表普通评论、创建 Issue 排在试用后。Windows 真实账户验收由负责人在集成后的 `main` 上进行。[范围决定 #176](https://github.com/nocpiun/githux/pull/176) · [试用清单](../roadmap.md#windows-日常试用issuepr-阅读清单)

Packages 暂缓。组织的 REST 包列表返回 403，GraphQL 包名称也需要 `read:packages`。重启这项工作时需要核对真实包与不同仓库的归属及版本分页。[核验记录 #174](https://github.com/nocpiun/githux/pull/174)

## Windows 集成结果

在实际产品提交 `d0f1ec5` 上，Windows 通过 `cargo test --locked --bins --tests` 的 1,894 项测试，9 项按原测试配置忽略。正常入口 `cargo build --locked --bin githux` 编译成功。复查可在 `D:\githux` 运行 `cargo run --locked --bin githux`。真实账户与最终外观验收由负责人执行。[集成提交的 GitHub CI](https://github.com/nocpiun/githux/actions/runs/46811564102)
