# Issue retirement stale-context

- 日期、任务 ID、执行者；PR 待创建，任务 `issue-retirement-stale-context`。
- 目标与状态：实现中。修正 Issue identity `no-store` 在账户或仓库授权已过期时错误报告退休。

## 改动与决定

`src/data/issue_detail.rs` 的 identity `no-store` 分支在账户上下文或已观察的仓库授权代次失效时返回 `StaleContext`，并保持 `retired=false`。只有通过这些门禁后才调用 `discard_reading`，因此取消发生在有效 identity `no-store` 之后仍保留原有清理和真实退休结果。

新增两个确定性 fixture，分别在清理暂停期间替换账户凭据和撤销仓库授权，断言 stale context 不携带退休信号。现有 `identity_no_store_clears_the_reading_after_the_reader_leaves` 继续覆盖有效 no-store + 取消，断言退休并清除快照。`IssueRequest::execute_online` 已将当前显示代次附加到实际退休信号，未改变该路径。

#205 的 status-mutation claim 未触发生产改动。`drain_inbox` 在 `apply_replies` 后无条件调用 `revalidate_retired_reading`，状态 mutation 成功和失败分支都由同一 drain 继续处理，恢复时也会检查。当前证据支持保留现有实现。

## 验证

- `node scripts/verify.mjs -- cargo fmt --all` and `node scripts/verify.mjs -- cargo fmt --all -- --check` passed.
- An initial filename-based Cargo filter exited successfully but ran zero tests because the binary test path is `data::issue_detail::tests`; `-- --list` then confirmed 17 tests.
- `node scripts/verify.mjs -- cargo test --locked --bin githux data::issue_detail::tests::` passed all 17 issue-detail tests, including the three identity `no-store` cases and adjacent denial, cancellation, generation, and authorization fixtures.

## 后续

完成最终聚焦检查后提交、push、创建 English Conventional Commit PR，关联 First Release milestone #1，并在任务状态中记录 URL、head、验证和审查结果。
