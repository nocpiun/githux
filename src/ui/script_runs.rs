//! Explicit per-script font runs for text that mixes Latin and Chinese.
//!
//! GPUI on Windows resolves `FontFallbacks` against the system font collection, so naming the
//! bundled `Githux UI` family as a fallback still lets DirectWrite pick whatever OS face covers
//! Han characters. Text that is meant to be code (Google Sans Code) but may contain Chinese
//! therefore has to be split into explicit runs: the code family keeps Latin, digits and ASCII
//! punctuation, and the bundled UI family renders Han, kana, Hangul and CJK punctuation.
//!
//! Splitting happens only on grapheme-cluster boundaries, so combining marks, emoji modifiers and
//! ZWJ sequences never get separated from their base character and shaped twice.

use std::ops::Range;

use gpui::{Font, HighlightStyle, Hsla, SharedString, StyledText, TextRun};

/// Bundled private UI font family name (Noto Sans SC OFL derivative, registered in
/// `platform::fonts::register`). Kept here as a constant so standalone example/test assemblies
/// that mount `ui::reader` or `ui::pr_files` without `crate::platform` resolve the same name.
pub(crate) const BUNDLED_UI_FAMILY: &str = "Githux UI";

pub(crate) fn ui_family() -> SharedString {
    SharedString::from(BUNDLED_UI_FAMILY)
}

/// Which family a run must be shaped with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Script {
    /// Latin, digits, ASCII punctuation and other non-CJK text; shaped with the code family.
    Code,
    /// Han, kana, Hangul and CJK/fullwidth punctuation; shaped with the bundled UI family.
    Ui,
}

/// Split `text` into non-empty, ordered byte ranges of one script each.
///
/// The ranges cover the whole string without gaps. A range never starts inside a grapheme
/// cluster: its script is taken from the cluster's base character.
pub(crate) fn split(text: &str) -> Vec<(Range<usize>, Script)> {
    use unicode_segmentation::UnicodeSegmentation;

    let mut ranges: Vec<(Range<usize>, Script)> = Vec::new();
    let mut current: Option<(usize, Script)> = None;
    for (start, cluster) in text.grapheme_indices(true) {
        let script = cluster.chars().next().map_or(Script::Code, script_of);
        match current {
            Some((_, run_script)) if run_script == script => {}
            Some((run_start, run_script)) => {
                ranges.push((run_start..start, run_script));
                current = Some((start, script));
            }
            None => current = Some((start, script)),
        }
    }
    if let Some((start, script)) = current {
        ranges.push((start..text.len(), script));
    }
    ranges
}

/// `Google Sans Code` for Latin/code text and the bundled UI family for CJK text.
///
/// The resulting runs are meant for `StyledText::with_runs`; font size, line height and
/// truncation still come from the surrounding element's text style.
pub(crate) fn runs(
    text: &str,
    ui: &SharedString,
    mono: &SharedString,
    color: Hsla,
) -> Vec<TextRun> {
    code_runs(text, gpui::font(mono.clone()), color, ui)
}

/// Split `text` into explicit `TextRun`s using `base` for code/Latin runs and the bundled UI
/// family (preserving `base`'s weight, style and features) for CJK runs.
pub(crate) fn code_runs(text: &str, base: Font, color: Hsla, ui: &SharedString) -> Vec<TextRun> {
    split(text)
        .into_iter()
        .map(|(range, script)| TextRun {
            len: range.len(),
            font: match script {
                Script::Ui => Font {
                    family: ui.clone(),
                    ..base.clone()
                },
                Script::Code => base.clone(),
            },
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        })
        .collect()
}

/// Split already-built `runs` over `text` wherever a run requests `mono` and contains CJK text,
/// replacing only the CJK sub-ranges with `ui` while preserving weight, style, color, background
/// and decorations. Non-`mono` runs and pure-code runs are passed through untouched.
pub(crate) fn split_mono_runs(
    text: &str,
    runs: Vec<TextRun>,
    mono: &SharedString,
    ui: &SharedString,
) -> Vec<TextRun> {
    let mut out = Vec::with_capacity(runs.len());
    let mut offset: usize = 0;
    for run in runs {
        let len = run.len;
        let end = offset.saturating_add(len).min(text.len());
        if run.font.family == *mono && offset < end {
            let slice = &text[offset..end];
            let scripts = split(slice);
            if scripts.iter().any(|(_, script)| *script == Script::Ui) {
                for (sub, script) in scripts {
                    let mut piece = run.clone();
                    piece.len = sub.len();
                    if script == Script::Ui {
                        piece.font.family = ui.clone();
                    }
                    out.push(piece);
                }
                offset = end;
                continue;
            }
        }
        out.push(run);
        offset = end;
    }
    out
}

