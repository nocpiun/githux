# 共享开发文档

更新：2026-11-03。这里是负责人、主 Agent、基层 Agents 和云端审查 Agent 共同维护、随 Git 分发的项目知识。新任务从根目录 [AGENTS.md](../AGENTS.md) 进入，按需读取主题，避免每次加载所有历史。

## 阅读路径

| 需要了解 | 文档 |
| --- | --- |
| 产品范围、UI 与未定选择 | [产品约定](product.md) |
| UI 设计规范、共享控件权属、交互态与评审清单（Draft，待负责人审阅） | [UI 设计规范](ui-design.md) |
| 正式深色 Geek Neutral palette、安装与继承边界 | [正式深色主题](theme.md) |
| 首版开发顺序、依赖与验收讨论稿 | [开发路线图](roadmap.md) |
| 模块职责、状态归属与实现提案 | [架构方案](architecture.md) |
| 统一滚动条外观、几何、拖动、淡入淡出与后续接入 | [统一滚动](scrolling.md) |
| 各类数据如何存储、刷新、失效 | [缓存策略](cache-strategy.md) |
| PAT 认证、凭据存储、账户代次与可取消的 GitHub 读取服务 | [认证与网络](auth-and-network.md) |
| SQLite 账户目录、重启恢复与跨存储提交 | [账户目录](account-persistence.md) |
| 正式 Shell 账户接入及独立账户预览的边界 | [账户预览](account-ui-preview.md) |
| Home、Profile 与仓库附加资料的账户作用域读取 | [页面数据服务](page-data-service.md) |
| 统一仓库浏览、内嵌 overview 与正式接入接口 | [仓库浏览](repository-browser.md) |
| Home/Feed、Profile Overview 与只读阅读器组件 | [Home 视图](home-view.md)、[Profile 视图](profile-view.md)、[内容阅读器](content-reader.md) |
| 正式 Shell 页面挂载、生命周期与内部导航 | [正式页面接入](shell-page-integration.md) |
| 全局页面与 Settings 组件 | [Settings](settings.md)、[Notifications](notifications.md)、[全局 Issues/PR](global-work-items.md) |
| 业务缓存存储、生命周期与页面/仓库/头像/图片适配器 | [缓存存储核心](cache-core.md)、[账户生命周期](cache-account-lifecycle.md)、[页面缓存](page-cache.md)、[仓库缓存](repository-cache.md)、[头像缓存](avatar-cache.md)、[README 图片缓存](reader-images.md) |
| 仓库 Star/Unstar 写动作 | [仓库 Star](repository-star.md) |
| 首版功能对应的 REST/GraphQL 接口、token 权限与限流边界 | [GitHub API 能力核验](github-api-capabilities.md) |
| 派发、并行、审查循环与合并权限 | [Agent 工作流](agent-workflow.md) |
| 实现和验证的共同要求 | [代码约定](code-standards.md) |
| 实际教训 | [LESSONS.md](../LESSONS.md) |
| 已做工作、证据与后续交接 | [开发日志](devlog/README.md) |
| Proval 轮次、历史线程、CI 与只读等待 | [PR 审查与等待流程](pr-review-flow.md) |
| 等待审查的可执行步骤 | [githux-pr-review skill](../.agents/skills/githux-pr-review/SKILL.md) |
| 建立任务 worktree、启动/恢复可见执行会话 | [githux-agent-dispatch skill](../.agents/skills/githux-agent-dispatch/SKILL.md) |

## 当前状态

本节区分“已合并组件/适配器”“正式 Shell 接线”和“原生验收”；实际 PR/CI/review 状态以 GitHub 记录为准，不由本地文档推断。截止 main `abae289`（2026-11-06，含 #68 应用缓存组装、#72 Home 缓存消费、#69 Profile 缓存消费与全局页面挂载）。

