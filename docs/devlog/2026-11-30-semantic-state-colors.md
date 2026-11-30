# 2026-11-30：Issue / PR 状态颜色与 Settings 当前账户

## 根因及修复

基线 `0d17630` 的仓库 Issues → Closed 行把 `Closed + COMPLETED` 映射为 `CircleCheck`。行对 Ely `Icon::color` 显式传入 `state_ink` 的结果，旧映射给 Completed 和 Merged 的值都是 `accent`。Geek Neutral 的该值是 `#f3f1f0`，解释了反馈里的白色轮廓。Ely 锁定版本 `30c66fe` 把 tint 应用到 `svg().data(name.svg()).text_color(color)`。GPUI 0.3.10 的 `Svg::paint` 把样式色传给 `Window::paint_svg`，后者用 SVG 的 alpha mask 和这个颜色生成 `MonochromeSprite`，并应用元素不透明度。SVG 路径的源色不决定最终颜色。

[`work_item_visuals`](../../src/ui/work_item_visuals.rs) 给列表、详情状态徽章、Feed 合并贡献、工作区标签及其拖拽预览、命令面板提供同一套 glyph 和 tint。工作区从当前授权仍有效的详情摘要读取，命令面板在绘制时重新取得状态。通知、侧栏和分类入口使用原有中性类别图标。数据来源与旧快照边界见[状态来源表](../global-work-items.md#状态来源与中性回退)。现有列表激活、筛选、加载和缓存由各页面继续管理。

Settings Saved accounts 将 `✓ Current` 的文字 run 设为 `success`。这一标记依旧由活动账户身份决定。核验结果、Switch、Revalidate 和 Replace PAT 各自保持原有判断。时间线任务复用现有 `state_ink` 接口，其事件来源和节点由独立任务维护。仓库分页的 fixture 改动与本任务的 Closed 示例行在同一文件的不同区段。

## 验证入口

复用仓库和 Settings 原生离线预览，均安装 Geek Neutral 和 Ely light。仓库预览的 Issues → Closed 提供已完成 `#41` 和未计划 `#42`，Pull requests 的 Open 提供普通 `#12`、草稿 `#11`，Closed 提供合并 `#9`、未合并 `#8` 和关闭的原草稿 `#7`。Settings 的 Normal 和 Restored 场景提供相同的活动/非活动账户与不同的凭据核验状态。预览工具条可现场切换主题。fixture 只使用合成身份和本地临时凭据存储。

按 shipped palette 的 sRGB 计算，列表 glyph 在 `surface`、`hover`、`active` 上的最低对比度为深色 4.55:1、浅色 4.24:1。详情状态文字对 10% tint 合成底的最低对比度为深色 5.09:1、浅色 4.57:1。Current 在正式 `surface` 上的对比度是深色 6.41:1、浅色 5.22:1，在窗口 `bg` 上是深色 6.92:1、浅色 5.01:1。

## Windows 原生像素

验证 runner `562b680a` 构建两个真实 Ely 预览（运行 37.7 秒，构建槽等待 28 分 57 秒）。在 150% DPI 用窗口定向 Win32 点击切换真实列表和主题，使用 DPI-aware `PrintWindow` 取已稳定的客户端帧。裁切每一行标题左侧的 glyph，核对形状与着色，并独立取标题右侧 `✓`、`Current` 的像素。列表与 Saved accounts 的帧背景分别为深色 `#202020` 和浅色 `#ffffff`。

| 实际 glyph | Geek Neutral 深色 | Ely 浅色 |
| --- | --- | --- |
| Open Issue / Open PR `#12` | `#3fb950` | `#267b4c` |
| Completed Issue `#41` / Merged PR `#9` | `#c8a4fa` | `#6a5b91` |
| Not planned Issue `#42` / Draft PR `#11` | `#b8b8b8` | `#605d5a` |
| Closed PR `#8` / 已关闭的原草稿 `#7` | `#ff6b6b` | `#ba3e38` |
| Settings `Current` 文字 | `#3fb950` | `#267b4c` |
| Settings `✓` 最接近目标色的抗锯齿像素 | `#3fb94f` | `#267b50` |

Completed 行取到 40 个紫色核心像素，Merged 行取到 37 个。Normal（已核验）和 Restored（未核验）场景的 Current 色相同，非当前行原标记区域全部为背景。Restored 深色中切换账户后，Current 随所选身份移动，两个核验文字区域逐像素相同。截图只留在本地任务目录，窗口已关闭。原生取帧覆盖真实仓库列表和 Settings 组件的离线 fixture。Home、全局列表、详情、通知和工作区另按数据来源及共享绘制链路核对，未对这些页面单独取原生帧。正式集成窗口及真实账户由负责人在 main 上验收。

## 自动检查与组合

- `cargo fmt --all` 通过（runner `7a2e366f`），`git diff --check` 通过。
- `cargo test --locked --bin githux -- work_item settings:: repository::issues repository::pulls feed_pull_request_icon palette` 通过 107 项（runner `f5a03174`，运行 80.6 秒，构建槽等待 8 分 12 秒）。覆盖状态、颜色对比度、Settings、仓库分页、Feed 点击及工作区命令面板。
- 本地原生帧取自派发基线 `0d17630`。编号分页 #135 合入 `f662277` 后，Git 三方合并树确认分页 fixture 与 Closed 示例共存，实际新基线的编译与测试由 PR CI 核验。
