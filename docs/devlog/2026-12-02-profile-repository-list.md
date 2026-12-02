# Profile Repositories

2026-12-02。N2 在正式 Profile 的 Overview 旁加入 Repositories。列表沿用 Profile 仓库卡片和应用内 Repository 路由，使用独立的筛选值、续页和滚动状态。第一次选中才读取目标用户仓库，每次显式读取一页。刷新成功后从新的首屏继续，续页出错时保留当前已经显示的仓库。

## API 与缓存

- 以 Profile Basic 返回的稳定用户 ID 确定本人/他人。本人请求 `affiliation=owner&visibility=all`，他人请求 canonical login 的 `type=owner`，逐行核对所有者和可见性。[接口与缓存契约](../profile-api-service.md#目标用户仓库列表)
- 当天以 GitHub REST `2022-11-28` 和无凭据 GET 核验公开 `sindresorhus` 列表。首屏的下一页改用 `/user/170270/repos`，保留查询和页号。续页返回 30 行，owner ID 均为 170270，可见性均为 `public`。本人私有、混入其他所有者、SSO 部分结果和异常游标由合成 fixture 覆盖。[公开首屏](https://api.github.com/users/sindresorhus/repos?type=owner&sort=full_name&direction=asc&per_page=30) · [公开续页](https://api.github.com/user/170270/repos?type=owner&sort=full_name&direction=asc&per_page=30&page=2)
- 列表首屏和续页复用应用的账户聚合 cache gate。快照标历史，缺失缓存和权威空结果分别呈现。续页只回放相同列表代次，账户、目标或授权失效时清空相关请求和显示状态。[展示和恢复](../profile-view.md#repositories)

## 回归范围

Windows 验证 `cargo test --locked --bin githux profile` 通过 119 项，运行 1 分 40 秒，构建槽等待 16 分 51 秒（runner `be02051b`）。本轮格式化成功（`ff0e0ab5`），暂存区通过 `git diff --cached --check`。

- 使用 Profile host 和 GPUI 测试窗口操作标签、筛选、续页重试和仓库卡片，核对导航输出与返回位置。滚动检查覆盖起点、中段和终点。[Profile host 回归](../../src/app/pages/profile/tests/owned_repositories.rs)
- 数据回归覆盖已确认数字 ID 的公开续页、查询和范围漂移，以及 SSO 部分结果。[REST 适配器](../../src/github/repos/profile_owned.rs)
- 复用 Profile 测试账户与 SQLite 缓存验证离线无首屏、网络请求阻塞时首屏缓存回放、同代次续页和撤权清空。真实个人 PAT 和私有数据未用于验证。
- 在 150% 缩放的 Windows 原生 Ely 预览中核对起点、中段和末端裁切、输入大写名称、切回 Repositories 保留筛选，以及点击卡片发出仓库动作。预览数据为合成 fixture，正式路由由 Profile host 回归核对（预览构建 runner `1d9a995c`）。

## PR 检查修复

PR #179 的 `f808548` 审查无意见。Clippy 指出公开分页解析器复制 `Copy` 的 iterator 时使用了 `.clone()`。改为直接收集，继续比较原查询参数总数与去重后的键数，保留重复键拒绝行为。格式检查（`9018d083`）和 Windows `cargo clippy --locked --all-targets -- -D warnings`（`3b3f4965`）均通过，后者运行 5 分 24 秒、构建槽等待 48 秒。[此前 CI](https://github.com/nocpiun/githux/actions/runs/46795193298/job/143167864205) · [此前审查](https://github.com/nocpiun/githux/pull/179#issuecomment-7332894126)
