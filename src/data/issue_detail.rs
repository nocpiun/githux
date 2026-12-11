//! Account-scoped single-Issue and paginated-comments data session, reusing
//! [`RepositorySession`]'s credential, auth epoch, concurrency semaphore and cancellation path,
//! plus optional persistent snapshots via [`AccountCache`].

#[cfg(test)]
#[path = "issue_detail_tests.rs"]
mod tests;

use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize, de::DeserializeOwned};

use super::{AccountCache, RepoService, RepositoryReadContext, RepositorySession, Scoped};
use crate::domain::cache::{CacheCompleteness, CacheMetadata};
use crate::domain::error::GitHubError;
use crate::domain::issue_detail::{
    DuplicateIssueRef, IssueAuthor, IssueComment, IssueCommentsCursor, IssueCommentsPage,
    IssueDetail, IssueDetailError, IssueLabel, IssueLocator, IssueState, IssueStateReason,
    IssueStatusMetadata, IssueStatusUpdate, PlanningStatus, TimelineEntry, extend_timeline,
};
use crate::domain::reactions::Reactions;
use crate::domain::repository::{RepositoryError, RepositoryLocator};
use crate::github::{
    GitHubClient,
    home::cache::PageTransport,
    issue_detail::{self, IssueDetailLimits},
};
use crate::network::cancel::CancellationToken;
use crate::storage::cache::{
    CacheAuthorization, CacheError, CacheKey, CacheRead, CacheWrite, WriteOutcome,
};

const SNAPSHOT_VERSION: u32 = 1;
// Replay has both a page limit and a byte budget. Live pages still use the normal per-request limits.
const MAX_REPLAY_PAGES: u32 = 10;
const MAX_SNAPSHOT_BYTES: usize = 8 * 1024 * 1024;

#[derive(Serialize, Deserialize)]
struct IssueSnapshotDto {
    id: u64,
    number: u64,
    owner: String,
    name: String,
    title: String,
    state: IssueState,
    state_reason: Option<IssueStateReason>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    status: Option<PlanningStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    duplicate_of: Option<DuplicateIssueRef>,
    author: Option<IssueAuthor>,
    body: Option<String>,
    #[serde(default, skip_serializing_if = "Reactions::is_empty")]
    reactions: Reactions,
    comments_count: u64,
    labels: Vec<IssueLabel>,
    created_at: String,
    updated_at: String,
    closed_at: Option<String>,
    html_url: Option<String>,
}

impl IssueSnapshotDto {
    fn from_detail(detail: &IssueDetail) -> Self {
        Self {
            id: detail.id,
            number: detail.number,
            owner: detail.repository.owner().to_string(),
            name: detail.repository.name().to_string(),
            title: detail.title.clone(),
            state: detail.state.clone(),
            state_reason: detail.state_reason.clone(),
            status: detail.status.clone(),
            duplicate_of: detail.duplicate_of.clone(),
            author: detail.author.clone(),
            body: detail.body.clone(),
            reactions: detail.reactions.clone(),
            comments_count: detail.comments_count,
            labels: detail.labels.clone(),
            created_at: detail.created_at.clone(),
            updated_at: detail.updated_at.clone(),
            closed_at: detail.closed_at.clone(),
            html_url: detail.html_url.clone(),
        }
    }

