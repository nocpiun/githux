use super::{
    CachedPageReadSession, CollectionGeneration, PageCacheError, PageReadMode, PageValue, VERSION,
    metadata_feed_collection,
};
use crate::data::Scoped;
use crate::domain::error::GitHubError;
use crate::domain::repository::{RepositoryError, RepositoryIdentity};
use crate::github::GitHubConfig;
use crate::github::repository_issues::{IssueCursor, IssueFilter, IssuePage, IssuePosition};
use crate::network::cancel::CancellationToken;
use crate::storage::cache::{AccessEvent, CacheError, CacheKey};

/// Build all first-page `repository-issues` cache keys (`open`, `active`, `closed`, complete
/// and partial) for one repository so a confirmed Issue status write invalidates stale lists.
pub(crate) fn repository_issues_first_page_keys(
    repository_id: u64,
    owner: &str,
    name: &str,
    login: &str,
    config: &GitHubConfig,
) -> Vec<CacheKey> {
    let mut keys = Vec::new();
    for filter in [IssueFilter::Open, IssueFilter::Active, IssueFilter::Closed] {
        let parameters = serde_json::json!([owner, name, filter.value()]);
        for partial in [false, true] {
            let request = serde_json::json!({
                "login": login,
                "parameters": parameters,
                "base": config.base_url,
                "accept": config.accept,
                "api": config.api_version,
                "partial": partial,
            })
            .to_string();
            if let Ok(key) = CacheKey::mutable(
                Some(repository_id),
                true,
                "repository-issues",
                &request,
                "page-response-set-v1",
                VERSION,
            ) {
                keys.push(key);
            }
        }
    }
    keys
}

fn issue_first_parameters(
    repository: &RepositoryIdentity,
    filter: IssueFilter,
) -> serde_json::Value {
    serde_json::json!([
        repository.locator().owner(),
        repository.locator().name(),
        filter.value()
    ])
}

#[cfg(test)]
mod tests;

