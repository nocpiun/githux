# Settings 与 Accounts 原生组件

本任务实现独立 GPUI/Ely Settings 组件和离线联合预览，并已由 `settings-accounts-shell` 挂载到正式 `Shell` 的 `Route::Settings` 标签页（替代过渡 `accounts_section` 表单）。最终原生视觉与交互在集成 `main` 上由负责人验收。

## 已确认范围

公开分类只有 Accounts：添加、选择当前账户、重新验证、替换 PAT。无移除、登出、外观/网络/缓存偏好、Keyboard/About 或仓库设置入口。

宽态分类行沿用正式 Shell 侧栏密度：Ely `ControlSize::Md` 行高（而非固定像素）、8px 图文 gap、`Radius::Md` 圆角、`fg_muted`/`hover`/`fg` 主题层级；当前分类左侧画与主侧栏同参数的 2px 短 indicator（宽 2、高度按 2/3 行高 clamp 20–24、右侧圆角 4、左直角，`fg_muted`，在 8px lane 内、不占点击目标、只有当前项有）。窄态继续用横向 Tabs 下划线，不复制该 indicator。宽态是 168px 分类列、32px 间隔和最大 720px 内容列；组件实际可用宽度低于 760px 时改为单行 icon + label Tabs。分类条独立横向滚动，页面内容仅纵向滚动。预览额外分类明确标为 Fixture，不属于产品配置。

窄态分类 Tabs 与仓库页内容 Tabs 使用同一组主题参数，而不是另造视觉：`TextSize::Sm`、`IconSize::Xs`、icon-label `gap_1p5`、单项 `px_2`/`py_2`、项间 `gap_2`；未选 `FontWeight::NORMAL` + `fg_muted`，选中 `MEDIUM` + `fg`，hover 文字 `fg`；选中底部 2px `accent` 下划线与整条 1px `border` 基线。键盘 focus 用背景色表达，不增加边框尺寸；横向滚动容器就是 tab 行本身，使 `scroll_to_item`、选中末项 reveal 与滚轮/滚动条继续有效，滚动条画在下方预留带而不是压住下划线。

### 共享的活动 tab 下划线

仓库页内容 Tabs、PR Conversation/Files changed 与 Profile Overview/Repositories 是同一个页内控件，统一由 `src/ui/content_tabs.rs` 绘制：图标 + 标签（可带 count/统计）、`TextSize::Sm`、`IconSize::Xs`、`gap_1p5`、单项 `px_2`/`py_2`、项间 `gap_2`，未选 `NORMAL` + `fg_muted`，选中 `MEDIUM` + `fg`，hover 只改文字为 `fg`（不画背景块），键盘 focus 用背景色表达，选中底部 2px `accent` 下划线落在整条 1px `border` 基线上。Profile 不再保留自己的固定宽度、居中与 hover 背景版本。本页窄态分类 Tabs 因需要横向滚动而不是压缩/省略标签，保留自己的行容器与滚动/键盘 reveal，但每一项都由 `content_tabs::draw_tab` 绘制：同一 padding、图标尺寸、hover 只改文字、键盘 focus 填充、`Role::Tab`/`aria-selected` 与下划线 probe，不再在 `settings/layout.rs` 重复定义这些视觉规则；`shrinkable: false` 只影响是否省略标签。

每条 tab 条都用 `src/ui/tab_underline.rs` 的一份下划线呈现，而不是各自把 2px 下划线画在被选中项上。每个 tab 用一个不注册命中区的 `probe` 上报自身真实绘制边界，tab 条再用 `layer` 在该边界上画出同宽、贴住 tab 底边的下划线：切换 tab 时一个对象移动并改变宽度，不再是一项消失、另一项出现。

