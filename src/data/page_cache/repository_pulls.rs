//! Persistent page snapshots for the repository `Pull requests` list.
//!
//! The repository Issues list established the shape this adapter follows: a first page is
//! stored per account, repository id, filter and request representation. A pull request list
//! is positional, so this adapter also keeps the continuation pages the reader actually paged
//! through, each bound to the generation of the first page it was appended to. Rows loaded
//! under one first page can therefore be restored offline as a known prefix, while pages from
//! another first page (another filter, another refresh) can never be joined to them.
//!
//! Everything about storage, `no-store`, revocation events, atomic publication and replay
//! comes from [`super::CachedPageReadSession`]; this module only names the pull request
//! request identity, its generation and the bounded restore loop.

use super::{
    CachedPageReadSession, CollectionGeneration, PageCacheError, PageReadMode, PageValue,
    metadata_feed_collection, new_collection_generation,
};
use crate::data::{Scoped, repository_pulls::PullPageRead};
use crate::domain::cache::CacheCompleteness;
use crate::domain::error::GitHubError;
use crate::domain::repository::{Completeness, RepositoryError, RepositoryIdentity};
use crate::domain::repository_pulls::{PullFilter, PullListPage, PullPageCursor};
use crate::github::repository_pulls::PullListLimits;
use crate::network::cancel::CancellationToken;
use crate::storage::cache::{AccessEvent, CacheError, CacheKey, CacheRead};

#[cfg(test)]
mod tests;

/// How many stored pages one offline restore may replay. The list is a reading aid, not a
/// mirror of the repository: a handful of pages covers the rows a reader actually visited and
/// keeps one restore bounded in rows, bytes and time.
const MAX_RESTORED_PAGES: usize = 4;
/// A second bound on restored rows, so a small `per_page` cannot multiply the page budget.
const MAX_RESTORED_ROWS: usize = 200;

impl CachedPageReadSession {
    /// Read one page for the repository `Pull requests` tab.
    ///
    /// The first page of a filter starts a collection generation and is stored with it. A
    /// continuation is stored under that same generation, so a later first-page replacement
    /// (a refresh or the other filter) makes the old continuation unreachable instead of
    /// silently mixing two list versions.
    #[cfg(test)]
    pub(crate) async fn repository_pulls_online(
        &self,
        repository: &RepositoryIdentity,
        filter: PullFilter,
        limits: &PullListLimits,
        cursor: Option<&PullPageCursor>,
        collection: Option<CollectionGeneration>,
        cancel: CancellationToken,
    ) -> Result<PullListPage, PageCacheError<RepositoryError>> {
        let reply = self
            .repository_pulls_read(repository, filter, limits, cursor, collection, cancel)
            .await?;
        if reply.persisted
            && let (Some(cursor), Some(collection)) = (cursor, collection)
        {
            self.remember_pull_page(repository, filter, limits, collection, cursor.page())
                .await;
        }
        Ok(reply.page)
    }

