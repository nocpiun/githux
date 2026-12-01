//! Commit history observations shared by the REST reader, cache, and repository page.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use super::repository::{DynamicRef, ObjectSha, RepositoryError};

pub(crate) const COMMITS_PER_PAGE: usize = 30;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum CommitQuery {
    First(Option<DynamicRef>),
    Anchored { tip: ObjectSha, page: u32 },
}

impl CommitQuery {
    pub(crate) fn page(&self) -> u32 {
        match self {
            Self::First(_) => 1,
            Self::Anchored { page, .. } => *page,
        }
    }

    pub(crate) fn sha_parameter(&self) -> Option<String> {
        match self {
            Self::First(reference) => reference
                .as_ref()
                .map(|branch| format!("refs/heads/{}", branch.as_str())),
            Self::Anchored { tip, .. } => Some(tip.as_str().to_owned()),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct CommitEntry {
    pub(crate) sha: String,
    pub(crate) message: String,
    pub(crate) author: String,
    pub(crate) date: Option<String>,
    pub(crate) parents: Vec<String>,
}

impl CommitEntry {
    pub(crate) fn subject(&self) -> &str {
        self.message
            .lines()
            .find(|line| !line.trim().is_empty())
            .map(str::trim)
            .unwrap_or("No commit message")
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct CommitPage {
    pub(crate) entries: Vec<CommitEntry>,
    pub(crate) has_next: bool,
}

impl CommitPage {
    pub(crate) fn validate(&self, query: &CommitQuery) -> Result<(), RepositoryError> {
        let invalid = |message: &str| RepositoryError::InvalidResponse {
            message: message.to_string(),
        };
        if self.entries.len() > COMMITS_PER_PAGE
            || self.entries.is_empty() && (query.page() > 1 || self.has_next)
        {
            return Err(invalid("unexpected commit page length"));
        }
        let mut seen = HashSet::new();
        for entry in &self.entries {
            let sha =
                ObjectSha::new(entry.sha.as_str()).map_err(|_| invalid("invalid commit SHA"))?;
            if !seen.insert(sha) {
                return Err(invalid("duplicate commit SHA"));
            }
            for parent in &entry.parents {
                ObjectSha::new(parent.as_str())
                    .map_err(|_| invalid("invalid parent commit SHA"))?;
            }
        }
        Ok(())
    }
}