- 过渡从当前插值位置出发，快速连选不会退回旧 tab；宽度同样插值，所以不等宽标签与后来才出现的 count pill 都是同一对象的变化。
- 首次布局、resize、字体/DPI 变化、count pill 改变标签宽度、tab 条横向滚动都按布局事实立即采纳，不下滑一段 tab 没有走过的路径；滚动与裁剪由 tab 条自身的 `overflow` 负责，`probe` 不改间距、命中区、焦点或 role。
- reduced motion 立即落位；只有移动期间请求动画帧，静止的 tab 条不请求。
- 选中态不再改变 tab 宽度：`FontWeight::MEDIUM` 的字形横向推进比 `NORMAL` 宽（bundled `Githux UI` 在 14px 下 `Pull requests` 实测 84.952px vs 87.304px），若直接把字重切换在流式布局的文字上，被选中 tab 会宽几个像素并把右侧所有 tab 推开。三个横向 tab 条统一改用 `TabUnderline::label(text, active, color)`：可见文字按当前字重绘制，其下方叠一个零高度、裁剪、完全透明、无 id/role/命中区/tooltip 的 `MEDIUM` 尺寸占位，因此每个 tab 的布局盒在选中与未选中时都是 active 宽度，颜色与字重仍区分状态。
- 被测行为：`src/ui/tab_underline.rs` 的状态机用例、仓库页 `the_active_tab_band_starts_on_its_tab_and_moves_and_resizes_between_tabs` 与 `tab_boxes_keep_their_geometry_when_the_active_tab_changes_with_bundled_fonts`、本页窄态键盘用例与 `narrow_tab_boxes_keep_their_geometry_when_the_category_changes_with_bundled_fonts`、Profile `overview_tab_band_covers_the_measured_tab_box` 与 `profile_tabs_share_hover_focus_and_the_animated_band`。两项几何回归用 bundled Regular/Medium 字体逐个记录所有 tab 的 `origin.x`/`size.width`，切换选中后要求差值 ≤ 0.01px；去掉占位层时它们分别实测到 `96px → 97px`（仓库 Issues）与 `87px → 86px`（窄态 Accounts）而失败。Profile 的新用例同时断言 pointer hover 不在 tab 盒上画背景、键盘 focus 填充 tab 自身盒，以及共享 accent 下划线的移动/宽度插值。

PAT 表单默认收起。Add account 和账户行 Replace PAT 通过 Ely `Dialog` 打开应用级模态：卡片居中、整窗 scrim、Tab 限制在卡片内、Esc／点击 scrim／Cancel 关闭，打开时焦点进入 masked 输入框，完成或取消后回到触发控件（`Add account` 或原行 `Replace PAT`）。保存列表在打开期间保持原布局，不再把表单插入列表下方；空账户页面的首次 Add 也走同一模态。替换绑定被点击身份，允许目标为非当前账户。当前账户用 `✓ Current` 标记，勾号与文字均使用主题 `success` 绿。标记取决于已保存的当前账户选择，凭据状态继续在独立状态行显示。当前账户不生成 Switch 控件。账户状态来自服务权威目录，Verified、PendingVerification、MissingCredential、CredentialUnavailable、过期/拒绝与连接失败保持区别。

### 状态语气与表单几何

状态文案与颜色由 `src/ui/settings/accounts.rs::authorization` 一处映射，行和操作消息共用同一 tone：

| 状态 | 文案 | tone | 含义 |
| --- | --- | --- | --- |
| `Verified` | Verified in this session | success | 本次运行 `GET /user` 成功核验了该身份 |
| `PendingVerification` | Not verified in this session | info（muted） | 重启恢复的存档记录；不是可操作问题 |
| `MissingCredential` / `CredentialUnavailable` | Credential missing / unavailable · Replace PAT 等 | warning | 访问实际缺失或不可读，需要替换或重验 |
| `VerificationFailed(Unauthorized)` | Authorization expired or rejected · Replace PAT | warning | 凭据被拒绝，需要替换 |
| 其他 `VerificationFailed`（含网络/超时） | Verification failed / Could not connect · … | warning | 本次核验失败，可重试 |

`PendingVerification` 是重启后的普通状态，不再用 warning 颜色，也不显示“Revalidate to check”的命令式提示；每行保留显式 Revalidate 控件，作为取得当前访问证据的唯一入口。自动仓库读取（包括缓存或与账户无关的读取）即使成功也不推进为 `Verified`，行状态只反映服务权威目录。

模态使用 Ely 现成的标题、卡片、scrim、焦点接管与返回逻辑，不另写一套 overlay。Add 标题为 `Add account`，Replace 标题为 `Replace personal access token`；替换时卡片体内先显示目标身份和 `Replacing this account only.`。行分隔只在账户之间绘制，模态不再向页面追加 `settings-form-rule`，所以打开和关闭都不会移动列表。卡片内保留既有的紧凑间距与左对齐：输入标签、错误／状态消息、帮助链接与 `Create a Classic PAT on GitHub` 只占标签宽度，动作行右对齐 `Cancel`（替换为 `Cancel replacement`）和 Verify。

