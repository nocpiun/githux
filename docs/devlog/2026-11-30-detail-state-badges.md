# 2026-11-30：详情状态徽章实心化、语义紫色加深与 PR 元信息去重

## 根因

基线 `72724a9`（合入 main 前同步到 `6a34ffb`）里，Issue/PR 详情徽章用 `state_ink` 的 10% 不透明度作底、32% 作边框，深色 Geek Neutral 下看起来像一圈淡紫描边加浅底。行列表的 Completed/Merged glyph 取 `chart[4]`（装饰性图表紫）与 25% `fg` 的合成色；深色下该值约为 `#c9a5fb`（实测 200/164/250），明显发白。PR 固定头部又把已删除源分支重复写成 **Branch deleted** 药丸，并在同一行再显示一次评论总数，而 Conversation tab 已经有权威计数。

## 修改

- 语义紫色改为 `work_item_visuals` 内的独立状态 token：深色 `#ab7df8`、浅色 `#8250df`，不再与 `chart[4]`/`accent` 混合；行列表、时间线、Feed 与详情徽章图标都经同一个 `state_ink`。
- 详情状态徽章改为 GitHub 式实心语义底，背景与 1px 边框同色且不透明、图标与文字为白色：深色 Open `#238636`、Completed/Merged `#8957e5`、Closed `#da3633`、Draft/Not planned `#6e7781`，浅色 Open `#1a7f37`、Merged `#8250df`、Closed `#cf222e`、中性 `#6e7781`。`Unknown` 兜底同样使用相同的边框/背景，但取主题中性 hover 面，文字保持 `fg_muted`，与已知的 Draft/Not planned 中性底区分。
- PR 固定头部只保留真实 base/head locator：已删除源分支继续显示其 head 仓库与分支，不再出现 **Branch deleted** 药丸；无法解析的源分支保留独立的 **Source branch unavailable** 提示。评论总数只留在 Conversation tab 的计数与无障碍名称中，summary row 不再重复语音气泡计数。
- 新增 `state_chip_palette` 的渲染期断言：在真实渲染帧中核对徽章背景 quad 与边框 quad 都使用同一实心颜色（深/浅两个主题），并锁定更深紫色 token 与白色内容的 WCAG 对比度。

## 验证

- `cargo fmt --all` 通过。
- `cargo test --locked --bin githux -- work_item_visuals issue_and_pr_share_column_alignment_pinned_tabs_and_routes` 通过（run `1a3b58d9`，含 6 项状态单元测试与真实页面渲染断言）。合入 #143 后再次运行 `work_item_visuals issue_and_pr_share_column_alignment_pinned_tabs_and_routes single_event_timeline_attaches_rail_to_extended_divider_and_empty_omits_rail` 通过（run `3dfd6c62`），最终基线 `3ad156c` 上同样通过（run `7fccda8b`）。
- `cargo clippy --locked --all-targets -- -D warnings` 通过（run `22b43943`）。
- 单元测试按 shipped palette 计算：白色内容在实心底上 ≥ 4.5:1；语义紫色 glyph 在 `surface`/`hover`/`active` 上深色 ≥ 4.22:1、浅色 ≥ 4.09:1；Unknown 中性文字在 hover 底上深色 7.04:1、浅色 5.75:1。
- 紫色前后对比：旧深色行 glyph 合成值约为 `#c9a5fb`（200/164/250），新值 `#ab7df8`（171/125/248），亮度由 0.465 降到 0.301。此数值来自 shipped palette 的 sRGB 计算；原生 Win32 像素取帧边界见下。

## Windows 原生帧证据

复用现有离线预览 `cargo build --locked --example issue_detail`（取帧时的基线为 `d9ecc33`；最终基线 `3ad156c` 只改 PR diff 上下文，未触及状态徽章、`work_item_visuals` 或 PR 固定头部路径，因此帧与几何仍然适用，新基线上的编译与测试另行通过）：默认路由为 Issue #42（Open），`--pr` 为已合并 PR #5（Merged）。窗口标题 `Githux — Issue Detail Preview`，150% DPI（client 1800×1200 物理像素）。用 DPI-aware `PrintWindow` 取稳定客户端帧，点击侧栏底栏第一个按钮（theme-toggle）切到浅色后再次取帧；帧只留在本地任务目录，不上传。

| 实测对象 | 深色帧 | 浅色帧 |
| --- | --- | --- |
| PR #5 Merged 徽章填充 | `#8957e5`，2530 px，bbox 432,154–541,184 | `#8250df`，2530 px，同 bbox |
| Merged 徽章边缘像素 / 内部像素 | 均为 `#8957e5` | 均为 `#8250df` |
| Issue #42 Open 徽章填充 | `#238636`，2186 px，bbox 432,154–525,184 | `#1a7f37`，同 bbox |
| Open 徽章边缘像素 / 内部像素 | 均为 `#238636` | 均为 `#1a7f37` |
| 徽章内近白内容像素（文字+图标） | Merged 195 px / Open 104 px | Merged 361 px / Open 272 px |
| 实际绘制的 Merged glyph（同一 `state_ink` 路径） | `#ab7df8`，37 px，bbox 655,95–668,108 | `#8250df`，同 bbox |
| 旧淡紫 `#c9a5fb` | 0 px | 0 px |

徽章边缘与内部像素相同，说明 1px 边框与背景确实同色；近白像素存在，说明白字/白图标已经绘制。实际绘制的 Merged glyph 与新的深色语义紫完全一致，旧 `#c9a5fb` 在同一帧里不再出现，对应负责人测得的 200/164/250。行列表、Feed 与详情图标共用 `state_ink`，本帧取的是真实工作区 tab 同路径 glyph；仓库行和 Feed 的最终整体观感仍由负责人在 main 上验收。无 fixture 会渲染真正的 `Unknown` 状态徽章，其兜底颜色由单元测试覆盖。