    pub(crate) async fn repository_pulls_read(
        &self,
        repository: &RepositoryIdentity,
        filter: PullFilter,
        limits: &PullListLimits,
        cursor: Option<&PullPageCursor>,
        collection: Option<CollectionGeneration>,
        cancel: CancellationToken,
    ) -> Result<PullPageRead, PageCacheError<RepositoryError>> {
        let first = cursor.is_none();
        let generation = if first {
            Some(collection.unwrap_or_else(new_collection_generation))
        } else {
            collection
        };
        let collection_filter = if first { None } else { generation };
        let denied_entries = self
            .list_first_page_entries(
                repository.id(),
                "repository-pulls",
                pull_first_parameters(repository, filter, limits),
                collection_filter,
            )
            .await;
        let cached = if first {
            self.repository_pulls(
                PageReadMode::Online,
                repository,
                filter,
                limits,
                generation,
                cancel.clone(),
            )
            .await
        } else if let (Some(cursor), Some(generation)) = (cursor, generation) {
            self.repository_pulls_page(
                PageReadMode::Online,
                repository,
                filter,
                limits,
                cursor,
                generation,
                cancel.clone(),
            )
            .await
        } else {
            // Without a first-page generation there is nothing safe to append to; the live
            // list keeps working but this page is not persisted.
            self.guard(&cancel)?;
            let result = self
                .session
                .repository_pulls(repository, filter, cursor, limits, cancel)
                .await;
            if result.as_ref().is_err_and(super::list_sso_denied)
                && let Err(cleanup) = self.forget_denied_list(denied_entries).await
            {
                eprintln!("Could not retire the denied Pull requests list cache: {cleanup}");
            }
            return result
                .map(|value| PullPageRead {
                    page: value.value,
                    reusable: false,
                    persisted: false,
                })
                .map_err(PageCacheError::Read);
        };
        match cached {
            Ok(Scoped {
                value: PageValue::Value {
                    value, metadata, ..
                },
                ..
            }) => {
                self.guard(&cancel)?;
                let reusable = metadata.cache_control.as_deref() != Some("no-store");
                return Ok(PullPageRead {
                    page: value,
                    reusable,
                    persisted: reusable && cursor.is_some() && generation.is_some(),
                });
            }
            Ok(Scoped {
                value: PageValue::Miss(_),
                ..
            }) => {}
            Err(PageCacheError::Cache(error))
                if !matches!(error, CacheError::AccessDenied | CacheError::Stale) => {}
            Err(PageCacheError::Read(error)) if super::list_sso_denied(&error) => {
                if let Err(cleanup) = self.forget_denied_list(denied_entries).await {
                    eprintln!("Could not retire the denied Pull requests list cache: {cleanup}");
                }
                return Err(PageCacheError::Read(error));
            }
            Err(PageCacheError::Context(GitHubError::SsoRequired { authorization_url })) => {
                // Retire before applying cancellation to the reply: the refusal already
                // arrived even if navigation cancelled the neighbor prefetch.
                if let Err(cleanup) = self.forget_denied_list(denied_entries).await {
                    eprintln!("Could not retire the denied Pull requests list cache: {cleanup}");
                }
                if cancel.is_cancelled() {
                    return Err(PageCacheError::Context(GitHubError::Cancelled));
                }
                return Err(PageCacheError::Read(RepositoryError::GitHub(
                    GitHubError::SsoRequired { authorization_url },
                )));
            }
            Err(error) => return Err(error),
        }
        self.guard(&cancel)?;
        let result = self
            .session
            .repository_pulls(repository, filter, cursor, limits, cancel)
            .await;
        if matches!(
            &result,
            Err(RepositoryError::GitHub(GitHubError::Unauthorized))
        ) {
            self.blocking(|store, scope| {
                store.access_event(&scope, AccessEvent::CredentialRejected)
            })
            .await?;
        }
        if result.as_ref().is_err_and(super::list_sso_denied)
            && let Err(cleanup) = self.forget_denied_list(denied_entries).await
        {
            eprintln!("Could not retire the denied Pull requests list cache: {cleanup}");
        }
        // A fallback read does not carry the cache policy. It can serve the
        // requesting page immediately, but is ineligible for speculative reuse.
        result
            .map(|value| PullPageRead {
                page: value.value,
                reusable: false,
                persisted: false,
            })
            .map_err(PageCacheError::Read)
    }

