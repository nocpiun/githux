//! Durable, account-bound reading snapshots for the PR Conversation route.

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{sync::Arc, time::SystemTime};

use super::{AccountCache, RepositorySession, Scoped, issue_detail::SavedTimeline};
use crate::domain::{
    cache::{CacheCompleteness, CacheMetadata},
    error::GitHubError,
    issue_detail::{
        IssueCommentsCursor, IssueCommentsPage, IssueDetailError, IssueLocator, TimelineEntry,
        extend_timeline,
    },
    pr_conversation::{Conversation, ConversationReading, Target, access_denied},
    repository::RepositoryError,
};
use crate::github::{
    GitHubClient, RepositoryLimits,
    home::cache::PageTransport,
    issue_detail::{self, IssueDetailLimits},
    pr_conversation,
};
use crate::network::cancel::CancellationToken;
use crate::storage::cache::{
    CacheAuthorization, CacheError, CacheKey, CacheRead, CacheWrite, WriteOutcome,
};

const VERSION: u32 = 1;
// Bound restart work independently of the live, user-driven pagination.
const MAX_REPLAY_PAGES: u32 = 10;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ReadingScope {
    pub repository: u64,
    generation: [u8; 16],
}

pub(crate) type CommentCollection = [u8; 16];

#[derive(Serialize, Deserialize)]
struct CommentsSnapshot {
    collection: CommentCollection,
    #[serde(flatten)]
    timeline: SavedTimeline,
    has_next: bool,
}

pub(crate) struct CachedConversation {
    pub reading: ConversationReading,
    pub verified_at_ms: i64,
    pub scope: ReadingScope,
    pub authorization: CacheAuthorization,
    pub comments: Option<CachedComments>,
}

pub(crate) struct CachedComments {
    pub entries: Vec<TimelineEntry>,
    pub partial: bool,
}

pub(crate) struct Refresh<T, E> {
    pub result: Result<T, E>,
    pub no_store: bool,
}

pub(crate) struct LiveConversation {
    pub conversation: Conversation,
    pub repository: Option<u64>,
    pub cache_scope: Option<ReadingScope>,
}

pub(crate) struct LiveComments {
    pub page: Scoped<IssueCommentsPage>,
    pub collection: Option<CommentCollection>,
    pub authorization: Option<CacheAuthorization>,
}

#[derive(Clone)]
pub(crate) struct ConversationSession {
    session: RepositorySession,
    target: Target,
    locator: IssueLocator,
    cache: Option<AccountCache>,
}

struct BodyWrite {
    cache: AccountCache,
    route: CacheWrite,
    previous: Option<ReadingScope>,
    body: Option<CacheWrite>,
    authorization: Option<CacheAuthorization>,
}

impl ConversationSession {
    pub fn new(session: RepositorySession, target: Target, locator: IssueLocator) -> Self {
        let cache = session.service().cache(session.context());
        Self {
            session,
            target,
            locator,
            cache,
        }
    }

    pub fn verify(&self) -> bool {
        self.session.verify()
    }

    fn key(
        &self,
        resource: &str,
        scope: Option<&ReadingScope>,
        page: impl Serialize,
    ) -> Option<CacheKey> {
        let config = self.session.client().config();
        let parameters = serde_json::json!([
            self.locator.normalized_key(),
            config.base_url,
            config.accept,
            config.api_version,
            scope.map(|scope| scope.generation),
            page,
        ]);
        CacheKey::mutable(
            scope.map(|scope| scope.repository),
            true,
            resource,
            &parameters.to_string(),
            "pr-conversation-v1",
            VERSION,
        )
        .ok()
    }

    fn route_key(&self) -> Option<CacheKey> {
        self.key("pr-conversation-route", None, ())
    }

    fn body_key(&self, scope: &ReadingScope) -> Option<CacheKey> {
        self.key("pr-conversation-body", Some(scope), ())
    }