- **正式 Shell 已接线**：Classic PAT 账户控制器、SQLite 账户目录恢复、真实账户与 `/user/repos` 侧栏/本地 palette、每账户独立内存 workspace、过渡 Settings › Accounts、Notifications 收件箱、全局 Issues/PR 列表，以及 Home/三类 Feed、Profile Overview 与统一 Repository/Reader 页面。仓库 Star/Unstar 是已接线的真实写操作，Fork 仍只有禁用入口。契约见[账户目录](account-persistence.md)、[账户接入](account-ui-preview.md)、[正式页面接入](shell-page-integration.md)、[Notifications](notifications.md)、[全局 Issues/PR](global-work-items.md)与[仓库 Star](repository-star.md)。
- **正式深色主题已切换为 Geek Neutral**：启动首帧与侧栏浅→深往返使用同一套负责人选定 palette，浅色仍为 Ely；实验候选切换器与持久化未进入产品。契约与边界见[正式深色主题](theme.md)，原生观感待负责人验收。
- **应用级缓存已组装、页面消费按任务逐个交付**：正式启动在 `app::accounts::runtime` 打开唯一 `CacheStore` 并以 `AccountService::open_with_cache` 注入；Home/Feed（#72）与 Profile（#69）已消费页面缓存，仓库页面（本批 `repository-offline`）消费仓库/页面/README 图片缓存。业务缓存存储核心（[cache-core.md](cache-core.md)）、账户生命周期绑定（[cache-account-lifecycle.md](cache-account-lifecycle.md)）与各适配器（[repository-cache.md](repository-cache.md)、[page-cache.md](page-cache.md)、[avatar-cache.md](avatar-cache.md)、[reader-images.md](reader-images.md)）已合并。缓存打开失败或账户未取得绑定时，页面保持原有在线读取路径。
- **仍待独立交付**：最终 Settings 设计与其分类页（当前仍是过渡 Accounts 入口，正式 Settings 组件虽已实现但未挂载）。真实 Windows 原生窗口、真实 PAT 与整体 dogfooding 验收仍有明确未覆盖项：合并与离线组合测试不等于所有原生交互已验收。
- 账户元数据、活动选择与凭据引用保存于 SQLite，PAT 在 Windows Credential Manager。缓存政策、参数和接线状态以[缓存策略](cache-strategy.md)为准；已接线不代表 `CacheStore` 容量参数、验证间隔等仍属建议的数值已定稿。
- `githux-pr-review` 的等待脚本有离线测试，跨平台 CI 配置已建立。具体 PR 的检查、审查和合并状态以 GitHub 记录为准，不由本地测试或规范文档推断。
- `githux-agent-dispatch` 提供 create/start/status/resume，生成独立 worktree 和任务上下文，在本机 Kero 会话中启动配置的交互 CLI。离线测试与本机 Kero 启动、输入、正常退出及同会话恢复的证据，见[验证记录](devlog/2026-11-03-agent-dispatch-kero.md)。手工 attach 不在单写入者锁保证内；多实现者并行集成仍待验证。

## 文档怎样维护

一个事实只设一个主要维护位置，其他文件通过链接引用。当前约定在主题文档中，发生过什么在开发日志中，可复用教训在 LESSONS 中。AGENTS 保持简短，不成为不断追加的聊天记录。

改变用户可观察行为、接口、状态归属、失败处理或兼容性时，在同一 PR 更新所属主题；纯内部整理且语义不变时，不机械增加设计文字。文档区分“已确认 / 提案 / 已实现 / 已验证”，实际代码存在后补上源码路径和关键类型，不用伪造的代码链接填位置。

每个交付任务维护一个 `docs/devlog/YYYY-MM-DD-<task-id>.md`；同一任务的修复轮次更新原文件。相关教训有实际证据才进入 LESSONS；成为稳定约束后转入代码约定或所属设计，原条目保留证据与链接，不复制两份规则。多个 Agent 要改同一条规则时协调负责人；普通任务不必更新本索引或统一总日志。

发现共享文档冲突时，在授权范围内修正；涉及未决产品/架构选择交负责人或主 Agent。不要擅自通过修改文档取消审查门槛。

## 本地资料与共享资料

本目录发布早期本地设计中的共同基线，并标注尚未确定的内容。被忽略的 `.agents/design/` 保存详细讨论稿、结构化草案和视觉资产，`.agents/output/` 保存辅助产物；这些本地资料不是云端或新 worktree 的隐含前置。

后续供全体执行者遵循的新决定，应先更新这里；本地草案若讨论不同方向，需明确标为提案。涉及细节的任务由主 Agent 提供对应版本的精简上下文包或将必要规格发布到本目录。若某项批准只存在于本地，应补充共享规格，不能要求其他 Agent 猜测。主 Agent 私人记忆、模型接入配置、凭据和原始会话日志不整体复制到 Git。

## 借鉴来源

参考 Magpie 的 [Agent 入口](https://github.com/yetone/magpie/blob/main/AGENTS.md)、[子系统文档维护方式](https://github.com/yetone/magpie/blob/main/docs/subsystems/README.md)、[教训记录](https://github.com/yetone/magpie/blob/main/LESSONS.md) 与 [代码标准](https://github.com/yetone/magpie/blob/main/docs/code-standards.md)：入口指向主题，变更同步维护知识，真实教训形成规则。未照搬其 Go 命令、项目专属规则或持续发布节奏。按任务分文件的开发日志是 Githux 为并行协作采用的组织方式，并非声称 Magpie 使用同名目录。