    /// Read the stored rows of one list, from the first page through every continuation the
    /// reader actually paged through under that first page's generation.
    ///
    /// Restoring stops at the first missing page, at a partial page (its continuation link is
    /// not trusted) and at the bounded page/row budget. It never issues a request and never
    /// asks for a page that was not read before.
    ///
    /// The stored generation is returned with the rows: only pages stored under that exact
    /// first page may be replayed or appended to, and a caller must not relabel them with a new
    /// refresh generation.
    pub(crate) async fn repository_pulls_restore(
        &self,
        repository: &RepositoryIdentity,
        filter: PullFilter,
        limits: &PullListLimits,
        cancel: CancellationToken,
    ) -> Option<(Vec<PullListPage>, Option<CollectionGeneration>)> {
        let (first, collection) = match self
            .repository_pulls(
                PageReadMode::Offline,
                repository,
                filter,
                limits,
                None,
                cancel.clone(),
            )
            .await
        {
            Ok(Scoped {
                value: PageValue::Value {
                    value, metadata, ..
                },
                ..
            }) => (value, metadata_feed_collection(&metadata)),
            _ => return None,
        };
        let first_cursor = first
            .next
            .clone()
            .filter(|_| first.completeness == Completeness::Complete);
        let mut pages = vec![first];
        let mut rows = pages[0].pulls.len();
        let (Some(first_cursor), Some(generation)) = (first_cursor, collection) else {
            return Some((pages, collection));
        };
        let visited = self
            .visited_pull_pages(repository, filter, limits, generation)
            .await;
        let indexed = !visited.is_empty();
        let mut visited = visited.into_iter();
        while pages.len() < MAX_RESTORED_PAGES && rows < MAX_RESTORED_ROWS {
            let cursor = if indexed {
                let Some(page) = visited.next() else {
                    break;
                };
                first_cursor.for_page(page)
            } else {
                // Older snapshots only have a consecutive prefix and no separate index.
                let page = pages.last().expect("the first page is retained");
                let Some(cursor) = page
                    .next
                    .clone()
                    .filter(|_| page.completeness == Completeness::Complete)
                else {
                    break;
                };
                cursor
            };
            let value = self
                .repository_pulls_page(
                    PageReadMode::Offline,
                    repository,
                    filter,
                    limits,
                    &cursor,
                    generation,
                    cancel.clone(),
                )
                .await;
            match value {
                Ok(Scoped {
                    value: PageValue::Value { value, .. },
                    ..
                }) => {
                    if rows + value.pulls.len() > MAX_RESTORED_ROWS {
                        break;
                    }
                    rows += value.pulls.len();
                    let complete = value.completeness == Completeness::Complete;
                    pages.push(value);
                    if !complete {
                        break;
                    }
                }
                _ if !indexed => break,
                _ => {}
            }
        }
        Some((pages, collection))
    }

    fn pull_page_index_key(
        &self,
        repository: &RepositoryIdentity,
        filter: PullFilter,
        limits: &PullListLimits,
        collection: CollectionGeneration,
    ) -> Result<CacheKey, CacheError> {
        self.key(
            Some(repository.id()),
            "repository-pulls-visited",
            serde_json::json!([
                repository.locator().owner(),
                repository.locator().name(),
                filter.api_state(),
                limits.per_page,
                limits.response_bytes,
                collection.suffix(),
            ]),
            false,
        )
    }

    async fn visited_pull_pages(
        &self,
        repository: &RepositoryIdentity,
        filter: PullFilter,
        limits: &PullListLimits,
        collection: CollectionGeneration,
    ) -> Vec<u32> {
        let Ok(key) = self.pull_page_index_key(repository, filter, limits, collection) else {
            return Vec::new();
        };
        self.blocking::<_, RepositoryError>(move |store, scope| {
            pull_page_index(&store, &scope, &key)
        })
        .await
        .unwrap_or_default()
    }

    #[cfg(test)]
    async fn remember_pull_page(
        &self,
        repository: &RepositoryIdentity,
        filter: PullFilter,
        limits: &PullListLimits,
        collection: CollectionGeneration,
        page: u32,
    ) {
        if let Some(visit) = self.accept_pull_visit(repository, filter, limits, collection, page) {
            let _ = tokio::task::spawn_blocking(visit).await;
        }
    }

    /// Accept the user visit while its session is current. The submitted cache write can
    /// drain after account shutdown, while a revoked cache authorization still blocks it.
    pub(crate) fn accept_pull_visit(
        &self,
        repository: &RepositoryIdentity,
        filter: PullFilter,
        limits: &PullListLimits,
        collection: CollectionGeneration,
        page: u32,
    ) -> Option<Box<dyn FnOnce() + Send>> {
        if !self.verify() {
            return None;
        }
        let key = self
            .pull_page_index_key(repository, filter, limits, collection)
            .ok()?;
        let authorization = self
            .store
            .authorization(&self.scope, Some(repository.id()))?;
        let store = self.store.clone();
        let scope = self.scope.clone();
        Some(Box::new(move || {
            let record = || -> Result<(), CacheError> {
                let mut pages = pull_page_index(&store, &scope, &key)?;
                if pages.len() < MAX_RESTORED_PAGES - 1 && !pages.contains(&page) {
                    pages.push(page);
                    let bytes = serde_json::to_vec(&pages).map_err(|_| CacheError::Corrupt)?;
                    let ticket = store.begin_write(&scope, &key)?;
                    if authorization.is_current() {
                        store.put(
                            ticket,
                            &bytes,
                            super::metadata(super::now(), CacheCompleteness::Complete, false),
                        )?;
                    }
                }
                Ok(())
            };
            let _ = record();
        }))
    }

