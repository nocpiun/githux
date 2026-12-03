use std::collections::HashSet;

use gpui::{Context, Entity};
use tokio::sync::mpsc;

use crate::{
    data::{
        PageReadSession,
        page_cache::{
            CachedPageReadSession, CollectionGeneration, PageCacheError, PageReadMode, PageValue,
            metadata_feed_collection, new_collection_generation,
        },
    },
    domain::{
        error::GitHubError,
        profile::{ProfileBasic, ProfileError},
    },
    github::repos::{OwnedRepoCursor, OwnedRepoPage, OwnedRepoQuery},
    network::cancel::CancellationToken,
    storage::cache::CacheAuthorization,
    ui::profile::{
        OwnedRepositoriesContent, PresentationError, ProfileView, RepositoryTarget, SectionState,
    },
};

use super::{ProfilePage, Work, is_uncached_fallback, map_cache_error};

pub(super) const AUTHORIZATION_INDEX: usize = 4;

#[derive(Default)]
pub(super) struct OwnedRepositories {
    work: Option<PendingPage>,
    cursor: Option<OwnedRepoCursor>,
    collection: Option<CollectionGeneration>,
    historical: bool,
    started: bool,
    query_login: Option<String>,
}

struct PendingPage {
    work: Work,
    replies: mpsc::UnboundedReceiver<PageReply>,
    authorization: Option<CacheAuthorization>,
    append: bool,
}

impl Drop for PendingPage {
    fn drop(&mut self) {
        self.work.source.cancel();
    }
}

struct PageResult {
    page: OwnedRepoPage,
    cached_at_ms: Option<i64>,
    collection: Option<CollectionGeneration>,
}

enum PageReply {
    Snapshot(PageResult),
    Finished(Result<PageResult, PresentationError>),
}

impl OwnedRepositories {
    pub(super) fn loading(&self) -> bool {
        self.work.is_some()
    }

    pub(super) fn reset(&mut self) {
        *self = Self::default();
    }
}

impl ProfilePage {
    pub(super) fn start_owned_repositories(&mut self, append: bool, cx: &mut Context<Self>) {
        if !self.active || self.owned_repositories.loading() || !self.has_current_session() {
            return;
        }
        let (Some(view), Some(session), Some(services)) = (
            self.view.clone(),
            self.session.clone(),
            self.services.clone(),
        ) else {
            return;
        };
        if !view.read(cx).showing_owned_repositories() {
            return;
        }
        let cursor = if append {
            if !self.owned_repository_authorization_current() {
                return;
            }
            let Some(cursor) = self.owned_repositories.cursor.clone() else {
                return;
            };
            Some(cursor)
        } else {
            None
        };
        let account = &session.context().auth().account;
        let target = view.read(cx).target();
        if target.host != account.host {
            return;
        }
        // A cache-first Basic can know a canonical login before the route itself adopts it.
        let login = match view.read(cx).basic() {
            SectionState::Ready(ProfileBasic { login, .. }) => login.clone(),
            _ => self
                .owned_repositories
                .query_login
                .clone()
                .unwrap_or_else(|| self.login.clone()),
        };
        let query = OwnedRepoQuery {
            id: target.id,
            login,
            own_account: target.id == account.id,
        };
        let binding = services.repositories().cache(session.context());
        let authorization = binding
            .as_ref()
            .and_then(|cache| cache.store().authorization(cache.scope(), None));
        if self.cached_session.is_some() && authorization.is_none() {
            self.fail_owned_repositories(&view, PresentationError::Forbidden, append, cx);
            return;
        }
        let work = Work::new();
        let request = PageLoad {
            session,
            cache: self.cached_session.clone(),
            cancel: work.token.clone(),
            query,
            cursor,
            historical: append && self.owned_repositories.historical,
            collection: if append {
                self.owned_repositories.collection
            } else {
                Some(new_collection_generation())
            },
        };
        let (sender, replies) = mpsc::unbounded_channel();
        let preview = !append && !view.read(cx).has_owned_repository_snapshot();
        self.owned_repositories.started = true;
        self.owned_repositories.query_login = Some(request.query.login.clone());
        self.owned_repositories.work = Some(PendingPage {
            work,
            replies,
            authorization,
            append,
        });
        view.update(cx, |view, cx| {
            let content = view.owned_repositories_content();
            content.error = None;
            content.loading = true;
            cx.notify();
        });
        let spawned = services.executor().handle().spawn(async move {
            let mut offline_error = None;
            if preview {
                match request.offline(None).await {
                    Ok(snapshot) => {
                        if sender.send(PageReply::Snapshot(snapshot)).is_err() {
                            return;
                        }
                    }
                    Err(PresentationError::CacheCorrupt) => {
                        offline_error = Some(PresentationError::CacheCorrupt)
                    }
                    Err(_) => offline_error = Some(PresentationError::NotCached),
                }
            }
            let result = if request.historical {
                request.offline(request.collection).await
            } else {
                request.online().await.map_err(|error| {
                    if error == PresentationError::Offline {
                        offline_error.unwrap_or(error)
                    } else {
                        error
                    }
                })
            };
            let _ = sender.send(PageReply::Finished(result));
        });
        if spawned.is_err() {
            self.owned_repositories.work.take();
            self.fail_owned_repositories(&view, PresentationError::Unavailable, append, cx);
        }
        cx.notify();
    }

