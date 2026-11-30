//! Bounded unified patch segments from the pull request files endpoint.

use std::sync::Arc;

const MAX_PATCH_BYTES: usize = 256 * 1024;
const MAX_PATCH_ROWS: usize = 8_000;
pub(super) const MAX_LINE_BYTES: usize = 8 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowKind {
    Header,
    Context,
    Addition,
    Deletion,
    Note,
    Gap(Gap),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Direction {
    Down,
    Up,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Gap {
    pub id: usize,
    pub old_start: u64,
    pub new_start: u64,
    pub new_end: Option<u64>,
}

impl Gap {
    pub(crate) fn directions(self) -> &'static [Direction] {
        match (self.id, self.new_end) {
            (_, None) => &[Direction::Down],
            (0, Some(_)) => &[Direction::Up],
            _ => &[Direction::Down, Direction::Up],
        }
    }

    pub(super) fn row(self) -> Row {
        Row {
            kind: RowKind::Gap(self),
            old: None,
            new: None,
            text: String::new(),
        }
    }
}

impl RowKind {
    pub fn prefix(self) -> &'static str {
        match self {
            Self::Addition => "+",
            Self::Deletion => "-",
            Self::Context => " ",
            Self::Header | Self::Note | Self::Gap(_) => "",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub kind: RowKind,
    pub old: Option<u64>,
    pub new: Option<u64>,
    pub text: String,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Patch {
    Unavailable,
    Text { rows: Arc<Vec<Row>>, partial: bool },
}

#[derive(Debug)]
struct Range {
    start: u64,
    end: u64,
}

impl Range {
    fn parse(value: &str) -> Option<Self> {
        let (start, count) = value.split_once(',').unwrap_or((value, "1"));
        let start: u64 = start.parse().ok()?;
        let count: u64 = count.parse().ok()?;
        if start == 0 && count != 0 {
            return None;
        }
        Some(Self {
            start,
            end: start.checked_add(count)?,
        })
    }

    fn bounds(&self) -> Option<(u64, u64)> {
        // A zero-count range names the preceding line (zero at the start).
        let shift = u64::from(!self.has_lines());
        Some((self.start.checked_add(shift)?, self.end.checked_add(shift)?))
    }

    fn advance(&mut self) -> u64 {
        let line = self.start;
        self.start += 1;
        line
    }

    fn has_lines(&self) -> bool {
        self.start < self.end
    }
}

#[derive(Debug)]
struct Hunk {
    old: Range,
    new: Range,
}

impl Hunk {
    fn parse(line: &str) -> Option<Self> {
        let mut fields = line.split_ascii_whitespace();
        if fields.next()? != "@@" {
            return None;
        }
        let old = Range::parse(fields.next()?.strip_prefix('-')?)?;
        let new = Range::parse(fields.next()?.strip_prefix('+')?)?;
        (fields.next()? == "@@").then_some(Self { old, new })
    }

    fn complete(&self) -> bool {
        !self.old.has_lines() && !self.new.has_lines()
    }
}

impl Patch {
    pub(super) fn add_gaps(&mut self) {
        let Self::Text { rows, partial } = self else {
            return;
        };
        if *partial {
            return;
        }
        let mut gaps = Vec::new();
        let (mut old, mut new) = (1_u64, 1_u64);
        for (index, row) in rows
            .iter()
            .enumerate()
            .filter(|(_, row)| row.kind == RowKind::Header)
        {
            let hunk = Hunk::parse(&row.text).expect("parsed hunk header");
            let next = hunk.old.bounds().zip(hunk.new.bounds());
            let Some(((_, old_end), (new_start, new_end))) =
                next.filter(|((old_start, _), (new_start, _))| {
                    old_start
                        .checked_sub(old)
                        .is_some_and(|len| Some(len) == new_start.checked_sub(new))
                })
            else {
                *partial = true;
                return;
            };
            if new < new_start {
                gaps.push((
                    index,
                    Gap {
                        id: index,
                        old_start: old,
                        new_start: new,
                        new_end: Some(new_start),
                    },
                ));
            }
            (old, new) = (old_end, new_end);
        }
        let tail = Gap {
            id: rows.len(),
            old_start: old,
            new_start: new,
            new_end: None,
        };
        let rows = Arc::make_mut(rows);
        let mut gaps = gaps.into_iter().peekable();
        let original = std::mem::take(rows);
        rows.reserve(original.len() + gaps.len() + 1);
        for (index, row) in original.into_iter().enumerate() {
            if gaps.peek().is_some_and(|(position, _)| *position == index) {
                rows.push(gaps.next().expect("gap at this position").1.row());
            }
            rows.push(row);
        }
        rows.push(tail.row());
    }

    pub(super) fn from_api(patch: Option<&str>, additions: u64, deletions: u64) -> Self {
        let Some(patch) = patch.filter(|patch| !patch.is_empty()) else {
            return Self::Unavailable;
        };
        let mut rows = Vec::new();
        let mut hunk: Option<Hunk> = None;
        let mut seen_additions = 0;
        let mut seen_deletions = 0;
        let mut bytes = 0;
        let mut partial = false;
        let mut can_have_note = false;
        for line in patch.split_terminator('\n') {
            bytes += line.len() + 1;
            if bytes > MAX_PATCH_BYTES
                || rows.len() == MAX_PATCH_ROWS
                || line.len() > MAX_LINE_BYTES
            {
                partial = true;
                break;
            }
            let (kind, old, new, text) = if line.starts_with("@@") {
                let Some(next) = Hunk::parse(line) else {
                    partial = true;
                    break;
                };
                partial |= hunk.as_ref().is_some_and(|previous| !previous.complete());
                hunk = Some(next);
                (RowKind::Header, None, None, line)
            } else if let Some(hunk) = hunk.as_mut() {
                match line.as_bytes().first() {
                    Some(b' ') if hunk.old.has_lines() && hunk.new.has_lines() => (
                        RowKind::Context,
                        Some(hunk.old.advance()),
                        Some(hunk.new.advance()),
                        &line[1..],
                    ),
                    Some(b'+') if hunk.new.has_lines() => {
                        seen_additions += 1;
                        (
                            RowKind::Addition,
                            None,
                            Some(hunk.new.advance()),
                            &line[1..],
                        )
                    }
                    Some(b'-') if hunk.old.has_lines() => {
                        seen_deletions += 1;
                        (
                            RowKind::Deletion,
                            Some(hunk.old.advance()),
                            None,
                            &line[1..],
                        )
                    }
                    Some(b'\\') if can_have_note && line == "\\ No newline at end of file" => {
                        (RowKind::Note, None, None, line)
                    }
                    _ => {
                        partial = true;
                        break;
                    }
                }
            } else {
                partial = true;
                break;
            };
            can_have_note = matches!(
                kind,
                RowKind::Context | RowKind::Addition | RowKind::Deletion
            );
            rows.push(Row {
                kind,
                old,
                new,
                text: text.to_owned(),
            });
        }
        partial |= hunk.is_none_or(|hunk| !hunk.complete())
            || seen_additions != additions
            || seen_deletions != deletions;
        Self::Text {
            rows: Arc::new(rows),
            partial,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_changed_zero_count_hunks_leave_exact_gaps_and_reject_overlaps() {
        let mut patch = Patch::from_api(
            Some("@@ -2,0 +3 @@\n+inserted\n@@ -5 +5,0 @@\n-deleted"),
            1,
            1,
        );
        patch.add_gaps();
        let Patch::Text {
            rows,
            partial: false,
        } = patch
        else {
            panic!("expected complete text")
        };
        let gaps = rows
            .iter()
            .filter_map(|row| match row.kind {
                RowKind::Gap(gap) => Some((gap.old_start, gap.new_start, gap.new_end)),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(gaps, [(1, 1, Some(3)), (3, 4, Some(6)), (6, 6, None)]);

        let mut patch = Patch::from_api(
            Some("@@ -3 +3 @@\n-before\n+after\n@@ -3 +3 @@\n-before\n+after"),
            2,
            2,
        );
        patch.add_gaps();
        assert!(
            matches!(patch, Patch::Text { rows, partial: true } if rows.iter().all(|row| !matches!(row.kind, RowKind::Gap(_))))
        );
    }

    #[test]
    fn files_changed_preserves_complete_rows_before_a_local_patch_limit() {
        let patch = format!(
            "@@ -0,0 +1,2 @@\n+visible\n+{}",
            "🧪".repeat(MAX_LINE_BYTES)
        );
        let Patch::Text {
            rows,
            partial: true,
        } = Patch::from_api(Some(&patch), 2, 0)
        else {
            panic!("expected partial patch");
        };
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1].text, "visible");
        assert_eq!(rows[1].new, Some(1));
    }
}
