//! Project the authorized repository list into sidebar order.

use std::collections::{BTreeMap, HashSet};

use crate::domain::RepoSummary;
use crate::domain::repo::RepoOwnerKind;

pub(super) struct Group<'a> {
    pub label: &'a str,
    pub rows: Vec<usize>,
}

impl Group<'_> {
    /// The number of rows this group really displays: the same deduplicated membership the
    /// headings count, so a heading can never disagree with the rows below it.
    pub fn count(&self) -> usize {
        self.rows.len()
    }
}

/// Keep server order within each group. Group by stable repository and owner IDs, using login
/// only for presentation and sorting. Legacy owners get their own neutral group.
pub(super) fn groups<'a>(
    repositories: &'a [RepoSummary],
    account_id: Option<u64>,
    pins: &HashSet<u64>,
) -> Vec<Group<'a>> {
    if account_id.is_none() {
        return vec![Group {
            label: "",
            rows: (0..repositories.len()).collect(),
        }];
    }

    let mut pinned = Group {
        label: "Pinned",
        rows: Vec::new(),
    };
    let mut mine = Group {
        label: "Your repositories",
        rows: Vec::new(),
    };
    let mut owners = BTreeMap::<u64, (RepoOwnerKind, Group<'_>)>::new();
    let mut seen = HashSet::new();
    for (index, repo) in repositories.iter().enumerate() {
        if !seen.insert(repo.id) {
            continue;
        }
        if pins.contains(&repo.id) {
            pinned.rows.push(index);
        } else if account_id == Some(repo.owner.id) {
            mine.rows.push(index);
        } else {
            let (kind, group) = owners.entry(repo.owner.id).or_insert_with(|| {
                (
                    repo.owner.kind,
                    Group {
                        label: &repo.owner.login,
                        rows: Vec::new(),
                    },
                )
            });
            if *kind == RepoOwnerKind::Unknown {
                *kind = repo.owner.kind;
            }
            group.rows.push(index);
        }
    }
    let mut owners: Vec<_> = owners.into_values().collect();
    owners.sort_by_cached_key(|(kind, group)| (*kind, group.label.to_ascii_lowercase()));
    [pinned, mine]
        .into_iter()
        .filter(|group| !group.rows.is_empty())
        .chain(owners.into_iter().map(|(_, group)| group))
        .collect()
}
