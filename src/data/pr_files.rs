//! An account-scoped reader bound to a single pull request.
use crate::data::{RepositoryReadContext, RepositorySession, Scoped};
use crate::domain::{
    error::GitHubError,
    repository::{ObjectSha, RepositoryError},
};
use crate::github::pr_files::{self, Page, Target, context::Source, patch::Row};
use crate::github::{GitHubClient, home::cache::PageTransport};
use crate::network::cancel::CancellationToken;
use std::sync::Arc;
pub(crate) enum ContextError {
    Unavailable(RepositoryError),
    AccessDenied(RepositoryError),
}

impl From<GitHubError> for ContextError {
    fn from(error: GitHubError) -> Self {
        Self::Unavailable(error.into())
    }
}

#[derive(Clone)]
pub struct FilesSession {
    repository: RepositorySession,
    target: Target,
}

impl FilesSession {
    pub fn new(repository: RepositorySession, target: Target) -> Self {
        Self { repository, target }
    }

    pub fn context(&self) -> &RepositoryReadContext {
        self.repository.context()
    }

    pub fn target(&self) -> &Target {
        &self.target
    }

    pub fn verify(&self) -> bool {
        self.repository.verify()
    }

    /// A confirmed credential rejection retires pages read before it, even when the
    /// session's captured authorization is still the active one. New reads and the
    /// classified 401 itself keep flowing through [`Self::verify`].
    pub(crate) fn can_publish_pages(&self) -> bool {
        self.repository
            .service()
            .can_publish_repository_list(self.repository.context())
    }

    /// Capture the account's current authorization for the same PR, so a refused
    /// list can read again without waiting for the Shell to remount the tab.
    /// The captured context must still describe this view's account: an account
    /// switch that commits after the caller's last check is not adopted.
    pub(crate) fn recapture(&self) -> Result<Self, RepositoryError> {
        let previous = self.repository.context();
        let session = self.repository.service().session()?;
        if session.context() != previous {
            return Err(GitHubError::StaleContext.into());
        }
        Ok(Self::new(session, self.target.clone()))
    }

    pub(crate) async fn context_source(
        &self,
        page: u32,
        sha: &ObjectSha,
        rows: &[Row],
        cancel: CancellationToken,
    ) -> Result<Scoped<Source>, ContextError> {
        let transport = Arc::new(PageTransport::recording(
            self.repository.client().transport().clone(),
        ));
        let client = Arc::new(GitHubClient::new(
            self.repository.client().config().clone(),
            transport.clone(),
        ));
        self.repository
            .read_recording_rejection(cancel, &transport, async move |pat, cancel| {
                let error = match pr_files::fetch_context(
                    &client,
                    &pat,
                    &self.target,
                    sha,
                    rows,
                    cancel.clone(),
                )
                .await
                {
                    Ok(source) => return Ok(source),
                    Err(error) => error,
                };
                if matches!(
                    error,
                    RepositoryError::GitHub(GitHubError::Forbidden | GitHubError::NotFound)
                ) {
                    if let Err(denial) =
                        pr_files::fetch_page(&client, &pat, &self.target, page, cancel).await
                        && denial.denies_read()
                    {
                        return Err(ContextError::AccessDenied(denial));
                    }
                } else if error.denies_read() {
                    return Err(ContextError::AccessDenied(error));
                }
                Err(ContextError::Unavailable(error))
            })
            .await
            .map(|source| Scoped {
                context: self.repository.context().clone(),
                value: source,
            })
    }

    pub async fn page(
        &self,
        number: u32,
        cancel: CancellationToken,
    ) -> Result<Scoped<Page>, RepositoryError> {
        let transport = Arc::new(PageTransport::recording(
            self.repository.client().transport().clone(),
        ));
        let client = Arc::new(GitHubClient::new(
            self.repository.client().config().clone(),
            transport.clone(),
        ));
        self.repository
            .read_recording_rejection(cancel, &transport, async move |pat, cancel| {
                pr_files::fetch_page(&client, &pat, &self.target, number, cancel).await
            })
            .await
            .map(|page| Scoped {
                context: self.repository.context().clone(),
                value: page,
            })
    }
}