    /// Read and store the first stored page of one filter.
    ///
    /// The cache identity includes the numeric repository id, owner/name, filter, page size and
    /// response bound, so a renamed repository, the other filter, another page size or another
    /// representation cannot replay this page. The first-page snapshot also records the
    /// collection generation that its continuations are stored under.
    pub(crate) async fn repository_pulls(
        &self,
        mode: PageReadMode,
        repository: &RepositoryIdentity,
        filter: PullFilter,
        limits: &PullListLimits,
        collection: Option<CollectionGeneration>,
        cancel: CancellationToken,
    ) -> Result<Scoped<PageValue<PullListPage>>, PageCacheError<RepositoryError>> {
        let parameters = pull_first_parameters(repository, filter, limits);
        let request_cancel = cancel.clone();
        self.read_list(
            mode,
            Some(repository.id()),
            "repository-pulls",
            parameters,
            cancel,
            |session| async move {
                session
                    .repository_pulls(repository, filter, None, limits, request_cancel)
                    .await
            },
            completeness,
            collection,
            list_refusal,
        )
        .await
    }

    /// Read and store one continuation of the first page identified by `collection`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn repository_pulls_page(
        &self,
        mode: PageReadMode,
        repository: &RepositoryIdentity,
        filter: PullFilter,
        limits: &PullListLimits,
        cursor: &PullPageCursor,
        collection: CollectionGeneration,
        cancel: CancellationToken,
    ) -> Result<Scoped<PageValue<PullListPage>>, PageCacheError<RepositoryError>> {
        let parameters = pull_page_parameters(repository, filter, limits, cursor, collection);
        let request_cancel = cancel.clone();
        self.read_list(
            mode,
            Some(repository.id()),
            "repository-pulls-page",
            parameters,
            cancel,
            |session| async move {
                session
                    .repository_pulls(repository, filter, Some(cursor), limits, request_cancel)
                    .await
            },
            completeness,
            Some(collection),
            list_refusal,
        )
        .await
    }
}

/// An explicit SSO refusal of this list request itself. The REST list read is the only
/// contributor: the optional comment-count enrichment failure never reaches this type.
fn list_refusal(error: &RepositoryError) -> Option<Option<String>> {
    match error {
        RepositoryError::GitHub(GitHubError::SsoRequired { authorization_url }) => {
            Some(authorization_url.clone())
        }
        _ => None,
    }
}

fn pull_first_parameters(
    repository: &RepositoryIdentity,
    filter: PullFilter,
    limits: &PullListLimits,
) -> serde_json::Value {
    serde_json::json!([
        repository.locator().owner(),
        repository.locator().name(),
        filter.api_state(),
        limits.per_page,
        limits.response_bytes
    ])
}

/// The single key shape of one stored continuation page, shared with the tests that reserve
/// the same slot.
fn pull_page_parameters(
    repository: &RepositoryIdentity,
    filter: PullFilter,
    limits: &PullListLimits,
    cursor: &PullPageCursor,
    collection: CollectionGeneration,
) -> serde_json::Value {
    serde_json::json!([
        repository.locator().owner(),
        repository.locator().name(),
        filter.api_state(),
        limits.per_page,
        limits.response_bytes,
        cursor.page(),
        collection.suffix()
    ])
}

fn pull_page_index(
    store: &super::CacheStore,
    scope: &super::CacheScope,
    key: &CacheKey,
) -> Result<Vec<u32>, CacheError> {
    let CacheRead::Hit(lease) = store.read(scope, key)? else {
        return Ok(Vec::new());
    };
    let Some(snapshot) = lease.snapshot()? else {
        return Ok(Vec::new());
    };
    let pages: Vec<u32> =
        serde_json::from_slice(&snapshot.bytes).map_err(|_| CacheError::Corrupt)?;
    if pages.len() >= MAX_RESTORED_PAGES || pages.iter().any(|page| *page < 2) {
        return Err(CacheError::Corrupt);
    }
    Ok(pages)
}

fn completeness(page: &PullListPage) -> CacheCompleteness {
    match page.completeness {
        Completeness::Complete => CacheCompleteness::Complete,
        Completeness::Partial { .. } => CacheCompleteness::Partial {
            reason: "Pull request page incomplete".into(),
        },
    }
}