    fn into_detail(self) -> Option<IssueDetail> {
        let repository =
            crate::domain::repository::RepositoryLocator::new(self.owner, self.name).ok()?;
        Some(IssueDetail {
            id: self.id,
            number: self.number,
            repository,
            title: self.title,
            state: self.state,
            state_reason: self.state_reason,
            status: self.status,
            duplicate_of: self.duplicate_of,
            author: self.author,
            body: self.body,
            reactions: self.reactions,
            comments_count: self.comments_count,
            labels: self.labels,
            created_at: self.created_at,
            updated_at: self.updated_at,
            closed_at: self.closed_at,
            html_url: self.html_url,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ReadingScope {
    pub(crate) repository: u64,
    pub(crate) binding: [u8; 16],
}

pub(crate) struct CachedReading {
    pub issue: IssueDetail,
    pub comments: Option<SavedComments>,
    pub scope: ReadingScope,
    pub verified_at_ms: i64,
    pub authorization: CacheAuthorization,
}

#[derive(Serialize, Deserialize)]
struct ReadingSnapshot {
    issue: IssueSnapshotDto,
    comments: Option<SavedComments>,
    verified_at_ms: i64,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct SavedComments {
    collection: [u8; 16],
    last_page: u32,
    per_page: u32,
    pub partial: bool,
    #[serde(flatten)]
    pub timeline: SavedTimeline,
}

/// Shares the legacy `comments` field across both readers. New snapshots retain the
/// API's mixed entry order in the `activity` field.
#[derive(Serialize, Deserialize)]
pub(crate) struct SavedTimeline {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    comments: Vec<IssueComment>,
    #[serde(default)]
    activity: Option<Vec<TimelineEntry>>,
}

impl SavedTimeline {
    pub fn new(entries: Vec<TimelineEntry>) -> Self {
        Self {
            comments: Vec::new(),
            activity: Some(entries),
        }
    }

    pub fn is_legacy(&self) -> bool {
        self.activity.is_none()
    }

    pub fn into_entries(self) -> Vec<TimelineEntry> {
        let mut entries = self.activity.unwrap_or_else(|| {
            self.comments
                .into_iter()
                .map(TimelineEntry::Comment)
                .collect()
        });
        entries.retain(TimelineEntry::is_visible);
        entries
    }
}

pub(crate) struct Refresh<T> {
    pub result: Result<T, IssueDetailError>,
    pub no_store: bool,
    /// This reply retired the stored reading. The discard is not gated on the read token
    /// (PR #204 only lets the account context veto it), so a display that superseded the read
    /// can no longer replay the body it kept.
    pub retired: bool,
    pub retired_binding: Option<[u8; 16]>,
    pub retired_generation: Option<u64>,
}

#[derive(Debug)]
pub(crate) struct LiveIssue {
    pub issue: IssueDetail,
    pub repository: Option<u64>,
    pub scope: Option<ReadingScope>,
    pub authorization: Option<CacheAuthorization>,
}

#[derive(Debug)]
pub(crate) struct LiveComments {
    pub page: Scoped<IssueCommentsPage>,
    pub collection: Option<[u8; 16]>,
}

/// Account-bound session for reading a single Issue and its paginated comments.
#[derive(Clone)]
pub struct IssueDetailSession {
    repository: RepositorySession,
    cache: Option<AccountCache>,
}

impl RepoService {
    pub fn issue_detail_session(&self) -> Result<IssueDetailSession, IssueDetailError> {
        let repository = self.session().map_err(|_| GitHubError::StaleContext)?;
        let cache = self
            .cache(repository.context())
            .filter(|cache| cache.scope().account() == &repository.context().auth().account);
        Ok(IssueDetailSession { repository, cache })
    }
}

struct BodyWrite {
    route: CacheWrite,
    old_scope: Option<ReadingScope>,
    old_reading: Option<CacheWrite>,
    authorization: Option<CacheAuthorization>,
    /// The saved representations this read observed, keyed with their entry identity. A cleanup
    /// retires exactly these, so a newer read that only reserved tickets cannot make an older
    /// representation both immutable to cleanup and replayable.
    observed: Vec<(CacheKey, String)>,
    retired_binding: Option<[u8; 16]>,
}

impl IssueDetailSession {
    pub fn context(&self) -> &RepositoryReadContext {
        self.repository.context()
    }

    pub fn verify(&self) -> bool {
        self.repository.verify()
    }

    fn check(&self, cancel: &CancellationToken) -> Result<(), IssueDetailError> {
        if !self.verify() {
            return Err(GitHubError::StaleContext.into());
        }
        if cancel.is_cancelled() {
            return Err(GitHubError::Cancelled.into());
        }
        Ok(())
    }

    fn key(&self, locator: &IssueLocator, scope: Option<&ReadingScope>) -> Option<CacheKey> {
        let config = self.repository.client().config();
        let request = serde_json::json!([
            locator.normalized_key(),
            config.base_url,
            config.accept,
            config.api_version,
            scope.map(|scope| scope.binding),
        ]);
        CacheKey::mutable(
            scope.map(|scope| scope.repository),
            true,
            if scope.is_some() {
                "issue-reading"
            } else {
                "issue-reading-route"
            },
            &request.to_string(),
            "githux-issue-reading-v1",
            SNAPSHOT_VERSION,
        )
        .ok()
    }

    pub(crate) async fn cached(
        &self,
        locator: &IssueLocator,
        limits: &IssueDetailLimits,
        cancel: &CancellationToken,
    ) -> Option<CachedReading> {
        self.check(cancel).ok()?;
        let cache = self.cache.clone()?;
        let session = self.clone();
        let locator = locator.clone();
        let per_page = limits.comments_per_page;
        let cached = tokio::task::spawn_blocking(move || {
            let route_auth = cache.store().authorization(cache.scope(), None)?;
            let scope: ReadingScope = load(&cache, &session.key(&locator, None)?)?;
            let authorization = cache
                .store()
                .authorization(cache.scope(), Some(scope.repository))?;
            let snapshot: ReadingSnapshot = load(&cache, &session.key(&locator, Some(&scope))?)?;
            let issue = snapshot.issue.into_detail()?;
            if !route_auth.is_current()
                || issue.number != locator.number()
                || !same_repository(&issue.repository, locator.repository())
            {
                return None;
            }
            Some(CachedReading {
                issue,
                comments: snapshot
                    .comments
                    .filter(|comments| comments.per_page == per_page),
                scope,
                verified_at_ms: snapshot.verified_at_ms,
                authorization,
            })
        })
        .await
        .ok()
        .flatten()?;
        self.check(cancel).ok()?;
        cached.authorization.is_current().then_some(cached)
    }

    async fn prepare(
        &self,
        locator: &IssueLocator,
        cancel: &CancellationToken,
    ) -> Option<BodyWrite> {
        let locator = locator.clone();
        self.cache_commit(Some(cancel), false, move |session, cache| {
            let route_key = session.key(&locator, None)?;
            let route = cache.store().begin_write(cache.scope(), &route_key).ok()?;
            let (old_scope, route_entry) = load_observed::<ReadingScope>(&cache, &route_key);
            let authorization = old_scope.as_ref().and_then(|scope| {
                cache
                    .store()
                    .authorization(cache.scope(), Some(scope.repository))
            });
            let reading_key = old_scope
                .as_ref()
                .and_then(|scope| session.key(&locator, Some(scope)));
            let (old_reading, reading_entry) = match reading_key.clone() {
                Some(key) => {
                    let ticket = cache.store().begin_write(cache.scope(), &key).ok();
                    let observed = load_observed::<ReadingSnapshot>(&cache, &key).1;
                    (ticket, observed)
                }
                None => (None, None),
            };
            let mut observed = Vec::new();
            if let Some(entry) = route_entry {
                observed.push((route_key.clone(), entry));
            }
            if let (Some(key), Some(entry)) = (reading_key, reading_entry) {
                observed.push((key, entry));
            }
            let retired_binding = old_scope.as_ref().map(|scope| scope.binding);
            Some(BodyWrite {
                route,
                old_scope,
                old_reading,
                authorization,
                retired_binding,
                observed,
            })
        })
        .await
        .flatten()
    }

    /// Serialize the final context check and cache effect with account selection.
    /// Network reads and proof requests run outside the account commit lock.
    ///
    /// An invalidation or `no-store` cleanup is not gated on the caller's cancellation
    /// token: a denial or non-storable reply that already arrived stays true when the
    /// reader navigates away, and skipping the discard would leave the denied reading
    /// replayable. The account context and authorization stamp still veto the write.
    async fn cache_commit<T: Send + 'static>(
        &self,
        cancel: Option<&CancellationToken>,
        invalidate: bool,
        work: impl FnOnce(&Self, AccountCache) -> T + Send + 'static,
    ) -> Option<T> {
        let cache = self.cache.clone()?;
        let session = self.clone();
        let cancel = cancel.cloned();
        tokio::task::spawn_blocking(move || {
            #[cfg(test)]
            if invalidate
                && let Some(probe) = session.repository.service().take_reading_cleanup_probe()
            {
                probe.pause();
            }
            // Selection and replacement serialize on this lock, so the check and the
            // cache effect cannot be split by an account change.
            let _guard = session.repository.service().credential_commit.lock().ok()?;
            if !session.verify() {
                return None;
            }
            if !invalidate && cancel.as_ref().is_some_and(|token| token.is_cancelled()) {
                return None;
            }
            Some(work(&session, cache))
        })
        .await
        .ok()
        .flatten()
    }

    /// Discard the saved reading and report whether that actually retired a snapshot.
    ///
    /// A newer read can replace the same tickets while this cleanup waits, so the ticket discard
    /// is rejected as stale and the snapshot the viewer now has is not the one this reply was
    /// about. The representations this read observed are therefore retired by entry identity:
    /// exactly what it published over is removed, and a newer publication is left alone.
    async fn discard_reading(&self, write: BodyWrite) -> (bool, Option<[u8; 16]>) {
        self.cache_commit(None, true, move |_, cache| {
            let observed = write.observed;
            let binding = write.retired_binding;
            let mut retired = discard(&cache, write.route);
            if let Some(ticket) = write.old_reading {
                retired |= discard(&cache, ticket);
            }
            for (key, entry) in observed {
                retired |= cache
                    .store()
                    .discard_entry(cache.scope(), &key, &entry)
                    .unwrap_or(false);
            }
            (retired, binding.filter(|_| retired))
        })
        .await
        .unwrap_or((false, None))
    }

    pub(crate) async fn refresh_issue(
        &self,
        locator: &IssueLocator,
        limits: &IssueDetailLimits,
        cancel: CancellationToken,
    ) -> Refresh<LiveIssue> {
        let write = self.prepare(locator, &cancel).await;
        let no_durable_reading = write.is_none();
        let (client, transport) = self.read_client();
        let response = self
            .repository
            .read(cancel.clone(), |pat, cancel| async move {
                issue_detail::fetch_issue(&client, &pat, locator, limits, cancel).await
            })
            .await;
        let no_store = response.as_ref().is_ok_and(|reply| reply.value.no_store)
            || transport.is_some_and(|transport| transport.no_store());
        self.reject_credential(&response).await;
        let (result, (mut retired, retired_binding)) = self
            .finish_issue(locator, write, response, no_store, &cancel)
            .await;
        let invalidates = no_store || matches!(&result, Err(error) if error.invalidates_reading());
        retired |= no_durable_reading && invalidates;
        // Only the cleanup that actually ran can report retirement. A denial classified here but
        // whose discard was rejected as stale belongs to a reading a newer read already replaced.
        Refresh {
            result,
            no_store,
            retired,
            retired_binding,
            retired_generation: None,
        }
    }

    /// Returns the reply together with whether this read also retired the stored reading after the
    /// issue reply itself was storable (a repository identity `no-store`).
    async fn finish_issue(
        &self,
        locator: &IssueLocator,
        write: Option<BodyWrite>,
        response: Result<Scoped<issue_detail::IssueResponse<IssueDetail>>, IssueDetailError>,
        no_store: bool,
        cancel: &CancellationToken,
    ) -> (
        Result<LiveIssue, IssueDetailError>,
        (bool, Option<[u8; 16]>),
    ) {
        let Some((cache, mut write)) = self.cache.clone().zip(write) else {
            let invalidates = response
                .as_ref()
                .is_err_and(|error| error.invalidates_reading());
            return (
                self.check(cancel).and(response).map(|reply| LiveIssue {
                    issue: reply.value.value,
                    repository: None,
                    scope: None,
                    authorization: None,
                }),
                (invalidates, None),
            );
        };
        let invalidate = no_store || matches!(&response, Err(error) if error.invalidates_reading());
        if !invalidate {
            if let Err(error) = self.check(cancel) {
                return (Err(error), (false, None));
            }
        } else if !self.verify() {
            return (Err(GitHubError::StaleContext.into()), (false, None));
        }
        if write
            .authorization
            .as_ref()
            .is_some_and(|auth| !auth.is_current())
        {
            return (Err(GitHubError::StaleContext.into()), (false, None));
        }
        if invalidate {
            // A discard rejected as stale belongs to a reading a newer read already replaced, so
            // it must not report this one as retired.
            let (retired, binding) = self.discard_reading(write).await;
            return (
                self.check(cancel).and(response).map(|reply| LiveIssue {
                    issue: reply.value.value,
                    repository: None,
                    scope: None,
                    authorization: None,
                }),
                (retired, binding),
            );
        }
        let issue = match response {
            Ok(reply) => reply.value.value,
            Err(error) => return (Err(error), (false, None)),
        };
        let (repository, identity_no_store) = match self.confirm_repository(locator, cancel).await {
            Ok(confirmed) => confirmed,
            Err(error) => return (Err(error), (false, None)),
        };
        #[cfg(test)]
        if identity_no_store
            && let Some(probe) = self.repository.service().take_reading_cleanup_probe()
        {
            let _ = tokio::task::spawn_blocking(move || probe.pause()).await;
        }
        if identity_no_store && repository.is_none() {
            // The identity reply already said not to store. The account and authorization
            // checks still apply, but the reader's cancellation must not keep the previous
            // body and activity available offline.
            if !self.verify() {
                return (Err(GitHubError::StaleContext.into()), (false, None));
            }
            if write
                .authorization
                .as_ref()
                .is_some_and(|auth| !auth.is_current())
            {
                return (Err(GitHubError::StaleContext.into()), (false, None));
            }
            let (retired, binding) = self.discard_reading(write).await;
            let result = self.check(cancel).map(|_| LiveIssue {
                issue,
                repository,
                scope: None,
                authorization: None,
            });
            // Only a landed discard retired the snapshot the reader had. A newer read that
            // replaced these tickets keeps its body.
            return (result, (retired, binding));
        }
        if let Err(error) = self.check(cancel) {
            return (Err(error), (false, None));
        }
        if write
            .authorization
            .as_ref()
            .is_some_and(|auth| !auth.is_current())
        {
            return (Err(GitHubError::StaleContext.into()), (false, None));
        }
        let Some(repository_id) = repository else {
            let result = self.check(cancel).map(|_| LiveIssue {
                issue,
                repository,
                scope: None,
                authorization: None,
            });
            return (result, (false, None));
        };
        let authorization = cache.store().authorization(cache.scope(), repository);
        let old_scope = write.old_scope.take();
        let old_ticket = write.old_reading.take();
        let repository_changed = old_scope
            .as_ref()
            .is_some_and(|scope| scope.repository != repository_id);
        let (scope, ticket) =
            if !repository_changed && let Some((scope, ticket)) = old_scope.zip(old_ticket) {
                (scope, Some(ticket))
            } else {
                let scope = ReadingScope {
                    repository: repository_id,
                    binding: uuid::Uuid::new_v4().into_bytes(),
                };
                let key = self.key(locator, Some(&scope));
                let ticket = match self.new_ticket(locator, repository_id, key, cancel).await {
                    Ok(ticket) => ticket,
                    Err(error) => return (Err(error), (false, None)),
                };
                (scope, ticket)
            };
        let key = self.key(locator, Some(&scope));
        let dto = IssueSnapshotDto::from_detail(&issue);
        let auth = authorization.clone();
        let scope = self
            .cache_commit(Some(cancel), false, move |_, cache| {
                if !auth.as_ref()?.is_current() {
                    return None;
                }
                let comments =
                    load::<ReadingSnapshot>(&cache, &key?).and_then(|saved| saved.comments);
                let mut snapshot = ReadingSnapshot {
                    issue: dto,
                    comments,
                    verified_at_ms: now_ms(),
                };
                let bytes = encode(&snapshot).or_else(|| {
                    snapshot.comments = None;
                    encode(&snapshot)
                });
                let stored = ticket.zip(bytes).is_some_and(|(ticket, bytes)| {
                    store(
                        &cache,
                        ticket,
                        &bytes,
                        completeness(snapshot.comments.as_ref()),
                        false,
                    )
                });
                if !stored {
                    if repository_changed {
                        let _ = discard(&cache, write.route);
                    }
                    return None;
                }
                save(&cache, write.route, &scope, CacheCompleteness::Complete).then_some(scope)
            })
            .await
            .flatten();
        if let Err(error) = self.check(cancel) {
            return (Err(error), (false, None));
        }
        if authorization
            .as_ref()
            .is_some_and(|auth| !auth.is_current())
        {
            return (Err(GitHubError::StaleContext.into()), (false, None));
        }
        (
            Ok(LiveIssue {
                issue,
                repository,
                scope,
                authorization,
            }),
            (false, None),
        )
    }

    async fn confirm_repository(
        &self,
        locator: &IssueLocator,
        cancel: &CancellationToken,
    ) -> Result<(Option<u64>, bool), IssueDetailError> {
        let (client, transport) = self.read_client();
        let client = &client;
        let response = self
            .repository
            .read(cancel.clone(), |pat, cancel| async move {
                issue_detail::fetch_repository_identity(client, &pat, locator, cancel).await
            })
            .await;
        let no_store = transport.is_some_and(|transport| transport.no_store());
        match response {
            Ok(reply)
                if !no_store
                    && reply.value.id() > 0
                    && same_repository(reply.value.locator(), locator.repository()) =>
            {
                Ok((Some(reply.value.id()), false))
            }
            Err(RepositoryError::GitHub(GitHubError::Unauthorized)) => {
                let error = Err(GitHubError::Unauthorized.into());
                self.reject_credential::<()>(&error).await;
                error.map(|_| (None, no_store))
            }
            _ => Ok((None, no_store)),
        }
    }

    async fn new_ticket(
        &self,
        locator: &IssueLocator,
        repository: u64,
        key: Option<CacheKey>,
        cancel: &CancellationToken,
    ) -> Result<Option<CacheWrite>, IssueDetailError> {
        let Some(key) = key else { return Ok(None) };
        let begin = || {
            let key = key.clone();
            self.cache_commit(Some(cancel), false, move |_, cache| {
                cache.store().begin_write(cache.scope(), &key)
            })
        };
        match begin().await {
            Some(Ok(ticket)) => return Ok(Some(ticket)),
            Some(Err(CacheError::AccessDenied)) => {}
            _ => return Ok(None),
        }
        // Discovering the repo ID does not lift a quarantine. Establish a proof before
        // asking GitHub to confirm access again with the current fixed credentials.
        let session = self.repository.clone();
        let proof = tokio::task::spawn_blocking(move || {
            session
                .service()
                .begin_revalidation(session.context(), Some(repository))
        })
        .await;
        let Ok(Ok(proof)) = proof else {
            return Ok(None);
        };
        self.check(cancel)?;
        if self.confirm_repository(locator, cancel).await?.0 != Some(repository) {
            return Ok(None);
        }
        self.check(cancel)?;
        if self
            .repository
            .service()
            .permission_confirmed(self.context(), proof)
            .await
            .is_err()
        {
            return Ok(None);
        }
        Ok(begin().await.and_then(Result::ok))
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn refresh_comments(
        &self,
        locator: &IssueLocator,
        scope: Option<&ReadingScope>,
        collection: Option<[u8; 16]>,
        cursor: Option<&IssueCommentsCursor>,
        limits: &IssueDetailLimits,
        cancel: CancellationToken,
        persist: bool,
    ) -> Refresh<LiveComments> {
        let page = cursor.map_or(1, IssueCommentsCursor::page);
        let route = self.key(locator, None);
        let requested_scope = scope.cloned();
        let target = locator.clone();
        let work = self
            .cache_commit(Some(&cancel), false, move |session, cache| {
                let scope = load::<ReadingScope>(&cache, &route?)?;
                if requested_scope
                    .as_ref()
                    .is_some_and(|requested| requested != &scope)
                {
                    return None;
                }
                let authorization = cache
                    .store()
                    .authorization(cache.scope(), Some(scope.repository))?;
                let key = session.key(&target, Some(&scope))?;
                let ticket = cache.store().begin_write(cache.scope(), &key).ok()?;
                // The saved activity this reply is about. A ticket alone is not enough: a newer
                // read can reserve the same slot and then end without publishing, and a body
                // refresh republishes the entry with the same activity copied forward. The
                // collection identifies the activity itself across both.
                let (observed, observed_entry) = load_observed::<ReadingSnapshot>(&cache, &key);
                Some((
                    authorization,
                    key,
                    ticket,
                    observed
                        .and_then(|snapshot| snapshot.comments)
                        .map(|comments| comments.collection),
                    observed_entry,
                    scope.binding,
                    persist && requested_scope.is_some(),
                ))
            })
            .await
            .flatten();
        let (client, transport) = self.read_client();
        let response = self
            .repository
            .read(cancel.clone(), |pat, cancel| async move {
                issue_detail::fetch_timeline_page(&client, &pat, locator, cursor, limits, cancel)
                    .await
            })
            .await;
        let no_store = response.as_ref().is_ok_and(|reply| reply.value.no_store)
            || transport.is_some_and(|transport| transport.no_store());
        self.reject_credential(&response).await;
        let mut collection = if page == 1 {
            Some(uuid::Uuid::new_v4().into_bytes())
        } else {
            collection
        };
        let invalidate = matches!(&response, Err(error) if error.invalidates_reading());
        let result = self.check(&cancel).and(response);
        // A no-store activity reply also clears the saved activity. Both effects are only
        // reported once the write that performs them has landed.
        let mut retired = false;
        let mut retired_binding = None;
        if let Some((authorization, key, ticket, observed, observed_entry, binding, persist)) = work
        {
            let response = result.as_ref().ok().map(|reply| reply.value.value.clone());
            let per_page = limits.comments_per_page;
            let stamp = authorization.clone();
            // A discard rejected as stale leaves the newer representation alone, so it must not
            // report this reading as retired. Only a landed discard does.
            let outcome = self
                .cache_commit(Some(&cancel), invalidate || no_store, move |_, cache| {
                    if !stamp.is_current() {
                        return (false, false);
                    }
                    if invalidate {
                        let retired = discard(&cache, ticket)
                            || observed_entry.is_some_and(|entry| {
                                cache
                                    .store()
                                    .discard_entry(cache.scope(), &key, &entry)
                                    .unwrap_or(false)
                            });
                        return (false, retired);
                    }
                    let Some(mut snapshot) = load::<ReadingSnapshot>(&cache, &key) else {
                        return (false, false);
                    };
                    if no_store {
                        snapshot.comments = None;
                        // The saved activity is gone either way; report that only if the removal
                        // actually landed, so a stale ticket cannot retire a newer reading.
                        let cleared = save(
                            &cache,
                            ticket,
                            &snapshot,
                            CacheCompleteness::Partial {
                                reason: "comments are not saved".into(),
                            },
                        ) || observed.is_some_and(|activity| {
                            // A lost ticket leaves the previous body and activity in place. The
                            // activity is still not storable, so retire the observed activity by
                            // rewriting the entry without comments.
                            retire_saved_activity(&cache, &key, activity)
                        });
                        return (false, cleared);
                    }
                    let Some(response) = response.filter(|_| persist && page <= MAX_REPLAY_PAGES)
                    else {
                        return (false, false);
                    };
                    let Some(id) = collection else {
                        return (false, false);
                    };
                    if page == 1 {
                        snapshot.comments = Some(SavedComments {
                            collection: id,
                            last_page: 1,
                            per_page,
                            partial: response.next.is_some(),
                            timeline: SavedTimeline::new(response.entries),
                        });
                    } else {
                        let Some(saved) = snapshot.comments.as_mut().filter(|saved| {
                            saved.collection == id
                                && saved.last_page + 1 == page
                                && saved.partial
                                && saved.per_page == per_page
                        }) else {
                            return (false, false);
                        };
                        let Some(entries) = saved.timeline.activity.as_mut() else {
                            return (false, false);
                        };
                        extend_timeline(entries, response.entries);
                        saved.last_page = page;
                        saved.partial = response.next.is_some();
                    }
                    let Some(bytes) = encode(&snapshot) else {
                        if page == 1 {
                            snapshot.comments = None;
                            save(&cache, ticket, &snapshot, completeness(None));
                        }
                        return (false, false);
                    };
                    (
                        store(
                            &cache,
                            ticket,
                            &bytes,
                            completeness(snapshot.comments.as_ref()),
                            false,
                        ),
                        false,
                    )
                })
                .await
                .unwrap_or((false, false));
            let (persisted, discarded) = outcome;
            if !authorization.is_current() {
                return Refresh {
                    result: Err(GitHubError::StaleContext.into()),
                    no_store,
                    retired,
                    retired_binding: None,
                    retired_generation: None,
                };
            }
            retired = discarded;
            retired_binding = discarded.then_some(binding);
            if !persisted && result.is_ok() {
                collection = None;
            }
        }
        Refresh {
            result: self.check(&cancel).and(result).map(|reply| LiveComments {
                page: Scoped {
                    context: reply.context,
                    value: reply.value.value,
                },
                collection,
            }),
            no_store,
            retired,
            retired_binding,
            retired_generation: None,
        }
    }

    pub(crate) async fn fetch_status_metadata(
        &self,
        locator: &IssueLocator,
        cancel: CancellationToken,
    ) -> Result<IssueStatusMetadata, IssueDetailError> {
        self.check(&cancel)?;
        let client = self.repository.client();
        let locator = locator.clone();
        let response = self
            .repository
            .read(cancel.clone(), |pat, cancel| async move {
                issue_detail::status::fetch_metadata(client, &pat, &locator, cancel).await
            })
            .await
            .map(|scoped| scoped.value);
        self.reject_credential(&response).await;
        self.check(&cancel)?;
        response
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn set_status(
        &self,
        locator: &IssueLocator,
        repository_id: Option<u64>,
        scope: Option<&ReadingScope>,
        issue_node_id: &str,
        status_id: &str,
        duplicate_target: Option<&IssueLocator>,
        cancel: CancellationToken,
    ) -> Result<IssueStatusUpdate, IssueDetailError> {
        self.check(&cancel)?;
        let client = self.repository.client();
        let expected_number = locator.number();
        let issue_node_id = issue_node_id.to_string();
        let status_id = status_id.to_string();
        let duplicate_target = duplicate_target.cloned();
        let response = self
            .repository
            .read(cancel.clone(), |pat, cancel| async move {
                let duplicate_id = if let Some(target) = duplicate_target.as_ref() {
                    let (resolved_id, _) = issue_detail::status::resolve_duplicate_target(
                        client,
                        &pat,
                        target,
                        cancel.clone(),
                    )
                    .await?;
                    if resolved_id == issue_node_id {
                        return Err(IssueDetailError::InvalidInput {
                            field: "duplicate target issue",
                        });
                    }
                    Some(resolved_id)
                } else {
                    None
                };
                issue_detail::status::set_issue_status(
                    client,
                    &pat,
                    expected_number,
                    &issue_node_id,
                    &status_id,
                    duplicate_id.as_deref(),
                    cancel,
                )
                .await
            })
            .await
            .map(|scoped| scoped.value);
        self.reject_credential(&response).await;
        if response.is_ok() {
            self.invalidate_after_status_write(locator, repository_id, scope)
                .await;
        }
        self.check(&cancel)?;
        response
    }

    async fn invalidate_after_status_write(
        &self,
        locator: &IssueLocator,
        repository_id: Option<u64>,
        scope: Option<&ReadingScope>,
    ) {
        let Some(cache) = self.cache.clone() else {
            return;
        };
        let mut keys = Vec::new();
        if let Some(route_key) = self.key(locator, None) {
            keys.push(route_key);
        }
        if let Some(reading_scope) = scope
            && let Some(reading_key) = self.key(locator, Some(reading_scope))
        {
            keys.push(reading_key);
        }
        let repo_id = repository_id.or_else(|| scope.map(|reading_scope| reading_scope.repository));
        if let Some(repo_id) = repo_id {
            let config = self.repository.client().config();
            keys.extend(
                crate::data::page_cache::repository_issues::repository_issues_first_page_keys(
                    repo_id,
                    locator.owner(),
                    locator.name(),
                    self.context().active_login(),
                    config,
                ),
            );
        }
        if keys.is_empty() {
            return;
        }
        let _ = tokio::task::spawn_blocking(move || {
            for key in &keys {
                let _ = cache.store().invalidate(cache.scope(), key);
            }
        })
        .await;
    }

    pub(crate) async fn read_commit_authors(
        &self,
        commits: Vec<issue_detail::commit_authors::CommitIdentity>,
        cancel: CancellationToken,
    ) -> Option<Scoped<issue_detail::commit_authors::CommitAuthors>> {
        use crate::domain::profile::ProfileError;

        let client = self.repository.client();
        let reply = self
            .repository
            .read(cancel.clone(), |pat, cancel| async move {
                issue_detail::commit_authors::fetch(client, &pat, commits, cancel).await
            })
            .await;
        if let Err(ProfileError::GitHub(GitHubError::Unauthorized)) = &reply {
            let _ = self
                .repository
                .service()
                .credential_rejected(self.context())
                .await;
        }
        self.check(&cancel).ok()?;
        reply.ok()
    }

    async fn reject_credential<T>(&self, response: &Result<T, IssueDetailError>) {
        if matches!(
            response,
            Err(IssueDetailError::GitHub(GitHubError::Unauthorized))
        ) {
            let _ = self
                .repository
                .service()
                .credential_rejected(self.context())
                .await;
        }
    }

    fn read_client(&self) -> (Arc<GitHubClient>, Option<Arc<PageTransport>>) {
        let client = self.repository.client();
        if self.cache.is_none() {
            return (client.clone(), None);
        }
        let transport = Arc::new(PageTransport::recording(client.transport().clone()));
        (
            Arc::new(GitHubClient::new(
                client.config().clone(),
                transport.clone(),
            )),
            Some(transport),
        )
    }
}

fn same_repository(left: &RepositoryLocator, right: &RepositoryLocator) -> bool {
    left.owner().eq_ignore_ascii_case(right.owner())
        && left.name().eq_ignore_ascii_case(right.name())
}

/// Load a saved representation together with the entry identity it came from.
fn load_observed<T: DeserializeOwned>(
    cache: &AccountCache,
    key: &CacheKey,
) -> (Option<T>, Option<String>) {
    let Ok(CacheRead::Hit(lease)) = cache.store().read(cache.scope(), key) else {
        return (None, None);
    };
    let entry = lease.entry_id().to_string();
    let hit = lease.snapshot().ok().flatten();
    let Some(hit) = hit else {
        return (None, Some(entry));
    };
    if hit.bytes.len() > MAX_SNAPSHOT_BYTES {
        return (None, Some(entry));
    }
    (serde_json::from_slice(&hit.bytes).ok(), Some(entry))
}

fn load<T: DeserializeOwned>(cache: &AccountCache, key: &CacheKey) -> Option<T> {
    let CacheRead::Hit(lease) = cache.store().read(cache.scope(), key).ok()? else {
        return None;
    };
    let hit = lease.snapshot().ok().flatten()?;
    if hit.bytes.len() > MAX_SNAPSHOT_BYTES {
        return None;
    }
    serde_json::from_slice(&hit.bytes).ok()
}

fn completeness(comments: Option<&SavedComments>) -> CacheCompleteness {
    match comments {
        Some(comments) if !comments.partial && !comments.timeline.is_legacy() => {
            CacheCompleteness::Complete
        }
        _ => CacheCompleteness::Partial {
            reason: "activity has not been fully read".into(),
        },
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

fn encode(value: &impl Serialize) -> Option<Vec<u8>> {
    let bytes = serde_json::to_vec(value).ok()?;
    (bytes.len() <= MAX_SNAPSHOT_BYTES).then_some(bytes)
}

fn save(
    cache: &AccountCache,
    ticket: CacheWrite,
    value: &impl Serialize,
    completeness: CacheCompleteness,
) -> bool {
    encode(value).is_some_and(|bytes| store(cache, ticket, &bytes, completeness, false))
}

/// Retire the saved representation. Returns whether the discard landed; a ticket that a newer
/// read already replaced is rejected as stale and leaves the newer representation alone.
/// Remove the activity identified by `collection` without touching the body it may belong to.
///
/// An activity reply can lose its write ticket to a newer read that never published, or a body
/// refresh may have republished the entry with the same activity carried forward. Neither makes
/// the activity storable, so the saved activity matching `collection` is dropped; a newer
/// activity has a different collection and is left alone. Returns whether it changed anything.
fn retire_saved_activity(cache: &AccountCache, key: &CacheKey, collection: [u8; 16]) -> bool {
    let Ok(CacheRead::Hit(lease)) = cache.store().read(cache.scope(), key) else {
        return false;
    };
    let entry = lease.entry_id().to_string();
    let Some(hit) = lease.snapshot().ok().flatten() else {
        return false;
    };
    let Ok(mut snapshot) = serde_json::from_slice::<ReadingSnapshot>(&hit.bytes) else {
        return false;
    };
    if !snapshot
        .comments
        .as_ref()
        .is_some_and(|comments| comments.collection == collection)
    {
        return false;
    }
    snapshot.comments = None;
    let Some(bytes) = encode(&snapshot) else {
        return false;
    };
    let now = now_ms();
    cache
        .store()
        .rewrite_entry(
            cache.scope(),
            key,
            &entry,
            &bytes,
            CacheMetadata {
                representation_version: SNAPSHOT_VERSION,
                fetched_at_ms: now,
                verified_at_ms: now,
                completeness: CacheCompleteness::Partial {
                    reason: "comments are not saved".into(),
                },
                etag: None,
                last_modified: None,
                cache_control: None,
            },
        )
        .unwrap_or(false)
}

fn discard(cache: &AccountCache, ticket: CacheWrite) -> bool {
    let now = now_ms();
    let metadata = CacheMetadata {
        representation_version: SNAPSHOT_VERSION,
        fetched_at_ms: now,
        verified_at_ms: now,
        completeness: CacheCompleteness::Complete,
        etag: None,
        last_modified: None,
        cache_control: Some("no-store".into()),
    };
    matches!(
        cache.store().put(ticket, &[], metadata),
        Ok(WriteOutcome::NotStored)
    )
}

fn store(
    cache: &AccountCache,
    ticket: CacheWrite,
    bytes: &[u8],
    completeness: CacheCompleteness,
    no_store: bool,
) -> bool {
    let now = now_ms();
    let metadata = CacheMetadata {
        representation_version: SNAPSHOT_VERSION,
        fetched_at_ms: now,
        verified_at_ms: now,
        completeness,
        etag: None,
        last_modified: None,
        cache_control: no_store.then(|| "no-store".into()),
    };
    matches!(
        cache.store().put(ticket, bytes, metadata),
        Ok(WriteOutcome::Stored)
    )
}
