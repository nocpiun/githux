# Readable relative dates for old timestamps

- 2026-12-02，任务 `readable-relative-dates`，执行者：基层 Agent。PR 链接在创建后补充。
- 目标与状态：实现完成，待审查（PR 创建后按最新 head 的 Codex 审查与 CI 交付）。负责人截图中的 `102 days ago` / `105 days ago` 应显示为约 `3 months ago`，同时保留已验收的近时措辞、时区解析、绝对时间 tooltip 与只用于绝对日期/分组的语义。

## 改动与决定

- `src/ui/relative_time.rs` 增加共享的 `Unit` / `age` 选择：分钟、小时、天之后，30 天进入月、365 天进入年；月数封顶 11，避免 `0 months` 和 `12 months`。`relative`（Just now / Yesterday）、`relative_days`（无 Yesterday）与 `snapshot_time` 都走同一条阶梯和 `quantity` 单复数。
- 新增 `compact` 用于缓存来源的 `Cached · …` 文案：`just now` / `min` / `h` / `d` 近时缩写保持不变，月/年改用共享的完整单复数（例如 `3 months ago`、`1 year ago`）。
- `src/ui/repository/mod.rs` 的 `format_sync_age` 不再维护第二套 `min/h/d` 阶梯，改为把饱和后的秒数交给 `compact`；未来/异常毫秒值仍落到 `just now`，不 panic，也不伪造负值。
- 调用点未改：Home/Feed、Notifications、全局与仓库 Issue/PR 行、Issue/PR 详情与时间线、Releases `published_at`、Profile provenance、仓库缓存/历史标签、账户侧栏同步行都继续调用共享函数。commit history 的日期分组保持绝对日期，没有改成相对时刻。
- 审计到的旧旁路：`src/ui/repository/mod.rs` 的 `format_sync_age` 是唯一自建相对时间阶梯的实现，已消除；`src/app/accounts/mod.rs` 的 `relative_ms`、`src/ui/profile` 的 `snapshot_time`、`src/ui/home/time.rs` shim 均转发到共享实现，不是第二套逻辑。

## 验证

单元回归（`scripts/verify.mjs`，run id）：

- `f47c9cfc-87d7-45a1-86f7-9280f3500d67`：`cargo test --locked --bin githux -- relative_time cached_sync_age` 一次运行两个筛选词，10 项全通过（含 Home/Notifications/全局行的既有相对时间用例）。
- 反例证据：把实现临时退回旧的天数阶梯后，`months_and_years_replace_long_day_counts` 在 30 天处失败为 `30 days ago`（run `b7c8bce0-e11d-402b-8502-8cbc5c92da2c`），证明新断言可证伪；随后恢复最终实现，未再逐一回滚其它路径。
- 最终完整检查：`8ef36e44-53b3-460c-8522-5038d019e6af` clippy `--locked --all-targets -- -D warnings`；`fd4920a5-ddc7-4850-a958-3549f42b3011` `cargo test --locked --bins --tests`（1897 passed, 9 ignored）；`8150a174-d041-4759-9093-c34f7fe1058d` `cargo build --locked`；`20a60c55-aea5-4f41-9ce7-7d6ebe187710` `cargo fmt --all -- --check`。构建槽等待与命令执行时间见各 run 记录。
- 覆盖的边界：29/30 天、59/60 天、102 天、359/360/364/365 天、729/730 天与 3/5 年；单数与复数（`1 month ago`、`3 months ago`、`1 year ago`）；无 Yesterday 的 inbox 阶梯；紧凑缓存文案的近时缩写与月/年边界；未来毫秒值不 panic。
- 未覆盖：GPUI 测试平台不证明真实 Windows 原生外观；本任务未改布局、字号或交互，因此未新增截图核验。

## 后续

无待裁决事项；PR 审查与最新 head 检查按工作流处理。
