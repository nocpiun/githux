//! Commit history uses the same account scope, ordered writes and offline fallback as Code.

use super::*;
use crate::domain::repository_commits::{CommitPage, CommitQuery};
use crate::github::repository_commits::CommitResponse;

#[derive(Debug)]
pub(crate) struct CommitHistoryFailure {
    pub(crate) error: RepositoryCacheError,
    pub(crate) discard_snapshot: bool,
}

impl CommitHistoryFailure {
    pub(crate) fn access_denied(&self) -> bool {
        access_denied(&self.error)
    }
}

impl From<RepositoryCacheError> for CommitHistoryFailure {
    fn from(error: RepositoryCacheError) -> Self {
        let discard_snapshot = access_denied(&error);
        Self {
            error,
            discard_snapshot,
        }
    }
}

impl From<RepositoryError> for CommitHistoryFailure {
    fn from(error: RepositoryError) -> Self {
        RepositoryCacheError::from(error).into()
    }
}

impl RepositorySession {
    pub(crate) async fn commit_history(
        &self,
        repository: &RepositoryIdentity,
        query: &CommitQuery,
        limits: &RepositoryLimits,
        cancel: CancellationToken,
    ) -> Result<Scoped<CommitResponse>, RepositoryError> {
        let result = self
            .read(cancel, |pat, cancel| async move {
                github::repository_commits::fetch(
                    self.client(),
                    &pat,
                    repository,
                    query,
                    limits,
                    cancel,
                )
                .await
            })
            .await;
        if result.as_ref().is_ok_and(|read| {
            matches!(
                read.value.page,
                Err(RepositoryError::GitHub(GitHubError::Unauthorized))
            )
        }) {
            let _ = self.service().credential_rejected(self.context()).await;
        }
        result
    }
}

impl CachedRepositorySession {
    pub(crate) async fn commit_history(
        &self,
        repository: &RepositoryIdentity,
        query: &CommitQuery,
        limits: &RepositoryLimits,
        mode: RepositoryCacheMode,
        cancel: CancellationToken,
    ) -> Result<Scoped<CachedRepositoryRead<CommitPage>>, CommitHistoryFailure> {
        let id = repository.id();
        let resource = match query {
            CommitQuery::Summary(_) => "commit-history-summary",
            _ => "commit-history",
        };
        let key = mutable_key(
            id,
            resource,
            &format!(
                "{};{};{}",
                query.page(),
                limits.response_bytes,
                query.sha_parameter().unwrap_or_default()
            ),
        )?;
        let stored_query = query.clone();
        let decode = move |snapshot: &CacheSnapshot| {
            let value: CommitPage = decode_envelope(snapshot, id)?;
            value.validate(&stored_query)?;
            Ok(value)
        };
        if mode == RepositoryCacheMode::OfflineOnly {
            let cached = self.offline(&key, cancel, decode).await?;
            return Ok(self.scoped(cached)?);
        }
        let prior = if mode == RepositoryCacheMode::OnlinePreferred {
            self.online_prior(&key, cancel.clone(), decode).await?
        } else {
            None
        };
        let mut permit = self.before_network(&key, id, cancel.clone()).await?;
        let result = match self
            .session
            .commit_history(repository, query, limits, cancel.clone())
            .await
        {
            Ok(Scoped {
                context,
                value: response,
            }) => match response.page {
                Ok(page) => Ok(Scoped {
                    context,
                    value: (Some(page), response.metadata),
                }),
                Err(error) => {
                    let mut metadata =
                        metadata_for(&response.metadata, CacheCompleteness::Complete);
                    if !metadata.permits_storage() || commit_history_denied(&error) {
                        metadata.cache_control = Some("no-store".into());
                        let invalidated = self
                            .store(permit.ticket.take(), &[], metadata, cancel)
                            .await;
                        return Err(CommitHistoryFailure {
                            error: invalidated.err().unwrap_or_else(|| error.into()),
                            discard_snapshot: true,
                        });
                    }
                    Err(error)
                }
            },
            Err(error) => Err(error),
        };
        self.finish_network(
            result,
            key,
            permit,
            prior,
            cancel,
            |value| {
                serde_json::to_vec(&Envelope {
                    version: VERSION,
                    repository_id: id,
                    value,
                })
                .map_err(|_| RepositoryCacheError::Storage)
            },
            |_| CacheCompleteness::Complete,
        )
        .await
        .map_err(Into::into)
    }
}

fn access_denied(error: &RepositoryCacheError) -> bool {
    matches!(error, RepositoryCacheError::Online(error) if commit_history_denied(error))
        || matches!(error, RepositoryCacheError::AccessDenied)
}

fn commit_history_denied(error: &RepositoryError) -> bool {
    matches!(
        error,
        RepositoryError::GitHub(
            GitHubError::Unauthorized
                | GitHubError::Forbidden
                | GitHubError::SsoRequired { .. }
                | GitHubError::NotFound
        ) | RepositoryError::SsoPartial { .. }
    )
}
