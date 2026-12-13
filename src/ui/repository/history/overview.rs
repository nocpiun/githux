//! The summary owns one bounded observation per repository and selected ref. Its read is
//! independent of the history list and reuses the same authenticated cache and request path.

use super::*;
use crate::ui::repository_overview::CommitSummary;

#[derive(Default)]
pub(crate) struct CommitOverview {
    scope: Option<(RepositoryIdentity, CommitQuery)>,
    authorization: Option<CacheAuthorization>,
    pending: Option<Pending>,
    value: Option<(CommitPage, bool)>,
    failed: bool,
}

impl CommitOverview {
    pub(in super::super) fn busy(&self) -> bool {
        self.pending.is_some()
    }

    pub(in super::super) fn current(&self) -> bool {
        RepositoryPage::authorization_current(&self.authorization)
    }

    fn summary(&self) -> CommitSummary {
        if let Some((page, cached)) = &self.value {
            let cached = *cached;
            if let Some(tip) = page.entries.first() {
                return CommitSummary::Tip {
                    count: page.total_count.filter(|count| *count > 0),
                    subject: tip.subject().to_string(),
                    cached,
                };
            }
            return if page.total_count == Some(0) {
                CommitSummary::Empty { cached }
            } else {
                CommitSummary::Unknown
            };
        }
        if self.failed {
            CommitSummary::Failed
        } else {
            CommitSummary::Loading
        }
    }
}

impl RepositoryPage {
    fn commit_summary_scope(&self) -> Option<(RepositoryIdentity, CommitQuery)> {
        Some((
            self.details.as_ref()?.identity.clone(),
            CommitQuery::Summary(self.commit_history_reference()),
        ))
    }

    pub(super) fn history_page_total(&self) -> Option<usize> {
        let (summary, first) = (self.commit_overview.value.as_ref()?, self.history.page(1)?);
        let summary_tip = summary.0.entries.first()?.sha.as_str();
        let history_tip = first.page.entries.first()?.sha.as_str();
        if summary_tip != history_tip {
            return None;
        }
        self.commit_summary().verified_count().map(|count| {
            (count as usize).div_ceil(crate::domain::repository_commits::COMMITS_PER_PAGE)
        })
    }

    pub(in super::super) fn commit_summary(&self) -> CommitSummary {
        if self.commit_overview.scope == self.commit_summary_scope() {
            self.commit_overview.summary()
        } else {
            CommitSummary::Loading
        }
    }

    pub(in super::super) fn commit_summary_cache_failed(&self) -> bool {
        self.commit_overview.failed && !self.commit_overview.busy()
    }

    pub(in super::super) fn sync_commit_summary(&mut self, refresh: bool, cx: &mut Context<Self>) {
        if !self.can_refresh() || !self.cache_allowed() {
            return;
        }
        let Some(scope) = self.commit_summary_scope() else {
            return;
        };
        if self.commit_overview.scope.as_ref() != Some(&scope) {
            self.commit_overview = CommitOverview {
                scope: Some(scope.clone()),
                ..Default::default()
            };
        }
        if self.commit_overview.busy()
            || !refresh && (self.commit_overview.value.is_some() || self.commit_overview.failed)
        {
            return;
        }
        let (repository, query) = scope;
        let authorization = self.current_authorization(repository.id());
        if !Self::authorization_current(&authorization) {
            return;
        }
        if self.commit_overview.authorization.is_none() {
            self.commit_overview.authorization = authorization;
        }
        let display_cached = self.commit_overview.value.is_none();
        self.commit_overview.failed = false;
        self.commit_overview.pending =
            self.spawn_commit_read(repository, query, display_cached, CommitReadKind::Read);
        self.publish_commit_summary(cx);
        cx.notify();
    }

    pub(in super::super) fn drain_commit_summary(&mut self, cx: &mut Context<Self>) {
        self.sync_commit_summary(false, cx);
        let Some(pending) = self.commit_overview.pending.take() else {
            return;
        };
        let mut changed = false;
        let next = pending.drain(|update| {
            if !self.can_refresh() || !self.cache_allowed() {
                return;
            }
            let result = match update {
                Update::Cached(read) => Ok(read),
                Update::Finished(result) => result,
            };
            match result {
                Ok(read) if self.context.as_ref() == Some(&read.context) => {
                    let (page, provenance) = read.value;
                    self.commit_overview.failed = provenance
                        .as_ref()
                        .is_some_and(|value| value.revalidation_failed);
                    let cached = provenance
                        .is_some_and(|value| value.origin == RepositoryCacheOrigin::Snapshot);
                    self.commit_overview.value = Some((page, cached));
                }
                Ok(_) => return,
                Err(failure) => {
                    self.commit_overview.failed = true;
                    if failure.discard_snapshot || !history_failure_can_retain(&failure.error) {
                        self.commit_overview.value = None;
                    }
                }
            }
            changed = true;
        });
        self.commit_overview.pending = next;
        if changed {
            self.publish_commit_summary(cx);
        }
    }

    fn publish_commit_summary(&self, cx: &mut Context<Self>) {
        if let Some(overview) = self.overview().cloned() {
            let summary = self.commit_summary();
            let cache_failed = self.commit_summary_cache_failed();
            overview.update(cx, |overview, cx| {
                overview.set_commit_summary(summary, cache_failed, cx)
            });
        }
    }
}
