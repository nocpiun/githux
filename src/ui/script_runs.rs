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

use gpui::{Hsla, SharedString, TextRun};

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
        let script = cluster
            .chars()
            .next()
            .map_or(Script::Code, |base| script_of(base));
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
    split(text)
        .into_iter()
        .map(|(range, script)| TextRun {
            len: range.len(),
            font: gpui::font(match script {
                Script::Ui => ui.clone(),
                Script::Code => mono.clone(),
            }),
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        })
        .collect()
}

/// Whether this character belongs to a CJK script (including its punctuation and fullwidth
/// forms). Private-use and emoji characters stay in the code run; unsupported code characters
/// still use the platform fallback as before.
pub(crate) fn script_of(ch: char) -> Script {
    match ch as u32 {
        0x2E80..=0x2FFF     // CJK radicals, Kangxi radicals, ideographic description
        | 0x3000..=0x303F   // CJK symbols and punctuation
        | 0x3040..=0x30FF   // Hiragana and Katakana
        | 0x3100..=0x312F   // Bopomofo
        | 0x31A0..=0x31BF   // Bopomofo extended
        | 0x31F0..=0x31FF   // Katakana phonetic extensions
        | 0x3200..=0x33FF   // Enclosed CJK letters and months, CJK compatibility
        | 0x3400..=0x4DBF   // CJK unified ideographs extension A
        | 0x4E00..=0x9FFF   // CJK unified ideographs
        | 0xA960..=0xA97F   // Hangul Jamo extended-A
        | 0xAC00..=0xD7AF   // Hangul syllables
        | 0xF900..=0xFAFF   // CJK compatibility ideographs
        | 0xFE10..=0xFE1F   // Vertical forms
        | 0xFE30..=0xFE4F   // CJK compatibility forms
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
}
