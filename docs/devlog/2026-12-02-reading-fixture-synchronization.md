# Home 与 Issue 状态测试的异步同步

2026-12-02，任务 `reading-async-fixtures`。

集成提交 `68f2e55` 的 Ubuntu 测试出现两个失败。Home 已返回线上结果，Feed 仍在等待。Issue 状态已从菜单选中 In progress，断言读到的仍是 Todo。[CI 记录](https://github.com/nocpiun/githux/actions/runs/46802490505)

- Home 和 Feed 的受控请求各持有一个放行许可。晚进入传输层的请求也能消费已发出的许可。无缓存用例在两个请求都到达传输层后检查 Loading，再放行并核对两栏的真实结果。
- Issue 详情等待可编辑的状态按钮绘制完成，随后通过真实菜单选择 In progress。等待菜单关闭且提交操作结束后，检查服务端状态、GraphQL 变量和两个缓存的失效结果。

## 验证

Windows 上的 `cargo fmt --all -- --check` 通过。以 `6b384cd` 为基线运行 `cargo test --locked --bin githux -- app::pages::home::tests ui::issue_detail::tests`，43 项通过，包含原 CI 中失败的两个用例。
