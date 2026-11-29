use crate::github::pr_files::patch::{Row, RowKind};
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;

const MAX_EDIT_LINES: usize = 8;
const MAX_WORD_BYTES: usize = 512;
const MAX_TOKENS: usize = 48;

/// Pair only short, balanced deletion/addition blocks within a hunk. An
/// unequal block has no unambiguous correspondence between its lines.
pub(super) fn changed_words(rows: &[Row], index: usize) -> Vec<Range<usize>> {
    let kind = rows[index].kind;
    if !matches!(kind, RowKind::Addition | RowKind::Deletion) {
        return Vec::new();
    }
    let start = index.saturating_sub(2 * MAX_EDIT_LINES);
    let end = (index + 2 * MAX_EDIT_LINES + 1).min(rows.len());
    let is_edit = |row: &Row| matches!(row.kind, RowKind::Addition | RowKind::Deletion);
    let first = (start..index)
        .rev()
        .find(|&i| !is_edit(&rows[i]))
        .map_or(start, |i| i + 1);
    let last = (index + 1..end)
        .find(|&i| !is_edit(&rows[i]))
        .unwrap_or(end);
    let block = &rows[first..last];
    let split = block.len() / 2;
    if split == 0
        || split > MAX_EDIT_LINES
        || block.len() != split * 2
        || !block[..split]
            .iter()
            .all(|row| row.kind == RowKind::Deletion)
        || !block[split..]
            .iter()
            .all(|row| row.kind == RowKind::Addition)
    {
        return Vec::new();
    }
    let other = if kind == RowKind::Deletion {
        index + split
    } else {
        index - split
    };
    unmatched(&rows[index].text, &rows[other].text)
}

fn unmatched(text: &str, other: &str) -> Vec<Range<usize>> {
    if text.len().max(other.len()) > MAX_WORD_BYTES || text == other {
        return Vec::new();
    }
    let left: Vec<_> = text
        .split_word_bound_indices()
        .take(MAX_TOKENS + 1)
        .collect();
    let right: Vec<_> = other.split_word_bounds().take(MAX_TOKENS + 1).collect();
    if left.len().max(right.len()) > MAX_TOKENS {
        return Vec::new();
    }
    let mut lengths = [[0_u8; MAX_TOKENS + 1]; MAX_TOKENS + 1];
    for i in (0..left.len()).rev() {
        for j in (0..right.len()).rev() {
            lengths[i][j] = if left[i].1 == right[j] {
                lengths[i + 1][j + 1] + 1
            } else {
                lengths[i + 1][j].max(lengths[i][j + 1])
            };
        }
    }
    // Require shared word content, so similarly indented unrelated lines
    // don't receive emphasis just for sharing whitespace or punctuation.
    let mut shared_word = false;
    let mut changed: Vec<Range<usize>> = Vec::new();
    let (mut i, mut j) = (0, 0);
    while i < left.len() {
        let (start, token) = left[i];
        if right.get(j) == Some(&token) {
            shared_word |= token.chars().any(char::is_alphanumeric);
            i += 1;
            j += 1;
        } else if j < right.len() && lengths[i][j + 1] > lengths[i + 1][j] {
            j += 1;
        } else {
            let end = start + token.len();
            if let Some(last) = changed.last_mut().filter(|last| last.end == start) {
                last.end = end;
            } else {
                changed.push(start..end);
            }
            i += 1;
        }
    }
    if shared_word { changed } else { Vec::new() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_changed_words_are_bounded_and_keep_unchanged_words() {
        let text = "let café = 10 + 30;";
        let changed = unmatched(text, "let café = 20 + 40;");
        assert_eq!(
            changed
                .into_iter()
                .map(|range| &text[range])
                .collect::<Vec<_>>(),
            ["10", "30"]
        );
        assert!(unmatched("    old();", "    new();").is_empty());
        assert!(unmatched(&"word ".repeat(25), "word two").is_empty());
        assert!(unmatched(&"word".repeat(129), "word two").is_empty());
    }
}