    fn comments_key(
        &self,
        scope: &ReadingScope,
        per_page: u32,
        page: u32,
        collection: Option<CommentCollection>,
    ) -> Option<CacheKey> {
        // A replacement always publishes to the replay entry point. Only continuations
        // are keyed by the collection created by a successful first page.
        let collection = collection.filter(|_| page > 1);
        self.key(
            "pr-conversation-comments",
            Some(scope),
            (per_page, page, collection),
        )
    }

    pub async fn cached(
        &self,
        limits: IssueDetailLimits,
        cancel: CancellationToken,
    ) -> Option<CachedConversation> {
        let cache = self.cache.clone()?;
        let session = self.clone();
        let token = cancel.clone();
        let snapshot = tokio::task::spawn_blocking(move || {
            let route_auth = cache.store().authorization(cache.scope(), None)?;
            let scope: ReadingScope = load(&cache, &session.route_key()?)?;
            let authorization = cache
                .store()
                .authorization(cache.scope(), Some(scope.repository))?;
            let body = load_snapshot(&cache, &session.body_key(&scope)?)?;
            let reading = serde_json::from_slice(&body.bytes).ok()?;
            let mut cached_comments = None;
            let mut collection = None;
            let mut legacy = false;
            for page in 1..=MAX_REPLAY_PAGES {
                if token.is_cancelled() || !authorization.is_current() || !route_auth.is_current() {
                    return None;
                }
                let key =
                    session.comments_key(&scope, limits.comments_per_page, page, collection)?;
                let Some(snapshot) = load::<CommentsSnapshot>(&cache, &key) else {
                    break;
                };
                if collection.is_some_and(|id| id != snapshot.collection) {
                    break;
                }
                collection = Some(snapshot.collection);
                let comments = cached_comments.get_or_insert_with(|| CachedComments {
                    entries: Vec::new(),
                    partial: true,
                });
                legacy |= snapshot.timeline.is_legacy();
                extend_timeline(&mut comments.entries, snapshot.timeline.into_entries());
                comments.partial = snapshot.has_next || legacy;
                if !snapshot.has_next {
                    break;
                }
            }
            route_auth.is_current().then_some(CachedConversation {
                reading,
                verified_at_ms: body.metadata.verified_at_ms,
                scope,
                authorization,
                comments: cached_comments,
            })
        })
        .await
        .ok()
        .flatten()?;
        (self.verify() && !cancel.is_cancelled() && snapshot.authorization.is_current())
            .then_some(snapshot)
    }

    async fn body_write(&self) -> Option<BodyWrite> {
        let cache = self.cache.clone()?;
        let session = self.clone();
        tokio::task::spawn_blocking(move || {
            let route_key = session.route_key()?;
            let previous = load::<ReadingScope>(&cache, &route_key);
            let route = cache.store().begin_write(cache.scope(), &route_key).ok()?;
            let body = previous.as_ref().and_then(|scope| {
                cache
                    .store()
                    .begin_write(cache.scope(), &session.body_key(scope)?)
                    .ok()
            });
            let authorization = previous.as_ref().and_then(|scope| {
                cache
                    .store()
                    .authorization(cache.scope(), Some(scope.repository))
            });
            Some(BodyWrite {
                cache,
                route,
                previous,
                body,
                authorization,
            })
        })
        .await
        .ok()
        .flatten()
    }

    pub async fn refresh(
        &self,
        cancel: CancellationToken,
    ) -> Refresh<LiveConversation, GitHubError> {
        let write = self.body_write().await;
        let authorization = write.as_ref().and_then(|write| write.authorization.clone());
        let (client, transport) = self.read_client();
        let result = self
            .session
            .read(cancel.clone(), |pat, cancel| async move {
                pr_conversation::fetch(&client, &pat, self.target.clone(), cancel).await
            })
            .await;
        let no_store = transport
            .as_ref()
            .is_some_and(|transport| transport.no_store());
        let result = match result {
            Ok(scoped) => {
                let (repository, reading) = scoped.value;
                let scope = match write {
                    Some(write) => {
                        self.finish_body_write(write, repository, &reading, no_store, &cancel)
                            .await
                    }
                    None => Ok(None),
                };
                scope.map(|cache_scope| LiveConversation {
                    conversation: Conversation {
                        target: self.target.clone(),
                        reading,
                    },
                    repository,
                    cache_scope,
                })
            }
            Err(error) => {
                if (no_store || access_denied(&error))
                    && let Some(write) = write
                {
                    self.forget_route(write).await;
                }
                Err(error)
            }
        };
        if matches!(result, Err(GitHubError::Unauthorized)) {
            let _ = self
                .session
                .service()
                .credential_rejected(self.session.context())
                .await;
        }
        let result = result.and_then(|live| {
            if authorization
                .as_ref()
                .is_some_and(|stamp| !stamp.is_current())
            {
                return Err(GitHubError::StaleContext);
            }
            Ok(live)
        });
        Refresh {
            result: self.check(&cancel).and(result),
            no_store,
        }
    }

