# 仓库阅读验收与路线图进度

2026-12-02，集成基线 `72e861d`。

## Packages 读取验证

用现有 GitHub CLI 身份读取 Grafana 组织的容器包，REST 返回 403 并明示缺少 `read:packages`。GraphQL 读取同一组织下仓库的包名也给出权限错误。本轮暂缓仓库包入口。复核条件是使用已有读取权限的身份，取得同一所有者下两个仓库的包与版本样本，核实各自的仓库关联。[能力表](../github-api-capabilities.md#仓库-packages-的读取边界) · [路线图](../roadmap.md#下一批发布物与仓库发现)
