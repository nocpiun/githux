# 仓库导航与阅读批次集成

2026-12-01，任务 `discovery-roadmap-closeout`，执行者为主维护 Agent。

[路线图](../roadmap.md#搜索仓库历史与阅读更新)记录了合入 `main@ca13a7b` 的导航、仓库发现和 Issue/PR 阅读改动，并列出对应功能 PR。Windows 实机观感与真实账户的日常操作由负责人在同一版本上验收。

- 分支按钮的右边缘在 880px 和 1280px 窗口下对齐仓库页头，覆盖右栏展开和收起。[外置右栏](https://github.com/nocpiun/githux/pull/159)
- 仓库头像丢失可用 30 个侧栏所有者和 100 个贡献者复现。共享的 128 项已解码头像缓存会淘汰侧栏头像，而已请求标记会阻止重新加载。修复为当前账户与侧栏保留已加载的头像。[仓库分组与头像](https://github.com/nocpiun/githux/pull/163)
- Commits 卡的数量按当前 ref 查询，历史页使用相同的 ref。Used by 取自公开下游仓库及其所有者头像。负责人在宽窄窗口核对首卡、标签与网站的分行，以及下游仓库链接。[提交历史](https://github.com/nocpiun/githux/pull/164) · [仓库元信息](https://github.com/nocpiun/githux/pull/168)
- Windows 模拟账户阅读基线在与该合并提交相同的 Git tree 上完成。正式 Shell 的回归在 `822d555` 上通过 40 项，另有一项需单独运行。仓库元数据分支还覆盖桌面与窄窗下 Commits 首卡、网站、Topics 和下游头像共存的场景。
- 接下来可并行推进 Releases 阅读与用户仓库列表。Packages 先验证仓库关联与读取权限。首轮 Windows 试用还需确定 Settings、通知、New 和写操作的必需范围。[后续里程碑](../roadmap.md#下一批发布物与仓库发现)
