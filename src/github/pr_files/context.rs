//! Read and validate the postimage of a complete PR file patch.

use super::patch::{Direction, Gap, MAX_LINE_BYTES, Row, RowKind};
use crate::domain::blob::BlobBody;
use crate::domain::repository::{ObjectSha, RepositoryError};
use crate::github::repository::invalid_response;

const CONTEXT_ROWS_PER_CLICK: u64 = 20;

pub(crate) struct Source {
    text: String,
    // Each line starts at a byte offset in the bounded UTF-8 blob. The final
    // entry is a sentinel, including when the last line has no LF.
    offsets: Vec<usize>,
}

impl Source {
    pub(super) fn new(
        body: BlobBody,
        sha: &ObjectSha,
        rows: &[Row],
    ) -> Result<Self, RepositoryError> {
        let BlobBody::Bytes(bytes) = body else {
            let BlobBody::TooLarge { limit, .. } = body else {
                unreachable!()
            };
            return Err(RepositoryError::LimitExceeded {
                resource: "context source bytes",
                limit,
            });
        };
        let mut hash = sha1_smol::Sha1::new();
        hash.update(format!("blob {}\0", bytes.len()).as_bytes());
        hash.update(&bytes);
        if hash.digest().to_string() != sha.as_str() {
            return Err(invalid_response(
                "context blob content does not match its SHA",
            ));
        }
        let text = String::from_utf8(bytes)
            .ok()
            .filter(|text| !text.contains('\0'))
            .ok_or_else(|| invalid_response("context blob is not UTF-8 text"))?;
        let mut offsets = vec![0];
        offsets.extend(text.match_indices('\n').map(|(index, _)| index + 1));
        if offsets.last() != Some(&text.len()) {
            offsets.push(text.len());
        }
        let source = Self { text, offsets };
        for row in rows {
            if let Some(line) = row.new
                && source.line(line) != Some(row.text.as_str())
            {
                return Err(invalid_response("context blob does not match the patch"));
            }
            if let RowKind::Gap(gap) = row.kind
                && gap.new_end.unwrap_or(gap.new_start) > source.end()
            {
                return Err(invalid_response("patch extends beyond the context blob"));
            }
        }
        Ok(source)
    }

    /// One past the last new-side line number.
    pub(crate) fn end(&self) -> u64 {
        self.offsets.len() as u64
    }

    fn line(&self, number: u64) -> Option<&str> {
        let start = usize::try_from(number.checked_sub(1)?).ok()?;
        let offsets = self.offsets.get(start..=start.checked_add(1)?)?;
        let raw = &self.text[offsets[0]..offsets[1]];
        Some(raw.strip_suffix('\n').unwrap_or(raw))
    }

    pub(crate) fn reveal(
        &self,
        mut gap: Gap,
        direction: Direction,
    ) -> Result<Vec<Row>, RepositoryError> {
        let end = gap.new_end.unwrap_or_else(|| self.end());
        let start = gap.new_start;
        let count = (end - start).min(CONTEXT_ROWS_PER_CLICK);
        // Read from the chosen edge so even a bounded partial reveal stays
        // adjacent to the visible hunk. Restore ascending order before splicing.
        let mut rows = Vec::new();
        for offset in 0..count {
            let number = match direction {
                Direction::Down => start + offset,
                Direction::Up => end - 1 - offset,
            };
            let text = self
                .line(number)
                .ok_or_else(|| invalid_response("missing context line"))?;
            if text.len() > MAX_LINE_BYTES {
                if !rows.is_empty() {
                    break;
                }
                return Err(RepositoryError::LimitExceeded {
                    resource: "context line bytes",
                    limit: MAX_LINE_BYTES,
                });
            }
            let old = gap
                .old_start
                .checked_add(number - gap.new_start)
                .ok_or_else(|| invalid_response("context line number overflow"))?;
            rows.push(Row {
                kind: RowKind::Context,
                old: Some(old),
                new: Some(number),
                text: text.to_owned(),
            });
        }
        let revealed = rows.len() as u64;
        match direction {
            Direction::Down if start + revealed < end => {
                gap.new_start += revealed;
                gap.old_start = gap
                    .old_start
                    .checked_add(revealed)
                    .ok_or_else(|| invalid_response("context line number overflow"))?;
                rows.push(gap.row());
            }
            Direction::Up => {
                if start < end - revealed {
                    gap.new_end = Some(end - revealed);
                    rows.push(gap.row());
                }
                rows.reverse();
            }
            Direction::Down => {}
        }
        Ok(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::github::pr_files::patch::Patch;
    use std::{fmt::Write as _, sync::Arc};

    #[test]
    fn files_changed_alternating_reveals_preserve_both_coordinates_after_large_edits() {
        let mut patch = "@@ -3,700 +2,0 @@".to_owned();
        for _ in 0..700 {
            patch.push_str("\n-deleted");
        }
        patch.push_str("\n@@ -762 +61,0 @@\n-deleted\n@@ -769 +68 @@\n-before\n+68");
        let mut patch = Patch::from_api(Some(&patch), 1, 702);
        patch.add_gaps();
        let Patch::Text {
            rows,
            partial: false,
        } = patch
        else {
            panic!("expected complete patch");
        };
        let mut rows = Arc::unwrap_or_clone(rows);
        let mut text = String::new();
        for line in 1..=70 {
            writeln!(text, "{line}").unwrap();
        }
        let mut hash = sha1_smol::Sha1::new();
        hash.update(format!("blob {}\0", text.len()).as_bytes());
        hash.update(text.as_bytes());
        let sha = ObjectSha::new(hash.digest().to_string()).unwrap();
        let source = Source::new(BlobBody::Bytes(text.into_bytes()), &sha, &rows).unwrap();
        let mut reveal = |id, direction| {
            let (index, gap) = rows
                .iter()
                .enumerate()
                .find_map(|(index, row)| match row.kind {
                    RowKind::Gap(gap) if gap.id == id => Some((index, gap)),
                    _ => None,
                })
                .expect("expected remaining gap");
            assert!(gap.directions().contains(&direction));
            let replacement = source.reveal(gap, direction).unwrap();
            let coordinates = replacement
                .iter()
                .filter_map(|row| row.old.zip(row.new))
                .collect::<Vec<_>>();
            rows.splice(index..=index, replacement);
            coordinates
        };
        assert_eq!(reveal(0, Direction::Up), [(1, 1), (2, 2)]);
        assert_eq!(
            reveal(701, Direction::Up),
            (42..62).map(|new| (new + 700, new)).collect::<Vec<_>>()
        );
        assert_eq!(
            reveal(701, Direction::Down),
            (3..23).map(|new| (new + 700, new)).collect::<Vec<_>>()
        );
        assert_eq!(
            reveal(701, Direction::Up),
            (23..42).map(|new| (new + 700, new)).collect::<Vec<_>>()
        );
        assert_eq!(
            reveal(703, Direction::Down),
            (62..68).map(|new| (new + 701, new)).collect::<Vec<_>>()
        );
        assert_eq!(reveal(706, Direction::Down), [(770, 69), (771, 70)]);
        assert!(!rows.iter().any(|row| matches!(row.kind, RowKind::Gap(_))));
        assert!(rows.iter().filter_map(|row| row.new).eq(1..=70));
        assert!(rows.iter().filter_map(|row| row.old).eq(1..=771));
    }
}
