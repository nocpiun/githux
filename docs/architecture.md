# 架构方案与状态边界

更新：2026-11-13。Rust + GPUI + Ely、Classic PAT 登录、多账户保存但单账户活动、离线阅读已确认。主应用 package 的正式 Shell 已挂载账户控制器与真实仓库侧栏、Notifications 与全局 Issues/PR，以及 Home/Feed、Profile 和 Repository 页面；生命周期见[正式页面接入](shell-page-integration.md)，认证接口见[认证与网络](auth-and-network.md)。rusqlite 账户目录与业务缓存存储核心已存在，且自 main `abae289` 起由正式启动组装唯一应用级 `CacheStore`，Home/Profile/Repository 页面已消费其快照；政策及参数边界见[缓存策略](cache-strategy.md)。Settings 当前仍是过渡账户入口，最终 Settings 设计与其挂载仍待独立交付。

## 建议的职责划分

| 部分 | 职责与边界 |
| --- | --- |
| UI / design system | Ely 组件组合、页面和交互；不在绘制回调中发网络或执行阻塞存储 |
| Workspace / session | 窗口外壳、应用级标签、路由、页面会话和焦点；与数据缓存分开 |
| Application / data services | 统一业务入口、读取策略、在途请求合并、更新及失效、跨页通知 |
| Auth / accounts | 活动身份、凭据获取与替换、授权上下文；页面不直接持有 token |
| GitHub / network | REST/GraphQL 适配和字段转换；传输层处理超时、代理、限流与队列 |
| Storage | 设置、账户引用、结构化缓存、版本迁移；可清缓存与用户持久数据分开 |
| Content / assets | Markdown、源码预处理、图片、相对链接；后台处理纯数据，排版绘制回 UI |
| Platform / runtime | 窗口、字体、IME、系统凭据、外部浏览器、任务生命周期与取消 |
| Diagnostics / distribution | 脱敏日志、耗时和性能证据、安装与迁移；遥测/自动更新未定 |

工作区是某个窗口内组织页面会话的状态容器，不是本地 Git 工作目录。应用字体/主题可共享；活动账户拥有业务请求和缓存范围；工作区拥有标签顺序和当前标签；每个页面会话拥有自己的分支、文件、筛选、滚动与焦点。

`TabId` 标识会话（单调递增、关闭后不复用），`ResourceKey` 标识共享内容、仍属后续任务。当前产品规则不允许重复资源标签：`Route::key()` 折叠 GitHub 名称大小写，同一资源只保留一个会话；每个会话拥有自己的分支、文件、筛选、滚动与焦点。

## 请求与状态流转

```mermaid
flowchart LR
    V[页面会话] --> D[业务与数据服务]
    D --> C[按类型查内存/持久缓存]
    D --> Q[合并读取并调度网络]
    Q --> G[GitHub 适配]
    G --> X[检查授权与资源代次]
    X --> C
    X --> N[通知有效订阅]
    N --> V
```

请求开始时固定 host、稳定账户 ID 与授权代次。返回时先校验数据上下文，再更新缓存；通知页面时再核对 `TabId` 和当前资源。切账户、关标签、切分支后，旧响应不得覆盖新视图。写入/失效推进资源代次，防止早发晚到的读取盖掉新值。关闭一个页面不取消其他订阅仍需要的请求。

