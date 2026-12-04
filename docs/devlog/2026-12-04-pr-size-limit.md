# PR 新增与删除各限 5,000 行

2026-12-04，任务 `pr-size-limit`。GitHub 的 `PR / Check` 对整个 PR 的新增、删除行数分别设定 5,000 行上限。两项都恰好为 5,000 时通过，任一项达到 5,001 时失败。规则与例外处理见[共享工作流](../agent-workflow.md#pr-标签与规模门槛)。

验证使用 `node --test .github/scripts/pr-policy.test.mjs`，直接执行工作流中的检查脚本，覆盖独立边界、实时计数、无效元数据和标签。
