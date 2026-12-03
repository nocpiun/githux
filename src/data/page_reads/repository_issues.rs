use super::PageReadSession;
use crate::data::Scoped;
use crate::domain::repository::{RepositoryError, RepositoryIdentity};
use crate::github::{
    GitHubClient,
    home::cache::PageTransport,
    repository_issues::{self, IssueCursor, IssueFilter, IssuePage},
};
use crate::network::cancel::CancellationToken;
use std::sync::Arc;

impl PageReadSession {
    pub(crate) async fn replay_legacy_repository_issues(
        &self,
        repository: &RepositoryIdentity,
        filter: IssueFilter,
        cancel: CancellationToken,
    ) -> Result<Scoped<IssuePage>, RepositoryError> {
        self.repository
            .read(cancel, async move |pat, cancel| {
                repository_issues::replay_legacy(&self.client, &pat, repository, filter, cancel)
                    .await
            })
            .await
    }
    pub(crate) async fn replay_previous_repository_issues(
        &self,
        repository: &RepositoryIdentity,
        filter: IssueFilter,
        cursor: Option<&IssueCursor>,
        cancel: CancellationToken,
    ) -> Result<Scoped<IssuePage>, RepositoryError> {
        self.repository
            .read(cancel, async move |pat, cancel| {
                repository_issues::replay_previous(
                    &self.client,
                    &pat,
                    repository,
                    filter,
                    cursor,
                    cancel,
                )
                .await
            })
            .await
    }

    pub(crate) async fn repository_issues_with_reuse(
        &self,
        repository: &RepositoryIdentity,
        filter: IssueFilter,
        cursor: Option<&IssueCursor>,
        cancel: CancellationToken,
    ) -> Result<Scoped<IssuePage>, RepositoryError> {
        let transport = Arc::new(PageTransport::recording(self.client.transport().clone()));
        let client = Arc::new(GitHubClient::new(
            self.client.config().clone(),
            transport.clone(),
        ));
        let mut reply = self
            .with_page_client(client)
            .repository_issues(repository, filter, cursor, cancel)
            .await?;
        reply.value.reusable = !transport.no_store();
        Ok(reply)
    }

    pub(crate) async fn repository_issues(
        &self,
        repository: &RepositoryIdentity,
        filter: IssueFilter,
        cursor: Option<&IssueCursor>,
        cancel: CancellationToken,
    ) -> Result<Scoped<IssuePage>, RepositoryError> {
        self.repository
            .read(cancel, async move |pat, cancel| {
                repository_issues::fetch(&self.client, &pat, repository, filter, cursor, cancel)
                    .await
            })
            .await
    }
}
