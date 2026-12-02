use super::{CachedPageReadSession, CollectionGeneration, PageCacheError, PageReadMode, PageValue};
use crate::{
    data::Scoped,
    domain::{cache::CacheCompleteness, error::GitHubError},
    github::repos::{OwnedRepoCursor, OwnedRepoPage, OwnedRepoQuery},
    network::cancel::CancellationToken,
};

impl CachedPageReadSession {
    pub(crate) async fn owned_profile_repositories(
        &self,
        mode: PageReadMode,
        query: &OwnedRepoQuery,
        cursor: Option<&OwnedRepoCursor>,
        collection: Option<CollectionGeneration>,
        cancel: CancellationToken,
    ) -> Result<Scoped<PageValue<OwnedRepoPage>>, PageCacheError<GitHubError>> {
        let parameters = serde_json::json!([
            query.id,
            query.login,
            query.own_account,
            cursor.map(OwnedRepoCursor::url),
            cursor.and(collection).map(CollectionGeneration::suffix),
        ]);
        let request_cancel = cancel.clone();
        self.read(
            mode,
            None,
            "profile-owned-repositories-full-name-asc-30-v1",
            parameters,
            cancel,
            |session| async move {
                session
                    .owned_profile_repositories(query, cursor, request_cancel)
                    .await
            },
            // This slot records a single delivered HTTP page. Replay recovers its partial
            // collection status from the response, including any SSO indication. A later
            // partial response supersedes an older page under the same query.
            |_| CacheCompleteness::Complete,
            collection,
        )
        .await
    }
}