    pub(super) fn show_owned_repositories(&mut self, cx: &mut Context<Self>) {
        if !self.owned_repositories.started {
            self.start_owned_repositories(false, cx);
        }
    }

    pub(super) fn owned_repository_authorization_current(&self) -> bool {
        self.authorizations.lock().expect("profile authorizations")[AUTHORIZATION_INDEX]
            .as_ref()
            .is_none_or(CacheAuthorization::is_current)
    }

    pub(super) fn accepts_owned_repository(
        &self,
        target: &RepositoryTarget,
        cx: &gpui::App,
    ) -> bool {
        self.active
            && self.has_current_session()
            && self.owned_repository_authorization_current()
            && self
                .view
                .as_ref()
                .is_some_and(|view| view.read(cx).owns_repository_action(target))
    }

    pub(super) fn update_owned_repository_login(&mut self, login: &str, cx: &mut Context<Self>) {
        if self
            .owned_repositories
            .query_login
            .as_deref()
            .is_none_or(|previous| previous == login)
        {
            return;
        }
        self.clear_owned_repositories();
        if let Some(view) = self.view.clone() {
            view.update(cx, |view, cx| {
                *view.owned_repositories_content() = OwnedRepositoriesContent::default();
                view.reset_owned_repository_position();
                cx.notify();
            });
            if view.read(cx).showing_owned_repositories() {
                self.start_owned_repositories(false, cx);
            }
        }
    }

    pub(super) fn clear_owned_repositories(&mut self) {
        self.owned_repositories.reset();
        self.authorizations.lock().expect("profile authorizations")[AUTHORIZATION_INDEX] = None;
    }

    pub(super) fn drain_owned_repositories(&mut self, cx: &mut Context<Self>) {
        use mpsc::error::TryRecvError;
        let Some(view) = self.view.clone() else {
            return;
        };
        while let Some(pending) = self.owned_repositories.work.as_mut() {
            // The receiver belongs exclusively to this request and is dropped on any rebind,
            // canonical target change or retirement. Never let a revoked read publish a row.
            let append = pending.append;
            let authorization = pending.authorization.clone();
            let reply = match pending.replies.try_recv() {
                Ok(reply) => reply,
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => {
                    PageReply::Finished(Err(PresentationError::Unavailable))
                }
            };
            if authorization
                .as_ref()
                .is_some_and(|ticket| !ticket.is_current())
            {
                self.retire_displayed_sections(cx);
                cx.notify();
                return;
            }
            let (result, finished) = match reply {
                PageReply::Snapshot(value) => (Ok(value), false),
                PageReply::Finished(result) => (result, true),
            };
            if finished {
                self.owned_repositories.work.take();
            }
            match result {
                Ok(value) => {
                    self.authorizations.lock().expect("profile authorizations")
                        [AUTHORIZATION_INDEX] = authorization;
                    self.owned_repositories.cursor = value.page.next;
                    self.owned_repositories.collection = value.collection;
                    let historical = value.cached_at_ms.is_some();
                    self.owned_repositories.historical = historical;
                    let has_more = self.owned_repositories.cursor.is_some();
                    view.update(cx, |view, cx| {
                        if !append {
                            view.reset_owned_repository_position();
                            *view.owned_repositories_content() =
                                OwnedRepositoriesContent::default();
                        }
                        let content = view.owned_repositories_content();
                        let mut seen: HashSet<_> =
                            content.rows.iter().filter_map(|repo| repo.id).collect();
                        content.rows.extend(
                            value
                                .page
                                .rows
                                .into_iter()
                                .filter(|repo| repo.id.is_some_and(|id| seen.insert(id))),
                        );
                        content.partial |= value.page.partial;
                        content.historical = historical;
                        if !append {
                            content.cached_at_ms = value.cached_at_ms;
                        }
                        content.has_more = has_more;
                        content.ready = true;
                        content.loading = !finished;
                        content.append_failed = false;
                        cx.notify();
                    });
                }
                Err(error) => self.fail_owned_repositories(&view, error, append, cx),
            }
            cx.notify();
        }
    }