    async fn finish_body_write(
        &self,
        mut write: BodyWrite,
        repository: Option<u64>,
        reading: &ConversationReading,
        no_store: bool,
        cancel: &CancellationToken,
    ) -> Result<Option<ReadingScope>, GitHubError> {
        let Some(repository) = repository.filter(|_| !no_store) else {
            self.forget_route(write).await;
            return Ok(None);
        };
        self.check(cancel)?;
        if write
            .authorization
            .as_ref()
            .is_some_and(|stamp| !stamp.is_current())
        {
            return Err(GitHubError::StaleContext);
        }
        let repository_changed = write
            .previous
            .as_ref()
            .is_some_and(|scope| scope.repository != repository);
        let previous = write
            .previous
            .take()
            .filter(|scope| scope.repository == repository);
        let (scope, ticket) = if let (Some(scope), Some(ticket)) = (previous, write.body.take()) {
            (scope, ticket)
        } else {
            // A new binding owns a distinct body key. The pre-request route ticket
            // must still be current before a reader can discover this new body.
            let scope = ReadingScope {
                repository,
                generation: uuid::Uuid::new_v4().into_bytes(),
            };
            let Some(key) = self.body_key(&scope) else {
                return Ok(None);
            };
            match self
                .new_body_ticket(&write.cache, key, repository, cancel)
                .await
            {
                Ok(Some(ticket)) => (scope, ticket),
                Ok(None) => {
                    if repository_changed {
                        self.forget_route(write).await;
                    }
                    return Ok(None);
                }
                Err(error) => {
                    self.forget_route(write).await;
                    return Err(error);
                }
            }
        };
        let session = self.clone();
        let reading = reading.clone();
        let cancel = cancel.clone();
        let stored = tokio::task::spawn_blocking(move || {
            session.check(&cancel).ok()?;
            let cache = &write.cache;
            save(cache, ticket, &reading, CacheCompleteness::Complete)?;
            save(cache, write.route, &scope, CacheCompleteness::Complete)?;
            Some(scope)
        })
        .await
        .ok()
        .flatten();
        Ok(stored)
    }

    async fn new_body_ticket(
        &self,
        cache: &AccountCache,
        key: CacheKey,
        repository: u64,
        cancel: &CancellationToken,
    ) -> Result<Option<CacheWrite>, GitHubError> {
        let begin_write = || {
            let cache = cache.clone();
            let key = key.clone();
            tokio::task::spawn_blocking(move || cache.store().begin_write(cache.scope(), &key))
        };
        match begin_write().await {
            Ok(Ok(ticket)) => return Ok(Some(ticket)),
            Ok(Err(CacheError::AccessDenied)) => {}
            _ => return Ok(None),
        }
        // PAT replacement removes the account-scoped route index. The PR reply supplies
        // the numeric ID, then a fresh repository request can prove it under a new ticket.
        let session = self.session.clone();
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
        match self
            .session
            .repository(
                self.target.repository.clone(),
                &RepositoryLimits::default(),
                cancel.clone(),
            )
            .await
        {
            Ok(reply) if reply.value.identity.id() == repository => {}
            Err(RepositoryError::GitHub(error)) if access_denied(&error) => return Err(error),
            _ => return Ok(None),
        }
        if self
            .session
            .service()
            .permission_confirmed(self.session.context(), proof)
            .await
            .is_err()
        {
            return Ok(None);
        }
        self.check(cancel)?;
        Ok(begin_write().await.ok().and_then(Result::ok))
    }

