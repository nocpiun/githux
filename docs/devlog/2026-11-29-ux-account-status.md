# 账户验证状态与 Add account 表单（ux-account-status）

2026-11-29 · `ux-account-status` · 初始基线 `3f8cd4e`（main，含 #124），最终集成基线 `d7e8f2e`（main，含 #127/#128/#129）。目标：Settings › Accounts 的状态文案与语气诚实，并清理 Add account 表单的间距、重复分隔、帮助链接对齐与禁用提交可读性。状态：实现完成，本地 GPUI 测试通过，待 PR 审查/CI 与集成 `main` 验收。

## 基线与复现（改动前行为）

- `src/ui/settings/accounts.rs::authorization` 把 `PendingVerification` 映射为 warning 色文案 `Verification pending · Revalidate to check`。恢复账户在重新验证前恒为该状态，因此重启后每一行都带着“需要处理”的警告色，而实际访问可能完全正常。自动仓库读取即使成功也不会把状态推进为 `Verified`（见 [账户目录](../account-persistence.md)），于是行上的警告与真实可用性互相矛盾。
- 每个账户行有 `border_b_1`，表单有 `pt_5().border_t_1`：表单展开时列表末尾线与表单顶线同时存在，形成两条分隔（间距 24px 的 content gap 之外再叠 20px 内边距）。
- 表单是 `flex_col`，Ely `Button` 的根节点带 `justify_center` 且会被列布局拉伸，因此 `About Classic PAT and permissions` 与 `Create a Classic PAT on GitHub` 两个链接文字被水平居中而不是左对齐。
- 提交用 `.primary().disabled(busy || !has_value)`；Ely 的 disabled 会把整个控件压到 45% 不透明度。primary 的 `accent`/`on_accent` 组合在该不透明度下与自身填充的对比度约 1.6:1（浅色 accent `#181613` + `#fcfaf7`，产品深色 accent `#f3f1f0` + `#252525`，两者都按 45% 与页面 surface 合成后比较），因此空字段时的主按钮文字不可读。忙碌时标签 `Verifying…` 同样被压暗。

## 改动

- 状态映射改为 `(&'static str, StatusTone)`，新增 `tone_color`：`Verified` → success `Verified in this session`；`PendingVerification` → info/muted `Not verified in this session`（重启后的普通状态，不是可操作问题，保留每行的显式 Revalidate）；缺失/不可读/过期/拒绝/网络/超时等可操作状态继续 warning 并保留 `Replace PAT` / `Revalidate` 指引。自动仓库读取（含缓存/无关读取）仍不改变状态，未新增任何隐私检查或每次绘制时的凭据读取。
- 表单与列表之间只保留一条规则：行分隔改为只在账户之间绘制的 `settings-account-rule-{id}` 1px 元素，表单不再叠加 `border_t`，展开时新增唯一一条 `settings-form-rule`；收起时没有尾随线。
- 间距收紧：内容区 `gap_5`，标题与说明 `gap_2`，列表与表单/状态 `gap_4`，行 `py_2p5`+`gap_1p5`，表单 `gap_2p5`，字段组 `gap_1p5`。表单标题、字段标签与帮助文字左对齐，两个链接各自包在内容宽度行里，不再被拉伸居中。
- 提交控件按状态呈现：可提交 → Ely primary；验证中 → `Button::loading(true)`（同宽 spinner、全对比、忽略按压）；空字段 → 本地不可用控件（`sunken` 背景、`border` 边框、全不透明 `fg_muted`、`role=Button` + aria 名称/原因、非 Tab stop、`cursor_not_allowed`）。空 token 仍由 `SettingsBinding::submit` 与控制器拒绝，不发出网络请求。
- `SettingsBinding` 增加 `help_focus` 稳定焦点句柄，帮助链接 Tab 可达，Enter/Space 与点击等效。

## 验证

Windows 定向测试 `node scripts/verify.mjs -- cargo test --locked --example settings settings::` 通过 21 项（runner `18d93c65-2220-4250-a1ff-550a0b03e550`，构建槽等待 58.7 s，执行 74.7 s）。覆盖：

- 恢复账户（`Scenario::Pending`）在自动仓库读取成功、`repositories` 为 `Ready` 后仍全部是 `PendingVerification`，行状态可见，且没有把信息型恢复消息当成告警显示。
- 过期/拒绝账户与已验证账户按账户保留 warning/success tone。
- 表单展开时列表与表单之间只有一条规则，账户之间的行规则不变；帮助链接左边缘等于内容左边缘且宽度明显小于内容宽度；点击披露后 `Create a Classic PAT on GitHub` 同样左对齐并打开 `PAT_HELP`。
- 帮助链接可获得焦点并由 Enter 激活（GPUI 键盘 click 合成）。
- 空字段提交显示字段错误且请求数为 0；输入 token 后切换为可提交主按钮。忙碌时提交变为 loading 控件、输入框禁用，第二次 Enter 不产生新请求。
- 窄宿主（648×720）内表单、token 字段、帮助链接和不可用提交不超出根宽度；输入 token 后主提交仍在表单内。
- 不可用提交文字与 primary 提交文字在 Ely 浅色与产品 Geek Neutral 深色 palette 下均 ≥ 4.5:1（复用 `ui::work_item_visuals::wcag_contrast_ratio`）。

`cargo check --locked --all-targets`（runner `c3342073-573e-4e69-b8b3-3f35571aae60`）通过；格式由 `cargo fmt --all` 应用（runner `1bc0ab48-29ef-4925-9e3f-9bfbf561f19f`）。

## 回归修复（全量检查暴露）

- Windows `cargo test --locked --bins --tests` 在 `ui::repository::pulls::pull_offline_tests::a_second_page_pull_request_is_reachable_after_reopening_offline` 失败：点击 Retry 后先 `settle` 到 `page.pulls.busy()`，而该标志由点击同步设置，独立 transport worker 记录新 URL 发生在之后，随后的“retry 发出新读取”断言会抢跑。修复只在该测试内：保持 page-one 网关仍然 held，把 settle 条件改为同时满足 `busy` 与“相对重试前基线新增了 page=1 请求”，原有旧行仍可见、Cached/Retry 隐藏、重试请求、替换发布等断言不变。定点回归 `2c193609-02dd-4e1d-83b0-e10edbdcd48e` 通过，随后全量 `c23ceffb-1fce-452e-8703-6de13e2efe08` 通过（1723 passed / 9 ignored）。
- 集成 `main` 时 `wcag_contrast_ratio` 已从 `ui::work_item_chips` 移到 `ui::work_item_visuals`，测试随之改用新路径；对比度断言本身不变。

## 未覆盖与边界

- 状态语义没有改数据层：仓库读取成功仍不提升为 `Verified`，这是有意的（缓存/无关读取不是 `GET /user` 证据），本任务只修 UI 语气与文案。
- GPUI 测试平台不是 Windows 原生绘制/DPE/IME 证据；原生预览与负责人验收在集成 `main` 上进行。无真实 PAT、无真实账户写入、未改系统主题或网络。
- 未在真实 Windows 原生窗口验证 45% 合成对比度；对比度结论来自 palette 取值与 WCAG 公式，测试只约束我们自绘的不可用控件与 primary 的正常状态。
