# Home 选中条移除、中文提交主题字体与标签胶囊加宽

- 日期：2026-11-30；任务 ID：work-item-detail-trim；执行者：基层 Agent。
- 交付：PR（First Release #1）。负责人第 6/12/13 项反馈。

## 目标与实际反馈

1. **#7 Home 选中行左缘竖条**：选中行左缘出现一条很窄的亮色竖条，需要移除。保留选中底色、键盘焦点、点击/Enter，以及侧栏和标签各自的独立指示条。
2. **时间线提交主题的中文回退**：提交主题本来使用 Google Sans Code（等宽），中文只能靠系统 fallback。要求拉丁仍用既有 Google Sans Code、中文用随包的 Githux UI（Noto Sans SC 衍生），不使用 OS fallback，也不把拉丁塞进 UI 字族。
3. **标签胶囊更宽一点**：GitHub 标签徽标的左右内边距各加约 2 logical px；高度、对齐、状态/计数 chip、换行/截断与命中不变。

## 问题确认（改动前的可复现事实）

- `work_item_row::render` 在 `row.selected && row.show_selected_bar` 时额外画一个 `absolute/left_0/w(2.5px)/bg(accent)` 的子节点，只有 Home 传 `true`，全局 Issues/PR 与仓库列表都传 `false`。因此视觉上只有 Home 选中行有这条竖条。
- `assets/fonts/README.md` 与 2026-10-29 字体排查记录已确认：GPUI 0.3.10 的 Windows 后端在 `generate_font_fallbacks` 里用 `system_font_collection.GetFontSet()` 建映射，只认系统字体集合。因此把 `Githux UI` 列成 fallback 不能保证中文命中随包字体；`layout_line` 的每个 `FontRun` 才能显式指定 in-memory 字族。
- 提交主题渲染为 `div().truncate().font_family(mono).child(String)`，整串只有一个字族，中文必然走 DirectWrite 的系统 fallback。
- 标签胶囊：详情页 `label_chip` 使用 `.px_2()`（0.5rem=8px/侧，16px rem），列表行在其上覆盖 `.px_1()`（4px/侧）。

## 改动

- `src/ui/work_item_row.rs`：删除 `Row::show_selected_bar` 字段、选中竖条绘制与 `.relative()`（只服务于该绝对定位子节点），并同步五处调用点。选中状态仍由 `colors.active` 底色、标题/链接的 `focus_ring` 与既有键盘选中路径表达；行高、56px、点击/Enter、tooltip 与命中未变。列表行标签胶囊的覆盖内边距由 `.px_1()` 改为 `.px_1p5()`（6px/侧），17px 高度和 96px 上限不变。
- `src/ui/script_runs.rs`（新）：按字素簇边界的脚本切分，输出连续、非空、覆盖全串的字节区间；`Script::Ui` 覆盖汉字、假名、谚文、CJK/全角标点（含 Extension B+ 与 enclosed ideographic），其余保持 `Script::Code`。`runs()` 生成 `TextRun`，UI 区间用主题 `font_family`、其余用 `mono_family`；组合符、emoji 修饰符与 ZWJ 序列不会被拆开。
- `src/ui/detail_timeline/commit.rs`：提交主题改用 `StyledText::with_runs(script_runs::runs(...))`，字号/行高/原生截断/tooltip 仍来自外层元素。返回的 `TextRun` 每个只带一个字族，`layout_line` 因此为每个字族生成独立 `FontRun`。
- `src/ui/work_item_visuals.rs`：详情页 `label_chip` 内边距 `.px_2()` → `.px_2p5()`（10px/侧）。高度 `control_height(Sm)*0.78`、`rounded_full`、1px 描边、`max_w(240)`、状态/计数 chip 与 tooltip 不变。

## 验证

改动前先给出可复现事实（上面的字段/调用点/字体后台代码），随后：

- `src/ui/script_runs.rs` 单元测试：纯拉丁单 run、纯中文单 run、混排切分为 `fix(ui): `/`修复`/` timeline `/`的中文标题`、全角标点与谚文归 UI、组合符与 emoji ZWJ 序列不拆、runs 顺序与字族、空串无 run。
- `src/ui/home/row_tests.rs::selected_home_row_has_no_edge_marker_and_label_pills_gain_two_side_pixels`：读真实绘制帧的 `painted_quads`，断言选中行左缘没有任何窄于 4 device px 的 quad、`active` 底色覆盖整行左缘；再按真实 `bounds` 与同一文本系统 shaping 宽度断言 17px 高度与 6 logical px 侧内边距。
- `src/ui/work_item_visuals.rs::detail_label_chip_keeps_its_height_and_gains_two_side_pixels`：详情胶囊高度仍等于 `control_height(Sm)*0.78`，侧内边距为 10 logical px。
- `src/app/pages/reading_detail_tests.rs`（Windows 原生文本系统，`mod shaped_subject_fonts`）：把真实 `PlatformTextSystem` 包一层记录器，读回被渲染提交主题的 `LineLayout.runs`，逐 glyph 断言汉字/假名/Hangul/全角标点所在的 run 为 `Githux UI` 的 `FontId`、拉丁/ASCII 标点为 `Google Sans Code` 的 `FontId`，并断言两个 `FontId` 不同且两种脚本都出现。这是实际绘制的 shaping 结果（DirectWrite 真实选面），不是复制我方判定函数。
- `src/bin_support/timeline_commit_fixture.rs`：被截断的 fixture 提交主题改为 `docs: 描述 timeline 的中英文混排提交标题 …`，让长主题截断、tooltip 与本次混排共用同一真实 fixture。

已执行（本机 Windows，Rust 1.98.1，`node scripts/verify.mjs`）：

```sh
cargo fmt --all
cargo check --locked --all-targets        # ede28640 通过（合并 main 前）
cargo clippy --locked --all-targets -- -D warnings   # d0f29f6b、261c3064 通过
cargo test --locked --bin githux -- script_runs:: detail_label_chip selected_home_row_has_no_edge   # b96e82f5：8/9，胶囊高度断言按半像素对齐修正后通过
cargo test --locked --bin githux -- detail_label_chip            # c0bddd0b 通过
cargo test --locked --bin githux -- shaped_subject_fonts         # b0c060d9 通过（Windows 原生 DirectWrite）
cargo test --locked --bins --tests                               # 70914c2b / 7fa40739：1786 通过、1 失败
```

- 全量 Windows 测试与 PR CI（Linux）都在 `app::pages::home::tests::offline_miss_partial_and_refresh_replacement_are_distinct` 失败（Home 页面缓存刷新，未触及本任务文件）。该用例由独立的 `home-retry-verification` 会话负责根因与测试文件，本任务保持单一写入者、不修改它。上游 PR #153（`276531f`「Route Home and Feed retry fixture responses by endpoint」）修复后已合入 main，本分支随后合并该基线；合并后全量测试与 CI 以最新 head 为准。
- 合并 `origin/main`（`52ed464` 时间线引用跳转、`timeline-node-avatars` 等）时的真实冲突只在 `docs/issue-detail.md`、`src/ui/detail_timeline/commit.rs` 与 `src/app/pages/reading_detail_tests.rs`：保留 main 的引用段、bot 头像形状与新增回归，同时接入本次的按脚本 run 与本任务测试模块；合并后 fmt/clippy 重新通过。

未覆盖：本机 Windows 原生窗口截图未在本次窗口内取得（改动均为可用 `painted_quads`、真实 bounds 与真实 shaping `FontId` 断言的实际绘制结果）；macOS/Linux 未验证。