    fn fail_owned_repositories(
        &mut self,
        view: &Entity<ProfileView>,
        error: PresentationError,
        append: bool,
        cx: &mut Context<Self>,
    ) {
        let denied = matches!(
            error,
            PresentationError::Unauthorized
                | PresentationError::Forbidden
                | PresentationError::SsoRequired
                | PresentationError::NotFound
        );
        if denied {
            self.clear_owned_repositories();
            self.owned_repositories.started = true;
        }
        view.update(cx, |view, cx| {
            let content = view.owned_repositories_content();
            if !append {
                content.revalidation_failed = content.historical && !denied;
            }
            if denied {
                *content = OwnedRepositoriesContent::default();
            }
            content.error = Some(error);
            content.loading = false;
            content.append_failed = append && !denied;
            cx.notify();
        });
        cx.notify();
    }
}

struct PageLoad {
    session: PageReadSession,
    cache: Option<CachedPageReadSession>,
    cancel: CancellationToken,
    query: OwnedRepoQuery,
    cursor: Option<OwnedRepoCursor>,
    historical: bool,
    collection: Option<CollectionGeneration>,
}

impl PageLoad {
    async fn offline(
        &self,
        collection: Option<CollectionGeneration>,
    ) -> Result<PageResult, PresentationError> {
        let cache = self.cache.as_ref().ok_or(PresentationError::NotCached)?;
        let scoped = cache
            .owned_profile_repositories(
                PageReadMode::Offline,
                &self.query,
                self.cursor.as_ref(),
                collection,
                self.cancel.clone(),
            )
            .await
            .map_err(|error| match error {
                PageCacheError::Cache(error) => map_cache_error(error),
                PageCacheError::Read(error) | PageCacheError::Context(error) => {
                    presentation_error(error)
                }
            })?;
        match scoped.value {
            PageValue::Miss(miss) => Err(PresentationError::from_cache_miss(miss)),
            PageValue::Value {
                value, metadata, ..
            } => Ok(PageResult {
                page: value,
                cached_at_ms: Some(metadata.fetched_at_ms),
                collection: metadata_feed_collection(&metadata),
            }),
        }
    }

    async fn online(&self) -> Result<PageResult, PresentationError> {
        if let (Some(cache), Some(collection)) = (&self.cache, self.collection) {
            match cache
                .owned_profile_repositories(
                    PageReadMode::Online,
                    &self.query,
                    self.cursor.as_ref(),
                    Some(collection),
                    self.cancel.clone(),
                )
                .await
            {
                Ok(scoped) => {
                    let PageValue::Value {
                        value, metadata, ..
                    } = scoped.value
                    else {
                        return Err(PresentationError::Unavailable);
                    };
                    return Ok(PageResult {
                        page: value,
                        cached_at_ms: None,
                        collection: metadata_feed_collection(&metadata),
                    });
                }
                Err(PageCacheError::Cache(error))
                    if is_uncached_fallback(&error)
                        && !matches!(error, crate::storage::cache::CacheError::AccessDenied) => {}
                Err(PageCacheError::Cache(error)) => return Err(map_cache_error(error)),
                Err(PageCacheError::Read(error) | PageCacheError::Context(error)) => {
                    return Err(presentation_error(error));
                }
            }
        }
        let scoped = self
            .session
            .owned_profile_repositories(&self.query, self.cursor.as_ref(), self.cancel.clone())
            .await
            .map_err(presentation_error)?;
        Ok(PageResult {
            page: scoped.value,
            cached_at_ms: None,
            collection: None,
        })
    }
}

fn presentation_error(error: GitHubError) -> PresentationError {
    PresentationError::from(ProfileError::GitHub(error))
}