/// Build a [`StyledText`] for a code/mono surface so CJK characters shape with the bundled
/// `Githux UI` family while Latin/code characters keep the surrounding element's mono family.
///
/// Any `highlights` (syntax spans, word-diff fills, selection backgrounds) are split at script
/// boundaries so GPUI's per-run font family overrides apply to every CJK piece without losing
/// color, weight, italic, strikethrough or selection styling. Pure-code text takes a fast path
/// with no extra runs or overrides.
pub(crate) fn styled_code(
    text: impl Into<SharedString>,
    highlights: impl IntoIterator<Item = (Range<usize>, HighlightStyle)>,
) -> StyledText {
    let text: SharedString = text.into();
    let highlights: Vec<(Range<usize>, HighlightStyle)> = highlights.into_iter().collect();
    let scripts = split(&text);
    if !scripts.iter().any(|(_, script)| *script == Script::Ui) {
        return if highlights.is_empty() {
            StyledText::new(text)
        } else {
            StyledText::new(text).with_highlights(highlights)
        };
    }
    let split_highlights = split_highlights_by_scripts(text.len(), &highlights, &scripts);
    let ui = ui_family();
    let overrides = scripts
        .into_iter()
        .filter_map(|(range, script)| (script == Script::Ui).then(|| (range, ui.clone())))
        .collect::<Vec<_>>();
    StyledText::new(text)
        .with_highlights(split_highlights)
        .with_font_family_overrides(overrides)
}

/// Partition `0..len` so every emitted `(range, HighlightStyle)` is contiguous, non-empty, and
/// contained inside a single script range. `highlights` must be sorted and non-overlapping.
fn split_highlights_by_scripts(
    len: usize,
    highlights: &[(Range<usize>, HighlightStyle)],
    scripts: &[(Range<usize>, Script)],
) -> Vec<(Range<usize>, HighlightStyle)> {
    let mut out = Vec::with_capacity(highlights.len() + scripts.len());
    let mut hi = 0;
    for (script_range, _) in scripts {
        let mut pos = script_range.start;
        let end = script_range.end;
        while hi < highlights.len() && highlights[hi].0.end <= pos {
            hi += 1;
        }
        let mut scan = hi;
        while pos < end {
            if let Some((h_range, h_style)) = highlights.get(scan) {
                if h_range.start >= end {
                    out.push((pos..end, HighlightStyle::default()));
                    pos = end;
                } else if h_range.start > pos {
                    let stop = h_range.start.min(end);
                    out.push((pos..stop, HighlightStyle::default()));
                    pos = stop;
                } else {
                    let stop = h_range.end.min(end);
                    if stop > pos {
                        out.push((pos..stop, *h_style));
                        pos = stop;
                    }
                    if h_range.end <= end {
                        scan += 1;
                    }
                }
            } else {
                out.push((pos..end, HighlightStyle::default()));
                pos = end;
            }
        }
        hi = scan;
    }
    debug_assert_eq!(out.iter().map(|(r, _)| r.len()).sum::<usize>(), len);
    out
}

