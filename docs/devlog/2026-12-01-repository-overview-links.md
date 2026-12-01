# 2026-12-01 · repository-overview-links

基线 `a1ea0d9`。仓库详情可读时，页头仅展示身份、描述和操作，overview 不读取 `homepage`、`topics` 或许可证，也没有 Dependents 入口。可在联合仓库预览的 Overview long 场景核验新布局。元数据在名称与描述下方、摘要之前换行，Code 分支选择器仍在 Tabs 尾部。

## 数据来源核验

使用无凭据 HTTPS 请求核对 `tokio-rs/tokio`，REST 响应选用 API `2022-11-28`。仓库 REST 响应包含 `homepage: https://tokio.rs`、Topics `asynchronous`、`networking`、`rust` 和 MIT License。仓库 License API 返回 `https://github.com/tokio-rs/tokio/blob/master/LICENSE`。实际许可证文件、Rust topic 与网站链接均返回 HTTP 200。 [仓库 REST](https://api.github.com/repos/tokio-rs/tokio) · [许可证 REST](https://api.github.com/repos/tokio-rs/tokio/license)

公开的 Dependents 页面返回 HTTP 200 并列出 GitHub 的 Repositories 和 Packages。官方 Dependency Graph 文档把它定义为其他公开仓库使用当前仓库或其发布包的入向关系。公开仓库 REST 响应未提供计数，Dependency Graph REST 文档只列出依赖审查、提交和 SBOM。 [Tokio Dependents](https://github.com/tokio-rs/tokio/network/dependents) · [Dependency Graph REST](https://docs.github.com/en/rest/dependency-graph) · [Repository GraphQL](https://docs.github.com/en/graphql/reference/repos#repository)

负责人更新了 PR #168 的验收要求。网页每条 `div[data-test-id=dg-repo-pkg-dependent]` 内有 `img.avatar`（`alt=@owner` 与 `https://avatars.githubusercontent.com/u/{id}`）和 `a[data-hovercard-type=repository]`。公开样本中 `cloverx-id/luminamoon` 和 `fifacollection71-cell/rufy-linux` 的头像 URL 都返回 200。同一页会说明总数为近似值，界面展示实际头像与可点击的入向仓库关系。`nocpiun/githux` 开发时公开样本同时含零条仓库和独立空态标题。测试固定这些结构，仓库成员及数量会随线上更新。 [Tokio Dependents](https://github.com/tokio-rs/tokio/network/dependents) · [Githux Dependents](https://github.com/nocpiun/githux/network/dependents)

## 验证范围

初版 Windows 共享 runner 的 `cargo fmt --all -- --check` 通过。`cargo test --locked --bin githux -- repository_metadata ui::repository::tests::star_tests ui::repository::tests::header_tests` 在 `d5a285f` 上通过 18 项（执行 81 秒，构建槽等待 386 秒）。新版 fixture 在 1240px 与 560px 分别校验网站与 Topics 的独立纵坐标、两个不同 owner 的实际图片槽位和外链目标，并校验无凭据请求、近似计数、已知空、403 与私有仓库。新版 Windows 共享 runner 通过 `cargo fmt --all -- --check` 和 `cargo test --locked --bin githux -- repository_metadata repository_dependents ui::repository::tests::header_tests` 共 10 项（测试执行 81 秒，构建槽等待 0.2 秒）。

与 `main@1bf9d21` 的提交历史合并后，Windows 联合校验通过 11 项。仓库 fixture 在桌面与窄窗都确认 Commits 位于概览组首位，Website、Topics、Used by 的行级断言继续生效。历史回归同时打开了独立历史页、选择提交并返回原仓库页。

联合 GPUI fixture 覆盖窄窗换行、标题区与概览层级、四类鼠标链接、Dependents 的 Enter 激活、私有仓库、缺省数据，以及许可证拒绝和无效 URL 后的刷新。仓库缓存用例覆盖在线写入、离线回放以及许可证响应的 `no-store`。仓库概要的授权读取、离线回放和刷新负责这些字段。Star 状态校验复用概要读取得到的链接，Feed 与 Profile 的普通仓库读取无需单独请求许可证文件。保留独立 Website/Topics 行和 Code 尾随分支选择器，Commits 卡片由 `repository-history` 的独立交付放在摘要最前。项目的完整行为契约在 [仓库概要](../repository-overview.md#仓库元数据链接)。负责人在 `main` 做最后的原生视觉验收。