    /// Persist a confirmed invalidation even when the reader has already moved on.
    /// Cancellation only means the caller no longer needs the reply; it cannot make a
    /// denied or `no-store` representation safe to replay. The account context may still
    /// veto the write, because a selection change or replacement belongs to another
    /// partition and is not evidence about this resource.
    async fn forget_route(&self, write: BodyWrite) {
        let session = self.clone();
        let _ = tokio::task::spawn_blocking(move || {
            #[cfg(test)]
            if let Some(probe) = session.session.service().take_reading_cleanup_probe() {
                probe.pause();
            }
            // Selection and replacement serialize on this lock, so the check and the
            // discards cannot be split by an account change.
            let Ok(_guard) = session.session.service().credential_commit.lock() else {
                return;
            };
            if !session.verify() {
                return;
            }
            discard(&write.cache, write.route);
            if let Some(ticket) = write.body {
                discard(&write.cache, ticket);
            }
        })
        .await;
    }

    pub async fn refresh_comments(
        &self,
        scope: Option<ReadingScope>,
        collection: Option<CommentCollection>,
        cursor: Option<IssueCommentsCursor>,
        limits: IssueDetailLimits,
        cancel: CancellationToken,
        persist: bool,
    ) -> Refresh<LiveComments, IssueDetailError> {
        let page = cursor.as_ref().map_or(1, IssueCommentsCursor::page);
        let write = if let (Some(cache), Some(scope)) = (self.cache.clone(), scope.as_ref()) {
            let route_key = self.route_key();
            let page_key = (page == 1 || (page <= MAX_REPLAY_PAGES && collection.is_some()))
                .then(|| self.comments_key(scope, limits.comments_per_page, page, collection))
                .flatten();
            let scope = scope.clone();
            tokio::task::spawn_blocking(move || {
                let route_key = route_key?;
                if load::<ReadingScope>(&cache, &route_key).as_ref() != Some(&scope) {
                    return None;
                }
                let route = cache.store().begin_write(cache.scope(), &route_key).ok()?;
                let authorization = cache
                    .store()
                    .authorization(cache.scope(), Some(scope.repository))?;
                let ticket =
                    page_key.and_then(|key| cache.store().begin_write(cache.scope(), &key).ok());
                Some((cache, route, ticket, authorization))
            })
            .await
            .ok()
            .flatten()
        } else {
            None
        };
        let (client, transport) = self.read_client();
        let result = self
            .session
            .read(cancel.clone(), |pat, cancel| async move {
                let mut reply = issue_detail::fetch_timeline_page(
                    &client,
                    &pat,
                    &self.locator,
                    cursor.as_ref(),
                    &limits,
                    cancel.clone(),
                )
                .await?;
                issue_detail::reactions::enrich_reviews(&client, &pat, &mut reply.value, cancel)
                    .await;
                Ok::<_, IssueDetailError>(reply)
            })
            .await;
        let no_store = transport
            .as_ref()
            .is_some_and(|transport| transport.no_store());
        let denied =
            matches!(&result, Err(error) if error.is_missing() || error.is_auth_or_permission());
        if matches!(
            &result,
            Err(IssueDetailError::GitHub(GitHubError::Unauthorized))
        ) {
            let _ = self
                .session
                .service()
                .credential_rejected(self.session.context())
                .await;
        }
        let collection = if no_store {
            None
        } else if page == 1 {
            Some(uuid::Uuid::new_v4().into_bytes())
        } else {
            collection
        };
        let authorization = write.as_ref().map(|(_, _, _, stamp)| stamp.clone());
        if let Some((cache, route, ticket, stamp)) = write {
            let snapshot = result.as_ref().ok().and_then(|reply| {
                Some(CommentsSnapshot {
                    collection: collection?,
                    timeline: SavedTimeline::new(reply.value.value.entries.clone()),
                    has_next: reply.value.value.next.is_some(),
                })
            });
            let session = self.clone();
            let token = cancel.clone();
            let invalidated = denied || no_store;
            let _ = tokio::task::spawn_blocking(move || {
                #[cfg(test)]
                if denied
                    && let Some(probe) = session.session.service().take_reading_cleanup_probe()
                {
                    probe.pause();
                }
                // Selection and replacement serialize on this lock. A stale context is not
                // evidence about the resource; deleting while the old partition is still
                // authorized would lose the reading when the reader switches back.
                let Ok(_guard) = session.session.service().credential_commit.lock() else {
                    return;
                };
                if !session.verify() || !stamp.is_current() {
                    return;
                }
                // A confirmed denial or `no-store` reply must be persisted even when the
                // reader switched away; only a cancelled read with nothing to invalidate
                // is skipped.
                if !invalidated && session.check(&token).is_err() {
                    return;
                }
                if denied {
                    discard(&cache, route);
                }
                if let Some(ticket) = ticket {
                    if denied || no_store {
                        discard(&cache, ticket);
                    } else if persist && let Some(snapshot) = snapshot {
                        let completeness = if snapshot.has_next {
                            CacheCompleteness::Partial {
                                reason: "more activity available".into(),
                            }
                        } else {
                            CacheCompleteness::Complete
                        };
                        save(&cache, ticket, &snapshot, completeness);
                    }
                }
            })
            .await;
        }
        Refresh {
            result: self
                .check(&cancel)
                .map_err(IssueDetailError::from)
                .and(result)
                .and_then(|reply| {
                    if authorization
                        .as_ref()
                        .is_some_and(|stamp| !stamp.is_current())
                    {
                        return Err(GitHubError::StaleContext.into());
                    }
                    Ok(reply)
                })
                .map(|reply| LiveComments {
                    page: Scoped {
                        context: reply.context,
                        value: reply.value.value,
                    },
                    collection,
                    authorization,
                }),
            no_store,
        }
    }

