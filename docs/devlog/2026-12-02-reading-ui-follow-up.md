# Windows 阅读界面复查

从 Home 左侧仓库栏打开仓库，或点头像打开 Profile。以下路径供负责人在同一版 Windows 应用上复查。

| 入口 | 复查操作 |
| --- | --- |
| Profile → Overview / Repositories | 用鼠标依次经过两个标签，比较仓库页的同类标签。用键盘切换，核对选中下划线与键盘焦点。缩窄 Settings 后再比较同类标签。[共享组件 #192](https://github.com/nocpiun/githux/pull/192) |
| 仓库 → Pull requests | 在 Open 和 Closed 间切换。检查状态图标与编号、作者、评论数，使用页码返回同一页。 |
| Issue / PR 详情 | 找一条活动较多的时间线，滚过第一页末尾，读下一条活动，再回看上一条。切到 Files changed，用页码定位文件。 |
| 仓库 → Releases | 打开有 Latest 的仓库，检查展开的发行说明。读另一个版本，再用 Back to Releases 返回。也检查只有预发行版本的仓库。 |
| 仓库 → Commits | 检查顶部当前分支和按日期分组的提交。缩窄窗口后仍能区分标题、作者与短 SHA；打开一条提交、复制完整 SHA，再返回原位置。 |
| Profile 仓库 / Notifications / Ctrl+K | 在仓库列表带筛选滚动，拖动通知的滚动条，在远端搜索结果中用键盘向下移动。核对追加时筛选、选中行和输入焦点。 |
| 大量附件的 Release | 在 `opanel-mc/opanel` 的 `2.2.12` 版本核对上传附件、两个源码包和就地展开。悬停长文件名，复制一条完整校验摘要，并比较不同大小文件的单位。 |

在 144 DPI 的 Windows 仓库预览中，合成数据覆盖 Latest 打开后同页展示的 Markdown 说明、返回箭头和文字的对齐，以及附件行中的名称、校验摘要、下载次数、大小和日期。OPanel 的真实样本共有 39 个上传附件。第一个文件为 61,464,560 字节，按 1024 换算后界面显示为 58.6 MB。[公开版本](https://github.com/opanel-mc/opanel/releases/tag/2.2.12)

同一套相对时间格式用于阅读记录和缓存同步时间。30 天显示为一个月，365 天显示为一年，102 天显示为三个月；刚刚、昨天等近期措辞沿用各页面原有表达。[相对时间 #188](https://github.com/nocpiun/githux/pull/188)

## 连续阅读与页码定位

仓库和全局 Issue/PR 列表、PR 的 Files changed 保留页码。Issue 和 PR 活动、通知、Profile 仓库、远端搜索、提交历史与 Releases 在各自列表末尾续读。续页失败时，读者可重试当前页。Release 的 Show all assets 只展开已经取得的附件。[时间线 #187](https://github.com/nocpiun/githux/pull/187) · [发现列表 #190](https://github.com/nocpiun/githux/pull/190) · [提交历史 #191](https://github.com/nocpiun/githux/pull/191) · [Releases #189](https://github.com/nocpiun/githux/pull/189)

Windows 的原生测试窗口用合成数据验证了只读正文获得焦点后按 End、通知内拖动滚动条，以及用键盘继续搜索时的输入焦点。提交历史的宽窄窗口核对了同日跨页分组、混排长标题、SHA 复制以及从详情返回的位置。

## 主分支验证

Windows 在干净的产品提交 [f705948](https://github.com/nocpiun/githux/commit/f7059487859663faff9508f75f6269456a17d073) 运行了 `cargo test --locked --bins --tests`，1,913 项通过、0 项失败、9 项忽略。使用 `cargo build --locked --bin githux` 构建了正式桌面应用，确认生成 `target/debug/githux.exe`，同目录有启动所需的 Windows App Runtime DLL。[主分支 CI](https://github.com/nocpiun/githux/actions/runs/46933361475)

从主仓库目录运行 `cargo run --locked --bin githux` 即可按上表验收。设计规范单独在[草稿 PR #186](https://github.com/nocpiun/githux/pull/186/files)中供负责人审阅。
