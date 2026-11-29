# Windows 原生标题栏主题同步

- 2026-11-29，`ux-win-caption`。修复侧栏切换主题后 Windows 原生最小化、最大化/还原和关闭按钮沿用上一套配色的问题。

## 改动

基线 `d7e8f2e` 的 `Shell::toggle_theme` 在 `Theme::set_mode` 返回后立即读取 `Theme::colors`。锁定的 Ely `30c66fe` 同步设置模式，但要等动画的首个计时器帧才更新该字段。深色启动后切到浅色时，标题栏按钮因此收到深色值，客户端随后完成浅色淡入。再次切换同样会把切换前的帧交给原生标题栏。

Windows 标题栏入口改为接收 Ely `Theme`，从 `Theme::palette()` 读取已解析的目标背景与前景。Tall AppWindow 和 DWM 回退使用同一目标。客户端继续使用 `Theme::set_mode` 淡入。配色来源见 [主题约定](../theme.md#模式与安装)。

## 验证

`node scripts/verify.mjs -- cargo test --locked --bin githux caption` 在 Windows 上通过 10 项测试。新增用例 `caption_colors_follow_rapid_shell_toggles_before_the_first_fade_frame` 在 GPUI 测试窗口执行 Shell 的四次连续切换。客户端仍处于启动帧时，原生适配器取色已随每次切换交替返回 Ely 浅色和已安装的 Geek Neutral。用例开启 Ely 的高对比度标记，其浅色变体与默认浅色共用 `bg` 和 `fg`。完整 Windows 测试一轮为 1,715 通过、9 跳过，Home 刷新测试的异步请求次数断言失败。该测试单独重跑通过。

离线原生 Shell fixture 在 150% DPI 下以同一个 HWND 测量普通和最大化窗口，Tall 区域为 216 × 72 物理像素。最初的屏幕采样期间 fixture 未成为前台，客户端采样点始终在两套 palette 之外。这些样本只确认尺寸和窗口状态。

- **AppWindow 属性回读**。从已安装适配器持有的 `AppWindowTitleBar` 读取 18 次，含启动、最大化、两种窗口状态下各四次切换的即时值与淡入完成值。`PreferredTheme` 随切换改变。按钮前景与正常、失焦背景匹配目标 palette，18 次全部通过。hover/pressed 的前后景及失焦前景返回空引用，由 SDK 提供默认值。将同一 fixture 的取色恢复为旧 `Theme::colors` 路径后，仅启动时匹配，后续切换前景和背景滞后一轮，最大化也没有消除旧值。
- **窗口像素**。`PrintWindow` 仅捕获 fixture 的 HWND。初始和重复切换共 10 帧，均包含客户端搜索区域与三枚按钮字形。两种窗口状态下，按钮背景和客户端标题带按深色 `#191919`、浅色 `#fcfaf7` 交替。窗口化的字形核心像素为 `#757575` / `#979694`，最大化为 `#ededed` / `#181613`。探针输出全部样本后退出码为 `0xc015000f`，已独立核对依序输出的属性记录和帧，窗口退出过程未验收。实际悬停、按下、Snap、DWM 回退及系统高对比度状态本轮未运行。
