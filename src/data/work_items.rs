//! Global lists reuse RepositorySession's credential, epoch and semaphore path.
#[cfg(test)]
#[path = "work_items_tests.rs"]
mod tests;
use super::{RepoService, RepositoryReadContext, RepositorySession, Scoped};
use crate::domain::{account::AccountKey, error::GitHubError, home::Login, work_item::*};
use crate::github::{
    GitHubClient,
    work_items::{self, WorkItemLimits},
};
use crate::network::cancel::CancellationToken;
use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime},
};

// Authenticated Search allows 30 requests per minute across endpoints. Keep speculative
// work below half that budget, including when the server sends no usable quota headers.
const SPECULATIVE_SEARCHES_PER_MINUTE: usize = 12;
const FOREGROUND_SEARCH_RESERVE: u32 = 6;
const SEARCH_MINUTE: Duration = Duration::from_secs(60);

#[derive(Clone, Default)]
pub(super) struct SearchPrefetchBudgets(Arc<Mutex<HashMap<AccountKey, SearchPrefetchBudget>>>);

#[derive(Default)]
struct SearchPrefetchBudget {
    recent: VecDeque<Instant>,
    retry_after: Option<Instant>,
    access_generation: u64,
}

impl SearchPrefetchBudget {
    fn reserve(&mut self, now: Instant) -> bool {
        self.recent
            .retain(|request| now.duration_since(*request) < SEARCH_MINUTE);
        if self.retry_after.is_some_and(|until| now < until)
            || self.recent.len() >= SPECULATIVE_SEARCHES_PER_MINUTE
        {
            return false;
        }
        self.recent.push_back(now);
        true
    }

    fn defer(&mut self, now: Instant, duration: Duration) {
        let deadline = now.checked_add(duration).unwrap_or(now + SEARCH_MINUTE);
        self.retry_after = Some(
            self.retry_after
                .map_or(deadline, |previous| previous.max(deadline)),
        );
    }
}

#[derive(Clone)]
pub struct WorkItemSession {
    repository: RepositorySession,
    client: Arc<GitHubClient>,
    login: Login,
    prefetch_budgets: SearchPrefetchBudgets,
}
impl std::fmt::Debug for WorkItemSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WorkItemSession")
            .field("context", self.context())
            .finish_non_exhaustive()
    }
}
impl RepoService {
    pub fn work_item_session(&self) -> Result<WorkItemSession, WorkItemError> {
        // session() only fails for an unavailable authorization context.
        let repository = self.session().map_err(|_| GitHubError::StaleContext)?;
        let login = Login::new(repository.context().active_login())
            .map_err(|_| GitHubError::StaleContext)?;
        Ok(WorkItemSession {
            repository,
            client: self.client.clone(),
            login,
            prefetch_budgets: self.work_item_search.clone(),
        })
    }
}
impl WorkItemSession {
    pub fn context(&self) -> &RepositoryReadContext {
        self.repository.context()
    }
    pub fn verify(&self) -> bool {
        self.repository.verify()
    }
    pub fn query(
        &self,
        kind: WorkItemKind,
        relation: Relation,
        state: StateFilter,
    ) -> WorkItemQuery {
        let mut query = WorkItemQuery::new(kind, self.login.clone());
        query.relation = relation;
        query.state = state;
        query
    }
    pub(crate) fn reserve_prefetch(&self) -> bool {
        self.verify()
            && self
                .prefetch_budgets
                .0
                .lock()
                .expect("Search prefetch budgets lock")
                .entry(self.context().auth().account.clone())
                .or_default()
                .reserve(Instant::now())
    }

    pub(crate) fn access_generation(&self) -> u64 {
        self.prefetch_budgets
            .0
            .lock()
            .expect("Search prefetch budgets lock")
            .get(&self.context().auth().account)
            .map_or(0, |budget| budget.access_generation)
    }

    pub async fn page(
        &self,
        query: &WorkItemQuery,
        cursor: Option<&WorkItemCursor>,
        limits: &WorkItemLimits,
        cancel: CancellationToken,
    ) -> Result<Scoped<WorkItemPage>, WorkItemError> {
        let result = self
            .repository
            .read(cancel, async move |pat, cancel| {
                if query.login() != &self.login {
                    return Err(WorkItemError::InvalidInput {
                        field: "session login",
                    });
                }
                work_items::fetch_page_with_rate_limit(
                    &self.client,
                    &pat,
                    query,
                    cursor,
                    limits,
                    cancel,
                )
                .await
            })
            .await;
        let cooldown = match &result {
            Err(WorkItemError::GitHub(GitHubError::RateLimited { retry })) => {
                Some(retry.seconds.map_or(SEARCH_MINUTE, |seconds| {
                    Duration::from_secs(u64::from(seconds))
                }))
            }
            Ok(scoped)
                if scoped
                    .value
                    .1
                    .remaining
                    .is_some_and(|remaining| remaining <= FOREGROUND_SEARCH_RESERVE) =>
            {
                let now = SystemTime::now()
                    .duration_since(SystemTime::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs();
                Some(
                    scoped
                        .value
                        .1
                        .reset
                        .and_then(|reset| reset.checked_sub(now))
                        .map_or(SEARCH_MINUTE, Duration::from_secs),
                )
            }
            _ => None,
        };
        let access_limited =
            work_items_access_limited(result.as_ref().map(|scoped| &scoped.value.0));
        if cooldown.is_some() || access_limited {
            let mut budgets = self
                .prefetch_budgets
                .0
                .lock()
                .expect("Search prefetch budgets lock");
            let budget = budgets
                .entry(self.context().auth().account.clone())
                .or_default();
            if let Some(cooldown) = cooldown {
                budget.defer(Instant::now(), cooldown);
            }
            if access_limited {
                budget.access_generation = budget
                    .access_generation
                    .checked_add(1)
                    .expect("Search access generation overflow");
            }
        }
        result.map(|scoped| Scoped {
            context: scoped.context,
            value: scoped.value.0,
        })
    }
}

pub(crate) fn work_items_access_limited(result: Result<&WorkItemPage, &WorkItemError>) -> bool {
    match result {
        Ok(page) => page
            .partial
            .iter()
            .any(|reason| matches!(reason, PartialReason::SsoPartial { .. })),
        Err(WorkItemError::GitHub(
            GitHubError::Unauthorized
            | GitHubError::Forbidden
            | GitHubError::NotFound
            | GitHubError::SsoRequired { .. },
        )) => true,
        _ => false,
    }
}
