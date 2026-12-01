# 核对默认 squash 提交的标题来源

2026-12-02，任务 `conventional-commits`，主 Agent。

在 `main@cf6f4bf` 上用 `git log -16 --format='%h %s'` 核对，最近 16 个提交标题均缺少 Conventional Commits 类型前缀。以 #171 为例，本地提交与英文 PR 标题相同，GitHub 默认 squash 后在标题末尾加了 PR 编号，前缀仍然缺失。[PR #171](https://github.com/nocpiun/githux/pull/171)

通过 GitHub API 核实仓库的 squash 标题策略为 `COMMIT_OR_PR_TITLE`。工作流现要求写提交、开 PR 和合并前核对标题格式，继续沿用 GitHub 默认 squash 消息。[合并约定](../agent-workflow.md#提交历史与合并方式) · [L034](../../LESSONS.md#l034分支提交和-pr-标题都要遵循-conventional-commits)
