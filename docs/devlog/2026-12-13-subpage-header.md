# Subpage header

日期：2026-12-13

## 实现

- 在 `src/ui/page_layout.rs` 增加可复用的子页面 header 与返回控件。
- 返回控件接收完整可见文案，直接复用于 `Back to repository`、`Back to commits` 和 `Back to Releases`，同一文案用于 tooltip 与无障碍名称。
- 提交历史和 Release 详情保留原焦点句柄、返回回调、滚动状态及原有 debug selector。
- header 容器支持可选标题与右侧操作，提交历史继续保留计数、分支、刷新和外部链接等已有内容。

## 验证

- `node scripts/verify.mjs -- cargo fmt --all` 通过，run `b8df53cd-7a44-4987-8ff1-d5ab44df205c`。
- `node scripts/verify.mjs -- cargo check --locked` 通过，run `695a690c-5af9-4537-b330-e5fb34e8c9c1`。
- `node scripts/verify.mjs -- cargo clippy --locked --all-targets -- -D warnings` 通过，run `6b321770-b854-4170-93c0-db7641885825`。
- `node scripts/verify.mjs -- cargo test --locked --bins --tests` 通过，run `531e802e-134e-45c3-b8bb-de8ad4272155`。
- `git diff --check` 通过。
- GPUI 测试平台验证已核实通过，历史测试组 8 项、Releases 测试组 27 项通过。真实 Windows 窄窗视觉验收待 main 组合后直接统一验收。

## 范围

本次只修改子页面 header、返回控件及其直接调用处。提交历史的数据、列表、分页和缓存逻辑未改动，Release 列表行与正文读取未改动。
