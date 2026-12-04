//! An account-scoped reader bound to a single pull request.
use crate::data::{RepositoryReadContext, RepositorySession, Scoped};
use crate::domain::{
    error::GitHubError,
    repository::{ObjectSha, RepositoryError},
};
use crate::github::pr_files::{self, Page, Target, context::Source, patch::Row};
use crate::network::cancel::CancellationToken;

pub(crate) enum ContextError {
    Unavailable(RepositoryError),
    AccessDenied(RepositoryError),
}

impl From<GitHubError> for ContextError {
    fn from(error: GitHubError) -> Self {
        Self::Unavailable(error.into())
    }
}

pub(crate) fn is_files_access_denial(error: &RepositoryError) -> bool {
    matches!(
        error,
        RepositoryError::GitHub(
            GitHubError::Unauthorized
                | GitHubError::Forbidden
                | GitHubError::NotFound
                | GitHubError::SsoRequired { .. }
        ) | RepositoryError::SsoPartial { .. }
    )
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

    pub(crate) async fn context_source(
        &self,
        page: u32,
        sha: &ObjectSha,
        rows: &[Row],
        cancel: CancellationToken,
    ) -> Result<Scoped<Source>, ContextError> {
        self.repository
            .read(cancel, async move |pat, cancel| {
                let client = self.repository.client();
                let error = match pr_files::fetch_context(
                    client,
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
                    // A missing blob and a token without Contents permission both
                    // look like repo denial here. Ask the Files endpoint before
                    // removing patch content the token may still be allowed to see.
                    if let Err(denial) =
                        pr_files::fetch_page(client, &pat, &self.target, page, cancel).await
                        && is_files_access_denial(&denial)
                    {
                        return Err(ContextError::AccessDenied(denial));
                    }
                } else if is_files_access_denial(&error) {
                    return Err(ContextError::AccessDenied(error));
                }
                Err(ContextError::Unavailable(error))
            })
            .await
    }

    pub async fn page(
        &self,
        number: u32,
        cancel: CancellationToken,
    ) -> Result<Scoped<Page>, RepositoryError> {
        self.repository
            .read(cancel, async move |pat, cancel| {
                pr_files::fetch_page(self.repository.client(), &pat, &self.target, number, cancel)
                    .await
            })
            .await
    }
}
