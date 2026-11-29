# Notifications 鼠标与键盘交互（ux-notification-interaction）

- 2026-11-29，任务 `ux-notification-interaction`，开发基线 `42ec404`；交付前已 rebase 到当时最新 `main` `3f8cd4e`（#124 pagination）。PR 与最终审查记录在 GitHub，本文件只保留实现与本地证据。
- 状态：实现与本地检查完成，待 PR 审查。范围仅 Notifications 行交互、未读呈现和不可用 Save 的呈现，不改远端通知写入语义或离线策略。

## 现象与保留行为

- 标题是 `flex_1` 链接，pointer、下划线、tooltip 与点击覆盖标题行剩余空白；长标题被 truncate 后 tooltip 只写 `Open …`，没有完整标题。
- 列表焦点下 Enter 总是打开仓库，即使 domain 已识别出可靠的 Issue/PR；标题文字点击才打开详情。
- 未读圆点用 `accent`，底色用 `info_subtle`：深色主题圆点接近白色，浅色接近黑色，二者与蓝色行底色不属于同一信号色系。
- Save for later 没有公开 API，却长期渲染为禁用按钮和 `(unavailable)` tooltip。
- 保留：服务端顺序、跨页去重、离线投影、账户/仓库门禁、Done 与 Unsubscribe 的写语义、所有旧回归与正式 Shell 路由。

## 改动

- 标题伸缩移到非交互 slot；文字本身按 intrinsic/受限宽度排版，保留原生 truncate。可靠且宿主支持的 Issue/PR 文字是 link，点击只发 `SubjectNavigation`；其他标题保持普通文本，但 tooltip 始终给完整标题，已验证目标额外带 `issue #N` / `pull request #N`。不可识别或未声明支持的标题文字显式 `stop_propagation`，避免被新增的行点击误当成仓库点击。
- 行背景（标题行剩余空白、元数据空白等）和列表 Enter 走同一 `open_primary`：已验证且支持的 Issue/PR，否则该行已知仓库。标题 link、仓库 link 与动作列各自停止传播；动作列即使按钮禁用/进行中也有自己的 hit area，不回落成行导航。
- 未读圆点改为 semantic `info`，与 `info_subtle` 行底色同色系。用 dark `geek_neutral` 与 Ely light 分别测对比度。
- Save for later 在没有公开 API 期间不再渲染；不伪造成功、不本地收藏、不点击零请求的假入口。未来有正式接口时再接入真实动作。
- 契约与测试索引更新到 [Notifications](../notifications.md#行排版与读状态2026-11-01-负责人反馈后)。示例预览继续使用真实组件，条目按钮数量随实现变为两个。

## 回归

- `title_hit_area_and_tooltip_cover_the_text_only`：宽/窄下长标题在 slot 边缘截断、tooltip 只在文字上出现；短标题文字不占半行，文字右侧空白点击走行 primary target，文字点击仍只发一个 subject。
- `row_background_and_enter_open_the_verified_primary_target`：Enter 依次打开 Issue #123、PR #77；不可靠类型不猜详情而回落仓库；空白点击与文字点击不重复；仓库 link 与 Done 独立；禁用 Done 不触发导航。
- `title_tooltip_keeps_the_full_title_and_only_a_verified_number`：完整标题保留，只有已验证目标追加编号。
- `only_verified_subject_targets_navigate_and_stale_account_events_are_ignored`：不可靠标题文字保持 inert，旧账户直接调用仍不导航。
- `the_repository_link_covers_the_name_and_not_the_row_blank_space`：仓库 tooltip 只在名字上；空白仍是行级一次导航；名字自身独立导航。
- `done_and_unsubscribe_stay_inside_the_row_and_do_not_navigate`：宽/窄几何、Save 不渲染、禁用按钮不穿透。
- `unread_feedback_is_legible_in_dark_and_light_palettes`：两套 palette 的圆点/行底对比度 >= 3:1，未读行对 surface 有可测差异，hover/selected 仍保留未读区分。

## 验证

全部 Cargo 命令经 `node scripts/verify.mjs`：

- `cargo fmt --all`：`523f039c` 成功（此前同类格式运行 `410c6f0a`、`7b168c00`、`36d56960`、`70afb6ed`、`5eb4b621`）。
- `cargo test --locked --bin githux notifications::tests -- --test-threads=1`：`95f273ab` 成功，62 passed；覆盖新增 UI 回归。
- `cargo test --locked --bin githux notifications_ -- --test-threads=1`：`179e38a2` 成功，9 passed；含正式 Shell 通知 Issue/PR 路由、仓库链接、Done，以及离线投影/重开/撤权用例。
- `cargo clippy --locked --all-targets -- -D warnings`：`836df0fb` 成功；同时覆盖 example target。
- `cargo test --locked --bins --tests`：`94221660` 成功，1699 passed / 0 failed / 9 ignored。
- `cargo build --locked`：`b311c619` 成功。
- `cargo build --locked --example notifications`：`e9e88067` 成功。

rebase 到 `3f8cd4e` 后按新基线重新检查，源码与 rebase 前相同：`cargo fmt --all -- --check` `eb30949f`、`cargo clippy --locked --all-targets -- -D warnings` `b6dc6ad2`、`cargo test --locked --bins --tests` `e1777921`（1706 passed / 0 failed / 9 ignored）、`cargo build --locked` `1716310d` 均成功。

原生 Ely 预览用合成账户和 fixture 启动 960×740 窗口，并通过 `PrintWindow` 取暗色画面：选中/未读行呈深蓝底与蓝点，长标题在行内截断，未出现横向撑宽；另一次临时把预览模式设为 Light 构建后取图，确认浅色下未读行是 pale blue、圆点保持蓝色可辨，随后已还原 example，不留在提交中。两次截图取自 rebase 前但源码相同的 worktree。原生截图只验证画面状态；标题 hover/tooltip 的命中范围由 GPUI 延迟 tooltip 回归验证，没有把 `PrintWindow` 当作 tooltip 层验证。

未使用真实账户、真实未读收件箱或任何远端写操作复现；fixture 为合成账户和确定性响应。未覆盖 Windows 原生输入分发、真实 IME、真实 PAT、窄窗口原生 resize 与触控板滚动手感；这些仍是人工/后续验收边界，不说成已完成。

## 后续

- 最终 PR 最新 head 的 CI/Codex 结果在交付后补充；未完成原生命中、真实账户与窄窗口原生 resize 验收不说成已验收。
