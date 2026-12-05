//! Persistent page snapshots composed with the existing authenticated adapters.
//! Formal Shell assembly is deliberately a separate task.
use super::{PageReadSession, ProfileReadme, RepositoryReadContext, Scoped};
use crate::{
    domain::{
        cache::{CacheCompleteness, CacheMetadata, CacheMiss},
        error::GitHubError,
    },
    github::{
        client::GitHubClient,
        home::cache::{Exchange, PageTransport},
    },
    network::cancel::CancellationToken,
    storage::cache::{CacheError, CacheKey, CacheRead, CacheScope, CacheStore, EntryRevision},
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[cfg(test)]
mod authorization_tests;
#[cfg(test)]
mod capacity_tests;
#[cfg(test)]
mod description_tests;
#[cfg(test)]
mod graphql_feed_tests;
#[cfg(test)]
mod localhost_tests;
mod profile_owned;
#[cfg(test)]
mod readme_tests;
mod reads;
pub(crate) mod repository_issues;
mod repository_pulls;
#[cfg(test)]
mod revocation_tests;
#[cfg(test)]
mod tests;

const VERSION: u32 = 1;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageReadMode {
    Online,
    Offline,
}
/// One logical collection generation, shared by the first page and its
/// continuation pages.
///
/// Source pages are positional (`page=2`), but a first-page replacement can shift
/// every boundary. Continuing an older, separately cached page would then silently
/// omit or duplicate activities, so continuations are bound to the generation the
/// displayed first page was read under. Historical reads take the generation from
/// the stored first-page snapshot, never from the caller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FeedCollection {
    /// Continuation of the snapshot this first-page read just produced.
    Fresh,
    /// Continuation of an already published collection.
    Generation(CollectionGeneration),
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CollectionGeneration(u64);
impl CollectionGeneration {
    fn from_cursor(cursor: u64) -> Self {
        Self(cursor)
    }
    /// Stable suffix for a page representation so a continuation cached under a
    /// replaced first page is neither read nor mistaken for the current one.
    pub fn suffix(self) -> String {
        format!("-c{:016x}", self.0)
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageOrigin {
    Network,
    HistoricalSnapshot,
}
#[derive(Debug)]
pub enum PageValue<T> {
    Value {
        value: T,
        origin: PageOrigin,
        metadata: CacheMetadata,
    },
    Miss(CacheMiss),
}
#[derive(Debug)]
pub enum PageCacheError<E> {
    Read(E),
    Cache(CacheError),
    Context(GitHubError),
}
#[derive(Serialize, Deserialize)]
struct SnapshotV1 {
    version: u32,
    exchanges: Vec<Exchange>,
    /// Present only for a Feed first page: the generation that binds its
    /// continuations. Older snapshots simply have none and never match a
    /// continuation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    collection: Option<u64>,
}

#[derive(Clone)]
pub struct CachedPageReadSession {
    session: PageReadSession,
    store: CacheStore,
    scope: CacheScope,
}

impl CachedPageReadSession {
    /// The caller supplies the app's store clone and saved-account scope.
    pub fn new(
        session: PageReadSession,
        store: CacheStore,
        scope: CacheScope,
    ) -> Result<Self, CacheError> {
        if scope.account() != &session.context().auth().account || !session.verify() {
            return Err(CacheError::AccessDenied);
        }
        Ok(Self {
            session,
            store,
            scope,
        })
    }
    pub fn context(&self) -> &RepositoryReadContext {
        self.session.context()
    }
    #[cfg(test)]
    pub(crate) fn scope(&self) -> &CacheScope {
        &self.scope
    }
    pub fn verify(&self) -> bool {
        self.session.verify()
    }
    fn guard<E>(&self, cancel: &CancellationToken) -> Result<(), PageCacheError<E>> {
        if !self.verify() {
            return Err(PageCacheError::Context(GitHubError::StaleContext));
        }
        if cancel.is_cancelled() {
            return Err(PageCacheError::Context(GitHubError::Cancelled));
        }
        Ok(())
    }
    fn key(
        &self,
        repository: Option<u64>,
        resource: &str,
        parameters: serde_json::Value,
        partial: bool,
    ) -> Result<CacheKey, CacheError> {
        let config = self.session.page_client().config();
        let request = serde_json::json!({"login":self.session.login().as_str(), "parameters":parameters, "base":config.base_url, "accept":config.accept, "api":config.api_version, "partial":partial}).to_string();
        CacheKey::mutable(
            repository,
            true,
            resource,
            &request,
            "page-response-set-v1",
            VERSION,
        )
    }
    /// Capture the first-page representations that a denial may retire, before the network
    /// read starts. `collection` is the first-page generation this read belongs to; a
    /// continuation captures that generation plus any older fallback variant the first-page
    /// read would have used, while a newer replacement is preserved.
    async fn list_first_page_entries(
        &self,
        repository: u64,
        resource: &str,
        parameters: serde_json::Value,
        collection: Option<CollectionGeneration>,
    ) -> Vec<(CacheKey, Option<EntryRevision>)> {
        let keys: Vec<CacheKey> = [false, true]
            .into_iter()
            .filter_map(|partial| {
                self.key(Some(repository), resource, parameters.clone(), partial)
                    .ok()
            })
            .collect();
        self.blocking::<_, crate::domain::repository::RepositoryError>(move |store, scope| {
            let mut slots = Vec::new();
            for key in keys {
                let revision = store.entry_revision(&scope, &key);
                slots.push(FirstPageSlot { key, revision });
            }
            Ok(select_first_page_entries(slots, collection))
        })
        .await
        .unwrap_or_default()
    }

    /// Durably retire the captured first-page representations and then try physical deletion.
    ///
    /// The retirement marker is committed before any delete, so a read or an already issued
    /// lease misses the denied bytes even while deletion cannot commit; `recover` finishes the
    /// removal later. Newer replacements are neither retired nor deleted. When even the marker
    /// cannot be committed the denial cannot be enforced, so the storage failure is reported
    /// instead of silently returning an SSO error over replayable rows.
    async fn forget_denied_list(
        &self,
        entries: Vec<(CacheKey, Option<EntryRevision>)>,
    ) -> Result<(), CacheError> {
        if entries.is_empty() {
            return Ok(());
        }
        self.blocking::<_, crate::domain::repository::RepositoryError>(move |store, scope| {
            store.retire_entries(&scope, &entries)?;
            let exact: Vec<_> = entries
                .into_iter()
                .filter_map(|(key, revision)| Some((key, revision?)))
                .collect();
            if !exact.is_empty() {
                let _ = store.invalidate_entries(&scope, &exact);
            }
            Ok(())
        })
        .await
        .map_err(|error| match error {
            PageCacheError::Cache(error) => error,
            _ => CacheError::Stale,
        })
    }
    async fn blocking<T: Send + 'static, E>(
        &self,
        work: impl FnOnce(CacheStore, CacheScope) -> Result<T, CacheError> + Send + 'static,
    ) -> Result<T, PageCacheError<E>> {
        let store = self.store.clone();
        let scope = self.scope.clone();
        let session = self.session.clone();
        let result = tokio::task::spawn_blocking(move || {
            session
                .cache_access(|| work(store, scope))
                .map_err(|_| CacheError::Stale)?
        })
        .await;
        if !self.verify() {
            return Err(PageCacheError::Context(GitHubError::StaleContext));
        }
        result
            .map_err(|_| PageCacheError::Cache(CacheError::Io))?
            .map_err(PageCacheError::Cache)
    }
    #[allow(clippy::too_many_arguments)]
    async fn read<T, E, F, Fut>(
        &self,
        mode: PageReadMode,
        repository: Option<u64>,
        resource: &str,
        parameters: serde_json::Value,
        cancel: CancellationToken,
        read: F,
        completeness: impl FnOnce(&T) -> CacheCompleteness,
        collection: Option<CollectionGeneration>,
    ) -> Result<Scoped<PageValue<T>>, PageCacheError<E>>
    where
        F: FnOnce(PageReadSession) -> Fut,
        Fut: Future<Output = Result<Scoped<T>, E>>,
    {
        self.read_list(
            mode,
            repository,
            resource,
            parameters,
            cancel,
            read,
            completeness,
            collection,
            |_| None,
        )
        .await
    }

    /// [`Self::read`] with a probe that names an explicit list refusal in the typed result.
    ///
    /// A refusal that already arrived must be visible to the adapter even when the caller
    /// cancelled the read (navigation abandoning a neighbor prefetch): the adapter retires the
    /// denied rows and then applies cancellation to the reply. The probe only reads the main
    /// list result, so an optional enrichment failure can never be mistaken for a list refusal,
    /// and callers that pass `|_| None` keep the original cancellation precedence.
    #[allow(clippy::too_many_arguments)]
    async fn read_list<T, E, F, Fut>(
        &self,
        mode: PageReadMode,
        repository: Option<u64>,
        resource: &str,
        parameters: serde_json::Value,
        cancel: CancellationToken,
        read: F,
        completeness: impl FnOnce(&T) -> CacheCompleteness,
        collection: Option<CollectionGeneration>,
        refusal: impl Fn(&E) -> Option<Option<String>>,
    ) -> Result<Scoped<PageValue<T>>, PageCacheError<E>>
    where
        F: FnOnce(PageReadSession) -> Fut,
        Fut: Future<Output = Result<Scoped<T>, E>>,
    {
        self.guard(&cancel)?;
        let authorization = self
            .store
            .authorization(&self.scope, repository)
            .ok_or(PageCacheError::Cache(CacheError::Stale))?;
        let key = self
            .key(repository, resource, parameters.clone(), false)
            .map_err(PageCacheError::Cache)?;
        let partial = self
            .key(repository, resource, parameters, true)
            .map_err(PageCacheError::Cache)?;
        let (transport, cached, tickets, lease) = match mode {
            PageReadMode::Offline => {
                let loaded = self
                    .blocking(move |store, scope| {
                        let mut missing = CacheMiss::NotCached;
                        for key in [key, partial] {
                            match store.read(&scope, &key)? {
                                CacheRead::Miss(reason) => {
                                    if reason != CacheMiss::NotCached {
                                        missing = reason;
                                    }
                                }
                                CacheRead::Hit(lease) => {
                                    if let Some(snapshot) = lease.snapshot()? {
                                        match serde_json::from_slice::<SnapshotV1>(&snapshot.bytes)
                                        {
                                            Ok(dto) if dto.version == VERSION => {
                                                return Ok(Ok((dto, snapshot.metadata, lease)));
                                            }
                                            Ok(_) => missing = CacheMiss::RepresentationVersion,
                                            Err(_) => missing = CacheMiss::Corrupt,
                                        }
                                    }
                                }
                            }
                        }
                        Ok(Err(missing))
                    })
                    .await?;
                self.guard(&cancel)?;
                let (dto, metadata, lease) = match loaded {
                    Ok(value) => value,
                    Err(reason) => {
                        return Ok(Scoped {
                            context: self.context().clone(),
                            value: PageValue::Miss(reason),
                        });
                    }
                };
                // A continuation may only replay a first-page snapshot of the
                // generation it belongs to. Replaced or legacy first pages have a
                // different (or missing) generation, so the continuation is a
                // miss instead of a silently inconsistent collection.
                if let Some(expected) = collection
                    && dto.collection != Some(expected.0)
                {
                    return Ok(Scoped {
                        context: self.context().clone(),
                        value: PageValue::Miss(CacheMiss::NotCached),
                    });
                }
                (
                    Arc::new(PageTransport::replay(dto.exchanges)),
                    Some(metadata),
                    None,
                    Some(lease),
                )
            }
            PageReadMode::Online => {
                let tickets = self
                    .blocking(move |store, scope| {
                        Ok((
                            store.begin_write(&scope, &key)?,
                            store.begin_write(&scope, &partial)?,
                        ))
                    })
                    .await?;
                (
                    Arc::new(PageTransport::recording(
                        self.session.page_client().transport().clone(),
                    )),
                    None,
                    Some(tickets),
                    None,
                )
            }
        };
        let client = Arc::new(GitHubClient::new(
            self.session.page_client().config().clone(),
            transport.clone(),
        ));
        // An offline replay answers from local storage, so it must not wait for a network permit:
        // the cache-first paint has to stay available while the network reads it runs beside hold
        // every request slot.
        let result = match mode {
            PageReadMode::Offline => read(self.session.with_local_page_client(client)).await,
            PageReadMode::Online => read(self.session.with_page_client(client)).await,
        };
        if !authorization.is_current() {
            return Err(PageCacheError::Cache(CacheError::Stale));
        }
        if !self.verify() {
            return Err(PageCacheError::Context(GitHubError::StaleContext));
        }
        if transport.rejected() {
            self.blocking(move |store, scope| {
                store.access_event(
                    &scope,
                    crate::storage::cache::AccessEvent::CredentialRejected,
                )
            })
            .await?;
            return Err(PageCacheError::Context(GitHubError::Unauthorized));
        }
        if let Some(lease) = lease {
            let valid = self
                .blocking(move |_, _| Ok(lease.snapshot()?.is_some()))
                .await?;
            if !valid {
                return Err(PageCacheError::Cache(CacheError::AccessDenied));
            }
        }
        let stamp = now();
        // A restricted Releases response supersedes every saved representation
        // that can expose the same notes or asset metadata.
        let release_access_limited = matches!(
            resource,
            "repository-releases" | "repository-release-page" | "repository-release-detail"
        ) && transport.release_access_limited();
        // no-store invalidates both the complete and partial slots even when a
        // later dependency fails. Tickets prevent an older response deleting new data.
        if (transport.no_store() || release_access_limited)
            && let Some((complete, partial)) = tickets
        {
            let metadata = metadata(stamp, CacheCompleteness::Complete, true);
            let invalidation = self
                .blocking(move |store, _| {
                    if release_access_limited {
                        // Old lists, latest snapshots and exact details would otherwise
                        // remain reachable offline through a different representation.
                        store.invalidate_repository_resources(
                            &complete,
                            &[
                                "repository-releases",
                                "repository-latest-release",
                                "repository-release-page",
                                "repository-release-detail",
                            ],
                        )
                    } else {
                        store.put(complete, &[], metadata.clone())?;
                        store.put(partial, &[], metadata)?;
                        Ok(())
                    }
                })
                .await;
            // A superseded write ticket means a newer request owns this slot, so this reply
            // cannot invalidate it. That says nothing about the refusal that already arrived:
            // report it as such, after the account and authorization checks, so the adapter
            // retires the captured first page instead of leaving it replayable.
            let invalidated = invalidation.is_ok();
            if !self.verify() {
                return Err(PageCacheError::Context(GitHubError::StaleContext));
            }
            if !authorization.is_current() {
                return Err(PageCacheError::Cache(CacheError::Stale));
            }
            let refusal = result.as_ref().err().and_then(&refusal);
            let value = match result {
                Ok(value) => {
                    self.guard(&cancel)?;
                    if !invalidated {
                        invalidation?;
                    }
                    value.value
                }
                Err(error) => {
                    // The refusal outranks both the superseded ticket and cancellation, but
                    // only after the account and authorization checks above.
                    if let Some(authorization_url) = refusal {
                        return Err(PageCacheError::Context(GitHubError::SsoRequired {
                            authorization_url,
                        }));
                    }
                    if !invalidated {
                        invalidation?;
                    }
                    return Err(PageCacheError::Read(error));
                }
            };
            Ok(Scoped {
                context: self.context().clone(),
                value: PageValue::Value {
                    metadata: self::metadata(stamp, completeness(&value), true),
                    value,
                    origin: PageOrigin::Network,
                },
            })
        } else {
            // Account, authorization and lease checks above still gate this reply. Only then
            // does an already arrived refusal outrank the caller's cancellation, so the
            // adapter can retire the denied rows before reporting the cancellation.
            if let Err(error) = &result
                && cancel.is_cancelled()
                && let Some(authorization_url) = refusal(error)
            {
                return Err(PageCacheError::Context(GitHubError::SsoRequired {
                    authorization_url,
                }));
            }
            self.guard(&cancel)?;
            let value = result.map_err(PageCacheError::Read)?.value;
            let observed = completeness(&value);
            let mut metadata = cached
                .unwrap_or_else(|| metadata_with_collection(stamp, observed.clone(), collection));
            // Replay uses the caller's current Feed deduplication set. A newly
            // exposed unresolved event must never inherit Complete provenance.
            if observed != CacheCompleteness::Complete {
                metadata.completeness = observed.clone();
            }
            let origin = if tickets.is_some() {
                PageOrigin::Network
            } else {
                PageOrigin::HistoricalSnapshot
            };
            if let Some((complete, partial)) = tickets {
                let ticket = if observed == CacheCompleteness::Complete {
                    complete
                } else {
                    partial
                };
                let exchanges = transport.exchanges();
                let stored_metadata = metadata.clone();
                let stored_collection = collection.map(|value| value.0);
                self.blocking(move |store, _| {
                    let bytes = serde_json::to_vec(&SnapshotV1 {
                        version: VERSION,
                        exchanges,
                        collection: stored_collection,
                    })
                    .map_err(|_| CacheError::Corrupt)?;
                    match store.put(ticket, &bytes, stored_metadata) {
                        Ok(_) | Err(CacheError::TooLarge | CacheError::Capacity) => Ok(()),
                        Err(error) => Err(error),
                    }
                })
                .await?;
            }
            self.guard(&cancel)?;
            if !authorization.is_current() {
                return Err(PageCacheError::Cache(CacheError::Stale));
            }
            Ok(Scoped {
                context: self.context().clone(),
                value: PageValue::Value {
                    value,
                    origin,
                    metadata,
                },
            })
        }
    }
}
/// One stored first-page slot as observed before a denied read. `revision` keeps the
/// lookup error so an unreadable slot is never mistaken for an empty one.
struct FirstPageSlot {
    key: CacheKey,
    revision: Result<Option<(EntryRevision, Option<String>, i64)>, CacheError>,
}

/// Pick the slots a denial must retire. An unreadable slot is always included: it may hold
/// the denied bytes, so it is retired without a revision instead of skipped. When the served
/// generation is identified, only that generation and older representations are retired; a
/// newer first page survives. A snapshot without a collection validator is a legacy
/// representation that cannot be proven newer, so it is retired as well. When the served
/// generation cannot be identified, every slot is retired, because no replacement published
/// during this read can outrank a first page whose identity is unknown.
fn select_first_page_entries(
    slots: Vec<FirstPageSlot>,
    collection: Option<CollectionGeneration>,
) -> Vec<(CacheKey, Option<EntryRevision>)> {
    struct Observed {
        key: CacheKey,
        revision: Option<EntryRevision>,
        generation: Option<CollectionGeneration>,
        fetched_at: Option<i64>,
    }
    let observed: Vec<Observed> = slots
        .into_iter()
        .filter_map(|slot| match slot.revision {
            // Nothing stored under this key: there is nothing to retire.
            Ok(None) => None,
            Ok(Some((revision, validator, fetched_at))) => Some(Observed {
                key: slot.key,
                revision: Some(revision),
                generation: collection_from_validator(validator.as_deref()),
                fetched_at: Some(fetched_at),
            }),
            // Unreadable: it may hold the denied bytes.
            Err(_) => Some(Observed {
                key: slot.key,
                revision: None,
                generation: None,
                fetched_at: None,
            }),
        })
        .collect();
    let Some(expected) = collection else {
        return observed
            .into_iter()
            .map(|slot| (slot.key, slot.revision))
            .collect();
    };
    let Some(served_at) = observed
        .iter()
        .filter(|slot| slot.generation == Some(expected))
        .filter_map(|slot| slot.fetched_at)
        .max()
    else {
        return observed
            .into_iter()
            .map(|slot| (slot.key, slot.revision))
            .collect();
    };
    observed
        .into_iter()
        .filter(|slot| match (slot.fetched_at, slot.generation) {
            // A snapshot with no collection validator is a legacy representation. It cannot
            // be shown to be newer than the served first page, so a denial retires it too.
            (Some(_), None) => true,
            (Some(fetched_at), Some(generation)) => {
                generation == expected || fetched_at <= served_at
            }
            // Unreadable: keep it so the denied bytes cannot survive.
            (None, _) => true,
        })
        .map(|slot| (slot.key, slot.revision))
        .collect()
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .min(i64::MAX as u128) as i64
}
/// SSO carries explicit restriction evidence for the denied list. An unqualified
/// 403/404 remains ambiguous and must not delete saved rows.
fn list_sso_denied(error: &crate::domain::repository::RepositoryError) -> bool {
    matches!(
        error,
        crate::domain::repository::RepositoryError::GitHub(GitHubError::SsoRequired { .. })
            | crate::domain::repository::RepositoryError::SsoPartial { .. }
    )
}

fn metadata(stamp: i64, completeness: CacheCompleteness, no_store: bool) -> CacheMetadata {
    CacheMetadata {
        representation_version: VERSION,
        fetched_at_ms: stamp,
        verified_at_ms: stamp,
        completeness,
        etag: None,
        last_modified: None,
        cache_control: no_store.then(|| "no-store".into()),
    }
}
fn partial(complete: bool, reason: &str) -> CacheCompleteness {
    if complete {
        CacheCompleteness::Complete
    } else {
        CacheCompleteness::Partial {
            reason: reason.into(),
        }
    }
}
/// The first-page snapshot records its collection generation in the cache
/// metadata validator. Continuations compare against it before replaying.
fn metadata_with_collection(
    stamp: i64,
    completeness: CacheCompleteness,
    collection: Option<CollectionGeneration>,
) -> CacheMetadata {
    let mut metadata = metadata(stamp, completeness, false);
    metadata.etag = collection.map(|value| format!("collection:{}", value.0));
    metadata
}
pub(crate) fn metadata_feed_collection(metadata: &CacheMetadata) -> Option<CollectionGeneration> {
    collection_from_validator(metadata.etag.as_deref())
}

fn collection_from_validator(value: Option<&str>) -> Option<CollectionGeneration> {
    value
        .and_then(|value| value.strip_prefix("collection:"))
        .and_then(|value| value.parse::<u64>().ok())
        .map(CollectionGeneration::from_cursor)
}
/// Stable, non-secret generation for one first-page Feed snapshot. It only has to
/// differ between two reads of the same query, never to be agreed across processes.
pub fn new_collection_generation() -> CollectionGeneration {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let sequence = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64;
    CollectionGeneration::from_cursor(stamp ^ sequence.rotate_left(17))
}
