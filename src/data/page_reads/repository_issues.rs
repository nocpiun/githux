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
        self.observe_repository_issues(repository, filter, cursor, cancel)
            .await
            .0
    }

    pub(crate) async fn repository_issues_online_only(
        &self,
        repository: &RepositoryIdentity,
        filter: IssueFilter,
        cursor: Option<&IssueCursor>,
        cancel: CancellationToken,
    ) -> Result<Scoped<IssuePage>, RepositoryError> {
        let (result, rejected) = self
            .observe_repository_issues(repository, filter, cursor, cancel)
            .await;
        if rejected {
            // Cancellation controls delivery. The HTTP refusal belongs to the captured
            // credential and must still reach the existing rejection gate.
            let _ = self
                .repository
                .service()
                .credential_rejected(self.context())
                .await;
        }
        result
    }

    async fn observe_repository_issues(
        &self,
        repository: &RepositoryIdentity,
        filter: IssueFilter,
        cursor: Option<&IssueCursor>,
        cancel: CancellationToken,
    ) -> (Result<Scoped<IssuePage>, RepositoryError>, bool) {
        let transport = Arc::new(PageTransport::recording(self.client.transport().clone()));
        let client = Arc::new(GitHubClient::new(
            self.client.config().clone(),
            transport.clone(),
        ));
        let result = self
            .with_page_client(client)
            .repository_issues(repository, filter, cursor, cancel)
            .await
            .map(|mut reply| {
                reply.value.reusable = !transport.no_store();
                reply
            });
        (result, transport.rejected())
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