impl CachedPageReadSession {
    pub(crate) async fn repository_issues_online(
        &self,
        repository: &RepositoryIdentity,
        filter: IssueFilter,
        cursor: Option<&IssueCursor>,
        collection: CollectionGeneration,
        expected_count: Option<u64>,
        cancel: CancellationToken,
    ) -> Result<IssuePage, PageCacheError<RepositoryError>> {
        let denied_entries = self
            .list_first_page_entries(
                repository.id(),
                "repository-issues",
                issue_first_parameters(repository, filter),
                cursor.map(|_| collection),
            )
            .await;
        match self
            .repository_issue_page(
                PageReadMode::Online,
                repository,
                filter,
                cursor,
                Some(collection),
                expected_count,
                cancel.clone(),
            )
            .await
        {
            Ok(Scoped {
                value:
                    PageValue::Value {
                        mut value,
                        metadata,
                        ..
                    },
                ..
            }) => {
                value.reusable = metadata.cache_control.as_deref() != Some("no-store");
                return Ok(value);
            }
            Ok(Scoped {
                value: PageValue::Miss(_),
                ..
            }) => {}
            Err(PageCacheError::Cache(error))
                if !matches!(error, CacheError::AccessDenied | CacheError::Stale) => {}
            Err(PageCacheError::Read(RepositoryError::GitHub(GitHubError::Unauthorized))) => {
                self.blocking(|store, scope| {
                    store.access_event(&scope, AccessEvent::CredentialRejected)
                })
                .await?;
                return Err(PageCacheError::Context(GitHubError::Unauthorized));
            }
            Err(PageCacheError::Read(error)) if super::list_sso_denied(&error) => {
                if let Err(cleanup) = self.forget_denied_list(denied_entries).await {
                    eprintln!("Could not retire the denied Issues list cache: {cleanup}");
                }
                return Err(PageCacheError::Read(error));
            }
            Err(PageCacheError::Context(GitHubError::SsoRequired { authorization_url })) => {
                // Retire before applying cancellation to the reply: the refusal already
                // arrived even if navigation cancelled the neighbor prefetch.
                if let Err(cleanup) = self.forget_denied_list(denied_entries).await {
                    eprintln!("Could not retire the denied Issues list cache: {cleanup}");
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
            .repository_issues_with_reuse(repository, filter, cursor, cancel)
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
            eprintln!("Could not retire the denied Issues list cache: {cleanup}");
        }
        result
            .and_then(|value| validate_count(value, expected_count))
            .map(|value| value.value)
            .map_err(PageCacheError::Read)
    }

    pub(crate) async fn repository_issues_restore(
        &self,
        repository: &RepositoryIdentity,
        filter: IssueFilter,
        cancel: CancellationToken,
    ) -> Option<(Vec<IssuePage>, Option<CollectionGeneration>)> {
        let first = self
            .repository_issue_page(
                PageReadMode::Offline,
                repository,
                filter,
                None,
                None,
                None,
                cancel.clone(),
            )
            .await
            .ok()?;
        let PageValue::Value {
            value, metadata, ..
        } = first.value
        else {
            return None;
        };
        let expected_count = if value.partial {
            None
        } else {
            value.total_count
        };
        let mut pages = vec![value];
        let collection = metadata_feed_collection(&metadata);
        // One fixed-size issue page has at most 30 rows. Match the PR restore page budget.
        while pages.len() < 4 {
            let (Some(cursor), Some(collection)) =
                (pages.last().and_then(|page| page.next.as_ref()), collection)
            else {
                break;
            };
            let Ok(Scoped {
                value: PageValue::Value { value, .. },
                ..
            }) = self
                .repository_issue_page(
                    PageReadMode::Offline,
                    repository,
                    filter,
                    Some(cursor),
                    Some(collection),
                    expected_count,
                    cancel.clone(),
                )
                .await
            else {
                break;
            };
            pages.push(value);
        }
        Some((pages, collection))
    }

    pub(crate) async fn repository_issues_cached_page(
        &self,
        repository: &RepositoryIdentity,
        filter: IssueFilter,
        cursor: &IssueCursor,
        collection: CollectionGeneration,
        expected_count: Option<u64>,
        cancel: CancellationToken,
    ) -> Result<Option<IssuePage>, PageCacheError<RepositoryError>> {
        // A continuation is only a known prefix of its first page. After a denial retires
        // that page, a reader that still holds the old cursor and generation must not read
        // the saved continuation through the cache adapter directly.
        let first = self
            .repository_issue_page(
                PageReadMode::Offline,
                repository,
                filter,
                None,
                None,
                expected_count,
                cancel.clone(),
            )
            .await?;
        let PageValue::Value { metadata, .. } = first.value else {
            return Ok(None);
        };
        if super::metadata_feed_collection(&metadata) != Some(collection) {
            return Ok(None);
        }
        let result = self
            .repository_issue_page(
                PageReadMode::Offline,
                repository,
                filter,
                Some(cursor),
                Some(collection),
                expected_count,
                cancel,
            )
            .await?;
        Ok(match result.value {
            PageValue::Value { value, .. } => Some(value),
            PageValue::Miss(_) => None,
        })
    }

    #[allow(clippy::too_many_arguments)]
    async fn repository_issue_page(
        &self,
        mode: PageReadMode,
        repository: &RepositoryIdentity,
        filter: IssueFilter,
        cursor: Option<&IssueCursor>,
        collection: Option<CollectionGeneration>,
        expected_count: Option<u64>,
        cancel: CancellationToken,
    ) -> Result<Scoped<PageValue<IssuePage>>, PageCacheError<RepositoryError>> {
        let request_cancel = cancel.clone();
        let mut parameters = issue_first_parameters(repository, filter);
        let resource = if let Some(cursor) = cursor {
            let generation = collection.expect("stored continuations have a collection");
            parameters
                .as_array_mut()
                .expect("array parameters")
                .extend([
                    serde_json::json!(cursor.page()),
                    match cursor.position() {
                        IssuePosition::After(after) => serde_json::json!(after),
                        position => serde_json::json!(position),
                    },
                    serde_json::json!(generation.suffix()),
                ]);
            "repository-issues-page"
        } else {
            // Keep the first-page key so a GraphQL no-store response also invalidates older REST snapshots.
            "repository-issues"
        };
        self.read_list(
            mode,
            Some(repository.id()),
            resource,
            parameters,
            cancel,
            |session| async move {
                let mut result = session
                    .repository_issues(repository, filter, cursor, request_cancel.clone())
                    .await;
                if matches!(mode, PageReadMode::Offline)
                    && matches!(
                        &result,
                        Err(RepositoryError::GitHub(GitHubError::Network { .. }))
                    )
                {
                    result = session
                        .replay_previous_repository_issues(
                            repository,
                            filter,
                            cursor,
                            request_cancel.clone(),
                        )
                        .await;
                }
                if matches!(mode, PageReadMode::Offline)
                    && cursor.is_none()
                    && matches!(
                        &result,
                        Err(RepositoryError::GitHub(GitHubError::Network { .. }))
                    )
                {
                    return session
                        .replay_legacy_repository_issues(repository, filter, request_cancel)
                        .await;
                }
                result.and_then(|value| validate_count(value, expected_count))
            },
            |page| super::partial(!page.partial, "Stored repository issue prefix"),
            collection,
            list_refusal,
        )
        .await
    }
}

/// An explicit SSO refusal of this list request itself (typed by the GraphQL classifier,
/// including HTTP 200 responses carrying blocking SSO errors).
fn list_refusal(error: &RepositoryError) -> Option<Option<String>> {
    match error {
        RepositoryError::GitHub(GitHubError::SsoRequired { authorization_url }) => {
            Some(authorization_url.clone())
        }
        _ => None,
    }
}

fn validate_count(
    page: Scoped<IssuePage>,
    expected: Option<u64>,
) -> Result<Scoped<IssuePage>, RepositoryError> {
    if page.value.matches_count(expected) {
        Ok(page)
    } else {
        Err(RepositoryError::InvalidInput {
            field: "changed issue count",
        })
    }
}
