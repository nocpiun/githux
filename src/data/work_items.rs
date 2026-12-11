//! Global lists reuse RepositorySession's credential, epoch and semaphore path.
#[cfg(test)]
#[path = "work_items_tests.rs"]
mod tests;
use super::{RepoService, RepositoryReadContext, RepositorySession, Scoped};
use crate::domain::{
    account::AccountKey,
    error::{GitHubError, RateLimitKind, RetryAfter},
    home::Login,
    work_item::*,
};
use crate::github::{
    GitHubClient,
    home::cache::PageTransport,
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

#[derive(Clone, Copy)]
struct ServerCooldown {
    until: Instant,
    kind: RateLimitKind,
}

#[derive(Default)]
struct SearchPrefetchBudget {
    recent: VecDeque<Instant>,
    /// A server-imposed wait. Foreground and speculative reads both wait it out.
    retry_after: Option<ServerCooldown>,
    /// A low-quota reserve derived from the rate-limit headers. It stops only speculative reads:
    /// the user's own refresh or page selection stays available.
    reserve: Option<Instant>,
}

impl SearchPrefetchBudget {
    fn reserve(&mut self, now: Instant) -> bool {
        self.recent
            .retain(|request| now.duration_since(*request) < SEARCH_MINUTE);
        if self
            .retry_after
            .is_some_and(|cooldown| now < cooldown.until)
            || self.reserve.is_some_and(|until| now < until)
            || self.recent.len() >= SPECULATIVE_SEARCHES_PER_MINUTE
        {
            return false;
        }
        self.recent.push_back(now);
        true
    }

    fn cooldown(&self, now: Instant) -> Option<(Duration, RateLimitKind)> {
        self.retry_after.and_then(|cooldown| {
            cooldown
                .until
                .checked_duration_since(now)
                .filter(|remaining| !remaining.is_zero())
                .map(|remaining| (remaining, cooldown.kind))
        })
    }

    fn defer(&mut self, now: Instant, duration: Duration, kind: RateLimitKind) {
        let deadline = now.checked_add(duration).unwrap_or(now + SEARCH_MINUTE);
        let cooldown = ServerCooldown {
            until: deadline,
            kind,
        };
        self.retry_after = Some(match self.retry_after {
            Some(previous) if previous.until >= deadline => previous,
            _ => cooldown,
        });
    }

    fn hold_speculative(&mut self, now: Instant, duration: Duration) {
        let deadline = now.checked_add(duration).unwrap_or(now + SEARCH_MINUTE);
        self.reserve = Some(
            self.reserve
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

    /// A confirmed credential rejection retires rows and warmed pages read under this session's
    /// captured generation, wherever that rejection was observed.
    pub(crate) fn can_publish(&self) -> bool {
        self.repository
            .service()
            .can_publish_repository_list(self.context())
    }

    pub(crate) fn reserve_prefetch(&self) -> bool {
        self.verify() && self.can_publish() && self.budget(|budget| budget.reserve(Instant::now()))
    }

    fn budget<T>(&self, update: impl FnOnce(&mut SearchPrefetchBudget) -> T) -> T {
        update(
            self.prefetch_budgets
                .0
                .lock()
                .expect("Search prefetch budgets lock")
                .entry(self.context().auth().account.clone())
                .or_default(),
        )
    }

    /// A server-imposed wait that also stops the user's own refresh and page selection.
    fn cooldown(&self) -> Option<(Duration, RateLimitKind)> {
        cooldown_for(
            &self.prefetch_budgets,
            &self.context().auth().account,
            Instant::now(),
        )
    }

    pub async fn page(
        &self,
        query: &WorkItemQuery,
        cursor: Option<&WorkItemCursor>,
        limits: &WorkItemLimits,
        cancel: CancellationToken,
    ) -> Result<Scoped<WorkItemPage>, WorkItemError> {
        if let Some((remaining, kind)) = self.cooldown() {
            return Err(waiting_error(remaining, kind));
        }
        // The transport records a completed 401 before a cancelled body can lose it, and the
        // shared read keeps the network permit until that rejection is published exactly once.
        // An idle sibling list sees the retired generation on its next display check.
        let transport = Arc::new(PageTransport::recording(self.client.transport().clone()));
        let client = GitHubClient::new(self.client.config().clone(), transport.clone());
        let budgets = self.prefetch_budgets.clone();
        let account = self.context().auth().account.clone();
        let result = self
            .repository
            .read_recording_rejection_with(cancel, &transport, {
                let budgets = budgets.clone();
                let account = account.clone();
                async move |pat, cancel| {
                    if query.login() != &self.login {
                        return Err(WorkItemError::InvalidInput {
                            field: "session login",
                        });
                    }
                    // A queued request can reach the wire after another read recorded a server
                    // `Retry-After`; the permit alone does not make it current.
                    if let Some((remaining, kind)) =
                        cooldown_for(&budgets, &account, Instant::now())
                    {
                        return Err(waiting_error(remaining, kind));
                    }
                    let result = work_items::fetch_page_with_rate_limit(
                        &client, &pat, query, cursor, limits, cancel,
                    )
                    .await;
                    // Publish the server's wait before this read releases its permit, so a read
                    // queued on another worker cannot pass the check in the gap.
                    if let Err(WorkItemError::GitHub(GitHubError::RateLimited { retry })) = &result
                    {
                        let cooldown = retry.seconds.map_or(SEARCH_MINUTE, |seconds| {
                            Duration::from_secs(u64::from(seconds))
                        });
                        if let Ok(mut budgets) = budgets.0.lock() {
                            budgets.entry(account.clone()).or_default().defer(
                                Instant::now(),
                                cooldown,
                                retry.kind,
                            );
                        }
                    }
                    result
                }
            })
            .await;
        // A server throttle was already published inside the read closure while the permit was
        // held; only the low-quota reserve is recorded here.
        let reserve = match &result {
            Ok((_, rate))
                if rate
                    .remaining
                    .is_some_and(|remaining| remaining <= FOREGROUND_SEARCH_RESERVE) =>
            {
                let now = SystemTime::now()
                    .duration_since(SystemTime::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs();
                Some(
                    rate.reset
                        .and_then(|reset| reset.checked_sub(now))
                        .map_or(SEARCH_MINUTE, Duration::from_secs),
                )
            }
            _ => None,
        };
        if let Some(reserve) = reserve {
            self.budget(|budget| budget.hold_speculative(Instant::now(), reserve));
        }
        result.map(|(page, _)| Scoped {
            context: self.context().clone(),
            value: page,
        })
    }
}

fn cooldown_for(
    budgets: &SearchPrefetchBudgets,
    account: &AccountKey,
    now: Instant,
) -> Option<(Duration, RateLimitKind)> {
    budgets
        .0
        .lock()
        .expect("Search prefetch budgets lock")
        .get(account)
        .and_then(|budget| budget.cooldown(now))
}

fn waiting_error(remaining: Duration, kind: RateLimitKind) -> WorkItemError {
    GitHubError::RateLimited {
        retry: RetryAfter {
            kind,
            seconds: Some(
                u32::try_from(remaining.as_secs())
                    .unwrap_or(u32::MAX)
                    .max(1),
            ),
        },
    }
    .into()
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
