# 2026-12-01 · right-panel-exterior

任务 `right-panel-exterior`，分支 `fix/right-panel-exterior`，派发基线 `a1ea0d9`（#156）。提交前同步 `main@ff7175f`（#158），该基线更新只包含共享文档，应用源码和构建输入相同。

## 基线与实现

- 基线中点击应用标签栏的右栏开关，在 1280px 窗口仅压缩正文，应用标签栏和 island 外框仍占原宽；在 880×560 且左栏展开时，右栏覆盖正文。基线已有的 GPUI 用例 `wide_pushes_narrow_880px_overlays_and_resize_width_persists_independently_of_left_sidebar` 验证了这两条路径。
- `Shell` 将右栏放到 island 的同级行，保留 island 的尾端间距和顶部工具栏里的既有开关。右栏从窗口右缘向左占用空间并同步缩小整个 island，开合和拖动共用当前宽度。窄窗优先将右栏收至 180px，island 使用剩余空间。关闭完成后树及 sash 离开布局和命中树。
- 右栏左侧 sash 随面板移动，拖动以固定的窗口右缘计算宽度。活动标记贴窗口右缘，原有仓库分组、Issue/PR 子项、活动会话、滚动与焦点继续由同一工作区驱动。正式布局契约见[右侧栏说明](../right-sidebar.md)。
- 测试在真实 `Shell` 的 1280px／880px、左右两栏的开合组合中量取绘制边界，并通过指针拖动及动画中途反向检查布局连续性。仓库 Code 回归使用共享离线仓库 fixture，量取实际 `field-root` 和页头末端操作的右边缘，覆盖右栏两态及 PR #142 的页内尾端留白。

## 验证记录

- Windows 共享 runner：`cargo fmt --all`（`0f241672`，执行 43.8 秒）；`cargo test --locked --bin githux -- right_sidebar repository::tests::header_tests --nocapture`（`71cc7070`，16 项通过，等待构建槽 455.3 秒，执行 85.2 秒）。初次运行 `786da31e` 暴露三处测试预期需要更新：开关随 island 位移、左栏实际收起宽度、正式页头以 Fork 为末端操作。修正测试后通过。
- `production_shell_right_sidebar_keeps_the_code_selector_at_the_header_inset` 通过。该用例在 1280px 和 880px 宽度、右栏开启及关闭时，验证 Code 实际分支选择按钮与页头 Fork 操作右缘对齐，并保留 20px 尾端留白。
- 原生 Windows 离线 Shell 预览另行记录。负责人在集成后的 `main` 做最终视觉验收。
