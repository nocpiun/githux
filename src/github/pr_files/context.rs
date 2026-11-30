//! Read and validate the postimage of a complete PR file patch.

use super::patch::{Gap, MAX_LINE_BYTES, Row, RowKind};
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

    pub(crate) fn reveal(&self, mut gap: Gap) -> Result<Vec<Row>, RepositoryError> {
        let end = gap.new_end.unwrap_or_else(|| self.end());
        let stop = (gap.new_start + CONTEXT_ROWS_PER_CLICK).min(end);
        let mut rows = Vec::new();
        for number in gap.new_start..stop {
            let text = self
                .line(number)
                .ok_or_else(|| invalid_response("missing context line"))?;
            if text.len() > MAX_LINE_BYTES {
                if number != gap.new_start {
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
        gap.new_start += rows.len() as u64;
        // The next old coordinate is needed only if the gap still exists.
        if gap.new_start < end {
            gap.old_start = gap
                .old_start
                .checked_add(rows.len() as u64)
                .ok_or_else(|| invalid_response("context line number overflow"))?;
            rows.push(gap.row());
        }
        Ok(rows)
    }
}
