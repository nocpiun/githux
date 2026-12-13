# Commit history day rail

- 日期：2026-12-13（Asia/Shanghai），任务 `commit-day-rail`，执行者：Pi。PR 交付状态以任务 delivery state 和 GitHub 记录为准。
- 目标与状态：实现中。为按日期分组的提交历史加入连续的 32px 节点栏和 2px 轨道，收紧正文提示，并保留列表焦点、复制、滚动和窄窗行为。

## 改动与决定

- `src/ui/repository/history/view.rs` 的日期标题和提交行各自绘制 lane 内的轨道片段，因此虚拟列表只渲染可见项时仍能在每个项目内保持轨道连续。
- 日期节点和提交节点共享 lane 的水平中心。首个日期组从标题节点开始，提交行轨道覆盖到节点中心，末行继续绘制到行末以形成合理收束。
- `commit-history-body-hint` 继续只在存在提交正文时显示并保留 tooltip，呈现改为已有 `IconName::Ellipsis` 的紧凑居中图标。
- 共享轨道实现通过 `src/ui/detail_timeline/rail.rs` 提供节点栏和轨宽常量。生产 `src/ui/mod.rs` 与 repository example 的 `repository_modules.rs` 以相同 `#[path]` 接入，history view 和详情时间线共用同一 `segment` 几何与渐变样式。
- repository example 的原有 `pub mod repository` 声明已保留。

## 验证

- `node scripts/verify.mjs -- cargo fmt --all -- --check` 通过。
- `node scripts/verify.mjs -- cargo check --locked --all-targets` 通过。
- `node scripts/verify.mjs -- cargo clippy --locked --all-targets -- -D warnings` 通过。
- `node scripts/verify.mjs -- cargo test --locked --bins --tests -- repository::history` 通过。
- `node scripts/verify.mjs -- cargo build --locked --example repository` 通过，验证独立 repository example 装配共享 rail、保留 `pub mod repository`、页头和分页器。
- GPUI 几何测试保留并通过真实正文提示断言 `commit-history-body-hint-0`，同时覆盖宽窄窗口、日期节点与提交节点中心、日期 rail 到首条 commit rail、相邻 commit rail 端点 1px 接缝、长标题截断和 SHA 控件边界。
- 在合并 `origin/main` `29d6b61` 后，协调者基于提交 `5150f57` 实测 repository 离线原生窗口。760px 深色和 480px 浅色均通过，日期与提交轨道连续，三点紧凑居中，窄窗长标题截断且 SHA 操作无重叠。
- `git diff --check` 通过。PR CI 与 Proval 审查仍需绑定首次推送后的最终提交 head。

## 后续

- 运行 `repository::history` 目标测试和最终 fmt/check/clippy/test 已完成。
- 创建 PR 时在 description 写明 Scope、Out of scope 与验收/验证，关联 First Release milestone #1。
