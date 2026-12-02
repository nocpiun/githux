# 仓库顶部资料组件

更新：2026-11-29（Releases 摘要改为有界 metadata 投影；空/失败/拒绝的区分见下）。2026-11-15。负责人明确要求按 `02-repository-header.png` 重做为紧凑摘要条；此前三卡片、有界滚动面板和 notes popover 方案已废弃。当前组件位于 `src/ui/repository_overview/**`，已内嵌于 repository-browser 并挂载正式 Shell 的 Repository 页面，使用既有账户作用域 page-data 服务读取。2026-11-15 的 `repository-summary-polish` 让空 Releases 摘要整段省略，并把语言条改为 GitHub Linguist 真实语言色。

## 已确认的展示

Commits、Releases、Contributors 和适用的仓库元数据组使用同一条横向自然高度摘要，嵌在仓库 identity/description 与网站、Topics **之后、内容 tabs 之前**。在正式仓库页，首项 Commits 打开[仓库提交历史](repository-browser.md#仓库提交历史)。沿用 Ely palette、Noto Sans / Google Sans Code。桌面各组按内容从左紧凑排列，组间约32px，取消等宽flex-grow。长版本组宽度有界，窄窗口自然换行。摘要区无独立卡框、固定半窗高度、最小高度占位、内部滚动、常驻刷新图标、内嵌历史列表、Notes/Open 按钮或 popover。下方 Code 阅读区保持主导。

- **Commits**：首项沿用 Releases、Contributors 的摘要外壳、标题字重、数量胶囊和有界正文行。已确认的数量是当前 ref 的完整提交数，正文显示该次读取的首条提交标题，tooltip 提供完整标题。确认无内容时整个分组省略，包括缓存空观察。数量未知时仍保留已读取的标题；没有标题的未知结果显示中性提示，读取失败显示紧凑警示，有保留数据时显示原内容和来源。可见分组进入原生提交历史，鼠标移入保持透明，键盘聚焦有下划线，支持 Enter 和 Space。
- Releases：正式概览的 **正常读取是有界 metadata 投影**（GraphQL `repository.releases(first:1){totalCount}` + `latestRelease`），不再是整份 REST Release 列表；标题计数来自 GitHub 自己的 `totalCount`（本次授权可见的 Release 总数），因此一个 Release 正文/资产超过 REST 单响应上限时仍能得到准确计数与版本，重开/刷新也不会重复已知过大的传输。宿主可另以 `ReleasesData::new(list, latest)` 提供完整 REST list（含旧版本离线快照回放），此时计数只取“完整且成功”的 list 长度、Partial 不显示伪精确总数。两种来源都只显示一个有值的 version（Tag图标+link），可信latest旁为公共Success Outline胶囊Latest；保留 draft/prerelease 且不冒充稳定Latest，不从列表排序推断 latest，不重复版本、名称、正文。无 latest 时显示中性 `No latest release`；最近一次读取失败时只显示 warning/说明图标，不把 404 或零计数当成失败。宿主可为对应 release ID 提供相对日期；组件不制造时钟或日期。
- **空 Releases 整段省略**：只有一份**成功、完整且确认零条**的 Releases 观察才让整个块（标题、0 计数胶囊、行、加载标记与组间距）不渲染——有界摘要的 `totalCount == 0` 且没有 latest，或完整（非 Partial）、成功且为空的 REST list。`render` 不追加该子项，兄弟组直接从条带左沿开始；缓存首帧（`SectionState::Historical`）、后台重校验与离线回退都不应画出 `Cached`/spinner/warning/retry 后再消失，也不能先占位后跳变。仍然保留块的情形：完全没有观察（Idle、首次 Loading）；Partial list；非空计数/list（含仅 draft/prerelease，其 latest 为 `None` 但要看计数/标签/`Cached`/重试）；`Unavailable`（未知，绝不是零）；`Denied`（权威拒绝）；以及零计数却带回 latest、或 list 为空而 latest 带回 release 的矛盾观察（不静默丢掉屏幕上唯一的 release）。`RepositoryOverview::releases_confirmed_empty` 是唯一判定点；数据、状态归属与重试仍全部留在宿主。仓库导航中的 Releases tab/页面不受影响。
- Contributors：最多 5 个横向 Ely Avatar。关联用户且有 html_url 才可导航；匿名或无地址者不可点击或用 Tab 激活。名字置于 tooltip 和无障碍名称。`+N` 只计当前观察中未展示的条目，部分读取也遵守同一规则。204、成功空集合与读到部分空结果均整组省略，内部保留各自状态；首次加载与可操作读取失败使用紧凑状态控件。
- Languages：数据仍归同一个 RepositoryOverview state；`language_bar(cx)` 小接口由RepositoryPage在页面最底边渲染4px纯色条。顶部不再保留标题/图例/百分比或第三列占位。checked字节总和/可信total，按每种实际语言各一个比例色块，不合并Other、没有伪最小宽度；hover完整名称与比例使用Ely tooltip，零/未知/error不画条也不画文本。内部作用域重试保留，无常驻Refresh/Retry。色块用 GitHub 自己的语言色：`language_colors::linguist_color(name)` 查询固定版本的 Linguist 静态表（源码、修订、SHA-256 与许可证见[第三方资产](third-party-assets.md#41-github-linguist-语言颜色表)），不再用名字哈希取 `theme.colors.chart[i]`。Linguist 没有给颜色的语言（如 COBOL）与表中不存在的名字一律用主题中性色 `fg_subtle` 作回退，不自行推算色值；排序、字节比例、tooltip、溢出裁切与无障碍名称都不因换色改变，运行时无网络查询。
- 每段状态和失败独立，Ready 不带刷新 chrome。可能好转的失败原位 Retry 发出该段的 scoped Refresh（Releases 重读那一次有界摘要，不重读整份列表）；固定上限导致的 `Unavailable` 不提供无意义的重试，只保留可访问的解释；权威拒绝 `Denied` 不保留旧值、也不假装可以点一下就好。Languages 只保留内部真实失败与 Refresh 能力，无常驻文案；不会触发 HTTP、URL opener 或图像下载。
- **缓存提示（2026-11-18 返工，2026-11-29 摘要路径）**：历史来源与当前请求失败分开保存。正常缓存首帧及后台验证静默；对应请求失败时在保留的内容旁显示分区 Retry。有历史来源的旧值同时显示 `Cached` 与可用的相对同步时间。此前成功显示的在线值在瞬态错误后保留，并显示对应 Retry。Releases 摘要与 Contributors、Languages 各自独立记录，任一失败不能把成功兄弟分区标为缓存。可重试的传输失败保留可用旧值。历史版本仍可浏览，`Latest` 和精确计数随下一次成功验证恢复。权威拒绝（`Denied`）替换旧值，不让被拒绝内容继续显示；固定上限（`Unavailable`）显示未知并只给解释，不提供重复失败的重试。真实无值失败提供 Retry、不报 Cached；确认零的 Releases 仍整组隐藏。换绑定清除失败记录；宿主始终在发布前校验账户/请求/授权，来源 provenance 不因静默 UI 改成 fresh。旧版本持久化的完整 list/latest 快照在离线时仍按历史值回放（带来源时间），新读取只写有界摘要。
- 可选分组只在有内容、可用入口或有意义的状态反馈时占用空间。Commits、Releases、Contributors、Used by 或底部 Languages 确认缺省时整段省略，包含标题和组间距，历史快照与后台验证沿用同一判断。内部区分空、部分、未知和失败，保留已观察的真实内容；没有可信计数时保持未知。全部顶部分组都省略时，摘要条本身也不留垂直内边距。后续 Packages、Environments 摘要沿用此规则。

## 仓库元数据链接

仓库名称与描述下方、摘要组上方依次是网站行和 Topics 行。两行之间有 8px 间距，Topics 自然换行并使用当前主题的普通前景色。空值或无效值省略对应行。仓库摘要 `GET /repos/{owner}/{repo}` 提供 `homepage`、`topics` 和检测到的许可证标识。网站只接收带主机、无用户信息的绝对 HTTP(S) URL，Topic 链接打开 `https://github.com/topics/{topic}`。

- **License** 在 GitHub 检测到许可证时，读取同仓库的 `GET /repos/{owner}/{repo}/license`，使用返回的 `html_url` 打开默认分支中的实际许可证文件。链接文字优先使用 GitHub 返回的 `spdx_id`（如 `AGPL-3.0`）。空值、`NOASSERTION`、`NONE` 或旧缓存没有标识时，使用 `View license`。文件不可见或位置无效时省略该组。 [GitHub Licenses REST API](https://docs.github.com/en/rest/licenses/licenses#get-the-license-for-a-repository)
- **Used by** 对公开仓库无凭据读取 GitHub Dependents 第一页。只接受当前仓库 Dependents 页面中同时包含真实 owner 头像与对应 `owner/repo` 链接的入向依赖记录。按 owner 去重，最多下载并展示五个部分重叠的头像，每个保留独立的指针与键盘入口，打开对应下游仓库。`View` 或 `+N` 打开当前仓库的 Dependents 页。`+N` 优先使用当前仓库所选 Repositories 标签的可靠整数总数，扣除可见头像各自链接的仓库。Packages、带近似提示的数字、异常格式及与已观察仓库矛盾的总数均忽略；缺可靠总数时只计本页已验证且未展示的 owner。明确空态与零个仓库同时出现时整组省略。尚未观察、离线无观察、私有与内部仓库不画分组。尝试读取后仍未知（如 403/404、无法识别网页）时保留无数字的 `Dependents` 链接。单个头像加载失败时使用其 owner 的首字母。 [GitHub Dependency Graph](https://docs.github.com/en/code-security/concepts/supply-chain-security/dependency-graph#dependents-and-used-by-data)

网站、Topic、License 和 Used by 通过现有外链动作交给系统浏览器。Used by 的网页与头像只使用 GitHub HTTPS 网页和头像源，沿用传输层的同源重定向限制。网页上限 1 MiB，单张头像上限 128 KiB，两阶段各有五秒读取预算。头像在后台验证并转换为有界静态图片。观察值只保留在当前账户和仓库的 overview 状态，刷新重新读取，离线快照不发起这类请求，换绑或撤权后清除。其他元数据随仓库详情快照回放和刷新，旧格式仍可读，并在下一次在线读取时补齐字段。许可证文件有独立的变化周期，含许可证读取的摘要不会使用单独的仓库 ETag 来验证两份响应。两份 API 响应的缓存指令都适用。

## 复用与自然高度嵌入

`RepositoryOverview::new(binding, window, cx)` 创建 GPUI Entity。宿主提供有界宽度，将 entity 作为正常 `flex_none` 子项嵌入页面头区，让其自行测量高度；不套 `size_full`、固定 height 或另一个右栏。组件不拥有 identity/header/tabs/tree/reader；这些由 repository-browser / 正式宿主组合。示例中的 identity、Code 文本和少量说明仅说明放置位置，不是第二套仓库产品页面。

`OverviewBinding { account: AccountKey, repository: RepositoryIdentity, generation: u64 }` 固定账户、仓库及宿主请求代次。`apply_releases`、`apply_latest_release`、`apply_contributors`、`apply_languages` 和 `apply(OverviewUpdate)` 比较完整 binding，并复核 payload 自带仓库身份。旧绑定或不匹配 payload 返回 false、不修改现有状态。`set_binding` 清空所有段及本地 image/date presentation。宿主仍必须在发布成功/错误前复核同一个服务授权 context；UI binding 不是授权证明。

`SectionState<T, P>`：Idle / Loading / Ready(T) / Historical / Partial { value, reason } / Error { message } / Unavailable { message } / Denied { message }。`Error` 是可能好转的失败，保留已显示值并提供单次 Retry，历史值同时显示 `Cached`。`Unavailable` 是固定上限（如响应超过读取预算）导致的未知观察，绝不当作零，也不提供注定重复失败的 Retry，而是说明下一步；`Denied` 是权威拒绝（凭据被拒、权限/SSO 不足、仓库不可见或身份不符），必须替换已显示值，不能让旧内容继续冒充当前可读内容。ReleasesData 保留 list、可选 latest 和 latest_error。`LatestReleaseState` 可独立应用；显式 latest 更新覆盖成组快照的 latest 展示与错误，list 失败不抹掉它；独立 latest 成功后不再显示旧快照 latest_error 的 Retry。领域 list/contributors 自带的 Partial 与外层 Partial 均保留。

`on_action(OnAction)` 接收：

- Refresh { binding, section }
- OpenRelease { binding, release_id, tag_name, html_url }
- OpenContributor { binding, login, html_url }

version 和 linked avatar 本身是 action 目标，每次激活一次。宿主执行网络或导航；组件不做自动动作。

### Avatar 与日期窄接口

Ely Avatar 已支持实际图像渲染。`set_avatar_image(&binding, user_id, Arc<RenderImage>, cx)` 接收宿主已经取得/解码的图像，不接 URL。组件不会把 domain avatar_url 交给 GPUI 的自动远程加载器，避免另建匿名 HTTP/凭据旁路。未提供图像时用真实 name/login 首字母；仓库没有现成头像预览资产，不伪造照片。后续宿主须提供账户范围内的图像获取与解码（不属于本组件/本 PR）。

`set_release_date_label(&binding, release_id, String, cx)` 接收宿主基于实际时间字段和时钟格式化的简短相对日期，仅对当前展示的 release ID 生效。预览用确定性合成日期，非实时数据。

## 预览、验证边界

唯一完整页联合验收入口：

```sh
cargo run --locked --example repository
```

`RepositoryPage` 拥有 `Entity<RepositoryOverview>`，在详情后启动四个独立 PageReadSession 读取；比较 repository/page session 的完整授权 context，发布与动作再次复核。分支只刷新 Code，不重取 overview；各组 Retry 不影响文件导航。详见 [统一仓库页契约](repository-browser.md)。

`cargo run --locked --example repository_overview` 仅保留为局部开发探针，不再作为独立验收交付或并行页面。

标准 Cargo example，通过 `src/bin_support/repository_overview_modules.rs` 的薄 path 装配复用实际组件。fixtures/场景开关在 example/test，不进入产品 target。场景：正常短值、latest 404 且 list 非空、完整空 list（`No releases`，整段省略）、Partial、单段错误、204、零语言、长名称/300 人/20 种语言；语言色用真实 Linguist 名称（含无色 COBOL 与未知名回退）。组件已随 Repository 页面挂载正式 Shell。

2026-10-28 本机真实 Windows 原生窗口通过 DPI-aware PrintWindow 截取并实际查看 Ready、窄窗、长名称、单段 Error、Latest unavailable、Partial、204、Zero 场景；与任务提供的原始图并排检查布局层级。当前 144 DPI 桌面 Ready 在 identity 和 Code 文本间显示一条紧凑横带，Code 内容空间占主导；窄窗换行，无卡框/固定半窗带。截图保存在任务目录并随交接提供，不把进程响应当视觉证据。鼠标真实点击验证了场景切换；IME、多屏 DPI 切换和原生键盘辅助技术没有完整验收，不能由 GPUI 测试推断。

GPUI 用例覆盖顶部两组、底边语言条与阅读区空间、自然高度窄布局、顶部一个 version，页面底边一个 bar、没有旧 popover/list chrome、绑定和 payload 隔离、linked/anonymous action 归属、每次点击一次、Partial/204/空/零/错误、latest 不从 list 推断、checked language overflow/逐语言identity。删除旧 popover/scroll 相关用例，因为对应交互已按负责人要求移除。

本轮 fmt、locked all-target check、clippy -D warnings、相关/全套 tests、产品与 example build、diff check 的具体结果见本任务开发日志。`blocked` 由负责人管理；新预览准备后才加 pending，不合并。

2026-11-15 `repository-summary-polish`：空 Releases 整段省略与 GitHub Linguist 语言色的契约见上文；GPUI 用例新增 `confirmed_empty_repository_omits_the_whole_releases_block`、`cached_empty_releases_never_paints_the_block_before_or_during_revalidation`、`cached_non_empty_releases_keep_their_block_and_cached_mark`、`conflicting_empty_list_and_supplied_latest_keep_the_block`、`no_latest_stable_release_is_not_a_repository_without_releases`、`unknown_loading_failed_and_partial_releases_keep_their_block`、`language_colors_come_from_the_pinned_linguist_table`、`colorless_and_unknown_languages_still_draw_one_segment_each`；真实 `RepositoryPage` 层的 `cached_complete_empty_releases_never_paint_the_group` 用 fixture 的零 Release 仓库验证缓存首帧、网络挂起中与刷新后都不画该组。真实 Windows 窗口与完整仓库页的视觉验收仍由负责人在 `--release` 构建上确认（`cargo build --locked --release --bin githux` 后运行），本轮不以 GPUI 测试代替。


公共Badge来自`ui::badge`（见browser主题文档的API/上游归属）；Release完整观察数量采用Neutral Filled Pill，Partial/未知不伪总数；完整且成功确认的空 list 则整块省略而不是画 `0`。Latest不由列表第一条/版本/日期推断，独立latest状态优先；404/Loading/error/空/旧binding无Latest，独立恢复不会遗留旧错误。它是静态标签，不额外成为按钮或焦点。


后续联合页的Star/Fork数量由browser有效RepositoryDetails提供，胶囊复用公共Badge，仍仅typed宿主动作。README留白修订与overview自然高度/底边language状态独立；本轮没有改变overview数据请求或来源。当前最新契约见browser与content-reader主题，旧无数字说明仅为历史。
