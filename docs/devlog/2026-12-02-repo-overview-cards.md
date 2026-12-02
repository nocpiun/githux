# 仓库概览卡片修复

任务 `repo-overview-cards` 对应负责人反馈 #2、#3、#11、#12。基线 `72e861d` 的仓库页在 Commits 上悬停时绘制整块矩形，最新标题后有短 SHA。确认无 dependents 时仍有 Used by 标题与 `No dependents` 链接，部分贡献者结果带 `Partial`。仓库预览的 `Overview long`、`Overview partial`、`Overview zero` 和 `No dependents` 场景提供同一页面入口。负责人参考图只供本机比对。

- Commits 使用标题和计数，保留鼠标、Enter、Space 与原生历史目的地。键盘焦点使用下划线。
- License 读取并回放 GitHub `spdx_id`，继续打开经过验证的实际文件。旧快照和 GitHub 未给标识时显示 `View license`。网站与 Topics 行间距为 8px，Topics 使用主题普通前景色。
- Used by 只为前五个已观察 owner 下载头像，重叠区域由上层头像接收指针，溢出链接打开 Dependents 页面。联合 fixture 的 257,910 个仓库减去五个头像实际指向的仓库，得到 `+257,905`。不可信、近似或缺少总数时回退到已观察的溢出 owner 数。确认空、未观察和读取后仍未知各有独立状态。
- Contributors 保留现有真实条目，已观察未展示的条目用 `+N` 表示。确认空的 Commits、Contributors 和 Used by 省略标题、零计数、内容与布局占位；全部顶部分组都省略时摘要条不留垂直内边距。Releases 的既有空态规则由原渲染路径执行。
- Commits 仍区分正在读取、未知、失败和保留的数据。数量未知时仍显示已读取的标题，首读失败用紧凑警示，保留的非空快照继续显示内容与来源。

## 验证

- 最新 `cargo fmt --all` 通过，runner `bcdc3e15-6a7e-4727-9d70-accfecec2b82`，执行 55.2 秒，构建槽等待 0 秒。
- `cargo test --locked --bin githux -- repository` 通过，453 项通过、2 项忽略，runner `b951a441-2d36-43c6-9534-7d6148922780`，执行 123.7 秒，构建槽等待 15.1 秒。首轮 `18bbe23a-232d-4963-a39f-3d28684c3cb7` 暴露了旧缓存回归依赖空 Contributors 仍可见，因此更新了该断言，同时保留空 Releases、Commits 左沿和缓存回放验证。
- Windows 原生联合预览 `cargo build --locked --example repository` 通过，runner `b36586dd-d658-4cb2-ab24-cdb719500d49`，执行 34.8 秒，构建槽等待 1627.1 秒。Windows 深浅主题均核对五个头像与完整的 `+257,905`。点击该数字后，预览记录的目标是当前仓库的 Dependents 地址。此前同一联合预览核对了网站与 Topics、License、头像重叠、Commits 悬停与原生历史，以及 Empty repository 与 No dependents 场景中对应分组的省略。这些画面均使用本地合成数据。

联合页测试覆盖网站与 Topics 间距、桌面和窄窗头像重叠与点击归属、外链目的地、来源不明的 License、确认零 dependents 与未知的区别，以及确认为空的摘要分组。抓取的 Rolldown 公开页面在选中 Repositories 标签显示 `257,923`，同一栏提示 “These counts are approximate and may not exactly match the dependents shown below.”；回归用同形结构覆盖提示存在或缺少两种情形，也覆盖 Packages、零、格式异常、矛盾与缺失计数。运行时复用同一次有界 HTML 读取。Commits 历史用例核对悬停绘制、标题、计数与导航，覆盖确认空时组和间距消失、恢复数据后原生历史重新可达。组件用例同时覆盖已确认空与缓存空、未知、失败、保留标题和全部顶部组为空，以及贡献者的 204、成功空和两种部分结果。缓存用例经在线与离线读取核对 SPDX 字段。另通过只读公开响应核对 Grafana 仓库的 `license.spdx_id` 为 `AGPL-3.0`，同时保留其完整 GNU 名称。