UI 事件启动后台工作，通过受控通道回到 GPUI；不能假设 GPUI 执行器天然等于 Tokio。**已实现并验证的执行切片**：`network::BackgroundExecutor` 在独立线程上运行 Tokio current-thread runtime，`reqwest` 只在该 runtime 上执行，取消用 watch token，关闭时先拒绝新工作、宽限期内排空再取消。rusqlite 账户目录经 `spawn_blocking` 接入同一账户服务；业务内容缓存沿用同一「存储只在线程外执行」的规则，页面不直接做 SQLite 读写。实现与证据见[认证与网络](auth-and-network.md#4-网络与执行模型)和[账户目录](account-persistence.md)。

账户与授权的实现状态：`domain::AccountKey`（host + 数字 id）是稳定隔离身份，`login` 仅显示；`auth::AuthEpoch` 在替换 PAT 或移除账户时推进，数据层在请求前捕获 `AuthContext` 并在返回时比对，不一致返回 `StaleContext` 且丢弃结果。凭据只经 `auth::CredentialStore` 进入 Windows Credential Manager，其他平台明确不支持且无明文回退；普通账户记录只持有 `CredentialRef`。GitHub 读取已实现 `GET /user` 与 `GET /user/repos`（完整 `Link` 分页、`Complete`/`Partial` 区分、SSO 部分结果、401/403/限流/超时/取消/解析失败分类），写权限只有 `Unknown` 占位。

## 认证与外部边界

首版正式登录采用 Classic PAT，产品选择与兼容性边界见 [登录与未来写能力](product.md#登录与未来写能力)。不建设认证后端；原型假数据不代表认证完成。凭据应使用平台凭据设施，普通设置/SQLite 仅保存账户元数据或凭据引用。token 不进入日志、任务包、PR 或缓存键正文。登录/替换时使用 `GET /user` 核对稳定账户身份；替换 PAT 推进授权代次，重新核验权限和资源可见性。PAT 过期/撤销走凭据替换流程，不套用 OAuth refresh token 流程。

当前读取链路须保留后续写能力的边界，但不提前建设完整编辑器或写操作框架：

- UI 通过业务动作调用服务；凭据取得和认证头由 auth/GitHub 层处理，不让页面绑定具体 token 格式。
- 动作可用性结合 token scope、账户对资源的权限、组织策略和实际服务端结果判断，不能仅凭持有 `repo` 或一次 `/user` 成功就宣称任意资源可写。权限未知与已确认不可用分开；缺权限时说明需要更新/替换授权。
- 读取可以合并在途请求和使用缓存；写操作有独立提交结果与失败处理，不复用读取缓存作为写入成功证据，也不合并语义不同的写请求。
- 成功写入后推进资源代次并更新或失效关联快照，防止旧读取覆盖新值；具体规则随每个动作落地。现阶段不为了“未来可能用到”预先要求所有管理 scope。

正式集成优先围绕公开、文档化 GitHub API 设计，具体权限、查询覆盖、分页和额度用实际账户验证。网页内部端点不是已确定的产品依赖；不要将浏览器 Cookie 方案或永久无限额度当作既定架构。

错误要区分离线、认证失效、权限不足、资源不可见、限流和解析失败。无缓存不是空数据；部分分页不是完整列表。远程写操作建议首轮要求在线，超时可能已在服务端生效，不能无条件重放。离线草稿与自动重放队列尚未承诺。

## 缓存和待确认事项

数据类型矩阵、快照/当前值的区别见[缓存策略](cache-strategy.md)，页面不自行决定 SQL 和 TTL。账户目录已有 SQLite v1 迁移和重启恢复，见[账户目录](account-persistence.md)；业务内容的离线缓存已由 `CacheStore` 与各页面消费者接线实现，容量与网络调度预算仍待测量。账户移除及权限失效后的私有内容保留政策已由 C1–C5 确认，但各资源验证间隔与容量默认仍属工程起点，不能用已接线推定这些数值已成为承诺。

## 已建立的工程边界

[`src/main.rs`](../src/main.rs) 是真实 binary 入口，[`app::run`](../src/app/mod.rs) 组合 GPUI、Ely、Geek Neutral 深色主题与窗口，并在启动时绑定外壳快捷键；深色 palette 的安装与 token 继承见[正式深色主题](theme.md)；[`workspace::Route`](../src/workspace/mod.rs) 是唯一地址模型，[`workspace::Workspace`](../src/workspace/mod.rs) 持有会话集合与活动标签，[`ui::Shell`](../src/ui/mod.rs) 持有工作区、侧栏滚动句柄与搜索浮层状态，[`platform::fonts`](../src/platform/fonts.rs) 注册编译进 binary 的字体。主题默认 Noto Sans / Google Sans Code；字体来源与许可见 [字体清单](../assets/fonts/README.md)。

外壳按职责拆开，避免所有布局挤在一个视图里：`src/ui/chrome.rs` 画标题栏与搜索入口，`src/ui/sidebar.rs` 画固定列与有界的仓库组，`src/ui/page.rs` 画岛内页面，`src/ui/tabs.rs` 画应用级标签条，`src/ui/scroll/` 是唯一的滚动条外观、几何、拖动与淡入淡出实现（接口与接入步骤见 [统一滚动](scrolling.md)），`src/ui/palette.rs` 是[本地导航与 GitHub 全局搜索浮层](global-search.md)，`src/ui/geometry.rs` 集中放间距、宽度与圆角，`src/ui/fixtures.rs` 是确定性的本地面板数据。标题栏在所有平台绘制同一条品牌 + 搜索入口，只有 Windows 的三个窗口按钮由 `cfg!(target_os = "windows")` 控制；已确认行为（搜索入口固定在标题栏）不能挂在平台分支上。窗口拖动、双击最大化和边缘缩放使用 GPUI 的 `WindowControlArea` / `start_window_move`，由平台上已有的非客户区命中测试驱动，没有新增平台补丁。

`storage` 已有真实 SQLite 账户目录，`content` 已有有界正文准备；它们不是业务内容磁盘缓存。`domain/auth/network/github/data/diagnostics` 均有真实实现，服务边界见[认证与网络](auth-and-network.md)、[仓库账户数据服务](repository-data-service.md)和[页面数据服务](page-data-service.md)。account-shell 已把 account 服务接入正式 Shell：`app::run` 启动时创建 app 级账户控制器（`app::accounts::Accounts`，装在 `AccountsHandle` 全局），后台线程恢复账户目录；`ui::Shell` 只持弱引用读它的快照。控制器复用 `AccountService`/`RepoService`/`AccountRuntime` 的既有 generation/`RepositoryReadContext` 复核/取消与对账行为，没有复制第二套登录、网络或存储。`data::AccountService` 等的模块级 `dead_code` 允许已随真实接入移除。HTTP 与运行时已选定 `reqwest` + `tokio`（理由见同文）；账户数据库使用 rusqlite（见[账户目录](account-persistence.md)）。现有依赖中曾出现的相关库是框架传递依赖，不作为采用依据。

`crates/image-resize` 是不发布的私有 path 依赖，仅封装 opaque RGBA8 与 premultiplied RGBA16 的 Lanczos3 重采样。它与锁定的 `fast_image_resize` 在 dev/test 单独使用 opt-level 3，将泛型 SIMD 实例化放在优化边界内；主应用、解码器与验证 runner 配置保持原样。输入验证、像素预算、原始编码字节、账户/session、取消和发布由现有 reader/data/content 层持有，内核只接收拥有所有权的像素并返回目标像素。原生 profiling、配置和内存边界见[图片约定](reader-images.md)与[性能日志](devlog/2026-11-12-reader-image-performance.md)。

账户和仓库 namespace 头像由 `app::avatar` 在既有后台执行器上无凭据下载并解码，按稳定身份 + URL 做有界内存复用；请求有 15 秒总超时，无磁盘图片缓存。`ui::avatar` 统一绘制真实圆形图片或同尺寸 initials，并在真实可见交集为空时跳过绘制，防止空 mask 取整产生离屏细条。真实头像路径不证明所有 Settings/footer 原生交互已验收，具体证据与边界见[账户接入](account-ui-preview.md)及 [account-shell 开发日志](devlog/2026-10-28-account-shell.md)。

侧栏尺寸与收起状态由 `Shell::sidebar_state` 持有（`src/ui/sidebar_state.rs`），本次运行记住展开宽度，渲染按当前窗口预算 clamp；GPUI drag 生命周期与 Ely 菜单焦点同属视图，不进入路由、账户或存储。`src/ui/scroll/motion.rs` 提供基于真实 `ScrollTarget` 的公共 `Motion<T>`（受控横纵轴、130ms 离散 wheel、precise Pointer/Touch 直通、捕获阶段只消费一次），已接入侧栏仓库、每会话 island 页面、palette 与横向 tabs；原 `ui::scrolling` 已删除。每区域 motion 独立，thumb/程序 reveal/切换/排序边缘滚动取消或即时接管旧目标，失活与关闭清理，无后台 timer；不进入数据层。几何与交互契约见 [侧栏布局](sidebar-layout.md)。

当前状态归属：窗口持有 `workspace::Sessions`——一个 logged-out workspace 加每个账户各一个 `Workspace`（按 `AccountKey` = host + 稳定数字 ID 记忆），`Deref` 到当前可见 workspace；每个账户拥有自己的有序 `Session` 集合与唯一活动标签，切换账户恢复该账户自己的标签、顺序与活动标签，不关闭、不重建其他账户的标签。该集合只在内存中，重启仍从 Home 开始，不做 workspace 持久化。`TabId` 由窗口内所有 workspace 共享的单调分配器分配，因此两个账户的相同本地标签编号不会冲突。每个 workspace 的 `incarnation` 在成为可见时递增，页面控制器据此给（account, incarnation）标定读取，返回账户时恢复导航但不把旧授权下读到的内容当作当前授权。`Workspace::open` 按 `Route::key()` 打开或激活，`close` 选择邻居并在关闭最后一个标签时新建 Home，打开数量不设上限。每个 `Session` 拥有真实的 `ScrollHandle`、页面 `FocusHandle`、标签条 `FocusHandle` 与仓库会话选择（branch/file，R3 阅读器填充）；仓库会话只保存导航（branch/path），不保存 `RepositoryReadContext`、`RepositorySession` 句柄、已读内容或未完成 generation，因此返回账户时必须用新授权上下文重建读取。关闭会话即释放这些状态。标签条自身的横向偏移是 `Shell` 的视图局部状态（一个 `ScrollHandle`），由 GPUI 的横向溢出、`src/ui/scroll/` 的统一滚动条（外观/几何/拖动/淡入淡出集中一套，`Bars` 状态按区域独立持有，不改共享主题）、滚轮、中键关闭与拖拽排序驱动，与页面滚动、侧栏滚动互不影响。拖拽只是按稳定 `TabId` 移动 `Session` 在集合中的位置（`Workspace::reorder`），不关闭、不重建会话，也不改变活动标签；落地槽位由滚动视口的实际偏移与宽度算出，工具栏在视口之外，因此不可能是投放目标。`Shell` 的侧栏滚动、浮层与根焦点同样是视图局部状态，不进入将来的数据层。侧栏账户行、仓库列表与 palette 使用真实账户身份与 `/user/repos` 数据；正式 Home 已使用真实 page-data；fixture 仅保留于独立预览与测试。账户切换时的标签处理已确认（每账户独立标签，见 [产品约定](product.md#外壳与导航)），不再作为开放问题。

**组件与正式页面已组合，验证范围仍须区分。** `ui::home`、`ui::profile`、`ui::reader` 与统一 `ui::repository` 通过 `app::pages` 和 Shell 的 Repository host 使用真实服务。Home/Profile host 负责账户作用域读取、异步发布与 typed 导航；Repository 复用 activate/suspend/rebind，普通标签切换保留内容，账户授权变化重建读取身份。状态归属、旧响应门槛与正式路由测试见[正式页面接入](shell-page-integration.md)。独立 examples 仍不构成原生产品验收；Star/Fork 和其他远程写操作尚未接入。

GPUI 基线为 `gpui-pre` / `gpui-pre-platform` 0.3.10（`font-kit`），Ely 使用[官方新仓库](https://github.com/ELY-Open-Source/Ely-GPUI-Components)，固定 revision `30c66fe1d5d23db769a6c834b771d054d7f288cf`。当前外壳直接依赖 `ely-core` 与同 revision 的 `ely-settings`，关闭默认字体 feature；`ely-core` 启用 `runtime_shaders`。不引用原型 path、共享 target、vendor 或本地补丁。核心 import、初始化与 GPUI 事件/按键 API 已迁移，详见[迁移记录](devlog/2026-10-27-ely-migration.md)。阅读器使用本地维护的 Markdown 组件、Ely 公开代码着色与 GPUI 虚拟列表，没有引入 Ely 可编辑编辑器；不引入汇总所有垂直组件的 facade，不 vendor、fork 或补丁 Cargo 缓存。搜索浮层没有直接复用 Ely 的 `CommandPalette`：后者在任何 Enter 上运行高亮行，而输入法候选确认也可能是 Enter，因此浮层自绘卡片并在按键绑定前拦截按键、检查查询框的 marked 区间。构建命令见[README](../README.md)，真实验收证据见[外壳开发日志](devlog/2026-10-22-shell-layout.md)。
