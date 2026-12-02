# Code/Mono Font CJK Routing (Noto Sans SC via Bundled Githux UI)

- Date: 2026-12-03
- Task: `code-font-cjk` (#15)
- Branch: `fix/code-font-cjk`

## Root Cause

`GoogleSansCode.ttf` (v7.001, 674 glyphs) contains Latin, digits, and ASCII/code punctuation with zero CJK glyphs. On Windows, GPUI 0.3.10 resolves `FontFallbacks` only against the OS system font collection (`direct_write.rs::generate_font_fallbacks`), never the app's custom in-memory collection. Consequently, any code/mono surface that only set `.font_family(theme.mono_family)` fell back to Windows system fonts (e.g., Microsoft YaHei) for Chinese characters and CJK punctuation, as observed in PR diff views of `LESSONS.md`.

## Approach & License / Binary Size

Rather than merging Noto Sans SC into a second derivative TTF (which would duplicate ~40 MiB of static CJK faces and add new OFL derivative artifacts/notices), all code/mono surfaces now share explicit script-based run splitting in `src/ui/script_runs.rs`:

- Latin, digits, ASCII/code punctuation, and symbols covered by `Google Sans Code` stay on `theme.mono_family` (`Google Sans Code`).
- Han ideographs, kana, Hangul (including compatibility jamo), CJK symbols/punctuation, small form variants (`U+FE50..=U+FE6F`), and fullwidth forms route to the already-bundled `Githux UI` family (OFL derivative of Noto Sans SC 2.004-H2 with verified identical outlines, 0 extra binary bytes, no new license/notice files).
- Pure-ASCII/code lines take a zero-overhead fast path with no extra runs or overrides.

## Audited Mono Surfaces

- **Shared plumbing (`src/ui/script_runs.rs`)**:
  - Added `styled_code(text, highlights)` splitting sorted `HighlightStyle` spans at script boundaries and attaching `StyledText::with_font_family_overrides` for `Script::Ui` runs, preserving syntax colors, bold/italic/strikethrough, word-diff fills, selection backgrounds, wrapping, and `TextLayout` hit-testing.
  - Added `code_runs(text, base, color, ui)` preserving `Font` weight/style/features for direct `layout_line` measurement.
  - Added `split_mono_runs(text, runs, mono, ui)` for already-constructed `Vec<TextRun>` streams (splitting only `mono` runs while leaving prose runs untouched).
  - Extended `script_of` to cover `U+3100..=U+31FF` (including Hangul compatibility jamo and CJK strokes) and `U+FE50..=U+FE6F` (CJK small form variants).
- **Source code viewer (`src/ui/reader/source.rs`)**: `SourceView::row` uses `styled_code` (preserving syntax spans and selection); `widest_line` uses `code_runs` so horizontal scroll width measurement matches painted advances.
- **PR diff viewer (`src/ui/pr_files/selection.rs`, `src/ui/pr_files/diff.rs`)**: `FilesView::selectable_text` uses `styled_code` (covering diff body lines with syntax + changed-word + selection highlights in both unwrapped and wrapped modes, plus current/previous file path headers); non-code diff rows (`RowKind::Header` hunk headers and `RowKind::Note`) use `styled_code`. Diff sash geometry untouched.
- **Markdown reader (`src/ui/reader/markdown/inline.rs`, `src/ui/reader/markdown/document.rs`)**: `inline::runs` splits mono runs via `split_mono_runs` (covering both inline code/math spans inside paragraphs and fenced code blocks with syntax highlights, preserving inline code pills, wrapping, and selection); `Block::Math`, `Block::Html`, and fenced language labels use `styled_code`.
- **Commit timeline (`src/ui/detail_timeline/commit.rs`)**: already uses `script_runs::runs`; timeline logic untouched.
- **PR conversation (`src/app/pages/pull_request.rs`)**: `base_label` and `head_label` branch chips use `styled_code`.
- **Profile README header (`src/ui/profile/render.rs`)**: `identity` mono label uses `styled_code`.
- **Pure-ASCII mono surfaces (verified no CJK content)**: line numbers, `#number` issue/PR badges, `+add/-del` diffstats, 7-char hex `short_sha`, and single-letter file status badges.
- **SVG reader (`src/content/images/decode.rs`)**: `resvg`/`fontdb` loads only bundled `Githux UI` + `Google Sans Code` with system font scanning disabled, so SVG monospace already falls back to bundled `Githux UI`.

## Verification

All Cargo commands executed via `scripts/verify.mjs` under the shared Windows build mutex (`Local\Githux-Cargo-20261029`):

- `cargo fmt --all -- --check` (`run 4be5580a`, running 45.2s, slot wait 0ms): exit 0.
- `cargo clippy --locked --all-targets -- -D warnings` (`run ce5a22f5`, running 175.4s, slot wait 95.2s): exit 0 across bin, tests, and all examples.
- `cargo test --locked --bins --tests` (`run bb32ef69`, running 138.2s, slot wait 177.9s): 1,869 passed, 0 failed, 9 ignored, including:
  - 11 cross-platform unit tests in `ui::script_runs::tests` (script splitting, small-form punctuation/Hangul jamo, highlight splitting across script boundaries with syntax+selection, `split_mono_runs`, `code_runs`).
  - 4 real Windows GPUI DirectWrite shaping tests in `app::pages::tests::reading_detail_tests::shaped_subject_fonts` (`RecordingTextSystem` over `gpui_platform::current_platform(false).text_system()`, asserting every CJK glyph resolves to bundled `Githux UI` with matching `glyph_for_char` and non-zero `GlyphId`, and every Latin/code glyph resolves to `Google Sans Code`):
    - `source_viewer_shapes_mixed_chinese_and_syntax_spans_with_bundled_faces`
    - `markdown_inline_fenced_and_math_shape_mixed_chinese_with_bundled_faces`
    - `files_changed_diff_paths_hunk_headers_and_body_shape_chinese_with_bundled_faces` (current/renamed paths, hunk header, diff context/addition in unwrapped and wrapped modes, plus selection/copy)
    - `mixed_commit_subject_paints_latin_with_code_and_chinese_with_ui_family`

## Boundaries

- Real Windows DirectWrite shaping evidence covers `SourceView`, `MarkdownView` (inline code, fenced code, math), `FilesView` (paths, hunk headers, unwrapped/wrapped diff body, selection/copy), and commit timeline via `gpui_platform::current_platform(false).text_system()`.
- Live interactive window visual inspection and macOS/Linux native shaping are not claimed by Windows test runs; owner performs final integrated visual acceptance on `main`.
