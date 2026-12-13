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
- `node scripts/verify.mjs -- cargo clippy --locked --all-targets -- -D warnings` 通过，run `3c773bac-ed90-4fa1-b22a-93f7a25c3ad5`。
- `node scripts/verify.mjs -- cargo test --locked --bins --tests` 通过，run `cad97c94-8042-45db-a272-f87d6a226c9d`。
- `git diff --check` 通过。
- GPUI 测试平台验证尚未执行。真实 Windows 窄窗视觉验收仍需在 main 组合后完成。

## 范围

本次只修改子页面 header、返回控件及其直接调用处。提交历史的数据、列表、分页和缓存逻辑未改动，Release 列表行与正文读取未改动。