/// Whether this character belongs to a CJK script (including its punctuation and fullwidth
/// forms). Private-use and emoji characters stay in the code run; unsupported code characters
/// still use the platform fallback as before.
pub(crate) fn script_of(ch: char) -> Script {
    match ch as u32 {
        0x2E80..=0x2FFF     // CJK radicals, Kangxi radicals, ideographic description
        | 0x3000..=0x303F   // CJK symbols and punctuation
        | 0x3040..=0x30FF   // Hiragana and Katakana
        | 0x3100..=0x31FF   // Bopomofo, Hangul compatibility jamo, Kanbun, CJK strokes, Katakana ext
        | 0x3200..=0x33FF   // Enclosed CJK letters and months, CJK compatibility
        | 0x3400..=0x4DBF   // CJK unified ideographs extension A
        | 0x4E00..=0x9FFF   // CJK unified ideographs
        | 0xA960..=0xA97F   // Hangul Jamo extended-A
        | 0xAC00..=0xD7AF   // Hangul syllables
        | 0xF900..=0xFAFF   // CJK compatibility ideographs
        | 0xFE10..=0xFE1F   // Vertical forms
        | 0xFE30..=0xFE4F   // CJK compatibility forms
        | 0xFE50..=0xFE6F   // Small form variants (CJK small punctuation)
        | 0xFF00..=0xFFEF   // Halfwidth and fullwidth forms
        | 0x1F200..=0x1F2FF // Enclosed ideographic supplement
        | 0x20000..=0x3FFFF // CJK unified ideographs extension B and later
        => Script::Ui,
        _ => Script::Code,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(text: &str) -> Vec<(Range<usize>, Script)> {
        split(text)
    }

    #[test]
    fn latin_only_text_stays_one_code_run() {
        assert_eq!(
            kinds("fix(ui): keep `home` rows"),
            vec![(0..25, Script::Code)]
        );
    }

    #[test]
    fn chinese_only_text_stays_one_ui_run() {
        let text = "修复终端筛选：完成";
        assert_eq!(kinds(text), vec![(0..text.len(), Script::Ui)]);
    }

    #[test]
    fn mixed_subject_splits_on_script_boundaries_with_full_coverage() {
        let text = "fix(ui): 修复 timeline 的中文标题";
        let ranges = kinds(text);
        assert_eq!(
            ranges,
            vec![
                (0..9, Script::Code),
                (9..15, Script::Ui),
                (15..25, Script::Code),
                (25..40, Script::Ui),
            ]
        );
        let mut next = 0;
        for (range, _) in &ranges {
            assert_eq!(range.start, next, "ranges must be contiguous");
            assert!(range.end > range.start, "ranges must be non-empty");
            assert!(text.is_char_boundary(range.start));
            assert!(text.is_char_boundary(range.end));
            next = range.end;
        }
        assert_eq!(next, text.len());
        assert_eq!(&text[ranges[0].0.clone()], "fix(ui): ");
        assert_eq!(&text[ranges[1].0.clone()], "修复");
        assert_eq!(&text[ranges[2].0.clone()], " timeline ");
        assert_eq!(&text[ranges[3].0.clone()], "的中文标题");
    }

    #[test]
    fn fullwidth_punctuation_and_hangul_follow_the_cjk_family() {
        let text = "更新：API（接口）、한글!";
        assert_eq!(
            kinds(text),
            vec![
                (0..9, Script::Ui),
                (9..12, Script::Code),
                (12..33, Script::Ui),
                (33..34, Script::Code),
            ]
        );
    }

    #[test]
    fn combining_marks_and_emoji_sequences_never_start_their_own_run() {
        // `a` + combining acute stays one code cluster; the emoji ZWJ sequence stays code.
        let text = "e\u{301}moji 👩\u{200d}💻 修复";
        let ranges = kinds(text);
        assert_eq!(&text[ranges[0].0.clone()], "e\u{301}moji 👩\u{200d}💻 ");
        assert_eq!(ranges[0].1, Script::Code);
        assert_eq!(&text[ranges[1].0.clone()], "修复");
        assert_eq!(ranges[1].1, Script::Ui);
    }

    #[test]
    fn runs_carry_the_requested_families_in_order() {
        let ui = SharedString::from("Githux UI");
        let mono = SharedString::from("Google Sans Code");
        let text = "fix: 修复";
        let runs = runs(text, &ui, &mono, Hsla::default());
        assert_eq!(runs.len(), 2);
        assert_eq!(runs.iter().map(|run| run.len).sum::<usize>(), text.len());
        assert_eq!(runs[0].font.family.as_ref(), "Google Sans Code");
        assert_eq!(runs[1].font.family.as_ref(), "Githux UI");
    }

    #[test]
    fn empty_text_has_no_runs() {
        assert!(kinds("").is_empty());
    }

    #[test]
    fn small_form_punctuation_and_hangul_jamo_use_ui_script() {
        let text = "a﹐bㄱc";
        assert_eq!(
            kinds(text),
            vec![
                (0..1, Script::Code),
                (1..4, Script::Ui),
                (4..5, Script::Code),
                (5..8, Script::Ui),
                (8..9, Script::Code),
            ]
        );
    }

    #[test]
    fn split_highlights_preserves_syntax_and_selection_across_script_boundaries() {
        let text = "let 标题 = \"中文：测试，完成！\";";
        let keyword = HighlightStyle {
            font_weight: Some(gpui::FontWeight::SEMIBOLD),
            ..HighlightStyle::default()
        };
        let string = HighlightStyle {
            color: Some(gpui::hsla(0.3, 0.5, 0.5, 1.0)),
            ..HighlightStyle::default()
        };
        let selected_string = HighlightStyle {
            background_color: Some(gpui::hsla(0.6, 0.5, 0.5, 0.3)),
            ..string
        };
        let quote_start = text.find('"').unwrap();
        let mid_cjk = text.find('：').unwrap();
        let quote_end = text.rfind('"').unwrap() + 1;
        let highlights = vec![
            (0..3, keyword),
            (quote_start..mid_cjk, string),
            (mid_cjk..quote_end, selected_string),
        ];
        let scripts = split(text);
        let pieces = split_highlights_by_scripts(text.len(), &highlights, &scripts);

        assert_eq!(
            pieces.iter().map(|(r, _)| r.len()).sum::<usize>(),
            text.len()
        );
        let mut cursor = 0;
        for (range, _) in &pieces {
            assert_eq!(range.start, cursor);
            assert!(range.end > range.start);
            cursor = range.end;
            // Every piece must lie strictly inside a single script range.
            assert!(
                scripts
                    .iter()
                    .any(|(sr, _)| range.start >= sr.start && range.end <= sr.end),
                "piece {range:?} ({:?}) crossed a script boundary",
                &text[range.clone()]
            );
        }
        // Opening quote stays Code with string color; Chinese inside quotes stays Ui with string
        // color and selection background where selected.
        let quote_piece = pieces
            .iter()
            .find(|(r, _)| r.start == quote_start)
            .expect("opening quote piece");
        assert_eq!(&text[quote_piece.0.clone()], "\"");
        assert_eq!(quote_piece.1.color, string.color);

        let selected_cjk = pieces
            .iter()
            .find(|(r, _)| r.start == mid_cjk)
            .expect("selected CJK piece");
        assert_eq!(&text[selected_cjk.0.clone()], "：测试，完成！");
        assert_eq!(selected_cjk.1.color, string.color);
        assert_eq!(
            selected_cjk.1.background_color,
            selected_string.background_color
        );
    }

    #[test]
    fn split_mono_runs_splits_only_code_runs_and_preserves_style() {
        let ui = SharedString::from("Githux UI");
        let mono = SharedString::from("Google Sans Code");
        let prose_text = "说明 ";
        let code_text = "fn 修复(x: &str) -> \"完成！\"";
        let full = format!("{prose_text}{code_text}");
        let code_color = gpui::hsla(0.1, 0.6, 0.5, 1.0);
        let code_font = Font {
            family: mono.clone(),
            weight: gpui::FontWeight::BOLD,
            style: gpui::FontStyle::Italic,
            ..Default::default()
        };
        let input = vec![
            TextRun {
                len: prose_text.len(),
                font: gpui::font(ui.clone()),
                color: Hsla::default(),
                background_color: None,
                underline: None,
                strikethrough: None,
            },
            TextRun {
                len: code_text.len(),
                font: code_font,
                color: code_color,
                background_color: None,
                underline: None,
                strikethrough: None,
            },
        ];
        let out = split_mono_runs(&full, input, &mono, &ui);
        assert_eq!(out.iter().map(|r| r.len).sum::<usize>(), full.len());
        // First run is untouched prose.
        assert_eq!(out[0].len, prose_text.len());
        assert_eq!(out[0].font.family, ui);
        // Subsequent runs are split from code_text with weight/style/color preserved.
        let mut offset = prose_text.len();
        let mut saw_code = false;
        let mut saw_ui = false;
        for run in &out[1..] {
            let slice = &full[offset..offset + run.len];
            assert_eq!(run.font.weight, gpui::FontWeight::BOLD);
            assert_eq!(run.font.style, gpui::FontStyle::Italic);
            assert_eq!(run.color, code_color);
            let expected_script = split(slice)[0].1;
            match expected_script {
                Script::Code => {
                    assert_eq!(run.font.family, mono);
                    saw_code = true;
                }
                Script::Ui => {
                    assert_eq!(run.font.family, ui);
                    saw_ui = true;
                }
            }
            offset += run.len;
        }
        assert!(saw_code && saw_ui);
    }

    #[test]
    fn code_runs_preserves_font_weight_and_style() {
        let ui = SharedString::from("Githux UI");
        let base = Font {
            family: SharedString::from("Google Sans Code"),
            weight: gpui::FontWeight::SEMIBOLD,
            style: gpui::FontStyle::Italic,
            ..Default::default()
        };
        let runs = code_runs("let 中文 = 1;", base, Hsla::default(), &ui);
        assert_eq!(runs.len(), 3);
        for run in &runs {
            assert_eq!(run.font.weight, gpui::FontWeight::SEMIBOLD);
            assert_eq!(run.font.style, gpui::FontStyle::Italic);
        }
        assert_eq!(runs[0].font.family.as_ref(), "Google Sans Code");
        assert_eq!(runs[1].font.family.as_ref(), "Githux UI");
        assert_eq!(runs[2].font.family.as_ref(), "Google Sans Code");
    }
}