    fn check(&self, cancel: &CancellationToken) -> Result<(), GitHubError> {
        if !self.verify() {
            return Err(GitHubError::StaleContext);
        }
        if cancel.is_cancelled() {
            return Err(GitHubError::Cancelled);
        }
        Ok(())
    }

    fn read_client(&self) -> (Arc<GitHubClient>, Option<Arc<PageTransport>>) {
        let client = self.session.client();
        if self.cache.is_none() {
            return (client.clone(), None);
        }
        // Observe cache directives even when the adapter rejects the HTTP/GraphQL response.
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

fn load<T: DeserializeOwned>(cache: &AccountCache, key: &CacheKey) -> Option<T> {
    serde_json::from_slice(&load_snapshot(cache, key)?.bytes).ok()
}

fn load_snapshot(
    cache: &AccountCache,
    key: &CacheKey,
) -> Option<crate::domain::cache::CacheSnapshot> {
    let CacheRead::Hit(lease) = cache.store().read(cache.scope(), key).ok()? else {
        return None;
    };
    lease.snapshot().ok().flatten()
}

fn metadata(completeness: CacheCompleteness, no_store: bool) -> CacheMetadata {
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |duration| duration.as_millis() as i64);
    CacheMetadata {
        representation_version: VERSION,
        fetched_at_ms: now,
        verified_at_ms: now,
        completeness,
        etag: None,
        last_modified: None,
        cache_control: no_store.then(|| "no-store".into()),
    }
}

fn save(
    cache: &AccountCache,
    ticket: CacheWrite,
    snapshot: &impl Serialize,
    completeness: CacheCompleteness,
) -> Option<()> {
    let bytes = serde_json::to_vec(snapshot).ok()?;
    let outcome = cache
        .store()
        .put(ticket, &bytes, metadata(completeness, false))
        .ok()?;
    matches!(outcome, WriteOutcome::Stored).then_some(())
}

fn discard(cache: &AccountCache, ticket: CacheWrite) {
    let _ = cache
        .store()
        .put(ticket, &[], metadata(CacheCompleteness::Complete, true));
}