表单提交控件的可读性：可提交时为 Ely primary；验证中为 `Button::loading(true)`（同宽占位 + 全对比 spinner，忽略按压）；字段为空时为本地绘制的不可用控件（`sunken` 背景、`border` 边框、全不透明 `fg_muted` 文本、role Button + aria 名称/原因、非 Tab stop）。Ely 的 disabled 样式会把整个控件压到 45% 不透明度，主按钮文字在浅色与深色下约 1.6:1，不可读；因此空字段不再使用 disabled primary。空字段的验证门槛不变：`SettingsBinding::submit` 与控制器仍拒绝空 token，网络请求不会发出。

## 宿主接口与状态归属

源码在 [`src/ui/settings/`](../src/ui/settings/mod.rs)，已在 [`src/ui/mod.rs`](../src/ui/mod.rs) 注册为 `pub(crate) mod settings`，由正式 `Shell` 通过 `MountedPage::Settings`（[`src/app/pages/mod.rs`](../src/app/pages/mod.rs)）挂载，同时也由 [`examples/settings.rs`](../examples/settings.rs) 独立预览。

```rust
let binding = cx.new(|cx| SettingsBinding::new(existing_accounts_controller, window, cx));
let settings = cx.new(|cx| SettingsView::new(binding, window, cx));
```

- `SettingsBinding` 接收宿主既有的 `Entity<app::accounts::Accounts>`；不创建服务、网络、系统凭据或数据库。稳定身份继续使用 `AccountKey { host, id }`。
- `SettingsView` 持有页面与分类条的真实 ScrollHandle、公共 Motion/Bars、分类焦点；按实际布局宽度响应，不从窗口宽度猜侧栏状态。生产 `fixtures = 0`，`Category::Accounts` 是唯一产品分类。
- `Shell::ensure_active_page` 在 `Route::Settings` 且存在 app 级 `Accounts` 控制器时挂载 `MountedPage::Settings(view)`；无控制器时回退到 `page::page` 的不可用提示。
- `Shell::sync_pages` 在 `AuthContext` 变化时保留 `MountedPage::Settings`（仅 `suspend` 交互），因为 Settings 绑定的是全局 `Accounts` 控制器而非某个 `AuthContext` 的数据服务；这样在活动账户 Replace PAT 或 Add 成功后，`SettingsBinding::settle` 仍能观测到代次前进、收起表单并通过 `window.defer` 把焦点还给原按钮（`Add account` 或对应行的 `Replace PAT`）。
- `Shell::island` 在 `MountedPage::Settings` 已挂载时不开启外层 `outer_scroll` 与 `page_bar`，由 `SettingsView` 独占页面纵向滚动条与窄态横向分类滚动。
- `Shell::focus_accounts_form`（例如登出态点击侧栏账户行）在当前 `MountedPage::Settings` 上打开 `FormMode::Add` 并聚焦 masked PAT 输入框。
- 切换离开标签页时 `MountedPage::suspend` 调用 `SettingsView::cancel_interactions` 清理滚动交互；关闭标签页时从 `Shell::pages` 移除并释放实体。`Shell::sidebar_keys` 持有弱引用，确保关闭窗口时 `Shell -> SettingsView -> SettingsBinding -> Accounts` 链路正常析构并关闭后台运行时。
- Binding 只持有表单模式、目标、帮助显隐、输入实体、Add/Replace/帮助链接的焦点句柄与返回焦点。输入为 Ely masked TextInput + PasswordInput，视图展示数据不含 PAT。帮助链接持有稳定焦点句柄，Tab 顺序固定且 Enter/Space 与点击等效。模态本身由 `accounts::dialog` 以 `Dialog::focus_first(masked input)` 渲染。
- 提交把输入直接移交现有控制器 `submit`，立即重建输入实体以释放秘密与撤销历史；关闭、Esc、点击 scrim 或 Cancel 同样重建输入实体，因此草案不会留在实体里。控制器负责验证、提交、in-flight、取消 generation、旧响应与权威对账，详见[现有账户契约](account-ui-preview.md)。关闭表单不宣称在途提交已回滚；取消后晚到的回复不会重新打开模态。
- 成功收起根据权威账户目录的身份/授权代次变化判定，不依赖控制器最新状态；成功提交后的自动仓库读取失败属于独立消息，不会让已提交的模态保持打开或误报 PAT 未保存。控制器自身的失败与部分成功消息保留，失败时模态保持打开并显示状态。完成/取消返回 Add account 或原行 Replace PAT；Enter/Esc 先检查 IME marked range，组合输入不被当作提交/取消。
- 头像直接复用 `ui::avatar` 的圆形绘制与空 mask 防护。主题、字号、字体和公共滚动条均沿用当前 Ely/应用 token；不引入新的主题或 scrollbar 算法。

