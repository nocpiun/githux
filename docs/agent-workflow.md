# Agent 开发工作流

更新：2026-12-03。本文是共享流程的主要维护位置，适用于负责人、主 Agent、基层 Agents 和诊断/审查执行者。负责人已授权下述条件内的自主推进；不是每个 PR 都要人工批准，也没有启用无人值守调度服务。

## 角色、派发与并行

| 角色 | 职责 |
| --- | --- |
| 负责人 | 把握整体方向、参与产品和架构决策、确认关键体验，并参与需要上交的裁决 |
| 主 Agent | 与负责人讨论方案，拆分和派发任务、维护全局上下文、协调共享接口与例外 |
| 基层 Agents | 接收任务，完成实现、验证、审查反馈处理和交付；单个执行者称“基层 Agent” |

所有任务开工时，主 Agent、基层 Agents 和诊断/审查执行者都须阅读 [LESSONS](../LESSONS.md)，查找与本任务相关的教训，并将其用于任务拆分、实现及验证；文档、诊断和 `local-only` 任务同样适用。

负责人和主 Agent 共同讨论方向、架构、功能和体验。基层 Agents 使用本地任务上下文指定的执行工具，会话在负责人可见、可补充指令或接管的终端中运行。主 Agent 保持既有协调会话，当前不实现自动唤醒。并行任务各自使用独立 worktree、index 与 `target/`，并在派发时明确共享文件的写入归属。同机任务通过工作树父目录的 [sccache 配置](../.agents/skills/githux-agent-dispatch/references/operations.md#本机配置)复用编译缓存。

实现任务独立 worktree：`D:\githux-worktrees\githux-<task>`；独立分支：`<type>/<branch-name>`，例如 `feature/...`、`fix/...`。使用同一任务基层 Agent 会话完成实现、审查修复和交付。

**并发：** 首次流程试跑只用一个实现 Agent 的限制已由负责人在 2026-10-22 解除。当前按就绪依赖、写入冲突、审查积压和机器资源安排并行，不保留固定 Agent 总数上限；编译与真实 GUI 验证可以有独立资源限制。历史事实保留：首轮试跑确实只运行了一个实现者，后续并行集成仍需继续观察。同一任务仍然同一时刻只有一个有效写入者。

任务持续流动，不建立必须整批完成的里程碑。无依赖任务可并行，共享接口先明确最小契约；同一用户页面拆为多个组件任务时，明确页面组合的唯一执行者、联合预览和整页验收场景，组件探针的验证边界见 [L012](../LESSONS.md#l012同一页面的组件拆分要保留联合验收)。多人修改同一入口时协调该部分的任务执行者，不把整个项目串行化。一个任务同一时刻只有一个有效写入者，换人先停止或隔离旧执行者。

派发包至少包含：任务 ID、目标与验收场景、范围/不做的内容、依赖和共享接口、相关文档版本、worktree/分支/base SHA、执行会话、所需检查。全体共识从 `docs/` 读取，任务专属上下文放该 worktree 的 `.agents/task/`。模型接入与私人调度配置留在本机，派发时明确提供，不要求云端 Bot 获取。

**验证命令约定**：所有 Cargo check/test/build/fmt/clippy 均通过共享 runner 执行：`node scripts/verify.mjs [options] -- cargo <args...>`。参数以数组形式在 `--` 后传递，不做 shell 文本插值。每次运行自动在 `.agents/task/runs/<run_id>.json` 记录 exit code、stdout/stderr 日志路径、source identity、时序与结果。Windows 下重检查持有共享 mutex `Local\Githux-Cargo-20261029`，禁止并发重编译。直接调用 `cargo fmt`（含可选 `+toolchain`、`--check`）自动跳过构建槽，仍记录完整结果；其他命令、包装器和无法识别的调用默认保持串行。记录中的 `build_slot_policy` 区分 `cargo_fmt`、`serialized` 和显式 `--no-lock`。格式化会修改源码，必须遵守单一写入者，并先于同一 worktree 的构建；不得拿 `--no-lock` 绕过重检查。旧 worktree 的 runner 未更新时保留其默认行为。失败日志直接读取，不为修改 grep 表达式而重新编译。最终检查通过后，仅在发生实际变更、失败或未解决疑虑时重跑，并记录原因。

基层 Agents 的 worktree/上下文生成和可见会话启动使用 [githux-agent-dispatch skill](../.agents/skills/githux-agent-dispatch/SKILL.md)：create 不自动启动，start 在本机 Kero 会话中运行配置的交互 CLI，status 只报告进程事实，resume 严格恢复原会话。负责人可在该终端阅读、补充和接管；Kero 会话的 session/pane ID 记录在任务状态中；本机验证覆盖启动、输入、正常退出及同会话恢复，见 [开发日志](devlog/2026-11-03-agent-dispatch-kero.md)。脚本没有自动唤醒、调度或自行合并。手工外部 attach 不受脚本锁保护，不能与已有 TUI/RPC 同时使用。后续多实现者并行集成仍待验证。

## 执行成本与交接

普通实现任务默认使用派发 skill 的 `--delivery pr`，由原执行者完成实现、测试、文档、PR、可直接修复的反馈以及符合门槛的合并。`local-only` 用于实验、诊断或明确要求本地验收的任务。主 Agent 亲自实现的例外按负责人指令执行。

主 Agent 确认任务上下文与实际启动成功后，可以结束当前轮次；无需持续读取执行日志、轮询 CI 或重做执行者检查。负责人可在可见终端查看和补充，完成或需裁决时手动提醒主 Agent。仅在有已授权且需要主 Agent 处理的独立工作时继续，不为保持在线制造工作。

等待外部结果交给前台脚本：状态不变时继续等待，只在完整反馈、所选检查齐备、错误、未知状态或超时时返回。普通 PR 不固定增加主 Agent 全量复审；架构和共享接口在设计阶段协调，具体争议按既有规则处理。主 Agent 读取简短交接后按问题定位代码和原始日志，不默认加载完整会话。

交接包含结论、PR/head、验证证据链接、剩余问题、是否需要裁决。当前状态覆盖更新，历史证据保存在按任务组织的记录中；稳定约定只维护一份并链接引用。主 Agent 自主管理其私有记忆，不上传私有模型配置或日志。

主 Agent 发现连续目标回合只在查询相同状态、没有新证据或可执行的处理时，立即记录最后确认的进展和恢复条件，按负责人要求暂停目标，等负责人明确继续。已启动的外部工作记录其会话或运行编号，恢复时先核实实际结果，避免重复派发。

### 先验证问题，再扩大检查

- 派发与开工时写清**实际失败、必须保留的行为、一个最小复现场景**，核对当前基线。UI 修复要把截图里的问题与原有设计分开：修滚动裁切不能擅自删除 padding，应区分内容留白和视口裁剪，并覆盖起点、中段、终点。先证明代表场景确实复现原问题，再扩大测试。
- 连续 **3 轮调查没有新增事实**时，停止重复读取，包括换行号读取同一文件。简记已知、未知和下一条能区分假设的证据，换一种方法做一次聚焦探针；仍无新证据则保存检查点，报告阻塞及所需输入，停止空转。构建排队或外部等待不算调查轮次；这不是自动杀进程、换模型或新增审批的理由。
- 优先复用现有 fixture/harness，先跑一个代表场景，再补受影响边界；只有确有缺口才新建验证设施。从 Cargo.toml 确认目标后再选 `--lib`/`--bin`，支持时合并相关用例到一次 Cargo 调用，不逐个过滤器反复排队。失败先读现有日志，修复已确认原因后再运行。
- 一轮相关修改、受影响场景与文档收齐后再做最终检查和 push；必要的提前诊断检查不受影响。已通过的检查只因实际变更、失败或未解决疑虑而重跑，说明原因；不因过程耗时而省略当前 head 的 CI/review 或基线组合验证。
- 交接直接引用 runner 记录，分别报告构建槽等待和命令执行时间。等待器已有职责不交给模型反复轮询；不得将排队、模型调查、CI 和 review 的重叠时间简单相加。

以上规则由执行者遵守。派发 start/resume 会附带简短执行检查点，兼顾尚未同步共享文档的旧 worktree；当前没有自动检测或终止 Pi 工具循环的监控器。

### 目录搜索与工具时限

- 搜索先选最小已知根目录：项目源码、明确依赖目录或锁定版本的 checkout，优先 `rg --files` / `rg -n`。依赖位置从现有构建记录、Cargo 配置或包元数据定位，核对 lockfile 中的版本；不要误读同名旧 checkout。不得为了定位源码使用 `find /`、整盘或整个用户目录的递归搜索。`head`/`tail` 限制输出，不保证上游搜索及时结束。
- 探索性的目录搜索、源码检索应显式设置短超时，通常 10–20 秒。超时后记录已知结果并缩小范围或换一个能区分假设的探针，不原样加时重跑。长时间执行单条命令也需要这道边界，不能只依赖“三轮没有新增事实”的推理检查点。
- 本次核验的 Pi 1.5.2 内置 `bash` 接受可选的秒数 `timeout`，**未传时不会启动超时计时器**；期限只作用于这一条命令。它是单次 bash 调用的参数，不是所有工具的统一时限；模型连接的 HTTP idle timeout 属于另一层，没有证据表明它能限制工具调用。
- 构建、测试及 PR 等待使用各自明确的时间预算和既有 runner/等待器，区分排队和实际执行。不要给它们套探索搜索的短时限，也不要把合法等待误判成调查空转；PR 等待按[审查 skill](../.agents/skills/githux-pr-review/SKILL.md)保留完整等待预算和退出证据。
- 超时或取消后检查结果和必要的子进程状态；UI 的取消回执不等于进程树已全部退出。清理仅针对核实属于本次调用的进程，核对 PID、创建时间、命令与父子关系，排除 PID 复用；不得按进程名批量结束 Pi、Kero、Cargo 或其他任务。没有充分归属证据时先保存现场并报告。
- **派发会话已强制默认时限**：`githux-agent-dispatch` 在 start/resume 时用显式绝对 `--extension` 加载仓库维护的 `extensions/bash-timeout.js`（同时保留 `--no-extensions`/`--no-mcp`）。对模型调用的内置 `bash`：缺省 `timeout` 补 600 秒；显式有限正数保留；超过 10800 秒钳到 10800；非数字、非有限或≤ 0 直接阻止调用。探索搜索显式写 20 秒仍有意义，构建/PR 等待要自己写清预算（上限 10800 秒），不要指望默认值。该约束只覆盖 bash 工具，不限制 read/write/edit/MCP 或模型 HTTP；只对改动之后新启动或恢复的会话生效，已在运行的会话不被追溯修改。见[派发 skill](../.agents/skills/githux-agent-dispatch/SKILL.md)。
- **未覆盖**：其他工具没有统一的强制取消，超时只保证触发终止逻辑，不单独证明所有后代都已退出，因此取消后仍需按上一条核对进程。

实际事故与观测边界见 [L028](../LESSONS.md#l028目录搜索必须同时限定范围和时间取消后核实子进程退出) 和[开发日志](devlog/2026-11-15-agent-tool-timeouts.md)。

### 任务临时文件

截图、诊断脚本、一次性日志和 PR 正文草稿等临时文件，只能存放在当前项目工作树内、由仓库 `.gitignore` 忽略的目录。默认使用 `.agents/task/tmp/`。若后续要切换到附件等输入目录，先在工作树中运行 `git rev-parse --show-toplevel`，用返回的根目录拼出临时文件的绝对路径。

使用其他目录前，在工作树根目录用 `git check-ignore -v -- <目录>/` 核实目录本身命中仓库的 `.gitignore`。仅文件扩展名命中 `*.tmp` 或 `*.log` 不满足此要求。提交 PR 正文时可直接使用 `--body-file .agents/task/tmp/pr-body.md`。用完后只清理本任务生成的临时文件。

## 实现、文档和提交

所有参与者，包括主 Agent、实现者和诊断/审查执行者，都负责把自己确认的共享知识写回相应文档。交付时评估本任务是否产生可复用的实际教训：有新证据时补充 [LESSONS](../LESSONS.md) 或完善已有条目，写清规则、原因、可定位证据与适用范围；没有新增则无需凑条目。多人涉及同一主题时协调唯一写入者，其他执行者把候选证据留在本任务开发日志和交接中供其汇入。稳定规范归代码约定或所属主题文档，LESSONS 保留原因、证据与链接，维护分工见 [文档索引](README.md#文档怎样维护)。

实现者完成相关检查，更新改变了契约的主题文档和本任务开发日志，把这些与实现一起提交，再 push 分支并创建目标 `main` 的 PR。PR 标题统一使用英文（包括文档和草稿 PR），与提交标题一同遵循[提交格式约定](#提交历史与合并方式)；正文语言不受此限制。PR 描述包含目标、行为变化、验证、已知限制和任务标识。

已安装的 Proval App (`nocpiun-proval`) 在 PR 打开和每次 head push 后自动审查，包括代码、文档、修复和基线更新。确认远端 head 后直接只读等待，普通打开或 push 一律不发 mention。超时先核对实际运行。确需人工重触发时，通过 `gh` 发独立的 `@nocpiun-proval`，记录服务端评论 ID、时间和当时的完整 head。发送结果不明先查评论。见 [手动重触发](../.agents/skills/githux-pr-review/SKILL.md#手动重触发)。

基层 Agent 使用 [githux-pr-review](../.agents/skills/githux-pr-review/SKILL.md) 以前台工具调用等待普通程序轮询；工具返回后原会话继续。等待期间无需反复调用模型。超时、Bot 额度失败、无回复或无法绑定提交均不能认定通过。等待器发现合并冲突会返回 `merge_conflict`（退出码 8）；执行者先同步目标分支并解决冲突，推送后等待新 head 的自动审查，不原样重启等待器。冲突中的语义取舍按裁决流程处理，已有人工 review / Draft 限制不变。

等待器按 [完整流程](pr-review-flow.md) 分别报告当前 head 的 Proval 最终总结、正式 review、历史和人工线程、CI 及集成状态。真实 Proval 总结若创建于 GitHub 记录的当前 head 到达之后，且明确没有阻塞发现，即为本轮通过依据。自由格式和其他语言可用公开证据 [语义分诊](pr-review-flow.md#正文语义分诊)。执行者核对并收尾已解决且无争议的线程，争议走永久裁决记录。CI 绑定最新 run/attempt 与真实 checkout 基线，额外检查不能移除 CI 汇总。

结果使用本次 run_id；启动先写 running，错误/取消同样落盘。执行者读取完整 JSON 和原始退出码，不通过 tail/echo 或旧成功文件判断通过。主 Agent 亲自实现的任务也使用同一契约。

**本地验证顺序**：当前 target baseline 与真实外部输入契约 → 明确验收用例 → 实现/聚焦回归 → 必要的原生/组合预览与文档 → 最终完整验证 → commit/push/review 交接。最终检查通过后，仅在发生实际变更、失败或未解决疑虑时重跑，并记录原因。新的 target baseline 仍需组合验证。

### 首版 Milestone

实现 [已确认首版功能](product.md#首版范围) 及其直接配套工作的 PR，**创建时必须关联 [First Release（milestone #1）](https://github.com/nocpiun/githux/milestone/1)**。应设置 GitHub PR 的 milestone 字段，只在标题或正文提到它不算关联。已排除的后续功能和无关工作不自动归入首版；仍待明确的功能先确认范围，再按任务归属关联。

创建 PR 时在原有命令中加入 `--milestone "First Release"`；遗漏时补关联，并查询实际字段核验（将 `PR_NUMBER` 替换为编号）：

```sh
gh pr edit PR_NUMBER --repo nocpiun/githux --milestone "First Release"
gh api repos/nocpiun/githux/issues/PR_NUMBER --jq .milestone.number
```

核验应返回 `1`。GitHub 的 PR 同时具有 issue 元数据，以上查询用于读取 milestone；关联对象以本仓库编号 `1` 为准，若标题改变，先查询其当前标题再传给 CLI。

该 milestone 用于追踪首版范围与进度，不要求攒齐全部功能才能合并，不替代任务授权、最新提交的 CI 与审查门槛。[路线图](roadmap.md) 继续按依赖拆成小 PR 交付。

## PR 范围

创建每个 PR 时，在描述正文写清以下三项。派发单和负责人最新指令是依据，后续修订保留原有流程记录。

- **Scope** 写明要改变的行为、涉及的入口和必要的配套改动。
- **Out of scope** 列出最容易被顺带改动的相邻功能或独立任务。
- **Acceptance** 写出判断完成的具体场景、实际验证结果和未验证项。

开 PR 前、每轮审查修复前和合并前，对照描述核对整个 PR 相对目标分支的三点差异。每项修改都应能对应到验收场景或其必要验证。即使只改一行，也不能借审查扩大范围。负责人明确调整要求时，先在描述中记录决定和新边界。

审查指出既有缺陷或相邻功能问题时，先比较目标分支和当前改动的行为。本 PR 引入的回归应在原范围内修复。对独立问题记录触发条件、证据和审查链接，交协调者另行处理。归属有争议或影响合并时走[裁决流程](#跨轮次保存合并权限)，仍须取得当前提交的无阻塞结论。

发现分支已经越界，立即停止追加改动。优先从干净的最新目标分支按原范围重做，核对替代差异并关联原 PR，继承全部裁决记录和合并责任。确认无他人工作、未保存内容或依赖分支，并取得相应删除授权后，再清理被替代的分支。禁止事后扩大描述来容纳越界代码。

## 收到一批审查意见

先核对本轮最终总结，再重新读取整批正文、行内意见及人工回复，之后判断是否全部可直接解决。已经到达的单条意见可以先查证。“可以直接解决”要求问题属于[本 PR 范围](#pr-范围)，且既有要求足以决定正确行为；能轻易写出代码不等于有权决定产品。可以采用不同于 Bot suggestion 的修法，但必须解决成立的问题。

| 本批情况 | 基层 Agent 行为 | 此 PR 合并权限 |
| --- | --- | --- |
| 全部可直接解决 | 修复、验证、提交、push，等待 Proval 对新 head 的自动审查 | 若此前从未需裁决，仍可由基层 Agent 合并 |
| 部分可修、部分需裁决 | 先登记待裁决记录；修独立可修项并验证；说明已修/待裁决事项，停下等指令 | 从此仅负责人或主 Agent |
| 全部需裁决 | 登记待裁决记录，不改代码；说明理由与选项，停下等指令 | 从此仅负责人或主 Agent |
| 明确没有待处理问题 | 核对最新提交的全部合并门槛和全程裁决记录 | 从未需裁决则基层 Agent；否则负责人或主 Agent |

混合批次默认将独立小修留在本地，等待裁决。任务若明确要求也推送，push 后由 Proval 自动审查，再交回待裁决事项。收到裁决指令后，核对远端 head 与已有本地小修，按指令完成剩余处理，再统一验证、提交和 push，由 Proval 审查新 head。可修部分若依赖未定选择，也等待。保持已有产品要求与任务范围。

误报争议、意见相互冲突、新产品/架构取舍、无法确认结果时交负责人或主 Agent。裁决记录说明依据、选定处理及后续执行者；基层 Agent 可按指令继续修复，但不恢复该 PR 的自行合并权限。仅增加独立诊断 Agent 不等于负责人或主 Agent 已裁决。

同一问题反复失败且没有有证据的新方案时报告阻塞，不无限尝试。裁决认为某条意见不成立，也不自动把一份仍未通过的 review 改写为通过；仍需满足下面的当前提交门槛，不能静默豁免。

## 跨轮次保存合并权限

**是否出现过待裁决事项是 PR 全程的事实，不是当前 head 的瞬时状态。** 当前 SHA 变化、争议解决、会话重启或 Agent 更换都不能清除它。基层 Agent 不能通过另建 PR 隐藏同一交付中已经出现的裁决，替代 PR 的历史与合并责任一并交接。

创建 PR 时在描述中记录下面的流程区块，同时在 `.agents/task/` 保存副本；字段名是协作约定，目前没有自动强制执行这些字段的服务：

```text
<!-- githux:merge-policy:v1 -->
task_id: <任务标识>
arbitration_ever_required: false
merge_owner: worker
```

一旦发现待裁决项，**先**将本地状态改为 `true / coordinator`，并用 `gh` 给 PR 添加持久评论，然后再处理独立小修：

```text
<!-- githux:arbitration-required:v1 -->
task_id: <任务标识>
head: <当时的完整 SHA>
arbitration_ever_required: true
merge_owner: coordinator
问题与 review 链接：...
需要裁决的原因/选项：...
```

同步 PR 描述中的流程区块以方便查看，保留其他人的正文；不能删除历史裁决评论或在后续轮次改回 false。`worker` 指执行该任务的基层 Agent；`coordinator` 指负责人或主 Agent，原基层 Agent 仍可被安排继续修复。评论写入失败时仍然保留本地 true，将未同步的问题和失败原因写入任务进度与交接，并设置 `progress.arbitration_sync_pending: true`，明确汇报失败并停下，不将失败当作允许自行合并。恢复时先补传记录；换 worktree必须移交这份任务状态，不能仅凭远端描述的 false接收。多行评论/描述先写文件，用 `--body-file`，避免 shell 转义改变文本。

恢复任务时读取 PR 描述、完整分页的相关评论/review 和任务交接；已知存在一次真实待裁决就按 true 处理，不能用最新描述的 false 覆盖历史。仅信任授权执行者/负责人的流程记录，Bot 引用样例里的标记不构成授权，也不单独改变状态。没有已知 true，但历史不完整或记录真实性无法确认时是 unknown，交负责人或主 Agent 核实，不能默认 false。裁决后补充裁决者、结论及依据、后续执行者，并链接原问题评论；保留 true/coordinator。

## PR 标签与规模门槛

- `pending` 表示需要负责人手动验收。Agent 准备好可验收的结果后，通过 `gh pr edit <PR> --add-label pending` 添加；既有人工验收未完成时保持该标签。负责人明确验收通过后，由主 Agent/协调者通过 `--remove-label pending` 移除。它不表示 CI/review 已通过，也不因 CI 变绿自动消失；这次工作流不将它设置成自动失败条件，合并仍要核验人工验收记录。
- `blocked` 由负责人手动添加和移除。它是独立的合并禁令，优先于旧的验收记录、CI/review 成功及 GitHub 的 `mergeable_state=clean`；Agent 不得自行添加/移除它，不得以拆标签、改名或绕过检查的方式放行。负责人移除后，重新核验当前 head、CI/review 和其他门槛。
- [PR 工作流](../.github/workflows/pr.yml) 的显示名称为 `PR`，job/check 名称为 `Check`。`Check labels` 与 `Check change size` 分步检查；标签检查失败时仍执行行数检查（取消运行除外），任一步失败都会使 job 失败。在 opened/reopened/synchronize/edited/labeled/unlabeled/ready_for_review 时执行，无路径过滤、不跳过 Draft；PR 提交或标签变动无需再推一个空提交。只用只读权限获取当前 PR 元数据，不 checkout 或执行 PR 代码。
- 通过条件是 **无 `blocked` 标签，且 `additions <= 5000`，且 `deletions <= 5000`**。两个数字是 GitHub PR 全部 diff 的汇总，分别比较、包含边界，不按净增/合计或最近一次提交计算，不豁免锁文件、生成文件、重命名或删除。数据缺失、API 失败、head/base/state 不匹配会失败，不退回旧 webhook 数字。
- 负责人在 GitHub 的 `main` ruleset/branch protection 中把 **`Check`（GitHub Actions 来源，`PR` 工作流）** 设置为 required status check；这是服务器强制禁止合并的必要配置，新增 YAML 本身不会改仓库保护。与现有 `CI` 一起保留，Agent 不设置绕过。工作流首次引入及旧 PR 需触发一次相关 PR 事件后才有该检查；合并冲突时 `pull_request` 工作流不能运行，不能把缺少检查当通过。
- `githux-pr-review` 在首读和最终复核时校验实时标签。带 `blocked` 时继续只读收集审查、线程和所选 CI，所有结果携带 `integration.blockers` 中的 `blocked_label`。正式批准和所选检查齐备时仍带标签则返回 `merge_blocked`（退出 15）。标签缺失或格式未知时报错。合并前再次核对实时标签。
- 独立 `PR` 工作流不是 `CI` workflow 的追加 job，不能用 `--check Check` 代替 GitHub required check 配置。审查脚本直接强制 `blocked`；规模门槛由 `PR` 工作流及仓库保护执行。

事件及统计口径依据：[GitHub pull_request 事件](https://docs.github.com/en/actions/reference/workflows-and-actions/events-that-trigger-workflows#pull_request)、[Get a pull request](https://docs.github.com/en/rest/pulls/pulls#get-a-pull-request)。

## 合并前的门槛

无论由谁合并，都核验以下事实：

1. PR 当前远端 head 为完整 SHA `H`，目标为 `main`，任务验收满足且没有遗漏的本地待提交修复；属于首版范围时，确认已关联 milestone #1。
2. **`H` 的 CI/CD 通过，且 Proval 针对 `H` 的当前审查轮次已完成并通过。** 检查缺失、失败、取消、尚未完成或未经约定的跳过不等于成功。`pull_request` CI 的临时 merge SHA 必须可对应当前 head 和测试基线。
3. 核实 Proval 身份、当前 head 到达次序、最新总结和全部意见。脚本返回 `review_arrived` 只表示收到了反馈。合并检查需要当前有效的 `review_passed=true`，自由格式总结可按 [正文语义分诊](pr-review-flow.md#正文语义分诊) 核验。
4. 没有 `blocked` 标签、未决裁决、冲突或仓库保护要求；`PR` 工作流的 `Check` required check 已通过。并行任务先合入 main 后，后一个 PR 必须验证与新 main 的组合；需要更新分支时，新 head 重新满足 CI 与审查，不能沿用旧 head 的放行。
5. 合并前再次读取 head、实时标签、检查与合并权限历史，确认无 `blocked` 且 `pending` 对应的人工验收已明确通过。按下节执行 squash merge，使用 GitHub 默认生成的提交信息并以 `--match-head-commit H` 锁定已核验的提交；不使用 `--admin`，不靠 `--auto` 提前放行。不擅自修改仓库保护或 merge queue 配置。

`--match-head-commit` 只防止合并了另一 head，不替代 CI、review、基线或权限核验。仓库原生 merge queue 若已配置，则遵循其规则并核对最终结果；提交成功、排队成功不等于已合并。实际保护设置和 Bot 信号以当前仓库状态及本轮证据核实，不能仅沿用旧 PR 的结果。

若没有配置任何 CI，或预期任务根本没有运行，基层 Agent 报告具体缺项并暂停合并，交主 Agent 安排补齐流水线/必需任务后重新核验；不能以空检查列表或本地测试代替负责人要求的 CI/CD通过。

**基层 Agent 可自行合并的条件**：上述门槛全部满足，并且已确认该 PR 从未出现待裁决事项。满足时无需再找负责人批准。**出现过待裁决的 PR**：基层 Agent 交回证据，负责人或主 Agent 按同一门槛执行合并，不得转授原基层 Agent 来绕过这条规则。

合并后查询实际 `MERGED` 状态和 merge commit，再报告结果。分支/worktree 清理是另一步，不在仍有本地改动或负责人使用该终端时直接删除；GitHub 合并也不自动代表产品发布。

## 提交历史与合并方式

**保持 Git 提交历史线性整洁。所有 PR 合入 `main` 时必须使用 squash merge，并保留 GitHub 默认生成的 commit message，包括标题与正文。** 此规则同时适用于负责人、主 Agent 和基层 Agent；每个 PR 在 `main` 上形成一个提交，分支中的实现、审查修复等中间提交由合并时统一压缩。

任务分支上新写的提交标题与英文 PR 标题都遵循 Conventional Commits 1.0.0。写成 `type: description` 或 `type(scope): description`，冒号后留一个空格。新增功能用 `feat`，修复缺陷用 `fix`，文档改动可写成 `docs(workflow): document the review process`。破坏性变更可在冒号前标 `!`，或在提交页脚用 `BREAKING CHANGE: ...` 说明。[Conventional Commits 规范](https://www.conventionalcommits.org/en/v1.0.0/)

合并前用 `gh pr view PR --json title,commits` 核对 PR 标题和提交首行。仓库当前使用 `COMMIT_OR_PR_TITLE`，单提交 PR 的默认 squash 标题取自该提交，多提交 PR 取自 PR 标题。在来源处修正格式，涉及新 head 时按流程重验 CI 和审查，再使用 GitHub 默认消息合并。[GitHub squash 设置](https://docs.github.com/en/repositories/configuring-branches-and-merges-in-your-repository/configuring-pull-request-merges/configuring-commit-squashing-for-pull-requests)

在上述门槛全部满足后执行（替换 PR 编号、仓库与完整 head SHA）：

```sh
gh pr merge PR --repo OWNER/REPO --squash --match-head-commit H
```

不要传 `--subject`、`--body` 或 `--body-file`，也不要手动编辑合并提交信息。GitHub 按仓库当前配置生成默认标题与正文，Agent 不自行拼接 PR 标题、编号、提交列表或摘要来替代它。此命令显式选择 squash；已核对 gh 2.101.0 的实现，在省略这些消息参数时不会传入自定义标题/正文。依据：[GitHub 默认 squash 提交信息](https://docs.github.com/en/repositories/configuring-branches-and-merges-in-your-repository/configuring-pull-request-merges/configuring-commit-squashing-for-pull-requests)、[gh 合并请求实现](https://github.com/cli/cli/blob/v2.101.0/pkg/cmd/pr/merge/http.go)。

不得改用 `--merge`、`--rebase` 或本地 squash 后直接推送 `main`。若仓库要求 merge queue，先确认队列最终使用 squash 且保留 GitHub 默认信息；CLI 的 `--squash` 不能覆盖队列配置，不满足时交主 Agent 处理配置冲突，不绕过保护。该约定用于后续合并，不要求重写既有 `main` 历史或为压缩中间提交而强推任务分支；任何新 head 仍须重新满足 CI 与 review 门槛。

## 交接与日志时机

交接包含 PR URL、最终 head、CI 及对应 review 链接、裁决历史与最终合并执行者、剩余问题、本地改动和实际合并状态。负责人仍手动提醒主 Agent，当前不开发自动唤醒。

开发日志随实现和修复提交，记录截至该轮已知的事实。审查/CI通过后的最终 SHA、链接、合并结果可留在 PR 评论或交接信息中，不为补写“已合并”再制造一笔未经检查的提交。若仍须改文档，正常提交并走新的 CI/review；不授予文档提交例外。

可见会话派发脚本已通过离线测试和本机真实 CLI/终端接管、会话恢复验证；多实现者并行集成与 CI 必需任务和保护配置的持续校准仍需后续处理。合并方式已确定为 squash merge + GitHub 默认提交信息。无需先建设常驻调度器、自动唤醒或大型 Agent 平台。

参考：[gh pr merge](https://cli.github.com/manual/gh_pr_merge)、[GitHub review API](https://docs.github.com/en/rest/pulls/reviews)。首次/后续触发规则来自负责人对本仓库配置的说明。