未来 Shell 宿主细节见上文 `MountedPage::Settings` 接线。Rust 可见性沿用仓库内部组件的 `pub(crate)`，不是另发公共 crate API。

## 可重复离线预览

```sh
node scripts/verify.mjs --no-lock -- cargo fmt --all
node scripts/verify.mjs -- cargo check --locked --all-targets
node scripts/verify.mjs -- cargo clippy --locked --all-targets -- -D warnings
node scripts/verify.mjs -- cargo build --locked
node scripts/verify.mjs -- cargo test --locked
node scripts/verify.mjs -- cargo build --locked --example settings
node scripts/verify.mjs -- cargo test --locked --example settings settings::
git diff --check
```

只为原生检查运行 preview：`GITHUX_SETTINGS_PREVIEW_FORM=replace`（或 `add`）会让独立预览在 fixture 自动读取完成后直接打开对应表单；不设置时从正常收起状态启动。该变量只由 `examples/settings.rs` 读取，不进入产品 binary。

预览窗口保留 200px 展开侧栏空间，最小 880px；侧栏块只表示空间预算，不模拟正式 Shell 接线。顶部选择 Normal、Expired、Missing credential、Restored、Network failure、Repository read failure、Slow / cancel，每次重新建立隔离场景。Fixture categories 开关在实际 Accounts-only 配置与五个布局 fixture 分类之间切换。

[`settings_fixture.rs`](../src/bin_support/settings_fixture.rs) 是预览和测试共用的可重复传输。按请求路径与合成输入应答，不使用一次性响应队列：`preview-alex`、`preview-sam`、`preview-jordan` 分别对应虚构身份；其他输入返回 401，错身份替换由真实 AccountService 拒绝。`/user/repos` 明确返回 fixture 空集合，未建模请求返回开发错误 599。

所有操作复用真实 Accounts controller、AccountService、后台执行器、SQLite 目录与 InMemoryCredentialStore。每个场景只使用系统临时目录 `githux-settings-<UUID>`；不调用应用数据目录或 WindowsCredentialStore，不读取真实账号、不访问 GitHub。场景销毁先关闭服务，再异步清理临时文件。帮助按钮可以由操作者打开官方 PAT 创建页，但不创建 token。不要在该离线窗口输入真实 PAT。

## 验证边界

行为测试位于组件旁，使用现有 Cargo example 的聚焦测试命令 `node scripts/verify.mjs -- cargo test --locked --example settings settings::`，不新增 `tests/settings.rs` 整应用测试 target。测试检查真实服务回调、非当前替换目标、身份不匹配、取消/显隐/掩码/焦点、重复提交、授权状态和窄态布局；另覆盖应用级模态不移动列表、整窗 scrim 点击关闭、Tab 不逸出、Esc/Cancel 返回触发控件、空账户首次添加、过期 PAT 保留模态且关闭后清空与晚到回复不重开、恢复账户在仓库读取成功后仍保持中性状态、拒绝/已验证按账户区分、帮助链接左对齐与键盘激活、空/忙碌提交状态与验证门槛，以及不可用提交和 primary 提交在 Ely 浅色与产品深色 palette 下的 WCAG AA 对比度。`scenarios` 增加 `Empty`，预览与测试都可从零账户开始。

GPUI 测试平台不是 Windows 原生输入、IME 或真实绘制证据；HTML/PNG 仅作批准设计参考。实际执行结果、原生预览记录及未覆盖项维护在[本任务开发日志](devlog/2026-11-01-settings-accounts.md)。真实 PAT、正式 Shell 组合和非 Windows 产品验收不在本任务的证明范围。
